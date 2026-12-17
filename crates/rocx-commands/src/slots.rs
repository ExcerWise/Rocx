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

mod header_footer_contextual;
use self::header_footer_contextual::{
    active_selection_subdoc_info, equation_remove_params, header_footer_contextual_params,
    require_scalar_or_object, slot, wrap_scalar_or_object,
};
pub use self::header_footer_contextual::{
    context_is_active, execute_slot, sanitize_qat_slots, selected_drawing_is_barcode,
    selected_drawing_is_embedded_object, selected_drawing_is_media_or_ole,
    selected_drawing_is_shape, selected_drawing_is_smartart, slot_descriptor, slot_state,
};

mod params;
use self::params::build_slot_params;
#[cfg(test)]
use self::params::find_picture_xfrm;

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

mod quick_access;
pub use self::quick_access::{DEFAULT_QAT_SLOTS, QAT_CUSTOMIZABLE_SLOTS};

mod registry;
pub use self::registry::SLOT_REGISTRY;

mod ribbon_tabs;
pub use self::ribbon_tabs::RIBBON_TABS;

mod classic;
pub use self::classic::{CLASSIC_MENUS, CLASSIC_TOOLBARS};

const ROTATE_STEP_60K: i64 = 5_400_000;
const FULL_CIRCLE_60K: i64 = 21_600_000;

#[cfg(test)]
mod tests;
