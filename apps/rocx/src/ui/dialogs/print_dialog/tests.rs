use rocx_commands::PathSandbox;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_i18n::{Locale, catalog};
use rocx_paint_ir::{DisplayCommand, PageDisplayList, Rgba8, kurbo};
use rocx_print::{PrintParity, build_print_pdf};

use super::{ImpositionChoice, PrintDialogState, SheetSizeChoice, rasterize_print_preview_sheet};

fn sample_pages(count: usize) -> Vec<PageDisplayList> {
    (0..count)
        .map(|idx| {
            let mut page = PageDisplayList::new(idx, 612.0, 792.0).expect("page");
            page.push(DisplayCommand::FillRect {
                rect: kurbo::Rect::new(72.0, 72.0, 240.0, 144.0),
                color: Rgba8::rgb(20, 40, 120),
            });
            page
        })
        .collect()
}

#[test]
fn print_dialog_computes_imposed_sheet_counts_and_validates_ranges() {
    let cat = catalog(Locale::En);
    let pages = sample_pages(4);
    let mut st = PrintDialogState::new(&pages, cat);
    assert_eq!(st.imposed_sheet_count(), 4);

    st.imposition = ImpositionChoice::NUp2;
    st.rebuild_plan_and_imposed(cat);
    assert_eq!(st.imposed_sheet_count(), 2);

    st.imposition = ImpositionChoice::NUp4;
    st.rebuild_plan_and_imposed(cat);
    assert_eq!(st.imposed_sheet_count(), 1);

    st.imposition = ImpositionChoice::BookletLeft;
    st.sheet_size = SheetSizeChoice::A4;
    st.rebuild_plan_and_imposed(cat);
    assert_eq!(st.imposed_sheet_count(), 2);

    // Out-of-bounds range "999" and inverted range "5-2" produce inline validation error.
    st.range_all = false;
    st.page_range_text = "999".to_owned();
    st.rebuild_plan_and_imposed(cat);
    assert!(st.validation_error.is_some());
    assert_eq!(st.imposed_sheet_count(), 0);

    st.page_range_text = "5-2".to_owned();
    st.rebuild_plan_and_imposed(cat);
    assert!(st.validation_error.is_some());

    // Odd-only parity on valid range 1-4 -> 2 pages -> 1 booklet sheet / 2 single sheets.
    st.imposition = ImpositionChoice::Single;
    st.page_range_text = "1-4".to_owned();
    st.parity = PrintParity::OddOnly;
    st.rebuild_plan_and_imposed(cat);
    assert!(st.validation_error.is_none());
    assert_eq!(st.imposed_sheet_count(), 2);

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let cfg = st.build_pipeline_config(cat).expect("pipeline cfg");
    let pdf = build_print_pdf(&st.source_pages, &fonts, &cfg).expect("pdf bytes");
    assert!(pdf.starts_with(b"%PDF-1."));
    let img = rasterize_print_preview_sheet(&st.imposed_pages[0], &fonts).expect("preview");
    let mut drops = Vec::new();
    st.replace_preview_image(Some(img), &mut drops);
    st.replace_preview_image(None, &mut drops);
    assert_eq!(drops.len(), 1);

    let confined = PathSandbox::confined(Vec::new(), Vec::new());
    assert!(PrintDialogState::check_print_sandbox(&confined).is_err());

    // Aspect ratio helper keeps proportional sheet fit <= 280x360 for portrait, landscape, NUp2, and Booklet.
    let (por_w, por_h) = super::fit_print_preview_sheet_size(612.0, 792.0, 280.0, 360.0);
    assert!(por_w <= 280.0 && por_h <= 360.0);
    assert!(((por_w / por_h) - (612.0_f32 / 792.0_f32)).abs() < 0.01);

    let (land_w, land_h) = super::fit_print_preview_sheet_size(792.0, 612.0, 280.0, 360.0);
    assert!(land_w <= 280.0 && land_h <= 360.0);
    assert!(land_w > land_h);
    assert!(((land_w / land_h) - (792.0_f32 / 612.0_f32)).abs() < 0.01);

    let mut st_aspect = PrintDialogState::new(&pages, cat);
    st_aspect.preview_image =
        Some(rasterize_print_preview_sheet(&st_aspect.imposed_pages[0], &fonts).unwrap());
    let (single_w, single_h) = super::print_preview_box_dimensions(&st_aspect).unwrap();
    assert!(single_h > single_w);

    st_aspect.imposition = ImpositionChoice::NUp2;
    st_aspect.rebuild_plan_and_imposed(cat);
    let nup2_sheet = &st_aspect.imposed_pages[0];
    let (nup2_w, nup2_h) = super::print_preview_box_dimensions(&st_aspect).unwrap();
    assert!(nup2_w <= 280.0 && nup2_h <= 360.0);
    assert!(nup2_w > nup2_h);
    assert!(
        ((f64::from(nup2_w) / f64::from(nup2_h)) - (nup2_sheet.width_pt / nup2_sheet.height_pt))
            .abs()
            < 0.01
    );

    st_aspect.imposition = ImpositionChoice::BookletLeft;
    st_aspect.rebuild_plan_and_imposed(cat);
    let bkl_sheet = &st_aspect.imposed_pages[0];
    let (bkl_w, bkl_h) = super::print_preview_box_dimensions(&st_aspect).unwrap();
    assert!(bkl_w <= 280.0 && bkl_h <= 360.0);
    assert!(bkl_w > bkl_h);
    assert!(
        ((f64::from(bkl_w) / f64::from(bkl_h)) - (bkl_sheet.width_pt / bkl_sheet.height_pt)).abs()
            < 0.01
    );
}

