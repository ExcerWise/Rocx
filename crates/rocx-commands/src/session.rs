//! Editor session ownership, incremental layout synchronization, IME composition, and snapshots.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use kurbo::{Point, Rect};
use rocx_contracts::{
    AuthorIdentity, CommandId, DocumentViewMode, EditorMode, EngineError, FontVariationCoord,
    GridConfig, ImportWarning, LanguageToolConfig, MarkupFilter, MarkupViewMode, NodeId,
    OpenTypeFeatureSettings, PageSpreadMode, PartId, PrintPreviewGrid, PrivacyAuditReport,
    PrivacyScrubOptions, PrivacyScrubReport, ProofRuleConfig, RedactionMark, RedactionPdfOptions,
    RedactionStyle, RedactionTarget, ResourceLimits, RevisionChangeId, RevisionId,
    SecretCredential, SecurityProviders, SplitViewMode, UiScale, UiThemePreference,
    WordCountMethod, ZoteroConfig,
};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_i18n::{Locale, TextDirection};
use rocx_io::{
    CancellationToken, ExportContext, ExportLossReport, ExportOptions, FlattenedPageBitmap,
    FormatId, FormatRegistry, ImportOptions, ImportResult, MarkdownSaveInspection,
    OdtSaveInspection, export_flattened_redacted_pdf, inspect_format_export_loss,
    inspect_hwpx_save_loss, inspect_markdown_save_loss, inspect_odt_save_loss,
};
use rocx_layout::{
    BlockBox, CaretPosition, CaretRect, CompatibilityProfile, DocumentLayout, FieldDateTime,
    HitTestResult, HitTestScope, IncrementalLayoutCache, IncrementalLayoutStats, LayoutOptions,
    MailMergePreviewData, MediaProbeMap, ParagraphBox, ProbedMediaInfo, SelectionRect,
    StyleCascade, ThemeCatalog, caret_at, hit_test, layout_document_incremental, probe_raster_dpi,
    probe_svg_dimensions, quantize_viewport_width_pt, selection_rects,
};
use rocx_paint_ir::{
    PaintOptions, PredecodedMediaCache, PredecodedMediaEntry, decode_raster_image,
    paint_document_layout, translate_svg_intrinsic,
};
use rocx_proof::{CustomDictionary, ProofEngine};
use rocx_recovery::{DocumentId, RecoveryHandle};
use rocx_render::{FontRegistryGlyphProvider, TileRequest, rasterize_page_tile};
use rocx_review::{RevisionInventory, TrackedAuthoringConfig, TrackedAuthoringEngine};
use rocx_sandbox::{SandboxPolicy, SandboxedDocumentLoader, SandboxedImportResult};
use rocx_store::ops::{find_element_in_part, find_element_indexed};
use rocx_store::{
    DEFAULT_HISTORY_LIMIT, DocumentProtectionEdit, ExpandedSubdocProjection, HeaderFooterKind,
    HeaderFooterType, HistoryGroup, ImpactClass, LifecycleOp, MAX_MAIL_MERGE_PREVIEW_WINDOW,
    MailMergeDataSourceKind, MailMergeDataset, ModelChange, NodeKind, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, OoxmlProperty, PackageKind, PartIndex, REL_TYPE_THEME, SelectionMark,
    StoreRejection, StoryScope, StyleOp, TargetMode, TransactionOptions, TransactionOrigin,
    TreeDocOp, TreePackageStore, XmlNamespace,
    audit_privacy_metadata as store_audit_privacy_metadata, collapse_expanded_master_package,
    extract_blocks_to_subdocument_package, is_valid_xml_text, list_comments, part_name_key,
    project_final_paragraph_text, project_paragraph_for_markup_mode, read_document_protection,
    read_mail_merge_settings, read_tracking_settings,
    scrub_privacy_metadata as store_scrub_privacy_metadata, settings_part_id, styles_part_id,
};
use rocx_versioning::{SnapshotInput, VersionDocKey, VersionStore, validate_source_display_name};
use serde::{Deserialize, Serialize};

