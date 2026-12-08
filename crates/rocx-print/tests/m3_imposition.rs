#![forbid(unsafe_code)]

use std::io::Cursor;
use std::sync::Arc;

use rocx_fonts::{
    DiscoveryMode, FontFallbackSpec, FontRegistry, ShapingOptions, segment_paragraph_runs,
    shape_run,
};
use rocx_paint_ir::images::decode_raster_image;
use rocx_paint_ir::{DisplayCommand, PageDisplayList, PositionedGlyph, Rgba8, StrokeDash, kurbo};
use rocx_print::{
    BookletBinding, BookletSheetPair, ImpositionMode, MAX_IMPOSED_SLOTS, MAX_PRINT_COMMANDS,
    MAX_PRINT_PAGES, MAX_PRINT_PRIMITIVES, MAX_SHEET_COMMANDS, MAX_SHEET_DIMENSION_PT, NUpCount,
    NUpOrder, PrintError, PrintJobConfig, PrintParity, PrintPipelineConfig, SheetSize,
    booklet_sheet_pairs, build_print_pdf, impose_display_lists,
    render_display_lists_to_pdf_with_fonts,
};

fn count_pdf_pages(pdf_bytes: &[u8]) -> usize {
    let text = String::from_utf8_lossy(pdf_bytes);
    text.matches("/MediaBox").count()
}

fn assert_valid_pdf_with_page_count(pdf_bytes: &[u8], expected_pages: usize) {
    assert!(pdf_bytes.starts_with(b"%PDF-1."));
    assert!(pdf_bytes.windows(5).any(|w| w == b"%%EOF"));
    let media_boxes = count_pdf_pages(pdf_bytes);
    assert_eq!(
        media_boxes, expected_pages,
        "expected {expected_pages} PDF pages (/MediaBox), got {media_boxes}"
    );
    let text = String::from_utf8_lossy(pdf_bytes);
    let count_marker = format!("/Count {expected_pages}");
    assert!(
        text.contains(&count_marker),
        "expected `{count_marker}` in PDF /Pages catalog"
    );
}

fn make_numbered_page(
    index: usize,
    width_pt: f64,
    height_pt: f64,
    fonts: &FontRegistry,
    with_image: bool,
) -> PageDisplayList {
    let mut page = PageDisplayList::new(index, width_pt, height_pt).expect("valid page");
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, width_pt, height_pt),
        color: Rgba8::WHITE,
    });
    let tint = ((index * 37) % 200) as u8;
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(36.0, 36.0, width_pt - 36.0, 72.0),
        color: Rgba8::rgb(tint, 80, 180),
    });

    let label = format!("Page {}", index + 1);
    let fallback = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        ..FontFallbackSpec::default()
    };
    let script_runs = segment_paragraph_runs(&label, false, &fallback);
    let shaped = shape_run(
        fonts,
        &label,
        &fallback,
        false,
        script_runs[0].script,
        &ShapingOptions {
            font_size_pt: 14.0,
            ..ShapingOptions::default()
        },
    )
    .expect("shape bundled font");
    let font_key = shaped.font_spans[0].font_key.0;
    let mut pen_x = 0.0_f64;
    let glyphs: Vec<PositionedGlyph> = shaped
        .glyphs
        .iter()
        .map(|g| {
            let pos = PositionedGlyph {
                glyph_id: g.glyph_id,
                x: 48.0 + (pen_x + g.x_offset_pt) as f32,
                y: 120.0 - g.y_offset_pt as f32,
            };
            pen_x += g.x_advance_pt;
            pos
        })
        .collect();
    page.push(DisplayCommand::DrawGlyphRun {
        font_key,
        size_pt: 14.0,
        color: Rgba8::BLACK,
        glyphs,
    });

    if with_image {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([40, 120, 220, 255]));
        let mut png_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .expect("png");
        let decoded = Arc::new(decode_raster_image(&png_bytes).expect("decode png"));
        page.push(DisplayCommand::DrawImage {
            rect: kurbo::Rect::new(48.0, 160.0, 96.0, 208.0),
            image: decoded,
            opacity: 1.0,
        });
    }

    page
}

fn extract_slot_transforms(sheet: &PageDisplayList) -> Vec<(kurbo::Rect, kurbo::Affine)> {
    let mut slots = Vec::new();
    let mut iter = sheet.commands.windows(2);
    while let Some([a, b]) = iter.next() {
        if let (DisplayCommand::PushClip(rect), DisplayCommand::PushTransform(affine)) = (a, b) {
            slots.push((*rect, *affine));
        }
    }
    slots
}

