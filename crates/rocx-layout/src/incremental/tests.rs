use std::collections::BTreeSet;
use std::sync::Arc;

use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_COMMENTS, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

use super::{IncrementalLayoutCache, layout_document_incremental};
use crate::line_break::{LayoutOptions, layout_document_full};

fn bundled_measurer() -> ShapedTextMeasurer {
    let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    ShapedTextMeasurer::new(reg)
}

fn build_markup_pkg() -> OoxmlPackage {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:commentRangeStart w:id="1"/>
                    <w:r><w:t xml:space="preserve">Alpha </w:t></w:r>
                    <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">inserted </w:t></w:r></w:ins>
                    <w:del w:id="11" w:author="Bob"><w:r><w:delText xml:space="preserve">deleted </w:delText></w:r></w:del>
                    <w:commentRangeEnd w:id="1"/>
                    <w:r><w:commentReference w:id="1"/></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:jc w:val="center"/><w:pPrChange w:id="12" w:author="Alice"><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr>
                    <w:r><w:rPr><w:b/><w:rPrChange w:id="13" w:author="Bob"><w:rPr/></w:rPrChange></w:rPr><w:t>Formatted paragraph</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Note</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0
}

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
    let body = super::find_body_element(&pkg.main_part().root).expect("body");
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
    let (ed, _) = super::element_digest_cached(&mut digests, &sp_with_bm.element);
    let sig_none = super::prewalk_sig_digest(ed, &sp_without_bm, &[]);
    let sig_both = super::prewalk_sig_digest(ed, sp_with_bm, &[]);
    let sig_lead = super::prewalk_sig_digest(ed, &sp_lead_only, &[]);
    let sig_trail = super::prewalk_sig_digest(ed, &sp_trail_only, &[]);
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

fn make_bib_source(tag: &str, last: &str, year: &str) -> rocx_store::BibSource {
    rocx_store::BibSource {
        tag: tag.to_owned(),
        source_type: rocx_store::BibSourceType::Book,
        title: format!("{tag} Title"),
        authors: vec![rocx_store::BibAuthor {
            first: "Test".to_owned(),
            middle: String::new(),
            last: last.to_owned(),
            corporate: None,
        }],
        year: year.to_owned(),
        publisher: "Pub".to_owned(),
        ..rocx_store::BibSource::default()
    }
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

#[test]
fn scan_hf_elem_deps_marks_citation_as_dynamic_ref_and_hf_incremental_matches_full() {
    let mut alloc = rocx_store::NodeIdAllocator::new();
    let instr_el = rocx_store::OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::InstrText,
        prefix_tag: rocx_store::PrefixTag::W,
        namespace: rocx_store::XmlNamespace::Wml,
        local_name: Arc::from("instrText"),
        meta: None,
        attributes: Box::from([]),
        children: Box::from([rocx_store::OoxmlNode::Text(Arc::new(
            rocx_store::OoxmlText {
                id: alloc.alloc(),
                value: Box::from(" CITATION B20 \\l 1033 "),
            },
        ))]),
    };
    let fld_simple_el = rocx_store::OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::FldSimple,
        prefix_tag: rocx_store::PrefixTag::W,
        namespace: rocx_store::XmlNamespace::Wml,
        local_name: Arc::from("fldSimple"),
        meta: None,
        attributes: Box::from([rocx_store::OoxmlAttribute::wml(
            "instr",
            " CITATION B20 \\l 1033 ",
        )]),
        children: Box::from([]),
    };
    let aliases = std::collections::BTreeMap::new();
    let mut sr1 = super::StyleRefTargetSet::default();
    let mut flags1 = (false, false, false);
    super::scan_hf_elem_deps(&instr_el, &mut flags1, &aliases, &mut sr1);
    assert!(
        flags1.2,
        "InstrText CITATION must set hf_depends_on_dynamic_refs"
    );
    let mut sr2 = super::StyleRefTargetSet::default();
    let mut flags2 = (false, false, false);
    super::scan_hf_elem_deps(&fld_simple_el, &mut flags2, &aliases, &mut sr2);
    assert!(
        flags2.2,
        "FldSimple CITATION must set hf_depends_on_dynamic_refs"
    );

    // Differential incremental test: Page 0 header has CITATION B20; body page 1 shifts B20 from [2] to [1].
    let header_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p>
                <w:r><w:t xml:space="preserve">HeaderRef </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> CITATION B20 \l 1033 </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>(stale)</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p></w:hdr>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <w:body>
                    <w:p><w:r><w:t>Page zero</w:t></w:r></w:p>
                    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t xml:space="preserve">Body </w:t></w:r></w:p>
                    <w:p><w:r><w:t xml:space="preserve">Tail </w:t></w:r></w:p>
                    <w:sectPr>
                        <w:headerReference w:type="default" r:id="rIdHdr"/>
                        <w:pgSz w:w="12240" w:h="15840"/>
                        <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                    </w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[crate::tests::ExtraTestPart {
            part_path: "word/header1.xml",
            content_type: rocx_store::CONTENT_TYPE_HEADER,
            rel_id: "rIdHdr",
            rel_type: rocx_store::REL_TYPE_HEADER,
            target: "header1.xml",
            xml: &header_xml,
        }],
    );
    let mut store = rocx_store::TreePackageStore::new(pkg);
    for (tag, last, year) in [("A19", "Alpha", "2019"), ("B20", "Beta", "2020")] {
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
    for (pid, tag) in [(paras[2], "A19"), (paras[3], "B20")] {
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

    // Insert B20 at start of body page 1 (before A19) while Page 0 is prefix-skipped.
    let chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertCitation {
                paragraph_id: paras[2],
                offset: 0,
                tag: "B20".to_owned(),
                pages: None,
                suppress_author: false,
                suppress_year: false,
                suppress_title: false,
            }],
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
    let full1 = layout_document_full(&store.snapshot(), &measurer, None, &opts).unwrap();
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);
    let hdr_field_glyphs: Vec<Vec<u32>> = inc1.pages[0]
        .headers
        .iter()
        .flat_map(|h| h.blocks.iter())
        .filter_map(|b| match b {
            crate::BlockBox::Paragraph(p) => Some(p),
            crate::BlockBox::Table(_) | crate::BlockBox::SubDocument(_) => None,
        })
        .flat_map(|p| p.lines.iter())
        .flat_map(|l| l.runs.iter())
        .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
        .map(|r| r.glyphs.iter().map(|g| g.glyph_id).collect())
        .collect();
    assert_eq!(hdr_field_glyphs.len(), 1);
    let expected_1 = rocx_fonts::TextMeasurer::shape_text(
        &measurer,
        "[1]",
        &rocx_fonts::script::FontFallbackSpec {
            ascii: Some("Calibri"),
            h_ansi: Some("Calibri"),
            east_asia: None,
            cs: None,
            hint: None,
        },
        false,
        unicode_script::Script::Latin,
        &rocx_fonts::ShapingOptions {
            font_size_pt: 12.0,
            ..rocx_fonts::ShapingOptions::default()
        },
    )
    .unwrap()
    .glyphs
    .iter()
    .map(|g| g.glyph_id)
    .collect::<Vec<_>>();
    assert_eq!(hdr_field_glyphs[0], expected_1);
}

