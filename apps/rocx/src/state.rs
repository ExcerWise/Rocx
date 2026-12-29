//! Desktop window state, active panels, modal dialog selectors, and dirty-close guards.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rocx_commands::{
    ChromeMode, CommandRequest, EditorSession, MarkdownLossCategory, OdtLossCategory,
    QAT_CUSTOMIZABLE_SLOTS, sanitize_qat_slots,
};
use rocx_contracts::{
    CommandId, DocumentViewMode, EditorMode, GridConfig, NodeId, PageSpreadMode, PaneDockSide,
    SplitViewMode, UiScale, UiThemePreference, WordCountMethod,
};
use rocx_i18n::catalog;
use rocx_layout::HighlightColor;
use rocx_recovery::{DocumentId, RecoveryHandle};
use rocx_sandbox::{RetryTier, SandboxFailureKind};
use rocx_store::{StoryScope, TemplateUpdateOutcome};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::document_library::DocumentLibraryState;
use crate::feature_groups::{FeatureGroup, FeatureVisibility};
use crate::measurement::MeasurementSystem;
use crate::profile::{DesktopSettings, ProfileError, ProfilePaths, default_qat_slots};
use crate::recovery_bridge::{PendingRecoveryDraft, clear_active_recovery_on_discard};
use crate::ui::outline_view::OutlineViewState;
use crate::ui::print_preview::PrintPreviewWorkspaceState;
use crate::ui::side_panes::{
    DetachedPaneState, DetachedWindowBounds, PaneDockLayout, close_detached, close_dock,
    close_panel_in_layout, default_dock_for_panel, detach_panel_with_bounds, move_panel_to_dock,
    open_panel_in_dock, open_panel_preserving_existing_slot, redock_panel, redock_panel_to,
    toggle_panel_in_dock,
};
use crate::ui::start_screen::StartScreenState;
use crate::ui::toolbar_layout::{
    ToolbarLayouts, candidate_toolbar_slots, is_known_toolbar_id,
    reconcile_loaded_qat_and_toolbar_layouts, reorder_toolbar_slot as reorder_slot_vec,
    resolve_toolbar_slots, sanitize_toolbar_layouts, sync_qat_into_toolbar_layouts,
    toggle_toolbar_slot as toggle_slot_vec,
};
use rocx_contracts::PrintPreviewGrid;

/// Active side panel docked beside the document canvas (`<= 4` bytes).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ActivePanel {
    /// Document outline / heading navigation pane.
    Navigation = 1,
    /// Document styles gallery & management pane.
    Styles = 2,
    /// Style cascade inspector pane.
    StyleInspector = 3,
    /// Threaded comments review pane.
    Comments = 4,
    /// Tracked changes reviewing pane.
    Reviewing = 5,
    /// Local profile version history pane.
    VersionHistory = 6,
    /// Selected image settings pane.
    ImageSettings = 7,
    /// Contextual table settings pane when caret/selection is inside a table.
    TableSettings = 8,
    /// Generic edition-supplied side panel (e.g., Smart Document Assembly).
    EditionSidePanel = 9,
    /// Direct Zotero Reference Manager library & document citations pane.
    Zotero = 10,
    /// Document redaction & sanitized PDF export pane.
    Redaction = 11,
    /// No side panel open (also absorbs unknown/edition-specific variants from shared `settings.json`).
    #[default]
    #[serde(other)]
    None = 0,
}

