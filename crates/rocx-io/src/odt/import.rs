//! OpenDocument Text (`.odt`) to canonical OOXML package importer.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;

use rocx_contracts::{
    DropCapSpec, HyphenationSettings, ImportWarning, ImportWarningKind, LineNumberingSpec,
    ResourceLimits, sanitize_hyperlink_url,
};
use rocx_layout::{MAX_IMAGE_BYTES, MAX_SVG_BYTES, probe_image_natural_size_pt};
use rocx_paint_ir::images::decode_raster_image;
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_DOCUMENT_MAIN,
    CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER,
    CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    CONTENT_TYPE_XML, DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, PIC_NS,
    REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER,
    REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_NUMBERING,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, ROCX_EXT_NS,
    RawXmlElement, RawXmlNode, W14_NS, W15_NS, WML_NS, WP_NS, WarningCollector, XSI_NS, escape_xml,
    escape_xml_attr, is_valid_xml_text, normalize_part_name, read_xml_bounded,
    write_zip_deterministic,
};

use crate::limits::{
    MAX_ODT_IMAGES, MAX_ODT_NESTING_DEPTH, MAX_ODT_REPEAT_COUNT, MAX_ODT_SPACE_COUNT,
    MAX_ODT_TABLE_COLS, MAX_ODT_TABLE_ROWS,
};
use crate::odt::package::{
    ODF_DC_NS, ODF_DRAW_NS, ODF_LOEXT_NS, ODF_META_NS, ODF_OFFICE_NS, ODF_SVG_NS, ODF_TABLE_NS,
    ODF_TEXT_NS, ODF_XLINK_NS, OdtRawArchive, map_store_error, read_odt_package,
};
use crate::odt::styles::{
    OdtDropCap, OdtGraphicProps, OdtGraphicWrap, OdtLineNumbering, OdtListStyle, OdtMasterPage,
    OdtNoteConfig, OdtPageLayout, OdtParaProps, OdtStyleCatalog, OdtStyleScope, OdtTableCellProps,
    OdtTableColProps, OdtTableProps, OdtTableRowProps, OdtTextProps, OoxmlNumInstance,
    ResolvedOdtParaStyle, ResolvedOdtTextStyle, write_borders_xml, write_pg_borders_xml,
    write_ppr_inner_xml, write_rpr_inner_xml, write_tbl_pr_inner_xml,
};
use crate::odt::units::{
    count_graphemes, fo_clip_to_src_rect, nth_grapheme_byte_offset, parse_odf_draw_transform_rot,
    parse_odf_length_emu,
};
use crate::{CancellationToken, FormatId, ImportOptions, ImportResult, IoError};

const CP_NS: &str = "http://schemas.openxmlformats.org/package/2006/metadata/core-properties";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const DCTERMS_NS: &str = "http://purl.org/dc/terms/";
const DCMITYPE_NS: &str = "http://purl.org/dc/dcmitype/";
const CONTENT_TYPE_CORE_PROPERTIES: &str =
    "application/vnd.openxmlformats-package.core-properties+xml";
const REL_TYPE_CORE_PROPERTIES: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";

const EMU_PER_PT: f64 = 12_700.0;
const DEFAULT_IMAGE_W_EMU: i64 = 1_828_800; // 2 in
const DEFAULT_IMAGE_H_EMU: i64 = 1_371_600; // 1.5 in
const DEFAULT_PAGE_CONTENT_WIDTH_TWIPS: i32 = 9_360; // Letter minus 2x 1 in margins

const XML_HEADER: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;

mod import_odf_roots;
pub use self::import_odf_roots::import_odt_to_package;
use self::import_odf_roots::{
    attr_xml_id, collect_plain_text, collect_plain_text_forward, emit_block_bookmark,
    emit_block_children, emit_one_block_element, flush_unclosed_story_markers,
    parse_changed_region, push_warn, same_changed_region, same_emitted_run_format,
    trim_items_trailing_raw_whitespace,
};
pub(crate) use self::import_odf_roots::{
    build_core_properties_xml_from_doc_root, import_odf_roots,
};

mod drop_cap_paragraph;
use self::drop_cap_paragraph::{
    coalesce_adjacent_text_items, collect_inline_children, collect_inline_nodes, emit_paragraph,
    is_visual_inline_xml,
};

mod active_list_ctx;
use self::active_list_ctx::{
    collect_inline_annotation, collect_inline_bookmark, collect_inline_deletion,
    collect_inline_field, collect_ruby_fallback, emit_deletion_nodes, emit_list_block,
    handle_change_boundary, serialize_para_items, write_ppr_change_xml, write_run_xml,
};

mod table;
use self::table::{compute_cell_col_need, emit_table_block};

mod convert_frame;
use self::convert_frame::{
    build_notes_part_xml, collect_inline_frame, collect_inline_note, convert_draw_frame,
    hf_rels_path_for,
};

mod xml;
use self::xml::{
    assemble_opc_zip, build_comments_parts, build_settings_xml, element_children, odf_attr,
    wrap_document_xml, write_sect_layout_children,
};

#[derive(Default)]
struct OdtMetaFields {
    title: Option<String>,
    subject: Option<String>,
    creator: Option<String>,
    description: Option<String>,
    language: Option<String>,
    keywords: Vec<String>,
    created: Option<String>,
    modified: Option<String>,
}

