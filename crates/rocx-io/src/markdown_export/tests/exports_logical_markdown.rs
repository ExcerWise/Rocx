use super::*;

#[test]
fn exports_logical_markdown_with_headings_lists_tables_links_media_and_footnotes() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1">
                <w:name w:val="heading 1"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="0"/></w:pPr>
                <w:rPr><w:b/></w:rPr>
              </w:style>
              <w:style w:type="paragraph" w:styleId="Heading2">
                <w:name w:val="heading 2"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="1"/></w:pPr>
              </w:style>
            </w:styles>"#
    );
    let numbering_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:numbering xmlns:w="{WML_NS}">
              <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
                <w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/><w:lvlText w:val="o"/></w:lvl>
              </w:abstractNum>
              <w:abstractNum w:abstractNumId="2">
                <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
                <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%2."/></w:lvl>
              </w:abstractNum>
              <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
              <w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>
            </w:numbering>"#
    );
    let footnotes_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:footnotes xmlns:w="{WML_NS}">
              <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
              <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
              <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Footnote explanation.</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
    );

    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:wps="{WPS_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Main Title</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Sub Title</w:t></w:r></w:p>
                <w:p>
                  <w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve"> bold </w:t></w:r>
                  <w:r><w:rPr><w:i/></w:rPr><w:t>ital</w:t></w:r>
                  <w:r><w:t xml:space="preserve"> </w:t></w:r>
                  <w:r><w:rPr><w:strike/></w:rPr><w:t>old</w:t></w:r>
                  <w:r><w:t xml:space="preserve"> </w:t></w:r>
                  <w:r><w:rPr><w:rFonts w:ascii="Courier New"/></w:rPr><w:t>fn()</w:t></w:r>
                  <w:ins w:id="1" w:author="a"><w:r><w:t xml:space="preserve"> kept</w:t></w:r></w:ins>
                  <w:del w:id="2" w:author="a"><w:r><w:delText>deleted</w:delText></w:r></w:del>
                  <w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden</w:t></w:r>
                  <w:r><w:footnoteReference w:id="1"/></w:r>
                </w:p>
                <w:p>
                  <w:hyperlink r:id="rId10"><w:r><w:t>Safe</w:t></w:r></w:hyperlink>
                  <w:r><w:t xml:space="preserve"> and </w:t></w:r>
                  <w:hyperlink r:id="rId11"><w:r><w:t>Unsafe</w:t></w:r></w:hyperlink>
                </w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet A</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet Nested</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>First</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>SubFirst</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Second</w:t></w:r></w:p>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Col | One</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Col Two</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Line 1</w:t></w:r></w:p><w:p><w:r><w:t>Line 2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>42</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p>
                  <w:r>
                    <w:drawing>
                      <wp:inline>
                        <wp:extent cx="9525" cy="9525"/>
                        <wp:docPr id="1" name="image1.png" descr="Sample Diagram"/>
                        <a:graphic>
                          <a:graphicData uri="{PIC_NS}">
                            <pic:pic>
                              <pic:nvPicPr><pic:cNvPr id="1" name="image1.png"/><pic:cNvPicPr/></pic:nvPicPr>
                              <pic:blipFill><a:blip r:embed="rId12"/></pic:blipFill>
                            </pic:pic>
                          </a:graphicData>
                        </a:graphic>
                      </wp:inline>
                    </w:drawing>
                  </w:r>
                </w:p>
                <w:p>
                  <w:r>
                    <w:drawing>
                      <wp:inline>
                        <wp:extent cx="914400" cy="457200"/>
                        <wp:docPr id="2" name="BoxShape" descr="Diagram Box"/>
                        <a:graphic>
                          <a:graphicData uri="{WPS_NS}">
                            <wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>Shape text</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp>
                          </a:graphicData>
                        </a:graphic>
                      </wp:inline>
                    </w:drawing>
                  </w:r>
                </w:p>
                <w:p>
                  <m:oMath><m:r><m:t>x+y</m:t></m:r></m:oMath>
                </w:p>
              </w:body>
            </w:document>"#
    );

    let doc_rels_extra = format!(
        r#"<Relationship Id="rId10" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/ok" TargetMode="External"/><Relationship Id="rId11" Type="{REL_TYPE_HYPERLINK}" Target="javascript:alert(1)" TargetMode="External"/><Relationship Id="rId12" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId13" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
    );

    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        Some(&numbering_xml),
        &doc_rels_extra,
        &[
            ExtraPart {
                path: "word/media/image1.png",
                content_type: "",
                bytes: TINY_PNG_BYTES,
            },
            ExtraPart {
                path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                bytes: footnotes_xml.as_bytes(),
            },
        ],
    );

    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let sidecar_opts = ExportOptions {
        markdown: MarkdownExportOptions {
            embed_media_as_data_uri: false,
            ..MarkdownExportOptions::default()
        },
        ..ExportOptions::default()
    };
    let out = export_document_to_markdown(&ctx, &sidecar_opts).expect("export logical markdown");

    assert_logical_markdown_assertions(&out);
}

