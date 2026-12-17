//! Canonical OOXML package to Hancom HWPX (KS X 6101 / OWPML) exporter.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

use rocx_contracts::{
    ImportWarning, ImportWarningKind, PartId, ResourceLimits, sanitize_hyperlink_url,
};
use rocx_layout::{
    CompatibilityProfile, HighlightColor, LineSpacingRule, ParagraphAlignment, ResolvedBorderEdge,
    ResolvedParagraphStyle, ResolvedRunStyle, RgbColor, StyleCascade, TabStopAlignment,
    TabStopLeader, TableCellStyleContext, TableLookFlags, ThemeCatalog, UnderlineStyle,
    VerticalAlign, probe_image_natural_size_pt,
};
use rocx_store::{
    MAX_MCE_DEPTH, MceContext, MceScope, OoxmlElement, OoxmlNode, OoxmlPackage, REL_TYPE_ENDNOTES,
    REL_TYPE_FOOTNOTES, REL_TYPE_NUMBERING, TargetMode, WarningCollector, XmlNamespace, escape_xml,
    escape_xml_attr, list_styles, resolve_internal_target, settings_part_id,
};
use sha2::{Digest, Sha256};

use super::header::{
    HwpxBorderFill, HwpxBorderSide, HwpxBullet, HwpxCharPr, HwpxHeaderBuilder, HwpxNumbering,
    HwpxNumberingLevel, HwpxParaPr, HwpxStyle, HwpxTabItem, HwpxTabPr,
};
use super::package::{
    HWPX_HC_NS, HWPX_HH_NS, HWPX_HP_NS, HWPX_HS_NS, HWPX_OPF_NS, HwpxWriteEntry, map_store_error,
    write_hwpx_zip,
};
use super::units::{emu_to_hwpunit, twips_to_hwpunit};
use crate::limits::{
    MAX_HWPX_IMAGES, MAX_HWPX_NESTING_DEPTH, MAX_HWPX_SECTIONS, MAX_HWPX_TABLE_COLS,
    MAX_HWPX_TABLE_ROWS,
};
use crate::{CancellationToken, ExportArtifact, ExportContext, ExportOptions, FormatId, IoError};

const HWPX_VERSION_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
    "<hv:HCFVersion xmlns:hv=\"http://www.hancom.co.kr/hwpml/2011/version\" ",
    "tagetApplication=\"WORDPROCESSOR\" application=\"Hancom Office Hangul\" ",
    "appVersion=\"11, 0, 0, 0\" os=\"1\" xmlVersion=\"1.4\" ",
    "major=\"5\" minor=\"1\" micro=\"0\" buildNumber=\"0\"/>\n",
);

const HWPX_CONTAINER_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
    "<ocf:container xmlns:ocf=\"urn:oasis:names:tc:opendocument:xmlns:container\" ",
    "xmlns:hpf=\"http://www.hancom.co.kr/schema/2011/hpf\">\n",
    "  <ocf:rootfiles>\n",
    "    <ocf:rootfile full-path=\"Contents/content.hpf\" ",
    "media-type=\"application/hwpml-package+xml\"/>\n",
    "  </ocf:rootfiles>\n",
    "</ocf:container>\n",
);

const DEFAULT_FONT_EA: &str = "Malgun Gothic";
const DEFAULT_FONT_LATIN: &str = "Calibri";
const DEFAULT_COL_WIDTH_TWIPS: i32 = 2_400;
const DEFAULT_CELL_MARGIN_HU: i64 = 100;
const DEFAULT_PIC_W_HU: i64 = 14_400;
const DEFAULT_PIC_H_HU: i64 = 10_800;
const EMU_PER_PT: f64 = 12_700.0;

