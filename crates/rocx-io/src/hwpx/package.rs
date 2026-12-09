//! Hancom HWPX (KS X 6101 / OWPML) ZIP container packaging, magic-byte sniffing,
//! manifest/OPF spine resolution, and security limits.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};

use rocx_contracts::{EngineError, PartId, ResourceLimits};
use rocx_store::{
    RawXmlElement, RawXmlNode, RawZipPackage, StoreError, XmlNamespace, escape_xml_attr,
    is_ole2_compound_binary, normalize_part_name, part_name_key, read_xml_bounded,
    read_zip_bounded, resolve_internal_target,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, System, ZipWriter};

use crate::limits::{MAX_HWPX_BYTES, MAX_HWPX_SECTIONS};
use crate::{CancellationToken, IoError};

/// Hancom HWPX MIME type stored in ZIP entry 0 (`mimetype`).
pub const HWPX_MIME: &str = "application/hwp+zip";
/// HWPX `hp:` paragraph namespace URI.
pub const HWPX_HP_NS: &str = "http://www.hancom.co.kr/hwpml/2011/paragraph";
/// HWPX `hs:` section namespace URI.
pub const HWPX_HS_NS: &str = "http://www.hancom.co.kr/hwpml/2011/section";
/// HWPX `hh:` head namespace URI.
pub const HWPX_HH_NS: &str = "http://www.hancom.co.kr/hwpml/2011/head";
/// HWPX `hc:` core namespace URI.
pub const HWPX_HC_NS: &str = "http://www.hancom.co.kr/hwpml/2011/core";
/// HWPX `opf:` package manifest/spine namespace URI.
pub const HWPX_OPF_NS: &str = "http://www.idpf.org/2007/opf";
/// HWPX `manifest:` ODF manifest namespace URI.
pub const HWPX_ODF_MANIFEST_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";

const HWPX_OPF_NS_SLASH: &str = "http://www.idpf.org/2007/opf/";
const MAX_SNIFF_EXTRA_LEN: usize = 1_024;
const ZIP_LOCAL_HEADER_FIXED_LEN: usize = 30;
const MIMETYPE_NAME: &[u8] = b"mimetype";

/// Decoded raw entries, ordered section paths, and manifest media types from a bounded `.hwpx` archive.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HwpxRawArchive {
    /// Decompressed archive entries keyed by normalized archive path.
    pub entries: BTreeMap<String, Vec<u8>>,
    /// Ordered section XML paths resolved from `Contents/content.hpf` or `Contents/section*.xml`.
    pub section_paths: Vec<String>,
    /// Non-section, non-XML spine item paths skipped during section discovery (e.g., `Scripts/*.js`).
    pub skipped_spine_items: Vec<String>,
    /// Non-root `<manifest:file-entry>` media types keyed by normalized archive path.
    pub manifest_media_types: BTreeMap<String, String>,
}

/// Entry handed to [`write_hwpx_zip`] for deterministic HWPX packaging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HwpxWriteEntry<'a> {
    /// Relative HWPX archive path (for example `"Contents/header.xml"` or `"Contents/section0.xml"`).
    pub path: &'a str,
    /// Raw entry payload bytes.
    pub bytes: &'a [u8],
    /// Manifest media type (for example `"application/xml"` or `"image/png"`).
    pub media_type: &'a str,
}

pub(crate) fn map_store_error(err: StoreError) -> IoError {
    match err {
        StoreError::Contract(EngineError::ResourceLimitExceeded(msg)) => {
            IoError::LimitExceeded(msg)
        }
        StoreError::Contract(contract) => IoError::Engine(contract),
        other => IoError::Store(other),
    }
}

/// Returns `true` when `bytes` begins with an uncompressed ZIP entry-0 `mimetype` equal to
/// [`HWPX_MIME`].
///
/// Inspects only the bounded ZIP local header at offset `0` and never panics on truncated input.
#[must_use]
pub fn sniff_hwpx_zip_magic(bytes: &[u8]) -> bool {
    if bytes.len() < ZIP_LOCAL_HEADER_FIXED_LEN {
        return false;
    }
    if &bytes[0..4] != b"PK\x03\x04" {
        return false;
    }
    if bytes[8..10] != 0u16.to_le_bytes() {
        return false;
    }
    let Ok(mime_len) = u32::try_from(HWPX_MIME.len()) else {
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
    let Some(payload_end) = payload_start.checked_add(HWPX_MIME.len()) else {
        return false;
    };
    bytes.get(payload_start..payload_end) == Some(HWPX_MIME.as_bytes())
}

fn manifest_attr<'a>(elem: &'a RawXmlElement, local_name: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|attr| {
            attr.local_name.as_ref() == local_name
                && (attr.namespace.as_str() == HWPX_ODF_MANIFEST_NS
                    || attr.namespace == XmlNamespace::None)
        })
        .map(|attr| attr.value.as_ref())
}

fn handle_manifest_element(
    elem: &RawXmlElement,
    media_types: &mut BTreeMap<String, String>,
) -> Result<(), IoError> {
    if elem.local_name.as_ref() == "encryption-data" {
        return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    }

    let is_file_entry = elem.local_name.as_ref() == "file-entry"
        && (elem.namespace.as_str() == HWPX_ODF_MANIFEST_NS
            || elem.namespace == XmlNamespace::None);
    if !is_file_entry {
        return Ok(());
    }

    if let Some(full_path) = manifest_attr(elem, "full-path") {
        if full_path == "/" {
            let media_type = manifest_attr(elem, "media-type").map_or("", str::trim);
            if !media_type.is_empty() && media_type != HWPX_MIME {
                return Err(IoError::UnsupportedFormat(format!(
                    "expected HWPX root manifest media-type `{HWPX_MIME}`, found `{media_type}`"
                )));
            }
        } else if !full_path.ends_with('/') {
            let normalized = normalize_part_name(full_path).map_err(map_store_error)?;
            let media_type = manifest_attr(elem, "media-type").unwrap_or_default();
            media_types.insert(normalized.as_str().to_owned(), media_type.to_owned());
        }
    }
    Ok(())
}

