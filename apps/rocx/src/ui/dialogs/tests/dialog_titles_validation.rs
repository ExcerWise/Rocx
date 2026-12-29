use super::*;

// Keep the exhaustive match and the test inventory together. A new variant must
// have a coverage decision, including any data-dependent forms.
macro_rules! dialog_cases {
    ($($name:ident $({$field:ident:$flag:literal})?),+ $(,)?) => {
        pub(super) fn all_dialogs() -> Vec<ActiveDialog> {
            let cases = vec![$(ActiveDialog::$name $({ $field: $flag })?),+];
            for case in &cases {
                match case {
                    ActiveDialog::None => panic!("None has no dialog"),
                    $(ActiveDialog::$name $({ $field: $flag })? => (),)+
                }
            }
            cases
        }
    };
}
dialog_cases! {
Font,
Paragraph,
Tabs,
BordersAndShading,
PageSetup,
TableProperties,
SplitCell,
ImageProperties,
ImageCrop,
ImageResize,
Hyperlink,
Bookmark,
Equation,
Watermark,
FindReplace{replace:false},
FindReplace{replace:true},
WordCount,
NewStyle,
ModifyStyle,
ManageStyles,
TableStyle,
Spelling,
Language,
Print,
About,
RecoveryPrompt,
UnsavedChangesPrompt,
CompareDocuments,
SaveNamedVersion,
MarkdownSaveLossPrompt,
OdtSaveLossPrompt,
PasteSpecial,
PageBorders,
ProtectDocument,
Settings,
InsertSymbol,
GoTo,
DocumentProperties,
InsertTable,
DropCap,
LineNumbers,
TableFormula,
TableSort,
ConvertTextTable{table_to_text:false},
ConvertTextTable{table_to_text:true},
MultilevelList,
Caption,
TableOfFigures,
CrossReference,
MarkIndexEntry,
InsertIndex,
ManageSources,
InsertCitation,
MasterDocument,
MarkTocEntry,
CompressImage,
InsertShape,
ShapeProperties,
ShapeResize,
SmartArt,
InsertBarcode,
InsertMediaOle,
ContentControl,
Thesaurus,
Hyphenation,
MergeDocuments,
PrivacyInspector,
ExportRedactedPdf,
ExportLossPrompt,
ColorPicker,
BatchExport,
ImportNotices,
FontViewer,
Compliance,
ComplianceCorrect,
OnboardingWizard,
ConvertToMasterPrompt,
ConvertToMasterDocument,
MultiOpenPrompt,
MasterApplyTemplate,
EditionAction,
LanguagesOverview,
UpdateCheck,
MailMerge,
LibraryBatchRename,
RenameWorkspace,
ZoteroCitation,
ZoteroPrefs,
ZoteroUnlinkConfirm,
}

#[test]
fn all_dialog_titles_and_validation_messages_resolve_across_all_locales() {
    let kinds = all_dialogs();
    for locale in Locale::ALL {
        let cat = catalog(locale);
        for key in [
            "dialogs.smartArt.editTitle",
            "dialogs.barcode.editTitle",
            "dialogs.equation.insertTitle",
            "dialogs.contentControl.insertTitle",
            "update.title",
            "update.titleAvailable",
        ] {
            let text = cat.translate(key);
            assert!(
                !text.is_empty() && !text.starts_with("??") && text != key,
                "{key} in {locale:?}"
            );
        }
        for &kind in &kinds {
            let replace = matches!(kind, ActiveDialog::FindReplace { replace: true });
            assert!(
                super::super::mnemonics::collect_duplicate_mnemonics_in_locale(kind, replace, cat)
                    .is_empty(),
                "duplicate mnemonic for {kind:?}"
            );
            assert!(
                crate::ui::help::dialog_help_url(kind, locale).is_some(),
                "missing F1 destination for {kind:?}"
            );
            let title = dialog_title_for_kind(&kind, cat);
            assert!(
                !title.is_empty() && !title.starts_with("??"),
                "missing title for {kind:?} in {locale:?}"
            );
        }
        let err = parse_bounded_f64("9999", 1.0, 100.0, cat).expect_err("out of range");
        assert!(!err.starts_with("??"), "missing range error in {locale:?}");
        let msg = fmt_key(
            cat,
            "print.previewSheet",
            &[("current", "1"), ("total", "2")],
        );
        assert!(
            !msg.starts_with("??"),
            "missing print.previewSheet in {locale:?}"
        );

        let empty_cmp = super::super::compare_dialog::CompareDialogState::default();
        let orig_err = empty_cmp
            .build_command(cat)
            .expect_err("empty orig must fail");
        assert!(!orig_err.trim().is_empty() && !orig_err.starts_with("??"));

        let rev_cmp = super::super::compare_dialog::CompareDialogState {
            original_path: "orig.docx".to_owned(),
            ..super::super::compare_dialog::CompareDialogState::default()
        };
        let rev_err = rev_cmp.build_command(cat).expect_err("empty rev must fail");
        assert!(!rev_err.trim().is_empty() && !rev_err.starts_with("??"));

        let empty_ver = super::super::compare_dialog::SaveNamedVersionDialogState::default();
        let ver_err = empty_ver
            .build_command(cat)
            .expect_err("empty version label must fail");
        assert!(!ver_err.trim().is_empty() && !ver_err.starts_with("??"));
    }
    assert_eq!(format_num_trim(12.0), "12");
    assert_eq!(format_num_trim(12.50), "12.5");
}

