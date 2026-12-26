use super::{
    Arc, BTreeSet, BorderEdgeName, BorderEdgeWrite, CT_SECTPR_SEQUENCE, DEFAULT_HEIGHT_TWIPS,
    DEFAULT_HF_MARGIN_TWIPS, DEFAULT_MARGIN_TWIPS, DEFAULT_WIDTH_TWIPS, MAX_PAGE_SIZE_TWIPS,
    MAX_SECTION_COLUMNS, MAX_TWIPS_SIGNED, NodeId, NodeIdAllocator, NodeKind, OoxmlAttribute,
    OoxmlElement, OoxmlNode, OoxmlPart, PageBordersSpec, PageOrientation, PartIndex,
    SectionColumnsSpec, SectionMetrics, SectionWriteSpec, StoreRejection, WmlBuilder, XmlNamespace,
    border_write_as_input, build_border_elem, find_element_indexed, find_ppr, parse_i32_bytes,
    validate_border_attrs,
};

pub(crate) fn sect_child<'a>(sect: &'a OoxmlElement, local: &str) -> Option<&'a Arc<OoxmlElement>> {
    sect.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
}

pub(super) fn clamped_twips(raw: Option<&str>, fallback: i32, max: i32) -> i32 {
    let Some(s) = raw else {
        return fallback;
    };
    let Some(v) = parse_i32_bytes(s.as_bytes()) else {
        return fallback;
    };
    if v <= 0 || v > max { fallback } else { v }
}

pub(super) fn clamped_margin(raw: Option<&str>, fallback: i32) -> i32 {
    let Some(s) = raw else {
        return fallback;
    };
    let Some(v) = parse_i32_bytes(s.as_bytes()) else {
        return fallback;
    };
    if v.unsigned_abs() > MAX_TWIPS_SIGNED.unsigned_abs() {
        fallback
    } else {
        v
    }
}

pub(super) fn metrics_of_section(sect: Option<&Arc<OoxmlElement>>) -> SectionMetrics {
    let pg_sz = sect.and_then(|s| sect_child(s, "pgSz"));
    let pg_mar = sect.and_then(|s| sect_child(s, "pgMar"));
    SectionMetrics {
        width: clamped_twips(
            pg_sz.and_then(|e| e.wml_attr("w")),
            DEFAULT_WIDTH_TWIPS,
            MAX_PAGE_SIZE_TWIPS,
        ),
        height: clamped_twips(
            pg_sz.and_then(|e| e.wml_attr("h")),
            DEFAULT_HEIGHT_TWIPS,
            MAX_PAGE_SIZE_TWIPS,
        ),
        top: clamped_margin(pg_mar.and_then(|e| e.wml_attr("top")), DEFAULT_MARGIN_TWIPS),
        right: clamped_margin(
            pg_mar.and_then(|e| e.wml_attr("right")),
            DEFAULT_MARGIN_TWIPS,
        ),
        bottom: clamped_margin(
            pg_mar.and_then(|e| e.wml_attr("bottom")),
            DEFAULT_MARGIN_TWIPS,
        ),
        left: clamped_margin(
            pg_mar.and_then(|e| e.wml_attr("left")),
            DEFAULT_MARGIN_TWIPS,
        ),
        gutter: clamped_margin(pg_mar.and_then(|e| e.wml_attr("gutter")), 0),
    }
}

pub(super) fn planned_dimensions(metrics: SectionMetrics, spec: &SectionWriteSpec) -> (i32, i32) {
    let mut width = spec.page_width.unwrap_or(metrics.width);
    let mut height = spec.page_height.unwrap_or(metrics.height);
    if let Some(orient) = spec.orientation
        && spec.page_width.is_none()
        && spec.page_height.is_none()
    {
        let long = metrics.width.max(metrics.height);
        let short = metrics.width.min(metrics.height);
        match orient {
            PageOrientation::Landscape => {
                width = long;
                height = short;
            }
            PageOrientation::Portrait => {
                width = short;
                height = long;
            }
        }
    }
    (width, height)
}

