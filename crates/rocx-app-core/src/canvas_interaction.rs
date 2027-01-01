#![forbid(unsafe_code)]

//! Pure headless interaction helpers for the document canvas: multi-story hit-testing,
//! double/triple-click selection, sanitized hyperlinks, drawing handle geometry/commands,
//! and right-click context-menu snapshots.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rocx_commands::{
    CaretDirection, CaretMoveUnit, CommandError, CommandRequest, DEFAULT_ZOOM, DocumentSelection,
    EditorSession, MAX_ZOOM, MIN_ZOOM, OrderedSelection,
};
use rocx_contracts::{
    CommandId, DocumentViewMode, MarkupFilter, MarkupViewMode, NodeId, PartId,
    sanitize_hyperlink_url,
};
use rocx_layout::{
    BlockBox, CaretPosition, CaretRect, CropRectFraction, DocumentLayout, DrawingBox, HitTestScope,
    InlineSpacerBox, InlineSpacerKind, PageLayout, ParagraphBox, SdtControlBox, caret_at, hit_test,
};
use rocx_review::{CommentService, CommentThread, RevisionInventory};
use rocx_store::{
    ContentControlLock, DocumentProtectionEdit, HeaderFooterKind, HeaderFooterType, NodeKind,
    NoteKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartIndex, REL_TYPE_ENDNOTES,
    REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, SectionHeaderFooterSummary, StoryScope,
    XmlNamespace, inline_sdt_at_utf16, is_paragraph_forms_protected,
    list_document_content_controls, ops::find_element_in_part, read_document_protection,
    read_section_hf_state, read_tracking_settings,
};
use serde_json::json;

use crate::ime::DocumentImeController;
use crate::limits::MAX_DIALOG_SUGGESTIONS;

const EMU_PER_POINT: f64 = 12_700.0;
const MIN_DRAWING_EXTENT_PT: f64 = 8.0;
const MAX_INLINE_WALK_DEPTH: usize = 128;

/// Laid-out drawing hit target including its owning OPC part for story switching.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawingHit {
    pub drawing_id: NodeId,
    pub part_id: PartId,
    pub rect: kurbo::Rect,
    pub is_floating: bool,
}

/// Laid-out OMML equation hit target including its owning OPC part.
#[derive(Debug, Clone, PartialEq)]
pub struct EquationHit {
    pub equation_id: NodeId,
    pub part_id: PartId,
    pub rect: kurbo::Rect,
}

/// Laid-out master-document subdocument placeholder hit target (`BlockBox::SubDocument`).
#[derive(Debug, Clone, PartialEq)]
pub struct SubDocumentHit {
    pub node_id: NodeId,
    pub part_id: PartId,
    pub rel_id: String,
    pub target_path: String,
    pub rect: kurbo::Rect,
    pub locked: bool,
}

/// Safe resolved hyperlink target opened explicitly on `Ctrl/Cmd + Click`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafeClickLink {
    /// Sanitized `http://`, `https://`, or `mailto:` URL.
    ExternalUrl(String),
    /// Internal `<w:bookmarkStart>` name without leading `#`.
    InternalBookmark(String),
}

/// Drawing overlay interaction handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawingHandleKind {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
    Rotate,
    CropTopLeft,
    CropTop,
    CropTopRight,
    CropRight,
    CropBottomRight,
    CropBottom,
    CropBottomLeft,
    CropLeft,
    Anchor,
}

impl DrawingHandleKind {
    /// Returns `true` when this handle adjusts `<a:srcRect>` crop margins.
    #[must_use]
    pub const fn is_crop_handle(self) -> bool {
        matches!(
            self,
            Self::CropTopLeft
                | Self::CropTop
                | Self::CropTopRight
                | Self::CropRight
                | Self::CropBottomRight
                | Self::CropBottom
                | Self::CropBottomLeft
                | Self::CropLeft
        )
    }

