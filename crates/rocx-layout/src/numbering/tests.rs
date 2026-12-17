use rocx_store::WML_NS;

use super::{NumberFormat, NumberingResolver};
use crate::cascade::StyleCascade;
use crate::compat::CompatibilityProfile;
use crate::tests::build_test_pkg;
use crate::theme::ThemeCatalog;

#[test]
fn number_format_variants_and_boundary_values() {
    assert_eq!(NumberFormat::from_wml("unknown"), NumberFormat::Decimal);
    assert_eq!(NumberFormat::Decimal.format_value(42), "42");
    assert_eq!(NumberFormat::DecimalZero.format_value(4), "04");
    assert_eq!(NumberFormat::DecimalZero.format_value(12), "12");
    assert_eq!(NumberFormat::UpperRoman.format_value(1994), "MCMXCIV");
    assert_eq!(NumberFormat::LowerRoman.format_value(4), "iv");
    assert_eq!(NumberFormat::UpperLetter.format_value(27), "AA");
    assert_eq!(NumberFormat::LowerLetter.format_value(2), "b");
    assert_eq!(NumberFormat::Ordinal.format_value(11), "11th");
    assert_eq!(NumberFormat::Ordinal.format_value(21), "21st");
    assert_eq!(
        NumberFormat::CardinalText.format_value(1005),
        "One thousand five"
    );
    assert_eq!(NumberFormat::OrdinalText.format_value(21), "Twenty-first");
    assert_eq!(NumberFormat::Hex.format_value(255), "FF");
    assert_eq!(NumberFormat::Chicago.format_value(5), "**");
    assert_eq!(NumberFormat::NumberInDash.format_value(3), "- 3 -");
    assert_eq!(NumberFormat::Bullet.format_value(1), "");
    assert_eq!(NumberFormat::None.format_value(1), "");
    assert!(!NumberFormat::Decimal.format_value(u32::MAX).is_empty());
}

fn assert_format_cases(fmt: NumberFormat, cases: &[(u32, &str)]) {
    for &(val, expected) in cases {
        assert_eq!(fmt.format_value(val), expected, "{fmt:?}({val})");
    }
    assert!(!fmt.format_value(u32::MAX).is_empty());
}

#[test]
fn korean_number_formats_wml_and_hangul_sequences() {
    for (wml, expected) in [
        ("ganada", NumberFormat::Ganada),
        ("chosung", NumberFormat::Chosung),
        ("koreanDigital", NumberFormat::KoreanDigital),
        ("koreanDigital2", NumberFormat::KoreanDigital2),
        ("koreanCounting", NumberFormat::KoreanCounting),
        ("koreanLegal", NumberFormat::KoreanLegal),
    ] {
        assert_eq!(NumberFormat::from_wml(wml), expected);
    }

    assert_eq!(NumberFormat::Ganada.format_value(0), "");
    assert_format_cases(
        NumberFormat::Ganada,
        &[
            (1, "가"),
            (14, "하"),
            (15, "거"),
            (23, "저"),
            (29, "고"),
            (43, "구"),
            (57, "그"),
            (71, "기"),
            (84, "히"),
            (85, "가"),
        ],
    );

    assert_eq!(NumberFormat::Chosung.format_value(0), "");
    assert_format_cases(
        NumberFormat::Chosung,
        &[
            (1, "ㄱ"),
            (14, "ㅎ"),
            (15, "ㄱㄱ"),
            (23, "ㅈㅈ"),
            (29, "ㄱㄱㄱ"),
        ],
    );
}

