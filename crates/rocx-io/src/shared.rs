//! Shared internal helpers reused across `rocx-io` format codecs.

mod package;
mod wml;

pub(crate) use package::{
    build_ooxml_content_types, build_ooxml_doc_rels, build_ooxml_root_rels, find_subslice,
    map_store_error, needs_xml_space_preserve, parse_odf_manifest_xml, rfind_subslice,
    sanitize_xml_10_text, sniff_zip_mimetype, strip_invalid_xml_chars,
};
pub(crate) use wml::{
    find_blip_embed_rid, find_extent_elem, find_raw_part_bytes, find_related_part, find_wml_child,
    has_flipped_xfrm, highlight_name_to_hex, index_footnotes, is_bare_sect_break_para,
    is_deleted_elem, is_inserted_wrapper, is_watermark_marker, normalize_hex_rgb,
    resolve_color_from_elem, wml_flag_on,
};

#[cfg(test)]
mod tests;
