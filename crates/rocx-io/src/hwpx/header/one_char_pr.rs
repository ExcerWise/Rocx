use super::*;

pub(super) fn is_hwpx_ns(ns: &XmlNamespace) -> bool {
    *ns == XmlNamespace::None || ns.as_str().starts_with(HWPML_NS_PREFIX)
}

pub(super) fn is_hwpx_elem(elem: &RawXmlElement, local_name: &str) -> bool {
    elem.local_name.as_ref() == local_name && is_hwpx_ns(&elem.namespace)
}

pub(super) fn hwpx_attr<'a>(elem: &'a RawXmlElement, local_name: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|attr| attr.local_name.as_ref() == local_name && is_hwpx_ns(&attr.namespace))
        .map(|attr| attr.value.as_ref())
}

pub(super) fn child_elements(elem: &RawXmlElement) -> impl Iterator<Item = &RawXmlElement> {
    elem.children.iter().filter_map(|node| match node {
        RawXmlNode::Element(ce) => Some(ce),
        RawXmlNode::Text(_) => None,
    })
}

pub(super) fn find_child<'a>(
    elem: &'a RawXmlElement,
    local_name: &str,
) -> Option<&'a RawXmlElement> {
    child_elements(elem).find(|ce| is_hwpx_elem(ce, local_name))
}

pub(super) fn elem_text(elem: &RawXmlElement) -> String {
    let mut out = String::new();
    for node in &elem.children {
        if let RawXmlNode::Text(text) = node {
            out.push_str(text);
        }
    }
    out
}

pub(super) fn parse_i64_attr(
    elem: &RawXmlElement,
    attr: &str,
    default: i64,
) -> Result<i64, IoError> {
    let Some(raw) = hwpx_attr(elem, attr) else {
        return Ok(default);
    };
    let trimmed = raw.trim();
    parse_i64_bytes(trimmed.as_bytes()).ok_or_else(|| {
        IoError::Hwpx(format!(
            "invalid integer `{trimmed}` for `<{}>/@{attr}`",
            elem.local_name
        ))
    })
}

pub(super) fn parse_i32_attr(
    elem: &RawXmlElement,
    attr: &str,
    default: i32,
) -> Result<i32, IoError> {
    let Some(raw) = hwpx_attr(elem, attr) else {
        return Ok(default);
    };
    let trimmed = raw.trim();
    parse_i32_bytes(trimmed.as_bytes()).ok_or_else(|| {
        IoError::Hwpx(format!(
            "invalid i32 `{trimmed}` for `<{}>/@{attr}`",
            elem.local_name
        ))
    })
}

pub(super) fn parse_u32_attr(
    elem: &RawXmlElement,
    attr: &str,
    default: u32,
) -> Result<u32, IoError> {
    let Some(raw) = hwpx_attr(elem, attr) else {
        return Ok(default);
    };
    let trimmed = raw.trim();
    trimmed.parse::<u32>().map_err(|_| {
        IoError::Hwpx(format!(
            "invalid u32 `{trimmed}` for `<{}>/@{attr}`",
            elem.local_name
        ))
    })
}

pub(super) fn require_u32_attr(elem: &RawXmlElement, attr: &str) -> Result<u32, IoError> {
    let Some(raw) = hwpx_attr(elem, attr) else {
        return Err(IoError::Hwpx(format!(
            "missing required attribute `@{attr}` on `<{}>`",
            elem.local_name
        )));
    };
    let trimmed = raw.trim();
    trimmed.parse::<u32>().map_err(|_| {
        IoError::Hwpx(format!(
            "invalid u32 `{trimmed}` for `<{}>/@{attr}`",
            elem.local_name
        ))
    })
}

