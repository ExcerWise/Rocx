use std::collections::BTreeSet;

use rocx_contracts::{MarkupFilter, PartId, ResourceLimits, RevisionKind};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER,
    REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

use super::{RevisionInventory, RevisionNavigator};
use crate::error::ReviewError;
use crate::limits::{MAX_REVIEW_SCAN_NODES, MAX_REVISIONS_PER_DOCUMENT};

fn package_from_doc_xml(body_xml: &str, limits: &ResourceLimits) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("build zip");
    OoxmlPackage::from_bytes(&bytes, limits)
        .expect("open pkg")
        .0
}

#[test]
fn inventory_groups_paired_moves_and_deleted_table_rows_atomically() {
    let doc_body = r#"
            <w:p>
                <w:moveFromRangeStart w:id="1" w:name="move1" w:author="Alice" w:date="2026-11-22T10:00:00Z"/>
                <w:moveFrom w:id="2" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:delText>moved text</w:delText></w:r></w:moveFrom>
                <w:moveFromRangeEnd w:id="1"/>
            </w:p>
            <w:p>
                <w:ins w:id="10" w:author="Bob" w:date="2026-11-22T10:01:00Z"><w:r><w:t>extra</w:t></w:r></w:ins>
            </w:p>
            <w:p>
                <w:moveToRangeStart w:id="3" w:name="move1" w:author="Alice" w:date="2026-11-22T10:00:00Z"/>
                <w:moveTo w:id="4" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>moved text</w:t></w:r></w:moveTo>
                <w:moveToRangeEnd w:id="3"/>
            </w:p>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>Keep</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr>
                    <w:trPr><w:del w:id="20" w:author="Alice" w:date="2026-11-22T10:02:00Z"/></w:trPr>
                    <w:tc><w:p><w:del w:id="21" w:author="Alice" w:date="2026-11-22T10:02:00Z"><w:r><w:delText>Deleted row</w:delText></w:r></w:del></w:p></w:tc>
                </w:tr>
            </w:tbl>
        "#;
    let pkg = package_from_doc_xml(doc_body, &ResourceLimits::DEFAULT);
    let inv = RevisionInventory::scan(&pkg).expect("scan inventory");

    assert_eq!(inv.groups.len(), 3);
    assert_eq!(inv.reviewers, vec!["Alice".to_owned(), "Bob".to_owned()]);
    assert_eq!(inv.author_colors.len(), 2);

    let move_group = &inv.groups[0];
    assert_eq!(move_group.atoms.len(), 2);
    assert_eq!(move_group.atoms[0].kind, RevisionKind::MoveFrom);
    assert_eq!(move_group.atoms[1].kind, RevisionKind::MoveTo);
    assert_eq!(
        move_group.revision_ids,
        BTreeSet::from([
            "1".to_owned(),
            "2".to_owned(),
            "3".to_owned(),
            "4".to_owned()
        ])
    );

    let ins_group = &inv.groups[1];
    assert_eq!(ins_group.atoms.len(), 1);
    assert_eq!(ins_group.primary_kind, RevisionKind::Insertion);
    assert_eq!(ins_group.author(), "Bob");

    let row_group = &inv.groups[2];
    assert_eq!(row_group.primary_kind, RevisionKind::TableRowDelete);
    assert_eq!(row_group.atoms.len(), 2);
    assert_eq!(
        row_group.revision_ids,
        BTreeSet::from(["20".to_owned(), "21".to_owned()])
    );

    let all_filter = MarkupFilter::default();
    let g1 = inv.next_group(None, &all_filter).unwrap();
    assert_eq!(g1.group_id, move_group.group_id);
    let g2 = inv.next_group(Some(g1.group_id), &all_filter).unwrap();
    assert_eq!(g2.group_id, ins_group.group_id);
    let g3 = inv.next_group(Some(g2.group_id), &all_filter).unwrap();
    assert_eq!(g3.group_id, row_group.group_id);
    let wrap_fwd = inv.next_group(Some(g3.group_id), &all_filter).unwrap();
    assert_eq!(wrap_fwd.group_id, move_group.group_id);
    let wrap_back = inv
        .prev_group(Some(move_group.group_id), &all_filter)
        .unwrap();
    assert_eq!(wrap_back.group_id, row_group.group_id);

    let hide_bob = MarkupFilter {
        hidden_authors: BTreeSet::from(["Bob".to_owned()]),
        ..MarkupFilter::default()
    };
    let mut nav = RevisionNavigator::new();
    assert_eq!(
        nav.next(&inv, &hide_bob).map(|g| g.group_id),
        Some(move_group.group_id)
    );
    assert_eq!(
        nav.next(&inv, &hide_bob).map(|g| g.group_id),
        Some(row_group.group_id)
    );
    assert_eq!(
        nav.prev(&inv, &hide_bob).map(|g| g.group_id),
        Some(move_group.group_id)
    );
}