#[test]
fn exports_per_page_projections_using_layout_and_keeps_headers_out_of_logical() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
              </w:style>
            </w:styles>"#
    );
    let header_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Confidential Header Banner</w:t></w:r></w:p></w:hdr>"#
    );
    let footer_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t xml:space="preserve">Footer Page </w:t></w:r><w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:ftr>"#
    );

    let long_text: String = (1..=350)
        .map(|i| format!("word{i:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
              <w:body>
                <w:p><w:r><w:t>{long_text}</w:t></w:r></w:p>
                <w:sectPr>
                  <w:headerReference w:type="default" r:id="rId10"/>
                  <w:footerReference w:type="default" r:id="rId11"/>
                  <w:pgSz w:w="12240" w:h="7200"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
    );
    let doc_rels_extra = format!(
        r#"<Relationship Id="rId10" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId11" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>"#
    );

    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[
            ExtraPart {
                path: "word/header1.xml",
                content_type: CONTENT_TYPE_HEADER,
                bytes: header_xml.as_bytes(),
            },
            ExtraPart {
                path: "word/footer1.xml",
                content_type: CONTENT_TYPE_FOOTER,
                bytes: footer_xml.as_bytes(),
            },
        ],
    );

    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("layout 2-page doc");
    assert!(
        layout.pages.len() >= 2,
        "expected at least 2 pages, got {}",
        layout.pages.len()
    );

    let ctx = ExportContext {
        package: &pkg,
        layout: Some(&layout),
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default())
        .expect("export per-page markdown");

    assert!(!out.markdown.contains("Confidential Header Banner"));
    assert!(!out.markdown.contains("Footer Page"));
    assert!(out.markdown.contains(&long_text));

    assert_eq!(out.pages.len(), layout.pages.len());
    assert_eq!(out.pages[0].page_number, 1);
    assert_eq!(out.pages[1].page_number, 2);
    assert_eq!(
        out.pages[0].header_markdown.as_deref(),
        Some("Confidential Header Banner")
    );
    assert_eq!(
        out.pages[0].footer_markdown.as_deref(),
        Some("Footer Page 1")
    );
    assert_eq!(
        out.pages[1].footer_markdown.as_deref(),
        Some("Footer Page 2")
    );
    assert!(out.pages[0].markdown.contains("word001"));
    assert!(!out.pages[0].markdown.contains("word350"));
    assert!(!out.pages[1].markdown.contains("word001"));
    let last_page = out.pages.last().expect("last page");
    assert!(last_page.markdown.contains("word350"));
    assert!(!last_page.markdown.contains("word001"));
    for i in 1..=350 {
        let token = format!("word{i:03}");
        assert!(
            out.pages.iter().any(|p| p.markdown.contains(&token)),
            "missing token {token} across split pages"
        );
    }

    let no_hf_out = export_document_to_markdown(
        &ctx,
        &ExportOptions {
            markdown: MarkdownExportOptions {
                include_headers_footers: false,
                ..MarkdownExportOptions::default()
            },
            ..ExportOptions::default()
        },
    )
    .expect("export without headers/footers");
    assert!(no_hf_out.pages[0].header_markdown.is_none());
    assert!(no_hf_out.pages[0].footer_markdown.is_none());

    let no_pages_out = export_document_to_markdown(
        &ctx,
        &ExportOptions {
            markdown: MarkdownExportOptions {
                include_pages: false,
                ..MarkdownExportOptions::default()
            },
            ..ExportOptions::default()
        },
    )
    .expect("export without pages");
    assert!(no_pages_out.pages.is_empty());
}

