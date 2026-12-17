use rocx_contracts::{NodeId, PartId, ResourceLimits};

use super::{
    HeaderFooterKind, HeaderFooterType, HistoryGroup, ImpactClass, LifecycleOp, ListKind, NoteKind,
    NoteNumberFormat, NotePosition, NoteRestartRule, OoxmlProperty, PageOrientation,
    SectionBreakType, StoryScope, TableAlignment, TableBorderEdge, TableBorderWrite,
    TableCellVerticalAlignment, TableRowHeightRule, TransactionOptions, TreeDocOp,
    TreeDocumentStore, TreePackageStore, WatermarkSpec,
};
use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
    CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, REL_TYPE_HEADER, REL_TYPE_NUMBERING,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::opc::{
    CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES, REL_TYPE_ENDNOTES,
    REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK, TargetMode,
};
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::revision_view::project_final_paragraph_text;
use crate::revision_view::{DocumentProtectionEdit, read_document_protection};
use crate::tree::OoxmlNode;

fn build_fixture_package(doc_xml: &str, settings_xml: Option<&str>) -> OoxmlPackage {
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
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="character" w:styleId="HighlightStyle"><w:name w:val="HighlightStyle"/></w:style></w:styles>"#
    );
    let default_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let settings = settings_xml.unwrap_or(&default_settings);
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

fn cell_ids_in_table(tbl: &crate::tree::OoxmlElement) -> Vec<Vec<NodeId>> {
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == crate::tree::NodeKind::TableRow)
        .map(|tr| {
            tr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|c| c.kind == crate::tree::NodeKind::TableCell)
                .map(|c| c.id)
                .collect()
        })
        .collect()
}

mod enforces_protection_content;
mod phase1_refuses_edits;
mod table_ops_edit;