#[test]
fn inventory_pairs_direct_named_moves_and_ignores_snapshot_changes() {
    let doc_body = r#"
            <w:p>
                <w:pPr>
                    <w:jc w:val="center"/>
                    <w:pPrChange w:id="30" w:author="Alice">
                        <w:pPr><w:jc w:val="left"/><w:rPr><w:ins w:id="999" w:author="SnapshotGhost"/></w:rPr></w:pPr>
                    </w:pPrChange>
                </w:pPr>
                <w:moveFrom w:id="11" w:name="direct1" w:author="Alice"><w:r><w:delText>A</w:delText></w:r></w:moveFrom>
                <w:moveTo w:id="12" w:name="direct1" w:author="Alice"><w:r><w:t>A</w:t></w:r></w:moveTo>
            </w:p>
        "#;
    let pkg = package_from_doc_xml(doc_body, &ResourceLimits::DEFAULT);
    let inv = RevisionInventory::scan(&pkg).unwrap();
    assert_eq!(inv.groups.len(), 2);
    assert_eq!(inv.groups[0].primary_kind, RevisionKind::FormatChange);
    assert_eq!(inv.groups[1].atoms.len(), 2);
    assert_eq!(
        inv.groups[1].revision_ids,
        BTreeSet::from(["11".to_owned(), "12".to_owned()])
    );
    assert!(!inv.reviewers.contains(&"SnapshotGhost".to_owned()));

    let hide_fmt = MarkupFilter {
        show_formatting: false,
        ..MarkupFilter::default()
    };
    let next = inv.next_group(None, &hide_fmt).unwrap();
    assert_eq!(next.group_id, inv.groups[1].group_id);
}

#[test]
fn inventory_ignores_move_range_markers_inside_pr_change_snapshots() {
    let doc_body = r#"
            <w:p>
                <w:pPr>
                    <w:jc w:val="center"/>
                    <w:pPrChange w:id="30" w:author="Alice">
                        <w:pPr>
                            <w:moveFromRangeStart w:id="900" w:name="m1" w:author="Ghost"/>
                            <w:moveFromRangeEnd w:id="900"/>
                            <w:moveToRangeStart w:id="901" w:name="m1" w:author="Ghost"/>
                            <w:moveToRangeEnd w:id="901"/>
                        </w:pPr>
                    </w:pPrChange>
                </w:pPr>
                <w:moveFrom w:id="11" w:name="m1" w:author="Alice"><w:r><w:delText>A</w:delText></w:r></w:moveFrom>
                <w:moveTo w:id="12" w:name="m1" w:author="Alice"><w:r><w:t>A</w:t></w:r></w:moveTo>
            </w:p>
            <w:p>
                <w:pPr>
                    <w:pPrChange w:id="31" w:author="Alice">
                        <w:pPr>
                            <w:moveFromRangeStart w:id="902" w:name="archived_open" w:author="Ghost"/>
                        </w:pPr>
                    </w:pPrChange>
                </w:pPr>
                <w:moveFrom w:id="13" w:author="Alice"><w:r><w:delText>Unpaired</w:delText></w:r></w:moveFrom>
            </w:p>
        "#;
    let pkg = package_from_doc_xml(doc_body, &ResourceLimits::DEFAULT);
    let inv = RevisionInventory::scan(&pkg).unwrap();

    assert_eq!(inv.groups.len(), 4);
    let move_group = &inv.groups[1];
    assert_eq!(
        move_group.revision_ids,
        BTreeSet::from(["11".to_owned(), "12".to_owned()])
    );
    assert!(!move_group.revision_ids.contains("900"));
    assert!(!move_group.revision_ids.contains("901"));

    let unpaired_move_group = &inv.groups[3];
    assert_eq!(
        unpaired_move_group.revision_ids,
        BTreeSet::from(["13".to_owned()])
    );
    assert!(!unpaired_move_group.revision_ids.contains("902"));
    assert!(!inv.reviewers.contains(&"Ghost".to_owned()));
}

