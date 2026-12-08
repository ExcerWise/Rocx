//! ODF 1.2/1.3 ZIP container packaging, magic-byte sniffing, manifest parsing, and security limits.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};

use rocx_contracts::{EngineError, ResourceLimits};
use rocx_store::{
    RawXmlElement, RawXmlNode, StoreError, XmlNamespace, escape_xml_attr, is_ole2_compound_binary,
    normalize_part_name, part_name_key, read_xml_bounded, read_zip_bounded,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, System, ZipWriter};

use crate::limits::MAX_ODT_BYTES;
use crate::{CancellationToken, IoError};

/// OASIS OpenDocument Text MIME type stored in ZIP entry 0 (`mimetype`).
pub const ODT_MIME: &str = "application/vnd.oasis.opendocument.text";
/// ODF `office:` namespace URI.
pub const ODF_OFFICE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
/// ODF `style:` namespace URI.
pub const ODF_STYLE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
/// ODF `text:` namespace URI.
pub const ODF_TEXT_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
/// ODF `table:` namespace URI.
pub const ODF_TABLE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
/// ODF `draw:` namespace URI.
pub const ODF_DRAW_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
/// ODF XSL-FO compatible `fo:` namespace URI (ODF 1.2 §19.1; the URI contains `opendocument:xmlns`).
pub const ODF_FO_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
/// ODF `xlink:` namespace URI.
pub const ODF_XLINK_NS: &str = "http://www.w3.org/1999/xlink";
/// Dublin Core `dc:` namespace URI.
pub const ODF_DC_NS: &str = "http://purl.org/dc/elements/1.1/";
/// ODF `meta:` namespace URI.
pub const ODF_META_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:meta:1.0";
/// ODF SVG compatible `svg:` namespace URI.
pub const ODF_SVG_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";
/// LibreOffice `loext:` extension namespace URI.
pub const ODF_LOEXT_NS: &str =
    "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";
/// ODF `manifest:` namespace URI.
pub const ODF_MANIFEST_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";
/// ODF `number:` data style namespace URI.
pub const ODF_NUMBER_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0";
/// ODF `script:` namespace URI.
pub const ODF_SCRIPT_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:script:1.0";

const MAX_SNIFF_EXTRA_LEN: usize = 1024;
const ZIP_LOCAL_HEADER_FIXED_LEN: usize = 30;
const MIMETYPE_NAME: &[u8] = b"mimetype";

/// Decoded raw entries and manifest media types extracted from a bounded `.odt` archive.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OdtRawArchive {
    /// Decompressed archive entries keyed by normalized archive path.
    pub entries: BTreeMap<String, Vec<u8>>,
    /// Non-root `<manifest:file-entry>` media types keyed by normalized archive path.
    pub manifest_media_types: BTreeMap<String, String>,
}

/// Entry handed to [`write_odt_zip`] for deterministic ODT packaging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OdtWriteEntry<'a> {
    /// Relative ODF archive path (for example `"content.xml"` or `"Pictures/img1.png"`).
    pub path: &'a str,
    /// Raw entry payload bytes.
    pub bytes: &'a [u8],
    /// ODF manifest media type (for example `"text/xml"` or `"image/png"`).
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

