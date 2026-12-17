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
    StyleCascade, ThemeCatalog,
    caret_at, hit_test, layout_document_incremental, probe_raster_dpi, probe_svg_dimensions,
    quantize_viewport_width_pt, selection_rects,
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
    MailMergeDataSourceKind, MailMergeDataset, ModelChange, NodeKind, OoxmlElement,
    OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlProperty, PackageKind, PartIndex, REL_TYPE_THEME,
    SelectionMark, StoreRejection, StoryScope, StyleOp, TargetMode, TransactionOptions,
    TransactionOrigin, TreeDocOp, TreePackageStore, XmlNamespace,
    audit_privacy_metadata as store_audit_privacy_metadata, collapse_expanded_master_package,
    extract_blocks_to_subdocument_package, is_valid_xml_text, list_comments, part_name_key,
    project_final_paragraph_text, project_paragraph_for_markup_mode, read_document_protection,
    read_mail_merge_settings, read_tracking_settings,
    scrub_privacy_metadata as store_scrub_privacy_metadata, settings_part_id, styles_part_id,
};
use rocx_versioning::{SnapshotInput, VersionDocKey, VersionStore, validate_source_display_name};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::clipboard::ClipboardPayload;
use crate::commands::{
    CanExecuteState, CommandOutcome, CommandRequest, builtin_registry, story_part,
};
use crate::error::CommandError;
use crate::policy::{AuditEvent, AuditEventKind, AuditSink, SessionPolicy};
use crate::limits::{DEFAULT_ZOOM, MAX_REDACTION_MARKS, MAX_ZOOM, MIN_ZOOM};
use crate::markup_map::{
    ParagraphOffsetMap, block_del_context_indexed, block_del_context_opt_index,
    find_element_opt_index, find_element_with_index, is_identity_projection_mode,
    paragraph_final_utf16_len, project_paragraph_text_in_context, project_paragraph_text_in_part,
    project_paragraph_text_opt_index,
};
use crate::sandbox::{PathSandbox, read_sandboxed_regular_file, write_atomic_bytes};
use crate::selection::{
    CaretDirection, CaretMoveContext, CaretMoveUnit, DocumentSelection, OrderedSelection,
};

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

/// Returns `true` when `fmt` is a natively editable and directly saveable document format.
#[must_use]
pub(crate) const fn is_native_editable_format(fmt: &FormatId) -> bool {
    matches!(
        fmt,
        FormatId::Docx
            | FormatId::Dotx
            | FormatId::Docm
            | FormatId::Dotm
            | FormatId::Markdown
            | FormatId::Odt
            | FormatId::Fodt
            | FormatId::Hwpx
    )
}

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
    master_expansion_undo: VecDeque<MasterExpansionState>,
    master_expansion_redo: VecDeque<MasterExpansionState>,
    last_master_history_group: Option<(StoryScope, HistoryGroup)>,
    mail_merge: SessionMailMergeState,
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

fn theme_part_root(pkg: &OoxmlPackage) -> Option<&Arc<OoxmlElement>> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_THEME
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(&part.root);
        }
    }
    PartId::new("word/theme/theme1.xml")
        .ok()
        .and_then(|id| pkg.part(&id))
        .map(|p| &p.root)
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

fn infer_save_format_from_path(path: &Path) -> FormatId {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("dotx") => FormatId::Dotx,
        Some("docm") => FormatId::Docm,
        Some("dotm") => FormatId::Dotm,
        Some("md" | "markdown") => FormatId::Markdown,
        Some("odt") => FormatId::Odt,
        Some("fodt") => FormatId::Fodt,
        Some("hwpx") => FormatId::Hwpx,
        _ => FormatId::Docx,
    }
}

impl EditorSession {
    /// Creates a blank untitled [`EditorSession`].
    pub fn new_blank(config: SessionConfig) -> Result<Self, CommandError> {
        Self::from_package(OoxmlPackage::new_blank(), None, config)
    }

    /// Creates an [`EditorSession`] around an existing [`OoxmlPackage`].
    pub fn from_package(
        package: OoxmlPackage,
        source_path: Option<PathBuf>,
        config: SessionConfig,
    ) -> Result<Self, CommandError> {
        let opened_format = match package.package_kind() {
            PackageKind::Template => FormatId::Dotx,
            PackageKind::MacroTemplate => FormatId::Dotm,
            PackageKind::Document => FormatId::Docx,
            PackageKind::MacroDocument => FormatId::Docm,
        };
        let display_name = extract_display_name(source_path.as_deref());
        Self::init_internal(InitSessionArgs {
            package,
            source_path,
            original_bytes: None,
            display_name,
            opened_format,
            lossy_source: false,
            import_warnings: Vec::new(),
            config,
        })
    }

    /// Creates an [`EditorSession`] from a [`rocx_io::ImportResult`].
    ///
    /// Lossy formats (`.pdf` and unknown custom codecs) and `.dotx` templates opened as new
    /// documents never bind `source_path` for destructive overwrite, so [`Self::requires_save_as`]
    /// returns `true`. Native formats (`.docx`, `.dotx`, `.md`, `.odt`) bind when `source_path` is set.
    pub fn from_import_result(
        result: ImportResult,
        source_path: Option<PathBuf>,
        config: SessionConfig,
    ) -> Result<Self, CommandError> {
        Self::from_import_result_with_bytes(result, source_path, None, config)
    }

    /// Creates an [`EditorSession`] from a [`SandboxedImportResult`] while retaining `original_bytes`
    /// and enforcing strict pre-decoded sandbox media/font verification.
    pub fn from_sandboxed_import_with_bytes(
        sandboxed: SandboxedImportResult,
        source_path: Option<PathBuf>,
        original_bytes: Option<Vec<u8>>,
        config: SessionConfig,
    ) -> Result<Self, CommandError> {
        let predecoded = Arc::clone(&sandboxed.predecoded_media);
        let preprobed = Arc::clone(&sandboxed.preprobed_media);
        let embedded_fonts = sandboxed.validated_embedded_fonts;
        let mut session = Self::from_import_result_with_bytes(
            sandboxed.import,
            source_path,
            original_bytes,
            config,
        )?;
        session.install_sandboxed_media_and_fonts(predecoded, preprobed, &embedded_fonts);
        Ok(session)
    }

    /// Creates an [`EditorSession`] from a [`rocx_io::ImportResult`] while retaining the untouched
    /// source file `original_bytes` so an original backup copy stays on disk while editing.
    pub fn from_import_result_with_bytes(
        result: ImportResult,
        source_path: Option<PathBuf>,
        original_bytes: Option<Vec<u8>>,
        config: SessionConfig,
    ) -> Result<Self, CommandError> {
        let display_name = extract_display_name(source_path.as_deref());
        let is_native = is_native_editable_format(&result.format);
        let is_lossy = !is_native
            || (result.lossy_source
                && matches!(
                    result.format,
                    FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
                ));
        let is_template_as_new_doc = matches!(result.format, FormatId::Dotx | FormatId::Dotm)
            && result.package.package_kind() == PackageKind::Document;

        let (bound_path, opened_format, lossy_source) = if is_lossy {
            (None, result.format, true)
        } else if is_template_as_new_doc {
            (None, FormatId::Docx, false)
        } else {
            (source_path, result.format, false)
        };

        let retained_bytes = bound_path
            .as_ref()
            .and(original_bytes)
            .map(|bytes| (bytes, opened_format.clone()));

        Self::init_internal(InitSessionArgs {
            package: result.package,
            source_path: bound_path,
            original_bytes: retained_bytes,
            display_name,
            opened_format,
            lossy_source,
            import_warnings: result.warnings,
            config,
        })
    }

