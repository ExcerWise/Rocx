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

/// Returns `true` when the active selection sits inside a table cell or selects table cells.
#[must_use]
pub fn selection_in_table(session: &EditorSession) -> bool {
    if !session.selection().table_cells().is_empty() {
        return true;
    }
    let ordered = session.ordered_selection();
    if paragraph_in_table(session, &ordered.start.part_id, ordered.start.paragraph_id) {
        return true;
    }
    ordered.end.paragraph_id != ordered.start.paragraph_id
        && paragraph_in_table(session, &ordered.end.part_id, ordered.end.paragraph_id)
}

fn paragraph_in_table(session: &EditorSession, part_id: &PartId, paragraph_id: NodeId) -> bool {
    if let Some(doc_store) = session.store().open_story(session.selection().story()) {
        let idx = doc_store.index();
        let mut cur = idx.parent_of(paragraph_id);
        let mut steps = 0usize;
        while let Some(ancestor_id) = cur {
            steps += 1;
            if steps > 512 {
                break;
            }
            if idx.tables().contains(&ancestor_id) {
                return true;
            }
            cur = idx.parent_of(ancestor_id);
        }
        return false;
    }
    let Some(part) = session.package().part(part_id) else {
        return false;
    };
    elem_contains_para_in_table(&part.root, paragraph_id, false, 0)
}

fn elem_contains_para_in_table(
    elem: &OoxmlElement,
    target_para: NodeId,
    in_table: bool,
    depth: usize,
) -> bool {
    if elem.id == target_para {
        return in_table;
    }
    if depth >= 256 {
        return false;
    }
    let next_in_table = in_table || elem.is_wml("tbl");
    for child in &elem.children {
        if let OoxmlNode::Element(child_elem) = child
            && elem_contains_para_in_table(child_elem, target_para, next_in_table, depth + 1)
        {
            return true;
        }
    }
    false
}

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

fn page_hf_type(page: &PageLayout, hf_summary: &SectionHeaderFooterSummary) -> HeaderFooterType {
    if hf_summary.different_first_page && page.section_page_index == 0 {
        HeaderFooterType::First
    } else if hf_summary.even_and_odd_headers && page.display_page_number.is_multiple_of(2) {
        HeaderFooterType::Even
    } else {
        HeaderFooterType::Default
    }
}

fn build_hf_pill(
    page: &PageLayout,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
    hf_summary: &SectionHeaderFooterSummary,
    active_rel_id: Option<&str>,
) -> HeaderFooterPill {
    const PILL_HEIGHT_PT: f64 = 20.0;
    const ACTION_BTN_W_PT: f64 = 18.0;

    let slot = hf_summary.slot(kind, hf_type);
    let has_part = slot.rel_id.is_some();
    let has_own_part = slot.has_own_part;
    let is_active = active_rel_id.is_some() && slot.rel_id.as_deref() == active_rel_id;

    let base = match kind {
        HeaderFooterKind::Header => "Header",
        HeaderFooterKind::Footer => "Footer",
    };
    let mut parts = vec![base];
    match hf_type {
        HeaderFooterType::First => parts.push("First Page"),
        HeaderFooterType::Even => parts.push("Even Page"),
        HeaderFooterType::Default => {}
    }
    if slot.linked_to_previous {
        parts.push("Same as Previous");
    }
    let core = parts.join(" · ");
    let sec_num = page.section_index + 1;
    let label = if has_part {
        format!("{core} (Section {sec_num})")
    } else {
        format!("+ {core} (Section {sec_num})")
    };

    let trailing_count = usize::from(has_own_part) + usize::from(is_active);
    let trailing_w = (trailing_count as f64) * ACTION_BTN_W_PT;
    let max_w = (page.width_pt - 16.0).max(120.0);
    let total_w = (label.chars().count() as f64 * 5.6 + 22.0 + trailing_w).clamp(112.0, max_w);
    let x0 = page
        .content_rect
        .x0
        .clamp(8.0, (page.width_pt - total_w - 8.0).max(8.0));
    let x1 = (x0 + total_w).min(page.width_pt - 8.0);
    let (divider_y_pt, y0) = match kind {
        HeaderFooterKind::Header => {
            let div_y = page.content_rect.y0;
            (div_y, (div_y - PILL_HEIGHT_PT - 2.0).max(2.0))
        }
        HeaderFooterKind::Footer => {
            let div_y = page.content_rect.y1;
            let max_y0 = (page.height_pt - PILL_HEIGHT_PT - 2.0).max(2.0);
            (div_y, (div_y + 2.0).min(max_y0))
        }
    };
    let y1 = (y0 + PILL_HEIGHT_PT).min(page.height_pt - 2.0);
    let pill_rect_pt = kurbo::Rect::new(x0, y0, x1, y1);

    let secondary_action = if is_active {
        Some(HeaderFooterPillAction::Close)
    } else if has_own_part {
        Some(HeaderFooterPillAction::Remove {
            kind,
            hf_type,
            section_index: page.section_index,
        })
    } else {
        None
    };
    let secondary_rect_pt = secondary_action
        .as_ref()
        .map(|_| kurbo::Rect::new((x1 - ACTION_BTN_W_PT).max(x0), y0, x1, y1));
    let remove_rect_pt = if has_own_part {
        if is_active {
            let rx1 = (x1 - ACTION_BTN_W_PT).max(x0);
            Some(kurbo::Rect::new(
                (rx1 - ACTION_BTN_W_PT).max(x0),
                y0,
                rx1,
                y1,
            ))
        } else {
            secondary_rect_pt
        }
    } else {
        None
    };
    let primary_end_x = if is_active && has_own_part {
        (x1 - ACTION_BTN_W_PT * 2.0).max(x0 + 24.0)
    } else if secondary_rect_pt.is_some() {
        (x1 - ACTION_BTN_W_PT).max(x0 + 24.0)
    } else {
        x1
    };
    let primary_rect_pt = kurbo::Rect::new(x0, y0, primary_end_x.min(x1), y1);
    let primary_action = if is_active {
        HeaderFooterPillAction::Close
    } else {
        HeaderFooterPillAction::EnterOrCreate {
            kind,
            hf_type,
            section_index: page.section_index,
        }
    };

    HeaderFooterPill {
        kind,
        hf_type,
        section_index: page.section_index,
        label,
        pill_rect_pt,
        divider_y_pt,
        has_part,
        has_own_part,
        is_active,
        primary_action,
        primary_rect_pt,
        secondary_action,
        secondary_rect_pt,
        remove_rect_pt,
    }
}

/// Computes non-intrusive top/bottom Header/Footer pill rectangles and quick-action hit targets.
#[must_use]
pub fn compute_header_footer_pill_rects(
    page: &PageLayout,
    active_story: &StoryScope,
    hf_summary: &SectionHeaderFooterSummary,
) -> HeaderFooterCanvasOverlay {
    let active_rel_id = match active_story {
        StoryScope::HeaderFooter { rel_id } => Some(rel_id.as_str()),
        _ => None,
    };
    let hf_type = page_hf_type(page, hf_summary);
    let header_pill = build_hf_pill(
        page,
        HeaderFooterKind::Header,
        hf_type,
        hf_summary,
        active_rel_id,
    );
    let footer_pill = build_hf_pill(
        page,
        HeaderFooterKind::Footer,
        hf_type,
        hf_summary,
        active_rel_id,
    );
    let active_hf_kind = if header_pill.is_active {
        Some(HeaderFooterKind::Header)
    } else if footer_pill.is_active {
        Some(HeaderFooterKind::Footer)
    } else if active_rel_id.is_some() {
        let in_hdr = page.headers.iter().any(|h| {
            hf_summary
                .slot(HeaderFooterKind::Header, hf_type)
                .rel_id
                .as_deref()
                == active_rel_id
                && !h.blocks.is_empty()
        });
        if in_hdr {
            Some(HeaderFooterKind::Header)
        } else {
            None
        }
    } else {
        None
    };

    HeaderFooterCanvasOverlay {
        page_index: page.page_index,
        section_index: page.section_index,
        in_header_footer: active_rel_id.is_some(),
        active_hf_kind,
        content_rect_pt: page.content_rect,
        header_pill: Some(header_pill),
        footer_pill: Some(footer_pill),
    }
}

fn hit_test_single_pill(
    pill: &HeaderFooterPill,
    pt: kurbo::Point,
) -> Option<HeaderFooterPillAction> {
    if !pill.pill_rect_pt.contains(pt) {
        return None;
    }
    if let (Some(action), Some(rect)) = (&pill.secondary_action, pill.secondary_rect_pt)
        && rect.contains(pt)
    {
        return Some(action.clone());
    }
    if let Some(rem_rect) = pill.remove_rect_pt
        && rem_rect.contains(pt)
    {
        return Some(HeaderFooterPillAction::Remove {
            kind: pill.kind,
            hf_type: pill.hf_type,
            section_index: pill.section_index,
        });
    }
    if pill.primary_rect_pt.contains(pt) {
        return Some(pill.primary_action.clone());
    }
    Some(pill.primary_action.clone())
}

/// Hit-tests `page_pt` against Header/Footer pill rectangles on `overlay`.
#[must_use]
pub fn hit_test_header_footer_pill(
    overlay: &HeaderFooterCanvasOverlay,
    page_pt: (f64, f64),
) -> Option<HeaderFooterPillAction> {
    let pt = kurbo::Point::new(page_pt.0, page_pt.1);
    if let Some(ref hdr) = overlay.header_pill
        && let Some(action) = hit_test_single_pill(hdr, pt)
    {
        return Some(action);
    }
    if let Some(ref ftr) = overlay.footer_pill
        && let Some(action) = hit_test_single_pill(ftr, pt)
    {
        return Some(action);
    }
    None
}

fn hf_kind_param(kind: HeaderFooterKind) -> &'static str {
    match kind {
        HeaderFooterKind::Header => "header",
        HeaderFooterKind::Footer => "footer",
    }
}

/// Executes a Header/Footer canvas pill quick-action against `session`.
pub fn execute_header_footer_pill_action(
    session: &mut EditorSession,
    action: HeaderFooterPillAction,
) -> bool {
    let Ok(cmd) = CommandId::new("insert.headerFooter") else {
        return false;
    };
    let params = match action {
        HeaderFooterPillAction::EnterOrCreate {
            kind,
            hf_type,
            section_index,
        } => json!({
            "action": "enter",
            "kind": hf_kind_param(kind),
            "type": hf_type.as_wml_str(),
            "sectionIndex": section_index,
            "createIfMissing": true,
        }),
        HeaderFooterPillAction::Remove {
            kind,
            hf_type,
            section_index,
        } => json!({
            "action": "delete",
            "kind": hf_kind_param(kind),
            "type": hf_type.as_wml_str(),
            "sectionIndex": section_index,
        }),
        HeaderFooterPillAction::Close => json!({ "action": "close" }),
    };
    session
        .execute_command(CommandRequest::new(cmd, params))
        .is_ok()
}

/// Double-click margin / body toggle between `StoryScope::Body` and `StoryScope::HeaderFooter`.
pub fn handle_header_footer_double_click(
    session: &mut EditorSession,
    page_index: usize,
    page_pt: (f64, f64),
) -> bool {
    if is_canvas_read_only(session) || !matches!(session.view_mode(), DocumentViewMode::PrintLayout)
    {
        return false;
    }
    let Ok(layout) = session.ensure_layout().cloned() else {
        return false;
    };
    let Some(page) = layout.pages.get(page_index) else {
        return false;
    };
    match session.selection().story() {
        StoryScope::Body => {
            let kind = if page_pt.1 < page.content_rect.y0 {
                HeaderFooterKind::Header
            } else if page_pt.1 > page.content_rect.y1 {
                HeaderFooterKind::Footer
            } else {
                return false;
            };
            let hf_summary = read_section_hf_state(session.package(), page.section_index);
            let hf_type = page_hf_type(page, &hf_summary);
            execute_header_footer_pill_action(
                session,
                HeaderFooterPillAction::EnterOrCreate {
                    kind,
                    hf_type,
                    section_index: page.section_index,
                },
            )
        }
        StoryScope::HeaderFooter { .. } => {
            if page_pt.1 >= page.content_rect.y0 && page_pt.1 <= page.content_rect.y1 {
                if !execute_header_footer_pill_action(session, HeaderFooterPillAction::Close) {
                    return false;
                }
                if let Ok(Some(hit)) = session.hit_test(
                    page_index,
                    kurbo::Point::new(page_pt.0, page_pt.1),
                    HitTestScope::Body,
                ) {
                    let _ = session.set_selection(DocumentSelection::collapsed(
                        StoryScope::Body,
                        hit.position,
                    ));
                }
                true
            } else {
                false
            }
        }
        StoryScope::NotesPart { .. } | StoryScope::Comments => false,
    }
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

/// Returns `true` when `comment_author` matches the active session author (`current_author`).
#[must_use]
pub fn is_comment_authored_by_current_user(comment_author: &str, current_author: &str) -> bool {
    let c = comment_author.trim();
    let u = current_author.trim();
    !c.is_empty() && !u.is_empty() && c.to_lowercase() == u.to_lowercase()
}

/// Returns `true` when the canvas is in a read-only viewer mode (`ReadMode` or `PrintPreview`)
/// or when enforced `ReadOnly` document protection blocks canvas mutations.
#[must_use]
pub fn is_canvas_read_only(session: &EditorSession) -> bool {
    if session.is_viewing_mode()
        || matches!(
            session.view_mode(),
            DocumentViewMode::ReadMode | DocumentViewMode::PrintPreview
        )
    {
        return true;
    }
    let prot = read_document_protection(session.package());
    prot.enforced && prot.edit == DocumentProtectionEdit::ReadOnly
}

/// Resolves an OPC [`PartId`] back into its canonical [`StoryScope`].
#[must_use]
pub fn part_id_to_story_scope(package: &OoxmlPackage, part_id: &PartId) -> Option<StoryScope> {
    if part_id == package.main_part_id() {
        return Some(StoryScope::Body);
    }
    for rel in package
        .relationships()
        .for_owner(Some(package.main_part_id()))
    {
        if rel.resolved_target.as_ref() != Some(part_id) {
            continue;
        }
        match rel.rel_type.as_str() {
            REL_TYPE_HEADER | REL_TYPE_FOOTER => {
                return Some(StoryScope::HeaderFooter {
                    rel_id: rel.id.clone(),
                });
            }
            REL_TYPE_FOOTNOTES => {
                return Some(StoryScope::NotesPart {
                    note_kind: NoteKind::Footnote,
                });
            }
            REL_TYPE_ENDNOTES => {
                return Some(StoryScope::NotesPart {
                    note_kind: NoteKind::Endnote,
                });
            }
            _ => {}
        }
    }
    if part_id.as_str().ends_with("footnotes.xml") {
        return Some(StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        });
    }
    if part_id.as_str().ends_with("endnotes.xml") {
        return Some(StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        });
    }
    None
}

/// Validates hyperlink target strictly to `http://`, `https://`, `mailto:`, or `#bookmark`.
#[must_use]
pub fn resolve_safe_click_link(target: &str) -> Option<SafeClickLink> {
    let trimmed = target.trim();
    if let Some(anchor) = trimmed.strip_prefix('#') {
        if anchor.is_empty() || anchor.chars().any(char::is_control) {
            return None;
        }
        return Some(SafeClickLink::InternalBookmark(anchor.to_owned()));
    }
    let sanitized = sanitize_hyperlink_url(trimmed)?;
    let lower = sanitized.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
    {
        Some(SafeClickLink::ExternalUrl(sanitized))
    } else {
        None
    }
}

/// Hit-tests `page_pt` on `page_index` across all stories and updates `session` selection.
pub fn hit_test_and_select_at_page_point(
    session: &mut EditorSession,
    page_index: usize,
    page_pt: (f64, f64),
    extend: bool,
) -> bool {
    if session.ensure_layout().is_err() {
        return false;
    }
    if let Some(sub_hit) = session
        .cached_layout()
        .and_then(|layout| hit_test_subdocument_at_page_point(layout, page_index, page_pt))
    {
        return select_subdocument_at_hit_with_extend(session, &sub_hit, extend);
    }
    let Ok(Some(hit)) = session.hit_test(
        page_index,
        kurbo::Point::new(page_pt.0, page_pt.1),
        HitTestScope::All,
    ) else {
        return false;
    };
    let Some(story) = part_id_to_story_scope(session.package(), &hit.position.part_id) else {
        return false;
    };
    let sel = if extend && &story == session.selection().story() {
        let anchor = session.selection().anchor();
        match DocumentSelection::new(story, anchor, hit.position) {
            Ok(s) => s,
            Err(_) => return false,
        }
    } else {
        DocumentSelection::collapsed(story, hit.position)
    };
    session.set_selection(sel).is_ok()
}