#[test]
fn korean_number_formats_digital_counting_and_legal() {
    assert_format_cases(
        NumberFormat::KoreanDigital,
        &[
            (0, "영"),
            (1, "일"),
            (10, "일영"),
            (14, "일사"),
            (23, "이삼"),
            (99, "구구"),
            (100, "일영영"),
            (10000, "일영영영영"),
        ],
    );
    assert_format_cases(
        NumberFormat::KoreanDigital2,
        &[
            (0, "零"),
            (1, "一"),
            (10, "一零"),
            (14, "一四"),
            (23, "二三"),
            (99, "九九"),
            (100, "一零零"),
            (10000, "一零零零零"),
        ],
    );
    assert_format_cases(
        NumberFormat::KoreanCounting,
        &[
            (0, "영"),
            (1, "일"),
            (10, "십"),
            (14, "십사"),
            (15, "십오"),
            (23, "이십삼"),
            (99, "구십구"),
            (100, "백"),
            (1000, "천"),
            (10000, "만"),
            (10001, "만일"),
            (12345, "만이천삼백사십오"),
            (u32::MAX, "구십구만구천구백구십구"),
        ],
    );
    assert_format_cases(
        NumberFormat::KoreanLegal,
        &[
            (0, "영"),
            (1, "하나"),
            (10, "열"),
            (14, "열넷"),
            (15, "열다섯"),
            (23, "스물셋"),
            (99, "아흔아홉"),
            (100, "백"),
            (10000, "만"),
        ],
    );
    assert_eq!(super::format_korean_counting(100_000_000), "일억");
}

#[test]
fn numbering_resolver_handles_invalid_ids_overrides_style_links_and_snapshots() {
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let num_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
                <w:num w:numId="2"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="10"/></w:lvlOverride></w:num>
            </w:numbering>"#
    );
    let pkg = build_test_pkg(&doc, &styles, &settings, None, Some(&num_xml));
    let compat = CompatibilityProfile::from_package(&pkg);
    let theme = ThemeCatalog::from_package(&pkg);
    let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
    let mut resolver = NumberingResolver::from_package(&pkg, &compat, &cascade);

    assert!(resolver.resolve_level("0", 0).is_none());
    assert!(resolver.resolve_level("1", 9).is_none());
    assert!(resolver.resolve_level("99", 0).is_none());

    assert_eq!(resolver.advance("1", 0).expect("1.").marker_text, "1.");
    let snap = resolver.snapshot();
    assert_eq!(resolver.advance("1", 0).expect("2.").marker_text, "2.");
    assert_eq!(resolver.advance("2", 0).expect("10.").marker_text, "10.");
    resolver.restore(snap);
    assert_eq!(
        resolver.advance("1", 0).expect("2. restored").marker_text,
        "2."
    );
    resolver.reset();
    assert_eq!(
        resolver
            .advance("1", 0)
            .expect("1. after reset")
            .marker_text,
        "1."
    );
}

