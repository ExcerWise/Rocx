//! Pure geometry planner for Quality Inspector highlight badges and floating callouts.

use super::{CanvasInspectorHighlight, PageViewportRect};

const BADGE_SIZE_PX: f32 = 14.0;
const BADGE_GAP_PX: f32 = 4.0;
const BADGE_EDGE_PAD_PX: f32 = 4.0;

const CALLOUT_GAP_PX: f32 = 8.0;
const CALLOUT_EDGE_PAD_PX: f32 = 8.0;
const MAX_CALLOUT_WIDTH_PX: f32 = 320.0;
const MIN_CALLOUT_WIDTH_PX: f32 = 160.0;
const CALLOUT_CHROME_W_PX: f32 = 56.0;
const CALLOUT_MIN_TEXT_W_PX: f32 = 96.0;
const CALLOUT_CHAR_ADVANCE_PX: f32 = 6.5;
const CALLOUT_LINE_HEIGHT_PX: f32 = 18.0;
const CALLOUT_CHROME_H_PX: f32 = 20.0;
const CALLOUT_MIN_HEIGHT_PX: f32 = 38.0;
const CALLOUT_MAX_HEIGHT_PX: f32 = 260.0;

/// Axis-aligned rectangle in un-scrolled document canvas logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RectPx {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl RectPx {
    pub(super) fn width(self) -> f32 {
        (self.x1 - self.x0).max(0.0)
    }

    pub(super) fn height(self) -> f32 {
        (self.y1 - self.y0).max(0.0)
    }

    pub(super) fn intersection_area(self, other: Self) -> f32 {
        let w = (self.x1.min(other.x1) - self.x0.max(other.x0)).max(0.0);
        let h = (self.y1.min(other.y1) - self.y0.max(other.y0)).max(0.0);
        w * h
    }

    pub(super) fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }
}

/// Edge-relative horizontal anchor so width differences expand away from the finding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum HorizontalAnchor {
    Left(f32),
    RightFromEdge(f32),
}

/// Edge-relative vertical anchor so wrapped text height expands away from the finding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum VerticalAnchor {
    Top(f32),
    BottomFromEdge(f32),
}

/// Canvas, visible scroll viewport, and page bounds used when placing inspector overlays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CalloutContext {
    pub canvas_w: f32,
    pub canvas_h: f32,
    pub viewport: RectPx,
    pub page: RectPx,
}

/// Computed anchor, width cap, and estimated bounding box for a primary callout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CalloutPlacement {
    pub horizontal: HorizontalAnchor,
    pub vertical: VerticalAnchor,
    pub max_width_px: f32,
    pub estimated_rect: RectPx,
}

struct Candidate {
    placement: CalloutPlacement,
    score: (bool, bool, bool, i64, i64, i64, u8),
}

/// Converts every visible highlight rectangle on `page` into canvas logical pixels.
pub(super) fn visible_highlight_rects_px(
    hl: &CanvasInspectorHighlight,
    page: &PageViewportRect,
    zoom: f64,
) -> Vec<RectPx> {
    let mut out = Vec::new();
    for rect in &hl.rects_pt {
        if !rect.x0.is_finite()
            || !rect.y0.is_finite()
            || !rect.x1.is_finite()
            || !rect.y1.is_finite()
        {
            continue;
        }
        if rect.y1 < page.visible_y_min_pt || rect.y0 > page.visible_y_max_pt {
            continue;
        }
        let clipped_y0 = rect.y0.max(page.visible_y_min_pt);
        let clipped_y1 = rect.y1.min(page.visible_y_max_pt);
        let x0 = (page.screen_x_px + rect.x0 * zoom) as f32;
        let y0 = (page.screen_y_px + (clipped_y0 - page.visible_y_min_pt) * zoom) as f32;
        let x1 = ((page.screen_x_px + rect.x1 * zoom) as f32).max(x0 + 1.0);
        let y1 =
            ((page.screen_y_px + (clipped_y1 - page.visible_y_min_pt) * zoom) as f32).max(y0 + 1.0);
        out.push(RectPx { x0, y0, x1, y1 });
    }
    out
}

/// Returns the bounding union of `rects`, or `None` when empty.
pub(super) fn union_rects(rects: &[RectPx]) -> Option<RectPx> {
    let first = *rects.first()?;
    Some(rects.iter().skip(1).fold(first, |acc, r| acc.union(*r)))
}

/// Conservatively estimates wrapped callout height in logical pixels for scoring.
pub(super) fn estimate_callout_height_px(tooltip: &str, max_width_px: f32) -> f32 {
    let text_w = (max_width_px - CALLOUT_CHROME_W_PX).max(CALLOUT_MIN_TEXT_W_PX);
    let chars_per_line = (text_w / CALLOUT_CHAR_ADVANCE_PX).floor().max(12.0) as usize;
    let lines: usize = tooltip
        .split('\n')
        .map(|line| {
            let count = line.chars().count();
            if count == 0 {
                1
            } else {
                count.div_ceil(chars_per_line)
            }
        })
        .sum();
    (lines as f32 * CALLOUT_LINE_HEIGHT_PX + CALLOUT_CHROME_H_PX)
        .clamp(CALLOUT_MIN_HEIGHT_PX, CALLOUT_MAX_HEIGHT_PX)
}

