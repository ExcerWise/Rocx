//! Pure-Rust bounded EPUB 2/3 OCF (`.epub`) importer and EPUB 3 exporter.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use std::sync::Arc;

use rocx_contracts::{EngineError, ImportWarning, ImportWarningKind, PartId, ResourceLimits};
use rocx_layout::{MAX_IMAGE_BYTES, PackageMetadata};
use rocx_store::{
    OoxmlPackage, RawXmlElement, RawXmlNode, StoreError, WarningCollector, is_ole2_compound_binary,
    normalize_part_name, part_name_key, read_xml_bounded, read_zip_bounded,
    resolve_internal_target,
};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, System, ZipWriter};

use crate::html::{
    HtmlBlock, HtmlDocAst, HtmlExportBundle, HtmlExportChapter, HtmlInline, HtmlListDef, HtmlPara,
    HtmlParseBudget, HtmlResolvedImage, build_ooxml_zip_from_html_ast, escape_clean_xml,
    escape_clean_xml_attr, export_package_to_html_bundle, parse_xhtml_fragment_with_budget,
    shared_css_rules,
};
use crate::limits::{MAX_EPUB_BYTES, MAX_EPUB_CHAPTERS};
use crate::{
    CancellationToken, DocumentExporter, DocumentImporter, ExportArtifact, ExportContext,
    ExportOptions, FormatId, ImportOptions, ImportResult, IoError,
};

const EPUB_MIME: &str = "application/epub+zip";
const OPF_MEDIA_TYPE: &str = "application/oebps-package+xml";
const CONTAINER_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:container";
const OPF_NS: &str = "http://www.idpf.org/2007/opf";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";
const EPUB_OPS_NS: &str = "http://www.idpf.org/2007/ops";

const ZIP_LOCAL_HEADER_FIXED_LEN: usize = 30;
const MAX_SNIFF_EXTRA_LEN: usize = 1_024;
const MIMETYPE_NAME: &[u8] = b"mimetype";

/// Lossy EPUB 2/3 (`.epub`) OCF codec.
#[derive(Debug, Clone, Copy, Default)]
pub struct EpubCodec;

impl DocumentImporter for EpubCodec {
    fn format(&self) -> FormatId {
        FormatId::Epub
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_epub_to_package(bytes, opts)
    }
}

impl DocumentExporter for EpubCodec {
    fn format(&self) -> FormatId {
        FormatId::Epub
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        export_document_to_epub(ctx, opts)
    }
}

/// Returns `true` when `bytes` begins with an uncompressed ZIP entry-0 `mimetype` equal to
/// `"application/epub+zip"`.
#[must_use]
pub(crate) fn sniff_epub_zip_magic(bytes: &[u8]) -> bool {
    if bytes.len() < ZIP_LOCAL_HEADER_FIXED_LEN {
        return false;
    }
    if &bytes[0..4] != b"PK\x03\x04" {
        return false;
    }
    if bytes[8..10] != 0u16.to_le_bytes() {
        return false;
    }
    let Ok(mime_len) = u32::try_from(EPUB_MIME.len()) else {
        return false;
    };
    let expected_size = mime_len.to_le_bytes();
    if bytes[18..22] != expected_size || bytes[22..26] != expected_size {
        return false;
    }
    if bytes[26..28] != 8u16.to_le_bytes() {
        return false;
    }
    let extra_len = usize::from(u16::from_le_bytes([bytes[28], bytes[29]]));
    if extra_len > MAX_SNIFF_EXTRA_LEN {
        return false;
    }
    if bytes.get(30..38) != Some(MIMETYPE_NAME) {
        return false;
    }
    let Some(payload_start) = 38usize.checked_add(extra_len) else {
        return false;
    };
    let Some(payload_end) = payload_start.checked_add(EPUB_MIME.len()) else {
        return false;
    };
    bytes.get(payload_start..payload_end) == Some(EPUB_MIME.as_bytes())
}

