use super::*;

#[test]
fn compare_syncs_refs_in_new_footnotes_and_inserted_table_rows() {
    use rocx_store::{
        REL_TYPE_HYPERLINK, WarningCollector, add_relationship, build_ooxml_part, ensure_part,
        read_xml_bounded,
    };

    let mut orig = build_test_pkg(&TestPkgParts {
        body_xml: r#"
                <w:p><w:r><w:t>Doc</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Keep</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            "#,
        settings_xml: "",
        ..Default::default()
    });
    let mut rev = build_test_pkg(&TestPkgParts {
        body_xml: r#"
                <w:p><w:r><w:t xml:space="preserve">Doc </w:t><w:footnoteReference w:id="2"/></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Keep</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:p><w:pPr><w:pStyle w:val="RowCustomStyle"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="4"/></w:numPr><w:rPr><w:rStyle w:val="RowRunStyle"/></w:rPr></w:pPr><w:r><w:t>Inserted row</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            "#,
        settings_xml: "",
        footnotes_xml: Some(&format!(
            r#"<w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="2"><w:p><w:pPr><w:pStyle w:val="FnCustomStyle"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="4"/></w:numPr></w:pPr><w:hyperlink r:id="rIdFnLink"><w:r><w:t>Fn Link</w:t></w:r></w:hyperlink></w:p></w:footnote></w:footnotes>"#
        )),
        styles_extra: r#"
                <w:style w:type="paragraph" w:styleId="FnCustomStyle"><w:name w:val="FnCustomStyle"/><w:rPr><w:i/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="RowCustomStyle"><w:name w:val="RowCustomStyle"/><w:rPr><w:b/></w:rPr></w:style>
                <w:style w:type="character" w:styleId="RowRunStyle"><w:name w:val="RowRunStyle"/><w:rPr><w:b/></w:rPr></w:style>
            "#,
        ..Default::default()
    });
    add_numbered_def(&mut orig, "1", "0", "decimal");
    add_numbered_def(&mut rev, "4", "0", "bullet");

    let fn_pid = PartId::new("word/footnotes.xml").expect("fn pid");
    let rev_fn_rel = add_relationship(
        &mut rev,
        Some(&fn_pid),
        REL_TYPE_HYPERLINK,
        "https://example.org/footnote",
        rocx_store::TargetMode::External,
    )
    .expect("fn link");
    let rev_fn_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="2"><w:p><w:pPr><w:pStyle w:val="FnCustomStyle"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="4"/></w:numPr></w:pPr><w:hyperlink r:id="{rev_fn_rel}"><w:r><w:t>Fn Link</w:t></w:r></w:hyperlink></w:p></w:footnote></w:footnotes>"#
    );
    let raw_fn = read_xml_bounded(rev_fn_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("raw fn");
    let mut w = WarningCollector::new(16);
    let fn_part =
        build_ooxml_part(fn_pid.clone(), CONTENT_TYPE_FOOTNOTES, &raw_fn, &mut w).expect("fn");
    ensure_part(&mut rev, fn_part).expect("ensure fn");

    let outcome =
        compare_packages(&orig, &rev, &CompareOptions::default()).expect("note & row sync");
    validate_package_invariants(&outcome.package).expect("valid invariants");

    let fn_rels: Vec<_> = outcome
        .package
        .relationships()
        .for_owner(Some(&fn_pid))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_HYPERLINK)
        .collect();
    assert_eq!(fn_rels.len(), 1);
    assert_eq!(fn_rels[0].raw_target, "https://example.org/footnote");

    let styles_pid = rocx_store::styles_part_id(&outcome.package).expect("styles");
    let styles_root = &outcome.package.part(&styles_pid).expect("styles part").root;
    for sid in ["FnCustomStyle", "RowCustomStyle", "RowRunStyle"] {
        assert!(
            styles_root.children.iter().any(|c| {
                c.as_element()
                    .is_some_and(|e| e.wml_attr("styleId") == Some(sid))
            }),
            "missing synced style `{sid}`"
        );
    }

    let num_pid = PartId::new("word/numbering.xml").expect("num pid");
    assert_eq!(
        count_element_named(&outcome.package.part(&num_pid).expect("num").root, "num"),
        2
    );
}