#[test]
fn japanese_chinese_and_taiwanese_formats_with_boundaries() {
    for (wml, expected) in [
        ("aiueo", NumberFormat::Aiueo),
        ("aiueoFullWidth", NumberFormat::AiueoFullWidth),
        ("iroha", NumberFormat::Iroha),
        ("irohaFullWidth", NumberFormat::IrohaFullWidth),
        ("japaneseCounting", NumberFormat::JapaneseCounting),
        (
            "japaneseDigitalTenThousand",
            NumberFormat::JapaneseDigitalTenThousand,
        ),
        ("japaneseLegal", NumberFormat::JapaneseLegal),
        ("ideographDigital", NumberFormat::IdeographDigital),
        ("chineseCounting", NumberFormat::ChineseCounting),
        (
            "chineseCountingThousand",
            NumberFormat::ChineseCountingThousand,
        ),
        (
            "chineseLegalSimplified",
            NumberFormat::ChineseLegalSimplified,
        ),
        ("ideographTraditional", NumberFormat::IdeographTraditional),
        ("ideographZodiac", NumberFormat::IdeographZodiac),
        (
            "ideographZodiacTraditional",
            NumberFormat::IdeographZodiacTraditional,
        ),
        (
            "ideographLegalTraditional",
            NumberFormat::IdeographLegalTraditional,
        ),
        ("taiwaneseCounting", NumberFormat::TaiwaneseCounting),
        (
            "taiwaneseCountingThousand",
            NumberFormat::TaiwaneseCountingThousand,
        ),
        ("taiwaneseDigital", NumberFormat::TaiwaneseDigital),
    ] {
        assert_eq!(NumberFormat::from_wml(wml), expected);
        assert_eq!(expected.to_wml(), wml);
    }

    assert_eq!(NumberFormat::Aiueo.format_value(0), "");
    assert_format_cases(
        NumberFormat::Aiueo,
        &[(1, "ｱ"), (10, "ｺ"), (46, "ﾝ"), (47, "ｱｱ")],
    );
    assert_format_cases(
        NumberFormat::AiueoFullWidth,
        &[(1, "ア"), (10, "コ"), (46, "ン"), (47, "アア")],
    );
    assert_format_cases(
        NumberFormat::Iroha,
        &[(1, "ｲ"), (9, "ﾘ"), (10, "ﾇ"), (47, "ｽ"), (48, "ｲｲ")],
    );
    assert_format_cases(
        NumberFormat::IrohaFullWidth,
        &[(1, "イ"), (9, "リ"), (10, "ヌ"), (47, "ス"), (48, "イイ")],
    );
    assert_format_cases(
        NumberFormat::IdeographDigital,
        &[
            (0, "〇"),
            (1, "一"),
            (10, "一〇"),
            (100, "一〇〇"),
            (1000, "一〇〇〇"),
        ],
    );
    assert_format_cases(
        NumberFormat::JapaneseCounting,
        &[
            (0, "〇"),
            (1, "一"),
            (10, "十"),
            (99, "九十九"),
            (100, "百"),
            (1000, "千"),
            (10000, "一万"),
        ],
    );
    assert_format_cases(
        NumberFormat::JapaneseDigitalTenThousand,
        &[
            (0, "〇"),
            (1, "一"),
            (10, "十"),
            (100, "百"),
            (1000, "千"),
            (10000, "一万"),
        ],
    );
    assert_format_cases(
        NumberFormat::JapaneseLegal,
        &[
            (0, "零"),
            (1, "壱"),
            (10, "拾"),
            (99, "九拾九"),
            (100, "百"),
            (1000, "仟"),
        ],
    );
    assert_format_cases(
        NumberFormat::ChineseCounting,
        &[
            (0, "零"),
            (1, "一"),
            (10, "十"),
            (99, "九十九"),
            (100, "一百"),
            (105, "一百零五"),
            (1000, "一千"),
            (10001, "一万零一"),
        ],
    );
    assert_format_cases(
        NumberFormat::ChineseCountingThousand,
        &[
            (0, "零"),
            (1, "一"),
            (10, "十"),
            (100, "一百"),
            (1000, "一千"),
        ],
    );
    assert_format_cases(
        NumberFormat::ChineseLegalSimplified,
        &[
            (0, "零"),
            (1, "壹"),
            (10, "壹拾"),
            (99, "玖拾玖"),
            (100, "壹佰"),
            (1000, "壹仟"),
        ],
    );
    assert_format_cases(
        NumberFormat::TaiwaneseCounting,
        &[
            (0, "零"),
            (1, "一"),
            (10, "十"),
            (100, "一百"),
            (1000, "一千"),
            (10000, "一萬"),
        ],
    );
    assert_format_cases(
        NumberFormat::TaiwaneseCountingThousand,
        &[
            (0, "零"),
            (1, "一"),
            (10, "十"),
            (100, "一百"),
            (1000, "一千"),
        ],
    );
    assert_format_cases(
        NumberFormat::TaiwaneseDigital,
        &[
            (0, "零"),
            (1, "一"),
            (10, "一零"),
            (99, "九九"),
            (100, "一零零"),
            (1000, "一零零零"),
        ],
    );
    assert_format_cases(
        NumberFormat::IdeographLegalTraditional,
        &[
            (0, "零"),
            (1, "壹"),
            (10, "壹拾"),
            (100, "壹佰"),
            (1000, "壹仟"),
            (10000, "壹萬"),
        ],
    );
    assert_eq!(NumberFormat::IdeographTraditional.format_value(0), "");
    assert_format_cases(
        NumberFormat::IdeographTraditional,
        &[(1, "甲"), (10, "癸"), (11, "甲")],
    );
    assert_eq!(NumberFormat::IdeographZodiac.format_value(0), "");
    assert_format_cases(
        NumberFormat::IdeographZodiac,
        &[(1, "子"), (12, "亥"), (13, "子")],
    );
    assert_eq!(NumberFormat::IdeographZodiacTraditional.format_value(0), "");
    assert_format_cases(
        NumberFormat::IdeographZodiacTraditional,
        &[(1, "甲子"), (10, "癸酉"), (60, "癸亥"), (61, "甲子")],
    );
}

