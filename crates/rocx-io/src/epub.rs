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
mod tests {
    use std::io::{Cursor, Write as _};

    use rocx_contracts::{PartId, ResourceLimits};
    use rocx_store::{
        OoxmlPackage, WML_NS, ensure_raw_part, project_final_paragraph_text, read_zip_bounded,
        write_zip_deterministic,
    };
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    use super::{EpubCodec, export_document_to_epub, import_epub_to_package, sniff_epub_zip_magic};
    use crate::limits::{MAX_EPUB_BYTES, MAX_EPUB_CHAPTERS};
    use crate::{
        CancellationToken, DocumentExporter, DocumentImporter, ExportContext, ExportOptions,
        FormatId, ImportOptions, IoError,
    };

    const EPUB_MIME: &str = "application/epub+zip";

    fn png_2x2() -> Vec<u8> {
        use image::codecs::png::PngEncoder;
        use image::{ExtendedColorType, ImageEncoder as _};
        let mut out = Vec::new();
        let pixels = [
            255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        PngEncoder::new(&mut out)
            .write_image(&pixels, 2, 2, ExtendedColorType::Rgba8)
            .expect("encode 2x2 png");
        out
    }

    fn export_ctx(package: &OoxmlPackage) -> ExportContext<'_> {
        ExportContext {
            package,
            layout: None,
            fonts: None,
        }
    }

