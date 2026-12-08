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

/// Decodes OpenDocument Text (`.odt`) `bytes` into a canonical [`OoxmlPackage`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::InvalidInput`] on empty input or
/// malformed package structure, [`IoError::UnsupportedFormat`] when the package is not a valid ODT
/// text document (`content.xml` / `<office:text>` missing), [`IoError::LimitExceeded`] when ODT
/// resource limits are exceeded, or [`IoError::Store`] / [`IoError::Engine`] when generated OPC
/// XML fails validation.
pub fn import_odt_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    if bytes.is_empty() {
        return Err(IoError::InvalidInput(
            "ODT input bytes are empty".to_owned(),
        ));
    }
    let archive = read_odt_package(bytes, &opts.limits, &opts.cancel)?;

    let content_bytes = archive.entries.get("content.xml").ok_or_else(|| {
        IoError::UnsupportedFormat("missing content.xml in ODT archive".to_owned())
    })?;
    let content_root = read_xml_bounded(content_bytes, &opts.limits).map_err(map_store_error)?;
    validate_content_root(&content_root)?;

    opts.cancel.check()?;
    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let styles_root = parse_optional_styles_xml(&archive, &opts.limits, &opts.cancel)?;
    let meta_xml = parse_optional_meta_xml(&archive, &opts.limits, &mut warnings, &opts.cancel)?;

    import_odf_roots(
        &content_root,
        styles_root.as_ref(),
        meta_xml,
        &archive,
        FormatId::Odt,
        opts,
        warnings,
    )
}

pub(crate) fn import_odf_roots(
    content_root: &RawXmlElement,
    styles_root: Option<&RawXmlElement>,
    meta_xml: Option<String>,
    archive: &OdtRawArchive,
    format: FormatId,
    opts: &ImportOptions,
    warnings: WarningCollector,
) -> Result<ImportResult, IoError> {
    let office_text = find_office_text(content_root).ok_or_else(|| {
        IoError::UnsupportedFormat("ODF document missing <office:body><office:text>".to_owned())
    })?;
    let catalog = OdtStyleCatalog::parse(styles_root, content_root)?;
    let mut ctx = OdtImportContext::new(archive, &catalog, opts, warnings);
    for w in catalog.warnings() {
        ctx.warnings.push(w.clone());
    }

    ctx.prescan_office_text(office_text)?;
    let body_xml = emit_main_body(&mut ctx, office_text)?;

    let doc_xml = wrap_document_xml(&body_xml, catalog.page_background_color())?;
    let styles_xml = catalog.build_styles_xml()?;
    let comments_parts = build_comments_parts(&mut ctx)?;
    let numbering_xml = catalog.build_numbering_xml(&ctx.list_mgr.instances)?;
    let settings_xml = build_settings_xml(&ctx, &catalog);

    let package_bytes = assemble_opc_zip(
        &mut ctx,
        OpcStaticParts {
            doc_xml: &doc_xml,
            styles_xml: &styles_xml,
            numbering_xml: &numbering_xml,
            settings_xml: &settings_xml,
            core_xml: meta_xml.as_deref(),
            comments_parts: comments_parts.as_ref(),
        },
    )?;

    opts.cancel.check()?;
    let (package, store_warnings) =
        OoxmlPackage::from_bytes(&package_bytes, &opts.limits).map_err(map_store_error)?;
    for warning in store_warnings {
        ctx.warnings.push(warning);
    }
    Ok(ImportResult {
        package,
        format,
        warnings: ctx.warnings.into_warnings(),
        lossy_source: true,
    })
}

fn validate_content_root(root: &RawXmlElement) -> Result<(), IoError> {
    if root.namespace.as_str() == ODF_OFFICE_NS
        && matches!(root.local_name.as_ref(), "document-content" | "document")
    {
        Ok(())
    } else {
        Err(IoError::UnsupportedFormat(format!(
            "unexpected ODT content root <{}>",
            root.local_name
        )))
    }
}

fn find_office_text(content_root: &RawXmlElement) -> Option<&RawXmlElement> {
    let body = element_children(content_root)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "body")?;
    element_children(body)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "text")
}

fn parse_optional_styles_xml(
    archive: &OdtRawArchive,
    limits: &ResourceLimits,
    cancel: &CancellationToken,
) -> Result<Option<RawXmlElement>, IoError> {
    cancel.check()?;
    let Some(bytes) = archive.entries.get("styles.xml") else {
        return Ok(None);
    };
    let root = read_xml_bounded(bytes, limits).map_err(map_store_error)?;
    if root.namespace.as_str() != ODF_OFFICE_NS || root.local_name.as_ref() != "document-styles" {
        return Err(IoError::InvalidInput(
            "styles.xml root is not <office:document-styles>".to_owned(),
        ));
    }
    Ok(Some(root))
}

fn parse_optional_meta_xml(
    archive: &OdtRawArchive,
    limits: &ResourceLimits,
    warnings: &mut WarningCollector,
    cancel: &CancellationToken,
) -> Result<Option<String>, IoError> {
    cancel.check()?;
    let Some(bytes) = archive.entries.get("meta.xml") else {
        return Ok(None);
    };
    let root = match read_xml_bounded(bytes, limits) {
        Ok(el) => el,
        Err(err) => {
            let mapped = map_store_error(err);
            if matches!(mapped, IoError::LimitExceeded(_)) {
                return Err(mapped);
            }
            push_warn(
                warnings,
                ImportWarningKind::UnreadablePart,
                Some("meta.xml"),
                format!("skipped malformed ODT metadata: {mapped}"),
            );
            return Ok(None);
        }
    };
    let Some(meta_elem) = element_children(&root)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "meta")
    else {
        return Ok(None);
    };
    build_core_properties_xml(meta_elem)
}

pub(crate) fn build_core_properties_xml_from_doc_root(
    root: &RawXmlElement,
) -> Result<Option<String>, IoError> {
    let Some(meta_elem) = element_children(root)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "meta")
    else {
        return Ok(None);
    };
    build_core_properties_xml(meta_elem)
}

fn build_core_properties_xml(meta: &RawXmlElement) -> Result<Option<String>, IoError> {
    let props = parse_meta_fields(meta);
    if props.is_empty() {
        return Ok(None);
    }
    let mut xml = String::with_capacity(512);
    let _ = write!(
        xml,
        r#"{XML_HEADER}<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}" xmlns:dcmitype="{DCMITYPE_NS}" xmlns:xsi="{XSI_NS}">"#
    );
    write_opt_xml_elem(&mut xml, "dc:title", props.title.as_deref())?;
    write_opt_xml_elem(&mut xml, "dc:subject", props.subject.as_deref())?;
    write_opt_xml_elem(&mut xml, "dc:creator", props.creator.as_deref())?;
    if !props.keywords.is_empty() {
        let joined = props.keywords.join(", ");
        write_opt_xml_elem(&mut xml, "cp:keywords", Some(&joined))?;
    }
    write_opt_xml_elem(&mut xml, "dc:description", props.description.as_deref())?;
    write_opt_xml_elem(&mut xml, "dc:language", props.language.as_deref())?;
    if let Some(created) = props.created.as_deref() {
        let esc = escape_xml(created).map_err(map_store_error)?;
        let _ = write!(
            xml,
            r#"<dcterms:created xsi:type="dcterms:W3CDTF">{esc}</dcterms:created>"#
        );
    }
    if let Some(modified) = props.modified.as_deref() {
        let esc = escape_xml(modified).map_err(map_store_error)?;
        let _ = write!(
            xml,
            r#"<dcterms:modified xsi:type="dcterms:W3CDTF">{esc}</dcterms:modified>"#
        );
    }
    xml.push_str("</cp:coreProperties>");
    Ok(Some(xml))
}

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

fn parse_meta_fields(meta: &RawXmlElement) -> OdtMetaFields {
    let mut out = OdtMetaFields::default();
    for child in element_children(meta) {
        let ns = child.namespace.as_str();
        let local = child.local_name.as_ref();
        let text = collect_plain_text(child);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        match (ns, local) {
            (ODF_DC_NS, "title") => out.title = Some(trimmed.to_owned()),
            (ODF_DC_NS, "subject") => out.subject = Some(trimmed.to_owned()),
            (ODF_DC_NS, "creator") => out.creator = Some(trimmed.to_owned()),
            (ODF_DC_NS, "description") => out.description = Some(trimmed.to_owned()),
            (ODF_DC_NS, "language") => out.language = Some(trimmed.to_owned()),
            (ODF_DC_NS, "date") => out.modified = Some(trimmed.to_owned()),
            (ODF_META_NS, "initial-creator") if out.creator.is_none() => {
                out.creator = Some(trimmed.to_owned());
            }
            (ODF_META_NS, "keyword") => out.keywords.push(trimmed.to_owned()),
            (ODF_META_NS, "creation-date") => out.created = Some(trimmed.to_owned()),
            _ => {}
        }
    }
    out
}

fn write_opt_xml_elem(out: &mut String, tag: &str, val: Option<&str>) -> Result<(), IoError> {
    let Some(v) = val.filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let esc = escape_xml(v).map_err(map_store_error)?;
    let _ = write!(out, "<{tag}>{esc}</{tag}>");
    Ok(())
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

fn push_warn(
    collector: &mut WarningCollector,
    kind: ImportWarningKind,
    part: Option<&str>,
    message: String,
) {
    collector.push(ImportWarning {
        kind,
        part: part.map(str::to_owned),
        message,
    });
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

fn parse_changed_region(region: &RawXmlElement, region_id: &str) -> Option<ChangedRegion> {
    for child in element_children(region) {
        if child.namespace.as_str() != ODF_TEXT_NS {
            continue;
        }
        let local = child.local_name.as_ref();
        let (author, date) = parse_change_info(child);
        let kind = match local {
            "insertion" => ChangedKind::Insertion,
            "format-change" => ChangedKind::FormatChange,
            "deletion" => ChangedKind::Deletion(extract_deletion_nodes(child)),
            _ => continue,
        };
        return Some(ChangedRegion {
            region_id: region_id.to_owned(),
            kind,
            author,
            date,
        });
    }
    None
}

fn attr_xml_id(elem: &RawXmlElement) -> Option<&str> {
    elem.attributes
        .iter()
        .find(|a| {
            a.local_name.as_ref() == "id"
                && matches!(
                    a.namespace.as_str(),
                    "http://www.w3.org/XML/1998/namespace" | ODF_TEXT_NS
                )
        })
        .map(|a| a.value.as_ref())
        .filter(|s| !s.is_empty())
}

fn parse_change_info(action: &RawXmlElement) -> (Option<String>, Option<String>) {
    let Some(info) = element_children(action)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "change-info")
    else {
        return (None, None);
    };
    let mut author = None;
    let mut date = None;
    for child in element_children(info) {
        match (child.namespace.as_str(), child.local_name.as_ref()) {
            (ODF_DC_NS, "creator") => {
                let s = collect_plain_text(child);
                if !s.trim().is_empty() {
                    author = Some(s.trim().to_owned());
                }
            }
            (ODF_DC_NS, "date") => {
                let s = collect_plain_text(child);
                if !s.trim().is_empty() {
                    date = Some(s.trim().to_owned());
                }
            }
            _ => {}
        }
    }
    (author, date)
}

fn extract_deletion_nodes(deletion: &RawXmlElement) -> Vec<RawXmlNode> {
    let mut out = Vec::new();
    for child in &deletion.children {
        match child {
            RawXmlNode::Element(el) => {
                if el.namespace.as_str() == ODF_OFFICE_NS && el.local_name.as_ref() == "change-info"
                {
                    continue;
                }
                if el.namespace.as_str() == ODF_TEXT_NS
                    && matches!(el.local_name.as_ref(), "p" | "h")
                {
                    out.extend(el.children.iter().cloned());
                } else {
                    out.push(child.clone());
                }
            }
            RawXmlNode::Text(_) => out.push(child.clone()),
        }
    }
    out
}

fn collect_plain_text(elem: &RawXmlElement) -> String {
    let mut out = String::new();
    let mut stack = vec![elem];
    while let Some(cur) = stack.pop() {
        for child in cur.children.iter().rev() {
            match child {
                RawXmlNode::Text(t) => out.push_str(t),
                RawXmlNode::Element(ce) => stack.push(ce),
            }
        }
    }
    out
}

fn collect_plain_text_forward(elem: &RawXmlElement) -> String {
    let mut out = String::new();
    collect_plain_text_rec(elem, &mut out, 0);
    out
}

fn collect_plain_text_rec(elem: &RawXmlElement, out: &mut String, depth: usize) {
    if depth > MAX_ODT_NESTING_DEPTH {
        return;
    }
    for child in &elem.children {
        match child {
            RawXmlNode::Text(t) => out.push_str(t),
            RawXmlNode::Element(ce) => {
                if ce.namespace.as_str() == ODF_TEXT_NS && ce.local_name.as_ref() == "s" {
                    let c = odf_attr(ce, ODF_TEXT_NS, "c")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(1)
                        .min(MAX_ODT_SPACE_COUNT);
                    for _ in 0..c {
                        out.push(' ');
                    }
                } else {
                    collect_plain_text_rec(ce, out, depth + 1);
                }
            }
        }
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

fn emit_main_body(
    ctx: &mut OdtImportContext<'_>,
    office_text: &RawXmlElement,
) -> Result<String, IoError> {
    let mut body = String::with_capacity(4096);
    let mut state = StoryStreamState::default();
    emit_block_children(
        ctx,
        &mut body,
        &mut state,
        office_text,
        StoryKind::MainBody,
        0,
    )?;
    flush_unclosed_story_markers(ctx, &mut body, &mut state);
    ctx.emit_final_sect_pr(&mut body)?;
    Ok(body)
}

fn flush_unclosed_story_markers(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
) {
    let open_bms = std::mem::take(&mut state.open_bookmarks);
    for (name, ids) in open_bms {
        for id in ids {
            let _ = write!(out, r#"<w:bookmarkEnd w:id="{id}"/>"#);
            ctx.warn(
                ImportWarningKind::Repair,
                None,
                format!("auto-closed unclosed ODT bookmark `{name}`"),
            );
        }
    }
    let open_comments = std::mem::take(&mut state.open_comment_anchors);
    for (name, cid) in open_comments {
        let _ = write!(
            out,
            r#"<w:commentRangeEnd w:id="{cid}"/><w:p><w:r><w:commentReference w:id="{cid}"/></w:r></w:p>"#
        );
        ctx.warn(
            ImportWarningKind::Repair,
            None,
            format!("auto-closed unclosed ODT annotation `{name}`"),
        );
    }
}

fn emit_block_children(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    container: &RawXmlElement,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    if depth > MAX_ODT_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "ODT block nesting depth exceeds {MAX_ODT_NESTING_DEPTH}"
        )));
    }
    for child in element_children(container) {
        ctx.cancel.check()?;
        emit_one_block_element(ctx, out, state, child, story, depth)?;
    }
    Ok(())
}

fn emit_one_block_element(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    elem: &RawXmlElement,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    let ns = elem.namespace.as_str();
    let local = elem.local_name.as_ref();
    match (ns, local) {
        (ODF_TEXT_NS, "p" | "h") => emit_paragraph(ctx, out, state, elem, story, None),
        (ODF_TEXT_NS, "list") => emit_list_block(ctx, out, state, elem, story, None, depth),
        (ODF_TABLE_NS, "table") => emit_table_block(ctx, out, state, elem, story, depth),
        (
            ODF_TEXT_NS,
            "section" | "table-of-content" | "alphabetical-index" | "illustration-index"
            | "table-index" | "object-index" | "user-index" | "bibliography" | "index-body",
        ) => emit_block_children(ctx, out, state, elem, story, depth + 1),
        (ODF_TEXT_NS, "index-title") => {
            emit_block_children(ctx, out, state, elem, story, depth + 1)
        }
        (
            ODF_TEXT_NS,
            "soft-page-break" | "tracked-changes" | "sequence-decls" | "variable-decls"
            | "user-field-decls" | "database-display",
        ) => Ok(()),
        (ODF_OFFICE_NS, "forms") => Ok(()),
        (ODF_TEXT_NS, "bookmark" | "bookmark-start" | "bookmark-end") => {
            emit_block_bookmark(ctx, out, state, elem, local)
        }
        (ODF_TEXT_NS, "change-start" | "change-end") => {
            handle_change_boundary(ctx, state, elem, local == "change-start", true);
            Ok(())
        }
        (ODF_TEXT_NS, "change") => emit_block_deletion_change(ctx, out, state, elem, story),
        (ODF_OFFICE_NS, "annotation" | "annotation-end") => {
            emit_block_annotation(ctx, out, state, elem, local)
        }
        (ODF_DRAW_NS, "frame" | "custom-shape" | "rect" | "ellipse" | "line" | "g") => {
            emit_block_drawing(ctx, out, elem, story)
        }
        _ => Ok(()),
    }
}