#[test]
fn regional_script_cyrillic_enclosed_and_custom_formats() {
    for (wml, expected) in [
        ("hebrew1", NumberFormat::Hebrew1),
        ("hebrew2", NumberFormat::Hebrew2),
        ("arabicAlpha", NumberFormat::ArabicAlpha),
        ("arabicAbjad", NumberFormat::ArabicAbjad),
        ("hindiVowels", NumberFormat::HindiVowels),
        ("hindiConsonants", NumberFormat::HindiConsonants),
        ("hindiNumbers", NumberFormat::HindiNumbers),
        ("hindiCounting", NumberFormat::HindiCounting),
        ("thaiLetters", NumberFormat::ThaiLetters),
        ("thaiNumbers", NumberFormat::ThaiNumbers),
        ("thaiCounting", NumberFormat::ThaiCounting),
        ("vietnameseCounting", NumberFormat::VietnameseCounting),
        ("russianLower", NumberFormat::RussianLower),
        ("lowerRussian", NumberFormat::RussianLower),
        ("russianUpper", NumberFormat::RussianUpper),
        ("upperRussian", NumberFormat::RussianUpper),
        ("bahtText", NumberFormat::BahtText),
        ("dollarText", NumberFormat::DollarText),
        ("bulgarian", NumberFormat::Bulgarian),
        ("decimalFullWidth", NumberFormat::DecimalFullWidth),
        ("decimalFullWidth2", NumberFormat::DecimalFullWidth2),
        ("decimalHalfWidth", NumberFormat::DecimalHalfWidth),
        ("decimalEnclosedCircle", NumberFormat::DecimalEnclosedCircle),
        (
            "decimalEnclosedCircleChinese",
            NumberFormat::DecimalEnclosedCircleChinese,
        ),
        (
            "decimalEnclosedFullstop",
            NumberFormat::DecimalEnclosedFullstop,
        ),
        ("decimalEnclosedParen", NumberFormat::DecimalEnclosedParen),
        (
            "ideographEnclosedCircle",
            NumberFormat::IdeographEnclosedCircle,
        ),
        ("custom", NumberFormat::Custom),
    ] {
        assert_eq!(NumberFormat::from_wml(wml), expected, "from_wml({wml})");
    }

    assert_eq!(NumberFormat::Hebrew1.format_value(0), "");
    assert_format_cases(
        NumberFormat::Hebrew1,
        &[
            (1, "א"),
            (10, "י"),
            (15, "טו"),
            (16, "טז"),
            (99, "צט"),
            (100, "ק"),
            (1000, "א'"),
        ],
    );
    assert_eq!(NumberFormat::Hebrew2.format_value(0), "");
    assert_format_cases(NumberFormat::Hebrew2, &[(1, "א"), (22, "ת"), (23, "אא")]);
    assert_eq!(NumberFormat::ArabicAlpha.format_value(0), "");
    assert_format_cases(
        NumberFormat::ArabicAlpha,
        &[(1, "أ"), (28, "ي"), (29, "أأ")],
    );
    assert_eq!(NumberFormat::ArabicAbjad.format_value(0), "");
    assert_format_cases(NumberFormat::ArabicAbjad, &[(1, "أ"), (10, "ي"), (28, "غ")]);
    assert_eq!(NumberFormat::HindiVowels.format_value(0), "");
    assert_format_cases(
        NumberFormat::HindiVowels,
        &[(1, "अ"), (10, "ओ"), (14, "अअ")],
    );
    assert_eq!(NumberFormat::HindiConsonants.format_value(0), "");
    assert_format_cases(
        NumberFormat::HindiConsonants,
        &[(1, "क"), (33, "ह"), (34, "कक")],
    );
    assert_format_cases(
        NumberFormat::HindiNumbers,
        &[
            (0, "०"),
            (1, "१"),
            (10, "१०"),
            (99, "९९"),
            (100, "१००"),
            (1000, "१०००"),
        ],
    );
    assert_format_cases(
        NumberFormat::HindiCounting,
        &[
            (0, "शून्य"),
            (1, "एक"),
            (10, "दस"),
            (99, "निन्यानवे"),
            (100, "एक सौ"),
            (1000, "एक हज़ार"),
        ],
    );
    assert_eq!(NumberFormat::ThaiLetters.format_value(0), "");
    assert_format_cases(
        NumberFormat::ThaiLetters,
        &[(1, "ก"), (44, "ฮ"), (45, "กก")],
    );
    assert_format_cases(
        NumberFormat::ThaiNumbers,
        &[
            (0, "๐"),
            (1, "๑"),
            (10, "๑๐"),
            (99, "๙๙"),
            (100, "๑๐๐"),
            (1000, "๑๐๐๐"),
        ],
    );
    assert_format_cases(
        NumberFormat::ThaiCounting,
        &[
            (0, "ศูนย์"),
            (1, "หนึ่ง"),
            (10, "สิบ"),
            (11, "สิบเอ็ด"),
            (21, "ยี่สิบเอ็ด"),
            (99, "เก้าสิบเก้า"),
            (100, "หนึ่งร้อย"),
            (1000, "หนึ่งพัน"),
        ],
    );
    assert_format_cases(
        NumberFormat::VietnameseCounting,
        &[
            (0, "không"),
            (1, "một"),
            (10, "mười"),
            (15, "mười lăm"),
            (21, "hai mươi mốt"),
            (99, "chín mươi chín"),
            (100, "một trăm"),
            (1000, "một nghìn"),
        ],
    );
    assert_eq!(NumberFormat::RussianLower.format_value(0), "");
    assert_format_cases(
        NumberFormat::RussianLower,
        &[(1, "а"), (10, "к"), (28, "я"), (29, "аа")],
    );
    assert_eq!(NumberFormat::RussianUpper.format_value(0), "");
    assert_format_cases(
        NumberFormat::RussianUpper,
        &[(1, "А"), (10, "К"), (28, "Я"), (29, "АА")],
    );
    assert_eq!(NumberFormat::Bulgarian.format_value(0), "");
    assert_format_cases(
        NumberFormat::Bulgarian,
        &[(1, "а"), (10, "й"), (30, "я"), (31, "аа")],
    );
    assert_format_cases(
        NumberFormat::BahtText,
        &[(0, "ศูนย์บาทถ้วน"), (1, "หนึ่งบาทถ้วน"), (10, "สิบบาทถ้วน")],
    );
    assert_format_cases(
        NumberFormat::DollarText,
        &[
            (0, "Zero and 00/100"),
            (1, "One and 00/100"),
            (100, "One hundred and 00/100"),
        ],
    );
    assert_format_cases(
        NumberFormat::DecimalFullWidth,
        &[
            (0, "０"),
            (1, "１"),
            (10, "１０"),
            (99, "９９"),
            (100, "１００"),
            (1000, "１０００"),
        ],
    );
    assert_format_cases(
        NumberFormat::DecimalFullWidth2,
        &[(0, "０"), (1, "１"), (10, "１０"), (100, "１００")],
    );
    assert_format_cases(
        NumberFormat::DecimalHalfWidth,
        &[(0, "0"), (1, "1"), (10, "10"), (1000, "1000")],
    );
    assert_format_cases(
        NumberFormat::DecimalEnclosedCircle,
        &[
            (0, "⓪"),
            (1, "①"),
            (10, "⑩"),
            (21, "㉑"),
            (50, "㊿"),
            (99, "99"),
            (100, "100"),
        ],
    );
    assert_format_cases(
        NumberFormat::DecimalEnclosedCircleChinese,
        &[(0, "⓪"), (1, "①"), (10, "⑩"), (20, "⑳"), (99, "99")],
    );
    assert_format_cases(
        NumberFormat::DecimalEnclosedFullstop,
        &[(0, "0."), (1, "⒈"), (10, "⒑"), (20, "⒛"), (99, "99.")],
    );
    assert_format_cases(
        NumberFormat::DecimalEnclosedParen,
        &[(0, "(0)"), (1, "⑴"), (10, "⑽"), (20, "⒇"), (99, "(99)")],
    );
    assert_format_cases(
        NumberFormat::IdeographEnclosedCircle,
        &[(0, "0"), (1, "㊀"), (10, "㊉"), (99, "99")],
    );

    assert_eq!(
        NumberFormat::Custom.format_value_with_custom(7, Some("000")),
        "007"
    );
    assert_eq!(
        NumberFormat::Custom.format_value_with_custom(1234, Some("#,##0")),
        "1,234"
    );
    assert_eq!(
        NumberFormat::Custom.format_value_with_custom(5, Some("Ch. 00")),
        "Ch. 05"
    );
    assert_eq!(
        NumberFormat::Custom.format_value_with_custom(3, Some("01, 02, 03, ...")),
        "03"
    );
    assert_eq!(
        NumberFormat::Custom.format_value_with_custom(4, Some("I, II, III, ...")),
        "IV"
    );
}

