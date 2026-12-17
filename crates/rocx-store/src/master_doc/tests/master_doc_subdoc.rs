use super::*;

#[test]
fn master_doc_subdoc_crud_and_book_assembly_remaps_ids_and_validates() {
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    assert!(list_master_subdocs(store.package()).is_empty());
    assert_invalid_targets_rejected(&mut store);

    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "chapters/ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert ch1");
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "chapters/ch2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert ch2");

    let entries = list_master_subdocs(store.package());
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].target_path, "chapters/ch1.docx");
    assert_eq!(entries[1].target_path, "chapters/ch2.docx");
    assert!(package_has_subdocs(store.package()));

    let r0 = entries[0].rel_id.clone();
    let r1 = entries[1].rel_id.clone();
    assert_reorder_undo_redo(&mut store, &r0, &r1);

    let ch1 = build_chapter_package(
        "Chapter One",
        b"PNG_ONE",
        "https://example.com/ch1",
        "Intro",
        "NoteOne",
        Some("ChapterOneStyle"),
        Some(BibSource {
            tag: "Smith2024".to_owned(),
            source_type: BibSourceType::Book,
            title: "First Book".to_owned(),
            authors: vec![BibAuthor {
                first: "Alice".to_owned(),
                middle: String::new(),
                last: "Smith".to_owned(),
                corporate: None,
            }],
            year: "2024".to_owned(),
            ..BibSource::default()
        }),
    );
    let ch2 = build_chapter_package(
        "Chapter Two",
        b"PNG_TWO",
        "https://example.com/ch2",
        "Intro",
        "NoteTwo",
        Some("ChapterTwoStyle"),
        Some(BibSource {
            tag: "Smith2024".to_owned(),
            source_type: BibSourceType::Book,
            title: "Different Second Book".to_owned(),
            authors: vec![BibAuthor {
                first: "Bob".to_owned(),
                middle: String::new(),
                last: "Smith".to_owned(),
                corporate: None,
            }],
            year: "2025".to_owned(),
            ..BibSource::default()
        }),
    );

    let assembled = assemble_master_document(
        store.package(),
        &[("chapters/ch1.docx", &ch1), ("chapters/ch2.docx", &ch2)],
        true,
    )
    .expect("assemble book");
    assert_assembled_book_invariants(&assembled);
    assert_unlink_remove_and_readonly_guard(&store, ch1, &r0, &r1);
    let _ = MAX_MASTER_SUBDOCS;
}

#[test]
fn master_doc_rejects_over_64_subdocs_and_nested_recursion() {
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    for i in 0..MAX_MASTER_SUBDOCS {
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: format!("ch_{i}.docx"),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert within cap");
    }
    assert!(
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch_64.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .is_err()
    );

    let mut single_master = TreePackageStore::new(OoxmlPackage::new_blank());
    single_master
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "nested.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    let mut nested_sub = TreePackageStore::new(OoxmlPackage::new_blank());
    nested_sub
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "leaf.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(
        assemble_master_document(
            single_master.package(),
            &[("nested.docx", nested_sub.package())],
            true,
        )
        .is_err()
    );
}

