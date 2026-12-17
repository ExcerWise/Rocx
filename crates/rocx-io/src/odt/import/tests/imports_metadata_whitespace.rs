use super::*;

#[test]
fn imports_metadata_whitespace_collapsing_headings_spans_and_page_breaks() {
    let styles = wrap_styles(
        r##"
            <office:styles>
                <style:style style:name="Standard" style:family="paragraph"/>
                <style:style style:name="Heading_20_1" style:family="paragraph" style:parent-style-name="Standard" style:default-outline-level="1">
                    <style:text-properties fo:font-size="16pt" fo:font-weight="bold"/>
                </style:style>
                <style:style style:name="Strong" style:family="text">
                    <style:text-properties fo:font-weight="bold"/>
                </style:style>
            </office:styles>
            "##,
    );
    let content = wrap_content(
        r##"
            <style:style style:name="PBreak" style:family="paragraph" style:parent-style-name="Standard">
                <style:paragraph-properties fo:break-before="page" fo:break-after="page"/>
            </style:style>
            <style:style style:name="TScaled" style:family="text">
                <style:text-properties fo:font-size="150%" fo:font-style="italic"/>
            </style:style>
            "##,
        r##"
            <text:h text:outline-level="1" text:style-name="Heading_20_1">  Title   Line  </text:h>
            <text:h text:outline-level="2" text:style-name="Standard">Subheading</text:h>
            <text:p text:style-name="Standard">   Hello
                <text:span text:style-name="Strong">  bold</text:span><text:span text:style-name="TScaled">  world</text:span><text:s text:c="3"/><text:tab/>tabbed<text:line-break/>next<text:soft-page-break/>   </text:p>
            <text:p text:style-name="PBreak">Breaks</text:p>
            "##,
    );
    let meta = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-meta xmlns:office="{ODF_OFFICE_NS}" xmlns:dc="{ODF_DC_NS}" xmlns:meta="{ODF_META_NS}">
                <office:meta>
                    <dc:title>Sample Title</dc:title>
                    <dc:subject>Subject</dc:subject>
                    <dc:creator>Ada</dc:creator>
                    <dc:description>Summary text</dc:description>
                    <dc:language>en-US</dc:language>
                    <meta:keyword>rust</meta:keyword>
                    <meta:keyword>odt</meta:keyword>
                    <meta:creation-date>2026-01-01T10:00:00Z</meta:creation-date>
                    <dc:date>2026-01-02T12:00:00Z</dc:date>
                </office:meta>
            </office:document-meta>"#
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
        OdtWriteEntry {
            path: "meta.xml",
            bytes: meta.as_bytes(),
            media_type: "text/xml",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import succeeds");
    assert_eq!(res.format, FormatId::Odt);
    assert!(res.lossy_source);

    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert!(doc_xml.contains(r#"<w:pStyle w:val="Heading1"/>"#));
    assert!(doc_xml.contains(r#"<w:outlineLvl w:val="1"/>"#));
    assert!(doc_xml.contains(">Title Line<"));
    assert!(doc_xml.contains(r#"xml:space="preserve">Hello <"#));
    assert!(doc_xml.contains(r#"xml:space="preserve">   <"#));
    assert!(doc_xml.contains("<w:tab/>"));
    assert!(doc_xml.contains("<w:br/>"));
    assert!(doc_xml.contains("<w:pageBreakBefore/>"));
    assert!(doc_xml.contains(r#"<w:br w:type="page"/>"#));

    let core_xml = part_xml_str(&res.package, "docProps/core.xml");
    assert!(core_xml.contains("<dc:title>Sample Title</dc:title>"));
    assert!(core_xml.contains("<cp:keywords>rust, odt</cp:keywords>"));
    assert!(core_xml.contains("2026-01-01T10:00:00Z"));
    assert_layout_succeeds(&res.package);
}

#[test]
fn imports_lists_with_headers_nested_levels_start_value_and_continuation() {
    let styles = wrap_styles(
        r#"
            <office:styles>
                <text:list-style style:name="NumList">
                    <text:list-level-style-number text:level="1" style:num-format="1" style:num-suffix="."/>
                    <text:list-level-style-number text:level="2" style:num-format="a" style:num-suffix=")"/>
                </text:list-style>
            </office:styles>
            "#,
    );
    let mut deep_open = String::new();
    let mut deep_close = String::new();
    for lvl in 0..10 {
        deep_open.push_str("<text:list><text:list-item>");
        if lvl == 9 {
            deep_open.push_str("<text:p>Leaf10</text:p>");
        }
        deep_close.push_str("</text:list-item></text:list>");
    }
    let body = format!(
        r#"
            <text:list xml:id="LMain" text:style-name="NumList">
                <text:list-header><text:p>HeaderNoNum</text:p></text:list-header>
                <text:list-item><text:p>One</text:p></text:list-item>
                <text:list-item text:start-value="5">
                    <text:p>Five</text:p>
                    <text:list><text:list-item><text:p>SubA</text:p></text:list-item></text:list>
                </text:list-item>
                <text:list-item><text:p>Six</text:p></text:list-item>
            </text:list>
            <text:list text:style-name="NumList" text:continue-numbering="true">
                <text:list-item><text:p>Seven</text:p></text:list-item>
            </text:list>
            <text:list text:continue-list="LMain">
                <text:list-item><text:p>Eight</text:p></text:list-item>
            </text:list>
            {deep_open}{deep_close}
            "#
    );
    let content = wrap_content("", &body);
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

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import lists");
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("list level"))
    );

    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    let num_xml = part_xml_str(&res.package, "word/numbering.xml");
    assert!(num_xml.contains(r#"<w:startOverride w:val="5"/>"#));

    // Header paragraph has no numPr; Five, Six, Seven, Eight share the start=5 numId (4).
    assert!(!doc_xml.contains(r#"<w:numPr/><w:r><w:t>HeaderNoNum"#));
    assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Five"#));
    assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Six"#));
    assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Seven"#));
    assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Eight"#));
    assert!(doc_xml.contains(r#"<w:ilvl w:val="8"/>"#));
    assert_layout_succeeds(&res.package);
}

#[test]
fn imports_tables_with_spans_nested_tables_and_trims_trailing_empty_repeats() {
    let content = wrap_content(
        r##"
            <style:style style:name="Tbl1" style:family="table">
                <style:table-properties style:width="6in"/>
            </style:style>
            <style:style style:name="C1" style:family="table-column">
                <style:table-column-properties style:column-width="2in"/>
            </style:style>
            <style:style style:name="R1" style:family="table-row">
                <style:table-row-properties style:min-row-height="0.4in" fo:keep-together="always"/>
            </style:style>
            <style:style style:name="CellBg" style:family="table-cell">
                <style:table-cell-properties fo:border="0.75pt solid #000000" fo:background-color="#e8eef5"/>
            </style:style>
            "##,
        r##"
            <table:table table:style-name="Tbl1">
                <table:table-column table:style-name="C1" table:number-columns-repeated="3"/>
                <table:table-column table:number-columns-repeated="16381"/>
                <table:table-header-rows>
                    <table:table-row table:style-name="R1">
                        <table:table-cell table:style-name="CellBg" table:number-columns-spanned="2"><text:p>HdrSpan</text:p></table:table-cell>
                        <table:covered-table-cell/>
                        <table:table-cell><text:p>H3</text:p></table:table-cell>
                        <table:table-cell table:number-columns-repeated="16381"/>
                    </table:table-row>
                </table:table-header-rows>
                <table:table-row>
                    <table:table-cell table:number-rows-spanned="2"><text:p>VMergeTop</text:p></table:table-cell>
                    <table:table-cell>
                        <table:table>
                            <table:table-column table:style-name="C1"/>
                            <table:table-row><table:table-cell><text:p>Inner</text:p></table:table-cell></table:table-row>
                        </table:table>
                    </table:table-cell>
                    <table:table-cell><text:p>R1C3</text:p></table:table-cell>
                </table:table-row>
                <table:table-row>
                    <table:covered-table-cell/>
                    <table:table-cell><text:p>R2C2</text:p></table:table-cell>
                    <table:table-cell><text:p>R2C3</text:p></table:table-cell>
                </table:table-row>
                <table:table-row table:number-rows-repeated="5000">
                    <table:table-cell table:number-columns-repeated="3"><text:p/></table:table-cell>
                </table:table-row>
            </table:table>
            "##,
    );
    let odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &content,
        media_type: "text/xml",
    }]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import table");
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Truncated)
    );
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert_eq!(doc_xml.matches("<w:gridCol ").count(), 4); // 3 outer cols + 1 inner col
    assert!(doc_xml.contains("<w:tblHeader/>"));
    assert!(doc_xml.contains("<w:cantSplit/>"));
    assert!(doc_xml.contains(r#"<w:gridSpan w:val="2"/>"#));
    assert!(doc_xml.contains(r#"<w:vMerge w:val="restart"/>"#));
    assert!(doc_xml.contains("<w:vMerge/>"));
    assert_layout_succeeds(&res.package);

    // Non-empty repeated row exceeding MAX_ODT_REPEAT_COUNT must fail with LimitExceeded.
    let bad_content = wrap_content(
        "",
        r#"<table:table><table:table-row table:number-rows-repeated="1025"><table:table-cell><text:p>Data</text:p></table:table-cell></table:table-row></table:table>"#,
    );
    let bad_odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &bad_content,
        media_type: "text/xml",
    }]);
    assert!(matches!(
        import_odt_to_package(&bad_odt, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));
}

#[test]
fn imports_hyperlinks_spacing_bookmarks_and_fields() {
    let content = wrap_content(
        "",
        r##"
            <text:p>See <text:a xlink:href="https://example.com/path?a=1&amp;b=2"> this </text:a> and <text:a xlink:href="#sec1">anchor</text:a> or<text:a xlink:href="javascript:alert(1)"> bad</text:a>!</text:p>
            <text:p><text:bookmark-start text:name="sec1"/>Anchored<text:bookmark-end text:name="sec1"/><text:bookmark text:name="pt"/><text:bookmark-start text:name="dangling"/></text:p>
            <text:p><text:page-number>1</text:page-number>/<text:page-count>2</text:page-count> <text:date>2026</text:date> <text:bookmark-ref text:ref-name="sec1">ref</text:bookmark-ref></text:p>
            "##,
    );
    let odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &content,
        media_type: "text/xml",
    }]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import links");
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("hyperlink"))
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Repair && w.message.contains("dangling"))
    );

    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    // Inter-element spacing: "See " + "this " (leading space collapsed) + "and " (leading space collapsed) + "or" + " bad" (kept)!
    assert!(doc_xml.contains(r#"<w:t xml:space="preserve">See </w:t>"#));
    assert!(doc_xml.contains(r#"<w:t xml:space="preserve">this </w:t>"#));
    assert!(doc_xml.contains(r#"<w:t xml:space="preserve">and </w:t>"#));
    assert!(doc_xml.contains(r#"<w:t xml:space="preserve"> bad</w:t>"#));
    assert!(doc_xml.contains(r#"<w:hyperlink w:anchor="sec1">"#));
    assert!(doc_xml.contains(r#"<w:fldSimple w:instr="PAGE">"#));
    assert!(doc_xml.contains(r#"<w:fldSimple w:instr="NUMPAGES">"#));
    assert!(doc_xml.contains(r#"<w:fldSimple w:instr="REF sec1">"#));
    assert!(
        res.package
            .external_targets()
            .iter()
            .any(|e| e.raw_target == "https://example.com/path?a=1&b=2")
    );
}

#[test]
fn imports_images_svg_crop_rotation_opacity_and_rejects_external_or_corrupt() {
    let png = encode_png(20, 10);
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="72pt" height="36pt"><rect width="72" height="36"/></svg>"#;
    let content = wrap_content(
        r#"
            <style:style style:name="GrBg" style:family="graphic">
                <style:graphic-properties style:wrap="run-through" style:run-through="background" style:horizontal-pos="center" style:horizontal-rel="page" style:vertical-pos="top" style:vertical-rel="page" fo:clip="rect(1pt, 2pt, 1pt, 2pt)" draw:image-opacity="50%"/>
            </style:style>
            "#,
        r#"
            <text:p>
                <draw:frame draw:name="InlinePng" text:anchor-type="as-char" svg:width="2in" svg:height="1in">
                    <draw:image xlink:href="Pictures/pic.png"/>
                    <svg:title>My Title</svg:title>
                    <svg:desc>My Desc</svg:desc>
                </draw:frame>
                <draw:frame draw:name="AnchorSvg" draw:style-name="GrBg" text:anchor-type="page" svg:width="1in" svg:height="0.5in" svg:x="1in" svg:y="1in" draw:transform="rotate(1.57079632679)">
                    <draw:image xlink:href="Pictures/vec.svg"/>
                </draw:frame>
                <draw:frame text:anchor-type="as-char" svg:width="1in" svg:height="1in">
                    <draw:image xlink:href="https://example.com/remote.png"/>
                </draw:frame>
                <draw:frame text:anchor-type="as-char" svg:width="1in" svg:height="1in">
                    <draw:image xlink:href="Pictures/bad.png"/>
                </draw:frame>
                <draw:custom-shape svg:width="1in" svg:height="1in"/>
            </text:p>
            "#,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "Pictures/pic.png",
            bytes: &png,
            media_type: "image/png",
        },
        OdtWriteEntry {
            path: "Pictures/vec.svg",
            bytes: svg,
            media_type: "image/svg+xml",
        },
        OdtWriteEntry {
            path: "Pictures/bad.png",
            bytes: b"\x89PNG\r\n\x1a\ncorrupt",
            media_type: "image/png",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import images");
    assert!(res.warnings.len() >= 3);
    assert!(
        res.package
            .raw_part(&PartId::new("word/media/img_1.png").expect("id"))
            .is_some()
    );
    assert!(
        res.package
            .raw_part(&PartId::new("word/media/img_2.svg").expect("id"))
            .is_some()
    );

    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert!(doc_xml.contains("<wp:inline "));
    assert!(doc_xml.contains(r#"title="My Title""#));
    assert!(doc_xml.contains(r#"descr="My Desc""#));
    assert!(doc_xml.contains(r#"behindDoc="1""#));
    assert!(doc_xml.contains("<wp:wrapNone/>"));
    assert!(doc_xml.contains(r#"<a:alphaModFix amt="50000"/>"#));
    assert!(doc_xml.contains("<a:srcRect "));
    assert!(doc_xml.contains("rot=\""));
}

#[test]
fn imports_master_pages_headers_footers_and_footnotes_endnotes() {
    let styles = wrap_styles(
        r#"
            <office:styles>
                <style:style style:name="Standard" style:family="paragraph"/>
                <text:notes-configuration text:note-class="footnote" style:num-format="1" text:start-value="1"/>
                <text:notes-configuration text:note-class="endnote" style:num-format="i" text:start-value="1"/>
            </office:styles>
            <office:automatic-styles>
                <style:page-layout style:name="pm1">
                    <style:page-layout-properties fo:page-width="8.5in" fo:page-height="11in" fo:margin="1in"/>
                    <style:header-style><style:header-footer-properties fo:min-height="0.25in" fo:margin-bottom="0.1in"/></style:header-style>
                </style:page-layout>
                <style:page-layout style:name="pm2">
                    <style:page-layout-properties fo:page-width="11in" fo:page-height="8.5in" style:print-orientation="landscape" fo:margin="0.75in">
                        <style:columns fo:column-count="2" fo:column-gap="0.5in"><style:column-sep/></style:columns>
                    </style:page-layout-properties>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pm1">
                    <style:header><text:p>StdHdr <text:a xlink:href="https://example.com/hdr">link</text:a></text:p></style:header>
                    <style:footer><text:p>StdFtr</text:p></style:footer>
                </style:master-page>
                <style:master-page style:name="Landscape" style:page-layout-name="pm2">
                    <loext:header-first><text:p>FirstHdr</text:p></loext:header-first>
                    <style:header-left><text:p>EvenHdr</text:p></style:header-left>
                    <style:footer><text:p>LandFtr</text:p></style:footer>
                </style:master-page>
            </office:master-styles>
            "#,
    );
    let content = wrap_content(
        r#"
            <style:style style:name="PLand" style:family="paragraph" style:master-page-name="Landscape">
                <style:paragraph-properties style:page-number="1">
                    <style:tab-stops>
                        <style:tab-stop style:position="3in" style:type="center" style:leader-style="dotted"/>
                    </style:tab-stops>
                </style:paragraph-properties>
            </style:style>
            "#,
        r#"
            <text:p>First section<text:note text:note-class="footnote"><text:note-body><text:p>Fn body</text:p></text:note-body></text:note></text:p>
            <text:p text:style-name="PLand">Second section<text:note text:note-class="endnote"><text:note-body><text:p>En body</text:p></text:note-body></text:note></text:p>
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
    let settings_xml = part_xml_str(&res.package, "word/settings.xml");
    let fn_xml = part_xml_str(&res.package, "word/footnotes.xml");
    let en_xml = part_xml_str(&res.package, "word/endnotes.xml");

    assert!(settings_xml.contains("<w:evenAndOddHeaders/>"));
    assert!(settings_xml.contains("<w:footnotePr>"));
    assert!(settings_xml.contains("<w:endnotePr>"));
    assert!(doc_xml.contains(r#"<w:tab w:leader="dot" w:pos="4320" w:val="center"/>"#));
    assert!(doc_xml.contains(r#"w:orient="landscape""#));
    assert!(doc_xml.contains("<w:titlePg/>"));
    assert!(doc_xml.contains(r#"<w:cols w:num="2""#));
    assert!(fn_xml.contains(r#"w:id="-1" w:type="separator""#));
    assert!(fn_xml.contains(r#"w:id="0" w:type="continuationSeparator""#));
    assert!(fn_xml.contains("<w:footnoteRef/>"));
    assert!(en_xml.contains(r#"w:id="-1" w:type="separator""#));
    assert!(en_xml.contains(r#"w:id="0" w:type="continuationSeparator""#));
    assert!(en_xml.contains("<w:endnoteRef/>"));
    assert!(
        res.package
            .external_targets()
            .iter()
            .any(|e| e.raw_target == "https://example.com/hdr")
    );
    assert_layout_succeeds(&res.package);
}

#[test]
fn imports_threaded_comments_mixed_unnamed_and_tracked_changes() {
    let content = wrap_content(
        "",
        r#"
            <text:tracked-changes>
                <text:changed-region xml:id="ct1"><text:insertion><office:change-info><dc:creator>Bob</dc:creator><dc:date>2026-01-01T00:00:00Z</dc:date></office:change-info></text:insertion></text:changed-region>
                <text:changed-region xml:id="ct2"><text:deletion><office:change-info><dc:creator>Bob</dc:creator></office:change-info><text:p>Removed</text:p></text:deletion></text:changed-region>
                <text:changed-region xml:id="ct3"><text:format-change><office:change-info><dc:creator>Bob</dc:creator></office:change-info></text:format-change></text:changed-region>
            </text:tracked-changes>
            <text:p><office:annotation office:name="c1"><dc:creator>Alice</dc:creator><dc:date>2026-01-01T01:00:00Z</dc:date><text:p>Root note</text:p></office:annotation>Hello <office:annotation-end office:name="c1"/><office:annotation loext:parent-name="c1" loext:resolved="true"><dc:creator>Bob</dc:creator><text:p>Reply</text:p></office:annotation><office:annotation><dc:creator>Carl</dc:creator><text:p>Unnamed</text:p></office:annotation> <text:change-start text:change-id="ct1"/>Added<text:change-end text:change-id="ct1"/><text:change text:change-id="ct2"/><text:change-start text:change-id="ct3"/>Fmt<text:change-end text:change-id="ct3"/></text:p>
            "#,
    );
    let odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &content,
        media_type: "text/xml",
    }]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import review");
    assert!(read_tracking_settings(&res.package).track_revisions);

    let comments = list_comments(&res.package);
    assert_eq!(comments.len(), 3);
    assert_eq!(comments[0].author, "Alice");
    assert_eq!(
        comments[1].parent_comment_id.as_deref(),
        Some(comments[0].id.as_str())
    );
    assert!(comments[1].done);
    assert_eq!(comments[2].author, "Carl");

    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert!(doc_xml.contains(r#"<w:commentReference w:id="1"/>"#));
    assert!(!doc_xml.contains(r#"<w:commentReference w:id="2"/>"#));
    assert!(doc_xml.contains(r#"<w:commentReference w:id="3"/>"#));
    assert!(doc_xml.contains("<w:ins "));
    assert!(doc_xml.contains("<w:del "));
    assert!(doc_xml.contains("<w:delText>Removed</w:delText>"));
    assert!(doc_xml.contains("<w:rPrChange "));
}

#[test]
fn enforces_cancellation_invalid_roots_space_caps_and_nesting_depth() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        import_odt_to_package(
            b"x",
            &ImportOptions {
                cancel,
                ..ImportOptions::default()
            }
        )
        .unwrap_err(),
        IoError::Cancelled
    );

    let ods_root = build_odt(&[OdtWriteEntry {
            path: "content.xml",
            bytes: br#"<office:document-spreadsheet xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"/>"#,
            media_type: "text/xml",
        }]);
    assert!(matches!(
        import_odt_to_package(&ods_root, &ImportOptions::default()),
        Err(IoError::UnsupportedFormat(_))
    ));

    let big_spaces = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &wrap_content("", r#"<text:p><text:s text:c="5000"/></text:p>"#),
        media_type: "text/xml",
    }]);
    assert!(matches!(
        import_odt_to_package(&big_spaces, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    let mut deep = String::new();
    for _ in 0..=(MAX_ODT_NESTING_DEPTH + 1) {
        deep.push_str("<text:span>");
    }
    deep.push('x');
    for _ in 0..=(MAX_ODT_NESTING_DEPTH + 1) {
        deep.push_str("</text:span>");
    }
    let deep_odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &wrap_content("", &format!("<text:p>{deep}</text:p>")),
        media_type: "text/xml",
    }]);
    assert!(matches!(
        import_odt_to_package(&deep_odt, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    // Malformed meta.xml produces UnreadablePart warning but document still imports.
    let bad_meta_odt = build_odt(&[
        OdtWriteEntry {
            path: "content.xml",
            bytes: &wrap_content("", "<text:p>Ok</text:p>"),
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "meta.xml",
            bytes: b"<broken",
            media_type: "text/xml",
        },
    ]);
    let ok_res = import_odt_to_package(&bad_meta_odt, &ImportOptions::default())
        .expect("bad meta is non-fatal");
    assert!(
        ok_res
            .warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::UnreadablePart)
    );
}
