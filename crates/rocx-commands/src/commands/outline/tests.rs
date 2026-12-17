use rocx_contracts::{CommandId, ControlErrorCode, ResourceLimits};
use rocx_layout::CaretPosition;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlNode, OoxmlPackage,
    REL_TYPE_FOOTER, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS,
    StoryScope, WML_NS, project_final_paragraph_text, write_zip_deterministic,
};
use serde_json::json;

use super::{compute_outline_subtree_range, heading_level_from_style_label};
use crate::commands::formatting::build_cascade;
use crate::commands::outline::build_style_heading_fallbacks;
use crate::{CommandRequest, DocumentSelection, EditorSession, SessionConfig, slot_state};

fn cmd(id: &str) -> CommandId {
    CommandId::new(id).expect("valid CommandId")
}

fn pkg_with_footer(body_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading8"><w:name w:val="heading 8"/><w:pPr><w:outlineLvl w:val="7"/></w:pPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading9"><w:name w:val="heading 9"/><w:pPr><w:outlineLvl w:val="8"/></w:pPr></w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let footer =
        format!(r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Footer</w:t></w:r></w:p></w:ftr>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:footerReference w:type="default" r:id="rId3"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/footer1.xml".to_owned(), footer.as_bytes()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open")
        .0
}

fn body_paras(session: &EditorSession) -> Vec<rocx_contracts::NodeId> {
    session.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::Paragraph)
        .map(|p| p.id)
        .collect()
}

fn select(session: &mut EditorSession, pid: rocx_contracts::NodeId) {
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: pid,
                utf16_offset: 0,
            },
        ))
        .unwrap();
}

#[test]
fn outline_edge_cases_cover_normal_promotion_level_bounds_and_non_body_stories() {
    assert_eq!(heading_level_from_style_label("Heading1"), Some(1));
    assert_eq!(heading_level_from_style_label("heading 9"), Some(9));
    assert_eq!(heading_level_from_style_label("Heading10"), None);
    assert_eq!(heading_level_from_style_label("Normal"), None);

    let pkg = pkg_with_footer(
        r#"
            <w:p><w:r><w:t>Leading Body</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>H2 First</w:t></w:r></w:p>
            <w:p><w:r><w:t>Trailing Body</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading8"/></w:pPr><w:r><w:t>H8</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading9"/></w:pPr><w:r><w:t>H9</w:t></w:r></w:p>
            "#,
    );
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let ids = body_paras(&session);

    // Out-of-bounds anchor index returns None.
    let body_el = session.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    assert_eq!(
        compute_outline_subtree_range(
            body_el,
            99,
            &build_cascade(&session),
            &build_style_heading_fallbacks(session.package())
        ),
        None
    );

    // Promoting leading body text (no preceding heading) promotes to Heading1.
    select(&mut session, ids[0]);
    assert!(slot_state(&session, "outline.promote").enabled);
    assert!(!slot_state(&session, "outline.demote").enabled);
    assert!(!slot_state(&session, "outline.demoteToBody").enabled);
    session
        .execute_command(CommandRequest::new(cmd("outline.promote"), json!({})))
        .unwrap();
    // Now ids[0] is Heading1; promoting again must reject at outermostLevel.
    assert!(!slot_state(&session, "outline.promote").enabled);
    let err = session
        .execute_command(CommandRequest::new(cmd("outline.promote"), json!({})))
        .unwrap_err();
    assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);

    // Promoting Trailing Body (preceded by Heading2) promotes to Heading2.
    select(&mut session, ids[2]);
    session
        .execute_command(CommandRequest::new(cmd("outline.promote"), json!({})))
        .unwrap();
    // Demoting Heading8 -> Heading9, then rejecting demote on Heading9.
    select(&mut session, ids[3]);
    session
        .execute_command(CommandRequest::new(cmd("outline.demote"), json!({})))
        .unwrap();
    assert!(!slot_state(&session, "outline.demote").enabled);
    select(&mut session, ids[4]);
    assert!(!slot_state(&session, "outline.demote").enabled);
    assert!(
        session
            .execute_command(CommandRequest::new(cmd("outline.demote"), json!({})))
            .is_err()
    );

    // Body paragraph single-block moveUp / moveDown works and tracks cursor.
    session
        .execute_command(CommandRequest::new(cmd("outline.demoteToBody"), json!({})))
        .unwrap();
    let noop_demote = session
        .execute_command(CommandRequest::new(cmd("outline.demoteToBody"), json!({})))
        .unwrap();
    assert!(!noop_demote.changed);

    session
        .execute_command(CommandRequest::new(cmd("outline.moveUp"), json!({})))
        .unwrap();
    let texts: Vec<String> = body_paras(&session)
        .into_iter()
        .map(|id| {
            let el =
                rocx_store::ops::find_element_in_part(session.package().main_part(), id).unwrap();
            project_final_paragraph_text(el)
        })
        .collect();
    assert_eq!(texts[3], "H9");
    assert_eq!(texts[4], "H8");

    // Header/Footer story rejects outline commands cleanly.
    let ftr_scope = StoryScope::HeaderFooter {
        rel_id: "rId3".to_owned(),
    };
    let ftr_part = session
        .package()
        .part(&rocx_contracts::PartId::new("word/footer1.xml").unwrap())
        .unwrap();
    let ftr_p = ftr_part.root.children[0].as_element().unwrap().id;
    session
        .set_selection(DocumentSelection::collapsed(
            ftr_scope,
            CaretPosition {
                part_id: rocx_contracts::PartId::new("word/footer1.xml").unwrap(),
                paragraph_id: ftr_p,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    assert!(!slot_state(&session, "outline.promote").enabled);
    assert!(
        session
            .execute_command(CommandRequest::new(cmd("outline.promote"), json!({})))
            .is_err()
    );
}
