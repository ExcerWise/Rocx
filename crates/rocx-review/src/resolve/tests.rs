use std::collections::BTreeSet;

use rocx_contracts::{MarkupFilter, PartId, ResourceLimits, RevisionChangeId, RevisionKind};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, DocumentProtectionEdit, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
    REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
    TreePackageStore, WML_NS, ops::find_element_in_part, project_final_paragraph_text,
    write_zip_deterministic,
};

use super::{
    accept_all_filtered, accept_change_group, execute_revision_resolution, reject_all_filtered,
    reject_change_group,
};
use crate::error::ReviewError;
use crate::inventory::RevisionInventory;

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

#[test]
fn accept_and_reject_refuse_protected_locked_sdt_and_incomplete_filtered_groups() {
    let body = r#"<w:p><w:ins w:id="1" w:author="Alice"><w:r><w:t>Hello</w:t></w:r></w:ins></w:p>"#;
    let mut tc_store = TreePackageStore::new(build_pkg(
        body,
        r#"<w:trackRevisions/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
        None,
    ));
    let tc_inv = RevisionInventory::scan(tc_store.package()).unwrap();
    let tc_gid = tc_inv.groups[0].group_id;
    let err_tc_acc =
        accept_change_group(&mut tc_store, tc_gid, &MarkupFilter::default()).unwrap_err();
    assert_eq!(
        err_tc_acc,
        ReviewError::ProtectedDocument(DocumentProtectionEdit::TrackedChanges)
    );
    assert_eq!(
        err_tc_acc.disabled_reason_key(),
        Some("disabledReason.trackedOnly")
    );
    let err_tc_rej = reject_all_filtered(&mut tc_store, &MarkupFilter::default()).unwrap_err();
    assert_eq!(
        err_tc_rej,
        ReviewError::ProtectedDocument(DocumentProtectionEdit::TrackedChanges)
    );

    let mut ro_store = TreePackageStore::new(build_pkg(
        body,
        r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
        None,
    ));
    let err_ro = accept_all_filtered(&mut ro_store, &MarkupFilter::default()).unwrap_err();
    assert_eq!(
        err_ro,
        ReviewError::ProtectedDocument(DocumentProtectionEdit::ReadOnly)
    );
    assert_eq!(err_ro.disabled_reason_key(), Some("disabledReason.viewing"));

    let locked_body = r#"
            <w:sdt>
                <w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr>
                <w:sdtContent>
                    <w:p><w:ins w:id="2" w:author="Alice"><w:r><w:t>Locked</w:t></w:r></w:ins></w:p>
                </w:sdtContent>
            </w:sdt>
        "#;
    let mut locked_store = TreePackageStore::new(build_pkg(locked_body, "", None));
    let locked_inv = RevisionInventory::scan(locked_store.package()).unwrap();
    assert!(locked_inv.groups[0].locked);
    let locked_gid = locked_inv.groups[0].group_id;
    let err_locked =
        accept_change_group(&mut locked_store, locked_gid, &MarkupFilter::default()).unwrap_err();
    assert_eq!(err_locked, ReviewError::LockedContent);
    assert_eq!(
        err_locked.disabled_reason_key(),
        Some("disabledReason.reviewLockedChanges")
    );
    let err_locked_rej =
        reject_change_group(&mut locked_store, locked_gid, &MarkupFilter::default()).unwrap_err();
    assert_eq!(err_locked_rej, ReviewError::LockedContent);
    let err_locked_all =
        accept_all_filtered(&mut locked_store, &MarkupFilter::default()).unwrap_err();
    assert_eq!(err_locked_all, ReviewError::LockedContent);

    assert!(matches!(
        accept_change_group(
            &mut locked_store,
            RevisionChangeId(999),
            &MarkupFilter::default()
        ),
        Err(ReviewError::RevisionNotFound(_))
    ));

    let cross_author_body = r#"
            <w:p>
                <w:moveFromRangeStart w:id="1" w:name="m1" w:author="Alice"/>
                <w:moveFrom w:id="2" w:author="Alice"><w:r><w:delText>swap</w:delText></w:r></w:moveFrom>
                <w:moveFromRangeEnd w:id="1"/>
            </w:p>
            <w:p>
                <w:moveToRangeStart w:id="3" w:name="m1" w:author="Bob"/>
                <w:moveTo w:id="4" w:author="Bob"><w:r><w:t>swap</w:t></w:r></w:moveTo>
                <w:moveToRangeEnd w:id="3"/>
            </w:p>
        "#;
    let mut cross_store = TreePackageStore::new(build_pkg(cross_author_body, "", None));
    let cross_inv = RevisionInventory::scan(cross_store.package()).unwrap();
    assert_eq!(cross_inv.groups.len(), 1);
    let cross_gid = cross_inv.groups[0].group_id;
    let hide_bob = MarkupFilter {
        hidden_authors: BTreeSet::from(["Bob".to_owned()]),
        ..MarkupFilter::default()
    };
    let err_incomplete = accept_change_group(&mut cross_store, cross_gid, &hide_bob).unwrap_err();
    assert_eq!(err_incomplete, ReviewError::IncompleteGroup);
    assert_eq!(
        err_incomplete.disabled_reason_key(),
        Some("review.refusedIncompleteGroup")
    );
    let err_incomplete_all = reject_all_filtered(&mut cross_store, &hide_bob).unwrap_err();
    assert_eq!(err_incomplete_all, ReviewError::IncompleteGroup);

    // Cross-author deleted table row (Alice deletes row, Bob deleted cell text) also refuses when Bob is hidden.
    let cross_row_body = r#"
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>Keep</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr>
                    <w:trPr><w:del w:id="10" w:author="Alice"/></w:trPr>
                    <w:tc><w:p><w:del w:id="11" w:author="Bob"><w:r><w:delText>Cell</w:delText></w:r></w:del></w:p></w:tc>
                </w:tr>
            </w:tbl>
        "#;
    let mut cross_row_store = TreePackageStore::new(build_pkg(cross_row_body, "", None));
    let row_inv = RevisionInventory::scan(cross_row_store.package()).unwrap();
    assert_eq!(row_inv.groups.len(), 1);
    assert_eq!(
        accept_change_group(&mut cross_row_store, row_inv.groups[0].group_id, &hide_bob),
        Err(ReviewError::IncompleteGroup)
    );
}

