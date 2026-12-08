#![forbid(unsafe_code)]

//! Task 7 Layer-3 M6 review fidelity, differential layout, multi-story, and hostile security tests.

use std::collections::BTreeSet;
use std::sync::Arc;

use rocx_contracts::{
    AuthorIdentity, ImportWarningKind, MarkupFilter, MarkupViewMode, MergeConflictPolicy, PartId,
    ResourceLimits,
};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{
    BlockBox, DocumentLayout, IncrementalLayoutCache, IncrementalLayoutStats, LayoutOptions,
    ParagraphAlignment, ParagraphBox, StyleCascade, layout_document_full,
    layout_document_incremental,
};
use rocx_paint_ir::{PageDisplayList, PaintOptions, paint_document_layout_with_semantics};
use rocx_review::{
    CommentService, MAX_COMMENT_TEXT_BYTES, MAX_COMPARE_BLOCKS, MAX_REVISIONS_PER_DOCUMENT,
    MergeOptions, ReviewError, RevisionInventory, TrackedAuthoringConfig, TrackedAuthoringEngine,
    accept_all_filtered, accept_change_group, merge_packages, reject_all_filtered,
};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_DOCUMENT_MAIN,
    CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS,
    CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, ModelChange, NodeKind, OPC_CONTENT_TYPES_NS,
    OPC_RELS_NS, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlProperty, REL_TYPE_COMMENTS,
    REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, StoryScope,
    TransactionOptions, TreeDocOp, TreePackageStore, W14_NS, W15_NS, WML_NS,
    canonical_ooxml_fingerprint, canonical_ooxml_hash, diff_semantic_digests,
    project_final_paragraph_text, project_paragraph_for_markup_mode, semantic_digest,
    validate_package_invariants, write_zip_deterministic,
};

fn cfg(name: &str, initials: Option<&str>, date: &str) -> TrackedAuthoringConfig {
    TrackedAuthoringConfig {
        author: AuthorIdentity::new(name, initials).expect("valid author"),
        date_override: Some(date.to_owned()),
    }
}

fn bundled_fonts() -> Arc<FontRegistry> {
    Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly))
}

fn bundled_measurer(fonts: &Arc<FontRegistry>) -> ShapedTextMeasurer {
    ShapedTextMeasurer::new(Arc::clone(fonts))
}

fn assert_d9_round_trip(pkg: &OoxmlPackage) -> OoxmlPackage {
    validate_package_invariants(pkg).expect("package invariants before save");
    let bytes = pkg.to_bytes().expect("serialize package");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reopen package");
    let fatal_warning = warnings.iter().find(|w| {
        matches!(
            w.kind,
            ImportWarningKind::UnreadablePart | ImportWarningKind::Truncated
        )
    });
    assert!(
        fatal_warning.is_none(),
        "unexpected UnreadablePart/Truncated warning: {fatal_warning:?}"
    );
    validate_package_invariants(&reopened).expect("package invariants after reopen");

    let keys_before: Vec<&PartId> = pkg.parts().keys().collect();
    let keys_after: Vec<&PartId> = reopened.parts().keys().collect();
    assert_eq!(keys_before, keys_after, "modeled part keys drifted");

    for (part_id, part) in pkg.parts() {
        let reopened_part = reopened.part(part_id).expect("missing reopened part");
        assert_eq!(
            canonical_ooxml_hash(part),
            canonical_ooxml_hash(reopened_part),
            "canonical_ooxml_hash mismatch for {}",
            part_id.as_str()
        );
        assert_eq!(
            canonical_ooxml_fingerprint(part),
            canonical_ooxml_fingerprint(reopened_part),
            "canonical_ooxml_fingerprint mismatch for {}",
            part_id.as_str()
        );
    }

    let diffs = diff_semantic_digests(&semantic_digest(pkg), &semantic_digest(&reopened));
    assert!(diffs.is_empty(), "semantic_digest diffs: {diffs:?}");

    let bytes2 = reopened.to_bytes().expect("deterministic re-save");
    assert_eq!(bytes2, bytes, "deterministic ZIP round-trip drifted");
    reopened
}

fn default_styles_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    )
}

fn build_package_bytes(
    doc_xml: &str,
    settings_xml: &str,
    extra_parts: &[(&str, &str, &[u8])],
    extra_rels: &[(&str, &str, &str)],
) -> Vec<u8> {
    let mut ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    for (part_name, content_type, _) in extra_parts {
        ct.push_str(&format!(
            r#"<Override PartName="/{part_name}" ContentType="{content_type}"/>"#
        ));
    }
    ct.push_str("</Types>");

    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let mut doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    for (rid, rtype, target) in extra_rels {
        doc_rels.push_str(&format!(
            r#"<Relationship Id="{rid}" Type="{rtype}" Target="{target}"/>"#
        ));
    }
    doc_rels.push_str("</Relationships>");

    let styles = default_styles_xml();
    let mut owned: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
        ("word/styles.xml".to_owned(), styles.into_bytes()),
        (
            "word/settings.xml".to_owned(),
            settings_xml.as_bytes().to_vec(),
        ),
    ];
    for (part_name, _, bytes) in extra_parts {
        owned.push(((*part_name).to_owned(), bytes.to_vec()));
    }
    let borrowed: Vec<(String, &[u8])> = owned
        .iter()
        .map(|(name, bytes)| (name.clone(), bytes.as_slice()))
        .collect();
    write_zip_deterministic(&borrowed).expect("write deterministic zip")
}

fn build_multi_story_base_pkg() -> OoxmlPackage {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">Alpha </w:t></w:r></w:p><w:p><w:r><w:t>SplitHere</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">JoinLeft </w:t></w:r></w:p><w:p><w:r><w:t>JoinRight</w:t></w:r></w:p><w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:t>Format target</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:footerReference w:type="default" r:id="rIdFtr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>"#
    );
    let hdr_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header base</w:t></w:r></w:p></w:hdr>"#
    );
    let ftr_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Footer base</w:t></w:r></w:p></w:ftr>"#
    );
    let bytes = build_package_bytes(
        &doc_xml,
        &settings_xml,
        &[
            ("word/header1.xml", CONTENT_TYPE_HEADER, hdr_xml.as_bytes()),
            ("word/footer1.xml", CONTENT_TYPE_FOOTER, ftr_xml.as_bytes()),
        ],
        &[
            ("rIdHdr", REL_TYPE_HEADER, "header1.xml"),
            ("rIdFtr", REL_TYPE_FOOTER, "footer1.xml"),
        ],
    );
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open multi-story base")
        .0
}

fn collect_part_paragraphs(pkg: &OoxmlPackage, part_id: &PartId) -> Vec<Arc<OoxmlElement>> {
    fn walk(elem: &Arc<OoxmlElement>, out: &mut Vec<Arc<OoxmlElement>>) {
        if elem.kind == NodeKind::Paragraph {
            out.push(Arc::clone(elem));
            return;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                walk(ce, out);
            }
        }
    }
    let part = pkg.part(part_id).expect("part exists");
    let mut out = Vec::new();
    walk(&part.root, &mut out);
    out
}

fn project_part_texts(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> Vec<String> {
    collect_part_paragraphs(pkg, part_id)
        .into_iter()
        .map(|p| project_paragraph_for_markup_mode(&p, mode, filter).text)
        .collect()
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

fn collect_body_paragraph_boxes(layout: &rocx_layout::DocumentLayout) -> Vec<Arc<ParagraphBox>> {
    let mut out = Vec::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            for blk in col.blocks.iter() {
                if let BlockBox::Paragraph(p) = blk {
                    out.push(Arc::clone(p));
                }
            }
        }
    }
    out
}

fn assert_layout_and_paint_equal(
    label: &str,
    pkg_a: &OoxmlPackage,
    mode_a: MarkupViewMode,
    pkg_b: &OoxmlPackage,
    mode_b: MarkupViewMode,
    fonts: &Arc<FontRegistry>,
) {
    let measurer = bundled_measurer(fonts);
    let opts_a = LayoutOptions {
        markup_mode: mode_a,
        markup_filter: MarkupFilter::default(),
        ..LayoutOptions::default()
    };
    let opts_b = LayoutOptions {
        markup_mode: mode_b,
        markup_filter: MarkupFilter::default(),
        ..LayoutOptions::default()
    };
    let layout_a = layout_document_full(pkg_a, &measurer, None, &opts_a).expect("layout_a");
    let layout_b = layout_document_full(pkg_b, &measurer, None, &opts_b).expect("layout_b");
    assert_eq!(layout_a.pages.len(), layout_b.pages.len(), "{label} pages");

    let (dl_a, sem_a) = paint_document_layout_with_semantics(
        &layout_a,
        pkg_a,
        fonts,
        &PaintOptions {
            markup_mode: mode_a,
            ..PaintOptions::default()
        },
    )
    .expect("paint_a");
    let (dl_b, sem_b) = paint_document_layout_with_semantics(
        &layout_b,
        pkg_b,
        fonts,
        &PaintOptions {
            markup_mode: mode_b,
            ..PaintOptions::default()
        },
    )
    .expect("paint_b");
    assert_eq!(dl_a.len(), dl_b.len(), "{label} display lists len");
    for (idx, (pa, pb)) in dl_a.iter().zip(dl_b.iter()).enumerate() {
        assert_eq!(
            pa.content_hash(),
            pb.content_hash(),
            "{label} page {idx} PageDisplayList::content_hash mismatch"
        );
        assert_eq!(
            sem_a[idx].change_bar_rects, sem_b[idx].change_bar_rects,
            "{label} page {idx} change_bar_rects mismatch"
        );
    }
}

fn author_core_tracked_edits(
    store: &mut TreePackageStore,
    body_id: &PartId,
    hdr_id: &PartId,
    ftr_id: &PartId,
    alice: &TrackedAuthoringConfig,
    bob: &TrackedAuthoringConfig,
) {
    let body_paras = store.body().index().paragraphs().to_vec();
    let p0 = body_paras[0];
    let p4 = body_paras[4];

    // Multi-author insertions + same-author deletion inside <w:ins> + cross-author deletion.
    TrackedAuthoringEngine::insert_text(store, body_id, p0, 6, "inserted ", alice).unwrap();
    TrackedAuthoringEngine::delete_range(store, body_id, p0, 8, 15, alice).unwrap();
    let p0_after_same = collect_part_paragraphs(store.package(), body_id)[0].clone();
    assert!(!has_nested_del_inside_ins(&p0_after_same));

    TrackedAuthoringEngine::delete_range(store, body_id, p0, 0, 3, bob).unwrap();
    TrackedAuthoringEngine::insert_text(store, body_id, p0, 5, "!", alice).unwrap();

    // Bold + italic run formatting and alignment paragraph formatting.
    TrackedAuthoringEngine::set_run_properties(
        store,
        body_id,
        p4,
        0,
        6,
        vec![OoxmlProperty::flag("b"), OoxmlProperty::flag("i")],
        alice,
    )
    .unwrap();
    TrackedAuthoringEngine::set_paragraph_properties(
        store,
        body_id,
        p4,
        vec![OoxmlProperty::val("jc", "center")],
        bob,
    )
    .unwrap();

    // Header tracked insertion by Alice and footer tracked insertion/deletion by Bob.
    let hdr_p = collect_part_paragraphs(store.package(), hdr_id)[0].id;
    let ftr_p = collect_part_paragraphs(store.package(), ftr_id)[0].id;
    TrackedAuthoringEngine::insert_text(store, hdr_id, hdr_p, 11, " v2", alice).unwrap();
    TrackedAuthoringEngine::insert_text(store, ftr_id, ftr_p, 6, "draft ", bob).unwrap();
    TrackedAuthoringEngine::delete_range(store, ftr_id, ftr_p, 12, 17, bob).unwrap();

    // Threaded comments across body and header.
    let c_body = CommentService::create_comment(
        store,
        body_id,
        p4,
        0,
        6,
        "Verify bold italic formatting",
        alice,
    )
    .unwrap();
    let _c_reply =
        CommentService::reply_to_comment(store, &c_body, "Formatting looks clean", bob).unwrap();
    let _c_hdr =
        CommentService::create_comment(store, hdr_id, hdr_p, 0, 6, "Header note", bob).unwrap();
}

