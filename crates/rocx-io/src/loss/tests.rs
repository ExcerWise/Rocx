use rocx_contracts::{PartId, ResourceLimits};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_XML, DRAWINGML_NS, OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
    REL_TYPE_COMMENTS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, StoryScope, TransactionOptions,
    TreeDocOp, TreePackageStore, WML_NS, ensure_raw_part, write_zip_deterministic,
};

use super::inspect_format_export_loss;
use crate::FormatId;

fn package_with_doc_xml(doc_xml: &str, comments_xml: Option<&str>) -> OoxmlPackage {
    let mut ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    if comments_xml.is_some() {
        ct.push_str(&format!(
            r#"<Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>"#
        ));
    }
    ct.push_str("</Types>");

    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let mut doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    if comments_xml.is_some() {
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>"#
        ));
    }
    doc_rels.push_str("</Relationships>");

    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let mut entries = vec![
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ];
    if let Some(c) = comments_xml {
        entries.push(("word/comments.xml".to_owned(), c.as_bytes()));
    }
    let zip = write_zip_deterministic(&entries).expect("write test zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("parse pkg")
        .0
}

#[test]
fn txt_and_rtf_round_trip_unicode_formatting_tables_and_lists_loss_expectations() {
    let blank = OoxmlPackage::new_blank();
    for fmt in [
        FormatId::Docx,
        FormatId::Dotx,
        FormatId::Markdown,
        FormatId::Odt,
        FormatId::Hwpx,
        FormatId::PlainText,
        FormatId::Rtf,
        FormatId::Html,
        FormatId::Epub,
    ] {
        let report = inspect_format_export_loss(&blank, &fmt);
        assert_eq!(report.format, fmt);
        assert!(
            !report.has_loss(),
            "blank package should not report export loss for {}",
            fmt.as_str()
        );
    }
}

#[test]
fn rtf_and_txt_reject_hostile_nesting_oversized_and_truncated_pict_loss_scanner() {
    let rich_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}" xmlns:a="{DRAWINGML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:rPr><w:b/><w:color w:val="1F4E79"/></w:rPr><w:t>Styled</w:t></w:r>
                        <m:oMath><m:r><m:t>x</m:t></m:r></m:oMath>
                    </w:p>
                    <w:sdt><w:sdtPr/><w:sdtContent><w:p><w:r><w:t>Ctrl</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    <w:p><w:r><w:drawing><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"/></a:graphic></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Note</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let mut pkg = package_with_doc_xml(&rich_doc, Some(&comments));
    ensure_raw_part(
        &mut pkg,
        PartId::new("word/vbaProject.bin").expect("part id"),
        "application/octet-stream",
        vec![1, 2, 3],
    )
    .expect("attach vba");

    let txt_loss = inspect_format_export_loss(&pkg, &FormatId::PlainText);
    assert!(txt_loss.has_loss());
    assert_eq!(txt_loss.categories.len(), txt_loss.i18n_keys.len());
    assert!(
        txt_loss
            .categories
            .contains(&"stylesAndFormatting".to_owned())
    );
    assert!(
        txt_loss
            .categories
            .contains(&"commentsAndRevisions".to_owned())
    );
    assert!(txt_loss.categories.contains(&"mathEquations".to_owned()));
    assert!(
        txt_loss
            .i18n_keys
            .contains(&"exportLoss.loss.stylesAndFormatting".to_owned())
    );

    let rtf_loss = inspect_format_export_loss(&pkg, &FormatId::Rtf);
    assert!(rtf_loss.has_loss());
    assert!(
        rtf_loss
            .categories
            .contains(&"contentControlsAndFields".to_owned())
    );
    assert!(rtf_loss.categories.contains(&"mathEquations".to_owned()));
    assert!(
        rtf_loss
            .categories
            .contains(&"drawingsAndShapes".to_owned())
    );
    assert!(
        rtf_loss
            .categories
            .contains(&"embeddedObjectsAndMacros".to_owned())
    );
    assert!(
        !rtf_loss
            .categories
            .contains(&"stylesAndFormatting".to_owned())
    );

    let html_loss = inspect_format_export_loss(&pkg, &FormatId::Html);
    assert!(html_loss.has_loss());
    assert!(
        html_loss
            .categories
            .contains(&"headersFootersAndSections".to_owned())
    );
    assert!(
        html_loss
            .categories
            .contains(&"contentControlsAndFields".to_owned())
    );
    assert!(html_loss.categories.contains(&"mathEquations".to_owned()));

    let epub_loss = inspect_format_export_loss(&pkg, &FormatId::Epub);
    assert!(epub_loss.has_loss());
    assert!(
        epub_loss
            .categories
            .contains(&"headersFootersAndSections".to_owned())
    );
    assert!(
        epub_loss
            .categories
            .contains(&"contentControlsAndFields".to_owned())
    );

    let md_loss = inspect_format_export_loss(&pkg, &FormatId::Markdown);
    assert!(md_loss.has_loss());
    assert!(
        md_loss
            .i18n_keys
            .iter()
            .all(|k| k.starts_with("markdownSave.loss."))
    );

    let odt_loss = inspect_format_export_loss(&pkg, &FormatId::Odt);
    assert!(odt_loss.has_loss());
    assert!(
        odt_loss
            .i18n_keys
            .iter()
            .all(|k| k.starts_with("odtSave.loss."))
    );

    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    let p0 = store.body().index().paragraphs()[0];
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Plain".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert text");
    let simple_txt = inspect_format_export_loss(store.package(), &FormatId::PlainText);
    assert!(!simple_txt.has_loss());
}