/// Decodes bounded EPUB 2/3 OCF ZIP `bytes` into a validated canonical [`ImportResult`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], [`IoError::Engine`],
/// [`IoError::UnsupportedFormat`], [`IoError::Epub`], or [`IoError::Store`].
pub fn import_epub_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    if bytes.len() > MAX_EPUB_BYTES || bytes.len() > opts.limits.max_package_bytes {
        return Err(IoError::LimitExceeded(format!(
            "EPUB archive size {} bytes exceeds cap",
            bytes.len()
        )));
    }
    if is_ole2_compound_binary(bytes) {
        return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    }

    let zip = read_zip_bounded(bytes, &opts.limits).map_err(map_store_error)?;
    opts.cancel.check()?;
    if zip.total_uncompressed_bytes() > MAX_EPUB_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "EPUB uncompressed size {} bytes exceeds MAX_EPUB_BYTES {MAX_EPUB_BYTES}",
            zip.total_uncompressed_bytes()
        )));
    }

    validate_epub_mimetype(&zip)?;
    if zip.contains("META-INF/encryption.xml") {
        return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    }

    let opf_part = parse_container_opf_path(&zip, &opts.limits)?;
    let opf_entry = zip.get_by_part_id(&opf_part).ok_or_else(|| {
        IoError::Epub(format!(
            "EPUB missing OPF package document `{}`",
            opf_part.as_str()
        ))
    })?;
    let opf_doc = parse_opf_package(&opf_entry.bytes, &opf_part, &opts.limits)?;

    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let chapter_parts = select_spine_chapter_parts(&opf_doc)?;
    let merged = parse_and_merge_chapters(&zip, &chapter_parts, &opf_doc, opts, &mut warnings)?;
    opts.cancel.check()?;

    let ooxml_zip = build_ooxml_zip_from_html_ast(&merged)?;
    opts.cancel.check()?;

    let (package, pkg_warnings) =
        OoxmlPackage::from_bytes(&ooxml_zip, &opts.limits).map_err(map_store_error)?;
    for w in pkg_warnings {
        warnings.push(w);
    }

    Ok(ImportResult {
        package,
        format: FormatId::Epub,
        warnings: warnings.into_warnings(),
        lossy_source: true,
    })
}

/// Exports the canonical package in `ctx` into a deterministic EPUB 3 archive.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], or [`IoError::Epub`].
pub fn export_document_to_epub(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    opts.cancel.check()?;
    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let bundle = export_package_to_html_bundle(ctx.package, true, &opts.cancel, &mut warnings)?;

    let meta = PackageMetadata::from_package(ctx.package);
    let entries = build_epub3_archive_entries(&bundle, &meta)?;
    let bytes = write_ocf_epub_zip(&entries, &opts.limits, &opts.cancel)?;

    Ok(ExportArtifact {
        bytes,
        format: FormatId::Epub,
        warnings: warnings.into_warnings(),
        diagnostics: rocx_contracts::FidelityDiagnostics::new(),
        sidecar_media: Vec::new(),
    })
}

fn map_store_error(err: StoreError) -> IoError {
    match err {
        StoreError::Contract(EngineError::ResourceLimitExceeded(msg)) => {
            IoError::LimitExceeded(msg)
        }
        StoreError::Contract(contract) => IoError::Engine(contract),
        other => IoError::Store(other),
    }
}

// ---------------------------------------------------------------------------
// EPUB OCF Container & OPF Package Parsing
// ---------------------------------------------------------------------------

struct OpfManifestItem {
    part_id: PartId,
    is_nav: bool,
}

struct OpfSpineItem {
    idref: String,
    linear: bool,
}

struct ParsedOpf {
    title: Option<String>,
    author: Option<String>,
    lang: Option<String>,
    manifest: BTreeMap<String, OpfManifestItem>,
    spine: Vec<OpfSpineItem>,
}

fn validate_epub_mimetype(zip: &rocx_store::RawZipPackage) -> Result<(), IoError> {
    if let Some(entry) = zip.get("mimetype") {
        let s = std::str::from_utf8(&entry.bytes)
            .map_err(|_| IoError::Epub("EPUB `mimetype` entry is not valid UTF-8".to_owned()))?;
        let trimmed = s.trim();
        if trimmed != EPUB_MIME {
            return Err(IoError::UnsupportedFormat(format!(
                "expected EPUB mimetype `{EPUB_MIME}`, found `{trimmed}`"
            )));
        }
    }
    Ok(())
}

