use rocx_commands::{EditorSession, SessionConfig};
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_i18n::{Locale, catalog};
use rocx_paint_ir::{DisplayCommand, PageDisplayList, Rgba8, kurbo};

use crate::profile::ProfilePathsDesktopExt as _;
use crate::state::ActiveDialog;

use super::{
    DialogHost, confirm_dialog_commands, dialog_title_for_kind, fmt_key, format_num_trim,
    parse_bounded_f64, print_dialog,
};

#[test]
fn all_dialog_titles_and_validation_messages_resolve_across_all_14_locales() {
    let kinds = [
        ActiveDialog::Font,
        ActiveDialog::Paragraph,
        ActiveDialog::Tabs,
        ActiveDialog::BordersAndShading,
        ActiveDialog::PageBorders,
        ActiveDialog::PageSetup,
        ActiveDialog::TableProperties,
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
        ActiveDialog::CrossReference,
        ActiveDialog::MarkIndexEntry,
        ActiveDialog::MarkTocEntry,
        ActiveDialog::InsertIndex,
        ActiveDialog::ManageSources,
        ActiveDialog::InsertCitation,
        ActiveDialog::MasterDocument,
        ActiveDialog::MasterApplyTemplate,
        ActiveDialog::ConvertToMasterPrompt,
        ActiveDialog::ConvertToMasterDocument,
        ActiveDialog::MultiOpenPrompt,
        ActiveDialog::FindReplace { replace: true },
        ActiveDialog::WordCount,
        ActiveDialog::NewStyle,
        ActiveDialog::ModifyStyle,
        ActiveDialog::ManageStyles,
        ActiveDialog::TableStyle,
        ActiveDialog::Spelling,
        ActiveDialog::Language,
        ActiveDialog::Print,
        ActiveDialog::About,
        ActiveDialog::RecoveryPrompt,
        ActiveDialog::UnsavedChangesPrompt,
        ActiveDialog::CompareDocuments,
        ActiveDialog::SaveNamedVersion,
        ActiveDialog::ProtectDocument,
        ActiveDialog::Settings,
        ActiveDialog::InsertSymbol,
        ActiveDialog::GoTo,
        ActiveDialog::DocumentProperties,
        ActiveDialog::InsertTable,
        ActiveDialog::ImportNotices,
        ActiveDialog::FontViewer,
        ActiveDialog::MailMerge,
        ActiveDialog::Compliance,
        ActiveDialog::ComplianceCorrect,
        ActiveDialog::LanguagesOverview,
        ActiveDialog::UpdateCheck,
    ];
    for locale in Locale::ALL {
        let cat = catalog(locale);
        for kind in kinds {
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

        let empty_cmp = super::compare_dialog::CompareDialogState::default();
        let orig_err = empty_cmp
            .build_command(cat)
            .expect_err("empty orig must fail");
        assert!(!orig_err.trim().is_empty() && !orig_err.starts_with("??"));

        let rev_cmp = super::compare_dialog::CompareDialogState {
            original_path: "orig.docx".to_owned(),
            ..super::compare_dialog::CompareDialogState::default()
        };
        let rev_err = rev_cmp.build_command(cat).expect_err("empty rev must fail");
        assert!(!rev_err.trim().is_empty() && !rev_err.starts_with("??"));

        let empty_ver = super::compare_dialog::SaveNamedVersionDialogState::default();
        let ver_err = empty_ver
            .build_command(cat)
            .expect_err("empty version label must fail");
        assert!(!ver_err.trim().is_empty() && !ver_err.starts_with("??"));
    }
    assert_eq!(format_num_trim(12.0), "12");
    assert_eq!(format_num_trim(12.50), "12.5");
}

#[test]
fn all_dialog_catalog_keys_resolve_across_all_14_locales() {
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
    for key in super::super::version_pane::all_version_and_compare_i18n_keys() {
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
        .push(super::formatting_dialogs::CrossRefTargetItem {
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
        ActiveDialog::Redaction,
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
        dialog_title_for_kind(&ActiveDialog::Redaction, cat),
        cat.translate("dialogs.redaction.title")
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

    assert!(!super::apply_print_text_edit(
        &mut host.print,
        "print.copies",
        "3".to_owned(),
        cat
    ));
    assert_eq!(host.print.preview_generation, gen_before);
    assert!(host.print.preview_image.is_some());
    assert!(host.print.validation_error.is_none());

    assert!(!super::apply_print_text_edit(
        &mut host.print,
        "print.copies",
        "0".to_owned(),
        cat
    ));
    assert_eq!(host.print.preview_generation, gen_before);
    assert!(host.print.preview_image.is_some());
    assert!(host.print.validation_error.is_some());

    assert!(super::apply_print_text_edit(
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
        super::apply_compare_text_edit(&mut host.compare, key, expected.to_owned());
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

    let pt = super::parse_bounded_length_pt("1 cm + 5 mm", LengthUnit::Cm, 0.0, 72.0, cat)
        .expect("valid length calc");
    assert!((pt - 15.0 * 72.0 / 25.4).abs() < 1e-6);
    let clamped = super::parse_bounded_length_pt("-0.005 pt", LengthUnit::Pt, 0.0, 72.0, cat)
        .expect("epsilon clamped");
    assert_eq!(clamped, 0.0);

    let err_cm = super::parse_bounded_length_pt("10 in", LengthUnit::Cm, 0.0, 72.0, cat)
        .expect_err("cm range error");
    assert!(err_cm.contains("cm"));
    let err_in = super::parse_bounded_length_pt("10 in", LengthUnit::In, 0.0, 72.0, cat)
        .expect_err("inch range error");
    assert!(err_in.contains("in"));
    assert!(super::parse_bounded_length_pt("1 / 0", LengthUnit::Pt, 0.0, 72.0, cat).is_err());

    let deg = super::parse_bounded_angle_deg("90° / 2", -360.0, 360.0, cat).expect("angle");
    assert_eq!(deg, 45.0);
    let err_deg =
        super::parse_bounded_angle_deg("400°", -360.0, 360.0, cat).expect_err("angle out of range");
    assert!(err_deg.contains('°'));

    let pct = super::parse_bounded_percent("10% + 5%", 0.0, 99.0, cat).expect("percent");
    assert_eq!(pct, 15.0);
    let err_pct =
        super::parse_bounded_percent("150%", 0.0, 99.0, cat).expect_err("percent out of range");
    assert!(err_pct.contains('%'));

    assert_eq!(
        parse_bounded_f64("3 / 2", 0.5, 10.0, cat).expect("scalar"),
        1.5
    );
    assert!(parse_bounded_f64("1 / 0", 0.5, 10.0, cat).is_err());
    assert_eq!(
        super::parse_bounded_usize("2 + 1", 1, 10, cat).expect("usize"),
        3
    );
    assert!(super::parse_bounded_usize("foo", 1, 10, cat).is_err());
}

#[test]
fn blur_normalization_updates_host_fields_and_paired_image_dimensions() {
    use crate::measurement::MeasurementSystem;

    let mut host = DialogHost::default();
    host.paragraph.measurement_system = MeasurementSystem::Metric;
    host.page_setup.measurement_system = MeasurementSystem::Metric;
    host.table_props.measurement_system = MeasurementSystem::Metric;
    host.tabs.measurement_system = MeasurementSystem::Metric;
    host.image.unit = super::formatting_dialogs::ImageDimensionUnit::Cm;
    host.image.lock_aspect_ratio = true;
    host.image.aspect_ratio = 2.0;

    host.font.size_pt_text = "10 pt + 8 px".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "font.size"),
        Some(("16 pt".to_owned(), None))
    );
    host.paragraph.left_indent_pt_text = "1 cm + 5 mm".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "para.left"),
        Some(("1.5 cm".to_owned(), None))
    );
    host.paragraph.space_before_pt_text = "10 mm - 2 pt".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "para.before"),
        Some(("26.35 pt".to_owned(), None))
    );
    host.paragraph.line_rule = "auto".to_owned();
    host.paragraph.line_value_text = "3 / 2".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "para.line"),
        Some(("1.5".to_owned(), None))
    );
    host.paragraph.line_rule = "exact".to_owned();
    host.paragraph.line_value_text = "12 pt + 4 px".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "para.line"),
        Some(("15 pt".to_owned(), None))
    );
    host.tabs.position_pt_text = "1 in".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "tabs.pos"),
        Some(("2.54 cm".to_owned(), None))
    );
    host.page_setup.width_in_text = "20 cm + 10 mm".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "page.width"),
        Some(("21 cm".to_owned(), None))
    );
    host.table_props.column_widths_pt_text = "1 in; 2.54 cm".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "table.col_widths"),
        Some(("2.54 cm, 2.54 cm".to_owned(), None))
    );
    host.image.width_pt_text = "10 cm".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "image.width"),
        Some((
            "10 cm".to_owned(),
            Some(("image.height", "5 cm".to_owned()))
        ))
    );
    host.image.height_pt_text = "3 cm".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "image.height"),
        Some(("3 cm".to_owned(), Some(("image.width", "6 cm".to_owned()))))
    );
    host.image.rotation_deg_text = "90° / 2".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "image.rot"),
        Some(("45°".to_owned(), None))
    );
    host.image.crop_left_pct_text = "10% + 5%".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "image.crop_l"),
        Some(("15%".to_owned(), None))
    );
    host.new_style.font_size_pt = "12 pt + 4 px".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "style.new_size"),
        Some(("15 pt".to_owned(), None))
    );
    host.modify_style.space_after_pt = "1 cm".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "style.mod_after"),
        Some(("28.35 pt".to_owned(), None))
    );

    host.font.size_pt_text = "1 / 0".to_owned();
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "font.size"),
        None
    );
    assert_eq!(
        super::normalize_host_field_on_blur(&mut host, "unknown.key"),
        None
    );
}

