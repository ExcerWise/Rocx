use rocx_contracts::{AuthorIdentity, MarkupFilter, MergeConflictPolicy, ResourceLimits};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlPackage,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, TreePackageStore,
    WML_NS, project_final_paragraph_text, read_tracking_settings, validate_package_invariants,
    write_zip_deterministic,
};

use super::{MergeOptions, merge_packages};
use crate::comments::CommentService;
use crate::error::ReviewError;
use crate::inventory::RevisionInventory;
use crate::limits::MAX_COMPARE_BLOCKS;
use crate::resolve::{accept_all_filtered, reject_all_filtered};

fn build_doc_pkg(body_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>"#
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
    ])
    .expect("build test zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open test pkg")
        .0
}

fn collect_paragraphs<'a>(elem: &'a OoxmlElement, out: &mut Vec<&'a OoxmlElement>) {
    if elem.kind == NodeKind::Paragraph {
        out.push(elem);
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_paragraphs(ce, out);
        }
    }
}

fn body_texts(pkg: &OoxmlPackage) -> Vec<String> {
    let mut paras = Vec::new();
    collect_paragraphs(&pkg.main_part().root, &mut paras);
    paras
        .into_iter()
        .map(project_final_paragraph_text)
        .collect()
}

fn para_xml(text: &str) -> String {
    format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

#[test]
fn merge_three_way_non_overlapping_and_convergent_edits_preserve_d9_oracles() {
    let base = build_doc_pkg(&format!(
        "{}{}{}",
        para_xml("Alpha"),
        para_xml("Beta"),
        para_xml("Gamma")
    ));
    let ours = build_doc_pkg(&format!(
        "{}{}{}{}",
        para_xml("Alpha One"),
        para_xml("Beta"),
        para_xml("Gamma"),
        para_xml("Shared Tail")
    ));
    let theirs = build_doc_pkg(&format!(
        "{}{}{}{}",
        para_xml("Alpha"),
        para_xml("Beta"),
        para_xml("Gamma Two"),
        para_xml("Shared Tail")
    ));

    let opts = MergeOptions {
        ours_author: AuthorIdentity::new("Alice", None).expect("valid ours"),
        theirs_author: AuthorIdentity::new("Bob", None).expect("valid theirs"),
        date_override: Some("2026-11-27T12:00:00Z".to_owned()),
        ..MergeOptions::default()
    };
    let outcome = merge_packages(&base, &ours, &theirs, &opts).expect("3-way merge succeeds");
    assert_eq!(outcome.stats.conflict_count, 0);
    assert!(read_tracking_settings(&outcome.package).track_revisions);
    validate_package_invariants(&outcome.package).expect("valid merged invariants");

    let inv = RevisionInventory::scan(&outcome.package).expect("scan merged revisions");
    assert!(
        inv.reviewers.contains(&"Alice".to_owned()),
        "missing Alice attribution: {:?}",
        inv.reviewers
    );
    assert!(
        inv.reviewers.contains(&"Bob".to_owned()),
        "missing Bob attribution: {:?}",
        inv.reviewers
    );

    let mut acc_store = TreePackageStore::new(outcome.package.clone());
    accept_all_filtered(&mut acc_store, &MarkupFilter::default()).expect("accept all");
    assert_eq!(
        body_texts(acc_store.package()),
        vec!["Alpha One", "Beta", "Gamma Two", "Shared Tail"]
    );

    let mut rej_store = TreePackageStore::new(outcome.package);
    reject_all_filtered(&mut rej_store, &MarkupFilter::default()).expect("reject all");
    assert_eq!(body_texts(rej_store.package()), body_texts(&base));
}

#[test]
fn merge_three_way_conflicts_honor_all_three_policies_and_bounds() {
    let base = build_doc_pkg(&para_xml("The quick brown fox."));
    let ours = build_doc_pkg(&para_xml("The quick red fox."));
    let theirs = build_doc_pkg(&para_xml("The quick blue fox."));

    let base_opts = MergeOptions {
        ours_author: AuthorIdentity::new("Alice", None).expect("valid ours"),
        theirs_author: AuthorIdentity::new("Bob", None).expect("valid theirs"),
        date_override: Some("2026-11-27T12:00:00Z".to_owned()),
        ..MergeOptions::default()
    };

    // 1) KeepBothAsTracked
    let keep_out = merge_packages(
        &base,
        &ours,
        &theirs,
        &MergeOptions {
            conflict_policy: MergeConflictPolicy::KeepBothAsTracked,
            ..base_opts.clone()
        },
    )
    .expect("KeepBothAsTracked succeeds");
    assert_eq!(keep_out.stats.conflict_count, 1);
    validate_package_invariants(&keep_out.package).expect("valid KeepBoth invariants");
    let keep_inv = RevisionInventory::scan(&keep_out.package).expect("scan KeepBoth");
    assert!(keep_inv.reviewers.contains(&"Alice".to_owned()));
    assert!(keep_inv.reviewers.contains(&"Bob".to_owned()));
    let threads = CommentService::list_threads(&keep_out.package, None).expect("list comments");
    assert!(
        threads
            .iter()
            .any(|t| t.root.text.contains("Merge conflict between Alice and Bob")),
        "expected conflict annotation comment, got {threads:?}"
    );
    let mut keep_rej = TreePackageStore::new(keep_out.package);
    reject_all_filtered(&mut keep_rej, &MarkupFilter::default()).expect("reject KeepBoth");
    assert_eq!(body_texts(keep_rej.package()), body_texts(&base));

    // 2) PreferOurs
    let ours_out = merge_packages(
        &base,
        &ours,
        &theirs,
        &MergeOptions {
            conflict_policy: MergeConflictPolicy::PreferOurs,
            ..base_opts.clone()
        },
    )
    .expect("PreferOurs succeeds");
    assert_eq!(ours_out.stats.conflict_count, 1);
    validate_package_invariants(&ours_out.package).expect("valid PreferOurs invariants");
    let mut ours_acc = TreePackageStore::new(ours_out.package);
    accept_all_filtered(&mut ours_acc, &MarkupFilter::default()).expect("accept PreferOurs");
    assert_eq!(body_texts(ours_acc.package()), vec!["The quick red fox."]);

    // 3) PreferTheirs
    let theirs_out = merge_packages(
        &base,
        &ours,
        &theirs,
        &MergeOptions {
            conflict_policy: MergeConflictPolicy::PreferTheirs,
            ..base_opts.clone()
        },
    )
    .expect("PreferTheirs succeeds");
    assert_eq!(theirs_out.stats.conflict_count, 1);
    validate_package_invariants(&theirs_out.package).expect("valid PreferTheirs invariants");
    let mut theirs_acc = TreePackageStore::new(theirs_out.package);
    accept_all_filtered(&mut theirs_acc, &MarkupFilter::default()).expect("accept PreferTheirs");
    assert_eq!(
        body_texts(theirs_acc.package()),
        vec!["The quick blue fox."]
    );

    // 4) Bounds: exceeding MAX_COMPARE_BLOCKS falls back or errors cleanly without panic
    let huge_count = MAX_COMPARE_BLOCKS + 2;
    let mut huge_base_xml = String::new();
    let mut huge_ours_xml = String::new();
    let mut huge_theirs_xml = String::new();
    for idx in 0..huge_count {
        huge_base_xml.push_str(&para_xml(&format!("B{idx}")));
        huge_ours_xml.push_str(&para_xml(&format!("O{idx}")));
        huge_theirs_xml.push_str(&para_xml(&format!("T{idx}")));
    }
    let huge_base = build_doc_pkg(&huge_base_xml);
    let huge_ours = build_doc_pkg(&huge_ours_xml);
    let huge_theirs = build_doc_pkg(&huge_theirs_xml);
    let bounded = merge_packages(&huge_base, &huge_ours, &huge_theirs, &base_opts);
    match bounded {
        Ok(out) => validate_package_invariants(&out.package).expect("valid bounded fallback"),
        Err(ReviewError::ResourceLimitExceeded(_)) => {}
        Err(other) => panic!("unexpected error on MAX_COMPARE_BLOCKS: {other:?}"),
    }
}

#[derive(Default)]
struct RichPkgSpec<'a> {
    body_xml: &'a str,
    settings_xml: &'a str,
    header_xml: Option<&'a str>,
    footer_xml: Option<&'a str>,
    footnotes_xml: Option<&'a str>,
    endnotes_xml: Option<&'a str>,
    styles_extra: &'a str,
    numbering_xml: Option<&'a str>,
    doc_rels_extra: &'a str,
    extra_raw_parts: &'a [(&'a str, &'a str, &'a [u8])],
}