fn parse_container_opf_path(
    zip: &rocx_store::RawZipPackage,
    limits: &ResourceLimits,
) -> Result<PartId, IoError> {
    let entry = zip
        .get("META-INF/container.xml")
        .ok_or_else(|| IoError::Epub("EPUB archive missing `META-INF/container.xml`".to_owned()))?;
    let root = read_xml_bounded(&entry.bytes, limits).map_err(map_store_error)?;

    let mut fallback: Option<String> = None;
    let mut stack = vec![&root];
    while let Some(elem) = stack.pop() {
        if elem.local_name.as_ref() == "rootfile"
            && let Some(full_path) = xml_attr_any_ns(elem, "full-path")
        {
            let media_type = xml_attr_any_ns(elem, "media-type").map(str::trim);
            if media_type == Some(OPF_MEDIA_TYPE) {
                return resolve_epub_rel_path(None, full_path);
            }
            if fallback.is_none() {
                fallback = Some(full_path.to_owned());
            }
        }
        for child in elem.children.iter().rev() {
            if let RawXmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }

    let path = fallback.ok_or_else(|| {
        IoError::Epub("`META-INF/container.xml` missing `<rootfile full-path=...>`".to_owned())
    })?;
    resolve_epub_rel_path(None, &path)
}

fn parse_opf_package(
    bytes: &[u8],
    opf_part: &PartId,
    limits: &ResourceLimits,
) -> Result<ParsedOpf, IoError> {
    let root = read_xml_bounded(bytes, limits).map_err(map_store_error)?;
    let mut out = ParsedOpf {
        title: None,
        author: None,
        lang: None,
        manifest: BTreeMap::new(),
        spine: Vec::new(),
    };

    for child in &root.children {
        let RawXmlNode::Element(ce) = child else {
            continue;
        };
        match ce.local_name.as_ref() {
            "metadata" => extract_opf_metadata(ce, &mut out),
            "manifest" => extract_opf_manifest(ce, opf_part, &mut out)?,
            "spine" => extract_opf_spine(ce, &mut out)?,
            _ => {}
        }
    }
    Ok(out)
}

fn extract_opf_metadata(meta: &RawXmlElement, out: &mut ParsedOpf) {
    let mut stack = vec![meta];
    while let Some(elem) = stack.pop() {
        let name = elem.local_name.as_ref();
        if name == "title" && out.title.is_none() {
            let txt = collect_raw_xml_text(elem);
            if !txt.trim().is_empty() {
                out.title = Some(txt.trim().to_owned());
            }
        } else if name == "creator" && out.author.is_none() {
            let txt = collect_raw_xml_text(elem);
            if !txt.trim().is_empty() {
                out.author = Some(txt.trim().to_owned());
            }
        } else if name == "language" && out.lang.is_none() {
            let txt = collect_raw_xml_text(elem);
            if !txt.trim().is_empty() {
                out.lang = Some(txt.trim().to_owned());
            }
        }
        for child in elem.children.iter().rev() {
            if let RawXmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
}

fn extract_opf_manifest(
    manifest: &RawXmlElement,
    opf_part: &PartId,
    out: &mut ParsedOpf,
) -> Result<(), IoError> {
    for child in &manifest.children {
        let RawXmlNode::Element(ce) = child else {
            continue;
        };
        if ce.local_name.as_ref() != "item" {
            continue;
        }
        let Some(id) = xml_attr_any_ns(ce, "id")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let href = xml_attr_any_ns(ce, "href").unwrap_or("").trim();
        let part_id = resolve_epub_rel_path(Some(opf_part), href)?;
        let props = xml_attr_any_ns(ce, "properties").unwrap_or("");
        let is_nav = props.split_whitespace().any(|t| t == "nav");
        out.manifest
            .insert(id.to_owned(), OpfManifestItem { part_id, is_nav });
    }
    Ok(())
}

fn extract_opf_spine(spine: &RawXmlElement, out: &mut ParsedOpf) -> Result<(), IoError> {
    for child in &spine.children {
        let RawXmlNode::Element(ce) = child else {
            continue;
        };
        if ce.local_name.as_ref() != "itemref" {
            continue;
        }
        if out.spine.len() >= MAX_EPUB_CHAPTERS {
            return Err(IoError::LimitExceeded(format!(
                "EPUB spine chapter count exceeds MAX_EPUB_CHAPTERS {MAX_EPUB_CHAPTERS}"
            )));
        }
        let Some(idref) = xml_attr_any_ns(ce, "idref")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let linear =
            xml_attr_any_ns(ce, "linear").is_none_or(|v| !v.trim().eq_ignore_ascii_case("no"));
        out.spine.push(OpfSpineItem {
            idref: idref.to_owned(),
            linear,
        });
    }
    Ok(())
}

fn select_spine_chapter_parts(opf: &ParsedOpf) -> Result<Vec<PartId>, IoError> {
    let mut primary = Vec::new();
    let mut fallback = Vec::new();
    for itemref in &opf.spine {
        let item = opf.manifest.get(&itemref.idref).ok_or_else(|| {
            IoError::Epub(format!(
                "EPUB spine references unknown manifest idref `{}`",
                itemref.idref
            ))
        })?;
        fallback.push(item.part_id.clone());
        if itemref.linear && !item.is_nav {
            primary.push(item.part_id.clone());
        }
    }
    if primary.is_empty() {
        if fallback.is_empty() {
            return Err(IoError::Epub(
                "EPUB spine contains zero chapters".to_owned(),
            ));
        }
        return Ok(fallback);
    }
    Ok(primary)
}

fn resolve_epub_rel_path(base: Option<&PartId>, raw_href: &str) -> Result<PartId, IoError> {
    let cleaned = raw_href.split('#').next().unwrap_or(raw_href).trim();
    if cleaned.is_empty() || cleaned.starts_with('/') {
        return Err(IoError::Epub(format!(
            "invalid or absolute EPUB path `{raw_href}`"
        )));
    }
    let decoded = cleaned.replace("%20", " ");
    resolve_internal_target(base, &decoded)
        .map_err(|err| IoError::Epub(format!("invalid EPUB relative path `{raw_href}`: {err}")))
}

fn parse_and_merge_chapters(
    zip: &rocx_store::RawZipPackage,
    chapters: &[PartId],
    opf: &ParsedOpf,
    opts: &ImportOptions,
    warnings: &mut WarningCollector,
) -> Result<HtmlDocAst, IoError> {
    let mut merged = HtmlDocAst {
        title: opf.title.clone(),
        author: opf.author.clone(),
        lang: opf.lang.clone(),
        lists: Vec::new(),
        blocks: Vec::new(),
        footnotes: BTreeMap::new(),
    };
    let mut next_list_id = 1u32;
    let mut next_fn_id = 1i32;
    let mut budget = HtmlParseBudget::default();
    let mut zip_img_cache: BTreeMap<String, Option<HtmlResolvedImage>> = BTreeMap::new();

    for chapter_part in chapters {
        opts.cancel.check()?;
        let entry = zip.get_by_part_id(chapter_part).ok_or_else(|| {
            IoError::Epub(format!(
                "EPUB missing chapter entry `{}`",
                chapter_part.as_str()
            ))
        })?;

        let mut resolver = |src: &str| -> Result<Option<HtmlResolvedImage>, IoError> {
            Ok(resolve_zip_image(
                zip,
                chapter_part,
                src,
                &mut zip_img_cache,
            ))
        };
        let mut ch_ast = parse_xhtml_fragment_with_budget(
            &entry.bytes,
            &opts.limits,
            &mut budget,
            &opts.cancel,
            warnings,
            &mut resolver,
        )?;
        if merged.title.is_none() {
            merged.title = ch_ast.title.take();
        }
        if merged.author.is_none() {
            merged.author = ch_ast.author.take();
        }
        if merged.lang.is_none() {
            merged.lang = ch_ast.lang.take();
        }

        append_chapter_ast(&mut merged, ch_ast, &mut next_list_id, &mut next_fn_id);
    }
    if merged.blocks.is_empty() {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::Repair,
            part: Some("word/document.xml".to_owned()),
            message: "EPUB contained no readable content; created empty paragraph".to_owned(),
        });
    }
    Ok(merged)
}

fn resolve_zip_image(
    zip: &rocx_store::RawZipPackage,
    chapter_part: &PartId,
    src: &str,
    cache: &mut BTreeMap<String, Option<HtmlResolvedImage>>,
) -> Option<HtmlResolvedImage> {
    let part_id = resolve_epub_rel_path(Some(chapter_part), src).ok();
    let entry = part_id
        .as_ref()
        .and_then(|id| zip.get_by_part_id(id))
        .or_else(|| fallback_zip_image_lookup(zip, src))?;
    if let Some(cached) = cache.get(&entry.key) {
        return cached.clone();
    }
    let resolved = (entry.bytes.len() <= MAX_IMAGE_BYTES)
        .then(|| detect_image_type_by_magic(&entry.bytes))
        .flatten()
        .map(|(ext, mime)| {
            let digest: [u8; 32] = Sha256::digest(&entry.bytes).into();
            HtmlResolvedImage {
                ext,
                mime,
                bytes: Arc::from(entry.bytes.as_slice()),
                digest,
            }
        });
    cache.insert(entry.key.clone(), resolved.clone());
    resolved
}

fn fallback_zip_image_lookup<'a>(
    zip: &'a rocx_store::RawZipPackage,
    src: &str,
) -> Option<&'a rocx_store::RawZipEntry> {
    let cleaned = src.split('#').next().unwrap_or(src).trim();
    if cleaned.starts_with('/') || cleaned.contains("..") || cleaned.contains('\\') {
        return None;
    }
    let file_name = cleaned.rsplit('/').next()?;
    if file_name.is_empty() {
        return None;
    }
    for prefix in [
        "Pictures/",
        "Images/",
        "OEBPS/Images/",
        "OEBPS/Pictures/",
        "OEBPS/images/",
    ] {
        let candidate = format!("{prefix}{file_name}");
        if let Some(found) = zip.get(&candidate) {
            return Some(found);
        }
    }
    None
}

