use super::*;

/// Encodes the canonical OOXML package in `ctx` into Hancom HWPX (`.hwpx`) archive bytes.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cooperative cancellation, [`IoError::LimitExceeded`] when
/// section/table/image/style/size caps are exceeded, or [`IoError::Hwpx`] / [`IoError::Store`]
/// when the source package is missing `word/document.xml` or serialization fails.
pub fn export_document_to_hwpx(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    opts.cancel.check()?;
    let pkg = ctx.package;
    let doc_part = pkg.main_part_id().clone();
    let doc = pkg
        .part(&doc_part)
        .ok_or_else(|| IoError::Hwpx("missing required word/document.xml part".to_owned()))?;
    let body = find_wml_child(&doc.root, "body")
        .ok_or_else(|| IoError::Hwpx("missing `<w:body>` in word/document.xml".to_owned()))?;

    let theme = ThemeCatalog::from_package(pkg);
    let compat = CompatibilityProfile::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);

    let (footnotes_part, footnotes) = index_notes(
        pkg,
        &doc_part,
        REL_TYPE_FOOTNOTES,
        "word/footnotes.xml",
        "footnote",
    );
    let (endnotes_part, endnotes) = index_notes(
        pkg,
        &doc_part,
        REL_TYPE_ENDNOTES,
        "word/endnotes.xml",
        "endnote",
    );

    let mut export_ctx = HwpxExportCtx {
        pkg,
        doc_part: doc_part.clone(),
        theme,
        cascade,
        header: HwpxHeaderBuilder::new(),
        style_id_map: BTreeMap::new(),
        num_map: BTreeMap::new(),
        media: HwpxMediaRegistry::default(),
        footnotes,
        endnotes,
        footnotes_part,
        endnotes_part,
        mirror_margins: read_mirror_margins(pkg),
        next_para_id: 0,
        next_obj_id: 100,
        next_field_id: 0,
        next_note_num: 0,
        note_depth: 0,
        table_depth: 0,
        limits: &opts.limits,
        cancel: &opts.cancel,
        warnings: WarningCollector::new(opts.limits.max_warnings),
    };

    populate_numbering(&mut export_ctx)?;
    populate_named_styles(&mut export_ctx)?;

    let sections = split_body_sections(pkg, &doc_part, body)?;
    if sections.len() > MAX_HWPX_SECTIONS {
        return Err(IoError::LimitExceeded(format!(
            "HWPX section count {} exceeds MAX_HWPX_SECTIONS {MAX_HWPX_SECTIONS}",
            sections.len()
        )));
    }

    let mut section_xmls = Vec::with_capacity(sections.len());
    for (idx, sec) in sections.iter().enumerate() {
        export_ctx.cancel.check()?;
        let sec_xml = render_section_xml(&mut export_ctx, sec, idx)?;
        section_xmls.push((format!("Contents/section{idx}.xml"), sec_xml));
    }

    let header_xml = export_ctx
        .header
        .to_xml_with_section_count(sections.len().max(1))?;
    let hpf_xml = build_content_hpf_xml(&section_xmls, &export_ctx.media.entries)?;

    let mut entries: Vec<HwpxWriteEntry<'_>> = vec![
        HwpxWriteEntry {
            path: "version.xml",
            bytes: HWPX_VERSION_XML.as_bytes(),
            media_type: "application/xml",
        },
        HwpxWriteEntry {
            path: "META-INF/container.xml",
            bytes: HWPX_CONTAINER_XML.as_bytes(),
            media_type: "application/xml",
        },
        HwpxWriteEntry {
            path: "Contents/content.hpf",
            bytes: hpf_xml.as_bytes(),
            media_type: "application/hwpml-package+xml",
        },
        HwpxWriteEntry {
            path: "Contents/header.xml",
            bytes: header_xml.as_bytes(),
            media_type: "application/xml",
        },
    ];
    for (path, xml) in &section_xmls {
        entries.push(HwpxWriteEntry {
            path: path.as_str(),
            bytes: xml.as_bytes(),
            media_type: "application/xml",
        });
    }
    for bin in &export_ctx.media.entries {
        entries.push(HwpxWriteEntry {
            path: bin.archive_path.as_str(),
            bytes: bin.bytes.as_slice(),
            media_type: bin.mime,
        });
    }

    let bytes = write_hwpx_zip(&entries, &opts.limits, &opts.cancel)?;
    Ok(ExportArtifact {
        bytes,
        format: FormatId::Hwpx,
        warnings: export_ctx.warnings.into_warnings(),
        diagnostics: rocx_contracts::FidelityDiagnostics::new(),
        sidecar_media: Vec::new(),
    })
}

