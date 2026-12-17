use super::*;

#[test]
fn bookmarks_omml_loss_warnings_and_list_scope_isolation() {
    let png = minimal_2x2_png();
    let num_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>"#;
    let hdr_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>HdrList</w:t></w:r></w:p>
</w:hdr>"#;
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
  xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
  xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"
  xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">
  <w:body>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>BodyList</w:t></w:r></w:p>
    <w:p>
      <w:bookmarkStart w:id="7" w:name="123 My Mark"/>
      <w:r><w:t>Target</w:t></w:r>
      <w:bookmarkEnd w:id="7"/>
      <w:hyperlink w:anchor="123 My Mark"><w:r><w:t>LinkA</w:t></w:r></w:hyperlink>
      <w:fldSimple w:instr=" REF &quot;123 My Mark&quot; "><w:r><w:t>RefA</w:t></w:r></w:fldSimple>
      <w:r><w:fldChar w:fldCharType="begin"/></w:r>
      <w:r><w:instrText> HYPERLINK \l "123 My Mark" </w:instrText></w:r>
      <w:r><w:fldChar w:fldCharType="separate"/></w:r>
      <w:r><w:t>LinkB</w:t></w:r>
      <w:r><w:fldChar w:fldCharType="end"/></w:r>
    </w:p>
    <m:oMathPara><m:oMath><m:r><m:t>E=mc2</m:t></m:r></m:oMath></m:oMathPara>
    <w:p>
      <w:pPr><w:rPr><w:moveFrom w:id="1" w:author="Ann" w:date="2026-01-01T00:00:00Z"/></w:rPr></w:pPr>
      <w:r>
        <w:drawing>
          <wp:anchor behindDoc="0">
            <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
            <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
            <wp:extent cx="914400" cy="914400"/>
            <wp:wrapTight wrapText="bothSides"><wp:wrapPolygon><wp:start x="0" y="0"/></wp:wrapPolygon></wp:wrapTight>
            <wp:docPr id="1" name="PolyPic"/>
            <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
              <pic:pic>
                <pic:nvPicPr><pic:cNvPr id="1" name="PolyPic"/><pic:cNvPicPr/></pic:nvPicPr>
                <pic:blipFill><a:blip r:embed="rImg"/></pic:blipFill>
                <pic:spPr><a:xfrm flipH="true"><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm></pic:spPr>
              </pic:pic>
            </a:graphicData></a:graphic>
          </wp:anchor>
        </w:drawing>
      </w:r>
    </w:p>
    <w:sectPr><w:headerReference w:type="default" r:id="rHdr"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rNum" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>
  <Relationship Id="rHdr" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>
  <Relationship Id="rImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/img.png"/>
</Relationships>"#;
    let pkg = build_test_package(
        &[
            ("word/document.xml", doc_xml),
            ("word/numbering.xml", num_xml),
            ("word/header1.xml", hdr_xml),
        ],
        rels,
        &[("word/media/img.png", &png)],
    );
    let art = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export bookmarks omml warnings");

    let content = read_odt_xml_entry(&art.bytes, "content.xml");
    let norm_bm = "123 My Mark";
    assert!(content.contains(&format!(r#"<text:bookmark-start text:name="{norm_bm}"/>"#)));
    assert!(content.contains(&format!(r#"<text:bookmark-end text:name="{norm_bm}"/>"#)));
    assert!(content.contains(&format!(
        r#"<text:bookmark-ref text:reference-format="text" text:ref-name="{norm_bm}">"#
    )));
    assert_eq!(
        content
            .matches(&format!(r##"xlink:href="#{norm_bm}""##))
            .count(),
        2
    );
    assert!(content.contains("<text:p>E=mc2</text:p>"));
    assert!(!content.contains("text:continue-list="));

    for needle in [
        "block OMML math expression",
        "tracked paragraph mark",
        "flipH/flipV",
        "wp:wrapPolygon",
    ] {
        assert!(
            art.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains(needle)),
            "expected Loss warning containing `{needle}`, got: {:?}",
            art.warnings
        );
    }
}

#[test]
fn odt_round_trips_drop_caps_page_borders_background_line_numbers_and_hyphenation() {
    use rocx_contracts::HyphenationSettings;
    use rocx_store::validate_package_invariants;

    use crate::odt::OdtCodec;
    use crate::odt::loss::inspect_odt_save_loss;
    use crate::{DocumentExporter, DocumentImporter};

    let _ = HyphenationSettings::default();
    let settings_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:displayBackgroundShape/>
  <w:autoHyphenation/>
  <w:consecutiveHyphenLimit w:val="3"/>
  <w:hyphenationZone w:val="360"/>
  <w:compat>
    <w:compatSetting w:name="rocxHyphenationMinLeadingChars" w:uri="https://github.com/Hefaistos68/rocx" w:val="3"/>
    <w:compatSetting w:name="rocxHyphenationMinTrailingChars" w:uri="https://github.com/Hefaistos68/rocx" w:val="3"/>
  </w:compat>
</w:settings>"#;

    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:background w:color="FFF8DC"/>
  <w:body>
    <w:p>
      <w:pPr>
        <w:framePr w:dropCap="drop" w:lines="3" w:hSpace="144" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/>
      </w:pPr>
      <w:r>
        <w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia" w:cs="Georgia"/></w:rPr>
        <w:t>L</w:t>
      </w:r>
    </w:p>
    <w:p>
      <w:r><w:t>orem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt.</w:t></w:r>
    </w:p>
    <w:p>
      <w:pPr>
        <w:suppressLineNumbers/>
        <w:suppressAutoHyphens/>
      </w:pPr>
      <w:r><w:t>Suppressed internationalization paragraph without line numbers.</w:t></w:r>
    </w:p>
    <w:sectPr>
      <w:pgSz w:w="12240" w:h="15840"/>
      <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
      <w:pgBorders w:zOrder="front" w:display="allPages" w:offsetFrom="page">
        <w:top w:val="single" w:sz="12" w:space="24" w:color="112233"/>
        <w:left w:val="single" w:sz="12" w:space="24" w:color="112233"/>
        <w:bottom w:val="single" w:sz="12" w:space="24" w:color="112233"/>
        <w:right w:val="single" w:sz="12" w:space="24" w:color="112233"/>
      </w:pgBorders>
      <w:lnNumType w:countBy="5" w:start="1" w:distance="360" w:restart="newPage"/>
    </w:sectPr>
  </w:body>
</w:document>"#;

    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rSet" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
</Relationships>"#;

    let pkg = build_test_package(
        &[
            ("word/document.xml", doc_xml),
            ("word/settings.xml", settings_xml),
        ],
        rels,
        &[],
    );

    let loss = inspect_odt_save_loss(&pkg);
    assert!(
        loss.categories.is_empty(),
        "expected no ODT save loss categories, got: {:?}",
        loss.categories
    );

    let exported = DocumentExporter::export(
        &OdtCodec,
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export to odt");
    assert_exported_odf_m20_features(&exported.bytes);

    let reimported =
        DocumentImporter::import(&OdtCodec, &exported.bytes, &ImportOptions::default())
            .expect("reimport odt");
    validate_package_invariants(&reimported.package).expect("valid reimported package");
    assert_reimported_m20_features(&reimported.package);
}

#[test]
fn export_warns_on_in_margin_drop_cap_and_exports_standalone_drop_cap() {
    use crate::DocumentExporter;
    use crate::odt::OdtCodec;

    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:pPr>
        <w:framePr w:dropCap="margin" w:lines="2" w:hSpace="72" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/>
      </w:pPr>
      <w:r><w:t>M</w:t></w:r>
    </w:p>
    <w:sectPr>
      <w:pgSz w:w="12240" w:h="15840"/>
      <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
    </w:sectPr>
  </w:body>
</w:document>"#;

    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#;
    let pkg = build_test_package(&[("word/document.xml", doc_xml)], rels, &[]);
    let exported = DocumentExporter::export(
        &OdtCodec,
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export in-margin drop cap");
    assert!(
        exported
            .warnings
            .iter()
            .any(|w| w.message.contains("in margin")),
        "expected in-margin warning: {:?}",
        exported.warnings
    );
    let content_odt = read_odt_xml_entry(&exported.bytes, "content.xml");
    assert!(content_odt.contains("<style:drop-cap"), "{content_odt}");
}

#[test]
fn export_roundtrips_standalone_break_after_page_and_narrow_grid_cols() {
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>ParaBeforeBreak</w:t></w:r></w:p>
    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
    <w:tbl>
      <w:tblGrid><w:gridCol w:w="23"/><w:gridCol w:w="2000"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>Thin</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Wide</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
    <w:p><w:r><w:t>AfterTable</w:t></w:r></w:p>
    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
    <w:tbl>
      <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>BeforeTbl</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#;
    let pkg = build_test_package(&[("word/document.xml", doc_xml)], rels, &[]);
    let exported = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export");
    let content_odt = read_odt_xml_entry(&exported.bytes, "content.xml");
    assert!(
        content_odt.contains(r#"fo:break-after="page""#),
        "{content_odt}"
    );
    assert!(
        content_odt.contains(r#"fo:break-before="page""#),
        "{content_odt}"
    );

    let reloaded =
        import_odt_to_package(&exported.bytes, &ImportOptions::default()).expect("reload");
    let d1 = rocx_store::semantic_digest(&pkg);
    let d2 = rocx_store::semantic_digest(&reloaded.package);
    assert_eq!(
        d1.stories[0].paragraphs.len(),
        d2.stories[0].paragraphs.len()
    );
    let doc_reloaded = format!("{:?}", reloaded.package.main_part().root);
    assert!(doc_reloaded.contains(r#"value: "23""#), "{doc_reloaded}");
    for p in &d2.stories[0].paragraphs {
        assert!(
            !p.paragraph_properties
                .iter()
                .any(|pr| pr == "pageBreakBefore"),
            "unexpected pageBreakBefore: {:?}",
            p.paragraph_properties
        );
    }
}

#[test]
fn export_preserves_drop_cap_bookmarks_break_before_and_transparent_cell_shd() {
    let png = minimal_2x2_png();
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
            xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
            xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
            xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
  <w:body>
    <w:p>
      <w:pPr>
        <w:pageBreakBefore/>
        <w:framePr w:dropCap="drop" w:lines="3" w:hSpace="0" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/>
      </w:pPr>
      <w:bookmarkStart w:id="1" w:name="DcMark"/>
      <w:r><w:t>D</w:t></w:r>
    </w:p>
    <w:p>
      <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
      <w:bookmarkEnd w:id="1"/>
    </w:p>
    <w:tbl>
      <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
      <w:tr>
        <w:tc>
          <w:tcPr><w:shd w:val="clear" w:fill="auto"/></w:tcPr>
          <w:p><w:r><w:t>Cell</w:t></w:r></w:p>
        </w:tc>
      </w:tr>
    </w:tbl>
    <w:p>
      <w:r>
        <w:drawing>
          <wp:anchor behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1" relativeHeight="0">
            <wp:simplePos x="0" y="0"/>
            <wp:positionH relativeFrom="page"><wp:posOffset>0</wp:posOffset></wp:positionH>
            <wp:positionV relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionV>
            <wp:extent cx="914400" cy="914400"/>
            <wp:wrapNone/>
            <wp:docPr id="1" name="Pic1"/>
            <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="p"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rImg1"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>
          </wp:anchor>
        </w:drawing>
      </w:r>
    </w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rImg1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>
</Relationships>"#;
    let pkg = build_test_package(
        &[("word/document.xml", doc_xml)],
        rels,
        &[("word/media/image1.png", &png)],
    );
    let exported = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export");
    let content_odt = read_odt_xml_entry(&exported.bytes, "content.xml");
    assert!(
        content_odt.contains(r#"fo:background-color="transparent""#),
        "{content_odt}"
    );
    assert!(
        !content_odt.contains(r#"text:anchor-type="page""#),
        "mixed column/page anchor must not become page-anchored: {content_odt}"
    );
    assert!(
        !content_odt.contains(r#"table:align="margins""#),
        "unexpected synthetic table:align: {content_odt}"
    );
    let reloaded =
        import_odt_to_package(&exported.bytes, &ImportOptions::default()).expect("reload");
    let d_re = rocx_store::semantic_digest(&reloaded.package);
    let doc_paras = &d_re
        .stories
        .iter()
        .find(|s| s.part_name == "word/document.xml")
        .expect("doc story")
        .paragraphs;
    assert!(
        doc_paras[0]
            .paragraph_properties
            .iter()
            .any(|p| p == "pageBreakBefore"),
        "lost pageBreakBefore on drop cap frame: {:?}",
        doc_paras[0].paragraph_properties
    );
    let raw_doc = format!("{:?}", reloaded.package.main_part().root);
    assert!(raw_doc.contains("DcMark"), "lost drop-cap bookmark");
}

#[test]
fn export_preserves_split_revisions_note_styles_and_shared_list_overrides() {
    let fn_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Note</w:t></w:r></w:p></w:footnote>
</w:footnotes>"#;
    let num_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="1">
    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
  </w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
  <w:num w:numId="2"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>
</w:numbering>"#;
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:ins w:id="10" w:author="Ada" w:date="2026-01-01T00:00:00Z"><w:r><w:t>A</w:t></w:r></w:ins>
      <w:r><w:t>B</w:t></w:r>
      <w:ins w:id="10" w:author="Ada" w:date="2026-01-01T00:00:00Z"><w:r><w:t>C</w:t></w:r></w:ins>
      <w:r><w:rPr><w:b/></w:rPr><w:footnoteReference w:id="1"/></w:r>
    </w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>One</w:t></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Five</w:t></w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rFn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>
  <Relationship Id="rNum" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>
</Relationships>"#;
    let pkg = build_test_package(
        &[
            ("word/document.xml", doc_xml),
            ("word/footnotes.xml", fn_xml),
            ("word/numbering.xml", num_xml),
        ],
        rels,
        &[],
    );
    let exported = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export");
    let content_odt = read_odt_xml_entry(&exported.bytes, "content.xml");
    assert_eq!(content_odt.matches("<text:changed-region ").count(), 1);
    assert_eq!(content_odt.matches("<text:list ").count(), 1);
    assert!(content_odt.contains(r#"text:start-value="5""#));
    let reloaded =
        import_odt_to_package(&exported.bytes, &ImportOptions::default()).expect("reload");
    let fn_raw = format!(
        "{:?}",
        reloaded
            .package
            .parts()
            .get(&rocx_contracts::PartId::new("word/footnotes.xml".to_owned()).unwrap())
            .expect("footnotes")
            .root
    );
    assert!(
        !fn_raw.contains("  Note"),
        "expected single spacer trim: {fn_raw}"
    );
}

#[test]
fn export_includes_manifest_rdf_and_preserves_empty_doc_defaults() {
    let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults><w:rPrDefault><w:rPr/></w:rPrDefault><w:pPrDefault><w:pPr/></w:pPrDefault></w:docDefaults>
</w:styles>"#;
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body>
</w:document>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rSty" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;
    let pkg = build_test_package(
        &[
            ("word/document.xml", doc_xml),
            ("word/styles.xml", styles_xml),
        ],
        rels,
        &[],
    );
    let exported = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export");
    let manifest_rdf = read_odt_xml_entry(&exported.bytes, "manifest.rdf");
    assert!(manifest_rdf.contains("ContentFile"), "{manifest_rdf}");
    assert!(manifest_rdf.contains("StylesFile"), "{manifest_rdf}");
    let manifest_xml = read_odt_xml_entry(&exported.bytes, "META-INF/manifest.xml");
    assert!(
        manifest_xml.contains(r#"manifest:full-path="manifest.rdf""#),
        "{manifest_xml}"
    );
    assert!(
        manifest_xml.contains(r#"manifest:media-type="application/rdf+xml""#),
        "{manifest_xml}"
    );
    let odt_styles = read_odt_xml_entry(&exported.bytes, "styles.xml");
    assert!(
        !odt_styles.contains(r#"fo:line-height="107.9"#),
        "unexpected synthetic line-height: {odt_styles}"
    );
}
