use super::{
    Arc, CONTINUOUS_VIEW_MARGIN_PT, ChapterSep, ColumnSpec, DocGridType, DocumentViewMode,
    HeaderFooterRole, LayoutError, LayoutOptions, LineNumberRestart, LineNumberingSpec,
    MAX_DOCUMENT_SECTIONS, MAX_PARAGRAPH_SPACING_PT, MAX_SECTION_COLUMNS, MAX_VIEWPORT_WIDTH_PT,
    MIN_VIEWPORT_WIDTH_PT, NodeId, NumberFormat, OoxmlElement, OoxmlNode, OoxmlPackage,
    PageBordersDisplay, PageBordersOffset, PageBordersSpec, PageBordersZOrder, PageMargins,
    PageSize, PageVerticalAlign, PaperSourceSpec, RawNotePr, SectionBreakType,
    SectionContentBoundsPt, SectionSpec, SectionStorySlice, StoryBlock, TextDirection,
    ThemeCatalog, XmlNamespace, is_standard_line_border, parse_border_from_element,
    quantize_viewport_width_pt, settings_part_id,
};

pub(super) fn parse_char_space_4096(raw: &str) -> Option<i32> {
    const MAX_CHAR_SPACE_RAW: i32 = 720 * 4096;
    const MIN_CHAR_SPACE_RAW: i32 = -72 * 4096;
    let trimmed = raw.trim();
    let val = if let Ok(v) = trimmed.parse::<i32>() {
        v
    } else if let Ok(u) = trimmed.parse::<u32>()
        && u >= 0x8000_0000
    {
        u as i32
    } else {
        return None;
    };
    Some(val.clamp(MIN_CHAR_SPACE_RAW, MAX_CHAR_SPACE_RAW))
}

pub(super) fn elem_contains_node(el: &OoxmlElement, target: NodeId) -> bool {
    if el.id == target {
        return true;
    }
    el.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|ce| elem_contains_node(ce, target))
    })
}

pub(super) fn find_body_element(root: &OoxmlElement) -> Option<&OoxmlElement> {
    if root.namespace == XmlNamespace::Wml && root.local_name.as_ref() == "body" {
        return Some(root);
    }
    root.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.namespace == XmlNamespace::Wml && e.local_name.as_ref() == "body")
        .map(Arc::as_ref)
}

pub(super) fn paragraph_sect_pr(el: &OoxmlElement) -> Option<&OoxmlElement> {
    if el.namespace != XmlNamespace::Wml || el.local_name.as_ref() != "p" {
        return None;
    }
    let ppr = el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.namespace == XmlNamespace::Wml && c.local_name.as_ref() == "pPr")?;
    ppr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.namespace == XmlNamespace::Wml && c.local_name.as_ref() == "sectPr")
        .map(Arc::as_ref)
}

/// Resolves the printable content dimensions (in points) for the section governing `paragraph_id`.
#[must_use]
pub fn resolve_section_content_size_pt(
    pkg: &OoxmlPackage,
    paragraph_id: Option<NodeId>,
) -> SectionContentBoundsPt {
    let body = find_body_element(&pkg.main_part().root);
    let sect_pr = body.and_then(|b| {
        let start_idx = paragraph_id
            .and_then(|pid| {
                b.children
                    .iter()
                    .position(|c| c.as_element().is_some_and(|e| elem_contains_node(e, pid)))
            })
            .unwrap_or(0);
        b.children[start_idx..]
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(|e| paragraph_sect_pr(e))
            .or_else(|| {
                b.children
                    .iter()
                    .rev()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.namespace == XmlNamespace::Wml && e.local_name.as_ref() == "sectPr")
                    .map(Arc::as_ref)
            })
    });
    let (mirror, gutter_at_top) = read_section_settings(pkg);
    let spec = parse_section_spec(
        sect_pr,
        mirror,
        gutter_at_top,
        &ThemeCatalog::default(),
        &LayoutOptions::default(),
    );
    let horiz_gutter = if spec.gutter_at_top {
        0.0
    } else {
        spec.gutter_pt
    };
    let margin_width_pt =
        (spec.width_pt - spec.margin_left_pt - spec.margin_right_pt - horiz_gutter).max(36.0);
    let margin_height_pt = (spec.height_pt - spec.margin_top_pt - spec.margin_bottom_pt).max(36.0);
    let column_width_pt = spec
        .columns
        .first()
        .map_or(margin_width_pt, |c| c.width_pt.max(36.0));
    SectionContentBoundsPt {
        margin_width_pt,
        margin_height_pt,
        column_width_pt,
    }
}