fn extract_slot_tints(sheet: &PageDisplayList) -> Vec<u8> {
    let mut tints = Vec::new();
    let mut in_slot = false;
    let mut slot_tint: Option<u8> = None;
    for cmd in &sheet.commands {
        match cmd {
            DisplayCommand::PushClip(_) if !in_slot => {
                in_slot = true;
                slot_tint = None;
            }
            DisplayCommand::FillRect { color, .. }
                if in_slot && *color != Rgba8::WHITE && slot_tint.is_none() =>
            {
                slot_tint = Some(color.r);
            }
            DisplayCommand::PopClip if in_slot => {
                if let Some(t) = slot_tint {
                    tints.push(t);
                }
                in_slot = false;
            }
            _ => {}
        }
    }
    tints
}

fn verify_balanced_stack(commands: &[DisplayCommand]) {
    #[derive(Debug, PartialEq, Eq)]
    enum Kind {
        Clip,
        Transform,
        Opacity,
    }
    let mut stack = Vec::new();
    for cmd in commands {
        match cmd {
            DisplayCommand::PushClip(_) => stack.push(Kind::Clip),
            DisplayCommand::PushTransform(_) => stack.push(Kind::Transform),
            DisplayCommand::PushOpacity(_) => stack.push(Kind::Opacity),
            DisplayCommand::PopClip => assert_eq!(stack.pop(), Some(Kind::Clip)),
            DisplayCommand::PopTransform => assert_eq!(stack.pop(), Some(Kind::Transform)),
            DisplayCommand::PopOpacity => assert_eq!(stack.pop(), Some(Kind::Opacity)),
            _ => {}
        }
    }
    assert!(stack.is_empty(), "unbalanced stack left items: {stack:?}");
}

#[test]
fn booklet_sheet_pairs_pads_to_multiple_of_four_for_left_and_right_binding() {
    assert_eq!(
        booklet_sheet_pairs(0, BookletBinding::Left).unwrap(),
        vec![]
    );
    assert_eq!(
        booklet_sheet_pairs(0, BookletBinding::Right).unwrap(),
        vec![]
    );

    let expected_left: [(usize, Vec<BookletSheetPair>); 8] = [
        (1, vec![(None, Some(0)), (None, None)]),
        (2, vec![(None, Some(0)), (Some(1), None)]),
        (3, vec![(None, Some(0)), (Some(1), Some(2))]),
        (4, vec![(Some(3), Some(0)), (Some(1), Some(2))]),
        (
            5,
            vec![
                (None, Some(0)),
                (Some(1), None),
                (None, Some(2)),
                (Some(3), Some(4)),
            ],
        ),
        (
            6,
            vec![
                (None, Some(0)),
                (Some(1), None),
                (Some(5), Some(2)),
                (Some(3), Some(4)),
            ],
        ),
        (
            7,
            vec![
                (None, Some(0)),
                (Some(1), Some(6)),
                (Some(5), Some(2)),
                (Some(3), Some(4)),
            ],
        ),
        (
            8,
            vec![
                (Some(7), Some(0)),
                (Some(1), Some(6)),
                (Some(5), Some(2)),
                (Some(3), Some(4)),
            ],
        ),
    ];

    for (count, left_pairs) in expected_left {
        let actual_left = booklet_sheet_pairs(count, BookletBinding::Left).expect("left pairs");
        assert_eq!(actual_left, left_pairs, "left mismatch for count={count}");

        let mirrored_right: Vec<(Option<usize>, Option<usize>)> =
            left_pairs.iter().map(|&(l, r)| (r, l)).collect();
        let actual_right = booklet_sheet_pairs(count, BookletBinding::Right).expect("right pairs");
        assert_eq!(
            actual_right, mirrored_right,
            "right mismatch for count={count}"
        );
    }

    assert_eq!(
        booklet_sheet_pairs(MAX_PRINT_PAGES, BookletBinding::Left)
            .expect("exact max pages divisible by 4")
            .len(),
        MAX_PRINT_PAGES / 2
    );
    assert!(matches!(
        booklet_sheet_pairs(MAX_PRINT_PAGES + 1, BookletBinding::Left),
        Err(PrintError::TooManyPages(p)) if p == MAX_PRINT_PAGES + 4
    ));
    assert!(matches!(
        booklet_sheet_pairs(usize::MAX, BookletBinding::Right),
        Err(PrintError::TooManyPages(_))
    ));

    assert_booklet_display_lists();
}

