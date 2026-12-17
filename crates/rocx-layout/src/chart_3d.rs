//! Isometric 3D chart projection (`bar3D`, `line3D`, `area3D`, `pie3D`),
//! surface contour/wireframe plots, trendline regression, error bars, and data labels.

use std::f64::consts::{FRAC_PI_2, TAU};

use kurbo::{BezPath, Point, Rect, Shape};
use rocx_contracts::ShapeStrokeDash;

use crate::chart::{
    AxisScale, AxisStyle, BarGrouping, ChartCtx, ChartKind, ChartTextStyle, ParsedPlot,
    ParsedSeries, TrendlineSpec, View3DSpec, compute_value_domain, format_tick_num, make_box,
    push_shape, push_text_shape, shade_rgb, theme_series_color,
};
use crate::smartart::DiagramShapeBox;
use crate::theme::RgbColor;

const MAX_TRENDLINE_SAMPLES: usize = 36;

/// Helper context for projecting `(x_frac, y_val, z_frac)` onto 2D isometric/oblique canvas.
#[derive(Clone, Copy)]
struct IsoProj {
    front_rect: Rect,
    dx: f64,
    dy: f64,
    y_scale: AxisScale,
}

impl IsoProj {
    fn new(plot_rect: Rect, view: View3DSpec, y_scale: AxisScale) -> Self {
        let rx_rad = (f64::from(view.rot_x).clamp(-60.0, 60.0)).to_radians();
        let ry_rad = (f64::from(view.rot_y).clamp(-60.0, 60.0)).to_radians();
        let d_mult = (f64::from(view.depth_percent) / 100.0).clamp(0.2, 2.5);
        let h_mult = (f64::from(view.h_percent) / 100.0).clamp(0.3, 2.0);
        let sign_x = if ry_rad < 0.0 { -1.0 } else { 1.0 };
        let dx = sign_x * (plot_rect.width() * 0.14 * d_mult).min(plot_rect.width() * 0.24);
        let tilt = rx_rad.sin().abs().max(0.28);
        let dy = -(plot_rect.height() * 0.14 * d_mult * tilt * h_mult.sqrt())
            .min(plot_rect.height() * 0.24);

        let x0 = if dx < 0.0 {
            plot_rect.x0 - dx
        } else {
            plot_rect.x0
        };
        let x1 = if dx > 0.0 {
            plot_rect.x1 - dx
        } else {
            plot_rect.x1
        };
        let y0 = if dy < 0.0 {
            plot_rect.y0 - dy
        } else {
            plot_rect.y0
        };
        let y1 = if dy > 0.0 {
            plot_rect.y1 - dy
        } else {
            plot_rect.y1
        };
        let front_rect = Rect::new(x0, y0, x1.max(x0 + 8.0), y1.max(y0 + 8.0));
        Self {
            front_rect,
            dx,
            dy,
            y_scale,
        }
    }

    fn pt(&self, x_front: f64, y_front: f64, z_frac: f64) -> Point {
        Point::new(x_front + z_frac * self.dx, y_front + z_frac * self.dy)
    }

    fn map_y(&self, val: f64) -> f64 {
        self.y_scale.map_vertical(val, self.front_rect)
    }
}

mod bar_geometry;
use self::bar_geometry::{emit_3d_walls, quad_path};
pub(crate) use self::bar_geometry::{render_area_3d, render_bar_3d, render_line_3d, render_pie_3d};

mod evaluate_trendline_points;
pub(crate) use self::evaluate_trendline_points::{
    emit_data_label, render_series_error_bars, render_series_error_bars_scaled,
    render_series_trendlines, render_surface_chart,
};

struct PrismParams {
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
    z0: f64,
    z1: f64,
    color: RgbColor,
    stroke: Option<RgbColor>,
}

struct Bar3DGeom<'a> {
    ctx: &'a ChartCtx<'a>,
    plot: &'a ParsedPlot,
    proj: IsoProj,
    y_scale: AxisScale,
    cat_reversed: bool,
    is_horz: bool,
    n_pts: usize,
    band: f64,
    zero_v: f64,
    plot_rect: Rect,
}

#[derive(Clone, Copy)]
pub(crate) enum TrendKind {
    Linear,
    Exponential,
    Logarithmic,
    Polynomial(usize),
    Power,
    MovingAvg(usize),
}

pub(crate) struct PointLabelInput<'a> {
    pub ser: &'a ParsedSeries,
    pub pt_idx: usize,
    pub anchor: Point,
    pub outer_anchor: Option<Point>,
    pub category: &'a str,
    pub val: f64,
    pub pct: Option<f64>,
    pub default_pos: &'a str,
    pub bounds: Rect,
}