/// Active modal dialog owned by the desktop window.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ActiveDialog {
    /// No modal dialog open.
    #[default]
    None = 0,
    Font = 1,
    Paragraph = 2,
    Tabs = 3,
    BordersAndShading = 4,
    PageSetup = 5,
    TableProperties = 6,
    SplitCell = 7,
    ImageProperties = 8,
    ImageCrop = 9,
    ImageResize = 10,
    Hyperlink = 11,
    Bookmark = 12,
    Equation = 13,
    Watermark = 14,
    FindReplace {
        replace: bool,
    } = 15,
    WordCount = 16,
    NewStyle = 17,
    ModifyStyle = 18,
    ManageStyles = 19,
    TableStyle = 20,
    Spelling = 21,
    Language = 22,
    Print = 23,
    About = 24,
    RecoveryPrompt = 25,
    UnsavedChangesPrompt = 26,
    CompareDocuments = 27,
    SaveNamedVersion = 28,
    MarkdownSaveLossPrompt = 29,
    OdtSaveLossPrompt = 30,
    PasteSpecial = 31,
    PageBorders = 32,
    ProtectDocument = 33,
    Settings = 34,
    InsertSymbol = 35,
    GoTo = 36,
    DocumentProperties = 37,
    InsertTable = 38,
    DropCap = 39,
    LineNumbers = 40,
    TableFormula = 41,
    TableSort = 42,
    ConvertTextTable {
        table_to_text: bool,
    } = 43,
    MultilevelList = 44,
    Caption = 45,
    TableOfFigures = 46,
    CrossReference = 47,
    MarkIndexEntry = 48,
    InsertIndex = 49,
    ManageSources = 50,
    InsertCitation = 51,
    MasterDocument = 52,
    MarkTocEntry = 53,
    CompressImage = 54,
    InsertShape = 55,
    ShapeProperties = 56,
    ShapeResize = 57,
    SmartArt = 58,
    InsertBarcode = 59,
    InsertMediaOle = 60,
    ContentControl = 61,
    Thesaurus = 62,
    Hyphenation = 63,
    MergeDocuments = 64,
    PrivacyInspector = 65,
    ExportRedactedPdf = 66,
    ExportLossPrompt = 67,
    ColorPicker = 68,
    BatchExport = 69,
    ImportNotices = 70,
    FontViewer = 71,
    Compliance = 72,
    ComplianceCorrect = 73,
    OnboardingWizard = 74,
    ConvertToMasterPrompt = 75,
    ConvertToMasterDocument = 76,
    MultiOpenPrompt = 77,
    MasterApplyTemplate = 78,
    EditionAction = 79,
    LanguagesOverview = 80,
    UpdateCheck = 81,
    MailMerge = 82,
    LibraryBatchRename = 83,
    RenameWorkspace = 84,
    ZoteroCitation = 85,
    ZoteroPrefs = 86,
    ZoteroUnlinkConfirm = 87,
}

/// Pending save/save-as/template operation paused while displaying multi-language warning overview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanguageSaveMode {
    DirectSave,
    SaveAs { path: PathBuf, as_template: bool },
}

/// State backing save-triggered [`ActiveDialog::LanguagesOverview`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingLanguageSave {
    pub mode: LanguageSaveMode,
    pub target_display_name: String,
}

/// Pending save/export operation paused while awaiting confirmation to strip unsupported Markdown formatting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownSaveMode {
    DirectSave,
    SaveAs { path: PathBuf },
    Export { path: PathBuf },
}

/// State backing [`ActiveDialog::MarkdownSaveLossPrompt`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingMarkdownSave {
    pub mode: MarkdownSaveMode,
    pub target_display_name: String,
    pub categories: Vec<MarkdownLossCategory>,
}

/// Pending save/export operation paused while awaiting confirmation to strip unsupported ODT features.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OdtSaveMode {
    DirectSave,
    SaveAs { path: PathBuf },
    Export { path: PathBuf },
}

/// State backing [`ActiveDialog::OdtSaveLossPrompt`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingOdtSave {
    pub mode: OdtSaveMode,
    pub categories: Vec<OdtLossCategory>,
    pub target_display_name: String,
}

/// Operation mode for a staged [`PendingExportLoss`] confirmation prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportLossMode {
    DirectSave,
    SaveAs,
    #[default]
    Export,
}

/// Staged non-DOCX export or lossy save waiting on user confirmation when features will be simplified or lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingExportLoss {
    pub path: PathBuf,
    pub format: String,
    pub format_label: String,
    pub i18n_keys: Vec<String>,
    pub target_display_name: String,
    pub mode: ExportLossMode,
}

