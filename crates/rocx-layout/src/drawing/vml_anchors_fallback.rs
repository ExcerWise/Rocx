use super::{
    AnchorAlignH, AnchorAlignV, AnchorPosCoordH, AnchorPosCoordV, AnchorResolveCtx, Arc, BTreeMap,
    BlockBox, DEFAULT_TBX_LR_INSET_PT, DEFAULT_TBX_TB_INSET_PT, DrawingAnchorRelH,
    DrawingAnchorRelV, DrawingResolveOptions, DrawingWrapKind, DrawingWrapPaddingPt,
    DrawingWrapText, Emu, MAX_DRAWING_EXTENT_PT, MAX_MCE_DEPTH, MAX_SHAPE_POINTS,
    MAX_SHAPE_TEXTBOX_DEPTH, MAX_THEME_SEARCH_NODES, MceContext, MceScope, OoxmlElement, OoxmlNode,
    OoxmlPackage, ParsedAnchoredDrawing, PartId, Point, ResolvedInlineDrawing, SVG_WRAP_DIVISOR,
    SizeRelSpecH, SizeRelSpecV, TextboxLayoutParams, TextboxVAlign, VerticalLayoutMode,
    any_rel_attr, lookup_preprobed, parse_css_length_pt, parse_pct_100k, parse_rel_h_token,
    parse_rel_v_token, preprobed_natural_pt, probe_image_natural_size_pt, resolve_rel_target,
};

pub(super) fn parse_position_h(anchor_el: &OoxmlElement) -> (DrawingAnchorRelH, AnchorPosCoordH) {
    let Some(pos_h) = find_child_local(anchor_el, "positionH") else {
        return (DrawingAnchorRelH::Column, AnchorPosCoordH::OffsetPt(0.0));
    };
    let rel = parse_rel_h_token(attr_str(pos_h, "relativeFrom").unwrap_or("column"));
    if let Some(pct_el) = find_child_local(pos_h, "pctPosHOffset")
        && let Some(pct) = parse_pct_100k(&elem_text(pct_el))
    {
        return (rel, AnchorPosCoordH::PctFrac(f64::from(pct) / 100_000.0));
    }
    if let Some(align_el) = find_child_local(pos_h, "align") {
        let align = match elem_text(align_el).as_str() {
            "center" => AnchorAlignH::Center,
            "right" => AnchorAlignH::Right,
            "inside" => AnchorAlignH::Inside,
            "outside" => AnchorAlignH::Outside,
            _ => AnchorAlignH::Left,
        };
        return (rel, AnchorPosCoordH::Align(align));
    }
    let offset = find_child_local(pos_h, "posOffset")
        .and_then(|el| elem_text(el).trim().parse::<i64>().ok())
        .map_or(0.0, emu_i64_to_pt);
    (rel, AnchorPosCoordH::OffsetPt(offset))
}

pub(super) fn parse_position_v(anchor_el: &OoxmlElement) -> (DrawingAnchorRelV, AnchorPosCoordV) {
    let Some(pos_v) = find_child_local(anchor_el, "positionV") else {
        return (DrawingAnchorRelV::Paragraph, AnchorPosCoordV::OffsetPt(0.0));
    };
    let rel = parse_rel_v_token(attr_str(pos_v, "relativeFrom").unwrap_or("paragraph"));
    if let Some(pct_el) = find_child_local(pos_v, "pctPosVOffset")
        && let Some(pct) = parse_pct_100k(&elem_text(pct_el))
    {
        return (rel, AnchorPosCoordV::PctFrac(f64::from(pct) / 100_000.0));
    }
    if let Some(align_el) = find_child_local(pos_v, "align") {
        let align = match elem_text(align_el).as_str() {
            "center" => AnchorAlignV::Center,
            "bottom" => AnchorAlignV::Bottom,
            "inside" => AnchorAlignV::Inside,
            "outside" => AnchorAlignV::Outside,
            _ => AnchorAlignV::Top,
        };
        return (rel, AnchorPosCoordV::Align(align));
    }
    let offset = find_child_local(pos_v, "posOffset")
        .and_then(|el| elem_text(el).trim().parse::<i64>().ok())
        .map_or(0.0, emu_i64_to_pt);
    (rel, AnchorPosCoordV::OffsetPt(offset))
}

