use super::*;

#[test]
fn master_doc_extract_preserves_base_docprops_and_theme() {
    use super::super::{
        extract_blocks_to_subdocument_package, merge_subdocs_into_master_with_spans,
    };

    let ch1 = build_chapter_package(
        "Chapter One",
        b"CH1_PNG",
        "https://example.com/1",
        "BmOne",
        "NoteOne",
        Some("StyleOne"),
        None,
    );
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    let (expanded, spans) =
        merge_subdocs_into_master_with_spans(store.package(), &[("ch1.docx", &ch1)], true).unwrap();

    let mut base_with_props = ch1.clone();
    let core_xml = br#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>UntouchedBaseTitle</dc:title></cp:coreProperties>"#;
    let core_id = PartId::new("docProps/core.xml").unwrap();
    let core_part = crate::build_ooxml_part(
        core_id.clone(),
        crate::opc::CONTENT_TYPE_CORE_PROPERTIES,
        &crate::read_xml_bounded(core_xml, &ResourceLimits::DEFAULT).unwrap(),
        &mut crate::WarningCollector::new(16),
    )
    .unwrap();
    crate::ensure_part(&mut base_with_props, core_part).unwrap();
    crate::add_relationship(
        &mut base_with_props,
        None,
        crate::opc::REL_TYPE_CORE_PROPERTIES,
        "docProps/core.xml",
        crate::opc::TargetMode::Internal,
    )
    .unwrap();
    let extracted_with_props = extract_blocks_to_subdocument_package(
        &expanded,
        &spans[0].block_ids,
        None,
        Some(&base_with_props),
    )
    .expect("extract preserving base docProps");
    validate_package_invariants(&extracted_with_props).unwrap();
    assert!(extracted_with_props.part(&core_id).is_some());
}