/// Extends an active drag selection from `anchor` to `page_pt` within the same story.
pub fn extend_selection_during_drag(
    session: &mut EditorSession,
    anchor: &CaretPosition,
    page_index: usize,
    page_pt: (f64, f64),
) -> bool {
    let Ok(Some(hit)) = session.hit_test(
        page_index,
        kurbo::Point::new(page_pt.0, page_pt.1),
        HitTestScope::All,
    ) else {
        return false;
    };
    if hit.position.part_id != anchor.part_id {
        return false;
    }
    let Some(story) = part_id_to_story_scope(session.package(), &anchor.part_id) else {
        return false;
    };
    let Ok(sel) = DocumentSelection::new(story, anchor.clone(), hit.position) else {
        return false;
    };
    session.set_selection(sel).is_ok()
}

/// Maps `story` to the matching layout hit-test scope.
#[must_use]
pub const fn hit_test_scope_for_story(story: &StoryScope) -> HitTestScope {
    match story {
        StoryScope::Body => HitTestScope::Body,
        StoryScope::HeaderFooter { .. } => HitTestScope::HeaderFooter,
        StoryScope::NotesPart { .. } | StoryScope::Comments => HitTestScope::Notes,
    }
}

fn is_paragraph_sdt_locked(part: &OoxmlPart, index: &PartIndex, pid: NodeId) -> bool {
    let mut cur = Some(pid);
    while let Some(id) = cur {
        if let Some(elem) = find_element_in_part(part, id)
            && elem.is_wml("sdt")
            && elem
                .children
                .iter()
                .filter_map(|c| c.as_element())
                .find(|e| e.is_wml("sdtPr"))
                .and_then(|pr| {
                    pr.children
                        .iter()
                        .filter_map(|c| c.as_element())
                        .find(|e| e.is_wml("lock"))
                })
                .and_then(|l| l.wml_attr("val"))
                .is_some_and(|v| matches!(v, "contentLocked" | "sdtContentLocked"))
        {
            return true;
        }
        cur = index.parent_of(id);
    }
    false
}

fn multi_para_span_is_editable(
    session: &EditorSession,
    part: &OoxmlPart,
    index: &PartIndex,
    ordered: &OrderedSelection,
) -> bool {
    let Some(loc_start) = index.location(ordered.start.paragraph_id) else {
        return false;
    };
    let Some(loc_end) = index.location(ordered.end.paragraph_id) else {
        return false;
    };
    if loc_start.parent != loc_end.parent
        || loc_start.parent.is_none()
        || loc_start.child_index >= loc_end.child_index
    {
        return false;
    }
    let Some(parent_id) = loc_start.parent else {
        return false;
    };
    let Some(parent) = find_element_in_part(part, parent_id) else {
        return false;
    };
    if parent.children[loc_start.child_index + 1..loc_end.child_index]
        .iter()
        .filter_map(|c| c.as_element())
        .any(|e| !matches!(e.kind, NodeKind::Paragraph | NodeKind::Table))
    {
        return false;
    }
    let Some(s_ord) = index.paragraph_ordinal(ordered.start.paragraph_id) else {
        return false;
    };
    let Some(e_ord) = index.paragraph_ordinal(ordered.end.paragraph_id) else {
        return false;
    };
    if s_ord > e_ord {
        return false;
    }
    let prot = read_document_protection(session.package());
    let check_forms = prot.enforced && prot.edit == DocumentProtectionEdit::Forms;
    index.paragraphs()[s_ord..=e_ord].iter().all(|&pid| {
        !is_paragraph_sdt_locked(part, index, pid)
            && (!check_forms
                || !is_paragraph_forms_protected(
                    session.package(),
                    &ordered.start.part_id,
                    index,
                    pid,
                ))
    })
}

/// Returns `true` when the active non-collapsed selection can be moved atomically via `edit.moveRange`.
#[must_use]
pub fn selection_supports_text_move(session: &EditorSession) -> bool {
    if is_canvas_read_only(session)
        || session.selection().is_collapsed()
        || session.selection().selected_drawing().is_some()
        || !session.selection().table_cells().is_empty()
    {
        return false;
    }
    let Ok(move_cmd) = CommandId::new("edit.moveRange") else {
        return false;
    };
    if !session.can_execute(&move_cmd).enabled {
        return false;
    }
    let ordered = session.ordered_selection();
    if ordered.start.part_id != ordered.end.part_id {
        return false;
    }
    let Some(part) = session.package().part(&ordered.start.part_id) else {
        return false;
    };
    let Some(story_store) = session.store().open_story(session.selection().story()) else {
        return false;
    };
    let index = story_store.index();
    if ordered.start.paragraph_id == ordered.end.paragraph_id {
        return !is_paragraph_sdt_locked(part, index, ordered.start.paragraph_id);
    }
    multi_para_span_is_editable(session, part, index, &ordered)
}

/// Returns `true` when `(page_index, page_pt)` falls inside a non-collapsed editable text selection
/// using the currently cached layout.
#[must_use]
pub fn is_page_point_inside_cached_selection(
    session: &EditorSession,
    page_index: usize,
    page_pt: (f64, f64),
) -> bool {
    if !selection_supports_text_move(session) {
        return false;
    }
    let Some(layout) = session.cached_layout() else {
        return false;
    };
    let pt = kurbo::Point::new(page_pt.0, page_pt.1);
    session
        .selection()
        .selection_rects(layout)
        .iter()
        .any(|r| r.page_index == page_index && r.rect.contains(pt))
}

/// Ensures layout and returns `true` when `(page_index, page_pt)` falls inside an editable text
/// selection within the active story.
pub fn is_page_point_inside_active_selection(
    session: &mut EditorSession,
    page_index: usize,
    page_pt: (f64, f64),
) -> bool {
    if !selection_supports_text_move(session) {
        return false;
    }
    if session.ensure_layout().is_err() {
        return false;
    }
    if !is_page_point_inside_cached_selection(session, page_index, page_pt) {
        return false;
    }
    let Some(layout) = session.cached_layout() else {
        return false;
    };
    let scope = hit_test_scope_for_story(session.selection().story());
    let pt = kurbo::Point::new(page_pt.0, page_pt.1);
    hit_test(layout, page_index, pt, scope)
        .is_none_or(|hit| hit.position.part_id == *session.selection().part_id())
}

/// Projects `(page_index, page_pt)` to a grapheme-aligned target caret and visual caret rect
/// inside `story` / `part_id`.
pub fn project_text_move_target(
    session: &mut EditorSession,
    story: &StoryScope,
    part_id: &PartId,
    page_index: usize,
    page_pt: (f64, f64),
) -> Option<(CaretPosition, CaretRect)> {
    let layout = session.ensure_layout().ok()?.clone();
    let hit = hit_test(
        &layout,
        page_index,
        kurbo::Point::new(page_pt.0, page_pt.1),
        hit_test_scope_for_story(story),
    )?;
    if hit.position.part_id != *part_id {
        return None;
    }
    let mut pos = hit.position;
    if let Some(part) = session.package().part(&pos.part_id)
        && let Some(elem) = find_element_in_part(part, pos.paragraph_id)
    {
        let text = session.project_paragraph_text(elem);
        pos.utf16_offset =
            DocumentSelection::snap_to_grapheme(&text, pos.utf16_offset, hit.trailing);
    }
    let rect = caret_at(&layout, &pos)?;
    Some((pos, rect))
}

/// Returns `true` when `!copy_mode` and `target` lies inside `[source.start..=source.end]`.
#[must_use]
pub fn is_text_move_self_drop(
    session: &EditorSession,
    story: &StoryScope,
    source: &OrderedSelection,
    target: &CaretPosition,
    copy_mode: bool,
) -> bool {
    if copy_mode || source.start.part_id != target.part_id {
        return false;
    }
    if let Some(story_store) = session.store().open_story(story) {
        let index = story_store.index();
        if let (Some(s_ord), Some(e_ord), Some(t_ord)) = (
            index.paragraph_ordinal(source.start.paragraph_id),
            index.paragraph_ordinal(source.end.paragraph_id),
            index.paragraph_ordinal(target.paragraph_id),
        ) {
            let start_key = (s_ord, source.start.utf16_offset);
            let end_key = (e_ord, source.end.utf16_offset);
            let target_key = (t_ord, target.utf16_offset);
            return target_key >= start_key && target_key <= end_key;
        }
    }
    source.start.paragraph_id == source.end.paragraph_id
        && target.paragraph_id == source.start.paragraph_id
        && target.utf16_offset >= source.start.utf16_offset
        && target.utf16_offset <= source.end.utf16_offset
}

/// Commits an atomic `edit.moveRange` move or copy operation for `source` to `target`.
pub fn commit_text_move_range(
    session: &mut EditorSession,
    story: &StoryScope,
    source: &OrderedSelection,
    target: &CaretPosition,
    copy_mode: bool,
) -> Result<bool, CommandError> {
    if is_canvas_read_only(session)
        || session.selection().story() != story
        || source.start.part_id != target.part_id
        || is_text_move_self_drop(session, story, source, target, copy_mode)
    {
        return Ok(false);
    }
    let cmd_id = CommandId::new("edit.moveRange")?;
    let outcome = session.execute_command(CommandRequest::new(
        cmd_id,
        json!({
            "sourceStartParagraphId": source.start.paragraph_id.0,
            "sourceStartOffset": source.start.utf16_offset,
            "sourceEndParagraphId": source.end.paragraph_id.0,
            "sourceEndOffset": source.end.utf16_offset,
            "targetParagraphId": target.paragraph_id.0,
            "targetOffset": target.utf16_offset,
            "copy": copy_mode,
        }),
    ))?;
    Ok(outcome.changed)
}

/// Double-click selects the word around `page_pt` (falling back to `CaretMoveUnit::Word`).
pub fn select_word_at_page_point(
    session: &mut EditorSession,
    page_index: usize,
    page_pt: (f64, f64),
) -> bool {
    if session.ensure_layout().is_err() {
        return false;
    }
    if let Some(sub_hit) = session
        .cached_layout()
        .and_then(|layout| hit_test_subdocument_at_page_point(layout, page_index, page_pt))
    {
        return select_subdocument_at_hit(session, &sub_hit);
    }
    if !hit_test_and_select_at_page_point(session, page_index, page_pt, false) {
        return false;
    }
    let focus = session.selection().focus();
    let story = session.selection().story().clone();
    if let Some(text) = DocumentImeController::active_paragraph_text(session)
        && let Some((start_u16, end_u16)) = word_span_utf16_at(&text, focus.utf16_offset)
        && start_u16 < end_u16
        && let Ok(sel) = DocumentSelection::new(
            story,
            CaretPosition {
                part_id: focus.part_id.clone(),
                paragraph_id: focus.paragraph_id,
                utf16_offset: start_u16,
            },
            CaretPosition {
                part_id: focus.part_id,
                paragraph_id: focus.paragraph_id,
                utf16_offset: end_u16,
            },
        )
    {
        return session.set_selection(sel).is_ok();
    }
    let _ = session.move_caret(CaretMoveUnit::Word, CaretDirection::Left, false);
    session
        .move_caret(CaretMoveUnit::Word, CaretDirection::Right, true)
        .is_ok()
}

/// Triple-click selects the entire paragraph containing `page_pt`.
pub fn select_paragraph_at_page_point(
    session: &mut EditorSession,
    page_index: usize,
    page_pt: (f64, f64),
) -> bool {
    if !hit_test_and_select_at_page_point(session, page_index, page_pt, false) {
        return false;
    }
    let len_u16 = DocumentImeController::text_length_utf16(session).unwrap_or(0);
    let end_u16 = u32::try_from(len_u16).unwrap_or(u32::MAX);
    let focus = session.selection().focus();
    let story = session.selection().story().clone();
    let Ok(sel) = DocumentSelection::new(
        story,
        CaretPosition {
            part_id: focus.part_id.clone(),
            paragraph_id: focus.paragraph_id,
            utf16_offset: 0,
        },
        CaretPosition {
            part_id: focus.part_id,
            paragraph_id: focus.paragraph_id,
            utf16_offset: end_u16,
        },
    ) else {
        return false;
    };
    session.set_selection(sel).is_ok()
}

/// Inspects the layout run directly beneath `page_pt` and returns its hyperlink target if present.
#[must_use]
pub fn hyperlink_at_page_point(
    layout: &DocumentLayout,
    page_index: usize,
    page_pt: (f64, f64),
) -> Option<String> {
    let page = layout.pages.get(page_index)?;
    for hf in page.headers.iter().chain(page.footers.iter()) {
        if let Some(target) = hyperlink_in_blocks(&hf.blocks, page_pt) {
            return Some(target);
        }
    }
    for col in page.columns.iter() {
        if let Some(target) = hyperlink_in_blocks(&col.blocks, page_pt) {
            return Some(target);
        }
    }
    hyperlink_in_blocks(&page.footnotes, page_pt)
        .or_else(|| hyperlink_in_blocks(&page.endnotes, page_pt))
}

/// Follows a safe hyperlink or `#bookmark` under `page_pt`.
pub fn click_link_at_page_point(
    session: &mut EditorSession,
    page_index: usize,
    page_pt: (f64, f64),
) -> Option<SafeClickLink> {
    let _ = session.ensure_layout().ok()?;
    let layout = session.cached_layout()?.clone();
    let target = hyperlink_at_page_point(&layout, page_index, page_pt)?;
    let link = resolve_safe_click_link(&target)?;
    if let SafeClickLink::InternalBookmark(ref name) = link
        && let Some(loc) = layout.bookmarks.get(name)
    {
        let story =
            part_id_to_story_scope(session.package(), &loc.part_id).unwrap_or(StoryScope::Body);
        let pos = CaretPosition {
            part_id: loc.part_id.clone(),
            paragraph_id: loc.paragraph_id,
            utf16_offset: 0,
        };
        let _ = session.set_selection(DocumentSelection::collapsed(story, pos));
    }
    Some(link)
}

/// Hit-tests floating and inline drawings on `page_index` at `page_pt`.
#[must_use]
pub fn hit_test_drawing_at_page_point(
    layout: &DocumentLayout,
    page_index: usize,
    page_pt: (f64, f64),
) -> Option<DrawingHit> {
    let page = layout.pages.get(page_index)?;
    let pt = kurbo::Point::new(page_pt.0, page_pt.1);
    for behind in [false, true] {
        for anchor in page.floating_anchors.iter().rev() {
            if anchor.behind_doc == behind && anchor.rect.contains(pt) {
                let id = anchor
                    .drawing
                    .as_ref()
                    .map_or(anchor.node_id, |d| d.node_id);
                let part_id = anchor
                    .drawing
                    .as_ref()
                    .map(|d| d.part_id.clone())
                    .or_else(|| find_drawing_part_id_in_page(page, id))?;
                return Some(DrawingHit {
                    drawing_id: id,
                    part_id,
                    rect: anchor.rect,
                    is_floating: true,
                });
            }
        }
    }
    find_inline_drawing_at_pt_in_page(page, pt).map(|(id, part_id, rect)| DrawingHit {
        drawing_id: id,
        part_id,
        rect,
        is_floating: false,
    })
}

/// Hit-tests laid-out OMML equation spacers on `page_index` at `page_pt`.
#[must_use]
pub fn hit_test_equation_at_page_point(
    layout: &DocumentLayout,
    page_index: usize,
    page_pt: (f64, f64),
) -> Option<EquationHit> {
    let page = layout.pages.get(page_index)?;
    let pt = kurbo::Point::new(page_pt.0, page_pt.1);
    find_inline_spacer_in_page(page, &|sp| {
        if let InlineSpacerKind::Equation(mb_opt) = &sp.kind {
            let rect = mb_opt.as_ref().map_or_else(
                || {
                    kurbo::Rect::new(
                        sp.x_pt,
                        sp.y_pt,
                        sp.x_pt + sp.width_pt,
                        sp.y_pt + sp.height_pt,
                    )
                },
                |mb| mb.rect,
            );
            if rect.contains(pt) {
                return Some(EquationHit {
                    equation_id: sp.node_id,
                    part_id: sp.part_id.clone(),
                    rect,
                });
            }
        }
        None
    })
}

/// Hit-tests laid-out master-document placeholder cards (`BlockBox::SubDocument`) on `page_index`.
#[must_use]
pub fn hit_test_subdocument_at_page_point(
    layout: &DocumentLayout,
    page_index: usize,
    page_pt: (f64, f64),
) -> Option<SubDocumentHit> {
    let page = layout.pages.get(page_index)?;
    let pt = kurbo::Point::new(page_pt.0, page_pt.1);
    for col in page.columns.iter() {
        for block in col.blocks.iter() {
            if let BlockBox::SubDocument(subdoc) = block
                && subdoc.rect.contains(pt)
            {
                return Some(SubDocumentHit {
                    node_id: subdoc.node_id,
                    part_id: subdoc.part_id.clone(),
                    rel_id: subdoc.rel_id.clone(),
                    target_path: subdoc.target_path.clone(),
                    rect: subdoc.rect,
                    locked: subdoc.locked,
                });
            }
        }
    }
    None
}