fn build_rich_pkg(spec: &RichPkgSpec<'_>) -> OoxmlPackage {
    use rocx_store::{
        CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER,
        CONTENT_TYPE_NUMBERING, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES,
        REL_TYPE_HEADER, REL_TYPE_NUMBERING,
    };
    let mut ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    let mut doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    doc_rels.push_str(spec.doc_rels_extra);
    let mut extra_entries: Vec<(String, Vec<u8>)> = Vec::new();
    for (path, mime, bytes) in spec.extra_raw_parts {
        let trimmed = path.trim_start_matches('/');
        ct.push_str(&format!(
            r#"<Override PartName="/{trimmed}" ContentType="{mime}"/>"#
        ));
        extra_entries.push((trimmed.to_owned(), bytes.to_vec()));
    }
    let mut sect_refs = String::new();
    if let Some(hdr) = spec.header_xml {
        ct.push_str(&format!(
            r#"<Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rIdHdr1" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>"#
        ));
        sect_refs.push_str(r#"<w:headerReference w:type="default" r:id="rIdHdr1"/>"#);
        extra_entries.push(("word/header1.xml".to_owned(), hdr.as_bytes().to_vec()));
    }
    if let Some(ftr) = spec.footer_xml {
        ct.push_str(&format!(
            r#"<Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rIdFtr1" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>"#
        ));
        sect_refs.push_str(r#"<w:footerReference w:type="default" r:id="rIdFtr1"/>"#);
        extra_entries.push(("word/footer1.xml".to_owned(), ftr.as_bytes().to_vec()));
    }
    if let Some(fn_xml) = spec.footnotes_xml {
        ct.push_str(&format!(
            r#"<Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
        ));
        extra_entries.push(("word/footnotes.xml".to_owned(), fn_xml.as_bytes().to_vec()));
    }
    if let Some(en_xml) = spec.endnotes_xml {
        ct.push_str(&format!(
            r#"<Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rIdEn" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>"#
        ));
        extra_entries.push(("word/endnotes.xml".to_owned(), en_xml.as_bytes().to_vec()));
    }
    if let Some(num_xml) = spec.numbering_xml {
        ct.push_str(&format!(
            r#"<Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#
        ));
        extra_entries.push(("word/numbering.xml".to_owned(), num_xml.as_bytes().to_vec()));
    }
    ct.push_str("</Types>");
    doc_rels.push_str("</Relationships>");
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{}<w:sectPr>{sect_refs}<w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#,
        spec.body_xml
    );
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>{}</w:styles>"#,
        spec.styles_extra
    );
    let settings = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}">{}</w:settings>"#,
        spec.settings_xml
    );
    let mut owned: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.into_bytes()),
        ("word/styles.xml".to_owned(), styles.into_bytes()),
        ("word/settings.xml".to_owned(), settings.into_bytes()),
    ];
    owned.extend(extra_entries);
    let entries: Vec<(String, &[u8])> = owned
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let bytes = write_zip_deterministic(&entries).expect("build rich zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open rich pkg")
        .0
}

