#![forbid(unsafe_code)]

//! Document Library model, recursive folder scanner, bounded content search, and selection state.

pub(crate) mod transfers;

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rocx_commands::PathSandbox;
use rocx_commands::regex_engine::CompiledRegex;
use rocx_contracts::{FindMatchMode, ResourceLimits};
use rocx_io::{
    ExportContext, ExportOptions, FormatRegistry, ImportOptions, TemplateOpenMode,
    export_document_to_plain_text,
};
use rocx_store::OoxmlPackage;

use crate::limits::{
    MAX_DOCUMENT_LIBRARY_FOLDERS, MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS,
    MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS, MAX_LIBRARY_CONTENT_SCAN_BYTES,
    MAX_LIBRARY_TEXT_CACHE_BYTES, MAX_LIBRARY_TEXT_CACHE_ENTRIES,
};
use crate::profile::DocumentLibrarySettings;
use crate::ui::template_previews::{
    TemplatePreviewEntry, TemplatePreviewKey, probe_template_preview_key,
};

/// Search mode active in the Document Library top search bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DocumentLibrarySearchScope {
    #[default]
    Filenames,
    Contents,
}

/// Interactive UI state for the Document Library workspace overlay.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DocumentLibraryState {
    pub visible: bool,
    pub transferring: bool,
    pub return_to_start_screen: bool,
    /// Last applied filter. Typing changes the draft without invalidating the grid.
    pub search_query: String,
    pub pending_search_query: Option<String>,
    pub search_scope: DocumentLibrarySearchScope,
    pub use_regex: bool,
    pub regex_error: Option<String>,
    pub selected_paths: Vec<PathBuf>,
    pub anchor_path: Option<PathBuf>,
    pub scan_documents: usize,
    pub scan_folders: usize,
    pub scanning: bool,
    pub searching_contents: bool,
    pub search_progress_scanned: usize,
    pub search_progress_total: usize,
}

impl DocumentLibraryState {
    pub(crate) fn search_input_text(&self) -> &str {
        self.pending_search_query
            .as_deref()
            .unwrap_or(&self.search_query)
    }

    /// Keep the previous results until the last edit has settled. Clearing is immediate.
    pub(crate) fn stage_search_query(&mut self, query: String) -> Option<Duration> {
        self.reset_content_search_progress();
        self.regex_error = None;
        if query.trim().is_empty() {
            self.pending_search_query = None;
            self.search_query.clear();
            return None;
        }
        self.pending_search_query = Some(query);
        Some(Duration::from_millis(500))
    }

    pub(crate) fn apply_pending_search_query(&mut self) -> bool {
        let Some(query) = self.pending_search_query.take() else {
            return false;
        };
        self.search_query = query;
        true
    }

    /// Selects a single document card, resetting multi-selection to `[path]`.
    pub fn select_single(&mut self, path: PathBuf) {
        self.anchor_path = Some(path.clone());
        self.selected_paths = vec![path];
    }

    /// Toggles `path` in the current selection (`Ctrl+Click` / `Cmd+Click`).
    pub fn toggle_select(&mut self, path: PathBuf) {
        if let Some(idx) = self
            .selected_paths
            .iter()
            .position(|p| library_path_eq(p, &path))
        {
            self.selected_paths.remove(idx);
        } else {
            self.selected_paths.push(path.clone());
        }
        self.anchor_path = Some(path);
    }

    /// Extends selection from `anchor_path` to `clicked` in `visible_order` (`Shift+Click`).
    pub fn select_range(&mut self, visible_order: &[PathBuf], clicked: &Path) {
        let Some(end_idx) = visible_order
            .iter()
            .position(|p| library_path_eq(p, clicked))
        else {
            self.select_single(clicked.to_path_buf());
            return;
        };
        let start_idx = self
            .anchor_path
            .as_ref()
            .and_then(|anchor| {
                visible_order
                    .iter()
                    .position(|p| library_path_eq(p, anchor))
            })
            .unwrap_or(end_idx);
        let (lo, hi) = if start_idx <= end_idx {
            (start_idx, end_idx)
        } else {
            (end_idx, start_idx)
        };
        self.selected_paths = visible_order[lo..=hi].to_vec();
        if self.anchor_path.is_none() {
            self.anchor_path = Some(clicked.to_path_buf());
        }
    }

    /// Updates selection prior to opening the context menu on `clicked`.
    pub fn prepare_context_menu_selection(&mut self, clicked: &Path) {
        if !self
            .selected_paths
            .iter()
            .any(|p| library_path_eq(p, clicked))
        {
            self.select_single(clicked.to_path_buf());
        }
    }

    /// Selects every document in `visible_order`.
    pub fn select_all_visible(&mut self, visible_order: &[PathBuf]) {
        self.selected_paths = visible_order.to_vec();
        self.anchor_path = visible_order.first().cloned();
    }

    /// Removes any selected paths that are no longer present in `visible_order`.
    pub fn prune_selection_to_visible(&mut self, visible_order: &[PathBuf]) {
        if self.selected_paths.is_empty() && self.anchor_path.is_none() {
            return;
        }
        // Bound the temporary index by the selection, even for a single card in a large collection.
        let mut missing: HashSet<_> = self
            .selected_paths
            .iter()
            .chain(&self.anchor_path)
            .map(|p| normalize_library_key(p))
            .collect();
        for path in visible_order {
            missing.remove(&normalize_library_key(path));
            if missing.is_empty() {
                return;
            }
        }
        self.selected_paths
            .retain(|p| !missing.contains(&normalize_library_key(p)));
        if self
            .anchor_path
            .as_ref()
            .is_some_and(|p| missing.contains(&normalize_library_key(p)))
        {
            self.anchor_path = self.selected_paths.first().cloned();
        }
    }

    /// Initializes content-search progress tracking for `total` candidate documents.
    pub fn begin_content_search(&mut self, total: usize) {
        self.searching_contents = true;
        self.search_progress_scanned = 0;
        self.search_progress_total = total;
    }

    /// Advances content-search progress, clamping `scanned` to `total`.
    pub fn update_content_search_progress(&mut self, scanned: usize, total: usize) {
        self.search_progress_total = total;
        self.search_progress_scanned = scanned.min(total);
    }

    /// Clears active content-search progress counters and marks the search inactive.
    pub fn reset_content_search_progress(&mut self) {
        self.searching_contents = false;
        self.search_progress_scanned = 0;
        self.search_progress_total = 0;
    }

    /// Returns completion percentage in `0.0..=100.0` for the current content search.
    #[must_use]
    pub fn content_search_progress_percent(&self) -> f32 {
        if self.search_progress_total == 0 {
            return 0.0;
        }
        let clamped = self.search_progress_scanned.min(self.search_progress_total);
        ((clamped as f32 / self.search_progress_total as f32) * 100.0).clamp(0.0, 100.0)
    }

    /// Returns `true` when content search is active without a completed first batch yet.
    #[must_use]
    pub fn is_content_search_indeterminate(&self) -> bool {
        self.searching_contents
            && (self.search_progress_total == 0 || self.search_progress_scanned == 0)
    }
}

/// One non-empty subfolder discovered recursively under a library root folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedSubfolder {
    pub folder_path: PathBuf,
    pub relative_label: String,
    pub depth: usize,
    pub documents: Vec<PathBuf>,
    pub total_documents: usize,
}

/// Scanned state for one user-added root folder in the Document Library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedLibraryRoot {
    pub root_path: PathBuf,
    pub unavailable: bool,
    pub direct_documents: Vec<PathBuf>,
    pub subfolders: Vec<ScannedSubfolder>,
}

impl ScannedLibraryRoot {
    /// Keep unaffected cards and counts visible until the background scan completes.
    pub(crate) fn exclude_subtree(&mut self, folder: &Path) {
        let Some(removed) = self
            .subfolders
            .iter()
            .find(|sub| sub.folder_path == folder)
            .map(|sub| sub.total_documents)
        else {
            return;
        };
        self.subfolders.retain_mut(|sub| {
            if sub.folder_path.starts_with(folder) {
                return false;
            }
            if folder.starts_with(&sub.folder_path) {
                sub.total_documents = sub.total_documents.saturating_sub(removed);
            }
            sub.total_documents > 0
        });
    }
}

/// Projected document card in a Document Library section or subsection.
#[derive(Debug, Clone)]
pub struct DocumentLibraryCard {
    pub path: PathBuf,
    pub file_name: String,
    pub format_badge: String,
    pub is_hidden: bool,
    pub is_selected: bool,
    pub preview: Option<TemplatePreviewEntry>,
}

