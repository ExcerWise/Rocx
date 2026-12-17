use std::sync::Arc;

use rocx_contracts::{AuthorIdentity, MarkupFilter, PartId, ResourceLimits};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, NodeKind,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlNode, OoxmlPackage, REL_TYPE_ENDNOTES,
    REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, TreePackageStore, WML_NS, XmlNamespace,
    project_final_paragraph_text, read_tracking_settings, validate_package_invariants,
    write_zip_deterministic,
};

use super::{CompareOptions, CompareStats, compare_packages};
use crate::inventory::RevisionInventory;
use crate::limits::MAX_COMPARE_TOKENS_PER_PARA;
use crate::resolve::{accept_all_filtered, reject_all_filtered};

#[derive(Default)]
struct TestPkgParts<'a> {
    body_xml: &'a str,
    settings_xml: &'a str,
    header_xml: Option<&'a str>,
    footer_xml: Option<&'a str>,
    footnotes_xml: Option<&'a str>,
    endnotes_xml: Option<&'a str>,
    styles_extra: &'a str,
    doc_rels_extra: &'a str,
    extra_raw_parts: &'a [(&'a str, &'a str, &'a [u8])],
}

fn build_test_pkg(spec: &TestPkgParts<'_>) -> OoxmlPackage {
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
    let bytes = write_zip_deterministic(&entries).expect("build test zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("parse test docx")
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

fn part_paragraph_texts(pkg: &OoxmlPackage, part_path: &str) -> Vec<String> {
    let part_id = PartId::new(part_path).expect("valid part id");
    let part = pkg.part(&part_id).expect("part present");
    let mut paras = Vec::new();
    collect_paragraphs(&part.root, &mut paras);
    paras
        .into_iter()
        .map(project_final_paragraph_text)
        .collect()
}

fn canonical_prop_tokens(container: Option<&OoxmlElement>) -> Vec<String> {
    let Some(cont) = container else {
        return Vec::new();
    };
    let mut tokens = Vec::new();
    for child in &cont.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace == XmlNamespace::Wml
            && matches!(
                ce.local_name.as_ref(),
                "sectPr" | "pPrChange" | "rPrChange" | "rsid" | "rsids" | "ins" | "del"
            )
        {
            continue;
        }
        let mut attrs: Vec<String> = ce
            .attributes
            .iter()
            .filter(|a| !(a.namespace == XmlNamespace::Wml && a.local_name.starts_with("rsid")))
            .map(|a| format!("{}={}", a.local_name, a.value))
            .collect();
        attrs.sort();
        let sub = canonical_prop_tokens(Some(ce));
        tokens.push(format!(
            "{}({}):[{}]",
            ce.local_name,
            attrs.join(","),
            sub.join(",")
        ));
    }
    tokens.sort();
    tokens
}

type ParaFmtSig = (String, Vec<String>, Vec<(String, Vec<String>)>);

fn paragraph_fmt_signature(para: &OoxmlElement) -> ParaFmtSig {
    let text = project_final_paragraph_text(para);
    let ppr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties)
        .map(Arc::as_ref);
    let p_tokens = canonical_prop_tokens(ppr);

    let mut char_runs: Vec<(String, Vec<String>)> = Vec::new();
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::Run {
            let rpr = ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::RunProperties)
                .map(Arc::as_ref);
            let r_tokens = canonical_prop_tokens(rpr);
            let r_text = project_final_paragraph_text_from_run(ce);
            if !r_text.is_empty() {
                if let Some((last_text, last_fmt)) = char_runs.last_mut()
                    && *last_fmt == r_tokens
                {
                    last_text.push_str(&r_text);
                } else {
                    char_runs.push((r_text, r_tokens));
                }
            }
        }
    }
    (text, p_tokens, char_runs)
}

fn project_final_paragraph_text_from_run(run: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        match ce.kind {
            NodeKind::Text => {
                for tc in &ce.children {
                    if let Some(t) = tc.as_text() {
                        out.push_str(&t.value);
                    }
                }
            }
            NodeKind::Tab => out.push('\t'),
            NodeKind::HardBreak => out.push('\n'),
            NodeKind::Drawing | NodeKind::NoteReference => out.push('\u{FFFC}'),
            _ => {}
        }
    }
    out
}

fn part_fmt_signatures(pkg: &OoxmlPackage, part_path: &str) -> Vec<ParaFmtSig> {
    let part_id = PartId::new(part_path).expect("valid part id");
    let part = pkg.part(&part_id).expect("part present");
    let mut paras = Vec::new();
    collect_paragraphs(&part.root, &mut paras);
    paras.into_iter().map(paragraph_fmt_signature).collect()
}

fn has_nested_del_inside_ins(elem: &OoxmlElement, in_ins: bool) -> bool {
    let now_in_ins =
        in_ins || (elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == "ins");
    if in_ins
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "del" | "delText")
    {
        return true;
    }
    elem.children.iter().any(|c| match c {
        OoxmlNode::Element(ce) => has_nested_del_inside_ins(ce, now_in_ins),
        OoxmlNode::Text(_) => false,
    })
}