fn part_texts(pkg: &OoxmlPackage, part_path: &str) -> Vec<String> {
    let pid = rocx_contracts::PartId::new(part_path).expect("part id");
    let part = pkg.part(&pid).expect("part present");
    let mut paras = Vec::new();
    collect_paragraphs(&part.root, &mut paras);
    paras
        .into_iter()
        .map(project_final_paragraph_text)
        .collect()
}

fn merge_opts(policy: MergeConflictPolicy) -> MergeOptions {
    MergeOptions {
        conflict_policy: policy,
        ours_author: AuthorIdentity::new("Alice", None).expect("ours"),
        theirs_author: AuthorIdentity::new("Bob", None).expect("theirs"),
        date_override: Some("2026-11-27T12:00:00Z".to_owned()),
        ..MergeOptions::default()
    }
}

#[test]
fn merge_handles_block_deletions_insertions_and_delete_vs_modify_conflicts() {
    let base = build_doc_pkg(&format!(
        "{}{}{}{}{}",
        para_xml("Keep"),
        para_xml("Sep"),
        para_xml("BothDelete"),
        para_xml("ConflictTarget"),
        para_xml("Tail")
    ));
    let ours = build_doc_pkg(&format!(
        "{}{}{}{}{}",
        para_xml("Keep"),
        para_xml("OursInsert"),
        para_xml("Sep"),
        para_xml("Tail"),
        para_xml("ExtraOurs")
    ));
    let theirs = build_doc_pkg(&format!(
        "{}{}{}{}{}",
        para_xml("Keep"),
        para_xml("TheirsInsert"),
        para_xml("Sep"),
        para_xml("ConflictTarget Edited"),
        para_xml("Tail")
    ));

    let keep_out = merge_packages(
        &base,
        &ours,
        &theirs,
        &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
    )
    .expect("keep both block conflicts");
    // 1 gap insert conflict + 1 delete-vs-modify conflict
    assert_eq!(keep_out.stats.conflict_count, 2);
    assert!(keep_out.stats.ours_deleted_blocks >= 2);
    assert!(keep_out.stats.ours_inserted_blocks >= 2);
    assert!(keep_out.stats.theirs_inserted_blocks >= 2);
    validate_package_invariants(&keep_out.package).expect("valid invariants");

    let mut rej = TreePackageStore::new(keep_out.package);
    reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
    assert_eq!(body_texts(rej.package()), body_texts(&base));

    let pref_ours = merge_packages(
        &base,
        &ours,
        &theirs,
        &merge_opts(MergeConflictPolicy::PreferOurs),
    )
    .expect("prefer ours");
    assert_eq!(pref_ours.stats.conflict_count, 2);
    let mut acc_o = TreePackageStore::new(pref_ours.package);
    accept_all_filtered(&mut acc_o, &MarkupFilter::default()).expect("accept ours");
    assert_eq!(body_texts(acc_o.package()), body_texts(&ours));

    let pref_theirs = merge_packages(
        &base,
        &ours,
        &theirs,
        &merge_opts(MergeConflictPolicy::PreferTheirs),
    )
    .expect("prefer theirs");
    assert_eq!(pref_theirs.stats.conflict_count, 2);
    let mut acc_t = TreePackageStore::new(pref_theirs.package);
    accept_all_filtered(&mut acc_t, &MarkupFilter::default()).expect("accept theirs");
    assert_eq!(
        body_texts(acc_t.package()),
        vec![
            "Keep",
            "TheirsInsert",
            "Sep",
            "ConflictTarget Edited",
            "Tail",
            "ExtraOurs"
        ]
    );
}

fn collect_prop_change_authors(el: &rocx_store::OoxmlElement, local: &str, out: &mut Vec<String>) {
    if el.is_wml(local)
        && let Some(author) = el.wml_attr("author")
    {
        out.push(author.to_owned());
    }
    for child in &el.children {
        if let Some(ce) = child.as_element() {
            collect_prop_change_authors(ce, local, out);
        }
    }
}