/// Projected subfolder subsection containing its own folder header and `Show Hidden` state.
#[derive(Debug, Clone)]
pub struct DocumentLibrarySubsection {
    pub folder_path: PathBuf,
    pub title: String,
    pub depth: usize,
    pub show_hidden: bool,
    pub collapsed: bool,
    pub hidden_count: usize,
    pub items: std::ops::Range<usize>,
    pub total_unfiltered_docs: usize,
}

/// Projected root folder section in the Document Library.
#[derive(Debug, Clone)]
pub struct DocumentLibrarySection {
    pub root_path: PathBuf,
    pub title: String,
    pub unavailable: bool,
    pub show_hidden: bool,
    pub collapsed: bool,
    pub hidden_count: usize,
    pub direct_items: std::ops::Range<usize>,
    pub subsections: Vec<DocumentLibrarySubsection>,
    pub total_unfiltered_docs: usize,
}

/// Cards are materialized only for the viewport. Ranges index visible_paths_order.
#[derive(Debug, Clone, Default)]
pub struct DocumentLibraryModel {
    pub sections: Vec<DocumentLibrarySection>,
    pub visible_paths_order: Vec<PathBuf>,
}

/// Normalizes a path into a canonical comparison key (case-insensitive on Windows).
#[must_use]
pub fn normalize_library_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    let unified = if cfg!(windows) {
        trimmed.replace('/', "\\").to_lowercase()
    } else {
        trimmed.to_owned()
    };
    strip_trailing_sep(&unified)
}

fn strip_trailing_sep(s: &str) -> String {
    if cfg!(windows) {
        // Keep drive roots like `c:\` intact.
        if s.len() <= 3 && s.as_bytes().get(1) == Some(&b':') {
            return s.to_owned();
        }
        s.trim_end_matches('\\').to_owned()
    } else if s == "/" {
        "/".to_owned()
    } else {
        s.trim_end_matches('/').to_owned()
    }
}

/// Returns `true` when two paths refer to the same library entry.
#[must_use]
pub fn library_path_eq(a: &Path, b: &Path) -> bool {
    normalize_library_key(a) == normalize_library_key(b)
}

/// Returns `true` when `candidate` equals `root` or lies inside `root`.
#[must_use]
pub fn is_path_under_root(candidate: &Path, root: &Path) -> bool {
    let cand_key = normalize_library_key(candidate);
    let root_key = normalize_library_key(root);
    if cand_key == root_key {
        return true;
    }
    let sep = if cfg!(windows) { '\\' } else { '/' };
    let prefix = if root_key.ends_with(sep) {
        root_key
    } else {
        format!("{root_key}{sep}")
    };
    cand_key.starts_with(&prefix)
}

/// Only prune paths when the OS reports absence and an accessible directory
/// confirms the volume is still mounted. Never infer absence from a sandbox denial.
pub fn confirmed_missing(path: &Path, sandbox: &PathSandbox) -> bool {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    if sandbox.is_confined() {
        if !sandbox
            .read_roots()
            .iter()
            .any(|root| path.starts_with(root))
        {
            return false;
        }
    } else if sandbox.resolve_read_path(path).is_err() {
        return false;
    }
    for ancestor in path.ancestors() {
        match std::fs::symlink_metadata(ancestor) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(meta) => {
                return ancestor != path
                    && meta.is_dir()
                    && !is_link(&meta)
                    && sandbox.resolve_read_dir(ancestor).is_ok();
            }
            Err(_) => return false,
        }
    }
    false
}

/// Remove a section in the context of its configured root, without changing
/// independently configured roots that cover the same directory.
pub fn remove_library_section(
    settings: &mut DocumentLibrarySettings,
    root: &Path,
    folder: &Path,
) -> bool {
    if library_path_eq(root, folder) {
        return remove_library_folder(settings, root);
    }
    let Ok(relative) = folder.strip_prefix(root) else {
        return false;
    };
    if !folder_list_contains(&settings.folders, root)
        || !relative
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        || settings
            .excluded_subfolders
            .iter()
            .any(|(r, sub)| library_path_eq(root, r) && is_path_under_root(relative, sub))
    {
        return false;
    }
    settings
        .excluded_subfolders
        .push((root.to_owned(), relative.to_owned()));
    true
}

/// Adds `folder` to `settings.folders` if not already present and within `MAX_DOCUMENT_LIBRARY_FOLDERS`.
pub fn add_library_folder(settings: &mut DocumentLibrarySettings, folder: PathBuf) -> bool {
    let before = settings.excluded_subfolders.len();
    settings
        .excluded_subfolders
        .retain(|(root, relative)| !library_path_eq(&root.join(relative), &folder));
    if before != settings.excluded_subfolders.len() {
        return true;
    }
    if settings.folders.len() >= MAX_DOCUMENT_LIBRARY_FOLDERS {
        return false;
    }
    if settings
        .folders
        .iter()
        .any(|existing| library_path_eq(existing, &folder))
    {
        return false;
    }
    settings.folders.push(folder);
    true
}

/// Removes `folder` from `settings.folders` and cleans up orphaned hidden entries under it.
pub fn remove_library_folder(settings: &mut DocumentLibrarySettings, folder: &Path) -> bool {
    let before = settings.folders.len();
    settings
        .folders
        .retain(|existing| !library_path_eq(existing, folder));
    if settings.folders.len() == before {
        return false;
    }
    settings
        .excluded_subfolders
        .retain(|(root, _)| !library_path_eq(root, folder));
    let remaining = settings.folders.clone();
    settings.hidden_documents.retain(|doc| {
        !is_path_under_root(doc, folder) || remaining.iter().any(|r| is_path_under_root(doc, r))
    });
    settings.show_hidden_folders.retain(|sec| {
        !is_path_under_root(sec, folder) || remaining.iter().any(|r| is_path_under_root(sec, r))
    });
    settings.collapsed_folders.retain(|sec| {
        !is_path_under_root(sec, folder) || remaining.iter().any(|r| is_path_under_root(sec, r))
    });
    true
}

fn folder_list_contains(list: &[PathBuf], folder: &Path) -> bool {
    list.iter()
        .any(|existing| library_path_eq(existing, folder))
}

fn toggle_bounded_folder_flag(list: &mut Vec<PathBuf>, folder: &Path, cap: usize) -> bool {
    if let Some(pos) = list
        .iter()
        .position(|existing| library_path_eq(existing, folder))
    {
        list.remove(pos);
        false
    } else {
        if list.len() >= cap {
            list.remove(0);
        }
        list.push(folder.to_path_buf());
        true
    }
}

/// Returns `true` when "Show Hidden" is enabled for `folder`.
#[must_use]
pub fn is_folder_showing_hidden(settings: &DocumentLibrarySettings, folder: &Path) -> bool {
    folder_list_contains(&settings.show_hidden_folders, folder)
}

/// Toggles "Show Hidden" for `folder` and returns the new boolean state.
pub fn toggle_folder_show_hidden(settings: &mut DocumentLibrarySettings, folder: &Path) -> bool {
    toggle_bounded_folder_flag(
        &mut settings.show_hidden_folders,
        folder,
        MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS,
    )
}

/// Returns `true` when tree section/subsection `folder` is collapsed.
#[must_use]
pub fn is_folder_collapsed(settings: &DocumentLibrarySettings, folder: &Path) -> bool {
    folder_list_contains(&settings.collapsed_folders, folder)
}

/// Toggles collapsed state for tree section/subsection `folder` and returns the new boolean state.
pub fn toggle_folder_collapsed(settings: &mut DocumentLibrarySettings, folder: &Path) -> bool {
    toggle_bounded_folder_flag(
        &mut settings.collapsed_folders,
        folder,
        MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS,
    )
}

/// Returns `true` when `path` is hidden in the Document Library.
#[must_use]
pub fn is_document_hidden(settings: &DocumentLibrarySettings, path: &Path) -> bool {
    settings
        .hidden_documents
        .iter()
        .any(|existing| library_path_eq(existing, path))
}

/// Marks every path in `paths` as hidden, respecting `MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS`.
pub fn hide_documents(settings: &mut DocumentLibrarySettings, paths: &[PathBuf]) -> usize {
    let mut added = 0usize;
    for path in paths {
        if settings.hidden_documents.len() >= MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS {
            break;
        }
        if !is_document_hidden(settings, path) {
            settings.hidden_documents.push(path.clone());
            added += 1;
        }
    }
    added
}

/// Unhides every path in `paths`.
pub fn show_documents(settings: &mut DocumentLibrarySettings, paths: &[PathBuf]) -> usize {
    let before = settings.hidden_documents.len();
    settings
        .hidden_documents
        .retain(|existing| !paths.iter().any(|target| library_path_eq(existing, target)));
    before.saturating_sub(settings.hidden_documents.len())
}

