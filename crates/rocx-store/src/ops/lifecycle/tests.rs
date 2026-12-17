use rocx_contracts::{PartId, ResourceLimits};

use super::{
    HeaderFooterKind, HeaderFooterType, LifecycleOp, NoteNumberFormat, NotePosition,
    NoteRestartRule, WatermarkSpec,
};
use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, VML_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, CONTENT_TYPE_THEME, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, REL_TYPE_THEME, TargetMode,
    write_zip_deterministic,
};
use crate::ops::TreeDocOp;
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::package_edit::settings_part_id;
use crate::revision_view::DocumentProtectionEdit;
use crate::store::{NoteKind, StoryScope, TransactionOptions, TreePackageStore};
use crate::tree::OoxmlNode;

fn two_section_pkg(sec1_unprotected: bool, forms_enforced: bool) -> OoxmlPackage {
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
    let prot = if forms_enforced {
        r#"<w:documentProtection w:edit="forms" w:enforcement="1"/>"#
    } else {
        ""
    };
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{prot}</w:settings>"#);
    let form_prot = if sec1_unprotected {
        r#"<w:formProt w:val="0"/>"#
    } else {
        ""
    };
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Sec0</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr></w:p>
                <w:p><w:r><w:t>Sec1</w:t></w:r></w:p>
                <w:sectPr>{form_prot}</w:sectPr>
            </w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open")
        .0
}

fn build_rich_existing_theme_store() -> TreePackageStore {
    let a_ns = crate::namespaces::DRAWINGML_NS;
    let ct_xml = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdTheme" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/></Relationships>"#
    );
    let doc_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let custom_theme_xml = format!(
        r#"<a:theme xmlns:a="{a_ns}" name="Existing">
  <a:themeElements>
    <a:clrScheme name="ExistingClr">
      <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
      <a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
      <a:dk2><a:srgbClr val="111111"/></a:dk2>
      <a:lt2><a:srgbClr val="EEEEEE"/></a:lt2>
      <a:accent1><a:srgbClr val="123456"/></a:accent1>
      <a:accent2><a:srgbClr val="234567"/></a:accent2>
      <a:accent3><a:srgbClr val="345678"/></a:accent3>
      <a:accent4><a:srgbClr val="456789"/></a:accent4>
      <a:accent5><a:srgbClr val="56789A"/></a:accent5>
      <a:accent6><a:srgbClr val="6789AB"/></a:accent6>
      <a:hlink><a:srgbClr val="0000FF"/></a:hlink>
      <a:folHlink><a:srgbClr val="800080"/></a:folHlink>
      <a:extLst><a:ext uri="{{11111111-1111-1111-1111-111111111111}}"/></a:extLst>
    </a:clrScheme>
    <a:fontScheme name="ExistingFont">
      <a:majorFont>
        <a:latin typeface="Calibri Light"/>
        <a:ea typeface=""/>
        <a:cs typeface=""/>
        <a:font script="Jpan" typeface="Yu Gothic"/>
      </a:majorFont>
      <a:minorFont>
        <a:latin typeface="Calibri"/>
        <a:ea typeface=""/>
        <a:cs typeface=""/>
      </a:minorFont>
    </a:fontScheme>
    <a:fmtScheme name="KeepFmt"><a:fillStyleLst><a:noFill/></a:fillStyleLst><a:lnStyleLst/><a:effectStyleLst/><a:bgFillStyleLst/></a:fmtScheme>
  </a:themeElements>
  <a:objectDefaults/>
  <a:extraClrSchemeLst><a:extraClrScheme><a:clrScheme name="Alt"/></a:extraClrScheme></a:extraClrSchemeLst>
  <a:extLst><a:ext uri="{{22222222-2222-2222-2222-222222222222}}"/></a:extLst>
</a:theme>"#
    );
    let zip_bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct_xml.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        (
            "word/theme/theme1.xml".to_owned(),
            custom_theme_xml.as_bytes(),
        ),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).unwrap();
    TreePackageStore::new(pkg)
}

mod hyphenation_settings_suppress;
mod mirror_margins_page;
mod unlink_link_previous;
