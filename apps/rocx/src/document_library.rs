#![forbid(unsafe_code)]

//! Document Library model, recursive folder scanner, bounded content search, and selection state.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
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
    MAX_DOCUMENT_LIBRARY_DOCS_PER_FOLDER, MAX_DOCUMENT_LIBRARY_FOLDERS,
    MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS, MAX_DOCUMENT_LIBRARY_SCAN_DEPTH,
    MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS, MAX_DOCUMENT_LIBRARY_TOTAL_DOCS,
    MAX_LIBRARY_CONTENT_SCAN_BYTES, MAX_LIBRARY_TEXT_CACHE_BYTES, MAX_LIBRARY_TEXT_CACHE_ENTRIES,
};
use crate::profile::DocumentLibrarySettings;
use crate::ui::start_screen::format_badge_for_path;
use crate::ui::template_previews::{TemplatePreviewEntry, TemplatePreviewKey, probe_template_preview_key};

const SUPPORTED_EXTENSIONS: &[&str] = &[
    "docx", "dotx", "doc", "md", "markdown", "odt", "fodt", "hwpx", "rtf", "txt", "html", "htm",
    "epub", "wpd", "wp", "pdf",
];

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
    pub return_to_start_screen: bool,
    pub search_query: String,
    pub search_scope: DocumentLibrarySearchScope,
    pub use_regex: bool,
    pub regex_error: Option<String>,
    pub selected_paths: Vec<PathBuf>,
    pub anchor_path: Option<PathBuf>,
    pub scanning: bool,
    pub searching_contents: bool,
    pub search_progress_scanned: usize,
    pub search_progress_total: usize,
}

impl DocumentLibraryState {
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
            .and_then(|anchor| visible_order.iter().position(|p| library_path_eq(p, anchor)))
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
        self.selected_paths
            .retain(|sel| visible_order.iter().any(|vis| library_path_eq(sel, vis)));
        if let Some(ref anchor) = self.anchor_path
            && !visible_order.iter().any(|vis| library_path_eq(anchor, vis))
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
}

/// Scanned state for one user-added root folder in the Document Library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedLibraryRoot {
    pub root_path: PathBuf,
    pub unavailable: bool,
    pub direct_documents: Vec<PathBuf>,
    pub subfolders: Vec<ScannedSubfolder>,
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
    pub items: Vec<DocumentLibraryCard>,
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
    pub direct_items: Vec<DocumentLibraryCard>,
    pub subsections: Vec<DocumentLibrarySubsection>,
    pub total_unfiltered_docs: usize,
}

/// Pure view model projected from scanned folders, settings, search filter, and cached previews.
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

/// Adds `folder` to `settings.folders` if not already present and within `MAX_DOCUMENT_LIBRARY_FOLDERS`.
pub fn add_library_folder(settings: &mut DocumentLibrarySettings, folder: PathBuf) -> bool {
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
    SUPPORTED_EXTENSIONS
        .iter()
        .any(|allowed| ext.eq_ignore_ascii_case(allowed))
}

fn is_readable_non_symlink_dir(dir: &Path, sandbox: &PathSandbox) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    !sandbox.is_confined() || sandbox.resolve_read_dir(dir).is_ok()
}

fn is_readable_non_symlink_doc(file: &Path, sandbox: &PathSandbox) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(file) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return false;
    }
    !sandbox.is_confined() || sandbox.resolve_read_path(file).is_ok()
}

fn sort_paths_by_filename(paths: &mut [PathBuf]) {
    paths.sort_by(|a, b| {
        let na = a
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_lowercase();
        let nb = b
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_lowercase();
        na.cmp(&nb).then_with(|| a.cmp(b))
    });
}

struct WalkBudget<'a> {
    root: &'a Path,
    sandbox: &'a PathSandbox,
    root_docs: usize,
    total_docs: &'a mut usize,
}