fn parse_manifest_xml(
    manifest_bytes: &[u8],
    limits: &ResourceLimits,
) -> Result<BTreeMap<String, String>, IoError> {
    let root = read_xml_bounded(manifest_bytes, limits).map_err(map_store_error)?;
    let mut media_types = BTreeMap::new();
    let mut stack = vec![(&root, 0usize)];

    while let Some((elem, depth)) = stack.pop() {
        handle_manifest_element(elem, &mut media_types)?;
        if depth >= limits.max_xml_depth {
            continue;
        }
        for child in &elem.children {
            if let RawXmlNode::Element(ce) = child {
                stack.push((ce, depth + 1));
            }
        }
    }

    Ok(media_types)
}

fn validate_hwpx_mimetype(zip: &RawZipPackage) -> Result<(), IoError> {
    if let Some(mime_entry) = zip.get("mimetype") {
        let mime_str = std::str::from_utf8(&mime_entry.bytes).map_err(|_| {
            IoError::InvalidInput("HWPX `mimetype` entry is not valid UTF-8".to_owned())
        })?;
        let trimmed = mime_str.trim();
        if trimmed != HWPX_MIME {
            return Err(IoError::UnsupportedFormat(format!(
                "expected HWPX mimetype `{HWPX_MIME}`, found `{trimmed}`"
            )));
        }
    }
    Ok(())
}

fn is_opf_element(elem: &RawXmlElement, local_name: &str) -> bool {
    elem.local_name.as_ref() == local_name
        && (elem.namespace.as_str() == HWPX_OPF_NS
            || elem.namespace.as_str() == HWPX_OPF_NS_SLASH
            || elem.namespace == XmlNamespace::None)
}

fn opf_attr<'a>(elem: &'a RawXmlElement, local_name: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|attr| {
            attr.local_name.as_ref() == local_name
                && (attr.namespace == XmlNamespace::None
                    || attr.namespace.as_str() == HWPX_OPF_NS
                    || attr.namespace.as_str() == HWPX_OPF_NS_SLASH)
        })
        .map(|attr| attr.value.as_ref())
}

struct HpfManifestItem {
    href: String,
    media_type: String,
    is_embedded: bool,
}

fn is_manifest_item_embedded(elem: &RawXmlElement) -> bool {
    let raw = opf_attr(elem, "isEmbeded").or_else(|| opf_attr(elem, "isEmbedded"));
    !matches!(raw.map(str::trim), Some(val) if val == "0" || val.eq_ignore_ascii_case("false"))
}

fn extract_hpf_manifest(
    manifest_elem: &RawXmlElement,
    hpf_part: &PartId,
) -> Result<BTreeMap<String, HpfManifestItem>, IoError> {
    let mut items = BTreeMap::new();
    for child in &manifest_elem.children {
        let RawXmlNode::Element(ce) = child else {
            continue;
        };
        if !is_opf_element(ce, "item") {
            continue;
        }
        let Some(id) = opf_attr(ce, "id").map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let href = opf_attr(ce, "href").unwrap_or("").trim();
        let media_type = opf_attr(ce, "media-type").unwrap_or("").trim();
        let is_embedded = is_manifest_item_embedded(ce);
        if is_embedded && !href.is_empty() {
            let cleaned = href.split('#').next().unwrap_or(href).trim();
            if !cleaned.is_empty() {
                let _ =
                    resolve_internal_target(Some(hpf_part), cleaned).map_err(map_store_error)?;
            }
        }
        items.insert(
            id.to_owned(),
            HpfManifestItem {
                href: href.to_owned(),
                media_type: media_type.to_owned(),
                is_embedded,
            },
        );
    }
    Ok(items)
}

fn extract_hpf_spine_idrefs(spine_elem: &RawXmlElement) -> Vec<String> {
    let mut idrefs = Vec::new();
    for child in &spine_elem.children {
        let RawXmlNode::Element(ce) = child else {
            continue;
        };
        if !is_opf_element(ce, "itemref") {
            continue;
        }
        if let Some(idref) = opf_attr(ce, "idref")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            idrefs.push(idref.to_owned());
        }
    }
    idrefs
}

fn resolve_hpf_item_path(
    href: &str,
    hpf_part: &PartId,
    zip: &RawZipPackage,
) -> Result<String, IoError> {
    let cleaned = href.split('#').next().unwrap_or(href).trim();
    if cleaned.is_empty() {
        return Err(IoError::InvalidInput(
            "HWPX manifest item referenced by spine has empty `href`".to_owned(),
        ));
    }

    if let Ok(root_rel) = resolve_internal_target(None, cleaned)
        && let Some(entry) = zip.get_by_part_id(&root_rel)
    {
        return Ok(entry.part_id.as_str().to_owned());
    }

    let rel = resolve_internal_target(Some(hpf_part), cleaned).map_err(map_store_error)?;
    if let Some(entry) = zip.get_by_part_id(&rel) {
        return Ok(entry.part_id.as_str().to_owned());
    }

    Err(IoError::InvalidInput(format!(
        "HWPX spine references missing archive entry `{}`",
        rel.as_str()
    )))
}

fn is_xml_spine_item(path: &str, media_type: &str) -> bool {
    let essence = media_type.split(';').next().unwrap_or("").trim();
    if !essence.is_empty() {
        return essence.eq_ignore_ascii_case("application/xml")
            || essence.eq_ignore_ascii_case("text/xml")
            || essence.to_ascii_lowercase().ends_with("+xml");
    }
    path.to_ascii_lowercase().ends_with(".xml")
}