#[test]
fn incremental_footnote_endnote_and_textbox_citations_match_full_layout() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"
                xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
                xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                <w:body>
                    <w:p>
                        <w:r><w:drawing><wp:inline>
                            <wp:extent cx="1828800" cy="457200"/>
                            <wp:docPr id="1" name="TbxInc"/>
                            <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                <wps:wsp>
                                    <wps:cNvSpPr/>
                                    <wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                    <wps:txbx><w:txbxContent>
                                        <w:p>
                                            <w:r><w:t xml:space="preserve">Tbx </w:t></w:r>
                                            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                                            <w:r><w:instrText xml:space="preserve"> CITATION Tbx1 \l 1033 </w:instrText></w:r>
                                            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                                            <w:r><w:t>(stale)</w:t></w:r>
                                            <w:r><w:fldChar w:fldCharType="end"/></w:r>
                                        </w:p>
                                    </w:txbxContent></wps:txbx>
                                    <wps:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>
                                </wps:wsp>
                            </a:graphicData></a:graphic>
                        </wp:inline></w:drawing></w:r>
                        <w:r><w:t>Ref</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r>
                    </w:p>
                    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t xml:space="preserve">Tail body </w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p>
                    <w:r><w:footnoteRef/><w:t xml:space="preserve"> Fn </w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> CITATION Foot3 \l 1033 </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>(stale)</w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p></w:footnote>
            </w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
                <w:endnote w:id="1"><w:p>
                    <w:r><w:endnoteRef/><w:t xml:space="preserve"> En </w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> CITATION End4 \l 1033 </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>(stale)</w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p></w:endnote>
            </w:endnotes>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[
            crate::tests::ExtraTestPart {
                part_path: "word/footnotes.xml",
                content_type: rocx_store::CONTENT_TYPE_FOOTNOTES,
                rel_id: "rIdFn",
                rel_type: rocx_store::REL_TYPE_FOOTNOTES,
                target: "footnotes.xml",
                xml: &footnotes_xml,
            },
            crate::tests::ExtraTestPart {
                part_path: "word/endnotes.xml",
                content_type: rocx_store::CONTENT_TYPE_ENDNOTES,
                rel_id: "rIdEn",
                rel_type: rocx_store::REL_TYPE_ENDNOTES,
                target: "endnotes.xml",
                xml: &endnotes_xml,
            },
        ],
    );
    let mut store = rocx_store::TreePackageStore::new(pkg);
    for (tag, last, year) in [
        ("Tbx1", "Tbx", "2021"),
        ("Body2", "Body", "2022"),
        ("Foot3", "Foot", "2023"),
        ("End4", "End", "2024"),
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

    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let inc0 =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .unwrap();
    let full0 = layout_document_full(&store.snapshot(), &measurer, None, &opts).unwrap();
    assert_eq!(inc0.layout_hash(), full0.layout_hash());
    assert_eq!(inc0.cited_tags.as_ref(), &["Tbx1", "Foot3", "End4"]);

    // Insert Body2 on Page 1 (Page 0 prefix-skipped, shifting Foot3 and End4 from [2],[3] to [3],[4]).
    let tail_id = *store.body().index().paragraphs().last().unwrap();
    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertCitation {
                paragraph_id: tail_id,
                offset: 0,
                tag: "Body2".to_owned(),
                pages: None,
                suppress_author: false,
                suppress_year: false,
                suppress_title: false,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let inc1 = layout_document_incremental(
        &store.snapshot(),
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&chg1),
    )
    .unwrap();
    let full1 = layout_document_full(&store.snapshot(), &measurer, None, &opts).unwrap();
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);
    assert_eq!(
        inc1.cited_tags.as_ref(),
        &["Tbx1", "Body2", "Foot3", "End4"]
    );
}