#[test]
fn all_dialog_catalog_keys_resolve_across_all_locales() {
    let dialog_keys = [
        "revisions.formattingDetails.fontFamily",
        "revisions.formattingDetails.fontSize",
        "table.borderWidths.halfPt",
        "table.borderWidths.onePt",
        "table.borderWidths.oneHalfPt",
        "table.borderWidths.twoPt",
        "table.borderWidths.threePt",
        "hyperlinkPopup.tooltip",
        "image.units",
        "image.unitCm",
        "dialogs.paragraph.unitPoints",
        "dialogs.paragraph.unitInches",
        "toolbar.insertTable",
        "tableDialog.columnWidths",
        "stylesDialog.rowBandSize",
        "stylesDialog.colBandSize",
        "tableStyleRegion.base",
        "tableStyleRegion.wholeTable",
        "tableStyleRegion.firstRow",
        "tableStyleRegion.lastRow",
        "tableStyleRegion.firstCol",
        "tableStyleRegion.band1Horz",
        "tableStyleRegion.band2Horz",
    ];
    for locale in Locale::ALL {
        let cat = catalog(locale);
        for key in dialog_keys {
            let text = cat.translate(key);
            assert!(
                cat.get(key).is_some() && !text.starts_with("??"),
                "missing i18n key `{key}` in locale {locale:?}: {text}"
            );
        }
        assert!(
            cat.get("styleInspector.fontFamily").is_none()
                && cat.get("styleInspector.fontSize").is_none()
        );
    }

    let en = catalog(Locale::En);
    for key in super::super::super::version_pane::all_version_and_compare_i18n_keys() {
        let en_val = en.translate(key);
        assert!(
            en.get(key).is_some() && !en_val.starts_with("??") && !en_val.trim().is_empty(),
            "missing or empty en key `{key}`"
        );
        for locale in Locale::ALL {
            let cat = catalog(locale);
            let text = cat.translate(key);
            assert!(
                cat.get(key).is_some() && !text.starts_with("??") && !text.trim().is_empty(),
                "missing version/compare key `{key}` in locale {locale:?}: {text}"
            );
            if locale != Locale::En {
                assert_ne!(
                    text, en_val,
                    "untranslated English stub for `{key}` in locale {locale:?}"
                );
            }
        }
    }
}