/// User-recoverable sandbox document open failure awaiting a retry or dismissal action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSandboxRetry {
    /// Resolved path of the document that failed to load in the OS sandbox.
    pub path: PathBuf,
    /// Structured root-cause failure category from the sandbox supervisor.
    pub kind: SandboxFailureKind,
    /// Human-readable error detail returned by the supervisor.
    pub detail: String,
    /// Resource limit tier active on the failed attempt.
    pub last_tier: RetryTier,
    /// Whether embedded media/SVG/font decoding was skipped on the failed attempt.
    pub skip_embedded_media: bool,
}

/// Deferred document-switching or close operation waiting on the Unsaved Changes prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingLifecycleAction {
    CloseWindow,
    NewBlankDocument,
    OpenDocument { path: Option<PathBuf> },
    OpenAsCopy { path: PathBuf },
    NewFromTemplate { path: Option<PathBuf> },
    CreateMasterDocument { paths: Vec<PathBuf> },
    ShowStartScreen,
    LaunchDownloadedUpdate { installer_path: PathBuf },
}

/// Active right-hand section displayed inside the File Backstage view (`<= 1` byte).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BackstageSection {
    /// Default Backstage overview showing templates and recent documents.
    #[default]
    Overview = 0,
    /// Dedicated Export section grouping single-format, batch, and edition exports.
    Export = 1,
}

/// Active pane receiving keyboard/scroll focus in Word-style Split View (`<= 1` byte).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SplitPaneFocus {
    /// Primary split document pane (top in Top/Bottom split, left in Side-by-Side split).
    #[default]
    Top = 0,
    /// Secondary split document pane (bottom in Top/Bottom split, right in Side-by-Side split).
    Bottom = 1,
}

impl SplitPaneFocus {
    /// Returns `true` when this focus refers to the secondary split pane (`Bottom` / right).
    #[must_use]
    pub const fn is_secondary(self) -> bool {
        matches!(self, Self::Bottom)
    }
}

/// Caret/selection location signature used to trigger caret-driven toolbar color overrides
/// only when the user moves the caret or changes the selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaretColorSignature {
    pub doc_id: DocumentId,
    pub story: StoryScope,
    pub anchor_paragraph_id: NodeId,
    pub anchor_utf16_offset: u32,
    pub focus_paragraph_id: NodeId,
    pub focus_utf16_offset: u32,
    pub is_collapsed: bool,
}

/// Ephemeral (non-persisted) session state tracking visual selection feedback and
/// last-chosen payload for toolbar color split/dropdown buttons.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolbarColorFeedback {
    slots: BTreeMap<&'static str, Option<u32>>,
    last_selection_payload: BTreeMap<&'static str, Value>,
    last_caret_signature: Option<CaretColorSignature>,
}

impl ToolbarColorFeedback {
    /// Returns `true` when `slot_id` participates in toolbar color feedback tracking.
    #[must_use]
    pub fn is_color_slot(slot_id: &str) -> bool {
        matches!(
            slot_id,
            "text.color"
                | "text.highlight"
                | "paragraph.shading"
                | "table.cellFill"
                | "shape.fillColor"
                | "shape.outlineColor"
                | "design.pageColor"
        )
    }

    /// Returns the currently displayed RGB (`0xRRGGBB`) feedback fill for `slot_id`, if any.
    #[must_use]
    pub fn active_color(&self, slot_id: &str) -> Option<u32> {
        self.slots.get(slot_id).copied().flatten()
    }

    /// Returns the last user-selected wire payload for `slot_id` during this session.
    #[must_use]
    pub fn last_payload(&self, slot_id: &str) -> Option<&Value> {
        self.last_selection_payload.get(slot_id)
    }

    /// Records a user color selection (swatch click, `"More Colors..."`, or slot activation).
    pub fn record_user_pick(&mut self, slot_id: &'static str, value: &Value) {
        if !Self::is_color_slot(slot_id) {
            return;
        }
        let rgb = parse_color_param_to_rgb(slot_id, value);
        self.slots.insert(slot_id, rgb);
        if rgb.is_some() {
            self.last_selection_payload.insert(slot_id, value.clone());
        } else {
            self.last_selection_payload.remove(slot_id);
        }
    }