fn emit_block_bookmark(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    elem: &RawXmlElement,
    local: &str,
) -> Result<(), IoError> {
    let mut tmp = String::new();
    let Some(name) = odf_attr(elem, ODF_TEXT_NS, "name").filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let esc_name = escape_xml_attr(name).map_err(map_store_error)?;
    match local {
        "bookmark" => {
            let id = ctx.alloc_bookmark_id();
            let _ = write!(
                tmp,
                r#"<w:bookmarkStart w:id="{id}" w:name="{esc_name}"/><w:bookmarkEnd w:id="{id}"/>"#
            );
        }
        "bookmark-start" => {
            let id = ctx.alloc_bookmark_id();
            state
                .open_bookmarks
                .entry(name.to_owned())
                .or_default()
                .push(id);
            let _ = write!(tmp, r#"<w:bookmarkStart w:id="{id}" w:name="{esc_name}"/>"#);
        }
        "bookmark-end" => {
            if let Some(ids) = state.open_bookmarks.get_mut(name)
                && let Some(id) = ids.pop()
            {
                if ids.is_empty() {
                    state.open_bookmarks.remove(name);
                }
                let _ = write!(tmp, r#"<w:bookmarkEnd w:id="{id}"/>"#);
            }
        }
        _ => {}
    }
    out.push_str(&tmp);
    Ok(())
}

fn emit_block_annotation(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    elem: &RawXmlElement,
    local: &str,
) -> Result<(), IoError> {
    if local == "annotation" {
        let Some(idx) = ctx.lookup_annotation_idx(elem) else {
            return Ok(());
        };
        let entry = ctx.comments.entries[idx].clone();
        if entry.is_resolved_reply {
            return Ok(());
        }
        let cid = entry.cid;
        if let Some(name) = odf_attr(elem, ODF_OFFICE_NS, "name").filter(|s| !s.is_empty())
            && entry.has_end_marker
        {
            state.open_comment_anchors.insert(name.to_owned(), cid);
            let _ = write!(out, r#"<w:commentRangeStart w:id="{cid}"/>"#);
        } else {
            let _ = write!(
                out,
                r#"<w:p><w:commentRangeStart w:id="{cid}"/><w:commentRangeEnd w:id="{cid}"/><w:r><w:commentReference w:id="{cid}"/></w:r></w:p>"#
            );
        }
    } else if let Some(name) = odf_attr(elem, ODF_OFFICE_NS, "name").filter(|s| !s.is_empty())
        && let Some(cid) = state.open_comment_anchors.remove(name)
    {
        let _ = write!(
            out,
            r#"<w:commentRangeEnd w:id="{cid}"/><w:p><w:r><w:commentReference w:id="{cid}"/></w:r></w:p>"#
        );
    }
    Ok(())
}

fn emit_block_deletion_change(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    elem: &RawXmlElement,
    story: StoryKind,
) -> Result<(), IoError> {
    let Some(cid) = odf_attr(elem, ODF_TEXT_NS, "change-id").filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let Some(region) = ctx.changed_regions.get(cid).cloned() else {
        return Ok(());
    };
    let ChangedKind::Deletion(nodes) = &region.kind else {
        return Ok(());
    };
    if nodes.is_empty() {
        return Ok(());
    }
    if story == StoryKind::MainBody {
        ctx.sections.section_has_content = true;
    }
    out.push_str("<w:p>");
    let mut del_xml = String::new();
    emit_deletion_nodes(ctx, &mut del_xml, state, nodes, &region, story)?;
    out.push_str(&del_xml);
    out.push_str("</w:p>");
    Ok(())
}

fn emit_block_drawing(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    elem: &RawXmlElement,
    story: StoryKind,
) -> Result<(), IoError> {
    if story == StoryKind::MainBody {
        ctx.sections.section_has_content = true;
    }
    out.push_str("<w:p>");
    if elem.local_name.as_ref() == "frame" {
        if let Some(drawing_xml) = convert_draw_frame(ctx, elem, story)? {
            let _ = write!(out, "<w:r>{drawing_xml}</w:r>");
        }
    } else {
        ctx.warn(
            ImportWarningKind::Loss,
            None,
            format!(
                "skipped unsupported ODT drawing element <draw:{}>",
                elem.local_name
            ),
        );
    }
    out.push_str("</w:p>");
    Ok(())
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

fn trim_items_trailing_raw_whitespace(items: &mut Vec<ParaItem>) -> bool {
    let mut stopped_at_visual = false;
    for item in items.iter_mut().rev() {
        match item {
            ParaItem::Text {
                text,
                is_explicit_ws: false,
                ..
            } => {
                while text.ends_with(' ') {
                    text.pop();
                }
                if !text.is_empty() {
                    stopped_at_visual = true;
                    break;
                }
            }
            ParaItem::Text {
                is_explicit_ws: true,
                ..
            }
            | ParaItem::Tab { .. }
            | ParaItem::LineBreak { .. } => {
                stopped_at_visual = true;
                break;
            }
            ParaItem::Hyperlink { items: sub, .. } => {
                if trim_items_trailing_raw_whitespace(sub) {
                    stopped_at_visual = true;
                    break;
                }
            }
            ParaItem::RawInlineXml(raw) if is_visual_inline_xml(raw) => {
                stopped_at_visual = true;
                break;
            }
            ParaItem::RawInlineXml(_) => {}
        }
    }
    items.retain(|it| match it {
        ParaItem::Text {
            text,
            is_explicit_ws: false,
            ..
        } => !text.is_empty(),
        ParaItem::Hyperlink { items: sub, .. } => !sub.is_empty(),
        _ => true,
    });
    stopped_at_visual
}

fn same_changed_region(a: Option<&ChangedRegion>, b: Option<&ChangedRegion>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.region_id == y.region_id && x.author == y.author && x.date == y.date
        }
        _ => false,
    }
}

fn same_emitted_run_format(a: &RunFormat, b: &RunFormat) -> bool {
    if a == b {
        return true;
    }
    let (mut ra, mut rb) = (String::new(), String::new());
    write_rpr_inner_xml(&mut ra, &a.text_props, a.r_style_id.as_deref()).is_ok()
        && write_rpr_inner_xml(&mut rb, &b.text_props, b.r_style_id.as_deref()).is_ok()
        && ra == rb
}

/// Coalesces adjacent text items (e.g. raw text + `<text:s/>`) sharing identical run formatting
/// and revision markers so round-tripped whitespace escaping does not split `<w:r>` runs.
fn coalesce_adjacent_text_items(items: &mut Vec<ParaItem>) {
    let prev = std::mem::take(items);
    let mut out: Vec<ParaItem> = Vec::with_capacity(prev.len());
    for item in prev {
        match item {
            ParaItem::Hyperlink {
                target,
                items: mut sub,
            } => {
                coalesce_adjacent_text_items(&mut sub);
                out.push(ParaItem::Hyperlink { target, items: sub });
            }
            ParaItem::Text {
                text,
                is_explicit_ws,
                fmt,
                rev_ins,
                rev_fmt,
            } => {
                if let Some(ParaItem::Text {
                    text: last_text,
                    is_explicit_ws: last_ws,
                    fmt: last_fmt,
                    rev_ins: last_ins,
                    rev_fmt: last_rev_fmt,
                }) = out.last_mut()
                    && same_emitted_run_format(last_fmt, &fmt)
                    && same_changed_region(last_ins.as_ref(), rev_ins.as_ref())
                    && same_changed_region(last_rev_fmt.as_ref(), rev_fmt.as_ref())
                {
                    last_text.push_str(&text);
                    *last_ws |= is_explicit_ws;
                } else {
                    out.push(ParaItem::Text {
                        text,
                        is_explicit_ws,
                        fmt,
                        rev_ins,
                        rev_fmt,
                    });
                }
            }
            other => out.push(other),
        }
    }
    *items = out;
}

fn is_visual_inline_xml(raw: &str) -> bool {
    !raw.starts_with("<w:bookmarkStart ")
        && !raw.starts_with("<w:bookmarkEnd ")
        && !raw.starts_with("<w:commentRangeStart ")
        && !raw.starts_with("<w:commentRangeEnd ")
}

fn emit_paragraph(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    elem: &RawXmlElement,
    story: StoryKind,
    num_pr: Option<(u32, u8)>,
) -> Result<(), IoError> {
    let scope = story.style_scope();
    let style_name = odf_attr(elem, ODF_TEXT_NS, "style-name");
    let resolved = ctx.catalog.resolve_paragraph(scope, style_name);

    let mut direct_para = resolved.direct_para_props.clone();
    if elem.local_name.as_ref() == "h"
        && let Some(lvl) = odf_attr(elem, ODF_TEXT_NS, "outline-level")
            .and_then(|v| v.trim().parse::<u8>().ok())
            .filter(|&v| v >= 1)
    {
        let zero_based = lvl.saturating_sub(1).min(8);
        if direct_para.outline_lvl.is_some() || resolved.named_outline_lvl != Some(zero_based) {
            direct_para.outline_lvl = Some(zero_based);
        }
    }

    if story == StoryKind::MainBody {
        ctx.before_body_block_master(
            out,
            resolved.master_page_name.as_deref(),
            direct_para.page_number_start,
        )?;
        ctx.sections.section_has_content = true;
    }

    let base_fmt = RunFormat {
        r_style_id: None,
        text_props: resolved.direct_text_props.clone(),
        effective_hp: resolved.effective_font_size_hp,
    };

    let mut para_rev_fmt = state
        .para_started_rev_fmt
        .take()
        .or_else(|| state.active_rev_fmt.last().cloned());
    state.para_started_rev_fmt = None;
    let mut collector = ParaCollector::new();
    collect_inline_children(ctx, state, &mut collector, elem, &base_fmt, story, 0)?;
    collector.trim_trailing_raw_whitespace();
    coalesce_adjacent_text_items(&mut collector.items);
    let inline_para_rev = state.para_started_rev_fmt.take();
    if para_rev_fmt.is_none() {
        para_rev_fmt = inline_para_rev;
    }

    if story != StoryKind::Comment
        && let Some(dc) = resolved.effective_drop_cap.as_ref()
        && try_emit_drop_cap_paragraph(
            ctx,
            out,
            &DropCapEmitInput {
                dc,
                scope,
                direct_para: &direct_para,
                resolved: &resolved,
                num_pr,
                para_rev_fmt: para_rev_fmt.as_ref(),
                items: &collector.items,
            },
        )?
    {
        return Ok(());
    }
    direct_para.drop_cap = None;

    write_single_paragraph_xml(
        ctx,
        out,
        &ParaXmlHeader {
            para_props: &direct_para,
            p_style_id: resolved.p_style_id.as_deref(),
            num_pr,
            direct_text_props: &resolved.direct_text_props,
            para_rev_fmt: para_rev_fmt.as_ref(),
        },
        &collector.items,
    )?;

    if direct_para.break_after_page == Some(true) && story != StoryKind::Comment {
        out.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
    }
    Ok(())
}

struct ParaXmlHeader<'a> {
    para_props: &'a OdtParaProps,
    p_style_id: Option<&'a str>,
    num_pr: Option<(u32, u8)>,
    direct_text_props: &'a OdtTextProps,
    para_rev_fmt: Option<&'a ChangedRegion>,
}

fn write_single_paragraph_xml(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    hdr: &ParaXmlHeader<'_>,
    items: &[ParaItem],
) -> Result<(), IoError> {
    let mut ppr_inner = String::new();
    write_ppr_inner_xml(&mut ppr_inner, hdr.para_props, hdr.p_style_id, hdr.num_pr)?;
    if !hdr.direct_text_props.is_empty() {
        let mut rpr = String::new();
        write_rpr_inner_xml(&mut rpr, hdr.direct_text_props, None)?;
        if !rpr.is_empty() {
            let _ = write!(ppr_inner, "<w:rPr>{rpr}</w:rPr>");
        }
    }
    if let Some(p_rev) = hdr.para_rev_fmt {
        write_ppr_change_xml(ctx, &mut ppr_inner, p_rev)?;
    }
    out.push_str("<w:p>");
    if !ppr_inner.is_empty() {
        let _ = write!(out, "<w:pPr>{ppr_inner}</w:pPr>");
    }
    serialize_para_items(ctx, items, out)?;
    out.push_str("</w:p>");
    Ok(())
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

fn try_emit_drop_cap_paragraph(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    input: &DropCapEmitInput<'_>,
) -> Result<bool, IoError> {
    let target_chars = if input.dc.whole_word {
        let w = leading_word_grapheme_count(input.items);
        if w == 0 {
            return Ok(false);
        }
        w
    } else {
        usize::from(
            input
                .dc
                .char_count
                .clamp(DropCapSpec::MIN_CHARS, DropCapSpec::MAX_CHARS),
        )
    };

    let (mut frame_items, body_items, _) = split_para_items_at_graphemes(input.items, target_chars);
    if !has_non_ws_text(&frame_items) {
        return Ok(false);
    }

    let dc_style = input.dc.style_name.as_deref().map(|s| {
        ctx.catalog
            .resolve_text(input.scope, Some(s), input.resolved.effective_font_size_hp)
    });
    if dc_style.is_some() || input.dc.font_family.is_some() {
        apply_drop_cap_style(
            &mut frame_items,
            dc_style.as_ref(),
            input.dc.font_family.as_deref(),
            input.resolved.effective_font_size_hp,
        );
    }

    if body_items.is_empty() {
        let mut sole_para = input.direct_para.clone();
        sole_para.drop_cap = Some(input.dc.clone());
        write_single_paragraph_xml(
            ctx,
            out,
            &ParaXmlHeader {
                para_props: &sole_para,
                p_style_id: input.resolved.p_style_id.as_deref(),
                num_pr: input.num_pr,
                direct_text_props: &input.resolved.direct_text_props,
                para_rev_fmt: input.para_rev_fmt,
            },
            &frame_items,
        )?;
    } else {
        let frame_para = OdtParaProps {
            drop_cap: Some(input.dc.clone()),
            break_before_page: input.direct_para.break_before_page,
            suppress_line_numbers: input.direct_para.suppress_line_numbers,
            hyphenate: input.direct_para.hyphenate,
            ..OdtParaProps::default()
        };
        let empty_text = OdtTextProps::default();
        write_single_paragraph_xml(
            ctx,
            out,
            &ParaXmlHeader {
                para_props: &frame_para,
                p_style_id: None,
                num_pr: None,
                direct_text_props: &empty_text,
                para_rev_fmt: None,
            },
            &frame_items,
        )?;

        let mut body_para = input.direct_para.clone();
        body_para.drop_cap = None;
        body_para.break_before_page = None;
        write_single_paragraph_xml(
            ctx,
            out,
            &ParaXmlHeader {
                para_props: &body_para,
                p_style_id: input.resolved.p_style_id.as_deref(),
                num_pr: input.num_pr,
                direct_text_props: &input.resolved.direct_text_props,
                para_rev_fmt: input.para_rev_fmt,
            },
            &body_items,
        )?;
    }

    if input.direct_para.break_after_page == Some(true) {
        out.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
    }
    Ok(true)
}

fn leading_word_grapheme_count(items: &[ParaItem]) -> usize {
    let mut word = String::new();
    let mut started = false;
    collect_leading_word_chars(items, &mut word, &mut started);
    if !started {
        return 0;
    }
    count_graphemes(&word).clamp(
        usize::from(DropCapSpec::MIN_CHARS),
        usize::from(DropCapSpec::MAX_CHARS),
    )
}

fn collect_leading_word_chars(items: &[ParaItem], buf: &mut String, started: &mut bool) -> bool {
    for item in items {
        match item {
            ParaItem::Text { text, .. } => {
                for ch in text.chars() {
                    if ch.is_whitespace() {
                        return true;
                    }
                    *started = true;
                    buf.push(ch);
                }
            }
            ParaItem::Hyperlink { items: sub, .. } => {
                if collect_leading_word_chars(sub, buf, started) {
                    return true;
                }
            }
            ParaItem::RawInlineXml(raw) if !is_visual_inline_xml(raw) => {}
            ParaItem::Tab { .. } | ParaItem::LineBreak { .. } | ParaItem::RawInlineXml(_) => {
                return true;
            }
        }
    }
    false
}

fn split_para_items_at_graphemes(
    items: &[ParaItem],
    mut remaining: usize,
) -> (Vec<ParaItem>, Vec<ParaItem>, usize) {
    let mut head = Vec::new();
    let mut tail = Vec::new();
    for item in items {
        if remaining == 0 {
            tail.push(item.clone());
            continue;
        }
        match item {
            ParaItem::Text { .. } => {
                remaining = split_text_item(item, remaining, &mut head, &mut tail);
            }
            ParaItem::Hyperlink { target, items: sub } => {
                let (sh, st, rem) = split_para_items_at_graphemes(sub, remaining);
                remaining = rem;
                if !sh.is_empty() {
                    head.push(ParaItem::Hyperlink {
                        target: target.clone(),
                        items: sh,
                    });
                }
                if !st.is_empty() {
                    tail.push(ParaItem::Hyperlink {
                        target: target.clone(),
                        items: st,
                    });
                }
            }
            ParaItem::RawInlineXml(raw) if !is_visual_inline_xml(raw) => {
                head.push(item.clone());
            }
            ParaItem::Tab { .. } | ParaItem::LineBreak { .. } | ParaItem::RawInlineXml(_) => {
                remaining = 0;
                tail.push(item.clone());
            }
        }
    }
    (head, tail, remaining)
}

fn split_text_item(
    item: &ParaItem,
    remaining: usize,
    head: &mut Vec<ParaItem>,
    tail: &mut Vec<ParaItem>,
) -> usize {
    let ParaItem::Text {
        text,
        is_explicit_ws,
        fmt,
        rev_ins,
        rev_fmt,
    } = item
    else {
        return remaining;
    };
    let g_len = count_graphemes(text);
    if g_len == 0 {
        head.push(item.clone());
        return remaining;
    }
    if g_len <= remaining {
        head.push(item.clone());
        return remaining - g_len;
    }
    let split_at = nth_grapheme_byte_offset(text, remaining);
    let (left, right) = text.split_at(split_at);
    if !left.is_empty() {
        head.push(ParaItem::Text {
            text: left.to_owned(),
            is_explicit_ws: *is_explicit_ws,
            fmt: fmt.clone(),
            rev_ins: rev_ins.clone(),
            rev_fmt: rev_fmt.clone(),
        });
    }
    if !right.is_empty() {
        tail.push(ParaItem::Text {
            text: right.to_owned(),
            is_explicit_ws: *is_explicit_ws,
            fmt: fmt.clone(),
            rev_ins: rev_ins.clone(),
            rev_fmt: rev_fmt.clone(),
        });
    }
    0
}

fn has_non_ws_text(items: &[ParaItem]) -> bool {
    items.iter().any(|item| match item {
        ParaItem::Text { text, .. } => text.chars().any(|c| !c.is_whitespace()),
        ParaItem::Hyperlink { items: sub, .. } => has_non_ws_text(sub),
        _ => false,
    })
}

fn apply_drop_cap_style(
    items: &mut [ParaItem],
    dc_style: Option<&ResolvedOdtTextStyle>,
    fallback_font_family: Option<&str>,
    base_hp: u32,
) {
    for item in items {
        match item {
            ParaItem::Text { fmt, .. }
            | ParaItem::Tab { fmt, .. }
            | ParaItem::LineBreak { fmt, .. } => {
                if let Some(st) = dc_style {
                    if fmt.r_style_id.is_none()
                        && let Some(sid) = &st.r_style_id
                    {
                        fmt.r_style_id = Some(sid.clone());
                    }
                    fmt.text_props.merge_from(&st.direct_text_props, base_hp);
                }
                if fmt.text_props.font_family.is_none()
                    && let Some(ff) = fallback_font_family
                {
                    fmt.text_props.font_family = Some(ff.to_owned());
                }
            }
            ParaItem::Hyperlink { items: sub, .. } => {
                apply_drop_cap_style(sub, dc_style, fallback_font_family, base_hp);
            }
            ParaItem::RawInlineXml(_) => {}
        }
    }
}

fn collect_inline_children(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    elem: &RawXmlElement,
    fmt: &RunFormat,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    collect_inline_nodes(ctx, state, collector, &elem.children, fmt, story, depth)
}

fn collect_inline_nodes(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    nodes: &[RawXmlNode],
    fmt: &RunFormat,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    if depth > MAX_ODT_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "ODT inline nesting depth exceeds {MAX_ODT_NESTING_DEPTH}"
        )));
    }
    for child in nodes {
        ctx.cancel.check()?;
        match child {
            RawXmlNode::Text(raw) => {
                let rev_ins = state.active_rev_ins.last();
                let rev_fmt = state.active_rev_fmt.last();
                collector.push_raw_text(raw, fmt, rev_ins, rev_fmt);
            }
            RawXmlNode::Element(ce) => {
                collect_inline_element(ctx, state, collector, ce, fmt, story, depth)?;
            }
        }
    }
    Ok(())
}

fn collect_inline_element(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    fmt: &RunFormat,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    let ns = ce.namespace.as_str();
    let local = ce.local_name.as_ref();
    match (ns, local) {
        (ODF_TEXT_NS, "span") => collect_span_element(ctx, state, collector, ce, fmt, story, depth),
        (ODF_TEXT_NS, "s") => collect_space_element(ctx, state, collector, ce, fmt),
        (ODF_TEXT_NS, "tab") => {
            let rev_ins = state.active_rev_ins.last().cloned();
            collector.push_non_text_visual(ParaItem::Tab {
                fmt: fmt.clone(),
                rev_ins,
            });
            Ok(())
        }
        (ODF_TEXT_NS, "line-break") => {
            let rev_ins = state.active_rev_ins.last().cloned();
            collector.push_non_text_visual(ParaItem::LineBreak {
                fmt: fmt.clone(),
                rev_ins,
            });
            Ok(())
        }
        (ODF_TEXT_NS, "soft-page-break") => Ok(()),
        (ODF_TEXT_NS, "a") => {
            collect_hyperlink_element(ctx, state, collector, ce, fmt, story, depth)
        }
        (ODF_TEXT_NS, "bookmark" | "bookmark-start" | "bookmark-end") => {
            collect_inline_bookmark(ctx, state, collector, ce, local)
        }
        (ODF_TEXT_NS, "note") => collect_inline_note(ctx, collector, ce, fmt, story),
        (
            ODF_TEXT_NS,
            "page-number" | "page-count" | "date" | "time" | "title" | "creator"
            | "initial-creator" | "subject" | "description" | "keywords" | "file-name"
            | "bookmark-ref",
        ) => collect_inline_field(ctx, collector, ce, local, fmt),
        (ODF_DRAW_NS, "frame") => collect_inline_frame(ctx, collector, ce, story),
        (ODF_DRAW_NS, "custom-shape" | "rect" | "ellipse" | "line" | "g") => {
            ctx.warn(
                ImportWarningKind::Loss,
                None,
                format!("skipped unsupported ODT drawing element <draw:{local}>"),
            );
            Ok(())
        }
        (ODF_OFFICE_NS, "annotation" | "annotation-end") => {
            collect_inline_annotation(ctx, state, collector, ce, local)
        }
        (ODF_TEXT_NS, "change-start" | "change-end") => {
            handle_change_boundary(
                ctx,
                state,
                ce,
                local == "change-start",
                !collector.has_visual_content,
            );
            Ok(())
        }
        (ODF_TEXT_NS, "change") => collect_inline_deletion(ctx, state, collector, ce, story),
        (ODF_TEXT_NS, "ruby") => {
            collect_ruby_fallback(ctx, state, collector, ce, fmt, story, depth)
        }
        _ => collect_inline_children(ctx, state, collector, ce, fmt, story, depth + 1),
    }
}

fn collect_span_element(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    outer_fmt: &RunFormat,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    let scope = story.style_scope();
    let style_name = odf_attr(ce, ODF_TEXT_NS, "style-name");
    let resolved = ctx
        .catalog
        .resolve_text(scope, style_name, outer_fmt.effective_hp);

    let mut next_props = outer_fmt.text_props.clone();
    let mut next_r_style = outer_fmt.r_style_id.clone();

    if let Some(new_id) = &resolved.r_style_id {
        if let Some(prev_id) = &next_r_style
            && prev_id != new_id
        {
            let prev_named =
                ctx.catalog
                    .resolve_named_text_props(scope, prev_id, outer_fmt.effective_hp);
            let mut merged_base = prev_named;
            merged_base.merge_from(&next_props, outer_fmt.effective_hp);
            next_props = merged_base;
        }
        next_r_style = Some(new_id.clone());
    }
    next_props.merge_from(&resolved.direct_text_props, outer_fmt.effective_hp);

    let child_fmt = RunFormat {
        r_style_id: next_r_style,
        text_props: next_props,
        effective_hp: resolved.effective_font_size_hp,
    };
    collect_inline_children(ctx, state, collector, ce, &child_fmt, story, depth + 1)
}

fn collect_space_element(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    fmt: &RunFormat,
) -> Result<(), IoError> {
    let count = match odf_attr(ce, ODF_TEXT_NS, "c") {
        Some(raw) => match raw.trim().parse::<usize>() {
            Ok(n) => {
                if n > MAX_ODT_SPACE_COUNT {
                    return Err(IoError::LimitExceeded(format!(
                        "<text:s text:c=\"{n}\"/> exceeds MAX_ODT_SPACE_COUNT ({MAX_ODT_SPACE_COUNT})"
                    )));
                }
                n
            }
            Err(_) => {
                ctx.warn(
                    ImportWarningKind::Repair,
                    None,
                    format!("invalid text:c value `{raw}` treated as 1 space"),
                );
                1
            }
        },
        None => 1,
    };
    let rev_ins = state.active_rev_ins.last();
    let rev_fmt = state.active_rev_fmt.last();
    collector.push_explicit_spaces(count, fmt, rev_ins, rev_fmt);
    Ok(())
}

fn collect_hyperlink_element(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    fmt: &RunFormat,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    let raw_href = odf_attr(ce, ODF_XLINK_NS, "href").unwrap_or("");
    let mut link_fmt = fmt.clone();
    if link_fmt.r_style_id.is_none() {
        link_fmt.r_style_id = Some("Hyperlink".to_owned());
    }

    let mut sub = ParaCollector {
        items: Vec::new(),
        last_raw_was_space: collector.last_raw_was_space,
        has_visual_content: collector.has_visual_content,
    };
    collect_inline_children(ctx, state, &mut sub, ce, &link_fmt, story, depth + 1)?;
    if sub.items.is_empty() && ce.children.is_empty() && !raw_href.is_empty() {
        sub.push_raw_text(raw_href, &link_fmt, None, None);
    }

    collector.last_raw_was_space = sub.last_raw_was_space;
    collector.has_visual_content |= sub.has_visual_content;
    if sub.items.is_empty() {
        return Ok(());
    }

    let target = match resolve_hyperlink_target(raw_href) {
        Some(HyperlinkTarget::External(url)) => {
            let rel_id = ctx.rels_for(story).alloc_rel(REL_TYPE_HYPERLINK, url, true);
            HyperlinkEmitTarget::External(rel_id)
        }
        Some(HyperlinkTarget::Anchor(anchor)) => HyperlinkEmitTarget::Anchor(anchor),
        None => {
            ctx.warn(
                ImportWarningKind::Loss,
                None,
                format!("stripped unsafe or invalid hyperlink URL `{raw_href}`"),
            );
            HyperlinkEmitTarget::Stripped
        }
    };
    collector.items.push(ParaItem::Hyperlink {
        target,
        items: sub.items,
    });
    Ok(())
}

enum HyperlinkTarget {
    External(String),
    Anchor(String),
}

fn resolve_hyperlink_target(raw: &str) -> Option<HyperlinkTarget> {
    let trimmed = raw.trim();
    if let Some(anchor) = trimmed.strip_prefix('#')
        && !anchor.is_empty()
        && is_valid_xml_text(anchor)
    {
        return Some(HyperlinkTarget::Anchor(anchor.to_owned()));
    }
    sanitize_hyperlink_url(trimmed).map(HyperlinkTarget::External)
}

fn collect_inline_bookmark(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    local: &str,
) -> Result<(), IoError> {
    let mut xml = String::new();
    emit_block_bookmark(ctx, &mut xml, state, ce, local)?;
    if !xml.is_empty() {
        collector.items.push(ParaItem::RawInlineXml(xml));
    }
    Ok(())
}

fn collect_inline_annotation(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    local: &str,
) -> Result<(), IoError> {
    if local == "annotation" {
        let Some(idx) = ctx.lookup_annotation_idx(ce) else {
            return Ok(());
        };
        let entry = ctx.comments.entries[idx].clone();
        if entry.is_resolved_reply {
            return Ok(());
        }
        let cid = entry.cid;
        if let Some(name) = odf_attr(ce, ODF_OFFICE_NS, "name").filter(|s| !s.is_empty())
            && entry.has_end_marker
        {
            state.open_comment_anchors.insert(name.to_owned(), cid);
            collector.items.push(ParaItem::RawInlineXml(format!(
                r#"<w:commentRangeStart w:id="{cid}"/>"#
            )));
        } else {
            collector.items.push(ParaItem::RawInlineXml(format!(
                r#"<w:commentRangeStart w:id="{cid}"/><w:commentRangeEnd w:id="{cid}"/><w:r><w:commentReference w:id="{cid}"/></w:r>"#
            )));
        }
    } else if let Some(name) = odf_attr(ce, ODF_OFFICE_NS, "name").filter(|s| !s.is_empty())
        && let Some(cid) = state.open_comment_anchors.remove(name)
    {
        collector.items.push(ParaItem::RawInlineXml(format!(
            r#"<w:commentRangeEnd w:id="{cid}"/><w:r><w:commentReference w:id="{cid}"/></w:r>"#
        )));
    }
    Ok(())
}

