use std::io::Write as _;

use rocx_contracts::{ImportWarningKind, ResourceLimits};
use rocx_store::{CONTENT_TYPE_COMMENTS_EXTENDED, OoxmlPackage, list_comments};

use super::*;
use crate::odt::import::import_odt_to_package;
use crate::odt::package::sniff_odt_zip_magic;
use crate::{CancellationToken, ImportOptions};

fn minimal_2x2_png() -> Vec<u8> {
    let mut buf = Vec::new();
    let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .expect("png encode");
    buf
}

fn build_test_package(
    xml_parts: &[(&str, &str)],
    doc_rels: &str,
    raw_media: &[(&str, &[u8])],
) -> OoxmlPackage {
    let mut has_core = false;
    let mut content_types = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Default Extension="svg" ContentType="image/svg+xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
"#,
    );
    for &(path, _) in xml_parts {
        if path == "docProps/core.xml" {
            has_core = true;
        }
        let ct = match path {
            "word/styles.xml" => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"
            }
            "word/settings.xml" => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"
            }
            "word/theme/theme1.xml" => "application/vnd.openxmlformats-officedocument.theme+xml",
            "word/numbering.xml" => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"
            }
            "word/footnotes.xml" => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"
            }
            "word/endnotes.xml" => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml"
            }
            "word/comments.xml" => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"
            }
            "word/commentsExtended.xml" => CONTENT_TYPE_COMMENTS_EXTENDED,
            "docProps/core.xml" => "application/vnd.openxmlformats-package.core-properties+xml",
            p if p.starts_with("word/header") => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"
            }
            p if p.starts_with("word/footer") => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"
            }
            _ => continue,
        };
        let _ = write!(
            content_types,
            r#"  <Override PartName="/{path}" ContentType="{ct}"/>"#
        );
    }
    content_types.push_str("</Types>");

    let core_rel = if has_core {
        r#"<Relationship Id="rIdCore" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>"#
    } else {
        ""
    };
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdDoc" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
  {core_rel}
</Relationships>"#
    );

    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("[Content_Types].xml", opts).expect("ct");
        zw.write_all(content_types.as_bytes()).expect("ct write");
        zw.start_file("_rels/.rels", opts).expect("root rels");
        zw.write_all(root_rels.as_bytes()).expect("rels write");
        let rels_bytes = if doc_rels.trim().is_empty() {
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#
        } else {
            doc_rels
        };
        zw.start_file("word/_rels/document.xml.rels", opts)
            .expect("doc rels");
        zw.write_all(rels_bytes.as_bytes()).expect("doc rels write");
        for &(path, xml) in xml_parts {
            zw.start_file(path, opts).expect("part");
            zw.write_all(xml.as_bytes()).expect("part write");
        }
        for &(path, bytes) in raw_media {
            zw.start_file(path, opts).expect("media");
            zw.write_all(bytes).expect("media write");
        }
        zw.finish().expect("finish zip");
    }
    let (pkg, _warnings) =
        OoxmlPackage::from_bytes(&buf.into_inner(), &ResourceLimits::DEFAULT).expect("load pkg");
    pkg
}

fn read_odt_xml_entry(bytes: &[u8], entry: &str) -> String {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("open odt zip");
    let mut f = archive.by_name(entry).expect("missing odt entry");
    let mut out = String::new();
    std::io::Read::read_to_string(&mut f, &mut out).expect("utf8 xml");
    out
}

fn cell_style_props_for_text<'a>(content_xml: &'a str, cell_text: &str) -> &'a str {
    let cell_pos = content_xml
        .find(cell_text)
        .expect("cell text present in content.xml");
    let before = &content_xml[..cell_pos];
    let td_start = before
        .rfind("<table:table-cell ")
        .expect("table:table-cell opening tag");
    let tag = &before[td_start..];
    let attr = r#"table:style-name=""#;
    let s_start = tag.find(attr).expect("table:style-name") + attr.len();
    let s_end = tag[s_start..].find('"').expect("closing quote") + s_start;
    let style_name = &tag[s_start..s_end];
    let style_pat = format!(r#"<style:style style:name="{style_name}""#);
    let st_pos = content_xml.find(&style_pat).expect("cell style def");
    let st_end = content_xml[st_pos..]
        .find("</style:style>")
        .expect("closing style:style")
        + st_pos;
    &content_xml[st_pos..st_end]
}

