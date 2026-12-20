//! Text editing, paragraph splitting, navigation, undo/redo, format painter, and IME commands.

use std::collections::BTreeMap;

use rocx_contracts::{MarkupFilter, MarkupViewMode, NodeId};
use rocx_layout::{BlockBox, CaretPosition, caret_at};
use rocx_review::TrackedAuthoringEngine;
use rocx_store::{
    ACCEPTED_PARAGRAPH_PROPERTIES, ACCEPTED_RUN_PROPERTIES, NodeKind, OoxmlElement, OoxmlProperty,
    SelectionMark, StoreRejection, StoryScope, TransactionOptions, TreeDocOp, TreePackageStore,
    XmlNamespace, get_style, is_valid_xml_text, ops::find_element_in_part,
    project_final_paragraph_text,
};
use serde_json::{Value, json};
use unicode_segmentation::UnicodeSegmentation;

use super::formatting::{build_cascade, is_xml_safe, resolve_para_with_cascade};
use super::query::collect_document_object_inventory;
use super::{
    RegisteredCommand, check_paragraphs_unprotected, check_selection_editable,
    collect_story_paragraphs, enabled_state, ensure_selection_editable, localized_disabled,
    localized_reason, obj_or_empty, opt_bool, opt_node_id, opt_str, opt_u32, opt_u64, register_cmd,
    reject_unknown_keys, req_node_id, req_str, story_part, story_part_and_id, u32_to_usize,
    usize_to_u32,
};
use crate::clipboard::{PasteMode, export_range_selection, insert_clip_blocks_at};
use crate::error::CommandError;
use crate::markup_map::ParagraphOffsetMap;
use crate::selection::{CaretDirection, CaretMoveUnit, DocumentSelection, OrderedSelection};
use crate::session::{
    EditorSession, FormatPainterState, TrackedDeleteView, delete_non_collapsed_in_store,
};

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "edit.insertText",
        true,
        false,
        can_edit_selection,
        exec_insert_text,
    );
    register_cmd(
        entries,
        "insert.symbol",
        true,
        false,
        can_edit_selection,
        exec_insert_symbol,
    );
    register_cmd(
        entries,
        "nav.goTo",
        false,
        false,
        can_select_all,
        exec_nav_go_to,
    );
    register_cmd(
        entries,
        "edit.deleteBackward",
        true,
        false,
        can_edit_selection,
        exec_delete_backward,
    );
    register_cmd(
        entries,
        "edit.deleteForward",
        true,
        false,
        can_edit_selection,
        exec_delete_forward,
    );
    register_cmd(
        entries,
        "edit.splitParagraph",
        true,
        false,
        can_edit_selection,
        exec_split_paragraph,
    );
    register_cmd(
        entries,
        "edit.insertTab",
        true,
        true,
        can_edit_selection,
        exec_insert_tab,
    );
    register_cmd(
        entries,
        "edit.insertHardBreak",
        true,
        true,
        can_edit_selection,
        exec_insert_hard_break,
    );
    register_cmd(
        entries,
        "edit.insertPageBreak",
        true,
        true,
        can_edit_selection,
        exec_insert_page_break,
    );
    register_cmd(
        entries,
        "edit.selectAll",
        false,
        false,
        can_select_all,
        exec_select_all,
    );
    register_cmd(
        entries,
        "edit.moveCaret",
        false,
        false,
        can_select_all,
        exec_move_caret,
    );
    register_cmd(
        entries,
        "edit.moveRange",
        true,
        true,
        can_edit_selection,
        exec_move_range,
    );
    register_cmd(entries, "edit.undo", true, false, can_undo, exec_undo);
    register_cmd(entries, "edit.redo", true, false, can_redo, exec_redo);
    register_cmd(
        entries,
        "edit.formatPainterToggle",
        false,
        false,
        can_format_painter_toggle,
        exec_format_painter_toggle,
    );
    register_cmd(
        entries,
        "edit.formatPainterApply",
        true,
        true,
        can_format_painter_apply,
        exec_format_painter_apply,
    );
    register_cmd(
        entries,
        "ime.start",
        true,
        false,
        can_edit_selection,
        exec_ime_start,
    );
    register_cmd(
        entries,
        "ime.update",
        true,
        false,
        can_ime_active,
        exec_ime_update,
    );
    register_cmd(
        entries,
        "ime.commit",
        true,
        false,
        can_ime_active,
        exec_ime_commit,
    );
    register_cmd(
        entries,
        "ime.cancel",
        false,
        false,
        can_ime_active,
        exec_ime_cancel,
    );
}

mod text_optional_props;
use self::text_optional_props::{
    can_edit_selection, can_format_painter_apply, can_format_painter_toggle, can_ime_active,
    can_redo, can_select_all, can_undo, exec_delete_backward, exec_delete_forward,
    exec_insert_hard_break, exec_insert_page_break, exec_insert_tab, exec_insert_text,
    exec_split_paragraph, insert_text_with_optional_props,
};
pub(crate) use text_optional_props::postal_insertion;

mod move_range;
pub(crate) use self::move_range::extract_d8_from_rpr;
use self::move_range::{
    adjacent_sibling_paragraph, exec_format_painter_apply, exec_format_painter_toggle,
    exec_ime_cancel, exec_ime_commit, exec_ime_start, exec_ime_update, exec_move_caret,
    exec_move_range, exec_redo, exec_select_all, exec_undo, find_created_in_store,
    find_paragraph_after_in_store, next_boundary_utf16, parse_delete_unit_word,
    prev_boundary_utf16,
};

mod goto;
use self::goto::{exec_insert_symbol, exec_nav_go_to};
#[cfg(test)]
use self::goto::{parse_symbol_codepoint, step_relative_index};

struct MoveRangeParams {
    source_start: CaretPosition,
    source_end: CaretPosition,
    target: CaretPosition,
    copy: bool,
}

struct MoveRangeGeometry {
    source_ordered: OrderedSelection,
    adj_target: (NodeId, usize),
}

enum GoToSelector {
    Absolute(usize),
    Relative(isize),
    Name(String),
}

#[cfg(test)]
mod tests;
