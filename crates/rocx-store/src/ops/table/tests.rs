use std::sync::Arc;

use rocx_contracts::{NodeId, ResourceLimits};

use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::{TableBorderEdge, TableBorderWrite, TreeDocOp, find_element_in_part};
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::store::TreeDocumentStore;
use crate::tree::{NodeKind, OoxmlElement, OoxmlNode};

fn fixture_pkg(doc_xml: &str) -> OoxmlPackage {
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
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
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
    .expect("zip fixture");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open fixture")
        .0
}

fn table_rows(tbl: &OoxmlElement) -> Vec<&Arc<OoxmlElement>> {
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .collect()
}

fn row_cells(tr: &OoxmlElement) -> Vec<&Arc<OoxmlElement>> {
    tr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell)
        .collect()
}

fn cell_vmerge_val(tc: &OoxmlElement) -> Option<Option<&str>> {
    let tc_pr = tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))?;
    let vm = tc_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("vMerge"))?;
    Some(vm.wml_attr("val"))
}

fn collect_text(elem: &OoxmlElement, out: &mut String) {
    for child in &elem.children {
        match child {
            OoxmlNode::Text(t) => out.push_str(t.value.as_ref()),
            OoxmlNode::Element(e) => collect_text(e, out),
        }
    }
}

mod convert_text_table;
mod delete_row_col;

#[test]
fn table_matrix_rejects_excessive_grid_span_column_bomb() {
    let mut cells = String::new();
    for _ in 0..4 {
        cells.push_str(r#"<w:tc><w:tcPr><w:gridSpan w:val="1024"/></w:tcPr><w:p/></w:tc>"#);
    }
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:tbl><w:tr>{cells}</w:tr></w:tbl></w:body></w:document>"#
    );
    let pkg = fixture_pkg(&doc_xml);
    let tbl = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .and_then(|b| {
            b.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.kind == NodeKind::Table)
        })
        .expect("table element");
    let err = super::TableMatrix::from_table(tbl).expect_err("must reject excessive gridSpan sum");
    assert!(matches!(err, StoreRejection::InvalidOperation(_)));
}