fn verify_d9_core_branch_parity(
    tracked_core: &OoxmlPackage,
    fonts: &Arc<FontRegistry>,
    body_id: &PartId,
    hdr_id: &PartId,
    ftr_id: &PartId,
) {
    let reopened_core = assert_d9_round_trip(tracked_core);
    let filter = MarkupFilter::default();

    let mut branch_a = TreePackageStore::new(reopened_core.clone());
    accept_all_filtered(&mut branch_a, &filter).unwrap();
    assert!(
        RevisionInventory::scan(branch_a.package())
            .unwrap()
            .groups
            .is_empty()
    );
    let reopened_a = assert_d9_round_trip(branch_a.package());
    assert_layout_and_paint_equal(
        "core Branch A vs NoMarkup",
        &reopened_a,
        MarkupViewMode::NoMarkup,
        &reopened_core,
        MarkupViewMode::NoMarkup,
        fonts,
    );

    let mut branch_b = TreePackageStore::new(reopened_core.clone());
    reject_all_filtered(&mut branch_b, &filter).unwrap();
    assert!(
        RevisionInventory::scan(branch_b.package())
            .unwrap()
            .groups
            .is_empty()
    );
    let reopened_b = assert_d9_round_trip(branch_b.package());
    assert_layout_and_paint_equal(
        "core Branch B vs Original",
        &reopened_b,
        MarkupViewMode::NoMarkup,
        &reopened_core,
        MarkupViewMode::Original,
        fonts,
    );

    for pid in [body_id, hdr_id, ftr_id] {
        assert_eq!(
            project_part_texts(&reopened_a, pid, MarkupViewMode::NoMarkup, &filter),
            project_part_texts(&reopened_core, pid, MarkupViewMode::NoMarkup, &filter)
        );
        assert_eq!(
            project_part_texts(&reopened_b, pid, MarkupViewMode::NoMarkup, &filter),
            project_part_texts(&reopened_core, pid, MarkupViewMode::Original, &filter)
        );
    }
}

fn verify_resolved_formatting_and_comments(
    reopened_tracked: &OoxmlPackage,
    reopened_a: &OoxmlPackage,
    reopened_b: &OoxmlPackage,
    expected_threads: &[rocx_review::CommentThread],
    fonts: &Arc<FontRegistry>,
    body_id: &PartId,
) {
    let measurer = bundled_measurer(fonts);
    assert_eq!(
        CommentService::list_threads(reopened_a, None).unwrap(),
        expected_threads
    );
    assert_eq!(
        CommentService::list_threads(reopened_b, None).unwrap(),
        expected_threads
    );

    // Check reverted vs accepted formatting on P4 (index 4 in A and B, index 5 in tracked NoMarkup/Original).
    let tracked_no_markup_layout = layout_document_full(
        reopened_tracked,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::NoMarkup,
            ..LayoutOptions::default()
        },
    )
    .expect("tracked no-markup layout");
    let tracked_orig_layout = layout_document_full(
        reopened_tracked,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::Original,
            ..LayoutOptions::default()
        },
    )
    .expect("tracked original layout");
    let branch_a_layout =
        layout_document_full(reopened_a, &measurer, None, &LayoutOptions::default())
            .expect("branch A layout");
    let branch_b_layout =
        layout_document_full(reopened_b, &measurer, None, &LayoutOptions::default())
            .expect("branch B layout");

    let a_paras = collect_body_paragraph_boxes(&branch_a_layout);
    let b_paras = collect_body_paragraph_boxes(&branch_b_layout);
    let no_markup_paras = collect_body_paragraph_boxes(&tracked_no_markup_layout);
    let orig_paras = collect_body_paragraph_boxes(&tracked_orig_layout);

    let a_p4_run = &a_paras[4].lines[0].runs[0];
    let b_p4_run = &b_paras[4].lines[0].runs[0];
    let no_markup_p4_run = &no_markup_paras[5].lines[0].runs[0];
    let orig_p4_run = &orig_paras[5].lines[0].runs[0];
    assert_ne!(a_p4_run.font_key, b_p4_run.font_key);
    assert_eq!(a_p4_run.font_key, no_markup_p4_run.font_key);
    assert_eq!(a_p4_run.synthesis, no_markup_p4_run.synthesis);
    assert_eq!(b_p4_run.font_key, orig_p4_run.font_key);
    assert_eq!(b_p4_run.synthesis, orig_p4_run.synthesis);
    assert!(!b_p4_run.synthesis.faux_bold);
    assert!(!b_p4_run.synthesis.faux_italic);

    let b_p4_elem = collect_part_paragraphs(reopened_b, body_id)[4].clone();
    let a_p4_elem = collect_part_paragraphs(reopened_a, body_id)[4].clone();
    let cascade_b = StyleCascade::from_package(
        reopened_b,
        &rocx_layout::ThemeCatalog::from_package(reopened_b),
        &rocx_layout::CompatibilityProfile::from_package(reopened_b),
    );
    let cascade_a = StyleCascade::from_package(
        reopened_a,
        &rocx_layout::ThemeCatalog::from_package(reopened_a),
        &rocx_layout::CompatibilityProfile::from_package(reopened_a),
    );
    fn find_ppr(el: &OoxmlElement) -> Option<&OoxmlElement> {
        el.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ParagraphProperties)
            .map(Arc::as_ref)
    }
    let resolved_b_p4 = cascade_b.resolve_paragraph(None, find_ppr(&b_p4_elem), None);
    let resolved_a_p4 = cascade_a.resolve_paragraph(None, find_ppr(&a_p4_elem), None);
    assert_eq!(resolved_b_p4.alignment, ParagraphAlignment::Left);
    assert_eq!(resolved_a_p4.alignment, ParagraphAlignment::Center);
}

#[test]
fn d9_accept_all_equals_no_markup_and_reject_all_equals_original() {
    let body_id = PartId::new("word/document.xml").unwrap();
    let hdr_id = PartId::new("word/header1.xml").unwrap();
    let ftr_id = PartId::new("word/footer1.xml").unwrap();
    let alice = cfg("Alice", Some("AL"), "2026-11-22T11:00:00Z");
    let bob = cfg("Bob", Some("BB"), "2026-11-22T11:05:00Z");
    let fonts = bundled_fonts();

    let mut store = TreePackageStore::new(build_multi_story_base_pkg());
    TrackedAuthoringEngine::set_track_revisions(&mut store, true).unwrap();
    author_core_tracked_edits(&mut store, &body_id, &hdr_id, &ftr_id, &alice, &bob);

    // Core equivalence before structural split/join merges: exact layout & PageDisplayList parity.
    verify_d9_core_branch_parity(store.package(), &fonts, &body_id, &hdr_id, &ftr_id);

    // Add tracked split and tracked join across distinct paragraphs.
    let paras = store.body().index().paragraphs().to_vec();
    let p_split = paras[1];
    let p_join_1 = paras[2];
    let p_join_2 = paras[3];
    TrackedAuthoringEngine::split_paragraph(&mut store, &body_id, p_split, 5, &alice).unwrap();
    TrackedAuthoringEngine::join_paragraphs(&mut store, &body_id, p_join_1, p_join_2, &bob)
        .unwrap();

    let reopened_tracked = assert_d9_round_trip(store.package());
    let expected_threads = CommentService::list_threads(&reopened_tracked, None).unwrap();
    assert_eq!(expected_threads.len(), 2);
    assert_eq!(expected_threads[0].replies.len(), 1);

    let filter = MarkupFilter::default();
    let mut store_a = TreePackageStore::new(reopened_tracked.clone());
    let rep_a = accept_all_filtered(&mut store_a, &filter).unwrap();
    assert!(rep_a.resolved_groups > 0);
    assert!(
        RevisionInventory::scan(store_a.package())
            .unwrap()
            .groups
            .is_empty()
    );
    let reopened_a = assert_d9_round_trip(store_a.package());

    let mut store_b = TreePackageStore::new(reopened_tracked.clone());
    let rep_b = reject_all_filtered(&mut store_b, &filter).unwrap();
    assert!(rep_b.resolved_groups > 0);
    assert!(
        RevisionInventory::scan(store_b.package())
            .unwrap()
            .groups
            .is_empty()
    );
    let reopened_b = assert_d9_round_trip(store_b.package());

    let tracked_no_body = project_part_texts(
        &reopened_tracked,
        &body_id,
        MarkupViewMode::NoMarkup,
        &filter,
    );
    assert_eq!(
        project_part_texts(&reopened_a, &body_id, MarkupViewMode::NoMarkup, &filter),
        vec![
            tracked_no_body[0].clone(),
            tracked_no_body[1].clone(),
            tracked_no_body[2].clone(),
            format!("{}{}", tracked_no_body[3], tracked_no_body[4]),
            tracked_no_body[5].clone(),
        ]
    );
    assert_eq!(
        project_part_texts(&reopened_a, &hdr_id, MarkupViewMode::NoMarkup, &filter),
        project_part_texts(
            &reopened_tracked,
            &hdr_id,
            MarkupViewMode::NoMarkup,
            &filter
        )
    );
    assert_eq!(
        project_part_texts(&reopened_a, &ftr_id, MarkupViewMode::NoMarkup, &filter),
        project_part_texts(
            &reopened_tracked,
            &ftr_id,
            MarkupViewMode::NoMarkup,
            &filter
        )
    );

    let tracked_orig_body = project_part_texts(
        &reopened_tracked,
        &body_id,
        MarkupViewMode::Original,
        &filter,
    );
    assert_eq!(
        project_part_texts(&reopened_b, &body_id, MarkupViewMode::NoMarkup, &filter),
        vec![
            tracked_orig_body[0].clone(),
            format!("{}{}", tracked_orig_body[1], tracked_orig_body[2]),
            tracked_orig_body[3].clone(),
            tracked_orig_body[4].clone(),
            tracked_orig_body[5].clone(),
        ]
    );
    assert_eq!(
        project_part_texts(&reopened_b, &hdr_id, MarkupViewMode::NoMarkup, &filter),
        project_part_texts(
            &reopened_tracked,
            &hdr_id,
            MarkupViewMode::Original,
            &filter
        )
    );
    assert_eq!(
        project_part_texts(&reopened_b, &ftr_id, MarkupViewMode::NoMarkup, &filter),
        project_part_texts(
            &reopened_tracked,
            &ftr_id,
            MarkupViewMode::Original,
            &filter
        )
    );

    // Every paragraph in Branch A and Branch B also matches project_final_paragraph_text directly.
    for p in collect_part_paragraphs(&reopened_a, &body_id) {
        assert_eq!(
            project_final_paragraph_text(&p),
            project_paragraph_for_markup_mode(&p, MarkupViewMode::NoMarkup, &filter).text
        );
    }

    verify_resolved_formatting_and_comments(
        &reopened_tracked,
        &reopened_a,
        &reopened_b,
        &expected_threads,
        &fonts,
        &body_id,
    );
    verify_d9_table_branch_parity(&fonts);
}

