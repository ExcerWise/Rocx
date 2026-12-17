use rocx_commands::{CommandRequest, DocumentSelection, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use rocx_layout::CaretPosition;
use rocx_store::StoryScope;
use serde_json::json;

use super::build_a11y_document_snapshot;

#[test]
fn translate_by_shifts_runs_and_blocks_to_match_rebuilt_origin() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Intro paragraph" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 1, "cols": 2 }),
        ))
        .unwrap();
    let layout = session.ensure_layout().expect("layout").clone();
    let origin_a = (12.0, 24.0);
    let dx = 18.0;
    let dy = -36.0;
    let origin_b = (origin_a.0 + dx, origin_a.1 + dy);

    let mut translated = build_a11y_document_snapshot(&session, &layout, &[0], None, origin_a);
    translated.translate_by(dx as f32, dy as f32);
    let rebuilt = build_a11y_document_snapshot(&session, &layout, &[0], None, origin_b);

    assert_eq!(translated, rebuilt);
}

#[test]
fn a11y_snapshot_projects_visible_paragraphs_and_selection_into_text_run_ranges() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello 😀 world" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.splitParagraph").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Second line" }),
        ))
        .unwrap();

    let paras = session.store().body().index().paragraphs().to_vec();
    let part_id = session.store().body().target_part_id().clone();
    assert_eq!(paras.len(), 2);

    // Select from after emoji (`"Hello 😀"` -> UTF-16 offset 8, scalar index 7!) to `"Sec"` (UTF-16 3, scalar 3).
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 8,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: paras[1],
                    utf16_offset: 3,
                },
            )
            .unwrap(),
        )
        .unwrap();

    let _ = session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap().clone();
    let snap = build_a11y_document_snapshot(&session, &layout, &[0], None, (0.0, 0.0));
    assert_eq!(snap.runs.len(), 2);

    for run in &snap.runs {
        let sum_bytes: usize = run.character_lengths.iter().map(|&n| usize::from(n)).sum();
        assert_eq!(sum_bytes, run.utf8_text.len());
    }
    assert_eq!(
        snap.runs[0].character_lengths[6], 4,
        "emoji must be 4 UTF-8 bytes"
    );
    assert_eq!(snap.runs[0].character_lengths.len(), 13);

    let sel = snap.selection.expect("visible selection");
    assert_eq!(sel.anchor_run_index, 0);
    assert_eq!(sel.anchor_char_index, 7);
    assert_eq!(sel.focus_run_index, 1);
    assert_eq!(sel.focus_char_index, 3);
}

