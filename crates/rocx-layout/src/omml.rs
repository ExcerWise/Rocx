//! Bounded recursive OMML math layout (`m:oMathPara`, `m:oMath`, fractions, radicals, scripts, n-ary, matrices).

use std::sync::Arc;

use kurbo::{Affine, BezPath, Rect};
use rocx_contracts::{NodeId, PartId};
use rocx_fonts::{
    FontFallbackSpec, MathFontMetrics, MathStretchAxis, MathStretchedGlyph, ShapingOptions,
    TextMeasurer,
};
use rocx_store::{OoxmlElement, OoxmlNode, XmlNamespace};
use unicode_script::Script;

use crate::cascade::{HighlightColor, ResolvedRunStyle, UnderlineStyle, VerticalAlign};
use crate::limits::{MAX_MATH_DEPTH, MAX_MATH_NODES};
use crate::model::{
    GlyphPositionSlot, MathLayoutBox, PositionedRun, PositionedRunExtras, PositionedRunKind,
    ShadingBox, ShadingKind,
};
use crate::theme::RgbColor;

#[derive(Clone, Copy)]
pub(crate) struct OmmlLayoutContext<'a> {
    pub part_id: &'a PartId,
    pub paragraph_id: NodeId,
    pub utf16_offset: u32,
    pub base_style: &'a ResolvedRunStyle,
    pub measurer: &'a dyn TextMeasurer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OmmlParaAlign {
    Left,
    Center,
    Right,
}

pub(crate) struct OmmlParaResult {
    pub align: OmmlParaAlign,
    pub math: MathLayoutBox,
}

#[derive(Default)]
struct SubMathBox {
    width: f64,
    ascent: f64,
    descent: f64,
    runs: Vec<PositionedRun>,
    rules: Vec<Rect>,
    paths: Vec<BezPath>,
    shadings: Vec<ShadingBox>,
    transparent: bool,
}

struct MathBudget {
    visited_nodes: usize,
}

impl SubMathBox {
    fn shift(&mut self, dx: f64, dy: f64) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        for r in &mut self.runs {
            r.x_pt += dx;
            r.baseline_y_pt += dy;
            for g in Arc::make_mut(&mut r.glyphs) {
                g.x_pt += dx as f32;
                g.y_pt += dy as f32;
            }
        }
        for rect in &mut self.rules {
            *rect = Rect::new(rect.x0 + dx, rect.y0 + dy, rect.x1 + dx, rect.y1 + dy);
        }
        for p in &mut self.paths {
            p.apply_affine(Affine::translate((dx, dy)));
        }
        for sh in &mut self.shadings {
            sh.rect = Rect::new(
                sh.rect.x0 + dx,
                sh.rect.y0 + dy,
                sh.rect.x1 + dx,
                sh.rect.y1 + dy,
            );
        }
    }

    fn append_at(&mut self, mut child: Self, dx: f64, dy: f64) {
        child.shift(dx, dy);
        self.ascent = self.ascent.max(child.ascent - dy);
        self.descent = self.descent.max(child.descent + dy);
        self.runs.extend(child.runs);
        self.rules.extend(child.rules);
        self.paths.extend(child.paths);
        self.shadings.extend(child.shadings);
    }

    fn into_math_layout_box(mut self, default_color: RgbColor) -> MathLayoutBox {
        let asc = self.ascent.max(1.0);
        let desc = self.descent.max(0.0);
        let total_w = self.width.max(1.0);
        let total_h = (asc + desc).max(1.0);
        self.shift(0.0, asc);
        MathLayoutBox {
            rect: Rect::new(0.0, 0.0, total_w, total_h),
            baseline_y_pt: asc,
            ascent_pt: asc,
            descent_pt: desc,
            runs: Arc::from(self.runs),
            rules: Arc::from(self.rules),
            paths: Arc::from(self.paths),
            default_color,
            shadings: Arc::from(self.shadings),
        }
    }
}

mod layout;
pub use self::layout::layout_omml_preview;
pub(crate) use self::layout::{is_omml_root, layout_omml_root, shift_math_layout_box};
use self::layout::{layout_omml_children, layout_omml_node};

mod layout_delimiter;
use self::layout_delimiter::{
    eq_arr_row_gap, layout_accent, layout_bar, layout_delimiter, layout_matrix, layout_nary,
    layout_radical, parse_eq_arr_props, run_has_rpr_aln,
};

mod shape_math_text;
use self::shape_math_text::{
    base_top_accent_x, collect_text_only, em_for_level, find_omml_child, font_size_for_level,
    is_omml_property_tag, last_glyph_italic_correction, layout_border_box, layout_child_e,
    layout_eq_arr, layout_func, layout_group_chr, layout_lim, layout_phantom, leaf_placeholder_box,
    level_math_metrics, omml_on_off, omml_val_attr, parse_omath_para_align, shape_math_text_box,
    shape_math_text_box_with_family, try_emit_stretched_vertical,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum MathScriptKind {
    Default,
    DoubleStruck,
    Script,
    SansSerif,
    Monospace,
    Fraktur,
}

#[derive(Clone, Copy)]
struct MathRunStyle {
    bold: bool,
    italic: bool,
    allow_base_italic: bool,
    normal_text: bool,
    script: MathScriptKind,
    color_override: Option<RgbColor>,
    font_size_pt_override: Option<f32>,
    highlight_color: Option<RgbColor>,
    underline: Option<UnderlineStyle>,
    underline_color: Option<RgbColor>,
    strike: bool,
    double_strike: bool,
    explicit_wml_bold: Option<bool>,
    explicit_wml_italic: Option<bool>,
}

impl MathRunStyle {
    const fn default_math() -> Self {
        Self {
            bold: false,
            italic: true,
            allow_base_italic: true,
            normal_text: false,
            script: MathScriptKind::Default,
            color_override: None,
            font_size_pt_override: None,
            highlight_color: None,
            underline: None,
            underline_color: None,
            strike: false,
            double_strike: false,
            explicit_wml_bold: None,
            explicit_wml_italic: None,
        }
    }

    const fn upright() -> Self {
        Self {
            italic: false,
            allow_base_italic: false,
            ..Self::default_math()
        }
    }
}

struct DelimiterPlacement {
    script_level: usize,
    x: f64,
    asc: f64,
    desc: f64,
    grow: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatrixCellAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EqArrBaseJc {
    Center,
    Top,
    Bottom,
}

struct EqArrProps {
    base_jc: EqArrBaseJc,
    max_dist: bool,
    obj_dist: bool,
    r_sp_rule: u8,
    r_sp: u32,
}

#[cfg(test)]
mod tests;