#[test]
fn dialog_command_batch_invalidates_caches_on_partial_error_when_dirty() {
    use rocx_commands::CommandRequest;
    use rocx_contracts::CommandId;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cmds = vec![
        CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Partial" }),
        ),
        CommandRequest::new(
            CommandId::new("section.margins").unwrap(),
            serde_json::json!({ "leftTwips": 999_999 }),
        ),
    ];
    let mut invalidated = 0usize;
    let res = super::execute_dialog_command_batch(
        &cmds,
        |req| {
            session
                .execute_command(req.clone())
                .map(|out| out.changed)
                .map_err(|e| e.to_string())
        },
        || invalidated += 1,
    );
    assert!(res.is_err(), "second command must fail");
    assert_eq!(
        invalidated, 1,
        "cache invalidation must still run when earlier command mutated session"
    );

    // If first command fails immediately with no mutation, invalidation must not run.
    let mut invalidated_clean = 0usize;
    let err_first = super::execute_dialog_command_batch(
        &cmds[1..],
        |req| {
            session
                .execute_command(req.clone())
                .map(|out| out.changed)
                .map_err(|e| e.to_string())
        },
        || invalidated_clean += 1,
    );
    assert!(err_first.is_err());
    assert_eq!(invalidated_clean, 0);

    // Modal body max height clamps cleanly on short and tall viewports.
    assert_eq!(super::modal_body_max_height_px(900.0), 680.0);
    assert_eq!(super::modal_body_max_height_px(300.0), 160.0);
}

