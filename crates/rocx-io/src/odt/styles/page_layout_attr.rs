use super::{
    BTreeSet, ImportWarning, MAX_STYLE_ID_BYTES, ODF_FO_NS, ODF_LOEXT_NS, ODF_STYLE_NS, OdfColor,
    OdtBorders, OdtLineSpacing, OdtMasterPage, OdtPageLayout, OdtStyleFamily, OdtTextBg,
    OdtVertAlign, RawXmlAttr, RawXmlElement, element_children, is_valid_xml_text, is_xml_ncname,
    odf_attr, odf_color_to_ooxml, odf_num_format_to_ooxml, parse_color_token, parse_odf_border,
    parse_odf_length, parse_odf_length_emu, parse_odf_length_pt, parse_odf_length_twips,
    push_style_warning, rgb_hex_to_ooxml_highlight,
};

pub(super) fn parse_page_layout(
    elem: &RawXmlElement,
    warnings: &mut Vec<ImportWarning>,
) -> Option<OdtPageLayout> {
    let name = odf_attr(elem, ODF_STYLE_NS, "name")?.trim();
    if name.is_empty() {
        return None;
    }
    let mut pl = OdtPageLayout {
        name: name.to_owned(),
        ..OdtPageLayout::default()
    };
    let mut has_hdr = false;
    let mut has_ftr = false;
    let mut hdr_h = 0i32;
    let mut ftr_h = 0i32;

    for child in element_children(elem) {
        if child.namespace.as_str() != ODF_STYLE_NS {
            continue;
        }
        match child.local_name.as_ref() {
            "page-layout-properties" => parse_page_layout_props(child, &mut pl, warnings),
            "header-style" => {
                has_hdr = true;
                hdr_h = parse_hf_style_height(child);
            }
            "footer-style" => {
                has_ftr = true;
                ftr_h = parse_hf_style_height(child);
            }
            _ => {}
        }
    }
    if has_hdr {
        pl.header_dist_twips = (pl.margin_top_twips - hdr_h)
            .max(360)
            .min(pl.margin_top_twips);
    }
    if has_ftr {
        pl.footer_dist_twips = (pl.margin_bottom_twips - ftr_h)
            .max(360)
            .min(pl.margin_bottom_twips);
    }
    Some(pl)
}

pub(super) fn parse_page_layout_props(
    elem: &RawXmlElement,
    pl: &mut OdtPageLayout,
    warnings: &mut Vec<ImportWarning>,
) {
    let mut margin_all = None;
    for attr in &elem.attributes {
        apply_page_layout_attr(attr, pl, &mut margin_all, warnings);
    }
    apply_fallback_page_margins(elem, pl, margin_all);
    if pl.width_twips > pl.height_twips {
        pl.landscape = true;
    }
    parse_page_layout_columns(elem, pl);
}

pub(super) fn apply_page_layout_attr(
    attr: &RawXmlAttr,
    pl: &mut OdtPageLayout,
    margin_all: &mut Option<i32>,
    warnings: &mut Vec<ImportWarning>,
) {
    let ns = attr.namespace.as_str();
    let local = attr.local_name.as_ref();
    let val = attr.value.as_ref();
    match (ns, local) {
        (ODF_FO_NS, "page-width") => {
            if let Some(w) = parse_odf_length_twips(val) {
                pl.width_twips = w.clamp(1_440, 31_680);
            }
        }
        (ODF_FO_NS, "page-height") => {
            if let Some(h) = parse_odf_length_twips(val) {
                pl.height_twips = h.clamp(1_440, 31_680);
            }
        }
        (ODF_STYLE_NS, "print-orientation") => {
            pl.landscape = val.trim().eq_ignore_ascii_case("landscape");
        }
        (ODF_FO_NS, "margin") => *margin_all = parse_odf_length_twips(val).map(|m| m.max(0)),
        (ODF_FO_NS, "margin-top") => {
            if let Some(m) = parse_odf_length_twips(val) {
                pl.margin_top_twips = m.clamp(0, 15_840);
            }
        }
        (ODF_FO_NS, "margin-right") => {
            if let Some(m) = parse_odf_length_twips(val) {
                pl.margin_right_twips = m.clamp(0, 15_840);
            }
        }
        (ODF_FO_NS, "margin-bottom") => {
            if let Some(m) = parse_odf_length_twips(val) {
                pl.margin_bottom_twips = m.clamp(0, 15_840);
            }
        }
        (ODF_FO_NS, "margin-left") => {
            if let Some(m) = parse_odf_length_twips(val) {
                pl.margin_left_twips = m.clamp(0, 15_840);
            }
        }
        (ODF_STYLE_NS, "num-format") => pl.page_num_fmt = odf_num_format_to_ooxml(val),
        (ODF_STYLE_NS, "first-page-number") => {
            pl.first_page_number = val.trim().parse::<u32>().ok().filter(|n| *n >= 1);
        }
        (ODF_STYLE_NS, "writing-mode") => {
            pl.bidi_rtl = parse_odf_writing_mode_rtl(val).unwrap_or(false);
        }
        (ODF_FO_NS, "background-color") => match parse_color_token(val) {
            Some(OdfColor::Rgb([r, g, b])) => {
                pl.background_color = Some(format!("{r:02X}{g:02X}{b:02X}"));
            }
            Some(OdfColor::Transparent | OdfColor::Auto) => pl.background_color = None,
            None => {
                push_style_warning(
                    warnings,
                    Some("styles.xml"),
                    format!("ignored malformed ODT page fo:background-color `{val}`"),
                );
                pl.background_color = None;
            }
        },
        _ => {
            apply_page_layout_border_attr(&mut pl.borders, ns, local, val, warnings);
        }
    }
}