fn resolve_subdoc_anchor_paragraph(session: &EditorSession, hit: &SubDocumentHit) -> Option<NodeId> {
    let part = session.package().part(&hit.part_id)?;
    let body_idx = session.store().body().index();
    let mut cur = Some(hit.node_id);
    for _ in 0..MAX_INLINE_WALK_DEPTH {
        let Some(id) = cur else {
            break;
        };
        if let Some(elem) = find_element_in_part(part, id)
            && (elem.kind == NodeKind::Paragraph || elem.is_wml("p"))
        {
            return Some(elem.id);
        }
        cur = body_idx.parent_of(id);
    }

    // Legacy bare `<w:subDoc>` directly in `<w:body>`: select nearest sibling paragraph.
    let body = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))?;
    let mut last_para: Option<NodeId> = None;
    let mut passed_target = false;
    for child in &body.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.id == hit.node_id {
            if let Some(pid) = last_para {
                return Some(pid);
            }
            passed_target = true;
            continue;
        }
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            if passed_target {
                return Some(elem.id);
            }
            last_para = Some(elem.id);
        }
    }
    first_paragraph_in_part(session.package(), &hit.part_id)
}

fn select_subdocument_at_hit_with_extend(
    session: &mut EditorSession,
    hit: &SubDocumentHit,
    extend: bool,
) -> bool {
    let Some(story) = part_id_to_story_scope(session.package(), &hit.part_id) else {
        return false;
    };
    let Some(para_id) = resolve_subdoc_anchor_paragraph(session, hit) else {
        return false;
    };
    let focus = CaretPosition {
        part_id: hit.part_id.clone(),
        paragraph_id: para_id,
        utf16_offset: 0,
    };
    let sel = if extend && &story == session.selection().story() {
        let anchor = session.selection().anchor();
        match DocumentSelection::new(story, anchor, focus) {
            Ok(s) => s,
            Err(_) => return false,
        }
    } else {
        DocumentSelection::collapsed(story, focus)
    };
    session.set_selection(sel).is_ok()
}

/// Focuses and selects the anchor paragraph of a clicked [`SubDocumentHit`].
pub fn select_subdocument_at_hit(session: &mut EditorSession, hit: &SubDocumentHit) -> bool {
    select_subdocument_at_hit_with_extend(session, hit, false)
}

/// Selects `hit.drawing_id` and switches `session`'s active [`StoryScope`] and anchor
/// paragraph to `hit.part_id` so subsequent drawing edits target the owning story cleanly.
pub fn select_drawing_at_hit(session: &mut EditorSession, hit: &DrawingHit) -> bool {
    let Some(story) = part_id_to_story_scope(session.package(), &hit.part_id) else {
        return false;
    };
    let current = session.selection();
    let para_in_hit_part =
        find_drawing_paragraph_id(session.package(), &hit.part_id, hit.drawing_id);
    let next = if current.story() == &story
        && current.focus().part_id == hit.part_id
        && para_in_hit_part.is_none_or(|pid| pid == current.focus().paragraph_id)
    {
        let mut sel = current.clone();
        sel.set_selected_drawing(Some(hit.drawing_id));
        sel
    } else {
        let Some(para_id) =
            para_in_hit_part.or_else(|| first_paragraph_in_part(session.package(), &hit.part_id))
        else {
            return false;
        };
        let mut sel = DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id: hit.part_id.clone(),
                paragraph_id: para_id,
                utf16_offset: 0,
            },
        );
        sel.set_selected_drawing(Some(hit.drawing_id));
        sel
    };
    session.set_selection(next).is_ok()
}

/// Finds the layout bounds and floating flag for `drawing_id`.
#[must_use]
pub fn selected_drawing_rect(
    layout: &DocumentLayout,
    drawing_id: NodeId,
) -> Option<(usize, kurbo::Rect, bool)> {
    for page in layout.pages.iter() {
        for anchor in page.floating_anchors.iter() {
            let matches = anchor.node_id == drawing_id
                || anchor
                    .drawing
                    .as_ref()
                    .is_some_and(|d| d.node_id == drawing_id);
            if matches {
                return Some((page.page_index, anchor.rect, true));
            }
        }
        if let Some(rect) = find_inline_drawing_rect_in_page(page, drawing_id) {
            return Some((page.page_index, rect, false));
        }
    }
    None
}

/// Reads the active `<a:srcRect>` crop percentages (`0.0..1.0`) for `drawing_id`.
#[must_use]
pub fn selected_drawing_crop_fraction(
    session: &EditorSession,
    drawing_id: NodeId,
) -> CropRectFraction {
    let (l, t, r, b) = read_existing_drawing_crop(session, drawing_id);
    CropRectFraction {
        left: f64::from(l) / 100_000.0,
        top: f64::from(t) / 100_000.0,
        right: f64::from(r) / 100_000.0,
        bottom: f64::from(b) / 100_000.0,
    }
}

/// Expands a visible cropped drawing rectangle back to its uncropped source frame
/// using `<a:srcRect>` fractions (`left`, `top`, `right`, `bottom` in `0.0..1.0`).
#[must_use]
pub fn expanded_uncropped_drawing_rect(rect: kurbo::Rect, crop: CropRectFraction) -> kurbo::Rect {
    let l = if crop.left.is_finite() {
        crop.left.clamp(0.0, 0.999)
    } else {
        0.0
    };
    let t = if crop.top.is_finite() {
        crop.top.clamp(0.0, 0.999)
    } else {
        0.0
    };
    let r = if crop.right.is_finite() {
        crop.right.clamp(0.0, 0.999 - l)
    } else {
        0.0
    };
    let b = if crop.bottom.is_finite() {
        crop.bottom.clamp(0.0, 0.999 - t)
    } else {
        0.0
    };
    let vis_w = (1.0 - l - r).clamp(0.001, 1.0);
    let vis_h = (1.0 - t - b).clamp(0.001, 1.0);
    let full_w = rect.width().max(MIN_DRAWING_EXTENT_PT) / vis_w;
    let full_h = rect.height().max(MIN_DRAWING_EXTENT_PT) / vis_h;
    let x0 = rect.x0 - l * full_w;
    let y0 = rect.y0 - t * full_h;
    kurbo::Rect::new(x0, y0, x0 + full_w, y0 + full_h)
}

/// Returns ordered `(handle_kind, page_point)` coordinates for overlay drawing and hit-testing.
#[must_use]
pub fn drawing_handle_positions(
    rect: kurbo::Rect,
    is_floating: bool,
    zoom: f64,
) -> Vec<(DrawingHandleKind, (f64, f64))> {
    drawing_handle_positions_for_drawing(rect, is_floating, zoom, false, false)
}

/// Returns ordered `(handle_kind, page_point)` coordinates for either normal selection
/// handles (`crop_mode == false`) or the 8-handle direct image crop brackets (`crop_mode == true`).
#[must_use]
pub fn drawing_handle_positions_for_mode(
    rect: kurbo::Rect,
    is_floating: bool,
    zoom: f64,
    crop_mode: bool,
) -> Vec<(DrawingHandleKind, (f64, f64))> {
    drawing_handle_positions_for_drawing(rect, is_floating, zoom, crop_mode, false)
}

/// Returns ordered `(handle_kind, page_point)` coordinates for raster pictures (`is_shape == false`)
/// or vector shapes/text boxes (`is_shape == true`, reusing 8 resize + rotate + anchor handles).
#[must_use]
pub fn drawing_handle_positions_for_drawing(
    rect: kurbo::Rect,
    is_floating: bool,
    zoom: f64,
    crop_mode: bool,
    is_shape: bool,
) -> Vec<(DrawingHandleKind, (f64, f64))> {
    let z = zoom.max(MIN_ZOOM);
    let mid_x = (rect.x0 + rect.x1) * 0.5;
    let mid_y = (rect.y0 + rect.y1) * 0.5;
    if crop_mode && !is_shape {
        return vec![
            (DrawingHandleKind::CropTopLeft, (rect.x0, rect.y0)),
            (DrawingHandleKind::CropTop, (mid_x, rect.y0)),
            (DrawingHandleKind::CropTopRight, (rect.x1, rect.y0)),
            (DrawingHandleKind::CropRight, (rect.x1, mid_y)),
            (DrawingHandleKind::CropBottomRight, (rect.x1, rect.y1)),
            (DrawingHandleKind::CropBottom, (mid_x, rect.y1)),
            (DrawingHandleKind::CropBottomLeft, (rect.x0, rect.y1)),
            (DrawingHandleKind::CropLeft, (rect.x0, mid_y)),
        ];
    }
    let mut handles = vec![
        (DrawingHandleKind::TopLeft, (rect.x0, rect.y0)),
        (DrawingHandleKind::TopCenter, (mid_x, rect.y0)),
        (DrawingHandleKind::TopRight, (rect.x1, rect.y0)),
        (DrawingHandleKind::MiddleLeft, (rect.x0, mid_y)),
        (DrawingHandleKind::MiddleRight, (rect.x1, mid_y)),
        (DrawingHandleKind::BottomLeft, (rect.x0, rect.y1)),
        (DrawingHandleKind::BottomCenter, (mid_x, rect.y1)),
        (DrawingHandleKind::BottomRight, (rect.x1, rect.y1)),
        (DrawingHandleKind::Rotate, (mid_x, rect.y0 - 18.0 / z)),
    ];
    if !is_shape && rect.width() * z >= 36.0 {
        handles.push((DrawingHandleKind::CropLeft, (rect.x0 + 10.0 / z, mid_y)));
        handles.push((DrawingHandleKind::CropRight, (rect.x1 - 10.0 / z, mid_y)));
    }
    if is_floating {
        handles.push((DrawingHandleKind::Anchor, (rect.x0 - 14.0 / z, rect.y0)));
    }
    handles
}

/// Hit-tests one of the drawing overlay handles around `drawing_rect_pt`.
#[must_use]
pub fn hit_test_drawing_handle(
    drawing_rect_pt: kurbo::Rect,
    is_floating: bool,
    page_pt: (f64, f64),
    zoom: f64,
) -> Option<DrawingHandleKind> {
    hit_test_drawing_handle_for_drawing(drawing_rect_pt, is_floating, page_pt, zoom, false, false)
}

/// Hit-tests drawing overlay handles around `drawing_rect_pt` for normal or crop mode.
#[must_use]
pub fn hit_test_drawing_handle_for_mode(
    drawing_rect_pt: kurbo::Rect,
    is_floating: bool,
    page_pt: (f64, f64),
    zoom: f64,
    crop_mode: bool,
) -> Option<DrawingHandleKind> {
    hit_test_drawing_handle_for_drawing(
        drawing_rect_pt,
        is_floating,
        page_pt,
        zoom,
        crop_mode,
        false,
    )
}