    /// Returns `true` when this handle resizes the drawing bounding box.
    #[must_use]
    pub const fn is_resize_handle(self) -> bool {
        matches!(
            self,
            Self::TopLeft
                | Self::TopCenter
                | Self::TopRight
                | Self::MiddleLeft
                | Self::MiddleRight
                | Self::BottomLeft
                | Self::BottomCenter
                | Self::BottomRight
        )
    }

    /// Returns the platform-agnostic pointer cursor role for this drawing handle.
    #[must_use]
    pub const fn cursor_kind(self) -> HandleCursorKind {
        match self {
            Self::TopLeft | Self::BottomRight | Self::CropTopLeft | Self::CropBottomRight => {
                HandleCursorKind::ResizeUpLeftDownRight
            }
            Self::TopRight | Self::BottomLeft | Self::CropTopRight | Self::CropBottomLeft => {
                HandleCursorKind::ResizeUpRightDownLeft
            }
            Self::TopCenter | Self::BottomCenter | Self::CropTop | Self::CropBottom => {
                HandleCursorKind::ResizeUpDown
            }
            Self::MiddleLeft | Self::MiddleRight | Self::CropLeft | Self::CropRight => {
                HandleCursorKind::ResizeLeftRight
            }
            Self::Rotate | Self::Anchor => HandleCursorKind::PointingHand,
        }
    }

    /// Returns the pointer cursor role rotated to match `rotation_deg` for resize/crop handles.
    #[must_use]
    pub fn cursor_kind_rotated(self, rotation_deg: f64) -> HandleCursorKind {
        let base_deg = match self {
            Self::MiddleLeft | Self::MiddleRight | Self::CropLeft | Self::CropRight => 0.0,
            Self::TopLeft | Self::BottomRight | Self::CropTopLeft | Self::CropBottomRight => 45.0,
            Self::TopCenter | Self::BottomCenter | Self::CropTop | Self::CropBottom => 90.0,
            Self::TopRight | Self::BottomLeft | Self::CropTopRight | Self::CropBottomLeft => 135.0,
            Self::Rotate | Self::Anchor => return HandleCursorKind::PointingHand,
        };
        if !rotation_deg.is_finite() {
            return self.cursor_kind();
        }
        let norm = normalize_rotation_deg(base_deg + rotation_deg).rem_euclid(180.0);
        if !(22.5..157.5).contains(&norm) {
            HandleCursorKind::ResizeLeftRight
        } else if norm < 67.5 {
            HandleCursorKind::ResizeUpLeftDownRight
        } else if norm < 112.5 {
            HandleCursorKind::ResizeUpDown
        } else {
            HandleCursorKind::ResizeUpRightDownLeft
        }
    }
}

/// Platform-agnostic pointer cursor role for a drawing overlay handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandleCursorKind {
    ResizeUpLeftDownRight,
    ResizeUpRightDownLeft,
    ResizeUpDown,
    ResizeLeftRight,
    PointingHand,
}

mod hf_pill;

pub use self::hf_pill::{
    compute_header_footer_pill_rects, execute_header_footer_pill_action,
    extend_selection_during_drag, handle_header_footer_double_click,
    hit_test_and_select_at_page_point, hit_test_header_footer_pill, hit_test_scope_for_story,
    is_canvas_read_only, is_comment_authored_by_current_user,
    is_page_point_inside_active_selection, is_page_point_inside_cached_selection,
    part_id_to_story_scope, resolve_safe_click_link, selection_in_table,
    selection_supports_text_move,
};

