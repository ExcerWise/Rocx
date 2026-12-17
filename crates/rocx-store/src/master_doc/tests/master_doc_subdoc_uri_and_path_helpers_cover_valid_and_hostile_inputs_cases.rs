use super::*;

#[test]
fn master_doc_subdoc_uri_and_path_helpers_cover_valid_and_hostile_inputs() {
    use super::super::{
        MAX_SUBDOC_TARGET_LEN, decode_subdoc_target_to_path, encode_subdoc_target_uri,
        validate_subdoc_target_path,
    };
    use std::path::PathBuf;

    assert_eq!(
        decode_subdoc_target_to_path("Chapter%201.docx").unwrap(),
        PathBuf::from("Chapter 1.docx")
    );
    assert_eq!(
        decode_subdoc_target_to_path("chapters/caf%C3%A9%201.docx").unwrap(),
        PathBuf::from("chapters/café 1.docx")
    );
    assert_eq!(
        decode_subdoc_target_to_path("../shared/ch%201.docx").unwrap(),
        PathBuf::from("../shared/ch 1.docx")
    );
    assert_eq!(
        decode_subdoc_target_to_path("file:///C:/Book/ch%201.docx").unwrap(),
        PathBuf::from("C:/Book/ch 1.docx")
    );
    assert_eq!(
        decode_subdoc_target_to_path("file://localhost/C:/Book/ch%201.docx").unwrap(),
        PathBuf::from("C:/Book/ch 1.docx")
    );
    assert_eq!(
        decode_subdoc_target_to_path("file:///dir/ch%201.docx").unwrap(),
        PathBuf::from("/dir/ch 1.docx")
    );

    assert!(validate_subdoc_target_path("Chapter%201.docx").is_ok());
    assert!(validate_subdoc_target_path("../shared/ch1.docx").is_ok());
    assert!(validate_subdoc_target_path("file:///C:/Book/ch1.docx").is_ok());

    assert_eq!(
        encode_subdoc_target_uri(r"chapters\Chapter 1 (Draft #2).docx"),
        "chapters/Chapter%201%20%28Draft%20%232%29.docx"
    );
    assert_eq!(
        encode_subdoc_target_uri("file:///C:/Book/ch 1_~v2.docx"),
        "file:///C:/Book/ch%201_~v2.docx"
    );
    let roundtrip = encode_subdoc_target_uri(r"sub dir\café #1.docx");
    assert_eq!(
        decode_subdoc_target_to_path(&roundtrip).unwrap(),
        PathBuf::from("sub dir/café #1.docx")
    );

    let oversized = format!("{}.docx", "a".repeat(MAX_SUBDOC_TARGET_LEN));
    for hostile in [
        "",
        oversized.as_str(),
        "bad\0.docx",
        "bad%00.docx",
        "bad\n.docx",
        "bad%0A.docx",
        "bad\u{0007}.docx",
        "\\\\server\\share\\ch1.docx",
        "//server/share/ch1.docx",
        "/\\server\\share\\ch1.docx",
        "\\/server/share/ch1.docx",
        "http://example.com/ch1.docx",
        "https://example.com/ch1.docx",
        "ftp://example.com/ch1.docx",
        "mailto:user@example.com",
        "file://evil-host/share/ch1.docx",
        "file:/relative/ch1.docx",
        "file:///",
        "file:///C:/Book/%ZZ.docx",
        "file:///C:/Book/%FF.docx",
        "file:///%5c%5cevil-host/share/ch1.docx",
        "C:relative.docx",
        "ch1.docx:stream",
        "CON.docx",
        "PRN",
        "AUX.docx",
        "NUL.docx",
        "chapters/COM1.docx",
        "chapters/lpt9.docx",
    ] {
        assert!(
            decode_subdoc_target_to_path(hostile).is_err(),
            "expected hostile target `{hostile}` to fail decode"
        );
        assert!(
            validate_subdoc_target_path(hostile).is_err(),
            "expected hostile target `{hostile}` to fail validate"
        );
    }
}