pub(super) fn validate_columns_spec(cols: &SectionColumnsSpec) -> Result<(), StoreRejection> {
    if !(1..=MAX_SECTION_COLUMNS).contains(&cols.count) {
        return Err(StoreRejection::InvalidArgs(format!(
            "columns count {} must be in 1..={MAX_SECTION_COLUMNS}",
            cols.count
        )));
    }
    if let Some(sp) = cols.space_twips
        && !(0..=MAX_TWIPS_SIGNED).contains(&sp)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "columns space_twips {sp} must be in 0..={MAX_TWIPS_SIGNED}"
        )));
    }
    if cols.equal_width && !cols.custom_cols.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "equal-width columns cannot carry custom column entries".to_owned(),
        ));
    }
    if !cols.equal_width {
        if cols.custom_cols.len() != cols.count {
            return Err(StoreRejection::InvalidArgs(format!(
                "custom_cols length {} must match count {}",
                cols.custom_cols.len(),
                cols.count
            )));
        }
        for entry in &cols.custom_cols {
            if !(1..=MAX_PAGE_SIZE_TWIPS).contains(&entry.width_twips) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "column width_twips {} must be in 1..={MAX_PAGE_SIZE_TWIPS}",
                    entry.width_twips
                )));
            }
            if let Some(sp) = entry.space_twips
                && !(0..=MAX_TWIPS_SIGNED).contains(&sp)
            {
                return Err(StoreRejection::InvalidArgs(format!(
                    "column space_twips {sp} must be in 0..={MAX_TWIPS_SIGNED}"
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn is_page_border_edge(edge: BorderEdgeName) -> bool {
    matches!(
        edge,
        BorderEdgeName::Top | BorderEdgeName::Left | BorderEdgeName::Bottom | BorderEdgeName::Right
    )
}

pub(super) fn validate_page_borders_spec(pb: &PageBordersSpec) -> Result<(), StoreRejection> {
    let mut seen = BTreeSet::new();
    for edge in &pb.edges {
        if !is_page_border_edge(edge.edge) {
            return Err(StoreRejection::InvalidArgs(format!(
                "page border cannot use edge {:?}",
                edge.edge
            )));
        }
        if !seen.insert(edge.edge.as_wml_local()) {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate page border edge {:?}",
                edge.edge
            )));
        }
        validate_border_attrs(&border_write_as_input(edge))?;
        if let Some(color) = edge.color.as_deref() {
            let clean = color.strip_prefix('#').unwrap_or(color);
            let valid = clean == "auto"
                || (clean.len() == 6 && clean.bytes().all(|b| b.is_ascii_hexdigit()));
            if !valid {
                return Err(StoreRejection::InvalidArgs(format!(
                    "invalid page border color `{color}`"
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn validate_section_spec(spec: &SectionWriteSpec) -> Result<(), StoreRejection> {
    for (name, val) in [
        ("page_width_twips", spec.page_width),
        ("page_height_twips", spec.page_height),
    ] {
        if let Some(v) = val
            && !(1..=MAX_PAGE_SIZE_TWIPS).contains(&v)
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "{name} {v} must be in 1..={MAX_PAGE_SIZE_TWIPS}"
            )));
        }
    }
    for (name, val) in [
        ("margin_top_twips", spec.margin_top),
        ("margin_right_twips", spec.margin_right),
        ("margin_bottom_twips", spec.margin_bottom),
        ("margin_left_twips", spec.margin_left),
        ("header_distance_twips", spec.header_distance),
        ("footer_distance_twips", spec.footer_distance),
        ("gutter_twips", spec.gutter),
    ] {
        if let Some(v) = val
            && !(0..=MAX_TWIPS_SIGNED).contains(&v)
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "{name} {v} must be in 0..={MAX_TWIPS_SIGNED}"
            )));
        }
    }
    if let Some(cols) = &spec.columns {
        validate_columns_spec(cols)?;
    }
    if let Some(pb) = &spec.page_borders {
        validate_page_borders_spec(pb)?;
    }
    Ok(())
}