    fn init_internal(args: InitSessionArgs) -> Result<Self, CommandError> {
        let zoom = validate_zoom(args.config.zoom)?;
        let document_id = match args.config.document_id {
            Some(id) => id,
            None => next_session_document_id()?,
        };
        let mut initial_original_preserved = false;
        if let Some(handle) = &args.config.recovery {
            handle.register_document(
                document_id.clone(),
                args.display_name.clone(),
                args.config.allow_autorecover,
            )?;
            if args.source_path.is_some()
                && let Some((ref bytes, ref fmt)) = args.original_bytes
                && handle
                    .preserve_original(
                        &document_id,
                        bytes,
                        fmt.as_str(),
                        args.display_name.as_deref(),
                    )
                    .is_ok()
            {
                initial_original_preserved = true;
            }
        }

        let fonts = args
            .config
            .font_registry
            .unwrap_or_else(|| Arc::new(FontRegistry::new(args.config.discovery_mode)));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let format_registry = args
            .config
            .format_registry
            .unwrap_or_else(|| Arc::new(FormatRegistry::with_builtin_codecs()));
        let security_providers = args
            .config
            .security_providers
            .unwrap_or_else(|| format_registry.security_providers().clone());
        let sandbox_loader = args
            .config
            .sandbox_loader
            .unwrap_or_else(|| Arc::new(SandboxedDocumentLoader::new()));

        let mut store = TreePackageStore::new(args.package);
        store.set_signature_provider(Some(Arc::clone(&security_providers.signature)));
        if fonts.mode() == DiscoveryMode::BundledAndSystem {
            let doc_fonts = rocx_store::collect_document_font_families(store.package());
            let _ = fonts.prewarm_families(&doc_fonts);
        }
        let initial_rev = store.revision();
        let main_part_id = store.package().main_part_id().clone();
        let first_para = store
            .body()
            .index()
            .paragraphs()
            .first()
            .copied()
            .unwrap_or(NodeId(0));
        let selection = DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: first_para,
                utf16_offset: 0,
            },
        );
        let text_summary = compute_package_text_summary(store.package());

        Ok(Self {
            store,
            fonts,
            measurer,
            proof: ProofEngine::with_default_packs_and_rules(),
            layout_cache: IncrementalLayoutCache::new(),
            layout: None,
            layout_revision: None,
            layout_dirty: true,
            pending_layout_change: None,
            format_registry,
            security_providers,
            recovery: args.config.recovery,
            document_id,
            locale: args.config.locale,
            direction_override: None,
            chrome_mode: args.config.chrome_mode,
            view_mode: args.config.view_mode,
            viewport_width_pt: None,
            page_spread_mode: args.config.page_spread_mode,
            hide_whitespace: args.config.hide_whitespace,
            full_screen: false,
            split_view_mode: SplitViewMode::None,
            split_view_ratio: DEFAULT_SPLIT_RATIO,
            print_preview_grid: PrintPreviewGrid::Single,
            ui_theme_preference: args.config.ui_theme_preference,
            dark_canvas: args.config.dark_canvas,
            show_gridlines: args.config.show_gridlines,
            snap_to_grid: args.config.snap_to_grid,
            show_baseline_grid: args.config.show_baseline_grid,
            show_boundaries: args.config.show_boundaries,
            grid_config: args.config.grid_config.sanitized(),
            ui_scale: args.config.ui_scale.sanitized(),
            show_style_spotlight: args.config.show_style_spotlight,
            show_language_tags: args.config.show_language_tags,
            form_design_mode: false,
            ribbon_collapsed: args.config.ribbon_collapsed,
            zoom,
            reference_datetime: args.config.reference_datetime,
            resource_limits: args.config.resource_limits,
            sandbox: args.config.sandbox,
            author: args.config.author,
            date_override: args.config.date_override,
            markup_mode: args.config.markup_mode,
            markup_filter: args.config.markup_filter,
            active_change_id: None,
            active_comment_id: None,
            viewing_mode: false,
            reviewing_pane_open: false,
            comments_pane_open: false,
            version_history_pane_open: false,
            version_store: args.config.version_store,
            pending_compare_package: None,
            last_versioning_warning: None,
            last_signature_warning: None,
            selection,
            hf_context: None,
            ime: ImeCompositionState::inactive(),
            format_painter: FormatPainterState::default(),
            pending_run_props: None,
            pending_run_opentype: None,
            pending_run_variations: None,
            last_clipboard: None,
            lifecycle: DocumentLifecycleState {
                source_path: args.source_path,
                display_name: args.display_name,
                opened_format: args.opened_format,
                lossy_source: args.lossy_source,
                allow_autorecover: args.config.allow_autorecover,
                dirty: false,
                saved_revision: initial_rev,
                import_warnings: args.import_warnings,
            },
            redaction_marks: Vec::new(),
            suspended_redaction_marks: Vec::new(),
            next_redaction_id: 1,
            text_summary_rev: initial_rev,
            text_summary,
            cached_cascade: OnceLock::new(),
            suppress_recovery_notify: false,
            original_source_bytes: args.original_bytes,
            sibling_original_backup: None,
            original_preserved_for_edit: initial_original_preserved,
            sandbox_loader,
            predecoded_media: None,
            preprobed_media: None,
            strict_sandbox_media: false,
            policy: SessionPolicy::default(),
            audit_sink: None,
            query_cache: Mutex::new(SessionQueryCache::default()),
            master_expansion: MasterExpansionState::default(),
            master_expansion_undo: VecDeque::new(),
            master_expansion_redo: VecDeque::new(),
            last_master_history_group: None,
            mail_merge: SessionMailMergeState::default(),
        })
    }

    /// Ensures layout is synchronized with the active revision and returns `&DocumentLayout`.
    pub fn ensure_layout(&mut self) -> Result<&DocumentLayout, CommandError> {
        let rev = self.store.revision();
        if self.layout.is_some() && !self.layout_dirty && self.layout_revision == Some(rev) {
            return Ok(self.layout.as_deref().expect("checked is_some"));
        }
        let _ = self.ensure_layout_arc()?;
        Ok(self.layout.as_deref().expect("just assigned"))
    }

    pub(crate) fn ensure_layout_arc(&mut self) -> Result<Arc<DocumentLayout>, CommandError> {
        let rev = self.store.revision();
        if !self.layout_dirty
            && self.layout_revision == Some(rev)
            && let Some(existing) = &self.layout
        {
            return Ok(Arc::clone(existing));
        }

        let filename = self
            .lifecycle
            .source_path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str());
        let viewport_width_pt = (self.view_mode == DocumentViewMode::WebLayout)
            .then_some(self.viewport_width_pt)
            .flatten()
            .map(f64::from);
        let layout_view_mode = if self.view_mode == DocumentViewMode::PrintPreview {
            DocumentViewMode::PrintLayout
        } else {
            self.view_mode
        };
        let locked_subdoc_rel_ids = self.locked_subdoc_rel_ids();
        let opts = LayoutOptions {
            document_filename: filename,
            reference_datetime: self.reference_datetime,
            markup_mode: self.markup_mode,
            markup_filter: self.markup_filter.clone(),
            view_mode: layout_view_mode,
            viewport_width_pt,
            preprobed_media: self.preprobed_media.as_deref(),
            strict_sandbox_media: self.strict_sandbox_media,
            locked_subdoc_rel_ids,
            mail_merge_preview: self.mail_merge.preview_cache.as_ref(),
            ..LayoutOptions::default()
        };
        let doc_layout = layout_document_incremental(
            self.store.package(),
            &self.measurer,
            Some(&mut self.proof),
            &opts,
            &mut self.layout_cache,
            self.pending_layout_change.as_ref(),
        )?;
        let arc = Arc::new(doc_layout);
        self.layout = Some(Arc::clone(&arc));
        self.layout_revision = Some(rev);
        self.layout_dirty = false;
        self.pending_layout_change = None;
        Ok(arc)
    }

    pub(crate) fn print_layout_options(&self) -> LayoutOptions<'_> {
        let filename = self
            .lifecycle
            .source_path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str());
        LayoutOptions {
            document_filename: filename,
            reference_datetime: self.reference_datetime,
            markup_mode: self.markup_mode,
            markup_filter: self.markup_filter.clone(),
            view_mode: DocumentViewMode::PrintLayout,
            viewport_width_pt: None,
            preprobed_media: self.preprobed_media.as_deref(),
            strict_sandbox_media: self.strict_sandbox_media,
            locked_subdoc_rel_ids: self.locked_subdoc_rel_ids(),
            mail_merge_preview: self.mail_merge.preview_cache.as_ref(),
            ..LayoutOptions::default()
        }
    }

    /// Ensures a [`DocumentViewMode::PrintLayout`] snapshot for PDF export and print imposition
    /// without mutating or invalidating the active session view mode layout.
    pub fn ensure_print_layout_arc(&mut self) -> Result<Arc<DocumentLayout>, CommandError> {
        if matches!(
            self.view_mode,
            DocumentViewMode::PrintLayout | DocumentViewMode::PrintPreview
        ) {
            return self.ensure_layout_arc();
        }
        let opts = self.print_layout_options();
        let doc_layout =
            rocx_layout::layout_document_full(self.store.package(), &self.measurer, None, &opts)?;
        Ok(Arc::new(doc_layout))
    }

    /// Computes print-layout settled `(DocumentLayout, BTreeMap<NodeId, String>)` for `fields.updateAll`.
    pub fn collect_settled_field_values(
        &self,
    ) -> Result<(DocumentLayout, std::collections::BTreeMap<NodeId, String>), CommandError> {
        let opts = self.print_layout_options();
        Ok(rocx_layout::collect_settled_field_values(
            self.store.package(),
            &self.measurer,
            &opts,
        )?)
    }

    /// Returns the cached [`Arc<DocumentLayout>`] when already synchronized with the current revision.
    #[must_use]
    pub fn cached_layout(&self) -> Option<&Arc<DocumentLayout>> {
        if !self.layout_dirty && self.layout_revision == Some(self.store.revision()) {
            self.layout.as_ref()
        } else {
            None
        }
    }

    /// Marks cached layout stale so the next [`Self::ensure_layout`] recomputes it.
    pub fn invalidate_layout(&mut self) {
        self.layout = None;
        self.layout_dirty = true;
    }

    /// Returns incremental layout counters from the most recent layout pass, if any.
    #[must_use]
    pub const fn last_layout_stats(&self) -> Option<&IncrementalLayoutStats> {
        self.layout_cache.last_stats()
    }

    /// Resolves visual caret geometry for the current focus position.
    pub fn caret_rect(&mut self) -> Result<Option<CaretRect>, CommandError> {
        let focus = self.selection.focus();
        let layout = self.ensure_layout()?;
        Ok(caret_at(layout, &focus))
    }

    /// Resolves visual selection rectangles for the current anchor and focus positions.
    pub fn selection_rects(&mut self) -> Result<Vec<SelectionRect>, CommandError> {
        let anchor = self.selection.anchor();
        let focus = self.selection.focus();
        let layout = self.ensure_layout()?;
        Ok(selection_rects(layout, &anchor, &focus))
    }

    /// Hit-tests `point` on `page_index` under `scope` against the synchronized layout.
    pub fn hit_test(
        &mut self,
        page_index: usize,
        point: Point,
        scope: HitTestScope,
    ) -> Result<Option<HitTestResult>, CommandError> {
        let layout = self.ensure_layout()?;
        Ok(hit_test(layout, page_index, point, scope))
    }

    /// Returns `true` when master subdocuments are currently expanded inline.
    #[must_use]
    pub const fn is_master_expanded(&self) -> bool {
        self.master_expansion.expanded
    }

    /// Returns the live [`MasterExpansionState`] for this session.
    #[must_use]
    pub const fn master_expansion_state(&self) -> &MasterExpansionState {
        &self.master_expansion
    }

    /// Returns the effective lock state for subdocument `rel_id`.
    #[must_use]
    pub fn subdoc_lock_state(&self, rel_id: &str) -> bool {
        if self.master_expansion.expanded
            && let Some(entry) = self
                .master_expansion
                .entries
                .iter()
                .find(|e| e.rel_id == rel_id)
        {
            return entry.locked;
        }
        self.master_expansion
            .collapsed_locks
            .get(rel_id)
            .copied()
            .unwrap_or(false)
    }

    /// Returns the [`ExpandedSubdocState`] owning `node_id` when expanded, if any.
    #[must_use]
    pub fn owning_subdoc_for_node(&self, node_id: NodeId) -> Option<&ExpandedSubdocState> {
        let idx = self.owning_subdoc_index_for_node(node_id)?;
        self.master_expansion.entries.get(idx)
    }

    pub(crate) fn owning_subdoc_index_for_node(&self, node_id: NodeId) -> Option<usize> {
        if !self.master_expansion.expanded {
            return None;
        }
        let body_idx = self.store.body().index();
        let mut cur = Some(node_id);
        let mut steps = 0usize;
        while let Some(id) = cur {
            steps += 1;
            if steps > 1024 {
                break;
            }
            if let Some(pos) = self
                .master_expansion
                .entries
                .iter()
                .position(|e| e.owned_block_ids.contains(&id))
            {
                return Some(pos);
            }
            cur = body_idx.parent_of(id);
        }
        None
    }

    pub(crate) fn is_subdoc_boundary_break_node(&self, node_id: NodeId) -> bool {
        if !self.master_expansion.expanded {
            return false;
        }
        let body_idx = self.store.body().index();
        let mut cur = Some(node_id);
        let mut steps = 0usize;
        while let Some(id) = cur {
            steps += 1;
            if steps > 1024 {
                break;
            }
            if self.master_expansion.entries.iter().any(|e| {
                e.leading_break_id == Some(id) || e.trailing_break_id == Some(id)
            }) {
                return true;
            }
            cur = body_idx.parent_of(id);
        }
        false
    }

    pub(crate) fn selection_touches_locked_subdoc(&self) -> bool {
        if !self.master_expansion.expanded || !matches!(self.selection.story(), StoryScope::Body) {
            return false;
        }
        let ordered = self.ordered_selection();
        let start_pid = ordered.start.paragraph_id;
        let end_pid = ordered.end.paragraph_id;
        if self
            .owning_subdoc_for_node(start_pid)
            .is_some_and(|e| e.locked)
            || (end_pid != start_pid
                && self.owning_subdoc_for_node(end_pid).is_some_and(|e| e.locked))
        {
            return true;
        }
        if start_pid != end_pid {
            let body_idx = self.store.body().index();
            if let (Some(s_ord), Some(e_ord)) = (
                body_idx.paragraph_ordinal(start_pid),
                body_idx.paragraph_ordinal(end_pid),
            ) {
                let (lo, hi) = if s_ord <= e_ord {
                    (s_ord, e_ord)
                } else {
                    (e_ord, s_ord)
                };
                let paras = body_idx.paragraphs();
                for &pid in &paras[lo..=hi.min(paras.len().saturating_sub(1))] {
                    if self.owning_subdoc_for_node(pid).is_some_and(|e| e.locked) {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(crate) fn selection_crosses_subdoc_boundary(&self) -> bool {
        if !self.master_expansion.expanded || !matches!(self.selection.story(), StoryScope::Body) {
            return false;
        }
        let ordered = self.ordered_selection();
        let start_pid = ordered.start.paragraph_id;
        let end_pid = ordered.end.paragraph_id;
        if self.is_subdoc_boundary_break_node(start_pid)
            || self.is_subdoc_boundary_break_node(end_pid)
        {
            return true;
        }
        if start_pid == end_pid {
            return false;
        }
        let start_owner = self.owning_subdoc_index_for_node(start_pid);
        let end_owner = self.owning_subdoc_index_for_node(end_pid);
        if start_owner != end_owner {
            return true;
        }
        let body_idx = self.store.body().index();
        if let (Some(s_ord), Some(e_ord)) = (
            body_idx.paragraph_ordinal(start_pid),
            body_idx.paragraph_ordinal(end_pid),
        ) {
            let (lo, hi) = if s_ord <= e_ord {
                (s_ord, e_ord)
            } else {
                (e_ord, s_ord)
            };
            let paras = body_idx.paragraphs();
            for &pid in &paras[lo..=hi.min(paras.len().saturating_sub(1))] {
                if self.is_subdoc_boundary_break_node(pid)
                    || self.owning_subdoc_index_for_node(pid) != start_owner
                {
                    return true;
                }
            }
        }
        false
    }

    pub(crate) fn set_subdoc_lock_state(
        &mut self,
        rel_id: &str,
        locked: bool,
        os_read_only: Option<bool>,
    ) {
        self.master_expansion
            .collapsed_locks
            .insert(rel_id.to_owned(), locked);
        if self.master_expansion.expanded
            && let Some(entry) = self
                .master_expansion
                .entries
                .iter_mut()
                .find(|e| e.rel_id == rel_id)
        {
            entry.locked = locked;
            if let Some(ro) = os_read_only {
                entry.os_read_only = ro;
            }
        }
    }

    pub(crate) fn update_expanded_subdoc_original_package(
        &mut self,
        rel_id: &str,
        updated_pkg: OoxmlPackage,
    ) {
        if self.master_expansion.expanded
            && let Some(entry) = self
                .master_expansion
                .entries
                .iter_mut()
                .find(|e| e.rel_id == rel_id)
        {
            entry.original_package = updated_pkg;
        }
    }

    pub(crate) fn locked_subdoc_rel_ids(&self) -> BTreeSet<String> {
        if self.master_expansion.expanded {
            self.master_expansion
                .entries
                .iter()
                .filter(|e| e.locked)
                .map(|e| e.rel_id.clone())
                .collect()
        } else {
            self.master_expansion
                .collapsed_locks
                .iter()
                .filter(|(_, locked)| **locked)
                .map(|(key, _)| key.clone())
                .collect()
        }
    }

    fn record_master_history_step(
        &mut self,
        before: MasterExpansionState,
        story: Option<&StoryScope>,
        records_history: bool,
        history_group: Option<HistoryGroup>,
        changed: bool,
        package_wide: bool,
    ) {
        if !changed || !records_history {
            self.last_master_history_group = None;
            return;
        }
        let coalesced = !package_wide
            && matches!(
                (&self.last_master_history_group, story, history_group),
                (Some((prev_s, prev_g)), Some(cur_s), Some(cur_g))
                    if prev_s == cur_s && *prev_g == cur_g
            );
        self.master_expansion_redo.clear();
        if !coalesced {
            if self.master_expansion_undo.len() >= DEFAULT_HISTORY_LIMIT {
                self.master_expansion_undo.pop_front();
            }
            self.master_expansion_undo.push_back(before);
        }
        if !package_wide
            && let (Some(s), Some(g)) = (story, history_group)
        {
            self.last_master_history_group = Some((s.clone(), g));
        } else {
            self.last_master_history_group = None;
        }
    }

    fn check_body_ops_against_master_expansion(&self, ops: &[TreeDocOp]) -> Result<(), CommandError> {
        if !self.master_expansion.expanded {
            return Ok(());
        }
        if self.selection_touches_locked_subdoc() {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }
        let mut deleted_by_owner: BTreeMap<usize, usize> = BTreeMap::new();
        for op in ops {
            if let TreeDocOp::JoinParagraphs { first_id, second_id }
            | TreeDocOp::JoinParagraphsTracked {
                first_paragraph_id: first_id,
                second_paragraph_id: second_id,
                ..
            } = op
            {
                let o1 = self.owning_subdoc_index_for_node(*first_id);
                let o2 = self.owning_subdoc_index_for_node(*second_id);
                if o1.is_some_and(|i| self.master_expansion.entries[i].locked)
                    || o2.is_some_and(|i| self.master_expansion.entries[i].locked)
                {
                    return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                }
                if o1 != o2
                    || self.is_subdoc_boundary_break_node(*first_id)
                    || self.is_subdoc_boundary_break_node(*second_id)
                {
                    return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                        "cannot join paragraphs across a subdocument boundary".to_owned(),
                    )));
                }
            }
            if let TreeDocOp::ConvertTextToTable { paragraph_ids, .. } = op {
                let mut first_owner: Option<Option<usize>> = None;
                for &pid in paragraph_ids {
                    let owner = self.owning_subdoc_index_for_node(pid);
                    if owner.is_some_and(|i| self.master_expansion.entries[i].locked) {
                        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                    }
                    if self.is_subdoc_boundary_break_node(pid) {
                        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                            "cannot convert subdocument boundary break to table".to_owned(),
                        )));
                    }
                    if let Some(prev) = first_owner {
                        if prev != owner {
                            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                                "cannot convert paragraphs across a subdocument boundary"
                                    .to_owned(),
                            )));
                        }
                    } else {
                        first_owner = Some(owner);
                    }
                }
            }
            if let TreeDocOp::MoveBodyBlockRange {
                start_index,
                end_index,
                target_index,
            } = op
                && let Some(body) = self
                    .store
                    .package()
                    .main_part()
                    .root
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
            {
                let mut move_owner: Option<Option<usize>> = None;
                let end = (*end_index).min(body.children.len());
                let start = (*start_index).min(end);
                for child in &body.children[start..end] {
                    if let Some(ce) = child.as_element() {
                        let owner = self.owning_subdoc_index_for_node(ce.id);
                        if owner.is_some_and(|i| self.master_expansion.entries[i].locked) {
                            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                        }
                        if self.is_subdoc_boundary_break_node(ce.id) {
                            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                                "cannot move subdocument boundary breaks".to_owned(),
                            )));
                        }
                        if let Some(prev) = move_owner {
                            if prev != owner {
                                return Err(CommandError::Rejected(
                                    StoreRejection::InvalidOperation(
                                        "cannot move blocks across a subdocument boundary"
                                            .to_owned(),
                                    ),
                                ));
                            }
                        } else {
                            move_owner = Some(owner);
                        }
                    }
                }
                let tgt = (*target_index).min(body.children.len());
                let tgt_left = tgt
                    .checked_sub(1)
                    .and_then(|i| body.children.get(i))
                    .and_then(OoxmlNode::as_element)
                    .map(|e| self.owning_subdoc_index_for_node(e.id));
                let tgt_right = body
                    .children
                    .get(tgt)
                    .and_then(OoxmlNode::as_element)
                    .map(|e| self.owning_subdoc_index_for_node(e.id));
                if let Some(mo) = move_owner {
                    let allowed = match mo {
                        Some(sub_idx) => {
                            tgt_left == Some(Some(sub_idx)) || tgt_right == Some(Some(sub_idx))
                        }
                        None => {
                            tgt_left.flatten().is_none() || tgt_right.flatten().is_none()
                        }
                    };
                    if !allowed {
                        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                            "cannot move blocks into a different subdocument".to_owned(),
                        )));
                    }
                }
            }
            if matches!(op, TreeDocOp::ReplaceStoryBlocks { .. }) {
                if self.master_expansion.entries.iter().any(|e| e.locked) {
                    return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                }
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "cannot replace entire body while subdocuments are expanded".to_owned(),
                )));
            }
            if let TreeDocOp::DeleteBlock { block_id } = op {
                if self.is_subdoc_boundary_break_node(*block_id) {
                    return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                        "cannot delete subdocument boundary break".to_owned(),
                    )));
                }
                if let Some(idx) = self.owning_subdoc_index_for_node(*block_id) {
                    if self.master_expansion.entries[idx].locked {
                        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                    }
                    if self.master_expansion.entries[idx]
                        .owned_block_ids
                        .contains(block_id)
                    {
                        *deleted_by_owner.entry(idx).or_insert(0) += 1;
                    }
                }
            }

            let mut target_ids = Vec::new();
            collect_tree_op_target_ids(op, &mut target_ids);
            for tid in target_ids {
                if let Some(idx) = self.owning_subdoc_index_for_node(tid)
                    && self.master_expansion.entries[idx].locked
                {
                    return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                }
                if self.is_subdoc_boundary_break_node(tid) {
                    return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                        "cannot modify subdocument boundary break".to_owned(),
                    )));
                }
            }
        }
        for (idx, del_count) in deleted_by_owner {
            if del_count >= self.master_expansion.entries[idx].owned_block_ids.len() {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "cannot delete all blocks of an expanded subdocument".to_owned(),
                )));
            }
        }
        Ok(())
    }

    fn resolve_ops_hint_owner(&self, ops: &[TreeDocOp]) -> Option<usize> {
        for op in ops {
            let mut ids = Vec::new();
            collect_tree_op_target_ids(op, &mut ids);
            for id in ids {
                if let Some(idx) = self.owning_subdoc_index_for_node(id) {
                    return Some(idx);
                }
            }
        }
        self.resolve_selection_hint_owner()
    }

    fn resolve_selection_hint_owner(&self) -> Option<usize> {
        if !self.master_expansion.expanded || !matches!(self.selection.story(), StoryScope::Body) {
            return None;
        }
        self.owning_subdoc_index_for_node(self.ordered_selection().start.paragraph_id)
    }

    /// Executes `ops` atomically against `scope`, tracking layout changes, dirty state, and recovery.
    pub fn transact_story<I: AsRef<[TreeDocOp]>>(
        &mut self,
        scope: StoryScope,
        ops: I,
        opts: TransactionOptions,
    ) -> Result<ModelChange, CommandError> {
        let ops_slice = ops.as_ref();
        if matches!(scope, StoryScope::Body) {
            self.check_body_ops_against_master_expansion(ops_slice)?;
        }
        let before_master = self.master_expansion.clone();
        let before_body_blocks = (self.master_expansion.expanded && matches!(scope, StoryScope::Body))
            .then(|| capture_body_top_blocks(self.store.package()));
        let hint_owner = before_body_blocks
            .as_ref()
            .and_then(|_| self.resolve_ops_hint_owner(ops_slice));
        let story_part_id_before = (self.master_expansion.expanded || opts.records_history)
            .then(|| story_part(self.store.package(), &scope).map(|p| p.part_id.clone()))
            .flatten();
        let records_history = opts.records_history;
        let history_group = opts.history_group;
        let force_package_wide = ops_slice.iter().any(|op| {
            matches!(
                op,
                TreeDocOp::CreateComment { .. }
                    | TreeDocOp::ReplyToComment { .. }
                    | TreeDocOp::EditCommentText { .. }
                    | TreeDocOp::SetCommentDone { .. }
                    | TreeDocOp::DeleteCommentThread { .. }
                    | TreeDocOp::CreateRichComment { .. }
                    | TreeDocOp::ReplyToRichComment { .. }
                    | TreeDocOp::EditRichComment { .. }
                    | TreeDocOp::SetCommentTask { .. }
                    | TreeDocOp::AddCommentReaction { .. }
                    | TreeDocOp::RemoveCommentReaction { .. }
                    | TreeDocOp::SetTrackRevisions { .. }
                    | TreeDocOp::AcceptRevisionIds { .. }
                    | TreeDocOp::RejectRevisionIds { .. }
            )
        });

        self.sync_store_signature_provider();
        let res = self.store.transact_story(scope.clone(), ops_slice, opts);
        let mutated_story = res
            .as_ref()
            .ok()
            .filter(|c| c.from_revision != c.to_revision || !c.touched_parts.is_empty())
            .map(|_| &scope);
        self.sync_ime_after_store_mutation(mutated_story);
        let change = res?;
        let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
        if changed && let Some(ref before_blocks) = before_body_blocks {
            let _ = reconcile_master_expansion_after_body_edit(
                &mut self.master_expansion,
                before_blocks,
                self.store.package(),
                hint_owner,
                false,
            );
        }
        let touched_non_story = story_part_id_before
            .as_ref()
            .is_some_and(|pid| change.touched_parts.iter().any(|p| p != pid));
        self.record_master_history_step(
            before_master,
            Some(&scope),
            records_history,
            history_group,
            changed,
            force_package_wide || touched_non_story,
        );
        self.record_committed_change(&change);
        Ok(change)
    }

    /// Applies one [`StyleOp`] atomically against `word/styles.xml`.
    pub fn apply_style_op(
        &mut self,
        op: StyleOp,
        opts: TransactionOptions,
    ) -> Result<ModelChange, CommandError> {
        let before_master = self.master_expansion.clone();
        let records_history = opts.records_history;
        let history_group = opts.history_group;
        let res = self.store.apply_style_op_with_options(op, opts);
        self.sync_ime_after_store_mutation(None);
        let change = res?;
        let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
        self.record_master_history_step(
            before_master,
            None,
            records_history,
            history_group,
            changed,
            true,
        );
        self.record_committed_change(&change);
        Ok(change)
    }

    /// Applies one package-wide [`LifecycleOp`] atomically.
    pub fn apply_lifecycle_op(
        &mut self,
        op: &LifecycleOp,
        opts: TransactionOptions,
    ) -> Result<ModelChange, CommandError> {
        if self.master_expansion.expanded {
            if self.selection_touches_locked_subdoc()
                && matches!(
                    op,
                    LifecycleOp::InsertNote { .. }
                        | LifecycleOp::DefineMultilevelList { .. }
                        | LifecycleOp::SetListNumberingValue { .. }
                )
            {
                return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
            }
            match op {
                LifecycleOp::InsertNote { paragraph_id, .. }
                | LifecycleOp::SetListNumberingValue { paragraph_id, .. } => {
                    if let Some(idx) = self.owning_subdoc_index_for_node(*paragraph_id)
                        && self.master_expansion.entries[idx].locked
                    {
                        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                    }
                    if self.is_subdoc_boundary_break_node(*paragraph_id) {
                        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                            "cannot target subdocument boundary break".to_owned(),
                        )));
                    }
                }
                LifecycleOp::DefineMultilevelList {
                    apply_to_paragraphs,
                    ..
                } => {
                    for &pid in apply_to_paragraphs {
                        if let Some(idx) = self.owning_subdoc_index_for_node(pid)
                            && self.master_expansion.entries[idx].locked
                        {
                            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                        }
                        if self.is_subdoc_boundary_break_node(pid) {
                            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                                "cannot target subdocument boundary break".to_owned(),
                            )));
                        }
                    }
                }
                LifecycleOp::InsertSubDocument { .. }
                | LifecycleOp::RemoveSubDocument { .. }
                | LifecycleOp::ReorderSubDocuments { .. }
                | LifecycleOp::ReplaceSubDocumentWithBlocks { .. } => {
                    return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                        "cannot modify subdocument links while subdocuments are expanded"
                            .to_owned(),
                    )));
                }
                _ => {}
            }
        }
        let before_master = self.master_expansion.clone();
        let before_body_blocks = self
            .master_expansion
            .expanded
            .then(|| capture_body_top_blocks(self.store.package()));
        let records_history = opts.records_history;
        let history_group = opts.history_group;
        let res = self.store.apply_lifecycle_op(op, opts);
        self.sync_ime_after_store_mutation(None);
        let change = res?;
        let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
        if changed && let Some(ref before_blocks) = before_body_blocks {
            let _ = reconcile_master_expansion_after_body_edit(
                &mut self.master_expansion,
                before_blocks,
                self.store.package(),
                None,
                false,
            );
        }
        self.record_master_history_step(
            before_master,
            None,
            records_history,
            history_group,
            changed,
            true,
        );
        self.record_committed_change(&change);
        Ok(change)
    }

    /// Atomically replaces the package tree within the undo/redo transaction log.
    pub(crate) fn replace_package_in_tx(
        &mut self,
        next_pkg: OoxmlPackage,
        opts: TransactionOptions,
    ) -> Result<ModelChange, CommandError> {
        let next_master = self.master_expansion.clone();
        self.replace_package_with_master_state(next_pkg, next_master, opts)
    }

    /// Executes a multi-op closure with non-undoable intermediate mutations and commits the
    /// resulting package atomically as a single interactive undo/redo step (rolling back on error).
    pub(crate) fn commit_multi_step_tx<F, R>(&mut self, op: F) -> Result<R, CommandError>
    where
        F: FnOnce(&mut Self) -> Result<R, CommandError>,
    {
        let backup = self.capture_mutation_backup();
        match op(self) {
            Ok(val) => {
                let final_pkg = self.package().clone();
                let next_master = self.master_expansion.clone();
                self.restore_mutation_backup(backup);
                self.replace_package_with_master_state(
                    final_pkg,
                    next_master,
                    TransactionOptions::interactive(),
                )?;
                Ok(val)
            }
            Err(err) => {
                self.restore_mutation_backup(backup);
                Err(err)
            }
        }
    }

    /// Atomically replaces the package tree and synchronizes [`MasterExpansionState`] in undo/redo history.
    pub(crate) fn replace_package_with_master_state(
        &mut self,
        next_pkg: OoxmlPackage,
        next_master: MasterExpansionState,
        opts: TransactionOptions,
    ) -> Result<ModelChange, CommandError> {
        let before_master = self.master_expansion.clone();
        let records_history = opts.records_history;
        let history_group = opts.history_group;
        let res = self.store.replace_package(next_pkg, opts);
        self.sync_ime_after_store_mutation(None);
        let change = res?;
        let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
        if changed {
            self.master_expansion = next_master;
        }
        self.record_master_history_step(
            before_master,
            None,
            records_history,
            history_group,
            changed,
            true,
        );
        self.record_committed_change(&change);
        self.apply_change_selection(&change);
        Ok(change)
    }

    /// Atomically imports styles/`w:docDefaults`, updates section `w:pgSz`, and optionally attaches `template_path`.
    pub fn apply_template_styles_and_page_setup(
        &mut self,
        template: &OoxmlPackage,
        template_path: Option<&Path>,
        attach_rel: bool,
    ) -> Result<rocx_store::StyleImportReport, CommandError> {
        let mut next_pkg = self.package().clone();
        let report = rocx_store::apply_template_styles_and_page_setup(
            &mut next_pkg,
            template,
            template_path,
            attach_rel,
        )
        .map_err(|e| CommandError::Io(rocx_io::IoError::Store(e)))?;
        self.replace_package_in_tx(next_pkg, TransactionOptions::interactive())?;
        Ok(report)
    }

    /// Atomically applies template styles/defaults, page setup, `<w:attachedTemplate>`, and a
    /// `proof.setRunLanguage` command as one undoable transaction (rolling back cleanly on error).
    pub fn apply_template_switch_and_language(
        &mut self,
        template: &OoxmlPackage,
        template_path: Option<&Path>,
        attach_rel: bool,
        lang_cmd: CommandRequest,
    ) -> Result<rocx_store::StyleImportReport, CommandError> {
        if lang_cmd.command.as_str() != "proof.setRunLanguage" {
            return Err(CommandError::BadRequest(format!(
                "expected `proof.setRunLanguage`, got `{}`",
                lang_cmd.command
            )));
        }
        self.run_protected_op("apply_template_switch_and_language", |s| {
            let backup = s.capture_mutation_backup();
            let report =
                s.apply_template_styles_and_page_setup(template, template_path, attach_rel)?;
            s.execute_command(lang_cmd)?;
            let final_pkg = s.package().clone();
            s.restore_mutation_backup(backup);
            s.replace_package_in_tx(final_pkg, TransactionOptions::interactive())?;
            Ok(report)
        })
    }

    pub(crate) fn clone_ephemeral_config(&self) -> SessionConfig {
        SessionConfig {
            font_registry: Some(Arc::clone(&self.fonts)),
            format_registry: Some(Arc::clone(&self.format_registry)),
            locale: self.locale,
            reference_datetime: self.reference_datetime,
            resource_limits: self.resource_limits,
            sandbox: crate::sandbox::PathSandbox::unrestricted(),
            ..SessionConfig::default()
        }
    }

    /// Undoes the most recent history entry across the package.
    pub fn undo(&mut self) -> Option<ModelChange> {
        let res = self.store.undo();
        self.sync_ime_after_store_mutation(None);
        let change = res?;
        self.last_master_history_group = None;
        if let Some(prev_master) = self.master_expansion_undo.pop_back() {
            let cur = std::mem::replace(&mut self.master_expansion, prev_master);
            self.master_expansion_redo.push_back(cur);
        }
        let _ = self.ime.take_entry();
        self.clear_pending_run_formatting();
        self.sync_missing_sandbox_media();
        self.record_committed_change(&change);
        self.apply_change_selection(&change);
        self.clear_stale_review_ids();
        Some(change)
    }

    /// Redoes the most recently undone history entry across the package.
    pub fn redo(&mut self) -> Option<ModelChange> {
        let res = self.store.redo();
        self.sync_ime_after_store_mutation(None);
        let change = res?;
        self.last_master_history_group = None;
        if let Some(next_master) = self.master_expansion_redo.pop_back() {
            let cur = std::mem::replace(&mut self.master_expansion, next_master);
            if self.master_expansion_undo.len() >= DEFAULT_HISTORY_LIMIT {
                self.master_expansion_undo.pop_front();
            }
            self.master_expansion_undo.push_back(cur);
        }
        let _ = self.ime.take_entry();
        self.clear_pending_run_formatting();
        self.sync_missing_sandbox_media();
        self.record_committed_change(&change);
        self.apply_change_selection(&change);
        self.clear_stale_review_ids();
        Some(change)
    }

    /// Begins an IME composition sequence at the current selection focus.
    pub fn begin_ime_composition(&mut self) -> Result<(), CommandError> {
        if let Some(entry) = self.ime.active_entry() {
            if self.store.is_composing(&entry.public.story) {
                return Ok(());
            }
            let _ = self.ime.take_entry();
        }
        crate::commands::ensure_selection_editable(self)?;
        let story = self.selection.story().clone();
        self.normalize_selection_in_story(&story)?;
        let selection_before = self.selection.clone();
        let pending_run_props = self.pending_run_props.take();
        let pending_run_opentype = self.pending_run_opentype.take();
        let pending_run_variations = self.pending_run_variations.take();
        let was_dirty_before =
            self.lifecycle.dirty || self.store.revision() != self.lifecycle.saved_revision;
        let ordered = self.ordered_selection();
        let is_collapsed = self.selection.is_caret_collapsed();
        let mode = self.markup_mode;
        let filter = self.markup_filter.clone();
        let tracked = self.tracked_authoring_config_opt();

        self.store.begin_composition(story.clone())?;
        let (target_para, final_start_utf16) = if is_collapsed {
            let pid = ordered.start.paragraph_id;
            let foff = self.projected_to_final_caret(
                &story,
                pid,
                usize::try_from(ordered.start.utf16_offset).unwrap_or(0),
            );
            (pid, foff)
        } else {
            let rev_before = self.store.revision();
            match delete_non_collapsed_in_store_with_opts(
                &mut self.store,
                &story,
                &ordered,
                TrackedDeleteView {
                    mode,
                    filter: &filter,
                    tracked: tracked.as_ref(),
                },
                TransactionOptions::interactive(),
            ) {
                Ok((pid, foff)) => {
                    if self.store.revision() != rev_before {
                        let mc = build_ime_model_change(ImeModelChangeSpec {
                            from_revision: rev_before,
                            to_revision: self.store.revision(),
                            story: story.clone(),
                            part_id: ordered.start.part_id.clone(),
                            paragraph_id: pid,
                            selection: None,
                            multi_para: ordered.start.paragraph_id != ordered.end.paragraph_id,
                        });
                        self.record_committed_change(&mc);
                    }
                    (pid, foff)
                }
                Err(err) => {
                    let _ = self.store.cancel_composition(story);
                    self.pending_run_props = pending_run_props;
                    self.pending_run_opentype = pending_run_opentype;
                    self.pending_run_variations = pending_run_variations;
                    return Err(err);
                }
            }
        };

        let proj_start = self.final_to_projected_offset(&story, target_para, final_start_utf16);
        let part_id = ordered.start.part_id;
        self.selection.collapse_to(CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: target_para,
            utf16_offset: proj_start,
        });
        self.ime.set_entry(ActiveImeEntry {
            public: ActiveImeComposition {
                story,
                part_id,
                paragraph_id: target_para,
                start_utf16: proj_start,
                preedit_utf16_len: 0,
                preedit_text: String::new(),
                cursor_utf16_in_preedit: 0,
                selection_before,
                was_dirty_before,
            },
            final_start_utf16,
            final_preedit_len: 0,
            pending_run_props,
            pending_run_opentype,
            pending_run_variations,
        });
        Ok(())
    }

    /// Updates the active IME preedit text span inside the open composition checkpoint.
    pub fn update_ime_composition(
        &mut self,
        preedit_text: &str,
        cursor_utf16_in_preedit: u32,
    ) -> Result<Option<ModelChange>, CommandError> {
        if !is_valid_xml_text(preedit_text) {
            return Err(StoreRejection::InvalidArgs(
                "IME preedit contains invalid XML character".to_owned(),
            )
            .into());
        }
        let Some(mut entry) = self.ime.active_entry().cloned() else {
            return Err(CommandError::BadRequest(
                "no active IME composition to update".to_owned(),
            ));
        };
        if !self.store.is_composing(&entry.public.story) {
            let _ = self.ime.take_entry();
            return Err(CommandError::BadRequest(
                "no active IME composition to update".to_owned(),
            ));
        }

        let cursor_clamped =
            DocumentSelection::snap_to_grapheme(preedit_text, cursor_utf16_in_preedit, false);
        let new_final_len = preedit_text.encode_utf16().count();
        let new_len_u16 = u32::try_from(new_final_len)
            .map_err(|_| CommandError::PayloadTooLarge("IME preedit text too large".to_owned()))?;

        let tracked = self.tracked_authoring_config_opt();
        let change = if entry.final_preedit_len > 0 || !preedit_text.is_empty() {
            if let Some(cfg) = tracked.as_ref() {
                self.apply_ime_preview_tracked(&entry, preedit_text, cfg)?
            } else {
                self.apply_ime_preview_untracked(&entry, preedit_text)?
            }
        } else {
            None
        };

        let (proj_start, proj_preedit_len, proj_caret) = self.ime_projected_coords(
            &entry,
            new_final_len,
            new_len_u16,
            cursor_clamped,
            tracked.is_some(),
        );

        entry.public.start_utf16 = proj_start;
        entry.public.preedit_utf16_len = proj_preedit_len;
        entry.public.preedit_text = preedit_text.to_owned();
        entry.public.cursor_utf16_in_preedit = cursor_clamped;
        entry.final_preedit_len = new_final_len;

        self.selection.collapse_to(CaretPosition {
            part_id: entry.public.part_id.clone(),
            paragraph_id: entry.public.paragraph_id,
            utf16_offset: proj_caret,
        });
        self.ime.set_entry(entry);
        Ok(change)
    }

    fn apply_ime_preview_tracked(
        &mut self,
        entry: &ActiveImeEntry,
        preedit_text: &str,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<Option<ModelChange>, CommandError> {
        let rev_before = self.store.revision();
        if entry.final_preedit_len > 0 {
            TrackedAuthoringEngine::delete_range(
                &mut self.store,
                &entry.public.part_id,
                entry.public.paragraph_id,
                entry.final_start_utf16,
                entry.final_start_utf16 + entry.final_preedit_len,
                cfg,
            )?;
        }
        if !preedit_text.is_empty() {
            TrackedAuthoringEngine::insert_text(
                &mut self.store,
                &entry.public.part_id,
                entry.public.paragraph_id,
                entry.final_start_utf16,
                preedit_text,
                cfg,
            )?;
        }
        let rev_after = self.store.revision();
        if rev_after == rev_before {
            return Ok(None);
        }
        let mc = build_ime_model_change(ImeModelChangeSpec {
            from_revision: rev_before,
            to_revision: rev_after,
            story: entry.public.story.clone(),
            part_id: entry.public.part_id.clone(),
            paragraph_id: entry.public.paragraph_id,
            selection: None,
            multi_para: false,
        });
        self.record_committed_change(&mc);
        Ok(Some(mc))
    }

    fn apply_ime_preview_untracked(
        &mut self,
        entry: &ActiveImeEntry,
        preedit_text: &str,
    ) -> Result<Option<ModelChange>, CommandError> {
        let mut ops = Vec::new();
        if entry.final_preedit_len > 0 {
            ops.push(TreeDocOp::DeleteText {
                paragraph_id: entry.public.paragraph_id,
                start: entry.final_start_utf16,
                end: entry.final_start_utf16 + entry.final_preedit_len,
            });
        }
        if !preedit_text.is_empty() {
            ops.push(TreeDocOp::InsertText {
                paragraph_id: entry.public.paragraph_id,
                offset: entry.final_start_utf16,
                text: preedit_text.to_owned(),
            });
        }
        if ops.is_empty() {
            return Ok(None);
        }
        self.sync_store_signature_provider();
        let mc = self.store.transact_story(
            entry.public.story.clone(),
            ops,
            TransactionOptions::interactive(),
        )?;
        self.record_committed_change(&mc);
        Ok(Some(mc))
    }

    fn ime_projected_coords(
        &self,
        entry: &ActiveImeEntry,
        new_final_len: usize,
        new_len_u16: u32,
        cursor_clamped: u32,
        is_tracked: bool,
    ) -> (u32, u32, u32) {
        let story = &entry.public.story;
        let paragraph_id = entry.public.paragraph_id;
        let final_start_utf16 = entry.final_start_utf16;
        if new_len_u16 == 0 || (is_tracked && self.markup_mode == MarkupViewMode::Original) {
            let p = self.final_to_projected_offset(story, paragraph_id, final_start_utf16);
            return (p, 0, p);
        }
        let proj_end =
            self.final_to_projected_offset(story, paragraph_id, final_start_utf16 + new_final_len);
        let proj_start = proj_end.saturating_sub(new_len_u16);
        let proj_caret = proj_start.saturating_add(cursor_clamped.min(new_len_u16));
        (proj_start, new_len_u16, proj_caret)
    }

    /// Commits the active IME composition as one undo entry, optionally replacing preedit with `final_text`.
    pub fn commit_ime_composition(
        &mut self,
        final_text: Option<&str>,
    ) -> Result<Option<ModelChange>, CommandError> {
        if let Some(text) = final_text
            && !is_valid_xml_text(text)
        {
            return Err(StoreRejection::InvalidArgs(
                "IME text contains invalid XML character".to_owned(),
            )
            .into());
        }
        let Some(entry) = self.ime.take_entry() else {
            return Err(CommandError::BadRequest(
                "no active IME composition to commit".to_owned(),
            ));
        };
        if !self.store.is_composing(&entry.public.story) {
            return Err(CommandError::BadRequest(
                "no active IME composition to commit".to_owned(),
            ));
        }

        let commit_text = final_text
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| entry.public.preedit_text.clone());
        let commit_u16 = commit_text.encode_utf16().count();
        let story = entry.public.story.clone();
        let was_collapsed = entry.public.selection_before.is_caret_collapsed();

        let rev_before_cancel = self.store.revision();
        self.store.cancel_composition(story.clone())?;
        self.selection = entry.public.selection_before.clone();

        if was_collapsed && commit_text.is_empty() {
            self.pending_run_props = entry.pending_run_props;
            self.pending_run_opentype = entry.pending_run_opentype;
            self.pending_run_variations = entry.pending_run_variations;
            if self.store.revision() != rev_before_cancel {
                self.refresh_summary_and_layout(None);
                self.restore_dirty_after_rollback(entry.public.was_dirty_before);
            }
            return Ok(None);
        }

        let ordered_before = entry.public.selection_before.ordered_range();
        let part_id = ordered_before.start.part_id.clone();
        let multi_para = ordered_before.start.paragraph_id != ordered_before.end.paragraph_id;
        let tracked = self.tracked_authoring_config_opt();
        let mode = self.markup_mode;
        let filter = self.markup_filter.clone();
        let (pending, pending_ot, pending_vars) = if commit_u16 > 0 {
            (
                entry.pending_run_props.clone(),
                entry.pending_run_opentype,
                entry.pending_run_variations.clone(),
            )
        } else {
            (None, None, None)
        };
        let rev_before_commit = self.store.revision();
        let commit_res = self.with_atomic_package_undo(story.clone(), None, |store| {
            let (para_id, insert_off) = if was_collapsed {
                (ordered_before.start.paragraph_id, entry.final_start_utf16)
            } else {
                delete_non_collapsed_in_store(
                    store,
                    &story,
                    &ordered_before,
                    TrackedDeleteView {
                        mode,
                        filter: &filter,
                        tracked: tracked.as_ref(),
                    },
                )?
            };
            commit_ime_ops_in_store(
                store,
                &ImeCommitOps {
                    story: &story,
                    part_id: &part_id,
                    paragraph_id: para_id,
                    insert_off,
                    text: &commit_text,
                    pending: pending.as_deref(),
                    pending_opentype: pending_ot.as_ref(),
                    pending_variations: pending_vars.as_deref(),
                    tracked: tracked.as_ref(),
                },
            )?;
            let next_final = insert_off + commit_u16;
            let mark = SelectionMark {
                paragraph_id: para_id,
                start: next_final,
                end: next_final,
            };
            Ok(((para_id, next_final, mark), None))
        });
        let (target_para, next_final_off, post_mark) = match commit_res {
            Ok(ok) => ok,
            Err(err) => {
                self.pending_run_props = entry.pending_run_props;
                self.pending_run_opentype = entry.pending_run_opentype;
                self.pending_run_variations = entry.pending_run_variations;
                if self.store.revision() != rev_before_cancel {
                    self.refresh_summary_and_layout(None);
                    self.restore_dirty_after_rollback(entry.public.was_dirty_before);
                }
                return Err(err);
            }
        };

        self.clear_pending_run_formatting();
        let next_proj = self.final_to_projected_offset(&story, target_para, next_final_off);
        self.selection.collapse_to(CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: target_para,
            utf16_offset: next_proj,
        });
        let rev_after_commit = self.store.revision();
        if rev_after_commit == rev_before_commit {
            if rev_after_commit != rev_before_cancel {
                self.restore_dirty_after_rollback(entry.public.was_dirty_before);
            }
            return Ok(None);
        }
        Ok(Some(build_ime_model_change(ImeModelChangeSpec {
            from_revision: rev_before_commit,
            to_revision: rev_after_commit,
            story,
            part_id,
            paragraph_id: target_para,
            selection: Some(post_mark),
            multi_para,
        })))
    }

    /// Cancels the active IME composition, rolling back preedit edits and restoring selection.
    pub fn cancel_ime_composition(&mut self) -> Result<(), CommandError> {
        let Some(entry) = self.ime.take_entry() else {
            return Ok(());
        };
        if !self.store.is_composing(&entry.public.story) {
            return Ok(());
        }
        let rev_before = self.store.revision();
        self.store.cancel_composition(entry.public.story)?;
        self.selection = entry.public.selection_before;
        self.pending_run_props = entry.pending_run_props;
        self.pending_run_opentype = entry.pending_run_opentype;
        self.pending_run_variations = entry.pending_run_variations;
        if self.store.revision() != rev_before {
            self.refresh_summary_and_layout(None);
            self.restore_dirty_after_rollback(entry.public.was_dirty_before);
        }
        Ok(())
    }

    fn restore_dirty_after_rollback(&mut self, was_dirty_before: bool) {
        if !was_dirty_before {
            self.lifecycle.dirty = false;
            self.lifecycle.saved_revision = self.store.revision();
            if let Some(handle) = &self.recovery {
                let _ = handle.mark_saved_and_clear(&self.document_id);
            }
        } else {
            self.lifecycle.dirty = true;
            self.notify_recovery_if_dirty();
        }
    }

    /// Moves the selection caret inside the active story using `unit`, `direction`, and `extend`.
    pub fn move_caret(
        &mut self,
        unit: CaretMoveUnit,
        direction: CaretDirection,
        extend: bool,
    ) -> Result<(), CommandError> {
        if unit == CaretMoveUnit::Line
            && matches!(direction, CaretDirection::Up | CaretDirection::Down)
        {
            let _ = self.ensure_layout()?;
        }
        let story = self.selection.story().clone();
        let layout_opt = self.cached_layout().cloned();
        let story_store = self.store.story_store(story)?;
        let part_id = story_store.target_part_id().clone();
        let pkg = story_store.package();
        let part = pkg
            .part(&part_id)
            .ok_or_else(|| CommandError::BadRequest(format!("missing story part `{part_id}`")))?;
        let index = story_store.index();
        let mode = self.markup_mode;
        let filter = self.markup_filter.clone();
        self.selection.move_caret_for_mode(
            CaretMoveContext {
                part,
                index,
                layout: layout_opt.as_deref(),
                package: Some(pkg),
            },
            unit,
            direction,
            extend,
            mode,
            &filter,
        )?;
        self.clear_pending_run_formatting();
        Ok(())
    }

    /// Switches the active story to `story` and collapses the selection to its first paragraph start.
    pub fn set_story_and_collapse(&mut self, story: StoryScope) -> Result<(), CommandError> {
        let story_store = self.store.story_store(story.clone())?;
        let part_id = story_store.target_part_id().clone();
        let first_para = story_store
            .index()
            .paragraphs()
            .first()
            .copied()
            .unwrap_or(NodeId(0));
        self.selection = DocumentSelection::collapsed(
            story.clone(),
            CaretPosition {
                part_id,
                paragraph_id: first_para,
                utf16_offset: 0,
            },
        );
        if !matches!(story, StoryScope::HeaderFooter { .. }) {
            self.hf_context = None;
        }
        self.clear_pending_run_formatting();
        Ok(())
    }

    /// Returns the active [`DocumentSelection`].
    #[must_use]
    pub const fn selection(&self) -> &DocumentSelection {
        &self.selection
    }

    /// Returns the explicit `(section_index, kind, hf_type)` hint when editing a Header/Footer story.
    #[must_use]
    pub const fn active_hf_context(&self) -> Option<(usize, HeaderFooterKind, HeaderFooterType)> {
        if matches!(self.selection.story(), StoryScope::HeaderFooter { .. }) {
            self.hf_context
        } else {
            None
        }
    }

    /// Updates the explicit `(section_index, kind, hf_type)` hint for Header/Footer navigation.
    pub fn set_active_hf_context(
        &mut self,
        ctx: Option<(usize, HeaderFooterKind, HeaderFooterType)>,
    ) {
        self.hf_context = ctx;
    }

    /// Replaces the active selection after normalizing endpoints against the target story part.
    pub fn set_selection(&mut self, mut selection: DocumentSelection) -> Result<(), CommandError> {
        let story_scope = selection.story().clone();
        let story_store = self.store.story_store(story_scope)?;
        let part = story_store
            .package()
            .part(story_store.target_part_id())
            .ok_or_else(|| {
                CommandError::BadRequest(format!(
                    "missing story part `{}`",
                    story_store.target_part_id()
                ))
            })?;
        selection.normalize_in_part_for_mode(
            part,
            story_store.index(),
            self.markup_mode,
            &self.markup_filter,
        );
        if !matches!(selection.story(), StoryScope::HeaderFooter { .. }) {
            self.hf_context = None;
        }
        self.selection = selection;
        self.clear_pending_run_formatting();
        Ok(())
    }

    /// Returns normalized selection endpoints ordered `start <= end` using the active story's index.
    #[must_use]
    pub fn ordered_selection(&self) -> OrderedSelection {
        if let Some(story_store) = self.store.open_story(self.selection.story()) {
            self.selection.ordered_range_in_part(story_store.index())
        } else {
            self.selection.ordered_range()
        }
    }

    /// Returns an immutable reference to the underlying [`TreePackageStore`].
    #[must_use]
    pub const fn store(&self) -> &TreePackageStore {
        &self.store
    }

    /// Returns a mutable reference to [`TreePackageStore`], marking cached layout stale.
    pub fn store_mut(&mut self) -> &mut TreePackageStore {
        self.layout = None;
        self.layout_dirty = true;
        self.pending_layout_change = None;
        self.cached_cascade = OnceLock::new();
        &mut self.store
    }

    /// Returns the synchronized [`OoxmlPackage`].
    #[must_use]
    pub const fn package(&self) -> &OoxmlPackage {
        self.store.package()
    }

    /// Returns a reference to the [`FontRegistry`].
    #[must_use]
    pub fn fonts(&self) -> &FontRegistry {
        &self.fonts
    }

    /// Returns a shared handle to the [`FontRegistry`].
    #[must_use]
    pub const fn fonts_arc(&self) -> &Arc<FontRegistry> {
        &self.fonts
    }

    /// Returns the session's [`ShapedTextMeasurer`].
    #[must_use]
    pub const fn measurer(&self) -> &ShapedTextMeasurer {
        &self.measurer
    }

    /// Returns an immutable reference to the [`ProofEngine`].
    #[must_use]
    pub const fn proof(&self) -> &ProofEngine {
        &self.proof
    }

    /// Returns a mutable reference to [`ProofEngine`] and marks layout dirty for re-proofing.
    pub fn proof_mut(&mut self) -> &mut ProofEngine {
        self.invalidate_layout();
        &mut self.proof
    }

    /// Returns the active proofing rule configuration.
    #[must_use]
    pub const fn proof_rule_config(&self) -> &ProofRuleConfig {
        self.proof.rule_config()
    }

    /// Returns the active optional LanguageTool configuration.
    #[must_use]
    pub const fn languagetool_config(&self) -> &LanguageToolConfig {
        self.proof.languagetool_config()
    }

    /// Returns the session's [`FormatRegistry`].
    #[must_use]
    pub fn format_registry(&self) -> &FormatRegistry {
        &self.format_registry
    }

    /// Returns the session's active [`SecurityProviders`].
    #[must_use]
    pub fn security_providers(&self) -> &SecurityProviders {
        &self.security_providers
    }

    /// Returns mutable access to the session's active [`SecurityProviders`].
    pub fn security_providers_mut(&mut self) -> &mut SecurityProviders {
        &mut self.security_providers
    }

    /// Replaces the session's active [`SecurityProviders`].
    pub fn set_security_providers(&mut self, providers: SecurityProviders) {
        self.security_providers = providers;
        self.sync_store_signature_provider();
    }

    fn sync_store_signature_provider(&mut self) {
        let needs_sync = self
            .store
            .signature_provider_arc()
            .is_none_or(|cur| !Arc::ptr_eq(cur, &self.security_providers.signature));
        if needs_sync {
            self.store
                .set_signature_provider(Some(Arc::clone(&self.security_providers.signature)));
        }
    }

    /// Returns `true` when the active package contains OPC digital signatures (`_xmlsignatures/*`).
    #[must_use]
    pub fn has_digital_signatures(&self) -> bool {
        self.store.package().has_digital_signatures()
    }

    /// Lists OPC digital signature parts (`_xmlsignatures/*`) in the active package.
    #[must_use]
    pub fn list_digital_signature_parts(&self) -> Vec<PartId> {
        self.store.package().list_digital_signature_parts()
    }

    fn is_dirty_for_save(&self) -> bool {
        self.lifecycle.dirty || self.store.revision() != self.lifecycle.saved_revision
    }

    /// Returns `true` when saving the current modified document without re-signing will invalidate
    /// existing OPC digital signatures.
    #[must_use]
    pub fn will_save_invalidate_signatures(&self) -> bool {
        self.is_dirty_for_save() && self.store.package().has_digital_signatures()
    }

    /// Returns a clear user-facing warning if saving the modified document without re-signing will
    /// invalidate existing digital signatures.
    #[must_use]
    pub fn signature_invalidation_warning(&self) -> Option<String> {
        self.will_save_invalidate_signatures().then(|| {
            "Saving edits to a digitally signed document without re-signing will invalidate existing digital signatures. Use Save As without signatures to remove them.".to_owned()
        })
    }

    /// Returns the most recent signature invalidation warning emitted during `save_*`, if any.
    #[must_use]
    pub fn last_signature_warning(&self) -> Option<&str> {
        self.last_signature_warning.as_deref()
    }

    /// Verifies `credential` against `<w:documentProtection>` using the active
    /// [`SecurityProviders::password_verifier`].
    pub fn verify_protection_password(
        &self,
        credential: &SecretCredential,
    ) -> Result<bool, CommandError> {
        rocx_store::verify_document_protection_password(
            self.store.package(),
            credential,
            Some(self.security_providers.password_verifier()),
        )
        .map_err(CommandError::Engine)
    }

    /// Returns a shared handle to the session's [`SandboxedDocumentLoader`].
    #[must_use]
    pub fn sandbox_loader(&self) -> &Arc<SandboxedDocumentLoader> {
        &self.sandbox_loader
    }

    /// Replaces the session's shared [`SandboxedDocumentLoader`].
    pub fn set_sandbox_loader(&mut self, loader: Arc<SandboxedDocumentLoader>) {
        self.sandbox_loader = loader;
    }

    /// Populates `opts` with any worker-verified pre-decoded media cache and strict sandbox mode.
    pub fn apply_sandbox_media_to_paint_options(&self, opts: &mut PaintOptions) {
        opts.predecoded_media = self.predecoded_media.clone();
        opts.strict_predecoded_media = self.strict_sandbox_media;
    }

    pub(crate) fn install_sandboxed_media_and_fonts(
        &mut self,
        predecoded: Arc<PredecodedMediaCache>,
        preprobed: Arc<MediaProbeMap>,
        embedded_fonts: &std::collections::BTreeMap<PartId, rocx_sandbox::ValidatedEmbeddedFont>,
    ) {
        self.predecoded_media = Some(predecoded);
        self.preprobed_media = Some(preprobed);
        self.strict_sandbox_media = true;
        if !embedded_fonts.is_empty() {
            let mut next_fonts = self.fonts.clone_sharing_system_fonts();
            for font in embedded_fonts.values() {
                let _ = next_fonts.register_font_bytes(
                    font.family_name.as_deref(),
                    font.sfnt_bytes.clone(),
                    0,
                );
            }
            self.fonts = Arc::new(next_fonts);
            self.measurer = ShapedTextMeasurer::new(Arc::clone(&self.fonts));
        }
    }

    pub(crate) fn import_via_sandbox_or_custom(
        &self,
        format: &FormatId,
        bytes: &[u8],
        opts: &ImportOptions,
        policy: &SandboxPolicy,
    ) -> Result<SandboxedImportResult, CommandError> {
        let mut effective_bytes: Option<Vec<u8>> = None;
        let mut effective_opts = opts.clone();
        if effective_opts.security_providers.is_none() {
            effective_opts.security_providers = Some(self.security_providers.clone());
        }

        let crypto = self.security_providers.crypto();
        if crypto.is_supported() && crypto.is_encrypted_container(bytes) {
            let credential = effective_opts.password.as_ref().ok_or_else(|| {
                CommandError::Engine(EngineError::SecurityViolation(
                    "password required to decrypt encrypted document".to_owned(),
                ))
            })?;
            let decrypted = crypto.decrypt_package(bytes, credential, &effective_opts.limits)?;
            if decrypted.len() > effective_opts.limits.max_package_bytes {
                return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                    format!(
                        "decrypted package ({} bytes) exceeds {} byte limit",
                        decrypted.len(),
                        effective_opts.limits.max_package_bytes
                    ),
                )));
            }
            effective_bytes = Some(decrypted);
            effective_opts.password = None;
        }

        let payload = effective_bytes.as_deref().unwrap_or(bytes);
        if matches!(format, FormatId::Custom(_)) {
            let import = self
                .format_registry
                .import_bytes(format, payload, &effective_opts)?;
            return Ok(SandboxedImportResult {
                import,
                predecoded_media: Arc::new(PredecodedMediaCache::new()),
                preprobed_media: Arc::new(MediaProbeMap::new()),
                validated_embedded_fonts: std::collections::BTreeMap::new(),
            });
        }
        self.sandbox_loader
            .import_bytes(format.clone(), payload, &effective_opts, policy)
            .map_err(CommandError::from)
    }

    /// Returns the document lifecycle state.
    #[must_use]
    pub const fn lifecycle(&self) -> &DocumentLifecycleState {
        &self.lifecycle
    }

    /// Returns a mutable reference to the document lifecycle state.
    pub fn lifecycle_mut(&mut self) -> &mut DocumentLifecycleState {
        &mut self.lifecycle
    }

    /// Returns `true` when `Save` must prompt for `Save As`.
    #[must_use]
    pub fn requires_save_as(&self) -> bool {
        self.lifecycle.requires_save_as()
    }

    /// Scans the active package for styles and formatting that saving as Markdown will strip.
    #[must_use]
    pub fn inspect_markdown_save_loss(&self) -> MarkdownSaveInspection {
        inspect_markdown_save_loss(self.store.package())
    }

    /// Scans the active package for OOXML features that saving as OpenDocument Text will strip or degrade.
    #[must_use]
    pub fn inspect_odt_save_loss(&self) -> OdtSaveInspection {
        inspect_odt_save_loss(self.store.package())
    }

    /// Returns the IME composition state.
    #[must_use]
    pub const fn ime(&self) -> &ImeCompositionState {
        &self.ime
    }

    /// Returns the Format Painter state.
    #[must_use]
    pub const fn format_painter(&self) -> &FormatPainterState {
        &self.format_painter
    }

    /// Returns the most recent clipboard payload copied or cut in this session, if any.
    #[must_use]
    pub fn last_clipboard(&self) -> Option<&ClipboardPayload> {
        self.last_clipboard.as_deref()
    }

    /// Stores `payload` as the session-local fallback clipboard (`None` clears it).
    pub fn set_last_clipboard(&mut self, payload: Option<ClipboardPayload>) {
        self.last_clipboard = payload.map(Arc::new);
    }

    /// Returns a mutable reference to the Format Painter state.
    pub fn format_painter_mut(&mut self) -> &mut FormatPainterState {
        &mut self.format_painter
    }

    /// Returns the session's crash-recovery [`DocumentId`].
    #[must_use]
    pub const fn document_id(&self) -> &DocumentId {
        &self.document_id
    }

    /// Returns the active sibling original-backup path if one was created when no
    /// background recovery directory was configured.
    #[must_use]
    pub fn sibling_original_backup_path(&self) -> Option<&Path> {
        self.sibling_original_backup.as_deref()
    }

    pub(crate) fn set_original_source_bytes(&mut self, bytes: Vec<u8>, format: FormatId) {
        self.original_source_bytes = Some((bytes, format));
        self.original_preserved_for_edit = false;
        if self.recovery.is_some() && self.lifecycle.source_path.is_some() {
            self.ensure_original_backup_on_edit();
        }
    }

    /// Returns the active UI [`Locale`].
    #[must_use]
    pub const fn locale(&self) -> Locale {
        self.locale
    }

    /// Updates the active UI [`Locale`] and resets any manual direction override.
    pub fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
        self.direction_override = None;
    }

    /// Returns the active UI text direction (including any explicit `view.direction` override).
    #[must_use]
    pub const fn direction(&self) -> TextDirection {
        match self.direction_override {
            Some(dir) => dir,
            None => self.locale.direction(),
        }
    }

    /// Sets or clears an explicit UI chrome [`TextDirection`] override (`None` follows locale).
    pub fn set_direction_override(&mut self, direction: Option<TextDirection>) {
        self.direction_override = direction;
    }

    /// Returns the explicit UI chrome [`TextDirection`] override (`None` follows active locale).
    #[must_use]
    pub const fn direction_override(&self) -> Option<TextDirection> {
        self.direction_override
    }

    /// Returns the active [`PathSandbox`] policy controlling filesystem reads and writes.
    #[must_use]
    pub const fn sandbox(&self) -> &PathSandbox {
        &self.sandbox
    }

    /// Replaces the active [`PathSandbox`] policy for subsequent filesystem commands.
    pub fn set_sandbox(&mut self, sandbox: PathSandbox) {
        self.sandbox = sandbox;
    }

    /// Returns the active [`SessionPolicy`] controlling command and feature locks.
    #[must_use]
    pub const fn policy(&self) -> &SessionPolicy {
        &self.policy
    }

    /// Replaces the active [`SessionPolicy`] for this session.
    pub fn set_policy(&mut self, policy: SessionPolicy) {
        self.policy = policy;
    }

    /// Attaches or clears an [`AuditSink`] for this session.
    pub fn set_audit_sink(&mut self, sink: Option<Arc<dyn AuditSink>>) {
        self.audit_sink = sink;
    }

    /// Emits an [`AuditEvent`] to the configured [`AuditSink`], if any.
    pub fn emit_audit_event(&self, kind: AuditEventKind, detail: impl Into<String>) {
        if let Some(sink) = &self.audit_sink {
            sink.record(&AuditEvent {
                kind,
                document_id: self.document_id.as_str().to_owned(),
                detail: detail.into(),
            });
        }
    }

    /// Queries [`CanExecuteState`] for `id` using the built-in [`crate::commands::CommandRegistry`].
    #[must_use]
    pub fn can_execute(&self, id: &CommandId) -> CanExecuteState {
        if self.policy.is_command_blocked(id.as_str()) {
            return CanExecuteState {
                enabled: false,
                active: false,
                reason_key: None,
                reason: "disabled by policy".to_owned(),
            };
        }
        builtin_registry().can_execute(self, id)
    }

    /// Dispatches `req` through the built-in [`crate::commands::CommandRegistry`] with atomic panic rollback.
    pub fn execute_command(&mut self, req: CommandRequest) -> Result<CommandOutcome, CommandError> {
        if self.policy.is_command_blocked(req.command.as_str()) {
            self.emit_audit_event(AuditEventKind::PolicyBlockedCommand, req.command.as_str());
            return Err(CommandError::Engine(EngineError::SecurityViolation(format!(
                "command `{}` blocked by session policy",
                req.command.as_str()
            ))));
        }
        builtin_registry().execute(self, req)
    }

    /// Executes `f` inside a `catch_unwind` atomic rollback boundary restoring store, selection,
    /// IME, lifecycle, format painter, and layout flags on panic or error.
    pub fn run_protected_mutation<F>(
        &mut self,
        command: CommandId,
        f: F,
    ) -> Result<CommandOutcome, CommandError>
    where
        F: FnOnce(&mut Self) -> Result<(bool, serde_json::Value), CommandError>,
    {
        let label = format!("command `{command}`");
        let (changed, data) = self.run_protected_op(&label, f)?;
        Ok(CommandOutcome {
            command,
            revision: self.store.revision(),
            changed,
            data,
            snapshot: self.snapshot(),
        })
    }

    /// Executes `f` inside a `catch_unwind` atomic rollback boundary restoring full session state
    /// on panic or error, and marks lifecycle dirty / notifies AutoRecover on commit.
    pub(crate) fn run_protected_op<T, F>(&mut self, op_label: &str, f: F) -> Result<T, CommandError>
    where
        F: FnOnce(&mut Self) -> Result<T, CommandError>,
    {
        let backup = self.capture_mutation_backup();
        let prev_suppress = self.suppress_recovery_notify;
        self.suppress_recovery_notify = true;
        let result = rocx_recovery::with_suppressed_crash_notice(|| {
            catch_unwind(AssertUnwindSafe(|| f(self)))
        });
        self.suppress_recovery_notify = prev_suppress;

        match result {
            Err(panic_payload) => {
                self.restore_mutation_backup(backup);
                let msg = format_panic_payload(&panic_payload);
                Err(CommandError::InternalError(format!(
                    "{op_label} panicked and rolled back atomically: {msg}"
                )))
            }
            Ok(Err(err)) => {
                self.restore_mutation_backup(backup);
                Err(err)
            }
            Ok(Ok(value)) => {
                let rev = self.store.revision();
                if self.lifecycle.dirty || rev != self.lifecycle.saved_revision {
                    self.lifecycle.dirty = true;
                    self.notify_recovery_if_dirty();
                }
                Ok(value)
            }
        }
    }

    fn capture_mutation_backup(&self) -> SessionMutationBackup {
        SessionMutationBackup {
            store: self.store.clone(),
            layout: self.layout.clone(),
            layout_revision: self.layout_revision,
            layout_dirty: self.layout_dirty,
            pending_layout_change: self.pending_layout_change.clone(),
            locale: self.locale,
            direction_override: self.direction_override,
            chrome_mode: self.chrome_mode,
            view_mode: self.view_mode,
            viewport_width_pt: self.viewport_width_pt,
            page_spread_mode: self.page_spread_mode,
            hide_whitespace: self.hide_whitespace,
            full_screen: self.full_screen,
            split_view_mode: self.split_view_mode,
            split_view_ratio: self.split_view_ratio,
            print_preview_grid: self.print_preview_grid,
            ui_theme_preference: self.ui_theme_preference,
            dark_canvas: self.dark_canvas,
            show_gridlines: self.show_gridlines,
            snap_to_grid: self.snap_to_grid,
            show_baseline_grid: self.show_baseline_grid,
            show_boundaries: self.show_boundaries,
            grid_config: self.grid_config,
            ui_scale: self.ui_scale,
            show_style_spotlight: self.show_style_spotlight,
            show_language_tags: self.show_language_tags,
            form_design_mode: self.form_design_mode,
            ribbon_collapsed: self.ribbon_collapsed,
            zoom: self.zoom,
            author: self.author.clone(),
            date_override: self.date_override.clone(),
            markup_mode: self.markup_mode,
            markup_filter: self.markup_filter.clone(),
            active_change_id: self.active_change_id,
            active_comment_id: self.active_comment_id.clone(),
            viewing_mode: self.viewing_mode,
            reviewing_pane_open: self.reviewing_pane_open,
            comments_pane_open: self.comments_pane_open,
            version_history_pane_open: self.version_history_pane_open,
            pending_compare_package: self.pending_compare_package.clone(),
            last_versioning_warning: self.last_versioning_warning.clone(),
            last_signature_warning: self.last_signature_warning.clone(),
            selection: self.selection.clone(),
            hf_context: self.hf_context,
            ime: self.ime.clone(),
            format_painter: self.format_painter.clone(),
            pending_run_props: self.pending_run_props.clone(),
            pending_run_opentype: self.pending_run_opentype,
            pending_run_variations: self.pending_run_variations.clone(),
            last_clipboard: self.last_clipboard.clone(),
            lifecycle: self.lifecycle.clone(),
            redaction_marks: self.redaction_marks.clone(),
            suspended_redaction_marks: self.suspended_redaction_marks.clone(),
            next_redaction_id: self.next_redaction_id,
            text_summary_rev: self.text_summary_rev,
            text_summary: self.text_summary,
            proof_custom_dict: self.proof.custom_dictionary().clone(),
            proof_ignored_words: self.proof.ignored_words().clone(),
            proof_rule_config: self.proof.rule_config().clone(),
            proof_ignored_rules: self.proof.ignored_rules().clone(),
            proof_languagetool_config: self.proof.languagetool_config().clone(),
            sandbox: self.sandbox.clone(),
            master_expansion: self.master_expansion.clone(),
            master_expansion_undo: self.master_expansion_undo.clone(),
            master_expansion_redo: self.master_expansion_redo.clone(),
            last_master_history_group: self.last_master_history_group.clone(),
            mail_merge: self.mail_merge.clone(),
        }
    }

    fn restore_mutation_backup(&mut self, backup: SessionMutationBackup) {
        self.store = backup.store;
        self.layout_cache.clear();
        self.layout = backup.layout;
        self.layout_revision = backup.layout_revision;
        self.layout_dirty = backup.layout_dirty;
        self.pending_layout_change = backup.pending_layout_change;
        self.locale = backup.locale;
        self.direction_override = backup.direction_override;
        self.chrome_mode = backup.chrome_mode;
        self.view_mode = backup.view_mode;
        self.viewport_width_pt = backup.viewport_width_pt;
        self.page_spread_mode = backup.page_spread_mode;
        self.hide_whitespace = backup.hide_whitespace;
        self.full_screen = backup.full_screen;
        self.split_view_mode = backup.split_view_mode;
        self.split_view_ratio = backup.split_view_ratio;
        self.print_preview_grid = backup.print_preview_grid;
        self.ui_theme_preference = backup.ui_theme_preference;
        self.dark_canvas = backup.dark_canvas;
        self.show_gridlines = backup.show_gridlines;
        self.snap_to_grid = backup.snap_to_grid;
        self.show_baseline_grid = backup.show_baseline_grid;
        self.show_boundaries = backup.show_boundaries;
        self.grid_config = backup.grid_config;
        self.ui_scale = backup.ui_scale;
        self.show_style_spotlight = backup.show_style_spotlight;
        self.show_language_tags = backup.show_language_tags;
        self.form_design_mode = backup.form_design_mode;
        self.ribbon_collapsed = backup.ribbon_collapsed;
        self.zoom = backup.zoom;
        self.author = backup.author;
        self.date_override = backup.date_override;
        self.markup_mode = backup.markup_mode;
        self.markup_filter = backup.markup_filter;
        self.active_change_id = backup.active_change_id;
        self.active_comment_id = backup.active_comment_id;
        self.viewing_mode = backup.viewing_mode;
        self.reviewing_pane_open = backup.reviewing_pane_open;
        self.comments_pane_open = backup.comments_pane_open;
        self.version_history_pane_open = backup.version_history_pane_open;
        self.pending_compare_package = backup.pending_compare_package;
        self.last_versioning_warning = backup.last_versioning_warning;
        self.last_signature_warning = backup.last_signature_warning;
        self.selection = backup.selection;
        self.hf_context = backup.hf_context;
        self.ime = backup.ime;
        self.format_painter = backup.format_painter;
        self.pending_run_props = backup.pending_run_props;
        self.pending_run_opentype = backup.pending_run_opentype;
        self.pending_run_variations = backup.pending_run_variations;
        self.last_clipboard = backup.last_clipboard;
        self.lifecycle = backup.lifecycle;
        self.redaction_marks = backup.redaction_marks;
        self.suspended_redaction_marks = backup.suspended_redaction_marks;
        self.next_redaction_id = backup.next_redaction_id;
        self.text_summary_rev = backup.text_summary_rev;
        self.text_summary = backup.text_summary;
        *self.proof.custom_dictionary_mut() = backup.proof_custom_dict;
        *self.proof.ignored_words_mut() = backup.proof_ignored_words;
        self.proof.set_rule_config(backup.proof_rule_config);
        self.proof.clear_ignored_rules();
        for rule_id in backup.proof_ignored_rules {
            self.proof.ignore_rule(&rule_id);
        }
        let _ = self
            .proof
            .set_languagetool_config(backup.proof_languagetool_config);
        self.proof.clear_cache();
        self.cached_cascade = OnceLock::new();
        self.sandbox = backup.sandbox;
        self.master_expansion = backup.master_expansion;
        self.master_expansion_undo = backup.master_expansion_undo;
        self.master_expansion_redo = backup.master_expansion_redo;
        self.last_master_history_group = backup.last_master_history_group;
        self.mail_merge = backup.mail_merge;
        self.sync_store_signature_provider();
    }

    pub(crate) fn last_clipboard_arc(&self) -> Option<Arc<ClipboardPayload>> {
        self.last_clipboard.clone()
    }

    pub(crate) fn style_cascade(&self) -> Arc<StyleCascade> {
        let entry = self.cached_cascade.get_or_init(|| {
            let pkg = self.store.package();
            let styles_root = styles_part_id(pkg)
                .and_then(|id| pkg.part(&id))
                .map(|p| Arc::clone(&p.root));
            let settings_root = settings_part_id(pkg)
                .and_then(|id| pkg.part(&id))
                .map(|p| Arc::clone(&p.root));
            let theme_root = theme_part_root(pkg).map(Arc::clone);
            let theme = ThemeCatalog::from_package(pkg);
            let compat = CompatibilityProfile::from_package(pkg);
            let cascade = Arc::new(StyleCascade::from_package(pkg, &theme, &compat));
            CachedStyleCascade {
                styles_root,
                settings_root,
                theme_root,
                cascade,
            }
        });
        Arc::clone(&entry.cascade)
    }

    fn invalidate_cascade_if_stale(&mut self) {
        let Some(cached) = self.cached_cascade.get() else {
            return;
        };
        let pkg = self.store.package();
        let cur_styles = styles_part_id(pkg)
            .and_then(|id| pkg.part(&id))
            .map(|p| &p.root);
        let cur_settings = settings_part_id(pkg)
            .and_then(|id| pkg.part(&id))
            .map(|p| &p.root);
        let cur_theme = theme_part_root(pkg);
        if !opt_arc_ptr_eq(cached.styles_root.as_ref(), cur_styles)
            || !opt_arc_ptr_eq(cached.settings_root.as_ref(), cur_settings)
            || !opt_arc_ptr_eq(cached.theme_root.as_ref(), cur_theme)
        {
            self.cached_cascade = OnceLock::new();
        }
    }

    pub(crate) fn format_registry_arc(&self) -> Arc<FormatRegistry> {
        Arc::clone(&self.format_registry)
    }

    /// Returns pending collapsed-caret run properties queued for the next typed text, if any.
    #[must_use]
    pub fn pending_run_props(&self) -> Option<&[OoxmlProperty]> {
        self.pending_run_props.as_deref()
    }

    pub(crate) fn set_pending_run_props(&mut self, props: Option<Vec<OoxmlProperty>>) {
        if props.is_none() {
            self.clear_pending_run_formatting();
        } else {
            self.pending_run_props = props;
        }
    }

    /// Returns pending collapsed-caret `w14` OpenType feature settings queued for the next typed text, if any.
    #[must_use]
    pub const fn pending_run_opentype(&self) -> Option<&OpenTypeFeatureSettings> {
        self.pending_run_opentype.as_ref()
    }

    pub(crate) fn set_pending_run_opentype(&mut self, opentype: Option<OpenTypeFeatureSettings>) {
        self.pending_run_opentype = opentype;
    }

    /// Returns pending collapsed-caret variable font axis overrides queued for the next typed text, if any.
    #[must_use]
    pub fn pending_run_variations(&self) -> Option<&[FontVariationCoord]> {
        self.pending_run_variations.as_deref()
    }

    pub(crate) fn set_pending_run_variations(&mut self, vars: Option<Vec<FontVariationCoord>>) {
        self.pending_run_variations = vars;
    }

    fn clear_pending_run_formatting(&mut self) {
        self.pending_run_props = None;
        self.pending_run_opentype = None;
        self.pending_run_variations = None;
    }

    pub(crate) fn with_atomic_package_undo<T, F>(
        &mut self,
        story: StoryScope,
        selection_before: Option<SelectionMark>,
        f: F,
    ) -> Result<T, CommandError>
    where
        F: FnOnce(&mut TreePackageStore) -> Result<(T, Option<SelectionMark>), CommandError>,
    {
        let is_expanded_body = self.master_expansion.expanded && matches!(story, StoryScope::Body);
        if is_expanded_body && self.selection_touches_locked_subdoc() {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }
        let before_master = self.master_expansion.clone();
        let before_body_blocks =
            is_expanded_body.then(|| capture_body_top_blocks(self.store.package()));
        let hint_owner = before_body_blocks
            .as_ref()
            .and_then(|_| self.resolve_selection_hint_owner());
        let rev_before = self.store.revision();
        let mut reconciled_master: Option<MasterExpansionState> = None;

        let value = self
            .store
            .with_atomic_package_undo(story.clone(), selection_before, |store| {
                let (val, mark) = f(store)?;
                if let Some(ref before_blocks) = before_body_blocks {
                    let mut next_master = before_master.clone();
                    reconcile_master_expansion_after_body_edit(
                        &mut next_master,
                        before_blocks,
                        store.package(),
                        hint_owner,
                        true,
                    )?;
                    reconciled_master = Some(next_master);
                }
                Ok::<_, CommandError>((val, mark))
            })?;
        let mutated = self.store.revision() != rev_before;
        self.sync_ime_after_store_mutation(mutated.then_some(&story));
        if mutated {
            if let Some(next_master) = reconciled_master {
                self.master_expansion = next_master;
            }
            self.record_master_history_step(
                before_master,
                Some(&story),
                true,
                None,
                true,
                true,
            );
            self.refresh_summary_and_layout(None);
            self.lifecycle.dirty = self.store.revision() != self.lifecycle.saved_revision;
            if self.lifecycle.dirty {
                self.notify_recovery_if_dirty();
            }
        }
        Ok(value)
    }

    pub(crate) fn selection_mut_direct(&mut self) -> &mut DocumentSelection {
        &mut self.selection
    }

    pub(crate) fn build_delete_selection_ops(
        &mut self,
        story: &StoryScope,
        ordered: &OrderedSelection,
    ) -> Result<Vec<TreeDocOp>, CommandError> {
        self.build_selection_delete_ops(story, ordered)
    }

    pub(crate) fn mark_explicit_save(
        &mut self,
        new_source: Option<(PathBuf, FormatId)>,
    ) -> Result<(), CommandError> {
        if let Some((path, format)) = new_source {
            self.lifecycle.display_name = extract_display_name(Some(&path));
            self.lifecycle.source_path = Some(path);
            self.lifecycle.opened_format = format;
            self.lifecycle.lossy_source = false;
            if let Some(handle) = &self.recovery {
                handle.set_source_name(&self.document_id, self.lifecycle.display_name.clone())?;
            }
        }
        self.lifecycle.dirty = false;
        self.lifecycle.saved_revision = self.store.revision();
        if let Some(handle) = &self.recovery {
            handle.mark_saved_and_clear(&self.document_id)?;
        }
        Ok(())
    }

    pub(crate) fn replace_loaded_document(
        &mut self,
        package: OoxmlPackage,
        source_path: Option<PathBuf>,
        display_name: Option<String>,
        opened_format: FormatId,
        lossy_source: bool,
        import_warnings: Vec<ImportWarning>,
    ) -> Result<(), CommandError> {
        let mut store = TreePackageStore::new(package);
        store.set_signature_provider(Some(Arc::clone(&self.security_providers.signature)));
        let initial_rev = store.revision();
        let main_part_id = store.package().main_part_id().clone();
        let first_para = store
            .body()
            .index()
            .paragraphs()
            .first()
            .copied()
            .unwrap_or(NodeId(0));
        let selection = DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: first_para,
                utf16_offset: 0,
            },
        );
        let text_summary = compute_package_text_summary(store.package());

        if let Some(handle) = &self.recovery {
            handle.set_source_name(&self.document_id, display_name.clone())?;
            handle.mark_saved_and_clear(&self.document_id)?;
        }
        if !self.lifecycle.dirty
            && let Some(backup_path) = self.sibling_original_backup.take()
        {
            let _ = std::fs::remove_file(backup_path);
        }
        self.original_source_bytes = None;
        self.original_preserved_for_edit = false;
        self.predecoded_media = None;
        self.preprobed_media = None;
        self.strict_sandbox_media = false;
        if let Ok(mut qc) = self.query_cache.lock() {
            *qc = SessionQueryCache::default();
        }

        self.store = store;
        if self.fonts.mode() == DiscoveryMode::BundledAndSystem {
            let doc_fonts = rocx_store::collect_document_font_families(self.store.package());
            let _ = self.fonts.prewarm_families(&doc_fonts);
        }
        self.proof.clear_ignored_words();
        self.proof.clear_cache();
        self.layout_cache.clear();
        self.layout = None;
        self.layout_revision = None;
        self.layout_dirty = true;
        self.pending_layout_change = None;
        self.selection = selection;
        self.ime = ImeCompositionState::inactive();
        self.format_painter = FormatPainterState::default();
        self.clear_pending_run_formatting();
        self.active_change_id = None;
        self.active_comment_id = None;
        self.viewing_mode = false;
        self.pending_compare_package = None;
        self.last_versioning_warning = None;
        self.last_signature_warning = None;
        self.lifecycle = DocumentLifecycleState {
            source_path,
            display_name,
            opened_format,
            lossy_source,
            allow_autorecover: self.lifecycle.allow_autorecover,
            dirty: false,
            saved_revision: initial_rev,
            import_warnings,
        };
        self.text_summary_rev = initial_rev;
        self.text_summary = text_summary;
        self.redaction_marks.clear();
        self.suspended_redaction_marks.clear();
        self.next_redaction_id = 1;
        self.cached_cascade = OnceLock::new();
        self.master_expansion = MasterExpansionState::default();
        self.master_expansion_undo.clear();
        self.master_expansion_redo.clear();
        self.last_master_history_group = None;
        self.mail_merge = SessionMailMergeState::default();
        Ok(())
    }

    pub(crate) fn restore_version_package(
        &mut self,
        package: OoxmlPackage,
    ) -> Result<(), CommandError> {
        let source_path = self.lifecycle.source_path.clone();
        let display_name = self.lifecycle.display_name.clone();
        let opened_format = self.lifecycle.opened_format.clone();
        let lossy_source = self.lifecycle.lossy_source;
        let saved_original_bytes = self.original_source_bytes.take();
        let saved_sibling_backup = self.sibling_original_backup.take();
        self.replace_loaded_document(
            package,
            source_path,
            display_name,
            opened_format,
            lossy_source,
            Vec::new(),
        )?;
        self.original_source_bytes = saved_original_bytes;
        self.sibling_original_backup = saved_sibling_backup;
        self.original_preserved_for_edit = self.sibling_original_backup.is_some();
        self.lifecycle.dirty = true;
        self.lifecycle.saved_revision = RevisionId(u64::MAX);
        self.notify_recovery_if_dirty();
        Ok(())
    }

    pub(crate) fn clear_stale_review_ids(&mut self) {
        if let Some(active_change) = self.active_change_id {
            let keep = rocx_review::RevisionInventory::scan(self.store.package())
                .is_ok_and(|inv| inv.group(active_change).is_some());
            if !keep {
                self.active_change_id = None;
            }
        }
        if let Some(active_comment) = self.active_comment_id.as_deref() {
            let keep = rocx_store::list_comments(self.store.package())
                .iter()
                .any(|c| c.id == active_comment);
            if !keep {
                self.active_comment_id = None;
            }
        }
    }

    pub(crate) fn normalize_selection_after_mutation(&mut self) {
        let current_story = self.selection.story().clone();
        if self.normalize_selection_in_story(&current_story).is_ok() {
            return;
        }
        let _ = self.set_story_and_collapse(StoryScope::Body);
    }

    /// Returns the active reviewer identity attached to newly authored tracked changes and comments.
    #[must_use]
    pub const fn author(&self) -> &AuthorIdentity {
        &self.author
    }

    /// Replaces the active reviewer identity used for tracked authoring and comments.
    pub fn set_author(&mut self, author: AuthorIdentity) {
        self.author = author;
    }

    /// Returns the optional deterministic ISO-8601 UTC timestamp override.
    #[must_use]
    pub fn date_override(&self) -> Option<&str> {
        self.date_override.as_deref()
    }

    /// Sets or clears the optional deterministic ISO-8601 UTC timestamp override.
    pub fn set_date_override(&mut self, date_override: Option<String>) {
        self.date_override = date_override;
    }

    /// Builds a [`TrackedAuthoringConfig`] from the session's active author and date override.
    #[must_use]
    pub fn authoring_config(&self) -> TrackedAuthoringConfig {
        TrackedAuthoringConfig {
            author: self.author.clone(),
            date_override: self.date_override.clone(),
        }
    }

    pub(crate) fn is_tracked_authoring(&self) -> bool {
        let tracking = read_tracking_settings(self.store.package());
        tracking.track_revisions || tracking.restricted_to_tracked_changes
    }

    /// Returns `true` when session-local Viewing mode is enabled.
    #[must_use]
    pub const fn is_viewing_mode(&self) -> bool {
        self.viewing_mode
    }

    /// Sets session-local Viewing mode, clearing transient authoring state when entering Viewing.
    pub fn set_viewing_mode(&mut self, viewing: bool) {
        self.viewing_mode = viewing;
        if viewing {
            self.format_painter = FormatPainterState::default();
            self.clear_pending_run_formatting();
        }
    }

    /// Computes the effective [`EditorMode`] from session Viewing mode, document protection, and tracking.
    #[must_use]
    pub fn editor_mode(&self) -> EditorMode {
        let prot = read_document_protection(self.store.package());
        if self.viewing_mode
            || (prot.enforced
                && matches!(
                    prot.edit,
                    DocumentProtectionEdit::ReadOnly | DocumentProtectionEdit::Comments
                ))
        {
            EditorMode::Viewing
        } else if self.is_tracked_authoring() {
            EditorMode::Reviewing
        } else {
            EditorMode::Editing
        }
    }

    pub(crate) fn tracked_authoring_config_opt(&self) -> Option<TrackedAuthoringConfig> {
        self.is_tracked_authoring().then(|| self.authoring_config())
    }

    /// Returns the active layout and selection [`MarkupViewMode`].
    #[must_use]
    pub const fn markup_mode(&self) -> MarkupViewMode {
        self.markup_mode
    }

    /// Updates [`Self::markup_mode`], remaps selection and redaction coordinates cleanly, and invalidates layout.
    pub fn set_markup_mode(&mut self, mode: MarkupViewMode) {
        if self.markup_mode == mode {
            return;
        }
        let old_mode = self.markup_mode;
        let filter = self.markup_filter.clone();
        self.remap_selection_between_views(old_mode, &filter, mode, &filter);
        self.remap_redaction_marks_between_views(ViewTransition {
            from_mode: old_mode,
            from_filter: &filter,
            to_mode: mode,
            to_filter: &filter,
        });
        self.markup_mode = mode;
        let story = self.selection.story().clone();
        let _ = self.normalize_selection_in_story(&story);
        self.layout = None;
        self.layout_dirty = true;
        self.pending_layout_change = None;
    }

    /// Returns the active [`MarkupFilter`] governing reviewer visibility in layout and projections.
    #[must_use]
    pub const fn markup_filter(&self) -> &MarkupFilter {
        &self.markup_filter
    }

    /// Updates [`Self::markup_filter`], remaps selection and redaction coordinates cleanly, and invalidates layout.
    pub fn set_markup_filter(&mut self, filter: MarkupFilter) {
        if self.markup_filter == filter {
            return;
        }
        let mode = self.markup_mode;
        let old_filter = std::mem::replace(&mut self.markup_filter, filter);
        let new_filter = self.markup_filter.clone();
        self.remap_selection_between_views(mode, &old_filter, mode, &new_filter);
        self.remap_redaction_marks_between_views(ViewTransition {
            from_mode: mode,
            from_filter: &old_filter,
            to_mode: mode,
            to_filter: &new_filter,
        });
        let story = self.selection.story().clone();
        let _ = self.normalize_selection_in_story(&story);
        self.layout = None;
        self.layout_dirty = true;
        self.pending_layout_change = None;
    }

    /// Returns the currently highlighted revision group identifier, if any.
    #[must_use]
    pub const fn active_change_id(&self) -> Option<RevisionChangeId> {
        self.active_change_id
    }

    /// Updates the currently highlighted revision group identifier.
    pub fn set_active_change_id(&mut self, id: Option<RevisionChangeId>) {
        self.active_change_id = id;
    }

    /// Returns the currently focused comment identifier, if any.
    #[must_use]
    pub fn active_comment_id(&self) -> Option<&str> {
        self.active_comment_id.as_deref()
    }

    /// Updates the currently focused comment identifier.
    pub fn set_active_comment_id(&mut self, id: Option<String>) {
        self.active_comment_id = id;
    }

    /// Returns `true` when the Reviewing Changes pane is open.
    #[must_use]
    pub const fn reviewing_pane_open(&self) -> bool {
        self.reviewing_pane_open
    }

    /// Sets whether the Reviewing Changes pane is open.
    pub fn set_reviewing_pane_open(&mut self, open: bool) {
        self.reviewing_pane_open = open;
    }

    /// Returns `true` when the Comments pane is open.
    #[must_use]
    pub const fn comments_pane_open(&self) -> bool {
        self.comments_pane_open
    }

    /// Sets whether the Comments pane is open.
    pub fn set_comments_pane_open(&mut self, open: bool) {
        self.comments_pane_open = open;
    }

    /// Returns `true` when the Version History pane is open.
    #[must_use]
    pub const fn version_history_pane_open(&self) -> bool {
        self.version_history_pane_open
    }

    /// Sets whether the Version History pane is open.
    pub fn set_version_history_pane_open(&mut self, open: bool) {
        self.version_history_pane_open = open;
    }

    /// Returns the configured [`VersionStore`] handle, if any.
    #[must_use]
    pub fn version_store(&self) -> Option<&Arc<VersionStore>> {
        self.version_store.as_ref()
    }

    /// Configures or clears the local [`VersionStore`] handle used for auto-save snapshots.
    pub fn set_version_store(&mut self, store: Option<Arc<VersionStore>>) {
        self.version_store = store;
    }

    /// Returns the most recent non-fatal versioning warning captured during `save_to_path`, if any.
    #[must_use]
    pub fn last_versioning_warning(&self) -> Option<&str> {
        self.last_versioning_warning.as_deref()
    }

    /// Derives the deterministic [`VersionDocKey`] from the bound canonical path or session ID fallback.
    pub fn version_doc_key(&self) -> Result<VersionDocKey, CommandError> {
        if let Some(path) = self.lifecycle.source_path.as_deref()
            && let Some(canon) = canonicalize_version_target_path(path)
        {
            return VersionDocKey::from_canonical_path(&canon).map_err(CommandError::from);
        }
        VersionDocKey::from_stable_id(self.document_id.as_str()).map_err(CommandError::from)
    }

    /// Returns the pending compared [`OoxmlPackage`] queued for host new-window handoff, if any.
    #[must_use]
    pub const fn pending_compare_package(&self) -> Option<&OoxmlPackage> {
        self.pending_compare_package.as_ref()
    }

    /// Stages or clears a compared [`OoxmlPackage`] for host new-window handoff.
    pub fn set_pending_compare_package(&mut self, package: Option<OoxmlPackage>) {
        self.pending_compare_package = package;
    }

    /// Takes ownership of any pending compared [`OoxmlPackage`] queued for host handoff.
    pub fn take_pending_compare_package(&mut self) -> Option<OoxmlPackage> {
        self.pending_compare_package.take()
    }

    /// Projects plain UTF-8 paragraph text aligned 1:1 with the active `(markup_mode, markup_filter)`
    /// and enclosing `<w:del>` / `<w:moveFrom>` block revision state.
    #[must_use]
    pub fn project_paragraph_text(&self, paragraph: &OoxmlElement) -> String {
        let pkg = self.store.package();
        if let Some((part, index)) = self.story_part_and_index(self.selection.story())
            && find_element_opt_index(part, index, paragraph.id).is_some()
        {
            return project_paragraph_text_opt_index(
                part,
                index,
                paragraph,
                self.markup_mode,
                &self.markup_filter,
            );
        }
        for part in pkg.parts().values() {
            if find_element_in_part(part, paragraph.id).is_some() {
                return project_paragraph_text_in_part(
                    part,
                    paragraph,
                    self.markup_mode,
                    &self.markup_filter,
                );
            }
        }
        project_paragraph_for_markup_mode(paragraph, self.markup_mode, &self.markup_filter).text
    }

    /// Saves the active package atomically to `path`, binds lifecycle metadata, and records a
    /// deduplicated auto-save snapshot when [`Self::version_store`] is configured.
    ///
    /// Versioning errors (such as `LockHeld` or `QuotaExceeded`) are recorded non-fatally and
    /// never fail saving or embed custom parts into the user `.docx`.
    /// Saves the current document to `path` inferring format from extension (`.dotx`, `.md`,
    /// `.odt`, `.fodt`, `.hwpx`, or `.docx`).
    pub fn save_to_path(&mut self, path: &Path) -> Result<PathBuf, CommandError> {
        let fmt = infer_save_format_from_path(path);
        self.save_to_path_with_format(path, fmt, true)
    }

    /// Saves the current document to `path` while stripping `_xmlsignatures/*` digital signature
    /// parts from the exported package (for Community Save As on edited signed documents).
    pub fn save_to_path_stripping_signatures(&mut self, path: &Path) -> Result<PathBuf, CommandError> {
        let fmt = infer_save_format_from_path(path);
        Ok(self
            .save_to_path_with_format_detailed_inner(path, fmt, true, true)?
            .path)
    }

    /// Infers a built-in [`FormatId`] from `path`'s file extension (`.docx`, `.dotx`, `.docm`,
    /// `.dotm`, `.md`, `.markdown`, `.odt`, `.fodt`, `.hwpx`, `.pdf`, `.rtf`, `.txt`, `.html`,
    /// `.htm`, or `.epub`).
    #[must_use]
    pub fn infer_format_from_path(path: &Path) -> Option<FormatId> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)?;
        match ext.as_str() {
            "docx" => Some(FormatId::Docx),
            "dotx" => Some(FormatId::Dotx),
            "docm" => Some(FormatId::Docm),
            "dotm" => Some(FormatId::Dotm),
            "doc" => Some(FormatId::Doc),
            "md" | "markdown" => Some(FormatId::Markdown),
            "odt" => Some(FormatId::Odt),
            "fodt" => Some(FormatId::Fodt),
            "hwpx" => Some(FormatId::Hwpx),
            "pdf" => Some(FormatId::Pdf),
            "rtf" => Some(FormatId::Rtf),
            "txt" => Some(FormatId::PlainText),
            "html" | "htm" => Some(FormatId::Html),
            "epub" => Some(FormatId::Epub),
            "wpd" | "wp" | "wp5" | "wp6" => Some(FormatId::Wpd),
            _ => None,
        }
    }

    /// Opens `path` inside [`Self::sandbox`], importing all built-in formats inside an isolated
    /// worker process using [`SandboxPolicy::standard()`].
    pub fn open_file(&mut self, path: &Path) -> Result<Vec<ImportWarning>, CommandError> {
        self.open_file_with_policy(path, &SandboxPolicy::standard())
    }

    /// Opens `path` inside [`Self::sandbox`] under an explicit [`SandboxPolicy`].
    pub fn open_file_with_policy(
        &mut self,
        path: &Path,
        policy: &SandboxPolicy,
    ) -> Result<Vec<ImportWarning>, CommandError> {
        let resolved = self.sandbox.resolve_read_path(path)?;
        crate::sandbox::ensure_safe_read_leaf(path)?;
        let limits = self.resource_limits;
        let bytes = crate::sandbox::read_bounded_regular_file(&resolved, limits.max_package_bytes)?;
        let ext = resolved.extension().and_then(|s| s.to_str());
        let fmt = self
            .format_registry
            .detect_format(&bytes, ext, None)
            .ok_or_else(|| {
                CommandError::BadRequest(format!(
                    "unable to recognize document format for `{}`",
                    resolved.display()
                ))
            })?;
        let sandboxed = self.import_via_sandbox_or_custom(
            &fmt,
            &bytes,
            &ImportOptions {
                limits,
                source_path: Some(resolved.clone()),
                ..ImportOptions::default()
            },
            policy,
        )?;
        let display_name = resolved
            .file_name()
            .and_then(|s| s.to_str())
            .map(ToOwned::to_owned);
        self.finish_sandboxed_open(fmt, sandboxed, Some(resolved), display_name)
    }

    /// Imports `bytes` inside [`Self::sandbox`] using [`SandboxPolicy::standard()`] without
    /// binding a filesystem `source_path` (for Android SAF content URIs or memory buffers).
    pub fn open_bytes(
        &mut self,
        bytes: &[u8],
        display_name: Option<&str>,
        extension_hint: Option<&str>,
    ) -> Result<Vec<ImportWarning>, CommandError> {
        self.open_bytes_with_policy(
            bytes,
            display_name,
            extension_hint,
            &SandboxPolicy::standard(),
        )
    }

    /// Imports `bytes` inside [`Self::sandbox`] under an explicit [`SandboxPolicy`] without
    /// binding a filesystem `source_path`.
    pub fn open_bytes_with_policy(
        &mut self,
        bytes: &[u8],
        display_name: Option<&str>,
        extension_hint: Option<&str>,
        policy: &SandboxPolicy,
    ) -> Result<Vec<ImportWarning>, CommandError> {
        self.open_bytes_with_policy_and_password(bytes, display_name, extension_hint, policy, None)
    }

    /// Imports `bytes` inside [`Self::sandbox`] with an optional decryption credential.
    pub fn open_bytes_with_password(
        &mut self,
        bytes: &[u8],
        display_name: Option<&str>,
        extension_hint: Option<&str>,
        password: Option<SecretCredential>,
    ) -> Result<Vec<ImportWarning>, CommandError> {
        self.open_bytes_with_policy_and_password(
            bytes,
            display_name,
            extension_hint,
            &SandboxPolicy::standard(),
            password,
        )
    }

    fn open_bytes_with_policy_and_password(
        &mut self,
        bytes: &[u8],
        display_name: Option<&str>,
        extension_hint: Option<&str>,
        policy: &SandboxPolicy,
        password: Option<SecretCredential>,
    ) -> Result<Vec<ImportWarning>, CommandError> {
        let limits = self.resource_limits;
        if bytes.len() > limits.max_package_bytes {
            return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                format!(
                    "document payload ({} bytes) exceeds {} byte limit",
                    bytes.len(),
                    limits.max_package_bytes
                ),
            )));
        }
        let ext = resolve_extension_hint(extension_hint, display_name);
        let fmt = self
            .format_registry
            .detect_format(bytes, ext, None)
            .ok_or_else(|| {
                let label = display_name.unwrap_or("<bytes>");
                CommandError::BadRequest(format!(
                    "unable to recognize document format for `{label}`"
                ))
            })?;
        let sandboxed = self.import_via_sandbox_or_custom(
            &fmt,
            bytes,
            &ImportOptions {
                limits,
                source_path: None,
                password,
                security_providers: Some(self.security_providers.clone()),
                ..ImportOptions::default()
            },
            policy,
        )?;
        let owned_name = display_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        self.finish_sandboxed_open(fmt, sandboxed, None, owned_name)
    }

    fn finish_sandboxed_open(
        &mut self,
        fmt: FormatId,
        sandboxed: SandboxedImportResult,
        candidate_source_path: Option<PathBuf>,
        candidate_display_name: Option<String>,
    ) -> Result<Vec<ImportWarning>, CommandError> {
        let predecoded = Arc::clone(&sandboxed.predecoded_media);
        let preprobed = Arc::clone(&sandboxed.preprobed_media);
        let embedded_fonts = sandboxed.validated_embedded_fonts;
        let outcome = sandboxed.import;
        let converted_dotx_to_doc = matches!(fmt, FormatId::Dotx | FormatId::Dotm)
            && outcome.package.package_kind() == PackageKind::Document;
        let opened_format = if converted_dotx_to_doc {
            FormatId::Docx
        } else {
            fmt
        };
        let lossy = !is_native_editable_format(&opened_format)
            || (outcome.lossy_source
                && matches!(
                    opened_format,
                    FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
                ));
        let source_path = if !lossy && !converted_dotx_to_doc {
            candidate_source_path
        } else {
            None
        };
        let display_name = if converted_dotx_to_doc {
            None
        } else {
            candidate_display_name
        };
        let warnings = outcome.warnings.clone();
        self.replace_loaded_document(
            outcome.package,
            source_path,
            display_name,
            opened_format,
            lossy,
            outcome.warnings,
        )?;
        if !matches!(self.lifecycle.opened_format, FormatId::Custom(_)) {
            self.install_sandboxed_media_and_fonts(predecoded, preprobed, &embedded_fonts);
        }
        Ok(warnings)
    }

    /// Non-destructively exports the active package to `path` using `fmt` inside [`Self::sandbox`].
    pub fn export_to_path_with_format(
        &mut self,
        path: &Path,
        fmt: FormatId,
    ) -> Result<PathBuf, CommandError> {
        Ok(self.export_to_path_with_format_bytes(path, fmt)?.0)
    }

    /// Non-destructively exports the active package to an in-memory byte buffer using `fmt`,
    /// enforcing [`SessionPolicy::is_export_format_blocked`] and [`SessionPolicy::require_audit_logging`].
    pub fn export_to_bytes(&mut self, fmt: FormatId) -> Result<Vec<u8>, CommandError> {
        Ok(self.export_to_bytes_with_diagnostics(fmt)?.0)
    }

    fn export_to_bytes_with_diagnostics(
        &mut self,
        fmt: FormatId,
    ) -> Result<(Vec<u8>, usize, rocx_contracts::FidelityDiagnostics), CommandError> {
        if self.policy.is_export_format_blocked(fmt.as_str()) {
            self.emit_audit_event(AuditEventKind::PolicyBlockedCommand, fmt.as_str());
            return Err(CommandError::Engine(EngineError::SecurityViolation(format!(
                "export format `{}` blocked by session policy",
                fmt.as_str()
            ))));
        }
        let layout_snapshot = if fmt == FormatId::Pdf {
            Some(self.ensure_print_layout_arc()?)
        } else {
            None
        };
        let page_count = layout_snapshot.as_ref().map_or(0, |l| l.pages.len());
        let artifact = {
            let registry = self.format_registry_arc();
            let ctx = ExportContext {
                package: self.store.package(),
                layout: layout_snapshot.as_deref(),
                fonts: Some(self.fonts()),
            };
            let export_opts = ExportOptions {
                security_providers: Some(self.security_providers.clone()),
                ..ExportOptions::default()
            };
            registry.export_bytes(&fmt, &ctx, &export_opts)?
        };
        if self.policy.require_audit_logging {
            self.emit_audit_event(AuditEventKind::DocumentExported, fmt.as_str());
        }
        Ok((artifact.bytes, page_count, artifact.diagnostics))
    }

    pub(crate) fn mail_merge_state(&self) -> &SessionMailMergeState {
        &self.mail_merge
    }

    pub(crate) fn set_mail_merge_dataset(
        &mut self,
        dataset: MailMergeDataset,
        source_path: Option<String>,
    ) {
        let kind = dataset.source_kind;
        let first_idx = (!dataset.rows.is_empty()).then_some(0);
        self.mail_merge.dataset = Some(Arc::new(dataset));
        self.mail_merge.source_path = source_path;
        self.mail_merge.source_kind = Some(kind);
        self.mail_merge.preview_record = first_idx;
        self.refresh_mail_merge_preview_cache();
    }

    pub(crate) fn clear_mail_merge_dataset(&mut self) {
        self.mail_merge = SessionMailMergeState::default();
        self.layout_dirty = true;
        self.layout = None;
    }

    pub(crate) fn set_mail_merge_preview_record(
        &mut self,
        record_index: Option<usize>,
    ) -> Result<(), CommandError> {
        if let Some(idx) = record_index {
            let len = self
                .mail_merge
                .dataset
                .as_ref()
                .map_or(0, |ds| ds.rows.len());
            if idx >= len {
                return Err(CommandError::BadRequest(format!(
                    "mail merge preview recordIndex {idx} out of bounds (rowCount={len})"
                )));
            }
        }
        self.mail_merge.preview_record = record_index;
        self.refresh_mail_merge_preview_cache();
        Ok(())
    }

    pub(crate) fn refresh_mail_merge_preview_cache(&mut self) {
        let next = match (&self.mail_merge.dataset, self.mail_merge.preview_record) {
            (Some(ds), Some(idx)) if idx < ds.rows.len() => {
                let field_map = read_mail_merge_settings(self.store.package())
                    .map(|s| s.field_maps().to_vec())
                    .unwrap_or_default();
                let rec_num = u32::try_from(idx.saturating_add(1)).unwrap_or(u32::MAX);
                Some(MailMergePreviewData {
                    record_number: rec_num,
                    merge_seq: rec_num,
                    records: ds.preview_window(idx, MAX_MAIL_MERGE_PREVIEW_WINDOW),
                    field_map,
                })
            }
            _ => None,
        };
        if self.mail_merge.preview_cache != next {
            self.mail_merge.preview_cache = next;
            self.layout_dirty = true;
            self.layout = None;
        }
    }

    pub(crate) fn export_package_to_pdf_bytes(
        &self,
        pkg: &OoxmlPackage,
    ) -> Result<Vec<u8>, CommandError> {
        if self.policy.is_export_format_blocked(FormatId::Pdf.as_str()) {
            self.emit_audit_event(AuditEventKind::PolicyBlockedCommand, FormatId::Pdf.as_str());
            return Err(CommandError::Engine(EngineError::SecurityViolation(
                "export format `pdf` blocked by session policy".to_owned(),
            )));
        }
        let registry = self.format_registry_arc();
        let ctx = ExportContext {
            package: pkg,
            layout: None,
            fonts: Some(self.fonts()),
        };
        let export_opts = ExportOptions {
            security_providers: Some(self.security_providers.clone()),
            ..ExportOptions::default()
        };
        let artifact = registry.export_bytes(&FormatId::Pdf, &ctx, &export_opts)?;
        if self.policy.require_audit_logging {
            self.emit_audit_event(AuditEventKind::DocumentExported, FormatId::Pdf.as_str());
        }
        Ok(artifact.bytes)
    }

    pub(crate) fn export_to_path_with_format_bytes(
        &mut self,
        path: &Path,
        fmt: FormatId,
    ) -> Result<(PathBuf, usize), CommandError> {
        let (written, bytes, _, _) = self.export_to_path_with_format_diagnostics(path, fmt)?;
        Ok((written, bytes))
    }

    pub(crate) fn export_to_path_with_format_diagnostics(
        &mut self,
        path: &Path,
        fmt: FormatId,
    ) -> Result<(PathBuf, usize, usize, rocx_contracts::FidelityDiagnostics), CommandError> {
        let _ = self.sandbox.resolve_write_path(path)?;
        let (bytes, page_count, diagnostics) = self.export_to_bytes_with_diagnostics(fmt)?;
        let written_path =
            crate::commands::io_ops::write_document_bytes(&self.sandbox, path, &bytes)?;
        Ok((written_path, bytes.len(), page_count, diagnostics))
    }

    /// Inspects pre-export feature compatibility loss for `format` without mutating the document.
    #[must_use]
    pub fn inspect_export_loss(&self, format: &FormatId) -> ExportLossReport {
        inspect_format_export_loss(self.store.package(), format)
    }

    /// Audits identifying metadata, comments, revisions, RSIDs, printer settings, and image EXIF/tEXt.
    #[must_use]
    pub fn audit_privacy_metadata(&self) -> PrivacyAuditReport {
        store_audit_privacy_metadata(self.store.package())
    }

    /// Atomically scrubs selected privacy metadata categories inside an undoable package transaction.
    pub fn scrub_privacy_metadata(
        &mut self,
        opts: &PrivacyScrubOptions,
        tx_opts: TransactionOptions,
    ) -> Result<PrivacyScrubReport, CommandError> {
        let before_master = self.master_expansion.clone();
        let records_history = tx_opts.records_history;
        let history_group = tx_opts.history_group;
        let rev_before = self.store.revision();
        let report = store_scrub_privacy_metadata(&mut self.store, opts, tx_opts)?;
        self.sync_ime_after_store_mutation(None);
        if self.store.revision() != rev_before {
            self.record_master_history_step(
                before_master,
                None,
                records_history,
                history_group,
                true,
                true,
            );
            self.refresh_summary_and_layout(None);
            self.normalize_selection_after_mutation();
            self.clear_stale_review_ids();
            self.lifecycle.dirty = self.store.revision() != self.lifecycle.saved_revision;
            if self.lifecycle.dirty {
                self.notify_recovery_if_dirty();
            }
        }
        Ok(report)
    }

    /// Returns all active session redaction marks in deterministic insertion order.
    #[must_use]
    pub fn redaction_marks(&self) -> &[RedactionMark] {
        &self.redaction_marks
    }

    pub(crate) fn add_redaction_mark(
        &mut self,
        target: RedactionTarget,
        style: RedactionStyle,
        label: Option<String>,
    ) -> Result<RedactionMark, CommandError> {
        let mut added = self.add_redaction_marks_batch(vec![(target, style, label)])?;
        added
            .pop()
            .ok_or_else(|| CommandError::InternalError("missing added redaction mark".to_owned()))
    }

    pub(crate) fn add_redaction_marks_batch(
        &mut self,
        items: Vec<(RedactionTarget, RedactionStyle, Option<String>)>,
    ) -> Result<Vec<RedactionMark>, CommandError> {
        let next_total = self
            .redaction_marks
            .len()
            .saturating_add(self.suspended_redaction_marks.len())
            .saturating_add(items.len());
        if next_total > MAX_REDACTION_MARKS {
            return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                format!("redaction marks exceed maximum ({MAX_REDACTION_MARKS})"),
            )));
        }
        let mut added = Vec::with_capacity(items.len());
        for (target, style, label) in items {
            let id = self.next_redaction_id;
            self.next_redaction_id = self.next_redaction_id.saturating_add(1);
            let mark = RedactionMark {
                id,
                target,
                style,
                label,
            };
            self.redaction_marks.push(mark.clone());
            added.push(mark);
        }
        Ok(added)
    }

    pub(crate) fn remove_redaction_mark(&mut self, id: u64) -> bool {
        let before_active = self.redaction_marks.len();
        self.redaction_marks.retain(|m| m.id != id);
        let before_suspended = self.suspended_redaction_marks.len();
        self.suspended_redaction_marks.retain(|s| s.mark.id != id);
        self.redaction_marks.len() < before_active
            || self.suspended_redaction_marks.len() < before_suspended
    }

    pub(crate) fn clear_redaction_marks(&mut self) -> usize {
        let count = self
            .redaction_marks
            .len()
            .saturating_add(self.suspended_redaction_marks.len());
        self.redaction_marks.clear();
        self.suspended_redaction_marks.clear();
        count
    }

    /// Paints the document with active redaction overlays, rasterizes every page at `opts.dpi`,
    /// and encodes a zero-leak raster-only flattened PDF.
    pub fn build_flattened_redacted_pdf(
        &mut self,
        opts: &RedactionPdfOptions,
    ) -> Result<Vec<u8>, CommandError> {
        opts.validate()?;
        let layout = self.ensure_print_layout_arc()?;
        let redaction_rects = resolve_redaction_rects_for_layout(
            &layout,
            self.store.package().main_part_id(),
            &self.redaction_marks,
        );
        let mut paint_opts = PaintOptions {
            markup_mode: self.markup_mode,
            redaction_rects,
            redaction_preview_mode: false,
            ..PaintOptions::default()
        };
        self.apply_sandbox_media_to_paint_options(&mut paint_opts);
        let display_lists =
            paint_document_layout(&layout, self.store.package(), &self.fonts, &paint_opts)
                .map_err(rocx_io::IoError::from)?;

        let scale = f64::from(opts.dpi) / 72.0;
        let glyphs = FontRegistryGlyphProvider(&self.fonts);
        let mut bitmaps = Vec::with_capacity(display_lists.len());
        for page in &display_lists {
            let width_px = points_to_raster_pixels(page.width_pt, scale)?;
            let height_px = points_to_raster_pixels(page.height_pt, scale)?;
            let req = TileRequest {
                scale_factor: scale,
                origin_px: (0, 0),
                width_px,
                height_px,
            };
            let tile = rasterize_page_tile(page, &req, &glyphs).map_err(EngineError::from)?;
            bitmaps.push(FlattenedPageBitmap {
                width_pt: page.width_pt,
                height_pt: page.height_pt,
                width_px: tile.width_px,
                height_px: tile.height_px,
                rgba8: tile.pixels,
            });
        }
        export_flattened_redacted_pdf(&bitmaps, opts, &CancellationToken::new())
            .map_err(CommandError::from)
    }

    /// Serializes the active document in an editable format (`Docx`, `Dotx`, `Docm`, `Dotm`,
    /// `Markdown`, `Odt`, `Fodt`, `Hwpx`), clears the dirty marker and advances the saved revision
    /// without touching `source_path`, and returns the serialized bytes.
    pub fn save_to_bytes(&mut self, fmt: FormatId) -> Result<Vec<u8>, CommandError> {
        self.save_to_bytes_inner(fmt, false)
    }

    /// Serializes the active document in an editable format while stripping any `_xmlsignatures/*`
    /// digital signature parts from the output bytes.
    pub fn save_to_bytes_stripping_signatures(
        &mut self,
        fmt: FormatId,
    ) -> Result<Vec<u8>, CommandError> {
        self.save_to_bytes_inner(fmt, true)
    }

    fn save_to_bytes_inner(
        &mut self,
        fmt: FormatId,
        strip_digital_signatures: bool,
    ) -> Result<Vec<u8>, CommandError> {
        if !is_native_editable_format(&fmt) {
            return Err(CommandError::BadRequest(format!(
                "save_to_bytes supports only `docx`, `dotx`, `docm`, `dotm`, `markdown`, `odt`, `fodt`, or `hwpx`, got `{}`; use `export_to_bytes` for other formats",
                fmt.as_str()
            )));
        }
        let collapsed_master_pkg = if self.is_master_expanded()
            && matches!(
                fmt,
                FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
            )
        {
            let projections = self.master_expansion.projections();
            Some(collapse_expanded_master_package(
                self.store.package(),
                &projections,
            )?)
        } else {
            None
        };
        let pkg_for_save = collapsed_master_pkg
            .as_ref()
            .unwrap_or_else(|| self.store.package());
        let had_signatures = !strip_digital_signatures && pkg_for_save.has_digital_signatures();
        let was_dirty = self.is_dirty_for_save();
        let stripped_categories = inspect_save_loss_categories(&fmt, pkg_for_save);
        let artifact = {
            let ctx = ExportContext {
                package: pkg_for_save,
                layout: None,
                fonts: Some(&self.fonts),
            };
            let export_opts = ExportOptions {
                security_providers: Some(self.security_providers.clone()),
                strip_digital_signatures,
                ..ExportOptions::default()
            };
            self.format_registry
                .export_bytes(&fmt, &ctx, &export_opts)?
        };
        let saved_fmt = fmt.clone();
        let _ = self.finalize_save_state(
            fmt,
            artifact.bytes.clone(),
            &stripped_categories,
            None,
            strip_digital_signatures,
        )?;
        self.record_signature_warning_on_save(&saved_fmt, had_signatures, was_dirty);
        Ok(artifact.bytes)
    }

    pub(crate) fn save_to_path_with_format(
        &mut self,
        path: &Path,
        fmt: FormatId,
        bind_source: bool,
    ) -> Result<PathBuf, CommandError> {
        Ok(self
            .save_to_path_with_format_detailed(path, fmt, bind_source)?
            .path)
    }

    pub(crate) fn save_to_path_with_format_detailed(
        &mut self,
        path: &Path,
        fmt: FormatId,
        bind_source: bool,
    ) -> Result<SavePathOutcome, CommandError> {
        self.save_to_path_with_format_detailed_inner(path, fmt, bind_source, false)
    }

    fn save_to_path_with_format_detailed_inner(
        &mut self,
        path: &Path,
        fmt: FormatId,
        bind_source: bool,
        strip_digital_signatures: bool,
    ) -> Result<SavePathOutcome, CommandError> {
        let _ = self.sandbox.resolve_write_path(path)?;

        let mut prepared_dirty_subdocs: Vec<(usize, OoxmlPackage, Vec<u8>)> = Vec::new();
        let collapsed_master_pkg = if self.is_master_expanded()
            && matches!(
                fmt,
                FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
            )
        {
            for (idx, entry) in self.master_expansion.entries.iter().enumerate() {
                if entry.dirty && !entry.locked {
                    let _ = self.sandbox.resolve_write_path(&entry.resolved_path)?;
                    let extracted = extract_blocks_to_subdocument_package(
                        self.store.package(),
                        &entry.owned_block_ids,
                        None,
                        Some(&entry.original_package),
                    )?;
                    let bytes = extracted.to_bytes()?;
                    prepared_dirty_subdocs.push((idx, extracted, bytes));
                }
            }
            let projections = self.master_expansion.projections();
            Some(collapse_expanded_master_package(
                self.store.package(),
                &projections,
            )?)
        } else {
            None
        };

        let pkg_for_save = collapsed_master_pkg
            .as_ref()
            .unwrap_or_else(|| self.store.package());
        let had_signatures = !strip_digital_signatures && pkg_for_save.has_digital_signatures();
        let was_dirty = self.is_dirty_for_save();
        let stripped_categories = inspect_save_loss_categories(&fmt, pkg_for_save);
        let artifact = {
            let ctx = ExportContext {
                package: pkg_for_save,
                layout: None,
                fonts: Some(&self.fonts),
            };
            let export_opts = ExportOptions {
                security_providers: Some(self.security_providers.clone()),
                strip_digital_signatures,
                ..ExportOptions::default()
            };
            self.format_registry
                .export_bytes(&fmt, &ctx, &export_opts)?
        };
        for (idx, extracted, sub_bytes) in prepared_dirty_subdocs {
            let target_path = self.master_expansion.entries[idx].resolved_path.clone();
            write_atomic_bytes(&self.sandbox, &target_path, &sub_bytes)?;
            let entry = &mut self.master_expansion.entries[idx];
            entry.original_package = extracted;
            entry.dirty = false;
        }
        let written_path =
            crate::commands::io_ops::write_document_bytes(&self.sandbox, path, &artifact.bytes)?;
        let saved_fmt = fmt.clone();
        let (synced_from_markdown, synced_from_odt) = self.finalize_save_state(
            fmt,
            artifact.bytes,
            &stripped_categories,
            Some((&written_path, bind_source)),
            strip_digital_signatures,
        )?;
        self.record_signature_warning_on_save(&saved_fmt, had_signatures, was_dirty);
        Ok(SavePathOutcome {
            path: written_path,
            stripped_categories,
            synced_from_markdown,
            synced_from_odt,
        })
    }

    fn record_signature_warning_on_save(
        &mut self,
        fmt: &FormatId,
        had_signatures: bool,
        was_dirty: bool,
    ) {
        if had_signatures
            && was_dirty
            && matches!(
                fmt,
                FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
            )
        {
            self.last_signature_warning = Some(
                "Document was modified and saved without re-signing; existing digital signatures are now invalid."
                    .to_owned(),
            );
        } else {
            self.last_signature_warning = None;
        }
    }

    fn finalize_save_state(
        &mut self,
        fmt: FormatId,
        artifact_bytes: Vec<u8>,
        stripped_categories: &[String],
        write_target: Option<(&Path, bool)>,
        strip_digital_signatures: bool,
    ) -> Result<(bool, bool), CommandError> {
        let saved_fmt = fmt.clone();
        let is_lossy_sync_fmt = matches!(
            fmt,
            FormatId::Markdown | FormatId::Odt | FormatId::Fodt | FormatId::Hwpx
        );
        // Capture canonical .docx bytes before any lossy re-import so auto-save never stores .md or .odt bytes.
        let version_bytes = is_lossy_sync_fmt.then(|| self.store.package().to_bytes());
        let (synced_from_markdown, synced_from_odt) =
            if is_lossy_sync_fmt && !stripped_categories.is_empty() {
                self.sync_reimported_after_lossy_save(&fmt, &artifact_bytes, write_target)?;
                (
                    fmt == FormatId::Markdown,
                    matches!(fmt, FormatId::Odt | FormatId::Fodt),
                )
            } else {
                let strip_store_sigs =
                    strip_digital_signatures && write_target.is_none_or(|(_, bind)| bind);
                self.sync_ooxml_store_on_save(&fmt, strip_store_sigs)?;
                let new_source = write_target.and_then(|(written_path, bind_source)| {
                    bind_source.then(|| (written_path.to_path_buf(), fmt))
                });
                let update_opened_fmt_only = new_source.is_none()
                    && write_target.is_none()
                    && matches!(
                        saved_fmt,
                        FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
                    );
                self.mark_explicit_save(new_source)?;
                if update_opened_fmt_only {
                    self.lifecycle.opened_format = saved_fmt.clone();
                }
                (false, false)
            };
        self.finalize_original_backup_after_save(artifact_bytes.clone(), saved_fmt);
        self.record_auto_save_after_write(version_bytes, &artifact_bytes);
        Ok((synced_from_markdown, synced_from_odt))
    }

    fn sync_ooxml_store_on_save(
        &mut self,
        fmt: &FormatId,
        strip_signatures: bool,
    ) -> Result<(), CommandError> {
        let (target_kind, strip_vba, strip_attached_tpl) = match fmt {
            FormatId::Docx => (PackageKind::Document, true, false),
            FormatId::Dotx => (PackageKind::Template, true, true),
            FormatId::Docm => (PackageKind::MacroDocument, false, false),
            FormatId::Dotm => (PackageKind::MacroTemplate, false, true),
            _ => return Ok(()),
        };
        self.store
            .sync_ooxml_flavor_and_signatures_for_save(
                target_kind,
                strip_vba,
                strip_attached_tpl,
                strip_signatures,
            )
            .map_err(|e| CommandError::Io(rocx_io::IoError::Store(e)))
    }

    fn sync_reimported_after_lossy_save(
        &mut self,
        fmt: &FormatId,
        exported_bytes: &[u8],
        write_target: Option<(&Path, bool)>,
    ) -> Result<(), CommandError> {
        let import_source_path = write_target
            .map(|(written_path, _)| written_path.to_path_buf())
            .or_else(|| self.lifecycle.source_path.clone());
        let reimported = self.format_registry.import_bytes(
            fmt,
            exported_bytes,
            &ImportOptions {
                limits: self.resource_limits,
                source_path: import_source_path,
                ..ImportOptions::default()
            },
        )?;
        let (bound_path, display_name) = match write_target {
            Some((written_path, bind_source)) => {
                let bound = if bind_source {
                    written_path.to_path_buf()
                } else {
                    self.lifecycle
                        .source_path
                        .clone()
                        .unwrap_or_else(|| written_path.to_path_buf())
                };
                let name = extract_display_name(Some(&bound));
                (Some(bound), name)
            }
            None => (
                self.lifecycle.source_path.clone(),
                self.lifecycle.display_name.clone(),
            ),
        };
        self.replace_loaded_document(
            reimported.package,
            bound_path,
            display_name,
            fmt.clone(),
            false,
            reimported.warnings,
        )
    }

    fn record_auto_save_after_write(
        &mut self,
        version_bytes: Option<Result<Vec<u8>, rocx_store::StoreError>>,
        artifact_bytes: &[u8],
    ) {
        match version_bytes {
            Some(Ok(docx_bytes)) => self.record_auto_save_best_effort(&docx_bytes),
            Some(Err(err)) => {
                if self.version_store.is_some() {
                    self.last_versioning_warning = Some(err.to_string());
                }
            }
            None => self.record_auto_save_best_effort(artifact_bytes),
        }
    }

    fn record_auto_save_best_effort(&mut self, docx_bytes: &[u8]) {
        let Some(store) = self.version_store.clone() else {
            return;
        };
        self.last_versioning_warning = None;
        let doc_key = match self.version_doc_key() {
            Ok(key) => key,
            Err(err) => {
                self.last_versioning_warning = Some(err.to_string());
                return;
            }
        };
        let source_display_name = self
            .lifecycle
            .display_name
            .as_deref()
            .filter(|name| validate_source_display_name(name).is_ok());
        let created_epoch_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        let input = SnapshotInput {
            doc_key: &doc_key,
            source_display_name,
            author: self.author.name.as_str(),
            label: None,
            created_epoch_secs,
            docx_bytes,
        };
        if let Err(err) = store.record_auto_save(&input) {
            self.last_versioning_warning = Some(err.to_string());
        }
    }

    fn remap_selection_between_views(
        &mut self,
        from_mode: MarkupViewMode,
        from_filter: &MarkupFilter,
        to_mode: MarkupViewMode,
        to_filter: &MarkupFilter,
    ) {
        let story = self.selection.story().clone();
        let Some(part) = story_part(self.store.package(), &story) else {
            return;
        };
        let anchor = remap_caret_endpoint(
            part,
            self.selection.anchor(),
            from_mode,
            from_filter,
            to_mode,
            to_filter,
        );
        let focus = remap_caret_endpoint(
            part,
            self.selection.focus(),
            from_mode,
            from_filter,
            to_mode,
            to_filter,
        );
        let extras_cells = self.selection.table_cells().to_vec();
        let extras_drawing = self.selection.selected_drawing();
        let extras_sdt = self.selection.selected_sdt();
        let pref_x = self.selection.preferred_x_pt();
        if let Ok(mut next) = DocumentSelection::new(story, anchor, focus) {
            next.set_table_cells(extras_cells);
            next.set_selected_drawing(extras_drawing);
            next.set_selected_sdt(extras_sdt);
            next.set_preferred_x_pt(pref_x);
            self.selection = next;
        }
    }

    fn remap_redaction_marks_between_views(&mut self, view: ViewTransition<'_>) {
        if self.redaction_marks.is_empty() && self.suspended_redaction_marks.is_empty() {
            return;
        }
        let current_rev = self.store.revision();
        let active = std::mem::take(&mut self.redaction_marks);
        let suspended = std::mem::take(&mut self.suspended_redaction_marks);
        let mut next_active = Vec::with_capacity(active.len() + suspended.len());
        let mut next_suspended = Vec::with_capacity(suspended.len());
        {
            let pkg = self.store.package();
            let body_index = self.store.body().index();
            for mut entry in suspended {
                if try_restore_suspended_mark(
                    pkg,
                    body_index,
                    current_rev,
                    view.to_mode,
                    view.to_filter,
                    &mut entry,
                ) {
                    next_active.push(entry.mark);
                } else {
                    next_suspended.push(entry);
                }
            }
            for mut mark in active {
                let original_mark = mark.clone();
                if remap_paragraph_range_between_views(pkg, body_index, &mut mark.target, &view) {
                    next_active.push(mark);
                } else {
                    next_suspended.push(SuspendedRedactionMark {
                        source_mode: view.from_mode,
                        source_filter: view.from_filter.clone(),
                        source_revision: current_rev,
                        mark: original_mark,
                    });
                }
            }
        }
        next_active.sort_by_key(|m| m.id);
        self.redaction_marks = next_active;
        self.suspended_redaction_marks = next_suspended;
    }

    fn story_part_and_index(&self, story: &StoryScope) -> Option<(&OoxmlPart, Option<&PartIndex>)> {
        let part = story_part(self.store.package(), story)?;
        let index = matches!(story, StoryScope::Body).then(|| self.store.body().index());
        Some((part, index))
    }

    fn map_single_offset<F>(
        &self,
        story: &StoryScope,
        para_id: NodeId,
        off: usize,
        map_non_identity: F,
    ) -> usize
    where
        F: FnOnce(&ParagraphOffsetMap, usize) -> usize,
    {
        let Some((part, index)) = self.story_part_and_index(story) else {
            return off;
        };
        let Some(para) = find_element_opt_index(part, index, para_id) else {
            return off;
        };
        if is_identity_projection_mode(self.markup_mode) {
            let ctx = block_del_context_opt_index(
                part,
                index,
                para.id,
                self.markup_mode,
                &self.markup_filter,
            );
            if !ctx.visible {
                return 0;
            }
            return off.min(paragraph_final_utf16_len(para));
        }
        let map = ParagraphOffsetMap::build_opt_indexed(
            part,
            index,
            para,
            self.markup_mode,
            &self.markup_filter,
        );
        map_non_identity(&map, off)
    }

    pub(crate) fn projected_to_final_caret(
        &self,
        story: &StoryScope,
        para_id: NodeId,
        proj_off: usize,
    ) -> usize {
        self.map_single_offset(story, para_id, proj_off, |map, off| {
            map.proj_to_final_insert(off)
        })
    }

    pub(crate) fn projected_to_final_before(
        &self,
        story: &StoryScope,
        para_id: NodeId,
        proj_off: usize,
    ) -> usize {
        self.map_single_offset(story, para_id, proj_off, |map, off| {
            map.proj_to_final_before(off)
        })
    }

    pub(crate) fn projected_to_final_after(
        &self,
        story: &StoryScope,
        para_id: NodeId,
        proj_off: usize,
    ) -> usize {
        self.map_single_offset(story, para_id, proj_off, |map, off| {
            map.proj_to_final_after(off)
        })
    }

    pub(crate) fn projected_to_final_ranges(
        &self,
        story: &StoryScope,
        para_id: NodeId,
        proj_start: usize,
        proj_end: usize,
    ) -> Vec<(usize, usize)> {
        let Some((part, index)) = self.story_part_and_index(story) else {
            return Vec::new();
        };
        let Some(para) = find_element_opt_index(part, index, para_id) else {
            return Vec::new();
        };
        if is_identity_projection_mode(self.markup_mode) {
            let ctx = block_del_context_opt_index(
                part,
                index,
                para.id,
                self.markup_mode,
                &self.markup_filter,
            );
            if !ctx.visible {
                return Vec::new();
            }
            let total = paragraph_final_utf16_len(para);
            let s = proj_start.min(total);
            let e = proj_end.min(total);
            return if s < e { vec![(s, e)] } else { Vec::new() };
        }
        ParagraphOffsetMap::build_opt_indexed(
            part,
            index,
            para,
            self.markup_mode,
            &self.markup_filter,
        )
        .proj_to_final_ranges(proj_start, proj_end)
    }

    pub(crate) fn final_to_projected_offset(
        &self,
        story: &StoryScope,
        para_id: NodeId,
        final_off: usize,
    ) -> u32 {
        let proj =
            self.map_single_offset(story, para_id, final_off, |map, off| map.final_to_proj(off));
        u32::try_from(proj).unwrap_or(u32::MAX)
    }

    pub(crate) fn final_selection_mark(&self) -> SelectionMark {
        let ordered = self.ordered_selection();
        let story = self.selection.story();
        let start = self.projected_to_final_caret(
            story,
            ordered.start.paragraph_id,
            usize::try_from(ordered.start.utf16_offset).unwrap_or(0),
        );
        let end = if ordered.start.paragraph_id == ordered.end.paragraph_id {
            self.projected_to_final_caret(
                story,
                ordered.end.paragraph_id,
                usize::try_from(ordered.end.utf16_offset).unwrap_or(0),
            )
        } else {
            start
        };
        SelectionMark {
            paragraph_id: ordered.start.paragraph_id,
            start,
            end,
        }
    }

    /// Returns the active desktop [`ChromeMode`].
    #[must_use]
    pub const fn chrome_mode(&self) -> ChromeMode {
        self.chrome_mode
    }

    /// Switches the active desktop [`ChromeMode`].
    pub fn set_chrome_mode(&mut self, mode: ChromeMode) {
        self.chrome_mode = mode;
    }

    /// Returns the active [`DocumentViewMode`].
    #[must_use]
    pub const fn view_mode(&self) -> DocumentViewMode {
        self.view_mode
    }

    /// Switches the active [`DocumentViewMode`] and invalidates layout when changed.
    pub fn set_view_mode(&mut self, mode: DocumentViewMode) {
        if self.view_mode == mode {
            return;
        }
        self.view_mode = mode;
        self.invalidate_layout();
        self.pending_layout_change = None;
    }

    /// Returns the quantized canvas viewport width in points (`240..=4096`), if set.
    #[must_use]
    pub const fn viewport_width_pt(&self) -> Option<u32> {
        self.viewport_width_pt
    }

    /// Updates the quantized viewport width in points (`240..=4096`) and invalidates `WebLayout`.
    pub fn set_viewport_width_pt(&mut self, width_pt: Option<f64>) {
        let quantized = quantize_viewport_width_pt(width_pt);
        if self.viewport_width_pt == quantized {
            return;
        }
        self.viewport_width_pt = quantized;
        if self.view_mode == DocumentViewMode::WebLayout {
            self.invalidate_layout();
            self.pending_layout_change = None;
        }
    }

    /// Returns the active [`PageSpreadMode`].
    #[must_use]
    pub const fn page_spread_mode(&self) -> PageSpreadMode {
        self.page_spread_mode
    }

    /// Switches the active [`PageSpreadMode`].
    pub fn set_page_spread_mode(&mut self, mode: PageSpreadMode) {
        self.page_spread_mode = mode;
    }

    /// Returns `true` when page header/footer whitespace hiding is enabled.
    #[must_use]
    pub const fn hide_whitespace(&self) -> bool {
        self.hide_whitespace
    }

    /// Updates page header/footer whitespace hiding.
    pub fn set_hide_whitespace(&mut self, hide: bool) {
        self.hide_whitespace = hide;
    }

    /// Returns `true` when full-screen mode is active.
    #[must_use]
    pub const fn full_screen(&self) -> bool {
        self.full_screen
    }

    /// Updates full-screen mode state.
    pub fn set_full_screen(&mut self, full_screen: bool) {
        self.full_screen = full_screen;
    }

    /// Returns `true` when any split-pane view is active.
    #[must_use]
    pub const fn split_view(&self) -> bool {
        self.split_view_mode.is_active()
    }

    /// Returns the active [`SplitViewMode`].
    #[must_use]
    pub const fn split_view_mode(&self) -> SplitViewMode {
        self.split_view_mode
    }

    /// Updates split-pane view state (`true` activates [`SplitViewMode::TopBottom`]).
    pub fn set_split_view(&mut self, split: bool) {
        self.split_view_mode = if split {
            SplitViewMode::TopBottom
        } else {
            SplitViewMode::None
        };
    }

    /// Switches the active [`SplitViewMode`].
    pub fn set_split_view_mode(&mut self, mode: SplitViewMode) {
        self.split_view_mode = mode;
    }

    /// Returns the split-pane ratio (`0.20..=0.80`).
    #[must_use]
    pub const fn split_view_ratio(&self) -> f64 {
        self.split_view_ratio
    }

    /// Validates and clamps the split-pane ratio (`0.20..=0.80`).
    pub fn set_split_view_ratio(&mut self, ratio: f64) -> Result<f64, CommandError> {
        let clamped = validate_split_ratio(ratio)?;
        self.split_view_ratio = clamped;
        Ok(clamped)
    }

    /// Returns the active [`PrintPreviewGrid`].
    #[must_use]
    pub const fn print_preview_grid(&self) -> PrintPreviewGrid {
        self.print_preview_grid
    }

    /// Switches the active [`PrintPreviewGrid`].
    pub fn set_print_preview_grid(&mut self, grid: PrintPreviewGrid) {
        self.print_preview_grid = grid;
    }

    /// Returns the active [`UiThemePreference`].
    #[must_use]
    pub const fn ui_theme_preference(&self) -> UiThemePreference {
        self.ui_theme_preference
    }

    /// Switches the active [`UiThemePreference`].
    pub fn set_ui_theme_preference(&mut self, pref: UiThemePreference) {
        self.ui_theme_preference = pref;
    }

    /// Returns `true` when dark-canvas rendering is enabled.
    #[must_use]
    pub const fn dark_canvas(&self) -> bool {
        self.dark_canvas
    }

    /// Updates dark-canvas rendering preference.
    pub fn set_dark_canvas(&mut self, enabled: bool) {
        self.dark_canvas = enabled;
    }

    /// Returns `true` when page gridlines overlay is visible.
    #[must_use]
    pub const fn show_gridlines(&self) -> bool {
        self.show_gridlines
    }

    /// Updates page gridlines overlay visibility.
    pub fn set_show_gridlines(&mut self, show: bool) {
        self.show_gridlines = show;
    }

    /// Returns `true` when object drag/resize snaps to the page grid.
    #[must_use]
    pub const fn snap_to_grid(&self) -> bool {
        self.snap_to_grid
    }

    /// Updates snap-to-grid mode.
    pub fn set_snap_to_grid(&mut self, snap: bool) {
        self.snap_to_grid = snap;
    }

    /// Returns `true` when baseline grid overlay is visible.
    #[must_use]
    pub const fn show_baseline_grid(&self) -> bool {
        self.show_baseline_grid
    }

    /// Updates baseline grid overlay visibility.
    pub fn set_show_baseline_grid(&mut self, show: bool) {
        self.show_baseline_grid = show;
    }

    /// Returns `true` when page/table boundaries overlay is visible.
    #[must_use]
    pub const fn show_boundaries(&self) -> bool {
        self.show_boundaries
    }

    /// Updates page/table boundaries overlay visibility.
    pub fn set_show_boundaries(&mut self, show: bool) {
        self.show_boundaries = show;
    }

    /// Returns the active [`GridConfig`].
    #[must_use]
    pub const fn grid_config(&self) -> GridConfig {
        self.grid_config
    }

    /// Validates and updates the active [`GridConfig`].
    pub fn set_grid_config(&mut self, config: GridConfig) -> Result<GridConfig, CommandError> {
        let validated = GridConfig::new(config.grid_spacing_pt, config.baseline_step_pt)
            .map_err(|e| CommandError::BadRequest(e.to_string()))?;
        self.grid_config = validated;
        Ok(validated)
    }

    /// Returns the independent UI chrome scale multiplier (`0.75..=2.00`).
    #[must_use]
    pub const fn ui_scale(&self) -> UiScale {
        self.ui_scale
    }

    /// Validates and updates the independent UI chrome scale multiplier.
    pub fn set_ui_scale(&mut self, scale: UiScale) -> Result<UiScale, CommandError> {
        let validated =
            UiScale::new(scale.factor()).map_err(|e| CommandError::BadRequest(e.to_string()))?;
        self.ui_scale = validated;
        Ok(validated)
    }

    /// Returns `true` when Style Spotlight margin overlay is active.
    #[must_use]
    pub const fn show_style_spotlight(&self) -> bool {
        self.show_style_spotlight
    }

    /// Updates Style Spotlight margin overlay visibility.
    pub fn set_show_style_spotlight(&mut self, show: bool) {
        self.show_style_spotlight = show;
    }

    /// Returns `true` when Language Tags overlay is active.
    #[must_use]
    pub const fn show_language_tags(&self) -> bool {
        self.show_language_tags
    }

    /// Updates Language Tags overlay visibility.
    pub fn set_show_language_tags(&mut self, show: bool) {
        self.show_language_tags = show;
    }

    /// Returns all document-specific style keyboard shortcuts read from `word/customizations.xml`.
    #[must_use]
    pub fn style_shortcuts(&self) -> Vec<(String, crate::keymap::ShortcutKeyChord)> {
        rocx_store::read_style_shortcuts(self.store.package())
            .into_iter()
            .filter_map(|b| {
                crate::keymap::word_kcm_to_chord(b.kcm_primary).map(|chord| (b.style_id, chord))
            })
            .collect()
    }

    /// Looks up a document-specific style shortcut matching `chord` on `platform`.
    #[must_use]
    pub fn lookup_style_shortcut(
        &self,
        chord: &crate::keymap::ShortcutKeyChord,
        platform: crate::keymap::KeyPlatform,
    ) -> Option<String> {
        let target = chord.normalized(platform);
        self.style_shortcuts()
            .into_iter()
            .find(|(_, c)| c.normalized(platform) == target)
            .map(|(style_id, _)| style_id)
    }

    /// Returns `true` when Content Control / Form Design Mode is active.
    #[must_use]
    pub const fn form_design_mode(&self) -> bool {
        self.form_design_mode
    }

    /// Updates Content Control / Form Design Mode state.
    pub fn set_form_design_mode(&mut self, enabled: bool) {
        self.form_design_mode = enabled;
    }

    /// Returns `true` when the Modern Ribbon command strip is collapsed.
    #[must_use]
    pub const fn ribbon_collapsed(&self) -> bool {
        self.ribbon_collapsed
    }

    /// Updates Modern Ribbon collapsed strip state.
    pub fn set_ribbon_collapsed(&mut self, collapsed: bool) {
        self.ribbon_collapsed = collapsed;
    }

    /// Returns the viewport zoom multiplier.
    #[must_use]
    pub const fn zoom(&self) -> f64 {
        self.zoom
    }

    /// Validates and updates the viewport zoom multiplier (`0.20..=6.0`).
    pub fn set_zoom(&mut self, zoom: f64) -> Result<(), CommandError> {
        self.zoom = validate_zoom(zoom)?;
        Ok(())
    }

    /// Returns configured resource limits.
    #[must_use]
    pub const fn resource_limits(&self) -> &ResourceLimits {
        &self.resource_limits
    }

    /// Returns a read-only UI snapshot reflecting revision, dirty/save-as, layout, word/char, and undo/redo state.
    #[must_use]
    pub fn snapshot(&self) -> SessionSnapshot {
        let rev = self.store.revision();
        let summary = if self.text_summary_rev == rev {
            self.text_summary
        } else {
            compute_package_text_summary(self.store.package())
        };
        let active_layout = self.cached_layout();
        let page_count = active_layout.map_or(0, |l| l.total_pages());
        let current_page_index =
            active_layout.and_then(|l| caret_at(l, &self.selection.focus()).map(|c| c.page_index));

        SessionSnapshot {
            document_id: self.document_id.as_str().to_owned(),
            revision: rev,
            dirty: self.lifecycle.dirty || rev != self.lifecycle.saved_revision,
            requires_save_as: self.lifecycle.requires_save_as(),
            source_path: self.lifecycle.source_path.clone(),
            opened_format_id: self.lifecycle.opened_format.as_str().to_owned(),
            lossy_source: self.lifecycle.lossy_source,
            zoom: self.zoom,
            chrome_mode: self.chrome_mode,
            view_mode: self.view_mode,
            page_spread_mode: self.page_spread_mode,
            hide_whitespace: self.hide_whitespace,
            full_screen: self.full_screen,
            split_view: self.split_view_mode.is_active(),
            split_view_mode: self.split_view_mode,
            split_view_ratio: self.split_view_ratio,
            print_preview_grid: self.print_preview_grid,
            ui_theme_preference: self.ui_theme_preference,
            dark_canvas: self.dark_canvas,
            show_gridlines: self.show_gridlines,
            snap_to_grid: self.snap_to_grid,
            show_baseline_grid: self.show_baseline_grid,
            show_boundaries: self.show_boundaries,
            grid_config: self.grid_config,
            ui_scale: self.ui_scale,
            show_style_spotlight: self.show_style_spotlight,
            show_language_tags: self.show_language_tags,
            form_design_mode: self.form_design_mode,
            ribbon_collapsed: self.ribbon_collapsed,
            locale: self.locale,
            direction: self.direction(),
            selection: self.selection.clone(),
            is_composing: self
                .ime
                .active()
                .is_some_and(|a| self.store.is_composing(&a.story)),
            format_painter_active: self.format_painter.active,
            page_count,
            current_page_index,
            word_count: summary.word_count,
            char_count: summary.char_count,
            char_count_no_spaces: summary.char_count_no_spaces,
            can_undo: self.store.can_undo(),
            can_redo: self.store.can_redo(),
            track_revisions: self.is_tracked_authoring(),
            markup_mode: self.markup_mode,
            active_change_id: self.active_change_id,
            active_comment_id: self.active_comment_id.clone(),
            editor_mode: self.editor_mode(),
            reviewing_pane_open: self.reviewing_pane_open,
            comments_pane_open: self.comments_pane_open,
            version_history_pane_open: self.version_history_pane_open,
        }
    }

    fn record_committed_change(&mut self, change: &ModelChange) {
        if change.from_revision == change.to_revision && change.touched_parts.is_empty() {
            return;
        }
        self.sync_sandbox_media_for_touched_parts(&change.touched_parts);
        self.invalidate_cascade_if_stale();
        if self.mail_merge.dataset.is_some() {
            self.refresh_mail_merge_preview_cache();
        }
        self.refresh_summary_and_layout(Some(change.clone()));
        let rev = self.store.revision();
        self.lifecycle.dirty = rev != self.lifecycle.saved_revision;
        if self.lifecycle.dirty {
            self.notify_recovery_if_dirty();
        }
    }

    fn sync_missing_sandbox_media(&mut self) {
        if !self.strict_sandbox_media
            && self.predecoded_media.is_none()
            && self.preprobed_media.is_none()
        {
            return;
        }
        let media_ids: Vec<PartId> = self
            .store
            .package()
            .raw_parts()
            .keys()
            .filter(|pid| is_potential_media_part(pid, self.store.package()))
            .cloned()
            .collect();
        let active_keys: BTreeSet<String> = media_ids
            .iter()
            .map(|pid| part_name_key(pid.as_str()))
            .collect();
        if let Some(cache) = self.predecoded_media.as_mut() {
            let map = Arc::make_mut(cache);
            let stale: Vec<PartId> = map
                .keys()
                .filter(|k| !active_keys.contains(&part_name_key(k.as_str())))
                .cloned()
                .collect();
            for k in stale {
                map.remove(&k);
            }
        }
        if let Some(cache) = self.preprobed_media.as_mut() {
            let map = Arc::make_mut(cache);
            let stale: Vec<PartId> = map
                .keys()
                .filter(|k| !active_keys.contains(&part_name_key(k.as_str())))
                .cloned()
                .collect();
            for k in stale {
                map.remove(&k);
            }
        }
        for part_id in media_ids {
            let key = part_name_key(part_id.as_str());
            let already_decoded = self
                .predecoded_media
                .as_ref()
                .is_some_and(|m| m.keys().any(|k| part_name_key(k.as_str()) == key));
            if !already_decoded {
                self.sync_single_sandbox_media_part(&part_id);
            }
        }
    }

    fn sync_sandbox_media_for_touched_parts(&mut self, touched_parts: &[PartId]) {
        if touched_parts.is_empty()
            || (!self.strict_sandbox_media
                && self.predecoded_media.is_none()
                && self.preprobed_media.is_none())
        {
            return;
        }
        for part_id in touched_parts {
            if is_potential_media_part(part_id, self.store.package()) {
                self.sync_single_sandbox_media_part(part_id);
            }
        }
    }

    fn sync_single_sandbox_media_part(&mut self, part_id: &PartId) {
        let key = part_name_key(part_id.as_str());
        let Some(bytes) = self.store.package().raw_part(part_id) else {
            if let Some(cache) = self.predecoded_media.as_mut() {
                remove_media_key_variants(Arc::make_mut(cache), &key);
            }
            if let Some(cache) = self.preprobed_media.as_mut() {
                remove_media_key_variants(Arc::make_mut(cache), &key);
            }
            return;
        };
        let is_svg = is_svg_media_payload(part_id, self.store.package(), bytes);
        let (decoded_entry, probed_entry) = predecode_and_probe_media(bytes, is_svg);
        if let Some(entry) = decoded_entry {
            let cache = self
                .predecoded_media
                .get_or_insert_with(|| Arc::new(PredecodedMediaCache::new()));
            let map = Arc::make_mut(cache);
            remove_media_key_variants(map, &key);
            map.insert(part_id.clone(), entry);
        }
        if let Some(info) = probed_entry {
            let cache = self
                .preprobed_media
                .get_or_insert_with(|| Arc::new(MediaProbeMap::new()));
            let map = Arc::make_mut(cache);
            remove_media_key_variants(map, &key);
            map.insert(part_id.clone(), info);
        }
    }

    /// Looks up `id` in `story`, using `PartIndex` path navigation when `story` is open.
    #[must_use]
    pub fn find_story_element(&self, story: &StoryScope, id: NodeId) -> Option<&OoxmlElement> {
        let part = story_part(self.store.package(), story)?;
        if let Some(open) = self.store.open_story(story)
            && let Some(found) = find_element_indexed(part, open.index(), id)
        {
            return Some(found.as_ref());
        }
        find_element_in_part(part, id)
    }

    /// Looks up `id` in `part_id`, using `PartIndex` when `part_id` corresponds to an open story.
    #[must_use]
    pub fn find_part_element(&self, part_id: &PartId, id: NodeId) -> Option<&OoxmlElement> {
        let pkg = self.store.package();
        let part = pkg.part(part_id)?;
        if part_id == pkg.main_part_id() {
            return find_element_indexed(part, self.store.body().index(), id)
                .map(Arc::as_ref)
                .or_else(|| find_element_in_part(part, id));
        }
        let active_story = self.selection.story();
        if let Some((active_pid, _)) = crate::commands::story_part_and_id(pkg, active_story)
            && &active_pid == part_id
            && let Some(open) = self.store.open_story(active_story)
            && let Some(found) = find_element_indexed(part, open.index(), id)
        {
            return Some(found.as_ref());
        }
        find_element_in_part(part, id)
    }

    /// Returns `true` if `story` exists and contains at least one paragraph (`w:p`).
    #[must_use]
    pub fn story_has_any_paragraph(&self, story: &StoryScope) -> bool {
        if let Some(open) = self.store.open_story(story) {
            return !open.index().paragraphs().is_empty();
        }
        fn has_para(elem: &OoxmlElement) -> bool {
            elem.kind == NodeKind::Paragraph
                || elem
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|ce| has_para(ce))
        }
        story_part(self.store.package(), story).is_some_and(|part| has_para(&part.root))
    }

    pub(crate) fn cached_revision_inventory(&self) -> Result<Arc<RevisionInventory>, CommandError> {
        let rev = self.store.revision();
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            if let Some(inv) = &qc.revision_inventory {
                return Ok(Arc::clone(inv));
            }
        }
        let inv = Arc::new(RevisionInventory::scan(self.store.package())?);
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            qc.revision_inventory = Some(Arc::clone(&inv));
        }
        Ok(inv)
    }

    pub(crate) fn cached_has_comments(&self) -> bool {
        let rev = self.store.revision();
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            if let Some(has) = qc.has_comments {
                return has;
            }
        }
        let has = !list_comments(self.store.package()).is_empty();
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            qc.has_comments = Some(has);
        }
        has
    }

    pub(crate) fn cached_has_any_picture_drawing(&self) -> bool {
        let rev = self.store.revision();
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            if let Some(has) = qc.has_any_picture_drawing {
                return has;
            }
        }
        let has = crate::commands::structure::package_has_any_picture_drawing(self.store.package());
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            qc.has_any_picture_drawing = Some(has);
        }
        has
    }

    pub(crate) fn cached_style_heading_fallbacks(&self) -> Arc<BTreeMap<String, u8>> {
        let rev = self.store.revision();
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            if let Some(map) = &qc.style_heading_fallbacks {
                return Arc::clone(map);
            }
        }
        let map = Arc::new(crate::commands::outline::build_style_heading_fallbacks(
            self.store.package(),
        ));
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            qc.style_heading_fallbacks = Some(Arc::clone(&map));
        }
        map
    }

    fn refresh_summary_and_layout(&mut self, change: Option<ModelChange>) {
        let rev = self.store.revision();
        self.text_summary = compute_package_text_summary(self.store.package());
        self.text_summary_rev = rev;
        self.layout = None;
        self.layout_dirty = true;
        if let Some(mc) = change {
            self.pending_layout_change =
                Some(merge_model_changes(self.pending_layout_change.take(), mc));
        } else {
            self.pending_layout_change = None;
            self.cached_cascade = OnceLock::new();
        }
    }

    fn finalize_original_backup_after_save(&mut self, saved_bytes: Vec<u8>, saved_fmt: FormatId) {
        if let Some(backup_path) = self.sibling_original_backup.take() {
            let _ = std::fs::remove_file(backup_path);
        }
        self.original_preserved_for_edit = false;
        if self.lifecycle.source_path.is_some() {
            self.original_source_bytes = Some((saved_bytes, saved_fmt));
        } else {
            self.original_source_bytes = None;
        }
    }

    fn ensure_original_backup_on_edit(&mut self) {
        if self.original_preserved_for_edit {
            return;
        }
        let Some(source_path) = self.lifecycle.source_path.clone() else {
            return;
        };
        if self.original_source_bytes.is_none()
            && let Ok((_resolved, bytes)) = read_sandboxed_regular_file(
                &self.sandbox,
                &source_path,
                self.resource_limits.max_package_bytes,
            )
        {
            self.original_source_bytes = Some((bytes, self.lifecycle.opened_format.clone()));
        }
        let Some((ref orig_bytes, ref orig_fmt)) = self.original_source_bytes else {
            return;
        };

        if let Some(handle) = &self.recovery {
            if handle
                .preserve_original(
                    &self.document_id,
                    orig_bytes,
                    orig_fmt.as_str(),
                    self.lifecycle.display_name.as_deref(),
                )
                .is_ok()
            {
                self.original_preserved_for_edit = true;
            }
            return;
        }

        if let Some(backup_path) = build_sibling_backup_path(&source_path)
            && self.sandbox.resolve_write_path(&backup_path).is_ok()
            && let Ok(written) = write_atomic_bytes(&self.sandbox, &backup_path, orig_bytes)
        {
            self.sibling_original_backup = Some(written);
            self.original_preserved_for_edit = true;
        }
    }

    fn notify_recovery_if_dirty(&mut self) {
        if !self.suppress_recovery_notify {
            self.ensure_original_backup_on_edit();
        }
        if !self.suppress_recovery_notify
            && self.lifecycle.allow_autorecover
            && let Some(handle) = &self.recovery
        {
            let _ = handle.notify_dirty(
                &self.document_id,
                self.store.revision(),
                self.store.package(),
            );
        }
    }

    fn sync_ime_after_store_mutation(&mut self, mutated_story: Option<&StoryScope>) {
        let Some(active) = self.ime.active() else {
            return;
        };
        if !self.store.is_composing(&active.story) {
            let _ = self.ime.take_entry();
        } else if mutated_story == Some(&active.story) {
            let story = active.story.clone();
            let _ = self.ime.take_entry();
            let _ = self.store.end_composition(story);
        }
    }

    fn normalize_selection_in_story(&mut self, story: &StoryScope) -> Result<(), CommandError> {
        let story_store = self.store.story_store(story.clone())?;
        let part_id = story_store.target_part_id();
        let part = story_store
            .package()
            .part(part_id)
            .ok_or_else(|| CommandError::BadRequest(format!("missing story part `{part_id}`")))?;
        self.selection.normalize_in_part_for_mode(
            part,
            story_store.index(),
            self.markup_mode,
            &self.markup_filter,
        );
        Ok(())
    }

    fn build_selection_delete_ops(
        &mut self,
        story: &StoryScope,
        ordered: &OrderedSelection,
    ) -> Result<Vec<TreeDocOp>, CommandError> {
        build_selection_delete_ops_in_store(
            &mut self.store,
            story,
            ordered,
            self.markup_mode,
            &self.markup_filter,
        )
    }

    pub(crate) fn delete_non_collapsed_for_current_mode(
        &mut self,
        story: &StoryScope,
        ordered: &OrderedSelection,
    ) -> Result<(NodeId, u32), CommandError> {
        if matches!(story, StoryScope::Body) && self.selection_touches_locked_subdoc() {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }
        if matches!(story, StoryScope::Body) && self.selection_crosses_subdoc_boundary() {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "cannot delete selection across a subdocument boundary".to_owned(),
            )));
        }
        let mode = self.markup_mode;
        let filter = self.markup_filter.clone();
        let tracked = self.tracked_authoring_config_opt();
        let selection_before = Some(self.final_selection_mark());
        let (target_para, final_off) =
            self.with_atomic_package_undo(story.clone(), selection_before, |store| {
                let view = TrackedDeleteView {
                    mode,
                    filter: &filter,
                    tracked: tracked.as_ref(),
                };
                let (pid, foff) = delete_non_collapsed_in_store(store, story, ordered, view)?;
                let mark = SelectionMark {
                    paragraph_id: pid,
                    start: foff,
                    end: foff,
                };
                Ok(((pid, foff), Some(mark)))
            })?;
        let proj_off = self.final_to_projected_offset(story, target_para, final_off);
        Ok((target_para, proj_off))
    }

    fn apply_change_selection(&mut self, change: &ModelChange) {
        let target_story = change.story.clone().unwrap_or(StoryScope::Body);
        if let Some(mark) = change.selection
            && let Some(sel) = self.resolve_selection_mark_in_story(target_story, mark)
        {
            self.selection = sel;
            return;
        }

        let current_story = self.selection.story().clone();
        if self.normalize_selection_in_story(&current_story).is_ok() {
            return;
        }
        let _ = self.set_story_and_collapse(StoryScope::Body);
    }

    fn resolve_selection_mark_in_story(
        &mut self,
        target_story: StoryScope,
        mark: SelectionMark,
    ) -> Option<DocumentSelection> {
        let mode = self.markup_mode;
        let filter = &self.markup_filter;
        let story_store = self.store.story_store(target_story.clone()).ok()?;
        let part_id = story_store.target_part_id().clone();
        let part = story_store.package().part(&part_id)?;
        let index = story_store.index();
        index.paragraph_ordinal(mark.paragraph_id)?;
        let (text, s_raw, e_raw) = find_element_with_index(part, index, mark.paragraph_id)
            .map_or_else(
                || {
                    (
                        String::new(),
                        u32::try_from(mark.start).unwrap_or(u32::MAX),
                        u32::try_from(mark.end).unwrap_or(u32::MAX),
                    )
                },
                |para| {
                    let ctx = block_del_context_indexed(part, index, para.id, mode, filter);
                    let proj = project_paragraph_text_in_context(para, mode, filter, ctx);
                    if is_identity_projection_mode(mode) {
                        let (s, e) = if ctx.visible {
                            (
                                u32::try_from(mark.start).unwrap_or(u32::MAX),
                                u32::try_from(mark.end).unwrap_or(u32::MAX),
                            )
                        } else {
                            (0, 0)
                        };
                        return (proj, s, e);
                    }
                    let map = ParagraphOffsetMap::build_with_del_context(para, mode, filter, ctx);
                    let s = u32::try_from(map.final_to_proj(mark.start)).unwrap_or(u32::MAX);
                    let e = u32::try_from(map.final_to_proj(mark.end)).unwrap_or(u32::MAX);
                    (proj, s, e)
                },
            );
        let s = DocumentSelection::snap_to_grapheme(&text, s_raw, false);
        let e = DocumentSelection::snap_to_grapheme(&text, e_raw, false);
        DocumentSelection::new(
            target_story,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: mark.paragraph_id,
                utf16_offset: s,
            },
            CaretPosition {
                part_id,
                paragraph_id: mark.paragraph_id,
                utf16_offset: e,
            },
        )
        .ok()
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
    master_expansion_undo: VecDeque<MasterExpansionState>,
    master_expansion_redo: VecDeque<MasterExpansionState>,
    last_master_history_group: Option<(StoryScope, HistoryGroup)>,
    mail_merge: SessionMailMergeState,
}

