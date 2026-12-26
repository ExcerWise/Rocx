use std::collections::BTreeMap;

use rocx_contracts::PartId;
use rocx_layout::ThemeCatalog;
use rocx_store::{
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, REL_TYPE_FOOTNOTES, TargetMode,
    XmlNamespace, part_name_key,
};

/// Evaluates an OOXML `ST_OnOff` boolean flag attribute (`None` means present/enabled).
#[must_use]
pub(crate) fn wml_flag_on(val: Option<&str>) -> bool {
    match val {
        None => true,
        Some(v) => {
            let trimmed = v.trim();
            !(trimmed == "0"
                || trimmed.eq_ignore_ascii_case("false")
                || trimmed.eq_ignore_ascii_case("off"))
        }
    }
}

/// Indexes normal user footnotes in `pkg` by their `w:id` attribute.
#[must_use]
pub(crate) fn index_footnotes(
    pkg: &OoxmlPackage,
) -> (Option<&PartId>, BTreeMap<String, &OoxmlElement>) {
    let mut map = BTreeMap::new();
    let Some(part) = find_related_part(pkg, REL_TYPE_FOOTNOTES, "word/footnotes.xml") else {
        return (None, map);
    };
    for child in &part.root.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("footnote")
            && let Some(id) = el.wml_attr("id")
        {
            let ty = el.wml_attr("type").unwrap_or("normal");
            if id != "-1" && id != "0" && ty == "normal" {
                map.insert(id.to_owned(), el.as_ref());
            }
        }
    }
    (Some(&part.part_id), map)
}

/// Resolves an internal related part from `main_part`, falling back to `fallback` by canonical name.
#[must_use]
pub(crate) fn find_related_part<'a>(
    pkg: &'a OoxmlPackage,
    rel_type: &str,
    fallback: &str,
) -> Option<&'a OoxmlPart> {
    for rel in pkg.relationships().for_owner(Some(pkg.main_part_id())) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    PartId::new(fallback).ok().and_then(|id| pkg.part(&id))
}

/// Fetches raw binary bytes for `part_id`, falling back to case-insensitive OPC part-name lookup.
#[must_use]
pub(crate) fn find_raw_part_bytes<'a>(pkg: &'a OoxmlPackage, part_id: &PartId) -> Option<&'a [u8]> {
    if let Some(b) = pkg.raw_part(part_id) {
        return Some(b);
    }
    let key = part_name_key(part_id.as_str());
    pkg.raw_parts()
        .iter()
        .find(|(k, _)| part_name_key(k.as_str()) == key)
        .map(|(_, b)| b.as_slice())
}

/// Recursively locates `<a:blip r:embed="...">` inside a drawing tree up to depth 16.
#[must_use]
pub(crate) fn find_blip_embed_rid(elem: &OoxmlElement, depth: usize) -> Option<&str> {
    if depth > 16 {
        return None;
    }
    if elem.namespace == XmlNamespace::DrawingMl && elem.local_name.as_ref() == "blip" {
        return elem.attr(&XmlNamespace::Rels, "embed");
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(rid) = find_blip_embed_rid(ce, depth + 1)
        {
            return Some(rid);
        }
    }
    None
}