/// Hit-tests drawing overlay handles around `drawing_rect_pt` with explicit `is_shape` filtering.
#[must_use]
pub fn hit_test_drawing_handle_for_drawing(
    drawing_rect_pt: kurbo::Rect,
    is_floating: bool,
    page_pt: (f64, f64),
    zoom: f64,
    crop_mode: bool,
    is_shape: bool,
) -> Option<DrawingHandleKind> {
    let effective_crop = crop_mode && !is_shape;
    let tol = if effective_crop { 8.0 } else { 6.5 } / zoom.max(MIN_ZOOM);
    let mut best: Option<(DrawingHandleKind, f64)> = None;
    for (kind, (hx, hy)) in drawing_handle_positions_for_drawing(
        drawing_rect_pt,
        is_floating,
        zoom,
        effective_crop,
        is_shape,
    ) {
        let dist = ((page_pt.0 - hx).powi(2) + (page_pt.1 - hy).powi(2)).sqrt();
        if dist <= tol && best.is_none_or(|(_, d)| dist < d) {
            best = Some((kind, dist));
        }
    }
    best.map(|(kind, _)| kind)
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

/// Computes non-printing linked-chain (`#N · seq`) and red `+` overflow badge rectangles
/// in page points for `drawing`. Returns `None` when neither linked nor overflowing.
#[must_use]
pub fn compute_textbox_badge_geometry(
    page_index: usize,
    drawing: &DrawingBox,
    rect_pt: kurbo::Rect,
    zoom: f64,
) -> Option<TextBoxCanvasBadge> {
    if drawing.linked_txbx_id.is_none() && !drawing.has_overflow {
        return None;
    }
    let z = zoom.max(MIN_ZOOM);
    let chain_badge_rect_pt = drawing.linked_txbx_id.map(|chain_id| {
        let seq = drawing.linked_txbx_seq.unwrap_or(0);
        let label = format!("#{chain_id} · {seq}");
        let pill_w_pt = ((label.chars().count() as f64) * 6.0 + 18.0).max(36.0) / z;
        let pill_h_pt = 15.0 / z;
        let x0 = rect_pt.x0 + 8.0 / z;
        let y0 = (rect_pt.y0 - pill_h_pt - 2.0 / z).max(0.0);
        kurbo::Rect::new(x0, y0, x0 + pill_w_pt, y0 + pill_h_pt)
    });
    let overflow_badge_rect_pt = drawing.has_overflow.then(|| {
        let size_pt = 14.0 / z;
        let x0 = (rect_pt.x1 - size_pt - 6.0 / z).max(rect_pt.x0);
        let y0 = rect_pt.y1 + 2.0 / z;
        kurbo::Rect::new(x0, y0, x0 + size_pt, y0 + size_pt)
    });
    Some(TextBoxCanvasBadge {
        drawing_id: drawing.node_id,
        page_index,
        linked_txbx_id: drawing.linked_txbx_id,
        linked_txbx_seq: drawing.linked_txbx_seq,
        has_overflow: drawing.has_overflow,
        chain_badge_rect_pt,
        overflow_badge_rect_pt,
    })
}

fn clamp_badge_rect_in_band(
    rect_pt: kurbo::Rect,
    anchor_in_band: bool,
    vis_min: f64,
    vis_max: f64,
) -> Option<kurbo::Rect> {
    if !rect_pt.y0.is_finite() || !rect_pt.y1.is_finite() {
        return None;
    }
    let h = (rect_pt.y1 - rect_pt.y0).max(0.0);
    if vis_max - vis_min < h {
        return None;
    }
    if rect_pt.y0 >= vis_min && rect_pt.y1 <= vis_max {
        return Some(rect_pt);
    }
    if !anchor_in_band {
        return None;
    }
    let y0 = rect_pt.y0.clamp(vis_min, (vis_max - h).max(vis_min));
    Some(kurbo::Rect::new(rect_pt.x0, y0, rect_pt.x1, y0 + h))
}

fn filter_textbox_badge_to_band(
    mut badge: TextBoxCanvasBadge,
    shape_rect_pt: kurbo::Rect,
    vis_band: (f64, f64),
) -> Option<TextBoxCanvasBadge> {
    let vis_min = vis_band.0.min(vis_band.1);
    let vis_max = vis_band.1.max(vis_min);
    if !vis_min.is_finite()
        || !vis_max.is_finite()
        || vis_max <= vis_min
        || shape_rect_pt.y1 <= vis_min
        || shape_rect_pt.y0 >= vis_max
    {
        return None;
    }
    let top_in_band = shape_rect_pt.y0 >= vis_min && shape_rect_pt.y0 <= vis_max;
    let bot_in_band = shape_rect_pt.y1 >= vis_min && shape_rect_pt.y1 <= vis_max;
    badge.chain_badge_rect_pt = badge
        .chain_badge_rect_pt
        .and_then(|r| clamp_badge_rect_in_band(r, top_in_band, vis_min, vis_max));
    badge.overflow_badge_rect_pt = badge
        .overflow_badge_rect_pt
        .and_then(|r| clamp_badge_rect_in_band(r, bot_in_band, vis_min, vis_max));
    if badge.chain_badge_rect_pt.is_none() && badge.overflow_badge_rect_pt.is_none() {
        return None;
    }
    Some(badge)
}

fn collect_inline_textbox_badges_in_blocks(
    page_index: usize,
    blocks: &[BlockBox],
    vis_band: (f64, f64),
    zoom: f64,
    out: &mut Vec<TextBoxCanvasBadge>,
) {
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                for line in para.lines.iter() {
                    for sp in line.spacers.iter() {
                        if let InlineSpacerKind::InlineDrawing(Some(d)) = &sp.kind {
                            let rect = kurbo::Rect::new(
                                sp.x_pt,
                                sp.y_pt,
                                sp.x_pt + sp.width_pt,
                                sp.y_pt + sp.height_pt,
                            );
                            if let Some(badge) =
                                compute_textbox_badge_geometry(page_index, d, rect, zoom)
                                    .and_then(|b| filter_textbox_badge_to_band(b, rect, vis_band))
                            {
                                out.push(badge);
                            }
                        }
                    }
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_inline_textbox_badges_in_blocks(
                            page_index,
                            &cell.blocks,
                            vis_band,
                            zoom,
                            out,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

/// Extracts all visible linked-chain and overflow text-box badges for `visible_pages`
/// clipped to each page's `(visible_y_min_pt, visible_y_max_pt)` band from `band_by_page`.
/// Callers MUST omit this overlay in Print Preview and PDF export.
#[must_use]
pub fn extract_visible_textbox_badges(
    layout: &DocumentLayout,
    visible_pages: &[usize],
    band_by_page: &BTreeMap<usize, (f64, f64)>,
    zoom: f64,
) -> Vec<TextBoxCanvasBadge> {
    let mut out = Vec::new();
    for &page_index in visible_pages {
        let Some(page) = layout.pages.get(page_index) else {
            continue;
        };
        let band = band_by_page
            .get(&page_index)
            .copied()
            .unwrap_or((0.0, page.height_pt));
        for anchor in page.floating_anchors.iter() {
            if let Some(d) = anchor.drawing.as_ref()
                && let Some(badge) =
                    compute_textbox_badge_geometry(page_index, d, anchor.rect, zoom)
                        .and_then(|b| filter_textbox_badge_to_band(b, anchor.rect, band))
            {
                out.push(badge);
            }
        }
        for col in page.columns.iter() {
            collect_inline_textbox_badges_in_blocks(page_index, &col.blocks, band, zoom, &mut out);
        }
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_inline_textbox_badges_in_blocks(page_index, &hf.blocks, band, zoom, &mut out);
        }
        collect_inline_textbox_badges_in_blocks(page_index, &page.footnotes, band, zoom, &mut out);
        collect_inline_textbox_badges_in_blocks(page_index, &page.endnotes, band, zoom, &mut out);
    }
    out
}

/// Computes live preview bounds during a drawing handle drag.
#[must_use]
pub fn preview_drawing_drag(
    initial_rect: kurbo::Rect,
    kind: DrawingHandleKind,
    delta_pt: (f64, f64),
) -> kurbo::Rect {
    let dx = if delta_pt.0.is_finite() {
        delta_pt.0
    } else {
        0.0
    };
    let dy = if delta_pt.1.is_finite() {
        delta_pt.1
    } else {
        0.0
    };
    match kind {
        DrawingHandleKind::TopLeft | DrawingHandleKind::CropTopLeft => kurbo::Rect::new(
            (initial_rect.x0 + dx).min(initial_rect.x1 - MIN_DRAWING_EXTENT_PT),
            (initial_rect.y0 + dy).min(initial_rect.y1 - MIN_DRAWING_EXTENT_PT),
            initial_rect.x1,
            initial_rect.y1,
        ),
        DrawingHandleKind::TopCenter | DrawingHandleKind::CropTop => kurbo::Rect::new(
            initial_rect.x0,
            (initial_rect.y0 + dy).min(initial_rect.y1 - MIN_DRAWING_EXTENT_PT),
            initial_rect.x1,
            initial_rect.y1,
        ),
        DrawingHandleKind::TopRight | DrawingHandleKind::CropTopRight => kurbo::Rect::new(
            initial_rect.x0,
            (initial_rect.y0 + dy).min(initial_rect.y1 - MIN_DRAWING_EXTENT_PT),
            (initial_rect.x1 + dx).max(initial_rect.x0 + MIN_DRAWING_EXTENT_PT),
            initial_rect.y1,
        ),
        DrawingHandleKind::MiddleLeft | DrawingHandleKind::CropLeft => kurbo::Rect::new(
            (initial_rect.x0 + dx).min(initial_rect.x1 - MIN_DRAWING_EXTENT_PT),
            initial_rect.y0,
            initial_rect.x1,
            initial_rect.y1,
        ),
        DrawingHandleKind::MiddleRight | DrawingHandleKind::CropRight => kurbo::Rect::new(
            initial_rect.x0,
            initial_rect.y0,
            (initial_rect.x1 + dx).max(initial_rect.x0 + MIN_DRAWING_EXTENT_PT),
            initial_rect.y1,
        ),
        DrawingHandleKind::BottomLeft | DrawingHandleKind::CropBottomLeft => kurbo::Rect::new(
            (initial_rect.x0 + dx).min(initial_rect.x1 - MIN_DRAWING_EXTENT_PT),
            initial_rect.y0,
            initial_rect.x1,
            (initial_rect.y1 + dy).max(initial_rect.y0 + MIN_DRAWING_EXTENT_PT),
        ),
        DrawingHandleKind::BottomCenter | DrawingHandleKind::CropBottom => kurbo::Rect::new(
            initial_rect.x0,
            initial_rect.y0,
            initial_rect.x1,
            (initial_rect.y1 + dy).max(initial_rect.y0 + MIN_DRAWING_EXTENT_PT),
        ),
        DrawingHandleKind::BottomRight | DrawingHandleKind::CropBottomRight => kurbo::Rect::new(
            initial_rect.x0,
            initial_rect.y0,
            (initial_rect.x1 + dx).max(initial_rect.x0 + MIN_DRAWING_EXTENT_PT),
            (initial_rect.y1 + dy).max(initial_rect.y0 + MIN_DRAWING_EXTENT_PT),
        ),
        DrawingHandleKind::Anchor => kurbo::Rect::new(
            initial_rect.x0 + dx,
            initial_rect.y0 + dy,
            initial_rect.x1 + dx,
            initial_rect.y1 + dy,
        ),
        DrawingHandleKind::Rotate => initial_rect,
    }
}

/// Computes live preview bounds during a crop handle drag, clamped inside the uncropped source frame.
#[must_use]
pub fn preview_crop_drag(
    initial_rect: kurbo::Rect,
    kind: DrawingHandleKind,
    delta_pt: (f64, f64),
    crop: CropRectFraction,
) -> kurbo::Rect {
    let raw = preview_drawing_drag(initial_rect, kind, delta_pt);
    if !kind.is_crop_handle() {
        return raw;
    }
    let uncropped = expanded_uncropped_drawing_rect(initial_rect, crop);
    let x0 = raw.x0.max(uncropped.x0).min(raw.x1 - MIN_DRAWING_EXTENT_PT);
    let y0 = raw.y0.max(uncropped.y0).min(raw.y1 - MIN_DRAWING_EXTENT_PT);
    let x1 = raw.x1.min(uncropped.x1).max(x0 + MIN_DRAWING_EXTENT_PT);
    let y1 = raw.y1.min(uncropped.y1).max(y0 + MIN_DRAWING_EXTENT_PT);
    kurbo::Rect::new(x0, y0, x1, y1)
}

/// Snaps a scalar coordinate in points to the nearest `grid_spacing_pt` multiple when `enabled`
/// is `true` and `alt_bypass` is `false`. Returns `val_pt` unchanged on non-finite or
/// non-positive spacing inputs.
#[must_use]
pub fn snap_pt_to_grid(val_pt: f64, grid_spacing_pt: f64, enabled: bool, alt_bypass: bool) -> f64 {
    if !enabled
        || alt_bypass
        || !val_pt.is_finite()
        || !grid_spacing_pt.is_finite()
        || grid_spacing_pt <= 0.0
    {
        return val_pt;
    }
    let snapped = (val_pt / grid_spacing_pt).round() * grid_spacing_pt;
    if snapped == 0.0 { 0.0 } else { snapped }
}

/// Snaps a 2D coordinate `(x_pt, y_pt)` in points to `grid_spacing_pt` when `enabled` is `true`
/// and `alt_bypass` is `false`.
#[must_use]
pub fn snap_point_to_grid(
    pt: (f64, f64),
    grid_spacing_pt: f64,
    enabled: bool,
    alt_bypass: bool,
) -> (f64, f64) {
    (
        snap_pt_to_grid(pt.0, grid_spacing_pt, enabled, alt_bypass),
        snap_pt_to_grid(pt.1, grid_spacing_pt, enabled, alt_bypass),
    )
}

/// Content-area grid configuration used when snapping floating drawings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawingSnapGrid {
    pub origin_pt: (f64, f64),
    pub spacing_pt: f64,
    pub enabled: bool,
    pub alt_bypass: bool,
}

/// Applies Snap-to-Grid relative to `grid.origin_pt` for floating drawings (non-rotating handles).
#[must_use]
pub fn snap_drawing_drag_delta_with_origin(
    initial_rect: kurbo::Rect,
    kind: DrawingHandleKind,
    raw_delta_pt: (f64, f64),
    is_floating: bool,
    grid: DrawingSnapGrid,
) -> (f64, f64) {
    if !is_floating || !grid.enabled || grid.alt_bypass || kind == DrawingHandleKind::Rotate {
        return raw_delta_pt;
    }
    let (ox, oy) = (
        if grid.origin_pt.0.is_finite() {
            grid.origin_pt.0
        } else {
            0.0
        },
        if grid.origin_pt.1.is_finite() {
            grid.origin_pt.1
        } else {
            0.0
        },
    );
    let snap_axis = |val: f64, origin: f64| -> f64 {
        origin + snap_pt_to_grid(val - origin, grid.spacing_pt, true, false)
    };
    let (dx, dy) = raw_delta_pt;
    let snap_x0 = snap_axis(initial_rect.x0 + dx, ox) - initial_rect.x0;
    let snap_x1 = snap_axis(initial_rect.x1 + dx, ox) - initial_rect.x1;
    let snap_y0 = snap_axis(initial_rect.y0 + dy, oy) - initial_rect.y0;
    let snap_y1 = snap_axis(initial_rect.y1 + dy, oy) - initial_rect.y1;
    match kind {
        DrawingHandleKind::Anchor => {
            let tx = snap_axis(initial_rect.x0 + dx, ox);
            let ty = snap_axis(initial_rect.y0 + dy, oy);
            (tx - initial_rect.x0, ty - initial_rect.y0)
        }
        DrawingHandleKind::TopLeft | DrawingHandleKind::CropTopLeft => (snap_x0, snap_y0),
        DrawingHandleKind::TopCenter | DrawingHandleKind::CropTop => (dx, snap_y0),
        DrawingHandleKind::TopRight | DrawingHandleKind::CropTopRight => (snap_x1, snap_y0),
        DrawingHandleKind::MiddleLeft | DrawingHandleKind::CropLeft => (snap_x0, dy),
        DrawingHandleKind::MiddleRight | DrawingHandleKind::CropRight => (snap_x1, dy),
        DrawingHandleKind::BottomLeft | DrawingHandleKind::CropBottomLeft => (snap_x0, snap_y1),
        DrawingHandleKind::BottomCenter | DrawingHandleKind::CropBottom => (dx, snap_y1),
        DrawingHandleKind::BottomRight | DrawingHandleKind::CropBottomRight => (snap_x1, snap_y1),
        DrawingHandleKind::Rotate => raw_delta_pt,
    }
}

/// Applies Snap-to-Grid to a raw drawing drag delta for floating drawings (non-rotating handles).
#[must_use]
pub fn snap_drawing_drag_delta(
    initial_rect: kurbo::Rect,
    kind: DrawingHandleKind,
    raw_delta_pt: (f64, f64),
    is_floating: bool,
    grid_spacing_pt: f64,
    enabled: bool,
    alt_bypass: bool,
) -> (f64, f64) {
    snap_drawing_drag_delta_with_origin(
        initial_rect,
        kind,
        raw_delta_pt,
        is_floating,
        DrawingSnapGrid {
            origin_pt: (0.0, 0.0),
            spacing_pt: grid_spacing_pt,
            enabled,
            alt_bypass,
        },
    )
}

/// Computes live preview bounds during a drawing handle drag with optional Snap-to-Grid.
#[must_use]
pub fn preview_drawing_drag_snapped(
    initial_rect: kurbo::Rect,
    kind: DrawingHandleKind,
    raw_delta_pt: (f64, f64),
    is_floating: bool,
    grid_spacing_pt: f64,
    enabled: bool,
    alt_bypass: bool,
) -> kurbo::Rect {
    let delta = snap_drawing_drag_delta(
        initial_rect,
        kind,
        raw_delta_pt,
        is_floating,
        grid_spacing_pt,
        enabled,
        alt_bypass,
    );
    preview_drawing_drag(initial_rect, kind, delta)
}

/// Commits an atomic drawing resize/crop/rotate/anchor command after drag release.
pub fn commit_drawing_drag(
    session: &mut EditorSession,
    drawing_id: NodeId,
    kind: DrawingHandleKind,
    initial_rect: kurbo::Rect,
    delta_pt: (f64, f64),
) -> Result<bool, CommandError> {
    match kind {
        DrawingHandleKind::TopLeft
        | DrawingHandleKind::TopCenter
        | DrawingHandleKind::TopRight
        | DrawingHandleKind::MiddleLeft
        | DrawingHandleKind::MiddleRight
        | DrawingHandleKind::BottomLeft
        | DrawingHandleKind::BottomCenter
        | DrawingHandleKind::BottomRight => {
            let preview = preview_drawing_drag(initial_rect, kind, delta_pt);
            let width_emu =
                ((preview.width().max(MIN_DRAWING_EXTENT_PT)) * EMU_PER_POINT).round() as i64;
            let height_emu =
                ((preview.height().max(MIN_DRAWING_EXTENT_PT)) * EMU_PER_POINT).round() as i64;
            let moves_origin = matches!(
                kind,
                DrawingHandleKind::TopLeft
                    | DrawingHandleKind::TopCenter
                    | DrawingHandleKind::TopRight
                    | DrawingHandleKind::MiddleLeft
                    | DrawingHandleKind::BottomLeft
            );
            let params = if moves_origin && drawing_is_floating(session, drawing_id) {
                json!({
                    "drawingId": drawing_id.0,
                    "widthEmu": width_emu,
                    "heightEmu": height_emu,
                    "position": {
                        "relativeFromH": "page",
                        "offsetXEmu": (preview.x0.max(0.0) * EMU_PER_POINT).round() as i64,
                        "relativeFromV": "page",
                        "offsetYEmu": (preview.y0.max(0.0) * EMU_PER_POINT).round() as i64,
                    }
                })
            } else {
                json!({
                    "drawingId": drawing_id.0,
                    "widthEmu": width_emu,
                    "heightEmu": height_emu
                })
            };
            let out = session
                .execute_command(CommandRequest::new(CommandId::new("image.resize")?, params))?;
            Ok(out.changed)
        }
        DrawingHandleKind::Rotate => {
            let base_deg = session
                .cached_layout()
                .and_then(|l| find_drawing_box(l, drawing_id))
                .map_or(0.0, |d| d.rotation_deg);
            let target_deg = base_deg + delta_pt.0 * 1.5;
            let rotation_60k = (target_deg * 60_000.0).round() as i32;
            let out = session.execute_command(CommandRequest::new(
                CommandId::new("image.transform")?,
                json!({
                    "drawingId": drawing_id.0,
                    "rotation60k": rotation_60k
                }),
            ))?;
            Ok(out.changed)
        }
        DrawingHandleKind::CropTopLeft
        | DrawingHandleKind::CropTop
        | DrawingHandleKind::CropTopRight
        | DrawingHandleKind::CropRight
        | DrawingHandleKind::CropBottomRight
        | DrawingHandleKind::CropBottom
        | DrawingHandleKind::CropBottomLeft
        | DrawingHandleKind::CropLeft => {
            commit_crop_handle_drag(session, drawing_id, kind, initial_rect, delta_pt)
        }
        DrawingHandleKind::Anchor => {
            let preview = preview_drawing_drag(initial_rect, kind, delta_pt);
            let out = session.execute_command(CommandRequest::new(
                CommandId::new("image.position")?,
                json!({
                    "drawingId": drawing_id.0,
                    "relativeFromH": "page",
                    "offsetXEmu": (preview.x0.max(0.0) * EMU_PER_POINT).round() as i64,
                    "relativeFromV": "page",
                    "offsetYEmu": (preview.y0.max(0.0) * EMU_PER_POINT).round() as i64,
                }),
            ))?;
            Ok(out.changed)
        }
    }
}

fn parse_string_list_capped(val: &serde_json::Value, cap: usize) -> Vec<String> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .take(cap)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_context_menu_rule_diagnostic(
    span: &serde_json::Value,
    category: rocx_proof::ProofCategory,
) -> Option<ContextMenuRuleDiagnostic> {
    let paragraph_id = span["paragraphId"].as_u64()?;
    let utf16_start = u32::try_from(span["utf16Start"].as_u64()?).ok()?;
    let utf16_end = u32::try_from(span["utf16End"].as_u64()?).ok()?;
    let rule_code = span["code"].as_str()?.to_owned();
    let message = span["message"].as_str()?.to_owned();
    let suggestions = parse_string_list_capped(&span["suggestions"], MAX_DIALOG_SUGGESTIONS.min(5));
    Some(ContextMenuRuleDiagnostic {
        category,
        rule_code,
        message,
        paragraph_id,
        utf16_start,
        utf16_end,
        suggestions,
    })
}

fn decode_utf16_slice_clean(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied())
        .filter_map(Result::ok)
        .collect()
}

fn extract_compliance_context(
    text: Option<&str>,
    start: u32,
    end: u32,
) -> (String, String, String) {
    let Some(text) = text else {
        return (String::new(), String::new(), String::new());
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    let s = (start as usize).min(units.len());
    let e = (end as usize).clamp(s, units.len());
    let ctx_before_start = s.saturating_sub(24);
    let ctx_after_end = (e + 24).min(units.len());
    let current_text = decode_utf16_slice_clean(&units[s..e]);
    let mut before = decode_utf16_slice_clean(&units[ctx_before_start..s]);
    if ctx_before_start > 0 {
        before.insert(0, '…');
    }
    let mut after = decode_utf16_slice_clean(&units[e..ctx_after_end]);
    if ctx_after_end < units.len() {
        after.push('…');
    }
    (current_text, before, after)
}

fn parse_context_menu_compliance_diagnostic(
    span: &serde_json::Value,
    active_text: Option<&str>,
) -> Option<ContextMenuComplianceDiagnostic> {
    let paragraph_id = span["paragraphId"].as_u64()?;
    let utf16_start = u32::try_from(span["utf16Start"].as_u64()?).ok()?;
    let utf16_end = u32::try_from(span["utf16End"].as_u64()?).ok()?;
    let rule_id = span["code"].as_str()?.to_owned();
    let message = span["message"].as_str()?.to_owned();
    let meta: rocx_proof::ComplianceSpanMeta =
        serde_json::from_value(span["compliance"].clone()).ok()?;
    let suggestions = parse_string_list_capped(&span["suggestions"], MAX_DIALOG_SUGGESTIONS.min(5));
    let (current_text, context_before, context_after) =
        extract_compliance_context(active_text, utf16_start, utf16_end);
    Some(ContextMenuComplianceDiagnostic {
        paragraph_id,
        utf16_start,
        utf16_end,
        rule_id,
        rule_title: meta.rule_title,
        domain: meta.domain,
        language: meta.language,
        message,
        source_ref: meta.source_ref,
        occurrence_hash: meta.occurrence_hash,
        current_text,
        context_before,
        context_after,
        suggestions,
    })
}

struct CaretProofingCollect {
    spelling_word: Option<String>,
    suggestions: Vec<String>,
    grammar_issue: Option<ContextMenuRuleDiagnostic>,
    compliance_issue: Option<ContextMenuComplianceDiagnostic>,
}

fn collect_caret_proofing_snapshot(session: &mut EditorSession) -> CaretProofingCollect {
    let mut out_collect = CaretProofingCollect {
        spelling_word: None,
        suggestions: Vec::new(),
        grammar_issue: None,
        compliance_issue: None,
    };

    let Ok(cmd) = CommandId::new("proof.suggestionsAtCaret") else {
        return out_collect;
    };
    let Ok(out) = session.execute_command(CommandRequest::new(cmd, json!({}))) else {
        return out_collect;
    };
    let active_text = DocumentImeController::active_paragraph_text(session);
    let Some(spans) = out.data["spans"].as_array() else {
        return out_collect;
    };
    let cap = MAX_DIALOG_SUGGESTIONS.min(5);
    for span in spans {
        let Ok(category) =
            serde_json::from_value::<rocx_proof::ProofCategory>(span["category"].clone())
        else {
            continue;
        };
        match category {
            rocx_proof::ProofCategory::Spelling => {
                if out_collect.spelling_word.is_none()
                    && let (Some(start), Some(end), Some(text)) = (
                        span["utf16Start"].as_u64(),
                        span["utf16End"].as_u64(),
                        active_text.as_deref(),
                    )
                {
                    out_collect.spelling_word = slice_utf16_str(text, start as usize, end as usize);
                    out_collect.suggestions = parse_string_list_capped(&span["suggestions"], cap);
                }
            }
            rocx_proof::ProofCategory::Compliance => {
                if out_collect.compliance_issue.is_none() {
                    out_collect.compliance_issue =
                        parse_context_menu_compliance_diagnostic(span, active_text.as_deref());
                }
            }
            rocx_proof::ProofCategory::Grammar | rocx_proof::ProofCategory::Style => {
                if out_collect.grammar_issue.is_none() {
                    out_collect.grammar_issue = parse_context_menu_rule_diagnostic(span, category);
                }
            }
        }
    }
    out_collect
}

fn collect_caret_synonyms(session: &mut EditorSession) -> (Option<String>, Vec<String>) {
    let Ok(cmd) = CommandId::new("proof.thesaurusLookup") else {
        return (None, Vec::new());
    };
    let Ok(out) = session.execute_command(CommandRequest::new(cmd, json!({}))) else {
        return (None, Vec::new());
    };
    if out.data["found"].as_bool() != Some(true) {
        return (None, Vec::new());
    }
    let Some(query) = out.data["query"].as_str().map(str::to_owned) else {
        return (None, Vec::new());
    };
    let entry: Option<rocx_contracts::ThesaurusEntry> =
        serde_json::from_value(out.data["entry"].clone())
            .ok()
            .flatten();
    let Some(entry) = entry else {
        return (None, Vec::new());
    };
    let mut seen = BTreeSet::new();
    seen.insert(query.to_lowercase());
    let mut synonyms = Vec::new();
    for sense in entry.senses {
        for candidate in sense.synonyms {
            let trimmed = candidate.trim();
            if trimmed.is_empty() || !seen.insert(trimmed.to_lowercase()) {
                continue;
            }
            synonyms.push(trimmed.to_owned());
            if synonyms.len() >= 5 {
                return (Some(query), synonyms);
            }
        }
    }
    if synonyms.is_empty() {
        return (None, Vec::new());
    }
    (Some(query), synonyms)
}

/// Builds proofing suggestions and contextual flags at the active caret for `PopupMenu`.
#[must_use]
pub fn build_context_menu_snapshot(session: &mut EditorSession) -> CanvasContextMenuSnapshot {
    let proofing = collect_caret_proofing_snapshot(session);
    let (synonym_word, synonyms) = collect_caret_synonyms(session);

    let hyperlink_id = find_hyperlink_at_caret(session);
    let can_add_comment = can_execute_command(session, "comment.create");
    let (active_revision_group_id, can_accept_change, can_reject_change) =
        resolve_context_menu_revision_state(session);
    let (active_comment_id, active_comment_is_current_user, can_edit_comment, can_remove_comment) =
        resolve_context_menu_comment_state(session);
    let snap = session.snapshot();
    CanvasContextMenuSnapshot {
        spelling_word: proofing.spelling_word,
        suggestions: proofing.suggestions,
        grammar_issue: proofing.grammar_issue,
        compliance_issue: proofing.compliance_issue,
        synonym_word,
        synonyms,
        in_table: selection_in_table(session),
        has_selection: !session.selection().is_caret_collapsed()
            || session.selection().selected_drawing().is_some(),
        has_drawing: session.selection().selected_drawing().is_some(),
        has_hyperlink: hyperlink_id.is_some(),
        hyperlink_id,
        can_undo: snap.can_undo,
        can_redo: snap.can_redo,
        can_add_comment,
        active_revision_group_id,
        can_accept_change,
        can_reject_change,
        active_comment_id,
        active_comment_is_current_user,
        can_edit_comment,
        can_remove_comment,
    }
}

fn can_execute_command(session: &EditorSession, command: &str) -> bool {
    CommandId::new(command)
        .ok()
        .is_some_and(|cmd| session.can_execute(&cmd).enabled)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RevSpan {
    start: usize,
    end: usize,
    rev_node_id: Option<NodeId>,
}

fn resolve_context_menu_revision_state(session: &EditorSession) -> (Option<u64>, bool, bool) {
    let Some((part_id, rev_node_id)) = active_revision_node_at_selection(session) else {
        return (None, false, false);
    };
    let Ok(inv) = RevisionInventory::scan(session.package()) else {
        return (None, false, false);
    };
    let filter = session.markup_filter();
    let Some(group) = inv.groups.iter().find(|g| {
        g.atoms
            .iter()
            .any(|a| a.part_id == part_id && a.node_id == rev_node_id)
    }) else {
        return (None, false, false);
    };
    if !group.is_visible(filter) {
        return (None, false, false);
    }
    let all_authors_visible = group
        .atoms
        .iter()
        .all(|atom| filter.is_author_visible(atom.author()));
    let resolvable = !group.locked && !group.revision_ids.is_empty() && all_authors_visible;
    let can_accept = resolvable && can_execute_command(session, "review.acceptChange");
    let can_reject = resolvable && can_execute_command(session, "review.rejectChange");
    (Some(group.group_id.0), can_accept, can_reject)
}

fn resolve_context_menu_comment_state(
    session: &EditorSession,
) -> (Option<String>, bool, bool, bool) {
    let filter = session.markup_filter();
    if !filter.show_comments {
        return (None, false, false, false);
    }
    let Ok(threads) = CommentService::list_threads(session.package(), None) else {
        return (None, false, false, false);
    };
    let threads_by_id: BTreeMap<&str, &CommentThread> = threads
        .iter()
        .filter(|t| filter.is_author_visible(&t.root.author))
        .map(|t| (t.root.id.as_str(), t))
        .collect();
    if threads_by_id.is_empty() {
        return (None, false, false, false);
    }

    let focus = session.selection().focus();
    let Some(part) = session.package().part(&focus.part_id) else {
        return (None, false, false, false);
    };
    let mut open_at_entry = Vec::new();
    let Some(para) =
        find_para_collecting_open_comments(&part.root, focus.paragraph_id, &mut open_at_entry, 0)
    else {
        return (None, false, false, false);
    };

    let mut walk = CommentSpanWalk::new(session.markup_mode(), filter, &open_at_entry);
    walk.walk_paragraph(para);
    let range = select_comment_span_range(session, walk.cursor);
    let Some(thread) =
        pick_comment_at_range(&walk.spans, &threads_by_id, range, session.active_comment_id())
    else {
        return (None, false, false, false);
    };

    let is_own = is_comment_authored_by_current_user(&thread.root.author, &session.author().name);
    let can_remove = can_execute_command(session, "comment.delete");
    let can_edit = is_own && can_execute_command(session, "comment.edit");
    (Some(thread.root.id.clone()), is_own, can_edit, can_remove)
}

fn update_open_comment_stack(elem: &OoxmlElement, open: &mut Vec<String>) {
    let Some(cid) = elem.wml_attr("id") else {
        return;
    };
    if elem.kind == NodeKind::CommentRangeStart || elem.is_wml("commentRangeStart") {
        if !open.iter().any(|existing| existing == cid) {
            open.push(cid.to_owned());
        }
    } else if elem.kind == NodeKind::CommentRangeEnd || elem.is_wml("commentRangeEnd") {
        open.retain(|existing| existing != cid);
    }
}

fn find_para_collecting_open_comments<'a>(
    elem: &'a OoxmlElement,
    target_para: NodeId,
    open: &mut Vec<String>,
    depth: usize,
) -> Option<&'a OoxmlElement> {
    if depth > 256 {
        return None;
    }
    if elem.id == target_para {
        return Some(elem);
    }
    if elem.is_wml("txbxContent") {
        let mut inner_open = Vec::new();
        for child in &elem.children {
            if let Some(ce) = child.as_element()
                && let Some(found) =
                    find_para_collecting_open_comments(ce, target_para, &mut inner_open, depth + 1)
            {
                *open = inner_open;
                return Some(found);
            }
        }
        return None;
    }
    update_open_comment_stack(elem, open);
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) =
                find_para_collecting_open_comments(ce, target_para, open, depth + 1)
        {
            return Some(found);
        }
    }
    None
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
            if let Some(content) = elem.children.iter().filter_map(OoxmlNode::as_element).find(|c| {
                c.kind == NodeKind::ContentControlContent
                    || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
            }) {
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

fn leaf_utf16_len(elem: &OoxmlElement, allow_del: bool) -> Option<usize> {
    let is_text = elem.kind == NodeKind::Text
        || (allow_del && elem.kind == NodeKind::DeletedText)
        || (elem.kind == NodeKind::Generic
            && (elem.is_wml("t") || (allow_del && elem.is_wml("delText"))));
    if is_text {
        let len = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_text)
            .map(|t| t.value.encode_utf16().count())
            .sum();
        return Some(len);
    }
    let is_unit = matches!(
        elem.kind,
        NodeKind::Tab
            | NodeKind::HardBreak
            | NodeKind::Drawing
            | NodeKind::EmbeddedObject
            | NodeKind::NoteReference
    ) || (elem.kind == NodeKind::Generic
        && (elem.is_wml("noBreakHyphen")
            || elem.is_wml("softHyphen")
            || elem.is_wml("sym")
            || elem.is_wml("object")));
    is_unit.then_some(1)
}

