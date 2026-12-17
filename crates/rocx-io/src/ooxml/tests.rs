use std::path::Path;

use rocx_contracts::{EngineError, ImportWarningKind, PartId, ResourceLimits};
use rocx_store::{
    HeaderFooterKind, HeaderFooterType, LifecycleOp, NoteKind, OoxmlNode, OoxmlPackage,
    OoxmlProperty, PackageKind, REL_TYPE_ATTACHED_TEMPLATE, StoryScope, StyleDefinition, StyleKind,
    StyleOp, TransactionOptions, TreeDocOp, TreePackageStore, canonical_ooxml_fingerprint,
    diff_semantic_digests, ensure_raw_part, inspect_attached_template, semantic_digest,
    settings_part_id,
};

use super::{DocmCodec, DocxCodec, DotmCodec, DotxCodec};
use crate::{
    CancellationToken, CodecCapabilities, DocumentExporter, DocumentImporter, ExportContext,
    ExportOptions, FormatId, FormatRegistry, ImportOptions, IoError, OoxmlExportConformance,
    TemplateOpenMode,
};

const TINY_PNG_BYTES: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

const OLE2_HEADER: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00, 0x00];

fn export_ctx(package: &OoxmlPackage) -> ExportContext<'_> {
    ExportContext {
        package,
        layout: None,
        fonts: None,
    }
}