#[test]
fn merge_handles_formatting_disjoint_merge_conflicts_and_disabled_flag() {
    let base = build_doc_pkg(
        r#"<w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:rPr><w:sz w:val="22"/></w:rPr><w:t>Hello</w:t></w:r></w:p>"#,
    );
    // Disjoint: ours adds bold + spacing, theirs adds italic
    let ours_disjoint = build_doc_pkg(
        r#"<w:p><w:pPr><w:jc w:val="left"/><w:spacing w:after="120"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="22"/></w:rPr><w:t>Hello</w:t></w:r></w:p>"#,
    );
    let theirs_disjoint = build_doc_pkg(
        r#"<w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:rPr><w:i/><w:sz w:val="22"/></w:rPr><w:t>Hello</w:t></w:r></w:p>"#,
    );

    let dis_out = merge_packages(
        &base,
        &ours_disjoint,
        &theirs_disjoint,
        &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
    )
    .expect("disjoint formatting");
    assert_eq!(dis_out.stats.conflict_count, 0);
    let mut ppr_authors = Vec::new();
    collect_prop_change_authors(
        &dis_out.package.main_part().root,
        "pPrChange",
        &mut ppr_authors,
    );
    assert_eq!(ppr_authors, vec!["Alice".to_owned()]);
    let mut rpr_authors = Vec::new();
    collect_prop_change_authors(
        &dis_out.package.main_part().root,
        "rPrChange",
        &mut rpr_authors,
    );
    assert_eq!(rpr_authors, vec!["Alice & Bob".to_owned()]);
    let p_xml = format!("{:?}", dis_out.package.main_part().root);
    assert!(p_xml.contains("\"b\"") && p_xml.contains("\"i\""));

    // Theirs-only formatting change preserves Theirs attribution cleanly.
    let theirs_only_out = merge_packages(
        &base,
        &base,
        &theirs_disjoint,
        &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
    )
    .expect("theirs only fmt");
    let mut theirs_rpr_authors = Vec::new();
    collect_prop_change_authors(
        &theirs_only_out.package.main_part().root,
        "rPrChange",
        &mut theirs_rpr_authors,
    );
    assert_eq!(theirs_rpr_authors, vec!["Bob".to_owned()]);

    // Overlapping formatting conflict: sz=28 vs sz=36, jc=center vs jc=right
    let ours_conf = build_doc_pkg(
        r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:sz w:val="28"/></w:rPr><w:t>Hello</w:t></w:r></w:p>"#,
    );
    let theirs_conf = build_doc_pkg(
        r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:rPr><w:sz w:val="36"/></w:rPr><w:t>Hello</w:t></w:r></w:p>"#,
    );

    let fmt_keep = merge_packages(
        &base,
        &ours_conf,
        &theirs_conf,
        &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
    )
    .expect("fmt conflict keep");
    assert_eq!(fmt_keep.stats.conflict_count, 2);
    let mut keep_ppr_authors = Vec::new();
    collect_prop_change_authors(
        &fmt_keep.package.main_part().root,
        "pPrChange",
        &mut keep_ppr_authors,
    );
    assert_eq!(keep_ppr_authors, vec!["Alice & Bob".to_owned()]);
    let mut keep_rpr_authors = Vec::new();
    collect_prop_change_authors(
        &fmt_keep.package.main_part().root,
        "rPrChange",
        &mut keep_rpr_authors,
    );
    assert_eq!(keep_rpr_authors, vec!["Alice & Bob".to_owned()]);
    let comments = CommentService::list_threads(&fmt_keep.package, None).expect("comments");
    assert!(!comments.is_empty());
    assert!(
        comments
            .iter()
            .any(|c| c.root.text.contains("Alice") && c.root.text.contains("Bob")),
        "conflict comment must mention both reviewers"
    );

    let fmt_ours = merge_packages(
        &base,
        &ours_conf,
        &theirs_conf,
        &merge_opts(MergeConflictPolicy::PreferOurs),
    )
    .expect("fmt conflict ours");
    let mut ours_rpr_authors = Vec::new();
    collect_prop_change_authors(
        &fmt_ours.package.main_part().root,
        "rPrChange",
        &mut ours_rpr_authors,
    );
    assert_eq!(ours_rpr_authors, vec!["Alice".to_owned()]);

    let fmt_theirs = merge_packages(
        &base,
        &ours_conf,
        &theirs_conf,
        &merge_opts(MergeConflictPolicy::PreferTheirs),
    )
    .expect("fmt conflict theirs");
    assert_eq!(fmt_theirs.stats.conflict_count, 2);
    let mut conf_theirs_authors = Vec::new();
    collect_prop_change_authors(
        &fmt_theirs.package.main_part().root,
        "rPrChange",
        &mut conf_theirs_authors,
    );
    assert_eq!(conf_theirs_authors, vec!["Bob".to_owned()]);
    let theirs_dbg = format!("{:?}", fmt_theirs.package.main_part().root);
    assert!(theirs_dbg.contains("\"right\""));
    assert!(theirs_dbg.contains("\"36\""));

    let no_fmt = merge_packages(
        &base,
        &ours_conf,
        &theirs_conf,
        &MergeOptions {
            compare_formatting: false,
            ..merge_opts(MergeConflictPolicy::KeepBothAsTracked)
        },
    )
    .expect("compare_formatting false");
    assert_eq!(no_fmt.stats.conflict_count, 0);
    assert!(
        RevisionInventory::scan(&no_fmt.package)
            .expect("scan")
            .groups
            .is_empty()
    );
}