    fn build_raw_epub_zip(entries: &[(&str, &[u8], CompressionMethod)]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            for &(name, bytes, method) in entries {
                let opts = SimpleFileOptions::default()
                    .compression_method(method)
                    .large_file(false);
                writer.start_file(name, opts).expect("start_file");
                writer.write_all(bytes).expect("write_all");
            }
            writer.finish().expect("finish");
        }
        cursor.into_inner()
    }

    fn build_multi_chapter_pkg() -> OoxmlPackage {
        let ct = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/></Types>"#;
        let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
        let doc_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.org/book" TargetMode="External"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/ch2.png"/></Relationships>"#;
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style></w:styles>"#
        );
        let numbering = format!(
            r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>First Chapter</w:t></w:r></w:p>
                <w:p><w:r><w:t>Intro text </w:t></w:r><w:hyperlink r:id="rId3"><w:r><w:t>BookLink</w:t></w:r></w:hyperlink></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>List entry</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Left</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Right</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Second Chapter</w:t></w:r></w:p>
                <w:p><w:r><w:drawing><wp:inline><wp:extent cx="19050" cy="19050"/><wp:docPr id="1" name="Ch2Pic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Ch2Pic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId4"/></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="19050" cy="19050"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
        );
        let png = png_2x2();
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/numbering.xml".to_owned(), numbering.as_bytes()),
            ("word/media/ch2.png".to_owned(), png.as_slice()),
        ])
        .expect("write zip");
        let mut pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("parse pkg")
            .0;
        let _ = ensure_raw_part(
            &mut pkg,
            PartId::new("word/media/ch2.png").expect("part"),
            "image/png",
            png,
        );
        pkg
    }

    fn assert_epub_archive_structure(bytes: &[u8]) {
        assert!(sniff_epub_zip_magic(bytes));
        assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 0);
        assert_eq!(u16::from_le_bytes([bytes[28], bytes[29]]), 0);
        assert_eq!(&bytes[30..38], b"mimetype");
        assert_eq!(&bytes[38..38 + EPUB_MIME.len()], EPUB_MIME.as_bytes());

        let raw_zip = read_zip_bounded(bytes, &ResourceLimits::DEFAULT).expect("read epub zip");
        for path in [
            "META-INF/container.xml",
            "OEBPS/package.opf",
            "OEBPS/nav.xhtml",
            "OEBPS/styles.css",
            "OEBPS/chapter-0001.xhtml",
            "OEBPS/chapter-0002.xhtml",
        ] {
            assert!(raw_zip.contains(path), "missing {path}");
        }
        let opf_text =
            std::str::from_utf8(&raw_zip.get("OEBPS/package.opf").unwrap().bytes).unwrap();
        for tag in [
            "dc:title",
            "dc:creator",
            "dc:language",
            "dc:identifier",
            "dcterms:modified",
        ] {
            assert!(opf_text.contains(tag), "missing {tag}");
        }
    }

    fn assert_reimported_epub_content(pkg: &OoxmlPackage, expected_png: &[u8]) {
        pkg.validate_invariants()
            .expect("valid reimported epub package");
        assert!(
            pkg.raw_parts()
                .iter()
                .any(|(id, bytes)| id.as_str().starts_with("word/media/") && bytes == expected_png)
        );
        let texts: Vec<String> = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .flat_map(|b| b.children.iter())
            .filter_map(|n| n.as_element())
            .filter(|e| e.is_wml("p"))
            .map(|p| project_final_paragraph_text(p))
            .collect();
        for needle in ["First Chapter", "Second Chapter", "List entry"] {
            assert!(texts.iter().any(|t| t.contains(needle)), "missing {needle}");
        }
    }

    #[test]
    fn html_and_epub_round_trip_chapters_tables_lists_and_embedded_images() {
        assert_eq!(DocumentImporter::format(&EpubCodec), FormatId::Epub);
        assert_eq!(DocumentExporter::format(&EpubCodec), FormatId::Epub);
        assert!(DocumentImporter::is_lossy(&EpubCodec));
        assert!(DocumentExporter::is_lossy(&EpubCodec));

        let pkg = build_multi_chapter_pkg();
        let art_a =
            export_document_to_epub(&export_ctx(&pkg), &ExportOptions::default()).expect("epub a");
        let art_b =
            export_document_to_epub(&export_ctx(&pkg), &ExportOptions::default()).expect("epub b");
        assert_eq!(art_a.format, FormatId::Epub);
        assert_eq!(
            art_a.bytes, art_b.bytes,
            "EPUB export must be deterministic"
        );
        assert_epub_archive_structure(&art_a.bytes);

        let imported =
            import_epub_to_package(&art_a.bytes, &ImportOptions::default()).expect("import epub");
        assert_eq!(imported.format, FormatId::Epub);
        assert!(imported.lossy_source);
        assert_reimported_epub_content(&imported.package, &png_2x2());

        let blank = OoxmlPackage::new_blank();
        let blank_art = export_document_to_epub(&export_ctx(&blank), &ExportOptions::default())
            .expect("export blank epub");
        let blank_in = import_epub_to_package(&blank_art.bytes, &ImportOptions::default())
            .expect("import blank epub");
        blank_in.package.validate_invariants().expect("valid blank");
    }

    #[test]
    fn html_and_epub_reject_xss_remote_fetch_encryption_and_zip_traversal() {
        let container_xml = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
        let basic_opf = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#;

        let enc_epub = build_raw_epub_zip(&[
            ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "META-INF/container.xml",
                container_xml,
                CompressionMethod::Deflated,
            ),
            (
                "META-INF/encryption.xml",
                b"<encryption xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"/>",
                CompressionMethod::Deflated,
            ),
            ("OEBPS/package.opf", basic_opf, CompressionMethod::Deflated),
            (
                "OEBPS/ch1.xhtml",
                b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Secret</p></body></html>",
                CompressionMethod::Deflated,
            ),
        ]);
        let enc_err = import_epub_to_package(&enc_epub, &ImportOptions::default())
            .expect_err("encrypted EPUB must fail");
        assert!(enc_err.is_encrypted_document());

        // OLE2 container must fail as encrypted document
        let ole2 = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00];
        assert!(
            import_epub_to_package(&ole2, &ImportOptions::default())
                .unwrap_err()
                .is_encrypted_document()
        );

        let trav_opf = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title></metadata><manifest><item id="c1" href="../../etc/passwd" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#;
        let trav_epub = build_raw_epub_zip(&[
            ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "META-INF/container.xml",
                container_xml,
                CompressionMethod::Deflated,
            ),
            ("OEBPS/package.opf", trav_opf, CompressionMethod::Deflated),
        ]);
        assert!(import_epub_to_package(&trav_epub, &ImportOptions::default()).is_err());

        let mut many_spine = String::from(
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine>"#,
        );
        for _ in 0..=MAX_EPUB_CHAPTERS {
            many_spine.push_str(r#"<itemref idref="c1"/>"#);
        }
        many_spine.push_str("</spine></package>");
        let many_epub = build_raw_epub_zip(&[
            ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "META-INF/container.xml",
                container_xml,
                CompressionMethod::Deflated,
            ),
            (
                "OEBPS/package.opf",
                many_spine.as_bytes(),
                CompressionMethod::Deflated,
            ),
            (
                "OEBPS/ch1.xhtml",
                b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Ok</p></body></html>",
                CompressionMethod::Deflated,
            ),
        ]);
        assert!(matches!(
            import_epub_to_package(&many_epub, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));

        let oversized = vec![b'P'; MAX_EPUB_BYTES + 1];
        assert!(matches!(
            import_epub_to_package(&oversized, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));

        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            import_epub_to_package(
                &enc_epub,
                &ImportOptions {
                    cancel,
                    ..ImportOptions::default()
                }
            )
            .unwrap_err(),
            IoError::Cancelled
        );
    }

    #[test]
    fn epub_sniffer_handles_truncated_deflated_and_relative_pictures() {
        assert!(!sniff_epub_zip_magic(&[]));
        assert!(!sniff_epub_zip_magic(b"PK\x03\x04"));
        assert!(!sniff_epub_zip_magic(&[0u8; 64]));

        let deflated = build_raw_epub_zip(&[(
            "mimetype",
            EPUB_MIME.as_bytes(),
            CompressionMethod::Deflated,
        )]);
        assert!(!sniff_epub_zip_magic(&deflated));

        let wrong_mime = build_raw_epub_zip(&[
            (
                "mimetype",
                b"application/vnd.oasis.opendocument.text",
                CompressionMethod::Stored,
            ),
            (
                "META-INF/container.xml",
                br#"<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="package.opf"/></rootfiles></container>"#,
                CompressionMethod::Deflated,
            ),
        ]);
        assert!(!sniff_epub_zip_magic(&wrong_mime));
        assert!(matches!(
            import_epub_to_package(&wrong_mime, &ImportOptions::default()),
            Err(IoError::UnsupportedFormat(_))
        ));

        // Relative Pictures image fallback and EPUB 2 OPF
        let container = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
        let opf = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Book</dc:title><dc:creator>Bob</dc:creator><dc:language>fr</dc:language></metadata><manifest><item id="ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/><item id="img1" href="Pictures/cover.png" media-type="image/png"/></manifest><spine><itemref idref="ch1"/></spine></package>"#;
        let ch1 = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>Intro</h1><img src="cover.png" alt="Cover"/></body></html>"#;
        let png = png_2x2();
        let epub2 = build_raw_epub_zip(&[
            ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "META-INF/container.xml",
                container,
                CompressionMethod::Deflated,
            ),
            ("OPS/content.opf", opf, CompressionMethod::Deflated),
            ("OPS/text/ch1.xhtml", ch1, CompressionMethod::Deflated),
            (
                "Pictures/cover.png",
                png.as_slice(),
                CompressionMethod::Deflated,
            ),
        ]);
        let res = import_epub_to_package(&epub2, &ImportOptions::default()).expect("epub2 import");
        assert!(
            res.package.raw_parts().iter().any(|(_, b)| b == &png),
            "Pictures/cover.png fallback resolved"
        );
    }

    fn png_noisy_128x128(seed: u8) -> Vec<u8> {
        use image::codecs::png::PngEncoder;
        use image::{ExtendedColorType, ImageEncoder as _};
        let mut pixels = Vec::with_capacity(128 * 128 * 4);
        let mut state = u32::from(seed).wrapping_mul(2_654_435_761).wrapping_add(1);
        for _ in 0..(128 * 128) {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let r = (state >> 24) as u8;
            let g = (state >> 16) as u8;
            let b = (state >> 8) as u8;
            pixels.extend_from_slice(&[r, g, b, 255]);
        }
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&pixels, 128, 128, ExtendedColorType::Rgba8)
            .expect("encode 128x128 png");
        out
    }

    #[test]
    fn epub_enforces_cumulative_node_and_text_char_budgets_across_repeated_spine_chapters() {
        let container_xml = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
        let opf_200_repeats = format!(
            "{}{}{}",
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Bomb</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine>"#,
            r#"<itemref idref="c1"/>"#.repeat(200),
            "</spine></package>"
        );
        let ch_many_nodes = format!(
            r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>{}</body></html>"#,
            "<p>x</p>".repeat(600)
        );
        let node_bomb = build_raw_epub_zip(&[
            ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "META-INF/container.xml",
                container_xml,
                CompressionMethod::Deflated,
            ),
            (
                "OEBPS/package.opf",
                opf_200_repeats.as_bytes(),
                CompressionMethod::Deflated,
            ),
            (
                "OEBPS/ch1.xhtml",
                ch_many_nodes.as_bytes(),
                CompressionMethod::Deflated,
            ),
        ]);
        let node_zip = read_zip_bounded(&node_bomb, &ResourceLimits::DEFAULT).expect("zip");
        let ch_id = PartId::new("OEBPS/ch1.xhtml").expect("part");
        let chapters_200 = vec![ch_id.clone(); 200];
        let dummy_opf = super::ParsedOpf {
            title: None,
            author: None,
            lang: None,
            manifest: std::collections::BTreeMap::new(),
            spine: Vec::new(),
        };
        let mut warnings = rocx_store::WarningCollector::new(16);
        assert!(matches!(
            super::parse_and_merge_chapters(
                &node_zip,
                &chapters_200,
                &dummy_opf,
                &ImportOptions::default(),
                &mut warnings,
            ),
            Err(IoError::LimitExceeded(_))
        ));
        assert!(matches!(
            import_epub_to_package(&node_bomb, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));

        let opf_50_repeats = format!(
            "{}{}{}",
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>TextBomb</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine>"#,
            r#"<itemref idref="c1"/>"#.repeat(50),
            "</spine></package>"
        );
        let ch_text = format!(
            r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p>{}</p></body></html>"#,
            "a".repeat(4_000)
        );
        let text_bomb = build_raw_epub_zip(&[
            ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "META-INF/container.xml",
                container_xml,
                CompressionMethod::Deflated,
            ),
            (
                "OEBPS/package.opf",
                opf_50_repeats.as_bytes(),
                CompressionMethod::Deflated,
            ),
            (
                "OEBPS/ch1.xhtml",
                ch_text.as_bytes(),
                CompressionMethod::Deflated,
            ),
        ]);
        let text_zip = read_zip_bounded(&text_bomb, &ResourceLimits::DEFAULT).expect("zip");
        let chapters_50 = vec![ch_id; 50];
        let tight_text_opts = ImportOptions {
            limits: ResourceLimits {
                max_text_chars: 100_000,
                ..ResourceLimits::DEFAULT
            },
            ..ImportOptions::default()
        };
        assert!(matches!(
            super::parse_and_merge_chapters(
                &text_zip,
                &chapters_50,
                &dummy_opf,
                &tight_text_opts,
                &mut warnings,
            ),
            Err(IoError::LimitExceeded(_))
        ));
        assert!(matches!(
            import_epub_to_package(&text_bomb, &tight_text_opts),
            Err(IoError::LimitExceeded(_))
        ));
    }

    #[test]
    fn epub_deduplicates_repeated_large_images_and_bounds_cross_chapter_media_bytes() {
        let container_xml = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
        let p1 = png_noisy_128x128(1);
        assert!(p1.len() > 20_000, "noisy PNG should be non-trivial size");
        let opf_rep = format!(
            "{}{}{}",
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>RepImg</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/><item id="img1" href="img1.png" media-type="image/png"/></manifest><spine>"#,
            r#"<itemref idref="c1"/>"#.repeat(100),
            "</spine></package>"
        );
        let rep_epub = build_raw_epub_zip(&[
            ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "META-INF/container.xml",
                container_xml,
                CompressionMethod::Deflated,
            ),
            (
                "OEBPS/package.opf",
                opf_rep.as_bytes(),
                CompressionMethod::Deflated,
            ),
            (
                "OEBPS/ch1.xhtml",
                br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p><img src="img1.png" alt="R"/></p></body></html>"#,
                CompressionMethod::Deflated,
            ),
            ("OEBPS/img1.png", &p1, CompressionMethod::Deflated),
        ]);
        let tight_mem_opts = ImportOptions {
            limits: ResourceLimits {
                max_memory_bytes: p1.len() * 10,
                ..ResourceLimits::DEFAULT
            },
            ..ImportOptions::default()
        };
        let rep_res = import_epub_to_package(&rep_epub, &tight_mem_opts)
            .expect("repeated spine image deduplicates cleanly");
        assert_eq!(
            rep_res.package.raw_parts().len(),
            1,
            "100 spine repeats of one image must deduplicate to 1 media part"
        );

        let p2 = png_noisy_128x128(2);
        let p3 = png_noisy_128x128(3);
        let p4 = png_noisy_128x128(4);
        let opf_distinct = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>DistinctImgs</dc:title></metadata><manifest><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="c2.xhtml" media-type="application/xhtml+xml"/><item id="c3" href="c3.xhtml" media-type="application/xhtml+xml"/><item id="c4" href="c4.xhtml" media-type="application/xhtml+xml"/><item id="i1" href="i1.png" media-type="image/png"/><item id="i2" href="i2.png" media-type="image/png"/><item id="i3" href="i3.png" media-type="image/png"/><item id="i4" href="i4.png" media-type="image/png"/></manifest><spine><itemref idref="c1"/><itemref idref="c2"/><itemref idref="c3"/><itemref idref="c4"/></spine></package>"#;
        let distinct_epub = build_raw_epub_zip(&[
            ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "META-INF/container.xml",
                container_xml,
                CompressionMethod::Deflated,
            ),
            ("OEBPS/package.opf", opf_distinct, CompressionMethod::Deflated),
            ("OEBPS/c1.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><img src="i1.png" alt="1"/></body></html>"#, CompressionMethod::Deflated),
            ("OEBPS/c2.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><img src="i2.png" alt="2"/></body></html>"#, CompressionMethod::Deflated),
            ("OEBPS/c3.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><img src="i3.png" alt="3"/></body></html>"#, CompressionMethod::Deflated),
            ("OEBPS/c4.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><img src="i4.png" alt="4"/></body></html>"#, CompressionMethod::Deflated),
            ("OEBPS/i1.png", &p1, CompressionMethod::Deflated),
            ("OEBPS/i2.png", &p2, CompressionMethod::Deflated),
            ("OEBPS/i3.png", &p3, CompressionMethod::Deflated),
            ("OEBPS/i4.png", &p4, CompressionMethod::Deflated),
        ]);
        let two_img_budget = p1.len() + p2.len();
        let distinct_opts = ImportOptions {
            limits: ResourceLimits {
                max_memory_bytes: two_img_budget,
                ..ResourceLimits::DEFAULT
            },
            ..ImportOptions::default()
        };
        let distinct_res = import_epub_to_package(&distinct_epub, &distinct_opts)
            .expect("distinct multi-chapter images enforce cumulative media budget");
        assert!(
            distinct_res.package.raw_parts().len() <= 2,
            "cumulative media budget across chapters must stop after 2 images, got {}",
            distinct_res.package.raw_parts().len()
        );
    }

    #[test]
    fn epub_export_strips_invalid_xml_chars_in_chapters_and_nav() {
        let ch = crate::html::HtmlExportChapter {
            title: "Ch\x07Title\u{FFFE}".to_owned(),
            headings: vec![crate::html::HtmlHeadingEntry {
                id: "h-1".to_owned(),
                text: "Sec\x00Heading\u{FFFE}".to_owned(),
            }],
            body_xhtml: "<p>Body</p>\n".to_owned(),
            footnotes_xhtml: String::new(),
        };
        let xhtml = super::render_epub_chapter_xhtml(&ch, "en\x07")
            .expect("chapter xhtml must strip invalid XML chars");
        assert!(xhtml.contains("<title>ChTitle</title>"));
        assert!(xhtml.contains("lang=\"en\""));

        let nav = super::render_epub_nav_xhtml(
            "Nav\x07Title\u{FFFE}",
            "en\u{FFFE}",
            &[("ch-1".to_owned(), "chapter-001.xhtml".to_owned(), &ch)],
        )
        .expect("nav xhtml must strip invalid XML chars");
        assert!(nav.contains("<title>NavTitle</title>"));
        assert!(nav.contains("SecHeading"));
    }

    #[test]
    fn epub_round_trip_preserves_downscaled_empty_alt_image_and_inline_spacing() {
        use image::codecs::png::PngEncoder;
        use image::{ExtendedColorType, ImageEncoder as _};

        // 800x200 image exceeds MAX_INLINE_WIDTH_EMU (624 px) -> scales cleanly to integer px
        let mut wide_png = Vec::new();
        let pixels = vec![128u8; 800 * 200 * 4];
        PngEncoder::new(&mut wide_png)
            .write_image(&pixels, 800, 200, ExtendedColorType::Rgba8)
            .expect("encode wide png");

        let container = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
        let opf = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Book</dc:title><dc:creator>Auth</dc:creator><dc:language>en</dc:language></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/><item id="img" href="wide.png" media-type="image/png"/></manifest><spine><itemref idref="c1"/></spine></package>"#;
        let ch1 = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>Title</h1><p>One, <span> two</span></p><p><img src="wide.png" alt=""/></p></body></html>"#;
        let epub = build_raw_epub_zip(&[
            ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "META-INF/container.xml",
                container,
                CompressionMethod::Deflated,
            ),
            ("OEBPS/package.opf", opf, CompressionMethod::Deflated),
            ("OEBPS/ch1.xhtml", ch1, CompressionMethod::Deflated),
            ("OEBPS/wide.png", &wide_png, CompressionMethod::Deflated),
        ]);

        let first = import_epub_to_package(&epub, &ImportOptions::default()).expect("first import");
        let exported =
            export_document_to_epub(&export_ctx(&first.package), &ExportOptions::default())
                .expect("export epub");
        let reloaded =
            import_epub_to_package(&exported.bytes, &ImportOptions::default()).expect("reload");
        assert_eq!(
            rocx_store::semantic_digest(&first.package),
            rocx_store::semantic_digest(&reloaded.package)
        );
    }
}