#[derive(Debug, Clone)]
struct StoredBinData {
    item_id: String,
    archive_path: String,
    hpf_href: String,
    mime: &'static str,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
struct RegisteredHwpxMedia {
    item_id: String,
    natural_pt: Option<(f64, f64)>,
}

#[derive(Debug, Default)]
struct HwpxMediaRegistry {
    by_digest_and_ext: BTreeMap<String, String>,
    entries: Vec<StoredBinData>,
}

impl HwpxMediaRegistry {
    fn register_part(
        &mut self,
        ctx: &MediaRegisterArgs<'_>,
        part_id: &PartId,
        warnings: &mut WarningCollector,
    ) -> Result<Option<RegisteredHwpxMedia>, IoError> {
        ctx.cancel.check()?;
        let Some(bytes) = ctx.pkg.raw_part(part_id) else {
            warn_loss(
                warnings,
                Some(part_id.as_str()),
                format!("referenced image part `{}` not found", part_id.as_str()),
            );
            return Ok(None);
        };
        if bytes.len() > ctx.max_part_bytes {
            warn_loss_kind(
                warnings,
                Some(part_id.as_str()),
                ImportWarningKind::Truncated,
                format!(
                    "image `{}` exceeds maximum part size limit",
                    part_id.as_str()
                ),
            );
            return Ok(None);
        }
        let Some((ext, mime)) = classify_raster_media(bytes, part_id.as_str()) else {
            warn_loss(
                warnings,
                Some(part_id.as_str()),
                format!(
                    "omitted unsupported non-raster image `{}`",
                    part_id.as_str()
                ),
            );
            return Ok(None);
        };

        let natural_pt = probe_image_natural_size_pt(bytes, Some(mime));
        let digest = sha256_hex(bytes);
        let key = format!("{digest}:{ext}");
        if let Some(existing_id) = self.by_digest_and_ext.get(&key) {
            return Ok(Some(RegisteredHwpxMedia {
                item_id: existing_id.clone(),
                natural_pt,
            }));
        }

        if self.entries.len() >= MAX_HWPX_IMAGES {
            return Err(IoError::LimitExceeded(format!(
                "HWPX image count exceeds MAX_HWPX_IMAGES {MAX_HWPX_IMAGES}"
            )));
        }

        let seq = self.entries.len() + 1;
        let item_id = format!("BIN{seq:04}");
        let archive_path = format!("BinData/{item_id}.{ext}");
        let hpf_href = format!("../BinData/{item_id}.{ext}");
        self.by_digest_and_ext.insert(key, item_id.clone());
        self.entries.push(StoredBinData {
            item_id: item_id.clone(),
            archive_path,
            hpf_href,
            mime,
            bytes: bytes.to_vec(),
        });
        Ok(Some(RegisteredHwpxMedia {
            item_id,
            natural_pt,
        }))
    }
}

struct MediaRegisterArgs<'a> {
    pkg: &'a OoxmlPackage,
    max_part_bytes: usize,
    cancel: &'a CancellationToken,
}

#[derive(Debug, Clone, Default)]
struct HeaderFooterSlots {
    default: Option<PartId>,
    first: Option<PartId>,
    even: Option<PartId>,
}

#[derive(Debug, Clone)]
struct SectionPageSpec {
    width_hu: i64,
    height_hu: i64,
    landscape: bool,
    mar_top_hu: i64,
    mar_right_hu: i64,
    mar_bottom_hu: i64,
    mar_left_hu: i64,
    mar_header_hu: i64,
    mar_footer_hu: i64,
    mar_gutter_hu: i64,
    col_count: u32,
    col_gap_hu: i64,
    col_equal: bool,
    headers: HeaderFooterSlots,
    footers: HeaderFooterSlots,
}

impl Default for SectionPageSpec {
    fn default() -> Self {
        Self {
            width_hu: twips_to_hwpunit(11_906),
            height_hu: twips_to_hwpunit(16_838),
            landscape: false,
            mar_top_hu: twips_to_hwpunit(1_440),
            mar_right_hu: twips_to_hwpunit(1_440),
            mar_bottom_hu: twips_to_hwpunit(1_440),
            mar_left_hu: twips_to_hwpunit(1_440),
            mar_header_hu: twips_to_hwpunit(720),
            mar_footer_hu: twips_to_hwpunit(720),
            mar_gutter_hu: 0,
            col_count: 1,
            col_gap_hu: twips_to_hwpunit(720),
            col_equal: true,
            headers: HeaderFooterSlots::default(),
            footers: HeaderFooterSlots::default(),
        }
    }
}