pub(super) fn parse_u8_attr(elem: &RawXmlElement, attr: &str, default: u8) -> Result<u8, IoError> {
    let Some(raw) = hwpx_attr(elem, attr) else {
        return Ok(default);
    };
    let trimmed = raw.trim();
    trimmed.parse::<u8>().map_err(|_| {
        IoError::Hwpx(format!(
            "invalid u8 `{trimmed}` for `<{}>/@{attr}`",
            elem.local_name
        ))
    })
}

pub(super) fn parse_bool_attr(elem: &RawXmlElement, attr: &str, default: bool) -> bool {
    let Some(raw) = hwpx_attr(elem, attr) else {
        return default;
    };
    let trimmed = raw.trim();
    if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") {
        true
    } else if trimmed == "0" || trimmed.eq_ignore_ascii_case("false") {
        false
    } else {
        default
    }
}

pub(super) fn parse_flag_child(elem: &RawXmlElement, names: &[&str]) -> bool {
    child_elements(elem)
        .find(|ce| names.iter().any(|name| is_hwpx_elem(ce, name)))
        .is_some_and(|ce| parse_bool_attr(ce, "value", true))
}

pub(super) fn bump_resource_count(count: &mut usize) -> Result<(), IoError> {
    *count = count.saturating_add(1);
    if *count > MAX_HWPX_STYLES {
        return Err(IoError::LimitExceeded(format!(
            "HWPX header resource entries exceed MAX_HWPX_STYLES {MAX_HWPX_STYLES}"
        )));
    }
    Ok(())
}

pub(super) fn parse_fontfaces(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for face_group in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "fontface")) {
        cancel.check()?;
        let lang = hwpx_attr(face_group, "lang")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| IoError::Hwpx("`<hh:fontface>` missing `@lang`".to_owned()))?
            .to_ascii_uppercase();
        let bucket = header.font_faces.entry(lang).or_default();
        for font_elem in child_elements(face_group).filter(|ce| is_hwpx_elem(ce, "font")) {
            cancel.check()?;
            bump_resource_count(count)?;
            let id = require_u32_attr(font_elem, "id")?;
            let face = hwpx_attr(font_elem, "face").unwrap_or_default().to_owned();
            bucket.insert(id, face);
        }
    }
    Ok(())
}

pub(super) fn parse_border_side(elem: Option<&RawXmlElement>) -> HwpxBorderSide {
    let Some(side_elem) = elem else {
        return HwpxBorderSide::default();
    };
    HwpxBorderSide {
        line_type: hwpx_attr(side_elem, "type").unwrap_or("NONE").to_owned(),
        width_mm: hwpx_attr(side_elem, "width").unwrap_or("0.1 mm").to_owned(),
        color: hwpx_attr(side_elem, "color").and_then(parse_hwpx_color),
    }
}

pub(super) fn parse_one_border_fill(elem: &RawXmlElement) -> Result<HwpxBorderFill, IoError> {
    let id = require_u32_attr(elem, "id")?;
    let bg_color = find_child(elem, "fillBrush")
        .and_then(|fb| find_child(fb, "winBrush"))
        .and_then(|wb| hwpx_attr(wb, "faceColor"))
        .and_then(parse_hwpx_color);

    Ok(HwpxBorderFill {
        id,
        left: parse_border_side(find_child(elem, "leftBorder")),
        right: parse_border_side(find_child(elem, "rightBorder")),
        top: parse_border_side(find_child(elem, "topBorder")),
        bottom: parse_border_side(find_child(elem, "bottomBorder")),
        bg_color,
    })
}

pub(super) fn parse_border_fills(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for bf_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "borderFill")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let bf = parse_one_border_fill(bf_elem)?;
        header.border_fills.insert(bf.id, bf);
    }
    Ok(())
}

