use super::*;

#[test]
fn compare_identical_packages_emits_zero_revisions_and_enables_track_revisions() {
    let body = r#"
            <w:p><w:r><w:t>First paragraph unchanged.</w:t></w:r></w:p>
            <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Bold centered paragraph.</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
        "#;
    let hdr = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Same Header</w:t></w:r></w:p></w:hdr>"#
    );
    let fns = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Note one</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let original = build_test_pkg(&TestPkgParts {
        body_xml: body,
        settings_xml: "",
        header_xml: Some(&hdr),
        footnotes_xml: Some(&fns),
        ..Default::default()
    });
    let revised = original.clone();
    let orig_bytes_before = original.to_bytes().expect("orig bytes");
    let rev_bytes_before = revised.to_bytes().expect("rev bytes");

    let opts = CompareOptions::default();
    let outcome = compare_packages(&original, &revised, &opts).expect("identical compare succeeds");

    assert_eq!(outcome.stats, CompareStats::default());
    assert!(!read_tracking_settings(&original).track_revisions);
    assert!(!read_tracking_settings(&revised).track_revisions);
    assert_eq!(original.to_bytes().expect("orig after"), orig_bytes_before);
    assert_eq!(revised.to_bytes().expect("rev after"), rev_bytes_before);

    assert!(read_tracking_settings(&outcome.package).track_revisions);
    assert!(
        RevisionInventory::scan(&outcome.package)
            .expect("inv")
            .groups
            .is_empty()
    );
    validate_package_invariants(&outcome.package).expect("valid invariants");
    assert_eq!(
        part_paragraph_texts(&outcome.package, "word/document.xml"),
        part_paragraph_texts(&original, "word/document.xml")
    );
}

