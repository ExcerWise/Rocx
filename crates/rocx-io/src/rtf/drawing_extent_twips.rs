use super::{
    BTreeMap, EMU_PER_TWIP, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, PartId,
    REL_TYPE_FOOTNOTES, TargetMode, ThemeCatalog, XmlNamespace, decode_raster_image, part_name_key,
};

pub(super) fn wml_flag_on(val: Option<&str>) -> bool {
    match val {
        None => true,
        Some(v) => !matches!(v.trim(), "0" | "false" | "off"),
    }
}

pub(super) fn index_footnotes(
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

pub(super) fn find_related_part<'a>(
    pkg: &'a OoxmlPackage,
    rel_type: &str,
    fallback: &str,
) -> Option<&'a rocx_store::OoxmlPart> {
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

pub(super) fn find_raw_part_bytes<'a>(pkg: &'a OoxmlPackage, part_id: &PartId) -> Option<&'a [u8]> {
    if let Some(b) = pkg.raw_part(part_id) {
        return Some(b);
    }
    let key = part_name_key(part_id.as_str());
    pkg.raw_parts()
        .iter()
        .find(|(k, _)| part_name_key(k.as_str()) == key)
        .map(|(_, b)| b.as_slice())
}

pub(super) fn find_blip_embed_rid(elem: &OoxmlElement, depth: usize) -> Option<&str> {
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

pub(super) fn find_drawing_extent_twips(drawing: &OoxmlElement, raw_img: &[u8]) -> (i64, i64) {
    if let Some(ext) = find_extent_elem(drawing, 0)
        && let (Some(cx), Some(cy)) = (
            ext.attr(&XmlNamespace::None, "cx")
                .and_then(|s| s.parse::<i64>().ok()),
            ext.attr(&XmlNamespace::None, "cy")
                .and_then(|s| s.parse::<i64>().ok()),
        )
        && cx > 0
        && cy > 0
    {
        return (
            ((cx + EMU_PER_TWIP / 2) / EMU_PER_TWIP).max(1),
            ((cy + EMU_PER_TWIP / 2) / EMU_PER_TWIP).max(1),
        );
    }
    if let Ok(decoded) = decode_raster_image(raw_img) {
        return (
            (i64::from(decoded.width_px) * 15).max(1),
            (i64::from(decoded.height_px) * 15).max(1),
        );
    }
    (1_440, 1_440)
}

pub(super) fn find_extent_elem(elem: &OoxmlElement, depth: usize) -> Option<&OoxmlElement> {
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

pub(super) fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(std::sync::Arc::as_ref)
}

pub(super) fn resolve_color_from_elem(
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

pub(super) fn normalize_hex_rgb(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(trimmed.to_ascii_uppercase());
    }
    None
}

pub(super) fn highlight_name_to_hex(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "yellow" => Some("FFFF00"),
        "green" => Some("00FF00"),
        "cyan" => Some("00FFFF"),
        "magenta" => Some("FF00FF"),
        "blue" => Some("0000FF"),
        "red" => Some("FF0000"),
        "darkblue" => Some("000080"),
        "darkcyan" => Some("008080"),
        "darkgreen" => Some("008000"),
        "darkmagenta" => Some("800080"),
        "darkred" => Some("800000"),
        "darkyellow" => Some("808000"),
        "darkgray" => Some("808080"),
        "lightgray" => Some("C0C0C0"),
        "black" => Some("000000"),
        _ => None,
    }
}

pub(super) fn is_deleted_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom | NodeKind::DeletedText
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "del" | "moveFrom" | "delText"))
}

pub(super) fn is_inserted_wrapper(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins" | "moveTo" | "customXml" | "smartTag"
        ))
}
