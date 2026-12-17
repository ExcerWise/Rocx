use super::*;

#[test]
fn omml_in_split_paragraph_survives_page_boundaries_without_duplication() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
              </w:style>
            </w:styles>"#
    );
    let head_words: String = (1..=160)
        .map(|i| format!("head{i:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let tail_words: String = (1..=160)
        .map(|i| format!("tail{i:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p>
                  <m:oMath><m:r><m:t>alpha+beta</m:t></m:r></m:oMath>
                  <w:r><w:t xml:space="preserve"> {head_words} </w:t></w:r>
                  <m:oMath><m:r><m:t>gamma+delta</m:t></m:r></m:oMath>
                  <w:r><w:t xml:space="preserve"> {tail_words}</w:t></w:r>
                </w:p>
                <w:sectPr>
                  <w:pgSz w:w="12240" w:h="7200"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
    );
    let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("layout split math doc");
    assert!(layout.pages.len() >= 2);

    let ctx = ExportContext {
        package: &pkg,
        layout: Some(&layout),
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default())
        .expect("export split math doc");
    let alpha_pages: usize = out
        .pages
        .iter()
        .filter(|p| p.markdown.contains("`alpha+beta`"))
        .count();
    let gamma_pages: usize = out
        .pages
        .iter()
        .filter(|p| p.markdown.contains("`gamma+delta`"))
        .count();
    assert_eq!(
        alpha_pages, 1,
        "expected alpha+beta on page 1 only: {:?}",
        out.pages
    );
    assert!(out.pages[0].markdown.contains("`alpha+beta`"));
    assert_eq!(
        gamma_pages, 1,
        "expected gamma+delta on one page only: {:?}",
        out.pages
    );

    let dummy_el = &pkg.main_part().root;
    let math_at_5 = InlineAtom::Math {
        elem: dummy_el,
        utf16_start: 5,
        hyperlink: None,
    };
    let math_at_10 = InlineAtom::Math {
        elem: dummy_el,
        utf16_start: 10,
        hyperlink: None,
    };
    assert_eq!(
        slice_atoms_by_utf16(vec![math_at_5.clone(), math_at_10], 5, 10, None).len(),
        1
    );
    assert_eq!(
        slice_atoms_by_utf16(
            vec![
                math_at_5,
                InlineAtom::Math {
                    elem: dummy_el,
                    utf16_start: 6,
                    hyperlink: None,
                }
            ],
            5,
            5,
            None
        )
        .len(),
        1
    );
}

#[test]
fn per_page_export_does_not_duplicate_body_warnings_or_exhaust_cap() {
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
            <w:hdr xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
              <w:p>
                <w:r><w:drawing><wp:inline><wp:docPr id="9" name="HeaderShape"/><a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>HdrBanner</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
              </w:p>
            </w:hdr>"#
    );
    let filler: String = (1..=350)
        .map(|i| format!("tok{i:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p>
                  <w:hyperlink r:id="rId10"><w:r><w:t>BadLink</w:t></w:r></w:hyperlink>
                  <w:r><w:t xml:space="preserve"> {filler} </w:t></w:r>
                  <m:oMath><m:r><m:t>x+1</m:t></m:r></m:oMath>
                </w:p>
                <w:sectPr>
                  <w:headerReference w:type="default" r:id="rId11"/>
                  <w:pgSz w:w="12240" w:h="7200"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
    );
    let doc_rels_extra = format!(
        r#"<Relationship Id="rId10" Type="{REL_TYPE_HYPERLINK}" Target="javascript:alert(1)" TargetMode="External"/><Relationship Id="rId11" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>"#
    );
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[ExtraPart {
            path: "word/header1.xml",
            content_type: CONTENT_TYPE_HEADER,
            bytes: header_xml.as_bytes(),
        }],
    );
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("layout 3-page warning doc");
    assert!(layout.pages.len() >= 3);

    let ctx = ExportContext {
        package: &pkg,
        layout: Some(&layout),
        fonts: None,
    };
    let opts = ExportOptions {
        limits: ResourceLimits {
            max_warnings: 3,
            ..ResourceLimits::DEFAULT
        },
        ..ExportOptions::default()
    };
    let out = export_document_to_markdown(&ctx, &opts).expect("export warning cap doc");
    let link_warns = out
        .warnings
        .iter()
        .filter(|w| w.message.contains("hyperlink"))
        .count();
    let omml_warns = out
        .warnings
        .iter()
        .filter(|w| w.message.contains("OMML"))
        .count();
    let hdr_warns = out
        .warnings
        .iter()
        .filter(|w| w.part.as_deref() == Some("word/header1.xml"))
        .count();
    assert_eq!(link_warns, 1, "warnings: {:?}", out.warnings);
    assert_eq!(omml_warns, 1, "warnings: {:?}", out.warnings);
    assert_eq!(hdr_warns, 1, "warnings: {:?}", out.warnings);
    assert!(
        !out.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Truncated),
        "warnings must not truncate: {:?}",
        out.warnings
    );
}