pub(super) fn validate_content_box(
    metrics: SectionMetrics,
    spec: &SectionWriteSpec,
) -> Result<(), StoreRejection> {
    let (w, h) = planned_dimensions(metrics, spec);
    let top = spec.margin_top.unwrap_or(metrics.top);
    let right = spec.margin_right.unwrap_or(metrics.right);
    let bottom = spec.margin_bottom.unwrap_or(metrics.bottom);
    let left = spec.margin_left.unwrap_or(metrics.left);
    let gutter = spec.gutter.unwrap_or(metrics.gutter);

    if i64::from(w) - i64::from(left) - i64::from(gutter) - i64::from(right) <= 0 {
        return Err(StoreRejection::InvalidArgs(
            "margins exceed available page width".to_owned(),
        ));
    }
    if i64::from(h) - i64::from(top.unsigned_abs()) - i64::from(bottom.unsigned_abs()) <= 0 {
        return Err(StoreRejection::InvalidArgs(
            "margins exceed available page height".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn upsert_wml_attr(
    attrs: &[OoxmlAttribute],
    local: &str,
    val: String,
    builder: &WmlBuilder,
) -> Vec<OoxmlAttribute> {
    let mut out = Vec::with_capacity(attrs.len() + 1);
    let mut replaced = false;
    for a in attrs {
        if a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == local {
            out.push(builder.attr(local, val.clone()));
            replaced = true;
        } else {
            out.push(a.clone());
        }
    }
    if !replaced {
        out.push(builder.attr(local, val));
    }
    out
}

pub(crate) fn remove_wml_attr(attrs: &[OoxmlAttribute], local: &str) -> Vec<OoxmlAttribute> {
    attrs
        .iter()
        .filter(|a| !(a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == local))
        .cloned()
        .collect()
}

pub(super) fn remove_sect_child(sect_children: &mut Vec<OoxmlNode>, local: &str) {
    sect_children.retain(|c| c.as_element().is_none_or(|e| !e.is_wml(local)));
}

pub(super) fn sect_schema_insert_index(children: &[OoxmlNode], target_local: &str) -> usize {
    let target_rank = CT_SECTPR_SEQUENCE
        .iter()
        .position(|&name| name == target_local)
        .unwrap_or(CT_SECTPR_SEQUENCE.len());
    for (idx, child) in children.iter().enumerate() {
        if let Some(ce) = child.as_element()
            && ce.namespace == XmlNamespace::Wml
            && let Some(rank) = CT_SECTPR_SEQUENCE
                .iter()
                .position(|&name| name == ce.local_name.as_ref())
            && rank > target_rank
        {
            return idx;
        }
    }
    children.len()
}

pub(crate) fn upsert_sect_child(
    sect_children: &mut Vec<OoxmlNode>,
    local: &str,
    new_elem: Arc<OoxmlElement>,
) {
    if let Some(pos) = sect_children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| e.is_wml(local)))
    {
        sect_children[pos] = OoxmlNode::Element(new_elem);
    } else {
        let pos = sect_schema_insert_index(sect_children, local);
        sect_children.insert(pos, OoxmlNode::Element(new_elem));
    }
}

pub(super) fn build_updated_pg_sz(
    existing: Option<&Arc<OoxmlElement>>,
    width: i32,
    height: i32,
    orient: Option<PageOrientation>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = existing.map_or_else(Vec::new, |e| e.attributes.to_vec());
    attrs = upsert_wml_attr(&attrs, "w", width.to_string(), builder);
    attrs = upsert_wml_attr(&attrs, "h", height.to_string(), builder);
    if let Some(o) = orient {
        match o {
            PageOrientation::Landscape => {
                attrs = upsert_wml_attr(&attrs, "orient", "landscape".to_owned(), builder);
            }
            PageOrientation::Portrait => {
                attrs = remove_wml_attr(&attrs, "orient");
            }
        }
    }
    match existing {
        Some(prev) => builder.with_updated_attrs(prev, attrs, None),
        None => builder.generic_wml(alloc.alloc(), "pgSz", attrs, Vec::new()),
    }
}

pub(super) fn build_updated_pg_mar(
    existing: Option<&Arc<OoxmlElement>>,
    metrics: SectionMetrics,
    spec: &SectionWriteSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = existing.map_or_else(
        || {
            vec![
                builder.attr("top", metrics.top.to_string()),
                builder.attr("right", metrics.right.to_string()),
                builder.attr("bottom", metrics.bottom.to_string()),
                builder.attr("left", metrics.left.to_string()),
                builder.attr("header", DEFAULT_HF_MARGIN_TWIPS.to_string()),
                builder.attr("footer", DEFAULT_HF_MARGIN_TWIPS.to_string()),
                builder.attr("gutter", metrics.gutter.to_string()),
            ]
        },
        |e| e.attributes.to_vec(),
    );
    for (name, val) in [
        ("top", spec.margin_top),
        ("right", spec.margin_right),
        ("bottom", spec.margin_bottom),
        ("left", spec.margin_left),
        ("header", spec.header_distance),
        ("footer", spec.footer_distance),
        ("gutter", spec.gutter),
    ] {
        if let Some(v) = val {
            attrs = upsert_wml_attr(&attrs, name, v.to_string(), builder);
        }
    }
    match existing {
        Some(prev) => builder.with_updated_attrs(prev, attrs, None),
        None => builder.generic_wml(alloc.alloc(), "pgMar", attrs, Vec::new()),
    }
}

pub(super) fn build_cols_element(
    spec: &SectionColumnsSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = vec![builder.attr("num", spec.count.to_string())];
    if let Some(sp) = spec.space_twips {
        attrs.push(builder.attr("space", sp.to_string()));
    }
    if !spec.equal_width {
        attrs.push(builder.attr("equalWidth", "0"));
    }
    if spec.separator {
        attrs.push(builder.attr("sep", "1"));
    }
    let children = if spec.equal_width {
        Vec::new()
    } else {
        spec.custom_cols
            .iter()
            .map(|entry| {
                let mut col_attrs = vec![builder.attr("w", entry.width_twips.to_string())];
                if let Some(sp) = entry.space_twips {
                    col_attrs.push(builder.attr("space", sp.to_string()));
                }
                OoxmlNode::Element(builder.generic_wml(alloc.alloc(), "col", col_attrs, Vec::new()))
            })
            .collect()
    };
    builder.generic_wml(alloc.alloc(), "cols", attrs, children)
}

pub(super) fn build_page_borders_element(
    spec: &PageBordersSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let active_edges: Vec<&BorderEdgeWrite> = [
        BorderEdgeName::Top,
        BorderEdgeName::Left,
        BorderEdgeName::Bottom,
        BorderEdgeName::Right,
    ]
    .into_iter()
    .filter_map(|edge_name| {
        spec.edges
            .iter()
            .find(|e| e.edge == edge_name && e.val != "none" && e.val != "nil")
    })
    .collect();
    if active_edges.is_empty() {
        return None;
    }
    let attrs = vec![
        builder.attr("zOrder", spec.z_order.as_wml_str()),
        builder.attr("display", spec.display.as_wml_str()),
        builder.attr("offsetFrom", spec.offset_from.as_wml_str()),
    ];
    let children = active_edges
        .into_iter()
        .map(|edge| {
            let mut input = border_write_as_input(edge);
            let normalized_color = edge.color.as_deref().map(|c| {
                let s = c.strip_prefix('#').unwrap_or(c);
                if s == "auto" {
                    "auto".to_owned()
                } else {
                    s.to_ascii_uppercase()
                }
            });
            input.color = normalized_color.as_deref();
            OoxmlNode::Element(build_border_elem(&input, builder, alloc))
        })
        .collect();
    Some(builder.generic_wml(alloc.alloc(), "pgBorders", attrs, children))
}

pub(super) fn update_sect_pr(
    existing: Option<&Arc<OoxmlElement>>,
    spec: &SectionWriteSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let metrics = metrics_of_section(existing);
    let (w, h) = planned_dimensions(metrics, spec);
    let mut children = existing.map_or_else(Vec::new, |s| s.children.to_vec());

    let pg_sz_touched =
        spec.page_width.is_some() || spec.page_height.is_some() || spec.orientation.is_some();
    if pg_sz_touched || existing.is_none() {
        let cur_sz = existing.and_then(|s| sect_child(s, "pgSz"));
        let next_sz = build_updated_pg_sz(cur_sz, w, h, spec.orientation, builder, alloc);
        upsert_sect_child(&mut children, "pgSz", next_sz);
    }

    let pg_mar_touched = spec.margin_top.is_some()
        || spec.margin_right.is_some()
        || spec.margin_bottom.is_some()
        || spec.margin_left.is_some()
        || spec.header_distance.is_some()
        || spec.footer_distance.is_some()
        || spec.gutter.is_some();
    if pg_mar_touched || existing.is_none() {
        let cur_mar = existing.and_then(|s| sect_child(s, "pgMar"));
        let next_mar = build_updated_pg_mar(cur_mar, metrics, spec, builder, alloc);
        upsert_sect_child(&mut children, "pgMar", next_mar);
    }

    if let Some(pb) = &spec.page_borders {
        match build_page_borders_element(pb, builder, alloc) {
            Some(elem) => upsert_sect_child(&mut children, "pgBorders", elem),
            None => remove_sect_child(&mut children, "pgBorders"),
        }
    }
    if let Some(cols) = &spec.columns {
        let cols_elem = build_cols_element(cols, builder, alloc);
        upsert_sect_child(&mut children, "cols", cols_elem);
    }
    if let Some(va) = spec.vertical_align {
        let va_elem = builder.generic_wml(
            alloc.alloc(),
            "vAlign",
            vec![builder.attr("val", va.as_wml_str())],
            Vec::new(),
        );
        upsert_sect_child(&mut children, "vAlign", va_elem);
    }
    if let Some(rtl) = spec.rtl_gutter {
        if rtl {
            let rtl_elem = builder.generic_wml(alloc.alloc(), "rtlGutter", Vec::new(), Vec::new());
            upsert_sect_child(&mut children, "rtlGutter", rtl_elem);
        } else {
            remove_sect_child(&mut children, "rtlGutter");
        }
    }

    match existing {
        Some(prev) => prev.with_children(children),
        None => builder.generic_wml(alloc.alloc(), "sectPr", Vec::new(), children),
    }
}

pub(crate) fn find_body(part: &OoxmlPart) -> Result<&Arc<OoxmlElement>, StoreRejection> {
    part.root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body)
        .ok_or_else(|| StoreRejection::InvalidOperation("part does not contain w:body".to_owned()))
}

pub(super) fn is_inside_table(part: &OoxmlPart, index: &PartIndex, node_id: NodeId) -> bool {
    let mut cur = index.parent_of(node_id);
    let mut steps = 0usize;
    while let Some(pid) = cur {
        steps += 1;
        if steps > 1024 {
            break;
        }
        if let Some(elem) = find_element_indexed(part, index, pid)
            && elem.kind == NodeKind::Table
        {
            return true;
        }
        cur = index.parent_of(pid);
    }
    false
}

pub(crate) fn collect_mid_body_section_owners(
    part: &OoxmlPart,
) -> Vec<(NodeId, Arc<OoxmlElement>)> {
    let mut out = Vec::new();
    fn walk(elem: &OoxmlElement, in_table: bool, out: &mut Vec<(NodeId, Arc<OoxmlElement>)>) {
        if elem.kind == NodeKind::Table
            || elem.kind == NodeKind::Drawing
            || elem.is_wml("txbxContent")
        {
            return;
        }
        if elem.kind == NodeKind::Paragraph {
            if !in_table
                && let Some((_, ppr)) = find_ppr(elem)
                && let Some(sect) = sect_child(ppr, "sectPr")
            {
                out.push((elem.id, Arc::clone(sect)));
            }
            return;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                walk(ce, in_table, out);
            }
        }
    }
    walk(&part.root, false, &mut out);
    out
}

