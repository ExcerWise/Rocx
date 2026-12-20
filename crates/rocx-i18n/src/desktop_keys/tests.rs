use crate::{Locale, catalog};

use super::{
    DESKTOP_EN_KEYS, desktop_key_count, lookup_desktop_key, lookup_desktop_key_for_locale,
};

fn is_invariant_standard_desktop_key(key: &str) -> bool {
    matches!(
        key,
        "dialogs.barcode.code128" | "dialogs.barcode.code39" | "dialogs.barcode.ean13"
    )
}

fn assert_m18_tables_sorted(keys: &[&str]) {
    for pair in DESKTOP_EN_KEYS.windows(2) {
        assert!(
            pair[0].0 < pair[1].0,
            "DESKTOP_EN_KEYS out of ASCII order: {:?} >= {:?}",
            pair[0].0,
            pair[1].0
        );
    }
    for pair in localized_keys().windows(2) {
        assert!(
            pair[0].0 < pair[1].0,
            "localized_keys() out of ASCII order: {:?} >= {:?}",
            pair[0].0,
            pair[1].0
        );
    }
    for pair in keys.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M18_DESKTOP_KEYS out of ASCII order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
}

fn assert_m18_key_across_locales(key: &str) {
    assert!(
        DESKTOP_EN_KEYS
            .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
            .is_ok(),
        "missing M18 key `{key}` in DESKTOP_EN_KEYS"
    );
    let en = lookup_desktop_key(key)
        .unwrap_or_else(|| panic!("missing M18 key `{key}` in DESKTOP_EN_KEYS"));
    assert!(!en.trim().is_empty(), "empty English value for `{key}`");
    let is_invariant_standard = is_invariant_standard_desktop_key(key);
    assert!(
        localized_keys()
            .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
            .is_ok(),
        "missing M18 key `{key}` in localized_keys()"
    );
    for locale in Locale::ALL {
        assert_m18_locale_entry(locale, key, en, is_invariant_standard);
    }
}

fn assert_m18_locale_entry(locale: Locale, key: &str, en: &str, is_invariant_standard: bool) {
    let resolved = catalog(locale)
        .get(key)
        .unwrap_or_else(|| panic!("missing `{key}` in catalog for {locale:?}"));
    assert!(!resolved.trim().is_empty(), "empty `{key}` for {locale:?}");
    let localized = lookup_desktop_key_for_locale(locale, key)
        .unwrap_or_else(|| panic!("missing M18 key `{key}` in localized_keys() for {locale:?}"));
    assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
    assert_eq!(resolved, localized);
    if is_invariant_standard {
        assert_eq!(resolved, en);
        return;
    }
    if locale != Locale::En && !crate::tests::shared_term(locale, key) {
        assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
    }
    assert_m18_rtl_script(locale, key, localized);
}

fn assert_m18_rtl_script(locale: Locale, key: &str, text: &str) {
    match locale {
        Locale::Ar => assert!(
            text.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)),
            "Arabic M18 key `{key}` lacks Arabic script characters: `{text}`"
        ),
        Locale::He => assert!(
            text.chars().any(|c| ('\u{0590}'..='\u{05FF}').contains(&c)),
            "Hebrew M18 key `{key}` lacks Hebrew script characters: `{text}`"
        ),
        _ => {}
    }
}

fn assert_m18_catalog_extra_key(key: &str) {
    let en = catalog(Locale::En)
        .get(key)
        .unwrap_or_else(|| panic!("missing M18 catalog key `{key}` in En"));
    assert!(!en.trim().is_empty(), "empty EN `{key}`");
    if DESKTOP_EN_KEYS
        .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
        .is_ok()
    {
        assert!(
            localized_keys()
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M18 desktop key `{key}` in localized_keys()"
        );
    }
    for locale in Locale::ALL {
        let loc = catalog(locale)
            .get(key)
            .unwrap_or_else(|| panic!("missing M18 catalog key `{key}` in {locale:?}"));
        assert!(!loc.trim().is_empty(), "empty `{key}` in {locale:?}");
        if locale != Locale::En && !crate::tests::shared_term(locale, key) {
            assert_ne!(loc, en, "untranslated `{key}` in {locale:?}");
        }
        assert_m18_rtl_script(locale, key, loc);
    }
}