#[test]
fn compare_deduplicates_repeated_colliding_media_targets() {
    use rocx_store::{REL_TYPE_IMAGE, add_relationship, ensure_raw_part};

    let media_pid = PartId::new("word/media/image1.png").expect("media pid");
    let mut orig = build_test_pkg(&TestPkgParts {
        body_xml: r#"<w:p><w:r><w:t>Start</w:t></w:r></w:p>"#,
        settings_xml: "",
        ..Default::default()
    });
    ensure_raw_part(
        &mut orig,
        media_pid.clone(),
        "image/png",
        b"ORIG_PNG_BYTES".to_vec(),
    )
    .expect("orig media");
    let orig_main = orig.main_part_id().clone();
    let orig_img_rid = add_relationship(
        &mut orig,
        Some(&orig_main),
        REL_TYPE_IMAGE,
        "media/image1.png",
        rocx_store::TargetMode::Internal,
    )
    .expect("orig img rel");
    let orig_doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:drawing r:embed="{orig_img_rid}"/></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    replace_main_body_xml(&mut orig, &orig_doc);

    let mut rev = build_test_pkg(&TestPkgParts {
        body_xml: r#"<w:p><w:r><w:t>Start</w:t></w:r></w:p>"#,
        settings_xml: "",
        ..Default::default()
    });
    ensure_raw_part(
        &mut rev,
        media_pid.clone(),
        "image/png",
        b"REV_PNG_BYTES_V2".to_vec(),
    )
    .expect("rev media");
    let rev_main = rev.main_part_id().clone();
    let rev_img_rid = add_relationship(
        &mut rev,
        Some(&rev_main),
        REL_TYPE_IMAGE,
        "media/image1.png",
        rocx_store::TargetMode::Internal,
    )
    .expect("rev img rel");
    let rev_doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:drawing r:embed="{rev_img_rid}"/></w:r></w:p><w:p><w:r><w:drawing r:embed="{rev_img_rid}"/></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    replace_main_body_xml(&mut rev, &rev_doc);

    let outcome = compare_packages(&orig, &rev, &CompareOptions::default()).expect("media dedup");
    validate_package_invariants(&outcome.package).expect("valid invariants");
    assert_eq!(
        outcome.package.raw_part(&media_pid),
        Some(b"ORIG_PNG_BYTES".as_slice())
    );
    let cmp_media_keys: Vec<_> = outcome
        .package
        .raw_parts()
        .keys()
        .filter(|id| id.as_str().contains("cmp_"))
        .collect();
    assert_eq!(cmp_media_keys.len(), 1);
    assert_eq!(
        outcome.package.raw_part(cmp_media_keys[0]),
        Some(b"REV_PNG_BYTES_V2".as_slice())
    );
}

#[test]
fn compare_flattens_unresolvable_residual_revisions_without_nesting() {
    let orig = build_test_pkg(&TestPkgParts {
        body_xml: r#"<w:p><w:r><w:t>Baseline</w:t></w:r></w:p>"#,
        settings_xml: "",
        ..Default::default()
    });
    let rev = build_test_pkg(&TestPkgParts {
        body_xml: r#"
                <w:p><w:ins><w:r><w:t>Unwrap me</w:t></w:r><w:del><w:r><w:delText>Nested</w:delText></w:r></w:del></w:ins><w:del><w:r><w:delText>Drop me</w:delText></w:r></w:del></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Kept row</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:trPr><w:del/></w:trPr><w:tc><w:p><w:r><w:delText>Deleted row</w:delText></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:t>After</w:t></w:r></w:p>
            "#,
        settings_xml: "",
        ..Default::default()
    });

    let outcome = compare_packages(&orig, &rev, &CompareOptions::default())
        .expect("residual revision flatten");
    validate_package_invariants(&outcome.package).expect("valid invariants");
    for part in outcome.package.parts().values() {
        assert!(!has_nested_del_inside_ins(&part.root, false));
    }

    let mut acc = TreePackageStore::new(outcome.package);
    accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept flattened");
    assert_eq!(
        count_element_named(
            first_table_in_part(acc.package(), "word/document.xml"),
            "tr"
        ),
        1
    );
    assert_eq!(
        part_paragraph_texts(acc.package(), "word/document.xml"),
        vec![
            "Unwrap me".to_owned(),
            "Kept row".to_owned(),
            "After".to_owned()
        ]
    );
}