#[test]
fn paint_clean_source_pages_honors_active_markup_mode_and_comment_highlights() {
    use rocx_commands::{CommandRequest, DocumentSelection, EditorSession, SessionConfig};
    use rocx_contracts::{CommandId, MarkupFilter, MarkupViewMode, ResourceLimits};
    use rocx_layout::CaretPosition;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, OoxmlPackage, StoryScope, WarningCollector, build_ooxml_part,
        ensure_part, read_xml_bounded,
    };
    use serde_json::json;

    let blank = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut pkg = blank.package().clone();
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">Keep </w:t></w:r>
                  <w:del w:id="1" w:author="A" w:date="2026-11-22T00:00:00Z"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del>
                  <w:ins w:id="2" w:author="B" w:date="2026-11-22T00:00:00Z"><w:r><w:t>new</w:t></w:r></w:ins>
                </w:p>
              </w:body>
            </w:document>"#;
    let mut warnings = WarningCollector::new(16);
    let raw_doc = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::default()).unwrap();
    let part = build_ooxml_part(
        pkg.main_part_id().clone(),
        CONTENT_TYPE_DOCUMENT_MAIN,
        &raw_doc,
        &mut warnings,
    )
    .unwrap();
    ensure_part(&mut pkg, part).unwrap();
    let bytes = pkg.to_bytes().unwrap();
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

    let mut session =
        EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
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
                    paragraph_id: p0,
                    utf16_offset: 4,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("comment.create").unwrap(),
            json!({ "text": "Print comment" }),
        ))
        .unwrap();

    session.set_markup_mode(MarkupViewMode::NoMarkup);
    let no_markup_pages = super::paint_clean_source_pages(&mut session);
    assert_eq!(no_markup_pages.len(), 1);
    let no_markup_hash = no_markup_pages[0].content_hash();

    session.set_markup_mode(MarkupViewMode::AllMarkup);
    let all_markup_pages = super::paint_clean_source_pages(&mut session);
    assert_eq!(all_markup_pages.len(), 1);
    let all_markup_hash = all_markup_pages[0].content_hash();
    assert_ne!(
        all_markup_hash, no_markup_hash,
        "AllMarkup print output must differ from NoMarkup when revisions exist"
    );

    let all_markup_repeat = super::paint_clean_source_pages(&mut session);
    assert_eq!(all_markup_repeat[0].content_hash(), all_markup_hash);

    session.set_markup_filter(MarkupFilter {
        show_comments: false,
        ..MarkupFilter::default()
    });
    let all_no_comments = super::paint_clean_source_pages(&mut session);
    assert_ne!(
        all_no_comments[0].content_hash(),
        all_markup_hash,
        "disabling show_comments must alter painted print output"
    );
}

