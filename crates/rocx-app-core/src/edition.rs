#![forbid(unsafe_code)]

//! Open-core edition extension hooks allowing derivative editions to customize startup,
//! fonts, codecs, session policies, and optional UI actions without forking the core app.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rocx_commands::EditorSession;
use rocx_contracts::{DocumentCustomProperty, EditionInfo, SecurityProviders};
use rocx_fonts::FontRegistry;
use rocx_io::FormatRegistry;
use rocx_sandbox::SandboxedDocumentLoader;

use crate::profile::ProfilePaths;

pub use rocx_render::RgbaTile as EditionThumbnail;

/// A background operation on independent documents, never the active editor.
/// Stop between files when the caller drops the lifetime token.
pub struct EditionJob {
    pub label: String,
    pub execute: Box<dyn FnOnce(std::sync::Weak<()>) -> Result<EditionActionResult, String> + Send>,
}

/// A short run of consecutive page previews. A missing image retains its page number.
pub struct EditionThumbnails {
    /// Number of pages in the source.
    pub total: usize,
    /// Content identifier passed back on submission to reject outdated selections.
    pub revision: String,
    /// Straight RGBA pixels for the requested pages.
    pub tiles: Vec<Option<EditionThumbnail>>,
}

/// Background page preview provider for a range field.
pub struct EditionThumbnailSource {
    /// Form field identifying the source.
    pub source: &'static str,
    /// Form field holding the ordered, one-based page range.
    pub range: &'static str,
    /// Parse a range using exactly the same rules as the operation.
    pub parse: fn(&str, usize) -> Option<Vec<usize>>,
    /// Render a batch at a zero-based offset. Stop when the request is dropped.
    pub load:
        Box<dyn FnOnce(usize, std::sync::Weak<()>) -> Result<EditionThumbnails, String> + Send>,
}

/// Localized labels for the optional Document Library action bar and edition-supplied commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditionLibraryBarLabels {
    pub tools_menu: &'static str,
    pub rebuild_index: &'static str,
    pub review_duplicates: &'static str,
    pub reserve_number: &'static str,
    pub edit_metadata: &'static str,
    pub rename_selected: &'static str,
    pub hide_selected: &'static str,
}

/// Shared progress and cancellation handles for a background Document Library task.
#[derive(Clone, Debug, Default)]
pub struct EditionLibraryProgress {
    pub processed: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub total: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Group of documents with identical content hashes reported by duplicate review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionDuplicateGroup {
    pub sha256: String,
    pub paths: Vec<PathBuf>,
}

/// Pair of near-duplicate documents scored by similarity (`0.0..=1.0`).
#[derive(Debug, Clone, PartialEq)]
pub struct EditionNearDuplicate {
    pub left: PathBuf,
    pub right: PathBuf,
    pub similarity: f64,
}

/// Combined exact and near-duplicate report shown inline inside Document Library.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EditionDuplicateReport {
    pub exact: Vec<EditionDuplicateGroup>,
    pub near: Vec<EditionNearDuplicate>,
}

/// Completion payload returned by a background Document Library task.
#[derive(Debug, Clone, PartialEq)]
pub enum EditionLibraryTaskResult {
    IndexRebuilt {
        indexed: usize,
        total: usize,
        message: String,
    },
    DuplicatesFound {
        report: EditionDuplicateReport,
        message: String,
    },
}

/// Background Document Library job with live progress counters and cooperative cancellation.
pub struct EditionLibraryTask {
    pub label: String,
    pub progress: EditionLibraryProgress,
    pub execute: Box<dyn FnOnce() -> Result<EditionLibraryTaskResult, String> + Send>,
}

/// A shortcut to an edition action that uses the current library selection.
pub struct EditionLibraryAction {
    /// Corresponding action in the edition menu.
    pub id: &'static str,
    /// Localized short label for the library toolbar.
    pub label: &'static str,
    /// Localized heading for results in the action dialog.
    pub details: &'static str,
}

/// Edition-supplied document library metadata used for optional sorting columns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditionLibraryDocumentMeta {
    /// Optional trimmed status label for the document.
    pub status: Option<String>,
    /// Sorted list of tags assigned to the document.
    pub tags: Vec<String>,
    /// Catalog owner.
    pub owner: String,
    /// ISO calendar date, empty when unset.
    pub due: String,
}

/// Labels for the optional workspace submenu and rename dialog.
#[derive(Clone, Copy)]
pub struct WorkspaceMenu {
    pub title: &'static str,
    pub new: &'static str,
    pub open: &'static str,
    pub rename: &'static str,
    pub rename_title: &'static str,
    pub rename_name_label: &'static str,
    pub rename_empty_error: &'static str,
    pub rename_duplicate_error: &'static str,
    pub close: &'static str,
}

/// Localized metadata search controls.
pub struct LibrarySearchOptions {
    pub tags: &'static str,
    pub owner: &'static str,
    pub status: &'static str,
    pub due: &'static str,
    pub statuses: Vec<(&'static str, &'static str)>,
}

/// High-level grouping for optional edition-supplied Backstage or menu actions.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditionActionCategory {
    /// Specialized document export or compliance conversion.
    Export = 0,
    /// Encryption, digital signatures, or credential verification.
    Security = 1,
    /// Enterprise policy, governance, or classification actions.
    Governance = 2,
}