mod inline_textbox_badges;
use self::inline_textbox_badges::select_subdocument_at_hit_with_extend;
pub use self::inline_textbox_badges::{
    click_link_at_page_point, commit_text_move_range, compute_textbox_badge_geometry,
    drawing_handle_positions, drawing_handle_positions_for_drawing,
    drawing_handle_positions_for_mode, expanded_uncropped_drawing_rect,
    extract_visible_textbox_badges, hit_test_drawing_at_page_point, hit_test_drawing_handle,
    hit_test_drawing_handle_for_drawing, hit_test_drawing_handle_for_mode,
    hit_test_equation_at_page_point, hit_test_subdocument_at_page_point, hyperlink_at_page_point,
    is_text_move_self_drop, project_text_move_target, select_drawing_at_hit,
    select_paragraph_at_page_point, select_subdocument_at_hit, select_word_at_page_point,
    selected_drawing_crop_fraction, selected_drawing_rect, selected_drawing_rotation_deg,
    selected_drawing_unrotated_rect,
};

mod commit_drawing_drag;
use self::commit_drawing_drag::leaf_utf16_len;
pub use self::commit_drawing_drag::{
    build_context_menu_snapshot, commit_drawing_drag, commit_drawing_drag_constrained,
    preview_crop_drag, preview_drawing_drag, preview_drawing_drag_constrained,
    preview_drawing_drag_snapped, snap_drawing_drag_delta, snap_drawing_drag_delta_with_origin,
    snap_point_to_grid, snap_pt_to_grid,
};

mod rotated_drawing_drag;
pub use self::rotated_drawing_drag::{
    DrawingDragCommitArgs, DrawingHandleLayoutOpts, ROTATION_SNAP_STEP_DEG,
    commit_drawing_drag_rotated, commit_drawing_rotation_drag, drawing_handle_positions_rotated,
    hit_test_drawing_handle_rotated, is_non_zero_rotation, normalize_rotation_deg,
    preview_crop_drag_rotated, preview_drawing_drag_rotated, preview_drawing_rotation_deg,
    rotate_point_around, rotate_vec, rotated_aabb_size, rotation_deg_to_60k, snap_rotation_deg,
};

mod rev_inline_elem;
use self::rev_inline_elem::{
    active_revision_node_at_selection, find_hyperlink_at_caret, find_inline_drawing_at_pt_in_page,
    hyperlink_in_blocks, is_skipped_non_rev, is_transparent_generic_inline,
    is_wml_del_or_move_from, is_wml_ins_or_move_to, pick_comment_at_range, rev_elem_author_visible,
    select_comment_span_range, slice_utf16_str, word_span_utf16_at,
};
pub use self::rev_inline_elem::{find_hyperlink_in_element_for_test, find_inline_spacer_in_page};

mod floating_crop_position;
#[cfg(test)]
use self::floating_crop_position::find_drawing_element;
pub use self::floating_crop_position::{
    active_sdt_for_session, compute_wheel_zoom, hit_test_sdt_control_at_page_point,
    is_interactive_form_control_kind, is_legacy_form_control_kind, sdt_control_center_on_page,
};
use self::floating_crop_position::{
    commit_crop_handle_drag, compute_crop_horizontal, compute_crop_vertical, drawing_is_floating,
    find_drawing_box, find_drawing_paragraph_id, find_drawing_part_id_in_page,
    find_inline_drawing_rect_in_page, first_paragraph_in_part, read_existing_drawing_crop,
    read_existing_drawing_extent_emu,
};

mod canvas_form_click;
pub use self::canvas_form_click::{
    apply_canvas_form_click, apply_inline_form_picker_choice, apply_inline_form_picker_date,
    today_iso_date, try_handle_form_tab_key,
};

/// Quick action dispatched by clicking an on-canvas Header/Footer pill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderFooterPillAction {
    EnterOrCreate {
        kind: HeaderFooterKind,
        hf_type: HeaderFooterType,
        section_index: usize,
    },
    Remove {
        kind: HeaderFooterKind,
        hf_type: HeaderFooterType,
        section_index: usize,
    },
    Close,
}