#[test]
fn dialog_confirm_commands_cover_form_dialogs_and_reject_invalid_inputs() {
    let cat = catalog(Locale::En);
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut host = DialogHost::default();
    host.hyperlink.url = "https://example.org".to_owned();
    host.bookmark.name = "StartAnchor".to_owned();
    host.equation.source_text = "x^2".to_owned();
    host.new_style.style_id = "BodyNote".to_owned();
    host.new_style.name = "Body Note".to_owned();
    host.modify_style.style_id = "Normal".to_owned();
    host.modify_style.name = "Normal".to_owned();
    host.language.has_single_para_selection = true;
    host.save_named_version.label = "Milestone 1".to_owned();
    host.go_to.input_text = "1".to_owned();
    host.document_properties.title = "Quarterly Spec".to_owned();
    host.mark_index_entry.main_entry = "Term".to_owned();
    host.mark_toc_entry.entry_text = "Heading".to_owned();

    for kind in [
        ActiveDialog::Font,
        ActiveDialog::Paragraph,
        ActiveDialog::Tabs,
        ActiveDialog::BordersAndShading,
        ActiveDialog::PageBorders,
        ActiveDialog::PageSetup,
        ActiveDialog::TableProperties,
        ActiveDialog::InsertTable,
        ActiveDialog::SplitCell,
        ActiveDialog::TableFormula,
        ActiveDialog::TableSort,
        ActiveDialog::ConvertTextTable {
            table_to_text: false,
        },
        ActiveDialog::ConvertTextTable {
            table_to_text: true,
        },
        ActiveDialog::ImageProperties,
        ActiveDialog::ImageCrop,
        ActiveDialog::ImageResize,
        ActiveDialog::ShapeResize,
        ActiveDialog::CompressImage,
        ActiveDialog::InsertShape,
        ActiveDialog::ShapeProperties,
        ActiveDialog::SmartArt,
        ActiveDialog::Hyperlink,
        ActiveDialog::Bookmark,
        ActiveDialog::Equation,
        ActiveDialog::Watermark,
        ActiveDialog::DropCap,
        ActiveDialog::LineNumbers,
        ActiveDialog::MultilevelList,
        ActiveDialog::Caption,
        ActiveDialog::TableOfFigures,
        ActiveDialog::MarkIndexEntry,
        ActiveDialog::MarkTocEntry,
        ActiveDialog::InsertIndex,
        ActiveDialog::NewStyle,
        ActiveDialog::ModifyStyle,
        ActiveDialog::TableStyle,
        ActiveDialog::Language,
        ActiveDialog::SaveNamedVersion,
        ActiveDialog::ProtectDocument,
        ActiveDialog::Settings,
        ActiveDialog::InsertSymbol,
        ActiveDialog::GoTo,
        ActiveDialog::DocumentProperties,
    ] {
        let cmds = confirm_dialog_commands(&host, &session, kind, cat)
            .unwrap_or_else(|| panic!("expected form commands for {kind:?}"))
            .unwrap_or_else(|e| panic!("valid command failed for {kind:?}: {e}"));
        assert!(!cmds.is_empty());
    }

    // `!has_table` in TableProperties confirms `table.insert` (not `splitCell`).
    let ins_cmds = confirm_dialog_commands(&host, &session, ActiveDialog::TableProperties, cat)
        .expect("table insert cmds")
        .expect("valid insert");
    assert_eq!(ins_cmds[0].command.as_str(), "table.insert");

    // CrossReference rejects when no target is selected and emits command when a target exists.
    assert!(
        confirm_dialog_commands(&host, &session, ActiveDialog::CrossReference, cat)
            .expect("xref")
            .is_err()
    );
    host.cross_reference
        .targets
        .push(super::super::formatting_dialogs::CrossRefTargetItem {
            paragraph_id: Some(1),
            note_id: None,
            bookmark: Some("_Ref1".to_owned()),
            display: "Figure 1".to_owned(),
            page_number: Some("1".to_owned()),
        });
    host.cross_reference.selected_index = Some(0);
    let xref_cmds = confirm_dialog_commands(&host, &session, ActiveDialog::CrossReference, cat)
        .expect("xref cmds")
        .expect("valid xref");
    assert_eq!(xref_cmds[0].command.as_str(), "insert.crossReference");

    // Invalid Font input returns Err so `.on_ok` returns `false` and keeps dialog open.
    host.font.size_pt_text = "bad".to_owned();
    assert!(
        confirm_dialog_commands(&host, &session, ActiveDialog::Font, cat)
            .expect("font")
            .is_err()
    );

    for non_form in [
        ActiveDialog::FindReplace { replace: false },
        ActiveDialog::ManageStyles,
        ActiveDialog::Spelling,
        ActiveDialog::Compliance,
        ActiveDialog::ComplianceCorrect,
        ActiveDialog::LanguagesOverview,
        ActiveDialog::Print,
        ActiveDialog::RecoveryPrompt,
        ActiveDialog::CompareDocuments,
        ActiveDialog::MergeDocuments,
        ActiveDialog::PrivacyInspector,
        ActiveDialog::ExportRedactedPdf,
        ActiveDialog::WordCount,
        ActiveDialog::About,
        ActiveDialog::MarkdownSaveLossPrompt,
        ActiveDialog::OdtSaveLossPrompt,
        ActiveDialog::ExportLossPrompt,
        ActiveDialog::FontViewer,
        ActiveDialog::MailMerge,
        ActiveDialog::UpdateCheck,
    ] {
        assert!(confirm_dialog_commands(&host, &session, non_form, cat).is_none());
    }
    assert_eq!(
        dialog_title_for_kind(&ActiveDialog::OdtSaveLossPrompt, cat),
        cat.translate("odtSave.title")
    );
    assert_eq!(
        dialog_title_for_kind(&ActiveDialog::MergeDocuments, cat),
        cat.translate("dialogs.merge.title")
    );
    assert_eq!(
        dialog_title_for_kind(&ActiveDialog::PrivacyInspector, cat),
        cat.translate("dialogs.privacy.title")
    );
    assert_eq!(
        dialog_title_for_kind(&ActiveDialog::ExportRedactedPdf, cat),
        cat.translate("dialogs.redaction.exportDialogTitle")
    );
    assert_eq!(
        dialog_title_for_kind(&ActiveDialog::ExportLossPrompt, cat),
        cat.translate("exportLoss.title")
    );
}

