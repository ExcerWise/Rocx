use rocx_commands::{CommandRequest, DocumentSelection, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use rocx_layout::CaretPosition;
use rocx_store::StoryScope;
use serde_json::json;

use super::build_a11y_document_snapshot;

fn build_structural_a11y_test_session() -> EditorSession {
    use std::io::Cursor;

    use image::{ImageBuffer, ImageFormat, Rgba};
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_NUMBERING,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
        write_zip_deterministic,
    };

    let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";
    let adec_ns = "http://schemas.microsoft.com/office/drawing/2017/decorative";
    let dec_uri = "{C183D7F6-B498-43B3-948B-1728B52AA6E4}";

    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
              <w:body>
                <w:p>
                  <w:pPr><w:pStyle w:val="Heading2"/></w:pPr>
                  <w:r><w:t>Section 😀 Title</w:t></w:r>
                </w:p>
                <w:p>
                  <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                  <w:r><w:t>Bullet one</w:t></w:r>
                </w:p>
                <w:p>
                  <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                  <w:r><w:t>Bullet two</w:t></w:r>
                </w:p>
                <w:tbl>
                  <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>R0C0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R0C1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R0C2</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>R1C0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p>
                  <w:hyperlink r:id="rIdLink"><w:r><w:t>Visit</w:t></w:r></w:hyperlink>
                  <w:r><w:t xml:space="preserve"> </w:t></w:r>
                  <w:r>
                    <w:drawing>
                      <wp:inline distT="0" distB="0" distL="0" distR="0">
                        <wp:extent cx="457200" cy="457200"/>
                        <wp:docPr id="1" name="ChartImg" descr="Chart"/>
                        <a:graphic><a:graphicData uri="{pic_ns}"><pic:pic><pic:blipFill><a:blip r:embed="rIdImg"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>
                      </wp:inline>
                    </w:drawing>
                  </w:r>
                  <w:r>
                    <w:drawing>
                      <wp:inline distT="0" distB="0" distL="0" distR="0">
                        <wp:extent cx="457200" cy="457200"/>
                        <wp:docPr id="2" name="SpacerImg" descr="Spacer">
                          <a:extLst><a:ext uri="{dec_uri}"><adec:decorative xmlns:adec="{adec_ns}" val="1"/></a:ext></a:extLst>
                        </wp:docPr>
                        <a:graphic><a:graphicData uri="{pic_ns}"><pic:pic><pic:blipFill><a:blip r:embed="rIdImg"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>
                      </wp:inline>
                    </w:drawing>
                  </w:r>
                </w:p>
                <w:sectPr>
                  <w:pgSz w:w="12240" w:h="15840"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:rPr><w:sz w:val="22"/></w:rPr></w:style>
              <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            </w:styles>"#
    );
    let num_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:abstractNumId="1"/></w:num></w:numbering>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/><Relationship Id="rIdImg" Type="{REL_TYPE_IMAGE}" Target="media/p.png"/><Relationship Id="rIdLink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org" TargetMode="External"/></Relationships>"#
    );
    let mut png_buf = Cursor::new(Vec::new());
    ImageBuffer::<Rgba<u8>, Vec<u8>>::new(8, 8)
        .write_to(&mut png_buf, ImageFormat::Png)
        .expect("png");
    let png_bytes = png_buf.into_inner();
    let entries = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/numbering.xml".to_owned(), num_xml.as_bytes()),
        ("word/media/p.png".to_owned(), png_bytes.as_slice()),
    ];
    let zip = write_zip_deterministic(&entries).unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let body_paras = session.store().body().index().paragraphs().to_vec();
    let part_id = session.package().main_part_id().clone();
    // "Section 😀 Title": "Section " = 8 UTF-16 units, "😀" = 2 UTF-16 units -> offset 10 = scalar index 9.
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: body_paras[0],
                    utf16_offset: 8,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: body_paras[0],
                    utf16_offset: 10,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
}

fn assert_single_parent_invariant(
    sink: &super::MockA11ySubtreeSink,
) -> std::collections::BTreeMap<accesskit::NodeId, &accesskit::Node> {
    use std::collections::{BTreeMap, BTreeSet};

    let mut node_by_id = BTreeMap::new();
    for (id, node) in &sink.nodes {
        assert!(
            node_by_id.insert(*id, node).is_none(),
            "duplicate NodeId emitted: {id:?}"
        );
    }
    let mut parent_counts: BTreeMap<accesskit::NodeId, usize> = BTreeMap::new();
    for cid in sink.parent.children() {
        *parent_counts.entry(*cid).or_default() += 1;
    }
    for (_, node) in &sink.nodes {
        for cid in node.children() {
            *parent_counts.entry(*cid).or_default() += 1;
        }
    }
    let expected_ids: BTreeSet<accesskit::NodeId> = node_by_id.keys().copied().collect();
    let parented_ids: BTreeSet<accesskit::NodeId> = parent_counts.keys().copied().collect();
    assert_eq!(parented_ids, expected_ids);
    for (id, count) in &parent_counts {
        assert_eq!(*count, 1, "node {id:?} must have single parent");
    }
    node_by_id
}

fn assert_table_2x3_roles(
    table: &accesskit::Node,
    node_by_id: &std::collections::BTreeMap<accesskit::NodeId, &accesskit::Node>,
) {
    use accesskit::Role;

    assert_eq!(table.role(), Role::Table);
    assert_eq!(table.row_count(), Some(2));
    assert_eq!(table.column_count(), Some(3));
    assert_eq!(table.children().len(), 2);
    for (r_idx, row_id) in table.children().iter().enumerate() {
        let row = node_by_id[row_id];
        assert_eq!(row.role(), Role::Row);
        assert_eq!(row.row_index(), Some(r_idx));
        assert_eq!(row.children().len(), 3);
        for (c_idx, cell_id) in row.children().iter().enumerate() {
            let cell = node_by_id[cell_id];
            assert_eq!(cell.role(), Role::Cell);
            assert_eq!(cell.row_index(), Some(r_idx));
            assert_eq!(cell.column_index(), Some(c_idx));
            let cell_para = node_by_id[&cell.children()[0]];
            assert_eq!(cell_para.role(), Role::Paragraph);
            assert_eq!(node_by_id[&cell_para.children()[0]].role(), Role::TextRun);
        }
    }
}

fn assert_live_region_props(
    priority: super::A11yLivePriority,
    text: &str,
    expected_role: accesskit::Role,
    expected_live: accesskit::Live,
    expected_label: Option<&str>,
) {
    use accesskit::Node;
    use gpui_kit::Element;

    use super::A11yLiveRegionElement;

    let el = A11yLiveRegionElement::new(priority, text);
    assert!(el.id().is_some());
    assert_eq!(el.a11y_role(), Some(expected_role));
    let mut node = Node::new(expected_role);
    el.write_a11y_info(&mut node);
    assert_eq!(node.live(), Some(expected_live));
    assert!(node.is_live_atomic());
    assert_eq!(node.label(), expected_label);
}

mod translate_shifts_runs;
