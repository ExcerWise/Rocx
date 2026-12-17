use std::sync::Arc;

use kurbo::Point;
use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits, RevisionKind};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlNode, OoxmlPackage, REL_TYPE_COMMENTS,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, WML_NS, project_paragraph_for_markup_mode,
    write_zip_deterministic,
};

use super::{LayoutOptions, find_wml_child, layout_document_full};
use crate::model::{BlockBox, ParagraphBox};
use crate::query::{CaretPosition, HitTestScope, caret_at, hit_test};

fn bundled_measurer() -> ShapedTextMeasurer {
    let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    ShapedTextMeasurer::new(reg)
}

fn build_markup_pkg(doc_xml: &str, comments_xml: Option<&str>) -> OoxmlPackage {
    let mut ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let mut doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let mut entries = vec![
        ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
        ("word/styles.xml".to_owned(), styles.as_bytes().to_vec()),
    ];
    if let Some(comments) = comments_xml {
        ct.push_str(&format!(
            r#"<Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>"#
        ));
        entries.push(("word/comments.xml".to_owned(), comments.as_bytes().to_vec()));
    }
    ct.push_str("</Types>");
    doc_rels.push_str("</Relationships>");
    entries.push(("[Content_Types].xml".to_owned(), ct.into_bytes()));
    entries.push(("_rels/.rels".to_owned(), root_rels.into_bytes()));
    entries.push((
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    ));
    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn body_paras(layout: &crate::DocumentLayout) -> Vec<&ParagraphBox> {
    let mut out = Vec::new();
    for col in layout.pages[0].columns.iter() {
        for blk in col.blocks.iter() {
            if let BlockBox::Paragraph(p) = blk {
                out.push(p.as_ref());
            }
        }
    }
    out
}

fn layout_in_mode(
    pkg: &OoxmlPackage,
    measurer: &ShapedTextMeasurer,
    mode: MarkupViewMode,
) -> crate::model::DocumentLayout {
    layout_document_full(
        pkg,
        measurer,
        None,
        &LayoutOptions {
            markup_mode: mode,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .expect("layout for mode")
}

fn verify_all_markup_mode(pkg: &OoxmlPackage, measurer: &ShapedTextMeasurer) {
    let all_markup = layout_in_mode(pkg, measurer, MarkupViewMode::AllMarkup);
    let page_all = &all_markup.pages[0];
    let p0_all = body_paras(&all_markup)[0];
    let p1_all = body_paras(&all_markup)[1];
    assert_eq!(
        p0_all.utf16_len,
        "Keep added removed styled".encode_utf16().count() as u32
    );
    assert!(p0_all.lines[0].has_change_bar);
    assert!(p0_all.lines[0].change_bar_author_color.is_some());
    assert!(!p1_all.lines[0].has_change_bar);
    assert!(p0_all.lines[0].runs.iter().any(|r| {
        r.revision_decoration
            .is_some_and(|d| d.kind == RevisionKind::Insertion)
    }));
    assert!(p0_all.lines[0].runs.iter().any(|r| {
        r.revision_decoration
            .is_some_and(|d| d.kind == RevisionKind::Deletion)
    }));
    assert!(p0_all.lines[0].runs.iter().any(|r| {
        r.revision_decoration
            .is_some_and(|d| d.kind == RevisionKind::FormatChange)
    }));
    assert!(!page_all.comment_highlights.is_empty());
    assert!(
        page_all
            .comment_anchors
            .iter()
            .any(|a| a.comment_id == "1" && a.paragraph_id == p0_all.paragraph_id)
    );
    assert!(page_all.author_colors.contains_key("Alice"));
    assert!(page_all.author_colors.contains_key("Bob"));
}

fn verify_simple_and_original_modes(
    pkg: &OoxmlPackage,
    measurer: &ShapedTextMeasurer,
    p0_no: &ParagraphBox,
    clean_font: rocx_fonts::FontKey,
) {
    let simple_markup = layout_in_mode(pkg, measurer, MarkupViewMode::SimpleMarkup);
    let p0_simple = body_paras(&simple_markup)[0];
    assert_eq!(p0_simple.utf16_len, p0_no.utf16_len);
    assert_eq!(p0_simple.lines.len(), p0_no.lines.len());
    assert_eq!(p0_simple.lines[0].runs.len(), p0_no.lines[0].runs.len());
    assert!(p0_simple.lines[0].has_change_bar);
    assert!(
        p0_simple.lines[0]
            .runs
            .iter()
            .all(|r| r.revision_decoration.is_none())
    );
    assert!(
        simple_markup.pages[0]
            .comment_anchors
            .iter()
            .any(|a| a.comment_id == "1")
    );

    let original = layout_in_mode(pkg, measurer, MarkupViewMode::Original);
    let p0_orig = body_paras(&original)[0];
    assert_eq!(
        p0_orig.utf16_len,
        "Keep removed styled".encode_utf16().count() as u32
    );
    assert!(!p0_orig.lines[0].has_change_bar);
    assert!(
        p0_orig.lines[0]
            .runs
            .iter()
            .all(|r| r.revision_decoration.is_none())
    );
    assert!(original.pages[0].comment_highlights.is_empty());
    assert!(original.pages[0].comment_anchors.is_empty());
    let orig_styled_run = p0_orig.lines[0].runs.last().expect("original styled run");
    assert_eq!(orig_styled_run.font_key, clean_font);
    assert!(!orig_styled_run.synthesis.faux_bold);
}

mod bidi_paragraph_left;
mod compat_spacing_flags;
mod markup_modes_produce;
mod master_subdoc_placeholder;
mod word_authored_paragraph;
