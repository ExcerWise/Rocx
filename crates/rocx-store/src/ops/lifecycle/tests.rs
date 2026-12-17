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

#[test]
fn unlink_link_previous_undo_history_and_picture_watermark_gc() {
    let mut store = TreePackageStore::new(two_section_pkg(false, false));

    store
        .apply_lifecycle_op(
            &LifecycleOp::CreateHeaderFooter {
                section_index: 0,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .expect("create sec0 header");

    store
        .apply_lifecycle_op(
            &LifecycleOp::UnlinkFromPrevious {
                section_index: 1,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .expect("unlink sec1 header");

    let main_id = store.package().main_part_id().clone();
    let header_rels: Vec<_> = store
        .package()
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_HEADER)
        .map(|r| r.id.clone())
        .collect();
    assert_eq!(header_rels.len(), 2);

    let sec1_scope = StoryScope::HeaderFooter {
        rel_id: header_rels[1].clone(),
    };
    let sec1_p0 = store
        .story_store(sec1_scope.clone())
        .unwrap()
        .index()
        .paragraphs()[0];
    store
        .transact_story(
            sec1_scope.clone(),
            [TreeDocOp::InsertText {
                paragraph_id: sec1_p0,
                offset: 0,
                text: "Sec1Hdr".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit unlinked header");

    // Link back to previous: deletes sec1 header part & rel cleanly.
    let hdr2_part = PartId::new("word/header2.xml").unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::LinkToPrevious {
                section_index: 1,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .expect("link sec1 header back to previous");
    assert!(store.package().part(&hdr2_part).is_none());
    assert!(store.open_story(&sec1_scope).is_none());

    // Multi-step Undo across deleted story store restores header2 AND lets Story undo pop "Sec1Hdr"!
    assert!(store.undo().is_some());
    assert!(store.package().part(&hdr2_part).is_some());
    assert!(store.undo().is_some());
    assert!(store.redo().is_some());
    assert!(store.redo().is_some());
    assert!(store.package().part(&hdr2_part).is_none());

    // Set picture watermark on section 0, then replace with None to verify media GC.
    let tiny_png: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R',
    ];
    // Out-of-bounds scale_pct must reject cleanly.
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetWatermark {
                spec: WatermarkSpec::Picture {
                    image_bytes: tiny_png.clone(),
                    content_type: "image/png".to_owned(),
                    washout: true,
                    scale_pct: Some(5),
                },
                section_index: Some(0),
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetWatermark {
                spec: WatermarkSpec::Picture {
                    image_bytes: tiny_png,
                    content_type: "image/png".to_owned(),
                    washout: true,
                    scale_pct: Some(50),
                },
                section_index: Some(0),
            },
            TransactionOptions::interactive(),
        )
        .expect("set picture watermark");
    let media_part = PartId::new("word/media/image1.png").unwrap();
    let hdr1_part = PartId::new("word/header1.xml").unwrap();
    assert!(store.package().raw_part(&media_part).is_some());
    assert!(
        store
            .package()
            .relationships()
            .for_owner(Some(&hdr1_part))
            .iter()
            .any(|r| r.rel_type == REL_TYPE_IMAGE)
    );

    let saved_pic = store.snapshot().to_bytes().expect("save pic watermark");
    let (reopened_pic, warnings) =
        OoxmlPackage::from_bytes(&saved_pic, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(reopened_pic.main_part())
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(store.package()),
            &semantic_digest(&reopened_pic)
        )
        .is_empty()
    );

    // Clear watermark -> GCs orphaned media part and image rel.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetWatermark {
                spec: WatermarkSpec::None,
                section_index: Some(0),
            },
            TransactionOptions::interactive(),
        )
        .expect("clear watermark");
    assert!(store.package().raw_part(&media_part).is_none());
    assert!(
        store
            .package()
            .relationships()
            .for_owner(Some(&hdr1_part))
            .iter()
            .all(|r| r.rel_type != REL_TYPE_IMAGE)
    );
}

#[test]
fn forms_protection_and_note_properties_work_across_sections_and_settings() {
    let mut store = TreePackageStore::new(two_section_pkg(true, true));
    let sec0_p = store.body().index().paragraphs()[0];
    let sec1_p = store.body().index().paragraphs()[2];

    // Protected section 0 blocks Table/Hyperlink/Bookmark ops AND package lifecycle ops.
    assert_eq!(
        store.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertTable {
                anchor_block_id: sec0_p,
                insert_after: true,
                rows: 2,
                cols: 2,
                column_widths_twips: None,
                style_id: None,
            }],
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        store.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertHyperlink {
                paragraph_id: sec0_p,
                start: 0,
                end: 4,
                url: Some("https://example.com".to_owned()),
                anchor: None,
                tooltip: None,
            }],
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        store.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertBookmark {
                paragraph_id: sec0_p,
                start: 0,
                end: 4,
                name: "BlockedMark".to_owned(),
            }],
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        store.apply_lifecycle_op(
            &LifecycleOp::CreateHeaderFooter {
                section_index: 0,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    );

    // Unprotected section 1 (<w:formProt w:val="0"/>) allows table, link, and bookmark ops.
    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertBookmark {
                    paragraph_id: sec1_p,
                    start: 0,
                    end: 4,
                    name: "AllowedMark".to_owned(),
                },
                TreeDocOp::InsertHyperlink {
                    paragraph_id: sec1_p,
                    start: 0,
                    end: 4,
                    url: Some("https://allowed.example".to_owned()),
                    anchor: None,
                    tooltip: None,
                },
                TreeDocOp::InsertTable {
                    anchor_block_id: sec1_p,
                    insert_after: true,
                    rows: 2,
                    cols: 2,
                    column_widths_twips: None,
                    style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("unprotected forms section permits edits");

    // Unprotect document even while enforced, then verify section-level and settings-level SetNoteProperties.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::None,
                enforced: false,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("unprotect");

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetNoteProperties {
                note_kind: NoteKind::Footnote,
                section_index: Some(0),
                position: Some(NotePosition::BeneathText),
                number_format: Some(NoteNumberFormat::LowerLetter),
                start_at: Some(2),
                restart: Some(NoteRestartRule::EachPage),
            },
            TransactionOptions::interactive(),
        )
        .expect("set section footnotePr");
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetNoteProperties {
                note_kind: NoteKind::Footnote,
                section_index: None,
                position: Some(NotePosition::PageBottom),
                number_format: Some(NoteNumberFormat::Decimal),
                start_at: Some(1),
                restart: Some(NoteRestartRule::Continuous),
            },
            TransactionOptions::interactive(),
        )
        .expect("set settings footnotePr");

    let sid = settings_part_id(store.package()).unwrap();
    assert!(
        store
            .package()
            .part(&sid)
            .unwrap()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("footnotePr"))
    );

    let saved = store.snapshot().to_bytes().expect("save");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(reopened.main_part())
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(store.package()),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );
}

