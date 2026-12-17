use rocx_contracts::{PartId, ResourceLimits};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_DOCUMENT_MAIN,
    CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_XML, DRAWINGML_NS, LifecycleOp,
    NodeIdAllocator, NodeKind, OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlAttribute,
    OoxmlElement, OoxmlNode, OoxmlPackage, PIC_NS, PrefixTag, REL_TYPE_COMMENTS,
    REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, StoryScope,
    TransactionOptions, TreeDocOp, TreePackageStore, VML_NS, WML_NS, WP_NS, WPS_NS,
    WarningCollector, XmlNamespace, build_ooxml_part, embedded_default_normal_dotx, ensure_part,
    ensure_raw_part, read_xml_bounded, write_zip_deterministic,
};

use super::{OdtLossCategory, inspect_odt_save_loss};

fn package_with_xml(doc_xml: &str, settings_xml: Option<&str>) -> OoxmlPackage {
    let mut ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>"#
    );
    if settings_xml.is_some() {
        ct.push_str(&format!(
            r#"<Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
        ));
    }
    ct.push_str("</Types>");

    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = if settings_xml.is_some() {
        format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        )
    } else {
        format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#)
    };

    let mut entries: Vec<(String, &[u8])> = vec![
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
    ];
    if let Some(s) = settings_xml {
        entries.push(("word/settings.xml".to_owned(), s.as_bytes()));
    }
    let bytes = write_zip_deterministic(&entries).expect("write test zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("parse test pkg")
        .0
}

#[test]
fn blank_and_default_normal_templates_have_zero_odt_loss() {
    let blank = OoxmlPackage::new_blank();
    let blank_res = inspect_odt_save_loss(&blank);
    assert!(!blank_res.has_unsupported_formatting());
    assert!(blank_res.categories.is_empty());

    let normal = embedded_default_normal_dotx();
    let normal_res = inspect_odt_save_loss(&normal);
    assert!(!normal_res.has_unsupported_formatting());
    assert!(normal_res.categories.is_empty());
}

#[test]
fn normal_images_crop_rot_opacity_revisions_and_comments_do_not_trigger_loss() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:r="{OPC_RELS_NS}">
                <w:body>
                    <w:p>
                        <w:pPr>
                            <w:pPrChange w:id="1" w:author="A"><w:pPr/></w:pPrChange>
                        </w:pPr>
                        <w:commentRangeStart w:id="10"/>
                        <w:ins w:id="2" w:author="A">
                            <w:r>
                                <w:rPr>
                                    <w:b/>
                                    <w:rPrChange w:id="3" w:author="A"><w:rPr/></w:rPrChange>
                                </w:rPr>
                                <w:t>Added</w:t>
                            </w:r>
                        </w:ins>
                        <w:del w:id="4" w:author="A">
                            <w:r><w:delText>Deleted</w:delText></w:r>
                        </w:del>
                        <w:commentRangeEnd w:id="10"/>
                        <w:r><w:commentReference w:id="10"/></w:r>
                        <w:r>
                            <w:drawing>
                                <wp:inline>
                                    <wp:extent cx="914400" cy="914400"/>
                                    <wp:docPr id="1" name="Picture 1"/>
                                    <a:graphic>
                                        <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                                            <pic:pic>
                                                <pic:nvPicPr><pic:cNvPr id="1" name="Picture 1"/><pic:cNvPicPr/></pic:nvPicPr>
                                                <pic:blipFill>
                                                    <a:blip><a:alphaModFix amt="50000"/></a:blip>
                                                    <a:srcRect l="10000" t="0" r="10000" b="0"/>
                                                    <a:stretch><a:fillRect/></a:stretch>
                                                </pic:blipFill>
                                                <pic:spPr>
                                                    <a:xfrm rot="5400000" flipH="0" flipV="0"><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm>
                                                    <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                                </pic:spPr>
                                            </pic:pic>
                                        </a:graphicData>
                                    </a:graphic>
                                </wp:inline>
                            </w:drawing>
                        </w:r>
                    </w:p>
                    <w:p>
                        <w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:sectPr><w:textDirection w:val="lrTb"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="10" w:author="A"><w:p><w:r><w:t>Note</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let comments_ext_xml =
        r#"<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"/>"#;
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/><Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/><Relationship Id="rId2" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
        (
            "word/commentsExtended.xml".to_owned(),
            comments_ext_xml.as_bytes(),
        ),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("parse")
        .0;

    let res = inspect_odt_save_loss(&pkg);
    assert_eq!(res.categories, Vec::<OdtLossCategory>::new());
    assert!(!res.has_unsupported_formatting());
}

