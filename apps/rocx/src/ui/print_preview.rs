#![forbid(unsafe_code)]

//! Dedicated Document / Print Preview workspace state, print-faithful options,
//! navigation & grid layout helpers, and contextual top toolbar (`L7`).

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use rocx_contracts::{DocumentViewMode, PageSpreadMode, PrintPreviewGrid};
use rocx_i18n::{Catalog, catalog};
use rocx_paint_ir::Rgba8;
use rocx_paint_ir::painter::PaintOptions;

use crate::feature_groups::FeatureGroup;
use crate::state::DocumentWindowState;
use crate::ui::canvas::ViewportLayoutConfig;
use crate::ui::slot_widgets::{CustomUiDispatcher, SlotDispatcher, lucide_15_icon};
use crate::ui::theme::ChromeUiTokens;

/// Transient UI state for the dedicated Print Preview workspace.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrintPreviewWorkspaceState {
    pub current_page_index: usize,
    pub grid: PrintPreviewGrid,
    pub zoom: f64,
    pub previous_view_mode: DocumentViewMode,
}

impl Default for PrintPreviewWorkspaceState {
    fn default() -> Self {
        Self {
            current_page_index: 0,
            grid: PrintPreviewGrid::Single,
            zoom: 1.0,
            previous_view_mode: DocumentViewMode::PrintLayout,
        }
    }
}

impl PrintPreviewWorkspaceState {
    /// Returns the non-preview [`DocumentViewMode`] to restore when closing Print Preview.
    #[must_use]
    pub const fn close_target_view_mode(&self) -> DocumentViewMode {
        if matches!(self.previous_view_mode, DocumentViewMode::PrintPreview) {
            DocumentViewMode::PrintLayout
        } else {
            self.previous_view_mode
        }
    }
}

/// Callback invoked when the user clicks a Print Preview sheet grid pill.
pub type PrintPreviewGridDispatcher = Rc<dyn Fn(PrintPreviewGrid, &mut Window, &mut App)>;

/// Props for rendering the dedicated Print Preview workspace toolbar.
pub struct PrintPreviewToolbarProps<'a> {
    pub state: &'a DocumentWindowState,
    pub current_page: usize,
    pub total_pages: usize,
    pub tokens: ChromeUiTokens,
    pub on_slot: SlotDispatcher,
    pub on_first_page: CustomUiDispatcher,
    pub on_prev_page: CustomUiDispatcher,
    pub on_next_page: CustomUiDispatcher,
    pub on_last_page: CustomUiDispatcher,
    pub on_select_grid: PrintPreviewGridDispatcher,
    pub on_close_preview: CustomUiDispatcher,
}

/// Steps `current` page index by `delta`, clamped cleanly to `0..total_pages`.
#[must_use]
pub const fn step_preview_page(current: usize, delta: isize, total_pages: usize) -> usize {
    if total_pages == 0 {
        return 0;
    }
    let max_idx = total_pages - 1;
    let clamped = if current > max_idx { max_idx } else { current };
    if delta < 0 {
        clamped.saturating_sub(delta.unsigned_abs())
    } else {
        let next = clamped.saturating_add(delta as usize);
        if next > max_idx { max_idx } else { next }
    }
}

/// Maps `grid` and `is_rtl` to a [`ViewportLayoutConfig`] for multi-page/book Print Preview.
#[must_use]
pub const fn preview_viewport_config(grid: PrintPreviewGrid, is_rtl: bool) -> ViewportLayoutConfig {
    match grid {
        PrintPreviewGrid::Single => ViewportLayoutConfig {
            spread_mode: PageSpreadMode::SinglePage,
            hide_whitespace: false,
            is_rtl,
            forced_columns: Some(1),
        },
        PrintPreviewGrid::TwoUp => ViewportLayoutConfig {
            spread_mode: PageSpreadMode::MultiPage,
            hide_whitespace: false,
            is_rtl,
            forced_columns: Some(2),
        },
        PrintPreviewGrid::FourUp => ViewportLayoutConfig {
            spread_mode: PageSpreadMode::MultiPage,
            hide_whitespace: false,
            is_rtl,
            forced_columns: Some(2),
        },
        PrintPreviewGrid::SixUp => ViewportLayoutConfig {
            spread_mode: PageSpreadMode::MultiPage,
            hide_whitespace: false,
            is_rtl,
            forced_columns: Some(3),
        },
        PrintPreviewGrid::BookSpread => ViewportLayoutConfig {
            spread_mode: PageSpreadMode::BookView,
            hide_whitespace: false,
            is_rtl,
            forced_columns: None,
        },
    }
}

/// Builds print-faithful [`PaintOptions`] with non-printing marks, squiggles, and selections stripped.
#[must_use]
pub fn print_preview_paint_options(paper_color: Rgba8) -> PaintOptions {
    PaintOptions {
        include_proofing_squiggles: false,
        include_selection_highlights: Vec::new(),
        paper_color,
        show_formatting_marks: false,
        dark_canvas: false,
        visual_aids: rocx_paint_ir::VisualAidPaintConfig::default(),
        ..PaintOptions::default()
    }
}