impl OdtMetaFields {
    fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.subject.is_none()
            && self.creator.is_none()
            && self.description.is_none()
            && self.language.is_none()
            && self.keywords.is_empty()
            && self.created.is_none()
            && self.modified.is_none()
    }
}

// ============================================================================
// Context, Relationships, Media, Notes, Comments, Sections
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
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
    dedup: BTreeMap<(String, String, bool), String>,
}

impl PartRelAlloc {
    fn alloc_rel(&mut self, rel_type: &'static str, target: String, external: bool) -> String {
        let key = (rel_type.to_owned(), target.clone(), external);
        if let Some(existing) = self.dedup.get(&key) {
            return existing.clone();
        }
        self.next_id = self.next_id.saturating_add(1);
        let id = format!("rId{}", self.next_id);
        self.entries.push(RelEntry {
            id: id.clone(),
            rel_type,
            target,
            external,
        });
        self.dedup.insert(key, id.clone());
        id
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn to_xml(&self) -> Result<String, IoError> {
        let mut out = String::with_capacity(512);
        let _ = write!(out, r#"{XML_HEADER}<Relationships xmlns="{OPC_RELS_NS}">"#);
        for entry in &self.entries {
            let id = escape_xml_attr(&entry.id).map_err(map_store_error)?;
            let ty = escape_xml_attr(entry.rel_type).map_err(map_store_error)?;
            let target = escape_xml_attr(&entry.target).map_err(map_store_error)?;
            if entry.external {
                let _ = write!(
                    out,
                    r#"<Relationship Id="{id}" Type="{ty}" Target="{target}" TargetMode="External"/>"#
                );
            } else {
                let _ = write!(
                    out,
                    r#"<Relationship Id="{id}" Type="{ty}" Target="{target}"/>"#
                );
            }
        }
        out.push_str("</Relationships>");
        Ok(out)
    }
}

#[derive(Debug, Clone)]
struct ImportedMedia {
    rel_target: String,
    natural_pt: (f64, f64),
}

#[derive(Debug, Default)]
struct MediaCatalog {
    files: BTreeMap<String, Vec<u8>>,
    by_odt_path: BTreeMap<String, ImportedMedia>,
    by_payload: BTreeMap<Vec<u8>, ImportedMedia>,
    used_exts: BTreeSet<(&'static str, &'static str)>,
    next_media_idx: u32,
    placements: usize,
}

#[derive(Debug, Clone, Copy)]
struct ImageFormatSpec {
    ext: &'static str,
    mime: &'static str,
    is_svg: bool,
}

#[derive(Debug, Clone)]
enum ChangedKind {
    Insertion,
    Deletion(Vec<RawXmlNode>),
    FormatChange,
}

#[derive(Debug, Clone)]
struct ChangedRegion {
    region_id: String,
    kind: ChangedKind,
    author: Option<String>,
    date: Option<String>,
}

#[derive(Debug, Clone)]
struct CommentEntry {
    cid: u32,
    para_id: String,
    author: String,
    initials: Option<String>,
    date: Option<String>,
    parent_name: Option<String>,
    parent_para_id: Option<String>,
    is_resolved_reply: bool,
    done: bool,
    has_name: bool,
    has_end_marker: bool,
    paragraphs: Vec<RawXmlElement>,
}

#[derive(Debug, Default)]
struct CommentRegistry {
    entries: Vec<CommentEntry>,
    name_to_idx: BTreeMap<String, usize>,
    seen_ends: BTreeSet<String>,
    next_cid: u32,
    next_para_seq: u32,
    unnamed_cursor: usize,
}

#[derive(Debug, Clone)]
struct NoteEntry {
    id: i32,
    body_xml: String,
}

#[derive(Debug, Default)]
struct ListManager {
    next_num_id: u32,
    instances: Vec<OoxmlNumInstance>,
    style_by_num_id: BTreeMap<u32, String>,
    last_top_num_id: Option<u32>,
    last_by_style: BTreeMap<String, u32>,
    last_by_xml_id: BTreeMap<String, u32>,
}

impl ListManager {
    fn new() -> Self {
        Self {
            next_num_id: 3,
            ..Self::default()
        }
    }

    fn alloc_instance(
        &mut self,
        abstract_num_id: u32,
        start_overrides: Vec<(u8, u32)>,
        style_key: Option<&str>,
        xml_id: Option<&str>,
        track_top: bool,
    ) -> u32 {
        let num_id = self.next_num_id;
        self.next_num_id = self.next_num_id.saturating_add(1);
        self.instances.push(OoxmlNumInstance {
            num_id,
            abstract_num_id,
            start_overrides,
        });
        if let Some(sk) = style_key {
            self.style_by_num_id.insert(num_id, sk.to_owned());
        }
        if track_top {
            self.last_top_num_id = Some(num_id);
            if let Some(sk) = style_key {
                self.last_by_style.insert(sk.to_owned(), num_id);
            }
            if let Some(xid) = xml_id {
                self.last_by_xml_id.insert(xid.to_owned(), num_id);
            }
        }
        num_id
    }

    fn abstract_num_id_for(&self, num_id: u32) -> Option<u32> {
        self.instances
            .iter()
            .find(|i| i.num_id == num_id)
            .map(|i| i.abstract_num_id)
    }

    fn style_key_for(&self, num_id: u32) -> Option<&str> {
        self.style_by_num_id.get(&num_id).map(String::as_str)
    }

    fn set_start_override(&mut self, num_id: u32, ilvl: u8, start_val: u32) {
        if let Some(inst) = self.instances.iter_mut().find(|i| i.num_id == num_id) {
            if let Some((_, val)) = inst.start_overrides.iter_mut().find(|(l, _)| *l == ilvl) {
                *val = start_val;
            } else {
                inst.start_overrides.push((ilvl, start_val));
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
struct MasterPageSlotParts {
    hdr_default: Option<String>,
    hdr_first: Option<String>,
    hdr_even: Option<String>,
    ftr_default: Option<String>,
    ftr_first: Option<String>,
    ftr_even: Option<String>,
}

#[derive(Debug, Default)]
struct SectionTracker {
    current_master: Option<String>,
    section_has_content: bool,
    pending_page_num_start: Option<u32>,
    prev_slots: MasterPageSlotParts,
    rendered_masters: BTreeMap<String, MasterPageSlotParts>,
    blank_hdr_part: Option<String>,
    blank_ftr_part: Option<String>,
    header_parts: Vec<(String, String)>,
    footer_parts: Vec<(String, String)>,
    part_rels: BTreeMap<String, PartRelAlloc>,
    needs_even_and_odd_headers: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoryKind {
    MainBody,
    HeaderFooter,
    Footnote,
    Endnote,
    Comment,
}

impl StoryKind {
    fn style_scope(self) -> OdtStyleScope {
        match self {
            Self::HeaderFooter => OdtStyleScope::MasterHeaderFooter,
            Self::MainBody | Self::Footnote | Self::Endnote | Self::Comment => {
                OdtStyleScope::Content
            }
        }
    }
}

struct OdtImportContext<'a> {
    archive: &'a OdtRawArchive,
    catalog: &'a OdtStyleCatalog,
    limits: &'a ResourceLimits,
    cancel: &'a CancellationToken,
    warnings: WarningCollector,
    media: MediaCatalog,
    track_revisions: bool,
    changed_regions: BTreeMap<String, ChangedRegion>,
    rev_ids_by_region: BTreeMap<String, u32>,
    next_rev_id: u32,
    comments: CommentRegistry,
    footnotes: Vec<NoteEntry>,
    endnotes: Vec<NoteEntry>,
    next_footnote_id: i32,
    next_endnote_id: i32,
    next_bookmark_id: u32,
    next_drawing_id: u32,
    list_mgr: ListManager,
    sections: SectionTracker,
    doc_rels: PartRelAlloc,
    footnote_rels: PartRelAlloc,
    endnote_rels: PartRelAlloc,
    comment_rels: PartRelAlloc,
    active_hf_rels: Option<(String, PartRelAlloc)>,
}

impl<'a> OdtImportContext<'a> {
    fn new(
        archive: &'a OdtRawArchive,
        catalog: &'a OdtStyleCatalog,
        opts: &'a ImportOptions,
        warnings: WarningCollector,
    ) -> Self {
        Self {
            archive,
            catalog,
            limits: &opts.limits,
            cancel: &opts.cancel,
            warnings,
            media: MediaCatalog::default(),
            track_revisions: false,
            changed_regions: BTreeMap::new(),
            rev_ids_by_region: BTreeMap::new(),
            next_rev_id: 1,
            comments: CommentRegistry {
                next_cid: 1,
                next_para_seq: 1,
                ..CommentRegistry::default()
            },
            footnotes: Vec::new(),
            endnotes: Vec::new(),
            next_footnote_id: 1,
            next_endnote_id: 1,
            next_bookmark_id: 1,
            next_drawing_id: 1,
            list_mgr: ListManager::new(),
            sections: SectionTracker {
                current_master: catalog.default_master_page().map(|m| m.name.clone()),
                ..SectionTracker::default()
            },
            doc_rels: PartRelAlloc::default(),
            footnote_rels: PartRelAlloc::default(),
            endnote_rels: PartRelAlloc::default(),
            comment_rels: PartRelAlloc::default(),
            active_hf_rels: None,
        }
    }

    fn alloc_or_get_rev_id(&mut self, region_id: &str) -> u32 {
        if let Some(&id) = self.rev_ids_by_region.get(region_id) {
            return id;
        }
        let id = self.next_rev_id;
        self.next_rev_id = self.next_rev_id.saturating_add(1);
        self.rev_ids_by_region.insert(region_id.to_owned(), id);
        id
    }

    fn warn(&mut self, kind: ImportWarningKind, part: Option<&str>, msg: impl Into<String>) {
        push_warn(&mut self.warnings, kind, part, msg.into());
    }

    fn rels_for(&mut self, story: StoryKind) -> &mut PartRelAlloc {
        match story {
            StoryKind::MainBody => &mut self.doc_rels,
            StoryKind::Footnote => &mut self.footnote_rels,
            StoryKind::Endnote => &mut self.endnote_rels,
            StoryKind::Comment => &mut self.comment_rels,
            StoryKind::HeaderFooter => self
                .active_hf_rels
                .as_mut()
                .map_or(&mut self.doc_rels, |(_, rels)| rels),
        }
    }

    fn alloc_bookmark_id(&mut self) -> u32 {
        let id = self.next_bookmark_id;
        self.next_bookmark_id = self.next_bookmark_id.saturating_add(1);
        id
    }

    fn alloc_drawing_id(&mut self) -> u32 {
        let id = self.next_drawing_id;
        self.next_drawing_id = self.next_drawing_id.saturating_add(1);
        id
    }
}

// ============================================================================
// Pre-Scan Pass (Tracked Changes + Threaded Annotations)
// ============================================================================

impl OdtImportContext<'_> {
    fn prescan_office_text(&mut self, office_text: &RawXmlElement) -> Result<(), IoError> {
        for child in element_children(office_text) {
            if child.namespace.as_str() == ODF_TEXT_NS
                && child.local_name.as_ref() == "tracked-changes"
            {
                self.prescan_tracked_changes(child);
            }
        }
        self.prescan_master_page_annotations()?;
        self.prescan_annotations_subtree(office_text, 0)?;
        self.resolve_comment_threads();
        Ok(())
    }

    fn prescan_tracked_changes(&mut self, tracked: &RawXmlElement) {
        let flag = odf_attr(tracked, ODF_TEXT_NS, "track-changes");
        self.track_revisions = flag.is_none_or(|v| !v.trim().eq_ignore_ascii_case("false"));

        for child in element_children(tracked) {
            if child.namespace.as_str() != ODF_TEXT_NS
                || child.local_name.as_ref() != "changed-region"
            {
                continue;
            }
            let Some(region_id) = attr_xml_id(child) else {
                continue;
            };
            if let Some(parsed) = parse_changed_region(child, region_id) {
                self.changed_regions.insert(region_id.to_owned(), parsed);
            }
        }
    }

    fn prescan_master_page_annotations(&mut self) -> Result<(), IoError> {
        let masters: Vec<&OdtMasterPage> = self.catalog.master_pages().values().collect();
        for mp in masters {
            for el in [
                mp.header.as_ref(),
                mp.header_first.as_ref(),
                mp.header_left.as_ref(),
                mp.footer.as_ref(),
                mp.footer_first.as_ref(),
                mp.footer_left.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                self.prescan_annotations_subtree(el, 0)?;
            }
        }
        Ok(())
    }

    fn prescan_annotations_subtree(
        &mut self,
        elem: &RawXmlElement,
        depth: usize,
    ) -> Result<(), IoError> {
        self.cancel.check()?;
        if depth > MAX_ODT_NESTING_DEPTH {
            return Err(IoError::LimitExceeded(format!(
                "ODT element nesting depth exceeds {MAX_ODT_NESTING_DEPTH}"
            )));
        }
        for child in element_children(elem) {
            let ns = child.namespace.as_str();
            let local = child.local_name.as_ref();
            if (ns == ODF_TEXT_NS && local == "tracked-changes") || ns == ODF_DRAW_NS {
                continue;
            }
            if ns == ODF_OFFICE_NS && local == "annotation" {
                self.register_annotation(child);
                continue;
            }
            if ns == ODF_OFFICE_NS && local == "annotation-end" {
                if let Some(name) = odf_attr(child, ODF_OFFICE_NS, "name").filter(|s| !s.is_empty())
                {
                    self.comments.seen_ends.insert(name.to_owned());
                }
                continue;
            }
            self.prescan_annotations_subtree(child, depth + 1)?;
        }
        Ok(())
    }

    fn register_annotation(&mut self, elem: &RawXmlElement) {
        let name = odf_attr(elem, ODF_OFFICE_NS, "name")
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let parent_name = odf_attr(elem, ODF_LOEXT_NS, "parent-name")
            .or_else(|| odf_attr(elem, ODF_OFFICE_NS, "parent-name"))
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let done = odf_attr(elem, ODF_LOEXT_NS, "resolved")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));

        let mut author = None;
        let mut date = None;
        let mut initials = None;
        let mut paragraphs = Vec::new();

        for child in element_children(elem) {
            let ns = child.namespace.as_str();
            let local = child.local_name.as_ref();
            match (ns, local) {
                (ODF_DC_NS, "creator") => {
                    let txt = collect_plain_text(child);
                    if !txt.trim().is_empty() {
                        author = Some(txt.trim().to_owned());
                    }
                }
                (ODF_DC_NS, "date") => {
                    let txt = collect_plain_text(child);
                    if !txt.trim().is_empty() {
                        date = Some(txt.trim().to_owned());
                    }
                }
                (ODF_META_NS | ODF_LOEXT_NS, "creator-initials") => {
                    let txt = collect_plain_text(child);
                    if !txt.trim().is_empty() {
                        initials = Some(txt.trim().to_owned());
                    }
                }
                (ODF_TEXT_NS, "p" | "h" | "list") => paragraphs.push(child.clone()),
                _ => {}
            }
        }

        let cid = self.comments.next_cid;
        self.comments.next_cid = self.comments.next_cid.saturating_add(1);
        let para_seq = self.comments.next_para_seq.max(1);
        self.comments.next_para_seq = para_seq.saturating_add(1);

        let entry = CommentEntry {
            cid,
            para_id: format!("{para_seq:08X}"),
            author: author.unwrap_or_else(|| "Author".to_owned()),
            initials,
            date,
            parent_name,
            parent_para_id: None,
            is_resolved_reply: false,
            done,
            has_name: name.is_some(),
            has_end_marker: false,
            paragraphs,
        };
        let idx = self.comments.entries.len();
        self.comments.entries.push(entry);
        if let Some(n) = name {
            self.comments.name_to_idx.entry(n).or_insert(idx);
        }
    }

    fn resolve_comment_threads(&mut self) {
        let len = self.comments.entries.len();
        for idx in 0..len {
            let Some(pname) = self.comments.entries[idx].parent_name.clone() else {
                continue;
            };
            let Some(&p_idx) = self.comments.name_to_idx.get(&pname) else {
                self.warn(
                    ImportWarningKind::Repair,
                    Some("word/commentsExtended.xml"),
                    format!("comment reply parent `{pname}` not found; promoted to root comment"),
                );
                continue;
            };
            if p_idx == idx || self.would_cycle_comment_parent(idx, p_idx) {
                self.warn(
                    ImportWarningKind::Repair,
                    Some("word/commentsExtended.xml"),
                    format!("cyclic comment reply parent `{pname}` broken"),
                );
                continue;
            }
            let parent_pid = self.comments.entries[p_idx].para_id.clone();
            self.comments.entries[idx].parent_para_id = Some(parent_pid);
            self.comments.entries[idx].is_resolved_reply = true;
        }

        let seen_ends = self.comments.seen_ends.clone();
        for (name, &idx) in &self.comments.name_to_idx {
            if seen_ends.contains(name) {
                self.comments.entries[idx].has_end_marker = true;
            }
        }
    }

    fn would_cycle_comment_parent(&self, child_idx: usize, start_parent_idx: usize) -> bool {
        let mut seen = BTreeSet::new();
        seen.insert(child_idx);
        let mut cur = Some(start_parent_idx);
        while let Some(idx) = cur {
            if !seen.insert(idx) {
                return true;
            }
            cur = self.comments.entries[idx]
                .parent_name
                .as_deref()
                .and_then(|pn| self.comments.name_to_idx.get(pn).copied());
        }
        false
    }

    fn lookup_annotation_idx(&mut self, elem: &RawXmlElement) -> Option<usize> {
        if let Some(name) = odf_attr(elem, ODF_OFFICE_NS, "name").filter(|s| !s.is_empty())
            && let Some(&idx) = self.comments.name_to_idx.get(name)
        {
            return Some(idx);
        }
        let entries = &self.comments.entries;
        while self.comments.unnamed_cursor < entries.len() {
            let idx = self.comments.unnamed_cursor;
            self.comments.unnamed_cursor += 1;
            if !entries[idx].has_name {
                return Some(idx);
            }
        }
        None
    }
}

// ============================================================================
// Story Streaming (Body, Headers/Footers, Notes, Comments)
// ============================================================================

#[derive(Default)]
struct StoryStreamState {
    open_bookmarks: BTreeMap<String, Vec<u32>>,
    open_comment_anchors: BTreeMap<String, u32>,
    active_rev_ins: Vec<ChangedRegion>,
    active_rev_fmt: Vec<ChangedRegion>,
    para_started_rev_fmt: Option<ChangedRegion>,
}

// ============================================================================
// Paragraphs, Headings, Whitespace Collapsing, Inline Formatting & Revisions
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct RunFormat {
    r_style_id: Option<String>,
    text_props: OdtTextProps,
    effective_hp: u32,
}

#[derive(Debug, Clone)]
enum HyperlinkEmitTarget {
    External(String),
    Anchor(String),
    Stripped,
}

#[derive(Debug, Clone)]
enum ParaItem {
    Text {
        text: String,
        is_explicit_ws: bool,
        fmt: RunFormat,
        rev_ins: Option<ChangedRegion>,
        rev_fmt: Option<ChangedRegion>,
    },
    Tab {
        fmt: RunFormat,
        rev_ins: Option<ChangedRegion>,
    },
    LineBreak {
        fmt: RunFormat,
        rev_ins: Option<ChangedRegion>,
    },
    Hyperlink {
        target: HyperlinkEmitTarget,
        items: Vec<ParaItem>,
    },
    RawInlineXml(String),
}

struct ParaCollector {
    items: Vec<ParaItem>,
    last_raw_was_space: bool,
    has_visual_content: bool,
}

impl ParaCollector {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            last_raw_was_space: false,
            has_visual_content: false,
        }
    }

    fn push_raw_text(
        &mut self,
        raw: &str,
        fmt: &RunFormat,
        rev_ins: Option<&ChangedRegion>,
        rev_fmt: Option<&ChangedRegion>,
    ) {
        let mut collapsed = String::with_capacity(raw.len());
        let mut in_space = self.last_raw_was_space || !self.has_visual_content;
        for ch in raw.chars() {
            if matches!(ch, ' ' | '\t' | '\n' | '\r') {
                if !in_space {
                    collapsed.push(' ');
                    in_space = true;
                }
            } else {
                collapsed.push(ch);
                in_space = false;
                self.has_visual_content = true;
            }
        }
        self.last_raw_was_space = in_space;
        if collapsed.is_empty() {
            return;
        }
        self.items.push(ParaItem::Text {
            text: collapsed,
            is_explicit_ws: false,
            fmt: fmt.clone(),
            rev_ins: rev_ins.cloned(),
            rev_fmt: rev_fmt.cloned(),
        });
    }

    fn push_explicit_spaces(
        &mut self,
        count: usize,
        fmt: &RunFormat,
        rev_ins: Option<&ChangedRegion>,
        rev_fmt: Option<&ChangedRegion>,
    ) {
        if count == 0 {
            return;
        }
        self.has_visual_content = true;
        self.last_raw_was_space = false;
        self.items.push(ParaItem::Text {
            text: " ".repeat(count),
            is_explicit_ws: true,
            fmt: fmt.clone(),
            rev_ins: rev_ins.cloned(),
            rev_fmt: rev_fmt.cloned(),
        });
    }

    fn push_non_text_visual(&mut self, item: ParaItem) {
        self.has_visual_content = true;
        self.last_raw_was_space = false;
        self.items.push(item);
    }

    fn trim_trailing_raw_whitespace(&mut self) {
        trim_items_trailing_raw_whitespace(&mut self.items);
    }
}

struct ParaXmlHeader<'a> {
    para_props: &'a OdtParaProps,
    p_style_id: Option<&'a str>,
    num_pr: Option<(u32, u8)>,
    direct_text_props: &'a OdtTextProps,
    para_rev_fmt: Option<&'a ChangedRegion>,
}

