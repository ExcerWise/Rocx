use super::{
    Catalog, I18nError, Locale, TextDirection, catalog, cldr_plural_category, interpolate_template,
};
use crate::desktop_keys::DESKTOP_EN_KEYS;
use crate::limits::{MAX_INTERPOLATED_BYTES, MAX_INTERPOLATION_PARAMS};

#[test]
fn partial_null_entries_fall_back_to_english_and_desktop_keys() {
    let partial = r#"{
            "_lang": "fr",
            "_dir": "ltr",
            "toolbar": {
                "open": null,
                "save": "Enregistrer personnalisé"
            }
        }"#;
    let cat = Catalog::from_json_str(Locale::Fr, partial).expect("partial catalog parses");
    assert_eq!(cat.imported_key_count(), 2);
    assert_eq!(cat.get("_lang"), None);
    assert_eq!(cat.get("_dir"), None);
    assert_eq!(cat.get("toolbar.open"), Some("Open"));
    assert_eq!(cat.get("toolbar.save"), Some("Enregistrer personnalisé"));
    assert_eq!(
        cat.get("desktop.chromeModeModern"),
        catalog(Locale::Fr).get("desktop.chromeModeModern")
    );
    assert_eq!(
        cat.translate("desktop.chromeModeClassic"),
        catalog(Locale::Fr).translate("desktop.chromeModeClassic")
    );
}

#[test]
fn desktop_keys_do_not_collide_with_imported_keys() {
    let en = catalog(Locale::En);
    let imported: std::collections::BTreeSet<&str> = en.imported_keys().collect();
    for (desk_key, _) in DESKTOP_EN_KEYS {
        assert!(
            !imported.contains(desk_key),
            "desktop key `{desk_key}` collides with imported key"
        );
    }
}

#[test]
fn plural_templates_format_across_locales() {
    let catalog_cases = [
        (
            Locale::En,
            "navigation.find.total",
            "total",
            "1",
            "1 result",
        ),
        (
            Locale::En,
            "navigation.find.total",
            "total",
            "5",
            "5 results",
        ),
        (
            Locale::Ar,
            "navigation.find.total",
            "total",
            "0",
            "لا توجد نتائج",
        ),
        (Locale::Ar, "navigation.find.total", "total", "5", "5 نتائج"),
        (
            Locale::He,
            "collaboration.moreParticipants",
            "count",
            "1",
            "עוד אדם אחד",
        ),
        (
            Locale::He,
            "collaboration.moreParticipants",
            "count",
            "2",
            "עוד שני אנשים",
        ),
        (
            Locale::He,
            "collaboration.moreParticipants",
            "count",
            "5",
            "עוד 5 אנשים",
        ),
        (
            Locale::He,
            "compareDocuments.recorded",
            "count",
            "2",
            "ההשוואה רשמה שני שינויים.",
        ),
        (
            Locale::Hi,
            "compareDocuments.recorded",
            "count",
            "0",
            "तुलना ने 0 परिवर्तन दर्ज किया।",
        ),
        (
            Locale::Hi,
            "compareDocuments.recorded",
            "count",
            "1",
            "तुलना ने 1 परिवर्तन दर्ज किया।",
        ),
        (
            Locale::Hi,
            "compareDocuments.recorded",
            "count",
            "2",
            "तुलना ने 2 परिवर्तन दर्ज किए।",
        ),
        (
            Locale::Tr,
            "collaboration.moreParticipants",
            "count",
            "1",
            "1 kişi daha",
        ),
        (
            Locale::Tr,
            "collaboration.moreParticipants",
            "count",
            "2",
            "2 kişi daha",
        ),
        (
            Locale::Ru,
            "navigation.find.total",
            "total",
            "21",
            "21 совпадение",
        ),
        (
            Locale::Ru,
            "navigation.find.total",
            "total",
            "25",
            "25 совпадений",
        ),
        (
            Locale::Ko,
            "navigation.find.total",
            "total",
            "1",
            "1개 결과",
        ),
        (
            Locale::Ko,
            "navigation.find.total",
            "total",
            "5",
            "5개 결과",
        ),
    ];
    for (locale, key, var, count, expected) in catalog_cases {
        let formatted = catalog(locale)
            .format(key, &[(var, count)])
            .unwrap_or_else(|err| panic!("plural format failed for {locale:?}/{key}: {err}"));
        assert_eq!(formatted, expected, "{locale:?} {key} count={count}");
    }

    assert_eq!(catalog(Locale::Ar).direction(), TextDirection::Rtl);
    assert_eq!(catalog(Locale::He).direction(), TextDirection::Rtl);
    assert_eq!(
        catalog(Locale::En)
            .format("navigation.find.total", &[])
            .expect("missing count stays literal"),
        "{total, plural, one {# result} other {# results}}"
    );

    let category_cases = [
        (Locale::He, 1, "one"),
        (Locale::He, 2, "two"),
        (Locale::He, 5, "other"),
        (Locale::Hi, 0, "one"),
        (Locale::Hi, 1, "one"),
        (Locale::Hi, 2, "other"),
        (Locale::Tr, 1, "one"),
        (Locale::Tr, 2, "other"),
        (Locale::Ko, 0, "other"),
        (Locale::Ko, 1, "other"),
        (Locale::Ko, 5, "other"),
    ];
    for (locale, count, expected_cat) in category_cases {
        assert_eq!(cldr_plural_category(locale, count), expected_cat);
    }

    for (count, expected) in [("1", "1 dosya"), ("2", "2 dosyalar")] {
        let formatted = interpolate_template(
            "{count, plural, one {# dosya} other {# dosyalar}}",
            Locale::Tr,
            &[("count", count)],
            MAX_INTERPOLATED_BYTES,
        )
        .expect("tr custom plural");
        assert_eq!(formatted, expected);
    }
}