fn collect_inline_field(
    _ctx: &mut OdtImportContext<'_>,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    local: &str,
    fmt: &RunFormat,
) -> Result<(), IoError> {
    let instr = match local {
        "page-number" => "PAGE".to_owned(),
        "page-count" => "NUMPAGES".to_owned(),
        "date" => "DATE".to_owned(),
        "time" => "TIME".to_owned(),
        "title" => "TITLE".to_owned(),
        "creator" | "initial-creator" => "AUTHOR".to_owned(),
        "subject" => "SUBJECT".to_owned(),
        "description" => "COMMENTS".to_owned(),
        "keywords" => "KEYWORDS".to_owned(),
        "file-name" => "FILENAME".to_owned(),
        "bookmark-ref" => {
            let ref_name = odf_attr(ce, ODF_TEXT_NS, "ref-name").unwrap_or("");
            if ref_name.is_empty() {
                "REF".to_owned()
            } else {
                let kind = if odf_attr(ce, ODF_TEXT_NS, "reference-format") == Some("page") {
                    "PAGEREF"
                } else {
                    "REF"
                };
                if ref_name.chars().any(char::is_whitespace) {
                    format!(r#"{kind} "{ref_name}""#)
                } else {
                    format!("{kind} {ref_name}")
                }
            }
        }
        _ => return Ok(()),
    };
    let display = collect_plain_text_forward(ce);
    let fallback = if display.is_empty() {
        match local {
            "page-number" | "page-count" => "1",
            _ => "",
        }
    } else {
        display.as_str()
    };

    let esc_instr = escape_xml_attr(&instr).map_err(map_store_error)?;
    let mut inner_run = String::new();
    let mut rpr = String::new();
    write_rpr_inner_xml(&mut rpr, &fmt.text_props, fmt.r_style_id.as_deref())?;
    inner_run.push_str("<w:r>");
    if !rpr.is_empty() {
        let _ = write!(inner_run, "<w:rPr>{rpr}</w:rPr>");
    }
    write_w_t(&mut inner_run, fallback)?;
    inner_run.push_str("</w:r>");

    collector.push_non_text_visual(ParaItem::RawInlineXml(format!(
        r#"<w:fldSimple w:instr="{esc_instr}">{inner_run}</w:fldSimple>"#
    )));
    Ok(())
}

fn collect_ruby_fallback(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    fmt: &RunFormat,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    if let Some(base) = element_children(ce)
        .find(|c| c.namespace.as_str() == ODF_TEXT_NS && c.local_name.as_ref() == "ruby-base")
    {
        collect_inline_children(ctx, state, collector, base, fmt, story, depth + 1)?;
    }
    Ok(())
}

fn handle_change_boundary(
    ctx: &OdtImportContext<'_>,
    state: &mut StoryStreamState,
    ce: &RawXmlElement,
    is_start: bool,
    at_para_start: bool,
) {
    let Some(cid) = odf_attr(ce, ODF_TEXT_NS, "change-id").filter(|s| !s.is_empty()) else {
        return;
    };
    let Some(region) = ctx.changed_regions.get(cid) else {
        return;
    };
    match region.kind {
        ChangedKind::Insertion => {
            if is_start {
                state.active_rev_ins.push(region.clone());
            } else if let Some(pos) = state
                .active_rev_ins
                .iter()
                .rposition(|r| r.region_id == region.region_id)
            {
                state.active_rev_ins.remove(pos);
            }
        }
        ChangedKind::FormatChange => {
            if is_start {
                if at_para_start && state.para_started_rev_fmt.is_none() {
                    state.para_started_rev_fmt = Some(region.clone());
                }
                state.active_rev_fmt.push(region.clone());
            } else {
                if at_para_start
                    && state
                        .para_started_rev_fmt
                        .as_ref()
                        .is_some_and(|r| r.region_id == region.region_id)
                {
                    state.para_started_rev_fmt = None;
                }
                if let Some(pos) = state
                    .active_rev_fmt
                    .iter()
                    .rposition(|r| r.region_id == region.region_id)
                {
                    state.active_rev_fmt.remove(pos);
                }
            }
        }
        ChangedKind::Deletion(_) => {}
    }
}

fn collect_inline_deletion(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    story: StoryKind,
) -> Result<(), IoError> {
    let Some(cid) = odf_attr(ce, ODF_TEXT_NS, "change-id").filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let Some(region) = ctx.changed_regions.get(cid).cloned() else {
        return Ok(());
    };
    let ChangedKind::Deletion(nodes) = &region.kind else {
        return Ok(());
    };
    let mut del_xml = String::new();
    emit_deletion_nodes(ctx, &mut del_xml, state, nodes, &region, story)?;
    if !del_xml.is_empty() {
        collector.push_non_text_visual(ParaItem::RawInlineXml(del_xml));
    }
    Ok(())
}

fn emit_deletion_nodes(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    _state: &mut StoryStreamState,
    nodes: &[RawXmlNode],
    region: &ChangedRegion,
    story: StoryKind,
) -> Result<(), IoError> {
    let base_fmt = RunFormat::default();
    let mut del_state = StoryStreamState::default();
    let mut sub = ParaCollector::new();
    collect_inline_nodes(ctx, &mut del_state, &mut sub, nodes, &base_fmt, story, 1)?;
    sub.items.retain(is_kept_del_item);
    coalesce_adjacent_text_items(&mut sub.items);
    let mut inner_runs = String::new();
    serialize_del_items(ctx, &sub.items, &mut inner_runs)?;
    if inner_runs.is_empty() {
        return Ok(());
    }
    write_rev_wrapper_open(ctx, out, "w:del", region)?;
    out.push_str(&inner_runs);
    out.push_str("</w:del>");
    Ok(())
}

fn is_kept_del_item(item: &ParaItem) -> bool {
    match item {
        ParaItem::RawInlineXml(raw) => {
            raw.contains("<w:drawing>")
                || raw.contains("<w:footnoteReference")
                || raw.contains("<w:endnoteReference")
        }
        _ => true,
    }
}

fn serialize_del_items(
    ctx: &mut OdtImportContext<'_>,
    items: &[ParaItem],
    out: &mut String,
) -> Result<(), IoError> {
    for item in items {
        match item {
            ParaItem::Text { text, fmt, .. } => {
                write_run_xml(ctx, out, fmt, None, |buf| write_w_del_text(buf, text))?;
            }
            ParaItem::Tab { fmt, .. } => {
                write_run_xml(ctx, out, fmt, None, |buf| {
                    buf.push_str("<w:tab/>");
                    Ok(())
                })?;
            }
            ParaItem::LineBreak { fmt, .. } => {
                write_run_xml(ctx, out, fmt, None, |buf| {
                    buf.push_str("<w:br/>");
                    Ok(())
                })?;
            }
            ParaItem::Hyperlink { target, items: sub } => match target {
                HyperlinkEmitTarget::External(rel_id) => {
                    let esc_id = escape_xml_attr(rel_id).map_err(map_store_error)?;
                    let _ = write!(out, r#"<w:hyperlink r:id="{esc_id}">"#);
                    serialize_del_items(ctx, sub, out)?;
                    out.push_str("</w:hyperlink>");
                }
                HyperlinkEmitTarget::Anchor(anchor) => {
                    let esc_anchor = escape_xml_attr(anchor).map_err(map_store_error)?;
                    let _ = write!(out, r#"<w:hyperlink w:anchor="{esc_anchor}">"#);
                    serialize_del_items(ctx, sub, out)?;
                    out.push_str("</w:hyperlink>");
                }
                HyperlinkEmitTarget::Stripped => serialize_del_items(ctx, sub, out)?,
            },
            ParaItem::RawInlineXml(raw) => {
                if raw.contains("<w:drawing>")
                    || raw.contains("<w:footnoteReference")
                    || raw.contains("<w:endnoteReference")
                {
                    out.push_str(raw);
                }
            }
        }
    }
    Ok(())
}

fn serialize_para_items(
    ctx: &mut OdtImportContext<'_>,
    items: &[ParaItem],
    out: &mut String,
) -> Result<(), IoError> {
    for item in items {
        match item {
            ParaItem::Text {
                text,
                fmt,
                rev_ins,
                rev_fmt,
                ..
            } => {
                let mut run = String::new();
                write_run_xml(ctx, &mut run, fmt, rev_fmt.as_ref(), |buf| {
                    write_w_t(buf, text)
                })?;
                if let Some(ins) = rev_ins {
                    write_rev_wrapper_open(ctx, out, "w:ins", ins)?;
                    out.push_str(&run);
                    out.push_str("</w:ins>");
                } else {
                    out.push_str(&run);
                }
            }
            ParaItem::Tab { fmt, rev_ins } => {
                let mut run = String::new();
                write_run_xml(ctx, &mut run, fmt, None, |buf| {
                    buf.push_str("<w:tab/>");
                    Ok(())
                })?;
                if let Some(ins) = rev_ins {
                    write_rev_wrapper_open(ctx, out, "w:ins", ins)?;
                    out.push_str(&run);
                    out.push_str("</w:ins>");
                } else {
                    out.push_str(&run);
                }
            }
            ParaItem::LineBreak { fmt, rev_ins } => {
                let mut run = String::new();
                write_run_xml(ctx, &mut run, fmt, None, |buf| {
                    buf.push_str("<w:br/>");
                    Ok(())
                })?;
                if let Some(ins) = rev_ins {
                    write_rev_wrapper_open(ctx, out, "w:ins", ins)?;
                    out.push_str(&run);
                    out.push_str("</w:ins>");
                } else {
                    out.push_str(&run);
                }
            }
            ParaItem::Hyperlink { target, items: sub } => match target {
                HyperlinkEmitTarget::External(rel_id) => {
                    let esc_id = escape_xml_attr(rel_id).map_err(map_store_error)?;
                    let _ = write!(out, r#"<w:hyperlink r:id="{esc_id}">"#);
                    serialize_para_items(ctx, sub, out)?;
                    out.push_str("</w:hyperlink>");
                }
                HyperlinkEmitTarget::Anchor(anchor) => {
                    let esc_anchor = escape_xml_attr(anchor).map_err(map_store_error)?;
                    let _ = write!(out, r#"<w:hyperlink w:anchor="{esc_anchor}">"#);
                    serialize_para_items(ctx, sub, out)?;
                    out.push_str("</w:hyperlink>");
                }
                HyperlinkEmitTarget::Stripped => serialize_para_items(ctx, sub, out)?,
            },
            ParaItem::RawInlineXml(raw) => out.push_str(raw),
        }
    }
    Ok(())
}

fn write_run_xml<F>(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    fmt: &RunFormat,
    rev_fmt: Option<&ChangedRegion>,
    write_inner: F,
) -> Result<(), IoError>
where
    F: FnOnce(&mut String) -> Result<(), IoError>,
{
    let mut rpr = String::new();
    write_rpr_inner_xml(&mut rpr, &fmt.text_props, fmt.r_style_id.as_deref())?;
    if let Some(rev) = rev_fmt {
        write_rpr_change_xml(ctx, &mut rpr, rev)?;
    }
    out.push_str("<w:r>");
    if !rpr.is_empty() {
        let _ = write!(out, "<w:rPr>{rpr}</w:rPr>");
    }
    write_inner(out)?;
    out.push_str("</w:r>");
    Ok(())
}

fn write_rev_wrapper_open(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    tag: &str,
    rev: &ChangedRegion,
) -> Result<(), IoError> {
    let rev_id = ctx.alloc_or_get_rev_id(&rev.region_id);
    let _ = write!(out, r#"<{tag} w:id="{rev_id}""#);
    if let Some(author) = rev.author.as_deref() {
        let esc = escape_xml_attr(author).map_err(map_store_error)?;
        let _ = write!(out, r#" w:author="{esc}""#);
    }
    if let Some(date) = rev.date.as_deref() {
        let esc = escape_xml_attr(date).map_err(map_store_error)?;
        let _ = write!(out, r#" w:date="{esc}""#);
    }
    out.push('>');
    Ok(())
}

fn write_rpr_change_xml(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    rev: &ChangedRegion,
) -> Result<(), IoError> {
    write_rev_wrapper_open(ctx, out, "w:rPrChange", rev)?;
    out.push_str("<w:rPr/></w:rPrChange>");
    Ok(())
}

fn write_ppr_change_xml(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    rev: &ChangedRegion,
) -> Result<(), IoError> {
    write_rev_wrapper_open(ctx, out, "w:pPrChange", rev)?;
    out.push_str("<w:pPr/></w:pPrChange>");
    Ok(())
}

fn write_w_t(out: &mut String, text: &str) -> Result<(), IoError> {
    write_text_tag(out, "w:t", text)
}

fn write_w_del_text(out: &mut String, text: &str) -> Result<(), IoError> {
    write_text_tag(out, "w:delText", text)
}

fn write_text_tag(out: &mut String, tag: &str, text: &str) -> Result<(), IoError> {
    let esc = escape_xml(text).map_err(map_store_error)?;
    let needs_preserve = text.starts_with(char::is_whitespace)
        || text.ends_with(char::is_whitespace)
        || text.contains("  ")
        || text.contains('\t');
    if needs_preserve {
        let _ = write!(out, r#"<{tag} xml:space="preserve">{esc}</{tag}>"#);
    } else {
        let _ = write!(out, "<{tag}>{esc}</{tag}>");
    }
    Ok(())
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

fn emit_list_block(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    list_elem: &RawXmlElement,
    story: StoryKind,
    parent_list: Option<&ActiveListCtx>,
    depth: usize,
) -> Result<(), IoError> {
    if depth > MAX_ODT_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "ODT list nesting depth exceeds {MAX_ODT_NESTING_DEPTH}"
        )));
    }
    if parent_list.is_none() && !list_has_item_paragraph(list_elem, 0) {
        return emit_header_only_list_children(ctx, out, state, list_elem, story, depth);
    }
    let scope = story.style_scope();
    let mut active = resolve_active_list_ctx(ctx, list_elem, scope, parent_list)?;
    if active.level == 8 && parent_list.is_some_and(|p| p.level >= 8) {
        ctx.warn(
            ImportWarningKind::Loss,
            None,
            "clamped ODT list level beyond OOXML max level 9",
        );
    }

    let mut emitted_any_item = false;
    for child in element_children(list_elem) {
        if child.namespace.as_str() != ODF_TEXT_NS {
            continue;
        }
        match child.local_name.as_ref() {
            "list-item" => {
                let spec = ListItemSpec {
                    item_elem: child,
                    story,
                    is_header: false,
                    depth: depth + 1,
                    is_first_item: !emitted_any_item,
                };
                emit_list_item(ctx, out, state, &mut active, spec)?;
                emitted_any_item = true;
            }
            "list-header" => {
                let spec = ListItemSpec {
                    item_elem: child,
                    story,
                    is_header: true,
                    depth: depth + 1,
                    is_first_item: !emitted_any_item,
                };
                emit_list_item(ctx, out, state, &mut active, spec)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn list_has_item_paragraph(list_elem: &RawXmlElement, depth: usize) -> bool {
    if depth > MAX_ODT_NESTING_DEPTH {
        return false;
    }
    element_children(list_elem).any(|child| {
        if child.namespace.as_str() != ODF_TEXT_NS {
            return false;
        }
        match child.local_name.as_ref() {
            "list-item" => element_children(child).any(|grand| {
                grand.namespace.as_str() == ODF_TEXT_NS
                    && match grand.local_name.as_ref() {
                        "p" | "h" => true,
                        "list" => list_has_item_paragraph(grand, depth + 1),
                        _ => false,
                    }
            }),
            "list-header" => element_children(child).any(|grand| {
                grand.namespace.as_str() == ODF_TEXT_NS
                    && grand.local_name.as_ref() == "list"
                    && list_has_item_paragraph(grand, depth + 1)
            }),
            _ => false,
        }
    })
}

fn emit_header_only_list_children(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    list_elem: &RawXmlElement,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    if depth > MAX_ODT_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "ODT list nesting depth exceeds {MAX_ODT_NESTING_DEPTH}"
        )));
    }
    for item in element_children(list_elem) {
        if item.namespace.as_str() != ODF_TEXT_NS
            || !matches!(item.local_name.as_ref(), "list-item" | "list-header")
        {
            continue;
        }
        for child in element_children(item) {
            ctx.cancel.check()?;
            match (child.namespace.as_str(), child.local_name.as_ref()) {
                (ODF_TEXT_NS, "p" | "h") => emit_paragraph(ctx, out, state, child, story, None)?,
                (ODF_TEXT_NS, "list") => {
                    emit_header_only_list_children(ctx, out, state, child, story, depth + 1)?;
                }
                _ => emit_one_block_element(ctx, out, state, child, story, depth + 1)?,
            }
        }
    }
    Ok(())
}

fn resolve_active_list_ctx(
    ctx: &mut OdtImportContext<'_>,
    list_elem: &RawXmlElement,
    scope: OdtStyleScope,
    parent_list: Option<&ActiveListCtx>,
) -> Result<ActiveListCtx, IoError> {
    let explicit_style = odf_attr(list_elem, ODF_TEXT_NS, "style-name")
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let xml_id = attr_xml_id(list_elem).map(str::to_owned);

    if let Some(parent) = parent_list {
        return Ok(resolve_nested_list_ctx(
            ctx,
            scope,
            parent,
            explicit_style,
            xml_id,
        ));
    }

    let first_para_style = find_first_item_list_style(list_elem, ctx.catalog, scope);
    let style_name = explicit_style.or(first_para_style);
    let list_def: Option<&OdtListStyle> = style_name
        .as_deref()
        .and_then(|s| ctx.catalog.resolve_list_style(scope, s));
    let abstract_num_id = list_def.map_or(1, |ls| ls.abstract_num_id);

    if let Some(prev_num) = find_continued_list_num_id(ctx, list_elem, style_name.as_deref()) {
        let resolved_abs = if list_def.is_some() {
            abstract_num_id
        } else {
            ctx.list_mgr
                .abstract_num_id_for(prev_num)
                .unwrap_or(abstract_num_id)
        };
        let resolved_style =
            style_name.or_else(|| ctx.list_mgr.style_key_for(prev_num).map(str::to_owned));
        ctx.list_mgr.last_top_num_id = Some(prev_num);
        if let Some(sk) = resolved_style.as_deref() {
            ctx.list_mgr.last_by_style.insert(sk.to_owned(), prev_num);
        }
        if let Some(xid) = xml_id.as_deref() {
            ctx.list_mgr.last_by_xml_id.insert(xid.to_owned(), prev_num);
        }
        return Ok(ActiveListCtx {
            num_id: prev_num,
            abstract_num_id: resolved_abs,
            style_name: resolved_style,
            xml_id,
            level: 0,
            was_continued: true,
        });
    }

    let start_overrides = list_def
        .and_then(|ls| ls.levels.get(&0))
        .filter(|lvl| lvl.start_value != 1)
        .map(|lvl| vec![(0u8, lvl.start_value)])
        .unwrap_or_default();
    let num_id = ctx.list_mgr.alloc_instance(
        abstract_num_id,
        start_overrides,
        style_name.as_deref(),
        xml_id.as_deref(),
        true,
    );
    Ok(ActiveListCtx {
        num_id,
        abstract_num_id,
        style_name,
        xml_id,
        level: 0,
        was_continued: false,
    })
}

fn resolve_nested_list_ctx(
    ctx: &mut OdtImportContext<'_>,
    scope: OdtStyleScope,
    parent: &ActiveListCtx,
    explicit_style: Option<String>,
    xml_id: Option<String>,
) -> ActiveListCtx {
    let level = parent.level.saturating_add(1).min(8);
    let style_name = explicit_style.or_else(|| parent.style_name.clone());
    let resolved_abs = style_name
        .as_deref()
        .and_then(|s| ctx.catalog.resolve_list_style(scope, s))
        .map_or(parent.abstract_num_id, |ls| ls.abstract_num_id);
    let num_id = if style_name.as_deref() == parent.style_name.as_deref()
        || resolved_abs == parent.abstract_num_id
    {
        parent.num_id
    } else {
        ctx.list_mgr.alloc_instance(
            resolved_abs,
            Vec::new(),
            style_name.as_deref(),
            xml_id.as_deref(),
            false,
        )
    };
    ActiveListCtx {
        num_id,
        abstract_num_id: resolved_abs,
        style_name,
        xml_id,
        level,
        was_continued: false,
    }
}

fn find_continued_list_num_id(
    ctx: &OdtImportContext<'_>,
    list_elem: &RawXmlElement,
    style_name: Option<&str>,
) -> Option<u32> {
    if let Some(cid) = odf_attr(list_elem, ODF_TEXT_NS, "continue-list")
        && let Some(&prev_num) = ctx.list_mgr.last_by_xml_id.get(cid)
    {
        return Some(prev_num);
    }
    let continue_num = odf_attr(list_elem, ODF_TEXT_NS, "continue-numbering")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
    if continue_num {
        return style_name
            .and_then(|sk| ctx.list_mgr.last_by_style.get(sk).copied())
            .or(ctx.list_mgr.last_top_num_id);
    }
    None
}

fn find_first_item_list_style(
    list_elem: &RawXmlElement,
    catalog: &OdtStyleCatalog,
    scope: OdtStyleScope,
) -> Option<String> {
    let first_item = element_children(list_elem)
        .find(|e| e.namespace.as_str() == ODF_TEXT_NS && e.local_name.as_ref() == "list-item")?;
    let first_para = element_children(first_item).find(|e| {
        e.namespace.as_str() == ODF_TEXT_NS && matches!(e.local_name.as_ref(), "p" | "h")
    })?;
    let pstyle = odf_attr(first_para, ODF_TEXT_NS, "style-name");
    catalog.resolve_paragraph(scope, pstyle).list_style_name
}

struct ListItemSpec<'a> {
    item_elem: &'a RawXmlElement,
    story: StoryKind,
    is_header: bool,
    depth: usize,
    is_first_item: bool,
}

fn emit_list_item(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    active: &mut ActiveListCtx,
    spec: ListItemSpec<'_>,
) -> Result<(), IoError> {
    let has_direct_para = element_children(spec.item_elem)
        .any(|c| c.namespace.as_str() == ODF_TEXT_NS && matches!(c.local_name.as_ref(), "p" | "h"));
    if !spec.is_header
        && has_direct_para
        && let Some(start_val) = odf_attr(spec.item_elem, ODF_TEXT_NS, "start-value")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|&v| v >= 1)
    {
        if spec.is_first_item && !active.was_continued && active.level == 0 {
            ctx.list_mgr
                .set_start_override(active.num_id, active.level, start_val);
        } else {
            active.num_id = ctx.list_mgr.alloc_instance(
                active.abstract_num_id,
                vec![(active.level, start_val)],
                active.style_name.as_deref(),
                active.xml_id.as_deref(),
                active.level == 0,
            );
        }
    }

    let mut marker_emitted = spec.is_header;
    for child in element_children(spec.item_elem) {
        ctx.cancel.check()?;
        let ns = child.namespace.as_str();
        let local = child.local_name.as_ref();
        match (ns, local) {
            (ODF_TEXT_NS, "p" | "h") => {
                let num_pr = if !marker_emitted {
                    marker_emitted = true;
                    Some((active.num_id, active.level))
                } else {
                    None
                };
                emit_paragraph(ctx, out, state, child, spec.story, num_pr)?;
            }
            (ODF_TEXT_NS, "list") => {
                emit_list_block(ctx, out, state, child, spec.story, Some(active), spec.depth)?;
            }
            _ => emit_one_block_element(ctx, out, state, child, spec.story, spec.depth)?,
        }
    }
    Ok(())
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

fn emit_table_block(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    tbl_elem: &RawXmlElement,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    if depth >= MAX_ODT_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "ODT table nesting depth exceeds {MAX_ODT_NESTING_DEPTH}"
        )));
    }
    let scope = story.style_scope();
    let tbl_style_name = odf_attr(tbl_elem, ODF_TABLE_NS, "style-name");
    let tbl_props = ctx.catalog.resolve_table(scope, tbl_style_name);

    if story == StoryKind::MainBody {
        if tbl_props.break_before_page == Some(true) && ctx.sections.section_has_content {
            out.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
        }
        ctx.sections.section_has_content = true;
    }

    let mut raw_cols = Vec::new();
    collect_raw_table_cols(tbl_elem, &mut raw_cols);
    let mut raw_rows = Vec::new();
    collect_raw_table_rows(ctx, tbl_elem, scope, false, &mut raw_rows);

    let (cols, trimmed_extra_col_start) = expand_table_cols(ctx, &raw_cols, scope)?;
    let expanded_rows = expand_table_rows(ctx, &raw_rows, scope)?;
    let declared_col_cap = trimmed_extra_col_start.unwrap_or(cols.len());

    let mut row_cells: Vec<Vec<ParsedCellItem<'_>>> = Vec::with_capacity(expanded_rows.len());
    let mut max_active_cols = 0usize;
    for row_def in &expanded_rows {
        ctx.cancel.check()?;
        let cells = parse_row_cells(ctx, row_def.elem, scope, declared_col_cap)?;
        let row_span_cols = row_grid_span_sum(&cells);
        if row_span_cols > MAX_ODT_TABLE_COLS {
            return Err(IoError::LimitExceeded(format!(
                "ODT table column count {row_span_cols} exceeds MAX_ODT_TABLE_COLS ({MAX_ODT_TABLE_COLS})"
            )));
        }
        max_active_cols = max_active_cols.max(row_span_cols);
        row_cells.push(cells);
    }

    let final_col_count = compute_final_col_count(&cols, trimmed_extra_col_start, max_active_cols)?;
    let col_widths = resolve_grid_widths_twips(&cols, final_col_count, &tbl_props);

    let mut tbl_ctx = TableEmitCtx {
        ctx,
        out,
        state,
        col_widths: &col_widths,
        vmerges: BTreeMap::new(),
        story,
        depth,
    };
    write_table_xml(&mut tbl_ctx, &tbl_props, &expanded_rows, &row_cells)?;

    if story == StoryKind::MainBody && tbl_props.break_after_page == Some(true) {
        out.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
    }
    Ok(())
}

fn collect_raw_table_cols<'a>(container: &'a RawXmlElement, out: &mut Vec<&'a RawXmlElement>) {
    for child in element_children(container) {
        if child.namespace.as_str() != ODF_TABLE_NS {
            continue;
        }
        match child.local_name.as_ref() {
            "table-column" => out.push(child),
            "table-columns" | "table-header-columns" => collect_raw_table_cols(child, out),
            _ => {}
        }
    }
}

