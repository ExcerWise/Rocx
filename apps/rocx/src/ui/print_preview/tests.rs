use rocx_contracts::{DocumentViewMode, PageSpreadMode, PrintPreviewGrid};
use rocx_paint_ir::Rgba8;

use super::{
    PrintPreviewWorkspaceState, preview_viewport_config, print_preview_paint_options,
    step_preview_page,
};

#[test]
fn print_preview_paint_options_strip_non_printing_marks_squiggles_and_selection() {
    let paper = Rgba8::rgb(252, 248, 240);
    let opts = print_preview_paint_options(paper);
    assert!(!opts.show_formatting_marks);
    assert!(!opts.dark_canvas);
    assert_eq!(
        opts.visual_aids,
        rocx_paint_ir::VisualAidPaintConfig::default()
    );
    assert!(!opts.include_proofing_squiggles);
    assert!(opts.include_selection_highlights.is_empty());
    assert!(opts.active_comment_id.is_none());
    assert_eq!(opts.paper_color, paper);
}

#[test]
fn print_preview_navigation_and_grid_configs_handle_1_2_4_6_and_book_modes() {
    assert_eq!(step_preview_page(0, -1, 5), 0);
    assert_eq!(step_preview_page(0, 1, 5), 1);
    assert_eq!(step_preview_page(2, 2, 5), 4);
    assert_eq!(step_preview_page(4, 10, 5), 4);
    assert_eq!(step_preview_page(3, -2, 5), 1);
    assert_eq!(step_preview_page(10, 0, 5), 4);
    assert_eq!(step_preview_page(3, 1, 0), 0);

    let single = preview_viewport_config(PrintPreviewGrid::Single, false);
    assert_eq!(single.spread_mode, PageSpreadMode::SinglePage);
    assert!(!single.hide_whitespace);
    assert!(!single.is_rtl);

    let two = preview_viewport_config(PrintPreviewGrid::TwoUp, false);
    assert_eq!(two.spread_mode, PageSpreadMode::MultiPage);
    assert_eq!(two.forced_columns, Some(2));
    assert!(!two.hide_whitespace);

    let four = preview_viewport_config(PrintPreviewGrid::FourUp, true);
    assert_eq!(four.spread_mode, PageSpreadMode::MultiPage);
    assert_eq!(four.forced_columns, Some(2));
    assert!(four.is_rtl);

    let six = preview_viewport_config(PrintPreviewGrid::SixUp, false);
    assert_eq!(six.spread_mode, PageSpreadMode::MultiPage);
    assert_eq!(six.forced_columns, Some(3));

    let book = preview_viewport_config(PrintPreviewGrid::BookSpread, true);
    assert_eq!(book.spread_mode, PageSpreadMode::BookView);
    assert!(book.is_rtl);

    let state = PrintPreviewWorkspaceState {
        current_page_index: 2,
        grid: PrintPreviewGrid::FourUp,
        zoom: 0.75,
        previous_view_mode: DocumentViewMode::WebLayout,
    };
    assert_eq!(state.close_target_view_mode(), DocumentViewMode::WebLayout);

    let fallback = PrintPreviewWorkspaceState {
        previous_view_mode: DocumentViewMode::PrintPreview,
        ..PrintPreviewWorkspaceState::default()
    };
    assert_eq!(
        fallback.close_target_view_mode(),
        DocumentViewMode::PrintLayout
    );
}
