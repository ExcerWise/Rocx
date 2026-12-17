use std::fmt::Write as _;

use rocx_contracts::ResourceLimits;

use super::{
    HwpxBorderFill, HwpxBorderSide, HwpxBullet, HwpxCharPr, HwpxFontFace, HwpxHeaderBuilder,
    HwpxNumbering, HwpxNumberingLevel, HwpxParaPr, HwpxStyle, HwpxTabItem, HwpxTabPr,
    parse_hwpx_header,
};
use crate::limits::MAX_HWPX_STYLES;
use crate::{CancellationToken, IoError};

const REALISTIC_KOREAN_HEADER_XML: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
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
    <hh:borderFills itemCnt="2">
      <hh:borderFill id="1">
        <hh:leftBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:rightBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:topBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:bottomBorder type="NONE" width="0.1 mm" color="none"/>
      </hh:borderFill>
      <hh:borderFill id="2">
        <hh:leftBorder type="SOLID" width="0.12 mm" color="#1f4e79"/>
        <hh:rightBorder type="SOLID" width="0.12 mm" color="#1f4e79"/>
        <hh:topBorder type="DOUBLE_SLIM" width="0.4 mm" color="#000000"/>
        <hh:bottomBorder type="NONE" width="0.1 mm" color="none"/>
        <hc:fillBrush>
          <hc:winBrush faceColor="#eef3f9" hatchColor="#999999" alpha="0"/>
        </hc:fillBrush>
      </hh:borderFill>
    </hh:borderFills>
    <hh:charProperties itemCnt="2">
      <hh:charPr id="0" height="1000" textColor="#000000" shadeColor="none">
        <hh:fontRef hangul="0" latin="0"/>
        <hh:ratio hangul="100"/>
        <hh:spacing hangul="0"/>
      </hh:charPr>
      <hh:charPr id="1" height="1200" textColor="#1f4e79" shadeColor="#ffff00">
        <hh:fontRef hangul="1" latin="0"/>
        <hh:ratio hangul="95"/>
        <hh:spacing hangul="-5"/>
        <hh:bold/>
        <hh:italic/>
        <hh:underline type="BOTTOM" shape="SOLID" color="#1f4e79"/>
        <hh:strikeout shape="SOLID" color="#ff0000"/>
        <hh:supscript/>
      </hh:charPr>
    </hh:charProperties>
    <hh:tabProperties itemCnt="1">
      <hh:tabPr id="1" autoTabLeft="1" autoTabRight="0">
        <hh:tabItem pos="4000" type="RIGHT" leader="DOT"/>
      </hh:tabPr>
    </hh:tabProperties>
    <hh:numberings itemCnt="1">
      <hh:numbering id="1" start="1">
        <hh:paraHead start="1" level="1" align="LEFT" numFormat="DIGIT">^1.</hh:paraHead>
        <hh:paraHead start="1" level="2" align="LEFT" numFormat="HANGUL_SYLLABLE">^2)</hh:paraHead>
      </hh:numbering>
    </hh:numberings>
    <hh:bullets itemCnt="1">
      <hh:bullet id="1" char="●">
        <hh:paraHead level="0">●</hh:paraHead>
      </hh:bullet>
    </hh:bullets>
    <hh:paraProperties itemCnt="3">
      <hh:paraPr id="0" tabPrIDRef="0">
        <hh:align horizontal="JUSTIFY"/>
        <hh:heading type="NONE" idRef="0" level="0"/>
        <hh:breakSetting widowOrphan="1" keepWithNext="0" keepLines="0" pageBreakBefore="0"/>
        <hp:switch>
          <hp:case hp:required-namespace="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar">
            <hh:margin>
              <hc:intent value="2" unit="CHAR"/>
              <hc:left value="4" unit="CHAR"/>
              <hc:right value="0" unit="CHAR"/>
              <hc:prev value="1" unit="CHAR"/>
              <hc:next value="1" unit="CHAR"/>
            </hh:margin>
            <hh:lineSpacing type="PERCENT" value="130" unit="CHAR"/>
          </hp:case>
          <hp:default>
            <hh:margin>
              <hc:intent value="-200" unit="HWPUNIT"/>
              <hc:left value="400" unit="HWPUNIT"/>
              <hc:right value="100" unit="HWPUNIT"/>
              <hc:prev value="240" unit="HWPUNIT"/>
              <hc:next value="120" unit="HWPUNIT"/>
            </hh:margin>
            <hh:lineSpacing type="PERCENT" value="160" unit="HWPUNIT"/>
          </hp:default>
        </hp:switch>
        <hh:border borderFillIDRef="2"/>
      </hh:paraPr>
      <hh:paraPr id="1" tabPrIDRef="1">
        <hh:align horizontal="CENTER"/>
        <hh:heading type="OUTLINE" idRef="1" level="1"/>
        <hh:breakSetting widowOrphan="0" keepWithNext="1" keepLines="1" pageBreakBefore="1"/>
        <hh:margin>
          <hc:indent value="300" unit="HWPUNIT"/>
          <hc:left value="0" unit="HWPUNIT"/>
          <hc:right value="0" unit="HWPUNIT"/>
          <hc:prev value="600" unit="HWPUNIT"/>
          <hc:next value="300" unit="HWPUNIT"/>
        </hh:margin>
        <hh:lineSpacing type="FIXED" value="1400" unit="HWPUNIT"/>
        <hh:border borderFillIDRef="1"/>
      </hh:paraPr>
      <hh:paraPr id="2" tabPrIDRef="0">
        <hh:align horizontal="LEFT"/>
        <hp:switch>
          <hp:case hp:required-namespace="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar">
            <hh:margin>
              <hc:intent value="150" unit="HWPUNIT"/>
              <hc:left value="250" unit="HWPUNIT"/>
            </hh:margin>
            <hh:lineSpacing type="AT_LEAST" value="1100" unit="HWPUNIT"/>
          </hp:case>
        </hp:switch>
      </hh:paraPr>
    </hh:paraProperties>
    <hh:styles itemCnt="2">
      <hh:style id="0" type="PARA" name="바탕글" engName="Normal" paraPrIDRef="0" charPrIDRef="0" nextStyleIDRef="0"/>
      <hh:style id="1" type="PARA" name="제목 1" engName="Heading 1" paraPrIDRef="1" charPrIDRef="1" nextStyleIDRef="0"/>
    </hh:styles>
  </hh:refList>
