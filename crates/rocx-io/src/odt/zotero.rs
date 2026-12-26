//! LibreOffice-Zotero ODT `ReferenceMark` and `meta:user-defined` round-trip helpers.

use std::fmt::Write as _;

use rocx_store::{
    OoxmlPackage, RawXmlElement, RawXmlNode, escape_xml, escape_xml_attr,
    is_zotero_pref_property_name, read_custom_properties, read_xml_bounded,
};

use crate::IoError;
use crate::odt::package::{ODF_META_NS, ODF_OFFICE_NS, map_store_error};

const XML_HEADER: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const CUSTOM_PROPS_NS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties";
const VT_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes";
const CUSTOM_FMT_ID: &str = "{D5CDD505-2E9C-101B-9397-08002B2CF9AE}";

/// Returns `true` when an ODT reference-mark or bookmark name identifies a Zotero field.
pub(super) fn is_zotero_marker_name(name: &str) -> bool {
    let trimmed = name.trim_start();
    trimmed.starts_with("ZOTERO_ITEM ") || trimmed.starts_with("ZOTERO_BIBL ")
}

/// Returns `true` when an OOXML field instruction is a Zotero `ADDIN` field.
pub(super) fn is_zotero_addin_instr(instr: &str) -> bool {
    let trimmed = instr.trim_start();
    let Some(rest) = trimmed
        .strip_prefix("ADDIN ")
        .or_else(|| trimmed.strip_prefix("addin "))
    else {
        return false;
    };
    is_zotero_marker_name(rest)
}

/// Converts a LibreOffice Zotero `fieldType="ReferenceMark"` value to Word's `"Field"`.
pub(super) fn normalize_zotero_pref_for_ooxml(value: &str) -> String {
    value.replace(r#"value="ReferenceMark""#, r#"value="Field""#)
}

/// Converts a Word Zotero `fieldType="Field"` value to LibreOffice's `"ReferenceMark"`.
pub(super) fn normalize_zotero_pref_for_odt(value: &str) -> String {
    value.replace(r#"value="Field""#, r#"value="ReferenceMark""#)
}

/// Converts an ODT `<text:reference-mark-start text:name="..."/>` name into an OOXML `ADDIN` instruction.
pub(super) fn odt_ref_mark_name_to_addin(name: &str) -> String {
    let trimmed = strip_trailing_rnd_suffix(name.trim());
    format!("ADDIN {trimmed}")
}

/// Converts an OOXML `ADDIN ZOTERO_*` field instruction into a unique ODT `text:name` value.
pub(super) fn addin_instr_to_odt_ref_mark_name(instr: &str, seq: u64) -> Option<String> {
    if !is_zotero_addin_instr(instr) {
        return None;
    }
    let body = instr
        .trim_start()
        .split_once(' ')
        .map(|(_, rest)| rest.trim())?;
    if has_trailing_rnd_suffix(body) {
        Some(body.to_owned())
    } else {
        Some(format!("{body} RND{seq:08X}"))
    }
}

fn has_trailing_rnd_suffix(s: &str) -> bool {
    let Some((_, tail)) = s.rsplit_once(" RND") else {
        return false;
    };
    !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn strip_trailing_rnd_suffix(s: &str) -> &str {
    if let Some((head, tail)) = s.rsplit_once(" RND")
        && !tail.is_empty()
        && tail.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return head;
    }
    s
}

/// Collects `<meta:user-defined meta:name="ZOTERO_PREF_*">` from ODF `meta.xml` bytes
/// and emits an OOXML `docProps/custom.xml` payload if any Zotero preference properties exist.
pub(crate) fn build_zotero_custom_xml_from_odf_meta_bytes(
    bytes: &[u8],
    limits: &rocx_contracts::ResourceLimits,
) -> Option<String> {
    let root = read_xml_bounded(bytes, limits).ok()?;
    build_zotero_custom_xml_from_root(&root)
}

/// Collects `<meta:user-defined meta:name="ZOTERO_PREF_*">` from a parsed ODF root element.
pub(crate) fn build_zotero_custom_xml_from_root(root: &RawXmlElement) -> Option<String> {
    let meta = child_elems(root)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "meta")?;
    build_zotero_custom_xml_from_meta_elem(meta).ok().flatten()
}

fn build_zotero_custom_xml_from_meta_elem(
    meta: &RawXmlElement,
) -> Result<Option<String>, IoError> {
    let mut props: Vec<(String, String)> = Vec::new();
    for child in child_elems(meta) {
        if child.namespace.as_str() != ODF_META_NS || child.local_name.as_ref() != "user-defined" {
            continue;
        }
        let Some(name) = attr_val(child, ODF_META_NS, "name").filter(|s| !s.is_empty()) else {
            continue;
        };
        if !is_zotero_pref_property_name(name) {
            continue;
        }
        let raw_text = collect_raw_text(child);
        props.push((name.to_owned(), normalize_zotero_pref_for_ooxml(&raw_text)));
    }
    if props.is_empty() {
        return Ok(None);
    }

    let mut xml = format!(
        r#"{XML_HEADER}<Properties xmlns="{CUSTOM_PROPS_NS}" xmlns:vt="{VT_NS}">"#
    );
    for (idx, (name, value)) in props.iter().enumerate() {
        let pid = idx + 2;
        let esc_name = escape_xml_attr(name).map_err(map_store_error)?;
        let esc_val = escape_xml(value).map_err(map_store_error)?;
        let _ = write!(
            xml,
            r#"<property fmtid="{CUSTOM_FMT_ID}" pid="{pid}" name="{esc_name}"><vt:lpwstr>{esc_val}</vt:lpwstr></property>"#
        );
    }
    xml.push_str("</Properties>");
    Ok(Some(xml))
}

/// Appends `<meta:user-defined meta:name="ZOTERO_PREF_*">` elements for ODT export.
pub(super) fn append_zotero_user_defined_meta(
    pkg: &OoxmlPackage,
    out: &mut String,
) -> Result<(), IoError> {
    for prop in read_custom_properties(pkg) {
        if !is_zotero_pref_property_name(&prop.name) {
            continue;
        }
        let val = normalize_zotero_pref_for_odt(&prop.value);
        let esc_name = escape_xml_attr(&prop.name).map_err(map_store_error)?;
        let esc_val = escape_xml(&val).map_err(map_store_error)?;
        let _ = write!(
            out,
            r#"<meta:user-defined meta:name="{esc_name}" meta:value-type="string">{esc_val}</meta:user-defined>"#
        );
    }
    Ok(())
}

fn child_elems(elem: &RawXmlElement) -> impl Iterator<Item = &RawXmlElement> {
    elem.children.iter().filter_map(|node| match node {
        RawXmlNode::Element(el) => Some(el),
        RawXmlNode::Text(_) => None,
    })
}

fn attr_val<'a>(elem: &'a RawXmlElement, ns: &str, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.namespace.as_str() == ns && a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

fn collect_raw_text(elem: &RawXmlElement) -> String {
    let mut out = String::new();
    for node in &elem.children {
        match node {
            RawXmlNode::Text(t) => out.push_str(t),
            RawXmlNode::Element(child) => out.push_str(&collect_raw_text(child)),
        }
    }
    out
}

#[cfg(test)]
mod tests;