fn inspect_save_loss_categories(fmt: &FormatId, pkg: &OoxmlPackage) -> Vec<String> {
    match fmt {
        FormatId::Markdown => inspect_markdown_save_loss(pkg)
            .categories
            .into_iter()
            .map(|cat| cat.as_str().to_owned())
            .collect(),
        FormatId::Odt | FormatId::Fodt => inspect_odt_save_loss(pkg)
            .categories
            .into_iter()
            .map(|cat| cat.as_str().to_owned())
            .collect(),
        FormatId::Hwpx => inspect_hwpx_save_loss(pkg)
            .categories
            .into_iter()
            .map(|cat| cat.as_str().to_owned())
            .collect(),
        FormatId::Docx | FormatId::Dotx if rocx_store::has_vba_macros(pkg) => {
            vec!["embeddedObjectsAndMacros".to_owned()]
        }
        _ => Vec::new(),
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn points_to_raster_pixels(pt: f64, scale: f64) -> Result<u32, CommandError> {
    if !pt.is_finite() || pt <= 0.0 || !scale.is_finite() || scale <= 0.0 {
        return Err(CommandError::Engine(EngineError::InvalidDimension(
            "invalid page dimensions or scale for rasterization".to_owned(),
        )));
    }
    let scaled = (pt * scale).ceil().max(1.0);
    if !scaled.is_finite() || scaled > f64::from(u32::MAX) {
        return Err(CommandError::Engine(EngineError::InvalidDimension(
            "rasterized page dimensions overflow u32".to_owned(),
        )));
    }
    Ok(scaled as u32)
}

/// Resolves queued [`RedactionMark`] entries against `layout` into `(page_index, rect_pt, style)`
/// tuples covering paragraph ranges, block/table nodes, inline drawing spacers, floating anchors,
/// and explicit page rectangles.
#[must_use]
pub fn resolve_redaction_rects_for_layout(
    layout: &DocumentLayout,
    main_part_id: &PartId,
    marks: &[RedactionMark],
) -> Vec<(usize, Rect, RedactionStyle)> {
    let mut out = Vec::new();
    for mark in marks {
        match &mark.target {
            RedactionTarget::ParagraphRange {
                part_id,
                paragraph_id,
                utf16_start,
                utf16_end,
            } => {
                let start = CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: *paragraph_id,
                    utf16_offset: *utf16_start,
                };
                let end = CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: *paragraph_id,
                    utf16_offset: *utf16_end,
                };
                for sr in selection_rects(layout, &start, &end) {
                    if sr.rect.width() > 0.0 && sr.rect.height() > 0.0 {
                        out.push((sr.page_index, sr.rect, mark.style));
                    }
                }
            }
            RedactionTarget::BlockNode { part_id, node_id } => {
                let mut rects = Vec::new();
                collect_block_node_rects(layout, main_part_id, part_id, *node_id, &mut rects);
                for (page_index, rect) in rects {
                    if rect.width() > 0.0 && rect.height() > 0.0 {
                        out.push((page_index, rect, mark.style));
                    }
                }
            }
            RedactionTarget::PageRect {
                page_index,
                x_pt,
                y_pt,
                width_pt,
                height_pt,
            } => {
                if *page_index < layout.pages.len()
                    && x_pt.is_finite()
                    && y_pt.is_finite()
                    && width_pt.is_finite()
                    && height_pt.is_finite()
                    && *width_pt > 0.0
                    && *height_pt > 0.0
                {
                    let rect = Rect::new(*x_pt, *y_pt, *x_pt + *width_pt, *y_pt + *height_pt);
                    out.push((*page_index, rect, mark.style));
                }
            }
        }
    }
    out
}