#[test]
fn print_dialog_imposition_copies_sandbox_and_preview_fit_edges() {
    let cat = catalog(Locale::En);
    let mut empty = PrintDialogState::new(&[], cat);
    assert_eq!(empty.imposed_sheet_count(), 0);
    assert!(super::print_preview_box_dimensions(&empty).is_none());
    empty.copies_text = "abc".to_owned();
    empty.validate_copies_input(cat);
    assert!(empty.validation_error.is_some());

    let page = rocx_paint_ir::PageDisplayList::new(0, 612.0, 792.0).unwrap();
    let mut st = PrintDialogState::new(&[page], cat);
    for imp in [
        ImpositionChoice::Single,
        ImpositionChoice::NUp2,
        ImpositionChoice::NUp4,
        ImpositionChoice::NUp6,
        ImpositionChoice::NUp9,
        ImpositionChoice::NUp16,
        ImpositionChoice::BookletLeft,
        ImpositionChoice::BookletRight,
    ] {
        let _ = imp.to_mode();
        for sz in [
            SheetSizeChoice::LETTER,
            SheetSizeChoice::A4,
            SheetSizeChoice::LEGAL,
        ] {
            assert!(sz.to_sheet_size_for_imposition(imp).is_some());
        }
    }
    st.range_all = false;
    st.page_range_text = "5-2".to_owned();
    st.rebuild_plan_and_imposed(cat);
    assert!(st.validation_error.is_some());
    st.validate_copies_input(cat);
    assert!(st.validation_error.is_some());

    st.range_all = true;
    st.copies_text = "2".to_owned();
    st.rebuild_plan_and_imposed(cat);
    assert!(st.validation_error.is_none());
    let cfg = st.build_pipeline_config(cat).expect("valid config");
    assert_eq!(cfg.job.copies, 2);

    let (fw, fh) = super::fit_print_preview_sheet_size(f64::NAN, -10.0, 280.0, 360.0);
    assert!(fw > 0.0 && fh > 0.0);

    assert!(PrintDialogState::check_print_sandbox(&PathSandbox::unrestricted()).is_ok());
    let confined = PathSandbox::confined(Vec::new(), Vec::new());
    assert!(PrintDialogState::check_print_sandbox(&confined).is_err());
}

#[test]
fn print_dialog_nup16_maps_to_sixteen_grid() {
    use rocx_print::{ImpositionMode, NUpCount, NUpOrder, SheetSize};

    assert_eq!(
        ImpositionChoice::NUp16.to_mode(),
        ImpositionMode::NUp {
            pages_per_sheet: NUpCount::Sixteen,
            order: NUpOrder::LeftToRightTopToBottom,
            draw_borders: false,
        }
    );
    let sheet = SheetSizeChoice::LETTER
        .to_sheet_size_for_imposition(ImpositionChoice::NUp16)
        .expect("letter sheet for 16-up");
    assert!(sheet.width_pt < sheet.height_pt);
    assert_eq!(sheet, SheetSize::LETTER);

    let cat = catalog(Locale::En);
    let pages: Vec<_> = (0..16)
        .map(|i| rocx_paint_ir::PageDisplayList::new(i, 612.0, 792.0).unwrap())
        .collect();
    let mut st = PrintDialogState::new(&pages, cat);
    st.imposition = ImpositionChoice::NUp16;
    st.rebuild_plan_and_imposed(cat);
    assert_eq!(st.imposed_sheet_count(), 1);
    for loc in Locale::ALL {
        let label = catalog(loc).translate("print.nupSixteen");
        assert!(!label.is_empty() && !label.starts_with("??"));
    }
}

#[test]
fn paint_clean_source_pages_remains_print_layout_in_web_and_draft_modes() {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;

    use super::paint_clean_source_pages;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Print Page 1" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Print Page 2" }),
        ))
        .unwrap();

    let print_pages = paint_clean_source_pages(&mut session);
    assert_eq!(print_pages.len(), 2);

    session.set_view_mode(rocx_contracts::DocumentViewMode::WebLayout);
    session.set_viewport_width_pt(Some(500.0));
    assert_eq!(session.ensure_layout().unwrap().total_pages(), 1);
    let web_print_pages = paint_clean_source_pages(&mut session);
    assert_eq!(web_print_pages.len(), 2);
    assert_eq!(
        web_print_pages[0].content_hash(),
        print_pages[0].content_hash()
    );
    assert_eq!(
        session.view_mode(),
        rocx_contracts::DocumentViewMode::WebLayout
    );

    session.set_view_mode(rocx_contracts::DocumentViewMode::Draft);
    assert_eq!(session.ensure_layout().unwrap().total_pages(), 1);
    let draft_print_pages = paint_clean_source_pages(&mut session);
    assert_eq!(draft_print_pages.len(), 2);
    assert_eq!(
        draft_print_pages[1].content_hash(),
        print_pages[1].content_hash()
    );
    assert_eq!(session.view_mode(), rocx_contracts::DocumentViewMode::Draft);
}