#[test]
fn inventory_scans_headers_footers_footnotes_and_endnotes_deterministically() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId4" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/><Relationship Id="rId5" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rId6" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:ins w:id="1" w:author="Alice"><w:r><w:t>Body</w:t></w:r></w:ins></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let hdr = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:ins w:id="2" w:author="Alice"><w:r><w:t>Hdr</w:t></w:r></w:ins></w:p></w:hdr>"#
    );
    let ftr = format!(
        r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:del w:id="3" w:author="Bob"><w:r><w:delText>Ftr</w:delText></w:r></w:del></w:p></w:ftr>"#
    );
    let fn_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:ins w:id="4" w:author="Alice"><w:r><w:t>Fn</w:t></w:r></w:ins></w:p></w:footnote></w:footnotes>"#
    );
    let en_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:ins w:id="5" w:author="Bob"><w:r><w:t>En</w:t></w:r></w:ins></w:p></w:endnote></w:endnotes>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/header1.xml".to_owned(), hdr.as_bytes()),
        ("word/footer1.xml".to_owned(), ftr.as_bytes()),
        ("word/footnotes.xml".to_owned(), fn_xml.as_bytes()),
        ("word/endnotes.xml".to_owned(), en_xml.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let inv = RevisionInventory::scan(&pkg).unwrap();
    let parts: Vec<PartId> = inv
        .groups
        .iter()
        .map(|g| g.primary_part_id.clone())
        .collect();
    assert_eq!(
        parts,
        vec![
            PartId::new("word/document.xml").unwrap(),
            PartId::new("word/header1.xml").unwrap(),
            PartId::new("word/footer1.xml").unwrap(),
            PartId::new("word/footnotes.xml").unwrap(),
            PartId::new("word/endnotes.xml").unwrap(),
        ]
    );
}