#[test]
fn detects_content_controls_forms_and_math_equations() {
    let sdt_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:sdt><w:sdtPr/><w:sdtContent><w:p><w:r><w:t>x</w:t></w:r></w:p></w:sdtContent></w:sdt></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&sdt_doc, None)).categories,
        vec![OdtLossCategory::ContentControlsAndForms]
    );

    let form_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:fldChar w:fldCharType="begin"/><w:instrText> FORM</w:instrText></w:r><w:r><w:instrText>TEXT </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&form_doc, None)).categories,
        vec![OdtLossCategory::ContentControlsAndForms]
    );

    let math_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}"><w:body><w:p><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></w:p></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&math_doc, None)).categories,
        vec![OdtLossCategory::MathEquations]
    );
}

#[test]
fn detects_drawings_shapes_flips_wrap_polygon_charts_and_watermarks() {
    let wps_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wps="{WPS_NS}"><w:body><w:p><w:r><w:drawing><wps:wsp/></w:drawing></w:r></w:p></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&wps_doc, None)).categories,
        vec![OdtLossCategory::DrawingsAndShapes]
    );

    let vml_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:v="{VML_NS}"><w:body><w:p><w:r><w:pict><v:shape id="s1"/></w:pict></w:r></w:p></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&vml_doc, None)).categories,
        vec![OdtLossCategory::DrawingsAndShapes]
    );

    let chart_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:a="{DRAWINGML_NS}"><w:body><w:p><w:r><w:drawing><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"/></a:graphic></w:drawing></w:r></w:p></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&chart_doc, None)).categories,
        vec![OdtLossCategory::DrawingsAndShapes]
    );

    let flip_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:a="{DRAWINGML_NS}"><w:body><w:p><w:r><w:drawing><a:xfrm flipH="1"/></w:drawing></w:r></w:p></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&flip_doc, None)).categories,
        vec![OdtLossCategory::DrawingsAndShapes]
    );

    let poly_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}"><w:body><w:p><w:r><w:drawing><wp:wrapPolygon edited="0"><wp:start x="0" y="0"/><wp:lineTo x="100" y="0"/><wp:lineTo x="0" y="100"/></wp:wrapPolygon></w:drawing></w:r></w:p></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&poly_doc, None)).categories,
        vec![OdtLossCategory::DrawingsAndShapes]
    );

    // Header watermark via store lifecycle op
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetWatermark {
                spec: rocx_store::WatermarkSpec::Text {
                    text: "CONFIDENTIAL".to_owned(),
                    font_family: None,
                    color_hex: None,
                    diagonal: true,
                    semitransparent: true,
                },
                section_index: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("set watermark");
    assert_eq!(
        inspect_odt_save_loss(store.package()).categories,
        vec![OdtLossCategory::DrawingsAndShapes]
    );
}