pub(super) fn parse_one_char_pr(elem: &RawXmlElement) -> Result<HwpxCharPr, IoError> {
    let id = require_u32_attr(elem, "id")?;
    let height_hu = parse_i64_attr(elem, "height", 1000)?;
    let text_color = hwpx_attr(elem, "textColor").and_then(parse_hwpx_color);
    let shade_color = hwpx_attr(elem, "shadeColor").and_then(parse_hwpx_color);

    let font_ref = find_child(elem, "fontRef");
    let font_ref_hangul = font_ref
        .map(|fr| parse_u32_attr(fr, "hangul", 0))
        .transpose()?
        .unwrap_or(0);
    let font_ref_latin = font_ref
        .map(|fr| parse_u32_attr(fr, "latin", 0))
        .transpose()?
        .unwrap_or(0);

    let spacing_hangul = find_child(elem, "spacing")
        .map(|sp| parse_i32_attr(sp, "hangul", 0))
        .transpose()?
        .unwrap_or(0);
    let ratio_hangul = find_child(elem, "ratio")
        .map(|rt| parse_u32_attr(rt, "hangul", 100))
        .transpose()?
        .unwrap_or(100);

    let underline = find_child(elem, "underline");
    let underline_type = underline
        .and_then(|ul| hwpx_attr(ul, "type"))
        .unwrap_or("NONE")
        .to_owned();
    let underline_color = underline
        .and_then(|ul| hwpx_attr(ul, "color"))
        .and_then(parse_hwpx_color);

    let strikeout = find_child(elem, "strikeout");
    let strikeout_shape = strikeout
        .and_then(|so| hwpx_attr(so, "shape"))
        .unwrap_or("NONE")
        .to_owned();
    let strikeout_color = strikeout
        .and_then(|so| hwpx_attr(so, "color"))
        .and_then(parse_hwpx_color);

    Ok(HwpxCharPr {
        id,
        height_hu,
        text_color,
        shade_color,
        bold: parse_flag_child(elem, &["bold"]),
        italic: parse_flag_child(elem, &["italic"]),
        underline_type,
        underline_color,
        strikeout_shape,
        strikeout_color,
        superscript: parse_flag_child(elem, &["supscript", "superscript"]),
        subscript: parse_flag_child(elem, &["subscript"]),
        font_ref_hangul,
        font_ref_latin,
        spacing_hangul,
        ratio_hangul,
    })
}

pub(super) fn parse_char_props(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for cp_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "charPr")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let cp = parse_one_char_pr(cp_elem)?;
        header.char_props.insert(cp.id, cp);
    }
    Ok(())
}

pub(super) fn parse_one_tab_pr(elem: &RawXmlElement) -> Result<HwpxTabPr, IoError> {
    let id = require_u32_attr(elem, "id")?;
    let auto_tab_left = parse_bool_attr(elem, "autoTabLeft", false);
    let auto_tab_right = parse_bool_attr(elem, "autoTabRight", false);
    let mut items = Vec::new();
    for item_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "tabItem")) {
        let pos_hu = parse_i64_attr(item_elem, "pos", 0)?;
        let align = hwpx_attr(item_elem, "type")
            .or_else(|| hwpx_attr(item_elem, "align"))
            .unwrap_or("LEFT")
            .to_owned();
        let leader = hwpx_attr(item_elem, "leader").unwrap_or("NONE").to_owned();
        items.push(HwpxTabItem {
            pos_hu,
            align,
            leader,
        });
    }
    Ok(HwpxTabPr {
        id,
        auto_tab_left,
        auto_tab_right,
        items,
    })
}

pub(super) fn parse_tab_props(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for tp_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "tabPr")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let tp = parse_one_tab_pr(tp_elem)?;
        header.tab_props.insert(tp.id, tp);
    }
    Ok(())
}

pub(super) fn parse_one_numbering(elem: &RawXmlElement) -> Result<HwpxNumbering, IoError> {
    let id = require_u32_attr(elem, "id")?;
    let start = parse_u32_attr(elem, "start", 0)?;
    let mut levels = Vec::new();
    for head_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "paraHead")) {
        levels.push(HwpxNumberingLevel {
            level: parse_u8_attr(head_elem, "level", 1)?,
            start: parse_u32_attr(head_elem, "start", 1)?,
            num_format: hwpx_attr(head_elem, "numFormat")
                .unwrap_or("DIGIT")
                .to_owned(),
            text: elem_text(head_elem),
            align: hwpx_attr(head_elem, "align").unwrap_or("LEFT").to_owned(),
        });
    }
    Ok(HwpxNumbering { id, start, levels })
}