#[test]
fn master_doc_merges_note_namespaces_and_body_bookmark_remaps() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let master_fn = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}" xmlns:cust="urn:master:ns"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote></w:footnotes>"#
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
        ("word/footnotes.xml".to_owned(), master_fn.as_bytes()),
    ])
    .unwrap();
    let master_pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut store = TreePackageStore::new(master_pkg);
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    let ch1 = build_note_ns_chapter(
        "Ch1",
        b"FN_PNG_1",
        "https://example.com/fn1",
        "urn:ch1:ns",
        "Intro",
    );
    let ch2 = build_note_ns_chapter(
        "Ch2",
        b"FN_PNG_2",
        "https://example.com/fn2",
        "urn:ch2:ns",
        "Intro",
    );

    let assembled = assemble_master_document(
        store.package(),
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
        true,
    )
    .expect("assemble book with note drawings/hyperlinks");
    validate_package_invariants(&assembled).expect("valid invariants");

    let roundtrip = assembled.to_bytes().expect("serialize assembled");
    let (reopened, _) =
        OoxmlPackage::from_bytes(&roundtrip, &ResourceLimits::DEFAULT).expect("reopen valid XML");
    validate_package_invariants(&reopened).expect("reopened invariants");

    for part_path in ["word/footnotes.xml", "word/endnotes.xml"] {
        let part = reopened
            .part(&PartId::new(part_path).unwrap())
            .unwrap_or_else(|| panic!("missing {part_path}"));
        let prefixes: Vec<&str> = part
            .root
            .namespace_bindings()
            .iter()
            .map(|b| b.prefix.as_str())
            .collect();
        for req in ["w", "r", "a", "wp", "pic"] {
            assert!(
                prefixes.contains(&req),
                "{part_path} root missing xmlns:{req}, had {prefixes:?}"
            );
        }
        let mut instrs = Vec::new();
        collect_field_instrs(&part.root, &mut instrs);
        assert!(
            instrs.iter().any(|s| s.contains("Intro_ch2")),
            "{part_path} should remap body bookmark REF to Intro_ch2, got {instrs:?}"
        );
    }
}