fn detect_image_type_by_magic(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(("png", "image/png"))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("jpeg", "image/jpeg"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(("gif", "image/gif"))
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("webp", "image/webp"))
    } else if bytes.starts_with(&[0xFF, 0x0A])
        || bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
    {
        Some(("jxl", "image/jxl"))
    } else {
        None
    }
}

fn append_chapter_ast(
    merged: &mut HtmlDocAst,
    mut ch: HtmlDocAst,
    next_list_id: &mut u32,
    next_fn_id: &mut i32,
) {
    let mut list_remap = BTreeMap::new();
    for def in ch.lists {
        let new_id = *next_list_id;
        *next_list_id = next_list_id.saturating_add(1);
        list_remap.insert(def.id, new_id);
        merged.lists.push(HtmlListDef {
            id: new_id,
            ordered: def.ordered,
            start: def.start,
        });
    }

    let mut fn_remap = BTreeMap::new();
    for old_id in ch.footnotes.keys().copied() {
        let new_id = *next_fn_id;
        *next_fn_id = next_fn_id.saturating_add(1);
        fn_remap.insert(old_id, new_id);
    }

    for block in &mut ch.blocks {
        remap_block_ids(block, &list_remap, &fn_remap);
    }
    for (old_id, mut paras) in ch.footnotes {
        if let Some(&new_id) = fn_remap.get(&old_id) {
            for p in &mut paras {
                remap_para_ids(p, &list_remap, &fn_remap);
            }
            merged.footnotes.insert(new_id, paras);
        }
    }

    if !merged.blocks.is_empty() && !ch.blocks.is_empty() {
        match ch.blocks.first_mut() {
            Some(HtmlBlock::Paragraph(p)) => p.style.page_break_before = true,
            Some(HtmlBlock::Table(_)) => {
                merged.blocks.push(HtmlBlock::Paragraph(HtmlPara {
                    inlines: vec![HtmlInline::Break { page: true }],
                    ..HtmlPara::default()
                }));
            }
            None => {}
        }
    }
    merged.blocks.extend(ch.blocks);
}

