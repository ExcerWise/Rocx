use super::*;

/// Decodes RTF 1.x `bytes` into a validated canonical [`ImportResult`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], [`IoError::Rtf`], or
/// [`IoError::Store`].
pub fn import_rtf_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    check_rtf_size_limit(bytes.len(), &opts.limits)?;

    let trimmed = bytes.trim_ascii_start();
    if !trimmed.starts_with(b"{\\rtf") {
        return Err(IoError::Rtf(
            "missing {\\rtf signature at start of RTF document".to_owned(),
        ));
    }

    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let ast = parse_rtf_document(trimmed, &opts.limits, &opts.cancel, &mut warnings)?;
    opts.cancel.check()?;

    let zip_bytes = build_ooxml_zip_from_ast(&ast, &mut warnings)?;
    opts.cancel.check()?;

    let (package, pkg_warnings) = match OoxmlPackage::from_bytes(&zip_bytes, &opts.limits) {
        Ok(ok) => ok,
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(msg))) => {
            return Err(IoError::LimitExceeded(msg));
        }
        Err(err) => return Err(IoError::Store(err)),
    };
    for w in pkg_warnings {
        warnings.push(w);
    }

    Ok(ImportResult {
        package,
        format: FormatId::Rtf,
        warnings: warnings.into_warnings(),
        lossy_source: true,
    })
}

/// Exports the canonical package in `ctx` into valid RTF 1.x bytes.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], or [`IoError::Rtf`].
pub fn export_document_to_rtf(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    opts.cancel.check()?;
    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let rtf_text = build_rtf_from_package(ctx.package, &opts.cancel, &mut warnings)?;
    let bytes = rtf_text.into_bytes();
    check_rtf_size_limit(bytes.len(), &opts.limits)?;

    Ok(ExportArtifact {
        bytes,
        format: FormatId::Rtf,
        warnings: warnings.into_warnings(),
        diagnostics: rocx_contracts::FidelityDiagnostics::new(),
        sidecar_media: Vec::new(),
    })
}

pub(super) fn check_rtf_size_limit(len: usize, limits: &ResourceLimits) -> Result<(), IoError> {
    let cap = MAX_RTF_BYTES
        .min(limits.max_part_bytes)
        .min(limits.max_package_bytes);
    if len > cap {
        return Err(IoError::LimitExceeded(format!(
            "RTF size {len} bytes exceeds limit {cap}"
        )));
    }
    Ok(())
}

pub(super) fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(super) fn parse_rtf_document(
    bytes: &[u8],
    limits: &ResourceLimits,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
) -> Result<RtfDocAst, IoError> {
    let mut parser = RtfParser::new(limits, cancel, warnings);
    parser.parse(bytes)?;
    Ok(parser.ast)
}

pub(super) fn inherit_child_dest(parent: DestKind) -> DestKind {
    match parent {
        DestKind::Body | DestKind::FieldResult | DestKind::Footnote => parent,
        DestKind::FieldInst
        | DestKind::FontTbl
        | DestKind::ColorTbl
        | DestKind::StyleSheet
        | DestKind::ListTable
        | DestKind::ListEntry
        | DestKind::ListLevel
        | DestKind::ListOverrideTable
        | DestKind::ListOverrideEntry
        | DestKind::ListText
        | DestKind::Info
        | DestKind::InfoField(_)
        | DestKind::Field
        | DestKind::Pict
        | DestKind::Skip
        | DestKind::FontEntry(_)
        | DestKind::StyleEntry(_) => parent,
    }
}