#[test]
fn nested_placeholders_in_plural_branches_are_balanced_non_recursive_and_bounded() {
    let template = "{count, plural, one {# item in {folder}} other {# items in {folder}}}";

    let singular = interpolate_template(
        template,
        Locale::En,
        &[
            ("count", "1"),
            ("folder", "{other} #tag"),
            ("other", "MUST_NOT_EXPAND"),
        ],
        MAX_INTERPOLATED_BYTES,
    )
    .expect("nested placeholder in singular branch");
    assert_eq!(singular, "1 item in {other} #tag");

    let plural = interpolate_template(
        template,
        Locale::En,
        &[("count", "3"), ("folder", "Inbox")],
        MAX_INTERPOLATED_BYTES,
    )
    .expect("nested placeholder in plural branch");
    assert_eq!(plural, "3 items in Inbox");

    let he_nested = interpolate_template(
            "{count, plural, one {# קובץ ב-{folder}} two {שני קבצים ב-{folder}} other {# קבצים ב-{folder}}}",
            Locale::He,
            &[("count", "2"), ("folder", "מסמכים")],
            MAX_INTERPOLATED_BYTES,
        )
        .expect("hebrew two branch with nested placeholder");
    assert_eq!(he_nested, "שני קבצים ב-מסמכים");

    let deep_plural = format!(
        "{}ok{}",
        "{a, plural, one {".repeat(10),
        "} other {x}}".repeat(10)
    );
    let deep_out = interpolate_template(
        &deep_plural,
        Locale::En,
        &[("a", "1")],
        MAX_INTERPOLATED_BYTES,
    )
    .expect("excessive plural nesting stays bounded and literal");
    assert!(deep_out.contains("ok"));

    let hash_flood = format!("{{count, plural, other {{{}}}}}", "#".repeat(1_000));
    let min_str = i64::MIN.to_string();
    let err = interpolate_template(
        &hash_flood,
        Locale::En,
        &[("count", &min_str)],
        MAX_INTERPOLATED_BYTES,
    );
    assert!(matches!(err, Err(I18nError::LimitExceeded(_))));
}