fn remap_block_ids(
    block: &mut HtmlBlock,
    list_remap: &BTreeMap<u32, u32>,
    fn_remap: &BTreeMap<i32, i32>,
) {
    match block {
        HtmlBlock::Paragraph(p) => remap_para_ids(p, list_remap, fn_remap),
        HtmlBlock::Table(rows) => {
            for row in rows {
                for cell in &mut row.cells {
                    for b in &mut cell.blocks {
                        remap_block_ids(b, list_remap, fn_remap);
                    }
                }
            }
        }
    }
}

fn remap_para_ids(
    para: &mut HtmlPara,
    list_remap: &BTreeMap<u32, u32>,
    fn_remap: &BTreeMap<i32, i32>,
) {
    if let Some(old_num) = para.style.num_id
        && let Some(&new_num) = list_remap.get(&old_num)
    {
        para.style.num_id = Some(new_num);
    }
    remap_inline_ids(&mut para.inlines, fn_remap);
}

fn remap_inline_ids(inlines: &mut [HtmlInline], fn_remap: &BTreeMap<i32, i32>) {
    for inline in inlines {
        match inline {
            HtmlInline::FootnoteRef { id } => {
                if let Some(&new_id) = fn_remap.get(id) {
                    *id = new_id;
                }
            }
            HtmlInline::Hyperlink {
                inlines: children, ..
            } => {
                remap_inline_ids(children, fn_remap);
            }
            _ => {}
        }
    }
}

