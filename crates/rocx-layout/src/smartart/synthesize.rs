use super::{
    Arc, BezPath, DiagramShapeBox, DrawingStyleExtras, DspDrawingResolveCtx, Ellipse,
    HierLayoutNode, NodeId, OoxmlElement, OoxmlNode, PartId, Point, Rect, RgbColor, Shape,
    ShapeStrokeDash, SmartArtLayoutKind, SmartArtNode, SmartArtResolveCtx, SmartArtSpec, SynthCtx,
    TextMeasurer, ThemeCatalog, assign_hier_rects, build_hier_tree, collect_hier_shapes,
    contrasting_text_color, find_diagram_data_part, find_diagram_drawing_part, fit_label_runs,
    format_node_with_children, parse_diagram_data_element, push_connector_path, read_smartart_spec,
    resolve_dsp_drawing_shapes, resolve_palette_colors, rounded_card_box, synthesize_block_list,
    synthesize_cycle, synthesize_process,
};

pub(super) fn synthesize_hierarchy(
    nodes: &[SmartArtNode],
    bounds: Rect,
    org_chart: bool,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    if nodes.is_empty() {
        return Vec::new();
    }
    let mut max_depth = 1usize;
    let mut forest: Vec<HierLayoutNode<'_>> = nodes
        .iter()
        .map(|n| build_hier_tree(n, 1, org_chart, &mut max_depth))
        .collect();
    let total_weight: f64 = forest.iter().map(|t| t.weight).sum::<f64>().max(1.0);
    let gap_y = (bounds.height() * 0.06).clamp(8.0, 20.0);
    let level_h =
        ((bounds.height() - gap_y * ((max_depth - 1) as f64)) / (max_depth as f64)).max(8.0);

    let mut cursor_x = bounds.x0;
    for tree in &mut forest {
        let span_w = bounds.width() * (tree.weight / total_weight);
        assign_hier_rects(tree, cursor_x, span_w, bounds, level_h, gap_y);
        cursor_x += span_w;
    }

    let mut connectors = Vec::new();
    let mut cards = Vec::new();
    for tree in &forest {
        collect_hier_shapes(tree, ctx, &mut connectors, &mut cards);
    }
    connectors.extend(cards);
    connectors
}

pub(super) fn synthesize_matrix(
    nodes: &[SmartArtNode],
    bounds: Rect,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let cols = 2usize;
    let rows = n.div_ceil(cols).max(2);
    let gap = 8.0_f64.min(bounds.width().min(bounds.height()) * 0.08);
    let cell_w = ((bounds.width() - gap * ((cols - 1) as f64)) / (cols as f64)).max(6.0);
    let cell_h = ((bounds.height() - gap * ((rows - 1) as f64)) / (rows as f64)).max(6.0);

    let mut out = Vec::new();
    // Subtle cross-axis divider inside the 2x2 matrix.
    let mut h_axis = BezPath::new();
    h_axis.move_to(Point::new(bounds.x0, bounds.center().y));
    h_axis.line_to(Point::new(bounds.x1, bounds.center().y));
    let mut v_axis = BezPath::new();
    v_axis.move_to(Point::new(bounds.center().x, bounds.y0));
    v_axis.line_to(Point::new(bounds.center().x, bounds.y1));
    for axis in [h_axis, v_axis] {
        out.push(DiagramShapeBox {
            rect: axis.bounding_box(),
            vector_path: Some(axis),
            fill_color: None,
            stroke_color: Some(ctx.colors.connector),
            stroke_width_pt: 0.75,
            stroke_dash: ShapeStrokeDash::Solid,
            runs: Vec::new(),
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        });
    }

    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = bounds.x0 + (c as f64) * (cell_w + gap);
        let y0 = bounds.y0 + (r as f64) * (cell_h + gap);
        let card = Rect::new(x0, y0, x0 + cell_w, y0 + cell_h);
        out.push(rounded_card_box(
            ctx,
            card,
            5.0,
            idx,
            &format_node_with_children(node),
        ));
    }
    out
}

