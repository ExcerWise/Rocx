use std::fmt::Write as _;

use rocx_contracts::{ImportWarningKind, PartId, ResourceLimits};

use super::import_hwpx_to_package;
use crate::hwpx::HwpxCodec;
use crate::hwpx::package::{HWPX_OPF_NS, HwpxWriteEntry, write_hwpx_zip};
use crate::limits::{
    MAX_HWPX_IMAGES, MAX_HWPX_NESTING_DEPTH, MAX_HWPX_TABLE_COLS, MAX_HWPX_TABLE_ROWS,
};
use crate::{CancellationToken, DocumentImporter, FormatId, ImportOptions, IoError};

fn make_hwpx(header_xml: &str, sections: &[(&str, &str)], extra: &[HwpxWriteEntry<'_>]) -> Vec<u8> {
    let mut entries = Vec::with_capacity(1 + sections.len() + extra.len());
    entries.push(HwpxWriteEntry {
        path: "Contents/header.xml",
        bytes: header_xml.as_bytes(),
        media_type: "application/xml",
    });
    for (path, xml) in sections {
        entries.push(HwpxWriteEntry {
            path,
            bytes: xml.as_bytes(),
            media_type: "application/xml",
        });
    }
    entries.extend_from_slice(extra);
    write_hwpx_zip(
        &entries,
        &ResourceLimits::DEFAULT,
        &CancellationToken::new(),
    )
    .expect("write test hwpx")
}

fn part_xml(pkg: &rocx_store::OoxmlPackage, path: &str) -> String {
    let pid = PartId::new(path).expect("valid part id");
    let part = pkg.part(&pid).expect("part present");
    let bytes = rocx_store::serialize_ooxml_part(part).expect("serialize part");
    String::from_utf8(bytes).expect("utf8 xml")
}

fn assert_contains_all(haystack: &str, needles: &[&str]) {
    for needle in needles {
        assert!(
            haystack.contains(needle),
            "expected XML to contain `{needle}`, got:\n{haystack}"
        );
    }
}

fn tiny_png_bytes() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([0x1f, 0x4e, 0x79, 0xff]));
    let mut buf = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut buf, image::ImageFormat::Png)
        .expect("encode png");
    buf.into_inner()
}

