use super::{EMU_PER_TWIP, OoxmlElement, XmlNamespace, decode_raster_image};

pub(super) use crate::shared::{
    find_blip_embed_rid, find_extent_elem, find_raw_part_bytes, find_related_part, find_wml_child,
    highlight_name_to_hex, index_footnotes, is_deleted_elem, is_inserted_wrapper,
    normalize_hex_rgb, resolve_color_from_elem, wml_flag_on,
};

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
            (cx.saturating_add(EMU_PER_TWIP / 2) / EMU_PER_TWIP).max(1),
            (cy.saturating_add(EMU_PER_TWIP / 2) / EMU_PER_TWIP).max(1),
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