#[test]
fn nested_table_linearizes_cleanly_with_loss_warning() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Outer A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Outer B</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc>
                      <w:p><w:r><w:t>Before</w:t></w:r></w:p>
                      <w:tbl>
                        <w:tr>
                          <w:tc><w:p><w:r><w:t>Inner 1</w:t></w:r></w:p></w:tc>
                          <w:tc><w:p><w:r><w:t>Inner 2</w:t></w:r></w:p></w:tc>
                        </w:tr>
                      </w:tbl>
                    </w:tc>
                    <w:tc><w:p><w:r><w:t>Right Cell</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
              </w:body>
            </w:document>"#
    );
    let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let out =
        export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export nested table");

    assert!(out.markdown.contains("| Outer A | Outer B |"));
    assert!(out.markdown.contains("Before"));
    assert!(out.markdown.contains("Inner 1"));
    assert!(out.markdown.contains("Inner 2"));
    assert!(out.markdown.contains("Right Cell"));
    assert!(
        out.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("nested table")),
        "expected Loss warning for nested table, got {:?}",
        out.warnings
    );
}

#[test]
fn roundtrips_markdown_importer_output_and_registers_builtin_exporter() {
    let png_b64 = BASE64_STANDARD.encode(TINY_PNG_BYTES);
    let md = format!(
        "# Title\n\n\
             Hello **bold** and *italic* and `code` and [link](https://example.com)[^1].\n\n\
             - [x] Done\n\
             - [ ] Todo\n\n\
             > Quoted text\n\n\
             ```\nfn main() {{}}\n```\n\n\
             ![Logo](data:image/png;base64,{png_b64})\n\n\
             [^1]: Note text.\n"
    );
    let imported = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
        .expect("import markdown");
    let registry = FormatRegistry::with_builtin_codecs();
    assert_eq!(
        registry.capabilities(&FormatId::Markdown),
        CodecCapabilities {
            can_import: true,
            can_export: true,
            lossy_import: true,
            lossy_export: true,
        }
    );

    let ctx = ExportContext {
        package: &imported.package,
        layout: None,
        fonts: None,
    };
    let artifact = registry
        .export_bytes(&FormatId::Markdown, &ctx, &ExportOptions::default())
        .expect("registry export markdown");
    let exported = String::from_utf8(artifact.bytes).expect("utf-8 markdown");
    assert!(exported.contains("# Title"));
    assert!(exported.contains("**bold**"));
    assert!(exported.contains("*italic*"));
    assert!(exported.contains("`code`"));
    assert!(exported.contains("[link](https://example.com)"));
    assert!(exported.contains("- [x] Done"));
    assert!(exported.contains("- [ ] Todo"));
    assert!(exported.contains("> Quoted text"));
    assert!(exported.contains("```\nfn main() {}\n```"));
    assert!(exported.contains(&format!("![Logo](data:image/png;base64,{png_b64})")));
    assert!(exported.contains("[^1]"));
    assert!(exported.contains("[^1]: Note text."));
    assert!(
        artifact.sidecar_media.is_empty(),
        "default export embeds media inline so the file is self-contained"
    );
}