use crate::clipboard::ClipboardPayload;
use crate::commands::{
    CanExecuteState, CommandOutcome, CommandRequest, builtin_registry, story_part,
};
use crate::error::CommandError;
use crate::limits::{DEFAULT_ZOOM, MAX_REDACTION_MARKS, MAX_ZOOM, MIN_ZOOM};
use crate::markup_map::{
    ParagraphOffsetMap, block_del_context_indexed, block_del_context_opt_index,
    find_element_opt_index, find_element_with_index, is_identity_projection_mode,
    paragraph_final_utf16_len, project_paragraph_text_in_context, project_paragraph_text_in_part,
    project_paragraph_text_opt_index,
};
use crate::policy::{AuditEvent, AuditEventKind, AuditSink, SessionPolicy};
use crate::sandbox::{PathSandbox, read_sandboxed_regular_file, write_atomic_bytes};
use crate::selection::{
    CaretDirection, CaretMoveContext, CaretMoveUnit, DocumentSelection, OrderedSelection,
};
use crate::word_count::count_words_in_text;

const MAX_TEXT_SUMMARY_DEPTH: usize = 256;
/// Minimum allowed split-view pane ratio (`20%`).
pub const MIN_SPLIT_RATIO: f64 = 0.20;
/// Maximum allowed split-view pane ratio (`80%`).
pub const MAX_SPLIT_RATIO: f64 = 0.80;
/// Default split-view pane ratio (`50%`).
pub const DEFAULT_SPLIT_RATIO: f64 = 0.50;
static NEXT_SESSION_DOC_SEQ: AtomicU64 = AtomicU64::new(1);
static NEXT_SIBLING_BACKUP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Switchable top-level desktop toolbar chrome architecture (`1` byte).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ChromeMode {
    /// Current Microsoft Word tabbed ribbon chrome.
    #[default]
    ModernRibbon,
    /// Traditional Word 2010 dropdown menus and compact toolbars.
    ClassicMenus,
}

impl ChromeMode {
    /// Returns the human-readable mode label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ModernRibbon => "Modern Ribbon",
            Self::ClassicMenus => "Classic Menus",
        }
    }
}

/// Active IME preedit state captured inside [`ImeCompositionState`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveImeComposition {
    /// Story scope holding the active preedit text.
    pub story: StoryScope,
    /// Owning OPC part path (`word/document.xml`, header, footer, or notes part).
    pub part_id: PartId,
    /// Paragraph holding the preedit span.
    pub paragraph_id: NodeId,
    /// Starting UTF-16 code-unit offset inside `paragraph_id`.
    pub start_utf16: u32,
    /// Current UTF-16 length of the preedit text inside `paragraph_id`.
    pub preedit_utf16_len: u32,
    /// Current preedit text.
    pub preedit_text: String,
    /// Caret UTF-16 offset relative to `start_utf16`.
    pub cursor_utf16_in_preedit: u32,
    /// Selection captured before composition began (restored on cancel).
    pub selection_before: DocumentSelection,
    /// Dirty state before composition began (restored on cancel if unchanged).
    pub was_dirty_before: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ActiveImeEntry {
    public: ActiveImeComposition,
    final_start_utf16: usize,
    final_preedit_len: usize,
    pending_run_props: Option<Vec<OoxmlProperty>>,
    pending_run_opentype: Option<OpenTypeFeatureSettings>,
    pending_run_variations: Option<Vec<FontVariationCoord>>,
}

/// Compact IME composition state (`<= 64` bytes on 64-bit).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ImeCompositionState {
    active: Option<Box<ActiveImeEntry>>,
}

impl ImeCompositionState {
    /// Creates an inactive IME composition state.
    #[must_use]
    pub const fn inactive() -> Self {
        Self { active: None }
    }

    /// Returns `true` when an IME composition is active.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Returns a reference to the active composition payload, if any.
    #[must_use]
    pub fn active(&self) -> Option<&ActiveImeComposition> {
        self.active.as_deref().map(|entry| &entry.public)
    }

    fn active_entry(&self) -> Option<&ActiveImeEntry> {
        self.active.as_deref()
    }

    fn set_entry(&mut self, entry: ActiveImeEntry) {
        self.active = Some(Box::new(entry));
    }

    fn take_entry(&mut self) -> Option<ActiveImeEntry> {
        self.active.take().map(|b| *b)
    }
}

/// Document source binding and dirty/save-as lifecycle metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentLifecycleState {
    /// Bound native `.docx`/`.dotx`/`.md`/`.odt` path (`None` for untitled documents and lossy imports).
    pub source_path: Option<PathBuf>,
    /// Optional source display filename retained for UI titles / AutoRecover metadata.
    pub display_name: Option<String>,
    /// Format from which the document was originally opened.
    pub opened_format: FormatId,
    /// `true` when imported from a lossy source (`.pdf` or unknown custom codec).
    pub lossy_source: bool,
    /// Enables periodic crash AutoRecover snapshots for this session.
    pub allow_autorecover: bool,
    /// `true` when uncommitted changes exist relative to `saved_revision`.
    pub dirty: bool,
    /// Revision identifier at open or most recent explicit save.
    pub saved_revision: RevisionId,
    /// Non-fatal diagnostics recorded during import.
    pub import_warnings: Vec<ImportWarning>,
}