// ============================================================================
// XML & Relationship Helpers
// ============================================================================

pub(super) fn esc_text_val(s: &str) -> Result<String, IoError> {
    escape_xml(s)
        .map(|c| c.into_owned())
        .map_err(map_store_error)
}

pub(super) fn esc_attr_val(s: &str) -> Result<String, IoError> {
    escape_xml_attr(s)
        .map(|c| c.into_owned())
        .map_err(map_store_error)
}

pub(super) fn child_elements(elem: &OoxmlElement) -> impl Iterator<Item = &OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(Arc::as_ref)
}

pub(super) fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    child_elements(elem).find(|ce| ce.is_wml(local))
}

pub(super) fn collect_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &elem.children {
        if let Some(t) = child.as_text() {
            out.push_str(&t.value);
        }
    }
    out
}

pub(super) fn wml_on_off(elem: &OoxmlElement) -> bool {
    match elem.wml_attr("val").map(str::trim) {
        None => true,
        Some(v) => !matches!(v, "0" | "false" | "off"),
    }
}

pub(super) fn parse_wml_i32(elem: &OoxmlElement, attr: &str) -> Option<i32> {
    elem.wml_attr(attr)
        .and_then(|v| v.trim().parse::<i32>().ok())
}

pub(super) fn parse_wml_u32(elem: &OoxmlElement, attr: &str) -> Option<u32> {
    elem.wml_attr(attr)
        .and_then(|v| v.trim().parse::<u32>().ok())
}

pub(super) fn parse_i64_attr_any(elem: &OoxmlElement, attr: &str) -> Option<i64> {
    elem.attr(&XmlNamespace::None, attr)
        .or_else(|| elem.wml_attr(attr))
        .and_then(|v| v.trim().parse::<i64>().ok())
}

pub(super) fn find_related_part(
    pkg: &OoxmlPackage,
    owner: &PartId,
    rel_type: &str,
    fallback_path: &str,
) -> Option<PartId> {
    for rel in pkg.relationships().for_owner(Some(owner)) {
        if rel.rel_type == rel_type && rel.target_mode == TargetMode::Internal {
            if let Some(target) = &rel.resolved_target {
                return Some(target.clone());
            }
            if let Ok(target) = resolve_internal_target(Some(owner), &rel.raw_target) {
                return Some(target);
            }
        }
    }
    PartId::new(fallback_path)
        .ok()
        .filter(|p| pkg.part(p).is_some())
}

pub(super) fn resolve_rel_target(
    pkg: &OoxmlPackage,
    owner: &PartId,
    rid: &str,
) -> Option<(TargetMode, String)> {
    let rel = pkg
        .relationships()
        .for_owner(Some(owner))
        .iter()
        .find(|r| r.id == rid)?;
    Some((rel.target_mode, rel.raw_target.clone()))
}

pub(super) fn warn_loss(
    warnings: &mut WarningCollector,
    part: Option<&str>,
    message: impl Into<String>,
) {
    warn_loss_kind(warnings, part, ImportWarningKind::Loss, message);
}

pub(super) fn warn_loss_kind(
    warnings: &mut WarningCollector,
    part: Option<&str>,
    kind: ImportWarningKind,
    message: impl Into<String>,
) {
    warnings.push(ImportWarning {
        kind,
        part: part.map(str::to_owned),
        message: message.into(),
    });
}