#[test]
fn print_preview_generation_and_close_drop_stale_textures() {
    let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page");
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(24.0, 24.0, 120.0, 80.0),
        color: Rgba8::rgb(10, 20, 30),
    });
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let tex1 = print_dialog::rasterize_print_preview_sheet(&page, &fonts).expect("tex1");
    let tex2 = print_dialog::rasterize_print_preview_sheet(&page, &fonts).expect("tex2");
    let tex3 = print_dialog::rasterize_print_preview_sheet(&page, &fonts).expect("tex3");

    let mut host = DialogHost::default();
    host.print.preview_generation = 1;
    host.print.is_rendering_preview = true;

    // Matching Print + generation sets preview image.
    assert!(host.apply_print_preview_result(ActiveDialog::Print, 1, Some(tex1)));
    assert!(host.print.preview_image.is_some());
    assert!(!host.print.is_rendering_preview);

    // `release_print_preview` bumps generation and queues active texture for GPU drop.
    host.release_print_preview();
    assert_eq!(host.print.preview_generation, 2);
    assert!(host.print.preview_image.is_none());
    assert_eq!(host.take_pending_gpu_drops().len(), 1);

    // Stale completion for generation 1 is rejected and queued for GPU drop.
    assert!(!host.apply_print_preview_result(ActiveDialog::Print, 1, Some(tex2)));
    assert!(host.print.preview_image.is_none());
    assert_eq!(host.take_pending_gpu_drops().len(), 1);

    // Completion arriving while Print dialog is closed (`active_dialog != Print`) is dropped.
    assert!(!host.apply_print_preview_result(ActiveDialog::None, 2, Some(tex3)));
    assert!(host.print.preview_image.is_none());
    assert_eq!(host.take_pending_gpu_drops().len(), 1);

    // Reopening Print via `replace_print_state` releases prior image and advances generation.
    let tex4 = print_dialog::rasterize_print_preview_sheet(&page, &fonts).expect("tex4");
    assert!(host.apply_print_preview_result(ActiveDialog::Print, 2, Some(tex4)));
    let next = print_dialog::PrintDialogState::new(&[page], catalog(Locale::En));
    host.replace_print_state(next);
    assert!(host.print.preview_image.is_none());
    assert_eq!(host.print.preview_generation, 3);
    assert_eq!(host.take_pending_gpu_drops().len(), 1);
}