fn collect_block_node_rects(
    layout: &DocumentLayout,
    main_part_id: &PartId,
    part_id: &PartId,
    node_id: NodeId,
    out: &mut Vec<(usize, Rect)>,
) {
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_block_rects_in_slice(&col.blocks, part_id, node_id, page.page_index, out);
        }
        collect_block_rects_in_slice(&page.footnotes, part_id, node_id, page.page_index, out);
        collect_block_rects_in_slice(&page.endnotes, part_id, node_id, page.page_index, out);
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_block_rects_in_slice(&hf.blocks, part_id, node_id, page.page_index, out);
        }
        for anchor in page.floating_anchors.iter() {
            let matches_drawing = anchor
                .drawing
                .as_ref()
                .is_some_and(|d| &d.part_id == part_id && d.node_id == node_id);
            let matches_anchor = part_id == main_part_id && anchor.node_id == node_id;
            if matches_drawing || matches_anchor {
                out.push((page.page_index, anchor.rect));
            }
        }
    }
}

fn collect_block_rects_in_slice(
    blocks: &[BlockBox],
    part_id: &PartId,
    node_id: NodeId,
    page_index: usize,
    out: &mut Vec<(usize, Rect)>,
) {
    for blk in blocks {
        if blk.part_id() == part_id && blk.node_id() == node_id {
            out.push((page_index, blk.rect()));
        }
        match blk {
            BlockBox::Paragraph(para) => {
                collect_spacer_rects_in_para(para, part_id, node_id, page_index, out);
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    if &table.part_id == part_id && row.node_id == node_id {
                        out.push((page_index, row.rect));
                    }
                    for cell in row.cells.iter() {
                        if &table.part_id == part_id && cell.node_id == node_id {
                            out.push((page_index, cell.rect));
                        }
                        collect_block_rects_in_slice(
                            &cell.blocks,
                            part_id,
                            node_id,
                            page_index,
                            out,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn collect_spacer_rects_in_para(
    para: &ParagraphBox,
    part_id: &PartId,
    node_id: NodeId,
    page_index: usize,
    out: &mut Vec<(usize, Rect)>,
) {
    for line in para.lines.iter() {
        for spacer in line.spacers.iter() {
            if &spacer.part_id == part_id && spacer.node_id == node_id {
                let rect = Rect::new(
                    spacer.x_pt,
                    spacer.y_pt,
                    spacer.x_pt + spacer.width_pt,
                    spacer.y_pt + spacer.height_pt,
                );
                out.push((page_index, rect));
            }
        }
    }
}

fn canonicalize_version_target_path(path: &Path) -> Option<PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Some(canon);
    }
    if let Some(name) = path.file_name() {
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            return Some(canon_parent.join(name));
        }
    }
    (!path.as_os_str().is_empty()).then(|| path.to_path_buf())
}

fn remap_caret_endpoint(
    part: &rocx_store::OoxmlPart,
    pos: CaretPosition,
    from_mode: MarkupViewMode,
    from_filter: &MarkupFilter,
    to_mode: MarkupViewMode,
    to_filter: &MarkupFilter,
) -> CaretPosition {
    let Some(para) = find_element_in_part(part, pos.paragraph_id) else {
        return pos;
    };
    let from_map = ParagraphOffsetMap::build_in_part(part, para, from_mode, from_filter);
    let to_map = ParagraphOffsetMap::build_in_part(part, para, to_mode, to_filter);
    let final_off =
        from_map.proj_to_final_insert(usize::try_from(pos.utf16_offset).unwrap_or(usize::MAX));
    let mapped = to_map.final_to_proj(final_off);
    CaretPosition {
        part_id: pos.part_id,
        paragraph_id: pos.paragraph_id,
        utf16_offset: u32::try_from(mapped).unwrap_or(u32::MAX),
    }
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

fn try_restore_suspended_mark(
    pkg: &OoxmlPackage,
    body_index: &PartIndex,
    current_rev: RevisionId,
    to_mode: MarkupViewMode,
    to_filter: &MarkupFilter,
    entry: &mut SuspendedRedactionMark,
) -> bool {
    if entry.source_mode == to_mode && &entry.source_filter == to_filter {
        if entry.source_revision == current_rev {
            return true;
        }
        return clamp_paragraph_range_to_view(
            pkg,
            body_index,
            &mut entry.mark.target,
            to_mode,
            to_filter,
        );
    }
    let entry_view = ViewTransition {
        from_mode: entry.source_mode,
        from_filter: &entry.source_filter,
        to_mode,
        to_filter,
    };
    remap_paragraph_range_between_views(pkg, body_index, &mut entry.mark.target, &entry_view)
}

fn clamp_paragraph_range_to_view(
    pkg: &OoxmlPackage,
    body_index: &PartIndex,
    target: &mut RedactionTarget,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> bool {
    let RedactionTarget::ParagraphRange {
        part_id,
        paragraph_id,
        utf16_start,
        utf16_end,
    } = target
    else {
        return true;
    };
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    let index = (part_id == pkg.main_part_id()).then_some(body_index);
    let Some(para) = find_element_opt_index(part, index, *paragraph_id) else {
        return false;
    };
    let map = ParagraphOffsetMap::build_opt_indexed(part, index, para, mode, filter);
    let max_u32 = u32::try_from(map.total_proj()).unwrap_or(u32::MAX);
    *utf16_start = (*utf16_start).min(max_u32);
    *utf16_end = (*utf16_end).min(max_u32);
    *utf16_start < *utf16_end
}

fn remap_paragraph_range_between_views(
    pkg: &OoxmlPackage,
    body_index: &PartIndex,
    target: &mut RedactionTarget,
    view: &ViewTransition<'_>,
) -> bool {
    let RedactionTarget::ParagraphRange {
        part_id,
        paragraph_id,
        utf16_start,
        utf16_end,
    } = target
    else {
        return true;
    };
    let Some(part) = pkg.part(part_id) else {
        return true;
    };
    let index = (part_id == pkg.main_part_id()).then_some(body_index);
    let Some(para) = find_element_opt_index(part, index, *paragraph_id) else {
        return true;
    };
    let from_map =
        ParagraphOffsetMap::build_opt_indexed(part, index, para, view.from_mode, view.from_filter);
    let final_ranges = from_map.proj_to_final_ranges(
        usize::try_from(*utf16_start).unwrap_or(usize::MAX),
        usize::try_from(*utf16_end).unwrap_or(usize::MAX),
    );
    if final_ranges.is_empty() {
        return false;
    }
    let to_map =
        ParagraphOffsetMap::build_opt_indexed(part, index, para, view.to_mode, view.to_filter);
    let proj_ranges = to_map.final_to_proj_ranges(&final_ranges);
    let (Some(&(first_s, _)), Some(&(_, last_e))) = (proj_ranges.first(), proj_ranges.last())
    else {
        return false;
    };
    if first_s >= last_e {
        return false;
    }
    *utf16_start = u32::try_from(first_s).unwrap_or(u32::MAX);
    *utf16_end = u32::try_from(last_e).unwrap_or(u32::MAX);
    true
}

fn format_panic_payload(payload: &Box<dyn Any + Send>) -> &str {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        msg
    } else if let Some(msg) = payload.downcast_ref::<String>() {
        msg.as_str()
    } else {
        "unexpected panic"
    }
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

fn next_session_document_id() -> Result<DocumentId, CommandError> {
    let seq = NEXT_SESSION_DOC_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let mut rand_bytes = [0u8; 8];
    let entropy = if getrandom::fill(&mut rand_bytes).is_ok() {
        u64::from_le_bytes(rand_bytes)
    } else {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64)
    };
    DocumentId::new(format!("session-{pid}-{seq}-{entropy:016x}")).map_err(CommandError::from)
}

fn build_sibling_backup_path(source_path: &Path) -> Option<PathBuf> {
    let parent = source_path.parent()?;
    let file_name = source_path.file_name()?.to_string_lossy();
    let seq = NEXT_SIBLING_BACKUP_SEQ.fetch_add(1, Ordering::Relaxed);
    Some(parent.join(format!(
        ".{file_name}.rocx-orig-{}-{seq}.bak",
        std::process::id()
    )))
}

fn extract_display_name(path: Option<&Path>) -> Option<String> {
    path.and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
}

fn resolve_extension_hint<'a>(
    extension_hint: Option<&'a str>,
    display_name: Option<&'a str>,
) -> Option<&'a str> {
    if let Some(hint) = extension_hint.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(hint);
    }
    display_name
        .and_then(|name| Path::new(name.trim()).extension())
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
}

fn validate_zoom(zoom: f64) -> Result<f64, CommandError> {
    if !zoom.is_finite() || zoom <= 0.0 {
        return Err(CommandError::BadRequest(format!(
            "zoom must be a finite positive number, got {zoom}"
        )));
    }
    Ok(zoom.clamp(MIN_ZOOM, MAX_ZOOM))
}

fn validate_split_ratio(ratio: f64) -> Result<f64, CommandError> {
    if !ratio.is_finite() {
        return Err(CommandError::BadRequest(format!(
            "split ratio must be a finite number, got {ratio}"
        )));
    }
    Ok(ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO))
}