fn build_minimal_doc_pkg(doc_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/></w:style></w:styles>"#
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
    .expect("zip minimal review pkg");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open minimal review pkg")
        .0
}

fn push_block_geometry(block: &BlockBox, out: &mut Vec<String>) {
    match block {
        BlockBox::Paragraph(p) => {
            out.push(format!(
                "P:{:.3},{:.3},{:.3},{:.3}|utf16={}|lines={}",
                p.rect.x0,
                p.rect.y0,
                p.rect.x1,
                p.rect.y1,
                p.utf16_len,
                p.lines.len()
            ));
            for line in p.lines.iter() {
                out.push(format!(
                    "L:{:.3},{:.3},{:.3},{:.3}|base={:.3}|bar={}:{:?}",
                    line.rect.x0,
                    line.rect.y0,
                    line.rect.x1,
                    line.rect.y1,
                    line.baseline_y_pt,
                    line.has_change_bar,
                    line.change_bar_author_color
                ));
            }
        }
        BlockBox::Table(tbl) => {
            out.push(format!(
                "T:{:.3},{:.3},{:.3},{:.3}|rows={}|borders={}|shadings={}",
                tbl.rect.x0,
                tbl.rect.y0,
                tbl.rect.x1,
                tbl.rect.y1,
                tbl.rows.len(),
                tbl.borders.len(),
                tbl.shadings.len()
            ));
            for row in tbl.rows.iter() {
                out.push(format!(
                    "R:{:.3},{:.3},{:.3},{:.3}|hdr={}|cells={}",
                    row.rect.x0,
                    row.rect.y0,
                    row.rect.x1,
                    row.rect.y1,
                    row.is_repeated_header,
                    row.cells.len()
                ));
                for cell in row.cells.iter() {
                    out.push(format!(
                        "C:col={}|gs={}|rs={}|{:.3},{:.3},{:.3},{:.3}",
                        cell.col_index,
                        cell.grid_span,
                        cell.row_span,
                        cell.rect.x0,
                        cell.rect.y0,
                        cell.rect.x1,
                        cell.rect.y1
                    ));
                    for inner in cell.blocks.iter() {
                        push_block_geometry(inner, out);
                    }
                }
            }
        }
        BlockBox::SubDocument(sd) => {
            out.push(format!(
                "SD:{:.3},{:.3},{:.3},{:.3}|{}|{}",
                sd.rect.x0, sd.rect.y0, sd.rect.x1, sd.rect.y1, sd.rel_id, sd.target_path
            ));
        }
    }
}

fn layout_geometry_signature(layout: &DocumentLayout) -> Vec<String> {
    let mut out = vec![format!(
        "DOC:sections={}|pages={}",
        layout.section_count,
        layout.pages.len()
    )];
    for page in layout.pages.iter() {
        out.push(format!(
            "PAGE:{}:sec={}|w={:.3}|h={:.3}|cols={}",
            page.page_index,
            page.section_index,
            page.width_pt,
            page.height_pt,
            page.columns.len()
        ));
        for col in page.columns.iter() {
            for block in col.blocks.iter() {
                push_block_geometry(block, &mut out);
            }
        }
    }
    out
}

fn table_has_any_change_bar(layout: &DocumentLayout) -> bool {
    layout.pages.iter().any(|page| {
        page.columns.iter().any(|col| {
            col.blocks.iter().any(|block| match block {
                BlockBox::Table(tbl) => tbl.rows.iter().any(|row| {
                    row.cells.iter().any(|cell| {
                        cell.blocks.iter().any(|inner| match inner {
                            BlockBox::Paragraph(p) => p.lines.iter().any(|l| l.has_change_bar),
                            BlockBox::Table(_) | BlockBox::SubDocument(_) => false,
                        })
                    })
                }),
                BlockBox::Paragraph(_) | BlockBox::SubDocument(_) => false,
            })
        })
    })
}

fn verify_d9_table_branch_parity(fonts: &Arc<FontRegistry>) {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:tbl>
                    <w:tblPr>
                        <w:tblW w:w="6480" w:type="dxa"/>
                        <w:tblCellMar>
                            <w:top w:w="100" w:type="dxa"/>
                            <w:left w:w="100" w:type="dxa"/>
                            <w:bottom w:w="100" w:type="dxa"/>
                            <w:right w:w="100" w:type="dxa"/>
                        </w:tblCellMar>
                        <w:tblPrChange w:id="15" w:author="Bob" w:date="2026-01-01T00:00:00Z">
                            <w:tblPr>
                                <w:tblW w:w="4320" w:type="dxa"/>
                                <w:tblCellMar>
                                    <w:top w:w="220" w:type="dxa"/>
                                    <w:left w:w="220" w:type="dxa"/>
                                    <w:bottom w:w="220" w:type="dxa"/>
                                    <w:right w:w="220" w:type="dxa"/>
                                </w:tblCellMar>
                            </w:tblPr>
                        </w:tblPrChange>
                    </w:tblPr>
                    <w:tblGrid>
                        <w:gridCol w:w="3240"/>
                        <w:gridCol w:w="3240"/>
                    </w:tblGrid>
                    <w:tr>
                        <w:tc>
                            <w:tcPr>
                                <w:tcW w:w="3240" w:type="dxa"/>
                                <w:shd w:val="clear" w:color="auto" w:fill="FFFFFF"/>
                                <w:tcPrChange w:id="10" w:author="Alice" w:date="2026-01-01T00:00:00Z">
                                    <w:tcPr>
                                        <w:tcW w:w="3240" w:type="dxa"/>
                                        <w:shd w:val="clear" w:color="auto" w:fill="DDDDDD"/>
                                    </w:tcPr>
                                </w:tcPrChange>
                            </w:tcPr>
                            <w:p><w:r><w:t>Keep A</w:t></w:r></w:p>
                        </w:tc>
                        <w:tc>
                            <w:tcPr><w:tcW w:w="3240" w:type="dxa"/></w:tcPr>
                            <w:p><w:r><w:t>Keep B</w:t></w:r></w:p>
                        </w:tc>
                    </w:tr>
                    <w:tr>
                        <w:trPr>
                            <w:del w:id="11" w:author="Alice" w:date="2026-01-01T00:00:00Z"/>
                            <w:trPrChange w:id="12" w:author="Alice" w:date="2026-01-01T00:00:00Z">
                                <w:trPr>
                                    <w:trHeight w:val="720" w:hRule="exact"/>
                                </w:trPr>
                            </w:trPrChange>
                        </w:trPr>
                        <w:tc>
                            <w:tcPr><w:tcW w:w="3240" w:type="dxa"/></w:tcPr>
                            <w:p><w:del w:id="11" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:delText>Deleted Row A</w:delText></w:r></w:del></w:p>
                        </w:tc>
                        <w:tc>
                            <w:tcPr><w:tcW w:w="3240" w:type="dxa"/></w:tcPr>
                            <w:p><w:del w:id="11" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:delText>Deleted Row B</w:delText></w:r></w:del></w:p>
                        </w:tc>
                    </w:tr>
                    <w:tr>
                        <w:trPr>
                            <w:ins w:id="13" w:author="Bob" w:date="2026-01-01T00:00:00Z"/>
                        </w:trPr>
                        <w:tc>
                            <w:tcPr><w:tcW w:w="3240" w:type="dxa"/></w:tcPr>
                            <w:p><w:ins w:id="14" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:t>Inserted Row A</w:t></w:r></w:ins></w:p>
                        </w:tc>
                        <w:tc>
                            <w:tcPr><w:tcW w:w="3240" w:type="dxa"/></w:tcPr>
                            <w:p><w:ins w:id="14" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:t>Inserted Row B</w:t></w:r></w:ins></w:p>
                        </w:tc>
                    </w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let tracked = build_minimal_doc_pkg(&doc_xml);
    let measurer = bundled_measurer(fonts);

    let mut store_accept = TreePackageStore::new(tracked.clone());
    accept_all_filtered(&mut store_accept, &MarkupFilter::default()).expect("accept all table");
    let accepted_bytes = store_accept.package().to_bytes().expect("accept bytes");
    let accepted = OoxmlPackage::from_bytes(&accepted_bytes, &ResourceLimits::DEFAULT)
        .expect("reopen accept")
        .0;

    let mut store_reject = TreePackageStore::new(tracked.clone());
    reject_all_filtered(&mut store_reject, &MarkupFilter::default()).expect("reject all table");
    let rejected_bytes = store_reject.package().to_bytes().expect("reject bytes");
    let rejected = OoxmlPackage::from_bytes(&rejected_bytes, &ResourceLimits::DEFAULT)
        .expect("reopen reject")
        .0;

    let no_markup_layout = layout_document_full(
        &tracked,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::NoMarkup,
            ..LayoutOptions::default()
        },
    )
    .expect("no markup table layout");
    let accept_layout = layout_document_full(&accepted, &measurer, None, &LayoutOptions::default())
        .expect("accepted table layout");
    let (no_markup_paint, _) = paint_document_layout_with_semantics(
        &no_markup_layout,
        &tracked,
        fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::NoMarkup,
            ..PaintOptions::default()
        },
    )
    .expect("no markup table paint");
    let (accept_paint, _) = paint_document_layout_with_semantics(
        &accept_layout,
        &accepted,
        fonts,
        &PaintOptions::default(),
    )
    .expect("accept table paint");
    assert_eq!(
        layout_geometry_signature(&no_markup_layout),
        layout_geometry_signature(&accept_layout),
        "D9 table NoMarkup geometry must equal Accept All"
    );
    assert_eq!(
        no_markup_paint, accept_paint,
        "D9 table NoMarkup paint must equal Accept All"
    );

    let original_layout = layout_document_full(
        &tracked,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::Original,
            ..LayoutOptions::default()
        },
    )
    .expect("original table layout");
    let reject_layout = layout_document_full(&rejected, &measurer, None, &LayoutOptions::default())
        .expect("rejected table layout");
    let (original_paint, _) = paint_document_layout_with_semantics(
        &original_layout,
        &tracked,
        fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::Original,
            ..PaintOptions::default()
        },
    )
    .expect("original table paint");
    let (reject_paint, _) = paint_document_layout_with_semantics(
        &reject_layout,
        &rejected,
        fonts,
        &PaintOptions::default(),
    )
    .expect("reject table paint");
    assert_eq!(
        layout_geometry_signature(&original_layout),
        layout_geometry_signature(&reject_layout),
        "D9 table Original geometry must equal Reject All"
    );
    assert_eq!(
        original_paint, reject_paint,
        "D9 table Original paint must equal Reject All"
    );
    assert_ne!(
        original_paint, no_markup_paint,
        "Original and NoMarkup table branches must differ under table/row/cell tracked changes"
    );

    for mode in [MarkupViewMode::AllMarkup, MarkupViewMode::SimpleMarkup] {
        let layout = layout_document_full(
            &tracked,
            &measurer,
            None,
            &LayoutOptions {
                markup_mode: mode,
                ..LayoutOptions::default()
            },
        )
        .expect("markup table layout");
        assert!(
            table_has_any_change_bar(&layout),
            "table tracked edits must emit margin change bars in {mode:?}"
        );
    }
}