pub(crate) fn wml_attr<'a>(el: &'a OoxmlElement, name: &str) -> Option<&'a str> {
    el.wml_attr(name)
}

pub(crate) fn r_attr<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    for attr in &el.attributes {
        if attr.namespace == XmlNamespace::Rels && attr.local_name.as_ref() == local {
            return Some(attr.value.as_ref());
        }
    }
    el.wml_attr(local)
}

pub(crate) fn attr_signed_twips_f64(el: &OoxmlElement, name: &str) -> Option<f64> {
    let raw = wml_attr(el, name)?;
    let trimmed = raw.trim();
    let pt = if let Ok(parsed) = trimmed.parse::<i64>() {
        parsed as f64 / 20.0
    } else if let Some(pt_str) = trimmed.strip_suffix("pt") {
        let val = pt_str.trim().parse::<f64>().ok()?;
        if !val.is_finite() {
            return None;
        }
        val
    } else {
        let tw = trimmed.parse::<f64>().ok()?;
        if !tw.is_finite() {
            return None;
        }
        tw / 20.0
    };
    Some(pt.clamp(
        -MAX_PARAGRAPH_SPACING_PT * 2.0,
        MAX_PARAGRAPH_SPACING_PT * 2.0,
    ))
}

pub(crate) fn on_off_str(raw: &str) -> bool {
    !matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "off"
    )
}

pub(crate) fn read_section_settings(pkg: &OoxmlPackage) -> (bool, bool) {
    let Some(settings_id) = settings_part_id(pkg) else {
        return (false, false);
    };
    let Some(part) = pkg.part(&settings_id) else {
        return (false, false);
    };
    let mut mirror_margins = false;
    let mut gutter_at_top = false;
    for child in &part.root.children {
        let OoxmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        match el.local_name.as_ref() {
            "mirrorMargins" => mirror_margins = wml_attr(el, "val").is_none_or(on_off_str),
            "gutterAtTop" => gutter_at_top = wml_attr(el, "val").is_none_or(on_off_str),
            _ => {}
        }
    }
    (mirror_margins, gutter_at_top)
}

#[allow(dead_code)]
pub(crate) fn read_mirror_margins_setting(pkg: &OoxmlPackage) -> bool {
    read_section_settings(pkg).0
}

/// Splits body story blocks into sections delimited by `w:pPr/w:sectPr` and trailing `w:body/w:sectPr`.
pub(crate) fn group_blocks_into_sections<'a>(
    blocks: &'a [StoryBlock],
    trailing_sect_pr: Option<&'a OoxmlElement>,
    mirror_margins_setting: bool,
    gutter_at_top_setting: bool,
    theme: &ThemeCatalog,
    options: &LayoutOptions<'_>,
) -> Result<Vec<SectionStorySlice<'a>>, LayoutError> {
    let mut sections = Vec::new();
    let mut start = 0usize;
    for (idx, block) in blocks.iter().enumerate() {
        if let StoryBlock::Paragraph(sp) = block
            && let Some(sect_pr) = &sp.sect_pr
        {
            if sections.len() >= MAX_DOCUMENT_SECTIONS {
                return Err(LayoutError::ResourceLimitExceeded(format!(
                    "document exceeded {MAX_DOCUMENT_SECTIONS} sections"
                )));
            }
            sections.push(SectionStorySlice {
                spec: parse_section_spec(
                    Some(sect_pr.as_ref()),
                    mirror_margins_setting,
                    gutter_at_top_setting,
                    theme,
                    options,
                ),
                blocks: &blocks[start..=idx],
                is_trailing_empty: false,
            });
            start = idx + 1;
        }
    }
    if start < blocks.len() || sections.is_empty() || trailing_sect_pr.is_some() {
        if sections.len() >= MAX_DOCUMENT_SECTIONS {
            return Err(LayoutError::ResourceLimitExceeded(format!(
                "document exceeded {MAX_DOCUMENT_SECTIONS} sections"
            )));
        }
        let is_trailing_empty = start >= blocks.len() && !sections.is_empty();
        sections.push(SectionStorySlice {
            spec: parse_section_spec(
                trailing_sect_pr,
                mirror_margins_setting,
                gutter_at_top_setting,
                theme,
                options,
            ),
            blocks: &blocks[start..],
            is_trailing_empty,
        });
    }
    Ok(sections)
}

