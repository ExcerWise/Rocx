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
        font_size_pt: fs,
        font_family: "Carlito".to_owned(),
        bold,
        italic: false,
        color: Rgba8::BLACK,
        preceded_by_space: false,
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

#[test]
fn reconstructs_line_ruled_table_with_grid_span_and_vmerge() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Table 1 summary below:</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr>
                    <w:tblW w:w="8640" w:type="dxa"/>
                    <w:tblBorders>
                      <w:top w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:left w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:bottom w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:right w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:insideH w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:insideV w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                    </w:tblBorders>
                  </w:tblPr>
                  <w:tblGrid>
                    <w:gridCol w:w="2880"/>
                    <w:gridCol w:w="2880"/>
                    <w:gridCol w:w="2880"/>
                  </w:tblGrid>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="5760" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Merged Header</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Notes</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Alpha</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>100</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>Grouped Status</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Beta</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>200</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/><w:vMerge/></w:tcPr><w:p/></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Following paragraph after table.</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
    );

    let pkg = build_docx_package(&doc_xml);
    let registry = FormatRegistry::with_builtin_codecs();
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let pdf_artifact = registry
        .export_bytes(&FormatId::Pdf, &ctx, &ExportOptions::default())
        .expect("export pdf");

    let imported = registry
        .import_bytes(
            &FormatId::Pdf,
            &pdf_artifact.bytes,
            &ImportOptions::default(),
        )
        .expect("import pdf via FormatRegistry");
    assert_eq!(imported.format, FormatId::Pdf);
    assert!(imported.lossy_source);
    imported
        .package
        .validate_invariants()
        .expect("valid package invariants");

    let saved = imported.package.to_bytes().expect("save docx");
    let (reopened, reopen_warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen docx");
    assert!(reopen_warnings.is_empty(), "warnings: {reopen_warnings:?}");
    assert!(
        diff_semantic_digests(
            &semantic_digest(&imported.package),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );

    let root = &imported.package.main_part().root;
    assert_ruled_table_3x3_structure(root);

    let body_paras = body_direct_paragraph_texts(root);
    assert_eq!(body_paras.len(), 2, "got {body_paras:?}");
    assert!(body_paras[0].contains("Table 1 summary below:"));
    assert!(body_paras[1].contains("Following paragraph after table."));
    assert_eq!(
        body_child_kinds(root),
        vec![NodeKind::Paragraph, NodeKind::Table, NodeKind::Paragraph]
    );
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

#[test]
fn reconstructs_whitespace_aligned_borderless_table() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Quarterly regional breakdown follows below for all active business units.</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr>
                    <w:tblW w:w="8640" w:type="dxa"/>
                    <w:tblBorders>
                      <w:top w:val="nil"/>
                      <w:left w:val="nil"/>
                      <w:bottom w:val="nil"/>
                      <w:right w:val="nil"/>
                      <w:insideH w:val="nil"/>
                      <w:insideV w:val="nil"/>
                    </w:tblBorders>
                  </w:tblPr>
                  <w:tblGrid>
                    <w:gridCol w:w="2880"/>
                    <w:gridCol w:w="2880"/>
                    <w:gridCol w:w="2880"/>
                  </w:tblGrid>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Region</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Units</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Revenue</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>North America</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>120</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>$4,200</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Europe</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>8500</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>$950</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Asia Pacific</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>42</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>$12,300</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Concluding remarks appear outside the table structure below.</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
    );

    let pkg = build_docx_package(&doc_xml);
    let registry = FormatRegistry::with_builtin_codecs();
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let pdf_artifact = registry
        .export_bytes(&FormatId::Pdf, &ctx, &ExportOptions::default())
        .expect("export pdf");

    let imported = registry
        .import_bytes(
            &FormatId::Pdf,
            &pdf_artifact.bytes,
            &ImportOptions::default(),
        )
        .expect("import borderless table pdf");
    imported
        .package
        .validate_invariants()
        .expect("valid package");

    let root = &imported.package.main_part().root;
    let mut tables = Vec::new();
    collect_kind(root, NodeKind::Table, &mut tables);
    assert_eq!(tables.len(), 1, "expected 1 borderless table");

    let tbl = tables[0];
    let tbl_pr = find_wml_child(tbl, "tblPr").expect("tblPr");
    let tbl_borders = find_wml_child(tbl_pr, "tblBorders").expect("tblBorders");
    let top_val = find_wml_child(tbl_borders, "top")
        .and_then(|e| e.wml_attr("val"))
        .unwrap_or("");
    assert!(
        matches!(top_val, "nil" | "none"),
        "expected nil/none border for borderless table, got {top_val:?}"
    );

    let rows: Vec<_> = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .collect();
    assert_eq!(rows.len(), 4, "expected 4 aligned rows");

    let expected_rows = [
        ["Region", "Units", "Revenue"],
        ["North America", "120", "$4,200"],
        ["Europe", "8500", "$950"],
        ["Asia Pacific", "42", "$12,300"],
    ];
    for (r_idx, row_el) in rows.iter().enumerate() {
        let cells: Vec<_> = row_el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableCell)
            .collect();
        assert_eq!(cells.len(), 3, "row {r_idx} expected 3 cells");
        for (c_idx, cell) in cells.iter().enumerate() {
            assert_eq!(cell_text(cell).trim(), expected_rows[r_idx][c_idx]);
        }
    }

    let body_paras = body_direct_paragraph_texts(root);
    assert_eq!(body_paras.len(), 2, "got {body_paras:?}");
    assert!(body_paras[0].contains("Quarterly regional breakdown follows below"));
    assert!(body_paras[1].contains("Concluding remarks appear outside"));
    assert_eq!(
        body_child_kinds(root),
        vec![NodeKind::Paragraph, NodeKind::Table, NodeKind::Paragraph]
    );
}

