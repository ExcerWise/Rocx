use super::{
    CONTENT_TYPE_DIAGRAM_DRAWING, DEFAULT_SMARTART_HEIGHT_EMU, DEFAULT_SMARTART_WIDTH_EMU, DSP_NS,
    DspCanvas, DspCardStyle, EMU_PER_PT_F64, EmuHierNode, EmuRect, MAX_SMARTART_DEPTH,
    NamespaceBinding, NodeId, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId,
    ST_POSITIVE_COORDINATE_MAX, SmartArtLayoutKind, SmartArtNode, SmartArtNodeRole, SmartArtSpec,
    XmlNamespace, a_elem, build_dsp_block_list, build_dsp_cycle, build_dsp_process, dsp_elem,
    find_dgm_rel_ids, find_element_in_part, format_dsp_node_label, parse_diagram_data_part,
    parse_i64_bytes, resolve_layout_from_parts, resolve_palette_from_parts, resolve_rel_part,
    unprefixed,
};

pub(super) fn build_emu_hier_node<'a>(
    node: &'a SmartArtNode,
    depth: usize,
    org_chart: bool,
    max_depth: &mut usize,
) -> EmuHierNode<'a> {
    *max_depth = (*max_depth).max(depth);
    let mut assistants = Vec::new();
    let mut subordinates = Vec::new();
    if depth < MAX_SMARTART_DEPTH {
        for c in &node.children {
            if org_chart && c.role == SmartArtNodeRole::Assistant {
                let mut dummy_depth = depth;
                assistants.push(build_emu_hier_node(c, depth + 1, false, &mut dummy_depth));
            } else {
                subordinates.push(build_emu_hier_node(c, depth + 1, org_chart, max_depth));
            }
        }
    }
    let sub_weight = subordinates.iter().map(|c| c.weight).sum::<f64>();
    let weight = sub_weight.max(if assistants.is_empty() { 1.0 } else { 1.35 });
    EmuHierNode {
        node,
        depth,
        weight,
        rect: EmuRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        },
        assistants,
        subordinates,
    }
}

pub(super) fn assign_emu_hier_rects(
    tree: &mut EmuHierNode<'_>,
    x0: f64,
    span_w: f64,
    inner: EmuRect,
    level_h: f64,
    gap_y: f64,
) {
    let level_idx = tree.depth.saturating_sub(1);
    let y0 = (inner.y as f64) + (level_idx as f64) * (level_h + gap_y);
    let pad = 6.0 * EMU_PER_PT_F64;
    let card_w = (span_w - pad).clamp(10.0 * EMU_PER_PT_F64, span_w.max(10.0 * EMU_PER_PT_F64));
    let cx = x0 + 0.5 * span_w;
    let main_h = if tree.assistants.is_empty() {
        level_h
    } else {
        (level_h * 0.58).max(8.0 * EMU_PER_PT_F64)
    };
    tree.rect = EmuRect::from_bounds(cx - 0.5 * card_w, y0, cx + 0.5 * card_w, y0 + main_h);

    if !tree.assistants.is_empty() {
        let asst_count = tree.assistants.len();
        let asst_y0 = y0 + main_h + gap_y * 0.35;
        let asst_h = (level_h - main_h - gap_y * 0.35).max(8.0 * EMU_PER_PT_F64);
        let asst_w = (span_w * 0.42).clamp(12.0 * EMU_PER_PT_F64, 90.0 * EMU_PER_PT_F64);
        let side_gap = (6.0 * EMU_PER_PT_F64).min(span_w * 0.05);
        for (i, asst) in tree.assistants.iter_mut().enumerate() {
            let ay0 = asst_y0 + (i as f64) * (asst_h / (asst_count as f64));
            let ay1 = ay0 + (asst_h / (asst_count as f64)).max(6.0 * EMU_PER_PT_F64)
                - 2.0 * EMU_PER_PT_F64;
            let ax0 = (cx + side_gap).min(x0 + span_w - asst_w);
            asst.rect =
                EmuRect::from_bounds(ax0, ay0, ax0 + asst_w, ay1.max(ay0 + 6.0 * EMU_PER_PT_F64));
        }
    }

    let total_w = tree
        .subordinates
        .iter()
        .map(|c| c.weight)
        .sum::<f64>()
        .max(1.0);
    let mut cursor_x = x0;
    for child in &mut tree.subordinates {
        let child_span = span_w * (child.weight / total_w);
        assign_emu_hier_rects(child, cursor_x, child_span, inner, level_h, gap_y);
        cursor_x += child_span;
    }
}

