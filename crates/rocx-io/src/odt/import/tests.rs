use std::io::Cursor;
use std::sync::Arc;

use rocx_contracts::{ImportWarningKind, PartId, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_store::{OoxmlPackage, list_comments, read_tracking_settings, serialize_ooxml_part};

use super::import_odt_to_package;
use crate::limits::MAX_ODT_NESTING_DEPTH;
use crate::odt::package::{
    ODF_DC_NS, ODF_DRAW_NS, ODF_FO_NS, ODF_LOEXT_NS, ODF_META_NS, ODF_OFFICE_NS, ODF_STYLE_NS,
    ODF_SVG_NS, ODF_TABLE_NS, ODF_TEXT_NS, ODF_XLINK_NS, OdtWriteEntry, write_odt_zip,
};
use crate::{CancellationToken, FormatId, ImportOptions, IoError};

fn wrap_content(auto_styles: &str, body_inner: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-content
                xmlns:office="{ODF_OFFICE_NS}"
                xmlns:style="{ODF_STYLE_NS}"
                xmlns:text="{ODF_TEXT_NS}"
                xmlns:table="{ODF_TABLE_NS}"
                xmlns:draw="{ODF_DRAW_NS}"
                xmlns:fo="{ODF_FO_NS}"
                xmlns:xlink="{ODF_XLINK_NS}"
                xmlns:dc="{ODF_DC_NS}"
                xmlns:meta="{ODF_META_NS}"
                xmlns:svg="{ODF_SVG_NS}"
                xmlns:loext="{ODF_LOEXT_NS}"
                office:version="1.2">
                <office:automatic-styles>{auto_styles}</office:automatic-styles>
                <office:body><office:text>{body_inner}</office:text></office:body>
            </office:document-content>"#
    )
    .into_bytes()
}

fn wrap_styles(inner: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-styles
                xmlns:office="{ODF_OFFICE_NS}"
                xmlns:style="{ODF_STYLE_NS}"
                xmlns:text="{ODF_TEXT_NS}"
                xmlns:table="{ODF_TABLE_NS}"
                xmlns:draw="{ODF_DRAW_NS}"
                xmlns:fo="{ODF_FO_NS}"
                xmlns:xlink="{ODF_XLINK_NS}"
                xmlns:svg="{ODF_SVG_NS}"
                xmlns:loext="{ODF_LOEXT_NS}"
                office:version="1.2">
                {inner}
            </office:document-styles>"#
    )
    .into_bytes()
}

fn build_odt(entries: &[OdtWriteEntry<'_>]) -> Vec<u8> {
    write_odt_zip(entries, &ResourceLimits::DEFAULT, &CancellationToken::new())
        .expect("write odt zip")
}

fn part_xml_str(pkg: &OoxmlPackage, path: &str) -> String {
    let pid = PartId::new(path).expect("valid part id");
    if let Some(part) = pkg.part(&pid) {
        let bytes = serialize_ooxml_part(part).expect("serialize part");
        return String::from_utf8(bytes).expect("utf8 xml");
    }
    let raw = pkg.raw_part(&pid).expect("part present");
    String::from_utf8(raw.to_vec()).expect("utf8 raw xml")
}

fn encode_png(w: u32, h: u32) -> Vec<u8> {
    let mut img = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            img.put_pixel(x, y, image::Rgba([40, 120, 200, 255]));
        }
    }
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode png");
    out
}

fn assert_layout_succeeds(pkg: &OoxmlPackage) {
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(fonts);
    let laid = layout_document_full(pkg, &measurer, None, &LayoutOptions::default())
        .expect("rocx-layout must accept imported ODT package");
    assert!(!laid.pages.is_empty());
}

mod imports_44_col;
mod imports_metadata_whitespace;
