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
    WP_NS, WarningCollector, escape_xml, escape_xml_attr, write_zip_deterministic,
};
use sha2::{Digest, Sha256};

use crate::pdf_import::structure::{
    DocBlock, DocBorder, DocImage, DocPageMargins, DocParagraph, DocRun, DocSectionProps, DocTable,
    DocTableVMerge, StructuredDocument, is_no_space_boundary, is_rtl_runs,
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
    image_dedup: BTreeMap<[u8; 32], (String, String)>,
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
            image_dedup: BTreeMap::new(),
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

    fn append_paragraph(
        &mut self,
        para: &DocParagraph,
        needs_boundary_gap: bool,
        sect_pr_xml: Option<&str>,
    ) -> Result<(), IoError> {
        let mut out = String::new();
        self.append_paragraph_into(para, &mut out, false, needs_boundary_gap, sect_pr_xml)?;
        self.body_xml.push_str(&out);
        Ok(())
    }

    fn append_paragraph_into(
        &mut self,
        para: &DocParagraph,
        out: &mut String,
        in_table: bool,
        needs_boundary_gap: bool,
        sect_pr_xml: Option<&str>,
    ) -> Result<(), IoError> {
        let mut ppr = build_paragraph_properties_xml(para, in_table, needs_boundary_gap);
        if let Some(sect_pr) = sect_pr_xml {
            ppr.push_str(sect_pr);
        }

        let mut runs_xml = String::new();
        for run in &para.runs {
            if run.text.is_empty() {
                continue;
            }
            self.count_chars(&run.text)?;
            let clean = self.sanitize_text(&run.text).into_owned();
            let rpr =
                build_run_properties_xml(run, para.heading_level.is_some(), para.is_ocr_layer)?;
            write_run_xml(&clean, &rpr, &mut runs_xml)?;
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

    fn append_table(
        &mut self,
        table: &DocTable,
        opts: &ImportOptions,
        page_width_pt: f64,
    ) -> Result<(), IoError> {
        if table.col_widths_pt.is_empty() || table.rows.is_empty() {
            return Ok(());
        }
        let mut col_twips: Vec<u32> = table
            .col_widths_pt
            .iter()
            .map(|&w| (w * TWIPS_PER_PT).round().clamp(120.0, 28_800.0) as u32)
            .collect();
        fit_short_labels(table, &mut col_twips, page_width_pt, opts)?;
        let has_cell_borders = table.rows.iter().any(|r| {
            r.cells
                .iter()
                .any(|c| c.top_border.is_some() || c.bottom_border.is_some())
        });
        let is_plain_borderless = !table.ruled && !has_cell_borders;
        if is_plain_borderless {
            widen_borderless_cols_for_cell_margins(&mut col_twips, page_width_pt);
        }
        let total_w: u32 = col_twips.iter().copied().fold(0_u32, u32::saturating_add);
        let tbl_ind_xml = if table.indent_left_pt > 1.0 {
            let ind_twips = (table.indent_left_pt * TWIPS_PER_PT)
                .round()
                .clamp(0.0, 10_800.0) as u32;
            format!(r#"<w:tblInd w:w="{ind_twips}" w:type="dxa"/>"#)
        } else {
            String::new()
        };
        let borders_xml = build_table_borders_xml(table.ruled, table.border_color);
        let cell_mar_xml = if is_plain_borderless {
            r#"<w:tblCellMar><w:left w:w="40" w:type="dxa"/><w:right w:w="40" w:type="dxa"/></w:tblCellMar>"#
        } else {
            ""
        };

        let _ = write!(
            self.body_xml,
            r#"<w:tbl><w:tblPr><w:tblW w:w="{total_w}" w:type="dxa"/>{tbl_ind_xml}{borders_xml}{cell_mar_xml}<w:tblLook w:val="04A0" w:firstRow="1" w:lastRow="0" w:firstColumn="1" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/></w:tblPr><w:tblGrid>"#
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
                if cell.top_border.is_some() || cell.bottom_border.is_some() {
                    self.body_xml.push_str("<w:tcBorders>");
                    if let Some(b) = cell.top_border {
                        append_border_edge("top", b, 0, &mut self.body_xml);
                    }
                    if let Some(b) = cell.bottom_border {
                        append_border_edge("bottom", b, 0, &mut self.body_xml);
                    }
                    self.body_xml.push_str("</w:tcBorders>");
                }
                self.body_xml.push_str("</w:tcPr>");

                if cell.v_merge == Some(DocTableVMerge::Continue) || cell.paragraphs.is_empty() {
                    self.body_xml.push_str("<w:p/>");
                } else {
                    let mut cell_xml = String::new();
                    for (idx, para) in cell.paragraphs.iter().enumerate() {
                        let gap = paragraph_needs_boundary_gap(para, cell.paragraphs.get(idx + 1));
                        self.append_paragraph_into(
                            para,
                            &mut cell_xml,
                            dense || has_cell_borders,
                            gap,
                            None,
                        )?;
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

    fn append_image(
        &mut self,
        img: &DocImage,
        section: DocSectionProps,
        sect_pr_xml: Option<&str>,
    ) -> Result<(), IoError> {
        let digest: [u8; 32] = Sha256::digest(&img.png_bytes).into();
        let (file_name, rel_id) = if let Some(existing) = self.image_dedup.get(&digest).cloned() {
            existing
        } else {
            let new_total = self.total_media_bytes.saturating_add(img.png_bytes.len());
            if new_total > self.limits.max_memory_bytes || new_total > self.limits.max_package_bytes
            {
                return Err(IoError::LimitExceeded(
                    "PDF embedded media exceeds package/memory budget".to_owned(),
                ));
            }
            self.total_media_bytes = new_total;

            let idx = self.media.len().saturating_add(1);
            let ext = if is_jpeg_bytes(&img.png_bytes) {
                "jpg"
            } else {
                "png"
            };
            let file_name = format!("pdf_img_{idx:03}.{ext}");
            let part_name = format!("word/media/{file_name}");
            let rel_target = format!("media/{file_name}");
            let rel_id = format!("rId{}", self.next_rel_id);
            self.next_rel_id = self.next_rel_id.saturating_add(1);

            self.media.push((part_name, img.png_bytes.clone()));
            self.image_rels.push((rel_id.clone(), rel_target));
            self.image_dedup
                .insert(digest, (file_name.clone(), rel_id.clone()));
            (file_name, rel_id)
        };
        let doc_pr_id = self.next_doc_pr_id;
        self.next_doc_pr_id = self.next_doc_pr_id.saturating_add(1);

        let (cx, cy) = compute_drawing_emu(img, section);
        let esc_name = escape_xml_attr(&file_name)?;
        let esc_rel = escape_xml_attr(&rel_id)?;
        let sect = sect_pr_xml.unwrap_or("");
        let _ = write!(
            self.body_xml,
            r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>{sect}</w:pPr><w:r><w:drawing xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{doc_pr_id}" name="{esc_name}"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="{doc_pr_id}" name="{esc_name}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{esc_rel}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#
        );
        Ok(())
    }

    fn into_zip_bytes(
        mut self,
        trailing_section: DocSectionProps,
        emit_next_page_type: bool,
    ) -> Result<(Vec<u8>, Vec<ImportWarning>), IoError> {
        let has_png = self.media.iter().any(|(name, _)| name.ends_with(".png"));
        let has_jpg = self.media.iter().any(|(name, _)| name.ends_with(".jpg"));
        let content_types_xml = build_content_types_xml(has_png, has_jpg);
        let root_rels_xml = build_root_rels_xml();
        let doc_rels_xml = build_doc_rels_xml(&self.image_rels)?;
        let body_xml = std::mem::take(&mut self.body_xml);
        let body = if body_xml.is_empty() {
            "<w:p/>"
        } else {
            body_xml.as_str()
        };
        let document_xml =
            build_document_xml_for_section(body, trailing_section, emit_next_page_type);
        drop(body_xml);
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

        for (part_name, bytes) in std::mem::take(&mut self.media) {
            parts.insert(part_name, bytes);
        }

        let entries: Vec<(String, &[u8])> = parts
            .iter()
            .map(|(name, bytes)| (name.clone(), bytes.as_slice()))
            .collect();
        let zip_bytes = write_zip_deterministic(&entries)?;
        drop(entries);
        drop(parts);
        Ok((zip_bytes, self.warnings.into_warnings()))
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
    let (zip_bytes, warnings) = build_docx_zip_from_structure(doc, opts)?;
    finalize_docx_from_zip(zip_bytes, warnings, opts)
}

pub(crate) fn build_docx_from_owned_structure(
    doc: StructuredDocument,
    opts: &ImportOptions,
) -> Result<ImportResult, IoError> {
    let (zip_bytes, warnings) = build_docx_zip_from_structure(&doc, opts)?;
    drop(doc);
    finalize_docx_from_zip(zip_bytes, warnings, opts)
}

fn finalize_docx_from_zip(
    zip_bytes: Vec<u8>,
    warnings: Vec<ImportWarning>,
    opts: &ImportOptions,
) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    let (package, pkg_warnings) = match OoxmlPackage::from_bytes(&zip_bytes, &opts.limits) {
        Ok(ok) => ok,
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(msg))) => {
            return Err(IoError::LimitExceeded(msg));
        }
        Err(err) => return Err(IoError::Store(err)),
    };
    drop(zip_bytes);

    let mut collector = WarningCollector::new(opts.limits.max_warnings);
    for warning in warnings {
        collector.push(warning);
    }
    for warning in pkg_warnings {
        collector.push(warning);
    }

    Ok(ImportResult {
        package,
        format: FormatId::Pdf,
        warnings: collector.into_warnings(),
        lossy_source: true,
    })
}

fn build_docx_zip_from_structure(
    doc: &StructuredDocument,
    opts: &ImportOptions,
) -> Result<(Vec<u8>, Vec<ImportWarning>), IoError> {
    opts.cancel.check()?;
    let mut state = DocxBuildState::new(opts, &doc.warnings);

    let mut active_section = DocSectionProps {
        page_width_pt: doc.page_width_pt,
        page_height_pt: doc.page_height_pt,
        margins_pt: doc.margins_pt,
    };
    let mut emitted_sections = 0usize;
    let mut idx = 0usize;
    while idx < doc.blocks.len() {
        opts.cancel.check()?;
        match &doc.blocks[idx] {
            DocBlock::Paragraph(para) => {
                let next_para = match doc.blocks.get(idx + 1) {
                    Some(DocBlock::Paragraph(next)) => Some(next),
                    _ => None,
                };
                let gap = paragraph_needs_boundary_gap(para, next_para);
                if let Some(DocBlock::SectionBreak(next_sec)) = doc.blocks.get(idx + 1) {
                    let sect_pr = build_sect_pr_xml(
                        active_section.page_width_pt,
                        active_section.page_height_pt,
                        active_section.margins_pt,
                        emitted_sections > 0,
                    );
                    state.append_paragraph(para, gap, Some(&sect_pr))?;
                    emitted_sections += 1;
                    active_section = *next_sec;
                    idx += 2;
                    continue;
                }
                state.append_paragraph(para, gap, None)?;
            }
            DocBlock::Image(img) => {
                if let Some(DocBlock::SectionBreak(next_sec)) = doc.blocks.get(idx + 1) {
                    let sect_pr = build_sect_pr_xml(
                        active_section.page_width_pt,
                        active_section.page_height_pt,
                        active_section.margins_pt,
                        emitted_sections > 0,
                    );
                    state.append_image(img, active_section, Some(&sect_pr))?;
                    emitted_sections += 1;
                    active_section = *next_sec;
                    idx += 2;
                    continue;
                }
                state.append_image(img, active_section, None)?;
            }
            DocBlock::Table(table) => {
                state.append_table(table, opts, active_section.page_width_pt)?;
            }
            DocBlock::SectionBreak(next_sec) => {
                let sect_pr = build_sect_pr_xml(
                    active_section.page_width_pt,
                    active_section.page_height_pt,
                    active_section.margins_pt,
                    emitted_sections > 0,
                );
                let _ = write!(
                    state.body_xml,
                    r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="20" w:lineRule="exact"/>{sect_pr}</w:pPr></w:p>"#
                );
                emitted_sections += 1;
                active_section = *next_sec;
            }
        }
        idx += 1;
    }
    if matches!(doc.blocks.last(), Some(DocBlock::Table(_))) {
        state.body_xml.push_str(
            r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="20" w:lineRule="exact"/></w:pPr></w:p>"#,
        );
    }

    opts.cancel.check()?;
    state.into_zip_bytes(active_section, emitted_sections > 0)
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

fn paragraph_tail_str(para: &DocParagraph) -> String {
    let mut chars: Vec<char> = Vec::with_capacity(2);
    for run in para.runs.iter().rev() {
        for ch in run.text.chars().rev() {
            chars.push(ch);
            if chars.len() == 2 {
                chars.reverse();
                return chars.into_iter().collect();
            }
        }
    }
    chars.reverse();
    chars.into_iter().collect()
}

fn paragraph_head_str(para: &DocParagraph) -> &str {
    para.runs
        .iter()
        .find(|r| !r.text.is_empty())
        .map_or("", |r| r.text.as_str())
}

fn paragraph_needs_boundary_gap(para: &DocParagraph, next: Option<&DocParagraph>) -> bool {
    if para.runs.last().is_some_and(|r| r.text.ends_with('-')) {
        return true;
    }
    next.is_some_and(|n| is_no_space_boundary(&paragraph_tail_str(para), paragraph_head_str(n)))
}

fn build_paragraph_properties_xml(
    para: &DocParagraph,
    in_table: bool,
    needs_boundary_gap: bool,
) -> String {
    if para.is_ocr_layer {
        let mut ppr = String::from(r#"<w:pStyle w:val="PdfOcrLayer"/>"#);
        if is_rtl_runs(&para.runs) {
            ppr.push_str("<w:bidi/>");
        }
        ppr.push_str("<w:rPr><w:vanish/></w:rPr>");
        return ppr;
    }
    let mut ppr = String::new();
    if let Some(level) = para.heading_level {
        let clamped = level.clamp(1, 6);
        let _ = write!(ppr, r#"<w:pStyle w:val="Heading{clamped}"/>"#);
    }
    if para.top_border.is_some() || para.bottom_border.is_some() {
        ppr.push_str("<w:pBdr>");
        if let Some(b) = para.top_border {
            append_border_edge("top", b, 4, &mut ppr);
        }
        if let Some(b) = para.bottom_border {
            append_border_edge("bottom", b, 4, &mut ppr);
        }
        ppr.push_str("</w:pBdr>");
    }
    if needs_suppress_auto_hyphens(para) {
        ppr.push_str("<w:suppressAutoHyphens/>");
    }
    if is_rtl_runs(&para.runs) {
        ppr.push_str("<w:bidi/>");
    }
    append_paragraph_spacing_xml(para, in_table, needs_boundary_gap, &mut ppr);
    append_paragraph_indent_xml(para, &mut ppr);
    if let Some(align) = para.align {
        let _ = write!(ppr, r#"<w:jc w:val="{align}"/>"#);
    }
    ppr
}

fn needs_suppress_auto_hyphens(para: &DocParagraph) -> bool {
    para.runs.iter().any(|r| {
        r.text.contains([
            '-', '/', '\u{2013}', '\u{2014}', '\u{2212}', '{', '}', '(', ')', '[', ']', '|', '\\',
            ',', '.', ':', '$', '?', '\u{FFFD}',
        ])
    })
}

fn append_paragraph_spacing_xml(
    para: &DocParagraph,
    in_table: bool,
    needs_boundary_gap: bool,
    ppr: &mut String,
) {
    // A terminal hyphen or ambiguous boundary followed by another paragraph must
    // remain distinguishable from a wrapped compound on PDF extraction.
    if needs_boundary_gap && let Some(last) = para.runs.iter().rev().find(|r| !r.text.is_empty()) {
        let mut attrs = String::new();
        if para.space_before_pt > 0.5 {
            let before = (para.space_before_pt * TWIPS_PER_PT)
                .round()
                .clamp(0.0, 7_200.0) as u32;
            let _ = write!(attrs, r#" w:before="{before}""#);
        }
        let after = ((1.6 * last.font_size_pt).max(para.space_after_pt) * TWIPS_PER_PT)
            .round()
            .clamp(0.0, 7_200.0) as u32;
        let _ = write!(attrs, r#" w:after="{after}""#);
        if let Some(ls_pt) = para.line_spacing_pt {
            let line_twips = (ls_pt * TWIPS_PER_PT).round().clamp(20.0, 2_880.0) as u32;
            let _ = write!(attrs, r#" w:line="{line_twips}" w:lineRule="atLeast""#);
        }
        let _ = write!(ppr, "<w:spacing{attrs}/>");
        return;
    }
    if in_table {
        // Inheriting Normal's extra paragraph spacing can split a single
        // reconstructed row across pages and reorder text across cells.
        let before = if para.space_before_pt > 0.5 {
            (para.space_before_pt * TWIPS_PER_PT)
                .round()
                .clamp(0.0, 7_200.0) as u32
        } else {
            0
        };
        let _ = write!(
            ppr,
            r#"<w:spacing w:before="{before}" w:after="0" w:line="240" w:lineRule="auto"/>"#
        );
        return;
    }

    let mut attrs = String::new();
    if para.space_before_pt > 0.5 {
        let before = (para.space_before_pt * TWIPS_PER_PT)
            .round()
            .clamp(0.0, 7_200.0) as u32;
        let _ = write!(attrs, r#" w:before="{before}""#);
    }
    if (para.heading_level.is_none() && para.space_after_pt > 0.5) || para.space_after_pt > 12.0 {
        let after = (para.space_after_pt * TWIPS_PER_PT)
            .round()
            .clamp(0.0, 7_200.0) as u32;
        let _ = write!(attrs, r#" w:after="{after}""#);
    } else if para.heading_level.is_none() && para.line_spacing_pt.is_some() {
        attrs.push_str(r#" w:after="0""#);
    }
    if let Some(ls_pt) = para.line_spacing_pt {
        let line_twips = (ls_pt * TWIPS_PER_PT).round().clamp(20.0, 2_880.0) as u32;
        let _ = write!(attrs, r#" w:line="{line_twips}" w:lineRule="atLeast""#);
    }
    if !attrs.is_empty() {
        let _ = write!(ppr, "<w:spacing{attrs}/>");
    }
}

fn append_paragraph_indent_xml(para: &DocParagraph, ppr: &mut String) {
    if para.indent_left_pt <= 1.0
        && para.indent_hanging_pt <= 1.0
        && para.indent_first_line_pt <= 1.0
    {
        return;
    }
    let left_twips = (para.indent_left_pt * TWIPS_PER_PT)
        .round()
        .clamp(0.0, 10_800.0) as u32;
    let _ = write!(ppr, r#"<w:ind w:left="{left_twips}""#);
    if para.indent_hanging_pt > 1.0 {
        let hang_twips = (para.indent_hanging_pt * TWIPS_PER_PT)
            .round()
            .clamp(0.0, 10_800.0) as u32;
        let _ = write!(ppr, r#" w:hanging="{hang_twips}""#);
    } else if para.indent_first_line_pt > 1.0 {
        let fl_twips = (para.indent_first_line_pt * TWIPS_PER_PT)
            .round()
            .clamp(0.0, 10_800.0) as u32;
        let _ = write!(ppr, r#" w:firstLine="{fl_twips}""#);
    }
    ppr.push_str("/>");
}

fn append_border_edge(edge: &str, border: DocBorder, space: u32, out: &mut String) {
    let sz = (border.thickness_pt * 8.0).round().clamp(2.0, 96.0) as u32;
    let _ = write!(
        out,
        r#"<w:{edge} w:val="single" w:sz="{sz}" w:space="{space}" w:color="{:02X}{:02X}{:02X}"/>"#,
        border.color.r, border.color.g, border.color.b
    );
}

fn write_run_xml(clean: &str, rpr: &str, out: &mut String) -> Result<(), IoError> {
    if !clean.contains('\t') {
        let escaped = escape_xml(clean)?;
        let space_attr = if needs_xml_space_preserve(clean) {
            r#" xml:space="preserve""#
        } else {
            ""
        };
        let _ = write!(out, "<w:r>{rpr}<w:t{space_attr}>{escaped}</w:t></w:r>");
        return Ok(());
    }

    let _ = write!(out, "<w:r>{rpr}");
    for (idx, part) in clean.split('\t').enumerate() {
        if idx > 0 {
            out.push_str("<w:tab/>");
        }
        if !part.is_empty() {
            let escaped = escape_xml(part)?;
            let space_attr = if needs_xml_space_preserve(part) {
                r#" xml:space="preserve""#
            } else {
                ""
            };
            let _ = write!(out, "<w:t{space_attr}>{escaped}</w:t>");
        }
    }
    out.push_str("</w:r>");
    Ok(())
}

fn build_run_properties_xml(
    run: &DocRun,
    is_heading: bool,
    is_ocr_layer: bool,
) -> Result<String, IoError> {
    if is_ocr_layer {
        return Ok("<w:rPr><w:vanish/></w:rPr>".to_owned());
    }
    let mut inner = String::new();
    let (clean_family, _) = sanitize_xml_10_text(&run.font_family);
    let clean_family = clean_family.trim();
    if !clean_family.is_empty() {
        let clamped_family = crate::pdf_import::text_decode::clamp_ooxml_font_family(clean_family);
        let fam = escape_xml_attr(&clamped_family)?;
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
    if run.hidden {
        inner.push_str("<w:vanish/>");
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
    if run.underline {
        inner.push_str(r#"<w:u w:val="single"/>"#);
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

fn compute_drawing_emu(img: &DocImage, section: DocSectionProps) -> (i64, i64) {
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
    let (pg_w, pg_h, mar_top, mar_right, mar_bottom, mar_left) = section_page_and_margin_twips(
        section.page_width_pt,
        section.page_height_pt,
        section.margins_pt,
    );
    let usable_w_twips = pg_w
        .saturating_sub(mar_left)
        .saturating_sub(mar_right)
        .saturating_sub(40);
    let usable_h_twips = pg_h
        .saturating_sub(mar_top)
        .saturating_sub(mar_bottom)
        .saturating_sub(40);
    let (fallback_w, fallback_h) = if section.page_width_pt > section.page_height_pt {
        (MAX_INLINE_HEIGHT_EMU, MAX_INLINE_WIDTH_EMU)
    } else {
        (MAX_INLINE_WIDTH_EMU, MAX_INLINE_HEIGHT_EMU)
    };
    let max_w = if usable_w_twips >= 2_000 {
        i64::from(usable_w_twips) * 635
    } else {
        fallback_w.max(1_270_000)
    };
    let max_h = if usable_h_twips >= 2_000 {
        i64::from(usable_h_twips) * 635
    } else {
        fallback_h.max(1_270_000)
    };

    if w > max_w || h > max_h {
        let scale_w = max_w as f64 / w as f64;
        let scale_h = max_h as f64 / h as f64;
        let scale = scale_w.min(scale_h);
        w = ((w as f64) * scale).round().max(1.0) as i64;
        h = ((h as f64) * scale).round().max(1.0) as i64;
    }

    (w.max(1), h.max(1))
}

use crate::shared::{needs_xml_space_preserve, sanitize_xml_10_text};

fn is_jpeg_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF
}

fn build_content_types_xml(has_png: bool, has_jpg: bool) -> String {
    let png_default = if has_png {
        r#"<Default Extension="png" ContentType="image/png"/>"#
    } else {
        ""
    };
    let jpg_default = if has_jpg {
        r#"<Default Extension="jpg" ContentType="image/jpeg"/>"#
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/>{png_default}{jpg_default}<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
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

fn fit_short_labels(
    table: &DocTable,
    col_twips: &mut [u32],
    page_width_pt: f64,
    opts: &ImportOptions,
) -> Result<(), IoError> {
    let page = page_width_twips(page_width_pt);
    let usable = page - 2 * (page / 8).clamp(180, 1_440);
    let mut spare = col_twips
        .iter()
        .fold(usable, |left, width| left.saturating_sub(*width));
    // A tight PDF grid can omit the cell margins that Word adds on both
    // sides. Reserve enough space for short labels, even across color runs.
    for row in &table.rows {
        if spare == 0 {
            break;
        }
        opts.cancel.check()?;
        let mut column = 0usize;
        for cell in &row.cells {
            let Some(width) = col_twips.get_mut(column) else {
                break;
            };
            let span = cell.col_span.max(1);
            column = column.saturating_add(span);
            if span != 1 || *width >= 960 {
                continue;
            }
            for para in &cell.paragraphs {
                let letters = para.runs.iter().flat_map(|run| run.text.chars());
                let count = letters
                    .take(3)
                    .take_while(char::is_ascii_alphanumeric)
                    .count();
                if count == 0
                    || count > 2
                    || para.runs.iter().map(|r| r.text.len()).sum::<usize>() != count
                {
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

fn widen_borderless_cols_for_cell_margins(col_twips: &mut [u32], page_width_pt: f64) {
    if col_twips.is_empty() {
        return;
    }
    let page = page_width_twips(page_width_pt);
    let usable = page.saturating_sub(2 * (page / 8).clamp(180, 1_440));
    let spare = col_twips
        .iter()
        .fold(usable, |left, w| left.saturating_sub(*w));
    if spare == 0 {
        return;
    }
    let per_col = (spare / col_twips.len() as u32).min(80);
    if per_col == 0 {
        return;
    }
    for w in col_twips {
        *w = w.saturating_add(per_col);
    }
}

fn page_width_twips(page_width_pt: f64) -> u32 {
    (page_width_pt * TWIPS_PER_PT)
        .round()
        .clamp(1_440.0, 31_680.0) as u32
}

#[cfg(test)]
fn build_document_xml(body_xml: &str, page_width_pt: f64, page_height_pt: f64) -> String {
    build_document_xml_with_margins(body_xml, page_width_pt, page_height_pt, None)
}

#[cfg(test)]
fn build_document_xml_with_margins(
    body_xml: &str,
    page_width_pt: f64,
    page_height_pt: f64,
    margins: Option<DocPageMargins>,
) -> String {
    build_document_xml_for_section(
        body_xml,
        DocSectionProps {
            page_width_pt,
            page_height_pt,
            margins_pt: margins,
        },
        false,
    )
}

fn build_document_xml_for_section(
    body_xml: &str,
    section: DocSectionProps,
    emit_next_page_type: bool,
) -> String {
    let sect_pr = build_sect_pr_xml(
        section.page_width_pt,
        section.page_height_pt,
        section.margins_pt,
        emit_next_page_type,
    );
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}{sect_pr}</w:body></w:document>"#
    )
}

fn section_page_and_margin_twips(
    page_width_pt: f64,
    page_height_pt: f64,
    margins: Option<DocPageMargins>,
) -> (u32, u32, u32, u32, u32, u32) {
    let pg_w = page_width_twips(page_width_pt);
    let pg_h = (page_height_pt * TWIPS_PER_PT)
        .round()
        .clamp(1_440.0, 31_680.0) as u32;
    let (mar_top, mar_right, mar_bottom, mar_left) = match margins {
        Some(m) => {
            let clamp_m = |v: f64| (v * TWIPS_PER_PT).round().clamp(80.0, 4_320.0) as u32;
            (
                clamp_m(m.top),
                clamp_m(m.right),
                clamp_m(m.bottom),
                clamp_m(m.left),
            )
        }
        None => {
            let mar_lr = (pg_w / 8).clamp(180, 1_440);
            let mar_tb = (pg_h / 8).clamp(180, 1_440);
            (mar_tb, mar_lr, mar_tb, mar_lr)
        }
    };
    (pg_w, pg_h, mar_top, mar_right, mar_bottom, mar_left)
}

fn build_sect_pr_xml(
    page_width_pt: f64,
    page_height_pt: f64,
    margins: Option<DocPageMargins>,
    emit_next_page_type: bool,
) -> String {
    let (pg_w, pg_h, mar_top, mar_right, mar_bottom, mar_left) =
        section_page_and_margin_twips(page_width_pt, page_height_pt, margins);
    let mar_hf = (mar_top.min(mar_bottom) / 2).min(720);
    let type_xml = if emit_next_page_type {
        r#"<w:type w:val="nextPage"/>"#
    } else {
        ""
    };
    let orient_attr = if pg_w > pg_h {
        r#" w:orient="landscape""#
    } else {
        ""
    };
    format!(
        r#"<w:sectPr>{type_xml}<w:pgSz w:w="{pg_w}" w:h="{pg_h}"{orient_attr}/><w:pgMar w:top="{mar_top}" w:right="{mar_right}" w:bottom="{mar_bottom}" w:left="{mar_left}" w:header="{mar_hf}" w:footer="{mar_hf}" w:gutter="0"/></w:sectPr>"#
    )
}

fn build_settings_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    )
}

fn build_styles_xml() -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:eastAsia="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/><w:spacing w:after="120" w:line="276" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/></w:style>"#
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

    xml.push_str(r#"<w:style w:type="paragraph" w:styleId="PdfOcrLayer"><w:name w:val="PDF OCR Layer"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:semiHidden/><w:unhideWhenUsed/><w:pPr><w:spacing w:before="0" w:after="0" w:line="20" w:lineRule="exact"/></w:pPr><w:rPr><w:vanish/><w:sz w:val="2"/><w:szCs w:val="2"/></w:rPr></w:style>"#);
    xml.push_str("</w:styles>");
    xml
}

#[cfg(test)]
mod tests;
