use rocx_contracts::{PartId, ResourceLimits};

use super::{diff_semantic_digests, semantic_digest};
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, REL_TYPE_OFFICE_DOCUMENT,
    write_zip_deterministic,
};
use crate::package::OoxmlPackage;

fn zip_with_body_and_png(body_xml: &str, rsid: &str, png_bytes: &[u8]) -> Vec<u8> {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="png" ContentType="image/png"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body w:rsidR="{rsid}">{body_xml}</w:body></w:document>"#
    );
    write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/media/pic.png".to_owned(), png_bytes),
    ])
    .unwrap()
}

#[test]
fn semantic_digest_ignores_whitespace_formatting_inside_properties() {
    let png = b"\x89PNG\r\n\x1a\n";
    let pretty = "<w:p><w:pPr>\n\t<w:numPr>\n\t\t<w:ilvl w:val=\"0\"/>\n\t\t<w:numId w:val=\"1\"/>\n\t</w:numPr>\n</w:pPr><w:r><w:t>Item</w:t></w:r></w:p>";
    let compact = r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item</w:t></w:r></w:p>"#;
    let other_level = r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item</w:t></w:r></w:p>"#;
    let digest_of = |body: &str| {
        let zip = zip_with_body_and_png(body, "00112233", png);
        semantic_digest(
            &OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
                .unwrap()
                .0,
        )
    };

    assert!(diff_semantic_digests(&digest_of(pretty), &digest_of(compact)).is_empty());
    assert!(!diff_semantic_digests(&digest_of(compact), &digest_of(other_level)).is_empty());
}

#[test]
fn semantic_digest_detects_table_flattening_and_ignores_rsid_noise() {
    let png = b"\x89PNG\r\n\x1a\nRAW_BINARY_PAYLOAD";
    let tbl_body = r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p w:rsidR="00112233"><w:r w:rsidR="00112233"><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>"#;
    let flat_body = r#"<w:p w:rsidR="00112233"><w:r><w:t>Cell</w:t></w:r></w:p><w:p/>"#;

    let (pkg_tbl, _) = OoxmlPackage::from_bytes(
        &zip_with_body_and_png(tbl_body, "00112233", png),
        &ResourceLimits::DEFAULT,
    )
    .unwrap();
    let (pkg_rsid, _) = OoxmlPackage::from_bytes(
        &zip_with_body_and_png(tbl_body, "00998877", png),
        &ResourceLimits::DEFAULT,
    )
    .unwrap();
    let (pkg_flat, _) = OoxmlPackage::from_bytes(
        &zip_with_body_and_png(flat_body, "00112233", png),
        &ResourceLimits::DEFAULT,
    )
    .unwrap();

    let digest_tbl = semantic_digest(&pkg_tbl);
    assert!(diff_semantic_digests(&digest_tbl, &semantic_digest(&pkg_rsid)).is_empty());
    assert!(!diff_semantic_digests(&digest_tbl, &semantic_digest(&pkg_flat)).is_empty());

    let saved = pkg_tbl.to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(
        reopened
            .raw_parts()
            .get(&PartId::new("word/media/pic.png").unwrap())
            .map(Vec::as_slice),
        Some(png.as_slice())
    );
}
