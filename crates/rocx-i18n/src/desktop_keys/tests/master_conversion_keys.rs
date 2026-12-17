use super::*;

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