fn assert_booklet_display_lists() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let pages: Vec<PageDisplayList> = (0..5)
        .map(|i| make_numbered_page(i, 612.0, 792.0, &fonts, false))
        .collect();
    let plan: Vec<usize> = (0..5).collect();
    let imposed_marks = impose_display_lists(
        &pages,
        &plan,
        ImpositionMode::Booklet {
            binding: BookletBinding::Left,
            draw_fold_marks: true,
        },
        None,
    )
    .expect("booklet with fold marks");
    assert_eq!(imposed_marks.len(), 4);
    for (idx, sheet) in imposed_marks.iter().enumerate() {
        assert_eq!(sheet.page_index, idx);
        assert_eq!(sheet.width_pt, 1224.0);
        assert_eq!(sheet.height_pt, 792.0);
        verify_balanced_stack(&sheet.commands);
        assert!(
            sheet.commands.iter().any(|c| matches!(
                c,
                DisplayCommand::StrokePathStyled {
                    dash: StrokeDash::Dashed,
                    ..
                }
            )),
            "expected dashed center fold line on booklet sheet {idx}"
        );
    }
    let slots_sheet_0 = extract_slot_transforms(&imposed_marks[0]);
    assert_eq!(slots_sheet_0.len(), 1);
    assert_eq!(
        slots_sheet_0[0].0,
        kurbo::Rect::new(612.0, 0.0, 1224.0, 792.0)
    );
    let expected_left_tints = [vec![0], vec![37], vec![74], vec![111, 148]];
    for (sheet_idx, expected_tints) in expected_left_tints.iter().enumerate() {
        assert_eq!(
            extract_slot_tints(&imposed_marks[sheet_idx]),
            *expected_tints
        );
    }
    let slots_sheet_3 = extract_slot_transforms(&imposed_marks[3]);
    assert_eq!(slots_sheet_3.len(), 2);
    assert_eq!(slots_sheet_3[0].0, kurbo::Rect::new(0.0, 0.0, 612.0, 792.0));
    assert_eq!(
        slots_sheet_3[1].0,
        kurbo::Rect::new(612.0, 0.0, 1224.0, 792.0)
    );

    let imposed_right_no_marks = impose_display_lists(
        &pages,
        &plan,
        ImpositionMode::Booklet {
            binding: BookletBinding::Right,
            draw_fold_marks: false,
        },
        None,
    )
    .expect("booklet right without marks");
    let slots_right_0 = extract_slot_transforms(&imposed_right_no_marks[0]);
    assert_eq!(slots_right_0.len(), 1);
    assert_eq!(slots_right_0[0].0, kurbo::Rect::new(0.0, 0.0, 612.0, 792.0));
    let expected_right_tints = [vec![0], vec![37], vec![74], vec![148, 111]];
    for (sheet_idx, expected_tints) in expected_right_tints.iter().enumerate() {
        assert_eq!(
            extract_slot_tints(&imposed_right_no_marks[sheet_idx]),
            *expected_tints
        );
    }
    assert!(!imposed_right_no_marks[0].commands.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled {
            dash: StrokeDash::Dashed,
            ..
        }
    )));
}

fn assert_nup_grid_variant(
    pages: &[PageDisplayList],
    plan: &[usize],
    count: NUpCount,
    order: NUpOrder,
    src_dims: (f64, f64),
) {
    let k = count as usize;
    let expected_sheets = plan.len().div_ceil(k);
    let imposed = impose_display_lists(
        pages,
        plan,
        ImpositionMode::NUp {
            pages_per_sheet: count,
            order,
            draw_borders: true,
        },
        None,
    )
    .expect("nup imposition");

    assert_eq!(imposed.len(), expected_sheets);
    let mut total_slots = 0usize;

    for (sheet_idx, sheet) in imposed.iter().enumerate() {
        assert_eq!(sheet.page_index, sheet_idx);
        assert!(sheet.width_pt > 0.0 && sheet.width_pt <= MAX_SHEET_DIMENSION_PT);
        assert!(sheet.height_pt > 0.0 && sheet.height_pt <= MAX_SHEET_DIMENSION_PT);
        verify_balanced_stack(&sheet.commands);

        let slots = extract_slot_transforms(sheet);
        let expected_on_sheet = if sheet_idx + 1 < expected_sheets {
            k
        } else {
            let rem = plan.len() % k;
            if rem == 0 { k } else { rem }
        };
        assert_eq!(slots.len(), expected_on_sheet);
        total_slots += slots.len();

        let border_count = sheet
            .commands
            .iter()
            .filter(|c| {
                matches!(
                    **c,
                    DisplayCommand::StrokeRect { width_pt, .. }
                        if (width_pt - 0.5).abs() < 1e-6
                )
            })
            .count();
        assert_eq!(border_count, expected_on_sheet);

        for (clip_rect, affine) in &slots {
            assert_slot_aspect_fit(sheet, *clip_rect, *affine, src_dims);
        }
    }
    assert_eq!(total_slots, plan.len());
}