fn parse_hpf_sections(
    hpf_bytes: &[u8],
    zip: &RawZipPackage,
    limits: &ResourceLimits,
) -> Result<(Vec<String>, Vec<String>), IoError> {
    let root = read_xml_bounded(hpf_bytes, limits).map_err(map_store_error)?;
    let hpf_part = PartId::new("Contents/content.hpf")?;
    let mut manifest = BTreeMap::new();
    let mut spine_idrefs = Vec::new();

    for child in &root.children {
        let RawXmlNode::Element(ce) = child else {
            continue;
        };
        if is_opf_element(ce, "manifest") {
            manifest = extract_hpf_manifest(ce, &hpf_part)?;
        } else if is_opf_element(ce, "spine") {
            spine_idrefs = extract_hpf_spine_idrefs(ce);
        }
    }

    let mut sections = Vec::new();
    let mut skipped_spine_items = Vec::new();
    for idref in &spine_idrefs {
        let item = manifest.get(idref).ok_or_else(|| {
            IoError::InvalidInput(format!(
                "HWPX spine references unknown manifest idref `{idref}`"
            ))
        })?;
        if !item.is_embedded {
            return Err(IoError::InvalidInput(format!(
                "HWPX spine references non-embedded external item `{idref}`"
            )));
        }
        let path = resolve_hpf_item_path(&item.href, &hpf_part, zip)?;
        let key = part_name_key(&path);
        if key == "contents/header.xml" || key == "settings.xml" {
            continue;
        }
        if !is_xml_spine_item(&path, &item.media_type) {
            skipped_spine_items.push(path);
            continue;
        }
        if sections.len() >= MAX_HWPX_SECTIONS {
            return Err(IoError::LimitExceeded(format!(
                "HWPX section count exceeds MAX_HWPX_SECTIONS {MAX_HWPX_SECTIONS}"
            )));
        }
        sections.push(path);
    }

    Ok((sections, skipped_spine_items))
}

fn section_sort_key(key: &str) -> ((u8, u32), &str) {
    let numeric = key
        .strip_prefix("contents/section")
        .and_then(|s| s.strip_suffix(".xml"))
        .and_then(|digits| digits.parse::<u32>().ok())
        .map_or((1u8, 0u32), |n| (0u8, n));
    (numeric, key)
}

fn collect_fallback_section_paths(zip: &RawZipPackage) -> Result<Vec<String>, IoError> {
    let mut matched: Vec<(&str, String)> = zip
        .entries
        .iter()
        .filter(|entry| {
            entry.key.starts_with("contents/section")
                && entry.key.ends_with(".xml")
                && !entry.key["contents/".len()..].contains('/')
        })
        .map(|entry| (entry.key.as_str(), entry.part_id.as_str().to_owned()))
        .collect();

    matched.sort_by(|a, b| section_sort_key(a.0).cmp(&section_sort_key(b.0)));

    if matched.is_empty() {
        return Err(IoError::InvalidInput(
            "HWPX archive is missing required section XML entries".to_owned(),
        ));
    }
    if matched.len() > MAX_HWPX_SECTIONS {
        return Err(IoError::LimitExceeded(format!(
            "HWPX section count {} exceeds MAX_HWPX_SECTIONS {MAX_HWPX_SECTIONS}",
            matched.len()
        )));
    }
    Ok(matched.into_iter().map(|(_, path)| path).collect())
}

fn resolve_section_paths(
    zip: &RawZipPackage,
    limits: &ResourceLimits,
) -> Result<(Vec<String>, Vec<String>), IoError> {
    if let Some(hpf_entry) = zip.get("Contents/content.hpf") {
        let (spine_sections, skipped_spine_items) =
            parse_hpf_sections(&hpf_entry.bytes, zip, limits)?;
        if !spine_sections.is_empty() {
            return Ok((spine_sections, skipped_spine_items));
        }
        return Ok((collect_fallback_section_paths(zip)?, skipped_spine_items));
    }
    Ok((collect_fallback_section_paths(zip)?, Vec::new()))
}

fn is_hwp5_ole2_binary(bytes: &[u8]) -> bool {
    crate::doc::ole2_first_dir_has_stream(bytes, b"FileHeader")
        && !crate::doc::ole2_first_dir_has_stream(bytes, b"EncryptedPackage")
        && (crate::doc::ole2_first_dir_has_stream(bytes, b"DocInfo")
            || crate::doc::ole2_first_dir_has_stream(bytes, b"\x05HwpSummaryInformation"))
}

/// Reads and validates a bounded `.hwpx` ZIP archive into [`HwpxRawArchive`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::LimitExceeded`] when archive,
/// uncompressed bytes, or section count exceed limits, [`IoError::Engine`] with
/// `EncryptedDocumentUnsupported` for OLE2/ZIP-encrypted/manifest-encrypted archives,
/// [`IoError::UnsupportedFormat`] when `mimetype` identifies another format, or
/// [`IoError::InvalidInput`] / [`IoError::Store`] on invalid structure.
pub fn read_hwpx_zip_bounded(
    bytes: &[u8],
    limits: &ResourceLimits,
    cancel: &CancellationToken,
) -> Result<HwpxRawArchive, IoError> {
    cancel.check()?;

    if bytes.len() > MAX_HWPX_BYTES || bytes.len() > limits.max_package_bytes {
        return Err(IoError::LimitExceeded(format!(
            "HWPX archive size {} bytes exceeds cap",
            bytes.len()
        )));
    }

    if is_ole2_compound_binary(bytes) {
        if is_hwp5_ole2_binary(bytes) {
            return Err(IoError::UnsupportedFormat(
                "legacy binary HWP v5 format is not supported; save as HWPX (KS X 6101) to open in Rocx".to_owned(),
            ));
        }
        return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    }

    let zip = read_zip_bounded(bytes, limits).map_err(map_store_error)?;
    cancel.check()?;

    if zip.total_uncompressed_bytes() > MAX_HWPX_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "HWPX uncompressed size {} bytes exceeds MAX_HWPX_BYTES {MAX_HWPX_BYTES}",
            zip.total_uncompressed_bytes()
        )));
    }

    validate_hwpx_mimetype(&zip)?;

    let manifest_media_types = if let Some(manifest_entry) = zip.get("META-INF/manifest.xml") {
        parse_manifest_xml(&manifest_entry.bytes, limits)?
    } else {
        BTreeMap::new()
    };

    cancel.check()?;

    if !zip.contains("Contents/header.xml") {
        return Err(IoError::InvalidInput(
            "HWPX archive is missing required `Contents/header.xml` entry".to_owned(),
        ));
    }

    let (section_paths, skipped_spine_items) = resolve_section_paths(&zip, limits)?;

    let mut entries = BTreeMap::new();
    for entry in zip.entries {
        entries.insert(entry.part_id.as_str().to_owned(), entry.bytes);
    }

    Ok(HwpxRawArchive {
        entries,
        section_paths,
        skipped_spine_items,
        manifest_media_types,
    })
}

