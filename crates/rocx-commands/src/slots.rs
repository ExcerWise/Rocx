//! Shared UI-free `SlotId` chrome registry for Modern Ribbon and Classic Menus/Toolbars.

use std::collections::BTreeSet;

use rocx_contracts::{
    CommandId, DocumentViewMode, NodeId, PageSpreadMode, ParagraphComposerMode, SlotId,
};
use rocx_i18n::{TextDirection, catalog};
use rocx_layout::ParagraphAlignment;
use rocx_store::{
    HeaderFooterKind, HeaderFooterType, ListKind, NodeKind, OoxmlElement, ShapeSummary, StoryScope,
    XmlNamespace, ops::find_element_in_part, read_barcode_spec, read_embedded_object_summary,
    read_paragraph_composer, read_section_hf_state, read_shape_summary, read_smartart_spec,
    settings_part_id,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::formatting::{
    build_cascade, extract_paragraph_num_pr, num_id_list_kind, resolve_para_with_cascade,
};
use crate::commands::structure::{active_hf_section_and_slot, active_sdt_id, selection_in_table};
use crate::commands::{CommandOutcome, CommandRequest, story_part, story_part_and_id};
use crate::error::CommandError;
use crate::session::{ChromeMode, EditorSession};

/// How a chrome control dispatches to the engine or UI host (never encodes static disabled state).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SlotDispatchKind {
    /// Dispatches one fixed canonical command (with optional preset JSON parameters).
    Command,
    /// Dispatches a parameterized command taking a caller-supplied value.
    Value,
    /// Dispatches `file.save` or `file.saveAs` document persistence.
    Save,
    /// Dispatches host-assisted file open or media/template loading.
    Load,
    /// Dispatches non-destructive format export (`file.export`).
    Export,
    /// Opens a modal dialog or side panel in the UI host.
    Dialog,
    /// Switches top-level desktop UI chrome mode or interface direction.
    ModeToggle,
}

/// Visual widget shape expected for a chrome slot across adapters.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SlotShape {
    /// Standard clickable or toggle icon/label button.
    Icon,
    /// Numeric or preset stepper with decrement/increment controls.
    Stepper,
    /// Labelled dropdown or combo picker.
    Dropdown,
    /// Split color button pairing primary color apply with a color swatch palette.
    ColorSplit,
}

/// Selection context required for contextual Ribbon tabs and context-sensitive slots.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ContextKind {
    /// Active when caret or selection is inside a table.
    Table,
    /// Active when an inline or floating raster picture (`pic:pic`) is selected.
    Picture,
    /// Active when editing a header or footer story.
    HeaderFooter,
    /// Active when caret or selection sits inside an OMML equation.
    Equation,
    /// Active when a DrawingML vector shape or text box (`wps:wsp`) is selected.
    Shape,
}

/// Static chrome control descriptor keyed by stable [`SlotId`].
///
/// Descriptors specify ONLY presentation and dispatch routing; live availability (`enabled`,
/// `active`, `reason_key`, `disabled_reason`) is computed solely by [`slot_state`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SlotDescriptor {
    /// Stable public `SlotId` string (for example `"text.bold"`, `"font.family"`).
    pub id: &'static str,
    /// Dispatch mechanism used when activating this control.
    pub dispatch: SlotDispatchKind,
    /// Visual widget shape.
    pub shape: SlotShape,
    /// Localization key in `rocx-i18n` for the control's accessible label.
    pub label_key: &'static str,
    /// Optional localization key in `rocx-i18n` for tooltip / detailed help.
    pub tooltip_key: Option<&'static str>,
    /// Canonical `CommandId` registered in `CommandRegistry`, or `None` when unwired.
    pub command: Option<&'static str>,
    /// Optional contextual scope (`Table` or `Picture`).
    pub context: Option<ContextKind>,
}

impl SlotDescriptor {
    /// Constructs a validated [`SlotId`] for this descriptor.
    #[must_use]
    pub fn slot_id(&self) -> SlotId {
        SlotId::new(self.id).expect("SLOT_REGISTRY ids are valid SlotIds")
    }

    /// Constructs a validated [`CommandId`] when [`Self::command`] is `Some`.
    #[must_use]
    pub fn command_id(&self) -> Option<CommandId> {
        self.command
            .map(|cmd| CommandId::new(cmd).expect("SLOT_REGISTRY commands are valid CommandIds"))
    }
}

const fn slot(
    id: &'static str,
    dispatch: SlotDispatchKind,
    shape: SlotShape,
    label_key: &'static str,
    tooltip_key: Option<&'static str>,
    command: Option<&'static str>,
    context: Option<ContextKind>,
) -> SlotDescriptor {
    SlotDescriptor {
        id,
        dispatch,
        shape,
        label_key,
        tooltip_key,
        command,
        context,
    }
}

/// Live engine-derived availability and toggle state for one [`SlotId`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SlotState {
    /// `true` when activating the slot is currently permitted by the engine.
    pub enabled: bool,
    /// `true` when the slot represents an active formatting/mode state at the selection.
    pub active: bool,
    /// `rocx-i18n` key explaining why `enabled` is `false`, if any.
    pub reason_key: Option<&'static str>,
    /// Localized disabled reason resolved for the session's active locale.
    pub disabled_reason: String,
}

/// One labeled group inside a Modern Word Ribbon tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RibbonGroup {
    /// Stable group identifier.
    pub id: &'static str,
    /// Localization key in `rocx-i18n` for the group caption.
    pub label_key: &'static str,
    /// Ordered `SlotId`s belonging to this group.
    pub slots: &'static [&'static str],
}

/// One tab in the Modern Word Ribbon (including File Backstage and contextual tabs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RibbonTab {
    /// Stable tab identifier.
    pub id: &'static str,
    /// Localization key in `rocx-i18n` for the tab header.
    pub label_key: &'static str,
    /// `true` for the File Backstage action view.
    pub is_backstage: bool,
    /// Optional contextual requirement (`Table` or `Picture`).
    pub context: Option<ContextKind>,
    /// Ordered ribbon groups rendered inside this tab.
    pub groups: &'static [RibbonGroup],
}

/// One entry inside a Classic Word 2010 dropdown menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ClassicMenuItem {
    /// Menu action/toggle/dialog referencing a [`SlotDescriptor`] in [`SLOT_REGISTRY`].
    Slot(&'static str),
    /// Visual divider rule between menu sections.
    Separator,
    /// Nested submenu with its own localized label and child entries.
    Submenu {
        /// Localization key in `rocx-i18n` for the submenu item.
        label_key: &'static str,
        /// Child menu entries.
        items: &'static [ClassicMenuItem],
    },
}

/// One top-level dropdown menu in Classic Word 2010 menu bar mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ClassicMenu {
    /// Stable menu identifier.
    pub id: &'static str,
    /// Localization key in `rocx-i18n` for the top-level menu bar button.
    pub label_key: &'static str,
    /// Ordered dropdown entries.
    pub items: &'static [ClassicMenuItem],
}

/// One compact icon toolbar in Classic Word 2010 mode (`Standard`, `Formatting`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ClassicToolbar {
    /// Stable toolbar identifier.
    pub id: &'static str,
    /// Localization key in `rocx-i18n` for the toolbar name.
    pub label_key: &'static str,
    /// Ordered `SlotId`s rendered on this toolbar.
    pub slots: &'static [&'static str],
}

/// Default 5 core Quick Access Toolbar slot identifiers.
pub const DEFAULT_QAT_SLOTS: &[&str] = &[
    "file.save",
    "edit.undo",
    "edit.redo",
    "file.print",
    "view.chrome_mode",
];

/// Allow-list of valid non-contextual `SlotId`s available for Quick Access Toolbar customization.
pub const QAT_CUSTOMIZABLE_SLOTS: &[&str] = &[
    "file.new",
    "file.startScreen",
    "file.documentLibrary",
    "file.open",
    "file.save",
    "file.saveAs",
    "file.print",
    "file.exportPdf",
    "edit.undo",
    "edit.redo",
    "edit.cut",
    "edit.copy",
    "edit.paste",
    "edit.find",
    "text.bold",
    "text.italic",
    "text.underline",
    "text.clearFormatting",
    "insert.table",
    "comment.new",
    "view.printPreview",
    "view.navigationPane",
    "view.paragraphMarks",
    "view.ribbonCollapsed",
    "view.chrome_mode",
];

/// Sanitizes a persisted QAT slot list against [`SLOT_REGISTRY`], dropping unknown, contextual,
/// and duplicate entries while preserving user ordering.
#[must_use]
pub fn sanitize_qat_slots(raw: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(raw.len());
    for id in raw {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(desc) = slot_descriptor(trimmed) else {
            continue;
        };
        if desc.context.is_some() {
            continue;
        }
        if seen.insert(desc.id) {
            out.push(desc.id.to_owned());
        }
    }
    out
}