fn assert_m18_rtl_and_formatting(locale: Locale) {
    let expected_dir = match locale {
        Locale::Ar | Locale::He => crate::TextDirection::Rtl,
        _ => crate::TextDirection::Ltr,
    };
    let cat = catalog(locale);
    assert_eq!(locale.direction(), expected_dir);
    assert_eq!(cat.direction(), expected_dir);
    assert_eq!(
        cat.direction().as_str(),
        if expected_dir.is_rtl() { "rtl" } else { "ltr" }
    );

    let savings = cat
        .format(
            "dialogs.compressImage.previewSavings",
            &[("after", "42 KB"), ("saved", "100 KB"), ("percent", "70")],
        )
        .unwrap_or_else(|e| panic!("previewSavings format failed in {locale:?}: {e}"));
    assert!(savings.contains("42 KB") && savings.contains("100 KB") && savings.contains("70"));
    let eq_err = cat
        .format(
            "dialogs.equation.syntaxErrorOffset",
            &[("offset", "4"), ("message", "token")],
        )
        .unwrap_or_else(|e| panic!("syntaxErrorOffset format failed in {locale:?}: {e}"));
    assert!(eq_err.contains('4') && eq_err.contains("token"));
    let chain_hint = cat
        .format("dialogs.shapeProperties.chainBodyHint", &[("id", "7")])
        .unwrap_or_else(|e| panic!("chainBodyHint format failed in {locale:?}: {e}"));
    assert!(chain_hint.contains('7'));
    let chain_linked = cat
        .format(
            "dialogs.shapeProperties.chainLinked",
            &[("id", "7"), ("seq", "2")],
        )
        .unwrap_or_else(|e| panic!("chainLinked format failed in {locale:?}: {e}"));
    assert!(chain_linked.contains('7') && chain_linked.contains('2'));
}

fn assert_m19_key_across_locales(key: &str) {
    assert!(
        DESKTOP_EN_KEYS
            .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
            .is_ok(),
        "missing M19 key `{key}` in DESKTOP_EN_KEYS"
    );
    assert!(
        localized_keys()
            .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
            .is_ok(),
        "missing M19 key `{key}` in localized_keys()"
    );
    let en = lookup_desktop_key(key).unwrap_or_else(|| panic!("missing M19 EN key `{key}`"));
    assert!(!en.trim().is_empty(), "empty M19 EN value for `{key}`");
    for locale in Locale::ALL {
        let resolved = catalog(locale)
            .get(key)
            .unwrap_or_else(|| panic!("missing M19 `{key}` in catalog for {locale:?}"));
        let localized = lookup_desktop_key_for_locale(locale, key)
            .unwrap_or_else(|| panic!("missing M19 `{key}` in localized_keys() for {locale:?}"));
        assert_eq!(resolved, localized);
        assert!(
            !localized.trim().is_empty(),
            "empty M19 `{key}` for {locale:?}"
        );
        if locale != Locale::En && !crate::tests::shared_term(locale, key) {
            assert_ne!(localized, en, "untranslated M19 `{key}` for {locale:?}");
        }
        assert_m18_rtl_script(locale, key, localized);
    }
}

fn assert_m19_rtl_and_formatting(locale: Locale) {
    let expected_dir = match locale {
        Locale::Ar | Locale::He => crate::TextDirection::Rtl,
        _ => crate::TextDirection::Ltr,
    };
    let cat = catalog(locale);
    assert_eq!(locale.direction(), expected_dir);
    assert_eq!(cat.direction(), expected_dir);
    let checks = [
        (
            "dialogs.thesaurus.noResults",
            &[("word", "eloquent")][..],
            "eloquent",
        ),
        (
            "dialogs.settings.proofingWordCount",
            &[("count", "42")][..],
            "42",
        ),
        (
            "dialogs.settings.proofingLtConnected",
            &[("endpoint", "http://127.0.0.1:8081/v2/check")][..],
            "127.0.0.1",
        ),
        (
            "dialogs.settings.proofingLtInvalidEndpoint",
            &[("reason", "bad")][..],
            "bad",
        ),
        (
            "dialogs.settings.proofingLtUnreachable",
            &[("reason", "timeout")][..],
            "timeout",
        ),
        (
            "dialogs.settings.proofingInstallPickDic",
            &[("aff", "sv.aff")][..],
            "sv.aff",
        ),
        (
            "dialogs.settings.proofingInstallPickAff",
            &[("dic", "sv.dic")][..],
            "sv.dic",
        ),
    ];
    for (key, args, expected_sub) in checks {
        let formatted = cat
            .format(key, args)
            .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
        assert!(
            formatted.contains(expected_sub) && !formatted.contains('{'),
            "{key} bad formatting in {locale:?}: `{formatted}`"
        );
    }
}

mod desktop_keys_sorted;
mod m15_task5_keys;
mod m16_desktop_keys;
mod m18_task2_image;
mod m19_desktop_keys;
mod master_conversion_keys;

fn localized_keys() -> &'static [(&'static str, &'static str)] {
    super::generated::entries(Locale::En.bcp47_tag())
}