#[test]
fn original_mode_preserves_section_break_with_tracked_ppr_change() {
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = bundled_measurer(&fonts);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p>
                    <w:pPr>
                        <w:jc w:val="right"/>
                        <w:sectPr>
                            <w:pgSz w:w="12240" w:h="15840"/>
                            <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                        </w:sectPr>
                        <w:pPrChange w:id="20" w:author="Alice" w:date="2026-01-01T00:00:00Z">
                            <w:pPr><w:jc w:val="left"/></w:pPr>
                        </w:pPrChange>
                    </w:pPr>
                    <w:r><w:t>Section 1 portrait text</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:t>Section 2 landscape text</w:t></w:r>
                </w:p>
                <w:sectPr>
                    <w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );
    let tracked = build_minimal_doc_pkg(&doc_xml);

    let mut store_reject = TreePackageStore::new(tracked.clone());
    reject_all_filtered(&mut store_reject, &MarkupFilter::default()).expect("reject all section");
    let rejected_bytes = store_reject.package().to_bytes().expect("reject bytes");
    let rejected = OoxmlPackage::from_bytes(&rejected_bytes, &ResourceLimits::DEFAULT)
        .expect("reopen rejected section")
        .0;

    let mut store_accept = TreePackageStore::new(tracked.clone());
    accept_all_filtered(&mut store_accept, &MarkupFilter::default()).expect("accept all section");
    let accepted_bytes = store_accept.package().to_bytes().expect("accept bytes");
    let accepted = OoxmlPackage::from_bytes(&accepted_bytes, &ResourceLimits::DEFAULT)
        .expect("reopen accepted section")
        .0;

    let orig_layout = layout_document_full(
        &tracked,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::Original,
            ..LayoutOptions::default()
        },
    )
    .expect("original layout");
    let reject_layout = layout_document_full(&rejected, &measurer, None, &LayoutOptions::default())
        .expect("reject layout");
    assert_eq!(orig_layout.section_count, 2);
    assert_eq!(orig_layout.pages.len(), 2);
    assert!(orig_layout.pages[0].width_pt < orig_layout.pages[0].height_pt);
    assert!(orig_layout.pages[1].width_pt > orig_layout.pages[1].height_pt);
    assert_eq!(
        layout_geometry_signature(&orig_layout),
        layout_geometry_signature(&reject_layout)
    );

    let (orig_paint, _) = paint_document_layout_with_semantics(
        &orig_layout,
        &tracked,
        &fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::Original,
            ..PaintOptions::default()
        },
    )
    .expect("original paint");
    let (reject_paint, _) = paint_document_layout_with_semantics(
        &reject_layout,
        &rejected,
        &fonts,
        &PaintOptions::default(),
    )
    .expect("reject paint");
    assert_eq!(orig_paint, reject_paint);

    let no_markup_layout = layout_document_full(
        &tracked,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::NoMarkup,
            ..LayoutOptions::default()
        },
    )
    .expect("no markup layout");
    let accept_layout = layout_document_full(&accepted, &measurer, None, &LayoutOptions::default())
        .expect("accept layout");
    assert_eq!(
        layout_geometry_signature(&no_markup_layout),
        layout_geometry_signature(&accept_layout)
    );
    let (no_markup_paint, _) = paint_document_layout_with_semantics(
        &no_markup_layout,
        &tracked,
        &fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::NoMarkup,
            ..PaintOptions::default()
        },
    )
    .expect("no markup paint");
    let (accept_paint, _) = paint_document_layout_with_semantics(
        &accept_layout,
        &accepted,
        &fonts,
        &PaintOptions::default(),
    )
    .expect("accept paint");
    assert_eq!(no_markup_paint, accept_paint);
    assert_ne!(
        orig_paint, no_markup_paint,
        "Original and NoMarkup must differ on pre-change vs post-change paragraph alignment"
    );
}

fn build_d12_multipage_pkg() -> OoxmlPackage {
    let mut body = String::new();
    for idx in 0..48 {
        if idx == 15 || idx == 31 {
            body.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
        } else {
            body.push_str(&format!(
                r#"<w:p><w:r><w:t xml:space="preserve">Paragraph {idx:02}: deterministic layout line spanning enough words to paginate cleanly across multiple pages in all markup view modes.</w:t></w:r></w:p>"#
            ));
        }
    }
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body}<w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#
    );
    let hdr_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>D12 Header</w:t></w:r></w:p></w:hdr>"#
    );
    let bytes = build_package_bytes(
        &doc_xml,
        &settings_xml,
        &[("word/header1.xml", CONTENT_TYPE_HEADER, hdr_xml.as_bytes())],
        &[("rIdHdr", REL_TYPE_HEADER, "header1.xml")],
    );
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open d12 pkg")
        .0
}

struct D12Env<'a> {
    fonts: &'a Arc<FontRegistry>,
    measurer: &'a ShapedTextMeasurer,
}

#[derive(Clone, Copy)]
enum WarmReuseExpectation {
    Cold,
    NoMarkupOnly {
        min_reused_prewalk: usize,
        min_prefix_pages: usize,
        min_suffix_pages: usize,
    },
    AllModes {
        min_reused_prewalk: usize,
        min_prefix_pages: usize,
        min_suffix_pages: usize,
    },
}

fn assert_warm_cache_stats(
    step_label: &str,
    mode: MarkupViewMode,
    filter_idx: usize,
    stats: &IncrementalLayoutStats,
    expect: WarmReuseExpectation,
) {
    let check_mode = match expect {
        WarmReuseExpectation::Cold => false,
        WarmReuseExpectation::NoMarkupOnly { .. } => {
            matches!(mode, MarkupViewMode::NoMarkup | MarkupViewMode::Original)
        }
        WarmReuseExpectation::AllModes { .. } => true,
    };
    if !check_mode {
        return;
    }
    let (min_reused_prewalk, min_prefix_pages, min_suffix_pages) = match expect {
        WarmReuseExpectation::Cold => (0, 0, 0),
        WarmReuseExpectation::NoMarkupOnly {
            min_reused_prewalk,
            min_prefix_pages,
            min_suffix_pages,
        }
        | WarmReuseExpectation::AllModes {
            min_reused_prewalk,
            min_prefix_pages,
            min_suffix_pages,
        } => (min_reused_prewalk, min_prefix_pages, min_suffix_pages),
    };
    assert!(
        stats.reused_prewalk_blocks >= min_reused_prewalk,
        "{step_label} {mode:?} filter#{filter_idx} expected reused_prewalk_blocks >= {min_reused_prewalk}, got {} (stats={stats:?})",
        stats.reused_prewalk_blocks
    );
    assert!(
        stats.prefix_pages_reused >= min_prefix_pages,
        "{step_label} {mode:?} filter#{filter_idx} expected prefix_pages_reused >= {min_prefix_pages}, got {} (stats={stats:?})",
        stats.prefix_pages_reused
    );
    assert!(
        stats.suffix_pages_reused >= min_suffix_pages,
        "{step_label} {mode:?} filter#{filter_idx} expected suffix_pages_reused >= {min_suffix_pages}, got {} (stats={stats:?})",
        stats.suffix_pages_reused
    );
}

fn assert_d12_paint_parity(
    step_label: &str,
    mode: MarkupViewMode,
    filter_idx: usize,
    pkg: &OoxmlPackage,
    fonts: &Arc<FontRegistry>,
    layouts: [&rocx_layout::DocumentLayout; 3],
) {
    let [full, inc_shared, inc_warm] = layouts;
    let paint_opts = PaintOptions {
        markup_mode: mode,
        show_comment_highlights: matches!(
            mode,
            MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
        ),
        ..PaintOptions::default()
    };
    let (dl_full, sem_full) =
        paint_document_layout_with_semantics(full, pkg, fonts, &paint_opts).expect("paint full");
    let (dl_shared, sem_shared) =
        paint_document_layout_with_semantics(inc_shared, pkg, fonts, &paint_opts)
            .expect("paint shared inc");
    let (dl_warm, sem_warm) =
        paint_document_layout_with_semantics(inc_warm, pkg, fonts, &paint_opts)
            .expect("paint warm inc");
    let full_hashes: Vec<u64> = dl_full.iter().map(PageDisplayList::content_hash).collect();
    let shared_hashes: Vec<u64> = dl_shared
        .iter()
        .map(PageDisplayList::content_hash)
        .collect();
    let warm_hashes: Vec<u64> = dl_warm.iter().map(PageDisplayList::content_hash).collect();
    assert_eq!(
        shared_hashes, full_hashes,
        "{step_label} {mode:?} filter#{filter_idx} shared display list hash"
    );
    assert_eq!(
        warm_hashes, full_hashes,
        "{step_label} {mode:?} filter#{filter_idx} warm display list hash"
    );
    assert_eq!(
        sem_shared, sem_full,
        "{step_label} {mode:?} filter#{filter_idx} shared semantics"
    );
    assert_eq!(
        sem_warm, sem_full,
        "{step_label} {mode:?} filter#{filter_idx} warm semantics"
    );
}

fn assert_step_d12_parity(
    step_label: &str,
    pkg: &OoxmlPackage,
    env: &D12Env<'_>,
    shared_cache: &mut IncrementalLayoutCache,
    warm_caches: &mut [[IncrementalLayoutCache; 5]; 4],
    expect: WarmReuseExpectation,
) {
    assert_step_d12_parity_with_change(
        step_label,
        pkg,
        env,
        shared_cache,
        warm_caches,
        expect,
        None,
    );
}