pub(crate) fn parse_raw_note_pr(el: &OoxmlElement) -> RawNotePr {
    let mut out = RawNotePr::default();
    for child in &el.children {
        let OoxmlNode::Element(ce) = child else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "pos" => {
                if let Some(val) = wml_attr(ce, "val") {
                    out.pos = Some(val.trim().to_owned());
                }
            }
            "numFmt" => {
                if let Some(val) = wml_attr(ce, "val") {
                    out.num_fmt = Some(NumberFormat::from_wml(val));
                }
            }
            "numStart" => {
                if let Some(val) = wml_attr(ce, "val").and_then(|s| s.trim().parse::<u32>().ok()) {
                    out.num_start = Some(val.max(1));
                }
            }
            "numRestart" => {
                if let Some(val) = wml_attr(ce, "val") {
                    out.num_restart = Some(val.trim().to_owned());
                }
            }
            _ => {}
        }
    }
    out
}

pub(crate) fn parse_section_spec(
    sect_pr: Option<&OoxmlElement>,
    mirror_margins_setting: bool,
    gutter_at_top: bool,
    theme: &ThemeCatalog,
    options: &LayoutOptions<'_>,
) -> SectionSpec {
    let def_sz = options.default_section_size.unwrap_or(PageSize::LETTER);
    let def_mar = options
        .default_section_margins
        .unwrap_or(PageMargins::STANDARD_1_INCH);

    let mut width_pt = def_sz.width.to_points().value();
    let mut height_pt = def_sz.height.to_points().value();
    let mut margin_top_signed_pt = def_mar.top.to_points().value();
    let mut margin_bottom_signed_pt = def_mar.bottom.to_points().value();
    let mut margin_left_pt = def_mar.left.to_points().value();
    let mut margin_right_pt = def_mar.right.to_points().value();
    let mut gutter_pt = 0.0;
    let mut rtl_gutter = false;
    let mut mirror_margins = mirror_margins_setting;
    let mut header_distance_pt = 36.0;
    let mut footer_distance_pt = 36.0;
    let mut title_pg = false;
    let mut no_endnote = false;
    let mut break_type = SectionBreakType::NextPage;
    let mut pg_num_start = None;
    let mut pg_num_fmt = NumberFormat::Decimal;
    let mut pg_num_chap_style = None;
    let mut pg_num_chap_sep = ChapterSep::Hyphen;
    let mut paper_src = None;
    let mut form_prot = None;
    let mut line_numbering = None;
    let mut v_align = PageVerticalAlign::Top;
    let mut cols_elem: Option<&OoxmlElement> = None;
    let mut grid_pitch_pt = None;
    let mut doc_grid_type = DocGridType::Default;
    let mut char_space_raw = None;
    let mut page_borders = None;
    let mut hf_rels: [Option<Arc<str>>; 6] = Default::default();
    let mut footnote_pr = RawNotePr::default();
    let mut endnote_pr = RawNotePr::default();
    let mut sec_bidi = false;
    let mut text_direction = TextDirection::LrTb;

    if let Some(sp) = sect_pr {
        for child in &sp.children {
            let OoxmlNode::Element(el) = child else {
                continue;
            };
            if el.namespace != XmlNamespace::Wml {
                continue;
            }
            match el.local_name.as_ref() {
                "pgSz" => parse_pg_sz(el, &mut width_pt, &mut height_pt),
                "pgMar" => {
                    if let Some(t) = attr_signed_twips_f64(el, "top") {
                        margin_top_signed_pt = t;
                    }
                    if let Some(b) = attr_signed_twips_f64(el, "bottom") {
                        margin_bottom_signed_pt = b;
                    }
                    if let Some(l) = attr_signed_twips_f64(el, "left") {
                        margin_left_pt = l.max(0.0);
                    }
                    if let Some(r) = attr_signed_twips_f64(el, "right") {
                        margin_right_pt = r.max(0.0);
                    }
                    if let Some(g) = attr_signed_twips_f64(el, "gutter") {
                        gutter_pt = g.max(0.0);
                    }
                    if let Some(h) = attr_signed_twips_f64(el, "header") {
                        header_distance_pt = h.max(0.0);
                    }
                    if let Some(f) = attr_signed_twips_f64(el, "footer") {
                        footer_distance_pt = f.max(0.0);
                    }
                }
                "rtlGutter" => rtl_gutter = wml_attr(el, "val").is_none_or(on_off_str),
                "mirrorMargins" => mirror_margins = wml_attr(el, "val").is_none_or(on_off_str),
                "titlePg" => title_pg = wml_attr(el, "val").is_none_or(on_off_str),
                "noEndnote" => no_endnote = wml_attr(el, "val").is_none_or(on_off_str),
                "bidi" => sec_bidi = wml_attr(el, "val").is_none_or(on_off_str),
                "textDirection" => {
                    if let Some(dir) = wml_attr(el, "val").and_then(TextDirection::parse_wml) {
                        text_direction = dir;
                    }
                }
                "type" => break_type = parse_break_type(wml_attr(el, "val")),
                "pgNumType" => {
                    if let Some(s) = wml_attr(el, "start").and_then(|v| v.parse::<u32>().ok()) {
                        pg_num_start = Some(s);
                    }
                    if let Some(fmt_raw) = wml_attr(el, "fmt") {
                        pg_num_fmt = NumberFormat::from_wml(fmt_raw);
                    }
                    if let Some(cs) = wml_attr(el, "chapStyle")
                        .and_then(|v| v.trim().parse::<u8>().ok())
                        .filter(|&lvl| (1..=9).contains(&lvl))
                    {
                        pg_num_chap_style = Some(cs);
                    }
                    if let Some(sep_raw) = wml_attr(el, "chapSep") {
                        pg_num_chap_sep = ChapterSep::from_wml(sep_raw);
                    }
                }
                "paperSrc" => {
                    let first = wml_attr(el, "first").and_then(|v| v.trim().parse::<u32>().ok());
                    let other = wml_attr(el, "other").and_then(|v| v.trim().parse::<u32>().ok());
                    if first.is_some() || other.is_some() {
                        paper_src = Some(PaperSourceSpec {
                            first_page_tray: first,
                            other_pages_tray: other,
                        });
                    }
                }
                "formProt" => {
                    form_prot = Some(wml_attr(el, "val").is_none_or(on_off_str));
                }
                "lnNumType" => line_numbering = Some(parse_line_numbering(el)),
                "vAlign" => {
                    v_align = match wml_attr(el, "val") {
                        Some("center") => PageVerticalAlign::Center,
                        Some("bottom") => PageVerticalAlign::Bottom,
                        Some("both") => PageVerticalAlign::Both,
                        _ => PageVerticalAlign::Top,
                    };
                }
                "cols" => cols_elem = Some(el.as_ref()),
                "docGrid" => {
                    (doc_grid_type, grid_pitch_pt, char_space_raw) = parse_doc_grid(el);
                }
                "pgBorders" => page_borders = Some(parse_page_borders(el, theme)),
                "headerReference" | "footerReference" => {
                    let is_hdr = el.local_name.as_ref() == "headerReference";
                    if let Some(rid) = r_attr(el, "id") {
                        let role = match (is_hdr, wml_attr(el, "type")) {
                            (true, Some("first")) => HeaderFooterRole::HeaderFirst,
                            (true, Some("even")) => HeaderFooterRole::HeaderEven,
                            (true, _) => HeaderFooterRole::HeaderDefault,
                            (false, Some("first")) => HeaderFooterRole::FooterFirst,
                            (false, Some("even")) => HeaderFooterRole::FooterEven,
                            (false, _) => HeaderFooterRole::FooterDefault,
                        };
                        hf_rels[role as usize] = Some(Arc::from(rid));
                    }
                }
                "footnotePr" => footnote_pr = parse_raw_note_pr(el),
                "endnotePr" => endnote_pr = parse_raw_note_pr(el),
                _ => {}
            }
        }
    }

    let top_gutter = if gutter_at_top { gutter_pt } else { 0.0 };
    let horiz_gutter = if gutter_at_top { 0.0 } else { gutter_pt };
    let margin_top_pt = margin_top_signed_pt.abs() + top_gutter;
    let margin_bottom_pt = margin_bottom_signed_pt.abs();
    let content_width = (width_pt - margin_left_pt - margin_right_pt - horiz_gutter).max(36.0);
    let (columns, has_column_sep) = parse_section_columns(cols_elem, content_width, sec_bidi);

    let mut spec = SectionSpec {
        width_pt,
        height_pt,
        margin_top_signed_pt,
        margin_bottom_signed_pt,
        margin_top_pt,
        margin_bottom_pt,
        margin_left_pt,
        margin_right_pt,
        gutter_pt,
        gutter_at_top,
        rtl_gutter,
        bidi: sec_bidi,
        mirror_margins,
        header_distance_pt,
        footer_distance_pt,
        title_pg,
        no_endnote,
        columns,
        has_column_sep,
        break_type,
        pg_num_start,
        pg_num_fmt,
        pg_num_chap_style,
        pg_num_chap_sep,
        paper_src,
        form_prot,
        line_numbering,
        v_align,
        grid_pitch_pt,
        doc_grid_type,
        char_space_raw,
        page_borders,
        hf_rels,
        footnote_pr,
        endnote_pr,
        text_direction,
    };
    apply_view_mode_section_overrides(options, sec_bidi, &mut spec);
    spec
}

