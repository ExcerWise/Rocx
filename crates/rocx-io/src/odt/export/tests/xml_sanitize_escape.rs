use super::*;

#[test]
fn xml_helpers_sanitize_and_escape_cleanly() {
    let mut warnings = WarningCollector::new(64);
    let clean = xml::esc_text("A & B < C\u{0007}D", &mut warnings).expect("esc");
    assert_eq!(clean, "A &amp; B &lt; CD");
    assert!(!warnings.into_warnings().is_empty());

    let nc = xml::sanitize_odf_ncname("123 My Style!", "S");
    assert!(nc.starts_with("S_123"));
}

#[test]
fn encode_odf_whitespace_preserves_leading_trailing_and_multi_spaces() {
    let mut w = WarningCollector::new(64);
    let mut out = String::new();
    story::write_odf_text_with_ws("  Hello   World  ", &mut out, &mut w).expect("ws");
    assert_eq!(
        out,
        r#"<text:s text:c="2"/>Hello <text:s text:c="2"/>World<text:s text:c="2"/>"#
    );

    let mut single = String::new();
    story::write_odf_text_with_ws("Normal prose", &mut single, &mut w).expect("ws");
    assert_eq!(single, "Normal prose");

    let mut after_ctrl = String::new();
    story::write_odf_text_with_ws("A\t B\n C", &mut after_ctrl, &mut w).expect("ws");
    assert_eq!(
        after_ctrl,
        "A<text:tab/><text:s/>B<text:line-break/><text:s/>C"
    );
}

