use super::*;

#[test]
fn incremental_relayout_matches_full_layout_across_markup_mode_and_filter_switches() {
    let pkg = build_markup_pkg();
    let measurer = bundled_measurer();
    let mut cache = IncrementalLayoutCache::new();

    let hide_bob = MarkupFilter {
        hidden_authors: BTreeSet::from(["Bob".to_owned()]),
        ..Default::default()
    };
    let hide_alice = MarkupFilter {
        hidden_authors: BTreeSet::from(["Alice".to_owned()]),
        ..Default::default()
    };
    let hide_comments = MarkupFilter {
        show_comments: false,
        ..Default::default()
    };

    let cases = [
        (MarkupViewMode::NoMarkup, MarkupFilter::default()),
        (MarkupViewMode::AllMarkup, MarkupFilter::default()),
        (MarkupViewMode::SimpleMarkup, MarkupFilter::default()),
        (MarkupViewMode::Original, MarkupFilter::default()),
        (MarkupViewMode::AllMarkup, hide_bob),
        (MarkupViewMode::AllMarkup, hide_alice),
        (MarkupViewMode::AllMarkup, hide_comments),
        (MarkupViewMode::NoMarkup, MarkupFilter::default()),
    ];

    for (step, (mode, filter)) in cases.into_iter().enumerate() {
        let opts = LayoutOptions {
            markup_mode: mode,
            markup_filter: filter,
            ..LayoutOptions::default()
        };
        let inc = layout_document_incremental(&pkg, &measurer, None, &opts, &mut cache, None)
            .expect("incremental");
        let full = layout_document_full(&pkg, &measurer, None, &opts).expect("full");
        assert_eq!(
            inc.layout_hash(),
            full.layout_hash(),
            "step {step} ({mode:?}) layout_hash mismatch"
        );
        assert_eq!(inc.pages.len(), full.pages.len(), "step {step} page count");
        for (p_idx, (ip, fp)) in inc.pages.iter().zip(full.pages.iter()).enumerate() {
            assert_eq!(ip, fp, "step {step} page {p_idx} parity mismatch");
        }
    }
}

#[test]
fn incremental_store_edits_reuse_unaffected_pages_and_match_full_layout() {
    let mut paras = String::new();
    for idx in 0..12 {
        let trailing_br = if idx == 2 || idx == 5 || idx == 8 {
            "<w:r><w:br w:type=\"page\"/></w:r>"
        } else {
            ""
        };
        paras.push_str(&format!(
                "<w:p><w:r><w:t xml:space=\"preserve\">Paragraph {idx} sample body text.</w:t></w:r>{trailing_br}</w:p>"
            ));
    }
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{paras}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let mut store = rocx_store::TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    let cold =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .expect("cold");
    assert_eq!(cold.pages.len(), 4);
    let cold_stats = *cache.last_stats().expect("stats");
    assert_eq!(cold_stats.prefix_pages_reused, 0);

    let warm =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .expect("warm");
    let warm_stats = *cache.last_stats().expect("warm stats");
    assert!(warm_stats.reused_prewalk_blocks > 0);
    assert_eq!(warm.layout_hash(), cold.layout_hash());

    let target_id = store.body().index().paragraphs()[4];
    let chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertText {
                paragraph_id: target_id,
                offset: 10,
                text: " edited".to_owned(),
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("edit page 2 para");
    let to_rev = chg.to_revision;
    let snap1 = store.snapshot();
    let edited =
        layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg))
            .expect("edited");
    let edit_stats = *cache.last_stats().expect("edit stats");
    assert!(edit_stats.prefix_pages_reused >= 1);
    assert!(edit_stats.suffix_pages_reused >= 1);
    assert!(Arc::ptr_eq(&warm.pages[0], &edited.pages[0]));
    assert!(Arc::ptr_eq(&warm.pages[3], &edited.pages[3]));

    let noop_mc = rocx_store::ModelChange {
        from_revision: to_rev,
        to_revision: to_rev,
        origin: chg.origin,
        impact: chg.impact,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: Vec::new(),
        story: None,
        selection: None,
    };
    let noop_doc =
        layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&noop_mc))
            .expect("noop");
    let noop_stats = *cache.last_stats().expect("noop stats");
    assert_eq!(noop_stats.passes_executed, 0);
    assert_eq!(noop_stats.prefix_pages_reused, 4);
    for (a, b) in edited.pages.iter().zip(noop_doc.pages.iter()) {
        assert!(Arc::ptr_eq(a, b));
    }
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_eq!(edited.layout_hash(), full1.layout_hash());

    let del_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::DeleteText {
                paragraph_id: target_id,
                start: 10,
                end: 17,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("delete");
    let snap2 = store.snapshot();
    let reverted =
        layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&del_chg))
            .expect("reverted");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_eq!(reverted.layout_hash(), full2.layout_hash());

    cache.clear();
    assert!(cache.last_stats().is_none());
}

