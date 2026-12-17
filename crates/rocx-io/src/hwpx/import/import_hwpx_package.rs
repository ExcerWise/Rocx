use super::*;

/// Decodes a Hancom HWPX (`.hwpx`) archive into a canonical validated [`OoxmlPackage`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::LimitExceeded`] when HWPX limits are
/// exceeded, [`IoError::InvalidInput`] / [`IoError::Hwpx`] / [`IoError::Store`] on invalid input,
/// or [`IoError::Engine`] on encrypted containers or contract violations.
pub fn import_hwpx_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    if bytes.is_empty() {
        return Err(IoError::InvalidInput(
            "HWPX input bytes are empty".to_owned(),
        ));
    }

    let archive = read_hwpx_zip_bounded(bytes, &opts.limits, &opts.cancel)?;
    let (_, header_bytes) =
        find_archive_entry(&archive, "Contents/header.xml").ok_or_else(|| {
            IoError::InvalidInput("HWPX archive is missing `Contents/header.xml`".to_owned())
        })?;
    let header = parse_hwpx_header(header_bytes, &opts.limits, &opts.cancel)?;
    let manifest_items = parse_content_hpf_items(&archive, &opts.limits)?;

    let style_id_map = build_style_id_map(&header);
    let num_id_map = build_num_id_map(&header);

    let mut ctx = HwpxImportCtx {
        archive: &archive,
        header: &header,
        manifest_items,
        limits: &opts.limits,
        cancel: &opts.cancel,
        warnings: WarningCollector::new(opts.limits.max_warnings),
        style_id_map,
        num_id_map,
        doc_rels: PartRelAlloc::default(),
        footnote_rels: PartRelAlloc::default(),
        endnote_rels: PartRelAlloc::default(),
        active_hf_rels: None,
        header_parts: Vec::new(),
        footer_parts: Vec::new(),
        part_rels: Vec::new(),
        footnotes: Vec::new(),
        endnotes: Vec::new(),
        media_files: Vec::new(),
        media_by_source: BTreeMap::new(),
        media_exts: BTreeSet::new(),
        next_img_id: 0,
        image_count: 0,
        next_bookmark_id: 0,
        has_even_hf: false,
        mirror_margins: false,
        current_part: "Contents/header.xml".to_owned(),
    };

    for skipped in &archive.skipped_spine_items {
        ctx.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("Contents/content.hpf".to_owned()),
            message: format!("omitted unsupported HWPX spine item `{skipped}`"),
        });
    }

    let mut body_inner = String::new();
    let total_sections = archive.section_paths.len();
    for (idx, sec_path) in archive.section_paths.iter().enumerate() {
        ctx.cancel.check()?;
        let is_last = idx + 1 == total_sections;
        translate_section(&mut ctx, sec_path, is_last, &mut body_inner)?;
    }

    let package_bytes = assemble_ooxml_zip(&mut ctx, &body_inner)?;
    ctx.cancel.check()?;

    let (package, store_warnings) =
        OoxmlPackage::from_bytes(&package_bytes, &opts.limits).map_err(map_store_error)?;
    package.validate_invariants().map_err(map_store_error)?;
    for w in store_warnings {
        ctx.warnings.push(w);
    }

    Ok(ImportResult {
        package,
        format: FormatId::Hwpx,
        warnings: ctx.warnings.into_warnings(),
        lossy_source: true,
    })
}

pub(super) fn find_archive_entry<'a>(
    archive: &'a HwpxRawArchive,
    target: &str,
) -> Option<(&'a str, &'a [u8])> {
    if let Some((k, v)) = archive.entries.get_key_value(target) {
        return Some((k.as_str(), v.as_slice()));
    }
    let key = part_name_key(target);
    archive
        .entries
        .iter()
        .find(|(path, _)| part_name_key(path) == key)
        .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
}

