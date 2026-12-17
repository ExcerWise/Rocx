use crate::{Locale, catalog};

use super::{
    DESKTOP_EN_KEYS, DESKTOP_LOCALIZED_KEYS, desktop_key_count, lookup_desktop_key,
    lookup_desktop_key_for_locale,
};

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

fn is_invariant_standard_desktop_key(key: &str) -> bool {
    matches!(
        key,
        "dialogs.barcode.code128" | "dialogs.barcode.code39" | "dialogs.barcode.ean13"
    )
}

#[test]
fn zoom_desktop_keys_are_localized_across_all_fourteen_locales() {
    for pair in DESKTOP_LOCALIZED_KEYS.windows(2) {
        assert!(
            pair[0].0 < pair[1].0,
            "DESKTOP_LOCALIZED_KEYS must stay strictly sorted: {:?} >= {:?}",
            pair[0].0,
            pair[1].0
        );
    }
    for (key, _) in DESKTOP_LOCALIZED_KEYS {
        let en = lookup_desktop_key_for_locale(Locale::En, key).unwrap();
        assert_eq!(lookup_desktop_key(key), Some(en));
        let is_invariant = is_invariant_standard_desktop_key(key);
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap();
            assert!(!localized.trim().is_empty());
            assert_eq!(catalog(locale).get(key), Some(localized));
            if is_invariant {
                assert_eq!(localized, en);
            } else if locale != Locale::En {
                assert_ne!(
                    localized, en,
                    "untranslated English stub for `{key}` in {locale:?}"
                );
            }
        }
    }
}

#[test]
fn m12_desktop_keys_are_complete_across_all_fourteen_locales() {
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

    assert_eq!(Locale::ALL.len(), 15);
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
            DESKTOP_LOCALIZED_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M12 key `{key}` in DESKTOP_LOCALIZED_KEYS"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M12 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M12 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
    assert_eq!(catalog(Locale::Ar).direction(), crate::TextDirection::Rtl);
    assert_eq!(catalog(Locale::He).direction(), crate::TextDirection::Rtl);
}

#[test]
fn m13_view_desktop_keys_are_complete_across_all_fourteen_locales() {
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

    assert_eq!(Locale::ALL.len(), 15);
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
            DESKTOP_LOCALIZED_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M13 key `{key}` in DESKTOP_LOCALIZED_KEYS"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M13 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M13 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m13_outline_desktop_keys_are_complete_across_all_fourteen_locales() {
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

    assert_eq!(Locale::ALL.len(), 15);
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
            DESKTOP_LOCALIZED_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing outline key `{key}` in DESKTOP_LOCALIZED_KEYS"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing outline key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing outline key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m13_task5_read_fullscreen_split_keys_are_complete_across_all_fourteen_locales() {
    const TASK5_KEYS: &[&str] = &[
        "readMode.editDocument",
        "readMode.nextPage",
        "readMode.previousPage",
        "readMode.toolbarLabel",
        "view.exitFullScreen",
        "view.splitDividerTooltip",
    ];

    assert_eq!(Locale::ALL.len(), 15);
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
            DESKTOP_LOCALIZED_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing Task 5 key `{key}` in DESKTOP_LOCALIZED_KEYS"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 5 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Task 5 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m13_task6_print_preview_keys_are_complete_across_all_fourteen_locales() {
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

    assert_eq!(Locale::ALL.len(), 15);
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
            DESKTOP_LOCALIZED_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing Task 6 key `{key}` in DESKTOP_LOCALIZED_KEYS"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing Task 6 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing Task 6 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m13_desktop_keys_are_complete_across_all_fourteen_locales() {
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

    assert_eq!(Locale::ALL.len(), 15);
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
            DESKTOP_LOCALIZED_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M13 key `{key}` in DESKTOP_LOCALIZED_KEYS"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M13 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M13 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
    assert_eq!(catalog(Locale::Ar).direction(), crate::TextDirection::Rtl);
    assert_eq!(catalog(Locale::He).direction(), crate::TextDirection::Rtl);
}

#[test]
fn m14_desktop_keys_are_complete_across_all_fourteen_locales() {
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

    assert_eq!(Locale::ALL.len(), 15);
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
            DESKTOP_LOCALIZED_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M14 key `{key}` in DESKTOP_LOCALIZED_KEYS"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M14 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M14 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
    assert_eq!(catalog(Locale::Ar).direction(), crate::TextDirection::Rtl);
    assert_eq!(catalog(Locale::He).direction(), crate::TextDirection::Rtl);
}