fn assert_slot_aspect_fit(
    sheet: &PageDisplayList,
    clip_rect: kurbo::Rect,
    affine: kurbo::Affine,
    (src_w, src_h): (f64, f64),
) {
    assert!(clip_rect.x0 >= 0.0 && clip_rect.x1 <= sheet.width_pt);
    assert!(clip_rect.y0 >= 0.0 && clip_rect.y1 <= sheet.height_pt);
    assert!(clip_rect.width() > 0.0 && clip_rect.height() > 0.0);

    let [a, b, c, d, tx, ty] = affine.as_coeffs();
    assert_eq!(b, 0.0);
    assert_eq!(c, 0.0);
    assert!(a > 0.0 && a.is_finite());
    assert!(
        (a - d).abs() < 1e-12,
        "aspect ratio must be preserved: a={a}, d={d}"
    );
    let fitted_w = src_w * a;
    let fitted_h = src_h * d;
    assert!(tx >= clip_rect.x0 - 1e-9);
    assert!(ty >= clip_rect.y0 - 1e-9);
    assert!(tx + fitted_w <= clip_rect.x1 + 1e-9);
    assert!(ty + fitted_h <= clip_rect.y1 + 1e-9);

    let left_margin = tx - clip_rect.x0;
    let right_margin = clip_rect.x1 - (tx + fitted_w);
    let top_margin = ty - clip_rect.y0;
    let bottom_margin = clip_rect.y1 - (ty + fitted_h);
    assert!(
        (left_margin - right_margin).abs() < 1e-9,
        "slot content must be horizontally centered: left={left_margin}, right={right_margin}"
    );
    assert!(
        (top_margin - bottom_margin).abs() < 1e-9,
        "slot content must be vertically centered: top={top_margin}, bottom={bottom_margin}"
    );
}

fn assert_nup_orders(pages: &[PageDisplayList]) {
    let four_plan = vec![0, 1, 2, 3];
    let ltr = impose_display_lists(
        pages,
        &four_plan,
        ImpositionMode::NUp {
            pages_per_sheet: NUpCount::Four,
            order: NUpOrder::LeftToRightTopToBottom,
            draw_borders: false,
        },
        None,
    )
    .unwrap();
    assert_eq!(
        ltr[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
            .count(),
        0
    );
    let ltr_slots = extract_slot_transforms(&ltr[0]);
    assert!(ltr_slots[0].0.x0 < ltr_slots[1].0.x0);
    assert_eq!(ltr_slots[0].0.y0, ltr_slots[1].0.y0);
    assert!(ltr_slots[0].0.y0 < ltr_slots[2].0.y0);
    assert_eq!(extract_slot_tints(&ltr[0]), vec![0, 37, 74, 111]);

    let ttb = impose_display_lists(
        pages,
        &four_plan,
        ImpositionMode::NUp {
            pages_per_sheet: NUpCount::Four,
            order: NUpOrder::TopToBottomLeftToRight,
            draw_borders: false,
        },
        None,
    )
    .unwrap();
    let ttb_slots = extract_slot_transforms(&ttb[0]);
    assert_eq!(ttb_slots[0].0.x0, ttb_slots[1].0.x0);
    assert!(ttb_slots[0].0.y0 < ttb_slots[1].0.y0);
    assert!(ttb_slots[0].0.x0 < ttb_slots[2].0.x0);
    assert_eq!(extract_slot_tints(&ttb[0]), vec![0, 37, 74, 111]);

    let rtl = impose_display_lists(
        pages,
        &four_plan,
        ImpositionMode::NUp {
            pages_per_sheet: NUpCount::Four,
            order: NUpOrder::RightToLeftTopToBottom,
            draw_borders: false,
        },
        None,
    )
    .unwrap();
    let rtl_slots = extract_slot_transforms(&rtl[0]);
    assert!(rtl_slots[0].0.x0 > rtl_slots[1].0.x0);
    assert_eq!(rtl_slots[0].0.y0, rtl_slots[1].0.y0);
    assert_eq!(extract_slot_tints(&rtl[0]), vec![0, 37, 74, 111]);
}

fn assert_rejects_invalid_imposition_inputs(pages: &[PageDisplayList]) {
    for bad_sheet in [
        SheetSize {
            width_pt: 0.0,
            height_pt: 792.0,
        },
        SheetSize {
            width_pt: -10.0,
            height_pt: 792.0,
        },
        SheetSize {
            width_pt: 612.0,
            height_pt: 0.0,
        },
        SheetSize {
            width_pt: f64::NAN,
            height_pt: 792.0,
        },
        SheetSize {
            width_pt: 612.0,
            height_pt: f64::INFINITY,
        },
        SheetSize {
            width_pt: f64::NEG_INFINITY,
            height_pt: 792.0,
        },
        SheetSize {
            width_pt: MAX_SHEET_DIMENSION_PT + 1.0,
            height_pt: 792.0,
        },
        SheetSize {
            width_pt: 612.0,
            height_pt: MAX_SHEET_DIMENSION_PT + 1.0,
        },
    ] {
        assert!(
            SheetSize::new(bad_sheet.width_pt, bad_sheet.height_pt).is_err(),
            "expected SheetSize::new to reject {bad_sheet:?}"
        );
        assert!(
            impose_display_lists(
                &pages[..2],
                &[0, 1],
                ImpositionMode::Single,
                Some(bad_sheet),
            )
            .is_err(),
            "expected impose_display_lists to reject {bad_sheet:?}"
        );
    }

    let mut invalid_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    invalid_page.width_pt = 0.0;
    assert!(impose_display_lists(&[invalid_page], &[0], ImpositionMode::Single, None).is_err());

    let mut nan_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    nan_page.height_pt = f64::NAN;
    assert!(
        impose_display_lists(
            &[nan_page],
            &[0],
            ImpositionMode::NUp {
                pages_per_sheet: NUpCount::Two,
                order: NUpOrder::default(),
                draw_borders: false,
            },
            None,
        )
        .is_err()
    );

    assert!(impose_display_lists(&[], &[0], ImpositionMode::Single, None).is_err());
    assert!(impose_display_lists(&pages[..1], &[], ImpositionMode::Single, None).is_err());
    assert!(impose_display_lists(&pages[..1], &[1], ImpositionMode::Single, None).is_err());

    let single_over_plan: Vec<usize> = vec![0; MAX_PRINT_PAGES + 1];
    assert!(matches!(
        impose_display_lists(
            &pages[..1],
            &single_over_plan,
            ImpositionMode::Single,
            None,
        ),
        Err(PrintError::TooManyPages(n)) if n == MAX_PRINT_PAGES + 1
    ));
}

fn assert_unbalanced_slot_isolation(fonts: &FontRegistry) {
    let mut unbalanced_a = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    unbalanced_a.push(DisplayCommand::PushClip(kurbo::Rect::new(
        10.0, 10.0, 200.0, 200.0,
    )));
    unbalanced_a.push(DisplayCommand::PushTransform(kurbo::Affine::scale(2.0)));
    unbalanced_a.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(20.0, 20.0, 80.0, 80.0),
        color: Rgba8::rgb(200, 30, 30),
    });

    let mut unbalanced_b = PageDisplayList::new(1, 612.0, 792.0).unwrap();
    unbalanced_b.push(DisplayCommand::PopTransform);
    unbalanced_b.push(DisplayCommand::PopClip);
    unbalanced_b.push(DisplayCommand::PopOpacity);
    unbalanced_b.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(30.0, 30.0, 90.0, 90.0),
        color: Rgba8::rgb(30, 160, 40),
    });

    let isolated = impose_display_lists(
        &[unbalanced_a, unbalanced_b],
        &[0, 1],
        ImpositionMode::NUp {
            pages_per_sheet: NUpCount::Two,
            order: NUpOrder::LeftToRightTopToBottom,
            draw_borders: true,
        },
        None,
    )
    .expect("unbalanced slots stay isolated");
    verify_balanced_stack(&isolated[0].commands);
    let isolated_pdf =
        render_display_lists_to_pdf_with_fonts(&isolated, fonts).expect("render isolated pdf");
    assert_valid_pdf_with_page_count(&isolated_pdf, 1);
}