#[test]
fn compare_d9_accept_all_matches_revised_and_reject_all_matches_original() {
    let orig_body = r#"
            <w:p><w:r><w:t>Unchanged intro.</w:t></w:r></w:p>
            <w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:t xml:space="preserve">Hello 😀 world</w:t></w:r><w:r><w:tab/><w:t xml:space="preserve">end </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>italic</w:t></w:r></w:p>
            <w:p><w:ins w:id="99" w:author="Pre"><w:r><w:t>To be deleted whole.</w:t></w:r></w:ins></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>R1C1 old</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:t>R2C1 delete</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R2C2 delete</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
            <w:p><w:r><w:t>With note</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
        "#;
    let rev_body = r#"
            <w:p><w:r><w:t>Unchanged intro.</w:t></w:r></w:p>
            <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t xml:space="preserve">Hello 😀🚀 updated world</w:t></w:r><w:r><w:tab/><w:t xml:space="preserve">end </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>italic</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>R1C1 new</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:t>R3C1 insert</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R3C2 insert</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:t>R4C1 extra</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R4C2 extra</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
            <w:p><w:r><w:t>With note</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
            <w:p><w:ins w:id="77" w:author="PreRev"><w:r><w:t>Inserted block here.</w:t></w:r></w:ins></w:p>
        "#;
    let orig_hdr = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header Alpha</w:t></w:r></w:p></w:hdr>"#
    );
    let rev_hdr = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header Beta</w:t></w:r></w:p></w:hdr>"#
    );
    let orig_fn = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Footnote v1</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let rev_fn = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Footnote v2</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );

    let original = build_test_pkg(&TestPkgParts {
        body_xml: orig_body,
        settings_xml: "",
        header_xml: Some(&orig_hdr),
        footnotes_xml: Some(&orig_fn),
        ..Default::default()
    });
    let revised = build_test_pkg(&TestPkgParts {
        body_xml: rev_body,
        settings_xml: "",
        header_xml: Some(&rev_hdr),
        footnotes_xml: Some(&rev_fn),
        ..Default::default()
    });

    let opts = CompareOptions {
        author: AuthorIdentity::new("Reviewer", Some("RV")).expect("valid author"),
        date_override: Some("2026-11-22T12:00:00Z".to_owned()),
        ..CompareOptions::default()
    };
    let outcome = compare_packages(&original, &revised, &opts).expect("compare succeeds");

    assert!(read_tracking_settings(&outcome.package).track_revisions);
    assert_eq!(outcome.stats.fallback_whole_block_diffs, 0);
    assert!(outcome.stats.inserted_blocks > 0);
    assert!(outcome.stats.deleted_blocks > 0);
    assert!(outcome.stats.modified_paragraphs > 0);
    assert!(outcome.stats.modified_tables > 0);
    assert!(outcome.stats.formatting_changes > 0);

    for part in outcome.package.parts().values() {
        assert!(
            !has_nested_del_inside_ins(&part.root, false),
            "nested del inside ins in {}",
            part.part_id.as_str()
        );
    }

    let inv = RevisionInventory::scan(&outcome.package).expect("scan outcome");
    assert!(!inv.groups.is_empty());
    assert!(inv.reviewers.contains(&"Reviewer".to_owned()));

    validate_package_invariants(&outcome.package).expect("valid invariants");
    let saved = outcome.package.to_bytes().expect("serialize outcome");
    let (reopened, _) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen outcome");
    validate_package_invariants(&reopened).expect("valid reopened invariants");

    let mut orig_expected_store = TreePackageStore::new(original);
    accept_all_filtered(&mut orig_expected_store, &MarkupFilter::default()).expect("orig flat");
    let mut rev_expected_store = TreePackageStore::new(revised);
    accept_all_filtered(&mut rev_expected_store, &MarkupFilter::default()).expect("rev flat");

    let mut acc_store = TreePackageStore::new(reopened.clone());
    accept_all_filtered(&mut acc_store, &MarkupFilter::default()).expect("accept all");
    assert!(
        RevisionInventory::scan(acc_store.package())
            .expect("scan acc")
            .groups
            .is_empty()
    );

    let mut rej_store = TreePackageStore::new(reopened);
    reject_all_filtered(&mut rej_store, &MarkupFilter::default()).expect("reject all");
    assert!(
        RevisionInventory::scan(rej_store.package())
            .expect("scan rej")
            .groups
            .is_empty()
    );

    for story in [
        "word/document.xml",
        "word/header1.xml",
        "word/footnotes.xml",
    ] {
        assert_eq!(
            part_fmt_signatures(acc_store.package(), story),
            part_fmt_signatures(rev_expected_store.package(), story),
            "accept_all mismatch in {story}"
        );
        assert_eq!(
            part_fmt_signatures(rej_store.package(), story),
            part_fmt_signatures(orig_expected_store.package(), story),
            "reject_all mismatch in {story}"
        );
    }
}

