use rocx_contracts::{AuthorIdentity, PartId, ResourceLimits, RevisionKind};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, DocumentProtectionEdit, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement,
    OoxmlNode, OoxmlPackage, OoxmlProperty, REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, StoreRejection, TreePackageStore, WML_NS,
    ops::find_element_in_part, project_final_paragraph_text, read_tracking_settings,
    write_zip_deterministic,
};

use super::{TrackedAuthoringConfig, TrackedAuthoringEngine};
use crate::error::ReviewError;
use crate::inventory::RevisionInventory;
use crate::limits::MAX_AUTHOR_NAME_BYTES;

fn build_pkg(body_xml: &str, settings_xml: &str, header_xml: Option<&str>) -> OoxmlPackage {
    let mut ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    let mut doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    if header_xml.is_some() {
        ct.push_str(&format!(
            r#"<Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>"#
        ));
    }
    ct.push_str("</Types>");
    doc_rels.push_str("</Relationships>");
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_xml =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{settings_xml}</w:settings>"#);
    let mut entries = vec![
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ];
    if let Some(hdr) = header_xml {
        entries.push(("word/header1.xml".to_owned(), hdr.as_bytes()));
    }
    let bytes = write_zip_deterministic(&entries).unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn cfg(name: &str) -> TrackedAuthoringConfig {
    TrackedAuthoringConfig {
        author: AuthorIdentity::new(name, None).unwrap(),
        date_override: Some("2026-11-22T09:55:00Z".to_owned()),
    }
}

fn subtree_has_local(elem: &OoxmlElement, local: &str) -> bool {
    if elem.is_wml(local) {
        return true;
    }
    elem.children.iter().any(|c| match c {
        OoxmlNode::Element(ce) => subtree_has_local(ce, local),
        OoxmlNode::Text(_) => false,
    })
}

fn has_nested_del_inside_ins(elem: &OoxmlElement) -> bool {
    fn walk(node: &OoxmlElement, in_ins: bool) -> bool {
        let now_in_ins = in_ins || node.is_wml("ins");
        if in_ins && (node.is_wml("del") || node.is_wml("delText")) {
            return true;
        }
        node.children.iter().any(|c| match c {
            OoxmlNode::Element(ce) => walk(ce, now_in_ins),
            OoxmlNode::Text(_) => false,
        })
    }
    walk(elem, false)
}

fn verify_protection_and_locked_sdt(body_id: &PartId, alice: &TrackedAuthoringConfig) {
    let mut ro_store = TreePackageStore::new(build_pkg(
        "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
        None,
    ));
    let ro_p = ro_store.body().index().paragraphs()[0];
    let err_ro = TrackedAuthoringEngine::insert_text(&mut ro_store, body_id, ro_p, 0, "X", alice)
        .unwrap_err();
    assert_eq!(
        err_ro,
        ReviewError::ProtectedDocument(DocumentProtectionEdit::ReadOnly)
    );
    assert_eq!(err_ro.disabled_reason_key(), Some("disabledReason.viewing"));
    assert_eq!(
        TrackedAuthoringEngine::set_track_revisions(&mut ro_store, true).unwrap_err(),
        ReviewError::ProtectedDocument(DocumentProtectionEdit::ReadOnly)
    );

    let mut c_store = TreePackageStore::new(build_pkg(
        "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
        None,
    ));
    let c_p = c_store.body().index().paragraphs()[0];
    let err_c =
        TrackedAuthoringEngine::insert_text(&mut c_store, body_id, c_p, 0, "X", alice).unwrap_err();
    assert_eq!(
        err_c,
        ReviewError::ProtectedDocument(DocumentProtectionEdit::Comments)
    );
    assert_eq!(err_c.disabled_reason_key(), Some("disabledReason.viewing"));
    assert_eq!(
        TrackedAuthoringEngine::set_run_properties(
            &mut c_store,
            body_id,
            c_p,
            0,
            5,
            vec![OoxmlProperty::flag("b")],
            alice,
        )
        .unwrap_err(),
        ReviewError::ProtectedDocument(DocumentProtectionEdit::Comments)
    );

    let mut tc_store = TreePackageStore::new(build_pkg(
        "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
        None,
    ));
    let tc_p = tc_store.body().index().paragraphs()[0];
    let err_tc = TrackedAuthoringEngine::set_track_revisions(&mut tc_store, false).unwrap_err();
    assert_eq!(
        err_tc,
        ReviewError::ProtectedDocument(DocumentProtectionEdit::TrackedChanges)
    );
    assert_eq!(
        err_tc.disabled_reason_key(),
        Some("disabledReason.trackedOnly")
    );
    TrackedAuthoringEngine::insert_text(&mut tc_store, body_id, tc_p, 5, "!", alice).unwrap();
    let tc_inv = RevisionInventory::scan(tc_store.package()).unwrap();
    assert_eq!(tc_inv.groups.len(), 1);
    assert_eq!(tc_inv.groups[0].primary_kind, RevisionKind::Insertion);

    let mut locked_store = TreePackageStore::new(build_pkg(
        r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Lock</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
        "",
        None,
    ));
    let lock_p = locked_store.body().index().paragraphs()[0];
    let err_lock =
        TrackedAuthoringEngine::insert_text(&mut locked_store, body_id, lock_p, 0, "X", alice)
            .unwrap_err();
    assert_eq!(
        err_lock,
        ReviewError::Rejected(StoreRejection::ContentControlLocked)
    );
    assert_eq!(
        err_lock.disabled_reason_key(),
        Some("disabledReason.contentLocked")
    );

    let mut oversized_cfg = cfg("Alice");
    oversized_cfg.author.name = "A".repeat(MAX_AUTHOR_NAME_BYTES + 1);
    assert!(matches!(
        TrackedAuthoringEngine::insert_text(&mut tc_store, body_id, tc_p, 0, "X", &oversized_cfg,),
        Err(ReviewError::ResourceLimitExceeded(_))
    ));
}

fn verify_do_not_track_formatting(body_id: &PartId, alice: &TrackedAuthoringConfig) {
    let mut dntf_store = TreePackageStore::new(build_pkg(
        r#"<w:p><w:r><w:t>Plain</w:t></w:r><w:ins w:id="1" w:author="Alice"><w:r><w:t>Ins</w:t></w:r></w:ins></w:p>"#,
        r#"<w:trackRevisions/><w:doNotTrackFormatting/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
        None,
    ));
    let p_id = dntf_store.body().index().paragraphs()[0];

    TrackedAuthoringEngine::set_run_properties(
        &mut dntf_store,
        body_id,
        p_id,
        0,
        8,
        vec![OoxmlProperty::flag("b")],
        alice,
    )
    .unwrap();
    TrackedAuthoringEngine::set_paragraph_properties(
        &mut dntf_store,
        body_id,
        p_id,
        vec![OoxmlProperty::val("jc", "center")],
        alice,
    )
    .unwrap();

    let para = find_element_in_part(dntf_store.package().main_part(), p_id).unwrap();
    assert!(!subtree_has_local(para, "rPrChange"));
    assert!(!subtree_has_local(para, "pPrChange"));
    assert!(subtree_has_local(para, "ins"));
    assert!(subtree_has_local(para, "b"));
    assert!(subtree_has_local(para, "jc"));

    let inv = RevisionInventory::scan(dntf_store.package()).unwrap();
    assert_eq!(inv.groups.len(), 1);
    assert_eq!(inv.groups[0].primary_kind, RevisionKind::Insertion);

    let mut fmt_store = TreePackageStore::new(build_pkg(
        "<w:p><w:r><w:t>TrackedFmt</w:t></w:r></w:p>",
        r#"<w:trackRevisions/>"#,
        None,
    ));
    let fp = fmt_store.body().index().paragraphs()[0];
    TrackedAuthoringEngine::set_run_properties(
        &mut fmt_store,
        body_id,
        fp,
        0,
        10,
        vec![OoxmlProperty::flag("b")],
        alice,
    )
    .unwrap();
    TrackedAuthoringEngine::set_paragraph_properties(
        &mut fmt_store,
        body_id,
        fp,
        vec![OoxmlProperty::val("jc", "right")],
        alice,
    )
    .unwrap();
    let f_para = find_element_in_part(fmt_store.package().main_part(), fp).unwrap();
    assert!(subtree_has_local(f_para, "rPrChange"));
    assert!(subtree_has_local(f_para, "pPrChange"));
}

#[test]
fn tracked_authoring_enforces_protection_do_not_track_formatting_and_same_author_deletion() {
    let body_id = PartId::new("word/document.xml").unwrap();
    let hdr_id = PartId::new("word/header1.xml").unwrap();
    let alice = cfg("Alice");
    let bob = cfg("Bob");

    verify_protection_and_locked_sdt(&body_id, &alice);
    verify_do_not_track_formatting(&body_id, &alice);

    let hdr_xml =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr</w:t></w:r></w:p></w:hdr>"#);
    let mut store = TreePackageStore::new(build_pkg(
        "<w:p><w:r><w:t>Base</w:t></w:r></w:p>",
        "",
        Some(&hdr_xml),
    ));
    let p0 = store.body().index().paragraphs()[0];
    let hdr_p = store.package().part(&hdr_id).unwrap().root.children[0]
        .as_element()
        .unwrap()
        .id;

    // Tracking OFF emits direct Phase 1 edits with zero revision nodes.
    TrackedAuthoringEngine::insert_text(&mut store, &body_id, p0, 4, "!", &alice).unwrap();
    assert!(
        RevisionInventory::scan(store.package())
            .unwrap()
            .groups
            .is_empty()
    );
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p0).unwrap()
        ),
        "Base!"
    );

    // Enable tracking and test same-author vs cross-author deletion, header edit, split/join, and single undo.
    TrackedAuthoringEngine::set_track_revisions(&mut store, true).unwrap();
    assert!(read_tracking_settings(store.package()).track_revisions);

    TrackedAuthoringEngine::insert_text(&mut store, &body_id, p0, 5, " hello world", &alice)
        .unwrap();
    TrackedAuthoringEngine::delete_range(&mut store, &body_id, p0, 11, 17, &alice).unwrap();
    let p_same = find_element_in_part(store.package().main_part(), p0).unwrap();
    assert_eq!(project_final_paragraph_text(p_same), "Base! hello");
    assert!(!has_nested_del_inside_ins(p_same));

    TrackedAuthoringEngine::delete_range(&mut store, &body_id, p0, 0, 5, &bob).unwrap();
    let p_cross = find_element_in_part(store.package().main_part(), p0).unwrap();
    assert_eq!(project_final_paragraph_text(p_cross), " hello");
    assert!(subtree_has_local(p_cross, "del"));

    TrackedAuthoringEngine::split_paragraph(&mut store, &body_id, p0, 6, &alice).unwrap();
    let p1 = store.body().index().paragraphs()[1];
    TrackedAuthoringEngine::join_paragraphs(&mut store, &body_id, p0, p1, &alice).unwrap();
    assert!(subtree_has_local(
        find_element_in_part(store.package().main_part(), p0).unwrap(),
        "del"
    ));

    TrackedAuthoringEngine::insert_text(&mut store, &hdr_id, hdr_p, 3, "Edit", &alice).unwrap();
    let hdr_p_after = find_element_in_part(store.package().part(&hdr_id).unwrap(), hdr_p).unwrap();
    assert_eq!(project_final_paragraph_text(hdr_p_after), "HdrEdit");
    assert!(subtree_has_local(hdr_p_after, "ins"));

    // Single store.undo() reverts the header edit cleanly.
    assert!(store.undo().is_some());
    let hdr_p_undone = find_element_in_part(store.package().part(&hdr_id).unwrap(), hdr_p).unwrap();
    assert_eq!(project_final_paragraph_text(hdr_p_undone), "Hdr");
    assert!(!subtree_has_local(hdr_p_undone, "ins"));
}

