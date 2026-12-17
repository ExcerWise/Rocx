use rocx_paint_ir::{DisplayCommand, PageDisplayList, Rgba8, kurbo};

use super::{
    BookletBinding, ImpositionMode, NUpCount, NUpOrder, SheetSize, command_primitive_weight,
    compute_imposition_budget, impose_display_lists,
};

fn actual_totals(sheets: &[PageDisplayList]) -> (usize, usize) {
    let cmds = sheets.iter().map(|s| s.commands.len()).sum();
    let prims = sheets
        .iter()
        .flat_map(|s| s.commands.iter())
        .map(command_primitive_weight)
        .sum();
    (cmds, prims)
}

#[test]
fn budget_predictions_match_actual_emitted_commands_and_primitives_exactly() {
    let mut unbalanced = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    unbalanced.push(DisplayCommand::PopClip);
    unbalanced.push(DisplayCommand::PushClip(kurbo::Rect::new(
        0.0, 0.0, 100.0, 100.0,
    )));
    unbalanced.push(DisplayCommand::PushTransform(kurbo::Affine::IDENTITY));
    unbalanced.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(10.0, 10.0, 50.0, 50.0),
        color: Rgba8::BLACK,
    });

    let mut clean = PageDisplayList::new(1, 612.0, 792.0).unwrap();
    clean.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, 612.0, 792.0),
        color: Rgba8::WHITE,
    });

    let pages = [unbalanced, clean];
    let plan = [0, 1];
    let modes = [
        (ImpositionMode::Single, None),
        (ImpositionMode::Single, Some(SheetSize::LETTER)),
        (ImpositionMode::Single, Some(SheetSize::A4)),
        (
            ImpositionMode::NUp {
                pages_per_sheet: NUpCount::Two,
                order: NUpOrder::LeftToRightTopToBottom,
                draw_borders: true,
            },
            None,
        ),
        (
            ImpositionMode::Booklet {
                binding: BookletBinding::Left,
                draw_fold_marks: true,
            },
            None,
        ),
        (
            ImpositionMode::Booklet {
                binding: BookletBinding::Right,
                draw_fold_marks: false,
            },
            None,
        ),
    ];

    for (mode, sheet_size) in modes {
        let budget = compute_imposition_budget(&pages, &plan, mode, sheet_size).unwrap();
        let imposed = impose_display_lists(&pages, &plan, mode, sheet_size).unwrap();
        let (actual_cmds, actual_prims) = actual_totals(&imposed);
        assert_eq!(budget.sheets, imposed.len());
        assert_eq!(budget.commands, actual_cmds, "mode={mode:?}");
        assert_eq!(budget.primitives, actual_prims, "mode={mode:?}");
    }
}

#[test]
fn imposition_covers_all_nup_grids_orders_booklet_padding_and_invalid_inputs() {
    assert!(SheetSize::new(0.0, 792.0).is_err());
    assert!(SheetSize::new(f64::NAN, 792.0).is_err());
    assert!(SheetSize::new(100_000.0, 792.0).is_err());
    assert!(SheetSize::new(500.0, 700.0).is_ok());

    let pages: Vec<PageDisplayList> = (0..5)
        .map(|i| PageDisplayList::new(i, 612.0, 792.0).expect("page"))
        .collect();
    assert!(impose_display_lists(&pages, &[], ImpositionMode::Single, None).is_err());
    assert!(impose_display_lists(&pages, &[9], ImpositionMode::Single, None).is_err());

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
            let sheets = impose_display_lists(
                &pages,
                &[0, 1, 2, 3, 4],
                ImpositionMode::NUp {
                    pages_per_sheet: count,
                    order,
                    draw_borders: true,
                },
                Some(SheetSize::A4_LANDSCAPE),
            )
            .expect("n-up sheets");
            assert!(!sheets.is_empty());
        }
    }

    assert!(
        super::booklet_sheet_pairs(0, BookletBinding::Left)
            .expect("0-page booklet")
            .is_empty()
    );
    let odd_pairs = super::booklet_sheet_pairs(3, BookletBinding::Left).expect("3-page booklet");
    assert_eq!(odd_pairs.len(), 2);

    let var_cmd = DisplayCommand::DrawGlyphRunVariable(Box::new(rocx_paint_ir::VariableGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        synthesis_flags: 0,
        variations: vec![(u32::from_be_bytes(*b"wght"), 700.0)],
        glyphs: vec![
            rocx_paint_ir::PositionedGlyph {
                glyph_id: 1,
                x: 10.0,
                y: 20.0,
            };
            5
        ],
    }));
    assert_eq!(super::command_primitive_weight(&var_cmd), 5);

    let mut unbalanced = PageDisplayList::new(0, 200.0, 200.0).expect("page");
    let mut p = kurbo::BezPath::new();
    p.move_to((10.0, 10.0));
    p.line_to((80.0, 10.0));
    p.line_to((80.0, 80.0));
    p.close_path();
    unbalanced.push(DisplayCommand::PopLayer); // stray unmatched pop dropped
    unbalanced.push(DisplayCommand::PushClipPath(Box::new(
        rocx_paint_ir::ClipPathCommand {
            path: p.clone(),
            fill_rule: rocx_paint_ir::PaintFillRule::EvenOdd,
        },
    )));
    unbalanced.push(DisplayCommand::PushLayer {
        blend_mode: rocx_paint_ir::LayerBlendMode::Screen,
        opacity: 0.5,
        blur_radius_pt: 2.0,
    });
    unbalanced.push(DisplayCommand::FillPathBrush(Box::new(
        rocx_paint_ir::BrushFillPath {
            path: p,
            fill_rule: rocx_paint_ir::PaintFillRule::NonZero,
            brush: rocx_paint_ir::PaintBrush::Solid(Rgba8::BLACK),
        },
    )));
    // Leave both clip path and layer unpopped -> imposition closes PopLayer + PopClip.
    let imposed = impose_display_lists(
        &[unbalanced],
        &[0],
        ImpositionMode::NUp {
            pages_per_sheet: NUpCount::Two,
            order: NUpOrder::LeftToRightTopToBottom,
            draw_borders: false,
        },
        Some(SheetSize::LETTER_LANDSCAPE),
    )
    .expect("imposed");
    let cmds = &imposed[0].commands;
    let pop_layers = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PopLayer))
        .count();
    assert_eq!(pop_layers, 1);
}