fn xml_attr_any_ns<'a>(elem: &'a RawXmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

fn collect_raw_xml_text(elem: &RawXmlElement) -> String {
    let mut out = String::new();
    for child in &elem.children {
        match child {
            RawXmlNode::Text(t) => out.push_str(t),
            RawXmlNode::Element(ce) => out.push_str(&collect_raw_xml_text(ce)),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// EPUB 3 Deterministic Archive Builder
// ---------------------------------------------------------------------------

fn build_epub3_archive_entries(
    bundle: &HtmlExportBundle,
    meta: &PackageMetadata,
) -> Result<Vec<(String, Vec<u8>)>, IoError> {
    let lang = bundle
        .lang
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("en");
    let title = bundle
        .title
        .as_deref()
        .or(meta.title.as_deref())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Untitled Document");
    let author = bundle
        .author
        .as_deref()
        .or(meta.author.as_deref())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Unknown");
    let modified = normalize_epub_modified(meta.modified.as_deref());

    let mut entries = Vec::new();
    entries.push((
        "META-INF/container.xml".to_owned(),
        build_container_xml().into_bytes(),
    ));
    entries.push((
        "OEBPS/styles.css".to_owned(),
        shared_css_rules().as_bytes().to_vec(),
    ));

    let mut chapter_files = Vec::with_capacity(bundle.chapters.len());
    for (idx, ch) in bundle.chapters.iter().enumerate() {
        let filename = format!("chapter-{:04}.xhtml", idx + 1);
        let xhtml = render_epub_chapter_xhtml(ch, lang)?;
        entries.push((format!("OEBPS/{filename}"), xhtml.into_bytes()));
        chapter_files.push((format!("chapter-{:04}", idx + 1), filename, ch));
    }

    let nav_xhtml = render_epub_nav_xhtml(title, lang, &chapter_files)?;
    entries.push(("OEBPS/nav.xhtml".to_owned(), nav_xhtml.into_bytes()));

    for img in &bundle.images {
        entries.push((format!("OEBPS/images/{}", img.filename), img.bytes.clone()));
    }

    let pub_id = deterministic_epub_uuid(title, author, lang, &entries);
    let opf_xml = render_package_opf(
        title,
        author,
        lang,
        &pub_id,
        &modified,
        &chapter_files,
        &bundle.images,
    )?;
    entries.push(("OEBPS/package.opf".to_owned(), opf_xml.into_bytes()));
    Ok(entries)
}

fn build_container_xml() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<container version=\"1.0\" xmlns=\"{CONTAINER_NS}\">\n  <rootfiles>\n    <rootfile full-path=\"OEBPS/package.opf\" media-type=\"{OPF_MEDIA_TYPE}\"/>\n  </rootfiles>\n</container>\n"
    )
}

fn render_epub_chapter_xhtml(ch: &HtmlExportChapter, lang: &str) -> Result<String, IoError> {
    let esc_lang = escape_clean_xml_attr(lang)?;
    let esc_title = escape_clean_xml(&ch.title)?;
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"{XHTML_NS}\" xmlns:epub=\"{EPUB_OPS_NS}\" xml:lang=\"{esc_lang}\" lang=\"{esc_lang}\">\n<head>\n<meta charset=\"utf-8\"/>\n<title>{esc_title}</title>\n<link rel=\"stylesheet\" type=\"text/css\" href=\"styles.css\"/>\n</head>\n<body>\n{}{}\n</body>\n</html>\n",
        ch.body_xhtml, ch.footnotes_xhtml
    ))
}