struct DropCapEmitInput<'a> {
    dc: &'a OdtDropCap,
    scope: OdtStyleScope,
    direct_para: &'a OdtParaProps,
    resolved: &'a ResolvedOdtParaStyle,
    num_pr: Option<(u32, u8)>,
    para_rev_fmt: Option<&'a ChangedRegion>,
    items: &'a [ParaItem],
}

enum HyperlinkTarget {
    External(String),
    Anchor(String),
}

// ============================================================================
// Lists
// ============================================================================

#[derive(Debug, Clone)]
struct ActiveListCtx {
    num_id: u32,
    abstract_num_id: u32,
    style_name: Option<String>,
    xml_id: Option<String>,
    level: u8,
    was_continued: bool,
}

struct ListItemSpec<'a> {
    item_elem: &'a RawXmlElement,
    story: StoryKind,
    is_header: bool,
    depth: usize,
    is_first_item: bool,
}

// ============================================================================
// Tables (Trailing Empty Repeat Trimming + GridSpan + vMerge + Nested Tables)
// ============================================================================

#[derive(Debug, Clone)]
struct ParsedColDef {
    props: OdtTableColProps,
}

#[derive(Debug, Clone)]
struct ParsedRowDef<'a> {
    elem: &'a RawXmlElement,
    is_header: bool,
    props: OdtTableRowProps,
    repeat: usize,
}