pub(super) fn parse_size_rel_h(anchor_el: &OoxmlElement) -> Option<SizeRelSpecH> {
    let el = find_child_local(anchor_el, "sizeRelH")?;
    let pct_el = find_child_local(el, "pctWidth")?;
    let pct_100k = parse_pct_100k(&elem_text(pct_el))?;
    if pct_100k <= 0 {
        return None;
    }
    Some(SizeRelSpecH {
        rel: parse_rel_h_token(attr_str(el, "relativeFrom").unwrap_or("margin")),
        pct_frac: (f64::from(pct_100k) / 100_000.0).clamp(0.0, 10.0),
    })
}

pub(super) fn parse_size_rel_v(anchor_el: &OoxmlElement) -> Option<SizeRelSpecV> {
    let el = find_child_local(anchor_el, "sizeRelV")?;
    let pct_el = find_child_local(el, "pctHeight")?;
    let pct_100k = parse_pct_100k(&elem_text(pct_el))?;
    if pct_100k <= 0 {
        return None;
    }
    Some(SizeRelSpecV {
        rel: parse_rel_v_token(attr_str(el, "relativeFrom").unwrap_or("margin")),
        pct_frac: (f64::from(pct_100k) / 100_000.0).clamp(0.0, 10.0),
    })
}

pub(super) fn parse_wrap_mode(
    anchor_el: &OoxmlElement,
) -> (DrawingWrapKind, DrawingWrapText, Vec<Point>) {
    if find_child_local(anchor_el, "wrapTopAndBottom").is_some() {
        return (
            DrawingWrapKind::TopAndBottom,
            DrawingWrapText::BothSides,
            Vec::new(),
        );
    }
    if let Some(el) = find_child_local(anchor_el, "wrapSquare") {
        return (DrawingWrapKind::Square, parse_wrap_text(el), Vec::new());
    }
    if let Some(el) = find_child_local(anchor_el, "wrapTight") {
        let poly = parse_wrap_polygon(el);
        return (DrawingWrapKind::Tight, parse_wrap_text(el), poly);
    }
    if let Some(el) = find_child_local(anchor_el, "wrapThrough") {
        let poly = parse_wrap_polygon(el);
        return (DrawingWrapKind::Through, parse_wrap_text(el), poly);
    }
    (
        DrawingWrapKind::None,
        DrawingWrapText::BothSides,
        Vec::new(),
    )
}

pub(super) fn parse_wrap_text(wrap_el: &OoxmlElement) -> DrawingWrapText {
    match attr_str(wrap_el, "wrapText").unwrap_or("bothSides") {
        "left" => DrawingWrapText::Left,
        "right" => DrawingWrapText::Right,
        "largest" => DrawingWrapText::Largest,
        _ => DrawingWrapText::BothSides,
    }
}

pub(super) fn parse_wrap_polygon(wrap_el: &OoxmlElement) -> Vec<Point> {
    let Some(poly_el) = find_child_local(wrap_el, "wrapPolygon") else {
        return Vec::new();
    };
    let mut pts = Vec::new();
    for child in &poly_el.children {
        if pts.len() >= MAX_SHAPE_POINTS {
            break;
        }
        let OoxmlNode::Element(pt) = child else {
            continue;
        };
        if matches!(pt.local_name.as_ref(), "start" | "lineTo")
            && let (Some(x), Some(y)) = (attr_opt_i64(Some(pt), "x"), attr_opt_i64(Some(pt), "y"))
        {
            let nx = (x as f64 / SVG_WRAP_DIVISOR).clamp(-1.0, 2.0);
            let ny = (y as f64 / SVG_WRAP_DIVISOR).clamp(-1.0, 2.0);
            pts.push(Point::new(nx, ny));
        }
    }
    pts
}