pub(super) fn emit_emu_hier_shapes(tree: &EmuHierNode<'_>, cv: &mut DspCanvas) {
    let px = tree.rect.cx();
    let py = (tree.rect.y + tree.rect.h) as f64;
    let sub_top_min = tree
        .subordinates
        .iter()
        .map(|c| c.rect.y as f64)
        .fold(f64::INFINITY, f64::min);
    let asst_bot_max = tree
        .assistants
        .iter()
        .map(|a| (a.rect.y + a.rect.h) as f64)
        .fold(py, f64::max);

    if !tree.assistants.is_empty() {
        let stem_end_y = if tree.subordinates.is_empty() {
            asst_bot_max
        } else {
            0.5 * (asst_bot_max + sub_top_min)
        };
        cv.push_line((px, py), (px, stem_end_y), false, "15875");
        for asst in &tree.assistants {
            let acy = asst.rect.cy();
            cv.push_line((px, acy), (asst.rect.x as f64, acy), false, "15875");
        }
    }
    for child in &tree.subordinates {
        let cx = child.rect.cx();
        let cy = child.rect.y as f64;
        let mid_y = if tree.assistants.is_empty() {
            0.5 * (py + cy)
        } else {
            0.5 * (asst_bot_max.max(py) + cy)
        };
        if tree.assistants.is_empty() {
            cv.push_line((px, py), (px, mid_y), false, "15875");
        }
        cv.push_line((px, mid_y), (cx, mid_y), false, "15875");
        cv.push_line((cx, mid_y), (cx, cy), false, "15875");
        emit_emu_hier_shapes(child, cv);
    }
    for asst in &tree.assistants {
        cv.push_card_styled(
            &asst.node.id,
            asst.rect,
            "roundRect",
            DspCardStyle {
                color_idx: asst.depth.saturating_sub(1),
                alpha_100k: None,
                dashed_stroke: true,
            },
            &asst.node.label,
        );
    }
    cv.push_card(
        &tree.node.id,
        tree.rect,
        "roundRect",
        tree.depth.saturating_sub(1),
        &tree.node.label,
    );
}

pub(super) fn build_dsp_hierarchy(
    nodes: &[SmartArtNode],
    inner: EmuRect,
    org_chart: bool,
    cv: &mut DspCanvas,
) {
    if nodes.is_empty() {
        return;
    }
    let mut max_depth = 1usize;
    let mut forest: Vec<EmuHierNode<'_>> = nodes
        .iter()
        .map(|n| build_emu_hier_node(n, 1, org_chart, &mut max_depth))
        .collect();
    let total_weight: f64 = forest.iter().map(|t| t.weight).sum::<f64>().max(1.0);
    let gap_y = ((inner.h as f64) * 0.06).clamp(8.0 * EMU_PER_PT_F64, 20.0 * EMU_PER_PT_F64);
    let level_h = (((inner.h as f64) - gap_y * ((max_depth - 1) as f64)) / (max_depth as f64))
        .max(10.0 * EMU_PER_PT_F64);

    let mut cursor_x = inner.x as f64;
    for tree in &mut forest {
        let span_w = (inner.w as f64) * (tree.weight / total_weight);
        assign_emu_hier_rects(tree, cursor_x, span_w, inner, level_h, gap_y);
        cursor_x += span_w;
    }
    for tree in &forest {
        emit_emu_hier_shapes(tree, cv);
    }
}

pub(super) fn build_dsp_matrix(nodes: &[SmartArtNode], inner: EmuRect, cv: &mut DspCanvas) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let cols = 2usize;
    let rows = n.div_ceil(cols).max(2);
    let gap = (8.0 * EMU_PER_PT_F64).min((inner.w.min(inner.h) as f64) * 0.08);
    let cell_w =
        (((inner.w as f64) - gap * ((cols - 1) as f64)) / (cols as f64)).max(6.0 * EMU_PER_PT_F64);
    let cell_h =
        (((inner.h as f64) - gap * ((rows - 1) as f64)) / (rows as f64)).max(6.0 * EMU_PER_PT_F64);
    cv.push_line(
        (inner.x as f64, inner.cy()),
        ((inner.x + inner.w) as f64, inner.cy()),
        false,
        "9525",
    );
    cv.push_line(
        (inner.cx(), inner.y as f64),
        (inner.cx(), (inner.y + inner.h) as f64),
        false,
        "9525",
    );

    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = (inner.x as f64) + (c as f64) * (cell_w + gap);
        let y0 = (inner.y as f64) + (r as f64) * (cell_h + gap);
        let rect = EmuRect::from_bounds(x0, y0, x0 + cell_w, y0 + cell_h);
        cv.push_card(
            &node.id,
            rect,
            "roundRect",
            idx,
            &format_dsp_node_label(node),
        );
    }
}