fn collect_subfolder_recursive(
    dir: &Path,
    rel_prefix: &str,
    depth: usize,
    budget: &mut WalkBudget<'_>,
    direct_out: &mut Vec<PathBuf>,
    subfolders_out: &mut Vec<ScannedSubfolder>,
) {
    if budget.root_docs >= MAX_DOCUMENT_LIBRARY_DOCS_PER_FOLDER
        || *budget.total_docs >= MAX_DOCUMENT_LIBRARY_TOTAL_DOCS
    {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    let mut files = Vec::new();
    let mut child_dirs = Vec::new();
    for entry in entries.flatten() {
        let child_path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&child_path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if meta.is_dir() {
            if depth < MAX_DOCUMENT_LIBRARY_SCAN_DEPTH && !name.starts_with('.') {
                child_dirs.push((name, child_path));
            }
        } else if meta.is_file()
            && is_supported_library_document(&child_path)
            && is_readable_non_symlink_doc(&child_path, budget.sandbox)
        {
            files.push(child_path);
        }
    }

    sort_paths_by_filename(&mut files);
    for file in files {
        if budget.root_docs >= MAX_DOCUMENT_LIBRARY_DOCS_PER_FOLDER
            || *budget.total_docs >= MAX_DOCUMENT_LIBRARY_TOTAL_DOCS
        {
            break;
        }
        direct_out.push(file);
        budget.root_docs += 1;
        *budget.total_docs += 1;
    }

    child_dirs.sort_by_key(|a| a.0.to_lowercase());
    for (dir_name, child_dir) in child_dirs {
        if budget.root_docs >= MAX_DOCUMENT_LIBRARY_DOCS_PER_FOLDER
            || *budget.total_docs >= MAX_DOCUMENT_LIBRARY_TOTAL_DOCS
        {
            break;
        }
        let next_rel = if rel_prefix.is_empty() {
            dir_name
        } else {
            format!("{rel_prefix}/{dir_name}")
        };
        let mut sub_docs = Vec::new();
        let insert_idx = subfolders_out.len();
        collect_subfolder_recursive(
            &child_dir,
            &next_rel,
            depth + 1,
            budget,
            &mut sub_docs,
            subfolders_out,
        );
        if !sub_docs.is_empty() {
            subfolders_out.insert(
                insert_idx,
                ScannedSubfolder {
                    folder_path: child_dir,
                    relative_label: next_rel,
                    depth: depth + 1,
                    documents: sub_docs,
                },
            );
        }
    }
}

/// Recursively scans configured Document Library root folders, enforcing symlinks, sandbox, and caps.
#[must_use]
pub fn scan_library_folders(roots: &[PathBuf], sandbox: &PathSandbox) -> Vec<ScannedLibraryRoot> {
    let mut total_docs = 0usize;
    let mut out = Vec::with_capacity(roots.len());
    for root in roots {
        if !is_readable_non_symlink_dir(root, sandbox) {
            out.push(ScannedLibraryRoot {
                root_path: root.clone(),
                unavailable: true,
                direct_documents: Vec::new(),
                subfolders: Vec::new(),
            });
            continue;
        }
        let mut direct_documents = Vec::new();
        let mut subfolders = Vec::new();
        let mut budget = WalkBudget {
            root,
            sandbox,
            root_docs: 0,
            total_docs: &mut total_docs,
        };
        collect_subfolder_recursive(
            root,
            "",
            0,
            &mut budget,
            &mut direct_documents,
            &mut subfolders,
        );
        out.push(ScannedLibraryRoot {
            root_path: budget.root.to_path_buf(),
            unavailable: false,
            direct_documents,
            subfolders,
        });
    }
    out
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
    let cached = probe_template_preview_key(path, sandbox).ok().and_then(|key| {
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
    let package = if ext.is_some_and(|e| {
        e.eq_ignore_ascii_case("docx") || e.eq_ignore_ascii_case("dotx")
    }) {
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
    settings: &'a DocumentLibrarySettings,
    state: &'a DocumentLibraryState,
    filename_matcher: Option<&'a CompiledRegex>,
    content_matches: Option<&'a BTreeSet<PathBuf>>,
    previews: &'a BTreeMap<PathBuf, TemplatePreviewEntry>,
}

fn project_folder_cards(
    docs: &[PathBuf],
    show_hidden: bool,
    filter: &ProjectionFilter<'_>,
) -> (usize, Vec<DocumentLibraryCard>) {
    let mut hidden_count = 0usize;
    let mut cards = Vec::new();
    for path in docs {
        let is_hidden = is_document_hidden(filter.settings, path);
        if is_hidden {
            hidden_count += 1;
            if !show_hidden {
                continue;
            }
        }
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Document")
            .to_owned();
        if !matches_active_filter(path, &file_name, filter) {
            continue;
        }
        let is_selected = filter
            .state
            .selected_paths
            .iter()
            .any(|sel| library_path_eq(sel, path));
        cards.push(DocumentLibraryCard {
            format_badge: format_badge_for_path(path),
            preview: filter.previews.get(path).cloned(),
            path: path.clone(),
            file_name,
            is_hidden,
            is_selected,
        });
    }
    (hidden_count, cards)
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

/// Projects scanned folders, settings, active query, and preview map into section & card view models.
#[must_use]
pub fn build_document_library_model(
    scanned: &[ScannedLibraryRoot],
    settings: &DocumentLibrarySettings,
    state: &DocumentLibraryState,
    content_matches: Option<&BTreeSet<PathBuf>>,
    previews: &BTreeMap<PathBuf, TemplatePreviewEntry>,
) -> DocumentLibraryModel {
    let has_query = !state.search_query.trim().is_empty();
    let compiled_filename = if state.search_scope == DocumentLibrarySearchScope::Filenames {
        compile_library_matcher(&state.search_query, state.use_regex).ok().flatten()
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
        settings,
        state,
        filename_matcher: compiled_filename.as_ref(),
        content_matches,
        previews,
    };

    let mut sections = Vec::new();
    let mut visible_paths_order = Vec::new();
    for root in scanned {
        let root_show_hidden = is_folder_showing_hidden(settings, &root.root_path);
        let root_collapsed = is_folder_collapsed(settings, &root.root_path);
        let (root_hidden_count, direct_items) =
            project_folder_cards(&root.direct_documents, root_show_hidden, &filter);
        if !root_collapsed {
            for card in &direct_items {
                visible_paths_order.push(card.path.clone());
            }
        }

        let (total_docs, subsections) = project_root_subsections(
            root,
            root_collapsed,
            has_query,
            &filter,
            &mut visible_paths_order,
        );

        if has_query && direct_items.is_empty() && subsections.is_empty() {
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
    root_collapsed: bool,
    has_query: bool,
    filter: &ProjectionFilter<'_>,
    visible_paths_order: &mut Vec<PathBuf>,
) -> (usize, Vec<DocumentLibrarySubsection>) {
    let mut subsections = Vec::new();
    let mut total_docs = root.direct_documents.len();
    let mut collapsed_visible_ancestors: Vec<PathBuf> = Vec::new();

    for sub in &root.subfolders {
        total_docs += sub.documents.len();
        let sub_show_hidden = is_folder_showing_hidden(filter.settings, &sub.folder_path);
        let (sub_hidden_count, sub_items) =
            project_folder_cards(&sub.documents, sub_show_hidden, filter);
        if has_query && sub_items.is_empty() {
            continue;
        }
        if collapsed_visible_ancestors
            .iter()
            .any(|anc| is_path_under_root(&sub.folder_path, anc))
        {
            continue;
        }
        let sub_collapsed = is_folder_collapsed(filter.settings, &sub.folder_path);
        if sub_collapsed {
            collapsed_visible_ancestors.push(sub.folder_path.clone());
        } else if !root_collapsed {
            for card in &sub_items {
                visible_paths_order.push(card.path.clone());
            }
        }
        subsections.push(DocumentLibrarySubsection {
            folder_path: sub.folder_path.clone(),
            title: sub.folder_path.display().to_string(),
            depth: sub.depth,
            show_hidden: sub_show_hidden,
            collapsed: sub_collapsed,
            hidden_count: sub_hidden_count,
            items: sub_items,
        });
    }

    (total_docs, subsections)
}

/// Collects every scanned document path across roots and subfolders in scan order.
#[must_use]
pub fn collect_all_scanned_paths(scanned: &[ScannedLibraryRoot]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for root in scanned {
        paths.extend(root.direct_documents.iter().cloned());
        for sub in &root.subfolders {
            paths.extend(sub.documents.iter().cloned());
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_commands::{CommandRequest, EditorSession, PathSandbox, SessionConfig};
    use rocx_contracts::CommandId;
    use serde_json::json;

    use super::{
        DocumentLibrarySearchScope, DocumentLibraryState, LibraryTextCache, MAX_DOCUMENT_LIBRARY_FOLDERS,
        MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS, add_library_folder, build_document_library_model,
        collect_all_scanned_paths, compile_library_matcher, context_menu_visibility_actions,
        extract_document_searchable_text, hide_documents, is_document_hidden,
        is_folder_showing_hidden, is_supported_library_document, matcher_matches_text,
        remove_library_folder, scan_library_folders, show_documents, toggle_folder_show_hidden,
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
        assert!(!add_library_folder(&mut settings, PathBuf::from("c:/docs/work")));
        assert!(add_library_folder(&mut settings, root_b.clone()));
        assert_eq!(settings.folders.len(), 2);

        let doc_a = root_a.join("sub").join("plan.docx");
        let doc_b = root_b.join("notes.md");
        assert_eq!(
            hide_documents(&mut settings, &[doc_a.clone(), doc_b.clone(), doc_a.clone()]),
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

        assert!(toggle_folder_show_hidden(&mut settings, &root_a.join("sub")));
        assert!(is_folder_showing_hidden(&settings, &root_a.join("sub")));
        assert!(!is_folder_showing_hidden(&settings, &root_b));

        assert!(remove_library_folder(&mut settings, &root_a));
        assert!(!is_document_hidden(&settings, &doc_a));
        assert!(is_document_hidden(&settings, &doc_b));
        assert!(!is_folder_showing_hidden(&settings, &root_a.join("sub")));

        assert_eq!(show_documents(&mut settings, std::slice::from_ref(&doc_b)), 1);
        assert!(!is_document_hidden(&settings, &doc_b));

        for i in 0..(MAX_DOCUMENT_LIBRARY_FOLDERS + 5) {
            add_library_folder(&mut settings, PathBuf::from(format!("C:\\Extra\\F{i}")));
        }
        assert_eq!(settings.folders.len(), MAX_DOCUMENT_LIBRARY_FOLDERS);

        let many_docs: Vec<PathBuf> = (0..(MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS + 5))
            .map(|i| PathBuf::from(format!("C:\\Docs\\Personal\\d{i}.docx")))
            .collect();
        hide_documents(&mut settings, &many_docs);
        assert_eq!(settings.hidden_documents.len(), MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS);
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
        assert_eq!(scanned[0].subfolders.len(), 2);
        assert_eq!(scanned[0].subfolders[0].relative_label, "2026");
        assert_eq!(scanned[0].subfolders[0].documents, vec![f_sub.clone()]);
        assert_eq!(
            scanned[0].subfolders[1].relative_label,
            "EmptyParent/DeepDocs"
        );
        assert_eq!(scanned[0].subfolders[1].documents, vec![f_deep.clone()]);

        // Outside-sandbox root is flagged unavailable rather than leaking contents.
        assert!(scanned[1].unavailable);
        assert!(scanned[1].direct_documents.is_empty());

        assert_eq!(collect_all_scanned_paths(&scanned), vec![f_root, f_sub, f_deep]);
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
        let previews = BTreeMap::new();

        // When Show Hidden is off on subfolder, hidden item is filtered out but subsection header remains.
        let model_hidden_off =
            build_document_library_model(&scanned, &settings, &state, None, &previews);
        assert_eq!(model_hidden_off.visible_paths_order, vec![f_visible.clone()]);
        assert_eq!(model_hidden_off.sections[0].subsections.len(), 1);
        assert!(model_hidden_off.sections[0].subsections[0].items.is_empty());
        assert_eq!(model_hidden_off.sections[0].subsections[0].hidden_count, 1);

        // Toggle Show Hidden on the subfolder.
        toggle_folder_show_hidden(&mut settings, &sub);
        let model_hidden_on =
            build_document_library_model(&scanned, &settings, &state, None, &previews);
        assert_eq!(
            model_hidden_on.visible_paths_order,
            vec![f_visible.clone(), f_hidden.clone()]
        );
        assert!(model_hidden_on.sections[0].subsections[0].items[0].is_hidden);

        // Filename regex search.
        state.search_query = "draft.*\\.md".to_owned();
        state.use_regex = true;
        state.search_scope = DocumentLibrarySearchScope::Filenames;
        let model_regex = build_document_library_model(&scanned, &settings, &state, None, &previews);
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
        let stale_key = TemplatePreviewKey::new(f_visible.clone(), k_vis.mtime_secs + 1, k_vis.byte_len);
        assert!(text_cache.get_and_touch(&stale_key).is_none());

        state.search_query = "forecast".to_owned();
        state.use_regex = false;
        state.search_scope = DocumentLibrarySearchScope::Contents;
        let mut hits = BTreeSet::new();
        hits.insert(f_visible.clone());
        let model_content =
            build_document_library_model(&scanned, &settings, &state, Some(&hits), &previews);
        assert_eq!(model_content.visible_paths_order, vec![f_visible]);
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
        let previews = BTreeMap::new();

        // Default expanded state includes all docs and both subsections.
        let m_open = build_document_library_model(&scanned, &settings, &state, None, &previews);
        assert!(!m_open.sections[0].collapsed);
        assert_eq!(m_open.sections[0].subsections.len(), 2);
        assert_eq!(
            m_open.visible_paths_order,
            vec![doc_root.clone(), doc_a.clone(), doc_b.clone()]
        );

        // Collapsing A hides nested B and keeps only Root's direct doc in visible order.
        assert!(super::toggle_folder_collapsed(&mut settings, &sub_a));
        let m_a_col = build_document_library_model(&scanned, &settings, &state, None, &previews);
        assert_eq!(m_a_col.sections[0].subsections.len(), 1);
        assert_eq!(m_a_col.sections[0].subsections[0].folder_path, sub_a);
        assert!(m_a_col.sections[0].subsections[0].collapsed);
        assert_eq!(m_a_col.visible_paths_order, vec![doc_root.clone()]);

        // Collapsing Root hides all direct + nested docs from visible selection order.
        assert!(super::toggle_folder_collapsed(&mut settings, &root));
        let m_r_col = build_document_library_model(&scanned, &settings, &state, None, &previews);
        assert!(m_r_col.sections[0].collapsed);
        assert!(m_r_col.visible_paths_order.is_empty());

        // Uncollapsing Root with A still collapsed: filename query matching only B keeps B reachable.
        assert!(!super::toggle_folder_collapsed(&mut settings, &root));
        state.search_query = "b.txt".to_owned();
        let m_query = build_document_library_model(&scanned, &settings, &state, None, &previews);
        assert_eq!(m_query.sections[0].subsections.len(), 1);
        assert_eq!(m_query.sections[0].subsections[0].folder_path, sub_b);
        assert_eq!(m_query.visible_paths_order, vec![doc_b]);

        // Removing Root cleans up collapsed_folders entries under Root.
        settings.folders.push(root.clone());
        assert!(remove_library_folder(&mut settings, &root));
        assert!(settings.collapsed_folders.is_empty());
    }
}