#[test]
fn master_doc_rewrites_substring_colliding_quoted_and_multirun_fields() {
    let build_field_chapter = |title: &str, year: &str, body_xml: &str| -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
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
        let mut pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut bib = BibliographyStore {
            selected_style: CitationStyle::Apa,
            ..BibliographyStore::default()
        };
        bib.sources.insert(
            "CIT".to_owned(),
            BibSource {
                tag: "CIT".to_owned(),
                source_type: BibSourceType::Book,
                title: title.to_owned(),
                authors: vec![BibAuthor {
                    first: "Ada".to_owned(),
                    middle: String::new(),
                    last: "Lovelace".to_owned(),
                    corporate: None,
                }],
                year: year.to_owned(),
                ..BibSource::default()
            },
        );
        write_bibliography_to_package_with_parts(&mut pkg, &bib).unwrap();
        pkg
    };

    let ch1_body = r#"<w:p>
            <w:bookmarkStart w:id="0" w:name="F"/><w:bookmarkEnd w:id="0"/>
            <w:bookmarkStart w:id="1" w:name="PAGE"/><w:bookmarkEnd w:id="1"/>
            <w:bookmarkStart w:id="2" w:name="NOTE"/><w:bookmarkEnd w:id="2"/>
            <w:bookmarkStart w:id="3" w:name="Intro"/><w:bookmarkEnd w:id="3"/>
            <w:r><w:t>Chapter 1</w:t></w:r>
        </w:p>"#;
    let ch2_body = r#"<w:p>
            <w:bookmarkStart w:id="0" w:name="F"/><w:bookmarkEnd w:id="0"/>
            <w:bookmarkStart w:id="1" w:name="PAGE"/><w:bookmarkEnd w:id="1"/>
            <w:bookmarkStart w:id="2" w:name="NOTE"/><w:bookmarkEnd w:id="2"/>
            <w:bookmarkStart w:id="3" w:name="Intro"/><w:bookmarkEnd w:id="3"/>
            <w:fldSimple w:instr="CITATION CIT \l 1033"><w:r><w:t>(CIT)</w:t></w:r></w:fldSimple>
            <w:fldSimple w:instr="REF F \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
            <w:fldSimple w:instr="PAGEREF PAGE \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
            <w:fldSimple w:instr="NOTEREF NOTE \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
            <w:fldSimple w:instr='REF "Intro" \h'><w:r><w:t>1</w:t></w:r></w:fldSimple>
            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
            <w:r><w:instrText xml:space="preserve"> REF </w:instrText></w:r>
            <w:r><w:instrText>"In</w:instrText></w:r>
            <w:r><w:instrText>tro" \h </w:instrText></w:r>
            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
            <w:r><w:t>1</w:t></w:r>
            <w:r><w:fldChar w:fldCharType="end"/></w:r>
            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
            <w:r><w:instrText xml:space="preserve"> CITATION </w:instrText></w:r>
            <w:r><w:instrText>CIT </w:instrText></w:r>
            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
            <w:r><w:t>(CIT)</w:t></w:r>
            <w:r><w:fldChar w:fldCharType="end"/></w:r>
        </w:p>"#;
    let ch1 = build_field_chapter("Title One", "2020", ch1_body);
    let ch2 = build_field_chapter("Title Two", "2021", ch2_body);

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
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    let assembled = assemble_master_document(
        store.package(),
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
        true,
    )
    .expect("assemble book");
    validate_package_invariants(&assembled).expect("valid invariants");

    let mut instrs = Vec::new();
    collect_field_instrs(&assembled.main_part().root, &mut instrs);
    assert!(
        instrs.iter().any(|s| s == r"CITATION CIT_ch2 \l 1033"),
        "got {instrs:?}"
    );
    assert!(
        instrs.iter().any(|s| s == r"REF F_ch2 \h"),
        "got {instrs:?}"
    );
    assert!(
        instrs.iter().any(|s| s == r"PAGEREF PAGE_ch2 \h"),
        "got {instrs:?}"
    );
    assert!(
        instrs.iter().any(|s| s == r"NOTEREF NOTE_ch2 \h"),
        "got {instrs:?}"
    );
    assert!(
        instrs.iter().any(|s| s == r#"REF "Intro_ch2" \h"#),
        "got {instrs:?}"
    );
    assert!(
        instrs.iter().any(|s| s == r#" REF "Intro_ch2" \h "#),
        "got {instrs:?}"
    );
    assert!(
        instrs.iter().any(|s| s == " CITATION CIT_ch2 "),
        "got {instrs:?}"
    );
}

#[test]
fn master_doc_preserves_chapter_sectpr_no_hf_orphans_and_breaks() {
    let master_pkg = build_hf_chapter("Master Cover", "Master Header", None, "12240", "15840");
    let ch1 = build_hf_chapter(
        "Chapter One",
        "Ch1 Header",
        Some("Ch1 Footer"),
        "15840",
        "12240",
    );
    let ch2 = build_hf_chapter("Chapter Two", "Ch2 Header", None, "11906", "16838");

    let mut store = TreePackageStore::new(master_pkg);
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    // 1) With section breaks enabled: cover section break + chapter 1 & 2 sectPrs & H/F preserved.
    let assembled = assemble_master_document(
        store.package(),
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
        true,
    )
    .expect("assemble with section breaks");
    validate_package_invariants(&assembled).expect("valid assembled");
    assert_zero_orphan_hf_parts(&assembled);

    let body = crate::ops::section::find_body(assembled.main_part()).unwrap();
    let mid_sects: Vec<&crate::OoxmlElement> = body
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .filter(|e| e.is_wml("p"))
        .filter_map(|p| {
            p.children
                .iter()
                .filter_map(|c| c.as_element())
                .find(|c| c.is_wml("pPr"))
                .and_then(|ppr| {
                    ppr.children
                        .iter()
                        .filter_map(|c| c.as_element())
                        .find(|c| c.is_wml("sectPr"))
                        .map(std::sync::Arc::as_ref)
                })
        })
        .collect();
    // Cover break + Ch1 break = 2 mid-body sectPrs, plus Ch2 trailing body sectPr.
    assert_eq!(mid_sects.len(), 2, "expected cover break + ch1 break");
    let ch1_pg_sz = mid_sects[1]
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("pgSz"))
        .expect("ch1 pgSz");
    assert_eq!(ch1_pg_sz.wml_attr("w"), Some("15840"));

    let trailing = crate::ops::section::body_sect_pr(body).expect("trailing sectPr");
    let ch2_pg_sz = trailing
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("pgSz"))
        .expect("ch2 pgSz");
    assert_eq!(ch2_pg_sz.wml_attr("w"), Some("11906"));

    let bytes = assembled.to_bytes().unwrap();
    let _ = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

    // 2) With section breaks disabled: no orphaned ch1/ch2 H/F parts left behind.
    let flat = assemble_master_document(
        store.package(),
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
        false,
    )
    .expect("assemble without section breaks");
    validate_package_invariants(&flat).expect("valid flat");
    assert_zero_orphan_hf_parts(&flat);

    // 3) Middle-chapter unlinking between preceding Cover and following ch2 keeps leading + trailing breaks.
    let entries = list_master_subdocs(store.package());
    let r1 = entries[0].rel_id.clone();
    store
        .apply_lifecycle_op(
            &LifecycleOp::ReplaceSubDocumentWithBlocks {
                rel_id: r1,
                subdoc_package: Box::new(ch1),
                insert_section_break: true,
            },
            TransactionOptions::interactive(),
        )
        .expect("unlink middle chapter");
    assert_zero_orphan_hf_parts(store.package());
    let unlinked_body = crate::ops::section::find_body(store.package().main_part()).unwrap();
    let unlink_mid_sects: Vec<&crate::OoxmlElement> = unlinked_body
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .filter(|e| e.is_wml("p"))
        .filter_map(|p| {
            p.children
                .iter()
                .filter_map(|c| c.as_element())
                .find(|c| c.is_wml("pPr"))
                .and_then(|ppr| {
                    ppr.children
                        .iter()
                        .filter_map(|c| c.as_element())
                        .find(|c| c.is_wml("sectPr"))
                        .map(std::sync::Arc::as_ref)
                })
        })
        .collect();
    assert_eq!(
        unlink_mid_sects.len(),
        2,
        "middle chapter unlink must emit leading + trailing breaks"
    );
    let unlinked_ch1_pg_sz = unlink_mid_sects[1]
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("pgSz"))
        .expect("unlinked ch1 pgSz");
    assert_eq!(unlinked_ch1_pg_sz.wml_attr("w"), Some("15840"));
}