#[test]
fn merge_handles_tables_headers_footers_notes_styles_numbering_and_media() {
    let base_tbl = r#"<w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
    let ours_tbl = r#"<w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>A1-Ours</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>A3-Ours</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B3-Ours</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
    let theirs_tbl = r#"<w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1-Theirs</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;

    let num_ours = format!(
        r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
    );
    let num_theirs = format!(
        r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="upperRoman"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
    );

    let base = build_rich_pkg(&RichPkgSpec {
        body_xml: &format!(
            "{base_tbl}<w:p><w:r><w:t>Ref</w:t><w:footnoteReference w:id=\"1\"/></w:r></w:p>"
        ),
        header_xml: Some(&format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr Base</w:t></w:r></w:p></w:hdr>"#
        )),
        footer_xml: Some(&format!(
            r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Ftr Base</w:t></w:r></w:p></w:ftr>"#
        )),
        footnotes_xml: Some(&format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"/><w:footnote w:id="1"><w:p><w:r><w:t>Note Base</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        )),
        ..Default::default()
    });

    let ours = build_rich_pkg(&RichPkgSpec {
        body_xml: &format!(
            r#"{ours_tbl}<w:p><w:pPr><w:pStyle w:val="OursStyle"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Ref</w:t><w:footnoteReference w:id="1"/></w:r></w:p><w:p><w:r><w:drawing><w:blip r:embed="rIdImg"/></w:drawing></w:r></w:p>"#
        ),
        header_xml: Some(&format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr Ours</w:t></w:r></w:p></w:hdr>"#
        )),
        footer_xml: Some(&format!(
            r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Ftr Base</w:t></w:r></w:p></w:ftr>"#
        )),
        footnotes_xml: Some(&format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"/><w:footnote w:id="1"><w:p><w:r><w:t>Note Ours</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        )),
        styles_extra: r#"<w:style w:type="paragraph" w:styleId="OursStyle"><w:name w:val="OursStyle"/></w:style>"#,
        numbering_xml: Some(&num_ours),
        doc_rels_extra: r#"<Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>"#,
        extra_raw_parts: &[("word/media/image1.png", "image/png", b"OURS_PNG")],
        ..Default::default()
    });

    let theirs = build_rich_pkg(&RichPkgSpec {
        body_xml: &format!(
            r#"{theirs_tbl}<w:p><w:r><w:t>Ref</w:t><w:footnoteReference w:id="1"/><w:footnoteReference w:id="2"/></w:r></w:p><w:p><w:pPr><w:pStyle w:val="TheirsStyle"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:drawing><w:blip r:embed="rIdImg"/></w:drawing></w:r></w:p>"#
        ),
        header_xml: Some(&format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr Base</w:t></w:r></w:p></w:hdr>"#
        )),
        footer_xml: Some(&format!(
            r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Ftr Theirs</w:t></w:r></w:p></w:ftr>"#
        )),
        footnotes_xml: Some(&format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"/><w:footnote w:id="1"><w:p><w:r><w:t>Note Base</w:t></w:r></w:p></w:footnote><w:footnote w:id="2"><w:p><w:r><w:t>Note New Theirs</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        )),
        styles_extra: r#"<w:style w:type="paragraph" w:styleId="TheirsStyle"><w:name w:val="TheirsStyle"/></w:style>"#,
        numbering_xml: Some(&num_theirs),
        doc_rels_extra: r#"<Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>"#,
        extra_raw_parts: &[("word/media/image1.png", "image/png", b"THEIRS_PNG")],
        ..Default::default()
    });

    let out = merge_packages(
        &base,
        &ours,
        &theirs,
        &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
    )
    .expect("rich 3-way merge succeeds");
    validate_package_invariants(&out.package).expect("rich invariants");
    assert!(out.stats.modified_tables >= 1);

    // Both colliding media files exist without overwriting one another
    assert!(
        out.package
            .raw_part(&rocx_contracts::PartId::new("word/media/image1.png").expect("p1"))
            .is_some()
    );
    assert!(
        out.package
            .raw_part(&rocx_contracts::PartId::new("word/media/cmp_1_image1.png").expect("p2"))
            .is_some()
    );

    let mut acc = TreePackageStore::new(out.package.clone());
    accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept rich");
    let doc_t = body_texts(acc.package());
    assert!(doc_t.contains(&"A1-Ours".to_owned()));
    assert!(doc_t.contains(&"B1-Theirs".to_owned()));
    assert!(doc_t.contains(&"A3-Ours".to_owned()));
    assert_eq!(
        part_texts(acc.package(), "word/header1.xml"),
        vec!["Hdr Ours"]
    );
    assert_eq!(
        part_texts(acc.package(), "word/footer1.xml"),
        vec!["Ftr Theirs"]
    );
    let fn_t = part_texts(acc.package(), "word/footnotes.xml");
    assert!(fn_t.contains(&"Note Ours".to_owned()));
    assert!(fn_t.contains(&"Note New Theirs".to_owned()));

    let mut rej = TreePackageStore::new(out.package);
    reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject rich");
    assert_eq!(body_texts(rej.package()), body_texts(&base));
    assert_eq!(
        part_texts(rej.package(), "word/header1.xml"),
        vec!["Hdr Base"]
    );
    assert_eq!(
        part_texts(rej.package(), "word/footer1.xml"),
        vec!["Ftr Base"]
    );
}