/// Places the 14×14 `!` badge immediately outside `anchor_rect` without overlapping it.
pub(super) fn plan_badge_placement(anchor_rect: RectPx, ctx: CalloutContext) -> RectPx {
    let center_y = (anchor_rect.y0 + anchor_rect.y1 - BADGE_SIZE_PX) * 0.5;
    let clamped_y = center_y.clamp(ctx.page.y0, (ctx.page.y1 - BADGE_SIZE_PX).max(ctx.page.y0));
    let right_x = anchor_rect.x1 + BADGE_GAP_PX;
    if right_x + BADGE_SIZE_PX <= ctx.canvas_w - BADGE_EDGE_PAD_PX {
        return RectPx {
            x0: right_x,
            y0: clamped_y,
            x1: right_x + BADGE_SIZE_PX,
            y1: clamped_y + BADGE_SIZE_PX,
        };
    }
    let left_x = anchor_rect.x0 - BADGE_GAP_PX - BADGE_SIZE_PX;
    if left_x >= BADGE_EDGE_PAD_PX {
        return RectPx {
            x0: left_x,
            y0: clamped_y,
            x1: left_x + BADGE_SIZE_PX,
            y1: clamped_y + BADGE_SIZE_PX,
        };
    }
    let clamped_x = anchor_rect.x1.clamp(
        BADGE_EDGE_PAD_PX,
        (ctx.canvas_w - BADGE_SIZE_PX - BADGE_EDGE_PAD_PX).max(BADGE_EDGE_PAD_PX),
    );
    let above_y = anchor_rect.y0 - BADGE_GAP_PX - BADGE_SIZE_PX;
    if above_y >= BADGE_EDGE_PAD_PX {
        return RectPx {
            x0: clamped_x,
            y0: above_y,
            x1: clamped_x + BADGE_SIZE_PX,
            y1: above_y + BADGE_SIZE_PX,
        };
    }
    let below_y = (anchor_rect.y1 + BADGE_GAP_PX)
        .min((ctx.canvas_h - BADGE_SIZE_PX - BADGE_EDGE_PAD_PX).max(BADGE_EDGE_PAD_PX));
    RectPx {
        x0: clamped_x,
        y0: below_y,
        x1: clamped_x + BADGE_SIZE_PX,
        y1: below_y + BADGE_SIZE_PX,
    }
}

fn clamp_horizontal_left(preferred_x: f32, width: f32, ctx: CalloutContext) -> f32 {
    let vp_min_x = ctx.viewport.x0 + CALLOUT_EDGE_PAD_PX;
    let vp_max_x = (ctx.viewport.x1 - width - CALLOUT_EDGE_PAD_PX).max(vp_min_x);
    let canvas_max_x = (ctx.canvas_w - width - CALLOUT_EDGE_PAD_PX).max(CALLOUT_EDGE_PAD_PX);
    preferred_x
        .clamp(vp_min_x, vp_max_x)
        .clamp(CALLOUT_EDGE_PAD_PX, canvas_max_x)
}

fn clamp_side_y(preferred_y: f32, height: f32, ctx: CalloutContext) -> f32 {
    let vp_min_y = ctx.viewport.y0 + CALLOUT_EDGE_PAD_PX;
    let vp_max_y = (ctx.viewport.y1 - height - CALLOUT_EDGE_PAD_PX).max(vp_min_y);
    let canvas_max_y = (ctx.canvas_h - height - CALLOUT_EDGE_PAD_PX).max(CALLOUT_EDGE_PAD_PX);
    preferred_y
        .clamp(vp_min_y, vp_max_y)
        .clamp(CALLOUT_EDGE_PAD_PX, canvas_max_y)
}

fn overflow_area_outside(rect: RectPx, bounds: RectPx) -> f32 {
    let total = rect.width() * rect.height();
    (total - rect.intersection_area(bounds)).max(0.0)
}

fn score_candidate(
    est: RectPx,
    avoid_rects: &[RectPx],
    ctx: CalloutContext,
    priority: u8,
) -> (bool, bool, bool, i64, i64, i64, u8) {
    let overlap_avoid: f32 = avoid_rects.iter().map(|r| est.intersection_area(*r)).sum();
    let canvas_bounds = RectPx {
        x0: 0.0,
        y0: 0.0,
        x1: ctx.canvas_w,
        y1: ctx.canvas_h,
    };
    let canvas_overflow = overflow_area_outside(est, canvas_bounds);
    let vp_overflow = overflow_area_outside(est, ctx.viewport);
    (
        overlap_avoid > 0.5,
        canvas_overflow > 0.5,
        vp_overflow > 0.5,
        overlap_avoid.round() as i64,
        vp_overflow.round() as i64,
        canvas_overflow.round() as i64,
        priority,
    )
}