pub(super) fn synthesize_pyramid(
    nodes: &[SmartArtNode],
    bounds: Rect,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let gap_y = (bounds.height() * 0.025).clamp(2.0, 6.0);
    let total_gap = gap_y * ((n - 1) as f64);
    let band_h = ((bounds.height() - total_gap) / (n as f64)).max(4.0);
    let cx = bounds.center().x;
    let base_half_w = 0.5 * bounds.width();

    let mut out = Vec::with_capacity(n);
    for (idx, node) in nodes.iter().enumerate() {
        let top_frac = (idx as f64) / (n as f64);
        let bot_frac = ((idx + 1) as f64) / (n as f64);
        let y0 = bounds.y0 + (idx as f64) * (band_h + gap_y);
        let y1 = y0 + band_h;
        let top_hw = base_half_w * top_frac;
        let bot_hw = base_half_w * bot_frac;

        let mut trap = BezPath::new();
        if idx == 0 && top_hw <= 0.5 {
            trap.move_to(Point::new(cx, y0));
            trap.line_to(Point::new(cx + bot_hw, y1));
            trap.line_to(Point::new(cx - bot_hw, y1));
            trap.close_path();
        } else {
            trap.move_to(Point::new(cx - top_hw, y0));
            trap.line_to(Point::new(cx + top_hw, y0));
            trap.line_to(Point::new(cx + bot_hw, y1));
            trap.line_to(Point::new(cx - bot_hw, y1));
            trap.close_path();
        }
        let (fill, stroke, text_color) = ctx.style_for(idx);
        let text_half_w = ((top_hw + bot_hw) * 0.45).max(8.0);
        let text_rect = Rect::new(cx - text_half_w, y0, cx + text_half_w, y1);
        let runs = fit_label_runs(ctx, &format_node_with_children(node), text_rect, text_color);
        out.push(DiagramShapeBox {
            rect: trap.bounding_box(),
            vector_path: Some(trap),
            fill_color: Some(fill),
            stroke_color: Some(stroke),
            stroke_width_pt: ctx.colors.stroke_width_pt,
            stroke_dash: ShapeStrokeDash::Solid,
            runs,
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        });
    }
    out
}

pub(super) fn circle_shape_box(
    ctx: &SynthCtx<'_>,
    rect: Rect,
    color_idx: usize,
    fill_alpha: f32,
    label: &str,
) -> DiagramShapeBox {
    let (fill, stroke, _) = ctx.style_for(color_idx);
    let text_color = if fill_alpha < 0.95 {
        let a = f64::from(fill_alpha);
        let blended = RgbColor::new(
            (f64::from(fill.r) * a + 255.0 * (1.0 - a)).round() as u8,
            (f64::from(fill.g) * a + 255.0 * (1.0 - a)).round() as u8,
            (f64::from(fill.b) * a + 255.0 * (1.0 - a)).round() as u8,
        );
        contrasting_text_color(blended)
    } else {
        contrasting_text_color(fill)
    };
    let path = Ellipse::from_rect(rect).to_path(0.25);
    let runs = fit_label_runs(ctx, label, rect, text_color);
    let style_extras = (fill_alpha < 0.999).then(|| {
        Arc::new(DrawingStyleExtras {
            fill_alpha,
            ..DrawingStyleExtras::default()
        })
    });
    DiagramShapeBox {
        rect,
        vector_path: Some(path),
        fill_color: Some(fill),
        stroke_color: Some(stroke),
        stroke_width_pt: ctx.colors.stroke_width_pt,
        stroke_dash: ShapeStrokeDash::Solid,
        runs,
        image: None,
        shape_fill: None,
        text_warp: None,
        style_extras,
    }
}