pub(super) fn anchor_rel_h_span(
    rel: DrawingAnchorRelH,
    ctx: &AnchorResolveCtx,
) -> (f64, f64, bool) {
    let is_even_1based = !ctx.page_index.is_multiple_of(2);
    let odd_or_unmirrored = !ctx.mirror_margins || !is_even_1based;
    let (rx0, rx1) = match rel {
        DrawingAnchorRelH::Page => (ctx.page_rect.x0, ctx.page_rect.x1),
        DrawingAnchorRelH::Margin => (ctx.margin_rect.x0, ctx.margin_rect.x1),
        DrawingAnchorRelH::Column => (ctx.col_rect.x0, ctx.col_rect.x1),
        DrawingAnchorRelH::Character => (ctx.anchor_char_x_pt, ctx.col_rect.x1),
        DrawingAnchorRelH::LeftMargin => (ctx.page_rect.x0, ctx.margin_rect.x0),
        DrawingAnchorRelH::RightMargin => (ctx.margin_rect.x1, ctx.page_rect.x1),
        DrawingAnchorRelH::InsideMargin => {
            if odd_or_unmirrored {
                (ctx.page_rect.x0, ctx.margin_rect.x0)
            } else {
                (ctx.margin_rect.x1, ctx.page_rect.x1)
            }
        }
        DrawingAnchorRelH::OutsideMargin => {
            if odd_or_unmirrored {
                (ctx.margin_rect.x1, ctx.page_rect.x1)
            } else {
                (ctx.page_rect.x0, ctx.margin_rect.x0)
            }
        }
    };
    (rx0, rx1, odd_or_unmirrored)
}

pub(super) fn anchor_rel_v_span(rel: DrawingAnchorRelV, ctx: &AnchorResolveCtx) -> (f64, f64) {
    match rel {
        DrawingAnchorRelV::Page => (ctx.page_rect.y0, ctx.page_rect.y1),
        DrawingAnchorRelV::Margin | DrawingAnchorRelV::InsideMargin => {
            (ctx.margin_rect.y0, ctx.margin_rect.y1)
        }
        DrawingAnchorRelV::Paragraph => (ctx.anchor_para_y_pt, ctx.margin_rect.y1),
        DrawingAnchorRelV::Line => (ctx.anchor_line_y_pt, ctx.margin_rect.y1),
        DrawingAnchorRelV::TopMargin => (ctx.page_rect.y0, ctx.margin_rect.y0),
        DrawingAnchorRelV::BottomMargin | DrawingAnchorRelV::OutsideMargin => {
            (ctx.margin_rect.y1, ctx.page_rect.y1)
        }
    }
}

pub(super) fn resolve_anchor_effective_size(
    parsed: &ParsedAnchoredDrawing,
    ctx: &AnchorResolveCtx,
) -> (f64, f64) {
    let w = if let Some(srh) = parsed.size_rel_h {
        let (x0, x1, _) = anchor_rel_h_span(srh.rel, ctx);
        ((x1 - x0).max(0.0) * srh.pct_frac).clamp(1.0, MAX_DRAWING_EXTENT_PT)
    } else {
        parsed.unrotated_w_pt
    };
    let h = if let Some(srv) = parsed.size_rel_v {
        let (y0, y1) = anchor_rel_v_span(srv.rel, ctx);
        ((y1 - y0).max(0.0) * srv.pct_frac).clamp(1.0, MAX_DRAWING_EXTENT_PT)
    } else {
        parsed.unrotated_h_pt
    };
    (w, h)
}

