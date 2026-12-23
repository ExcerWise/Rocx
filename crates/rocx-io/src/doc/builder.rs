//! OOXML package assembly for decoded binary `.doc` stories, tables, lists, notes, and media.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rocx_contracts::{ImportWarning, ImportWarningKind, ResourceLimits, sanitize_hyperlink_url};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_DOCUMENT_MAIN,
    CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER,
    CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    CONTENT_TYPE_XML, CP_NS, DC_NS, DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
    PIC_NS, REL_TYPE_COMMENTS, REL_TYPE_CORE_PROPERTIES, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER,
    REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_NUMBERING,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, WML_NS, WP_NS,
    WarningCollector, XSI_NS, escape_xml, escape_xml_attr, is_valid_xml_text,
    write_zip_deterministic,
};

use crate::doc::fib::WordFib;
use crate::doc::media::{DocCoreMetadata, extract_inline_image};
use crate::doc::sprm::{
    DocCharProps, DocDocumentProps, DocFormattingCatalog, DocListLevel, DocParaProps,
    DocSectionProps,
};
use crate::doc::text::{DocTextStream, decode_utf16_slice, parse_plcf};
use crate::limits::{MAX_DOC_TABLE_COLS, MAX_DOC_TABLE_ROWS};
use crate::{CancellationToken, IoError};

const XML_HEADER: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;

pub(crate) struct DocBuildInput<'a> {
    pub(crate) fib: &'a WordFib,
    pub(crate) table: &'a [u8],
    pub(crate) data_stream: &'a [u8],
    pub(crate) text: &'a DocTextStream,
    pub(crate) fmt: &'a DocFormattingCatalog,
    pub(crate) meta: &'a DocCoreMetadata,
    pub(crate) limits: &'a ResourceLimits,
    pub(crate) cancel: &'a CancellationToken,
}

#[derive(Default, Clone, Copy)]
struct ContentTypesFlags {
    has_num: bool,
    has_ftn: bool,
    has_edn: bool,
    has_cmt: bool,
    has_hdr: bool,
    has_ftr: bool,
    has_core: bool,
}

struct DocBuilderCtx<'a> {
    text: &'a DocTextStream,
    fmt: &'a DocFormattingCatalog,
    data_stream: &'a [u8],
    limits: &'a ResourceLimits,
    cancel: &'a CancellationToken,
    warnings: &'a mut WarningCollector,
    doc_rels: Vec<(String, String, String, bool)>,
    part_rels: BTreeMap<&'static str, Vec<(String, String, String, bool)>>,
    active_part: &'static str,
    media_files: Vec<(String, Vec<u8>)>,
    media_exts: BTreeSet<(&'static str, &'static str)>,
    extracted_pics: BTreeMap<u32, (String, i64, i64)>,
    next_rel_id: u32,
    next_img_id: u32,
    footnote_cps: BTreeMap<u32, String>,
    endnote_cps: BTreeMap<u32, String>,
    comment_cps: BTreeMap<u32, String>,
    note_seq: u32,
}

impl<'a> DocBuilderCtx<'a> {
    fn alloc_rel(&mut self, rel_type: &str, target: String, external: bool) -> String {
        self.next_rel_id = self.next_rel_id.saturating_add(1);
        let id = format!("rId{}", self.next_rel_id);
        self.doc_rels
            .push((id.clone(), rel_type.to_owned(), target, external));
        id
    }

    fn alloc_story_rel(&mut self, rel_type: &str, target: String, external: bool) -> String {
        if self.active_part == "document.xml" {
            return self.alloc_rel(rel_type, target, external);
        }
        self.next_rel_id = self.next_rel_id.saturating_add(1);
        let id = format!("rId{}", self.next_rel_id);
        self.part_rels.entry(self.active_part).or_default().push((
            id.clone(),
            rel_type.to_owned(),
            target,
            external,
        ));
        id
    }
}

#[derive(Debug, Clone)]
struct DocParagraph {
    para_props: DocParaProps,
    mark_chp: Option<DocCharProps>,
    ends_cell: bool,
    sect_pr: Option<DocSectionProps>,
    runs: Vec<DocInlineItem>,
}

struct SectionHdrFtr<'a> {
    header_rid: Option<&'a str>,
    footer_rid: Option<&'a str>,
    consumed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DocBreakKind {
    Line,
    Page,
    Column,
}

#[derive(Debug, Clone)]
enum DocInlineItem {
    Text {
        text: String,
        chp: DocCharProps,
    },
    Break(DocBreakKind),
    Tab {
        chp: DocCharProps,
    },
    Hyperlink {
        rel_id: String,
        runs: Vec<(String, DocCharProps)>,
    },
    Image {
        rel_id: String,
        width_emu: i64,
        height_emu: i64,
        pic_id: u32,
    },
    NoteRef {
        is_endnote: bool,
        id: u32,
    },
    CommentRef {
        id: u32,
    },
}

mod one_paragraph;
pub(crate) use self::one_paragraph::build_ooxml_from_doc;
use self::one_paragraph::para_table_depth;

mod frame_pr_xml;
#[cfg(test)]
use self::frame_pr_xml::write_ppr_xml_with_bidi;
#[cfg(test)]
use self::frame_pr_xml::write_tblp_pr_xml;
use self::frame_pr_xml::{render_paragraph, render_table_group_at_depth, write_style_ppr_xml};

mod xml;
use self::xml::{
    build_content_types_xml, build_core_xml, build_doc_rels_xml, build_numbering_xml,
    build_root_rels_xml, build_settings_xml, build_style_id_map, build_styles_xml,
    wrap_document_xml, write_drawing_run, write_ind_xml, write_rpr_xml, write_sect_pr_xml,
    write_tabs_xml, write_text_run,
};

#[derive(Default)]
struct FieldState {
    in_instr: bool,
    instr: String,
    display_runs: Vec<(String, DocCharProps)>,
}

const MAX_DOC_NESTED_TABLE_DEPTH: u32 = 8;

#[derive(Clone, Copy)]
struct TableRenderCtx<'a> {
    style_ids: &'a BTreeMap<u16, String>,
    fmt: &'a DocFormattingCatalog,
    depth: u32,
}

struct DocTableRow<'a> {
    cells: Vec<Vec<&'a DocParagraph>>,
    edges: Vec<i32>,
    row_height_twips: Option<i16>,
    cant_split: bool,
    is_header: bool,
    autofit: bool,
    bidi_visual: bool,
    dxa_gap_half: Option<i16>,
    table_cell_margins: crate::doc::sprm::DocCellMargins,
    jc: Option<u8>,
    table_float: crate::doc::sprm::DocTableFloatProps,
    cell_props: Vec<crate::doc::sprm::DocTableCellProps>,
}

#[cfg(test)]
fn render_table_group(
    paras: &[DocParagraph],
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
    fmt: &DocFormattingCatalog,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let style_ids = build_style_id_map(styles);
    let para_refs: Vec<&DocParagraph> = paras.iter().collect();
    let ctx = TableRenderCtx {
        style_ids: &style_ids,
        fmt,
        depth: 1,
    };
    render_table_group_at_depth(&para_refs, &ctx, out, warnings)
}

#[cfg(test)]
fn write_ppr_xml(
    pp: &DocParaProps,
    style_ids: &BTreeMap<u16, String>,
    sect_pr: Option<&DocSectionProps>,
    sec_hdr_ftr: Option<&mut SectionHdrFtr<'_>>,
    out: &mut String,
) {
    write_ppr_xml_with_bidi(pp, style_ids, false, sect_pr, sec_hdr_ftr, "", out);
}

#[cfg(test)]
mod tests;