pub(super) fn apply_page_layout_border_attr(
    borders: &mut OdtBorders,
    ns: &str,
    local: &str,
    val: &str,
    warnings: &mut Vec<ImportWarning>,
) {
    if ns != ODF_FO_NS {
        return;
    }
    if matches!(
        local,
        "border" | "border-top" | "border-left" | "border-bottom" | "border-right"
    ) && parse_odf_border(val).is_none()
    {
        push_style_warning(
            warnings,
            Some("styles.xml"),
            format!("ignored malformed ODT page fo:{local} `{val}`"),
        );
        return;
    }
    if matches!(
        local,
        "padding" | "padding-top" | "padding-left" | "padding-bottom" | "padding-right"
    ) && parse_odf_length_pt(val).is_none()
    {
        push_style_warning(
            warnings,
            Some("styles.xml"),
            format!("ignored malformed ODT page fo:{local} `{val}`"),
        );
        return;
    }
    apply_border_attr(borders, ns, local, val);
}

pub(super) fn apply_fallback_page_margins(
    elem: &RawXmlElement,
    pl: &mut OdtPageLayout,
    margin_all: Option<i32>,
) {
    let Some(all) = margin_all else {
        return;
    };
    if odf_attr(elem, ODF_FO_NS, "margin-top").is_none() {
        pl.margin_top_twips = all;
    }
    if odf_attr(elem, ODF_FO_NS, "margin-right").is_none() {
        pl.margin_right_twips = all;
    }
    if odf_attr(elem, ODF_FO_NS, "margin-bottom").is_none() {
        pl.margin_bottom_twips = all;
    }
    if odf_attr(elem, ODF_FO_NS, "margin-left").is_none() {
        pl.margin_left_twips = all;
    }
}

pub(super) fn parse_page_layout_columns(elem: &RawXmlElement, pl: &mut OdtPageLayout) {
    for child in element_children(elem) {
        if child.namespace.as_str() == ODF_STYLE_NS && child.local_name.as_ref() == "columns" {
            if let Some(cnt) = odf_attr(child, ODF_FO_NS, "column-count")
                .and_then(|v| v.trim().parse::<u16>().ok())
                .filter(|c| *c >= 1)
            {
                pl.col_count = cnt.min(45);
            }
            if let Some(gap) =
                odf_attr(child, ODF_FO_NS, "column-gap").and_then(parse_odf_length_twips)
            {
                pl.col_space_twips = gap.max(0);
            }
            pl.col_sep = element_children(child).any(|c| {
                c.namespace.as_str() == ODF_STYLE_NS && c.local_name.as_ref() == "column-sep"
            });
        }
    }
}

pub(super) fn parse_hf_style_height(elem: &RawXmlElement) -> i32 {
    for child in element_children(elem) {
        if child.namespace.as_str() == ODF_STYLE_NS
            && child.local_name.as_ref() == "header-footer-properties"
        {
            let min_h = odf_attr(child, ODF_FO_NS, "min-height")
                .and_then(parse_odf_length_twips)
                .unwrap_or(0)
                .max(0);
            let gap = odf_attr(child, ODF_FO_NS, "margin-bottom")
                .or_else(|| odf_attr(child, ODF_FO_NS, "margin-top"))
                .and_then(parse_odf_length_twips)
                .unwrap_or(0)
                .max(0);
            return min_h.saturating_add(gap);
        }
    }
    0
}