pub(super) fn synthesize_radial_venn(
    nodes: &[SmartArtNode],
    bounds: Rect,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let center = bounds.center();
    let min_dim = bounds.width().min(bounds.height()).max(16.0);
    if n == 1 {
        let d = min_dim * 0.72;
        let rect = Rect::new(
            center.x - 0.5 * d,
            center.y - 0.5 * d,
            center.x + 0.5 * d,
            center.y + 0.5 * d,
        );
        return vec![circle_shape_box(
            ctx,
            rect,
            0,
            0.68,
            &format_node_with_children(&nodes[0]),
        )];
    }
    if n <= 4 {
        let d = min_dim * if n == 2 { 0.58 } else { 0.48 };
        let orbit = d * if n == 2 { 0.34 } else { 0.36 };
        return nodes
            .iter()
            .enumerate()
            .map(|(idx, node)| {
                let angle = if n == 2 {
                    if idx == 0 { std::f64::consts::PI } else { 0.0 }
                } else {
                    -std::f64::consts::FRAC_PI_2
                        + (idx as f64) * (2.0 * std::f64::consts::PI / (n as f64))
                };
                let ncx = center.x + orbit * angle.cos();
                let ncy = center.y + orbit * angle.sin();
                let rect = Rect::new(ncx - 0.5 * d, ncy - 0.5 * d, ncx + 0.5 * d, ncy + 0.5 * d);
                circle_shape_box(ctx, rect, idx, 0.68, &format_node_with_children(node))
            })
            .collect();
    }

    let center_d = min_dim * 0.36;
    let outer_d = min_dim * 0.30;
    let rx = (0.5 * bounds.width() - 0.5 * outer_d - 4.0).max(outer_d * 0.8);
    let ry = (0.5 * bounds.height() - 0.5 * outer_d - 4.0).max(outer_d * 0.8);
    let sat_count = n - 1;
    let mut out = Vec::with_capacity(n * 2);
    let mut outer_shapes = Vec::with_capacity(sat_count);
    for (i, node) in nodes.iter().skip(1).enumerate() {
        let angle = -std::f64::consts::FRAC_PI_2
            + (i as f64) * (2.0 * std::f64::consts::PI / (sat_count as f64));
        let ncx = center.x + rx * angle.cos();
        let ncy = center.y + ry * angle.sin();
        let mut spoke = BezPath::new();
        spoke.move_to(center);
        spoke.line_to(Point::new(ncx, ncy));
        push_connector_path(&mut out, spoke, ctx.colors.connector, 1.25);
        let rect = Rect::new(
            ncx - 0.5 * outer_d,
            ncy - 0.5 * outer_d,
            ncx + 0.5 * outer_d,
            ncy + 0.5 * outer_d,
        );
        outer_shapes.push(circle_shape_box(
            ctx,
            rect,
            i + 1,
            0.68,
            &format_node_with_children(node),
        ));
    }
    out.extend(outer_shapes);
    let center_rect = Rect::new(
        center.x - 0.5 * center_d,
        center.y - 0.5 * center_d,
        center.x + 0.5 * center_d,
        center.y + 0.5 * center_d,
    );
    out.push(circle_shape_box(
        ctx,
        center_rect,
        0,
        1.0,
        &format_node_with_children(&nodes[0]),
    ));
    out
}

pub(super) fn synthesize_chevron_process(
    nodes: &[SmartArtNode],
    bounds: Rect,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let cols = n.clamp(1, 5);
    let rows = n.div_ceil(cols);
    let gap_x = (bounds.width() * 0.015).clamp(4.0, 10.0);
    let gap_y = 10.0;
    let box_w = ((bounds.width() - gap_x * ((cols - 1) as f64)) / (cols as f64)).max(12.0);
    let box_h = ((bounds.height() - gap_y * ((rows - 1) as f64)) / (rows as f64))
        .min(bounds.height() * 0.72)
        .max(10.0);
    let row_y_offset = if rows == 1 {
        0.5 * (bounds.height() - box_h)
    } else {
        0.0
    };

    let mut out = Vec::with_capacity(n);
    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = bounds.x0 + (c as f64) * (box_w + gap_x);
        let y0 = bounds.y0 + row_y_offset + (r as f64) * (box_h + gap_y);
        let x1 = x0 + box_w;
        let y1 = y0 + box_h;
        let cy = 0.5 * (y0 + y1);
        let tip = (box_w * 0.22).min(box_h * 0.45).max(3.0);

        let mut chev = BezPath::new();
        chev.move_to(Point::new(x0, y0));
        chev.line_to(Point::new(x1 - tip, y0));
        chev.line_to(Point::new(x1, cy));
        chev.line_to(Point::new(x1 - tip, y1));
        chev.line_to(Point::new(x0, y1));
        chev.line_to(Point::new(x0 + tip, cy));
        chev.close_path();

        let (fill, stroke, text_color) = ctx.style_for(idx);
        let text_rect = Rect::new(
            x0 + tip * 0.75,
            y0,
            (x1 - tip * 0.75).max(x0 + tip * 0.75 + 4.0),
            y1,
        );
        let runs = fit_label_runs(ctx, &format_node_with_children(node), text_rect, text_color);
        out.push(DiagramShapeBox {
            rect: Rect::new(x0, y0, x1, y1),
            vector_path: Some(chev),
            fill_color: Some(fill),
            stroke_color: Some(stroke),
            stroke_width_pt: ctx.colors.stroke_width_pt,
            stroke_dash: ShapeStrokeDash::Solid,
            runs,
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        });
    }
    out
}