#[test]
fn compare_respects_options_flags_and_bounds_adversarial_inputs() {
    let orig_body = r#"
            <w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:t>Same words with format.</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>Cell V1</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
        "#;
    let rev_body = r#"
            <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Same words with format.</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>Cell V2</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
        "#;
    let orig_hdr =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr1</w:t></w:r></w:p></w:hdr>"#);
    let rev_hdr =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr2</w:t></w:r></w:p></w:hdr>"#);
    let orig_fn = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Note1</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let rev_fn = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Note2</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );

    let orig = build_test_pkg(&TestPkgParts {
        body_xml: orig_body,
        settings_xml: "",
        header_xml: Some(&orig_hdr),
        footnotes_xml: Some(&orig_fn),
        ..Default::default()
    });
    let rev = build_test_pkg(&TestPkgParts {
        body_xml: rev_body,
        settings_xml: "",
        header_xml: Some(&rev_hdr),
        footnotes_xml: Some(&rev_fn),
        ..Default::default()
    });

    let skip_opts = CompareOptions {
        compare_formatting: false,
        compare_tables: false,
        compare_headers_footers: false,
        compare_notes: false,
        ..CompareOptions::default()
    };
    let skipped = compare_packages(&orig, &rev, &skip_opts).expect("skip flags compare");
    assert_eq!(skipped.stats.formatting_changes, 0);
    assert_eq!(skipped.stats.modified_tables, 0);
    assert!(
        RevisionInventory::scan(&skipped.package)
            .expect("inv")
            .groups
            .is_empty()
    );
    assert_eq!(
        count_element_named(&skipped.package.main_part().root, "rPrChange"),
        0
    );
    assert_eq!(
        count_element_named(&skipped.package.main_part().root, "pPrChange"),
        0
    );
    assert_eq!(
        part_paragraph_texts(&skipped.package, "word/header1.xml"),
        vec!["Hdr1".to_owned()]
    );
    assert_eq!(
        part_paragraph_texts(&skipped.package, "word/footnotes.xml"),
        vec![String::new(), "Note1".to_owned()]
    );

    // Adversarial 1: paragraph exceeding MAX_COMPARE_TOKENS_PER_PARA
    let big_a: String = (0..=MAX_COMPARE_TOKENS_PER_PARA / 2 + 50)
        .map(|i| format!("w{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let big_b: String = (0..=MAX_COMPARE_TOKENS_PER_PARA / 2 + 50)
        .map(|i| format!("z{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let adv_orig = build_test_pkg(&TestPkgParts {
        body_xml: &format!("<w:p><w:r><w:t>{big_a}</w:t></w:r></w:p>"),
        settings_xml: "",
        ..Default::default()
    });
    let adv_rev = build_test_pkg(&TestPkgParts {
        body_xml: &format!("<w:p><w:r><w:t>{big_b}</w:t></w:r></w:p>"),
        settings_xml: "",
        ..Default::default()
    });
    let adv_out = compare_packages(&adv_orig, &adv_rev, &CompareOptions::default())
        .expect("adversarial token cap falls back cleanly");
    assert!(adv_out.stats.fallback_whole_block_diffs > 0);
    validate_package_invariants(&adv_out.package).expect("valid invariants after fallback");

    let mut acc_adv = TreePackageStore::new(adv_out.package.clone());
    accept_all_filtered(&mut acc_adv, &MarkupFilter::default()).expect("accept fallback");
    assert_eq!(
        part_paragraph_texts(acc_adv.package(), "word/document.xml"),
        vec![big_b]
    );
    let mut rej_adv = TreePackageStore::new(adv_out.package);
    reject_all_filtered(&mut rej_adv, &MarkupFilter::default()).expect("reject fallback");
    assert_eq!(
        part_paragraph_texts(rej_adv.package(), "word/document.xml"),
        vec![big_a]
    );

    // Adversarial 2: under token cap, but edit distance exceeds MAX_DIFF_EDIT_STEPS
    let steps_a: String = (0..800)
        .map(|i| format!("a{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let steps_b: String = (0..800)
        .map(|i| format!("b{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let steps_orig = build_test_pkg(&TestPkgParts {
        body_xml: &format!("<w:p><w:r><w:t>{steps_a}</w:t></w:r></w:p>"),
        settings_xml: "",
        ..Default::default()
    });
    let steps_rev = build_test_pkg(&TestPkgParts {
        body_xml: &format!("<w:p><w:r><w:t>{steps_b}</w:t></w:r></w:p>"),
        settings_xml: "",
        ..Default::default()
    });
    let steps_out = compare_packages(&steps_orig, &steps_rev, &CompareOptions::default())
        .expect("edit budget fallback completes");
    assert!(steps_out.stats.fallback_whole_block_diffs > 0);
}

#[test]
fn compare_handles_hyperlinks_styles_numbering_and_layout() {
    use rocx_contracts::MarkupViewMode;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_NUMBERING, REL_TYPE_HYPERLINK, REL_TYPE_NUMBERING, Relationship, TargetMode,
        add_relationship, build_ooxml_part, ensure_part, read_xml_bounded,
    };

    let mut orig = build_test_pkg(&TestPkgParts {
        body_xml: r#"<w:p><w:r><w:t>Base</w:t></w:r></w:p>"#,
        settings_xml: "",
        ..Default::default()
    });
    let mut rev = build_test_pkg(&TestPkgParts {
        body_xml: r#"<w:p><w:r><w:t>Base</w:t></w:r></w:p>"#,
        settings_xml: "",
        styles_extra: r#"<w:style w:type="paragraph" w:styleId="CustomHeading"><w:name w:val="CustomHeading"/><w:rPr><w:b/></w:rPr></w:style>"#,
        ..Default::default()
    });

    let main_id = rev.main_part_id().clone();
    let link_rid = add_relationship(
        &mut rev,
        Some(&main_id),
        REL_TYPE_HYPERLINK,
        "https://example.org/docs",
        TargetMode::External,
    )
    .expect("add link rel");

    // Add numbering.xml to both with colliding abstractNumId="0" and new numId="2" in rev.
    for (pkg, num_id, abs_id, fmt_val) in [
        (&mut orig, "1", "0", "decimal"),
        (&mut rev, "2", "0", "bullet"),
    ] {
        let num_xml = format!(
            r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="{abs_id}"><w:lvl w:ilvl="0"><w:numFmt w:val="{fmt_val}"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="{num_id}"><w:abstractNumId w:val="{abs_id}"/></w:num></w:numbering>"#
        );
        let raw = read_xml_bounded(num_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("raw");
        let mut w = rocx_store::WarningCollector::new(16);
        let pid = PartId::new("word/numbering.xml").expect("pid");
        let part =
            build_ooxml_part(pid.clone(), CONTENT_TYPE_NUMBERING, &raw, &mut w).expect("num");
        ensure_part(pkg, part).expect("ensure num");
        let mid = pkg.main_part_id().clone();
        add_relationship(
            pkg,
            Some(&mid),
            REL_TYPE_NUMBERING,
            "numbering.xml",
            TargetMode::Internal,
        )
        .expect("add num rel");
    }

    let rev_body_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">Base </w:t></w:r><w:hyperlink r:id="{link_rid}"><w:r><w:t>Link</w:t></w:r></w:hyperlink></w:p><w:p><w:pPr><w:pStyle w:val="CustomHeading"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Styled item</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let raw_doc = read_xml_bounded(rev_body_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("doc");
    let mut dw = rocx_store::WarningCollector::new(16);
    let doc_part =
        build_ooxml_part(main_id, CONTENT_TYPE_DOCUMENT_MAIN, &raw_doc, &mut dw).expect("doc part");
    ensure_part(&mut rev, doc_part).expect("replace rev doc");

    let outcome = compare_packages(&orig, &rev, &CompareOptions::default())
        .expect("compare with hyperlink, style, numbering");
    validate_package_invariants(&outcome.package).expect("valid invariants");

    let ext_links: Vec<&Relationship> = outcome
        .package
        .relationships()
        .for_owner(Some(outcome.package.main_part_id()))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_HYPERLINK)
        .collect();
    assert_eq!(ext_links.len(), 1);
    assert_eq!(ext_links[0].raw_target, "https://example.org/docs");

    let styles_pid = rocx_store::styles_part_id(&outcome.package).expect("styles id");
    assert!(
        count_element_named(
            &outcome.package.part(&styles_pid).expect("styles").root,
            "style"
        ) >= 2
    );
    let num_pid = PartId::new("word/numbering.xml").expect("num pid");
    assert_eq!(
        count_element_named(&outcome.package.part(&num_pid).expect("num").root, "num"),
        2
    );

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(fonts);
    for mode in [
        MarkupViewMode::AllMarkup,
        MarkupViewMode::NoMarkup,
        MarkupViewMode::Original,
    ] {
        let layout = layout_document_full(
            &outcome.package,
            &measurer,
            None,
            &LayoutOptions {
                markup_mode: mode,
                ..LayoutOptions::default()
            },
        )
        .expect("layout mode succeeds");
        assert!(!layout.pages.is_empty());
    }

    let mut acc = TreePackageStore::new(outcome.package.clone());
    accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept all");
    assert_eq!(
        part_paragraph_texts(acc.package(), "word/document.xml"),
        vec!["Base Link".to_owned(), "Styled item".to_owned()]
    );

    let mut rej = TreePackageStore::new(outcome.package);
    reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
    assert_eq!(
        part_paragraph_texts(rej.package(), "word/document.xml"),
        vec!["Base".to_owned()]
    );
}

#[test]
fn compare_formatting_false_preserves_distinct_rpr_on_adjacent_inserted_runs() {
    let orig = build_test_pkg(&TestPkgParts {
        body_xml: r#"<w:p><w:r><w:t>Start here.</w:t></w:r></w:p>"#,
        settings_xml: "",
        ..Default::default()
    });
    let rev = build_test_pkg(&TestPkgParts {
        body_xml: r#"<w:p><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t xml:space="preserve">Start </w:t></w:r><w:r><w:t xml:space="preserve">plain </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">bold </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve">italic </w:t></w:r><w:r><w:t>here.</w:t></w:r></w:p>"#,
        settings_xml: "",
        ..Default::default()
    });

    let opts = CompareOptions {
        compare_formatting: false,
        ..CompareOptions::default()
    };
    let outcome = compare_packages(&orig, &rev, &opts).expect("compare succeeds");
    assert_eq!(outcome.stats.formatting_changes, 0);
    assert_eq!(
        count_element_named(&outcome.package.main_part().root, "rPrChange"),
        0
    );
    validate_package_invariants(&outcome.package).expect("valid invariants");

    let mut acc = TreePackageStore::new(outcome.package.clone());
    accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept all");
    let (_, _, runs) = &part_fmt_signatures(acc.package(), "word/document.xml")[0];
    let run_texts: Vec<(&str, bool, bool)> = runs
        .iter()
        .map(|(txt, toks)| {
            let is_bold = toks.iter().any(|s| s.starts_with("b("));
            let is_italic = toks.iter().any(|s| s.starts_with("i("));
            (txt.as_str(), is_bold, is_italic)
        })
        .collect();
    assert_eq!(
        run_texts,
        vec![
            ("Start plain ", false, false),
            ("bold ", true, false),
            ("italic ", false, true),
            ("here.", false, false),
        ]
    );

    let mut rej = TreePackageStore::new(outcome.package);
    reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
    assert_eq!(
        part_fmt_signatures(rej.package(), "word/document.xml"),
        part_fmt_signatures(&orig, "word/document.xml")
    );
}

#[test]
fn compare_table_col_count_change_falls_back_and_width_change_emits_tbl_grid_change() {
    // Case 1: 2-col table changes row 2 & grid to 3 cols -> whole-table fallback preserves D9 grid parity.
    let orig_col = build_test_pkg(&TestPkgParts {
        body_xml: r#"
                <w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>H1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>H2</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            "#,
        settings_xml: "",
        ..Default::default()
    });
    let rev_col = build_test_pkg(&TestPkgParts {
        body_xml: r#"
                <w:tbl><w:tblGrid><w:gridCol w:w="1500"/><w:gridCol w:w="1500"/><w:gridCol w:w="1500"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>H1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>H2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>H3</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            "#,
        settings_xml: "",
        ..Default::default()
    });
    let col_out = compare_packages(&orig_col, &rev_col, &CompareOptions::default())
        .expect("col-count change compare");
    validate_package_invariants(&col_out.package).expect("valid invariants");

    let mut acc_col = TreePackageStore::new(col_out.package.clone());
    accept_all_filtered(&mut acc_col, &MarkupFilter::default()).expect("accept col");
    assert_eq!(
        grid_col_widths(first_table_in_part(acc_col.package(), "word/document.xml")),
        vec!["1500", "1500", "1500"]
    );
    assert_eq!(
        part_fmt_signatures(acc_col.package(), "word/document.xml"),
        part_fmt_signatures(&rev_col, "word/document.xml")
    );

    let mut rej_col = TreePackageStore::new(col_out.package);
    reject_all_filtered(&mut rej_col, &MarkupFilter::default()).expect("reject col");
    assert_eq!(
        grid_col_widths(first_table_in_part(rej_col.package(), "word/document.xml")),
        vec!["2000", "2000"]
    );
    assert_eq!(
        part_fmt_signatures(rej_col.package(), "word/document.xml"),
        part_fmt_signatures(&orig_col, "word/document.xml")
    );

    // Case 2: same 2 columns, column widths change -> emits <w:tblGridChange> with D9 grid parity.
    let orig_w = build_test_pkg(&TestPkgParts {
        body_xml: r#"
                <w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="3000"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            "#,
        settings_xml: "",
        ..Default::default()
    });
    let rev_w = build_test_pkg(&TestPkgParts {
        body_xml: r#"
                <w:tbl><w:tblGrid><w:gridCol w:w="1500"/><w:gridCol w:w="3500"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1 edited</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            "#,
        settings_xml: "",
        ..Default::default()
    });
    let w_out =
        compare_packages(&orig_w, &rev_w, &CompareOptions::default()).expect("grid width compare");
    assert_eq!(
        count_element_named(&w_out.package.main_part().root, "tblGridChange"),
        1
    );
    assert!(w_out.stats.formatting_changes > 0);
    validate_package_invariants(&w_out.package).expect("valid width grid invariants");

    let mut acc_w = TreePackageStore::new(w_out.package.clone());
    accept_all_filtered(&mut acc_w, &MarkupFilter::default()).expect("accept width");
    assert_eq!(
        grid_col_widths(first_table_in_part(acc_w.package(), "word/document.xml")),
        vec!["1500", "3500"]
    );
    assert_eq!(
        part_fmt_signatures(acc_w.package(), "word/document.xml"),
        part_fmt_signatures(&rev_w, "word/document.xml")
    );

    let mut rej_w = TreePackageStore::new(w_out.package);
    reject_all_filtered(&mut rej_w, &MarkupFilter::default()).expect("reject width");
    assert_eq!(
        grid_col_widths(first_table_in_part(rej_w.package(), "word/document.xml")),
        vec!["2000", "3000"]
    );
    assert_eq!(
        part_fmt_signatures(rej_w.package(), "word/document.xml"),
        part_fmt_signatures(&orig_w, "word/document.xml")
    );
}

#[test]
fn compare_section_breaks_and_body_sect_pr_remap_hf_rels_and_preserve_d9_parity() {
    use rocx_store::{
        REL_TYPE_HEADER, WarningCollector, add_relationship, build_ooxml_part, ensure_part,
        read_xml_bounded,
    };

    let orig_hdr =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Orig Hdr</w:t></w:r></w:p></w:hdr>"#);
    let mut orig = build_test_pkg(&TestPkgParts {
        body_xml: r#"
                <w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr><w:r><w:t>Sec one</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec two</w:t></w:r></w:p>
            "#,
        settings_xml: "",
        header_xml: Some(&orig_hdr),
        ..Default::default()
    });

    let mut rev = build_test_pkg(&TestPkgParts {
        body_xml: r#"<w:p><w:r><w:t>Placeholder</w:t></w:r></w:p>"#,
        settings_xml: "",
        ..Default::default()
    });
    let rev_main = rev.main_part_id().clone();
    // Put two header parts in rev with freshly allocated rIds distinct from orig's rIdHdr1.
    for (path, text) in [
        ("word/header1.xml", "Rev Hdr Default"),
        ("word/header_first.xml", "Rev Hdr First"),
    ] {
        let hdr_xml =
            format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:hdr>"#);
        let raw = read_xml_bounded(hdr_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("hdr");
        let mut w = WarningCollector::new(16);
        let pid = PartId::new(path).expect("pid");
        let part = build_ooxml_part(pid, CONTENT_TYPE_HEADER, &raw, &mut w).expect("hdr part");
        ensure_part(&mut rev, part).expect("ensure hdr");
    }
    let rev_h_default = add_relationship(
        &mut rev,
        Some(&rev_main),
        REL_TYPE_HEADER,
        "header1.xml",
        rocx_store::TargetMode::Internal,
    )
    .expect("rel def");
    let rev_h_first = add_relationship(
        &mut rev,
        Some(&rev_main),
        REL_TYPE_HEADER,
        "header_first.xml",
        rocx_store::TargetMode::Internal,
    )
    .expect("rel first");
    // Keep trailing body sectPr in orig anchored to word/header1.xml as well, but change pgSz and add header_first on P2.
    let orig_main = orig.main_part_id().clone();
    let orig_body_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr><w:r><w:t>Sec one</w:t></w:r></w:p><w:p><w:r><w:t>Sec two</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rIdHdr1"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let rev_body_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:pPr><w:sectPr><w:pgSz w:w="14400" w:h="15840"/></w:sectPr></w:pPr><w:r><w:t>Sec one</w:t></w:r></w:p><w:p><w:pPr><w:sectPr><w:headerReference w:type="first" r:id="{rev_h_first}"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr><w:r><w:t>Sec two</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="{rev_h_default}"/><w:pgSz w:w="15840" w:h="12240"/></w:sectPr></w:body></w:document>"#
    );
    assert_ne!(orig_main.as_str(), "");
    replace_main_body_xml(&mut orig, &orig_body_xml);
    replace_main_body_xml(&mut rev, &rev_body_xml);

    let outcome =
        compare_packages(&orig, &rev, &CompareOptions::default()).expect("section compare");
    assert_eq!(
        count_element_named(&outcome.package.main_part().root, "sectPrChange"),
        1
    );
    validate_package_invariants(&outcome.package).expect("valid invariants");

    let saved = outcome.package.to_bytes().expect("save");
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    validate_package_invariants(&reopened).expect("valid reopened");

    let mut acc = TreePackageStore::new(reopened.clone());
    accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept sect");
    assert_eq!(
        trailing_sect_pgsz_width(acc.package()).as_deref(),
        Some("15840")
    );
    assert_eq!(
        part_paragraph_texts(acc.package(), "word/header1.xml"),
        vec!["Rev Hdr Default".to_owned()]
    );
    assert_eq!(
        part_paragraph_texts(acc.package(), "word/header_first.xml"),
        vec!["Rev Hdr First".to_owned()]
    );
    let acc_p1_sect_w = acc.package().main_part().root.children[0]
        .as_element()
        .and_then(|b| b.children.first())
        .and_then(OoxmlNode::as_element)
        .and_then(|p| super::super::find_ppr(p))
        .and_then(|ppr| super::super::extract_ppr_sect_pr(Some(ppr)))
        .and_then(|sp| {
            sp.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("pgSz"))
                .and_then(|pg| pg.wml_attr("w").map(str::to_owned))
        });
    assert_eq!(acc_p1_sect_w.as_deref(), Some("14400"));

    let mut rej = TreePackageStore::new(reopened);
    reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject sect");
    assert_eq!(
        trailing_sect_pgsz_width(rej.package()).as_deref(),
        Some("12240")
    );
    assert_eq!(
        part_paragraph_texts(rej.package(), "word/header1.xml"),
        vec!["Orig Hdr".to_owned()]
    );
    let rej_p2 = rej.package().main_part().root.children[0]
        .as_element()
        .and_then(|b| b.children.get(1))
        .and_then(OoxmlNode::as_element)
        .expect("p2");
    assert!(
        super::super::find_ppr(rej_p2)
            .and_then(|ppr| super::super::extract_ppr_sect_pr(Some(ppr)))
            .is_none()
    );
}