mod init;

mod body_ops_against;

mod commit_ime_composition;

mod replace_loaded_document;

mod finish_sandboxed_open;

mod save_path_format;
pub use self::save_path_format::StyleRedactedParagraph;

mod snapshot;

mod commit_ime_ops;
use self::commit_ime_ops::{
    build_ime_model_change, build_sibling_backup_path, canonicalize_version_target_path,
    commit_ime_ops_in_store, extract_display_name, format_panic_payload,
    infer_save_format_from_path, inspect_save_loss_categories, merge_model_changes,
    next_session_document_id, opt_arc_ptr_eq, points_to_raster_pixels, remap_caret_endpoint,
    remap_paragraph_range_between_views, resolve_extension_hint, theme_part_root,
    try_restore_suspended_mark, validate_split_ratio, validate_zoom,
};
pub(crate) use self::commit_ime_ops::{
    build_selection_delete_ops_in_store, delete_non_collapsed_in_store,
    delete_non_collapsed_in_store_with_opts, is_native_editable_format,
};
pub use self::commit_ime_ops::{
    compute_package_text_summary, compute_package_text_summary_with_method,
    resolve_redaction_rects_for_layout, resolve_redaction_rects_for_layout_with_style,
};

mod tree_op_target;
#[cfg(test)]
use self::tree_op_target::validate_expanded_block_owners;
use self::tree_op_target::{
    capture_body_top_blocks, collect_tree_op_target_ids, is_potential_media_part,
    is_svg_media_payload, predecode_and_probe_media, reconcile_master_expansion_after_body_edit,
    remove_media_key_variants,
};
pub(crate) use self::tree_op_target::{
    collect_visible_para_text, is_skipped_visible_elem, run_has_vanish,
};

impl DocumentLifecycleState {
    /// Returns `true` when `Save` must route to `Save As` (untitled or lossy `.pdf`/custom import).
    #[must_use]
    pub fn requires_save_as(&self) -> bool {
        self.lossy_source
            || self.source_path.is_none()
            || !is_native_editable_format(&self.opened_format)
    }
}

/// Copied formatting state for Format Painter (`<= 96` bytes on 64-bit).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FormatPainterState {
    /// `true` while format painter mode is armed.
    pub active: bool,
    /// `true` when sticky (double-click) mode keeps painter armed across multiple applications.
    pub sticky: bool,
    /// Copied D8 run properties (`<w:rPr>` children).
    pub copied_run_props: Vec<OoxmlProperty>,
    /// Copied D8 paragraph properties (`<w:pPr>` children).
    pub copied_para_props: Vec<OoxmlProperty>,
}

pub(crate) struct SavePathOutcome {
    pub path: PathBuf,
    pub stripped_categories: Vec<String>,
    pub synced_from_markdown: bool,
    pub synced_from_odt: bool,
}

/// Summary of visible body words and characters (excluding `<w:vanish/>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TextCountSummary {
    /// Total UAX #29 Unicode words across visible body paragraphs.
    pub word_count: usize,
    /// Total visible characters including spaces.
    pub char_count: usize,
    /// Total visible non-whitespace characters.
    pub char_count_no_spaces: usize,
}