#[test]
fn tracked_authoring_propagates_suppress_line_numbers_and_ppr_change() {
    let body_id = PartId::new("word/document.xml").unwrap();
    let alice = cfg("Alice");
    let mut store = TreePackageStore::new(build_pkg(
        r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Tracked</w:t></w:r></w:p>"#,
        r#"<w:trackRevisions/>"#,
        None,
    ));
    let p0 = store.body().index().paragraphs()[0];

    TrackedAuthoringEngine::set_paragraph_properties_with_line_numbers(
        &mut store,
        &body_id,
        p0,
        vec![OoxmlProperty::val("jc", "center")],
        Some(true),
        &alice,
    )
    .unwrap();

    let para = find_element_in_part(store.package().main_part(), p0).unwrap();
    assert!(subtree_has_local(para, "pPrChange"));
    assert!(subtree_has_local(para, "suppressLineNumbers"));
    assert!(subtree_has_local(para, "jc"));

    let inv = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(inv.groups.len(), 1);
    assert_eq!(inv.groups[0].primary_kind, RevisionKind::FormatChange);

    // Clearing suppress_line_numbers preserves D8 props and updates pPrChange cleanly.
    TrackedAuthoringEngine::set_paragraph_properties_with_line_numbers(
        &mut store,
        &body_id,
        p0,
        vec![OoxmlProperty::val("jc", "center")],
        Some(false),
        &alice,
    )
    .unwrap();
    let para_cleared = find_element_in_part(store.package().main_part(), p0).unwrap();
    let ppr_cleared = para_cleared
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .unwrap();
    let live_has_sup = ppr_cleared
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| e.is_wml("suppressLineNumbers"));
    assert!(
        !live_has_sup,
        "live pPr must not retain suppressLineNumbers"
    );
    let ppr_change = ppr_cleared
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPrChange"))
        .expect("pPrChange must exist");
    assert!(
        subtree_has_local(ppr_change, "suppressLineNumbers"),
        "pPrChange snapshot must retain prior suppressLineNumbers"
    );
    assert!(subtree_has_local(ppr_cleared, "jc"));
}

