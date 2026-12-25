#![forbid(unsafe_code)]

//! Document Library model, recursive folder scanner, bounded content search, and selection state.

pub(crate) mod batch_rename;
pub(crate) mod transfers;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rocx_app_core::edition::{EditionDuplicateReport, EditionLibraryDocumentMeta};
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
use crate::profile::{
    DocumentLibrarySettings, DocumentLibrarySortDirection, DocumentLibrarySortField,
};
use crate::ui::template_previews::{
    TemplatePreviewEntry, TemplatePreviewKey, probe_template_preview_key,
};

/// Search mode active in the Document Library top search bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DocumentLibrarySearchScope {
    #[default]
    Filenames,
    Contents,
    Tags,
    Owner,
    Status,
    DueBy,
}

/// Interactive UI state for the Document Library workspace overlay.
#[derive(Debug, Clone, PartialEq, Default)]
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
    /// None means unrestricted. An empty set is an active filter with no matches.
    pub edition_filter: Option<BTreeSet<PathBuf>>,
    /// Edition-supplied per-document metadata used for Status and Tags sorting.
    pub edition_metadata: BTreeMap<PathBuf, EditionLibraryDocumentMeta>,
    pub anchor_path: Option<PathBuf>,
    pub scan_documents: usize,
    pub scan_folders: usize,
    pub scanning: bool,
    pub searching_contents: bool,
    pub search_progress_scanned: usize,
    pub search_progress_total: usize,
    /// Active background edition library task (index rebuild / duplicate review).
    pub library_task_label: Option<String>,
    pub library_task_processed: usize,
    pub library_task_total: usize,
    /// Inline duplicates review report when active.
    pub duplicate_report: Option<EditionDuplicateReport>,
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

    /// Initializes inline progress tracking for a background library task.
    pub fn begin_library_task(&mut self, label: String, total: usize) {
        self.library_task_label = Some(label);
        self.library_task_processed = 0;
        self.library_task_total = total;
    }

    /// Updates inline progress counters for the active background library task.
    pub fn update_library_task_progress(&mut self, processed: usize, total: usize) {
        self.library_task_total = total;
        self.library_task_processed = processed.min(total);
    }

    /// Clears inline progress tracking when a background library task finishes or cancels.
    pub fn reset_library_task_progress(&mut self) {
        self.library_task_label = None;
        self.library_task_processed = 0;
        self.library_task_total = 0;
    }

    /// Returns completion percentage in `0.0..=100.0` for the active background library task.
    #[must_use]
    pub fn library_task_progress_percent(&self) -> f32 {
        if self.library_task_total == 0 {
            return 0.0;
        }
        let clamped = self.library_task_processed.min(self.library_task_total);
        ((clamped as f32 / self.library_task_total as f32) * 100.0).clamp(0.0, 100.0)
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

/// File metadata captured during library scanning without extra filesystem syscalls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScannedLibraryDocumentMeta {
    pub modified_secs: Option<i64>,
    pub byte_len: Option<u64>,
}

/// Scanned state for one user-added root folder in the Document Library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedLibraryRoot {
    pub root_path: PathBuf,
    pub unavailable: bool,
    pub direct_documents: Vec<PathBuf>,
    pub subfolders: Vec<ScannedSubfolder>,
    pub document_meta: BTreeMap<PathBuf, ScannedLibraryDocumentMeta>,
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
    /// Pre-normalized keys for hidden documents so card rendering runs in O(1).
    pub hidden_keys: HashSet<String>,
}

mod scan_library_exclusions;
use self::scan_library_exclusions::is_link;
pub use self::scan_library_exclusions::{
    add_library_folder, build_document_library_model, build_document_library_model_with_sort,
    collect_all_scanned_paths, compile_library_matcher, confirmed_missing,
    context_menu_visibility_actions, extract_document_searchable_text, hide_documents,
    is_document_hidden, is_folder_collapsed, is_folder_showing_hidden, is_path_under_root,
    is_supported_library_document, library_path_eq, matcher_matches_text, normalize_library_key,
    reconcile_library_roots_quick, remove_library_folder, remove_library_section,
    scan_library_folders, scan_library_with_exclusions, scan_library_with_progress,
    search_library_content_batch, show_documents, sort_library_paths, toggle_folder_collapsed,
    toggle_folder_show_hidden,
};

/// Shared with the UI so the walker never has to enqueue one event per file.
#[derive(Default)]
pub struct LibraryScanProgress {
    pub documents: AtomicUsize,
    pub folders: AtomicUsize,
    pub cancelled: AtomicBool,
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
    hidden: HashSet<String>,
    show_hidden: HashSet<String>,
    collapsed: HashSet<String>,
    state: &'a DocumentLibraryState,
    filename_matcher: Option<&'a CompiledRegex>,
    content_matches: Option<&'a BTreeSet<PathBuf>>,
    sort_field: DocumentLibrarySortField,
    sort_direction: DocumentLibrarySortDirection,
    supports_status_tags: bool,
}

#[cfg(test)]
mod tests;