#[test]
fn nup_imposition_composes_2_4_6_9_16_sheets_with_aspect_fit_and_clip() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let src_w = 612.0;
    let src_h = 792.0;
    let pages: Vec<PageDisplayList> = (0..17)
        .map(|i| make_numbered_page(i, src_w, src_h, &fonts, false))
        .collect();
    let plan: Vec<usize> = (0..17).collect();

    for count in [
        NUpCount::Two,
        NUpCount::Four,
        NUpCount::Six,
        NUpCount::Nine,
        NUpCount::Sixteen,
    ] {
        for order in [
            NUpOrder::LeftToRightTopToBottom,
            NUpOrder::TopToBottomLeftToRight,
            NUpOrder::RightToLeftTopToBottom,
        ] {
            assert_nup_grid_variant(&pages, &plan, count, order, (src_w, src_h));
        }
    }

    assert_nup_orders(&pages);
    assert_rejects_invalid_imposition_inputs(&pages);

    let a4_single = impose_display_lists(
        &pages[..1],
        &[0],
        ImpositionMode::Single,
        Some(SheetSize::A4),
    )
    .expect("single page scaled to A4");
    assert_eq!(a4_single[0].width_pt, SheetSize::A4.width_pt);
    assert_eq!(a4_single[0].height_pt, SheetSize::A4.height_pt);
    verify_balanced_stack(&a4_single[0].commands);
    assert_eq!(extract_slot_transforms(&a4_single[0]).len(), 1);

    assert_unbalanced_slot_isolation(&fonts);
}

/// Note: `rocx-print::build_print_pdf` renders raw `PageDisplayList` glyphs via outlines
/// (per Ruling R10); CID font subsetting is verified in `crates/rocx-io/tests/pdf_export.rs`.
#[test]
fn build_print_pdf_combines_range_parity_copies_imposition_and_subsetting() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let pages: Vec<PageDisplayList> = (0..6)
        .map(|i| make_numbered_page(i, 612.0, 792.0, &fonts, i == 0))
        .collect();

    let cfg = PrintPipelineConfig {
        job: PrintJobConfig {
            range_spec: Some("1-4".to_owned()),
            parity: PrintParity::All,
            copies: 2,
            collate: true,
        },
        imposition: ImpositionMode::NUp {
            pages_per_sheet: NUpCount::Two,
            order: NUpOrder::LeftToRightTopToBottom,
            draw_borders: true,
        },
        sheet_size: Some(SheetSize::LETTER_LANDSCAPE),
        ..PrintPipelineConfig::default()
    };
    let pdf_a = build_print_pdf(&pages, &fonts, &cfg).expect("build print pdf");
    let pdf_b = build_print_pdf(&pages, &fonts, &cfg).expect("deterministic build print pdf");
    assert_eq!(pdf_a, pdf_b, "build_print_pdf must be deterministic");
    assert_valid_pdf_with_page_count(&pdf_a, 4);

    assert_odd_copy_isolation_and_booklet_pipeline(&pages, &fonts);
    assert_build_print_pdf_bounds(&pages, &fonts);
}