struct NormalizedWriteEntry<'a> {
    path: String,
    bytes: &'a [u8],
    media_type: &'a str,
}

fn build_manifest_xml(
    entries: &BTreeMap<String, NormalizedWriteEntry<'_>>,
) -> Result<Vec<u8>, IoError> {
    let mut xml = String::with_capacity(256 + entries.len() * 80);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        xml,
        "<manifest:manifest xmlns:manifest=\"{HWPX_ODF_MANIFEST_NS}\">"
    );
    let _ = writeln!(
        xml,
        " <manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"{HWPX_MIME}\"/>"
    );
    for entry in entries.values() {
        let escaped_path = escape_xml_attr(&entry.path).map_err(map_store_error)?;
        let escaped_mime = escape_xml_attr(entry.media_type).map_err(map_store_error)?;
        let _ = writeln!(
            xml,
            " <manifest:file-entry manifest:full-path=\"{escaped_path}\" manifest:media-type=\"{escaped_mime}\"/>"
        );
    }
    xml.push_str("</manifest:manifest>\n");
    Ok(xml.into_bytes())
}

fn check_entry_budget(
    path: &str,
    len: usize,
    total_uncompressed: usize,
    limits: &ResourceLimits,
) -> Result<usize, IoError> {
    if len > limits.max_part_bytes {
        return Err(IoError::LimitExceeded(format!(
            "HWPX entry `{path}` size {len} exceeds max_part_bytes {}",
            limits.max_part_bytes
        )));
    }
    let next_total = total_uncompressed.saturating_add(len);
    if next_total > limits.max_package_bytes || next_total > MAX_HWPX_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "HWPX total uncompressed size {next_total} exceeds cap"
        )));
    }
    Ok(next_total)
}

fn collect_hwpx_payloads<'a>(
    entries: &[HwpxWriteEntry<'a>],
    cancel: &CancellationToken,
) -> Result<BTreeMap<String, NormalizedWriteEntry<'a>>, IoError> {
    let mut payload_map: BTreeMap<String, NormalizedWriteEntry<'a>> = BTreeMap::new();
    for entry in entries {
        cancel.check()?;
        let part_id = normalize_part_name(entry.path).map_err(map_store_error)?;
        let key = part_name_key(part_id.as_str());
        if key == "mimetype" {
            if entry.bytes != HWPX_MIME.as_bytes() {
                return Err(IoError::InvalidInput(format!(
                    "HWPX `mimetype` entry must equal `{HWPX_MIME}`"
                )));
            }
            continue;
        }
        payload_map.insert(
            key,
            NormalizedWriteEntry {
                path: part_id.as_str().to_owned(),
                bytes: entry.bytes,
                media_type: entry.media_type,
            },
        );
    }
    Ok(payload_map)
}

