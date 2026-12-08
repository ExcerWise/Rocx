//! Intermediate AST and OOXML package builder for WordPerfect (`.wpd`) documents.

use std::fmt::Write as _;

use rocx_contracts::ResourceLimits;
use rocx_store::{
    CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES,
    CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS,
    CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, CONTENT_TYPE_XML, CP_NS, DC_NS,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_CORE_PROPERTIES, REL_TYPE_ENDNOTES,
    REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, WML_NS, WarningCollector, escape_xml,
    escape_xml_attr, is_valid_xml_text, write_zip_deterministic,
};

use crate::IoError;
use crate::limits::{MAX_WPD_TABLE_COLS, MAX_WPD_TABLE_ROWS};

const XML_HEADER: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum WpdAlign {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct WpdCharState {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) underline: bool,
    pub(crate) double_underline: bool,
    pub(crate) strike: bool,
    pub(crate) superscript: bool,
    pub(crate) subscript: bool,
    pub(crate) small_caps: bool,
    pub(crate) color_hex: Option<String>,
    pub(crate) highlight: Option<&'static str>,
    pub(crate) font_name: Option<String>,
    pub(crate) size_hp: Option<u16>,
    pub(crate) size_scale_pct: Option<u16>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct WpdParaState {
    pub(crate) align: WpdAlign,
    pub(crate) left_indent_twips: Option<i32>,
    pub(crate) right_indent_twips: Option<i32>,
    pub(crate) first_indent_twips: Option<i32>,
}

#[derive(Debug, Clone)]
pub(crate) enum WpdInline {
    Text(String, WpdCharState),
    Tab(WpdCharState),
    SoftBreak,
    PageBreak,
    FootnoteRef(u32),
    EndnoteRef(u32),
}

#[derive(Debug, Clone)]
pub(crate) struct WpdParagraph {
    pub(crate) props: WpdParaState,
    pub(crate) items: Vec<WpdInline>,
}

#[derive(Debug, Clone)]
pub(crate) struct WpdTable {
    pub(crate) col_widths_twips: Vec<i32>,
    pub(crate) rows: Vec<Vec<Vec<WpdParagraph>>>,
}

#[derive(Debug, Clone)]
pub(crate) enum WpdBlock {
    Para(WpdParagraph),
    Table(WpdTable),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct WpdMetadata {
    pub(crate) title: Option<String>,
    pub(crate) author: Option<String>,
    pub(crate) subject: Option<String>,
    pub(crate) keywords: Option<String>,
    pub(crate) summary: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct WpdDocumentAst {
    pub(crate) blocks: Vec<WpdBlock>,
    pub(crate) footnotes: Vec<(u32, Vec<WpdBlock>)>,
    pub(crate) endnotes: Vec<(u32, Vec<WpdBlock>)>,
    pub(crate) headers: Vec<Vec<WpdBlock>>,
    pub(crate) footers: Vec<Vec<WpdBlock>>,
    pub(crate) metadata: WpdMetadata,
}

/// Incremental document builder shared between WP5 and WP6+ decoders.
pub(crate) struct WpdStreamBuilder {
    pub(crate) blocks: Vec<WpdBlock>,
    pub(crate) cur_para: WpdParaState,
    pub(crate) cur_char: WpdCharState,
    pub(crate) cur_items: Vec<WpdInline>,
    text_buf: String,
    text_buf_char: Option<WpdCharState>,
    active_table: Option<ActiveWpdTable>,
}

struct ActiveWpdTable {
    col_widths_twips: Vec<i32>,
    rows: Vec<Vec<Vec<WpdParagraph>>>,
    cur_row: Vec<Vec<WpdParagraph>>,
    cur_cell: Vec<WpdParagraph>,
}

impl WpdStreamBuilder {
    pub(crate) fn new() -> Self {
        Self {
            blocks: Vec::new(),
            cur_para: WpdParaState::default(),
            cur_char: WpdCharState::default(),
            cur_items: Vec::new(),
            text_buf: String::new(),
            text_buf_char: None,
            active_table: None,
        }
    }

    pub(crate) fn push_char(&mut self, ch: char) {
        if self.text_buf_char.as_ref() != Some(&self.cur_char) {
            self.flush_text();
            self.text_buf_char = Some(self.cur_char.clone());
        }
        self.text_buf.push(ch);
    }

    pub(crate) fn push_inline(&mut self, item: WpdInline) {
        self.flush_text();
        self.cur_items.push(item);
    }

    pub(crate) fn flush_text(&mut self) {
        if self.text_buf.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.text_buf);
        let ch = self.text_buf_char.take().unwrap_or_default();
        self.cur_items.push(WpdInline::Text(text, ch));
    }

    pub(crate) fn end_paragraph(&mut self) {
        self.flush_text();
        let para = WpdParagraph {
            props: self.cur_para.clone(),
            items: std::mem::take(&mut self.cur_items),
        };
        if let Some(tbl) = &mut self.active_table {
            tbl.cur_cell.push(para);
        } else {
            self.blocks.push(WpdBlock::Para(para));
        }
    }

    pub(crate) fn begin_table(&mut self, col_widths_twips: Vec<i32>) {
        if self.active_table.is_some() {
            self.end_table();
        }
        self.flush_text();
        if !self.cur_items.is_empty() {
            self.end_paragraph();
        }
        self.active_table = Some(ActiveWpdTable {
            col_widths_twips,
            rows: Vec::new(),
            cur_row: Vec::new(),
            cur_cell: Vec::new(),
        });
    }

    pub(crate) fn next_table_cell(&mut self) {
        self.flush_text();
        if self.active_table.is_none() {
            return;
        }
        if !self.cur_items.is_empty()
            || self
                .active_table
                .as_ref()
                .is_some_and(|t| t.cur_cell.is_empty())
        {
            let para = WpdParagraph {
                props: self.cur_para.clone(),
                items: std::mem::take(&mut self.cur_items),
            };
            if let Some(tbl) = &mut self.active_table {
                tbl.cur_cell.push(para);
            }
        }
        if let Some(tbl) = &mut self.active_table
            && tbl.cur_row.len() < MAX_WPD_TABLE_COLS
        {
            tbl.cur_row.push(std::mem::take(&mut tbl.cur_cell));
        }
    }

    pub(crate) fn next_table_row(&mut self) {
        self.next_table_cell();
        if let Some(tbl) = &mut self.active_table
            && !tbl.cur_row.is_empty()
            && tbl.rows.len() < MAX_WPD_TABLE_ROWS
        {
            tbl.rows.push(std::mem::take(&mut tbl.cur_row));
        }
    }

    pub(crate) fn end_table(&mut self) {
        self.flush_text();
        let Some(mut tbl) = self.active_table.take() else {
            return;
        };
        if !self.cur_items.is_empty() {
            tbl.cur_cell.push(WpdParagraph {
                props: self.cur_para.clone(),
                items: std::mem::take(&mut self.cur_items),
            });
        }
        if !tbl.cur_cell.is_empty() && tbl.cur_row.len() < MAX_WPD_TABLE_COLS {
            tbl.cur_row.push(tbl.cur_cell);
        }
        if !tbl.cur_row.is_empty() && tbl.rows.len() < MAX_WPD_TABLE_ROWS {
            tbl.rows.push(tbl.cur_row);
        }
        if !tbl.rows.is_empty() {
            self.blocks.push(WpdBlock::Table(WpdTable {
                col_widths_twips: tbl.col_widths_twips,
                rows: tbl.rows,
            }));
        }
    }

    pub(crate) fn finish(mut self) -> Vec<WpdBlock> {
        self.flush_text();
        if self.active_table.is_some() {
            self.end_table();
        }
        if !self.cur_items.is_empty() || self.blocks.is_empty() {
            self.end_paragraph();
        }
        self.blocks
    }
}

pub(crate) fn build_ooxml_from_wpd(
    ast: &WpdDocumentAst,
    limits: &ResourceLimits,
    warnings: &mut WarningCollector,
) -> Result<OoxmlPackage, IoError> {
    let body_xml = render_blocks(&ast.blocks)?;
    let footnotes_xml = render_notes_xml(&ast.footnotes, false)?;
    let endnotes_xml = render_notes_xml(&ast.endnotes, true)?;
    let header_xml = ast
        .headers
        .first()
        .map(|b| render_header_footer(b, "hdr"))
        .transpose()?;
    let footer_xml = ast
        .footers
        .first()
        .map(|b| render_header_footer(b, "ftr"))
        .transpose()?;
    let core_xml = build_core_xml(&ast.metadata)?;

    let mut doc_rels = vec![
        ("rId1".to_owned(), REL_TYPE_STYLES, "styles.xml".to_owned()),
        (
            "rId2".to_owned(),
            REL_TYPE_SETTINGS,
            "settings.xml".to_owned(),
        ),
    ];
    let mut next_rid = 3u32;
    let mut hdr_rid = None;
    let mut ftr_rid = None;

    if header_xml.is_some() {
        let id = format!("rId{next_rid}");
        next_rid += 1;
        doc_rels.push((id.clone(), REL_TYPE_HEADER, "header1.xml".to_owned()));
        hdr_rid = Some(id);
    }
    if footer_xml.is_some() {
        let id = format!("rId{next_rid}");
        next_rid += 1;
        doc_rels.push((id.clone(), REL_TYPE_FOOTER, "footer1.xml".to_owned()));
        ftr_rid = Some(id);
    }
    if footnotes_xml.is_some() {
        let id = format!("rId{next_rid}");
        next_rid += 1;
        doc_rels.push((id, REL_TYPE_FOOTNOTES, "footnotes.xml".to_owned()));
    }
    if endnotes_xml.is_some() {
        let id = format!("rId{next_rid}");
        doc_rels.push((id, REL_TYPE_ENDNOTES, "endnotes.xml".to_owned()));
    }

    let mut sect_pr = String::from("<w:sectPr>");
    if let Some(id) = hdr_rid {
        let _ = write!(
            sect_pr,
            r#"<w:headerReference w:type="default" r:id="{id}"/>"#
        );
    }
    if let Some(id) = ftr_rid {
        let _ = write!(
            sect_pr,
            r#"<w:footerReference w:type="default" r:id="{id}"/>"#
        );
    }
    sect_pr.push_str(
        r#"<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#,
    );

    let doc_xml = format!(
        r#"{XML_HEADER}<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}{sect_pr}</w:body></w:document>"#
    );
    let styles_xml = format!(
        r#"{XML_HEADER}<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"{XML_HEADER}<w:settings xmlns:w="{WML_NS}"/>"#);

    let mut doc_rels_xml = format!(r#"{XML_HEADER}<Relationships xmlns="{OPC_RELS_NS}">"#);
    for (id, ty, target) in &doc_rels {
        let _ = write!(
            doc_rels_xml,
            r#"<Relationship Id="{id}" Type="{ty}" Target="{target}"/>"#
        );
    }
    doc_rels_xml.push_str("</Relationships>");

    let mut root_rels_xml = format!(
        r#"{XML_HEADER}<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>"#
    );
    if core_xml.is_some() {
        let _ = write!(
            root_rels_xml,
            r#"<Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>"#
        );
    }
    root_rels_xml.push_str("</Relationships>");

    let mut ct_xml = format!(
        r#"{XML_HEADER}<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    if footnotes_xml.is_some() {
        let _ = write!(
            ct_xml,
            r#"<Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>"#
        );
    }
    if endnotes_xml.is_some() {
        let _ = write!(
            ct_xml,
            r#"<Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/>"#
        );
    }
    if header_xml.is_some() {
        let _ = write!(
            ct_xml,
            r#"<Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>"#
        );
    }
    if footer_xml.is_some() {
        let _ = write!(
            ct_xml,
            r#"<Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/>"#
        );
    }
    if core_xml.is_some() {
        let _ = write!(
            ct_xml,
            r#"<Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>"#
        );
    }
    ct_xml.push_str("</Types>");

    let mut entries = vec![
        ("[Content_Types].xml".to_owned(), ct_xml.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels_xml.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels_xml.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.into_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
    ];
    if let Some(ftn) = footnotes_xml {
        entries.push(("word/footnotes.xml".to_owned(), ftn.into_bytes()));
    }
    if let Some(edn) = endnotes_xml {
        entries.push(("word/endnotes.xml".to_owned(), edn.into_bytes()));
    }
    if let Some(hdr) = header_xml {
        entries.push(("word/header1.xml".to_owned(), hdr.into_bytes()));
    }
    if let Some(ftr) = footer_xml {
        entries.push(("word/footer1.xml".to_owned(), ftr.into_bytes()));
    }
    if let Some(core) = core_xml {
        entries.push(("docProps/core.xml".to_owned(), core.into_bytes()));
    }

    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip_bytes = write_zip_deterministic(&borrowed)?;
    let (pkg, store_warnings) = OoxmlPackage::from_bytes(&zip_bytes, limits)?;
    for w in store_warnings {
        warnings.push(w);
    }
    Ok(pkg)
}

fn render_blocks(blocks: &[WpdBlock]) -> Result<String, IoError> {
    let mut out = String::new();
    for block in blocks {
        match block {
            WpdBlock::Para(p) => render_para(p, &mut out)?,
            WpdBlock::Table(t) => render_table(t, &mut out)?,
        }
    }
    Ok(out)
}

fn render_table(table: &WpdTable, out: &mut String) -> Result<(), IoError> {
    let cols = table
        .rows
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(1)
        .clamp(1, MAX_WPD_TABLE_COLS);
    out.push_str("<w:tbl><w:tblPr><w:tblBorders><w:top w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:left w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:right w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/></w:tblBorders></w:tblPr><w:tblGrid>");
    for c in 0..cols {
        let w = table
            .col_widths_twips
            .get(c)
            .copied()
            .unwrap_or(2400)
            .max(180);
        let _ = write!(out, r#"<w:gridCol w:w="{w}"/>"#);
    }
    out.push_str("</w:tblGrid>");
    for row in &table.rows {
        out.push_str("<w:tr>");
        for c in 0..cols {
            let w = table
                .col_widths_twips
                .get(c)
                .copied()
                .unwrap_or(2400)
                .max(180);
            let _ = write!(
                out,
                r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/></w:tcPr>"#
            );
            if let Some(cell) = row.get(c)
                && !cell.is_empty()
            {
                for p in cell {
                    render_para(p, out)?;
                }
            } else {
                out.push_str("<w:p/>");
            }
            out.push_str("</w:tc>");
        }
        out.push_str("</w:tr>");
    }
    out.push_str("</w:tbl>");
    Ok(())
}

fn render_para(p: &WpdParagraph, out: &mut String) -> Result<(), IoError> {
    out.push_str("<w:p>");
    if p.props.align != WpdAlign::Left
        || p.props.left_indent_twips.is_some()
        || p.props.right_indent_twips.is_some()
        || p.props.first_indent_twips.is_some()
    {
        out.push_str("<w:pPr>");
        if p.props.left_indent_twips.is_some()
            || p.props.right_indent_twips.is_some()
            || p.props.first_indent_twips.is_some()
        {
            out.push_str("<w:ind");
            if let Some(l) = p.props.left_indent_twips {
                let _ = write!(out, r#" w:left="{l}""#);
            }
            if let Some(r) = p.props.right_indent_twips {
                let _ = write!(out, r#" w:right="{r}""#);
            }
            if let Some(f) = p.props.first_indent_twips {
                let _ = write!(out, r#" w:firstLine="{f}""#);
            }
            out.push_str("/>");
        }
        let jc = match p.props.align {
            WpdAlign::Left => None,
            WpdAlign::Center => Some("center"),
            WpdAlign::Right => Some("right"),
            WpdAlign::Justify => Some("both"),
        };
        if let Some(val) = jc {
            let _ = write!(out, r#"<w:jc w:val="{val}"/>"#);
        }
        out.push_str("</w:pPr>");
    }

    for item in &p.items {
        match item {
            WpdInline::Text(text, ch) => {
                let clean = sanitize_xml_text(text);
                if clean.is_empty() {
                    continue;
                }
                out.push_str("<w:r>");
                write_rpr(ch, out);
                let esc = escape_xml(&clean)?;
                let _ = write!(out, r#"<w:t xml:space="preserve">{esc}</w:t></w:r>"#);
            }
            WpdInline::Tab(ch) => {
                out.push_str("<w:r>");
                write_rpr(ch, out);
                out.push_str("<w:tab/></w:r>");
            }
            WpdInline::SoftBreak => out.push_str("<w:r><w:br/></w:r>"),
            WpdInline::PageBreak => out.push_str(r#"<w:r><w:br w:type="page"/></w:r>"#),
            WpdInline::FootnoteRef(id) => {
                let _ = write!(out, r#"<w:r><w:footnoteReference w:id="{id}"/></w:r>"#);
            }
            WpdInline::EndnoteRef(id) => {
                let _ = write!(out, r#"<w:r><w:endnoteReference w:id="{id}"/></w:r>"#);
            }
        }
    }
    out.push_str("</w:p>");
    Ok(())
}

fn write_rpr(ch: &WpdCharState, out: &mut String) {
    let effective_hp = match (ch.size_hp, ch.size_scale_pct) {
        (Some(hp), Some(pct)) => Some((u32::from(hp) * u32::from(pct) / 100).max(8) as u16),
        (Some(hp), None) => Some(hp),
        (None, Some(pct)) => Some((24u32 * u32::from(pct) / 100).max(8) as u16),
        (None, None) => None,
    };
    if !ch.bold
        && !ch.italic
        && !ch.underline
        && !ch.double_underline
        && !ch.strike
        && !ch.superscript
        && !ch.subscript
        && !ch.small_caps
        && ch.color_hex.is_none()
        && ch.highlight.is_none()
        && ch.font_name.is_none()
        && effective_hp.is_none()
    {
        return;
    }
    out.push_str("<w:rPr>");
    if let Some(font) = &ch.font_name
        && let Ok(esc) = escape_xml_attr(font)
    {
        let _ = write!(out, r#"<w:rFonts w:ascii="{esc}" w:hAnsi="{esc}"/>"#);
    }
    if ch.bold {
        out.push_str("<w:b/>");
    }
    if ch.italic {
        out.push_str("<w:i/>");
    }
    if ch.small_caps {
        out.push_str("<w:smallCaps/>");
    }
    if ch.strike {
        out.push_str("<w:strike/>");
    }
    if let Some(hex) = &ch.color_hex {
        let _ = write!(out, r#"<w:color w:val="{hex}"/>"#);
    }
    if let Some(hl) = ch.highlight {
        let _ = write!(out, r#"<w:highlight w:val="{hl}"/>"#);
    }
    if let Some(hp) = effective_hp {
        let _ = write!(out, r#"<w:sz w:val="{hp}"/><w:szCs w:val="{hp}"/>"#);
    }
    if ch.double_underline {
        out.push_str(r#"<w:u w:val="double"/>"#);
    } else if ch.underline {
        out.push_str(r#"<w:u w:val="single"/>"#);
    }
    if ch.superscript {
        out.push_str(r#"<w:vertAlign w:val="superscript"/>"#);
    } else if ch.subscript {
        out.push_str(r#"<w:vertAlign w:val="subscript"/>"#);
    }
    out.push_str("</w:rPr>");
}

fn render_notes_xml(
    notes: &[(u32, Vec<WpdBlock>)],
    is_endnote: bool,
) -> Result<Option<String>, IoError> {
    if notes.is_empty() {
        return Ok(None);
    }
    let root_tag = if is_endnote { "endnotes" } else { "footnotes" };
    let item_tag = if is_endnote { "endnote" } else { "footnote" };
    let mut out = format!(r#"{XML_HEADER}<w:{root_tag} xmlns:w="{WML_NS}">"#);
    for (id, blocks) in notes {
        let inner = render_blocks(blocks)?;
        let _ = write!(out, r#"<w:{item_tag} w:id="{id}">{inner}</w:{item_tag}>"#);
    }
    let _ = write!(out, "</w:{root_tag}>");
    Ok(Some(out))
}

fn render_header_footer(blocks: &[WpdBlock], tag: &str) -> Result<String, IoError> {
    let inner = render_blocks(blocks)?;
    Ok(format!(
        r#"{XML_HEADER}<w:{tag} xmlns:w="{WML_NS}">{inner}</w:{tag}>"#
    ))
}

fn build_core_xml(meta: &WpdMetadata) -> Result<Option<String>, IoError> {
    if meta.title.is_none()
        && meta.author.is_none()
        && meta.subject.is_none()
        && meta.keywords.is_none()
        && meta.summary.is_none()
    {
        return Ok(None);
    }
    let mut out =
        format!(r#"{XML_HEADER}<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}">"#);
    for (tag, val) in [
        ("dc:title", meta.title.as_deref()),
        ("dc:creator", meta.author.as_deref()),
        ("dc:subject", meta.subject.as_deref()),
        ("cp:keywords", meta.keywords.as_deref()),
        ("dc:description", meta.summary.as_deref()),
    ] {
        if let Some(v) = val {
            let clean = sanitize_xml_text(v);
            if !clean.is_empty() {
                let esc = escape_xml(&clean)?;
                let _ = write!(out, "<{tag}>{esc}</{tag}>");
            }
        }
    }
    out.push_str("</cp:coreProperties>");
    Ok(Some(out))
}

fn sanitize_xml_text(s: &str) -> String {
    if is_valid_xml_text(s) {
        return s.to_owned();
    }
    s.chars()
        .filter(|&c| {
            matches!(
                c,
                '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}'
            )
        })
        .collect()
}
