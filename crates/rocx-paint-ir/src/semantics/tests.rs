use rocx_store::OoxmlPackage;

use super::{
    CachedParagraphText, PdfBlockRole, can_merge_cmd_ranges, heading_level_from_style_label,
    outline_lvl_to_heading, validate_link_target,
};

#[test]
fn semantic_helpers_cover_headings_links_utf16_surrogates_and_range_merging() {
    assert_eq!(outline_lvl_to_heading(0), Some(1));
    assert_eq!(outline_lvl_to_heading(5), Some(6));
    assert_eq!(outline_lvl_to_heading(9), None);
    assert_eq!(heading_level_from_style_label("Heading 2"), Some(2));
    assert_eq!(heading_level_from_style_label("heading7"), None);

    let bm = validate_link_target("#sec1").expect("bookmark");
    assert!(bm.1);
    assert!(validate_link_target("#").is_none());
    let http = validate_link_target("https://example.com").expect("https link");
    assert!(!http.1);
    assert!(validate_link_target("javascript:alert(1)").is_none());

    assert!(can_merge_cmd_ranges(&Some(0..3), &Some(3..5)));
    assert!(!can_merge_cmd_ranges(&Some(0..3), &Some(4..5)));
    assert!(!can_merge_cmd_ranges(&None, &Some(0..1)));

    let cached = CachedParagraphText::from_str("A😀B".to_owned());
    assert_eq!(cached.utf16_slice_to_bytes(1, 2), Some((1, 5)));
    assert_eq!(cached.utf16_slice_to_bytes(3, 1), Some((5, 6)));
    assert_eq!(cached.utf16_slice_to_bytes(99, 1), None);
    assert_eq!(cached.utf16_slice_to_bytes(0, 0), None);
    assert_ne!(PdfBlockRole::Heading(1), PdfBlockRole::Paragraph);

    let pkg = OoxmlPackage::new_blank();
    assert!(!super::index_part_elements(&pkg.main_part().root).is_empty());
}

#[test]
fn semantic_index_reaches_paragraphs_after_large_non_text_prefix() {
    use rocx_store::OoxmlNode;
    let pkg = OoxmlPackage::new_blank();
    let root = &pkg.main_part().root;
    let body = root
        .children
        .iter()
        .find_map(OoxmlNode::as_element)
        .unwrap();
    let paragraph = body
        .children
        .iter()
        .find_map(OoxmlNode::as_element)
        .unwrap();
    let filler = body.children.last().unwrap().clone();
    // The root precedes these siblings in the walk. Exercise targets
    // immediately before, at and after the former 250,000-node cutoff.
    let mut children = vec![filler; 249_997];
    for id in 249_999..=250_001 {
        let mut marker = paragraph.clone();
        std::sync::Arc::make_mut(&mut marker).id = rocx_contracts::NodeId(id);
        children.push(OoxmlNode::Element(marker));
    }
    let expanded = body.clone().with_children(children);
    let index = super::index_part_elements(&expanded);
    assert_eq!(
        index.keys().copied().collect::<Vec<_>>(),
        [249_999, 250_000, 250_001]
    );
}

#[test]
fn drawing_semantics_switches_between_figure_and_artifact_on_decorative_flag() {
    use std::sync::Arc;

    use rocx_contracts::{NodeId, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, OoxmlPackage, WarningCollector, build_ooxml_part, ensure_part,
        read_xml_bounded,
    };

    use super::SemanticCollector;

    let blank = OoxmlPackage::new_blank();
    let mut pkg = blank;
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
                        xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
                        xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                        xmlns:adec="http://schemas.microsoft.com/office/drawing/2017/decorative">
              <w:body>
                <w:p>
                  <w:r>
                    <w:drawing>
                      <wp:inline>
                        <wp:extent cx="457200" cy="457200"/>
                        <wp:docPr id="1" name="TitlePic" title="Fallback Title"/>
                      </wp:inline>
                    </w:drawing>
                  </w:r>
                  <w:r>
                    <w:drawing>
                      <wp:inline>
                        <wp:extent cx="457200" cy="457200"/>
                        <wp:docPr id="2" name="DecoPic" descr="Ignored">
                          <a:extLst><a:ext uri="{C183D7F6-B498-43B3-948B-1728B52AA6E4}"><adec:decorative val="1"/></a:ext></a:extLst>
                        </wp:docPr>
                      </wp:inline>
                    </w:drawing>
                  </w:r>
                </w:p>
              </w:body>
            </w:document>"#;
    let mut warnings = WarningCollector::new(8);
    let raw = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let part = build_ooxml_part(
        pkg.main_part_id().clone(),
        CONTENT_TYPE_DOCUMENT_MAIN,
        &raw,
        &mut warnings,
    )
    .unwrap();
    ensure_part(&mut pkg, part).unwrap();

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(fonts);
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let collector = SemanticCollector::new(&layout, &pkg);
    let part_id = pkg.main_part_id().clone();

    let mut drawing_ids = Vec::new();
    let mut stack = vec![&pkg.main_part().root];
    while let Some(el) = stack.pop() {
        if el.is_wml("drawing") {
            drawing_ids.push(el.id);
        }
        for child in el.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    assert_eq!(drawing_ids.len(), 2);
    assert_eq!(
        collector.drawing_semantics(&part_id, drawing_ids[0]),
        (PdfBlockRole::Figure, Some(Arc::from("Fallback Title")))
    );
    assert_eq!(
        collector.drawing_semantics(&part_id, drawing_ids[1]),
        (PdfBlockRole::Artifact, None)
    );
    assert_eq!(
        collector.drawing_semantics(&part_id, NodeId(999_999)),
        (PdfBlockRole::Figure, None)
    );
}
