use rocx_contracts::ResourceLimits;
use rocx_store::{
    MC_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, WML_NS,
    WPS_NS, write_zip_deterministic,
};

use crate::odt::export::export_document_to_odt;
use crate::{ExportContext, ExportOptions};

#[test]
fn odt_story_export_evaluates_choice_requires_and_process_content() {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:wps="{WPS_NS}" xmlns:ext="urn:example:ext" xmlns:qual="urn:example:qual"
  mc:Ignorable="ext qual" mc:ProcessContent="ext:* qual:keep">
  <w:body>
    <ext:blockWrap>
      <w:p>
        <ext:inline><w:r><w:t>OdtWild</w:t></w:r></ext:inline>
        <qual:keep><w:r><w:t>OdtQual</w:t></w:r></qual:keep>
        <qual:drop><w:r><w:t>OdtDrop</w:t></w:r></qual:drop>
        <mc:AlternateContent>
          <mc:Choice Requires="ext"><w:r><w:t>OdtBadChoice</w:t></w:r></mc:Choice>
          <mc:Choice Requires="wps"><w:r><w:t>OdtGoodChoice</w:t></w:r></mc:Choice>
          <mc:Fallback><w:r><w:t>OdtUnusedFallback</w:t></w:r></mc:Fallback>
        </mc:AlternateContent>
        <mc:AlternateContent>
          <mc:Choice Requires="ext"><w:r><w:t>OdtHidden</w:t></w:r></mc:Choice>
          <mc:Fallback><w:r><w:t>OdtUsedFallback</w:t></w:r></mc:Fallback>
        </mc:AlternateContent>
      </w:p>
    </ext:blockWrap>
  </w:body>
</w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let artifact = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("odt export");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(artifact.bytes)).unwrap();
    let mut content_xml = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("content.xml").unwrap(),
        &mut content_xml,
    )
    .unwrap();
    assert!(content_xml.contains("OdtWild"), "{content_xml}");
    assert!(content_xml.contains("OdtQual"), "{content_xml}");
    assert!(content_xml.contains("OdtGoodChoice"), "{content_xml}");
    assert!(content_xml.contains("OdtUsedFallback"), "{content_xml}");
    assert!(!content_xml.contains("OdtDrop"), "{content_xml}");
    assert!(!content_xml.contains("OdtBadChoice"), "{content_xml}");
    assert!(!content_xml.contains("OdtUnusedFallback"), "{content_xml}");
    assert!(!content_xml.contains("OdtHidden"), "{content_xml}");
}

#[test]
fn odt_story_export_propagates_ancestor_and_wrapper_mce_scopes() {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}">
  <w:body xmlns:bext="urn:example:body-ext" mc:Ignorable="bext" mc:ProcessContent="bext:*">
    <w:sdt xmlns:sdtext="urn:example:sdt-ext" mc:Ignorable="sdtext" mc:ProcessContent="sdtext:*">
      <w:sdtContent>
        <w:ins w:id="1" w:author="Tester" xmlns:insext="urn:example:ins-ext" mc:Ignorable="insext" mc:ProcessContent="insext:*">
          <w:p>
            <bext:wrap><sdtext:wrap><insext:wrap>
              <mc:AlternateContent xmlns:inner="urn:example:inner" mc:Ignorable="inner" mc:ProcessContent="inner:*">
                <mc:Choice Requires="w">
                  <inner:box><w:hyperlink w:anchor="bm1"><inner:inlink><w:r><w:t>OdtWrapperScope</w:t></w:r></inner:inlink></w:hyperlink></inner:box>
                </mc:Choice>
              </mc:AlternateContent>
            </insext:wrap></sdtext:wrap></bext:wrap>
          </w:p>
        </w:ins>
      </w:sdtContent>
    </w:sdt>
    <w:tbl>
      <w:tr>
        <w:tc>
          <w:p>
            <bext:cellWrap>
              <mc:AlternateContent xmlns:cellinner="urn:example:cell-inner" mc:Ignorable="cellinner" mc:ProcessContent="cellinner:*">
                <mc:Choice Requires="w">
                  <cellinner:box><w:r><w:t>OdtCellScope</w:t></w:r></cellinner:box>
                </mc:Choice>
              </mc:AlternateContent>
            </bext:cellWrap>
          </w:p>
        </w:tc>
      </w:tr>
    </w:tbl>
  </w:body>
</w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let artifact = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("odt export");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(artifact.bytes)).unwrap();
    let mut content_xml = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("content.xml").unwrap(),
        &mut content_xml,
    )
    .unwrap();
    assert!(content_xml.contains("OdtWrapperScope"), "{content_xml}");
    assert!(content_xml.contains("OdtCellScope"), "{content_xml}");
}