fn collect_raw_table_rows<'a>(
    ctx: &OdtImportContext<'_>,
    container: &'a RawXmlElement,
    scope: OdtStyleScope,
    in_header: bool,
    out: &mut Vec<ParsedRowDef<'a>>,
) {
    for child in element_children(container) {
        if child.namespace.as_str() != ODF_TABLE_NS {
            continue;
        }
        match child.local_name.as_ref() {
            "table-row" => {
                let style_name = odf_attr(child, ODF_TABLE_NS, "style-name");
                let props = ctx.catalog.resolve_table_row(scope, style_name);
                let repeat = parse_repeat_attr(child, "number-rows-repeated");
                out.push(ParsedRowDef {
                    elem: child,
                    is_header: in_header,
                    props,
                    repeat,
                });
            }
            "table-header-rows" => collect_raw_table_rows(ctx, child, scope, true, out),
            "table-rows" | "table-row-group" => {
                collect_raw_table_rows(ctx, child, scope, in_header, out);
            }
            _ => {}
        }
    }
}

fn parse_repeat_attr(elem: &RawXmlElement, local: &str) -> usize {
    odf_attr(elem, ODF_TABLE_NS, local)
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .max(1)
}

fn expand_table_cols(
    ctx: &mut OdtImportContext<'_>,
    raw_cols: &[&RawXmlElement],
    scope: OdtStyleScope,
) -> Result<(Vec<ParsedColDef>, Option<usize>), IoError> {
    let mut cols = Vec::new();
    let mut trimmed_extra_start = None;
    let last_idx = raw_cols.len().saturating_sub(1);

    for (idx, col_el) in raw_cols.iter().enumerate() {
        let repeat = parse_repeat_attr(col_el, "number-columns-repeated");
        let style_name = odf_attr(col_el, ODF_TABLE_NS, "style-name");
        let def_cell_style = odf_attr(col_el, ODF_TABLE_NS, "default-cell-style-name");
        let props = ctx.catalog.resolve_table_col(scope, style_name);
        let def_cell = ctx.catalog.resolve_table_cell(scope, def_cell_style);

        let is_trailing_empty = idx == last_idx && !def_cell.has_visible_borders_or_shading();
        let remaining_cap = MAX_ODT_TABLE_COLS.saturating_sub(cols.len());

        if repeat > MAX_ODT_REPEAT_COUNT || repeat > remaining_cap {
            if is_trailing_empty {
                if trimmed_extra_start.is_none() {
                    trimmed_extra_start = Some(cols.len());
                }
                let keep = remaining_cap.min(MAX_ODT_REPEAT_COUNT);
                for _ in 0..keep {
                    cols.push(ParsedColDef {
                        props: props.clone(),
                    });
                }
                ctx.warn(
                    ImportWarningKind::Truncated,
                    None,
                    format!("trimmed trailing empty repeated table columns (repeat={repeat})"),
                );
                continue;
            }
            return Err(IoError::LimitExceeded(format!(
                "ODT table column repeat count {repeat} exceeds limits"
            )));
        }
        for _ in 0..repeat {
            cols.push(ParsedColDef {
                props: props.clone(),
            });
        }
    }
    Ok((cols, trimmed_extra_start))
}

fn expand_table_rows<'a>(
    ctx: &mut OdtImportContext<'_>,
    raw_rows: &[ParsedRowDef<'a>],
    scope: OdtStyleScope,
) -> Result<Vec<ParsedRowDef<'a>>, IoError> {
    let mut out = Vec::new();
    let last_idx = raw_rows.len().saturating_sub(1);

    for (idx, row_def) in raw_rows.iter().enumerate() {
        ctx.cancel.check()?;
        let repeat = row_def.repeat;
        let trailing_empty = idx == last_idx && is_table_row_empty(ctx, row_def, scope);
        let remaining_cap = MAX_ODT_TABLE_ROWS.saturating_sub(out.len());

        if trailing_empty && (repeat >= MAX_ODT_REPEAT_COUNT || repeat > remaining_cap) {
            let keep = usize::from(out.is_empty());
            for _ in 0..keep {
                out.push(ParsedRowDef {
                    repeat: 1,
                    ..row_def.clone()
                });
            }
            ctx.warn(
                ImportWarningKind::Truncated,
                None,
                format!("trimmed trailing empty repeated table rows (repeat={repeat})"),
            );
            continue;
        }
        if repeat > MAX_ODT_REPEAT_COUNT || repeat > remaining_cap {
            return Err(IoError::LimitExceeded(format!(
                "ODT table row repeat count {repeat} exceeds limits"
            )));
        }

        for _ in 0..repeat {
            out.push(ParsedRowDef {
                repeat: 1,
                ..row_def.clone()
            });
        }
    }
    Ok(out)
}

fn is_table_row_empty(
    ctx: &OdtImportContext<'_>,
    row: &ParsedRowDef<'_>,
    scope: OdtStyleScope,
) -> bool {
    if row.is_header || row.props.has_visible_shading() {
        return false;
    }
    for cell in element_children(row.elem) {
        if cell.namespace.as_str() != ODF_TABLE_NS {
            continue;
        }
        let local = cell.local_name.as_ref();
        if local != "table-cell" && local != "covered-table-cell" {
            continue;
        }
        let style_name = odf_attr(cell, ODF_TABLE_NS, "style-name");
        let props = ctx.catalog.resolve_table_cell(scope, style_name);
        if !is_table_cell_empty(cell, &props) {
            return false;
        }
    }
    true
}

fn is_table_cell_empty(cell: &RawXmlElement, props: &OdtTableCellProps) -> bool {
    if props.has_visible_borders_or_shading() {
        return false;
    }
    if odf_attr(cell, ODF_TABLE_NS, "number-columns-spanned")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .is_some_and(|n| n > 1)
    {
        return false;
    }
    if odf_attr(cell, ODF_TABLE_NS, "number-rows-spanned")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .is_some_and(|n| n > 1)
    {
        return false;
    }
    for node in &cell.children {
        match node {
            RawXmlNode::Text(t) if !t.trim().is_empty() => return false,
            RawXmlNode::Text(_) => {}
            RawXmlNode::Element(el) => {
                if el.namespace.as_str() == ODF_TEXT_NS
                    && el.local_name.as_ref() == "p"
                    && el.attributes.is_empty()
                    && is_empty_plain_paragraph(el)
                {
                    continue;
                }
                return false;
            }
        }
    }
    true
}

fn is_empty_plain_paragraph(p: &RawXmlElement) -> bool {
    p.children
        .iter()
        .all(|n| matches!(n, RawXmlNode::Text(t) if t.trim().is_empty()))
}

fn compute_cell_col_need(
    covered: bool,
    repeat: usize,
    span_cols: usize,
    skip_covered: usize,
) -> (usize, usize) {
    if covered {
        (
            repeat.saturating_sub(skip_covered),
            skip_covered.saturating_sub(repeat),
        )
    } else {
        (
            repeat.saturating_mul(span_cols),
            skip_covered.saturating_add(repeat.saturating_mul(span_cols.saturating_sub(1))),
        )
    }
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

fn parse_row_cells<'a>(
    ctx: &mut OdtImportContext<'_>,
    row_el: &'a RawXmlElement,
    scope: OdtStyleScope,
    declared_col_count: usize,
) -> Result<Vec<ParsedCellItem<'a>>, IoError> {
    let raw_cells: Vec<&RawXmlElement> = element_children(row_el)
        .filter(|e| {
            e.namespace.as_str() == ODF_TABLE_NS
                && matches!(e.local_name.as_ref(), "table-cell" | "covered-table-cell")
        })
        .collect();

    let mut trailing_empty = vec![false; raw_cells.len()];
    let mut all_after_empty = true;
    for (idx, cell) in raw_cells.iter().enumerate().rev() {
        let style_name = odf_attr(cell, ODF_TABLE_NS, "style-name");
        let props = ctx.catalog.resolve_table_cell(scope, style_name);
        let empty = is_table_cell_empty(cell, &props);
        all_after_empty &= empty;
        trailing_empty[idx] = all_after_empty;
    }

    let mut acc = RowCellAcc {
        out: Vec::with_capacity(raw_cells.len()),
        active_cols: 0,
        skip_covered: 0,
        declared_col_count,
    };
    for (idx, cell) in raw_cells.iter().enumerate() {
        let covered = cell.local_name.as_ref() == "covered-table-cell";
        let repeat = parse_repeat_attr(cell, "number-columns-repeated");
        let span_cols = if covered {
            1
        } else {
            odf_attr(cell, ODF_TABLE_NS, "number-columns-spanned")
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(1)
                .max(1)
        };
        let span_rows = odf_attr(cell, ODF_TABLE_NS, "number-rows-spanned")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .max(1);
        let style_name = odf_attr(cell, ODF_TABLE_NS, "style-name");
        let props = ctx.catalog.resolve_table_cell(scope, style_name);
        let item = ParsedCellItem {
            elem: cell,
            covered,
            repeat,
            span_cols,
            span_rows,
            props,
        };
        acc.push_or_trim(ctx, item, trailing_empty[idx])?;
    }
    Ok(acc.out)
}