#[test]
fn does_not_duplicate_table_cell_text_into_body_paragraphs() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Inventory Report</w:t></w:r></w:p>
                <w:p><w:r><w:t>Lead paragraph before ruled table.</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr>
                    <w:tblW w:w="8640" w:type="dxa"/>
                    <w:tblBorders>
                      <w:top w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:left w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:bottom w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:right w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:insideH w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:insideV w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                    </w:tblBorders>
                  </w:tblPr>
                  <w:tblGrid><w:gridCol w:w="4320"/><w:gridCol w:w="4320"/></w:tblGrid>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="4320" w:type="dxa"/></w:tcPr><w:p><w:r><w:rPr><w:b/><w:sz w:val="28"/></w:rPr><w:t>RuledHeaderA</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="4320" w:type="dxa"/></w:tcPr><w:p><w:r><w:rPr><w:b/><w:sz w:val="28"/></w:rPr><w:t>RuledHeaderB</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="4320" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>RuledCellOne</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="4320" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>RuledCellTwo</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Bridge prose between tables.</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr>
                    <w:tblW w:w="8640" w:type="dxa"/>
                    <w:tblBorders>
                      <w:top w:val="nil"/><w:left w:val="nil"/><w:bottom w:val="nil"/>
                      <w:right w:val="nil"/><w:insideH w:val="nil"/><w:insideV w:val="nil"/>
                    </w:tblBorders>
                  </w:tblPr>
                  <w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>OpenColA</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>OpenColB</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>OpenColC</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>OpenVal1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>OpenVal2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>OpenVal3</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Final paragraph after all tables.</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
    );

    let pkg = build_docx_package(&doc_xml);
    let registry = FormatRegistry::with_builtin_codecs();
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let pdf_artifact = registry
        .export_bytes(&FormatId::Pdf, &ctx, &ExportOptions::default())
        .expect("export pdf");
    let imported = registry
        .import_bytes(
            &FormatId::Pdf,
            &pdf_artifact.bytes,
            &ImportOptions::default(),
        )
        .expect("import pdf");

    let root = &imported.package.main_part().root;
    let body_paras = body_direct_paragraph_texts(root);

    let mut tables = Vec::new();
    collect_kind(root, NodeKind::Table, &mut tables);
    assert_eq!(tables.len(), 2, "expected 1 ruled + 1 borderless table");

    let mut cell_texts = Vec::new();
    for tbl in &tables {
        let mut tcs = Vec::new();
        collect_kind(tbl, NodeKind::TableCell, &mut tcs);
        for tc in tcs {
            cell_texts.push(cell_text(tc));
        }
    }

    let expected_cell_tokens = [
        "RuledHeaderA",
        "RuledHeaderB",
        "RuledCellOne",
        "RuledCellTwo",
        "OpenColA",
        "OpenColB",
        "OpenColC",
        "OpenVal1",
        "OpenVal2",
        "OpenVal3",
    ];
    for token in expected_cell_tokens {
        let in_body: usize = body_paras.iter().map(|p| p.matches(token).count()).sum();
        let in_cells: usize = cell_texts.iter().map(|c| c.matches(token).count()).sum();
        assert_eq!(
            in_body, 0,
            "cell token {token} leaked into body: {body_paras:?}"
        );
        assert_eq!(
            in_cells, 1,
            "cell token {token} count mismatch: {cell_texts:?}"
        );
    }

    let expected_body_tokens = [
        "Inventory Report",
        "Lead paragraph before ruled table.",
        "Bridge prose between tables.",
        "Final paragraph after all tables.",
    ];
    for token in expected_body_tokens {
        let in_body: usize = body_paras.iter().map(|p| p.matches(token).count()).sum();
        let in_cells: usize = cell_texts.iter().map(|c| c.matches(token).count()).sum();
        assert_eq!(
            in_body, 1,
            "body token {token} count mismatch: {body_paras:?}"
        );
        assert_eq!(
            in_cells, 0,
            "body token {token} leaked into cells: {cell_texts:?}"
        );
    }

    let body = find_wml_child(root, "body").expect("body");
    let first_p = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|el| el.kind == NodeKind::Paragraph)
        .expect("first body p");
    let h_style = find_wml_child(first_p, "pPr")
        .and_then(|p| find_wml_child(p, "pStyle"))
        .and_then(|s| s.wml_attr("val"));
    assert_eq!(h_style, Some("Heading1"));
}

