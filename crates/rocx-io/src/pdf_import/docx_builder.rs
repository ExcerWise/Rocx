//! Canonical OOXML `.docx` package assembly from reconstructed PDF document blocks.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;

use rocx_contracts::{EngineError, ImportWarning, ImportWarningKind, ResourceLimits};
use rocx_paint_ir::Rgba8;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, PIC_NS, REL_TYPE_IMAGE,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, StoreError, WML_NS,
    WP_NS, WarningCollector, escape_xml, escape_xml_attr, is_valid_xml_text,
    write_zip_deterministic,
};

use crate::pdf_import::structure::{
    DocBlock, DocImage, DocParagraph, DocRun, DocTable, DocTableVMerge, StructuredDocument,
};
use crate::{FormatId, ImportOptions, ImportResult, IoError};

const EMU_PER_PT: f64 = 12_700.0;
const MAX_INLINE_WIDTH_EMU: i64 = 5_943_600;
const MAX_INLINE_HEIGHT_EMU: i64 = 8_229_600;
const TWIPS_PER_PT: f64 = 20.0;

struct DocxBuildState<'a> {
    limits: &'a ResourceLimits,
    warnings: WarningCollector,
    body_xml: String,
    media: Vec<(String, Vec<u8>)>,
    image_rels: Vec<(String, String)>,
    total_media_bytes: usize,
    emitted_chars: usize,
    next_rel_id: u32,
    next_doc_pr_id: u32,
}

impl<'a> DocxBuildState<'a> {
    fn new(opts: &'a ImportOptions, initial_warnings: &[ImportWarning]) -> Self {
        let mut warnings = WarningCollector::new(opts.limits.max_warnings);
        for warning in initial_warnings {
            warnings.push(warning.clone());
        }
        Self {
            limits: &opts.limits,
            warnings,
            body_xml: String::new(),
            media: Vec::new(),
            image_rels: Vec::new(),
            total_media_bytes: 0,
            emitted_chars: 0,
            // rId1 = styles.xml, rId2 = settings.xml
            next_rel_id: 3,
            next_doc_pr_id: 1,
        }
    }

    fn count_chars(&mut self, text: &str) -> Result<(), IoError> {
        self.emitted_chars = self.emitted_chars.saturating_add(text.chars().count());
        if self.emitted_chars > self.limits.max_text_chars {
            return Err(IoError::LimitExceeded(format!(
                "imported PDF character count {} exceeds max_text_chars {}",
                self.emitted_chars, self.limits.max_text_chars
            )));
        }
        Ok(())
    }