#[test]
fn a11y_snapshot_projects_all_markup_and_original_text_and_selection() {
    use rocx_contracts::{MarkupViewMode, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, OoxmlPackage, WarningCollector, build_ooxml_part, ensure_part,
        read_xml_bounded,
    };

    let blank = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut pkg = blank.package().clone();
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">Hi </w:t></w:r>
                  <w:del w:id="1" w:author="A" w:date="2026-11-22T00:00:00Z"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del>
                  <w:ins w:id="2" w:author="B" w:date="2026-11-22T00:00:00Z"><w:r><w:t>new 😀</w:t></w:r></w:ins>
                </w:p>
              </w:body>
            </w:document>"#;
    let mut warnings = WarningCollector::new(16);
    let raw_doc = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::default()).unwrap();
    let part = build_ooxml_part(
        pkg.main_part_id().clone(),
        CONTENT_TYPE_DOCUMENT_MAIN,
        &raw_doc,
        &mut warnings,
    )
    .unwrap();
    ensure_part(&mut pkg, part).unwrap();
    let bytes = pkg.to_bytes().unwrap();
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

    let mut session =
        EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    // AllMarkup: "Hi old new 😀" (len = 13 UTF-16 units, 12 Unicode scalars).
    session.set_markup_mode(MarkupViewMode::AllMarkup);
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 3, // start of "old "
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 13, // after "new 😀"
                },
            )
            .unwrap(),
        )
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout_all = session.cached_layout().unwrap().clone();
    let snap_all = build_a11y_document_snapshot(&session, &layout_all, &[0], None, (0.0, 0.0));
    assert_eq!(snap_all.runs[0].utf8_text, "Hi old new 😀");
    let sel_all = snap_all.selection.expect("AllMarkup selection");
    assert_eq!(sel_all.anchor_char_index, 3);
    assert_eq!(sel_all.focus_char_index, 12);

    // NoMarkup: "Hi new 😀" (len = 9 UTF-16 units, 8 Unicode scalars).
    session.set_markup_mode(MarkupViewMode::NoMarkup);
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 3, // start of "new "
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 9, // after "new 😀"
                },
            )
            .unwrap(),
        )
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout_no = session.cached_layout().unwrap().clone();
    let snap_no = build_a11y_document_snapshot(&session, &layout_no, &[0], None, (0.0, 0.0));
    assert_eq!(snap_no.runs[0].utf8_text, "Hi new 😀");
    let sel_no = snap_no.selection.expect("NoMarkup selection");
    assert_eq!(sel_no.anchor_char_index, 3);
    assert_eq!(sel_no.focus_char_index, 8);

    // Original: "Hi old " (len = 7 UTF-16 units, 7 Unicode scalars).
    session.set_markup_mode(MarkupViewMode::Original);
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 3, // start of "old "
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 7, // after "old "
                },
            )
            .unwrap(),
        )
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout_orig = session.cached_layout().unwrap().clone();
    let snap_orig = build_a11y_document_snapshot(&session, &layout_orig, &[0], None, (0.0, 0.0));
    assert_eq!(snap_orig.runs[0].utf8_text, "Hi old ");
    let sel_orig = snap_orig.selection.expect("Original selection");
    assert_eq!(sel_orig.anchor_char_index, 3);
    assert_eq!(sel_orig.focus_char_index, 7);
}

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

#[test]
fn a11y_structural_tree_emits_headings_lists_tables_links_and_omits_decorative_images() {
    use accesskit::Role;

    use super::{A11yBlockNode, MockA11ySubtreeSink, emit_canvas_a11y_children_into};

    let mut session = build_structural_a11y_test_session();
    let _ = session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap().clone();
    let snap = build_a11y_document_snapshot(&session, &layout, &[0], None, (0.0, 0.0));
    assert!(matches!(
        snap.blocks.first(),
        Some(A11yBlockNode::Heading { level: 2, .. })
    ));

    let mut sink = MockA11ySubtreeSink::new(accesskit::NodeId(100), Role::TextInput);
    emit_canvas_a11y_children_into(&snap, 1.0, &mut sink);
    let node_by_id = assert_single_parent_invariant(&sink);

    let top_ids = sink.parent.children();
    let heading = node_by_id[&top_ids[0]];
    assert_eq!(heading.role(), Role::Heading);
    assert_eq!(heading.level(), Some(2));
    let heading_run_id = heading.children()[0];
    assert_eq!(
        node_by_id[&heading_run_id].value(),
        Some("Section 😀 Title")
    );

    let list = node_by_id[&top_ids[1]];
    assert_eq!(list.role(), Role::List);
    assert_eq!(list.children().len(), 2);
    for item_id in list.children() {
        let item = node_by_id[item_id];
        assert_eq!(item.role(), Role::ListItem);
        assert_eq!(node_by_id[&item.children()[0]].role(), Role::TextRun);
    }

    assert_table_2x3_roles(node_by_id[&top_ids[2]], &node_by_id);

    let para = node_by_id[&top_ids[3]];
    assert_eq!(para.role(), Role::Paragraph);
    let para_children: Vec<&accesskit::Node> =
        para.children().iter().map(|id| node_by_id[id]).collect();
    let images: Vec<_> = para_children
        .iter()
        .filter(|n| n.role() == Role::Image)
        .collect();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].label(), Some("Chart"));
    let link = para_children
        .iter()
        .find(|n| n.role() == Role::Link)
        .expect("Visit link");
    assert_eq!(link.label(), Some("Visit"));
    assert_eq!(link.url(), Some("https://example.org"));
    assert!(!sink.nodes.iter().any(|(_, n)| n.label() == Some("Spacer")));

    let sel = sink.parent.text_selection().expect("parent text selection");
    assert_eq!(sel.anchor.node, heading_run_id);
    assert_eq!(sel.anchor.character_index, 8);
    assert_eq!(sel.focus.node, heading_run_id);
    assert_eq!(sel.focus.character_index, 9);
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