#[test]
fn master_doc_merges_comments_threading_smartart_charts_and_hf_remaps() {
    use crate::namespaces::{DGM_NS, DSP_NS};
    use crate::opc::relationships::{REL_TYPE_CHART, REL_TYPE_DIAGRAM_DRAWING};
    use crate::opc::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE,
        CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_DIAGRAM_COLORS, CONTENT_TYPE_DIAGRAM_DATA,
        CONTENT_TYPE_DIAGRAM_LAYOUT, CONTENT_TYPE_DIAGRAM_QUICK_STYLE, CONTENT_TYPE_HEADER,
        REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE,
        REL_TYPE_COMMENTS_IDS, REL_TYPE_DIAGRAM_COLORS, REL_TYPE_DIAGRAM_DATA,
        REL_TYPE_DIAGRAM_LAYOUT, REL_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_HEADER, REL_TYPE_PACKAGE,
    };

    let build_rich_chapter = |tag: &str,
                              chart_data: &[u8],
                              img_data: &[u8],
                              comment_img: &[u8]|
     -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                    <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                    <Default Extension="xml" ContentType="application/xml"/>
                    <Default Extension="png" ContentType="image/png"/>
                    <Default Extension="xlsx" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"/>
                    <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                    <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                    <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                    <Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>
                    <Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>
                    <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                    <Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/>
                    <Override PartName="/word/commentsIds.xml" ContentType="{CONTENT_TYPE_COMMENTS_IDS}"/>
                    <Override PartName="/word/commentsExtensible.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENSIBLE}"/>
                    <Override PartName="/word/diagrams/data1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_DATA}"/>
                    <Override PartName="/word/diagrams/layout1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_LAYOUT}"/>
                    <Override PartName="/word/diagrams/colors1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_COLORS}"/>
                    <Override PartName="/word/diagrams/quickStyle1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_QUICK_STYLE}"/>
                    <Override PartName="/word/diagrams/drawing1.xml" ContentType="application/vnd.ms-office.drawingml.diagramDrawing+xml"/>
                    <Override PartName="/word/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/>
                </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                    <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                    <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                    <Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>
                    <Relationship Id="rId4" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>
                    <Relationship Id="rId5" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                    <Relationship Id="rId6" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/>
                    <Relationship Id="rId7" Type="{REL_TYPE_COMMENTS_IDS}" Target="commentsIds.xml"/>
                    <Relationship Id="rId8" Type="{REL_TYPE_COMMENTS_EXTENSIBLE}" Target="commentsExtensible.xml"/>
                    <Relationship Id="rId9" Type="{REL_TYPE_DIAGRAM_DATA}" Target="diagrams/data1.xml"/>
                    <Relationship Id="rId10" Type="{REL_TYPE_DIAGRAM_LAYOUT}" Target="diagrams/layout1.xml"/>
                    <Relationship Id="rId11" Type="{REL_TYPE_DIAGRAM_COLORS}" Target="diagrams/colors1.xml"/>
                    <Relationship Id="rId12" Type="{REL_TYPE_DIAGRAM_QUICK_STYLE}" Target="diagrams/quickStyle1.xml"/>
                    <Relationship Id="rId13" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/>
                </Relationships>"#
        );
        let hdr_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/hdr_img.png"/></Relationships>"#
        );
        let cmt_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                    <Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/cmt_img.png"/>
                    <Relationship Id="rId2" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com/{tag}" TargetMode="External"/>
                </Relationships>"#
        );
        let data_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_DIAGRAM_DRAWING}" Target="drawing1.xml"/></Relationships>"#
        );
        let drw_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="../media/hdr_img.png"/></Relationships>"#
        );
        let chart_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_PACKAGE}" Target="../embeddings/data1.xlsx"/></Relationships>"#
        );

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:dgm="{DGM_NS}" xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart">
                    <w:body>
                        <w:p>
                            <w:bookmarkStart w:id="0" w:name="Sec"/>
                            <w:commentRangeStart w:id="0"/>
                            <w:r><w:t>{tag}</w:t></w:r>
                            <w:commentRangeEnd w:id="0"/>
                            <w:r><w:commentReference w:id="0"/></w:r>
                            <w:commentRangeStart w:id="1"/>
                            <w:commentRangeEnd w:id="1"/>
                            <w:r><w:commentReference w:id="1"/></w:r>
                            <w:bookmarkEnd w:id="0"/>
                            <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><a:graphic><a:graphicData uri="{DGM_NS}"><dgm:relIds r:dm="rId9" r:lo="rId10" r:qs="rId12" r:cs="rId11"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                            <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart r:id="rId13"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                        </w:p>
                        <w:sectPr><w:headerReference w:type="default" r:id="rId4"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                    </w:body>
                </w:document>"#
        );
        let hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
                    <w:p>
                        <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                        <w:fldSimple w:instr="REF Sec \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
                        <w:fldSimple w:instr="CITATION RefTag \l 1033"><w:r><w:t>(RefTag)</w:t></w:r></w:fldSimple>
                        <w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                    </w:p>
                </w:hdr>"#
        );
        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
                    <w:comment w:id="0" w:author="Alice">
                        <w:p w14:paraId="11111111">
                            <w:hyperlink r:id="rId2"><w:r><w:t>Root {tag}</w:t></w:r></w:hyperlink>
                            <w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                        </w:p>
                    </w:comment>
                    <w:comment w:id="1" w:author="Bob">
                        <w:p w14:paraId="22222222"><w:r><w:t>Reply {tag}</w:t></w:r></w:p>
                    </w:comment>
                </w:comments>"#
        );
        let comments_ex = r#"<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml">
                <w15:commentEx w15:paraId="11111111" w15:done="0"/>
                <w15:commentEx w15:paraId="22222222" w15:paraIdParent="11111111" w15:done="1"/>
            </w15:commentsEx>"#;
        let comments_ids = r#"<w16cid:commentsIds xmlns:w16cid="http://schemas.microsoft.com/office/word/2016/wordml/cid">
                <w16cid:commentId w16cid:paraId="11111111" w16cid:durableId="AAAAAAAA"/>
                <w16cid:commentId w16cid:paraId="22222222" w16cid:durableId="BBBBBBBB"/>
            </w16cid:commentsIds>"#;
        let comments_cex = r#"<w16cex:commentsExtensible xmlns:w16cex="http://schemas.microsoft.com/office/word/2018/wordml/cex">
                <w16cex:commentExtensible w16cex:durableId="AAAAAAAA" w16cex:dateUtc="2026-01-01T00:00:00Z"/>
                <w16cex:commentExtensible w16cex:durableId="BBBBBBBB" w16cex:dateUtc="2026-01-01T00:01:00Z"/>
            </w16cex:commentsExtensible>"#;
        let data1 = format!(
            r#"<dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:dsp="{DSP_NS}"><dgm:extLst><dgm:ext uri="http://schemas.microsoft.com/office/drawing/2008/diagram"><dsp:dataModelExt relId="rId1"/></dgm:ext></dgm:extLst></dgm:dataModel>"#
        );
        let drawing1 = format!(
            r#"<dsp:drawing xmlns:dsp="{DSP_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{RELS_NS}"><dsp:spTree><dsp:sp><a:blip r:embed="rId1"/></dsp:sp></dsp:spTree></dsp:drawing>"#
        );
        let layout1 = format!(r#"<dgm:layoutDef xmlns:dgm="{DGM_NS}"/>"#);
        let colors1 = format!(r#"<dgm:colorsDef xmlns:dgm="{DGM_NS}"/>"#);
        let qs1 = format!(r#"<dgm:styleDef xmlns:dgm="{DGM_NS}"/>"#);
        let chart1 = format!(
            r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:r="{RELS_NS}"><c:externalData r:id="rId1"/></c:chartSpace>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let numbering = format!(
            r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
        );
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
            (
                "word/_rels/comments.xml.rels".to_owned(),
                cmt_rels.as_bytes(),
            ),
            (
                "word/diagrams/_rels/data1.xml.rels".to_owned(),
                data_rels.as_bytes(),
            ),
            (
                "word/diagrams/_rels/drawing1.xml.rels".to_owned(),
                drw_rels.as_bytes(),
            ),
            (
                "word/charts/_rels/chart1.xml.rels".to_owned(),
                chart_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/numbering.xml".to_owned(), numbering.as_bytes()),
            ("word/header1.xml".to_owned(), hdr.as_bytes()),
            ("word/comments.xml".to_owned(), comments.as_bytes()),
            (
                "word/commentsExtended.xml".to_owned(),
                comments_ex.as_bytes(),
            ),
            ("word/commentsIds.xml".to_owned(), comments_ids.as_bytes()),
            (
                "word/commentsExtensible.xml".to_owned(),
                comments_cex.as_bytes(),
            ),
            ("word/diagrams/data1.xml".to_owned(), data1.as_bytes()),
            ("word/diagrams/layout1.xml".to_owned(), layout1.as_bytes()),
            ("word/diagrams/colors1.xml".to_owned(), colors1.as_bytes()),
            ("word/diagrams/quickStyle1.xml".to_owned(), qs1.as_bytes()),
            ("word/diagrams/drawing1.xml".to_owned(), drawing1.as_bytes()),
            ("word/charts/chart1.xml".to_owned(), chart1.as_bytes()),
            ("word/media/hdr_img.png".to_owned(), img_data),
            ("word/media/cmt_img.png".to_owned(), comment_img),
            ("word/embeddings/data1.xlsx".to_owned(), chart_data),
        ])
        .unwrap();
        let mut pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut bib = BibliographyStore {
            selected_style: CitationStyle::Apa,
            ..BibliographyStore::default()
        };
        bib.sources.insert(
            "RefTag".to_owned(),
            BibSource {
                tag: "RefTag".to_owned(),
                source_type: BibSourceType::Book,
                title: format!("Book {tag}"),
                authors: vec![BibAuthor {
                    first: "Ada".to_owned(),
                    middle: String::new(),
                    last: "Lovelace".to_owned(),
                    corporate: None,
                }],
                year: "2024".to_owned(),
                ..BibSource::default()
            },
        );
        write_bibliography_to_package_with_parts(&mut pkg, &bib).unwrap();
        pkg
    };

    let ch1 = build_rich_chapter("One", b"XLSX_ONE", b"HDR_ONE", b"CMT_ONE");
    let ch2 = build_rich_chapter("Two", b"XLSX_TWO", b"HDR_TWO", b"CMT_TWO");

    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    let assembled = assemble_master_document(
        store.package(),
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
        true,
    )
    .expect("assemble rich chapters");
    validate_package_invariants(&assembled).expect("valid rich assembled package");

    // 1) Comments + threading + comment-owned media/hyperlinks merged without ID collisions.
    let comments_part = assembled
        .part(&PartId::new("word/comments.xml").unwrap())
        .expect("merged comments.xml");
    let comment_elems: Vec<&crate::OoxmlElement> = comments_part
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element().map(std::sync::Arc::as_ref))
        .filter(|e| e.kind == crate::NodeKind::Comment)
        .collect();
    assert_eq!(comment_elems.len(), 4);
    let cmt_ids: std::collections::BTreeSet<&str> = comment_elems
        .iter()
        .filter_map(|e| e.wml_attr("id"))
        .collect();
    assert_eq!(cmt_ids.len(), 4, "all 4 comment IDs must be unique");

    let cmt_ex = assembled
        .part(&PartId::new("word/commentsExtended.xml").unwrap())
        .expect("merged commentsExtended.xml");
    assert_eq!(cmt_ex.root.children.len(), 4);
    // Reply paraIdParent in ch2 must point to ch2's remapped root paraId (not ch1's "11111111").
    let ch2_root_para_id = comment_elems[2].children[0]
        .as_element()
        .unwrap()
        .attr(&crate::XmlNamespace::W14, "paraId")
        .unwrap()
        .to_owned();
    let ch2_reply_para_id = comment_elems[3].children[0]
        .as_element()
        .unwrap()
        .attr(&crate::XmlNamespace::W14, "paraId")
        .unwrap()
        .to_owned();
    assert_ne!(ch2_root_para_id, "11111111");
    let ch2_reply_ex = cmt_ex.root.children[3].as_element().unwrap();
    assert_eq!(
        ch2_reply_ex
            .attr(&crate::XmlNamespace::W15, "paraId")
            .unwrap()
            .to_ascii_uppercase(),
        ch2_reply_para_id.to_ascii_uppercase()
    );
    assert_eq!(
        ch2_reply_ex
            .attr(&crate::XmlNamespace::W15, "paraIdParent")
            .unwrap()
            .to_ascii_uppercase(),
        ch2_root_para_id.to_ascii_uppercase()
    );

    let cmt_ids_part = assembled
        .part(&PartId::new("word/commentsIds.xml").unwrap())
        .expect("merged commentsIds.xml");
    assert_eq!(cmt_ids_part.root.children.len(), 4);
    let cmt_cex_part = assembled
        .part(&PartId::new("word/commentsExtensible.xml").unwrap())
        .expect("merged commentsExtensible.xml");
    assert_eq!(cmt_cex_part.root.children.len(), 4);
    // Verify durableId remapping matches between commentsIds and commentsExtensible.
    let ch2_durable_in_ids = cmt_ids_part.root.children[2]
        .as_element()
        .unwrap()
        .attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "durableId")
        .unwrap()
        .value
        .to_string();
    let ch2_durable_in_cex = cmt_cex_part.root.children[2]
        .as_element()
        .unwrap()
        .attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "durableId")
        .unwrap()
        .value
        .to_string();
    assert_ne!(ch2_durable_in_ids, "AAAAAAAA");
    assert_eq!(ch2_durable_in_ids, ch2_durable_in_cex);

    assert!(
        assembled
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CMT_ONE")
    );
    assert!(
        assembled
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CMT_TWO")
    );

    // 2) SmartArt + Charts + nested embeddings/drawings preserved for both chapters.
    assert!(
        assembled
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"XLSX_ONE")
    );
    assert!(
        assembled
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"XLSX_TWO")
    );
    assert!(
        assembled
            .parts()
            .keys()
            .any(|p| p.as_str().starts_with("word/diagrams/subdoc_1_drawing"))
    );
    assert!(
        assembled
            .parts()
            .keys()
            .any(|p| p.as_str().starts_with("word/diagrams/subdoc_2_drawing"))
    );
    assert!(
        assembled
            .parts()
            .keys()
            .any(|p| p.as_str().starts_with("word/charts/subdoc_1_chart"))
    );
    assert!(
        assembled
            .parts()
            .keys()
            .any(|p| p.as_str().starts_with("word/charts/subdoc_2_chart"))
    );

    // 3) Header/Footer remapped numId, bm_name, bib_tag for ch2!
    let ch2_hdr_id = assembled
        .parts()
        .keys()
        .find(|p| p.as_str().starts_with("word/header_subdoc_2_"))
        .expect("ch2 header part")
        .clone();
    let ch2_hdr = assembled.part(&ch2_hdr_id).unwrap();
    let mut ch2_hdr_instrs = Vec::new();
    collect_field_instrs(&ch2_hdr.root, &mut ch2_hdr_instrs);
    assert!(
        ch2_hdr_instrs.iter().any(|i| i.contains("Sec_ch2")),
        "ch2 header must remap bookmark REF to Sec_ch2, got {ch2_hdr_instrs:?}"
    );
    assert!(
        ch2_hdr_instrs.iter().any(|i| i.contains("RefTag_ch2")),
        "ch2 header must remap CITATION to RefTag_ch2, got {ch2_hdr_instrs:?}"
    );
    // Check numId in ch2 header was remapped from 1 to 2.
    let serialized_ch2_hdr =
        String::from_utf8(crate::serialize::serialize_ooxml_part(ch2_hdr).unwrap()).unwrap();
    assert!(
        serialized_ch2_hdr.contains(r#"w:val="2""#),
        "ch2 header numId should remap to 2: {serialized_ch2_hdr}"
    );

    let bytes = assembled.to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    validate_package_invariants(&reopened).unwrap();
}

