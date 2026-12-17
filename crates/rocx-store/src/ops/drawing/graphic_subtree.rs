use super::{
    Arc, DRAWING_WRAP_POLYGON_MAX_POINTS, DrawingAnchorSpec, DrawingPositionSpec, DrawingWrap,
    HorizontalPlacement, HorizontalRelativeFrom, NodeIdAllocator, NodeKind, OoxmlAttribute,
    OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlText, PIC_NS, PartId, PicturePartsArgs,
    PrefixTag, ResourceLimits, ST_COORDINATE_MAX, ST_COORDINATE_MIN, ST_POSITION_OFFSET_MAX,
    ST_POSITION_OFFSET_MIN, ST_POSITIVE_COORDINATE_MAX, StoreError, StoreRejection,
    VerticalPlacement, VerticalRelativeFrom, XmlNamespace, parse_i64_bytes,
    part_exists_case_insensitive,
};

pub(crate) fn map_store_err(err: StoreError) -> StoreRejection {
    match err {
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

pub(crate) fn push_unique_part(touched: &mut Vec<PartId>, part_id: PartId) {
    if !touched.contains(&part_id) {
        touched.push(part_id);
    }
}

pub(crate) fn unprefixed_attr(local: &str, val: impl Into<Box<str>>) -> OoxmlAttribute {
    OoxmlAttribute::new(XmlNamespace::None, local, None, val)
}

pub(crate) fn upsert_unprefixed_attr(
    attrs: &[OoxmlAttribute],
    local: &str,
    val: String,
) -> Vec<OoxmlAttribute> {
    let mut out = Vec::with_capacity(attrs.len() + 1);
    let mut replaced = false;
    for a in attrs {
        if a.namespace == XmlNamespace::None && a.local_name.as_ref() == local {
            out.push(unprefixed_attr(local, val.clone()));
            replaced = true;
        } else {
            out.push(a.clone());
        }
    }
    if !replaced {
        out.push(unprefixed_attr(local, val));
    }
    out
}

pub(crate) fn remove_unprefixed_attr(attrs: &[OoxmlAttribute], local: &str) -> Vec<OoxmlAttribute> {
    attrs
        .iter()
        .filter(|a| !(a.namespace == XmlNamespace::None && a.local_name.as_ref() == local))
        .cloned()
        .collect()
}

pub(crate) fn wp_elem(
    alloc: &mut NodeIdAllocator,
    kind: NodeKind,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind,
        prefix_tag: PrefixTag::Wp,
        namespace: XmlNamespace::Wp,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(crate) fn a_elem(
    alloc: &mut NodeIdAllocator,
    kind: NodeKind,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind,
        prefix_tag: PrefixTag::A,
        namespace: XmlNamespace::DrawingMl,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn pic_elem(
    alloc: &mut NodeIdAllocator,
    kind: NodeKind,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind,
        prefix_tag: PrefixTag::Pic,
        namespace: XmlNamespace::Pic,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(crate) fn validate_emu_dimensions(
    width_emu: i64,
    height_emu: i64,
) -> Result<(), StoreRejection> {
    if !(1..=ST_POSITIVE_COORDINATE_MAX).contains(&width_emu)
        || !(1..=ST_POSITIVE_COORDINATE_MAX).contains(&height_emu)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "drawing width/height ({width_emu}, {height_emu}) must be in 1..={ST_POSITIVE_COORDINATE_MAX}"
        )));
    }
    Ok(())
}

pub(super) fn resolve_allowlisted_image_mime(
    raw_ct: &str,
) -> Result<(&'static str, &'static str), StoreRejection> {
    let normalized = raw_ct.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "image/png" => Ok(("image/png", "png")),
        "image/jpeg" | "image/jpg" => Ok(("image/jpeg", "jpeg")),
        "image/gif" => Ok(("image/gif", "gif")),
        "image/bmp" => Ok(("image/bmp", "bmp")),
        "image/tiff" => Ok(("image/tiff", "tiff")),
        "image/webp" => Ok(("image/webp", "webp")),
        "image/jxl" => Ok(("image/jxl", "jxl")),
        "image/svg+xml" => Ok(("image/svg+xml", "svg")),
        _ => Err(StoreRejection::InvalidArgs(format!(
            "unsupported or disallowed image MIME type `{raw_ct}`"
        ))),
    }
}