#[test]
fn accept_all_and_reject_all_respect_reviewer_filter_and_single_undo() {
    let body = r#"
            <w:p>
                <w:ins w:id="1" w:author="Alice"><w:r><w:t xml:space="preserve">AliceIns </w:t></w:r></w:ins>
                <w:del w:id="2" w:author="Bob"><w:r><w:delText>BobDel</w:delText></w:r></w:del>
            </w:p>
        "#;
    let hdr = r#"
            <w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
                <w:p><w:ins w:id="3" w:author="Alice"><w:r><w:t>HdrAlice</w:t></w:r></w:ins></w:p>
            </w:hdr>
        "#;
    let mut store = TreePackageStore::new(build_pkg(body, "", Some(hdr)));
    let body_p = store.body().index().paragraphs()[0];
    let hdr_part_id = PartId::new("word/header1.xml").unwrap();

    let hide_bob = MarkupFilter {
        hidden_authors: BTreeSet::from(["Bob".to_owned()]),
        ..MarkupFilter::default()
    };
    let acc_report = accept_all_filtered(&mut store, &hide_bob).unwrap();
    assert_eq!(acc_report.resolved_groups, 2);
    assert_eq!(acc_report.skipped_filtered, 1);
    assert_eq!(acc_report.skipped_locked, 0);

    let after_acc = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(after_acc.groups.len(), 1);
    assert_eq!(after_acc.groups[0].author(), "Bob");
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), body_p).unwrap()
        ),
        "AliceIns "
    );

    assert!(store.undo().is_some());
    let after_undo = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(after_undo.groups.len(), 3);
    assert!(!store.can_undo());

    assert!(store.redo().is_some());
    assert_eq!(
        RevisionInventory::scan(store.package())
            .unwrap()
            .groups
            .len(),
        1
    );

    assert!(store.undo().is_some());
    let hide_alice = MarkupFilter {
        hidden_authors: BTreeSet::from(["Alice".to_owned()]),
        ..MarkupFilter::default()
    };
    let rej_report = reject_all_filtered(&mut store, &hide_alice).unwrap();
    assert_eq!(rej_report.resolved_groups, 1);
    assert_eq!(rej_report.skipped_filtered, 2);
    let after_rej = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(after_rej.groups.len(), 2);
    assert!(after_rej.groups.iter().all(|g| g.author() == "Alice"));
    assert!(
        after_rej
            .groups
            .iter()
            .any(|g| g.primary_part_id == hdr_part_id)
    );
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), body_p).unwrap()
        ),
        "AliceIns BobDel"
    );
    assert!(store.undo().is_some());
    assert_eq!(
        RevisionInventory::scan(store.package())
            .unwrap()
            .groups
            .len(),
        3
    );
}

