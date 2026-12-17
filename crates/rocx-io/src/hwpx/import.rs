//! Hancom HWPX (KS X 6101 / OWPML) to canonical OOXML package importer.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rocx_contracts::{ImportWarning, ImportWarningKind, ResourceLimits, sanitize_hyperlink_url};
use rocx_layout::{MAX_IMAGE_BYTES, probe_image_natural_size_pt};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_HEADER, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, CONTENT_TYPE_XML, DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
    OoxmlPackage, PIC_NS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, RawXmlElement, RawXmlNode, WML_NS, WP_NS,
    WarningCollector, XmlNamespace, escape_xml, escape_xml_attr, is_valid_xml_text,
    normalize_part_name, parse_i64_bytes, part_name_key, read_xml_bounded, resolve_internal_target,
    write_zip_deterministic,
};

use super::header::{
    HwpxBorderFill, HwpxBorderSide, HwpxHeader, HwpxNumberingLevel, HwpxParaPr, HwpxStyle,
    HwpxTabPr, parse_hwpx_header,
};
use super::package::{HWPX_OPF_NS, HwpxRawArchive, map_store_error, read_hwpx_zip_bounded};
use super::units::{hwpunit_to_emu, hwpunit_to_half_pt, hwpunit_to_twips};
use crate::limits::{
    MAX_HWPX_IMAGES, MAX_HWPX_NESTING_DEPTH, MAX_HWPX_TABLE_COLS, MAX_HWPX_TABLE_ROWS,
};
use crate::{CancellationToken, FormatId, ImportOptions, ImportResult, IoError};

const XML_HEADER: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const HWPML_NS_PREFIX: &str = "http://www.hancom.co.kr/hwpml/";
const HWPX_OPF_NS_SLASH: &str = "http://www.idpf.org/2007/opf/";
const EMU_PER_PT: f64 = 12_700.0;
const DEFAULT_IMAGE_W_EMU: i64 = 1_828_800;
const DEFAULT_IMAGE_H_EMU: i64 = 1_371_600;
const DEFAULT_COL_WIDTH_TWIPS: i32 = 2_400;

#[derive(Debug, Clone)]
struct RelEntry {
    id: String,
    rel_type: &'static str,
    target: String,
    external: bool,
}

#[derive(Debug, Default)]
struct PartRelAlloc {
    next_id: u32,
    entries: Vec<RelEntry>,
}