pub(crate) fn validate_image_payload(
    pkg: &OoxmlPackage,
    content_type: &str,
    bytes: &[u8],
) -> Result<(&'static str, &'static str), StoreRejection> {
    let (canonical_mime, ext) = resolve_allowlisted_image_mime(content_type)?;
    if bytes.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "image payload cannot be empty".to_owned(),
        ));
    }
    if bytes.len() > ResourceLimits::DEFAULT.max_part_bytes {
        return Err(StoreRejection::InvalidArgs(format!(
            "image payload ({} bytes) exceeds max_part_bytes",
            bytes.len()
        )));
    }
    let current_raw: usize = pkg.raw_parts().values().map(Vec::len).sum();
    if current_raw.saturating_add(bytes.len()) > ResourceLimits::DEFAULT.max_memory_bytes {
        return Err(StoreRejection::InvalidArgs(
            "adding image exceeds max_memory_bytes limit".to_owned(),
        ));
    }
    Ok((canonical_mime, ext))
}

pub(super) fn existing_image_number(part_id: &PartId) -> Option<u32> {
    let lower = part_id.as_str().to_ascii_lowercase();
    let rest = lower.strip_prefix("word/media/image")?;
    let digits = rest.split('.').next()?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()
}

pub(crate) fn allocate_media_part_id(
    pkg: &OoxmlPackage,
    ext: &str,
) -> Result<PartId, StoreRejection> {
    let max_num = pkg
        .raw_parts()
        .keys()
        .chain(pkg.parts().keys())
        .filter_map(existing_image_number)
        .max()
        .unwrap_or(0);
    for idx in max_num.saturating_add(1)..100_000 {
        let candidate = format!("word/media/image{idx}.{ext}");
        if !part_exists_case_insensitive(pkg, &candidate) {
            return PartId::new(candidate)
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    for idx in 1u32..100_000 {
        let candidate = format!("word/media/image{idx}.{ext}");
        if !part_exists_case_insensitive(pkg, &candidate) {
            return PartId::new(candidate)
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    Err(StoreRejection::InvalidOperation(
        "exhausted media part identifiers".to_owned(),
    ))
}

pub(crate) fn relative_media_target(source_part: &PartId, media_part: &PartId) -> String {
    let src_segments: Vec<&str> = source_part.as_str().split('/').collect();
    let dst_segments: Vec<&str> = media_part.as_str().split('/').collect();
    let src_dir = &src_segments[..src_segments.len().saturating_sub(1)];
    let common = src_dir
        .iter()
        .zip(dst_segments.iter())
        .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
        .count();
    let mut parts = Vec::new();
    parts.extend(std::iter::repeat_n("..", src_dir.len() - common));
    parts.extend(dst_segments[common..].iter().copied());
    parts.join("/")
}

pub(crate) fn allocate_unique_doc_pr_id(part: &OoxmlPart) -> u32 {
    let mut used = std::collections::HashSet::new();
    let mut max_id = 0u32;

    fn scan(elem: &OoxmlElement, used: &mut std::collections::HashSet<u32>, max_id: &mut u32) {
        if elem.kind == NodeKind::DrawingDocPr
            && let Some(raw) = elem.attr(&XmlNamespace::None, "id")
            && let Some(parsed) = parse_i64_bytes(raw.as_bytes())
            && let Ok(uid) = u32::try_from(parsed)
        {
            used.insert(uid);
            if uid > *max_id {
                *max_id = uid;
            }
        }
        for c in &elem.children {
            if let Some(ce) = c.as_element() {
                scan(ce, used, max_id);
            }
        }
    }

    scan(&part.root, &mut used, &mut max_id);
    let mut cand = max_id.saturating_add(1).max(1);
    while used.contains(&cand) {
        cand = cand.saturating_add(1);
    }
    cand
}

pub(super) fn default_position_spec() -> DrawingPositionSpec {
    DrawingPositionSpec {
        relative_from_h: HorizontalRelativeFrom::Column,
        horizontal: HorizontalPlacement::OffsetEmu(0),
        relative_from_v: VerticalRelativeFrom::Paragraph,
        vertical: VerticalPlacement::OffsetEmu(0),
    }
}

pub(crate) fn validate_position_spec(spec: DrawingPositionSpec) -> Result<(), StoreRejection> {
    if let HorizontalPlacement::OffsetEmu(x) = spec.horizontal
        && !(ST_POSITION_OFFSET_MIN..=ST_POSITION_OFFSET_MAX).contains(&x)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "horizontal posOffset {x} outside {ST_POSITION_OFFSET_MIN}..={ST_POSITION_OFFSET_MAX}"
        )));
    }
    if let VerticalPlacement::OffsetEmu(y) = spec.vertical
        && !(ST_POSITION_OFFSET_MIN..=ST_POSITION_OFFSET_MAX).contains(&y)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "vertical posOffset {y} outside {ST_POSITION_OFFSET_MIN}..={ST_POSITION_OFFSET_MAX}"
        )));
    }
    Ok(())
}