fn row_grid_span_sum(cells: &[ParsedCellItem<'_>]) -> usize {
    let mut sum = 0usize;
    let mut skip_covered = 0usize;
    for c in cells {
        if c.covered {
            let unskipped = c.repeat.saturating_sub(skip_covered);
            skip_covered = skip_covered.saturating_sub(c.repeat);
            sum = sum.saturating_add(unskipped);
        } else {
            for _ in 0..c.repeat {
                sum = sum.saturating_add(c.span_cols);
                skip_covered = skip_covered.saturating_add(c.span_cols.saturating_sub(1));
            }
        }
    }
    sum
}

fn compute_final_col_count(
    cols: &[ParsedColDef],
    trimmed_extra_start: Option<usize>,
    max_active_cols: usize,
) -> Result<usize, IoError> {
    let effective_cols = match trimmed_extra_start {
        Some(base) => cols.len().min(max_active_cols.max(base)),
        None => cols.len().max(max_active_cols),
    };
    let final_count = effective_cols.max(1);
    if final_count > MAX_ODT_TABLE_COLS {
        return Err(IoError::LimitExceeded(format!(
            "ODT table column count {final_count} exceeds MAX_ODT_TABLE_COLS ({MAX_ODT_TABLE_COLS})"
        )));
    }
    Ok(final_count)
}

fn resolve_grid_widths_twips(
    cols: &[ParsedColDef],
    col_count: usize,
    tbl_props: &OdtTableProps,
) -> Vec<i32> {
    let total_target = tbl_props
        .width_twips
        .filter(|&w| w > 0)
        .unwrap_or(DEFAULT_PAGE_CONTENT_WIDTH_TWIPS);
    let mut widths = vec![0i32; col_count];
    let mut remaining_twips = total_target;
    let mut unspecified_weights = Vec::new();
    let mut total_weight = 0.0_f64;

    for (idx, slot) in widths.iter_mut().enumerate() {
        let props = cols.get(idx).map(|c| &c.props);
        if let Some(w) = props.and_then(|p| p.width_twips).filter(|&w| w > 0) {
            *slot = w;
            remaining_twips = remaining_twips.saturating_sub(w);
        } else {
            let weight = props
                .and_then(|p| p.rel_width)
                .filter(|w| w.is_finite() && *w > 0.0)
                .unwrap_or(1.0);
            total_weight += weight;
            unspecified_weights.push((idx, weight));
        }
    }

    if !unspecified_weights.is_empty() {
        let pool = remaining_twips.max((unspecified_weights.len() as i32) * 360);
        for (idx, weight) in unspecified_weights {
            let share = ((f64::from(pool)) * (weight / total_weight.max(1.0))).round() as i32;
            widths[idx] = share.max(60);
        }
    }
    widths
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

fn write_table_xml(
    tbl: &mut TableEmitCtx<'_, '_>,
    tbl_props: &OdtTableProps,
    rows: &[ParsedRowDef<'_>],
    row_cells: &[Vec<ParsedCellItem<'_>>],
) -> Result<(), IoError> {
    tbl.out.push_str("<w:tbl><w:tblPr>");
    write_tbl_pr_inner_xml(tbl.out, tbl_props)?;
    tbl.out.push_str("</w:tblPr><w:tblGrid>");
    for &w in tbl.col_widths {
        let _ = write!(tbl.out, r#"<w:gridCol w:w="{w}"/>"#);
    }
    tbl.out.push_str("</w:tblGrid>");

    if rows.is_empty() {
        tbl.out.push_str("<w:tr>");
        for &w in tbl.col_widths {
            let _ = write!(
                tbl.out,
                r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/></w:tcPr><w:p/></w:tc>"#
            );
        }
        tbl.out.push_str("</w:tr></w:tbl>");
        return Ok(());
    }

    for (row_def, cells) in rows.iter().zip(row_cells.iter()) {
        write_table_row_xml(tbl, row_def, cells)?;
    }
    tbl.out.push_str("</w:tbl>");
    Ok(())
}

fn write_table_row_xml(
    tbl: &mut TableEmitCtx<'_, '_>,
    row_def: &ParsedRowDef<'_>,
    cells: &[ParsedCellItem<'_>],
) -> Result<(), IoError> {
    tbl.out.push_str("<w:tr>");
    write_tr_pr_xml(tbl.out, row_def)?;
    let row_shading = row_def
        .props
        .has_visible_shading()
        .then_some(row_def.props.shading_hex.as_deref())
        .flatten();

    let mut col_idx = 0usize;
    let mut skip_covered = 0usize;

    for cell in cells {
        for _ in 0..cell.repeat {
            if cell.covered {
                if skip_covered > 0 {
                    skip_covered -= 1;
                    continue;
                }
                let eff_props = with_row_shading(&cell.props, row_shading);
                col_idx = emit_covered_cell_or_pad(tbl, col_idx, &mut skip_covered, &eff_props)?;
            } else {
                col_idx = emit_open_table_cell(tbl, cell, col_idx, &mut skip_covered, row_shading)?;
            }
        }
    }

    let empty_props = with_row_shading(&OdtTableCellProps::default(), row_shading);
    while col_idx < tbl.col_widths.len() {
        let mut dummy_skip = 0usize;
        col_idx = emit_covered_cell_or_pad(tbl, col_idx, &mut dummy_skip, &empty_props)?;
    }

    tbl.out.push_str("</w:tr>");
    Ok(())
}

fn with_row_shading(props: &OdtTableCellProps, row_shading: Option<&str>) -> OdtTableCellProps {
    if props.shading_hex.is_some() || row_shading.is_none() {
        return props.clone();
    }
    let mut out = props.clone();
    out.shading_hex = row_shading.map(str::to_owned);
    out
}

fn write_tr_pr_xml(out: &mut String, row_def: &ParsedRowDef<'_>) -> Result<(), IoError> {
    if row_def.props.cant_split.is_none()
        && row_def.props.height_twips.is_none()
        && !row_def.is_header
    {
        return Ok(());
    }
    out.push_str("<w:trPr>");
    match row_def.props.cant_split {
        Some(true) => out.push_str("<w:cantSplit/>"),
        Some(false) => out.push_str(r#"<w:cantSplit w:val="0"/>"#),
        None => {}
    }
    if let Some(h) = row_def.props.height_twips {
        let rule = if row_def.props.height_is_exact {
            "exact"
        } else {
            "atLeast"
        };
        let clamped = h.max(0);
        let _ = write!(out, r#"<w:trHeight w:val="{clamped}" w:hRule="{rule}"/>"#);
    }
    if row_def.is_header {
        out.push_str("<w:tblHeader/>");
    }
    out.push_str("</w:trPr>");
    Ok(())
}

fn emit_covered_cell_or_pad(
    tbl: &mut TableEmitCtx<'_, '_>,
    col_idx: usize,
    skip_covered: &mut usize,
    fallback_props: &OdtTableCellProps,
) -> Result<usize, IoError> {
    if let Some((rem, span, anchor_props)) = tbl.vmerges.get_mut(&col_idx) {
        let span_val = *span;
        let props_clone = anchor_props.clone();
        *rem = rem.saturating_sub(1);
        if *rem == 0 {
            tbl.vmerges.remove(&col_idx);
        }
        *skip_covered = skip_covered.saturating_add(span_val.saturating_sub(1));
        let w = span_width(tbl.col_widths, col_idx, span_val);
        emit_tc_shell(
            tbl.out,
            w,
            span_val,
            Some("continue"),
            &props_clone,
            "<w:p/>",
        )?;
        return Ok(col_idx + span_val);
    }
    let w = span_width(tbl.col_widths, col_idx, 1);
    emit_tc_shell(tbl.out, w, 1, None, fallback_props, "<w:p/>")?;
    Ok(col_idx + 1)
}

fn emit_open_table_cell(
    tbl: &mut TableEmitCtx<'_, '_>,
    cell: &ParsedCellItem<'_>,
    col_idx: usize,
    skip_covered: &mut usize,
    row_shading: Option<&str>,
) -> Result<usize, IoError> {
    let eff_props = with_row_shading(&cell.props, row_shading);
    let span = cell.span_cols.min(MAX_ODT_TABLE_COLS);
    for c in col_idx..col_idx.saturating_add(span) {
        tbl.vmerges.remove(&c);
    }
    let v_mode = if cell.span_rows > 1 {
        tbl.vmerges
            .insert(col_idx, (cell.span_rows - 1, span, eff_props.clone()));
        Some("restart")
    } else {
        None
    };
    *skip_covered = skip_covered.saturating_add(span.saturating_sub(1));

    let mut cell_body = String::new();
    emit_block_children(
        tbl.ctx,
        &mut cell_body,
        tbl.state,
        cell.elem,
        tbl.story,
        tbl.depth + 1,
    )?;
    if cell_body.is_empty() || cell_body.ends_with("</w:tbl>") {
        cell_body.push_str("<w:p/>");
    }

    let w = span_width(tbl.col_widths, col_idx, span);
    emit_tc_shell(tbl.out, w, span, v_mode, &eff_props, &cell_body)?;
    Ok(col_idx + span)
}

fn span_width(col_widths: &[i32], start: usize, span: usize) -> i32 {
    let end = start.saturating_add(span).min(col_widths.len());
    col_widths
        .get(start..end)
        .map_or(1440, |s| s.iter().copied().sum::<i32>().max(60))
}

fn emit_tc_shell(
    out: &mut String,
    width_twips: i32,
    grid_span: usize,
    v_merge: Option<&str>,
    props: &OdtTableCellProps,
    body_xml: &str,
) -> Result<(), IoError> {
    out.push_str("<w:tc><w:tcPr>");
    let _ = write!(out, r#"<w:tcW w:w="{width_twips}" w:type="dxa"/>"#);
    if grid_span > 1 {
        let _ = write!(out, r#"<w:gridSpan w:val="{grid_span}"/>"#);
    }
    match v_merge {
        Some("restart") => out.push_str(r#"<w:vMerge w:val="restart"/>"#),
        Some(_) => out.push_str("<w:vMerge/>"),
        None => {}
    }
    write_borders_xml(out, "tcBorders", &props.borders)?;
    if let Some(fill) = props.shading_hex.as_deref()
        && is_valid_xml_text(fill)
    {
        if fill == "nil" {
            out.push_str(r#"<w:shd w:val="clear" w:color="auto" w:fill="auto"/>"#);
        } else {
            let esc = escape_xml_attr(fill).map_err(map_store_error)?;
            let _ = write!(
                out,
                r#"<w:shd w:val="clear" w:color="auto" w:fill="{esc}"/>"#
            );
        }
    }
    write_tc_margins(out, props);
    if let Some(td) = props.text_direction {
        let _ = write!(out, r#"<w:textDirection w:val="{td}"/>"#);
    }
    if let Some(va) = props.v_align {
        let _ = write!(out, r#"<w:vAlign w:val="{va}"/>"#);
    }
    let _ = write!(out, "</w:tcPr>{body_xml}</w:tc>");
    Ok(())
}

fn write_tc_margins(out: &mut String, props: &OdtTableCellProps) {
    if props.pad_top_twips.is_none()
        && props.pad_left_twips.is_none()
        && props.pad_bottom_twips.is_none()
        && props.pad_right_twips.is_none()
    {
        return;
    }
    out.push_str("<w:tcMar>");
    for (edge, opt) in [
        ("top", props.pad_top_twips),
        ("left", props.pad_left_twips),
        ("bottom", props.pad_bottom_twips),
        ("right", props.pad_right_twips),
    ] {
        if let Some(v) = opt {
            let _ = write!(out, r#"<w:{edge} w:w="{}" w:type="dxa"/>"#, v.max(0));
        }
    }
    out.push_str("</w:tcMar>");
}

// ============================================================================
// Images & Drawings (<draw:frame> -> <wp:inline> / <wp:anchor>)
// ============================================================================

fn collect_inline_frame(
    ctx: &mut OdtImportContext<'_>,
    collector: &mut ParaCollector,
    frame: &RawXmlElement,
    story: StoryKind,
) -> Result<(), IoError> {
    if let Some(drawing_xml) = convert_draw_frame(ctx, frame, story)? {
        collector.push_non_text_visual(ParaItem::RawInlineXml(format!("<w:r>{drawing_xml}</w:r>")));
    }
    Ok(())
}

fn convert_draw_frame(
    ctx: &mut OdtImportContext<'_>,
    frame: &RawXmlElement,
    story: StoryKind,
) -> Result<Option<String>, IoError> {
    let image_elems: Vec<&RawXmlElement> = element_children(frame)
        .filter(|e| e.namespace.as_str() == ODF_DRAW_NS && e.local_name.as_ref() == "image")
        .collect();

    if image_elems.is_empty() {
        let kind_desc = element_children(frame)
            .find(|e| e.namespace.as_str() == ODF_DRAW_NS)
            .map_or("frame", |e| e.local_name.as_ref());
        ctx.warn(
            ImportWarningKind::Loss,
            None,
            format!("skipped ODT drawing frame containing unsupported <draw:{kind_desc}>"),
        );
        return Ok(None);
    }

    let mut chosen = None;
    for img_el in &image_elems {
        if let Some(imported) = try_load_frame_image(ctx, img_el)? {
            chosen = Some(imported);
            break;
        }
    }
    let Some(media) = chosen else {
        return Ok(None);
    };

    let (cx, cy) = compute_drawing_extent_emu(frame, media.natural_pt);
    let anchor_type = odf_attr(frame, ODF_TEXT_NS, "anchor-type").unwrap_or("paragraph");
    let style_name = odf_attr(frame, ODF_DRAW_NS, "style-name");
    let g_props = ctx.catalog.resolve_graphic(story.style_scope(), style_name);
    let title = extract_frame_meta_text(frame, "title");
    let descr = extract_frame_meta_text(frame, "desc");
    let frame_name = odf_attr(frame, ODF_DRAW_NS, "name").unwrap_or("Image");
    let doc_pr_id = ctx.alloc_drawing_id();
    let rel_id = ctx
        .rels_for(story)
        .alloc_rel(REL_TYPE_IMAGE, media.rel_target, false);

    let orig_pt = (
        if media.natural_pt.0 > 0.0 {
            media.natural_pt.0
        } else {
            (cx as f64) / EMU_PER_PT
        },
        if media.natural_pt.1 > 0.0 {
            media.natural_pt.1
        } else {
            (cy as f64) / EMU_PER_PT
        },
    );
    let pic_spec = DrawingPicSpec {
        pic_id: doc_pr_id,
        name: frame_name,
        rel_id: &rel_id,
        cx,
        cy,
        orig_pt,
    };
    let graphic = build_graphic_xml(frame, &g_props, &pic_spec)?;

    let spec = DrawingSpec {
        id: doc_pr_id,
        name: frame_name,
        title: title.as_deref(),
        descr: descr.as_deref(),
        cx,
        cy,
        graphic: &graphic,
    };
    let mut drawing = String::with_capacity(512);
    drawing.push_str("<w:drawing>");
    if anchor_type == "as-char" {
        build_inline_drawing_xml(&mut drawing, &spec)?;
    } else {
        build_anchor_drawing_xml(&mut drawing, frame, &g_props, anchor_type, &spec)?;
    }
    drawing.push_str("</w:drawing>");
    Ok(Some(drawing))
}

fn try_load_frame_image(
    ctx: &mut OdtImportContext<'_>,
    img_el: &RawXmlElement,
) -> Result<Option<ImportedMedia>, IoError> {
    if ctx.media.placements >= MAX_ODT_IMAGES {
        return Err(IoError::LimitExceeded(format!(
            "ODT embedded image count exceeds MAX_ODT_IMAGES ({MAX_ODT_IMAGES})"
        )));
    }
    let Some(raw_href) = odf_attr(img_el, ODF_XLINK_NS, "href").filter(|s| !s.trim().is_empty())
    else {
        return try_load_inline_binary_image(ctx, img_el);
    };
    let trimmed = raw_href.trim();
    if is_external_uri(trimmed) {
        ctx.warn(
            ImportWarningKind::Loss,
            None,
            format!("skipped external ODT image URL `{trimmed}` without network fetch"),
        );
        return Ok(None);
    }

    let stripped = trimmed.strip_prefix("./").unwrap_or(trimmed);
    let Ok(norm) = normalize_part_name(stripped) else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            None,
            format!("skipped invalid internal ODT image path `{trimmed}`"),
        );
        return Ok(None);
    };
    let part_key = norm.as_str().to_owned();

    if let Some(cached) = ctx.media.by_odt_path.get(&part_key).cloned() {
        ctx.media.placements += 1;
        return Ok(Some(cached));
    }

    let Some(raw_bytes) = ctx.archive.entries.get(&part_key) else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            Some(&part_key),
            format!("ODT image entry `{part_key}` missing from archive"),
        );
        return Ok(None);
    };

    let manifest_mime = ctx
        .archive
        .manifest_media_types
        .get(&part_key)
        .map(String::as_str);
    let Some((spec, natural_pt)) = validate_image_payload(ctx, &part_key, raw_bytes, manifest_mime)
    else {
        return Ok(None);
    };

    if let Some(existing) = ctx.media.by_payload.get(raw_bytes).cloned() {
        ctx.media.placements += 1;
        ctx.media.by_odt_path.insert(part_key, existing.clone());
        return Ok(Some(existing));
    }

    ctx.media.placements += 1;
    ctx.media.next_media_idx = ctx.media.next_media_idx.saturating_add(1);
    let file_name = format!("img_{}.{}", ctx.media.next_media_idx, spec.ext);
    let full_part = format!("word/media/{file_name}");
    let rel_target = format!("media/{file_name}");

    ctx.media.files.insert(full_part, raw_bytes.clone());
    ctx.media.used_exts.insert((spec.ext, spec.mime));
    let imported = ImportedMedia {
        rel_target,
        natural_pt,
    };
    ctx.media
        .by_payload
        .insert(raw_bytes.clone(), imported.clone());
    ctx.media.by_odt_path.insert(part_key, imported.clone());
    Ok(Some(imported))
}

fn try_load_inline_binary_image(
    ctx: &mut OdtImportContext<'_>,
    img_el: &RawXmlElement,
) -> Result<Option<ImportedMedia>, IoError> {
    let Some(bin_el) = element_children(img_el)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "binary-data")
    else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            None,
            "skipped draw:image missing xlink:href",
        );
        return Ok(None);
    };

    let mut b64 = String::new();
    for ch in &bin_el.children {
        if let RawXmlNode::Text(t) = ch {
            for byte_ch in t.chars() {
                if !byte_ch.is_ascii_whitespace() {
                    b64.push(byte_ch);
                }
            }
        }
    }
    let max_b64_bytes = (MAX_IMAGE_BYTES.max(MAX_SVG_BYTES) * 4) / 3 + 16;
    if b64.len() > max_b64_bytes {
        return Err(IoError::LimitExceeded(format!(
            "FODT <office:binary-data> size {} exceeds cap {max_b64_bytes}",
            b64.len()
        )));
    }
    let Ok(raw_bytes) = BASE64_STANDARD.decode(b64.as_bytes()) else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            None,
            "skipped draw:image with invalid base64 <office:binary-data>",
        );
        return Ok(None);
    };
    let Some((spec, natural_pt)) =
        validate_image_payload(ctx, "office:binary-data", &raw_bytes, None)
    else {
        return Ok(None);
    };
    if let Some(existing) = ctx.media.by_payload.get(&raw_bytes).cloned() {
        ctx.media.placements += 1;
        return Ok(Some(existing));
    }

    ctx.media.placements += 1;
    ctx.media.next_media_idx = ctx.media.next_media_idx.saturating_add(1);
    let file_name = format!("img_{}.{}", ctx.media.next_media_idx, spec.ext);
    let full_part = format!("word/media/{file_name}");
    let rel_target = format!("media/{file_name}");
    ctx.media.files.insert(full_part, raw_bytes.clone());
    ctx.media.used_exts.insert((spec.ext, spec.mime));
    let imported = ImportedMedia {
        rel_target,
        natural_pt,
    };
    ctx.media.by_payload.insert(raw_bytes, imported.clone());
    Ok(Some(imported))
}

fn validate_image_payload(
    ctx: &mut OdtImportContext<'_>,
    part_key: &str,
    bytes: &[u8],
    manifest_mime: Option<&str>,
) -> Option<(ImageFormatSpec, (f64, f64))> {
    let spec = detect_image_format(bytes, part_key, manifest_mime);
    let Some(spec) = spec else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            Some(part_key),
            format!("unsupported image format at `{part_key}`"),
        );
        return None;
    };

    if spec.is_svg {
        if bytes.len() > MAX_SVG_BYTES {
            ctx.warn(
                ImportWarningKind::Truncated,
                Some(part_key),
                format!("SVG image `{part_key}` exceeds MAX_SVG_BYTES"),
            );
            return None;
        }
        let Ok(svg_root) = read_xml_bounded(bytes, ctx.limits) else {
            ctx.warn(
                ImportWarningKind::UnreadablePart,
                Some(part_key),
                format!("malformed SVG XML in `{part_key}`"),
            );
            return None;
        };
        if svg_root.local_name.as_ref() != "svg" {
            ctx.warn(
                ImportWarningKind::UnreadablePart,
                Some(part_key),
                format!("SVG entry `{part_key}` root is not <svg>"),
            );
            return None;
        }
        let natural =
            probe_image_natural_size_pt(bytes, Some("image/svg+xml")).unwrap_or((144.0, 108.0));
        return Some((spec, natural));
    }

    if bytes.len() > MAX_IMAGE_BYTES {
        ctx.warn(
            ImportWarningKind::Truncated,
            Some(part_key),
            format!("raster image `{part_key}` exceeds MAX_IMAGE_BYTES"),
        );
        return None;
    }
    match decode_raster_image(bytes) {
        Ok(decoded) => {
            let natural =
                probe_image_natural_size_pt(bytes, Some(spec.mime)).unwrap_or_else(|| {
                    (
                        f64::from(decoded.width_px.max(1)) * 0.75,
                        f64::from(decoded.height_px.max(1)) * 0.75,
                    )
                });
            Some((spec, natural))
        }
        Err(err) => {
            ctx.warn(
                ImportWarningKind::UnreadablePart,
                Some(part_key),
                format!("failed to decode raster image `{part_key}`: {err}"),
            );
            None
        }
    }
}

fn detect_image_format(
    bytes: &[u8],
    path: &str,
    manifest_mime: Option<&str>,
) -> Option<ImageFormatSpec> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(ImageFormatSpec {
            ext: "png",
            mime: "image/png",
            is_svg: false,
        });
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImageFormatSpec {
            ext: "jpg",
            mime: "image/jpeg",
            is_svg: false,
        });
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageFormatSpec {
            ext: "gif",
            mime: "image/gif",
            is_svg: false,
        });
    }
    if bytes.starts_with(b"BM") {
        return Some(ImageFormatSpec {
            ext: "bmp",
            mime: "image/bmp",
            is_svg: false,
        });
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormatSpec {
            ext: "webp",
            mime: "image/webp",
            is_svg: false,
        });
    }
    if bytes.starts_with(&[0xFF, 0x0A])
        || bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
    {
        return Some(ImageFormatSpec {
            ext: "jxl",
            mime: "image/jxl",
            is_svg: false,
        });
    }
    let looks_svg_mime = manifest_mime.is_some_and(|m| m.eq_ignore_ascii_case("image/svg+xml"));
    let looks_svg_ext = path.to_ascii_lowercase().ends_with(".svg");
    let sniff_prefix = std::str::from_utf8(&bytes[..bytes.len().min(512)]).unwrap_or("");
    if looks_svg_mime || looks_svg_ext || sniff_prefix.contains("<svg") {
        return Some(ImageFormatSpec {
            ext: "svg",
            mime: "image/svg+xml",
            is_svg: true,
        });
    }
    None
}

fn is_external_uri(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("http:")
        || lower.starts_with("https:")
        || lower.starts_with("file:")
        || lower.starts_with("ftp:")
        || lower.starts_with("data:")
        || lower.starts_with("mailto:")
        || lower.starts_with("smb:")
        || lower.starts_with("//")
    {
        return true;
    }
    if let Some(colon) = lower.find(':') {
        let scheme = &lower[..colon];
        return !scheme.is_empty()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    }
    false
}

fn compute_drawing_extent_emu(frame: &RawXmlElement, natural_pt: (f64, f64)) -> (i64, i64) {
    let w_attr = odf_attr(frame, ODF_SVG_NS, "width").and_then(parse_odf_length_emu);
    let h_attr = odf_attr(frame, ODF_SVG_NS, "height").and_then(parse_odf_length_emu);

    let nat_w = ((natural_pt.0 * EMU_PER_PT).round() as i64).clamp(12_700, 100_000_000);
    let nat_h = ((natural_pt.1 * EMU_PER_PT).round() as i64).clamp(12_700, 100_000_000);

    let (w, h) = match (w_attr.filter(|&v| v > 0), h_attr.filter(|&v| v > 0)) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => {
            let scaled_h = (w as f64 * (nat_h as f64 / nat_w.max(1) as f64)).round() as i64;
            (w, scaled_h.max(12_700))
        }
        (None, Some(h)) => {
            let scaled_w = (h as f64 * (nat_w as f64 / nat_h.max(1) as f64)).round() as i64;
            (scaled_w.max(12_700), h)
        }
        (None, None) => (
            nat_w.max(DEFAULT_IMAGE_W_EMU.min(nat_w)),
            nat_h.max(DEFAULT_IMAGE_H_EMU.min(nat_h)),
        ),
    };
    (w.clamp(1, 100_000_000), h.clamp(1, 100_000_000))
}