/// Recursively locates `<wp:extent>` inside a drawing tree up to depth 8.
#[must_use]
pub(crate) fn find_extent_elem(elem: &OoxmlElement, depth: usize) -> Option<&OoxmlElement> {
    if depth > 8 {
        return None;
    }
    if elem.namespace == XmlNamespace::Wp && elem.local_name.as_ref() == "extent" {
        return Some(elem);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_extent_elem(ce, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

/// Finds the first direct WordprocessingML child element with local name `local`.
#[must_use]
pub(crate) fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(std::sync::Arc::as_ref)
}

/// Resolves an uppercase 6-digit RGB hex color from an explicit WML attribute or `themeColor`.
#[must_use]
pub(crate) fn resolve_color_from_elem(
    elem: &OoxmlElement,
    attr: &str,
    theme: &ThemeCatalog,
) -> Option<String> {
    if let Some(raw) = elem.wml_attr(attr)
        && let Some(hex) = normalize_hex_rgb(raw)
    {
        return Some(hex);
    }
    if let Some(theme_key) = elem.wml_attr("themeColor") {
        return theme
            .resolve_color_with_modifiers(
                theme_key,
                elem.wml_attr("themeTint"),
                elem.wml_attr("themeShade"),
            )
            .map(|rgb| format!("{:02X}{:02X}{:02X}", rgb.r, rgb.g, rgb.b));
    }
    None
}

/// Normalizes a 6-digit hex RGB value (with optional leading `#`) to uppercase `RRGGBB`.
#[must_use]
pub(crate) fn normalize_hex_rgb(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(trimmed.to_ascii_uppercase());
    }
    None
}

/// Maps a standard OOXML `<w:highlight>` color keyword to its uppercase `RRGGBB` value.
#[must_use]
pub(crate) fn highlight_name_to_hex(name: &str) -> Option<&'static str> {
    let trimmed = name.trim();
    const TABLE: [(&str, &str); 15] = [
        ("yellow", "FFFF00"),
        ("green", "00FF00"),
        ("cyan", "00FFFF"),
        ("magenta", "FF00FF"),
        ("blue", "0000FF"),
        ("red", "FF0000"),
        ("darkblue", "000080"),
        ("darkcyan", "008080"),
        ("darkgreen", "008000"),
        ("darkmagenta", "800080"),
        ("darkred", "800000"),
        ("darkyellow", "808000"),
        ("darkgray", "808080"),
        ("lightgray", "C0C0C0"),
        ("black", "000000"),
    ];
    TABLE
        .iter()
        .find(|(k, _)| trimmed.eq_ignore_ascii_case(k))
        .map(|(_, hex)| *hex)
}

/// Returns `true` when `elem` is a tracked deletion wrapper or deleted text element.
#[must_use]
pub(crate) fn is_deleted_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom | NodeKind::DeletedText
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "del" | "moveFrom" | "delText"))
}

/// Returns `true` when `elem` is an inline/block wrapper whose children belong to final text.
#[must_use]
pub(crate) fn is_inserted_wrapper(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins" | "moveTo" | "customXml" | "smartTag"
        ))
}

/// Returns `true` when `elem` is a `<wp:docPr>` whose `name` identifies a Word watermark shape.
#[must_use]
pub(crate) fn is_watermark_marker(elem: &OoxmlElement) -> bool {
    if elem.kind == NodeKind::DrawingDocPr
        || (elem.namespace == XmlNamespace::Wp && elem.local_name.as_ref() == "docPr")
    {
        return elem.attr(&XmlNamespace::None, "name").is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            lower.contains("powerpluswatermark")
                || lower.contains("wordpicturewatermark")
                || lower.starts_with("watermark")
        });
    }
    false
}

/// Returns `true` when `elem` is a `<a:xfrm>` with `flipH` or `flipV` enabled.
#[must_use]
pub(crate) fn has_flipped_xfrm(elem: &OoxmlElement) -> bool {
    if elem.kind != NodeKind::PictureTransform
        && !(elem.namespace == XmlNamespace::DrawingMl && elem.local_name.as_ref() == "xfrm")
    {
        return false;
    }
    ["flipH", "flipV"].into_iter().any(|attr| {
        elem.attr(&XmlNamespace::None, attr)
            .map(str::trim)
            .is_some_and(|val| val == "1" || val.eq_ignore_ascii_case("true"))
    })
}

/// Returns `true` when paragraph `p` contains only `<w:pPr>` with section/run-property metadata.
#[must_use]
pub(crate) fn is_bare_sect_break_para(p: &OoxmlElement) -> bool {
    for child in p.children.iter().filter_map(OoxmlNode::as_element) {
        if !child.is_wml("pPr") {
            return false;
        }
        for p_child in child.children.iter().filter_map(OoxmlNode::as_element) {
            if !matches!(p_child.local_name.as_ref(), "sectPr" | "rPr" | "pPrChange") {
                return false;
            }
        }
    }
    true
}