pub(super) fn build_dsp_pyramid(nodes: &[SmartArtNode], inner: EmuRect, cv: &mut DspCanvas) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let gap_y = ((inner.h as f64) * 0.025).clamp(2.0 * EMU_PER_PT_F64, 6.0 * EMU_PER_PT_F64);
    let band_h =
        (((inner.h as f64) - gap_y * ((n - 1) as f64)) / (n as f64)).max(4.0 * EMU_PER_PT_F64);
    let cx = inner.cx();
    let half_w = 0.5 * (inner.w as f64);

    for (idx, node) in nodes.iter().enumerate() {
        let top_frac = (idx as f64) / (n as f64);
        let bot_frac = ((idx + 1) as f64) / (n as f64);
        let y0 = (inner.y as f64) + (idx as f64) * (band_h + gap_y);
        let y1 = y0 + band_h;
        let rect = EmuRect::from_bounds(cx - half_w, y0, cx + half_w, y1);
        cv.push_trapezoid(
            &node.id,
            rect,
            top_frac,
            bot_frac,
            idx,
            &format_dsp_node_label(node),
        );
    }
}

pub(super) fn build_dsp_radial_venn(nodes: &[SmartArtNode], inner: EmuRect, cv: &mut DspCanvas) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let cx = inner.cx();
    let cy = inner.cy();
    let min_dim = (inner.w.min(inner.h) as f64).max(16.0 * EMU_PER_PT_F64);
    if n == 1 {
        let d = min_dim * 0.72;
        let rect = EmuRect::from_bounds(cx - 0.5 * d, cy - 0.5 * d, cx + 0.5 * d, cy + 0.5 * d);
        cv.push_card_styled(
            &nodes[0].id,
            rect,
            "ellipse",
            DspCardStyle {
                color_idx: 0,
                alpha_100k: Some("68000"),
                dashed_stroke: false,
            },
            &format_dsp_node_label(&nodes[0]),
        );
        return;
    }
    if n <= 4 {
        let d = min_dim * if n == 2 { 0.58 } else { 0.48 };
        let orbit = d * if n == 2 { 0.34 } else { 0.36 };
        for (idx, node) in nodes.iter().enumerate() {
            let angle = if n == 2 {
                if idx == 0 { std::f64::consts::PI } else { 0.0 }
            } else {
                -std::f64::consts::FRAC_PI_2
                    + (idx as f64) * (2.0 * std::f64::consts::PI / (n as f64))
            };
            let ncx = cx + orbit * angle.cos();
            let ncy = cy + orbit * angle.sin();
            let rect =
                EmuRect::from_bounds(ncx - 0.5 * d, ncy - 0.5 * d, ncx + 0.5 * d, ncy + 0.5 * d);
            cv.push_card_styled(
                &node.id,
                rect,
                "ellipse",
                DspCardStyle {
                    color_idx: idx,
                    alpha_100k: Some("68000"),
                    dashed_stroke: false,
                },
                &format_dsp_node_label(node),
            );
        }
        return;
    }
    let center_d = min_dim * 0.36;
    let outer_d = min_dim * 0.30;
    let rx = (0.5 * (inner.w as f64) - 0.5 * outer_d - 4.0 * EMU_PER_PT_F64).max(outer_d * 0.8);
    let ry = (0.5 * (inner.h as f64) - 0.5 * outer_d - 4.0 * EMU_PER_PT_F64).max(outer_d * 0.8);
    let sat_count = n - 1;
    let mut outer_rects = Vec::with_capacity(sat_count);
    for i in 0..sat_count {
        let angle = -std::f64::consts::FRAC_PI_2
            + (i as f64) * (2.0 * std::f64::consts::PI / (sat_count as f64));
        let ncx = cx + rx * angle.cos();
        let ncy = cy + ry * angle.sin();
        cv.push_line((cx, cy), (ncx, ncy), false, "15875");
        outer_rects.push(EmuRect::from_bounds(
            ncx - 0.5 * outer_d,
            ncy - 0.5 * outer_d,
            ncx + 0.5 * outer_d,
            ncy + 0.5 * outer_d,
        ));
    }
    for (i, rect) in outer_rects.into_iter().enumerate() {
        let node = &nodes[i + 1];
        cv.push_card_styled(
            &node.id,
            rect,
            "ellipse",
            DspCardStyle {
                color_idx: i + 1,
                alpha_100k: Some("68000"),
                dashed_stroke: false,
            },
            &format_dsp_node_label(node),
        );
    }
    let center_rect = EmuRect::from_bounds(
        cx - 0.5 * center_d,
        cy - 0.5 * center_d,
        cx + 0.5 * center_d,
        cy + 0.5 * center_d,
    );
    cv.push_card(
        &nodes[0].id,
        center_rect,
        "ellipse",
        0,
        &format_dsp_node_label(&nodes[0]),
    );
}

