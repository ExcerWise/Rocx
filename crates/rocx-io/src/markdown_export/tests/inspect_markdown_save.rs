use super::*;

#[test]
fn inspect_markdown_save_loss_has_zero_false_positives_on_blank_normal_and_imported_markdown() {
    let blank_pkg = OoxmlPackage::new_blank();
    let blank_insp = inspect_markdown_save_loss(&blank_pkg);
    assert!(!blank_insp.has_unsupported_formatting(), "{blank_insp:?}");

    let normal_pkg = rocx_store::embedded_default_normal_dotx();
    let normal_insp = inspect_markdown_save_loss(&normal_pkg);
    assert!(!normal_insp.has_unsupported_formatting(), "{normal_insp:?}");

    let md = "\
# H1 Heading

## H2 Heading

### H3 Heading

#### H4 Heading

##### H5 Heading

###### H6 Heading

Paragraph with **bold**, *italic*, ~~strike~~, `inline code`, and [link](https://example.org).

> Blockquote with *emphasis* and [^fn1]

---

```rust
fn main() { println!(\"hello\"); }
```

- Bullet item
  1. Nested ordered
  - [x] Done task
  - [ ] Open task

| Left | Center | Right |
| :--- | :---: | ---: |
| a | b | c |

[^fn1]: Footnote body text
";
    let imported = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
        .expect("import rich markdown");
    let md_insp = inspect_markdown_save_loss(&imported.package);
    assert!(
        !md_insp.has_unsupported_formatting(),
        "freshly imported Markdown must report zero loss categories, got {md_insp:?}"
    );
}

#[test]
fn inspect_markdown_save_loss_detects_all_nine_categories() {
    let base_styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let custom_styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="FancyPara"><w:name w:val="Fancy Para"/><w:basedOn w:val="Normal"/></w:style><w:style w:type="character" w:styleId="FancyChar"><w:name w:val="Fancy Char"/></w:style><w:style w:type="table" w:styleId="FancyTable"><w:name w:val="Fancy Table"/></w:style></w:styles>"#
    );

    // 1) FontsAndSizes + ColorsAndHighlighting + CharacterFormatting
    let doc_inline = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="28"/><w:color w:val="FF0000"/><w:u w:val="single"/><w:vertAlign w:val="superscript"/></w:rPr><w:t>Styled</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let inline_pkg = build_custom_package(&doc_inline, &base_styles, None, "", &[]);
    let inline_cats = inspect_markdown_save_loss(&inline_pkg).categories;
    assert!(inline_cats.contains(&MarkdownLossCategory::FontsAndSizes));
    assert!(inline_cats.contains(&MarkdownLossCategory::ColorsAndHighlighting));
    assert!(inline_cats.contains(&MarkdownLossCategory::CharacterFormatting));
    assert_eq!(inline_cats.len(), 3, "{inline_cats:?}");

    // 2) ParagraphFormatting
    let doc_para = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:jc w:val="center"/><w:ind w:firstLine="720"/><w:spacing w:before="240"/></w:pPr><w:r><w:t>Centered</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let para_pkg = build_custom_package(&doc_para, &base_styles, None, "", &[]);
    assert_eq!(
        inspect_markdown_save_loss(&para_pkg).categories,
        vec![MarkdownLossCategory::ParagraphFormatting]
    );

    // 3) CustomStyles + TableFormatting
    let doc_table = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="FancyPara"/></w:pPr><w:r><w:t>Custom</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr><w:tblStyle w:val="FancyTable"/><w:tblBorders><w:top w:val="double" w:sz="12" w:color="112233"/></w:tblBorders></w:tblPr>
                  <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vAlign w:val="center"/><w:shd w:val="clear" w:fill="DDEBF7"/></w:tcPr><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let tbl_pkg = build_custom_package(&doc_table, &custom_styles, None, "", &[]);
    let tbl_cats = inspect_markdown_save_loss(&tbl_pkg).categories;
    assert_eq!(
        tbl_cats,
        vec![
            MarkdownLossCategory::CustomStyles,
            MarkdownLossCategory::TableFormatting,
        ]
    );

    // 4) PageLayoutAndHeaders (landscape + non-default margin + header)
    let doc_page = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Body</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/><w:pgMar w:top="720" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let page_pkg = build_custom_package(&doc_page, &base_styles, None, "", &[]);
    assert_eq!(
        inspect_markdown_save_loss(&page_pkg).categories,
        vec![MarkdownLossCategory::PageLayoutAndHeaders]
    );

    // 5) ReviewAndAnnotations (tracked change + bookmark)
    let doc_rev = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:bookmarkStart w:id="1" w:name="Sec1"/><w:ins w:id="2" w:author="a"><w:r><w:t>Inserted</w:t></w:r></w:ins><w:bookmarkEnd w:id="1"/></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let rev_pkg = build_custom_package(&doc_rev, &base_styles, None, "", &[]);
    assert_eq!(
        inspect_markdown_save_loss(&rev_pkg).categories,
        vec![MarkdownLossCategory::ReviewAndAnnotations]
    );

    // 6) RichObjects (OMML equation / drawing)
    let doc_rich = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p><m:oMath><m:r><m:t>x=1</m:t></m:r></m:oMath></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let rich_pkg = build_custom_package(&doc_rich, &base_styles, None, "", &[]);
    assert_eq!(
        inspect_markdown_save_loss(&rich_pkg).categories,
        vec![MarkdownLossCategory::RichObjects]
    );
}

