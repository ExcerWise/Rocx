//! Shared XML escaping, OOXML tree traversal, and relationship helpers for ODT export.

use std::sync::Arc;

use rocx_contracts::{ImportWarning, ImportWarningKind, PartId};
use rocx_store::{
    OoxmlElement, OoxmlNode, OoxmlPackage, TargetMode, WarningCollector, XmlNamespace, escape_xml,
    escape_xml_attr, is_valid_xml_text, is_xml_ncname, part_name_key, resolve_internal_target,
};

use crate::IoError;
use crate::odt::package::map_store_error;

/// Strips characters forbidden in XML 1.0 if present, warning once via `warnings`.
pub(super) fn sanitize_xml_chars<'a>(
    raw: &'a str,
    warnings: &mut WarningCollector,
) -> std::borrow::Cow<'a, str> {
    if is_valid_xml_text(raw) {
        return std::borrow::Cow::Borrowed(raw);
    }
    warnings.push(ImportWarning {
        kind: ImportWarningKind::Repair,
        part: None,
        message: "stripped invalid XML 1.0 control characters during ODT export".to_owned(),
    });
    let cleaned: String = raw
        .chars()
        .filter(|&c| {
            matches!(
                c as u32,
                0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
            )
        })
        .collect();
    std::borrow::Cow::Owned(cleaned)
}

/// Escapes an XML text node value safely using [`rocx_store::escape_xml`].
pub(super) fn esc_text(raw: &str, warnings: &mut WarningCollector) -> Result<String, IoError> {
    let clean = sanitize_xml_chars(raw, warnings);
    escape_xml(&clean)
        .map(std::borrow::Cow::into_owned)
        .map_err(map_store_error)
}

/// Escapes an XML attribute value safely using [`rocx_store::escape_xml_attr`].
pub(super) fn esc_attr(raw: &str, warnings: &mut WarningCollector) -> Result<String, IoError> {
    let clean = sanitize_xml_chars(raw, warnings);
    escape_xml_attr(&clean)
        .map(std::borrow::Cow::into_owned)
        .map_err(map_store_error)
}

/// Evaluates an OOXML `CT_OnOff` toggle element (`val` absent => `true`, `"0"|"false"|"off"` => `false`).
pub(super) fn wml_on_off(elem: &OoxmlElement) -> bool {
    elem.wml_attr("val").is_none_or(str_on_off)
}

/// Evaluates an OOXML `ST_OnOff` string value.
pub(super) fn str_on_off(raw: &str) -> bool {
    !matches!(raw.trim(), "0" | "false" | "off")
}

/// Finds the first direct child element in the `w:` namespace matching `local_name`.
pub(super) fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(Arc::as_ref)
}

/// Iterates over all direct child elements of `elem`.
pub(super) fn child_elements(elem: &OoxmlElement) -> impl Iterator<Item = &OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(Arc::as_ref)
}

/// Collects plain text from `<w:t>` / `<w:delText>` / `<m:t>` descendants of `elem`.
pub(super) fn collect_element_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    let mut stack = vec![elem];
    while let Some(cur) = stack.pop() {
        for child in cur.children.iter().rev() {
            match child {
                OoxmlNode::Text(t) => out.push_str(&t.value),
                OoxmlNode::Element(ce) => stack.push(ce.as_ref()),
            }
        }
    }
    out
}

/// Parses an integer twips/integer attribute from `w:{local}`.
pub(super) fn parse_wml_i32(elem: &OoxmlElement, local: &str) -> Option<i32> {
    elem.wml_attr(local)?.trim().parse::<i32>().ok()
}

/// Parses an unsigned integer attribute from `w:{local}`.
pub(super) fn parse_wml_u32(elem: &OoxmlElement, local: &str) -> Option<u32> {
    elem.wml_attr(local)?.trim().parse::<u32>().ok()
}

/// Reads an attribute matching `local` in `ns` or `XmlNamespace::None`.
pub(super) fn attr_any_ns<'a>(
    elem: &'a OoxmlElement,
    ns: &XmlNamespace,
    local: &str,
) -> Option<&'a str> {
    elem.attr(ns, local)
        .or_else(|| elem.attr(&XmlNamespace::None, local))
}

/// Looks up an internal relationship target on `owner_part`, falling back to `fallback_path`.
pub(super) fn find_related_part_id(
    pkg: &OoxmlPackage,
    owner: Option<&PartId>,
    rel_type: &str,
    fallback_path: Option<&str>,
) -> Option<PartId> {
    for rel in pkg.relationships().for_owner(owner) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && (pkg.part(target).is_some() || pkg.raw_part(target).is_some())
        {
            return Some(target.clone());
        }
    }
    let fb = fallback_path?;
    let fb_key = part_name_key(fb);
    pkg.parts()
        .keys()
        .chain(pkg.raw_parts().keys())
        .find(|id| part_name_key(id.as_str()) == fb_key)
        .cloned()
}

/// Resolves a relationship ID `rel_id` owned by `owner_part` to `(target_mode, target_string_or_part_id)`.
pub(super) enum ResolvedRel<'a> {
    Internal(PartId),
    External(&'a str),
}

/// Resolves a relationship ID owned by `owner_part`.
pub(super) fn resolve_rel_by_id<'a>(
    pkg: &'a OoxmlPackage,
    owner: &PartId,
    rel_id: &str,
) -> Option<ResolvedRel<'a>> {
    let rel = pkg
        .relationships()
        .for_owner(Some(owner))
        .iter()
        .find(|r| r.id == rel_id)?;
    match rel.target_mode {
        TargetMode::External => Some(ResolvedRel::External(&rel.raw_target)),
        TargetMode::Internal => {
            if let Some(target) = &rel.resolved_target {
                return Some(ResolvedRel::Internal(target.clone()));
            }
            resolve_internal_target(Some(owner), &rel.raw_target)
                .ok()
                .map(ResolvedRel::Internal)
        }
    }
}

/// Sanitizes an arbitrary identifier into a valid XML `NCName` for ODF `style:name` / `xml:id`.
pub(super) fn sanitize_odf_ncname(raw: &str, fallback_prefix: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(96));
    for ch in raw.chars() {
        if out.len() >= 96 {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            out.push(ch);
        } else if ch == ' ' {
            out.push_str("_20_");
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        return fallback_prefix.to_owned();
    }
    let needs_prefix = out
        .chars()
        .next()
        .is_none_or(|c| !(c.is_ascii_alphabetic() || c == '_'));
    let candidate = if needs_prefix {
        format!("{fallback_prefix}_{out}")
    } else {
        out
    };
    if is_xml_ncname(&candidate) {
        candidate
    } else {
        fallback_prefix.to_owned()
    }
}