fn assert_step_d12_parity_with_change(
    step_label: &str,
    pkg: &OoxmlPackage,
    env: &D12Env<'_>,
    shared_cache: &mut IncrementalLayoutCache,
    warm_caches: &mut [[IncrementalLayoutCache; 5]; 4],
    expect: WarmReuseExpectation,
    change: Option<&ModelChange>,
) {
    let hide_bob = MarkupFilter {
        hidden_authors: BTreeSet::from(["Bob".to_owned()]),
        ..MarkupFilter::default()
    };
    let hide_alice = MarkupFilter {
        hidden_authors: BTreeSet::from(["Alice".to_owned()]),
        ..MarkupFilter::default()
    };
    let hide_comments = MarkupFilter {
        show_comments: false,
        ..MarkupFilter::default()
    };
    let hide_formatting = MarkupFilter {
        show_formatting: false,
        ..MarkupFilter::default()
    };
    let modes = [
        MarkupViewMode::AllMarkup,
        MarkupViewMode::SimpleMarkup,
        MarkupViewMode::NoMarkup,
        MarkupViewMode::Original,
    ];
    let filters = [
        MarkupFilter::default(),
        hide_bob,
        hide_alice,
        hide_comments,
        hide_formatting,
    ];

    for (mode_idx, mode) in modes.into_iter().enumerate() {
        for (filter_idx, filter) in filters.iter().enumerate() {
            let opts = LayoutOptions {
                markup_mode: mode,
                markup_filter: filter.clone(),
                ..LayoutOptions::default()
            };
            let full = layout_document_full(pkg, env.measurer, None, &opts).expect("full layout");
            assert!(
                full.pages.len() >= 2,
                "{step_label} {mode:?} filter#{filter_idx} expected multi-page layout, got {}",
                full.pages.len()
            );
            let inc_shared =
                layout_document_incremental(pkg, env.measurer, None, &opts, shared_cache, change)
                    .expect("shared incremental layout");
            let warm_cache = &mut warm_caches[mode_idx][filter_idx];
            let inc_warm =
                layout_document_incremental(pkg, env.measurer, None, &opts, warm_cache, change)
                    .expect("warm per-(mode,filter) incremental layout");

            let stats = warm_cache.last_stats().expect("warm incremental stats");
            assert_warm_cache_stats(step_label, mode, filter_idx, stats, expect);

            assert_eq!(
                inc_shared.layout_hash(),
                full.layout_hash(),
                "{step_label} {mode:?} filter#{filter_idx} shared layout_hash"
            );
            assert_eq!(
                inc_warm.layout_hash(),
                full.layout_hash(),
                "{step_label} {mode:?} filter#{filter_idx} warm layout_hash"
            );
            assert_eq!(inc_shared.pages, full.pages);
            assert_eq!(inc_warm.pages, full.pages);
            assert_d12_paint_parity(
                step_label,
                mode,
                filter_idx,
                pkg,
                env.fonts,
                [&full, &inc_shared, &inc_warm],
            );
        }
    }
}

#[test]
fn d12_incremental_vs_full_layout_parity_across_all_four_markup_modes() {
    let body_id = PartId::new("word/document.xml").unwrap();
    let alice = cfg("Alice", Some("AL"), "2026-11-22T11:10:00Z");
    let bob = cfg("Bob", Some("BB"), "2026-11-22T11:12:00Z");
    let fonts = bundled_fonts();
    let measurer = bundled_measurer(&fonts);
    let env = D12Env {
        fonts: &fonts,
        measurer: &measurer,
    };

    let mut store = TreePackageStore::new(build_d12_multipage_pkg());
    let paras = store.body().index().paragraphs().to_vec();
    let p2 = paras[2];
    let p_page2 = paras[24];

    let mut shared_cache = IncrementalLayoutCache::new();
    let mut warm_caches: [[IncrementalLayoutCache; 5]; 4] =
        std::array::from_fn(|_| std::array::from_fn(|_| IncrementalLayoutCache::new()));

    assert_step_d12_parity(
        "step0_cold",
        store.package(),
        &env,
        &mut shared_cache,
        &mut warm_caches,
        WarmReuseExpectation::Cold,
    );

    // Step 1: Tracked insert on page 1 (`Alice` introduced in catalog; NoMarkup/Original reuse 47/48 blocks + 2 suffix pages).
    TrackedAuthoringEngine::insert_text(
        &mut store,
        &body_id,
        p2,
        14,
        " [Alice tracked insert]",
        &alice,
    )
    .unwrap();
    assert_step_d12_parity(
        "step1_tracked_insert",
        store.package(),
        &env,
        &mut shared_cache,
        &mut warm_caches,
        WarmReuseExpectation::NoMarkupOnly {
            min_reused_prewalk: 47,
            min_prefix_pages: 0,
            min_suffix_pages: 2,
        },
    );

    // Step 2: Cross-author tracked delete on page 2 (`Bob` introduced in catalog).
    TrackedAuthoringEngine::delete_range(&mut store, &body_id, p_page2, 0, 14, &bob).unwrap();
    assert_step_d12_parity(
        "step2_tracked_delete",
        store.package(),
        &env,
        &mut shared_cache,
        &mut warm_caches,
        WarmReuseExpectation::NoMarkupOnly {
            min_reused_prewalk: 47,
            min_prefix_pages: 1,
            min_suffix_pages: 1,
        },
    );

    // Step 2b: Steady-author tracked edit on page 2 (`Bob` already in catalog; all 4 modes reuse prewalk + page 1 prefix + page 3 suffix).
    TrackedAuthoringEngine::insert_text(&mut store, &body_id, p_page2, 14, " [Bob note]", &bob)
        .unwrap();
    assert_step_d12_parity(
        "step2b_steady_page2_edit",
        store.package(),
        &env,
        &mut shared_cache,
        &mut warm_caches,
        WarmReuseExpectation::AllModes {
            min_reused_prewalk: 47,
            min_prefix_pages: 1,
            min_suffix_pages: 1,
        },
    );

    // Step 3: Accept only Alice's change group while keeping Bob's revisions on page 2.
    let inv = RevisionInventory::scan(store.package()).unwrap();
    assert_eq!(inv.groups.len(), 3);
    let alice_gid = inv
        .groups
        .iter()
        .find(|g| g.author() == "Alice")
        .expect("Alice group")
        .group_id;
    accept_change_group(&mut store, alice_gid, &MarkupFilter::default()).unwrap();
    assert_step_d12_parity(
        "step3_accept_one",
        store.package(),
        &env,
        &mut shared_cache,
        &mut warm_caches,
        WarmReuseExpectation::NoMarkupOnly {
            min_reused_prewalk: 47,
            min_prefix_pages: 0,
            min_suffix_pages: 2,
        },
    );

    // Step 4: Add comment and reply (`comments.xml` and rels added).
    let cid =
        CommentService::create_comment(&mut store, &body_id, p2, 0, 12, "Check wording", &alice)
            .unwrap();
    CommentService::reply_to_comment(&mut store, &cid, "Reviewed", &bob).unwrap();
    assert_step_d12_parity(
        "step4_add_comment",
        store.package(),
        &env,
        &mut shared_cache,
        &mut warm_caches,
        WarmReuseExpectation::Cold,
    );

    // Step 5: Steady-author tracked run + paragraph formatting on page 2 only (page 1 & comments unchanged -> all 4 modes splice page 1 & page 3).
    TrackedAuthoringEngine::set_run_properties(
        &mut store,
        &body_id,
        p_page2,
        0,
        10,
        vec![OoxmlProperty::flag("b")],
        &bob,
    )
    .unwrap();
    TrackedAuthoringEngine::set_paragraph_properties(
        &mut store,
        &body_id,
        p_page2,
        vec![OoxmlProperty::val("jc", "center")],
        &bob,
    )
    .unwrap();
    assert_step_d12_parity(
        "step5_tracked_formatting_page2",
        store.package(),
        &env,
        &mut shared_cache,
        &mut warm_caches,
        WarmReuseExpectation::AllModes {
            min_reused_prewalk: 47,
            min_prefix_pages: 1,
            min_suffix_pages: 1,
        },
    );

    // Step 6: Steady-author tracked formatting on page 1 overlapping comment anchor (`open_comments` prewalk reuse + 2 suffix pages across all 4 modes).
    TrackedAuthoringEngine::set_run_properties(
        &mut store,
        &body_id,
        p2,
        0,
        10,
        vec![OoxmlProperty::flag("i")],
        &alice,
    )
    .unwrap();
    assert_step_d12_parity(
        "step6_tracked_formatting_page1",
        store.package(),
        &env,
        &mut shared_cache,
        &mut warm_caches,
        WarmReuseExpectation::AllModes {
            min_reused_prewalk: 47,
            min_prefix_pages: 0,
            min_suffix_pages: 2,
        },
    );

    // Verify all 4 modes produce distinct PageDisplayList hashes when rendered.
    let mode_hashes: BTreeSet<u64> = [
        MarkupViewMode::AllMarkup,
        MarkupViewMode::SimpleMarkup,
        MarkupViewMode::NoMarkup,
        MarkupViewMode::Original,
    ]
    .into_iter()
    .map(|mode| {
        let layout = layout_document_full(
            store.package(),
            &measurer,
            None,
            &LayoutOptions {
                markup_mode: mode,
                ..LayoutOptions::default()
            },
        )
        .unwrap();
        let (pages, _) = paint_document_layout_with_semantics(
            &layout,
            store.package(),
            &fonts,
            &PaintOptions {
                markup_mode: mode,
                show_comment_highlights: true,
                ..PaintOptions::default()
            },
        )
        .unwrap();
        pages[0].content_hash()
    })
    .collect();
    assert_eq!(mode_hashes.len(), 4);
}

fn incompressible_ascii_payload(len: usize) -> String {
    const ALPHABET: &[u8] =
        b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%*+,-.:;=?@[]^_{|}~";
    let mut out = String::with_capacity(len);
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    for idx in 0..len {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407 ^ (idx as u64));
        let ch_idx = ((state >> 32) as usize) % ALPHABET.len();
        out.push(ALPHABET[ch_idx] as char);
    }
    out
}

