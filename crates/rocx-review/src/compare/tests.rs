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

mod compare_identical_packages;
mod compare_syncs_refs;

#[test]
fn row_logical_col_count_saturates_extreme_grid_spans_without_overflow() {
    use rocx_contracts::{PartId, ResourceLimits};
    use rocx_store::{WML_NS, WarningCollector, build_ooxml_part, read_xml_bounded};

    let max = usize::MAX;
    let xml = format!(
        r#"<w:tr xmlns:w="{WML_NS}"><w:tc><w:tcPr><w:gridSpan w:val="{max}"/></w:tcPr><w:p/></w:tc><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p/></w:tc></w:tr>"#
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("parse tr");
    let mut warnings = WarningCollector::new(8);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").expect("part id"),
        "application/xml",
        &raw,
        &mut warnings,
    )
    .expect("build part");
    assert_eq!(
        super::diff_table::row_logical_col_count(&part.root),
        usize::MAX
    );
}