pub(super) fn build_dsp_picture_accent_list(
    nodes: &[SmartArtNode],
    inner: EmuRect,
    cv: &mut DspCanvas,
) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let cols = if n > 4 && (inner.w as f64) >= (inner.h as f64) * 1.15 {
        2usize
    } else {
        1usize
    };
    let rows = n.div_ceil(cols);
    let gap_x = 10.0 * EMU_PER_PT_F64;
    let gap_y = (8.0 * EMU_PER_PT_F64).min((inner.h as f64) * 0.08);
    let cell_w = (((inner.w as f64) - gap_x * ((cols - 1) as f64)) / (cols as f64))
        .max(24.0 * EMU_PER_PT_F64);
    let cell_h = (((inner.h as f64) - gap_y * ((rows - 1) as f64)) / (rows as f64))
        .max(16.0 * EMU_PER_PT_F64);

    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = (inner.x as f64) + (c as f64) * (cell_w + gap_x);
        let y0 = (inner.y as f64) + (r as f64) * (cell_h + gap_y);
        let badge_d = (cell_h * 0.84)
            .min(cell_w * 0.28)
            .max(12.0 * EMU_PER_PT_F64);
        let badge_y = y0 + 0.5 * (cell_h - badge_d);
        let badge_rect = EmuRect::from_bounds(x0, badge_y, x0 + badge_d, badge_y + badge_d);
        let card_x0 = (x0 + badge_d * 0.72).min(x0 + cell_w - 8.0 * EMU_PER_PT_F64);
        let card_rect = EmuRect::from_bounds(card_x0, y0, x0 + cell_w, y0 + cell_h);
        cv.push_card(
            &node.id,
            card_rect,
            "roundRect",
            idx,
            &format_dsp_node_label(node),
        );
        cv.push_card(
            &format!("{}-pic", node.id),
            badge_rect,
            "ellipse",
            idx + 1,
            "",
        );
    }
}