</hh:head>"##;

#[test]
fn parse_realistic_korean_header_fonts_borders_and_chars() {
    let header = parse_hwpx_header(
        REALISTIC_KOREAN_HEADER_XML.as_bytes(),
        &ResourceLimits::DEFAULT,
        &CancellationToken::new(),
    )
    .expect("parse header");

    assert_eq!(header.font_name("HANGUL", 0), Some("함초롬돋움"));
    assert_eq!(header.font_name("hangul", 1), Some("맑은 고딕"));
    assert_eq!(header.font_name("LATIN", 0), Some("Calibri"));
    assert_eq!(header.font_name("HANGUL", 99), None);

    let bf2 = header.border_fill(2).expect("borderFill 2");
    assert_eq!(bf2.left.line_type, "SOLID");
    assert_eq!(bf2.left.width_mm, "0.12 mm");
    assert_eq!(bf2.left.color.as_deref(), Some("1F4E79"));
    assert_eq!(bf2.top.line_type, "DOUBLE_SLIM");
    assert_eq!(bf2.bottom.color, None);
    assert_eq!(bf2.bg_color.as_deref(), Some("EEF3F9"));

    let cp1 = header.char_pr(1).expect("charPr 1");
    assert_eq!(
        (
            cp1.height_hu,
            cp1.text_color.as_deref(),
            cp1.shade_color.as_deref(),
            cp1.bold,
            cp1.italic,
            cp1.superscript,
            cp1.subscript
        ),
        (
            1200,
            Some("1F4E79"),
            Some("FFFF00"),
            true,
            true,
            true,
            false
        )
    );
    assert_eq!(
        (
            cp1.underline_type.as_str(),
            cp1.underline_color.as_deref(),
            cp1.strikeout_shape.as_str(),
            cp1.strikeout_color.as_deref(),
            cp1.font_ref_hangul,
            cp1.font_ref_latin,
            cp1.spacing_hangul,
            cp1.ratio_hangul
        ),
        (
            "BOTTOM",
            Some("1F4E79"),
            "SOLID",
            Some("FF0000"),
            1,
            0,
            -5,
            95
        )
    );
}