/// Geometry and action targets for one top or bottom Header/Footer canvas pill.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderFooterPill {
    pub kind: HeaderFooterKind,
    pub hf_type: HeaderFooterType,
    pub section_index: usize,
    pub label: String,
    pub pill_rect_pt: kurbo::Rect,
    pub divider_y_pt: f64,
    pub has_part: bool,
    pub has_own_part: bool,
    pub is_active: bool,
    pub primary_action: HeaderFooterPillAction,
    pub primary_rect_pt: kurbo::Rect,
    pub secondary_action: Option<HeaderFooterPillAction>,
    pub secondary_rect_pt: Option<kurbo::Rect>,
    pub remove_rect_pt: Option<kurbo::Rect>,
}

/// Precomputed Header/Footer divider and pill overlay geometry for one page in page points.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderFooterCanvasOverlay {
    pub page_index: usize,
    pub section_index: usize,
    pub in_header_footer: bool,
    pub active_hf_kind: Option<HeaderFooterKind>,
    pub content_rect_pt: kurbo::Rect,
    pub header_pill: Option<HeaderFooterPill>,
    pub footer_pill: Option<HeaderFooterPill>,
}

/// Active grammar or style rule diagnostic captured at the caret on right-click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMenuRuleDiagnostic {
    pub category: rocx_proof::ProofCategory,
    pub rule_code: String,
    pub message: String,
    pub paragraph_id: u64,
    pub utf16_start: u32,
    pub utf16_end: u32,
    pub suggestions: Vec<String>,
}

/// Active compliance rule diagnostic captured at the caret on right-click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMenuComplianceDiagnostic {
    pub paragraph_id: u64,
    pub utf16_start: u32,
    pub utf16_end: u32,
    pub pack_id: String,
    pub rule_id: String,
    pub rule_title: String,
    pub domain: rocx_contracts::ComplianceDomain,
    pub language: String,
    pub message: String,
    pub source_ref: String,
    pub occurrence_hash: u64,
    pub current_text: String,
    pub context_before: String,
    pub context_after: String,
    pub suggestions: Vec<String>,
    pub fix_action: Option<rocx_contracts::ComplianceFixAction>,
}

/// Context-menu availability snapshot captured on right-click.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CanvasContextMenuSnapshot {
    pub spelling_word: Option<String>,
    pub suggestions: Vec<String>,
    pub grammar_issue: Option<ContextMenuRuleDiagnostic>,
    pub compliance_issue: Option<ContextMenuComplianceDiagnostic>,
    pub synonym_word: Option<String>,
    pub synonyms: Vec<String>,
    pub in_table: bool,
    pub has_selection: bool,
    pub has_drawing: bool,
    pub has_hyperlink: bool,
    pub hyperlink_id: Option<NodeId>,
    pub can_undo: bool,
    pub can_redo: bool,
    /// Whether `New Comment` (`comment.create`) is currently enabled at the active caret/protection state.
    pub can_add_comment: bool,
    /// Tracked revision [`rocx_contracts::RevisionChangeId`] enclosing the active caret/selection, if any.
    pub active_revision_group_id: Option<u64>,
    /// Whether accepting `active_revision_group_id` is currently permitted.
    pub can_accept_change: bool,
    /// Whether rejecting `active_revision_group_id` is currently permitted.
    pub can_reject_change: bool,
    /// Root comment `w:id` covering the active caret/selection, if any.
    pub active_comment_id: Option<String>,
    /// Whether `active_comment_id` was authored by the current session user.
    pub active_comment_is_current_user: bool,
    /// Whether editing `active_comment_id` (`comment.edit`) is currently permitted.
    pub can_edit_comment: bool,
    /// Whether removing `active_comment_id` (`comment.delete`) is currently permitted.
    pub can_remove_comment: bool,
}