#[test]
fn inventory_enforces_max_scan_nodes_and_max_revisions_limits() {
    let mut limits = ResourceLimits::DEFAULT;
    limits.max_inflate_ratio = 10_000;

    let mut many_paras = String::with_capacity(MAX_REVIEW_SCAN_NODES * 7);
    for _ in 0..=MAX_REVIEW_SCAN_NODES {
        many_paras.push_str("<w:p/>");
    }
    let pkg_nodes = package_from_doc_xml(&many_paras, &limits);
    assert!(matches!(
        RevisionInventory::scan(&pkg_nodes),
        Err(ReviewError::ResourceLimitExceeded(_))
    ));

    let mut many_revs = String::from("<w:p>");
    for idx in 1..=(MAX_REVISIONS_PER_DOCUMENT + 1) {
        many_revs.push_str(&format!(r#"<w:ins w:id="{idx}" w:author="A"/>"#));
    }
    many_revs.push_str("</w:p>");
    let pkg_revs = package_from_doc_xml(&many_revs, &limits);
    assert!(matches!(
        RevisionInventory::scan(&pkg_revs),
        Err(ReviewError::ResourceLimitExceeded(_))
    ));

    // Deeply nested unlocked <w:ins> inside an unlocked <w:sdt> shares MAX_REVIEW_SCAN_NODES budget.
    let mut nested = String::from("<w:p>");
    for _ in 0..700 {
        nested.push_str("<w:r><w:t>x</w:t></w:r>");
    }
    nested.push_str("</w:p>");
    for idx in 1..=200 {
        nested = format!(r#"<w:ins w:id="{idx}" w:author="A">{nested}</w:ins>"#);
    }
    let sdt_doc = format!(r#"<w:sdt><w:sdtPr/><w:sdtContent>{nested}</w:sdtContent></w:sdt>"#);
    let pkg_nested_sdt = package_from_doc_xml(&sdt_doc, &limits);
    assert!(matches!(
        RevisionInventory::scan(&pkg_nested_sdt),
        Err(ReviewError::ResourceLimitExceeded(_))
    ));
}

#[test]
fn inventory_scans_cell_numbering_custom_xml_del_instr_and_comments_with_filters() {
    use rocx_store::{CONTENT_TYPE_COMMENTS, REL_TYPE_COMMENTS};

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
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p>
                <w:pPr><w:numPr><w:numberingChange w:id="1" w:author="Alice" w:original="%1."/></w:numPr></w:pPr>
                <w:customXmlInsRangeStart w:id="2" w:author="Alice" w:displacedByCustomXml="next"/>
                <w:customXmlInsRangeStart w:id="99" w:author="Ghost"/>
                <w:customXmlDelRangeStart w:id="3" w:author="Bob"/>
                <w:customXmlMoveFromRangeStart w:id="4" w:author="Carol"/>
                <w:customXmlMoveToRangeStart w:id="5" w:author="Carol"/>
                <w:del w:id="6" w:author="Bob"><w:r><w:delInstrText>MERGEFIELD Name</w:delInstrText></w:r></w:del>
                <w:customXmlInsRangeEnd w:id="2" w:displacedByCustomXml="prev"/>
                <w:customXmlDelRangeEnd w:id="3"/>
                <w:customXmlMoveFromRangeEnd w:id="4"/>
                <w:customXmlMoveToRangeEnd w:id="5"/>
              </w:p>
              <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                  <w:tc><w:tcPr><w:cellIns w:id="7" w:author="Alice"/></w:tcPr><w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>LockedCell</w:t></w:r></w:p></w:sdtContent></w:sdt></w:tc>
                </w:tr>
              </w:tbl>
              <w:sectPr/>
            </w:body></w:document>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="Alice"><w:p><w:ins w:id="8" w:author="Alice"><w:r><w:t>ReplyEdit</w:t></w:r></w:ins></w:p></w:comment></w:comments>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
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
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let inv = RevisionInventory::scan(&pkg).unwrap();
    let kinds: Vec<RevisionKind> = inv.groups.iter().map(|g| g.primary_kind).collect();
    assert_eq!(
        kinds,
        vec![
            RevisionKind::NumberingChange,
            RevisionKind::CustomXmlInsert,
            RevisionKind::CustomXmlDelete,
            RevisionKind::CustomXmlMoveFrom,
            RevisionKind::CustomXmlMoveTo,
            RevisionKind::Deletion,
            RevisionKind::TableCellInsert,
            RevisionKind::Insertion,
        ]
    );
    assert!(inv.groups[5].atoms[0].summary_text().contains("MERGEFIELD"));
    assert!(
        inv.groups[6].locked,
        "locked SDT in cell marks cellIns locked"
    );
    assert_eq!(
        inv.groups[7].primary_part_id,
        PartId::new("word/comments.xml").unwrap()
    );

    let no_fmt = MarkupFilter {
        show_formatting: false,
        ..MarkupFilter::default()
    };
    assert!(
        !inv.groups
            .iter()
            .any(|g| { g.primary_kind == RevisionKind::NumberingChange && g.is_visible(&no_fmt) })
    );
}