#[test]
fn parse_realistic_korean_header_tabs_lists_paras_and_styles() {
    let header = parse_hwpx_header(
        REALISTIC_KOREAN_HEADER_XML.as_bytes(),
        &ResourceLimits::DEFAULT,
        &CancellationToken::new(),
    )
    .expect("parse header");

    let tp1 = header.tab_pr(1).expect("tabPr 1");
    assert_eq!(
        (tp1.auto_tab_left, tp1.auto_tab_right, tp1.items.len()),
        (true, false, 1)
    );
    assert_eq!(
        (
            tp1.items[0].pos_hu,
            tp1.items[0].align.as_str(),
            tp1.items[0].leader.as_str()
        ),
        (4000, "RIGHT", "DOT")
    );

    let num1 = header.numbering(1).expect("numbering 1");
    assert_eq!(num1.levels.len(), 2);
    assert_eq!(num1.levels[0].text, "^1.");
    assert_eq!(num1.levels[1].num_format, "HANGUL_SYLLABLE");

    let bul1 = header.bullet(1).expect("bullet 1");
    assert_eq!(
        (bul1.char_text.as_str(), bul1.level_text.as_str()),
        ("●", "●")
    );

    // paraPr 0 prefers <hp:default> over <hp:case>
    let pp0 = header.para_pr(0).expect("paraPr 0");
    assert_eq!(
        (
            pp0.align.as_str(),
            pp0.indent_hu,
            pp0.left_margin_hu,
            pp0.right_margin_hu,
            pp0.prev_spacing_hu,
            pp0.next_spacing_hu,
            pp0.line_spacing_type.as_str(),
            pp0.line_spacing_value,
            pp0.border_fill_id_ref,
            pp0.widow_orphan
        ),
        ("JUSTIFY", -200, 400, 100, 240, 120, "PERCENT", 160, 2, true)
    );

    // paraPr 1 reads direct <hh:margin> and <hh:lineSpacing>
    let pp1 = header.para_pr(1).expect("paraPr 1");
    assert_eq!(
        (
            pp1.align.as_str(),
            pp1.indent_hu,
            pp1.prev_spacing_hu,
            pp1.next_spacing_hu,
            pp1.line_spacing_type.as_str(),
            pp1.line_spacing_value,
            pp1.heading_type.as_str(),
            pp1.heading_id_ref,
            pp1.heading_level,
            pp1.keep_with_next,
            pp1.keep_lines,
            pp1.page_break_before
        ),
        (
            "CENTER", 300, 600, 300, "FIXED", 1400, "OUTLINE", 1, 1, true, true, true
        )
    );

    // paraPr 2 falls back to <hp:case> when <hp:default> is absent
    let pp2 = header.para_pr(2).expect("paraPr 2");
    assert_eq!(
        (
            pp2.indent_hu,
            pp2.left_margin_hu,
            pp2.line_spacing_type.as_str(),
            pp2.line_spacing_value
        ),
        (150, 250, "AT_LEAST", 1100)
    );

    let st1 = header.style(1).expect("style 1");
    assert_eq!(
        (
            st1.name.as_str(),
            st1.eng_name.as_str(),
            st1.para_pr_id_ref,
            st1.char_pr_id_ref
        ),
        ("제목 1", "Heading 1", 1, 1)
    );
}

#[test]
fn builder_seeds_required_defaults() {
    let builder = HwpxHeaderBuilder::default();
    let h = builder.header();
    assert_eq!(h.font_name("HANGUL", 0), Some("Malgun Gothic"));
    assert_eq!(h.font_name("LATIN", 0), Some("Calibri"));
    for lang in ["HANJA", "JAPANESE", "OTHER", "SYMBOL", "USER"] {
        assert!(h.font_name(lang, 0).is_some(), "missing default {lang}");
    }
    assert!(h.border_fill(1).is_some());
    assert!(h.border_fill(2).is_some());
    assert!(h.tab_pr(0).is_some());

    let cp0 = h.char_pr(0).expect("default charPr 0");
    assert_eq!(
        (
            cp0.height_hu,
            cp0.text_color.as_deref(),
            cp0.font_ref_hangul
        ),
        (1000, Some("000000"), 0)
    );

    let pp0 = h.para_pr(0).expect("default paraPr 0");
    assert_eq!(
        (
            pp0.align.as_str(),
            pp0.line_spacing_type.as_str(),
            pp0.line_spacing_value,
            pp0.border_fill_id_ref,
            pp0.tab_pr_id_ref
        ),
        ("JUSTIFY", "PERCENT", 160, 2, 0)
    );

    let st0 = h.style(0).expect("default style 0");
    assert_eq!(
        (
            st0.style_type.as_str(),
            st0.name.as_str(),
            st0.eng_name.as_str()
        ),
        ("PARA", "바탕글", "Normal")
    );
}