#[test]
fn accept_and_reject_single_deleted_row_and_mixed_locked_unlocked_groups() {
    let body = r#"
            <w:p><w:ins w:id="1" w:author="Alice"><w:r><w:t>Free</w:t></w:r></w:ins></w:p>
            <w:sdt>
                <w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr>
                <w:sdtContent><w:p><w:ins w:id="2" w:author="Alice"><w:r><w:t>Lock</w:t></w:r></w:ins></w:p></w:sdtContent>
            </w:sdt>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>Keep</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr>
                    <w:trPr><w:del w:id="3" w:author="Alice"/></w:trPr>
                    <w:tc><w:p><w:del w:id="4" w:author="Alice"><w:r><w:delText>GoneCell</w:delText></w:r></w:del></w:p></w:tc>
                </w:tr>
            </w:tbl>
        "#;
    let mut store = TreePackageStore::new(build_pkg(body, "", None));
    let inv = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(inv.groups.len(), 3);
    let row_gid = inv.groups[2].group_id;

    let rej = reject_change_group(&mut store, row_gid, &MarkupFilter::default()).unwrap();
    assert_eq!(rej.resolved_groups, 1);
    let cell_p = store.body().index().paragraphs()[3];
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), cell_p).unwrap()
        ),
        "GoneCell"
    );
    assert!(store.undo().is_some());

    let acc = accept_change_group(&mut store, row_gid, &MarkupFilter::default()).unwrap();
    assert_eq!(acc.resolved_groups, 1);
    assert!(store.undo().is_some());

    let report = accept_all_filtered(&mut store, &MarkupFilter::default()).unwrap();
    assert_eq!(report.resolved_groups, 2);
    assert_eq!(report.skipped_locked, 1);
    assert_eq!(report.skipped_filtered, 0);
    let remaining = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(remaining.groups.len(), 1);
    assert!(remaining.groups[0].locked);
}

#[test]
fn tcpr_cell_revisions_and_tcpr_change_scan_and_resolve_atomically_while_noop_fails_explicitly() {
    let body = r#"
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr>
                            <w:cellMerge w:id="1" w:author="Alice" w:vMerge="rest" w:vMergeOrig="cont"/>
                            <w:cellIns w:id="2" w:author="Alice"/>
                            <w:tcPrChange w:id="4" w:author="Alice"><w:tcPr/></w:tcPrChange>
                        </w:tcPr>
                        <w:p><w:r><w:t>Cell</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr>
                            <w:cellDel w:id="3" w:author="Alice"/>
                        </w:tcPr>
                        <w:p><w:r><w:delText>Removed</w:delText></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>
        "#;
    let mut store = TreePackageStore::new(build_pkg(body, "", None));
    let inv = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(inv.groups.len(), 4);
    assert_eq!(inv.groups[0].primary_kind, RevisionKind::TableCellInsert);
    assert_eq!(inv.groups[1].primary_kind, RevisionKind::TableCellMerge);
    assert_eq!(inv.groups[2].primary_kind, RevisionKind::FormatChange);
    assert_eq!(inv.groups[3].primary_kind, RevisionKind::TableCellDelete);

    let acc = accept_all_filtered(&mut store, &MarkupFilter::default()).unwrap();
    assert_eq!(acc.resolved_groups, 4);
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
        4
    );

    // Non-matching non-empty ID dispatch must fail explicitly rather than returning Ok(()) on a zero-part no-op.
    let noop_err =
        execute_revision_resolution(&mut store, BTreeSet::from(["9999".to_owned()]), true)
            .unwrap_err();
    assert!(matches!(noop_err, ReviewError::InvalidInput(_)));
}