fn assert_odd_copy_isolation_and_booklet_pipeline(pages: &[PageDisplayList], fonts: &FontRegistry) {
    let odd_collated_cfg = PrintPipelineConfig {
        job: PrintJobConfig {
            range_spec: Some("1-3".to_owned()),
            parity: PrintParity::All,
            copies: 2,
            collate: true,
        },
        imposition: ImpositionMode::NUp {
            pages_per_sheet: NUpCount::Two,
            order: NUpOrder::LeftToRightTopToBottom,
            draw_borders: false,
        },
        sheet_size: None,
        ..PrintPipelineConfig::default()
    };
    let odd_uncollated_cfg = PrintPipelineConfig {
        job: PrintJobConfig {
            collate: false,
            ..odd_collated_cfg.job.clone()
        },
        ..odd_collated_cfg.clone()
    };
    let odd_collated_pdf = build_print_pdf(pages, fonts, &odd_collated_cfg).expect("collated");
    let odd_uncollated_pdf =
        build_print_pdf(pages, fonts, &odd_uncollated_cfg).expect("uncollated");
    assert_valid_pdf_with_page_count(&odd_collated_pdf, 4);
    assert_valid_pdf_with_page_count(&odd_uncollated_pdf, 4);
    assert_ne!(
        odd_collated_pdf, odd_uncollated_pdf,
        "collate=true vs collate=false must order imposed sheets differently"
    );

    let booklet_left_cfg = PrintPipelineConfig {
        job: PrintJobConfig {
            range_spec: Some("1-6".to_owned()),
            parity: PrintParity::OddOnly,
            copies: 1,
            collate: true,
        },
        imposition: ImpositionMode::Booklet {
            binding: BookletBinding::Left,
            draw_fold_marks: true,
        },
        sheet_size: None,
        ..PrintPipelineConfig::default()
    };
    let booklet_right_cfg = PrintPipelineConfig {
        imposition: ImpositionMode::Booklet {
            binding: BookletBinding::Right,
            draw_fold_marks: true,
        },
        ..booklet_left_cfg.clone()
    };
    let booklet_left_pdf =
        build_print_pdf(pages, fonts, &booklet_left_cfg).expect("booklet left pdf");
    let booklet_right_pdf =
        build_print_pdf(pages, fonts, &booklet_right_cfg).expect("booklet right pdf");
    assert_valid_pdf_with_page_count(&booklet_left_pdf, 2);
    assert_valid_pdf_with_page_count(&booklet_right_pdf, 2);
    assert_ne!(booklet_left_pdf, booklet_right_pdf);

    let default_pdf =
        build_print_pdf(pages, fonts, &PrintPipelineConfig::default()).expect("default pdf");
    let direct_pdf = render_display_lists_to_pdf_with_fonts(pages, fonts).expect("direct pdf");
    assert_eq!(default_pdf, direct_pdf);
}