pub(super) fn resolve_coord_h(
    parsed: &ParsedAnchoredDrawing,
    rot_w_pt: f64,
    ctx: &AnchorResolveCtx,
) -> f64 {
    let (rx0, rx1, odd_or_unmirrored) = anchor_rel_h_span(parsed.rel_h, ctx);
    match parsed.coord_h {
        AnchorPosCoordH::OffsetPt(off) => rx0 + off,
        AnchorPosCoordH::PctFrac(frac) => rx0 + frac * (rx1 - rx0),
        AnchorPosCoordH::Align(align) => {
            let eff = match align {
                AnchorAlignH::Inside => {
                    if odd_or_unmirrored {
                        AnchorAlignH::Left
                    } else {
                        AnchorAlignH::Right
                    }
                }
                AnchorAlignH::Outside => {
                    if odd_or_unmirrored {
                        AnchorAlignH::Right
                    } else {
                        AnchorAlignH::Left
                    }
                }
                other => other,
            };
            match eff {
                AnchorAlignH::Left => rx0,
                AnchorAlignH::Center => rx0 + 0.5 * ((rx1 - rx0) - rot_w_pt),
                AnchorAlignH::Right => rx1 - rot_w_pt,
                AnchorAlignH::Inside | AnchorAlignH::Outside => rx0,
            }
        }
    }
}

pub(super) fn resolve_coord_v(
    parsed: &ParsedAnchoredDrawing,
    rot_h_pt: f64,
    ctx: &AnchorResolveCtx,
) -> f64 {
    let (ry0, ry1) = anchor_rel_v_span(parsed.rel_v, ctx);
    match parsed.coord_v {
        AnchorPosCoordV::OffsetPt(off) => ry0 + off,
        AnchorPosCoordV::PctFrac(frac) => ry0 + frac * (ry1 - ry0),
        AnchorPosCoordV::Align(align) => match align {
            AnchorAlignV::Top | AnchorAlignV::Inside => ry0,
            AnchorAlignV::Center => ry0 + 0.5 * ((ry1 - ry0) - rot_h_pt),
            AnchorAlignV::Bottom | AnchorAlignV::Outside => ry1 - rot_h_pt,
        },
    }
}

pub(crate) fn rotated_aabb(w: f64, h: f64, deg: f64) -> (f64, f64) {
    if deg.abs() < 1e-6 {
        return (w, h);
    }
    let rad = deg.to_radians();
    let (s, c) = (rad.sin().abs(), rad.cos().abs());
    (w * c + h * s, w * s + h * c)
}

pub(crate) fn emu_i64_to_pt(emu: i64) -> f64 {
    Emu(emu).to_points().value()
}

pub(super) fn attr_emu_pt(el: &OoxmlElement, local: &str) -> f64 {
    attr_opt_i64(Some(el), local)
        .map_or(0.0, |v| emu_i64_to_pt(v).clamp(0.0, MAX_DRAWING_EXTENT_PT))
}

pub(crate) fn attr_str<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(crate) fn attr_opt_i64(el: Option<&OoxmlElement>, local: &str) -> Option<i64> {
    attr_str(el?, local)?.trim().parse::<i64>().ok()
}

pub(super) fn attr_bool(el: &OoxmlElement, local: &str) -> bool {
    matches!(attr_str(el, local), Some("1" | "true" | "on"))
}

pub(super) fn elem_text(el: &OoxmlElement) -> String {
    let mut s = String::new();
    for child in &el.children {
        if let OoxmlNode::Text(t) = child {
            s.push_str(&t.value);
        }
    }
    s
}

pub(crate) fn find_child_local<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    el.children.iter().find_map(|c| match c {
        OoxmlNode::Element(ce) if ce.local_name.as_ref() == local => Some(ce.as_ref()),
        _ => None,
    })
}

