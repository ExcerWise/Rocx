use std::collections::BTreeSet;

use rocx_contracts::EngineError;

use crate::{
    DESKTOP_EN_KEYS, I18nError, Locale, LocaleOverlay, MAX_CATALOG_KEYS, MAX_INTERPOLATED_BYTES,
    MAX_INTERPOLATION_PARAMS, MAX_KEY_BYTES, MAX_LOCALE_JSON_DEPTH, MAX_PLACEHOLDER_VALUE_BYTES,
    TextDirection, catalog, desktop_key_count,
};

fn extract_placeholder_vars(template: &str) -> BTreeSet<String> {
    let mut vars = BTreeSet::new();
    let bytes = template.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'{' {
            let mut depth = 1usize;
            let mut end = idx + 1;
            while end < bytes.len() && depth > 0 {
                match bytes[end] {
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    _ => {}
                }
                end += 1;
            }
            if depth == 0 {
                let inner = &template[idx + 1..end - 1];
                let var = inner.split(',').next().unwrap_or("").trim();
                if !var.is_empty() {
                    vars.insert(var.to_owned());
                }
                idx = end;
                continue;
            }
        }
        idx += 1;
    }
    vars
}

#[test]
fn all_locales_parse_with_zero_missing_keys_and_matching_placeholders() {
    assert_eq!(Locale::ALL.len(), 34);
    assert_eq!(desktop_key_count(), DESKTOP_EN_KEYS.len());

    let en = catalog(Locale::En);
    assert_eq!(en.imported_key_count(), 1_262);

    let en_keys: Vec<&str> = en.keys().collect();
    assert_eq!(en_keys.len(), 1_262 + desktop_key_count());

    for locale in Locale::ALL {
        let cat = catalog(locale);
        assert_eq!(cat.locale(), locale);
        assert_eq!(cat.imported_key_count(), 1_262);
        assert_eq!(cat.get("_lang"), None);
        assert_eq!(cat.get("_dir"), None);

        let locale_keys: Vec<&str> = cat.keys().collect();
        assert_eq!(locale_keys, en_keys);

        for key in &en_keys {
            let value = cat
                .get(key)
                .unwrap_or_else(|| panic!("missing key `{key}` in locale {locale:?}"));
            assert!(
                !value.is_empty(),
                "empty value for key `{key}` in locale {locale:?}"
            );
            let en_value = en.get(key).expect("en key exists");
            assert_eq!(
                extract_placeholder_vars(value),
                extract_placeholder_vars(en_value),
                "placeholder parity mismatch for `{key}` in locale {locale:?}"
            );
        }

        for (desk_key, _) in DESKTOP_EN_KEYS {
            let value = cat
                .get(desk_key)
                .unwrap_or_else(|| panic!("missing desktop key `{desk_key}`"));
            assert!(!value.is_empty());
        }
    }

    assert_eq!(catalog(Locale::Ko).get("toolbar.save"), Some("저장"));
    assert_eq!(
        catalog(Locale::Ko).get("desktop.masterDocument"),
        Some("마스터 문서")
    );
}

#[test]
fn rtl_locales_and_bcp47_normalization() {
    for locale in Locale::ALL {
        let expected_dir = match locale {
            Locale::Ar | Locale::He => TextDirection::Rtl,
            _ => TextDirection::Ltr,
        };
        assert_eq!(locale.direction(), expected_dir);
        assert_eq!(catalog(locale).direction(), expected_dir);
        assert_eq!(Locale::from_bcp47(locale.bcp47_tag()), locale);
    }

    let cases = [
        ("pt_BR", Locale::PtBr),
        ("pt_BR.UTF-8", Locale::PtBr),
        ("de_DE.UTF-8@euro", Locale::De),
        ("he_IL.ISO-8859-8@modern", Locale::He),
        ("fr@euro", Locale::Fr),
        ("zh-Hans-CN", Locale::ZhCn),
        ("fr-CA", Locale::Fr),
        ("HE-IL", Locale::He),
        ("iw-IL", Locale::He),
        ("in-ID", Locale::Id),
        ("in", Locale::Id),
        ("ar-EG", Locale::Ar),
        ("ko", Locale::Ko),
        ("ko-KR", Locale::Ko),
        ("ko_KR.UTF-8", Locale::Ko),
        ("ko-Hang-KR", Locale::Ko),
        ("", Locale::En),
        ("   ", Locale::En),
        (".UTF-8", Locale::En),
        ("@euro", Locale::En),
        ("fr.", Locale::En),
        ("fr@", Locale::En),
        ("de_DE@euro.bad", Locale::En),
        ("xx-Unknown", Locale::En),
        ("fr/../evil", Locale::En),
    ];
    for (tag, expected) in cases {
        assert_eq!(Locale::from_bcp47(tag), expected, "tag={tag:?}");
    }
}