#[test]
fn deduplicates_media_sanitizes_prefix_handles_svg_endnotes_and_cancellation() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
    );
    let endnotes_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:endnotes xmlns:w="{WML_NS}">
              <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
              <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/></w:r><w:r><w:t xml:space="preserve"> Endnote text.</w:t></w:r></w:p></w:endnote>
            </w:endnotes>"#
    );
    let svg_bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:drawing><wp:inline><wp:docPr id="1" name="a.png" descr="First"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rId10"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>
                  </w:r>
                  <w:r>
                    <w:drawing><wp:inline><wp:docPr id="2" name="a.png" descr="Again"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rId10"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>
                  </w:r>
                  <w:r>
                    <w:drawing><wp:inline><wp:docPr id="3" name="v.svg" descr="Vector"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rId11"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>
                  </w:r>
                  <w:r><w:endnoteReference w:id="1"/></w:r>
                </w:p>
                <w:p><w:r><w:t>*literal* and `ticks`</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
    );
    let doc_rels_extra = format!(
        r#"<Relationship Id="rId10" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId11" Type="{REL_TYPE_IMAGE}" Target="media/vec.svg"/><Relationship Id="rId12" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>"#
    );

    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[
            ExtraPart {
                path: "word/media/image1.png",
                content_type: "",
                bytes: TINY_PNG_BYTES,
            },
            ExtraPart {
                path: "word/media/vec.svg",
                content_type: "",
                bytes: svg_bytes,
            },
            ExtraPart {
                path: "word/endnotes.xml",
                content_type: CONTENT_TYPE_ENDNOTES,
                bytes: endnotes_xml.as_bytes(),
            },
        ],
    );

    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let opts = ExportOptions {
        markdown: MarkdownExportOptions {
            media_dir_prefix: "../assets\\imgs/".to_owned(),
            embed_media_as_data_uri: false,
            ..MarkdownExportOptions::default()
        },
        ..ExportOptions::default()
    };
    let out = export_document_to_markdown(&ctx, &opts).expect("export dedup + svg + endnotes");
    assert_eq!(out.media.len(), 2);
    assert_eq!(out.media[0].path, "assets/imgs/img-001.png");
    assert_eq!(out.media[1].path, "assets/imgs/img-002.svg");
    assert_eq!(out.media[1].mime_type, "image/svg+xml");
    assert!(out.markdown.contains("![First](assets/imgs/img-001.png)"));
    assert!(out.markdown.contains("![Again](assets/imgs/img-001.png)"));
    assert!(out.markdown.contains("![Vector](assets/imgs/img-002.svg)"));
    assert!(out.markdown.contains("[^endnote-1]"));
    assert!(out.markdown.contains("[^endnote-1]: Endnote text."));
    assert!(out.markdown.contains(r"\*literal\* and \`ticks\`"));

    let unescaped = export_document_to_markdown(
        &ctx,
        &ExportOptions {
            markdown: MarkdownExportOptions {
                escape_markdown: false,
                extract_media: false,
                include_footnotes: false,
                ..MarkdownExportOptions::default()
            },
            ..ExportOptions::default()
        },
    )
    .expect("export unescaped without media/footnotes");
    assert!(unescaped.media.is_empty());
    assert!(!unescaped.markdown.contains("[^endnote-1]"));
    assert!(unescaped.markdown.contains("*literal* and `ticks`"));

    let token = CancellationToken::new();
    token.cancel();
    let err = DocumentExporter::export(
        &MarkdownExporter,
        &ctx,
        &ExportOptions {
            cancel: token,
            ..ExportOptions::default()
        },
    )
    .expect_err("cancelled export must abort");
    assert_eq!(err, IoError::Cancelled);
}