#[test]
fn merge_deduplicates_comments_merges_replies_and_respects_merge_comments_flag() {
    let body_id = rocx_contracts::PartId::new("word/document.xml").expect("doc id");
    let base_pkg = build_doc_pkg(&format!("{}{}", para_xml("Alpha"), para_xml("Beta")));
    let mut base_store = TreePackageStore::new(base_pkg);
    let base_p0 = base_store.body().index().paragraphs()[0];
    let alice_cfg = crate::authoring::TrackedAuthoringConfig {
        author: AuthorIdentity::new("Alice", None).expect("alice"),
        date_override: Some("2026-11-27T10:00:00Z".to_owned()),
    };
    let bob_cfg = crate::authoring::TrackedAuthoringConfig {
        author: AuthorIdentity::new("Bob", None).expect("bob"),
        date_override: Some("2026-11-27T11:00:00Z".to_owned()),
    };
    let c0 = CommentService::create_comment(
        &mut base_store,
        &body_id,
        base_p0,
        0,
        5,
        "Base note",
        &alice_cfg,
    )
    .expect("base comment");
    let base = base_store.package().clone();

    // Ours replies to c0, adds duplicate comment on Beta, and adds Ours-only comment on Alpha
    let mut ours_store = TreePackageStore::new(base.clone());
    let o_p0 = ours_store.body().index().paragraphs()[0];
    let o_p1 = ours_store.body().index().paragraphs()[1];
    CommentService::reply_to_comment(&mut ours_store, &c0, "Reply Alice", &alice_cfg)
        .expect("o reply");
    CommentService::create_comment(
        &mut ours_store,
        &body_id,
        o_p1,
        0,
        4,
        "Shared note",
        &alice_cfg,
    )
    .expect("o shared");
    CommentService::create_comment(
        &mut ours_store,
        &body_id,
        o_p0,
        0,
        5,
        "Alice only",
        &alice_cfg,
    )
    .expect("o only");
    let ours = ours_store.package().clone();

    // Theirs replies to c0, marks done, adds identical duplicate "Shared note" on Beta, and adds Theirs-only comment
    let mut theirs_store = TreePackageStore::new(base.clone());
    let t_p1 = theirs_store.body().index().paragraphs()[1];
    CommentService::reply_to_comment(&mut theirs_store, &c0, "Reply Bob", &bob_cfg)
        .expect("t reply");
    CommentService::set_thread_done(&mut theirs_store, &c0, true).expect("t done");
    CommentService::create_comment(
        &mut theirs_store,
        &body_id,
        t_p1,
        0,
        4,
        "Shared note",
        &alice_cfg,
    )
    .expect("t shared");
    CommentService::create_comment(
        &mut theirs_store,
        &body_id,
        t_p1,
        0,
        4,
        "Bob only",
        &bob_cfg,
    )
    .expect("t only");
    let theirs = theirs_store.package().clone();

    let out = merge_packages(
        &base,
        &ours,
        &theirs,
        &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
    )
    .expect("merge comments");
    validate_package_invariants(&out.package).expect("valid comments invariants");
    // 2 replies added to base thread + 1 deduplicated "Shared note" + 1 "Alice only" + 1 "Bob only" = 5
    assert_eq!(out.stats.merged_comments, 5);
    let threads = CommentService::list_threads(&out.package, None).expect("list merged");
    assert_eq!(threads.len(), 4);
    let base_thread = threads
        .iter()
        .find(|t| t.root.text == "Base note")
        .expect("base thread");
    assert!(base_thread.done);
    assert_eq!(base_thread.replies.len(), 2);
    assert_eq!(
        threads
            .iter()
            .filter(|t| t.root.text == "Shared note")
            .count(),
        1,
        "duplicate comment must be deduplicated"
    );

    let no_comments = merge_packages(
        &base,
        &ours,
        &theirs,
        &MergeOptions {
            merge_comments: false,
            ..merge_opts(MergeConflictPolicy::KeepBothAsTracked)
        },
    )
    .expect("merge_comments false");
    assert_eq!(no_comments.stats.merged_comments, 0);
    let nc_threads =
        CommentService::list_threads(&no_comments.package, None).expect("list base only");
    assert_eq!(nc_threads.len(), 1);
    assert_eq!(nc_threads[0].root.text, "Base note");
}

