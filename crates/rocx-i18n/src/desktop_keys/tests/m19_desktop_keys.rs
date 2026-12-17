use super::*;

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