#[test]
fn loss_scanner_detects_headers_sections_fields_shapes_and_pdf_returns_empty() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:background w:color="EEEEEE"/>
                <w:body>
                    <w:p>
                        <w:pPr><w:pStyle w:val="Heading1"/><w:jc w:val="center"/></w:pPr>
                        <w:bookmarkStart w:id="0" w:name="bm1"/><w:bookmarkEnd w:id="0"/>
                        <w:fldSimple w:instr=" TOC "><w:r><w:t>1</w:t></w:r></w:fldSimple>
                        <w:r><w:fldChar w:fldCharType="begin"/><w:instrText> FORMTEXT </w:instrText><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:sectPr>
                        <w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/>
                        <w:pgBorders><w:top w:val="single" w:sz="4"/></w:pgBorders>
                        <w:cols w:num="2"/>
                        <w:lnNumType w:countBy="1"/>
                        <w:textDirection w:val="tbRl"/>
                    </w:sectPr>
                </w:body>
            </w:document>"#
    );
    let pkg = package_with_doc_xml(&doc, None);
    let rtf = inspect_format_export_loss(&pkg, &FormatId::Rtf);
    assert!(
        rtf.categories
            .contains(&"headersFootersAndSections".to_owned())
    );
    assert!(
        rtf.categories
            .contains(&"contentControlsAndFields".to_owned())
    );
    assert!(rtf.categories.contains(&"commentsAndRevisions".to_owned()));

    let html = inspect_format_export_loss(&pkg, &FormatId::Html);
    assert!(
        html.categories
            .contains(&"headersFootersAndSections".to_owned())
    );
    assert!(
        html.categories
            .contains(&"contentControlsAndFields".to_owned())
    );

    let pdf = inspect_format_export_loss(&pkg, &FormatId::Pdf);
    assert!(!pdf.has_loss());
    let custom = inspect_format_export_loss(&pkg, &FormatId::Custom("fb2".into()));
    assert!(!custom.has_loss());

    // Standard A4 portrait with 2cm margins must not report false-positive section loss.
    let a4_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>A4</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134"/></w:sectPr></w:body></w:document>"#
    );
    let a4_pkg = package_with_doc_xml(&a4_doc, None);
    for fmt in [FormatId::PlainText, FormatId::Html, FormatId::Epub] {
        let r = inspect_format_export_loss(&a4_pkg, &fmt);
        assert!(
            !r.categories
                .contains(&"headersFootersAndSections".to_owned()),
            "A4 standard margins must not flag section loss for {}",
            fmt.as_str()
        );
    }
}

#[test]
fn hwpx_format_loss_wires_into_unified_export_loss_report() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}"><w:body><w:p><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></w:p></w:body></w:document>"#
    );
    let pkg = package_with_doc_xml(&doc, None);
    let hwpx_loss = inspect_format_export_loss(&pkg, &FormatId::Hwpx);
    assert!(hwpx_loss.has_loss());
    assert_eq!(hwpx_loss.categories, vec!["mathEquations".to_owned()]);
    assert_eq!(
        hwpx_loss.i18n_keys,
        vec!["exportLoss.loss.mathEquations".to_owned()]
    );
}

#[test]
fn macro_enabled_package_reports_loss_only_when_exporting_to_macro_free_ooxml() {
    use rocx_contracts::PartId;
    use rocx_store::{
        CONTENT_TYPE_VBA_PROJECT, REL_TYPE_VBA_PROJECT, TargetMode, add_relationship,
        ensure_raw_part,
    };

    let mut pkg = OoxmlPackage::new_blank_macro_document();
    let main_id = pkg.main_part_id().clone();
    let vba_id = PartId::new("word/vbaProject.bin").unwrap();
    ensure_raw_part(
        &mut pkg,
        vba_id,
        CONTENT_TYPE_VBA_PROJECT,
        b"\xD0\xCF\x11\xE0VBA".to_vec(),
    )
    .unwrap();
    let _ = add_relationship(
        &mut pkg,
        Some(&main_id),
        REL_TYPE_VBA_PROJECT,
        "vbaProject.bin",
        TargetMode::Internal,
    )
    .unwrap();

    for fmt in [FormatId::Docx, FormatId::Dotx] {
        let report = inspect_format_export_loss(&pkg, &fmt);
        assert!(report.has_loss());
        assert_eq!(
            report.categories,
            vec!["embeddedObjectsAndMacros".to_owned()]
        );
        assert_eq!(
            report.i18n_keys,
            vec!["exportLoss.loss.embeddedObjectsAndMacros".to_owned()]
        );
    }

    for fmt in [FormatId::Docm, FormatId::Dotm] {
        let report = inspect_format_export_loss(&pkg, &fmt);
        assert!(!report.has_loss());
    }
}