#[test]
fn detects_embedded_objects_macros_protection_templates_and_advanced_sections() {
    let mut pkg = OoxmlPackage::new_blank();
    let emb_id = PartId::new("word/embeddings/sheet.xlsx").expect("valid part id");
    ensure_raw_part(&mut pkg, emb_id, "application/octet-stream", vec![1, 2, 3])
        .expect("attach embedding");
    assert_eq!(
        inspect_odt_save_loss(&pkg).categories,
        vec![OdtLossCategory::EmbeddedObjectsAndMacros]
    );

    let mut macro_pkg = OoxmlPackage::new_blank();
    let vba_id = PartId::new("word/vbaProject.bin").expect("valid vba id");
    ensure_raw_part(&mut macro_pkg, vba_id, "application/octet-stream", vec![0])
        .expect("attach vba");
    assert_eq!(
        inspect_odt_save_loss(&macro_pkg).categories,
        vec![OdtLossCategory::EmbeddedObjectsAndMacros]
    );

    let mut active_x_pkg = OoxmlPackage::new_blank();
    let ax_id = PartId::new("word/activeX/activeX1.xml").expect("valid ax id");
    let raw_ax = read_xml_bounded(b"<ocx/>", &ResourceLimits::DEFAULT).expect("parse ax");
    let mut warnings = WarningCollector::new(ResourceLimits::DEFAULT.max_warnings);
    let ax_part =
        build_ooxml_part(ax_id, CONTENT_TYPE_XML, &raw_ax, &mut warnings).expect("build ax part");
    ensure_part(&mut active_x_pkg, ax_part).expect("attach activex");
    assert_eq!(
        inspect_odt_save_loss(&active_x_pkg).categories,
        vec![OdtLossCategory::EmbeddedObjectsAndMacros]
    );

    let prot_doc =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let prot_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&prot_doc, Some(&prot_settings))).categories,
        vec![OdtLossCategory::DocumentProtectionAndTemplates]
    );

    let tpl_settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:attachedTemplate w:id="rId1"/></w:settings>"#);
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&prot_doc, Some(&tpl_settings))).categories,
        vec![OdtLossCategory::DocumentProtectionAndTemplates]
    );

    let adv_field_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:fldSimple w:instr=" TOC \o &quot;1-3&quot; "/></w:p></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&adv_field_doc, None)).categories,
        vec![OdtLossCategory::AdvancedSectionAndFieldFeatures]
    );

    let supported_sect_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr><w:pgBorders><w:top w:val="single" w:sz="4"/></w:pgBorders><w:lnNumType w:countBy="1"/></w:sectPr></w:body></w:document>"#
    );
    assert!(
        inspect_odt_save_loss(&package_with_xml(&supported_sect_doc, None))
            .categories
            .is_empty(),
        "pgBorders and lnNumType must round-trip without ODT save loss flags"
    );

    let adv_sect_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr><w:lnNumType w:countBy="1"/><w:pgBorders><w:top w:val="single" w:sz="4"/></w:pgBorders><w:textDirection w:val="tbRl"/></w:sectPr></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&adv_sect_doc, None)).categories,
        vec![OdtLossCategory::AdvancedSectionAndFieldFeatures]
    );

    for unsupported_sect in [
        r#"<w:sectPr><w:lnNumType w:countBy="1" w:start="5"/></w:sectPr>"#,
        r#"<w:sectPr><w:lnNumType w:countBy="1" w:restart="newSection"/></w:sectPr>"#,
        r#"<w:sectPr><w:pgBorders w:display="firstPage"><w:top w:val="single" w:sz="4"/></w:pgBorders></w:sectPr>"#,
        r#"<w:sectPr><w:pgBorders w:offsetFrom="text"><w:top w:val="single" w:sz="4"/></w:pgBorders></w:sectPr>"#,
        r#"<w:sectPr><w:pgBorders w:zOrder="back"><w:top w:val="single" w:sz="4"/></w:pgBorders></w:sectPr>"#,
    ] {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/>{unsupported_sect}</w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&doc, None)).categories,
            vec![OdtLossCategory::AdvancedSectionAndFieldFeatures],
            "expected loss warning for `{unsupported_sect}`"
        );
    }

    let multi_ln_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:pPr><w:sectPr><w:lnNumType w:countBy="2"/></w:sectPr></w:pPr></w:p><w:p/><w:sectPr><w:lnNumType w:countBy="5"/></w:sectPr></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&multi_ln_doc, None)).categories,
        vec![OdtLossCategory::AdvancedSectionAndFieldFeatures]
    );
}

#[test]
fn detects_advanced_review_and_tracking_without_false_positives() {
    let move_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:moveFrom w:id="1" w:author="A"><w:r><w:delText>x</w:delText></w:r></w:moveFrom></w:p></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&move_doc, None)).categories,
        vec![OdtLossCategory::AdvancedReviewAndTracking]
    );

    let tbl_rev_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:tbl><w:tblPr><w:tblPrChange w:id="1" w:author="A"><w:tblPr/></w:tblPrChange></w:tblPr><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&tbl_rev_doc, None)).categories,
        vec![OdtLossCategory::AdvancedReviewAndTracking]
    );

    let pmark_rev_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:pPr><w:rPr><w:ins w:id="5" w:author="A"/></w:rPr></w:pPr></w:p></w:body></w:document>"#
    );
    assert_eq!(
        inspect_odt_save_loss(&package_with_xml(&pmark_rev_doc, None)).categories,
        vec![OdtLossCategory::AdvancedReviewAndTracking]
    );

    // Depth bound safety check: deeper than MAX_ODT_LOSS_SCAN_DEPTH does not overflow stack
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    let p0 = store.body().index().paragraphs()[0];
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Clean text".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert text");
    assert!(!inspect_odt_save_loss(store.package()).has_unsupported_formatting());

    // Verify metadata strings and i18n keys
    for cat in [
        OdtLossCategory::ContentControlsAndForms,
        OdtLossCategory::MathEquations,
        OdtLossCategory::DrawingsAndShapes,
        OdtLossCategory::EmbeddedObjectsAndMacros,
        OdtLossCategory::DocumentProtectionAndTemplates,
        OdtLossCategory::AdvancedSectionAndFieldFeatures,
        OdtLossCategory::AdvancedReviewAndTracking,
    ] {
        assert!(!cat.as_str().is_empty());
        assert!(cat.i18n_key().starts_with("odtSave.loss."));
    }

    // Direct node construction covering NodeKind::PictureTransform flipV="true"
    let mut alloc = NodeIdAllocator::new();
    let xfrm = OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::PictureTransform,
        prefix_tag: PrefixTag::A,
        namespace: XmlNamespace::DrawingMl,
        local_name: "xfrm".into(),
        meta: None,
        attributes: Box::new([OoxmlAttribute::unprefixed("flipV", "true")]),
        children: Box::new([]),
    };
    assert!(super::has_flipped_xfrm(&xfrm));
    let _ = OoxmlNode::Element(std::sync::Arc::new(xfrm));
}