fn merge_model_changes(prev: Option<ModelChange>, next: ModelChange) -> ModelChange {
    let Some(mut acc) = prev else {
        return next;
    };
    acc.to_revision = next.to_revision;
    acc.origin = next.origin;
    acc.impact = acc.impact.max(next.impact);
    acc.dirty_nodes.extend(next.dirty_nodes);
    acc.created_nodes.extend(next.created_nodes);
    acc.deleted_nodes.extend(next.deleted_nodes);
    for tp in next.touched_parts {
        if !acc.touched_parts.contains(&tp) {
            acc.touched_parts.push(tp);
        }
    }
    acc.story = next.story;
    acc.selection = next.selection;
    acc
}

fn opt_arc_ptr_eq(a: Option<&Arc<OoxmlElement>>, b: Option<&Arc<OoxmlElement>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

/// Computes visible word and character totals across the main body while excluding `<w:vanish/>`.
#[must_use]
pub fn compute_package_text_summary(pkg: &OoxmlPackage) -> TextCountSummary {
    let mut summary = TextCountSummary::default();
    let mut scratch = String::new();
    collect_summary_in_elem(&pkg.main_part().root, 0, &mut scratch, &mut summary);
    summary
}

fn collect_summary_in_elem(
    elem: &OoxmlElement,
    depth: usize,
    scratch: &mut String,
    summary: &mut TextCountSummary,
) {
    if depth > MAX_TEXT_SUMMARY_DEPTH {
        return;
    }
    if elem.kind == NodeKind::Paragraph {
        scratch.clear();
        collect_visible_para_text(&elem.children, 0, scratch);
        summary.word_count = summary
            .word_count
            .saturating_add(scratch.unicode_words().count());
        for ch in scratch.chars() {
            if !matches!(ch, '\n' | '\u{000C}' | '\u{FFFC}') {
                summary.char_count = summary.char_count.saturating_add(1);
            }
            if !ch.is_whitespace() && ch != '\u{FFFC}' {
                summary.char_count_no_spaces = summary.char_count_no_spaces.saturating_add(1);
            }
        }
        return;
    }
    if matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
    ) || elem.is_wml("sectPr")
    {
        return;
    }
    for child in &elem.children {
        if let Some(child_elem) = child.as_element() {
            collect_summary_in_elem(child_elem, depth + 1, scratch, summary);
        }
    }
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

fn build_ime_model_change(spec: ImeModelChangeSpec) -> ModelChange {
    let impact = if !matches!(spec.story, StoryScope::Body) {
        ImpactClass::Global
    } else if spec.multi_para {
        ImpactClass::FlowStructural
    } else {
        ImpactClass::TextLocal
    };
    ModelChange {
        from_revision: spec.from_revision,
        to_revision: spec.to_revision,
        origin: TransactionOrigin::Local,
        impact,
        dirty_nodes: vec![spec.paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![spec.part_id],
        story: Some(spec.story),
        selection: spec.selection,
    }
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

fn commit_ime_ops_in_store(
    store: &mut TreePackageStore,
    spec: &ImeCommitOps<'_>,
) -> Result<(), CommandError> {
    if !spec.text.is_empty() {
        if let Some(cfg) = spec.tracked {
            TrackedAuthoringEngine::insert_text(
                store,
                spec.part_id,
                spec.paragraph_id,
                spec.insert_off,
                spec.text,
                cfg,
            )?;
        } else {
            store.transact_story(
                spec.story.clone(),
                [TreeDocOp::InsertText {
                    paragraph_id: spec.paragraph_id,
                    offset: spec.insert_off,
                    text: spec.text.to_owned(),
                }],
                TransactionOptions::with_history(false),
            )?;
        }
    }
    if let Some(props) = spec.pending
        && !spec.text.is_empty()
    {
        let end = spec.insert_off + spec.text.encode_utf16().count();
        if let Some(cfg) = spec.tracked {
            TrackedAuthoringEngine::set_run_properties(
                store,
                spec.part_id,
                spec.paragraph_id,
                spec.insert_off,
                end,
                props.to_vec(),
                cfg,
            )?;
        } else {
            store.transact_story(
                spec.story.clone(),
                [TreeDocOp::SetRunProperties {
                    paragraph_id: spec.paragraph_id,
                    start: spec.insert_off,
                    end,
                    properties: props.to_vec(),
                }],
                TransactionOptions::with_history(false),
            )?;
        }
    }
    if !spec.text.is_empty()
        && spec.tracked.is_none()
        && (spec.pending_opentype.is_some() || spec.pending_variations.is_some())
    {
        let end = spec.insert_off + spec.text.encode_utf16().count();
        store.transact_story(
            spec.story.clone(),
            [TreeDocOp::SetRunTypography {
                paragraph_id: spec.paragraph_id,
                start: spec.insert_off,
                end,
                opentype: spec.pending_opentype.cloned(),
                variations: spec.pending_variations.map(ToOwned::to_owned),
                char_scale_pct: None,
                kerning_min_half_pt: None,
            }],
            TransactionOptions::with_history(false),
        )?;
    }
    Ok(())
}

pub(crate) fn delete_non_collapsed_in_store(
    store: &mut TreePackageStore,
    story: &StoryScope,
    ordered: &OrderedSelection,
    view: TrackedDeleteView<'_>,
) -> Result<(NodeId, usize), CommandError> {
    delete_non_collapsed_in_store_with_opts(
        store,
        story,
        ordered,
        view,
        TransactionOptions::with_history(false),
    )
}

pub(crate) fn delete_non_collapsed_in_store_with_opts(
    store: &mut TreePackageStore,
    story: &StoryScope,
    ordered: &OrderedSelection,
    view: TrackedDeleteView<'_>,
    untracked_opts: TransactionOptions,
) -> Result<(NodeId, usize), CommandError> {
    if ordered.start.paragraph_id == ordered.end.paragraph_id {
        return delete_single_para_in_store(store, story, ordered, view, untracked_opts);
    }
    let plan = plan_multi_para_delete(store, story, ordered, view.mode, view.filter)?;
    if let Some(cfg) = view.tracked {
        apply_multi_para_tracked_delete(store, &plan, cfg)?;
    } else {
        let ops = build_multi_para_untracked_ops(&plan);
        if !ops.is_empty() {
            store.transact_story(story.clone(), ops, untracked_opts)?;
        }
    }
    Ok((plan.start_para, plan.start_final_caret))
}

fn delete_single_para_in_store(
    store: &mut TreePackageStore,
    story: &StoryScope,
    ordered: &OrderedSelection,
    view: TrackedDeleteView<'_>,
    untracked_opts: TransactionOptions,
) -> Result<(NodeId, usize), CommandError> {
    let pid = ordered.start.paragraph_id;
    let s_proj = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
    let e_proj = usize::try_from(ordered.end.utf16_offset).unwrap_or(0);
    let story_store = store.story_store(story.clone())?;
    let part_id = story_store.target_part_id().clone();
    let part = story_store
        .package()
        .part(&part_id)
        .ok_or_else(|| CommandError::BadRequest(format!("missing story part `{part_id}`")))?;
    let index = story_store.index();
    let para = find_element_with_index(part, index, pid).ok_or(StoreRejection::NodeNotFound)?;
    let map = ParagraphOffsetMap::build_indexed(part, index, para, view.mode, view.filter);
    let ranges = map.proj_to_final_ranges(s_proj, e_proj);
    let final_caret = ranges
        .first()
        .map_or_else(|| map.proj_to_final_insert(s_proj), |r| r.0);
    if ranges.is_empty() {
        return Ok((pid, final_caret));
    }
    if let Some(cfg) = view.tracked {
        for (fs, fe) in ranges.into_iter().rev() {
            TrackedAuthoringEngine::delete_range(store, &part_id, pid, fs, fe, cfg)?;
        }
    } else {
        let ops: Vec<TreeDocOp> = ranges
            .into_iter()
            .rev()
            .map(|(fs, fe)| TreeDocOp::DeleteText {
                paragraph_id: pid,
                start: fs,
                end: fe,
            })
            .collect();
        store.transact_story(story.clone(), ops, untracked_opts)?;
    }
    Ok((pid, final_caret))
}

fn plan_multi_para_delete(
    store: &mut TreePackageStore,
    story: &StoryScope,
    ordered: &OrderedSelection,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> Result<MultiParaDeletePlan, CommandError> {
    let story_store = store.story_store(story.clone())?;
    let part_id = story_store.target_part_id().clone();
    let part = story_store
        .package()
        .part(&part_id)
        .ok_or_else(|| CommandError::BadRequest(format!("missing story part `{part_id}`")))?;
    let index = story_store.index();
    let loc_start = index
        .location(ordered.start.paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let loc_end = index
        .location(ordered.end.paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if loc_start.parent != loc_end.parent
        || loc_start.parent.is_none()
        || loc_start.child_index >= loc_end.child_index
    {
        return Err(StoreRejection::NotAdjacentSiblings.into());
    }
    let parent_id = loc_start
        .parent
        .ok_or(StoreRejection::NotAdjacentSiblings)?;
    let parent = find_element_in_part(part, parent_id).ok_or(StoreRejection::NodeNotFound)?;

    let start_para = find_element_with_index(part, index, ordered.start.paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let start_map = ParagraphOffsetMap::build_indexed(part, index, start_para, mode, filter);
    let s_proj = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
    let start_tail_ranges = start_map.proj_to_final_ranges(s_proj, start_map.total_proj());
    let start_final_caret = start_tail_ranges
        .first()
        .map_or_else(|| start_map.proj_to_final_insert(s_proj), |r| r.0);

    let end_para = find_element_with_index(part, index, ordered.end.paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let end_map = ParagraphOffsetMap::build_indexed(part, index, end_para, mode, filter);
    let e_proj = usize::try_from(ordered.end.utf16_offset).unwrap_or(0);
    let end_head_ranges = end_map.proj_to_final_ranges(0, e_proj);

    let mut mid_blocks = Vec::new();
    for child in &parent.children[loc_start.child_index + 1..loc_end.child_index] {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if !matches!(elem.kind, NodeKind::Paragraph | NodeKind::Table) {
            return Err(StoreRejection::NotAdjacentSiblings.into());
        }
        let len16 = if elem.kind == NodeKind::Paragraph {
            project_final_paragraph_text(elem).encode_utf16().count()
        } else {
            0
        };
        mid_blocks.push((elem.id, elem.kind, len16));
    }

    Ok(MultiParaDeletePlan {
        part_id,
        start_para: ordered.start.paragraph_id,
        start_final_caret,
        start_tail_ranges,
        mid_blocks,
        end_para: ordered.end.paragraph_id,
        end_head_ranges,
    })
}

fn apply_multi_para_tracked_delete(
    store: &mut TreePackageStore,
    plan: &MultiParaDeletePlan,
    cfg: &TrackedAuthoringConfig,
) -> Result<(), CommandError> {
    if plan
        .mid_blocks
        .iter()
        .any(|(_, kind, _)| *kind != NodeKind::Paragraph)
    {
        return Err(StoreRejection::TrackedChangesUnsupported.into());
    }
    for &(fs, fe) in plan.start_tail_ranges.iter().rev() {
        TrackedAuthoringEngine::delete_range(store, &plan.part_id, plan.start_para, fs, fe, cfg)?;
    }
    for &(mid_id, _, len16) in &plan.mid_blocks {
        if len16 > 0 {
            TrackedAuthoringEngine::delete_range(store, &plan.part_id, mid_id, 0, len16, cfg)?;
        }
    }
    for &(fs, fe) in plan.end_head_ranges.iter().rev() {
        TrackedAuthoringEngine::delete_range(store, &plan.part_id, plan.end_para, fs, fe, cfg)?;
    }
    let mut chain = Vec::with_capacity(plan.mid_blocks.len() + 2);
    chain.push(plan.start_para);
    chain.extend(plan.mid_blocks.iter().map(|&(id, _, _)| id));
    chain.push(plan.end_para);
    for pair in chain.windows(2) {
        TrackedAuthoringEngine::join_paragraphs(store, &plan.part_id, pair[0], pair[1], cfg)?;
    }
    Ok(())
}

fn build_multi_para_untracked_ops(plan: &MultiParaDeletePlan) -> Vec<TreeDocOp> {
    let mut ops = Vec::new();
    for &(fs, fe) in plan.start_tail_ranges.iter().rev() {
        ops.push(TreeDocOp::DeleteText {
            paragraph_id: plan.start_para,
            start: fs,
            end: fe,
        });
    }
    for &(fs, fe) in plan.end_head_ranges.iter().rev() {
        ops.push(TreeDocOp::DeleteText {
            paragraph_id: plan.end_para,
            start: fs,
            end: fe,
        });
    }
    for &(block_id, _, _) in plan.mid_blocks.iter().rev() {
        ops.push(TreeDocOp::DeleteBlock { block_id });
    }
    ops.push(TreeDocOp::JoinParagraphs {
        first_id: plan.start_para,
        second_id: plan.end_para,
    });
    ops
}

pub(crate) fn build_selection_delete_ops_in_store(
    store: &mut TreePackageStore,
    story: &StoryScope,
    ordered: &OrderedSelection,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> Result<Vec<TreeDocOp>, CommandError> {
    if ordered.start.paragraph_id == ordered.end.paragraph_id {
        let s_proj = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
        let e_proj = usize::try_from(ordered.end.utf16_offset).unwrap_or(0);
        if s_proj >= e_proj {
            return Ok(Vec::new());
        }
        let story_store = store.story_store(story.clone())?;
        let part = story_store
            .package()
            .part(story_store.target_part_id())
            .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
        let index = story_store.index();
        let para = find_element_with_index(part, index, ordered.start.paragraph_id)
            .ok_or(StoreRejection::NodeNotFound)?;
        let ranges = ParagraphOffsetMap::build_indexed(part, index, para, mode, filter)
            .proj_to_final_ranges(s_proj, e_proj);
        return Ok(ranges
            .into_iter()
            .rev()
            .map(|(fs, fe)| TreeDocOp::DeleteText {
                paragraph_id: ordered.start.paragraph_id,
                start: fs,
                end: fe,
            })
            .collect());
    }
    let plan = plan_multi_para_delete(store, story, ordered, mode, filter)?;
    Ok(build_multi_para_untracked_ops(&plan))
}

pub(crate) fn collect_visible_para_text(children: &[OoxmlNode], depth: usize, out: &mut String) {
    if depth > MAX_TEXT_SUMMARY_DEPTH {
        return;
    }
    for child in children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if is_skipped_visible_elem(elem) {
            continue;
        }
        if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
            if !run_has_vanish(elem) {
                collect_visible_para_text(&elem.children, depth + 1, out);
            }
            continue;
        }
        if elem.kind == NodeKind::Text || (elem.kind == NodeKind::Generic && elem.is_wml("t")) {
            for text_node in &elem.children {
                if let Some(t) = text_node.as_text() {
                    out.push_str(&t.value);
                }
            }
            continue;
        }
        if elem.kind == NodeKind::Tab || elem.is_wml("tab") {
            out.push('\t');
            continue;
        }
        if elem.kind == NodeKind::HardBreak || elem.is_wml("br") || elem.is_wml("cr") {
            out.push(' ');
            continue;
        }
        if matches!(
            elem.kind,
            NodeKind::Drawing | NodeKind::EmbeddedObject | NodeKind::NoteReference
        ) || elem.is_wml("drawing")
            || elem.is_wml("object")
            || elem.is_wml("footnoteReference")
            || elem.is_wml("endnoteReference")
            || elem.is_wml("noBreakHyphen")
            || elem.is_wml("softHyphen")
            || elem.is_wml("sym")
        {
            out.push('\u{FFFC}');
            continue;
        }
        if elem.kind == NodeKind::ContentControl {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                collect_visible_para_text(&content.children, depth + 1, out);
            }
            continue;
        }
        collect_visible_para_text(&elem.children, depth + 1, out);
    }
}

pub(crate) fn is_skipped_visible_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::DeletedText
            | NodeKind::InstrText
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || elem.is_wml("pict")
        || elem.is_wml("txbxContent")
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "del" | "moveFrom" | "delText" | "delInstrText" | "instrText" | "fldChar"
            ))
}

pub(crate) fn run_has_vanish(run: &OoxmlElement) -> bool {
    let Some(rpr) = run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::RunProperties || e.is_wml("rPr"))
    else {
        return false;
    };
    rpr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("vanish"))
        .is_some_and(|v| {
            v.wml_attr("val")
                .is_none_or(|val| !matches!(val, "0" | "false" | "off"))
        })
}

fn is_potential_media_part(part_id: &PartId, pkg: &OoxmlPackage) -> bool {
    let lower = part_id.as_str().to_ascii_lowercase();
    if lower.ends_with(".xml") || lower.ends_with(".rels") {
        return false;
    }
    if lower.contains("/media/")
        || lower.ends_with(".svg")
        || lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".gif")
        || lower.ends_with(".bmp")
        || lower.ends_with(".webp")
        || lower.ends_with(".jxl")
    {
        return true;
    }
    pkg.content_types()
        .resolve(part_id.as_str())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("image/"))
}