#[test]
fn invalid_catalog_and_param_limits_return_errors() {
    let bad_json = Catalog::from_json_str(Locale::En, "[1, 2, 3]");
    assert!(matches!(bad_json, Err(I18nError::InvalidCatalog { .. })));

    let bad_leaf = Catalog::from_json_str(Locale::En, r#"{"a": 42}"#);
    assert!(matches!(bad_leaf, Err(I18nError::InvalidCatalog { .. })));

    let en = catalog(Locale::En);
    assert_eq!(
        en.format(
            "colorPicker.lighterPercent",
            &[("color", "Blue"), ("percent", "20")]
        )
        .expect("multi param"),
        "Blue, lighter 20%"
    );
    assert_eq!(MAX_INTERPOLATION_PARAMS, 64);
}

#[test]
fn odt_save_and_export_keys_resolve_cleanly_across_all_locales() {
    const ODT_KEYS: &[&str] = &[
        "odtSave.body",
        "odtSave.continueNote",
        "odtSave.loss.advancedReviewAndTracking",
        "odtSave.loss.advancedSectionAndFieldFeatures",
        "odtSave.loss.contentControlsAndForms",
        "odtSave.loss.documentProtectionAndTemplates",
        "odtSave.loss.drawingsAndShapes",
        "odtSave.loss.embeddedObjectsAndMacros",
        "odtSave.loss.mathEquations",
        "odtSave.saveAsDocx",
        "odtSave.saveAsOdt",
        "odtSave.savedStrippedBanner",
        "odtSave.title",
        "toolbar.exportOdt",
    ];

    for locale in Locale::ALL {
        let cat = catalog(locale);
        for key in ODT_KEYS {
            let resolved = cat.translate(key);
            assert!(
                !resolved.starts_with("??") && !resolved.trim().is_empty(),
                "key `{key}` failed to resolve in locale {}",
                locale.bcp47_tag()
            );
        }
        let body = cat
            .format("odtSave.body", &[("name", "report.docx")])
            .expect("format odtSave.body");
        assert!(
            body.contains("report.docx"),
            "formatted odtSave.body missing name in locale {}",
            locale.bcp47_tag()
        );
    }
}

#[test]
fn eu_region_matching_and_persistence() {
    for (tag, locale) in [
        ("pt", Locale::PtPt),
        ("pt_PT.UTF-8", Locale::PtPt),
        ("pt-BR", Locale::PtBr),
        ("pt-Latn-BR", Locale::PtBr),
        ("nl-BE", Locale::Nl),
        ("sv-FI", Locale::Sv),
        ("ga-IE", Locale::Ga),
    ] {
        assert_eq!(Locale::from_bcp47(tag), locale);
    }
    assert_eq!(serde_json::to_string(&Locale::PtBr).unwrap(), r#""PtBr""#);
    for locale in Locale::choices() {
        let saved = serde_json::to_string(&locale).unwrap();
        assert_eq!(serde_json::from_str::<Locale>(&saved).unwrap(), locale);
        assert!(!locale.native_name().is_empty());
    }
}

#[test]
fn eu_integer_plural_categories() {
    for (locale, count, category) in [
        (Locale::Ga, 7, "many"),
        (Locale::Sl, 102, "two"),
        (Locale::Mt, 0, "few"),
        (Locale::Hr, 12, "other"),
        (Locale::Lv, 11, "zero"),
        (Locale::Lt, 22, "few"),
        (Locale::Ro, 101, "few"),
        (Locale::Sk, 3, "few"),
        (Locale::PtPt, 0, "other"),
        (Locale::PtBr, 0, "one"),
    ] {
        assert_eq!(cldr_plural_category(locale, count), category);
    }
}

#[test]
fn shipped_plural_messages_render_at_category_boundaries() {
    for locale in Locale::ALL {
        let messages = catalog(locale);
        for key in catalog(Locale::En).keys() {
            if !catalog(Locale::En).get(key).unwrap().contains(", plural,") {
                continue;
            }
            for number in ["0", "1", "2", "3", "5", "7", "11", "21", "101", "102"] {
                let output = messages
                    .format(key, &[("count", number), ("total", number)])
                    .unwrap();
                assert!(
                    !output.trim().is_empty() && !output.contains(['{', '}', '#']),
                    "{locale} {key} {number}: {output}"
                );
            }
        }
    }
}
