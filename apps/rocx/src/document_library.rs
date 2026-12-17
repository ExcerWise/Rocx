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
mod tests;