#[test]
fn compare_detects_hyperlink_url_change_under_same_rid_and_ignores_renumbered_rid() {
    use rocx_store::REL_TYPE_HYPERLINK;

    let orig_changed_rid = "rId4";
    let orig_same_rid = "rId40";
    let rev_changed_rid = "rId4";
    let rev_same_rid = "rId90";

    let orig_rels = format!(
        r#"<Relationship Id="{orig_changed_rid}" Type="{REL_TYPE_HYPERLINK}" Target="https://old.example.org" TargetMode="External"/><Relationship Id="{orig_same_rid}" Type="{REL_TYPE_HYPERLINK}" Target="https://same.example.org" TargetMode="External"/>"#
    );
    let rev_rels = format!(
        r#"<Relationship Id="{rev_changed_rid}" Type="{REL_TYPE_HYPERLINK}" Target="https://new.example.org" TargetMode="External"/><Relationship Id="{rev_same_rid}" Type="{REL_TYPE_HYPERLINK}" Target="https://same.example.org" TargetMode="External"/>"#
    );
    let orig_body = format!(
        r#"<w:p><w:hyperlink r:id="{orig_changed_rid}"><w:r><w:t>Docs</w:t></w:r></w:hyperlink></w:p>
               <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:hyperlink r:id="{orig_changed_rid}"><w:r><w:t>RowLink</w:t></w:r></w:hyperlink></w:p></w:tc></w:tr></w:tbl>
               <w:p><w:hyperlink r:id="{orig_same_rid}"><w:r><w:t>Stable</w:t></w:r></w:hyperlink></w:p>
               <w:p><w:r><w:t xml:space="preserve">Edit </w:t></w:r><w:hyperlink r:id="{orig_same_rid}"><w:r><w:t>KeepLink</w:t></w:r></w:hyperlink></w:p>"#
    );
    let rev_body = format!(
        r#"<w:p><w:hyperlink r:id="{rev_changed_rid}"><w:r><w:t>Docs</w:t></w:r></w:hyperlink></w:p>
               <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:hyperlink r:id="{rev_changed_rid}"><w:r><w:t>RowLink</w:t></w:r></w:hyperlink></w:p></w:tc></w:tr></w:tbl>
               <w:p><w:hyperlink r:id="{rev_same_rid}"><w:r><w:t>Stable</w:t></w:r></w:hyperlink></w:p>
               <w:p><w:r><w:t xml:space="preserve">Updated </w:t></w:r><w:hyperlink r:id="{rev_same_rid}"><w:r><w:t>KeepLink</w:t></w:r></w:hyperlink></w:p>"#
    );

    let orig = build_test_pkg(&TestPkgParts {
        body_xml: &orig_body,
        settings_xml: "",
        doc_rels_extra: &orig_rels,
        ..Default::default()
    });
    let rev = build_test_pkg(&TestPkgParts {
        body_xml: &rev_body,
        settings_xml: "",
        doc_rels_extra: &rev_rels,
        ..Default::default()
    });

    let outcome =
        compare_packages(&orig, &rev, &CompareOptions::default()).expect("hyperlink compare");
    validate_package_invariants(&outcome.package).expect("valid invariants");

    // Paragraph 1 & table row 1 must track changes; Paragraph 2 ("Stable") has 0 changes;
    // Paragraph 3 only diffs "Edit" -> "Updated" (not the renumbered KeepLink).
    let body = outcome.package.main_part().root.children[0]
        .as_element()
        .expect("body");
    assert_eq!(
        count_element_named(body.children[2].as_element().unwrap(), "ins"),
        0
    );
    assert_eq!(
        count_element_named(body.children[2].as_element().unwrap(), "del"),
        0
    );
    let p3_del_texts = project_final_paragraph_text(body.children[3].as_element().unwrap());
    assert_eq!(p3_del_texts, "Updated KeepLink");
    assert_eq!(
        count_element_named(body.children[3].as_element().unwrap(), "hyperlink"),
        1
    );

    let inv = RevisionInventory::scan(&outcome.package).expect("scan");
    assert!(!inv.groups.is_empty());

    let mut acc = TreePackageStore::new(outcome.package.clone());
    accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept all");
    let mut acc_urls = Vec::new();
    collect_resolved_rel_targets(
        acc.package(),
        &acc.package().main_part().root,
        "hyperlink",
        &XmlNamespace::Wml,
        "id",
        &mut acc_urls,
    );
    assert_eq!(
        acc_urls,
        vec![
            "https://new.example.org".to_owned(),
            "https://new.example.org".to_owned(),
            "https://same.example.org".to_owned(),
            "https://same.example.org".to_owned(),
        ]
    );

    let mut rej = TreePackageStore::new(outcome.package);
    reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
    let mut rej_urls = Vec::new();
    collect_resolved_rel_targets(
        rej.package(),
        &rej.package().main_part().root,
        "hyperlink",
        &XmlNamespace::Wml,
        "id",
        &mut rej_urls,
    );
    assert_eq!(
        rej_urls,
        vec![
            "https://old.example.org".to_owned(),
            "https://old.example.org".to_owned(),
            "https://same.example.org".to_owned(),
            "https://same.example.org".to_owned(),
        ]
    );
}