fn is_svg_media_payload(part_id: &PartId, pkg: &OoxmlPackage, bytes: &[u8]) -> bool {
    if part_id.as_str().to_ascii_lowercase().ends_with(".svg") {
        return true;
    }
    if pkg
        .content_types()
        .resolve(part_id.as_str())
        .is_some_and(|ct| ct.eq_ignore_ascii_case("image/svg+xml"))
    {
        return true;
    }
    let prefix = std::str::from_utf8(&bytes[..bytes.len().min(512)]).unwrap_or("");
    let trimmed = prefix.trim_start_matches(['\u{FEFF}', ' ', '\t', '\r', '\n']);
    trimmed.starts_with("<svg") || (trimmed.starts_with("<?xml") && trimmed.contains("<svg"))
}

fn predecode_and_probe_media(
    bytes: &[u8],
    is_svg: bool,
) -> (Option<PredecodedMediaEntry>, Option<ProbedMediaInfo>) {
    if is_svg {
        let decoded =
            translate_svg_intrinsic(bytes)
                .ok()
                .map(|(w, h, cmds)| PredecodedMediaEntry::Svg {
                    width_px: w,
                    height_px: h,
                    commands: Arc::from(cmds),
                });
        let probed = probe_svg_dimensions(bytes).map(|p| ProbedMediaInfo::Svg {
            width_pt: p.width_pt,
            height_pt: p.height_pt,
            external_refs_stripped: p.rejected_external_refs,
        });
        return (decoded, probed);
    }
    let decoded = decode_raster_image(bytes).ok().map(|raster| {
        let dpi = probe_raster_dpi(bytes);
        PredecodedMediaEntry::Raster {
            raster: Arc::new(raster),
            dpi: Some(dpi),
        }
    });
    let probed = match &decoded {
        Some(PredecodedMediaEntry::Raster { raster, dpi }) => Some(ProbedMediaInfo::Raster {
            width_px: raster.width_px,
            height_px: raster.height_px,
            dpi: *dpi,
        }),
        _ => None,
    };
    (decoded, probed)
}

fn remove_media_key_variants<V>(map: &mut BTreeMap<PartId, V>, target_key: &str) {
    let keys: Vec<PartId> = map
        .keys()
        .filter(|k| part_name_key(k.as_str()) == target_key)
        .cloned()
        .collect();
    for k in keys {
        map.remove(&k);
    }
}

fn capture_body_top_blocks(pkg: &OoxmlPackage) -> Vec<(NodeId, Arc<OoxmlElement>)> {
    let Some(body) = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    else {
        return Vec::new();
    };
    body.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| !e.is_wml("sectPr"))
        .map(|e| (e.id, Arc::clone(e)))
        .collect()
}

fn reconcile_master_expansion_after_body_edit(
    master: &mut MasterExpansionState,
    before_blocks: &[(NodeId, Arc<OoxmlElement>)],
    after_pkg: &OoxmlPackage,
    hint_owner: Option<usize>,
    enforce_guards: bool,
) -> Result<(), CommandError> {
    if !master.expanded || master.entries.is_empty() {
        return Ok(());
    }
    let owner_of_before: BTreeMap<NodeId, usize> = master
        .entries
        .iter()
        .enumerate()
        .flat_map(|(idx, entry)| entry.owned_block_ids.iter().map(move |&id| (id, idx)))
        .collect();
    let leading_of_before: BTreeMap<NodeId, usize> = master
        .entries
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| Some((entry.leading_break_id?, idx)))
        .collect();
    let trailing_of_before: BTreeMap<NodeId, usize> = master
        .entries
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| Some((entry.trailing_break_id?, idx)))
        .collect();

    let after_blocks = capture_body_top_blocks(after_pkg);
    let before_by_id: BTreeMap<NodeId, &Arc<OoxmlElement>> = before_blocks
        .iter()
        .map(|(id, elem)| (*id, elem))
        .collect();
    let after_by_id: BTreeMap<NodeId, &Arc<OoxmlElement>> = after_blocks
        .iter()
        .map(|(id, elem)| (*id, elem))
        .collect();

    let mut touched_owners: BTreeSet<usize> = BTreeSet::new();
    let mut deleted_owners: BTreeSet<Option<usize>> = BTreeSet::new();
    let mut modified_owners: BTreeSet<Option<usize>> = BTreeSet::new();

    for (bid, b_elem) in before_blocks {
        let after = after_by_id.get(bid);
        if after.is_some_and(|elem| Arc::ptr_eq(b_elem, elem) || b_elem.as_ref() == elem.as_ref()) {
            continue;
        }
        let is_break = leading_of_before.contains_key(bid) || trailing_of_before.contains_key(bid);
        if is_break && enforce_guards {
            let action = if after.is_some() { "modify" } else { "delete" };
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                format!("cannot {action} subdocument boundary break"),
            )));
        }
        let owner = owner_of_before.get(bid).copied();
        if after.is_some() {
            modified_owners.insert(owner);
        } else {
            deleted_owners.insert(owner);
        }
        if let Some(idx) = owner {
            if enforce_guards && master.entries[idx].locked {
                return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
            }
            touched_owners.insert(idx);
        }
    }

    if enforce_guards {
        if deleted_owners.len() > 1 {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "cannot delete blocks across a subdocument boundary".to_owned(),
            )));
        }
        if let Some(&del_owner) = deleted_owners.iter().next()
            && modified_owners.iter().any(|&m| m != del_owner)
        {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "cannot edit or merge across a subdocument boundary".to_owned(),
            )));
        }
    }

    let mut after_owners: Vec<Option<usize>> = vec![None; after_blocks.len()];
    let mut is_break_pos: Vec<bool> = vec![false; after_blocks.len()];
    for (i, (aid, _)) in after_blocks.iter().enumerate() {
        if leading_of_before.contains_key(aid) || trailing_of_before.contains_key(aid) {
            is_break_pos[i] = true;
        } else if let Some(&owner) = owner_of_before.get(aid) {
            after_owners[i] = Some(owner);
        }
    }

    for i in 0..after_blocks.len() {
        let aid = after_blocks[i].0;
        if is_break_pos[i] || before_by_id.contains_key(&aid) {
            continue;
        }
        let left_owner = if i > 0 {
            let prev_id = after_blocks[i - 1].0;
            if let Some(&lk) = leading_of_before.get(&prev_id) {
                Some(lk)
            } else if trailing_of_before.contains_key(&prev_id) {
                None
            } else {
                after_owners[i - 1]
            }
        } else {
            None
        };
        let (right_owner, at_trailing_break) = following_master_owner(
            &after_blocks[i + 1..],
            &before_by_id,
            &owner_of_before,
            &leading_of_before,
            &trailing_of_before,
        );
        let adjacent_to_break =
            at_trailing_break || (i > 0 && leading_of_before.contains_key(&after_blocks[i - 1].0));
        let assigned = match (left_owner, right_owner) {
            (Some(l), Some(r)) => Some(hint_owner.filter(|&h| h == l || h == r).unwrap_or(l)),
            (Some(k), None) | (None, Some(k))
                if adjacent_to_break
                    || hint_owner == Some(k)
                    || modified_owners.contains(&Some(k))
                    || deleted_owners.contains(&Some(k)) =>
            {
                Some(k)
            }
            _ => None,
        };
        after_owners[i] = assigned;
        if let Some(idx) = assigned {
            if enforce_guards && master.entries[idx].locked {
                return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
            }
            touched_owners.insert(idx);
        }
    }

    let mut new_owned: Vec<Vec<NodeId>> = vec![Vec::new(); master.entries.len()];
    for (i, (aid, _)) in after_blocks.iter().enumerate() {
        if let Some(idx) = after_owners[i] {
            new_owned[idx].push(*aid);
        }
    }

    if enforce_guards {
        validate_expanded_block_owners(&new_owned, &after_owners)?;
    }

    for (idx, entry) in master.entries.iter_mut().enumerate() {
        entry.owned_block_ids = std::mem::take(&mut new_owned[idx]);
        if touched_owners.contains(&idx) && !entry.locked {
            entry.dirty = true;
        }
    }
    Ok(())
}

fn following_master_owner(
    blocks: &[(NodeId, Arc<OoxmlElement>)],
    before: &BTreeMap<NodeId, &Arc<OoxmlElement>>,
    owners: &BTreeMap<NodeId, usize>,
    leading: &BTreeMap<NodeId, usize>,
    trailing: &BTreeMap<NodeId, usize>,
) -> (Option<usize>, bool) {
    for (id, _) in blocks {
        if let Some(&owner) = trailing.get(id) {
            return (Some(owner), true);
        }
        if leading.contains_key(id) {
            break;
        }
        if before.contains_key(id) {
            return (owners.get(id).copied(), false);
        }
    }
    (None, false)
}

fn validate_expanded_block_owners(
    owned_blocks: &[Vec<NodeId>],
    owners: &[Option<usize>],
) -> Result<(), CommandError> {
    if owned_blocks.iter().any(Vec::is_empty) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "cannot delete all blocks of an expanded subdocument".to_owned(),
        )));
    }
    // A boundary or unowned block ends the current contiguous span.
    let mut seen = BTreeSet::new();
    let mut previous = None;
    for &owner in owners {
        if owner != previous
            && let Some(idx) = owner
            && !seen.insert(idx)
        {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "cannot interleave blocks across subdocument boundaries".to_owned(),
            )));
        }
        previous = owner;
    }
    Ok(())
}