#[test]
fn does_not_merge_two_column_flowing_prose_or_1x1_callout_box_into_table() {
    let mut spans = Vec::new();
    for row in 0..26 {
        let y = 80.0 + f64::from(row) * 20.0;
        spans.push(make_span(
            &format!("Left prose line {row} continues flowing smoothly across column."),
            54.0,
            274.0,
            y,
            11.0,
            false,
        ));
        spans.push(make_span(
            &format!("Right prose line {row} continues independently down column."),
            336.0,
            556.0,
            y,
            11.0,
            false,
        ));
    }
    spans.push(make_span(
        "Callout box text",
        64.0,
        180.0,
        650.0,
        11.0,
        false,
    ));
    let rules = vec![
        make_h_rule(54.0, 558.0, 48.0),
        make_h_rule(54.0, 558.0, 744.0),
        make_h_rule(54.0, 274.0, 634.0),
        make_h_rule(54.0, 274.0, 666.0),
        make_v_rule(54.0, 634.0, 666.0),
        make_v_rule(274.0, 634.0, 666.0),
    ];

    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans,
        rules,
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let table_count = doc
        .blocks
        .iter()
        .filter(|b| matches!(b, DocBlock::Table(_)))
        .count();
    assert_eq!(
        table_count, 0,
        "2-col prose and 1x1 box must not emit tables"
    );
}