#[test]
fn export_respects_cancellation_and_missing_document_part() {
    let pkg = OoxmlPackage::new_blank();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions {
            cancel,
            ..ExportOptions::default()
        },
    )
    .expect_err("cancelled");
    assert!(matches!(err, IoError::Cancelled));

    let bare = build_test_package(
        &[(
            "word/document.xml",
            r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#,
        )],
        "",
        &[],
    );
    let err2 = export_document_to_odt(
        &ExportContext {
            package: &bare,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect_err("missing w:body");
    assert!(matches!(err2, IoError::Odt(_)));
}

#[test]
fn export_theme_colors_fonts_table_grid_and_revisions() {
    let theme_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office">
  <a:themeElements>
    <a:clrScheme name="Custom">
      <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
      <a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>
      <a:dk2><a:srgbClr val="1F497D"/></a:dk2>
      <a:lt2><a:srgbClr val="EEECE1"/></a:lt2>
      <a:accent1><a:srgbClr val="4F81BD"/></a:accent1>
      <a:accent2><a:srgbClr val="C0504D"/></a:accent2>
      <a:accent3><a:srgbClr val="9BBB59"/></a:accent3>
      <a:accent4><a:srgbClr val="8064A2"/></a:accent4>
      <a:accent5><a:srgbClr val="4BACC6"/></a:accent5>
      <a:accent6><a:srgbClr val="F79646"/></a:accent6>
      <a:hlink><a:srgbClr val="0000FF"/></a:hlink>
      <a:folHlink><a:srgbClr val="800080"/></a:folHlink>
    </a:clrScheme>
    <a:fontScheme name="CustomFonts">
      <a:majorFont><a:latin typeface="Cambria"/></a:majorFont>
      <a:minorFont><a:latin typeface="Calibri"/></a:minorFont>
    </a:fontScheme>
  </a:themeElements>
</a:theme>"#;

    let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi"/><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>
  <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:rFonts w:asciiTheme="majorHAnsi"/><w:b/><w:sz w:val="32"/></w:rPr></w:style>
  <w:style w:type="table" w:styleId="CustomBand">
    <w:name w:val="Custom Band"/>
    <w:tblStylePr w:type="firstRow">
      <w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr>
      <w:tcPr><w:shd w:val="clear" w:fill="1F497D"/></w:tcPr>
    </w:tblStylePr>
  </w:style>
</w:styles>"#;

    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/><w:pPrChange w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:pPr/></w:pPrChange></w:pPr><w:r><w:t>Theme Heading</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:color w:themeColor="accent1"/><w:highlight w:val="yellow"/><w:rPrChange w:id="2" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:rPr/></w:rPrChange></w:rPr><w:t>Colored</w:t></w:r><w:ins w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t> Added</w:t></w:r></w:ins><w:del w:author="Bob" w:date="2026-01-02T00:00:00Z"><w:r><w:delText> Gone</w:delText></w:r></w:del></w:p>
    <w:p><w:moveFrom w:author="Carl" w:date="2026-01-03T00:00:00Z"><w:r><w:t>MovedOld</w:t></w:r></w:moveFrom><w:moveTo w:author="Carl" w:date="2026-01-03T00:00:00Z"><w:r><w:t>MovedNew</w:t></w:r></w:moveTo></w:p>
    <w:tbl>
      <w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblLook w:firstRow="1"/></w:tblPr>
      <w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>
      <w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>SpanHdr</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>VTop</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>R2C2</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;

    let doc_rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdTheme" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="theme/theme1.xml"/>
  <Relationship Id="rIdStyles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;
    let pkg = build_test_package(
        &[
            ("word/theme/theme1.xml", theme_xml),
            ("word/styles.xml", styles_xml),
            ("word/document.xml", doc_xml),
        ],
        doc_rels,
        &[],
    );

    let artifact = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("odt export");
    assert!(sniff_odt_zip_magic(&artifact.bytes));
    assert!(
        artifact
            .warnings
            .iter()
            .any(|w| w.message.contains("moveFrom"))
    );
    assert!(
        artifact
            .warnings
            .iter()
            .any(|w| w.message.contains("moveTo"))
    );

    let imported =
        import_odt_to_package(&artifact.bytes, &ImportOptions::default()).expect("reimport odt");
    assert_eq!(imported.format, FormatId::Odt);
    let re_doc = imported.package.main_part();
    let re_bytes = rocx_store::serialize_ooxml_part(re_doc).expect("xml");
    let re_xml = String::from_utf8_lossy(&re_bytes);
    assert!(re_xml.contains("Theme Heading"));
    assert!(re_xml.contains("4F81BD"));
    assert!(re_xml.contains("Added"));
    assert!(re_xml.contains("Gone"));
    assert!(re_xml.contains("MovedNew"));
    assert!(re_xml.contains("SpanHdr"));
    assert!(re_xml.contains("w:gridSpan w:val=\"2\""));
    assert!(re_xml.contains("w:vMerge"));
}

#[test]
fn export_drawings_svg_crop_rot_opacity_and_external_link_loss() {
    let png = minimal_2x2_png();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100pt" height="50pt"><rect width="100" height="50"/></svg>"#;
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
  xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
  xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"
  xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main">
  <w:body>
    <w:p>
      <w:r>
        <w:drawing>
          <wp:inline>
            <wp:extent cx="914400" cy="457200"/>
            <wp:docPr id="1" name="VecImg" title="T" descr="D"/>
            <a:graphic>
              <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                <pic:pic>
                  <pic:nvPicPr><pic:cNvPr id="1" name="VecImg"/></pic:nvPicPr>
                  <pic:blipFill>
                    <a:blip r:embed="rIdPng">
                      <a:alphaModFix amt="50000"/>
                      <a:extLst><a:ext uri="{96DAC541-7B7A-43D3-8B79-37D633B846F1}"><asvg:svgBlip r:embed="rIdSvg"/></a:ext></a:extLst>
                    </a:blip>
                    <a:srcRect l="10000" t="20000" r="10000" b="20000"/>
                  </pic:blipFill>
                  <pic:spPr><a:xfrm rot="5400000"/></pic:spPr>
                </pic:pic>
              </a:graphicData>
            </a:graphic>
          </wp:inline>
        </w:drawing>
      </w:r>
      <w:r>
        <w:drawing>
          <wp:inline>
            <wp:extent cx="914400" cy="914400"/>
            <a:graphic>
              <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                <pic:pic>
                  <pic:blipFill><a:blip r:link="rIdExtImg"/></pic:blipFill>
                </pic:pic>
              </a:graphicData>
            </a:graphic>
          </wp:inline>
        </w:drawing>
      </w:r>
    </w:p>
    <w:sectPr/>
  </w:body>
</w:document>"#;

    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdPng" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>
  <Relationship Id="rIdSvg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image2.svg"/>
  <Relationship Id="rIdExtImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="https://example.com/secret.png" TargetMode="External"/>
</Relationships>"#;
    let pkg = build_test_package(
        &[("word/document.xml", doc_xml)],
        rels,
        &[
            ("word/media/image1.png", &png),
            ("word/media/image2.svg", svg),
        ],
    );

    let artifact = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export drawings");

    assert!(
        artifact
            .warnings
            .iter()
            .any(|w| w.message.contains("external linked image"))
    );

    let archive = zip::ZipArchive::new(std::io::Cursor::new(&artifact.bytes)).expect("zip");
    let mut has_svg = false;
    let mut has_png = false;
    for i in 0..archive.len() {
        let name = archive
            .name_for_index(i)
            .and_then(Result::ok)
            .unwrap_or_default();
        if name.ends_with(".svg") {
            has_svg = true;
        }
        if name.ends_with(".png") {
            has_png = true;
        }
    }
    assert!(has_svg && has_png);

    let re = import_odt_to_package(
        &artifact.bytes,
        &ImportOptions {
            limits: ResourceLimits::DEFAULT,
            ..ImportOptions::default()
        },
    )
    .expect("reimport");
    assert!(re.package.external_targets().is_empty());
}

#[test]
fn export_threaded_comments_lists_notes_sections_and_fields() {
    let num_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="1">
    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
    <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
  </w:abstractNum>
  <w:num w:numId="10"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>"#;

    let fn_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:footnote w:id="-1" w:type="separator"><w:p/></w:footnote>
  <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Footnote note</w:t></w:r></w:p></w:footnote>
</w:footnotes>"#;

    let en_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:endnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:endnote w:id="-1" w:type="separator"><w:p/></w:endnote>
  <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/></w:r><w:r><w:t xml:space="preserve"> Endnote note</w:t></w:r></w:p></w:endnote>
</w:endnotes>"#;

    let cmt_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">
  <w:comment w:id="1" w:author="Alice" w:initials="AL" w:date="2026-01-01T10:00:00Z"><w:p w14:paraId="00000010"><w:r><w:t>Root note</w:t></w:r></w:p></w:comment>
  <w:comment w:id="2" w:author="Bob" w:initials="BO" w:date="2026-01-01T11:00:00Z"><w:p w14:paraId="00000011"><w:r><w:t>Reply text</w:t></w:r></w:p></w:comment>
</w:comments>"#;

    let cmt_ext_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml">
  <w15:commentEx w15:paraId="00000010" w15:done="1"/>
  <w15:commentEx w15:paraId="00000011" w15:paraIdParent="00000010" w15:done="0"/>
</w15:commentsEx>"#;

    let settings_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:evenAndOddHeaders/><w:trackRevisions/></w:settings>"#;

    let core_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Export Title</dc:title><dc:creator>Spec Author</dc:creator><cp:keywords>alpha, beta</cp:keywords></cp:coreProperties>"#;

    let hdr_xml = r#"<?xml version="1.0" encoding="UTF-8"?><w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>DefaultHdr</w:t></w:r></w:p></w:hdr>"#;

    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <w:body>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="10"/></w:numPr></w:pPr><w:commentRangeStart w:id="1"/><w:r><w:t>Item 1</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="10"/></w:numPr></w:pPr><w:r><w:t>Sub</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
    <w:p><w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> NUMPAGES </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>2</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:hyperlink r:id="rUnsafe"><w:r><w:t>Click</w:t></w:r></w:hyperlink></w:p>
    <w:sectPr><w:headerReference w:type="default" r:id="rHdr"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;

    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rNum" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>
  <Relationship Id="rFn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>
  <Relationship Id="rEn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes" Target="endnotes.xml"/>
  <Relationship Id="rCmt" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/>
  <Relationship Id="rCmtEx" Type="http://schemas.microsoft.com/office/2011/relationships/commentsExtended" Target="commentsExtended.xml"/>
  <Relationship Id="rSet" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
  <Relationship Id="rHdr" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>
  <Relationship Id="rUnsafe" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="javascript:alert(1)" TargetMode="External"/>
</Relationships>"#;

    let pkg = build_test_package(
        &[
            ("word/document.xml", doc_xml),
            ("word/numbering.xml", num_xml),
            ("word/footnotes.xml", fn_xml),
            ("word/endnotes.xml", en_xml),
            ("word/comments.xml", cmt_xml),
            ("word/commentsExtended.xml", cmt_ext_xml),
            ("word/settings.xml", settings_xml),
            ("word/header1.xml", hdr_xml),
            ("docProps/core.xml", core_xml),
        ],
        rels,
        &[],
    );

    let artifact = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export");
    assert!(
        artifact
            .warnings
            .iter()
            .any(|w| w.message.contains("hyperlink"))
    );

    let re = import_odt_to_package(&artifact.bytes, &ImportOptions::default()).expect("reimport");
    let re_cmts = list_comments(&re.package);
    assert_eq!(re_cmts.len(), 2);
    assert!(re_cmts.iter().any(|c| c.parent_comment_id.is_some()));
    assert!(re_cmts.iter().any(|c| c.done));
    let re_meta = PackageMetadata::from_package(&re.package);
    assert_eq!(re_meta.title.as_deref(), Some("Export Title"));
    assert_eq!(re_meta.author.as_deref(), Some("Spec Author"));
}

#[test]
fn export_covers_multisection_hf_conditional_table_altcontent_fields_and_limits() {
    let png = minimal_2x2_png();
    let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="table" w:styleId="BandedTbl">
    <w:name w:val="Banded Tbl"/>
    <w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:color="000000"/><w:insideH w:val="single" w:sz="4" w:color="CCCCCC"/></w:tblBorders></w:tblPr>
    <w:tblStylePr w:type="firstRow">
      <w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr>
      <w:tcPr><w:shd w:val="clear" w:fill="1F497D"/></w:tcPr>
    </w:tblStylePr>
    <w:tblStylePr w:type="band1Horz">
      <w:tcPr><w:shd w:val="clear" w:fill="F2F2F2"/></w:tcPr>
    </w:tblStylePr>
  </w:style>
</w:styles>"#;

    let hdr_def = r#"<?xml version="1.0" encoding="UTF-8"?><w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>SecDefHdr</w:t></w:r></w:p></w:hdr>"#;
    let hdr_first = r#"<?xml version="1.0" encoding="UTF-8"?><w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>SecFirstHdr</w:t></w:r></w:p></w:hdr>"#;
    let hdr_even = r#"<?xml version="1.0" encoding="UTF-8"?><w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>SecEvenHdr</w:t></w:r></w:p></w:hdr>"#;
    let settings_xml = r#"<?xml version="1.0" encoding="UTF-8"?><w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:evenAndOddHeaders/><w:defaultTabStop w:val="720"/></w:settings>"#;

    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
  xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"
  xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"
  xmlns:v="urn:schemas-microsoft-com:vml">
  <w:body>
    <w:p>
      <w:pPr><w:sectPr><w:titlePg/><w:headerReference w:type="default" r:id="rHDef"/><w:headerReference w:type="first" r:id="rHFst"/><w:headerReference w:type="even" r:id="rHEvn"/><w:pgSz w:w="12240" w:h="15840"/><w:pgNumType w:start="3" w:fmt="decimal"/><w:cols w:num="2" w:space="720" w:sep="1"/></w:sectPr></w:pPr>
      <w:bookmarkStart w:id="0" w:name="SecStart"/>
      <w:r><w:t>Sec1Para</w:t><w:sym w:font="Wingdings" w:char="F0FC"/><w:br w:type="page"/><w:t>AfterBr</w:t></w:r>
      <w:bookmarkEnd w:id="0"/>
    </w:p>
    <w:p>
      <w:r>
        <mc:AlternateContent>
          <mc:Choice Requires="wps"><w:t/></mc:Choice>
          <mc:Fallback><w:pict><v:shape><v:imagedata r:id="rImg1"/></v:shape></w:pict></mc:Fallback>
        </mc:AlternateContent>
      </w:r>
      <w:r><w:fldChar w:fldCharType="begin"/></w:r>
      <w:r><w:instrText> HYPERLINK "https://example.com/docs" </w:instrText></w:r>
      <w:r><w:fldChar w:fldCharType="separate"/></w:r>
      <w:r><w:t>Docs</w:t></w:r>
      <w:r><w:fldChar w:fldCharType="end"/></w:r>
      <w:fldSimple w:instr=" TOC \o &quot;1-3&quot; "><w:r><w:t>CachedTOC</w:t></w:r></w:fldSimple>
      <w:fldSimple w:instr=" REF SecStart "><w:r><w:t>RefTxt</w:t></w:r></w:fldSimple>
      <w:fldSimple w:instr=" AUTHOR "><w:r><w:t>A</w:t></w:r></w:fldSimple>
    </w:p>
    <w:tbl>
      <w:tblPr><w:tblStyle w:val="BandedTbl"/><w:tblLook w:firstRow="1" w:noHBand="0"/></w:tblPr>
      <w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>HdrCell</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tbl><w:tblGrid><w:gridCol w:w="1200"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>NestedCell</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:tc></w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/></w:sectPr>
  </w:body>
</w:document>"#;

    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rSty" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
  <Relationship Id="rSet" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
  <Relationship Id="rHDef" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>
  <Relationship Id="rHFst" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header2.xml"/>
  <Relationship Id="rHEvn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header3.xml"/>
  <Relationship Id="rImg1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>
</Relationships>"#;

    let pkg = build_test_package(
        &[
            ("word/document.xml", doc_xml),
            ("word/styles.xml", styles_xml),
            ("word/settings.xml", settings_xml),
            ("word/header1.xml", hdr_def),
            ("word/header2.xml", hdr_first),
            ("word/header3.xml", hdr_even),
        ],
        rels,
        &[("word/media/image1.png", &png)],
    );

    let artifact = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export rich features");
    assert!(artifact.warnings.iter().any(|w| w.message.contains("TOC")));

    let re = import_odt_to_package(&artifact.bytes, &ImportOptions::default()).expect("reimport");
    let re_xml = String::from_utf8_lossy(
        &rocx_store::serialize_ooxml_part(re.package.main_part()).expect("ser"),
    )
    .into_owned();
    assert!(re_xml.contains("Sec1Para"));
    assert!(re_xml.contains("AfterBr"));
    assert!(re_xml.contains("Docs"));
    assert!(
        re.package
            .external_targets()
            .iter()
            .any(|e| e.raw_target == "https://example.com/docs")
    );
    assert!(re_xml.contains("NestedCell"));

    let tight = ExportOptions {
        limits: ResourceLimits {
            max_package_bytes: 100,
            ..ResourceLimits::DEFAULT
        },
        ..ExportOptions::default()
    };
    let err = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &tight,
    )
    .expect_err("byte budget");
    assert!(matches!(err, IoError::LimitExceeded(_)));
}