#[test]
fn compare_detects_drawing_image_bytes_change_under_same_rid_and_ignores_renumbered_rid() {
    use rocx_store::{DRAWINGML_NS, PIC_NS, REL_TYPE_IMAGE, WP_NS};

    let orig_rels = format!(
        r#"<Relationship Id="rId4" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId40" Type="{REL_TYPE_IMAGE}" Target="media/shared_a.png"/>"#
    );
    let rev_rels = format!(
        r#"<Relationship Id="rId4" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId90" Type="{REL_TYPE_IMAGE}" Target="media/shared_b.png"/>"#
    );

    let mut orig = build_test_pkg(&TestPkgParts {
        body_xml: r#"<w:p><w:r><w:t>Placeholder</w:t></w:r></w:p>"#,
        settings_xml: "",
        doc_rels_extra: &orig_rels,
        extra_raw_parts: &[
            ("word/media/image1.png", "image/png", b"ORIG_PNG_BYTES"),
            ("word/media/shared_a.png", "image/png", b"SHARED_PNG_BYTES"),
        ],
        ..Default::default()
    });
    let mut rev = build_test_pkg(&TestPkgParts {
        body_xml: r#"<w:p><w:r><w:t>Placeholder</w:t></w:r></w:p>"#,
        settings_xml: "",
        doc_rels_extra: &rev_rels,
        extra_raw_parts: &[
            ("word/media/image1.png", "image/png", b"REV_PNG_BYTES_V2"),
            ("word/media/shared_b.png", "image/png", b"SHARED_PNG_BYTES"),
        ],
        ..Default::default()
    });

    let drawing_xml = |rid: &str| {
        format!(
            r#"<w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Pic"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="{rid}"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#
        )
    };
    let orig_doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:r><w:t xml:space="preserve">Caption old </w:t></w:r><w:r>{}</w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body></w:document>"#,
        drawing_xml("rId4"),
        drawing_xml("rId40"),
        drawing_xml("rId40"),
    );
    let rev_doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:r><w:t xml:space="preserve">Caption new </w:t></w:r><w:r>{}</w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body></w:document>"#,
        drawing_xml("rId4"),
        drawing_xml("rId90"),
        drawing_xml("rId90"),
    );
    replace_main_body_xml(&mut orig, &orig_doc);
    replace_main_body_xml(&mut rev, &rev_doc);

    let outcome =
        compare_packages(&orig, &rev, &CompareOptions::default()).expect("drawing compare");
    validate_package_invariants(&outcome.package).expect("valid invariants");

    let body = outcome.package.main_part().root.children[0]
        .as_element()
        .expect("body");
    // Paragraph 1 tracked change emitted; Paragraph 2 identical; Paragraph 3 has 1 drawing (Equal!).
    assert!(count_element_named(body.children[0].as_element().unwrap(), "ins") > 0);
    assert!(count_element_named(body.children[0].as_element().unwrap(), "del") > 0);
    assert_eq!(
        count_element_named(body.children[1].as_element().unwrap(), "ins"),
        0
    );
    assert_eq!(
        count_element_named(body.children[1].as_element().unwrap(), "del"),
        0
    );
    assert_eq!(
        count_element_named(body.children[2].as_element().unwrap(), "drawing"),
        1
    );

    let mut acc = TreePackageStore::new(outcome.package.clone());
    accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept all");
    let mut acc_bytes = Vec::new();
    collect_drawing_raw_bytes(
        acc.package(),
        &acc.package().main_part().root,
        &mut acc_bytes,
    );
    assert_eq!(
        acc_bytes,
        vec![
            b"REV_PNG_BYTES_V2".to_vec(),
            b"SHARED_PNG_BYTES".to_vec(),
            b"SHARED_PNG_BYTES".to_vec(),
        ]
    );

    let mut rej = TreePackageStore::new(outcome.package);
    reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
    let mut rej_bytes = Vec::new();
    collect_drawing_raw_bytes(
        rej.package(),
        &rej.package().main_part().root,
        &mut rej_bytes,
    );
    assert_eq!(
        rej_bytes,
        vec![
            b"ORIG_PNG_BYTES".to_vec(),
            b"SHARED_PNG_BYTES".to_vec(),
            b"SHARED_PNG_BYTES".to_vec(),
        ]
    );
}