#[test]
fn respects_max_pdf_table_grid_and_cancellation_on_dense_synthetic_rules() {
    let grid_lines = 80_usize; // 79 * 79 = 6_241 > MAX_PDF_TABLE_GRID (4_096)
    const { assert!(79 * 79 > MAX_PDF_TABLE_GRID) };
    let mut rules = Vec::with_capacity(grid_lines * 2);
    for i in 0..grid_lines {
        let pos = 50.0 + (i as f64) * 6.0;
        rules.push(make_h_rule(
            50.0,
            50.0 + ((grid_lines - 1) as f64) * 6.0,
            pos,
        ));
        rules.push(make_v_rule(
            pos,
            50.0,
            50.0 + ((grid_lines - 1) as f64) * 6.0,
        ));
    }
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("CellText", 52.0, 96.0, 55.0, 8.0, false),
            make_span("Body paragraph survives", 54.0, 220.0, 650.0, 11.0, false),
        ],
        rules,
        images: Vec::new(),
    };

    let doc = reconstruct_document(std::slice::from_ref(&page), &CancellationToken::new())
        .expect("oversized rule grid should be bounded/skipped without OOM");
    assert!(
        doc.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss),
        "expected Loss warning when skipping grid > MAX_PDF_TABLE_GRID"
    );
    let table_count = doc
        .blocks
        .iter()
        .filter(|b| matches!(b, DocBlock::Table(_)))
        .count();
    assert_eq!(table_count, 0);
    let has_body = doc.blocks.iter().any(|b| match b {
        DocBlock::Paragraph(p) => p
            .runs
            .iter()
            .map(|r| r.text.as_str())
            .collect::<String>()
            .contains("Body paragraph survives"),
        _ => false,
    });
    assert!(
        has_body,
        "surviving body paragraph missing: {:?}",
        doc.blocks
    );

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let err = reconstruct_document(&[page], &cancelled).expect_err("cancelled must abort");
    assert_eq!(err, IoError::Cancelled);
}

#[test]
fn reconstructs_2x2_combined_merge_and_centered_vmerge_and_header_over_right_aligned_numbers() {
    // 1) Ruled 3x3 table where (0..=1, 0..=1) is a 2x2 merged block and text sits right on y1.
    let ruled_page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("2x2Block", 90.0, 160.0, 132.0, 11.0, true),
            make_span("TopRight", 310.0, 370.0, 118.0, 11.0, false),
            make_span("MidRight", 310.0, 370.0, 146.0, 11.0, false),
            make_span("Bot0", 80.0, 120.0, 174.0, 11.0, false),
            make_span("Bot1", 200.0, 240.0, 174.0, 11.0, false),
            make_span("Bot2", 310.0, 350.0, 174.0, 11.0, false),
        ],
        rules: vec![
            // Outer box: x = 72..432, y = 100..184 (rows: 100..128..156..184, cols: 72..192..300..432)
            make_h_rule(72.0, 432.0, 100.0),
            make_h_rule(300.0, 432.0, 128.0),
            make_h_rule(72.0, 432.0, 156.0),
            make_h_rule(72.0, 432.0, 184.0),
            make_v_rule(72.0, 100.0, 184.0),
            make_v_rule(192.0, 156.0, 184.0),
            make_v_rule(300.0, 100.0, 184.0),
            make_v_rule(432.0, 100.0, 184.0),
        ],
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[ruled_page], &CancellationToken::new()).expect("reconstruct");
    assert_eq!(doc.blocks.len(), 1);
    let DocBlock::Table(tbl) = &doc.blocks[0] else {
        panic!("expected ruled table, got {:?}", doc.blocks);
    };
    assert!(tbl.ruled);
    assert_eq!(tbl.rows.len(), 3);
    assert_eq!(tbl.rows[0].cells[0].col_span, 2);
    assert_eq!(
        tbl.rows[0].cells[0].v_merge,
        Some(super::DocTableVMerge::Restart)
    );
    assert_eq!(tbl.rows[1].cells[0].col_span, 2);
    assert_eq!(
        tbl.rows[1].cells[0].v_merge,
        Some(super::DocTableVMerge::Continue)
    );
    assert_eq!(tbl.rows[0].cells[0].paragraphs[0].runs[0].text, "2x2Block");

    // 2) Borderless table with left-aligned header over right-aligned numeric column.
    let borderless_page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            // Left-aligned header over right-aligned column 2 (x: 420..460 vs body x1=470)
            make_span("Item", 72.0, 100.0, 120.0, 11.0, true),
            make_span("Code", 220.0, 250.0, 120.0, 11.0, true),
            make_span("Cost", 418.0, 446.0, 120.0, 11.0, true),
            make_span("Desk", 72.0, 104.0, 140.0, 11.0, false),
            make_span("A10", 220.0, 242.0, 140.0, 11.0, false),
            make_span("$12.00", 434.0, 470.0, 140.0, 11.0, false),
            make_span("Chair", 72.0, 106.0, 160.0, 11.0, false),
            make_span("B20", 220.0, 242.0, 160.0, 11.0, false),
            make_span("$1,250.00", 418.0, 470.0, 160.0, 11.0, false),
        ],
        rules: Vec::new(),
        images: Vec::new(),
    };
    let doc2 =
        reconstruct_document(&[borderless_page], &CancellationToken::new()).expect("borderless");
    assert_eq!(doc2.blocks.len(), 1);
    let DocBlock::Table(tbl2) = &doc2.blocks[0] else {
        panic!("expected borderless table, got {:?}", doc2.blocks);
    };
    assert!(!tbl2.ruled);
    assert_eq!(tbl2.rows.len(), 3);
    assert_eq!(tbl2.rows[0].cells[2].paragraphs[0].runs[0].text, "Cost");
    assert_eq!(
        tbl2.rows[2].cells[2].paragraphs[0].runs[0].text,
        "$1,250.00"
    );
    assert_eq!(tbl2.rows[2].cells[2].paragraphs[0].align, Some("right"));
}

