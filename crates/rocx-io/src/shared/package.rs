use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;

use rocx_contracts::{EngineError, ResourceLimits};
use rocx_store::xml_util::is_valid_xml_char;
use rocx_store::{
    CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_CORE_PROPERTIES, REL_TYPE_FOOTNOTES,
    REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
    RawXmlElement, RawXmlNode, StoreError, XmlNamespace, escape_xml_attr, is_valid_xml_text,
    normalize_part_name, read_xml_bounded,
};

use crate::IoError;

const MAX_SNIFF_EXTRA_LEN: usize = 1_024;
const ZIP_LOCAL_HEADER_FIXED_LEN: usize = 30;
const MIMETYPE_NAME: &[u8] = b"mimetype";
const ODF_MANIFEST_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";

/// Maps a [`StoreError`] into [`IoError`], preserving resource-limit and contract rejections.
pub(crate) fn map_store_error(err: StoreError) -> IoError {
    match err {
        StoreError::Contract(EngineError::ResourceLimitExceeded(msg)) => {
            IoError::LimitExceeded(msg)
        }
        StoreError::Contract(contract) => IoError::Engine(contract),
        other => IoError::Store(other),
    }
}

/// Finds the first offset of `needle` inside `haystack`, returning `None` when `needle` is empty.
#[must_use]
pub(crate) fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Finds the last offset of `needle` inside `haystack`, returning `None` when `needle` is empty.
#[must_use]
pub(crate) fn rfind_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

/// Returns `true` when `bytes` begins with an uncompressed ZIP entry-0 `mimetype` equal to
/// `expected_mime`.
///
/// Inspects only the bounded ZIP local header at offset `0` and never panics on truncated input.
#[must_use]
pub(crate) fn sniff_zip_mimetype(bytes: &[u8], expected_mime: &str) -> bool {
    if bytes.len() < ZIP_LOCAL_HEADER_FIXED_LEN {
        return false;
    }
    if &bytes[0..4] != b"PK\x03\x04" {
        return false;
    }
    if bytes[8..10] != 0u16.to_le_bytes() {
        return false;
    }
    let Ok(mime_len) = u32::try_from(expected_mime.len()) else {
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
    let Some(payload_end) = payload_start.checked_add(expected_mime.len()) else {
        return false;
    };
    bytes.get(payload_start..payload_end) == Some(expected_mime.as_bytes())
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

fn handle_odf_manifest_element(
    elem: &RawXmlElement,
    expected_root_mime: &str,
    format_label: &str,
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
            if !media_type.is_empty() && media_type != expected_root_mime {
                return Err(IoError::UnsupportedFormat(format!(
                    "expected {format_label} root manifest media-type `{expected_root_mime}`, found `{media_type}`"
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

/// Parses an ODF/OWPML `META-INF/manifest.xml`, rejecting encrypted packages and wrong root MIME.
pub(crate) fn parse_odf_manifest_xml(
    manifest_bytes: &[u8],
    expected_root_mime: &str,
    format_label: &str,
    limits: &ResourceLimits,
) -> Result<BTreeMap<String, String>, IoError> {
    let root = read_xml_bounded(manifest_bytes, limits).map_err(map_store_error)?;
    let mut media_types = BTreeMap::new();
    let mut stack = vec![(&root, 0usize)];

    while let Some((elem, depth)) = stack.pop() {
        handle_odf_manifest_element(elem, expected_root_mime, format_label, &mut media_types)?;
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

/// Replaces characters disallowed in XML 1.0 with `U+FFFD`, borrowing `raw` when already valid.
#[must_use]
pub(crate) fn sanitize_xml_10_text(raw: &str) -> (Cow<'_, str>, bool) {
    if is_valid_xml_text(raw) {
        return (Cow::Borrowed(raw), false);
    }
    let cleaned: String = raw
        .chars()
        .map(|c| if is_valid_xml_char(c) { c } else { '\u{FFFD}' })
        .collect();
    (Cow::Owned(cleaned), true)
}

/// Strips characters disallowed in XML 1.0, borrowing `raw` without allocating when already valid.
#[must_use]
pub(crate) fn strip_invalid_xml_chars(raw: &str) -> Cow<'_, str> {
    if is_valid_xml_text(raw) {
        return Cow::Borrowed(raw);
    }
    Cow::Owned(raw.chars().filter(|&c| is_valid_xml_char(c)).collect())
}

/// Returns `true` when `<w:t>` requires `xml:space="preserve"` to retain edge whitespace or tabs.
#[must_use]
pub(crate) fn needs_xml_space_preserve(text: &str) -> bool {
    let bytes = text.as_bytes();
    matches!(bytes.first(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || matches!(bytes.last(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || bytes.contains(&b'\t')
}

/// Builds `[Content_Types].xml` for synthesized single-document OOXML packages.
#[must_use]
pub(crate) fn build_ooxml_content_types(
    media_exts: &BTreeMap<String, &'static str>,
    has_footnotes: bool,
    has_core: bool,
) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/>"#
    );
    for (ext, mime) in media_exts {
        let _ = write!(xml, r#"<Default Extension="{ext}" ContentType="{mime}"/>"#);
    }
    let _ = write!(
        xml,
        r#"<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
    );
    if has_footnotes {
        let _ = write!(
            xml,
            r#"<Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>"#
        );
    }
    if has_core {
        let _ = write!(
            xml,
            r#"<Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>"#
        );
    }
    xml.push_str("</Types>");
    xml
}

/// Builds `_rels/.rels` for synthesized single-document OOXML packages.
#[must_use]
pub(crate) fn build_ooxml_root_rels(has_core: bool) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>"#
    );
    if has_core {
        let _ = write!(
            xml,
            r#"<Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>"#
        );
    }
    xml.push_str("</Relationships>");
    xml
}

/// Builds `word/_rels/document.xml.rels` for synthesized OOXML packages.
///
/// When `strip_invalid_xml` is `true`, disallowed XML 1.0 control characters in relationship
/// targets are stripped before attribute escaping; otherwise invalid characters yield an error.
pub(crate) fn build_ooxml_doc_rels(
    dynamic: &[(String, &'static str, String, bool)],
    has_footnotes: bool,
    strip_invalid_xml: bool,
) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#
    );
    if has_footnotes {
        let _ = write!(
            xml,
            r#"<Relationship Id="rId4" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
        );
    }
    for (id, rel_type, target, external) in dynamic {
        let sanitized = if strip_invalid_xml {
            strip_invalid_xml_chars(target)
        } else {
            Cow::Borrowed(target.as_str())
        };
        let esc_t = escape_xml_attr(&sanitized)?;
        let mode = if *external {
            r#" TargetMode="External""#
        } else {
            ""
        };
        let _ = write!(
            xml,
            r#"<Relationship Id="{id}" Type="{rel_type}" Target="{esc_t}"{mode}/>"#
        );
    }
    xml.push_str("</Relationships>");
    Ok(xml)
}