pub(super) fn parse_master_page(elem: &RawXmlElement) -> Option<OdtMasterPage> {
    let name = odf_attr(elem, ODF_STYLE_NS, "name")?.trim();
    if name.is_empty() {
        return None;
    }
    let page_layout_name = odf_attr(elem, ODF_STYLE_NS, "page-layout-name")
        .unwrap_or("")
        .to_owned();
    let next_style_name = odf_attr(elem, ODF_STYLE_NS, "next-style-name").map(str::to_owned);

    let mut mp = OdtMasterPage {
        name: name.to_owned(),
        page_layout_name,
        next_style_name,
        header: None,
        header_first: None,
        header_left: None,
        footer: None,
        footer_first: None,
        footer_left: None,
    };

    for child in element_children(elem) {
        let ns = child.namespace.as_str();
        if ns != ODF_STYLE_NS && ns != ODF_LOEXT_NS {
            continue;
        }
        if odf_attr(child, ODF_STYLE_NS, "display") == Some("false") {
            continue;
        }
        match child.local_name.as_ref() {
            "header" if ns == ODF_STYLE_NS => mp.header = Some(child.clone()),
            "header-first" => mp.header_first = Some(child.clone()),
            "header-left" if ns == ODF_STYLE_NS => mp.header_left = Some(child.clone()),
            "footer" if ns == ODF_STYLE_NS => mp.footer = Some(child.clone()),
            "footer-first" => mp.footer_first = Some(child.clone()),
            "footer-left" if ns == ODF_STYLE_NS => mp.footer_left = Some(child.clone()),
            _ => {}
        }
    }
    Some(mp)
}

pub(super) fn apply_border_attr(borders: &mut OdtBorders, ns: &str, local: &str, val: &str) {
    if ns != ODF_FO_NS {
        return;
    }
    match local {
        "border" => {
            if let Some(spec) = parse_odf_border(val) {
                borders.top = Some(spec.clone());
                borders.left = Some(spec.clone());
                borders.bottom = Some(spec.clone());
                borders.right = Some(spec);
            }
        }
        "border-top" => borders.top = parse_odf_border(val),
        "border-left" => borders.left = parse_odf_border(val),
        "border-bottom" => borders.bottom = parse_odf_border(val),
        "border-right" => borders.right = parse_odf_border(val),
        "padding" => {
            if let Some(pt) = parse_odf_length_pt(val).map(|p| p.round().max(0.0) as u32) {
                borders.space_top_pt.get_or_insert(pt);
                borders.space_left_pt.get_or_insert(pt);
                borders.space_bottom_pt.get_or_insert(pt);
                borders.space_right_pt.get_or_insert(pt);
            }
        }
        "padding-top" => {
            borders.space_top_pt = parse_odf_length_pt(val).map(|p| p.round().max(0.0) as u32)
        }
        "padding-left" => {
            borders.space_left_pt = parse_odf_length_pt(val).map(|p| p.round().max(0.0) as u32)
        }
        "padding-bottom" => {
            borders.space_bottom_pt = parse_odf_length_pt(val).map(|p| p.round().max(0.0) as u32)
        }
        "padding-right" => {
            borders.space_right_pt = parse_odf_length_pt(val).map(|p| p.round().max(0.0) as u32)
        }
        _ => {}
    }
}

pub(super) fn clean_font_family(raw: &str) -> String {
    let first = raw.split(',').next().unwrap_or("").trim();
    let unquoted = first.trim_matches(|c| c == '\'' || c == '"').trim();
    if is_valid_xml_text(unquoted) {
        unquoted.to_owned()
    } else {
        unquoted
            .chars()
            .filter(|&c| {
                matches!(
                    c as u32,
                    0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
                )
            })
            .collect()
    }
}

pub(super) fn parse_odf_font_weight(raw: &str) -> Option<bool> {
    let norm = raw.trim().to_ascii_lowercase();
    if norm == "bold" || norm == "bolder" {
        return Some(true);
    }
    if norm == "normal" || norm == "lighter" {
        return Some(false);
    }
    norm.parse::<u32>().ok().map(|w| w >= 600)
}