fn assert_build_print_pdf_bounds(pages: &[PageDisplayList], fonts: &FontRegistry) {
    let single_bomb = PrintPipelineConfig {
        job: PrintJobConfig {
            range_spec: None,
            parity: PrintParity::All,
            copies: 900,
            collate: true,
        },
        imposition: ImpositionMode::Single,
        sheet_size: None,
        ..PrintPipelineConfig::default()
    };
    assert!(matches!(
        build_print_pdf(pages, fonts, &single_bomb),
        Err(PrintError::TooManyPages(5400))
    ));

    let many_pages: Vec<PageDisplayList> = (0..2000)
        .map(|i| PageDisplayList::new(i, 612.0, 792.0).unwrap())
        .collect();
    let nup_bomb = PrintPipelineConfig {
        job: PrintJobConfig {
            range_spec: None,
            parity: PrintParity::All,
            copies: 6,
            collate: true,
        },
        imposition: ImpositionMode::NUp {
            pages_per_sheet: NUpCount::Two,
            order: NUpOrder::default(),
            draw_borders: false,
        },
        sheet_size: None,
        ..PrintPipelineConfig::default()
    };
    assert!(matches!(
        build_print_pdf(&many_pages, fonts, &nup_bomb),
        Err(PrintError::TooManyPages(6000))
    ));

    let booklet_bomb = PrintPipelineConfig {
        job: PrintJobConfig {
            range_spec: None,
            parity: PrintParity::All,
            copies: 6,
            collate: true,
        },
        imposition: ImpositionMode::Booklet {
            binding: BookletBinding::Left,
            draw_fold_marks: false,
        },
        sheet_size: None,
        ..PrintPipelineConfig::default()
    };
    assert!(matches!(
        build_print_pdf(&many_pages, fonts, &booklet_bomb),
        Err(PrintError::TooManyPages(6000))
    ));

    let zero_copies = PrintPipelineConfig {
        job: PrintJobConfig {
            copies: 0,
            ..PrintJobConfig::default()
        },
        ..PrintPipelineConfig::default()
    };
    assert!(matches!(
        build_print_pdf(pages, fonts, &zero_copies),
        Err(PrintError::InvalidRange(_))
    ));

    let too_many_copies = PrintPipelineConfig {
        job: PrintJobConfig {
            copies: rocx_print::MAX_COPIES + 1,
            ..PrintJobConfig::default()
        },
        ..PrintPipelineConfig::default()
    };
    assert!(matches!(
        build_print_pdf(pages, fonts, &too_many_copies),
        Err(PrintError::TooManyCopies(_))
    ));

    assert!(matches!(
        build_print_pdf(&[], fonts, &PrintPipelineConfig::default()),
        Err(PrintError::InvalidRange(_))
    ));

    let empty_parity = PrintPipelineConfig {
        job: PrintJobConfig {
            parity: PrintParity::EvenOnly,
            ..PrintJobConfig::default()
        },
        ..PrintPipelineConfig::default()
    };
    assert!(matches!(
        build_print_pdf(&pages[..1], fonts, &empty_parity),
        Err(PrintError::InvalidRange(_))
    ));

    let bad_sheet_cfg = PrintPipelineConfig {
        sheet_size: Some(SheetSize {
            width_pt: f64::NAN,
            height_pt: 792.0,
        }),
        ..PrintPipelineConfig::default()
    };
    assert!(matches!(
        build_print_pdf(pages, fonts, &bad_sheet_cfg),
        Err(PrintError::InvalidImposition(_))
    ));

    let mut bad_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    bad_page.width_pt = -5.0;
    assert!(matches!(
        build_print_pdf(&[bad_page], fonts, &PrintPipelineConfig::default()),
        Err(PrintError::InvalidImposition(_))
    ));
}

#[test]
fn impose_display_lists_rejects_excessive_nup_slot_fanout() {
    let blank = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    let fanout_plan = vec![0usize; 16 * MAX_PRINT_PAGES];
    assert!(fanout_plan.len() > MAX_IMPOSED_SLOTS);
    assert!(matches!(
        impose_display_lists(
            std::slice::from_ref(&blank),
            &fanout_plan,
            ImpositionMode::NUp {
                pages_per_sheet: NUpCount::Sixteen,
                order: NUpOrder::default(),
                draw_borders: false,
            },
            None,
        ),
        Err(PrintError::InvalidImposition(_))
    ));

    // Oversized Single plan returns TooManyPages before scanning the plan vector.
    let huge_single_plan = vec![0usize; 1_000_000];
    assert!(matches!(
        impose_display_lists(&[blank], &huge_single_plan, ImpositionMode::Single, None),
        Err(PrintError::TooManyPages(1_000_000))
    ));
}

#[test]
fn impose_display_lists_rejects_dense_source_page_command_and_glyph_amplification() {
    // 1) Dense vector commands replicated across multiple slots exceed MAX_PRINT_COMMANDS.
    let mut dense_rects = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    for _ in 0..50_000 {
        dense_rects.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(10.0, 10.0, 20.0, 20.0),
            color: Rgba8::BLACK,
        });
    }
    let slots_needed = (MAX_PRINT_COMMANDS / 50_000) + 1;
    let dense_plan = vec![0usize; slots_needed];
    assert!(matches!(
        impose_display_lists(
            &[dense_rects],
            &dense_plan,
            ImpositionMode::NUp {
                pages_per_sheet: NUpCount::Sixteen,
                order: NUpOrder::default(),
                draw_borders: false,
            },
            None,
        ),
        Err(PrintError::InvalidImposition(_))
    ));

    // 2) Single command holding 200k glyphs replicated across slots exceeds MAX_PRINT_PRIMITIVES.
    let mut dense_glyphs = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    let glyphs = vec![
        PositionedGlyph {
            glyph_id: 1,
            x: 10.0,
            y: 20.0,
        };
        200_000
    ];
    dense_glyphs.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs,
    });
    let glyph_slots = (MAX_PRINT_PRIMITIVES / 200_000) + 1;
    let glyph_plan = vec![0usize; glyph_slots];
    assert!(matches!(
        impose_display_lists(&[dense_glyphs], &glyph_plan, ImpositionMode::Single, None,),
        Err(PrintError::InvalidImposition(_))
    ));
}

