use super::{
    AnchorAxisPosition, Arc, BlockBox, CommandError, CommandId, CommandRequest, DEFAULT_ZOOM,
    DocumentLayout, DrawingBox, DrawingHandleKind, EMU_PER_POINT, EditorSession, InlineSpacerKind,
    MAX_INLINE_WALK_DEPTH, MAX_ZOOM, MIN_DRAWING_EXTENT_PT, MIN_ZOOM, NodeId, NodeKind,
    OoxmlElement, OoxmlNode, OoxmlPackage, PageLayout, PartId, SdtControlBox, WHEEL_ZOOM_STEP,
    XmlNamespace, find_element_in_part, inline_sdt_at_utf16, json,
};

pub(super) fn find_drawing_part_id_in_page(
    page: &PageLayout,
    drawing_id: NodeId,
) -> Option<PartId> {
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

pub(super) fn find_drawing_paragraph_id(
    package: &OoxmlPackage,
    part_id: &PartId,
    drawing_id: NodeId,
) -> Option<NodeId> {
    let part = package.part(part_id)?;
    find_enclosing_paragraph(&part.root, drawing_id, None, 0)
}

pub(super) fn find_enclosing_paragraph(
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

pub(super) fn first_paragraph_in_part(package: &OoxmlPackage, part_id: &PartId) -> Option<NodeId> {
    let part = package.part(part_id)?;
    first_paragraph_in_elem(&part.root, 0)
}

pub(super) fn first_paragraph_in_elem(elem: &OoxmlElement, depth: usize) -> Option<NodeId> {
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

pub(super) fn drawing_is_floating(session: &EditorSession, drawing_id: NodeId) -> bool {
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

pub(super) fn find_drawing_element(
    session: &EditorSession,
    drawing_id: NodeId,
) -> Option<&OoxmlElement> {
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

pub(super) fn compute_crop_horizontal(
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

pub(super) fn compute_crop_vertical(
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

pub(super) fn ooxml_element_text(el: &OoxmlElement) -> String {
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

pub(super) fn read_anchor_axis_position(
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

pub(super) fn apply_axis_position_json(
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

pub(super) fn insert_floating_crop_position(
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

pub(super) fn commit_crop_handle_drag(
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

pub(super) fn compute_drag_crop_and_resize(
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

pub(super) fn read_existing_drawing_extent_emu(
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

pub(super) fn find_drawing_extent(elem: &OoxmlElement, depth: usize) -> Option<&OoxmlElement> {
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

pub(super) fn read_existing_drawing_crop(
    session: &EditorSession,
    drawing_id: NodeId,
) -> (i32, i32, i32, i32) {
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

pub(super) fn find_picture_src_rect(elem: &OoxmlElement, depth: usize) -> Option<&OoxmlElement> {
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

pub(super) fn find_inline_drawing_rect_in_page(
    page: &PageLayout,
    target: NodeId,
) -> Option<kurbo::Rect> {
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

pub(super) fn find_inline_drawing_rect_in_blocks(
    blocks: &[BlockBox],
    target: NodeId,
) -> Option<kurbo::Rect> {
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

pub(super) fn find_drawing_box(layout: &DocumentLayout, target: NodeId) -> Option<Arc<DrawingBox>> {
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
        for hf in page.headers.iter().chain(page.footers.iter()) {
            if let Some(d) = find_inline_drawing_box(&hf.blocks, target) {
                return Some(d);
            }
        }
        if let Some(d) = find_inline_drawing_box(&page.footnotes, target)
            .or_else(|| find_inline_drawing_box(&page.endnotes, target))
        {
            return Some(d);
        }
    }
    None
}

pub(super) fn find_inline_drawing_box(
    blocks: &[BlockBox],
    target: NodeId,
) -> Option<Arc<DrawingBox>> {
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

pub(super) fn find_enclosing_sdt_in_elem(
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

pub(super) fn collect_sdt_controls_in_blocks(blocks: &[BlockBox], out: &mut Vec<SdtControlBox>) {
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

pub(super) fn collect_page_sdt_controls(page: &PageLayout) -> Vec<SdtControlBox> {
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