pub(super) fn parse_odf_font_style(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "italic" | "oblique" => Some(true),
        "normal" => Some(false),
        _ => None,
    }
}

pub(super) fn parse_odf_text_position(raw: &str) -> Option<OdtVertAlign> {
    let first = raw.split_whitespace().next()?.trim().to_ascii_lowercase();
    if first == "super" {
        return Some(OdtVertAlign::Superscript);
    }
    if first == "sub" {
        return Some(OdtVertAlign::Subscript);
    }
    if let Some(pct_str) = first.strip_suffix('%')
        && let Ok(pct) = pct_str.parse::<f64>()
        && pct.is_finite()
    {
        if pct.abs() < 1e-6 {
            return Some(OdtVertAlign::Baseline);
        }
        return Some(if pct > 0.0 {
            OdtVertAlign::Superscript
        } else {
            OdtVertAlign::Subscript
        });
    }
    None
}

pub(super) fn parse_odf_text_bg(raw: &str) -> Option<OdtTextBg> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("transparent") || trimmed.eq_ignore_ascii_case("none") {
        return Some(OdtTextBg::None);
    }
    if let Some(hl) = rgb_hex_to_ooxml_highlight(trimmed) {
        return Some(OdtTextBg::Highlight(hl));
    }
    odf_color_to_ooxml(trimmed)
        .filter(|c| c != "auto")
        .map(OdtTextBg::Shading)
}

pub(super) fn parse_odf_shading_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("transparent") || trimmed.eq_ignore_ascii_case("none") {
        return Some("nil".to_owned());
    }
    odf_color_to_ooxml(trimmed).filter(|c| c != "auto")
}

pub(super) fn parse_odf_keep(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "always" => Some(true),
        "auto" => Some(false),
        _ => None,
    }
}

pub(super) fn parse_odf_page_break(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "page" => Some(true),
        "auto" => Some(false),
        _ => None,
    }
}

pub(super) fn parse_odf_widow_orphan(raw: &str) -> Option<bool> {
    raw.trim().parse::<u32>().ok().map(|n| n >= 1)
}

pub(super) fn parse_odf_writing_mode_rtl(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "rl-tb" | "rl" => Some(true),
        "lr-tb" | "lr" => Some(false),
        _ => None,
    }
}

pub(super) fn build_bcp47_tag(lang: Option<&str>, country: Option<&str>) -> Option<String> {
    let l = lang
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "none")?;
    if let Some(c) = country
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "none")
    {
        Some(format!("{l}-{c}"))
    } else {
        Some(l.to_owned())
    }
}

pub(super) fn resolve_odf_line_spacing(
    line_height: Option<&str>,
    line_at_least: Option<&str>,
    line_spacing: Option<&str>,
) -> Option<OdtLineSpacing> {
    if let Some(lh) = line_height {
        let trimmed = lh.trim();
        if trimmed.eq_ignore_ascii_case("normal") {
            return Some(OdtLineSpacing::Auto(240));
        }
        if let Some(crate::odt::units::OdfLength::Percent(pct)) = parse_odf_length(trimmed)
            && pct > 0.0
        {
            let lines_240 = (pct * 2.4).round().clamp(120.0, 2400.0) as u32;
            return Some(OdtLineSpacing::Auto(lines_240));
        }
        if let Some(tw) = parse_odf_length_twips(trimmed)
            && tw > 0
        {
            return Some(OdtLineSpacing::ExactTwips(tw));
        }
    }
    if let Some(min_lh) = line_at_least
        && let Some(tw) = parse_odf_length_twips(min_lh)
        && tw > 0
    {
        return Some(OdtLineSpacing::AtLeastTwips(tw));
    }
    if let Some(extra) = line_spacing
        && let Some(tw) = parse_odf_length_twips(extra)
        && tw > 0
    {
        return Some(OdtLineSpacing::AtLeastTwips(240i32.saturating_add(tw)));
    }
    None
}

pub(super) fn parse_nonneg_emu(raw: &str) -> Option<u32> {
    parse_odf_length_emu(raw).and_then(|e| u32::try_from(e.max(0)).ok())
}