/// Selectable choice item for [`EditionFieldKind::Select`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionSelectOption {
    /// Internal option value stored in the submitted field map.
    pub value: String,
    /// User-facing option label displayed in the selector button.
    pub label: String,
}

/// Selectable choice item for [`EditionFieldKind::Radio`] with optional sibling visibility rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionRadioOption {
    /// Internal option value stored in the submitted field map.
    pub value: String,
    /// User-facing option label displayed beside the radio button.
    pub label: String,
    /// Sibling field IDs shown when this option is selected (empty across all options = controls nothing).
    pub visible_fields: Vec<String>,
}

/// A single item available in a preset-based sequence editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionStep {
    /// Stable identifier without colons or commas.
    pub key: String,
    pub label: String,
    /// Localized summary of the input and result.
    pub detail: String,
    /// At most one terminal item can appear, always at the end.
    pub terminal: bool,
    /// Optional parameters shown when this step is part of the selection.
    pub fields: Vec<String>,
}

/// Starter choices and available steps for an ordered sequence field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionSequence {
    /// Each option value is a preset key, a colon and ordered comma-separated step keys.
    pub presets: Vec<EditionSelectOption>,
    pub steps: Vec<EditionStep>,
    pub input_label: String,
    pub reset_label: String,
    pub add_label: String,
}

impl EditionSequence {
    /// Reject obsolete or malformed preferences before exposing any step controls.
    pub fn decode<'a>(&'a self, raw: &str) -> Option<(usize, Vec<&'a EditionStep>)> {
        let (preset, keys) = raw.split_once(':')?;
        let index = self.presets.iter().position(|p| {
            p.value
                .split_once(':')
                .is_some_and(|(key, _)| key == preset)
        })?;
        let mut selected: Vec<&EditionStep> = Vec::new();
        if !keys.is_empty() {
            for key in keys.split(',') {
                if selected.iter().any(|s| s.key == key)
                    || selected.last().is_some_and(|s| s.terminal)
                {
                    return None;
                }
                selected.push(self.steps.iter().find(|s| s.key == key)?);
            }
        }
        Some((index, selected))
    }
}

/// Visual control variant for an [`EditionActionField`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditionFieldKind {
    /// Choose a preset and edit the resulting ordered list.
    Sequence(EditionSequence),
    /// A native multiple-file picker or a single folder. Multiple paths use a JSON array.
    FileSet {
        files_label: String,
        folder_label: String,
        filters: Vec<(String, Vec<String>)>,
    },
    /// Single-line text entry field.
    Text,
    /// Single-line secret/passphrase entry field.
    Secret,
    /// Boolean toggle checkbox (`"true"` / `"false"`).
    Checkbox,
    /// Fixed set of mutually exclusive choices.
    Select {
        /// Available options for this field.
        options: Vec<EditionSelectOption>,
    },
    /// File path input paired with an OS file/save picker (and optional folder shortcut).
    FilePath {
        /// `(label, extensions)` filter tuples passed to the native OS dialog.
        filters: Vec<(String, Vec<String>)>,
        /// When `true`, opens a Save File dialog and enables folder selection with default filename.
        save_mode: bool,
        /// Optional default filename (e.g. `document-assembled.docx`) appended when a folder is picked.
        default_filename: Option<String>,
    },
    /// Directory path input paired with an OS folder picker.
    DirectoryPath,
    /// File or directory path input paired with both OS file and folder pickers.
    FileOrDirectoryPath {
        /// `(label, extensions)` filter tuples passed to the native OS file dialog.
        filters: Vec<(String, Vec<String>)>,
    },
    /// Single-line text entry field paired with an inline action button.
    TextWithAction {
        /// Label shown on the inline action button.
        action_label: String,
        /// Side-panel command ID executed when the button is clicked (keeps the dialog open).
        callback_cmd_id: String,
    },
    /// Mutually exclusive radio button selector that can toggle sibling field visibility.
    Radio {
        /// Available radio choices for this field.
        options: Vec<EditionRadioOption>,
    },
}

/// Single form field rendered in an edition-supplied action dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionActionField {
    /// Field key passed back in [`EditionActionContext::values`].
    pub id: String,
    /// Human-readable label displayed next to the control.
    pub label: String,
    /// Placeholder hint shown when a text field is empty.
    pub placeholder: String,
    /// Field widget kind.
    pub kind: EditionFieldKind,
    /// Initial value seeded when opening the dialog.
    pub default_value: String,
    /// Whether non-empty input is required before execution.
    pub required: bool,
}

/// Metadata describing an interactive edition-supplied desktop or tablet action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionActionDescriptor {
    /// Stable identifier passed to [`EditionHooks::execute_ui_action`].
    pub id: String,
    /// User-facing action title shown in Backstage and dialog header.
    pub label: String,
    /// Short explanatory summary shown inside the action dialog.
    pub description: String,
    /// Logical category used for rail ordering and iconography.
    pub category: EditionActionCategory,
    /// Primary submit button label (for example `"Export"` or `"Apply"`).
    pub submit_label: String,
    /// Parameter fields rendered inside the modal dialog.
    pub fields: Vec<EditionActionField>,
}