pub(super) fn parse_doc_grid(el: &OoxmlElement) -> (DocGridType, Option<f64>, Option<i32>) {
    let doc_grid_type = DocGridType::from_wml(wml_attr(el, "type").unwrap_or("default"));
    let grid_pitch_pt = if matches!(
        doc_grid_type,
        DocGridType::Lines | DocGridType::LinesAndChars | DocGridType::SnapToChars
    ) {
        attr_signed_twips_f64(el, "linePitch").filter(|&p| p > 0.0)
    } else {
        None
    };
    let char_space_raw = wml_attr(el, "charSpace").and_then(parse_char_space_4096);
    (doc_grid_type, grid_pitch_pt, char_space_raw)
}

pub(super) fn parse_line_numbering(el: &OoxmlElement) -> LineNumberingSpec {
    let count_by = wml_attr(el, "countBy")
        .and_then(|v| v.trim().parse::<i32>().ok())
        .map_or(LineNumberingSpec::MIN_COUNT_BY, |v| {
            v.clamp(
                i32::from(LineNumberingSpec::MIN_COUNT_BY),
                i32::from(LineNumberingSpec::MAX_COUNT_BY),
            ) as u16
        });
    let start = wml_attr(el, "start")
        .and_then(|v| v.trim().parse::<i32>().ok())
        .map_or(LineNumberingSpec::MIN_START, |v| {
            v.clamp(
                LineNumberingSpec::MIN_START as i32,
                LineNumberingSpec::MAX_START as i32,
            ) as u32
        });
    let distance_twips = wml_attr(el, "distance")
        .and_then(crate::cascade::parse_twips_measure)
        .map(|v| v.clamp(0, LineNumberingSpec::MAX_DISTANCE_TWIPS));
    let restart = wml_attr(el, "restart")
        .and_then(LineNumberRestart::from_wml_str)
        .unwrap_or_default();
    LineNumberingSpec {
        count_by,
        start,
        distance_twips,
        restart,
    }
}