/// Configuration used to initialize an [`EditorSession`].
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Optional stable recovery document ID (`[A-Za-z0-9_-]{1,64}`).
    pub document_id: Option<DocumentId>,
    /// Optional shared [`FontRegistry`] instance (preferred when sharing across multiple windows).
    pub font_registry: Option<Arc<FontRegistry>>,
    /// Font discovery policy used when `font_registry` is `None`.
    pub discovery_mode: DiscoveryMode,
    /// Optional shared [`FormatRegistry`] instance (`with_builtin_codecs()` by default).
    pub format_registry: Option<Arc<FormatRegistry>>,
    /// Initial UI localization catalog.
    pub locale: Locale,
    /// Initial desktop toolbar chrome mode.
    pub chrome_mode: ChromeMode,
    /// Initial document canvas view mode.
    pub view_mode: DocumentViewMode,
    /// Initial multi-page spread mode.
    pub page_spread_mode: PageSpreadMode,
    /// Initial hide-whitespace state for `PrintLayout` + `SinglePage`.
    pub hide_whitespace: bool,
    /// Initial desktop UI theme preference.
    pub ui_theme_preference: UiThemePreference,
    /// Initial dark-canvas preference.
    pub dark_canvas: bool,
    /// Initial page gridlines overlay toggle.
    pub show_gridlines: bool,
    /// Initial snap-to-grid toggle.
    pub snap_to_grid: bool,
    /// Initial baseline grid overlay toggle.
    pub show_baseline_grid: bool,
    /// Initial page/table boundaries overlay toggle.
    pub show_boundaries: bool,
    /// Initial page gridlines and baseline grid spacing configuration.
    pub grid_config: GridConfig,
    /// Initial independent UI chrome scaling multiplier (`0.75..=2.00`).
    pub ui_scale: UiScale,
    /// Initial Style Spotlight margin overlay toggle.
    pub show_style_spotlight: bool,
    /// Initial Language Tags margin badge & background overlay toggle.
    pub show_language_tags: bool,
    /// Initial Modern Ribbon collapsed strip toggle.
    pub ribbon_collapsed: bool,
    /// Initial word counting method (`WordCountMethod::Uax29` by default).
    pub word_count_method: WordCountMethod,
    /// Initial viewport zoom multiplier (`0.20..=6.0`).
    pub zoom: f64,
    /// Enables crash AutoRecover snapshots when `recovery` is supplied.
    pub allow_autorecover: bool,
    /// Optional background AutoRecover worker handle.
    pub recovery: Option<RecoveryHandle>,
    /// Optional deterministic timestamp for `DATE` / `TIME` fields.
    pub reference_datetime: Option<FieldDateTime>,
    /// Resource limits applied to import/export and command processing.
    pub resource_limits: ResourceLimits,
    /// Path confinement policy applied to filesystem reads and writes.
    pub sandbox: PathSandbox,
    /// Active reviewer identity attached to newly authored tracked changes and comments.
    pub author: AuthorIdentity,
    /// Optional explicit ISO-8601 UTC timestamp overriding the system clock for tracked edits.
    pub date_override: Option<String>,
    /// Initial revision markup display mode (`NoMarkup` by default).
    pub markup_mode: MarkupViewMode,
    /// Initial revision and comment visibility filter.
    pub markup_filter: MarkupFilter,
    /// Optional local profile version store for "Keep Standard" auto-save snapshots.
    pub version_store: Option<Arc<VersionStore>>,
    /// Optional shared [`SandboxedDocumentLoader`] for out-of-process untrusted document imports.
    pub sandbox_loader: Option<Arc<SandboxedDocumentLoader>>,
    /// Optional open-core security extension providers (defaults to `format_registry`'s providers).
    pub security_providers: Option<SecurityProviders>,
    /// Non-secret Zotero integration configuration.
    pub zotero_config: ZoteroConfig,
    /// Optional Zotero Web API key wrapped in a zeroizing [`SecretCredential`] (never snapshotted).
    pub zotero_api_key: Option<SecretCredential>,
    /// Optional profile directory used to locate `<profile>/csl/` cached styles and locales.
    pub zotero_profile_dir: Option<PathBuf>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            document_id: None,
            font_registry: None,
            discovery_mode: DiscoveryMode::BundledOnly,
            format_registry: None,
            locale: Locale::En,
            chrome_mode: ChromeMode::ModernRibbon,
            view_mode: DocumentViewMode::PrintLayout,
            page_spread_mode: PageSpreadMode::SinglePage,
            hide_whitespace: false,
            ui_theme_preference: UiThemePreference::System,
            dark_canvas: false,
            show_gridlines: false,
            snap_to_grid: false,
            show_baseline_grid: false,
            show_boundaries: false,
            grid_config: GridConfig::default(),
            ui_scale: UiScale::default(),
            show_style_spotlight: false,
            show_language_tags: false,
            ribbon_collapsed: false,
            word_count_method: WordCountMethod::Uax29,
            zoom: DEFAULT_ZOOM,
            allow_autorecover: true,
            recovery: None,
            reference_datetime: None,
            resource_limits: ResourceLimits::DEFAULT,
            sandbox: PathSandbox::unrestricted(),
            author: AuthorIdentity {
                name: "Author".to_owned(),
                initials: "A".to_owned(),
            },
            date_override: None,
            markup_mode: MarkupViewMode::NoMarkup,
            markup_filter: MarkupFilter::default(),
            version_store: None,
            sandbox_loader: None,
            security_providers: None,
            zotero_config: ZoteroConfig::default(),
            zotero_api_key: None,
            zotero_profile_dir: None,
        }
    }
}

