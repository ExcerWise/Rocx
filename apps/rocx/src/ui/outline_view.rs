#![forbid(unsafe_code)]

//! Word-style editable Outline View state, deterministic projection, contextual toolbar, and canvas.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, px, rgb,
};
use rocx_commands::commands::outline::{
    build_style_heading_fallbacks, resolve_paragraph_outline_level,
};
use rocx_commands::session::ExpandedSubdocState;
use rocx_commands::{EditorSession, SlotState, slot_state};
use rocx_contracts::{CommandId, NodeId};
use rocx_i18n::{Catalog, Locale, catalog};
use rocx_layout::{CompatibilityProfile, StyleCascade, ThemeCatalog};
use rocx_store::{
    MasterSubDocEntry, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, StoryScope,
    list_master_subdocs, ops::find_element_in_part, project_final_paragraph_text,
};
use serde_json::json;

use crate::ui::slot_widgets::{
    CustomUiDispatcher, MasterSubDocOpenCallback, SlotDispatcher, lucide_15_icon, parse_rgb_hex_u24,
};
use crate::ui::theme::{ChromeUiTokens, DocumentSurfaceTokens};

const FIRST_LINE_MAX_CHARS: usize = 80;
const INDENT_STEP_PX: f32 = 22.0;
const BODY_INDENT_OFFSET_PX: f32 = 198.0;

/// Persistent UI filter & collapse state for Outline View (`DocumentViewMode::Outline`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineViewState {
    /// Headings whose subordinate outline rows are collapsed (`+` twisty).
    pub collapsed_headings: BTreeSet<NodeId>,
    /// Optional maximum heading level (`1..=9`) to display; `None` shows all headings & body text.
    pub show_level: Option<u8>,
    /// When `true`, truncates multi-line or long paragraph previews to their first line without mutating XML.
    pub show_first_line_only: bool,
    /// When `true`, renders heading/body font size, bold, italic, and color styling.
    pub show_text_formatting: bool,
    /// When `true`, renders the Word-style Master Document action strip in the Outline toolbar.
    pub show_master_document_tools: bool,
    /// Relationship IDs (`r:id`) of subdocuments currently selected in Outline View (for Merge / Unlink / Lock).
    pub selected_subdoc_rel_ids: BTreeSet<String>,
    /// Anchor `r:id` from the most recent subdocument click (used for Shift+click range selection).
    pub last_selected_subdoc_rel_id: Option<String>,
}

impl Default for OutlineViewState {
    fn default() -> Self {
        Self {
            collapsed_headings: BTreeSet::new(),
            show_level: None,
            show_first_line_only: false,
            show_text_formatting: true,
            show_master_document_tools: false,
            selected_subdoc_rel_ids: BTreeSet::new(),
            last_selected_subdoc_rel_id: None,
        }
    }
}

impl OutlineViewState {
    /// Toggles collapsed state for `heading_id`.
    pub fn toggle_collapsed(&mut self, heading_id: NodeId) {
        if !self.collapsed_headings.insert(heading_id) {
            self.collapsed_headings.remove(&heading_id);
        }
    }

    /// Expands `heading_id` if collapsed.
    pub fn expand_heading(&mut self, heading_id: NodeId) {
        self.collapsed_headings.remove(&heading_id);
    }

    /// Collapses `heading_id`.
    pub fn collapse_heading(&mut self, heading_id: NodeId) {
        self.collapsed_headings.insert(heading_id);
    }

    /// Sets `show_level` (`Some(1..=9)` or `None` for all levels).
    pub fn set_show_level(&mut self, level: Option<u8>) {
        self.show_level = level.map(|lvl| lvl.clamp(1, 9));
    }

    /// Toggles visibility of the Master Document action strip in the Outline toolbar.
    pub fn toggle_master_document_tools(&mut self) {
        self.show_master_document_tools = !self.show_master_document_tools;
    }

    /// Selects or multi-selects `rel_id` across `ordered_rel_ids` with optional Ctrl/Shift modifiers.
    pub fn select_subdoc(
        &mut self,
        rel_id: &str,
        multi: bool,
        shift: bool,
        ordered_rel_ids: &[String],
    ) {
        if rel_id.is_empty() {
            return;
        }
        if shift && let Some(target_idx) = ordered_rel_ids.iter().position(|r| r == rel_id) {
            let anchor_idx = self
                .last_selected_subdoc_rel_id
                .as_deref()
                .and_then(|anchor| ordered_rel_ids.iter().position(|r| r == anchor))
                .unwrap_or(target_idx);
            if !multi {
                self.selected_subdoc_rel_ids.clear();
            }
            let (lo, hi) = if anchor_idx <= target_idx {
                (anchor_idx, target_idx)
            } else {
                (target_idx, anchor_idx)
            };
            for rid in &ordered_rel_ids[lo..=hi] {
                self.selected_subdoc_rel_ids.insert(rid.clone());
            }
            if self.last_selected_subdoc_rel_id.is_none() {
                self.last_selected_subdoc_rel_id = Some(rel_id.to_owned());
            }
            return;
        }
        if multi {
            if !self.selected_subdoc_rel_ids.insert(rel_id.to_owned()) {
                self.selected_subdoc_rel_ids.remove(rel_id);
            }
            self.last_selected_subdoc_rel_id = if self.selected_subdoc_rel_ids.contains(rel_id) {
                Some(rel_id.to_owned())
            } else {
                self.selected_subdoc_rel_ids.iter().next().cloned()
            };
            return;
        }
        self.selected_subdoc_rel_ids.clear();
        self.selected_subdoc_rel_ids.insert(rel_id.to_owned());
        self.last_selected_subdoc_rel_id = Some(rel_id.to_owned());
    }