fn preview_divider(tokens: ChromeUiTokens) -> AnyElement {
    div()
        .w(px(1.0))
        .h(px(16.0))
        .mx_1()
        .bg(tokens.ribbon_border)
        .into_any_element()
}

fn preview_nav_cluster(
    props: &PrintPreviewToolbarProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let safe_total = props.total_pages.max(1);
    let safe_current = props.current_page.clamp(1, safe_total);
    let cur_str = safe_current.to_string();
    let tot_str = safe_total.to_string();
    let page_label = cat
        .format(
            "viewer.pageIndicator",
            &[("current", cur_str.as_str()), ("total", tot_str.as_str())],
        )
        .unwrap_or_else(|_| format!("{safe_current} / {safe_total}"));

    let on_first = Rc::clone(&props.on_first_page);
    let on_prev = Rc::clone(&props.on_prev_page);
    let on_next = Rc::clone(&props.on_next_page);
    let on_last = Rc::clone(&props.on_last_page);

    h_flex()
        .flex_row_dir(cx)
        .gap_1()
        .items_center()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().primary)
                .px_1()
                .child(cat.translate("view.printPreview")),
        )
        .child(
            Button::new("print-preview-first-page-btn")
                .icon(lucide_15_icon(IconName::ChevronsLeft))
                .xsmall()
                .ghost()
                .compact()
                .disabled(safe_current <= 1)
                .tooltip(cat.translate("printPreview.firstPage"))
                .on_click(move |_, window, cx| on_first(window, cx)),
        )
        .child(
            Button::new("print-preview-prev-page-btn")
                .icon(lucide_15_icon(IconName::ChevronLeft))
                .xsmall()
                .ghost()
                .compact()
                .disabled(safe_current <= 1)
                .tooltip(cat.translate("printPreview.previousPage"))
                .on_click(move |_, window, cx| on_prev(window, cx)),
        )
        .child(
            div()
                .id("print-preview-page-indicator")
                .px_1p5()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(page_label),
        )
        .child(
            Button::new("print-preview-next-page-btn")
                .icon(lucide_15_icon(IconName::ChevronRight))
                .xsmall()
                .ghost()
                .compact()
                .disabled(safe_current >= safe_total)
                .tooltip(cat.translate("printPreview.nextPage"))
                .on_click(move |_, window, cx| on_next(window, cx)),
        )
        .child(
            Button::new("print-preview-last-page-btn")
                .icon(lucide_15_icon(IconName::ChevronsRight))
                .xsmall()
                .ghost()
                .compact()
                .disabled(safe_current >= safe_total)
                .tooltip(cat.translate("printPreview.lastPage"))
                .on_click(move |_, window, cx| on_last(window, cx)),
        )
        .into_any_element()
}

fn preview_grid_pill(
    id: &'static str,
    icon: IconName,
    label: String,
    tooltip: String,
    grid: PrintPreviewGrid,
    active_grid: PrintPreviewGrid,
    on_select: &PrintPreviewGridDispatcher,
) -> AnyElement {
    let selected = active_grid == grid;
    let cb = Rc::clone(on_select);
    Button::new(id)
        .icon(lucide_15_icon(icon))
        .label(label)
        .xsmall()
        .compact()
        .selected(selected)
        .when(selected, |b| b.primary())
        .when(!selected, |b| b.ghost())
        .tooltip(tooltip)
        .on_click(move |_, window, cx| cb(grid, window, cx))
        .into_any_element()
}

fn preview_grid_cluster(
    props: &PrintPreviewToolbarProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let active = props.state.session.print_preview_grid();
    let specs: [(
        &'static str,
        IconName,
        &'static str,
        &'static str,
        PrintPreviewGrid,
    ); 5] = [
        (
            "print-preview-grid-1-btn",
            IconName::File,
            "1",
            "view.printPreviewSingle",
            PrintPreviewGrid::Single,
        ),
        (
            "print-preview-grid-2-btn",
            IconName::Columns2,
            "2",
            "view.printPreviewTwoUp",
            PrintPreviewGrid::TwoUp,
        ),
        (
            "print-preview-grid-4-btn",
            IconName::LayoutGrid,
            "4",
            "view.printPreviewFourUp",
            PrintPreviewGrid::FourUp,
        ),
        (
            "print-preview-grid-6-btn",
            IconName::Table,
            "6",
            "view.printPreviewSixUp",
            PrintPreviewGrid::SixUp,
        ),
        (
            "print-preview-grid-book-btn",
            IconName::BookOpenText,
            "",
            "view.bookView",
            PrintPreviewGrid::BookSpread,
        ),
    ];

    let show_book_view = props
        .state
        .chrome
        .feature_visibility
        .is_enabled(FeatureGroup::LargeDocuments);
    let mut row = h_flex().flex_row_dir(cx).gap_1().items_center();
    for (id, icon, short_label, i18n_key, grid) in specs {
        if grid == PrintPreviewGrid::BookSpread && !show_book_view {
            continue;
        }
        let translated = cat.translate(i18n_key);
        let label = if short_label.is_empty() {
            translated.clone()
        } else {
            short_label.to_owned()
        };
        row = row.child(preview_grid_pill(
            id,
            icon,
            label,
            translated,
            grid,
            active,
            &props.on_select_grid,
        ));
    }
    row.into_any_element()
}