pub(super) fn apply_view_mode_section_overrides(
    options: &LayoutOptions<'_>,
    sec_bidi: bool,
    spec: &mut SectionSpec,
) {
    match options.view_mode {
        DocumentViewMode::WebLayout => {
            let fallback_w = spec
                .width_pt
                .clamp(MIN_VIEWPORT_WIDTH_PT, MAX_VIEWPORT_WIDTH_PT)
                .round() as u32;
            let q_w = quantize_viewport_width_pt(options.viewport_width_pt).unwrap_or(fallback_w);
            spec.width_pt = f64::from(q_w);
            spec.margin_left_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_right_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_top_signed_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_bottom_signed_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_top_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_bottom_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.gutter_pt = 0.0;
            spec.rtl_gutter = false;
            spec.mirror_margins = false;
            spec.header_distance_pt = 0.0;
            spec.footer_distance_pt = 0.0;
            spec.title_pg = false;
            spec.v_align = PageVerticalAlign::Top;
            spec.page_borders = None;
            spec.line_numbering = None;
            spec.hf_rels = Default::default();
            let content_w = (spec.width_pt - spec.margin_left_pt - spec.margin_right_pt).max(36.0);
            spec.columns = parse_section_columns(None, content_w, sec_bidi).0;
            spec.has_column_sep = false;
        }
        DocumentViewMode::Draft => {
            spec.margin_top_signed_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_bottom_signed_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_top_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_bottom_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.gutter_pt = 0.0;
            spec.rtl_gutter = false;
            spec.mirror_margins = false;
            spec.header_distance_pt = 0.0;
            spec.footer_distance_pt = 0.0;
            spec.title_pg = false;
            spec.v_align = PageVerticalAlign::Top;
            spec.page_borders = None;
            spec.line_numbering = None;
            spec.hf_rels = Default::default();
            let content_w = (spec.width_pt - spec.margin_left_pt - spec.margin_right_pt).max(36.0);
            spec.columns = parse_section_columns(None, content_w, sec_bidi).0;
            spec.has_column_sep = false;
        }
        DocumentViewMode::PrintLayout
        | DocumentViewMode::Outline
        | DocumentViewMode::ReadMode
        | DocumentViewMode::PrintPreview => {}
    }
}

