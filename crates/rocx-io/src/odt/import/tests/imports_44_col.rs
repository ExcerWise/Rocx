use super::*;

#[test]
fn imports_44_col_table_with_22_horizontal_spans_and_header_cell_scope() {
    let mut row_cells = String::new();
    for i in 0..22 {
        let _ = std::fmt::Write::write_fmt(
            &mut row_cells,
            format_args!(
                r#"<table:table-cell table:number-columns-spanned="2"><text:p>S{i}</text:p></table:table-cell><table:covered-table-cell/>"#
            ),
        );
    }
    let styles = wrap_styles(
        r##"
            <office:automatic-styles>
                <style:style style:name="HdrCellShade" style:family="table-cell">
                    <style:table-cell-properties fo:background-color="#ffeedd"/>
                </style:style>
                <style:page-layout style:name="pm1">
                    <style:page-layout-properties fo:page-width="8.5in" fo:page-height="11in" fo:margin="1in"/>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pm1">
                    <style:header>
                        <table:table>
                            <table:table-column/>
                            <table:table-row table:number-rows-repeated="3">
                                <table:table-cell table:style-name="HdrCellShade"><text:p/></table:table-cell>
                            </table:table-row>
                        </table:table>
                    </style:header>
                </style:master-page>
            </office:master-styles>
            "##,
    );
    let content = wrap_content(
        "",
        &format!(
            r#"<table:table><table:table-column table:number-columns-repeated="44"/><table:table-row>{row_cells}</table:table-row></table:table>"#
        ),
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("44-col span table");
    assert!(
        !res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Truncated)
    );
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert_eq!(doc_xml.matches("<w:gridCol ").count(), 44);
    assert_eq!(doc_xml.matches(r#"<w:gridSpan w:val="2"/>"#).count(), 22);
    let hdr_xml = part_xml_str(&res.package, "word/header1.xml");
    assert_eq!(hdr_xml.matches("<w:tr>").count(), 3);
    assert!(hdr_xml.contains(r#"w:fill="FFEEDD""#));
}

#[test]
fn imports_nested_named_spans_preserve_outer_link_and_char_styles() {
    let styles = wrap_styles(
        r##"
            <office:styles>
                <style:style style:name="Strong_20_Emphasis" style:family="text">
                    <style:text-properties fo:font-weight="bold"/>
                </style:style>
                <style:style style:name="Emphasis" style:family="text">
                    <style:text-properties fo:font-style="italic"/>
                </style:style>
            </office:styles>
            "##,
    );
    let content = wrap_content(
        "",
        r#"
            <text:p>
                <text:a xlink:href="https://example.com/nested"><text:span text:style-name="Emphasis">LinkItal</text:span></text:a>
                <text:span text:style-name="Strong_20_Emphasis"><text:span text:style-name="Emphasis">BoldItal</text:span></text:span>
            </text:p>
            "#,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import nested spans");
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert!(doc_xml.contains(
            r#"<w:r><w:rPr><w:rStyle w:val="Emphasis"/><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr><w:t>LinkItal</w:t></w:r>"#
        ));
    assert!(doc_xml.contains(
        r#"<w:r><w:rPr><w:rStyle w:val="Emphasis"/><w:b/><w:bCs/></w:rPr><w:t>BoldItal</w:t></w:r>"#
    ));

    let custom_styles = wrap_styles(
        r##"
            <office:styles>
                <style:style style:name="Internet_20_link" style:family="text">
                    <style:text-properties fo:color="#008000" style:text-underline-style="solid" style:text-underline-type="single"/>
                </style:style>
                <style:style style:name="Emphasis" style:family="text">
                    <style:text-properties fo:font-style="italic"/>
                </style:style>
            </office:styles>
            "##,
    );
    let custom_content = wrap_content(
        "",
        r#"<text:p><text:span text:style-name="Internet_20_link"><text:span text:style-name="Emphasis">CustomLink</text:span></text:span></text:p>"#,
    );
    let custom_odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &custom_styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &custom_content,
            media_type: "text/xml",
        },
    ]);
    let custom_res =
        import_odt_to_package(&custom_odt, &ImportOptions::default()).expect("custom link");
    let custom_doc = part_xml_str(&custom_res.package, "word/document.xml");
    assert!(custom_doc.contains(
            r#"<w:r><w:rPr><w:rStyle w:val="Emphasis"/><w:color w:val="008000"/><w:u w:val="single"/></w:rPr><w:t>CustomLink</w:t></w:r>"#
        ));
}

#[test]
fn imports_continued_list_without_style_keeps_numbering_on_start_value() {
    let styles = wrap_styles(
        r#"
            <office:styles>
                <text:list-style style:name="NumList">
                    <text:list-level-style-number text:level="1" style:num-format="1" style:num-suffix="."/>
                </text:list-style>
            </office:styles>
            "#,
    );
    let content = wrap_content(
        "",
        r#"
            <text:list text:style-name="NumList">
                <text:list-item><text:p>One</text:p></text:list-item>
            </text:list>
            <text:list text:continue-numbering="true">
                <text:list-item text:start-value="10"><text:p>Ten</text:p></text:list-item>
                <text:list-item><text:p>Eleven</text:p></text:list-item>
            </text:list>
            "#,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);

    let res =
        import_odt_to_package(&odt, &ImportOptions::default()).expect("import continued list");
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    let num_xml = part_xml_str(&res.package, "word/numbering.xml");
    assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Ten"#));
    assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Eleven"#));
    assert!(num_xml.contains(
            r#"<w:num w:numId="4"><w:abstractNumId w:val="3"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="10"/></w:lvlOverride></w:num>"#
        ));
    assert!(!num_xml.contains(r#"<w:num w:numId="4"><w:abstractNumId w:val="1"/>"#));
}

#[test]
fn imports_block_level_format_change_before_paragraph() {
    let content = wrap_content(
        "",
        r#"
            <text:tracked-changes>
                <text:changed-region xml:id="ctFmt"><text:format-change><office:change-info><dc:creator>Bob</dc:creator></office:change-info></text:format-change></text:changed-region>
                <text:changed-region xml:id="ctEmpty"><text:format-change><office:change-info><dc:creator>Bob</dc:creator></office:change-info></text:format-change></text:changed-region>
            </text:tracked-changes>
            <text:change-start text:change-id="ctFmt"/>
            <text:p>ChangedBlock</text:p>
            <text:change-end text:change-id="ctFmt"/>
            <text:change-start text:change-id="ctEmpty"/>
            <text:change-end text:change-id="ctEmpty"/>
            <text:p>Untouched</text:p>
            "#,
    );
    let odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &content,
        media_type: "text/xml",
    }]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import fmt change");
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert_eq!(doc_xml.matches("<w:pPrChange ").count(), 1);
    assert!(doc_xml.contains("ChangedBlock"));
    assert!(doc_xml.contains("<w:p><w:r><w:t>Untouched</w:t></w:r></w:p>"));
}

#[test]
fn imports_subsequent_section_without_first_header_shows_default_on_page_one() {
    let styles = wrap_styles(
        r#"
            <office:styles>
                <style:style style:name="Standard" style:family="paragraph"/>
            </office:styles>
            <office:automatic-styles>
                <style:page-layout style:name="pm1">
                    <style:page-layout-properties fo:page-width="8.5in" fo:page-height="11in" fo:margin="1in"/>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pm1">
                    <loext:header-first><text:p>Sec1First</text:p></loext:header-first>
                    <style:header><text:p>Sec1Def</text:p></style:header>
                </style:master-page>
                <style:master-page style:name="SecondSec" style:page-layout-name="pm1">
                    <style:header><text:p>Sec2Def</text:p></style:header>
                </style:master-page>
            </office:master-styles>
            "#,
    );
    let content = wrap_content(
        r#"
            <style:style style:name="PSec2" style:family="paragraph" style:master-page-name="SecondSec">
                <style:paragraph-properties style:page-number="1"/>
            </style:style>
            "#,
        r#"
            <text:p>Section One</text:p>
            <text:p text:style-name="PSec2">Section Two</text:p>
            "#,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import sections");
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert_eq!(doc_xml.matches("<w:titlePg/>").count(), 1);

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(fonts);
    let laid = layout_document_full(&res.package, &measurer, None, &LayoutOptions::default())
        .expect("layout 2-section document");
    assert_eq!(laid.pages.len(), 2);
    assert_eq!(
        laid.pages[0].headers[0].role,
        rocx_layout::HeaderFooterRole::HeaderFirst
    );
    assert!(
        part_xml_str(&res.package, laid.pages[0].headers[0].part_id.as_str()).contains("Sec1First")
    );
    assert_eq!(
        laid.pages[1].headers[0].role,
        rocx_layout::HeaderFooterRole::HeaderDefault
    );
    assert!(
        part_xml_str(&res.package, laid.pages[1].headers[0].part_id.as_str()).contains("Sec2Def")
    );
}

#[test]
fn odt_import_clamps_or_rejects_malformed_drop_cap_and_line_numbering_attrs() {
    use rocx_contracts::{DropCapMode, DropCapSpec, HyphenationSettings, LineNumberingSpec};
    use rocx_store::{
        read_drop_cap_spec, read_hyphenation_settings, read_section_line_numbering,
        validate_package_invariants,
    };

    let styles = wrap_styles(
        r##"
            <office:styles>
                <style:default-style style:family="paragraph">
                    <style:paragraph-properties fo:hyphenation-ladder-count="9999"/>
                    <style:text-properties fo:hyphenate="true" fo:hyphenation-remain-char-count="999999" fo:hyphenation-push-char-count="-4"/>
                </style:default-style>
                <style:style style:name="Standard" style:family="paragraph"/>
                <text:linenumbering-configuration text:number-lines="true" text:increment="0" text:offset="-20pt" text:restart-on-page="true"/>
            </office:styles>
            <office:automatic-styles>
                <style:page-layout style:name="pmBad">
                    <style:page-layout-properties fo:page-width="8.5in" fo:page-height="11in" fo:margin="1in" fo:border="999pt solid #123456" fo:padding="999pt" fo:background-color="not-a-color"/>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pmBad"/>
            </office:master-styles>
            "##,
    );
    let content = wrap_content(
        r##"
            <style:style style:name="PDropBad" style:family="paragraph" style:parent-style-name="Standard">
                <style:paragraph-properties text:number-lines="false">
                    <style:drop-cap style:lines="-5" style:length="999" style:distance="NaNpt"/>
                </style:paragraph-properties>
            </style:style>
            "##,
        r##"
            <text:p text:style-name="PDropBad">Malformed drop cap paragraph text</text:p>
            "##,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default())
        .expect("malformed ODT attrs must clamp cleanly without error/panic");
    validate_package_invariants(&res.package).expect("valid package invariants");
    assert!(
        !res.warnings.is_empty(),
        "expected warnings for malformed ODT attributes"
    );

    let body = res
        .package
        .main_part()
        .root
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .expect("body");
    let first_p = body
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("p"))
        .expect("first para");

    let dc = read_drop_cap_spec(first_p).expect("clamped drop cap");
    assert_eq!(dc.mode, DropCapMode::Dropped);
    assert!(
        (DropCapSpec::MIN_LINES..=DropCapSpec::MAX_LINES).contains(&dc.lines),
        "clamped lines={}",
        dc.lines
    );
    assert_eq!(dc.distance_twips, 0);
    assert_eq!(dc.char_count, DropCapSpec::MAX_CHARS);
    dc.validate().expect("clamped drop cap validates");

    let ln = read_section_line_numbering(&res.package, None).expect("clamped line numbering");
    assert_eq!(ln.count_by, LineNumberingSpec::MIN_COUNT_BY);
    assert_eq!(ln.distance_twips, Some(0));
    ln.validate().expect("clamped line numbering validates");

    let hyph = read_hyphenation_settings(&res.package);
    assert!(hyph.auto_hyphenation);
    assert_eq!(hyph.min_leading_chars, HyphenationSettings::MAX_EDGE_CHARS);
    assert_eq!(hyph.min_trailing_chars, HyphenationSettings::MIN_EDGE_CHARS);
    assert_eq!(
        hyph.consecutive_hyphen_limit,
        HyphenationSettings::MAX_CONSECUTIVE_LIMIT
    );
    hyph.validate().expect("clamped hyphenation validates");

    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert!(
        !doc_xml.contains("<w:background"),
        "invalid fo:background-color must not emit w:background: {doc_xml}"
    );
    assert_layout_succeeds(&res.package);
}

#[test]
fn imports_whole_word_drop_cap_standalone_drop_cap_and_empty_drop_cap() {
    use rocx_contracts::{DropCapMode, DropCapSpec};
    use rocx_store::{read_drop_cap_spec, validate_package_invariants};

    let content = wrap_content(
        r#"
            <style:style style:name="PDropWord" style:family="paragraph">
                <style:paragraph-properties>
                    <style:drop-cap style:lines="4" style:length="word"/>
                </style:paragraph-properties>
            </style:style>
            <style:style style:name="PDropSingle" style:family="paragraph">
                <style:paragraph-properties>
                    <style:drop-cap style:lines="3" style:length="1"/>
                </style:paragraph-properties>
            </style:style>
            "#,
        r#"
            <text:p text:style-name="PDropWord">Word body follows</text:p>
            <text:p text:style-name="PDropSingle">X</text:p>
            <text:p text:style-name="PDropSingle"/>
            "#,
    );
    let odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &content,
        media_type: "text/xml",
    }]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import");
    validate_package_invariants(&res.package).expect("valid package");
    let body = res
        .package
        .main_part()
        .root
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .expect("body");
    let paras: Vec<_> = body
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .filter(|e| e.is_wml("p"))
        .collect();
    assert_eq!(paras.len(), 4);
    assert_eq!(
        read_drop_cap_spec(paras[0]),
        Some(DropCapSpec {
            mode: DropCapMode::Dropped,
            lines: 4,
            char_count: 4,
            ..DropCapSpec::default()
        })
    );
    assert!(read_drop_cap_spec(paras[1]).is_none());
    assert_eq!(
        read_drop_cap_spec(paras[2]),
        Some(DropCapSpec {
            mode: DropCapMode::Dropped,
            lines: 3,
            char_count: 1,
            ..DropCapSpec::default()
        })
    );
    assert!(read_drop_cap_spec(paras[3]).is_none());
}