pub(super) fn rgb_to_hex(rgb: RgbColor) -> String {
    format!("{:02X}{:02X}{:02X}", rgb.r, rgb.g, rgb.b)
}

pub(super) fn highlight_to_rgb(hl: HighlightColor) -> Option<RgbColor> {
    match hl {
        HighlightColor::None => None,
        HighlightColor::Black => Some(RgbColor::new(0x00, 0x00, 0x00)),
        HighlightColor::Blue => Some(RgbColor::new(0x00, 0x00, 0xFF)),
        HighlightColor::Cyan => Some(RgbColor::new(0x00, 0xFF, 0xFF)),
        HighlightColor::Green => Some(RgbColor::new(0x00, 0xFF, 0x00)),
        HighlightColor::Magenta => Some(RgbColor::new(0xFF, 0x00, 0xFF)),
        HighlightColor::Red => Some(RgbColor::new(0xFF, 0x00, 0x00)),
        HighlightColor::Yellow => Some(RgbColor::new(0xFF, 0xFF, 0x00)),
        HighlightColor::White => Some(RgbColor::new(0xFF, 0xFF, 0xFF)),
        HighlightColor::DarkBlue => Some(RgbColor::new(0x00, 0x00, 0x80)),
        HighlightColor::DarkCyan => Some(RgbColor::new(0x00, 0x80, 0x80)),
        HighlightColor::DarkGreen => Some(RgbColor::new(0x00, 0x80, 0x00)),
        HighlightColor::DarkMagenta => Some(RgbColor::new(0x80, 0x00, 0x80)),
        HighlightColor::DarkRed => Some(RgbColor::new(0x80, 0x00, 0x00)),
        HighlightColor::DarkYellow => Some(RgbColor::new(0x80, 0x80, 0x00)),
        HighlightColor::DarkGray => Some(RgbColor::new(0x80, 0x80, 0x80)),
        HighlightColor::LightGray => Some(RgbColor::new(0xC0, 0xC0, 0xC0)),
    }
}

pub(super) fn pt_to_hwpunit(pt: f64) -> i64 {
    if !pt.is_finite() {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation)]
    let hu = (pt * 100.0).round() as i64;
    hu
}

pub(super) fn read_mirror_margins(pkg: &OoxmlPackage) -> bool {
    let Some(sid) = settings_part_id(pkg) else {
        return false;
    };
    let Some(part) = pkg.part(&sid) else {
        return false;
    };
    find_wml_child(&part.root, "mirrorMargins").is_some_and(wml_on_off)
}

// ============================================================================
// Header Tables: Fonts, Borders, CharPr, ParaPr, Numbering, Styles
// ============================================================================

pub(super) fn intern_ea_font(header: &mut HwpxHeaderBuilder, face: &str) -> Result<u32, IoError> {
    let clean = face.trim();
    if clean.is_empty() {
        return Ok(0);
    }
    let id = header.intern_font("HANGUL", clean)?;
    for lang in ["HANJA", "JAPANESE", "OTHER", "USER"] {
        let _ = header.intern_font(lang, clean)?;
    }
    Ok(id)
}

pub(super) fn intern_latin_font(
    header: &mut HwpxHeaderBuilder,
    face: &str,
) -> Result<u32, IoError> {
    let clean = face.trim();
    if clean.is_empty() {
        return Ok(0);
    }
    let id = header.intern_font("LATIN", clean)?;
    let _ = header.intern_font("SYMBOL", clean)?;
    Ok(id)
}