/// Non-printing canvas badge metadata for a linked or overflowing `<wps:wsp>` text box.
#[derive(Debug, Clone, PartialEq)]
pub struct TextBoxCanvasBadge {
    /// Target `<w:drawing>` identifier.
    pub drawing_id: NodeId,
    /// Zero-based page index hosting this text box.
    pub page_index: usize,
    /// Linked chain identifier (`wps:txbx/@id` or `wps:linkedTxbx/@id`), when linked.
    pub linked_txbx_id: Option<u32>,
    /// Zero-based sequence index in the linked chain, when linked.
    pub linked_txbx_seq: Option<u32>,
    /// `true` when text content overflows this text box (`DrawingBox::has_overflow`).
    pub has_overflow: bool,
    /// Optional linked-chain badge rectangle (`#N · seq`) in page points.
    pub chain_badge_rect_pt: Option<kurbo::Rect>,
    /// Optional red `+` overflow badge rectangle in page points (`Some` only when `has_overflow`).
    pub overflow_badge_rect_pt: Option<kurbo::Rect>,
}

/// Content-area grid configuration used when snapping floating drawings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawingSnapGrid {
    pub origin_pt: (f64, f64),
    pub spacing_pt: f64,
    pub enabled: bool,
    pub alt_bypass: bool,
}

struct CaretProofingCollect {
    spelling_word: Option<String>,
    suggestions: Vec<String>,
    grammar_issue: Option<ContextMenuRuleDiagnostic>,
    compliance_issue: Option<ContextMenuComplianceDiagnostic>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RevSpan {
    start: usize,
    end: usize,
    rev_node_id: Option<NodeId>,
}

struct CommentSpanWalk<'a> {
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    cursor: usize,
    open: BTreeMap<String, usize>,
    spans: Vec<(String, usize, usize)>,
    point_refs: Vec<(String, usize)>,
}

impl<'a> CommentSpanWalk<'a> {
    fn new(mode: MarkupViewMode, filter: &'a MarkupFilter, open_at_entry: &[String]) -> Self {
        let mut open = BTreeMap::new();
        for cid in open_at_entry {
            open.insert(cid.clone(), 0);
        }
        Self {
            mode,
            filter,
            cursor: 0,
            open,
            spans: Vec::new(),
            point_refs: Vec::new(),
        }
    }

    fn walk_paragraph(&mut self, para: &OoxmlElement) {
        self.walk_children(&para.children, 0, false);
        let end_u16 = self.cursor;
        let remaining = std::mem::take(&mut self.open);
        for (cid, start) in remaining {
            self.spans.push((cid, start, end_u16.max(start)));
        }
        for (cid, pos) in std::mem::take(&mut self.point_refs) {
            if !self.spans.iter().any(|(existing, _, _)| existing == &cid) {
                self.spans.push((cid, pos, pos));
            }
        }
    }

    fn walk_children(&mut self, children: &[OoxmlNode], depth: usize, allow_del: bool) {
        for child in children {
            if let Some(elem) = child.as_element() {
                self.walk_elem(elem, depth + 1, allow_del);
            }
        }
    }

    fn handle_marker(&mut self, elem: &OoxmlElement) -> bool {
        let is_start = elem.kind == NodeKind::CommentRangeStart || elem.is_wml("commentRangeStart");
        let is_end = elem.kind == NodeKind::CommentRangeEnd || elem.is_wml("commentRangeEnd");
        let is_ref = elem.kind == NodeKind::CommentReference || elem.is_wml("commentReference");
        if !(is_start || is_end || is_ref) {
            return false;
        }
        if let Some(cid) = elem.wml_attr("id") {
            if is_start {
                self.open.insert(cid.to_owned(), self.cursor);
            } else if is_end {
                if let Some(start) = self.open.remove(cid) {
                    self.spans
                        .push((cid.to_owned(), start, self.cursor.max(start)));
                }
            } else if is_ref {
                self.point_refs.push((cid.to_owned(), self.cursor));
            }
        }
        true
    }