pub(crate) fn validate_wrap_spec(
    wrap: &DrawingWrap,
    allow_inline: bool,
) -> Result<(), StoreRejection> {
    match wrap {
        DrawingWrap::Inline => {
            if !allow_inline {
                return Err(StoreRejection::InvalidArgs(
                    "DrawingWrap::Inline is not valid on DrawingAnchorSpec".to_owned(),
                ));
            }
            Ok(())
        }
        DrawingWrap::None | DrawingWrap::Square { .. } | DrawingWrap::TopAndBottom => Ok(()),
        DrawingWrap::Tight {
            polygon: Some(pts), ..
        }
        | DrawingWrap::Through {
            polygon: Some(pts), ..
        } => {
            if !(3..=DRAWING_WRAP_POLYGON_MAX_POINTS).contains(&pts.len()) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "wrapPolygon point count {} must be in 3..={DRAWING_WRAP_POLYGON_MAX_POINTS}",
                    pts.len()
                )));
            }
            for &(x, y) in pts {
                if !(ST_COORDINATE_MIN..=ST_COORDINATE_MAX).contains(&x)
                    || !(ST_COORDINATE_MIN..=ST_COORDINATE_MAX).contains(&y)
                {
                    return Err(StoreRejection::InvalidArgs(format!(
                        "wrapPolygon coordinate ({x}, {y}) out of ST_Coordinate bounds"
                    )));
                }
            }
            Ok(())
        }
        DrawingWrap::Tight { polygon: None, .. } | DrawingWrap::Through { polygon: None, .. } => {
            Ok(())
        }
    }
}

pub(super) fn wp_text_leaf_elem(
    alloc: &mut NodeIdAllocator,
    kind: NodeKind,
    local: &str,
    value: Box<str>,
) -> Arc<OoxmlElement> {
    let txt = Arc::new(OoxmlText {
        id: alloc.alloc(),
        value,
    });
    wp_elem(alloc, kind, local, Vec::new(), vec![OoxmlNode::Text(txt)])
}

pub(super) fn build_position_h(
    spec: DrawingPositionSpec,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let child = match spec.horizontal {
        HorizontalPlacement::Align(a) => wp_text_leaf_elem(
            alloc,
            NodeKind::DrawingPositionAlign,
            "align",
            a.as_wml_str().into(),
        ),
        HorizontalPlacement::OffsetEmu(off) => wp_text_leaf_elem(
            alloc,
            NodeKind::DrawingPositionOffset,
            "posOffset",
            off.to_string().into(),
        ),
    };
    wp_elem(
        alloc,
        NodeKind::DrawingPositionH,
        "positionH",
        vec![unprefixed_attr(
            "relativeFrom",
            spec.relative_from_h.as_wml_str(),
        )],
        vec![OoxmlNode::Element(child)],
    )
}

pub(super) fn build_position_v(
    spec: DrawingPositionSpec,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let child = match spec.vertical {
        VerticalPlacement::Align(a) => wp_text_leaf_elem(
            alloc,
            NodeKind::DrawingPositionAlign,
            "align",
            a.as_wml_str().into(),
        ),
        VerticalPlacement::OffsetEmu(off) => wp_text_leaf_elem(
            alloc,
            NodeKind::DrawingPositionOffset,
            "posOffset",
            off.to_string().into(),
        ),
    };
    wp_elem(
        alloc,
        NodeKind::DrawingPositionV,
        "positionV",
        vec![unprefixed_attr(
            "relativeFrom",
            spec.relative_from_v.as_wml_str(),
        )],
        vec![OoxmlNode::Element(child)],
    )
}