pub(super) fn synthesize_picture_accent_list(
    nodes: &[SmartArtNode],
    bounds: Rect,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let cols = if n > 4 && bounds.width() >= bounds.height() * 1.15 {
        2usize
    } else {
        1usize
    };
    let rows = n.div_ceil(cols);
    let gap_x = 10.0;
    let gap_y = 8.0_f64.min(bounds.height() * 0.08);
    let cell_w = ((bounds.width() - gap_x * ((cols - 1) as f64)) / (cols as f64)).max(24.0);
    let cell_h = ((bounds.height() - gap_y * ((rows - 1) as f64)) / (rows as f64)).max(16.0);

    let mut out = Vec::with_capacity(n * 2);
    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = bounds.x0 + (c as f64) * (cell_w + gap_x);
        let y0 = bounds.y0 + (r as f64) * (cell_h + gap_y);
        let badge_d = (cell_h * 0.84).min(cell_w * 0.28).max(12.0);
        let badge_y = y0 + 0.5 * (cell_h - badge_d);
        let badge_rect = Rect::new(x0, badge_y, x0 + badge_d, badge_y + badge_d);
        let card_x0 = (x0 + badge_d * 0.72).min(x0 + cell_w - 8.0);
        let card_rect = Rect::new(card_x0, y0, x0 + cell_w, y0 + cell_h);

        let mut card = rounded_card_box(ctx, card_rect, 6.0, idx, &format_node_with_children(node));
        let text_pad_left = (x0 + badge_d - card_x0).max(0.0);
        if text_pad_left > 2.0 {
            let text_rect = Rect::new(card_x0 + text_pad_left, y0, x0 + cell_w, y0 + cell_h);
            let (_, _, text_color) = ctx.style_for(idx);
            card.runs =
                fit_label_runs(ctx, &format_node_with_children(node), text_rect, text_color);
        }
        out.push(card);
        out.push(circle_shape_box(ctx, badge_rect, idx + 1, 1.0, ""));
    }
    out
}