#[test]
fn run_level_alternate_content_preserves_fallback_and_depth() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let mut deeply_nested = String::from("<w:t>TooDeep</w:t>");
    for _ in 0..=MAX_INLINE_DEPTH {
        deeply_nested = format!(
            "<mc:AlternateContent><mc:Fallback>{deeply_nested}</mc:Fallback></mc:AlternateContent>"
        );
    }
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:v="{VML_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:rPr><w:b/></w:rPr>
                    <mc:AlternateContent>
                      <mc:Fallback>
                        <mc:AlternateContent>
                          <mc:Fallback>
                            <w:t xml:space="preserve">fb </w:t>
                            <w:sym w:font="Symbol" w:char="00B1"/>
                            <w:noBreakHyphen/>
                            <w:t xml:space="preserve">end</w:t>
                          </mc:Fallback>
                        </mc:AlternateContent>
                        <w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>PictBox</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict>
                      </mc:Fallback>
                    </mc:AlternateContent>
                  </w:r>
                </w:p>
                <w:p>
                  <w:r>{deeply_nested}</w:r>
                </w:p>
              </w:body>
            </w:document>"#
    );
    let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default())
        .expect("export alternate content");
    assert!(
        out.markdown.contains("**fb ±\u{2011}end**"),
        "got:\n{}",
        out.markdown
    );
    assert!(
        out.markdown.contains("PictBox"),
        "missing PictBox fallback in:\n{}",
        out.markdown
    );
    assert!(
        !out.markdown.contains("TooDeep"),
        "depth cap must drop overly deep nested AlternateContent:\n{}",
        out.markdown
    );
}

#[test]
fn markdown_export_evaluates_choice_requires_and_process_content() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:wps="{}" xmlns:ext="urn:example:ext" xmlns:qual="urn:example:qual"
              mc:Ignorable="ext qual" mc:ProcessContent="ext:* qual:keep">
              <w:body>
                <ext:blockWrap>
                  <w:p>
                    <ext:inline><w:r><w:t xml:space="preserve">Wildcard </w:t></w:r></ext:inline>
                    <qual:keep><w:r><w:t xml:space="preserve">Qualified </w:t></w:r></qual:keep>
                    <qual:drop><w:r><w:t>Dropped </w:t></w:r></qual:drop>
                    <mc:AlternateContent>
                      <mc:Choice Requires="ext"><w:r><w:t>UnknownChoice</w:t></w:r></mc:Choice>
                      <mc:Choice Requires="wps"><w:r><w:t>SelectedChoice</w:t></w:r></mc:Choice>
                      <mc:Fallback><w:r><w:t>IgnoredFallback</w:t></w:r></mc:Fallback>
                    </mc:AlternateContent>
                  </w:p>
                </ext:blockWrap>
              </w:body>
            </w:document>"#,
        rocx_store::WPS_NS
    );
    let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export");
    assert!(
        out.markdown.contains("Wildcard Qualified SelectedChoice"),
        "{}",
        out.markdown
    );
    assert!(!out.markdown.contains("UnknownChoice"), "{}", out.markdown);
    assert!(
        !out.markdown.contains("IgnoredFallback"),
        "{}",
        out.markdown
    );
    assert!(!out.markdown.contains("Dropped"), "{}", out.markdown);
}