pub(super) fn parse_numberings(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for num_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "numbering")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let num = parse_one_numbering(num_elem)?;
        header.numberings.insert(num.id, num);
    }
    Ok(())
}

pub(super) fn parse_one_bullet(elem: &RawXmlElement) -> Result<HwpxBullet, IoError> {
    let id = require_u32_attr(elem, "id")?;
    let char_text = hwpx_attr(elem, "char").unwrap_or_default().to_owned();
    let level_text = find_child(elem, "paraHead")
        .map(elem_text)
        .unwrap_or_default();
    Ok(HwpxBullet {
        id,
        char_text,
        level_text,
    })
}

pub(super) fn parse_bullets(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for bul_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "bullet")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let bul = parse_one_bullet(bul_elem)?;
        header.bullets.insert(bul.id, bul);
    }
    Ok(())
}

pub(super) fn find_switch_child<'a>(
    para_elem: &'a RawXmlElement,
    branch_name: &str,
    target_name: &str,
) -> Option<&'a RawXmlElement> {
    child_elements(para_elem)
        .filter(|ce| is_hwpx_elem(ce, "switch"))
        .flat_map(|sw| child_elements(sw).filter(|br| is_hwpx_elem(br, branch_name)))
        .find_map(|br| find_child(br, target_name))
}

pub(super) fn resolve_para_child<'a>(
    para_elem: &'a RawXmlElement,
    target_name: &str,
) -> Option<&'a RawXmlElement> {
    find_switch_child(para_elem, "default", target_name)
        .or_else(|| find_child(para_elem, target_name))
        .or_else(|| find_switch_child(para_elem, "case", target_name))
}

pub(super) fn parse_margin_value(
    margin_elem: &RawXmlElement,
    child_name: &str,
) -> Result<i64, IoError> {
    match find_child(margin_elem, child_name) {
        Some(child) => parse_i64_attr(child, "value", 0),
        None => Ok(0),
    }
}

pub(super) fn apply_para_margin(
    margin_elem: &RawXmlElement,
    pp: &mut HwpxParaPr,
) -> Result<(), IoError> {
    let indent_elem =
        find_child(margin_elem, "intent").or_else(|| find_child(margin_elem, "indent"));
    pp.indent_hu = match indent_elem {
        Some(el) => parse_i64_attr(el, "value", 0)?,
        None => 0,
    };
    pp.left_margin_hu = parse_margin_value(margin_elem, "left")?;
    pp.right_margin_hu = parse_margin_value(margin_elem, "right")?;
    pp.prev_spacing_hu = parse_margin_value(margin_elem, "prev")?;
    pp.next_spacing_hu = parse_margin_value(margin_elem, "next")?;
    Ok(())
}

