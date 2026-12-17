use super::*;

#[test]
fn desktop_keys_are_sorted_unique_and_non_empty() {
    assert_eq!(desktop_key_count(), DESKTOP_EN_KEYS.len());
    assert!(!DESKTOP_EN_KEYS.is_empty());

    for (key, value) in DESKTOP_EN_KEYS {
        assert!(!key.is_empty());
        assert!(!value.is_empty());
        assert_eq!(lookup_desktop_key(key), Some(*value));
    }

    for pair in DESKTOP_EN_KEYS.windows(2) {
        assert!(
            pair[0].0 < pair[1].0,
            "DESKTOP_EN_KEYS must stay strictly sorted: {:?} >= {:?}",
            pair[0].0,
            pair[1].0
        );
    }

    assert_eq!(lookup_desktop_key("about.title"), Some("About Rocx"));
    assert_eq!(lookup_desktop_key("desktop.about"), Some("About Rocx…"));
    assert_eq!(
        lookup_desktop_key("odtSave.title"),
        Some("Save as OpenDocument Text")
    );
    assert_eq!(
        lookup_desktop_key("odtSave.loss.mathEquations"),
        Some("Math equations (OMML)")
    );
    assert_eq!(
        lookup_desktop_key("toolbar.exportOdt"),
        Some("OpenDocument Text (.odt)")
    );
    assert_eq!(lookup_desktop_key("desktop.doesNotExist"), None);
}

#[test]
fn zoom_desktop_keys_are_localized_across_all_locales() {
    for pair in localized_keys().windows(2) {
        assert!(
            pair[0].0 < pair[1].0,
            "localized_keys() must stay strictly sorted: {:?} >= {:?}",
            pair[0].0,
            pair[1].0
        );
    }
    for (key, _) in localized_keys() {
        let en = lookup_desktop_key_for_locale(Locale::En, key).unwrap();
        assert_eq!(lookup_desktop_key(key), Some(en));
        let is_invariant = is_invariant_standard_desktop_key(key);
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap();
            assert!(!localized.trim().is_empty());
            assert_eq!(catalog(locale).get(key), Some(localized));
            if is_invariant {
                assert_eq!(localized, en);
            } else if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(
                    localized, en,
                    "untranslated English stub for `{key}` in {locale:?}"
                );
            }
        }
    }
}