#[test]
fn group_ids_remain_stable_across_resolutions_and_stale_id_returns_not_found() {
    let body = r#"
            <w:p><w:ins w:id="1" w:author="Alice"><w:r><w:t>First</w:t></w:r></w:ins></w:p>
            <w:p><w:ins w:id="2" w:author="Alice"><w:r><w:t>Second</w:t></w:r></w:ins></w:p>
            <w:p><w:ins w:id="3" w:author="Bob"><w:r><w:t>Third</w:t></w:r></w:ins></w:p>
        "#;
    let mut store = TreePackageStore::new(build_pkg(body, "", None));
    let inv_before = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(inv_before.groups.len(), 3);
    let g1_id = inv_before.groups[0].group_id;
    let g2_id = inv_before.groups[1].group_id;
    let g3_id = inv_before.groups[2].group_id;
    assert_ne!(g1_id, RevisionChangeId(0));
    assert_ne!(g1_id, g2_id);
    assert_ne!(g2_id, g3_id);

    // Accept Group 1.
    let acc1 = accept_change_group(&mut store, g1_id, &MarkupFilter::default()).unwrap();
    assert_eq!(acc1.resolved_groups, 1);

    // Surviving Groups 2 & 3 keep their exact RevisionChangeId values.
    let inv_after = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(inv_after.groups.len(), 2);
    assert_eq!(inv_after.groups[0].group_id, g2_id);
    assert_eq!(inv_after.groups[1].group_id, g3_id);

    // Calling accept or reject with Group 1's stale ID reliably refuses with RevisionNotFound.
    assert!(matches!(
        accept_change_group(&mut store, g1_id, &MarkupFilter::default()),
        Err(ReviewError::RevisionNotFound(_))
    ));
    assert!(matches!(
        reject_change_group(&mut store, g1_id, &MarkupFilter::default()),
        Err(ReviewError::RevisionNotFound(_))
    ));

    // Rejecting Group 2 by its prior ID still resolves the exact intended Group 2 ("Second").
    let rej2 = reject_change_group(&mut store, g2_id, &MarkupFilter::default()).unwrap();
    assert_eq!(rej2.resolved_groups, 1);
    let inv_final = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(inv_final.groups.len(), 1);
    assert_eq!(inv_final.groups[0].group_id, g3_id);
    assert_eq!(
        inv_final.groups[0].revision_ids,
        BTreeSet::from(["3".to_owned()])
    );
}