pub(super) fn parse_one_para_pr(elem: &RawXmlElement) -> Result<HwpxParaPr, IoError> {
    let id = require_u32_attr(elem, "id")?;
    let tab_pr_id_ref = parse_u32_attr(elem, "tabPrIDRef", 0)?;
    let align = find_child(elem, "align")
        .and_then(|al| hwpx_attr(al, "horizontal"))
        .unwrap_or("JUSTIFY")
        .to_owned();

    let heading = find_child(elem, "heading");
    let heading_type = heading
        .and_then(|hd| hwpx_attr(hd, "type"))
        .unwrap_or("NONE")
        .to_owned();
    let heading_id_ref = heading
        .map(|hd| parse_u32_attr(hd, "idRef", 0))
        .transpose()?
        .unwrap_or(0);
    let heading_level = heading
        .map(|hd| parse_u8_attr(hd, "level", 0))
        .transpose()?
        .unwrap_or(0);

    let break_setting = find_child(elem, "breakSetting");
    let keep_with_next = break_setting.is_some_and(|bs| parse_bool_attr(bs, "keepWithNext", false));
    let keep_lines = break_setting.is_some_and(|bs| parse_bool_attr(bs, "keepLines", false));
    let page_break_before =
        break_setting.is_some_and(|bs| parse_bool_attr(bs, "pageBreakBefore", false));
    let widow_orphan = break_setting.is_some_and(|bs| parse_bool_attr(bs, "widowOrphan", false));

    let border_fill_id_ref = find_child(elem, "border")
        .map(|br| parse_u32_attr(br, "borderFillIDRef", 0))
        .transpose()?
        .unwrap_or(0);

    let mut pp = HwpxParaPr {
        id,
        align,
        tab_pr_id_ref,
        border_fill_id_ref,
        heading_type,
        heading_id_ref,
        heading_level,
        keep_with_next,
        keep_lines,
        page_break_before,
        widow_orphan,
        ..HwpxParaPr::default()
    };

    if let Some(margin_elem) = resolve_para_child(elem, "margin") {
        apply_para_margin(margin_elem, &mut pp)?;
    }
    if let Some(ls_elem) = resolve_para_child(elem, "lineSpacing") {
        pp.line_spacing_type = hwpx_attr(ls_elem, "type").unwrap_or("PERCENT").to_owned();
        pp.line_spacing_value = parse_i64_attr(ls_elem, "value", 160)?;
    }

    Ok(pp)
}

pub(super) fn parse_para_props(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for pp_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "paraPr")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let pp = parse_one_para_pr(pp_elem)?;
        header.para_props.insert(pp.id, pp);
    }
    Ok(())
}

pub(super) fn parse_one_style(elem: &RawXmlElement) -> Result<HwpxStyle, IoError> {
    Ok(HwpxStyle {
        id: require_u32_attr(elem, "id")?,
        style_type: hwpx_attr(elem, "type").unwrap_or("PARA").to_owned(),
        name: hwpx_attr(elem, "name").unwrap_or_default().to_owned(),
        eng_name: hwpx_attr(elem, "engName").unwrap_or_default().to_owned(),
        para_pr_id_ref: parse_u32_attr(elem, "paraPrIDRef", 0)?,
        char_pr_id_ref: parse_u32_attr(elem, "charPrIDRef", 0)?,
        next_style_id_ref: parse_u32_attr(elem, "nextStyleIDRef", 0)?,
    })
}

pub(super) fn parse_styles(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for st_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "style")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let st = parse_one_style(st_elem)?;
        header.styles.insert(st.id, st);
    }
    Ok(())
}