#[test]
fn print_copies_edit_validates_without_rerasterizing_preview() {
    let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page");
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(24.0, 24.0, 120.0, 80.0),
        color: Rgba8::rgb(10, 20, 30),
    });
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let cat = catalog(Locale::En);
    let mut host = DialogHost::default();
    host.replace_print_state(print_dialog::PrintDialogState::new(&[page], cat));
    let gen_before = host.print.preview_generation;
    let tex = print_dialog::rasterize_print_preview_sheet(&host.print.imposed_pages[0], &fonts)
        .expect("tex");
    assert!(host.apply_print_preview_result(ActiveDialog::Print, gen_before, Some(tex)));

    assert!(!super::super::apply_print_text_edit(
        &mut host.print,
        "print.copies",
        "3".to_owned(),
        cat
    ));
    assert_eq!(host.print.preview_generation, gen_before);
    assert!(host.print.preview_image.is_some());
    assert!(host.print.validation_error.is_none());

    assert!(!super::super::apply_print_text_edit(
        &mut host.print,
        "print.copies",
        "0".to_owned(),
        cat
    ));
    assert_eq!(host.print.preview_generation, gen_before);
    assert!(host.print.preview_image.is_some());
    assert!(host.print.validation_error.is_some());

    assert!(super::super::apply_print_text_edit(
        &mut host.print,
        "print.range",
        "1".to_owned(),
        cat
    ));
}

#[test]
fn compare_text_edit_clears_validation_error_and_status_message_across_all_fields() {
    let mut host = DialogHost::default();
    for (key, expected) in [
        ("compare.orig", "C:/docs/orig.docx"),
        ("compare.rev", "C:/docs/rev.docx"),
        ("compare.author", "Reviewer Two"),
    ] {
        host.compare.validation_error = Some("stale error".to_owned());
        host.compare.status_message = Some("The compared documents are identical.".to_owned());
        super::super::apply_compare_text_edit(&mut host.compare, key, expected.to_owned());
        assert!(
            host.compare.validation_error.is_none(),
            "{key} must clear validation_error"
        );
        assert!(
            host.compare.status_message.is_none(),
            "{key} must clear status_message"
        );
    }
    assert_eq!(host.compare.original_path, "C:/docs/orig.docx");
    assert_eq!(host.compare.revised_path, "C:/docs/rev.docx");
    assert_eq!(host.compare.author, "Reviewer Two");
}

#[test]
fn bounded_measurement_parsers_and_blur_normalization_cover_all_fields() {
    use crate::measurement::LengthUnit;

    let cat = catalog(Locale::En);

    let pt = super::super::parse_bounded_length_pt("1 cm + 5 mm", LengthUnit::Cm, 0.0, 72.0, cat)
        .expect("valid length calc");
    assert!((pt - 15.0 * 72.0 / 25.4).abs() < 1e-6);
    let clamped =
        super::super::parse_bounded_length_pt("-0.005 pt", LengthUnit::Pt, 0.0, 72.0, cat)
            .expect("epsilon clamped");
    assert_eq!(clamped, 0.0);

    let err_cm = super::super::parse_bounded_length_pt("10 in", LengthUnit::Cm, 0.0, 72.0, cat)
        .expect_err("cm range error");
    assert!(err_cm.contains("cm"));
    let err_in = super::super::parse_bounded_length_pt("10 in", LengthUnit::In, 0.0, 72.0, cat)
        .expect_err("inch range error");
    assert!(err_in.contains("in"));
    assert!(
        super::super::parse_bounded_length_pt("1 / 0", LengthUnit::Pt, 0.0, 72.0, cat).is_err()
    );

    let deg = super::super::parse_bounded_angle_deg("90° / 2", -360.0, 360.0, cat).expect("angle");
    assert_eq!(deg, 45.0);
    let err_deg = super::super::parse_bounded_angle_deg("400°", -360.0, 360.0, cat)
        .expect_err("angle out of range");
    assert!(err_deg.contains('°'));

    let pct = super::super::parse_bounded_percent("10% + 5%", 0.0, 99.0, cat).expect("percent");
    assert_eq!(pct, 15.0);
    let err_pct = super::super::parse_bounded_percent("150%", 0.0, 99.0, cat)
        .expect_err("percent out of range");
    assert!(err_pct.contains('%'));

    assert_eq!(
        parse_bounded_f64("3 / 2", 0.5, 10.0, cat).expect("scalar"),
        1.5
    );
    assert!(parse_bounded_f64("1 / 0", 0.5, 10.0, cat).is_err());
    assert_eq!(
        super::super::parse_bounded_usize("2 + 1", 1, 10, cat).expect("usize"),
        3
    );
    assert!(super::super::parse_bounded_usize("foo", 1, 10, cat).is_err());
}