fn build_hostile_review_pkg(oversized_comment_bytes: Option<usize>) -> OoxmlPackage {
    let huge_body = oversized_comment_bytes
        .map(incompressible_ascii_payload)
        .unwrap_or_default();
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}">
        <w:body>
            <w:p>
                <w:commentRangeStart w:id="1"/>
                <w:ins w:id="abc" w:author="Alice">
                    <w:del w:id="abc" w:author="Bob">
                        <w:ins w:id="{}" w:author="Carol">
                            <w:r><w:t>NestedIns</w:t></w:r>
                        </w:ins>
                    </w:del>
                </w:ins>
                <w:r><w:commentReference w:id="9"/><w:commentReference w:id="10"/><w:t>OrphanEndMissing</w:t></w:r>
            </w:p>
            <w:p>
                <w:ins w:id="7" w:author="Alice"><w:r><w:t>DupOne</w:t></w:r></w:ins>
                <w:ins w:id="7" w:author="Alice"><w:r><w:t>DupTwo</w:t></w:r></w:ins>
                <w:commentRangeEnd w:id="404"/>
            </w:p>
        </w:body></w:document>"#,
        i64::MAX
    );
    let comments_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}">
            <w:comment w:id="1" w:author="Alice"><w:p w14:paraId="0000000A"><w:r><w:t>Cycle A</w:t></w:r></w:p></w:comment>
            <w:comment w:id="2" w:author="Bob"><w:p w14:paraId="0000000B"><w:r><w:t>Cycle B</w:t></w:r></w:p></w:comment>
            <w:comment w:id="3" w:author="Carol"><w:p w14:paraId="0000000C"><w:r><w:t>Cycle C</w:t></w:r></w:p></w:comment>
            <w:comment w:id="7" w:author="Alice"><w:p w14:paraId="0000000D"><w:r><w:t>Dup1</w:t></w:r></w:p></w:comment>
            <w:comment w:id="7" w:author="Bob"><w:p w14:paraId="0000000E"><w:r><w:t>Dup2</w:t></w:r></w:p></w:comment>
            <w:comment w:id="9" w:author="Alice"><w:p w14:paraId="0000000F"/></w:comment>
            <w:comment w:id="10" w:author="Alice"/>
            <w:comment w:id="11" w:author="Eve"><w:p w14:paraId="00000010"><w:r><w:t>{huge_body}</w:t></w:r></w:p></w:comment>
        </w:comments>"#
    );
    let ext_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w15:commentsEx xmlns:w15="{W15_NS}">
            <w15:commentEx w15:paraId="0000000A" w15:paraIdParent="0000000C" w15:done="0"/>
            <w15:commentEx w15:paraId="0000000B" w15:paraIdParent="0000000A" w15:done="0"/>
            <w15:commentEx w15:paraId="0000000C" w15:paraIdParent="0000000B" w15:done="0"/>
        </w15:commentsEx>"#
    );
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#
    );
    let bytes = build_package_bytes(
        &doc_xml,
        &settings_xml,
        &[
            (
                "word/comments.xml",
                CONTENT_TYPE_COMMENTS,
                comments_xml.as_bytes(),
            ),
            (
                "word/commentsExtended.xml",
                CONTENT_TYPE_COMMENTS_EXTENDED,
                ext_xml.as_bytes(),
            ),
        ],
        &[
            ("rIdComments", REL_TYPE_COMMENTS, "comments.xml"),
            (
                "rIdCommentsEx",
                REL_TYPE_COMMENTS_EXTENDED,
                "commentsExtended.xml",
            ),
        ],
    );
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open hostile pkg under unmodified default limits")
        .0
}

#[test]
fn d12_model_change_hinted_tracked_incremental_matches_full() {
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = bundled_measurer(&fonts);
    let paras_xml = concat!(
        r#"<w:p><w:ins w:id="1" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t>Seed </w:t></w:r></w:ins><w:r><w:t>Page 0 paragraph one.</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>Page 0 paragraph two.</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>Page 1 paragraph one.</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>Page 1 paragraph two.</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>Page 2 paragraph one.</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>Page 2 target paragraph.</w:t></w:r></w:p>"#,
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{paras_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let pkg0 = build_minimal_doc_pkg(&doc_xml);
    let mut store = TreePackageStore::new(pkg0);
    let target_para = *store
        .body()
        .index()
        .paragraphs()
        .last()
        .expect("last paragraph exists");

    let modes = [
        MarkupViewMode::AllMarkup,
        MarkupViewMode::SimpleMarkup,
        MarkupViewMode::NoMarkup,
        MarkupViewMode::Original,
    ];
    let mut caches = [
        IncrementalLayoutCache::new(),
        IncrementalLayoutCache::new(),
        IncrementalLayoutCache::new(),
        IncrementalLayoutCache::new(),
    ];
    let pkg_before = store.snapshot();
    let mut prev_layouts = Vec::new();
    for (idx, mode) in modes.iter().enumerate() {
        let opts = LayoutOptions {
            markup_mode: *mode,
            ..LayoutOptions::default()
        };
        let layout = layout_document_incremental(
            &pkg_before,
            &measurer,
            None,
            &opts,
            &mut caches[idx],
            None,
        )
        .expect("cold layout before ModelChange");
        assert!(layout.total_pages() >= 2, "expected multi-page layout");
        prev_layouts.push(layout);
    }

    let change = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertTrackedText {
                paragraph_id: target_para,
                offset: 0,
                text: "Hinted ".to_owned(),
                revision_id: 700,
                author: "Alice".to_owned(),
                date: "2026-01-01T00:00:00Z".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("tracked insert ModelChange");
    let pkg_after = store.snapshot();

    for (idx, mode) in modes.iter().enumerate() {
        let opts = LayoutOptions {
            markup_mode: *mode,
            ..LayoutOptions::default()
        };
        let inc = layout_document_incremental(
            &pkg_after,
            &measurer,
            None,
            &opts,
            &mut caches[idx],
            Some(&change),
        )
        .expect("hinted incremental layout");
        let full = layout_document_full(&pkg_after, &measurer, None, &opts).expect("full layout");
        assert_eq!(inc, full, "hinted incremental mismatch in {mode:?}");
        assert!(
            Arc::ptr_eq(&prev_layouts[idx].pages[0], &inc.pages[0]),
            "trailing-page hinted tracked edit must reuse page 0 in {mode:?} (prev_pages={}, curr_pages={}, stats={:?})",
            prev_layouts[idx].total_pages(),
            inc.total_pages(),
            caches[idx].last_stats()
        );
        let paint_opts = PaintOptions {
            markup_mode: *mode,
            ..PaintOptions::default()
        };
        let (inc_paint, _) =
            paint_document_layout_with_semantics(&inc, &pkg_after, &fonts, &paint_opts)
                .expect("hinted paint");
        let (full_paint, _) =
            paint_document_layout_with_semantics(&full, &pkg_after, &fonts, &paint_opts)
                .expect("full paint");
        assert_eq!(inc_paint, full_paint, "hinted paint mismatch in {mode:?}");
    }
}

fn exercise_hostile_package(
    pkg: &OoxmlPackage,
    fonts: &Arc<FontRegistry>,
    bob: &TrackedAuthoringConfig,
) {
    let measurer = bundled_measurer(fonts);

    let inv = RevisionInventory::scan(pkg).expect("scan must never panic or loop");
    assert!(!inv.groups.is_empty());

    let threads = CommentService::list_threads(pkg, None).expect("cycle-safe list_threads");
    assert!(!threads.is_empty());

    for mode in [
        MarkupViewMode::AllMarkup,
        MarkupViewMode::SimpleMarkup,
        MarkupViewMode::NoMarkup,
        MarkupViewMode::Original,
    ] {
        let layout = layout_document_full(
            pkg,
            &measurer,
            None,
            &LayoutOptions {
                markup_mode: mode,
                ..LayoutOptions::default()
            },
        )
        .expect("hostile layout");
        if mode == MarkupViewMode::AllMarkup {
            let layout_threads = CommentService::list_threads(pkg, Some(&layout))
                .expect("cycle-safe list_threads with AllMarkup layout");
            assert!(!layout_threads.is_empty());
        }
        let _ = paint_document_layout_with_semantics(
            &layout,
            pkg,
            fonts,
            &PaintOptions {
                markup_mode: mode,
                show_comment_highlights: true,
                ..PaintOptions::default()
            },
        )
        .expect("hostile paint");
    }

    let mut store_acc = TreePackageStore::new(pkg.clone());
    assert!(accept_all_filtered(&mut store_acc, &MarkupFilter::default()).is_ok());
    validate_package_invariants(store_acc.package()).unwrap();
    let _ = RevisionInventory::scan(store_acc.package())
        .expect("post-accept revision scan must succeed");

    let mut store_rej = TreePackageStore::new(pkg.clone());
    assert!(reject_all_filtered(&mut store_rej, &MarkupFilter::default()).is_ok());
    validate_package_invariants(store_rej.package()).unwrap();
    let _ = RevisionInventory::scan(store_rej.package())
        .expect("post-reject revision scan must succeed");

    // Cyclic thread mutations must fail closed with CycleDetected; empty paraId-less comment fails with InvalidInput.
    let mut store_cyc = TreePackageStore::new(pkg.clone());
    assert!(matches!(
        CommentService::reply_to_comment(&mut store_cyc, "1", "Break cycle", bob),
        Err(ReviewError::CycleDetected(_))
    ));
    assert!(matches!(
        CommentService::set_thread_done(&mut store_cyc, "2", true),
        Err(ReviewError::CycleDetected(_))
    ));
    assert!(matches!(
        CommentService::set_thread_done(&mut store_cyc, "10", true),
        Err(ReviewError::InvalidInput(_))
    ));
    // i64::MAX revision_id in package returns bounded error when allocating a new revision ID.
    let body_id = PartId::new("word/document.xml").unwrap();
    let p0 = store_cyc.body().index().paragraphs()[0];
    assert!(
        TrackedAuthoringEngine::insert_text(&mut store_cyc, &body_id, p0, 0, "X", bob).is_err()
    );
}

#[test]
fn hostile_review_and_comment_packages_never_panic_or_loop() {
    let fonts = bundled_fonts();
    let alice = cfg("Alice", Some("AL"), "2026-11-22T11:20:00Z");
    let bob = cfg("Bob", Some("BB"), "2026-11-22T11:21:00Z");

    let hostile_pkg = build_hostile_review_pkg(Some(MAX_COMMENT_TEXT_BYTES + 512));
    exercise_hostile_package(&hostile_pkg, &fonts, &bob);

    // Non-numeric w:id="abc" alone allows subsequent allocation & resolution cleanly.
    let non_num_doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:ins w:id="abc" w:author="Alice"><w:r><w:t>NonNumeric</w:t></w:r></w:ins></w:p></w:body></w:document>"#
    );
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#
    );
    let non_num_bytes = build_package_bytes(&non_num_doc, &settings_xml, &[], &[]);
    let non_num_pkg = OoxmlPackage::from_bytes(&non_num_bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut non_num_store = TreePackageStore::new(non_num_pkg);
    let body_id = PartId::new("word/document.xml").unwrap();
    let p0 = non_num_store.body().index().paragraphs()[0];
    TrackedAuthoringEngine::insert_text(&mut non_num_store, &body_id, p0, 0, "Pre", &alice)
        .unwrap();
    let inv = RevisionInventory::scan(non_num_store.package()).unwrap();
    assert_eq!(inv.groups.len(), 2);

    // Oversized comment API writes fail closed with ResourceLimitExceeded.
    let huge = "X".repeat(MAX_COMMENT_TEXT_BYTES + 1);
    assert!(matches!(
        CommentService::create_comment(&mut non_num_store, &body_id, p0, 0, 3, &huge, &alice),
        Err(ReviewError::ResourceLimitExceeded(_))
    ));
    let cid =
        CommentService::create_comment(&mut non_num_store, &body_id, p0, 0, 3, "Valid", &alice)
            .unwrap();
    assert!(matches!(
        CommentService::edit_comment(&mut non_num_store, &cid, &huge),
        Err(ReviewError::ResourceLimitExceeded(_))
    ));
    assert!(matches!(
        CommentService::reply_to_comment(&mut non_num_store, &cid, &huge, &bob),
        Err(ReviewError::ResourceLimitExceeded(_))
    ));
}

fn build_body_header_footnote_pkg() -> OoxmlPackage {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t>Body text</w:t><w:footnoteReference w:id="1"/></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:footerReference w:type="default" r:id="rIdFtr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>"#
    );
    let hdr_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header story</w:t></w:r></w:p></w:hdr>"#
    );
    let ftr_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Footer story</w:t></w:r></w:p></w:ftr>"#
    );
    let fn_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t>Footnote story</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let bytes = build_package_bytes(
        &doc_xml,
        &settings_xml,
        &[
            ("word/header1.xml", CONTENT_TYPE_HEADER, hdr_xml.as_bytes()),
            ("word/footer1.xml", CONTENT_TYPE_FOOTER, ftr_xml.as_bytes()),
            (
                "word/footnotes.xml",
                CONTENT_TYPE_FOOTNOTES,
                fn_xml.as_bytes(),
            ),
        ],
        &[
            ("rIdHdr", REL_TYPE_HEADER, "header1.xml"),
            ("rIdFtr", REL_TYPE_FOOTER, "footer1.xml"),
            ("rIdFn", REL_TYPE_FOOTNOTES, "footnotes.xml"),
        ],
    );
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open body+header+footer+footnote pkg")
        .0
}