#[derive(Debug, Clone)]
struct ParsedCellItem<'a> {
    elem: &'a RawXmlElement,
    covered: bool,
    repeat: usize,
    span_cols: usize,
    span_rows: usize,
    props: OdtTableCellProps,
}

struct RowCellAcc<'a> {
    out: Vec<ParsedCellItem<'a>>,
    active_cols: usize,
    skip_covered: usize,
    declared_col_count: usize,
}

impl<'a> RowCellAcc<'a> {
    fn push_or_trim(
        &mut self,
        ctx: &mut OdtImportContext<'_>,
        item: ParsedCellItem<'a>,
        is_trailing_empty: bool,
    ) -> Result<(), IoError> {
        let (needed, next_skip) =
            compute_cell_col_need(item.covered, item.repeat, item.span_cols, self.skip_covered);
        let remaining = MAX_ODT_TABLE_COLS.saturating_sub(self.active_cols);
        if item.repeat <= MAX_ODT_REPEAT_COUNT && needed <= remaining {
            self.active_cols = self.active_cols.saturating_add(needed);
            self.skip_covered = next_skip;
            self.out.push(item);
            return Ok(());
        }
        if !is_trailing_empty {
            return Err(IoError::LimitExceeded(format!(
                "ODT table cell repeat count {} exceeds column/repeat caps",
                item.repeat
            )));
        }

        let target_grid = self.declared_col_count.min(MAX_ODT_TABLE_COLS);
        let grid_room = target_grid.saturating_sub(self.active_cols);
        let keep = if item.covered {
            let absorbed = self.skip_covered.min(item.repeat);
            absorbed.saturating_add(grid_room.min(item.repeat.saturating_sub(absorbed)))
        } else {
            grid_room.min(item.repeat)
        }
        .min(MAX_ODT_REPEAT_COUNT);
        let orig_repeat = item.repeat;
        if keep > 0 {
            let (keep_needed, next_trim_skip) =
                compute_cell_col_need(item.covered, keep, item.span_cols, self.skip_covered);
            self.skip_covered = next_trim_skip;
            self.active_cols = self.active_cols.saturating_add(keep_needed);
            self.out.push(ParsedCellItem {
                repeat: keep,
                ..item
            });
        }
        ctx.warn(
            ImportWarningKind::Truncated,
            None,
            format!("trimmed trailing empty repeated table cells (repeat={orig_repeat})"),
        );
        Ok(())
    }
}

