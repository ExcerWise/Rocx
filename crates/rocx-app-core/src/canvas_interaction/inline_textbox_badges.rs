use super::{
    BTreeMap, BlockBox, CaretDirection, CaretMoveUnit, CaretPosition, CaretRect, CommandError,
    CommandId, CommandRequest, CropRectFraction, DocumentImeController, DocumentLayout,
    DocumentSelection, DrawingBox, DrawingHandleKind, DrawingHit, EditorSession, EquationHit,
    InlineSpacerKind, MAX_INLINE_WALK_DEPTH, MIN_DRAWING_EXTENT_PT, MIN_ZOOM, NodeId, NodeKind,
    OoxmlNode, OrderedSelection, PartId, SafeClickLink, StoryScope, SubDocumentHit,
    TextBoxCanvasBadge, caret_at, find_drawing_paragraph_id, find_drawing_part_id_in_page,
    find_element_in_part, find_inline_drawing_at_pt_in_page, find_inline_drawing_rect_in_page,
    find_inline_spacer_in_page, first_paragraph_in_part, hit_test,
    hit_test_and_select_at_page_point, hit_test_scope_for_story, hyperlink_in_blocks,
    is_canvas_read_only, json, normalize_rotation_deg, part_id_to_story_scope,
    read_existing_drawing_crop, resolve_safe_click_link, word_span_utf16_at,
};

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
                if let Some(d) = &anchor.drawing
                    && super::is_non_zero_rotation(d.rotation_deg)
                {
                    let (lx, ly) =
                        super::rotate_point_around(page_pt, d.rect.center(), -d.rotation_deg);
                    if !d.rect.contains(kurbo::Point::new(lx, ly)) {
                        continue;
                    }
                }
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

pub(super) fn resolve_subdoc_anchor_paragraph(
    session: &EditorSession,
    hit: &SubDocumentHit,
) -> Option<NodeId> {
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

pub(super) fn select_subdocument_at_hit_with_extend(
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
        && current.is_caret_collapsed()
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

/// Returns the normalized rotation angle in `[0.0, 360.0)` degrees for `drawing_id`.
#[must_use]
pub fn selected_drawing_rotation_deg(layout: &DocumentLayout, drawing_id: NodeId) -> f64 {
    super::find_drawing_box(layout, drawing_id)
        .map_or(0.0, |d| normalize_rotation_deg(d.rotation_deg))
}

/// Returns the unrotated page-space rectangle for `drawing_id`.
#[must_use]
pub fn selected_drawing_unrotated_rect(
    layout: &DocumentLayout,
    drawing_id: NodeId,
) -> Option<kurbo::Rect> {
    super::find_drawing_box(layout, drawing_id).map(|d| d.rect)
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

pub(super) fn clamp_badge_rect_in_band(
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

pub(super) fn filter_textbox_badge_to_band(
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

pub(super) fn collect_inline_textbox_badges_in_blocks(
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