pub(super) fn intern_char_pr_resolved(
    header: &mut HwpxHeaderBuilder,
    run: &ResolvedRunStyle,
) -> Result<u32, IoError> {
    let latin_face = run.font_family.as_deref().unwrap_or(DEFAULT_FONT_LATIN);
    let ea_face = run
        .font_family_east_asia
        .as_deref()
        .or(run.font_family.as_deref())
        .unwrap_or(DEFAULT_FONT_EA);
    let font_ref_hangul = intern_ea_font(header, ea_face)?;
    let font_ref_latin = intern_latin_font(header, latin_face)?;

    let height_hu = pt_to_hwpunit(f64::from(run.font_size_pt)).max(100);
    let text_color = Some(rgb_to_hex(run.color.unwrap_or(RgbColor::new(0, 0, 0))));
    let shade_color = run
        .shading_color
        .or_else(|| highlight_to_rgb(run.highlight))
        .map(rgb_to_hex);
    let underline_type = if run.underline == UnderlineStyle::None {
        "NONE"
    } else {
        "BOTTOM"
    }
    .to_owned();
    let strikeout_shape = if run.is_strike() || run.is_double_strike() {
        "SOLID"
    } else {
        "NONE"
    }
    .to_owned();

    header.intern_char_pr(HwpxCharPr {
        id: 0,
        height_hu,
        text_color,
        shade_color,
        bold: run.is_bold(),
        italic: run.is_italic(),
        underline_type,
        underline_color: run.underline_color().map(rgb_to_hex),
        strikeout_shape,
        strikeout_color: None,
        superscript: run.vertical_align == VerticalAlign::Superscript,
        subscript: run.vertical_align == VerticalAlign::Subscript,
        font_ref_hangul,
        font_ref_latin,
        spacing_hangul: 0,
        ratio_hangul: u32::from(run.horizontal_scale_pct.clamp(10, 500)),
    })
}

pub(super) fn map_resolved_border_side(edge: Option<&ResolvedBorderEdge>) -> HwpxBorderSide {
    let Some(e) = edge else {
        return HwpxBorderSide::default();
    };
    let line_type = match e.val.trim().to_ascii_lowercase().as_str() {
        "" | "none" | "nil" => return HwpxBorderSide::default(),
        "dashed" | "dash" => "DASH",
        "dotted" => "DOT",
        "dotdash" => "DASH_DOT",
        "dotdotdash" => "DASH_DOT_DOT",
        "double" => "DOUBLE_SLIM",
        "triple" => "TRIPLE",
        "wave" => "WAVE",
        _ => "SOLID",
    }
    .to_owned();
    let mm = (e.width_pt * 25.4 / 72.0).clamp(0.05, 5.0);
    let width_mm = format!("{mm:.2} mm");
    let color = Some(rgb_to_hex(e.color.unwrap_or(RgbColor::new(0, 0, 0))));
    HwpxBorderSide {
        line_type,
        width_mm,
        color,
    }
}

pub(super) fn intern_para_border_fill(
    header: &mut HwpxHeaderBuilder,
    para: &ResolvedParagraphStyle,
) -> Result<u32, IoError> {
    let left = map_resolved_border_side(para.borders.as_deref().and_then(|b| b.left.as_ref()));
    let right = map_resolved_border_side(para.borders.as_deref().and_then(|b| b.right.as_ref()));
    let top = map_resolved_border_side(para.borders.as_deref().and_then(|b| b.top.as_ref()));
    let bottom = map_resolved_border_side(para.borders.as_deref().and_then(|b| b.bottom.as_ref()));
    let bg_color = para.shading_color.map(rgb_to_hex);

    let has_border = [&left, &right, &top, &bottom]
        .iter()
        .any(|s| s.line_type != "NONE");
    if !has_border && bg_color.is_none() {
        return Ok(2);
    }
    header.intern_border_fill(HwpxBorderFill {
        id: 0,
        left,
        right,
        top,
        bottom,
        bg_color,
    })
}

