//! Desktop window state, active panels, modal dialog selectors, and dirty-close guards.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rocx_commands::{
    ChromeMode, CommandRequest, EditorSession, MarkdownLossCategory, OdtLossCategory,
    QAT_CUSTOMIZABLE_SLOTS, sanitize_qat_slots,
};
use rocx_contracts::{
    CommandId, DocumentViewMode, EditorMode, GridConfig, PageSpreadMode, PaneDockSide,
    SplitViewMode, UiScale, UiThemePreference,
};
use rocx_i18n::catalog;
use rocx_recovery::{DocumentId, RecoveryHandle};
use rocx_sandbox::{RetryTier, SandboxFailureKind};
use rocx_store::{PackageKind, TemplateUpdateOutcome};
use serde::{Deserialize, Serialize};
use serde_json::json;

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
    /// No side panel open.
    #[default]
    None = 0,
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
    Redaction = 66,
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
    pub toolbar_layouts: ToolbarLayouts,
    pub last_status_banner: Option<String>,
    pub pending_recovery_drafts: Vec<PendingRecoveryDraft>,
    pub control_badge: Option<String>,
    pub image_crop_mode: bool,
    pub show_redaction_preview: bool,
    pub feature_visibility: FeatureVisibility,
    pub updates_enabled: bool,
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
            toolbar_layouts,
            last_status_banner: None,
            pending_recovery_drafts: Vec::new(),
            control_badge: None,
            image_crop_mode: false,
            show_redaction_preview: false,
            feature_visibility: settings.feature_visibility,
            updates_enabled: true,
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

/// Root state for one SDI `Rocx` window.
pub struct DocumentWindowState {
    pub session: EditorSession,
    pub profile: ProfilePaths,
    pub settings: DesktopSettings,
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

impl DocumentWindowState {
    /// Wraps startup session, profile paths, settings, and template update status.
    #[must_use]
    pub fn from_startup(
        session: EditorSession,
        profile: ProfilePaths,
        settings: DesktopSettings,
        template_update: TemplateUpdateOutcome,
        sandbox_active: bool,
    ) -> Self {
        let mut chrome = DesktopChromeState::from_settings(&settings);
        chrome.chrome_mode = session.chrome_mode();
        let measurement_system = settings
            .measurement_system
            .unwrap_or_else(MeasurementSystem::detect_system);
        let mut state = Self {
            session,
            profile,
            settings,
            chrome,
            template_update,
            dismissed_banners: BannerDismissals::default(),
            close_confirmed: false,
            sandbox_active,
            edition_display_name: rocx_contracts::EditionInfo::COMMUNITY.display_name,
            edition_hooks: Arc::new(crate::launcher::CommunityHooks),
            measurement_system,
            pending_lifecycle_action: None,
            pending_markdown_save: None,
            pending_odt_save: None,
            pending_export_loss: None,
            pending_language_save: None,
            pending_sandbox_retry: None,
            last_master_offer_evaluated_doc_id: None,
            check_updates_on_startup: false,
        };
        state.sync_chrome_from_session();
        sync_session_review_panes_to_docks(&mut state.session, &state.chrome.pane_layout);
        state
    }

    /// Resolves the active UI language subfolder tag (`"en-GB"`, `"en"`, `"de"`, ...) for templates.
    #[must_use]
    pub fn effective_template_lang_tag(&self) -> &'static str {
        crate::profile::resolve_startup_template_lang_tag(
            None,
            self.session.locale(),
            self.settings.measurement_system,
        )
    }

    /// Synchronizes [`DesktopChromeState`] mode and view flags from the active [`EditorSession`].
    pub fn sync_chrome_from_session(&mut self) {
        self.chrome.chrome_mode = self.session.chrome_mode();
        let prev_view = self.chrome.view_mode;
        let next_view = self.session.view_mode();
        if !matches!(
            next_view,
            DocumentViewMode::Outline | DocumentViewMode::PrintPreview | DocumentViewMode::ReadMode
        ) {
            self.chrome.previous_non_outline_view = next_view;
        }
        if matches!(
            next_view,
            DocumentViewMode::ReadMode | DocumentViewMode::PrintPreview
        ) {
            if !matches!(
                prev_view,
                DocumentViewMode::ReadMode | DocumentViewMode::PrintPreview
            ) {
                self.chrome.pre_read_view_mode = prev_view;
            }
        } else {
            self.chrome.pre_read_view_mode = next_view;
        }
        if next_view == DocumentViewMode::PrintPreview {
            if prev_view != DocumentViewMode::PrintPreview {
                self.chrome.print_preview.previous_view_mode = prev_view;
            }
        } else {
            self.chrome.print_preview.previous_view_mode = next_view;
        }
        self.chrome.print_preview.grid = self.session.print_preview_grid();
        self.chrome.print_preview.zoom = self.session.zoom();
        self.chrome.view_mode = next_view;
        self.chrome.page_spread_mode = self.session.page_spread_mode();
        self.chrome.hide_whitespace = self.session.hide_whitespace();
        self.chrome.ui_theme_preference = self.session.ui_theme_preference();
        self.chrome.dark_canvas = self.session.dark_canvas();
        self.chrome.show_gridlines = self.session.show_gridlines();
        self.chrome.snap_to_grid = self.session.snap_to_grid();
        self.chrome.show_baseline_grid = self.session.show_baseline_grid();
        self.chrome.show_boundaries = self.session.show_boundaries();
        self.chrome.grid_config = self.session.grid_config();
        self.chrome.ui_scale = self.session.ui_scale();
        self.chrome.show_style_spotlight = self.session.show_style_spotlight();
        self.chrome.show_language_tags = self.session.show_language_tags();
        self.chrome.ribbon_collapsed = self.session.ribbon_collapsed();
        if !self.chrome.ribbon_collapsed {
            self.chrome.ribbon_flyout_tab = None;
        }
        self.chrome.full_screen = self.session.full_screen();
        self.chrome.split_view_mode = self.session.split_view_mode();
        self.chrome.split_view = self.session.split_view();
        if !self.chrome.split_view {
            self.chrome.active_split_pane = SplitPaneFocus::Top;
        }
        let raw_ratio = self.session.split_view_ratio();
        self.chrome.split_ratio = if raw_ratio.is_finite() && raw_ratio > 0.0 {
            (raw_ratio as f32).clamp(0.20, 0.80)
        } else {
            0.50
        };
    }