fn m18_test_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut img = image::RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let r = ((x.wrapping_mul(17) ^ y.wrapping_mul(31)) & 0xFF) as u8;
            let g = ((x.wrapping_mul(29) + y.wrapping_mul(13)) & 0xFF) as u8;
            let b = ((x ^ y).wrapping_mul(19) & 0xFF) as u8;
            img.put_pixel(x, y, image::Rgba([r, g, b, 255]));
        }
    }
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode m18 test png");
    out
}

fn find_created_drawing_id(
    store: &rocx_store::TreePackageStore,
    change: &rocx_store::ModelChange,
) -> rocx_contracts::NodeId {
    let part = store.package().main_part();
    change
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            rocx_store::ops::find_element_in_part(part, id)
                .is_some_and(|e| e.kind == rocx_store::NodeKind::Drawing)
        })
        .expect("created drawing id")
}

fn find_created_sdt_id(
    part: &rocx_store::tree::node::OoxmlPart,
    change: &rocx_store::ModelChange,
) -> rocx_contracts::NodeId {
    change
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            rocx_store::ops::find_element_in_part(part, id).is_some_and(|e| e.is_wml("sdt"))
        })
        .expect("created sdt id")
}

fn collect_table_cell_paragraphs(
    elem: &rocx_store::OoxmlElement,
    out: &mut Vec<rocx_contracts::NodeId>,
) {
    if elem.kind == rocx_store::NodeKind::TableCell {
        for ch in &elem.children {
            if let Some(ce) = ch.as_element()
                && ce.kind == rocx_store::NodeKind::Paragraph
            {
                out.push(ce.id);
            }
        }
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_table_cell_paragraphs(ce, out);
        }
    }
}