fn render_epub_nav_xhtml(
    title: &str,
    lang: &str,
    chapters: &[(String, String, &HtmlExportChapter)],
) -> Result<String, IoError> {
    let esc_lang = escape_clean_xml_attr(lang)?;
    let esc_title = escape_clean_xml(title)?;
    let mut items = String::new();
    for (_, filename, ch) in chapters {
        if ch.headings.is_empty() {
            let esc_ct = escape_clean_xml(&ch.title)?;
            let _ = writeln!(items, "      <li><a href=\"{filename}\">{esc_ct}</a></li>");
        } else {
            for h in &ch.headings {
                let label = if h.text.is_empty() {
                    ch.title.as_str()
                } else {
                    h.text.as_str()
                };
                let esc_label = escape_clean_xml(label)?;
                let esc_id = escape_clean_xml_attr(&h.id)?;
                let _ = writeln!(
                    items,
                    "      <li><a href=\"{filename}#{esc_id}\">{esc_label}</a></li>",
                );
            }
        }
    }
    if items.is_empty() {
        items.push_str("      <li><a href=\"chapter-0001.xhtml\">Document</a></li>\n");
    }
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"{XHTML_NS}\" xmlns:epub=\"{EPUB_OPS_NS}\" xml:lang=\"{esc_lang}\" lang=\"{esc_lang}\">\n<head>\n<meta charset=\"utf-8\"/>\n<title>{esc_title}</title>\n<link rel=\"stylesheet\" type=\"text/css\" href=\"styles.css\"/>\n</head>\n<body>\n  <nav epub:type=\"toc\" id=\"toc\">\n    <h1>Table of Contents</h1>\n    <ol>\n{items}    </ol>\n  </nav>\n</body>\n</html>\n"
    ))
}

fn render_package_opf(
    title: &str,
    author: &str,
    lang: &str,
    pub_id: &str,
    modified: &str,
    chapters: &[(String, String, &HtmlExportChapter)],
    images: &[crate::html::HtmlExportImage],
) -> Result<String, IoError> {
    let esc_title = escape_clean_xml(title)?;
    let esc_author = escape_clean_xml(author)?;
    let esc_lang = escape_clean_xml(lang)?;
    let esc_id = escape_clean_xml(pub_id)?;
    let esc_mod = escape_clean_xml(modified)?;

    let mut manifest = String::from(
        "    <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n    <item id=\"css\" href=\"styles.css\" media-type=\"text/css\"/>\n",
    );
    let mut spine = String::new();
    for (id, filename, _) in chapters {
        let _ = writeln!(
            manifest,
            "    <item id=\"{id}\" href=\"{filename}\" media-type=\"application/xhtml+xml\"/>"
        );
        let _ = writeln!(spine, "    <itemref idref=\"{id}\"/>");
    }
    for (idx, img) in images.iter().enumerate() {
        let img_id = format!("img-{:04}", idx + 1);
        let _ = writeln!(
            manifest,
            "    <item id=\"{img_id}\" href=\"images/{}\" media-type=\"{}\"/>",
            img.filename, img.mime
        );
    }

    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<package xmlns=\"{OPF_NS}\" version=\"3.0\" unique-identifier=\"pub-id\">\n  <metadata xmlns:dc=\"{DC_NS}\">\n    <dc:identifier id=\"pub-id\">{esc_id}</dc:identifier>\n    <dc:title>{esc_title}</dc:title>\n    <dc:creator>{esc_author}</dc:creator>\n    <dc:language>{esc_lang}</dc:language>\n    <meta property=\"dcterms:modified\">{esc_mod}</meta>\n  </metadata>\n  <manifest>\n{manifest}  </manifest>\n  <spine>\n{spine}  </spine>\n</package>\n"
    ))
}

fn normalize_epub_modified(raw: Option<&str>) -> String {
    if let Some(s) = raw.map(str::trim)
        && s.len() >= 19
        && s.is_ascii()
        && let Some(prefix) = s.get(..19)
    {
        return format!("{prefix}Z");
    }
    "2026-01-01T00:00:00Z".to_owned()
}