#[test]
fn embeds_media_as_data_uris_by_default_and_reimport_preserves_images() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
    );
    let svg_bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
    let drawing = |id: u32, descr: &str, rid: &str| {
        format!(
            r#"<w:r><w:drawing><wp:inline><wp:docPr id="{id}" name="img" descr="{descr}"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="{rid}"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
        )
    };
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body><w:p>{}{}</w:p><w:p>{}</w:p></w:body></w:document>"#,
        drawing(1, "First", "rId10"),
        drawing(2, "Again", "rId10"),
        drawing(3, "Vector", "rId11"),
    );
    let doc_rels_extra = format!(
        r#"<Relationship Id="rId10" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId11" Type="{REL_TYPE_IMAGE}" Target="media/vec.svg"/>"#
    );
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[
            ExtraPart {
                path: "word/media/image1.png",
                content_type: "",
                bytes: TINY_PNG_BYTES,
            },
            ExtraPart {
                path: "word/media/vec.svg",
                content_type: "",
                bytes: svg_bytes,
            },
        ],
    );
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };

    let out = export_document_to_markdown(&ctx, &ExportOptions::default())
        .expect("export with embedded media");
    let png_uri = format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(TINY_PNG_BYTES)
    );
    let svg_uri = format!(
        "data:image/svg+xml;base64,{}",
        BASE64_STANDARD.encode(svg_bytes)
    );
    assert!(
        out.media.is_empty(),
        "embedded mode must not emit sidecar files"
    );
    assert!(out.markdown.contains(&format!("![First]({png_uri})")));
    assert!(out.markdown.contains(&format!("![Again]({png_uri})")));
    assert!(out.markdown.contains(&format!("![Vector]({svg_uri})")));

    // A byte-only reload must recover the raster image, and re-saving must be stable.
    let reimported = import_markdown_to_package(out.markdown.as_bytes(), &ImportOptions::default())
        .expect("reimport embedded markdown");
    let reimported_ctx = ExportContext {
        package: &reimported.package,
        layout: None,
        fonts: None,
    };
    let resaved = export_document_to_markdown(&reimported_ctx, &ExportOptions::default())
        .expect("re-export reimported markdown");
    assert_eq!(resaved.markdown.matches(png_uri.as_str()).count(), 2);
}

#[test]
fn build_data_uri_encodes_mime_and_base64_payload() {
    assert_eq!(
        super::super::build_data_uri("image/gif", b"GIF89a"),
        "data:image/gif;base64,R0lGODlh"
    );
    assert_eq!(
        super::super::build_data_uri("image/png", b""),
        "data:image/png;base64,"
    );
}

#[test]
fn markdown_exporter_supports_sidecar_opt_in_and_default_data_uri() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body><w:p><w:r><w:drawing><wp:inline><wp:docPr id="1" name="img" descr="Tiny"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rId10"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:body></w:document>"#
    );
    let doc_rels_extra =
        format!(r#"<Relationship Id="rId10" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/>"#);
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[ExtraPart {
            path: "word/media/image1.png",
            content_type: "",
            bytes: TINY_PNG_BYTES,
        }],
    );
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };

    let embedded = DocumentExporter::export(&MarkdownExporter, &ctx, &ExportOptions::default())
        .expect("default embedded artifact");
    assert!(embedded.sidecar_media.is_empty());
    let embedded_md = String::from_utf8(embedded.bytes).expect("utf8");
    assert!(embedded_md.contains("data:image/png;base64,"));

    let sidecar_opts = ExportOptions {
        markdown: MarkdownExportOptions {
            embed_media_as_data_uri: false,
            media_dir_prefix: "assets".to_owned(),
            ..MarkdownExportOptions::default()
        },
        ..ExportOptions::default()
    };
    let sidecar =
        DocumentExporter::export(&MarkdownExporter, &ctx, &sidecar_opts).expect("sidecar artifact");
    assert_eq!(sidecar.sidecar_media.len(), 1);
    assert_eq!(sidecar.sidecar_media[0].path, "assets/img-001.png");
    assert_eq!(sidecar.sidecar_media[0].bytes.as_ref(), TINY_PNG_BYTES);
    let sidecar_md = String::from_utf8(sidecar.bytes).expect("utf8");
    assert!(sidecar_md.contains("![Tiny](assets/img-001.png)"));
}