pub(super) fn parse_pg_sz(el: &OoxmlElement, width_pt: &mut f64, height_pt: &mut f64) {
    // Microsoft Word Page Setup caps paper dimensions at 22 inches (31,680 twips = 1,584 pt).
    const MAX_WORD_PAGE_DIM_PT: f64 = 1584.0;
    if let Some(w) = attr_signed_twips_f64(el, "w") {
        *width_pt = w.clamp(72.0, MAX_WORD_PAGE_DIM_PT);
    }
    if let Some(h) = attr_signed_twips_f64(el, "h") {
        *height_pt = h.clamp(72.0, MAX_WORD_PAGE_DIM_PT);
    }
}

pub(super) fn parse_break_type(val: Option<&str>) -> SectionBreakType {
    match val {
        Some("continuous") => SectionBreakType::Continuous,
        Some("evenPage") => SectionBreakType::EvenPage,
        Some("oddPage") => SectionBreakType::OddPage,
        Some("nextColumn") => SectionBreakType::NextColumn,
        _ => SectionBreakType::NextPage,
    }
}

pub(super) fn parse_page_borders(el: &OoxmlElement, theme: &ThemeCatalog) -> PageBordersSpec {
    let offset_from = match wml_attr(el, "offsetFrom") {
        Some("text") => PageBordersOffset::Text,
        _ => PageBordersOffset::Page,
    };
    let display = match wml_attr(el, "display") {
        Some("firstPage") => PageBordersDisplay::FirstPage,
        Some("notFirstPage") => PageBordersDisplay::NotFirstPage,
        _ => PageBordersDisplay::AllPages,
    };
    let z_order = match wml_attr(el, "zOrder") {
        Some("back") => PageBordersZOrder::Back,
        _ => PageBordersZOrder::Front,
    };
    let mut spec = PageBordersSpec {
        top: None,
        left: None,
        bottom: None,
        right: None,
        offset_from,
        display,
        z_order,
    };
    for child in &el.children {
        let OoxmlNode::Element(edge_el) = child else {
            continue;
        };
        if edge_el.namespace != XmlNamespace::Wml {
            continue;
        }
        let mut parsed = parse_border_from_element(edge_el, Some(theme));
        if let Some(edge) = parsed.as_mut()
            && !is_standard_line_border(&edge.val)
        {
            // OOXML ST_Border decorative art borders specify w:sz in points (4..=31),
            // whereas standard line borders use eighths of a point.
            let art_pt = wml_attr(edge_el, "sz")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .map_or(12.0, |sz| f64::from(sz).clamp(4.0, 31.0));
            edge.width_pt = art_pt;
        }
        match edge_el.local_name.as_ref() {
            "top" => spec.top = parsed,
            "left" => spec.left = parsed,
            "bottom" => spec.bottom = parsed,
            "right" => spec.right = parsed,
            _ => {}
        }
    }
    spec
}