pub(super) fn build_dsp_vertical_timeline(
    nodes: &[SmartArtNode],
    inner: EmuRect,
    cv: &mut DspCanvas,
) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let gap_y = (8.0 * EMU_PER_PT_F64).min((inner.h as f64) * 0.06);
    let row_h =
        (((inner.h as f64) - gap_y * ((n - 1) as f64)) / (n as f64)).max(14.0 * EMU_PER_PT_F64);
    let centered = (inner.w as f64) >= 180.0 * EMU_PER_PT_F64 && n >= 2;
    let spine_x = if centered {
        inner.cx()
    } else {
        (inner.x as f64) + 14.0 * EMU_PER_PT_F64
    };
    let dot_r = (row_h * 0.22).clamp(4.0 * EMU_PER_PT_F64, 9.0 * EMU_PER_PT_F64);
    let first_cy = (inner.y as f64) + 0.5 * row_h;
    let last_cy = (inner.y as f64) + ((n - 1) as f64) * (row_h + gap_y) + 0.5 * row_h;
    if n > 1 {
        cv.push_line((spine_x, first_cy), (spine_x, last_cy), false, "22225");
    }

    let mut dots = Vec::with_capacity(n);
    for (idx, node) in nodes.iter().enumerate() {
        let y0 = (inner.y as f64) + (idx as f64) * (row_h + gap_y);
        let cy = y0 + 0.5 * row_h;
        let conn_gap = dot_r + 12.0 * EMU_PER_PT_F64;
        let card_rect = if centered {
            let half_w = (0.5 * (inner.w as f64) - conn_gap).max(20.0 * EMU_PER_PT_F64);
            if idx % 2 == 0 {
                let cx0 = spine_x + conn_gap;
                cv.push_line((spine_x + dot_r, cy), (cx0, cy), false, "15875");
                EmuRect::from_bounds(cx0, y0, cx0 + half_w, y0 + row_h)
            } else {
                let cx1 = spine_x - conn_gap;
                cv.push_line((spine_x - dot_r, cy), (cx1, cy), false, "15875");
                EmuRect::from_bounds(cx1 - half_w, y0, cx1, y0 + row_h)
            }
        } else {
            let cx0 = spine_x + conn_gap;
            let cx1 = ((inner.x + inner.w) as f64).max(cx0 + 20.0 * EMU_PER_PT_F64);
            cv.push_line((spine_x + dot_r, cy), (cx0, cy), false, "15875");
            EmuRect::from_bounds(cx0, y0, cx1, y0 + row_h)
        };
        cv.push_card(
            &node.id,
            card_rect,
            "roundRect",
            idx,
            &format_dsp_node_label(node),
        );
        dots.push((idx, cy));
    }
    for (idx, cy) in dots {
        let dot_rect =
            EmuRect::from_bounds(spine_x - dot_r, cy - dot_r, spine_x + dot_r, cy + dot_r);
        cv.push_card(&format!("dot-{idx}"), dot_rect, "ellipse", idx, "");
    }
}

/// Builds a canonical `word/diagrams/drawingN.xml` (`<dsp:drawing>`) modeled [`OoxmlPart`]
/// matching `spec` so MS Word and LibreOffice render Rocx-authored SmartArt identically.
#[must_use]
pub(crate) fn build_diagram_drawing_part(part_id: PartId, spec: &SmartArtSpec) -> OoxmlPart {
    let w_emu = spec.width_emu.clamp(1, ST_POSITIVE_COORDINATE_MAX);
    let h_emu = spec.height_emu.clamp(1, ST_POSITIVE_COORDINATE_MAX);
    let pad = ((6.0 * EMU_PER_PT_F64).min(0.1 * (w_emu.min(h_emu) as f64))).round() as i64;
    let inner = EmuRect {
        x: pad,
        y: pad,
        w: (w_emu - 2 * pad).max(1),
        h: (h_emu - 2 * pad).max(1),
    };

    let mut cv = DspCanvas::new(spec.palette);
    match spec.layout {
        SmartArtLayoutKind::BasicBlockList => build_dsp_block_list(&spec.nodes, inner, &mut cv),
        SmartArtLayoutKind::BasicProcess => build_dsp_process(&spec.nodes, inner, false, &mut cv),
        SmartArtLayoutKind::ChevronProcess => build_dsp_process(&spec.nodes, inner, true, &mut cv),
        SmartArtLayoutKind::BasicCycle => build_dsp_cycle(&spec.nodes, inner, &mut cv),
        SmartArtLayoutKind::Hierarchy => build_dsp_hierarchy(&spec.nodes, inner, false, &mut cv),
        SmartArtLayoutKind::OrgChart => build_dsp_hierarchy(&spec.nodes, inner, true, &mut cv),
        SmartArtLayoutKind::BasicMatrix => build_dsp_matrix(&spec.nodes, inner, &mut cv),
        SmartArtLayoutKind::BasicPyramid => build_dsp_pyramid(&spec.nodes, inner, &mut cv),
        SmartArtLayoutKind::RadialVenn => build_dsp_radial_venn(&spec.nodes, inner, &mut cv),
        SmartArtLayoutKind::PictureAccentList => {
            build_dsp_picture_accent_list(&spec.nodes, inner, &mut cv)
        }
        SmartArtLayoutKind::VerticalTimeline => {
            build_dsp_vertical_timeline(&spec.nodes, inner, &mut cv)
        }
    }

    let c_nv_pr = dsp_elem(
        &mut cv.alloc,
        "cNvPr",
        vec![unprefixed("id", "0"), unprefixed("name", "")],
        Vec::new(),
        Vec::new(),
    );
    let c_nv_grp = dsp_elem(
        &mut cv.alloc,
        "cNvGrpSpPr",
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let nv_grp_sp_pr = OoxmlNode::Element(dsp_elem(
        &mut cv.alloc,
        "nvGrpSpPr",
        Vec::new(),
        Vec::new(),
        vec![OoxmlNode::Element(c_nv_pr), OoxmlNode::Element(c_nv_grp)],
    ));
    let off = a_elem(
        &mut cv.alloc,
        "off",
        vec![unprefixed("x", "0"), unprefixed("y", "0")],
        Vec::new(),
    );
    let ext = a_elem(
        &mut cv.alloc,
        "ext",
        vec![
            unprefixed("cx", w_emu.to_string()),
            unprefixed("cy", h_emu.to_string()),
        ],
        Vec::new(),
    );
    let ch_off = a_elem(
        &mut cv.alloc,
        "chOff",
        vec![unprefixed("x", "0"), unprefixed("y", "0")],
        Vec::new(),
    );
    let ch_ext = a_elem(
        &mut cv.alloc,
        "chExt",
        vec![
            unprefixed("cx", w_emu.to_string()),
            unprefixed("cy", h_emu.to_string()),
        ],
        Vec::new(),
    );
    let xfrm = a_elem(
        &mut cv.alloc,
        "xfrm",
        Vec::new(),
        vec![
            OoxmlNode::Element(off),
            OoxmlNode::Element(ext),
            OoxmlNode::Element(ch_off),
            OoxmlNode::Element(ch_ext),
        ],
    );
    let grp_sp_pr = OoxmlNode::Element(dsp_elem(
        &mut cv.alloc,
        "grpSpPr",
        Vec::new(),
        Vec::new(),
        vec![OoxmlNode::Element(xfrm)],
    ));

    let mut sp_tree_children = vec![nv_grp_sp_pr, grp_sp_pr];
    sp_tree_children.extend(cv.shapes);
    let sp_tree = dsp_elem(
        &mut cv.alloc,
        "spTree",
        Vec::new(),
        Vec::new(),
        sp_tree_children,
    );
    let root = dsp_elem(
        &mut cv.alloc,
        "drawing",
        Vec::new(),
        vec![
            NamespaceBinding {
                prefix: "dsp".to_owned(),
                namespace: XmlNamespace::from_uri(DSP_NS),
            },
            NamespaceBinding {
                prefix: "a".to_owned(),
                namespace: XmlNamespace::DrawingMl,
            },
        ],
        vec![OoxmlNode::Element(sp_tree)],
    );
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_DIAGRAM_DRAWING.to_owned(),
        root,
    }
}