#[test]
fn resolve_handles_numbering_custom_xml_and_cell_merge_round_trip() {
    use rocx_store::OoxmlNode;
    let body = r#"
            <w:p>
                <w:pPr><w:numPr><w:numId w:val="4"/><w:numberingChange w:id="1" w:author="Alice" w:original="%1."/></w:numPr></w:pPr>
                <w:customXmlDelRangeStart w:id="2" w:author="Bob"/>
                <w:r><w:t>Alpha</w:t></w:r>
                <w:customXmlDelRangeEnd w:id="2"/>
            </w:p>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/><w:cellMerge w:id="3" w:author="Alice" w:vMerge="rest" w:vMergeOrig="cont"/></w:tcPr><w:p><w:r><w:t>Top</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
        "#;
    let mut store = TreePackageStore::new(build_pkg(body, "", None));
    let inv = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(inv.groups.len(), 3);
    let rej = reject_all_filtered(&mut store, &MarkupFilter::default()).unwrap();
    assert_eq!(rej.resolved_groups, 3);
    assert!(
        RevisionInventory::scan(store.package())
            .unwrap()
            .groups
            .is_empty()
    );

    let tbl = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[1]
        .as_element()
        .unwrap();
    let tr = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tr"))
        .unwrap();
    let tc = tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tc"))
        .unwrap();
    let tc_pr = tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))
        .unwrap();
    let vmerge = tc_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("vMerge"))
        .unwrap();
    assert_eq!(
        vmerge.wml_attr("val"),
        Some("continue"),
        "vMergeOrig=cont restores w:vMerge continue"
    );

    assert!(store.undo().is_some());
    assert_eq!(
        RevisionInventory::scan(store.package())
            .unwrap()
            .groups
            .len(),
        3
    );
    let acc = accept_all_filtered(&mut store, &MarkupFilter::default()).unwrap();
    assert_eq!(acc.resolved_groups, 3);
    assert!(
        RevisionInventory::scan(store.package())
            .unwrap()
            .groups
            .is_empty()
    );
}

#[test]
fn resolve_custom_xml_move_ranges_and_single_merge_group_preserve_grid_and_undo_redo() {
    use rocx_store::{
        OoxmlNode, StoryScope, TransactionOptions, TreeDocOp, validate_package_invariants,
    };

    let body = r#"
            <w:p>
                <w:customXmlMoveFromRangeStart w:id="1" w:author="Alice" w:displacedByCustomXml="next"/>
                <w:customXml w:element="mfrom"><w:r><w:t>From</w:t></w:r></w:customXml>
                <w:customXmlMoveFromRangeEnd w:id="1"/>
                <w:customXmlMoveToRangeStart w:id="2" w:author="Alice"/>
                <w:customXml w:element="mto"><w:r><w:t>To</w:t></w:r></w:customXml>
                <w:customXmlMoveToRangeEnd w:id="2"/>
            </w:p>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>D</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
        "#;
    let mut store = TreePackageStore::new(build_pkg(body, "", None));
    let tbl_id = store.body().index().tables()[0];
    let tbl_el = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.id == tbl_id)
        .unwrap();
    let all_cells: Vec<_> = tbl_el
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
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::MergeTableCellsTracked {
                table_id: tbl_id,
                cell_ids: all_cells,
                revision_id: 3,
                author: "Alice".to_owned(),
                date: "2026-12-15T00:00:00Z".to_owned(),
            }],
            TransactionOptions::default(),
        )
        .unwrap();
    validate_package_invariants(store.package()).unwrap();

    let inv = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(
        inv.groups.len(),
        3,
        "2 customXml groups + 1 atomic 2x2 merge group"
    );
    let merge_group = inv
        .groups
        .iter()
        .find(|g| g.revision_ids.contains("3"))
        .expect("atomic merge group");
    assert_eq!(merge_group.primary_kind, RevisionKind::TableCellMerge);

    // Single-group reject restores exact 2x2 table cleanly while leaving customXml groups intact.
    let rej =
        reject_change_group(&mut store, merge_group.group_id, &MarkupFilter::default()).unwrap();
    assert_eq!(rej.resolved_groups, 1);
    validate_package_invariants(store.package()).unwrap();
    assert_eq!(
        RevisionInventory::scan(store.package())
            .unwrap()
            .groups
            .len(),
        2
    );

    // Rejecting customXmlMoveFrom + customXmlMoveTo via undo/redo check
    assert!(store.undo().is_some());
    assert!(store.redo().is_some());
    reject_all_filtered(&mut store, &MarkupFilter::default()).unwrap();
    validate_package_invariants(store.package()).unwrap();
    assert!(
        RevisionInventory::scan(store.package())
            .unwrap()
            .groups
            .is_empty()
    );
}