#[test]
fn merge_flattens_dirty_tracked_inputs_and_validates_options_and_token_caps() {
    let base = build_rich_pkg(&RichPkgSpec {
        body_xml: r#"<w:p><w:r><w:t xml:space="preserve">One </w:t></w:r><w:ins w:id="1" w:author="Old"><w:r><w:t>Two</w:t></w:r></w:ins></w:p>"#,
        settings_xml: r#"<w:trackRevisions/><w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
        ..Default::default()
    });
    let ours = build_doc_pkg(&para_xml("One Two Three"));
    let theirs = build_doc_pkg(&para_xml("Zero One Two"));

    let out = merge_packages(
        &base,
        &ours,
        &theirs,
        &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
    )
    .expect("dirty inputs flatten cleanly");
    assert_eq!(out.stats.conflict_count, 0);
    validate_package_invariants(&out.package).expect("valid invariants");

    let mut acc = TreePackageStore::new(out.package.clone());
    accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept all");
    assert_eq!(body_texts(acc.package()), vec!["Zero One Two Three"]);

    let mut rej = TreePackageStore::new(out.package);
    reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
    assert_eq!(body_texts(rej.package()), vec!["One Two"]);

    // Invalid date_override returns InvalidInput cleanly
    let bad_date = merge_packages(
        &base,
        &ours,
        &theirs,
        &MergeOptions {
            date_override: Some("   ".to_owned()),
            ..merge_opts(MergeConflictPolicy::KeepBothAsTracked)
        },
    );
    assert!(matches!(bad_date, Err(ReviewError::InvalidInput(_))));

    // Exceeding MAX_COMPARE_TOKENS_PER_PARA falls back cleanly without panic
    let big_base_str: String = (0..=crate::limits::MAX_COMPARE_TOKENS_PER_PARA)
        .map(|i| format!("w{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let big_ours_str = format!("{big_base_str} extra_ours");
    let big_theirs_str = format!("{big_base_str} extra_theirs");
    let cap_out = merge_packages(
        &build_doc_pkg(&para_xml(&big_base_str)),
        &build_doc_pkg(&para_xml(&big_ours_str)),
        &build_doc_pkg(&para_xml(&big_theirs_str)),
        &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
    )
    .expect("token cap fallback completes");
    assert_eq!(cap_out.stats.conflict_count, 1);
    validate_package_invariants(&cap_out.package).expect("valid token cap invariants");
}

#[test]
fn merge_one_sided_comment_deletion_honors_conflict_policy_and_done_toggles() {
    let body_id = rocx_contracts::PartId::new("word/document.xml").expect("doc id");
    let base_pkg = build_doc_pkg(&format!(
        "{}{}{}{}{}{}",
        para_xml("P0"),
        para_xml("P1"),
        para_xml("P2"),
        para_xml("P3"),
        para_xml("P4"),
        para_xml("P5"),
    ));
    let mut base_store = TreePackageStore::new(base_pkg);
    let paras = base_store.body().index().paragraphs().to_vec();
    let cfg = crate::authoring::TrackedAuthoringConfig {
        author: AuthorIdentity::new("Alice", None).expect("alice"),
        date_override: Some("2026-11-27T10:00:00Z".to_owned()),
    };

    let c_ours_unchanged = CommentService::create_comment(
        &mut base_store,
        &body_id,
        paras[0],
        0,
        2,
        "KeptOursUnchanged",
        &cfg,
    )
    .expect("c0");
    let c_ours_done = CommentService::create_comment(
        &mut base_store,
        &body_id,
        paras[1],
        0,
        2,
        "KeptOursDone",
        &cfg,
    )
    .expect("c1");
    let c_theirs_unchanged = CommentService::create_comment(
        &mut base_store,
        &body_id,
        paras[2],
        0,
        2,
        "KeptTheirsUnchanged",
        &cfg,
    )
    .expect("c2");
    let c_theirs_done = CommentService::create_comment(
        &mut base_store,
        &body_id,
        paras[3],
        0,
        2,
        "KeptTheirsDone",
        &cfg,
    )
    .expect("c3");
    let c_both_deleted = CommentService::create_comment(
        &mut base_store,
        &body_id,
        paras[4],
        0,
        2,
        "BothDeleted",
        &cfg,
    )
    .expect("c4");
    let c_ours_reopened = CommentService::create_comment(
        &mut base_store,
        &body_id,
        paras[5],
        0,
        2,
        "KeptOursReopened",
        &cfg,
    )
    .expect("c5");
    CommentService::set_thread_done(&mut base_store, &c_ours_reopened, true).expect("init done");
    let base = base_store.package().clone();

    // Ours: keeps c0 unchanged, marks c1 done=true, reopens c5 (done=false), deletes c2/c3/c4.
    let mut ours_store = TreePackageStore::new(base.clone());
    CommentService::set_thread_done(&mut ours_store, &c_ours_done, true).expect("o c1 done");
    CommentService::set_thread_done(&mut ours_store, &c_ours_reopened, false).expect("o c5 reopen");
    CommentService::delete_comment_or_thread(&mut ours_store, &c_theirs_unchanged)
        .expect("o del c2");
    CommentService::delete_comment_or_thread(&mut ours_store, &c_theirs_done).expect("o del c3");
    CommentService::delete_comment_or_thread(&mut ours_store, &c_both_deleted).expect("o del c4");
    let ours = ours_store.package().clone();

    // Theirs: keeps c2 unchanged, marks c3 done=true, deletes c0/c1/c4/c5.
    let mut theirs_store = TreePackageStore::new(base.clone());
    CommentService::set_thread_done(&mut theirs_store, &c_theirs_done, true).expect("t c3 done");
    CommentService::delete_comment_or_thread(&mut theirs_store, &c_ours_unchanged)
        .expect("t del c0");
    CommentService::delete_comment_or_thread(&mut theirs_store, &c_ours_done).expect("t del c1");
    CommentService::delete_comment_or_thread(&mut theirs_store, &c_both_deleted).expect("t del c4");
    CommentService::delete_comment_or_thread(&mut theirs_store, &c_ours_reopened)
        .expect("t del c5");
    let theirs = theirs_store.package().clone();

    let thread_states = |pkg: &OoxmlPackage| -> std::collections::BTreeMap<String, bool> {
        CommentService::list_threads(pkg, None)
            .expect("list threads")
            .into_iter()
            .map(|t| (t.root.text, t.done))
            .collect()
    };

    let pref_ours = merge_packages(
        &base,
        &ours,
        &theirs,
        &merge_opts(MergeConflictPolicy::PreferOurs),
    )
    .expect("PreferOurs merge");
    validate_package_invariants(&pref_ours.package).expect("PreferOurs invariants");
    assert_eq!(
        thread_states(&pref_ours.package),
        std::collections::BTreeMap::from([
            ("KeptOursUnchanged".to_owned(), false),
            ("KeptOursDone".to_owned(), true),
            ("KeptTheirsDone".to_owned(), true),
            ("KeptOursReopened".to_owned(), false),
        ])
    );

    let pref_theirs = merge_packages(
        &base,
        &ours,
        &theirs,
        &merge_opts(MergeConflictPolicy::PreferTheirs),
    )
    .expect("PreferTheirs merge");
    validate_package_invariants(&pref_theirs.package).expect("PreferTheirs invariants");
    assert_eq!(
        thread_states(&pref_theirs.package),
        std::collections::BTreeMap::from([
            ("KeptOursDone".to_owned(), true),
            ("KeptTheirsUnchanged".to_owned(), false),
            ("KeptTheirsDone".to_owned(), true),
            ("KeptOursReopened".to_owned(), false),
        ])
    );

    let keep_both = merge_packages(
        &base,
        &ours,
        &theirs,
        &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
    )
    .expect("KeepBothAsTracked merge");
    validate_package_invariants(&keep_both.package).expect("KeepBothAsTracked invariants");
    assert_eq!(
        thread_states(&keep_both.package),
        std::collections::BTreeMap::from([
            ("KeptOursUnchanged".to_owned(), false),
            ("KeptOursDone".to_owned(), true),
            ("KeptTheirsUnchanged".to_owned(), false),
            ("KeptTheirsDone".to_owned(), true),
            ("KeptOursReopened".to_owned(), false),
        ])
    );
}

#[test]
fn three_way_merge_handles_numbering_custom_xml_cell_revisions_and_comments() {
    let base_body = r#"
            <w:p><w:pPr><w:numPr><w:numId w:val="1"/><w:numberingChange w:id="1" w:author="Base" w:original="%1."/></w:numPr></w:pPr><w:r><w:t>P1</w:t></w:r></w:p>
            <w:p><w:customXmlInsRangeStart w:id="2" w:author="Base"/><w:r><w:t>Xml</w:t></w:r><w:customXmlInsRangeEnd w:id="2"/></w:p>
            <w:tbl>
              <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
              <w:tr>
                <w:tc><w:tcPr><w:cellIns w:id="3" w:author="Base"/></w:tcPr><w:p><w:r><w:t>C0</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>C1</w:t></w:r></w:p></w:tc>
              </w:tr>
            </w:tbl>
        "#;
    let ours_body = r#"
            <w:p><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>P1 Ours</w:t></w:r></w:p>
            <w:p><w:r><w:t>Xml</w:t></w:r></w:p>
            <w:tbl>
              <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
              <w:tr>
                <w:tc><w:p><w:r><w:t>C0 Ours</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>C1</w:t></w:r></w:p></w:tc>
              </w:tr>
            </w:tbl>
        "#;
    let theirs_body = r#"
            <w:p><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>P1</w:t></w:r></w:p>
            <w:p><w:r><w:t>Xml Theirs</w:t></w:r></w:p>
            <w:tbl>
              <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
              <w:tr>
                <w:tc><w:p><w:r><w:t>C0</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>C1 Theirs</w:t></w:r></w:p></w:tc>
              </w:tr>
            </w:tbl>
        "#;
    let base = build_doc_pkg(base_body);
    let ours = build_doc_pkg(ours_body);
    let theirs = build_doc_pkg(theirs_body);
    let merged = merge_packages(
        &base,
        &ours,
        &theirs,
        &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
    )
    .expect("3-way merge succeeds");
    validate_package_invariants(&merged.package).expect("merged invariants");
    let main_body = merged.package.main_part().root.children[0]
        .as_element()
        .unwrap();
    let p0_text =
        rocx_store::project_final_paragraph_text(main_body.children[0].as_element().unwrap());
    let p1_text =
        rocx_store::project_final_paragraph_text(main_body.children[1].as_element().unwrap());
    assert_eq!(p0_text, "P1 Ours");
    assert_eq!(p1_text, "Xml Theirs");
}