pub(super) fn find_governing_section_owner(
    part: &OoxmlPart,
    anchor_id: NodeId,
) -> Option<(NodeId, Arc<OoxmlElement>)> {
    let mut seen = false;
    let mut found = None;
    fn walk(
        elem: &OoxmlElement,
        anchor_id: NodeId,
        in_table: bool,
        seen: &mut bool,
        found: &mut Option<(NodeId, Arc<OoxmlElement>)>,
    ) {
        if found.is_some() || elem.kind == NodeKind::Drawing || elem.is_wml("txbxContent") {
            return;
        }
        if elem.id == anchor_id {
            *seen = true;
        }
        let next_in_table = in_table || elem.kind == NodeKind::Table;
        if elem.kind == NodeKind::Paragraph {
            if !*seen {
                for child in &elem.children {
                    if let Some(ce) = child.as_element() {
                        walk(ce, anchor_id, next_in_table, seen, found);
                    }
                }
            }
            if *seen
                && !in_table
                && let Some((_, ppr)) = find_ppr(elem)
                && let Some(sect) = sect_child(ppr, "sectPr")
            {
                *found = Some((elem.id, Arc::clone(sect)));
            }
            return;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                walk(ce, anchor_id, next_in_table, seen, found);
            }
        }
    }
    walk(&part.root, anchor_id, false, &mut seen, &mut found);
    found
}