#[test]
fn confirm_dialog_state_transition_clears_mounted_dialog_and_errors_without_dangling() {
    let root = std::env::temp_dir().join(format!("rocx-dlg-confirm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().expect("init");
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = DialogHost::default();

    // 1. Settings: failed validation leaves dialog open with error; valid confirm closes cleanly & clears error.
    state.chrome.active_dialog = ActiveDialog::Settings;
    host.mounted_dialog = ActiveDialog::Settings;
    host.settings = super::shell_dialogs::SettingsDialogState::from_state(&state);
    host.settings.ui_scale_pct_text = "999%".to_owned();
    assert!(!super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::Settings
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::Settings);
    assert_eq!(host.mounted_dialog, ActiveDialog::Settings);
    assert!(host.settings.validation_error.is_some());

    host.settings.ui_scale_pct_text = "125%".to_owned();
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::Settings
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(host.mounted_dialog, ActiveDialog::None);
    assert!(host.settings.validation_error.is_none());
    assert!((state.session.ui_scale().factor() - 1.25).abs() < 0.01);

    // 2. InsertSymbol: confirm records recent symbol, clears mounted_dialog & errors.
    state.chrome.active_dialog = ActiveDialog::InsertSymbol;
    host.mounted_dialog = ActiveDialog::InsertSymbol;
    host.insert_symbol =
        super::shell_dialogs::InsertSymbolDialogState::from_settings(&state.settings);
    host.insert_symbol.selected_glyph = "Ω".to_owned();
    host.insert_symbol.validation_error = Some("stale".to_owned());
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::InsertSymbol
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(host.mounted_dialog, ActiveDialog::None);
    assert!(host.insert_symbol.validation_error.is_none());
    assert_eq!(
        state.settings.recent_symbols.first().map(String::as_str),
        Some("Ω")
    );

    // 3. GoTo: bad input keeps open with error; valid page closes cleanly and clears error.
    state.chrome.active_dialog = ActiveDialog::GoTo;
    host.mounted_dialog = ActiveDialog::GoTo;
    host.go_to = super::shell_dialogs::GoToDialogState::from_session(&state.session);
    host.go_to.input_text = "invalid".to_owned();
    assert!(!super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::GoTo
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::GoTo);
    assert!(host.go_to.validation_error.is_some());

    host.go_to.input_text = "1".to_owned();
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::GoTo
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(host.mounted_dialog, ActiveDialog::None);
    assert!(host.go_to.validation_error.is_none());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn find_replace_dialog_host_sync_stepper_and_blur_work_for_all_inputs() {
    let mut host = DialogHost::default();
    super::apply_find_text_edit(&mut host.find_replace, "find.query", "alpha".to_owned());
    super::apply_find_text_edit(&mut host.find_replace, "find.replace", "beta".to_owned());
    super::apply_find_text_edit(
        &mut host.find_replace,
        "find.comment_author",
        "Alice".to_owned(),
    );
    super::apply_find_text_edit(&mut host.find_replace, "find.fmt_font", "Arial".to_owned());
    super::apply_find_text_edit(&mut host.find_replace, "find.fmt_size", "14".to_owned());
    super::apply_find_text_edit(
        &mut host.find_replace,
        "find.fmt_color",
        "#ff0000".to_owned(),
    );
    super::apply_find_text_edit(&mut host.find_replace, "find.rep_font", "Inter".to_owned());
    super::apply_find_text_edit(&mut host.find_replace, "find.rep_size", String::new());
    super::apply_find_text_edit(&mut host.find_replace, "find.rep_color", "auto".to_owned());

    assert_eq!(host.find_replace.find_text, "alpha");
    assert_eq!(host.find_replace.replace_text, "beta");
    assert_eq!(host.find_replace.comment_author, "Alice");
    assert_eq!(
        host.find_replace.find_format.font_family.as_deref(),
        Some("Arial")
    );
    assert_eq!(host.find_replace.find_format.font_size_pt, Some(14.0));
    assert_eq!(
        host.find_replace.find_format.color_hex.as_deref(),
        Some("FF0000")
    );
    assert_eq!(
        host.find_replace.replace_format.color_hex.as_deref(),
        Some("auto")
    );

    let (norm, paired) =
        super::normalize_host_field_on_blur(&mut host, "find.fmt_size").expect("norm size");
    assert_eq!(norm, "14 pt");
    assert!(paired.is_none());
    assert!(super::normalize_host_field_on_blur(&mut host, "find.rep_size").is_none());

    let (stepped, _) = super::steppers_previews::apply_step_to_dialog_host(
        &mut host,
        "find.fmt_size",
        None,
        super::steppers_previews::StepperValueKind::FontSizePt,
        1,
        crate::measurement::MeasurementSystem::Metric,
    )
    .expect("step fmt_size");
    assert_eq!(stepped, "15 pt");
    assert_eq!(host.find_replace.find_format.font_size_pt, Some(15.0));

    let (rep_stepped, _) = super::steppers_previews::apply_step_to_dialog_host(
        &mut host,
        "find.rep_size",
        Some(""),
        super::steppers_previews::StepperValueKind::FontSizePt,
        1,
        crate::measurement::MeasurementSystem::Metric,
    )
    .expect("step rep_size from empty");
    assert_eq!(rep_stepped, "12 pt");
    assert_eq!(host.find_replace.replace_format.font_size_pt, Some(12.0));
}

#[test]
fn prepare_find_replace_state_on_open_clears_stale_matches_and_status_while_retaining_criteria() {
    use rocx_commands::CommandRequest;
    use rocx_contracts::{CommandId, FindMatchMode, FindScope};
    use serde_json::json;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "alpha beta" }),
        ))
        .expect("insert text");

    let cat = catalog(Locale::En);
    let mut host = DialogHost::default();
    host.find_replace.find_text = "alpha".to_owned();
    host.find_replace.replace_text = "omega".to_owned();
    host.find_replace.set_match_mode(FindMatchMode::Regex);
    host.find_replace.set_scope(FindScope::DocumentAndComments);
    host.find_replace.comment_author = "Alice".to_owned();
    host.find_replace.find_format.bold = Some(true);
    host.find_replace.replace_format.italic = Some(true);
    host.find_replace.show_format_options = true;

    // Populate stale search hits, status, truncation, and error.
    host.find_replace.find_format.bold = None;
    assert_eq!(
        host.find_replace
            .execute_find(&mut session, cat)
            .expect("find"),
        1
    );
    host.find_replace.find_format.bold = Some(true);
    host.find_replace.truncated = true;
    host.find_replace.error_message = Some("old error".to_owned());
    assert!(!host.find_replace.matches.is_empty());
    assert_eq!(host.find_replace.current_index, Some(0));
    assert!(host.find_replace.status_message.is_some());

    // Reopening Find & Replace clears stale matches/index/truncated/status/error while retaining criteria.
    super::prepare_find_replace_state_on_open(&mut host, true, &session);
    assert!(host.find_replace.replace_mode);
    assert!(host.find_replace.matches.is_empty());
    assert_eq!(host.find_replace.current_index, None);
    assert!(!host.find_replace.truncated);
    assert_eq!(host.find_replace.status_message, None);
    assert_eq!(host.find_replace.error_message, None);

    assert_eq!(host.find_replace.find_text, "alpha");
    assert_eq!(host.find_replace.replace_text, "omega");
    assert_eq!(host.find_replace.match_mode, FindMatchMode::Regex);
    assert_eq!(host.find_replace.scope, FindScope::DocumentAndComments);
    assert_eq!(host.find_replace.comment_author, "Alice");
    assert_eq!(host.find_replace.find_format.bold, Some(true));
    assert_eq!(host.find_replace.replace_format.italic, Some(true));
    assert!(host.find_replace.show_format_options);
}

#[test]
fn prepare_find_replace_state_on_open_preserves_state_when_returning_from_color_picker() {
    use rocx_commands::CommandRequest;
    use rocx_contracts::CommandId;
    use serde_json::json;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "alpha beta" }),
        ))
        .expect("insert text");

    let cat = catalog(Locale::En);
    let mut host = DialogHost::default();
    host.find_replace.find_text = "alpha".to_owned();
    host.find_replace.show_format_options = true;
    assert_eq!(
        host.find_replace
            .execute_find(&mut session, cat)
            .expect("find"),
        1
    );
    let expected_status = host.find_replace.status_message.clone();
    assert!(!host.find_replace.matches.is_empty());
    assert_eq!(host.find_replace.current_index, Some(0));

    host.pending_preserve_dialog = Some(ActiveDialog::FindReplace { replace: true });
    super::prepare_find_replace_state_on_open(&mut host, true, &session);

    assert!(host.pending_preserve_dialog.is_none());
    assert!(host.find_replace.replace_mode);
    assert!(host.find_replace.show_format_options);
    assert_eq!(host.find_replace.matches.len(), 1);
    assert_eq!(host.find_replace.current_index, Some(0));
    assert_eq!(host.find_replace.status_message, expected_status);
}

#[test]
fn line_numbers_stepper_blur_and_live_preview_keys_align() {
    use super::steppers_previews::{StepperValueKind, apply_step_to_dialog_host};
    use crate::measurement::MeasurementSystem;

    let mut host = DialogHost::default();
    host.line_numbers.enabled = true;

    for key in ["ln.start", "ln.count_by", "ln.distance"] {
        assert!(
            super::key_triggers_live_preview(key),
            "expected `{key}` to trigger live preview"
        );
    }

    let (start_next, _) = apply_step_to_dialog_host(
        &mut host,
        "ln.start",
        None,
        StepperValueKind::Integer {
            step: 1,
            min: 1,
            max: 32_767,
        },
        2,
        MeasurementSystem::Metric,
    )
    .expect("step ln.start");
    assert_eq!(start_next, "3");
    assert_eq!(host.line_numbers.start_at_text, "3");

    let (count_next, _) = apply_step_to_dialog_host(
        &mut host,
        "ln.count_by",
        None,
        StepperValueKind::Integer {
            step: 1,
            min: 1,
            max: 100,
        },
        4,
        MeasurementSystem::Metric,
    )
    .expect("step ln.count_by");
    assert_eq!(count_next, "5");
    assert_eq!(host.line_numbers.count_by_text, "5");

    let (dist_next, _) = apply_step_to_dialog_host(
        &mut host,
        "ln.distance",
        Some("18 pt"),
        StepperValueKind::LengthInUnit {
            unit: super::LengthUnit::Pt,
            step_pt: 2.0,
            min_pt: 0.0,
            max_pt: 720.0,
        },
        1,
        MeasurementSystem::Metric,
    )
    .expect("step ln.distance");
    assert_eq!(dist_next, "20 pt");
    assert_eq!(host.line_numbers.from_text_pt_text, "20 pt");

    host.line_numbers.from_text_pt_text = "12".to_owned();
    let (norm, _) =
        super::normalize_host_field_on_blur(&mut host, "ln.distance").expect("blur ln.distance");
    assert_eq!(norm, "12 pt");
}