impl PartRelAlloc {
    fn alloc_rel(&mut self, rel_type: &'static str, target: String, external: bool) -> String {
        self.next_id = self.next_id.saturating_add(1);
        let id = format!("rId{}", self.next_id);
        self.entries.push(RelEntry {
            id: id.clone(),
            rel_type,
            target,
            external,
        });
        id
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn to_xml(&self) -> Result<String, IoError> {
        let mut out = format!(r#"{XML_HEADER}<Relationships xmlns="{OPC_RELS_NS}">"#);
        for entry in &self.entries {
            let esc_t = escape_xml_attr(&entry.target).map_err(map_store_error)?;
            let mode = if entry.external {
                r#" TargetMode="External""#
            } else {
                ""
            };
            let _ = write!(
                out,
                r#"<Relationship Id="{}" Type="{}" Target="{esc_t}"{mode}/>"#,
                entry.id, entry.rel_type
            );
        }
        out.push_str("</Relationships>");
        Ok(out)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelScope {
    Document,
    HeaderFooter,
    Footnote,
    Endnote,
}

#[derive(Debug, Clone)]
struct SectionPageSetup {
    width_twips: i32,
    height_twips: i32,
    landscape: bool,
    mar_top: i32,
    mar_right: i32,
    mar_bottom: i32,
    mar_left: i32,
    mar_header: i32,
    mar_footer: i32,
    mar_gutter: i32,
    col_count: u32,
    col_gap_twips: i32,
    col_equal_width: bool,
    header_refs: Vec<(String, String)>,
    footer_refs: Vec<(String, String)>,
    has_first_hf: bool,
    mirror_margins: bool,
}

impl Default for SectionPageSetup {
    fn default() -> Self {
        Self {
            width_twips: 11_906,
            height_twips: 16_838,
            landscape: false,
            mar_top: 1_440,
            mar_right: 1_440,
            mar_bottom: 1_440,
            mar_left: 1_440,
            mar_header: 720,
            mar_footer: 720,
            mar_gutter: 0,
            col_count: 1,
            col_gap_twips: 720,
            col_equal_width: true,
            header_refs: Vec::new(),
            footer_refs: Vec::new(),
            has_first_hf: false,
            mirror_margins: false,
        }
    }
}

#[derive(Debug, Clone)]
struct NoteItem {
    id: u32,
    body_xml: String,
}

struct HwpxImportCtx<'a> {
    archive: &'a HwpxRawArchive,
    header: &'a HwpxHeader,
    manifest_items: BTreeMap<String, String>,
    limits: &'a ResourceLimits,
    cancel: &'a CancellationToken,
    warnings: WarningCollector,
    style_id_map: BTreeMap<u32, String>,
    num_id_map: BTreeMap<(bool, u32), u32>,
    doc_rels: PartRelAlloc,
    footnote_rels: PartRelAlloc,
    endnote_rels: PartRelAlloc,
    active_hf_rels: Option<(String, PartRelAlloc)>,
    header_parts: Vec<(String, String)>,
    footer_parts: Vec<(String, String)>,
    part_rels: Vec<(String, String)>,
    footnotes: Vec<NoteItem>,
    endnotes: Vec<NoteItem>,
    media_files: Vec<(String, Vec<u8>)>,
    media_by_source: BTreeMap<String, String>,
    media_exts: BTreeSet<(&'static str, &'static str)>,
    next_img_id: u32,
    image_count: usize,
    next_bookmark_id: u32,
    has_even_hf: bool,
    mirror_margins: bool,
    current_part: String,
}

impl<'a> HwpxImportCtx<'a> {
    fn alloc_rel(
        &mut self,
        scope: RelScope,
        rel_type: &'static str,
        target: String,
        external: bool,
    ) -> String {
        match scope {
            RelScope::Document => self.doc_rels.alloc_rel(rel_type, target, external),
            RelScope::Footnote => self.footnote_rels.alloc_rel(rel_type, target, external),
            RelScope::Endnote => self.endnote_rels.alloc_rel(rel_type, target, external),
            RelScope::HeaderFooter => {
                if let Some((_, alloc)) = self.active_hf_rels.as_mut() {
                    alloc.alloc_rel(rel_type, target, external)
                } else {
                    self.doc_rels.alloc_rel(rel_type, target, external)
                }
            }
        }
    }

    fn warn(&mut self, kind: ImportWarningKind, message: impl Into<String>) {
        self.warnings.push(ImportWarning {
            kind,
            part: Some(self.current_part.clone()),
            message: message.into(),
        });
    }
}

mod import_hwpx_package;
pub use self::import_hwpx_package::import_hwpx_to_package;
use self::import_hwpx_package::{
    border_fill_has_visible_border, build_numbering_xml, build_styles_xml, child_elements,
    find_archive_entry, find_child, hwpx_attr, is_hwpx_elem, is_hwpx_ns, parse_bool_flag,
    parse_i64_attr, parse_u32_attr, write_border_edge, write_border_fill_shd,
    write_ppr_for_paragraph,
};

mod char_pr_xml;
use self::char_pr_xml::{translate_block_container, translate_section, write_char_pr_xml};

mod assemble_ooxml_zip;
use self::assemble_ooxml_zip::{
    assemble_ooxml_zip, emit_simple_run_token, emit_text_run, translate_note, translate_pic,
    translate_table, translate_text_elem,
};

struct ActiveHyperlink {
    clean_url: Option<String>,
    runs_xml: String,
}

struct ParaBuilder<'a, 'b> {
    ctx: &'a mut HwpxImportCtx<'b>,
    scope: RelScope,
    depth: usize,
    sec_setup: Option<&'a mut SectionPageSetup>,
    para_pr_id: u32,
    style_id: u32,
    page_break: bool,
    open_p_written: bool,
    has_block_output: bool,
    active_hyperlink: Option<ActiveHyperlink>,
    blocks_out: String,
    runs_out: String,
}

impl<'a, 'b> ParaBuilder<'a, 'b> {
    fn emit_inline_xml(&mut self, xml: &str) {
        if let Some(hl) = self.active_hyperlink.as_mut() {
            hl.runs_xml.push_str(xml);
        } else {
            self.runs_out.push_str(xml);
        }
    }

    fn flush_open_paragraph(&mut self, force_empty: bool) -> Result<(), IoError> {
        self.flush_hyperlink()?;
        if self.runs_out.is_empty() && !force_empty {
            return Ok(());
        }
        self.blocks_out.push_str("<w:p>");
        if !self.open_p_written {
            write_ppr_for_paragraph(
                self.ctx,
                self.para_pr_id,
                self.style_id,
                self.page_break,
                &mut self.blocks_out,
            )?;
            self.open_p_written = true;
        }
        self.blocks_out.push_str(&self.runs_out);
        self.blocks_out.push_str("</w:p>");
        self.runs_out.clear();
        self.has_block_output = true;
        Ok(())
    }

    fn flush_hyperlink(&mut self) -> Result<(), IoError> {
        let Some(hl) = self.active_hyperlink.take() else {
            return Ok(());
        };
        if let Some(clean_url) = hl.clean_url {
            let rel_id =
                self.ctx
                    .alloc_rel(self.scope, REL_TYPE_HYPERLINK, clean_url.clone(), true);
            let _ = write!(self.runs_out, r#"<w:hyperlink r:id="{rel_id}">"#);
            if hl.runs_xml.is_empty() {
                let esc = escape_xml(&clean_url).map_err(map_store_error)?;
                let _ = write!(self.runs_out, "<w:r><w:t>{esc}</w:t></w:r>");
            } else {
                self.runs_out.push_str(&hl.runs_xml);
            }
            self.runs_out.push_str("</w:hyperlink>");
        } else {
            self.runs_out.push_str(&hl.runs_xml);
        }
        Ok(())
    }
}

// ============================================================================
// Tables (<hp:tbl>)
// ============================================================================

#[derive(Debug, Clone)]
struct ParsedCell<'a> {
    col_addr: usize,
    row_addr: usize,
    col_span: usize,
    row_span: usize,
    width_twips: i32,
    border_fill_id: u32,
    margins_twips: Option<(i32, i32, i32, i32)>,
    sub_list: Option<&'a RawXmlElement>,
}

#[derive(Debug, Clone, Copy)]
enum CellSlot {
    Origin(usize),
    VSpanCont { origin_idx: usize, col_span: usize },
    HSpanCovered,
}

struct ParsedTable<'a> {
    num_rows: usize,
    num_cols: usize,
    border_fill_id: u32,
    col_widths_twips: Vec<i32>,
    cells: Vec<ParsedCell<'a>>,
    grid: Vec<Vec<Option<CellSlot>>>,
}

#[cfg(test)]
mod tests;