/// Single command entry shown in a dialog menu bar and optionally pinned to its toolbar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionActionCommand {
    /// Value written into [`EditionActionChrome::operation_field_id`] when selected.
    pub value: String,
    /// Full label shown in the menu and as the active mode heading.
    pub label: String,
    /// Optional concise label that pins this command to the dialog toolbar.
    pub toolbar_label: Option<String>,
    /// Semantic icon key resolved by the desktop renderer (for example `"search"` or `"save"`).
    pub icon: String,
    /// Insert a visual separator before this item in its dropdown menu.
    pub separator_before: bool,
    /// Execute immediately when chosen from the menu or toolbar (for zero-input actions).
    pub run_immediately: bool,
    /// Field IDs visible when this command is active.
    pub visible_fields: Vec<String>,
    /// Optional contextual label for the primary submit button.
    pub submit_label: Option<String>,
}

/// Logical group of commands rendered as one dropdown menu inside the action dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionActionMenu {
    /// Stable menu element identifier suffix.
    pub id: String,
    /// Short top-level menu bar title (for example `"Organize"`).
    pub label: String,
    /// Ordered commands inside this dropdown menu.
    pub items: Vec<EditionActionCommand>,
}

/// Conditional visibility rule for an [`EditionActionField`] based on another field's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionFieldVisibilityRule {
    /// Identifier of the controlled [`EditionActionField`].
    pub field_id: String,
    /// Identifier of the controlling [`EditionActionField`].
    pub depends_on_field: String,
    /// Values of [`Self::depends_on_field`] for which [`Self::field_id`] is visible.
    pub allowed_values: Vec<String>,
}

/// Trigger that displays the host Regex Quick Reference button beside an [`EditionFieldKind::Text`] field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionFieldRegexHelp {
    /// Identifier of the text [`EditionActionField`] that receives the inline help button.
    pub field_id: String,
    /// Identifier of the controlling [`EditionActionField`].
    pub depends_on_field: String,
    /// Value of [`Self::depends_on_field`] that activates the regex help button.
    pub equals_value: String,
}

/// Optional in-dialog menu bar, toolbar, and per-mode field visibility configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionActionChrome {
    /// Identifier of the [`EditionActionField`] updated when a menu/toolbar command is picked.
    pub operation_field_id: String,
    /// Ordered menus rendered across the dialog menu bar.
    pub menus: Vec<EditionActionMenu>,
    /// Field IDs backed by a calendar date picker (`YYYY-MM-DD`) in addition to raw text.
    pub date_fields: Vec<String>,
    /// Conditional visibility rules evaluated against current field values.
    pub field_visibility_rules: Vec<EditionFieldVisibilityRule>,
    /// Inline Regex Quick Reference button triggers attached to text fields.
    pub regex_help_triggers: Vec<EditionFieldRegexHelp>,
}

impl EditionActionChrome {
    fn resolved_field_value<'a>(
        action: &'a EditionActionDescriptor,
        values: &'a BTreeMap<String, String>,
        field_id: &str,
    ) -> &'a str {
        if let Some(val) = values.get(field_id) {
            return val.as_str();
        }
        action
            .fields
            .iter()
            .find(|f| f.id == field_id)
            .map_or("", |f| f.default_value.as_str())
    }

    /// Finds the command matching `value`, if present in any menu.
    #[must_use]
    pub fn find_command(&self, value: &str) -> Option<&EditionActionCommand> {
        self.menus
            .iter()
            .flat_map(|menu| menu.items.iter())
            .find(|item| item.value == value)
    }

    /// Returns all commands pinned to the toolbar in menu declaration order.
    #[must_use]
    pub fn toolbar_commands(&self) -> Vec<&EditionActionCommand> {
        self.menus
            .iter()
            .flat_map(|menu| menu.items.iter())
            .filter(|item| item.toolbar_label.is_some())
            .collect()
    }

    /// Returns `true` when `field_id` should render with a calendar date picker (`YYYY-MM-DD`).
    #[must_use]
    pub fn is_date_field(&self, field_id: &str) -> bool {
        self.date_fields.iter().any(|id| id == field_id)
    }

    /// Returns `true` when every [`EditionFieldVisibilityRule`] targeting `field_id` is satisfied.
    #[must_use]
    pub fn is_field_visible_for_rules(
        &self,
        action: &EditionActionDescriptor,
        values: &BTreeMap<String, String>,
        field_id: &str,
    ) -> bool {
        self.field_visibility_rules
            .iter()
            .filter(|rule| rule.field_id == field_id)
            .all(|rule| {
                let current = Self::resolved_field_value(action, values, &rule.depends_on_field);
                rule.allowed_values.iter().any(|allowed| allowed == current)
            })
    }

    /// Returns `true` when any [`EditionFieldRegexHelp`] trigger targeting `field_id` is active.
    #[must_use]
    pub fn shows_regex_help(
        &self,
        action: &EditionActionDescriptor,
        values: &BTreeMap<String, String>,
        field_id: &str,
    ) -> bool {
        self.regex_help_triggers
            .iter()
            .filter(|trigger| trigger.field_id == field_id)
            .any(|trigger| {
                let current = Self::resolved_field_value(action, values, &trigger.depends_on_field);
                current == trigger.equals_value
            })
    }
}