#[test]
fn unlink_from_previous_preserves_non_contiguous_and_custom_rel_ids() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
    );
    let hdr_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId2" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rIdImg1" Type="{REL_TYPE_HYPERLINK}" Target="https://custom-rid.example" TargetMode="External"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let hdr1_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:v="{VML_NS}"><w:p><w:r><w:pict><v:shape id="LogoShape" style="width:10pt;height:10pt"><v:imagedata r:id="rId2"/></v:shape></w:pict></w:r><w:hyperlink r:id="rIdImg1"><w:r><w:t>Site</w:t></w:r></w:hyperlink></w:p></w:hdr>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p><w:r><w:t>Sec0</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:headerReference w:type="default" r:id="rId3"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Sec1</w:t></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let tiny_png: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R',
    ];
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        (
            "word/_rels/header1.xml.rels".to_owned(),
            hdr_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/header1.xml".to_owned(), hdr1_xml.as_bytes()),
        ("word/media/image1.png".to_owned(), &tiny_png),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("open");
    let mut store = TreePackageStore::new(pkg);

    store
        .apply_lifecycle_op(
            &LifecycleOp::UnlinkFromPrevious {
                section_index: 1,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .expect("unlink header with non-contiguous/custom rIds");

    let hdr2_id = PartId::new("word/header2.xml").unwrap();
    let hdr2_rels = store.package().relationships().for_owner(Some(&hdr2_id));
    let rel_img = hdr2_rels
        .iter()
        .find(|r| r.id == "rId2")
        .expect("rId2 must be preserved");
    assert_eq!(rel_img.rel_type, REL_TYPE_IMAGE);
    assert_eq!(
        rel_img.resolved_target.as_ref().map(PartId::as_str),
        Some("word/media/image1.png")
    );

    let rel_link = hdr2_rels
        .iter()
        .find(|r| r.id == "rIdImg1")
        .expect("rIdImg1 must be preserved");
    assert_eq!(rel_link.rel_type, REL_TYPE_HYPERLINK);
    assert_eq!(rel_link.raw_target, "https://custom-rid.example");
    assert_eq!(rel_link.target_mode, TargetMode::External);

    // Verify a new hyperlink inserted in the unlinked header allocates a fresh non-colliding rId.
    let hdr2_scope = StoryScope::HeaderFooter {
        rel_id: store
            .package()
            .relationships()
            .for_owner(Some(store.package().main_part_id()))
            .iter()
            .find(|r| r.raw_target == "header2.xml")
            .unwrap()
            .id
            .clone(),
    };
    let hdr2_p0 = store
        .story_store(hdr2_scope.clone())
        .unwrap()
        .index()
        .paragraphs()[0];
    store
        .transact_story(
            hdr2_scope,
            [
                TreeDocOp::InsertText {
                    paragraph_id: hdr2_p0,
                    offset: 4,
                    text: " More".to_owned(),
                },
                TreeDocOp::InsertHyperlink {
                    paragraph_id: hdr2_p0,
                    start: 5,
                    end: 9,
                    url: Some("https://extra.example".to_owned()),
                    anchor: None,
                    tooltip: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("add non-colliding hyperlink in unlinked header");

    let saved = store.snapshot().to_bytes().expect("save");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(reopened.main_part())
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(store.package()),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );
}

#[test]
fn apply_theme_updates_theme1_xml_preserving_unknown_nodes_and_undoes() {
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    let colors = super::ThemeColorSchemeSpec {
        name: "Facet".to_owned(),
        dk1: "000000".to_owned(),
        lt1: "FFFFFF".to_owned(),
        dk2: "2C3C43".to_owned(),
        lt2: "ECECEC".to_owned(),
        accent1: "90C226".to_owned(),
        accent2: "54A021".to_owned(),
        accent3: "E6B91E".to_owned(),
        accent4: "E76618".to_owned(),
        accent5: "C42F1A".to_owned(),
        accent6: "918655".to_owned(),
        hlink: "99CA3C".to_owned(),
        fol_hlink: "B9D181".to_owned(),
    };
    let fonts = super::ThemeFontSchemeSpec {
        name: "Facet".to_owned(),
        major_latin: "Trebuchet MS".to_owned(),
        minor_latin: "Trebuchet MS".to_owned(),
        major_east_asia: None,
        minor_east_asia: None,
        major_cs: None,
        minor_cs: None,
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: Some("Facet".to_owned()),
                colors: Some(Box::new(colors)),
                fonts: Some(Box::new(fonts)),
            },
            TransactionOptions::interactive(),
        )
        .expect("apply theme on blank package");
    crate::package_edit::validate_package_invariants(store.package())
        .expect("package invariants valid after theme creation");
    let theme_id = PartId::new("word/theme/theme1.xml").unwrap();
    assert!(store.package().part(&theme_id).is_some());
    assert!(store.undo().is_some());
    assert!(store.package().part(&theme_id).is_none());
    assert!(store.redo().is_some());
    assert!(store.package().part(&theme_id).is_some());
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

#[test]
fn apply_theme_preserves_unknown_xml_nodes_and_rejects_invalid_inputs() {
    let theme_id = PartId::new("word/theme/theme1.xml").unwrap();
    let mut rich_store = build_rich_existing_theme_store();

    let ion_colors = super::ThemeColorSchemeSpec {
        name: "Ion".to_owned(),
        dk1: "000000".to_owned(),
        lt1: "FFFFFF".to_owned(),
        dk2: "3B3838".to_owned(),
        lt2: "E7E6E6".to_owned(),
        accent1: "b01513".to_owned(),
        accent2: "EA6312".to_owned(),
        accent3: "E6B729".to_owned(),
        accent4: "6AAC90".to_owned(),
        accent5: "54849A".to_owned(),
        accent6: "9E5E9B".to_owned(),
        hlink: "58C1BA".to_owned(),
        fol_hlink: "90A8B1".to_owned(),
    };
    rich_store
        .apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: None,
                colors: Some(Box::new(ion_colors.clone())),
                fonts: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("colors-only apply");
    let serialized_after_clr = String::from_utf8(
        crate::serialize_ooxml_part(rich_store.package().part(&theme_id).unwrap()).unwrap(),
    )
    .unwrap();
    assert!(serialized_after_clr.contains(r#"name="Existing""#));
    assert!(serialized_after_clr.contains(r#"val="B01513""#));
    assert!(serialized_after_clr.contains(r#"<a:fontScheme name="ExistingFont">"#));
    assert!(serialized_after_clr.contains(r#"<a:fmtScheme name="KeepFmt">"#));
    assert!(serialized_after_clr.contains(r#"<a:objectDefaults/>"#));
    assert!(serialized_after_clr.contains(r#"<a:extraClrSchemeLst>"#));
    assert!(serialized_after_clr.contains(r#"<a:extLst>"#));
    assert!(serialized_after_clr.contains(r#"script="Jpan""#));

    rich_store
        .apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: None,
                colors: None,
                fonts: Some(Box::new(super::ThemeFontSchemeSpec {
                    name: "Organic".to_owned(),
                    major_latin: "Garamond".to_owned(),
                    minor_latin: "Garamond".to_owned(),
                    major_east_asia: None,
                    minor_east_asia: None,
                    major_cs: None,
                    minor_cs: None,
                })),
            },
            TransactionOptions::interactive(),
        )
        .expect("fonts-only apply");
    let serialized_after_font = String::from_utf8(
        crate::serialize_ooxml_part(rich_store.package().part(&theme_id).unwrap()).unwrap(),
    )
    .unwrap();
    assert!(serialized_after_font.contains(r#"<a:clrScheme name="Ion">"#));
    assert!(serialized_after_font.contains(r#"<a:fontScheme name="Organic">"#));
    assert!(serialized_after_font.contains(r#"typeface="Garamond""#));
    assert!(serialized_after_font.contains(r#"script="Jpan""#));
    assert!(serialized_after_font.contains(r#"<a:fmtScheme name="KeepFmt">"#));

    let saved = rich_store.snapshot().to_bytes().expect("save");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
    crate::package_edit::validate_package_invariants(&reopened).expect("reopened valid");
    assert!(
        diff_semantic_digests(
            &semantic_digest(rich_store.package()),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );

    assert!(matches!(
        rich_store.apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: None,
                colors: None,
                fonts: None,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
    let mut bad_colors = ion_colors;
    bad_colors.accent1 = "GGGGGG".to_owned();
    assert!(matches!(
        rich_store.apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: None,
                colors: Some(Box::new(bad_colors)),
                fonts: None,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        rich_store.apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: None,
                colors: None,
                fonts: Some(Box::new(super::ThemeFontSchemeSpec {
                    name: "Bad".to_owned(),
                    major_latin: " ".to_owned(),
                    minor_latin: "Calibri".to_owned(),
                    major_east_asia: None,
                    minor_east_asia: None,
                    major_cs: None,
                    minor_cs: None,
                })),
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
    rich_store
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: crate::revision_view::DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(matches!(
        rich_store.apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: Some("Blocked".to_owned()),
                colors: None,
                fonts: None,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    ));
}

#[test]
fn mirror_margins_and_page_background_lifecycle_ops() {
    let pkg = two_section_pkg(false, false);
    let mut store = TreePackageStore::new(pkg);

    // Clearing when absent is a valid no-op.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetPageBackground { color_hex: None },
            TransactionOptions::interactive(),
        )
        .expect("clear when absent");
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetMirrorMargins(false),
            TransactionOptions::interactive(),
        )
        .expect("clear mirrorMargins when absent");

    // Setting mirror margins & background updates settings + document.xml cleanly.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetMirrorMargins(true),
            TransactionOptions::interactive(),
        )
        .expect("set mirror margins");
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetPageBackground {
                color_hex: Some("aabbcc".to_owned()),
            },
            TransactionOptions::interactive(),
        )
        .expect("set background");

    let main_part = store.package().main_part();
    let bg = main_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("background"))
        .expect("w:background");
    assert_eq!(bg.wml_attr("color"), Some("AABBCC"));
    let settings_part = store
        .package()
        .part(&settings_part_id(store.package()).expect("settings id"))
        .expect("settings part");
    assert!(
        settings_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("mirrorMargins"))
    );
    assert!(
        settings_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("displayBackgroundShape"))
    );

    // Clearing removes both w:background and w:displayBackgroundShape, plus mirrorMargins.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetPageBackground { color_hex: None },
            TransactionOptions::interactive(),
        )
        .expect("clear background");
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetMirrorMargins(false),
            TransactionOptions::interactive(),
        )
        .expect("clear mirror margins");
    assert!(
        !store
            .package()
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("background"))
    );
    let settings_after = store
        .package()
        .part(&settings_part_id(store.package()).expect("settings id"))
        .expect("settings part");
    assert!(
        !settings_after
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("displayBackgroundShape") || e.is_wml("mirrorMargins"))
    );

    // Accepts #RGB/#RRGGBB shorthand (Issue 11) and rejects invalid hex on read-only or bad tokens.
    for bad in ["", "GGGGGG", "12345", "#12345G"] {
        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetPageBackground {
                    color_hex: Some(bad.to_owned()),
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: crate::revision_view::DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetMirrorMargins(true),
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    ));
}

#[test]
fn core_properties_and_drawing_decorative_roundtrip_and_undo() {
    use rocx_contracts::{DocumentCoreProperties, MAX_CORE_PROP_BYTES};

    // 1. Blank package starts with empty core properties; SetCoreProperties creates docProps/core.xml + rel + content type.
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    assert_eq!(
        crate::read_core_properties(store.package()),
        DocumentCoreProperties::default()
    );
    let initial_props = DocumentCoreProperties {
        title: Some("Annual Plan".to_owned()),
        subject: Some("Strategy".to_owned()),
        creator: Some("Ada Lovelace".to_owned()),
        keywords: Some("plan, 2026".to_owned()),
        description: Some("Executive overview".to_owned()),
        category: Some("Planning".to_owned()),
        last_modified_by: Some("Grace Hopper".to_owned()),
        created: Some("2026-11-25T10:00:00Z".to_owned()),
        modified: Some("2026-11-25T11:00:00Z".to_owned()),
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetCoreProperties(initial_props.clone()),
            TransactionOptions::interactive(),
        )
        .expect("SetCoreProperties must succeed");
    store.package().validate_invariants().unwrap();
    assert_eq!(crate::read_core_properties(store.package()), initial_props);

    // Round-trip through ZIP serialization/deserialization.
    let zip_bytes = store.package().to_bytes().expect("serialize docx");
    let (reopened, _warnings) =
        OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).expect("reopen docx");
    assert_eq!(crate::read_core_properties(&reopened), initial_props);

    // Rejects invalid XML control characters and > 4 KiB values atomically.
    for bad in [
        DocumentCoreProperties {
            title: Some("Bad\u{0000}Title".to_owned()),
            ..Default::default()
        },
        DocumentCoreProperties {
            description: Some("A".repeat(MAX_CORE_PROP_BYTES + 1)),
            ..Default::default()
        },
    ] {
        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetCoreProperties(bad),
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }
    assert_eq!(crate::read_core_properties(store.package()), initial_props);

    // Undo/redo restores prior absence/presence atomically.
    store.undo().expect("undo SetCoreProperties");
    store.package().validate_invariants().unwrap();
    assert_eq!(
        crate::read_core_properties(store.package()),
        DocumentCoreProperties::default()
    );
    store.redo().expect("redo SetCoreProperties");
    store.package().validate_invariants().unwrap();
    assert_eq!(crate::read_core_properties(store.package()), initial_props);

    // 2. Existing docProps/core.xml unknown elements are preserved & docProps/app.xml is summarized.
    let ct_with_props = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/docProps/core.xml" ContentType="{}"/><Override PartName="/docProps/app.xml" ContentType="{}"/></Types>"#,
        crate::CONTENT_TYPE_CORE_PROPERTIES,
        crate::CONTENT_TYPE_EXTENDED_PROPERTIES,
    );
    let root_rels_with_props = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/><Relationship Id="rId2" Type="{}" Target="docProps/core.xml"/><Relationship Id="rId3" Type="{}" Target="docProps/app.xml"/></Relationships>"#,
        crate::REL_TYPE_CORE_PROPERTIES,
        crate::REL_TYPE_EXTENDED_PROPERTIES,
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let core_xml = format!(
        r#"<cp:coreProperties xmlns:cp="{}" xmlns:dc="{}" xmlns:dcterms="{}" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>Old Title</dc:title><cp:revision>7</cp:revision><cp:contentStatus>Draft</cp:contentStatus></cp:coreProperties>"#,
        crate::CP_NS,
        crate::DC_NS,
        crate::DCTERMS_NS,
    );
    let app_xml = format!(
        r#"<Properties xmlns="{}"><Application>RocxTest</Application><AppVersion>15.0</AppVersion><Pages>3</Pages><Words>420</Words><Paragraphs>12</Paragraphs></Properties>"#,
        crate::APP_PROPS_NS,
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip_props = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct_with_props.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels_with_props.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("docProps/core.xml".to_owned(), core_xml.as_bytes()),
        ("docProps/app.xml".to_owned(), app_xml.as_bytes()),
    ])
    .unwrap();
    let (props_pkg, _) = OoxmlPackage::from_bytes(&zip_props, &ResourceLimits::DEFAULT).unwrap();
    let app_summary = crate::read_app_properties_summary(&props_pkg);
    assert_eq!(app_summary.application.as_deref(), Some("RocxTest"));
    assert_eq!(app_summary.pages, Some(3));
    assert_eq!(app_summary.words, Some(420));
    assert_eq!(app_summary.paragraphs, Some(12));

    let mut props_store = TreePackageStore::new(props_pkg);
    props_store
        .apply_lifecycle_op(
            &LifecycleOp::SetCoreProperties(DocumentCoreProperties {
                title: Some("New Title".to_owned()),
                creator: Some("Author".to_owned()),
                ..Default::default()
            }),
            TransactionOptions::interactive(),
        )
        .unwrap();
    let core_part = props_store
        .package()
        .part(&PartId::new("docProps/core.xml").unwrap())
        .unwrap();
    let core_serialized = crate::serialize_ooxml_part(core_part).unwrap();
    let core_str = String::from_utf8(core_serialized).unwrap();
    assert!(core_str.contains("New Title"));
    assert!(core_str.contains("revision>7<"));
    assert!(core_str.contains("contentStatus>Draft<"));

    // 3. Drawing decorative flag round-trip & undo.
    let p0 = store.body().index().paragraphs()[0];
    let png = [
        0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let ins_change = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: png.to_vec(),
                name: "Banner".to_owned(),
                alt_text: Some("Banner".to_owned()),
                anchor: None,
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let drawing_id = ins_change.created_nodes[0];
    let before_drawing = crate::ops::find_element_in_part(store.package().main_part(), drawing_id)
        .expect("drawing exists");
    assert!(!crate::read_drawing_decorative(before_drawing));

    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetDrawingMetadata {
                drawing_id,
                name: None,
                alt_text: None,
                title: None,
                hyperlink: None,
                decorative: Some(true),
            }],
            TransactionOptions::interactive(),
        )
        .expect("set decorative true");
    let after_drawing = crate::ops::find_element_in_part(store.package().main_part(), drawing_id)
        .expect("drawing exists");
    assert!(crate::read_drawing_decorative(after_drawing));
    let doc_xml_str =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert_eq!(
        doc_xml_str
            .matches("{C183D7F6-B498-43B3-948B-1728B52AA6E4}")
            .count(),
        2
    );
    assert_eq!(doc_xml_str.matches("adec:decorative").count(), 2);

    // Reopen ZIP preserves decorative flag.
    let dec_bytes = store.package().to_bytes().unwrap();
    let (reopened_dec, _) = OoxmlPackage::from_bytes(&dec_bytes, &ResourceLimits::DEFAULT).unwrap();
    let reopened_idx = crate::PartIndex::build(reopened_dec.main_part());
    let reopened_drawing_id = reopened_idx.drawings()[0];
    let reopened_drawing =
        crate::ops::find_element_in_part(reopened_dec.main_part(), reopened_drawing_id).unwrap();
    assert!(crate::read_drawing_decorative(reopened_drawing));

    // Undo / redo decorative flag cleanly.
    store.undo().expect("undo decorative");
    let undone_drawing =
        crate::ops::find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert!(!crate::read_drawing_decorative(undone_drawing));
    store.redo().expect("redo decorative");
    let redone_drawing =
        crate::ops::find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert!(crate::read_drawing_decorative(redone_drawing));

    // Some(false) clears cleanly.
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetDrawingMetadata {
                drawing_id,
                name: None,
                alt_text: None,
                title: None,
                hyperlink: None,
                decorative: Some(false),
            }],
            TransactionOptions::interactive(),
        )
        .expect("clear decorative");
    let cleared_drawing =
        crate::ops::find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert!(!crate::read_drawing_decorative(cleared_drawing));
}

#[test]
fn paragraph_composer_compat_setting_roundtrips_and_undoes() {
    use rocx_contracts::ParagraphComposerMode;

    let pkg = two_section_pkg(false, false);
    let mut store = TreePackageStore::new(pkg);
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::Greedy
    );

    let chg = store
        .apply_lifecycle_op(
            &LifecycleOp::SetParagraphComposer(ParagraphComposerMode::MultiLine),
            TransactionOptions::interactive(),
        )
        .expect("set multiLine composer");
    assert_ne!(chg.from_revision, chg.to_revision);
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::MultiLine
    );
    crate::validate_package_invariants(store.package()).expect("valid package invariants");

    let settings_id = settings_part_id(store.package()).expect("settings part exists");
    let settings_xml = String::from_utf8(
        crate::serialize_ooxml_part(store.package().part(&settings_id).unwrap()).unwrap(),
    )
    .unwrap();
    assert!(settings_xml.contains("w:compatSetting"));
    assert!(settings_xml.contains("rocxParagraphComposer"));
    assert!(settings_xml.contains(crate::ROCX_EXT_NS));
    assert!(settings_xml.contains("multiLine"));

    let saved = store.package().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(
        crate::read_paragraph_composer(&reopened),
        ParagraphComposerMode::MultiLine
    );

    store.undo().expect("undo composer");
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::Greedy
    );
    store.redo().expect("redo composer");
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::MultiLine
    );

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetParagraphComposer(ParagraphComposerMode::Greedy),
            TransactionOptions::interactive(),
        )
        .expect("set greedy composer");
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::Greedy
    );
    crate::validate_package_invariants(store.package()).expect("valid greedy package");
}

#[test]
fn multilevel_restart_and_style_id_redefinition_deduplicates_list_styles() {
    let pkg = two_section_pkg(false, false);
    let mut store = TreePackageStore::new(pkg);
    let mut paras = Vec::new();
    super::collect_paragraphs_in_order(&store.package().main_part().root, &mut paras);
    let p0 = paras[0].id;
    let p2 = paras[2].id;

    let mut spec1 = super::MultilevelListSpec::preset("legal").expect("legal preset");
    spec1.style_id = Some("NamedStyle".to_owned());
    spec1.name = Some("Named Style".to_owned());
    store
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: spec1,
                apply_to_paragraphs: vec![p0, p2],
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        )
        .expect("define NamedStyle");

    // Restart p2 at 5 -> mints sibling <w:num> sharing abstractNumId.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetListNumberingValue {
                paragraph_id: p2,
                restart: true,
                start_value: 5,
            },
            TransactionOptions::interactive(),
        )
        .expect("restart NamedStyle at 5");

    let defs_after_restart = super::list_numbering_definitions(store.package());
    let named_count = defs_after_restart
        .iter()
        .filter(|d| d.style_id.as_deref() == Some("NamedStyle"))
        .count();
    assert_eq!(
        named_count, 1,
        "restart sibling must not duplicate styleId `NamedStyle`: {defs_after_restart:?}"
    );

    // Redefine NamedStyle with decimalOutline -> must update styleId cleanly with no stale <w:styleLink>.
    let mut spec2 = super::MultilevelListSpec::preset("decimalOutline").expect("decimalOutline");
    spec2.style_id = Some("NamedStyle".to_owned());
    spec2.name = Some("Named Style v2".to_owned());
    store
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: spec2,
                apply_to_paragraphs: Vec::new(),
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        )
        .expect("redefine NamedStyle");

    let defs_after_redef = super::list_numbering_definitions(store.package());
    let named_defs: Vec<_> = defs_after_redef
        .iter()
        .filter(|d| d.style_id.as_deref() == Some("NamedStyle"))
        .collect();
    assert_eq!(
        named_defs.len(),
        1,
        "redefining NamedStyle must yield exactly 1 definition with styleId `NamedStyle`: {defs_after_redef:?}"
    );
    assert_eq!(named_defs[0].name.as_deref(), Some("Named Style v2"));

    // Ensure stale <w:styleLink w:val="NamedStyle"/> was stripped from the older abstractNum.
    let num_part = super::find_numbering_part_ref(store.package()).expect("numbering.xml");
    let style_link_count = num_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("abstractNum"))
        .filter(|e| {
            e.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("styleLink") && c.wml_attr("val") == Some("NamedStyle"))
        })
        .count();
    assert_eq!(style_link_count, 1);
}

#[test]
fn multilevel_list_validation_rejects_invalid_specs() {
    let mut store = TreePackageStore::new(two_section_pkg(false, false));
    let base_lvl = super::MultilevelListLevelSpec {
        ilvl: 0,
        start: 1,
        num_fmt: "decimal".to_owned(),
        custom_format: None,
        lvl_text: "%1.".to_owned(),
        lvl_jc: "left".to_owned(),
        suff: "tab".to_owned(),
        is_lgl: false,
        lvl_restart: None,
        linked_style_id: None,
        indent_left_twips: 720,
        hanging_twips: 360,
    };

    let run_def =
        |store: &mut TreePackageStore, spec: super::MultilevelListSpec, initial_level: u8| {
            store.apply_lifecycle_op(
                &LifecycleOp::DefineMultilevelList {
                    spec,
                    apply_to_paragraphs: Vec::new(),
                    initial_level,
                },
                TransactionOptions::interactive(),
            )
        };

    // 1. ilvl > 8
    let mut bad_ilvl = base_lvl.clone();
    bad_ilvl.ilvl = 9;
    assert!(matches!(
        run_def(
            &mut store,
            super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![bad_ilvl]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 2. unknown numFmt
    let mut bad_fmt = base_lvl.clone();
    bad_fmt.num_fmt = "bogusFmt".to_owned();
    assert!(matches!(
        run_def(
            &mut store,
            super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![bad_fmt]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 3. lvl_text > 64 chars
    let mut bad_text = base_lvl.clone();
    bad_text.lvl_text = "x".repeat(65);
    assert!(matches!(
        run_def(
            &mut store,
            super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![bad_text]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 4. negative indents
    let mut neg_left = base_lvl.clone();
    neg_left.indent_left_twips = -1;
    assert!(matches!(
        run_def(
            &mut store,
            super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![neg_left]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
    let mut neg_hang = base_lvl.clone();
    neg_hang.hanging_twips = -10;
    assert!(matches!(
        run_def(
            &mut store,
            super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![neg_hang]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 5. duplicate ilvl
    assert!(matches!(
        run_def(
            &mut store,
            super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![base_lvl.clone(), base_lvl.clone()]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 6. duplicate linked_style_id across levels
    let mut l0 = base_lvl.clone();
    l0.linked_style_id = Some("Heading1".to_owned());
    let mut l1 = base_lvl.clone();
    l1.ilvl = 1;
    l1.linked_style_id = Some("Heading1".to_owned());
    assert!(matches!(
        run_def(
            &mut store,
            super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![l0, l1]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 7. initial_level > 8 and empty levels
    assert!(matches!(
        run_def(
            &mut store,
            super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![base_lvl.clone()]
            },
            9
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        run_def(
            &mut store,
            super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: Vec::new()
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 8. custom_format on non-custom numFmt rejected
    let mut bad_custom = base_lvl;
    bad_custom.custom_format = Some("000".to_owned());
    assert!(matches!(
        run_def(
            &mut store,
            super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![bad_custom]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

#[test]
fn multilevel_list_accepts_extended_st_number_formats_and_custom_format() {
    let mut store = TreePackageStore::new(two_section_pkg(false, false));
    let formats = [
        ("aiueo", None),
        ("hebrew1", None),
        ("arabicAlpha", None),
        ("russianLower", None),
        ("decimalFullWidth", None),
        ("taiwaneseCounting", None),
        ("bahtText", None),
        ("dollarText", None),
        ("custom", Some("000".to_owned())),
    ];
    let levels: Vec<super::MultilevelListLevelSpec> = formats
        .iter()
        .enumerate()
        .map(|(i, (fmt, custom))| super::MultilevelListLevelSpec {
            ilvl: i as u8,
            start: 1,
            num_fmt: (*fmt).to_owned(),
            custom_format: custom.clone(),
            lvl_text: format!("%{}.", i + 1),
            lvl_jc: "left".to_owned(),
            suff: "tab".to_owned(),
            is_lgl: false,
            lvl_restart: None,
            linked_style_id: None,
            indent_left_twips: 720 * (i as i32 + 1),
            hanging_twips: 360,
        })
        .collect();

    store
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: super::MultilevelListSpec {
                    name: Some("ExtendedFormats".to_owned()),
                    style_id: None,
                    levels,
                },
                apply_to_paragraphs: Vec::new(),
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        )
        .expect("extended ST_NumberFormat values must be accepted");

    let defs = super::list_numbering_definitions(store.package());
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].levels.len(), 9);
    assert_eq!(defs[0].levels[0].num_fmt, "aiueo");
    assert_eq!(defs[0].levels[8].num_fmt, "custom");
    assert_eq!(defs[0].levels[8].custom_format.as_deref(), Some("000"));
}

#[test]
fn set_list_numbering_value_rejections_and_guards() {
    let mut store = TreePackageStore::new(two_section_pkg(false, false));
    let mut paras = Vec::new();
    super::collect_paragraphs_in_order(&store.package().main_part().root, &mut paras);
    let p0 = paras[0].id;
    let p2 = paras[2].id;

    // 1. Missing numbering.xml
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetListNumberingValue {
                paragraph_id: p0,
                restart: true,
                start_value: 1,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidOperation(_))
    ));

    // Define list on p2 only (p0 is NOT in a list).
    store
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: super::MultilevelListSpec::preset("decimalOutline").expect("preset"),
                apply_to_paragraphs: vec![p2],
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        )
        .expect("define list on p2");

    // 2. Paragraph not in a list
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetListNumberingValue {
                paragraph_id: p0,
                restart: true,
                start_value: 2,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidOperation(_))
    ));

    // 3. No preceding list to continue from
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetListNumberingValue {
                paragraph_id: p2,
                restart: false,
                start_value: 0,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidOperation(_))
    ));

    // 4. Locked SDT wrapper rejects mutation on target paragraph
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt><w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr><w:sdtContent>
                    <w:p><w:r><w:t>Locked</w:t></w:r></w:p>
                </w:sdtContent></w:sdt>
                <w:p><w:r><w:t>Tracked</w:t></w:r><w:ins w:id="1" w:author="A"><w:r><w:t>Ins</w:t></w:r></w:ins></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open")
        .0;
    let mut locked_store = TreePackageStore::new(pkg);
    let mut locked_paras = Vec::new();
    super::collect_paragraphs_in_order(&locked_store.package().main_part().root, &mut locked_paras);
    let locked_p = locked_paras[0].id;
    let tracked_p = locked_paras[1].id;

    assert!(matches!(
        locked_store.apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: super::MultilevelListSpec::preset("decimalOutline").expect("preset"),
                apply_to_paragraphs: vec![locked_p],
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::ContentControlLocked)
    ));
    assert!(matches!(
        locked_store.apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: super::MultilevelListSpec::preset("decimalOutline").expect("preset"),
                apply_to_paragraphs: vec![tracked_p],
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::TrackedChangesUnsupported)
    ));
}

#[test]
fn hyphenation_settings_and_suppress_auto_hyphens_round_trip_and_undo() {
    use rocx_contracts::{HyphenationAcrossPageRule, HyphenationSettings, WordSpacingControl};

    use crate::OoxmlProperty;

    let pkg = two_section_pkg(false, false);
    let mut store = TreePackageStore::new(pkg);
    assert_eq!(
        crate::read_hyphenation_settings(store.package()),
        HyphenationSettings::default()
    );

    let custom = HyphenationSettings {
        auto_hyphenation: true,
        hyphenate_caps: false,
        hyphenation_zone_twips: 540,
        consecutive_hyphen_limit: 3,
        min_word_length: 6,
        min_leading_chars: 3,
        min_trailing_chars: 2,
        across_page_rule: HyphenationAcrossPageRule::MoveLine,
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 85,
            desired_pct: 105,
            max_pct: 140,
        },
    };
    let chg = store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(custom),
            TransactionOptions::interactive(),
        )
        .expect("set custom hyphenation settings");
    assert_ne!(chg.from_revision, chg.to_revision);
    assert_eq!(crate::read_hyphenation_settings(store.package()), custom);
    crate::validate_package_invariants(store.package()).expect("valid package invariants");

    let settings_id = settings_part_id(store.package()).expect("settings part exists");
    let settings_part = store.package().part(&settings_id).unwrap();
    let names: Vec<&str> = settings_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    let pos_auto = names
        .iter()
        .position(|&n| n == "autoHyphenation")
        .expect("autoHyphenation");
    let pos_limit = names
        .iter()
        .position(|&n| n == "consecutiveHyphenLimit")
        .expect("consecutiveHyphenLimit");
    let pos_zone = names
        .iter()
        .position(|&n| n == "hyphenationZone")
        .expect("hyphenationZone");
    let pos_caps = names
        .iter()
        .position(|&n| n == "doNotHyphenateCaps")
        .expect("doNotHyphenateCaps");
    let pos_compat = names.iter().position(|&n| n == "compat").expect("compat");
    assert!(pos_auto < pos_limit && pos_limit < pos_zone && pos_zone < pos_caps);
    assert!(pos_caps < pos_compat);

    let settings_xml =
        String::from_utf8(crate::serialize_ooxml_part(settings_part).unwrap()).unwrap();
    assert!(settings_xml.contains("rocxHyphenation"));
    assert!(settings_xml.contains("rocxWordSpacing"));

    let saved = store.package().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(crate::read_hyphenation_settings(&reopened), custom);

    // Restoring default clears hyphenation elements and all rocx* hyphenation/word-spacing compat settings.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(HyphenationSettings::default()),
            TransactionOptions::interactive(),
        )
        .expect("restore default hyphenation settings");
    assert_eq!(
        crate::read_hyphenation_settings(store.package()),
        HyphenationSettings::default()
    );
    let restored_xml = String::from_utf8(
        crate::serialize_ooxml_part(store.package().part(&settings_id).unwrap()).unwrap(),
    )
    .unwrap();
    assert!(!restored_xml.contains("autoHyphenation"));
    assert!(!restored_xml.contains("doNotHyphenateCaps"));
    assert!(!restored_xml.contains("hyphenationZone"));
    assert!(!restored_xml.contains("consecutiveHyphenLimit"));
    assert!(!restored_xml.contains("rocxHyphenation"));
    assert!(!restored_xml.contains("rocxWordSpacing"));
    crate::validate_package_invariants(store.package()).expect("valid restored invariants");

    // Paragraph-level suppressAutoHyphens round-trips in schema order and supports undo/redo.
    let mut paras = Vec::new();
    super::collect_paragraphs_in_order(&store.package().main_part().root, &mut paras);
    let p0 = paras[0].id;
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetParagraphProperties {
                paragraph_id: p0,
                properties: vec![
                    OoxmlProperty::flag("keepNext"),
                    OoxmlProperty::val("jc", "center"),
                ],
                suppress_line_numbers: None,
                suppress_auto_hyphens: Some(true),
            }],
            TransactionOptions::interactive(),
        )
        .expect("set suppressAutoHyphens");
    crate::validate_package_invariants(store.package()).expect("valid after suppressAutoHyphens");

    let p0_elem = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
    let (_, ppr) = crate::ops::find_ppr(p0_elem).expect("pPr present");
    let ppr_names: Vec<&str> = ppr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    let pos_kn = ppr_names.iter().position(|&n| n == "keepNext").unwrap();
    let pos_sah = ppr_names
        .iter()
        .position(|&n| n == "suppressAutoHyphens")
        .unwrap();
    let pos_jc = ppr_names.iter().position(|&n| n == "jc").unwrap();
    assert!(pos_kn < pos_sah && pos_sah < pos_jc);

    store.undo().expect("undo suppressAutoHyphens");
    let p0_undone = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
    let has_sah_undone = crate::ops::find_ppr(p0_undone).is_some_and(|(_, p)| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("suppressAutoHyphens"))
    });
    assert!(!has_sah_undone);

    store.redo().expect("redo suppressAutoHyphens");
    let p0_redone = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
    let has_sah_redone = crate::ops::find_ppr(p0_redone).is_some_and(|(_, p)| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("suppressAutoHyphens"))
    });
    assert!(has_sah_redone);
}

#[test]
fn hyphenation_edge_cases_compat_preservation_clamping_and_style_override() {
    use rocx_contracts::{
        HyphenationAcrossPageRule, HyphenationSettings, ParagraphComposerMode, WordSpacingControl,
    };

    use crate::OoxmlProperty;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::revision_view::DocumentProtectionEdit;

    // 1) Default SetHyphenationSettings on clean doc is a no-op; unrelated compatSettings survive.
    let pkg = two_section_pkg(false, false);
    let mut store = TreePackageStore::new(pkg);
    let noop = store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(HyphenationSettings::default()),
            TransactionOptions::interactive(),
        )
        .expect("default on clean doc is valid");
    assert_eq!(noop.from_revision, noop.to_revision);

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetParagraphComposer(ParagraphComposerMode::MultiLine),
            TransactionOptions::interactive(),
        )
        .expect("set multiLine composer");
    let custom = HyphenationSettings {
        auto_hyphenation: true,
        hyphenate_caps: true,
        hyphenation_zone_twips: 360,
        consecutive_hyphen_limit: 0,
        min_word_length: 7,
        min_leading_chars: 2,
        min_trailing_chars: 3,
        across_page_rule: HyphenationAcrossPageRule::MoveWord,
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 75,
            desired_pct: 100,
            max_pct: 150,
        },
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(custom),
            TransactionOptions::interactive(),
        )
        .expect("apply custom hyphenation");
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::MultiLine
    );
    assert_eq!(crate::read_hyphenation_settings(store.package()), custom);

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(HyphenationSettings::default()),
            TransactionOptions::interactive(),
        )
        .expect("restore default keeps paragraph composer");
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::MultiLine
    );

    // 2) Invalid settings rejected; ReadOnly document protection rejects SetHyphenationSettings.
    let invalid = HyphenationSettings {
        hyphenation_zone_twips: 20_000,
        ..HyphenationSettings::default()
    };
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(invalid),
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("protect doc");
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(custom),
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    ));

    // 3) External XML clamping/sanitization and style-inherited suppressAutoHyphens override.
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
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="NoHyph">
                    <w:name w:val="NoHyph"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:suppressAutoHyphens/></w:pPr>
                </w:style>
            </w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:pStyle w:val="NoHyph"/></w:pPr><w:r><w:t>P0</w:t></w:r></w:p>
                <w:p><w:pPr><w:suppressAutoHyphens/></w:pPr><w:r><w:t>P1</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body></w:document>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}">
                <w:autoHyphenation/>
                <w:consecutiveHyphenLimit w:val="999"/>
                <w:hyphenationZone w:val="99999"/>
                <w:doNotHyphenateCaps w:val="0"/>
                <w:compat>
                    <w:compatSetting w:name="rocxHyphenationMinLeadingChars" w:uri="https://rocx.dev/ooxml/compat" w:val="10"/>
                    <w:compatSetting w:name="rocxHyphenationMinTrailingChars" w:uri="https://rocx.dev/ooxml/compat" w:val="10"/>
                    <w:compatSetting w:name="rocxHyphenationMinWordLength" w:uri="https://rocx.dev/ooxml/compat" w:val="4"/>
                    <w:compatSetting w:name="rocxHyphenationAcrossPageRule" w:uri="https://rocx.dev/ooxml/compat" w:val="move_line"/>
                    <w:compatSetting w:name="rocxWordSpacingEnabled" w:uri="https://rocx.dev/ooxml/compat" w:val="1"/>
                    <w:compatSetting w:name="rocxWordSpacingMinPct" w:uri="https://rocx.dev/ooxml/compat" w:val="95"/>
                    <w:compatSetting w:name="rocxWordSpacingDesiredPct" w:uri="https://rocx.dev/ooxml/compat" w:val="60"/>
                    <w:compatSetting w:name="rocxWordSpacingMaxPct" w:uri="https://rocx.dev/ooxml/compat" w:val="90"/>
                </w:compat>
            </w:settings>"#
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
    .expect("zip fixture");
    let (ext_pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("pkg");
    let parsed = crate::read_hyphenation_settings(&ext_pkg);
    assert!(parsed.validate().is_ok());
    assert!(parsed.auto_hyphenation);
    assert!(parsed.hyphenate_caps);
    assert_eq!(parsed.consecutive_hyphen_limit, 50);
    assert_eq!(parsed.hyphenation_zone_twips, 14_400);
    assert_eq!(parsed.min_leading_chars, 10);
    assert_eq!(parsed.min_trailing_chars, 10);
    assert_eq!(parsed.min_word_length, 20);
    assert_eq!(parsed.across_page_rule, HyphenationAcrossPageRule::MoveLine);
    assert!(parsed.word_spacing.enabled);
    assert_eq!(parsed.word_spacing.min_pct, 95);
    assert_eq!(parsed.word_spacing.desired_pct, 95);
    assert_eq!(parsed.word_spacing.max_pct, 100);

    let mut ext_store = TreePackageStore::new(ext_pkg);
    let paras = ext_store.body().index().paragraphs().to_vec();
    ext_store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: paras[0],
                    properties: vec![OoxmlProperty::val("pStyle", "NoHyph")],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: Some(false),
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: paras[1],
                    properties: Vec::new(),
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: Some(false),
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("override suppressAutoHyphens");

    let sah_attr = |s: &TreePackageStore, pid| -> Option<Option<String>> {
        let el = crate::ops::find_element_in_part(s.package().main_part(), pid).unwrap();
        let (_, ppr) = crate::ops::find_ppr(el)?;
        let sah = ppr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("suppressAutoHyphens"))?;
        Some(sah.wml_attr("val").map(str::to_owned))
    };
    assert_eq!(sah_attr(&ext_store, paras[0]), Some(Some("0".to_owned())));
    assert_eq!(sah_attr(&ext_store, paras[1]), None);

    // None preserves existing w:val="0" on paras[0].
    ext_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetParagraphProperties {
                paragraph_id: paras[0],
                properties: vec![
                    OoxmlProperty::val("pStyle", "NoHyph"),
                    OoxmlProperty::val("jc", "left"),
                ],
                suppress_line_numbers: None,
                suppress_auto_hyphens: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("preserve suppressAutoHyphens");
    assert_eq!(sah_attr(&ext_store, paras[0]), Some(Some("0".to_owned())));
    crate::validate_package_invariants(ext_store.package()).expect("valid package");
}

#[test]
fn normalize_hex_rgb6_accepts_hash_and_shorthand_rgb() {
    assert_eq!(
        super::normalize_hex_rgb6("test", "#ff00aa").unwrap(),
        "FF00AA"
    );
    assert_eq!(
        super::normalize_hex_rgb6("test", "123456").unwrap(),
        "123456"
    );
    assert_eq!(super::normalize_hex_rgb6("test", "#f0a").unwrap(), "FF00AA");
    assert!(super::normalize_hex_rgb6("test", "#12").is_err());
    assert!(super::normalize_hex_rgb6("test", "zzzzzz").is_err());
}

#[test]
fn default_tab_stop_roundtrips_and_validates_bounds() {
    let pkg = OoxmlPackage::new_blank();
    let mut store = TreePackageStore::new(pkg);
    assert_eq!(
        super::read_default_tab_stop_twips(store.package()),
        Some(720)
    );

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetDefaultTabStop { twips: 540 },
            TransactionOptions::interactive(),
        )
        .expect("set valid default tab stop");
    assert_eq!(
        super::read_default_tab_stop_twips(store.package()),
        Some(540)
    );
    crate::validate_package_invariants(store.package()).expect("valid pkg");

    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetDefaultTabStop { twips: 0 },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

#[test]
fn custom_properties_roundtrip_validation_and_undo() {
    use rocx_contracts::{CustomPropertyType, DocumentCustomProperty};

    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    assert!(super::read_custom_properties(store.package()).is_empty());

    let props = vec![
        DocumentCustomProperty {
            name: "Department".to_owned(),
            prop_type: CustomPropertyType::Text,
            value: "Engineering".to_owned(),
        },
        DocumentCustomProperty {
            name: "Revision".to_owned(),
            prop_type: CustomPropertyType::Number,
            value: "12".to_owned(),
        },
        DocumentCustomProperty {
            name: "Weight".to_owned(),
            prop_type: CustomPropertyType::Number,
            value: "3.5".to_owned(),
        },
        DocumentCustomProperty {
            name: "Published".to_owned(),
            prop_type: CustomPropertyType::Boolean,
            value: "true".to_owned(),
        },
        DocumentCustomProperty {
            name: "TargetDate".to_owned(),
            prop_type: CustomPropertyType::Date,
            value: "2026-04-12T00:00:00Z".to_owned(),
        },
    ];
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetCustomProperties(props.clone()),
            TransactionOptions::interactive(),
        )
        .expect("set custom properties");
    assert_eq!(super::read_custom_properties(store.package()), props);
    crate::validate_package_invariants(store.package()).expect("valid package");

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetCustomProperties(vec![props[0].clone()]),
            TransactionOptions::interactive(),
        )
        .expect("shrink custom properties");
    assert_eq!(super::read_custom_properties(store.package()).len(), 1);
    let _ = store.undo().expect("undo");
    assert_eq!(super::read_custom_properties(store.package()), props);

    let bad_dup = vec![
        DocumentCustomProperty {
            name: "Key".to_owned(),
            prop_type: CustomPropertyType::Text,
            value: "1".to_owned(),
        },
        DocumentCustomProperty {
            name: "key".to_owned(),
            prop_type: CustomPropertyType::Text,
            value: "2".to_owned(),
        },
    ];
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetCustomProperties(bad_dup),
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

#[test]
fn set_mail_merge_settings_supports_undo_and_redo() {
    let pkg = two_section_pkg(false, false);
    let mut store = TreePackageStore::new(pkg);
    assert!(crate::read_mail_merge_settings(store.package()).is_none());

    let mm = crate::MailMergeSettings {
        main_document_type: crate::MailMergeMainDocType::MailingLabels,
        data_type: crate::MailMergeDataType::TextFile,
        query: Some("SELECT * FROM contacts.csv".to_owned()),
        ..Default::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetMailMergeSettings(Some(Box::new(mm.clone()))),
            TransactionOptions::interactive(),
        )
        .expect("apply SetMailMergeSettings");
    assert_eq!(
        crate::read_mail_merge_settings(store.package()),
        Some(mm.clone())
    );

    let _ = store.undo().expect("undo SetMailMergeSettings");
    assert!(crate::read_mail_merge_settings(store.package()).is_none());

    let _ = store.redo().expect("redo SetMailMergeSettings");
    assert_eq!(crate::read_mail_merge_settings(store.package()), Some(mm));
}

#[test]
fn recompute_app_properties_updates_counts_and_never_emits_mit() {
    let mut pkg = OoxmlPackage::new_blank();
    let mut doc_store = crate::TreeDocumentStore::new(pkg);
    let p0 = doc_store.index().paragraphs()[0];
    doc_store
        .transact([
            crate::TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Hello world from Rocx".to_owned(),
            },
            crate::TreeDocOp::SplitParagraph {
                paragraph_id: p0,
                offset: 11,
                tail_style_id: None,
            },
        ])
        .expect("insert text");
    pkg = doc_store.snapshot();

    let summary = super::recompute_app_properties(&mut pkg, Some(2), None).expect("recompute");
    assert_eq!(summary.application.as_deref(), Some("Rocx"));
    assert!(!summary.application.as_deref().unwrap_or("").contains("MIT"));
    assert!(summary.app_version.is_some());
    assert_eq!(summary.pages, Some(2));
    assert_eq!(summary.words, Some(4));
    assert_eq!(summary.characters, Some(18));
    assert_eq!(summary.characters_with_spaces, Some(21));
    assert_eq!(summary.paragraphs, Some(2));
    assert!(summary.lines.unwrap_or(0) >= 2);

    let bytes = pkg.to_bytes().expect("serialize");
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
    assert_eq!(super::read_app_properties_summary(&reloaded), summary);
}

#[test]
fn web_settings_read_write_round_trip_with_divs_and_flags() {
    let mut pkg = OoxmlPackage::new_blank();
    assert!(super::read_web_settings(&pkg).is_none());

    let spec = super::WebSettingsSpec {
        divs: vec![super::WebDivSpec {
            id: "1001".to_owned(),
            block_quote: true,
            body_div: false,
            mar_left_twips: Some(720),
            mar_right_twips: Some(720),
            mar_top_twips: Some(120),
            mar_bottom_twips: Some(120),
            children: vec![super::WebDivSpec {
                id: "1002".to_owned(),
                body_div: true,
                ..Default::default()
            }],
        }],
        encoding: Some("utf-8".to_owned()),
        optimize_for_browser: true,
        allow_png: true,
        pixels_per_inch: Some(96),
        target_screen_sz: Some("1024x768".to_owned()),
        ..Default::default()
    };
    super::write_web_settings(&mut pkg, &spec).expect("write webSettings");
    assert_eq!(super::read_web_settings(&pkg), Some(spec.clone()));

    let bytes = pkg.to_bytes().expect("serialize");
    let (mut reloaded, _) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
    assert_eq!(super::read_web_settings(&reloaded), Some(spec.clone()));

    // Inject an unknown trailing extension element and verify managed children remain ahead of it.
    let ws_id = PartId::new("word/webSettings.xml").unwrap();
    let ws_part = reloaded.part(&ws_id).unwrap().clone();
    let builder = crate::ops::WmlBuilder::for_part(&ws_part);
    let mut alloc = crate::tree::NodeIdAllocator::from_part(&ws_part);
    let mut ws_children = ws_part.root.children.to_vec();
    ws_children.push(crate::tree::OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "customExtStub",
        Vec::new(),
        Vec::new(),
    )));
    crate::package_edit::ensure_part(
        &mut reloaded,
        crate::tree::OoxmlPart {
            part_id: ws_id.clone(),
            content_type: ws_part.content_type.clone(),
            root: ws_part.root.with_children(ws_children),
        },
    )
    .unwrap();
    super::write_web_settings(&mut reloaded, &spec).expect("rewrite webSettings");
    let after = reloaded.part(&ws_id).unwrap();
    let last_local = after
        .root
        .children
        .last()
        .and_then(crate::tree::OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref());
    assert_eq!(last_local, Some("customExtStub"));
}