#[test]
fn table_sort_and_convert_dialog_transitions_validate_and_close_cleanly() {
    use rocx_commands::DocumentSelection;
    use rocx_layout::CaretPosition;
    use rocx_store::{StoryScope, TransactionOptions, TreeDocOp};

    let root = std::env::temp_dir().join(format!("rocx-dlg-tblsort-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().expect("init");
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Name\tScore".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p0,
                    offset: "Name\tScore".len(),
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("seed p0");
    let p1 = session.store().body().index().paragraphs()[1];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p1,
                    offset: 0,
                    text: "Zebra\t10".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p1,
                    offset: "Zebra\t10".len(),
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("seed p1");
    let p2 = session.store().body().index().paragraphs()[2];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p2,
                offset: 0,
                text: "Alpha\t20".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("seed p2");
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p2,
                    utf16_offset: 8,
                },
            )
            .expect("selection"),
        )
        .expect("set selection");

    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = DialogHost::default();

    // Titles and live-preview keys across all 14 locales.
    for loc in Locale::ALL {
        let cat = catalog(loc);
        for dlg in [
            ActiveDialog::TableSort,
            ActiveDialog::ConvertTextTable {
                table_to_text: false,
            },
            ActiveDialog::ConvertTextTable {
                table_to_text: true,
            },
        ] {
            let title = super::dialog_title_for_kind(&dlg, cat);
            assert!(!title.is_empty() && !title.starts_with("??"), "{title}");
        }
    }
    assert!(super::key_triggers_live_preview("table.convert_cols"));
    assert!(super::key_triggers_live_preview("table.convert_custom_sep"));

    // 1. Convert Text -> Table: bad column count keeps modal open with validation_error.
    let dlg_text_to_tbl = ActiveDialog::ConvertTextTable {
        table_to_text: false,
    };
    state.chrome.active_dialog = dlg_text_to_tbl;
    host.mounted_dialog = dlg_text_to_tbl;
    host.convert_text_table =
        super::formatting_dialogs::ConvertTextTableDialogState::from_session(&state.session, false);
    host.convert_text_table.column_count_text = "99".to_owned();
    assert!(!super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        dlg_text_to_tbl
    ));
    assert_eq!(state.chrome.active_dialog, dlg_text_to_tbl);
    assert!(host.convert_text_table.validation_error.is_some());

    host.convert_text_table.column_count_text = "2".to_owned();
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        dlg_text_to_tbl
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(host.mounted_dialog, ActiveDialog::None);
    assert!(host.convert_text_table.validation_error.is_none());
    assert_eq!(state.session.store().body().index().tables().len(), 1);

    // 2. Table Sort: confirms, sorts rows, and clears mounted_dialog + errors.
    state.chrome.active_dialog = ActiveDialog::TableSort;
    host.mounted_dialog = ActiveDialog::TableSort;
    host.table_sort = super::formatting_dialogs::TableSortDialogState::from_session(&state.session);
    host.table_sort.has_header_row = true;
    host.table_sort.validation_error = Some("stale".to_owned());
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::TableSort
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(host.mounted_dialog, ActiveDialog::None);
    assert!(host.table_sort.validation_error.is_none());

    // 3. Convert Table -> Text: confirms and removes table cleanly.
    let dlg_tbl_to_text = ActiveDialog::ConvertTextTable {
        table_to_text: true,
    };
    state.chrome.active_dialog = dlg_tbl_to_text;
    host.mounted_dialog = dlg_tbl_to_text;
    host.convert_text_table =
        super::formatting_dialogs::ConvertTextTableDialogState::from_session(&state.session, true);
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        dlg_tbl_to_text
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(state.session.store().body().index().tables().is_empty());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn insert_barcode_dialog_transitions_validate_step_and_drop_gpu_cleanly() {
    let root = std::env::temp_dir().join(format!("rocx-dlg-barcode-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().expect("init");
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = DialogHost::default();

    for loc in Locale::ALL {
        let cat = catalog(loc);
        let title = super::dialog_title_for_kind(&ActiveDialog::InsertBarcode, cat);
        assert!(!title.is_empty() && !title.starts_with("??"), "{title}");
    }
    state.chrome.active_dialog = ActiveDialog::InsertBarcode;
    host.mounted_dialog = ActiveDialog::InsertBarcode;
    host.barcode = super::formatting_dialogs::BarcodeDialogState::from_session_with_system(
        &state.session,
        crate::measurement::MeasurementSystem::Imperial,
    );
    host.barcode.refresh_preview_image(
        state.session.fonts(),
        false,
        220,
        200,
        catalog(Locale::En),
        &mut host.pending_gpu_drops,
    );
    assert!(host.barcode.preview_image.is_some());
    host.release_barcode_preview();
    assert!(host.barcode.preview_image.is_none());
    assert_eq!(host.take_pending_gpu_drops().len(), 1);

    let kind = super::steppers_previews::StepperValueKind::LengthPt {
        step_pt: 7.2,
        min_pt: 18.0,
        max_pt: 720.0,
    };
    let (next_w, _) = super::steppers_previews::apply_step_to_dialog_host(
        &mut host,
        "barcode.width",
        None,
        kind,
        1,
        crate::measurement::MeasurementSystem::Imperial,
    )
    .expect("step barcode.width");
    assert_eq!(host.barcode.width_pt_text, next_w);
    let (next_h, _) = super::steppers_previews::apply_step_to_dialog_host(
        &mut host,
        "barcode.height",
        None,
        kind,
        -1,
        crate::measurement::MeasurementSystem::Imperial,
    )
    .expect("step barcode.height");
    assert_eq!(host.barcode.height_pt_text, next_h);

    host.barcode.payload = String::new();
    assert!(!super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::InsertBarcode
    ));
    assert!(host.barcode.validation_error.is_some());
    assert_eq!(state.chrome.active_dialog, ActiveDialog::InsertBarcode);

    host.barcode.payload = "HELLO".to_owned();
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::InsertBarcode
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(host.barcode.validation_error.is_none());
    assert!(rocx_commands::selected_drawing_is_barcode(&state.session));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn insert_media_ole_dialog_validates_sandbox_confirms_and_surfaces_errors() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-media-ole-dlg-test-{nanos}"));
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let session =
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = super::DialogHost::default();
    for loc in rocx_i18n::Locale::ALL {
        let title =
            super::dialog_title_for_kind(&ActiveDialog::InsertMediaOle, rocx_i18n::catalog(loc));
        assert!(!title.is_empty() && !title.starts_with("??"), "{title}");
    }
    state.chrome.active_dialog = ActiveDialog::InsertMediaOle;
    host.mounted_dialog = ActiveDialog::InsertMediaOle;
    host.media_ole = super::formatting_dialogs::MediaOleDialogState::from_session(
        &state.session,
        super::formatting_dialogs::MediaOleTab::Online,
    );
    host.media_ole.online_url = "javascript:alert(1)".to_owned();
    assert!(!super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::InsertMediaOle
    ));
    assert!(host.media_ole.validation_error.is_some());
    assert_eq!(state.chrome.active_dialog, ActiveDialog::InsertMediaOle);

    host.media_ole.online_url = "https://media.example.org/demo".to_owned();
    host.media_ole.display_label = "Demo Stream".to_owned();
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::InsertMediaOle
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(host.media_ole.validation_error.is_none());
    assert!(rocx_commands::selected_drawing_is_media_or_ole(
        &state.session
    ));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn content_control_dialog_cc_inputs_trigger_live_preview_and_refresh_state() {
    for key in [
        "cc.sample",
        "cc.val_min",
        "cc.val_max",
        "cc.val_pattern",
        "cc.val_message",
        "cc.date_format",
        "cc.item_display",
        "cc.item_value",
    ] {
        assert!(
            super::key_triggers_live_preview(key),
            "`{key}` must trigger live dialog preview refresh"
        );
    }
    let mut st = super::formatting_dialogs::ContentControlDialogState {
        validation_kind: super::formatting_dialogs::ContentControlValidationKind::Regex,
        ..Default::default()
    };
    super::apply_content_control_input(&mut st, "cc.val_pattern", "^[0-9]+$".to_owned());
    super::apply_content_control_input(&mut st, "cc.sample", "abc".to_owned());
    assert!(st.live_validation_error().is_some());
    super::apply_content_control_input(&mut st, "cc.sample", "42".to_owned());
    assert!(st.live_validation_error().is_none());
}

#[test]
fn issue2_single_line_input_metrics_leave_headroom_for_descenders() {
    let (std_h_rem, std_py_px, std_lh) = super::dialog_single_line_input_metrics(false);
    let (sm_h_rem, sm_py_px, sm_lh) = super::dialog_single_line_input_metrics(true);
    let std_px_x = super::dialog_single_line_input_padding_x_px(false);
    let sm_px_x = super::dialog_single_line_input_padding_x_px(true);
    assert!(std_h_rem >= 1.8 && std_py_px <= 2.0 && std_px_x <= 5.0 && std_lh >= 1.35);
    assert!(sm_h_rem >= 1.6 && sm_py_px <= 1.0 && sm_px_x <= 4.0 && sm_lh >= 1.3);
}

#[test]
fn dialog_f1_help_and_shortcut_bypass_work_for_all_dialogs() {
    use gpui_kit::{Keystroke, Modifiers};
    use rocx_i18n::Locale;

    assert!(super::is_bare_f1_keystroke(
        &Keystroke::parse("f1").expect("f1")
    ));
    assert!(!super::is_bare_f1_keystroke(&Keystroke {
        key: "f1".into(),
        key_char: None,
        modifiers: Modifiers {
            shift: true,
            ..Default::default()
        },
    }));
    assert!(super::should_bypass_dialog_shortcuts(
        ActiveDialog::Settings,
        true
    ));
    assert!(!super::should_bypass_dialog_shortcuts(
        ActiveDialog::Settings,
        false
    ));
    assert!(!super::should_bypass_dialog_shortcuts(
        ActiveDialog::About,
        true
    ));
    for dlg in [
        ActiveDialog::About,
        ActiveDialog::GoTo,
        ActiveDialog::FindReplace { replace: false },
        ActiveDialog::PasteSpecial,
        ActiveDialog::InsertTable,
        ActiveDialog::ColorPicker,
        ActiveDialog::FontViewer,
        ActiveDialog::MailMerge,
        ActiveDialog::Compliance,
        ActiveDialog::ComplianceCorrect,
        ActiveDialog::LanguagesOverview,
    ] {
        assert!(
            crate::ui::help::dialog_help_url(dlg, Locale::En).is_some(),
            "expected help URL for {dlg:?}"
        );
    }
}

#[test]
fn issue5_and_issue7_doc_properties_and_settings_widths_prevent_overlap() {
    assert!(super::dialog_width_for_kind(&ActiveDialog::DocumentProperties) >= 640.0);
    assert!(super::dialog_width_for_kind(&ActiveDialog::Settings) >= 760.0);
}

#[test]
fn issue8_tabbed_dialogs_pin_fixed_panel_heights() {
    for dlg in [
        ActiveDialog::Settings,
        ActiveDialog::Paragraph,
        ActiveDialog::Tabs,
        ActiveDialog::TableProperties,
        ActiveDialog::Font,
        ActiveDialog::ImageProperties,
        ActiveDialog::ImageCrop,
        ActiveDialog::ImageResize,
        ActiveDialog::ShapeResize,
        ActiveDialog::InsertMediaOle,
        ActiveDialog::FindReplace { replace: false },
        ActiveDialog::FindReplace { replace: true },
        ActiveDialog::InsertBarcode,
        ActiveDialog::InsertSymbol,
        ActiveDialog::GoTo,
        ActiveDialog::Watermark,
    ] {
        let h = super::tabbed_dialog_panel_height_px(dlg);
        assert!(
            matches!(h, Some(v) if v >= 200.0),
            "{dlg:?} must pin a fixed tab panel height"
        );
        let panel_h = h.unwrap();
        let win_h = super::dialog_default_height_for_kind(&dlg);
        assert!(
            win_h >= panel_h + super::tabbed_dialog_chrome_height_px(dlg),
            "{dlg:?} window height ({win_h}) must fit largest panel ({panel_h}) plus chrome"
        );
    }
    assert_eq!(
        super::tabbed_dialog_panel_height_px(ActiveDialog::FindReplace { replace: false }),
        super::tabbed_dialog_panel_height_px(ActiveDialog::FindReplace { replace: true })
    );
    assert_eq!(
        super::tabbed_dialog_panel_height_px(ActiveDialog::ImageProperties),
        super::tabbed_dialog_panel_height_px(ActiveDialog::ImageCrop)
    );
    assert_eq!(
        super::tabbed_dialog_panel_height_px(ActiveDialog::About),
        None
    );
}

#[test]
fn dialog_resizability_defaults_to_false_with_explicit_exceptions() {
    let all_dialogs = [
        ActiveDialog::Font,
        ActiveDialog::Paragraph,
        ActiveDialog::Tabs,
        ActiveDialog::BordersAndShading,
        ActiveDialog::PageSetup,
        ActiveDialog::TableProperties,
        ActiveDialog::SplitCell,
        ActiveDialog::ImageProperties,
        ActiveDialog::ImageCrop,
        ActiveDialog::ImageResize,
        ActiveDialog::Hyperlink,
        ActiveDialog::Bookmark,
        ActiveDialog::Equation,
        ActiveDialog::Watermark,
        ActiveDialog::FindReplace { replace: false },
        ActiveDialog::FindReplace { replace: true },
        ActiveDialog::WordCount,
        ActiveDialog::NewStyle,
        ActiveDialog::ModifyStyle,
        ActiveDialog::ManageStyles,
        ActiveDialog::TableStyle,
        ActiveDialog::Spelling,
        ActiveDialog::Language,
        ActiveDialog::Print,
        ActiveDialog::About,
        ActiveDialog::RecoveryPrompt,
        ActiveDialog::UnsavedChangesPrompt,
        ActiveDialog::CompareDocuments,
        ActiveDialog::SaveNamedVersion,
        ActiveDialog::MarkdownSaveLossPrompt,
        ActiveDialog::OdtSaveLossPrompt,
        ActiveDialog::PasteSpecial,
        ActiveDialog::PageBorders,
        ActiveDialog::ProtectDocument,
        ActiveDialog::Settings,
        ActiveDialog::InsertSymbol,
        ActiveDialog::GoTo,
        ActiveDialog::DocumentProperties,
        ActiveDialog::InsertTable,
        ActiveDialog::DropCap,
        ActiveDialog::LineNumbers,
        ActiveDialog::TableFormula,
        ActiveDialog::TableSort,
        ActiveDialog::ConvertTextTable {
            table_to_text: false,
        },
        ActiveDialog::MultilevelList,
        ActiveDialog::Caption,
        ActiveDialog::TableOfFigures,
        ActiveDialog::CrossReference,
        ActiveDialog::MarkIndexEntry,
        ActiveDialog::InsertIndex,
        ActiveDialog::ManageSources,
        ActiveDialog::InsertCitation,
        ActiveDialog::MasterDocument,
        ActiveDialog::MasterApplyTemplate,
        ActiveDialog::ConvertToMasterPrompt,
        ActiveDialog::ConvertToMasterDocument,
        ActiveDialog::MultiOpenPrompt,
        ActiveDialog::MarkTocEntry,
        ActiveDialog::CompressImage,
        ActiveDialog::InsertShape,
        ActiveDialog::ShapeProperties,
        ActiveDialog::ShapeResize,
        ActiveDialog::SmartArt,
        ActiveDialog::InsertBarcode,
        ActiveDialog::InsertMediaOle,
        ActiveDialog::ContentControl,
        ActiveDialog::Thesaurus,
        ActiveDialog::Hyphenation,
        ActiveDialog::MergeDocuments,
        ActiveDialog::PrivacyInspector,
        ActiveDialog::Redaction,
        ActiveDialog::ExportLossPrompt,
        ActiveDialog::ColorPicker,
        ActiveDialog::BatchExport,
        ActiveDialog::ImportNotices,
        ActiveDialog::FontViewer,
        ActiveDialog::MailMerge,
        ActiveDialog::Compliance,
        ActiveDialog::ComplianceCorrect,
        ActiveDialog::LanguagesOverview,
        ActiveDialog::UpdateCheck,
    ];
    for dlg in all_dialogs {
        let expected = matches!(dlg, ActiveDialog::Print | ActiveDialog::ImportNotices);
        assert_eq!(
            super::dialog_is_resizable(&dlg),
            expected,
            "unexpected resizability for {dlg:?}"
        );
        let h = super::dialog_default_height_for_kind(&dlg);
        assert!(
            (220.0..=720.0).contains(&h),
            "{dlg:?} height ({h}) must be within non-clipping dialog bounds"
        );
    }
}

#[test]
fn issue11_batch_export_slot_routes_to_dialog_and_validates_state() {
    assert_eq!(
        crate::chrome_router::dialog_for_slot("file.exportMulti"),
        Some(ActiveDialog::BatchExport)
    );
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    assert!(super::dialog_width_for_kind(&ActiveDialog::BatchExport) >= 540.0);
    let title = super::dialog_title_for_kind(&ActiveDialog::BatchExport, cat);
    assert!(!title.is_empty() && !title.starts_with("??"));

    let mut st = super::shell_dialogs::BatchExportDialogState::default();
    assert!(st.is_selected("pdf"));
    st.clear_all();
    assert!(st.validate(cat).is_err());
    st.select_all();
    st.output_dir = String::new();
    assert!(st.validate(cat).is_err());

    let tmp = std::env::temp_dir().join(format!(
        "rocx-issue11-dlg-state-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&tmp).unwrap();
    st.output_dir = tmp.to_string_lossy().into_owned();
    let (dir, fmts) = st.validate(cat).expect("valid batch export state");
    assert_eq!(dir, tmp);
    assert_eq!(fmts.len(), crate::native_io::BATCH_EXPORT_FORMATS.len());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn issue9_qat_customizable_slots_all_resolve_icons() {
    for slot_id in rocx_commands::QAT_CUSTOMIZABLE_SLOTS {
        let icon = crate::ui::slot_widgets::slot_icon(slot_id);
        assert!(
            !matches!(icon, gpui_kit::assets::IconName::SlidersHorizontal),
            "QAT slot `{slot_id}` fell back to generic SlidersHorizontal icon"
        );
    }
}

#[test]
fn issue13_paste_special_use_as_default_persists_when_checked() {
    let legacy: crate::profile::DesktopSettings =
        serde_json::from_str("{}").expect("legacy settings deserialize");
    assert_eq!(
        legacy.default_paste_mode,
        crate::profile::DefaultPasteMode::KeepSourceFormatting
    );

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-issue13-paste-def-{nanos}"));
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let mut session =
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Hello" }),
        ))
        .unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.selectAll").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.copy").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();

    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = super::DialogHost::default();
    state.chrome.active_dialog = ActiveDialog::PasteSpecial;
    host.mounted_dialog = ActiveDialog::PasteSpecial;
    host.paste_special = super::formatting_dialogs::PasteSpecialDialogState {
        mode: super::formatting_dialogs::PasteSpecialMode::PlainText,
        use_as_default: false,
        validation_error: None,
    };
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::PasteSpecial
    ));
    assert_eq!(
        state.settings.default_paste_mode,
        crate::profile::DefaultPasteMode::KeepSourceFormatting
    );

    state.chrome.active_dialog = ActiveDialog::PasteSpecial;
    host.mounted_dialog = ActiveDialog::PasteSpecial;
    host.paste_special = super::formatting_dialogs::PasteSpecialDialogState {
        mode: super::formatting_dialogs::PasteSpecialMode::MergeFormatting,
        use_as_default: true,
        validation_error: None,
    };
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::PasteSpecial
    ));
    assert_eq!(
        state.settings.default_paste_mode,
        crate::profile::DefaultPasteMode::MergeFormatting
    );
    let reloaded = profile.ensure_initialized().expect("reload settings");
    assert_eq!(
        reloaded.default_paste_mode,
        crate::profile::DefaultPasteMode::MergeFormatting
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn paste_special_preselects_mode_and_checks_use_as_default_when_previously_saved() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-paste-special-preselect-{nanos}"));
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let mut session =
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Hello" }),
        ))
        .unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.selectAll").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.copy").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();

    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = super::DialogHost::default();

    // 1. Fresh settings: defaults to KeepSource and use_as_default = false.
    super::prepare_paste_special_state_on_open(&mut host, &state.settings);
    assert_eq!(
        host.paste_special.mode,
        super::formatting_dialogs::PasteSpecialMode::KeepSource
    );
    assert!(!host.paste_special.use_as_default);

    // 2. User picks PlainText without checking use_as_default and confirms.
    state.chrome.active_dialog = ActiveDialog::PasteSpecial;
    host.mounted_dialog = ActiveDialog::PasteSpecial;
    host.paste_special.mode = super::formatting_dialogs::PasteSpecialMode::PlainText;
    host.paste_special.use_as_default = false;
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::PasteSpecial
    ));
    assert_eq!(
        state.settings.last_paste_special_mode,
        Some(crate::profile::DefaultPasteMode::KeepTextOnly)
    );
    assert!(!state.settings.has_custom_default_paste_mode);
    assert_eq!(
        state.settings.default_paste_mode,
        crate::profile::DefaultPasteMode::KeepSourceFormatting
    );

    let reloaded = profile
        .ensure_initialized()
        .expect("reload after non-default");
    assert_eq!(
        reloaded.last_paste_special_mode,
        Some(crate::profile::DefaultPasteMode::KeepTextOnly)
    );
    assert!(!reloaded.has_custom_default_paste_mode);
    super::prepare_paste_special_state_on_open(&mut host, &reloaded);
    assert_eq!(
        host.paste_special.mode,
        super::formatting_dialogs::PasteSpecialMode::PlainText
    );
    assert!(!host.paste_special.use_as_default);

    // 3. User picks MergeFormatting with use_as_default checked and confirms.
    state.chrome.active_dialog = ActiveDialog::PasteSpecial;
    host.mounted_dialog = ActiveDialog::PasteSpecial;
    host.paste_special.mode = super::formatting_dialogs::PasteSpecialMode::MergeFormatting;
    host.paste_special.use_as_default = true;
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::PasteSpecial
    ));
    let reloaded = profile.ensure_initialized().expect("reload after default");
    assert_eq!(
        reloaded.default_paste_mode,
        crate::profile::DefaultPasteMode::MergeFormatting
    );
    assert_eq!(
        reloaded.last_paste_special_mode,
        Some(crate::profile::DefaultPasteMode::MergeFormatting)
    );
    assert!(reloaded.has_custom_default_paste_mode);

    super::prepare_paste_special_state_on_open(&mut host, &reloaded);
    assert_eq!(
        host.paste_special.mode,
        super::formatting_dialogs::PasteSpecialMode::MergeFormatting
    );
    assert!(host.paste_special.use_as_default);

    // 4. User unchecks use_as_default and confirms KeepSource -> clears has_custom_default_paste_mode
    //    and remembers KeepSource while preserving MergeFormatting as default_paste_mode.
    state.chrome.active_dialog = ActiveDialog::PasteSpecial;
    host.mounted_dialog = ActiveDialog::PasteSpecial;
    host.paste_special.mode = super::formatting_dialogs::PasteSpecialMode::KeepSource;
    host.paste_special.use_as_default = false;
    assert!(super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::PasteSpecial
    ));
    let reloaded = profile.ensure_initialized().expect("reload after uncheck");
    assert_eq!(
        reloaded.default_paste_mode,
        crate::profile::DefaultPasteMode::MergeFormatting
    );
    assert_eq!(
        reloaded.last_paste_special_mode,
        Some(crate::profile::DefaultPasteMode::KeepSourceFormatting)
    );
    assert!(!reloaded.has_custom_default_paste_mode);

    super::prepare_paste_special_state_on_open(&mut host, &reloaded);
    assert_eq!(
        host.paste_special.mode,
        super::formatting_dialogs::PasteSpecialMode::KeepSource
    );
    assert!(!host.paste_special.use_as_default);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dialog_persistence_keys_and_width_budgets_cover_chrome_and_scrollbar_gutter() {
    let mut keys = std::collections::BTreeSet::new();
    let all_dialogs = [
        ActiveDialog::Font,
        ActiveDialog::Paragraph,
        ActiveDialog::Tabs,
        ActiveDialog::BordersAndShading,
        ActiveDialog::PageSetup,
        ActiveDialog::TableProperties,
        ActiveDialog::SplitCell,
        ActiveDialog::ImageProperties,
        ActiveDialog::ImageCrop,
        ActiveDialog::ImageResize,
        ActiveDialog::Hyperlink,
        ActiveDialog::Bookmark,
        ActiveDialog::Equation,
        ActiveDialog::Watermark,
        ActiveDialog::FindReplace { replace: false },
        ActiveDialog::WordCount,
        ActiveDialog::NewStyle,
        ActiveDialog::ModifyStyle,
        ActiveDialog::ManageStyles,
        ActiveDialog::TableStyle,
        ActiveDialog::Spelling,
        ActiveDialog::Language,
        ActiveDialog::Print,
        ActiveDialog::About,
        ActiveDialog::RecoveryPrompt,
        ActiveDialog::UnsavedChangesPrompt,
        ActiveDialog::CompareDocuments,
        ActiveDialog::SaveNamedVersion,
        ActiveDialog::MarkdownSaveLossPrompt,
        ActiveDialog::OdtSaveLossPrompt,
        ActiveDialog::PasteSpecial,
        ActiveDialog::PageBorders,
        ActiveDialog::ProtectDocument,
        ActiveDialog::Settings,
        ActiveDialog::InsertSymbol,
        ActiveDialog::GoTo,
        ActiveDialog::DocumentProperties,
        ActiveDialog::InsertTable,
        ActiveDialog::DropCap,
        ActiveDialog::LineNumbers,
        ActiveDialog::TableFormula,
        ActiveDialog::TableSort,
        ActiveDialog::ConvertTextTable {
            table_to_text: false,
        },
        ActiveDialog::MultilevelList,
        ActiveDialog::Caption,
        ActiveDialog::TableOfFigures,
        ActiveDialog::CrossReference,
        ActiveDialog::MarkIndexEntry,
        ActiveDialog::InsertIndex,
        ActiveDialog::ManageSources,
        ActiveDialog::InsertCitation,
        ActiveDialog::MasterDocument,
        ActiveDialog::MasterApplyTemplate,
        ActiveDialog::ConvertToMasterPrompt,
        ActiveDialog::ConvertToMasterDocument,
        ActiveDialog::MultiOpenPrompt,
        ActiveDialog::MarkTocEntry,
        ActiveDialog::CompressImage,
        ActiveDialog::InsertShape,
        ActiveDialog::ShapeProperties,
        ActiveDialog::ShapeResize,
        ActiveDialog::SmartArt,
        ActiveDialog::InsertBarcode,
        ActiveDialog::InsertMediaOle,
        ActiveDialog::ContentControl,
        ActiveDialog::Thesaurus,
        ActiveDialog::Hyphenation,
        ActiveDialog::MergeDocuments,
        ActiveDialog::PrivacyInspector,
        ActiveDialog::Redaction,
        ActiveDialog::ExportLossPrompt,
        ActiveDialog::ColorPicker,
        ActiveDialog::BatchExport,
        ActiveDialog::ImportNotices,
        ActiveDialog::FontViewer,
        ActiveDialog::MailMerge,
        ActiveDialog::Compliance,
        ActiveDialog::ComplianceCorrect,
        ActiveDialog::LanguagesOverview,
        ActiveDialog::UpdateCheck,
    ];
    for dlg in all_dialogs {
        let key = super::dialog_persistence_key(&dlg);
        assert!(
            !key.is_empty() && key != "none" && keys.insert(key),
            "duplicate or invalid persistence key `{key}` for {dlg:?}"
        );
        let w = super::dialog_width_for_kind(&dlg);
        assert!(
            w >= 500.0,
            "{dlg:?} width ({w}) must fit controls + 40px padding + {}px scrollbar gutter",
            super::DIALOG_SCROLLBAR_GUTTER_PX
        );
    }
}