    /// Returns `true` when unsaved edits exist in the active session.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.session.snapshot().dirty
    }

    /// Evaluates whether the OS window may close immediately, prompting if unsaved edits exist.
    pub fn request_window_close(&mut self) -> bool {
        if self.close_confirmed || !self.is_dirty() {
            return true;
        }
        self.pending_lifecycle_action = Some(PendingLifecycleAction::CloseWindow);
        self.chrome.active_dialog = ActiveDialog::UnsavedChangesPrompt;
        false
    }

    /// Gates a document-replacing action (`New`, `Open`, `NewFromTemplate`) when dirty.
    pub fn request_dirty_guard(&mut self, action: PendingLifecycleAction) -> bool {
        if !self.is_dirty() {
            self.pending_lifecycle_action = None;
            return true;
        }
        self.pending_lifecycle_action = Some(action);
        self.chrome.active_dialog = ActiveDialog::UnsavedChangesPrompt;
        false
    }

    /// Marks unsaved changes as explicitly discarded so the next close attempt proceeds.
    pub fn confirm_discard_and_close(&mut self) {
        self.close_confirmed = true;
        self.chrome.active_dialog = ActiveDialog::None;
        self.pending_lifecycle_action = None;
        self.pending_markdown_save = None;
        self.pending_odt_save = None;
        self.pending_export_loss = None;
    }

    /// Explicitly discards unsaved edits, clears active recovery snapshots, and returns the
    /// deferred action to proceed with.
    pub fn confirm_discard_for_pending(
        &mut self,
        recovery: Option<&RecoveryHandle>,
    ) -> Option<PendingLifecycleAction> {
        clear_active_recovery_on_discard(&self.session, recovery);
        self.chrome.active_dialog = ActiveDialog::None;
        self.pending_markdown_save = None;
        self.pending_odt_save = None;
        self.pending_export_loss = None;
        let action = self.pending_lifecycle_action.take();
        if matches!(action, Some(PendingLifecycleAction::CloseWindow)) {
            self.close_confirmed = true;
        }
        action
    }

    /// Cancels any pending dirty-prompted open/new/close transition.
    pub fn cancel_pending_lifecycle_action(&mut self) {
        self.pending_lifecycle_action = None;
        self.pending_markdown_save = None;
        self.pending_odt_save = None;
        self.pending_export_loss = None;
        self.close_confirmed = false;
        self.chrome.active_dialog = ActiveDialog::None;
    }

    /// Inspects the active document and stages [`ActiveDialog::LanguagesOverview`] when
    /// multiple languages (foreign spans outside document main language) are detected.
    pub fn stage_languages_overview_if_multilingual(&mut self, mode: LanguageSaveMode) -> bool {
        let Ok(out) = self.session.execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("proof.listLanguageSpans")
                .expect("valid listLanguageSpans id"),
            serde_json::json!({}),
        )) else {
            return false;
        };
        if out.data.get("hasMultipleLanguages").and_then(serde_json::Value::as_bool) != Some(true) {
            return false;
        }
        let (explicit_path, fallback) = match &mode {
            LanguageSaveMode::SaveAs { path, as_template } => (
                Some(path.as_path()),
                if *as_template { "template.dotx" } else { "document.docx" },
            ),
            LanguageSaveMode::DirectSave => (None, "document.docx"),
        };
        let target_display_name =
            save_target_display_name(&self.session, explicit_path, fallback);
        self.pending_language_save = Some(PendingLanguageSave {
            mode,
            target_display_name,
        });
        self.chrome.active_dialog = ActiveDialog::LanguagesOverview;
        true
    }

    /// Clears staged multi-language save prompt state without clearing outer lifecycle state.
    pub fn cancel_pending_language_save(&mut self) {
        self.pending_language_save = None;
        if self.chrome.active_dialog == ActiveDialog::LanguagesOverview {
            self.chrome.active_dialog = ActiveDialog::None;
        }
    }

    /// Inspects the active document and stages `ActiveDialog::MarkdownSaveLossPrompt` when
    /// saving to Markdown will strip unsupported styles or formatting.
    pub fn stage_markdown_save_if_lossy(&mut self, mode: MarkdownSaveMode) -> bool {
        let inspection = self.session.inspect_markdown_save_loss();
        if !inspection.has_unsupported_formatting() {
            return false;
        }
        let explicit_path = match &mode {
            MarkdownSaveMode::SaveAs { path } | MarkdownSaveMode::Export { path } => {
                Some(path.as_path())
            }
            MarkdownSaveMode::DirectSave => None,
        };
        let target_display_name =
            save_target_display_name(&self.session, explicit_path, "document.md");
        self.pending_odt_save = None;
        self.pending_markdown_save = Some(PendingMarkdownSave {
            mode,
            target_display_name,
            categories: inspection.categories,
        });
        self.chrome.active_dialog = ActiveDialog::MarkdownSaveLossPrompt;
        true
    }

    /// Clears staged Markdown save state without clearing any outer pending lifecycle action.
    pub fn cancel_pending_markdown_save(&mut self) {
        self.pending_markdown_save = None;
        if self.chrome.active_dialog == ActiveDialog::MarkdownSaveLossPrompt {
            self.chrome.active_dialog = ActiveDialog::None;
        }
    }

    /// Inspects the active document and stages [`ActiveDialog::OdtSaveLossPrompt`] when
    /// saving to OpenDocument Text will remove or degrade unsupported features.
    pub fn stage_odt_save_if_lossy(&mut self, mode: OdtSaveMode) -> bool {
        let inspection = self.session.inspect_odt_save_loss();
        if !inspection.has_unsupported_formatting() {
            return false;
        }
        let explicit_path = match &mode {
            OdtSaveMode::SaveAs { path } | OdtSaveMode::Export { path } => Some(path.as_path()),
            OdtSaveMode::DirectSave => None,
        };
        let target_display_name =
            save_target_display_name(&self.session, explicit_path, "document.odt");
        self.pending_markdown_save = None;
        self.pending_odt_save = Some(PendingOdtSave {
            mode,
            categories: inspection.categories,
            target_display_name,
        });
        self.chrome.active_dialog = ActiveDialog::OdtSaveLossPrompt;
        true
    }

    /// Clears staged ODT save state without clearing any outer pending lifecycle action.
    pub fn cancel_pending_odt_save(&mut self) {
        self.pending_odt_save = None;
        if self.chrome.active_dialog == ActiveDialog::OdtSaveLossPrompt {
            self.chrome.active_dialog = ActiveDialog::None;
        }
    }

    /// Inspects the active document against `format` and stages `ActiveDialog::ExportLossPrompt`
    /// when exporting to `.fodt`, `.hwpx`, `.rtf`, `.txt`, `.html`, or `.epub` would strip or degrade features.
    pub fn stage_export_loss_if_lossy(&mut self, path: &Path, format: &str) -> bool {
        self.stage_lossy_export_with_mode(Some(path), format, ExportLossMode::Export)
    }

    /// Inspects the active document against `format` and stages `ActiveDialog::ExportLossPrompt`
    /// for direct save, save-as, or export when unsupported features will be stripped or simplified.
    pub fn stage_lossy_export_with_mode(
        &mut self,
        path: Option<&Path>,
        format: &str,
        mode: ExportLossMode,
    ) -> bool {
        let normalized = format.to_ascii_lowercase();
        let cat = rocx_i18n::catalog(self.session.locale());
        let (fmt_id, format_key, fallback_name) = match normalized.as_str() {
            "fodt" => (
                rocx_io::FormatId::Fodt,
                "exportLoss.format.fodt",
                "document.fodt",
            ),
            "hwpx" => (
                rocx_io::FormatId::Hwpx,
                "exportLoss.format.hwpx",
                "document.hwpx",
            ),
            "rtf" => (
                rocx_io::FormatId::Rtf,
                "exportLoss.format.rtf",
                "document.rtf",
            ),
            "txt" => (
                rocx_io::FormatId::PlainText,
                "exportLoss.format.txt",
                "document.txt",
            ),
            "html" | "htm" => (
                rocx_io::FormatId::Html,
                "exportLoss.format.html",
                "document.html",
            ),
            "epub" => (
                rocx_io::FormatId::Epub,
                "exportLoss.format.epub",
                "document.epub",
            ),
            _ => return false,
        };
        let format_label = cat.translate(format_key);
        let report = self.session.inspect_export_loss(&fmt_id);
        if !report.has_loss() {
            return false;
        }
        let target_display_name =
            save_target_display_name(&self.session, path, fallback_name);
        self.pending_markdown_save = None;
        self.pending_odt_save = None;
        self.pending_export_loss = Some(PendingExportLoss {
            path: path.map_or_else(PathBuf::new, Path::to_path_buf),
            format: normalized,
            format_label,
            i18n_keys: report.i18n_keys,
            target_display_name,
            mode,
        });
        self.chrome.active_dialog = ActiveDialog::ExportLossPrompt;
        true
    }

    /// Clears staged generic export loss state without clearing any outer lifecycle action.
    pub fn cancel_pending_export_loss(&mut self) {
        self.pending_export_loss = None;
        if self.chrome.active_dialog == ActiveDialog::ExportLossPrompt {
            self.chrome.active_dialog = ActiveDialog::None;
        }
    }

    /// Updates `chrome.pane_layout`, keeps `chrome.active_panel` synchronized, and reconciles
    /// `EditorSession` review/comments/version-history pane flags across all docks.
    pub(crate) fn set_active_panel(&mut self, panel: ActivePanel) {
        if panel == ActivePanel::None {
            self.chrome.pane_layout.left = ActivePanel::None;
            self.chrome.pane_layout.right = ActivePanel::None;
            self.chrome.pane_layout.detached = None;
        } else {
            open_panel_in_dock(
                &mut self.chrome.pane_layout,
                panel,
                default_dock_for_panel(panel),
            );
        }
        self.reconcile_pane_docks();
    }

    /// Reconciles `chrome.active_panel` and `EditorSession` review/comments/version-history flags
    /// against `chrome.pane_layout`.
    pub(crate) fn reconcile_pane_docks(&mut self) {
        self.chrome.sync_primary_active_panel();
        sync_session_review_panes_to_docks(&mut self.session, &self.chrome.pane_layout);
    }

    /// Toggles `panel` inside `preferred_dock` (or its default dock) without disturbing the
    /// opposite dock, and returns `true` if opened.
    pub fn toggle_panel_in_dock(
        &mut self,
        panel: ActivePanel,
        preferred_dock: Option<PaneDockSide>,
    ) -> bool {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        let opened = toggle_panel_in_dock(&mut self.chrome.pane_layout, panel, preferred_dock);
        self.reconcile_pane_docks();
        opened
    }

    /// Opens `panel` in `dock` without disturbing the opposite dock.
    pub fn open_panel_in_dock(&mut self, panel: ActivePanel, dock: PaneDockSide) {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        open_panel_in_dock(&mut self.chrome.pane_layout, panel, dock);
        self.reconcile_pane_docks();
    }

    /// Ensures `panel` is open in its existing dock/detached slot or default dock.
    pub fn open_panel_preserving_existing_slot(&mut self, panel: ActivePanel) {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        open_panel_preserving_existing_slot(&mut self.chrome.pane_layout, panel);
        self.reconcile_pane_docks();
    }

    /// Closes `panel` from whichever dock or floating window currently hosts it.
    pub fn close_panel(&mut self, panel: ActivePanel) -> bool {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        let closed = close_panel_in_layout(&mut self.chrome.pane_layout, panel);
        self.reconcile_pane_docks();
        closed
    }

    /// Closes the pane occupying `dock`, preserving the opposite dock and detached pane.
    pub fn close_dock(&mut self, dock: PaneDockSide) -> ActivePanel {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        let closed = close_dock(&mut self.chrome.pane_layout, dock);
        self.reconcile_pane_docks();
        closed
    }

    /// Closes the floating detached pane (preserving its bounds for next detach) and returns the
    /// closed panel if one was open.
    pub fn close_detached_pane(&mut self) -> Option<ActivePanel> {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        let closed = close_detached(&mut self.chrome.pane_layout);
        if let Some(det) = closed {
            self.chrome.last_detached_bounds = Some(det.bounds);
        }
        self.reconcile_pane_docks();
        closed.map(|d| d.panel).filter(|p| *p != ActivePanel::None)
    }

    /// Moves `panel` (whether docked or detached) to `target_dock` without creating duplicates.
    pub fn move_panel_to_dock(&mut self, panel: ActivePanel, target_dock: PaneDockSide) -> bool {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        if let Some(det) = self.chrome.pane_layout.detached
            && det.panel == panel
        {
            self.chrome.last_detached_bounds = Some(det.bounds);
        }
        let moved = move_panel_to_dock(&mut self.chrome.pane_layout, panel, target_dock);
        self.reconcile_pane_docks();
        moved
    }

    /// Detaches the pane occupying `dock` into the floating detached pane clamped inside `viewport_size`.
    pub fn detach_dock_panel(&mut self, dock: PaneDockSide, viewport_size: (f32, f32)) -> bool {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        let ok = detach_panel_with_bounds(
            &mut self.chrome.pane_layout,
            dock,
            self.chrome.last_detached_bounds,
            viewport_size,
        );
        self.reconcile_pane_docks();
        ok
    }

    /// Redocks the floating detached pane into `target_dock` (or `previous_dock` when `None`).
    pub fn redock_detached_pane(&mut self, target_dock: Option<PaneDockSide>) -> bool {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        if let Some(det) = self.chrome.pane_layout.detached {
            self.chrome.last_detached_bounds = Some(det.bounds);
        }
        let ok = match target_dock {
            Some(dock) => redock_panel_to(&mut self.chrome.pane_layout, dock),
            None => redock_panel(&mut self.chrome.pane_layout).is_some(),
        };
        self.reconcile_pane_docks();
        ok
    }

    /// Applies the active edition branding descriptor (for example `"Rocx Pro"`) to the window state.
    #[must_use]
    pub fn with_edition(mut self, edition: rocx_contracts::EditionInfo) -> Self {
        self.edition_display_name = edition.display_name;
        self.chrome.updates_enabled = edition.is_community();
        self
    }

    /// Attaches active [`crate::launcher::EditionHooks`] to the window state and updates the edition name.
    #[must_use]
    pub fn with_edition_hooks(mut self, hooks: Arc<dyn crate::launcher::EditionHooks>) -> Self {
        let edition = hooks.edition();
        self.edition_display_name = edition.display_name;
        self.chrome.updates_enabled = edition.is_community();
        self.edition_hooks = hooks;
        self
    }

    /// Builds the SDI window title reflecting display name, template badge, and dirty indicator.
    #[must_use]
    pub fn window_title(&self) -> String {
        let doc_name = self
            .session
            .lifecycle()
            .display_name
            .as_deref()
            .unwrap_or("Untitled");
        let dirty_mark = if self.is_dirty() { "*" } else { "" };
        if self.session.package().package_kind() == PackageKind::Template {
            let badge = catalog(self.session.locale()).translate("desktop.templateBadge");
            format!(
                "{doc_name}{dirty_mark} {badge} — {}",
                self.edition_display_name
            )
        } else {
            format!("{doc_name}{dirty_mark} — {}", self.edition_display_name)
        }
    }

    /// Toggles `slot_id` inside `chrome.qat_slots` (validated against `QAT_CUSTOMIZABLE_SLOTS`)
    /// and persists `settings.json`.
    pub fn toggle_qat_slot(&mut self, slot_id: &str) -> bool {
        let Some(&canonical) = QAT_CUSTOMIZABLE_SLOTS.iter().find(|&&s| s == slot_id) else {
            return false;
        };
        if let Some(pos) = self.chrome.qat_slots.iter().position(|s| s == canonical) {
            self.chrome.qat_slots.remove(pos);
        } else {
            self.chrome.qat_slots.push(canonical.to_owned());
        }
        self.chrome.qat_slots = sanitize_qat_slots(&self.chrome.qat_slots);
        sync_qat_into_toolbar_layouts(&self.chrome.qat_slots, &mut self.chrome.toolbar_layouts);
        let _ = self.sync_and_persist_settings();
        true
    }

    /// Restores `chrome.qat_slots` to the default 5 core slots and persists `settings.json`.
    pub fn reset_qat_slots(&mut self) {
        self.chrome.qat_slots = default_qat_slots();
        self.chrome.toolbar_layouts.remove("qat");
        let _ = self.sync_and_persist_settings();
    }

    /// Toggles `slot_id` on `toolbar_id` (`standard`, `formatting`, `reviewing`, `qat`, or
    /// contextual toolbars) and persists the updated layout to `settings.json`.
    pub fn toggle_toolbar_slot(&mut self, toolbar_id: &str, slot_id: &str) -> bool {
        if toolbar_id == "qat" {
            return self.toggle_qat_slot(slot_id);
        }
        if !is_known_toolbar_id(toolbar_id) {
            return false;
        }
        let candidates = candidate_toolbar_slots(toolbar_id);
        let current: Vec<String> = resolve_toolbar_slots(toolbar_id, &self.chrome.toolbar_layouts)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let next = toggle_slot_vec(&current, &candidates, slot_id);
        if next == current {
            return false;
        }
        self.chrome
            .toolbar_layouts
            .insert(toolbar_id.to_owned(), next);
        let _ = self.sync_and_persist_settings();
        true
    }

    /// Reorders the slot at `from_idx` to insertion index `to_idx` on `toolbar_id` and persists.
    pub fn reorder_toolbar_slot(
        &mut self,
        toolbar_id: &str,
        from_idx: usize,
        to_idx: usize,
    ) -> bool {
        if !is_known_toolbar_id(toolbar_id) {
            return false;
        }
        let mut current: Vec<String> = if toolbar_id == "qat" {
            self.chrome.qat_slots.clone()
        } else {
            resolve_toolbar_slots(toolbar_id, &self.chrome.toolbar_layouts)
                .into_iter()
                .map(str::to_owned)
                .collect()
        };
        if !reorder_slot_vec(&mut current, from_idx, to_idx) {
            return false;
        }
        if toolbar_id == "qat" {
            self.chrome.qat_slots = sanitize_qat_slots(&current);
            sync_qat_into_toolbar_layouts(&self.chrome.qat_slots, &mut self.chrome.toolbar_layouts);
        } else {
            self.chrome
                .toolbar_layouts
                .insert(toolbar_id.to_owned(), current);
        }
        let _ = self.sync_and_persist_settings();
        true
    }

    /// Reorders the slot at `visible_from_idx` to insertion index `visible_to_idx` among slots
    /// currently visible under `chrome.feature_visibility`, then persists.
    pub fn reorder_visible_toolbar_slot(
        &mut self,
        toolbar_id: &str,
        visible_from_idx: usize,
        visible_to_idx: usize,
    ) -> bool {
        if !is_known_toolbar_id(toolbar_id) {
            return false;
        }
        let current: Vec<String> = if toolbar_id == "qat" {
            self.chrome.qat_slots.clone()
        } else {
            resolve_toolbar_slots(toolbar_id, &self.chrome.toolbar_layouts)
                .into_iter()
                .map(str::to_owned)
                .collect()
        };
        let visible_indices: Vec<usize> = current
            .iter()
            .enumerate()
            .filter_map(|(idx, slot_id)| {
                self.chrome
                    .feature_visibility
                    .is_slot_visible(slot_id)
                    .then_some(idx)
            })
            .collect();
        if visible_from_idx >= visible_indices.len()
            || visible_to_idx > visible_indices.len()
            || visible_to_idx == visible_from_idx
            || visible_to_idx == visible_from_idx + 1
        {
            return false;
        }
        let raw_from = visible_indices[visible_from_idx];
        let raw_to = if visible_to_idx < visible_indices.len() {
            visible_indices[visible_to_idx]
        } else {
            current.len()
        };
        self.reorder_toolbar_slot(toolbar_id, raw_from, raw_to)
    }

    /// Resets `toolbar_id` back to its built-in default slot list and persists `settings.json`.
    pub fn reset_toolbar_layout(&mut self, toolbar_id: &str) {
        if toolbar_id == "qat" {
            self.reset_qat_slots();
            return;
        }
        if is_known_toolbar_id(toolbar_id) {
            self.chrome.toolbar_layouts.remove(toolbar_id);
            let _ = self.sync_and_persist_settings();
        }
    }

    /// Mirrors live chrome and locale flags into `settings` and persists `settings.json` if permitted.
    ///
    /// # Errors
    ///
    /// Returns [`ProfileError`] if writing the settings file fails.
    pub fn sync_and_persist_settings(&mut self) -> Result<(), ProfileError> {
        self.settings.chrome_mode = self.session.chrome_mode();
        self.settings.locale = self.session.locale();
        let active_view = self.session.view_mode();
        self.settings.view_mode = if active_view == DocumentViewMode::PrintPreview {
            let prior = self.chrome.print_preview.close_target_view_mode();
            if matches!(
                prior,
                DocumentViewMode::PrintPreview
                    | DocumentViewMode::ReadMode
                    | DocumentViewMode::Outline
            ) {
                self.chrome.previous_non_outline_view
            } else {
                prior
            }
        } else {
            active_view
        };
        self.settings.page_spread_mode = self.session.page_spread_mode();
        self.settings.hide_whitespace = self.session.hide_whitespace();
        self.settings.ui_theme_preference = self.session.ui_theme_preference();
        self.settings.dark_canvas = self.session.dark_canvas();
        self.settings.show_gridlines = self.session.show_gridlines();
        self.settings.snap_to_grid = self.session.snap_to_grid();
        self.settings.show_baseline_grid = self.session.show_baseline_grid();
        self.settings.show_boundaries = self.session.show_boundaries();
        self.settings.grid_config = self.session.grid_config();
        self.settings.ui_scale = self.session.ui_scale();
        self.settings.show_style_spotlight = self.session.show_style_spotlight();
        self.settings.show_language_tags = self.session.show_language_tags();
        self.settings.ribbon_collapsed = self.session.ribbon_collapsed();
        self.chrome.qat_slots = sanitize_qat_slots(&self.chrome.qat_slots);
        self.settings.qat_slots = self.chrome.qat_slots.clone();
        self.settings.recent_symbols =
            crate::profile::sanitize_recent_symbols(&self.settings.recent_symbols);
        self.settings.custom_shortcuts = self.settings.custom_shortcuts.sanitized();
        self.settings.proofing_rules = self.session.proof().rule_config().clone();
        self.settings.compliance = self.session.proof().compliance_config().clone();
        self.settings.languagetool = self.session.proof().languagetool_config().clone();
        self.settings.sanitize_proofing_settings();
        self.settings.show_ruler = self.chrome.show_ruler;
        self.settings.show_paragraph_marks = self.chrome.show_paragraph_marks;
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        let layout = &self.chrome.pane_layout;
        self.settings.show_navigation_pane = layout.contains(ActivePanel::Navigation);
        self.settings.show_styles_pane = layout.contains(ActivePanel::Styles);
        self.settings.show_style_inspector = layout.contains(ActivePanel::StyleInspector);
        let is_ephemeral =
            |p: ActivePanel| matches!(p, ActivePanel::ImageSettings | ActivePanel::TableSettings);
        self.settings.left_panel = if is_ephemeral(layout.left) {
            ActivePanel::None
        } else {
            layout.left
        };
        self.settings.right_panel = if is_ephemeral(layout.right) {
            ActivePanel::None
        } else {
            layout.right
        };
        self.settings.left_panel_width_px = layout.left_width_px;
        self.settings.right_panel_width_px = layout.right_width_px;
        if let Some(detached) = layout.detached
            && !is_ephemeral(detached.panel)
        {
            self.settings.detached_panel = detached.panel;
            self.settings.detached_previous_dock = detached.previous_dock;
            self.settings.detached_bounds = Some(detached.bounds);
        } else {
            self.settings.detached_panel = ActivePanel::None;
            self.settings.detached_bounds = self.chrome.last_detached_bounds;
        }
        self.settings.sanitize_pane_fields();
        self.settings.show_classic_standard_toolbar = self.chrome.show_classic_standard_toolbar;
        self.settings.show_classic_formatting_toolbar = self.chrome.show_classic_formatting_toolbar;
        self.settings.show_classic_reviewing_toolbar = self.chrome.show_classic_reviewing_toolbar;
        self.chrome.toolbar_layouts = sanitize_toolbar_layouts(&self.chrome.toolbar_layouts);
        sync_qat_into_toolbar_layouts(&self.chrome.qat_slots, &mut self.chrome.toolbar_layouts);
        self.settings.qat_slots = self.chrome.qat_slots.clone();
        self.settings.toolbar_layouts = self.chrome.toolbar_layouts.clone();
        self.settings.feature_visibility = self.chrome.feature_visibility;

        let settings_path = self.profile.settings_path();
        let sandbox = self.session.sandbox();
        if !sandbox.is_confined() || sandbox.resolve_write_path(&settings_path).is_ok() {
            self.settings.save(&settings_path)?;
        }
        Ok(())
    }

    /// Closes or resets any open side panes, views, toolbars, ribbon tabs, or dialogs whose
    /// owning [`FeatureGroup`] was disabled in `chrome.feature_visibility`.
    pub fn reconcile_hidden_features(&mut self) {
        let vis = self.chrome.feature_visibility;

        let open_panels = [
            self.chrome.pane_layout.left,
            self.chrome.pane_layout.right,
            self.chrome
                .pane_layout
                .detached
                .map_or(ActivePanel::None, |d| d.panel),
        ];
        for panel in open_panels {
            if panel != ActivePanel::None && !vis.is_panel_visible(panel) {
                close_panel_in_layout(&mut self.chrome.pane_layout, panel);
            }
        }
        self.reconcile_pane_docks();

        if !vis.is_enabled(FeatureGroup::Reviewing) {
            self.chrome.show_classic_reviewing_toolbar = false;
            if self.session.editor_mode() == EditorMode::Reviewing
                && let Ok(cmd) = CommandId::new("view.setEditorMode")
            {
                let _ = self
                    .session
                    .execute_command(CommandRequest::new(cmd, json!({ "mode": "editing" })));
            }
        }

        if !vis.is_enabled(FeatureGroup::LargeDocuments) {
            if self.session.view_mode() == DocumentViewMode::Outline
                && let Ok(cmd) = CommandId::new("view.setMode")
            {
                let _ = self
                    .session
                    .execute_command(CommandRequest::new(cmd, json!({ "mode": "printLayout" })));
            }
            if self.session.page_spread_mode() == PageSpreadMode::BookView
                && let Ok(cmd) = CommandId::new("view.setPageSpread")
            {
                let _ = self
                    .session
                    .execute_command(CommandRequest::new(cmd, json!({ "mode": "singlePage" })));
            }
            if self.chrome.print_preview.grid == PrintPreviewGrid::BookSpread {
                self.chrome.print_preview.grid = PrintPreviewGrid::Single;
                if let Ok(cmd) = CommandId::new("view.setPrintPreviewGrid") {
                    let _ = self
                        .session
                        .execute_command(CommandRequest::new(cmd, json!({ "grid": "single" })));
                }
            }
        }

        if !vis.is_enabled(FeatureGroup::DesktopPublishing)
            && self.session.split_view()
            && let Ok(cmd) = CommandId::new("view.toggleSplitView")
        {
            let _ = self
                .session
                .execute_command(CommandRequest::new(cmd, json!({ "split": false })));
        }

        if self.chrome.active_dialog != ActiveDialog::None
            && !vis.is_dialog_visible(self.chrome.active_dialog)
        {
            self.chrome.active_dialog = ActiveDialog::None;
        }

        self.sync_chrome_from_session();

        let visible_tabs =
            crate::chrome_router::HostChromeRouter::visible_ribbon_tab_ids_for_chrome(
                &self.session,
                &self.chrome,
            );
        if !visible_tabs.contains(&self.chrome.active_ribbon_tab) {
            self.chrome.active_ribbon_tab = "home";
        }
        if let Some(flyout) = self.chrome.ribbon_flyout_tab
            && !visible_tabs.contains(&flyout)
        {
            self.chrome.ribbon_flyout_tab = None;
        }
    }
}