pub(super) fn build_wrap_polygon(
    polygon: Option<&[(i64, i64)]>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    const DEFAULT_POLY: [(i64, i64); 5] =
        [(0, 0), (0, 21_600), (21_600, 21_600), (21_600, 0), (0, 0)];
    let pts = polygon.unwrap_or(&DEFAULT_POLY);
    let mut children = Vec::with_capacity(pts.len());
    for (idx, &(x, y)) in pts.iter().enumerate() {
        let (kind, local) = if idx == 0 {
            (NodeKind::DrawingWrapPolygonStart, "start")
        } else {
            (NodeKind::DrawingWrapPolygonLineTo, "lineTo")
        };
        children.push(OoxmlNode::Element(wp_elem(
            alloc,
            kind,
            local,
            vec![
                unprefixed_attr("x", x.to_string()),
                unprefixed_attr("y", y.to_string()),
            ],
            Vec::new(),
        )));
    }
    wp_elem(
        alloc,
        NodeKind::DrawingWrapPolygon,
        "wrapPolygon",
        vec![unprefixed_attr("edited", "0")],
        children,
    )
}

pub(super) fn build_wrap_element(
    wrap: &DrawingWrap,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    match wrap {
        DrawingWrap::Inline => None,
        DrawingWrap::None => Some(wp_elem(
            alloc,
            NodeKind::DrawingWrapNone,
            "wrapNone",
            Vec::new(),
            Vec::new(),
        )),
        DrawingWrap::Square { wrap_text } => Some(wp_elem(
            alloc,
            NodeKind::DrawingWrapSquare,
            "wrapSquare",
            vec![unprefixed_attr("wrapText", wrap_text.as_wml_str())],
            Vec::new(),
        )),
        DrawingWrap::Tight { wrap_text, polygon } => {
            let poly = build_wrap_polygon(polygon.as_deref(), alloc);
            Some(wp_elem(
                alloc,
                NodeKind::DrawingWrapTight,
                "wrapTight",
                vec![unprefixed_attr("wrapText", wrap_text.as_wml_str())],
                vec![OoxmlNode::Element(poly)],
            ))
        }
        DrawingWrap::Through { wrap_text, polygon } => {
            let poly = build_wrap_polygon(polygon.as_deref(), alloc);
            Some(wp_elem(
                alloc,
                NodeKind::DrawingWrapThrough,
                "wrapThrough",
                vec![unprefixed_attr("wrapText", wrap_text.as_wml_str())],
                vec![OoxmlNode::Element(poly)],
            ))
        }
        DrawingWrap::TopAndBottom => Some(wp_elem(
            alloc,
            NodeKind::DrawingWrapTopBottom,
            "wrapTopAndBottom",
            Vec::new(),
            Vec::new(),
        )),
    }
}

pub(crate) fn build_graphic_subtree(
    args: &PicturePartsArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut cnv_attrs = vec![
        unprefixed_attr("id", args.doc_pr_id.to_string()),
        unprefixed_attr("name", args.name),
    ];
    if let Some(alt) = args.alt_text {
        cnv_attrs.push(unprefixed_attr("descr", alt));
    }
    let cnv_pr = pic_elem(alloc, NodeKind::Generic, "cNvPr", cnv_attrs, Vec::new());
    let cnv_pic_pr = pic_elem(alloc, NodeKind::Generic, "cNvPicPr", Vec::new(), Vec::new());
    let nv_pic_pr = pic_elem(
        alloc,
        NodeKind::PictureNvPicPr,
        "nvPicPr",
        Vec::new(),
        vec![OoxmlNode::Element(cnv_pr), OoxmlNode::Element(cnv_pic_pr)],
    );

    let blip = a_elem(
        alloc,
        NodeKind::PictureBlip,
        "blip",
        vec![args.rels_builder.attr("embed", args.rel_id)],
        Vec::new(),
    );
    let fill_rect = a_elem(alloc, NodeKind::Generic, "fillRect", Vec::new(), Vec::new());
    let stretch = a_elem(
        alloc,
        NodeKind::PictureStretch,
        "stretch",
        Vec::new(),
        vec![OoxmlNode::Element(fill_rect)],
    );
    let blip_fill = pic_elem(
        alloc,
        NodeKind::PictureBlipFill,
        "blipFill",
        Vec::new(),
        vec![OoxmlNode::Element(blip), OoxmlNode::Element(stretch)],
    );

    let off = a_elem(
        alloc,
        NodeKind::PictureTransformOffset,
        "off",
        vec![unprefixed_attr("x", "0"), unprefixed_attr("y", "0")],
        Vec::new(),
    );
    let ext = a_elem(
        alloc,
        NodeKind::PictureTransformExtent,
        "ext",
        vec![
            unprefixed_attr("cx", args.width_emu.to_string()),
            unprefixed_attr("cy", args.height_emu.to_string()),
        ],
        Vec::new(),
    );
    let xfrm = a_elem(
        alloc,
        NodeKind::PictureTransform,
        "xfrm",
        Vec::new(),
        vec![OoxmlNode::Element(off), OoxmlNode::Element(ext)],
    );
    let av_lst = a_elem(alloc, NodeKind::Generic, "avLst", Vec::new(), Vec::new());
    let prst_geom = a_elem(
        alloc,
        NodeKind::PicturePresetGeometry,
        "prstGeom",
        vec![unprefixed_attr("prst", "rect")],
        vec![OoxmlNode::Element(av_lst)],
    );
    let sp_pr = pic_elem(
        alloc,
        NodeKind::PictureShapeProperties,
        "spPr",
        Vec::new(),
        vec![OoxmlNode::Element(xfrm), OoxmlNode::Element(prst_geom)],
    );

    let pic = pic_elem(
        alloc,
        NodeKind::Picture,
        "pic",
        Vec::new(),
        vec![
            OoxmlNode::Element(nv_pic_pr),
            OoxmlNode::Element(blip_fill),
            OoxmlNode::Element(sp_pr),
        ],
    );
    let graphic_data = a_elem(
        alloc,
        NodeKind::DrawingGraphicData,
        "graphicData",
        vec![unprefixed_attr("uri", PIC_NS)],
        vec![OoxmlNode::Element(pic)],
    );
    a_elem(
        alloc,
        NodeKind::DrawingGraphic,
        "graphic",
        Vec::new(),
        vec![OoxmlNode::Element(graphic_data)],
    )
}