    /// Updates caret-driven slots (`text.color`, `text.highlight`, `paragraph.shading`)
    /// only when `signature` differs from the previously observed caret/selection location.
    pub fn sync_from_caret(
        &mut self,
        signature: CaretColorSignature,
        text_color: Option<u32>,
        highlight_color: Option<u32>,
        shading_color: Option<u32>,
    ) {
        if self.last_caret_signature.as_ref() == Some(&signature) {
            return;
        }
        self.last_caret_signature = Some(signature);
        self.slots.insert("text.color", text_color);
        self.slots.insert("text.highlight", highlight_color);
        self.slots.insert("paragraph.shading", shading_color);
    }

    /// Clears all ephemeral feedback (on document switch or new document).
    pub fn clear(&mut self) {
        self.slots.clear();
        self.last_selection_payload.clear();
        self.last_caret_signature = None;
    }
}

/// Converts a [`HighlightColor`] token into a 24-bit RGB (`0xRRGGBB`) value.
#[must_use]
pub const fn highlight_color_to_rgb(color: HighlightColor) -> Option<u32> {
    match color.to_rgb() {
        Some(c) => Some(((c.r as u32) << 16) | ((c.g as u32) << 8) | (c.b as u32)),
        None => None,
    }
}

/// Converts a WML `ST_HighlightColor` string into a 24-bit RGB (`0xRRGGBB`) value.
#[must_use]
pub fn highlight_name_to_rgb(name: &str) -> Option<u32> {
    match name.trim().to_ascii_lowercase().as_str() {
        "none" | "clear" | "auto" | "" => None,
        "black" => Some(0x000000),
        "blue" => Some(0x0000FF),
        "cyan" => Some(0x00FFFF),
        "green" => Some(0x00FF00),
        "magenta" => Some(0xFF00FF),
        "red" => Some(0xFF0000),
        "yellow" => Some(0xFFFF00),
        "white" => Some(0xFFFFFF),
        "darkblue" => Some(0x000080),
        "darkcyan" => Some(0x008080),
        "darkgreen" => Some(0x008000),
        "darkmagenta" => Some(0x800080),
        "darkred" => Some(0x800000),
        "darkyellow" => Some(0x808000),
        "darkgray" | "darkgrey" => Some(0x808080),
        "lightgray" | "lightgrey" => Some(0xD3D3D3),
        _ => rgb_hex_str_to_u24(name),
    }
}