#[test]
fn master_conversion_splits_preserve_review_threads_boundaries_sections_and_roundtrip() {
    use super::super::{
        MasterSplitSpec, build_master_document_from_splits, merge_subdocs_into_master_with_spans,
    };
    use crate::oracle::{canonical_ooxml_hash, diff_semantic_digests, semantic_digest};
    use std::collections::BTreeSet;

    let source = build_rich_monolithic_review_source();
    let before_hash = canonical_ooxml_hash(source.main_part());
    let before_digest = semantic_digest(&source);

    let splits = vec![
        MasterSplitSpec {
            start_block_idx: 1,
            end_block_idx: 3,
            target_uri: "chapters/ch1.docx".to_owned(),
        },
        MasterSplitSpec {
            start_block_idx: 3,
            end_block_idx: 5,
            target_uri: "chapters/ch2.docx".to_owned(),
        },
    ];

    // 1) Keep preamble in master and verify source is untouched.
    let bundle =
        build_master_document_from_splits(&source, &splits, true).expect("convert with preamble");
    assert_eq!(bundle.preamble_block_count, 1);
    assert_eq!(bundle.subdocuments.len(), 2);
    assert_eq!(before_hash, canonical_ooxml_hash(source.main_part()));
    assert!(diff_semantic_digests(&before_digest, &semantic_digest(&source)).is_empty());

    assert_master_preamble_review_metadata(&bundle.master_package);
    let ch1 = &bundle.subdocuments[0].package;
    let ch2 = &bundle.subdocuments[1].package;
    assert_converted_ch1(ch1);
    assert_converted_ch2(ch2);

    // 2) Round-trip: ZIP serialize/reopen + merge_subdocs_into_master_with_spans.
    let ch1_reopened = OoxmlPackage::from_bytes(&ch1.to_bytes().unwrap(), &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let ch2_reopened = OoxmlPackage::from_bytes(&ch2.to_bytes().unwrap(), &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let master_reopened = OoxmlPackage::from_bytes(
        &bundle.master_package.to_bytes().unwrap(),
        &ResourceLimits::DEFAULT,
    )
    .unwrap()
    .0;
    let (reassembled, spans) = merge_subdocs_into_master_with_spans(
        &master_reopened,
        &[
            ("chapters/ch1.docx", &ch1_reopened),
            ("chapters/ch2.docx", &ch2_reopened),
        ],
        true,
    )
    .expect("reassemble converted master");
    validate_package_invariants(&reassembled).expect("valid reassembled");
    assert_eq!(spans.len(), 2);
    let reassembled_comments = reassembled
        .part(&PartId::new("word/comments.xml").unwrap())
        .unwrap();
    let mut reassembled_ids = BTreeSet::new();
    for ch in &reassembled_comments.root.children {
        if let Some(e) = ch.as_element()
            && let Some(id) = e.wml_attr("id")
        {
            assert!(
                reassembled_ids.insert(id.to_owned()),
                "duplicate comment id `{id}` after reassembly"
            );
        }
    }
    assert_eq!(reassembled_ids.len(), 13);

    // 3) Without preamble kept in master.
    let no_preamble_bundle = build_master_document_from_splits(&source, &splits, false)
        .expect("convert without preamble");
    assert_eq!(no_preamble_bundle.preamble_block_count, 0);
    validate_package_invariants(&no_preamble_bundle.master_package).unwrap();
    assert!(
        no_preamble_bundle
            .master_package
            .part(&PartId::new("word/comments.xml").unwrap())
            .is_none()
    );
    assert_eq!(
        list_master_subdocs(&no_preamble_bundle.master_package).len(),
        2
    );
}

#[test]
fn master_conversion_balances_table_boundary_and_forward_sectpr_inheritance() {
    use super::super::{MasterSplitSpec, build_master_document_from_splits};

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
            </Relationships>"#
    );
    // Block 0: table opening comment 7 and moveToRangeStart 9
    // Block 1: table closing comment 7 and moveToRangeEnd 9 (and empty section break paragraph after split 0)
    // Block 2: empty section break paragraph carrying pgSz w="9000"
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:tbl><w:tr><w:tc><w:p><w:commentRangeStart w:id="7"/><w:moveToRangeStart w:id="9"/><w:r><w:t>T1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    <w:tbl><w:tr><w:tc><w:p><w:commentRangeEnd w:id="7"/><w:r><w:commentReference w:id="7"/></w:r><w:moveToRangeEnd w:id="9"/><w:r><w:t>T2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    <w:p><w:pPr><w:sectPr><w:pgSz w:w="9000" w:h="14000"/></w:sectPr></w:pPr></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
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
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;

    let splits = vec![
        MasterSplitSpec {
            start_block_idx: 0,
            end_block_idx: 1,
            target_uri: "t1.docx".to_owned(),
        },
        MasterSplitSpec {
            start_block_idx: 1,
            end_block_idx: 2,
            target_uri: "t2.docx".to_owned(),
        },
    ];
    let bundle = build_master_document_from_splits(&pkg, &splits, false).unwrap();

    let t1 = &bundle.subdocuments[0].package;
    validate_package_invariants(t1).unwrap();
    let t1_body = crate::ops::section::find_body(t1.main_part()).unwrap();
    // Forward-scanned sectPr from block 2 (w=9000) inherited by t1 and t2.
    let t1_sect = crate::ops::section::body_sect_pr(t1_body).unwrap();
    assert_eq!(
        crate::ops::section::sect_child(t1_sect, "pgSz")
            .unwrap()
            .wml_attr("w"),
        Some("9000")
    );
    // Clean trailing paragraph created after table for closing markers.
    let mut t1_ends = Vec::new();
    collect_marker_ids_by_local(t1_body, "commentRangeEnd", &mut t1_ends);
    assert_eq!(t1_ends, vec!["7"]);
    assert_eq!(count_elem_name(t1_body, "commentReference"), 1);
    assert_eq!(count_elem_name(t1_body, "moveToRangeEnd"), 1);

    let t2 = &bundle.subdocuments[1].package;
    validate_package_invariants(t2).unwrap();
    let t2_body = crate::ops::section::find_body(t2.main_part()).unwrap();
    // Clean leading paragraph created before table for opening markers.
    let mut t2_starts = Vec::new();
    collect_marker_ids_by_local(t2_body, "commentRangeStart", &mut t2_starts);
    assert_eq!(t2_starts, vec!["7"]);
    assert_eq!(count_elem_name(t2_body, "moveToRangeStart"), 1);
}

#[test]
fn master_conversion_rejects_invalid_splits_already_master_and_over_cap() {
    use super::super::{MasterSplitSpec, build_master_document_from_splits};
    use crate::StoreError;
    use rocx_contracts::EngineError;

    // Build source with 3 body paragraphs.
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
            </Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>0</w:t></w:r></w:p><w:p><w:r><w:t>1</w:t></w:r></w:p><w:p><w:r><w:t>2</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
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
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;

    // Empty splits.
    assert!(matches!(
        build_master_document_from_splits(&pkg, &[], false),
        Err(StoreError::InvalidArgs(_))
    ));
    // Empty range (start == end).
    assert!(matches!(
        build_master_document_from_splits(
            &pkg,
            &[MasterSplitSpec {
                start_block_idx: 1,
                end_block_idx: 1,
                target_uri: "a.docx".to_owned(),
            }],
            false
        ),
        Err(StoreError::InvalidArgs(_))
    ));
    // Out-of-bounds range.
    assert!(matches!(
        build_master_document_from_splits(
            &pkg,
            &[MasterSplitSpec {
                start_block_idx: 0,
                end_block_idx: 4,
                target_uri: "a.docx".to_owned(),
            }],
            false
        ),
        Err(StoreError::InvalidArgs(_))
    ));
    // Overlapping range.
    assert!(matches!(
        build_master_document_from_splits(
            &pkg,
            &[
                MasterSplitSpec {
                    start_block_idx: 0,
                    end_block_idx: 2,
                    target_uri: "a.docx".to_owned(),
                },
                MasterSplitSpec {
                    start_block_idx: 1,
                    end_block_idx: 3,
                    target_uri: "b.docx".to_owned(),
                },
            ],
            false
        ),
        Err(StoreError::InvalidArgs(_))
    ));
    // Duplicate target URI (case-insensitive).
    assert!(matches!(
        build_master_document_from_splits(
            &pkg,
            &[
                MasterSplitSpec {
                    start_block_idx: 0,
                    end_block_idx: 1,
                    target_uri: "Ch1.docx".to_owned(),
                },
                MasterSplitSpec {
                    start_block_idx: 1,
                    end_block_idx: 2,
                    target_uri: "ch1.docx".to_owned(),
                },
            ],
            false
        ),
        Err(StoreError::InvalidArgs(_))
    ));
    // Hostile/invalid target URIs.
    for bad_uri in ["https://example.com/escape.docx", "CON.docx", ""] {
        assert!(
            build_master_document_from_splits(
                &pkg,
                &[MasterSplitSpec {
                    start_block_idx: 0,
                    end_block_idx: 1,
                    target_uri: bad_uri.to_owned(),
                }],
                false
            )
            .is_err(),
            "expected `{bad_uri}` to be rejected"
        );
    }
    // Exceeding MAX_MASTER_SUBDOCS (64).
    let too_many: Vec<MasterSplitSpec> = (0..=MAX_MASTER_SUBDOCS)
        .map(|i| MasterSplitSpec {
            start_block_idx: i,
            end_block_idx: i + 1,
            target_uri: format!("ch_{i}.docx"),
        })
        .collect();
    assert!(matches!(
        build_master_document_from_splits(&pkg, &too_many, false),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    // Already-master package rejected.
    let valid_bundle = build_master_document_from_splits(
        &pkg,
        &[MasterSplitSpec {
            start_block_idx: 0,
            end_block_idx: 3,
            target_uri: "only.docx".to_owned(),
        }],
        false,
    )
    .unwrap();
    assert!(matches!(
        build_master_document_from_splits(
            &valid_bundle.master_package,
            &[MasterSplitSpec {
                start_block_idx: 0,
                end_block_idx: 1,
                target_uri: "x.docx".to_owned(),
            }],
            false
        ),
        Err(StoreError::InvalidArgs(_))
    ));
}

#[test]
fn master_conversion_extract_blocks_balances_comment_ref_only_and_copies_people() {
    use super::super::extract_blocks_to_subdocument_package;
    use crate::opc::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_PEOPLE, REL_TYPE_COMMENTS, REL_TYPE_PEOPLE,
    };
    use std::collections::BTreeSet;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/people.xml" ContentType="{CONTENT_TYPE_PEOPLE}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_PEOPLE}" Target="people.xml"/>
                <Relationship Id="rId4" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
            </Relationships>"#
    );
    // Single paragraph containing only <w:commentReference w:id="5"/> (without Start or End) + <w:moveFromRangeEnd w:id="3"/>.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:pPr><w:pStyle w:val="Normal"/></w:pPr>
                        <w:moveFromRangeEnd w:id="3"/>
                        <w:r><w:t>RefOnly</w:t><w:commentReference w:id="5"/></w:r>
                    </w:p>
                    <w:sectPr/>
                </w:body>
            </w:document>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">
                <w:comment w:id="5" w:author="Alice"><w:p w14:paraId="55550001"><w:r><w:t>Root5</w:t></w:r></w:p></w:comment>
            </w:comments>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
    let people = r#"<w15:people xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:person w15:author="Alice"/></w15:people>"#;
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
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
        ("word/people.xml".to_owned(), people.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;

    let body = crate::ops::section::find_body(pkg.main_part()).unwrap();
    let p_id = body.children[0].as_element().unwrap().id;
    let extracted = extract_blocks_to_subdocument_package(&pkg, &[p_id], None, None).unwrap();
    validate_package_invariants(&extracted).unwrap();

    let ex_body = crate::ops::section::find_body(extracted.main_part()).unwrap();
    let ex_para = ex_body.children[0].as_element().unwrap();
    // pPr remains at index 0!
    assert!(ex_para.children[0].as_element().unwrap().is_wml("pPr"));
    assert_eq!(count_elem_name(ex_para, "commentRangeStart"), 1);
    assert_eq!(count_elem_name(ex_para, "commentRangeEnd"), 1);
    assert_eq!(count_elem_name(ex_para, "commentReference"), 1);
    assert_eq!(count_elem_name(ex_para, "moveFromRangeStart"), 1);
    assert_eq!(count_elem_name(ex_para, "moveFromRangeEnd"), 1);
    assert!(
        extracted
            .part(&PartId::new("word/people.xml").unwrap())
            .is_some()
    );
    let ex_settings = extracted
        .part(&PartId::new("word/settings.xml").unwrap())
        .unwrap();
    assert_eq!(count_elem_name(&ex_settings.root, "trackRevisions"), 1);
    let ex_cmts = extracted
        .part(&PartId::new("word/comments.xml").unwrap())
        .unwrap();
    let ids: BTreeSet<&str> = ex_cmts
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element()?.wml_attr("id"))
        .collect();
    assert_eq!(ids, ["5"].into_iter().collect());
}