pub(crate) fn build_doc_pr(
    doc_pr_id: u32,
    name: &str,
    alt_text: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = vec![
        unprefixed_attr("id", doc_pr_id.to_string()),
        unprefixed_attr("name", name),
    ];
    if let Some(alt) = alt_text {
        attrs.push(unprefixed_attr("descr", alt));
    }
    wp_elem(alloc, NodeKind::DrawingDocPr, "docPr", attrs, Vec::new())
}

pub(crate) fn build_anchor_container(
    spec: &DrawingAnchorSpec,
    extent: Arc<OoxmlElement>,
    effect_extent: Option<Arc<OoxmlElement>>,
    doc_pr: Arc<OoxmlElement>,
    frame_pr: Option<Arc<OoxmlElement>>,
    graphic: Arc<OoxmlElement>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let simple_pos = wp_elem(
        alloc,
        NodeKind::DrawingSimplePos,
        "simplePos",
        vec![unprefixed_attr("x", "0"), unprefixed_attr("y", "0")],
        Vec::new(),
    );
    let pos_h = build_position_h(spec.position, alloc);
    let pos_v = build_position_v(spec.position, alloc);
    let wrap_elem = build_wrap_element(&spec.wrap, alloc).unwrap_or_else(|| {
        wp_elem(
            alloc,
            NodeKind::DrawingWrapNone,
            "wrapNone",
            Vec::new(),
            Vec::new(),
        )
    });

    let mut children = vec![
        OoxmlNode::Element(simple_pos),
        OoxmlNode::Element(pos_h),
        OoxmlNode::Element(pos_v),
        OoxmlNode::Element(extent),
    ];
    if let Some(ee) = effect_extent {
        children.push(OoxmlNode::Element(ee));
    }
    children.push(OoxmlNode::Element(wrap_elem));
    children.push(OoxmlNode::Element(doc_pr));
    if let Some(fp) = frame_pr {
        children.push(OoxmlNode::Element(fp));
    }
    children.push(OoxmlNode::Element(graphic));

    let attrs = vec![
        unprefixed_attr("distT", "0"),
        unprefixed_attr("distB", "0"),
        unprefixed_attr("distL", "0"),
        unprefixed_attr("distR", "0"),
        unprefixed_attr("simplePos", "0"),
        unprefixed_attr("relativeHeight", "251658240"),
        unprefixed_attr("behindDoc", if spec.behind_doc { "1" } else { "0" }),
        unprefixed_attr("locked", "0"),
        unprefixed_attr("layoutInCell", "1"),
        unprefixed_attr("allowOverlap", if spec.allow_overlap { "1" } else { "0" }),
    ];
    wp_elem(alloc, NodeKind::AnchoredDrawing, "anchor", attrs, children)
}