fn select_comment_span_range(session: &EditorSession, para_len: usize) -> (usize, usize) {
    let focus = session.selection().focus();
    let focus_off = focus.utf16_offset as usize;
    if session.selection().is_caret_collapsed() {
        return (focus_off, focus_off);
    }
    let anchor = session.selection().anchor();
    if anchor.part_id == focus.part_id && anchor.paragraph_id == focus.paragraph_id {
        let a = anchor.utf16_offset as usize;
        return (a.min(focus_off), a.max(focus_off));
    }
    let ordered = session.ordered_selection();
    if ordered.end.part_id == focus.part_id && ordered.end.paragraph_id == focus.paragraph_id {
        (0, focus_off)
    } else {
        (focus_off, para_len.max(focus_off))
    }
}

fn pick_comment_at_range<'a>(
    spans: &[(String, usize, usize)],
    threads_by_id: &BTreeMap<&'a str, &'a CommentThread>,
    range: (usize, usize),
    preferred_id: Option<&str>,
) -> Option<&'a CommentThread> {
    let (lo, hi) = range;
    let mut best: Option<(&CommentThread, bool, usize)> = None;
    for (cid, s, e) in spans {
        let Some(&thread) = threads_by_id.get(cid.as_str()) else {
            continue;
        };
        let (matched, interior) = if lo == hi {
            if *s < *e {
                (*s <= lo && lo <= *e, *s < lo && lo < *e)
            } else {
                (lo.abs_diff(*s) <= 1, lo == *s)
            }
        } else if *s < *e {
            (*s < hi && lo < *e, true)
        } else {
            (lo <= *s && *s <= hi, true)
        };
        if !matched {
            continue;
        }
        let is_pref = preferred_id == Some(thread.root.id.as_str());
        if is_pref {
            return Some(thread);
        }
        let width = e.saturating_sub(*s);
        let replace = match best {
            None => true,
            Some((_, prev_interior, prev_width)) => {
                (interior && !prev_interior) || (interior == prev_interior && width < prev_width)
            }
        };
        if replace {
            best = Some((thread, interior, width));
        }
    }
    best.map(|(thread, _, _)| thread)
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

fn active_revision_node_at_selection(session: &EditorSession) -> Option<(PartId, NodeId)> {
    let focus = session.selection().focus();
    let part = session.package().part(&focus.part_id)?;
    let filter = session.markup_filter();
    let (para, block_rev) =
        find_paragraph_and_block_revision(&part.root, focus.paragraph_id, filter, None, 0)?;

    let mut walk = RevWalkState::new(session.markup_mode(), filter);
    for child in &para.children {
        if let Some(elem) = child.as_element() {
            collect_rev_inline_elem(elem, 0, None, false, &mut walk);
        }
    }

    let focus_off = focus.utf16_offset as usize;
    let mut matched = revision_at_offset(&walk.spans, focus_off);
    if matched.is_none() && !session.selection().is_caret_collapsed() {
        let anchor = session.selection().anchor();
        if anchor.part_id == focus.part_id && anchor.paragraph_id == focus.paragraph_id {
            matched = revision_in_range(&walk.spans, anchor.utf16_offset as usize, focus_off);
        }
    }
    let rev_id = matched
        .or(block_rev)
        .or_else(|| paragraph_level_revision_node(para, filter, focus_off == walk.cursor));
    rev_id.map(|nid| (focus.part_id.clone(), nid))
}

fn revision_at_offset(spans: &[RevSpan], offset: usize) -> Option<NodeId> {
    if let Some(span) = spans.iter().find(|s| s.start <= offset && offset < s.end) {
        return span.rev_node_id;
    }
    spans
        .iter()
        .rev()
        .find(|s| s.start <= offset && offset <= s.end)
        .and_then(|s| s.rev_node_id)
}

fn revision_in_range(spans: &[RevSpan], a: usize, b: usize) -> Option<NodeId> {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    spans
        .iter()
        .find(|s| s.start < hi && s.end > lo && s.rev_node_id.is_some())
        .and_then(|s| s.rev_node_id)
}

fn rev_elem_author_visible(elem: &OoxmlElement, filter: &MarkupFilter) -> bool {
    filter.is_author_visible(elem.wml_attr("author").unwrap_or(""))
}

fn is_wml_ins_or_move_to(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
    ) || (elem.kind == NodeKind::Generic && (elem.is_wml("ins") || elem.is_wml("moveTo")))
}

fn is_wml_del_or_move_from(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
    ) || (elem.kind == NodeKind::Generic && (elem.is_wml("del") || elem.is_wml("moveFrom")))
}