    fn walk_elem(&mut self, elem: &OoxmlElement, depth: usize, allow_del: bool) {
        if depth > MAX_INLINE_WALK_DEPTH || elem.is_wml("txbxContent") {
            return;
        }
        if self.handle_marker(elem) || is_skipped_non_rev(elem) {
            return;
        }
        if is_wml_ins_or_move_to(elem) {
            if self.mode != MarkupViewMode::Original {
                self.walk_children(&elem.children, depth, allow_del);
            }
            return;
        }
        if is_wml_del_or_move_from(elem) {
            let visible =
                self.filter.show_insertions_deletions && rev_elem_author_visible(elem, self.filter);
            let include = match self.mode {
                MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => false,
                MarkupViewMode::Original => true,
                MarkupViewMode::AllMarkup => visible,
            };
            if include {
                self.walk_children(&elem.children, depth, true);
            }
            return;
        }
        if let Some(len) = leaf_utf16_len(elem, allow_del) {
            self.cursor = self.cursor.saturating_add(len);
            return;
        }
        if elem.kind == NodeKind::ContentControl {
            if let Some(content) =
                elem.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| {
                        c.kind == NodeKind::ContentControlContent
                            || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
                    })
            {
                self.walk_children(&content.children, depth, allow_del);
            }
            return;
        }
        if elem.kind == NodeKind::Run
            || (elem.kind == NodeKind::Generic && elem.is_wml("r"))
            || matches!(elem.kind, NodeKind::Hyperlink | NodeKind::FldSimple)
            || is_transparent_generic_inline(elem)
        {
            self.walk_children(&elem.children, depth, allow_del);
        }
    }
}

struct RevWalkState<'a> {
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    cursor: usize,
    spans: Vec<RevSpan>,
}

impl<'a> RevWalkState<'a> {
    fn new(mode: MarkupViewMode, filter: &'a MarkupFilter) -> Self {
        Self {
            mode,
            filter,
            cursor: 0,
            spans: Vec::new(),
        }
    }

    fn push_span(&mut self, utf16_len: usize, rev: Option<NodeId>) {
        if utf16_len == 0 {
            return;
        }
        let start = self.cursor;
        let end = start.saturating_add(utf16_len);
        self.cursor = end;
        if let Some(last) = self.spans.last_mut()
            && last.end == start
            && last.rev_node_id == rev
        {
            last.end = end;
        } else {
            self.spans.push(RevSpan {
                start,
                end,
                rev_node_id: rev,
            });
        }
    }
}

struct AnchorAxisPosition {
    relative_from: String,
    align: Option<String>,
    offset_emu: Option<i64>,
}

/// Zoom increment per mouse-wheel step (`5%`).
pub const WHEEL_ZOOM_STEP: f64 = 0.05;

/// Discriminator for inline form picker popovers opened from the document canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineFormPickerKind {
    DropDownList,
    ComboBox,
    Date,
}

/// Transient anchored popover state for interactive Dropdown, ComboBox, or Date content controls.
#[derive(Debug, Clone, PartialEq)]
pub struct InlineFormPickerState {
    pub sdt_id: NodeId,
    pub part_id: PartId,
    pub page_index: usize,
    pub anchor_rect_pt: kurbo::Rect,
    pub kind: InlineFormPickerKind,
    pub items: Vec<(String, String)>,
    pub current_value: String,
    pub date_format: Option<String>,
    pub input_text: String,
    pub validation_error: Option<String>,
}

/// Result of clicking on a laid-out `SdtControlBox` on the document canvas.
#[derive(Debug, Clone, PartialEq)]
pub enum CanvasFormClickOutcome {
    CheckboxToggled {
        sdt_id: NodeId,
        checked: bool,
    },
    OpenPicker(InlineFormPickerState),
    Focused {
        sdt_id: NodeId,
    },
    Blocked {
        sdt_id: NodeId,
        reason_key: &'static str,
    },
}

#[cfg(test)]
mod tests;