#[test]
fn a11y_live_announcer_routes_polite_and_assertive_events_without_spam() {
    use accesskit::{Live, Role};

    use super::{A11yLiveAnnouncer, A11yLivePriority};

    let mut announcer = A11yLiveAnnouncer::new();
    assert_eq!(announcer.sequence(), 0);
    assert_eq!(
        announcer.announce(A11yLivePriority::Polite, "Bold on"),
        Some(1)
    );
    assert_eq!(
        announcer.announce(A11yLivePriority::Polite, "Bold on"),
        None
    );
    assert_eq!(announcer.announce(A11yLivePriority::Polite, "   "), None);
    assert_eq!(
        announcer.announce(A11yLivePriority::Polite, "View: Web Layout"),
        Some(2)
    );
    assert_eq!(
        announcer.announce(A11yLivePriority::Polite, "Bold on"),
        Some(3)
    );
    assert_eq!(
        announcer.announce(A11yLivePriority::Assertive, "Document is read-only"),
        Some(4)
    );
    assert_eq!(
        announcer.announce(A11yLivePriority::Assertive, "Document is read-only"),
        None
    );
    assert_eq!(announcer.sequence(), 4);
    assert_eq!(
        announcer.active_text(A11yLivePriority::Polite),
        Some("Bold on")
    );
    assert_eq!(
        announcer.active_text(A11yLivePriority::Assertive),
        Some("Document is read-only")
    );

    assert_live_region_props(
        A11yLivePriority::Polite,
        "Bold on",
        Role::Status,
        Live::Polite,
        Some("Bold on"),
    );
    assert_live_region_props(
        A11yLivePriority::Assertive,
        "Document is read-only",
        Role::Alert,
        Live::Assertive,
        Some("Document is read-only"),
    );
    assert_live_region_props(
        A11yLivePriority::Polite,
        "",
        Role::Status,
        Live::Polite,
        None,
    );
}