#[test]
fn master_doc_ecma376_paragraph_wrapping_and_legacy_mixed_compat() {
    // 1) InsertSubDocument wraps <w:subDoc/> inside <w:p> child of w:body.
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
    let body = crate::ops::section::find_body(store.package().main_part()).unwrap();
    let wrapper_p = body
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| {
            e.is_wml("p")
                && e.children
                    .iter()
                    .any(|c| c.as_element().is_some_and(|s| s.is_wml("subDoc")))
        })
        .expect("inserted subDoc must be wrapped in w:p");
    assert_eq!(wrapper_p.kind, crate::NodeKind::Paragraph);
    let serialized = String::from_utf8(
        crate::serialize::serialize_ooxml_part(store.package().main_part()).unwrap(),
    )
    .unwrap();
    assert!(serialized.contains("<w:p><w:subDoc "));

    // 2) Mixed legacy bare <w:subDoc/> + <w:p><w:subDoc/></w:p> + <w:p> with sibling runs.
    let mixed_rels = format!(
        r#"<Relationship Id="rId10" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch1.docx" TargetMode="External"/>
               <Relationship Id="rId11" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch2.docx" TargetMode="External"/>
               <Relationship Id="rId12" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch3.docx" TargetMode="External"/>"#
    );
    let mixed_body = r#"
            <w:subDoc r:id="rId10"/>
            <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:subDoc r:id="rId11"/></w:p>
            <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Before</w:t></w:r><w:subDoc r:id="rId12"/><w:r><w:t>After</w:t></w:r></w:p>
        "#;
    let mixed_pkg = build_master_with_raw_body(mixed_body, &mixed_rels);
    assert_eq!(
        list_master_subdocs(&mixed_pkg)
            .iter()
            .map(|e| e.rel_id.as_str())
            .collect::<Vec<_>>(),
        vec!["rId10", "rId11", "rId12"]
    );

    // Reorder across mixed bare + wrapped hosts.
    let mut mixed_store = TreePackageStore::new(mixed_pkg);
    mixed_store
        .apply_lifecycle_op(
            &LifecycleOp::ReorderSubDocuments {
                rel_ids: vec!["rId12".to_owned(), "rId10".to_owned(), "rId11".to_owned()],
            },
            TransactionOptions::interactive(),
        )
        .expect("reorder mixed hosts");
    assert_eq!(
        list_master_subdocs(mixed_store.package())
            .iter()
            .map(|e| e.rel_id.as_str())
            .collect::<Vec<_>>(),
        vec!["rId12", "rId10", "rId11"]
    );

    // Remove rId11 (only non-pPr child of w:p): removes enclosing w:p.
    let before_p_count = crate::ops::section::find_body(mixed_store.package().main_part())
        .unwrap()
        .children
        .iter()
        .filter(|n| n.as_element().is_some_and(|e| e.is_wml("p")))
        .count();
    mixed_store
        .apply_lifecycle_op(
            &LifecycleOp::RemoveSubDocument {
                rel_id: "rId11".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("remove wrapped pure subdoc");
    let after_p_count = crate::ops::section::find_body(mixed_store.package().main_part())
        .unwrap()
        .children
        .iter()
        .filter(|n| n.as_element().is_some_and(|e| e.is_wml("p")))
        .count();
    assert_eq!(after_p_count, before_p_count - 1);

    // Remove rId12 (sibling runs present): preserves w:p and sibling runs!
    mixed_store
        .apply_lifecycle_op(
            &LifecycleOp::RemoveSubDocument {
                rel_id: "rId12".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("remove inline subdoc with sibling runs");
    let mut texts = Vec::new();
    collect_all_para_texts(&mixed_store.package().main_part().root, &mut texts);
    assert!(texts.iter().any(|t| t == "BeforeAfter"));
    assert_eq!(list_master_subdocs(mixed_store.package()).len(), 1);

    // 3) Split & hoist on assemble_master_document and ReplaceSubDocumentWithBlocks.
    let ch1 = build_chapter_package(
        "LegacyBody",
        b"P1",
        "https://a.test",
        "B1",
        "N1",
        None,
        None,
    );
    let ch2 = build_chapter_package(
        "PureWrapped",
        b"P2",
        "https://b.test",
        "B2",
        "N2",
        None,
        None,
    );
    let ch3 = build_chapter_package(
        "InlineSplit",
        b"P3",
        "https://c.test",
        "B3",
        "N3",
        None,
        None,
    );

    let fresh_mixed = build_master_with_raw_body(mixed_body, &mixed_rels);
    let assembled = assemble_master_document(
        &fresh_mixed,
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2), ("ch3.docx", &ch3)],
        false,
    )
    .expect("assemble mixed");
    validate_package_invariants(&assembled).expect("valid assembled");

    // Verify NO <w:p> is nested inside another <w:p>, and Before/InlineSplit/After are hoisted in order.
    let assembled_body = crate::ops::section::find_body(assembled.main_part()).unwrap();
    for child in &assembled_body.children {
        if let Some(p) = child.as_element()
            && p.is_wml("p")
        {
            assert!(
                !p.children
                    .iter()
                    .any(|c| c.as_element().is_some_and(|e| e.is_wml("p"))),
                "w:p must never be nested inside w:p"
            );
        }
    }
    let mut body_texts = Vec::new();
    collect_all_para_texts(assembled_body, &mut body_texts);
    assert_eq!(
        body_texts,
        vec![
            "LegacyBodyLink",
            "PureWrappedLink",
            "Before",
            "InlineSplitLink",
            "After"
        ]
    );

    // Also verify ReplaceSubDocumentWithBlocks splits & hoists [Before, InlineSplitLink, After] with section breaks.
    let mut split_store = TreePackageStore::new(fresh_mixed);
    split_store
        .apply_lifecycle_op(
            &LifecycleOp::ReplaceSubDocumentWithBlocks {
                rel_id: "rId12".to_owned(),
                subdoc_package: Box::new(ch3),
                insert_section_break: true,
            },
            TransactionOptions::interactive(),
        )
        .expect("unlink split subdoc");
    let mut unlink_texts = Vec::new();
    collect_all_para_texts(&split_store.package().main_part().root, &mut unlink_texts);
    assert!(unlink_texts.contains(&"Before".to_owned()));
    assert!(unlink_texts.contains(&"InlineSplitLink".to_owned()));
    assert!(unlink_texts.contains(&"After".to_owned()));
}