#[test]
fn print_dialog_applies_hardware_options_grayscale_and_comments_preview() {
    let mut session =
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Hardware print verification" }),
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
            rocx_contracts::CommandId::new("text.color").unwrap(),
            serde_json::json!({ "color": "#C0392B" }),
        ))
        .unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("comment.create").unwrap(),
            serde_json::json!({ "text": "Check color and comments imposition" }),
        ))
        .unwrap();

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::default());
    let mut state = PrintDialogState::from_session(&mut session, cat);
    assert!(!state.printers.is_empty());
    assert!(!state.printable_comments.is_empty());

    state.duplex = rocx_contracts::DuplexMode::LongEdge;
    state.color_mode = rocx_contracts::PrintColorMode::Color;
    state.comments_mode = rocx_contracts::PrintCommentsMode::None;
    state.rebuild_plan_and_imposed(cat);
    let base_count = state.imposed_pages.len();
    assert_eq!(base_count, 1);

    state.comments_mode = rocx_contracts::PrintCommentsMode::EndOfDocument;
    state.color_mode = rocx_contracts::PrintColorMode::Grayscale;
    state.rebuild_plan_and_imposed(cat);
    assert!(
        state.imposed_pages.len() > base_count,
        "EndOfDocument comments mode should append comment page(s) to preview"
    );

    let cfg = state.build_pipeline_config(cat).expect("valid config");
    assert_eq!(cfg.duplex, rocx_contracts::DuplexMode::LongEdge);
    assert_eq!(cfg.color_mode, rocx_contracts::PrintColorMode::Grayscale);
    assert_eq!(
        cfg.comments_mode,
        rocx_contracts::PrintCommentsMode::EndOfDocument
    );

    let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let first_sheet = state.imposed_pages.first().expect("preview sheet");
    let img = rasterize_print_preview_sheet(first_sheet, &fonts).expect("preview raster");
    let rgba = img.as_bytes(0).expect("raster rgba frame");
    assert!(
        rgba.as_chunks::<4>()
            .0
            .iter()
            .all(|px| px[0] == px[1] && px[1] == px[2])
    );

    // Verify color mode executes before imposition so booklet fold marks retain their exact color.
    state.imposition = super::ImpositionChoice::BookletLeft;
    state.color_mode = rocx_contracts::PrintColorMode::BlackTextOnly;
    state.comments_mode = rocx_contracts::PrintCommentsMode::None;
    state.rebuild_plan_and_imposed(cat);
    let booklet_sheet = state.imposed_pages.first().expect("booklet sheet");
    assert!(
        booklet_sheet.commands.iter().any(|cmd| matches!(
            cmd,
            rocx_paint_ir::DisplayCommand::StrokePathStyled {
                color,
                ..
            } if *color == rocx_paint_ir::Rgba8::rgb(160, 160, 160)
        )),
        "booklet fold mark stroke must be emitted after pre-imposition color transform"
    );

    // Async discovery updates printers cleanly on matching generation and ignores stale ones.
    assert!(state.is_discovering_printers);
    state.printer_discovery_generation = 2;
    assert!(!state.apply_discovered_printers(
        1,
        vec![rocx_print::PrinterCapabilityInfo {
            name: "Stale_Printer".to_owned(),
            is_default: true,
            supports_duplex: true,
            supports_color: true,
            trays: Vec::new(),
        }]
    ));
    assert!(state.is_discovering_printers);
    assert!(state.apply_discovered_printers(
        2,
        vec![
            rocx_print::PrinterCapabilityInfo {
                name: "Backup_Printer".to_owned(),
                is_default: false,
                supports_duplex: true,
                supports_color: true,
                trays: Vec::new(),
            },
            rocx_print::PrinterCapabilityInfo {
                name: "Default_Mono_Simplex".to_owned(),
                is_default: true,
                supports_duplex: false,
                supports_color: false,
                trays: vec![rocx_print::PaperTrayInfo {
                    id: "Tray1".to_owned(),
                    display_name: "Tray 1".to_owned(),
                }],
            },
        ]
    ));
    assert!(!state.is_discovering_printers);
    assert_eq!(state.selected_printer_index, 1);
    assert_eq!(state.selected_tray.as_deref(), Some("Tray1"));
    assert_eq!(state.duplex, rocx_contracts::DuplexMode::Simplex);
}