/// Serializes an HWPX archive deterministically with `mimetype` stored uncompressed at entry `0`.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::LimitExceeded`] when entry count or
/// byte budgets are exceeded, [`IoError::InvalidInput`] for an invalid explicit `mimetype` entry,
/// or [`IoError::Store`] on invalid paths or ZIP write failure.
pub fn write_hwpx_zip(
    entries: &[HwpxWriteEntry<'_>],
    limits: &ResourceLimits,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, IoError> {
    cancel.check()?;

    let payload_map = collect_hwpx_payloads(entries, cancel)?;
    let generated_manifest = if payload_map.contains_key("meta-inf/manifest.xml") {
        None
    } else {
        Some(build_manifest_xml(&payload_map)?)
    };

    let total_entries = 1usize
        .saturating_add(payload_map.len())
        .saturating_add(usize::from(generated_manifest.is_some()));
    if total_entries > limits.max_package_entries {
        return Err(IoError::LimitExceeded(format!(
            "HWPX entry count {total_entries} exceeds max_package_entries {}",
            limits.max_package_entries
        )));
    }

    let mut ordered: BTreeMap<String, (String, &[u8])> = payload_map
        .iter()
        .map(|(k, e)| (k.clone(), (e.path.clone(), e.bytes)))
        .collect();
    if let Some(manifest_bytes) = generated_manifest.as_deref() {
        ordered.insert(
            "meta-inf/manifest.xml".to_owned(),
            ("META-INF/manifest.xml".to_owned(), manifest_bytes),
        );
    }

    let fixed_mtime = DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0)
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
    let mut total_uncompressed = check_entry_budget("mimetype", HWPX_MIME.len(), 0, limits)?;
    {
        let mut writer = ZipWriter::new(&mut cursor);
        writer
            .start_file("mimetype", stored_opts)
            .map_err(|e| IoError::Store(StoreError::Zip(e.to_string())))?;
        writer
            .write_all(HWPX_MIME.as_bytes())
            .map_err(|e| IoError::Store(StoreError::Io(e.to_string())))?;

        for (path, data) in ordered.values() {
            cancel.check()?;
            total_uncompressed = check_entry_budget(path, data.len(), total_uncompressed, limits)?;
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
    if out.len() > limits.max_package_bytes || out.len() > MAX_HWPX_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "HWPX output size {} bytes exceeds cap",
            out.len()
        )));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write as _};

    use rocx_contracts::{EngineError, ResourceLimits};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    use super::{
        HWPX_MIME, HWPX_ODF_MANIFEST_NS, HWPX_OPF_NS, HwpxWriteEntry, read_hwpx_zip_bounded,
        sniff_hwpx_zip_magic, write_hwpx_zip,
    };
    use crate::limits::MAX_HWPX_SECTIONS;
    use crate::{CancellationToken, IoError};

    fn minimal_entries<'a>() -> [HwpxWriteEntry<'a>; 2] {
        [
            HwpxWriteEntry {
                path: "Contents/section0.xml",
                bytes: b"<hs:sec/>",
                media_type: "application/xml",
            },
            HwpxWriteEntry {
                path: "Contents/header.xml",
                bytes: b"<hh:head/>",
                media_type: "application/xml",
            },
        ]
    }

    fn build_raw_zip(entries: &[(&str, &[u8], CompressionMethod)]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let mut opts = SimpleFileOptions::default().large_file(false);
            for (name, bytes, method) in entries {
                opts = opts.compression_method(*method);
                writer.start_file(*name, opts).expect("start_file");
                writer.write_all(bytes).expect("write_all");
            }
            writer.finish().expect("finish");
        }
        cursor.into_inner()
    }

    #[test]
    fn write_hwpx_zip_places_stored_mimetype_at_entry_zero_deterministically() {
        let limits = ResourceLimits::DEFAULT;
        let cancel = CancellationToken::new();

        let out_a = write_hwpx_zip(&minimal_entries(), &limits, &cancel).expect("write hwpx zip");
        let reversed = [minimal_entries()[1], minimal_entries()[0]];
        let out_b =
            write_hwpx_zip(&reversed, &limits, &cancel).expect("write hwpx zip deterministic");
        assert_eq!(out_a, out_b, "HWPX ZIP output must be deterministic");

        assert!(out_a.len() >= 38 + HWPX_MIME.len());
        assert_eq!(&out_a[0..4], b"PK\x03\x04");
        assert_eq!(u16::from_le_bytes([out_a[8], out_a[9]]), 0);
        assert_eq!(u16::from_le_bytes([out_a[26], out_a[27]]), 8);
        assert_eq!(
            u16::from_le_bytes([out_a[28], out_a[29]]),
            0,
            "entry 0 mimetype local header extra-field length must be 0"
        );
        assert_eq!(&out_a[30..38], b"mimetype");
        assert_eq!(&out_a[38..38 + HWPX_MIME.len()], HWPX_MIME.as_bytes());
        assert!(sniff_hwpx_zip_magic(&out_a));

        let archive = read_hwpx_zip_bounded(&out_a, &limits, &cancel).expect("read hwpx back");
        assert_eq!(
            archive.section_paths,
            vec!["Contents/section0.xml".to_owned()]
        );
        assert_eq!(
            archive
                .entries
                .get("Contents/header.xml")
                .map(Vec::as_slice),
            Some(b"<hh:head/>".as_slice())
        );
        assert_eq!(
            archive
                .manifest_media_types
                .get("Contents/section0.xml")
                .map(String::as_str),
            Some("application/xml")
        );
    }

    #[test]
    fn write_hwpx_zip_deduplicates_entries_and_validates_explicit_mimetype() {
        let limits = ResourceLimits::DEFAULT;
        let cancel = CancellationToken::new();

        let entries = [
            HwpxWriteEntry {
                path: "mimetype",
                bytes: HWPX_MIME.as_bytes(),
                media_type: HWPX_MIME,
            },
            HwpxWriteEntry {
                path: "Contents/header.xml",
                bytes: b"<hh:head/>",
                media_type: "application/xml",
            },
            HwpxWriteEntry {
                path: "/Contents/section0.xml",
                bytes: b"<hs:sec old=\"1\"/>",
                media_type: "application/xml",
            },
            HwpxWriteEntry {
                path: "Contents/section0.xml",
                bytes: b"<hs:sec new=\"1\"/>",
                media_type: "application/xml",
            },
        ];
        let out = write_hwpx_zip(&entries, &limits, &cancel).expect("deduplicated write");
        let parsed = read_hwpx_zip_bounded(&out, &limits, &cancel).expect("read back");
        assert_eq!(
            parsed
                .entries
                .get("Contents/section0.xml")
                .map(Vec::as_slice),
            Some(b"<hs:sec new=\"1\"/>".as_slice())
        );

        let bad_mime = [
            HwpxWriteEntry {
                path: "mimetype",
                bytes: b"application/vnd.oasis.opendocument.text",
                media_type: "text/plain",
            },
            HwpxWriteEntry {
                path: "Contents/header.xml",
                bytes: b"<hh:head/>",
                media_type: "application/xml",
            },
        ];
        assert!(matches!(
            write_hwpx_zip(&bad_mime, &limits, &cancel),
            Err(IoError::InvalidInput(_))
        ));
    }

    #[test]
    fn sniff_hwpx_zip_magic_handles_truncated_extra_deflated_and_non_hwpx() {
        assert!(!sniff_hwpx_zip_magic(&[]));
        assert!(!sniff_hwpx_zip_magic(b"PK\x03\x04"));
        assert!(!sniff_hwpx_zip_magic(&[0u8; 100]));

        let mime_len = u32::try_from(HWPX_MIME.len()).expect("mime len fits u32");
        let mut with_extra = Vec::new();
        with_extra.extend_from_slice(b"PK\x03\x04");
        with_extra.extend_from_slice(&[0u8; 4]);
        with_extra.extend_from_slice(&0u16.to_le_bytes());
        with_extra.extend_from_slice(&[0u8; 8]);
        with_extra.extend_from_slice(&mime_len.to_le_bytes());
        with_extra.extend_from_slice(&mime_len.to_le_bytes());
        with_extra.extend_from_slice(&8u16.to_le_bytes());
        with_extra.extend_from_slice(&4u16.to_le_bytes());
        with_extra.extend_from_slice(b"mimetype");
        with_extra.extend_from_slice(&[0u8; 4]);
        with_extra.extend_from_slice(HWPX_MIME.as_bytes());
        assert!(sniff_hwpx_zip_magic(&with_extra));

        let mut deflated = with_extra.clone();
        deflated[8..10].copy_from_slice(&8u16.to_le_bytes());
        assert!(!sniff_hwpx_zip_magic(&deflated));

        let mut huge_extra = with_extra.clone();
        huge_extra[28..30].copy_from_slice(&2000u16.to_le_bytes());
        assert!(!sniff_hwpx_zip_magic(&huge_extra));

        let odt_zip = build_raw_zip(&[(
            "mimetype",
            b"application/vnd.oasis.opendocument.text",
            CompressionMethod::Stored,
        )]);
        assert!(!sniff_hwpx_zip_magic(&odt_zip));

        let epub_zip = build_raw_zip(&[(
            "mimetype",
            b"application/epub+zip",
            CompressionMethod::Stored,
        )]);
        assert!(!sniff_hwpx_zip_magic(&epub_zip));
    }

    #[test]
    fn read_hwpx_resolves_opf_spine_order_and_numeric_fallback() {
        let limits = ResourceLimits::DEFAULT;
        let cancel = CancellationToken::new();

        // Spine explicitly orders section1 before section0 and includes header (which is skipped)
        let hpf = format!(
            "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\">\
             <opf:manifest>\
               <opf:item id=\"header\" href=\"header.xml\"/>\
               <opf:item id=\"sec0\" href=\"section0.xml\"/>\
               <opf:item id=\"sec1\" href=\"Contents/section1.xml\"/>\
             </opf:manifest>\
             <opf:spine>\
               <opf:itemref idref=\"header\"/>\
               <opf:itemref idref=\"sec1\"/>\
               <opf:itemref idref=\"sec0\"/>\
             </opf:spine>\
             </opf:package>"
        );
        let zip = build_raw_zip(&[
            ("mimetype", HWPX_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "Contents/header.xml",
                b"<hh:head/>",
                CompressionMethod::Deflated,
            ),
            (
                "Contents/section0.xml",
                b"<hs:sec id=\"0\"/>",
                CompressionMethod::Deflated,
            ),
            (
                "Contents/section1.xml",
                b"<hs:sec id=\"1\"/>",
                CompressionMethod::Deflated,
            ),
            (
                "Contents/content.hpf",
                hpf.as_bytes(),
                CompressionMethod::Deflated,
            ),
        ]);
        let archive = read_hwpx_zip_bounded(&zip, &limits, &cancel).expect("read spine archive");
        assert_eq!(
            archive.section_paths,
            vec![
                "Contents/section1.xml".to_owned(),
                "Contents/section0.xml".to_owned()
            ]
        );

        // Fallback without content.hpf sorts section2 before section10 numerically
        let fallback_zip = build_raw_zip(&[
            (
                "Contents/header.xml",
                b"<hh:head/>",
                CompressionMethod::Deflated,
            ),
            (
                "Contents/section10.xml",
                b"<hs:sec/>",
                CompressionMethod::Deflated,
            ),
            (
                "Contents/section2.xml",
                b"<hs:sec/>",
                CompressionMethod::Deflated,
            ),
            (
                "Contents/section0.xml",
                b"<hs:sec/>",
                CompressionMethod::Deflated,
            ),
        ]);
        let fallback =
            read_hwpx_zip_bounded(&fallback_zip, &limits, &cancel).expect("read fallback archive");
        assert_eq!(
            fallback.section_paths,
            vec![
                "Contents/section0.xml".to_owned(),
                "Contents/section2.xml".to_owned(),
                "Contents/section10.xml".to_owned(),
            ]
        );
    }

    #[test]
    fn read_hwpx_rejects_encrypted_traversal_missing_header_missing_section_and_zip_bomb() {
        let limits = ResourceLimits::DEFAULT;
        let cancel = CancellationToken::new();

        // OLE2 rejected as encrypted
        let ole2 = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00];
        assert!(
            read_hwpx_zip_bounded(&ole2, &limits, &cancel)
                .unwrap_err()
                .is_encrypted_document()
        );

        // Manifest <encryption-data> rejected
        let enc_manifest = format!(
            "<manifest:manifest xmlns:manifest=\"{HWPX_ODF_MANIFEST_NS}\">\
             <manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"{HWPX_MIME}\"/>\
             <manifest:file-entry manifest:full-path=\"Contents/section0.xml\" manifest:media-type=\"application/xml\">\
             <manifest:encryption-data manifest:checksum-type=\"SHA256\"/></manifest:file-entry></manifest:manifest>"
        );
        let enc_zip = build_raw_zip(&[
            ("mimetype", HWPX_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "Contents/header.xml",
                b"<hh:head/>",
                CompressionMethod::Deflated,
            ),
            (
                "Contents/section0.xml",
                b"<hs:sec/>",
                CompressionMethod::Deflated,
            ),
            (
                "META-INF/manifest.xml",
                enc_manifest.as_bytes(),
                CompressionMethod::Deflated,
            ),
        ]);
        assert_eq!(
            read_hwpx_zip_bounded(&enc_zip, &limits, &cancel).unwrap_err(),
            IoError::Engine(EngineError::EncryptedDocumentUnsupported)
        );

        // Path traversal in ZIP entry name rejected by read_zip_bounded
        let traversal_zip = build_raw_zip(&[
            ("mimetype", HWPX_MIME.as_bytes(), CompressionMethod::Stored),
            ("../evil.xml", b"<x/>", CompressionMethod::Deflated),
            (
                "Contents/header.xml",
                b"<hh:head/>",
                CompressionMethod::Deflated,
            ),
            (
                "Contents/section0.xml",
                b"<hs:sec/>",
                CompressionMethod::Deflated,
            ),
        ]);
        assert!(matches!(
            read_hwpx_zip_bounded(&traversal_zip, &limits, &cancel),
            Err(IoError::Store(_))
        ));

        // Path traversal in content.hpf href rejected
        let bad_hpf = format!(
            "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\">\
             <opf:manifest><opf:item id=\"sec0\" href=\"../../evil.xml\"/></opf:manifest>\
             <opf:spine><opf:itemref idref=\"sec0\"/></opf:spine></opf:package>"
        );
        let bad_hpf_zip = build_raw_zip(&[
            (
                "Contents/header.xml",
                b"<hh:head/>",
                CompressionMethod::Deflated,
            ),
            (
                "Contents/section0.xml",
                b"<hs:sec/>",
                CompressionMethod::Deflated,
            ),
            (
                "Contents/content.hpf",
                bad_hpf.as_bytes(),
                CompressionMethod::Deflated,
            ),
        ]);
        assert!(matches!(
            read_hwpx_zip_bounded(&bad_hpf_zip, &limits, &cancel),
            Err(IoError::Store(_))
        ));

        // Wrong mimetype rejected as UnsupportedFormat
        let wrong_mime_zip = build_raw_zip(&[
            (
                "mimetype",
                b"application/epub+zip",
                CompressionMethod::Stored,
            ),
            (
                "Contents/header.xml",
                b"<hh:head/>",
                CompressionMethod::Deflated,
            ),
            (
                "Contents/section0.xml",
                b"<hs:sec/>",
                CompressionMethod::Deflated,
            ),
        ]);
        assert!(matches!(
            read_hwpx_zip_bounded(&wrong_mime_zip, &limits, &cancel),
            Err(IoError::UnsupportedFormat(_))
        ));

        // Missing Contents/header.xml rejected
        let no_header_zip = build_raw_zip(&[(
            "Contents/section0.xml",
            b"<hs:sec/>",
            CompressionMethod::Deflated,
        )]);
        assert!(matches!(
            read_hwpx_zip_bounded(&no_header_zip, &limits, &cancel),
            Err(IoError::InvalidInput(_))
        ));

        // Missing sections rejected
        let no_section_zip = build_raw_zip(&[(
            "Contents/header.xml",
            b"<hh:head/>",
            CompressionMethod::Deflated,
        )]);
        assert!(matches!(
            read_hwpx_zip_bounded(&no_section_zip, &limits, &cancel),
            Err(IoError::InvalidInput(_))
        ));

        // Zip bomb / inflate ratio rejected
        let zeroes = vec![0u8; 5 * 1024 * 1024];
        let bomb_zip = build_raw_zip(&[
            ("mimetype", HWPX_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "Contents/header.xml",
                b"<hh:head/>",
                CompressionMethod::Deflated,
            ),
            (
                "Contents/section0.xml",
                &zeroes,
                CompressionMethod::Deflated,
            ),
        ]);
        let tight_limits = ResourceLimits {
            max_part_bytes: 1024 * 1024,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            read_hwpx_zip_bounded(&bomb_zip, &tight_limits, &cancel),
            Err(IoError::LimitExceeded(_))
        ));
    }

    #[test]
    fn enforces_cancellation_and_section_and_entry_limits() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            write_hwpx_zip(&minimal_entries(), &ResourceLimits::DEFAULT, &cancel).unwrap_err(),
            IoError::Cancelled
        );
        assert_eq!(
            read_hwpx_zip_bounded(b"PK\x03\x04", &ResourceLimits::DEFAULT, &cancel).unwrap_err(),
            IoError::Cancelled
        );

        let active = CancellationToken::new();
        let tiny_pkg = ResourceLimits {
            max_package_bytes: 16,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            write_hwpx_zip(&minimal_entries(), &tiny_pkg, &active),
            Err(IoError::LimitExceeded(_))
        ));
        let valid =
            write_hwpx_zip(&minimal_entries(), &ResourceLimits::DEFAULT, &active).expect("valid");
        assert!(matches!(
            read_hwpx_zip_bounded(&valid, &tiny_pkg, &active),
            Err(IoError::LimitExceeded(_))
        ));

        let few_entries = ResourceLimits {
            max_package_entries: 2,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            write_hwpx_zip(&minimal_entries(), &few_entries, &active),
            Err(IoError::LimitExceeded(_))
        ));

        // More than MAX_HWPX_SECTIONS rejected
        let mut many_sections: Vec<(String, Vec<u8>)> = Vec::with_capacity(MAX_HWPX_SECTIONS + 2);
        many_sections.push(("Contents/header.xml".to_owned(), b"<hh:head/>".to_vec()));
        for idx in 0..=MAX_HWPX_SECTIONS {
            many_sections.push((format!("Contents/section{idx}.xml"), b"<hs:sec/>".to_vec()));
        }
        let borrowed: Vec<(&str, &[u8], CompressionMethod)> = many_sections
            .iter()
            .map(|(p, b)| (p.as_str(), b.as_slice(), CompressionMethod::Deflated))
            .collect();
        let too_many_sec_zip = build_raw_zip(&borrowed);
        assert!(matches!(
            read_hwpx_zip_bounded(&too_many_sec_zip, &ResourceLimits::DEFAULT, &active),
            Err(IoError::LimitExceeded(_))
        ));
    }

    fn build_minimal_ole2_cfb(stream_names: &[&[u8]]) -> Vec<u8> {
        let mut buf = vec![0u8; 1024];
        buf[0..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        buf[0x1A..0x1C].copy_from_slice(&3u16.to_le_bytes()); // major version 3
        buf[0x1C..0x1E].copy_from_slice(&0xFFFEu16.to_le_bytes()); // byte order
        buf[0x1E..0x20].copy_from_slice(&9u16.to_le_bytes()); // 512-byte sectors
        buf[0x20..0x22].copy_from_slice(&6u16.to_le_bytes()); // 64-byte mini sectors
        buf[0x30..0x34].copy_from_slice(&0u32.to_le_bytes()); // first_dir_sector = 0 -> offset 512
        for (slot, name) in stream_names.iter().take(4).enumerate() {
            let entry = &mut buf[512 + slot * 128..512 + (slot + 1) * 128];
            for (i, &b) in name.iter().enumerate() {
                entry[i * 2] = b;
            }
            let name_bytes_len = u16::try_from(name.len() * 2 + 2).expect("name len fits u16");
            entry[64..66].copy_from_slice(&name_bytes_len.to_le_bytes());
            entry[66] = 2; // ENTRY_TYPE_STREAM
        }
        buf
    }

    #[test]
    fn skips_non_xml_spine_items_allows_unembedded_external_manifest_and_flags_hwp5() {
        let cancel = CancellationToken::new();
        let limits = ResourceLimits::DEFAULT;

        // 1. Spine referencing Scripts/headerScripts.js alongside Contents/section0.xml
        let hpf_with_scripts = format!(
            "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\">\
             <opf:manifest>\
             <opf:item id=\"header\" href=\"Contents/header.xml\" media-type=\"application/xml\"/>\
             <opf:item id=\"section0\" href=\"Contents/section0.xml\" media-type=\"application/xml\"/>\
             <opf:item id=\"headersc\" href=\"Scripts/headerScripts.js\" media-type=\"application/x-javascript ;charset=utf-16\"/>\
             <opf:item id=\"settings\" href=\"settings.xml\" media-type=\"application/xml\"/>\
             </opf:manifest>\
             <opf:spine>\
             <opf:itemref idref=\"header\"/>\
             <opf:itemref idref=\"section0\" linear=\"yes\"/>\
             <opf:itemref idref=\"headersc\"/>\
             <opf:itemref idref=\"settings\"/>\
             </opf:spine></opf:package>"
        );
        let scripts_zip = build_raw_zip(&[
            ("mimetype", HWPX_MIME.as_bytes(), CompressionMethod::Stored),
            ("Contents/header.xml", b"<hh:head/>", CompressionMethod::Deflated),
            ("Contents/section0.xml", b"<hs:sec/>", CompressionMethod::Deflated),
            ("Scripts/headerScripts.js", b"function init() {}", CompressionMethod::Deflated),
            ("settings.xml", b"<ha:HWPApplicationSetting/>", CompressionMethod::Deflated),
            ("Contents/content.hpf", hpf_with_scripts.as_bytes(), CompressionMethod::Deflated),
        ]);
        let parsed_scripts = read_hwpx_zip_bounded(&scripts_zip, &limits, &cancel)
            .expect("scripts in spine should be skipped cleanly");
        assert_eq!(parsed_scripts.section_paths, vec!["Contents/section0.xml"]);
        assert_eq!(
            parsed_scripts.skipped_spine_items,
            vec!["Scripts/headerScripts.js"]
        );

        // 2. Non-embedded (isEmbeded="0") Windows path in manifest allowed; embedded/spine forbidden
        let hpf_unembedded = format!(
            "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\">\
             <opf:manifest>\
             <opf:item id=\"image1\" href=\"C:\\Temp\\Hnc\\BinData\\EMB001.jpg\" media-type=\"image/jpg\" isEmbeded=\"0\"/>\
             <opf:item id=\"header\" href=\"Contents/header.xml\" media-type=\"application/xml\"/>\
             <opf:item id=\"section0\" href=\"Contents/section0.xml\" media-type=\"application/xml\"/>\
             </opf:manifest>\
             <opf:spine>\
             <opf:itemref idref=\"header\"/>\
             <opf:itemref idref=\"section0\"/>\
             </opf:spine></opf:package>"
        );
        let unembedded_zip = build_raw_zip(&[
            ("mimetype", HWPX_MIME.as_bytes(), CompressionMethod::Stored),
            ("Contents/header.xml", b"<hh:head/>", CompressionMethod::Deflated),
            ("Contents/section0.xml", b"<hs:sec/>", CompressionMethod::Deflated),
            ("Contents/content.hpf", hpf_unembedded.as_bytes(), CompressionMethod::Deflated),
        ]);
        let parsed_unembedded = read_hwpx_zip_bounded(&unembedded_zip, &limits, &cancel)
            .expect("isEmbeded=0 external manifest item must be ignored safely");
        assert_eq!(parsed_unembedded.section_paths, vec!["Contents/section0.xml"]);

        let hpf_unembedded_in_spine = format!(
            "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\">\
             <opf:manifest>\
             <opf:item id=\"ext\" href=\"C:\\Temp\\evil.xml\" media-type=\"application/xml\" isEmbeded=\"0\"/>\
             <opf:item id=\"header\" href=\"Contents/header.xml\" media-type=\"application/xml\"/>\
             </opf:manifest>\
             <opf:spine><opf:itemref idref=\"header\"/><opf:itemref idref=\"ext\"/></opf:spine></opf:package>"
        );
        let spine_ext_zip = build_raw_zip(&[
            ("Contents/header.xml", b"<hh:head/>", CompressionMethod::Deflated),
            ("Contents/section0.xml", b"<hs:sec/>", CompressionMethod::Deflated),
            ("Contents/content.hpf", hpf_unembedded_in_spine.as_bytes(), CompressionMethod::Deflated),
        ]);
        assert!(matches!(
            read_hwpx_zip_bounded(&spine_ext_zip, &limits, &cancel),
            Err(IoError::InvalidInput(_))
        ));

        let hpf_embedded_windows_path = format!(
            "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\">\
             <opf:manifest>\
             <opf:item id=\"evil\" href=\"C:\\Temp\\evil.jpg\" media-type=\"image/jpg\" isEmbeded=\"1\"/>\
             <opf:item id=\"sec0\" href=\"Contents/section0.xml\" media-type=\"application/xml\"/>\
             </opf:manifest>\
             <opf:spine><opf:itemref idref=\"sec0\"/></opf:spine></opf:package>"
        );
        let embedded_win_zip = build_raw_zip(&[
            ("Contents/header.xml", b"<hh:head/>", CompressionMethod::Deflated),
            ("Contents/section0.xml", b"<hs:sec/>", CompressionMethod::Deflated),
            ("Contents/content.hpf", hpf_embedded_windows_path.as_bytes(), CompressionMethod::Deflated),
        ]);
        assert!(matches!(
            read_hwpx_zip_bounded(&embedded_win_zip, &limits, &cancel),
            Err(IoError::Store(_))
        ));

        // 3. Legacy HWP v5 OLE2 vs encrypted/bare OLE2
        let hwp5_cfb = build_minimal_ole2_cfb(&[b"FileHeader", b"DocInfo"]);
        assert!(matches!(
            read_hwpx_zip_bounded(&hwp5_cfb, &limits, &cancel),
            Err(IoError::UnsupportedFormat(_))
        ));

        let encrypted_cfb = build_minimal_ole2_cfb(&[b"FileHeader", b"DocInfo", b"EncryptedPackage"]);
        assert_eq!(
            read_hwpx_zip_bounded(&encrypted_cfb, &limits, &cancel).unwrap_err(),
            IoError::Engine(EngineError::EncryptedDocumentUnsupported)
        );
    }
}