#[test]
fn style_link_multi_level_type_and_legacy_fallbacks() {
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="numbering" w:styleId="BaseList"/>
                <w:style w:type="numbering" w:styleId="ChildList"><w:basedOn w:val="BaseList"/></w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let num_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1">
                    <w:multiLevelType w:val="singleLevel"/>
                    <w:styleLink w:val="BaseList"/>
                    <w:lvl w:ilvl="0">
                        <w:start w:val="1"/>
                        <w:numFmt w:val="custom" w:format="000"/>
                        <w:lvlText w:val="%1)"/>
                        <w:legacy w:legacy="1" w:legacySpace="360" w:legacyIndent="180"/>
                    </w:lvl>
                </w:abstractNum>
                <w:abstractNum w:abstractNumId="2">
                    <w:multiLevelType w:val="hybridMultilevel"/>
                    <w:numStyleLink w:val="ChildList"/>
                </w:abstractNum>
                <w:abstractNum w:abstractNumId="3">
                    <w:multiLevelType w:val="multilevel"/>
                    <w:lvl w:ilvl="0">
                        <w:numFmt w:val="decimal"/>
                        <w:lvlText w:val="%1."/>
                        <w:legacy w:legacy="1" w:legacySpace="360" w:legacyIndent="180"/>
                        <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>
                    </w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
                <w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>
                <w:num w:numId="3"><w:abstractNumId w:val="3"/></w:num>
            </w:numbering>"#
    );
    let pkg = build_test_pkg(&doc, &styles, &settings, None, Some(&num_xml));
    let compat = CompatibilityProfile::from_package(&pkg);
    let theme = ThemeCatalog::from_package(&pkg);
    let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
    let mut resolver = NumberingResolver::from_package(&pkg, &compat, &cascade);

    assert_eq!(
        resolver.multi_level_type("1"),
        Some(super::MultiLevelType::SingleLevel)
    );
    assert_eq!(
        resolver.multi_level_type("2"),
        Some(super::MultiLevelType::SingleLevel)
    );
    assert_eq!(
        resolver.multi_level_type("3"),
        Some(super::MultiLevelType::Multilevel)
    );

    // numId=2 resolves via numStyleLink -> ChildList -> basedOn BaseList -> styleLink -> abstractNum 1.
    // singleLevel fallback maps ilvl=2 to ilvl=0 cleanly.
    let item = resolver.advance("2", 2).expect("styleLink + singleLevel");
    assert_eq!(item.abstract_num_id, "1");
    assert_eq!(item.ilvl, 0);
    assert_eq!(item.marker_text, "001)");
    assert_eq!(item.indent.left_pt, 27.0); // (180 + 360) twips = 27pt
    assert_eq!(item.indent.hanging_pt, 18.0); // 360 twips = 18pt
    assert_eq!(item.explicit_numbering_tab_stop_pt, Some(27.0));

    // Explicit <w:pPr><w:ind> on numId=3 takes precedence over legacy indent fallback.
    let item3 = resolver.advance("3", 0).expect("explicit pPr precedence");
    assert_eq!(item3.indent.left_pt, 36.0);
    assert_eq!(item3.indent.hanging_pt, 18.0);
}