pub(super) fn parse_content_hpf_items(
    archive: &HwpxRawArchive,
    limits: &ResourceLimits,
) -> Result<BTreeMap<String, String>, IoError> {
    let mut map = BTreeMap::new();
    let Some((hpf_path, hpf_bytes)) = find_archive_entry(archive, "Contents/content.hpf") else {
        return Ok(map);
    };
    let root = read_xml_bounded(hpf_bytes, limits).map_err(map_store_error)?;
    let Ok(hpf_part) = normalize_part_name(hpf_path) else {
        return Ok(map);
    };
    for child in child_elements(&root) {
        if !is_opf_elem(child, "manifest") {
            continue;
        }
        for item in child_elements(child) {
            if !is_opf_elem(item, "item") {
                continue;
            }
            let Some(id) = opf_attr(item, "id")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(href) = opf_attr(item, "href")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let cleaned = href.split('#').next().unwrap_or(href).trim();
            if cleaned.is_empty() {
                continue;
            }
            if let Ok(resolved) = resolve_internal_target(Some(&hpf_part), cleaned) {
                map.insert(id.to_owned(), resolved.as_str().to_owned());
            } else if let Ok(root_resolved) = resolve_internal_target(None, cleaned) {
                map.insert(id.to_owned(), root_resolved.as_str().to_owned());
            }
        }
    }
    Ok(map)
}

pub(super) fn is_opf_elem(elem: &RawXmlElement, local_name: &str) -> bool {
    elem.local_name.as_ref() == local_name
        && (elem.namespace.as_str() == HWPX_OPF_NS
            || elem.namespace.as_str() == HWPX_OPF_NS_SLASH
            || elem.namespace == XmlNamespace::None)
}

pub(super) fn opf_attr<'a>(elem: &'a RawXmlElement, local_name: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|attr| {
            attr.local_name.as_ref() == local_name
                && (attr.namespace == XmlNamespace::None
                    || attr.namespace.as_str() == HWPX_OPF_NS
                    || attr.namespace.as_str() == HWPX_OPF_NS_SLASH)
        })
        .map(|attr| attr.value.as_ref())
}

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

pub(super) fn parse_i64_attr(elem: &RawXmlElement, attr: &str) -> Option<i64> {
    hwpx_attr(elem, attr).and_then(|raw| parse_i64_bytes(raw.trim().as_bytes()))
}

pub(super) fn parse_u32_attr(elem: &RawXmlElement, attr: &str) -> Option<u32> {
    hwpx_attr(elem, attr).and_then(|raw| raw.trim().parse::<u32>().ok())
}

pub(super) fn parse_bool_flag(elem: &RawXmlElement, attr: &str) -> bool {
    hwpx_attr(elem, attr).is_some_and(|raw| {
        let trimmed = raw.trim();
        trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
    })
}

// ============================================================================
// Styles & Numbering
// ============================================================================

pub(super) fn build_style_id_map(header: &HwpxHeader) -> BTreeMap<u32, String> {
    let mut map = BTreeMap::new();
    let mut used = BTreeSet::new();
    used.insert("Normal".to_owned());

    for st in header.styles.values() {
        if st.id == 0 && !st.style_type.eq_ignore_ascii_case("CHAR") {
            map.insert(st.id, "Normal".to_owned());
            continue;
        }
        let base = sanitize_style_id(st);
        let mut candidate = base.clone();
        let mut suffix = 1u32;
        while !used.insert(candidate.clone()) {
            candidate = format!("{base}_{suffix}");
            suffix = suffix.saturating_add(1);
        }
        map.insert(st.id, candidate);
    }
    map
}

pub(super) fn sanitize_style_id(st: &HwpxStyle) -> String {
    let src = if !st.eng_name.trim().is_empty() {
        st.eng_name.as_str()
    } else {
        st.name.as_str()
    };
    let cleaned: String = src
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if cleaned.is_empty() || !cleaned.as_bytes()[0].is_ascii_alphabetic() {
        format!("HwpxStyle{}", st.id)
    } else {
        cleaned
    }
}