#[test]
fn print_sheet_dropdown_matches_all_paper_formats_and_converts_twips_to_pt() {
    use rocx_print::SheetSize;

    use crate::measurement::LengthUnit;

    let cat = catalog(Locale::En);
    let (choices, labels, selected_idx) =
        super::print_sheet_dropdown_options(SheetSizeChoice::A4, LengthUnit::Cm, cat);
    assert_eq!(choices.len(), rocx_store::PAPER_FORMATS.len());
    assert_eq!(labels.len(), rocx_store::PAPER_FORMATS.len());
    assert_eq!(choices[selected_idx], SheetSizeChoice::A4);
    assert!(
        super::super::dropdown_scroll_max_height(labels.len()).is_some(),
        "22 paper formats must activate scrollable dropdown cap and 16px gutter"
    );
    for (spec, (choice, label)) in rocx_store::PAPER_FORMATS
        .iter()
        .zip(choices.iter().zip(labels.iter()))
    {
        assert_eq!(choice.preset_id(), spec.id);
        assert!(label.contains(" × "), "missing dimensions in {label}");
        let pt = choice.to_sheet_size().expect("valid preset SheetSize");
        assert!((pt.width_pt - f64::from(spec.width_twips) / 20.0).abs() < 1e-9);
        assert!((pt.height_pt - f64::from(spec.height_twips) / 20.0).abs() < 1e-9);
    }

    // Verify exact conversion for Letter, A4, Legal, A5, B5, and F4/Folio.
    assert_eq!(
        SheetSizeChoice::LETTER.to_sheet_size(),
        Some(SheetSize::LETTER)
    );
    assert_eq!(SheetSizeChoice::A4.to_sheet_size(), Some(SheetSize::A4));
    assert_eq!(
        SheetSizeChoice::LEGAL.to_sheet_size(),
        Some(SheetSize {
            width_pt: 612.0,
            height_pt: 1008.0,
        })
    );
    let a5 = SheetSizeChoice::from_preset_id("a5")
        .to_sheet_size()
        .expect("a5");
    assert!((a5.width_pt - 419.55).abs() < 1e-9);
    assert!((a5.height_pt - 595.3).abs() < 1e-9);
    let b5 = SheetSizeChoice::from_preset_id("b5")
        .to_sheet_size()
        .expect("b5");
    assert!((b5.width_pt - 498.95).abs() < 1e-9);
    assert!((b5.height_pt - 708.65).abs() < 1e-9);
    let folio = SheetSizeChoice::from_preset_id("folio")
        .to_sheet_size()
        .expect("folio");
    assert!((folio.width_pt - 609.45).abs() < 1e-9);
    assert!((folio.height_pt - 935.45).abs() < 1e-9);
}

#[test]
fn print_sheet_imposition_swap_and_custom_fallback() {
    use rocx_print::SheetSize;

    use crate::measurement::LengthUnit;

    let cat = catalog(Locale::En);
    let a5 = SheetSizeChoice::from_preset_id("a5")
        .to_sheet_size()
        .expect("a5");

    // Imposition orientation swap on 2-up, 6-up, BookletLeft, BookletRight vs portrait otherwise.
    for imp in [
        ImpositionChoice::NUp2,
        ImpositionChoice::NUp6,
        ImpositionChoice::BookletLeft,
        ImpositionChoice::BookletRight,
    ] {
        let swapped = SheetSizeChoice::from_preset_id("a5")
            .to_sheet_size_for_imposition(imp)
            .expect("swapped a5");
        assert!((swapped.width_pt - a5.height_pt).abs() < 1e-9);
        assert!((swapped.height_pt - a5.width_pt).abs() < 1e-9);
    }
    for imp in [
        ImpositionChoice::Single,
        ImpositionChoice::NUp4,
        ImpositionChoice::NUp9,
        ImpositionChoice::NUp16,
    ] {
        let unswapped = SheetSizeChoice::from_preset_id("a5")
            .to_sheet_size_for_imposition(imp)
            .expect("portrait a5");
        assert_eq!(unswapped, a5);
    }

    // Custom sheet fallback preserves dimensions and appears at the end of dropdown options.
    let custom = SheetSizeChoice::Custom {
        width_twips: 10_000,
        height_twips: 14_000,
    };
    assert_eq!(custom.preset_id(), "custom");
    assert_eq!(
        custom.to_sheet_size(),
        Some(SheetSize {
            width_pt: 500.0,
            height_pt: 700.0,
        })
    );
    let (custom_choices, custom_labels, custom_idx) =
        super::print_sheet_dropdown_options(custom, LengthUnit::In, cat);
    assert_eq!(custom_choices.len(), rocx_store::PAPER_FORMATS.len() + 1);
    assert_eq!(custom_choices[custom_idx], custom);
    assert!(custom_labels[custom_idx].contains(" × "));
    assert!(
        SheetSizeChoice::Custom {
            width_twips: 0,
            height_twips: 14_000,
        }
        .to_sheet_size()
        .is_none()
    );
}