#[test]
fn workspace_a11y_tracker_announces_banners_errors_views_tracking_find_and_toggles() {
    use rocx_contracts::DocumentViewMode;
    use rocx_i18n::Locale;
    use rocx_recovery::DocumentId;

    use super::{
        A11yLiveAnnouncer, A11yLivePriority, WorkspaceA11yAnnouncementTracker,
        WorkspaceA11yObservation, format_toggle_announcement, toggle_feature_label_key,
    };

    let doc1 = DocumentId::new("test-doc-1").unwrap();
    let mut announcer = A11yLiveAnnouncer::new();
    let mut tracker = WorkspaceA11yAnnouncementTracker::new();

    // Initial render with one banner announces it Assertive once.
    let banners1 = vec![(1u8, "Tracked changes active".to_owned())];
    let base = WorkspaceA11yObservation {
        doc_id: &doc1,
        locale: Locale::En,
        view_mode: DocumentViewMode::PrintLayout,
        full_screen: false,
        track_revisions: false,
        banners: &banners1,
        status_banner: None,
        find_dialog_status: None,
        find_dialog_error: None,
        nav_find: None,
    };
    tracker.sync(&base, &mut announcer);
    assert_eq!(announcer.sequence(), 1);
    assert_eq!(
        announcer.active_text(A11yLivePriority::Assertive),
        Some("Tracked changes active")
    );

    // Re-render with identical state produces zero announcements.
    tracker.sync(&base, &mut announcer);
    assert_eq!(announcer.sequence(), 1);

    // View mode change + Track Changes toggle + Nav Find count -> Polite; Command error -> Assertive.
    let updated = WorkspaceA11yObservation {
        doc_id: &doc1,
        locale: Locale::En,
        view_mode: DocumentViewMode::WebLayout,
        full_screen: false,
        track_revisions: true,
        banners: &banners1,
        status_banner: Some("Cannot edit protected section"),
        find_dialog_status: None,
        find_dialog_error: None,
        nav_find: Some(("alpha", 1, 3)),
    };
    tracker.sync(&updated, &mut announcer);
    let polite_texts: Vec<&str> = announcer
        .recent_announcements(A11yLivePriority::Polite)
        .iter()
        .map(|a| a.text.as_str())
        .collect();
    assert_eq!(
        polite_texts,
        vec!["View: Web Layout", "Track Changes on", "Result 2 of 3"]
    );
    assert_eq!(
        announcer.active_text(A11yLivePriority::Assertive),
        Some("Cannot edit protected section")
    );

    // Formatting toggle helpers across bold/italic/underline/strike/sub/super.
    let bold_key = toggle_feature_label_key("text.bold").expect("bold key");
    assert_eq!(
        format_toggle_announcement(Locale::En, bold_key, true),
        "Bold on"
    );
    assert_eq!(
        format_toggle_announcement(Locale::En, bold_key, false),
        "Bold off"
    );
    assert!(toggle_feature_label_key("text.italic").is_some());
    assert!(toggle_feature_label_key("text.underline").is_some());
    assert!(toggle_feature_label_key("text.strike").is_some());
    assert!(toggle_feature_label_key("text.subscript").is_some());
    assert!(toggle_feature_label_key("text.superscript").is_some());
    assert_eq!(toggle_feature_label_key("edit.copy"), None);

    // Find/Replace dialog match count & error.
    let find_dlg_obs = WorkspaceA11yObservation {
        doc_id: &doc1,
        locale: Locale::En,
        view_mode: DocumentViewMode::WebLayout,
        full_screen: true,
        track_revisions: true,
        banners: &[],
        status_banner: None,
        find_dialog_status: Some("No results"),
        find_dialog_error: Some("Search text is empty"),
        nav_find: None,
    };
    tracker.sync(&find_dlg_obs, &mut announcer);
    assert_eq!(
        announcer.active_text(A11yLivePriority::Polite),
        Some("No results")
    );
    assert_eq!(
        announcer.active_text(A11yLivePriority::Assertive),
        Some("Search text is empty")
    );
}