#[test]
fn builder_deduplicates_and_round_trips_all_tables() {
    let mut builder = HwpxHeaderBuilder::new();

    assert_eq!(
        builder
            .intern_font("HANGUL", "Malgun Gothic")
            .expect("dup font"),
        0
    );
    let f1 = builder
        .intern_font("HANGUL", "Nanum & \"Gothic\" <Pro>")
        .expect("new font");
    assert_eq!(f1, 1);
    assert_eq!(
        builder
            .intern_font("hangul", "Nanum & \"Gothic\" <Pro>")
            .expect("dup font 1"),
        1
    );

    let bf_new = HwpxBorderFill {
        id: 99,
        left: HwpxBorderSide {
            line_type: "SOLID".to_owned(),
            width_mm: "0.2 mm".to_owned(),
            color: Some("#abcdef".to_owned()),
        },
        bg_color: Some("112233".to_owned()),
        ..HwpxBorderFill::default()
    };
    let bf_id = builder
        .intern_border_fill(bf_new.clone())
        .expect("intern borderFill");
    let mut bf_dup = bf_new;
    bf_dup.id = 0;
    bf_dup.left.color = Some("ABCDEF".to_owned());
    assert_eq!(
        (
            bf_id,
            builder.intern_border_fill(bf_dup).expect("dup borderFill")
        ),
        (3, 3)
    );

    let cp_new = HwpxCharPr {
        height_hu: 1400,
        text_color: Some("#334455".to_owned()),
        bold: true,
        underline_type: "BOTTOM".to_owned(),
        underline_color: Some("334455".to_owned()),
        subscript: true,
        font_ref_hangul: f1,
        spacing_hangul: -3,
        ratio_hangul: 98,
        ..HwpxCharPr::default()
    };
    let cp_id = builder
        .intern_char_pr(cp_new.clone())
        .expect("intern charPr");
    assert_eq!(
        (cp_id, builder.intern_char_pr(cp_new).expect("dup charPr")),
        (1, 1)
    );

    let tp_new = HwpxTabPr {
        id: 0,
        auto_tab_left: true,
        auto_tab_right: false,
        items: vec![HwpxTabItem {
            pos_hu: 8000,
            align: "CENTER".to_owned(),
            leader: "DASH".to_owned(),
        }],
    };
    let tp_id = builder.intern_tab_pr(tp_new.clone()).expect("intern tabPr");
    assert_eq!(
        (tp_id, builder.intern_tab_pr(tp_new).expect("dup tabPr")),
        (1, 1)
    );

    let num_new = HwpxNumbering {
        id: 0,
        start: 1,
        levels: vec![HwpxNumberingLevel {
            level: 1,
            start: 1,
            num_format: "DIGIT".to_owned(),
            text: "^1 & <step>".to_owned(),
            align: "LEFT".to_owned(),
        }],
    };
    let num_id = builder
        .intern_numbering(num_new.clone())
        .expect("intern numbering");
    assert_eq!(
        (
            num_id,
            builder.intern_numbering(num_new).expect("dup numbering")
        ),
        (1, 1)
    );

    let bul_new = HwpxBullet {
        id: 0,
        char_text: "◆".to_owned(),
        level_text: "◆".to_owned(),
    };
    let bul_id = builder
        .intern_bullet(bul_new.clone())
        .expect("intern bullet");
    assert_eq!(
        (bul_id, builder.intern_bullet(bul_new).expect("dup bullet")),
        (1, 1)
    );

    let pp_new = HwpxParaPr {
        align: "RIGHT".to_owned(),
        left_margin_hu: 500,
        right_margin_hu: 250,
        indent_hu: -150,
        prev_spacing_hu: 100,
        next_spacing_hu: 200,
        line_spacing_type: "FIXED".to_owned(),
        line_spacing_value: 1500,
        border_fill_id_ref: bf_id,
        tab_pr_id_ref: tp_id,
        heading_type: "NUMBER".to_owned(),
        heading_id_ref: num_id,
        heading_level: 0,
        keep_with_next: true,
        keep_lines: false,
        page_break_before: true,
        widow_orphan: true,
        ..HwpxParaPr::default()
    };
    let pp_id = builder
        .intern_para_pr(pp_new.clone())
        .expect("intern paraPr");
    assert_eq!(
        (pp_id, builder.intern_para_pr(pp_new).expect("dup paraPr")),
        (1, 1)
    );

    let st_new = HwpxStyle {
        id: 0,
        style_type: "PARA".to_owned(),
        name: "강조 \"제목\"".to_owned(),
        eng_name: "Strong <Title>".to_owned(),
        para_pr_id_ref: pp_id,
        char_pr_id_ref: cp_id,
        next_style_id_ref: 0,
    };
    let st_id = builder.intern_style(st_new.clone()).expect("intern style");
    assert_eq!(
        (st_id, builder.intern_style(st_new).expect("dup style")),
        (1, 1)
    );

    let xml_a = builder.to_xml().expect("to_xml");
    let xml_b = builder.to_xml().expect("to_xml deterministic");
    assert_eq!(xml_a, xml_b);
    assert!(xml_a.contains(r#"secCnt="1""#));
    let xml_two = builder
        .to_xml_with_section_count(2)
        .expect("to_xml_with_section_count(2)");
    assert!(xml_two.contains(r#"secCnt="2""#));
    let xml_zero = builder
        .to_xml_with_section_count(0)
        .expect("to_xml_with_section_count(0)");
    assert!(xml_zero.contains(r#"secCnt="1""#));

    let reparsed = parse_hwpx_header(
        xml_a.as_bytes(),
        &ResourceLimits::DEFAULT,
        &CancellationToken::new(),
    )
    .expect("reparse generated header");
    assert_eq!(reparsed, builder.into_header());
}

#[test]
fn enforces_max_hwpx_styles_limit_on_parse_and_build() {
    let mut builder = HwpxHeaderBuilder::new();
    for i in 1..=(MAX_HWPX_STYLES + 5) {
        let res = builder.intern_char_pr(HwpxCharPr {
            height_hu: 1000 + i64::try_from(i).expect("fits i64"),
            ..HwpxCharPr::default()
        });
        if res.is_err() {
            assert!(matches!(res, Err(IoError::LimitExceeded(_))));
            break;
        }
        assert!(i < MAX_HWPX_STYLES);
    }
    // Further distinct font intern must also fail once MAX_HWPX_STYLES is reached.
    let font_err = builder
        .intern_font("HANGUL", "OverflowFont")
        .expect_err("font intern must fail at MAX_HWPX_STYLES");
    assert!(matches!(font_err, IoError::LimitExceeded(_)));

    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head">
  <hh:refList>
    <hh:charProperties>"#,
    );
    for i in 0..=MAX_HWPX_STYLES {
        let _ = write!(xml, "<hh:charPr id=\"{i}\" height=\"1000\"/>");
    }
    xml.push_str("</hh:charProperties></hh:refList></hh:head>");

    let err = parse_hwpx_header(
        xml.as_bytes(),
        &ResourceLimits::DEFAULT,
        &CancellationToken::new(),
    )
    .expect_err("must reject exceeding MAX_HWPX_STYLES");
    assert!(matches!(err, IoError::LimitExceeded(_)));
}

#[test]
fn rejects_cancelled_non_head_malformed_numbers_and_invalid_font_args() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err =
        parse_hwpx_header(b"<hh:head/>", &ResourceLimits::DEFAULT, &cancel).expect_err("cancelled");
    assert!(matches!(err, IoError::Cancelled));

    let active = CancellationToken::new();
    let empty = parse_hwpx_header(
        br#"<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head"/>"#,
        &ResourceLimits::DEFAULT,
        &active,
    )
    .expect("empty head without refList");
    assert!(empty.char_props.is_empty());

    let bad_root = parse_hwpx_header(
        br#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"/>"#,
        &ResourceLimits::DEFAULT,
        &active,
    )
    .expect_err("wrong root");
    assert!(matches!(bad_root, IoError::Hwpx(_)));

    let bad_xml = parse_hwpx_header(b"<hs:sec/>", &ResourceLimits::DEFAULT, &active)
        .expect_err("unbound XML prefix");
    assert!(matches!(bad_xml, IoError::Store(_)));

    let bad_num = parse_hwpx_header(
            br#"<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head"><hh:refList><hh:charProperties><hh:charPr id="abc" height="1000"/></hh:charProperties></hh:refList></hh:head>"#,
            &ResourceLimits::DEFAULT,
            &active,
        )
        .expect_err("bad integer");
    assert!(matches!(bad_num, IoError::Hwpx(_)));

    let missing_id = parse_hwpx_header(
            br#"<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head"><hh:refList><hh:styles><hh:style name="Normal"/></hh:styles></hh:refList></hh:head>"#,
            &ResourceLimits::DEFAULT,
            &active,
        )
        .expect_err("missing id");
    assert!(matches!(missing_id, IoError::Hwpx(_)));

    let mut builder = HwpxHeaderBuilder::new();
    assert!(matches!(
        builder.intern_font(" ", "Arial"),
        Err(IoError::InvalidInput(_))
    ));
    assert!(matches!(
        builder.intern_font("LATIN", " "),
        Err(IoError::InvalidInput(_))
    ));

    let ff = HwpxFontFace {
        id: 0,
        lang: "HANGUL".to_owned(),
        face: "Malgun Gothic".to_owned(),
    };
    assert_eq!(ff.face, "Malgun Gothic");
}
