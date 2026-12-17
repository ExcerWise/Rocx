use super::*;

#[test]
fn m18_task2_image_keys_exist_across_all_locales() {
    const TASK2_KEYS: &[&str] = &[
        "dialogs.compressImage.applySelected",
        "dialogs.compressImage.customPpi",
        "dialogs.compressImage.email96",
        "dialogs.compressImage.formatAuto",
        "dialogs.compressImage.noSavings",
        "dialogs.compressImage.previewSavings",
        "dialogs.compressImage.print220",
        "dialogs.compressImage.quality",
        "dialogs.compressImage.scope",
        "dialogs.compressImage.web150",
        "picture.brightness",
        "picture.contrast",
        "picture.gamma",
        "picture.modeBlackWhite",
        "picture.modeGrayscale",
        "picture.modeInvert",
        "picture.modeNormal",
        "picture.modeSepia",
        "picture.modeWashout",
        "picture.saturation",
    ];
    for &key in TASK2_KEYS {
        let en = lookup_desktop_key(key).expect("en key present");
        assert!(!en.trim().is_empty());
        for locale in Locale::ALL {
            let loc = lookup_desktop_key_for_locale(locale, key).expect("locale key present");
            assert!(!loc.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(loc));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn jxl_compression_keys_exist_across_all_locales() {
    const JXL_KEYS: &[&str] = &[
        "dialogs.compressImage.jxlQuality",
        "dialogs.compressImage.jxlRate",
        "dialogs.compressImage.rateBalanced",
        "dialogs.compressImage.rateCompact",
        "dialogs.compressImage.rateHigh",
        "dialogs.compressImage.rateLossless",
    ];
    for &key in JXL_KEYS {
        let en = lookup_desktop_key(key).expect("en key present");
        assert!(!en.trim().is_empty());
        for locale in Locale::ALL {
            let loc = lookup_desktop_key_for_locale(locale, key).expect("locale key present");
            assert!(!loc.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(loc));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m18_task4_shape_keys_exist_across_all_locales() {
    const TASK4_KEYS: &[&str] = &[
        "dialogs.insertShape.catArrows",
        "dialogs.insertShape.catBasic",
        "dialogs.insertShape.catCallouts",
        "dialogs.insertShape.colorPresets",
        "dialogs.shapeProperties.bodyText",
        "dialogs.shapeProperties.chainLinked",
        "dialogs.shapeProperties.chainStandalone",
        "dialogs.shapeProperties.internalMargins",
        "dialogs.shapeProperties.linkTarget",
        "dialogs.shapeProperties.noTargets",
        "dialogs.shapeProperties.title",
        "dialogs.shapeProperties.unlink",
        "shape.editText",
        "shape.linkTextBox",
        "shape.stylesGroup",
        "shape.unlinkTextBox",
    ];
    for &key in TASK4_KEYS {
        let en = lookup_desktop_key(key).expect("en key present");
        assert!(!en.trim().is_empty());
        for locale in Locale::ALL {
            let loc = lookup_desktop_key_for_locale(locale, key).expect("locale key present");
            assert!(!loc.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(loc));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m18_fix1_shape_preset_and_resize_keys_exist_across_all_locales() {
    const FIX1_KEYS: &[&str] = &[
        "dialogs.insertShape.presetChevron",
        "dialogs.insertShape.presetCloudCallout",
        "dialogs.insertShape.presetDiamond",
        "dialogs.insertShape.presetDownArrow",
        "dialogs.insertShape.presetEllipse",
        "dialogs.insertShape.presetHeart",
        "dialogs.insertShape.presetHexagon",
        "dialogs.insertShape.presetLeftArrow",
        "dialogs.insertShape.presetLeftRightArrow",
        "dialogs.insertShape.presetLine",
        "dialogs.insertShape.presetOctagon",
        "dialogs.insertShape.presetParallelogram",
        "dialogs.insertShape.presetPentagon",
        "dialogs.insertShape.presetPlus",
        "dialogs.insertShape.presetRect",
        "dialogs.insertShape.presetRightArrow",
        "dialogs.insertShape.presetRoundRect",
        "dialogs.insertShape.presetRtTriangle",
        "dialogs.insertShape.presetStar5",
        "dialogs.insertShape.presetTrapezoid",
        "dialogs.insertShape.presetTriangle",
        "dialogs.insertShape.presetUpArrow",
        "dialogs.insertShape.presetUpDownArrow",
        "dialogs.insertShape.presetWedgeRectCallout",
        "dialogs.shapeProperties.chainBodyHint",
        "dialogs.shapeResize.title",
    ];
    for pair in FIX1_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "FIX1_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in FIX1_KEYS {
        let en = lookup_desktop_key(key).unwrap_or_else(|| panic!("missing EN key `{key}`"));
        assert!(!en.trim().is_empty(), "empty EN `{key}`");
        for locale in Locale::ALL {
            let loc = lookup_desktop_key_for_locale(locale, key)
                .unwrap_or_else(|| panic!("missing `{key}` for {locale:?}"));
            assert!(!loc.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(loc));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m18_task5_smartart_keys_exist_across_all_locales() {
    const TASK5_KEYS: &[&str] = &[
        "dialogs.smartArt.addChild",
        "dialogs.smartArt.addSibling",
        "dialogs.smartArt.colorPalette",
        "dialogs.smartArt.deleteNode",
        "dialogs.smartArt.demote",
        "dialogs.smartArt.editTitle",
        "dialogs.smartArt.layout",
        "dialogs.smartArt.layoutChevronProcess",
        "dialogs.smartArt.layoutCycle",
        "dialogs.smartArt.layoutHierarchy",
        "dialogs.smartArt.layoutList",
        "dialogs.smartArt.layoutMatrix",
        "dialogs.smartArt.layoutOrgChart",
        "dialogs.smartArt.layoutPictureAccentList",
        "dialogs.smartArt.layoutProcess",
        "dialogs.smartArt.layoutPyramid",
        "dialogs.smartArt.layoutRadialVenn",
        "dialogs.smartArt.layoutVerticalTimeline",
        "dialogs.smartArt.moveDown",
        "dialogs.smartArt.moveUp",
        "dialogs.smartArt.nodeLabel",
        "dialogs.smartArt.nodesHeading",
        "dialogs.smartArt.paletteAccent1",
        "dialogs.smartArt.paletteAccent2",
        "dialogs.smartArt.paletteAccent3",
        "dialogs.smartArt.paletteColorful",
        "dialogs.smartArt.paletteHighContrast",
        "dialogs.smartArt.paletteMonochrome",
        "dialogs.smartArt.preview",
        "dialogs.smartArt.promote",
        "dialogs.smartArt.title",
        "insert.smartArt",
    ];
    for pair in TASK5_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "TASK5_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in TASK5_KEYS {
        let en = lookup_desktop_key(key).unwrap_or_else(|| panic!("missing EN key `{key}`"));
        assert!(!en.trim().is_empty(), "empty EN `{key}`");
        for locale in Locale::ALL {
            let loc = lookup_desktop_key_for_locale(locale, key)
                .unwrap_or_else(|| panic!("missing `{key}` for {locale:?}"));
            assert!(!loc.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(loc));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn phase4_task42_smartart_layout_keys_exist_across_all_locales() {
    const TASK42_SMARTART_KEYS: &[&str] = &[
        "dialogs.smartArt.layoutChevronProcess",
        "dialogs.smartArt.layoutOrgChart",
        "dialogs.smartArt.layoutPictureAccentList",
        "dialogs.smartArt.layoutRadialVenn",
        "dialogs.smartArt.layoutVerticalTimeline",
    ];
    for &key in TASK42_SMARTART_KEYS {
        assert_m18_key_across_locales(key);
    }
}

#[test]
fn m18_task7_equation_keys_exist_across_all_locales() {
    const TASK7_EQ_KEYS: &[&str] = &[
        "dialogs.equation.accentCat",
        "dialogs.equation.arrowsCat",
        "dialogs.equation.basicMathCat",
        "dialogs.equation.bracketsCat",
        "dialogs.equation.displayMode",
        "dialogs.equation.emptyPreview",
        "dialogs.equation.fractionsCat",
        "dialogs.equation.functionsCat",
        "dialogs.equation.greekCat",
        "dialogs.equation.inlineMode",
        "dialogs.equation.insertTitle",
        "dialogs.equation.integralsCat",
        "dialogs.equation.largeOpsCat",
        "dialogs.equation.latexMode",
        "dialogs.equation.latexPlaceholder",
        "dialogs.equation.linearMode",
        "dialogs.equation.matricesCat",
        "dialogs.equation.modeLabel",
        "dialogs.equation.operatorsCat",
        "dialogs.equation.placementLabel",
        "dialogs.equation.previewHeading",
        "dialogs.equation.radicalsCat",
        "dialogs.equation.scriptsCat",
        "dialogs.equation.setsLogicCat",
        "dialogs.equation.sourceLabel",
        "dialogs.equation.structuresHeading",
        "dialogs.equation.symbolsHeading",
        "dialogs.equation.syntaxErrorOffset",
        "equation.brackets",
        "equation.integral",
        "equation.matrix",
        "equation.sum",
    ];
    for pair in TASK7_EQ_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "TASK7_EQ_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in TASK7_EQ_KEYS {
        let en = lookup_desktop_key(key).unwrap_or_else(|| panic!("missing EN key `{key}`"));
        assert!(!en.trim().is_empty(), "empty EN `{key}`");
        for locale in Locale::ALL {
            let loc = lookup_desktop_key_for_locale(locale, key)
                .unwrap_or_else(|| panic!("missing `{key}` for {locale:?}"));
            assert!(!loc.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(loc));
        }
    }
}

#[test]
fn m18_task8_barcode_keys_exist_across_all_locales() {
    const TASK8_BARCODE_KEYS: &[&str] = &[
        "dialogs.barcode.backgroundColor",
        "dialogs.barcode.code128",
        "dialogs.barcode.code39",
        "dialogs.barcode.ean13",
        "dialogs.barcode.ecHigh",
        "dialogs.barcode.ecLow",
        "dialogs.barcode.ecMedium",
        "dialogs.barcode.ecQuartile",
        "dialogs.barcode.editTitle",
        "dialogs.barcode.errorCorrection",
        "dialogs.barcode.foregroundColor",
        "dialogs.barcode.height",
        "dialogs.barcode.invalidPayload",
        "dialogs.barcode.payload",
        "dialogs.barcode.preview",
        "dialogs.barcode.qrCode",
        "dialogs.barcode.showHumanText",
        "dialogs.barcode.symbology",
        "dialogs.barcode.title",
        "dialogs.barcode.transparent",
        "dialogs.barcode.width",
        "insert.barcode",
    ];
    for pair in TASK8_BARCODE_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "TASK8_BARCODE_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in TASK8_BARCODE_KEYS {
        let en = lookup_desktop_key(key).unwrap_or_else(|| panic!("missing EN key `{key}`"));
        assert!(!en.trim().is_empty(), "empty EN `{key}`");
        let is_invariant_standard = matches!(
            key,
            "dialogs.barcode.code128" | "dialogs.barcode.code39" | "dialogs.barcode.ean13"
        );
        for locale in Locale::ALL {
            let resolved = catalog(locale)
                .get(key)
                .unwrap_or_else(|| panic!("missing `{key}` in catalog for {locale:?}"));
            assert!(!resolved.trim().is_empty(), "empty `{key}` for {locale:?}");
            if is_invariant_standard {
                assert_eq!(resolved, en);
            } else {
                let loc = lookup_desktop_key_for_locale(locale, key)
                    .unwrap_or_else(|| panic!("missing `{key}` for {locale:?}"));
                assert_eq!(resolved, loc);
                if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                    assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
                }
            }
        }
    }
}

#[test]
fn m18_task9_media_ole_keys_exist_across_all_locales() {
    const TASK9_KEYS: &[&str] = &[
        "desktop.objectSubmenu",
        "dialogs.mediaOle.allowedMediaNote",
        "dialogs.mediaOle.allowedOleNote",
        "dialogs.mediaOle.browseFile",
        "dialogs.mediaOle.browsePoster",
        "dialogs.mediaOle.displayAsIcon",
        "dialogs.mediaOle.extractButton",
        "dialogs.mediaOle.kindLabel",
        "dialogs.mediaOle.labelField",
        "dialogs.mediaOle.mediaPath",
        "dialogs.mediaOle.olePath",
        "dialogs.mediaOle.onlineUrl",
        "dialogs.mediaOle.posterPath",
        "dialogs.mediaOle.properties",
        "dialogs.mediaOle.removeButton",
        "dialogs.mediaOle.securityNotice",
        "dialogs.mediaOle.selectedEmpty",
        "dialogs.mediaOle.tabMedia",
        "dialogs.mediaOle.tabOle",
        "dialogs.mediaOle.tabOnline",
        "dialogs.mediaOle.title",
        "insert.media",
        "insert.oleObject",
    ];
    for pair in TASK9_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "TASK9_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in TASK9_KEYS {
        let en = lookup_desktop_key(key).unwrap_or_else(|| panic!("missing EN key `{key}`"));
        assert!(!en.trim().is_empty(), "empty EN `{key}`");
        for locale in Locale::ALL {
            let resolved = catalog(locale)
                .get(key)
                .unwrap_or_else(|| panic!("missing `{key}` in catalog for {locale:?}"));
            let loc = lookup_desktop_key_for_locale(locale, key)
                .unwrap_or_else(|| panic!("missing `{key}` for {locale:?}"));
            assert_eq!(resolved, loc);
            assert!(!loc.trim().is_empty(), "empty `{key}` for {locale:?}");
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m18_task11_form_and_navigator_keys_exist_across_all_locales() {
    const TASK11_KEYS: &[&str] = &[
        "dialogs.contentControl.addItem",
        "dialogs.contentControl.alias",
        "dialogs.contentControl.checkboxInitial",
        "dialogs.contentControl.dateFormat",
        "dialogs.contentControl.dateLocale",
        "dialogs.contentControl.insertTitle",
        "dialogs.contentControl.itemDisplay",
        "dialogs.contentControl.itemValue",
        "dialogs.contentControl.kind",
        "dialogs.contentControl.kindCheckbox",
        "dialogs.contentControl.kindComboBox",
        "dialogs.contentControl.kindDate",
        "dialogs.contentControl.kindDropdown",
        "dialogs.contentControl.kindPicture",
        "dialogs.contentControl.kindPlainText",
        "dialogs.contentControl.kindRichText",
        "dialogs.contentControl.listItems",
        "dialogs.contentControl.lock",
        "dialogs.contentControl.lockContentLocked",
        "dialogs.contentControl.lockSdtContentLocked",
        "dialogs.contentControl.lockSdtLocked",
        "dialogs.contentControl.lockUnlocked",
        "dialogs.contentControl.pictureAlt",
        "dialogs.contentControl.picturePath",
        "dialogs.contentControl.previewValid",
        "dialogs.contentControl.removeItem",
        "dialogs.contentControl.required",
        "dialogs.contentControl.ruleEmail",
        "dialogs.contentControl.ruleMessage",
        "dialogs.contentControl.ruleNone",
        "dialogs.contentControl.ruleNumberRange",
        "dialogs.contentControl.rulePattern",
        "dialogs.contentControl.rulePhone",
        "dialogs.contentControl.ruleRegex",
        "dialogs.contentControl.ruleZipCode",
        "dialogs.contentControl.sampleValue",
        "dialogs.contentControl.tabIndex",
        "dialogs.contentControl.tag",
        "dialogs.contentControl.updateItem",
        "dialogs.contentControl.valMax",
        "dialogs.contentControl.valMin",
        "formPicker.apply",
        "formPicker.customValue",
        "formPicker.dateInput",
        "formPicker.noItems",
        "formPicker.today",
        "forms.designMode",
        "forms.group",
        "forms.nextField",
        "forms.prevField",
        "forms.removeControl",
        "forms.validateAll",
        "forms.validateErrors",
        "forms.validatePassed",
        "navigator.equations",
        "navigator.formControls",
        "navigator.mediaOle",
        "navigator.shapes",
        "navigator.smartArt",
    ];
    for pair in TASK11_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "TASK11_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in TASK11_KEYS {
        let en = lookup_desktop_key(key).unwrap_or_else(|| panic!("missing EN key `{key}`"));
        assert!(!en.trim().is_empty(), "empty EN `{key}`");
        for locale in Locale::ALL {
            let resolved = catalog(locale)
                .get(key)
                .unwrap_or_else(|| panic!("missing `{key}` in catalog for {locale:?}"));
            let loc = lookup_desktop_key_for_locale(locale, key)
                .unwrap_or_else(|| panic!("missing `{key}` for {locale:?}"));
            assert_eq!(resolved, loc);
            assert!(!loc.trim().is_empty(), "empty `{key}` for {locale:?}");
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
    for locale in Locale::ALL {
        let cat = catalog(locale);
        let err_fmt = cat
            .format(
                "forms.validateErrors",
                &[("count", "2"), ("first", "Email")],
            )
            .unwrap_or_else(|e| panic!("forms.validateErrors format in {locale:?}: {e}"));
        assert!(err_fmt.contains('2') && err_fmt.contains("Email"));
        let ok_fmt = cat
            .format("forms.validatePassed", &[("count", "3")])
            .unwrap_or_else(|e| panic!("forms.validatePassed format in {locale:?}: {e}"));
        assert!(ok_fmt.contains('3'));
    }
}

#[test]
fn m19_task1_i18n_keys_are_complete_across_all_locales() {
    const M19_TASK1_KEYS: &[&str] = &[
        "dialogs.hyphenation.acrossPageAllow",
        "dialogs.hyphenation.acrossPageMoveLine",
        "dialogs.hyphenation.acrossPageMoveWord",
        "dialogs.hyphenation.acrossPageRule",
        "dialogs.hyphenation.autoHyphenate",
        "dialogs.hyphenation.consecutiveLimit",
        "dialogs.hyphenation.hyphenateCaps",
        "dialogs.hyphenation.minLeadingChars",
        "dialogs.hyphenation.minTrailingChars",
        "dialogs.hyphenation.minWordLength",
        "dialogs.hyphenation.suppressParagraph",
        "dialogs.hyphenation.title",
        "dialogs.hyphenation.wordSpacingDesired",
        "dialogs.hyphenation.wordSpacingEnabled",
        "dialogs.hyphenation.wordSpacingMax",
        "dialogs.hyphenation.wordSpacingMin",
        "dialogs.hyphenation.zone",
        "dialogs.settings.proofingAllowRemote",
        "dialogs.settings.proofingBundled",
        "dialogs.settings.proofingCatalogAll",
        "dialogs.settings.proofingCatalogBundleTag",
        "dialogs.settings.proofingCatalogClearSelection",
        "dialogs.settings.proofingCatalogDictionaries",
        "dialogs.settings.proofingCatalogDownload",
        "dialogs.settings.proofingCatalogDownloading",
        "dialogs.settings.proofingCatalogError",
        "dialogs.settings.proofingCatalogHeading",
        "dialogs.settings.proofingCatalogInstallSelected",
        "dialogs.settings.proofingCatalogInstalled",
        "dialogs.settings.proofingCatalogInstalledBundle",
        "dialogs.settings.proofingCatalogInstalledDict",
        "dialogs.settings.proofingCatalogInstalledThes",
        "dialogs.settings.proofingCatalogPartialInstalled",
        "dialogs.settings.proofingCatalogRemoved",
        "dialogs.settings.proofingCatalogSelectAll",
        "dialogs.settings.proofingCatalogSelectLanguages",
        "dialogs.settings.proofingCatalogSizeKb",
        "dialogs.settings.proofingCatalogSizeMb",
        "dialogs.settings.proofingCatalogThesauri",
        "dialogs.settings.proofingCheckGrammar",
        "dialogs.settings.proofingCheckSpelling",
        "dialogs.settings.proofingCheckStyle",
        "dialogs.settings.proofingDictionariesHeading",
        "dialogs.settings.proofingDownloadPacks",
        "dialogs.settings.proofingGrammarHeading",
        "dialogs.settings.proofingInstallDict",
        "dialogs.settings.proofingLanguageToolHeading",
        "dialogs.settings.proofingLtEnable",
        "dialogs.settings.proofingLtEndpoint",
        "dialogs.settings.proofingLtTest",
        "dialogs.settings.proofingLtTimeout",
        "dialogs.settings.proofingRemoveDict",
        "dialogs.settings.proofingTab",
        "dialogs.settings.proofingUser",
        "dialogs.thesaurus.antonyms",
        "dialogs.thesaurus.back",
        "dialogs.thesaurus.lookUp",
        "dialogs.thesaurus.noResults",
        "dialogs.thesaurus.replace",
        "dialogs.thesaurus.synonyms",
        "dialogs.thesaurus.title",
        "dialogs.thesaurus.wordLabel",
        "proofing.categoryGrammar",
        "proofing.categorySpelling",
        "proofing.categoryStyle",
        "proofing.grammarCheckLt",
        "proofing.grammarDisableRule",
        "proofing.grammarRule",
        "ribbon.slots.hyphenation",
        "ribbon.slots.thesaurus",
    ];
    for pair in M19_TASK1_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M19_TASK1_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M19_TASK1_KEYS {
        let en = lookup_desktop_key(key).unwrap_or_else(|| panic!("missing EN key `{key}`"));
        assert!(!en.trim().is_empty(), "empty EN `{key}`");
        for locale in Locale::ALL {
            let resolved = catalog(locale)
                .get(key)
                .unwrap_or_else(|| panic!("missing `{key}` in catalog for {locale:?}"));
            let loc = lookup_desktop_key_for_locale(locale, key)
                .unwrap_or_else(|| panic!("missing `{key}` for {locale:?}"));
            assert_eq!(resolved, loc);
            assert!(!loc.trim().is_empty(), "empty `{key}` for {locale:?}");
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
    for locale in Locale::ALL {
        let msg = catalog(locale)
            .format("dialogs.thesaurus.noResults", &[("word", "eloquent")])
            .unwrap_or_else(|e| panic!("dialogs.thesaurus.noResults format in {locale:?}: {e}"));
        assert!(msg.contains("eloquent"));
    }
}

#[test]
fn m19_task9_i18n_keys_are_complete_across_all_locales() {
    const M19_TASK9_KEYS: &[&str] = &[
        "dialogs.hyphenation.wordSpacingHeading",
        "dialogs.settings.proofingAllowRemoteWarning",
        "dialogs.settings.proofingHyphenationTag",
        "dialogs.settings.proofingInstallPickAff",
        "dialogs.settings.proofingInstallPickDic",
        "dialogs.settings.proofingLtConnected",
        "dialogs.settings.proofingLtInvalidEndpoint",
        "dialogs.settings.proofingLtUnreachable",
        "dialogs.settings.proofingThesaurusTag",
        "dialogs.settings.proofingWordCount",
        "dialogs.thesaurus.enterWord",
        "dialogs.thesaurus.selectSynonym",
        "proofing.ignoreOnce",
        "proofing.rules.grammarArticleAn.desc",
        "proofing.rules.grammarArticleAn.title",
        "proofing.rules.grammarConfusedWords.desc",
        "proofing.rules.grammarConfusedWords.title",
        "proofing.rules.grammarMixedCaseWord.desc",
        "proofing.rules.grammarMixedCaseWord.title",
        "proofing.rules.grammarMultilingualPunctuation.desc",
        "proofing.rules.grammarMultilingualPunctuation.title",
        "proofing.rules.grammarRepeatedWord.desc",
        "proofing.rules.grammarRepeatedWord.title",
        "proofing.rules.grammarSentenceCapitalization.desc",
        "proofing.rules.grammarSentenceCapitalization.title",
        "proofing.rules.grammarSubjectVerbCommon.desc",
        "proofing.rules.grammarSubjectVerbCommon.title",
        "proofing.rules.grammarUnpairedBrackets.desc",
        "proofing.rules.grammarUnpairedBrackets.title",
        "proofing.rules.styleDoubleSpace.desc",
        "proofing.rules.styleDoubleSpace.title",
        "proofing.rules.stylePassiveVoice.desc",
        "proofing.rules.stylePassiveVoice.title",
        "proofing.rules.stylePunctuationSpacing.desc",
        "proofing.rules.stylePunctuationSpacing.title",
        "proofing.rules.styleRepeatedPunctuation.desc",
        "proofing.rules.styleRepeatedPunctuation.title",
        "proofing.rules.styleTypographyQuotesDashes.desc",
        "proofing.rules.styleTypographyQuotesDashes.title",
        "proofing.rules.styleWordiness.desc",
        "proofing.rules.styleWordiness.title",
        "proofing.synonyms",
    ];
    for pair in M19_TASK9_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M19_TASK9_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M19_TASK9_KEYS {
        let en = lookup_desktop_key(key).unwrap_or_else(|| panic!("missing EN key `{key}`"));
        assert!(!en.trim().is_empty(), "empty EN `{key}`");
        for locale in Locale::ALL {
            let resolved = catalog(locale)
                .get(key)
                .unwrap_or_else(|| panic!("missing `{key}` in catalog for {locale:?}"));
            let loc = lookup_desktop_key_for_locale(locale, key)
                .unwrap_or_else(|| panic!("missing `{key}` for {locale:?}"));
            assert_eq!(resolved, loc);
            assert!(!loc.trim().is_empty(), "empty `{key}` for {locale:?}");
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
    for locale in Locale::ALL {
        let cat = catalog(locale);
        assert!(
            cat.format("dialogs.settings.proofingWordCount", &[("count", "42")])
                .unwrap()
                .contains("42")
        );
        assert!(
            cat.format(
                "dialogs.settings.proofingLtConnected",
                &[("endpoint", "http://127.0.0.1:8081/v2/check")]
            )
            .unwrap()
            .contains("127.0.0.1")
        );
        assert!(
            cat.format(
                "dialogs.settings.proofingLtInvalidEndpoint",
                &[("reason", "bad")]
            )
            .unwrap()
            .contains("bad")
        );
        assert!(
            cat.format(
                "dialogs.settings.proofingLtUnreachable",
                &[("reason", "timeout")]
            )
            .unwrap()
            .contains("timeout")
        );
        let pick_dic = cat
            .format(
                "dialogs.settings.proofingInstallPickDic",
                &[("aff", "sv.aff")],
            )
            .unwrap();
        assert!(pick_dic.contains("sv.aff") && !pick_dic.contains('{'));
        let pick_aff = cat
            .format(
                "dialogs.settings.proofingInstallPickAff",
                &[("dic", "sv.dic")],
            )
            .unwrap();
        assert!(pick_aff.contains("sv.dic") && !pick_aff.contains('{'));
    }
}