fn part_has_comment_markers(pkg: &OoxmlPackage, part_id: &PartId, comment_id: &str) -> bool {
    fn walk(elem: &OoxmlElement, comment_id: &str) -> bool {
        if matches!(
            elem.kind,
            NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd | NodeKind::CommentReference
        ) && elem.wml_attr("id") == Some(comment_id)
        {
            return true;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ce| walk(ce, comment_id))
    }
    pkg.part(part_id).is_some_and(|p| walk(&p.root, comment_id))
}

fn verify_comment_delete_undo_redo(
    store: &mut TreePackageStore,
    part_id: &PartId,
    comment_id: &str,
    expected_before_count: usize,
) {
    assert!(part_has_comment_markers(
        store.package(),
        part_id,
        comment_id
    ));
    CommentService::delete_comment_or_thread(store, comment_id).unwrap();
    assert!(!part_has_comment_markers(
        store.package(),
        part_id,
        comment_id
    ));
    let after_del = CommentService::list_threads(store.package(), None).unwrap();
    assert_eq!(after_del.len(), expected_before_count - 1);
    assert!(!after_del.iter().any(|t| t.root.id == comment_id));

    assert!(store.undo().is_some());
    assert!(part_has_comment_markers(
        store.package(),
        part_id,
        comment_id
    ));
    let after_undo = CommentService::list_threads(store.package(), None).unwrap();
    assert_eq!(after_undo.len(), expected_before_count);
    assert!(
        after_undo
            .iter()
            .any(|t| t.root.id == comment_id && t.anchored_part.as_ref() == Some(part_id))
    );

    assert!(store.redo().is_some());
    assert!(!part_has_comment_markers(
        store.package(),
        part_id,
        comment_id
    ));
    assert_eq!(
        CommentService::list_threads(store.package(), None)
            .unwrap()
            .len(),
        expected_before_count - 1
    );

    assert!(store.undo().is_some());
    assert!(part_has_comment_markers(
        store.package(),
        part_id,
        comment_id
    ));
}

#[test]
fn header_footer_and_footnote_revisions_and_comments_round_trip() {
    let body_id = PartId::new("word/document.xml").unwrap();
    let hdr_id = PartId::new("word/header1.xml").unwrap();
    let ftr_id = PartId::new("word/footer1.xml").unwrap();
    let fn_id = PartId::new("word/footnotes.xml").unwrap();
    let alice = cfg("Alice", Some("AL"), "2026-11-22T11:30:00Z");
    let bob = cfg("Bob", Some("BB"), "2026-11-22T11:31:00Z");
    let fonts = bundled_fonts();
    let measurer = bundled_measurer(&fonts);

    let mut store = TreePackageStore::new(build_body_header_footnote_pkg());
    TrackedAuthoringEngine::set_track_revisions(&mut store, true).unwrap();

    let body_p = store.body().index().paragraphs()[0];
    let hdr_p = store
        .story_store(StoryScope::HeaderFooter {
            rel_id: "rIdHdr".to_owned(),
        })
        .unwrap()
        .index()
        .paragraphs()[0];
    let ftr_p = store
        .story_store(StoryScope::HeaderFooter {
            rel_id: "rIdFtr".to_owned(),
        })
        .unwrap()
        .index()
        .paragraphs()[0];
    let fn_p = *store
        .story_store(StoryScope::NotesPart {
            note_kind: rocx_store::NoteKind::Footnote,
        })
        .unwrap()
        .index()
        .paragraphs()
        .last()
        .unwrap();

    TrackedAuthoringEngine::insert_text(&mut store, &body_id, body_p, 4, " edited", &alice)
        .unwrap();
    TrackedAuthoringEngine::insert_text(&mut store, &hdr_id, hdr_p, 6, " rev", &bob).unwrap();
    TrackedAuthoringEngine::insert_text(&mut store, &ftr_id, ftr_p, 6, " rev", &bob).unwrap();
    TrackedAuthoringEngine::insert_text(&mut store, &fn_id, fn_p, 9, " rev", &alice).unwrap();

    let c_body =
        CommentService::create_comment(&mut store, &body_id, body_p, 0, 4, "Body comment", &alice)
            .unwrap();
    let _r_body =
        CommentService::reply_to_comment(&mut store, &c_body, "Body reply", &bob).unwrap();
    let c_hdr =
        CommentService::create_comment(&mut store, &hdr_id, hdr_p, 0, 6, "Header comment", &bob)
            .unwrap();
    let c_ftr =
        CommentService::create_comment(&mut store, &ftr_id, ftr_p, 0, 6, "Footer comment", &alice)
            .unwrap();
    let c_fn =
        CommentService::create_comment(&mut store, &fn_id, fn_p, 0, 8, "Footnote comment", &alice)
            .unwrap();
    let _r_fn =
        CommentService::reply_to_comment(&mut store, &c_fn, "Footnote reply", &bob).unwrap();

    let reopened = assert_d9_round_trip(store.package());
    let inv = RevisionInventory::scan(&reopened).unwrap();
    let rev_parts: BTreeSet<PartId> = inv
        .groups
        .iter()
        .map(|g| g.primary_part_id.clone())
        .collect();
    assert_eq!(inv.groups.len(), 4);
    assert_eq!(
        rev_parts,
        BTreeSet::from([
            body_id.clone(),
            hdr_id.clone(),
            ftr_id.clone(),
            fn_id.clone()
        ])
    );

    let layout = layout_document_full(
        &reopened,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            ..LayoutOptions::default()
        },
    )
    .unwrap();
    let threads = CommentService::list_threads(&reopened, Some(&layout)).unwrap();
    assert_eq!(threads.len(), 4);
    let thread_parts: BTreeSet<Option<PartId>> =
        threads.iter().map(|t| t.anchored_part.clone()).collect();
    assert_eq!(
        thread_parts,
        BTreeSet::from([
            Some(body_id.clone()),
            Some(hdr_id.clone()),
            Some(ftr_id.clone()),
            Some(fn_id.clone()),
        ])
    );
    assert_eq!(threads[0].replies.len(), 1);
    assert_eq!(threads[3].replies.len(), 1);
    assert_eq!(threads[0].anchor_page, Some(0));
    assert!(threads[0].anchor_y_pt.is_some());
    for expected_part in [&body_id, &hdr_id, &ftr_id, &fn_id] {
        let part_thread = threads
            .iter()
            .find(|t| t.anchored_part.as_ref() == Some(expected_part))
            .expect("expected anchored thread for story part");
        assert!(
            part_thread.anchor_page.is_some(),
            "missing anchor_page for `{}`",
            expected_part.as_str()
        );
        assert!(
            part_thread.anchor_y_pt.is_some(),
            "missing anchor_y_pt for `{}`",
            expected_part.as_str()
        );
    }

    // Delete + undo/redo across Body, Header, Footer, and Footnote stories.
    let mut reopen_store = TreePackageStore::new(reopened);
    verify_comment_delete_undo_redo(&mut reopen_store, &fn_id, &c_fn, 4);
    verify_comment_delete_undo_redo(&mut reopen_store, &ftr_id, &c_ftr, 4);
    verify_comment_delete_undo_redo(&mut reopen_store, &hdr_id, &c_hdr, 4);
    verify_comment_delete_undo_redo(&mut reopen_store, &body_id, &c_body, 4);

    // Also verify revision group resolution + undo/redo in Footnote story preserves exact PartId.
    let fn_gid = RevisionInventory::scan(reopen_store.package())
        .unwrap()
        .groups
        .into_iter()
        .find(|g| g.primary_part_id == fn_id)
        .expect("footnote revision group")
        .group_id;
    accept_change_group(&mut reopen_store, fn_gid, &MarkupFilter::default()).unwrap();
    assert!(
        !RevisionInventory::scan(reopen_store.package())
            .unwrap()
            .groups
            .iter()
            .any(|g| g.primary_part_id == fn_id)
    );
    assert!(reopen_store.undo().is_some());
    assert!(
        RevisionInventory::scan(reopen_store.package())
            .unwrap()
            .groups
            .iter()
            .any(|g| g.primary_part_id == fn_id)
    );
    assert!(reopen_store.redo().is_some());
    assert!(
        !RevisionInventory::scan(reopen_store.package())
            .unwrap()
            .groups
            .iter()
            .any(|g| g.primary_part_id == fn_id)
    );
    let _final_reopened = assert_d9_round_trip(reopen_store.package());
}

fn m20_para_xml(text: &str) -> String {
    format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

fn m20_build_body_pkg(body_inner: &str) -> OoxmlPackage {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_inner}<w:sectPr/></w:body></w:document>"#
    );
    build_minimal_doc_pkg(&doc_xml)
}

fn m20_body_texts(pkg: &OoxmlPackage) -> Vec<String> {
    let body_id = PartId::new("word/document.xml").expect("doc part");
    project_part_texts(
        pkg,
        &body_id,
        MarkupViewMode::NoMarkup,
        &MarkupFilter::default(),
    )
}