fn push_candidate(
    candidates: &mut Vec<Candidate>,
    placement: CalloutPlacement,
    avoid_rects: &[RectPx],
    ctx: CalloutContext,
    priority: u8,
) {
    let score = score_candidate(placement.estimated_rect, avoid_rects, ctx, priority);
    candidates.push(Candidate { placement, score });
}

/// Plans an edge-anchored callout around `finding_union` so wrapped growth expands away from it.
pub(super) fn plan_callout_placement(
    finding_union: RectPx,
    avoid_rects: &[RectPx],
    tooltip: &str,
    ctx: CalloutContext,
) -> CalloutPlacement {
    let default_w = MAX_CALLOUT_WIDTH_PX
        .min((ctx.viewport.width() - CALLOUT_EDGE_PAD_PX * 2.0).max(MIN_CALLOUT_WIDTH_PX))
        .min((ctx.canvas_w - CALLOUT_EDGE_PAD_PX * 2.0).max(MIN_CALLOUT_WIDTH_PX));
    let default_h = estimate_callout_height_px(tooltip, default_w);
    let horiz_x = clamp_horizontal_left(finding_union.x0, default_w, ctx);
    let mut candidates = Vec::with_capacity(4);

    // Below (priority 0): top-anchored so wrapped text grows downward away from the finding.
    let below_y0 = finding_union.y1 + CALLOUT_GAP_PX;
    push_candidate(
        &mut candidates,
        CalloutPlacement {
            horizontal: HorizontalAnchor::Left(horiz_x),
            vertical: VerticalAnchor::Top(below_y0),
            max_width_px: default_w,
            estimated_rect: RectPx {
                x0: horiz_x,
                y0: below_y0,
                x1: horiz_x + default_w,
                y1: below_y0 + default_h,
            },
        },
        avoid_rects,
        ctx,
        0,
    );

    // Above (priority 1): bottom-anchored so wrapped text grows upward away from the finding.
    let above_y1 = finding_union.y0 - CALLOUT_GAP_PX;
    push_candidate(
        &mut candidates,
        CalloutPlacement {
            horizontal: HorizontalAnchor::Left(horiz_x),
            vertical: VerticalAnchor::BottomFromEdge((ctx.canvas_h - above_y1).max(0.0)),
            max_width_px: default_w,
            estimated_rect: RectPx {
                x0: horiz_x,
                y0: above_y1 - default_h,
                x1: horiz_x + default_w,
                y1: above_y1,
            },
        },
        avoid_rects,
        ctx,
        1,
    );

    // Right (priority 2): left-anchored beside the finding when sufficient margin exists.
    let avail_right = ctx.canvas_w - (finding_union.x1 + CALLOUT_GAP_PX) - CALLOUT_EDGE_PAD_PX;
    if avail_right >= MIN_CALLOUT_WIDTH_PX {
        let w = MAX_CALLOUT_WIDTH_PX.min(avail_right);
        let h = estimate_callout_height_px(tooltip, w);
        let x0 = finding_union.x1 + CALLOUT_GAP_PX;
        let y0 = clamp_side_y(finding_union.y0, h, ctx);
        push_candidate(
            &mut candidates,
            CalloutPlacement {
                horizontal: HorizontalAnchor::Left(x0),
                vertical: VerticalAnchor::Top(y0),
                max_width_px: w,
                estimated_rect: RectPx {
                    x0,
                    y0,
                    x1: x0 + w,
                    y1: y0 + h,
                },
            },
            avoid_rects,
            ctx,
            2,
        );
    }

    // Left (priority 3): right-anchored beside the finding so width expands leftward away from it.
    let avail_left = (finding_union.x0 - CALLOUT_GAP_PX) - CALLOUT_EDGE_PAD_PX;
    if avail_left >= MIN_CALLOUT_WIDTH_PX {
        let w = MAX_CALLOUT_WIDTH_PX.min(avail_left);
        let h = estimate_callout_height_px(tooltip, w);
        let x1 = finding_union.x0 - CALLOUT_GAP_PX;
        let y0 = clamp_side_y(finding_union.y0, h, ctx);
        push_candidate(
            &mut candidates,
            CalloutPlacement {
                horizontal: HorizontalAnchor::RightFromEdge((ctx.canvas_w - x1).max(0.0)),
                vertical: VerticalAnchor::Top(y0),
                max_width_px: w,
                estimated_rect: RectPx {
                    x0: x1 - w,
                    y0,
                    x1,
                    y1: y0 + h,
                },
            },
            avoid_rects,
            ctx,
            3,
        );
    }

    candidates
        .into_iter()
        .min_by_key(|c| c.score)
        .map(|c| c.placement)
        .expect("below and above candidates are always present")
}