pub(super) fn parse_section_columns(
    cols_elem: Option<&OoxmlElement>,
    content_width: f64,
    sec_bidi: bool,
) -> (Vec<ColumnSpec>, bool) {
    let Some(el) = cols_elem else {
        return (
            vec![ColumnSpec {
                x_offset_pt: 0.0,
                width_pt: content_width,
            }],
            false,
        );
    };
    let num = wml_attr(el, "num")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_SECTION_COLUMNS);
    let space_pt = attr_signed_twips_f64(el, "space").unwrap_or(36.0).max(0.0);
    let equal_width =
        wml_attr(el, "equalWidth") != Some("0") && wml_attr(el, "equalWidth") != Some("false");
    let sep = wml_attr(el, "sep").is_some_and(on_off_str);
    let bidi = wml_attr(el, "bidi").map_or(sec_bidi, on_off_str);

    let mut cols = if !equal_width {
        parse_custom_columns(el, content_width, space_pt)
    } else {
        Vec::new()
    };
    if cols.is_empty() {
        let max_total_gap = (content_width - 18.0 * num as f64).max(0.0);
        let eff_space = if num > 1 {
            space_pt.min(max_total_gap / (num - 1) as f64)
        } else {
            0.0
        };
        let total_gap = eff_space * (num.saturating_sub(1)) as f64;
        let col_w = ((content_width - total_gap) / num as f64).clamp(18.0, content_width);
        for i in 0..num {
            cols.push(ColumnSpec {
                x_offset_pt: ((col_w + eff_space) * i as f64)
                    .clamp(0.0, (content_width - col_w).max(0.0)),
                width_pt: col_w,
            });
        }
    }
    if bidi && cols.len() > 1 {
        for c in &mut cols {
            let max_x = (content_width - c.width_pt).max(0.0);
            c.x_offset_pt = (content_width - c.x_offset_pt - c.width_pt).clamp(0.0, max_x);
        }
    }
    (cols, sep)
}

pub(super) fn parse_custom_columns(
    el: &OoxmlElement,
    content_width: f64,
    default_space: f64,
) -> Vec<ColumnSpec> {
    let mut custom = Vec::new();
    let mut x = 0.0_f64;
    for child in &el.children {
        let OoxmlNode::Element(col) = child else {
            continue;
        };
        if col.namespace == XmlNamespace::Wml && col.local_name.as_ref() == "col" {
            let remaining = (content_width - x).max(0.0);
            if remaining <= 0.0 && !custom.is_empty() {
                break;
            }
            let raw_w = attr_signed_twips_f64(col, "w")
                .unwrap_or(content_width)
                .max(18.0);
            let w = raw_w.min(remaining);
            let sp = attr_signed_twips_f64(col, "space")
                .unwrap_or(default_space)
                .max(0.0);
            let x_offset_pt = x.clamp(0.0, content_width);
            let width_pt = w.clamp(0.0, (content_width - x_offset_pt).max(0.0));
            custom.push(ColumnSpec {
                x_offset_pt,
                width_pt,
            });
            x = (x_offset_pt + width_pt + sp).min(content_width);
            if custom.len() >= MAX_SECTION_COLUMNS {
                break;
            }
        }
    }
    custom
}