const SAMPLE_HEADER: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head"
         xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core"
         xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"
         version="1.4" secCnt="1">
  <hh:refList>
    <hh:fontfaces itemCnt="2">
      <hh:fontface lang="HANGUL" fontCnt="2">
        <hh:font id="0" face="함초롬돋움" type="TTF" isEmbedded="0"/>
        <hh:font id="1" face="맑은 고딕" type="TTF" isEmbedded="0"/>
      </hh:fontface>
      <hh:fontface lang="LATIN" fontCnt="1">
        <hh:font id="0" face="Calibri" type="TTF" isEmbedded="0"/>
      </hh:fontface>
    </hh:fontfaces>
    <hh:borderFills itemCnt="3">
      <hh:borderFill id="1">
        <hh:leftBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:rightBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:topBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:bottomBorder type="NONE" width="0.1 mm" color="none"/>
      </hh:borderFill>
      <hh:borderFill id="2">
        <hh:leftBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:rightBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:topBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:bottomBorder type="NONE" width="0.1 mm" color="none"/>
        <hc:fillBrush>
          <hc:winBrush faceColor="#ffffff" hatchColor="#999999" alpha="0"/>
        </hc:fillBrush>
      </hh:borderFill>
      <hh:borderFill id="3">
        <hh:leftBorder type="SOLID" width="0.2 mm" color="#1f4e79"/>
        <hh:rightBorder type="DASH" width="0.12 mm" color="#1f4e79"/>
        <hh:topBorder type="DOUBLE_SLIM" width="0.4 mm" color="#000000"/>
        <hh:bottomBorder type="DOT" width="0.1 mm" color="#333333"/>
        <hc:fillBrush>
          <hc:winBrush faceColor="#eef3f9" hatchColor="#999999" alpha="0"/>
        </hc:fillBrush>
      </hh:borderFill>
    </hh:borderFills>
    <hh:charProperties itemCnt="2">
      <hh:charPr id="0" height="1000" textColor="#000000" shadeColor="none">
        <hh:fontRef hangul="0" latin="0"/>
      </hh:charPr>
      <hh:charPr id="1" height="1400" textColor="#1f4e79" shadeColor="#ffff00">
        <hh:fontRef hangul="1" latin="0"/>
        <hh:bold/>
        <hh:italic/>
        <hh:underline type="BOTTOM" shape="SOLID" color="#1f4e79"/>
        <hh:strikeout shape="SOLID" color="#ff0000"/>
        <hh:supscript/>
      </hh:charPr>
    </hh:charProperties>
    <hh:tabProperties itemCnt="1">
      <hh:tabPr id="1" autoTabLeft="0" autoTabRight="0">
        <hh:tabItem pos="3600" type="CENTER" leader="DOT"/>
      </hh:tabPr>
    </hh:tabProperties>
    <hh:numberings itemCnt="1">
      <hh:numbering id="1" start="1">
        <hh:paraHead start="1" level="1" align="LEFT" numFormat="GANADA">^1.</hh:paraHead>
        <hh:paraHead start="1" level="2" align="LEFT" numFormat="CHOSUNG">^2)</hh:paraHead>
        <hh:paraHead start="1" level="3" align="LEFT" numFormat="DIGIT">^3.</hh:paraHead>
        <hh:paraHead start="1" level="4" align="LEFT" numFormat="ROMAN_CAPITAL">^4.</hh:paraHead>
        <hh:paraHead start="1" level="5" align="LEFT" numFormat="ROMAN_SMALL">^5.</hh:paraHead>
        <hh:paraHead start="1" level="6" align="LEFT" numFormat="LATIN_CAPITAL">^6.</hh:paraHead>
        <hh:paraHead start="1" level="7" align="LEFT" numFormat="LATIN_SMALL">^7.</hh:paraHead>
      </hh:numbering>
    </hh:numberings>
    <hh:bullets itemCnt="1">
      <hh:bullet id="1" char="•">
        <hh:paraHead level="0">•</hh:paraHead>
      </hh:bullet>
    </hh:bullets>
    <hh:paraProperties itemCnt="4">
      <hh:paraPr id="0" tabPrIDRef="0">
        <hh:align horizontal="JUSTIFY"/>
        <hh:border borderFillIDRef="2"/>
      </hh:paraPr>
      <hh:paraPr id="1" tabPrIDRef="1">
        <hh:align horizontal="CENTER"/>
        <hh:breakSetting widowOrphan="1" keepWithNext="1" keepLines="1" pageBreakBefore="1"/>
        <hh:margin>
          <hc:intent value="-200" unit="HWPUNIT"/>
          <hc:left value="400" unit="HWPUNIT"/>
          <hc:right value="100" unit="HWPUNIT"/>
          <hc:prev value="240" unit="HWPUNIT"/>
          <hc:next value="120" unit="HWPUNIT"/>
        </hh:margin>
        <hh:lineSpacing type="FIXED" value="1400" unit="HWPUNIT"/>
        <hh:border borderFillIDRef="3"/>
      </hh:paraPr>
      <hh:paraPr id="2" tabPrIDRef="0">
        <hh:align horizontal="LEFT"/>
        <hh:heading type="NUMBER" idRef="1" level="0"/>
      </hh:paraPr>
      <hh:paraPr id="3" tabPrIDRef="0">
        <hh:align horizontal="LEFT"/>
        <hh:heading type="BULLET" idRef="1" level="0"/>
      </hh:paraPr>
    </hh:paraProperties>
    <hh:styles itemCnt="2">
      <hh:style id="0" type="PARA" name="바탕글" engName="Normal" paraPrIDRef="0" charPrIDRef="0" nextStyleIDRef="0"/>
      <hh:style id="1" type="PARA" name="강조" engName="Emphasis" paraPrIDRef="1" charPrIDRef="1" nextStyleIDRef="0"/>
    </hh:styles>
  </hh:refList>
</hh:head>"##;