fn build_multipart_package(kind: PackageKind) -> OoxmlPackage {
    let base = match kind {
        PackageKind::Document => OoxmlPackage::new_blank(),
        PackageKind::Template => OoxmlPackage::new_blank_template(),
        PackageKind::MacroDocument => OoxmlPackage::new_blank_macro_document(),
        PackageKind::MacroTemplate => OoxmlPackage::new_blank_macro_template(),
    };
    let mut store = TreePackageStore::new(base);
    let p0 = store.body().index().paragraphs()[0];

    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Multi-part body paragraph".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert body text");

    let mut custom_style = StyleDefinition::new(StyleKind::Paragraph, "Callout", "Callout");
    custom_style.based_on = Some("Normal".to_owned());
    custom_style.r_pr = vec![
        OoxmlProperty::flag("b"),
        OoxmlProperty::val("color", "1F4E79"),
    ];
    store
        .apply_style_op(StyleOp::CreateStyle(custom_style))
        .expect("create style");

    let hf_change = store
        .apply_lifecycle_op(
            &LifecycleOp::CreateHeaderFooter {
                section_index: 0,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .expect("create header");
    let header_scope = hf_change.story.expect("header scope");
    let header_p0 = store
        .story_store(header_scope.clone())
        .expect("open header story")
        .index()
        .paragraphs()[0];
    store
        .transact_story(
            header_scope,
            [TreeDocOp::InsertText {
                paragraph_id: header_p0,
                offset: 0,
                text: "Header Banner".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit header text");

    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertNote {
                note_kind: NoteKind::Footnote,
                paragraph_id: p0,
                offset: 5,
                text: "Footnote detail".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert footnote");

    let mut pkg = store.snapshot();
    let media_id = PartId::new("word/media/tiny.png").expect("valid media part id");
    ensure_raw_part(&mut pkg, media_id, "image/png", TINY_PNG_BYTES.to_vec())
        .expect("attach raw png part");
    pkg
}

fn has_attached_template_element(pkg: &OoxmlPackage) -> bool {
    let Some(settings_id) = settings_part_id(pkg) else {
        return false;
    };
    let Some(settings_part) = pkg.part(&settings_id) else {
        return false;
    };
    settings_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|elem| elem.is_wml("attachedTemplate"))
}

fn build_legacy_transitional_fixture() -> Vec<u8> {
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let trans_root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let trans_doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let trans_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:tbl>
                        <w:tblPr><w:tblLook w:val="04A0"/></w:tblPr>
                        <w:tr><w:tc><w:p>
                            <w:ins w:id="1" w:author="Editor" w:date="2026-06-01 12:30:00">
                                <w:r><w:t>Hello Strict</w:t></w:r>
                            </w:ins>
                        </w:p></w:tc></w:tr>
                    </w:tbl>
                </w:body>
            </w:document>"#
    );
    let trans_styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let trans_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:writeProtection w:edit="readOnly" w:enforcement="1" w:cryptAlgorithmClass="hash" w:hash="abcd=="/></w:settings>"#
    );
    write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), trans_root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            trans_doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), trans_doc.as_bytes()),
        ("word/styles.xml".to_owned(), trans_styles.as_bytes()),
        ("word/settings.xml".to_owned(), trans_settings.as_bytes()),
    ])
    .unwrap()
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;

    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn attach_inert_macro_and_activex_parts(pkg: &mut OoxmlPackage) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    use rocx_store::{
        CONTENT_TYPE_ACTIVEX_BIN, CONTENT_TYPE_ACTIVEX_XML, CONTENT_TYPE_VBA_DATA,
        CONTENT_TYPE_VBA_PROJECT, REL_TYPE_ACTIVEX_CONTROL_BINARY, REL_TYPE_CONTROL,
        REL_TYPE_VBA_DATA, REL_TYPE_VBA_PROJECT, TargetMode, add_relationship, ensure_part,
        read_xml_bounded,
    };

    let vba_bytes = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1INERT_VBA_PROJECT".to_vec();
    let activex_bin = b"\xD0\xCF\x11\xE0INERT_ACTIVEX_BIN".to_vec();
    let vba_data_xml = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><wne:vbaSuppData xmlns:wne="http://schemas.microsoft.com/office/word/2006/wordml"/>"#;
    let activex_xml = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><ax:ocx xmlns:ax="http://schemas.microsoft.com/office/2006/activeX" ax:classid="{8BD21D10-EC42-11CE-9E0D-00AA006002F3}"/>"#;

    let main_id = pkg.main_part_id().clone();
    let vba_id = PartId::new("word/vbaProject.bin").unwrap();
    let vba_data_id = PartId::new("word/vbaData.xml").unwrap();
    let ax_xml_id = PartId::new("word/activeX/activeX1.xml").unwrap();
    let ax_bin_id = PartId::new("word/activeX/activeX1.bin").unwrap();

    ensure_raw_part(
        pkg,
        vba_id.clone(),
        CONTENT_TYPE_VBA_PROJECT,
        vba_bytes.clone(),
    )
    .unwrap();
    ensure_raw_part(
        pkg,
        ax_bin_id.clone(),
        CONTENT_TYPE_ACTIVEX_BIN,
        activex_bin.clone(),
    )
    .unwrap();

    let mut wc = rocx_store::WarningCollector::new(16);
    let raw_vba_data = read_xml_bounded(vba_data_xml, &ResourceLimits::DEFAULT).unwrap();
    let vba_data_part = rocx_store::build_ooxml_part(
        vba_data_id.clone(),
        CONTENT_TYPE_VBA_DATA,
        &raw_vba_data,
        &mut wc,
    )
    .unwrap();
    ensure_part(pkg, vba_data_part).unwrap();

    let raw_ax = read_xml_bounded(activex_xml, &ResourceLimits::DEFAULT).unwrap();
    let ax_part = rocx_store::build_ooxml_part(
        ax_xml_id.clone(),
        CONTENT_TYPE_ACTIVEX_XML,
        &raw_ax,
        &mut wc,
    )
    .unwrap();
    ensure_part(pkg, ax_part).unwrap();

    let _ = add_relationship(
        pkg,
        Some(&main_id),
        REL_TYPE_VBA_PROJECT,
        "vbaProject.bin",
        TargetMode::Internal,
    )
    .unwrap();
    let _ = add_relationship(
        pkg,
        Some(&vba_id),
        REL_TYPE_VBA_DATA,
        "vbaData.xml",
        TargetMode::Internal,
    )
    .unwrap();
    let _ = add_relationship(
        pkg,
        Some(&main_id),
        REL_TYPE_CONTROL,
        "activeX/activeX1.xml",
        TargetMode::Internal,
    )
    .unwrap();
    let _ = add_relationship(
        pkg,
        Some(&ax_xml_id),
        REL_TYPE_ACTIVEX_CONTROL_BINARY,
        "activeX1.bin",
        TargetMode::Internal,
    )
    .unwrap();

    let vba_data_serialized = pkg.part(&vba_data_id).unwrap().root.clone();
    let _ = vba_data_serialized;
    (vba_bytes, activex_bin, activex_xml.to_vec())
}

mod docx_codec_roundtrips;
mod dotm_codec_edit;