/// Read-only UI snapshot of an [`EditorSession`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSnapshot {
    /// Active recovery/session document identifier.
    pub document_id: String,
    /// Current monotonic package revision identifier.
    pub revision: RevisionId,
    /// `true` when unsaved edits exist relative to `saved_revision`.
    pub dirty: bool,
    /// `true` when `Save` must prompt for `Save As`.
    pub requires_save_as: bool,
    /// Bound native file path, if any.
    pub source_path: Option<PathBuf>,
    /// Format identifier string from which the document was opened.
    pub opened_format_id: String,
    /// `true` when opened from a lossy format (`.md` / `.pdf`).
    pub lossy_source: bool,
    /// Current viewport zoom factor (`1.0 == 100%`).
    pub zoom: f64,
    /// Active toolbar chrome mode (`ModernRibbon` or `ClassicMenus`).
    pub chrome_mode: ChromeMode,
    /// Active document canvas view mode.
    pub view_mode: DocumentViewMode,
    /// Active multi-page spread mode.
    pub page_spread_mode: PageSpreadMode,
    /// `true` when page header/footer whitespace is collapsed in `PrintLayout` + `SinglePage`.
    pub hide_whitespace: bool,
    /// `true` when distraction-free full-screen view is active.
    pub full_screen: bool,
    /// `true` when any split-pane editing layout is active.
    pub split_view: bool,
    /// Active split-pane layout mode (`None`, `TopBottom`, or `SideBySide`).
    #[serde(default)]
    pub split_view_mode: SplitViewMode,
    /// Clamped primary-pane split ratio (`0.20..=0.80`).
    pub split_view_ratio: f64,
    /// Active sheet grid density in `PrintPreview`.
    pub print_preview_grid: PrintPreviewGrid,
    /// Active desktop UI theme preference.
    pub ui_theme_preference: UiThemePreference,
    /// `true` when dark-canvas rendering is enabled.
    pub dark_canvas: bool,
    /// `true` when page gridlines overlay is visible.
    pub show_gridlines: bool,
    /// `true` when object drag/resize snaps to the page grid.
    pub snap_to_grid: bool,
    /// `true` when baseline grid overlay is visible.
    pub show_baseline_grid: bool,
    /// `true` when page/table boundaries overlay is visible.
    pub show_boundaries: bool,
    /// Active page gridlines and baseline grid spacing configuration.
    pub grid_config: GridConfig,
    /// Independent UI chrome scale multiplier (`0.75..=2.00`).
    pub ui_scale: UiScale,
    /// `true` when Style Spotlight margin overlay is active.
    pub show_style_spotlight: bool,
    /// `true` when Language Tags overlay is active.
    #[serde(default)]
    pub show_language_tags: bool,
    /// `true` when Content Control / Form Design Mode frames are shown on canvas.
    #[serde(default)]
    pub form_design_mode: bool,
    /// `true` when Modern Ribbon commands strip is collapsed.
    pub ribbon_collapsed: bool,
    /// Active UI localization catalog locale.
    pub locale: Locale,
    /// Horizontal UI chrome reading direction for `locale`.
    pub direction: TextDirection,
    /// Active document selection.
    pub selection: DocumentSelection,
    /// `true` while an IME composition sequence is active.
    pub is_composing: bool,
    /// `true` while format painter mode is armed.
    pub format_painter_active: bool,
    /// Total laid-out pages (`0` before first `ensure_layout()` or after unlaid-out edits).
    pub page_count: usize,
    /// Zero-based page index containing the focus caret in the cached layout, if laid out.
    pub current_page_index: Option<usize>,
    /// Total visible word count across the main document body (excluding `<w:vanish/>`).
    pub word_count: usize,
    /// Active word counting method used for [`Self::word_count`].
    #[serde(default)]
    pub word_count_method: WordCountMethod,
    /// Total visible character count including spaces (excluding `<w:vanish/>`).
    pub char_count: usize,
    /// Total visible character count excluding whitespace and `<w:vanish/>`.
    pub char_count_no_spaces: usize,
    /// `true` when undo is available.
    pub can_undo: bool,
    /// `true` when redo is available.
    pub can_redo: bool,
    /// `true` when `<w:trackRevisions/>` or `trackedChanges` protection is active.
    pub track_revisions: bool,
    /// Active layout and selection revision markup display mode.
    pub markup_mode: MarkupViewMode,
    /// Active tracked change identifier selected in the review pane, if any.
    pub active_change_id: Option<RevisionChangeId>,
    /// Active comment identifier selected in the comments pane, if any.
    pub active_comment_id: Option<String>,
    /// Effective interactive authoring mode (`Editing`, `Reviewing`, or `Viewing`).
    #[serde(default)]
    pub editor_mode: EditorMode,
    /// `true` when the Reviewing Changes pane is open.
    pub reviewing_pane_open: bool,
    /// `true` when the Comments pane is open.
    pub comments_pane_open: bool,
    /// `true` when the Version History pane is open.
    pub version_history_pane_open: bool,
    /// `true` when the Redaction pane is open.
    #[serde(default)]
    pub redaction_pane_open: bool,
}