#[test]
fn incremental_same_page_reorder_with_relative_position_fields_matches_full() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:bookmarkStart w:id="0" w:name="TargetBm"/><w:r><w:t>Target</w:t></w:r><w:bookmarkEnd w:id="0"/></w:p><w:p><w:fldSimple w:instr="REF TargetBm \p"><w:r><w:t>placeholder</w:t></w:r></w:fldSimple><w:r><w:t xml:space="preserve"> | </w:t></w:r><w:fldSimple w:instr="PAGEREF TargetBm \p"><w:r><w:t>placeholder</w:t></w:r></w:fldSimple></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let mut store = rocx_store::TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    let settled_texts = |pkg: &OoxmlPackage| -> Vec<String> {
        let (_layout, map) = crate::line_break::collect_settled_field_values(pkg, &measurer, &opts)
            .expect("settled field values");
        map.into_values().collect()
    };

    let inc0 =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .expect("cold");
    let full0 = layout_document_full(&store.snapshot(), &measurer, None, &opts).expect("full0");
    assert_eq!(inc0.layout_hash(), full0.layout_hash());
    assert_eq!(settled_texts(&store.snapshot()), vec!["above", "above"]);

    // Move TargetBm paragraph [0, 1) after the fields paragraph (before sectPr at index 2) on the same page.
    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::MoveBodyBlockRange {
                start_index: 0,
                end_index: 1,
                target_index: 2,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("move target below");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_eq!(settled_texts(&snap1), vec!["below", "below"]);
    assert_eq!(
        inc1.layout_hash(),
        full1.layout_hash(),
        "reordering paragraphs on same page must converge to full layout"
    );
    assert_eq!(inc1.pages, full1.pages);

    // Move TargetBm paragraph back above the fields paragraph.
    let chg2 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::MoveBodyBlockRange {
                start_index: 1,
                end_index: 2,
                target_index: 0,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("move target back above");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("inc2");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_eq!(settled_texts(&snap2), vec!["above", "above"]);
    assert_eq!(inc2.layout_hash(), full2.layout_hash());
    assert_eq!(inc2.pages, full2.pages);
}

#[test]
fn incremental_bookmark_range_and_toc_two_pass_settlement_match_full() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="1"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p>
                                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                                <w:r><w:instrText xml:space="preserve"> TOC \f C </w:instrText></w:r>
                                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                                <w:r><w:t>Placeholder</w:t></w:r>
                                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                            </w:p>
                        </w:sdtContent>
                    </w:sdt>
                    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:bookmarkStart w:id="10" w:name="SpanBm"/><w:r><w:t>Span start</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t>Span end</w:t></w:r><w:bookmarkEnd w:id="10"/><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> XE "Span" \r "SpanBm" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TC "Late Topic" \f C \l 1 </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let mut store = rocx_store::TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    let inc0 =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .expect("inc0");
    let full0 = layout_document_full(&store.snapshot(), &measurer, None, &opts).expect("full0");
    assert_eq!(inc0.layout_hash(), full0.layout_hash());
    let bm0 = inc0.bookmarks.get("SpanBm").expect("SpanBm present");
    assert_eq!((bm0.page_index, bm0.end_page_index), (1, 2));
    assert_eq!(inc0.toc_entries.len(), 1);
    assert_eq!(inc0.toc_entries[0].page_number, "3");

    // Insert a page break inside the Span start paragraph so end_page shifts 2 -> 3.
    let p_span_start_id = store.body().index().paragraphs()[2];
    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertPageBreak {
                paragraph_id: p_span_start_id,
                offset: "Span start".encode_utf16().count(),
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert page break before end");
    let snap3 = store.snapshot();
    let inc3 = layout_document_incremental(&snap3, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("inc3");
    let full3 = layout_document_full(&snap3, &measurer, None, &opts).expect("full3");
    assert_eq!(inc3.layout_hash(), full3.layout_hash());
    let bm3 = inc3.bookmarks.get("SpanBm").expect("SpanBm shifted");
    assert_eq!(
        (bm3.page_index, bm3.end_page_index),
        (1, 3),
        "incremental bookmark end page must shift identically to full layout"
    );
    assert_eq!(inc3.toc_entries, full3.toc_entries);
}

#[test]
fn incremental_block_level_bookmark_wrapper_edits_match_full() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:bookmarkStart w:id="5" w:name="BlockBm"/>
                    <w:p><w:r><w:t>Wrapped paragraph</w:t></w:r></w:p>
                    <w:bookmarkEnd w:id="5"/>
                    <w:p><w:fldSimple w:instr="PAGEREF BlockBm"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let body = super::super::find_body_element(&pkg.main_part().root).expect("body");
    let (blocks_with_bm, _) = crate::walker::walk_story_blocks_for_mode(
        pkg.main_part_id(),
        body,
        MarkupViewMode::default(),
        &MarkupFilter::default(),
    );
    let crate::walker::StoryBlock::Paragraph(sp_with_bm) = &blocks_with_bm[0] else {
        panic!("expected wrapped paragraph");
    };
    assert!(!sp_with_bm.leading_block_bookmarks.is_empty());
    assert!(!sp_with_bm.trailing_block_bookmark_ends.is_empty());

    let mut sp_without_bm = sp_with_bm.clone();
    sp_without_bm.leading_block_bookmarks.clear();
    sp_without_bm.trailing_block_bookmark_ends.clear();

    let mut sp_lead_only = sp_without_bm.clone();
    sp_lead_only.leading_block_bookmarks = sp_with_bm.leading_block_bookmarks.clone();

    let mut sp_trail_only = sp_without_bm.clone();
    sp_trail_only.trailing_block_bookmark_ends = sp_with_bm.trailing_block_bookmark_ends.clone();

    let mut digests = std::collections::BTreeMap::new();
    let (ed, _) = super::super::element_digest_cached(&mut digests, &sp_with_bm.element);
    let sig_none = super::super::prewalk_sig_digest(ed, &sp_without_bm, &[]);
    let sig_both = super::super::prewalk_sig_digest(ed, sp_with_bm, &[]);
    let sig_lead = super::super::prewalk_sig_digest(ed, &sp_lead_only, &[]);
    let sig_trail = super::super::prewalk_sig_digest(ed, &sp_trail_only, &[]);
    assert_ne!(
        sig_both, sig_none,
        "prewalk_sig_digest must invalidate on block-level bookmark wrappers"
    );
    assert_ne!(
        sig_lead, sig_none,
        "prewalk_sig_digest must invalidate on leading_block_bookmarks"
    );
    assert_ne!(
        sig_trail, sig_none,
        "prewalk_sig_digest must invalidate on trailing_block_bookmark_ends"
    );

    let mut store = rocx_store::TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    let inc0 =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .expect("inc0");
    let full0 = layout_document_full(&store.snapshot(), &measurer, None, &opts).expect("full0");
    assert_eq!(inc0.layout_hash(), full0.layout_hash());
    assert!(inc0.bookmarks.contains_key("BlockBm"));

    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::DeleteBookmark {
                name: "BlockBm".to_owned(),
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("delete block bookmark");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert!(!full1.bookmarks.contains_key("BlockBm"));
    assert!(!inc1.bookmarks.contains_key("BlockBm"));
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);
}

#[test]
fn incremental_table_cell_bookmark_end_page_shift_matches_full() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:bookmarkStart w:id="10" w:name="CellSpan"/><w:r><w:t>Start</w:t></w:r></w:p>
                    <w:p><w:r><w:t>Page break trigger</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t>Before table</w:t></w:r></w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>
                        <w:tr><w:tc><w:p><w:r><w:t>Cell End</w:t></w:r><w:bookmarkEnd w:id="10"/></w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:p><w:r><w:t>After table</w:t></w:r></w:p>
                    <w:p><w:r><w:t>Tail</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let mut store = rocx_store::TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    let inc0 =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .expect("inc0");
    let full0 = layout_document_full(&store.snapshot(), &measurer, None, &opts).expect("full0");
    assert_eq!(inc0.layout_hash(), full0.layout_hash());
    let bm0 = inc0.bookmarks.get("CellSpan").expect("CellSpan");
    assert_eq!((bm0.page_index, bm0.end_page_index), (0, 1));

    // Edit p_trigger on page 0 (leaving p0/CellSpan text untouched) and p_tail on page 1 so page 1
    // is dirty while tbl sits at identical coordinates and would hit single_block_reuse if unguarded.
    let paras = store.body().index().paragraphs().to_vec();
    let p_trigger = paras[1];
    let p_tail = paras[5];
    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [
                rocx_store::TreeDocOp::InsertText {
                    paragraph_id: p_trigger,
                    offset: 0,
                    text: "x ".to_owned(),
                },
                rocx_store::TreeDocOp::InsertText {
                    paragraph_id: p_tail,
                    offset: 0,
                    text: "z ".to_owned(),
                },
            ],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("edit before and after table");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_eq!(full1.bookmarks["CellSpan"].end_page_index, 1);
    assert_eq!(
        inc1.bookmarks["CellSpan"].end_page_index,
        full1.bookmarks["CellSpan"].end_page_index
    );
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);
    assert_eq!(
        cache.last_stats().expect("stats").passes_executed,
        1,
        "table with bookmarkEnd must not trigger single_block_reuse staleness in pass 0"
    );

    // Now shift the table cell bookmarkEnd from page 1 -> page 2 and verify full match.
    let p_before = paras[2];
    let chg2 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertPageBreak {
                paragraph_id: p_before,
                offset: 0,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("shift table to page 2");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("inc2");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_eq!(full2.bookmarks["CellSpan"].end_page_index, 2);
    assert_eq!(
        inc2.bookmarks["CellSpan"].end_page_index,
        full2.bookmarks["CellSpan"].end_page_index
    );
    assert_eq!(inc2.layout_hash(), full2.layout_hash());
    assert_eq!(inc2.pages, full2.pages);
}