#[test]
fn table_borders_outer_box_conditional_and_none_precedence() {
    let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="table" w:styleId="WholeTbl">
    <w:name w:val="Whole Tbl"/>
    <w:tblStylePr w:type="wholeTable">
      <w:tblPr><w:tblBorders><w:top w:val="single" w:sz="6" w:color="123456"/><w:left w:val="single" w:sz="6" w:color="123456"/><w:bottom w:val="single" w:sz="6" w:color="123456"/><w:right w:val="single" w:sz="6" w:color="123456"/><w:insideH w:val="single" w:sz="6" w:color="123456"/><w:insideV w:val="single" w:sz="6" w:color="123456"/></w:tblBorders></w:tblPr>
    </w:tblStylePr>
  </w:style>
  <w:style w:type="table" w:styleId="CondFirstRow">
    <w:name w:val="Cond First Row"/>
    <w:tblPr><w:tblBorders><w:insideH w:val="single" w:sz="4" w:color="CCCCCC"/></w:tblBorders></w:tblPr>
    <w:tblStylePr w:type="firstRow">
      <w:tcPr><w:tcBorders><w:bottom w:val="single" w:sz="8" w:color="FF0000"/></w:tcBorders></w:tcPr>
    </w:tblStylePr>
  </w:style>
</w:styles>"#;

    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:tbl>
      <w:tblPr><w:tblBorders><w:top w:val="single" w:sz="8" w:color="112233"/><w:left w:val="single" w:sz="8" w:color="112233"/><w:bottom w:val="single" w:sz="8" w:color="112233"/><w:right w:val="single" w:sz="8" w:color="112233"/></w:tblBorders></w:tblPr>
      <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>BoxTL</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>BoxTR</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:p><w:r><w:t>BoxBL</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>BoxBR</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:tbl>
      <w:tblPr><w:tblStyle w:val="CondFirstRow"/><w:tblLook w:firstRow="1"/></w:tblPr>
      <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>FirstRowCell</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:p><w:r><w:t>SecondRowCell</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:tbl>
      <w:tblPr><w:tblStyle w:val="WholeTbl"/><w:tblBorders><w:top w:val="none"/><w:left w:val="none"/><w:bottom w:val="none"/><w:right w:val="none"/><w:insideH w:val="none"/><w:insideV w:val="none"/></w:tblBorders></w:tblPr>
      <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>ClearedCell</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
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
    let art = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export table borders");
    let content = read_odt_xml_entry(&art.bytes, "content.xml");

    let tl = cell_style_props_for_text(&content, "BoxTL");
    assert!(tl.contains(r##"fo:border-top="1pt solid #112233""##));
    assert!(tl.contains(r##"fo:border-left="1pt solid #112233""##));
    assert!(!tl.contains("fo:border-bottom="));
    assert!(!tl.contains("fo:border-right="));

    let br = cell_style_props_for_text(&content, "BoxBR");
    assert!(br.contains(r##"fo:border-bottom="1pt solid #112233""##));
    assert!(br.contains(r##"fo:border-right="1pt solid #112233""##));
    assert!(!br.contains("fo:border-top="));
    assert!(!br.contains("fo:border-left="));

    let r1 = cell_style_props_for_text(&content, "FirstRowCell");
    assert!(r1.contains(r##"fo:border-bottom="1pt solid #ff0000""##));
    let r2 = cell_style_props_for_text(&content, "SecondRowCell");
    assert!(r2.contains(r##"fo:border-top="0.5pt solid #cccccc""##));

    let cleared = cell_style_props_for_text(&content, "ClearedCell");
    assert!(!cleared.contains("#123456"));
}

#[test]
fn table_multicolumn_vmerge_and_based_on_table_grid() {
    let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="table" w:styleId="GridChild">
    <w:name w:val="Grid Child"/>
    <w:basedOn w:val="TableGrid"/>
  </w:style>
</w:styles>"#;

    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:tbl>
      <w:tblPr><w:tblStyle w:val="GridChild"/></w:tblPr>
      <w:tblGrid><w:gridCol w:w="1500"/><w:gridCol w:w="1500"/><w:gridCol w:w="1500"/></w:tblGrid>
      <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>WideVert</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Side0</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>Side1</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>Side2</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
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
    let art = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export multicol vmerge");
    let content = read_odt_xml_entry(&art.bytes, "content.xml");
    assert!(content.contains(r#"table:number-columns-spanned="2""#));
    assert!(content.contains(r#"table:number-rows-spanned="3""#));
    assert!(!content.contains(r#"table:number-rows-spanned="5""#));
    let side1 = cell_style_props_for_text(&content, "Side1");
    assert!(side1.contains("0.5pt solid #000000"));
}

#[test]
fn mixed_run_ordering_and_styled_page_break() {
    let fn_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:footnote w:id="1"><w:p><w:r><w:t>FnBody</w:t></w:r></w:p></w:footnote>
</w:footnotes>"#;
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:r>
        <w:rPr><w:b/><w:color w:val="CC0000"/></w:rPr>
        <w:t>Sub</w:t>
        <w:footnoteReference w:id="1"/>
        <w:t>Mid</w:t>
        <w:br w:type="page"/>
        <w:t>AfterBr</w:t>
      </w:r>
    </w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rFn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>
</Relationships>"#;
    let pkg = build_test_package(
        &[
            ("word/document.xml", doc_xml),
            ("word/footnotes.xml", fn_xml),
        ],
        rels,
        &[],
    );
    let art = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export mixed run");
    let content = read_odt_xml_entry(&art.bytes, "content.xml");
    let sub_pos = content.find("Sub</text:span>").expect("styled Sub span");
    let note_pos = content.find("<text:note ").expect("note");
    let mid_pos = content.find("Mid</text:span>").expect("styled Mid span");
    let after_pos = content
        .find("AfterBr</text:span>")
        .expect("styled AfterBr span");
    assert!(sub_pos < note_pos && note_pos < mid_pos && mid_pos < after_pos);
}