#[test]
fn interpolation_is_non_recursive_and_bounded() {
    let en = catalog(Locale::En);

    let non_recursive = en
        .format(
            "toolbar.exportFailed",
            &[("message", "{other}"), ("other", "MUST_NOT_EXPAND")],
        )
        .expect("non-recursive interpolation succeeds");
    assert_eq!(non_recursive, "Export failed: {other}");

    assert_eq!(en.get("missing.key"), None);
    assert_eq!(en.translate("missing.key"), "??missing.key??");
    assert_eq!(
        en.format("missing.key", &[("message", "ignored")])
            .expect("missing key returns sentinel"),
        "??missing.key??"
    );

    assert_eq!(
        en.format("toolbar.exportFailed", &[])
            .expect("missing param stays literal"),
        "Export failed: {message}"
    );

    let oversized_val = "x".repeat(MAX_PLACEHOLDER_VALUE_BYTES + 1);
    assert!(matches!(
        en.format("toolbar.exportFailed", &[("message", &oversized_val)]),
        Err(I18nError::LimitExceeded(_))
    ));

    let too_many_params: Vec<(&str, &str)> = vec![("k", "v"); MAX_INTERPOLATION_PARAMS + 1];
    assert!(matches!(
        en.format("toolbar.exportFailed", &too_many_params),
        Err(I18nError::LimitExceeded(_))
    ));

    let chunk = "a".repeat(MAX_PLACEHOLDER_VALUE_BYTES);
    let template_output_err = crate::catalog::interpolate_template(
        "{a}{a}{a}{a}{a}",
        Locale::En,
        &[("a", &chunk)],
        MAX_INTERPOLATED_BYTES,
    );
    assert!(matches!(
        template_output_err,
        Err(I18nError::LimitExceeded(_))
    ));

    let engine_err = EngineError::from(I18nError::LimitExceeded("too big".into()));
    assert!(matches!(engine_err, EngineError::ResourceLimitExceeded(_)));
}

#[test]
fn m7_review_compare_and_version_history_keys_are_localized() {
    const M7_KEYS: &[&str] = &[
        "ribbon.tabs.review",
        "ribbon.groups.proofing",
        "ribbon.groups.comments",
        "ribbon.groups.tracking",
        "ribbon.groups.changes",
        "ribbon.groups.compare",
        "ribbon.groups.history",
        "classicMenu.review",
        "classicToolbar.reviewing",
        "review.trackChanges",
        "review.showMarkup",
        "review.reviewingPane",
        "review.acceptAndNext",
        "review.rejectAndNext",
        "review.showComments",
        "review.showInsertionsDeletions",
        "review.showFormatting",
        "review.reviewers",
        "comments.newComment",
        "comments.previous",
        "comments.next",
        "compare.title",
        "compare.originalDocument",
        "compare.revisedDocument",
        "compare.runCompare",
        "compare.identicalDocuments",
        "versionHistory.title",
        "versionHistory.saveNamed",
        "versionHistory.rename",
        "versionHistory.pin",
        "versionHistory.unpin",
        "versionHistory.delete",
        "versionHistory.compareWithCurrent",
        "versionHistory.restoreAsCopy",
        "versionHistory.restoreIntoCurrent",
        "versionHistory.empty",
        "versionHistory.autoSave",
        "versionHistory.preRestore",
        "versionHistory.namedVersion",
        "disabledReason.noVersionHistory",
        "disabledReason.noComments",
    ];
    assert_eq!(M7_KEYS.len(), 41);

    let en = catalog(Locale::En);
    for key in M7_KEYS {
        let en_val = en
            .get(key)
            .unwrap_or_else(|| panic!("missing en key `{key}`"));
        assert!(!en_val.trim().is_empty(), "empty en key `{key}`");
        for locale in Locale::ALL {
            let val = catalog(locale)
                .get(key)
                .unwrap_or_else(|| panic!("missing `{key}` in {locale:?}"));
            assert!(!val.trim().is_empty(), "empty `{key}` in {locale:?}");
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(
                    val, en_val,
                    "untranslated English stub for `{key}` in {locale:?}"
                );
            }
        }
    }
}