#[test]
fn markdown_loss_category_identifiers_and_notes_headers_scan() {
    let all = [
        MarkdownLossCategory::FontsAndSizes,
        MarkdownLossCategory::ColorsAndHighlighting,
        MarkdownLossCategory::CharacterFormatting,
        MarkdownLossCategory::ParagraphFormatting,
        MarkdownLossCategory::CustomStyles,
        MarkdownLossCategory::TableFormatting,
        MarkdownLossCategory::PageLayoutAndHeaders,
        MarkdownLossCategory::ReviewAndAnnotations,
        MarkdownLossCategory::RichObjects,
    ];
    let mut keys = std::collections::BTreeSet::new();
    for cat in all {
        assert!(!cat.as_str().is_empty());
        assert!(cat.i18n_key().starts_with("markdownSave.loss."));
        assert!(keys.insert(cat.as_str()));
    }

    let blank_insp = inspect_markdown_save_loss(&OoxmlPackage::new_blank());
    assert!(!blank_insp.has_unsupported_formatting());

    let base_styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let doc_multi_sect = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
              <w:body>
                <w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr><w:r><w:t>S1</w:t></w:r></w:p>
                <w:p><w:del w:id="1" w:author="b"><w:r><w:delText>removed</w:delText></w:r></w:del><w:commentRangeStart w:id="2"/><w:r><w:t>c</w:t></w:r><w:commentRangeEnd w:id="2"/></w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let hdr_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr Text</w:t></w:r></w:p></w:hdr>"#
    );
    let notes_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:rPr><w:color w:val="FF0000"/></w:rPr><w:t>Red note</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let rels_extra = format!(
        r#"<Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
    );
    let pkg = build_custom_package(
        &doc_multi_sect,
        &base_styles,
        None,
        &rels_extra,
        &[
            ExtraPart {
                path: "word/header1.xml",
                content_type: CONTENT_TYPE_HEADER,
                bytes: hdr_xml.as_bytes(),
            },
            ExtraPart {
                path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                bytes: notes_xml.as_bytes(),
            },
        ],
    );
    let insp = inspect_markdown_save_loss(&pkg);
    assert!(insp.has_unsupported_formatting());
    assert!(
        insp.categories
            .contains(&MarkdownLossCategory::PageLayoutAndHeaders)
    );
    assert!(
        insp.categories
            .contains(&MarkdownLossCategory::ReviewAndAnnotations)
    );
    assert!(
        insp.categories
            .contains(&MarkdownLossCategory::ColorsAndHighlighting)
    );
}

