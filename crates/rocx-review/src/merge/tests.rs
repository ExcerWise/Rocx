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

mod merge_three_way;

#[test]
fn merge_table_three_way_covers_row_deletes_modifies_inserts_and_conflict_policies() {
    let tbl = |rows: &[&[&str]]| -> String {
        let mut s = String::from(
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>"#,
        );
        for row in rows {
            s.push_str("<w:tr>");
            for cell in *row {
                s.push_str(&format!(
                    r#"<w:tc><w:p><w:r><w:t xml:space="preserve">{cell}</w:t></w:r></w:p></w:tc>"#
                ));
            }
            s.push_str("</w:tr>");
        }
        s.push_str("</w:tbl>");
        s
    };

    let base = build_doc_pkg(&tbl(&[
        &["R0C0", "R0C1"],
        &["R1C0", "R1C1"],
        &["R2C0", "R2C1"],
        &["R3C0", "R3C1"],
        &["R4C0", "R4C1"],
        &["R5C0", "R5C1"],
    ]));

    // Ours: keeps R0 unchanged; deletes R1 & R2; modifies R4C0; modifies R5C0 ("Ours5"); inserts R6.
    let ours = build_doc_pkg(&tbl(&[
        &["R0C0", "R0C1"],
        &["R3C0", "R3C1"],
        &["Ours4", "R4C1"],
        &["Ours5", "R5C1"],
        &["InsertedOurs", "IO1"],
    ]));

    // Theirs: deletes R1 (both delete); modifies R2 ("Theirs2", delete vs modify);
    // deletes R3 (theirs deletes, ours unchanged); modifies R4C1 (disjoint cells both modified);
    // modifies R5C0 ("Theirs5", conflicting same cell); inserts R6_theirs.
    let theirs = build_doc_pkg(&tbl(&[
        &["R0C0", "R0C1"],
        &["Theirs2", "R2C1"],
        &["R4C0", "Theirs4"],
        &["Theirs5", "R5C1"],
        &["InsertedTheirs", "IT1"],
    ]));

    for policy in [
        MergeConflictPolicy::KeepBothAsTracked,
        MergeConflictPolicy::PreferOurs,
        MergeConflictPolicy::PreferTheirs,
    ] {
        let outcome =
            merge_packages(&base, &ours, &theirs, &merge_opts(policy)).expect("3-way table merge");
        validate_package_invariants(&outcome.package).expect("merged table package valid");
        assert!(
            outcome.stats.conflict_count > 0,
            "expected conflicts under {policy:?}"
        );
        let texts = body_texts(&outcome.package);
        assert!(texts.iter().any(|t| t.contains("R0C0")));
        assert!(texts.iter().any(|t| t.contains("Ours4")));
        assert!(texts.iter().any(|t| t.contains("Theirs4")));
        match policy {
            MergeConflictPolicy::KeepBothAsTracked => {
                assert!(texts.iter().any(|t| t.contains("InsertedOurs")));
                assert!(texts.iter().any(|t| t.contains("InsertedTheirs")));
            }
            MergeConflictPolicy::PreferOurs => {
                assert!(texts.iter().any(|t| t.contains("InsertedOurs")));
            }
            MergeConflictPolicy::PreferTheirs => {
                assert!(texts.iter().any(|t| t.contains("InsertedTheirs")));
            }
        }
    }

    // Also cover theirs-deletes vs ours-modifies + mismatched column count in a modified row.
    let base2 = build_doc_pkg(&tbl(&[&["A1", "B1"], &["A2", "B2"]]));
    let ours2 = build_doc_pkg(&tbl(&[&["A1-ours", "B1", "C1-extra"], &["A2-ours", "B2"]]));
    let theirs2 = build_doc_pkg(&tbl(&[&["A1", "B1-theirs"]]));
    for policy in [
        MergeConflictPolicy::KeepBothAsTracked,
        MergeConflictPolicy::PreferOurs,
        MergeConflictPolicy::PreferTheirs,
    ] {
        let outcome2 =
            merge_packages(&base2, &ours2, &theirs2, &merge_opts(policy)).expect("table merge 2");
        validate_package_invariants(&outcome2.package).expect("merged table 2 valid");
    }
}