pub(super) fn classify_destination(
    name: &str,
    parent: DestKind,
    ignorable: bool,
    param: Option<i32>,
) -> Option<DestKind> {
    match name {
        "fldinst" => return Some(DestKind::FieldInst),
        "listtable" => return Some(DestKind::ListTable),
        "listoverridetable" => return Some(DestKind::ListOverrideTable),
        "list" if parent == DestKind::ListTable => return Some(DestKind::ListEntry),
        "listlevel" if matches!(parent, DestKind::ListEntry | DestKind::ListLevel) => {
            return Some(DestKind::ListLevel);
        }
        "listoverride" if parent == DestKind::ListOverrideTable => {
            return Some(DestKind::ListOverrideEntry);
        }
        _ => {}
    }
    if ignorable {
        return Some(DestKind::Skip);
    }
    match name {
        "fonttbl" => Some(DestKind::FontTbl),
        "colortbl" => Some(DestKind::ColorTbl),
        "stylesheet" => Some(DestKind::StyleSheet),
        "field" => Some(DestKind::Field),
        "fldrslt" => Some(DestKind::FieldResult),
        "pict" => Some(DestKind::Pict),
        "footnote" => Some(DestKind::Footnote),
        "listtext" | "pntext" => Some(DestKind::ListText),
        "info" => Some(DestKind::Info),
        "title" if parent == DestKind::Info => Some(DestKind::InfoField(InfoFieldKind::Title)),
        "author" if parent == DestKind::Info => Some(DestKind::InfoField(InfoFieldKind::Author)),
        "f" if parent == DestKind::FontTbl => Some(DestKind::FontEntry(param)),
        "s" if parent == DestKind::StyleSheet => Some(DestKind::StyleEntry(param)),
        _ if is_skipped_dest_name(name) => Some(DestKind::Skip),
        _ => None,
    }
}

pub(super) fn is_skipped_dest_name(name: &str) -> bool {
    matches!(
        name,
        "header"
            | "headerl"
            | "headerr"
            | "headerf"
            | "footer"
            | "footerl"
            | "footerr"
            | "footerf"
            | "object"
            | "objdata"
            | "shp"
            | "shptxt"
            | "shpinst"
            | "atnid"
            | "annotation"
            | "atnauthor"
            | "bkmkstart"
            | "bkmkend"
            | "xe"
            | "tc"
            | "rxe"
            | "datafield"
            | "themedata"
            | "colorschememapping"
            | "datastore"
            | "latentstyles"
            | "rsidtbl"
            | "xmlnstbl"
            | "generator"
            | "pgdsctbl"
            | "panose"
            | "falt"
            | "picprop"
            | "listpicture"
    )
}