pub(super) fn build_styles_xml(
    header: &HwpxHeader,
    style_id_map: &BTreeMap<u32, String>,
) -> Result<String, IoError> {
    let mut out = format!(r#"{XML_HEADER}<w:styles xmlns:w="{WML_NS}">"#);
    let has_default_normal = header
        .style(0)
        .is_some_and(|st| !st.style_type.eq_ignore_ascii_case("CHAR"));
    if !has_default_normal {
        out.push_str(
            r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#,
        );
    }

    for st in header.styles.values() {
        let style_id = style_id_map
            .get(&st.id)
            .cloned()
            .unwrap_or_else(|| format!("HwpxStyle{}", st.id));
        let is_char = st.style_type.eq_ignore_ascii_case("CHAR");
        let w_type = if is_char { "character" } else { "paragraph" };
        let default_attr = if !is_char && st.id == 0 {
            r#" w:default="1""#
        } else {
            ""
        };
        let esc_id = escape_xml_attr(&style_id).map_err(map_store_error)?;
        let disp_name = if !st.eng_name.trim().is_empty() {
            st.eng_name.as_str()
        } else if !st.name.trim().is_empty() {
            st.name.as_str()
        } else {
            style_id.as_str()
        };
        let esc_name = escape_xml_attr(disp_name).map_err(map_store_error)?;
        let _ = write!(
            out,
            r#"<w:style w:type="{w_type}"{default_attr} w:styleId="{esc_id}"><w:name w:val="{esc_name}"/>"#
        );

        if let Some(next_id) = style_id_map.get(&st.next_style_id_ref) {
            let esc_next = escape_xml_attr(next_id).map_err(map_store_error)?;
            let _ = write!(out, r#"<w:next w:val="{esc_next}"/>"#);
        }

        if !is_char && let Some(pp) = header.para_pr(st.para_pr_id_ref) {
            write_para_pr_inner(header, pp, None, false, None, &mut out)?;
        }
        if let Some(cp) = header.char_pr(st.char_pr_id_ref) {
            write_char_pr_xml(header, cp, &mut out)?;
        }
        out.push_str("</w:style>");
    }

    out.push_str("</w:styles>");
    Ok(out)
}

pub(super) fn build_num_id_map(header: &HwpxHeader) -> BTreeMap<(bool, u32), u32> {
    let mut map = BTreeMap::new();
    let mut next_id = 1u32;
    for &id in header.numberings.keys() {
        map.insert((false, id), next_id);
        next_id = next_id.saturating_add(1);
    }
    for &id in header.bullets.keys() {
        map.insert((true, id), next_id);
        next_id = next_id.saturating_add(1);
    }
    map
}

pub(super) fn map_hwpx_num_fmt(raw: &str) -> &'static str {
    match raw.trim().to_ascii_uppercase().as_str() {
        "GANADA" | "HANGUL_SYLLABLE" | "CIRCLED_HANGUL_SYLLABLE" => "ganada",
        "CHOSUNG" | "HANGUL_JAMO" => "chosung",
        "ROMAN_CAPITAL" => "upperRoman",
        "ROMAN_SMALL" => "lowerRoman",
        "LATIN_CAPITAL" => "upperLetter",
        "LATIN_SMALL" => "lowerLetter",
        "CIRCLED_DIGIT" | "CIRCLED_LATIN_SMALL" => "decimalEnclosedCircle",
        "HANGUL_PHONETIC" => "koreanCounting",
        "IDEOGRAPH" => "ideographDigital",
        _ => "decimal",
    }
}

pub(super) fn convert_hwpx_lvl_text(raw: &str, ilvl: u8) -> String {
    if raw.trim().is_empty() {
        return format!("%{}.", u16::from(ilvl) + 1);
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '^'
            && let Some(&next) = chars.peek()
            && next.is_ascii_digit()
            && next != '0'
        {
            out.push('%');
            out.push(next);
            chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}

pub(super) fn map_hwpx_lvl_jc(raw: &str) -> &'static str {
    match raw.trim().to_ascii_uppercase().as_str() {
        "CENTER" => "center",
        "RIGHT" => "right",
        _ => "left",
    }
}

pub(super) fn write_numbering_level(
    lvl: &HwpxNumberingLevel,
    zero_based_levels: bool,
    out: &mut String,
) -> Result<(), IoError> {
    let ilvl = if zero_based_levels {
        lvl.level.min(8)
    } else {
        lvl.level.saturating_sub(1).min(8)
    };
    let num_fmt = map_hwpx_num_fmt(&lvl.num_format);
    let txt = convert_hwpx_lvl_text(&lvl.text, ilvl);
    let esc_txt = escape_xml_attr(&txt).map_err(map_store_error)?;
    let jc = map_hwpx_lvl_jc(&lvl.align);
    let indent_left = (u32::from(ilvl) + 1) * 720;
    let _ = write!(
        out,
        r#"<w:lvl w:ilvl="{ilvl}"><w:start w:val="{}"/><w:numFmt w:val="{num_fmt}"/><w:lvlText w:val="{esc_txt}"/><w:lvlJc w:val="{jc}"/><w:pPr><w:ind w:left="{indent_left}" w:hanging="360"/></w:pPr></w:lvl>"#,
        lvl.start
    );
    Ok(())
}

pub(super) fn build_numbering_xml(
    header: &HwpxHeader,
    num_id_map: &BTreeMap<(bool, u32), u32>,
) -> Result<Option<String>, IoError> {
    if num_id_map.is_empty() {
        return Ok(None);
    }
    let mut out = format!(r#"{XML_HEADER}<w:numbering xmlns:w="{WML_NS}">"#);

    for num in header.numberings.values() {
        let Some(&ooxml_id) = num_id_map.get(&(false, num.id)) else {
            continue;
        };
        let _ = write!(out, r#"<w:abstractNum w:abstractNumId="{ooxml_id}">"#);
        let zero_based = num.levels.iter().any(|l| l.level == 0);
        if num.levels.is_empty() {
            let _ = write!(
                out,
                r#"<w:lvl w:ilvl="0"><w:start w:val="{}"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl>"#,
                num.start.max(1)
            );
        } else {
            for lvl in &num.levels {
                write_numbering_level(lvl, zero_based, &mut out)?;
            }
        }
        out.push_str("</w:abstractNum>");
    }

    for bul in header.bullets.values() {
        let Some(&ooxml_id) = num_id_map.get(&(true, bul.id)) else {
            continue;
        };
        let bullet_char = if !bul.char_text.is_empty() {
            bul.char_text.as_str()
        } else if !bul.level_text.is_empty() {
            bul.level_text.as_str()
        } else {
            "\u{2022}"
        };
        let esc_bullet = escape_xml_attr(bullet_char).map_err(map_store_error)?;
        let _ = write!(
            out,
            r#"<w:abstractNum w:abstractNumId="{ooxml_id}"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="{esc_bullet}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum>"#
        );
    }

    for &ooxml_id in num_id_map.values() {
        let _ = write!(
            out,
            r#"<w:num w:numId="{ooxml_id}"><w:abstractNumId w:val="{ooxml_id}"/></w:num>"#
        );
    }

    out.push_str("</w:numbering>");
    Ok(Some(out))
}

// ============================================================================
// Paragraph & Run Properties
// ============================================================================

pub(super) fn map_border_line_type(line_type: &str) -> Option<&'static str> {
    match line_type.trim().to_ascii_uppercase().as_str() {
        "" | "NONE" => None,
        "DASH" => Some("dashed"),
        "DOT" => Some("dotted"),
        "DASH_DOT" => Some("dotDash"),
        "DASH_DOT_DOT" => Some("dotDotDash"),
        "DOUBLE_SLIM" | "SLIM_THICK" | "THICK_SLIM" | "DOUBLE" => Some("double"),
        "TRIPLE" => Some("triple"),
        "WAVE" => Some("wave"),
        _ => Some("single"),
    }
}

pub(super) fn parse_border_width_eighths(width_mm: &str) -> u32 {
    let trimmed = width_mm.trim();
    let num_str = trimmed
        .strip_suffix("mm")
        .or_else(|| trimmed.strip_suffix("MM"))
        .unwrap_or(trimmed)
        .trim();
    let Ok(mm) = num_str.parse::<f64>() else {
        return 4;
    };
    if !mm.is_finite() || mm <= 0.0 {
        return 4;
    }
    let eighths = (mm * 22.677_165).round();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let sz = (eighths.clamp(2.0, 96.0)) as u32;
    sz
}

pub(super) fn write_border_edge(tag: &str, side: &HwpxBorderSide, out: &mut String) {
    let Some(val) = map_border_line_type(&side.line_type) else {
        return;
    };
    let sz = parse_border_width_eighths(&side.width_mm);
    let color = side.color.as_deref().unwrap_or("auto");
    let _ = write!(
        out,
        r#"<w:{tag} w:val="{val}" w:sz="{sz}" w:space="0" w:color="{color}"/>"#
    );
}

pub(super) fn border_fill_has_visible_border(bf: &HwpxBorderFill) -> bool {
    [&bf.top, &bf.left, &bf.bottom, &bf.right]
        .iter()
        .any(|s| map_border_line_type(&s.line_type).is_some())
}

pub(super) fn write_border_fill_shd(
    bf: &HwpxBorderFill,
    is_default_para_fill: bool,
    out: &mut String,
) {
    if let Some(bg) = bf.bg_color.as_deref() {
        if is_default_para_fill && bf.id == 2 && bg == "FFFFFF" {
            return;
        }
        let _ = write!(
            out,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{bg}"/>"#
        );
    }
}

pub(super) fn write_tabs_xml(tp: &HwpxTabPr, out: &mut String) {
    if tp.items.is_empty() {
        return;
    }
    out.push_str("<w:tabs>");
    for item in &tp.items {
        let val = match item.align.trim().to_ascii_uppercase().as_str() {
            "RIGHT" => "right",
            "CENTER" => "center",
            "DECIMAL" => "decimal",
            _ => "left",
        };
        let leader = match item.leader.trim().to_ascii_uppercase().as_str() {
            "DOT" => "dot",
            "DASH" => "dash",
            "SOLID" | "UNDERLINE" => "underscore",
            _ => "none",
        };
        let pos = hwpunit_to_twips(item.pos_hu);
        let _ = write!(
            out,
            r#"<w:tab w:val="{val}" w:leader="{leader}" w:pos="{pos}"/>"#
        );
    }
    out.push_str("</w:tabs>");
}

pub(super) fn write_spacing_xml(pp: &HwpxParaPr, out: &mut String) {
    let before = hwpunit_to_twips(pp.prev_spacing_hu).max(0);
    let after = hwpunit_to_twips(pp.next_spacing_hu).max(0);
    let ls_upper = pp.line_spacing_type.trim().to_ascii_uppercase();
    let line_info = match ls_upper.as_str() {
        "FIXED" if pp.line_spacing_value > 0 => {
            Some((hwpunit_to_twips(pp.line_spacing_value).max(1), "exact"))
        }
        "AT_LEAST" if pp.line_spacing_value > 0 => {
            Some((hwpunit_to_twips(pp.line_spacing_value).max(1), "atLeast"))
        }
        "PERCENT" if pp.line_spacing_value > 0 && pp.line_spacing_value != 160 => {
            let line = i32::try_from((pp.line_spacing_value.saturating_mul(240) + 50) / 100)
                .unwrap_or(384)
                .max(1);
            Some((line, "auto"))
        }
        _ => None,
    };

    if before == 0 && after == 0 && line_info.is_none() {
        return;
    }
    out.push_str("<w:spacing");
    if before > 0 {
        let _ = write!(out, r#" w:before="{before}""#);
    }
    if after > 0 {
        let _ = write!(out, r#" w:after="{after}""#);
    }
    if let Some((line, rule)) = line_info {
        let _ = write!(out, r#" w:line="{line}" w:lineRule="{rule}""#);
    }
    out.push_str("/>");
}

pub(super) fn write_ind_xml(pp: &HwpxParaPr, out: &mut String) {
    let left = hwpunit_to_twips(pp.left_margin_hu);
    let right = hwpunit_to_twips(pp.right_margin_hu);
    let indent = hwpunit_to_twips(pp.indent_hu);
    if left == 0 && right == 0 && indent == 0 {
        return;
    }
    out.push_str("<w:ind");
    if left != 0 {
        let _ = write!(out, r#" w:left="{left}""#);
    }
    if right != 0 {
        let _ = write!(out, r#" w:right="{right}""#);
    }
    if indent > 0 {
        let _ = write!(out, r#" w:firstLine="{indent}""#);
    } else if indent < 0 {
        let _ = write!(out, r#" w:hanging="{}""#, indent.saturating_neg());
    }
    out.push_str("/>");
}

pub(super) fn resolve_para_num_pr(
    pp: &HwpxParaPr,
    num_id_map: Option<&BTreeMap<(bool, u32), u32>>,
) -> Option<(u8, u32)> {
    let map = num_id_map?;
    let is_bullet = match pp.heading_type.trim().to_ascii_uppercase().as_str() {
        "BULLET" => true,
        "NUMBER" => false,
        "OUTLINE" if pp.heading_id_ref > 0 => false,
        _ => return None,
    };
    let num_id = *map.get(&(is_bullet, pp.heading_id_ref))?;
    Some((pp.heading_level.min(8), num_id))
}

pub(super) fn write_para_pr_inner(
    header: &HwpxHeader,
    pp: &HwpxParaPr,
    num_id_map: Option<&BTreeMap<(bool, u32), u32>>,
    page_break_attr: bool,
    style_val: Option<&str>,
    out: &mut String,
) -> Result<(), IoError> {
    out.push_str("<w:pPr>");
    if let Some(sid) = style_val {
        let esc = escape_xml_attr(sid).map_err(map_store_error)?;
        let _ = write!(out, r#"<w:pStyle w:val="{esc}"/>"#);
    }
    if pp.keep_with_next {
        out.push_str("<w:keepNext/>");
    }
    if pp.keep_lines {
        out.push_str("<w:keepLines/>");
    }
    if page_break_attr || pp.page_break_before {
        out.push_str("<w:pageBreakBefore/>");
    }
    if pp.widow_orphan {
        out.push_str("<w:widowControl/>");
    }
    if let Some((ilvl, num_id)) = resolve_para_num_pr(pp, num_id_map) {
        let _ = write!(
            out,
            r#"<w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{num_id}"/></w:numPr>"#
        );
    }
    if pp.border_fill_id_ref > 0
        && let Some(bf) = header.border_fill(pp.border_fill_id_ref)
    {
        if border_fill_has_visible_border(bf) {
            out.push_str("<w:pBdr>");
            write_border_edge("top", &bf.top, out);
            write_border_edge("left", &bf.left, out);
            write_border_edge("bottom", &bf.bottom, out);
            write_border_edge("right", &bf.right, out);
            out.push_str("</w:pBdr>");
        }
        write_border_fill_shd(bf, true, out);
    }
    if pp.tab_pr_id_ref > 0
        && let Some(tp) = header.tab_pr(pp.tab_pr_id_ref)
    {
        write_tabs_xml(tp, out);
    }
    write_spacing_xml(pp, out);
    write_ind_xml(pp, out);
    let jc = match pp.align.trim().to_ascii_uppercase().as_str() {
        "LEFT" => Some("left"),
        "RIGHT" => Some("right"),
        "CENTER" => Some("center"),
        "JUSTIFY" => Some("both"),
        "DISTRIBUTE" | "DISTRIBUTE_SPACE" => Some("distribute"),
        _ => None,
    };
    if let Some(jc_val) = jc {
        let _ = write!(out, r#"<w:jc w:val="{jc_val}"/>"#);
    }
    if pp.heading_type.trim().eq_ignore_ascii_case("OUTLINE") && pp.heading_level <= 8 {
        let _ = write!(out, r#"<w:outlineLvl w:val="{}"/>"#, pp.heading_level);
    }
    out.push_str("</w:pPr>");
    Ok(())
}

pub(super) fn write_ppr_for_paragraph(
    ctx: &HwpxImportCtx<'_>,
    para_pr_id: u32,
    style_id: u32,
    page_break_attr: bool,
    out: &mut String,
) -> Result<(), IoError> {
    let para_style = ctx
        .header
        .style(style_id)
        .filter(|st| !st.style_type.eq_ignore_ascii_case("CHAR"));
    let style_val = para_style
        .and_then(|_| ctx.style_id_map.get(&style_id))
        .map(String::as_str);
    let fallback_pp = HwpxParaPr::default();
    let pp = ctx
        .header
        .para_pr(para_pr_id)
        .or_else(|| para_style.and_then(|st| ctx.header.para_pr(st.para_pr_id_ref)))
        .unwrap_or(&fallback_pp);

    write_para_pr_inner(
        ctx.header,
        pp,
        Some(&ctx.num_id_map),
        page_break_attr,
        style_val,
        out,
    )
}