/// Compact indicator chip contributed to the status bar by [`EditionHooks`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionStatusBadge {
    /// Stable element identifier suffix for UI rendering.
    pub id: String,
    /// Concise status bar label text.
    pub label: String,
    /// Hover tooltip text.
    pub tooltip: String,
    /// Optional [`EditionActionDescriptor::id`] opened when clicking the badge.
    pub action_id: Option<String>,
}

/// Mutable execution context passed to [`EditionHooks::execute_ui_action`].
pub struct EditionActionContext<'a> {
    /// Active editor session for the focused window.
    pub session: &'a mut EditorSession,
    /// Resolved application profile paths.
    pub profile: &'a ProfilePaths,
    /// Submitted field values keyed by [`EditionActionField::id`].
    pub values: &'a BTreeMap<String, String>,
}

/// Result returned by [`EditionHooks::execute_ui_action`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditionActionOutcome {
    /// Concise summary message shown in the modal result box and status banner.
    pub status_message: String,
    /// Additional diagnostic or verification detail lines shown inside the modal dialog.
    pub details: Vec<String>,
    /// Optional updated `.docx`/`.dotx` package bytes to reload into the active session.
    pub updated_docx_bytes: Option<Vec<u8>>,
    /// Optional `.workspace` file path requested to launch in a new SDI window.
    pub spawn_workspace_path: Option<PathBuf>,
    /// When `true`, closes the action dialog automatically after a successful execution.
    pub close_on_success: bool,
    /// Optional text copied directly to the OS clipboard on success.
    pub copy_to_clipboard: Option<String>,
    /// Optional document path to open in the editor on success.
    pub open_document_path: Option<PathBuf>,
}

/// Generic workspace configuration supplied by [`EditionHooks::resolve_workspace_startup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionWorkspaceContext {
    /// Path to the `.workspace` definition file backing this window.
    pub workspace_path: PathBuf,
    /// Stable opaque identifier used to isolate per-workspace caches and storage.
    pub workspace_id: String,
    /// Human-readable workspace name for window chrome and status badges.
    pub display_name: String,
    /// Sparse JSON settings overrides merged over global `settings.json`.
    pub settings_overrides: serde_json::Map<String, serde_json::Value>,
    /// Workspace-specific serialized document library settings (`None` starts empty).
    pub document_library: Option<serde_json::Value>,
    /// Isolated thumbnail disk cache directory owned by this workspace.
    pub thumbnails_dir: PathBuf,
}

/// Optional row-level follow-up action rendered on an [`EditionActionResultItem`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditionResultAction {
    /// Apply these values to the current form locally, without executing the action.
    pub fill_form: bool,
    /// Prompt before running this action. The chosen destination is passed as `save_path`.
    /// Cancelling leaves the preview and field values intact.
    pub save_as: Option<PathBuf>,
    /// When `Some`, copies this text directly to the OS clipboard without invoking the backend.
    pub copy_text: Option<String>,
    /// Button label (for example `"Jump to"` or `"Apply Heading1"`).
    pub label: String,
    /// Field overrides merged into dialog values when executing this action.
    pub values: BTreeMap<String, String>,
    /// Render with primary emphasis instead of outline style.
    pub primary: bool,
    /// Scroll the workspace viewport to reveal the active editor selection after success.
    pub reveal_selection: bool,
    /// Optional one-based page number to jump to directly after executing.
    pub jump_to_page: Option<usize>,
}

/// Structured selectable row rendered in the edition action dialog's results list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditionActionResultItem {
    /// Stable identifier within the current result set (for row selection tracking).
    pub id: String,
    /// Short uppercase badge text (for example `"WARNING"`, `"ERROR"`, `"INFO"`, `"SKIP"`).
    pub badge: String,
    /// Semantic badge tone key (`"error"`, `"warning"`, `"info"`, or `"muted"`).
    pub tone: String,
    /// Primary row title (for example a rule identifier).
    pub title: String,
    /// Right-aligned location label (for example story/paragraph or page).
    pub location: String,
    /// Main explanatory message line.
    pub message: String,
    /// Optional quoted passage excerpt or evidence snippet.
    pub evidence: Option<String>,
    /// Optional category key used to build summary filter chips.
    pub category: Option<String>,
    /// Optional display label for [`Self::category`].
    pub category_label: Option<String>,
    /// Optional row-level action buttons (for example `"Jump to"` or `"Apply Heading1"`).
    pub actions: Vec<EditionResultAction>,
}

/// Generic host modal dialog that an edition action can request to open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditionHostDialog {
    PageSetup,
    PrivacyInspector,
    DocumentProperties,
    Language,
    ManageSources,
    ImageProperties,
    ShapeProperties,
    ContentControl,
    Bookmark,
    CrossReference,
    Hyperlink,
    ManageStyles,
    Paragraph,
    TableProperties,
}

/// Generic host docked side panel that an edition action can request to open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditionHostPanel {
    Comments,
    Styles,
    StyleInspector,
    ImageSettings,
    TableSettings,
    Reviewing,
    Navigation,
}

/// Host UI surface (dialog or docked side panel) requested by an [`EditionActionResult`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditionHostTarget {
    Dialog(EditionHostDialog),
    Panel(EditionHostPanel),
}