/// Live state for one expanded subdocument inside an [`EditorSession`].
#[derive(Debug, Clone)]
pub struct ExpandedSubdocState {
    pub rel_id: String,
    pub target_path: String,
    pub resolved_path: PathBuf,
    pub locked: bool,
    pub os_read_only: bool,
    pub dirty: bool,
    pub original_package: OoxmlPackage,
    pub owned_block_ids: Vec<NodeId>,
    pub leading_break_id: Option<NodeId>,
    pub trailing_break_id: Option<NodeId>,
}

/// Live master document expansion state and collapsed lock overrides on an [`EditorSession`].
#[derive(Debug, Clone, Default)]
pub struct MasterExpansionState {
    pub expanded: bool,
    pub entries: Vec<ExpandedSubdocState>,
    pub collapsed_locks: BTreeMap<String, bool>,
}

impl MasterExpansionState {
    pub(crate) fn projections(&self) -> Vec<ExpandedSubdocProjection> {
        self.entries
            .iter()
            .map(|e| ExpandedSubdocProjection {
                rel_id: e.rel_id.clone(),
                target_path: e.target_path.clone(),
                block_ids: e.owned_block_ids.clone(),
                leading_break_id: e.leading_break_id,
                trailing_break_id: e.trailing_break_id,
            })
            .collect()
    }
}