pub(super) fn resolve_section_anchor_id(
    part: &OoxmlPart,
    index: &PartIndex,
    body_id: NodeId,
    node_id: NodeId,
) -> NodeId {
    let mut cur = Some(node_id);
    let mut steps = 0usize;
    let mut anchor_para = None;
    while let Some(id) = cur {
        steps += 1;
        if steps > 1024 || id == body_id {
            break;
        }
        if let Some(elem) = crate::ops::find_element_indexed(part, index, id) {
            if elem.kind == NodeKind::Drawing || elem.is_wml("txbxContent") {
                anchor_para = None;
            } else if elem.kind == NodeKind::Paragraph {
                anchor_para = Some(id);
            }
        }
        cur = index.parent_of(id);
    }
    anchor_para.unwrap_or(node_id)
}

/// Resolves the governing `<w:sectPr>` for `node_id` inside the main body story.
#[must_use]
pub(crate) fn governing_section_for_paragraph(
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
) -> Option<Arc<OoxmlElement>> {
    let body = find_body(part).ok()?;
    let anchor_id = resolve_section_anchor_id(part, index, body.id, node_id);
    let loc = index.location(anchor_id)?;
    if loc.story_root != body.id {
        return None;
    }
    if let Some((_, sect)) = find_governing_section_owner(part, anchor_id) {
        Some(sect)
    } else {
        body_sect_pr(body).cloned()
    }
}

pub(crate) fn body_sect_pr(body: &OoxmlElement) -> Option<&Arc<OoxmlElement>> {
    body.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sectPr"))
}

pub(crate) fn governing_content_width_twips(
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
) -> i32 {
    let sect = governing_section_for_paragraph(part, index, node_id);
    let m = metrics_of_section(sect.as_ref());
    (m.width - m.left - m.right - m.gutter).max(720)
}