/// Highlight and tooltip overlay range returned by an edition action (e.g., Quality Inspector).
///
/// Coordinates for explicit rectangles are stored in integer millipoints so [`EditionActionResult`]
/// remains `Eq`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditionHighlightRange {
    /// OPC part path for text/paragraph highlights.
    pub part_id: Option<String>,
    /// Canonical paragraph `NodeId` raw value for text/paragraph highlights.
    pub paragraph_id: Option<u64>,
    /// Half-open UTF-16 start offset within the paragraph's final projection.
    pub start_utf16: usize,
    /// Half-open UTF-16 end offset within the paragraph's final projection.
    pub end_utf16: usize,
    /// Zero-based page index for page- or object-scoped layout highlights.
    pub page_index: Option<usize>,
    /// Optional explicit highlight rectangle `[x0, y0, x1, y1]` in millipoints (`pt * 1000`).
    pub rect_milli_pt: Option<[i32; 4]>,
    /// Semantic highlight tone (`"error"`, `"warning"`, or `"info"`).
    pub tone: String,
    /// Tooltip text displayed when hovering or jumping to this highlight.
    pub tooltip: String,
    /// When `true`, displays a floating callout tooltip immediately upon navigation.
    pub primary: bool,
}

impl EditionHighlightRange {
    /// Converts a `[x0, y0, x1, y1]` rectangle in points to clamped integer millipoints.
    #[must_use]
    pub fn rect_to_milli_pt(rect: [f64; 4]) -> [i32; 4] {
        rect.map(|v| {
            if v.is_finite() {
                (v * 1000.0)
                    .round()
                    .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
            } else {
                0
            }
        })
    }

    /// Returns the explicit highlight rectangle in points, if present.
    #[must_use]
    pub fn rect_pt(&self) -> Option<[f64; 4]> {
        self.rect_milli_pt.map(|r| r.map(|v| f64::from(v) / 1000.0))
    }
}

/// Combined outcome and optional structured result rows returned by [`EditionHooks::execute_ui_action_result`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditionActionResult {
    /// Standard outcome summary, detail lines, and optional updated document bytes.
    pub outcome: EditionActionOutcome,
    /// Optional structured, selectable rows rendered instead of plain `details` text lines.
    pub items: Vec<EditionActionResultItem>,
    /// Optional canvas highlights and tooltips to display on the workspace document.
    pub highlights: Vec<EditionHighlightRange>,
    /// Optional host dialog or side panel to open after executing the action.
    pub open_host_target: Option<EditionHostTarget>,
}

/// Optional activation prompt descriptor returned by [`EditionHooks::about_license_prompt`]
/// when the edition supports importing a license artifact from the About dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionLicensePrompt {
    /// Button label shown in the About dialog (for example `"I have a license..."`).
    pub button_label: String,
    /// Native file picker title (for example `"Select License File (.rocxlic)"`).
    pub file_dialog_title: String,
    /// Optional explanatory hint shown above the button (for example invalid or expired license).
    pub status_hint: Option<String>,
}

/// Single toolbar command button inside a generic edition side panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionSidePanelToolbarItem {
    pub id: String,
    pub label: String,
    pub tooltip: String,
    pub icon: String,
}

/// Draggable item (e.g., datasource field) rendered in an edition side panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionSidePanelDragItem {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub insert_text: String,
    pub badge: Option<String>,
}

/// Row-level action button rendered on an [`EditionSidePanelListItem`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionSidePanelItemAction {
    pub id: String,
    pub label: String,
    pub icon: Option<String>,
    pub primary: bool,
}

/// Structured list row rendered inside an edition side panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionSidePanelListItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub badge: Option<String>,
    pub tone: Option<String>,
    pub actions: Vec<EditionSidePanelItemAction>,
}

/// Content variant for an [`EditionSidePanelSection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditionSidePanelSectionKind {
    Summary {
        lines: Vec<String>,
    },
    DraggableList {
        items: Vec<EditionSidePanelDragItem>,
        empty_hint: String,
    },
    ActionList {
        items: Vec<EditionSidePanelListItem>,
        empty_hint: String,
    },
    Diagnostics {
        status: Option<String>,
        warnings: Vec<String>,
        errors: Vec<String>,
        items: Vec<EditionActionResultItem>,
    },
}

/// Logical section inside an [`EditionSidePanelDescriptor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionSidePanelSection {
    pub id: String,
    pub title: String,
    pub kind: EditionSidePanelSectionKind,
}

/// Metadata describing an edition-supplied right/left dockable side panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionSidePanelDescriptor {
    pub id: String,
    pub title: String,
    pub toolbar: Vec<EditionSidePanelToolbarItem>,
    pub sections: Vec<EditionSidePanelSection>,
}

/// Follow-up UI effect requested by [`EditionHooks::execute_side_panel_command`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditionSidePanelEffect {
    /// Open an OS file/save/folder picker and invoke `callback_cmd_id` with `value` = selected path.
    PickPath {
        callback_cmd_id: String,
        title: String,
        filters: Vec<(String, Vec<String>)>,
        save_mode: bool,
        directory_only: bool,
        default_filename: Option<String>,
    },
    /// Open an [`EditionActionDescriptor`] prompt dialog; submitting invokes `callback_cmd_id`.
    OpenPrompt {
        descriptor: EditionActionDescriptor,
        callback_cmd_id: String,
    },
    /// Open the Document Properties dialog for the active document (`None`) or an external `.docx`.
    OpenDocumentProperties { target_path: Option<PathBuf> },
    /// Refresh the active editor canvas selection/IME state after session mutations.
    RefreshSession,
}