#[test]
fn reconstructs_subtable_inside_two_column_prose_and_bounds_massive_rule_crossing() {
    // 1) Left prose column contains prose + 3-col borderless sub-table; right column has prose.
    let mut spans = vec![
        make_span(
            "Left column intro prose line.",
            50.0,
            260.0,
            80.0,
            11.0,
            false,
        ),
        make_span(
            "Left column second intro line.",
            50.0,
            260.0,
            96.0,
            11.0,
            false,
        ),
        make_span("K1", 50.0, 80.0, 124.0, 11.0, false),
        make_span("V1", 130.0, 160.0, 124.0, 11.0, false),
        make_span("N1", 210.0, 240.0, 124.0, 11.0, false),
        make_span("K2", 50.0, 80.0, 142.0, 11.0, false),
        make_span("V2", 130.0, 160.0, 142.0, 11.0, false),
        make_span("N2", 210.0, 240.0, 142.0, 11.0, false),
        make_span(
            "Left column closing prose line.",
            50.0,
            260.0,
            172.0,
            11.0,
            false,
        ),
    ];
    for r in 0..7 {
        spans.push(make_span(
            &format!("Right prose line {r} stays separate."),
            340.0,
            550.0,
            80.0 + f64::from(r) * 16.0,
            11.0,
            false,
        ));
    }
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans,
        rules: Vec::new(),
        images: Vec::new(),
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let tables: Vec<_> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            DocBlock::Table(t) => Some(t),
            _ => None,
        })
        .collect();
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].col_widths_pt.len(), 3);
    assert_eq!(tables[0].rows.len(), 2);

    // 2) Pathological 400x400 crossing rules (160,000 potential pairs) stay fast and bounded.
    let mut dense_rules = Vec::with_capacity(800);
    for i in 0..400 {
        let coord = 20.0 + f64::from(i) * 1.6;
        dense_rules.push(make_h_rule(20.0, 660.0, coord));
        dense_rules.push(make_v_rule(coord, 20.0, 660.0));
    }
    let dense_page = ExtractedPage {
        page_index: 0,
        width_pt: 700.0,
        height_pt: 700.0,
        spans: vec![make_span("Still alive", 40.0, 120.0, 680.0, 11.0, false)],
        rules: dense_rules,
        images: Vec::new(),
    };
    let started = std::time::Instant::now();
    let dense_doc =
        reconstruct_document(&[dense_page], &CancellationToken::new()).expect("dense rules");
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    assert!(
        dense_doc
            .warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss)
    );
}