    fn sanitize_text<'s>(&mut self, raw: &'s str) -> Cow<'s, str> {
        let (clean, repaired) = sanitize_xml_10_text(raw);
        if repaired {
            self.warnings.push(ImportWarning {
                kind: ImportWarningKind::Repair,
                part: Some("word/document.xml".to_owned()),
                message: "replaced invalid XML 1.0 control characters in PDF text".to_owned(),
            });
        }
        clean
    }

    fn append_paragraph(&mut self, para: &DocParagraph) -> Result<(), IoError> {
        let mut out = String::new();
        self.append_paragraph_into(para, &mut out, false)?;
        self.body_xml.push_str(&out);
        Ok(())
    }

    fn append_paragraph_into(
        &mut self,
        para: &DocParagraph,
        out: &mut String,
        in_table: bool,
    ) -> Result<(), IoError> {
        let mut ppr = String::new();
        if let Some(level) = para.heading_level {
            let clamped = level.clamp(1, 6);
            let _ = write!(ppr, r#"<w:pStyle w:val="Heading{clamped}"/>"#);
        }
        if para.runs.iter().any(|r| r.text.contains('-')) {
            ppr.push_str("<w:suppressAutoHyphens/>");
        }
        // A terminal hyphen followed by another paragraph must remain
        // distinguishable from a wrapped compound on PDF extraction.
        if let Some(last) = para.runs.last().filter(|r| r.text.ends_with('-')) {
            let after = ((1.6 * last.font_size_pt).max(para.space_after_pt) * TWIPS_PER_PT)
                .round().clamp(0.0, 480.0) as u32;
            let _ = write!(ppr, r#"<w:spacing w:after="{after}"/>"#);
        } else if in_table {
            // Inheriting Normal's extra paragraph spacing can split a single
            // reconstructed row across pages and reorder text across cells.
            ppr.push_str(r#"<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>"#);
        } else if para.heading_level.is_none() && para.space_after_pt > 0.0 {
            let after_twips = (para.space_after_pt * TWIPS_PER_PT)
                .round()
                .clamp(0.0, 480.0) as u32;
            let _ = write!(ppr, r#"<w:spacing w:after="{after_twips}"/>"#);
        }
        if para.indent_left_pt > 1.0 {
            let left_twips = (para.indent_left_pt * TWIPS_PER_PT)
                .round()
                .clamp(0.0, 10_800.0) as u32;
            let _ = write!(ppr, r#"<w:ind w:left="{left_twips}"/>"#);
        }
        if let Some(align) = para.align {
            let _ = write!(ppr, r#"<w:jc w:val="{align}"/>"#);
        }

        let mut runs_xml = String::new();
        for run in &para.runs {
            if run.text.is_empty() {
                continue;
            }
            self.count_chars(&run.text)?;
            let clean = self.sanitize_text(&run.text).into_owned();
            let escaped = escape_xml(&clean)?;
            let rpr = build_run_properties_xml(run, para.heading_level.is_some())?;
            let space_attr = if needs_xml_space_preserve(&clean) {
                r#" xml:space="preserve""#
            } else {
                ""
            };
            let _ = write!(runs_xml, "<w:r>{rpr}<w:t{space_attr}>{escaped}</w:t></w:r>");
        }

        if ppr.is_empty() {
            if runs_xml.is_empty() {
                out.push_str("<w:p/>");
            } else {
                let _ = write!(out, "<w:p>{runs_xml}</w:p>");
            }
        } else {
            let _ = write!(out, "<w:p><w:pPr>{ppr}</w:pPr>{runs_xml}</w:p>");
        }
        Ok(())
    }

    fn append_table(&mut self, table: &DocTable, opts: &ImportOptions, page_width_pt: f64) -> Result<(), IoError> {
        if table.col_widths_pt.is_empty() || table.rows.is_empty() {
            return Ok(());
        }
        let mut col_twips: Vec<u32> = table
            .col_widths_pt
            .iter()
            .map(|&w| (w * TWIPS_PER_PT).round().clamp(120.0, 28_800.0) as u32)
            .collect();
        fit_short_labels(table, &mut col_twips, page_width_pt, opts)?;
        let total_w: u32 = col_twips.iter().copied().fold(0_u32, u32::saturating_add);
        let borders_xml = build_table_borders_xml(table.ruled, table.border_color);

        let _ = write!(
            self.body_xml,
            r#"<w:tbl><w:tblPr><w:tblW w:w="{total_w}" w:type="dxa"/>{borders_xml}<w:tblLook w:val="04A0" w:firstRow="1" w:lastRow="0" w:firstColumn="1" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/></w:tblPr><w:tblGrid>"#
        );
        for &w in &col_twips {
            let _ = write!(self.body_xml, r#"<w:gridCol w:w="{w}"/>"#);
        }
        self.body_xml.push_str("</w:tblGrid>");

        for row in &table.rows {
            opts.cancel.check()?;
            self.body_xml.push_str("<w:tr>");
            let mut col_cursor = 0_usize;
            // Each reconstructed row came from one PDF page. Keep adjacent cells
            // together on reflow, allowing the paginator to split oversized rows.
            self.body_xml.push_str("<w:trPr><w:cantSplit/></w:trPr>");
            let dense = row.cells.iter().any(|cell| cell.paragraphs.len() > 1);
            for cell in &row.cells {
                let span = cell.col_span.max(1);
                let end_col = col_cursor.saturating_add(span).min(col_twips.len());
                let cell_w: u32 = col_twips[col_cursor.min(col_twips.len())..end_col]
                    .iter()
                    .copied()
                    .fold(0_u32, u32::saturating_add)
                    .max(120);
                col_cursor = col_cursor.saturating_add(span);

                let _ = write!(
                    self.body_xml,
                    r#"<w:tc><w:tcPr><w:tcW w:w="{cell_w}" w:type="dxa"/>"#
                );
                if span > 1 {
                    let _ = write!(self.body_xml, r#"<w:gridSpan w:val="{span}"/>"#);
                }
                match cell.v_merge {
                    Some(DocTableVMerge::Restart) => {
                        self.body_xml.push_str(r#"<w:vMerge w:val="restart"/>"#);
                    }
                    Some(DocTableVMerge::Continue) => {
                        self.body_xml.push_str("<w:vMerge/>");
                    }
                    None => {}
                }
                self.body_xml.push_str("</w:tcPr>");

                if cell.v_merge == Some(DocTableVMerge::Continue) || cell.paragraphs.is_empty() {
                    self.body_xml.push_str("<w:p/>");
                } else {
                    let mut cell_xml = String::new();
                    for para in &cell.paragraphs {
                        self.append_paragraph_into(para, &mut cell_xml, dense)?;
                    }
                    self.body_xml.push_str(&cell_xml);
                }
                self.body_xml.push_str("</w:tc>");
            }
            self.body_xml.push_str("</w:tr>");
        }
        self.body_xml.push_str("</w:tbl>");
        Ok(())
    }

    fn append_image(&mut self, img: &DocImage) -> Result<(), IoError> {
        let new_total = self.total_media_bytes.saturating_add(img.png_bytes.len());
        if new_total > self.limits.max_memory_bytes || new_total > self.limits.max_package_bytes {
            return Err(IoError::LimitExceeded(
                "PDF embedded media exceeds package/memory budget".to_owned(),
            ));
        }
        self.total_media_bytes = new_total;

        let idx = self.media.len().saturating_add(1);
        let file_name = format!("pdf_img_{idx:03}.png");
        let part_name = format!("word/media/{file_name}");
        let rel_target = format!("media/{file_name}");
        let rel_id = format!("rId{}", self.next_rel_id);
        self.next_rel_id = self.next_rel_id.saturating_add(1);
        let doc_pr_id = self.next_doc_pr_id;
        self.next_doc_pr_id = self.next_doc_pr_id.saturating_add(1);

        self.media.push((part_name, img.png_bytes.clone()));
        self.image_rels.push((rel_id.clone(), rel_target));

        let (cx, cy) = compute_drawing_emu(img);
        let esc_name = escape_xml_attr(&file_name)?;
        let esc_rel = escape_xml_attr(&rel_id)?;
        let _ = write!(
            self.body_xml,
            r#"<w:p><w:r><w:drawing xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{doc_pr_id}" name="{esc_name}"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="{doc_pr_id}" name="{esc_name}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{esc_rel}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#
        );
        Ok(())
    }

    fn build_zip_bytes(&self, doc: &StructuredDocument) -> Result<Vec<u8>, IoError> {
        let has_images = !self.media.is_empty();
        let content_types_xml = build_content_types_xml(has_images);
        let root_rels_xml = build_root_rels_xml();
        let doc_rels_xml = build_doc_rels_xml(&self.image_rels)?;
        let body = if self.body_xml.is_empty() {
            "<w:p/>"
        } else {
            self.body_xml.as_str()
        };
        let document_xml = build_document_xml(body, doc.page_width_pt, doc.page_height_pt);
        let styles_xml = build_styles_xml();
        let settings_xml = build_settings_xml();

        let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        parts.insert(
            "[Content_Types].xml".to_owned(),
            content_types_xml.into_bytes(),
        );
        parts.insert("_rels/.rels".to_owned(), root_rels_xml.into_bytes());
        parts.insert(
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels_xml.into_bytes(),
        );
        parts.insert("word/document.xml".to_owned(), document_xml.into_bytes());
        parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
        parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());

        for (part_name, bytes) in &self.media {
            parts.insert(part_name.clone(), bytes.clone());
        }

        let entries: Vec<(String, &[u8])> = parts
            .iter()
            .map(|(name, bytes)| (name.clone(), bytes.as_slice()))
            .collect();
        Ok(write_zip_deterministic(&entries)?)
    }
}

/// Converts a reconstructed [`StructuredDocument`] into a validated [`ImportResult`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::LimitExceeded`] when any
/// resource budget is exceeded, or [`IoError::Store`] if OPC validation fails.
pub fn build_docx_from_structure(
    doc: &StructuredDocument,
    opts: &ImportOptions,
) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    let mut state = DocxBuildState::new(opts, &doc.warnings);

    for block in &doc.blocks {
        opts.cancel.check()?;
        match block {
            DocBlock::Paragraph(para) => state.append_paragraph(para)?,
            DocBlock::Image(img) => state.append_image(img)?,
            DocBlock::Table(table) => state.append_table(table, opts, doc.page_width_pt)?,
        }
    }

    opts.cancel.check()?;
    let zip_bytes = state.build_zip_bytes(doc)?;
    opts.cancel.check()?;

    let (package, pkg_warnings) = match OoxmlPackage::from_bytes(&zip_bytes, &opts.limits) {
        Ok(ok) => ok,
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(msg))) => {
            return Err(IoError::LimitExceeded(msg));
        }
        Err(err) => return Err(IoError::Store(err)),
    };

    for warning in pkg_warnings {
        state.warnings.push(warning);
    }

    Ok(ImportResult {
        package,
        format: FormatId::Pdf,
        warnings: state.warnings.into_warnings(),
        lossy_source: true,
    })
}

fn build_table_borders_xml(ruled: bool, color: Rgba8) -> String {
    if !ruled {
        return "<w:tblBorders><w:top w:val=\"nil\"/><w:left w:val=\"nil\"/><w:bottom w:val=\"nil\"/><w:right w:val=\"nil\"/><w:insideH w:val=\"nil\"/><w:insideV w:val=\"nil\"/></w:tblBorders>".to_owned();
    }
    let hex = format!("{:02X}{:02X}{:02X}", color.r, color.g, color.b);
    format!(
        r#"<w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="{hex}"/><w:left w:val="single" w:sz="4" w:space="0" w:color="{hex}"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="{hex}"/><w:right w:val="single" w:sz="4" w:space="0" w:color="{hex}"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="{hex}"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="{hex}"/></w:tblBorders>"#
    )
}

fn build_run_properties_xml(run: &DocRun, is_heading: bool) -> Result<String, IoError> {
    let mut inner = String::new();
    let (clean_family, _) = sanitize_xml_10_text(&run.font_family);
    let clean_family = clean_family.trim();
    if !clean_family.is_empty() {
        let fam = escape_xml_attr(clean_family)?;
        let _ = write!(
            inner,
            r#"<w:rFonts w:ascii="{fam}" w:eastAsia="{fam}" w:hAnsi="{fam}" w:cs="{fam}"/>"#
        );
    }
    if run.bold {
        inner.push_str("<w:b/><w:bCs/>");
    }
    if run.italic {
        inner.push_str("<w:i/><w:iCs/>");
    }
    if is_non_black_color(run.color) {
        let _ = write!(
            inner,
            r#"<w:color w:val="{:02X}{:02X}{:02X}"/>"#,
            run.color.r, run.color.g, run.color.b
        );
    }
    if !is_heading {
        let sz_hp = (run.font_size_pt * 2.0).round().clamp(4.0, 1440.0) as u32;
        if sz_hp != 22 {
            let _ = write!(inner, r#"<w:sz w:val="{sz_hp}"/><w:szCs w:val="{sz_hp}"/>"#);
        }
    }
    if inner.is_empty() {
        Ok(String::new())
    } else {
        Ok(format!("<w:rPr>{inner}</w:rPr>"))
    }
}

const fn is_non_black_color(color: Rgba8) -> bool {
    color.r != 0 || color.g != 0 || color.b != 0
}

fn compute_drawing_emu(img: &DocImage) -> (i64, i64) {
    let raw_w = if img.width_pt.is_finite() && img.width_pt > 0.5 {
        img.width_pt * EMU_PER_PT
    } else {
        f64::from(img.width_px.max(1)) * 9_525.0
    };
    let raw_h = if img.height_pt.is_finite() && img.height_pt > 0.5 {
        img.height_pt * EMU_PER_PT
    } else {
        f64::from(img.height_px.max(1)) * 9_525.0
    };
    let mut w = raw_w.round().max(1.0) as i64;
    let mut h = raw_h.round().max(1.0) as i64;

    if w > MAX_INLINE_WIDTH_EMU || h > MAX_INLINE_HEIGHT_EMU {
        let scale_w = MAX_INLINE_WIDTH_EMU as f64 / w as f64;
        let scale_h = MAX_INLINE_HEIGHT_EMU as f64 / h as f64;
        let scale = scale_w.min(scale_h);
        w = ((w as f64) * scale).round().max(1.0) as i64;
        h = ((h as f64) * scale).round().max(1.0) as i64;
    }

    (w.max(1), h.max(1))
}

fn sanitize_xml_10_text(raw: &str) -> (Cow<'_, str>, bool) {
    if is_valid_xml_text(raw) {
        return (Cow::Borrowed(raw), false);
    }
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if matches!(
                c as u32,
                0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
            ) {
                c
            } else {
                '\u{FFFD}'
            }
        })
        .collect();
    (Cow::Owned(cleaned), true)
}

fn needs_xml_space_preserve(text: &str) -> bool {
    let bytes = text.as_bytes();
    matches!(bytes.first(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || matches!(bytes.last(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || bytes.contains(&b'\t')
}

fn build_content_types_xml(has_png: bool) -> String {
    let png_default = if has_png {
        r#"<Default Extension="png" ContentType="image/png"/>"#
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/>{png_default}<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    )
}

fn build_root_rels_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    )
}

fn build_doc_rels_xml(image_rels: &[(String, String)]) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    for (id, target) in image_rels {
        let esc_id = escape_xml_attr(id)?;
        let esc_target = escape_xml_attr(target)?;
        let _ = write!(
            xml,
            r#"<Relationship Id="{esc_id}" Type="{REL_TYPE_IMAGE}" Target="{esc_target}"/>"#
        );
    }
    xml.push_str("</Relationships>");
    Ok(xml)
}

fn fit_short_labels(table: &DocTable, col_twips: &mut [u32], page_width_pt: f64, opts: &ImportOptions) -> Result<(), IoError> {
    let page = page_width_twips(page_width_pt);
    let usable = page - 2 * (page / 8).clamp(180, 1_440);
    let mut spare = col_twips.iter().fold(usable, |left, width| left.saturating_sub(*width));
    // A tight PDF grid can omit the cell margins that Word adds on both
    // sides. Reserve enough space for short labels, even across color runs.
    for row in &table.rows {
        if spare == 0 { break; }
        opts.cancel.check()?;
        let mut column = 0usize;
        for cell in &row.cells {
            let Some(width) = col_twips.get_mut(column) else { break };
            let span = cell.col_span.max(1);
            column = column.saturating_add(span);
            if span != 1 || *width >= 960 {
                continue;
            }
            for para in &cell.paragraphs {
                let letters = para.runs.iter().flat_map(|run| run.text.chars());
                let count = letters.take(3).take_while(char::is_ascii_alphanumeric).count();
                if count == 0 || count > 2 || para.runs.iter().map(|r| r.text.len()).sum::<usize>() != count {
                    continue;
                }
                let size = para.runs.iter().map(|r| r.font_size_pt).fold(0.0, f64::max);
                let desired = ((size * count as f64 + 12.0) * TWIPS_PER_PT).min(960.0) as u32;
                let growth = spare.min(desired.saturating_sub(*width));
                *width += growth;
                spare -= growth;
            }
        }
    }
    Ok(())
}

fn page_width_twips(page_width_pt: f64) -> u32 {
    (page_width_pt * TWIPS_PER_PT).round().clamp(1_440.0, 31_680.0) as u32
}

fn build_document_xml(body_xml: &str, page_width_pt: f64, page_height_pt: f64) -> String {
    let pg_w = page_width_twips(page_width_pt);
    let pg_h = (page_height_pt * TWIPS_PER_PT)
        .round()
        .clamp(1_440.0, 31_680.0) as u32;
    let mar_lr = (pg_w / 8).clamp(180, 1_440);
    let mar_tb = (pg_h / 8).clamp(180, 1_440);
    let mar_hf = (mar_tb / 2).min(720);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="{pg_w}" w:h="{pg_h}"/><w:pgMar w:top="{mar_tb}" w:right="{mar_lr}" w:bottom="{mar_tb}" w:left="{mar_lr}" w:header="{mar_hf}" w:footer="{mar_hf}" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    )
}

fn build_settings_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    )
}

fn build_styles_xml() -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:eastAsia="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/></w:style>"#
    );

    const HEADING_SPECS: [(u8, u32, u32); 6] = [
        (1, 36, 240),
        (2, 28, 200),
        (3, 24, 160),
        (4, 22, 120),
        (5, 20, 100),
        (6, 18, 80),
    ];
    for (level, sz_hp, before_twips) in HEADING_SPECS {
        let outline_lvl = level - 1;
        let _ = write!(
            xml,
            r#"<w:style w:type="paragraph" w:styleId="Heading{level}"><w:name w:val="heading {level}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="{before_twips}" w:after="80"/><w:outlineLvl w:val="{outline_lvl}"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val="{sz_hp}"/><w:szCs w:val="{sz_hp}"/></w:rPr></w:style>"#
        );
    }

    xml.push_str("</w:styles>");
    xml
}

#[cfg(test)]
mod tests;