fn collect_tree_op_target_ids(op: &TreeDocOp, out: &mut Vec<NodeId>) {
    match op {
        TreeDocOp::InsertText { paragraph_id, .. }
        | TreeDocOp::DeleteText { paragraph_id, .. }
        | TreeDocOp::InsertTab { paragraph_id, .. }
        | TreeDocOp::InsertHardBreak { paragraph_id, .. }
        | TreeDocOp::InsertPageBreak { paragraph_id, .. }
        | TreeDocOp::SplitParagraph { paragraph_id, .. }
        | TreeDocOp::SetRunProperties { paragraph_id, .. }
        | TreeDocOp::SetRunLanguage { paragraph_id, .. }
        | TreeDocOp::SetRunTypography { paragraph_id, .. }
        | TreeDocOp::SetEmphasisMark { paragraph_id, .. }
        | TreeDocOp::InsertRuby { paragraph_id, .. }
        | TreeDocOp::UpdateRuby { paragraph_id, .. }
        | TreeDocOp::RemoveRuby { paragraph_id, .. }
        | TreeDocOp::SetParagraphProperties { paragraph_id, .. }
        | TreeDocOp::SetParagraphMarkProperties { paragraph_id, .. }
        | TreeDocOp::ClearParagraphMarkTypography { paragraph_id }
        | TreeDocOp::SetParagraphTabStops { paragraph_id, .. }
        | TreeDocOp::SetParagraphBorders { paragraph_id, .. }
        | TreeDocOp::SetDropCap { paragraph_id, .. }
        | TreeDocOp::SetListLevel { paragraph_id, .. }
        | TreeDocOp::SetListNumbering { paragraph_id, .. }
        | TreeDocOp::SetSectionMark { paragraph_id, .. }
        | TreeDocOp::InsertHyperlink { paragraph_id, .. }
        | TreeDocOp::InsertBookmark { paragraph_id, .. }
        | TreeDocOp::InsertPageField { paragraph_id, .. }
        | TreeDocOp::InsertComplexField { paragraph_id, .. }
        | TreeDocOp::InsertTcEntry { paragraph_id, .. }
        | TreeDocOp::InsertXeEntry { paragraph_id, .. }
        | TreeDocOp::InsertCitation { paragraph_id, .. }
        | TreeDocOp::InsertEquation { paragraph_id, .. }
        | TreeDocOp::InsertDrawing { paragraph_id, .. }
        | TreeDocOp::InsertShape { paragraph_id, .. }
        | TreeDocOp::InsertSmartArt { paragraph_id, .. }
        | TreeDocOp::InsertBarcode { paragraph_id, .. }
        | TreeDocOp::InsertOleObject { paragraph_id, .. }
        | TreeDocOp::InsertEmbeddedMedia { paragraph_id, .. }
        | TreeDocOp::InsertTrackedText { paragraph_id, .. }
        | TreeDocOp::DeleteTrackedRange { paragraph_id, .. }
        | TreeDocOp::SplitParagraphTracked { paragraph_id, .. }
        | TreeDocOp::SetRunPropertiesTracked { paragraph_id, .. }
        | TreeDocOp::SetParagraphPropertiesTracked { paragraph_id, .. } => {
            out.push(*paragraph_id);
        }
        TreeDocOp::DeleteBlock { block_id } => out.push(*block_id),
        TreeDocOp::JoinParagraphs {
            first_id,
            second_id,
        } => {
            out.push(*first_id);
            out.push(*second_id);
        }
        TreeDocOp::JoinParagraphsTracked {
            first_paragraph_id,
            second_paragraph_id,
            ..
        } => {
            out.push(*first_paragraph_id);
            out.push(*second_paragraph_id);
        }
        TreeDocOp::SetSectionProperties {
            anchor_paragraph_id,
            ..
        }
        | TreeDocOp::SetSectionExtendedProperties {
            anchor_paragraph_id,
            ..
        }
        | TreeDocOp::SetSectionLineNumbering {
            anchor_paragraph_id,
            ..
        } => {
            if let Some(id) = anchor_paragraph_id {
                out.push(*id);
            }
        }
        TreeDocOp::SetSectionPageSetup(spec) => {
            if let Some(id) = spec.anchor_paragraph_id {
                out.push(id);
            }
        }
        TreeDocOp::InsertTable {
            anchor_block_id, ..
        }
        | TreeDocOp::InsertToc {
            anchor_block_id, ..
        } => out.push(*anchor_block_id),
        TreeDocOp::InsertCaption {
            anchor_paragraph_id,
            ..
        }
        | TreeDocOp::CreateComment {
            anchor_paragraph_id,
            ..
        }
        | TreeDocOp::CreateRichComment {
            anchor_paragraph_id,
            ..
        } => out.push(*anchor_paragraph_id),
        TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id,
            ..
        }
        | TreeDocOp::InsertIndex {
            insert_after_paragraph_id,
            ..
        }
        | TreeDocOp::InsertBibliography {
            insert_after_paragraph_id,
            ..
        } => {
            if let Some(id) = insert_after_paragraph_id {
                out.push(*id);
            }
        }
        TreeDocOp::InsertTableRow { table_id, .. }
        | TreeDocOp::InsertTableRowTracked { table_id, .. }
        | TreeDocOp::InsertTableColumn { table_id, .. }
        | TreeDocOp::DeleteTableColumn { table_id, .. }
        | TreeDocOp::SetTableColumnWidths { table_id, .. }
        | TreeDocOp::SetTableColumnWidthsTracked { table_id, .. }
        | TreeDocOp::SetTableProperties { table_id, .. }
        | TreeDocOp::SetTablePropertiesTracked { table_id, .. }
        | TreeDocOp::SetTableLookAndOptions { table_id, .. }
        | TreeDocOp::SetTableBidiVisual { table_id, .. }
        | TreeDocOp::SetTableColumnProperties { table_id, .. }
        | TreeDocOp::SortTableRows { table_id, .. }
        | TreeDocOp::ConvertTableToText { table_id, .. }
        | TreeDocOp::RefreshTableFormulas { table_id } => out.push(*table_id),
        TreeDocOp::DeleteTableRow { row_id }
        | TreeDocOp::DeleteTableRowTracked { row_id, .. }
        | TreeDocOp::InsertTableCellTracked { row_id, .. }
        | TreeDocOp::SetTableRowHeight { row_id, .. } => {
            out.push(*row_id);
        }
        TreeDocOp::SplitTableCell { cell_id, .. }
        | TreeDocOp::DeleteTableCellTracked { cell_id, .. }
        | TreeDocOp::SetTableCellFormula { cell_id, .. } => out.push(*cell_id),
        TreeDocOp::MergeTableCells { table_id, cell_ids }
        | TreeDocOp::MergeTableCellsTracked {
            table_id, cell_ids, ..
        } => {
            out.push(*table_id);
            out.extend(cell_ids.iter().copied());
        }
        TreeDocOp::SetTableCellBorders { cell_ids, .. }
        | TreeDocOp::SetTableCellFill { cell_ids, .. }
        | TreeDocOp::SetTableCellVerticalAlignment { cell_ids, .. }
        | TreeDocOp::SetTableCellProperties { cell_ids, .. }
        | TreeDocOp::SetTableCellPropertiesTracked { cell_ids, .. } => {
            out.extend(cell_ids.iter().copied());
        }
        TreeDocOp::SetTableRowProperties { row_ids, .. }
        | TreeDocOp::SetTableRowPropertiesTracked { row_ids, .. } => {
            out.extend(row_ids.iter().copied());
        }
        TreeDocOp::MoveTrackedRange {
            source_paragraph_id,
            target_paragraph_id,
            ..
        } => {
            out.push(*source_paragraph_id);
            out.push(*target_paragraph_id);
        }
        TreeDocOp::ConvertTextToTable { paragraph_ids, .. } => {
            out.extend(paragraph_ids.iter().copied());
        }
        TreeDocOp::SetHyperlinkTarget { hyperlink_id, .. }
        | TreeDocOp::RemoveHyperlink { hyperlink_id } => out.push(*hyperlink_id),
        TreeDocOp::SetFieldResult { field_start_id, .. } => out.push(*field_start_id),
        TreeDocOp::ReplaceTocResult { toc_id, .. }
        | TreeDocOp::RemoveToc { toc_id }
        | TreeDocOp::RewriteTocPageNumbers { toc_id, .. } => out.push(*toc_id),
        TreeDocOp::ReplaceIndexResult { index_id, .. } | TreeDocOp::RemoveIndex { index_id } => {
            out.push(*index_id);
        }
        TreeDocOp::ReplaceBibliographyResult {
            bibliography_id, ..
        } => out.push(*bibliography_id),
        TreeDocOp::UpdateEquation { equation_id, .. }
        | TreeDocOp::RemoveEquation { equation_id } => out.push(*equation_id),
        TreeDocOp::SetLegacyCheckbox { fld_char_id, .. }
        | TreeDocOp::SetLegacyDropdown { fld_char_id, .. }
        | TreeDocOp::SetTextFormFieldDefault { fld_char_id, .. } => out.push(*fld_char_id),
        TreeDocOp::InsertLegacyFormField { paragraph_id, .. } => out.push(*paragraph_id),
        TreeDocOp::InsertContentControl { anchor_id, .. } => out.push(*anchor_id),
        TreeDocOp::SetContentControlValue { sdt_id, .. }
        | TreeDocOp::SetContentControlProperties { sdt_id, .. }
        | TreeDocOp::RemoveContentControl { sdt_id, .. } => out.push(*sdt_id),
        TreeDocOp::InsertRepeatingSectionItem {
            repeating_section_id,
            ..
        } => out.push(*repeating_section_id),
        TreeDocOp::DuplicateRepeatingSectionItem { item_sdt_id, .. }
        | TreeDocOp::RemoveRepeatingSectionItem { item_sdt_id }
        | TreeDocOp::ReorderRepeatingSectionItem { item_sdt_id, .. } => out.push(*item_sdt_id),
        TreeDocOp::ReplaceDrawingResource { drawing_id, .. }
        | TreeDocOp::DeleteDrawing { drawing_id }
        | TreeDocOp::ResizeDrawing { drawing_id, .. }
        | TreeDocOp::CropDrawing { drawing_id, .. }
        | TreeDocOp::PositionDrawing { drawing_id, .. }
        | TreeDocOp::SetDrawingWrap { drawing_id, .. }
        | TreeDocOp::SetDrawingMetadata { drawing_id, .. }
        | TreeDocOp::TransformDrawing { drawing_id, .. }
        | TreeDocOp::SetDrawingOpacity { drawing_id, .. }
        | TreeDocOp::SetDrawingBehindDoc { drawing_id, .. }
        | TreeDocOp::SetDrawingEffects { drawing_id, .. }
        | TreeDocOp::UpdateShapeStyle { drawing_id, .. }
        | TreeDocOp::UnlinkTextBox { drawing_id }
        | TreeDocOp::UpdateSmartArt { drawing_id, .. }
        | TreeDocOp::UpdateBarcode { drawing_id, .. }
        | TreeDocOp::UpdateChartSeries { drawing_id, .. }
        | TreeDocOp::SetChartTitle { drawing_id, .. }
        | TreeDocOp::SetChartType { drawing_id, .. }
        | TreeDocOp::SetChartLegend { drawing_id, .. }
        | TreeDocOp::SetChartAxisBounds { drawing_id, .. } => out.push(*drawing_id),
        TreeDocOp::LinkTextBoxes {
            source_drawing_id,
            target_drawing_id,
        } => {
            out.push(*source_drawing_id);
            out.push(*target_drawing_id);
        }
        TreeDocOp::CompressDrawingImages { targets } => {
            out.extend(targets.iter().map(|t| t.drawing_id));
        }
        TreeDocOp::UpdateEmbeddedObject { node_id, .. }
        | TreeDocOp::DeleteEmbeddedObject { node_id } => out.push(*node_id),
        TreeDocOp::MoveBodyBlockRange { .. }
        | TreeDocOp::ReplaceStoryBlocks { .. }
        | TreeDocOp::SetDocumentLanguage { .. }
        | TreeDocOp::SetSectionPageNumberStart { .. }
        | TreeDocOp::DeleteBookmark { .. }
        | TreeDocOp::RefreshFieldResults { .. }
        | TreeDocOp::SetDocVariable { .. }
        | TreeDocOp::SetTrackRevisions { .. }
        | TreeDocOp::AcceptRevisionIds { .. }
        | TreeDocOp::RejectRevisionIds { .. }
        | TreeDocOp::ReplyToComment { .. }
        | TreeDocOp::EditCommentText { .. }
        | TreeDocOp::SetCommentDone { .. }
        | TreeDocOp::DeleteCommentThread { .. }
        | TreeDocOp::ReplyToRichComment { .. }
        | TreeDocOp::EditRichComment { .. }
        | TreeDocOp::SetCommentTask { .. }
        | TreeDocOp::AddCommentReaction { .. }
        | TreeDocOp::RemoveCommentReaction { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use kurbo::Point;
    use rocx_contracts::ResourceLimits;
    use rocx_i18n::{Locale, TextDirection};
    use rocx_io::{FormatId, FormatRegistry, ImportOptions};
    use rocx_layout::{CaretPosition, HitTestScope};
    use rocx_store::{
        HeaderFooterKind, HeaderFooterType, LifecycleOp, OoxmlPackage, StoryScope, StyleDefinition,
        StyleKind, StyleOp, TransactionOptions, TreeDocOp, WML_NS,
    };

    use super::{EditorSession, SessionConfig, compute_package_text_summary};
    use crate::selection::{CaretDirection, CaretMoveUnit, DocumentSelection};

    #[test]
    fn master_inserts_between_owned_blocks_respect_locks_and_boundaries() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        for _ in 0..2 {
            session
                .execute_command(crate::CommandRequest::new(
                    rocx_contracts::CommandId::new("edit.splitParagraph").unwrap(),
                    serde_json::json!({}),
                ))
                .unwrap();
        }
        let pkg = session.package();
        let blocks = super::capture_body_top_blocks(pkg);
        let before = [blocks[0].clone(), blocks[2].clone()];
        let first = blocks[0].0;
        let inserted = blocks[1].0;
        let last = blocks[2].0;
        let mut master = super::MasterExpansionState {
            expanded: true,
            entries: vec![super::ExpandedSubdocState {
                rel_id: "rId1".into(),
                target_path: "chapter.docx".into(),
                resolved_path: PathBuf::from("chapter.docx"),
                locked: true,
                os_read_only: false,
                dirty: false,
                original_package: pkg.clone(),
                owned_block_ids: vec![first, last],
                leading_break_id: None,
                trailing_break_id: None,
            }],
            ..Default::default()
        };
        assert!(
            super::reconcile_master_expansion_after_body_edit(
                &mut master,
                &before,
                pkg,
                None,
                true
            )
            .is_err()
        );
        assert!(!master.entries[0].dirty);
        master.entries[0].locked = false;
        super::reconcile_master_expansion_after_body_edit(&mut master, &before, pkg, None, true)
            .unwrap();
        assert_eq!(master.entries[0].owned_block_ids, [first, inserted, last]);
        assert!(master.entries[0].dirty);

        master.entries[0].owned_block_ids = vec![first];
        master.entries[0].trailing_break_id = Some(last);
        super::reconcile_master_expansion_after_body_edit(&mut master, &before, pkg, None, true)
            .unwrap();
        assert_eq!(master.entries[0].owned_block_ids, [first, inserted]);

        assert!(super::validate_expanded_block_owners(&[vec![]], &[]).is_err());
        assert!(
            super::validate_expanded_block_owners(&[vec![first, last]], &[Some(0), None, Some(0)])
                .is_err()
        );
    }

    fn assert_blank_session_layout_and_hit_test() {
        let mut session =
            EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
                .unwrap();
        assert!(session.requires_save_as());

        let initial_snap = session.snapshot();
        assert!(!initial_snap.dirty);
        assert!(initial_snap.requires_save_as);
        assert!(!initial_snap.can_undo);
        assert!(!initial_snap.can_redo);
        assert_eq!(initial_snap.page_count, 0);
        assert_eq!(initial_snap.word_count, 0);

        let p0 = session.store.body().index().paragraphs()[0];
        let part_id = session.store.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Hello world".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: p0,
                        utf16_offset: 5,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        assert_eq!(session.ensure_layout().unwrap().total_pages(), 1);
        assert!(session.cached_layout().is_some());

        let caret = session.caret_rect().unwrap().expect("caret rect");
        assert!(!session.selection_rects().unwrap().is_empty());

        let hit = session
            .hit_test(
                caret.page_index,
                Point::new(caret.x_pt, caret.y_pt + caret.height_pt * 0.5),
                HitTestScope::Body,
            )
            .unwrap()
            .expect("hit test");
        assert_eq!(hit.position.paragraph_id, p0);

        assert_session_snapshot_undo_redo_and_locale(&mut session);
    }

    fn assert_session_snapshot_undo_redo_and_locale(session: &mut EditorSession) {
        let snap = session.snapshot();
        assert!(snap.dirty);
        assert!(snap.can_undo);
        assert!(!snap.can_redo);
        assert_eq!(snap.page_count, 1);
        assert_eq!(snap.current_page_index, Some(0));
        assert_eq!(snap.word_count, 2);
        assert_eq!(snap.char_count, 11);
        assert_eq!(snap.char_count_no_spaces, 10);

        assert!(session.undo().is_some());
        let after_undo = session.snapshot();
        assert!(!after_undo.can_undo);
        assert!(after_undo.can_redo);
        assert_eq!(after_undo.word_count, 0);

        assert!(session.redo().is_some());
        assert_eq!(session.ensure_layout().unwrap().total_pages(), 1);
        assert_eq!(session.snapshot().word_count, 2);

        session.set_locale(Locale::Ar);
        assert_eq!(session.snapshot().direction, TextDirection::Rtl);
    }

    fn assert_import_save_as_rules() {
        let registry = FormatRegistry::with_builtin_codecs();
        let md_import = registry
            .import_bytes(
                &FormatId::Markdown,
                b"# Heading\n\nBody text.",
                &ImportOptions::default(),
            )
            .unwrap();
        let md_session = EditorSession::from_import_result(
            md_import,
            Some(PathBuf::from("notes.md")),
            SessionConfig::default(),
        )
        .unwrap();
        assert!(!md_session.requires_save_as());
        assert!(!md_session.snapshot().requires_save_as);
        assert!(!md_session.lifecycle().lossy_source);
        assert_eq!(md_session.lifecycle().opened_format, FormatId::Markdown);
        assert_eq!(
            md_session.lifecycle().source_path,
            Some(PathBuf::from("notes.md"))
        );

        assert!(super::is_native_editable_format(&FormatId::Odt));
        let seed_odt_pkg = OoxmlPackage::new_blank();
        let odt_art = registry
            .export_bytes(
                &FormatId::Odt,
                &rocx_io::ExportContext {
                    package: &seed_odt_pkg,
                    layout: None,
                    fonts: None,
                },
                &rocx_io::ExportOptions::default(),
            )
            .expect("export minimal odt");
        let odt_import = registry
            .import_bytes(&FormatId::Odt, &odt_art.bytes, &ImportOptions::default())
            .unwrap();
        let odt_session = EditorSession::from_import_result(
            odt_import,
            Some(PathBuf::from("notes.odt")),
            SessionConfig::default(),
        )
        .unwrap();
        assert!(!odt_session.requires_save_as());
        assert!(!odt_session.snapshot().requires_save_as);
        assert!(!odt_session.lifecycle().lossy_source);
        assert_eq!(odt_session.lifecycle().opened_format, FormatId::Odt);
        assert_eq!(
            odt_session.lifecycle().source_path,
            Some(PathBuf::from("notes.odt"))
        );

        let odt_untitled = registry
            .import_bytes(&FormatId::Odt, &odt_art.bytes, &ImportOptions::default())
            .unwrap();
        let odt_untitled_session =
            EditorSession::from_import_result(odt_untitled, None, SessionConfig::default())
                .unwrap();
        assert!(odt_untitled_session.requires_save_as());

        assert!(super::is_native_editable_format(&FormatId::Hwpx));
        assert_eq!(
            EditorSession::infer_format_from_path(std::path::Path::new("report.hwpx")),
            Some(FormatId::Hwpx)
        );
        let hwpx_art = registry
            .export_bytes(
                &FormatId::Hwpx,
                &rocx_io::ExportContext {
                    package: &seed_odt_pkg,
                    layout: None,
                    fonts: None,
                },
                &rocx_io::ExportOptions::default(),
            )
            .expect("export minimal hwpx");
        let hwpx_import = registry
            .import_bytes(&FormatId::Hwpx, &hwpx_art.bytes, &ImportOptions::default())
            .unwrap();
        let hwpx_session = EditorSession::from_import_result(
            hwpx_import,
            Some(PathBuf::from("report.hwpx")),
            SessionConfig::default(),
        )
        .unwrap();
        assert!(!hwpx_session.requires_save_as());
        assert_eq!(hwpx_session.lifecycle().opened_format, FormatId::Hwpx);

        let md_untitled = registry
            .import_bytes(
                &FormatId::Markdown,
                b"# Untitled",
                &ImportOptions::default(),
            )
            .unwrap();
        let md_untitled_session =
            EditorSession::from_import_result(md_untitled, None, SessionConfig::default()).unwrap();
        assert!(md_untitled_session.requires_save_as());

        let mut blank_sess = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let pdf_layout = blank_sess.ensure_layout_arc().unwrap();
        let pdf_art = registry
            .export_bytes(
                &FormatId::Pdf,
                &rocx_io::ExportContext {
                    package: blank_sess.package(),
                    layout: Some(pdf_layout.as_ref()),
                    fonts: Some(blank_sess.fonts()),
                },
                &rocx_io::ExportOptions::default(),
            )
            .expect("export minimal pdf");
        let pdf_import = registry
            .import_bytes(&FormatId::Pdf, &pdf_art.bytes, &ImportOptions::default())
            .unwrap();
        let pdf_session = EditorSession::from_import_result(
            pdf_import,
            Some(PathBuf::from("notes.pdf")),
            SessionConfig::default(),
        )
        .unwrap();
        assert!(pdf_session.requires_save_as());
        assert!(pdf_session.lifecycle().lossy_source);
        assert_eq!(pdf_session.lifecycle().source_path, None);

        let docx_bytes = OoxmlPackage::new_blank().to_bytes().unwrap();
        let (docx_pkg, _) =
            OoxmlPackage::from_bytes(&docx_bytes, &ResourceLimits::DEFAULT).unwrap();
        let docx_session = EditorSession::from_package(
            docx_pkg,
            Some(PathBuf::from("report.docx")),
            SessionConfig::default(),
        )
        .unwrap();
        assert!(!docx_session.requires_save_as());
        assert!(!docx_session.snapshot().requires_save_as);

        let dotx_bytes = OoxmlPackage::new_blank_template().to_bytes().unwrap();
        let dotx_new_doc = registry
            .import_bytes(&FormatId::Dotx, &dotx_bytes, &ImportOptions::default())
            .unwrap();
        let dotx_doc_session = EditorSession::from_import_result(
            dotx_new_doc,
            Some(PathBuf::from("template.dotx")),
            SessionConfig::default(),
        )
        .unwrap();
        assert!(dotx_doc_session.requires_save_as());

        let dotx_edit = registry
            .import_bytes(
                &FormatId::Dotx,
                &dotx_bytes,
                &ImportOptions {
                    template_open_mode: rocx_io::TemplateOpenMode::EditTemplate,
                    ..ImportOptions::default()
                },
            )
            .unwrap();
        let dotx_edit_session = EditorSession::from_import_result(
            dotx_edit,
            Some(PathBuf::from("template.dotx")),
            SessionConfig::default(),
        )
        .unwrap();
        assert!(!dotx_edit_session.requires_save_as());
    }

    #[test]
    fn session_syncs_incremental_layout_hit_tests_and_tracks_lossy_save_as() {
        assert_blank_session_layout_and_hit_test();
        assert_import_save_as_rules();
    }

    #[test]
    fn session_line_navigation_and_ime_selection_replacement_work_accurately() {
        let mut session = EditorSession::from_package(
            OoxmlPackage::new_blank(),
            Some(PathBuf::from("lines.docx")),
            SessionConfig::default(),
        )
        .unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.store().package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "First line".to_owned(),
                    },
                    TreeDocOp::SplitParagraph {
                        paragraph_id: p0,
                        offset: 10,
                        tail_style_id: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let p1 = session.store().body().index().paragraphs()[1];
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p1,
                    offset: 0,
                    text: "Second line".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 3,
                },
            ))
            .unwrap();
        session
            .move_caret(
                crate::selection::CaretMoveUnit::Line,
                crate::selection::CaretDirection::Down,
                false,
            )
            .unwrap();
        assert_eq!(session.selection().focus().paragraph_id, p1);
        session
            .move_caret(
                crate::selection::CaretMoveUnit::Line,
                crate::selection::CaretDirection::Up,
                false,
            )
            .unwrap();
        assert_eq!(session.selection().focus().paragraph_id, p0);

        // Non-collapsed IME start + cancel restores original text & selection.
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: p0,
                        utf16_offset: 5,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session.begin_ime_composition().unwrap();
        session.update_ime_composition("Draft", 5).unwrap();
        session.cancel_ime_composition().unwrap();
        assert_eq!(session.snapshot().word_count, 4);
        assert_eq!(session.selection().ordered_range().end.utf16_offset, 5);
    }

    #[test]
    fn session_ime_lifecycle_commits_and_rolls_back_and_excludes_vanish_from_counts() {
        let mut session = EditorSession::from_package(
            OoxmlPackage::new_blank(),
            Some(PathBuf::from("clean.docx")),
            SessionConfig::default(),
        )
        .unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.store().package().main_part_id().clone();

        session.begin_ime_composition().unwrap();
        session.update_ime_composition("ni", 2).unwrap();
        session.update_ime_composition("你好", 2).unwrap();
        session.commit_ime_composition(None).unwrap();
        assert!(!session.ime().is_active());
        assert!(session.snapshot().dirty);
        assert_eq!(session.snapshot().char_count, 2);

        // Cancelled IME composition rolls back to pre-composition text.
        session.begin_ime_composition().unwrap();
        session.update_ime_composition("TMP", 3).unwrap();
        assert!(session.snapshot().is_composing);
        session.cancel_ime_composition().unwrap();
        assert!(!session.snapshot().is_composing);
        assert_eq!(session.snapshot().char_count, 2);

        // Vanished runs are excluded from snapshot word/char totals.
        let vanished_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Visible</w:t></w:r><w:r><w:rPr><w:vanish/></w:rPr><w:t>Secret</w:t></w:r></w:p></w:body></w:document>"#
        );
        let _ = (p0, part_id);
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), vanished_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (vanish_pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let vanish_session =
            EditorSession::from_package(vanish_pkg, None, SessionConfig::default()).unwrap();
        let vsnap = vanish_session.snapshot();
        assert_eq!(vsnap.word_count, 1);
        assert_eq!(vsnap.char_count, 7);
    }

    #[test]
    fn session_cross_story_undo_redo_without_selection_mark_preserves_story_part_parity() {
        let mut session = EditorSession::from_package(
            OoxmlPackage::new_blank(),
            Some(PathBuf::from("cross.docx")),
            SessionConfig::default(),
        )
        .unwrap();
        let body_p = session.store().body().index().paragraphs()[0];
        let body_part = session.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 0,
                    text: "Body text".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        let hdr_mc = session
            .apply_lifecycle_op(
                &LifecycleOp::CreateHeaderFooter {
                    section_index: 0,
                    kind: HeaderFooterKind::Header,
                    hf_type: HeaderFooterType::Default,
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        let hdr_scope = hdr_mc.story.expect("header story");
        let hdr_p = session
            .store_mut()
            .story_store(hdr_scope.clone())
            .unwrap()
            .index()
            .paragraphs()[0];
        session
            .transact_story(
                hdr_scope.clone(),
                [TreeDocOp::InsertText {
                    paragraph_id: hdr_p,
                    offset: 0,
                    text: "Header".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        // Caret stays in Body while undoing a HeaderFooter tx that has selection: None.
        let undone = session.undo().expect("undo header edit");
        assert_eq!(undone.selection, None);
        assert_eq!(session.selection().story(), &StoryScope::Body);
        assert_eq!(session.selection().part_id(), &body_part);
        session
            .move_caret(CaretMoveUnit::Char, CaretDirection::Right, false)
            .unwrap();
        session.begin_ime_composition().unwrap();
        session.commit_ime_composition(Some("!")).unwrap();
        assert_eq!(session.selection().story(), &StoryScope::Body);

        // Redoing or undoing while body was active remains consistent.
        assert!(session.undo().is_some());
        let redone = session.redo().unwrap();
        assert_eq!(redone.story, Some(StoryScope::Body));
        assert_eq!(session.selection().part_id(), &body_part);

        // Move caret into header; undoing a Body tx (selection: None) preserves HeaderFooter story,
        // and undoing CreateHeaderFooter itself falls back cleanly to Body.
        session.set_story_and_collapse(hdr_scope.clone()).unwrap();
        assert_eq!(session.selection().story(), &hdr_scope);
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 0,
                    text: "X".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let _ = session.undo().unwrap();
        assert_eq!(session.selection().story(), &hdr_scope);
        session
            .move_caret(CaretMoveUnit::Char, CaretDirection::Right, false)
            .unwrap();

        // Undo the prior Body IME commit -> still stays in header.
        let _ = session.undo().unwrap();
        assert_eq!(session.selection().story(), &hdr_scope);

        // Undo header creation while caret sits in header -> falls back to Body.
        let _ = session.undo().unwrap();
        assert_eq!(session.selection().story(), &StoryScope::Body);
        assert_eq!(session.selection().part_id(), &body_part);
    }

    fn assert_non_ime_mutation_clears_active_ime() {
        let mut session = EditorSession::from_package(
            OoxmlPackage::new_blank(),
            Some(PathBuf::from("sync.docx")),
            SessionConfig::default(),
        )
        .unwrap();
        session.begin_ime_composition().unwrap();
        session.update_ime_composition("pre", 3).unwrap();
        assert!(session.ime().is_active());

        session
            .apply_style_op(
                StyleOp::CreateStyle(StyleDefinition::new(
                    StyleKind::Paragraph,
                    "NoteStyle",
                    "Note Style",
                )),
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert!(!session.ime().is_active());
        assert!(!session.snapshot().is_composing);
        session.cancel_ime_composition().unwrap();
        assert_eq!(session.snapshot().char_count, 3);

        // Out-of-band transact_story on the composing story also closes and clears IME.
        let p0 = session.store().body().index().paragraphs()[0];
        session.begin_ime_composition().unwrap();
        session.update_ime_composition("Z", 1).unwrap();
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "A".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert!(!session.ime().is_active());
        assert!(!session.store().is_composing(&StoryScope::Body));
    }

    fn assert_clean_non_collapsed_commit_and_cancel() {
        let mut session = EditorSession::from_package(
            OoxmlPackage::new_blank(),
            Some(PathBuf::from("clean_del.docx")),
            SessionConfig::default(),
        )
        .unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "abcd".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        session.lifecycle_mut().dirty = false;
        session.lifecycle_mut().saved_revision = session.store().revision();

        let sel = DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 1,
            },
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 3,
            },
        )
        .unwrap();
        session.set_selection(sel.clone()).unwrap();
        session.begin_ime_composition().unwrap();
        session.cancel_ime_composition().unwrap();
        assert!(!session.snapshot().dirty);
        assert_eq!(session.snapshot().char_count, 4);

        session.set_selection(sel).unwrap();
        session.begin_ime_composition().unwrap();
        session.commit_ime_composition(None).unwrap();
        assert!(session.lifecycle().dirty);
        assert!(session.snapshot().dirty);
        assert_eq!(session.snapshot().char_count, 2);
    }

    fn assert_non_collapsed_commit_empty_sets_dirty_and_multi_para_replace() {
        let mut session = EditorSession::from_package(
            OoxmlPackage::new_blank(),
            Some(PathBuf::from("multi.docx")),
            SessionConfig::default(),
        )
        .unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Hello".to_owned(),
                    },
                    TreeDocOp::SplitParagraph {
                        paragraph_id: p0,
                        offset: 5,
                        tail_style_id: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let p1 = session.store().body().index().paragraphs()[1];
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p1,
                    offset: 0,
                    text: "World".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        session.lifecycle_mut().dirty = false;
        session.lifecycle_mut().saved_revision = session.store().revision();

        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 2,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p1,
                        utf16_offset: 3,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session.begin_ime_composition().unwrap();
        session.update_ime_composition("X", 1).unwrap();
        session.commit_ime_composition(None).unwrap();
        assert!(session.lifecycle().dirty);
        assert_eq!(session.store().body().index().paragraphs().len(), 1);
        assert_eq!(session.snapshot().char_count, 5);

        // Cross-cell table selection refuses IME multi-para replacement without entering IME mode.
        let p_after = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertTable {
                    anchor_block_id: p_after,
                    insert_after: true,
                    rows: 1,
                    cols: 2,
                    column_widths_twips: None,
                    style_id: None,
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let paras = session.store().body().index().paragraphs().to_vec();
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[1],
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: paras[2],
                        utf16_offset: 0,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let err = session.begin_ime_composition().unwrap_err();
        assert_eq!(
            err.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
        assert!(!session.ime().is_active());
    }

    #[test]
    fn session_ime_syncs_across_non_ime_mutations_and_multi_para_selection() {
        assert_non_ime_mutation_clears_active_ime();
        assert_clean_non_collapsed_commit_and_cancel();
        assert_non_collapsed_commit_empty_sets_dirty_and_multi_para_replace();
    }

    #[test]
    fn session_text_summary_treats_inline_drawing_textboxes_as_word_separators() {
        let body_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><w:body><w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:drawing><wp:inline><wp:extent cx="1828800" cy="914400"/><wp:docPr id="1" name="Box"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>Box</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r><w:r><w:t>World</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p></w:body></w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS
        );
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), body_xml.as_bytes()),
            (
                "word/styles.xml".to_owned(),
                format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
            ),
            (
                "word/settings.xml".to_owned(),
                format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
            ),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let summary = compute_package_text_summary(&pkg);
        assert_eq!(summary.word_count, 2);
        assert_eq!(summary.char_count, 10);
    }

    #[test]
    fn empty_undo_stack_clears_zero_edit_active_ime_composition() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(!session.store().can_undo());
        session.begin_ime_composition().unwrap();
        assert!(session.ime().is_active());
        assert!(session.undo().is_none());
        assert!(!session.ime().is_active());
        assert!(!session.snapshot().is_composing);
    }

    #[test]
    fn empty_redo_stack_clears_zero_edit_active_ime_composition() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(!session.store().can_redo());
        session.begin_ime_composition().unwrap();
        assert!(session.ime().is_active());
        assert!(session.redo().is_none());
        assert!(!session.ime().is_active());
        assert!(!session.snapshot().is_composing);
    }

    #[test]
    fn tracked_ime_supports_cjk_commit_cancel_undo_and_all_markup_offsets() {
        use rocx_contracts::{MarkupViewMode, ResourceLimits};
        use rocx_store::{ops::find_element_in_part, project_final_paragraph_text};

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:del w:id="1" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS
        );
        let settings =
            format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();

        session.set_markup_mode(MarkupViewMode::AllMarkup);
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 9,
                },
            ))
            .unwrap();
        session.begin_ime_composition().unwrap();
        session.update_ime_composition("に", 1).unwrap();
        assert_eq!(session.ime().active().unwrap().start_utf16, 9);
        assert_eq!(session.ime().active().unwrap().preedit_utf16_len, 1);
        assert_eq!(
            session.project_paragraph_text(
                find_element_in_part(session.package().main_part(), p0).unwrap()
            ),
            "old Helloに"
        );
        session.cancel_ime_composition().unwrap();
        assert!(!session.snapshot().dirty);
        assert_eq!(
            session.project_paragraph_text(
                find_element_in_part(session.package().main_part(), p0).unwrap()
            ),
            "old Hello"
        );

        session.begin_ime_composition().unwrap();
        session.update_ime_composition("にほん", 3).unwrap();
        assert_eq!(session.ime().active().unwrap().start_utf16, 9);
        assert_eq!(session.ime().active().unwrap().preedit_utf16_len, 3);
        session.commit_ime_composition(Some("日本")).unwrap();
        assert!(!session.ime().is_active());
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(session.package().main_part(), p0).unwrap()
            ),
            "Hello日本"
        );
        assert_eq!(
            session.project_paragraph_text(
                find_element_in_part(session.package().main_part(), p0).unwrap()
            ),
            "old Hello日本"
        );
        assert_eq!(session.selection().focus().utf16_offset, 11);

        // Single undo reverts tracked IME commit cleanly.
        assert!(session.undo().is_some());
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(session.package().main_part(), p0).unwrap()
            ),
            "Hello"
        );
        assert_eq!(session.selection().focus().utf16_offset, 9);

        // Non-collapsed selection replacement via IME in AllMarkup tracks both <w:del> and <w:ins> atomically.
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 4,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: p0,
                        utf16_offset: 9,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session.begin_ime_composition().unwrap();
        session.update_ime_composition("せかい", 3).unwrap();
        session.commit_ime_composition(Some("世界")).unwrap();
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(session.package().main_part(), p0).unwrap()
            ),
            "世界"
        );
        assert!(session.undo().is_some());
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(session.package().main_part(), p0).unwrap()
            ),
            "Hello"
        );
    }

    #[test]
    fn odt_save_records_canonical_docx_bytes_in_version_store_never_odt_bytes() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU64, Ordering};

        use rocx_contracts::CommandId;
        use rocx_versioning::{VersionKind, VersionStore, VersionStoreConfig};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "rust_docx_session_odt_vstore_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let versions_root = root.join("versions");
        std::fs::create_dir_all(&root).unwrap();
        let vstore = Arc::new(
            VersionStore::new(VersionStoreConfig::with_versions_root(&versions_root)).unwrap(),
        );

        let mut session = EditorSession::new_blank(SessionConfig {
            version_store: Some(Arc::clone(&vstore)),
            ..SessionConfig::default()
        })
        .unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Clean ODT content".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        let clean_odt = root.join("clean.odt");
        let saved_clean = session.save_to_path(&clean_odt).unwrap();
        let disk_clean = std::fs::read(&saved_clean).unwrap();
        let disk_clean_zip =
            rocx_store::read_zip_bounded(&disk_clean, &ResourceLimits::DEFAULT).unwrap();
        assert!(disk_clean_zip.get("mimetype").is_some());
        assert!(disk_clean_zip.get("content.xml").is_some());
        assert!(disk_clean_zip.get("word/document.xml").is_none());

        let clean_key = session.version_doc_key().unwrap();
        let clean_versions = vstore.list_versions(&clean_key).unwrap();
        assert_eq!(clean_versions.len(), 1);
        assert_eq!(clean_versions[0].kind(), VersionKind::AutoSave);
        let clean_snap_bytes = vstore
            .load_version_bytes(&clean_key, clean_versions[0].version_id())
            .unwrap();
        assert!(clean_snap_bytes.starts_with(b"PK\x03\x04"));
        let clean_snap_zip =
            rocx_store::read_zip_bounded(&clean_snap_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(clean_snap_zip.get("word/document.xml").is_some());
        assert!(clean_snap_zip.get("mimetype").is_none());
        assert!(clean_snap_zip.get("content.xml").is_none());

        // Add an OMML equation so saving to a new .odt triggers lossy re-import sync.
        session
            .execute_command(crate::commands::CommandRequest::new(
                CommandId::new("insert.equation").unwrap(),
                serde_json::json!({ "linearText": "a+b=c" }),
            ))
            .unwrap();
        assert!(session.inspect_odt_save_loss().has_unsupported_formatting());

        let lossy_odt = root.join("lossy.odt");
        let lossy_out = session
            .save_to_path_with_format_detailed(&lossy_odt, FormatId::Odt, true)
            .unwrap();
        assert_eq!(lossy_out.stripped_categories, vec!["mathEquations"]);
        assert!(lossy_out.synced_from_odt);
        assert!(!lossy_out.synced_from_markdown);
        assert!(!session.inspect_odt_save_loss().has_unsupported_formatting());

        let lossy_key = session.version_doc_key().unwrap();
        assert_ne!(lossy_key, clean_key);
        let lossy_versions = vstore.list_versions(&lossy_key).unwrap();
        assert_eq!(lossy_versions.len(), 1);
        let lossy_snap_bytes = vstore
            .load_version_bytes(&lossy_key, lossy_versions[0].version_id())
            .unwrap();
        assert!(lossy_snap_bytes.starts_with(b"PK\x03\x04"));
        let lossy_snap_zip =
            rocx_store::read_zip_bounded(&lossy_snap_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(lossy_snap_zip.get("word/document.xml").is_some());
        assert!(lossy_snap_zip.get("mimetype").is_none());
        let (snap_pkg, _) =
            OoxmlPackage::from_bytes(&lossy_snap_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(
            !crate::session::inspect_odt_save_loss(&snap_pkg)
                .categories
                .is_empty(),
            "pre-reimport canonical .docx snapshot should preserve pre-strip OMML equation"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m20_resolve_redaction_rects_matches_direct_no_markup_after_mode_switch() {
        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:xml="http://www.w3.org/XML/1998/namespace"><w:body><w:p><w:r><w:t xml:space="preserve">Prefix </w:t></w:r><w:del w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">DELETED_SPAN </w:delText></w:r></w:del><w:r><w:t>SECRET</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let blank_bytes = OoxmlPackage::new_blank().to_bytes().expect("blank bytes");
        let zip_map =
            rocx_store::read_zip_bounded(&blank_bytes, &ResourceLimits::DEFAULT).expect("zip");
        let xml_bytes = xml.into_bytes();
        let entries: Vec<(String, &[u8])> = zip_map
            .entries
            .iter()
            .map(|entry| {
                let bytes = if entry.raw_zip_name == "word/document.xml" {
                    xml_bytes.as_slice()
                } else {
                    entry.bytes.as_slice()
                };
                (entry.raw_zip_name.clone(), bytes)
            })
            .collect();
        let pkg_bytes = rocx_store::write_zip_deterministic(&entries).expect("rezip");
        let (pkg, _) =
            OoxmlPackage::from_bytes(&pkg_bytes, &ResourceLimits::DEFAULT).expect("parse pkg");
        let main_id = pkg.main_part_id().clone();

        let mut switched = EditorSession::from_package(pkg.clone(), None, SessionConfig::default())
            .expect("switched session");
        let para_id = switched.store().body().index().paragraphs()[0];
        switched.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
        switched
            .add_redaction_mark(
                rocx_contracts::RedactionTarget::ParagraphRange {
                    part_id: main_id.clone(),
                    paragraph_id: para_id,
                    utf16_start: 20,
                    utf16_end: 26,
                },
                rocx_contracts::RedactionStyle::Black,
                None,
            )
            .expect("add mark in AllMarkup");
        switched.set_markup_mode(rocx_contracts::MarkupViewMode::NoMarkup);
        let switched_layout = switched.ensure_print_layout_arc().expect("switched layout");
        let switched_rects = super::resolve_redaction_rects_for_layout(
            &switched_layout,
            &main_id,
            switched.redaction_marks(),
        );

        let mut direct =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("direct");
        direct.set_markup_mode(rocx_contracts::MarkupViewMode::NoMarkup);
        direct
            .add_redaction_mark(
                rocx_contracts::RedactionTarget::ParagraphRange {
                    part_id: main_id.clone(),
                    paragraph_id: para_id,
                    utf16_start: 7,
                    utf16_end: 13,
                },
                rocx_contracts::RedactionStyle::Black,
                None,
            )
            .expect("add mark in NoMarkup");
        let direct_layout = direct.ensure_print_layout_arc().expect("direct layout");
        let direct_rects = super::resolve_redaction_rects_for_layout(
            &direct_layout,
            &main_id,
            direct.redaction_marks(),
        );

        assert!(!direct_rects.is_empty());
        assert_eq!(switched_rects, direct_rects);
    }

    #[test]
    fn next_session_document_id_is_unique_bounded_and_allows_concurrent_recovery() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..32 {
            let id = super::next_session_document_id().expect("valid session document id");
            assert!(id.as_str().starts_with("session-"));
            assert!(id.as_str().len() <= rocx_recovery::limits::MAX_DOCUMENT_ID_LEN);
            assert!(
                id.as_str()
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            );
            assert!(seen.insert(id.as_str().to_owned()));
        }

        let dir = std::env::temp_dir().join(format!(
            "rocx-new-window-recovery-{}",
            super::next_session_document_id().expect("id").as_str()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = rocx_recovery::RecoveryStore::with_defaults(dir.clone()).expect("store");
        let worker = rocx_recovery::RecoveryWorker::spawn(store).expect("worker");
        let cfg1 = SessionConfig {
            recovery: Some(worker.handle()),
            ..SessionConfig::default()
        };
        let cfg2 = SessionConfig {
            recovery: Some(worker.handle()),
            ..SessionConfig::default()
        };
        let s1 = EditorSession::new_blank(cfg1).expect("first session");
        let s2 = EditorSession::new_blank(cfg2).expect("second session");
        assert_ne!(s1.document_id(), s2.document_id());
        drop(s2);
        drop(s1);
        worker.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_policy_blocks_commands_and_emits_audit_events() {
        use std::sync::{Arc, Mutex};

        use rocx_contracts::CommandId;

        use crate::error::CommandError;
        use crate::policy::{AuditEvent, AuditEventKind, AuditSink, SessionPolicy};
        use crate::{CommandRequest};

        struct RecordingSink(Mutex<Vec<AuditEvent>>);
        impl AuditSink for RecordingSink {
            fn record(&self, event: &AuditEvent) {
                self.0.lock().expect("lock sink").push(event.clone());
            }
        }

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let sink = Arc::new(RecordingSink(Mutex::new(Vec::new())));
        session.set_audit_sink(Some(Arc::clone(&sink) as Arc<dyn AuditSink>));

        let mut policy = SessionPolicy::default();
        policy.disabled_commands.insert("edit.insertText".to_owned());
        policy.disabled_export_formats.insert("PDF".to_owned());
        assert!(policy.is_restrictive());
        assert!(policy.is_export_format_blocked("pdf"));
        assert!(!policy.is_export_format_blocked("docx"));

        session.set_policy(policy);
        assert!(session.policy().is_command_blocked("EDIT.INSERTTEXT"));

        let insert_id = CommandId::new("edit.insertText").expect("valid command id");
        let state = session.can_execute(&insert_id);
        assert!(!state.enabled);
        assert_eq!(state.reason, "disabled by policy");

        let err = session
            .execute_command(CommandRequest::new(
                insert_id,
                serde_json::json!({ "text": "blocked" }),
            ))
            .expect_err("blocked command must fail");
        assert!(matches!(
            err,
            CommandError::Engine(rocx_contracts::EngineError::SecurityViolation(_))
        ));

        let recorded = sink.0.lock().expect("read sink");
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].kind, AuditEventKind::PolicyBlockedCommand);
        assert_eq!(recorded[0].detail, "edit.insertText");
        assert_eq!(recorded[0].document_id, session.document_id().as_str());
        drop(recorded);

        // Unblocked commands still execute normally.
        let bold_id = CommandId::new("text.bold").expect("valid command id");
        assert!(session.can_execute(&bold_id).enabled);
        session
            .execute_command(CommandRequest::new(bold_id, serde_json::Value::Null))
            .expect("unblocked command executes");
    }

    #[test]
    fn set_sandbox_loader_replaces_session_loader() {
        use std::sync::Arc;

        use rocx_sandbox::SandboxedDocumentLoader;

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let custom_loader = Arc::new(SandboxedDocumentLoader::with_worker_exe(
            PathBuf::from("custom-sandbox-worker.exe"),
        ));
        session.set_sandbox_loader(Arc::clone(&custom_loader));
        assert!(Arc::ptr_eq(session.sandbox_loader(), &custom_loader));
    }

    #[test]
    fn open_bytes_with_policy_loads_builtin_formats_without_binding_source_path() {
        use rocx_contracts::CommandId;
        use rocx_sandbox::SandboxPolicy;

        use crate::CommandRequest;

        let mut source = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        source
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").expect("cmd"),
                serde_json::json!({ "text": "Android SAF payload" }),
            ))
            .expect("insert text");

        let docx_bytes = source.save_to_bytes(FormatId::Docx).expect("save docx bytes");
        let md_bytes = source
            .save_to_bytes(FormatId::Markdown)
            .expect("save md bytes");
        let odt_bytes = source.save_to_bytes(FormatId::Odt).expect("save odt bytes");
        let txt_bytes = source
            .export_to_bytes(FormatId::PlainText)
            .expect("export txt bytes");

        let mut target = EditorSession::new_blank(SessionConfig::default()).expect("target session");

        // .docx detected via magic bytes with display_name preserved and no source_path.
        target
            .open_bytes(&docx_bytes, Some("contract.docx"), None)
            .expect("open docx bytes");
        assert!(target.lifecycle().source_path.is_none());
        assert_eq!(target.lifecycle().display_name.as_deref(), Some("contract.docx"));
        assert_eq!(target.lifecycle().opened_format, FormatId::Docx);
        assert!(!target.lifecycle().lossy_source);
        assert!(!target.lifecycle().dirty);
        assert!(target.requires_save_as());

        // .md resolved from display_name extension when extension_hint is omitted.
        target
            .open_bytes_with_policy(
                &md_bytes,
                Some("notes.md"),
                None,
                &SandboxPolicy::standard(),
            )
            .expect("open md bytes");
        assert!(target.lifecycle().source_path.is_none());
        assert_eq!(target.lifecycle().display_name.as_deref(), Some("notes.md"));
        assert_eq!(target.lifecycle().opened_format, FormatId::Markdown);
        assert!(!target.lifecycle().lossy_source);

        // .odt detected via magic bytes with explicit extension_hint.
        target
            .open_bytes_with_policy(&odt_bytes, None, Some("odt"), &SandboxPolicy::standard())
            .expect("open odt bytes");
        assert!(target.lifecycle().source_path.is_none());
        assert!(target.lifecycle().display_name.is_none());
        assert_eq!(target.lifecycle().opened_format, FormatId::Odt);
        assert!(!target.lifecycle().lossy_source);

        // .txt detected via extension_hint is marked lossy.
        target
            .open_bytes_with_policy(
                &txt_bytes,
                Some("readme"),
                Some(".txt"),
                &SandboxPolicy::standard(),
            )
            .expect("open txt bytes");
        assert!(target.lifecycle().source_path.is_none());
        assert_eq!(target.lifecycle().display_name.as_deref(), Some("readme"));
        assert_eq!(target.lifecycle().opened_format, FormatId::PlainText);
        assert!(target.lifecycle().lossy_source);
    }

    #[test]
    fn open_bytes_with_policy_converts_dotx_and_supports_custom_format() {
        use std::sync::Arc;

        use rocx_io::{DocumentImporter, ImportResult, IoError};
        use rocx_sandbox::SandboxPolicy;

        struct CustomNoteImporter;
        impl DocumentImporter for CustomNoteImporter {
            fn format(&self) -> FormatId {
                FormatId::Custom(Arc::from("xnote"))
            }

            fn is_lossy(&self) -> bool {
                true
            }

            fn extensions(&self) -> &[&str] {
                &["xnote"]
            }

            fn import(&self, bytes: &[u8], _opts: &ImportOptions) -> Result<ImportResult, IoError> {
                let text = std::str::from_utf8(bytes)
                    .map_err(|e| IoError::InvalidInput(e.to_string()))?;
                let mut store = rocx_store::TreePackageStore::new(OoxmlPackage::new_blank());
                let p0 = store.body().index().paragraphs()[0];
                store
                    .transact_story(
                        StoryScope::Body,
                        &[TreeDocOp::InsertText {
                            paragraph_id: p0,
                            offset: 0,
                            text: text.to_owned(),
                        }],
                        TransactionOptions::default(),
                    )
                    .map_err(|e| IoError::InvalidInput(e.to_string()))?;
                Ok(ImportResult {
                    package: store.package().clone(),
                    format: self.format(),
                    warnings: Vec::new(),
                    lossy_source: true,
                })
            }
        }

        let dotx_bytes = OoxmlPackage::new_blank_template()
            .to_bytes()
            .expect("template bytes");
        let mut registry = FormatRegistry::with_builtin_codecs();
        registry.register_importer(Box::new(CustomNoteImporter));
        let mut target = EditorSession::new_blank(SessionConfig {
            format_registry: Some(Arc::new(registry)),
            ..SessionConfig::default()
        })
        .expect("target session");

        // .dotx template converts to untitled .docx document (clearing display_name).
        target
            .open_bytes_with_policy(
                &dotx_bytes,
                Some("Template.dotx"),
                None,
                &SandboxPolicy::standard(),
            )
            .expect("open dotx bytes");
        assert!(target.lifecycle().source_path.is_none());
        assert!(target.lifecycle().display_name.is_none());
        assert_eq!(target.lifecycle().opened_format, FormatId::Docx);
        assert!(!target.lifecycle().lossy_source);

        // Custom codec imports directly without worker spawn.
        target
            .open_bytes_with_policy(
                b"Custom note body",
                Some("memo.xnote"),
                None,
                &SandboxPolicy::standard(),
            )
            .expect("open custom bytes");
        assert!(target.lifecycle().source_path.is_none());
        assert_eq!(target.lifecycle().display_name.as_deref(), Some("memo.xnote"));
        assert_eq!(
            target.lifecycle().opened_format,
            FormatId::Custom(Arc::from("xnote"))
        );
        assert!(target.lifecycle().lossy_source);
    }

    #[test]
    fn open_bytes_with_policy_rejects_oversized_and_unrecognized_payloads() {
        use rocx_contracts::EngineError;
        use rocx_sandbox::SandboxPolicy;

        use crate::error::CommandError;

        let mut bounded = EditorSession::new_blank(SessionConfig {
            resource_limits: ResourceLimits {
                max_package_bytes: 32,
                ..ResourceLimits::DEFAULT
            },
            ..SessionConfig::default()
        })
        .expect("bounded session");

        let oversized = vec![b'a'; 33];
        let size_err = bounded
            .open_bytes_with_policy(
                &oversized,
                Some("too_big.txt"),
                None,
                &SandboxPolicy::standard(),
            )
            .expect_err("oversized payload must fail");
        assert!(matches!(
            size_err,
            CommandError::Engine(EngineError::ResourceLimitExceeded(_))
        ));

        let bad_err = bounded
            .open_bytes_with_policy(
                b"\x00\x01\x02\x03",
                Some("mystery.bin"),
                None,
                &SandboxPolicy::standard(),
            )
            .expect_err("unrecognized format must fail");
        assert!(matches!(bad_err, CommandError::BadRequest(_)));
    }

    #[test]
    fn save_to_bytes_clears_dirty_and_preserves_source_path() {
        use rocx_contracts::CommandId;

        use crate::CommandRequest;
        use crate::error::CommandError;

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").expect("cmd"),
                serde_json::json!({ "text": "Byte save body" }),
            ))
            .expect("insert text");
        assert!(session.lifecycle().dirty);
        assert!(session.lifecycle().source_path.is_none());

        let docx_bytes = session
            .save_to_bytes(FormatId::Docx)
            .expect("save_to_bytes docx");
        assert!(docx_bytes.starts_with(b"PK\x03\x04"));
        assert!(!session.lifecycle().dirty);
        assert_eq!(session.lifecycle().saved_revision, session.store().revision());
        assert!(session.lifecycle().source_path.is_none());

        // Non-editable format must be rejected.
        let non_editable = session
            .save_to_bytes(FormatId::Pdf)
            .expect_err("pdf is not editable for save_to_bytes");
        assert!(matches!(non_editable, CommandError::BadRequest(_)));

        // Lossy-sync save_to_bytes with equation clears dirty without setting source_path.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.equation").expect("cmd"),
                serde_json::json!({ "linearText": "x+y=z" }),
            ))
            .expect("insert equation");
        assert!(session.lifecycle().dirty);
        let odt_bytes = session
            .save_to_bytes(FormatId::Odt)
            .expect("save_to_bytes odt");
        assert!(odt_bytes.starts_with(b"PK\x03\x04"));
        assert!(!session.lifecycle().dirty);
        assert!(session.lifecycle().source_path.is_none());
    }

    #[test]
    fn export_to_bytes_supports_formats_and_enforces_policy_with_audit_events() {
        use std::sync::{Arc, Mutex};

        use rocx_contracts::{CommandId, EngineError};

        use crate::CommandRequest;
        use crate::error::CommandError;
        use crate::policy::{AuditEvent, AuditEventKind, AuditSink, SessionPolicy};

        struct RecordingSink(Mutex<Vec<AuditEvent>>);
        impl AuditSink for RecordingSink {
            fn record(&self, event: &AuditEvent) {
                self.0.lock().expect("lock sink").push(event.clone());
            }
        }

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").expect("cmd"),
                serde_json::json!({ "text": "Export byte stream test" }),
            ))
            .expect("insert text");
        assert!(session.lifecycle().dirty);

        let pdf_bytes = session
            .export_to_bytes(FormatId::Pdf)
            .expect("export pdf bytes");
        assert!(pdf_bytes.starts_with(b"%PDF-"));

        let docx_bytes = session
            .export_to_bytes(FormatId::Docx)
            .expect("export docx bytes");
        assert!(docx_bytes.starts_with(b"PK\x03\x04"));

        let md_bytes = session
            .export_to_bytes(FormatId::Markdown)
            .expect("export md bytes");
        assert!(
            std::str::from_utf8(&md_bytes)
                .expect("utf8 md")
                .contains("Export byte stream test")
        );

        let html_bytes = session
            .export_to_bytes(FormatId::Html)
            .expect("export html bytes");
        assert!(
            std::str::from_utf8(&html_bytes)
                .expect("utf8 html")
                .contains("Export byte stream test")
        );
        // Non-destructive export keeps dirty state unchanged.
        assert!(session.lifecycle().dirty);

        let sink = Arc::new(RecordingSink(Mutex::new(Vec::new())));
        session.set_audit_sink(Some(Arc::clone(&sink) as Arc<dyn AuditSink>));
        let mut policy = SessionPolicy {
            require_audit_logging: true,
            ..SessionPolicy::default()
        };
        policy.disabled_export_formats.insert("PDF".to_owned());
        session.set_policy(policy);

        let blocked = session
            .export_to_bytes(FormatId::Pdf)
            .expect_err("policy must block pdf export");
        assert!(matches!(
            blocked,
            CommandError::Engine(EngineError::SecurityViolation(_))
        ));

        let _ = session
            .export_to_bytes(FormatId::Html)
            .expect("unblocked html export succeeds");

        let events = sink.0.lock().expect("read sink");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, AuditEventKind::PolicyBlockedCommand);
        assert_eq!(events[0].detail, "pdf");
        assert_eq!(events[0].document_id, session.document_id().as_str());
        assert_eq!(events[1].kind, AuditEventKind::DocumentExported);
        assert_eq!(events[1].detail, "html");
        assert_eq!(events[1].document_id, session.document_id().as_str());
    }

    fn check_macro_template_session(
        dir: &std::path::Path,
        registry: &FormatRegistry,
        cfg: SessionConfig,
        vba_id: rocx_contracts::PartId,
        vba_bytes: Vec<u8>,
    ) {
        use rocx_store::{
            CONTENT_TYPE_VBA_PROJECT, PackageKind, REL_TYPE_VBA_PROJECT, TargetMode,
            add_relationship, ensure_raw_part, has_vba_macros,
        };
        let mut dotm_pkg = OoxmlPackage::new_blank_macro_template();
        let dotm_main = dotm_pkg.main_part_id().clone();
        ensure_raw_part(
            &mut dotm_pkg,
            vba_id.clone(),
            CONTENT_TYPE_VBA_PROJECT,
            vba_bytes.clone(),
        )
        .unwrap();
        let _ = add_relationship(
            &mut dotm_pkg,
            Some(&dotm_main),
            REL_TYPE_VBA_PROJECT,
            "vbaProject.bin",
            TargetMode::Internal,
        )
        .unwrap();
        let dotm_path = dir.join("macro_tpl.dotm");
        let dotm_bytes = dotm_pkg.to_bytes().unwrap();
        std::fs::write(&dotm_path, &dotm_bytes).unwrap();

        let dotm_new_doc = registry
            .import_with_auto_detect(&dotm_bytes, Some("dotm"), None, &ImportOptions::default())
            .unwrap();
        let tpl_session =
            EditorSession::from_import_result(dotm_new_doc, Some(dotm_path.clone()), cfg.clone())
                .unwrap();
        assert_eq!(tpl_session.lifecycle().opened_format, FormatId::Docx);
        assert_eq!(tpl_session.package().package_kind(), PackageKind::Document);
        assert!(!has_vba_macros(tpl_session.package()));
        assert!(tpl_session.requires_save_as());

        let dotm_edit = registry
            .import_with_auto_detect(
                &dotm_bytes,
                Some("dotm"),
                None,
                &ImportOptions {
                    template_open_mode: rocx_io::TemplateOpenMode::EditTemplate,
                    ..ImportOptions::default()
                },
            )
            .unwrap();
        let mut dotm_edit_session =
            EditorSession::from_import_result(dotm_edit, Some(dotm_path), cfg).unwrap();
        assert_eq!(dotm_edit_session.lifecycle().opened_format, FormatId::Dotm);
        assert_eq!(
            dotm_edit_session.package().package_kind(),
            PackageKind::MacroTemplate
        );
        assert!(!dotm_edit_session.requires_save_as());
        assert_eq!(
            dotm_edit_session.package().raw_part(&vba_id),
            Some(vba_bytes.as_slice())
        );

        let dotm_as_docx = dir.join("from_dotm.docx");
        let dotm_save_as_docx = dotm_edit_session
            .save_to_path_with_format_detailed(&dotm_as_docx, FormatId::Docx, true)
            .unwrap();
        assert_eq!(
            dotm_save_as_docx.stripped_categories,
            vec!["embeddedObjectsAndMacros".to_owned()]
        );
        assert_eq!(dotm_edit_session.lifecycle().opened_format, FormatId::Docx);
        assert_eq!(
            dotm_edit_session.package().package_kind(),
            PackageKind::Document
        );
        assert!(!has_vba_macros(dotm_edit_session.package()));
        assert!(
            super::inspect_save_loss_categories(&FormatId::Docx, dotm_edit_session.package())
                .is_empty()
        );
    }

    #[test]
    fn docm_and_dotm_session_lifecycle_preserves_inert_vba_and_strips_on_save_as_docx() {
        use std::sync::atomic::{AtomicU64, Ordering};

        use rocx_contracts::{ImportWarningKind, PartId};
        use rocx_store::{
            CONTENT_TYPE_VBA_PROJECT, PackageKind, REL_TYPE_VBA_PROJECT, TargetMode,
            add_relationship, ensure_raw_part, has_vba_macros,
        };

        use crate::PathSandbox;

        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rocx_docm_session_{}_{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let mut docm_pkg = OoxmlPackage::new_blank_macro_document();
        let main_id = docm_pkg.main_part_id().clone();
        let vba_id = PartId::new("word/vbaProject.bin").unwrap();
        let vba_bytes = b"\xD0\xCF\x11\xE0SESSION_VBA".to_vec();
        ensure_raw_part(
            &mut docm_pkg,
            vba_id.clone(),
            CONTENT_TYPE_VBA_PROJECT,
            vba_bytes.clone(),
        )
        .unwrap();
        let _ = add_relationship(
            &mut docm_pkg,
            Some(&main_id),
            REL_TYPE_VBA_PROJECT,
            "vbaProject.bin",
            TargetMode::Internal,
        )
        .unwrap();

        let docm_path = dir.join("macro_doc.docm");
        let docm_bytes = docm_pkg.to_bytes().unwrap();
        std::fs::write(&docm_path, &docm_bytes).unwrap();

        let registry = FormatRegistry::with_builtin_codecs();
        let cfg = SessionConfig {
            sandbox: PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]),
            ..SessionConfig::default()
        };
        let docm_import = registry
            .import_with_auto_detect(&docm_bytes, Some("docm"), None, &ImportOptions::default())
            .unwrap();
        let warnings = docm_import.warnings.clone();
        let mut session =
            EditorSession::from_import_result(docm_import, Some(docm_path.clone()), cfg.clone())
                .unwrap();
        assert_eq!(session.lifecycle().opened_format, FormatId::Docm);
        assert_eq!(session.package().package_kind(), PackageKind::MacroDocument);
        assert!(!session.requires_save_as());
        assert_eq!(session.package().raw_part(&vba_id), Some(vba_bytes.as_slice()));
        assert!(
            warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("inactive"))
        );

        let p0 = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Edited ".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert!(session.store().can_undo());

        let saved_docm = session.save_to_bytes(FormatId::Docm).unwrap();
        let (reopened_docm, _) =
            OoxmlPackage::from_bytes(&saved_docm, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(reopened_docm.package_kind(), PackageKind::MacroDocument);
        assert_eq!(reopened_docm.raw_part(&vba_id), Some(vba_bytes.as_slice()));

        let docx_path = dir.join("clean.docx");
        let save_as_docx = session
            .save_to_path_with_format_detailed(&docx_path, FormatId::Docx, true)
            .unwrap();
        assert_eq!(
            save_as_docx.stripped_categories,
            vec!["embeddedObjectsAndMacros".to_owned()]
        );
        // In-memory session and undo history must also reflect the macro-free .docx target.
        assert_eq!(session.lifecycle().opened_format, FormatId::Docx);
        assert_eq!(session.package().package_kind(), PackageKind::Document);
        assert!(!has_vba_macros(session.package()));
        assert!(super::inspect_save_loss_categories(&FormatId::Docx, session.package()).is_empty());
        assert!(session.store().can_undo());
        session.undo().expect("undo preserved across OOXML Save As");
        assert_eq!(session.package().package_kind(), PackageKind::Document);
        assert!(!has_vba_macros(session.package()));
        let saved_docx_bytes = std::fs::read(&docx_path).unwrap();
        let (reopened_docx, _) =
            OoxmlPackage::from_bytes(&saved_docx_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(reopened_docx.package_kind(), PackageKind::Document);
        assert!(!has_vba_macros(&reopened_docx));

        check_macro_template_session(&dir, &registry, cfg, vba_id, vba_bytes);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_security_providers_and_signature_invalidation_warning_and_stripping_work() {
        use std::sync::Arc;

        use rocx_contracts::{
            EngineError, OoxmlCryptoProvider, PartId, ProtectionPasswordTuple,
            ProtectionPasswordVerifier, SecretCredential, SecurityProviders,
        };

        use crate::{CommandError, PathSandbox};
        use rocx_store::{
            CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN, CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
            REL_TYPE_DIGITAL_SIGNATURE, REL_TYPE_DIGITAL_SIGNATURE_ORIGIN, TargetMode,
            add_relationship, ensure_part, ensure_raw_part,
        };

        struct MockSessionCrypto;
        const HDR: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, b'S', b'S'];
        impl OoxmlCryptoProvider for MockSessionCrypto {
            fn is_encrypted_container(&self, bytes: &[u8]) -> bool {
                bytes.starts_with(HDR)
            }

            fn decrypt_package(
                &self,
                bytes: &[u8],
                credential: &SecretCredential,
                _limits: &ResourceLimits,
            ) -> Result<Vec<u8>, EngineError> {
                let body = bytes
                    .strip_prefix(HDR)
                    .ok_or(EngineError::EncryptedDocumentUnsupported)?;
                if credential.as_str() != "sess-pw" {
                    return Err(EngineError::SecurityViolation("bad password".to_owned()));
                }
                Ok(body.iter().map(|b| b ^ 0x33).collect())
            }

            fn encrypt_package(
                &self,
                package_bytes: &[u8],
                _credential: &SecretCredential,
                _limits: &ResourceLimits,
            ) -> Result<Vec<u8>, EngineError> {
                let mut out = HDR.to_vec();
                out.extend(package_bytes.iter().map(|b| b ^ 0x33));
                Ok(out)
            }
        }

        struct MockSessionVerifier;
        impl ProtectionPasswordVerifier for MockSessionVerifier {
            fn verify_password(
                &self,
                _tuple: &ProtectionPasswordTuple,
                credential: &SecretCredential,
            ) -> Result<bool, EngineError> {
                Ok(credential.as_str() == "prot-ok")
            }

            fn generate_password(
                &self,
                _credential: &SecretCredential,
            ) -> Result<ProtectionPasswordTuple, EngineError> {
                Ok(ProtectionPasswordTuple::default())
            }
        }

        let dir = std::env::temp_dir().join(format!(
            "rocx-session-sec-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let mut signed = OoxmlPackage::new_blank();
        let origin_id = PartId::new("_xmlsignatures/origin.sigs").unwrap();
        let sig_id = PartId::new("_xmlsignatures/sig1.xml").unwrap();
        ensure_raw_part(
            &mut signed,
            origin_id.clone(),
            CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN,
            Vec::new(),
        )
        .unwrap();
        let raw_xml = rocx_store::read_xml_bounded(
            br#"<?xml version="1.0" encoding="UTF-8"?><Signature xmlns="http://www.w3.org/2000/09/xmldsig#"/>"#,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
        let mut wc = rocx_store::WarningCollector::new(8);
        let sig_part = rocx_store::build_ooxml_part(
            sig_id,
            CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
            &raw_xml,
            &mut wc,
        )
        .unwrap();
        ensure_part(&mut signed, sig_part).unwrap();
        let _ = add_relationship(
            &mut signed,
            None,
            REL_TYPE_DIGITAL_SIGNATURE_ORIGIN,
            "_xmlsignatures/origin.sigs",
            TargetMode::Internal,
        )
        .unwrap();
        let _ = add_relationship(
            &mut signed,
            Some(&origin_id),
            REL_TYPE_DIGITAL_SIGNATURE,
            "sig1.xml",
            TargetMode::Internal,
        )
        .unwrap();

        let mut session = EditorSession::from_package(
            signed,
            None,
            SessionConfig {
                sandbox: PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]),
                ..SessionConfig::default()
            },
        )
        .unwrap();
        assert!(session.has_digital_signatures());
        assert_eq!(session.list_digital_signature_parts().len(), 3);
        assert!(!session.will_save_invalidate_signatures());
        assert!(session.signature_invalidation_warning().is_none());
        assert!(session.last_signature_warning().is_none());

        // Edit the signed document -> warns before saving.
        let p0 = session.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Modified".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert!(session.will_save_invalidate_signatures());
        assert!(
            session
                .signature_invalidation_warning()
                .is_some_and(|w| w.contains("invalidate existing digital signatures"))
        );

        // Save without stripping -> emits last_signature_warning.
        let _saved_bytes = session.save_to_bytes(FormatId::Docx).unwrap();
        assert!(
            session
                .last_signature_warning()
                .is_some_and(|w| w.contains("invalid"))
        );

        // Make dirty again and Save As stripping signatures -> clean output without signatures or warning.
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Again ".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let stripped_path = dir.join("stripped.docx");
        let written = session
            .save_to_path_stripping_signatures(&stripped_path)
            .unwrap();
        assert!(session.last_signature_warning().is_none());
        assert!(!session.has_digital_signatures());
        assert!(session.list_digital_signature_parts().is_empty());
        assert!(!session.will_save_invalidate_signatures());
        let written_bytes = std::fs::read(&written).unwrap();
        let (reopened, _) =
            OoxmlPackage::from_bytes(&written_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(!reopened.has_digital_signatures());

        // Subsequent edit + regular save on the stripped bound file stays unsigned with no false warning.
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Clean ".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert!(!session.will_save_invalidate_signatures());
        let resaved = session.save_to_path(&stripped_path).unwrap();
        assert!(session.last_signature_warning().is_none());
        let resaved_bytes = std::fs::read(&resaved).unwrap();
        let (reopened_clean, _) =
            OoxmlPackage::from_bytes(&resaved_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(!reopened_clean.has_digital_signatures());

        // Pro provider wiring on EditorSession (encrypted open + protection verifier).
        let pro_providers = SecurityProviders::community()
            .with_crypto(Arc::new(MockSessionCrypto))
            .with_password_verifier(Arc::new(MockSessionVerifier));
        session.set_security_providers(pro_providers);
        let enc_payload = MockSessionCrypto
            .encrypt_package(
                &OoxmlPackage::new_blank().to_bytes().unwrap(),
                &SecretCredential::new("sess-pw"),
                &ResourceLimits::DEFAULT,
            )
            .unwrap();
        // Missing password fails closed before invoking sandbox worker.
        let missing_pw_err = session
            .open_bytes_with_password(&enc_payload, Some("enc.docx"), Some("docx"), None)
            .expect_err("missing password must fail");
        assert!(matches!(
            missing_pw_err,
            CommandError::Engine(EngineError::SecurityViolation(_))
        ));

        // Verify document protection password delegation through EditorSession.
        let mut prot_pkg = OoxmlPackage::new_blank();
        let settings_str = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><w:settings xmlns:w="{}"><w:documentProtection w:edit="readOnly" w:enforcement="1" w:hashValue="aGFzaA==" w:saltValue="c2FsdA=="/></w:settings>"#,
            rocx_store::WML_NS
        );
        let settings_xml =
            rocx_store::read_xml_bounded(settings_str.as_bytes(), &ResourceLimits::DEFAULT)
                .unwrap();
        let mut s_wc = rocx_store::WarningCollector::new(8);
        let settings_part = rocx_store::build_ooxml_part(
            PartId::new("word/settings.xml").unwrap(),
            rocx_store::CONTENT_TYPE_SETTINGS,
            &settings_xml,
            &mut s_wc,
        )
        .unwrap();
        rocx_store::ensure_part(&mut prot_pkg, settings_part).unwrap();
        let mut prot_session = EditorSession::from_package(
            prot_pkg,
            None,
            SessionConfig {
                security_providers: Some(
                    SecurityProviders::community()
                        .with_password_verifier(Arc::new(MockSessionVerifier)),
                ),
                ..SessionConfig::default()
            },
        )
        .unwrap();
        assert!(
            prot_session
                .verify_protection_password(&SecretCredential::new("prot-ok"))
                .unwrap()
        );
        assert!(
            !prot_session
                .verify_protection_password(&SecretCredential::new("wrong"))
                .unwrap()
        );
        prot_session.set_security_providers(SecurityProviders::community());
        assert!(
            !prot_session
                .verify_protection_password(&SecretCredential::new("prot-ok"))
                .unwrap()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_signature_line_sdt_command_delegates_to_signature_provider() {
        use std::sync::Arc;

        use rocx_contracts::{
            CommandId, EngineError, OoxmlSignatureProvider, OoxmlSignatureSummary,
            OoxmlSigningRequest, SecretCredential, SecurityProviders,
        };
        use rocx_store::{
            StoreRejection,
            ops::{find_element_in_part, sdt::is_signature_sdt},
        };
        use serde_json::json;

        use crate::CommandError;
        use crate::commands::{CommandRequest, builtin_registry};

        struct AllowSigProvider;
        impl OoxmlSignatureProvider for AllowSigProvider {
            fn inspect_signatures(
                &self,
                _package_bytes: &[u8],
                _limits: &ResourceLimits,
            ) -> Result<OoxmlSignatureSummary, EngineError> {
                Ok(OoxmlSignatureSummary::default())
            }

            fn verify_signatures(
                &self,
                _package_bytes: &[u8],
                _limits: &ResourceLimits,
            ) -> Result<OoxmlSignatureSummary, EngineError> {
                Ok(OoxmlSignatureSummary::default())
            }

            fn sign_package(
                &self,
                package_bytes: &[u8],
                _request: &OoxmlSigningRequest,
                _credential: Option<&SecretCredential>,
                _limits: &ResourceLimits,
            ) -> Result<Vec<u8>, EngineError> {
                Ok(package_bytes.to_vec())
            }

            fn authorize_signature_line_sdt(&self) -> Result<(), EngineError> {
                Ok(())
            }
        }

        let reg = builtin_registry();
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

        // Community rejects Signature Line SDT insertion at command boundary.
        let comm_err = reg
            .execute(
                &mut session,
                CommandRequest::new(
                    CommandId::new("insert.contentControl").unwrap(),
                    json!({
                        "kind": "signatureLine",
                        "inline": false,
                        "alias": "Sig1"
                    }),
                ),
            )
            .expect_err("community must reject signatureLine command");
        assert!(matches!(
            comm_err,
            CommandError::Rejected(StoreRejection::InvalidOperation(ref m))
                if m == "digital signature content controls are not supported"
        ));

        // Attaching Pro OoxmlSignatureProvider enables full lifecycle via EditorSession + CommandRegistry.
        session.set_security_providers(
            SecurityProviders::community().with_signature(Arc::new(AllowSigProvider)),
        );
        let insert_out = reg
            .execute(
                &mut session,
                CommandRequest::new(
                    CommandId::new("insert.contentControl").unwrap(),
                    json!({
                        "kind": "signatureLine",
                        "inline": false,
                        "alias": "Signer"
                    }),
                ),
            )
            .expect("pro must authorize signatureLine insertion");
        let sdt_id_u64 = insert_out.data["sdtId"].as_u64().expect("sdtId");
        let sdt_id = rocx_contracts::NodeId(sdt_id_u64);
        let sdt_el = find_element_in_part(session.package().main_part(), sdt_id).unwrap();
        assert!(is_signature_sdt(sdt_el));

        // form.toggleCheckbox on a signature SDT in Pro rejects as non-checkbox (not NodeNotFound).
        let toggle_pro_err = reg
            .execute(
                &mut session,
                CommandRequest::new(
                    CommandId::new("form.toggleCheckbox").unwrap(),
                    json!({ "sdtId": sdt_id_u64 }),
                ),
            )
            .expect_err("toggleCheckbox on signature SDT must reject");
        assert!(matches!(
            toggle_pro_err,
            CommandError::Rejected(StoreRejection::InvalidOperation(ref m))
                if m == "form.toggleCheckbox target must be a checkbox content control"
        ));

        // Property update and removal succeed via EditorSession when Pro provider is attached.
        reg.execute(
            &mut session,
            CommandRequest::new(
                CommandId::new("form.setProperties").unwrap(),
                json!({
                    "sdtId": sdt_id_u64,
                    "alias": "Updated Signer"
                }),
            ),
        )
        .expect("pro must authorize signature SDT property update");

        // Switching back to Community blocks toggleCheckbox and removal of existing signature SDT.
        session.set_security_providers(SecurityProviders::community());
        let toggle_comm_err = reg
            .execute(
                &mut session,
                CommandRequest::new(
                    CommandId::new("form.toggleCheckbox").unwrap(),
                    json!({ "sdtId": sdt_id_u64 }),
                ),
            )
            .expect_err("community must reject signature SDT in toggleCheckbox");
        assert!(matches!(
            toggle_comm_err,
            CommandError::Rejected(StoreRejection::InvalidOperation(ref m))
                if m == "digital signature content controls are not supported"
        ));
        let remove_comm_err = reg
            .execute(
                &mut session,
                CommandRequest::new(
                    CommandId::new("form.removeControl").unwrap(),
                    json!({ "sdtId": sdt_id_u64, "keepContent": false }),
                ),
            )
            .expect_err("community must reject signature SDT removal");
        assert!(matches!(
            remove_comm_err,
            CommandError::Rejected(StoreRejection::InvalidOperation(ref m))
                if m == "digital signature content controls are not supported"
        ));

        // Re-attaching Pro provider via security_providers_mut() also syncs and allows removal.
        session.security_providers_mut().signature = Arc::new(AllowSigProvider);
        reg.execute(
            &mut session,
            CommandRequest::new(
                CommandId::new("form.removeControl").unwrap(),
                json!({ "sdtId": sdt_id_u64, "keepContent": false }),
            ),
        )
        .expect("pro must authorize signature SDT removal");
        assert!(find_element_in_part(session.package().main_part(), sdt_id).is_none());
    }
}