fn seed_m18_images_shapes_and_diagrams(
    store: &mut rocx_store::TreePackageStore,
    p0: rocx_contracts::NodeId,
) -> (rocx_contracts::NodeId, rocx_contracts::NodeId) {
    let png_big = m18_test_png_bytes(32, 32);
    let png_small = m18_test_png_bytes(4, 4);
    let chg_img1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 457_200,
                height_emu: 457_200,
                content_type: "image/png".to_owned(),
                bytes: png_big.clone(),
                name: "FilteredImg".to_owned(),
                alt_text: Some("Filtered".to_owned()),
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert filtered img");
    let img1_id = find_created_drawing_id(store, &chg_img1);
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::SetDrawingEffects {
                drawing_id: img1_id,
                effects: rocx_contracts::ImageEffectsSpec {
                    color_mode: rocx_contracts::ImageColorMode::Sepia,
                    brightness: 12,
                    contrast: 8,
                    saturation: -10,
                    gamma: 1.25,
                    ..rocx_contracts::ImageEffectsSpec::default()
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("apply image effects");

    let chg_img2 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 228_600,
                height_emu: 228_600,
                content_type: "image/png".to_owned(),
                bytes: png_big,
                name: "CompressedImg".to_owned(),
                alt_text: None,
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert compressed img");
    let img2_id = find_created_drawing_id(store, &chg_img2);
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::CompressDrawingImages {
                targets: vec![rocx_store::CompressedImageTarget {
                    part_id: None,
                    drawing_id: img2_id,
                    content_type: "image/png".to_owned(),
                    bytes: png_small,
                    reset_crop: false,
                }],
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("compress drawing image");

    for preset in rocx_contracts::ShapePresetKind::ALL {
        store
            .transact_story(
                rocx_store::StoryScope::Body,
                [rocx_store::TreeDocOp::InsertShape {
                    paragraph_id: p0,
                    offset: 0,
                    spec: rocx_store::ShapeInsertSpec {
                        preset,
                        width_emu: 182_880,
                        height_emu: 182_880,
                        name: format!("Shape_{}", preset.as_prst_str()),
                        alt_text: None,
                        fill_hex: Some("4F81BD".to_owned()),
                        stroke_hex: Some("1F4E79".to_owned()),
                        stroke_width_emu: 12_700,
                        stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
                        is_textbox: false,
                        body_text: None,
                        vertical_anchor: rocx_store::ShapeVerticalAnchor::Center,
                        text_insets: None,
                        head_end: None,
                        tail_end: None,
                    },
                    anchor: None,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert preset shape");
    }

    let tbx1_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertShape {
                paragraph_id: p0,
                offset: 0,
                spec: rocx_store::ShapeInsertSpec {
                    preset: rocx_contracts::ShapePresetKind::Rect,
                    width_emu: 914_400,
                    height_emu: 228_600,
                    name: "Box1".to_owned(),
                    alt_text: None,
                    fill_hex: Some("FFFFFF".to_owned()),
                    stroke_hex: Some("000000".to_owned()),
                    stroke_width_emu: 9_525,
                    stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
                    is_textbox: true,
                    body_text: Some(
                        "Linked textbox overflow sentence one two three four five six.".to_owned(),
                    ),
                    vertical_anchor: rocx_store::ShapeVerticalAnchor::Top,
                    text_insets: None,
                    head_end: None,
                    tail_end: None,
                },
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert tbx1");
    let tbx1_id = find_created_drawing_id(store, &tbx1_chg);
    let tbx2_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertShape {
                paragraph_id: p0,
                offset: 0,
                spec: rocx_store::ShapeInsertSpec {
                    preset: rocx_contracts::ShapePresetKind::Rect,
                    width_emu: 914_400,
                    height_emu: 228_600,
                    name: "Box2".to_owned(),
                    alt_text: None,
                    fill_hex: Some("FFFFFF".to_owned()),
                    stroke_hex: Some("000000".to_owned()),
                    stroke_width_emu: 9_525,
                    stroke_dash: rocx_contracts::ShapeStrokeDash::Dash,
                    is_textbox: true,
                    body_text: Some(String::new()),
                    vertical_anchor: rocx_store::ShapeVerticalAnchor::Top,
                    text_insets: None,
                    head_end: None,
                    tail_end: None,
                },
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert tbx2");
    let tbx2_id = find_created_drawing_id(store, &tbx2_chg);
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::LinkTextBoxes {
                source_drawing_id: tbx1_id,
                target_drawing_id: tbx2_id,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("link textboxes");

    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertSmartArt {
                paragraph_id: p0,
                offset: 0,
                spec: rocx_store::SmartArtSpec {
                    layout: rocx_contracts::SmartArtLayoutKind::BasicProcess,
                    palette: rocx_contracts::SmartArtColorPalette::Colorful,
                    width_emu: 1_828_800,
                    height_emu: 685_800,
                    nodes: vec![
                        rocx_store::SmartArtNode {
                            id: "n1".to_owned(),
                            label: "Design".to_owned(),
                            role: rocx_store::SmartArtNodeRole::Subordinate,
                            children: Vec::new(),
                        },
                        rocx_store::SmartArtNode {
                            id: "n2".to_owned(),
                            label: "Verify".to_owned(),
                            role: rocx_store::SmartArtNodeRole::Subordinate,
                            children: Vec::new(),
                        },
                    ],
                },
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert smartart");

    let eq_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertEquation {
                paragraph_id: p0,
                offset: 0,
                equation: rocx_store::EquationInput::Latex {
                    source: r"\frac{a^2 + b^2}{\sqrt{c}} + \sum_{i=1}^{n} x_i".to_owned(),
                    display: true,
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert equation");
    let eq_id = eq_chg
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            rocx_store::ops::find_element_in_part(store.package().main_part(), id).is_some_and(
                |e| {
                    e.namespace == rocx_store::XmlNamespace::Omml
                        && matches!(e.local_name.as_ref(), "oMath" | "oMathPara")
                },
            )
        })
        .expect("created equation id");
    (tbx1_id, eq_id)
}

fn seed_m18_barcodes_media_and_controls(
    store: &mut rocx_store::TreePackageStore,
    p0: rocx_contracts::NodeId,
) {
    for spec in [
        rocx_store::BarcodeSpec {
            symbology: rocx_contracts::BarcodeSymbology::QrCode,
            payload: "https://rocx.example/m18".to_owned(),
            ec_level: rocx_contracts::QrErrorCorrection::M,
            fg_hex: "000000".to_owned(),
            bg_hex: Some("FFFFFF".to_owned()),
            show_human_text: false,
            width_emu: 457_200,
            height_emu: 457_200,
        },
        rocx_store::BarcodeSpec {
            symbology: rocx_contracts::BarcodeSymbology::Code128,
            payload: "ROCX-M18-01".to_owned(),
            ec_level: rocx_contracts::QrErrorCorrection::M,
            fg_hex: "111827".to_owned(),
            bg_hex: Some("FFFFFF".to_owned()),
            show_human_text: true,
            width_emu: 914_400,
            height_emu: 304_800,
        },
    ] {
        store
            .transact_story(
                rocx_store::StoryScope::Body,
                [rocx_store::TreeDocOp::InsertBarcode {
                    paragraph_id: p0,
                    offset: 0,
                    spec,
                    anchor: None,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert barcode");
    }

    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [
                rocx_store::TreeDocOp::InsertOleObject {
                    paragraph_id: p0,
                    offset: 0,
                    filename: "report.pdf".to_owned(),
                    bytes: b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n".to_vec(),
                    prog_id: None,
                    display_as_icon: true,
                },
                rocx_store::TreeDocOp::InsertEmbeddedMedia {
                    paragraph_id: p0,
                    offset: 0,
                    spec: rocx_store::EmbeddedMediaSpec::LocalMedia {
                        filename: "clip.mp4".to_owned(),
                        bytes: b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom".to_vec(),
                        label: Some("Demo Clip".to_owned()),
                        width_emu: Some(685_800),
                        height_emu: Some(457_200),
                        poster_image: None,
                        anchor: None,
                    },
                },
                rocx_store::TreeDocOp::InsertEmbeddedMedia {
                    paragraph_id: p0,
                    offset: 0,
                    spec: rocx_store::EmbeddedMediaSpec::OnlineMedia {
                        url: "https://media.example.org/demo.mp4".to_owned(),
                        title: Some("Online Stream".to_owned()),
                        width_emu: Some(685_800),
                        height_emu: Some(457_200),
                        anchor: None,
                    },
                },
            ],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert ole and media");

    let email_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertContentControl {
                anchor_id: p0,
                range: Some((0, 0)),
                kind: rocx_store::ContentControlKind::PlainText,
                alias: Some("Email".to_owned()),
                tag: Some("email".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: Some("name@example.org".to_owned()),
                tab_index: Some(1),
                required: true,
                validation: Some(rocx_contracts::FormValidationRule::Email),
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert email sdt");
    let email_id = find_created_sdt_id(store.package().main_part(), &email_chg);
    let pic_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertContentControl {
                anchor_id: p0,
                range: None,
                kind: rocx_store::ContentControlKind::Picture,
                alias: Some("Avatar".to_owned()),
                tag: Some("avatar".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: None,
                tab_index: Some(2),
                required: false,
                validation: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert picture sdt");
    let pic_id = find_created_sdt_id(store.package().main_part(), &pic_chg);
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [
                rocx_store::TreeDocOp::SetContentControlValue {
                    sdt_id: email_id,
                    value: rocx_store::ContentControlValue::Text("ada@lovelace.org".to_owned()),
                },
                rocx_store::TreeDocOp::SetContentControlValue {
                    sdt_id: pic_id,
                    value: rocx_store::ContentControlValue::Picture {
                        image_bytes: m18_test_png_bytes(8, 8),
                        content_type: "image/png".to_owned(),
                        alt_text: Some("Badge".to_owned()),
                    },
                },
            ],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("set sdt values");

    let tbl_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertTable {
                anchor_block_id: p0,
                insert_after: true,
                rows: 1,
                cols: 2,
                column_widths_twips: Some(vec![3600, 3600]),
                style_id: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert table");
    let tbl_id = tbl_chg
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            rocx_store::ops::find_element_in_part(store.package().main_part(), id)
                .is_some_and(|e| e.kind == rocx_store::NodeKind::Table)
        })
        .expect("table id");
    let mut cell_paras = Vec::new();
    let tbl_elem =
        rocx_store::ops::find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    collect_table_cell_paragraphs(tbl_elem, &mut cell_paras);
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [
                rocx_store::TreeDocOp::InsertContentControl {
                    anchor_id: cell_paras[0],
                    range: Some((0, 0)),
                    kind: rocx_store::ContentControlKind::Checkbox { checked: true },
                    alias: Some("Agree".to_owned()),
                    tag: Some("agree".to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(3),
                    required: false,
                    validation: None,
                },
                rocx_store::TreeDocOp::InsertContentControl {
                    anchor_id: cell_paras[1],
                    range: Some((0, 0)),
                    kind: rocx_store::ContentControlKind::Dropdown {
                        items: vec![
                            rocx_store::ContentControlListItem {
                                display_text: "Starter".to_owned(),
                                value: "starter".to_owned(),
                            },
                            rocx_store::ContentControlListItem {
                                display_text: "Pro".to_owned(),
                                value: "pro".to_owned(),
                            },
                        ],
                        combo_box: false,
                    },
                    alias: Some("Plan".to_owned()),
                    tag: Some("plan".to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(4),
                    required: false,
                    validation: None,
                },
            ],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert table cell sdts");
}

fn collect_part_paragraphs(elem: &rocx_store::OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
    if elem.kind == rocx_store::NodeKind::Paragraph {
        out.push(elem.id);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_part_paragraphs(ce, out);
        }
    }
}

fn seed_m18_hf_and_notes_controls(
    store: &mut rocx_store::TreePackageStore,
    p0: rocx_contracts::NodeId,
) {
    for kind in [
        rocx_store::HeaderFooterKind::Header,
        rocx_store::HeaderFooterKind::Footer,
    ] {
        store
            .apply_lifecycle_op(
                &rocx_store::LifecycleOp::CreateHeaderFooter {
                    section_index: 0,
                    kind,
                    hf_type: rocx_store::HeaderFooterType::Default,
                },
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("create hf");
    }
    let hf_rels: Vec<(String, String, rocx_contracts::PartId)> = store
        .package()
        .relationships()
        .for_owner(Some(store.package().main_part_id()))
        .iter()
        .filter_map(|r| {
            if r.rel_type == rocx_store::REL_TYPE_HEADER
                || r.rel_type == rocx_store::REL_TYPE_FOOTER
            {
                r.resolved_target
                    .clone()
                    .map(|pid| (r.id.clone(), r.rel_type.clone(), pid))
            } else {
                None
            }
        })
        .collect();
    for (rel_id, rel_type, part_id) in hf_rels {
        let scope = rocx_store::StoryScope::HeaderFooter { rel_id };
        let mut paras = Vec::new();
        collect_part_paragraphs(
            &store.package().part(&part_id).expect("hf part").root,
            &mut paras,
        );
        let p_hf = paras[0];
        let sdt_kind = if rel_type == rocx_store::REL_TYPE_HEADER {
            rocx_store::ContentControlKind::PlainText
        } else {
            rocx_store::ContentControlKind::Checkbox { checked: false }
        };
        store
            .transact_story(
                scope,
                [rocx_store::TreeDocOp::InsertContentControl {
                    anchor_id: p_hf,
                    range: Some((0, 0)),
                    kind: sdt_kind,
                    alias: Some("HfCtl".to_owned()),
                    tag: Some("hf_ctl".to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(5),
                    required: false,
                    validation: None,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert hf sdt");
    }

    for (note_kind, part_name) in [
        (rocx_store::NoteKind::Footnote, "word/footnotes.xml"),
        (rocx_store::NoteKind::Endnote, "word/endnotes.xml"),
    ] {
        store
            .apply_lifecycle_op(
                &rocx_store::LifecycleOp::InsertNote {
                    note_kind,
                    paragraph_id: p0,
                    offset: 0,
                    text: "Note ".to_owned(),
                },
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert note");
        let scope = rocx_store::StoryScope::NotesPart { note_kind };
        let part_id = rocx_contracts::PartId::new(part_name).expect("note part id");
        let mut paras = Vec::new();
        collect_part_paragraphs(
            &store.package().part(&part_id).expect("note part").root,
            &mut paras,
        );
        let note_para = *paras.last().expect("note para");
        store
            .transact_story(
                scope,
                [rocx_store::TreeDocOp::InsertContentControl {
                    anchor_id: note_para,
                    range: Some((0, 0)),
                    kind: rocx_store::ContentControlKind::PlainText,
                    alias: Some("NoteCtl".to_owned()),
                    tag: Some("note_ctl".to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(6),
                    required: false,
                    validation: None,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert note sdt");
    }
}

#[test]
fn m18_all_constructs_bundled_determinism_and_incremental_parity() {
    let pkg = rocx_store::new_document_from_template(
        &rocx_store::embedded_default_normal_dotx(),
        None,
        true,
    )
    .expect("blank template");
    let mut store = rocx_store::TreePackageStore::new(pkg);
    let p0 = store.body().index().paragraphs()[0];
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "M18 Corpus PageZero PageOne".to_owned(),
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("seed text");

    let (tbx1_id, eq_id) = seed_m18_images_shapes_and_diagrams(&mut store, p0);
    seed_m18_barcodes_media_and_controls(&mut store, p0);
    seed_m18_hf_and_notes_controls(&mut store, p0);

    let last_body_p = *store.body().index().paragraphs().last().unwrap();
    let split_offset = rocx_store::project_final_paragraph_text(
        rocx_store::ops::find_element_in_part(store.package().main_part(), last_body_p).unwrap(),
    )
    .encode_utf16()
    .count();
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertPageBreak {
                paragraph_id: last_body_p,
                offset: split_offset,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert page break");
    let p_tail = *store.body().index().paragraphs().last().unwrap();
    let tail_sdt_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [
                rocx_store::TreeDocOp::InsertText {
                    paragraph_id: p_tail,
                    offset: 0,
                    text: "TailBody ".to_owned(),
                },
                rocx_store::TreeDocOp::InsertContentControl {
                    anchor_id: p_tail,
                    range: Some((0, 0)),
                    kind: rocx_store::ContentControlKind::Date {
                        format: Some("yyyy-MM-dd".to_owned()),
                        locale: Some("en-US".to_owned()),
                    },
                    alias: Some("TailDate".to_owned()),
                    tag: Some("tail_date".to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(9),
                    required: false,
                    validation: None,
                },
            ],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("seed page 1 tail");
    let tail_sdt_id = find_created_sdt_id(store.package().main_part(), &tail_sdt_chg);

    let all_controls = rocx_store::list_document_content_controls(store.package());
    assert!(all_controls.len() >= 9);
    assert!(all_controls.iter().all(|c| c.validation_error.is_none()));

    let measurer_a = bundled_measurer();
    let measurer_b = bundled_measurer();
    let opts = LayoutOptions::default();

    // D9 bundled-only determinism across isolated FontRegistry instances.
    let full_a = layout_document_full(&store.snapshot(), &measurer_a, None, &opts).unwrap();
    let full_b = layout_document_full(&store.snapshot(), &measurer_b, None, &opts).unwrap();
    assert_eq!(full_a.layout_hash(), full_b.layout_hash());
    assert_eq!(full_a.pages, full_b.pages);
    assert!(full_a.pages.len() >= 2);

    // D12 initial + incremental Page 1 tail + SDT + linked textbox + equation edits.
    let mut cache = IncrementalLayoutCache::new();
    let inc0 = layout_document_incremental(
        &store.snapshot(),
        &measurer_a,
        None,
        &opts,
        &mut cache,
        None,
    )
    .unwrap();
    assert_eq!(inc0.layout_hash(), full_a.layout_hash());
    assert_eq!(inc0.pages, full_a.pages);

    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertText {
                paragraph_id: p_tail,
                offset: 0,
                text: "Updated ".to_owned(),
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let inc1 = layout_document_incremental(
        &store.snapshot(),
        &measurer_a,
        None,
        &opts,
        &mut cache,
        Some(&chg1),
    )
    .unwrap();
    let full1 = layout_document_full(&store.snapshot(), &measurer_a, None, &opts).unwrap();
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);

    let chg2 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::SetContentControlValue {
                sdt_id: tail_sdt_id,
                value: rocx_store::ContentControlValue::Date {
                    full_date: Some("2026-11-27T00:00:00Z".to_owned()),
                    display_text: "2026-11-27".to_owned(),
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let inc2 = layout_document_incremental(
        &store.snapshot(),
        &measurer_a,
        None,
        &opts,
        &mut cache,
        Some(&chg2),
    )
    .unwrap();
    let full2 = layout_document_full(&store.snapshot(), &measurer_a, None, &opts).unwrap();
    assert_eq!(inc2.layout_hash(), full2.layout_hash());
    assert_eq!(inc2.pages, full2.pages);

    let chg3 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::UpdateShapeStyle {
                drawing_id: tbx1_id,
                update: rocx_store::ShapeUpdateSpec {
                    body_text: Some(
                        "Mutated linked text overflowing across chain boxes deterministically."
                            .to_owned(),
                    ),
                    ..rocx_store::ShapeUpdateSpec::default()
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let inc3 = layout_document_incremental(
        &store.snapshot(),
        &measurer_a,
        None,
        &opts,
        &mut cache,
        Some(&chg3),
    )
    .unwrap();
    let full3 = layout_document_full(&store.snapshot(), &measurer_a, None, &opts).unwrap();
    assert_eq!(inc3.layout_hash(), full3.layout_hash());
    assert_eq!(inc3.pages, full3.pages);

    let chg4 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::UpdateEquation {
                equation_id: eq_id,
                equation: rocx_store::EquationInput::Latex {
                    source: r"\int_0^1 \frac{x^2}{1+x^2}\,dx".to_owned(),
                    display: true,
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let inc4 = layout_document_incremental(
        &store.snapshot(),
        &measurer_a,
        None,
        &opts,
        &mut cache,
        Some(&chg4),
    )
    .unwrap();
    let full4 = layout_document_full(&store.snapshot(), &measurer_a, None, &opts).unwrap();
    assert_eq!(inc4.layout_hash(), full4.layout_hash());
    assert_eq!(inc4.pages, full4.pages);
}

#[test]
fn incremental_layout_caps_caches_beyond_max_entries_without_rescanning() {
    let para_count = super::MAX_PREWALK_CACHE + 800;
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let mut doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>"#);
    for i in 0..para_count {
        use std::fmt::Write as _;
        let _ = write!(doc, "<w:p><w:r><w:t>P{i}</w:t></w:r></w:p>");
    }
    doc.push_str("</w:body></w:document>");
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;

    let measurer = bundled_measurer();
    let mut cache = IncrementalLayoutCache::new();
    let opts = LayoutOptions::default();
    let doc_layout = layout_document_incremental(&pkg, &measurer, None, &opts, &mut cache, None)
        .expect("layout large doc");

    assert!(!doc_layout.pages.is_empty());
    assert!(cache.prewalk_cache.len() <= super::MAX_PREWALK_CACHE);
    assert!(cache.built_items.len() <= super::MAX_BUILT_ITEM_CACHE);
}

#[test]
fn incremental_pg_num_start_parity_flip_invalidates_mirror_single_block_reuse() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:pPr>
                            <w:sectPr>
                                <w:pgSz w:w="12240" w:h="15840"/>
                                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                            </w:sectPr>
                        </w:pPr>
                        <w:r><w:t>Section 1</w:t></w:r>
                    </w:p>
                    <w:p>
                        <w:pPr>
                            <w:mirrorIndents/>
                            <w:ind w:left="1440" w:right="360"/>
                            <w:pBdr><w:left w:val="single" w:sz="8" w:space="4" w:color="112233"/></w:pBdr>
                        </w:pPr>
                        <w:r><w:t>Section 2 mirrored paragraph</w:t></w:r>
                    </w:p>
                    <w:sectPr>
                        <w:pgSz w:w="12240" w:h="15840"/>
                        <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                    </w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:swapBordersFacingPages/></w:compat></w:settings>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let mut store = rocx_store::TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    // Cold layout: Section 1 is display page 1 (odd), Section 2 is display page 2 (even -> x0 = 90pt, border swapped to right).
    let inc0 =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .expect("cold");
    let full0 = layout_document_full(&store.snapshot(), &measurer, None, &opts).expect("full0");
    assert_eq!(inc0.layout_hash(), full0.layout_hash());
    assert_eq!(inc0.pages[1].display_page_number, 2);
    let crate::BlockBox::Paragraph(p0) = &inc0.pages[1].columns[0].blocks[0] else {
        panic!("expected sec2 paragraph on page 2");
    };
    assert!((p0.lines[0].rect.x0 - 90.0).abs() < 0.5);

    // Flip Section 1 pgNumStart -> 2: Section 2 stays on physical page_idx 1 with unchanged sec_spec_digest,
    // but display_page_number flips from 2 (even) to 3 (odd -> x0 = 144pt, border on left).
    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::SetSectionPageNumberStart { start: Some(2) }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("set pgNumStart=2");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_eq!(inc1.pages[1].display_page_number, 3);
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);
    let crate::BlockBox::Paragraph(p1) = &inc1.pages[1].columns[0].blocks[0] else {
        panic!("expected sec2 paragraph on page 3");
    };
    assert!((p1.lines[0].rect.x0 - 144.0).abs() < 0.5);

    // Flip back to pgNumStart -> 1: parity flips back to even (x0 = 90pt).
    let chg2 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::SetSectionPageNumberStart { start: Some(1) }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("set pgNumStart=1");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("inc2");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_eq!(inc2.pages[1].display_page_number, 2);
    assert_eq!(inc2.layout_hash(), full2.layout_hash());
    assert_eq!(inc2.pages, full2.pages);
    let crate::BlockBox::Paragraph(p2) = &inc2.pages[1].columns[0].blocks[0] else {
        panic!("expected sec2 paragraph on page 2");
    };
    assert!((p2.lines[0].rect.x0 - 90.0).abs() < 0.5);
}

#[test]
fn incremental_multicolumn_footnote_removal_clears_col_reserves_and_matches_full() {
    let mut body_paras = String::new();
    body_paras.push_str(
        r#"<w:p><w:r><w:t>Cited lead line.</w:t><w:footnoteReference w:id="1"/></w:r></w:p>"#,
    );
    for i in 0..8 {
        body_paras.push_str(&format!(
            "<w:p><w:r><w:t>Column body line {i} filling available column height.</w:t></w:r></w:p>"
        ));
    }
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_paras}<w:sectPr><w:pgSz w:w="12240" w:h="4400"/><w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440"/><w:cols w:num="2" w:space="720"/></w:sectPr></w:body></w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> Multi-line footnote body occupying column zero bottom reserve cleanly across lines.</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#
    );
    let pkg = crate::tests::build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[crate::tests::ExtraTestPart {
            part_path: "word/footnotes.xml",
            content_type: rocx_store::CONTENT_TYPE_FOOTNOTES,
            rel_id: "rIdFn",
            rel_type: rocx_store::REL_TYPE_FOOTNOTES,
            target: "footnotes.xml",
            xml: &footnotes_xml,
        }],
    );
    let mut store = rocx_store::TreePackageStore::new(pkg);
    let measurer = rocx_fonts::ShapedTextMeasurer::new(std::sync::Arc::new(
        rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly),
    ));
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let paras = store.body().index().paragraphs().to_vec();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold multicol fn");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_eq!(inc0.layout_hash(), full0.layout_hash());
    assert_eq!(inc0.pages, full0.pages);
    assert!(!inc0.pages[0].footnotes.is_empty());
    let col0_blocks_with_fn = inc0.pages[0].columns[0].blocks.len();
    let fn_neg0 = &cache
        .prev_state
        .as_ref()
        .expect("cached state")
        .fn_negotiation;
    assert!(
        fn_neg0.col_reserves_pt.contains_key(&(0, 0)),
        "expected column (0, 0) footnote reserve before deletion"
    );

    // Remove the footnote-bearing paragraph on warm-inherited page 0.
    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::DeleteBlock { block_id: paras[0] }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("delete cited paragraph");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("warm delete footnote");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);
    assert!(inc1.pages[0].footnotes.is_empty());
    assert!(
        inc1.pages[0].columns[0].blocks.len() >= col0_blocks_with_fn,
        "removing footnote must restore full column height: with_fn={}, without_fn={}",
        col0_blocks_with_fn,
        inc1.pages[0].columns[0].blocks.len()
    );
    let fn_neg1 = &cache
        .prev_state
        .as_ref()
        .expect("cached state")
        .fn_negotiation;
    assert!(
        fn_neg1.col_reserves_pt.is_empty() && fn_neg1.col_max_body_y_pt.is_empty(),
        "stale col_reserves_pt / col_max_body_y_pt must be cleared: reserves={:?}, caps={:?}",
        fn_neg1.col_reserves_pt,
        fn_neg1.col_max_body_y_pt
    );

    // Undo restores the multi-column footnote and matches full layout bit-for-bit.
    let chg2 = store.undo().expect("undo delete");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("warm undo");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_eq!(inc2.layout_hash(), full2.layout_hash());
    assert_eq!(inc2.pages, full2.pages);
    assert!(!inc2.pages[0].footnotes.is_empty());
    assert!(
        cache
            .prev_state
            .as_ref()
            .expect("cached state")
            .fn_negotiation
            .col_reserves_pt
            .contains_key(&(0, 0))
    );
}