/// Returns `true` when `bytes` begins with an uncompressed ZIP entry-0 `mimetype` equal to [`ODT_MIME`].
///
/// Inspects only the bounded ZIP local header at offset `0` and never panics on truncated input.
#[must_use]
pub fn sniff_odt_zip_magic(bytes: &[u8]) -> bool {
    if bytes.len() < ZIP_LOCAL_HEADER_FIXED_LEN {
        return false;
    }
    if &bytes[0..4] != b"PK\x03\x04" {
        return false;
    }
    if bytes[8..10] != 0u16.to_le_bytes() {
        return false;
    }
    let Ok(mime_len) = u32::try_from(ODT_MIME.len()) else {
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
    let Some(payload_end) = payload_start.checked_add(ODT_MIME.len()) else {
        return false;
    };
    bytes.get(payload_start..payload_end) == Some(ODT_MIME.as_bytes())
}

fn manifest_attr<'a>(elem: &'a RawXmlElement, local_name: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|attr| {
            attr.local_name.as_ref() == local_name
                && (attr.namespace.as_str() == ODF_MANIFEST_NS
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
        && (elem.namespace.as_str() == ODF_MANIFEST_NS || elem.namespace == XmlNamespace::None);
    if !is_file_entry {
        return Ok(());
    }

    if let Some(full_path) = manifest_attr(elem, "full-path") {
        if full_path == "/" {
            let media_type = manifest_attr(elem, "media-type").map_or("", str::trim);
            if !media_type.is_empty() && media_type != ODT_MIME {
                return Err(IoError::UnsupportedFormat(format!(
                    "expected ODT root manifest media-type `{ODT_MIME}`, found `{media_type}`"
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

/// Reads and validates a bounded `.odt` ZIP archive into [`OdtRawArchive`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::LimitExceeded`] when archive or
/// uncompressed bytes exceed limits, [`IoError::Engine`] with `EncryptedDocumentUnsupported` for
/// OLE2/ZIP-encrypted/manifest-encrypted archives, [`IoError::UnsupportedFormat`] when `mimetype`
/// identifies a non-text ODF type, or [`IoError::InvalidInput`] / [`IoError::Store`] on invalid structure.
pub fn read_odt_package(
    bytes: &[u8],
    limits: &ResourceLimits,
    cancel: &CancellationToken,
) -> Result<OdtRawArchive, IoError> {
    cancel.check()?;

    if bytes.len() > MAX_ODT_BYTES || bytes.len() > limits.max_package_bytes {
        return Err(IoError::LimitExceeded(format!(
            "ODT archive size {} bytes exceeds cap",
            bytes.len()
        )));
    }

    if is_ole2_compound_binary(bytes) {
        return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    }

    let zip = read_zip_bounded(bytes, limits).map_err(map_store_error)?;
    cancel.check()?;

    if zip.total_uncompressed_bytes() > MAX_ODT_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "ODT uncompressed size {} bytes exceeds MAX_ODT_BYTES {}",
            zip.total_uncompressed_bytes(),
            MAX_ODT_BYTES
        )));
    }

    if let Some(mime_entry) = zip.get("mimetype") {
        let mime_str = std::str::from_utf8(&mime_entry.bytes).map_err(|_| {
            IoError::InvalidInput("ODT `mimetype` entry is not valid UTF-8".to_owned())
        })?;
        let trimmed = mime_str.trim();
        if trimmed != ODT_MIME {
            return Err(IoError::UnsupportedFormat(format!(
                "expected ODT mimetype `{ODT_MIME}`, found `{trimmed}`"
            )));
        }
    }

    let manifest_media_types = if let Some(manifest_entry) = zip.get("META-INF/manifest.xml") {
        parse_manifest_xml(&manifest_entry.bytes, limits)?
    } else {
        BTreeMap::new()
    };

    cancel.check()?;

    if !zip.contains("content.xml") {
        return Err(IoError::InvalidInput(
            "ODT archive is missing required `content.xml` entry".to_owned(),
        ));
    }

    let mut entries = BTreeMap::new();
    for entry in zip.entries {
        entries.insert(entry.part_id.as_str().to_owned(), entry.bytes);
    }

    Ok(OdtRawArchive {
        entries,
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
        "<manifest:manifest xmlns:manifest=\"{ODF_MANIFEST_NS}\" manifest:version=\"1.2\">"
    );
    let _ = writeln!(
        xml,
        " <manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.2\" manifest:media-type=\"{ODT_MIME}\"/>"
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
            "ODT entry `{path}` size {len} exceeds max_part_bytes {}",
            limits.max_part_bytes
        )));
    }
    let next_total = total_uncompressed.saturating_add(len);
    if next_total > limits.max_package_bytes || next_total > MAX_ODT_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "ODT total uncompressed size {next_total} exceeds cap"
        )));
    }
    Ok(next_total)
}