#[test]
fn compare_remaps_colliding_num_id_and_preserves_d9_list_fidelity() {
    let mut orig = build_test_pkg(&TestPkgParts {
        body_xml: r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item one</w:t></w:r></w:p>"#,
        settings_xml: "",
        ..Default::default()
    });
    let mut rev = build_test_pkg(&TestPkgParts {
        body_xml: r#"
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item one</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="RevListStyle"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item two</w:t></w:r></w:p>
            "#,
        settings_xml: "",
        styles_extra: r#"<w:style w:type="paragraph" w:styleId="RevListStyle"><w:name w:val="RevListStyle"/><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr></w:style>"#,
        ..Default::default()
    });
    add_numbered_def(&mut orig, "1", "0", "bullet");
    add_numbered_def(&mut rev, "1", "0", "decimal");

    let outcome =
        compare_packages(&orig, &rev, &CompareOptions::default()).expect("colliding numId compare");
    validate_package_invariants(&outcome.package).expect("valid invariants");

    let num_pid = PartId::new("word/numbering.xml").expect("num pid");
    assert_eq!(
        count_element_named(&outcome.package.part(&num_pid).expect("num").root, "num"),
        2
    );
    assert!(count_element_named(&outcome.package.main_part().root, "pPrChange") >= 1);

    // Imported style must also point to the remapped decimal numId ("2"), not colliding "1".
    let styles_pid = rocx_store::styles_part_id(&outcome.package).expect("styles");
    let rev_style = outcome
        .package
        .part(&styles_pid)
        .expect("styles part")
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("style") && c.wml_attr("styleId") == Some("RevListStyle"))
        .expect("rev style");
    let style_num_id = rev_style
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("pPr"))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml("numPr"))
        })
        .and_then(|np| {
            np.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml("numId"))
        })
        .and_then(|nid| nid.wml_attr("val"));
    assert_eq!(style_num_id, Some("2"));

    let mut acc = TreePackageStore::new(outcome.package.clone());
    accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept all");
    let mut acc_paras = Vec::new();
    collect_paragraphs(&acc.package().main_part().root, &mut acc_paras);
    assert_eq!(acc_paras.len(), 2);
    assert_eq!(
        resolve_para_list_num_fmt(acc.package(), acc_paras[0]).as_deref(),
        Some("decimal")
    );
    assert_eq!(
        resolve_para_list_num_fmt(acc.package(), acc_paras[1]).as_deref(),
        Some("decimal")
    );

    let mut rej = TreePackageStore::new(outcome.package);
    reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
    let mut rej_paras = Vec::new();
    collect_paragraphs(&rej.package().main_part().root, &mut rej_paras);
    assert_eq!(rej_paras.len(), 1);
    assert_eq!(
        resolve_para_list_num_fmt(rej.package(), rej_paras[0]).as_deref(),
        Some("bullet")
    );

    // Semantically equivalent numId="1" under different abstractNumId reuses original numId with zero diffs.
    let mut rev_equiv = build_test_pkg(&TestPkgParts {
        body_xml: r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item one</w:t></w:r></w:p>"#,
        settings_xml: "",
        ..Default::default()
    });
    add_numbered_def(&mut rev_equiv, "1", "7", "bullet");
    let equiv_out = compare_packages(&orig, &rev_equiv, &CompareOptions::default())
        .expect("equiv numId compare");
    assert_eq!(equiv_out.stats, CompareStats::default());
    assert_eq!(
        count_element_named(&equiv_out.package.part(&num_pid).expect("num").root, "num"),
        1
    );
}