/// Parses a `#RRGGBB` / `RRGGBB` string into 24-bit RGB, returning `None` for `"auto"`, `"none"`, `"clear"`, or invalid inputs.
#[must_use]
pub fn rgb_hex_str_to_u24(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("clear")
    {
        return None;
    }
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// Extracts a 24-bit RGB color from a slot activation payload, returning `None` for clear/auto/none.
#[must_use]
pub fn parse_color_param_to_rgb(slot_id: &str, value: &Value) -> Option<u32> {
    let raw_str = match value {
        Value::String(s) => Some(s.as_str()),
        Value::Object(map) => ["color", "fill", "fillHex", "strokeHex", "val"]
            .into_iter()
            .find_map(|k| map.get(k).and_then(Value::as_str)),
        _ => None,
    }?;
    if slot_id == "text.highlight" {
        highlight_name_to_rgb(raw_str)
    } else {
        rgb_hex_str_to_u24(raw_str)
    }
}

/// Computes a contrast-aware foreground (`#111827` on light backgrounds, `#FFFFFF` on dark)
/// using WCAG 2.1 relative luminance.
#[must_use]
pub fn contrast_foreground_for_rgb(rgb_u24: u32) -> gpui_kit::Hsla {
    let srgb_to_linear = |channel: u8| -> f64 {
        let c = f64::from(channel) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let r = srgb_to_linear(((rgb_u24 >> 16) & 0xFF) as u8);
    let g = srgb_to_linear(((rgb_u24 >> 8) & 0xFF) as u8);
    let b = srgb_to_linear((rgb_u24 & 0xFF) as u8);
    let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let contrast_white = 1.05 / (luminance + 0.05);
    let contrast_dark = (luminance + 0.05) / (0.009_134 + 0.05);
    if contrast_dark >= contrast_white {
        gpui_kit::rgb(0x111827).into()
    } else {
        gpui_kit::rgb(0xFFFFFF).into()
    }
}

/// Semantic severity for [`DesktopChromeState::last_status_banner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusBannerKind {
    /// Failure, rejected operation, or validation error (red).
    #[default]
    Error,
    /// Non-fatal warning, disabled-action notice, or partial completion (orange).
    Warning,
    /// Completed operation or positive confirmation (green).
    Success,
}

/// UI chrome toggle and panel state synchronized with `DesktopSettings` and `EditorSession`.
#[derive(Debug, Clone, PartialEq)]
pub struct DesktopChromeState {
    pub chrome_mode: ChromeMode,
    pub view_mode: DocumentViewMode,
    pub previous_non_outline_view: DocumentViewMode,
    pub pre_read_view_mode: DocumentViewMode,
    pub page_spread_mode: PageSpreadMode,
    pub hide_whitespace: bool,
    pub ui_theme_preference: UiThemePreference,
    pub dark_canvas: bool,
    pub show_gridlines: bool,
    pub snap_to_grid: bool,
    pub show_baseline_grid: bool,
    pub show_boundaries: bool,
    pub grid_config: GridConfig,
    pub ui_scale: UiScale,
    pub show_style_spotlight: bool,
    pub show_language_tags: bool,
    pub ribbon_collapsed: bool,
    pub ribbon_flyout_tab: Option<&'static str>,
    pub qat_slots: Vec<String>,
    pub full_screen: bool,
    pub split_view: bool,
    pub split_view_mode: SplitViewMode,
    pub active_split_pane: SplitPaneFocus,
    pub split_ratio: f32,
    pub outline_view: OutlineViewState,
    pub print_preview: PrintPreviewWorkspaceState,
    pub active_ribbon_tab: &'static str,
    pub backstage_open: bool,
    pub backstage_section: BackstageSection,
    pub start_screen: StartScreenState,
    pub document_library: DocumentLibraryState,
    pub pane_layout: PaneDockLayout,
    pub last_detached_bounds: Option<DetachedWindowBounds>,
    pub active_panel: ActivePanel,
    pub active_dialog: ActiveDialog,
    pub show_ruler: bool,
    pub show_paragraph_marks: bool,
    pub show_classic_standard_toolbar: bool,
    pub show_classic_formatting_toolbar: bool,
    pub show_classic_reviewing_toolbar: bool,
    pub show_classic_redaction_toolbar: bool,
    pub classic_toolbar_rows: Vec<Vec<String>>,
    pub toolbar_layouts: ToolbarLayouts,
    pub last_status_banner: Option<String>,
    pub last_status_banner_kind: StatusBannerKind,
    pub pending_recovery_drafts: Vec<PendingRecoveryDraft>,
    pub control_badge: Option<String>,
    pub image_crop_mode: bool,
    pub redaction_area_draw_mode: bool,
    pub show_redaction_preview: bool,
    pub feature_visibility: FeatureVisibility,
    pub updates_enabled: bool,
    pub toolbar_color_feedback: ToolbarColorFeedback,
    pub active_border_style: &'static str,
}

impl DesktopChromeState {
    /// Initializes desktop chrome state from persisted user settings.
    #[must_use]
    pub fn from_settings(settings: &DesktopSettings) -> Self {
        let mut clean_settings = settings.clone();
        clean_settings.sanitize_pane_fields();

        let has_explicit_dock = clean_settings.left_panel != ActivePanel::None
            || clean_settings.right_panel != ActivePanel::None
            || clean_settings.detached_panel != ActivePanel::None;

        let detached =
            (clean_settings.detached_panel != ActivePanel::None).then(|| DetachedPaneState {
                panel: clean_settings.detached_panel,
                bounds: clean_settings
                    .detached_bounds
                    .unwrap_or_default()
                    .sanitized(),
                previous_dock: clean_settings.detached_previous_dock,
            });
        let pane_layout = if has_explicit_dock {
            PaneDockLayout {
                left: clean_settings.left_panel,
                right: clean_settings.right_panel,
                left_width_px: clean_settings.left_panel_width_px,
                right_width_px: clean_settings.right_panel_width_px,
                detached,
            }
            .sanitized()
        } else {
            let legacy_right = if clean_settings.show_style_inspector {
                ActivePanel::StyleInspector
            } else if clean_settings.show_styles_pane {
                ActivePanel::Styles
            } else {
                ActivePanel::None
            };
            let legacy_left = if clean_settings.show_navigation_pane {
                ActivePanel::Navigation
            } else {
                ActivePanel::None
            };
            PaneDockLayout {
                left: legacy_left,
                right: legacy_right,
                left_width_px: clean_settings.left_panel_width_px,
                right_width_px: clean_settings.right_panel_width_px,
                detached: None,
            }
            .sanitized()
        };
        let active_panel = pane_layout.primary_active_panel();
        let previous_non_outline_view = if matches!(
            settings.view_mode,
            DocumentViewMode::Outline | DocumentViewMode::PrintPreview | DocumentViewMode::ReadMode
        ) {
            DocumentViewMode::PrintLayout
        } else {
            settings.view_mode
        };
        let pre_read_view_mode = if matches!(
            settings.view_mode,
            DocumentViewMode::ReadMode | DocumentViewMode::PrintPreview
        ) {
            DocumentViewMode::PrintLayout
        } else {
            settings.view_mode
        };
        let mut qat_slots = settings.qat_slots.clone();
        let mut toolbar_layouts = settings.toolbar_layouts.clone();
        reconcile_loaded_qat_and_toolbar_layouts(&mut qat_slots, &mut toolbar_layouts);
        Self {
            chrome_mode: settings.chrome_mode,
            view_mode: settings.view_mode,
            previous_non_outline_view,
            pre_read_view_mode,
            page_spread_mode: settings.page_spread_mode,
            hide_whitespace: settings.hide_whitespace,
            ui_theme_preference: settings.ui_theme_preference,
            dark_canvas: settings.dark_canvas,
            show_gridlines: settings.show_gridlines,
            snap_to_grid: settings.snap_to_grid,
            show_baseline_grid: settings.show_baseline_grid,
            show_boundaries: settings.show_boundaries,
            grid_config: settings.grid_config.sanitized(),
            ui_scale: settings.ui_scale.sanitized(),
            show_style_spotlight: settings.show_style_spotlight,
            show_language_tags: settings.show_language_tags,
            ribbon_collapsed: settings.ribbon_collapsed,
            ribbon_flyout_tab: None,
            qat_slots,
            full_screen: false,
            split_view: false,
            split_view_mode: SplitViewMode::None,
            active_split_pane: SplitPaneFocus::Top,
            split_ratio: 0.50,
            outline_view: OutlineViewState::default(),
            print_preview: PrintPreviewWorkspaceState {
                previous_view_mode: pre_read_view_mode,
                ..PrintPreviewWorkspaceState::default()
            },
            active_ribbon_tab: "home",
            backstage_open: false,
            backstage_section: BackstageSection::Overview,
            start_screen: StartScreenState::default(),
            document_library: DocumentLibraryState::default(),
            pane_layout,
            last_detached_bounds: clean_settings.detached_bounds,
            active_panel,
            active_dialog: ActiveDialog::None,
            show_ruler: settings.show_ruler,
            show_paragraph_marks: settings.show_paragraph_marks,
            show_classic_standard_toolbar: settings.show_classic_standard_toolbar,
            show_classic_formatting_toolbar: settings.show_classic_formatting_toolbar,
            show_classic_reviewing_toolbar: settings.show_classic_reviewing_toolbar,
            show_classic_redaction_toolbar: settings.show_classic_redaction_toolbar,
            classic_toolbar_rows: crate::ui::classic::sanitize_classic_toolbar_rows(
                &settings.classic_toolbar_rows,
            ),
            toolbar_layouts,
            last_status_banner: None,
            last_status_banner_kind: StatusBannerKind::Error,
            pending_recovery_drafts: Vec::new(),
            control_badge: None,
            image_crop_mode: false,
            redaction_area_draw_mode: false,
            show_redaction_preview: true,
            feature_visibility: settings.feature_visibility,
            updates_enabled: true,
            toolbar_color_feedback: ToolbarColorFeedback::default(),
            active_border_style: "single",
        }
    }

    /// Records a status banner message with its semantic severity color.
    pub fn set_status_banner(&mut self, kind: StatusBannerKind, message: impl Into<String>) {
        self.last_status_banner = Some(message.into());
        self.last_status_banner_kind = kind;
    }

    /// Clears the active status banner and resets severity to [`StatusBannerKind::Error`].
    pub fn clear_status_banner(&mut self) {
        self.last_status_banner = None;
        self.last_status_banner_kind = StatusBannerKind::Error;
    }

    /// Sets a status banner when `message` is `Some`, or clears it when `None`.
    pub fn set_status_banner_opt(&mut self, kind: StatusBannerKind, message: Option<String>) {
        if let Some(msg) = message {
            self.set_status_banner(kind, msg);
        } else {
            self.clear_status_banner();
        }
    }

    /// Returns `true` when `panel` is open in `Left`, `Right`, or `Detached` (respecting any
    /// direct legacy assignment to `active_panel` in tests).
    #[must_use]
    pub fn is_panel_open(&self, panel: ActivePanel) -> bool {
        if panel == ActivePanel::None {
            return false;
        }
        if self.active_panel != self.pane_layout.primary_active_panel() {
            self.active_panel == panel
        } else {
            self.pane_layout.contains(panel)
        }
    }

    /// Reconciles `pane_layout` if an external caller mutated `active_panel` directly.
    pub(crate) fn sync_from_legacy_active_panel_if_diverged(&mut self) {
        if self.active_panel == self.pane_layout.primary_active_panel() {
            return;
        }
        self.pane_layout.left = ActivePanel::None;
        self.pane_layout.right = ActivePanel::None;
        self.pane_layout.detached = None;
        if self.active_panel != ActivePanel::None {
            open_panel_in_dock(
                &mut self.pane_layout,
                self.active_panel,
                default_dock_for_panel(self.active_panel),
            );
        }
        self.active_panel = self.pane_layout.primary_active_panel();
    }

    /// Keeps `active_panel` synchronized with `pane_layout.primary_active_panel()`.
    pub(crate) fn sync_primary_active_panel(&mut self) {
        if let Some(detached) = self.pane_layout.detached {
            self.last_detached_bounds = Some(detached.bounds);
        }
        self.active_panel = self.pane_layout.primary_active_panel();
    }
}

/// Tracks per-document non-blocking banner dismissals in one window session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BannerDismissals {
    /// User dismissed the missing-fonts substitution banner.
    pub missing_fonts: bool,
    /// User dismissed the Call 1 tracked-changes read-only/status banner.
    pub tracked_changes: bool,
    /// User dismissed or deferred the Call 2 attached-template consent prompt.
    pub template_consent: bool,
    /// User dismissed the Call 2 blocked attached-template warning.
    pub template_blocked: bool,
    /// User dismissed the Call 4 lossy `.md`/`.pdf` Save-As reminder banner.
    pub lossy_import: bool,
    /// User dismissed non-fatal import warnings.
    pub import_warnings: bool,
    /// User dismissed a non-fatal local version-history warning banner.
    pub versioning_warning: bool,
    /// User dismissed the sandbox document-load failure banner.
    pub sandbox_load_failed: bool,
}