pub(crate) fn find_descendant_named<'a>(
    root: &'a OoxmlElement,
    local: &str,
) -> Option<&'a OoxmlElement> {
    let mut queue = std::collections::VecDeque::from([root]);
    let mut visited = 0_usize;
    while let Some(el) = queue.pop_front() {
        visited += 1;
        if visited > MAX_THEME_SEARCH_NODES {
            break;
        }
        if el.local_name.as_ref() == local {
            return Some(el);
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                queue.push_back(ce);
            }
        }
    }
    None
}

pub(super) fn find_chart_element_mce<'a>(
    root: &'a OoxmlElement,
    pkg: &'a OoxmlPackage,
    part_id: &PartId,
) -> Option<&'a OoxmlElement> {
    let mce = MceContext::standard();
    let scope = MceScope::from_part_and_container(pkg.part(part_id), root);
    let mut stack: Vec<(&'a OoxmlElement, MceScope, usize)> = vec![(root, scope, 0)];
    let mut visited = 0_usize;
    while let Some((el, cur_scope, depth)) = stack.pop() {
        visited += 1;
        if visited > MAX_THEME_SEARCH_NODES || depth > MAX_MCE_DEPTH {
            break;
        }
        if el.local_name.as_ref() == "chart" {
            return Some(el);
        }
        let logical = mce.logical_children(&el.children, &cur_scope, depth, MAX_MCE_DEPTH);
        let mut children = Vec::new();
        for item in logical.iter(&cur_scope) {
            if let Some(ce) = item.node.as_element() {
                let next_scope = item.scope.push_element(ce).into_owned();
                children.push((ce.as_ref(), next_scope, depth + 1));
            }
        }
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    None
}

pub(super) fn parse_vml_textbox_insets(tbx: &OoxmlElement) -> (f64, f64, f64, f64) {
    let mut vals = [
        DEFAULT_TBX_LR_INSET_PT,
        DEFAULT_TBX_TB_INSET_PT,
        DEFAULT_TBX_LR_INSET_PT,
        DEFAULT_TBX_TB_INSET_PT,
    ];
    let Some(raw) = attr_str(tbx, "inset") else {
        return (vals[0], vals[1], vals[2], vals[3]);
    };
    for (idx, part) in raw.split(',').take(4).enumerate() {
        if let Some(pt) = parse_css_length_pt(part) {
            vals[idx] = pt.max(0.0);
        }
    }
    (vals[0], vals[1], vals[2], vals[3])
}

pub(crate) fn parse_vml_textbox(
    shape: &OoxmlElement,
    width_pt: f64,
    height_pt: f64,
    valign: TextboxVAlign,
    opts: &mut DrawingResolveOptions<'_, '_>,
) -> (Arc<[BlockBox]>, bool) {
    if opts.textbox_depth >= MAX_SHAPE_TEXTBOX_DEPTH {
        return (Arc::from([]), false);
    }
    let Some(layout_fn) = opts.layout_tbx.as_deref_mut() else {
        return (Arc::from([]), false);
    };
    let Some(tbx) = find_descendant_named(shape, "textbox") else {
        return (Arc::from([]), false);
    };
    let Some(txbx_content) = find_descendant_named(tbx, "txbxContent") else {
        return (Arc::from([]), false);
    };
    let (l_ins, t_ins, r_ins, b_ins) = parse_vml_textbox_insets(tbx);
    let inner_w = (width_pt - l_ins - r_ins).max(12.0);
    let inner_h = (height_pt - t_ins - b_ins).max(0.0);
    let mut blocks = layout_fn(
        txbx_content,
        TextboxLayoutParams {
            inner_w,
            next_depth: opts.textbox_depth + 1,
            vert_mode: VerticalLayoutMode::Horizontal,
            font_scale: 1.0,
            ln_spc_reduction: 0.0,
        },
    );
    if blocks.is_empty() {
        return (Arc::from([]), false);
    }
    let content_h: f64 = blocks.iter().map(|b| b.rect().height()).sum();
    let has_overflow = content_h > inner_h + 0.01;
    let v_shift = match valign {
        TextboxVAlign::Top => 0.0,
        TextboxVAlign::Center => ((inner_h - content_h) * 0.5).max(0.0),
        TextboxVAlign::Bottom => (inner_h - content_h).max(0.0),
    };
    crate::section::shift_blocks_xy(&mut blocks, l_ins, t_ins + v_shift);
    (Arc::from(blocks), has_overflow)
}

pub(crate) fn parse_vml_anchors_with_fallback(
    shape: &OoxmlElement,
    props: &BTreeMap<String, String>,
    default_left_pt: f64,
    default_top_pt: f64,
) -> (
    DrawingAnchorRelH,
    AnchorPosCoordH,
    DrawingAnchorRelV,
    AnchorPosCoordV,
) {
    let wrap_el = find_child_local(shape, "wrap");
    let rel_h_raw = props
        .get("mso-position-horizontal-relative")
        .map(String::as_str)
        .or_else(|| wrap_el.and_then(|w| attr_str(w, "anchorx")));
    let rel_h = match rel_h_raw.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("page") => DrawingAnchorRelH::Page,
        Some("margin") => DrawingAnchorRelH::Margin,
        Some("left-margin-area") => DrawingAnchorRelH::LeftMargin,
        Some("right-margin-area") => DrawingAnchorRelH::RightMargin,
        Some("inner-margin-area") => DrawingAnchorRelH::InsideMargin,
        Some("outer-margin-area") => DrawingAnchorRelH::OutsideMargin,
        _ => DrawingAnchorRelH::Column,
    };
    let margin_l = props
        .get("margin-left")
        .or_else(|| props.get("left"))
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(default_left_pt);
    let coord_h = match props
        .get("mso-position-horizontal")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("left") => AnchorPosCoordH::Align(AnchorAlignH::Left),
        Some("center") => AnchorPosCoordH::Align(AnchorAlignH::Center),
        Some("right") => AnchorPosCoordH::Align(AnchorAlignH::Right),
        Some("inside") => AnchorPosCoordH::Align(AnchorAlignH::Inside),
        Some("outside") => AnchorPosCoordH::Align(AnchorAlignH::Outside),
        _ => AnchorPosCoordH::OffsetPt(margin_l),
    };
    let rel_v_raw = props
        .get("mso-position-vertical-relative")
        .map(String::as_str)
        .or_else(|| wrap_el.and_then(|w| attr_str(w, "anchory")));
    let rel_v = match rel_v_raw.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("page") => DrawingAnchorRelV::Page,
        Some("margin") => DrawingAnchorRelV::Margin,
        Some("line") => DrawingAnchorRelV::Line,
        Some("top-margin-area") => DrawingAnchorRelV::TopMargin,
        Some("bottom-margin-area") => DrawingAnchorRelV::BottomMargin,
        Some("inner-margin-area") => DrawingAnchorRelV::InsideMargin,
        Some("outer-margin-area") => DrawingAnchorRelV::OutsideMargin,
        _ => DrawingAnchorRelV::Paragraph,
    };
    let margin_t = props
        .get("margin-top")
        .or_else(|| props.get("top"))
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(default_top_pt);
    let coord_v = match props
        .get("mso-position-vertical")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("top") => AnchorPosCoordV::Align(AnchorAlignV::Top),
        Some("center") => AnchorPosCoordV::Align(AnchorAlignV::Center),
        Some("bottom") => AnchorPosCoordV::Align(AnchorAlignV::Bottom),
        Some("inside") => AnchorPosCoordV::Align(AnchorAlignV::Inside),
        Some("outside") => AnchorPosCoordV::Align(AnchorAlignV::Outside),
        _ => AnchorPosCoordV::OffsetPt(margin_t),
    };
    (rel_h, coord_h, rel_v, coord_v)
}