struct BodySection<'a> {
    spec: SectionPageSpec,
    blocks: Vec<(&'a OoxmlElement, MceScope)>,
}

struct HwpxExportCtx<'a> {
    pkg: &'a OoxmlPackage,
    doc_part: PartId,
    theme: ThemeCatalog,
    cascade: StyleCascade,
    header: HwpxHeaderBuilder,
    style_id_map: BTreeMap<String, u32>,
    num_map: BTreeMap<String, (bool, u32)>,
    media: HwpxMediaRegistry,
    footnotes: BTreeMap<String, &'a OoxmlElement>,
    endnotes: BTreeMap<String, &'a OoxmlElement>,
    footnotes_part: PartId,
    endnotes_part: PartId,
    mirror_margins: bool,
    next_para_id: u32,
    next_obj_id: u32,
    next_field_id: u32,
    next_note_num: u32,
    note_depth: usize,
    table_depth: usize,
    limits: &'a ResourceLimits,
    cancel: &'a CancellationToken,
    warnings: WarningCollector,
}

impl<'a> HwpxExportCtx<'a> {
    fn next_para_id(&mut self) -> u32 {
        self.next_para_id = self.next_para_id.saturating_add(1);
        self.next_para_id
    }

    fn next_obj_id(&mut self) -> u32 {
        self.next_obj_id = self.next_obj_id.saturating_add(1);
        self.next_obj_id
    }

    fn next_field_id(&mut self) -> u32 {
        self.next_field_id = self.next_field_id.saturating_add(1);
        self.next_field_id
    }

    fn next_note_num(&mut self) -> u32 {
        self.next_note_num = self.next_note_num.saturating_add(1);
        self.next_note_num
    }
}

mod export_document_hwpx;
pub use self::export_document_hwpx::export_document_to_hwpx;
use self::export_document_hwpx::{
    child_elements, collect_text, esc_attr_val, esc_text_val, find_related_part, find_wml_child,
    intern_char_pr_resolved, intern_para_pr_resolved, parse_i64_attr_any, parse_wml_i32,
    parse_wml_u32, resolve_rel_target, rgb_to_hex, warn_loss, warn_loss_kind, wml_on_off,
};

mod export_operations;
use self::export_operations::{
    export_paragraph, export_story_children, index_notes, render_section_xml, split_body_sections,
};

mod export_table;
use self::export_table::{
    build_content_hpf_xml, classify_raster_media, emit_hwpx_text, export_note_ref,
    export_table_paragraph, export_w_drawing, sha256_hex,
};

#[derive(Debug, Clone)]
struct RawNumLvl {
    ilvl: u8,
    start: u32,
    num_fmt: String,
    lvl_text: String,
    align: String,
}

// ============================================================================
// Tables (<w:tbl> -> <hp:tbl>)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VMergeKind {
    None,
    Restart,
    Continue,
}

struct PlannedCell<'a> {
    elem: &'a OoxmlElement,
    mce_scope: MceScope,
    col_start: usize,
    grid_span: usize,
    row_span: usize,
    is_covered_vmerge: bool,
    last_extended_row: Option<usize>,
}

struct PlannedRow<'a> {
    height_hu: i64,
    is_header: bool,
    cells: Vec<PlannedCell<'a>>,
}

#[derive(Debug, Clone, Default)]
struct TableBorderBox {
    top: HwpxBorderSide,
    left: HwpxBorderSide,
    bottom: HwpxBorderSide,
    right: HwpxBorderSide,
    inside_h: HwpxBorderSide,
    inside_v: HwpxBorderSide,
}

struct TableRenderArgs<'a> {
    owner_part: &'a PartId,
    grid_cols: &'a [i32],
    row_count: usize,
    col_count: usize,
    tbl_box: &'a TableBorderBox,
    tbl_bg: Option<&'a str>,
    tbl_margins_hu: (i64, i64, i64, i64),
    tbl_style_id: Option<&'a str>,
    tbl_look: TableLookFlags,
}

#[cfg(test)]
mod tests;