impl BannerDismissals {
    /// Clears all banner dismissals (for example when opening or replacing a document).
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Target persistence scope when saving the default word counting method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordCountDefaultScope {
    /// Persist to `<profile>/settings.json` (and clear any active workspace override so it inherits global).
    Global,
    /// Persist as a sparse override in the active `.workspace` file without altering global `settings.json`.
    Workspace,
}

/// Effective origin of the currently active default word counting method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordCountDefaultOrigin {
    /// No workspace is active; the global setting applies directly.
    Global,
    /// An active workspace inherits the global setting (no `"word_count_method"` override).
    WorkspaceInherited,
    /// An active workspace explicitly overrides `"word_count_method"`.
    WorkspaceOverride,
}

/// Active process-bound workspace context attached to one SDI window.
#[derive(Debug, Clone)]
pub struct ActiveWorkspaceState {
    /// Path to the `.workspace` definition file backing this window.
    pub path: PathBuf,
    /// Stable opaque identifier isolating per-workspace caches and storage.
    pub id: String,
    /// Display name shown in window title hints, status badges, and Settings.
    pub display_name: String,
    /// Isolated thumbnail cache directory owned by this workspace.
    pub thumbnails_dir: PathBuf,
    /// Snapshot of global `settings.json` captured at startup for sparse diffing and reset.
    pub global_baseline: DesktopSettings,
    /// Current sparse override map persisted in the `.workspace` JSON file.
    pub current_overrides: serde_json::Map<String, Value>,
}