#[test]
fn imports_coalesced_rpr_skips_wrapper_start_value_and_dedups_blank_hf() {
    let styles = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-styles xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:fo="{ODF_FO_NS}">
                <office:styles>
                    <style:style style:name="PBold" style:family="paragraph">
                        <style:text-properties fo:font-weight="bold"/>
                    </style:style>
                    <text:list-style style:name="LNum">
                        <text:list-level-style-number text:level="1" style:num-format="1"/>
                        <text:list-level-style-number text:level="2" style:num-format="1"/>
                    </text:list-style>
                </office:styles>
                <office:automatic-styles>
                    <style:page-layout style:name="Mpm1"/>
                    <style:style style:name="TBoldCs" style:family="text">
                        <style:text-properties style:font-weight-complex="bold"/>
                    </style:style>
                </office:automatic-styles>
                <office:master-styles>
                    <style:master-page style:name="Standard" style:page-layout-name="Mpm1">
                        <style:footer><text:p>Ftr</text:p></style:footer>
                        <style:footer-first><text:p>Ftr</text:p></style:footer-first>
                    </style:master-page>
                    <style:master-page style:name="MP2" style:page-layout-name="Mpm1">
                        <style:footer><text:p></text:p></style:footer>
                    </style:master-page>
                </office:master-styles>
            </office:document-styles>"#
        )
        .into_bytes();
    let content = wrap_content(
        r#"<style:style style:name="PMP2" style:family="paragraph" style:master-page-name="MP2"/>"#,
        r#"
            <text:p text:style-name="PBold"><text:span text:style-name="TBoldCs">PartA </text:span>PartB</text:p>
            <text:list text:style-name="LNum">
                <text:list-item text:start-value="1">
                    <text:list>
                        <text:list-item text:start-value="3"><text:p>DeepItem</text:p></text:list-item>
                    </text:list>
                </text:list-item>
            </text:list>
            <text:p text:style-name="PMP2">Sec2</text:p>
            "#,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);
    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import");
    let doc = res.package.main_part();
    let digest = rocx_store::semantic_digest(&res.package);
    let main = digest
        .stories
        .iter()
        .find(|s| s.part_name == "word/document.xml")
        .expect("main story");
    assert_eq!(main.paragraphs[0].run_properties.len(), 1);
    assert_eq!(main.paragraphs[0].text, "PartA PartB");

    let num_raw = format!(
        "{:?}",
        res.package
            .parts()
            .get(&PartId::new("word/numbering.xml".to_owned()).unwrap())
            .expect("numbering")
            .root
    );
    assert!(
        !num_raw.contains(r#"ilvl="0""#) || num_raw.matches("lvlOverride").count() == 1,
        "wrapper level-0 start-value should not allocate lvlOverride: {num_raw}"
    );
    let footer_parts: Vec<_> = res
        .package
        .parts()
        .keys()
        .filter(|id| id.as_str().starts_with("word/footer"))
        .collect();
    assert_eq!(
        footer_parts.len(),
        2,
        "blank footer-first must reuse empty footer2: {footer_parts:?}"
    );
    let _ = doc;
}

#[test]
fn imports_single_office_document_xml_and_skips_textbox_annotation_orphans() {
    let single = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:draw="{ODF_DRAW_NS}" xmlns:dc="{ODF_DC_NS}">
                <office:automatic-styles>
                    <style:page-layout style:name="Mpm1"/>
                </office:automatic-styles>
                <office:master-styles>
                    <style:master-page style:name="Standard" style:page-layout-name="Mpm1"/>
                </office:master-styles>
                <office:body>
                    <office:text>
                        <text:p><draw:frame><draw:text-box><text:p><office:annotation><dc:creator>Box</dc:creator><text:p>Skipped</text:p></office:annotation>BoxText</text:p></draw:text-box></draw:frame><text:bookmark text:name="My Mark"/>See <text:bookmark-ref text:ref-name="My Mark">1</text:bookmark-ref></text:p>
                    </office:text>
                </office:body>
            </office:document>"#
        )
        .into_bytes();
    let odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &single,
        media_type: "text/xml",
    }]);
    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import single");
    assert!(list_comments(&res.package).is_empty());
    let doc_bytes = serialize_ooxml_part(res.package.main_part()).expect("serialize");
    let doc_raw = String::from_utf8(doc_bytes).expect("utf8");
    assert!(
        doc_raw.contains(r#"REF &quot;My Mark&quot;"#),
        "expected quoted bookmark ref with space: {doc_raw}"
    );
}
