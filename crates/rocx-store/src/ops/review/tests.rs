use std::collections::BTreeSet;

use rocx_contracts::ResourceLimits;

use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::{OoxmlProperty, TreeDocOp, find_element_in_part};
use crate::package::OoxmlPackage;
use crate::revision_view::project_final_paragraph_text;
use crate::store::TreeDocumentStore;
use crate::tree::{NodeKind, OoxmlNode};

fn minimal_store(body_xml: &str) -> TreeDocumentStore {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
    );
    let doc_xml =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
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
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    TreeDocumentStore::new(pkg)
}

fn has_nested_del_inside_ins(elem: &crate::tree::OoxmlElement) -> bool {
    fn walk(node: &crate::tree::OoxmlElement, in_ins: bool) -> bool {
        let now_in_ins = in_ins || node.is_wml("ins");
        if in_ins && (node.is_wml("del") || node.is_wml("delText")) {
            return true;
        }
        node.children.iter().any(|c| match c {
            OoxmlNode::Element(e) => walk(e, now_in_ins),
            OoxmlNode::Text(_) => false,
        })
    }
    walk(elem, false)
}

fn subtree_has_del_by(elem: &crate::tree::OoxmlElement, author: &str) -> bool {
    if elem.kind == NodeKind::RevisionDelete && elem.wml_attr("author") == Some(author) {
        return true;
    }
    elem.children.iter().any(|c| match c {
        OoxmlNode::Element(e) => subtree_has_del_by(e, author),
        OoxmlNode::Text(_) => false,
    })
}

fn protected_store(body_xml: &str, settings_xml: &str) -> TreeDocumentStore {
    use crate::opc::{CONTENT_TYPE_SETTINGS, REL_TYPE_SETTINGS};

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{settings_xml}</w:settings>"#);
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
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    TreeDocumentStore::new(pkg)
}

type CellGridSnapshot = Vec<Vec<(usize, Option<String>, String)>>;

fn collect_tbl_cell_grid_and_text(pkg: &OoxmlPackage) -> (CellGridSnapshot, Vec<i32>) {
    let body = pkg.main_part().root.children[0].as_element().unwrap();
    let tbl = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Table)
        .unwrap();
    let matrix = crate::ops::table::TableMatrix::from_table(tbl).unwrap();
    let rows = matrix
        .rows
        .iter()
        .map(|r| {
            r.cells
                .iter()
                .map(|c| {
                    let vmerge_s = c.vmerge.map(|v| format!("{v:?}"));
                    let txt: String = c
                        .elem
                        .children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .filter(|e| e.kind == NodeKind::Paragraph)
                        .map(|p| crate::revision_view::project_final_paragraph_text(p))
                        .collect::<Vec<_>>()
                        .join("|");
                    (c.col_span, vmerge_s, txt)
                })
                .collect()
        })
        .collect();
    (rows, matrix.grid_widths)
}

mod track_formatting_skips;
mod tracked_same_author;