#[test]
fn codec_metadata_and_hangul_latin_formatted_runs() {
    let codec = HwpxCodec;
    assert_eq!(codec.format(), FormatId::Hwpx);
    assert!(codec.is_lossy());

    let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"
        xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core">
  <hp:p paraPrIDRef="1" styleIDRef="1" pageBreak="1" columnBreak="1">
    <hp:run charPrIDRef="1">
      <hp:t> 안녕하세요 Hello <hp:nbSpace/><hp:fwSpace/><hp:tab/><hp:lineBreak/></hp:t>
    </hp:run>
  </hp:p>
</hs:sec>"#;

    let hwpx = make_hwpx(SAMPLE_HEADER, &[("Contents/section0.xml", sec0)], &[]);
    let res = codec
        .import(&hwpx, &ImportOptions::default())
        .expect("import hwpx");
    assert_eq!(res.format, FormatId::Hwpx);
    assert!(res.lossy_source);
    res.package.validate_invariants().expect("valid package");

    let doc_xml = part_xml(&res.package, "word/document.xml");
    assert_contains_all(
        &doc_xml,
        &[
            "안녕하세요 Hello ",
            "\u{00A0}",
            "\u{3000}",
            r#"xml:space="preserve""#,
            r#"w:eastAsia="맑은 고딕""#,
            r#"w:ascii="Calibri""#,
            r#"<w:sz w:val="28"/>"#,
            "<w:b/>",
            "<w:i/>",
            r#"<w:u w:val="single" w:color="1F4E79"/>"#,
            "<w:strike/>",
            r#"<w:vertAlign w:val="superscript"/>"#,
            r#"<w:color w:val="1F4E79"/>"#,
            r#"w:fill="FFFF00""#,
            "<w:pageBreakBefore/>",
            r#"<w:br w:type="column"/>"#,
            "<w:tab/>",
            "<w:br/>",
            "<w:keepNext/>",
            "<w:keepLines/>",
            "<w:widowControl/>",
        ],
    );

    let styles_xml = part_xml(&res.package, "word/styles.xml");
    assert_contains_all(
        &styles_xml,
        &[r#"w:styleId="Normal""#, r#"w:styleId="Emphasis""#],
    );
}

#[test]
fn imports_multisection_headers_footers_footnotes_lists_links_and_bookmarks() {
    let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"
        xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core">
  <hp:p paraPrIDRef="2" styleIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:secPr>
        <hp:pagePr width="59528" height="84188" landscape="NARROWLY" gutterType="LEFT_ONLY">
          <hp:margin left="7200" right="7200" top="7200" bottom="7200" header="3600" footer="3600" gutter="0"/>
        </hp:pagePr>
        <hp:colPr colCount="2" sameSz="1" sameGap="1800"/>
      </hp:secPr>
      <hp:ctrl>
        <hp:header id="1" applyPageType="BOTH">
          <hp:subList><hp:p><hp:run><hp:t>Odd Header</hp:t></hp:run></hp:p></hp:subList>
        </hp:header>
        <hp:header id="2" applyPageType="EVEN">
          <hp:subList><hp:p><hp:run><hp:t>Even Header</hp:t></hp:run></hp:p></hp:subList>
        </hp:header>
        <hp:footer id="1" applyPageType="BOTH">
          <hp:subList><hp:p><hp:run><hp:t>Main Footer</hp:t></hp:run></hp:p></hp:subList>
        </hp:footer>
      </hp:ctrl>
      <hp:t>가나다 항목</hp:t>
    </hp:run>
  </hp:p>
  <hp:p paraPrIDRef="3" styleIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:ctrl><hp:bookmark name="bm_start"/></hp:ctrl>
      <hp:t>Bullet item</hp:t>
      <hp:ctrl>
        <hp:footNote>
          <hp:subList><hp:p><hp:run><hp:t>각주 내용</hp:t></hp:run></hp:p></hp:subList>
        </hp:footNote>
        <hp:endNote>
          <hp:subList><hp:p><hp:run><hp:t>미주 내용</hp:t></hp:run></hp:p></hp:subList>
        </hp:endNote>
      </hp:ctrl>
    </hp:run>
  </hp:p>
</hs:sec>"#;

    let sec1 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
  <hp:p paraPrIDRef="0" styleIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:secPr>
        <hp:pagePr width="59528" height="84188" landscape="WIDELY" gutterType="LEFT_RIGHT">
          <hp:margin left="3600" right="3600" top="3600" bottom="3600" header="1800" footer="1800" gutter="0"/>
        </hp:pagePr>
      </hp:secPr>
      <hp:ctrl>
        <hp:fieldBegin id="1" type="HYPERLINK">
          <hp:parameters count="1">
            <hp:stringParam name="Path">https://example.com/docs</hp:stringParam>
          </hp:parameters>
        </hp:fieldBegin>
      </hp:ctrl>
    </hp:run>
    <hp:run charPrIDRef="0"><hp:t>Safe Link</hp:t></hp:run>
    <hp:run charPrIDRef="0"><hp:ctrl><hp:fieldEnd beginIDRef="1"/></hp:ctrl></hp:run>
    <hp:run charPrIDRef="0">
      <hp:ctrl>
        <hp:fieldBegin id="2" type="HYPERLINK">
          <hp:parameters count="1">
            <hp:stringParam name="Path">javascript:alert(1)</hp:stringParam>
          </hp:parameters>
        </hp:fieldBegin>
      </hp:ctrl>
    </hp:run>
    <hp:run charPrIDRef="0"><hp:t>Unsafe Link</hp:t></hp:run>
    <hp:run charPrIDRef="0"><hp:ctrl><hp:fieldEnd beginIDRef="2"/></hp:ctrl></hp:run>
  </hp:p>
</hs:sec>"#;

    let hpf = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<opf:package xmlns:opf="{HWPX_OPF_NS}">
  <opf:manifest>
    <opf:item id="header" href="Contents/header.xml" media-type="application/xml"/>
    <opf:item id="section0" href="Contents/section0.xml" media-type="application/xml"/>
    <opf:item id="section1" href="Contents/section1.xml" media-type="application/xml"/>
  </opf:manifest>
  <opf:spine>
    <opf:itemref idref="header"/>
    <opf:itemref idref="section0"/>
    <opf:itemref idref="section1"/>
  </opf:spine>
</opf:package>"#
    );

    let hwpx = make_hwpx(
        SAMPLE_HEADER,
        &[
            ("Contents/section0.xml", sec0),
            ("Contents/section1.xml", sec1),
        ],
        &[HwpxWriteEntry {
            path: "Contents/content.hpf",
            bytes: hpf.as_bytes(),
            media_type: "application/xml",
        }],
    );
    let res = import_hwpx_to_package(&hwpx, &ImportOptions::default()).expect("import hwpx");
    res.package.validate_invariants().expect("valid invariants");

    let doc_xml = part_xml(&res.package, "word/document.xml");
    assert_contains_all(
        &doc_xml,
        &[
            "<w:pPr><w:sectPr>",
            r#"w:orient="landscape""#,
            r#"<w:cols w:num="2" w:space="360" w:equalWidth="1"/>"#,
            r#"<w:headerReference w:type="default" r:id="#,
            r#"w:type="default""#,
            r#"w:type="even""#,
            r#"<w:footerReference w:type="default" r:id="#,
            r#"<w:bookmarkStart w:id="1" w:name="bm_start"/>"#,
            r#"<w:bookmarkEnd w:id="1"/>"#,
            r#"<w:footnoteReference w:id="1"/>"#,
            r#"<w:endnoteReference w:id="1"/>"#,
            "<w:hyperlink r:id=",
            "Safe Link",
            "Unsafe Link",
        ],
    );
    assert!(
        res.package
            .external_targets()
            .iter()
            .any(|t| t.raw_target == "https://example.com/docs")
    );
    assert!(
        !res.package
            .external_targets()
            .iter()
            .any(|t| t.raw_target.contains("javascript"))
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("hyperlink"))
    );

    let settings_xml = part_xml(&res.package, "word/settings.xml");
    assert!(settings_xml.contains("<w:mirrorMargins/>"));
    assert!(settings_xml.contains("<w:evenAndOddHeaders/>"));

    let num_xml = part_xml(&res.package, "word/numbering.xml");
    assert_contains_all(
        &num_xml,
        &[
            r#"<w:numFmt w:val="ganada"/>"#,
            r#"<w:numFmt w:val="chosung"/>"#,
            r#"<w:numFmt w:val="decimal"/>"#,
            r#"<w:numFmt w:val="upperRoman"/>"#,
            r#"<w:numFmt w:val="lowerRoman"/>"#,
            r#"<w:numFmt w:val="upperLetter"/>"#,
            r#"<w:numFmt w:val="lowerLetter"/>"#,
            r#"<w:numFmt w:val="bullet"/>"#,
        ],
    );

    let fn_xml = part_xml(&res.package, "word/footnotes.xml");
    assert!(fn_xml.contains("각주 내용"));
    let en_xml = part_xml(&res.package, "word/endnotes.xml");
    assert!(en_xml.contains("미주 내용"));

    let h1 = part_xml(&res.package, "word/header1.xml");
    assert!(h1.contains("Odd Header"));
    let h2 = part_xml(&res.package, "word/header2.xml");
    assert!(h2.contains("Even Header"));
    let f1 = part_xml(&res.package, "word/footer1.xml");
    assert!(f1.contains("Main Footer"));
}

