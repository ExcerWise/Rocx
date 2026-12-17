use rocx_contracts::PartId;

use crate::styles::model::find_wml_child;

use super::{
    PAPER_FORMATS, default_page_size_twips_for_lang, embedded_default_normal_dotx,
    embedded_default_normal_dotx_for_lang,
};

fn read_pg_sz_twips(pkg: &crate::package::OoxmlPackage) -> (String, String) {
    let body = pkg.main_part().root.children[0]
        .as_element()
        .expect("body element");
    let sect_pr = find_wml_child(body, "sectPr").expect("sectPr");
    let pg_sz = find_wml_child(sect_pr, "pgSz").expect("pgSz");
    (
        pg_sz.wml_attr("w").expect("w:w").to_owned(),
        pg_sz.wml_attr("h").expect("w:h").to_owned(),
    )
}

fn read_doc_defaults_lang(
    pkg: &crate::package::OoxmlPackage,
) -> (Option<String>, Option<String>, Option<String>, bool) {
    let styles = pkg
        .part(&PartId::new("word/styles.xml").unwrap())
        .expect("styles part");
    let dd = find_wml_child(&styles.root, "docDefaults").expect("docDefaults");
    let rpr_def = find_wml_child(dd, "rPrDefault").expect("rPrDefault");
    let rpr = find_wml_child(rpr_def, "rPr").expect("rPr");
    let lang = find_wml_child(rpr, "lang").expect("w:lang");
    let ppr_def = find_wml_child(dd, "pPrDefault").expect("pPrDefault");
    let has_bidi = find_wml_child(ppr_def, "pPr")
        .and_then(|ppr| find_wml_child(ppr, "bidi"))
        .is_some();
    (
        lang.wml_attr("val").map(str::to_owned),
        lang.wml_attr("eastAsia").map(str::to_owned),
        lang.wml_attr("bidi").map(str::to_owned),
        has_bidi,
    )
}

#[test]
fn embedded_normal_dotx_for_lang_sets_standard_page_size_and_lang() {
    assert!(PAPER_FORMATS.len() >= 20);
    assert_eq!(default_page_size_twips_for_lang("en-US"), (12_240, 15_840));
    assert_eq!(default_page_size_twips_for_lang("en"), (12_240, 15_840));
    assert_eq!(default_page_size_twips_for_lang("en-GB"), (11_906, 16_838));
    for tag in [
        "ar", "de", "es", "fr", "he", "hi", "id", "ja", "pl", "pt-BR", "ru", "tr", "zh-CN",
    ] {
        assert_eq!(
            default_page_size_twips_for_lang(tag),
            (11_906, 16_838),
            "expected A4 for `{tag}`"
        );
    }

    let en_us = embedded_default_normal_dotx_for_lang("en-US");
    en_us.validate_invariants().expect("en-US valid");
    assert_eq!(
        read_pg_sz_twips(&en_us),
        ("12240".to_owned(), "15840".to_owned())
    );
    assert_eq!(
        read_doc_defaults_lang(&en_us),
        (Some("en-US".to_owned()), None, None, false)
    );
    assert_eq!(
        read_pg_sz_twips(&embedded_default_normal_dotx()),
        ("12240".to_owned(), "15840".to_owned())
    );

    let en_gb = embedded_default_normal_dotx_for_lang("en-GB");
    en_gb.validate_invariants().expect("en-GB valid");
    assert_eq!(
        read_pg_sz_twips(&en_gb),
        ("11906".to_owned(), "16838".to_owned())
    );
    assert_eq!(
        read_doc_defaults_lang(&en_gb),
        (Some("en-GB".to_owned()), None, None, false)
    );

    let de = embedded_default_normal_dotx_for_lang("de");
    de.validate_invariants().expect("de valid");
    assert_eq!(
        read_pg_sz_twips(&de),
        ("11906".to_owned(), "16838".to_owned())
    );
    assert_eq!(
        read_doc_defaults_lang(&de),
        (Some("de-DE".to_owned()), None, None, false)
    );

    let ja = embedded_default_normal_dotx_for_lang("ja");
    ja.validate_invariants().expect("ja valid");
    assert_eq!(
        read_pg_sz_twips(&ja),
        ("11906".to_owned(), "16838".to_owned())
    );
    assert_eq!(
        read_doc_defaults_lang(&ja),
        (
            Some("ja-JP".to_owned()),
            Some("ja-JP".to_owned()),
            None,
            false
        )
    );

    let zh = embedded_default_normal_dotx_for_lang("zh-CN");
    zh.validate_invariants().expect("zh-CN valid");
    assert_eq!(
        read_doc_defaults_lang(&zh),
        (
            Some("zh-CN".to_owned()),
            Some("zh-CN".to_owned()),
            None,
            false
        )
    );

    let ar = embedded_default_normal_dotx_for_lang("ar");
    ar.validate_invariants().expect("ar valid");
    assert_eq!(
        read_pg_sz_twips(&ar),
        ("11906".to_owned(), "16838".to_owned())
    );
    assert_eq!(
        read_doc_defaults_lang(&ar),
        (
            Some("ar-SA".to_owned()),
            None,
            Some("ar-SA".to_owned()),
            true
        )
    );

    let he = embedded_default_normal_dotx_for_lang("he");
    he.validate_invariants().expect("he valid");
    assert_eq!(
        read_doc_defaults_lang(&he),
        (
            Some("he-IL".to_owned()),
            None,
            Some("he-IL".to_owned()),
            true
        )
    );
}

#[test]
fn embedded_normal_dotx_for_korean_sets_a4_and_east_asia_lang() {
    assert_eq!(default_page_size_twips_for_lang("ko"), (11_906, 16_838));
    assert_eq!(default_page_size_twips_for_lang("ko-KR"), (11_906, 16_838));

    for tag in ["ko", "ko-KR"] {
        let pkg = embedded_default_normal_dotx_for_lang(tag);
        pkg.validate_invariants().expect("ko pkg valid");
        assert_eq!(
            read_pg_sz_twips(&pkg),
            ("11906".to_owned(), "16838".to_owned()),
            "expected A4 for `{tag}`"
        );
        assert_eq!(
            read_doc_defaults_lang(&pkg),
            (
                Some("ko-KR".to_owned()),
                Some("ko-KR".to_owned()),
                None,
                false
            ),
            "expected ko-KR eastAsia defaults for `{tag}`"
        );
    }
}