    /// Clears document-specific collapsed `NodeId`s and subdocument selections when switching documents.
    pub fn clear_collapsed(&mut self) {
        self.collapsed_headings.clear();
        self.selected_subdoc_rel_ids.clear();
        self.last_selected_subdoc_rel_id = None;
    }
}

/// One visible projected row in Outline View.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineRow {
    /// Target block or paragraph [`NodeId`] (`<w:p>` or `<w:tbl>`).
    pub node_id: NodeId,
    /// Direct child index inside `<w:body>`.
    pub body_child_index: usize,
    /// `Some(1..=9)` for outline headings, `None` for body text or tables.
    pub level: Option<u8>,
    /// Display text (first-line truncated when `show_first_line_only` is active).
    pub text: String,
    /// Un-truncated projected text of the block.
    pub full_text: String,
    /// Resolved paragraph style ID (`w:pStyle/@w:val`), if any.
    pub style_id: Option<String>,
    /// `true` when subordinate heading/body rows immediately follow this heading.
    pub has_children: bool,
    /// `true` when this heading's `node_id` is in `collapsed_headings`.
    pub is_collapsed: bool,
    /// `true` when `show_first_line_only` truncated `full_text` into `text`.
    pub is_truncated: bool,
    /// `true` when this row represents a `<w:tbl>` block rather than an editable `<w:p>`.
    pub is_table: bool,
    /// Linked external subdocument path when this row is a `<w:subDoc>` chapter card.
    pub subdoc_target: Option<String>,
    /// Linked external subdocument `r:id` when this row is a `<w:subDoc>` chapter card.
    pub subdoc_rel_id: Option<String>,
    /// Resolved bold formatting for `show_text_formatting`.
    pub bold: bool,
    /// Resolved italic formatting for `show_text_formatting`.
    pub italic: bool,
    /// Resolved font size in half-points (`w:sz`), if any.
    pub font_size_half_pt: Option<u32>,
    /// Resolved text hex color (`RRGGBB`), if any.
    pub color_hex: Option<String>,
}

struct RawOutlineEntry {
    node_id: NodeId,
    body_child_index: usize,
    level: Option<u8>,
    full_text: String,
    style_id: Option<String>,
    is_table: bool,
    subdoc_target: Option<String>,
    subdoc_rel_id: Option<String>,
    bold: bool,
    italic: bool,
    font_size_half_pt: Option<u32>,
    color_hex: Option<String>,
}

mod outline_master_toolbar;
pub use self::outline_master_toolbar::{
    build_outline_rows, build_outline_rows_localized, compute_outline_master_toolbar_caps,
    compute_utf16_text_diff, first_line_display, resolve_selected_outline_row_id,
};
use self::outline_master_toolbar::{outline_slot_btn, render_show_level_dropdown};

mod outline_toolbar;
pub use self::outline_toolbar::render_outline_workspace;

struct OutlineCollectCtx<'a> {
    cascade: &'a StyleCascade,
    fallbacks: &'a BTreeMap<String, u8>,
    subdocs: &'a BTreeMap<NodeId, MasterSubDocEntry>,
    cat: &'a Catalog,
}

/// Callback toggling a heading's collapse state by `NodeId`.
pub type OutlineNodeDispatcher = Rc<dyn Fn(NodeId, &mut Window, &mut App)>;
/// Callback selecting an outline row (`NodeId`) into `EditorSession`.
pub type OutlineSelectRowDispatcher = Rc<dyn Fn(NodeId, &mut Window, &mut App)>;
/// Callback changing `show_level` (`None` = All, `Some(1..=9)`).
pub type OutlineLevelDispatcher = Rc<dyn Fn(Option<u8>, &mut Window, &mut App)>;
/// Callback selecting a subdocument (`rel_id`, `multi`, `shift`).
pub type OutlineSubdocSelectDispatcher = Rc<dyn Fn(String, bool, bool, &mut Window, &mut App)>;

/// Live slot capabilities and row data driving [`render_outline_workspace`].
pub struct OutlineWorkspaceProps<'a> {
    pub session: &'a EditorSession,
    pub state: &'a OutlineViewState,
    pub rows: &'a [OutlineRow],
    pub selected_node_id: Option<NodeId>,
    pub can_edit_inline: bool,
    pub inline_input: Option<&'a Entity<InputState>>,
    pub tokens: ChromeUiTokens,
    pub on_slot: SlotDispatcher,
    pub on_toggle_collapse: OutlineNodeDispatcher,
    pub on_expand_selected: CustomUiDispatcher,
    pub on_collapse_selected: CustomUiDispatcher,
    pub on_select_row: OutlineSelectRowDispatcher,
    pub on_set_show_level: OutlineLevelDispatcher,
    pub on_toggle_first_line_only: CustomUiDispatcher,
    pub on_toggle_text_formatting: CustomUiDispatcher,
    pub on_close_outline: CustomUiDispatcher,
    pub on_select_subdoc: OutlineSubdocSelectDispatcher,
    pub on_open_subdoc: MasterSubDocOpenCallback,
}

/// Computed Master Document toolbar capabilities for Outline View.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutlineMasterToolbarCaps {
    pub expanded: bool,
    pub can_expand_collapse: bool,
    pub can_create: bool,
    pub create_start_block_id: Option<NodeId>,
    pub can_insert: bool,
    pub insert_after_block_id: Option<NodeId>,
    pub can_unlink: bool,
    pub unlink_rel_id: Option<String>,
    pub can_merge: bool,
    pub merge_rel_ids: Vec<String>,
    pub can_split: bool,
    pub split_node_id: Option<NodeId>,
    pub can_toggle_lock: bool,
    pub active_rel_id: Option<String>,
    pub active_locked: bool,
}

#[cfg(test)]
mod tests;