#[test]
fn markdown_export_and_loss_scan_propagate_mce_scope_to_cells_and_wrappers() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:rootext="urn:example:root-ext" xmlns:dropext="urn:example:drop-ext"
              mc:Ignorable="rootext dropext" mc:ProcessContent="rootext:*">
              <w:body xmlns:bext="urn:example:body-ext" mc:Ignorable="bext" mc:ProcessContent="bext:*">
                <w:sdt xmlns:sdtext="urn:example:sdt-ext" mc:Ignorable="sdtext" mc:ProcessContent="sdtext:*">
                  <w:sdtContent>
                    <w:ins w:id="1" w:author="Tester" xmlns:insext="urn:example:ins-ext" mc:Ignorable="insext" mc:ProcessContent="insext:*">
                      <bext:outer xmlns:wrapext="urn:example:wrap-ext" mc:Ignorable="wrapext" mc:ProcessContent="wrapext:*">
                        <w:p>
                          <sdtext:keep><insext:keep><wrapext:keep><w:r><w:t>WrapperChain</w:t></w:r></wrapext:keep></insext:keep></sdtext:keep>
                        </w:p>
                      </bext:outer>
                    </w:ins>
                  </w:sdtContent>
                </w:sdt>
                <w:tbl>
                  <w:tr>
                    <w:tc>
                      <rootext:cellKeep>
                        <w:p>
                          <w:r><w:rPr><w:color w:val="FF0000"/></w:rPr><w:t>CellKeep</w:t></w:r>
                          <w:r><w:footnoteReference w:id="1"/></w:r>
                        </w:p>
                      </rootext:cellKeep>
                      <dropext:cellDrop>
                        <w:p><w:r><w:t>CellDrop</w:t></w:r></w:p>
                        <w:drawing/>
                      </dropext:cellDrop>
                    </w:tc>
                  </w:tr>
                </w:tbl>
              </w:body>
            </w:document>"#
    );
    let footnotes_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:footnotes xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:fext="urn:example:fn-ext"
              mc:Ignorable="fext" mc:ProcessContent="fext:*">
              <w:footnote w:id="1">
                <w:sdt xmlns:fnsdt="urn:example:fn-sdt" mc:Ignorable="fnsdt" mc:ProcessContent="fnsdt:*">
                  <w:sdtContent>
                    <w:p><fext:a><fnsdt:b><w:r><w:t>NoteScope</w:t></w:r></fnsdt:b></fext:a></w:p>
                  </w:sdtContent>
                </w:sdt>
              </w:footnote>
            </w:footnotes>"#
    );
    let doc_rels_extra =
        format!(r#"<Relationship Id="rId13" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#);
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[ExtraPart {
            path: "word/footnotes.xml",
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.as_bytes(),
        }],
    );

    // Loss scan inside table cell must unwrap rootext:* (revealing color) and drop dropext:* (omitting drawing).
    let loss = inspect_markdown_save_loss(&pkg);
    assert!(
        loss.categories
            .contains(&MarkdownLossCategory::ColorsAndHighlighting),
        "expected color loss inside rootext:cellKeep in table cell; got {:?}",
        loss.categories
    );
    assert!(
        !loss.categories.contains(&MarkdownLossCategory::RichObjects),
        "ignored dropext:cellDrop inside table cell must not trigger RichObjects; got {:?}",
        loss.categories
    );

    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export");
    assert!(out.markdown.contains("WrapperChain"), "{}", out.markdown);
    assert!(out.markdown.contains("CellKeep"), "{}", out.markdown);
    assert!(out.markdown.contains("NoteScope"), "{}", out.markdown);
    assert!(!out.markdown.contains("CellDrop"), "{}", out.markdown);
}