pub(super) fn synthesize_vertical_timeline(
    nodes: &[SmartArtNode],
    bounds: Rect,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let gap_y = 8.0_f64.min(bounds.height() * 0.06);
    let row_h = ((bounds.height() - gap_y * ((n - 1) as f64)) / (n as f64)).max(14.0);
    let centered = bounds.width() >= 180.0 && n >= 2;
    let spine_x = if centered {
        bounds.center().x
    } else {
        bounds.x0 + 14.0
    };
    let dot_r = (row_h * 0.22).clamp(4.0, 9.0);
    let first_cy = bounds.y0 + 0.5 * row_h;
    let last_cy = bounds.y0 + ((n - 1) as f64) * (row_h + gap_y) + 0.5 * row_h;

    let mut out = Vec::with_capacity(n * 3 + 1);
    if n > 1 {
        let mut spine = BezPath::new();
        spine.move_to(Point::new(spine_x, first_cy));
        spine.line_to(Point::new(spine_x, last_cy));
        push_connector_path(&mut out, spine, ctx.colors.connector, 1.75);
    }

    let mut dots = Vec::with_capacity(n);
    for (idx, node) in nodes.iter().enumerate() {
        let y0 = bounds.y0 + (idx as f64) * (row_h + gap_y);
        let cy = y0 + 0.5 * row_h;
        let conn_gap = dot_r + 12.0;
        let card_rect = if centered {
            let half_w = (0.5 * bounds.width() - conn_gap).max(20.0);
            if idx % 2 == 0 {
                let cx0 = spine_x + conn_gap;
                let mut tick = BezPath::new();
                tick.move_to(Point::new(spine_x + dot_r, cy));
                tick.line_to(Point::new(cx0, cy));
                push_connector_path(&mut out, tick, ctx.colors.connector, 1.25);
                Rect::new(cx0, y0, cx0 + half_w, y0 + row_h)
            } else {
                let cx1 = spine_x - conn_gap;
                let mut tick = BezPath::new();
                tick.move_to(Point::new(spine_x - dot_r, cy));
                tick.line_to(Point::new(cx1, cy));
                push_connector_path(&mut out, tick, ctx.colors.connector, 1.25);
                Rect::new(cx1 - half_w, y0, cx1, y0 + row_h)
            }
        } else {
            let cx0 = spine_x + conn_gap;
            let cx1 = bounds.x1.max(cx0 + 20.0);
            let mut tick = BezPath::new();
            tick.move_to(Point::new(spine_x + dot_r, cy));
            tick.line_to(Point::new(cx0, cy));
            push_connector_path(&mut out, tick, ctx.colors.connector, 1.25);
            Rect::new(cx0, y0, cx1, y0 + row_h)
        };
        out.push(rounded_card_box(
            ctx,
            card_rect,
            6.0,
            idx,
            &format_node_with_children(node),
        ));
        dots.push((idx, cy));
    }
    for (idx, cy) in dots {
        let dot_rect = Rect::new(spine_x - dot_r, cy - dot_r, spine_x + dot_r, cy + dot_r);
        out.push(circle_shape_box(ctx, dot_rect, idx, 1.0, ""));
    }
    out
}

/// Synthesizes deterministic vector [`DiagramShapeBox`]es for any [`SmartArtSpec`] within `bounds`.
#[must_use]
pub fn synthesize_smartart_shapes(
    spec: &SmartArtSpec,
    bounds: Rect,
    theme: &ThemeCatalog,
    measurer: Option<&dyn TextMeasurer>,
    part_id: &PartId,
    drawing_id: NodeId,
) -> Vec<DiagramShapeBox> {
    if !bounds.x0.is_finite()
        || !bounds.y0.is_finite()
        || !bounds.x1.is_finite()
        || !bounds.y1.is_finite()
        || bounds.width() <= 1.0
        || bounds.height() <= 1.0
        || spec.nodes.is_empty()
    {
        return Vec::new();
    }
    let pad = 6.0_f64.min(0.1 * bounds.width().min(bounds.height()));
    let inner = Rect::new(
        bounds.x0 + pad,
        bounds.y0 + pad,
        (bounds.x1 - pad).max(bounds.x0 + pad + 1.0),
        (bounds.y1 - pad).max(bounds.y0 + pad + 1.0),
    );
    let ctx = SynthCtx {
        part_id,
        drawing_id,
        measurer,
        colors: resolve_palette_colors(spec.palette, theme),
    };
    match spec.layout {
        SmartArtLayoutKind::BasicBlockList => synthesize_block_list(&spec.nodes, inner, &ctx),
        SmartArtLayoutKind::BasicProcess => synthesize_process(&spec.nodes, inner, &ctx),
        SmartArtLayoutKind::BasicCycle => synthesize_cycle(&spec.nodes, inner, &ctx),
        SmartArtLayoutKind::Hierarchy => synthesize_hierarchy(&spec.nodes, inner, false, &ctx),
        SmartArtLayoutKind::BasicMatrix => synthesize_matrix(&spec.nodes, inner, &ctx),
        SmartArtLayoutKind::BasicPyramid => synthesize_pyramid(&spec.nodes, inner, &ctx),
        SmartArtLayoutKind::RadialVenn => synthesize_radial_venn(&spec.nodes, inner, &ctx),
        SmartArtLayoutKind::OrgChart => synthesize_hierarchy(&spec.nodes, inner, true, &ctx),
        SmartArtLayoutKind::ChevronProcess => synthesize_chevron_process(&spec.nodes, inner, &ctx),
        SmartArtLayoutKind::PictureAccentList => {
            synthesize_picture_accent_list(&spec.nodes, inner, &ctx)
        }
        SmartArtLayoutKind::VerticalTimeline => {
            synthesize_vertical_timeline(&spec.nodes, inner, &ctx)
        }
    }
}