fn row_revision_marker(tr: &OoxmlElement, filter: &MarkupFilter) -> Option<NodeId> {
    if !filter.show_insertions_deletions {
        return None;
    }
    let tr_pr = tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("trPr"))?;
    tr_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| {
            (c.is_wml("del") || c.is_wml("ins"))
                && c.wml_attr("id").is_some_and(|v| !v.trim().is_empty())
                && rev_elem_author_visible(c, filter)
        })
        .map(|c| c.id)
}

fn find_paragraph_and_block_revision<'a>(
    elem: &'a OoxmlElement,
    target_para: NodeId,
    filter: &MarkupFilter,
    block_rev: Option<NodeId>,
    depth: usize,
) -> Option<(&'a OoxmlElement, Option<NodeId>)> {
    if depth > 256 {
        return None;
    }
    if elem.id == target_para {
        return Some((elem, block_rev));
    }
    let mut next_rev = block_rev;
    if (is_wml_ins_or_move_to(elem) || is_wml_del_or_move_from(elem))
        && filter.show_insertions_deletions
        && rev_elem_author_visible(elem, filter)
    {
        next_rev = Some(elem.id);
    } else if elem.kind == NodeKind::TableRow || elem.is_wml("tr") {
        next_rev = row_revision_marker(elem, filter).or(next_rev);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) =
                find_paragraph_and_block_revision(ce, target_para, filter, next_rev, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn collect_rev_inline_children(
    children: &[OoxmlNode],
    depth: usize,
    active_rev: Option<NodeId>,
    allow_del: bool,
    walk: &mut RevWalkState<'_>,
) {
    for child in children {
        if let Some(elem) = child.as_element() {
            collect_rev_inline_elem(elem, depth + 1, active_rev, allow_del, walk);
        }
    }
}

fn collect_rev_inline_elem(
    elem: &OoxmlElement,
    depth: usize,
    active_rev: Option<NodeId>,
    allow_del: bool,
    walk: &mut RevWalkState<'_>,
) {
    if depth > MAX_INLINE_WALK_DEPTH || elem.is_wml("txbxContent") || is_skipped_non_rev(elem) {
        return;
    }
    if is_wml_ins_or_move_to(elem) {
        if walk.mode == MarkupViewMode::Original {
            return;
        }
        let next_rev = if walk.filter.show_insertions_deletions
            && rev_elem_author_visible(elem, walk.filter)
        {
            Some(elem.id)
        } else {
            active_rev
        };
        collect_rev_inline_children(&elem.children, depth, next_rev, allow_del, walk);
        return;
    }
    if is_wml_del_or_move_from(elem) {
        let visible =
            walk.filter.show_insertions_deletions && rev_elem_author_visible(elem, walk.filter);
        let include = match walk.mode {
            MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => false,
            MarkupViewMode::Original => true,
            MarkupViewMode::AllMarkup => visible,
        };
        if !include {
            return;
        }
        let next_rev = if visible { Some(elem.id) } else { active_rev };
        collect_rev_inline_children(&elem.children, depth, next_rev, true, walk);
        return;
    }
    if collect_rev_leaf(elem, allow_del, active_rev, walk) {
        return;
    }
    if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
        let fmt_rev = find_visible_rpr_change_id(elem, walk.filter);
        let effective = fmt_rev.or(active_rev);
        collect_rev_inline_children(&elem.children, depth, effective, allow_del, walk);
        return;
    }
    if elem.kind == NodeKind::ContentControl {
        if let Some(content) = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| {
                c.kind == NodeKind::ContentControlContent
                    || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
            })
        {
            collect_rev_inline_children(&content.children, depth, active_rev, allow_del, walk);
        }
        return;
    }
    if matches!(elem.kind, NodeKind::Hyperlink | NodeKind::FldSimple)
        || is_transparent_generic_inline(elem)
    {
        collect_rev_inline_children(&elem.children, depth, active_rev, allow_del, walk);
    }
}

fn is_skipped_non_rev(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::InstrText
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "delInstrText" | "instrText" | "fldChar"
            ))
}

fn collect_rev_leaf(
    elem: &OoxmlElement,
    allow_del: bool,
    rev: Option<NodeId>,
    walk: &mut RevWalkState<'_>,
) -> bool {
    let is_text = elem.kind == NodeKind::Text
        || (allow_del && elem.kind == NodeKind::DeletedText)
        || (elem.kind == NodeKind::Generic
            && (elem.is_wml("t") || (allow_del && elem.is_wml("delText"))));
    if is_text {
        for child in &elem.children {
            if let Some(t) = child.as_text() {
                walk.push_span(t.value.encode_utf16().count(), rev);
            }
        }
        return true;
    }
    let is_unit = matches!(
        elem.kind,
        NodeKind::Tab
            | NodeKind::HardBreak
            | NodeKind::Drawing
            | NodeKind::EmbeddedObject
            | NodeKind::NoteReference
    ) || (elem.kind == NodeKind::Generic
        && (elem.is_wml("noBreakHyphen")
            || elem.is_wml("softHyphen")
            || elem.is_wml("sym")
            || elem.is_wml("object")));
    if is_unit {
        walk.push_span(1, rev);
        return true;
    }
    false
}

fn find_visible_rpr_change_id(run: &OoxmlElement, filter: &MarkupFilter) -> Option<NodeId> {
    if !filter.show_formatting {
        return None;
    }
    let rpr = run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::RunProperties || c.is_wml("rPr"))?;
    rpr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("rPrChange") && rev_elem_author_visible(c, filter))
        .map(|c| c.id)
}

fn paragraph_level_revision_node(
    para: &OoxmlElement,
    filter: &MarkupFilter,
    at_end: bool,
) -> Option<NodeId> {
    let p_pr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties || c.is_wml("pPr"))?;
    if at_end && filter.show_insertions_deletions {
        let p_rpr = p_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::RunProperties || c.is_wml("rPr"));
        if let Some(rpr) = p_rpr
            && let Some(mark) = rpr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| {
                    (is_wml_ins_or_move_to(c) || is_wml_del_or_move_from(c))
                        && rev_elem_author_visible(c, filter)
                })
        {
            return Some(mark.id);
        }
    }
    if filter.show_formatting {
        return p_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("pPrChange") && rev_elem_author_visible(c, filter))
            .map(|c| c.id);
    }
    None
}

fn find_hyperlink_at_caret(session: &EditorSession) -> Option<NodeId> {
    let focus = session.selection().focus();
    let part = session.package().part(&focus.part_id)?;
    let para = find_element_in_part(part, focus.paragraph_id)?;
    find_hyperlink_in_element(para, focus.utf16_offset)
}

fn find_hyperlink_in_element(para: &OoxmlElement, target_utf16: u32) -> Option<NodeId> {
    let mut cursor_u16 = 0u32;
    walk_hyperlink_children(&para.children, 0, target_utf16, &mut cursor_u16)
}

#[doc(hidden)]
#[must_use]
pub fn find_hyperlink_in_element_for_test(
    para: &OoxmlElement,
    target_utf16: u32,
) -> Option<NodeId> {
    find_hyperlink_in_element(para, target_utf16)
}

fn is_skipped_in_final_text(elem: &OoxmlElement) -> bool {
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
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "del" | "moveFrom" | "delText" | "delInstrText" | "instrText" | "fldChar"
            ))
}

fn is_transparent_generic_inline(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "smartTag" | "dir" | "bdo" | "customXml"
        )
}

fn walk_hyperlink_children(
    children: &[OoxmlNode],
    depth: usize,
    target_utf16: u32,
    cursor_u16: &mut u32,
) -> Option<NodeId> {
    for child in children {
        if let Some(elem) = child.as_element()
            && let Some(found) = walk_hyperlink_elem(elem, depth + 1, target_utf16, cursor_u16)
        {
            return Some(found);
        }
    }
    None
}

fn walk_hyperlink_elem(
    elem: &OoxmlElement,
    depth: usize,
    target_utf16: u32,
    cursor_u16: &mut u32,
) -> Option<NodeId> {
    if depth > MAX_INLINE_WALK_DEPTH || is_skipped_in_final_text(elem) {
        return None;
    }
    if elem.kind == NodeKind::Hyperlink
        || (elem.kind == NodeKind::Generic && elem.is_wml("hyperlink"))
    {
        let start = *cursor_u16;
        if let Some(nested) =
            walk_hyperlink_children(&elem.children, depth, target_utf16, cursor_u16)
        {
            return Some(nested);
        }
        if target_utf16 >= start && target_utf16 <= *cursor_u16 {
            return Some(elem.id);
        }
        return None;
    }
    match elem.kind {
        NodeKind::Text => {
            for child in &elem.children {
                if let Some(t) = child.as_text() {
                    let len16 = u32::try_from(t.value.encode_utf16().count()).unwrap_or(u32::MAX);
                    *cursor_u16 = cursor_u16.saturating_add(len16);
                }
            }
            None
        }
        NodeKind::Tab
        | NodeKind::HardBreak
        | NodeKind::Drawing
        | NodeKind::NoteReference
        | NodeKind::EmbeddedObject => {
            *cursor_u16 = cursor_u16.saturating_add(1);
            None
        }
        NodeKind::ContentControl => {
            let content = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| {
                    c.kind == NodeKind::ContentControlContent
                        || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
                })?;
            walk_hyperlink_children(&content.children, depth, target_utf16, cursor_u16)
        }
        NodeKind::Run
        | NodeKind::RevisionInsert
        | NodeKind::RevisionMoveTo
        | NodeKind::FldSimple => {
            walk_hyperlink_children(&elem.children, depth, target_utf16, cursor_u16)
        }
        NodeKind::Generic => walk_generic_hyperlink_elem(elem, depth, target_utf16, cursor_u16),
        _ => None,
    }
}

fn walk_generic_hyperlink_elem(
    elem: &OoxmlElement,
    depth: usize,
    target_utf16: u32,
    cursor_u16: &mut u32,
) -> Option<NodeId> {
    if elem.is_wml("noBreakHyphen")
        || elem.is_wml("softHyphen")
        || elem.is_wml("sym")
        || elem.is_wml("object")
    {
        *cursor_u16 = cursor_u16.saturating_add(1);
        return None;
    }
    if elem.is_wml("r")
        || elem.is_wml("ins")
        || elem.is_wml("moveTo")
        || is_transparent_generic_inline(elem)
    {
        return walk_hyperlink_children(&elem.children, depth, target_utf16, cursor_u16);
    }
    None
}

fn word_span_utf16_at(text: &str, utf16_offset: u32) -> Option<(u32, u32)> {
    let mut tokens: Vec<(u32, u32, bool)> = Vec::new();
    let mut u16_acc = 0u32;
    for ch in text.chars() {
        let len = ch.len_utf16() as u32;
        let is_word = ch.is_alphanumeric() || ch == '_';
        tokens.push((u16_acc, u16_acc.saturating_add(len), is_word));
        u16_acc = u16_acc.saturating_add(len);
    }
    if tokens.is_empty() {
        return None;
    }
    let target_idx = tokens
        .iter()
        .position(|(s, e, _)| utf16_offset >= *s && utf16_offset < *e)
        .or_else(|| {
            if utf16_offset > 0 {
                tokens
                    .iter()
                    .position(|(s, e, _)| utf16_offset > *s && utf16_offset <= *e)
            } else {
                Some(0)
            }
        })?;
    if !tokens[target_idx].2 {
        return None;
    }
    let mut lo = target_idx;
    while lo > 0 && tokens[lo - 1].2 {
        lo -= 1;
    }
    let mut hi = target_idx;
    while hi + 1 < tokens.len() && tokens[hi + 1].2 {
        hi += 1;
    }
    Some((tokens[lo].0, tokens[hi].1))
}

fn slice_utf16_str(text: &str, start: usize, end: usize) -> Option<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if start >= end || end > units.len() {
        return None;
    }
    String::from_utf16(&units[start..end]).ok()
}