pub(super) fn intern_para_tabs(
    header: &mut HwpxHeaderBuilder,
    para: &ResolvedParagraphStyle,
) -> Result<u32, IoError> {
    if para.tab_stops.is_empty() {
        return Ok(0);
    }
    let mut items = Vec::new();
    for tab in para.tab_stops.iter() {
        let align = match tab.alignment {
            TabStopAlignment::Right => "RIGHT",
            TabStopAlignment::Center => "CENTER",
            TabStopAlignment::Decimal => "DECIMAL",
            TabStopAlignment::Clear => continue,
            _ => "LEFT",
        }
        .to_owned();
        let leader = match tab.leader {
            TabStopLeader::Dot | TabStopLeader::MiddleDot => "DOT",
            TabStopLeader::Hyphen => "DASH",
            TabStopLeader::Underscore | TabStopLeader::Heavy => "SOLID",
            TabStopLeader::None => "NONE",
        }
        .to_owned();
        items.push(HwpxTabItem {
            pos_hu: pt_to_hwpunit(tab.position_pt).max(0),
            align,
            leader,
        });
    }
    if items.is_empty() {
        return Ok(0);
    }
    header.intern_tab_pr(HwpxTabPr {
        id: 0,
        auto_tab_left: false,
        auto_tab_right: false,
        items,
    })
}

pub(super) fn map_para_align(align: ParagraphAlignment) -> &'static str {
    match align {
        ParagraphAlignment::Left => "LEFT",
        ParagraphAlignment::Center => "CENTER",
        ParagraphAlignment::Right => "RIGHT",
        ParagraphAlignment::Distribute | ParagraphAlignment::ThaiDistribute => "DISTRIBUTE",
        _ => "JUSTIFY",
    }
}

pub(super) fn map_line_spacing(para: &ResolvedParagraphStyle) -> (String, i64) {
    match para.line_spacing.rule {
        LineSpacingRule::Exact => (
            "FIXED".to_owned(),
            pt_to_hwpunit(para.line_spacing.value).max(50),
        ),
        LineSpacingRule::AtLeast => (
            "AT_LEAST".to_owned(),
            pt_to_hwpunit(para.line_spacing.value).max(50),
        ),
        LineSpacingRule::Auto => {
            let pct = if para.line_spacing.value > 0.0 {
                #[allow(clippy::cast_possible_truncation)]
                let p = ((para.line_spacing.value * 100.0) / 240.0).round() as i64;
                p.clamp(50, 1_000)
            } else {
                160
            };
            ("PERCENT".to_owned(), pct)
        }
    }
}

pub(super) fn resolve_para_heading_fields(
    para: &ResolvedParagraphStyle,
    num_map: &BTreeMap<String, (bool, u32)>,
) -> (String, u32, u8) {
    if let Some(num_id) = para.num_id.as_deref()
        && num_id != "0"
        && let Some(&(is_bullet, hwpx_id)) = num_map.get(num_id)
    {
        let htype = if is_bullet { "BULLET" } else { "NUMBER" }.to_owned();
        let lvl = para.ilvl.unwrap_or(0).min(8);
        return (htype, hwpx_id, lvl);
    }
    if let Some(outline) = para.outline_level
        && outline <= 8
    {
        return ("OUTLINE".to_owned(), 0, outline);
    }
    ("NONE".to_owned(), 0, 0)
}

pub(super) fn intern_para_pr_resolved(
    header: &mut HwpxHeaderBuilder,
    num_map: &BTreeMap<String, (bool, u32)>,
    para: &ResolvedParagraphStyle,
) -> Result<u32, IoError> {
    let border_fill_id_ref = intern_para_border_fill(header, para)?;
    let tab_pr_id_ref = intern_para_tabs(header, para)?;
    let (line_spacing_type, line_spacing_value) = map_line_spacing(para);
    let (heading_type, heading_id_ref, heading_level) = resolve_para_heading_fields(para, num_map);
    let indent_hu = if para.indent_first_line_pt > 0.0 {
        pt_to_hwpunit(para.indent_first_line_pt)
    } else if para.indent_hanging_pt > 0.0 {
        -pt_to_hwpunit(para.indent_hanging_pt)
    } else {
        0
    };

    header.intern_para_pr(HwpxParaPr {
        id: 0,
        align: map_para_align(para.alignment).to_owned(),
        left_margin_hu: pt_to_hwpunit(para.indent_left_pt),
        right_margin_hu: pt_to_hwpunit(para.indent_right_pt),
        indent_hu,
        prev_spacing_hu: pt_to_hwpunit(para.space_before_pt).max(0),
        next_spacing_hu: pt_to_hwpunit(para.space_after_pt).max(0),
        line_spacing_type,
        line_spacing_value,
        border_fill_id_ref,
        tab_pr_id_ref,
        heading_type,
        heading_id_ref,
        heading_level,
        keep_with_next: para.keep_next(),
        keep_lines: para.keep_lines(),
        page_break_before: para.page_break_before(),
        widow_orphan: para.widow_control(),
    })
}

