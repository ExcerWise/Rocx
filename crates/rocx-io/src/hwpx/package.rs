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
mod tests;