#[test]
fn imports_merged_table_with_gridspan_vmerge_borders_and_shading() {
    let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
  <hp:p paraPrIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:tbl rowCnt="2" colCnt="3" borderFillIDRef="3">
        <hp:tr>
          <hp:tc borderFillIDRef="3">
            <hp:cellAddr colAddr="0" rowAddr="0"/>
            <hp:cellSpan colSpan="1" rowSpan="2"/>
            <hp:cellSz width="10000" height="4000"/>
            <hp:cellMargin left="500" right="500" top="250" bottom="250"/>
            <hp:subList><hp:p><hp:run><hp:t>VSpan</hp:t></hp:run></hp:p></hp:subList>
          </hp:tc>
          <hp:tc borderFillIDRef="3">
            <hp:cellAddr colAddr="1" rowAddr="0"/>
            <hp:cellSpan colSpan="2" rowSpan="1"/>
            <hp:cellSz width="20000" height="2000"/>
            <hp:subList><hp:p><hp:run><hp:t>HSpan</hp:t></hp:run></hp:p></hp:subList>
          </hp:tc>
        </hp:tr>
        <hp:tr>
          <hp:tc borderFillIDRef="1">
            <hp:cellAddr colAddr="1" rowAddr="1"/>
            <hp:cellSpan colSpan="1" rowSpan="1"/>
            <hp:cellSz width="10000" height="2000"/>
            <hp:subList><hp:p><hp:run><hp:t>R1C1</hp:t></hp:run></hp:p></hp:subList>
          </hp:tc>
          <hp:tc borderFillIDRef="1">
            <hp:cellAddr colAddr="2" rowAddr="1"/>
            <hp:cellSpan colSpan="1" rowSpan="1"/>
            <hp:cellSz width="10000" height="2000"/>
            <hp:subList><hp:p><hp:run><hp:t>R1C2</hp:t></hp:run></hp:p></hp:subList>
          </hp:tc>
        </hp:tr>
      </hp:tbl>
    </hp:run>
  </hp:p>
</hs:sec>"#;

    let hwpx = make_hwpx(SAMPLE_HEADER, &[("Contents/section0.xml", sec0)], &[]);
    let res = import_hwpx_to_package(&hwpx, &ImportOptions::default()).expect("import table");
    res.package.validate_invariants().expect("valid package");

    let doc_xml = part_xml(&res.package, "word/document.xml");
    assert!(doc_xml.contains("<w:tblGrid>"));
    assert_eq!(doc_xml.matches("<w:gridCol ").count(), 3);
    assert!(doc_xml.contains(r#"<w:gridSpan w:val="2"/>"#));
    assert!(doc_xml.contains(r#"<w:vMerge w:val="restart"/>"#));
    assert!(doc_xml.contains("<w:vMerge/>"));
    assert!(doc_xml.contains("<w:tcBorders>"));
    assert!(doc_xml.contains(r#"w:fill="EEF3F9""#));
    assert!(doc_xml.contains("<w:tcMar>"));
    assert!(doc_xml.contains("VSpan"));
    assert!(doc_xml.contains("HSpan"));
    assert!(doc_xml.contains("R1C1"));
    assert!(doc_xml.contains("R1C2"));
}

#[test]
fn imports_embedded_png_image_and_warns_on_unsupported_elements() {
    let png = tiny_png_bytes();
    let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"
        xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core">
  <hp:p paraPrIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:pic>
        <hp:curSz width="7200" height="3600"/>
        <hc:img binaryItemIDRef="image1"/>
      </hp:pic>
      <hp:equation><hp:script>a + b = c</hp:script></hp:equation>
      <hp:rect/>
      <hp:ole/>
      <hp:memo/>
      <hp:btn/>
    </hp:run>
  </hp:p>
</hs:sec>"#;

    let hpf = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<opf:package xmlns:opf="{HWPX_OPF_NS}">
  <opf:manifest>
    <opf:item id="header" href="Contents/header.xml" media-type="application/xml"/>
    <opf:item id="section0" href="Contents/section0.xml" media-type="application/xml"/>
    <opf:item id="image1" href="BinData/image1.png" media-type="image/png"/>
  </opf:manifest>
  <opf:spine>
    <opf:itemref idref="header"/>
    <opf:itemref idref="section0"/>
  </opf:spine>
</opf:package>"#
    );

    let hwpx = make_hwpx(
        SAMPLE_HEADER,
        &[("Contents/section0.xml", sec0)],
        &[
            HwpxWriteEntry {
                path: "Contents/content.hpf",
                bytes: hpf.as_bytes(),
                media_type: "application/xml",
            },
            HwpxWriteEntry {
                path: "BinData/image1.png",
                bytes: &png,
                media_type: "image/png",
            },
        ],
    );

    let res = import_hwpx_to_package(&hwpx, &ImportOptions::default()).expect("import image");
    res.package.validate_invariants().expect("valid invariants");

    let doc_xml = part_xml(&res.package, "word/document.xml");
    assert!(doc_xml.contains("<w:drawing>"));
    assert!(doc_xml.contains("<wp:inline"));
    assert!(doc_xml.contains(r#"cx="914400" cy="457200""#));
    assert!(
        res.package
            .raw_parts()
            .contains_key(&PartId::new("word/media/img_1.png").expect("media part"))
    );

    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("equation"))
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("rect"))
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("ole"))
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("memo"))
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("btn"))
    );
}

#[test]
fn enforces_table_nesting_image_limits_and_cancellation() {
    assert!(matches!(
        import_hwpx_to_package(&[], &ImportOptions::default()),
        Err(IoError::InvalidInput(_))
    ));

    let cancel = CancellationToken::new();
    cancel.cancel();
    let minimal = make_hwpx(
        SAMPLE_HEADER,
        &[(
            "Contents/section0.xml",
            r#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"><hp:p xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"/></hs:sec>"#,
        )],
        &[],
    );
    let cancel_opts = ImportOptions {
        cancel,
        ..ImportOptions::default()
    };
    assert!(matches!(
        import_hwpx_to_package(&minimal, &cancel_opts),
        Err(IoError::Cancelled)
    ));

    // Too many table columns
    let over_cols = format!(
        r#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"><hp:p><hp:run><hp:tbl rowCnt="1" colCnt="{}"/></hp:run></hp:p></hs:sec>"#,
        MAX_HWPX_TABLE_COLS + 1
    );
    let over_cols_zip = make_hwpx(SAMPLE_HEADER, &[("Contents/section0.xml", &over_cols)], &[]);
    assert!(matches!(
        import_hwpx_to_package(&over_cols_zip, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    // Too many table rows
    let over_rows = format!(
        r#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"><hp:p><hp:run><hp:tbl rowCnt="{}" colCnt="1"/></hp:run></hp:p></hs:sec>"#,
        MAX_HWPX_TABLE_ROWS + 1
    );
    let over_rows_zip = make_hwpx(SAMPLE_HEADER, &[("Contents/section0.xml", &over_rows)], &[]);
    assert!(matches!(
        import_hwpx_to_package(&over_rows_zip, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    // Excessive table nesting depth
    let mut nested = String::from(
        r#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">"#,
    );
    for _ in 0..=MAX_HWPX_NESTING_DEPTH {
        nested
            .push_str("<hp:p><hp:run><hp:tbl rowCnt=\"1\" colCnt=\"1\"><hp:tr><hp:tc><hp:subList>");
    }
    nested.push_str("<hp:p><hp:run><hp:t>deep</hp:t></hp:run></hp:p>");
    for _ in 0..=MAX_HWPX_NESTING_DEPTH {
        nested.push_str("</hp:subList></hp:tc></hp:tr></hp:tbl></hp:run></hp:p>");
    }
    nested.push_str("</hs:sec>");
    let nested_zip = make_hwpx(SAMPLE_HEADER, &[("Contents/section0.xml", &nested)], &[]);
    assert!(matches!(
        import_hwpx_to_package(&nested_zip, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    // Excessive image count
    let png = tiny_png_bytes();
    let mut many_pics = String::from(
        r#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph" xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core"><hp:p><hp:run>"#,
    );
    for _ in 0..=MAX_HWPX_IMAGES {
        let _ = write!(
            many_pics,
            r#"<hp:pic><hp:curSz width="1000" height="1000"/><hc:img binaryItemIDRef="image1"/></hp:pic>"#
        );
    }
    many_pics.push_str("</hp:run></hp:p></hs:sec>");
    let many_pics_zip = make_hwpx(
        SAMPLE_HEADER,
        &[("Contents/section0.xml", &many_pics)],
        &[HwpxWriteEntry {
            path: "BinData/image1.png",
            bytes: &png,
            media_type: "image/png",
        }],
    );
    assert!(matches!(
        import_hwpx_to_package(&many_pics_zip, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));
}

#[test]
fn handles_bindata_fallback_image_in_header_and_unsupported_media_ext() {
    let png = tiny_png_bytes();
    let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"
        xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core">
  <hp:p paraPrIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:ctrl>
        <hp:header id="1" applyPageType="FIRST">
          <hp:subList>
            <hp:p><hp:run><hp:pic><hc:img binaryItemIDRef="logo"/></hp:pic></hp:run></hp:p>
          </hp:subList>
        </hp:header>
      </hp:ctrl>
      <hp:pic><hc:img binaryItemIDRef="vec"/></hp:pic>
      <hp:pic><hc:img binaryItemIDRef="missing_img"/></hp:pic>
    </hp:run>
  </hp:p>
</hs:sec>"#;

    let hwpx = make_hwpx(
        SAMPLE_HEADER,
        &[("Contents/section0.xml", sec0)],
        &[
            HwpxWriteEntry {
                path: "BinData/logo.png",
                bytes: &png,
                media_type: "image/png",
            },
            HwpxWriteEntry {
                path: "BinData/vec.wmf",
                bytes: b"wmf-bytes",
                media_type: "image/wmf",
            },
        ],
    );

    let res = import_hwpx_to_package(&hwpx, &ImportOptions::default()).expect("import");
    res.package.validate_invariants().expect("valid invariants");
    let doc_xml = part_xml(&res.package, "word/document.xml");
    assert!(doc_xml.contains("<w:titlePg/>"));
    assert!(doc_xml.contains(r#"<w:headerReference w:type="first" r:id="rId1"/>"#));
    let hdr1 = part_xml(&res.package, "word/header1.xml");
    assert!(hdr1.contains("<w:drawing>"));
    assert!(
        res.package
            .part(&PartId::new("word/_rels/header1.xml.rels").expect("rels id"))
            .is_some()
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("vec.wmf"))
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::UnreadablePart
                && w.message.contains("missing_img"))
    );
}

#[test]
fn style_zero_char_type_still_emits_normal_and_skips_paragraph_pstyle() {
    let header = r##"<?xml version="1.0" encoding="UTF-8"?>
<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head" version="1.4" secCnt="1">
  <hh:refList>
    <hh:fontfaces itemCnt="1">
      <hh:fontface lang="HANGUL" fontCnt="1"><hh:font id="0" face="함초롬바탕" type="TTF" isEmbedded="0"/></hh:fontface>
    </hh:fontfaces>
    <hh:borderFills itemCnt="1">
      <hh:borderFill id="1"/>
    </hh:borderFills>
    <hh:charProperties itemCnt="1">
      <hh:charPr id="0" height="1000" textColor="#000000" shadeColor="none"><hh:fontRef hangul="0"/></hh:charPr>
    </hh:charProperties>
    <hh:paraProperties itemCnt="1">
      <hh:paraPr id="0" align="JUSTIFY"/>
    </hh:paraProperties>
    <hh:styles itemCnt="2">
      <hh:style id="0" type="CHAR" name="강조" engName="Normal" paraPrIDRef="0" charPrIDRef="0" nextStyleIDRef="0"/>
      <hh:style id="1" type="PARA" name="본문" engName="Body" paraPrIDRef="0" charPrIDRef="0" nextStyleIDRef="1"/>
    </hh:styles>
  </hh:refList>
</hh:head>"##;

    let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
  <hp:p paraPrIDRef="0" styleIDRef="0"><hp:run charPrIDRef="0"><hp:t>CharStyledPara</hp:t></hp:run></hp:p>
  <hp:p paraPrIDRef="0" styleIDRef="1"><hp:run charPrIDRef="0"><hp:t>ParaStyledPara</hp:t></hp:run></hp:p>
</hs:sec>"#;

    let hwpx = make_hwpx(header, &[("Contents/section0.xml", sec0)], &[]);
    let res = import_hwpx_to_package(&hwpx, &ImportOptions::default()).expect("import");
    res.package.validate_invariants().expect("valid invariants");

    let styles_xml = part_xml(&res.package, "word/styles.xml");
    assert!(
            styles_xml.contains(
                r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#
            ),
            "expected synthetic default Normal paragraph style in {styles_xml}"
        );
    assert!(
        styles_xml.contains(r#"<w:style w:type="character" w:styleId="Normal_1">"#),
        "expected character style 0 mapped without colliding with Normal in {styles_xml}"
    );

    let doc_xml = part_xml(&res.package, "word/document.xml");
    assert!(
        !doc_xml.contains(r#"<w:pStyle w:val="Normal_1"/>"#),
        "paragraph must not emit pStyle pointing to character style: {doc_xml}"
    );
    assert!(
        doc_xml.contains(r#"<w:pStyle w:val="Body"/>"#),
        "paragraph style 1 should still emit pStyle Body: {doc_xml}"
    );
}

#[test]
fn extracts_rect_draw_text_and_warns_on_script_spine_items() {
    let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
  <hp:p paraPrIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:rect id="1"><hp:drawText><hp:subList><hp:p paraPrIDRef="0"><hp:run charPrIDRef="0"><hp:t>Ⅰ. 평가개요</hp:t></hp:run></hp:p></hp:subList></hp:drawText></hp:rect>
    </hp:run>
  </hp:p>
  <hp:p paraPrIDRef="0"><hp:run charPrIDRef="0"><hp:t>본문 문단</hp:t></hp:run></hp:p>
</hs:sec>"#;

    let hpf = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<opf:package xmlns:opf="{HWPX_OPF_NS}">
  <opf:manifest>
    <opf:item id="header" href="Contents/header.xml" media-type="application/xml"/>
    <opf:item id="section0" href="Contents/section0.xml" media-type="application/xml"/>
    <opf:item id="headersc" href="Scripts/headerScripts.js" media-type="application/x-javascript ;charset=utf-16"/>
  </opf:manifest>
  <opf:spine>
    <opf:itemref idref="header"/>
    <opf:itemref idref="section0" linear="yes"/>
    <opf:itemref idref="headersc"/>
  </opf:spine>
</opf:package>"#
    );

    let hwpx = make_hwpx(
        SAMPLE_HEADER,
        &[("Contents/section0.xml", sec0)],
        &[
            HwpxWriteEntry {
                path: "Scripts/headerScripts.js",
                bytes: b"var x = 1;",
                media_type: "application/x-javascript ;charset=utf-16",
            },
            HwpxWriteEntry {
                path: "Contents/content.hpf",
                bytes: hpf.as_bytes(),
                media_type: "application/xml",
            },
        ],
    );

    let res = import_hwpx_to_package(&hwpx, &ImportOptions::default()).expect("import hwpx");
    res.package.validate_invariants().expect("valid invariants");

    let doc_xml = part_xml(&res.package, "word/document.xml");
    assert!(
        doc_xml.contains("Ⅰ. 평가개요"),
        "expected shape drawText extracted: {doc_xml}"
    );
    assert!(doc_xml.contains("본문 문단"));
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("rect"))
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("headerScripts.js"))
    );
}