#[test]
fn export_markdown_covers_blocks_omml_symbols_urls_and_options() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading6"><w:name w:val="heading 6"/></w:style>
              <w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/></w:style>
              <w:style w:type="paragraph" w:styleId="CodeBlock"><w:name w:val="Code Block"/></w:style>
              <w:style w:type="character" w:styleId="InlineCode"><w:name w:val="Inline Code"/></w:style>
            </w:styles>"#
    );
    let numbering_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:numbering xmlns:w="{WML_NS}">
              <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
                <w:lvl w:ilvl="8"><w:start w:val="5"/><w:numFmt w:val="upperRoman"/><w:lvlText w:val="%9."/></w:lvl>
              </w:abstractNum>
              <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            </w:numbering>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading6"/></w:pPr><w:r><w:t>Deep Head</w:t></w:r></w:p>
                <w:p><w:pPr><w:outlineLvl w:val="8"/></w:pPr><w:r><w:t>Clamped Head</w:t></w:r></w:p>
                <w:p><w:pPr><w:outlineLvl w:val="9"/></w:pPr><w:r><w:t>Outline9 Body 😀</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="CodeBlock"/></w:pPr><w:r><w:t>let x = `a`;</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="CodeBlock"/></w:pPr><w:r><w:t>let y = 2;</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Quote"/></w:pPr><w:r><w:t>Quote 1</w:t><w:br/><w:t>Quote 2</w:t></w:r></w:p>
                <w:p><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="auto"/></w:pBdr></w:pPr></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>☑ Checked</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>☐ Unchecked</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="12"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Clamped List</w:t></w:r></w:p>
                <w:p>
                  <w:r><w:rPr><w:rStyle w:val="InlineCode"/></w:rPr><w:t>`ticks`</w:t></w:r>
                  <w:r><w:t xml:space="preserve"> gap </w:t></w:r>
                  <w:r><w:rPr><w:rFonts w:ascii="Consolas"/></w:rPr><w:t>mono</w:t></w:r>
                  <w:r><w:sym w:font="Symbol" w:char="F0B7"/></w:r>
                  <w:hyperlink r:id="rIdUrl"><w:r><w:t>Link (here)</w:t></w:r></w:hyperlink>
                </w:p>
                <w:p><m:oMath>
                  <m:f><m:num><m:r><m:t>a</m:t></m:r></m:num><m:den><m:r><m:t>b</m:t></m:r></m:den></m:f>
                  <m:sSup><m:e><m:r><m:t>x</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup>
                  <m:sSub><m:e><m:r><m:t>y</m:t></m:r></m:e><m:sub><m:r><m:t>0</m:t></m:r></m:sub></m:sSub>
                  <m:sSubSup><m:e><m:r><m:t>z</m:t></m:r></m:e><m:sub><m:r><m:t>i</m:t></m:r></m:sub><m:sup><m:r><m:t>n</m:t></m:r></m:sup></m:sSubSup>
                  <m:rad><m:e><m:r><m:t>9</m:t></m:r></m:e></m:rad>
                </m:oMath></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let rels_extra = format!(
        r#"<Relationship Id="rIdUrl" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/a (b)" TargetMode="External"/>"#
    );
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        Some(&numbering_xml),
        &rels_extra,
        &[],
    );
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let opts = ExportOptions {
        markdown: MarkdownExportOptions {
            include_pages: false,
            include_headers_footers: false,
            extract_media: false,
            media_dir_prefix: "../bad\\prefix".to_owned(),
            embed_media_as_data_uri: false,
            include_footnotes: false,
            escape_markdown: false,
        },
        ..ExportOptions::default()
    };
    let exporter = MarkdownExporter;
    assert_eq!(exporter.format(), FormatId::Markdown);
    assert!(exporter.is_lossy());
    let artifact = exporter.export(&ctx, &opts).expect("export artifact");
    let md = String::from_utf8(artifact.bytes).expect("utf8");
    assert!(md.contains("###### Deep Head"));
    assert!(md.contains("###### Clamped Head"));
    assert!(md.contains("Outline9 Body 😀"));
    assert!(md.contains("```\nlet x = `a`;\nlet y = 2;\n```"));
    assert!(md.contains("> Quote 1  \n> Quote 2") || md.contains("> Quote 1"));
    assert!(md.contains("---"));
    assert!(md.contains("- [x] Checked"));
    assert!(md.contains("- [ ] Unchecked"));
    assert!(md.contains("5. Clamped List"));
    assert!(md.contains("`` `ticks` ``"));
    assert!(md.contains("[Link (here)](https://example.org/a%20%28b%29)"));
    assert!(md.contains("a/b") && md.contains("x^2") && md.contains("sqrt(9)"));
}