#[test]
fn m20_three_way_merge_d9_oracle_convergent_dedup_and_conflict_policies() {
    let base = m20_build_body_pkg(&format!(
        "{}{}{}",
        m20_para_xml("Alpha original"),
        m20_para_xml("Middle unchanged"),
        m20_para_xml("Gamma original"),
    ));
    let ours = m20_build_body_pkg(&format!(
        "{}{}{}{}",
        m20_para_xml("Alpha updated by Alice"),
        m20_para_xml("Middle unchanged"),
        m20_para_xml("Gamma original"),
        m20_para_xml("Convergent tail"),
    ));
    let theirs = m20_build_body_pkg(&format!(
        "{}{}{}{}",
        m20_para_xml("Alpha original"),
        m20_para_xml("Middle unchanged"),
        m20_para_xml("Gamma updated by Bob"),
        m20_para_xml("Convergent tail"),
    ));

    let opts = MergeOptions {
        ours_author: AuthorIdentity::new("Alice", Some("AL")).expect("alice"),
        theirs_author: AuthorIdentity::new("Bob", Some("BB")).expect("bob"),
        date_override: Some("2026-11-27T18:00:00Z".to_owned()),
        ..MergeOptions::default()
    };

    // 1. Non-overlapping edits + convergent-edit dedup + D9 round-trip + Accept/Reject oracles
    let non_overlap = merge_packages(&base, &ours, &theirs, &opts).expect("merge non-overlapping");
    assert_eq!(non_overlap.stats.conflict_count, 0);
    let reopened = assert_d9_round_trip(&non_overlap.package);
    let inv = RevisionInventory::scan(&reopened).expect("scan merged inventory");
    assert!(inv.reviewers.contains(&"Alice".to_owned()));
    assert!(inv.reviewers.contains(&"Bob".to_owned()));

    let mut acc_store = TreePackageStore::new(reopened.clone());
    accept_all_filtered(&mut acc_store, &MarkupFilter::default()).expect("accept all");
    assert_eq!(
        m20_body_texts(acc_store.package()),
        vec![
            "Alpha updated by Alice",
            "Middle unchanged",
            "Gamma updated by Bob",
            "Convergent tail",
        ]
    );

    let mut rej_store = TreePackageStore::new(reopened);
    reject_all_filtered(&mut rej_store, &MarkupFilter::default()).expect("reject all");
    assert_eq!(m20_body_texts(rej_store.package()), m20_body_texts(&base));

    // 2. Overlapping conflict across all 3 MergeConflictPolicy variants
    let c_base = m20_build_body_pkg(&m20_para_xml("Clause: standard net30 terms."));
    let c_ours = m20_build_body_pkg(&m20_para_xml("Clause: standard net15 terms."));
    let c_theirs = m20_build_body_pkg(&m20_para_xml("Clause: standard net45 terms."));

    let keep_both = merge_packages(
        &c_base,
        &c_ours,
        &c_theirs,
        &MergeOptions {
            conflict_policy: MergeConflictPolicy::KeepBothAsTracked,
            ..opts.clone()
        },
    )
    .expect("KeepBothAsTracked");
    assert_eq!(keep_both.stats.conflict_count, 1);
    let keep_reopened = assert_d9_round_trip(&keep_both.package);
    let threads = CommentService::list_threads(&keep_reopened, None).expect("conflict comment");
    assert!(
        threads
            .iter()
            .any(|t| t.root.text.contains("Merge conflict between Alice and Bob"))
    );
    let mut keep_rej = TreePackageStore::new(keep_reopened);
    reject_all_filtered(&mut keep_rej, &MarkupFilter::default()).expect("reject keep_both");
    assert_eq!(m20_body_texts(keep_rej.package()), m20_body_texts(&c_base));

    let prefer_ours = merge_packages(
        &c_base,
        &c_ours,
        &c_theirs,
        &MergeOptions {
            conflict_policy: MergeConflictPolicy::PreferOurs,
            ..opts.clone()
        },
    )
    .expect("PreferOurs");
    assert_eq!(prefer_ours.stats.conflict_count, 1);
    let mut ours_acc = TreePackageStore::new(assert_d9_round_trip(&prefer_ours.package));
    accept_all_filtered(&mut ours_acc, &MarkupFilter::default()).expect("accept PreferOurs");
    assert_eq!(
        m20_body_texts(ours_acc.package()),
        vec!["Clause: standard net15 terms."]
    );

    let prefer_theirs = merge_packages(
        &c_base,
        &c_ours,
        &c_theirs,
        &MergeOptions {
            conflict_policy: MergeConflictPolicy::PreferTheirs,
            ..opts
        },
    )
    .expect("PreferTheirs");
    assert_eq!(prefer_theirs.stats.conflict_count, 1);
    let mut theirs_acc = TreePackageStore::new(assert_d9_round_trip(&prefer_theirs.package));
    accept_all_filtered(&mut theirs_acc, &MarkupFilter::default()).expect("accept PreferTheirs");
    assert_eq!(
        m20_body_texts(theirs_acc.package()),
        vec!["Clause: standard net45 terms."]
    );
}

#[test]
fn m20_three_way_merge_multi_story_and_bounded_work_limits() {
    let body_id = PartId::new("word/document.xml").expect("body");
    let hdr_id = PartId::new("word/header1.xml").expect("header");
    let ftr_id = PartId::new("word/footer1.xml").expect("footer");
    let fn_id = PartId::new("word/footnotes.xml").expect("footnotes");

    let base = build_body_header_footnote_pkg();
    let mut ours_store = TreePackageStore::new(base.clone());
    let mut theirs_store = TreePackageStore::new(base.clone());

    let ours_body_p = ours_store.body().index().paragraphs()[0];
    ours_store
        .transact_story(
            StoryScope::Body,
            &[TreeDocOp::InsertText {
                paragraph_id: ours_body_p,
                offset: 4,
                text: " ours".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("ours body edit");
    let ours_hdr_p = ours_store
        .story_store(StoryScope::HeaderFooter {
            rel_id: "rIdHdr".to_owned(),
        })
        .expect("hdr")
        .index()
        .paragraphs()[0];
    ours_store
        .transact_story(
            StoryScope::HeaderFooter {
                rel_id: "rIdHdr".to_owned(),
            },
            &[TreeDocOp::InsertText {
                paragraph_id: ours_hdr_p,
                offset: 6,
                text: " AliceHdr".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("ours hdr edit");

    let theirs_ftr_p = theirs_store
        .story_store(StoryScope::HeaderFooter {
            rel_id: "rIdFtr".to_owned(),
        })
        .expect("ftr")
        .index()
        .paragraphs()[0];
    theirs_store
        .transact_story(
            StoryScope::HeaderFooter {
                rel_id: "rIdFtr".to_owned(),
            },
            &[TreeDocOp::InsertText {
                paragraph_id: theirs_ftr_p,
                offset: 6,
                text: " BobFtr".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("theirs ftr edit");
    let theirs_fn_p = *theirs_store
        .story_store(StoryScope::NotesPart {
            note_kind: rocx_store::NoteKind::Footnote,
        })
        .expect("fn")
        .index()
        .paragraphs()
        .last()
        .expect("fn para");
    theirs_store
        .transact_story(
            StoryScope::NotesPart {
                note_kind: rocx_store::NoteKind::Footnote,
            },
            &[TreeDocOp::InsertText {
                paragraph_id: theirs_fn_p,
                offset: 9,
                text: " BobFn".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("theirs fn edit");

    let alice = cfg("Alice", Some("AL"), "2026-11-27T18:05:00Z");
    let bob = cfg("Bob", Some("BB"), "2026-11-27T18:06:00Z");
    CommentService::create_comment(
        &mut ours_store,
        &body_id,
        ours_body_p,
        0,
        4,
        "Alice note",
        &alice,
    )
    .expect("alice comment");
    let theirs_body_p = theirs_store.body().index().paragraphs()[0];
    CommentService::create_comment(
        &mut theirs_store,
        &body_id,
        theirs_body_p,
        0,
        4,
        "Bob note",
        &bob,
    )
    .expect("bob comment");

    let opts = MergeOptions {
        ours_author: alice.author,
        theirs_author: bob.author,
        date_override: Some("2026-11-27T18:07:00Z".to_owned()),
        ..MergeOptions::default()
    };
    let merged = merge_packages(&base, ours_store.package(), theirs_store.package(), &opts)
        .expect("multi-story 3-way merge");
    let reopened = assert_d9_round_trip(&merged.package);
    let inv = RevisionInventory::scan(&reopened).expect("scan multi-story");
    let rev_parts: BTreeSet<PartId> = inv
        .groups
        .iter()
        .map(|g| g.primary_part_id.clone())
        .collect();
    assert!(rev_parts.contains(&body_id));
    assert!(rev_parts.contains(&hdr_id));
    assert!(rev_parts.contains(&ftr_id));
    assert!(rev_parts.contains(&fn_id));

    let threads = CommentService::list_threads(&reopened, None).expect("merged threads");
    assert_eq!(threads.len(), 2);

    // Bounded-work test 1: exceeding MAX_COMPARE_BLOCKS triggers whole-block fallback cleanly (PreferOurs)
    let mut big_ours_xml = String::new();
    for idx in 0..=MAX_COMPARE_BLOCKS {
        big_ours_xml.push_str(&m20_para_xml(&format!("O{idx}")));
    }
    let big_base = m20_build_body_pkg(&m20_para_xml("Base only"));
    let big_ours = m20_build_body_pkg(&big_ours_xml);
    let big_theirs = m20_build_body_pkg(&m20_para_xml("Theirs only"));
    let big_out = merge_packages(
        &big_base,
        &big_ours,
        &big_theirs,
        &MergeOptions {
            conflict_policy: MergeConflictPolicy::PreferOurs,
            ..opts.clone()
        },
    )
    .expect("MAX_COMPARE_BLOCKS PreferOurs fallback must succeed deterministically");
    assert!(big_out.stats.conflict_count >= 1);
    validate_package_invariants(&big_out.package).expect("valid bounded fallback");
    let mut big_acc = TreePackageStore::new(big_out.package);
    accept_all_filtered(&mut big_acc, &MarkupFilter::default()).expect("accept fallback");
    let big_texts = m20_body_texts(big_acc.package());
    assert_eq!(big_texts.len(), MAX_COMPARE_BLOCKS + 1);
    assert_eq!(big_texts.first().map(String::as_str), Some("O0"));

    // Bounded-work test 2: isolate MAX_REVISIONS_PER_DOCUMENT (< MAX_COMPARE_BLOCKS & < MAX_REVIEW_SCAN_NODES)
    let mut rev_xml = String::new();
    let para_count = 100usize;
    let revs_per_para = (MAX_REVISIONS_PER_DOCUMENT / para_count) + 2; // 100 * 502 = 50_200 > 50_000
    let mut rev_id = 1usize;
    for _ in 0..para_count {
        rev_xml.push_str("<w:p>");
        for _ in 0..revs_per_para {
            rev_xml.push_str(&format!(
                r#"<w:ins w:id="{rev_id}" w:author="Alice" w:date="2026-11-27T00:00:00Z"/>"#,
            ));
            rev_id += 1;
        }
        rev_xml.push_str("</w:p>");
    }
    let rev_pkg = m20_build_body_pkg(&rev_xml);
    let rev_res = merge_packages(&base, &rev_pkg, theirs_store.package(), &opts);
    assert!(
        matches!(rev_res, Err(ReviewError::ResourceLimitExceeded(_))),
        "expected strict ResourceLimitExceeded for > MAX_REVISIONS_PER_DOCUMENT, got {rev_res:?}"
    );
}