pub(super) const fn is_allowed_xml_scalar(c: char) -> bool {
    matches!(
        c as u32,
        0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

pub(super) const fn dest_accepts_hex_chars(dest: DestKind) -> bool {
    matches!(
        dest,
        DestKind::Body
            | DestKind::FieldResult
            | DestKind::Footnote
            | DestKind::FieldInst
            | DestKind::ListText
            | DestKind::InfoField(_)
            | DestKind::FontEntry(_)
            | DestKind::StyleEntry(_)
    )
}

pub(super) fn decode_single_byte(byte: u8, cp: CodePage) -> char {
    if byte < 0x80 {
        return byte as char;
    }
    match cp {
        CodePage::Cp1252 => {
            if byte < 0xA0 {
                CP1252_HIGH[usize::from(byte - 0x80)]
            } else {
                char::from(byte)
            }
        }
        CodePage::Utf8 | CodePage::Cp949 => '\u{FFFD}',
    }
}

pub(super) fn heading_level_from_style_name(name: &str) -> Option<u8> {
    let norm = name.trim().to_ascii_lowercase();
    let rest = norm.strip_prefix("heading")?.trim();
    let lvl = rest.parse::<u8>().ok()?;
    (1..=6).contains(&lvl).then_some(lvl)
}

pub(super) fn parse_hyperlink_field_url(inst: &str) -> Option<String> {
    let trimmed = inst.trim();
    let prefix = trimmed.get(..9)?;
    if !prefix.eq_ignore_ascii_case("HYPERLINK") {
        return None;
    }
    let rest = trimmed.get(9..)?.trim_start();
    if let Some(after_quote) = rest.strip_prefix('"') {
        let end = after_quote.find('"')?;
        return after_quote.get(..end).map(str::to_owned);
    }
    rest.split_whitespace().next().map(str::to_owned)
}

pub(super) fn push_rtf_warning(
    warnings: &mut WarningCollector,
    kind: ImportWarningKind,
    part: Option<&str>,
    msg: impl Into<String>,
) {
    warnings.push(ImportWarning {
        kind,
        part: part.map(str::to_owned),
        message: msg.into(),
    });
}

pub(super) fn validate_pict_payload(
    pict: PictState,
    warnings: &mut WarningCollector,
) -> Option<(&'static str, &'static str, Vec<u8>)> {
    if pict.oversized || pict.invalid_hex {
        push_rtf_warning(
            warnings,
            ImportWarningKind::UnreadablePart,
            Some("word/media"),
            "skipped malformed or oversized RTF \\pict payload",
        );
        return None;
    }
    let raw = if !pict.bin_bytes.is_empty() {
        pict.bin_bytes
    } else {
        decode_hex_bytes(&pict.hex_digits, warnings)?
    };
    let (ext, mime) = match pict.blip {
        Some(PictBlip::Png)
            if raw.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) =>
        {
            ("png", "image/png")
        }
        Some(PictBlip::Jpeg) if raw.starts_with(&[0xFF, 0xD8, 0xFF]) => ("jpeg", "image/jpeg"),
        Some(PictBlip::Unsupported) | None => {
            push_rtf_warning(
                warnings,
                ImportWarningKind::Loss,
                Some("word/media"),
                "skipped unsupported non-PNG/JPEG RTF \\pict format",
            );
            return None;
        }
        _ => {
            push_rtf_warning(
                warnings,
                ImportWarningKind::UnreadablePart,
                Some("word/media"),
                "skipped truncated or mismatched RTF \\pict header",
            );
            return None;
        }
    };
    if decode_raster_image(&raw).is_err() {
        push_rtf_warning(
            warnings,
            ImportWarningKind::UnreadablePart,
            Some("word/media"),
            "skipped truncated or corrupted RTF \\pict image bytes",
        );
        return None;
    }
    let _ = (pict.picw_goal, pict.pich_goal);
    Some((ext, mime, raw))
}

pub(super) fn decode_hex_bytes(digits: &[u8], warnings: &mut WarningCollector) -> Option<Vec<u8>> {
    if digits.is_empty() || !digits.len().is_multiple_of(2) {
        push_rtf_warning(
            warnings,
            ImportWarningKind::UnreadablePart,
            Some("word/media"),
            "skipped empty or truncated odd-length RTF \\pict hex stream",
        );
        return None;
    }
    let mut out = Vec::with_capacity(digits.len() / 2);
    let (pairs, _) = digits.as_chunks::<2>();
    for &[b0, b1] in pairs {
        let (Some(hi), Some(lo)) = (hex_nibble(b0), hex_nibble(b1)) else {
            push_rtf_warning(
                warnings,
                ImportWarningKind::UnreadablePart,
                Some("word/media"),
                "skipped invalid hex digit in RTF \\pict stream",
            );
            return None;
        };
        out.push((hi << 4) | lo);
    }
    Some(out)
}

pub(super) fn compute_pict_emu(
    bytes: &[u8],
    picw_goal: Option<i32>,
    pich_goal: Option<i32>,
) -> (i64, i64) {
    if let (Some(wg), Some(hg)) = (picw_goal, pich_goal)
        && wg > 0
        && hg > 0
    {
        return clamp_emu(i64::from(wg) * EMU_PER_TWIP, i64::from(hg) * EMU_PER_TWIP);
    }
    if let Ok(decoded) = decode_raster_image(bytes) {
        return clamp_emu(
            i64::from(decoded.width_px.max(1)) * EMU_PER_PX_96DPI,
            i64::from(decoded.height_px.max(1)) * EMU_PER_PX_96DPI,
        );
    }
    (914_400, 914_400)
}

pub(super) fn clamp_emu(mut w: i64, mut h: i64) -> (i64, i64) {
    if w > MAX_INLINE_WIDTH_EMU || h > MAX_INLINE_HEIGHT_EMU {
        let scale =
            (MAX_INLINE_WIDTH_EMU as f64 / w as f64).min(MAX_INLINE_HEIGHT_EMU as f64 / h as f64);
        let max_w_twips = MAX_INLINE_WIDTH_EMU / EMU_PER_TWIP;
        let max_h_twips = MAX_INLINE_HEIGHT_EMU / EMU_PER_TWIP;
        let w_twips = ((w as f64 / EMU_PER_TWIP as f64) * scale)
            .round()
            .clamp(1.0, max_w_twips as f64) as i64;
        let h_twips = ((h as f64 / EMU_PER_TWIP as f64) * scale)
            .round()
            .clamp(1.0, max_h_twips as f64) as i64;
        w = w_twips * EMU_PER_TWIP;
        h = h_twips * EMU_PER_TWIP;
    }
    (w.max(1), h.max(1))
}

pub(super) fn compute_row_col_widths(cellx: &[i32], cell_count: usize) -> Vec<i32> {
    let mut widths = Vec::with_capacity(cell_count);
    let mut prev = 0i32;
    for i in 0..cell_count {
        if let Some(&x) = cellx.get(i) {
            let w = x.saturating_sub(prev).max(240);
            prev = x;
            widths.push(w);
        } else {
            widths.push(2_400);
        }
    }
    widths
}

pub(super) fn build_ooxml_zip_from_ast(
    ast: &RtfDocAst,
    _warnings: &mut WarningCollector,
) -> Result<Vec<u8>, IoError> {
    let has_footnotes = !ast.footnotes.is_empty();
    let has_core = ast.title.is_some() || ast.author.is_some();
    let first_rel_id = 4 + u32::from(has_footnotes);
    let mut ctx = OoxmlEmitCtx::new(ast, first_rel_id);

    let mut body_xml = String::new();
    for block in &ast.blocks {
        match block {
            RtfBlock::Paragraph(para) => {
                emit_ooxml_paragraph(para, &mut body_xml, &mut ctx, true)?;
            }
            RtfBlock::Table(rows) => {
                emit_ooxml_table(rows, &mut body_xml, &mut ctx)?;
            }
        }
    }
    if !matches!(ast.blocks.last(), Some(RtfBlock::Paragraph(_))) {
        body_xml.push_str("<w:p/>");
    }

    let doc_xml = build_ooxml_doc_xml(ast, &body_xml);
    let styles_xml = build_ooxml_styles_xml();
    let settings_xml = build_ooxml_settings_xml();
    let numbering_xml = build_ooxml_numbering_xml();
    let footnotes_xml = has_footnotes
        .then(|| build_ooxml_footnotes_xml(ast, &mut ctx))
        .transpose()?;
    let core_xml = has_core.then(|| build_ooxml_core_xml(ast)).transpose()?;

    let ct_xml = build_ooxml_content_types(&ctx.media_exts, has_footnotes, has_core);
    let root_rels = build_ooxml_root_rels(has_core);
    let doc_rels = build_ooxml_doc_rels(&ctx.doc_rels, has_footnotes)?;

    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct_xml.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.into_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
        ("word/numbering.xml".to_owned(), numbering_xml.into_bytes()),
    ];
    if let Some(fn_xml) = footnotes_xml {
        entries.push(("word/footnotes.xml".to_owned(), fn_xml.into_bytes()));
    }
    if let Some(c_xml) = core_xml {
        entries.push(("docProps/core.xml".to_owned(), c_xml.into_bytes()));
    }
    entries.extend(ctx.media_parts);

    let refs: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(p, b)| (p.clone(), b.as_slice()))
        .collect();
    Ok(write_zip_deterministic(&refs)?)
}