fn preview_zoom_and_output_cluster(
    props: &PrintPreviewToolbarProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let zoom_pct = (props.state.session.zoom() * 100.0)
        .round()
        .clamp(20.0, 600.0) as u32;
    let zoom_label = format!("{zoom_pct}%");
    let on_zout = Rc::clone(&props.on_slot);
    let on_zin = Rc::clone(&props.on_slot);
    let on_fit_page = Rc::clone(&props.on_slot);
    let on_fit_width = Rc::clone(&props.on_slot);
    let on_print = Rc::clone(&props.on_slot);
    let on_export_pdf = Rc::clone(&props.on_slot);
    let on_close = Rc::clone(&props.on_close_preview);
    let close_label = cat.translate("printPreview.close");

    h_flex()
        .flex_row_dir(cx)
        .gap_1()
        .items_center()
        .child(
            Button::new("print-preview-zoom-out-btn")
                .icon(lucide_15_icon(IconName::ZoomOut))
                .xsmall()
                .ghost()
                .compact()
                .tooltip(cat.translate("zoom.zoomOut"))
                .on_click(move |_, window, cx| on_zout("view.zoom_out", None, window, cx)),
        )
        .child(
            div()
                .id("print-preview-zoom-label")
                .px_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(zoom_label),
        )
        .child(
            Button::new("print-preview-zoom-in-btn")
                .icon(lucide_15_icon(IconName::ZoomIn))
                .xsmall()
                .ghost()
                .compact()
                .tooltip(cat.translate("zoom.zoomIn"))
                .on_click(move |_, window, cx| on_zin("view.zoom_in", None, window, cx)),
        )
        .child(
            Button::new("print-preview-fit-page-btn")
                .icon(lucide_15_icon(IconName::Maximize2))
                .label(cat.translate("zoom.fitPage"))
                .xsmall()
                .ghost()
                .compact()
                .tooltip(cat.translate("zoom.fitPage"))
                .on_click(move |_, window, cx| on_fit_page("view.zoom_fit_page", None, window, cx)),
        )
        .child(
            Button::new("print-preview-fit-width-btn")
                .icon(lucide_15_icon(IconName::MoveHorizontal))
                .label(cat.translate("zoom.fitWidth"))
                .xsmall()
                .ghost()
                .compact()
                .tooltip(cat.translate("zoom.fitWidth"))
                .on_click(move |_, window, cx| {
                    on_fit_width("view.zoom_fit_width", None, window, cx);
                }),
        )
        .child(preview_divider(props.tokens))
        .child(
            Button::new("print-preview-print-btn")
                .icon(lucide_15_icon(IconName::Printer))
                .label(cat.translate("printPreview.print"))
                .xsmall()
                .ghost()
                .tooltip(cat.translate("printPreview.print"))
                .on_click(move |_, window, cx| on_print("file.print", None, window, cx)),
        )
        .child(
            Button::new("print-preview-export-pdf-btn")
                .icon(lucide_15_icon(IconName::FileText))
                .label(cat.translate("printPreview.exportPdf"))
                .xsmall()
                .ghost()
                .tooltip(cat.translate("printPreview.exportPdf"))
                .on_click(move |_, window, cx| on_export_pdf("file.exportPdf", None, window, cx)),
        )
        .child(
            Button::new("print-preview-close-btn")
                .icon(lucide_15_icon(IconName::X))
                .label(close_label.clone())
                .xsmall()
                .primary()
                .tooltip(format!("{close_label} (Esc)"))
                .on_click(move |_, window, cx| on_close(window, cx)),
        )
        .into_any_element()
}

/// Renders the dedicated Print Preview workspace top toolbar using `1.5px` Lucide icons.
#[must_use]
pub fn render_print_preview_workspace(
    props: &PrintPreviewToolbarProps<'_>,
    cx: &App,
) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    h_flex()
        .id("print-preview-top-bar")
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .px_3()
        .py_1p5()
        .gap_2()
        .bg(props.tokens.pane_bg)
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .aria_label(cat.translate("printPreview.toolbarLabel"))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1p5()
                .items_center()
                .child(preview_nav_cluster(props, cat, cx))
                .child(preview_divider(props.tokens))
                .child(preview_grid_cluster(props, cat, cx)),
        )
        .child(preview_zoom_and_output_cluster(props, cat, cx))
        .into_any_element()
}

#[cfg(test)]
mod tests {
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
}