/// Complete static table of all Phase 1 chrome slots shared by Modern Ribbon and Classic Chrome.
pub const SLOT_REGISTRY: &[SlotDescriptor] = &[
    // File lifecycle & backstage
    slot(
        "file.startScreen",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "file.startScreen",
        None,
        None,
        None,
    ),
    slot(
        "file.documentLibrary",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "file.documentLibrary",
        Some("file.documentLibraryTooltip"),
        None,
        None,
    ),
    slot(
        "file.exit",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "file.exit",
        None,
        None,
        None,
    ),
    slot(
        "file.new",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.fileNew",
        None,
        Some("file.newBlank"),
        None,
    ),
    slot(
        "file.newFromTemplate",
        SlotDispatchKind::Load,
        SlotShape::Icon,
        "desktop.fileNewFromTemplate",
        None,
        Some("file.newFromTemplate"),
        None,
    ),
    slot(
        "file.open",
        SlotDispatchKind::Load,
        SlotShape::Icon,
        "toolbar.open",
        Some("toolbar.openShortcut"),
        Some("file.open"),
        None,
    ),
    slot(
        "file.save",
        SlotDispatchKind::Save,
        SlotShape::Icon,
        "toolbar.save",
        Some("toolbar.saveShortcut"),
        Some("file.save"),
        None,
    ),
    slot(
        "file.saveAs",
        SlotDispatchKind::Save,
        SlotShape::Icon,
        "desktop.fileSaveAs",
        None,
        Some("file.saveAs"),
        None,
    ),
    slot(
        "file.exportMarkdown",
        SlotDispatchKind::Export,
        SlotShape::Icon,
        "toolbar.exportMarkdown",
        None,
        Some("file.export"),
        None,
    ),
    slot(
        "file.exportOdt",
        SlotDispatchKind::Export,
        SlotShape::Icon,
        "toolbar.exportOdt",
        None,
        Some("file.export"),
        None,
    ),
    slot(
        "file.exportFodt",
        SlotDispatchKind::Export,
        SlotShape::Icon,
        "toolbar.exportFodt",
        None,
        Some("file.export"),
        None,
    ),
    slot(
        "file.exportHwpx",
        SlotDispatchKind::Export,
        SlotShape::Icon,
        "toolbar.exportHwpx",
        None,
        Some("file.export"),
        None,
    ),
    slot(
        "file.exportRtf",
        SlotDispatchKind::Export,
        SlotShape::Icon,
        "toolbar.exportRtf",
        None,
        Some("file.export"),
        None,
    ),
    slot(
        "file.exportTxt",
        SlotDispatchKind::Export,
        SlotShape::Icon,
        "toolbar.exportTxt",
        None,
        Some("file.export"),
        None,
    ),
    slot(
        "file.exportHtml",
        SlotDispatchKind::Export,
        SlotShape::Icon,
        "toolbar.exportHtml",
        None,
        Some("file.export"),
        None,
    ),
    slot(
        "file.exportEpub",
        SlotDispatchKind::Export,
        SlotShape::Icon,
        "toolbar.exportEpub",
        None,
        Some("file.export"),
        None,
    ),
    slot(
        "file.exportPdf",
        SlotDispatchKind::Export,
        SlotShape::Icon,
        "toolbar.exportPdf",
        None,
        Some("file.export"),
        None,
    ),
    slot(
        "file.exportMulti",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "file.exportMulti",
        None,
        Some("file.export"),
        None,
    ),
    slot(
        "file.updateAttachedTemplate",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.updateTemplate",
        None,
        Some("file.updateAttachedTemplate"),
        None,
    ),
    slot(
        "file.print",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "toolbar.print",
        Some("toolbar.printShortcut"),
        None,
        None,
    ),
    // Editing, history, clipboard (Task 6 wires cut/copy/paste/find/replace)
    slot(
        "edit.undo",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingBar.undo",
        Some("formattingBar.undoShortcut"),
        Some("edit.undo"),
        None,
    ),
    slot(
        "edit.redo",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingBar.redo",
        Some("formattingBar.redoShortcut"),
        Some("edit.redo"),
        None,
    ),
    slot(
        "edit.cut",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "contextMenu.cut",
        Some("contextMenu.cutShortcut"),
        Some("edit.cut"),
        None,
    ),
    slot(
        "edit.copy",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "contextMenu.copy",
        Some("contextMenu.copyShortcut"),
        Some("edit.copy"),
        None,
    ),
    slot(
        "edit.paste",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "contextMenu.paste",
        Some("contextMenu.pasteShortcut"),
        Some("edit.paste"),
        None,
    ),
    slot(
        "edit.pastePlain",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "contextMenu.pasteWithoutFormatting",
        Some("contextMenu.pasteWithoutFormattingShortcut"),
        Some("edit.paste"),
        None,
    ),
    slot(
        "edit.pasteSpecial",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.pasteSpecial",
        None,
        Some("edit.paste"),
        None,
    ),
    slot(
        "edit.selectAll",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.selectAll",
        Some("contextMenu.selectAllShortcut"),
        Some("edit.selectAll"),
        None,
    ),
    slot(
        "edit.formatPainter",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingBar.formatPainter",
        Some("formattingBar.formatPainterShortcut"),
        Some("edit.formatPainterToggle"),
        None,
    ),
    slot(
        "edit.find",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.find",
        None,
        Some("doc.find"),
        None,
    ),
    slot(
        "edit.replace",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.replace",
        None,
        Some("doc.replace"),
        None,
    ),
    // Font & run formatting
    slot(
        "font.family",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "font.selectAriaLabel",
        None,
        Some("text.fontFamily"),
        None,
    ),
    slot(
        "font.size",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "fontSize.label",
        None,
        Some("text.fontSize"),
        None,
    ),
    slot(
        "text.bold",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingBar.bold",
        Some("formattingBar.boldShortcut"),
        Some("text.bold"),
        None,
    ),
    slot(
        "text.italic",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingBar.italic",
        Some("formattingBar.italicShortcut"),
        Some("text.italic"),
        None,
    ),
    slot(
        "text.underline",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingBar.underline",
        Some("formattingBar.underlineShortcut"),
        Some("text.underline"),
        None,
    ),
    slot(
        "text.strike",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingBar.strikethrough",
        None,
        Some("text.strike"),
        None,
    ),
    slot(
        "text.subscript",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingBar.subscript",
        Some("formattingBar.subscriptShortcut"),
        Some("text.subscript"),
        None,
    ),
    slot(
        "text.superscript",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingBar.superscript",
        Some("formattingBar.superscriptShortcut"),
        Some("text.superscript"),
        None,
    ),
    slot(
        "text.color",
        SlotDispatchKind::Value,
        SlotShape::ColorSplit,
        "formattingBar.fontColor",
        None,
        Some("text.color"),
        None,
    ),
    slot(
        "text.highlight",
        SlotDispatchKind::Value,
        SlotShape::ColorSplit,
        "formattingBar.highlightColor",
        None,
        Some("text.highlight"),
        None,
    ),
    slot(
        "text.clearFormatting",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingBar.clearFormatting",
        None,
        Some("text.clearFormatting"),
        None,
    ),
    // Paragraph & lists
    slot(
        "paragraph.alignLeft",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "alignment.alignLeft",
        Some("alignment.alignLeftShortcut"),
        Some("paragraph.align"),
        None,
    ),
    slot(
        "paragraph.alignCenter",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "alignment.center",
        Some("alignment.centerShortcut"),
        Some("paragraph.align"),
        None,
    ),
    slot(
        "paragraph.alignRight",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "alignment.alignRight",
        Some("alignment.alignRightShortcut"),
        Some("paragraph.align"),
        None,
    ),
    slot(
        "paragraph.alignJustify",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "alignment.justify",
        Some("alignment.justifyShortcut"),
        Some("paragraph.align"),
        None,
    ),
    slot(
        "paragraph.listBullet",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "lists.bulletList",
        None,
        Some("paragraph.listToggle"),
        None,
    ),
    slot(
        "paragraph.listOrdered",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "lists.numberedList",
        None,
        Some("paragraph.listToggle"),
        None,
    ),
    slot(
        "paragraph.multilevelList",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "lists.multilevelList",
        None,
        Some("list.multilevel"),
        None,
    ),
    slot(
        "paragraph.chapterNumbering",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "lists.chapterNumbering",
        None,
        Some("list.chapterNumbering"),
        None,
    ),
    slot(
        "paragraph.restartNumbering",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "lists.restartNumbering",
        None,
        Some("list.restartNumbering"),
        None,
    ),
    slot(
        "paragraph.continueNumbering",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "lists.continueNumbering",
        None,
        Some("list.continueNumbering"),
        None,
    ),
    slot(
        "paragraph.decreaseIndent",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "lists.decreaseIndent",
        None,
        Some("paragraph.indent"),
        None,
    ),
    slot(
        "paragraph.increaseIndent",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "lists.increaseIndent",
        None,
        Some("paragraph.indent"),
        None,
    ),
    slot(
        "paragraph.lineSpacing",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "lineSpacing.label",
        None,
        Some("paragraph.lineSpacing"),
        None,
    ),
    slot(
        "paragraph.borders",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "table.borders.tooltip",
        None,
        Some("paragraph.borders"),
        None,
    ),
    slot(
        "paragraph.shading",
        SlotDispatchKind::Value,
        SlotShape::ColorSplit,
        "desktop.paragraphShading",
        None,
        Some("paragraph.shading"),
        None,
    ),
    slot(
        "paragraph.contextualSpacing",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "dialogs.paragraph.contextualSpacing",
        None,
        Some("paragraph.contextualSpacing"),
        None,
    ),
    // Styles & Classic Format dialogs
    slot(
        "styles.gallery",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "formattingBar.groups.styles",
        None,
        Some("style.apply"),
        None,
    ),
    slot(
        "styles.new",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "stylesDialog.newStyle",
        None,
        Some("style.create"),
        None,
    ),
    slot(
        "styles.modify",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "stylesDialog.modifyStyle",
        None,
        Some("style.modify"),
        None,
    ),
    slot(
        "style.updateFromSelection",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "styles.updateFromSelection",
        None,
        Some("style.updateFromSelection"),
        None,
    ),
    slot(
        "styles.manage",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "stylesDialog.manageStyles",
        None,
        Some("style.list"),
        None,
    ),
    slot(
        "styles.inspector",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "stylesDialog.styleInspector",
        None,
        None,
        None,
    ),
    slot(
        "format.font",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.formatFont",
        None,
        Some("text.fontFamily"),
        None,
    ),
    slot(
        "format.paragraph",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.formatParagraph",
        None,
        Some("paragraph.lineSpacing"),
        None,
    ),
    slot(
        "format.tabs",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.formatTabs",
        None,
        Some("paragraph.tabs"),
        None,
    ),
    slot(
        "format.bordersAndShading",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.formatBordersAndShading",
        None,
        Some("paragraph.borders"),
        None,
    ),
    slot(
        "format.emphasisMark",
        SlotDispatchKind::Command,
        SlotShape::Dropdown,
        "desktop.formatEmphasisMark",
        None,
        Some("format.emphasisMark"),
        None,
    ),
    slot(
        "format.ruby",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.formatRuby",
        None,
        Some("format.ruby"),
        None,
    ),
    // Insert & References
    slot(
        "insert.table",
        SlotDispatchKind::Dialog,
        SlotShape::Dropdown,
        "toolbar.insertTable",
        None,
        Some("table.insert"),
        None,
    ),
    slot(
        "table.convertTextToTable",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.convertTextToTable",
        None,
        Some("table.convertTextToTable"),
        None,
    ),
    slot(
        "insert.image",
        SlotDispatchKind::Load,
        SlotShape::Icon,
        "toolbar.image",
        None,
        Some("image.insert"),
        None,
    ),
    slot(
        "insert.shape",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "insert.shape",
        None,
        Some("insert.shape"),
        None,
    ),
    slot(
        "insert.textBox",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "insert.textBox",
        None,
        Some("insert.textBox"),
        None,
    ),
    slot(
        "insert.smartArt",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "insert.smartArt",
        None,
        Some("insert.smartArt"),
        None,
    ),
    slot(
        "insert.barcode",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "insert.barcode",
        None,
        Some("insert.barcode"),
        None,
    ),
    slot(
        "insert.oleObject",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "insert.oleObject",
        None,
        Some("insert.oleObject"),
        None,
    ),
    slot(
        "insert.media",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "insert.media",
        None,
        Some("insert.media"),
        None,
    ),
    slot(
        "insert.hyperlink",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "formattingBar.insertLink",
        Some("formattingBar.insertLinkShortcut"),
        Some("insert.hyperlink"),
        None,
    ),
    slot(
        "insert.bookmark",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "toolbar.bookmark",
        Some("toolbar.bookmarkShortcut"),
        Some("insert.bookmark"),
        None,
    ),
    slot(
        "insert.pageBreak",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "toolbar.pageBreak",
        None,
        Some("edit.insertPageBreak"),
        None,
    ),
    slot(
        "insert.sectionBreakNextPage",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "toolbar.sectionBreakNextPage",
        None,
        Some("section.pageBreak"),
        None,
    ),
    slot(
        "insert.sectionBreakContinuous",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "toolbar.sectionBreakContinuous",
        None,
        Some("section.continuousBreak"),
        None,
    ),
    slot(
        "insert.sectionBreakEvenPage",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingMarks.sectionBreakEvenPage",
        None,
        Some("section.evenPageBreak"),
        None,
    ),
    slot(
        "insert.sectionBreakOddPage",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingMarks.sectionBreakOddPage",
        None,
        Some("section.oddPageBreak"),
        None,
    ),
    slot(
        "insert.header",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.header",
        None,
        Some("insert.headerFooter"),
        None,
    ),
    slot(
        "insert.footer",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.footer",
        None,
        Some("insert.headerFooter"),
        None,
    ),
    slot(
        "insert.pageNumber",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.insertPageNumber",
        None,
        Some("insert.pageField"),
        None,
    ),
    slot(
        "insert.footnote",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "toolbar.insertFootnote",
        None,
        Some("insert.footnote"),
        None,
    ),
    slot(
        "insert.endnote",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "toolbar.insertEndnote",
        None,
        Some("insert.endnote"),
        None,
    ),
    slot(
        "insert.toc",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "toolbar.tableOfContents",
        None,
        Some("insert.toc"),
        None,
    ),
    slot(
        "insert.caption",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.caption",
        None,
        Some("insert.caption"),
        None,
    ),
    slot(
        "insert.tableOfFigures",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.tableOfFigures",
        None,
        Some("insert.tableOfFigures"),
        None,
    ),
    slot(
        "insert.crossReference",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.crossReference",
        None,
        Some("insert.crossReference"),
        None,
    ),
    slot(
        "fields.updateAll",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.updateFields",
        None,
        Some("fields.updateAll"),
        None,
    ),
    slot(
        "insert.markIndexEntry",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.markIndexEntry",
        None,
        Some("insert.markIndexEntry"),
        None,
    ),
    slot(
        "insert.markTcEntry",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.markTocEntry",
        None,
        Some("insert.markTcEntry"),
        None,
    ),
    slot(
        "insert.index",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.insertIndex",
        None,
        Some("insert.index"),
        None,
    ),
    slot(
        "index.applyConcordance",
        SlotDispatchKind::Load,
        SlotShape::Icon,
        "desktop.applyConcordance",
        None,
        Some("index.applyConcordance"),
        None,
    ),
    slot(
        "bibliography.insertCitation",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.insertCitation",
        None,
        Some("bibliography.insertCitation"),
        None,
    ),
    slot(
        "bibliography.manageSources",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.manageSources",
        None,
        Some("bibliography.listSources"),
        None,
    ),
    slot(
        "bibliography.style",
        SlotDispatchKind::Command,
        SlotShape::Dropdown,
        "desktop.citationStyle",
        None,
        Some("bibliography.setStyle"),
        None,
    ),
    slot(
        "bibliography.insertBibliography",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.bibliography",
        None,
        Some("bibliography.insertBibliography"),
        None,
    ),
    slot(
        "master.manage",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.masterDocument",
        None,
        Some("master.listSubDocuments"),
        None,
    ),
    slot(
        "master.convertToMaster",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "tools.convertToMaster",
        None,
        Some("master.convertToMaster"),
        None,
    ),
    slot(
        "master.showDocument",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.masterShowDocument",
        None,
        Some("master.listSubDocuments"),
        None,
    ),
    slot(
        "master.expandCollapse",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.masterExpandCollapse",
        None,
        Some("master.listSubDocuments"),
        None,
    ),
    slot(
        "master.createSubDocument",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.masterCreateSubdoc",
        None,
        Some("master.createSubDocument"),
        None,
    ),
    slot(
        "master.insertSubDocument",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.masterInsertSubdoc",
        None,
        Some("master.insertSubDocument"),
        None,
    ),
    slot(
        "master.unlinkSubDocument",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.masterUnlinkSubdoc",
        None,
        Some("master.unlinkSubDocument"),
        None,
    ),
    slot(
        "master.mergeSubDocuments",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.masterMergeSubdocs",
        None,
        Some("master.mergeSubDocuments"),
        None,
    ),
    slot(
        "master.splitSubDocument",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.masterSplitSubdoc",
        None,
        Some("master.splitSubDocument"),
        None,
    ),
    slot(
        "master.toggleLock",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.masterToggleLock",
        None,
        Some("master.setSubDocumentLock"),
        None,
    ),
    slot(
        "master.applyTemplateToAll",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.masterApplyTemplateToAll",
        None,
        Some("master.applyTemplateToAll"),
        None,
    ),
    slot(
        "insert.equation",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.insertEquation",
        None,
        Some("insert.equation"),
        None,
    ),
    slot(
        "insert.watermark",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "toolbar.watermark",
        None,
        Some("insert.watermark"),
        None,
    ),
    slot(
        "insert.contentControl",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "contentControl.group",
        None,
        Some("insert.contentControl"),
        None,
    ),
    slot(
        "form.properties",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "dialogs.contentControl.title",
        None,
        Some("form.setProperties"),
        None,
    ),
    slot(
        "form.designMode",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "forms.designMode",
        None,
        Some("form.designMode"),
        None,
    ),
    slot(
        "form.prevField",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "forms.prevField",
        None,
        Some("form.prevField"),
        None,
    ),
    slot(
        "form.nextField",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "forms.nextField",
        None,
        Some("form.nextField"),
        None,
    ),
    slot(
        "form.validateAll",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "forms.validateAll",
        None,
        Some("form.validateAll"),
        None,
    ),
    slot(
        "form.removeControl",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "forms.removeControl",
        None,
        Some("form.removeControl"),
        None,
    ),
    // Design & Layout
    slot(
        "design.themes",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "desktop.designThemes",
        None,
        Some("design.applyTheme"),
        None,
    ),
    slot(
        "design.colors",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "desktop.designColors",
        None,
        Some("design.applyColorScheme"),
        None,
    ),
    slot(
        "design.fonts",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "desktop.designFonts",
        None,
        Some("design.applyFontScheme"),
        None,
    ),
    slot(
        "design.pageColor",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "desktop.pageColor",
        None,
        Some("design.pageColor"),
        None,
    ),
    slot(
        "design.pageBorders",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.pageBorders",
        None,
        Some("section.pageBorders"),
        None,
    ),
    slot(
        "layout.margins",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "desktop.margins",
        None,
        Some("section.margins"),
        None,
    ),
    slot(
        "layout.orientation",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "desktop.orientation",
        None,
        Some("section.orientation"),
        None,
    ),
    slot(
        "layout.pageSize",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "desktop.pageSize",
        None,
        Some("section.pageSize"),
        None,
    ),
    slot(
        "layout.columns",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "desktop.columns",
        None,
        Some("section.columns"),
        None,
    ),
    slot(
        "layout.lineNumbers",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "desktop.lineNumbers",
        None,
        Some("layout.lineNumbers"),
        None,
    ),
    slot(
        "layout.pageSetup",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "toolbar.pageSetup",
        None,
        Some("section.pageSize"),
        None,
    ),
    slot(
        "layout.hyphenation",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "ribbon.slots.hyphenation",
        None,
        Some("proof.getHyphenation"),
        None,
    ),
    slot(
        "layout.paragraphComposer",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "composer.multiLine",
        None,
        Some("doc.setParagraphComposer"),
        None,
    ),
    // Contextual Table
    slot(
        "table.insertRowAbove",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "table.insertRowAbove",
        None,
        Some("table.insertRow"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.insertRowBelow",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "table.insertRowBelow",
        None,
        Some("table.insertRow"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.deleteRow",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "table.deleteRow",
        None,
        Some("table.deleteRow"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.insertColumnLeft",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "table.insertColumnLeft",
        None,
        Some("table.insertColumn"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.insertColumnRight",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "table.insertColumnRight",
        None,
        Some("table.insertColumn"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.deleteColumn",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "table.deleteColumn",
        None,
        Some("table.deleteColumn"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.mergeCells",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "table.mergeCells",
        None,
        Some("table.mergeCells"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.splitCell",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "table.splitCell",
        None,
        Some("table.splitCell"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.cellFill",
        SlotDispatchKind::Value,
        SlotShape::ColorSplit,
        "table.cellFillColor",
        None,
        Some("table.cellFill"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.cellBorders",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "table.borders.tooltip",
        None,
        Some("table.cellBorders"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.cellAlign",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "tableAdvanced.verticalAlignment",
        None,
        Some("table.cellAlign"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.properties",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "tableAdvanced.tableProperties",
        None,
        Some("table.properties"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.editTableStyle",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "table.editTableStyle",
        None,
        Some("style.modifyTableStyle"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.rowHeight",
        SlotDispatchKind::Value,
        SlotShape::Stepper,
        "table.rowHeight",
        None,
        Some("table.rowHeight"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.formula",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.tableFormula",
        None,
        Some("table.formula"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.sort",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.tableSort",
        None,
        Some("table.sort"),
        Some(ContextKind::Table),
    ),
    slot(
        "table.convertTableToText",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.convertTableToText",
        None,
        Some("table.convertTableToText"),
        Some(ContextKind::Table),
    ),
    // Contextual Picture
    slot(
        "image.colorMode",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "picture.colorMode",
        None,
        Some("image.effects"),
        Some(ContextKind::Picture),
    ),
    slot(
        "image.compress",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "picture.compress",
        None,
        Some("image.compress"),
        Some(ContextKind::Picture),
    ),
    slot(
        "image.resetEffects",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "picture.resetEffects",
        None,
        Some("image.effects"),
        Some(ContextKind::Picture),
    ),
    slot(
        "image.wrap",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "formattingBar.imageWrap",
        None,
        Some("image.wrap"),
        Some(ContextKind::Picture),
    ),
    slot(
        "image.crop",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "imageProperties.crop",
        None,
        Some("image.crop"),
        Some(ContextKind::Picture),
    ),
    slot(
        "image.resize",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "dialogs.imageProperties.dimensions",
        None,
        Some("image.resize"),
        Some(ContextKind::Picture),
    ),
    slot(
        "image.rotateClockwise",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "imageTransform.rotateClockwise",
        None,
        Some("image.transform"),
        Some(ContextKind::Picture),
    ),
    slot(
        "image.flipHorizontal",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "imageTransform.flipHorizontal",
        None,
        Some("image.transform"),
        Some(ContextKind::Picture),
    ),
    slot(
        "image.flipVertical",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "imageTransform.flipVertical",
        None,
        Some("image.transform"),
        Some(ContextKind::Picture),
    ),
    slot(
        "image.properties",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "formattingBar.imageProperties",
        Some("formattingBar.imagePropertiesShortcut"),
        Some("image.metadata"),
        Some(ContextKind::Picture),
    ),
    slot(
        "image.delete",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "contextMenu.delete",
        Some("contextMenu.deleteShortcut"),
        Some("image.delete"),
        Some(ContextKind::Picture),
    ),
    // Contextual Header & Footer
    slot(
        "headerFooter.totalPages",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.insertTotalPages",
        None,
        Some("insert.pageField"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.insertDate",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.insertDate",
        None,
        Some("insert.pageField"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.goToHeader",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.goToHeader",
        None,
        Some("insert.headerFooter"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.goToFooter",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.goToFooter",
        None,
        Some("insert.headerFooter"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.prevSection",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.prevSection",
        None,
        Some("insert.headerFooter"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.nextSection",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.nextSection",
        None,
        Some("insert.headerFooter"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.differentFirstPage",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.differentFirstPage",
        None,
        Some("insert.headerFooter"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.differentOddEven",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.differentOddEven",
        None,
        Some("insert.headerFooter"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.linkToPrevious",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.linkToPrevious",
        None,
        Some("insert.headerFooter"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.headerDistance",
        SlotDispatchKind::Value,
        SlotShape::Stepper,
        "headerFooter.headerFromTop",
        None,
        Some("insert.headerFooter"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.footerDistance",
        SlotDispatchKind::Value,
        SlotShape::Stepper,
        "headerFooter.footerFromBottom",
        None,
        Some("insert.headerFooter"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.removeHeader",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.removeHeader",
        None,
        Some("insert.headerFooter"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.removeFooter",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "headerFooter.removeFooter",
        None,
        Some("insert.headerFooter"),
        Some(ContextKind::HeaderFooter),
    ),
    slot(
        "headerFooter.close",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "common.close",
        None,
        Some("insert.headerFooter"),
        Some(ContextKind::HeaderFooter),
    ),
    // Contextual Equation
    slot(
        "equation.edit",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "equationPopup.title",
        None,
        Some("equation.update"),
        Some(ContextKind::Equation),
    ),
    slot(
        "equation.fraction",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "equation.fraction",
        None,
        Some("insert.equation"),
        Some(ContextKind::Equation),
    ),
    slot(
        "equation.sqrt",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "equation.sqrt",
        None,
        Some("insert.equation"),
        Some(ContextKind::Equation),
    ),
    slot(
        "equation.integral",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "equation.integral",
        None,
        Some("insert.equation"),
        Some(ContextKind::Equation),
    ),
    slot(
        "equation.sum",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "equation.sum",
        None,
        Some("insert.equation"),
        Some(ContextKind::Equation),
    ),
    slot(
        "equation.matrix",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "equation.matrix",
        None,
        Some("insert.equation"),
        Some(ContextKind::Equation),
    ),
    slot(
        "equation.brackets",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "equation.brackets",
        None,
        Some("insert.equation"),
        Some(ContextKind::Equation),
    ),
    slot(
        "equation.superscript",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "equation.superscript",
        None,
        Some("insert.equation"),
        Some(ContextKind::Equation),
    ),
    slot(
        "equation.subscript",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "equation.subscript",
        None,
        Some("insert.equation"),
        Some(ContextKind::Equation),
    ),
    slot(
        "equation.remove",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "equation.remove",
        None,
        Some("insert.removeEquation"),
        Some(ContextKind::Equation),
    ),
    // Contextual Shape Format
    slot(
        "shape.properties",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "shape.formatShape",
        None,
        Some("shape.style"),
        Some(ContextKind::Shape),
    ),
    slot(
        "shape.fillColor",
        SlotDispatchKind::Value,
        SlotShape::ColorSplit,
        "shape.pane.fillColor",
        None,
        Some("shape.style"),
        Some(ContextKind::Shape),
    ),
    slot(
        "shape.outlineColor",
        SlotDispatchKind::Value,
        SlotShape::ColorSplit,
        "shape.pane.outlineColor",
        None,
        Some("shape.style"),
        Some(ContextKind::Shape),
    ),
    slot(
        "shape.outlineDash",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "shape.pane.dash",
        None,
        Some("shape.style"),
        Some(ContextKind::Shape),
    ),
    slot(
        "shape.editText",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "shape.editText",
        None,
        Some("shape.setText"),
        Some(ContextKind::Shape),
    ),
    slot(
        "shape.linkTextBox",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "shape.linkTextBox",
        None,
        Some("shape.linkTextBox"),
        Some(ContextKind::Shape),
    ),
    slot(
        "shape.unlinkTextBox",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "shape.unlinkTextBox",
        None,
        Some("shape.unlinkTextBox"),
        Some(ContextKind::Shape),
    ),
    slot(
        "shape.wrap",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "formattingBar.imageWrap",
        None,
        Some("image.wrap"),
        Some(ContextKind::Shape),
    ),
    slot(
        "shape.rotateClockwise",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "imageTransform.rotateClockwise",
        None,
        Some("image.transform"),
        Some(ContextKind::Shape),
    ),
    slot(
        "shape.flipHorizontal",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "imageTransform.flipHorizontal",
        None,
        Some("image.transform"),
        Some(ContextKind::Shape),
    ),
    slot(
        "shape.flipVertical",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "imageTransform.flipVertical",
        None,
        Some("image.transform"),
        Some(ContextKind::Shape),
    ),
    slot(
        "shape.resize",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "dialogs.imageProperties.dimensions",
        None,
        Some("image.resize"),
        Some(ContextKind::Shape),
    ),
    slot(
        "shape.delete",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "contextMenu.delete",
        Some("contextMenu.deleteShortcut"),
        Some("image.delete"),
        Some(ContextKind::Shape),
    ),
    // Tools (Task 6 wires doc.wordCount)
    slot(
        "tools.spelling",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "proofing.spellingTitle",
        None,
        Some("proof.checkDocument"),
        None,
    ),
    slot(
        "tools.compliance",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "ribbon.slots.compliance",
        None,
        Some("proof.checkCompliance"),
        None,
    ),
    slot(
        "tools.language",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "proofing.language",
        None,
        Some("proof.setRunLanguage"),
        None,
    ),
    slot(
        "tools.languagesOverview",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "tools.languagesOverview",
        None,
        Some("proof.listLanguageSpans"),
        None,
    ),
    slot(
        "tools.wordCount",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.wordCount",
        None,
        Some("doc.wordCount"),
        None,
    ),
    slot(
        "tools.thesaurus",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "ribbon.slots.thesaurus",
        None,
        Some("proof.thesaurusLookup"),
        None,
    ),
    slot(
        "tools.dictionaries",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "dialogs.settings.proofingDictionariesHeading",
        None,
        Some("proof.listDictionaries"),
        None,
    ),
    slot(
        "tools.fontViewer",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "tools.fontViewer",
        None,
        None,
        None,
    ),
    slot(
        "tools.mailMerge",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "tools.mailMerge",
        None,
        Some("mailMerge.getState"),
        None,
    ),
    // View, Window, Help
    slot(
        "view.printLayout",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.printLayout",
        None,
        Some("view.setViewMode"),
        None,
    ),
    slot(
        "view.webLayout",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.webLayout",
        None,
        Some("view.setViewMode"),
        None,
    ),
    slot(
        "view.draftView",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.draftView",
        None,
        Some("view.setViewMode"),
        None,
    ),
    slot(
        "view.outlineView",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.outlineView",
        None,
        Some("view.setViewMode"),
        None,
    ),
    slot(
        "view.readMode",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.readMode",
        None,
        Some("view.setViewMode"),
        None,
    ),
    slot(
        "view.editorMode",
        SlotDispatchKind::Command,
        SlotShape::Dropdown,
        "view.editorMode",
        None,
        Some("view.setEditorMode"),
        None,
    ),
    slot(
        "view.fullScreen",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.fullScreen",
        None,
        Some("view.toggleFullScreen"),
        None,
    ),
    slot(
        "view.printPreview",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.printPreview",
        None,
        Some("view.printPreview"),
        None,
    ),
    slot(
        "view.singlePage",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.singlePage",
        None,
        Some("view.setPageSpread"),
        None,
    ),
    slot(
        "view.multiPage",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.multiPage",
        None,
        Some("view.setPageSpread"),
        None,
    ),
    slot(
        "view.bookView",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.bookView",
        None,
        Some("view.setPageSpread"),
        None,
    ),
    slot(
        "view.hideWhitespace",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.hideWhitespace",
        None,
        Some("view.toggleHideWhitespace"),
        None,
    ),
    slot(
        "view.splitView",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.splitView",
        None,
        Some("view.toggleSplitView"),
        None,
    ),
    slot(
        "view.splitSideBySide",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.splitSideBySide",
        None,
        Some("view.toggleSplitSideBySide"),
        None,
    ),
    slot(
        "outline.promote",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "outline.promote",
        None,
        Some("outline.promote"),
        None,
    ),
    slot(
        "outline.demote",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "outline.demote",
        None,
        Some("outline.demote"),
        None,
    ),
    slot(
        "outline.demoteToBody",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "outline.demoteToBody",
        None,
        Some("outline.demoteToBody"),
        None,
    ),
    slot(
        "outline.moveUp",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "outline.moveUp",
        None,
        Some("outline.moveUp"),
        None,
    ),
    slot(
        "outline.moveDown",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "outline.moveDown",
        None,
        Some("outline.moveDown"),
        None,
    ),
    slot(
        "view.chrome_mode",
        SlotDispatchKind::ModeToggle,
        SlotShape::Icon,
        "desktop.chromeModeToggle",
        None,
        Some("view.chrome_mode"),
        None,
    ),
    slot(
        "view.direction",
        SlotDispatchKind::ModeToggle,
        SlotShape::Icon,
        "desktop.directionToggle",
        None,
        Some("view.direction"),
        None,
    ),
    slot(
        "view.setLocale",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "desktop.interfaceLanguage",
        None,
        Some("view.set_locale"),
        None,
    ),
    slot(
        "view.zoom_in",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "zoom.zoomIn",
        None,
        Some("view.zoom_in"),
        None,
    ),
    slot(
        "view.zoom_out",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "zoom.zoomOut",
        None,
        Some("view.zoom_out"),
        None,
    ),
    slot(
        "view.zoom",
        SlotDispatchKind::Value,
        SlotShape::Stepper,
        "zoom.zoomLevel",
        None,
        Some("view.set_zoom"),
        None,
    ),
    slot(
        "view.zoom_fit_width",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "zoom.fitWidth",
        None,
        Some("view.zoom_fit_width"),
        None,
    ),
    slot(
        "view.zoom_fit_page",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "zoom.fitPage",
        None,
        Some("view.zoom_fit_page"),
        None,
    ),
    slot(
        "view.zoom_optimal",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "zoom.optimal",
        None,
        Some("view.zoom_optimal"),
        None,
    ),
    slot(
        "view.ruler",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "ruler.horizontal",
        None,
        None,
        None,
    ),
    slot(
        "view.paragraphMarks",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "formattingBar.paragraphMarks",
        None,
        None,
        None,
    ),
    slot(
        "view.navigationPane",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "navigation.title",
        None,
        None,
        None,
    ),
    slot(
        "view.theme",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "view.theme",
        None,
        Some("view.setTheme"),
        None,
    ),
    slot(
        "view.darkCanvas",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.darkCanvas",
        None,
        Some("view.toggleDarkCanvas"),
        None,
    ),
    slot(
        "view.gridlines",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.gridlines",
        None,
        Some("view.toggleGridlines"),
        None,
    ),
    slot(
        "view.snapToGrid",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.snapToGrid",
        None,
        Some("view.toggleSnapToGrid"),
        None,
    ),
    slot(
        "view.baselineGrid",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.baselineGrid",
        None,
        Some("view.toggleBaselineGrid"),
        None,
    ),
    slot(
        "view.boundaries",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.boundaries",
        None,
        Some("view.toggleBoundaries"),
        None,
    ),
    slot(
        "view.gridConfig",
        SlotDispatchKind::Value,
        SlotShape::Stepper,
        "view.gridConfig",
        None,
        Some("view.setGridConfig"),
        None,
    ),
    slot(
        "window.newWindow",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "desktop.newWindow",
        None,
        None,
        None,
    ),
    slot(
        "help.onlineHelp",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "help.onlineHelp",
        None,
        None,
        None,
    ),
    slot(
        "help.howTo",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "help.howTo",
        None,
        None,
        None,
    ),
    slot(
        "help.checkForUpdates",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "help.checkForUpdates",
        None,
        None,
        None,
    ),
    slot(
        "help.about",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.about",
        None,
        None,
        None,
    ),
    slot(
        "app.settings",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.settings",
        None,
        None,
        None,
    ),
    // Review, Comments, Compare & Version History
    slot(
        "review.track_changes",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "review.trackChanges",
        None,
        Some("review.toggleTrackChanges"),
        None,
    ),
    slot(
        "review.markup_mode",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "review.displayForReview",
        None,
        Some("review.setMarkupMode"),
        None,
    ),
    slot(
        "review.show_markup",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "review.showMarkup",
        None,
        Some("review.setMarkupFilter"),
        None,
    ),
    slot(
        "review.reviewing_pane",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "review.reviewingPane",
        None,
        Some("review.toggleReviewingPane"),
        None,
    ),
    slot(
        "review.accept",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "review.accept",
        None,
        Some("review.acceptChange"),
        None,
    ),
    slot(
        "review.accept_next",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "review.acceptAndNext",
        None,
        Some("review.acceptAndNext"),
        None,
    ),
    slot(
        "review.accept_all",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "review.acceptAllChanges",
        None,
        Some("review.acceptAll"),
        None,
    ),
    slot(
        "review.reject",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "review.reject",
        None,
        Some("review.rejectChange"),
        None,
    ),
    slot(
        "review.reject_next",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "review.rejectAndNext",
        None,
        Some("review.rejectAndNext"),
        None,
    ),
    slot(
        "review.reject_all",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "review.rejectAllChanges",
        None,
        Some("review.rejectAll"),
        None,
    ),
    slot(
        "review.prev_change",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "review.previousChange",
        None,
        Some("review.prevChange"),
        None,
    ),
    slot(
        "review.next_change",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "review.nextChange",
        None,
        Some("review.nextChange"),
        None,
    ),
    slot(
        "comment.new",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "comments.newComment",
        None,
        Some("comment.create"),
        None,
    ),
    slot(
        "comment.delete",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "comments.delete",
        None,
        Some("comment.delete"),
        None,
    ),
    slot(
        "comment.prev",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "comments.previous",
        None,
        Some("comment.prev"),
        None,
    ),
    slot(
        "comment.next",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "comments.next",
        None,
        Some("comment.next"),
        None,
    ),
    slot(
        "comment.show_pane",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "review.showPane",
        None,
        Some("comment.togglePane"),
        None,
    ),
    slot(
        "compare.documents",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "compare.title",
        None,
        Some("compare.documents"),
        None,
    ),
    slot(
        "review.merge",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "ribbon.slots.merge",
        None,
        Some("compare.merge3Way"),
        None,
    ),
    slot(
        "review.inspectPrivacy",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "ribbon.slots.privacy",
        None,
        Some("privacy.auditMetadata"),
        None,
    ),
    slot(
        "review.redact",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "ribbon.slots.redact",
        None,
        Some("redact.listMarks"),
        None,
    ),
    slot(
        "version.history",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "versionHistory.title",
        None,
        Some("version.togglePane"),
        None,
    ),
    slot(
        "version.save_named",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "versionHistory.saveNamed",
        None,
        Some("version.saveNamed"),
        None,
    ),
    slot(
        "review.protectDocument",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "protectDocument.slotLabel",
        None,
        Some("review.setDocumentProtection"),
        None,
    ),
    slot(
        "file.properties",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.documentProperties",
        None,
        Some("doc.getProperties"),
        None,
    ),
    slot(
        "edit.goTo",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.goTo",
        None,
        Some("nav.goTo"),
        None,
    ),
    slot(
        "insert.symbol",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "desktop.insertSymbol",
        None,
        Some("insert.symbol"),
        None,
    ),
    slot(
        "insert.dropCap",
        SlotDispatchKind::Dialog,
        SlotShape::Icon,
        "dropCap.title",
        None,
        Some("paragraph.dropCap"),
        None,
    ),
    slot(
        "view.uiScale",
        SlotDispatchKind::Value,
        SlotShape::Dropdown,
        "view.uiScale",
        None,
        Some("view.setUiScale"),
        None,
    ),
    slot(
        "view.styleSpotlight",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.styleSpotlight",
        None,
        Some("view.toggleStyleSpotlight"),
        None,
    ),
    slot(
        "view.languageTags",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.languageTags",
        None,
        Some("view.toggleLanguageTags"),
        None,
    ),
    slot(
        "view.ribbonCollapsed",
        SlotDispatchKind::Command,
        SlotShape::Icon,
        "view.ribbonCollapsed",
        None,
        Some("view.toggleRibbonCollapsed"),
        None,
    ),
];

/// Modern Word Ribbon tabs (`File` backstage, `Home`, `Insert`, `Design`, `Layout`, `References`,
/// `Review`, `View`, plus contextual `Table` and `Picture`).
pub const RIBBON_TABS: &[RibbonTab] = &[
    RibbonTab {
        id: "file",
        label_key: "ribbon.file",
        is_backstage: true,
        context: None,
        groups: &[RibbonGroup {
            id: "file.document",
            label_key: "ribbon.file",
            slots: &[
                "file.startScreen",
                "file.new",
                "file.newFromTemplate",
                "file.open",
                "file.save",
                "file.saveAs",
                "file.exportMarkdown",
                "file.exportOdt",
                "file.exportFodt",
                "file.exportHwpx",
                "file.exportRtf",
                "file.exportTxt",
                "file.exportHtml",
                "file.exportEpub",
                "file.exportPdf",
                "file.exportMulti",
                "file.print",
                "file.updateAttachedTemplate",
                "file.properties",
                "file.documentLibrary",
                "app.settings",
                "file.exit",
            ],
        }],
    },
    RibbonTab {
        id: "home",
        label_key: "ribbon.home",
        is_backstage: false,
        context: None,
        groups: &[
            RibbonGroup {
                id: "home.history",
                label_key: "formattingBar.groups.history",
                slots: &["edit.undo", "edit.redo"],
            },
            RibbonGroup {
                id: "home.clipboard",
                label_key: "desktop.clipboard",
                slots: &[
                    "edit.paste",
                    "edit.pasteSpecial",
                    "edit.cut",
                    "edit.copy",
                    "edit.formatPainter",
                ],
            },
            RibbonGroup {
                id: "home.font",
                label_key: "formattingBar.groups.font",
                slots: &[
                    "font.family",
                    "font.size",
                    "text.bold",
                    "text.italic",
                    "text.underline",
                    "text.strike",
                    "text.subscript",
                    "text.superscript",
                    "text.highlight",
                    "text.color",
                    "text.clearFormatting",
                    "format.font",
                ],
            },
            RibbonGroup {
                id: "home.paragraph",
                label_key: "dialogs.paragraph.title",
                slots: &[
                    "paragraph.listBullet",
                    "paragraph.listOrdered",
                    "paragraph.multilevelList",
                    "paragraph.chapterNumbering",
                    "paragraph.restartNumbering",
                    "paragraph.continueNumbering",
                    "paragraph.decreaseIndent",
                    "paragraph.increaseIndent",
                    "paragraph.alignLeft",
                    "paragraph.alignCenter",
                    "paragraph.alignRight",
                    "paragraph.alignJustify",
                    "paragraph.lineSpacing",
                    "paragraph.shading",
                    "paragraph.borders",
                    "paragraph.contextualSpacing",
                    "format.paragraph",
                    "format.tabs",
                    "format.bordersAndShading",
                ],
            },
            RibbonGroup {
                id: "home.styles",
                label_key: "formattingBar.groups.styles",
                slots: &[
                    "styles.gallery",
                    "styles.new",
                    "styles.modify",
                    "style.updateFromSelection",
                    "styles.manage",
                    "styles.inspector",
                ],
            },
            RibbonGroup {
                id: "home.editing",
                label_key: "desktop.editing",
                slots: &["edit.find", "edit.replace", "edit.goTo", "edit.selectAll"],
            },
        ],
    },
    RibbonTab {
        id: "insert",
        label_key: "ribbon.insert",
        is_backstage: false,
        context: None,
        groups: &[
            RibbonGroup {
                id: "insert.pages",
                label_key: "toolbar.break",
                slots: &[
                    "insert.pageBreak",
                    "insert.sectionBreakNextPage",
                    "insert.sectionBreakContinuous",
                    "insert.sectionBreakEvenPage",
                    "insert.sectionBreakOddPage",
                ],
            },
            RibbonGroup {
                id: "insert.tables",
                label_key: "formattingBar.groups.table",
                slots: &["insert.table", "table.convertTextToTable"],
            },
            RibbonGroup {
                id: "insert.illustrations",
                label_key: "formattingBar.groups.image",
                slots: &[
                    "insert.image",
                    "insert.shape",
                    "insert.textBox",
                    "insert.smartArt",
                    "insert.barcode",
                ],
            },
            RibbonGroup {
                id: "insert.links",
                label_key: "formattingBar.insertLink",
                slots: &["insert.hyperlink", "insert.bookmark"],
            },
            RibbonGroup {
                id: "insert.headerFooter",
                label_key: "desktop.headerAndFooter",
                slots: &["insert.header", "insert.footer", "insert.pageNumber"],
            },
            RibbonGroup {
                id: "insert.symbols",
                label_key: "desktop.symbols",
                slots: &["insert.equation", "insert.symbol", "insert.dropCap"],
            },
            RibbonGroup {
                id: "insert.forms",
                label_key: "forms.group",
                slots: &[
                    "insert.contentControl",
                    "form.properties",
                    "form.designMode",
                    "form.prevField",
                    "form.nextField",
                    "form.validateAll",
                    "form.removeControl",
                ],
            },
            RibbonGroup {
                id: "insert.objects",
                label_key: "desktop.objectSubmenu",
                slots: &["insert.oleObject", "insert.media"],
            },
        ],
    },
    RibbonTab {
        id: "design",
        label_key: "ribbon.design",
        is_backstage: false,
        context: None,
        groups: &[
            RibbonGroup {
                id: "design.documentFormatting",
                label_key: "desktop.documentFormatting",
                slots: &["design.themes", "design.colors", "design.fonts"],
            },
            RibbonGroup {
                id: "design.pageBackground",
                label_key: "desktop.pageBackground",
                slots: &["insert.watermark", "design.pageColor", "design.pageBorders"],
            },
        ],
    },
    RibbonTab {
        id: "layout",
        label_key: "ribbon.layout",
        is_backstage: false,
        context: None,
        groups: &[
            RibbonGroup {
                id: "layout.pageSetup",
                label_key: "desktop.pageSetupGroup",
                slots: &[
                    "layout.margins",
                    "layout.orientation",
                    "layout.pageSize",
                    "layout.columns",
                    "layout.lineNumbers",
                    "layout.hyphenation",
                    "layout.pageSetup",
                ],
            },
            RibbonGroup {
                id: "layout.paragraph",
                label_key: "dialogs.paragraph.title",
                slots: &[
                    "paragraph.decreaseIndent",
                    "paragraph.increaseIndent",
                    "paragraph.lineSpacing",
                    "layout.paragraphComposer",
                ],
            },
        ],
    },
    RibbonTab {
        id: "references",
        label_key: "ribbon.references",
        is_backstage: false,
        context: None,
        groups: &[
            RibbonGroup {
                id: "references.toc",
                label_key: "toolbar.tableOfContents",
                slots: &["insert.toc"],
            },
            RibbonGroup {
                id: "references.footnotes",
                label_key: "desktop.footnotes",
                slots: &["insert.footnote", "insert.endnote"],
            },
            RibbonGroup {
                id: "references.captions",
                label_key: "ribbon.groups.captions",
                slots: &[
                    "insert.caption",
                    "insert.tableOfFigures",
                    "insert.crossReference",
                    "fields.updateAll",
                ],
            },
            RibbonGroup {
                id: "references.citations",
                label_key: "ribbon.groups.citations",
                slots: &[
                    "bibliography.insertCitation",
                    "bibliography.manageSources",
                    "bibliography.style",
                    "bibliography.insertBibliography",
                ],
            },
            RibbonGroup {
                id: "references.index",
                label_key: "ribbon.groups.index",
                slots: &[
                    "insert.markIndexEntry",
                    "insert.markTcEntry",
                    "insert.index",
                    "index.applyConcordance",
                ],
            },
            RibbonGroup {
                id: "references.master",
                label_key: "desktop.masterDocument",
                slots: &["master.manage", "master.convertToMaster"],
            },
        ],
    },
    RibbonTab {
        id: "review",
        label_key: "ribbon.tabs.review",
        is_backstage: false,
        context: None,
        groups: &[
            RibbonGroup {
                id: "review.proofing",
                label_key: "ribbon.groups.proofing",
                slots: &[
                    "tools.spelling",
                    "tools.compliance",
                    "tools.thesaurus",
                    "tools.wordCount",
                    "tools.language",
                    "tools.languagesOverview",
                    "tools.dictionaries",
                    "tools.fontViewer",
                    "tools.mailMerge",
                ],
            },
            RibbonGroup {
                id: "review.comments",
                label_key: "ribbon.groups.comments",
                slots: &[
                    "comment.new",
                    "comment.delete",
                    "comment.prev",
                    "comment.next",
                    "comment.show_pane",
                ],
            },
            RibbonGroup {
                id: "review.tracking",
                label_key: "ribbon.groups.tracking",
                slots: &[
                    "review.track_changes",
                    "review.markup_mode",
                    "review.show_markup",
                    "review.reviewing_pane",
                    "review.protectDocument",
                    "review.inspectPrivacy",
                    "review.redact",
                ],
            },
            RibbonGroup {
                id: "review.changes",
                label_key: "ribbon.groups.changes",
                slots: &[
                    "review.accept",
                    "review.accept_next",
                    "review.accept_all",
                    "review.reject",
                    "review.reject_next",
                    "review.reject_all",
                    "review.prev_change",
                    "review.next_change",
                ],
            },
            RibbonGroup {
                id: "review.compare",
                label_key: "ribbon.groups.compare",
                slots: &["compare.documents", "review.merge"],
            },
            RibbonGroup {
                id: "review.history",
                label_key: "ribbon.groups.history",
                slots: &["version.history", "version.save_named"],
            },
        ],
    },
    RibbonTab {
        id: "view",
        label_key: "ribbon.view",
        is_backstage: false,
        context: None,
        groups: &[
            RibbonGroup {
                id: "view.views",
                label_key: "desktop.viewsGroup",
                slots: &[
                    "view.printLayout",
                    "view.webLayout",
                    "view.outlineView",
                    "view.draftView",
                    "view.readMode",
                    "view.fullScreen",
                    "view.printPreview",
                    "view.chrome_mode",
                    "view.direction",
                    "view.setLocale",
                ],
            },
            RibbonGroup {
                id: "view.show",
                label_key: "desktop.showGroup",
                slots: &[
                    "view.ruler",
                    "view.gridlines",
                    "view.snapToGrid",
                    "view.baselineGrid",
                    "view.boundaries",
                    "view.gridConfig",
                    "view.styleSpotlight",
                    "view.languageTags",
                    "view.paragraphMarks",
                    "view.hideWhitespace",
                    "view.navigationPane",
                    "tools.spelling",
                    "tools.language",
                    "tools.wordCount",
                ],
            },
            RibbonGroup {
                id: "view.appearance",
                label_key: "desktop.appearanceGroup",
                slots: &[
                    "view.theme",
                    "view.darkCanvas",
                    "view.uiScale",
                    "view.ribbonCollapsed",
                ],
            },
            RibbonGroup {
                id: "view.zoom",
                label_key: "formattingBar.groups.zoom",
                slots: &[
                    "view.zoom_in",
                    "view.zoom_out",
                    "view.zoom",
                    "view.singlePage",
                    "view.multiPage",
                    "view.bookView",
                    "view.zoom_fit_width",
                    "view.zoom_fit_page",
                    "view.zoom_optimal",
                ],
            },
            RibbonGroup {
                id: "view.window",
                label_key: "desktop.windowGroup",
                slots: &["view.splitView", "view.splitSideBySide"],
            },
        ],
    },
    RibbonTab {
        id: "table",
        label_key: "ribbon.tableTools",
        is_backstage: false,
        context: Some(ContextKind::Table),
        groups: &[
            RibbonGroup {
                id: "table.rowsColumns",
                label_key: "desktop.tableRowsAndColumns",
                slots: &[
                    "table.insertRowAbove",
                    "table.insertRowBelow",
                    "table.deleteRow",
                    "table.insertColumnLeft",
                    "table.insertColumnRight",
                    "table.deleteColumn",
                ],
            },
            RibbonGroup {
                id: "table.merge",
                label_key: "table.mergeCells",
                slots: &["table.mergeCells", "table.splitCell"],
            },
            RibbonGroup {
                id: "table.style",
                label_key: "formattingBar.groups.table",
                slots: &[
                    "table.cellFill",
                    "table.cellBorders",
                    "table.cellAlign",
                    "table.rowHeight",
                    "table.properties",
                    "table.editTableStyle",
                ],
            },
            RibbonGroup {
                id: "table.data",
                label_key: "desktop.tableDataGroup",
                slots: &["table.sort", "table.convertTableToText", "table.formula"],
            },
        ],
    },
    RibbonTab {
        id: "picture",
        label_key: "ribbon.pictureTools",
        is_backstage: false,
        context: Some(ContextKind::Picture),
        groups: &[
            RibbonGroup {
                id: "picture.adjust",
                label_key: "picture.adjust",
                slots: &["image.colorMode", "image.compress", "image.resetEffects"],
            },
            RibbonGroup {
                id: "picture.arrange",
                label_key: "desktop.pictureArrange",
                slots: &[
                    "image.wrap",
                    "image.rotateClockwise",
                    "image.flipHorizontal",
                    "image.flipVertical",
                ],
            },
            RibbonGroup {
                id: "picture.size",
                label_key: "desktop.pictureSize",
                slots: &[
                    "image.crop",
                    "image.resize",
                    "image.properties",
                    "image.delete",
                ],
            },
        ],
    },
    RibbonTab {
        id: "headerFooter",
        label_key: "desktop.headerAndFooter",
        is_backstage: false,
        context: Some(ContextKind::HeaderFooter),
        groups: &[
            RibbonGroup {
                id: "headerFooter.insert",
                label_key: "desktop.headerAndFooter",
                slots: &[
                    "insert.header",
                    "insert.footer",
                    "insert.pageNumber",
                    "headerFooter.totalPages",
                    "headerFooter.insertDate",
                ],
            },
            RibbonGroup {
                id: "headerFooter.navigation",
                label_key: "headerFooter.navigation",
                slots: &[
                    "headerFooter.goToHeader",
                    "headerFooter.goToFooter",
                    "headerFooter.prevSection",
                    "headerFooter.nextSection",
                ],
            },
            RibbonGroup {
                id: "headerFooter.options",
                label_key: "headerFooter.options",
                slots: &[
                    "headerFooter.differentFirstPage",
                    "headerFooter.differentOddEven",
                    "headerFooter.linkToPrevious",
                ],
            },
            RibbonGroup {
                id: "headerFooter.position",
                label_key: "headerFooter.position",
                slots: &["headerFooter.headerDistance", "headerFooter.footerDistance"],
            },
            RibbonGroup {
                id: "headerFooter.close",
                label_key: "common.close",
                slots: &[
                    "headerFooter.removeHeader",
                    "headerFooter.removeFooter",
                    "headerFooter.close",
                ],
            },
        ],
    },
    RibbonTab {
        id: "equation",
        label_key: "ribbon.equationTools",
        is_backstage: false,
        context: Some(ContextKind::Equation),
        groups: &[
            RibbonGroup {
                id: "equation.tools",
                label_key: "equation.tools",
                slots: &[
                    "equation.edit",
                    "equation.fraction",
                    "equation.sqrt",
                    "equation.integral",
                    "equation.sum",
                    "equation.matrix",
                    "equation.brackets",
                    "equation.superscript",
                    "equation.subscript",
                ],
            },
            RibbonGroup {
                id: "equation.symbols",
                label_key: "equation.symbols",
                slots: &["insert.symbol", "equation.remove"],
            },
        ],
    },
    RibbonTab {
        id: "shape",
        label_key: "ribbon.shapeFormat",
        is_backstage: false,
        context: Some(ContextKind::Shape),
        groups: &[
            RibbonGroup {
                id: "shape.insert",
                label_key: "toolbar.insert",
                slots: &["insert.shape", "insert.textBox"],
            },
            RibbonGroup {
                id: "shape.style",
                label_key: "shape.stylesGroup",
                slots: &[
                    "shape.properties",
                    "shape.fillColor",
                    "shape.outlineColor",
                    "shape.outlineDash",
                ],
            },
            RibbonGroup {
                id: "shape.textBox",
                label_key: "toolbar.insertTextBox",
                slots: &["shape.editText", "shape.linkTextBox", "shape.unlinkTextBox"],
            },
            RibbonGroup {
                id: "shape.arrange",
                label_key: "desktop.pictureArrange",
                slots: &[
                    "shape.wrap",
                    "shape.rotateClockwise",
                    "shape.flipHorizontal",
                    "shape.flipVertical",
                ],
            },
            RibbonGroup {
                id: "shape.size",
                label_key: "desktop.pictureSize",
                slots: &["shape.resize", "shape.delete"],
            },
        ],
    },
];

/// Classic Word 2010 top-level dropdown menus (`File`, `Edit`, `View`, `Insert`, `Format`,
/// `Table`, `Tools`, `Review`, `Window`, `Help`).
pub const CLASSIC_MENUS: &[ClassicMenu] = &[
    ClassicMenu {
        id: "file",
        label_key: "classicMenu.file",
        items: &[
            ClassicMenuItem::Slot("file.startScreen"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("file.new"),
            ClassicMenuItem::Slot("file.newFromTemplate"),
            ClassicMenuItem::Slot("file.open"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("file.save"),
            ClassicMenuItem::Slot("file.saveAs"),
            ClassicMenuItem::Submenu {
                label_key: "toolbar.export",
                items: &[
                    ClassicMenuItem::Slot("file.exportMarkdown"),
                    ClassicMenuItem::Slot("file.exportOdt"),
                    ClassicMenuItem::Slot("file.exportFodt"),
                    ClassicMenuItem::Slot("file.exportHwpx"),
                    ClassicMenuItem::Slot("file.exportRtf"),
                    ClassicMenuItem::Slot("file.exportTxt"),
                    ClassicMenuItem::Slot("file.exportHtml"),
                    ClassicMenuItem::Slot("file.exportEpub"),
                    ClassicMenuItem::Slot("file.exportPdf"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("file.exportMulti"),
                ],
            },
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("layout.pageSetup"),
            ClassicMenuItem::Slot("view.printPreview"),
            ClassicMenuItem::Slot("file.print"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("file.properties"),
            ClassicMenuItem::Slot("file.documentLibrary"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("file.exit"),
        ],
    },
    ClassicMenu {
        id: "edit",
        label_key: "classicMenu.edit",
        items: &[
            ClassicMenuItem::Slot("edit.undo"),
            ClassicMenuItem::Slot("edit.redo"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("edit.cut"),
            ClassicMenuItem::Slot("edit.copy"),
            ClassicMenuItem::Slot("edit.paste"),
            ClassicMenuItem::Slot("edit.pastePlain"),
            ClassicMenuItem::Slot("edit.pasteSpecial"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("edit.selectAll"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("edit.find"),
            ClassicMenuItem::Slot("edit.replace"),
            ClassicMenuItem::Slot("edit.goTo"),
        ],
    },
    ClassicMenu {
        id: "view",
        label_key: "classicMenu.view",
        items: &[
            ClassicMenuItem::Slot("view.printLayout"),
            ClassicMenuItem::Slot("view.webLayout"),
            ClassicMenuItem::Slot("view.outlineView"),
            ClassicMenuItem::Slot("view.draftView"),
            ClassicMenuItem::Slot("view.readMode"),
            ClassicMenuItem::Slot("view.fullScreen"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("view.ruler"),
            ClassicMenuItem::Slot("view.gridlines"),
            ClassicMenuItem::Slot("view.snapToGrid"),
            ClassicMenuItem::Slot("view.baselineGrid"),
            ClassicMenuItem::Slot("view.boundaries"),
            ClassicMenuItem::Slot("view.gridConfig"),
            ClassicMenuItem::Slot("view.styleSpotlight"),
            ClassicMenuItem::Slot("view.languageTags"),
            ClassicMenuItem::Slot("view.paragraphMarks"),
            ClassicMenuItem::Slot("view.hideWhitespace"),
            ClassicMenuItem::Slot("view.navigationPane"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("view.singlePage"),
            ClassicMenuItem::Slot("view.multiPage"),
            ClassicMenuItem::Slot("view.bookView"),
            ClassicMenuItem::Slot("view.splitView"),
            ClassicMenuItem::Slot("view.splitSideBySide"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("view.zoom_in"),
            ClassicMenuItem::Slot("view.zoom_out"),
            ClassicMenuItem::Slot("view.zoom"),
            ClassicMenuItem::Slot("view.zoom_fit_width"),
            ClassicMenuItem::Slot("view.zoom_fit_page"),
            ClassicMenuItem::Slot("view.zoom_optimal"),
        ],
    },
    ClassicMenu {
        id: "insert",
        label_key: "classicMenu.insert",
        items: &[
            ClassicMenuItem::Submenu {
                label_key: "toolbar.break",
                items: &[
                    ClassicMenuItem::Slot("insert.pageBreak"),
                    ClassicMenuItem::Slot("insert.sectionBreakNextPage"),
                    ClassicMenuItem::Slot("insert.sectionBreakContinuous"),
                    ClassicMenuItem::Slot("insert.sectionBreakEvenPage"),
                    ClassicMenuItem::Slot("insert.sectionBreakOddPage"),
                ],
            },
            ClassicMenuItem::Slot("insert.pageNumber"),
            ClassicMenuItem::Slot("insert.header"),
            ClassicMenuItem::Slot("insert.footer"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("insert.footnote"),
            ClassicMenuItem::Slot("insert.endnote"),
            ClassicMenuItem::Slot("insert.toc"),
            ClassicMenuItem::Slot("insert.caption"),
            ClassicMenuItem::Slot("insert.tableOfFigures"),
            ClassicMenuItem::Slot("insert.crossReference"),
            ClassicMenuItem::Slot("fields.updateAll"),
            ClassicMenuItem::Slot("insert.markIndexEntry"),
            ClassicMenuItem::Slot("insert.markTcEntry"),
            ClassicMenuItem::Slot("insert.index"),
            ClassicMenuItem::Slot("index.applyConcordance"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("bibliography.insertCitation"),
            ClassicMenuItem::Slot("bibliography.style"),
            ClassicMenuItem::Slot("bibliography.insertBibliography"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("insert.image"),
            ClassicMenuItem::Slot("insert.shape"),
            ClassicMenuItem::Slot("insert.textBox"),
            ClassicMenuItem::Slot("insert.smartArt"),
            ClassicMenuItem::Slot("insert.barcode"),
            ClassicMenuItem::Slot("insert.table"),
            ClassicMenuItem::Slot("insert.equation"),
            ClassicMenuItem::Slot("insert.symbol"),
            ClassicMenuItem::Slot("insert.bookmark"),
            ClassicMenuItem::Slot("insert.hyperlink"),
            ClassicMenuItem::Submenu {
                label_key: "forms.group",
                items: &[
                    ClassicMenuItem::Slot("insert.contentControl"),
                    ClassicMenuItem::Slot("form.properties"),
                    ClassicMenuItem::Slot("form.designMode"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("form.prevField"),
                    ClassicMenuItem::Slot("form.nextField"),
                    ClassicMenuItem::Slot("form.validateAll"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("form.removeControl"),
                ],
            },
            ClassicMenuItem::Submenu {
                label_key: "desktop.objectSubmenu",
                items: &[
                    ClassicMenuItem::Slot("insert.oleObject"),
                    ClassicMenuItem::Slot("insert.media"),
                ],
            },
        ],
    },
    ClassicMenu {
        id: "format",
        label_key: "classicMenu.format",
        items: &[
            ClassicMenuItem::Slot("format.font"),
            ClassicMenuItem::Slot("format.paragraph"),
            ClassicMenuItem::Submenu {
                label_key: "lists.ariaLabel",
                items: &[
                    ClassicMenuItem::Slot("paragraph.listBullet"),
                    ClassicMenuItem::Slot("paragraph.listOrdered"),
                    ClassicMenuItem::Slot("paragraph.multilevelList"),
                    ClassicMenuItem::Slot("paragraph.chapterNumbering"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("paragraph.restartNumbering"),
                    ClassicMenuItem::Slot("paragraph.continueNumbering"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("paragraph.decreaseIndent"),
                    ClassicMenuItem::Slot("paragraph.increaseIndent"),
                ],
            },
            ClassicMenuItem::Slot("format.bordersAndShading"),
            ClassicMenuItem::Slot("format.tabs"),
            ClassicMenuItem::Slot("insert.dropCap"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("design.themes"),
            ClassicMenuItem::Slot("design.colors"),
            ClassicMenuItem::Slot("design.fonts"),
            ClassicMenuItem::Slot("insert.watermark"),
            ClassicMenuItem::Slot("design.pageColor"),
            ClassicMenuItem::Slot("design.pageBorders"),
            ClassicMenuItem::Slot("layout.columns"),
            ClassicMenuItem::Slot("layout.lineNumbers"),
            ClassicMenuItem::Slot("layout.paragraphComposer"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("styles.gallery"),
            ClassicMenuItem::Slot("styles.new"),
            ClassicMenuItem::Slot("styles.modify"),
            ClassicMenuItem::Slot("style.updateFromSelection"),
            ClassicMenuItem::Slot("styles.manage"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("image.compress"),
            ClassicMenuItem::Submenu {
                label_key: "ribbon.pictureTools",
                items: &[
                    ClassicMenuItem::Slot("image.colorMode"),
                    ClassicMenuItem::Slot("image.compress"),
                    ClassicMenuItem::Slot("image.resetEffects"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("image.wrap"),
                    ClassicMenuItem::Slot("image.rotateClockwise"),
                    ClassicMenuItem::Slot("image.flipHorizontal"),
                    ClassicMenuItem::Slot("image.flipVertical"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("image.crop"),
                    ClassicMenuItem::Slot("image.resize"),
                    ClassicMenuItem::Slot("image.properties"),
                    ClassicMenuItem::Slot("image.delete"),
                ],
            },
            ClassicMenuItem::Slot("insert.shape"),
            ClassicMenuItem::Slot("insert.textBox"),
            ClassicMenuItem::Slot("shape.properties"),
            ClassicMenuItem::Submenu {
                label_key: "ribbon.shapeFormat",
                items: &[
                    ClassicMenuItem::Slot("shape.properties"),
                    ClassicMenuItem::Slot("shape.fillColor"),
                    ClassicMenuItem::Slot("shape.outlineColor"),
                    ClassicMenuItem::Slot("shape.outlineDash"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("shape.editText"),
                    ClassicMenuItem::Slot("shape.linkTextBox"),
                    ClassicMenuItem::Slot("shape.unlinkTextBox"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("shape.wrap"),
                    ClassicMenuItem::Slot("shape.rotateClockwise"),
                    ClassicMenuItem::Slot("shape.flipHorizontal"),
                    ClassicMenuItem::Slot("shape.flipVertical"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("shape.resize"),
                    ClassicMenuItem::Slot("shape.delete"),
                ],
            },
            ClassicMenuItem::Slot("form.properties"),
            ClassicMenuItem::Submenu {
                label_key: "forms.group",
                items: &[
                    ClassicMenuItem::Slot("insert.contentControl"),
                    ClassicMenuItem::Slot("form.properties"),
                    ClassicMenuItem::Slot("form.designMode"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("form.prevField"),
                    ClassicMenuItem::Slot("form.nextField"),
                    ClassicMenuItem::Slot("form.validateAll"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("form.removeControl"),
                ],
            },
            ClassicMenuItem::Submenu {
                label_key: "ribbon.equationTools",
                items: &[
                    ClassicMenuItem::Slot("equation.edit"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("equation.fraction"),
                    ClassicMenuItem::Slot("equation.sqrt"),
                    ClassicMenuItem::Slot("equation.integral"),
                    ClassicMenuItem::Slot("equation.sum"),
                    ClassicMenuItem::Slot("equation.matrix"),
                    ClassicMenuItem::Slot("equation.brackets"),
                    ClassicMenuItem::Slot("equation.superscript"),
                    ClassicMenuItem::Slot("equation.subscript"),
                    ClassicMenuItem::Separator,
                    ClassicMenuItem::Slot("equation.remove"),
                ],
            },
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("text.clearFormatting"),
        ],
    },
    ClassicMenu {
        id: "table",
        label_key: "classicMenu.table",
        items: &[
            ClassicMenuItem::Slot("insert.table"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("table.insertRowAbove"),
            ClassicMenuItem::Slot("table.insertRowBelow"),
            ClassicMenuItem::Slot("table.insertColumnLeft"),
            ClassicMenuItem::Slot("table.insertColumnRight"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("table.deleteRow"),
            ClassicMenuItem::Slot("table.deleteColumn"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("table.mergeCells"),
            ClassicMenuItem::Slot("table.splitCell"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("table.rowHeight"),
            ClassicMenuItem::Slot("table.properties"),
            ClassicMenuItem::Slot("table.editTableStyle"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("table.sort"),
            ClassicMenuItem::Slot("table.convertTextToTable"),
            ClassicMenuItem::Slot("table.convertTableToText"),
            ClassicMenuItem::Slot("table.formula"),
        ],
    },
    ClassicMenu {
        id: "tools",
        label_key: "classicMenu.tools",
        items: &[
            ClassicMenuItem::Slot("tools.spelling"),
            ClassicMenuItem::Slot("tools.compliance"),
            ClassicMenuItem::Slot("tools.thesaurus"),
            ClassicMenuItem::Slot("tools.language"),
            ClassicMenuItem::Slot("tools.languagesOverview"),
            ClassicMenuItem::Slot("tools.wordCount"),
            ClassicMenuItem::Slot("tools.dictionaries"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("tools.fontViewer"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("layout.hyphenation"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("fields.updateAll"),
            ClassicMenuItem::Slot("master.manage"),
            ClassicMenuItem::Slot("master.convertToMaster"),
            ClassicMenuItem::Slot("bibliography.manageSources"),
            ClassicMenuItem::Slot("tools.mailMerge"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("file.updateAttachedTemplate"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("app.settings"),
        ],
    },
    ClassicMenu {
        id: "review",
        label_key: "classicMenu.review",
        items: &[
            ClassicMenuItem::Slot("review.track_changes"),
            ClassicMenuItem::Slot("review.markup_mode"),
            ClassicMenuItem::Slot("review.show_markup"),
            ClassicMenuItem::Slot("review.reviewing_pane"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("review.prev_change"),
            ClassicMenuItem::Slot("review.next_change"),
            ClassicMenuItem::Slot("review.accept"),
            ClassicMenuItem::Slot("review.accept_next"),
            ClassicMenuItem::Slot("review.accept_all"),
            ClassicMenuItem::Slot("review.reject"),
            ClassicMenuItem::Slot("review.reject_next"),
            ClassicMenuItem::Slot("review.reject_all"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("comment.new"),
            ClassicMenuItem::Slot("comment.delete"),
            ClassicMenuItem::Slot("comment.prev"),
            ClassicMenuItem::Slot("comment.next"),
            ClassicMenuItem::Slot("comment.show_pane"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("compare.documents"),
            ClassicMenuItem::Slot("review.merge"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("version.history"),
            ClassicMenuItem::Slot("version.save_named"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("review.protectDocument"),
            ClassicMenuItem::Slot("review.inspectPrivacy"),
            ClassicMenuItem::Slot("review.redact"),
        ],
    },
    ClassicMenu {
        id: "window",
        label_key: "classicMenu.window",
        items: &[ClassicMenuItem::Slot("window.newWindow")],
    },
    ClassicMenu {
        id: "help",
        label_key: "classicMenu.help",
        items: &[
            ClassicMenuItem::Slot("help.onlineHelp"),
            ClassicMenuItem::Slot("help.howTo"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("help.checkForUpdates"),
            ClassicMenuItem::Slot("help.about"),
        ],
    },
];

/// Classic Word 2010 toggleable icon toolbars (`Standard`, `Formatting`, `Reviewing`).
pub const CLASSIC_TOOLBARS: &[ClassicToolbar] = &[
    ClassicToolbar {
        id: "standard",
        label_key: "classicMenu.toolbarStandard",
        slots: &[
            "file.new",
            "file.open",
            "file.save",
            "file.print",
            "edit.cut",
            "edit.copy",
            "edit.paste",
            "edit.formatPainter",
            "edit.undo",
            "edit.redo",
            "insert.hyperlink",
            "insert.table",
            "insert.image",
            "edit.find",
            "tools.spelling",
            "view.paragraphMarks",
            "view.zoom_out",
            "view.zoom",
            "view.zoom_in",
            "view.chrome_mode",
            "view.direction",
        ],
    },
    ClassicToolbar {
        id: "formatting",
        label_key: "classicMenu.toolbarFormatting",
        slots: &[
            "styles.gallery",
            "font.family",
            "font.size",
            "text.bold",
            "text.italic",
            "text.underline",
            "text.strike",
            "paragraph.alignLeft",
            "paragraph.alignCenter",
            "paragraph.alignRight",
            "paragraph.alignJustify",
            "paragraph.lineSpacing",
            "paragraph.listOrdered",
            "paragraph.listBullet",
            "paragraph.decreaseIndent",
            "paragraph.increaseIndent",
            "paragraph.borders",
            "text.highlight",
            "text.color",
        ],
    },
    ClassicToolbar {
        id: "reviewing",
        label_key: "classicToolbar.reviewing",
        slots: &[
            "review.track_changes",
            "review.markup_mode",
            "review.show_markup",
            "review.reviewing_pane",
            "review.prev_change",
            "review.next_change",
            "review.accept",
            "review.accept_next",
            "review.accept_all",
            "review.reject",
            "review.reject_next",
            "review.reject_all",
            "comment.new",
            "comment.delete",
            "comment.prev",
            "comment.next",
            "comment.show_pane",
            "compare.documents",
            "version.history",
            "version.save_named",
            "review.protectDocument",
        ],
    },
];

/// Looks up the static [`SlotDescriptor`] for `slot_id`, if registered.
#[must_use]
pub fn slot_descriptor(slot_id: &str) -> Option<&'static SlotDescriptor> {
    SLOT_REGISTRY.iter().find(|desc| desc.id == slot_id)
}

fn not_wired_state(session: &EditorSession) -> SlotState {
    let key = "disabledReason.notWired";
    SlotState {
        enabled: false,
        active: false,
        reason_key: Some(key),
        disabled_reason: catalog(session.locale()).translate(key),
    }
}

fn parse_direct_jc_alignment(raw: &str) -> Option<ParagraphAlignment> {
    match raw {
        "left" | "start" => Some(ParagraphAlignment::Left),
        "center" => Some(ParagraphAlignment::Center),
        "right" | "end" => Some(ParagraphAlignment::Right),
        "both" => Some(ParagraphAlignment::Both),
        "distribute" => Some(ParagraphAlignment::Distribute),
        "lowKashida" => Some(ParagraphAlignment::LowKashida),
        "mediumKashida" => Some(ParagraphAlignment::MediumKashida),
        "highKashida" => Some(ParagraphAlignment::HighKashida),
        "thaiDistribute" => Some(ParagraphAlignment::ThaiDistribute),
        _ => None,
    }
}

fn active_paragraph_alignment(session: &EditorSession) -> Option<ParagraphAlignment> {
    let story = session.selection().story();
    let part = story_part(session.package(), story)?;
    let para = find_element_in_part(part, session.ordered_selection().start.paragraph_id)?;
    if let Some(direct_jc) = para
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .filter_map(|c| c.as_element().filter(|e| e.is_wml("jc")))
                .filter_map(|jc| jc.wml_attr("val").and_then(parse_direct_jc_alignment))
                .next_back()
        })
    {
        return Some(direct_jc);
    }
    let cascade = build_cascade(session);
    Some(resolve_para_with_cascade(&cascade, para).alignment)
}

fn active_list_kind(session: &EditorSession) -> Option<ListKind> {
    let story = session.selection().story();
    let part = story_part(session.package(), story)?;
    let para = find_element_in_part(part, session.ordered_selection().start.paragraph_id)?;
    let (num_id, _) = extract_paragraph_num_pr(para)?;
    Some(num_id_list_kind(session, &num_id).unwrap_or(ListKind::Ordered))
}

fn wml_flag_is_enabled(elem: &OoxmlElement) -> bool {
    elem.wml_attr("val")
        .is_none_or(|v| v != "0" && v != "false")
}

fn is_even_and_odd_headers_enabled(session: &EditorSession) -> bool {
    let Some(settings_id) = settings_part_id(session.package()) else {
        return false;
    };
    let Some(part) = session.package().part(&settings_id) else {
        return false;
    };
    part.root
        .children
        .iter()
        .filter_map(|c| c.as_element())
        .find(|e| e.is_wml("evenAndOddHeaders"))
        .is_some_and(|e| wml_flag_is_enabled(e))
}

fn is_different_first_page_enabled(session: &EditorSession) -> bool {
    let (sec_idx, _) = active_hf_section_and_slot(session);
    read_section_hf_state(session.package(), sec_idx).different_first_page
}

fn is_link_to_previous_enabled(session: &EditorSession) -> bool {
    let (sec_idx, slot_opt) = active_hf_section_and_slot(session);
    if sec_idx == 0 {
        return false;
    }
    let (kind, hf_type) = slot_opt
        .map_or((HeaderFooterKind::Header, HeaderFooterType::Default), |s| {
            (s.0, s.1)
        });
    read_section_hf_state(session.package(), sec_idx)
        .slot(kind, hf_type)
        .linked_to_previous
}

fn active_equation_node_id(session: &EditorSession) -> Option<NodeId> {
    let part = story_part(session.package(), session.selection().story())?;
    let para = find_element_in_part(part, session.ordered_selection().start.paragraph_id)?;
    let mut stack = vec![para];
    while let Some(elem) = stack.pop() {
        if elem.namespace == XmlNamespace::Omml
            && matches!(elem.local_name.as_ref(), "oMathPara" | "oMath")
        {
            return Some(elem.id);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

fn equation_remove_params(
    session: &EditorSession,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    if let Some(Value::Object(map)) = value {
        return Ok(Value::Object(map));
    }
    let id = active_equation_node_id(session)
        .ok_or_else(|| CommandError::BadRequest("no equation found at selection".to_owned()))?;
    Ok(json!({ "equationId": id.0 }))
}

fn header_footer_distance_params(
    session: &EditorSession,
    slot_id: &str,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    let (sec_idx, _) = active_hf_section_and_slot(session);
    let key = if slot_id == "headerFooter.headerDistance" {
        "headerDistanceTwips"
    } else {
        "footerDistanceTwips"
    };
    match value {
        None | Some(Value::Null) => Err(CommandError::BadRequest(format!(
            "slot `{slot_id}` requires a twips value or parameters object"
        ))),
        Some(Value::Object(mut map)) => {
            map.entry("action".to_owned())
                .or_insert_with(|| Value::String("setDistances".to_owned()));
            map.entry("sectionIndex".to_owned())
                .or_insert_with(|| json!(sec_idx));
            Ok(Value::Object(map))
        }
        Some(Value::Number(n)) => Ok(json!({
            "action": "setDistances",
            "sectionIndex": sec_idx,
            key: n,
        })),
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

fn header_footer_contextual_params(
    session: &EditorSession,
    slot_id: &str,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    if matches!(
        slot_id,
        "headerFooter.headerDistance" | "headerFooter.footerDistance"
    ) {
        return header_footer_distance_params(session, slot_id, value);
    }
    if let Some(Value::Object(map)) = value {
        return Ok(Value::Object(map));
    }
    let (sec_idx, slot_opt) = active_hf_section_and_slot(session);
    let (active_kind, active_type) = slot_opt
        .map_or((HeaderFooterKind::Header, HeaderFooterType::Default), |s| {
            (s.0, s.1)
        });
    let kind_str = match active_kind {
        HeaderFooterKind::Header => "header",
        HeaderFooterKind::Footer => "footer",
    };
    let type_str = active_type.as_wml_str();
    match slot_id {
        "headerFooter.differentFirstPage" => {
            let next = !is_different_first_page_enabled(session);
            Ok(
                json!({ "action": "setOptions", "sectionIndex": sec_idx, "differentFirstPage": next }),
            )
        }
        "headerFooter.differentOddEven" => {
            let next = !is_even_and_odd_headers_enabled(session);
            Ok(
                json!({ "action": "setOptions", "sectionIndex": sec_idx, "evenAndOddHeaders": next }),
            )
        }
        "headerFooter.linkToPrevious" => {
            let action = if is_link_to_previous_enabled(session) {
                "unlinkFromPrevious"
            } else {
                "linkToPrevious"
            };
            Ok(json!({
                "action": action,
                "sectionIndex": sec_idx,
                "kind": kind_str,
                "type": type_str
            }))
        }
        "headerFooter.goToHeader" => Ok(json!({ "action": "goToHeader" })),
        "headerFooter.goToFooter" => Ok(json!({ "action": "goToFooter" })),
        "headerFooter.prevSection" => Ok(json!({ "action": "prevSection" })),
        "headerFooter.nextSection" => Ok(json!({ "action": "nextSection" })),
        "headerFooter.removeHeader" => Ok(json!({
            "action": "delete",
            "sectionIndex": sec_idx,
            "kind": "header",
            "type": type_str
        })),
        "headerFooter.removeFooter" => Ok(json!({
            "action": "delete",
            "sectionIndex": sec_idx,
            "kind": "footer",
            "type": type_str
        })),
        "headerFooter.close" => Ok(json!({ "action": "close" })),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported contextual header/footer slot `{slot_id}`"
        ))),
    }
}

fn resolve_slot_active(session: &EditorSession, slot_id: &str, cmd_active: bool) -> bool {
    match slot_id {
        "paragraph.alignLeft" => {
            active_paragraph_alignment(session) == Some(ParagraphAlignment::Left)
        }
        "paragraph.alignCenter" => {
            active_paragraph_alignment(session) == Some(ParagraphAlignment::Center)
        }
        "paragraph.alignRight" => {
            active_paragraph_alignment(session) == Some(ParagraphAlignment::Right)
        }
        "paragraph.alignJustify" => {
            active_paragraph_alignment(session) == Some(ParagraphAlignment::Both)
        }
        "paragraph.listBullet" => active_list_kind(session) == Some(ListKind::Bullet),
        "paragraph.listOrdered" => active_list_kind(session) == Some(ListKind::Ordered),
        "headerFooter.differentFirstPage" => is_different_first_page_enabled(session),
        "headerFooter.differentOddEven" => is_even_and_odd_headers_enabled(session),
        "headerFooter.linkToPrevious" => is_link_to_previous_enabled(session),
        "view.printLayout" => session.view_mode() == DocumentViewMode::PrintLayout,
        "view.webLayout" => session.view_mode() == DocumentViewMode::WebLayout,
        "view.draftView" => session.view_mode() == DocumentViewMode::Draft,
        "view.outlineView" => session.view_mode() == DocumentViewMode::Outline,
        "view.readMode" => session.view_mode() == DocumentViewMode::ReadMode,
        "view.printPreview" => session.view_mode() == DocumentViewMode::PrintPreview,
        "view.singlePage" => session.page_spread_mode() == PageSpreadMode::SinglePage,
        "view.multiPage" => session.page_spread_mode() == PageSpreadMode::MultiPage,
        "view.bookView" => session.page_spread_mode() == PageSpreadMode::BookView,
        "view.chrome_mode" => session.chrome_mode() == ChromeMode::ClassicMenus,
        "view.direction" => session.direction() == TextDirection::Rtl,
        "layout.paragraphComposer" => {
            read_paragraph_composer(session.package()) == ParagraphComposerMode::MultiLine
        }
        "master.showDocument" | "master.expandCollapse" => session.is_master_expanded(),
        "master.toggleLock" => active_selection_subdoc_locked(session),
        _ => cmd_active,
    }
}

fn active_selection_subdoc_info(session: &EditorSession) -> Option<(&str, bool)> {
    if !session.is_master_expanded() || !matches!(session.selection().story(), StoryScope::Body) {
        return None;
    }
    let pid = session.ordered_selection().start.paragraph_id;
    session
        .owning_subdoc_for_node(pid)
        .map(|entry| (entry.rel_id.as_str(), entry.locked))
}

fn active_selection_subdoc_locked(session: &EditorSession) -> bool {
    active_selection_subdoc_info(session).is_some_and(|(_, locked)| locked)
}

fn active_selection_allows_subdoc_split(session: &EditorSession) -> bool {
    if !session.is_master_expanded() || !matches!(session.selection().story(), StoryScope::Body) {
        return false;
    }
    let pid = session.ordered_selection().start.paragraph_id;
    let Some(entry) = session.owning_subdoc_for_node(pid) else {
        return false;
    };
    if entry.locked || entry.os_read_only || entry.owned_block_ids.len() < 2 {
        return false;
    }
    let Some(body) = crate::commands::outline::find_body_element(session.package()) else {
        return false;
    };
    let movable_len = crate::commands::outline::body_movable_len(body);
    let Some(idx) = crate::commands::outline::find_body_child_index(body, movable_len, pid) else {
        return false;
    };
    let Some(block_id) = body.children.get(idx).and_then(|n| n.as_element()).map(|e| e.id) else {
        return false;
    };
    entry
        .owned_block_ids
        .iter()
        .position(|&id| id == block_id)
        .is_some_and(|pos| pos > 0)
}

fn hf_slot_enabled(session: &EditorSession, slot_id: &str) -> bool {
    let (sec_idx, slot_opt) = active_hf_section_and_slot(session);
    match slot_id {
        "headerFooter.linkToPrevious" | "headerFooter.prevSection" => sec_idx > 0,
        "headerFooter.nextSection" => {
            let count = read_section_hf_state(session.package(), 0).section_count;
            sec_idx + 1 < count
        }
        "headerFooter.goToHeader" => slot_opt
            .as_ref()
            .is_none_or(|(k, _, _)| *k != HeaderFooterKind::Header),
        "headerFooter.goToFooter" => slot_opt
            .as_ref()
            .is_none_or(|(k, _, _)| *k != HeaderFooterKind::Footer),
        "headerFooter.close" => {
            matches!(session.selection().story(), StoryScope::HeaderFooter { .. })
        }
        _ => true,
    }
}

fn selected_shape_summary(session: &EditorSession) -> Option<ShapeSummary> {
    let drawing_id = session.selection().selected_drawing()?;
    let (part_id, _) = story_part_and_id(session.package(), session.selection().story())?;
    read_shape_summary(session.package(), &part_id, drawing_id)
}

/// Returns `true` when the currently selected drawing is a `<wps:wsp>` vector shape or text box.
#[must_use]
pub fn selected_drawing_is_shape(session: &EditorSession) -> bool {
    selected_shape_summary(session).is_some()
}

/// Returns `true` when the currently selected drawing is a SmartArt (`dgm:relIds`) diagram.
#[must_use]
pub fn selected_drawing_is_smartart(session: &EditorSession) -> bool {
    let Some(drawing_id) = session.selection().selected_drawing() else {
        return false;
    };
    let Some((part_id, _)) = story_part_and_id(session.package(), session.selection().story())
    else {
        return false;
    };
    read_smartart_spec(session.package(), &part_id, drawing_id).is_some()
}

/// Returns `true` when the currently selected drawing carries lossless barcode metadata (`ROCX_BARCODE_EXT_URI`).
#[must_use]
pub fn selected_drawing_is_barcode(session: &EditorSession) -> bool {
    let Some(drawing_id) = session.selection().selected_drawing() else {
        return false;
    };
    let Some((_, part)) = story_part_and_id(session.package(), session.selection().story()) else {
        return false;
    };
    find_element_in_part(part, drawing_id).is_some_and(|elem| read_barcode_spec(elem).is_some())
}

/// Returns `true` when the currently selected node is an inert `<w:object>` (`NodeKind::EmbeddedObject`).
#[must_use]
pub fn selected_drawing_is_embedded_object(session: &EditorSession) -> bool {
    let Some(node_id) = session.selection().selected_drawing() else {
        return false;
    };
    let Some((_, part)) = story_part_and_id(session.package(), session.selection().story()) else {
        return false;
    };
    find_element_in_part(part, node_id).is_some_and(|elem| elem.kind == NodeKind::EmbeddedObject)
}

/// Returns `true` when the currently selected node is an inert `<w:object>` or embedded/online media card.
#[must_use]
pub fn selected_drawing_is_media_or_ole(session: &EditorSession) -> bool {
    let Some(node_id) = session.selection().selected_drawing() else {
        return false;
    };
    let Some((part_id, part)) = story_part_and_id(session.package(), session.selection().story())
    else {
        return false;
    };
    find_element_in_part(part, node_id).is_some_and(|elem| {
        read_embedded_object_summary(session.package(), &part_id, elem, None).is_some()
    })
}

fn elem_contains_omml_node(root: &OoxmlElement) -> bool {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if elem.namespace == XmlNamespace::Omml
            && matches!(elem.local_name.as_ref(), "oMathPara" | "oMath")
        {
            return true;
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    false
}

fn selection_in_equation_scope(session: &EditorSession) -> bool {
    let ordered = session.ordered_selection();
    let Some(part) = session.package().part(&ordered.start.part_id) else {
        return false;
    };
    if find_element_in_part(part, ordered.start.paragraph_id).is_some_and(elem_contains_omml_node) {
        return true;
    }
    ordered.end.paragraph_id != ordered.start.paragraph_id
        && session
            .package()
            .part(&ordered.end.part_id)
            .and_then(|p| find_element_in_part(p, ordered.end.paragraph_id))
            .is_some_and(elem_contains_omml_node)
}

/// Returns `true` when `context` is active for `session`'s current selection and story.
#[must_use]
pub fn context_is_active(session: &EditorSession, context: ContextKind) -> bool {
    match context {
        ContextKind::Table => selection_in_table(session),
        ContextKind::Picture => {
            session.selection().selected_drawing().is_some()
                && !selected_drawing_is_shape(session)
                && !selected_drawing_is_smartart(session)
                && !selected_drawing_is_media_or_ole(session)
        }
        ContextKind::HeaderFooter => {
            matches!(session.selection().story(), StoryScope::HeaderFooter { .. })
        }
        ContextKind::Equation => selection_in_equation_scope(session),
        ContextKind::Shape => selected_drawing_is_shape(session),
    }
}

fn slot_context_disabled_reason(
    session: &EditorSession,
    slot_id: &str,
    context: Option<ContextKind>,
) -> Option<&'static str> {
    if !hf_slot_enabled(session, slot_id) {
        return Some("disabledReason.unavailable");
    }
    if matches!(slot_id, "form.properties" | "form.removeControl")
        && active_sdt_id(session).is_none()
    {
        return Some("disabledReason.noContentControl");
    }
    match slot_id {
        "master.expandCollapse" => {
            if !session.is_master_expanded()
                && rocx_store::list_master_subdocs(session.package()).is_empty()
            {
                return Some("disabledReason.unavailable");
            }
        }
        "master.unlinkSubDocument" => {
            if session.is_master_expanded()
                || rocx_store::list_master_subdocs(session.package()).is_empty()
            {
                return Some("disabledReason.unavailable");
            }
        }
        "master.mergeSubDocuments" => {
            let count = if session.is_master_expanded() {
                session.master_expansion_state().entries.len()
            } else {
                rocx_store::list_master_subdocs(session.package()).len()
            };
            if count < 2 {
                return Some("disabledReason.unavailable");
            }
        }
        "master.splitSubDocument" if !active_selection_allows_subdoc_split(session) => {
            return Some("disabledReason.unavailable");
        }
        "master.toggleLock" if active_selection_subdoc_info(session).is_none() => {
            return Some("disabledReason.unavailable");
        }
        _ => {}
    }
    let ok = match context {
        Some(ContextKind::Shape) => {
            if !selected_drawing_is_shape(session) {
                false
            } else if slot_id == "shape.unlinkTextBox" {
                selected_shape_summary(session).is_some_and(|s| s.linked_txbx_id.is_some())
            } else {
                true
            }
        }
        Some(ContextKind::Picture) => {
            !selected_drawing_is_shape(session)
                && !selected_drawing_is_smartart(session)
                && !selected_drawing_is_media_or_ole(session)
        }
        _ => true,
    };
    (!ok).then_some("disabledReason.unavailable")
}

/// Queries live engine-derived [`SlotState`] for `slot_id` against `session`.
#[must_use]
pub fn slot_state(session: &EditorSession, slot_id: &str) -> SlotState {
    let Some(desc) = slot_descriptor(slot_id) else {
        return not_wired_state(session);
    };
    let Some(cmd_str) = desc.command else {
        return not_wired_state(session);
    };
    let Ok(cmd_id) = CommandId::new(cmd_str) else {
        return not_wired_state(session);
    };
    let cmd_state = session.can_execute(&cmd_id);
    if cmd_state.enabled
        && let Some(key) = slot_context_disabled_reason(session, slot_id, desc.context)
    {
        return SlotState {
            enabled: false,
            active: false,
            reason_key: Some(key),
            disabled_reason: catalog(session.locale()).translate(key),
        };
    }
    let active = if cmd_state.enabled {
        resolve_slot_active(session, slot_id, cmd_state.active)
    } else {
        false
    };
    SlotState {
        enabled: cmd_state.enabled,
        active,
        reason_key: cmd_state.reason_key,
        disabled_reason: cmd_state.reason,
    }
}

/// Dispatches `slot_id` with optional `value` against `session` via [`EditorSession::execute_command`].
pub fn execute_slot(
    session: &mut EditorSession,
    slot_id: &str,
    value: Option<Value>,
) -> Result<CommandOutcome, CommandError> {
    let Some(desc) = slot_descriptor(slot_id) else {
        return Err(CommandError::UnknownCommand(slot_id.to_owned()));
    };
    let cmd_str = if desc.id == "master.expandCollapse" {
        if session.is_master_expanded() {
            "master.collapseSubDocuments"
        } else {
            "master.expandSubDocuments"
        }
    } else {
        let Some(cmd) = desc.command else {
            return Err(CommandError::UnknownCommand(slot_id.to_owned()));
        };
        cmd
    };
    let cmd_id = CommandId::new(cmd_str)?;
    let params = build_slot_params(session, desc.id, value)?;
    session.execute_command(CommandRequest::new(cmd_id, params))
}

fn require_scalar_or_object(
    slot_id: &str,
    key: &str,
    value: Option<Value>,
    allow_bool: bool,
    allow_number: bool,
    allow_string: bool,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Err(CommandError::BadRequest(format!(
            "slot `{slot_id}` requires a value or parameters object"
        ))),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(Value::Bool(b)) if allow_bool => Ok(json!({ key: b })),
        Some(Value::Number(n)) if allow_number => Ok(json!({ key: n })),
        Some(Value::String(s)) if allow_string => Ok(json!({ key: s })),
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

fn wrap_scalar_or_object(
    slot_id: &str,
    key: &str,
    value: Option<Value>,
    allow_bool: bool,
    allow_number: bool,
    allow_string: bool,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Ok(json!({})),
        other => {
            require_scalar_or_object(slot_id, key, other, allow_bool, allow_number, allow_string)
        }
    }
}

fn export_params(slot_id: &str, format: &str, value: Option<Value>) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Ok(json!({ "format": format })),
        Some(Value::String(path)) => Ok(json!({ "path": path, "format": format })),
        Some(Value::Object(mut map)) => {
            map.insert("format".to_owned(), Value::String(format.to_owned()));
            Ok(Value::Object(map))
        }
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

fn columns_params(value: Option<Value>) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Err(CommandError::BadRequest(
            "slot `layout.columns` requires a column count or parameters object".to_owned(),
        )),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(Value::Number(n)) => {
            let count = n.as_u64().ok_or_else(|| {
                CommandError::BadRequest("unsupported column count for `layout.columns`".to_owned())
            })?;
            Ok(json!({ "count": count, "equalWidth": true, "spaceTwips": 720 }))
        }
        Some(Value::String(s)) => {
            let count: u64 = match s.as_str() {
                "one" => 1,
                "two" => 2,
                "three" => 3,
                other => other.parse::<u64>().map_err(|_| {
                    CommandError::BadRequest(format!(
                        "unsupported columns preset `{other}` for `layout.columns`"
                    ))
                })?,
            };
            Ok(json!({ "count": count, "equalWidth": true, "spaceTwips": 720 }))
        }
        Some(_) => Err(CommandError::BadRequest(
            "unsupported value type for slot `layout.columns`".to_owned(),
        )),
    }
}

fn line_numbers_params(value: Option<Value>) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Err(CommandError::BadRequest(
            "slot `layout.lineNumbers` requires a mode or parameters object".to_owned(),
        )),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(Value::String(s)) => match s.as_str() {
            "none" | "continuous" | "restartPage" | "restartSection" | "options" => {
                Ok(json!({ "mode": s }))
            }
            other => Err(CommandError::BadRequest(format!(
                "unsupported line numbers preset `{other}` for `layout.lineNumbers`"
            ))),
        },
        Some(_) => Err(CommandError::BadRequest(
            "unsupported value type for slot `layout.lineNumbers`".to_owned(),
        )),
    }
}

fn margins_params(value: Option<Value>) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Err(CommandError::BadRequest(
            "slot `layout.margins` requires a value or parameters object".to_owned(),
        )),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(Value::String(preset)) => match preset.as_str() {
            "normal" => Ok(json!({
                "topTwips": 1440,
                "rightTwips": 1440,
                "bottomTwips": 1440,
                "leftTwips": 1440
            })),
            "narrow" => Ok(json!({
                "topTwips": 720,
                "rightTwips": 720,
                "bottomTwips": 720,
                "leftTwips": 720
            })),
            "moderate" => Ok(json!({
                "topTwips": 1440,
                "rightTwips": 1080,
                "bottomTwips": 1440,
                "leftTwips": 1080
            })),
            "wide" => Ok(json!({
                "topTwips": 1440,
                "rightTwips": 2880,
                "bottomTwips": 1440,
                "leftTwips": 2880
            })),
            other => Err(CommandError::BadRequest(format!(
                "unsupported margin preset `{other}`"
            ))),
        },
        Some(_) => Err(CommandError::BadRequest(
            "unsupported value type for slot `layout.margins`".to_owned(),
        )),
    }
}

fn toggle_chrome_mode_params(
    session: &EditorSession,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => {
            let next = match session.chrome_mode() {
                ChromeMode::ModernRibbon => "classic",
                ChromeMode::ClassicMenus => "modern",
            };
            Ok(json!({ "mode": next }))
        }
        other => wrap_scalar_or_object("view.chrome_mode", "mode", other, false, false, true),
    }
}

fn toggle_direction_params(
    session: &EditorSession,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => {
            let next = match session.direction() {
                TextDirection::Ltr => "rtl",
                TextDirection::Rtl => "ltr",
            };
            Ok(json!({ "direction": next }))
        }
        other => wrap_scalar_or_object("view.direction", "direction", other, false, false, true),
    }
}

fn toggle_paragraph_composer_params(
    session: &EditorSession,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => {
            let next = match read_paragraph_composer(session.package()) {
                ParagraphComposerMode::Greedy => "multiLine",
                ParagraphComposerMode::MultiLine => "greedy",
            };
            Ok(json!({ "mode": next }))
        }
        other => wrap_scalar_or_object(
            "layout.paragraphComposer",
            "mode",
            other,
            false,
            false,
            true,
        ),
    }
}

fn object_or_default(
    slot_id: &str,
    value: Option<Value>,
    default: Value,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

fn require_object_params(slot_id: &str, value: Option<Value>) -> Result<Value, CommandError> {
    match value {
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        None | Some(Value::Null) => Err(CommandError::BadRequest(format!(
            "slot `{slot_id}` requires parameters object"
        ))),
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

const ROTATE_STEP_60K: i64 = 5_400_000;
const FULL_CIRCLE_60K: i64 = 21_600_000;

fn find_picture_xfrm(root: &OoxmlElement) -> Option<&OoxmlElement> {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if (elem.kind == NodeKind::PictureShapeProperties
            || (matches!(elem.namespace, XmlNamespace::Pic | XmlNamespace::Wps)
                && elem.local_name.as_ref() == "spPr"))
            && let Some(xfrm) = elem.children.iter().find_map(|c| {
                c.as_element()
                    .filter(|e| {
                        e.kind == NodeKind::PictureTransform
                            || (e.namespace == XmlNamespace::DrawingMl
                                && e.local_name.as_ref() == "xfrm")
                    })
                    .map(AsRef::as_ref)
            })
        {
            return Some(xfrm);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

fn selected_drawing_xfrm_state(session: &EditorSession) -> (i64, bool, bool) {
    let Some(drawing_id) = session.selection().selected_drawing() else {
        return (0, false, false);
    };
    let Some(part) = story_part(session.package(), session.selection().story()) else {
        return (0, false, false);
    };
    let Some(drawing) = find_element_in_part(part, drawing_id) else {
        return (0, false, false);
    };
    let Some(xfrm) = find_picture_xfrm(drawing) else {
        return (0, false, false);
    };
    let rot = xfrm
        .attr(&XmlNamespace::None, "rot")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .map_or(0, |v| v.rem_euclid(FULL_CIRCLE_60K));
    let flip_h = matches!(
        xfrm.attr(&XmlNamespace::None, "flipH").map(str::trim),
        Some("1" | "true")
    );
    let flip_v = matches!(
        xfrm.attr(&XmlNamespace::None, "flipV").map(str::trim),
        Some("1" | "true")
    );
    (rot, flip_h, flip_v)
}

fn shape_color_slot_params(
    slot_id: &str,
    key: &str,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Ok(json!({ key: Value::Null })),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(Value::String(s)) => {
            if s.eq_ignore_ascii_case("clear") || s.eq_ignore_ascii_case("none") {
                Ok(json!({ key: Value::Null }))
            } else {
                Ok(json!({ key: s }))
            }
        }
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

fn image_transform_slot_params(
    session: &EditorSession,
    slot_id: &str,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => {
            let (cur_rot, cur_flip_h, cur_flip_v) = selected_drawing_xfrm_state(session);
            match slot_id {
                "image.rotateClockwise" | "shape.rotateClockwise" => {
                    let next_rot = (cur_rot + ROTATE_STEP_60K).rem_euclid(FULL_CIRCLE_60K);
                    Ok(json!({ "rotation60k": next_rot }))
                }
                "image.flipHorizontal" | "shape.flipHorizontal" => {
                    Ok(json!({ "flipH": !cur_flip_h }))
                }
                "image.flipVertical" | "shape.flipVertical" => Ok(json!({ "flipV": !cur_flip_v })),
                _ => unreachable!("only called for drawing transform slots"),
            }
        }
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

fn build_slot_params(
    session: &EditorSession,
    slot_id: &str,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match slot_id {
        "file.exportMarkdown" => export_params(slot_id, "md", value),
        "file.exportOdt" => export_params(slot_id, "odt", value),
        "file.exportFodt" => export_params(slot_id, "fodt", value),
        "file.exportHwpx" => export_params(slot_id, "hwpx", value),
        "file.exportRtf" => export_params(slot_id, "rtf", value),
        "file.exportTxt" => export_params(slot_id, "txt", value),
        "file.exportHtml" => export_params(slot_id, "html", value),
        "file.exportEpub" => export_params(slot_id, "epub", value),
        "file.exportPdf" => export_params(slot_id, "pdf", value),
        "edit.pastePlain" => match value {
            None | Some(Value::Null) => Ok(json!({ "mode": "keepTextOnly" })),
            Some(Value::Object(mut map)) => {
                map.insert("mode".to_owned(), Value::String("keepTextOnly".to_owned()));
                Ok(Value::Object(map))
            }
            Some(Value::String(text)) => Ok(json!({ "mode": "keepTextOnly", "plainText": text })),
            Some(_) => Err(CommandError::BadRequest(format!(
                "unsupported value type for slot `{slot_id}`"
            ))),
        },
        "edit.find" => require_scalar_or_object(slot_id, "query", value, false, false, true),
        "text.bold"
        | "text.italic"
        | "text.strike"
        | "text.subscript"
        | "text.superscript"
        | "paragraph.contextualSpacing" => {
            wrap_scalar_or_object(slot_id, "value", value, true, false, false)
        }
        "text.underline" => wrap_scalar_or_object(slot_id, "value", value, true, false, true),
        "text.color" | "text.highlight" => {
            require_scalar_or_object(slot_id, "color", value, false, false, true)
        }
        "format.emphasisMark" => {
            require_scalar_or_object(slot_id, "mark", value, false, false, true)
        }
        "format.ruby" => require_scalar_or_object(slot_id, "rubyText", value, false, false, true),
        "font.family" => require_scalar_or_object(slot_id, "family", value, false, false, true),
        "font.size" => require_scalar_or_object(slot_id, "sizePt", value, false, true, false),
        "paragraph.alignLeft" => Ok(json!({ "align": "left" })),
        "paragraph.alignCenter" => Ok(json!({ "align": "center" })),
        "paragraph.alignRight" => Ok(json!({ "align": "right" })),
        "paragraph.alignJustify" => Ok(json!({ "align": "both" })),
        "paragraph.listBullet" => Ok(json!({ "kind": "bullet" })),
        "paragraph.listOrdered" => Ok(json!({ "kind": "ordered" })),
        "paragraph.multilevelList" => {
            object_or_default(slot_id, value, json!({ "preset": "decimalOutline" }))
        }
        "paragraph.chapterNumbering" => {
            object_or_default(slot_id, value, json!({ "preset": "headingChapter" }))
        }
        "paragraph.restartNumbering" => object_or_default(slot_id, value, json!({ "startAt": 1 })),
        "paragraph.continueNumbering" => object_or_default(slot_id, value, json!({})),
        "paragraph.decreaseIndent" => {
            object_or_default(slot_id, value, json!({ "deltaTwips": -720 }))
        }
        "paragraph.increaseIndent" => {
            object_or_default(slot_id, value, json!({ "deltaTwips": 720 }))
        }
        "paragraph.lineSpacing" => {
            require_scalar_or_object(slot_id, "multiple", value, false, true, false)
        }
        "paragraph.shading" => require_scalar_or_object(slot_id, "fill", value, false, false, true),
        "styles.gallery" => {
            let mut params =
                require_scalar_or_object(slot_id, "styleId", value, false, false, true)?;
            params["wholeParagraphs"] = Value::Bool(true);
            Ok(params)
        }
        "insert.table" => object_or_default(
            slot_id,
            value,
            json!({ "rows": 2, "cols": 2, "insertAfter": true }),
        ),
        "insert.header" => object_or_default(
            slot_id,
            value,
            json!({ "action": "enter", "kind": "header", "type": "default", "createIfMissing": true }),
        ),
        "insert.footer" => object_or_default(
            slot_id,
            value,
            json!({ "action": "enter", "kind": "footer", "type": "default", "createIfMissing": true }),
        ),
        "insert.pageNumber" => match value {
            None | Some(Value::Null) => Ok(json!({ "kind": "page" })),
            other => wrap_scalar_or_object(slot_id, "kind", other, false, false, true),
        },
        "headerFooter.totalPages" => match value {
            None | Some(Value::Null) => Ok(json!({ "kind": "numPages" })),
            other => wrap_scalar_or_object(slot_id, "kind", other, false, false, true),
        },
        "headerFooter.insertDate" => match value {
            None | Some(Value::Null) => Ok(json!({ "kind": "date" })),
            other => wrap_scalar_or_object(slot_id, "kind", other, false, false, true),
        },
        "headerFooter.goToHeader"
        | "headerFooter.goToFooter"
        | "headerFooter.prevSection"
        | "headerFooter.nextSection"
        | "headerFooter.differentFirstPage"
        | "headerFooter.differentOddEven"
        | "headerFooter.linkToPrevious"
        | "headerFooter.headerDistance"
        | "headerFooter.footerDistance"
        | "headerFooter.removeHeader"
        | "headerFooter.removeFooter"
        | "headerFooter.close" => header_footer_contextual_params(session, slot_id, value),
        "equation.fraction" => {
            object_or_default(slot_id, value, json!({ "latex": r"\frac{a}{b}" }))
        }
        "equation.sqrt" => object_or_default(slot_id, value, json!({ "latex": r"\sqrt{x}" })),
        "equation.integral" => {
            object_or_default(slot_id, value, json!({ "latex": r"\int_{a}^{b} f(x)\,dx" }))
        }
        "equation.sum" => {
            object_or_default(slot_id, value, json!({ "latex": r"\sum_{i=1}^{n} a_{i}" }))
        }
        "equation.matrix" => object_or_default(
            slot_id,
            value,
            json!({ "latex": r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}" }),
        ),
        "equation.brackets" => {
            object_or_default(slot_id, value, json!({ "latex": r"\left( x \right)" }))
        }
        "equation.superscript" => object_or_default(slot_id, value, json!({ "latex": r"x^{2}" })),
        "equation.subscript" => object_or_default(slot_id, value, json!({ "latex": r"x_{i}" })),
        "equation.remove" => equation_remove_params(session, value),
        "insert.contentControl" => match value {
            None | Some(Value::Null) => Ok(json!({ "kind": "plainText" })),
            other => wrap_scalar_or_object(slot_id, "kind", other, false, false, true),
        },
        "form.properties" | "form.prevField" | "form.nextField" | "form.validateAll"
        | "form.removeControl" => object_or_default(slot_id, value, json!({})),
        "form.designMode" => wrap_scalar_or_object(slot_id, "enabled", value, true, false, false),
        "design.themes" => require_scalar_or_object(slot_id, "theme", value, false, false, true),
        "design.colors" | "design.fonts" => {
            require_scalar_or_object(slot_id, "scheme", value, false, false, true)
        }
        "design.pageColor" => require_scalar_or_object(slot_id, "color", value, false, false, true),
        "edit.pasteSpecial" => match value {
            None | Some(Value::Null) => Ok(json!({ "mode": "mergeFormatting" })),
            other => require_scalar_or_object(slot_id, "mode", other, false, false, true),
        },
        "layout.margins" => margins_params(value),
        "layout.orientation" => {
            require_scalar_or_object(slot_id, "orientation", value, false, false, true)
        }
        "layout.pageSize" => require_scalar_or_object(slot_id, "preset", value, false, false, true),
        "layout.columns" => columns_params(value),
        "layout.lineNumbers" => line_numbers_params(value),
        "layout.paragraphComposer" => toggle_paragraph_composer_params(session, value),
        "table.insertRowAbove" => Ok(json!({ "after": false })),
        "table.insertRowBelow" => Ok(json!({ "after": true })),
        "table.insertColumnLeft" => Ok(json!({ "after": false })),
        "table.insertColumnRight" => Ok(json!({ "after": true })),
        "table.splitCell" => object_or_default(slot_id, value, json!({ "rows": 1, "cols": 2 })),
        "table.cellFill" => require_scalar_or_object(slot_id, "fillHex", value, false, false, true),
        "table.cellAlign" => require_scalar_or_object(slot_id, "align", value, false, false, true),
        "table.rowHeight" => {
            require_scalar_or_object(slot_id, "heightTwips", value, false, true, false)
        }
        "image.wrap" | "shape.wrap" => {
            require_scalar_or_object(slot_id, "mode", value, false, false, true)
        }
        "image.colorMode" => {
            require_scalar_or_object(slot_id, "colorMode", value, false, false, true)
        }
        "image.resetEffects" => match value {
            None | Some(Value::Null) => Ok(json!({ "reset": true })),
            Some(Value::Object(mut map)) => {
                map.entry("reset".to_owned()).or_insert(Value::Bool(true));
                Ok(Value::Object(map))
            }
            Some(_) => Err(CommandError::BadRequest(format!(
                "unsupported value type for slot `{slot_id}`"
            ))),
        },
        "image.rotateClockwise"
        | "image.flipHorizontal"
        | "image.flipVertical"
        | "shape.rotateClockwise"
        | "shape.flipHorizontal"
        | "shape.flipVertical" => image_transform_slot_params(session, slot_id, value),
        "insert.shape" => wrap_scalar_or_object(slot_id, "preset", value, false, false, true),
        "insert.smartArt" => wrap_scalar_or_object(slot_id, "layout", value, false, false, true),
        "insert.barcode" => wrap_scalar_or_object(slot_id, "symbology", value, false, false, true),
        "insert.oleObject" | "insert.media" => {
            wrap_scalar_or_object(slot_id, "path", value, false, false, true)
        }
        "insert.textBox" => wrap_scalar_or_object(slot_id, "text", value, false, false, true),
        "shape.fillColor" => shape_color_slot_params(slot_id, "fillHex", value),
        "shape.outlineColor" => shape_color_slot_params(slot_id, "strokeHex", value),
        "shape.outlineDash" => {
            require_scalar_or_object(slot_id, "strokeDash", value, false, false, true)
        }
        "shape.editText" => require_scalar_or_object(slot_id, "text", value, false, false, true),
        "shape.linkTextBox" => require_object_params(slot_id, value),
        "shape.unlinkTextBox" | "shape.delete" => object_or_default(slot_id, value, json!({})),
        "view.chrome_mode" => toggle_chrome_mode_params(session, value),
        "view.direction" => toggle_direction_params(session, value),
        "view.theme" => require_scalar_or_object(slot_id, "theme", value, false, false, true),
        "view.darkCanvas" => {
            wrap_scalar_or_object(slot_id, "darkCanvas", value, true, false, false)
        }
        "view.gridlines" => {
            wrap_scalar_or_object(slot_id, "showGridlines", value, true, false, false)
        }
        "view.snapToGrid" => {
            wrap_scalar_or_object(slot_id, "snapToGrid", value, true, false, false)
        }
        "view.baselineGrid" => {
            wrap_scalar_or_object(slot_id, "showBaselineGrid", value, true, false, false)
        }
        "view.boundaries" => {
            wrap_scalar_or_object(slot_id, "showBoundaries", value, true, false, false)
        }
        "view.gridConfig" => {
            require_scalar_or_object(slot_id, "gridSpacingPt", value, false, true, false)
        }
        "view.uiScale" => require_scalar_or_object(slot_id, "scale", value, false, true, false),
        "view.styleSpotlight" => {
            wrap_scalar_or_object(slot_id, "showStyleSpotlight", value, true, false, false)
        }
        "view.languageTags" => {
            wrap_scalar_or_object(slot_id, "showLanguageTags", value, true, false, false)
        }
        "view.ribbonCollapsed" => {
            wrap_scalar_or_object(slot_id, "collapsed", value, true, false, false)
        }
        "insert.symbol" => require_scalar_or_object(slot_id, "symbol", value, false, false, true),
        "edit.goTo" => match value {
            Some(Value::Object(map)) => Ok(Value::Object(map)),
            Some(Value::String(s)) => Ok(json!({ "kind": "page", "value": s })),
            Some(Value::Number(n)) => Ok(json!({ "kind": "page", "value": n })),
            None | Some(Value::Null) => Err(CommandError::BadRequest(
                "slot `edit.goTo` requires parameters object or page target".to_owned(),
            )),
            Some(_) => Err(CommandError::BadRequest(
                "unsupported value type for slot `edit.goTo`".to_owned(),
            )),
        },
        "view.printLayout" => Ok(json!({ "mode": "printLayout" })),
        "view.webLayout" => Ok(json!({ "mode": "webLayout" })),
        "view.draftView" => Ok(json!({ "mode": "draft" })),
        "view.outlineView" => Ok(json!({ "mode": "outline" })),
        "view.readMode" => Ok(json!({ "mode": "readMode" })),
        "view.editorMode" => require_scalar_or_object(slot_id, "mode", value, false, false, true),
        "view.printPreview" => Ok(json!({})),
        "view.singlePage" => Ok(json!({ "spread": "singlePage" })),
        "view.multiPage" => Ok(json!({ "spread": "multiPage" })),
        "view.bookView" => Ok(json!({ "spread": "bookView" })),
        "view.hideWhitespace" => wrap_scalar_or_object(slot_id, "hide", value, true, false, false),
        "view.fullScreen" => {
            wrap_scalar_or_object(slot_id, "fullScreen", value, true, false, false)
        }
        "view.splitView" | "view.splitSideBySide" => {
            wrap_scalar_or_object(slot_id, "split", value, true, false, false)
        }
        "view.zoom_in" | "view.zoom_out" => {
            wrap_scalar_or_object(slot_id, "step", value, false, true, false)
        }
        "view.zoom" => require_scalar_or_object(slot_id, "zoom", value, false, true, false),
        "view.zoom_fit_width" | "view.zoom_fit_page" | "view.zoom_optimal" => {
            object_or_default(slot_id, value, json!({}))
        }
        "view.setLocale" => require_scalar_or_object(slot_id, "locale", value, false, false, true),
        "review.track_changes" => {
            wrap_scalar_or_object(slot_id, "enabled", value, true, false, false)
        }
        "review.markup_mode" => {
            require_scalar_or_object(slot_id, "mode", value, false, false, true)
        }
        "review.reviewing_pane" | "comment.show_pane" | "version.history" => {
            wrap_scalar_or_object(slot_id, "open", value, true, false, false)
        }
        "review.accept" | "review.accept_next" | "review.reject" | "review.reject_next" => {
            wrap_scalar_or_object(slot_id, "groupId", value, false, true, false)
        }
        "comment.new" => require_scalar_or_object(slot_id, "text", value, false, false, true),
        "comment.delete" => match value {
            None | Some(Value::Null) => match session.active_comment_id() {
                Some(cid) => Ok(json!({ "commentId": cid })),
                None => Err(CommandError::BadRequest(
                    "slot `comment.delete` requires `commentId` or an active comment".to_owned(),
                )),
            },
            other => require_scalar_or_object(slot_id, "commentId", other, false, false, true),
        },
        "version.save_named" => {
            require_scalar_or_object(slot_id, "label", value, false, false, true)
        }
        // Intentionally parameterless (or optional-param read-only) slots
        "file.new"
        | "file.newFromTemplate"
        | "file.save"
        | "file.updateAttachedTemplate"
        | "file.properties"
        | "edit.undo"
        | "edit.redo"
        | "edit.cut"
        | "edit.copy"
        | "edit.paste"
        | "edit.selectAll"
        | "edit.formatPainter"
        | "text.clearFormatting"
        | "styles.manage"
        | "insert.pageBreak"
        | "insert.sectionBreakNextPage"
        | "insert.sectionBreakContinuous"
        | "insert.sectionBreakEvenPage"
        | "insert.sectionBreakOddPage"
        | "insert.footnote"
        | "insert.endnote"
        | "insert.toc"
        | "insert.index"
        | "fields.updateAll"
        | "bibliography.manageSources"
        | "bibliography.insertBibliography"
        | "master.manage"
        | "master.showDocument"
        | "master.expandCollapse"
        | "master.createSubDocument"
        | "master.splitSubDocument"
        | "table.deleteRow"
        | "table.deleteColumn"
        | "table.mergeCells"
        | "image.delete"
        | "tools.spelling"
        | "tools.compliance"
        | "tools.thesaurus"
        | "tools.dictionaries"
        | "layout.hyphenation"
        | "tools.wordCount"
        | "tools.mailMerge"
        | "review.accept_all"
        | "review.reject_all"
        | "review.prev_change"
        | "review.next_change"
        | "review.inspectPrivacy"
        | "review.redact"
        | "comment.prev"
        | "comment.next"
        | "outline.promote"
        | "outline.demote"
        | "outline.demoteToBody"
        | "outline.moveUp"
        | "outline.moveDown" => object_or_default(slot_id, value, json!({})),
        "style.updateFromSelection" => {
            wrap_scalar_or_object(slot_id, "styleId", value, false, false, true)
        }
        "table.editTableStyle"
        | "table.formula"
        | "table.sort"
        | "table.convertTextToTable"
        | "table.convertTableToText" => require_object_params(slot_id, value),
        "insert.markIndexEntry" => {
            require_scalar_or_object(slot_id, "mainEntry", value, false, false, true)
        }
        "insert.markTcEntry" => {
            require_scalar_or_object(slot_id, "text", value, false, false, true)
        }
        "index.applyConcordance" => {
            require_scalar_or_object(slot_id, "path", value, false, false, true)
        }
        "bibliography.style" => {
            require_scalar_or_object(slot_id, "style", value, false, false, true)
        }
        "master.insertSubDocument" => {
            require_scalar_or_object(slot_id, "targetPath", value, false, false, true)
        }
        "master.unlinkSubDocument" => {
            require_scalar_or_object(slot_id, "relId", value, false, false, true)
        }
        "master.mergeSubDocuments" => require_object_params(slot_id, value),
        "master.applyTemplateToAll" => {
            wrap_scalar_or_object(slot_id, "templatePath", value, false, false, true)
        }
        "master.toggleLock" => match value {
            None | Some(Value::Null) => {
                if let Some((rel_id, locked)) = active_selection_subdoc_info(session) {
                    Ok(json!({ "relId": rel_id, "locked": !locked }))
                } else {
                    Err(CommandError::Rejected(
                        rocx_store::StoreRejection::InvalidOperation(
                            "selection must be inside an expanded subdocument to toggle lock"
                                .to_owned(),
                        ),
                    ))
                }
            }
            Some(Value::Object(map)) => Ok(Value::Object(map)),
            Some(_) => Err(CommandError::BadRequest(format!(
                "unsupported value type for slot `{slot_id}`"
            ))),
        },
        _ => require_object_params(slot_id, value),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_contracts::{ControlErrorCode, ResourceLimits};
    use rocx_i18n::{Locale, TextDirection, catalog};
    use rocx_layout::CaretPosition;
    use rocx_store::{
        OoxmlPackage, StoryScope, TransactionOptions, TreeDocOp, WML_NS, XmlNamespace,
    };
    use serde_json::{Value, json};

    use super::{
        CLASSIC_MENUS, CLASSIC_TOOLBARS, ClassicMenuItem, RIBBON_TABS, SLOT_REGISTRY,
        SlotDispatchKind, execute_slot, find_picture_xfrm, slot_descriptor, slot_state,
    };
    use crate::commands::CommandRegistry;
    use crate::error::CommandError;
    use crate::selection::DocumentSelection;
    use crate::session::{ChromeMode, EditorSession, SessionConfig};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_slots_{prefix}_{}_{}",
                std::process::id(),
                seq
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn collect_menu_slots_and_labels(
        items: &[ClassicMenuItem],
        slots: &mut Vec<&'static str>,
        labels: &mut Vec<&'static str>,
    ) {
        for item in items {
            match item {
                ClassicMenuItem::Slot(id) => slots.push(*id),
                ClassicMenuItem::Separator => {}
                ClassicMenuItem::Submenu { label_key, items } => {
                    labels.push(*label_key);
                    collect_menu_slots_and_labels(items, slots, labels);
                }
            }
        }
    }

    fn collect_and_validate_registry(all_label_keys: &mut Vec<&'static str>) {
        let registry = CommandRegistry::default_builtin();
        let mut seen_slots = BTreeSet::new();

        for desc in SLOT_REGISTRY {
            assert!(
                seen_slots.insert(desc.id),
                "duplicate SlotId `{}` in SLOT_REGISTRY",
                desc.id
            );
            all_label_keys.push(desc.label_key);
            if let Some(tip) = desc.tooltip_key {
                all_label_keys.push(tip);
            }
            if let Some(cmd) = desc.command {
                assert!(
                    registry.contains(cmd),
                    "R8 violation: slot `{}` references unregistered command `{cmd}`",
                    desc.id
                );
            } else if matches!(
                desc.dispatch,
                SlotDispatchKind::Save | SlotDispatchKind::Export
            ) {
                panic!("Save/Export slot `{}` should reference command", desc.id);
            }
        }
    }

    fn collect_and_validate_chrome_layouts(all_label_keys: &mut Vec<&'static str>) {
        for tab in RIBBON_TABS {
            all_label_keys.push(tab.label_key);
            for grp in tab.groups {
                all_label_keys.push(grp.label_key);
                for slot_id in grp.slots {
                    assert!(
                        slot_descriptor(slot_id).is_some(),
                        "Ribbon tab `{}` group `{}` references unknown slot `{slot_id}`",
                        tab.id,
                        grp.id
                    );
                }
            }
        }

        for menu in CLASSIC_MENUS {
            all_label_keys.push(menu.label_key);
            let mut menu_slots = Vec::new();
            collect_menu_slots_and_labels(menu.items, &mut menu_slots, all_label_keys);
            for slot_id in menu_slots {
                assert!(
                    slot_descriptor(slot_id).is_some(),
                    "Classic menu `{}` references unknown slot `{slot_id}`",
                    menu.id
                );
            }
        }

        for tb in CLASSIC_TOOLBARS {
            all_label_keys.push(tb.label_key);
            for slot_id in tb.slots {
                assert!(
                    slot_descriptor(slot_id).is_some(),
                    "Classic toolbar `{}` references unknown slot `{slot_id}`",
                    tb.id
                );
            }
        }
    }

    fn verify_labels_across_all_locales(label_keys: &[&'static str]) {
        for locale in Locale::ALL {
            let cat = catalog(locale);
            for key in label_keys {
                let text = cat.get(key).unwrap_or_else(|| {
                    panic!("missing i18n key `{key}` in locale {}", locale.bcp47_tag())
                });
                assert!(
                    !text.trim().is_empty(),
                    "empty i18n key `{key}` in locale {}",
                    locale.bcp47_tag()
                );
            }
        }
    }

    #[test]
    fn both_chrome_modes_share_valid_slot_ids_commands_and_14_locale_labels() {
        assert!(!SLOT_REGISTRY.is_empty(), "SLOT_REGISTRY must not be empty");
        assert!(!RIBBON_TABS.is_empty(), "RIBBON_TABS must not be empty");
        assert!(!CLASSIC_MENUS.is_empty(), "CLASSIC_MENUS must not be empty");
        assert!(
            !CLASSIC_TOOLBARS.is_empty(),
            "CLASSIC_TOOLBARS must not be empty"
        );

        let mut all_label_keys: Vec<&'static str> = Vec::new();
        collect_and_validate_registry(&mut all_label_keys);
        collect_and_validate_chrome_layouts(&mut all_label_keys);
        verify_labels_across_all_locales(&all_label_keys);

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let shared_slots = [
            "text.bold",
            "text.italic",
            "edit.undo",
            "edit.redo",
            "file.save",
            "paragraph.alignLeft",
            "paragraph.listBullet",
            "table.insertRowAbove",
            "image.wrap",
            "edit.cut",
            "file.print",
        ];

        assert_eq!(session.chrome_mode(), ChromeMode::ModernRibbon);
        let ribbon_states: Vec<_> = shared_slots
            .iter()
            .map(|id| slot_state(&session, id))
            .collect();

        execute_slot(&mut session, "view.chrome_mode", None).unwrap();
        assert_eq!(session.chrome_mode(), ChromeMode::ClassicMenus);
        let classic_states: Vec<_> = shared_slots
            .iter()
            .map(|id| slot_state(&session, id))
            .collect();

        assert_eq!(ribbon_states, classic_states);
    }

    #[test]
    fn unwired_slots_render_disabled_with_engine_reason() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        for unwired in [
            "file.print",
            "styles.inspector",
            "view.ruler",
            "view.paragraphMarks",
            "view.navigationPane",
            "window.newWindow",
            "help.about",
            "slot.nonExistent",
        ] {
            let state = slot_state(&session, unwired);
            assert!(!state.enabled, "expected `{unwired}` disabled");
            assert!(!state.active);
            assert_eq!(state.reason_key, Some("disabledReason.notWired"));
            assert!(!state.disabled_reason.is_empty());

            let err = execute_slot(&mut session, unwired, None)
                .expect_err("unwired slot execution must fail cleanly");
            assert_eq!(err.control_error_code(), ControlErrorCode::UnknownCommand);
        }

        // Wired style gallery, design, pasteSpecial, and format.tabs slots resolve enabled and execute cleanly.
        assert!(slot_state(&session, "styles.gallery").enabled);
        assert!(slot_state(&session, "format.tabs").enabled);
        assert!(slot_state(&session, "design.themes").enabled);
        assert!(slot_state(&session, "design.colors").enabled);
        assert!(slot_state(&session, "design.fonts").enabled);
        assert!(slot_state(&session, "edit.pasteSpecial").enabled);
        execute_slot(&mut session, "styles.gallery", Some(json!("Normal"))).unwrap();
        execute_slot(
            &mut session,
            "format.tabs",
            Some(json!({ "stops": [{ "positionTwips": 1440, "alignment": "left" }] })),
        )
        .unwrap();
    }

    #[test]
    fn execute_slot_drives_real_session_formatting_lists_tables_and_mode_toggles() {
        let dir = TempDirGuard::new("exec");
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();

        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Chrome text".to_owned(),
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
                        utf16_offset: 6,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        assert!(!slot_state(&session, "text.bold").active);
        execute_slot(&mut session, "text.bold", None).unwrap();
        assert!(slot_state(&session, "text.bold").active);

        execute_slot(&mut session, "font.family", Some(json!("Georgia"))).unwrap();
        execute_slot(&mut session, "font.size", Some(json!(14.0))).unwrap();
        execute_slot(&mut session, "text.color", Some(json!("1F4E79"))).unwrap();
        execute_slot(&mut session, "text.highlight", Some(json!("yellow"))).unwrap();

        assert!(slot_state(&session, "paragraph.alignLeft").active);
        assert!(!slot_state(&session, "paragraph.alignCenter").active);
        execute_slot(&mut session, "paragraph.alignCenter", None).unwrap();
        assert!(slot_state(&session, "paragraph.alignCenter").active);
        assert!(!slot_state(&session, "paragraph.alignLeft").active);
        execute_slot(&mut session, "paragraph.alignJustify", None).unwrap();
        assert!(slot_state(&session, "paragraph.alignJustify").active);

        execute_slot(&mut session, "paragraph.lineSpacing", Some(json!(1.5))).unwrap();
        execute_slot(&mut session, "paragraph.increaseIndent", None).unwrap();
        execute_slot(&mut session, "paragraph.decreaseIndent", None).unwrap();
        execute_slot(&mut session, "paragraph.contextualSpacing", None).unwrap();
        assert!(slot_state(&session, "paragraph.contextualSpacing").active);

        assert!(!slot_state(&session, "paragraph.listBullet").active);
        execute_slot(&mut session, "paragraph.listBullet", None).unwrap();
        assert!(slot_state(&session, "paragraph.listBullet").active);
        assert!(!slot_state(&session, "paragraph.listOrdered").active);
        execute_slot(&mut session, "paragraph.listBullet", None).unwrap();
        assert!(!slot_state(&session, "paragraph.listBullet").active);

        execute_slot(&mut session, "paragraph.listOrdered", None).unwrap();
        assert!(slot_state(&session, "paragraph.listOrdered").active);
        assert!(!slot_state(&session, "paragraph.listBullet").active);

        // Contextual table slots start disabled outside table and become enabled after insert.
        assert!(!slot_state(&session, "table.insertRowBelow").enabled);
        execute_slot(&mut session, "insert.table", None).unwrap();
        assert!(slot_state(&session, "table.insertRowBelow").enabled);
        execute_slot(&mut session, "table.insertRowBelow", None).unwrap();
        execute_slot(&mut session, "table.cellFill", Some(json!("D9E1F2"))).unwrap();

        // Mode toggles, zoom, locale, saveAs, and export.
        execute_slot(&mut session, "view.direction", None).unwrap();
        assert_eq!(session.direction(), TextDirection::Rtl);
        assert!(slot_state(&session, "view.direction").active);
        execute_slot(&mut session, "view.setLocale", Some(json!("de"))).unwrap();
        assert_eq!(session.locale(), Locale::De);
        assert_eq!(session.direction(), TextDirection::Ltr);

        execute_slot(&mut session, "view.zoom", Some(json!(1.25))).unwrap();
        assert!((session.zoom() - 1.25).abs() < 1e-6);

        let save_path = dir.0.join("chrome_out.docx");
        execute_slot(
            &mut session,
            "file.saveAs",
            Some(json!({ "path": save_path.to_string_lossy() })),
        )
        .unwrap();
        assert!(save_path.exists());

        let md_path = dir.0.join("chrome_out.md");
        execute_slot(
            &mut session,
            "file.exportMarkdown",
            Some(json!(md_path.to_string_lossy())),
        )
        .unwrap();
        assert!(md_path.exists());

        let bad_type = execute_slot(&mut session, "font.family", Some(json!(123)));
        assert!(bad_type.is_err());
    }

    #[test]
    fn export_odt_slot_writes_valid_odt_without_rebinding_session() {
        let dir = TempDirGuard::new("export_odt_slot");
        let desc = slot_descriptor("file.exportOdt").expect("file.exportOdt descriptor");
        assert_eq!(desc.label_key, "toolbar.exportOdt");
        assert_eq!(desc.command, Some("file.export"));
        assert_eq!(desc.dispatch, SlotDispatchKind::Export);

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Slot export ODT".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        let save_path = dir.0.join("bound.docx");
        execute_slot(
            &mut session,
            "file.saveAs",
            Some(json!({ "path": save_path.to_string_lossy() })),
        )
        .unwrap();

        let odt_path = dir.0.join("chrome_out.odt");
        execute_slot(
            &mut session,
            "file.exportOdt",
            Some(json!(odt_path.to_string_lossy())),
        )
        .unwrap();
        assert!(odt_path.exists());

        let odt_bytes = std::fs::read(&odt_path).unwrap();
        let odt_zip = rocx_store::read_zip_bounded(&odt_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(
            odt_zip.get("mimetype").map(|e| e.bytes.as_slice()),
            Some(b"application/vnd.oasis.opendocument.text".as_slice())
        );
        assert!(odt_zip.get("content.xml").is_some());
        assert_eq!(session.lifecycle().source_path, Some(save_path));
        assert_eq!(session.lifecycle().opened_format, rocx_io::FormatId::Docx);
    }

    #[test]
    fn tracked_changes_mode_disables_mutating_slots_with_localized_engine_reason() {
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
            (
                "word/document.xml".to_owned(),
                format!(
                    r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
                )
                .as_bytes(),
            ),
            (
                "word/styles.xml".to_owned(),
                format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
            ),
            (
                "word/settings.xml".to_owned(),
                format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#)
                    .as_bytes(),
            ),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        // Structural controls remain disabled under trackRevisions with localized trackedOnly reason.
        let pb_state = slot_state(&session, "insert.pageBreak");
        assert!(!pb_state.enabled);
        assert_eq!(pb_state.reason_key, Some("disabledReason.trackedOnly"));
        assert!(!pb_state.disabled_reason.is_empty());

        execute_slot(&mut session, "view.setLocale", Some(json!("fr"))).unwrap();
        let fr_pb = slot_state(&session, "insert.pageBreak");
        assert_eq!(fr_pb.reason_key, Some("disabledReason.trackedOnly"));
        assert_ne!(fr_pb.disabled_reason, pb_state.disabled_reason);

        for structural_slot in ["insert.table", "table.insertRowBelow", "styles.new"] {
            assert_eq!(
                slot_state(&session, structural_slot).reason_key,
                Some("disabledReason.trackedOnly"),
                "`{structural_slot}` must remain disabled under trackRevisions"
            );
        }

        // Non-mutating chrome controls remain enabled under trackRevisions.
        assert!(slot_state(&session, "view.chrome_mode").enabled);
        assert!(slot_state(&session, "view.zoom_in").enabled);
        assert!(slot_state(&session, "tools.spelling").enabled);
        assert!(slot_state(&session, "edit.find").enabled);
        assert!(slot_state(&session, "tools.wordCount").enabled);

        // Text formatting, paste, replace, and selected cut now execute through TrackedAuthoringEngine.
        assert!(slot_state(&session, "text.bold").enabled);
        assert!(slot_state(&session, "edit.paste").enabled);
        assert!(slot_state(&session, "edit.pastePlain").enabled);
        assert!(slot_state(&session, "edit.replace").enabled);
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id,
                        paragraph_id: p0,
                        utf16_offset: 5,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        assert!(slot_state(&session, "edit.cut").enabled);
    }

    #[test]
    fn task6_clipboard_find_replace_and_word_count_slots_execute_cleanly() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();

        execute_slot(
            &mut session,
            "edit.pastePlain",
            Some(json!({
                "plainText": "Hello World",
                "wordHtml": "<p><b>Hello World</b></p>"
            })),
        )
        .unwrap();
        let elem =
            rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
        assert_eq!(
            rocx_store::project_final_paragraph_text(elem),
            "Hello World"
        );
        let xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(!xml.contains("<w:b/") && !xml.contains("<w:b "));

        let wc = execute_slot(&mut session, "tools.wordCount", None).unwrap();
        assert_eq!(wc.data["words"], 2);

        // Missing query on edit.find / edit.replace returns BadRequest cleanly (no panic).
        let find_empty = execute_slot(&mut session, "edit.find", None).unwrap_err();
        assert_eq!(
            find_empty.control_error_code(),
            ControlErrorCode::BadRequest
        );
        let replace_empty = execute_slot(&mut session, "edit.replace", None).unwrap_err();
        assert_eq!(
            replace_empty.control_error_code(),
            ControlErrorCode::BadRequest
        );

        let found = execute_slot(&mut session, "edit.find", Some(json!("World"))).unwrap();
        assert_eq!(found.data["totalMatches"], 1);

        let replaced = execute_slot(
            &mut session,
            "edit.replace",
            Some(json!({ "query": "World", "replacement": "Rust" })),
        )
        .unwrap();
        assert_eq!(replaced.data["replaced"], true);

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
        let cut = execute_slot(&mut session, "edit.cut", None).unwrap();
        assert_eq!(cut.data["plainText"], "Hello");
        let paste = execute_slot(&mut session, "edit.paste", None).unwrap();
        assert_eq!(paste.data["pasted"], true);
    }

    fn selected_drawing_xfrm_attrs(
        session: &EditorSession,
    ) -> (Option<String>, Option<String>, Option<String>) {
        let drawing_id = session
            .selection()
            .selected_drawing()
            .expect("drawing selected");
        let drawing =
            rocx_store::ops::find_element_in_part(session.package().main_part(), drawing_id)
                .expect("drawing element exists");
        let xfrm = find_picture_xfrm(drawing).expect("a:xfrm element exists");
        (
            xfrm.attr(&XmlNamespace::None, "rot").map(str::to_owned),
            xfrm.attr(&XmlNamespace::None, "flipH").map(str::to_owned),
            xfrm.attr(&XmlNamespace::None, "flipV").map(str::to_owned),
        )
    }

    #[test]
    fn contextual_picture_slots_follow_drawing_selection_and_execute() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let before = slot_state(&session, "image.wrap");
        assert!(!before.enabled);
        assert_eq!(before.reason_key, Some("disabledReason.noDrawing"));

        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        execute_slot(
            &mut session,
            "insert.image",
            Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
        )
        .unwrap();

        assert!(slot_state(&session, "image.wrap").enabled);
        assert!(slot_state(&session, "image.rotateClockwise").enabled);
        assert!(slot_state(&session, "image.flipHorizontal").enabled);
        assert!(slot_state(&session, "image.flipVertical").enabled);
        assert!(slot_state(&session, "image.delete").enabled);

        // Inline drawing (<wp:inline>): 4-step 90-deg rotation wrap and flipH/flipV toggles.
        for expected_rot in ["5400000", "10800000", "16200000", "0"] {
            execute_slot(&mut session, "image.rotateClockwise", None).unwrap();
            assert_eq!(
                selected_drawing_xfrm_attrs(&session).0.as_deref(),
                Some(expected_rot)
            );
        }
        for expected_h in ["1", "0", "1"] {
            execute_slot(&mut session, "image.flipHorizontal", None).unwrap();
            assert_eq!(
                selected_drawing_xfrm_attrs(&session).1.as_deref(),
                Some(expected_h)
            );
        }
        for expected_v in ["1", "0", "1"] {
            execute_slot(&mut session, "image.flipVertical", None).unwrap();
            assert_eq!(
                selected_drawing_xfrm_attrs(&session).2.as_deref(),
                Some(expected_v)
            );
        }

        // Convert to floating (<wp:anchor>) and verify rotation wrap + flip toggles still work.
        execute_slot(&mut session, "image.wrap", Some(json!("square"))).unwrap();
        for expected_rot in ["5400000", "10800000", "16200000", "0"] {
            execute_slot(&mut session, "image.rotateClockwise", None).unwrap();
            assert_eq!(
                selected_drawing_xfrm_attrs(&session).0.as_deref(),
                Some(expected_rot)
            );
        }
        for expected_h in ["0", "1"] {
            execute_slot(&mut session, "image.flipHorizontal", None).unwrap();
            assert_eq!(
                selected_drawing_xfrm_attrs(&session).1.as_deref(),
                Some(expected_h)
            );
        }
        for expected_v in ["0", "1"] {
            execute_slot(&mut session, "image.flipVertical", None).unwrap();
            assert_eq!(
                selected_drawing_xfrm_attrs(&session).2.as_deref(),
                Some(expected_v)
            );
        }

        // Explicit parameter overrides still apply directly.
        execute_slot(
            &mut session,
            "image.rotateClockwise",
            Some(json!({ "rotation60k": 2_700_000, "flipH": false })),
        )
        .unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session),
            (
                Some("2700000".to_owned()),
                Some("0".to_owned()),
                Some("1".to_owned())
            )
        );

        execute_slot(
            &mut session,
            "image.properties",
            Some(json!({ "altText": "Diagram" })),
        )
        .unwrap();
        execute_slot(&mut session, "image.delete", None).unwrap();

        let after_delete = slot_state(&session, "image.wrap");
        assert!(!after_delete.enabled);
        assert_eq!(after_delete.reason_key, Some("disabledReason.noDrawing"));
    }

    #[test]
    fn parameter_requiring_dialog_slots_reject_none_without_stripping_formatting() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();

        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Styled text".to_owned(),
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
                        utf16_offset: 11,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        execute_slot(
            &mut session,
            "format.font",
            Some(json!({ "family": "Georgia" })),
        )
        .unwrap();
        execute_slot(
            &mut session,
            "format.bordersAndShading",
            Some(json!({
                "edges": [{ "edge": "top", "val": "single", "sizeEighthsPt": 8, "color": "1F4E79" }]
            })),
        )
        .unwrap();

        let rev_before = session.snapshot().revision;
        let xml_before = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(xml_before.contains("w:rFonts"));
        assert!(xml_before.contains("Georgia"));
        assert!(xml_before.contains("w:pBdr"));

        for slot_id in [
            "format.font",
            "format.bordersAndShading",
            "paragraph.borders",
            "format.paragraph",
            "format.tabs",
            "edit.find",
            "edit.replace",
            "file.open",
            "file.saveAs",
            "styles.new",
            "styles.modify",
            "insert.hyperlink",
            "insert.bookmark",
            "insert.equation",
            "insert.watermark",
            "design.pageColor",
            "design.pageBorders",
            "layout.columns",
            "layout.lineNumbers",
            "layout.pageSetup",
            "tools.language",
            "insert.image",
        ] {
            let err = execute_slot(&mut session, slot_id, None)
                .expect_err(&format!("`{slot_id}` must reject None"));
            assert!(
                matches!(err, CommandError::BadRequest(_)),
                "expected BadRequest for `{slot_id}` with None, got {err:?}"
            );
            assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
        }

        // Preserve <w:rFonts> and <w:pBdr> and revision across rejected parameterless calls.
        assert_eq!(session.snapshot().revision, rev_before);
        let xml_after_text_slots = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert_eq!(xml_after_text_slots, xml_before);

        // Table context: table.properties and table.cellBorders reject None without empty edits.
        execute_slot(&mut session, "insert.table", None).unwrap();
        let rev_table = session.snapshot().revision;
        for table_slot in ["table.properties", "table.cellBorders"] {
            let err = execute_slot(&mut session, table_slot, None)
                .expect_err(&format!("`{table_slot}` must reject None"));
            assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
        }
        assert_eq!(session.snapshot().revision, rev_table);
        execute_slot(&mut session, "table.splitCell", None).unwrap();

        // Picture context: image.properties, image.crop, and image.resize reject None.
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        execute_slot(
            &mut session,
            "insert.image",
            Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
        )
        .unwrap();
        let rev_img = session.snapshot().revision;
        for img_slot in ["image.properties", "image.crop", "image.resize"] {
            let err = execute_slot(&mut session, img_slot, None)
                .expect_err(&format!("`{img_slot}` must reject None"));
            assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
        }
        assert_eq!(session.snapshot().revision, rev_img);

        // Intentionally parameterless Dialog/Command slots remain operational on None.
        assert!(execute_slot(&mut session, "tools.wordCount", None).is_ok());
        assert!(execute_slot(&mut session, "tools.spelling", None).is_ok());
        assert!(execute_slot(&mut session, "styles.manage", None).is_ok());
        assert!(execute_slot(&mut session, "file.updateAttachedTemplate", None).is_ok());
    }

    fn assert_slots_reject_none_and_null(session: &mut EditorSession, slot_ids: &[&str]) {
        for slot_id in slot_ids {
            for val in [None, Some(Value::Null)] {
                let err = execute_slot(session, slot_id, val.clone()).unwrap_err();
                assert!(
                    matches!(err, CommandError::BadRequest(_)),
                    "expected BadRequest for `{slot_id}` with {val:?}, got {err:?}"
                );
                assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
            }
        }
    }

    #[test]
    fn value_slots_reject_none_and_null_without_stripping_formatting() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();

        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Styled text".to_owned(),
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
                        utf16_offset: 11,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        execute_slot(&mut session, "font.family", Some(json!("Georgia"))).unwrap();
        execute_slot(&mut session, "font.size", Some(json!(14.0))).unwrap();
        execute_slot(&mut session, "text.color", Some(json!("1F4E79"))).unwrap();
        execute_slot(&mut session, "text.highlight", Some(json!("yellow"))).unwrap();
        execute_slot(&mut session, "paragraph.lineSpacing", Some(json!(1.5))).unwrap();
        execute_slot(&mut session, "paragraph.shading", Some(json!("EDEDED"))).unwrap();

        let rev_before = session.snapshot().revision;
        let xml_before = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(xml_before.contains("w:rFonts"));
        assert!(xml_before.contains("w:sz"));
        assert!(xml_before.contains("w:color"));
        assert!(xml_before.contains("w:highlight"));
        assert!(xml_before.contains("w:spacing"));
        assert!(xml_before.contains("w:shd"));

        assert_slots_reject_none_and_null(
            &mut session,
            &[
                "edit.find",
                "font.family",
                "font.size",
                "text.color",
                "text.highlight",
                "paragraph.lineSpacing",
                "paragraph.shading",
                "styles.gallery",
                "layout.margins",
                "layout.orientation",
                "layout.pageSize",
                "view.zoom",
                "view.setLocale",
            ],
        );

        assert_eq!(session.snapshot().revision, rev_before);
        let xml_after_text = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert_eq!(xml_after_text, xml_before);

        // Table context: table.cellFill and table.cellAlign reject None and Value::Null.
        execute_slot(&mut session, "insert.table", None).unwrap();
        execute_slot(&mut session, "table.cellFill", Some(json!("D9E1F2"))).unwrap();
        execute_slot(&mut session, "table.cellAlign", Some(json!("center"))).unwrap();
        let rev_table = session.snapshot().revision;
        let xml_table_before = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(xml_table_before.contains("D9E1F2"));
        assert!(xml_table_before.contains("w:vAlign"));

        assert_slots_reject_none_and_null(&mut session, &["table.cellFill", "table.cellAlign"]);
        assert_eq!(session.snapshot().revision, rev_table);
        let xml_table_after = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert_eq!(xml_table_after, xml_table_before);

        // Picture context: image.wrap rejects None and Value::Null.
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        execute_slot(
            &mut session,
            "insert.image",
            Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
        )
        .unwrap();
        execute_slot(&mut session, "image.wrap", Some(json!("square"))).unwrap();
        let rev_img = session.snapshot().revision;
        let xml_img_before = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();

        assert_slots_reject_none_and_null(&mut session, &["image.wrap"]);
        assert_eq!(session.snapshot().revision, rev_img);
        let xml_img_after = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert_eq!(xml_img_after, xml_img_before);
    }

    #[test]
    fn direct_jc_alignment_uses_last_wins_matching_style_cascade() {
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
            (
                "word/document.xml".to_owned(),
                format!(
                    r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:pPr><w:jc w:val="left"/><w:jc w:val="right"/></w:pPr><w:r><w:t>Dup jc</w:t></w:r></w:p></w:body></w:document>"#
                )
                .as_bytes(),
            ),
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
        let session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        assert!(slot_state(&session, "paragraph.alignRight").active);
        assert!(!slot_state(&session, "paragraph.alignLeft").active);
    }

    const EXPECTED_M7_REVIEW_SLOTS: &[&str] = &[
        "review.track_changes",
        "review.markup_mode",
        "review.show_markup",
        "review.reviewing_pane",
        "review.accept",
        "review.accept_next",
        "review.accept_all",
        "review.reject",
        "review.reject_next",
        "review.reject_all",
        "review.prev_change",
        "review.next_change",
        "comment.new",
        "comment.delete",
        "comment.prev",
        "comment.next",
        "comment.show_pane",
        "compare.documents",
        "version.history",
        "version.save_named",
        "review.protectDocument",
    ];

    fn build_m7_slot_test_pkg(body_xml: &str, settings_xml: &str) -> OoxmlPackage {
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
        let doc_xml =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{settings_xml}</w:settings>"#);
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
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    }

    fn assert_ribbon_vs_classic_review_parity(
        session: &mut EditorSession,
        ribbon_slots: &[&str],
        classic_slots: &[&str],
        toolbar_slots: &[&str],
        label: &str,
    ) {
        assert_eq!(session.chrome_mode(), ChromeMode::ModernRibbon);
        let ribbon_states: Vec<_> = ribbon_slots
            .iter()
            .map(|id| slot_state(session, id))
            .collect();
        execute_slot(session, "view.chrome_mode", Some(json!("classic"))).unwrap();
        assert_eq!(session.chrome_mode(), ChromeMode::ClassicMenus);
        let menu_states: Vec<_> = classic_slots
            .iter()
            .map(|id| slot_state(session, id))
            .collect();
        let toolbar_states: Vec<_> = toolbar_slots
            .iter()
            .map(|id| slot_state(session, id))
            .collect();
        for id in EXPECTED_M7_REVIEW_SLOTS {
            let r_idx = ribbon_slots.iter().position(|s| s == id).unwrap();
            let m_idx = classic_slots.iter().position(|s| s == id).unwrap();
            let t_idx = toolbar_slots.iter().position(|s| s == id).unwrap();
            assert_eq!(
                ribbon_states[r_idx], menu_states[m_idx],
                "Ribbon vs Classic Menu parity mismatch on `{id}` ({label})"
            );
            assert_eq!(
                ribbon_states[r_idx], toolbar_states[t_idx],
                "Ribbon vs Reviewing Toolbar parity mismatch on `{id}` ({label})"
            );
        }
        execute_slot(session, "view.chrome_mode", Some(json!("modern"))).unwrap();
    }

    fn verify_review_chrome_structure_and_i18n()
    -> (Vec<&'static str>, Vec<&'static str>, Vec<&'static str>) {
        let ref_idx = RIBBON_TABS
            .iter()
            .position(|t| t.id == "references")
            .expect("references tab");
        let review_tab_idx = RIBBON_TABS
            .iter()
            .position(|t| t.id == "review")
            .expect("review tab in RIBBON_TABS");
        let view_idx = RIBBON_TABS
            .iter()
            .position(|t| t.id == "view")
            .expect("view tab");
        assert_eq!(review_tab_idx, ref_idx + 1);
        assert_eq!(view_idx, review_tab_idx + 1);

        let review_tab = &RIBBON_TABS[review_tab_idx];
        let group_ids: Vec<&str> = review_tab.groups.iter().map(|g| g.id).collect();
        assert_eq!(
            group_ids,
            vec![
                "review.proofing",
                "review.comments",
                "review.tracking",
                "review.changes",
                "review.compare",
                "review.history",
            ]
        );

        let tools_idx = CLASSIC_MENUS
            .iter()
            .position(|m| m.id == "tools")
            .expect("tools menu");
        let review_menu_idx = CLASSIC_MENUS
            .iter()
            .position(|m| m.id == "review")
            .expect("review menu in CLASSIC_MENUS");
        let window_idx = CLASSIC_MENUS
            .iter()
            .position(|m| m.id == "window")
            .expect("window menu");
        assert_eq!(review_menu_idx, tools_idx + 1);
        assert_eq!(window_idx, review_menu_idx + 1);

        let reviewing_tb = CLASSIC_TOOLBARS
            .iter()
            .find(|tb| tb.id == "reviewing")
            .expect("reviewing toolbar in CLASSIC_TOOLBARS");

        let ribbon_slots: Vec<&'static str> = review_tab
            .groups
            .iter()
            .flat_map(|g| g.slots.iter().copied())
            .collect();
        let mut menu_slots = Vec::new();
        let mut menu_labels = Vec::new();
        collect_menu_slots_and_labels(
            CLASSIC_MENUS[review_menu_idx].items,
            &mut menu_slots,
            &mut menu_labels,
        );
        let toolbar_slots: Vec<&'static str> = reviewing_tb.slots.to_vec();

        let registry = CommandRegistry::default_builtin();
        let mut keys = vec![
            review_tab.label_key,
            CLASSIC_MENUS[review_menu_idx].label_key,
            reviewing_tb.label_key,
        ];
        keys.extend(menu_labels);
        for grp in review_tab.groups {
            keys.push(grp.label_key);
        }
        for id in EXPECTED_M7_REVIEW_SLOTS {
            assert!(
                ribbon_slots.contains(id),
                "Ribbon Review tab missing `{id}`"
            );
            assert!(
                menu_slots.contains(id),
                "Classic Review menu missing `{id}`"
            );
            assert!(
                toolbar_slots.contains(id),
                "Classic Reviewing toolbar missing `{id}`"
            );
            let desc = slot_descriptor(id).unwrap_or_else(|| panic!("missing slot `{id}`"));
            let cmd = desc
                .command
                .unwrap_or_else(|| panic!("slot `{id}` must wire a command"));
            assert!(
                registry.contains(cmd),
                "slot `{id}` command `{cmd}` missing from CommandRegistry"
            );
            keys.push(desc.label_key);
            if let Some(tip) = desc.tooltip_key {
                keys.push(tip);
            }
        }
        verify_labels_across_all_locales(&keys);
        (ribbon_slots, menu_slots, toolbar_slots)
    }

    #[test]
    fn review_ribbon_tab_classic_menu_and_reviewing_toolbar_have_100_percent_slot_and_i18n_parity()
    {
        let (ribbon_slots, menu_slots, toolbar_slots) = verify_review_chrome_structure_and_i18n();

        // 1. Normal blank document: toggles, panes, markup mode, and disabled states match.
        let mut normal = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert_ribbon_vs_classic_review_parity(
            &mut normal,
            &ribbon_slots,
            &menu_slots,
            &toolbar_slots,
            "normal",
        );
        assert!(!slot_state(&normal, "review.track_changes").active);
        assert!(!slot_state(&normal, "review.accept").enabled);
        assert_eq!(
            slot_state(&normal, "review.accept").reason_key,
            Some("disabledReason.noReviewChanges")
        );
        assert!(!slot_state(&normal, "comment.delete").enabled);
        assert_eq!(
            slot_state(&normal, "comment.delete").reason_key,
            Some("disabledReason.noComments")
        );
        assert_eq!(
            slot_state(&normal, "version.save_named").reason_key,
            Some("disabledReason.noVersionHistory")
        );
        execute_slot(&mut normal, "review.track_changes", None).unwrap();
        assert!(slot_state(&normal, "review.track_changes").active);
        execute_slot(&mut normal, "review.reviewing_pane", None).unwrap();
        assert!(slot_state(&normal, "review.reviewing_pane").active);
        execute_slot(&mut normal, "comment.show_pane", None).unwrap();
        assert!(slot_state(&normal, "comment.show_pane").active);
        execute_slot(&mut normal, "version.history", None).unwrap();
        assert!(slot_state(&normal, "version.history").active);
        execute_slot(&mut normal, "review.markup_mode", Some(json!("allMarkup"))).unwrap();
        assert_eq!(
            normal.snapshot().markup_mode,
            rocx_contracts::MarkupViewMode::AllMarkup
        );
        assert_slots_reject_none_and_null(
            &mut normal,
            &[
                "review.markup_mode",
                "review.show_markup",
                "comment.new",
                "comment.delete",
                "compare.documents",
                "version.save_named",
                "review.protectDocument",
            ],
        );

        // 2. Tracked document with TrackedChanges protection.
        let tracked_pkg = build_m7_slot_test_pkg(
            r#"<w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>Tracked</w:t></w:r></w:ins></w:p>"#,
            r#"<w:trackRevisions/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
        );
        let mut tracked =
            EditorSession::from_package(tracked_pkg, None, SessionConfig::default()).unwrap();
        assert_eq!(
            slot_state(&tracked, "review.track_changes").reason_key,
            Some("disabledReason.trackedOnly")
        );
        assert_eq!(
            slot_state(&tracked, "review.accept_all").reason_key,
            Some("disabledReason.trackedOnly")
        );
        assert!(slot_state(&tracked, "review.next_change").enabled);
        assert_ribbon_vs_classic_review_parity(
            &mut tracked,
            &ribbon_slots,
            &menu_slots,
            &toolbar_slots,
            "tracked_protected",
        );

        // 3. Comments protection: comment.new/delete/prev/next enabled; accept/reject disabled.
        let comments_pkg = build_m7_slot_test_pkg(
            r#"<w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>Body</w:t></w:r></w:ins></w:p>"#,
            r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
        );
        let mut comments =
            EditorSession::from_package(comments_pkg, None, SessionConfig::default()).unwrap();
        execute_slot(&mut comments, "comment.new", Some(json!("Review note"))).unwrap();
        assert!(slot_state(&comments, "comment.delete").enabled);
        assert!(slot_state(&comments, "comment.next").enabled);
        assert_eq!(
            slot_state(&comments, "review.accept").reason_key,
            Some("disabledReason.viewing")
        );
        assert_ribbon_vs_classic_review_parity(
            &mut comments,
            &ribbon_slots,
            &menu_slots,
            &toolbar_slots,
            "comments",
        );

        // 4. ReadOnly protection: mutating review/comment slots disabled; read-only nav/panes enabled.
        let ro_pkg = build_m7_slot_test_pkg(
            r#"<w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>ReadOnly</w:t></w:r></w:ins></w:p>"#,
            r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
        );
        let mut readonly =
            EditorSession::from_package(ro_pkg, None, SessionConfig::default()).unwrap();
        assert_eq!(
            slot_state(&readonly, "comment.new").reason_key,
            Some("disabledReason.viewing")
        );
        assert_eq!(
            slot_state(&readonly, "review.reject_all").reason_key,
            Some("disabledReason.viewing")
        );
        assert!(slot_state(&readonly, "review.prev_change").enabled);
        assert!(slot_state(&readonly, "review.markup_mode").enabled);
        assert!(slot_state(&readonly, "review.protectDocument").enabled);
        assert!(slot_state(&readonly, "review.protectDocument").active);
        assert_ribbon_vs_classic_review_parity(
            &mut readonly,
            &ribbon_slots,
            &menu_slots,
            &toolbar_slots,
            "read_only",
        );
    }

    #[test]
    fn comment_delete_slot_uses_active_comment_id_and_rejects_when_unset() {
        let mut del_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(del_session.active_comment_id().is_none());
        let unset_err = execute_slot(&mut del_session, "comment.delete", None)
            .expect_err("comment.delete(None) without active comment must reject");
        assert!(matches!(unset_err, CommandError::BadRequest(_)));

        execute_slot(&mut del_session, "comment.new", Some(json!("Target note"))).unwrap();
        assert!(del_session.active_comment_id().is_some());
        let deleted = execute_slot(&mut del_session, "comment.delete", None)
            .expect("comment.delete(None) must delete active comment");
        assert!(deleted.changed);
        assert!(del_session.active_comment_id().is_none());
        assert!(!slot_state(&del_session, "comment.delete").enabled);
        let cleared_err = execute_slot(&mut del_session, "comment.delete", None)
            .expect_err("comment.delete(None) after deletion must reject");
        assert!(matches!(cleared_err, CommandError::BadRequest(_)));
    }

    #[test]
    fn modern_and_classic_chrome_expose_parity_slots() {
        let mut ribbon_slots = BTreeSet::new();
        for tab in RIBBON_TABS {
            for grp in tab.groups {
                for id in grp.slots {
                    ribbon_slots.insert(*id);
                }
            }
        }
        let mut classic_slots = Vec::new();
        let mut classic_labels = Vec::new();
        for menu in CLASSIC_MENUS {
            collect_menu_slots_and_labels(menu.items, &mut classic_slots, &mut classic_labels);
        }
        let classic_set: BTreeSet<&'static str> = classic_slots.into_iter().collect();

        for required in [
            "format.font",
            "format.paragraph",
            "format.tabs",
            "format.bordersAndShading",
            "insert.watermark",
            "design.themes",
            "design.colors",
            "design.fonts",
            "design.pageColor",
            "design.pageBorders",
            "layout.columns",
            "layout.lineNumbers",
            "insert.sectionBreakEvenPage",
            "insert.sectionBreakOddPage",
            "edit.pasteSpecial",
            "review.protectDocument",
        ] {
            let desc = slot_descriptor(required)
                .unwrap_or_else(|| panic!("missing slot `{required}` in SLOT_REGISTRY"));
            assert!(
                desc.command.is_some(),
                "slot `{required}` must be wired to a canonical command"
            );
            assert!(
                ribbon_slots.contains(required),
                "Modern RIBBON_TABS missing parity slot `{required}`"
            );
            assert!(
                classic_set.contains(required),
                "Classic CLASSIC_MENUS missing parity slot `{required}`"
            );
        }
    }

    #[test]
    fn page_layout_slots_dispatch_and_reject_invalid_values() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(
            execute_slot(&mut session, "layout.columns", Some(json!("two")))
                .unwrap()
                .changed
        );
        assert!(
            execute_slot(&mut session, "layout.columns", Some(json!(3)))
                .unwrap()
                .changed
        );
        assert!(
            execute_slot(&mut session, "design.pageColor", Some(json!("#EEF2FF")))
                .unwrap()
                .changed
        );
        assert!(
            execute_slot(&mut session, "design.pageColor", Some(json!("clear")))
                .unwrap()
                .changed
        );
        assert!(
            execute_slot(&mut session, "insert.sectionBreakEvenPage", None)
                .unwrap()
                .changed
        );
        assert!(
            execute_slot(&mut session, "insert.sectionBreakOddPage", None)
                .unwrap()
                .changed
        );
        for bad in [json!("bogus"), json!(0), json!(46)] {
            assert_eq!(
                execute_slot(&mut session, "layout.columns", Some(bad))
                    .unwrap_err()
                    .control_error_code(),
                ControlErrorCode::BadRequest
            );
        }
        assert!(
            execute_slot(
                &mut session,
                "layout.lineNumbers",
                Some(json!("restartPage"))
            )
            .unwrap()
            .changed
        );
        assert_eq!(
            execute_slot(&mut session, "layout.lineNumbers", Some(json!("bogus")))
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::BadRequest
        );
    }

    #[test]
    fn m13_view_slots_have_modern_and_classic_parity() {
        let mut ribbon_slots = BTreeSet::new();
        for tab in RIBBON_TABS {
            for grp in tab.groups {
                for id in grp.slots {
                    ribbon_slots.insert(*id);
                }
            }
        }
        let mut classic_slots = Vec::new();
        let mut classic_labels = Vec::new();
        for menu in CLASSIC_MENUS {
            collect_menu_slots_and_labels(menu.items, &mut classic_slots, &mut classic_labels);
        }
        let classic_set: BTreeSet<&'static str> = classic_slots.into_iter().collect();

        for required in [
            "view.printLayout",
            "view.webLayout",
            "view.draftView",
            "view.outlineView",
            "view.readMode",
            "view.fullScreen",
            "view.printPreview",
            "view.singlePage",
            "view.multiPage",
            "view.bookView",
            "view.hideWhitespace",
            "view.splitView",
            "view.splitSideBySide",
        ] {
            let desc = slot_descriptor(required)
                .unwrap_or_else(|| panic!("missing slot `{required}` in SLOT_REGISTRY"));
            assert!(
                desc.command.is_some(),
                "slot `{required}` must be wired to a canonical command"
            );
            assert!(
                ribbon_slots.contains(required),
                "Modern RIBBON_TABS missing parity slot `{required}`"
            );
            assert!(
                classic_set.contains(required),
                "Classic CLASSIC_MENUS missing parity slot `{required}`"
            );
        }

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
        execute_slot(&mut session, "view.splitView", None).expect("splitView on");
        assert!(slot_state(&session, "view.splitView").active);
        assert!(!slot_state(&session, "view.splitSideBySide").active);

        execute_slot(&mut session, "view.splitSideBySide", None).expect("splitSideBySide on");
        assert!(!slot_state(&session, "view.splitView").active);
        assert!(slot_state(&session, "view.splitSideBySide").active);

        execute_slot(&mut session, "view.splitSideBySide", Some(json!(false)))
            .expect("splitSideBySide off");
        assert!(!slot_state(&session, "view.splitView").active);
        assert!(!slot_state(&session, "view.splitSideBySide").active);
    }

    #[test]
    fn m15_slots_have_modern_and_classic_parity() {
        let mut ribbon_slots = BTreeSet::new();
        for tab in RIBBON_TABS {
            for grp in tab.groups {
                for id in grp.slots {
                    ribbon_slots.insert(*id);
                }
            }
        }
        let mut classic_slots = Vec::new();
        let mut classic_labels = Vec::new();
        for menu in CLASSIC_MENUS {
            collect_menu_slots_and_labels(menu.items, &mut classic_slots, &mut classic_labels);
        }
        let classic_set: BTreeSet<&'static str> = classic_slots.into_iter().collect();

        for required in [
            "file.properties",
            "edit.goTo",
            "insert.symbol",
            "bibliography.insertCitation",
            "bibliography.manageSources",
            "bibliography.style",
            "bibliography.insertBibliography",
            "view.styleSpotlight",
        ] {
            let desc = slot_descriptor(required)
                .unwrap_or_else(|| panic!("missing slot `{required}` in SLOT_REGISTRY"));
            assert!(
                desc.command.is_some(),
                "slot `{required}` must be wired to a canonical command"
            );
            assert!(
                ribbon_slots.contains(required),
                "Modern RIBBON_TABS missing parity slot `{required}`"
            );
            assert!(
                classic_set.contains(required),
                "Classic CLASSIC_MENUS missing parity slot `{required}`"
            );
        }

        // Issue 2: global settings belong in Settings dialog rather than Classic View menu.
        let view_menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "view")
            .expect("classic view menu");
        let mut view_slots = Vec::new();
        let mut view_labels = Vec::new();
        collect_menu_slots_and_labels(view_menu.items, &mut view_slots, &mut view_labels);
        for excluded in [
            "view.chrome_mode",
            "view.direction",
            "view.setLocale",
            "view.theme",
            "view.darkCanvas",
            "view.uiScale",
            "view.ribbonCollapsed",
        ] {
            assert!(
                !view_slots.contains(&excluded),
                "global settings slot `{excluded}` must not appear in Classic View menu"
            );
        }
    }

    #[test]
    fn ribbon_collapse_qat_customization_and_contextual_tabs_project_cleanly() {
        use super::{ContextKind, DEFAULT_QAT_SLOTS, QAT_CUSTOMIZABLE_SLOTS, sanitize_qat_slots};
        assert_eq!(DEFAULT_QAT_SLOTS.len(), 5);
        assert!(!QAT_CUSTOMIZABLE_SLOTS.is_empty());
        for id in DEFAULT_QAT_SLOTS {
            assert!(
                QAT_CUSTOMIZABLE_SLOTS.contains(id),
                "default QAT slot `{id}` must be in QAT_CUSTOMIZABLE_SLOTS"
            );
        }
        for id in QAT_CUSTOMIZABLE_SLOTS {
            let desc = slot_descriptor(id)
                .unwrap_or_else(|| panic!("unknown QAT slot `{id}` in QAT_CUSTOMIZABLE_SLOTS"));
            assert!(
                desc.context.is_none(),
                "QAT slot `{id}` must not require a contextual selection"
            );
        }

        let sanitized = sanitize_qat_slots(&[
            "file.save".to_owned(),
            "nonexistent.bogus".to_owned(),
            "edit.undo".to_owned(),
            "file.save".to_owned(),
        ]);
        assert_eq!(sanitized, vec!["file.save", "edit.undo"]);

        let hf_tab = RIBBON_TABS
            .iter()
            .find(|t| t.context == Some(ContextKind::HeaderFooter))
            .expect("contextual Header & Footer tab must exist");
        assert!(!hf_tab.groups.is_empty());

        let eq_tab = RIBBON_TABS
            .iter()
            .find(|t| t.context == Some(ContextKind::Equation))
            .expect("contextual Equation tab must exist");
        assert!(!eq_tab.groups.is_empty());

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(!slot_state(&session, "headerFooter.differentFirstPage").active);
        assert!(!slot_state(&session, "headerFooter.differentOddEven").active);
        execute_slot(&mut session, "headerFooter.differentFirstPage", None).unwrap();
        execute_slot(&mut session, "headerFooter.differentOddEven", None).unwrap();
        assert!(slot_state(&session, "headerFooter.differentFirstPage").active);
        assert!(slot_state(&session, "headerFooter.differentOddEven").active);
        execute_slot(&mut session, "headerFooter.totalPages", None).unwrap();

        execute_slot(&mut session, "equation.fraction", None).unwrap();
        execute_slot(&mut session, "equation.sqrt", None).unwrap();
        execute_slot(&mut session, "equation.superscript", None).unwrap();
        execute_slot(&mut session, "equation.subscript", None).unwrap();
        execute_slot(&mut session, "equation.remove", None).unwrap();
    }

    #[test]
    fn m15_task7_settings_and_classic_insert_table_slots_project_with_parity() {
        let mut ribbon_slots = BTreeSet::new();
        for tab in RIBBON_TABS {
            for grp in tab.groups {
                for id in grp.slots {
                    ribbon_slots.insert(*id);
                }
            }
        }
        let mut classic_slots = Vec::new();
        let mut classic_labels = Vec::new();
        for menu in CLASSIC_MENUS {
            collect_menu_slots_and_labels(menu.items, &mut classic_slots, &mut classic_labels);
        }
        let classic_set: BTreeSet<&'static str> = classic_slots.into_iter().collect();

        assert!(slot_descriptor("app.settings").is_some());
        assert!(ribbon_slots.contains("app.settings"));
        assert!(classic_set.contains("app.settings"));

        let insert_menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "insert")
            .expect("classic insert menu");
        let mut ins_slots = Vec::new();
        let mut ins_labels = Vec::new();
        collect_menu_slots_and_labels(insert_menu.items, &mut ins_slots, &mut ins_labels);
        assert!(
            ins_slots.contains(&"insert.table"),
            "Classic Insert menu must include insert.table"
        );
    }

    #[test]
    fn m17_dual_chrome_slots_and_shortcuts_have_complete_parity() {
        use crate::keymap::{KeyCode, KeyModifiers, KeyPlatform, lookup_shortcut};

        let mut ribbon_slots = BTreeSet::new();
        for tab in RIBBON_TABS {
            for grp in tab.groups {
                for id in grp.slots {
                    ribbon_slots.insert(*id);
                }
            }
        }

        let menu_slots_for = |menu_id: &str| -> BTreeSet<&'static str> {
            let menu = CLASSIC_MENUS
                .iter()
                .find(|m| m.id == menu_id)
                .unwrap_or_else(|| panic!("missing Classic menu `{menu_id}`"));
            let mut slots = Vec::new();
            let mut labels = Vec::new();
            collect_menu_slots_and_labels(menu.items, &mut slots, &mut labels);
            slots.into_iter().collect()
        };

        let insert_menu = menu_slots_for("insert");
        let format_menu = menu_slots_for("format");
        let table_menu = menu_slots_for("table");
        let view_menu = menu_slots_for("view");
        let tools_menu = menu_slots_for("tools");

        let m17_insert = [
            "insert.header",
            "insert.footer",
            "insert.caption",
            "insert.crossReference",
            "insert.tableOfFigures",
            "insert.markIndexEntry",
            "insert.markTcEntry",
            "insert.index",
            "index.applyConcordance",
            "bibliography.insertCitation",
            "bibliography.style",
            "bibliography.insertBibliography",
        ];
        let m17_format = [
            "paragraph.multilevelList",
            "paragraph.chapterNumbering",
            "paragraph.restartNumbering",
            "paragraph.continueNumbering",
            "layout.lineNumbers",
        ];
        let m17_table = [
            "table.formula",
            "table.sort",
            "table.convertTextToTable",
            "table.convertTableToText",
        ];
        let m17_view_tools = [
            "master.manage",
            "bibliography.manageSources",
            "fields.updateAll",
        ];

        let registry = CommandRegistry::default_builtin();
        for (menu_name, menu_set, expected) in [
            ("insert", &insert_menu, m17_insert.as_slice()),
            ("format", &format_menu, m17_format.as_slice()),
            ("table", &table_menu, m17_table.as_slice()),
        ] {
            for &id in expected {
                let desc = slot_descriptor(id)
                    .unwrap_or_else(|| panic!("missing slot `{id}` in SLOT_REGISTRY"));
                let cmd = desc
                    .command
                    .unwrap_or_else(|| panic!("slot `{id}` must reference a command"));
                assert!(registry.contains(cmd), "unregistered command `{cmd}`");
                assert!(
                    ribbon_slots.contains(id),
                    "Modern RIBBON_TABS missing `{id}`"
                );
                assert!(
                    menu_set.contains(id),
                    "Classic `{menu_name}` menu missing `{id}`"
                );
            }
        }

        for id in m17_view_tools {
            let desc = slot_descriptor(id)
                .unwrap_or_else(|| panic!("missing slot `{id}` in SLOT_REGISTRY"));
            let cmd = desc
                .command
                .unwrap_or_else(|| panic!("slot `{id}` must reference a command"));
            assert!(registry.contains(cmd), "unregistered command `{cmd}`");
            assert!(
                ribbon_slots.contains(id),
                "Modern RIBBON_TABS missing `{id}`"
            );
            assert!(
                view_menu.contains(id) || tools_menu.contains(id),
                "Classic `view` or `tools` menu missing `{id}`"
            );
        }
        assert!(
            !view_menu.contains("master.manage"),
            "Classic `view` menu should not expose `master.manage`"
        );
        assert!(
            !insert_menu.contains("master.manage"),
            "Classic `insert` menu should not expose `master.manage`"
        );
        assert!(
            tools_menu.contains("master.manage"),
            "Classic `tools` menu should expose `master.manage`"
        );
        assert!(
            tools_menu.contains("bibliography.manageSources"),
            "Classic `tools` menu should expose `bibliography.manageSources`"
        );
        assert!(
            tools_menu.contains("fields.updateAll"),
            "Classic `tools` menu should expose `fields.updateAll`"
        );
        assert!(
            tools_menu.contains("tools.compliance"),
            "Classic `tools` menu should expose `tools.compliance`"
        );
        assert!(
            ribbon_slots.contains("tools.compliance"),
            "Modern RIBBON_TABS should expose `tools.compliance`"
        );

        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        for id in m17_insert
            .iter()
            .chain(m17_format.iter())
            .chain(m17_table.iter())
            .chain(m17_view_tools.iter())
        {
            let _ = slot_state(&session, id);
        }

        for platform in [KeyPlatform::Windows, KeyPlatform::MacOs] {
            let mark_xe = lookup_shortcut(platform, KeyModifiers::ALT_SHIFT, KeyCode::Char('x'))
                .expect("Alt+Shift+X must bind insert.markIndexEntry");
            assert_eq!(mark_xe.command.as_str(), "insert.markIndexEntry");

            let mark_tc = lookup_shortcut(platform, KeyModifiers::ALT_SHIFT, KeyCode::Char('o'))
                .expect("Alt+Shift+O must bind insert.markTcEntry");
            assert_eq!(mark_tc.command.as_str(), "insert.markTcEntry");

            let update_all = lookup_shortcut(platform, KeyModifiers::NONE, KeyCode::F9)
                .expect("F9 must bind fields.updateAll");
            assert_eq!(update_all.command.as_str(), "fields.updateAll");
        }
    }

    #[test]
    fn file_start_screen_and_header_footer_tab_have_parity() {
        let mut ribbon_slots = BTreeSet::new();
        for tab in RIBBON_TABS {
            for grp in tab.groups {
                for id in grp.slots {
                    ribbon_slots.insert(*id);
                }
            }
        }
        let file_menu_spec = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "file")
            .expect("missing Classic menu `file`");
        let mut file_slots = Vec::new();
        let mut file_labels = Vec::new();
        collect_menu_slots_and_labels(file_menu_spec.items, &mut file_slots, &mut file_labels);
        let file_menu: BTreeSet<&'static str> = file_slots.into_iter().collect();

        assert!(slot_descriptor("file.startScreen").is_some());
        assert!(ribbon_slots.contains("file.startScreen"));
        assert!(file_menu.contains("file.startScreen"));
        assert!(super::QAT_CUSTOMIZABLE_SLOTS.contains(&"file.startScreen"));

        let lib_desc = slot_descriptor("file.documentLibrary").expect("file.documentLibrary");
        assert_eq!(lib_desc.label_key, "file.documentLibrary");
        assert_eq!(lib_desc.tooltip_key, Some("file.documentLibraryTooltip"));
        assert!(ribbon_slots.contains("file.documentLibrary"));
        assert!(file_menu.contains("file.documentLibrary"));
        assert!(super::QAT_CUSTOMIZABLE_SLOTS.contains(&"file.documentLibrary"));
        let lib_pos = file_menu_spec
            .items
            .iter()
            .position(|item| matches!(item, ClassicMenuItem::Slot("file.documentLibrary")))
            .expect("file.documentLibrary in classic file menu");
        let props_pos = file_menu_spec
            .items
            .iter()
            .position(|item| matches!(item, ClassicMenuItem::Slot("file.properties")))
            .expect("file.properties in classic file menu");
        assert_eq!(lib_pos, props_pos + 1);

        let hf_tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == "headerFooter")
            .expect("headerFooter tab");
        let mut hf_keys = vec![
            slot_descriptor("file.startScreen")
                .expect("file.startScreen")
                .label_key,
            hf_tab.label_key,
        ];
        for grp in hf_tab.groups {
            hf_keys.push(grp.label_key);
            for slot_id in grp.slots {
                let desc = slot_descriptor(slot_id)
                    .unwrap_or_else(|| panic!("missing headerFooter slot `{slot_id}`"));
                hf_keys.push(desc.label_key);
            }
        }
        verify_labels_across_all_locales(&hf_keys);
    }

    #[test]
    fn shape_format_context_tab_and_classic_slots_have_parity() {
        use super::{ContextKind, context_is_active};

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(!context_is_active(&session, ContextKind::Shape));
        assert!(!context_is_active(&session, ContextKind::Picture));

        // Raster pic:pic activates Picture context, NOT Shape context.
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        execute_slot(
            &mut session,
            "insert.image",
            Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
        )
        .unwrap();
        assert!(context_is_active(&session, ContextKind::Picture));
        assert!(!context_is_active(&session, ContextKind::Shape));
        assert!(!slot_state(&session, "shape.properties").enabled);

        // Vector wps:wsp shape activates Shape context, NOT Picture context.
        execute_slot(
            &mut session,
            "insert.shape",
            Some(json!({ "preset": "star5" })),
        )
        .unwrap();
        assert!(context_is_active(&session, ContextKind::Shape));
        assert!(!context_is_active(&session, ContextKind::Picture));
        assert!(slot_state(&session, "shape.properties").enabled);

        // Text box (wps:wsp with txbx) also activates Shape context.
        execute_slot(&mut session, "insert.textBox", None).unwrap();
        assert!(context_is_active(&session, ContextKind::Shape));
        assert!(!context_is_active(&session, ContextKind::Picture));

        // Contextual Shape Format Ribbon tab & 5 required groups.
        let shape_tab = RIBBON_TABS
            .iter()
            .find(|t| t.context == Some(ContextKind::Shape))
            .expect("contextual Shape Format tab must exist");
        assert_eq!(shape_tab.id, "shape");
        let group_ids: Vec<&str> = shape_tab.groups.iter().map(|g| g.id).collect();
        assert_eq!(
            group_ids,
            vec![
                "shape.insert",
                "shape.style",
                "shape.textBox",
                "shape.arrange",
                "shape.size",
            ]
        );

        // Insert -> Illustrations Ribbon group includes insert.image, insert.shape, insert.textBox.
        let insert_tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == "insert")
            .expect("insert tab");
        let illustrations = insert_tab
            .groups
            .iter()
            .find(|g| g.id == "insert.illustrations")
            .expect("insert.illustrations group");
        assert!(illustrations.slots.contains(&"insert.shape"));
        assert!(illustrations.slots.contains(&"insert.textBox"));

        // Classic Insert and Format menus expose shape slots with Ribbon parity.
        let menu_slots_for = |menu_id: &str| -> BTreeSet<&'static str> {
            let menu = CLASSIC_MENUS
                .iter()
                .find(|m| m.id == menu_id)
                .expect("classic menu");
            let mut slots = Vec::new();
            let mut labels = Vec::new();
            collect_menu_slots_and_labels(menu.items, &mut slots, &mut labels);
            slots.into_iter().collect()
        };
        let insert_menu = menu_slots_for("insert");
        let format_menu = menu_slots_for("format");
        assert!(insert_menu.contains("insert.shape"));
        assert!(insert_menu.contains("insert.textBox"));
        assert!(format_menu.contains("insert.shape"));
        assert!(format_menu.contains("insert.textBox"));
        assert!(format_menu.contains("shape.properties"));
        for grp in shape_tab.groups {
            for &sid in grp.slots {
                assert!(
                    insert_menu.contains(sid) || format_menu.contains(sid),
                    "Classic Insert/Format menus missing Shape Format slot `{sid}`"
                );
            }
        }

        // All labels resolve across all 14 locales.
        let mut all_labels = Vec::new();
        collect_and_validate_registry(&mut all_labels);
        collect_and_validate_chrome_layouts(&mut all_labels);
        verify_labels_across_all_locales(&all_labels);
    }

    #[test]
    fn equation_tools_ribbon_slots_have_valid_keys_and_context() {
        let eq_tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == "equation")
            .expect("contextual Equation Tools tab must exist");
        assert_eq!(eq_tab.context, Some(super::ContextKind::Equation));

        let tab_slots: Vec<&'static str> = eq_tab
            .groups
            .iter()
            .flat_map(|g| g.slots.iter().copied())
            .collect();

        let required_slots = [
            "equation.edit",
            "equation.fraction",
            "equation.sqrt",
            "equation.integral",
            "equation.sum",
            "equation.matrix",
            "equation.brackets",
            "equation.superscript",
            "equation.subscript",
            "equation.remove",
        ];

        for &slot_id in &required_slots {
            assert!(
                tab_slots.contains(&slot_id),
                "Equation Tools tab missing required slot `{slot_id}`"
            );
            let desc = slot_descriptor(slot_id)
                .unwrap_or_else(|| panic!("missing slot `{slot_id}` in SLOT_REGISTRY"));
            assert_eq!(
                desc.context,
                Some(super::ContextKind::Equation),
                "slot `{slot_id}` must require ContextKind::Equation"
            );
            for locale in Locale::ALL {
                let text = catalog(locale).translate(desc.label_key);
                assert!(
                    !text.trim().is_empty() && !text.starts_with("??"),
                    "missing i18n label `{}` for slot `{slot_id}` in {locale:?}",
                    desc.label_key
                );
            }
        }

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        for &slot_id in &[
            "equation.fraction",
            "equation.sqrt",
            "equation.integral",
            "equation.sum",
            "equation.matrix",
            "equation.brackets",
            "equation.superscript",
            "equation.subscript",
        ] {
            execute_slot(&mut session, slot_id, None)
                .unwrap_or_else(|e| panic!("execute_slot `{slot_id}` failed: {e}"));
        }
    }

    #[test]
    fn m18_dual_chrome_slots_and_labels_have_complete_parity() {
        let insert_tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == "insert")
            .expect("insert tab");
        let forms_group = insert_tab
            .groups
            .iter()
            .find(|g| g.id == "insert.forms")
            .expect("Insert -> Forms ribbon group must exist");
        for &sid in &[
            "insert.contentControl",
            "form.properties",
            "form.designMode",
            "form.prevField",
            "form.nextField",
            "form.validateAll",
            "form.removeControl",
        ] {
            assert!(
                forms_group.slots.contains(&sid),
                "Insert -> Forms ribbon group missing `{sid}`"
            );
        }

        let menu_slots_for = |menu_id: &str| -> BTreeSet<&'static str> {
            let menu = CLASSIC_MENUS
                .iter()
                .find(|m| m.id == menu_id)
                .expect("classic menu");
            let mut slots = Vec::new();
            let mut labels = Vec::new();
            collect_menu_slots_and_labels(menu.items, &mut slots, &mut labels);
            slots.into_iter().collect()
        };
        let insert_menu = menu_slots_for("insert");
        let format_menu = menu_slots_for("format");

        for &sid in &[
            "insert.image",
            "insert.shape",
            "insert.textBox",
            "insert.smartArt",
            "insert.equation",
            "insert.barcode",
            "insert.oleObject",
            "insert.media",
            "insert.contentControl",
        ] {
            assert!(
                insert_menu.contains(sid),
                "Classic Insert menu missing M18 slot `{sid}`"
            );
        }
        for &sid in &["image.compress", "shape.properties", "form.properties"] {
            assert!(
                format_menu.contains(sid),
                "Classic Format menu missing M18 slot `{sid}`"
            );
        }

        for tab in RIBBON_TABS {
            if matches!(tab.id, "picture" | "shape" | "equation") || tab.id == "insert" {
                for grp in tab.groups {
                    if tab.id == "insert"
                        && !matches!(
                            grp.id,
                            "insert.illustrations"
                                | "insert.symbols"
                                | "insert.forms"
                                | "insert.objects"
                        )
                    {
                        continue;
                    }
                    for &sid in grp.slots {
                        assert!(
                            insert_menu.contains(sid) || format_menu.contains(sid),
                            "M18 Ribbon slot `{sid}` (in `{}`) missing Classic Insert/Format parity",
                            grp.id
                        );
                        let desc = slot_descriptor(sid)
                            .unwrap_or_else(|| panic!("missing `{sid}` in SLOT_REGISTRY"));
                        for locale in Locale::ALL {
                            let text = catalog(locale).translate(desc.label_key);
                            assert!(
                                !text.trim().is_empty() && !text.starts_with("??"),
                                "untranslated `{}` for slot `{sid}` in {locale:?}",
                                desc.label_key
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn m19_slots_and_ctrl_f7_shortcut_have_dual_chrome_parity() {
        use crate::keymap::{KeyCode, KeyModifiers, KeyPlatform, lookup_shortcut};

        let mut ribbon_slots = BTreeSet::new();
        for tab in RIBBON_TABS {
            for grp in tab.groups {
                for id in grp.slots {
                    ribbon_slots.insert(*id);
                }
            }
        }

        let review_tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == "review")
            .expect("review tab");
        let review_proofing = review_tab
            .groups
            .iter()
            .find(|g| g.id == "review.proofing")
            .expect("review.proofing group");
        assert!(review_proofing.slots.contains(&"tools.thesaurus"));
        assert!(review_proofing.slots.contains(&"tools.dictionaries"));

        let layout_tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == "layout")
            .expect("layout tab");
        let layout_page_setup = layout_tab
            .groups
            .iter()
            .find(|g| g.id == "layout.pageSetup")
            .expect("layout.pageSetup group");
        assert!(layout_page_setup.slots.contains(&"layout.hyphenation"));

        let tools_menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "tools")
            .expect("Classic Tools menu");
        let mut tools_slots = Vec::new();
        let mut tools_labels = Vec::new();
        collect_menu_slots_and_labels(tools_menu.items, &mut tools_slots, &mut tools_labels);

        let registry = CommandRegistry::default_builtin();
        for (slot_id, expected_cmd) in [
            ("tools.thesaurus", "proof.thesaurusLookup"),
            ("layout.hyphenation", "proof.getHyphenation"),
            ("tools.dictionaries", "proof.listDictionaries"),
        ] {
            let desc = slot_descriptor(slot_id)
                .unwrap_or_else(|| panic!("missing slot `{slot_id}` in SLOT_REGISTRY"));
            assert_eq!(desc.dispatch, super::SlotDispatchKind::Dialog);
            assert_eq!(desc.command, Some(expected_cmd));
            assert!(registry.contains(expected_cmd));
            assert!(
                ribbon_slots.contains(slot_id),
                "Modern RIBBON_TABS missing `{slot_id}`"
            );
            assert!(
                tools_slots.contains(&slot_id),
                "Classic Tools menu missing `{slot_id}`"
            );
            for locale in Locale::ALL {
                let text = catalog(locale).translate(desc.label_key);
                assert!(
                    !text.trim().is_empty() && !text.starts_with("??"),
                    "missing i18n label `{}` for `{slot_id}` in {locale:?}",
                    desc.label_key
                );
            }
        }

        for platform in [KeyPlatform::Windows, KeyPlatform::MacOs] {
            let mods = match platform {
                KeyPlatform::Windows => KeyModifiers {
                    ctrl: true,
                    ..KeyModifiers::default()
                },
                KeyPlatform::MacOs => KeyModifiers {
                    meta: true,
                    ..KeyModifiers::default()
                },
            };
            let req = lookup_shortcut(platform, mods, KeyCode::F7)
                .expect("Mod+F7 must bind proof.thesaurusLookup");
            assert_eq!(req.command.as_str(), "proof.thesaurusLookup");
        }

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(crate::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Happy" }),
            ))
            .unwrap();
        for slot_id in [
            "tools.thesaurus",
            "layout.hyphenation",
            "tools.dictionaries",
        ] {
            let modern_state = slot_state(&session, slot_id);
            assert!(modern_state.enabled);
            execute_slot(&mut session, "view.chrome_mode", Some(json!("classic"))).unwrap();
            let classic_state = slot_state(&session, slot_id);
            assert_eq!(modern_state, classic_state);
            execute_slot(&mut session, "view.chrome_mode", Some(json!("modern"))).unwrap();
            assert!(execute_slot(&mut session, slot_id, None).is_ok());
        }
    }

    #[test]
    fn m20_slots_have_dual_chrome_parity_and_sandbox_rejects_escapes() {
        let dir = TempDirGuard::new("m20_slots_sandbox");
        let safe_read = dir.0.join("read");
        let safe_write = dir.0.join("write");
        let outside = dir.0.join("outside");
        std::fs::create_dir_all(&safe_read).expect("create read");
        std::fs::create_dir_all(&safe_write).expect("create write");
        std::fs::create_dir_all(&outside).expect("create outside");

        let file_tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == "file")
            .expect("file backstage tab");
        let backstage_slots: Vec<&str> = file_tab
            .groups
            .iter()
            .flat_map(|g| g.slots.iter().copied())
            .collect();
        let review_tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == "review")
            .expect("review tab");
        let ribbon_review_slots: Vec<&str> = review_tab
            .groups
            .iter()
            .flat_map(|g| g.slots.iter().copied())
            .collect();

        let file_menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "file")
            .expect("classic file menu");
        let mut classic_file_slots = Vec::new();
        let mut unused_labels = Vec::new();
        collect_menu_slots_and_labels(file_menu.items, &mut classic_file_slots, &mut unused_labels);
        let review_menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "review")
            .expect("classic review menu");
        let mut classic_review_slots = Vec::new();
        collect_menu_slots_and_labels(
            review_menu.items,
            &mut classic_review_slots,
            &mut unused_labels,
        );

        let registry = CommandRegistry::default_builtin();
        let new_slots = [
            ("file.exportFodt", true),
            ("file.exportHwpx", true),
            ("file.exportRtf", true),
            ("file.exportTxt", true),
            ("file.exportHtml", true),
            ("file.exportEpub", true),
            ("review.merge", false),
            ("review.inspectPrivacy", false),
            ("review.redact", false),
        ];

        for (slot_id, is_export) in new_slots {
            let desc = slot_descriptor(slot_id)
                .unwrap_or_else(|| panic!("missing slot `{slot_id}` in SLOT_REGISTRY"));
            let cmd_name = desc
                .command
                .unwrap_or_else(|| panic!("slot `{slot_id}` must wire a command"));
            assert!(
                registry.contains(cmd_name),
                "command `{cmd_name}` for `{slot_id}` missing from CommandRegistry"
            );
            if is_export {
                assert!(backstage_slots.contains(&slot_id));
                assert!(classic_file_slots.contains(&slot_id));
            } else {
                assert!(ribbon_review_slots.contains(&slot_id));
                assert!(classic_review_slots.contains(&slot_id));
            }
            for locale in Locale::ALL {
                let text = catalog(locale).translate(desc.label_key);
                assert!(
                    !text.trim().is_empty() && !text.starts_with("??"),
                    "missing i18n label `{}` for `{slot_id}` in {locale:?}",
                    desc.label_key
                );
            }
        }

        let blank_bytes = OoxmlPackage::new_blank().to_bytes().expect("blank bytes");
        let safe_base = safe_read.join("base.docx");
        let safe_ours = safe_read.join("ours.docx");
        let safe_theirs = safe_read.join("theirs.docx");
        let outside_doc = outside.join("secret.docx");
        std::fs::write(&safe_base, &blank_bytes).unwrap();
        std::fs::write(&safe_ours, &blank_bytes).unwrap();
        std::fs::write(&safe_theirs, &blank_bytes).unwrap();
        std::fs::write(&outside_doc, &blank_bytes).unwrap();

        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox: crate::PathSandbox::confined(vec![safe_read], vec![safe_write]),
            ..SessionConfig::default()
        })
        .unwrap();

        for (slot_id, _) in new_slots {
            let modern = slot_state(&session, slot_id);
            execute_slot(&mut session, "view.chrome_mode", Some(json!("classic"))).unwrap();
            let classic = slot_state(&session, slot_id);
            assert_eq!(modern, classic, "parity mismatch for `{slot_id}`");
            execute_slot(&mut session, "view.chrome_mode", Some(json!("modern"))).unwrap();
        }

        let err_read = session
            .execute_command(crate::commands::CommandRequest::new(
                rocx_contracts::CommandId::new("compare.merge3Way").unwrap(),
                json!({
                    "basePath": outside_doc.to_string_lossy(),
                    "oursPath": safe_ours.to_string_lossy(),
                    "theirsPath": safe_theirs.to_string_lossy(),
                }),
            ))
            .expect_err("out-of-sandbox read path must fail");
        assert!(matches!(err_read, CommandError::SandboxViolation(_)));

        let err_merge_write = session
            .execute_command(crate::commands::CommandRequest::new(
                rocx_contracts::CommandId::new("compare.merge3Way").unwrap(),
                json!({
                    "basePath": safe_base.to_string_lossy(),
                    "oursPath": safe_ours.to_string_lossy(),
                    "theirsPath": safe_theirs.to_string_lossy(),
                    "outputPath": outside.join("escaped.docx").to_string_lossy(),
                }),
            ))
            .expect_err("out-of-sandbox merge outputPath must fail");
        assert!(matches!(err_merge_write, CommandError::SandboxViolation(_)));

        let err_redact_write = session
            .execute_command(crate::commands::CommandRequest::new(
                rocx_contracts::CommandId::new("redact.exportFlattenedPdf").unwrap(),
                json!({
                    "outputPath": outside.join("escaped.pdf").to_string_lossy(),
                }),
            ))
            .expect_err("out-of-sandbox redaction outputPath must fail");
        assert!(matches!(
            err_redact_write,
            CommandError::SandboxViolation(_)
        ));
    }

    #[test]
    fn editor_mode_slot_resolves_and_executes_roundtrip() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let desc = slot_descriptor("view.editorMode").expect("view.editorMode registered");
        assert_eq!(desc.shape, super::SlotShape::Dropdown);
        assert_eq!(desc.command, Some("view.setEditorMode"));
        assert!(slot_state(&session, "view.editorMode").enabled);

        execute_slot(&mut session, "view.editorMode", Some(json!("viewing"))).unwrap();
        assert_eq!(session.editor_mode(), rocx_contracts::EditorMode::Viewing);

        execute_slot(
            &mut session,
            "view.editorMode",
            Some(json!({ "mode": "reviewing" })),
        )
        .unwrap();
        assert_eq!(session.editor_mode(), rocx_contracts::EditorMode::Reviewing);

        execute_slot(&mut session, "view.editorMode", Some(json!("editing"))).unwrap();
        assert_eq!(session.editor_mode(), rocx_contracts::EditorMode::Editing);

        let missing = execute_slot(&mut session, "view.editorMode", None).unwrap_err();
        assert!(matches!(missing, CommandError::BadRequest(_)));
    }

    #[test]
    fn issue11_export_submenu_has_separator_and_export_multi_slot_enabled() {
        let desc = slot_descriptor("file.exportMulti").expect("file.exportMulti descriptor");
        assert_eq!(desc.dispatch, SlotDispatchKind::Dialog);
        let file_menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "file")
            .expect("classic file menu");
        let export_items = file_menu
            .items
            .iter()
            .find_map(|item| match item {
                ClassicMenuItem::Submenu { label_key, items } if *label_key == "toolbar.export" => {
                    Some(*items)
                }
                _ => None,
            })
            .expect("toolbar.export submenu");
        let len = export_items.len();
        assert!(len >= 3);
        assert!(matches!(export_items[len - 2], ClassicMenuItem::Separator));
        assert!(matches!(
            export_items[len - 1],
            ClassicMenuItem::Slot("file.exportMulti")
        ));

        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
        let st = slot_state(&session, "file.exportMulti");
        assert!(st.enabled, "file.exportMulti must be enabled");
    }

    #[test]
    fn file_exit_slot_is_registered_and_placed_at_end_of_file_menus() {
        let desc = slot_descriptor("file.exit").expect("file.exit descriptor");
        assert_eq!(desc.label_key, "file.exit");
        assert_eq!(desc.shape, super::SlotShape::Icon);
        assert_eq!(desc.command_id(), None);

        let file_tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == "file")
            .expect("ribbon file tab");
        assert!(
            file_tab
                .groups
                .iter()
                .flat_map(|g| g.slots.iter())
                .any(|&s| s == "file.exit")
        );

        let file_menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "file")
            .expect("classic file menu");
        let len = file_menu.items.len();
        assert!(len >= 2);
        assert!(matches!(
            file_menu.items[len - 2],
            ClassicMenuItem::Separator
        ));
        assert!(matches!(
            file_menu.items[len - 1],
            ClassicMenuItem::Slot("file.exit")
        ));

        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
        let st = slot_state(&session, "file.exit");
        assert!(!st.enabled);
        assert_eq!(st.reason_key, Some("disabledReason.notWired"));
    }

    #[test]
    fn tools_font_viewer_slot_is_registered_in_tools_menu_and_ribbon() {
        let desc = slot_descriptor("tools.fontViewer").expect("tools.fontViewer descriptor");
        assert_eq!(desc.dispatch, SlotDispatchKind::Dialog);
        assert_eq!(desc.label_key, "tools.fontViewer");
        assert_eq!(desc.shape, super::SlotShape::Icon);
        assert_eq!(desc.command_id(), None);

        let review_tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == "review")
            .expect("ribbon review tab");
        assert!(
            review_tab
                .groups
                .iter()
                .flat_map(|g| g.slots.iter())
                .any(|&s| s == "tools.fontViewer")
        );

        let tools_menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "tools")
            .expect("classic tools menu");
        assert!(
            tools_menu
                .items
                .iter()
                .any(|item| matches!(item, ClassicMenuItem::Slot("tools.fontViewer")))
        );
    }

    #[test]
    fn help_menu_registers_online_help_how_to_and_about_slots() {
        for (id, key) in [
            ("help.onlineHelp", "help.onlineHelp"),
            ("help.howTo", "help.howTo"),
            ("help.checkForUpdates", "help.checkForUpdates"),
        ] {
            let desc = slot_descriptor(id).expect("help slot descriptor");
            assert_eq!(desc.dispatch, SlotDispatchKind::Command);
            assert_eq!(desc.shape, super::SlotShape::Icon);
            assert_eq!(desc.label_key, key);
            assert_eq!(desc.command_id(), None);
        }

        let help_menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "help")
            .expect("classic help menu");
        assert!(matches!(
            help_menu.items,
            [
                ClassicMenuItem::Slot("help.onlineHelp"),
                ClassicMenuItem::Slot("help.howTo"),
                ClassicMenuItem::Separator,
                ClassicMenuItem::Slot("help.checkForUpdates"),
                ClassicMenuItem::Slot("help.about"),
            ]
        ));
    }

    #[test]
    fn classic_menus_place_master_manage_sources_and_content_controls_without_duplicates() {
        let menu_by_id = |id: &str| {
            CLASSIC_MENUS
                .iter()
                .find(|m| m.id == id)
                .unwrap_or_else(|| panic!("missing classic menu `{id}`"))
        };
        let collect_all_slots = |items: &[ClassicMenuItem]| -> Vec<&'static str> {
            let mut slots = Vec::new();
            let mut labels = Vec::new();
            collect_menu_slots_and_labels(items, &mut slots, &mut labels);
            slots
        };
        let top_level_slots = |items: &[ClassicMenuItem]| -> Vec<&'static str> {
            items
                .iter()
                .filter_map(|item| match item {
                    ClassicMenuItem::Slot(id) => Some(*id),
                    _ => None,
                })
                .collect()
        };

        let view_slots = collect_all_slots(menu_by_id("view").items);
        assert!(
            !view_slots.contains(&"master.manage"),
            "Classic `view` menu must not contain `master.manage`"
        );

        let insert_menu = menu_by_id("insert");
        let insert_top_slots = top_level_slots(insert_menu.items);
        for excluded in [
            "master.manage",
            "bibliography.manageSources",
            "insert.contentControl",
        ] {
            assert!(
                !insert_top_slots.contains(&excluded),
                "Classic `insert` top-level menu must not contain `{excluded}`"
            );
        }

        let insert_all_slots = collect_all_slots(insert_menu.items);
        assert!(
            !insert_all_slots.contains(&"master.manage"),
            "Classic `insert` menu must not contain `master.manage`"
        );
        assert!(
            !insert_all_slots.contains(&"bibliography.manageSources"),
            "Classic `insert` menu must not contain `bibliography.manageSources`"
        );

        let forms_submenu = insert_menu
            .items
            .iter()
            .find_map(|item| match *item {
                ClassicMenuItem::Submenu {
                    label_key: "forms.group",
                    items,
                } => Some(items),
                _ => None,
            })
            .expect("Classic `insert` menu must contain `forms.group` submenu");
        let forms_slots = collect_all_slots(forms_submenu);
        assert!(
            forms_slots.contains(&"insert.contentControl"),
            "Classic `insert -> forms.group` submenu must contain `insert.contentControl`"
        );

        let tools_slots = collect_all_slots(menu_by_id("tools").items);
        assert!(
            tools_slots.contains(&"master.manage"),
            "Classic `tools` menu must contain `master.manage`"
        );
        assert!(
            tools_slots.contains(&"master.convertToMaster"),
            "Classic `tools` menu must contain `master.convertToMaster`"
        );
        assert!(
            tools_slots.contains(&"bibliography.manageSources"),
            "Classic `tools` menu must contain `bibliography.manageSources`"
        );
    }

    #[test]
    fn master_document_slots_are_registered_localized_and_dispatch_cleanly() {
        let master_slots = [
            "master.convertToMaster",
            "master.showDocument",
            "master.expandCollapse",
            "master.createSubDocument",
            "master.insertSubDocument",
            "master.unlinkSubDocument",
            "master.mergeSubDocuments",
            "master.splitSubDocument",
            "master.toggleLock",
            "master.applyTemplateToAll",
        ];
        for id in master_slots {
            let desc = slot_descriptor(id)
                .unwrap_or_else(|| panic!("missing master slot `{id}` in SLOT_REGISTRY"));
            assert!(desc.command.is_some(), "slot `{id}` must wire to a command");
            for locale in Locale::ALL {
                let text = catalog(locale).get(desc.label_key).unwrap_or_else(|| {
                    panic!(
                        "missing i18n key `{}` for `{id}` in {}",
                        desc.label_key,
                        locale.bcp47_tag()
                    )
                });
                assert!(!text.trim().is_empty());
            }
        }

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(slot_state(&session, "master.convertToMaster").enabled);
        assert!(slot_state(&session, "master.showDocument").enabled);
        assert!(!slot_state(&session, "master.showDocument").active);
        assert!(!slot_state(&session, "master.expandCollapse").enabled);
        assert!(slot_state(&session, "master.createSubDocument").enabled);
        assert!(slot_state(&session, "master.insertSubDocument").enabled);
        assert!(!slot_state(&session, "master.unlinkSubDocument").enabled);
        assert!(!slot_state(&session, "master.mergeSubDocuments").enabled);
        assert!(!slot_state(&session, "master.splitSubDocument").enabled);
        assert!(!slot_state(&session, "master.toggleLock").enabled);
        assert!(!slot_state(&session, "master.applyTemplateToAll").enabled);

        // Even in viewing/read-only mode, convertToMaster remains enabled.
        session.set_viewing_mode(true);
        assert!(slot_state(&session, "master.convertToMaster").enabled);
        session.set_viewing_mode(false);

        // When document already has a subdocument, convertToMaster is disabled with alreadyMasterDocument.
        let root = std::env::temp_dir().join(format!("rocx_slot_master_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let sub_path = root.join("sub.docx");
        let sub_pkg = EditorSession::new_blank(SessionConfig::default())
            .unwrap()
            .package()
            .clone();
        std::fs::write(&sub_path, sub_pkg.to_bytes().unwrap()).unwrap();
        session
            .execute_command(crate::CommandRequest::new(
                rocx_contracts::CommandId::new("master.insertSubDocument").unwrap(),
                serde_json::json!({ "targetPath": sub_path.to_string_lossy() }),
            ))
            .unwrap();
        let converted_state = slot_state(&session, "master.convertToMaster");
        assert!(!converted_state.enabled);
        assert_eq!(
            converted_state.reason_key,
            Some("disabledReason.alreadyMasterDocument")
        );
        assert!(slot_state(&session, "master.applyTemplateToAll").enabled);
        session.set_viewing_mode(true);
        assert!(!slot_state(&session, "master.applyTemplateToAll").enabled);
        session.set_viewing_mode(false);
        let sync_outcome = execute_slot(&mut session, "master.applyTemplateToAll", None).unwrap();
        assert_eq!(sync_outcome.data["masterUpdated"], serde_json::json!(false));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn format_ruby_and_emphasis_mark_slots_execute_and_report_state() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(slot_state(&session, "format.emphasisMark").enabled);
        assert!(slot_state(&session, "format.ruby").enabled);

        session
            .execute_command(crate::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.insertText").unwrap(),
                serde_json::json!({ "text": "東京" }),
            ))
            .unwrap();
        let pid = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part().part_id.clone();
        session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: pid,
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id,
                        paragraph_id: pid,
                        utf16_offset: 2,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        let em_out = execute_slot(
            &mut session,
            "format.emphasisMark",
            Some(serde_json::json!("dot")),
        )
        .expect("execute format.emphasisMark slot");
        assert_eq!(em_out.data["mark"], serde_json::json!("dot"));

        let ruby_out = execute_slot(
            &mut session,
            "format.ruby",
            Some(serde_json::json!({ "rubyText": "とうきょう" })),
        )
        .expect("execute format.ruby slot");
        assert_eq!(ruby_out.data["action"], serde_json::json!("insert"));
        let xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(xml.contains(r#"<w:em w:val="dot"/>"#));
        assert!(xml.contains("<w:ruby>"));
    }
}