/// Stateful Layer 4 document editing session owning store, layout, proofing, selection, and lifecycle.
pub struct EditorSession {
    store: TreePackageStore,
    fonts: Arc<FontRegistry>,
    measurer: ShapedTextMeasurer,
    proof: ProofEngine,
    layout_cache: IncrementalLayoutCache,
    layout: Option<Arc<DocumentLayout>>,
    layout_revision: Option<RevisionId>,
    layout_dirty: bool,
    pending_layout_change: Option<ModelChange>,
    format_registry: Arc<FormatRegistry>,
    security_providers: SecurityProviders,
    recovery: Option<RecoveryHandle>,
    document_id: DocumentId,
    locale: Locale,
    direction_override: Option<TextDirection>,
    chrome_mode: ChromeMode,
    view_mode: DocumentViewMode,
    viewport_width_pt: Option<u32>,
    page_spread_mode: PageSpreadMode,
    hide_whitespace: bool,
    full_screen: bool,
    split_view_mode: SplitViewMode,
    split_view_ratio: f64,
    print_preview_grid: PrintPreviewGrid,
    ui_theme_preference: UiThemePreference,
    dark_canvas: bool,
    show_gridlines: bool,
    snap_to_grid: bool,
    show_baseline_grid: bool,
    show_boundaries: bool,
    grid_config: GridConfig,
    ui_scale: UiScale,
    show_style_spotlight: bool,
    show_language_tags: bool,
    form_design_mode: bool,
    ribbon_collapsed: bool,
    zoom: f64,
    reference_datetime: Option<FieldDateTime>,
    resource_limits: ResourceLimits,
    sandbox: PathSandbox,
    author: AuthorIdentity,
    date_override: Option<String>,
    markup_mode: MarkupViewMode,
    markup_filter: MarkupFilter,
    active_change_id: Option<RevisionChangeId>,
    active_comment_id: Option<String>,
    viewing_mode: bool,
    reviewing_pane_open: bool,
    comments_pane_open: bool,
    version_history_pane_open: bool,
    redaction_pane_open: bool,
    version_store: Option<Arc<VersionStore>>,
    pending_compare_package: Option<OoxmlPackage>,
    last_versioning_warning: Option<String>,
    last_signature_warning: Option<String>,
    selection: DocumentSelection,
    hf_context: Option<(usize, HeaderFooterKind, HeaderFooterType)>,
    ime: ImeCompositionState,
    format_painter: FormatPainterState,
    pending_run_props: Option<Vec<OoxmlProperty>>,
    pending_run_opentype: Option<OpenTypeFeatureSettings>,
    pending_run_variations: Option<Vec<FontVariationCoord>>,
    last_clipboard: Option<Arc<ClipboardPayload>>,
    lifecycle: DocumentLifecycleState,
    redaction_marks: Vec<RedactionMark>,
    suspended_redaction_marks: Vec<SuspendedRedactionMark>,
    next_redaction_id: u64,
    text_summary_rev: RevisionId,
    text_summary: TextCountSummary,
    word_count_method: WordCountMethod,
    cached_cascade: OnceLock<CachedStyleCascade>,
    suppress_recovery_notify: bool,
    original_source_bytes: Option<(Vec<u8>, FormatId)>,
    sibling_original_backup: Option<PathBuf>,
    original_preserved_for_edit: bool,
    sandbox_loader: Arc<SandboxedDocumentLoader>,
    predecoded_media: Option<Arc<PredecodedMediaCache>>,
    preprobed_media: Option<Arc<MediaProbeMap>>,
    strict_sandbox_media: bool,
    policy: SessionPolicy,
    audit_sink: Option<Arc<dyn AuditSink>>,
    query_cache: Mutex<SessionQueryCache>,
    master_expansion: MasterExpansionState,
    master_expansion_undo: VecDeque<SessionHistoryEntry>,
    master_expansion_redo: VecDeque<SessionHistoryEntry>,
    last_master_history_group: Option<(StoryScope, HistoryGroup)>,
    mail_merge: SessionMailMergeState,
    zotero_config: ZoteroConfig,
    zotero_api_key: Option<SecretCredential>,
    zotero_profile_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SessionMailMergeState {
    pub(crate) dataset: Option<Arc<MailMergeDataset>>,
    pub(crate) source_path: Option<String>,
    pub(crate) source_kind: Option<MailMergeDataSourceKind>,
    pub(crate) preview_record: Option<usize>,
    pub(crate) preview_cache: Option<MailMergePreviewData>,
}

#[derive(Default)]
struct SessionQueryCache {
    revision: Option<RevisionId>,
    revision_inventory: Option<Arc<RevisionInventory>>,
    has_comments: Option<bool>,
    has_any_picture_drawing: Option<bool>,
    style_heading_fallbacks: Option<Arc<BTreeMap<String, u8>>>,
}

impl SessionQueryCache {
    fn sync_revision(&mut self, rev: RevisionId) {
        if self.revision != Some(rev) {
            self.revision = Some(rev);
            self.revision_inventory = None;
            self.has_comments = None;
            self.has_any_picture_drawing = None;
            self.style_heading_fallbacks = None;
        }
    }
}

struct CachedStyleCascade {
    styles_root: Option<Arc<OoxmlElement>>,
    settings_root: Option<Arc<OoxmlElement>>,
    theme_root: Option<Arc<OoxmlElement>>,
    cascade: Arc<StyleCascade>,
}

impl Drop for EditorSession {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        if !self.lifecycle.dirty
            && let Some(backup_path) = self.sibling_original_backup.take()
        {
            let _ = std::fs::remove_file(backup_path);
        }
        if let Some(handle) = &self.recovery {
            let _ = handle.unregister_document(&self.document_id);
        }
    }
}