/// Root state for one SDI `Rocx` window.
pub struct DocumentWindowState {
    pub session: EditorSession,
    pub profile: ProfilePaths,
    pub settings: DesktopSettings,
    pub active_workspace: Option<ActiveWorkspaceState>,
    pub chrome: DesktopChromeState,
    pub template_update: TemplateUpdateOutcome,
    pub dismissed_banners: BannerDismissals,
    pub close_confirmed: bool,
    pub sandbox_active: bool,
    pub edition_display_name: &'static str,
    pub edition_hooks: Arc<dyn crate::launcher::EditionHooks>,
    pub measurement_system: MeasurementSystem,
    pub pending_lifecycle_action: Option<PendingLifecycleAction>,
    pub pending_markdown_save: Option<PendingMarkdownSave>,
    pub pending_odt_save: Option<PendingOdtSave>,
    pub pending_export_loss: Option<PendingExportLoss>,
    pub pending_language_save: Option<PendingLanguageSave>,
    pub pending_sandbox_retry: Option<PendingSandboxRetry>,
    pub last_master_offer_evaluated_doc_id: Option<DocumentId>,
    pub check_updates_on_startup: bool,
}

mod sync_persist_settings;
mod word_count_defaults;

/// Reconciles `EditorSession` review, comments, and version-history pane booleans across both
/// docks and the optional detached floating pane.
pub(crate) fn sync_session_review_panes_to_docks(
    session: &mut EditorSession,
    layout: &PaneDockLayout,
) {
    session.set_comments_pane_open(layout.contains(ActivePanel::Comments));
    session.set_reviewing_pane_open(layout.contains(ActivePanel::Reviewing));
    session.set_version_history_pane_open(layout.contains(ActivePanel::VersionHistory));
    session.set_redaction_pane_open(layout.contains(ActivePanel::Redaction));
}

/// Reconciles `EditorSession` review, comments, and version-history pane booleans to a single
/// [`ActivePanel`].
#[allow(dead_code)]
pub(crate) fn sync_session_review_panes_to_active_panel(
    session: &mut EditorSession,
    active_panel: ActivePanel,
) {
    session.set_comments_pane_open(active_panel == ActivePanel::Comments);
    session.set_reviewing_pane_open(active_panel == ActivePanel::Reviewing);
    session.set_version_history_pane_open(active_panel == ActivePanel::VersionHistory);
    session.set_redaction_pane_open(active_panel == ActivePanel::Redaction);
}

fn save_target_display_name(
    session: &EditorSession,
    explicit_path: Option<&Path>,
    default_name: &str,
) -> String {
    if let Some(path) = explicit_path {
        return path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
    }
    session
        .lifecycle()
        .source_path
        .as_deref()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned())
        .or_else(|| session.lifecycle().display_name.clone())
        .unwrap_or_else(|| default_name.to_owned())
}

#[cfg(test)]
mod tests;