#[test]
fn print_dialog_from_session_defaults_to_document_or_locale_paper_format() {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_store::embedded_default_normal_dotx_for_lang;

    // US English session defaults to Letter.
    let mut en_session = EditorSession::from_package(
        embedded_default_normal_dotx_for_lang("en-US"),
        None,
        SessionConfig::default(),
    )
    .expect("en-US session");
    let en_state = PrintDialogState::from_session(&mut en_session, catalog(Locale::En));
    assert_eq!(en_state.sheet_size, SheetSizeChoice::LETTER);
    assert_eq!(
        en_state.measurement_system,
        crate::measurement::MeasurementSystem::Imperial
    );

    // Metric / German session defaults to A4.
    let de_cfg = SessionConfig {
        locale: Locale::De,
        ..SessionConfig::default()
    };
    let mut de_session =
        EditorSession::from_package(embedded_default_normal_dotx_for_lang("de-DE"), None, de_cfg)
            .expect("de-DE session");
    let de_state = PrintDialogState::from_session(&mut de_session, catalog(Locale::De));
    assert_eq!(de_state.sheet_size, SheetSizeChoice::A4);
    assert_eq!(
        de_state.measurement_system,
        crate::measurement::MeasurementSystem::Metric
    );

    // Changing page setup updates PrintDialogState::from_session's initial paper size.
    de_session
        .execute_command(CommandRequest::new(
            CommandId::new("section.pageSetupExtended").expect("cmd"),
            serde_json::json!({
                "pageWidthTwips": 10_318,
                "pageHeightTwips": 14_570,
            }),
        ))
        .expect("set jisB5");
    let jis_state = PrintDialogState::from_session(&mut de_session, catalog(Locale::De));
    assert_eq!(
        jis_state.sheet_size,
        SheetSizeChoice::from_preset_id("jisB5")
    );

    // Custom page dimensions fall back cleanly to SheetSizeChoice::Custom.
    de_session
        .execute_command(CommandRequest::new(
            CommandId::new("section.pageSetupExtended").expect("cmd"),
            serde_json::json!({
                "pageWidthTwips": 11_000,
                "pageHeightTwips": 15_000,
            }),
        ))
        .expect("set custom size");
    let custom_state = PrintDialogState::from_session(&mut de_session, catalog(Locale::De));
    assert_eq!(
        custom_state.sheet_size,
        SheetSizeChoice::Custom {
            width_twips: 11_000,
            height_twips: 15_000,
        }
    );

    // When a document omits w:pgSz, PrintDialogState::from_session falls back to locale default.
    let bare_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/main">
              <w:body><w:p><w:r><w:t>No sectPr</w:t></w:r></w:p></w:body>
            </w:document>"#;
    let mut bare_pkg = rocx_store::OoxmlPackage::new_blank();
    let mut warnings = rocx_store::WarningCollector::new(8);
    let raw_doc = rocx_store::read_xml_bounded(
        bare_xml.as_bytes(),
        &rocx_contracts::ResourceLimits::DEFAULT,
    )
    .unwrap();
    let part = rocx_store::build_ooxml_part(
        bare_pkg.main_part_id().clone(),
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        &raw_doc,
        &mut warnings,
    )
    .unwrap();
    rocx_store::ensure_part(&mut bare_pkg, part).unwrap();
    let fr_cfg = SessionConfig {
        locale: Locale::Fr,
        ..SessionConfig::default()
    };
    let mut bare_fr = EditorSession::from_package(bare_pkg, None, fr_cfg).expect("bare fr session");
    let bare_state = PrintDialogState::from_session(&mut bare_fr, catalog(Locale::Fr));
    assert_eq!(bare_state.sheet_size, SheetSizeChoice::A4);
}