#[test]
fn a11y_structural_tree_handles_merged_table_cells_and_floating_decorative_images() {
    use std::io::Cursor;

    use accesskit::Role;
    use image::{ImageBuffer, ImageFormat, Rgba};
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use super::{MockA11ySubtreeSink, emit_canvas_a11y_children_into};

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
                <w:tbl>
                  <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                  <w:tr>
                    <w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Span Header</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>Tall</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>R2C1</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p>
                  <w:r>
                    <w:drawing>
                      <wp:anchor behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1" simplePos="0" relativeHeight="1">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="457200" cy="457200"/>
                        <wp:wrapSquare wrapText="bothSides"/>
                        <wp:docPr id="1" name="FloatVis" descr="Floating Chart"/>
                        <a:graphic><a:graphicData uri="{pic_ns}"><pic:pic><pic:blipFill><a:blip r:embed="rIdImg"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>
                      </wp:anchor>
                    </w:drawing>
                  </w:r>
                  <w:r>
                    <w:drawing>
                      <wp:anchor behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1" simplePos="0" relativeHeight="2">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>914400</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="457200" cy="457200"/>
                        <wp:wrapSquare wrapText="bothSides"/>
                        <wp:docPr id="2" name="FloatDeco" descr="Hidden Float">
                          <a:extLst><a:ext uri="{dec_uri}"><adec:decorative xmlns:adec="{adec_ns}" val="true"/></a:ext></a:extLst>
                        </wp:docPr>
                        <a:graphic><a:graphicData uri="{pic_ns}"><pic:pic><pic:blipFill><a:blip r:embed="rIdImg"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>
                      </wp:anchor>
                    </w:drawing>
                  </w:r>
                </w:p>
              </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdImg" Type="{REL_TYPE_IMAGE}" Target="media/p.png"/></Relationships>"#
    );
    let mut png_buf = Cursor::new(Vec::new());
    ImageBuffer::<Rgba<u8>, Vec<u8>>::new(8, 8)
        .write_to(&mut png_buf, ImageFormat::Png)
        .unwrap();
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
        ("word/media/p.png".to_owned(), png_bytes.as_slice()),
    ];
    let zip = write_zip_deterministic(&entries).unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap().clone();
    let snap = build_a11y_document_snapshot(&session, &layout, &[0], None, (0.0, 0.0));
    let mut sink = MockA11ySubtreeSink::new(accesskit::NodeId(200), Role::TextInput);
    emit_canvas_a11y_children_into(&snap, 1.0, &mut sink);

    assert!(
        sink.nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Cell && n.column_span() == Some(2)),
        "merged cell must emit column_span = 2"
    );
    assert!(
        sink.nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Cell && n.row_span() == Some(2)),
        "vertically merged cell must emit row_span = 2"
    );
    let images: Vec<_> = sink
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::Image)
        .collect();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].1.label(), Some("Floating Chart"));
}

#[test]
fn toggle_feature_announcements_resolve_without_missing_keys_across_all_15_locales() {
    use rocx_i18n::Locale;

    use super::{format_toggle_announcement, toggle_feature_label_key};

    let slots = [
        "text.bold",
        "text.italic",
        "text.underline",
        "text.strike",
        "text.subscript",
        "text.superscript",
        "paragraph.listBullet",
        "paragraph.listOrdered",
        "view.ruler",
        "view.paragraphMarks",
        "view.styleSpotlight",
        "view.toggleStyleSpotlight",
    ];

    assert_eq!(Locale::ALL.len(), 15);
    for slot in slots {
        let feature_key = toggle_feature_label_key(slot)
            .unwrap_or_else(|| panic!("missing toggle_feature_label_key for slot `{slot}`"));
        for locale in Locale::ALL {
            for active in [true, false] {
                let msg = format_toggle_announcement(locale, feature_key, active);
                assert!(
                    !msg.trim().is_empty() && !msg.contains("??"),
                    "toggle announcement for `{slot}` (`{feature_key}`, active={active}) in {locale:?} produced missing/empty text: `{msg}`"
                );
            }
        }
    }
}