pub(super) fn well_known_ooxml_style_id(
    family: OdtStyleFamily,
    name: &str,
) -> Option<&'static str> {
    match (family, name) {
        (OdtStyleFamily::Paragraph, "Standard") => Some("Normal"),
        (OdtStyleFamily::Paragraph, "Text_20_body" | "Text body") => Some("BodyText"),
        (OdtStyleFamily::Paragraph, "Heading_20_1" | "Heading 1") => Some("Heading1"),
        (OdtStyleFamily::Paragraph, "Heading_20_2" | "Heading 2") => Some("Heading2"),
        (OdtStyleFamily::Paragraph, "Heading_20_3" | "Heading 3") => Some("Heading3"),
        (OdtStyleFamily::Paragraph, "Heading_20_4" | "Heading 4") => Some("Heading4"),
        (OdtStyleFamily::Paragraph, "Heading_20_5" | "Heading 5") => Some("Heading5"),
        (OdtStyleFamily::Paragraph, "Heading_20_6" | "Heading 6") => Some("Heading6"),
        (OdtStyleFamily::Paragraph, "Heading_20_7" | "Heading 7") => Some("Heading7"),
        (OdtStyleFamily::Paragraph, "Heading_20_8" | "Heading 8") => Some("Heading8"),
        (OdtStyleFamily::Paragraph, "Heading_20_9" | "Heading 9") => Some("Heading9"),
        (OdtStyleFamily::Paragraph, "Title") => Some("Title"),
        (OdtStyleFamily::Paragraph, "Subtitle") => Some("Subtitle"),
        (OdtStyleFamily::Paragraph, "Quotations") => Some("Quote"),
        (OdtStyleFamily::Paragraph, "Preformatted_20_Text" | "Preformatted Text") => {
            Some("CodeBlock")
        }
        (OdtStyleFamily::Paragraph, "Footnote") => Some("FootnoteText"),
        (OdtStyleFamily::Paragraph, "Endnote") => Some("EndnoteText"),
        (OdtStyleFamily::Paragraph, "Header") => Some("Header"),
        (OdtStyleFamily::Paragraph, "Footer") => Some("Footer"),
        (OdtStyleFamily::Text, "Internet_20_link") => Some("Hyperlink"),
        (OdtStyleFamily::Text, "Footnote_20_Symbol" | "Footnote_20_anchor") => {
            Some("FootnoteReference")
        }
        (OdtStyleFamily::Text, "Endnote_20_Symbol" | "Endnote_20_anchor") => {
            Some("EndnoteReference")
        }
        _ => None,
    }
}

pub(super) fn canonical_ooxml_display_name(style_id: &str, raw_display: &str) -> String {
    if let Some(level) = heading_level_from_style_id(style_id) {
        return format!("heading {level}");
    }
    match style_id {
        "Normal" => "Normal".to_owned(),
        "BodyText" => "Body Text".to_owned(),
        "Quote" => "Quote".to_owned(),
        "CodeBlock" => "CodeBlock".to_owned(),
        "FootnoteText" => "footnote text".to_owned(),
        "EndnoteText" => "endnote text".to_owned(),
        "FootnoteReference" => "footnote reference".to_owned(),
        "EndnoteReference" => "endnote reference".to_owned(),
        "Hyperlink" => "Hyperlink".to_owned(),
        _ => raw_display.replace("_20_", " "),
    }
}

pub(super) fn heading_level_from_style_id(style_id: &str) -> Option<u8> {
    let suffix = style_id.strip_prefix("Heading")?;
    let lvl = suffix.parse::<u8>().ok()?;
    (1..=9).contains(&lvl).then_some(lvl)
}

/// Sanitizes an ODF style name into a valid XML `NCName` / OOXML `w:styleId`.
#[must_use]
pub fn sanitize_ooxml_style_id(raw: &str) -> String {
    let decoded = raw.replace("_20_", "_");
    let mut out = String::with_capacity(decoded.len().min(MAX_STYLE_ID_BYTES));
    for ch in decoded.chars() {
        if out.len() >= MAX_STYLE_ID_BYTES {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        return "Style".to_owned();
    }
    let needs_prefix = out
        .chars()
        .next()
        .is_none_or(|c| !(c.is_ascii_alphabetic() || c == '_'));
    let candidate = if needs_prefix {
        format!("S_{out}")
    } else {
        out
    };
    if is_xml_ncname(&candidate) {
        candidate
    } else {
        "Style".to_owned()
    }
}

pub(super) fn deduplicate_style_id(base: &str, used: &mut BTreeSet<String>) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    for n in 2u32..100_000 {
        let candidate = format!("{base}_{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    format!("{base}_overflow")
}