/// Outcome returned by [`EditionHooks::execute_side_panel_command`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditionSidePanelOutcome {
    pub status_message: Option<String>,
    pub effect: Option<EditionSidePanelEffect>,
}

/// Extra edition-defined field rendered inside the Document Properties dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionDocumentPropertyField {
    pub key: String,
    pub label: String,
    pub placeholder: String,
    pub hint: String,
    pub value: String,
}

/// Payload carried when dragging a field chip from an edition side panel onto the canvas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionFieldDragPayload {
    pub insert_text: String,
    pub display_label: String,
}

/// Extension hooks allowing derivative editions (such as `Rocx Pro`) to customize startup,
/// fonts, codecs, session policies, and optional UI actions without forking the core app.
pub trait EditionHooks: Send + Sync + 'static {
    /// Returns metadata describing this edition's identity and enabled capabilities.
    fn edition(&self) -> EditionInfo {
        EditionInfo::COMMUNITY
    }

    /// Returns optional edition-specific lines displayed below the version info in the About dialog
    /// (empty for default Community builds).
    fn about_info_lines(&self, _profile: &ProfilePaths) -> Vec<String> {
        Vec::new()
    }

    /// Returns an optional license import prompt displayed in the About dialog when no valid
    /// license is active (`None` for Community builds or already-licensed builds).
    fn about_license_prompt(&self, _profile: &ProfilePaths) -> Option<EditionLicensePrompt> {
        None
    }

    /// Validates and installs raw license file contents into the writable application profile
    /// folder, returning a user-facing confirmation message on success.
    fn install_license_bytes(
        &self,
        _profile: &ProfilePaths,
        _bytes: &[u8],
    ) -> Result<String, String> {
        Err("license import is not supported in this build".to_owned())
    }

    /// Reads, validates, and copies a selected license file into the writable application profile
    /// folder, returning a user-facing confirmation message on success.
    fn install_license_file(
        &self,
        _profile: &ProfilePaths,
        _source_path: &Path,
    ) -> Result<String, String> {
        Err("license import is not supported in this build".to_owned())
    }

    /// Runs early startup validation or initialization against the resolved user profile.
    fn on_startup(&self, _profile: &ProfilePaths) -> Result<(), String> {
        Ok(())
    }

    /// Registers additional bundled or licensed font faces before startup document layout runs.
    fn register_fonts(&self, _registry: &mut FontRegistry) {}

    /// Registers additional document importers or exporters on the session's [`FormatRegistry`].
    fn configure_formats(&self, _registry: &mut FormatRegistry) {}

    /// Configures open-core [`SecurityProviders`] (encryption, protection password verification,
    /// and digital signatures). Default is a fail-closed Community no-op.
    fn configure_security_providers(&self, _providers: &mut SecurityProviders) {}

    /// Configures the [`SandboxedDocumentLoader`] used for out-of-process document imports.
    fn configure_sandbox_loader(&self, _loader: &mut SandboxedDocumentLoader) {}

    /// Overrides the template for new documents only.
    fn mandatory_template(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// Initializes a newly created document before interactive editing starts.
    fn prepare_new_document(&self, _session: &mut EditorSession) -> Result<(), String> {
        Ok(())
    }

    /// Applies edition-specific runtime policies or proofing extensions to the [`EditorSession`].
    fn configure_session(&self, _session: &mut EditorSession) {}

    /// Returns interactive UI actions exposed by this edition (empty for default builds).
    fn ui_actions(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
    ) -> Vec<EditionActionDescriptor> {
        Vec::new()
    }

    /// Optionally run an action off the UI thread, including a confirmed follow-up.
    fn background_action(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
        _id: &str,
        _values: &BTreeMap<String, String>,
    ) -> Option<EditionJob> {
        None
    }

    /// Optional periodic background maintenance job (for example scheduled tasks
    /// or automatic recovery). Never mutates the active editor document.
    fn scheduled_background_task(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
    ) -> Option<EditionJob> {
        None
    }

    /// Optional visual page selector. Defer I/O and decoding to the returned job.
    fn ui_action_thumbnails(
        &self,
        _session: &EditorSession,
        _action_id: &str,
        _values: &BTreeMap<String, String>,
    ) -> Option<EditionThumbnailSource> {
        None
    }

    /// Opt-in recent field values, newest first. Called on open and after success,
    /// never when building menus or rendering a frame.
    fn ui_action_history(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
        _action_id: &str,
    ) -> BTreeMap<String, Vec<String>> {
        BTreeMap::new()
    }

    /// Contextual forms may be callable without being standalone ribbon tools.
    fn show_in_ribbon_tools(&self, _action_id: &str) -> bool {
        true
    }

    /// Populate document-specific fields once, when the desktop opens the form.
    fn prepare_ui_action(&self, _session: &EditorSession, _action: &mut EditionActionDescriptor) {}

    /// Localized heading for a form's result section.
    fn action_details_heading(&self, session: &EditorSession, id: &str) -> &'static str {
        self.library_action(session)
            .filter(|entry| entry.id == id)
            .map_or("Details", |entry| entry.details)
    }

    /// Optional in-dialog menu bar and toolbar chrome for multi-operation action forms.
    fn action_chrome(&self, _session: &EditorSession, _id: &str) -> Option<EditionActionChrome> {
        None
    }

    /// Returns `true` when opening `id` should run the action immediately to populate results.
    fn auto_run_ui_action(&self, _session: &EditorSession, _id: &str) -> bool {
        false
    }

    /// Returns `true` when opening `id` should host the action in an independent modeless window
    /// that stays open when other dialogs are invoked from it or from the workspace.
    fn action_uses_modeless_window(&self, _session: &EditorSession, _id: &str) -> bool {
        false
    }

    /// Returns the subset of interactive actions also offered in the Classic Tools menu.
    /// The desktop resolves the action ID against live UI actions again on activation.
    fn tools_menu_actions(&self, _session: &EditorSession) -> Vec<EditionActionDescriptor> {
        Vec::new()
    }

    /// Returns an optional action for the document library toolbar.
    fn library_action(&self, _session: &EditorSession) -> Option<EditionLibraryAction> {
        None
    }

    /// Returns localized action-bar labels when edition-specific Document Library tools are enabled.
    fn library_bar_labels(&self, _session: &EditorSession) -> Option<EditionLibraryBarLabels> {
        None
    }

    /// Returns the action ID for the focused "Edit Metadata…" dialog, when supported.
    fn library_metadata_action_id(&self, _session: &EditorSession) -> Option<&'static str> {
        None
    }

    /// Returns the action ID for the document number reservations dialog, when supported.
    fn library_numbers_action_id(&self, _session: &EditorSession) -> Option<&'static str> {
        None
    }

    /// Starts a cancellable background full-text index rebuild for `paths`.
    fn start_library_index_rebuild(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
        _paths: Vec<PathBuf>,
    ) -> Option<EditionLibraryTask> {
        None
    }

    /// Starts a cancellable background duplicate review across `paths`.
    fn start_library_duplicate_scan(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
        _paths: Vec<PathBuf>,
    ) -> Option<EditionLibraryTask> {
        None
    }

    /// Reconciles edition catalog, index, reservation, and reference records after files are renamed.
    fn on_library_files_renamed(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
        _renamed: &[(PathBuf, PathBuf)],
    ) -> Result<(), String> {
        Ok(())
    }

    /// Returns incoming reference paths warning about renaming each target path in `paths`.
    fn library_rename_broken_references(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
        _paths: &[PathBuf],
    ) -> BTreeMap<PathBuf, Vec<PathBuf>> {
        BTreeMap::new()
    }

    /// Returns true when this edition provides per-document library Status and Tags metadata
    /// for sorting.
    fn supports_library_status_tags_sort(&self, _session: &EditorSession) -> bool {
        false
    }

    /// Fetches Status and Tags metadata for the given library document paths.
    fn library_document_metadata(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
        _paths: &[PathBuf],
    ) -> BTreeMap<PathBuf, EditionLibraryDocumentMeta> {
        BTreeMap::new()
    }

    /// Runs a library action. The optional path filter narrows the existing folder scan.
    fn execute_library_action(
        &self,
        _ctx: EditionActionContext<'_>,
        _selected: &[PathBuf],
        _filter: &mut Option<BTreeSet<PathBuf>>,
    ) -> Result<EditionActionOutcome, String> {
        Err("library action is not supported in this build".to_owned())
    }

    /// Returns compact status bar badges for the active document/session (empty for default builds).
    fn status_badges(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
    ) -> Vec<EditionStatusBadge> {
        Vec::new()
    }

    /// Executes an interactive action previously returned by [`Self::ui_actions`].
    fn execute_ui_action(
        &self,
        _action_id: &str,
        _ctx: EditionActionContext<'_>,
    ) -> Result<EditionActionOutcome, String> {
        Err("edition action is not supported in this build".to_owned())
    }

    /// Executes an interactive action and optionally returns structured, selectable result rows.
    fn execute_ui_action_result(
        &self,
        action_id: &str,
        ctx: EditionActionContext<'_>,
    ) -> Result<EditionActionResult, String> {
        Ok(EditionActionResult {
            outcome: self.execute_ui_action(action_id, ctx)?,
            items: Vec::new(),
            highlights: Vec::new(),
            open_host_target: None,
        })
    }

    /// Executes a Document Library contextual UI action with the currently selected library paths.
    fn execute_library_ui_action_result(
        &self,
        action_id: &str,
        ctx: EditionActionContext<'_>,
        _selected: &[PathBuf],
    ) -> Result<EditionActionResult, String> {
        self.execute_ui_action_result(action_id, ctx)
    }

    /// Optional localized search fields for catalog metadata.
    fn library_search_options(&self, _session: &EditorSession) -> Option<LibrarySearchOptions> {
        None
    }

    /// Workspace commands available to this session.
    fn workspace_menu(&self, _session: &EditorSession) -> Option<WorkspaceMenu> {
        None
    }

    /// Read workspace history when opening the submenu.
    fn known_workspaces(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
    ) -> Result<Vec<(String, PathBuf)>, String> {
        Ok(Vec::new())
    }

    /// Create an empty workspace or validate one selected for a new SDI window.
    fn prepare_workspace_window(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
        _path: Option<&Path>,
    ) -> Result<PathBuf, String> {
        Err(String::new())
    }

    /// Detach the edition's workspace storage from the current window.
    fn close_workspace(&self, _session: &EditorSession) -> Result<(), String> {
        Ok(())
    }

    /// Renames the active `.workspace` profile at `path` to `new_name` and returns the trimmed name.
    fn rename_workspace(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
        _path: &Path,
        _new_name: &str,
    ) -> Result<String, String> {
        Err(String::new())
    }

    /// Returns optional edition-supplied entries displayed in the File menu / Backstage rail.
    fn file_menu_actions(&self, _session: &EditorSession) -> Vec<EditionActionDescriptor> {
        Vec::new()
    }

    /// Returns a File command only when it can run without collecting form values.
    /// Interactive entries use the profile-aware descriptor from [Self::ui_actions].
    fn immediate_file_action(
        &self,
        session: &EditorSession,
        id: &str,
    ) -> Option<EditionActionDescriptor> {
        self.file_menu_actions(session)
            .into_iter()
            .find(|action| action.id == id && action.fields.is_empty())
    }

    /// Returns an optional bracketed hint shown beside the filename in the window title.
    fn window_title_hint(&self, _session: &EditorSession) -> Option<String> {
        None
    }

    /// Returns `true` when activating `id` should open [`ActivePanel::EditionSidePanel`]
    /// instead of a modal [`ActiveDialog::EditionAction`].
    fn action_opens_side_panel(&self, _session: &EditorSession, _id: &str) -> bool {
        false
    }

    /// Returns the live descriptor for the edition-supplied side panel, if available.
    fn side_panel_descriptor(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
    ) -> Option<EditionSidePanelDescriptor> {
        None
    }

    /// Executes a toolbar, row, or callback command inside the edition side panel.
    fn execute_side_panel_command(
        &self,
        _panel_id: &str,
        _cmd_id: &str,
        _ctx: EditionActionContext<'_>,
    ) -> Result<EditionSidePanelOutcome, String> {
        Err("edition side panel is not supported in this build".to_owned())
    }

    /// Returns optional extra fields rendered inside the Document Properties dialog.
    /// `external_custom_props` is `Some` when inspecting a linked `.docx` on disk.
    fn document_properties_extra_fields(
        &self,
        _session: &EditorSession,
        _external_custom_props: Option<&[DocumentCustomProperty]>,
    ) -> Vec<EditionDocumentPropertyField> {
        Vec::new()
    }

    /// Validates an extra Document Properties field before persisting to `docProps/custom.xml`.
    fn validate_document_property_extra(&self, _key: &str, _value: &str) -> Result<(), String> {
        Ok(())
    }

    /// Resolves and activates a workspace definition for startup when launched with `--workspace`.
    fn resolve_workspace_startup(
        &self,
        _profile: &ProfilePaths,
        _workspace_path: &Path,
    ) -> Result<Option<EditionWorkspaceContext>, String> {
        Ok(None)
    }

    /// Persists sparse workspace settings overrides and workspace-specific document library state.
    fn persist_workspace_settings(
        &self,
        _profile: &ProfilePaths,
        _workspace_path: &Path,
        _settings_overrides: &serde_json::Map<String, serde_json::Value>,
        _document_library: Option<&serde_json::Value>,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Clears all sparse settings overrides for the active workspace, reverting to global defaults.
    fn reset_workspace_settings(
        &self,
        _profile: &ProfilePaths,
        _workspace_path: &Path,
    ) -> Result<(), String> {
        Ok(())
    }
}