/// Reconciles `EditorSession` review, comments, and version-history pane booleans across both
/// docks and the optional detached floating pane.
pub(crate) fn sync_session_review_panes_to_docks(
    session: &mut EditorSession,
    layout: &PaneDockLayout,
) {
    session.set_comments_pane_open(layout.contains(ActivePanel::Comments));
    session.set_reviewing_pane_open(layout.contains(ActivePanel::Reviewing));
    session.set_version_history_pane_open(layout.contains(ActivePanel::VersionHistory));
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
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_store::TemplateUpdateOutcome;
    use serde_json::json;

    use super::{ActiveDialog, DocumentWindowState, PendingLifecycleAction};
    use crate::profile::{ProfilePaths, ProfilePathsDesktopExt as _};
    use crate::recovery_bridge::{RecoveryCoordinator, scan_recoverable_drafts};

    #[test]
    fn dirty_guard_prompts_on_open_new_close_and_discard_clears_recovery() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-state-{nanos}"));
        let profile = ProfilePaths::from_root(root.clone());
        let settings = profile.ensure_initialized().unwrap();
        let coordinator = RecoveryCoordinator::spawn(profile.recovery_dir()).unwrap();

        let mut session = EditorSession::new_blank(SessionConfig {
            recovery: Some(coordinator.handle()),
            ..SessionConfig::default()
        })
        .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Dirty text" }),
            ))
            .unwrap();
        coordinator.handle().flush_now().unwrap();
        let doc_id = session.document_id().clone();
        assert!(profile.recovery_dir().join(doc_id.as_str()).exists());

        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        assert!(!state.request_dirty_guard(PendingLifecycleAction::NewBlankDocument));
        assert_eq!(
            state.chrome.active_dialog,
            ActiveDialog::UnsavedChangesPrompt
        );
        state.cancel_pending_lifecycle_action();
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert!(state.pending_lifecycle_action.is_none());

        assert!(!state.request_dirty_guard(PendingLifecycleAction::ShowStartScreen));
        assert_eq!(
            state.chrome.active_dialog,
            ActiveDialog::UnsavedChangesPrompt
        );
        assert_eq!(
            state.pending_lifecycle_action,
            Some(PendingLifecycleAction::ShowStartScreen)
        );
        state.cancel_pending_lifecycle_action();
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert!(state.pending_lifecycle_action.is_none());

        assert!(!state.request_dirty_guard(PendingLifecycleAction::OpenDocument { path: None }));
        let handle = coordinator.handle();
        let next = state.confirm_discard_for_pending(Some(&handle));
        assert_eq!(
            next,
            Some(PendingLifecycleAction::OpenDocument { path: None })
        );
        coordinator.handle().flush_now().unwrap();
        assert!(!profile.recovery_dir().join(doc_id.as_str()).exists());

        assert!(!state.request_window_close());
        assert_eq!(
            state.chrome.active_dialog,
            ActiveDialog::UnsavedChangesPrompt
        );
        let close_action = state.confirm_discard_for_pending(Some(&handle));
        assert_eq!(close_action, Some(PendingLifecycleAction::CloseWindow));
        assert!(state.request_window_close());

        drop(state);
        coordinator.shutdown();
        assert!(
            scan_recoverable_drafts(&profile.recovery_dir())
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn window_title_shows_untitled_for_dotx_new_document_and_template_badge_for_edit_template() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-title-{nanos}"));
        let profile = ProfilePaths::from_root(root.join("profile"));
        let settings = profile.ensure_initialized().unwrap();
        let tpl_path = root.join("Template.dotx");
        std::fs::write(
            &tpl_path,
            rocx_store::embedded_default_normal_dotx()
                .to_bytes()
                .unwrap(),
        )
        .unwrap();

        for action in [
            crate::profile::OpenAction::CliOpen,
            crate::profile::OpenAction::NewFromTemplate,
        ] {
            let (session, _) = crate::profile::open_document_session(
                &tpl_path,
                action,
                &profile,
                SessionConfig::default(),
            )
            .unwrap();
            let state = DocumentWindowState::from_startup(
                session,
                profile.clone(),
                settings.clone(),
                TemplateUpdateOutcome::NoAttachedTemplate,
                false,
            );
            assert_eq!(state.window_title(), "Untitled — Rocx");
        }

        let (edit_session, _) = crate::profile::open_document_session(
            &tpl_path,
            crate::profile::OpenAction::EditTemplate,
            &profile,
            SessionConfig::default(),
        )
        .unwrap();
        let edit_state = DocumentWindowState::from_startup(
            edit_session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        assert_eq!(edit_state.window_title(), "Template.dotx [Template] — Rocx");

        let pro_edition = rocx_contracts::EditionInfo {
            id: "pro",
            display_name: "Rocx Pro",
            binary_name: "rocx-pro",
            cli_name: "rocx-pro-cli",
            profile_dir_name: "Rocx",
            capabilities: &[],
        };
        let pro_state = edit_state.with_edition(pro_edition);
        assert_eq!(
            pro_state.window_title(),
            "Template.dotx [Template] — Rocx Pro"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn desktop_chrome_state_syncs_and_persists_reviewing_toolbar_flag() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-state-rev-tb-{nanos}"));
        let profile = ProfilePaths::from_root(&root);
        let mut settings = profile.ensure_initialized().unwrap();
        settings.show_classic_reviewing_toolbar = true;

        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        assert!(state.chrome.show_classic_reviewing_toolbar);

        state.chrome.show_classic_reviewing_toolbar = false;
        state.sync_and_persist_settings().unwrap();
        let reloaded = crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
        assert!(!reloaded.show_classic_reviewing_toolbar);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stage_markdown_save_if_lossy_prompts_only_when_unsupported_formatting_present() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-state-md-loss-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        let md_path = root.join("clean.md");
        std::fs::write(&md_path, b"# Title\n\nClean body.\n").unwrap();

        let profile = ProfilePaths::from_root(root.join("profile"));
        let settings = profile.ensure_initialized().unwrap();
        let (session, tpl) = crate::profile::open_document_session(
            &md_path,
            crate::profile::OpenAction::CliOpen,
            &profile,
            SessionConfig::default(),
        )
        .unwrap();
        let mut state = DocumentWindowState::from_startup(session, profile, settings, tpl, false);

        assert!(!state.stage_markdown_save_if_lossy(super::MarkdownSaveMode::DirectSave));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert!(state.pending_markdown_save.is_none());

        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.selectAll").unwrap(),
                json!({}),
            ))
            .unwrap();
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("text.color").unwrap(),
                json!({ "color": "#AA0000" }),
            ))
            .unwrap();

        assert!(state.stage_markdown_save_if_lossy(super::MarkdownSaveMode::DirectSave));
        assert_eq!(
            state.chrome.active_dialog,
            ActiveDialog::MarkdownSaveLossPrompt
        );
        let staged = state.pending_markdown_save.as_ref().expect("staged");
        assert_eq!(staged.target_display_name, "clean.md");
        assert!(
            staged
                .categories
                .contains(&rocx_commands::MarkdownLossCategory::ColorsAndHighlighting)
        );

        state.cancel_pending_markdown_save();
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert!(state.pending_markdown_save.is_none());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stage_odt_save_if_lossy_prompts_only_when_unsupported_features_present() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-state-odt-loss-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        let odt_path = root.join("clean.odt");

        let mut writer = EditorSession::new_blank(SessionConfig::default()).unwrap();
        writer
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Clean ODT body." }),
            ))
            .unwrap();
        writer
            .execute_command(CommandRequest::new(
                CommandId::new("file.export").unwrap(),
                json!({ "path": odt_path.to_string_lossy(), "format": "odt" }),
            ))
            .unwrap();

        let profile = ProfilePaths::from_root(root.join("profile"));
        let settings = profile.ensure_initialized().unwrap();
        let (session, tpl) = crate::profile::open_document_session(
            &odt_path,
            crate::profile::OpenAction::CliOpen,
            &profile,
            SessionConfig::default(),
        )
        .unwrap();
        let mut state = DocumentWindowState::from_startup(session, profile, settings, tpl, false);

        assert!(!state.stage_odt_save_if_lossy(super::OdtSaveMode::DirectSave));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert!(state.pending_odt_save.is_none());

        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.equation").unwrap(),
                json!({ "linearText": "a+b=c" }),
            ))
            .unwrap();

        assert!(state.stage_odt_save_if_lossy(super::OdtSaveMode::DirectSave));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::OdtSaveLossPrompt);
        let staged = state.pending_odt_save.as_ref().expect("staged odt");
        assert_eq!(staged.target_display_name, "clean.odt");
        assert!(
            staged
                .categories
                .contains(&rocx_commands::OdtLossCategory::MathEquations)
        );

        state.cancel_pending_odt_save();
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert!(state.pending_odt_save.is_none());

        let export_target = root.join("exported-copy.odt");
        assert!(state.stage_odt_save_if_lossy(super::OdtSaveMode::Export {
            path: export_target,
        }));
        assert_eq!(
            state
                .pending_odt_save
                .as_ref()
                .expect("staged export")
                .target_display_name,
            "exported-copy.odt"
        );
        state.cancel_pending_lifecycle_action();
        assert!(state.pending_odt_save.is_none());
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dual_side_panes_state_syncs_session_flags_and_preserves_left_nav_across_docks() {
        use rocx_contracts::PaneDockSide;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-state-dual-dock-{nanos}"));
        let profile = ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().unwrap();
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        assert!(
            state.toggle_panel_in_dock(super::ActivePanel::Navigation, Some(PaneDockSide::Left))
        );
        assert!(
            state.toggle_panel_in_dock(super::ActivePanel::Comments, Some(PaneDockSide::Right))
        );
        assert_eq!(
            state.chrome.pane_layout.left,
            super::ActivePanel::Navigation
        );
        assert_eq!(state.chrome.pane_layout.right, super::ActivePanel::Comments);
        assert!(state.session.comments_pane_open());

        // Detach Comments and open VersionHistory on Right: both session review flags stay true!
        assert!(state.detach_dock_panel(PaneDockSide::Right, (1280.0, 800.0)));
        assert!(state.toggle_panel_in_dock(
            super::ActivePanel::VersionHistory,
            Some(PaneDockSide::Right)
        ));
        assert!(state.session.comments_pane_open());
        assert!(state.session.version_history_pane_open());

        // Closing detached Comments clears only detached + comments_pane_open, keeping Navigation & VersionHistory.
        assert_eq!(
            state.close_detached_pane(),
            Some(super::ActivePanel::Comments)
        );
        assert!(!state.session.comments_pane_open());
        assert!(state.session.version_history_pane_open());
        assert_eq!(
            state.chrome.pane_layout.left,
            super::ActivePanel::Navigation
        );
        assert!(state.chrome.last_detached_bounds.is_some());

        // Persist and reload across startup.
        state.chrome.pane_layout.left_width_px = 315.0;
        state.chrome.pane_layout.right_width_px = 390.0;
        state.sync_and_persist_settings().unwrap();
        let reloaded_settings =
            crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
        let reloaded = DocumentWindowState::from_startup(
            EditorSession::new_blank(SessionConfig::default()).unwrap(),
            profile,
            reloaded_settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        assert_eq!(
            reloaded.chrome.pane_layout.left,
            super::ActivePanel::Navigation
        );
        assert_eq!(
            reloaded.chrome.pane_layout.right,
            super::ActivePanel::VersionHistory
        );
        assert!((reloaded.chrome.pane_layout.left_width_px - 315.0).abs() < 1e-4);
        assert!((reloaded.chrome.pane_layout.right_width_px - 390.0).abs() < 1e-4);
        assert!(reloaded.session.version_history_pane_open());

        // Legacy boolean fallback when left_panel / right_panel are None.
        let legacy = crate::profile::DesktopSettings {
            show_navigation_pane: true,
            show_styles_pane: true,
            ..crate::profile::DesktopSettings::default()
        };
        let legacy_chrome = super::DesktopChromeState::from_settings(&legacy);
        assert_eq!(
            legacy_chrome.pane_layout.left,
            super::ActivePanel::Navigation
        );
        assert_eq!(legacy_chrome.pane_layout.right, super::ActivePanel::Styles);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stage_export_loss_if_lossy_detects_rtf_and_txt_loss() {
        assert!(std::mem::size_of::<ActiveDialog>() <= 2);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-state-export-loss-{nanos}"));
        let profile = ProfilePaths::from_root(root.join("profile"));
        let settings = profile.ensure_initialized().unwrap();
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Header and body" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.equation").unwrap(),
                json!({ "linearText": "a+b=c" }),
            ))
            .unwrap();

        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let txt_path = root.join("out.txt");
        assert!(state.stage_export_loss_if_lossy(&txt_path, "txt"));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::ExportLossPrompt);
        let pending = state.pending_export_loss.as_ref().expect("staged txt loss");
        assert_eq!(pending.format, "txt");
        assert!(!pending.i18n_keys.is_empty());

        state.cancel_pending_export_loss();
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert!(state.pending_export_loss.is_none());

        let hwpx_path = root.join("out.hwpx");
        assert!(state.stage_export_loss_if_lossy(&hwpx_path, "hwpx"));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::ExportLossPrompt);
        let hwpx_pending = state.pending_export_loss.as_ref().expect("staged hwpx export");
        assert_eq!(hwpx_pending.format, "hwpx");
        assert_eq!(hwpx_pending.mode, super::ExportLossMode::Export);
        assert_eq!(hwpx_pending.target_display_name, "out.hwpx");
        assert!(
            hwpx_pending
                .i18n_keys
                .iter()
                .any(|k| k == "exportLoss.loss.mathEquations")
        );
        state.cancel_pending_export_loss();

        assert!(state.stage_lossy_export_with_mode(
            Some(&hwpx_path),
            "hwpx",
            super::ExportLossMode::SaveAs,
        ));
        assert_eq!(
            state.pending_export_loss.as_ref().map(|p| p.mode),
            Some(super::ExportLossMode::SaveAs)
        );
        state.cancel_pending_export_loss();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn toolbar_reorder_toggle_and_reset_persist_across_settings_reload() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-state-tb-{nanos}"));
        let profile = ProfilePaths::from_root(root.join("profile"));
        let settings = profile.ensure_initialized().unwrap();
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        assert!(state.toggle_toolbar_slot("formatting", "text.superscript"));
        assert!(state.reorder_toolbar_slot("formatting", 0, 3));
        assert!(state.reorder_toolbar_slot("qat", 0, 3));

        let reloaded = crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
        let fmt_slots = crate::ui::toolbar_layout::resolve_toolbar_slots(
            "formatting",
            &reloaded.toolbar_layouts,
        );
        assert!(fmt_slots.contains(&"text.superscript"));
        assert_eq!(fmt_slots[2], "styles.gallery");
        assert_eq!(reloaded.qat_slots[2], "file.save");

        state.reset_toolbar_layout("formatting");
        let reloaded_reset =
            crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
        assert!(!reloaded_reset.toolbar_layouts.contains_key("formatting"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reconcile_hidden_features_clears_hidden_panels_dialogs_tab_and_modes() {
        use rocx_contracts::{CommandId, EditorMode, PrintPreviewGrid};

        use crate::feature_groups::FeatureVisibility;
        use crate::profile::DesktopSettings;
        use crate::state::ActivePanel;

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setEditorMode").unwrap(),
                serde_json::json!({ "mode": "reviewing" }),
            ))
            .expect("reviewing mode");
        let mut state = DocumentWindowState::from_startup(
            session,
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-reconcile-vis")),
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state.chrome.active_ribbon_tab = "design";
        state.chrome.active_panel = ActivePanel::Reviewing;
        state.chrome.active_dialog = ActiveDialog::CompareDocuments;
        state.chrome.print_preview.grid = PrintPreviewGrid::BookSpread;
        state.chrome.feature_visibility = FeatureVisibility::minimal();

        state.reconcile_hidden_features();

        assert_eq!(state.chrome.active_ribbon_tab, "home");
        assert_eq!(state.chrome.active_panel, ActivePanel::None);
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert_eq!(state.session.editor_mode(), EditorMode::Editing);
        assert_eq!(state.chrome.print_preview.grid, PrintPreviewGrid::Single);
    }

    #[test]
    fn stage_languages_overview_triggers_on_multilingual_save_and_template_save() {
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-lang-save-hook")),
            crate::profile::DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                serde_json::json!({ "text": "English only" }),
            ))
            .unwrap();
        assert!(!state.stage_languages_overview_if_multilingual(super::LanguageSaveMode::DirectSave));

        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                serde_json::json!({ "text": " Bom dia" }),
            ))
            .unwrap();
        let pid = state.session.selection().anchor().paragraph_id.0;
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("proof.setRunLanguage").unwrap(),
                serde_json::json!({ "paragraphId": pid, "start": 13, "end": 20, "lang": "pt-BR" }),
            ))
            .unwrap();

        assert!(state.stage_languages_overview_if_multilingual(
            super::LanguageSaveMode::SaveAs {
                path: std::path::PathBuf::from("sample.dotx"),
                as_template: true,
            }
        ));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::LanguagesOverview);
        assert!(matches!(
            state.pending_language_save.as_ref().map(|p| &p.mode),
            Some(super::LanguageSaveMode::SaveAs { as_template: true, .. })
        ));

        state.cancel_pending_language_save();
        assert!(state.pending_language_save.is_none());
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    }

    #[test]
    fn reorder_visible_toolbar_slot_maps_visible_indices_past_hidden_slots_and_persists() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-state-vis-reorder-{nanos}"));
        let profile = ProfilePaths::from_root(root.join("profile"));
        let mut settings = profile.ensure_initialized().unwrap();
        // Put a slot hidden under minimal visibility ("comment.new") between visible slots.
        settings.qat_slots = vec![
            "file.save".to_owned(),
            "comment.new".to_owned(),
            "edit.undo".to_owned(),
            "edit.redo".to_owned(),
        ];
        settings.feature_visibility = crate::feature_groups::FeatureVisibility::minimal();
        settings.save(&profile.settings_path()).unwrap();

        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        assert!(!state.reorder_visible_toolbar_slot("unknown", 0, 2));
        assert!(!state.reorder_visible_toolbar_slot("qat", 0, 1));
        assert!(!state.reorder_visible_toolbar_slot("qat", 9, 0));

        // Visible slots are: 0=file.save (raw 0), 1=edit.undo (raw 2), 2=edit.redo (raw 3).
        // Drag visible index 0 to the end (visible_to_idx = 3).
        assert!(state.reorder_visible_toolbar_slot("qat", 0, 3));
        assert_eq!(
            state.chrome.qat_slots,
            vec!["comment.new", "edit.undo", "edit.redo", "file.save"]
        );

        // Drag visible index 2 (file.save, raw 3) before visible index 0 (edit.undo, raw 1).
        assert!(state.reorder_visible_toolbar_slot("qat", 2, 0));
        assert_eq!(
            state.chrome.qat_slots,
            vec!["comment.new", "file.save", "edit.undo", "edit.redo"]
        );

        let reloaded = crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
        assert_eq!(
            reloaded.qat_slots,
            vec!["comment.new", "file.save", "edit.undo", "edit.redo"]
        );
        assert_eq!(
            reloaded.toolbar_layouts.get("qat").unwrap(),
            &reloaded.qat_slots
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