fn assert_exported_odf_m20_features(odt_bytes: &[u8]) {
    let styles_odt = read_odt_xml_entry(odt_bytes, "styles.xml");
    let content_odt = read_odt_xml_entry(odt_bytes, "content.xml");
    assert!(content_odt.contains("<style:drop-cap"), "{content_odt}");
    assert!(content_odt.contains("Lorem ipsum"), "{content_odt}");
    assert!(
        styles_odt.contains(r##"fo:border-top="1.5pt solid #112233""##),
        "{styles_odt}"
    );
    assert!(
        styles_odt.contains(r##"fo:background-color="#fff8dc""##),
        "{styles_odt}"
    );
    assert!(
        styles_odt.contains("<text:linenumbering-configuration"),
        "{styles_odt}"
    );
    assert!(
        content_odt.contains(r#"text:number-lines="false""#),
        "{content_odt}"
    );
    assert!(
        styles_odt.contains(r#"fo:hyphenate="true""#),
        "{styles_odt}"
    );
    assert!(
        content_odt.contains(r#"fo:hyphenate="false""#),
        "{content_odt}"
    );
}

fn assert_reimported_m20_features(pkg: &rocx_store::OoxmlPackage) {
    use rocx_contracts::{DropCapMode, DropCapSpec, LineNumberRestart, LineNumberingSpec};
    use rocx_store::{read_drop_cap_spec, read_hyphenation_settings, read_section_line_numbering};

    let re_doc_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(pkg.main_part()).expect("serialize"))
            .expect("utf8");
    let re_settings_id = rocx_store::settings_part_id(pkg).expect("settings part id");
    let re_settings_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(pkg.part(&re_settings_id).expect("settings part"))
            .expect("serialize settings"),
    )
    .expect("utf8 settings");

    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .expect("body");
    let first_p = body
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("p"))
        .expect("first para");
    assert_eq!(
        read_drop_cap_spec(first_p),
        Some(DropCapSpec {
            mode: DropCapMode::Dropped,
            lines: 3,
            distance_twips: 144,
            char_count: 1,
            font_family: Some("Georgia".to_owned()),
        })
    );

    let re_sect_pr = body
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("sectPr"))
        .expect("sectPr");
    let re_pg_borders = re_sect_pr
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("pgBorders"))
        .expect("pgBorders");
    for edge in ["top", "left", "bottom", "right"] {
        let edge_el = re_pg_borders
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml(edge))
            .expect("border edge");
        assert_eq!(edge_el.wml_attr("val"), Some("single"));
        assert_eq!(edge_el.wml_attr("sz"), Some("12"));
        assert_eq!(edge_el.wml_attr("space"), Some("24"));
        assert_eq!(edge_el.wml_attr("color"), Some("112233"));
    }

    assert!(
        re_doc_xml.contains(r#"<w:background w:color="FFF8DC"/>"#),
        "{re_doc_xml}"
    );
    assert!(
        re_settings_xml.contains("<w:displayBackgroundShape/>"),
        "{re_settings_xml}"
    );
    assert_eq!(
        read_section_line_numbering(pkg, None),
        Some(LineNumberingSpec {
            count_by: 5,
            start: 1,
            distance_twips: Some(360),
            restart: LineNumberRestart::NewPage,
        })
    );
    assert!(
        re_doc_xml.contains("<w:suppressLineNumbers/>"),
        "{re_doc_xml}"
    );

    let hyph = read_hyphenation_settings(pkg);
    assert!(hyph.auto_hyphenation);
    assert_eq!(hyph.consecutive_hyphen_limit, 3);
    assert_eq!(hyph.min_leading_chars, 3);
    assert_eq!(hyph.min_trailing_chars, 3);
    assert_eq!(
        hyph.validate(),
        Ok(()),
        "reimported HyphenationSettings must validate: {hyph:?}"
    );
    assert!(
        re_doc_xml.contains("<w:suppressAutoHyphens/>"),
        "{re_doc_xml}"
    );
}

mod bookmarks_omml_loss;
mod xml_sanitize_escape;

#[test]
fn odt_export_rejects_excessive_grid_before_and_grid_after_without_oom() {
    for attr_xml in [
        r#"<w:gridBefore w:val="1000000000"/>"#,
        r#"<w:gridAfter w:val="1000000000"/>"#,
    ] {
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:tbl>
      <w:tr>
        <w:trPr>{attr_xml}</w:trPr>
        <w:tc><w:p><w:r><w:t>x</w:t></w:r></w:p></w:tc>
      </w:tr>
    </w:tbl>
  </w:body>
</w:document>"#
        );
        let pkg = build_test_package(&[("word/document.xml", &doc_xml)], "", &[]);
        let err = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect_err("extreme gridBefore/gridAfter must be rejected");
        assert!(
            matches!(err, IoError::LimitExceeded(_)),
            "expected LimitExceeded for {attr_xml}, got {err:?}"
        );
    }
}