fn extract_frame_meta_text(frame: &RawXmlElement, local: &str) -> Option<String> {
    element_children(frame)
        .find(|e| e.namespace.as_str() == ODF_SVG_NS && e.local_name.as_ref() == local)
        .map(collect_plain_text)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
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

fn build_inline_drawing_xml(out: &mut String, spec: &DrawingSpec<'_>) -> Result<(), IoError> {
    out.push_str(r#"<wp:inline distT="0" distB="0" distL="0" distR="0">"#);
    let _ = write!(out, r#"<wp:extent cx="{}" cy="{}"/>"#, spec.cx, spec.cy);
    out.push_str(r#"<wp:effectExtent l="0" t="0" r="0" b="0"/>"#);
    write_doc_pr(out, spec.id, spec.name, spec.title, spec.descr)?;
    let _ = write!(
        out,
        r#"<wp:cNvGraphicFramePr><a:graphicFrameLocks xmlns:a="{DRAWINGML_NS}" noChangeAspect="1"/></wp:cNvGraphicFramePr>"#
    );
    out.push_str(spec.graphic);
    out.push_str("</wp:inline>");
    Ok(())
}

fn build_anchor_drawing_xml(
    out: &mut String,
    frame: &RawXmlElement,
    g_props: &OdtGraphicProps,
    anchor_type: &str,
    spec: &DrawingSpec<'_>,
) -> Result<(), IoError> {
    let x_emu = odf_attr(frame, ODF_SVG_NS, "x")
        .and_then(parse_odf_length_emu)
        .unwrap_or(0)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    let y_emu = odf_attr(frame, ODF_SVG_NS, "y")
        .and_then(parse_odf_length_emu)
        .unwrap_or(0)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    let behind = if g_props.behind_doc { "1" } else { "0" };
    let rel_h = odf_attr(frame, ODF_DRAW_NS, "z-index")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .map_or(251_658_240, |z| 251_658_240u32.saturating_add(z));

    let h_rel = if anchor_type == "page" && g_props.horiz_rel == "column" {
        "page"
    } else {
        g_props.horiz_rel
    };
    let v_rel = if anchor_type == "page" && g_props.vert_rel == "paragraph" {
        "page"
    } else {
        g_props.vert_rel
    };

    let _ = write!(
        out,
        r#"<wp:anchor distT="{}" distB="{}" distL="{}" distR="{}" simplePos="0" relativeHeight="{rel_h}" behindDoc="{behind}" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>"#,
        g_props.dist_top_emu,
        g_props.dist_bottom_emu,
        g_props.dist_left_emu,
        g_props.dist_right_emu
    );
    let _ = write!(out, r#"<wp:positionH relativeFrom="{h_rel}">"#);
    if let Some(h_align) = g_props.horiz_pos {
        let _ = write!(out, "<wp:align>{h_align}</wp:align>");
    } else {
        let _ = write!(out, "<wp:posOffset>{x_emu}</wp:posOffset>");
    }
    out.push_str("</wp:positionH>");

    let _ = write!(out, r#"<wp:positionV relativeFrom="{v_rel}">"#);
    if let Some(v_align) = g_props.vert_pos {
        let _ = write!(out, "<wp:align>{v_align}</wp:align>");
    } else {
        let _ = write!(out, "<wp:posOffset>{y_emu}</wp:posOffset>");
    }
    out.push_str("</wp:positionV>");
    let _ = write!(out, r#"<wp:extent cx="{}" cy="{}"/>"#, spec.cx, spec.cy);
    match g_props.wrap {
        OdtGraphicWrap::None => out.push_str("<wp:wrapNone/>"),
        OdtGraphicWrap::TopAndBottom => out.push_str("<wp:wrapTopAndBottom/>"),
        OdtGraphicWrap::SquareBothSides => out.push_str(r#"<wp:wrapSquare wrapText="bothSides"/>"#),
        OdtGraphicWrap::SquareLeft => out.push_str(r#"<wp:wrapSquare wrapText="left"/>"#),
        OdtGraphicWrap::SquareRight => out.push_str(r#"<wp:wrapSquare wrapText="right"/>"#),
        OdtGraphicWrap::SquareLargest => out.push_str(r#"<wp:wrapSquare wrapText="largest"/>"#),
    }
    write_doc_pr(out, spec.id, spec.name, spec.title, spec.descr)?;
    out.push_str(spec.graphic);
    out.push_str("</wp:anchor>");
    Ok(())
}

fn write_doc_pr(
    out: &mut String,
    id: u32,
    name: &str,
    title: Option<&str>,
    descr: Option<&str>,
) -> Result<(), IoError> {
    let esc_name = escape_xml_attr(name).map_err(map_store_error)?;
    let _ = write!(out, r#"<wp:docPr id="{id}" name="{esc_name}""#);
    if let Some(t) = title {
        let esc_t = escape_xml_attr(t).map_err(map_store_error)?;
        let _ = write!(out, r#" title="{esc_t}""#);
    }
    if let Some(d) = descr {
        let esc_d = escape_xml_attr(d).map_err(map_store_error)?;
        let _ = write!(out, r#" descr="{esc_d}""#);
    }
    out.push_str("/>");
    Ok(())
}

fn build_graphic_xml(
    frame: &RawXmlElement,
    g_props: &OdtGraphicProps,
    spec: &DrawingPicSpec<'_>,
) -> Result<String, IoError> {
    let esc_name = escape_xml_attr(spec.name).map_err(map_store_error)?;
    let esc_rel = escape_xml_attr(spec.rel_id).map_err(map_store_error)?;
    let rot_attr = odf_attr(frame, ODF_DRAW_NS, "transform")
        .and_then(parse_odf_draw_transform_rot)
        .filter(|&r| r != 0)
        .map(|r| format!(r#" rot="{r}""#))
        .unwrap_or_default();

    let alpha_xml = g_props
        .opacity_amt
        .filter(|&amt| (0..=100_000).contains(&amt))
        .map(|amt| format!(r#"<a:alphaModFix amt="{amt}"/>"#))
        .unwrap_or_default();

    let src_rect_xml = g_props
        .clip
        .as_deref()
        .and_then(|clip| fo_clip_to_src_rect(clip, spec.orig_pt.0, spec.orig_pt.1))
        .filter(|r| r.left != 0 || r.top != 0 || r.right != 0 || r.bottom != 0)
        .map(|r| {
            format!(
                r#"<a:srcRect l="{}" t="{}" r="{}" b="{}"/>"#,
                r.left, r.top, r.right, r.bottom
            )
        })
        .unwrap_or_default();

    let mut out = String::with_capacity(384);
    let _ = write!(
        out,
        r#"<a:graphic xmlns:a="{DRAWINGML_NS}"><a:graphicData uri="{PIC_NS}"><pic:pic xmlns:pic="{PIC_NS}"><pic:nvPicPr><pic:cNvPr id="{}" name="{esc_name}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{esc_rel}">{alpha_xml}</a:blip>{src_rect_xml}<a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm{rot_attr}><a:off x="0" y="0"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>"#,
        spec.pic_id, spec.cx, spec.cy
    );
    Ok(out)
}

// ============================================================================
// Footnotes & Endnotes
// ============================================================================

fn collect_inline_note(
    ctx: &mut OdtImportContext<'_>,
    collector: &mut ParaCollector,
    note_el: &RawXmlElement,
    fmt: &RunFormat,
    story: StoryKind,
) -> Result<(), IoError> {
    if story != StoryKind::MainBody {
        ctx.warn(
            ImportWarningKind::Loss,
            None,
            "flattened nested footnote/endnote outside main body",
        );
        return Ok(());
    }

    let is_endnote = odf_attr(note_el, ODF_TEXT_NS, "note-class")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("endnote"));
    let (note_id, note_story, ref_style, ref_tag, marker_tag) = if is_endnote {
        let id = ctx.next_endnote_id;
        ctx.next_endnote_id = ctx.next_endnote_id.saturating_add(1);
        (
            id,
            StoryKind::Endnote,
            "EndnoteReference",
            "w:endnoteReference",
            "w:endnoteRef",
        )
    } else {
        let id = ctx.next_footnote_id;
        ctx.next_footnote_id = ctx.next_footnote_id.saturating_add(1);
        (
            id,
            StoryKind::Footnote,
            "FootnoteReference",
            "w:footnoteReference",
            "w:footnoteRef",
        )
    };

    let body_el = element_children(note_el)
        .find(|e| e.namespace.as_str() == ODF_TEXT_NS && e.local_name.as_ref() == "note-body");
    let note_body_xml = emit_note_body_xml(ctx, body_el, note_story, ref_style, marker_tag)?;

    if is_endnote {
        ctx.endnotes.push(NoteEntry {
            id: note_id,
            body_xml: note_body_xml,
        });
    } else {
        ctx.footnotes.push(NoteEntry {
            id: note_id,
            body_xml: note_body_xml,
        });
    }

    let mut run = String::new();
    let mut ref_fmt = fmt.clone();
    ref_fmt.r_style_id = Some(ref_style.to_owned());
    write_run_xml(ctx, &mut run, &ref_fmt, None, |buf| {
        let _ = write!(buf, r#"<{ref_tag} w:id="{note_id}"/>"#);
        Ok(())
    })?;
    collector.push_non_text_visual(ParaItem::RawInlineXml(run));
    Ok(())
}

fn emit_note_body_xml(
    ctx: &mut OdtImportContext<'_>,
    body_opt: Option<&RawXmlElement>,
    story: StoryKind,
    ref_style: &str,
    marker_tag: &str,
) -> Result<String, IoError> {
    let mut raw_blocks = String::new();
    let mut state = StoryStreamState::default();
    if let Some(body) = body_opt {
        emit_block_children(ctx, &mut raw_blocks, &mut state, body, story, 0)?;
    }
    flush_unclosed_story_markers(ctx, &mut raw_blocks, &mut state);

    let ref_run = format!(
        r#"<w:r><w:rPr><w:rStyle w:val="{ref_style}"/></w:rPr><{marker_tag}/></w:r><w:r><w:t xml:space="preserve"> </w:t></w:r>"#
    );
    Ok(inject_note_marker_into_first_para(&raw_blocks, &ref_run))
}

fn inject_note_marker_into_first_para(blocks: &str, ref_run: &str) -> String {
    if let Some(p_start) = blocks.find("<w:p>") {
        let after_p = &blocks[p_start + 5..];
        if after_p.starts_with("<w:pPr>")
            && let Some(ppr_end) = after_p.find("</w:pPr>")
        {
            let insert_at = p_start + 5 + ppr_end + 8;
            return format!("{}{ref_run}{}", &blocks[..insert_at], &blocks[insert_at..]);
        }
        let insert_at = p_start + 5;
        return format!("{}{ref_run}{}", &blocks[..insert_at], &blocks[insert_at..]);
    }
    format!("<w:p>{ref_run}</w:p>{blocks}")
}

fn build_notes_part_xml(entries: &[NoteEntry], is_endnotes: bool) -> String {
    let (root_tag, item_tag) = if is_endnotes {
        ("w:endnotes", "w:endnote")
    } else {
        ("w:footnotes", "w:footnote")
    };
    let mut xml = String::with_capacity(1024);
    let _ = write!(
        xml,
        r#"{XML_HEADER}<{root_tag} xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">"#
    );
    let _ = write!(
        xml,
        r#"<{item_tag} w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></{item_tag}><{item_tag} w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></{item_tag}>"#
    );
    for entry in entries {
        let _ = write!(
            xml,
            r#"<{item_tag} w:id="{}">{}</{item_tag}>"#,
            entry.id, entry.body_xml
        );
    }
    let _ = write!(xml, "</{root_tag}>");
    xml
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

fn hf_rels_path_for(part_path: &str) -> String {
    let fname = part_path.strip_prefix("word/").unwrap_or(part_path);
    format!("word/_rels/{fname}.rels")
}

fn write_sect_layout_children(
    out: &mut String,
    layout: &OdtPageLayout,
    page_num_start: Option<u32>,
    title_pg: bool,
    line_numbering: Option<OdtLineNumbering>,
) -> Result<(), IoError> {
    let (raw_w, raw_h) = if layout.landscape && layout.height_twips > layout.width_twips {
        (layout.height_twips, layout.width_twips)
    } else {
        (layout.width_twips, layout.height_twips)
    };
    let orient_attr = if layout.landscape {
        r#" w:orient="landscape""#
    } else {
        ""
    };
    let _ = write!(
        out,
        r#"<w:pgSz w:w="{}" w:h="{}"{orient_attr}/>"#,
        raw_w.max(1440),
        raw_h.max(1440)
    );
    let _ = write!(
        out,
        r#"<w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="{}" w:footer="{}" w:gutter="0"/>"#,
        layout.margin_top_twips.max(0),
        layout.margin_right_twips.max(0),
        layout.margin_bottom_twips.max(0),
        layout.margin_left_twips.max(0),
        layout.header_dist_twips.max(0),
        layout.footer_dist_twips.max(0)
    );

    write_pg_borders_xml(out, &layout.borders)?;
    write_line_numbering_xml(out, line_numbering);

    let effective_start = page_num_start.or(layout.first_page_number);
    if layout.page_num_fmt.is_some() || effective_start.is_some() {
        out.push_str("<w:pgNumType");
        if let Some(fmt) = layout.page_num_fmt {
            let _ = write!(out, r#" w:fmt="{fmt}""#);
        }
        if let Some(st) = effective_start {
            let _ = write!(out, r#" w:start="{}""#, st.max(1));
        }
        out.push_str("/>");
    }

    if layout.col_count > 1 {
        let sep_attr = if layout.col_sep { r#" w:sep="1""# } else { "" };
        let _ = write!(
            out,
            r#"<w:cols w:num="{}" w:space="{}"{sep_attr}/>"#,
            layout.col_count,
            layout.col_space_twips.max(0)
        );
    }
    if title_pg {
        out.push_str("<w:titlePg/>");
    }
    if layout.bidi_rtl {
        out.push_str("<w:bidi/>");
    }
    Ok(())
}

fn write_line_numbering_xml(out: &mut String, line_numbering: Option<OdtLineNumbering>) {
    let Some(ln) = line_numbering else {
        return;
    };
    let count_by = ln.count_by.clamp(
        LineNumberingSpec::MIN_COUNT_BY,
        LineNumberingSpec::MAX_COUNT_BY,
    );
    let restart = if ln.restart_on_page {
        "newPage"
    } else {
        "continuous"
    };
    let _ = write!(out, r#"<w:lnNumType w:countBy="{count_by}" w:start="1""#);
    if let Some(dist) = ln.distance_twips {
        let clamped = dist.clamp(0, LineNumberingSpec::MAX_DISTANCE_TWIPS);
        let _ = write!(out, r#" w:distance="{clamped}""#);
    }
    let _ = write!(out, r#" w:restart="{restart}"/>"#);
}

// ============================================================================
// Comments, Settings, and Final OPC ZIP Assembly
// ============================================================================

fn build_comments_parts(
    ctx: &mut OdtImportContext<'_>,
) -> Result<Option<(String, String)>, IoError> {
    if ctx.comments.entries.is_empty() {
        return Ok(None);
    }
    let entries = ctx.comments.entries.clone();
    let mut comments_xml = String::with_capacity(1024);
    let _ = write!(
        comments_xml,
        r#"{XML_HEADER}<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">"#
    );

    let mut ext_xml = String::with_capacity(512);
    let _ = write!(
        ext_xml,
        r#"{XML_HEADER}<w15:commentsEx xmlns:w15="{W15_NS}">"#
    );

    for entry in &entries {
        let esc_author = escape_xml_attr(&entry.author).map_err(map_store_error)?;
        let _ = write!(
            comments_xml,
            r#"<w:comment w:id="{}" w:author="{esc_author}""#,
            entry.cid
        );
        if let Some(date) = &entry.date {
            let esc_date = escape_xml_attr(date).map_err(map_store_error)?;
            let _ = write!(comments_xml, r#" w:date="{esc_date}""#);
        }
        if let Some(initials) = &entry.initials {
            let esc_init = escape_xml_attr(initials).map_err(map_store_error)?;
            let _ = write!(comments_xml, r#" w:initials="{esc_init}""#);
        }
        comments_xml.push('>');

        let body_blocks = render_comment_paragraphs(ctx, &entry.paragraphs, &entry.para_id)?;
        comments_xml.push_str(&body_blocks);
        comments_xml.push_str("</w:comment>");

        let done_val = if entry.done { "1" } else { "0" };
        let _ = write!(ext_xml, r#"<w15:commentEx w15:paraId="{}""#, entry.para_id);
        if let Some(ppid) = &entry.parent_para_id {
            let _ = write!(ext_xml, r#" w15:paraIdParent="{ppid}""#);
        }
        let _ = write!(ext_xml, r#" w15:done="{done_val}"/>"#);
    }

    comments_xml.push_str("</w:comments>");
    ext_xml.push_str("</w15:commentsEx>");
    Ok(Some((comments_xml, ext_xml)))
}

fn render_comment_paragraphs(
    ctx: &mut OdtImportContext<'_>,
    paragraphs: &[RawXmlElement],
    para_id: &str,
) -> Result<String, IoError> {
    let mut rendered = Vec::new();
    let mut state = StoryStreamState::default();
    for el in paragraphs {
        let mut buf = String::new();
        emit_block_children_or_self(ctx, &mut buf, &mut state, el)?;
        if !buf.is_empty() {
            rendered.push(buf);
        }
    }
    if rendered.is_empty() {
        return Ok(format!(r#"<w:p w14:paraId="{para_id}"/>"#));
    }
    let mut joined = rendered.concat();
    if let Some(last_p) = joined.rfind("<w:p>") {
        joined.replace_range(
            last_p..last_p + 5,
            &format!(r#"<w:p w14:paraId="{para_id}">"#),
        );
    } else if let Some(last_p) = joined.rfind("<w:p/>") {
        joined.replace_range(
            last_p..last_p + 6,
            &format!(r#"<w:p w14:paraId="{para_id}"/>"#),
        );
    } else {
        let _ = write!(joined, r#"<w:p w14:paraId="{para_id}"/>"#);
    }
    Ok(joined)
}

fn emit_block_children_or_self(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    el: &RawXmlElement,
) -> Result<(), IoError> {
    match (el.namespace.as_str(), el.local_name.as_ref()) {
        (ODF_TEXT_NS, "p" | "h") => emit_paragraph(ctx, out, state, el, StoryKind::Comment, None),
        (ODF_TEXT_NS, "list") => emit_list_block(ctx, out, state, el, StoryKind::Comment, None, 0),
        _ => Ok(()),
    }
}

fn build_settings_xml(ctx: &OdtImportContext<'_>, catalog: &OdtStyleCatalog) -> String {
    let mut xml = String::with_capacity(512);
    let _ = write!(xml, r#"{XML_HEADER}<w:settings xmlns:w="{WML_NS}">"#);
    if catalog.page_background_color().is_some() {
        xml.push_str("<w:displayBackgroundShape/>");
    }
    if ctx.track_revisions {
        xml.push_str("<w:trackRevisions/>");
    }
    if let Some(tab_twips) = catalog.default_tab_stop_twips() {
        let _ = write!(xml, r#"<w:defaultTabStop w:val="{}"/>"#, tab_twips.max(0));
    }
    let hs = catalog.hyphenation_settings();
    write_hyphenation_settings_xml(&mut xml, hs);
    if ctx.sections.needs_even_and_odd_headers {
        xml.push_str("<w:evenAndOddHeaders/>");
    }
    if let Some(fn_cfg) = catalog.footnote_config() {
        write_note_pr_xml(&mut xml, "w:footnotePr", fn_cfg);
    }
    if let Some(en_cfg) = catalog.endnote_config() {
        write_note_pr_xml(&mut xml, "w:endnotePr", en_cfg);
    }
    write_hyphenation_compat_xml(&mut xml, hs);
    xml.push_str("</w:settings>");
    xml
}

fn write_hyphenation_settings_xml(out: &mut String, hs: HyphenationSettings) {
    if hs.auto_hyphenation {
        out.push_str("<w:autoHyphenation/>");
    }
    if hs.consecutive_hyphen_limit > 0 {
        let _ = write!(
            out,
            r#"<w:consecutiveHyphenLimit w:val="{}"/>"#,
            hs.consecutive_hyphen_limit
                .min(HyphenationSettings::MAX_CONSECUTIVE_LIMIT)
        );
    }
}

fn write_hyphenation_compat_xml(out: &mut String, hs: HyphenationSettings) {
    let def = HyphenationSettings::default();
    let mut compat = String::new();
    if hs.min_word_length != def.min_word_length {
        let _ = write!(
            compat,
            r#"<w:compatSetting w:name="rocxHyphenationMinWordLength" w:uri="{ROCX_EXT_NS}" w:val="{}"/>"#,
            hs.min_word_length
        );
    }
    if hs.min_leading_chars != def.min_leading_chars {
        let _ = write!(
            compat,
            r#"<w:compatSetting w:name="rocxHyphenationMinLeadingChars" w:uri="{ROCX_EXT_NS}" w:val="{}"/>"#,
            hs.min_leading_chars
        );
    }
    if hs.min_trailing_chars != def.min_trailing_chars {
        let _ = write!(
            compat,
            r#"<w:compatSetting w:name="rocxHyphenationMinTrailingChars" w:uri="{ROCX_EXT_NS}" w:val="{}"/>"#,
            hs.min_trailing_chars
        );
    }
    if !compat.is_empty() {
        let _ = write!(out, "<w:compat>{compat}</w:compat>");
    }
}

fn write_note_pr_xml(out: &mut String, tag: &str, cfg: &OdtNoteConfig) {
    let mut inner = String::new();
    if let Some(pos) = cfg.position {
        let _ = write!(inner, r#"<w:pos w:val="{pos}"/>"#);
    }
    if let Some(fmt) = cfg.num_fmt {
        let _ = write!(inner, r#"<w:numFmt w:val="{fmt}"/>"#);
    }
    if let Some(st) = cfg.start_at {
        let _ = write!(inner, r#"<w:numStart w:val="{st}"/>"#);
    }
    if let Some(rst) = cfg.restart {
        let _ = write!(inner, r#"<w:numRestart w:val="{rst}"/>"#);
    }
    if !inner.is_empty() {
        let _ = write!(out, "<{tag}>{inner}</{tag}>");
    }
}

fn wrap_document_xml(body_xml: &str, page_bg_hex: Option<&str>) -> Result<String, IoError> {
    let mut bg_xml = String::new();
    if let Some(hex) = page_bg_hex {
        let esc = escape_xml_attr(hex).map_err(map_store_error)?;
        let _ = write!(bg_xml, r#"<w:background w:color="{esc}"/>"#);
    }
    Ok(format!(
        r#"{XML_HEADER}<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:w14="{W14_NS}" xmlns:w15="{W15_NS}">{bg_xml}<w:body>{body_xml}</w:body></w:document>"#
    ))
}

struct OpcStaticParts<'a> {
    doc_xml: &'a str,
    styles_xml: &'a str,
    numbering_xml: &'a str,
    settings_xml: &'a str,
    core_xml: Option<&'a str>,
    comments_parts: Option<&'a (String, String)>,
}

fn assemble_opc_zip(
    ctx: &mut OdtImportContext<'_>,
    static_parts: OpcStaticParts<'_>,
) -> Result<Vec<u8>, IoError> {
    let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut overrides: Vec<(&str, &str)> = vec![
        ("/word/document.xml", CONTENT_TYPE_DOCUMENT_MAIN),
        ("/word/styles.xml", CONTENT_TYPE_STYLES),
        ("/word/settings.xml", CONTENT_TYPE_SETTINGS),
        ("/word/numbering.xml", CONTENT_TYPE_NUMBERING),
    ];
    let mut dyn_overrides: Vec<(String, &'static str)> = Vec::new();

    ctx.doc_rels
        .alloc_rel(REL_TYPE_STYLES, "styles.xml".to_owned(), false);
    ctx.doc_rels
        .alloc_rel(REL_TYPE_SETTINGS, "settings.xml".to_owned(), false);
    ctx.doc_rels
        .alloc_rel(REL_TYPE_NUMBERING, "numbering.xml".to_owned(), false);

    let mut root_rels = PartRelAlloc::default();
    root_rels.alloc_rel(
        REL_TYPE_OFFICE_DOCUMENT,
        "word/document.xml".to_owned(),
        false,
    );
    if let Some(core) = static_parts.core_xml {
        parts.insert("docProps/core.xml".to_owned(), core.as_bytes().to_vec());
        overrides.push(("/docProps/core.xml", CONTENT_TYPE_CORE_PROPERTIES));
        root_rels.alloc_rel(
            REL_TYPE_CORE_PROPERTIES,
            "docProps/core.xml".to_owned(),
            false,
        );
    }

    append_auxiliary_opc_parts(
        ctx,
        static_parts.comments_parts,
        &mut parts,
        &mut overrides,
        &mut dyn_overrides,
    )?;

    parts.insert("_rels/.rels".to_owned(), root_rels.to_xml()?.into_bytes());
    parts.insert(
        "word/document.xml".to_owned(),
        static_parts.doc_xml.as_bytes().to_vec(),
    );
    parts.insert(
        "word/styles.xml".to_owned(),
        static_parts.styles_xml.as_bytes().to_vec(),
    );
    parts.insert(
        "word/settings.xml".to_owned(),
        static_parts.settings_xml.as_bytes().to_vec(),
    );
    parts.insert(
        "word/numbering.xml".to_owned(),
        static_parts.numbering_xml.as_bytes().to_vec(),
    );
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        ctx.doc_rels.to_xml()?.into_bytes(),
    );

    let ct_xml = build_content_types_xml(&ctx.media.used_exts, &overrides, &dyn_overrides);
    parts.insert("[Content_Types].xml".to_owned(), ct_xml.into_bytes());

    let entries: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    write_zip_deterministic(&entries).map_err(map_store_error)
}

fn append_auxiliary_opc_parts(
    ctx: &mut OdtImportContext<'_>,
    comments_parts: Option<&(String, String)>,
    parts: &mut BTreeMap<String, Vec<u8>>,
    overrides: &mut Vec<(&str, &str)>,
    dyn_overrides: &mut Vec<(String, &'static str)>,
) -> Result<(), IoError> {
    if !ctx.footnotes.is_empty() {
        let fn_xml = build_notes_part_xml(&ctx.footnotes, false);
        parts.insert("word/footnotes.xml".to_owned(), fn_xml.into_bytes());
        overrides.push(("/word/footnotes.xml", CONTENT_TYPE_FOOTNOTES));
        ctx.doc_rels
            .alloc_rel(REL_TYPE_FOOTNOTES, "footnotes.xml".to_owned(), false);
    }
    if !ctx.endnotes.is_empty() {
        let en_xml = build_notes_part_xml(&ctx.endnotes, true);
        parts.insert("word/endnotes.xml".to_owned(), en_xml.into_bytes());
        overrides.push(("/word/endnotes.xml", CONTENT_TYPE_ENDNOTES));
        ctx.doc_rels
            .alloc_rel(REL_TYPE_ENDNOTES, "endnotes.xml".to_owned(), false);
    }
    if let Some((comments_xml, comments_ex_xml)) = comments_parts {
        parts.insert(
            "word/comments.xml".to_owned(),
            comments_xml.as_bytes().to_vec(),
        );
        parts.insert(
            "word/commentsExtended.xml".to_owned(),
            comments_ex_xml.as_bytes().to_vec(),
        );
        overrides.push(("/word/comments.xml", CONTENT_TYPE_COMMENTS));
        overrides.push(("/word/commentsExtended.xml", CONTENT_TYPE_COMMENTS_EXTENDED));
        ctx.doc_rels
            .alloc_rel(REL_TYPE_COMMENTS, "comments.xml".to_owned(), false);
        ctx.doc_rels.alloc_rel(
            REL_TYPE_COMMENTS_EXTENDED,
            "commentsExtended.xml".to_owned(),
            false,
        );
    }

    for (path, xml) in &ctx.sections.header_parts {
        parts.insert(path.clone(), xml.as_bytes().to_vec());
        dyn_overrides.push((format!("/{path}"), CONTENT_TYPE_HEADER));
    }
    for (path, xml) in &ctx.sections.footer_parts {
        parts.insert(path.clone(), xml.as_bytes().to_vec());
        dyn_overrides.push((format!("/{path}"), CONTENT_TYPE_FOOTER));
    }
    for (path, alloc) in &ctx.sections.part_rels {
        parts.insert(path.clone(), alloc.to_xml()?.into_bytes());
    }
    for (path, bytes) in &ctx.media.files {
        parts.insert(path.clone(), bytes.clone());
    }
    for (rels_path, alloc) in [
        ("word/_rels/footnotes.xml.rels", &ctx.footnote_rels),
        ("word/_rels/endnotes.xml.rels", &ctx.endnote_rels),
        ("word/_rels/comments.xml.rels", &ctx.comment_rels),
    ] {
        if !alloc.is_empty() {
            parts.insert(rels_path.to_owned(), alloc.to_xml()?.into_bytes());
        }
    }
    Ok(())
}

fn build_content_types_xml(
    media_exts: &BTreeSet<(&'static str, &'static str)>,
    overrides: &[(&str, &str)],
    dyn_overrides: &[(String, &'static str)],
) -> String {
    let mut xml = String::with_capacity(1024);
    let _ = write!(
        xml,
        r#"{XML_HEADER}<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/>"#
    );
    for (ext, mime) in media_exts {
        let _ = write!(xml, r#"<Default Extension="{ext}" ContentType="{mime}"/>"#);
    }
    for (part, ct) in overrides {
        let _ = write!(xml, r#"<Override PartName="{part}" ContentType="{ct}"/>"#);
    }
    for (part, ct) in dyn_overrides {
        let _ = write!(xml, r#"<Override PartName="{part}" ContentType="{ct}"/>"#);
    }
    xml.push_str("</Types>");
    xml
}

fn element_children(elem: &RawXmlElement) -> impl Iterator<Item = &RawXmlElement> {
    elem.children.iter().filter_map(|n| match n {
        RawXmlNode::Element(ce) => Some(ce),
        RawXmlNode::Text(_) => None,
    })
}

fn odf_attr<'a>(elem: &'a RawXmlElement, ns: &str, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local && a.namespace.as_str() == ns)
        .map(|a| a.value.as_ref())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::Arc;

    use rocx_contracts::{ImportWarningKind, PartId, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{OoxmlPackage, list_comments, read_tracking_settings, serialize_ooxml_part};

    use super::import_odt_to_package;
    use crate::limits::MAX_ODT_NESTING_DEPTH;
    use crate::odt::package::{
        ODF_DC_NS, ODF_DRAW_NS, ODF_FO_NS, ODF_LOEXT_NS, ODF_META_NS, ODF_OFFICE_NS, ODF_STYLE_NS,
        ODF_SVG_NS, ODF_TABLE_NS, ODF_TEXT_NS, ODF_XLINK_NS, OdtWriteEntry, write_odt_zip,
    };
    use crate::{CancellationToken, FormatId, ImportOptions, IoError};

    fn wrap_content(auto_styles: &str, body_inner: &str) -> Vec<u8> {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-content
                xmlns:office="{ODF_OFFICE_NS}"
                xmlns:style="{ODF_STYLE_NS}"
                xmlns:text="{ODF_TEXT_NS}"
                xmlns:table="{ODF_TABLE_NS}"
                xmlns:draw="{ODF_DRAW_NS}"
                xmlns:fo="{ODF_FO_NS}"
                xmlns:xlink="{ODF_XLINK_NS}"
                xmlns:dc="{ODF_DC_NS}"
                xmlns:meta="{ODF_META_NS}"
                xmlns:svg="{ODF_SVG_NS}"
                xmlns:loext="{ODF_LOEXT_NS}"
                office:version="1.2">
                <office:automatic-styles>{auto_styles}</office:automatic-styles>
                <office:body><office:text>{body_inner}</office:text></office:body>
            </office:document-content>"#
        )
        .into_bytes()
    }

    fn wrap_styles(inner: &str) -> Vec<u8> {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-styles
                xmlns:office="{ODF_OFFICE_NS}"
                xmlns:style="{ODF_STYLE_NS}"
                xmlns:text="{ODF_TEXT_NS}"
                xmlns:table="{ODF_TABLE_NS}"
                xmlns:draw="{ODF_DRAW_NS}"
                xmlns:fo="{ODF_FO_NS}"
                xmlns:xlink="{ODF_XLINK_NS}"
                xmlns:svg="{ODF_SVG_NS}"
                xmlns:loext="{ODF_LOEXT_NS}"
                office:version="1.2">
                {inner}
            </office:document-styles>"#
        )
        .into_bytes()
    }

    fn build_odt(entries: &[OdtWriteEntry<'_>]) -> Vec<u8> {
        write_odt_zip(entries, &ResourceLimits::DEFAULT, &CancellationToken::new())
            .expect("write odt zip")
    }

    fn part_xml_str(pkg: &OoxmlPackage, path: &str) -> String {
        let pid = PartId::new(path).expect("valid part id");
        if let Some(part) = pkg.part(&pid) {
            let bytes = serialize_ooxml_part(part).expect("serialize part");
            return String::from_utf8(bytes).expect("utf8 xml");
        }
        let raw = pkg.raw_part(&pid).expect("part present");
        String::from_utf8(raw.to_vec()).expect("utf8 raw xml")
    }

    fn encode_png(w: u32, h: u32) -> Vec<u8> {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.put_pixel(x, y, image::Rgba([40, 120, 200, 255]));
            }
        }
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .expect("encode png");
        out
    }

    fn assert_layout_succeeds(pkg: &OoxmlPackage) {
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(fonts);
        let laid = layout_document_full(pkg, &measurer, None, &LayoutOptions::default())
            .expect("rocx-layout must accept imported ODT package");
        assert!(!laid.pages.is_empty());
    }

    #[test]
    fn imports_metadata_whitespace_collapsing_headings_spans_and_page_breaks() {
        let styles = wrap_styles(
            r##"
            <office:styles>
                <style:style style:name="Standard" style:family="paragraph"/>
                <style:style style:name="Heading_20_1" style:family="paragraph" style:parent-style-name="Standard" style:default-outline-level="1">
                    <style:text-properties fo:font-size="16pt" fo:font-weight="bold"/>
                </style:style>
                <style:style style:name="Strong" style:family="text">
                    <style:text-properties fo:font-weight="bold"/>
                </style:style>
            </office:styles>
            "##,
        );
        let content = wrap_content(
            r##"
            <style:style style:name="PBreak" style:family="paragraph" style:parent-style-name="Standard">
                <style:paragraph-properties fo:break-before="page" fo:break-after="page"/>
            </style:style>
            <style:style style:name="TScaled" style:family="text">
                <style:text-properties fo:font-size="150%" fo:font-style="italic"/>
            </style:style>
            "##,
            r##"
            <text:h text:outline-level="1" text:style-name="Heading_20_1">  Title   Line  </text:h>
            <text:h text:outline-level="2" text:style-name="Standard">Subheading</text:h>
            <text:p text:style-name="Standard">   Hello
                <text:span text:style-name="Strong">  bold</text:span><text:span text:style-name="TScaled">  world</text:span><text:s text:c="3"/><text:tab/>tabbed<text:line-break/>next<text:soft-page-break/>   </text:p>
            <text:p text:style-name="PBreak">Breaks</text:p>
            "##,
        );
        let meta = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-meta xmlns:office="{ODF_OFFICE_NS}" xmlns:dc="{ODF_DC_NS}" xmlns:meta="{ODF_META_NS}">
                <office:meta>
                    <dc:title>Sample Title</dc:title>
                    <dc:subject>Subject</dc:subject>
                    <dc:creator>Ada</dc:creator>
                    <dc:description>Summary text</dc:description>
                    <dc:language>en-US</dc:language>
                    <meta:keyword>rust</meta:keyword>
                    <meta:keyword>odt</meta:keyword>
                    <meta:creation-date>2026-01-01T10:00:00Z</meta:creation-date>
                    <dc:date>2026-01-02T12:00:00Z</dc:date>
                </office:meta>
            </office:document-meta>"#
        );

        let odt = build_odt(&[
            OdtWriteEntry {
                path: "styles.xml",
                bytes: &styles,
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: &content,
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "meta.xml",
                bytes: meta.as_bytes(),
                media_type: "text/xml",
            },
        ]);

        let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import succeeds");
        assert_eq!(res.format, FormatId::Odt);
        assert!(res.lossy_source);

        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        assert!(doc_xml.contains(r#"<w:pStyle w:val="Heading1"/>"#));
        assert!(doc_xml.contains(r#"<w:outlineLvl w:val="1"/>"#));
        assert!(doc_xml.contains(">Title Line<"));
        assert!(doc_xml.contains(r#"xml:space="preserve">Hello <"#));
        assert!(doc_xml.contains(r#"xml:space="preserve">   <"#));
        assert!(doc_xml.contains("<w:tab/>"));
        assert!(doc_xml.contains("<w:br/>"));
        assert!(doc_xml.contains("<w:pageBreakBefore/>"));
        assert!(doc_xml.contains(r#"<w:br w:type="page"/>"#));

        let core_xml = part_xml_str(&res.package, "docProps/core.xml");
        assert!(core_xml.contains("<dc:title>Sample Title</dc:title>"));
        assert!(core_xml.contains("<cp:keywords>rust, odt</cp:keywords>"));
        assert!(core_xml.contains("2026-01-01T10:00:00Z"));
        assert_layout_succeeds(&res.package);
    }

    #[test]
    fn imports_lists_with_headers_nested_levels_start_value_and_continuation() {
        let styles = wrap_styles(
            r#"
            <office:styles>
                <text:list-style style:name="NumList">
                    <text:list-level-style-number text:level="1" style:num-format="1" style:num-suffix="."/>
                    <text:list-level-style-number text:level="2" style:num-format="a" style:num-suffix=")"/>
                </text:list-style>
            </office:styles>
            "#,
        );
        let mut deep_open = String::new();
        let mut deep_close = String::new();
        for lvl in 0..10 {
            deep_open.push_str("<text:list><text:list-item>");
            if lvl == 9 {
                deep_open.push_str("<text:p>Leaf10</text:p>");
            }
            deep_close.push_str("</text:list-item></text:list>");
        }
        let body = format!(
            r#"
            <text:list xml:id="LMain" text:style-name="NumList">
                <text:list-header><text:p>HeaderNoNum</text:p></text:list-header>
                <text:list-item><text:p>One</text:p></text:list-item>
                <text:list-item text:start-value="5">
                    <text:p>Five</text:p>
                    <text:list><text:list-item><text:p>SubA</text:p></text:list-item></text:list>
                </text:list-item>
                <text:list-item><text:p>Six</text:p></text:list-item>
            </text:list>
            <text:list text:style-name="NumList" text:continue-numbering="true">
                <text:list-item><text:p>Seven</text:p></text:list-item>
            </text:list>
            <text:list text:continue-list="LMain">
                <text:list-item><text:p>Eight</text:p></text:list-item>
            </text:list>
            {deep_open}{deep_close}
            "#
        );
        let content = wrap_content("", &body);
        let odt = build_odt(&[
            OdtWriteEntry {
                path: "styles.xml",
                bytes: &styles,
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: &content,
                media_type: "text/xml",
            },
        ]);

        let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import lists");
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("list level"))
        );

        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        let num_xml = part_xml_str(&res.package, "word/numbering.xml");
        assert!(num_xml.contains(r#"<w:startOverride w:val="5"/>"#));

        // Header paragraph has no numPr; Five, Six, Seven, Eight share the start=5 numId (4).
        assert!(!doc_xml.contains(r#"<w:numPr/><w:r><w:t>HeaderNoNum"#));
        assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Five"#));
        assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Six"#));
        assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Seven"#));
        assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Eight"#));
        assert!(doc_xml.contains(r#"<w:ilvl w:val="8"/>"#));
        assert_layout_succeeds(&res.package);
    }

    #[test]
    fn imports_tables_with_spans_nested_tables_and_trims_trailing_empty_repeats() {
        let content = wrap_content(
            r##"
            <style:style style:name="Tbl1" style:family="table">
                <style:table-properties style:width="6in"/>
            </style:style>
            <style:style style:name="C1" style:family="table-column">
                <style:table-column-properties style:column-width="2in"/>
            </style:style>
            <style:style style:name="R1" style:family="table-row">
                <style:table-row-properties style:min-row-height="0.4in" fo:keep-together="always"/>
            </style:style>
            <style:style style:name="CellBg" style:family="table-cell">
                <style:table-cell-properties fo:border="0.75pt solid #000000" fo:background-color="#e8eef5"/>
            </style:style>
            "##,
            r##"
            <table:table table:style-name="Tbl1">
                <table:table-column table:style-name="C1" table:number-columns-repeated="3"/>
                <table:table-column table:number-columns-repeated="16381"/>
                <table:table-header-rows>
                    <table:table-row table:style-name="R1">
                        <table:table-cell table:style-name="CellBg" table:number-columns-spanned="2"><text:p>HdrSpan</text:p></table:table-cell>
                        <table:covered-table-cell/>
                        <table:table-cell><text:p>H3</text:p></table:table-cell>
                        <table:table-cell table:number-columns-repeated="16381"/>
                    </table:table-row>
                </table:table-header-rows>
                <table:table-row>
                    <table:table-cell table:number-rows-spanned="2"><text:p>VMergeTop</text:p></table:table-cell>
                    <table:table-cell>
                        <table:table>
                            <table:table-column table:style-name="C1"/>
                            <table:table-row><table:table-cell><text:p>Inner</text:p></table:table-cell></table:table-row>
                        </table:table>
                    </table:table-cell>
                    <table:table-cell><text:p>R1C3</text:p></table:table-cell>
                </table:table-row>
                <table:table-row>
                    <table:covered-table-cell/>
                    <table:table-cell><text:p>R2C2</text:p></table:table-cell>
                    <table:table-cell><text:p>R2C3</text:p></table:table-cell>
                </table:table-row>
                <table:table-row table:number-rows-repeated="5000">
                    <table:table-cell table:number-columns-repeated="3"><text:p/></table:table-cell>
                </table:table-row>
            </table:table>
            "##,
        );
        let odt = build_odt(&[OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        }]);

        let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import table");
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Truncated)
        );
        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        assert_eq!(doc_xml.matches("<w:gridCol ").count(), 4); // 3 outer cols + 1 inner col
        assert!(doc_xml.contains("<w:tblHeader/>"));
        assert!(doc_xml.contains("<w:cantSplit/>"));
        assert!(doc_xml.contains(r#"<w:gridSpan w:val="2"/>"#));
        assert!(doc_xml.contains(r#"<w:vMerge w:val="restart"/>"#));
        assert!(doc_xml.contains("<w:vMerge/>"));
        assert_layout_succeeds(&res.package);

        // Non-empty repeated row exceeding MAX_ODT_REPEAT_COUNT must fail with LimitExceeded.
        let bad_content = wrap_content(
            "",
            r#"<table:table><table:table-row table:number-rows-repeated="1025"><table:table-cell><text:p>Data</text:p></table:table-cell></table:table-row></table:table>"#,
        );
        let bad_odt = build_odt(&[OdtWriteEntry {
            path: "content.xml",
            bytes: &bad_content,
            media_type: "text/xml",
        }]);
        assert!(matches!(
            import_odt_to_package(&bad_odt, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));
    }

    #[test]
    fn imports_hyperlinks_spacing_bookmarks_and_fields() {
        let content = wrap_content(
            "",
            r##"
            <text:p>See <text:a xlink:href="https://example.com/path?a=1&amp;b=2"> this </text:a> and <text:a xlink:href="#sec1">anchor</text:a> or<text:a xlink:href="javascript:alert(1)"> bad</text:a>!</text:p>
            <text:p><text:bookmark-start text:name="sec1"/>Anchored<text:bookmark-end text:name="sec1"/><text:bookmark text:name="pt"/><text:bookmark-start text:name="dangling"/></text:p>
            <text:p><text:page-number>1</text:page-number>/<text:page-count>2</text:page-count> <text:date>2026</text:date> <text:bookmark-ref text:ref-name="sec1">ref</text:bookmark-ref></text:p>
            "##,
        );
        let odt = build_odt(&[OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        }]);

        let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import links");
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("hyperlink"))
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Repair && w.message.contains("dangling"))
        );

        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        // Inter-element spacing: "See " + "this " (leading space collapsed) + "and " (leading space collapsed) + "or" + " bad" (kept)!
        assert!(doc_xml.contains(r#"<w:t xml:space="preserve">See </w:t>"#));
        assert!(doc_xml.contains(r#"<w:t xml:space="preserve">this </w:t>"#));
        assert!(doc_xml.contains(r#"<w:t xml:space="preserve">and </w:t>"#));
        assert!(doc_xml.contains(r#"<w:t xml:space="preserve"> bad</w:t>"#));
        assert!(doc_xml.contains(r#"<w:hyperlink w:anchor="sec1">"#));
        assert!(doc_xml.contains(r#"<w:fldSimple w:instr="PAGE">"#));
        assert!(doc_xml.contains(r#"<w:fldSimple w:instr="NUMPAGES">"#));
        assert!(doc_xml.contains(r#"<w:fldSimple w:instr="REF sec1">"#));
        assert!(
            res.package
                .external_targets()
                .iter()
                .any(|e| e.raw_target == "https://example.com/path?a=1&b=2")
        );
    }

    #[test]
    fn imports_images_svg_crop_rotation_opacity_and_rejects_external_or_corrupt() {
        let png = encode_png(20, 10);
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="72pt" height="36pt"><rect width="72" height="36"/></svg>"#;
        let content = wrap_content(
            r#"
            <style:style style:name="GrBg" style:family="graphic">
                <style:graphic-properties style:wrap="run-through" style:run-through="background" style:horizontal-pos="center" style:horizontal-rel="page" style:vertical-pos="top" style:vertical-rel="page" fo:clip="rect(1pt, 2pt, 1pt, 2pt)" draw:image-opacity="50%"/>
            </style:style>
            "#,
            r#"
            <text:p>
                <draw:frame draw:name="InlinePng" text:anchor-type="as-char" svg:width="2in" svg:height="1in">
                    <draw:image xlink:href="Pictures/pic.png"/>
                    <svg:title>My Title</svg:title>
                    <svg:desc>My Desc</svg:desc>
                </draw:frame>
                <draw:frame draw:name="AnchorSvg" draw:style-name="GrBg" text:anchor-type="page" svg:width="1in" svg:height="0.5in" svg:x="1in" svg:y="1in" draw:transform="rotate(1.57079632679)">
                    <draw:image xlink:href="Pictures/vec.svg"/>
                </draw:frame>
                <draw:frame text:anchor-type="as-char" svg:width="1in" svg:height="1in">
                    <draw:image xlink:href="https://example.com/remote.png"/>
                </draw:frame>
                <draw:frame text:anchor-type="as-char" svg:width="1in" svg:height="1in">
                    <draw:image xlink:href="Pictures/bad.png"/>
                </draw:frame>
                <draw:custom-shape svg:width="1in" svg:height="1in"/>
            </text:p>
            "#,
        );
        let odt = build_odt(&[
            OdtWriteEntry {
                path: "content.xml",
                bytes: &content,
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "Pictures/pic.png",
                bytes: &png,
                media_type: "image/png",
            },
            OdtWriteEntry {
                path: "Pictures/vec.svg",
                bytes: svg,
                media_type: "image/svg+xml",
            },
            OdtWriteEntry {
                path: "Pictures/bad.png",
                bytes: b"\x89PNG\r\n\x1a\ncorrupt",
                media_type: "image/png",
            },
        ]);

        let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import images");
        assert!(res.warnings.len() >= 3);
        assert!(
            res.package
                .raw_part(&PartId::new("word/media/img_1.png").expect("id"))
                .is_some()
        );
        assert!(
            res.package
                .raw_part(&PartId::new("word/media/img_2.svg").expect("id"))
                .is_some()
        );

        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        assert!(doc_xml.contains("<wp:inline "));
        assert!(doc_xml.contains(r#"title="My Title""#));
        assert!(doc_xml.contains(r#"descr="My Desc""#));
        assert!(doc_xml.contains(r#"behindDoc="1""#));
        assert!(doc_xml.contains("<wp:wrapNone/>"));
        assert!(doc_xml.contains(r#"<a:alphaModFix amt="50000"/>"#));
        assert!(doc_xml.contains("<a:srcRect "));
        assert!(doc_xml.contains("rot=\""));
    }

    #[test]
    fn imports_master_pages_headers_footers_and_footnotes_endnotes() {
        let styles = wrap_styles(
            r#"
            <office:styles>
                <style:style style:name="Standard" style:family="paragraph"/>
                <text:notes-configuration text:note-class="footnote" style:num-format="1" text:start-value="1"/>
                <text:notes-configuration text:note-class="endnote" style:num-format="i" text:start-value="1"/>
            </office:styles>
            <office:automatic-styles>
                <style:page-layout style:name="pm1">
                    <style:page-layout-properties fo:page-width="8.5in" fo:page-height="11in" fo:margin="1in"/>
                    <style:header-style><style:header-footer-properties fo:min-height="0.25in" fo:margin-bottom="0.1in"/></style:header-style>
                </style:page-layout>
                <style:page-layout style:name="pm2">
                    <style:page-layout-properties fo:page-width="11in" fo:page-height="8.5in" style:print-orientation="landscape" fo:margin="0.75in">
                        <style:columns fo:column-count="2" fo:column-gap="0.5in"><style:column-sep/></style:columns>
                    </style:page-layout-properties>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pm1">
                    <style:header><text:p>StdHdr <text:a xlink:href="https://example.com/hdr">link</text:a></text:p></style:header>
                    <style:footer><text:p>StdFtr</text:p></style:footer>
                </style:master-page>
                <style:master-page style:name="Landscape" style:page-layout-name="pm2">
                    <loext:header-first><text:p>FirstHdr</text:p></loext:header-first>
                    <style:header-left><text:p>EvenHdr</text:p></style:header-left>
                    <style:footer><text:p>LandFtr</text:p></style:footer>
                </style:master-page>
            </office:master-styles>
            "#,
        );
        let content = wrap_content(
            r#"
            <style:style style:name="PLand" style:family="paragraph" style:master-page-name="Landscape">
                <style:paragraph-properties style:page-number="1">
                    <style:tab-stops>
                        <style:tab-stop style:position="3in" style:type="center" style:leader-style="dotted"/>
                    </style:tab-stops>
                </style:paragraph-properties>
            </style:style>
            "#,
            r#"
            <text:p>First section<text:note text:note-class="footnote"><text:note-body><text:p>Fn body</text:p></text:note-body></text:note></text:p>
            <text:p text:style-name="PLand">Second section<text:note text:note-class="endnote"><text:note-body><text:p>En body</text:p></text:note-body></text:note></text:p>
            "#,
        );
        let odt = build_odt(&[
            OdtWriteEntry {
                path: "styles.xml",
                bytes: &styles,
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: &content,
                media_type: "text/xml",
            },
        ]);

        let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import sections");
        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        let settings_xml = part_xml_str(&res.package, "word/settings.xml");
        let fn_xml = part_xml_str(&res.package, "word/footnotes.xml");
        let en_xml = part_xml_str(&res.package, "word/endnotes.xml");

        assert!(settings_xml.contains("<w:evenAndOddHeaders/>"));
        assert!(settings_xml.contains("<w:footnotePr>"));
        assert!(settings_xml.contains("<w:endnotePr>"));
        assert!(doc_xml.contains(r#"<w:tab w:leader="dot" w:pos="4320" w:val="center"/>"#));
        assert!(doc_xml.contains(r#"w:orient="landscape""#));
        assert!(doc_xml.contains("<w:titlePg/>"));
        assert!(doc_xml.contains(r#"<w:cols w:num="2""#));
        assert!(fn_xml.contains(r#"w:id="-1" w:type="separator""#));
        assert!(fn_xml.contains(r#"w:id="0" w:type="continuationSeparator""#));
        assert!(fn_xml.contains("<w:footnoteRef/>"));
        assert!(en_xml.contains(r#"w:id="-1" w:type="separator""#));
        assert!(en_xml.contains(r#"w:id="0" w:type="continuationSeparator""#));
        assert!(en_xml.contains("<w:endnoteRef/>"));
        assert!(
            res.package
                .external_targets()
                .iter()
                .any(|e| e.raw_target == "https://example.com/hdr")
        );
        assert_layout_succeeds(&res.package);
    }

    #[test]
    fn imports_threaded_comments_mixed_unnamed_and_tracked_changes() {
        let content = wrap_content(
            "",
            r#"
            <text:tracked-changes>
                <text:changed-region xml:id="ct1"><text:insertion><office:change-info><dc:creator>Bob</dc:creator><dc:date>2026-01-01T00:00:00Z</dc:date></office:change-info></text:insertion></text:changed-region>
                <text:changed-region xml:id="ct2"><text:deletion><office:change-info><dc:creator>Bob</dc:creator></office:change-info><text:p>Removed</text:p></text:deletion></text:changed-region>
                <text:changed-region xml:id="ct3"><text:format-change><office:change-info><dc:creator>Bob</dc:creator></office:change-info></text:format-change></text:changed-region>
            </text:tracked-changes>
            <text:p><office:annotation office:name="c1"><dc:creator>Alice</dc:creator><dc:date>2026-01-01T01:00:00Z</dc:date><text:p>Root note</text:p></office:annotation>Hello <office:annotation-end office:name="c1"/><office:annotation loext:parent-name="c1" loext:resolved="true"><dc:creator>Bob</dc:creator><text:p>Reply</text:p></office:annotation><office:annotation><dc:creator>Carl</dc:creator><text:p>Unnamed</text:p></office:annotation> <text:change-start text:change-id="ct1"/>Added<text:change-end text:change-id="ct1"/><text:change text:change-id="ct2"/><text:change-start text:change-id="ct3"/>Fmt<text:change-end text:change-id="ct3"/></text:p>
            "#,
        );
        let odt = build_odt(&[OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        }]);

        let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import review");
        assert!(read_tracking_settings(&res.package).track_revisions);

        let comments = list_comments(&res.package);
        assert_eq!(comments.len(), 3);
        assert_eq!(comments[0].author, "Alice");
        assert_eq!(
            comments[1].parent_comment_id.as_deref(),
            Some(comments[0].id.as_str())
        );
        assert!(comments[1].done);
        assert_eq!(comments[2].author, "Carl");

        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        assert!(doc_xml.contains(r#"<w:commentReference w:id="1"/>"#));
        assert!(!doc_xml.contains(r#"<w:commentReference w:id="2"/>"#));
        assert!(doc_xml.contains(r#"<w:commentReference w:id="3"/>"#));
        assert!(doc_xml.contains("<w:ins "));
        assert!(doc_xml.contains("<w:del "));
        assert!(doc_xml.contains("<w:delText>Removed</w:delText>"));
        assert!(doc_xml.contains("<w:rPrChange "));
    }

    #[test]
    fn enforces_cancellation_invalid_roots_space_caps_and_nesting_depth() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            import_odt_to_package(
                b"x",
                &ImportOptions {
                    cancel,
                    ..ImportOptions::default()
                }
            )
            .unwrap_err(),
            IoError::Cancelled
        );

        let ods_root = build_odt(&[OdtWriteEntry {
            path: "content.xml",
            bytes: br#"<office:document-spreadsheet xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"/>"#,
            media_type: "text/xml",
        }]);
        assert!(matches!(
            import_odt_to_package(&ods_root, &ImportOptions::default()),
            Err(IoError::UnsupportedFormat(_))
        ));

        let big_spaces = build_odt(&[OdtWriteEntry {
            path: "content.xml",
            bytes: &wrap_content("", r#"<text:p><text:s text:c="5000"/></text:p>"#),
            media_type: "text/xml",
        }]);
        assert!(matches!(
            import_odt_to_package(&big_spaces, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));

        let mut deep = String::new();
        for _ in 0..=(MAX_ODT_NESTING_DEPTH + 1) {
            deep.push_str("<text:span>");
        }
        deep.push('x');
        for _ in 0..=(MAX_ODT_NESTING_DEPTH + 1) {
            deep.push_str("</text:span>");
        }
        let deep_odt = build_odt(&[OdtWriteEntry {
            path: "content.xml",
            bytes: &wrap_content("", &format!("<text:p>{deep}</text:p>")),
            media_type: "text/xml",
        }]);
        assert!(matches!(
            import_odt_to_package(&deep_odt, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));

        // Malformed meta.xml produces UnreadablePart warning but document still imports.
        let bad_meta_odt = build_odt(&[
            OdtWriteEntry {
                path: "content.xml",
                bytes: &wrap_content("", "<text:p>Ok</text:p>"),
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "meta.xml",
                bytes: b"<broken",
                media_type: "text/xml",
            },
        ]);
        let ok_res = import_odt_to_package(&bad_meta_odt, &ImportOptions::default())
            .expect("bad meta is non-fatal");
        assert!(
            ok_res
                .warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::UnreadablePart)
        );
    }

    #[test]
    fn imports_44_col_table_with_22_horizontal_spans_and_header_cell_scope() {
        let mut row_cells = String::new();
        for i in 0..22 {
            let _ = std::fmt::Write::write_fmt(
                &mut row_cells,
                format_args!(
                    r#"<table:table-cell table:number-columns-spanned="2"><text:p>S{i}</text:p></table:table-cell><table:covered-table-cell/>"#
                ),
            );
        }
        let styles = wrap_styles(
            r##"
            <office:automatic-styles>
                <style:style style:name="HdrCellShade" style:family="table-cell">
                    <style:table-cell-properties fo:background-color="#ffeedd"/>
                </style:style>
                <style:page-layout style:name="pm1">
                    <style:page-layout-properties fo:page-width="8.5in" fo:page-height="11in" fo:margin="1in"/>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pm1">
                    <style:header>
                        <table:table>
                            <table:table-column/>
                            <table:table-row table:number-rows-repeated="3">
                                <table:table-cell table:style-name="HdrCellShade"><text:p/></table:table-cell>
                            </table:table-row>
                        </table:table>
                    </style:header>
                </style:master-page>
            </office:master-styles>
            "##,
        );
        let content = wrap_content(
            "",
            &format!(
                r#"<table:table><table:table-column table:number-columns-repeated="44"/><table:table-row>{row_cells}</table:table-row></table:table>"#
            ),
        );
        let odt = build_odt(&[
            OdtWriteEntry {
                path: "styles.xml",
                bytes: &styles,
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: &content,
                media_type: "text/xml",
            },
        ]);

        let res =
            import_odt_to_package(&odt, &ImportOptions::default()).expect("44-col span table");
        assert!(
            !res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Truncated)
        );
        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        assert_eq!(doc_xml.matches("<w:gridCol ").count(), 44);
        assert_eq!(doc_xml.matches(r#"<w:gridSpan w:val="2"/>"#).count(), 22);
        let hdr_xml = part_xml_str(&res.package, "word/header1.xml");
        assert_eq!(hdr_xml.matches("<w:tr>").count(), 3);
        assert!(hdr_xml.contains(r#"w:fill="FFEEDD""#));
    }

    #[test]
    fn imports_nested_named_spans_preserve_outer_link_and_char_styles() {
        let styles = wrap_styles(
            r##"
            <office:styles>
                <style:style style:name="Strong_20_Emphasis" style:family="text">
                    <style:text-properties fo:font-weight="bold"/>
                </style:style>
                <style:style style:name="Emphasis" style:family="text">
                    <style:text-properties fo:font-style="italic"/>
                </style:style>
            </office:styles>
            "##,
        );
        let content = wrap_content(
            "",
            r#"
            <text:p>
                <text:a xlink:href="https://example.com/nested"><text:span text:style-name="Emphasis">LinkItal</text:span></text:a>
                <text:span text:style-name="Strong_20_Emphasis"><text:span text:style-name="Emphasis">BoldItal</text:span></text:span>
            </text:p>
            "#,
        );
        let odt = build_odt(&[
            OdtWriteEntry {
                path: "styles.xml",
                bytes: &styles,
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: &content,
                media_type: "text/xml",
            },
        ]);

        let res =
            import_odt_to_package(&odt, &ImportOptions::default()).expect("import nested spans");
        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        assert!(doc_xml.contains(
            r#"<w:r><w:rPr><w:rStyle w:val="Emphasis"/><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr><w:t>LinkItal</w:t></w:r>"#
        ));
        assert!(doc_xml.contains(
            r#"<w:r><w:rPr><w:rStyle w:val="Emphasis"/><w:b/><w:bCs/></w:rPr><w:t>BoldItal</w:t></w:r>"#
        ));

        let custom_styles = wrap_styles(
            r##"
            <office:styles>
                <style:style style:name="Internet_20_link" style:family="text">
                    <style:text-properties fo:color="#008000" style:text-underline-style="solid" style:text-underline-type="single"/>
                </style:style>
                <style:style style:name="Emphasis" style:family="text">
                    <style:text-properties fo:font-style="italic"/>
                </style:style>
            </office:styles>
            "##,
        );
        let custom_content = wrap_content(
            "",
            r#"<text:p><text:span text:style-name="Internet_20_link"><text:span text:style-name="Emphasis">CustomLink</text:span></text:span></text:p>"#,
        );
        let custom_odt = build_odt(&[
            OdtWriteEntry {
                path: "styles.xml",
                bytes: &custom_styles,
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: &custom_content,
                media_type: "text/xml",
            },
        ]);
        let custom_res =
            import_odt_to_package(&custom_odt, &ImportOptions::default()).expect("custom link");
        let custom_doc = part_xml_str(&custom_res.package, "word/document.xml");
        assert!(custom_doc.contains(
            r#"<w:r><w:rPr><w:rStyle w:val="Emphasis"/><w:color w:val="008000"/><w:u w:val="single"/></w:rPr><w:t>CustomLink</w:t></w:r>"#
        ));
    }

    #[test]
    fn imports_continued_list_without_style_keeps_numbering_on_start_value() {
        let styles = wrap_styles(
            r#"
            <office:styles>
                <text:list-style style:name="NumList">
                    <text:list-level-style-number text:level="1" style:num-format="1" style:num-suffix="."/>
                </text:list-style>
            </office:styles>
            "#,
        );
        let content = wrap_content(
            "",
            r#"
            <text:list text:style-name="NumList">
                <text:list-item><text:p>One</text:p></text:list-item>
            </text:list>
            <text:list text:continue-numbering="true">
                <text:list-item text:start-value="10"><text:p>Ten</text:p></text:list-item>
                <text:list-item><text:p>Eleven</text:p></text:list-item>
            </text:list>
            "#,
        );
        let odt = build_odt(&[
            OdtWriteEntry {
                path: "styles.xml",
                bytes: &styles,
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: &content,
                media_type: "text/xml",
            },
        ]);

        let res =
            import_odt_to_package(&odt, &ImportOptions::default()).expect("import continued list");
        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        let num_xml = part_xml_str(&res.package, "word/numbering.xml");
        assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Ten"#));
        assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Eleven"#));
        assert!(num_xml.contains(
            r#"<w:num w:numId="4"><w:abstractNumId w:val="3"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="10"/></w:lvlOverride></w:num>"#
        ));
        assert!(!num_xml.contains(r#"<w:num w:numId="4"><w:abstractNumId w:val="1"/>"#));
    }

    #[test]
    fn imports_block_level_format_change_before_paragraph() {
        let content = wrap_content(
            "",
            r#"
            <text:tracked-changes>
                <text:changed-region xml:id="ctFmt"><text:format-change><office:change-info><dc:creator>Bob</dc:creator></office:change-info></text:format-change></text:changed-region>
                <text:changed-region xml:id="ctEmpty"><text:format-change><office:change-info><dc:creator>Bob</dc:creator></office:change-info></text:format-change></text:changed-region>
            </text:tracked-changes>
            <text:change-start text:change-id="ctFmt"/>
            <text:p>ChangedBlock</text:p>
            <text:change-end text:change-id="ctFmt"/>
            <text:change-start text:change-id="ctEmpty"/>
            <text:change-end text:change-id="ctEmpty"/>
            <text:p>Untouched</text:p>
            "#,
        );
        let odt = build_odt(&[OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        }]);

        let res =
            import_odt_to_package(&odt, &ImportOptions::default()).expect("import fmt change");
        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        assert_eq!(doc_xml.matches("<w:pPrChange ").count(), 1);
        assert!(doc_xml.contains("ChangedBlock"));
        assert!(doc_xml.contains("<w:p><w:r><w:t>Untouched</w:t></w:r></w:p>"));
    }

    #[test]
    fn imports_subsequent_section_without_first_header_shows_default_on_page_one() {
        let styles = wrap_styles(
            r#"
            <office:styles>
                <style:style style:name="Standard" style:family="paragraph"/>
            </office:styles>
            <office:automatic-styles>
                <style:page-layout style:name="pm1">
                    <style:page-layout-properties fo:page-width="8.5in" fo:page-height="11in" fo:margin="1in"/>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pm1">
                    <loext:header-first><text:p>Sec1First</text:p></loext:header-first>
                    <style:header><text:p>Sec1Def</text:p></style:header>
                </style:master-page>
                <style:master-page style:name="SecondSec" style:page-layout-name="pm1">
                    <style:header><text:p>Sec2Def</text:p></style:header>
                </style:master-page>
            </office:master-styles>
            "#,
        );
        let content = wrap_content(
            r#"
            <style:style style:name="PSec2" style:family="paragraph" style:master-page-name="SecondSec">
                <style:paragraph-properties style:page-number="1"/>
            </style:style>
            "#,
            r#"
            <text:p>Section One</text:p>
            <text:p text:style-name="PSec2">Section Two</text:p>
            "#,
        );
        let odt = build_odt(&[
            OdtWriteEntry {
                path: "styles.xml",
                bytes: &styles,
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: &content,
                media_type: "text/xml",
            },
        ]);

        let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import sections");
        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        assert_eq!(doc_xml.matches("<w:titlePg/>").count(), 1);

        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(fonts);
        let laid = layout_document_full(&res.package, &measurer, None, &LayoutOptions::default())
            .expect("layout 2-section document");
        assert_eq!(laid.pages.len(), 2);
        assert_eq!(
            laid.pages[0].headers[0].role,
            rocx_layout::HeaderFooterRole::HeaderFirst
        );
        assert!(
            part_xml_str(&res.package, laid.pages[0].headers[0].part_id.as_str())
                .contains("Sec1First")
        );
        assert_eq!(
            laid.pages[1].headers[0].role,
            rocx_layout::HeaderFooterRole::HeaderDefault
        );
        assert!(
            part_xml_str(&res.package, laid.pages[1].headers[0].part_id.as_str())
                .contains("Sec2Def")
        );
    }

    #[test]
    fn odt_import_clamps_or_rejects_malformed_drop_cap_and_line_numbering_attrs() {
        use rocx_contracts::{DropCapMode, DropCapSpec, HyphenationSettings, LineNumberingSpec};
        use rocx_store::{
            read_drop_cap_spec, read_hyphenation_settings, read_section_line_numbering,
            validate_package_invariants,
        };

        let styles = wrap_styles(
            r##"
            <office:styles>
                <style:default-style style:family="paragraph">
                    <style:paragraph-properties fo:hyphenation-ladder-count="9999"/>
                    <style:text-properties fo:hyphenate="true" fo:hyphenation-remain-char-count="999999" fo:hyphenation-push-char-count="-4"/>
                </style:default-style>
                <style:style style:name="Standard" style:family="paragraph"/>
                <text:linenumbering-configuration text:number-lines="true" text:increment="0" text:offset="-20pt" text:restart-on-page="true"/>
            </office:styles>
            <office:automatic-styles>
                <style:page-layout style:name="pmBad">
                    <style:page-layout-properties fo:page-width="8.5in" fo:page-height="11in" fo:margin="1in" fo:border="999pt solid #123456" fo:padding="999pt" fo:background-color="not-a-color"/>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pmBad"/>
            </office:master-styles>
            "##,
        );
        let content = wrap_content(
            r##"
            <style:style style:name="PDropBad" style:family="paragraph" style:parent-style-name="Standard">
                <style:paragraph-properties text:number-lines="false">
                    <style:drop-cap style:lines="-5" style:length="999" style:distance="NaNpt"/>
                </style:paragraph-properties>
            </style:style>
            "##,
            r##"
            <text:p text:style-name="PDropBad">Malformed drop cap paragraph text</text:p>
            "##,
        );
        let odt = build_odt(&[
            OdtWriteEntry {
                path: "styles.xml",
                bytes: &styles,
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: &content,
                media_type: "text/xml",
            },
        ]);

        let res = import_odt_to_package(&odt, &ImportOptions::default())
            .expect("malformed ODT attrs must clamp cleanly without error/panic");
        validate_package_invariants(&res.package).expect("valid package invariants");
        assert!(
            !res.warnings.is_empty(),
            "expected warnings for malformed ODT attributes"
        );

        let body = res
            .package
            .main_part()
            .root
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .expect("body");
        let first_p = body
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("p"))
            .expect("first para");

        let dc = read_drop_cap_spec(first_p).expect("clamped drop cap");
        assert_eq!(dc.mode, DropCapMode::Dropped);
        assert!(
            (DropCapSpec::MIN_LINES..=DropCapSpec::MAX_LINES).contains(&dc.lines),
            "clamped lines={}",
            dc.lines
        );
        assert_eq!(dc.distance_twips, 0);
        assert_eq!(dc.char_count, DropCapSpec::MAX_CHARS);
        dc.validate().expect("clamped drop cap validates");

        let ln = read_section_line_numbering(&res.package, None).expect("clamped line numbering");
        assert_eq!(ln.count_by, LineNumberingSpec::MIN_COUNT_BY);
        assert_eq!(ln.distance_twips, Some(0));
        ln.validate().expect("clamped line numbering validates");

        let hyph = read_hyphenation_settings(&res.package);
        assert!(hyph.auto_hyphenation);
        assert_eq!(hyph.min_leading_chars, HyphenationSettings::MAX_EDGE_CHARS);
        assert_eq!(hyph.min_trailing_chars, HyphenationSettings::MIN_EDGE_CHARS);
        assert_eq!(
            hyph.consecutive_hyphen_limit,
            HyphenationSettings::MAX_CONSECUTIVE_LIMIT
        );
        hyph.validate().expect("clamped hyphenation validates");

        let doc_xml = part_xml_str(&res.package, "word/document.xml");
        assert!(
            !doc_xml.contains("<w:background"),
            "invalid fo:background-color must not emit w:background: {doc_xml}"
        );
        assert_layout_succeeds(&res.package);
    }

    #[test]
    fn imports_whole_word_drop_cap_standalone_drop_cap_and_empty_drop_cap() {
        use rocx_contracts::{DropCapMode, DropCapSpec};
        use rocx_store::{read_drop_cap_spec, validate_package_invariants};

        let content = wrap_content(
            r#"
            <style:style style:name="PDropWord" style:family="paragraph">
                <style:paragraph-properties>
                    <style:drop-cap style:lines="4" style:length="word"/>
                </style:paragraph-properties>
            </style:style>
            <style:style style:name="PDropSingle" style:family="paragraph">
                <style:paragraph-properties>
                    <style:drop-cap style:lines="3" style:length="1"/>
                </style:paragraph-properties>
            </style:style>
            "#,
            r#"
            <text:p text:style-name="PDropWord">Word body follows</text:p>
            <text:p text:style-name="PDropSingle">X</text:p>
            <text:p text:style-name="PDropSingle"/>
            "#,
        );
        let odt = build_odt(&[OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        }]);

        let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import");
        validate_package_invariants(&res.package).expect("valid package");
        let body = res
            .package
            .main_part()
            .root
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .expect("body");
        let paras: Vec<_> = body
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .filter(|e| e.is_wml("p"))
            .collect();
        assert_eq!(paras.len(), 4);
        assert_eq!(
            read_drop_cap_spec(paras[0]),
            Some(DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 4,
                char_count: 4,
                ..DropCapSpec::default()
            })
        );
        assert!(read_drop_cap_spec(paras[1]).is_none());
        assert_eq!(
            read_drop_cap_spec(paras[2]),
            Some(DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 3,
                char_count: 1,
                ..DropCapSpec::default()
            })
        );
        assert!(read_drop_cap_spec(paras[3]).is_none());
    }

    #[test]
    fn imports_coalesced_rpr_skips_wrapper_start_value_and_dedups_blank_hf() {
        let styles = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-styles xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:fo="{ODF_FO_NS}">
                <office:styles>
                    <style:style style:name="PBold" style:family="paragraph">
                        <style:text-properties fo:font-weight="bold"/>
                    </style:style>
                    <text:list-style style:name="LNum">
                        <text:list-level-style-number text:level="1" style:num-format="1"/>
                        <text:list-level-style-number text:level="2" style:num-format="1"/>
                    </text:list-style>
                </office:styles>
                <office:automatic-styles>
                    <style:page-layout style:name="Mpm1"/>
                    <style:style style:name="TBoldCs" style:family="text">
                        <style:text-properties style:font-weight-complex="bold"/>
                    </style:style>
                </office:automatic-styles>
                <office:master-styles>
                    <style:master-page style:name="Standard" style:page-layout-name="Mpm1">
                        <style:footer><text:p>Ftr</text:p></style:footer>
                        <style:footer-first><text:p>Ftr</text:p></style:footer-first>
                    </style:master-page>
                    <style:master-page style:name="MP2" style:page-layout-name="Mpm1">
                        <style:footer><text:p></text:p></style:footer>
                    </style:master-page>
                </office:master-styles>
            </office:document-styles>"#
        )
        .into_bytes();
        let content = wrap_content(
            r#"<style:style style:name="PMP2" style:family="paragraph" style:master-page-name="MP2"/>"#,
            r#"
            <text:p text:style-name="PBold"><text:span text:style-name="TBoldCs">PartA </text:span>PartB</text:p>
            <text:list text:style-name="LNum">
                <text:list-item text:start-value="1">
                    <text:list>
                        <text:list-item text:start-value="3"><text:p>DeepItem</text:p></text:list-item>
                    </text:list>
                </text:list-item>
            </text:list>
            <text:p text:style-name="PMP2">Sec2</text:p>
            "#,
        );
        let odt = build_odt(&[
            OdtWriteEntry {
                path: "styles.xml",
                bytes: &styles,
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: &content,
                media_type: "text/xml",
            },
        ]);
        let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import");
        let doc = res.package.main_part();
        let digest = rocx_store::semantic_digest(&res.package);
        let main = digest
            .stories
            .iter()
            .find(|s| s.part_name == "word/document.xml")
            .expect("main story");
        assert_eq!(main.paragraphs[0].run_properties.len(), 1);
        assert_eq!(main.paragraphs[0].text, "PartA PartB");

        let num_raw = format!(
            "{:?}",
            res.package
                .parts()
                .get(&PartId::new("word/numbering.xml".to_owned()).unwrap())
                .expect("numbering")
                .root
        );
        assert!(
            !num_raw.contains(r#"ilvl="0""#) || num_raw.matches("lvlOverride").count() == 1,
            "wrapper level-0 start-value should not allocate lvlOverride: {num_raw}"
        );
        let footer_parts: Vec<_> = res
            .package
            .parts()
            .keys()
            .filter(|id| id.as_str().starts_with("word/footer"))
            .collect();
        assert_eq!(
            footer_parts.len(),
            2,
            "blank footer-first must reuse empty footer2: {footer_parts:?}"
        );
        let _ = doc;
    }

    #[test]
    fn imports_single_office_document_xml_and_skips_textbox_annotation_orphans() {
        let single = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:draw="{ODF_DRAW_NS}" xmlns:dc="{ODF_DC_NS}">
                <office:automatic-styles>
                    <style:page-layout style:name="Mpm1"/>
                </office:automatic-styles>
                <office:master-styles>
                    <style:master-page style:name="Standard" style:page-layout-name="Mpm1"/>
                </office:master-styles>
                <office:body>
                    <office:text>
                        <text:p><draw:frame><draw:text-box><text:p><office:annotation><dc:creator>Box</dc:creator><text:p>Skipped</text:p></office:annotation>BoxText</text:p></draw:text-box></draw:frame><text:bookmark text:name="My Mark"/>See <text:bookmark-ref text:ref-name="My Mark">1</text:bookmark-ref></text:p>
                    </office:text>
                </office:body>
            </office:document>"#
        )
        .into_bytes();
        let odt = build_odt(&[OdtWriteEntry {
            path: "content.xml",
            bytes: &single,
            media_type: "text/xml",
        }]);
        let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import single");
        assert!(list_comments(&res.package).is_empty());
        let doc_bytes = serialize_ooxml_part(res.package.main_part()).expect("serialize");
        let doc_raw = String::from_utf8(doc_bytes).expect("utf8");
        assert!(
            doc_raw.contains(r#"REF &quot;My Mark&quot;"#),
            "expected quoted bookmark ref with space: {doc_raw}"
        );
    }
}