pub(super) fn map_ooxml_num_fmt_to_hwpx(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ganada" => "GANADA",
        "chosung" => "CHOSUNG",
        "upperroman" => "ROMAN_CAPITAL",
        "lowerroman" => "ROMAN_SMALL",
        "upperletter" => "LATIN_CAPITAL",
        "lowerletter" => "LATIN_SMALL",
        "decimalenclosedcircle" => "CIRCLED_DIGIT",
        "koreancounting" => "HANGUL_PHONETIC",
        "ideographdigital" => "IDEOGRAPH",
        _ => "DIGIT",
    }
}

pub(super) fn convert_ooxml_lvl_text(raw: &str, ilvl: u8) -> String {
    if raw.trim().is_empty() {
        return format!("^{}.", u16::from(ilvl) + 1);
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '%'
            && let Some(&next) = chars.peek()
            && next.is_ascii_digit()
            && next != '0'
        {
            out.push('^');
            out.push(next);
            chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}

pub(super) fn parse_raw_num_levels(container: &OoxmlElement) -> Vec<RawNumLvl> {
    let mut levels = Vec::new();
    for lvl_elem in child_elements(container).filter(|e| e.is_wml("lvl")) {
        let ilvl = parse_wml_u32(lvl_elem, "ilvl").unwrap_or(0).min(8) as u8;
        let start = find_wml_child(lvl_elem, "start")
            .and_then(|e| parse_wml_u32(e, "val"))
            .unwrap_or(1);
        let num_fmt = find_wml_child(lvl_elem, "numFmt")
            .and_then(|e| e.wml_attr("val"))
            .unwrap_or("decimal")
            .to_owned();
        let lvl_text = find_wml_child(lvl_elem, "lvlText")
            .and_then(|e| e.wml_attr("val"))
            .unwrap_or_default()
            .to_owned();
        let align = match find_wml_child(lvl_elem, "lvlJc")
            .and_then(|e| e.wml_attr("val"))
            .unwrap_or("left")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "center" => "CENTER",
            "right" => "RIGHT",
            _ => "LEFT",
        }
        .to_owned();
        levels.push(RawNumLvl {
            ilvl,
            start,
            num_fmt,
            lvl_text,
            align,
        });
    }
    levels.sort_by_key(|l| l.ilvl);
    levels
}

pub(super) fn populate_numbering(ctx: &mut HwpxExportCtx<'_>) -> Result<(), IoError> {
    let Some(num_part_id) = find_related_part(
        ctx.pkg,
        &ctx.doc_part,
        REL_TYPE_NUMBERING,
        "word/numbering.xml",
    ) else {
        return Ok(());
    };
    let Some(num_part) = ctx.pkg.part(&num_part_id) else {
        return Ok(());
    };

    let mut abstract_nums: BTreeMap<String, Vec<RawNumLvl>> = BTreeMap::new();
    let mut nums: Vec<(String, String, BTreeMap<u8, u32>)> = Vec::new();

    for child in child_elements(&num_part.root) {
        if child.is_wml("abstractNum") {
            if let Some(abs_id) = child.wml_attr("abstractNumId") {
                abstract_nums.insert(abs_id.to_owned(), parse_raw_num_levels(child));
            }
        } else if child.is_wml("num")
            && let Some(num_id) = child.wml_attr("numId")
        {
            let abs_id = find_wml_child(child, "abstractNumId")
                .and_then(|e| e.wml_attr("val"))
                .unwrap_or_default()
                .to_owned();
            let mut start_overrides = BTreeMap::new();
            for ov in child_elements(child).filter(|e| e.is_wml("lvlOverride")) {
                let ilvl = parse_wml_u32(ov, "ilvl").unwrap_or(0).min(8) as u8;
                if let Some(st) =
                    find_wml_child(ov, "startOverride").and_then(|e| parse_wml_u32(e, "val"))
                {
                    start_overrides.insert(ilvl, st);
                }
            }
            nums.push((num_id.to_owned(), abs_id, start_overrides));
        }
    }

    for (num_id, abs_id, overrides) in nums {
        ctx.cancel.check()?;
        let mut lvls = abstract_nums.get(&abs_id).cloned().unwrap_or_default();
        for lvl in &mut lvls {
            if let Some(&ov_start) = overrides.get(&lvl.ilvl) {
                lvl.start = ov_start;
            }
        }
        let is_bullet = lvls
            .first()
            .is_some_and(|l| l.num_fmt.eq_ignore_ascii_case("bullet"));
        if is_bullet {
            let bullet_char = lvls
                .first()
                .map(|l| l.lvl_text.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("\u{2022}")
                .to_owned();
            let hwpx_id = ctx.header.intern_bullet(HwpxBullet {
                id: 0,
                char_text: bullet_char.clone(),
                level_text: bullet_char,
            })?;
            ctx.num_map.insert(num_id, (true, hwpx_id));
        } else {
            let hwpx_levels: Vec<HwpxNumberingLevel> = lvls
                .iter()
                .map(|l| HwpxNumberingLevel {
                    level: l.ilvl.saturating_add(1),
                    start: l.start,
                    num_format: map_ooxml_num_fmt_to_hwpx(&l.num_fmt).to_owned(),
                    text: convert_ooxml_lvl_text(&l.lvl_text, l.ilvl),
                    align: l.align.clone(),
                })
                .collect();
            let start = lvls.first().map_or(1, |l| l.start);
            let hwpx_id = ctx.header.intern_numbering(HwpxNumbering {
                id: 0,
                start,
                levels: hwpx_levels,
            })?;
            ctx.num_map.insert(num_id, (false, hwpx_id));
        }
    }
    Ok(())
}

pub(super) fn populate_named_styles(ctx: &mut HwpxExportCtx<'_>) -> Result<(), IoError> {
    let styles = list_styles(ctx.pkg);
    for st in styles {
        ctx.cancel.check()?;
        let style_id = st.style_id;
        if style_id.eq_ignore_ascii_case("Normal")
            || st.is_default && st.kind == rocx_store::StyleKind::Paragraph
        {
            ctx.style_id_map.insert(style_id, 0);
            continue;
        }
        if st.kind == rocx_store::StyleKind::Paragraph {
            let resolved = ctx.cascade.resolve_paragraph(Some(&style_id), None, None);
            let para_pr_id_ref = intern_para_pr_resolved(&mut ctx.header, &ctx.num_map, &resolved)?;
            let char_pr_id_ref =
                intern_char_pr_resolved(&mut ctx.header, &resolved.default_run_style)?;
            let name = if st.name.trim().is_empty() {
                style_id.clone()
            } else {
                st.name
            };
            let hwpx_id = ctx.header.intern_style(HwpxStyle {
                id: 0,
                style_type: "PARA".to_owned(),
                name,
                eng_name: style_id.clone(),
                para_pr_id_ref,
                char_pr_id_ref,
                next_style_id_ref: 0,
            })?;
            ctx.style_id_map.insert(style_id, hwpx_id);
        }
    }
    Ok(())
}