#[test]
fn borderless_table_exceeding_max_pdf_table_grid_emits_single_warning_and_no_truncated_tail() {
    let row_count = 1_500_usize; // 3 * 1_500 = 4_500 > MAX_PDF_TABLE_GRID (4_096)
    const { assert!(3 * 1_500 > MAX_PDF_TABLE_GRID) };
    let mut spans = Vec::with_capacity(row_count * 3 + 1);
    for r in 0..row_count {
        let y = 60.0 + (r as f64) * 14.0;
        spans.push(make_span(&format!("A{r}"), 60.0, 100.0, y, 10.0, false));
        spans.push(make_span(&format!("B{r}"), 220.0, 260.0, y, 10.0, false));
        spans.push(make_span(&format!("C{r}"), 380.0, 420.0, y, 10.0, false));
    }
    let tail_y = 60.0 + (row_count as f64) * 14.0 + 40.0;
    spans.push(make_span(
        "After oversized borderless table",
        60.0,
        280.0,
        tail_y,
        11.0,
        false,
    ));

    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: tail_y + 60.0,
        spans,
        rules: Vec::new(),
        images: Vec::new(),
    };

    let started = std::time::Instant::now();
    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "oversized borderless scan took too long: {:?}",
        started.elapsed()
    );

    let loss_warnings: Vec<_> = doc
        .warnings
        .iter()
        .filter(|w| w.kind == ImportWarningKind::Loss)
        .collect();
    assert_eq!(
        loss_warnings.len(),
        1,
        "expected exactly 1 Loss warning, got {loss_warnings:?}"
    );
    assert!(
        loss_warnings[0].message.contains("MAX_PDF_TABLE_GRID"),
        "unexpected warning message: {:?}",
        loss_warnings[0]
    );

    let table_count = doc
        .blocks
        .iter()
        .filter(|b| matches!(b, DocBlock::Table(_)))
        .count();
    assert_eq!(
        table_count, 0,
        "must not emit truncated suffix table past MAX_PDF_TABLE_GRID"
    );
    let has_tail = doc.blocks.iter().any(|b| match b {
        DocBlock::Paragraph(p) => p
            .runs
            .iter()
            .map(|r| r.text.as_str())
            .collect::<String>()
            .contains("After oversized borderless table"),
        _ => false,
    });
    assert!(has_tail, "surviving tail paragraph missing");
}

#[test]
fn tall_three_column_left_aligned_prose_emits_zero_tables() {
    let rows = 28_usize; // y from 60 to 60 + 27*23 = 681 => band_height >= 621 >= 0.70 * 792
    let mut spans = Vec::with_capacity(rows * 3);
    for r in 0..rows {
        let y = 60.0 + (r as f64) * 23.0;
        spans.push(make_span(
            &format!("First prose column sentence row {r} flows down page."),
            45.0,
            195.0,
            y,
            10.0,
            false,
        ));
        spans.push(make_span(
            &format!("Second prose column sentence row {r} flows down page."),
            225.0,
            375.0,
            y,
            10.0,
            false,
        ));
        spans.push(make_span(
            &format!("Third prose column sentence row {r} flows down page."),
            405.0,
            555.0,
            y,
            10.0,
            false,
        ));
    }

    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans,
        rules: Vec::new(),
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let table_count = doc
        .blocks
        .iter()
        .filter(|b| matches!(b, DocBlock::Table(_)))
        .count();
    assert_eq!(
        table_count, 0,
        "tall 3-column prose must emit zero tables anywhere (including bottom tail)"
    );
}