fn collect_odt_payloads<'a>(
    entries: &[OdtWriteEntry<'a>],
    cancel: &CancellationToken,
) -> Result<BTreeMap<String, NormalizedWriteEntry<'a>>, IoError> {
    let mut payload_map: BTreeMap<String, NormalizedWriteEntry<'a>> = BTreeMap::new();
    for entry in entries {
        cancel.check()?;
        let part_id = normalize_part_name(entry.path).map_err(map_store_error)?;
        let key = part_name_key(part_id.as_str());
        if key == "mimetype" {
            if entry.bytes != ODT_MIME.as_bytes() {
                return Err(IoError::InvalidInput(
                    "ODT `mimetype` entry must equal `application/vnd.oasis.opendocument.text`"
                        .to_owned(),
                ));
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

/// Serializes an ODT archive deterministically with `mimetype` stored uncompressed at entry `0`.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::LimitExceeded`] when entry count or
/// byte budgets are exceeded, [`IoError::InvalidInput`] for an invalid explicit `mimetype` entry,
/// or [`IoError::Store`] on invalid paths or ZIP write failure.
pub fn write_odt_zip(
    entries: &[OdtWriteEntry<'_>],
    limits: &ResourceLimits,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, IoError> {
    cancel.check()?;

    let payload_map = collect_odt_payloads(entries, cancel)?;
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
            "ODT entry count {total_entries} exceeds max_package_entries {}",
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
    let mut total_uncompressed = check_entry_budget("mimetype", ODT_MIME.len(), 0, limits)?;
    {
        let mut writer = ZipWriter::new(&mut cursor);
        writer
            .start_file("mimetype", stored_opts)
            .map_err(|e| IoError::Store(StoreError::Zip(e.to_string())))?;
        writer
            .write_all(ODT_MIME.as_bytes())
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
    if out.len() > limits.max_package_bytes || out.len() > MAX_ODT_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "ODT output size {} bytes exceeds cap",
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
        ODF_MANIFEST_NS, ODT_MIME, OdtWriteEntry, read_odt_package, sniff_odt_zip_magic,
        write_odt_zip,
    };
    use crate::{CancellationToken, IoError};

    fn minimal_entries<'a>() -> [OdtWriteEntry<'a>; 2] {
        [
            OdtWriteEntry {
                path: "styles.xml",
                bytes: b"<office:document-styles/>",
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: b"<office:document-content/>",
                media_type: "text/xml",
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
    fn write_odt_zip_places_stored_mimetype_at_entry_zero_with_zero_extra_len() {
        let limits = ResourceLimits::DEFAULT;
        let cancel = CancellationToken::new();

        let out_a = write_odt_zip(&minimal_entries(), &limits, &cancel).expect("write odt zip");
        let reversed = [minimal_entries()[1], minimal_entries()[0]];
        let out_b =
            write_odt_zip(&reversed, &limits, &cancel).expect("write odt zip deterministic");
        assert_eq!(out_a, out_b, "ODT ZIP output must be deterministic");

        assert!(out_a.len() >= 38 + ODT_MIME.len());
        assert_eq!(&out_a[0..4], b"PK\x03\x04");
        assert_eq!(u16::from_le_bytes([out_a[8], out_a[9]]), 0);
        assert_eq!(u16::from_le_bytes([out_a[26], out_a[27]]), 8);
        assert_eq!(
            u16::from_le_bytes([out_a[28], out_a[29]]),
            0,
            "entry 0 mimetype local header extra-field length must be 0"
        );
        assert_eq!(&out_a[30..38], b"mimetype");
        assert_eq!(&out_a[38..38 + ODT_MIME.len()], ODT_MIME.as_bytes());
        assert!(sniff_odt_zip_magic(&out_a));

        let archive = read_odt_package(&out_a, &limits, &cancel).expect("read odt zip back");
        assert_eq!(
            archive.entries.get("content.xml").map(Vec::as_slice),
            Some(b"<office:document-content/>".as_slice())
        );
        assert_eq!(
            archive
                .manifest_media_types
                .get("content.xml")
                .map(String::as_str),
            Some("text/xml")
        );
        assert_eq!(
            archive
                .manifest_media_types
                .get("styles.xml")
                .map(String::as_str),
            Some("text/xml")
        );
    }

    #[test]
    fn write_odt_zip_deduplicates_entries_and_validates_explicit_mimetype() {
        let limits = ResourceLimits::DEFAULT;
        let cancel = CancellationToken::new();

        let entries = [
            OdtWriteEntry {
                path: "mimetype",
                bytes: ODT_MIME.as_bytes(),
                media_type: ODT_MIME,
            },
            OdtWriteEntry {
                path: "/content.xml",
                bytes: b"<old/>",
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: b"<new/>",
                media_type: "text/xml",
            },
        ];
        let out = write_odt_zip(&entries, &limits, &cancel).expect("deduplicated write");
        let parsed = read_odt_package(&out, &limits, &cancel).expect("read back");
        assert_eq!(
            parsed.entries.get("content.xml").map(Vec::as_slice),
            Some(b"<new/>".as_slice())
        );

        let bad_mime = [
            OdtWriteEntry {
                path: "mimetype",
                bytes: b"application/vnd.oasis.opendocument.spreadsheet",
                media_type: "text/plain",
            },
            OdtWriteEntry {
                path: "content.xml",
                bytes: b"<c/>",
                media_type: "text/xml",
            },
        ];
        assert!(matches!(
            write_odt_zip(&bad_mime, &limits, &cancel),
            Err(IoError::InvalidInput(_))
        ));
    }

    #[test]
    fn sniff_odt_zip_magic_handles_truncated_and_non_odt_headers() {
        assert!(!sniff_odt_zip_magic(&[]));
        assert!(!sniff_odt_zip_magic(b"PK\x03\x04"));
        assert!(!sniff_odt_zip_magic(&[0u8; 100]));

        // Valid synthetic header with extra_len = 4
        let mime_len = u32::try_from(ODT_MIME.len()).expect("mime len fits u32");
        let mut with_extra = Vec::new();
        with_extra.extend_from_slice(b"PK\x03\x04");
        with_extra.extend_from_slice(&[0u8; 4]);
        with_extra.extend_from_slice(&0u16.to_le_bytes()); // Stored
        with_extra.extend_from_slice(&[0u8; 8]); // time, date, crc32
        with_extra.extend_from_slice(&mime_len.to_le_bytes()); // compressed_size
        with_extra.extend_from_slice(&mime_len.to_le_bytes()); // uncompressed_size
        with_extra.extend_from_slice(&8u16.to_le_bytes()); // name_len = 8
        with_extra.extend_from_slice(&4u16.to_le_bytes()); // extra_len = 4
        with_extra.extend_from_slice(b"mimetype");
        with_extra.extend_from_slice(&[0u8; 4]);
        with_extra.extend_from_slice(ODT_MIME.as_bytes());
        assert!(sniff_odt_zip_magic(&with_extra));

        // `.ott` template MIME shares the ODT_MIME prefix and must NOT sniff as ODT
        let ott_mime = b"application/vnd.oasis.opendocument.text-template";
        let ott_zip = build_raw_zip(&[("mimetype", ott_mime, CompressionMethod::Stored)]);
        assert!(!sniff_odt_zip_magic(&ott_zip));

        let mut ott_synth = with_extra.clone();
        let ott_len = u32::try_from(ott_mime.len()).expect("ott len fits u32");
        ott_synth[18..22].copy_from_slice(&ott_len.to_le_bytes());
        ott_synth[22..26].copy_from_slice(&ott_len.to_le_bytes());
        ott_synth.extend_from_slice(b"-template");
        assert!(!sniff_odt_zip_magic(&ott_synth));

        // Deflated mimetype must not sniff as stored entry-0 ODT magic
        let mut deflated = with_extra.clone();
        deflated[8..10].copy_from_slice(&8u16.to_le_bytes());
        assert!(!sniff_odt_zip_magic(&deflated));

        // Oversized extra_len > 1024 rejected safely
        let mut huge_extra = with_extra.clone();
        huge_extra[28..30].copy_from_slice(&2000u16.to_le_bytes());
        assert!(!sniff_odt_zip_magic(&huge_extra));

        // Wrong MIME payload rejected
        let ods = build_raw_zip(&[(
            "mimetype",
            b"application/vnd.oasis.opendocument.spreadsheet",
            CompressionMethod::Stored,
        )]);
        assert!(!sniff_odt_zip_magic(&ods));
    }

    #[test]
    fn read_odt_package_rejects_encrypted_ole2_traversal_wrong_mime_and_missing_content() {
        let limits = ResourceLimits::DEFAULT;
        let cancel = CancellationToken::new();

        // OLE2 magic rejected as EncryptedDocumentUnsupported
        let ole2 = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00];
        assert!(
            read_odt_package(&ole2, &limits, &cancel)
                .unwrap_err()
                .is_encrypted_document()
        );

        // ZIP entry encryption bit rejected
        let mut zip_enc =
            write_odt_zip(&minimal_entries(), &limits, &cancel).expect("write base odt");
        let flags = u16::from_le_bytes([zip_enc[6], zip_enc[7]]) | 0x0001;
        zip_enc[6..8].copy_from_slice(&flags.to_le_bytes());
        let cd_pos = zip_enc
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .expect("cd header");
        let cd_flags = u16::from_le_bytes([zip_enc[cd_pos + 8], zip_enc[cd_pos + 9]]) | 0x0001;
        zip_enc[cd_pos + 8..cd_pos + 10].copy_from_slice(&cd_flags.to_le_bytes());
        assert!(
            read_odt_package(&zip_enc, &limits, &cancel)
                .unwrap_err()
                .is_encrypted_document()
        );

        // <manifest:encryption-data> rejected
        let enc_manifest = format!(
            "<manifest:manifest xmlns:manifest=\"{ODF_MANIFEST_NS}\">\
             <manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"{ODT_MIME}\"/>\
             <manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\">\
             <manifest:encryption-data manifest:checksum-type=\"SHA256\"/></manifest:file-entry></manifest:manifest>"
        );
        let enc_manifest_zip = build_raw_zip(&[
            ("mimetype", ODT_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "content.xml",
                b"<office:document-content/>",
                CompressionMethod::Deflated,
            ),
            (
                "META-INF/manifest.xml",
                enc_manifest.as_bytes(),
                CompressionMethod::Deflated,
            ),
        ]);
        assert_eq!(
            read_odt_package(&enc_manifest_zip, &limits, &cancel).unwrap_err(),
            IoError::Engine(EngineError::EncryptedDocumentUnsupported)
        );

        // Wrong mimetype (spreadsheet) rejected
        let ods_zip = build_raw_zip(&[
            (
                "mimetype",
                b"application/vnd.oasis.opendocument.spreadsheet",
                CompressionMethod::Stored,
            ),
            (
                "content.xml",
                b"<office:document-content/>",
                CompressionMethod::Deflated,
            ),
        ]);
        assert!(matches!(
            read_odt_package(&ods_zip, &limits, &cancel),
            Err(IoError::UnsupportedFormat(_))
        ));

        // Missing content.xml rejected
        let no_content_zip =
            build_raw_zip(&[("mimetype", ODT_MIME.as_bytes(), CompressionMethod::Stored)]);
        assert!(matches!(
            read_odt_package(&no_content_zip, &limits, &cancel),
            Err(IoError::InvalidInput(_))
        ));

        // Manifest path traversal rejected
        let bad_manifest = format!(
            "<manifest:manifest xmlns:manifest=\"{ODF_MANIFEST_NS}\">\
             <manifest:file-entry manifest:full-path=\"../evil.xml\" manifest:media-type=\"text/xml\"/>\
             </manifest:manifest>"
        );
        let bad_manifest_zip = build_raw_zip(&[
            ("mimetype", ODT_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "content.xml",
                b"<office:document-content/>",
                CompressionMethod::Deflated,
            ),
            (
                "META-INF/manifest.xml",
                bad_manifest.as_bytes(),
                CompressionMethod::Deflated,
            ),
        ]);
        assert!(matches!(
            read_odt_package(&bad_manifest_zip, &limits, &cancel),
            Err(IoError::Store(_))
        ));

        // Manifest root full-path="/" with non-ODT media-type rejected as UnsupportedFormat
        let wrong_root_manifest = format!(
            "<manifest:manifest xmlns:manifest=\"{ODF_MANIFEST_NS}\">\
             <manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"application/vnd.oasis.opendocument.text-template\"/>\
             </manifest:manifest>"
        );
        let wrong_root_zip = build_raw_zip(&[
            (
                "content.xml",
                b"<office:document-content/>",
                CompressionMethod::Deflated,
            ),
            (
                "META-INF/manifest.xml",
                wrong_root_manifest.as_bytes(),
                CompressionMethod::Deflated,
            ),
        ]);
        assert!(matches!(
            read_odt_package(&wrong_root_zip, &limits, &cancel),
            Err(IoError::UnsupportedFormat(_))
        ));
    }

    #[test]
    fn enforces_cancellation_and_limits_on_read_and_write() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            write_odt_zip(&minimal_entries(), &ResourceLimits::DEFAULT, &cancel).unwrap_err(),
            IoError::Cancelled
        );
        assert_eq!(
            read_odt_package(b"PK\x03\x04", &ResourceLimits::DEFAULT, &cancel).unwrap_err(),
            IoError::Cancelled
        );

        let active = CancellationToken::new();
        let tiny_limits = ResourceLimits {
            max_package_bytes: 16,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            write_odt_zip(&minimal_entries(), &tiny_limits, &active),
            Err(IoError::LimitExceeded(_))
        ));
        let valid = write_odt_zip(&minimal_entries(), &ResourceLimits::DEFAULT, &active)
            .expect("valid zip");
        assert!(matches!(
            read_odt_package(&valid, &tiny_limits, &active),
            Err(IoError::LimitExceeded(_))
        ));

        let few_entries = ResourceLimits {
            max_package_entries: 2,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            write_odt_zip(&minimal_entries(), &few_entries, &active),
            Err(IoError::LimitExceeded(_))
        ));

        let explicit_manifest = format!(
            "<manifest:manifest xmlns:manifest=\"{ODF_MANIFEST_NS}\">\
             <manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"{ODT_MIME}\"/>\
             <manifest:file-entry manifest:full-path=\"Pictures/\" manifest:media-type=\"\"/>\
             <manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/>\
             </manifest:manifest>"
        );
        let custom_manifest_entries = [
            OdtWriteEntry {
                path: "content.xml",
                bytes: b"<office:document-content/>",
                media_type: "text/xml",
            },
            OdtWriteEntry {
                path: "META-INF/manifest.xml",
                bytes: explicit_manifest.as_bytes(),
                media_type: "text/xml",
            },
        ];
        let custom_zip = write_odt_zip(&custom_manifest_entries, &ResourceLimits::DEFAULT, &active)
            .expect("write with explicit manifest");
        let parsed_custom =
            read_odt_package(&custom_zip, &ResourceLimits::DEFAULT, &active).expect("read");
        assert!(!parsed_custom.manifest_media_types.contains_key("Pictures/"));
        assert_eq!(
            parsed_custom
                .manifest_media_types
                .get("content.xml")
                .map(String::as_str),
            Some("text/xml")
        );
    }
}