#[test]
fn tracked_move_table_ops_subcontainers_and_comments_respect_settings_and_locks() {
    use super::TrackedMoveSpec;
    use crate::resolve::{accept_all_filtered, reject_all_filtered};
    use rocx_contracts::{MarkupFilter, NodeId};
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, REL_TYPE_COMMENTS, TrackedTableCellPropertiesSpec,
        TrackedTablePropertiesSpec, TrackedTableRowPropertiesSpec,
    };

    let body_id = PartId::new("word/document.xml").unwrap();
    let comments_id = PartId::new("word/comments.xml").unwrap();
    let alice = cfg("Alice");

    // 1. Tracked move_range + accept/reject + doNotTrackMoves + untracked move.
    let mut mv_store = TreePackageStore::new(build_pkg(
        r#"<w:p><w:r><w:t xml:space="preserve">Alpha Beta</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">Dest </w:t></w:r></w:p>"#,
        r#"<w:trackRevisions/>"#,
        None,
    ));
    let p_src = mv_store.body().index().paragraphs()[0];
    let p_dst = mv_store.body().index().paragraphs()[1];
    TrackedAuthoringEngine::move_range(
        &mut mv_store,
        &body_id,
        TrackedMoveSpec {
            source_paragraph_id: p_src,
            source_start: 6,
            source_end: 10,
            target_paragraph_id: p_dst,
            target_offset: 5,
            move_name: Some("m1".to_owned()),
        },
        &alice,
    )
    .unwrap();
    let inv = RevisionInventory::scan(mv_store.package()).unwrap();
    assert_eq!(inv.groups.len(), 1);
    assert!(
        inv.groups[0]
            .atoms
            .iter()
            .any(|a| a.kind == RevisionKind::MoveFrom)
    );
    assert!(
        inv.groups[0]
            .atoms
            .iter()
            .any(|a| a.kind == RevisionKind::MoveTo)
    );
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(mv_store.package().main_part(), p_src).unwrap()
        ),
        "Alpha "
    );
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(mv_store.package().main_part(), p_dst).unwrap()
        ),
        "Dest Beta"
    );
    reject_all_filtered(&mut mv_store, &MarkupFilter::default()).unwrap();
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(mv_store.package().main_part(), p_src).unwrap()
        ),
        "Alpha Beta"
    );
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(mv_store.package().main_part(), p_dst).unwrap()
        ),
        "Dest "
    );

    let mut dntm_store = TreePackageStore::new(build_pkg(
        r#"<w:p><w:r><w:t xml:space="preserve">Hello World</w:t></w:r></w:p><w:p><w:r><w:t></w:t></w:r></w:p>"#,
        r#"<w:trackRevisions/><w:doNotTrackMoves/>"#,
        None,
    ));
    let dp0 = dntm_store.body().index().paragraphs()[0];
    let dp1 = dntm_store.body().index().paragraphs()[1];
    TrackedAuthoringEngine::move_range(
        &mut dntm_store,
        &body_id,
        TrackedMoveSpec {
            source_paragraph_id: dp0,
            source_start: 6,
            source_end: 11,
            target_paragraph_id: dp1,
            target_offset: 0,
            move_name: None,
        },
        &alice,
    )
    .unwrap();
    let dntm_inv = RevisionInventory::scan(dntm_store.package()).unwrap();
    assert!(
        !dntm_inv
            .groups
            .iter()
            .flat_map(|g| g.atoms.iter())
            .any(|a| matches!(a.kind, RevisionKind::MoveFrom | RevisionKind::MoveTo)),
        "doNotTrackMoves must record del+ins instead of moveFrom/moveTo"
    );

    // 2. Tracked table structural & property authoring + reject + doNotTrackFormatting.
    let mut tbl_store = TreePackageStore::new(build_pkg(
        r#"<w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                  <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>R0C0</w:t></w:r></w:p></w:tc>
                  <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>R0C1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                  <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>R1C0</w:t></w:r></w:p></w:tc>
                  <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                </w:tr>
              </w:tbl>"#,
        r#"<w:trackRevisions/>"#,
        None,
    ));
    let tbl_id = tbl_store.body().index().tables()[0];
    let tbl_elem = find_element_in_part(tbl_store.package().main_part(), tbl_id).unwrap();
    let rows: Vec<NodeId> = tbl_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("tr"))
        .map(|e| e.id)
        .collect();
    let row0_cells: Vec<NodeId> = find_element_in_part(tbl_store.package().main_part(), rows[0])
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("tc"))
        .map(|e| e.id)
        .collect();

    TrackedAuthoringEngine::insert_table_row(&mut tbl_store, &body_id, tbl_id, 2, &alice).unwrap();
    TrackedAuthoringEngine::delete_table_row(&mut tbl_store, &body_id, rows[1], &alice).unwrap();
    TrackedAuthoringEngine::insert_table_cell(
        &mut tbl_store,
        &body_id,
        rows[0],
        2,
        Some(1200),
        &alice,
    )
    .unwrap();
    TrackedAuthoringEngine::delete_table_cell(&mut tbl_store, &body_id, row0_cells[1], &alice)
        .unwrap();
    TrackedAuthoringEngine::set_table_properties(
        &mut tbl_store,
        &body_id,
        tbl_id,
        TrackedTablePropertiesSpec {
            width_twips: Some(Some(5000)),
            ..TrackedTablePropertiesSpec::default()
        },
        &alice,
    )
    .unwrap();
    TrackedAuthoringEngine::set_table_row_properties(
        &mut tbl_store,
        &body_id,
        vec![rows[0]],
        TrackedTableRowPropertiesSpec {
            cant_split: Some(true),
            ..TrackedTableRowPropertiesSpec::default()
        },
        &alice,
    )
    .unwrap();
    TrackedAuthoringEngine::set_table_cell_properties(
        &mut tbl_store,
        &body_id,
        vec![row0_cells[0]],
        TrackedTableCellPropertiesSpec {
            wrap_text: Some(false),
            ..TrackedTableCellPropertiesSpec::default()
        },
        &alice,
    )
    .unwrap();
    TrackedAuthoringEngine::set_table_column_widths(
        &mut tbl_store,
        &body_id,
        tbl_id,
        vec![2000, 2800, 1200],
        &alice,
    )
    .unwrap();

    let tbl_inv = RevisionInventory::scan(tbl_store.package()).unwrap();
    assert!(
        tbl_inv
            .groups
            .iter()
            .any(|g| g.primary_kind == RevisionKind::TableRowInsert)
    );
    assert!(
        tbl_inv
            .groups
            .iter()
            .any(|g| g.primary_kind == RevisionKind::TableRowDelete)
    );
    assert!(
        tbl_inv
            .groups
            .iter()
            .any(|g| g.primary_kind == RevisionKind::TableCellInsert)
    );
    assert!(
        tbl_inv
            .groups
            .iter()
            .any(|g| g.primary_kind == RevisionKind::TableCellDelete)
    );
    assert!(
        tbl_inv
            .groups
            .iter()
            .any(|g| g.primary_kind == RevisionKind::FormatChange)
    );

    accept_all_filtered(&mut tbl_store, &MarkupFilter::default()).unwrap();
    assert!(
        RevisionInventory::scan(tbl_store.package())
            .unwrap()
            .groups
            .is_empty()
    );

    // 3. Sub-containers: txbxContent, SDT lock, and comments.xml under Comments protection.
    let mut sub_store = TreePackageStore::new(build_pkg(
        r#"<w:p><w:r><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:txbx><w:txbxContent><w:p><w:r><w:t>Box</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
               <w:sdt><w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>LockedSdt</w:t></w:r></w:p></w:sdtContent></w:sdt>
               <w:sdt><w:sdtPr/><w:sdtContent><w:p><w:r><w:t>OpenSdt</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
        r#"<w:trackRevisions/>"#,
        None,
    ));
    let sub_paras = sub_store.body().index().paragraphs().to_vec();
    TrackedAuthoringEngine::insert_text(&mut sub_store, &body_id, sub_paras[1], 3, "!", &alice)
        .unwrap();
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(sub_store.package().main_part(), sub_paras[1]).unwrap()
        ),
        "Box!"
    );
    let locked_err =
        TrackedAuthoringEngine::insert_text(&mut sub_store, &body_id, sub_paras[2], 0, "X", &alice)
            .unwrap_err();
    assert!(matches!(
        locked_err,
        ReviewError::Rejected(StoreRejection::ContentControlLocked)
    ));
    TrackedAuthoringEngine::insert_text(&mut sub_store, &body_id, sub_paras[3], 4, "+", &alice)
        .unwrap();

    // Comments.xml authoring under DocumentProtectionEdit::Comments
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/><w:documentProtection w:edit="comments" w:enforcement="1"/></w:settings>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Comment</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let cbytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
    ])
    .unwrap();
    let (cpkg, _) = OoxmlPackage::from_bytes(&cbytes, &ResourceLimits::DEFAULT).unwrap();
    let mut cstore = TreePackageStore::new(cpkg);
    let body_p = cstore.body().index().paragraphs()[0];
    let body_err =
        TrackedAuthoringEngine::insert_text(&mut cstore, &body_id, body_p, 0, "X", &alice)
            .unwrap_err();
    assert!(matches!(
        body_err,
        ReviewError::ProtectedDocument(DocumentProtectionEdit::Comments)
    ));
    let comment_p = cstore.package().part(&comments_id).unwrap().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    TrackedAuthoringEngine::insert_text(&mut cstore, &comments_id, comment_p, 7, "!", &alice)
        .unwrap();
    let c_inv = RevisionInventory::scan(cstore.package()).unwrap();
    assert_eq!(c_inv.groups.len(), 1);
    assert_eq!(c_inv.groups[0].primary_part_id, comments_id);
}