/// Returns `(can_hide, can_show)` for the current context-menu selection.
#[must_use]
pub fn context_menu_visibility_actions(
    settings: &DocumentLibrarySettings,
    selected: &[PathBuf],
) -> (bool, bool) {
    let mut any_visible = false;
    let mut any_hidden = false;
    for path in selected {
        if is_document_hidden(settings, path) {
            any_hidden = true;
        } else {
            any_visible = true;
        }
    }
    (any_visible, any_hidden)
}

/// Returns `true` when `path` has a supported document extension and is not an Office lock temp file.
#[must_use]
pub fn is_supported_library_document(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if name.starts_with("~$") || name.starts_with('.') {
        return false;
    }
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    rocx_io::registry::DOCUMENT_EXTENSIONS
        .iter()
        .any(|allowed| ext.eq_ignore_ascii_case(allowed))
}

fn is_readable_non_symlink_dir(dir: &Path, sandbox: &PathSandbox) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    if is_link(&meta) || !meta.is_dir() {
        return false;
    }
    sandbox.resolve_read_dir(dir).is_ok()
}

fn sort_paths_by_filename(paths: &mut [PathBuf]) {
    paths.sort_by_cached_key(|path| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
    });
}

/// Shared with the UI so the walker never has to enqueue one event per file.
#[derive(Default)]
pub struct LibraryScanProgress {
    pub documents: AtomicUsize,
    pub folders: AtomicUsize,
    pub cancelled: AtomicBool,
}

fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Directory junctions can introduce cycles even when is_symlink is false.
        const REPARSE_POINT: u32 = 0x400;
        if meta.is_dir() && meta.file_attributes() & REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

/// Depth-first, iterative traversal. Children are pushed in reverse display order.
/// A folder with no direct documents still groups its non-empty descendants.
pub fn scan_library_with_progress(
    roots: &[PathBuf],
    sandbox: &PathSandbox,
    progress: &LibraryScanProgress,
) -> Vec<ScannedLibraryRoot> {
    scan_library_with_exclusions(roots, &[], sandbox, progress)
}

pub fn scan_library_with_exclusions(
    roots: &[PathBuf],
    excluded: &[(PathBuf, PathBuf)],
    sandbox: &PathSandbox,
    progress: &LibraryScanProgress,
) -> Vec<ScannedLibraryRoot> {
    let mut out = Vec::new();
    for root in roots {
        let skipped: HashSet<_> = excluded
            .iter()
            .filter(|(owner, _)| library_path_eq(owner, root))
            .map(|(_, relative)| normalize_library_key(&root.join(relative)))
            .collect();
        let mut result = ScannedLibraryRoot {
            root_path: root.clone(),
            unavailable: false,
            direct_documents: Vec::new(),
            subfolders: Vec::new(),
        };
        let mut pending = vec![(root.clone(), 0usize)];
        let mut ancestors: Vec<usize> = Vec::new();
        while let Some((dir, depth)) = pending.pop() {
            if progress.cancelled.load(Ordering::Relaxed) {
                return Vec::new();
            }
            if !is_readable_non_symlink_dir(&dir, sandbox) {
                result.unavailable |= depth == 0;
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                result.unavailable |= depth == 0;
                continue;
            };
            progress.folders.fetch_add(1, Ordering::Relaxed);
            let mut files = Vec::new();
            let mut children = Vec::new();
            for entry in entries.flatten() {
                if progress.cancelled.load(Ordering::Relaxed) {
                    return Vec::new();
                }
                let Ok(meta) = entry.metadata() else { continue };
                if is_link(&meta) {
                    continue;
                }
                let path = entry.path();
                if meta.is_dir() {
                    if !entry.file_name().to_string_lossy().starts_with('.')
                        && (skipped.is_empty() || !skipped.contains(&normalize_library_key(&path)))
                    {
                        children.push(path);
                    }
                } else if meta.is_file()
                    && is_supported_library_document(&path)
                    && (!sandbox.is_confined() || sandbox.resolve_read_path(&path).is_ok())
                {
                    files.push(path);
                    progress.documents.fetch_add(1, Ordering::Relaxed);
                }
            }
            sort_paths_by_filename(&mut files);
            sort_paths_by_filename(&mut children);
            pending.extend(children.into_iter().rev().map(|path| (path, depth + 1)));
            if depth == 0 {
                result.direct_documents = files;
                continue;
            }
            ancestors.truncate(depth - 1);
            for &index in &ancestors {
                result.subfolders[index].total_documents += files.len();
            }
            ancestors.push(result.subfolders.len());
            result.subfolders.push(ScannedSubfolder {
                relative_label: dir
                    .strip_prefix(root)
                    .unwrap_or(&dir)
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/"),
                folder_path: dir,
                depth,
                total_documents: files.len(),
                documents: files,
            });
        }
        result.subfolders.retain(|sub| sub.total_documents > 0);
        out.push(result);
    }
    out
}

#[must_use]
pub fn scan_library_folders(roots: &[PathBuf], sandbox: &PathSandbox) -> Vec<ScannedLibraryRoot> {
    scan_library_with_progress(roots, sandbox, &LibraryScanProgress::default())
}

/// Compiles a case-insensitive literal or regex expression for Document Library filtering.
pub fn compile_library_matcher(
    query: &str,
    use_regex: bool,
) -> Result<Option<CompiledRegex>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mode = if use_regex {
        FindMatchMode::Regex
    } else {
        FindMatchMode::Literal
    };
    CompiledRegex::compile(trimmed, mode, false)
        .map(Some)
        .map_err(|err| err.to_string())
}

/// Returns `true` when `matcher` matches anywhere inside `text` within bounded regex steps.
#[must_use]
pub fn matcher_matches_text(matcher: &CompiledRegex, text: &str) -> bool {
    let mut steps = 0usize;
    matches!(
        matcher.find_iter_bounded(text, 1, &mut steps),
        Ok((hits, _)) if !hits.is_empty()
    )
}

fn match_or_extract_document_text(
    path: &Path,
    matcher: &CompiledRegex,
    sandbox: &PathSandbox,
    text_cache: &Mutex<LibraryTextCache>,
) -> bool {
    let cached = probe_template_preview_key(path, sandbox)
        .ok()
        .and_then(|key| {
            let mut guard = text_cache.lock().ok()?;
            guard
                .get_and_touch(&key)
                .map(|text| matcher_matches_text(matcher, text))
        });
    if let Some(hit) = cached {
        return hit;
    }
    let Ok((key, text)) = extract_document_searchable_text(path, sandbox) else {
        return false;
    };
    let hit = matcher_matches_text(matcher, &text);
    if let Ok(mut guard) = text_cache.lock() {
        guard.insert(key, text);
    }
    hit
}

/// Searches documents in `paths[start_idx..]` until `budget` elapses (at least one file when non-empty).
///
/// Returns `(next_cursor, matched_paths_in_batch)`.
pub fn search_library_content_batch(
    paths: &[PathBuf],
    start_idx: usize,
    matcher: &CompiledRegex,
    sandbox: &PathSandbox,
    text_cache: &Mutex<LibraryTextCache>,
    budget: Duration,
) -> (usize, Vec<PathBuf>) {
    if start_idx >= paths.len() {
        return (paths.len(), Vec::new());
    }
    let started = Instant::now();
    let mut cursor = start_idx;
    let mut matched = Vec::new();
    while cursor < paths.len() {
        if match_or_extract_document_text(&paths[cursor], matcher, sandbox, text_cache) {
            matched.push(paths[cursor].clone());
        }
        cursor += 1;
        if started.elapsed() >= budget {
            break;
        }
    }
    (cursor, matched)
}

/// Extracts bounded UTF-8 searchable text from `path` subject to `sandbox` and symlink checks.
pub fn extract_document_searchable_text(
    path: &Path,
    sandbox: &PathSandbox,
) -> Result<(TemplatePreviewKey, String), String> {
    let key = probe_template_preview_key(path, sandbox)?;
    if key.byte_len > MAX_LIBRARY_CONTENT_SCAN_BYTES as u64 {
        return Err(format!(
            "document `{}` exceeds content search cap",
            path.display()
        ));
    }
    let resolved = sandbox.resolve_read_path(path).map_err(|e| e.to_string())?;
    let file = File::open(&resolved).map_err(|e| e.to_string())?;
    let cap_hint = usize::try_from(key.byte_len)
        .unwrap_or(0)
        .min(MAX_LIBRARY_CONTENT_SCAN_BYTES);
    let mut bytes = Vec::with_capacity(cap_hint);
    let read_limit =
        u64::try_from(MAX_LIBRARY_CONTENT_SCAN_BYTES.saturating_add(1)).unwrap_or(u64::MAX);
    file.take(read_limit)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_LIBRARY_CONTENT_SCAN_BYTES {
        return Err(format!(
            "document `{}` exceeds content search cap",
            path.display()
        ));
    }

    let ext = path.extension().and_then(|s| s.to_str());
    let text = extract_text_from_bytes(&bytes, ext)?;
    Ok((key, text))
}