#[test]
fn master_doc_expand_collapse_extract_and_merge_subdoc_packages_roundtrip() {
    use super::super::{
        collapse_expanded_master_package, extract_blocks_to_subdocument_package,
        merge_subdoc_packages, merge_subdocs_into_master_with_spans,
    };
    use crate::opc::{CONTENT_TYPE_THEME, REL_TYPE_THEME};

    // Build master with cover paragraph, custom style, theme, and 2 subdoc links.
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/>
            </Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t>Master Cover</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="MasterHeading"><w:name w:val="MasterHeading"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let theme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="RocxTheme"><a:themeElements/></a:theme>"#;
    let master_bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/theme/theme1.xml".to_owned(), theme.as_bytes()),
    ])
    .unwrap();
    let master_pkg = OoxmlPackage::from_bytes(&master_bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;

    let mut store = TreePackageStore::new(master_pkg);
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    let authored_entries = list_master_subdocs(store.package());

    let ch1 = build_chapter_package(
        "Chapter One",
        b"CH1_PNG",
        "https://example.com/1",
        "BmOne",
        "NoteOne",
        Some("StyleOne"),
        Some(BibSource {
            tag: "Cite1".to_owned(),
            source_type: BibSourceType::Book,
            title: "Book One".to_owned(),
            authors: vec![BibAuthor {
                first: "A".to_owned(),
                middle: String::new(),
                last: "Author".to_owned(),
                corporate: None,
            }],
            year: "2024".to_owned(),
            ..BibSource::default()
        }),
    );
    let ch2 = build_chapter_package(
        "Chapter Two",
        b"CH2_PNG",
        "https://example.com/2",
        "BmTwo",
        "NoteTwo",
        Some("StyleTwo"),
        None,
    );

    // 1) Expand with spans.
    let (expanded, spans) = merge_subdocs_into_master_with_spans(
        store.package(),
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
        true,
    )
    .expect("expand with spans");
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0].rel_id, authored_entries[0].rel_id);
    assert_eq!(spans[0].target_path, "ch1.docx");
    assert!(spans[0].leading_break_id.is_some());
    assert!(spans[0].trailing_break_id.is_some());
    assert_eq!(spans[1].rel_id, authored_entries[1].rel_id);
    assert_eq!(spans[1].target_path, "ch2.docx");

    // 2) Extract chapter 1 blocks back into a fresh package (base_subdoc = None -> inherits styles + theme).
    let extracted_fresh =
        extract_blocks_to_subdocument_package(&expanded, &spans[0].block_ids, None, None)
            .expect("extract fresh subdoc");
    validate_package_invariants(&extracted_fresh).expect("valid fresh extracted");
    assert!(
        extracted_fresh
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CH1_PNG")
    );
    assert!(
        !extracted_fresh
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CH2_PNG")
    );
    assert!(
        extracted_fresh
            .relationships()
            .for_owner(Some(extracted_fresh.main_part_id()))
            .iter()
            .any(|r| r.rel_type == REL_TYPE_THEME)
    );
    let fresh_styles = extracted_fresh
        .part(&PartId::new("word/styles.xml").unwrap())
        .unwrap();
    assert!(
        fresh_styles
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .any(|e| e.wml_attr("styleId") == Some("MasterHeading"))
    );

    // 3) Extract chapter 1 blocks onto `base_subdoc = Some(&ch1)` -> preserves ch1's settings/theme.
    let extracted_roundtrip =
        extract_blocks_to_subdocument_package(&expanded, &spans[0].block_ids, None, Some(&ch1))
            .expect("extract with base_subdoc");
    validate_package_invariants(&extracted_roundtrip).expect("valid base_subdoc extracted");
    assert!(
        extracted_roundtrip
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CH1_PNG")
    );
    assert!(
        !extracted_roundtrip
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CH2_PNG")
    );
    let rt_bytes = extracted_roundtrip.to_bytes().unwrap();
    let _ = OoxmlPackage::from_bytes(&rt_bytes, &ResourceLimits::DEFAULT).unwrap();

    // 4) Collapse expanded master package back to <w:p><w:subDoc/></w:p> links.
    let collapsed = collapse_expanded_master_package(&expanded, &spans).expect("collapse expanded");
    validate_package_invariants(&collapsed).expect("valid collapsed");
    let collapsed_entries = list_master_subdocs(&collapsed);
    assert_eq!(collapsed_entries.len(), 2);
    assert_eq!(collapsed_entries[0].rel_id, authored_entries[0].rel_id);
    assert_eq!(collapsed_entries[0].target_path, "ch1.docx");
    assert_eq!(collapsed_entries[1].rel_id, authored_entries[1].rel_id);
    assert_eq!(collapsed_entries[1].target_path, "ch2.docx");
    let mut collapsed_texts = Vec::new();
    collect_all_para_texts(&collapsed.main_part().root, &mut collapsed_texts);
    assert_eq!(
        collapsed_texts
            .into_iter()
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>(),
        vec!["Master Cover"]
    );

    // 5) Merge subdoc packages directly.
    let merged_pkg = merge_subdoc_packages(&ch1, &[&ch2], true).expect("merge_subdoc_packages");
    validate_package_invariants(&merged_pkg).expect("valid merged subdoc package");
    let mut merged_texts = Vec::new();
    collect_all_para_texts(&merged_pkg.main_part().root, &mut merged_texts);
    assert!(merged_texts.contains(&"Chapter OneLink".to_owned()));
    assert!(merged_texts.contains(&"Chapter TwoLink".to_owned()));
    assert!(
        merged_pkg
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CH1_PNG")
    );
    assert!(
        merged_pkg
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CH2_PNG")
    );

    // 6) Collapse still restores subDoc link when all body blocks of a span were deleted.
    let mut span_deleted_spans = spans.clone();
    span_deleted_spans[1].block_ids.clear();
    let collapsed_empty_span = collapse_expanded_master_package(&expanded, &span_deleted_spans)
        .expect("collapse with deleted span blocks");
    validate_package_invariants(&collapsed_empty_span).expect("valid collapsed empty span");
    assert_eq!(list_master_subdocs(&collapsed_empty_span).len(), 2);
}
