use super::*;

#[test]
fn m15_task5_keys_are_complete_across_all_locales() {
    const TASK5_KEYS: &[&str] = &[
        "navigator.bookmarks",
        "navigator.comments",
        "navigator.empty",
        "navigator.endnotes",
        "navigator.fields",
        "navigator.footnotes",
        "navigator.headingStats",
        "navigator.hyperlinks",
        "navigator.images",
        "navigator.objectsTab",
        "navigator.sections",
        "navigator.tables",
        "navigator.wordCountShort",
        "styleSpotlight.directOverride",
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in TASK5_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "TASK5_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in TASK5_KEYS {
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 5 key `{key}` in DESKTOP_EN_KEYS"));
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Task 5 key `{key}` in localized_keys() for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m15_task6_keys_are_complete_across_all_locales() {
    const TASK6_KEYS: &[&str] = &[
        "dialogs.preview",
        "dialogs.stepper.decrease",
        "dialogs.stepper.increase",
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in TASK6_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "TASK6_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in TASK6_KEYS {
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 6 key `{key}` in DESKTOP_EN_KEYS"));
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Task 6 key `{key}` in localized_keys() for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m15_task7_keys_are_complete_across_all_locales() {
    const TASK7_KEYS: &[&str] = &[
        "desktop.settings",
        "dialogs.docProps.author",
        "dialogs.docProps.category",
        "dialogs.docProps.created",
        "dialogs.docProps.description",
        "dialogs.docProps.dialogTitle",
        "dialogs.docProps.invalidField",
        "dialogs.docProps.keywords",
        "dialogs.docProps.lastModifiedBy",
        "dialogs.docProps.metadataSection",
        "dialogs.docProps.modified",
        "dialogs.docProps.readOnlyNote",
        "dialogs.docProps.statsSection",
        "dialogs.docProps.subject",
        "dialogs.docProps.timestampsSection",
        "dialogs.docProps.title",
        "dialogs.goTo.bookmarkName",
        "dialogs.goTo.dialogTitle",
        "dialogs.goTo.hintBookmark",
        "dialogs.goTo.hintNumber",
        "dialogs.goTo.invalidInput",
        "dialogs.goTo.next",
        "dialogs.goTo.previous",
        "dialogs.goTo.targetBookmark",
        "dialogs.goTo.targetComment",
        "dialogs.goTo.targetEndnote",
        "dialogs.goTo.targetFootnote",
        "dialogs.goTo.targetGraphic",
        "dialogs.goTo.targetHeading",
        "dialogs.goTo.targetKind",
        "dialogs.goTo.targetLine",
        "dialogs.goTo.targetPage",
        "dialogs.goTo.targetSection",
        "dialogs.goTo.targetTable",
        "dialogs.goTo.valueLabel",
        "dialogs.insertSymbol.catArrows",
        "dialogs.insertSymbol.catBoxShapes",
        "dialogs.insertSymbol.catCommon",
        "dialogs.insertSymbol.catCurrency",
        "dialogs.insertSymbol.catGreek",
        "dialogs.insertSymbol.catLatinExt",
        "dialogs.insertSymbol.catMath",
        "dialogs.insertSymbol.catPunctuation",
        "dialogs.insertSymbol.dialogTitle",
        "dialogs.insertSymbol.emptySearch",
        "dialogs.insertSymbol.insertBtn",
        "dialogs.insertSymbol.recentHeading",
        "dialogs.insertSymbol.searchPlaceholder",
        "dialogs.insertSymbol.selectedCodepoint",
        "dialogs.insertTable.columns",
        "dialogs.insertTable.dialogTitle",
        "dialogs.insertTable.gridCaption",
        "dialogs.insertTable.moreAction",
        "dialogs.insertTable.rows",
        "dialogs.settings.addDictionaryWord",
        "dialogs.settings.appearanceTab",
        "dialogs.settings.authorName",
        "dialogs.settings.baselineStepPt",
        "dialogs.settings.chromeMode",
        "dialogs.settings.customDictAddError",
        "dialogs.settings.customDictCount",
        "dialogs.settings.customDictPlaceholder",
        "dialogs.settings.darkCanvas",
        "dialogs.settings.dialogTitle",
        "dialogs.settings.directionAuto",
        "dialogs.settings.directionLtr",
        "dialogs.settings.directionRtl",
        "dialogs.settings.editingTab",
        "dialogs.settings.generalTab",
        "dialogs.settings.gridSpacingPt",
        "dialogs.settings.interfaceDirection",
        "dialogs.settings.keyboardHookHint",
        "dialogs.settings.keyboardTab",
        "dialogs.settings.measurementImperial",
        "dialogs.settings.measurementMetric",
        "dialogs.settings.measurementUnit",
        "dialogs.settings.proofingTab",
        "dialogs.settings.showStartScreen",
        "proofing.languageScope",
        "proofing.languageScopeDoc",
        "proofing.languageScopeSel",
        "stylesDialog.searchPlaceholder",
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in TASK7_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "TASK7_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in TASK7_KEYS {
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 7 key `{key}` in DESKTOP_EN_KEYS"));
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Task 7 key `{key}` in localized_keys() for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn task8_keyboard_shortcut_keys_exist_sorted_and_translated_in_all_14_locales() {
    const TASK8_KEYS: &[&str] = &[
        "dialogs.settings.keyboardCapturePrompt",
        "dialogs.settings.keyboardCapturing",
        "dialogs.settings.keyboardCommandCol",
        "dialogs.settings.keyboardConflictWarn",
        "dialogs.settings.keyboardCustomBadge",
        "dialogs.settings.keyboardEmptySearch",
        "dialogs.settings.keyboardInvalidChord",
        "dialogs.settings.keyboardNoSelection",
        "dialogs.settings.keyboardReassign",
        "dialogs.settings.keyboardResetAll",
        "dialogs.settings.keyboardResetSelected",
        "dialogs.settings.keyboardSearchPlaceholder",
        "dialogs.settings.keyboardShortcutCol",
        "dialogs.settings.keyboardUnbind",
        "dialogs.settings.keyboardUnbound",
    ];

    for pair in TASK8_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "TASK8_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in TASK8_KEYS {
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 8 key `{key}` in DESKTOP_EN_KEYS"));
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Task 8 key `{key}` in localized_keys() for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn task9_a11y_and_decorative_keys_exist_sorted_and_translated_in_all_14_locales() {
    const TASK9_KEYS: &[&str] = &[
        "a11y.liveToggleOff",
        "a11y.liveToggleOn",
        "a11y.liveViewMode",
        "dialogs.imageProperties.markAsDecorative",
        "imageSidebar.accessibility",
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
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 9 key `{key}` in DESKTOP_EN_KEYS"));
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Task 9 key `{key}` in localized_keys() for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn task10_landmark_keys_exist_sorted_and_translated_in_all_14_locales() {
    const TASK10_KEYS: &[&str] = &[
        "a11y.landmarkCanvas",
        "a11y.landmarkChrome",
        "a11y.landmarkLeftPane",
        "a11y.landmarkRightPane",
        "a11y.landmarkStatusBar",
    ];

    for pair in TASK10_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "TASK10_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in TASK10_KEYS {
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 10 key `{key}` in DESKTOP_EN_KEYS"));
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Task 10 key `{key}` in localized_keys() for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m15_desktop_keys_are_complete_across_all_locales() {
    const M15_KEYS: &[&str] = &[
        "a11y.landmarkCanvas",
        "a11y.landmarkChrome",
        "a11y.landmarkLeftPane",
        "a11y.landmarkRightPane",
        "a11y.landmarkStatusBar",
        "a11y.liveToggleOff",
        "a11y.liveToggleOn",
        "a11y.liveViewMode",
        "desktop.documentProperties",
        "desktop.goTo",
        "desktop.insertSymbol",
        "desktop.settings",
        "dialogs.docProps.author",
        "dialogs.docProps.category",
        "dialogs.docProps.created",
        "dialogs.docProps.description",
        "dialogs.docProps.dialogTitle",
        "dialogs.docProps.invalidField",
        "dialogs.docProps.keywords",
        "dialogs.docProps.lastModifiedBy",
        "dialogs.docProps.metadataSection",
        "dialogs.docProps.modified",
        "dialogs.docProps.readOnlyNote",
        "dialogs.docProps.statsSection",
        "dialogs.docProps.subject",
        "dialogs.docProps.timestampsSection",
        "dialogs.docProps.title",
        "dialogs.goTo.bookmarkName",
        "dialogs.goTo.dialogTitle",
        "dialogs.goTo.hintBookmark",
        "dialogs.goTo.hintNumber",
        "dialogs.goTo.invalidInput",
        "dialogs.goTo.next",
        "dialogs.goTo.previous",
        "dialogs.goTo.targetBookmark",
        "dialogs.goTo.targetComment",
        "dialogs.goTo.targetEndnote",
        "dialogs.goTo.targetFootnote",
        "dialogs.goTo.targetGraphic",
        "dialogs.goTo.targetHeading",
        "dialogs.goTo.targetKind",
        "dialogs.goTo.targetLine",
        "dialogs.goTo.targetPage",
        "dialogs.goTo.targetSection",
        "dialogs.goTo.targetTable",
        "dialogs.goTo.valueLabel",
        "dialogs.imageProperties.markAsDecorative",
        "dialogs.insertSymbol.catArrows",
        "dialogs.insertSymbol.catBoxShapes",
        "dialogs.insertSymbol.catCommon",
        "dialogs.insertSymbol.catCurrency",
        "dialogs.insertSymbol.catGreek",
        "dialogs.insertSymbol.catLatinExt",
        "dialogs.insertSymbol.catMath",
        "dialogs.insertSymbol.catPunctuation",
        "dialogs.insertSymbol.dialogTitle",
        "dialogs.insertSymbol.emptySearch",
        "dialogs.insertSymbol.insertBtn",
        "dialogs.insertSymbol.recentHeading",
        "dialogs.insertSymbol.searchPlaceholder",
        "dialogs.insertSymbol.selectedCodepoint",
        "dialogs.insertTable.columns",
        "dialogs.insertTable.dialogTitle",
        "dialogs.insertTable.gridCaption",
        "dialogs.insertTable.moreAction",
        "dialogs.insertTable.rows",
        "dialogs.pageSetup.columnsBadge",
        "dialogs.preview",
        "dialogs.settings.addDictionaryWord",
        "dialogs.settings.appearanceTab",
        "dialogs.settings.authorName",
        "dialogs.settings.baselineStepPt",
        "dialogs.settings.chromeMode",
        "dialogs.settings.customDictAddError",
        "dialogs.settings.customDictCount",
        "dialogs.settings.customDictPlaceholder",
        "dialogs.settings.darkCanvas",
        "dialogs.settings.dialogTitle",
        "dialogs.settings.directionAuto",
        "dialogs.settings.directionLtr",
        "dialogs.settings.directionRtl",
        "dialogs.settings.editingTab",
        "dialogs.settings.generalTab",
        "dialogs.settings.gridSpacingPt",
        "dialogs.settings.interfaceDirection",
        "dialogs.settings.keyboardCapturePrompt",
        "dialogs.settings.keyboardCapturing",
        "dialogs.settings.keyboardCommandCol",
        "dialogs.settings.keyboardConflictWarn",
        "dialogs.settings.keyboardCustomBadge",
        "dialogs.settings.keyboardEmptySearch",
        "dialogs.settings.keyboardHookHint",
        "dialogs.settings.keyboardInvalidChord",
        "dialogs.settings.keyboardNoSelection",
        "dialogs.settings.keyboardReassign",
        "dialogs.settings.keyboardResetAll",
        "dialogs.settings.keyboardResetSelected",
        "dialogs.settings.keyboardSearchPlaceholder",
        "dialogs.settings.keyboardShortcutCol",
        "dialogs.settings.keyboardTab",
        "dialogs.settings.keyboardUnbind",
        "dialogs.settings.keyboardUnbound",
        "dialogs.settings.measurementImperial",
        "dialogs.settings.measurementMetric",
        "dialogs.settings.measurementUnit",
        "dialogs.settings.proofingTab",
        "dialogs.settings.showStartScreen",
        "dialogs.stepper.decrease",
        "dialogs.stepper.increase",
        "equation.fraction",
        "equation.remove",
        "equation.sqrt",
        "equation.subscript",
        "equation.superscript",
        "equation.symbols",
        "equation.tools",
        "file.startScreen",
        "imageSidebar.accessibility",
        "miniToolbar.ariaLabel",
        "navigator.bookmarks",
        "navigator.comments",
        "navigator.empty",
        "navigator.endnotes",
        "navigator.fields",
        "navigator.footnotes",
        "navigator.headingStats",
        "navigator.hyperlinks",
        "navigator.images",
        "navigator.objectsTab",
        "navigator.sections",
        "navigator.tables",
        "navigator.wordCountShort",
        "paneDock.closePane",
        "paneDock.dock",
        "paneDock.dockLeft",
        "paneDock.dockRight",
        "paneDock.moveLeft",
        "paneDock.moveRight",
        "paneDock.resizeFloating",
        "paneDock.splitterTooltip",
        "paneDock.undockFloating",
        "proofing.languageScope",
        "proofing.languageScopeDoc",
        "proofing.languageScopeSel",
        "qat.customize",
        "qat.resetDefaults",
        "qat.title",
        "ribbon.classicToolbars",
        "ribbon.equationTools",
        "startScreen.allCategory",
        "startScreen.emptyRecent",
        "startScreen.emptyTemplates",
        "startScreen.newBlank",
        "startScreen.openDocument",
        "startScreen.openSettings",
        "startScreen.pinRecent",
        "startScreen.recentDocuments",
        "startScreen.removeRecent",
        "startScreen.saveSettings",
        "startScreen.searchPlaceholder",
        "startScreen.settingsHeading",
        "startScreen.showOnStartup",
        "startScreen.subtitle",
        "startScreen.templates",
        "startScreen.title",
        "startScreen.unpinRecent",
        "styleSpotlight.directOverride",
        "stylesDialog.previewSample",
        "stylesDialog.searchPlaceholder",
        "view.ribbonCollapsed",
        "view.styleSpotlight",
        "view.uiScale",
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in M15_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M15_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M15_KEYS {
        assert!(
            DESKTOP_EN_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M15 key `{key}` in DESKTOP_EN_KEYS"
        );
        assert!(
            localized_keys()
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M15 key `{key}` in localized_keys()"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M15 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M15 key `{key}` in localized_keys() for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
    assert_eq!(catalog(Locale::Ar).direction(), crate::TextDirection::Rtl);
    assert_eq!(catalog(Locale::He).direction(), crate::TextDirection::Rtl);
}

#[test]
fn m16_initial_desktop_keys_are_complete_across_all_locales() {
    const M16_INITIAL_KEYS: &[&str] = &[
        "composer.greedy",
        "composer.mode",
        "composer.multiLine",
        "dialogs.font.advancedTab",
        "dialogs.font.charScale",
        "dialogs.font.contextualAlternates",
        "dialogs.font.fontTab",
        "dialogs.font.kerningThreshold",
        "dialogs.font.ligatures",
        "dialogs.font.ligaturesAll",
        "dialogs.font.ligaturesDiscretional",
        "dialogs.font.ligaturesHistorical",
        "dialogs.font.ligaturesNone",
        "dialogs.font.ligaturesStandard",
        "dialogs.font.ligaturesStandardContextual",
        "dialogs.font.namedInstances",
        "dialogs.font.numFormLining",
        "dialogs.font.numFormOldStyle",
        "dialogs.font.numSpacingProportional",
        "dialogs.font.numSpacingTabular",
        "dialogs.font.numberForm",
        "dialogs.font.numberSpacing",
        "dialogs.font.openTypeFeatures",
        "dialogs.font.openTypeTab",
        "dialogs.font.optionDefault",
        "dialogs.font.resetAxes",
        "dialogs.font.staticFontNote",
        "dialogs.font.stylisticSets",
        "dialogs.font.variableAxes",
        "dropCap.charCount",
        "dropCap.distanceFromText",
        "dropCap.dropped",
        "dropCap.font",
        "dropCap.inMargin",
        "dropCap.linesToDrop",
        "dropCap.none",
        "dropCap.title",
        "findReplace.matchModeLiteral",
        "findReplace.matchModeRegex",
        "findReplace.matchModeWildcard",
        "findReplace.scopeActiveStory",
        "findReplace.scopeAllStories",
        "findReplace.scopeComments",
        "findReplace.scopeDocumentAndComments",
    ];

    for pair in M16_INITIAL_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M16_INITIAL_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M16_INITIAL_KEYS {
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M16 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M16 key `{key}` in localized_keys() for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m16_task6_styles_architecture_keys_are_complete_across_all_locales() {
    const M16_TASK6_KEYS: &[&str] = &[
        "sectionPreset.bookFacingSpread",
        "sectionPreset.bookFacingSpreadDesc",
        "sectionPreset.compactNarrow",
        "sectionPreset.compactNarrowDesc",
        "sectionPreset.executiveA4",
        "sectionPreset.executiveA4Desc",
        "sectionPreset.standardLandscape",
        "sectionPreset.standardLandscapeDesc",
        "sectionPreset.standardPortrait",
        "sectionPreset.standardPortraitDesc",
        "sectionPreset.twoColumnAcademic",
        "sectionPreset.twoColumnAcademicDesc",
        "styles.all",
        "styles.applyToSection",
        "styles.editTableStyle",
        "styles.hierarchical",
        "styles.kindList",
        "styles.newSection",
        "styles.pageLayouts",
        "styles.selectAllInstances",
        "styles.updateFromSelection",
        "stylesDialog.applyToTable",
        "stylesDialog.borderStyle",
        "stylesDialog.duplicateTableStyle",
        "stylesDialog.newTableStyle",
        "stylesDialog.tableShading",
        "stylesDialog.textColor",
        "table.editTableStyle",
        "tableStyleRegion.band1Horz",
        "tableStyleRegion.band1Vert",
        "tableStyleRegion.band2Horz",
        "tableStyleRegion.band2Vert",
        "tableStyleRegion.base",
        "tableStyleRegion.firstCol",
        "tableStyleRegion.firstRow",
        "tableStyleRegion.lastCol",
        "tableStyleRegion.lastRow",
        "tableStyleRegion.neCell",
        "tableStyleRegion.nwCell",
        "tableStyleRegion.seCell",
        "tableStyleRegion.swCell",
        "tableStyleRegion.wholeTable",
    ];

    for pair in M16_TASK6_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M16_TASK6_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M16_TASK6_KEYS {
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 6 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Task 6 key `{key}` in localized_keys() for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m16_task9_find_replace_and_nav_keys_are_complete_across_all_locales() {
    const M16_TASK9_KEYS: &[&str] = &[
        "findReplace.clearFormat",
        "findReplace.colorPlaceholder",
        "findReplace.commentAuthor",
        "findReplace.commentAuthorPlaceholder",
        "findReplace.findFormat",
        "findReplace.formatOptions",
        "findReplace.matchMode",
        "findReplace.notUnderlined",
        "findReplace.paragraphStyle",
        "findReplace.replaceFormat",
        "findReplace.scope",
        "findReplace.syntaxHelpers",
        "findReplace.triAny",
        "findReplace.triOff",
        "findReplace.triOn",
        "navigation.find.commentByAuthor",
        "navigation.find.modeLiteral",
        "navigation.find.modeRegex",
        "navigation.find.modeWildcard",
        "navigation.find.searchComments",
    ];

    for pair in M16_TASK9_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M16_TASK9_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M16_TASK9_KEYS {
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 9 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Task 9 key `{key}` in localized_keys() for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}