#[test]
fn reconstructs_open_sided_ruled_tables_with_three_columns_and_three_rows() {
    // A) Export a .docx 3x3 table with top/bottom/insideH/insideV and omitted left/right outer borders.
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Open-sided intro text.</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr>
                    <w:tblW w:w="8640" w:type="dxa"/>
                    <w:tblBorders>
                      <w:top w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:left w:val="nil"/>
                      <w:bottom w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:right w:val="nil"/>
                      <w:insideH w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:insideV w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                    </w:tblBorders>
                  </w:tblPr>
                  <w:tblGrid>
                    <w:gridCol w:w="2880"/>
                    <w:gridCol w:w="2880"/>
                    <w:gridCol w:w="2880"/>
                  </w:tblGrid>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>LeftH</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>MidH</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>RightH</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Left1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Mid1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Right1</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Left2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Mid2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Right2</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Open-sided outro text.</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
    );

    let pkg = build_docx_package(&doc_xml);
    let registry = FormatRegistry::with_builtin_codecs();
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let pdf = registry
        .export_bytes(&FormatId::Pdf, &ctx, &ExportOptions::default())
        .expect("export open-sided table pdf");
    let imported = registry
        .import_bytes(&FormatId::Pdf, &pdf.bytes, &ImportOptions::default())
        .expect("import open-sided table pdf");
    let root = &imported.package.main_part().root;

    let mut tables = Vec::new();
    collect_kind(root, NodeKind::Table, &mut tables);
    assert_eq!(tables.len(), 1, "expected 1 open-sided table");
    let rows = table_rows(tables[0]);
    assert_eq!(rows.len(), 3, "expected 3 rows");
    let expected = [
        ["LeftH", "MidH", "RightH"],
        ["Left1", "Mid1", "Right1"],
        ["Left2", "Mid2", "Right2"],
    ];
    let mut all_cells = Vec::new();
    for (r_idx, row_el) in rows.iter().enumerate() {
        let cells = row_cells(row_el);
        assert_eq!(cells.len(), 3, "row {r_idx} expected 3 cells");
        for (c_idx, cell) in cells.iter().enumerate() {
            let txt = cell_text(cell);
            assert_eq!(txt.trim(), expected[r_idx][c_idx]);
            all_cells.push(txt);
        }
    }
    let body_paras = body_direct_paragraph_texts(root);
    for token in expected.into_iter().flatten() {
        let in_body: usize = body_paras.iter().map(|p| p.matches(token).count()).sum();
        let in_cells: usize = all_cells.iter().map(|c| c.matches(token).count()).sum();
        assert_eq!(
            in_body, 0,
            "outer/inner cell {token} leaked to body: {body_paras:?}"
        );
        assert_eq!(in_cells, 1, "cell {token} count mismatch");
    }

    // B) Gridlines-only 3x3 table (insideH + insideV only, zero outer borders).
    let grid_only_page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("G00", 80.0, 120.0, 114.0, 11.0, false),
            make_span("G01", 200.0, 240.0, 114.0, 11.0, false),
            make_span("G02", 320.0, 360.0, 114.0, 11.0, false),
            make_span("G10", 80.0, 120.0, 144.0, 11.0, false),
            make_span("G11", 200.0, 240.0, 144.0, 11.0, false),
            make_span("G12", 320.0, 360.0, 144.0, 11.0, false),
            make_span("G20", 80.0, 120.0, 174.0, 11.0, false),
            make_span("G21", 200.0, 240.0, 174.0, 11.0, false),
            make_span("G22", 320.0, 360.0, 174.0, 11.0, false),
        ],
        rules: vec![
            make_h_rule(72.0, 432.0, 130.0),
            make_h_rule(72.0, 432.0, 160.0),
            make_v_rule(192.0, 100.0, 190.0),
            make_v_rule(312.0, 100.0, 190.0),
        ],
        images: Vec::new(),
    };
    let grid_doc =
        reconstruct_document(&[grid_only_page], &CancellationToken::new()).expect("grid-only");
    assert_eq!(grid_doc.blocks.len(), 1);
    let DocBlock::Table(grid_tbl) = &grid_doc.blocks[0] else {
        panic!("expected 3x3 grid-only table, got {:?}", grid_doc.blocks);
    };
    assert_eq!(grid_tbl.col_widths_pt.len(), 3);
    assert_eq!(grid_tbl.rows.len(), 3);
    assert_eq!(grid_tbl.rows[0].cells[0].paragraphs[0].runs[0].text, "G00");
    assert_eq!(grid_tbl.rows[2].cells[2].paragraphs[0].runs[0].text, "G22");
}