#[test]
fn m15_initial_desktop_keys_are_complete_across_all_fourteen_locales() {
    const M15_INITIAL_KEYS: &[&str] = &[
        "desktop.documentProperties",
        "desktop.goTo",
        "desktop.insertSymbol",
        "view.ribbonCollapsed",
        "view.styleSpotlight",
        "view.uiScale",
    ];

    assert_eq!(Locale::ALL.len(), 15);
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
                panic!("missing M15 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m15_start_screen_keys_are_complete_across_all_fourteen_locales() {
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

    assert_eq!(Locale::ALL.len(), 15);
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
                panic!("missing Start Screen key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m15_task3_keys_are_complete_across_all_fourteen_locales() {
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

    assert_eq!(Locale::ALL.len(), 15);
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
                panic!("missing Task 3 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m15_task4_keys_are_complete_across_all_fourteen_locales() {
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

    assert_eq!(Locale::ALL.len(), 15);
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
                panic!("missing Task 4 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m15_task5_keys_are_complete_across_all_fourteen_locales() {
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

    assert_eq!(Locale::ALL.len(), 15);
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
                panic!("missing Task 5 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m15_task6_keys_are_complete_across_all_fourteen_locales() {
    const TASK6_KEYS: &[&str] = &[
        "dialogs.preview",
        "dialogs.stepper.decrease",
        "dialogs.stepper.increase",
    ];

    assert_eq!(Locale::ALL.len(), 15);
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
                panic!("missing Task 6 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m15_task7_keys_are_complete_across_all_fourteen_locales() {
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

    assert_eq!(Locale::ALL.len(), 15);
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
                panic!("missing Task 7 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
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
                panic!("missing Task 8 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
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
                panic!("missing Task 9 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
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
                panic!("missing Task 10 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m15_desktop_keys_are_complete_across_all_fourteen_locales() {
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

    assert_eq!(Locale::ALL.len(), 15);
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
            DESKTOP_LOCALIZED_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M15 key `{key}` in DESKTOP_LOCALIZED_KEYS"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M15 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M15 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
    assert_eq!(catalog(Locale::Ar).direction(), crate::TextDirection::Rtl);
    assert_eq!(catalog(Locale::He).direction(), crate::TextDirection::Rtl);
}

#[test]
fn m16_initial_desktop_keys_are_complete_across_all_fourteen_locales() {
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
                panic!("missing M16 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m16_task6_styles_architecture_keys_are_complete_across_all_fourteen_locales() {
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
                panic!("missing Task 6 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m16_task9_find_replace_and_nav_keys_are_complete_across_all_fourteen_locales() {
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
                panic!("missing Task 9 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m16_desktop_keys_are_complete_across_all_fourteen_locales() {
    const M16_KEYS: &[&str] = &[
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
        "findReplace.clearFormat",
        "findReplace.colorPlaceholder",
        "findReplace.commentAuthor",
        "findReplace.commentAuthorPlaceholder",
        "findReplace.findFormat",
        "findReplace.formatOptions",
        "findReplace.matchMode",
        "findReplace.matchModeLiteral",
        "findReplace.matchModeRegex",
        "findReplace.matchModeWildcard",
        "findReplace.notUnderlined",
        "findReplace.paragraphStyle",
        "findReplace.replaceFormat",
        "findReplace.scope",
        "findReplace.scopeActiveStory",
        "findReplace.scopeAllStories",
        "findReplace.scopeComments",
        "findReplace.scopeDocumentAndComments",
        "findReplace.syntaxHelpers",
        "findReplace.triAny",
        "findReplace.triOff",
        "findReplace.triOn",
        "navigation.find.commentByAuthor",
        "navigation.find.modeLiteral",
        "navigation.find.modeRegex",
        "navigation.find.modeWildcard",
        "navigation.find.searchComments",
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

    assert_eq!(Locale::ALL.len(), 15);
    for pair in M16_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M16_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M16_KEYS {
        assert!(
            DESKTOP_EN_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M16 key `{key}` in DESKTOP_EN_KEYS"
        );
        assert!(
            DESKTOP_LOCALIZED_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M16 key `{key}` in DESKTOP_LOCALIZED_KEYS"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M16 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M16 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
    assert_eq!(catalog(Locale::Ar).direction(), crate::TextDirection::Rtl);
    assert_eq!(catalog(Locale::He).direction(), crate::TextDirection::Rtl);
}

#[test]
fn m17_desktop_keys_are_complete_across_all_fourteen_locales() {
    const M17_KEYS: &[&str] = &[
        "desktop.applyConcordance",
        "desktop.bibliography",
        "desktop.caption",
        "desktop.citationStyle",
        "desktop.convertTableToText",
        "desktop.convertTextToTable",
        "desktop.crossReference",
        "desktop.insertCitation",
        "desktop.insertIndex",
        "desktop.lineNumbers",
        "desktop.manageSources",
        "desktop.markIndexEntry",
        "desktop.markTocEntry",
        "desktop.masterDocument",
        "desktop.multilevelList",
        "desktop.tableDataGroup",
        "desktop.tableFormula",
        "desktop.tableOfFigures",
        "desktop.tableSort",
        "desktop.updateFields",
        "dialogs.caption.above",
        "dialogs.caption.below",
        "dialogs.caption.chapterNumber",
        "dialogs.caption.customLabel",
        "dialogs.caption.invalidLabel",
        "dialogs.caption.label",
        "dialogs.caption.labelEquation",
        "dialogs.caption.labelFigure",
        "dialogs.caption.labelOther",
        "dialogs.caption.labelTable",
        "dialogs.caption.position",
        "dialogs.caption.preview",
        "dialogs.caption.text",
        "dialogs.caption.title",
        "dialogs.convertTextTable.colCount",
        "dialogs.convertTextTable.comma",
        "dialogs.convertTextTable.convertTableTitle",
        "dialogs.convertTextTable.convertTextTitle",
        "dialogs.convertTextTable.customChar",
        "dialogs.convertTextTable.invalidCols",
        "dialogs.convertTextTable.invalidCustomChar",
        "dialogs.convertTextTable.paragraph",
        "dialogs.convertTextTable.preview",
        "dialogs.convertTextTable.separateBy",
        "dialogs.convertTextTable.tab",
        "dialogs.crossReference.aboveBelow",
        "dialogs.crossReference.bookmark",
        "dialogs.crossReference.caption",
        "dialogs.crossReference.endnote",
        "dialogs.crossReference.footnote",
        "dialogs.crossReference.heading",
        "dialogs.crossReference.hyperlink",
        "dialogs.crossReference.insertAs",
        "dialogs.crossReference.labelAndNumber",
        "dialogs.crossReference.noTarget",
        "dialogs.crossReference.noTargets",
        "dialogs.crossReference.noteNumber",
        "dialogs.crossReference.numberedItem",
        "dialogs.crossReference.pageNumber",
        "dialogs.crossReference.targetKind",
        "dialogs.crossReference.targets",
        "dialogs.crossReference.text",
        "dialogs.crossReference.title",
        "dialogs.insertCitation.addNewSource",
        "dialogs.insertCitation.emptySources",
        "dialogs.insertCitation.noSelection",
        "dialogs.insertCitation.pages",
        "dialogs.insertCitation.preview",
        "dialogs.insertCitation.search",
        "dialogs.insertCitation.source",
        "dialogs.insertCitation.suppressAuthor",
        "dialogs.insertCitation.suppressTitle",
        "dialogs.insertCitation.suppressYear",
        "dialogs.insertCitation.title",
        "dialogs.insertIndex.autoMark",
        "dialogs.insertIndex.columns",
        "dialogs.insertIndex.headingLetter",
        "dialogs.insertIndex.indented",
        "dialogs.insertIndex.preview",
        "dialogs.insertIndex.runIn",
        "dialogs.insertIndex.title",
        "dialogs.insertIndex.type",
        "dialogs.lineNumbers.addLineNumbering",
        "dialogs.lineNumbers.continuous",
        "dialogs.lineNumbers.countBy",
        "dialogs.lineNumbers.fromText",
        "dialogs.lineNumbers.none",
        "dialogs.lineNumbers.options",
        "dialogs.lineNumbers.restartEachPage",
        "dialogs.lineNumbers.restartEachSection",
        "dialogs.lineNumbers.restartMode",
        "dialogs.lineNumbers.startAt",
        "dialogs.lineNumbers.suppressParagraph",
        "dialogs.lineNumbers.title",
        "dialogs.manageSources.accessDate",
        "dialogs.manageSources.author",
        "dialogs.manageSources.bibliographyPreview",
        "dialogs.manageSources.citationPreview",
        "dialogs.manageSources.city",
        "dialogs.manageSources.corporateAuthor",
        "dialogs.manageSources.delete",
        "dialogs.manageSources.doi",
        "dialogs.manageSources.edit",
        "dialogs.manageSources.emptyList",
        "dialogs.manageSources.firstName",
        "dialogs.manageSources.invalidTag",
        "dialogs.manageSources.issue",
        "dialogs.manageSources.journalName",
        "dialogs.manageSources.lastName",
        "dialogs.manageSources.middleName",
        "dialogs.manageSources.newSource",
        "dialogs.manageSources.pages",
        "dialogs.manageSources.publisher",
        "dialogs.manageSources.readOnlyNote",
        "dialogs.manageSources.saveSource",
        "dialogs.manageSources.search",
        "dialogs.manageSources.sourceType",
        "dialogs.manageSources.style",
        "dialogs.manageSources.tag",
        "dialogs.manageSources.title",
        "dialogs.manageSources.titleField",
        "dialogs.manageSources.typeArt",
        "dialogs.manageSources.typeBook",
        "dialogs.manageSources.typeBookSection",
        "dialogs.manageSources.typeCase",
        "dialogs.manageSources.typeConference",
        "dialogs.manageSources.typeDocumentFromWebsite",
        "dialogs.manageSources.typeElectronicSource",
        "dialogs.manageSources.typeFilm",
        "dialogs.manageSources.typeInterview",
        "dialogs.manageSources.typeJournal",
        "dialogs.manageSources.typeMisc",
        "dialogs.manageSources.typePatent",
        "dialogs.manageSources.typePerformance",
        "dialogs.manageSources.typePeriodical",
        "dialogs.manageSources.typeReport",
        "dialogs.manageSources.typeSoundRecording",
        "dialogs.manageSources.typeWebsite",
        "dialogs.manageSources.url",
        "dialogs.manageSources.volume",
        "dialogs.manageSources.year",
        "dialogs.markIndexEntry.boldPage",
        "dialogs.markIndexEntry.bookmark",
        "dialogs.markIndexEntry.crossReference",
        "dialogs.markIndexEntry.crossReferenceText",
        "dialogs.markIndexEntry.currentPage",
        "dialogs.markIndexEntry.invalidBookmark",
        "dialogs.markIndexEntry.invalidCrossRef",
        "dialogs.markIndexEntry.invalidMain",
        "dialogs.markIndexEntry.italicPage",
        "dialogs.markIndexEntry.mainEntry",
        "dialogs.markIndexEntry.mark",
        "dialogs.markIndexEntry.markAll",
        "dialogs.markIndexEntry.options",
        "dialogs.markIndexEntry.pageNumberFormat",
        "dialogs.markIndexEntry.pageRange",
        "dialogs.markIndexEntry.subEntry",
        "dialogs.markIndexEntry.title",
        "dialogs.markTocEntry.entry",
        "dialogs.markTocEntry.identifier",
        "dialogs.markTocEntry.invalidEntry",
        "dialogs.markTocEntry.invalidIdentifier",
        "dialogs.markTocEntry.level",
        "dialogs.markTocEntry.mark",
        "dialogs.markTocEntry.title",
        "dialogs.masterDocument.addChapter",
        "dialogs.masterDocument.chapters",
        "dialogs.masterDocument.compileBook",
        "dialogs.masterDocument.compiledCount",
        "dialogs.masterDocument.empty",
        "dialogs.masterDocument.insertSectionBreaks",
        "dialogs.masterDocument.moveDown",
        "dialogs.masterDocument.moveUp",
        "dialogs.masterDocument.readOnlyNote",
        "dialogs.masterDocument.removeLink",
        "dialogs.masterDocument.saveHint",
        "dialogs.masterDocument.title",
        "dialogs.masterDocument.unlinkInline",
        "dialogs.multilevelList.applyToSelection",
        "dialogs.multilevelList.hangingIndent",
        "dialogs.multilevelList.isLgl",
        "dialogs.multilevelList.leftIndent",
        "dialogs.multilevelList.level",
        "dialogs.multilevelList.linkStyle",
        "dialogs.multilevelList.listStyleName",
        "dialogs.multilevelList.lvlText",
        "dialogs.multilevelList.noLink",
        "dialogs.multilevelList.numFmt",
        "dialogs.multilevelList.presetChapterPrefix",
        "dialogs.multilevelList.presetDecimal",
        "dialogs.multilevelList.presetHeadingChapter",
        "dialogs.multilevelList.presetLegal",
        "dialogs.multilevelList.presetRomanAlpha",
        "dialogs.multilevelList.presets",
        "dialogs.multilevelList.preview",
        "dialogs.multilevelList.restartAfter",
        "dialogs.multilevelList.restartNever",
        "dialogs.multilevelList.startAt",
        "dialogs.multilevelList.title",
        "dialogs.tableFormula.formatGeneral",
        "dialogs.tableFormula.formulaLabel",
        "dialogs.tableFormula.invalidFormula",
        "dialogs.tableFormula.numberFormat",
        "dialogs.tableFormula.pasteFunction",
        "dialogs.tableFormula.preview",
        "dialogs.tableFormula.title",
        "dialogs.tableOfFigures.captionLabel",
        "dialogs.tableOfFigures.hyperlink",
        "dialogs.tableOfFigures.includeLabelAndNumber",
        "dialogs.tableOfFigures.title",
        "dialogs.tableSort.addLevel",
        "dialogs.tableSort.ascending",
        "dialogs.tableSort.caseSensitive",
        "dialogs.tableSort.column",
        "dialogs.tableSort.date",
        "dialogs.tableSort.descending",
        "dialogs.tableSort.hasHeaderRow",
        "dialogs.tableSort.myListHas",
        "dialogs.tableSort.noHeaderRow",
        "dialogs.tableSort.number",
        "dialogs.tableSort.removeLevel",
        "dialogs.tableSort.sortBy",
        "dialogs.tableSort.text",
        "dialogs.tableSort.thenBy",
        "dialogs.tableSort.title",
        "dialogs.tableSort.typeLabel",
        "headerFooter.footerFromBottom",
        "headerFooter.goToFooter",
        "headerFooter.goToHeader",
        "headerFooter.headerFromTop",
        "headerFooter.insertDate",
        "headerFooter.navigation",
        "headerFooter.nextSection",
        "headerFooter.position",
        "headerFooter.prevSection",
        "lists.chapterNumbering",
        "lists.continueNumbering",
        "lists.multilevelList",
        "lists.restartNumbering",
        "navigator.captions",
        "navigator.citations",
        "navigator.indexEntries",
        "navigator.subdocuments",
        "outline.manageSubdocuments",
        "outline.subdocumentBadge",
        "ribbon.groups.captions",
        "ribbon.groups.citations",
        "ribbon.groups.index",
    ];

    assert_eq!(Locale::ALL.len(), 15);
    for pair in M17_KEYS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "M17_KEYS out of order: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for &key in M17_KEYS {
        assert!(
            DESKTOP_EN_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M17 key `{key}` in DESKTOP_EN_KEYS"
        );
        assert!(
            DESKTOP_LOCALIZED_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M17 key `{key}` in DESKTOP_LOCALIZED_KEYS"
        );
        let en = lookup_desktop_key(key)
            .unwrap_or_else(|| panic!("missing M17 key `{key}` in DESKTOP_EN_KEYS"));
        assert!(!en.trim().is_empty(), "empty English value for `{key}`");
        for locale in Locale::ALL {
            let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
                panic!("missing M17 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
            });
            assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
            assert_eq!(catalog(locale).get(key), Some(localized));
            if locale != Locale::En {
                assert_ne!(localized, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
    for locale in Locale::ALL {
        let expected_dir = match locale {
            Locale::Ar | Locale::He => crate::TextDirection::Rtl,
            _ => crate::TextDirection::Ltr,
        };
        assert_eq!(catalog(locale).direction(), expected_dir);
    }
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
    for pair in DESKTOP_LOCALIZED_KEYS.windows(2) {
        assert!(
            pair[0].0 < pair[1].0,
            "DESKTOP_LOCALIZED_KEYS out of ASCII order: {:?} >= {:?}",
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
        DESKTOP_LOCALIZED_KEYS
            .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
            .is_ok(),
        "missing M18 key `{key}` in DESKTOP_LOCALIZED_KEYS"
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
    let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
        panic!("missing M18 key `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
    });
    assert!(!localized.trim().is_empty(), "empty `{key}` for {locale:?}");
    assert_eq!(resolved, localized);
    if is_invariant_standard {
        assert_eq!(resolved, en);
        return;
    }
    if locale != Locale::En {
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
            DESKTOP_LOCALIZED_KEYS
                .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
                .is_ok(),
            "missing M18 desktop key `{key}` in DESKTOP_LOCALIZED_KEYS"
        );
    }
    for locale in Locale::ALL {
        let loc = catalog(locale)
            .get(key)
            .unwrap_or_else(|| panic!("missing M18 catalog key `{key}` in {locale:?}"));
        assert!(!loc.trim().is_empty(), "empty `{key}` in {locale:?}");
        if locale != Locale::En {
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

#[test]
fn m18_desktop_keys_are_complete_across_all_fourteen_locales() {
    const M18_DESKTOP_KEYS: &[&str] = &[
        "desktop.objectSubmenu",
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
        "dialogs.compressImage.allImages",
        "dialogs.compressImage.applySelected",
        "dialogs.compressImage.customPpi",
        "dialogs.compressImage.deleteCropped",
        "dialogs.compressImage.email96",
        "dialogs.compressImage.format",
        "dialogs.compressImage.formatAuto",
        "dialogs.compressImage.noSavings",
        "dialogs.compressImage.preset",
        "dialogs.compressImage.previewSavings",
        "dialogs.compressImage.print220",
        "dialogs.compressImage.quality",
        "dialogs.compressImage.scope",
        "dialogs.compressImage.title",
        "dialogs.compressImage.web150",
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
        "dialogs.contentControl.placeholderText",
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
        "dialogs.contentControl.title",
        "dialogs.contentControl.updateItem",
        "dialogs.contentControl.valMax",
        "dialogs.contentControl.valMin",
        "dialogs.contentControl.validationRule",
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
        "dialogs.insertShape.catArrows",
        "dialogs.insertShape.catBasic",
        "dialogs.insertShape.catCallouts",
        "dialogs.insertShape.colorPresets",
        "dialogs.insertShape.fillColor",
        "dialogs.insertShape.preset",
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
        "dialogs.insertShape.strokeColor",
        "dialogs.insertShape.title",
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
        "dialogs.shapeProperties.bodyText",
        "dialogs.shapeProperties.chainBodyHint",
        "dialogs.shapeProperties.chainLinked",
        "dialogs.shapeProperties.chainStandalone",
        "dialogs.shapeProperties.internalMargins",
        "dialogs.shapeProperties.linkTarget",
        "dialogs.shapeProperties.noTargets",
        "dialogs.shapeProperties.title",
        "dialogs.shapeProperties.unlink",
        "dialogs.shapeResize.title",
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
        "equation.brackets",
        "equation.integral",
        "equation.matrix",
        "equation.sum",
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
        "insert.barcode",
        "insert.media",
        "insert.oleObject",
        "insert.shape",
        "insert.smartArt",
        "insert.textBox",
        "navigator.equations",
        "navigator.formControls",
        "navigator.mediaOle",
        "navigator.shapes",
        "navigator.smartArt",
        "picture.adjust",
        "picture.brightness",
        "picture.colorMode",
        "picture.compress",
        "picture.contrast",
        "picture.gamma",
        "picture.modeBlackWhite",
        "picture.modeGrayscale",
        "picture.modeInvert",
        "picture.modeNormal",
        "picture.modeSepia",
        "picture.modeWashout",
        "picture.resetEffects",
        "picture.saturation",
        "ribbon.equationTools",
        "ribbon.shapeFormat",
        "shape.editText",
        "shape.linkTextBox",
        "shape.stylesGroup",
        "shape.unlinkTextBox",
    ];
    const M18_CATALOG_EXTRA_KEYS: &[&str] = &[
        "disabledReason.contentLocked",
        "disabledReason.noContentControl",
        "disabledReason.noDrawing",
        "disabledReason.trackedOnly",
        "disabledReason.unavailable",
        "disabledReason.viewing",
        "ribbon.pictureTools",
        "shape.pane.noFill",
        "shape.pane.noOutline",
    ];

    assert_eq!(Locale::ALL.len(), 15);
    assert_eq!(M18_DESKTOP_KEYS.len(), 250);
    assert_m18_tables_sorted(M18_DESKTOP_KEYS);
    assert_m18_tables_sorted(M18_CATALOG_EXTRA_KEYS);

    for &key in M18_DESKTOP_KEYS {
        assert_m18_key_across_locales(key);
    }
    for &key in M18_CATALOG_EXTRA_KEYS {
        assert_m18_catalog_extra_key(key);
    }
    for locale in Locale::ALL {
        assert_m18_rtl_and_formatting(locale);
    }
}

#[test]
fn m18_task2_image_keys_exist_across_all_fourteen_locales() {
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
            if locale != Locale::En {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn jxl_compression_keys_exist_across_all_fourteen_locales() {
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
            if locale != Locale::En {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m18_task4_shape_keys_exist_across_all_fourteen_locales() {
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
            if locale != Locale::En {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m18_fix1_shape_preset_and_resize_keys_exist_across_all_fourteen_locales() {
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
            if locale != Locale::En {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m18_task5_smartart_keys_exist_across_all_fourteen_locales() {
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
            if locale != Locale::En {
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
fn m18_task7_equation_keys_exist_across_all_fourteen_locales() {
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
fn m18_task8_barcode_keys_exist_across_all_fourteen_locales() {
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
                if locale != Locale::En {
                    assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
                }
            }
        }
    }
}

#[test]
fn m18_task9_media_ole_keys_exist_across_all_fourteen_locales() {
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
            if locale != Locale::En {
                assert_ne!(loc, en, "untranslated `{key}` for {locale:?}");
            }
        }
    }
}

#[test]
fn m18_task11_form_and_navigator_keys_exist_across_all_fourteen_locales() {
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
            if locale != Locale::En {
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
fn m19_task1_i18n_keys_are_complete_across_all_fourteen_locales() {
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
            if locale != Locale::En {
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
fn m19_task9_i18n_keys_are_complete_across_all_fourteen_locales() {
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
            if locale != Locale::En {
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

fn assert_m19_key_across_locales(key: &str) {
    assert!(
        DESKTOP_EN_KEYS
            .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
            .is_ok(),
        "missing M19 key `{key}` in DESKTOP_EN_KEYS"
    );
    assert!(
        DESKTOP_LOCALIZED_KEYS
            .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
            .is_ok(),
        "missing M19 key `{key}` in DESKTOP_LOCALIZED_KEYS"
    );
    let en = lookup_desktop_key(key).unwrap_or_else(|| panic!("missing M19 EN key `{key}`"));
    assert!(!en.trim().is_empty(), "empty M19 EN value for `{key}`");
    for locale in Locale::ALL {
        let resolved = catalog(locale)
            .get(key)
            .unwrap_or_else(|| panic!("missing M19 `{key}` in catalog for {locale:?}"));
        let localized = lookup_desktop_key_for_locale(locale, key).unwrap_or_else(|| {
            panic!("missing M19 `{key}` in DESKTOP_LOCALIZED_KEYS for {locale:?}")
        });
        assert_eq!(resolved, localized);
        assert!(
            !localized.trim().is_empty(),
            "empty M19 `{key}` for {locale:?}"
        );
        if locale != Locale::En {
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

#[test]
fn m19_desktop_keys_are_complete_across_all_fourteen_locales() {
    const M19_DESKTOP_KEYS: &[&str] = &[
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
        "dialogs.hyphenation.wordSpacingHeading",
        "dialogs.hyphenation.wordSpacingMax",
        "dialogs.hyphenation.wordSpacingMin",
        "dialogs.hyphenation.zone",
        "dialogs.settings.proofingAllowRemote",
        "dialogs.settings.proofingAllowRemoteWarning",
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
        "dialogs.settings.proofingHyphenationTag",
        "dialogs.settings.proofingInstallDict",
        "dialogs.settings.proofingInstallPickAff",
        "dialogs.settings.proofingInstallPickDic",
        "dialogs.settings.proofingLanguageToolHeading",
        "dialogs.settings.proofingLtConnected",
        "dialogs.settings.proofingLtEnable",
        "dialogs.settings.proofingLtEndpoint",
        "dialogs.settings.proofingLtInvalidEndpoint",
        "dialogs.settings.proofingLtTest",
        "dialogs.settings.proofingLtTimeout",
        "dialogs.settings.proofingLtUnreachable",
        "dialogs.settings.proofingRemoveDict",
        "dialogs.settings.proofingTab",
        "dialogs.settings.proofingThesaurusTag",
        "dialogs.settings.proofingUser",
        "dialogs.settings.proofingWordCount",
        "dialogs.thesaurus.antonyms",
        "dialogs.thesaurus.back",
        "dialogs.thesaurus.enterWord",
        "dialogs.thesaurus.lookUp",
        "dialogs.thesaurus.noResults",
        "dialogs.thesaurus.replace",
        "dialogs.thesaurus.selectSynonym",
        "dialogs.thesaurus.synonyms",
        "dialogs.thesaurus.title",
        "dialogs.thesaurus.wordLabel",
        "proofing.categoryGrammar",
        "proofing.categorySpelling",
        "proofing.categoryStyle",
        "proofing.grammarCheckLt",
        "proofing.grammarDisableRule",
        "proofing.grammarRule",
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
        "ribbon.slots.hyphenation",
        "ribbon.slots.thesaurus",
    ];

    assert_eq!(Locale::ALL.len(), 15);
    assert_m18_tables_sorted(M19_DESKTOP_KEYS);
    for &key in M19_DESKTOP_KEYS {
        assert_m19_key_across_locales(key);
    }
    for locale in Locale::ALL {
        assert_m19_rtl_and_formatting(locale);
    }
}

#[test]
fn m20_desktop_keys_are_complete_across_all_fourteen_locales() {
    const M20_DESKTOP_KEYS: &[&str] = &[
        "dialogs.merge.baseDocument",
        "dialogs.merge.conflictPolicy",
        "dialogs.merge.keepBoth",
        "dialogs.merge.oursDocument",
        "dialogs.merge.preferOurs",
        "dialogs.merge.preferTheirs",
        "dialogs.merge.runMerge",
        "dialogs.merge.theirsDocument",
        "dialogs.merge.title",
        "dialogs.print.colorBlackText",
        "dialogs.print.colorColor",
        "dialogs.print.colorGrayscale",
        "dialogs.print.colorMode",
        "dialogs.print.commentsEndOfDocument",
        "dialogs.print.commentsEndOfPage",
        "dialogs.print.commentsInMargins",
        "dialogs.print.commentsMode",
        "dialogs.print.commentsNone",
        "dialogs.print.duplex",
        "dialogs.print.duplexLongEdge",
        "dialogs.print.duplexShortEdge",
        "dialogs.print.duplexSimplex",
        "dialogs.print.printer",
        "dialogs.print.tray",
        "dialogs.privacy.acceptRevisions",
        "dialogs.privacy.appProps",
        "dialogs.privacy.cleanNotice",
        "dialogs.privacy.comments",
        "dialogs.privacy.coreProps",
        "dialogs.privacy.customProps",
        "dialogs.privacy.imageMeta",
        "dialogs.privacy.printerSettings",
        "dialogs.privacy.rsids",
        "dialogs.privacy.scrubAction",
        "dialogs.privacy.scrubComplete",
        "dialogs.privacy.title",
        "dialogs.redaction.applyAndExport",
        "dialogs.redaction.clearAll",
        "dialogs.redaction.dpi",
        "dialogs.redaction.empty",
        "dialogs.redaction.markSelection",
        "dialogs.redaction.marksCount",
        "dialogs.redaction.removeMark",
        "dialogs.redaction.stripMetadata",
        "dialogs.redaction.style",
        "dialogs.redaction.styleBlack",
        "dialogs.redaction.styleWhite",
        "dialogs.redaction.title",
        "dialogs.redaction.warningIrreversible",
        "exportLoss.body",
        "exportLoss.continueExport",
        "exportLoss.loss.commentsAndRevisions",
        "exportLoss.loss.contentControlsAndFields",
        "exportLoss.loss.drawingsAndShapes",
        "exportLoss.loss.headersFootersAndSections",
        "exportLoss.loss.mathEquations",
        "exportLoss.loss.stylesAndFormatting",
        "exportLoss.saveAsDocx",
        "exportLoss.title",
        "ribbon.slots.merge",
        "ribbon.slots.privacy",
        "ribbon.slots.redact",
        "toolbar.exportEpub",
        "toolbar.exportHtml",
        "toolbar.exportHwpx",
        "toolbar.exportRtf",
        "toolbar.exportTxt",
    ];

    assert_eq!(Locale::ALL.len(), 15);
    assert_m18_tables_sorted(M20_DESKTOP_KEYS);
    for &key in M20_DESKTOP_KEYS {
        assert_m19_key_across_locales(key);
    }
    for locale in Locale::ALL {
        let expected_dir = match locale {
            Locale::Ar | Locale::He => crate::TextDirection::Rtl,
            _ => crate::TextDirection::Ltr,
        };
        let cat = catalog(locale);
        assert_eq!(locale.direction(), expected_dir);
        assert_eq!(cat.direction(), expected_dir);
        for (key, args, expected_sub) in [
            (
                "dialogs.privacy.acceptRevisions",
                &[("count", "3")][..],
                "3",
            ),
            ("dialogs.privacy.comments", &[("count", "2")][..], "2"),
            ("dialogs.privacy.customProps", &[("count", "4")][..], "4"),
            ("dialogs.privacy.imageMeta", &[("count", "5")][..], "5"),
            ("dialogs.privacy.rsids", &[("count", "12")][..], "12"),
            ("dialogs.redaction.marksCount", &[("count", "7")][..], "7"),
            (
                "exportLoss.body",
                &[("name", "Report.docx"), ("format", "RTF")][..],
                "Report.docx",
            ),
        ] {
            let formatted = cat
                .format(key, args)
                .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
            assert!(
                formatted.contains(expected_sub) && !formatted.contains('{'),
                "{key} bad formatting in {locale:?}: `{formatted}`"
            );
        }
    }
}

#[test]
fn phase4_gap_closure_desktop_keys_exist_sorted_and_localized_across_all_14_locales() {
    const PHASE4_GAP_KEYS: &[&str] = &[
        "common.remove",
        "dialogs.font.optionOff",
        "dialogs.font.optionOn",
        "dialogs.insertShape.presetSnip1Rect",
        "dialogs.insertShape.presetWedgeRoundRectCallout",
        "dialogs.invalidNumber",
        "dialogs.print.systemDefault",
        "dialogs.print.trayAuto",
        "dialogs.redaction.appliedToDocument",
        "dialogs.redaction.appliedToDocumentWithSkipped",
        "dialogs.redaction.applyToDocument",
        "dialogs.redaction.areaHeight",
        "dialogs.redaction.areaPage",
        "dialogs.redaction.areaWidth",
        "dialogs.redaction.areaX",
        "dialogs.redaction.areaY",
        "dialogs.redaction.exportedSanitizedPdf",
        "dialogs.redaction.markBlock",
        "dialogs.redaction.markPageArea",
        "dialogs.redaction.markPageAreaAction",
        "dialogs.redaction.markTextSpan",
        "dialogs.redaction.moreMarks",
        "dialogs.tableStyle.title",
        "dialogs.validation.invalidColor",
        "exportLoss.format.epub",
        "exportLoss.format.fodt",
        "exportLoss.format.html",
        "exportLoss.format.hwpx",
        "exportLoss.format.markdown",
        "exportLoss.format.odt",
        "exportLoss.format.rtf",
        "exportLoss.format.txt",
        "exportLoss.loss.embeddedObjectsAndMacros",
        "findReplace.findNext",
        "findReplace.findWhat",
        "findReplace.replaceAll",
        "nativeDialog.exportEpub",
        "nativeDialog.exportFodt",
        "nativeDialog.exportHtml",
        "nativeDialog.exportHwpx",
        "nativeDialog.exportMarkdown",
        "nativeDialog.exportOdt",
        "nativeDialog.exportPdf",
        "nativeDialog.exportRedactedPdf",
        "nativeDialog.exportRtf",
        "nativeDialog.exportTxt",
        "nativeDialog.mergeDocx",
        "stylesDialog.cellShading",
        "stylesDialog.colBandSize",
        "stylesDialog.region",
        "stylesDialog.rowBandSize",
        "validation.requiredField",
    ];

    assert_m18_tables_sorted(PHASE4_GAP_KEYS);
    for &key in PHASE4_GAP_KEYS {
        assert_m19_key_across_locales(key);
    }
    for locale in Locale::ALL {
        let cat = catalog(locale);
        for (key, args, needle) in [
            (
                "dialogs.redaction.appliedToDocument",
                &[("count", "3")][..],
                "3",
            ),
            (
                "dialogs.redaction.appliedToDocumentWithSkipped",
                &[("count", "2"), ("skipped", "1")][..],
                "2",
            ),
            (
                "dialogs.redaction.exportedSanitizedPdf",
                &[("path", "out.pdf")][..],
                "out.pdf",
            ),
            ("dialogs.redaction.markBlock", &[("id", "42")][..], "42"),
            (
                "dialogs.redaction.markTextSpan",
                &[("start", "5"), ("end", "9")][..],
                "5",
            ),
            ("dialogs.redaction.moreMarks", &[("count", "4")][..], "4"),
        ] {
            let formatted = cat
                .format(key, args)
                .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
            assert!(
                formatted.contains(needle) && !formatted.contains('{'),
                "{key} bad placeholder formatting in {locale:?}: `{formatted}`"
            );
        }
    }
}

#[test]
fn editor_mode_menu_keys_exist_and_are_non_empty_across_all_14_locales() {
    const MODE_KEYS: &[&str] = &[
        "editorMode.editing",
        "editorMode.editingDesc",
        "editorMode.menuTooltip",
        "editorMode.reviewing",
        "editorMode.reviewingDesc",
        "editorMode.viewing",
        "editorMode.viewingDesc",
        "view.editorMode",
    ];
    assert_m18_tables_sorted(MODE_KEYS);
    for &key in MODE_KEYS {
        assert_m19_key_across_locales(key);
    }
}

#[test]
fn file_exit_key_exists_and_is_non_empty_across_all_14_locales() {
    assert_eq!(catalog(Locale::En).translate("file.exit"), "Exit");
    assert_m19_key_across_locales("file.exit");
}

#[test]
fn font_viewer_keys_exist_and_are_non_empty_across_all_14_locales() {
    const KEYS: &[&str] = &[
        "fontViewer.defaultSample",
        "fontViewer.newStyleWithFont",
        "fontViewer.noFonts",
        "fontViewer.sampleText",
        "fontViewer.title",
        "tools.fontViewer",
    ];
    assert_m18_tables_sorted(KEYS);
    for &key in KEYS {
        assert_m19_key_across_locales(key);
    }
    assert_eq!(
        catalog(Locale::En).translate("fontViewer.title"),
        "Font Viewer"
    );
    assert_eq!(
        catalog(Locale::En).translate("tools.fontViewer"),
        "Font Viewer…"
    );
}

#[test]
fn help_keys_exist_and_are_localized_across_all_14_locales() {
    const KEYS: &[&str] = &[
        "help.checkForUpdates",
        "help.dialogButton",
        "help.dialogTooltip",
        "help.howTo",
        "help.onlineHelp",
        "help.pickModeHint",
        "update.availablePrompt",
        "update.cancel",
        "update.checkError",
        "update.checking",
        "update.currentVersion",
        "update.downloadAndInstall",
        "update.downloadError",
        "update.downloading",
        "update.downloadingUnknownSize",
        "update.installNow",
        "update.installerInfo",
        "update.launchError",
        "update.newVersion",
        "update.noAssetNotice",
        "update.openReleasePage",
        "update.readyToInstall",
        "update.releaseNotes",
        "update.retry",
        "update.skipVersion",
        "update.title",
        "update.titleAvailable",
        "update.upToDate",
        "update.verifying",
        "update.viewReleaseNotes",
    ];
    assert_m18_tables_sorted(KEYS);
    for &key in KEYS {
        assert_m19_key_across_locales(key);
    }
    assert_eq!(catalog(Locale::En).translate("help.dialogButton"), "Help…");
    assert_eq!(
        catalog(Locale::En).translate("help.onlineHelp"),
        "Online Help…"
    );
    assert_eq!(catalog(Locale::En).translate("help.howTo"), "How to…");
}

#[test]
fn task7_page_sizes_and_template_prompt_keys_exist_across_all_14_locales() {
    const TASK7_KEYS: &[&str] = &[
        "dialogs.pageSetup.pageSizes.a6",
        "dialogs.pageSetup.pageSizes.b4",
        "dialogs.pageSetup.pageSizes.c5",
        "dialogs.pageSetup.pageSizes.dl",
        "dialogs.pageSetup.pageSizes.folio",
        "dialogs.pageSetup.pageSizes.govLetter",
        "dialogs.pageSetup.pageSizes.hagaki",
        "dialogs.pageSetup.pageSizes.jisB4",
        "dialogs.pageSetup.pageSizes.jisB5",
        "dialogs.pageSetup.pageSizes.oficio",
        "dialogs.pageSetup.pageSizes.prc16k",
        "dialogs.pageSetup.pageSizes.prc32k",
        "dialogs.pageSetup.pageSizes.quarto",
        "dialogs.pageSetup.pageSizes.statement",
        "dialogs.pageSetup.pageSizes.tabloid",
        "proofing.switchTemplateNo",
        "proofing.switchTemplatePromptBody",
        "proofing.switchTemplatePromptTitle",
        "proofing.switchTemplateYes",
    ];
    assert_m18_tables_sorted(TASK7_KEYS);
    for &key in TASK7_KEYS {
        assert_m19_key_across_locales(key);
    }
    for locale in Locale::ALL {
        for &key in &TASK7_KEYS[..15] {
            let text = catalog(locale).translate(key);
            assert!(
                !text.contains(['(', ')', '（', '）']),
                "paper format key `{key}` in {:?} must not hardcode parenthesized dimensions: {text}",
                locale
            );
        }
        let formatted = catalog(locale)
            .format(
                "proofing.switchTemplatePromptBody",
                &[("template", "de/Normal.dotx")],
            )
            .expect("template prompt body formats");
        assert!(formatted.contains("de/Normal.dotx"));
        assert!(!formatted.contains('{'));
    }
}

#[test]
fn ui_simplification_and_onboarding_keys_exist_across_all_14_locales() {
    const KEYS: &[&str] = &[
        "dialogs.settings.featuresEnableAll",
        "dialogs.settings.featuresEnabledCount",
        "dialogs.settings.featuresMinimal",
        "dialogs.settings.featuresRunWizard",
        "dialogs.settings.featuresSubtitle",
        "dialogs.settings.featuresTab",
        "disabledReason.featureHidden",
        "features.group.advancedTables.desc",
        "features.group.advancedTables.name",
        "features.group.advancedTables.question",
        "features.group.designAndBackground.desc",
        "features.group.designAndBackground.name",
        "features.group.designAndBackground.question",
        "features.group.desktopPublishing.desc",
        "features.group.desktopPublishing.name",
        "features.group.desktopPublishing.question",
        "features.group.forms.desc",
        "features.group.forms.name",
        "features.group.forms.question",
        "features.group.largeDocuments.desc",
        "features.group.largeDocuments.name",
        "features.group.largeDocuments.question",
        "features.group.math.desc",
        "features.group.math.name",
        "features.group.math.question",
        "features.group.multiFormatExport.desc",
        "features.group.multiFormatExport.name",
        "features.group.multiFormatExport.question",
        "features.group.multiLanguage.desc",
        "features.group.multiLanguage.name",
        "features.group.multiLanguage.question",
        "features.group.reviewing.desc",
        "features.group.reviewing.name",
        "features.group.reviewing.question",
        "features.group.scientific.desc",
        "features.group.scientific.name",
        "features.group.scientific.question",
        "features.group.securityPrivacy.desc",
        "features.group.securityPrivacy.name",
        "features.group.securityPrivacy.question",
        "features.group.shapesAndObjects.desc",
        "features.group.shapesAndObjects.name",
        "features.group.shapesAndObjects.question",
        "features.group.smartGraphics.desc",
        "features.group.smartGraphics.name",
        "features.group.smartGraphics.question",
        "features.group.stylesAndTemplates.desc",
        "features.group.stylesAndTemplates.name",
        "features.group.stylesAndTemplates.question",
        "onboarding.back",
        "onboarding.documentsHeading",
        "onboarding.documentsSubtitle",
        "onboarding.finish",
        "onboarding.languageHeading",
        "onboarding.languageSubtitle",
        "onboarding.next",
        "onboarding.presetAcademic",
        "onboarding.presetAcademicDesc",
        "onboarding.presetBusiness",
        "onboarding.presetBusinessDesc",
        "onboarding.presetFull",
        "onboarding.presetFullDesc",
        "onboarding.presetMinimal",
        "onboarding.presetMinimalDesc",
        "onboarding.skip",
        "onboarding.stepDocuments",
        "onboarding.stepLanguage",
        "onboarding.stepSummary",
        "onboarding.stepTools",
        "onboarding.stepWelcome",
        "onboarding.summaryCount",
        "onboarding.summaryHeading",
        "onboarding.summaryHint",
        "onboarding.summaryLanguage",
        "onboarding.summaryMinimalOnly",
        "onboarding.title",
        "onboarding.toolsHeading",
        "onboarding.toolsSubtitle",
        "onboarding.welcomeHeading",
        "onboarding.welcomeSubtitle",
    ];
    assert_m18_tables_sorted(KEYS);
    for &key in KEYS {
        assert_m19_key_across_locales(key);
    }
    for locale in Locale::ALL {
        let feat_count = catalog(locale)
            .format(
                "dialogs.settings.featuresEnabledCount",
                &[("enabled", "3"), ("total", "14")],
            )
            .expect("featuresEnabledCount must format");
        assert!(feat_count.contains('3') && feat_count.contains("14"));
        assert!(!feat_count.contains('{'));

        let wiz_count = catalog(locale)
            .format(
                "onboarding.summaryCount",
                &[("count", "4"), ("total", "14")],
            )
            .expect("onboarding.summaryCount must format");
        assert!(wiz_count.contains('4') && wiz_count.contains("14"));
        assert!(!wiz_count.contains('{'));

        let wiz_lang = catalog(locale)
            .format("onboarding.summaryLanguage", &[("language", "Deutsch")])
            .expect("onboarding.summaryLanguage must format");
        assert!(wiz_lang.contains("Deutsch"));
        assert!(!wiz_lang.contains('{'));
    }
}

#[test]
fn wave1c_master_document_keys_exist_sorted_and_localized_across_all_14_locales() {
    const WAVE1C_KEYS: &[&str] = &[
        "desktop.masterCreateSubdoc",
        "desktop.masterExpandCollapse",
        "desktop.masterInsertSubdoc",
        "desktop.masterMergeSubdocs",
        "desktop.masterShowDocument",
        "desktop.masterSplitSubdoc",
        "desktop.masterToggleLock",
        "desktop.masterUnlinkSubdoc",
        "dialogs.masterDocument.badgeLocked",
        "dialogs.masterDocument.badgeModified",
        "dialogs.masterDocument.badgeReadOnly",
        "dialogs.masterDocument.collapseAll",
        "dialogs.masterDocument.createFromSelection",
        "dialogs.masterDocument.expandAll",
        "dialogs.masterDocument.lockToggle",
        "dialogs.masterDocument.mergeSelected",
        "dialogs.masterDocument.splitSelected",
        "dialogs.masterDocument.statusCollapsed",
        "dialogs.masterDocument.statusExpanded",
        "dialogs.masterDocument.subdocLockedError",
        "dialogs.masterDocument.unlockToggle",
        "dialogs.masterDocument.unsavedSubdocsError",
        "outline.collapseSubdocuments",
        "outline.createSubdocument",
        "outline.expandSubdocuments",
        "outline.hideDocument",
        "outline.insertSubdocument",
        "outline.lockSubdocument",
        "outline.mergeSubdocuments",
        "outline.showDocument",
        "outline.splitSubdocument",
        "outline.unlinkSubdocument",
        "outline.unlockSubdocument",
    ];

    assert_eq!(WAVE1C_KEYS.len(), 33);
    assert_m18_tables_sorted(WAVE1C_KEYS);
    for &key in WAVE1C_KEYS {
        assert_m19_key_across_locales(key);
    }

    for locale in Locale::ALL {
        let cat = catalog(locale);
        for &key in WAVE1C_KEYS {
            let text = cat.translate(key);
            if key == "dialogs.masterDocument.statusExpanded" {
                assert!(
                    text.contains("{count}"),
                    "`{key}` in {locale:?} missing {{count}} placeholder: `{text}`"
                );
                let formatted = cat
                    .format(key, &[("count", "5")])
                    .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                assert!(
                    formatted.contains('5') && !formatted.contains('{') && !formatted.contains('}'),
                    "`{key}` bad formatting in {locale:?}: `{formatted}`"
                );
            } else {
                assert!(
                    !text.contains('{') && !text.contains('}'),
                    "`{key}` in {locale:?} unexpected placeholder brace: `{text}`"
                );
            }
        }
    }
}

#[test]
fn master_conversion_keys_exist_sorted_and_localized_across_all_14_locales() {
    const MASTER_CONVERSION_KEYS: &[&str] = &[
        "dialogs.convertMaster.addSplit",
        "dialogs.convertMaster.allPages",
        "dialogs.convertMaster.browseFolder",
        "dialogs.convertMaster.busyCreating",
        "dialogs.convertMaster.continuationPageHint",
        "dialogs.convertMaster.copyNotice",
        "dialogs.convertMaster.createButton",
        "dialogs.convertMaster.createdSummary",
        "dialogs.convertMaster.errorAlreadyMaster",
        "dialogs.convertMaster.errorExists",
        "dialogs.convertMaster.errorFolderRequired",
        "dialogs.convertMaster.errorMaxSubdocs",
        "dialogs.convertMaster.errorNoSplits",
        "dialogs.convertMaster.errorOriginalCollision",
        "dialogs.convertMaster.everyNPages",
        "dialogs.convertMaster.filenamePrefix",
        "dialogs.convertMaster.footerSummary",
        "dialogs.convertMaster.frontMatterRow",
        "dialogs.convertMaster.goToPage",
        "dialogs.convertMaster.keepPreamble",
        "dialogs.convertMaster.layoutAllInSubfolder",
        "dialogs.convertMaster.layoutSameFolder",
        "dialogs.convertMaster.layoutSubdocsInSubfolder",
        "dialogs.convertMaster.masterFilename",
        "dialogs.convertMaster.moveNextPage",
        "dialogs.convertMaster.movePrevPage",
        "dialogs.convertMaster.nextDocStart",
        "dialogs.convertMaster.openAfterCreate",
        "dialogs.convertMaster.overwriteExisting",
        "dialogs.convertMaster.pageBadge",
        "dialogs.convertMaster.pageRange",
        "dialogs.convertMaster.placementLabel",
        "dialogs.convertMaster.presetCustom",
        "dialogs.convertMaster.presetHeading1",
        "dialogs.convertMaster.presetHeading2",
        "dialogs.convertMaster.presetHeading3",
        "dialogs.convertMaster.presetLabel",
        "dialogs.convertMaster.presetPages",
        "dialogs.convertMaster.presetSections",
        "dialogs.convertMaster.prevDocEnd",
        "dialogs.convertMaster.previewBoundaryTitle",
        "dialogs.convertMaster.removeSplit",
        "dialogs.convertMaster.resetSuggested",
        "dialogs.convertMaster.splitBadge",
        "dialogs.convertMaster.splitBoundaries",
        "dialogs.convertMaster.splitListHeader",
        "dialogs.convertMaster.subfolderName",
        "dialogs.convertMaster.targetFolder",
        "dialogs.convertMaster.title",
        "dialogs.convertMasterPrompt.convertButton",
        "dialogs.convertMasterPrompt.copyNote",
        "dialogs.convertMasterPrompt.dontAskAgain",
        "dialogs.convertMasterPrompt.message",
        "dialogs.convertMasterPrompt.messageWithTocIndex",
        "dialogs.convertMasterPrompt.notNow",
        "dialogs.convertMasterPrompt.title",
        "dialogs.settings.offerMasterDocConversion",
        "disabledReason.alreadyMasterDocument",
        "tools.convertToMaster",
    ];

    assert_eq!(MASTER_CONVERSION_KEYS.len(), 59);
    assert_m18_tables_sorted(MASTER_CONVERSION_KEYS);

    let en_imported: std::collections::BTreeSet<&str> =
        catalog(Locale::En).imported_keys().collect();
    for &key in MASTER_CONVERSION_KEYS {
        assert!(
            !en_imported.contains(key),
            "master conversion key `{key}` must not collide with locales/*.json"
        );
        assert_m19_key_across_locales(key);
    }

    for locale in Locale::ALL {
        let cat = catalog(locale);
        for &key in MASTER_CONVERSION_KEYS {
            let text = cat.translate(key);
            match key {
                "dialogs.convertMaster.createdSummary"
                | "dialogs.convertMaster.everyNPages"
                | "dialogs.convertMaster.footerSummary"
                | "dialogs.convertMaster.splitListHeader" => {
                    assert!(
                        text.contains("{count}"),
                        "`{key}` in {locale:?} missing {{count}} placeholder: `{text}`"
                    );
                    let formatted = cat
                        .format(key, &[("count", "4")])
                        .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                    assert!(
                        formatted.contains('4')
                            && !formatted.contains('{')
                            && !formatted.contains('}'),
                        "`{key}` bad formatting in {locale:?}: `{formatted}`"
                    );
                }
                "dialogs.convertMaster.errorMaxSubdocs" => {
                    assert!(
                        text.contains("{max}"),
                        "`{key}` in {locale:?} missing {{max}} placeholder: `{text}`"
                    );
                    let formatted = cat
                        .format(key, &[("max", "64")])
                        .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                    assert!(
                        formatted.contains("64")
                            && !formatted.contains('{')
                            && !formatted.contains('}'),
                        "`{key}` bad formatting in {locale:?}: `{formatted}`"
                    );
                }
                "dialogs.convertMaster.nextDocStart" | "dialogs.convertMaster.prevDocEnd" => {
                    assert!(
                        text.contains("{name}") && text.contains("{page}"),
                        "`{key}` in {locale:?} missing placeholders: `{text}`"
                    );
                    let formatted = cat
                        .format(key, &[("name", "Chapter 1"), ("page", "3")])
                        .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                    assert!(
                        formatted.contains("Chapter 1")
                            && formatted.contains('3')
                            && !formatted.contains('{')
                            && !formatted.contains('}'),
                        "`{key}` bad formatting in {locale:?}: `{formatted}`"
                    );
                }
                "dialogs.convertMaster.pageBadge" => {
                    assert!(
                        text.contains("{page}"),
                        "`{key}` in {locale:?} missing {{page}} placeholder: `{text}`"
                    );
                    let formatted = cat
                        .format(key, &[("page", "7")])
                        .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                    assert!(
                        formatted.contains('7')
                            && !formatted.contains('{')
                            && !formatted.contains('}'),
                        "`{key}` bad formatting in {locale:?}: `{formatted}`"
                    );
                }
                "dialogs.convertMaster.pageRange" => {
                    assert!(
                        text.contains("{start}")
                            && text.contains("{end}")
                            && text.contains("{count}"),
                        "`{key}` in {locale:?} missing placeholders: `{text}`"
                    );
                    let formatted = cat
                        .format(key, &[("start", "2"), ("end", "5"), ("count", "4")])
                        .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                    assert!(
                        formatted.contains('2')
                            && formatted.contains('5')
                            && formatted.contains('4')
                            && !formatted.contains('{')
                            && !formatted.contains('}'),
                        "`{key}` bad formatting in {locale:?}: `{formatted}`"
                    );
                }
                "dialogs.convertMasterPrompt.message"
                | "dialogs.convertMasterPrompt.messageWithTocIndex" => {
                    assert!(
                        text.contains("{pages}") && text.contains("{chapters}"),
                        "`{key}` in {locale:?} missing placeholders: `{text}`"
                    );
                    let formatted = cat
                        .format(key, &[("pages", "120"), ("chapters", "8")])
                        .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                    assert!(
                        formatted.contains("120")
                            && formatted.contains('8')
                            && !formatted.contains('{')
                            && !formatted.contains('}'),
                        "`{key}` bad formatting in {locale:?}: `{formatted}`"
                    );
                }
                _ => {
                    assert!(
                        !text.contains('{') && !text.contains('}'),
                        "`{key}` in {locale:?} unexpected placeholder brace: `{text}`"
                    );
                }
            }
        }
    }
}

#[test]
fn multi_open_prompt_keys_exist_sorted_and_localized_across_all_14_locales() {
    const MULTI_OPEN_PROMPT_KEYS: &[&str] = &[
        "dialogs.multiOpenPrompt.createMasterButton",
        "dialogs.multiOpenPrompt.createdMasterBanner",
        "dialogs.multiOpenPrompt.docxOnlyNote",
        "dialogs.multiOpenPrompt.fileCount",
        "dialogs.multiOpenPrompt.message",
        "dialogs.multiOpenPrompt.moveDown",
        "dialogs.multiOpenPrompt.moveUp",
        "dialogs.multiOpenPrompt.noDocxError",
        "dialogs.multiOpenPrompt.nonDestructiveNote",
        "dialogs.multiOpenPrompt.openAllEditorsButton",
        "dialogs.multiOpenPrompt.openedEditorsBanner",
        "dialogs.multiOpenPrompt.title",
    ];

    assert_eq!(MULTI_OPEN_PROMPT_KEYS.len(), 12);
    assert_m18_tables_sorted(MULTI_OPEN_PROMPT_KEYS);

    let en_imported: std::collections::BTreeSet<&str> =
        catalog(Locale::En).imported_keys().collect();
    for &key in MULTI_OPEN_PROMPT_KEYS {
        assert!(
            !en_imported.contains(key),
            "multi-open prompt key `{key}` must not collide with locales/*.json"
        );
        assert_m19_key_across_locales(key);
    }

    for locale in Locale::ALL {
        let cat = catalog(locale);
        for &key in MULTI_OPEN_PROMPT_KEYS {
            let text = cat.translate(key);
            match key {
                "dialogs.multiOpenPrompt.createdMasterBanner"
                | "dialogs.multiOpenPrompt.fileCount"
                | "dialogs.multiOpenPrompt.message"
                | "dialogs.multiOpenPrompt.openedEditorsBanner" => {
                    assert!(
                        text.contains("{count}"),
                        "`{key}` in {locale:?} missing {{count}} placeholder: `{text}`"
                    );
                    let formatted = cat
                        .format(key, &[("count", "3")])
                        .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                    assert!(
                        formatted.contains('3')
                            && !formatted.contains('{')
                            && !formatted.contains('}'),
                        "`{key}` bad formatting in {locale:?}: `{formatted}`"
                    );
                }
                "dialogs.multiOpenPrompt.docxOnlyNote" => {
                    assert!(
                        text.contains("{docxCount}") && text.contains("{totalCount}"),
                        "`{key}` in {locale:?} missing placeholders: `{text}`"
                    );
                    let formatted = cat
                        .format(key, &[("docxCount", "2"), ("totalCount", "5")])
                        .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                    assert!(
                        formatted.contains('2')
                            && formatted.contains('5')
                            && !formatted.contains('{')
                            && !formatted.contains('}'),
                        "`{key}` bad formatting in {locale:?}: `{formatted}`"
                    );
                }
                _ => {
                    assert!(
                        !text.contains('{') && !text.contains('}'),
                        "`{key}` in {locale:?} unexpected placeholder brace: `{text}`"
                    );
                }
            }
        }
    }
}

#[test]
fn master_template_batch_keys_exist_sorted_and_localized_across_all_14_locales() {
    const MASTER_TEMPLATE_KEYS: &[&str] = &[
        "desktop.masterApplyTemplateToAll",
        "dialogs.masterDocument.applyTemplate",
        "dialogs.masterTemplate.applyButton",
        "dialogs.masterTemplate.applyPageSetup",
        "dialogs.masterTemplate.applyTheme",
        "dialogs.masterTemplate.attachTemplate",
        "dialogs.masterTemplate.browseTemplate",
        "dialogs.masterTemplate.errorNoSubdocs",
        "dialogs.masterTemplate.errorTemplateRequired",
        "dialogs.masterTemplate.modeApplyTemplate",
        "dialogs.masterTemplate.modeSyncFromMaster",
        "dialogs.masterTemplate.optionsHeading",
        "dialogs.masterTemplate.overwriteStyles",
        "dialogs.masterTemplate.personalTemplates",
        "dialogs.masterTemplate.resultSummary",
        "dialogs.masterTemplate.resultSummaryWithMaster",
        "dialogs.masterTemplate.resultSummaryWithMasterAndSkipped",
        "dialogs.masterTemplate.resultSummaryWithSkipped",
        "dialogs.masterTemplate.scopeSummary",
        "dialogs.masterTemplate.scopeSummaryWithLocked",
        "dialogs.masterTemplate.sourceHeading",
        "dialogs.masterTemplate.templatePath",
        "dialogs.masterTemplate.templatePathPlaceholder",
        "dialogs.masterTemplate.title",
        "dialogs.masterTemplate.updateStylesOnOpen",
    ];

    assert_eq!(MASTER_TEMPLATE_KEYS.len(), 25);
    assert_m18_tables_sorted(MASTER_TEMPLATE_KEYS);

    let en_imported: std::collections::BTreeSet<&str> =
        catalog(Locale::En).imported_keys().collect();
    for &key in MASTER_TEMPLATE_KEYS {
        assert!(
            !en_imported.contains(key),
            "master template key `{key}` must not collide with locales/*.json"
        );
        assert_m19_key_across_locales(key);
    }

    for locale in Locale::ALL {
        let cat = catalog(locale);
        for &key in MASTER_TEMPLATE_KEYS {
            let text = cat.translate(key);
            match key {
                "dialogs.masterTemplate.resultSummary"
                | "dialogs.masterTemplate.resultSummaryWithMaster" => {
                    assert!(
                        text.contains("{updated}"),
                        "`{key}` in {locale:?} missing {{updated}} placeholder: `{text}`"
                    );
                    let formatted = cat
                        .format(key, &[("updated", "4")])
                        .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                    assert!(
                        formatted.contains('4')
                            && !formatted.contains('{')
                            && !formatted.contains('}'),
                        "`{key}` bad formatting in {locale:?}: `{formatted}`"
                    );
                }
                "dialogs.masterTemplate.resultSummaryWithMasterAndSkipped"
                | "dialogs.masterTemplate.resultSummaryWithSkipped" => {
                    assert!(
                        text.contains("{updated}") && text.contains("{skipped}"),
                        "`{key}` in {locale:?} missing placeholders: `{text}`"
                    );
                    let formatted = cat
                        .format(key, &[("updated", "4"), ("skipped", "2")])
                        .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                    assert!(
                        formatted.contains('4')
                            && formatted.contains('2')
                            && !formatted.contains('{')
                            && !formatted.contains('}'),
                        "`{key}` bad formatting in {locale:?}: `{formatted}`"
                    );
                }
                "dialogs.masterTemplate.scopeSummary" => {
                    assert!(
                        text.contains("{writable}"),
                        "`{key}` in {locale:?} missing {{writable}} placeholder: `{text}`"
                    );
                    let formatted = cat
                        .format(key, &[("writable", "5")])
                        .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                    assert!(
                        formatted.contains('5')
                            && !formatted.contains('{')
                            && !formatted.contains('}'),
                        "`{key}` bad formatting in {locale:?}: `{formatted}`"
                    );
                }
                "dialogs.masterTemplate.scopeSummaryWithLocked" => {
                    assert!(
                        text.contains("{writable}") && text.contains("{locked}"),
                        "`{key}` in {locale:?} missing placeholders: `{text}`"
                    );
                    let formatted = cat
                        .format(key, &[("writable", "5"), ("locked", "1")])
                        .unwrap_or_else(|e| panic!("{key} format in {locale:?}: {e}"));
                    assert!(
                        formatted.contains('5')
                            && formatted.contains('1')
                            && !formatted.contains('{')
                            && !formatted.contains('}'),
                        "`{key}` bad formatting in {locale:?}: `{formatted}`"
                    );
                }
                _ => {
                    assert!(
                        !text.contains('{') && !text.contains('}'),
                        "`{key}` in {locale:?} unexpected placeholder brace: `{text}`"
                    );
                }
            }
        }
    }
}