pub(crate) fn resolve_vml_imagedata(
    shape: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    opts: &DrawingResolveOptions<'_, '_>,
) -> (Option<Arc<str>>, Option<(f64, f64)>) {
    let Some(package) = pkg else {
        return (None, None);
    };
    let Some(img) = find_descendant_named(shape, "imagedata") else {
        return (None, None);
    };
    let Some(rel_id) = any_rel_attr(img) else {
        return (None, None);
    };
    let Some(target) = resolve_rel_target(package, part_id, rel_id) else {
        return (None, None);
    };
    let probed = if let Some(map) = opts.preprobed_media
        && let Some(info) = lookup_preprobed(map, target)
    {
        Some(preprobed_natural_pt(info))
    } else if !opts.strict_sandbox_media {
        package
            .raw_part(target)
            .and_then(|bytes| probe_image_natural_size_pt(bytes, None))
    } else {
        None
    };
    (Some(Arc::from(rel_id)), probed)
}

pub(crate) fn parse_vml_wrap_kind(shape: &OoxmlElement) -> DrawingWrapKind {
    let raw = find_child_local(shape, "wrap").and_then(|w| attr_str(w, "type"));
    match raw.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("square") => DrawingWrapKind::Square,
        Some("tight") => DrawingWrapKind::Tight,
        Some("through") => DrawingWrapKind::Through,
        Some("topandbottom") => DrawingWrapKind::TopAndBottom,
        _ => DrawingWrapKind::None,
    }
}