pub(super) fn find_extent_emu(drawing: &OoxmlElement) -> (i64, i64) {
    let mut stack = vec![drawing];
    while let Some(cur) = stack.pop() {
        if cur.namespace == XmlNamespace::Wp
            && cur.local_name.as_ref() == "extent"
            && let (Some(cx), Some(cy)) = (
                cur.attr(&XmlNamespace::None, "cx")
                    .and_then(|v| parse_i64_bytes(v.as_bytes())),
                cur.attr(&XmlNamespace::None, "cy")
                    .and_then(|v| parse_i64_bytes(v.as_bytes())),
            )
            && cx > 0
            && cy > 0
        {
            return (cx, cy);
        }
        for child in cur.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    (DEFAULT_SMARTART_WIDTH_EMU, DEFAULT_SMARTART_HEIGHT_EMU)
}

/// Reads and decodes a SmartArt diagram (`<dgm:relIds>`) from `drawing_id` in `part_id`.
#[must_use]
pub fn read_smartart_spec(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    drawing_id: NodeId,
) -> Option<SmartArtSpec> {
    let part = pkg.part(part_id)?;
    let drawing = find_element_in_part(part, drawing_id)?;
    let rel_ids = find_dgm_rel_ids(drawing)?;
    let data_part = resolve_rel_part(pkg, part_id, rel_ids, "dm")?;
    let layout_part = resolve_rel_part(pkg, part_id, rel_ids, "lo");
    let colors_part = resolve_rel_part(pkg, part_id, rel_ids, "cs");

    let (width_emu, height_emu) = find_extent_emu(drawing);
    let layout = resolve_layout_from_parts(data_part, layout_part);
    let palette = resolve_palette_from_parts(data_part, colors_part);
    let nodes = parse_diagram_data_part(data_part);

    Some(SmartArtSpec {
        layout,
        palette,
        width_emu,
        height_emu,
        nodes,
    })
}