#[test]
fn escapes_line_starts_after_hard_breaks_setext_runs_and_omml_pipes_in_tables() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:t>Before</w:t>
                    <w:br/><w:t>- item</w:t>
                    <w:br/><w:t># head</w:t>
                    <w:br/><w:t>&gt; quote</w:t>
                    <w:br/><w:t>1. num</w:t>
                    <w:br/><w:t>---</w:t>
                    <w:br/><w:t>===</w:t>
                  </w:r>
                </w:p>
                <w:p><w:r><w:t>---</w:t></w:r></w:p>
                <w:p><w:r><w:t>===</w:t></w:r></w:p>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Expr</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Val</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:p><m:oMath><m:r><m:t>|x|</m:t></m:r></m:oMath></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>ok</w:t></w:r></w:p></w:tc>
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
    let out = export_document_to_markdown(&ctx, &ExportOptions::default())
        .expect("export escaped lines and omml pipe table");
    for snippet in [
        "Before  \n\\- item  \n\\# head  \n\\> quote  \n1\\. num  \n\\---  \n\\===",
        "\n\n\\---\n\n\\===\n\n",
        r"| `\|x\|` | ok |",
    ] {
        assert!(
            out.markdown.contains(snippet),
            "missing `{snippet}` in:\n{}",
            out.markdown
        );
    }
}

#[test]
fn complex_fields_hyperlink_and_page_numpages_render_and_sanitize() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
              </w:style>
            </w:styles>"#
    );
    let footer_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:ftr xmlns:w="{WML_NS}">
              <w:p>
                <w:r><w:t xml:space="preserve">Pg </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>0</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:t xml:space="preserve"> of </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> NUMPAGES </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>0</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
              </w:p>
            </w:ftr>"#
    );
    let filler: String = (1..=350)
        .map(|i| format!("cell{i:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
              <w:body>
                <w:p>
                  <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                  <w:r><w:instrText xml:space="preserve"> HYPERLINK "https://example.org/docs" </w:instrText></w:r>
                  <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                  <w:r><w:t>ComplexOk</w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:r><w:t xml:space="preserve"> </w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                  <w:r><w:instrText xml:space="preserve"> HYPERLINK "javascript:alert(1)" </w:instrText></w:r>
                  <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                  <w:r><w:t>ComplexBad</w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:del w:id="1" w:author="a"><w:r><w:delInstrText xml:space="preserve"> HYPERLINK "https://deleted.example" </w:delInstrText><w:delText>DeletedField</w:delText></w:r></w:del>
                </w:p>
                <w:p>
                  <w:r><w:t xml:space="preserve">BodyPage </w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                  <w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>
                  <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                  <w:r><w:t>42</w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:r><w:t xml:space="preserve"> {filler}</w:t></w:r>
                </w:p>
                <w:sectPr>
                  <w:footerReference w:type="default" r:id="rId10"/>
                  <w:pgSz w:w="12240" w:h="7200"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
    );
    let doc_rels_extra =
        format!(r#"<Relationship Id="rId10" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>"#);
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[ExtraPart {
            path: "word/footer1.xml",
            content_type: CONTENT_TYPE_FOOTER,
            bytes: footer_xml.as_bytes(),
        }],
    );
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("layout complex fields doc");
    let total = layout.pages.len();
    assert!(total >= 2);

    let ctx = ExportContext {
        package: &pkg,
        layout: Some(&layout),
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default())
        .expect("export complex fields");

    assert!(
        out.markdown
            .contains("[ComplexOk](https://example.org/docs)"),
        "missing safe complex hyperlink in:\n{}",
        out.markdown
    );
    assert!(out.markdown.contains("ComplexBad"));
    assert!(!out.markdown.contains("javascript:"));
    assert!(!out.markdown.contains("DeletedField"));
    assert!(out.markdown.contains("BodyPage 42"));
    assert!(
        out.pages[0]
            .markdown
            .contains("[ComplexOk](https://example.org/docs)")
    );
    assert!(out.pages[0].markdown.contains("BodyPage 1"));
    assert_eq!(
        out.pages[0].footer_markdown.as_deref(),
        Some(format!("Pg 1 of {total}").as_str())
    );
    assert_eq!(
        out.pages[1].footer_markdown.as_deref(),
        Some(format!("Pg 2 of {total}").as_str())
    );
    let field_link_warns = out
        .warnings
        .iter()
        .filter(|w| w.kind == ImportWarningKind::Loss && w.message.contains("HYPERLINK field URL"))
        .count();
    assert_eq!(field_link_warns, 1, "warnings: {:?}", out.warnings);
}