#[test]
fn build_print_pdf_rejects_post_copy_slot_and_command_amplification() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);

    // 1) 80 pages * NUp(16) (5 sheets/copy) * 300 copies = 1,500 sheets <= MAX_PRINT_PAGES,
    //    but 24,000 slots > MAX_IMPOSED_SLOTS => rejected before expand_imposed_copies.
    let eighty_pages: Vec<PageDisplayList> = (0..80)
        .map(|i| PageDisplayList::new(i, 612.0, 792.0).unwrap())
        .collect();
    let slot_bomb_cfg = PrintPipelineConfig {
        job: PrintJobConfig {
            range_spec: Some("1-80".to_owned()),
            parity: PrintParity::All,
            copies: 300,
            collate: true,
        },
        imposition: ImpositionMode::NUp {
            pages_per_sheet: NUpCount::Sixteen,
            order: NUpOrder::default(),
            draw_borders: false,
        },
        sheet_size: None,
        ..PrintPipelineConfig::default()
    };
    assert!(matches!(
        build_print_pdf(&eighty_pages, &fonts, &slot_bomb_cfg),
        Err(PrintError::InvalidImposition(_))
    ));

    // 2) 16 dense pages * NUp(16) (1 sheet/copy) * 200 copies = 200 sheets <= MAX_PRINT_PAGES
    //    and 3,200 slots <= MAX_IMPOSED_SLOTS, but > MAX_PRINT_COMMANDS.
    let mut dense_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    for _ in 0..500 {
        dense_page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(10.0, 10.0, 20.0, 20.0),
            color: Rgba8::BLACK,
        });
    }
    let sixteen_dense: Vec<PageDisplayList> = (0..16)
        .map(|idx| {
            let mut p = dense_page.clone();
            p.page_index = idx;
            p
        })
        .collect();
    let cmd_bomb_cfg = PrintPipelineConfig {
        job: PrintJobConfig {
            range_spec: Some("1-16".to_owned()),
            parity: PrintParity::All,
            copies: 200,
            collate: false,
        },
        imposition: ImpositionMode::NUp {
            pages_per_sheet: NUpCount::Sixteen,
            order: NUpOrder::default(),
            draw_borders: false,
        },
        sheet_size: None,
        ..PrintPipelineConfig::default()
    };
    assert!(matches!(
        build_print_pdf(&sixteen_dense, &fonts, &cmd_bomb_cfg),
        Err(PrintError::InvalidImposition(_))
    ));
}

#[test]
fn single_imposition_and_print_pdf_reject_unbalanced_and_overdeep_command_bypass() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);

    // 1) Unmatched PopClip commands exceeding MAX_SHEET_COMMANDS must be rejected in Single mode
    //    for both sheet_size: None and matching SheetSize::LETTER.
    let mut many_unmatched_pops = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    many_unmatched_pops
        .commands
        .resize(MAX_SHEET_COMMANDS + 1, DisplayCommand::PopClip);
    for sheet_size in [None, Some(SheetSize::LETTER)] {
        assert!(matches!(
            impose_display_lists(
                std::slice::from_ref(&many_unmatched_pops),
                &[0],
                ImpositionMode::Single,
                sheet_size,
            ),
            Err(PrintError::InvalidImposition(_))
        ));
    }

    // 2) Over-deep PushClip commands exceeding MAX_SHEET_COMMANDS must also be rejected in Single.
    let mut many_pushes = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    many_pushes.commands.resize(
        MAX_SHEET_COMMANDS + 1,
        DisplayCommand::PushClip(kurbo::Rect::new(0.0, 0.0, 100.0, 100.0)),
    );
    for sheet_size in [None, Some(SheetSize::LETTER)] {
        assert!(matches!(
            impose_display_lists(
                std::slice::from_ref(&many_pushes),
                &[0],
                ImpositionMode::Single,
                sheet_size,
            ),
            Err(PrintError::InvalidImposition(_))
        ));
    }

    // 3) Replicating unbalanced/over-deep pages under MAX_SHEET_COMMANDS across copies in
    //    build_print_pdf (Single) must reject > MAX_PRINT_COMMANDS rather than cloning verbatim.
    let mut copy_pops = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    copy_pops.commands.resize(150_000, DisplayCommand::PopClip);
    let mut copy_pushes = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    copy_pushes.commands.resize(
        150_000,
        DisplayCommand::PushClip(kurbo::Rect::new(0.0, 0.0, 100.0, 100.0)),
    );
    let copy_cfg = PrintPipelineConfig {
        job: PrintJobConfig {
            copies: 10,
            ..PrintJobConfig::default()
        },
        imposition: ImpositionMode::Single,
        sheet_size: None,
        ..PrintPipelineConfig::default()
    };
    for page in [copy_pops, copy_pushes] {
        assert!(matches!(
            build_print_pdf(std::slice::from_ref(&page), &fonts, &copy_cfg),
            Err(PrintError::InvalidImposition(_))
        ));
    }
}