pub(super) fn emit_ooxml_paragraph(
    para: &RtfPara,
    out: &mut String,
    ctx: &mut OoxmlEmitCtx<'_>,
    allow_media_rels: bool,
) -> Result<(), IoError> {
    out.push_str("<w:p>");
    emit_ooxml_ppr(&para.props, ctx.ast, out);
    for inline in &para.inlines {
        emit_ooxml_inline(inline, out, ctx, allow_media_rels)?;
    }
    out.push_str("</w:p>");
    Ok(())
}

pub(super) fn emit_ooxml_ppr(props: &RtfParaProps, ast: &RtfDocAst, out: &mut String) {
    let mut inner = String::new();
    if let Some(lvl) = props.outline_lvl {
        let heading_num = (lvl + 1).min(6);
        let _ = write!(
            inner,
            r#"<w:pStyle w:val="Heading{heading_num}"/><w:outlineLvl w:val="{lvl}"/>"#
        );
    }
    if props.page_break_before {
        inner.push_str("<w:pageBreakBefore/>");
    }
    if let Some(num_id) = resolve_ooxml_num_id(props, ast) {
        let _ = write!(
            inner,
            r#"<w:numPr><w:ilvl w:val="{}"/><w:numId w:val="{num_id}"/></w:numPr>"#,
            props.ilvl.min(MAX_RTF_LIST_LEVEL)
        );
    }
    if props.space_before.is_some() || props.space_after.is_some() {
        inner.push_str("<w:spacing");
        if let Some(b) = props.space_before {
            let _ = write!(inner, r#" w:before="{b}""#);
        }
        if let Some(a) = props.space_after {
            let _ = write!(inner, r#" w:after="{a}""#);
        }
        inner.push_str("/>");
    }
    emit_ooxml_ind(props, &mut inner);
    if props.align != RtfAlign::Left {
        let _ = write!(inner, r#"<w:jc w:val="{}"/>"#, props.align.as_wml());
    }
    if !inner.is_empty() {
        let _ = write!(out, "<w:pPr>{inner}</w:pPr>");
    }
}

/// Emits `<w:ind>` for the non-zero RTF indents (`\li`, `\ri`, `\fi`).
///
/// Zero values equal the defaults of the generated styles, so an element
/// without attributes would carry no meaning and is omitted entirely.
/// Negative left/right indents are legal in Word and are preserved.
pub(super) fn emit_ooxml_ind(props: &RtfParaProps, out: &mut String) {
    let mut attrs = String::new();
    if let Some(l) = props.ind_left.filter(|&v| v != 0) {
        let _ = write!(attrs, r#" w:left="{l}""#);
    }
    if let Some(r) = props.ind_right.filter(|&v| v != 0) {
        let _ = write!(attrs, r#" w:right="{r}""#);
    }
    if let Some(f) = props.ind_first {
        if f > 0 {
            let _ = write!(attrs, r#" w:firstLine="{f}""#);
        } else if f < 0 {
            let _ = write!(attrs, r#" w:hanging="{}""#, f.saturating_abs());
        }
    }
    if !attrs.is_empty() {
        let _ = write!(out, "<w:ind{attrs}/>");
    }
}

pub(super) fn resolve_ooxml_num_id(props: &RtfParaProps, ast: &RtfDocAst) -> Option<u32> {
    if let Some(ls) = props.ls_id {
        let kind = ast
            .list_overrides
            .get(&ls)
            .and_then(|lid| ast.lists.get(lid))
            .copied()
            .or(props.fallback_list_kind)
            .unwrap_or(RtfListKind::Ordered);
        return Some(match kind {
            RtfListKind::Bullet => 1,
            RtfListKind::Ordered => 2,
        });
    }
    props.fallback_list_kind.map(|k| match k {
        RtfListKind::Bullet => 1,
        RtfListKind::Ordered => 2,
    })
}

pub(super) fn emit_ooxml_inline(
    inline: &RtfInline,
    out: &mut String,
    ctx: &mut OoxmlEmitCtx<'_>,
    allow_media_rels: bool,
) -> Result<(), IoError> {
    match inline {
        RtfInline::Text { text, props } => {
            let escaped = escape_xml(text)?;
            out.push_str("<w:r>");
            emit_ooxml_rpr(props, ctx.ast, out)?;
            let _ = write!(out, r#"<w:t xml:space="preserve">{escaped}</w:t></w:r>"#);
        }
        RtfInline::Tab { props } => {
            out.push_str("<w:r>");
            emit_ooxml_rpr(props, ctx.ast, out)?;
            out.push_str("<w:tab/></w:r>");
        }
        RtfInline::Break { page } => {
            if *page {
                out.push_str(r#"<w:r><w:br w:type="page"/></w:r>"#);
            } else {
                out.push_str("<w:r><w:br/></w:r>");
            }
        }
        RtfInline::FootnoteRef { id } => {
            let _ = write!(
                out,
                r#"<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="{id}"/></w:r>"#
            );
        }
        RtfInline::Hyperlink { url, inlines } => {
            if allow_media_rels {
                let rel_id = ctx.alloc_rel(REL_TYPE_HYPERLINK, url.clone(), true);
                let _ = write!(out, r#"<w:hyperlink r:id="{rel_id}">"#);
                for child in inlines {
                    emit_ooxml_inline(child, out, ctx, allow_media_rels)?;
                }
                out.push_str("</w:hyperlink>");
            } else {
                for child in inlines {
                    emit_ooxml_inline(child, out, ctx, false)?;
                }
            }
        }
        RtfInline::Image {
            ext,
            mime,
            bytes,
            cx_emu,
            cy_emu,
        } if allow_media_rels => {
            let rel_id = ctx.alloc_image(ext, mime, bytes.clone());
            let doc_pr_id = ctx.next_doc_pr_id;
            ctx.next_doc_pr_id = ctx.next_doc_pr_id.saturating_add(1);
            let _ = write!(
                out,
                r#"<w:r><w:drawing xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx_emu}" cy="{cy_emu}"/><wp:docPr id="{doc_pr_id}" name="Picture {doc_pr_id}"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="{doc_pr_id}" name="Picture {doc_pr_id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rel_id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx_emu}" cy="{cy_emu}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
            );
        }
        RtfInline::Image { .. } => {}
    }
    Ok(())
}

pub(super) fn emit_ooxml_rpr(
    props: &RtfRunProps,
    ast: &RtfDocAst,
    out: &mut String,
) -> Result<(), IoError> {
    let mut inner = String::new();
    if let Some(fidx) = props.font_idx
        && let Some(fname) = ast.fonts.get(&fidx)
    {
        let esc_f = escape_xml_attr(fname)?;
        let _ = write!(
            inner,
            r#"<w:rFonts w:ascii="{esc_f}" w:hAnsi="{esc_f}" w:cs="{esc_f}"/>"#
        );
    }
    if props.bold {
        inner.push_str("<w:b/><w:bCs/>");
    }
    if props.italic {
        inner.push_str("<w:i/><w:iCs/>");
    }
    if props.strike {
        inner.push_str("<w:strike/>");
    }
    if let Some(idx) = props.cf_idx
        && let Some(Some(hex)) = ast.colors.get(idx)
    {
        let _ = write!(inner, r#"<w:color w:val="{hex}"/>"#);
    }
    if let Some(sz) = props.fs_half_pt {
        let _ = write!(inner, r#"<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/>"#);
    }
    if props.underline {
        inner.push_str(r#"<w:u w:val="single"/>"#);
    }
    if let Some(idx) = props.highlight_idx
        && let Some(Some(hex)) = ast.colors.get(idx)
    {
        let _ = write!(
            inner,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{hex}"/>"#
        );
    }
    if let Some(va) = props.vert_align {
        let v = match va {
            RtfVertAlign::Superscript => "superscript",
            RtfVertAlign::Subscript => "subscript",
        };
        let _ = write!(inner, r#"<w:vertAlign w:val="{v}"/>"#);
    }
    if !inner.is_empty() {
        let _ = write!(out, "<w:rPr>{inner}</w:rPr>");
    }
    Ok(())
}

pub(super) fn emit_ooxml_table(
    rows: &[RtfTableRow],
    out: &mut String,
    ctx: &mut OoxmlEmitCtx<'_>,
) -> Result<(), IoError> {
    let col_widths = rows
        .iter()
        .max_by_key(|r| r.col_widths_twips.len())
        .map_or(&[][..], |r| r.col_widths_twips.as_slice());

    out.push_str(
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:left w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:right w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/></w:tblBorders></w:tblPr><w:tblGrid>"#,
    );
    for w in col_widths {
        let _ = write!(out, r#"<w:gridCol w:w="{w}"/>"#);
    }
    out.push_str("</w:tblGrid>");

    for row in rows {
        out.push_str("<w:tr>");
        if row.is_header {
            out.push_str("<w:trPr><w:tblHeader/></w:trPr>");
        }
        for (cidx, cell) in row.cells.iter().enumerate() {
            let w = row.col_widths_twips.get(cidx).copied().unwrap_or(2_400);
            let _ = write!(out, r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/>"#);
            if cell.grid_span > 1 {
                let _ = write!(out, r#"<w:gridSpan w:val="{}"/>"#, cell.grid_span);
            }
            match cell.vmerge {
                Some(RtfVMerge::Restart) => out.push_str(r#"<w:vMerge w:val="restart"/>"#),
                Some(RtfVMerge::Continue) => out.push_str("<w:vMerge/>"),
                None => {}
            }
            out.push_str("</w:tcPr>");
            for p in &cell.paragraphs {
                emit_ooxml_paragraph(p, out, ctx, true)?;
            }
            out.push_str("</w:tc>");
        }
        out.push_str("</w:tr>");
    }
    out.push_str("</w:tbl>");
    Ok(())
}

pub(super) fn build_ooxml_doc_xml(ast: &RtfDocAst, body_xml: &str) -> String {
    let pw = ast.paper_w.unwrap_or(12_240).max(1_440);
    let ph = ast.paper_h.unwrap_or(15_840).max(1_440);
    let mt = ast.marg_t.unwrap_or(1_440).max(0);
    let mr = ast.marg_r.unwrap_or(1_440).max(0);
    let mb = ast.marg_b.unwrap_or(1_440).max(0);
    let ml = ast.marg_l.unwrap_or(1_440).max(0);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="{pw}" w:h="{ph}"/><w:pgMar w:top="{mt}" w:right="{mr}" w:bottom="{mb}" w:left="{ml}" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    )
}

pub(super) fn build_ooxml_styles_xml() -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:eastAsia="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/></w:style>"#
    );
    // RTF character formatting is absolute and repeated on every run, so the
    // generated heading styles carry no `w:rPr`: inventing bold/size here
    // would render text differently from the RTF source and turn into direct
    // formatting on the next RTF round trip.
    for (lvl, before) in [
        (1u8, 240u32),
        (2, 200),
        (3, 160),
        (4, 120),
        (5, 100),
        (6, 80),
    ] {
        let ol = lvl - 1;
        let _ = write!(
            xml,
            r#"<w:style w:type="paragraph" w:styleId="Heading{lvl}"><w:name w:val="heading {lvl}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="{before}" w:after="80"/><w:outlineLvl w:val="{ol}"/></w:pPr></w:style>"#
        );
    }
    xml.push_str(
        r#"<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style></w:styles>"#,
    );
    xml
}

pub(super) fn build_ooxml_settings_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    )
}

pub(super) fn build_ooxml_numbering_xml() -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="{WML_NS}">"#
    );
    const BULLETS: [&str; 3] = ["\u{2022}", "o", "\u{25AA}"];
    xml.push_str(
        r#"<w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_RTF_LIST_LEVEL {
        let left = (u32::from(lvl) + 1) * 720;
        let glyph = BULLETS[usize::from(lvl) % BULLETS.len()];
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="{glyph}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str(
        r#"</w:abstractNum><w:abstractNum w:abstractNumId="2"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_RTF_LIST_LEVEL {
        let left = (u32::from(lvl) + 1) * 720;
        let ph = usize::from(lvl) + 1;
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%{ph}."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str(
        r#"</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num></w:numbering>"#,
    );
    xml
}

pub(super) fn build_ooxml_footnotes_xml(
    ast: &RtfDocAst,
    ctx: &mut OoxmlEmitCtx<'_>,
) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>"#
    );
    for (id, paras) in &ast.footnotes {
        let _ = write!(xml, r#"<w:footnote w:id="{id}">"#);
        for p in paras {
            emit_ooxml_paragraph(p, &mut xml, ctx, false)?;
        }
        xml.push_str("</w:footnote>");
    }
    xml.push_str("</w:footnotes>");
    Ok(xml)
}

pub(super) fn build_ooxml_core_xml(ast: &RtfDocAst) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}" xmlns:xsi="{XSI_NS}">"#
    );
    if let Some(title) = &ast.title {
        let _ = write!(xml, "<dc:title>{}</dc:title>", escape_xml(title)?);
    }
    if let Some(author) = &ast.author {
        let _ = write!(xml, "<dc:creator>{}</dc:creator>", escape_xml(author)?);
    }
    xml.push_str("</cp:coreProperties>");
    Ok(xml)
}

pub(super) fn build_ooxml_content_types(
    media_exts: &BTreeMap<String, &'static str>,
    has_footnotes: bool,
    has_core: bool,
) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/>"#
    );
    for (ext, mime) in media_exts {
        let _ = write!(xml, r#"<Default Extension="{ext}" ContentType="{mime}"/>"#);
    }
    let _ = write!(
        xml,
        r#"<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
    );
    if has_footnotes {
        let _ = write!(
            xml,
            r#"<Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>"#
        );
    }
    if has_core {
        let _ = write!(
            xml,
            r#"<Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>"#
        );
    }
    xml.push_str("</Types>");
    xml
}

pub(super) fn build_ooxml_root_rels(has_core: bool) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>"#
    );
    if has_core {
        let _ = write!(
            xml,
            r#"<Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>"#
        );
    }
    xml.push_str("</Relationships>");
    xml
}

pub(super) fn build_ooxml_doc_rels(
    dynamic: &[(String, &'static str, String, bool)],
    has_footnotes: bool,
) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#
    );
    if has_footnotes {
        let _ = write!(
            xml,
            r#"<Relationship Id="rId4" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
        );
    }
    for (id, rel_type, target, external) in dynamic {
        let esc_t = escape_xml_attr(target)?;
        let mode = if *external {
            r#" TargetMode="External""#
        } else {
            ""
        };
        let _ = write!(
            xml,
            r#"<Relationship Id="{id}" Type="{rel_type}" Target="{esc_t}"{mode}/>"#
        );
    }
    xml.push_str("</Relationships>");
    Ok(xml)
}