pub(super) fn parse_ref_list(
    ref_list: &RawXmlElement,
    header: &mut HwpxHeader,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    let mut count = 0usize;
    for child in child_elements(ref_list) {
        cancel.check()?;
        match child.local_name.as_ref() {
            "fontfaces" if is_hwpx_ns(&child.namespace) => {
                parse_fontfaces(child, header, &mut count, cancel)?;
            }
            "borderFills" if is_hwpx_ns(&child.namespace) => {
                parse_border_fills(child, header, &mut count, cancel)?;
            }
            "charProperties" if is_hwpx_ns(&child.namespace) => {
                parse_char_props(child, header, &mut count, cancel)?;
            }
            "tabProperties" if is_hwpx_ns(&child.namespace) => {
                parse_tab_props(child, header, &mut count, cancel)?;
            }
            "numberings" if is_hwpx_ns(&child.namespace) => {
                parse_numberings(child, header, &mut count, cancel)?;
            }
            "bullets" if is_hwpx_ns(&child.namespace) => {
                parse_bullets(child, header, &mut count, cancel)?;
            }
            "paraProperties" if is_hwpx_ns(&child.namespace) => {
                parse_para_props(child, header, &mut count, cancel)?;
            }
            "styles" if is_hwpx_ns(&child.namespace) => {
                parse_styles(child, header, &mut count, cancel)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Parses KS X 6101 `Contents/header.xml` bytes into an [`HwpxHeader`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::LimitExceeded`] when XML bounds or
/// [`MAX_HWPX_STYLES`](crate::limits::MAX_HWPX_STYLES) are exceeded, [`IoError::Hwpx`] on invalid
/// header XML structure or malformed numeric attributes, or [`IoError::Store`] on XML parse failure.
pub fn parse_hwpx_header(
    xml: &[u8],
    limits: &ResourceLimits,
    cancel: &CancellationToken,
) -> Result<HwpxHeader, IoError> {
    cancel.check()?;
    let root = read_xml_bounded(xml, limits).map_err(map_store_error)?;
    cancel.check()?;

    if !is_hwpx_elem(&root, "head") {
        return Err(IoError::Hwpx(format!(
            "expected `<hh:head>` root element in HWPX header.xml, found `<{}>`",
            root.local_name
        )));
    }

    let mut header = HwpxHeader::default();
    if let Some(ref_list) = find_child(&root, "refList") {
        parse_ref_list(ref_list, &mut header, cancel)?;
    }
    Ok(header)
}

pub(super) fn check_style_budget(total_count: usize) -> Result<(), IoError> {
    if total_count >= MAX_HWPX_STYLES {
        return Err(IoError::LimitExceeded(format!(
            "HWPX header resource count reaches MAX_HWPX_STYLES {MAX_HWPX_STYLES}"
        )));
    }
    Ok(())
}

pub(super) fn intern_into<T>(
    table: &mut BTreeMap<u32, T>,
    index: &mut HashMap<T, u32>,
    total_count: usize,
    min_id: u32,
    mut spec: T,
) -> Result<u32, IoError>
where
    T: Clone + Eq + Hash + HasHwpxId,
{
    *spec.id_mut() = 0;
    if let Some(&existing_id) = index.get(&spec) {
        return Ok(existing_id);
    }

    check_style_budget(total_count)?;
    let next_id = match table.keys().next_back() {
        Some(&max_id) => max_id
            .max(min_id.saturating_sub(1))
            .checked_add(1)
            .ok_or_else(|| IoError::Hwpx("HWPX header resource ID overflow".to_owned()))?,
        None => min_id,
    };

    index.insert(spec.clone(), next_id);
    *spec.id_mut() = next_id;
    table.insert(next_id, spec);
    Ok(next_id)
}

pub(super) fn normalize_color_opt(color: &mut Option<String>) {
    *color = color.as_deref().and_then(parse_hwpx_color);
}

pub(super) fn normalize_border_fill(spec: &mut HwpxBorderFill) {
    normalize_color_opt(&mut spec.left.color);
    normalize_color_opt(&mut spec.right.color);
    normalize_color_opt(&mut spec.top.color);
    normalize_color_opt(&mut spec.bottom.color);
    normalize_color_opt(&mut spec.bg_color);
}

pub(super) fn normalize_char_pr(spec: &mut HwpxCharPr) {
    normalize_color_opt(&mut spec.text_color);
    normalize_color_opt(&mut spec.shade_color);
    normalize_color_opt(&mut spec.underline_color);
    normalize_color_opt(&mut spec.strikeout_color);
}

pub(super) fn esc_attr(s: &str) -> Result<Cow<'_, str>, IoError> {
    escape_xml_attr(s).map_err(map_store_error)
}

pub(super) fn esc_text(s: &str) -> Result<Cow<'_, str>, IoError> {
    escape_xml(s).map_err(map_store_error)
}

pub(super) fn bool_01(val: bool) -> u8 {
    u8::from(val)
}
