use super::{DictionaryProvider, HunspellDictionary, is_numeric_token, should_skip_token};

#[test]
fn won_and_yen_currency_tokens_are_numeric_and_skipped() {
    assert!(is_numeric_token("₩15,000"));
    assert!(should_skip_token("₩15,000"));
    assert!(is_numeric_token("¥1,200"));
    assert!(should_skip_token("¥1,200"));
    assert!(!is_numeric_token("₩"));
    assert!(!is_numeric_token("¥"));
}

#[test]
fn hangul_iconv_oconv_dictionary_checks_and_suggests() {
    let aff = "\
SET UTF-8
TRY 한글긇
ICONV 3
ICONV 한 \u{1112}\u{1161}\u{11AB}
ICONV 글 \u{1100}\u{1173}\u{11AF}
ICONV 한글 \u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}
OCONV 3
OCONV \u{1112}\u{1161}\u{11AB} 한
OCONV \u{1100}\u{1173}\u{11AF} 글
OCONV \u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF} 한글
";
    let dic = "1\n\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}\n";
    let dict = HunspellDictionary::from_aff_dic_bytes(aff, dic)
        .expect("synthetic Hangul dictionary parses");

    assert!(dict.check("한글"));
    assert!(!dict.check("한긇"));

    let mut suggestions = Vec::new();
    dict.suggest("한긇", &mut suggestions);
    assert!(
        suggestions.iter().any(|s| s == "한글"),
        "expected '한글' suggestion for '한긇', got {suggestions:?}"
    );
}