#[test]
fn blur_normalization_updates_host_fields_and_paired_image_dimensions() {
    use crate::measurement::MeasurementSystem;

    let mut host = DialogHost::default();
    host.paragraph.measurement_system = MeasurementSystem::Metric;
    host.page_setup.measurement_system = MeasurementSystem::Metric;
    host.table_props.measurement_system = MeasurementSystem::Metric;
    host.tabs.measurement_system = MeasurementSystem::Metric;
    host.image.unit = super::super::formatting_dialogs::ImageDimensionUnit::Cm;
    host.image.lock_aspect_ratio = true;
    host.image.aspect_ratio = 2.0;

    host.font.size_pt_text = "10 pt + 8 px".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "font.size"),
        Some(("16 pt".to_owned(), None))
    );
    host.paragraph.left_indent_pt_text = "1 cm + 5 mm".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "para.left"),
        Some(("1.5 cm".to_owned(), None))
    );
    host.paragraph.space_before_pt_text = "10 mm - 2 pt".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "para.before"),
        Some(("26.35 pt".to_owned(), None))
    );
    host.paragraph.line_rule = "auto".to_owned();
    host.paragraph.line_value_text = "3 / 2".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "para.line"),
        Some(("1.5".to_owned(), None))
    );
    host.paragraph.line_rule = "exact".to_owned();
    host.paragraph.line_value_text = "12 pt + 4 px".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "para.line"),
        Some(("15 pt".to_owned(), None))
    );
    host.tabs.position_pt_text = "1 in".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "tabs.pos"),
        Some(("2.54 cm".to_owned(), None))
    );
    host.page_setup.width_in_text = "20 cm + 10 mm".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "page.width"),
        Some(("21 cm".to_owned(), None))
    );
    host.table_props.column_widths_pt_text = "1 in; 2.54 cm".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "table.col_widths"),
        Some(("2.54 cm, 2.54 cm".to_owned(), None))
    );
    host.image.width_pt_text = "10 cm".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "image.width"),
        Some((
            "10 cm".to_owned(),
            Some(("image.height", "5 cm".to_owned()))
        ))
    );
    host.image.height_pt_text = "3 cm".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "image.height"),
        Some(("3 cm".to_owned(), Some(("image.width", "6 cm".to_owned()))))
    );
    host.image.rotation_deg_text = "90° / 2".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "image.rot"),
        Some(("45°".to_owned(), None))
    );
    host.image.crop_left_pct_text = "10% + 5%".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "image.crop_l"),
        Some(("15%".to_owned(), None))
    );
    host.new_style.font_size_pt = "12 pt + 4 px".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "style.new_size"),
        Some(("15 pt".to_owned(), None))
    );
    host.modify_style.space_after_pt = "1 cm".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "style.mod_after"),
        Some(("28.35 pt".to_owned(), None))
    );

    host.font.size_pt_text = "1 / 0".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "font.size"),
        None
    );
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "unknown.key"),
        None
    );
}

#[test]
fn consequential_actions_require_a_focused_control() {
    use super::super::dialog_window::allows_background_enter;
    for dialog in [
        ActiveDialog::PrivacyInspector,
        ActiveDialog::ExportRedactedPdf,
        ActiveDialog::RecoveryPrompt,
        ActiveDialog::MarkdownSaveLossPrompt,
        ActiveDialog::OdtSaveLossPrompt,
        ActiveDialog::ExportLossPrompt,
        ActiveDialog::BatchExport,
        ActiveDialog::MailMerge,
        ActiveDialog::ZoteroCitation,
        ActiveDialog::ZoteroPrefs,
        ActiveDialog::ZoteroUnlinkConfirm,
    ] {
        assert!(!allows_background_enter(dialog), "{dialog:?}");
    }
    assert!(allows_background_enter(ActiveDialog::FindReplace {
        replace: false
    }));
}