pub(super) fn parse_anchored_vml_pict<'a, 'b>(
    pict: &'a OoxmlElement,
    part_id: &'a PartId,
    pkg: Option<&'a OoxmlPackage>,
    opts: DrawingResolveOptions<'a, 'b>,
) -> Option<ParsedAnchoredDrawing> {
    let vml = crate::vml::resolve_vml_pict_shape(pict, part_id, pkg, opts)?;
    let (rot_w, rot_h) = rotated_aabb(vml.unrotated_w, vml.unrotated_h, vml.drawing.rotation_deg);
    Some(ParsedAnchoredDrawing {
        node_id: pict.id,
        rel_h: vml.rel_h,
        coord_h: vml.coord_h,
        rel_v: vml.rel_v,
        coord_v: vml.coord_v,
        behind_doc: vml.behind_doc,
        allow_overlap: true,
        layout_in_cell: vml.layout_in_cell,
        wrap_kind: vml.wrap_kind,
        wrap_text: DrawingWrapText::BothSides,
        wrap_dist: DrawingWrapPaddingPt::default(),
        norm_polygon: Vec::new(),
        unrotated_w_pt: vml.unrotated_w,
        unrotated_h_pt: vml.unrotated_h,
        rot_w_pt: rot_w.min(MAX_DRAWING_EXTENT_PT),
        rot_h_pt: rot_h.min(MAX_DRAWING_EXTENT_PT),
        size_rel_h: None,
        size_rel_v: None,
        effect_extent: DrawingWrapPaddingPt::default(),
        drawing: vml.drawing,
    })
}

pub(super) fn resolve_inline_vml_pict<'a, 'b>(
    pict: &'a OoxmlElement,
    part_id: &'a PartId,
    pkg: Option<&'a OoxmlPackage>,
    opts: DrawingResolveOptions<'a, 'b>,
) -> Option<ResolvedInlineDrawing> {
    let vml = crate::vml::resolve_vml_pict_shape(pict, part_id, pkg, opts)?;
    let (rot_w, rot_h) = rotated_aabb(vml.unrotated_w, vml.unrotated_h, vml.drawing.rotation_deg);
    Some(ResolvedInlineDrawing {
        occupied_w_pt: rot_w.min(MAX_DRAWING_EXTENT_PT),
        occupied_h_pt: rot_h.min(MAX_DRAWING_EXTENT_PT),
        box_offset_x_pt: 0.5 * (rot_w - vml.unrotated_w),
        box_offset_y_pt: 0.5 * (rot_h - vml.unrotated_h),
        drawing: vml.drawing,
    })
}