fn hyperlink_in_blocks(blocks: &[BlockBox], page_pt: (f64, f64)) -> Option<String> {
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                if let Some(target) = hyperlink_in_paragraph(para, page_pt) {
                    return Some(target);
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(target) = hyperlink_in_blocks(&cell.blocks, page_pt) {
                            return Some(target);
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    None
}

fn hyperlink_in_paragraph(para: &ParagraphBox, page_pt: (f64, f64)) -> Option<String> {
    for line in para.lines.iter() {
        if page_pt.1 < line.rect.y0 || page_pt.1 > line.rect.y1 {
            continue;
        }
        for run in line.runs.iter() {
            if page_pt.0 >= run.x_pt
                && page_pt.0 <= run.x_pt + run.width_pt
                && let Some(target) = &run.hyperlink_target
            {
                return Some(target.as_ref().to_owned());
            }
        }
    }
    None
}

fn find_inline_drawing_at_pt_in_page(
    page: &PageLayout,
    pt: kurbo::Point,
) -> Option<(NodeId, PartId, kurbo::Rect)> {
    find_inline_spacer_in_page(page, &|sp| {
        let rect = kurbo::Rect::new(
            sp.x_pt,
            sp.y_pt,
            sp.x_pt + sp.width_pt,
            sp.y_pt + sp.height_pt,
        );
        if !rect.contains(pt) {
            return None;
        }
        match &sp.kind {
            InlineSpacerKind::InlineDrawing(Some(d)) => Some((d.node_id, d.part_id.clone(), rect)),
            InlineSpacerKind::AttachmentCard(card) => {
                Some((card.node_id, card.part_id.clone(), rect))
            }
            _ => None,
        }
    })
}

/// Walks all laid-out inline spacers on `page` across columns, nested tables, headers, footers,
/// footnotes, and endnotes until `matcher` returns `Some`.
#[must_use]
pub fn find_inline_spacer_in_page<T>(
    page: &PageLayout,
    matcher: &dyn Fn(&InlineSpacerBox) -> Option<T>,
) -> Option<T> {
    for col in page.columns.iter() {
        if let Some(found) = find_inline_spacer_in_blocks(&col.blocks, matcher) {
            return Some(found);
        }
    }
    for hf in page.headers.iter().chain(page.footers.iter()) {
        if let Some(found) = find_inline_spacer_in_blocks(&hf.blocks, matcher) {
            return Some(found);
        }
    }
    find_inline_spacer_in_blocks(&page.footnotes, matcher)
        .or_else(|| find_inline_spacer_in_blocks(&page.endnotes, matcher))
}

fn find_inline_spacer_in_blocks<T>(
    blocks: &[BlockBox],
    matcher: &dyn Fn(&InlineSpacerBox) -> Option<T>,
) -> Option<T> {
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                for line in para.lines.iter() {
                    for sp in line.spacers.iter() {
                        if let Some(found) = matcher(sp) {
                            return Some(found);
                        }
                    }
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(found) = find_inline_spacer_in_blocks(&cell.blocks, matcher) {
                            return Some(found);
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    None
}

fn find_drawing_part_id_in_page(page: &PageLayout, drawing_id: NodeId) -> Option<PartId> {
    for anchor in page.floating_anchors.iter() {
        let matches = anchor.node_id == drawing_id
            || anchor
                .drawing
                .as_ref()
                .is_some_and(|d| d.node_id == drawing_id);
        if matches && let Some(d) = &anchor.drawing {
            return Some(d.part_id.clone());
        }
    }
    for col in page.columns.iter() {
        if let Some(d) = find_inline_drawing_box(&col.blocks, drawing_id) {
            return Some(d.part_id.clone());
        }
    }
    for hf in page.headers.iter().chain(page.footers.iter()) {
        if let Some(d) = find_inline_drawing_box(&hf.blocks, drawing_id) {
            return Some(d.part_id.clone());
        }
    }
    find_inline_drawing_box(&page.footnotes, drawing_id)
        .or_else(|| find_inline_drawing_box(&page.endnotes, drawing_id))
        .map(|d| d.part_id.clone())
}

fn find_drawing_paragraph_id(
    package: &OoxmlPackage,
    part_id: &PartId,
    drawing_id: NodeId,
) -> Option<NodeId> {
    let part = package.part(part_id)?;
    find_enclosing_paragraph(&part.root, drawing_id, None, 0)
}

fn find_enclosing_paragraph(
    elem: &OoxmlElement,
    target_id: NodeId,
    current_para: Option<NodeId>,
    depth: usize,
) -> Option<NodeId> {
    if depth > MAX_INLINE_WALK_DEPTH {
        return None;
    }
    let next_para = if elem.kind == NodeKind::Paragraph {
        Some(elem.id)
    } else {
        current_para
    };
    if elem.id == target_id {
        return next_para;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_enclosing_paragraph(ce, target_id, next_para, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn first_paragraph_in_part(package: &OoxmlPackage, part_id: &PartId) -> Option<NodeId> {
    let part = package.part(part_id)?;
    first_paragraph_in_elem(&part.root, 0)
}

fn first_paragraph_in_elem(elem: &OoxmlElement, depth: usize) -> Option<NodeId> {
    if depth > MAX_INLINE_WALK_DEPTH {
        return None;
    }
    if elem.kind == NodeKind::Paragraph {
        return Some(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = first_paragraph_in_elem(ce, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn drawing_is_floating(session: &EditorSession, drawing_id: NodeId) -> bool {
    if let Some(layout) = session.cached_layout() {
        for page in layout.pages.iter() {
            if page.floating_anchors.iter().any(|anchor| {
                anchor.node_id == drawing_id
                    || anchor
                        .drawing
                        .as_ref()
                        .is_some_and(|d| d.node_id == drawing_id)
            }) {
                return true;
            }
        }
    }
    find_drawing_element(session, drawing_id).is_some_and(|el| {
        el.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.kind == NodeKind::AnchoredDrawing || c.local_name.as_ref() == "anchor")
    })
}

fn find_drawing_element(session: &EditorSession, drawing_id: NodeId) -> Option<&OoxmlElement> {
    let focus_part = session.selection().focus().part_id;
    if let Some(part) = session.package().part(&focus_part)
        && let Some(el) = find_element_in_part(part, drawing_id)
    {
        return Some(el);
    }
    for part in session.package().parts().values() {
        if let Some(el) = find_element_in_part(part, drawing_id) {
            return Some(el);
        }
    }
    None
}

fn compute_crop_horizontal(
    kind: DrawingHandleKind,
    cur_left: i32,
    cur_right: i32,
    delta_x_pt: f64,
    width_pt: f64,
    cur_w_emu: i64,
) -> (i32, i32, i64) {
    match kind {
        DrawingHandleKind::CropLeft
        | DrawingHandleKind::CropTopLeft
        | DrawingHandleKind::CropBottomLeft => {
            compute_drag_crop_and_resize(cur_left, cur_right, delta_x_pt, width_pt, cur_w_emu)
        }
        DrawingHandleKind::CropRight
        | DrawingHandleKind::CropTopRight
        | DrawingHandleKind::CropBottomRight => {
            let (r, l, w) =
                compute_drag_crop_and_resize(cur_right, cur_left, -delta_x_pt, width_pt, cur_w_emu);
            (l, r, w)
        }
        _ => {
            let l = cur_left.clamp(0, 99_999);
            let r = cur_right.clamp(0, 99_999_i32.saturating_sub(l));
            (l, r, cur_w_emu)
        }
    }
}

fn compute_crop_vertical(
    kind: DrawingHandleKind,
    cur_top: i32,
    cur_bottom: i32,
    delta_y_pt: f64,
    height_pt: f64,
    cur_h_emu: i64,
) -> (i32, i32, i64) {
    match kind {
        DrawingHandleKind::CropTop
        | DrawingHandleKind::CropTopLeft
        | DrawingHandleKind::CropTopRight => {
            compute_drag_crop_and_resize(cur_top, cur_bottom, delta_y_pt, height_pt, cur_h_emu)
        }
        DrawingHandleKind::CropBottom
        | DrawingHandleKind::CropBottomLeft
        | DrawingHandleKind::CropBottomRight => {
            let (b, t, h) = compute_drag_crop_and_resize(
                cur_bottom,
                cur_top,
                -delta_y_pt,
                height_pt,
                cur_h_emu,
            );
            (t, b, h)
        }
        _ => {
            let t = cur_top.clamp(0, 99_999);
            let b = cur_bottom.clamp(0, 99_999_i32.saturating_sub(t));
            (t, b, cur_h_emu)
        }
    }
}

struct AnchorAxisPosition {
    relative_from: String,
    align: Option<String>,
    offset_emu: Option<i64>,
}

fn ooxml_element_text(el: &OoxmlElement) -> String {
    el.children
        .iter()
        .filter_map(|n| match n {
            OoxmlNode::Text(t) => Some(t.value.as_ref()),
            _ => None,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn read_anchor_axis_position(
    anchor: &OoxmlElement,
    axis_local: &str,
    default_rel: &str,
) -> AnchorAxisPosition {
    let axis = anchor
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.local_name.as_ref() == axis_local);
    let Some(el) = axis else {
        return AnchorAxisPosition {
            relative_from: default_rel.to_owned(),
            align: None,
            offset_emu: None,
        };
    };
    let relative_from = el
        .attr(&XmlNamespace::None, "relativeFrom")
        .filter(|s| !s.is_empty())
        .unwrap_or(default_rel)
        .to_owned();
    let align = el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.local_name.as_ref() == "align")
        .map(|c| ooxml_element_text(c))
        .filter(|s| !s.is_empty());
    let offset_emu = el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.local_name.as_ref() == "posOffset")
        .and_then(|c| ooxml_element_text(c).parse::<i64>().ok());
    AnchorAxisPosition {
        relative_from,
        align,
        offset_emu,
    }
}

fn apply_axis_position_json(
    pos_map: &mut serde_json::Map<String, serde_json::Value>,
    axis: AnchorAxisPosition,
    moves: bool,
    delta_emu: i64,
    fallback_coord_pt: f64,
    keys: (&str, &str, &str),
) {
    let (rel_key, align_key, offset_key) = keys;
    pos_map.insert(rel_key.to_owned(), json!(axis.relative_from));
    if moves && let Some(off) = axis.offset_emu {
        pos_map.insert(offset_key.to_owned(), json!(off.saturating_add(delta_emu)));
    } else if let Some(align) = axis.align {
        pos_map.insert(align_key.to_owned(), json!(align));
    } else if let Some(off) = axis.offset_emu {
        pos_map.insert(offset_key.to_owned(), json!(off));
    } else if moves && fallback_coord_pt.is_finite() {
        let base = (fallback_coord_pt * EMU_PER_POINT).round() as i64;
        pos_map.insert(offset_key.to_owned(), json!(base.saturating_add(delta_emu)));
    }
}

fn insert_floating_crop_position(
    session: &EditorSession,
    drawing_id: NodeId,
    params: &mut serde_json::Value,
    kind: DrawingHandleKind,
    initial_rect: kurbo::Rect,
    delta_emu: (i64, i64),
) {
    let moves_left = matches!(
        kind,
        DrawingHandleKind::CropLeft
            | DrawingHandleKind::CropTopLeft
            | DrawingHandleKind::CropBottomLeft
    );
    let moves_top = matches!(
        kind,
        DrawingHandleKind::CropTop
            | DrawingHandleKind::CropTopLeft
            | DrawingHandleKind::CropTopRight
    );
    if !moves_left && !moves_top {
        return;
    }
    let Some(drawing) = find_drawing_element(session, drawing_id) else {
        return;
    };
    let Some(anchor) = drawing
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::AnchoredDrawing || e.local_name.as_ref() == "anchor")
    else {
        return;
    };
    let Some(obj) = params.as_object_mut() else {
        return;
    };
    let pos_h = read_anchor_axis_position(anchor, "positionH", "column");
    let pos_v = read_anchor_axis_position(anchor, "positionV", "paragraph");
    let mut pos_map = serde_json::Map::new();
    apply_axis_position_json(
        &mut pos_map,
        pos_h,
        moves_left,
        delta_emu.0,
        initial_rect.x0,
        ("relativeFromH", "alignH", "offsetXEmu"),
    );
    apply_axis_position_json(
        &mut pos_map,
        pos_v,
        moves_top,
        delta_emu.1,
        initial_rect.y0,
        ("relativeFromV", "alignV", "offsetYEmu"),
    );
    obj.insert("position".to_owned(), serde_json::Value::Object(pos_map));
}

fn commit_crop_handle_drag(
    session: &mut EditorSession,
    drawing_id: NodeId,
    kind: DrawingHandleKind,
    initial_rect: kurbo::Rect,
    delta_pt: (f64, f64),
) -> Result<bool, CommandError> {
    let (cur_w_emu, cur_h_emu) =
        read_existing_drawing_extent_emu(session, drawing_id, initial_rect);
    let (cur_left, cur_top, cur_right, cur_bottom) =
        read_existing_drawing_crop(session, drawing_id);
    let width_pt = if initial_rect.width().is_finite() {
        initial_rect.width().max(1.0)
    } else {
        1.0
    };
    let height_pt = if initial_rect.height().is_finite() {
        initial_rect.height().max(1.0)
    } else {
        1.0
    };
    let (left, right, new_width_emu) =
        compute_crop_horizontal(kind, cur_left, cur_right, delta_pt.0, width_pt, cur_w_emu);
    let (top, bottom, new_height_emu) =
        compute_crop_vertical(kind, cur_top, cur_bottom, delta_pt.1, height_pt, cur_h_emu);
    let mut params = json!({
        "drawingId": drawing_id.0,
        "left": left,
        "top": top,
        "right": right,
        "bottom": bottom,
        "widthEmu": new_width_emu,
        "heightEmu": new_height_emu,
    });
    if drawing_is_floating(session, drawing_id) {
        insert_floating_crop_position(
            session,
            drawing_id,
            &mut params,
            kind,
            initial_rect,
            (
                cur_w_emu.saturating_sub(new_width_emu),
                cur_h_emu.saturating_sub(new_height_emu),
            ),
        );
    }
    let out =
        session.execute_command(CommandRequest::new(CommandId::new("image.crop")?, params))?;
    Ok(out.changed)
}

fn compute_drag_crop_and_resize(
    base_moved: i32,
    base_fixed: i32,
    inward_delta_pt: f64,
    initial_extent_pt: f64,
    cur_extent_emu: i64,
) -> (i32, i32, i64) {
    let fixed = base_fixed.clamp(0, 99_999);
    let max_moved = 99_999_i32.saturating_sub(fixed);
    let start_moved = base_moved.clamp(0, max_moved);
    if !inward_delta_pt.is_finite() {
        return (start_moved, fixed, cur_extent_emu);
    }
    let start_vis = (100_000_i32
        .saturating_sub(start_moved)
        .saturating_sub(fixed))
    .max(1);
    let extent_pt = initial_extent_pt.max(1.0);
    let max_inward_pt = (extent_pt - MIN_DRAWING_EXTENT_PT).max(0.0);
    let effective_delta_pt = if inward_delta_pt > 0.0 {
        inward_delta_pt.min(max_inward_pt)
    } else {
        inward_delta_pt
    };
    let ratio_delta = (effective_delta_pt / extent_pt).clamp(-1000.0, 1.0);
    let delta_src = (ratio_delta * f64::from(start_vis)).round() as i32;
    let moved = start_moved.saturating_add(delta_src).clamp(0, max_moved);
    let end_vis = (100_000_i32.saturating_sub(moved).saturating_sub(fixed)).max(1);
    let min_e_emu =
        ((MIN_DRAWING_EXTENT_PT * EMU_PER_POINT).round() as i64).min(cur_extent_emu.max(1));
    let max_e_emu = (1584.0 * EMU_PER_POINT).round() as i64;
    let scaled_e_emu = ((cur_extent_emu as f64) * (f64::from(end_vis) / f64::from(start_vis)))
        .round()
        .clamp(min_e_emu as f64, max_e_emu as f64) as i64;
    (moved, fixed, scaled_e_emu)
}

fn read_existing_drawing_extent_emu(
    session: &EditorSession,
    drawing_id: NodeId,
    fallback_rect: kurbo::Rect,
) -> (i64, i64) {
    if let Some(drawing) = find_drawing_element(session, drawing_id)
        && let Some(extent) = find_drawing_extent(drawing, 0)
    {
        let parse_emu = |name: &str| -> Option<i64> {
            extent
                .attr(&XmlNamespace::None, name)
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|v| *v > 0)
        };
        if let (Some(cx), Some(cy)) = (parse_emu("cx"), parse_emu("cy")) {
            return (cx, cy);
        }
    }
    let fw = (fallback_rect.width().max(MIN_DRAWING_EXTENT_PT) * EMU_PER_POINT).round() as i64;
    let fh = (fallback_rect.height().max(MIN_DRAWING_EXTENT_PT) * EMU_PER_POINT).round() as i64;
    (fw, fh)
}

fn find_drawing_extent(elem: &OoxmlElement, depth: usize) -> Option<&OoxmlElement> {
    if depth > MAX_INLINE_WALK_DEPTH {
        return None;
    }
    if elem.local_name.as_ref() == "extent" {
        return Some(elem);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_drawing_extent(ce, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn read_existing_drawing_crop(session: &EditorSession, drawing_id: NodeId) -> (i32, i32, i32, i32) {
    let Some(drawing) = find_drawing_element(session, drawing_id) else {
        return (0, 0, 0, 0);
    };
    let Some(src_rect) = find_picture_src_rect(drawing, 0) else {
        return (0, 0, 0, 0);
    };
    let parse_attr = |name: &str| -> i32 {
        src_rect
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == name)
            .and_then(|a| a.value.parse::<i64>().ok())
            .unwrap_or(0)
            .clamp(0, 99_999) as i32
    };
    (
        parse_attr("l"),
        parse_attr("t"),
        parse_attr("r"),
        parse_attr("b"),
    )
}

fn find_picture_src_rect(elem: &OoxmlElement, depth: usize) -> Option<&OoxmlElement> {
    if depth > MAX_INLINE_WALK_DEPTH {
        return None;
    }
    if elem.kind == NodeKind::PictureSrcRect || elem.local_name.as_ref() == "srcRect" {
        return Some(elem);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_picture_src_rect(ce, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn find_inline_drawing_rect_in_page(page: &PageLayout, target: NodeId) -> Option<kurbo::Rect> {
    for col in page.columns.iter() {
        if let Some(r) = find_inline_drawing_rect_in_blocks(&col.blocks, target) {
            return Some(r);
        }
    }
    for hf in page.headers.iter().chain(page.footers.iter()) {
        if let Some(r) = find_inline_drawing_rect_in_blocks(&hf.blocks, target) {
            return Some(r);
        }
    }
    find_inline_drawing_rect_in_blocks(&page.footnotes, target)
        .or_else(|| find_inline_drawing_rect_in_blocks(&page.endnotes, target))
}

fn find_inline_drawing_rect_in_blocks(blocks: &[BlockBox], target: NodeId) -> Option<kurbo::Rect> {
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                for line in para.lines.iter() {
                    for sp in line.spacers.iter() {
                        let matches_target = match &sp.kind {
                            InlineSpacerKind::InlineDrawing(Some(d)) => d.node_id == target,
                            InlineSpacerKind::AttachmentCard(card) => card.node_id == target,
                            _ => false,
                        };
                        if matches_target {
                            return Some(kurbo::Rect::new(
                                sp.x_pt,
                                sp.y_pt,
                                sp.x_pt + sp.width_pt,
                                sp.y_pt + sp.height_pt,
                            ));
                        }
                    }
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(r) = find_inline_drawing_rect_in_blocks(&cell.blocks, target) {
                            return Some(r);
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    None
}

fn find_drawing_box(layout: &DocumentLayout, target: NodeId) -> Option<Arc<DrawingBox>> {
    for page in layout.pages.iter() {
        for anchor in page.floating_anchors.iter() {
            let matches = anchor.node_id == target
                || anchor.drawing.as_ref().is_some_and(|d| d.node_id == target);
            if matches && let Some(d) = &anchor.drawing {
                return Some(Arc::clone(d));
            }
        }
        for col in page.columns.iter() {
            if let Some(d) = find_inline_drawing_box(&col.blocks, target) {
                return Some(d);
            }
        }
    }
    None
}

fn find_inline_drawing_box(blocks: &[BlockBox], target: NodeId) -> Option<Arc<DrawingBox>> {
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                for line in para.lines.iter() {
                    for sp in line.spacers.iter() {
                        if let InlineSpacerKind::InlineDrawing(Some(d)) = &sp.kind
                            && d.node_id == target
                        {
                            return Some(Arc::clone(d));
                        }
                    }
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(d) = find_inline_drawing_box(&cell.blocks, target) {
                            return Some(d);
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    None
}

/// Zoom increment per mouse-wheel step (`5%`).
pub const WHEEL_ZOOM_STEP: f64 = 0.05;

/// Computes the next clamped zoom factor (`MIN_ZOOM..=MAX_ZOOM`) for a `Ctrl`/`Cmd` + wheel event.
#[must_use]
pub fn compute_wheel_zoom(current: f64, delta_y: f32) -> f64 {
    if !current.is_finite() || current <= 0.0 {
        return DEFAULT_ZOOM;
    }
    let base = current.clamp(MIN_ZOOM, MAX_ZOOM);
    if !delta_y.is_finite() || delta_y == 0.0 {
        return base;
    }
    let step = if delta_y > 0.0 {
        WHEEL_ZOOM_STEP
    } else {
        -WHEEL_ZOOM_STEP
    };
    (base + step).clamp(MIN_ZOOM, MAX_ZOOM)
}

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

/// Returns `true` when `control_kind` has one-click toggle or popover interaction on canvas.
#[must_use]
pub fn is_interactive_form_control_kind(control_kind: &str) -> bool {
    matches!(
        control_kind,
        "checkbox" | "legacyCheckBox" | "dropDownList" | "dropdown" | "comboBox" | "date"
    )
}

/// Returns `true` for Word legacy form fields (`FORMCHECKBOX`, `FORMDROPDOWN`, `FORMTEXT`)
/// whose `node_id` refers to a `<w:fldChar>` rather than a `<w:sdt>`.
#[must_use]
pub fn is_legacy_form_control_kind(control_kind: &str) -> bool {
    matches!(
        control_kind,
        "legacyCheckBox" | "legacyDropDown" | "legacyTextInput"
    )
}

/// Resolves the active content control `<w:sdt>` `NodeId` from explicit selection, enclosing block SDT,
/// or inline SDT enclosing the current caret position.
#[must_use]
pub fn active_sdt_for_session(session: &EditorSession) -> Option<NodeId> {
    if let Some(id) = session.selection().selected_sdt() {
        return Some(id);
    }
    let ordered = session.ordered_selection();
    let part = session.package().part(&ordered.start.part_id)?;
    find_enclosing_sdt_in_elem(&part.root, ordered.start.paragraph_id, None).or_else(|| {
        let off = usize::try_from(ordered.start.utf16_offset).ok()?;
        find_element_in_part(part, ordered.start.paragraph_id)
            .and_then(|para| inline_sdt_at_utf16(para, off))
    })
}

fn find_enclosing_sdt_in_elem(
    elem: &OoxmlElement,
    target: NodeId,
    cur_sdt: Option<NodeId>,
) -> Option<NodeId> {
    let next_sdt = if elem.is_wml("sdt") {
        Some(elem.id)
    } else {
        cur_sdt
    };
    if elem.id == target {
        return next_sdt;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element()
            && let Some(found) = find_enclosing_sdt_in_elem(ce, target, next_sdt)
        {
            return Some(found);
        }
    }
    None
}

fn collect_sdt_controls_in_blocks(blocks: &[BlockBox], out: &mut Vec<SdtControlBox>) {
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                for ctl in para.sdt_controls.iter() {
                    out.push(ctl.clone());
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_sdt_controls_in_blocks(&cell.blocks, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn collect_page_sdt_controls(page: &PageLayout) -> Vec<SdtControlBox> {
    let mut out = Vec::new();
    for hf in page.headers.iter() {
        collect_sdt_controls_in_blocks(&hf.blocks, &mut out);
    }
    for col in page.columns.iter() {
        collect_sdt_controls_in_blocks(&col.blocks, &mut out);
    }
    for ctl_blocks in [&page.footnotes, &page.endnotes] {
        collect_sdt_controls_in_blocks(ctl_blocks, &mut out);
    }
    for hf in page.footers.iter() {
        collect_sdt_controls_in_blocks(&hf.blocks, &mut out);
    }
    out
}

/// Finds the innermost `SdtControlBox` at `page_pt` on `page_index`.
#[must_use]
pub fn hit_test_sdt_control_at_page_point(
    layout: &DocumentLayout,
    page_index: usize,
    page_pt: (f64, f64),
) -> Option<SdtControlBox> {
    let page = layout.pages.get(page_index)?;
    let pt = kurbo::Point::new(page_pt.0, page_pt.1);
    let controls = collect_page_sdt_controls(page);
    let mut best: Option<SdtControlBox> = None;
    let mut best_area = f64::INFINITY;
    for ctl in controls {
        if ctl.rect.width() <= 0.0 || ctl.rect.height() <= 0.0 {
            continue;
        }
        if ctl.rect.inflate(1.5, 1.5).contains(pt) {
            let area = (ctl.rect.width().max(0.0)) * (ctl.rect.height().max(0.0));
            if area <= best_area {
                best_area = area;
                best = Some(ctl);
            }
        }
    }
    best
}

/// Returns `(page_index, center_page_pt)` for the laid-out `SdtControlBox` matching `sdt_id`.
#[must_use]
pub fn sdt_control_center_on_page(
    layout: &DocumentLayout,
    sdt_id: NodeId,
) -> Option<(usize, (f64, f64))> {
    for (page_idx, page) in layout.pages.iter().enumerate() {
        for ctl in collect_page_sdt_controls(page) {
            if ctl.node_id == sdt_id {
                return Some((
                    page_idx,
                    (
                        (ctl.rect.x0 + ctl.rect.x1) * 0.5,
                        (ctl.rect.y0 + ctl.rect.y1) * 0.5,
                    ),
                ));
            }
        }
    }
    None
}

fn find_part_for_node(package: &OoxmlPackage, target_id: NodeId) -> Option<PartId> {
    for (part_id, part) in package.parts() {
        if !part_id.as_str().ends_with(".rels") && find_element_in_part(part, target_id).is_some() {
            return Some(part_id.clone());
        }
    }
    None
}

fn has_locked_sdt_ancestor(elem: &OoxmlElement, target: NodeId, ancestor_locked: bool) -> bool {
    let next_locked = ancestor_locked || elem_is_locked_sdt(elem);
    if elem.id == target {
        return next_locked;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element()
            && find_element_in_part_subtree(ce, target)
        {
            return has_locked_sdt_ancestor(ce, target, next_locked);
        }
    }
    false
}

fn find_element_in_part_subtree(elem: &OoxmlElement, target: NodeId) -> bool {
    if elem.id == target {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| find_element_in_part_subtree(ce, target))
}

fn elem_is_locked_sdt(elem: &OoxmlElement) -> bool {
    if !(elem.kind == NodeKind::ContentControl || elem.is_wml("sdt")) {
        return false;
    }
    let Some(pr) = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlProperties || e.is_wml("sdtPr"))
    else {
        return false;
    };
    pr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("lock"))
        .and_then(|l| l.wml_attr("val"))
        .is_some_and(|v| matches!(v, "contentLocked" | "sdtContentLocked"))
}

fn sdt_interaction_block_reason(
    session: &EditorSession,
    part_id: &PartId,
    ctl: &SdtControlBox,
) -> Option<&'static str> {
    if is_canvas_read_only(session) {
        return Some("disabledReason.viewing");
    }
    let prot = read_document_protection(session.package());
    if prot.enforced
        && !matches!(
            prot.edit,
            DocumentProtectionEdit::None | DocumentProtectionEdit::Forms
        )
    {
        return Some("disabledReason.viewing");
    }
    if read_tracking_settings(session.package()).track_revisions {
        return Some("disabledReason.trackedOnly");
    }
    if matches!(
        ctl.lock,
        ContentControlLock::ContentLocked | ContentControlLock::SdtContentLocked
    ) {
        return Some("disabledReason.contentLocked");
    }
    if let Some(part) = session.package().part(part_id) {
        if has_locked_sdt_ancestor(&part.root, ctl.node_id, false) {
            return Some("disabledReason.contentLocked");
        }
        if ctl.control_kind.as_ref() == "legacyCheckBox"
            && legacy_form_field_disabled(part, ctl.node_id)
        {
            return Some("disabledReason.unavailable");
        }
    }
    None
}

fn legacy_form_field_disabled(part: &OoxmlPart, fld_char_id: NodeId) -> bool {
    let Some(fc) = find_element_in_part(part, fld_char_id) else {
        return false;
    };
    let Some(ff_data) = fc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("ffData"))
    else {
        return false;
    };
    ff_data
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("enabled"))
        .and_then(|e| e.wml_attr("val"))
        .is_some_and(|v| matches!(v, "0" | "false" | "off"))
}

fn focus_session_on_sdt_control(
    session: &mut EditorSession,
    part_id: &PartId,
    ctl: &SdtControlBox,
) {
    let mut next_sel = if let Some(scope) = part_id_to_story_scope(session.package(), part_id)
        && let Some(part) = session.package().part(part_id)
        && let Some(pid) = find_first_or_enclosing_para(part, ctl.node_id)
    {
        let off = ctl.utf16_range.map_or(0, |(s, _)| s);
        DocumentSelection::collapsed(
            scope,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: pid,
                utf16_offset: off,
            },
        )
    } else {
        session.selection().clone()
    };
    if !is_legacy_form_control_kind(ctl.control_kind.as_ref()) {
        next_sel.set_selected_sdt(Some(ctl.node_id));
    }
    let _ = session.set_selection(next_sel);
}

fn find_first_or_enclosing_para(part: &OoxmlPart, target_id: NodeId) -> Option<NodeId> {
    fn walk_down(elem: &OoxmlElement) -> Option<NodeId> {
        if elem.kind == NodeKind::Paragraph {
            return Some(elem.id);
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(|c| walk_down(c))
    }
    fn walk_enclosing(
        elem: &OoxmlElement,
        target: NodeId,
        cur_p: Option<NodeId>,
    ) -> Option<NodeId> {
        let next_p = if elem.kind == NodeKind::Paragraph {
            Some(elem.id)
        } else {
            cur_p
        };
        if elem.id == target {
            return next_p;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(|c| walk_enclosing(c, target, next_p))
    }
    find_element_in_part(part, target_id)
        .and_then(walk_down)
        .or_else(|| walk_enclosing(&part.root, target_id, None))
}

/// Handles a single click on the document canvas against any interactive `SdtControlBox`.
pub fn apply_canvas_form_click(
    session: &mut EditorSession,
    page_index: usize,
    page_pt: (f64, f64),
) -> Option<CanvasFormClickOutcome> {
    let layout = session.ensure_layout().ok()?;
    let ctl = hit_test_sdt_control_at_page_point(layout, page_index, page_pt)?;
    let part_id = find_part_for_node(session.package(), ctl.node_id)
        .unwrap_or_else(|| session.package().main_part_id().clone());
    focus_session_on_sdt_control(session, &part_id, &ctl);
    if session.form_design_mode() {
        return Some(CanvasFormClickOutcome::Focused {
            sdt_id: ctl.node_id,
        });
    }

    match ctl.control_kind.as_ref() {
        "checkbox" => {
            if let Some(reason_key) = sdt_interaction_block_reason(session, &part_id, &ctl) {
                return Some(CanvasFormClickOutcome::Blocked {
                    sdt_id: ctl.node_id,
                    reason_key,
                });
            }
            let req = CommandRequest::new(
                CommandId::new("form.toggleCheckbox").ok()?,
                json!({ "sdtId": ctl.node_id.0 }),
            );
            match session.execute_command(req) {
                Ok(out) => Some(CanvasFormClickOutcome::CheckboxToggled {
                    sdt_id: ctl.node_id,
                    checked: out.data["checked"].as_bool().unwrap_or(false),
                }),
                Err(_) => Some(CanvasFormClickOutcome::Blocked {
                    sdt_id: ctl.node_id,
                    reason_key: "disabledReason.contentLocked",
                }),
            }
        }
        "legacyCheckBox" => {
            if let Some(reason_key) = sdt_interaction_block_reason(session, &part_id, &ctl) {
                return Some(CanvasFormClickOutcome::Blocked {
                    sdt_id: ctl.node_id,
                    reason_key,
                });
            }
            let next_checked = !ctl.checked.unwrap_or(false);
            let req = CommandRequest::new(
                CommandId::new("insert.legacyCheckbox").ok()?,
                json!({ "fldCharId": ctl.node_id.0, "checked": next_checked }),
            );
            match session.execute_command(req) {
                Ok(out) => Some(CanvasFormClickOutcome::CheckboxToggled {
                    sdt_id: ctl.node_id,
                    checked: out.data["checked"].as_bool().unwrap_or(next_checked),
                }),
                Err(err) => Some(CanvasFormClickOutcome::Blocked {
                    sdt_id: ctl.node_id,
                    reason_key: err
                        .disabled_reason_key()
                        .unwrap_or("disabledReason.unavailable"),
                }),
            }
        }
        "dropDownList" | "dropdown" | "comboBox" | "date" => {
            if let Some(reason_key) = sdt_interaction_block_reason(session, &part_id, &ctl) {
                return Some(CanvasFormClickOutcome::Blocked {
                    sdt_id: ctl.node_id,
                    reason_key,
                });
            }
            Some(CanvasFormClickOutcome::OpenPicker(build_picker_for_sdt(
                session, &part_id, page_index, &ctl,
            )))
        }
        _ => Some(CanvasFormClickOutcome::Focused {
            sdt_id: ctl.node_id,
        }),
    }
}

fn build_picker_for_sdt(
    session: &EditorSession,
    part_id: &PartId,
    page_index: usize,
    ctl: &SdtControlBox,
) -> InlineFormPickerState {
    let kind = match ctl.control_kind.as_ref() {
        "comboBox" => InlineFormPickerKind::ComboBox,
        "date" => InlineFormPickerKind::Date,
        _ => InlineFormPickerKind::DropDownList,
    };
    let current_value = if ctl.is_placeholder {
        String::new()
    } else {
        ctl.display_value.to_string()
    };
    let full_date = if kind == InlineFormPickerKind::Date {
        list_document_content_controls(session.package())
            .into_iter()
            .find(|s| s.sdt_id == ctl.node_id)
            .and_then(|s| s.full_date)
    } else {
        None
    };
    let input_text = match kind {
        InlineFormPickerKind::Date => full_date
            .map(|d| d.chars().take(10).collect())
            .unwrap_or_else(today_iso_date),
        InlineFormPickerKind::ComboBox => current_value.clone(),
        InlineFormPickerKind::DropDownList => String::new(),
    };
    InlineFormPickerState {
        sdt_id: ctl.node_id,
        part_id: part_id.clone(),
        page_index,
        anchor_rect_pt: ctl.rect,
        kind,
        items: ctl.items.to_vec(),
        current_value,
        date_format: ctl.date_format.clone(),
        input_text,
        validation_error: None,
    }
}

/// Dispatches `insert.setContentControlValue` for a Dropdown or ComboBox inline picker value.
pub fn apply_inline_form_picker_choice(
    session: &mut EditorSession,
    picker: &InlineFormPickerState,
    value: &str,
) -> Result<(), CommandError> {
    let req = CommandRequest::new(
        CommandId::new("insert.setContentControlValue")?,
        json!({
            "sdtId": picker.sdt_id.0,
            "kind": "list",
            "value": value,
        }),
    );
    session.execute_command(req)?;
    Ok(())
}

/// Dispatches `insert.setContentControlValue` for a Date inline picker ISO date (`YYYY-MM-DD`).
pub fn apply_inline_form_picker_date(
    session: &mut EditorSession,
    picker: &InlineFormPickerState,
    raw_date: &str,
) -> Result<(), CommandError> {
    let trimmed = raw_date.trim();
    let (y, m, d) = parse_iso_ymd(trimmed).ok_or_else(|| {
        CommandError::BadRequest(format!("expected YYYY-MM-DD date, got `{trimmed}`"))
    })?;
    let iso_day = format!("{y:04}-{m:02}-{d:02}");
    let formatted = format_date_by_pattern(picker.date_format.as_deref(), y, m, d);
    let req = CommandRequest::new(
        CommandId::new("insert.setContentControlValue")?,
        json!({
            "sdtId": picker.sdt_id.0,
            "kind": "date",
            "fullDate": iso_day,
            "displayText": formatted,
        }),
    );
    session.execute_command(req)?;
    Ok(())
}

fn parse_iso_ymd(raw: &str) -> Option<(i32, u32, u32)> {
    let date_part = raw.split('T').next().unwrap_or(raw).trim();
    let mut parts = date_part.split('-');
    let y: i32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=9999).contains(&y) || !(1..=12).contains(&m) {
        return None;
    }
    let max_d = match m {
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    (1..=max_d).contains(&d).then_some((y, m, d))
}

fn format_date_by_pattern(pattern: Option<&str>, y: i32, m: u32, d: u32) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    match pattern.map(str::trim) {
        Some("MM/dd/yyyy") => format!("{m:02}/{d:02}/{y:04}"),
        Some("dd/MM/yyyy") => format!("{d:02}/{m:02}/{y:04}"),
        Some("yyyy/MM/dd") => format!("{y:04}/{m:02}/{d:02}"),
        Some("MMMM d, yyyy") => {
            let name = MONTHS
                .get(m.saturating_sub(1) as usize)
                .copied()
                .unwrap_or("");
            format!("{name} {d}, {y:04}")
        }
        _ => format!("{y:04}-{m:02}-{d:02}"),
    }
}

/// Returns today's UTC date formatted as `YYYY-MM-DD`.
#[must_use]
pub fn today_iso_date() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let days = secs.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}

/// Intercepts `Tab` / `Shift+Tab` inside a content control or under `DocumentProtectionEdit::Forms`,
/// advancing focus to `form.nextField` / `form.prevField` in `tabIndex` order.
pub fn try_handle_form_tab_key(
    session: &mut EditorSession,
    forward: bool,
) -> Result<bool, CommandError> {
    if is_canvas_read_only(session) {
        return Ok(false);
    }
    let active_sdt = active_sdt_for_session(session);
    let prot = read_document_protection(session.package());
    let forms_active = prot.enforced && prot.edit == DocumentProtectionEdit::Forms;
    if active_sdt.is_none() && !forms_active {
        return Ok(false);
    }
    let cmd = if forward {
        "form.nextField"
    } else {
        "form.prevField"
    };
    let params = match active_sdt {
        Some(id) => json!({ "fromSdtId": id.0 }),
        None => json!({}),
    };
    let outcome = session.execute_command(CommandRequest::new(CommandId::new(cmd)?, params))?;
    Ok(forms_active || !outcome.data["sdtId"].is_null())
}

#[cfg(test)]
mod tests;