#[test]
fn m12_desktop_keys_are_complete_across_all_locales() {
    const M12_KEYS: &[&str] = &[
        "design.preset.facet",
        "design.preset.integral",
        "design.preset.ion",
        "design.preset.office",
        "design.preset.organic",
        "design.preset.slate",
        "desktop.columns",
        "desktop.pageBorders",
        "desktop.pageColor",
        "desktop.pasteSpecial",
        "dialogs.font.allCaps",
        "dialogs.font.doubleStrike",
        "dialogs.font.letterSpacing",
        "dialogs.font.position",
        "dialogs.font.smallCaps",
        "dialogs.pageBorders.allPages",
        "dialogs.pageBorders.box",
        "dialogs.pageBorders.display",
        "dialogs.pageBorders.distanceFromEdge",
        "dialogs.pageBorders.firstPageOnly",
        "dialogs.pageBorders.measureFrom",
        "dialogs.pageBorders.measureFromPage",
        "dialogs.pageBorders.measureFromText",
        "dialogs.pageBorders.notFirstPage",
        "dialogs.pageBorders.shadow",
        "dialogs.pageBorders.title",
        "dialogs.pageSetup.columnCount",
        "dialogs.pageSetup.columnLineBetween",
        "dialogs.pageSetup.columnSpacing",
        "dialogs.pageSetup.columnsSection",
        "dialogs.pageSetup.gutter",
        "dialogs.pageSetup.layoutSection",
        "dialogs.pageSetup.mirrorMargins",
        "dialogs.pageSetup.rtlGutter",
        "dialogs.pageSetup.valignJustified",
        "dialogs.pageSetup.verticalAlignment",
        "layout.columnsMore",
        "layout.columnsOne",
        "layout.columnsThree",
        "layout.columnsTwo",
        "pasteSpecial.keepSource",
        "pasteSpecial.keepSourceDesc",
        "pasteSpecial.keepTextOnly",
        "pasteSpecial.keepTextOnlyDesc",
        "pasteSpecial.mergeFormatting",
        "pasteSpecial.mergeFormattingDesc",
        "pasteSpecial.pasteOptions",
        "pasteSpecial.title",
        "print.nupSixteen",
        "protectDocument.comments",
        "protectDocument.commentsDesc",
        "protectDocument.forms",
        "protectDocument.formsDesc",
        "protectDocument.modeHeading",
        "protectDocument.none",
        "protectDocument.noneDesc",
        "protectDocument.readOnly",
        "protectDocument.readOnlyDesc",
        "protectDocument.slotLabel",
        "protectDocument.title",
        "protectDocument.trackedChanges",
        "protectDocument.trackedChangesDesc",
        "wordCount.charsAfterCursor",
        "wordCount.charsBeforeCursor",
        "wordCount.cursorStats",
        "wordCount.includeFootnotesEndnotes",
        "wordCount.lines",
        "wordCount.wordsAfterCursor",
        "wordCount.wordsBeforeCursor",
        "zoom.fitPage",
        "zoom.optimal",
        "zoom.presets",
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in M12_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M12_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M12_KEYS {
        assert!(
            localized_keys()
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M12 key `{key}` in localized_keys()"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M12 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M12 key `{key}` in localized_keys() for {locale:?}")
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
fn m13_view_desktop_keys_are_complete_across_all_locales() {
    const M13_KEYS: &[&str] = &[
        "desktop.windowGroup",
        "disabledReason.hideWhitespacePrintSingleOnly",
        "view.bookView",
        "view.draftView",
        "view.fullScreen",
        "view.hideWhitespace",
        "view.multiPage",
        "view.outlineView",
        "view.pageSpreadGroup",
        "view.printLayout",
        "view.printPreview",
        "view.printPreviewFourUp",
        "view.printPreviewGrid",
        "view.printPreviewSingle",
        "view.printPreviewSixUp",
        "view.printPreviewTwoUp",
        "view.readMode",
        "view.singlePage",
        "view.splitSideBySide",
        "view.splitView",
        "view.webLayout",
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in M13_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M13_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M13_KEYS {
        assert!(
            localized_keys()
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M13 key `{key}` in localized_keys()"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M13 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M13 key `{key}` in localized_keys() for {locale:?}")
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
fn m13_outline_desktop_keys_are_complete_across_all_locales() {
    const OUTLINE_KEYS: &[&str] = &[
        "outline.allLevels",
        "outline.bodyText",
        "outline.close",
        "outline.collapse",
        "outline.demote",
        "outline.demoteToBody",
        "outline.emptyParagraph",
        "outline.expand",
        "outline.firstLineOnly",
        "outline.levelN",
        "outline.moveDown",
        "outline.moveUp",
        "outline.promote",
        "outline.showLevel",
        "outline.showTextFormatting",
        "outline.tableRow",
        "outline.toolbarLabel",
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in OUTLINE_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "OUTLINE_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in OUTLINE_KEYS {
        assert!(
            localized_keys()
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing outline key `{key}` in localized_keys()"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing outline key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing outline key `{key}` in localized_keys() for {locale:?}")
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
fn m13_task5_read_fullscreen_split_keys_are_complete_across_all_locales() {
    const TASK5_KEYS: &[&str] = &[
        "readMode.editDocument",
        "readMode.nextPage",
        "readMode.previousPage",
        "readMode.toolbarLabel",
        "view.exitFullScreen",
        "view.splitDividerTooltip",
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
        assert!(
            localized_keys()
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing Task 5 key `{key}` in localized_keys()"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 5 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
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
fn m13_task6_print_preview_keys_are_complete_across_all_locales() {
    const TASK6_KEYS: &[&str] = &[
        "printPreview.close",
        "printPreview.exportPdf",
        "printPreview.firstPage",
        "printPreview.lastPage",
        "printPreview.nextPage",
        "printPreview.previousPage",
        "printPreview.print",
        "printPreview.toolbarLabel",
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
        assert!(
            localized_keys()
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing Task 6 key `{key}` in localized_keys()"
        );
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
fn m13_desktop_keys_are_complete_across_all_locales() {
    const M13_KEYS: &[&str] = &[
        "desktop.windowGroup",
        "disabledReason.hideWhitespacePrintSingleOnly",
        "outline.allLevels",
        "outline.bodyText",
        "outline.close",
        "outline.collapse",
        "outline.demote",
        "outline.demoteToBody",
        "outline.emptyParagraph",
        "outline.expand",
        "outline.firstLineOnly",
        "outline.levelN",
        "outline.moveDown",
        "outline.moveUp",
        "outline.promote",
        "outline.showLevel",
        "outline.showTextFormatting",
        "outline.tableRow",
        "outline.toolbarLabel",
        "printPreview.close",
        "printPreview.exportPdf",
        "printPreview.firstPage",
        "printPreview.lastPage",
        "printPreview.nextPage",
        "printPreview.previousPage",
        "printPreview.print",
        "printPreview.toolbarLabel",
        "readMode.editDocument",
        "readMode.nextPage",
        "readMode.previousPage",
        "readMode.toolbarLabel",
        "view.bookView",
        "view.draftView",
        "view.exitFullScreen",
        "view.fullScreen",
        "view.hideWhitespace",
        "view.multiPage",
        "view.outlineView",
        "view.pageSpreadGroup",
        "view.printLayout",
        "view.printPreview",
        "view.printPreviewFourUp",
        "view.printPreviewGrid",
        "view.printPreviewSingle",
        "view.printPreviewSixUp",
        "view.printPreviewTwoUp",
        "view.readMode",
        "view.singlePage",
        "view.splitDividerTooltip",
        "view.splitSideBySide",
        "view.splitView",
        "view.webLayout",
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in M13_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M13_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M13_KEYS {
        assert!(
            DESKTOP_EN_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M13 key `{key}` in DESKTOP_EN_KEYS"
        );
        assert!(
            localized_keys()
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M13 key `{key}` in localized_keys()"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M13 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M13 key `{key}` in localized_keys() for {locale:?}")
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
fn m14_desktop_keys_are_complete_across_all_locales() {
    const M14_KEYS: &[&str] = &[
        "canvas.dragCopyTooltip",
        "canvas.dragMoveTooltip",
        "canvas.dropFilesReadOnly",
        "canvas.dropFilesSubtitle",
        "canvas.dropFilesTitle",
        "canvas.dropImageReadOnly",
        "canvas.dropReasonIo",
        "canvas.dropReasonNotFile",
        "canvas.dropReasonSandbox",
        "canvas.dropReasonSymlink",
        "canvas.dropReasonTooLarge",
        "canvas.dropReasonUnsupported",
        "canvas.dropRejectedMultiple",
        "canvas.dropRejectedSingle",
        "desktop.appearanceGroup",
        "image.cropApply",
        "image.cropCancel",
        "image.cropMode",
        "ruler.tabAlignmentTooltip",
        "ruler.tabBar",
        "ruler.tabCenter",
        "ruler.tabDecimal",
        "ruler.tabLeft",
        "ruler.tabRight",
        "table.addColumnHandle",
        "table.addRowHandle",
        "table.rowHeight",
        "view.baselineGrid",
        "view.boundaries",
        "view.darkCanvas",
        "view.gridConfig",
        "view.gridlines",
        "view.snapToGrid",
        "view.theme",
        "view.themeDark",
        "view.themeHighContrastDark",
        "view.themeLight",
        "view.themeSystem",
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in M14_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M14_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M14_KEYS {
        assert!(
            DESKTOP_EN_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M14 key `{key}` in DESKTOP_EN_KEYS"
        );
        assert!(
            localized_keys()
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M14 key `{key}` in localized_keys()"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M14 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M14 key `{key}` in localized_keys() for {locale:?}")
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
fn m15_initial_desktop_keys_are_complete_across_all_locales() {
    const M15_INITIAL_KEYS: &[&str] = &[
        "desktop.documentProperties",
        "desktop.goTo",
        "desktop.insertSymbol",
        "view.ribbonCollapsed",
        "view.styleSpotlight",
        "view.uiScale",
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in M15_INITIAL_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M15_INITIAL_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M15_INITIAL_KEYS {
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M15 key `{key}` in DESKTOP_EN_KEYS"));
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
}

#[test]
fn m15_start_screen_keys_are_complete_across_all_locales() {
    const START_SCREEN_KEYS: &[&str] = &[
        "file.startScreen",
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
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in START_SCREEN_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "START_SCREEN_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in START_SCREEN_KEYS {
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Start Screen key `{key}` in DESKTOP_EN_KEYS"));
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Start Screen key `{key}` in localized_keys() for {locale:?}")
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
fn m15_task3_keys_are_complete_across_all_locales() {
    const TASK3_KEYS: &[&str] = &[
        "equation.fraction",
        "equation.remove",
        "equation.sqrt",
        "equation.subscript",
        "equation.superscript",
        "equation.symbols",
        "equation.tools",
        "miniToolbar.ariaLabel",
        "qat.customize",
        "qat.resetDefaults",
        "qat.title",
        "ribbon.classicToolbars",
        "ribbon.equationTools",
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in TASK3_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "TASK3_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in TASK3_KEYS {
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 3 key `{key}` in DESKTOP_EN_KEYS"));
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Task 3 key `{key}` in localized_keys() for {locale:?}")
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
fn m15_task4_keys_are_complete_across_all_locales() {
    const TASK4_KEYS: &[&str] = &[
        "paneDock.closePane",
        "paneDock.dock",
        "paneDock.dockLeft",
        "paneDock.dockRight",
        "paneDock.moveLeft",
        "paneDock.moveRight",
        "paneDock.resizeFloating",
        "paneDock.splitterTooltip",
        "paneDock.undockFloating",
    ];

    assert_eq!(Locale::ALL.len(), 34);
    for pair in TASK4_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "TASK4_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in TASK4_KEYS {
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 4 key `{key}` in DESKTOP_EN_KEYS"));
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Task 4 key `{key}` in localized_keys() for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En && !crate::tests::shared_term(locale, key) {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}