#[test]
fn export_markdown_handles_merged_wide_tables_missing_images_and_cancel() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let mut wide_cells = String::new();
    for c in 0..66 {
        let align = match c {
            0 => r#"<w:pPr><w:jc w:val="left"/></w:pPr>"#,
            1 => r#"<w:pPr><w:jc w:val="center"/></w:pPr>"#,
            2 => r#"<w:pPr><w:jc w:val="right"/></w:pPr>"#,
            _ => "",
        };
        let span = if c == 0 {
            r#"<w:tcPr><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr>"#
        } else {
            ""
        };
        let _ = write!(
            wide_cells,
            "<w:tc>{span}<w:p>{align}<w:r><w:t>C{c}|x</w:t></w:r></w:p></w:tc>"
        );
    }
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wp="{WP_NS}" xmlns:wps="{WPS_NS}">
              <w:body>
                <w:tbl>
                  <w:tr>{wide_cells}</w:tr>
                  <w:tr><w:trPr><w:del/></w:trPr><w:tc><w:p><w:r><w:t>DeletedRow</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p>
                  <w:r><w:drawing><wp:inline><wp:docPr id="1" name="BadImg" descr="MissingPic"/><a:graphic><a:graphicData><a:blip r:embed="rIdMissing"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                  <w:r><w:drawing><wp:inline><wp:docPr id="2" name="ExtImg" descr="LinkedPic"/><a:graphic><a:graphicData><a:blip r:link="rIdExternal"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                  <w:r><w:drawing><wp:inline><wp:docPr id="3" name="TxtBox"/><wps:txbx><w:txbxContent><w:p><w:r><w:t>BoxText</w:t></w:r></w:p></w:txbxContent></wps:txbx></wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let rels_extra = format!(
        r#"<Relationship Id="rIdExternal" Type="{REL_TYPE_IMAGE}" Target="https://example.org/img.png" TargetMode="External"/>"#
    );
    let pkg = build_custom_package(&doc_xml, &styles_xml, None, &rels_extra, &[]);
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export");
    assert!(out.markdown.contains("C0\\|x"));
    assert!(!out.markdown.contains("DeletedRow"));
    assert!(out.markdown.contains("MissingPic"));
    assert!(out.markdown.contains("LinkedPic"));
    assert!(out.markdown.contains("BoxText"));
    assert!(
        out.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss)
    );

    let cancel = CancellationToken::new();
    cancel.cancel();
    let cancelled_opts = ExportOptions {
        cancel,
        ..ExportOptions::default()
    };
    assert!(matches!(
        export_document_to_markdown(&ctx, &cancelled_opts),
        Err(IoError::Cancelled)
    ));
}

#[test]
fn exports_layout_pages_with_tables_nested_tables_omml_and_notes_with_headers() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p><w:r><w:t>Body text</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:tbl>
                  <w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="4000"/></w:tblGrid>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Left</w:t></w:r><m:oMath><m:r><m:t>y=2</m:t></m:r></m:oMath></w:p></w:tc>
                    <w:tc>
                      <w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>InnerCell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    </w:tc>
                  </w:tr>
                </w:tbl>
                <w:sectPr>
                  <w:headerReference w:type="default" r:id="rIdHdr"/>
                  <w:footerReference w:type="default" r:id="rIdFtr"/>
                  <w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
    );
    let hdr_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>PageHdr</w:t></w:r></w:p></w:hdr>"#
    );
    let ftr_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>PageFtr</w:t></w:r></w:p></w:ftr>"#
    );
    let fn_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>FootNote1</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let en_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:r><w:t>EndNote1</w:t></w:r></w:p></w:endnote></w:endnotes>"#
    );
    let rels_extra = format!(
        r#"<Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>
               <Relationship Id="rIdFtr" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>
               <Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>
               <Relationship Id="rIdEn" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>"#
    );
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &rels_extra,
        &[
            ExtraPart {
                path: "word/header1.xml",
                content_type: CONTENT_TYPE_HEADER,
                bytes: hdr_xml.as_bytes(),
            },
            ExtraPart {
                path: "word/footer1.xml",
                content_type: CONTENT_TYPE_FOOTER,
                bytes: ftr_xml.as_bytes(),
            },
            ExtraPart {
                path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                bytes: fn_xml.as_bytes(),
            },
            ExtraPart {
                path: "word/endnotes.xml",
                content_type: CONTENT_TYPE_ENDNOTES,
                bytes: en_xml.as_bytes(),
            },
        ],
    );
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let ctx = ExportContext {
        package: &pkg,
        layout: Some(&layout),
        fonts: Some(&fonts),
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("md layout");
    assert!(!out.pages.is_empty());
    assert_eq!(out.pages[0].header_markdown.as_deref(), Some("PageHdr"));
    assert_eq!(out.pages[0].footer_markdown.as_deref(), Some("PageFtr"));
    assert!(out.pages[0].markdown.contains("InnerCell"));
    assert!(out.pages[0].markdown.contains("FootNote1"));
    assert!(out.pages[0].markdown.contains("EndNote1"));
}
