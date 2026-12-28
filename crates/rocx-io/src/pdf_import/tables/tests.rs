use std::collections::BTreeMap;

use rocx_contracts::{ImportWarningKind, ResourceLimits};
use rocx_paint_ir::Rgba8;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlNode, OoxmlPackage,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, diff_semantic_digests,
    project_final_paragraph_text, semantic_digest, write_zip_deterministic,
};

use crate::limits::MAX_PDF_TABLE_GRID;
use crate::pdf_import::collector::{ExtractedGlyphSpan, ExtractedPage, ExtractedRule};
use crate::pdf_import::structure::{DocBlock, reconstruct_document};
use crate::{
    CancellationToken, ExportContext, ExportOptions, FormatId, FormatRegistry, ImportOptions,
    IoError,
};

fn build_docx_package(doc_xml: &str) -> OoxmlPackage {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:name w:val="Normal"/>
                    <w:pPr><w:spacing w:after="120" w:line="240" w:lineRule="auto"/></w:pPr>
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:outlineLvl w:val="0"/><w:spacing w:before="160" w:after="80"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="36"/></w:rPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );

    let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
    parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    );
    parts.insert("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec());
    parts.insert("word/styles.xml".to_owned(), styles.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings.into_bytes());

    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn collect_kind<'a>(root: &'a OoxmlElement, kind: NodeKind, out: &mut Vec<&'a OoxmlElement>) {
    if root.kind == kind {
        out.push(root);
    }
    for child in &root.children {
        if let OoxmlNode::Element(el) = child {
            collect_kind(el, kind, out);
        }
    }
}

fn find_wml_child<'a>(el: &'a OoxmlElement, name: &str) -> Option<&'a OoxmlElement> {
    el.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml(name))
        .map(std::convert::AsRef::as_ref)
}

fn cell_text(tc: &OoxmlElement) -> String {
    let mut paras = Vec::new();
    collect_kind(tc, NodeKind::Paragraph, &mut paras);
    paras
        .into_iter()
        .map(project_final_paragraph_text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn grid_span_val(tc: &OoxmlElement) -> usize {
    find_wml_child(tc, "tcPr")
        .and_then(|pr| find_wml_child(pr, "gridSpan"))
        .and_then(|gs| gs.wml_attr("val"))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
}

fn vmerge_state(tc: &OoxmlElement) -> Option<&str> {
    let vm = find_wml_child(tc, "tcPr").and_then(|pr| find_wml_child(pr, "vMerge"))?;
    Some(vm.wml_attr("val").unwrap_or("continue"))
}

fn body_direct_paragraph_texts(doc_root: &OoxmlElement) -> Vec<String> {
    let Some(body) = find_wml_child(doc_root, "body") else {
        return Vec::new();
    };
    body.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|el| el.kind == NodeKind::Paragraph)
        .map(|el| project_final_paragraph_text(el))
        .collect()
}

fn row_cells(row: &OoxmlElement) -> Vec<&OoxmlElement> {
    row.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell)
        .map(std::convert::AsRef::as_ref)
        .collect()
}

fn table_rows(tbl: &OoxmlElement) -> Vec<&OoxmlElement> {
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .map(std::convert::AsRef::as_ref)
        .collect()
}

fn body_child_kinds(doc_root: &OoxmlElement) -> Vec<NodeKind> {
    let Some(body) = find_wml_child(doc_root, "body") else {
        return Vec::new();
    };
    body.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|el| matches!(el.kind, NodeKind::Paragraph | NodeKind::Table))
        .map(|el| el.kind)
        .collect()
}

fn make_span(text: &str, x0: f64, x1: f64, y: f64, fs: f64, bold: bool) -> ExtractedGlyphSpan {
    ExtractedGlyphSpan {
        text: text.to_owned(),
        x0,
        y0: y - fs * 0.8,
        x1,
        y1: y + fs * 0.2,
        baseline_y: y,
        baseline_x: x0,
        vertical_dir: 0,
        font_size_pt: fs,
        font_family: "Carlito".to_owned(),
        bold,
        italic: false,
        color: Rgba8::BLACK,
        preceded_by_space: false,
        followed_by_space: false,
        from_actual_text: false,
        invisible: false,
    }
}

fn make_h_rule(x0: f64, x1: f64, y: f64) -> ExtractedRule {
    ExtractedRule {
        x0,
        y0: y - 0.5,
        x1,
        y1: y + 0.5,
        horizontal: true,
        thickness_pt: 1.0,
        color: Rgba8::BLACK,
    }
}

fn make_v_rule(x: f64, y0: f64, y1: f64) -> ExtractedRule {
    ExtractedRule {
        x0: x - 0.5,
        y0,
        x1: x + 0.5,
        y1,
        horizontal: false,
        thickness_pt: 1.0,
        color: Rgba8::BLACK,
    }
}

fn assert_ruled_table_3x3_structure(root: &OoxmlElement) {
    let mut tables = Vec::new();
    collect_kind(root, NodeKind::Table, &mut tables);
    assert_eq!(tables.len(), 1, "expected 1 reconstructed table");
    let tbl = tables[0];

    let tbl_grid = find_wml_child(tbl, "tblGrid").expect("tblGrid");
    let grid_col_count = tbl_grid
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("gridCol"))
        .count();
    assert_eq!(grid_col_count, 3, "expected 3 gridCol elements");

    let tbl_pr = find_wml_child(tbl, "tblPr").expect("tblPr");
    let tbl_borders = find_wml_child(tbl_pr, "tblBorders").expect("tblBorders");
    assert_eq!(
        find_wml_child(tbl_borders, "top").and_then(|e| e.wml_attr("val")),
        Some("single")
    );

    let rows = table_rows(tbl);
    assert_eq!(rows.len(), 3, "expected 3 rows");

    let r0 = row_cells(rows[0]);
    assert_eq!(r0.len(), 2);
    assert_eq!(grid_span_val(r0[0]), 2);
    assert_eq!(cell_text(r0[0]).trim(), "Merged Header");
    assert_eq!(grid_span_val(r0[1]), 1);
    assert_eq!(cell_text(r0[1]).trim(), "Notes");

    let r1 = row_cells(rows[1]);
    assert_eq!(r1.len(), 3);
    assert_eq!(cell_text(r1[0]).trim(), "Alpha");
    assert_eq!(cell_text(r1[1]).trim(), "100");
    assert_eq!(vmerge_state(r1[2]), Some("restart"));
    assert_eq!(cell_text(r1[2]).trim(), "Grouped Status");

    let r2 = row_cells(rows[2]);
    assert_eq!(r2.len(), 3);
    assert_eq!(cell_text(r2[0]).trim(), "Beta");
    assert_eq!(cell_text(r2[1]).trim(), "200");
    assert_eq!(vmerge_state(r2[2]), Some("continue"));
    assert_eq!(cell_text(r2[2]).trim(), "");
}

mod reconstructs_line_ruled;