#[test]
fn normalize_hex_or_auto_accepts_hash_prefixed_and_shorthand_hex() {
    let cat = catalog(Locale::En);
    assert_eq!(
        super::normalize_hex_or_auto("#ff00aa", true, cat).unwrap(),
        Some("FF00AA".to_owned())
    );
    assert_eq!(
        super::normalize_hex_or_auto("#f0a", true, cat).unwrap(),
        Some("FF00AA".to_owned())
    );
    assert_eq!(
        super::normalize_hex_or_auto("auto", true, cat).unwrap(),
        None
    );
    assert!(super::normalize_hex_or_auto("#12", false, cat).is_err());
}

#[test]
fn confirm_insert_shape_records_recent_shape_template() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-recent-shape-{nanos}"));
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let session =
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = super::DialogHost::default();
    host.insert_shape.template_id = "line_arrow".to_owned();
    super::apply_confirmed_dialog_state_core(&mut state, &mut host, ActiveDialog::InsertShape);
    assert_eq!(state.settings.recent_shapes, vec!["line_arrow".to_owned()]);
    let reloaded = profile.ensure_initialized().expect("reload settings");
    assert_eq!(reloaded.recent_shapes, vec!["line_arrow".to_owned()]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dialog_host_deferred_mount_tracks_generation_and_deduplicates_syncs() {
    let mut host = super::DialogHost::default();
    assert!(!host.should_mount_dialog(ActiveDialog::None));
    assert!(host.should_mount_dialog(ActiveDialog::Paragraph));

    let gen1 = host.begin_dialog_mount(ActiveDialog::Paragraph);
    assert!(
        !host.should_mount_dialog(ActiveDialog::Paragraph),
        "repeated sync while Paragraph mount is pending must be deduplicated"
    );
    assert!(host.is_pending_mount_current(ActiveDialog::Paragraph, gen1));
    assert!(host.should_mount_dialog(ActiveDialog::PageSetup));

    let gen2 = host.begin_dialog_mount(ActiveDialog::PageSetup);
    assert_ne!(gen1, gen2);
    assert!(!host.is_pending_mount_current(ActiveDialog::Paragraph, gen1));
    assert!(!host.fail_dialog_mount(ActiveDialog::Paragraph, gen1));
    assert!(host.is_pending_mount_current(ActiveDialog::PageSetup, gen2));

    host.mounted_dialog = ActiveDialog::PageSetup;
    assert!(host.fail_dialog_mount(ActiveDialog::PageSetup, gen2));
    assert_eq!(host.mounted_dialog, ActiveDialog::None);
    assert_eq!(host.pending_dialog_mount, None);

    let gen3 = host.begin_dialog_mount(ActiveDialog::Font);
    host.cancel_pending_dialog_mount();
    assert!(!host.is_pending_mount_current(ActiveDialog::Font, gen3));
    assert!(host.should_mount_dialog(ActiveDialog::Font));
}

#[test]
fn dialog_alignment_icons_match_toolbar_slot_icons() {
    use gpui_kit::assets::IconName;

    use crate::ui::slot_widgets::slot_icon;

    assert_eq!(
        super::horizontal_align_icon("left"),
        slot_icon("paragraph.alignLeft")
    );
    assert_eq!(
        super::horizontal_align_icon("center"),
        slot_icon("paragraph.alignCenter")
    );
    assert_eq!(
        super::horizontal_align_icon("right"),
        slot_icon("paragraph.alignRight")
    );
    assert_eq!(
        super::horizontal_align_icon("both"),
        slot_icon("paragraph.alignJustify")
    );
    assert_eq!(super::horizontal_align_icon("decimal"), IconName::Hash);
    assert_eq!(
        super::horizontal_align_icon("bar"),
        IconName::SeparatorVertical
    );

    assert_eq!(
        super::vertical_align_icon("top"),
        IconName::AlignVerticalJustifyStart
    );
    assert_eq!(
        super::vertical_align_icon("center"),
        slot_icon("table.cellAlign")
    );
    assert_eq!(
        super::vertical_align_icon("middle"),
        slot_icon("table.cellAlign")
    );
    assert_eq!(
        super::vertical_align_icon("bottom"),
        IconName::AlignVerticalJustifyEnd
    );
    assert_eq!(
        super::vertical_align_icon("both"),
        IconName::AlignVerticalSpaceBetween
    );
    assert_eq!(
        super::vertical_align_icon("justify"),
        IconName::AlignVerticalSpaceBetween
    );
}

#[test]
fn color_picker_window_uses_two_column_dimensions_and_is_non_resizable() {
    assert_eq!(
        super::dialog_width_for_kind(&ActiveDialog::ColorPicker),
        super::color_picker::COLOR_PICKER_DIALOG_WIDTH_PX
    );
    assert_eq!(
        super::dialog_default_height_for_kind(&ActiveDialog::ColorPicker),
        super::color_picker::COLOR_PICKER_DIALOG_HEIGHT_PX
    );
    assert!(!super::dialog_is_resizable(&ActiveDialog::ColorPicker));
}

#[test]
fn audit_fit_dialog_widths_and_heights_cover_controls_without_clipping() {
    for (kind, min_height) in [
        (ActiveDialog::ContentControl, 720.0),
        (ActiveDialog::PageSetup, 720.0),
        (ActiveDialog::Equation, 720.0),
        (ActiveDialog::MultilevelList, 700.0),
        (ActiveDialog::InsertTable, 600.0),
        (ActiveDialog::CompressImage, 620.0),
        (ActiveDialog::LineNumbers, 575.0),
        (ActiveDialog::BordersAndShading, 500.0),
        (ActiveDialog::InsertCitation, 490.0),
        (ActiveDialog::About, 370.0),
    ] {
        assert!(super::dialog_default_height_for_kind(&kind) >= min_height);
    }

    for (kind, min_width) in [
        (ActiveDialog::ManageSources, 920.0),
        (ActiveDialog::Paragraph, 800.0),
        (ActiveDialog::TableProperties, 800.0),
        (ActiveDialog::PageSetup, 710.0),
        (ActiveDialog::Hyphenation, 700.0),
        (ActiveDialog::Thesaurus, 680.0),
        (ActiveDialog::ImageProperties, 680.0),
        (ActiveDialog::CompressImage, 640.0),
        (ActiveDialog::InsertTable, 630.0),
        (ActiveDialog::DropCap, 630.0),
        (ActiveDialog::LineNumbers, 630.0),
        (ActiveDialog::MarkTocEntry, 630.0),
    ] {
        assert!(super::dialog_width_for_kind(&kind) >= min_width);
    }

    assert!(
        super::tabbed_dialog_chrome_height_px(ActiveDialog::InsertMediaOle) >= 220.0,
        "InsertMediaOle must budget chrome height for bottom security notice"
    );
    assert!(super::tabbed_dialog_panel_height_px(ActiveDialog::Settings) >= Some(590.0));
    assert!(super::tabbed_dialog_panel_height_px(ActiveDialog::TableProperties) >= Some(510.0));
}

#[test]
fn dropdown_selector_selected_option_label_handles_match_fallback_and_empty() {
    let empty: Vec<(u8, String)> = Vec::new();
    assert_eq!(super::selected_option_label(&empty, &1), "");

    let opts = vec![
        (1u8, "Alpha".to_owned()),
        (2u8, "Beta".to_owned()),
        (3u8, "Gamma".to_owned()),
    ];
    assert_eq!(super::selected_option_label(&opts, &2), "Beta");
    assert_eq!(super::selected_option_label(&opts, &99), "Alpha");
}

#[test]
fn dropdown_selector_index_label_handles_in_bounds_out_of_bounds_and_empty() {
    let empty: Vec<String> = Vec::new();
    assert_eq!(super::selected_option_label_by_index(&empty, Some(0)), "");
    assert_eq!(super::selected_option_label_by_index(&empty, None), "");

    let labels = vec!["First".to_owned(), "Second".to_owned(), "Third".to_owned()];
    assert_eq!(
        super::selected_option_label_by_index(&labels, Some(1)),
        "Second"
    );
    assert_eq!(
        super::selected_option_label_by_index(&labels, Some(99)),
        "First"
    );
    assert_eq!(
        super::selected_option_label_by_index(&labels, None),
        "First"
    );
}

#[test]
fn dropdown_selector_scroll_cap_and_gutter_activate_above_eight_items() {
    assert_eq!(super::dropdown_scroll_max_height(0), None);
    assert_eq!(super::dropdown_scroll_max_height(8), None);
    assert_eq!(
        super::dropdown_scroll_max_height(9),
        Some(super::DROPDOWN_MAX_HEIGHT_PX)
    );
    assert_eq!(super::dropdown_item_right_padding(8), 0.0);
    assert_eq!(
        super::dropdown_item_right_padding(9),
        super::DROPDOWN_SCROLLBAR_GUTTER_PX
    );
    const {
        assert!(super::DROPDOWN_SCROLLBAR_GUTTER_PX >= 16.0);
    }
}

#[test]
fn radio_selector_disabled_flags_preserve_per_item_state_and_pad_short_slices() {
    assert_eq!(
        super::resolve_disabled_flags(3, &[false, true]),
        vec![false, true, false]
    );
    assert_eq!(
        super::resolve_disabled_flags(2, &[true, false, true]),
        vec![true, false]
    );
    assert_eq!(
        super::resolve_disabled_flags(3, &[]),
        vec![false, false, false]
    );
}

#[test]
fn radio_selector_narrow_pane_stacks_above_two_options() {
    assert!(super::radio_horizontal_for_narrow_pane(0));
    assert!(super::radio_horizontal_for_narrow_pane(2));
    assert!(!super::radio_horizontal_for_narrow_pane(3));
    assert!(!super::radio_horizontal_for_narrow_pane(4));
}