#[test]
fn tracked_table_merge_reject_undo_redo_and_do_not_track_formatting() {
    use crate::resolve::reject_all_filtered;
    use rocx_contracts::{MarkupFilter, NodeId};
    use rocx_store::{
        TrackedTableCellPropertiesSpec, TrackedTablePropertiesSpec, TrackedTableRowPropertiesSpec,
        validate_package_invariants,
    };

    let body_id = PartId::new("word/document.xml").unwrap();
    let alice = cfg("Alice");
    let tbl_body = r#"<w:tbl>
            <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
            <w:tr>
              <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
              <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
            </w:tr>
            <w:tr>
              <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
              <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>D</w:t></w:r></w:p></w:tc>
            </w:tr>
          </w:tbl>"#;

    let mut store = TreePackageStore::new(build_pkg(tbl_body, r#"<w:trackRevisions/>"#, None));
    let tbl_id = store.body().index().tables()[0];
    let tbl_elem = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let cells: Vec<NodeId> = tbl_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("tr"))
        .flat_map(|r| {
            r.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|c| c.is_wml("tc"))
                .map(|c| c.id)
        })
        .collect();

    TrackedAuthoringEngine::merge_table_cells(&mut store, &body_id, tbl_id, cells, &alice).unwrap();
    validate_package_invariants(store.package()).unwrap();
    let inv = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(inv.groups.len(), 1);
    assert_eq!(inv.groups[0].primary_kind, RevisionKind::TableCellMerge);

    reject_all_filtered(&mut store, &MarkupFilter::default()).unwrap();
    validate_package_invariants(store.package()).unwrap();
    assert!(
        RevisionInventory::scan(store.package())
            .unwrap()
            .groups
            .is_empty()
    );
    assert!(store.undo().is_some());
    assert_eq!(
        RevisionInventory::scan(store.package())
            .unwrap()
            .groups
            .len(),
        1
    );
    assert!(store.redo().is_some());
    assert!(
        RevisionInventory::scan(store.package())
            .unwrap()
            .groups
            .is_empty()
    );

    // doNotTrackFormatting suppresses tblPrChange / trPrChange / tcPrChange / tblGridChange
    let mut dntf = TreePackageStore::new(build_pkg(
        tbl_body,
        r#"<w:trackRevisions/><w:doNotTrackFormatting/>"#,
        None,
    ));
    let dtbl_id = dntf.body().index().tables()[0];
    let dtbl = find_element_in_part(dntf.package().main_part(), dtbl_id).unwrap();
    let row0 = dtbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tr"))
        .unwrap();
    let row0_id = row0.id;
    let cell0_id = row0
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("tc"))
        .unwrap()
        .id;

    TrackedAuthoringEngine::set_table_properties(
        &mut dntf,
        &body_id,
        dtbl_id,
        TrackedTablePropertiesSpec {
            width_twips: Some(Some(5000)),
            ..TrackedTablePropertiesSpec::default()
        },
        &alice,
    )
    .unwrap();
    TrackedAuthoringEngine::set_table_row_properties(
        &mut dntf,
        &body_id,
        vec![row0_id],
        TrackedTableRowPropertiesSpec {
            cant_split: Some(true),
            ..TrackedTableRowPropertiesSpec::default()
        },
        &alice,
    )
    .unwrap();
    TrackedAuthoringEngine::set_table_cell_properties(
        &mut dntf,
        &body_id,
        vec![cell0_id],
        TrackedTableCellPropertiesSpec {
            wrap_text: Some(false),
            ..TrackedTableCellPropertiesSpec::default()
        },
        &alice,
    )
    .unwrap();
    TrackedAuthoringEngine::set_table_column_widths(
        &mut dntf,
        &body_id,
        dtbl_id,
        vec![2000, 2800],
        &alice,
    )
    .unwrap();
    validate_package_invariants(dntf.package()).unwrap();
    assert!(
        RevisionInventory::scan(dntf.package())
            .unwrap()
            .groups
            .is_empty(),
        "doNotTrackFormatting must suppress all table property *Change records"
    );
}