fn extract_text_from_bytes(bytes: &[u8], ext: Option<&str>) -> Result<String, String> {
    if ext.is_some_and(|e| {
        e.eq_ignore_ascii_case("txt")
            || e.eq_ignore_ascii_case("md")
            || e.eq_ignore_ascii_case("markdown")
            || e.eq_ignore_ascii_case("html")
            || e.eq_ignore_ascii_case("htm")
    }) {
        let raw = String::from_utf8_lossy(bytes);
        return Ok(raw.strip_prefix('\u{FEFF}').unwrap_or(&raw).to_owned());
    }

    let mut limits = ResourceLimits::DEFAULT;
    limits.max_package_bytes = limits.max_package_bytes.min(MAX_LIBRARY_CONTENT_SCAN_BYTES);
    let package =
        if ext.is_some_and(|e| e.eq_ignore_ascii_case("docx") || e.eq_ignore_ascii_case("dotx")) {
            let (pkg, _) = OoxmlPackage::from_bytes(bytes, &limits).map_err(|e| e.to_string())?;
            pkg
        } else {
            let registry = FormatRegistry::with_builtin_codecs();
            let opts = ImportOptions {
                limits,
                template_open_mode: TemplateOpenMode::EditTemplate,
                ..ImportOptions::default()
            };
            registry
                .import_with_auto_detect(bytes, ext, None, &opts)
                .map_err(|e| e.to_string())?
                .package
        };

    let artifact = export_document_to_plain_text(
        &ExportContext {
            package: &package,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&artifact.bytes).into_owned())
}

/// Bounded LRU cache of extracted plain-text document bodies keyed by `(path, mtime, len)`.
#[derive(Debug, Default)]
pub struct LibraryTextCache {
    entries: BTreeMap<TemplatePreviewKey, String>,
    lru: VecDeque<TemplatePreviewKey>,
    total_bytes: usize,
}

impl LibraryTextCache {
    /// Returns cached text when `key` is resident and promotes it to MRU.
    pub fn get_and_touch(&mut self, key: &TemplatePreviewKey) -> Option<&str> {
        if !self.entries.contains_key(key) {
            return None;
        }
        if self.lru.back() != Some(key) {
            self.lru.retain(|k| k != key);
            self.lru.push_back(key.clone());
        }
        self.entries.get(key).map(String::as_str)
    }

    /// Inserts extracted text for `key`, evicting oldest entries past entry or byte caps.
    pub fn insert(&mut self, key: TemplatePreviewKey, text: String) {
        if text.len() > MAX_LIBRARY_TEXT_CACHE_BYTES {
            return;
        }
        if let Some(prev) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.len());
            self.lru.retain(|k| k != &key);
        }
        while self.entries.len() >= MAX_LIBRARY_TEXT_CACHE_ENTRIES
            || self.total_bytes.saturating_add(text.len()) > MAX_LIBRARY_TEXT_CACHE_BYTES
        {
            let Some(oldest) = self.lru.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(text.len());
        self.lru.push_back(key.clone());
        self.entries.insert(key, text);
    }
}

struct ProjectionFilter<'a> {
    hidden: BTreeSet<String>,
    state: &'a DocumentLibraryState,
    filename_matcher: Option<&'a CompiledRegex>,
    content_matches: Option<&'a BTreeSet<PathBuf>>,
}