#[test]
fn fit_print_preview_rect_fills_available_space_and_centers_aspect_ratio() {
    let assert_centered_fit = |sheet_w: f64, sheet_h: f64, avail_w: f32, avail_h: f32| {
        let (ox, oy, fw, fh) = super::fit_print_preview_rect(sheet_w, sheet_h, avail_w, avail_h);
        assert!(fw > 0.0 && fh > 0.0);
        assert!(fw <= avail_w + 0.01 && fh <= avail_h + 0.01);
        assert!(
            (fw - avail_w).abs() < 0.05 || (fh - avail_h).abs() < 0.05,
            "expected fit ({fw}x{fh}) to touch container ({avail_w}x{avail_h})"
        );
        assert!(
            ((f64::from(fw) / f64::from(fh)) - (sheet_w / sheet_h)).abs() < 0.01,
            "aspect mismatch for {sheet_w}x{sheet_h} in {avail_w}x{avail_h}: {fw}x{fh}"
        );
        assert!((ox - (avail_w - fw) * 0.5).abs() < 0.01);
        assert!((oy - (avail_h - fh) * 0.5).abs() < 0.01);
        (ox, oy, fw, fh)
    };

    // Default right-half container (~394x530) expands beyond legacy 280x360 box.
    let (_, _, letter_w, letter_h) = assert_centered_fit(612.0, 792.0, 394.0, 530.0);
    assert!(letter_w > 280.0 && letter_h > 360.0);
    let (_, _, a4_w, a4_h) = assert_centered_fit(595.3, 841.9, 394.0, 530.0);
    assert!(a4_w > 280.0 && a4_h > 360.0);
    let (_, _, land_w, land_h) = assert_centered_fit(792.0, 612.0, 394.0, 530.0);
    assert!(land_w > land_h && land_w > 280.0);

    // Resized larger right-half container scales up proportionally.
    let (_, _, big_w, big_h) = assert_centered_fit(612.0, 792.0, 734.0, 710.0);
    assert!(big_w > letter_w && big_h > letter_h);

    // Small container still centers cleanly without overflow.
    assert_centered_fit(612.0, 792.0, 60.0, 120.0);

    // Zero, negative, and non-finite bounds fail safe to empty rect.
    for (aw, ah) in [
        (0.0, 100.0),
        (100.0, 0.0),
        (-5.0, 100.0),
        (100.0, -5.0),
        (f32::NAN, 100.0),
        (100.0, f32::INFINITY),
    ] {
        assert_eq!(
            super::fit_print_preview_rect(612.0, 792.0, aw, ah),
            (0.0, 0.0, 0.0, 0.0)
        );
    }
}

#[test]
fn print_preview_sheet_aspect_pt_and_raster_resolution() {
    let cat = catalog(Locale::En);
    let mut empty = PrintDialogState::new(&[], cat);
    assert_eq!(super::print_preview_sheet_aspect_pt(&empty), None);

    let pages = sample_pages(1);
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let img = rasterize_print_preview_sheet(&pages[0], &fonts).expect("preview raster");
    let img_px = img.size(0);
    assert!(
        img_px.height.0 >= 700,
        "expected crisp raster height >= 700px, got {}",
        img_px.height.0
    );

    // Fallback to preview image pixel dimensions when imposed_pages is empty.
    empty.preview_image = Some(img);
    let fallback = super::print_preview_sheet_aspect_pt(&empty).expect("image aspect fallback");
    assert_eq!(
        fallback,
        (f64::from(img_px.width.0), f64::from(img_px.height.0))
    );

    // Imposed sheet dimensions take precedence when present.
    let st = PrintDialogState::new(&pages, cat);
    assert_eq!(
        super::print_preview_sheet_aspect_pt(&st),
        Some((612.0, 792.0))
    );
}
