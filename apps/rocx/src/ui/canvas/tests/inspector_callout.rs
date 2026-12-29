use crate::ui::canvas::inspector_callout::{
    CalloutContext, HorizontalAnchor, RectPx, VerticalAnchor, plan_badge_placement,
    plan_callout_placement, union_rects, visible_highlight_rects_px,
};
use crate::ui::canvas::{CanvasInspectorHighlight, PageViewportRect};

fn sample_page(screen_x: f64, screen_y: f64, width_pt: f64, height_pt: f64) -> PageViewportRect {
    PageViewportRect {
        page_index: 0,
        width_pt,
        height_pt,
        screen_x_px: screen_x,
        screen_y_px: screen_y,
        screen_width_px: width_pt,
        screen_height_px: height_pt,
        visible_y_min_pt: 0.0,
        visible_y_max_pt: height_pt,
        is_book_left: false,
        is_book_right: false,
    }
}

fn sample_ctx(canvas_w: f32, canvas_h: f32, viewport: RectPx, page: RectPx) -> CalloutContext {
    CalloutContext {
        canvas_w,
        canvas_h,
        viewport,
        page,
    }
}

#[test]
fn below_chosen_after_jump_and_never_overlaps_finding() {
    let page = RectPx {
        x0: 200.0,
        y0: 20.0,
        x1: 795.0,
        y1: 862.0,
    };
    let viewport = RectPx {
        x0: 0.0,
        y0: 100.0,
        x1: 1000.0,
        y1: 700.0,
    };
    let ctx = sample_ctx(1000.0, 900.0, viewport, page);
    // Mimics scroll_to_page_anchor_y leaving ~72px above the finding.
    let finding = RectPx {
        x0: 272.0,
        y0: 172.0,
        x1: 480.0,
        y1: 190.0,
    };
    let long_tip = concat!(
        "Page 1 · Body · Paragraph 4, Line 2 — ",
        "Inconsistent capitalization or repeated wording was found here. ",
        "Review the surrounding sentence and align it with the document style guide."
    );
    let badge = plan_badge_placement(finding, ctx);
    let placement = plan_callout_placement(finding, &[finding, badge], long_tip, ctx);

    assert_eq!(placement.vertical, VerticalAnchor::Top(finding.y1 + 8.0));
    assert_eq!(placement.estimated_rect.intersection_area(finding), 0.0);
    assert!(placement.estimated_rect.x0 >= viewport.x0);
    assert!(placement.estimated_rect.x1 <= viewport.x1);
    assert!(placement.estimated_rect.y0 >= viewport.y0);
    assert!(placement.estimated_rect.y1 <= viewport.y1);
}

#[test]
fn multiline_finding_union_avoids_all_lines() {
    let page = sample_page(200.0, 20.0, 595.0, 842.0);
    let hl = CanvasInspectorHighlight {
        page_index: 0,
        rects_pt: vec![
            kurbo::Rect::new(72.0, 100.0, 500.0, 116.0),
            kurbo::Rect::new(72.0, 120.0, 500.0, 136.0),
            kurbo::Rect::new(72.0, 140.0, 260.0, 156.0),
        ],
        tone: "warning".to_owned(),
        tooltip: "Three-line finding message.".to_owned(),
        primary: true,
    };
    let rects = visible_highlight_rects_px(&hl, &page, 1.0);
    assert_eq!(rects.len(), 3);
    let union = union_rects(&rects).expect("non-empty union");
    assert!((union.y0 - 120.0).abs() < 0.01);
    assert!((union.y1 - 176.0).abs() < 0.01);

    let ctx = sample_ctx(
        1000.0,
        900.0,
        RectPx {
            x0: 0.0,
            y0: 0.0,
            x1: 1000.0,
            y1: 700.0,
        },
        RectPx {
            x0: 200.0,
            y0: 20.0,
            x1: 795.0,
            y1: 862.0,
        },
    );
    let placement = plan_callout_placement(union, &rects, &hl.tooltip, ctx);
    assert_eq!(placement.vertical, VerticalAnchor::Top(union.y1 + 8.0));
    for r in &rects {
        assert_eq!(placement.estimated_rect.intersection_area(*r), 0.0);
    }
}

#[test]
fn bottom_of_viewport_uses_bottom_anchored_above_placement() {
    let page = RectPx {
        x0: 200.0,
        y0: 20.0,
        x1: 795.0,
        y1: 862.0,
    };
    let viewport = RectPx {
        x0: 0.0,
        y0: 100.0,
        x1: 1000.0,
        y1: 700.0,
    };
    let ctx = sample_ctx(1000.0, 900.0, viewport, page);
    let finding = RectPx {
        x0: 272.0,
        y0: 660.0,
        x1: 500.0,
        y1: 680.0,
    };
    let long_tip = concat!(
        "Page 3 · Paragraph 12 — ",
        "This is a deliberately long warning tooltip spanning multiple lines so that ",
        "if it were top-anchored above the finding, it would expand downward right over ",
        "the highlighted text instead of growing upward away from it."
    );
    let placement = plan_callout_placement(finding, &[finding], long_tip, ctx);

    match placement.vertical {
        VerticalAnchor::BottomFromEdge(bottom_px) => {
            let resolved_bottom = ctx.canvas_h - bottom_px;
            assert!(resolved_bottom <= finding.y0 - 8.0 + 0.01);
        }
        VerticalAnchor::Top(y) => {
            panic!("expected BottomFromEdge anchor above finding, got Top({y})")
        }
    }
    assert_eq!(placement.estimated_rect.intersection_area(finding), 0.0);
}