#[test]
fn toggle_announcement_slot_state_resolves_canonical_slot_and_toggle_style_spotlight() {
    use rocx_commands::{
        CommandRequest, EditorSession, SessionConfig, execute_slot, slot_descriptor,
    };
    use rocx_contracts::CommandId;
    use serde_json::json;

    use super::{
        build_toggle_slot_announcement, format_toggle_announcement, toggle_announcement_slot_spec,
    };
    use crate::chrome_router::HostChromeRouter;
    use crate::profile::DesktopSettings;
    use crate::state::DesktopChromeState;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());

    let all_supported = [
        "text.bold",
        "text.italic",
        "text.underline",
        "text.strike",
        "text.subscript",
        "text.superscript",
        "paragraph.listBullet",
        "paragraph.listOrdered",
        "view.ruler",
        "view.paragraphMarks",
        "view.styleSpotlight",
        "view.toggleStyleSpotlight",
    ];
    for id in all_supported {
        let (label_key, canonical_slot_id) =
            toggle_announcement_slot_spec(id).unwrap_or_else(|| panic!("missing spec for `{id}`"));
        assert!(
            slot_descriptor(canonical_slot_id).is_some(),
            "canonical slot `{canonical_slot_id}` for `{id}` must exist in SLOT_REGISTRY"
        );
        let st = HostChromeRouter::slot_state(&session, &chrome, canonical_slot_id);
        assert!(
            st.enabled,
            "canonical slot `{canonical_slot_id}` for `{id}` must be wired/enabled"
        );
        assert!(!label_key.is_empty());
    }
    assert_eq!(toggle_announcement_slot_spec("edit.copy"), None);
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "edit.copy"),
        None
    );

    // Executing canonical command `"view.toggleStyleSpotlight"` toggles Spotlight ON then OFF,
    // and both `"view.toggleStyleSpotlight"` and `"view.styleSpotlight"` announce accurately.
    let toggle_spotlight = || {
        CommandRequest::new(
            CommandId::new("view.toggleStyleSpotlight").unwrap(),
            json!({}),
        )
    };
    assert!(!session.show_style_spotlight());
    session.execute_command(toggle_spotlight()).unwrap();
    assert!(session.show_style_spotlight());
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "view.toggleStyleSpotlight").as_deref(),
        Some("Style Spotlight on")
    );
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "view.styleSpotlight").as_deref(),
        Some("Style Spotlight on")
    );

    session.execute_command(toggle_spotlight()).unwrap();
    assert!(!session.show_style_spotlight());
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "view.toggleStyleSpotlight").as_deref(),
        Some("Style Spotlight off")
    );
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "view.styleSpotlight").as_deref(),
        Some("Style Spotlight off")
    );

    // Verify host toggles (ruler, paragraph marks) and engine toggles (bold, lists).
    chrome.show_ruler = true;
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "view.ruler").as_deref(),
        Some("Horizontal ruler on")
    );
    chrome.show_ruler = false;
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "view.ruler").as_deref(),
        Some("Horizontal ruler off")
    );

    chrome.show_paragraph_marks = true;
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "view.paragraphMarks"),
        Some(format_toggle_announcement(
            session.locale(),
            "formattingBar.paragraphMarks",
            true
        ))
    );
    chrome.show_paragraph_marks = false;
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "view.paragraphMarks"),
        Some(format_toggle_announcement(
            session.locale(),
            "formattingBar.paragraphMarks",
            false
        ))
    );

    let toggle_bold = || CommandRequest::new(CommandId::new("text.bold").unwrap(), json!({}));
    session.execute_command(toggle_bold()).unwrap();
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "text.bold").as_deref(),
        Some("Bold on")
    );
    session.execute_command(toggle_bold()).unwrap();
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "text.bold").as_deref(),
        Some("Bold off")
    );

    execute_slot(&mut session, "paragraph.listBullet", None).unwrap();
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "paragraph.listBullet"),
        Some(format_toggle_announcement(
            session.locale(),
            "lists.bulletList",
            true
        ))
    );
    execute_slot(&mut session, "paragraph.listBullet", None).unwrap();
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "paragraph.listBullet"),
        Some(format_toggle_announcement(
            session.locale(),
            "lists.bulletList",
            false
        ))
    );
    execute_slot(&mut session, "paragraph.listOrdered", None).unwrap();
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "paragraph.listOrdered"),
        Some(format_toggle_announcement(
            session.locale(),
            "lists.numberedList",
            true
        ))
    );
    execute_slot(&mut session, "paragraph.listOrdered", None).unwrap();
    assert_eq!(
        build_toggle_slot_announcement(&session, &chrome, "paragraph.listOrdered"),
        Some(format_toggle_announcement(
            session.locale(),
            "lists.numberedList",
            false
        ))
    );
}