fn count_element_named(elem: &OoxmlElement, local: &str) -> usize {
    let self_hit =
        usize::from(elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == local);
    self_hit
        + elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|ce| count_element_named(ce, local))
            .sum::<usize>()
}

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

fn grid_col_widths(tbl: &OoxmlElement) -> Vec<String> {
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tblGrid"))
        .map(|grid| {
            grid.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("gridCol"))
                .filter_map(|e| e.wml_attr("w").map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn first_table_in_part<'a>(pkg: &'a OoxmlPackage, path: &str) -> &'a OoxmlElement {
    let pid = PartId::new(path).expect("valid part id");
    let part = pkg.part(&pid).expect("part present");
    let body = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .expect("body");
    body.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Table || e.is_wml("tbl"))
        .expect("table in body")
}

fn trailing_sect_pgsz_width(pkg: &OoxmlPackage) -> Option<String> {
    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))?;
    let sect = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sectPr"))?;
    sect.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pgSz"))
        .and_then(|pg| pg.wml_attr("w").map(str::to_owned))
}

fn replace_main_body_xml(pkg: &mut OoxmlPackage, doc_xml: &str) {
    use rocx_store::{WarningCollector, build_ooxml_part, ensure_part, read_xml_bounded};
    let main_id = pkg.main_part_id().clone();
    let raw = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let mut w = WarningCollector::new(16);
    let part =
        build_ooxml_part(main_id, CONTENT_TYPE_DOCUMENT_MAIN, &raw, &mut w).expect("doc part");
    ensure_part(pkg, part).expect("ensure main part");
}

fn add_numbered_def(pkg: &mut OoxmlPackage, num_id: &str, abs_id: &str, fmt: &str) {
    use rocx_store::{
        CONTENT_TYPE_NUMBERING, REL_TYPE_NUMBERING, WarningCollector, add_relationship,
        build_ooxml_part, ensure_part, read_xml_bounded,
    };
    let num_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="{abs_id}"><w:lvl w:ilvl="0"><w:numFmt w:val="{fmt}"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="{num_id}"><w:abstractNumId w:val="{abs_id}"/></w:num></w:numbering>"#
    );
    let raw = read_xml_bounded(num_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("num xml");
    let mut w = WarningCollector::new(16);
    let pid = PartId::new("word/numbering.xml").expect("num pid");
    let part = build_ooxml_part(pid, CONTENT_TYPE_NUMBERING, &raw, &mut w).expect("num part");
    ensure_part(pkg, part).expect("ensure num");
    let mid = pkg.main_part_id().clone();
    add_relationship(
        pkg,
        Some(&mid),
        REL_TYPE_NUMBERING,
        "numbering.xml",
        rocx_store::TargetMode::Internal,
    )
    .expect("num rel");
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
        .and_then(|p| super::find_ppr(p))
        .and_then(|ppr| super::extract_ppr_sect_pr(Some(ppr)))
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
        super::find_ppr(rej_p2)
            .and_then(|ppr| super::extract_ppr_sect_pr(Some(ppr)))
            .is_none()
    );
}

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

fn collect_resolved_rel_targets(
    pkg: &OoxmlPackage,
    elem: &OoxmlElement,
    local: &str,
    ns: &XmlNamespace,
    attr_local: &str,
    out: &mut Vec<String>,
) {
    if elem.namespace == *ns
        && elem.local_name.as_ref() == local
        && let Some(rid) = elem.attr(&XmlNamespace::Rels, attr_local)
        && let Some(rel) = pkg
            .relationships()
            .find_by_id(Some(pkg.main_part_id()), rid)
    {
        out.push(rel.raw_target.clone());
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_resolved_rel_targets(pkg, ce, local, ns, attr_local, out);
        }
    }
}

fn collect_drawing_raw_bytes(pkg: &OoxmlPackage, elem: &OoxmlElement, out: &mut Vec<Vec<u8>>) {
    if let Some(rid) = elem.attr(&XmlNamespace::Rels, "embed")
        && let Some(rel) = pkg
            .relationships()
            .find_by_id(Some(pkg.main_part_id()), rid)
        && let Some(target) = &rel.resolved_target
        && let Some(bytes) = pkg.raw_part(target)
    {
        out.push(bytes.to_vec());
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_drawing_raw_bytes(pkg, ce, out);
        }
    }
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

fn resolve_para_list_num_fmt(pkg: &OoxmlPackage, para: &OoxmlElement) -> Option<String> {
    let num_id = super::find_ppr(para)?
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("numPr"))?
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("numId"))?
        .wml_attr("val")?;
    let num_pid = super::find_numbering_part_id(pkg)?;
    let num_part = pkg.part(&num_pid)?;
    let (nums, abstracts) = super::index_numbering_defs(num_part);
    let abs_id = nums
        .get(num_id)?
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("abstractNumId"))?
        .wml_attr("val")?;
    abstracts
        .get(abs_id)?
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("lvl"))?
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("numFmt"))?
        .wml_attr("val")
        .map(str::to_owned)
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