#[test]
fn incremental_citations_match_full_layout_across_style_and_order_changes() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Lead paragraph</w:t></w:r></w:p>
                    <w:p><w:r><w:t>Second ref placeholder</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let mut store = rocx_store::TreePackageStore::new(pkg);

    let src_a = rocx_store::BibSource {
        tag: "A19".to_owned(),
        source_type: rocx_store::BibSourceType::Book,
        title: "Alpha".to_owned(),
        authors: vec![rocx_store::BibAuthor {
            first: "Alice".to_owned(),
            middle: String::new(),
            last: "Alpha".to_owned(),
            corporate: None,
        }],
        year: "2019".to_owned(),
        publisher: "Pub".to_owned(),
        city: String::new(),
        journal_name: String::new(),
        volume: String::new(),
        issue: String::new(),
        pages: String::new(),
        url: String::new(),
        doi: String::new(),
        access_date: String::new(),
    };
    let src_b = rocx_store::BibSource {
        tag: "B20".to_owned(),
        source_type: rocx_store::BibSourceType::Book,
        title: "Beta".to_owned(),
        authors: vec![rocx_store::BibAuthor {
            first: "Bob".to_owned(),
            middle: String::new(),
            last: "Beta".to_owned(),
            corporate: None,
        }],
        year: "2020".to_owned(),
        publisher: "Pub".to_owned(),
        city: String::new(),
        journal_name: String::new(),
        volume: String::new(),
        issue: String::new(),
        pages: String::new(),
        url: String::new(),
        doi: String::new(),
        access_date: String::new(),
    };

    store
        .apply_lifecycle_op(
            &rocx_store::LifecycleOp::UpsertBibSource { source: src_a },
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("upsert A19");
    store
        .apply_lifecycle_op(
            &rocx_store::LifecycleOp::UpsertBibSource { source: src_b },
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("upsert B20");
    store
        .apply_lifecycle_op(
            &rocx_store::LifecycleOp::SetCitationStyle {
                style: rocx_contracts::CitationStyle::Ieee,
            },
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("set IEEE");

    let paras = store.body().index().paragraphs().to_vec();
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertCitation {
                paragraph_id: paras[1],
                offset: 0,
                tag: "A19".to_owned(),
                pages: None,
                suppress_author: false,
                suppress_year: false,
                suppress_title: false,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert A19 citation in p1");

    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let inc0 =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .expect("inc0");
    let full0 = layout_document_full(&store.snapshot(), &measurer, None, &opts).expect("full0");
    assert_eq!(inc0.layout_hash(), full0.layout_hash());
    assert_eq!(inc0.cited_tags.as_ref(), &["A19"]);

    // Insert B20 BEFORE A19 so A19 shifts from [1] to [2].
    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertCitation {
                paragraph_id: paras[0],
                offset: 0,
                tag: "B20".to_owned(),
                pages: None,
                suppress_author: false,
                suppress_year: false,
                suppress_title: false,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert B20 citation in p0");
    let inc1 = layout_document_incremental(
        &store.snapshot(),
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&chg1),
    )
    .expect("inc1");
    let full1 = layout_document_full(&store.snapshot(), &measurer, None, &opts).expect("full1");
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);
    assert_eq!(inc1.cited_tags.as_ref(), &["B20", "A19"]);

    // Switch style to APA and verify incremental picks up customXml change cleanly.
    let chg2 = store
        .apply_lifecycle_op(
            &rocx_store::LifecycleOp::SetCitationStyle {
                style: rocx_contracts::CitationStyle::Apa,
            },
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("switch to APA");
    let inc2 = layout_document_incremental(
        &store.snapshot(),
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&chg2),
    )
    .expect("inc2");
    let full2 = layout_document_full(&store.snapshot(), &measurer, None, &opts).expect("full2");
    assert_eq!(inc2.layout_hash(), full2.layout_hash());
    assert_eq!(inc2.pages, full2.pages);
}

#[test]
fn incremental_trailing_splice_guards_deleted_earlier_duplicate_citation() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t xml:space="preserve">Lead </w:t></w:r></w:p>
                    <w:p><w:r><w:t xml:space="preserve">Second </w:t></w:r></w:p>
                    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t xml:space="preserve">TailA </w:t></w:r></w:p>
                    <w:p><w:r><w:t xml:space="preserve">TailB </w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let mut store = rocx_store::TreePackageStore::new(pkg);

    for (tag, last, year) in [
        ("X1", "Xavier", "2021"),
        ("Z0", "Zebra", "2020"),
        ("Y2", "Young", "2022"),
    ] {
        store
            .apply_lifecycle_op(
                &rocx_store::LifecycleOp::UpsertBibSource {
                    source: make_bib_source(tag, last, year),
                },
                rocx_store::TransactionOptions::interactive(),
            )
            .unwrap();
    }
    store
        .apply_lifecycle_op(
            &rocx_store::LifecycleOp::SetCitationStyle {
                style: rocx_contracts::CitationStyle::Ieee,
            },
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();

    let paras = store.body().index().paragraphs().to_vec();
    // Page 0: X1 then Z0. Page 1 (clean page top after page break): duplicate X1 then Y2.
    for (p_idx, tag) in [(0usize, "X1"), (1, "Z0"), (3, "X1"), (4, "Y2")] {
        let pid = paras[p_idx];
        let end_off = rocx_store::project_final_paragraph_text(
            rocx_store::ops::find_element_in_part(store.package().main_part(), pid).unwrap(),
        )
        .encode_utf16()
        .count();
        store
            .transact_story(
                rocx_store::StoryScope::Body,
                [rocx_store::TreeDocOp::InsertCitation {
                    paragraph_id: pid,
                    offset: end_off,
                    tag: tag.to_owned(),
                    pages: None,
                    suppress_author: false,
                    suppress_year: false,
                    suppress_title: false,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .unwrap();
    }

    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let inc0 =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .unwrap();
    let full0 = layout_document_full(&store.snapshot(), &measurer, None, &opts).unwrap();
    assert_eq!(inc0.layout_hash(), full0.layout_hash());
    assert_eq!(inc0.cited_tags.as_ref(), &["X1", "Z0", "Y2"]);

    // Delete the earlier duplicate X1 citation block on page 0 without disturbing the page break to page 1.
    let chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::DeleteBlock { block_id: paras[0] }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();

    let inc1 = layout_document_incremental(
        &store.snapshot(),
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&chg),
    )
    .unwrap();
    let stats1 = *cache.last_stats().expect("stats1");
    let full1 = layout_document_full(&store.snapshot(), &measurer, None, &opts).unwrap();
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);
    assert_eq!(inc1.cited_tags.as_ref(), &["Z0", "X1", "Y2"]);
    assert_eq!(
        stats1.suffix_pages_reused, 0,
        "trailing page 1 must not splice when earlier entry cited_tags shifted"
    );
    assert_eq!(stats1.suffix_pages_reused, 0);
    assert!(
        stats1.passes_executed <= 2,
        "trailing splice must not reuse stale page and drop X1 into Pass 1 (stats={stats1:?})"
    );
}