struct SessionMutationBackup {
    store: TreePackageStore,
    layout: Option<Arc<DocumentLayout>>,
    layout_revision: Option<RevisionId>,
    layout_dirty: bool,
    pending_layout_change: Option<ModelChange>,
    locale: Locale,
    direction_override: Option<TextDirection>,
    chrome_mode: ChromeMode,
    view_mode: DocumentViewMode,
    viewport_width_pt: Option<u32>,
    page_spread_mode: PageSpreadMode,
    hide_whitespace: bool,
    full_screen: bool,
    split_view_mode: SplitViewMode,
    split_view_ratio: f64,
    print_preview_grid: PrintPreviewGrid,
    ui_theme_preference: UiThemePreference,
    dark_canvas: bool,
    show_gridlines: bool,
    snap_to_grid: bool,
    show_baseline_grid: bool,
    show_boundaries: bool,
    grid_config: GridConfig,
    ui_scale: UiScale,
    show_style_spotlight: bool,
    show_language_tags: bool,
    form_design_mode: bool,
    ribbon_collapsed: bool,
    zoom: f64,
    author: AuthorIdentity,
    date_override: Option<String>,
    markup_mode: MarkupViewMode,
    markup_filter: MarkupFilter,
    active_change_id: Option<RevisionChangeId>,
    active_comment_id: Option<String>,
    viewing_mode: bool,
    reviewing_pane_open: bool,
    comments_pane_open: bool,
    version_history_pane_open: bool,
    redaction_pane_open: bool,
    pending_compare_package: Option<OoxmlPackage>,
    last_versioning_warning: Option<String>,
    last_signature_warning: Option<String>,
    selection: DocumentSelection,
    hf_context: Option<(usize, HeaderFooterKind, HeaderFooterType)>,
    ime: ImeCompositionState,
    format_painter: FormatPainterState,
    pending_run_props: Option<Vec<OoxmlProperty>>,
    pending_run_opentype: Option<OpenTypeFeatureSettings>,
    pending_run_variations: Option<Vec<FontVariationCoord>>,
    last_clipboard: Option<Arc<ClipboardPayload>>,
    lifecycle: DocumentLifecycleState,
    redaction_marks: Vec<RedactionMark>,
    suspended_redaction_marks: Vec<SuspendedRedactionMark>,
    next_redaction_id: u64,
    text_summary_rev: RevisionId,
    text_summary: TextCountSummary,
    proof_custom_dict: CustomDictionary,
    proof_ignored_words: CustomDictionary,
    proof_rule_config: ProofRuleConfig,
    proof_ignored_rules: BTreeSet<String>,
    proof_languagetool_config: LanguageToolConfig,
    sandbox: PathSandbox,
    master_expansion: MasterExpansionState,
    master_expansion_undo: VecDeque<SessionHistoryEntry>,
    master_expansion_redo: VecDeque<SessionHistoryEntry>,
    last_master_history_group: Option<(StoryScope, HistoryGroup)>,
    mail_merge: SessionMailMergeState,
    zotero_config: ZoteroConfig,
    zotero_api_key: Option<SecretCredential>,
    zotero_profile_dir: Option<PathBuf>,
}

#[derive(Debug, Clone)]
struct SuspendedRedactionMark {
    source_mode: MarkupViewMode,
    source_filter: MarkupFilter,
    source_revision: RevisionId,
    mark: RedactionMark,
}

struct ViewTransition<'a> {
    from_mode: MarkupViewMode,
    from_filter: &'a MarkupFilter,
    to_mode: MarkupViewMode,
    to_filter: &'a MarkupFilter,
}

struct InitSessionArgs {
    package: OoxmlPackage,
    source_path: Option<PathBuf>,
    original_bytes: Option<(Vec<u8>, FormatId)>,
    display_name: Option<String>,
    opened_format: FormatId,
    lossy_source: bool,
    import_warnings: Vec<ImportWarning>,
    config: SessionConfig,
}

#[derive(Clone, Copy)]
pub(crate) struct TrackedDeleteView<'a> {
    pub(crate) mode: MarkupViewMode,
    pub(crate) filter: &'a MarkupFilter,
    pub(crate) tracked: Option<&'a TrackedAuthoringConfig>,
}

struct MultiParaDeletePlan {
    part_id: PartId,
    start_para: NodeId,
    start_final_caret: usize,
    start_tail_ranges: Vec<(usize, usize)>,
    mid_blocks: Vec<(NodeId, NodeKind, usize)>,
    end_para: NodeId,
    end_head_ranges: Vec<(usize, usize)>,
}

struct ImeModelChangeSpec {
    from_revision: RevisionId,
    to_revision: RevisionId,
    story: StoryScope,
    part_id: PartId,
    paragraph_id: NodeId,
    selection: Option<SelectionMark>,
    multi_para: bool,
}

struct ImeCommitOps<'a> {
    story: &'a StoryScope,
    part_id: &'a PartId,
    paragraph_id: NodeId,
    insert_off: usize,
    text: &'a str,
    pending: Option<&'a [OoxmlProperty]>,
    pending_opentype: Option<&'a OpenTypeFeatureSettings>,
    pending_variations: Option<&'a [FontVariationCoord]>,
    tracked: Option<&'a TrackedAuthoringConfig>,
}

/// Session data associated with one store history step. Only a successful
/// redaction application consumes marks. Ordinary edits leave this list empty.
#[derive(Clone, Debug)]
struct SessionHistoryEntry {
    master: MasterExpansionState,
    applied_marks: Vec<RedactionMark>,
    marks_before: Option<Vec<RedactionMark>>,
    marks_after: Option<Vec<RedactionMark>>,
}

#[cfg(test)]
mod tests;