struct TableEmitCtx<'a, 'b> {
    ctx: &'a mut OdtImportContext<'b>,
    out: &'a mut String,
    state: &'a mut StoryStreamState,
    col_widths: &'a [i32],
    vmerges: BTreeMap<usize, (usize, usize, OdtTableCellProps)>,
    story: StoryKind,
    depth: usize,
}

struct DrawingSpec<'a> {
    id: u32,
    name: &'a str,
    title: Option<&'a str>,
    descr: Option<&'a str>,
    cx: i64,
    cy: i64,
    graphic: &'a str,
}

struct DrawingPicSpec<'a> {
    pic_id: u32,
    name: &'a str,
    rel_id: &'a str,
    cx: i64,
    cy: i64,
    orig_pt: (f64, f64),
}

// ============================================================================
// Master Pages, Sections, Headers & Footers
// ============================================================================

impl OdtImportContext<'_> {
    fn before_body_block_master(
        &mut self,
        out: &mut String,
        master_name: Option<&str>,
        page_num_start: Option<u32>,
    ) -> Result<(), IoError> {
        if master_name.is_none() && page_num_start.is_none() {
            return Ok(());
        }
        if !self.sections.section_has_content {
            if let Some(mp) = master_name {
                self.sections.current_master = Some(mp.to_owned());
            }
            if let Some(pn) = page_num_start {
                self.sections.pending_page_num_start = Some(pn);
            }
            return Ok(());
        }
        out.push_str("<w:p><w:pPr>");
        self.emit_section_pr(out, false)?;
        out.push_str("</w:pPr></w:p>");
        if let Some(mp) = master_name {
            self.sections.current_master = Some(mp.to_owned());
        }
        self.sections.pending_page_num_start = page_num_start;
        Ok(())
    }

    fn emit_final_sect_pr(&mut self, out: &mut String) -> Result<(), IoError> {
        self.emit_section_pr(out, true)
    }

    fn emit_section_pr(&mut self, out: &mut String, _is_final: bool) -> Result<(), IoError> {
        let mp_name = self.sections.current_master.clone();
        let slots = match mp_name.as_deref() {
            Some(name) => Some(self.ensure_master_rendered(name)?),
            None => None,
        };
        let layout = mp_name
            .as_deref()
            .and_then(|name| self.catalog.master_page(name))
            .and_then(|mp| self.catalog.page_layout(&mp.page_layout_name))
            .cloned()
            .unwrap_or_default();

        let title_pg = slots
            .as_ref()
            .is_some_and(|s| s.hdr_first.is_some() || s.ftr_first.is_some());
        let prev = self.sections.prev_slots.clone();
        let next_slots = self.resolve_section_hf_slots(slots.as_ref(), &prev)?;

        out.push_str("<w:sectPr>");
        self.write_hf_references(out, &next_slots)?;
        self.sections.prev_slots = next_slots;

        write_sect_layout_children(
            out,
            &layout,
            self.sections.pending_page_num_start.take(),
            title_pg,
            self.catalog.line_numbering(),
        )?;
        out.push_str("</w:sectPr>");
        Ok(())
    }

    fn resolve_section_hf_slots(
        &mut self,
        current: Option<&MasterPageSlotParts>,
        prev: &MasterPageSlotParts,
    ) -> Result<MasterPageSlotParts, IoError> {
        let mut resolved = current.cloned().unwrap_or_default();
        if resolved.hdr_default.is_none() && prev.hdr_default.is_some() {
            resolved.hdr_default = Some(self.ensure_blank_hdr());
        }
        if resolved.hdr_first.is_none() && prev.hdr_first.is_some() {
            resolved.hdr_first = Some(self.ensure_blank_hdr());
        }
        if resolved.hdr_even.is_none() && prev.hdr_even.is_some() {
            resolved.hdr_even = Some(self.ensure_blank_hdr());
        }
        if resolved.ftr_default.is_none() && prev.ftr_default.is_some() {
            resolved.ftr_default = Some(self.ensure_blank_ftr());
        }
        if resolved.ftr_first.is_none() && prev.ftr_first.is_some() {
            resolved.ftr_first = Some(self.ensure_blank_ftr());
        }
        if resolved.ftr_even.is_none() && prev.ftr_even.is_some() {
            resolved.ftr_even = Some(self.ensure_blank_ftr());
        }
        Ok(resolved)
    }

    fn ensure_blank_hdr(&mut self) -> String {
        if let Some(p) = &self.sections.blank_hdr_part {
            return p.clone();
        }
        let xml = format!(
            r#"{XML_HEADER}<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:p/></w:hdr>"#
        );
        let xml_pair = format!(
            r#"{XML_HEADER}<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:p></w:p></w:hdr>"#
        );
        if let Some((ep, _)) = self.sections.header_parts.iter().find(|(ep, ex)| {
            (ex == &xml || ex == &xml_pair)
                && !self.sections.part_rels.contains_key(&hf_rels_path_for(ep))
        }) {
            let p = ep.clone();
            self.sections.blank_hdr_part = Some(p.clone());
            return p;
        }
        let num = self.sections.header_parts.len() + 1;
        let path = format!("word/header{num}.xml");
        self.sections.header_parts.push((path.clone(), xml));
        self.sections.blank_hdr_part = Some(path.clone());
        path
    }

    fn ensure_blank_ftr(&mut self) -> String {
        if let Some(p) = &self.sections.blank_ftr_part {
            return p.clone();
        }
        let xml = format!(
            r#"{XML_HEADER}<w:ftr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:p/></w:ftr>"#
        );
        let xml_pair = format!(
            r#"{XML_HEADER}<w:ftr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:p></w:p></w:ftr>"#
        );
        if let Some((ep, _)) = self.sections.footer_parts.iter().find(|(ep, ex)| {
            (ex == &xml || ex == &xml_pair)
                && !self.sections.part_rels.contains_key(&hf_rels_path_for(ep))
        }) {
            let p = ep.clone();
            self.sections.blank_ftr_part = Some(p.clone());
            return p;
        }
        let num = self.sections.footer_parts.len() + 1;
        let path = format!("word/footer{num}.xml");
        self.sections.footer_parts.push((path.clone(), xml));
        self.sections.blank_ftr_part = Some(path.clone());
        path
    }

    fn write_hf_references(
        &mut self,
        out: &mut String,
        slots: &MasterPageSlotParts,
    ) -> Result<(), IoError> {
        for (kind_tag, rel_type, slot_kind, part_opt) in [
            (
                "w:headerReference",
                REL_TYPE_HEADER,
                "default",
                slots.hdr_default.as_deref(),
            ),
            (
                "w:headerReference",
                REL_TYPE_HEADER,
                "first",
                slots.hdr_first.as_deref(),
            ),
            (
                "w:headerReference",
                REL_TYPE_HEADER,
                "even",
                slots.hdr_even.as_deref(),
            ),
            (
                "w:footerReference",
                REL_TYPE_FOOTER,
                "default",
                slots.ftr_default.as_deref(),
            ),
            (
                "w:footerReference",
                REL_TYPE_FOOTER,
                "first",
                slots.ftr_first.as_deref(),
            ),
            (
                "w:footerReference",
                REL_TYPE_FOOTER,
                "even",
                slots.ftr_even.as_deref(),
            ),
        ] {
            if let Some(part) = part_opt {
                let target = part.strip_prefix("word/").unwrap_or(part).to_owned();
                let rid = self.doc_rels.alloc_rel(rel_type, target, false);
                let _ = write!(out, r#"<{kind_tag} w:type="{slot_kind}" r:id="{rid}"/>"#);
            }
        }
        Ok(())
    }

    fn ensure_master_rendered(&mut self, name: &str) -> Result<MasterPageSlotParts, IoError> {
        if let Some(cached) = self.sections.rendered_masters.get(name) {
            return Ok(cached.clone());
        }
        self.cancel.check()?;
        let Some(mp) = self.catalog.master_page(name).cloned() else {
            return Ok(MasterPageSlotParts::default());
        };
        let mut slots = MasterPageSlotParts::default();
        if let Some(el) = &mp.header {
            slots.hdr_default = Some(self.render_hf_part(el, true)?);
        }
        if let Some(el) = &mp.header_first {
            slots.hdr_first = Some(self.render_hf_part(el, true)?);
        }
        if let Some(el) = &mp.header_left {
            slots.hdr_even = Some(self.render_hf_part(el, true)?);
            self.sections.needs_even_and_odd_headers = true;
        }
        if let Some(el) = &mp.footer {
            slots.ftr_default = Some(self.render_hf_part(el, false)?);
        }
        if let Some(el) = &mp.footer_first {
            slots.ftr_first = Some(self.render_hf_part(el, false)?);
        }
        if let Some(el) = &mp.footer_left {
            slots.ftr_even = Some(self.render_hf_part(el, false)?);
            self.sections.needs_even_and_odd_headers = true;
        }
        self.sections
            .rendered_masters
            .insert(name.to_owned(), slots.clone());
        Ok(slots)
    }

    fn render_hf_part(&mut self, elem: &RawXmlElement, is_header: bool) -> Result<String, IoError> {
        let (part_path, rels_path, root_tag) = if is_header {
            let n = self.sections.header_parts.len() + 1;
            (
                format!("word/header{n}.xml"),
                format!("word/_rels/header{n}.xml.rels"),
                "w:hdr",
            )
        } else {
            let n = self.sections.footer_parts.len() + 1;
            (
                format!("word/footer{n}.xml"),
                format!("word/_rels/footer{n}.xml.rels"),
                "w:ftr",
            )
        };

        self.active_hf_rels = Some((rels_path.clone(), PartRelAlloc::default()));
        let mut inner = String::new();
        let mut state = StoryStreamState::default();
        emit_block_children(
            self,
            &mut inner,
            &mut state,
            elem,
            StoryKind::HeaderFooter,
            0,
        )?;
        flush_unclosed_story_markers(self, &mut inner, &mut state);
        if inner.is_empty() {
            inner.push_str("<w:p/>");
        }

        let xml = format!(
            r#"{XML_HEADER}<{root_tag} xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">{inner}</{root_tag}>"#
        );
        let took_alloc = self.active_hf_rels.take();
        let has_rels = took_alloc.as_ref().is_some_and(|(_, a)| !a.is_empty());
        if !has_rels {
            let existing = if is_header {
                &self.sections.header_parts
            } else {
                &self.sections.footer_parts
            };
            if let Some((ep, _)) = existing.iter().find(|(ep, ex)| {
                let er = hf_rels_path_for(ep);
                ex == &xml && !self.sections.part_rels.contains_key(&er)
            }) {
                return Ok(ep.clone());
            }
        }
        if let Some((path, alloc)) = took_alloc
            && !alloc.is_empty()
        {
            self.sections.part_rels.insert(path, alloc);
        }
        if is_header {
            self.sections.header_parts.push((part_path.clone(), xml));
        } else {
            self.sections.footer_parts.push((part_path.clone(), xml));
        }
        Ok(part_path)
    }
}

struct OpcStaticParts<'a> {
    doc_xml: &'a str,
    styles_xml: &'a str,
    numbering_xml: &'a str,
    settings_xml: &'a str,
    core_xml: Option<&'a str>,
    comments_parts: Option<&'a (String, String)>,
}

#[cfg(test)]
mod tests;