fn deterministic_epub_uuid(
    title: &str,
    author: &str,
    lang: &str,
    entries: &[(String, Vec<u8>)],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(title.as_bytes());
    hasher.update(b"\0");
    hasher.update(author.as_bytes());
    hasher.update(b"\0");
    hasher.update(lang.as_bytes());
    for (path, bytes) in entries {
        hasher.update(path.as_bytes());
        hasher.update(bytes);
    }
    let d = hasher.finalize();
    format!(
        "urn:uuid:{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-4{:01x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        d[0],
        d[1],
        d[2],
        d[3],
        d[4],
        d[5],
        d[6] & 0x0F,
        d[7],
        (d[8] & 0x3F) | 0x80,
        d[9],
        d[10],
        d[11],
        d[12],
        d[13],
        d[14],
        d[15]
    )
}

fn write_ocf_epub_zip(
    entries: &[(String, Vec<u8>)],
    limits: &ResourceLimits,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, IoError> {
    cancel.check()?;
    let mut ordered: BTreeMap<String, (String, &[u8])> = BTreeMap::new();
    for (path, bytes) in entries {
        cancel.check()?;
        let part = normalize_part_name(path).map_err(map_store_error)?;
        let key = part_name_key(part.as_str());
        if key == "mimetype" {
            continue;
        }
        ordered.insert(key, (part.as_str().to_owned(), bytes.as_slice()));
    }

    let total_entries = ordered.len().saturating_add(1);
    if total_entries > limits.max_package_entries {
        return Err(IoError::LimitExceeded(format!(
            "EPUB entry count {total_entries} exceeds max_package_entries {}",
            limits.max_package_entries
        )));
    }

    let fixed_mtime = DateTime::from_date_and_time(1980, 1, 2, 12, 0, 0)
        .map_err(|e| IoError::Store(StoreError::Zip(e.to_string())))?;
    let stored_opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(fixed_mtime)
        .system(System::Dos)
        .unix_permissions(0o644)
        .large_file(false);
    let deflated_opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(fixed_mtime)
        .system(System::Dos)
        .unix_permissions(0o644)
        .large_file(false);

    let mut cursor = Cursor::new(Vec::new());
    let mut total_uncompressed = check_epub_entry_budget("mimetype", EPUB_MIME.len(), 0, limits)?;
    {
        let mut writer = ZipWriter::new(&mut cursor);
        writer
            .start_file("mimetype", stored_opts)
            .map_err(|e| IoError::Store(StoreError::Zip(e.to_string())))?;
        writer
            .write_all(EPUB_MIME.as_bytes())
            .map_err(|e| IoError::Store(StoreError::Io(e.to_string())))?;

        for (path, data) in ordered.values() {
            cancel.check()?;
            total_uncompressed =
                check_epub_entry_budget(path, data.len(), total_uncompressed, limits)?;
            writer
                .start_file(path, deflated_opts)
                .map_err(|e| IoError::Store(StoreError::Zip(e.to_string())))?;
            writer
                .write_all(data)
                .map_err(|e| IoError::Store(StoreError::Io(e.to_string())))?;
        }
        writer
            .finish()
            .map_err(|e| IoError::Store(StoreError::Zip(e.to_string())))?;
    }

    let out = cursor.into_inner();
    if out.len() > limits.max_package_bytes || out.len() > MAX_EPUB_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "EPUB output size {} bytes exceeds cap",
            out.len()
        )));
    }
    Ok(out)
}

fn check_epub_entry_budget(
    path: &str,
    len: usize,
    total_uncompressed: usize,
    limits: &ResourceLimits,
) -> Result<usize, IoError> {
    if len > limits.max_part_bytes {
        return Err(IoError::LimitExceeded(format!(
            "EPUB entry `{path}` size {len} exceeds max_part_bytes {}",
            limits.max_part_bytes
        )));
    }
    let next = total_uncompressed.saturating_add(len);
    if next > limits.max_package_bytes || next > MAX_EPUB_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "EPUB total uncompressed size {next} exceeds cap"
        )));
    }
    Ok(next)
}

#[cfg(test)]
mod tests;