pub(super) fn normalize_ws_lower(text: &str) -> String {
    text.split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect::<Vec<String>>()
        .join(" ")
}

pub(super) fn collect_drawing_xml_text_into(
    el: &OoxmlElement,
    out: &mut String,
    has_img: &mut bool,
) {
    if matches!(el.local_name.as_ref(), "blip" | "pic") {
        *has_img = true;
    }
    for ch in &el.children {
        match ch {
            OoxmlNode::Text(t) => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                out.push_str(&t.value);
            }
            OoxmlNode::Element(ce) => collect_drawing_xml_text_into(ce, out, has_img),
        }
    }
}

pub(super) fn collect_non_empty_labels(
    nodes: &[SmartArtNode],
    depth: usize,
    out: &mut Vec<String>,
) {
    if depth > 6 {
        return;
    }
    for n in nodes {
        let norm = normalize_ws_lower(&n.label);
        if !norm.is_empty() {
            out.push(norm);
        }
        collect_non_empty_labels(&n.children, depth + 1, out);
    }
}

pub(super) fn is_diagram_drawing_stale(
    data_root: &OoxmlElement,
    drawing_root: &OoxmlElement,
) -> bool {
    let nodes = parse_diagram_data_element(data_root);
    let mut data_labels = Vec::new();
    collect_non_empty_labels(&nodes, 1, &mut data_labels);
    if data_labels.is_empty() {
        return false;
    }
    let mut raw_text = String::new();
    let mut has_img = false;
    collect_drawing_xml_text_into(drawing_root, &mut raw_text, &mut has_img);
    let norm_drawing = normalize_ws_lower(&raw_text);
    if norm_drawing.is_empty() {
        return !has_img;
    }
    data_labels.iter().any(|lbl| !norm_drawing.contains(lbl))
}

/// Resolves `word/diagrams/drawing*.xml` directly or synthesizes SmartArt shapes from an OPC package `<w:drawing>` node.
pub(crate) fn resolve_smartart_diagram_shapes(
    ctx: SmartArtResolveCtx<'_, '_>,
) -> Arc<[DiagramShapeBox]> {
    let Some(package) = ctx.pkg else {
        return Arc::from([]);
    };
    if let Some(drawing_part) = find_diagram_drawing_part(package, ctx.part_id, ctx.drawing_id) {
        let stale = find_diagram_data_part(package, ctx.part_id, ctx.drawing_id)
            .is_some_and(|dp| is_diagram_drawing_stale(&dp.root, &drawing_part.root));
        if !stale {
            let direct = resolve_dsp_drawing_shapes(
                &drawing_part.root,
                DspDrawingResolveCtx {
                    part_id: &drawing_part.part_id,
                    canvas_w_pt: ctx.local_rect.width(),
                    canvas_h_pt: ctx.local_rect.height(),
                    theme: ctx.theme,
                    measurer: ctx.measurer,
                    textbox_depth: ctx.textbox_depth,
                    layout_tbx: ctx.layout_tbx,
                },
            );
            if !direct.is_empty() {
                return direct;
            }
        }
    }
    let Some(spec) = read_smartart_spec(package, ctx.part_id, ctx.drawing_id) else {
        return Arc::from([]);
    };
    Arc::from(synthesize_smartart_shapes(
        &spec,
        ctx.local_rect,
        ctx.theme,
        ctx.measurer,
        ctx.part_id,
        ctx.drawing_id,
    ))
}
