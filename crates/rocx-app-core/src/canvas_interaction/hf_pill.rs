use super::{
    CaretPosition, CommandId, CommandRequest, DocumentProtectionEdit, DocumentSelection,
    DocumentViewMode, EditorSession, HeaderFooterCanvasOverlay, HeaderFooterKind, HeaderFooterPill,
    HeaderFooterPillAction, HeaderFooterType, HitTestScope, NodeId, NodeKind, NoteKind,
    OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, OrderedSelection, PageLayout, PartId,
    PartIndex, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    SafeClickLink, SectionHeaderFooterSummary, StoryScope, find_element_in_part, hit_test,
    hit_test_subdocument_at_page_point, is_paragraph_forms_protected, json,
    read_document_protection, read_section_hf_state, sanitize_hyperlink_url,
    select_subdocument_at_hit_with_extend,
};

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

pub(super) fn paragraph_in_table(
    session: &EditorSession,
    part_id: &PartId,
    paragraph_id: NodeId,
) -> bool {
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

pub(super) fn elem_contains_para_in_table(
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

pub(super) fn page_hf_type(
    page: &PageLayout,
    hf_summary: &SectionHeaderFooterSummary,
) -> HeaderFooterType {
    if hf_summary.different_first_page && page.section_page_index == 0 {
        HeaderFooterType::First
    } else if hf_summary.even_and_odd_headers && page.display_page_number.is_multiple_of(2) {
        HeaderFooterType::Even
    } else {
        HeaderFooterType::Default
    }
}

pub(super) fn build_hf_pill(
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

pub(super) fn hit_test_single_pill(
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

pub(super) fn hf_kind_param(kind: HeaderFooterKind) -> &'static str {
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

/// Returns `true` when `comment_author` matches the active session author (`current_author`).
#[must_use]
pub fn is_comment_authored_by_current_user(comment_author: &str, current_author: &str) -> bool {
    let c = comment_author.trim();
    let u = current_author.trim();
    !c.is_empty() && !u.is_empty() && rocx_proof::eq_ignore_unicode_case(c, u)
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

pub(super) fn is_paragraph_sdt_locked(part: &OoxmlPart, index: &PartIndex, pid: NodeId) -> bool {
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

pub(super) fn multi_para_span_is_editable(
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
