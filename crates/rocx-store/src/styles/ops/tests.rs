use rocx_contracts::{PartId, ResourceLimits};

use super::{StyleOp, StylePatch, TableStylePatch, import_styles_from_template, styles_part};
use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_HEADER, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
    write_zip_deterministic,
};
use crate::ops::{
    OoxmlProperty, TableBorderEdge, TableBorderWrite, TableCellVerticalAlignment, WmlBuilder,
};
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::package_edit::ensure_part;
use crate::store::{ImpactClass, StoryScope, TransactionOptions, TreeDocOp, TreePackageStore};
use crate::styles::{
    StyleDefinition, StyleKind, TableStyleRegion, get_style, list_styles, resolve_style_chain,
};
use crate::tree::{NodeIdAllocator, NodeKind, OoxmlNode};
use crate::{
    LatentStyleException, LatentStylesSpec, read_latent_styles, remove_latent_style_exception,
    upsert_latent_style_exception, write_latent_styles,
};

fn assert_d9_roundtrip(pkg: &OoxmlPackage) {
    let bytes = pkg.to_bytes().expect("serialize package");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reopen package");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    for (part_id, part) in pkg.parts() {
        let reopened_part = reopened
            .part(part_id)
            .expect("reopened package missing modeled part");
        assert_eq!(
            canonical_ooxml_fingerprint(part),
            canonical_ooxml_fingerprint(reopened_part),
            "fingerprint mismatch for {}",
            part_id.as_str()
        );
    }
    assert_eq!(
        diff_semantic_digests(&semantic_digest(pkg), &semantic_digest(&reopened)),
        Vec::new()
    );
}

fn build_rich_package() -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>
                <Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/>
                <Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>
                <Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/>
                <Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>
                <Relationship Id="rId4" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>
                <Relationship Id="rId5" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>
                <Relationship Id="rId6" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>
                <Relationship Id="rId7" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>
            </Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <w:body>
                    <w:p><w:pPr><w:pStyle w:val="CorpHeading"/></w:pPr><w:r><w:rPr><w:rStyle w:val="CorpChar"/></w:rPr><w:t>Body Title</w:t></w:r></w:p>
                    <w:tbl><w:tblPr><w:tblStyle w:val="CorpTable"/></w:tblPr><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    <w:sectPr><w:headerReference w:type="default" r:id="rId3"/><w:footerReference w:type="default" r:id="rId4"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let header_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:pPr><w:pStyle w:val="CorpHeading"/></w:pPr><w:r><w:t>Header</w:t></w:r></w:p></w:hdr>"#
    );
    let footer_xml = format!(
        r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:pPr><w:pStyle w:val="CorpHeading"/></w:pPr><w:r><w:t>Footer</w:t></w:r></w:p></w:ftr>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:pPr><w:pStyle w:val="CorpHeading"/></w:pPr><w:r><w:t>Fn</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:pPr><w:pStyle w:val="CorpHeading"/></w:pPr><w:r><w:t>En</w:t></w:r></w:p></w:endnote></w:endnotes>"#
    );
    let numbering_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:pStyle w:val="CorpHeading"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>
                <w:style w:type="character" w:customStyle="1" w:styleId="CorpChar"><w:name w:val="Corp Char"/></w:style>
                <w:style w:type="table" w:customStyle="1" w:styleId="CorpTable"><w:name w:val="Corp Table"/><w:tblPr><w:tblBorders/></w:tblPr></w:style>
            </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/header1.xml".to_owned(), header_xml.as_bytes()),
        ("word/footer1.xml".to_owned(), footer_xml.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
        ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
        ("word/numbering.xml".to_owned(), numbering_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .expect("zip fixture");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open rich fixture")
        .0
}

fn build_styles_less_package() -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>No styles yet</w:t></w:r></w:p></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open")
        .0
}

fn inject_personal_into_style(pkg: &OoxmlPackage, style_id: &str) -> OoxmlPackage {
    let styles_id = PartId::new("word/styles.xml").unwrap();
    let mut p = pkg.clone();
    let mut part = p.part(&styles_id).unwrap().clone();
    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);
    let next_children: Vec<OoxmlNode> = part
        .root
        .children
        .iter()
        .map(|c| {
            let Some(se) = c.as_element() else {
                return c.clone();
            };
            if se.is_wml("style") && se.wml_attr("styleId") == Some(style_id) {
                let mut sc = se.children.to_vec();
                let personal =
                    builder.generic_wml(alloc.alloc(), "personal", Vec::new(), Vec::new());
                let pos = sc
                    .iter()
                    .position(|n| n.as_element().is_some_and(|e| e.is_wml("pPr")))
                    .unwrap_or(sc.len());
                sc.insert(pos, OoxmlNode::Element(personal));
                OoxmlNode::Element(se.with_children(sc))
            } else {
                c.clone()
            }
        })
        .collect();
    part.root = part.root.with_children(next_children);
    ensure_part(&mut p, part).unwrap();
    p
}

fn assert_parts_rekeyed(pkg: &OoxmlPackage, old_id: &str, new_id: &str) {
    for part_name in [
        "word/document.xml",
        "word/header1.xml",
        "word/footer1.xml",
        "word/footnotes.xml",
        "word/endnotes.xml",
        "word/numbering.xml",
    ] {
        let part = pkg.part(&PartId::new(part_name).unwrap()).unwrap();
        let xml = crate::serialize::serialize_ooxml_part(part).unwrap();
        let xml_str = std::str::from_utf8(&xml).unwrap();
        assert!(
            xml_str.contains(new_id) && !xml_str.contains(old_id),
            "{part_name} must re-key {old_id} -> {new_id}"
        );
    }
}

mod circular_style_based;
mod multilevel_style_links;