#[test]
fn m8_compare_and_version_dialog_keys_are_localized() {
    const M8_KEYS: &[&str] = &[
        "compare.compareTables",
        "compare.compareHeadersFooters",
        "compare.compareNotes",
        "versionHistory.labelPlaceholder",
        "versionHistory.labelInvalid",
        "versionHistory.restoredNotice",
    ];
    let en = catalog(Locale::En);
    for key in M8_KEYS {
        let en_val = en
            .get(key)
            .unwrap_or_else(|| panic!("missing en key `{key}`"));
        assert!(!en_val.trim().is_empty(), "empty en key `{key}`");
        for locale in Locale::ALL {
            let val = catalog(locale)
                .get(key)
                .unwrap_or_else(|| panic!("missing `{key}` in {locale:?}"));
            assert!(!val.trim().is_empty(), "empty `{key}` in {locale:?}");
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(
                    val, en_val,
                    "untranslated English stub for `{key}` in {locale:?}"
                );
            }
        }
    }
}

#[test]
fn locale_overlay_overrides_interpolates_and_enforces_bounds() {
    let base = catalog(Locale::En);
    let sample_key = base
        .keys()
        .find(|k| base.get(k).is_some_and(|v| !v.contains('{')))
        .expect("plain base key")
        .to_owned();
    let untouched_key = base
        .keys()
        .find(|k| *k != sample_key && base.get(k).is_some())
        .expect("untouched base key")
        .to_owned();

    let json = format!(r#"{{ "_dir": "rtl", "{sample_key}": "Enterprise Override {{name}}" }}"#);
    let overlay = LocaleOverlay::from_json_str(&json).expect("valid overlay JSON");
    assert_eq!(overlay.direction(), Some(TextDirection::Rtl));
    assert_eq!(overlay.len(), 1);
    assert!(!overlay.is_empty());

    assert_eq!(
        base.lookup_with_overlay(&sample_key, Some(&overlay)),
        Some("Enterprise Override {name}")
    );
    assert_eq!(
        base.lookup_with_overlay(&untouched_key, Some(&overlay)),
        base.get(&untouched_key)
    );
    assert_eq!(
        base.format_with_overlay(&sample_key, &[("name", "Acme")], Some(&overlay))
            .expect("overlay interpolation"),
        "Enterprise Override Acme"
    );

    // Rejects invalid _dir and non-string leaf values.
    assert!(matches!(
        LocaleOverlay::from_json_str(r#"{"_dir": "diagonal"}"#),
        Err(I18nError::InvalidCatalog { .. })
    ));
    assert!(matches!(
        LocaleOverlay::from_json_str(r#"{"k": 123}"#),
        Err(I18nError::InvalidCatalog { .. })
    ));

    // Rejects deep JSON beyond MAX_LOCALE_JSON_DEPTH.
    let mut deep = "\"leaf\"".to_owned();
    for _ in 0..=MAX_LOCALE_JSON_DEPTH {
        deep = format!("{{\"nested\": {deep}}}");
    }
    assert!(matches!(
        LocaleOverlay::from_json_str(&deep),
        Err(I18nError::InvalidCatalog { .. })
    ));

    // Rejects oversized key and capacity overflow.
    let mut bounded = LocaleOverlay::new().with_direction(TextDirection::Ltr);
    assert_eq!(bounded.direction(), Some(TextDirection::Ltr));
    let long_key = "k".repeat(MAX_KEY_BYTES + 1);
    assert!(matches!(
        bounded.insert(long_key, "ok"),
        Err(I18nError::LimitExceeded(_))
    ));
    for idx in 0..MAX_CATALOG_KEYS {
        bounded
            .insert(format!("k{idx}"), "v")
            .expect("within MAX_CATALOG_KEYS");
    }
    assert!(matches!(
        bounded.insert("overflow", "v"),
        Err(I18nError::LimitExceeded(_))
    ));
}

#[test]
fn runtime_locale_overlay_applies_to_translate_format_and_effective_direction() {
    use std::sync::{Arc, Mutex};

    use crate::{
        clear_all_runtime_locale_overlays, clear_runtime_locale_overlay, runtime_locale_overlay,
        set_runtime_locale_overlay,
    };

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            clear_all_runtime_locale_overlays();
        }
    }

    let _lock = TEST_LOCK.lock().expect("lock runtime overlay test");
    let _guard = Guard;

    let base = catalog(Locale::Fr);
    let plain_key = base
        .keys()
        .find(|k| base.get(k).is_some_and(|v| !v.contains('{')))
        .expect("plain key")
        .to_owned();
    let untouched_key = base
        .keys()
        .find(|k| *k != plain_key && base.get(k).is_some())
        .expect("untouched key")
        .to_owned();
    let original = base.translate(&plain_key);
    let untouched_original = base.translate(&untouched_key);
    assert_eq!(base.effective_direction(), TextDirection::Ltr);

    let mut overlay = LocaleOverlay::new().with_direction(TextDirection::Rtl);
    overlay
        .insert(&plain_key, "Libelle {org}")
        .expect("insert override");
    set_runtime_locale_overlay(Locale::Fr, Arc::new(overlay));

    assert!(runtime_locale_overlay(Locale::Fr).is_some());
    assert_eq!(base.effective_direction(), TextDirection::Rtl);
    assert_eq!(base.translate(&plain_key), "Libelle {org}");
    assert_eq!(
        base.format(&plain_key, &[("org", "Acme")]).expect("format"),
        "Libelle Acme"
    );
    assert_eq!(base.translate(&untouched_key), untouched_original);

    clear_runtime_locale_overlay(Locale::Fr);
    assert!(runtime_locale_overlay(Locale::Fr).is_none());
    assert_eq!(base.effective_direction(), TextDirection::Ltr);
    assert_eq!(base.translate(&plain_key), original);
}

// Product names, units and cognates can be spelled identically. Match both
// the specific message and language, so a new English copy still fails.
pub(crate) fn shared_term(locale: Locale, key: &str) -> bool {
    use std::collections::BTreeMap;
    use std::sync::LazyLock;
    static TERMS: LazyLock<BTreeMap<String, Vec<String>>> =
        LazyLock::new(|| serde_json::from_str(include_str!("../shared-terms.json")).unwrap());
    if key.starts_with("languageName.") {
        return true;
    }
    TERMS
        .get(key)
        .is_some_and(|tags| tags.iter().any(|tag| tag == locale.bcp47_tag()))
}

#[test]
fn page_setup_and_template_commands_are_translated() {
    let english = catalog(Locale::En);
    for locale in Locale::ALL.into_iter().filter(|loc| *loc != Locale::En) {
        for key in [
            "dialogs.pageSetup.columnsSection",
            "dialogs.pageSetup.margins",
            "desktop.fileNewFromTemplate",
        ] {
            let text = catalog(locale).get(key).expect("registered message");
            assert_ne!(Some(text), english.get(key), "{locale}: {key}");
        }
    }
}

#[test]
fn parse_cli_tag_validates_and_normalizes_locale_flags() {
    assert_eq!(Locale::parse_cli_tag("de-DE"), Some(Locale::De));
    assert_eq!(
        Locale::parse_cli_tag("  pt_BR.UTF-8@euro  "),
        Some(Locale::PtBr)
    );
    assert_eq!(Locale::parse_cli_tag("zz-ZZ"), Some(Locale::En));
    assert_eq!(Locale::parse_cli_tag(""), None);
    assert_eq!(Locale::parse_cli_tag("   "), None);
    assert_eq!(Locale::parse_cli_tag("../en"), None);
    assert_eq!(Locale::parse_cli_tag("en/US"), None);
    assert_eq!(Locale::parse_cli_tag("en US"), None);
    assert_eq!(Locale::parse_cli_tag("en\0"), None);
}

#[test]
fn top_level_menus_and_ribbon_tabs_are_unique_and_capitalized() {
    const CORE_RIBBON_TABS: &[&str] = &[
        "ribbon.file",
        "ribbon.home",
        "ribbon.insert",
        "ribbon.design",
        "ribbon.layout",
        "ribbon.references",
        "ribbon.tabs.review",
        "classicMenu.tools",
        "ribbon.view",
    ];
    const CONTEXTUAL_RIBBON_TABS: &[&str] = &[
        "ribbon.tableTools",
        "ribbon.pictureTools",
        "desktop.headerAndFooter",
        "ribbon.equationTools",
        "ribbon.shapeFormat",
    ];
    const CLASSIC_MENUS: &[&str] = &[
        "classicMenu.file",
        "classicMenu.edit",
        "classicMenu.view",
        "classicMenu.insert",
        "classicMenu.format",
        "classicMenu.table",
        "classicMenu.tools",
        "classicMenu.review",
        "classicMenu.window",
        "classicMenu.help",
    ];

    let assert_capitalized = |locale: Locale, key: &str, value: &str| {
        if let Some(first) = value.chars().find(|ch| *ch != '&' && !ch.is_whitespace()) {
            assert!(
                !first.is_lowercase(),
                "lowercase initial letter for `{key}` in {locale:?}: {value:?}"
            );
        }
    };

    for locale in Locale::ALL {
        let cat = catalog(locale);

        let mut seen_ribbon = BTreeSet::new();
        for key in CORE_RIBBON_TABS {
            let value = cat.get(key).expect("ribbon tab key exists");
            assert_capitalized(locale, key, value);
            let normalized = value.replace('&', "").trim().to_lowercase();
            assert!(
                seen_ribbon.insert(normalized),
                "duplicate core Ribbon tab label `{value}` ({key}) in {locale:?}"
            );
        }

        for key in CONTEXTUAL_RIBBON_TABS {
            let value = cat.get(key).expect("contextual tab key exists");
            assert_capitalized(locale, key, value);
        }

        let mut seen_classic = BTreeSet::new();
        for key in CLASSIC_MENUS {
            let value = cat.get(key).expect("classic menu key exists");
            assert_capitalized(locale, key, value);
            let normalized = value.replace('&', "").trim().to_lowercase();
            assert!(
                seen_classic.insert(normalized),
                "duplicate Classic menu label `{value}` ({key}) in {locale:?}"
            );
        }

        assert_ne!(
            cat.get("desktop.showGroup").map(str::to_lowercase),
            cat.get("desktop.appearanceGroup").map(str::to_lowercase),
            "View tab Show and Appearance group labels must differ in {locale:?}"
        );
        assert_ne!(
            cat.get("desktop.footnotes").map(str::to_lowercase),
            cat.get("ribbon.groups.captions").map(str::to_lowercase),
            "References tab Footnotes and Captions group labels must differ in {locale:?}"
        );
    }
}