/// Default no-op [`EditionHooks`] implementation used by the MIT Community edition.
#[derive(Debug, Default, Clone, Copy)]
pub struct CommunityHooks;

impl EditionHooks for CommunityHooks {}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod library_meta_tests {
    use std::path::PathBuf;

    use rocx_commands::{EditorSession, SessionConfig};

    use super::{CommunityHooks, EditionHooks, EditionLibraryDocumentMeta};
    use crate::profile::ProfilePaths;

    #[test]
    fn community_hooks_disable_library_status_tags_sort_and_return_empty_metadata() {
        let hooks = CommunityHooks;
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-lib-meta-test"));
        let paths = [PathBuf::from("a.docx")];

        assert!(!hooks.supports_library_status_tags_sort(&session));
        assert!(!hooks.action_uses_modeless_window(&session, "any.action"));
        assert!(hooks.library_bar_labels(&session).is_none());
        assert!(hooks.library_metadata_action_id(&session).is_none());
        assert!(hooks.library_numbers_action_id(&session).is_none());
        assert!(
            hooks
                .start_library_index_rebuild(&session, &profile, Vec::new())
                .is_none()
        );
        assert!(
            hooks
                .start_library_duplicate_scan(&session, &profile, Vec::new())
                .is_none()
        );
        assert!(
            hooks
                .library_rename_broken_references(&session, &profile, &paths)
                .is_empty()
        );
        assert!(
            hooks
                .on_library_files_renamed(&session, &profile, &[])
                .is_ok()
        );
        assert!(
            hooks
                .scheduled_background_task(&session, &profile)
                .is_none()
        );
        assert!(
            hooks
                .library_document_metadata(&session, &profile, &paths)
                .is_empty()
        );
        assert_eq!(
            EditionLibraryDocumentMeta::default(),
            EditionLibraryDocumentMeta {
                status: None,
                tags: Vec::new(),
                owner: String::new(),
                due: String::new(),
            }
        );
    }
}