#[test]
fn pic_bullet_resolves_vml_and_drawingml_with_numbering_rels_and_falls_back() {
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };

    let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let v_ns = "urn:schemas-microsoft-com:vml";
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";

    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let num_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:v="{v_ns}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
                <w:numPicBullet w:numPicBulletId="0">
                    <w:pict>
                        <v:shape id="pb0" style="width:12pt;height:12pt">
                            <v:imagedata r:id="rIdBulletVml"/>
                        </v:shape>
                    </w:pict>
                </w:numPicBullet>
                <w:numPicBullet w:numPicBulletId="1">
                    <w:drawing>
                        <wp:inline>
                            <wp:extent cx="152400" cy="152400"/>
                            <a:graphic><a:graphicData><pic:pic><pic:blipFill>
                                <a:blip r:embed="rIdBulletDml"/>
                            </pic:blipFill></pic:pic></a:graphicData></a:graphic>
                        </wp:inline>
                    </w:drawing>
                </w:numPicBullet>
                <w:numPicBullet w:numPicBulletId="2">
                    <w:pict><v:shape><v:imagedata r:id="rIdExternal"/></v:shape></w:pict>
                </w:numPicBullet>
                <w:abstractNum w:abstractNumId="0">
                    <w:lvl w:ilvl="0">
                        <w:numFmt w:val="bullet"/>
                        <w:lvlPicBulletId w:val="0"/>
                        <w:lvlText w:val="•"/>
                    </w:lvl>
                    <w:lvl w:ilvl="1">
                        <w:numFmt w:val="bullet"/>
                        <w:lvlPicBulletId w:val="1"/>
                        <w:lvlText w:val="◦"/>
                    </w:lvl>
                    <w:lvl w:ilvl="2">
                        <w:numFmt w:val="bullet"/>
                        <w:lvlPicBulletId w:val="2"/>
                        <w:lvlText w:val="▪"/>
                    </w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
            </w:numbering>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/></Relationships>"#
    );
    let num_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdBulletVml" Type="{REL_TYPE_IMAGE}" Target="media/b0.png"/><Relationship Id="rIdBulletDml" Type="{REL_TYPE_IMAGE}" Target="media/b1.png"/><Relationship Id="rIdExternal" Type="{REL_TYPE_IMAGE}" Target="https://example.com/b.png" TargetMode="External"/></Relationships>"#
    );
    let dummy_png = b"\x89PNG\r\n\x1a\n";
    let entries = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        (
            "word/_rels/numbering.xml.rels".to_owned(),
            num_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/numbering.xml".to_owned(), num_xml.as_bytes()),
        ("word/media/b0.png".to_owned(), dummy_png.as_slice()),
        ("word/media/b1.png".to_owned(), dummy_png.as_slice()),
    ];
    let zip = write_zip_deterministic(&entries).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &rocx_contracts::ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0;

    let compat = CompatibilityProfile::from_package(&pkg);
    let theme = ThemeCatalog::from_package(&pkg);
    let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
    let mut resolver = NumberingResolver::from_package(&pkg, &compat, &cascade);

    let vml_item = resolver.advance("1", 0).expect("vml bullet");
    let pb0 = vml_item.pic_bullet.expect("vml pic_bullet");
    assert_eq!(pb0.numbering_part_id.as_str(), "word/numbering.xml");
    assert_eq!(pb0.rel_id.as_ref(), "rIdBulletVml");
    assert_eq!(pb0.width_pt, Some(12.0));
    assert_eq!(pb0.height_pt, Some(12.0));
    assert_eq!(vml_item.marker_text, "");

    let dml_item = resolver.advance("1", 1).expect("dml bullet");
    let pb1 = dml_item.pic_bullet.expect("dml pic_bullet");
    assert_eq!(pb1.rel_id.as_ref(), "rIdBulletDml");
    assert!((pb1.width_pt.expect("w") - 12.0).abs() < 0.01);
    assert!((pb1.height_pt.expect("h") - 12.0).abs() < 0.01);
    assert_eq!(dml_item.marker_text, "");

    // External target in numbering.xml.rels must fall back cleanly to lvlText.
    let ext_item = resolver.advance("1", 2).expect("external fallback");
    assert!(ext_item.pic_bullet.is_none());
    assert_eq!(ext_item.marker_text, "▪");
}