fn project_folder_paths(
    docs: &[PathBuf],
    show_hidden: bool,
    collapsed: bool,
    filter: &ProjectionFilter<'_>,
    order: &mut Vec<PathBuf>,
) -> (usize, std::ops::Range<usize>, usize) {
    let start = order.len();
    if filter.hidden.is_empty() && filter.state.search_query.trim().is_empty() {
        if !collapsed {
            order.extend_from_slice(docs);
        }
        return (0, start..order.len(), docs.len());
    }
    let mut hidden_count = 0;
    let mut matches = 0;
    for path in docs {
        if !filter.hidden.is_empty() && filter.hidden.contains(&normalize_library_key(path)) {
            hidden_count += 1;
            if !show_hidden {
                continue;
            }
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if matches_active_filter(path, name, filter) {
            matches += 1;
            if !collapsed {
                order.push(path.clone());
            }
        }
    }
    (hidden_count, start..order.len(), matches)
}

fn matches_active_filter(path: &Path, file_name: &str, filter: &ProjectionFilter<'_>) -> bool {
    if filter.state.search_query.trim().is_empty() {
        return true;
    }
    match filter.state.search_scope {
        DocumentLibrarySearchScope::Filenames => filter
            .filename_matcher
            .is_some_and(|matcher| matcher_matches_text(matcher, file_name)),
        DocumentLibrarySearchScope::Contents => {
            filter.content_matches.is_some_and(|set| set.contains(path))
        }
    }
}

/// Projects the current filter and folder state into a compact ordered list.
#[must_use]
pub fn build_document_library_model(
    scanned: &[ScannedLibraryRoot],
    settings: &DocumentLibrarySettings,
    state: &DocumentLibraryState,
    content_matches: Option<&BTreeSet<PathBuf>>,
) -> DocumentLibraryModel {
    let has_query = !state.search_query.trim().is_empty();
    let compiled_filename = if state.search_scope == DocumentLibrarySearchScope::Filenames {
        compile_library_matcher(&state.search_query, state.use_regex)
            .ok()
            .flatten()
    } else {
        None
    };
    if has_query
        && state.search_scope == DocumentLibrarySearchScope::Filenames
        && compiled_filename.is_none()
        && state.regex_error.is_some()
    {
        return DocumentLibraryModel::default();
    }

    let filter = ProjectionFilter {
        hidden: settings
            .hidden_documents
            .iter()
            .map(|p| normalize_library_key(p))
            .collect(),
        state,
        filename_matcher: compiled_filename.as_ref(),
        content_matches,
    };

    let mut sections = Vec::new();
    let mut visible_paths_order = Vec::new();
    for root in scanned {
        let root_show_hidden = is_folder_showing_hidden(settings, &root.root_path);
        let root_collapsed = is_folder_collapsed(settings, &root.root_path);
        let (root_hidden_count, direct_items, direct_matches) = project_folder_paths(
            &root.direct_documents,
            root_show_hidden,
            root_collapsed,
            &filter,
            &mut visible_paths_order,
        );

        let (total_docs, subsections) = project_root_subsections(
            root,
            settings,
            root_collapsed,
            has_query,
            &filter,
            &mut visible_paths_order,
        );

        if has_query && direct_matches == 0 && subsections.is_empty() {
            continue;
        }
        sections.push(DocumentLibrarySection {
            title: root.root_path.display().to_string(),
            root_path: root.root_path.clone(),
            unavailable: root.unavailable,
            show_hidden: root_show_hidden,
            collapsed: root_collapsed,
            hidden_count: root_hidden_count,
            direct_items,
            subsections,
            total_unfiltered_docs: total_docs,
        });
    }

    DocumentLibraryModel {
        sections,
        visible_paths_order,
    }
}

fn project_root_subsections(
    root: &ScannedLibraryRoot,
    settings: &DocumentLibrarySettings,
    root_collapsed: bool,
    has_query: bool,
    filter: &ProjectionFilter<'_>,
    visible_paths_order: &mut Vec<PathBuf>,
) -> (usize, Vec<DocumentLibrarySubsection>) {
    let mut subsections = Vec::new();
    let mut total_docs = root.direct_documents.len();
    let mut collapsed_depth = None;

    for sub in &root.subfolders {
        total_docs += sub.documents.len();
        let sub_show_hidden = is_folder_showing_hidden(settings, &sub.folder_path);
        // Subtrees are contiguous in the depth-first scan.
        if collapsed_depth.is_some_and(|depth| sub.depth > depth) {
            continue;
        }
        collapsed_depth = None;
        let sub_collapsed = is_folder_collapsed(settings, &sub.folder_path);
        let (sub_hidden_count, sub_items, matches) = project_folder_paths(
            &sub.documents,
            sub_show_hidden,
            root_collapsed || sub_collapsed,
            filter,
            visible_paths_order,
        );
        if has_query && matches == 0 {
            continue;
        }
        if sub_collapsed {
            collapsed_depth = Some(sub.depth);
        }
        subsections.push(DocumentLibrarySubsection {
            folder_path: sub.folder_path.clone(),
            title: sub.folder_path.display().to_string(),
            depth: sub.depth,
            show_hidden: sub_show_hidden,
            collapsed: sub_collapsed,
            hidden_count: sub_hidden_count,
            items: sub_items,
            total_unfiltered_docs: sub.total_documents,
        });
    }

    (total_docs, subsections)
}

/// One content-search candidate per document, in first-seen scan order.
/// Overlapping roots retain independent listings, but share the same search hit.
#[must_use]
pub fn collect_all_scanned_paths(scanned: &[ScannedLibraryRoot]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut paths = Vec::new();
    for root in scanned {
        let documents = root
            .direct_documents
            .iter()
            .chain(root.subfolders.iter().flat_map(|sub| &sub.documents));
        for path in documents {
            // A single traversal never follows links or visits a directory twice.
            // Avoid building a second index for the common single-root case.
            #[cfg(windows)]
            let unique = scanned.len() == 1 || seen.insert(normalize_library_key(path));
            #[cfg(not(windows))]
            let unique = scanned.len() == 1 || seen.insert(path);
            if unique {
                paths.push(path.clone());
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_commands::{CommandRequest, EditorSession, PathSandbox, SessionConfig};
    use rocx_contracts::CommandId;
    use serde_json::json;

    use super::{
        DocumentLibrarySearchScope, DocumentLibraryState, LibraryTextCache,
        MAX_DOCUMENT_LIBRARY_FOLDERS, MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS, add_library_folder,
        build_document_library_model, collect_all_scanned_paths, compile_library_matcher,
        context_menu_visibility_actions, extract_document_searchable_text, hide_documents,
        is_document_hidden, is_folder_showing_hidden, is_supported_library_document,
        matcher_matches_text, remove_library_folder, scan_library_folders, show_documents,
        toggle_folder_show_hidden,
    };
    use crate::profile::DocumentLibrarySettings;
    use crate::ui::template_previews::TemplatePreviewKey;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dir =
                std::env::temp_dir().join(format!("rocx_{prefix}_{}_{nanos}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_sample_docx(path: &PathBuf, text: &str) {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": text }),
            ))
            .expect("insert text");
        let bytes = session.package().to_bytes().expect("serialize docx");
        std::fs::write(path, bytes).expect("write docx");
    }

    #[test]
    fn folder_management_hide_show_and_cleanup_work_within_caps() {
        let mut settings = DocumentLibrarySettings::default();
        let root_a = PathBuf::from("C:\\Docs\\Work");
        let root_b = PathBuf::from("C:\\Docs\\Personal");

        assert!(add_library_folder(&mut settings, root_a.clone()));
        assert!(!add_library_folder(
            &mut settings,
            PathBuf::from("c:/docs/work")
        ));
        assert!(add_library_folder(&mut settings, root_b.clone()));
        assert_eq!(settings.folders.len(), 2);

        let doc_a = root_a.join("sub").join("plan.docx");
        let doc_b = root_b.join("notes.md");
        assert_eq!(
            hide_documents(
                &mut settings,
                &[doc_a.clone(), doc_b.clone(), doc_a.clone()]
            ),
            2
        );
        assert!(is_document_hidden(&settings, &doc_a));
        assert!(is_document_hidden(&settings, &doc_b));
        assert_eq!(
            context_menu_visibility_actions(&settings, std::slice::from_ref(&doc_a)),
            (false, true)
        );
        assert_eq!(
            context_menu_visibility_actions(&settings, &[doc_a.clone(), root_a.join("open.docx")]),
            (true, true)
        );

        assert!(toggle_folder_show_hidden(
            &mut settings,
            &root_a.join("sub")
        ));
        assert!(is_folder_showing_hidden(&settings, &root_a.join("sub")));
        assert!(!is_folder_showing_hidden(&settings, &root_b));

        assert!(remove_library_folder(&mut settings, &root_a));
        assert!(!is_document_hidden(&settings, &doc_a));
        assert!(is_document_hidden(&settings, &doc_b));
        assert!(!is_folder_showing_hidden(&settings, &root_a.join("sub")));

        assert_eq!(
            show_documents(&mut settings, std::slice::from_ref(&doc_b)),
            1
        );
        assert!(!is_document_hidden(&settings, &doc_b));

        for i in 0..(MAX_DOCUMENT_LIBRARY_FOLDERS + 5) {
            add_library_folder(&mut settings, PathBuf::from(format!("C:\\Extra\\F{i}")));
        }
        assert_eq!(settings.folders.len(), MAX_DOCUMENT_LIBRARY_FOLDERS);

        let many_docs: Vec<PathBuf> = (0..(MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS + 5))
            .map(|i| PathBuf::from(format!("C:\\Docs\\Personal\\d{i}.docx")))
            .collect();
        hide_documents(&mut settings, &many_docs);
        assert_eq!(
            settings.hidden_documents.len(),
            MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS
        );
    }

    #[test]
    fn missing_paths_require_a_reachable_ancestor_and_sandbox_access() {
        let tmp = TempDirGuard::new("library_missing");
        let allowed = tmp.0.join("allowed");
        std::fs::create_dir_all(&allowed).unwrap();
        let sandbox = PathSandbox::confined(vec![allowed.clone()], vec![]);
        assert!(!super::confirmed_missing(&allowed, &sandbox));
        assert!(super::confirmed_missing(
            &allowed.join("gone/file.docx"),
            &PathSandbox::unrestricted()
        ));
        assert!(!super::confirmed_missing(&tmp.0.join("outside"), &sandbox));
        assert!(!super::confirmed_missing(
            Path::new("relative.docx"),
            &sandbox
        ));
        let present = allowed.join("keep.txt");
        std::fs::write(&present, b"abc").unwrap();
        assert!(!super::confirmed_missing(&present, &sandbox));
        assert!(!super::confirmed_missing(
            &present.join("invalid"),
            &sandbox
        ));
    }

    #[test]
    fn excluding_discovered_subtree_survives_reload_and_preserves_independent_roots() {
        let tmp = TempDirGuard::new("library_exclusion");
        let root = tmp.0.join("root");
        let sub = root.join("child");
        let child = sub.join("nested");
        std::fs::create_dir_all(&child).unwrap();
        let doc = child.join("keep.txt");
        std::fs::write(&doc, b"intact").unwrap();
        let mut settings = DocumentLibrarySettings::default();
        add_library_folder(&mut settings, root.clone());
        add_library_folder(&mut settings, child.clone());
        assert!(!super::remove_library_section(&mut settings, &root, &tmp.0));
        assert!(super::remove_library_section(&mut settings, &root, &sub));
        assert!(!super::remove_library_section(&mut settings, &root, &sub));
        let mut desktop = crate::profile::DesktopSettings::default();
        desktop.document_library = settings;
        let file = tmp.0.join("prefs.json");
        desktop.save(&file).unwrap();
        let mut settings = crate::profile::DesktopSettings::load(&file)
            .unwrap()
            .document_library;
        let scan = |s: &DocumentLibrarySettings| {
            super::scan_library_with_exclusions(
                &s.folders,
                &s.excluded_subfolders,
                &PathSandbox::unrestricted(),
                &Default::default(),
            )
        };
        let roots = scan(&settings);
        assert!(roots[0].subfolders.is_empty());
        assert_eq!(roots[1].direct_documents, vec![doc.clone()]);
        assert!(add_library_folder(&mut settings, sub.clone()));
        assert_eq!(settings.folders.len(), 2);
        let mut snapshot = scan(&settings);
        assert_eq!(snapshot[0].subfolders[0].total_documents, 1);
        snapshot[0].exclude_subtree(&child);
        assert!(snapshot[0].subfolders.is_empty());
        assert_eq!(snapshot[1].direct_documents, vec![doc.clone()]);
        assert!(super::remove_library_section(&mut settings, &root, &sub));
        assert!(remove_library_folder(&mut settings, &root));
        assert!(settings.excluded_subfolders.is_empty());
        assert_eq!(std::fs::read(&doc).unwrap(), b"intact");
    }

    #[test]
    fn scan_keeps_later_siblings_and_roots_beyond_old_limits() {
        let tmp = TempDirGuard::new("library_large");
        let roots = [tmp.0.join("First"), tmp.0.join("Second")];
        let first = roots[0].join("A");
        let deep = (0..18).fold(roots[0].join("Z"), |p, _| p.join("d"));
        for dir in [&first, &deep, &roots[1]] {
            std::fs::create_dir_all(dir).unwrap();
        }
        for i in 0..2049 {
            std::fs::write(first.join(format!("{i}.txt")), b"").unwrap();
        }
        std::fs::write(deep.join("last.WP6"), b"").unwrap();
        std::fs::write(roots[1].join("other.DOCM"), b"").unwrap();
        let sandbox = PathSandbox::confined(roots.to_vec(), vec![]);
        let progress = super::LibraryScanProgress::default();
        let scanned = super::scan_library_with_progress(&roots, &sandbox, &progress);
        assert_eq!(scanned[0].subfolders[0].documents.len(), 2049);
        assert_eq!(scanned[0].subfolders[1].total_documents, 1);
        assert_eq!(scanned[0].subfolders.last().unwrap().folder_path, deep);
        assert_eq!(scanned[1].direct_documents.len(), 1);
        assert_eq!(progress.documents.load(super::Ordering::Relaxed), 2051);
        assert_eq!(progress.folders.load(super::Ordering::Relaxed), 22);
        progress.cancelled.store(true, super::Ordering::Relaxed);
        assert!(super::scan_library_with_progress(&roots, &sandbox, &progress).is_empty());
    }

    #[test]
    #[ignore = "requires the external rocx-data corpus"]
    fn scan_external_document_library() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../rocx-data");
        let start = std::time::Instant::now();
        let scanned = scan_library_folders(&[root], &PathSandbox::unrestricted());
        assert!(!scanned[0].unavailable);
        let elapsed = start.elapsed();
        let model =
            build_document_library_model(&scanned, &Default::default(), &Default::default(), None);
        let section = &model.sections[0];
        eprintln!(
            "{} paths, scan {elapsed:?}, projection {:?}",
            model.visible_paths_order.len(),
            start.elapsed() - elapsed
        );
        assert_eq!(
            section.total_unfiltered_docs,
            model.visible_paths_order.len()
        );
        for name in ["fidelity", "universities", "test-corpus", "korean"] {
            let sub = section
                .subsections
                .iter()
                .find(|s| s.folder_path.ends_with(name))
                .expect(name);
            eprintln!("{name} {}", sub.total_unfiltered_docs);
            assert!(sub.total_unfiltered_docs > 0);
        }
        assert!(model.visible_paths_order.len() > 2048);

        // Registering universities separately must not enqueue its subtree twice.
        let nested = section
            .subsections
            .iter()
            .find(|sub| sub.folder_path.ends_with("universities"))
            .unwrap();
        let mut overlapping = scan_library_folders(
            std::slice::from_ref(&nested.folder_path),
            &PathSandbox::unrestricted(),
        );
        let mut combined = scanned;
        combined.append(&mut overlapping);
        let queued = collect_all_scanned_paths(&combined);
        eprintln!(
            "Content search with overlapping roots: {} paths",
            queued.len()
        );
        assert_eq!(queued.len(), model.visible_paths_order.len());
        assert_eq!(queued, model.visible_paths_order);
    }

    #[test]
    fn library_accepts_every_builtin_extension_case_insensitively() {
        for ext in rocx_io::registry::DOCUMENT_EXTENSIONS {
            let name = format!("Example.{}", ext.to_uppercase());
            assert!(is_supported_library_document(Path::new(&name)), "{ext}");
        }
        for name in ["file.docm", "file.dotm", "file.wp5", "file.wp6"] {
            assert!(is_supported_library_document(Path::new(name)));
        }
        for name in ["~$file.dotm", ".file.docm", "file", "file.docx.png"] {
            assert!(!is_supported_library_document(Path::new(name)));
        }
    }

    #[test]
    fn recursive_scan_creates_subsections_filters_junk_and_respects_sandbox() {
        let tmp = TempDirGuard::new("doc_lib_scan");
        let root = tmp.0.join("Library");
        let sub_a = root.join("2026");
        let sub_empty = root.join("EmptyParent");
        let sub_deep = sub_empty.join("DeepDocs");
        let dot_dir = root.join(".git");
        let outside = tmp.0.join("Outside");
        std::fs::create_dir_all(&sub_a).unwrap();
        std::fs::create_dir_all(&sub_deep).unwrap();
        std::fs::create_dir_all(&dot_dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let f_root = root.join("Alpha.docx");
        let f_lock = root.join("~$Alpha.docx");
        let f_img = root.join("cover.png");
        let f_sub = sub_a.join("Budget.odt");
        let f_deep = sub_deep.join("Spec.md");
        let f_dot = dot_dir.join("ignored.md");
        let f_out = outside.join("Secret.docx");
        std::fs::write(&f_root, b"docx").unwrap();
        std::fs::write(&f_lock, b"lock").unwrap();
        std::fs::write(&f_img, b"png").unwrap();
        std::fs::write(&f_sub, b"odt").unwrap();
        std::fs::write(&f_deep, b"# Spec").unwrap();
        std::fs::write(&f_dot, b"ignored").unwrap();
        std::fs::write(&f_out, b"secret").unwrap();

        assert!(is_supported_library_document(&f_root));
        assert!(!is_supported_library_document(&f_lock));
        assert!(!is_supported_library_document(&f_img));

        let sandbox = PathSandbox::confined(vec![root.clone()], vec![]);
        let scanned = scan_library_folders(&[root.clone(), outside.clone()], &sandbox);
        assert_eq!(scanned.len(), 2);

        assert!(!scanned[0].unavailable);
        assert_eq!(scanned[0].direct_documents, vec![f_root.clone()]);
        assert_eq!(scanned[0].subfolders.len(), 3);
        assert_eq!(scanned[0].subfolders[0].relative_label, "2026");
        assert_eq!(scanned[0].subfolders[0].documents, vec![f_sub.clone()]);
        assert_eq!(scanned[0].subfolders[1].relative_label, "EmptyParent");
        assert_eq!(scanned[0].subfolders[1].total_documents, 1);
        assert_eq!(
            scanned[0].subfolders[2].relative_label,
            "EmptyParent/DeepDocs"
        );
        assert_eq!(scanned[0].subfolders[2].documents, vec![f_deep.clone()]);

        // Outside-sandbox root is flagged unavailable rather than leaking contents.
        assert!(scanned[1].unavailable);
        assert!(scanned[1].direct_documents.is_empty());

        assert_eq!(
            collect_all_scanned_paths(&scanned),
            vec![f_root, f_sub, f_deep]
        );
    }

    #[test]
    fn model_projection_handles_show_hidden_and_filename_or_content_regex_search() {
        let tmp = TempDirGuard::new("doc_lib_model");
        let root = tmp.0.join("Docs");
        let sub = root.join("Reports");
        std::fs::create_dir_all(&sub).unwrap();

        let f_visible = root.join("Quarterly.docx");
        let f_hidden = sub.join("DraftNotes.md");
        write_sample_docx(&f_visible, "Quarterly revenue forecast target");
        std::fs::write(&f_hidden, "# Secret\nHidden quarterly memo").unwrap();

        let sandbox = PathSandbox::confined(vec![root.clone()], vec![]);
        let scanned = scan_library_folders(std::slice::from_ref(&root), &sandbox);

        let mut settings = DocumentLibrarySettings::default();
        settings.folders.push(root.clone());
        hide_documents(&mut settings, std::slice::from_ref(&f_hidden));

        let mut state = DocumentLibraryState::default();

        // When Show Hidden is off on subfolder, hidden item is filtered out but subsection header remains.
        let model_hidden_off = build_document_library_model(&scanned, &settings, &state, None);
        assert_eq!(
            model_hidden_off.visible_paths_order,
            vec![f_visible.clone()]
        );
        assert_eq!(model_hidden_off.sections[0].subsections.len(), 1);
        assert!(model_hidden_off.sections[0].subsections[0].items.is_empty());
        assert_eq!(model_hidden_off.sections[0].subsections[0].hidden_count, 1);

        // Toggle Show Hidden on the subfolder.
        toggle_folder_show_hidden(&mut settings, &sub);
        let model_hidden_on = build_document_library_model(&scanned, &settings, &state, None);
        assert_eq!(
            model_hidden_on.visible_paths_order,
            vec![f_visible.clone(), f_hidden.clone()]
        );
        assert_eq!(model_hidden_on.sections[0].subsections[0].items, 1..2);

        // Filename regex search.
        state.search_query = "draft.*\\.md".to_owned();
        state.use_regex = true;
        state.search_scope = DocumentLibrarySearchScope::Filenames;
        let model_regex = build_document_library_model(&scanned, &settings, &state, None);
        assert_eq!(model_regex.visible_paths_order, vec![f_hidden.clone()]);

        // Invalid regex returns compile error.
        assert!(compile_library_matcher("[unclosed", true).is_err());

        // Content extraction + cache + content search filtering.
        let matcher = compile_library_matcher("forecast", false)
            .unwrap()
            .expect("matcher");
        let (k_vis, t_vis) = extract_document_searchable_text(&f_visible, &sandbox).unwrap();
        let (k_hid, t_hid) = extract_document_searchable_text(&f_hidden, &sandbox).unwrap();
        assert!(matcher_matches_text(&matcher, &t_vis));
        assert!(!matcher_matches_text(&matcher, &t_hid));

        let mut text_cache = LibraryTextCache::default();
        text_cache.insert(k_vis.clone(), t_vis);
        text_cache.insert(k_hid.clone(), t_hid);
        assert!(text_cache.get_and_touch(&k_vis).is_some());
        let stale_key =
            TemplatePreviewKey::new(f_visible.clone(), k_vis.mtime_secs + 1, k_vis.byte_len);
        assert!(text_cache.get_and_touch(&stale_key).is_none());

        state.search_query = "forecast".to_owned();
        state.use_regex = false;
        state.search_scope = DocumentLibrarySearchScope::Contents;
        let mut hits = BTreeSet::new();
        hits.insert(f_visible.clone());
        let model_content = build_document_library_model(&scanned, &settings, &state, Some(&hits));
        assert_eq!(model_content.visible_paths_order, vec![f_visible]);
    }

    #[test]
    fn pruning_a_large_selection_keeps_order_and_reanchors_after_collapse() {
        let paths: Vec<_> = (0..4096)
            .map(|i| PathBuf::from(format!("doc-{i}")))
            .collect();
        let mut state = DocumentLibraryState::default();
        state.select_all_visible(&paths);
        state.prune_selection_to_visible(&paths[2048..]);
        assert_eq!(state.selected_paths, paths[2048..]);
        assert_eq!(state.anchor_path.as_ref(), Some(&paths[2048]));
        state.prune_selection_to_visible(&[]);
        assert!(state.selected_paths.is_empty());
        assert!(state.anchor_path.is_none());
    }

    #[test]
    fn selection_state_machine_supports_single_ctrl_shift_right_click_and_prune() {
        let p1 = PathBuf::from("C:\\Docs\\a.docx");
        let p2 = PathBuf::from("C:\\Docs\\b.docx");
        let p3 = PathBuf::from("C:\\Docs\\c.docx");
        let order = vec![p1.clone(), p2.clone(), p3.clone()];

        let mut state = DocumentLibraryState::default();
        state.select_single(p1.clone());
        assert_eq!(state.selected_paths, vec![p1.clone()]);

        state.select_range(&order, &p3);
        assert_eq!(state.selected_paths, order);

        // Right-clicking an already selected item preserves multi-selection.
        state.prepare_context_menu_selection(&p2);
        assert_eq!(state.selected_paths, order);

        // Ctrl+Click toggles item off.
        state.toggle_select(p2.clone());
        assert_eq!(state.selected_paths, vec![p1.clone(), p3.clone()]);

        // Right-clicking an unselected item collapses selection to that item.
        state.prepare_context_menu_selection(&p2);
        assert_eq!(state.selected_paths, vec![p2.clone()]);

        state.select_all_visible(&order);
        assert_eq!(state.selected_paths.len(), 3);

        state.prune_selection_to_visible(&[p1.clone(), p3.clone()]);
        assert_eq!(state.selected_paths, vec![p1, p3]);
    }

    #[test]
    fn extract_searchable_text_covers_txt_html_odt_and_path_normalization_edges() {
        use rocx_io::{ExportContext, ExportOptions, FormatId, FormatRegistry};

        assert!(super::library_path_eq(
            Path::new("C:\\Docs\\Work\\"),
            Path::new("C:\\Docs\\Work")
        ));
        assert!(super::is_path_under_root(
            Path::new("C:\\Docs\\Work\\Sub\\a.docx"),
            Path::new("C:\\Docs\\Work\\")
        ));
        assert!(!super::is_path_under_root(
            Path::new("C:\\Docs\\Work2\\a.docx"),
            Path::new("C:\\Docs\\Work")
        ));

        let tmp = TempDirGuard::new("doc_lib_formats");
        let root = tmp.0.join("Root");
        std::fs::create_dir_all(&root).unwrap();
        let sandbox = PathSandbox::confined(vec![root.clone()], vec![]);

        let txt_path = root.join("readme.txt");
        std::fs::write(&txt_path, "\u{FEFF}Plain text searchable needle").unwrap();
        let (_, txt_body) = extract_document_searchable_text(&txt_path, &sandbox).unwrap();
        assert_eq!(txt_body, "Plain text searchable needle");

        let html_path = root.join("notes.html");
        std::fs::write(&html_path, "<html><body><p>Html clause</p></body></html>").unwrap();
        let (_, html_body) = extract_document_searchable_text(&html_path, &sandbox).unwrap();
        assert!(html_body.contains("Html clause"));

        let docx_tmp = root.join("src.docx");
        write_sample_docx(&docx_tmp, "OpenDocument searchable phrase");
        let (pkg, _) = rocx_store::OoxmlPackage::from_bytes(
            &std::fs::read(&docx_tmp).unwrap(),
            &rocx_contracts::ResourceLimits::DEFAULT,
        )
        .unwrap();
        let odt_bytes = FormatRegistry::with_builtin_codecs()
            .export_bytes(
                &FormatId::Odt,
                &ExportContext {
                    package: &pkg,
                    layout: None,
                    fonts: None,
                },
                &ExportOptions::default(),
            )
            .unwrap()
            .bytes;
        let odt_path = root.join("converted.odt");
        std::fs::write(&odt_path, odt_bytes).unwrap();
        let (_, odt_body) = extract_document_searchable_text(&odt_path, &sandbox).unwrap();
        assert!(odt_body.contains("OpenDocument searchable phrase"));
    }

    #[test]
    fn library_search_waits_for_the_latest_edit_in_both_scopes() {
        for scope in [
            DocumentLibrarySearchScope::Filenames,
            DocumentLibrarySearchScope::Contents,
        ] {
            let mut state = DocumentLibraryState {
                search_scope: scope,
                search_query: "old".into(),
                use_regex: true,
                regex_error: Some("old error".into()),
                ..Default::default()
            };
            if scope == DocumentLibrarySearchScope::Contents {
                state.begin_content_search(20);
                state.update_content_search_progress(4, 20);
            }
            for edit in ["[", "[ab", "[abc]"] {
                assert_eq!(
                    state.stage_search_query(edit.into()),
                    Some(std::time::Duration::from_millis(500))
                );
                assert_eq!(state.search_input_text(), edit);
                assert_eq!(state.search_query, "old");
                assert!(state.regex_error.is_none());
                assert!(!state.searching_contents);
                assert_eq!(state.search_progress_total, 0);
            }
            assert!(state.apply_pending_search_query());
            assert_eq!(state.search_query, "[abc]");
            assert!(!state.apply_pending_search_query());
        }
    }

    #[test]
    fn clearing_the_search_cancels_pending_edits_immediately() {
        for empty in ["", "  "] {
            let mut state = DocumentLibraryState {
                search_query: "old".into(),
                ..Default::default()
            };
            assert!(state.stage_search_query("new".into()).is_some());
            assert_eq!(state.stage_search_query(empty.into()), None);
            assert!(state.search_input_text().is_empty());
            assert!(!state.apply_pending_search_query());
            assert!(state.search_query.is_empty());
        }
    }

    #[test]
    fn content_search_progress_begin_and_update() {
        let mut state = DocumentLibraryState::default();
        assert!(!state.searching_contents);
        assert_eq!(state.search_progress_scanned, 0);
        assert_eq!(state.search_progress_total, 0);
        assert_eq!(state.content_search_progress_percent(), 0.0);
        assert!(!state.is_content_search_indeterminate());

        state.begin_content_search(0);
        assert!(state.searching_contents);
        assert!(state.is_content_search_indeterminate());
        assert_eq!(state.content_search_progress_percent(), 0.0);

        state.begin_content_search(10);
        assert!(state.searching_contents);
        assert_eq!(state.search_progress_scanned, 0);
        assert_eq!(state.search_progress_total, 10);
        assert!(state.is_content_search_indeterminate());

        state.update_content_search_progress(3, 10);
        assert_eq!(state.search_progress_scanned, 3);
        assert!(!state.is_content_search_indeterminate());
        assert!((state.content_search_progress_percent() - 30.0).abs() < 0.01);
    }

    #[test]
    fn content_search_progress_clamping_and_reset() {
        let mut state = DocumentLibraryState::default();
        state.begin_content_search(10);

        // Exceeding total is clamped cleanly to 100%.
        state.update_content_search_progress(15, 10);
        assert_eq!(state.search_progress_scanned, 10);
        assert_eq!(state.search_progress_total, 10);
        assert!((state.content_search_progress_percent() - 100.0).abs() < 0.01);

        state.reset_content_search_progress();
        assert!(!state.searching_contents);
        assert_eq!(state.search_progress_scanned, 0);
        assert_eq!(state.search_progress_total, 0);
        assert_eq!(state.content_search_progress_percent(), 0.0);
        assert!(!state.is_content_search_indeterminate());
    }

    #[test]
    fn content_search_counts_each_path_once_across_overlapping_roots() {
        let tmp = TempDirGuard::new("library_overlap");
        let parent = tmp.0.join("Docs");
        let child = parent.join("Reports");
        let nested = child.join("2026");
        std::fs::create_dir_all(&nested).unwrap();
        let a = parent.join("notes.txt");
        let b = child.join("notes.txt");
        let c = nested.join("report.txt");
        for file in [&a, &b, &c] {
            std::fs::write(file, "forecast").unwrap();
        }
        let sandbox = PathSandbox::unrestricted();
        let matcher = compile_library_matcher("forecast", false).unwrap().unwrap();
        let cache = std::sync::Mutex::new(LibraryTextCache::default());

        for (roots, expected) in [
            ([&parent, &child], [&a, &b, &c]),
            ([&child, &parent], [&b, &c, &a]),
        ] {
            let scanned = scan_library_folders(&roots.map(PathBuf::clone), &sandbox);
            let paths = collect_all_scanned_paths(&scanned);
            assert_eq!(paths, expected.map(PathBuf::clone));
            let (cursor, hits) = super::search_library_content_batch(
                &paths,
                0,
                &matcher,
                &sandbox,
                &cache,
                std::time::Duration::MAX,
            );
            assert_eq!(cursor, 3);
            assert_eq!(hits, paths);

            let mut state = DocumentLibraryState::default();
            state.search_query = "forecast".to_owned();
            state.search_scope = DocumentLibrarySearchScope::Contents;
            state.begin_content_search(paths.len());
            state.update_content_search_progress(cursor, paths.len());
            assert_eq!(state.search_progress_total, 3);
            assert_eq!(state.content_search_progress_percent(), 100.0);
            let matches = hits.into_iter().collect();
            let model =
                build_document_library_model(&scanned, &Default::default(), &state, Some(&matches));
            assert_eq!(model.sections.len(), 2);
            assert_eq!(model.visible_paths_order.len(), 5);
        }

        // An independently configured child remains searchable after a parent exclusion.
        let scanned = super::scan_library_with_exclusions(
            &[parent.clone(), child],
            &[(parent, PathBuf::from("Reports"))],
            &sandbox,
            &Default::default(),
        );
        assert_eq!(collect_all_scanned_paths(&scanned), vec![a, b, c]);
    }

    #[test]
    fn search_library_content_batch_advances_incrementally_and_uses_cache() {
        let tmp = TempDirGuard::new("doc_lib_batch_search");
        let root = tmp.0.join("Root");
        std::fs::create_dir_all(&root).unwrap();
        let sandbox = PathSandbox::confined(vec![root.clone()], vec![]);

        let f1 = root.join("alpha.txt");
        let f2 = root.join("beta.txt");
        let f3 = root.join("gamma.txt");
        let f_missing = root.join("missing.txt");
        std::fs::write(&f1, "Quarterly budget forecast").unwrap();
        std::fs::write(&f2, "Unrelated meeting minutes").unwrap();
        std::fs::write(&f3, "Revised forecast summary").unwrap();

        let paths = vec![f1.clone(), f2.clone(), f3.clone(), f_missing];
        let matcher = compile_library_matcher("forecast", false)
            .unwrap()
            .expect("matcher");
        let cache = std::sync::Mutex::new(LibraryTextCache::default());

        // Zero duration forces one file per batch so progress advances step by step.
        let mut cursor = 0usize;
        let mut all_matches = Vec::new();
        let mut observed_cursors = Vec::new();
        while cursor < paths.len() {
            let (next, batch) = super::search_library_content_batch(
                &paths,
                cursor,
                &matcher,
                &sandbox,
                &cache,
                std::time::Duration::ZERO,
            );
            observed_cursors.push(next);
            all_matches.extend(batch);
            cursor = next;
        }
        assert_eq!(observed_cursors, vec![1, 2, 3, 4]);
        assert_eq!(all_matches, vec![f1.clone(), f3.clone()]);

        // Out-of-bounds start_idx completes immediately with no matches.
        assert_eq!(
            super::search_library_content_batch(
                &paths,
                paths.len(),
                &matcher,
                &sandbox,
                &cache,
                std::time::Duration::from_secs(1),
            ),
            (paths.len(), Vec::new())
        );

        // Removing a file proves the second pass still finds hits via LibraryTextCache.
        let k1 = super::probe_template_preview_key(&f1, &sandbox).unwrap();
        assert!(cache.lock().unwrap().get_and_touch(&k1).is_some());
        let (_next, cached_hits) = super::search_library_content_batch(
            &paths[..2],
            0,
            &matcher,
            &sandbox,
            &cache,
            std::time::Duration::from_secs(1),
        );
        assert_eq!(cached_hits, vec![f1]);
    }

    #[test]
    fn folder_collapse_toggle_ancestor_hiding_visible_order_and_cleanup() {
        let tmp = TempDirGuard::new("doc_lib_collapse");
        let root = tmp.0.join("Root");
        let sub_a = root.join("A");
        let sub_b = sub_a.join("B");
        std::fs::create_dir_all(&sub_b).unwrap();

        let doc_root = root.join("root.txt");
        let doc_a = sub_a.join("a.txt");
        let doc_b = sub_b.join("b.txt");
        std::fs::write(&doc_root, "root doc").unwrap();
        std::fs::write(&doc_a, "folder a doc").unwrap();
        std::fs::write(&doc_b, "deep target").unwrap();

        let sandbox = PathSandbox::confined(vec![root.clone()], vec![]);
        let scanned = scan_library_folders(std::slice::from_ref(&root), &sandbox);
        let mut settings = DocumentLibrarySettings::default();
        let mut state = DocumentLibraryState::default();

        // Default expanded state includes all docs and both subsections.
        let m_open = build_document_library_model(&scanned, &settings, &state, None);
        assert!(!m_open.sections[0].collapsed);
        assert_eq!(m_open.sections[0].subsections.len(), 2);
        assert_eq!(
            m_open.visible_paths_order,
            vec![doc_root.clone(), doc_a.clone(), doc_b.clone()]
        );

        // Collapsing A hides nested B and keeps only Root's direct doc in visible order.
        assert!(super::toggle_folder_collapsed(&mut settings, &sub_a));
        let m_a_col = build_document_library_model(&scanned, &settings, &state, None);
        assert_eq!(m_a_col.sections[0].subsections.len(), 1);
        assert_eq!(m_a_col.sections[0].subsections[0].folder_path, sub_a);
        assert!(m_a_col.sections[0].subsections[0].collapsed);
        assert_eq!(m_a_col.visible_paths_order, vec![doc_root.clone()]);

        // Collapsing Root hides all direct + nested docs from visible selection order.
        assert!(super::toggle_folder_collapsed(&mut settings, &root));
        let m_r_col = build_document_library_model(&scanned, &settings, &state, None);
        assert!(m_r_col.sections[0].collapsed);
        assert!(m_r_col.visible_paths_order.is_empty());

        // Uncollapsing Root with A still collapsed: filename query matching only B keeps B reachable.
        assert!(!super::toggle_folder_collapsed(&mut settings, &root));
        state.search_query = "b.txt".to_owned();
        let m_query = build_document_library_model(&scanned, &settings, &state, None);
        assert_eq!(m_query.sections[0].subsections.len(), 1);
        assert_eq!(m_query.sections[0].subsections[0].folder_path, sub_b);
        assert_eq!(m_query.visible_paths_order, vec![doc_b]);

        // Removing Root cleans up collapsed_folders entries under Root.
        settings.folders.push(root.clone());
        assert!(remove_library_folder(&mut settings, &root));
        assert!(settings.collapsed_folders.is_empty());
    }
}