#[test]
fn secondary_highlight_below_steers_callout_away() {
    let page = RectPx {
        x0: 200.0,
        y0: 20.0,
        x1: 795.0,
        y1: 862.0,
    };
    let viewport = RectPx {
        x0: 0.0,
        y0: 100.0,
        x1: 1000.0,
        y1: 700.0,
    };
    let ctx = sample_ctx(1000.0, 900.0, viewport, page);
    let primary = RectPx {
        x0: 272.0,
        y0: 320.0,
        x1: 420.0,
        y1: 340.0,
    };
    let secondary_below = RectPx {
        x0: 272.0,
        y0: 350.0,
        x1: 420.0,
        y1: 410.0,
    };
    let placement = plan_callout_placement(
        primary,
        &[primary, secondary_below],
        "Conflicting acronym usage.",
        ctx,
    );

    assert_eq!(placement.estimated_rect.intersection_area(primary), 0.0);
    assert_eq!(
        placement.estimated_rect.intersection_area(secondary_below),
        0.0
    );
    assert!(matches!(
        placement.vertical,
        VerticalAnchor::BottomFromEdge(_)
    ));
}

#[test]
fn tall_finding_uses_margin_side_without_overlap() {
    let page = RectPx {
        x0: 260.0,
        y0: 20.0,
        x1: 820.0,
        y1: 862.0,
    };
    let viewport = RectPx {
        x0: 0.0,
        y0: 20.0,
        x1: 1200.0,
        y1: 620.0,
    };
    let ctx = sample_ctx(1200.0, 900.0, viewport, page);
    let tall = RectPx {
        x0: 280.0,
        y0: 30.0,
        x1: 800.0,
        y1: 610.0,
    };
    let placement = plan_callout_placement(tall, &[tall], "Missing alternative text.", ctx);

    assert_eq!(placement.estimated_rect.intersection_area(tall), 0.0);
    let on_right = matches!(placement.horizontal, HorizontalAnchor::Left(x) if x >= tall.x1 + 8.0);
    let on_left = matches!(
        placement.horizontal,
        HorizontalAnchor::RightFromEdge(r) if ctx.canvas_w - r <= tall.x0 - 8.0
    );
    assert!(
        on_right || on_left,
        "expected side placement, got {placement:?}"
    );
}

#[test]
fn narrow_finding_badge_never_covers_finding_and_flips_at_right_edge() {
    let page = RectPx {
        x0: 100.0,
        y0: 20.0,
        x1: 695.0,
        y1: 862.0,
    };
    let viewport = RectPx {
        x0: 0.0,
        y0: 0.0,
        x1: 720.0,
        y1: 600.0,
    };
    let ctx = sample_ctx(720.0, 900.0, viewport, page);

    let narrow = RectPx {
        x0: 200.0,
        y0: 120.0,
        x1: 206.0,
        y1: 134.0,
    };
    let badge = plan_badge_placement(narrow, ctx);
    assert_eq!(badge.intersection_area(narrow), 0.0);
    assert!(badge.x0 >= narrow.x1 + 4.0);

    let at_right_edge = RectPx {
        x0: 702.0,
        y0: 120.0,
        x1: 716.0,
        y1: 134.0,
    };
    let flipped = plan_badge_placement(at_right_edge, ctx);
    assert_eq!(flipped.intersection_area(at_right_edge), 0.0);
    assert!(flipped.x1 <= at_right_edge.x0 - 4.0);
}

#[test]
fn visible_highlight_rects_skips_clipped_first_rect_and_keeps_visible_later_rect() {
    let mut page = sample_page(100.0, 20.0, 595.0, 500.0);
    page.visible_y_min_pt = 150.0;
    page.visible_y_max_pt = 650.0;
    let hl = CanvasInspectorHighlight {
        page_index: 0,
        rects_pt: vec![
            kurbo::Rect::new(72.0, 80.0, 200.0, 96.0),
            kurbo::Rect::new(72.0, 140.0, 200.0, 170.0),
        ],
        tone: "warning".to_owned(),
        tooltip: "Partially clipped.".to_owned(),
        primary: true,
    };
    let rects = visible_highlight_rects_px(&hl, &page, 1.0);
    assert_eq!(rects.len(), 1);
    assert!((rects[0].y0 - 20.0).abs() < 0.01);
    assert!((rects[0].y1 - 40.0).abs() < 0.01);
}
