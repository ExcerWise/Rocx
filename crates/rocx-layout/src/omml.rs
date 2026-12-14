//! Bounded recursive OMML math layout (`m:oMathPara`, `m:oMath`, fractions, radicals, scripts, n-ary, matrices).

use std::sync::Arc;

use kurbo::{Affine, BezPath, Rect};
use rocx_contracts::{NodeId, PartId};
use rocx_fonts::{FontFallbackSpec, ShapingOptions, TextMeasurer};
use rocx_store::{OoxmlElement, OoxmlNode, XmlNamespace};
use unicode_script::Script;

use crate::cascade::{ResolvedRunStyle, UnderlineStyle, VerticalAlign};
use crate::limits::{MAX_MATH_DEPTH, MAX_MATH_NODES};
use crate::model::{
    GlyphPositionSlot, MathLayoutBox, PositionedRun, PositionedRunExtras, PositionedRunKind,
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
    }

    fn append_at(&mut self, mut child: Self, dx: f64, dy: f64) {
        child.shift(dx, dy);
        self.ascent = self.ascent.max(child.ascent - dy);
        self.descent = self.descent.max(child.descent + dy);
        self.runs.extend(child.runs);
        self.rules.extend(child.rules);
        self.paths.extend(child.paths);
    }

    fn into_math_layout_box(mut self) -> MathLayoutBox {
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
        }
    }
}

/// Checks if an element is an OMML math paragraph or inline math root.
pub(crate) fn is_omml_root(el: &OoxmlElement) -> bool {
    el.namespace == XmlNamespace::Omml && matches!(el.local_name.as_ref(), "oMath" | "oMathPara")
}

/// Layouts `<m:oMathPara>` or `<m:oMath>` into a localized [`MathLayoutBox`].
pub(crate) fn layout_omml_root(root: &OoxmlElement, ctx: OmmlLayoutContext<'_>) -> OmmlParaResult {
    let mut budget = MathBudget { visited_nodes: 0 };
    if root.local_name.as_ref() == "oMathPara" {
        let align = parse_omath_para_align(root);
        let mut combined = SubMathBox::default();
        let mut pen_x = 0.0_f64;
        for child in &root.children {
            if let OoxmlNode::Element(ce) = child
                && ce.local_name.as_ref() == "oMath"
            {
                let sub = layout_omml_children(ce, ctx, 0, 0, &mut budget);
                let w = sub.width;
                combined.append_at(sub, pen_x, 0.0);
                pen_x += w;
            }
        }
        combined.width = pen_x;
        OmmlParaResult {
            align,
            math: combined.into_math_layout_box(),
        }
    } else {
        let sub = layout_omml_children(root, ctx, 0, 0, &mut budget);
        OmmlParaResult {
            align: OmmlParaAlign::Left,
            math: sub.into_math_layout_box(),
        }
    }
}

/// Layouts `<m:oMathPara>` or `<m:oMath>` into an isolated [`MathLayoutBox`] for live UI previews.
#[must_use]
pub fn layout_omml_preview(
    root: &OoxmlElement,
    part_id: &PartId,
    base_style: &ResolvedRunStyle,
    measurer: &dyn TextMeasurer,
) -> MathLayoutBox {
    let ctx = OmmlLayoutContext {
        part_id,
        paragraph_id: NodeId(1),
        utf16_offset: 0,
        base_style,
        measurer,
    };
    layout_omml_root(root, ctx).math
}

/// Shifts all coordinates inside [`MathLayoutBox`] by `(dx, dy)` in page points.
pub(crate) fn shift_math_layout_box(math: &mut MathLayoutBox, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    math.rect = Rect::new(
        math.rect.x0 + dx,
        math.rect.y0 + dy,
        math.rect.x1 + dx,
        math.rect.y1 + dy,
    );
    math.baseline_y_pt += dy;
    for r in Arc::make_mut(&mut math.runs) {
        r.x_pt += dx;
        r.baseline_y_pt += dy;
        for g in Arc::make_mut(&mut r.glyphs) {
            g.x_pt += dx as f32;
            g.y_pt += dy as f32;
        }
    }
    for rule in Arc::make_mut(&mut math.rules) {
        *rule = Rect::new(rule.x0 + dx, rule.y0 + dy, rule.x1 + dx, rule.y1 + dy);
    }
    for path in Arc::make_mut(&mut math.paths) {
        path.apply_affine(Affine::translate((dx, dy)));
    }
}

fn layout_omml_children(
    container: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    if depth >= MAX_MATH_DEPTH || budget.visited_nodes >= MAX_MATH_NODES {
        return leaf_placeholder_box(font_size_for_level(ctx.base_style, script_level));
    }
    let mut seq = SubMathBox::default();
    let mut pen_x = 0.0_f64;
    for child in &container.children {
        if let OoxmlNode::Element(ce) = child {
            if is_omml_property_tag(ce.local_name.as_ref()) {
                continue;
            }
            let sub = layout_omml_node(ce, ctx, depth + 1, script_level, budget);
            let w = sub.width;
            seq.append_at(sub, pen_x, 0.0);
            pen_x += w;
        }
    }
    seq.width = pen_x;
    seq
}

fn layout_omml_node(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    budget.visited_nodes += 1;
    if depth >= MAX_MATH_DEPTH || budget.visited_nodes >= MAX_MATH_NODES {
        return leaf_placeholder_box(font_size_for_level(ctx.base_style, script_level));
    }
    match el.local_name.as_ref() {
        "r" => layout_math_run(el, ctx, script_level),
        "t" => {
            let txt = collect_text_only(el);
            shape_math_text_box(&txt, ctx, script_level, 1.0, MathRunStyle::upright())
        }
        "f" => layout_fraction(el, ctx, depth, script_level, budget),
        "sSup" => layout_sup(el, ctx, depth, script_level, budget),
        "sSub" => layout_sub(el, ctx, depth, script_level, budget),
        "sSubSup" => layout_subsup(el, ctx, depth, script_level, budget),
        "sPre" => layout_prescript(el, ctx, depth, script_level, budget),
        "rad" => layout_radical(el, ctx, depth, script_level, budget),
        "d" => layout_delimiter(el, ctx, depth, script_level, budget),
        "nary" => layout_nary(el, ctx, depth, script_level, budget),
        "m" => layout_matrix(el, ctx, depth, script_level, budget),
        "acc" => layout_accent(el, ctx, depth, script_level, budget),
        "bar" => layout_bar(el, ctx, depth, script_level, budget),
        "eqArr" => layout_eq_arr(el, ctx, depth, script_level, budget),
        "func" => layout_func(el, ctx, depth, script_level, budget),
        "limLow" => layout_lim(el, ctx, depth, script_level, budget, false),
        "limUpp" => layout_lim(el, ctx, depth, script_level, budget, true),
        "groupChr" => layout_group_chr(el, ctx, depth, script_level, budget),
        "borderBox" => layout_border_box(el, ctx, depth, script_level, budget),
        "phant" => {
            let mut sub = layout_child_e(el, ctx, depth, script_level, budget);
            sub.runs.clear();
            sub.rules.clear();
            sub.paths.clear();
            sub
        }
        "box" | "e" | "num" | "den" | "sup" | "sub" | "deg" | "fName" | "lim" | "oMath" => {
            layout_omml_children(el, ctx, depth, script_level, budget)
        }
        _ => layout_omml_children(el, ctx, depth, script_level, budget),
    }
}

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
    script: MathScriptKind,
}

impl MathRunStyle {
    const fn default_math() -> Self {
        Self {
            bold: false,
            italic: true,
            allow_base_italic: true,
            script: MathScriptKind::Default,
        }
    }

    const fn upright() -> Self {
        Self {
            bold: false,
            italic: false,
            allow_base_italic: false,
            script: MathScriptKind::Default,
        }
    }
}

fn parse_math_rpr_style(rpr: &OoxmlElement, style: &mut MathRunStyle) {
    if find_omml_child(rpr, "nor").is_some() {
        style.italic = false;
        style.allow_base_italic = false;
    }
    if let Some(scr) = find_omml_child(rpr, "scr").and_then(omml_val_attr) {
        match scr.trim() {
            "double-struck" => {
                style.script = MathScriptKind::DoubleStruck;
                style.bold = true;
                style.italic = false;
                style.allow_base_italic = false;
            }
            "script" => {
                style.script = MathScriptKind::Script;
                style.italic = true;
            }
            "sans-serif" => {
                style.script = MathScriptKind::SansSerif;
                style.italic = false;
                style.allow_base_italic = false;
            }
            "monospace" => {
                style.script = MathScriptKind::Monospace;
                style.italic = false;
                style.allow_base_italic = false;
            }
            "fraktur" => {
                style.script = MathScriptKind::Fraktur;
                style.italic = false;
                style.allow_base_italic = false;
            }
            _ => {}
        }
    }
    if let Some(sty) = find_omml_child(rpr, "sty").and_then(omml_val_attr) {
        match sty.trim() {
            "p" => {
                style.italic = false;
                style.allow_base_italic = false;
            }
            "b" => {
                style.bold = true;
                style.italic = false;
                style.allow_base_italic = false;
            }
            "i" => {
                style.italic = true;
            }
            "bi" => {
                style.bold = true;
                style.italic = true;
            }
            _ => {}
        }
    }
}

fn layout_math_run(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    script_level: usize,
) -> SubMathBox {
    let mut txt = String::new();
    let mut style = MathRunStyle::default_math();
    for child in &el.children {
        let OoxmlNode::Element(ce) = child else {
            continue;
        };
        match ce.local_name.as_ref() {
            "t" => txt.push_str(&collect_text_only(ce)),
            "rPr" => parse_math_rpr_style(ce, &mut style),
            _ => {}
        }
    }
    shape_math_text_box(&txt, ctx, script_level, 1.0, style)
}

fn layout_fraction(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let f_type = find_omml_child(el, "fPr")
        .and_then(|pr| find_omml_child(pr, "type"))
        .and_then(omml_val_attr)
        .unwrap_or("bar");

    let num = find_omml_child(el, "num")
        .map(|c| layout_omml_children(c, ctx, depth, script_level, budget))
        .unwrap_or_default();
    let den = find_omml_child(el, "den")
        .map(|c| layout_omml_children(c, ctx, depth, script_level, budget))
        .unwrap_or_default();

    if matches!(f_type, "lin" | "skw") {
        let slash = shape_math_text_box("/", ctx, script_level, 1.0, MathRunStyle::upright());
        let mut out = SubMathBox::default();
        let y_num = if f_type == "skw" { -0.22 * em } else { 0.0 };
        let y_den = if f_type == "skw" { 0.18 * em } else { 0.0 };
        let w_num = num.width;
        let w_slash = slash.width;
        let w_den = den.width;
        out.append_at(num, 0.0, y_num);
        out.append_at(slash, w_num, 0.0);
        out.append_at(den, w_num + w_slash, y_den);
        out.width = w_num + w_slash + w_den;
        return out;
    }

    let is_no_bar = f_type == "noBar";
    let axis_y = -0.26 * em;
    let bar_h = if is_no_bar {
        0.0
    } else {
        (0.055 * em).max(0.6)
    };
    let gap = if is_no_bar {
        (0.12 * em).max(1.0)
    } else {
        (0.14 * em).max(1.2)
    };
    let inner_w = num.width.max(den.width) + 2.0;

    let num_dx = 0.5 * (inner_w - num.width);
    let num_dy = axis_y - 0.5 * bar_h - gap - num.descent;
    let den_dx = 0.5 * (inner_w - den.width);
    let den_dy = axis_y + 0.5 * bar_h + gap + den.ascent;

    let mut out = SubMathBox {
        width: inner_w + 2.0,
        ascent: (0.8 * em).max(-(num_dy - num.ascent)),
        descent: (0.2 * em).max(den_dy + den.descent),
        ..SubMathBox::default()
    };
    out.append_at(num, 1.0 + num_dx, num_dy);
    out.append_at(den, 1.0 + den_dx, den_dy);
    if !is_no_bar {
        out.rules.push(Rect::new(
            1.0,
            axis_y - 0.5 * bar_h,
            1.0 + inner_w,
            axis_y + 0.5 * bar_h,
        ));
    }
    out
}

fn layout_sup(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let sup = find_omml_child(el, "sup")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();

    let shift_up = (0.42 * em).max(base.ascent - 0.45 * em).max(0.3 * em);
    let mut out = SubMathBox {
        width: base.width + sup.width + 0.6,
        ascent: base.ascent,
        descent: base.descent,
        ..SubMathBox::default()
    };
    let sup_x = base.width;
    out.append_at(base, 0.0, 0.0);
    out.append_at(sup, sup_x, -shift_up);
    out
}

fn layout_sub(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let sub = find_omml_child(el, "sub")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();

    let shift_dn = (0.25 * em).max(sub.ascent * 0.45);
    let mut out = SubMathBox {
        width: base.width + sub.width + 0.6,
        ascent: base.ascent,
        descent: base.descent,
        ..SubMathBox::default()
    };
    let sub_x = base.width;
    out.append_at(base, 0.0, 0.0);
    out.append_at(sub, sub_x, shift_dn);
    out
}

fn layout_subsup(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let sub = find_omml_child(el, "sub")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();
    let sup = find_omml_child(el, "sup")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();

    let (shift_up, shift_dn) = solve_subsup_offsets(em, base.ascent, &sub, &sup);
    let script_w = sub.width.max(sup.width);
    let mut out = SubMathBox {
        width: base.width + script_w + 0.6,
        ascent: base.ascent,
        descent: base.descent,
        ..SubMathBox::default()
    };
    let sx = base.width;
    out.append_at(base, 0.0, 0.0);
    out.append_at(sup, sx, -shift_up);
    out.append_at(sub, sx, shift_dn);
    out
}

fn layout_prescript(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let sub = find_omml_child(el, "sub")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();
    let sup = find_omml_child(el, "sup")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();

    let (shift_up, shift_dn) = solve_subsup_offsets(em, base.ascent, &sub, &sup);
    let script_w = sub.width.max(sup.width);
    let mut out = SubMathBox {
        width: script_w + base.width + 0.6,
        ascent: base.ascent,
        descent: base.descent,
        ..SubMathBox::default()
    };
    let sup_dx = script_w - sup.width;
    let sub_dx = script_w - sub.width;
    out.append_at(sup, sup_dx, -shift_up);
    out.append_at(sub, sub_dx, shift_dn);
    out.append_at(base, script_w, 0.0);
    out
}

fn solve_subsup_offsets(em: f64, base_asc: f64, sub: &SubMathBox, sup: &SubMathBox) -> (f64, f64) {
    let mut shift_up = (0.42 * em).max(base_asc - 0.45 * em);
    let mut shift_dn = (0.25 * em).max(sub.ascent * 0.45);
    let sup_bot = -shift_up + sup.descent;
    let sub_top = shift_dn - sub.ascent;
    let min_gap = 0.1 * em;
    if sup_bot + min_gap > sub_top {
        let extra = 0.5 * (sup_bot + min_gap - sub_top);
        shift_up += extra;
        shift_dn += extra;
    }
    (shift_up, shift_dn)
}

fn layout_radical(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let deg_hide = find_omml_child(el, "radPr")
        .and_then(|pr| find_omml_child(pr, "degHide"))
        .is_some_and(omml_on_off);
    let deg = if deg_hide {
        None
    } else {
        find_omml_child(el, "deg")
            .map(|d| layout_omml_children(d, ctx, depth, script_level + 1, budget))
            .filter(|d| d.width > 0.0 || !d.runs.is_empty())
    };
    let e = layout_child_e(el, ctx, depth, script_level, budget);

    let bar_h = (0.055 * em).max(0.6);
    let top_pad = (0.18 * em).max(1.5);
    let hook_w = (0.45 * em).max(4.0);
    let deg_w = deg.as_ref().map_or(0.0, |d| d.width);
    let rad_x = deg_w + hook_w;
    let top_y = -(e.ascent + top_pad);
    let bot_y = e.descent.max(0.1 * em);

    let mut path = BezPath::new();
    let mid_y = 0.45 * (top_y + bot_y);
    path.move_to((deg_w, mid_y));
    path.line_to((deg_w + 0.35 * hook_w, mid_y - 0.1 * em));
    path.line_to((deg_w + 0.65 * hook_w, bot_y));
    path.line_to((rad_x, top_y));
    path.line_to((rad_x + e.width + 2.0, top_y));

    let mut out = SubMathBox {
        width: rad_x + e.width + 2.5,
        ascent: (e.ascent + top_pad + bar_h).max(0.8 * em),
        descent: bot_y,
        ..SubMathBox::default()
    };
    out.paths.push(path);
    out.rules.push(Rect::new(
        rad_x,
        top_y,
        rad_x + e.width + 2.0,
        top_y + bar_h,
    ));
    if let Some(d_box) = deg {
        let deg_dy = -(0.5 * (e.ascent + top_pad)) - d_box.descent * 0.5;
        out.append_at(d_box, 0.0, deg_dy);
    }
    out.append_at(e, rad_x + 1.0, 0.0);
    out
}

fn layout_delimiter(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let pr = find_omml_child(el, "dPr");
    let beg_chr = pr
        .and_then(|p| find_omml_child(p, "begChr"))
        .and_then(omml_val_attr)
        .unwrap_or("(");
    let end_chr = pr
        .and_then(|p| find_omml_child(p, "endChr"))
        .and_then(omml_val_attr)
        .unwrap_or(")");
    let sep_chr = pr
        .and_then(|p| find_omml_child(p, "sepChr"))
        .and_then(omml_val_attr)
        .unwrap_or("|");

    let mut children = Vec::new();
    for ch in &el.children {
        if let OoxmlNode::Element(ce) = ch
            && ce.local_name.as_ref() == "e"
        {
            children.push(layout_omml_children(ce, ctx, depth, script_level, budget));
        }
    }
    let max_asc = children.iter().map(|c| c.ascent).fold(0.75 * em, f64::max);
    let max_desc = children.iter().map(|c| c.descent).fold(0.2 * em, f64::max);

    let mut inner = SubMathBox::default();
    let mut pen_x = 0.0_f64;
    for (idx, item) in children.into_iter().enumerate() {
        if idx > 0 && !sep_chr.is_empty() {
            let sep_w = emit_delimiter_glyph_or_path(
                sep_chr,
                &mut inner,
                ctx,
                DelimiterPlacement {
                    script_level,
                    x: pen_x,
                    asc: max_asc,
                    desc: max_desc,
                },
            );
            pen_x += sep_w;
        }
        let w = item.width;
        inner.append_at(item, pen_x, 0.0);
        pen_x += w;
    }

    let mut out = SubMathBox::default();
    let left_w = emit_delimiter_glyph_or_path(
        beg_chr,
        &mut out,
        ctx,
        DelimiterPlacement {
            script_level,
            x: 0.0,
            asc: max_asc,
            desc: max_desc,
        },
    );
    out.append_at(inner, left_w, 0.0);
    let inner_pad = if !beg_chr.is_empty() && !end_chr.is_empty() && max_asc + max_desc > 1.35 * em
    {
        0.5
    } else {
        0.0
    };
    let right_w = emit_delimiter_glyph_or_path(
        end_chr,
        &mut out,
        ctx,
        DelimiterPlacement {
            script_level,
            x: left_w + pen_x + inner_pad,
            asc: max_asc,
            desc: max_desc,
        },
    );
    out.width = left_w + pen_x + inner_pad + right_w;
    out.ascent = out.ascent.max(max_asc);
    out.descent = out.descent.max(max_desc);
    out
}

struct DelimiterPlacement {
    script_level: usize,
    x: f64,
    asc: f64,
    desc: f64,
}

fn emit_delimiter_glyph_or_path(
    delim: &str,
    out: &mut SubMathBox,
    ctx: OmmlLayoutContext<'_>,
    pos: DelimiterPlacement,
) -> f64 {
    if delim.is_empty() {
        return 0.0;
    }
    let (script_level, x, asc, desc) = (pos.script_level, pos.x, pos.asc, pos.desc);
    let em = em_for_level(ctx.base_style, script_level);
    let total_h = asc + desc;
    if total_h <= 1.35 * em {
        let box_d = shape_math_text_box(delim, ctx, script_level, 1.0, MathRunStyle::upright());
        let w = box_d.width;
        out.append_at(box_d, x, 0.0);
        return w;
    }
    let delim_w = (0.38 * em).max(4.0);
    let y0 = -asc;
    let y1 = desc;
    let mid_y = 0.5 * (y0 + y1);
    let mut path = BezPath::new();
    match delim {
        "(" => {
            path.move_to((x + delim_w, y0));
            path.quad_to((x + 0.1 * delim_w, mid_y), (x + delim_w, y1));
        }
        ")" => {
            path.move_to((x, y0));
            path.quad_to((x + 0.9 * delim_w, mid_y), (x, y1));
        }
        "[" => {
            path.move_to((x + delim_w, y0));
            path.line_to((x + 0.25 * delim_w, y0));
            path.line_to((x + 0.25 * delim_w, y1));
            path.line_to((x + delim_w, y1));
        }
        "]" => {
            path.move_to((x, y0));
            path.line_to((x + 0.75 * delim_w, y0));
            path.line_to((x + 0.75 * delim_w, y1));
            path.line_to((x, y1));
        }
        "{" => {
            path.move_to((x + delim_w, y0));
            path.line_to((x + 0.55 * delim_w, y0));
            path.line_to((x + 0.55 * delim_w, mid_y - 2.0));
            path.line_to((x + 0.1 * delim_w, mid_y));
            path.line_to((x + 0.55 * delim_w, mid_y + 2.0));
            path.line_to((x + 0.55 * delim_w, y1));
            path.line_to((x + delim_w, y1));
        }
        "}" => {
            path.move_to((x, y0));
            path.line_to((x + 0.45 * delim_w, y0));
            path.line_to((x + 0.45 * delim_w, mid_y - 2.0));
            path.line_to((x + 0.9 * delim_w, mid_y));
            path.line_to((x + 0.45 * delim_w, mid_y + 2.0));
            path.line_to((x + 0.45 * delim_w, y1));
            path.line_to((x, y1));
        }
        "‖" => {
            path.move_to((x + 0.3 * delim_w, y0));
            path.line_to((x + 0.3 * delim_w, y1));
            path.move_to((x + 0.7 * delim_w, y0));
            path.line_to((x + 0.7 * delim_w, y1));
        }
        "⟨" => {
            path.move_to((x + delim_w, y0));
            path.line_to((x + 0.2 * delim_w, mid_y));
            path.line_to((x + delim_w, y1));
        }
        "⟩" => {
            path.move_to((x, y0));
            path.line_to((x + 0.8 * delim_w, mid_y));
            path.line_to((x, y1));
        }
        _ => {
            path.move_to((x + 0.5 * delim_w, y0));
            path.line_to((x + 0.5 * delim_w, y1));
        }
    }
    out.paths.push(path);
    delim_w + 1.0
}

fn layout_nary(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let pr = find_omml_child(el, "naryPr");
    let chr = pr
        .and_then(|p| find_omml_child(p, "chr"))
        .and_then(omml_val_attr)
        .unwrap_or("∫");
    let lim_loc = pr
        .and_then(|p| find_omml_child(p, "limLoc"))
        .and_then(omml_val_attr)
        .unwrap_or("subSup");

    let op = shape_math_text_box(chr, ctx, script_level, 1.45, MathRunStyle::upright());
    let sub = find_omml_child(el, "sub")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();
    let sup = find_omml_child(el, "sup")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();
    let body = layout_child_e(el, ctx, depth, script_level, budget);

    let mut out = SubMathBox::default();
    let op_dy = 0.1 * em;
    let body_x = if lim_loc == "undOvr" {
        let col_w = op.width.max(sub.width).max(sup.width);
        let op_x = 0.5 * (col_w - op.width);
        let sup_x = 0.5 * (col_w - sup.width);
        let sub_x = 0.5 * (col_w - sub.width);
        let sup_dy = -(op.ascent - op_dy) - 0.15 * em - sup.descent;
        let sub_dy = (op.descent + op_dy) + 0.15 * em + sub.ascent;
        out.append_at(op, op_x, op_dy);
        out.append_at(sup, sup_x, sup_dy);
        out.append_at(sub, sub_x, sub_dy);
        col_w + 0.2 * em
    } else {
        let op_w = op.width;
        let script_w = sub.width.max(sup.width);
        let sup_dy = -(op.ascent * 0.55);
        let sub_dy = op.descent + 0.2 * em;
        out.append_at(op, 0.0, op_dy);
        out.append_at(sup, op_w, sup_dy);
        out.append_at(sub, op_w, sub_dy);
        op_w + script_w + 0.2 * em
    };
    let body_w = body.width;
    out.append_at(body, body_x, 0.0);
    out.width = body_x + body_w;
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatrixCellAlign {
    Left,
    Center,
    Right,
}

fn parse_matrix_col_aligns(el: &OoxmlElement, num_cols: usize) -> Vec<MatrixCellAlign> {
    let mut aligns = Vec::with_capacity(num_cols);
    let Some(mcs) = find_omml_child(el, "mPr").and_then(|pr| find_omml_child(pr, "mcs")) else {
        aligns.resize(num_cols, MatrixCellAlign::Center);
        return aligns;
    };
    for child in &mcs.children {
        let Some(mc) = child.as_element() else {
            continue;
        };
        if mc.local_name.as_ref() != "mc" {
            continue;
        }
        let mc_pr = find_omml_child(mc, "mcPr");
        let count = mc_pr
            .and_then(|p| find_omml_child(p, "count"))
            .and_then(omml_val_attr)
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .min(num_cols);
        let jc = mc_pr
            .and_then(|p| find_omml_child(p, "mcJc"))
            .and_then(omml_val_attr)
            .map(str::trim);
        let align = match jc {
            Some("left") => MatrixCellAlign::Left,
            Some("right") => MatrixCellAlign::Right,
            _ => MatrixCellAlign::Center,
        };
        for _ in 0..count {
            if aligns.len() >= num_cols {
                break;
            }
            aligns.push(align);
        }
    }
    while aligns.len() < num_cols {
        aligns.push(MatrixCellAlign::Center);
    }
    aligns
}

fn layout_matrix(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let mut rows: Vec<Vec<SubMathBox>> = Vec::new();
    for ch in &el.children {
        if let OoxmlNode::Element(mr) = ch
            && mr.local_name.as_ref() == "mr"
        {
            let mut row = Vec::new();
            for cell in &mr.children {
                if let OoxmlNode::Element(e_el) = cell
                    && e_el.local_name.as_ref() == "e"
                {
                    row.push(layout_omml_children(e_el, ctx, depth, script_level, budget));
                }
            }
            if !row.is_empty() {
                rows.push(row);
            }
        }
    }
    if rows.is_empty() {
        return SubMathBox::default();
    }

    let num_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let col_aligns = parse_matrix_col_aligns(el, num_cols);
    let mut col_w = vec![0.0_f64; num_cols];
    let mut row_asc = vec![0.6 * em; rows.len()];
    let mut row_desc = vec![0.2 * em; rows.len()];
    for (r_idx, row) in rows.iter().enumerate() {
        for (c_idx, cell) in row.iter().enumerate() {
            col_w[c_idx] = col_w[c_idx].max(cell.width);
            row_asc[r_idx] = row_asc[r_idx].max(cell.ascent);
            row_desc[r_idx] = row_desc[r_idx].max(cell.descent);
        }
    }

    let col_gap = (0.55 * em).max(4.0);
    let row_gap = (0.3 * em).max(2.5);
    let total_w: f64 = col_w.iter().sum::<f64>() + col_gap * num_cols.saturating_sub(1) as f64;
    let total_h: f64 = row_asc.iter().sum::<f64>()
        + row_desc.iter().sum::<f64>()
        + row_gap * rows.len().saturating_sub(1) as f64;

    let axis_y = -0.26 * em;
    let mut cur_y = axis_y - 0.5 * total_h;
    let mut out = SubMathBox {
        width: total_w,
        ascent: (0.5 * total_h - axis_y).max(0.75 * em),
        descent: (0.5 * total_h + axis_y).max(0.2 * em),
        ..SubMathBox::default()
    };
    for (r_idx, row) in rows.into_iter().enumerate() {
        let base_y = cur_y + row_asc[r_idx];
        let mut cur_x = 0.0_f64;
        for (c_idx, cell) in row.into_iter().enumerate() {
            let slack = col_w[c_idx] - cell.width;
            let cell_dx = match col_aligns[c_idx] {
                MatrixCellAlign::Left => cur_x,
                MatrixCellAlign::Center => cur_x + 0.5 * slack,
                MatrixCellAlign::Right => cur_x + slack,
            };
            out.append_at(cell, cell_dx, base_y);
            cur_x += col_w[c_idx] + col_gap;
        }
        cur_y += row_asc[r_idx] + row_desc[r_idx] + row_gap;
    }
    out
}

fn display_accent_glyph(chr: &str) -> &str {
    match chr {
        "\u{0302}" => "^",
        "\u{0303}" => "~",
        "\u{0304}" => "¯",
        "\u{20D7}" => "→",
        "\u{0307}" => "˙",
        "\u{0308}" => "¨",
        "\u{0301}" => "´",
        "\u{0300}" => "`",
        "\u{0306}" => "˘",
        "\u{030C}" => "ˇ",
        other => other,
    }
}

fn layout_accent(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let chr = find_omml_child(el, "accPr")
        .and_then(|p| find_omml_child(p, "chr"))
        .and_then(omml_val_attr)
        .unwrap_or("^");
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let acc = shape_math_text_box(
        display_accent_glyph(chr),
        ctx,
        script_level,
        0.85,
        MathRunStyle::upright(),
    );
    let w = base.width.max(acc.width);
    let base_dx = 0.5 * (w - base.width);
    let acc_dx = 0.5 * (w - acc.width);
    let acc_dy = -(base.ascent + 0.1 * em);
    let mut out = SubMathBox {
        width: w,
        ascent: base.ascent + 0.3 * em,
        descent: base.descent,
        ..SubMathBox::default()
    };
    out.append_at(base, base_dx, 0.0);
    out.append_at(acc, acc_dx, acc_dy);
    out
}

fn layout_bar(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let is_bot = find_omml_child(el, "barPr")
        .and_then(|p| find_omml_child(p, "pos"))
        .and_then(omml_val_attr)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("bot"));
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let bar_w = base.width.max(0.4 * em);
    let base_dx = 0.5 * (bar_w - base.width);
    let bar_h = (0.055 * em).max(0.6);
    let pad = (0.14 * em).max(1.2);
    let mut out = SubMathBox {
        width: bar_w,
        ascent: base.ascent,
        descent: base.descent,
        ..SubMathBox::default()
    };
    if is_bot {
        let y = base.descent + pad;
        out.rules.push(Rect::new(0.0, y, bar_w, y + bar_h));
        out.descent = (y + bar_h + 0.05 * em).max(base.descent);
    } else {
        let y = -(base.ascent + pad + bar_h);
        out.rules.push(Rect::new(0.0, y, bar_w, y + bar_h));
        out.ascent = (-y + 0.05 * em).max(base.ascent);
    }
    out.append_at(base, base_dx, 0.0);
    out
}

fn layout_eq_arr(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let mut rows = Vec::new();
    for ch in &el.children {
        if let OoxmlNode::Element(ce) = ch
            && ce.local_name.as_ref() == "e"
        {
            rows.push(layout_omml_children(ce, ctx, depth, script_level, budget));
        }
    }
    if rows.is_empty() {
        return SubMathBox::default();
    }
    let row_gap = (0.28 * em).max(2.0);
    let max_w = rows.iter().map(|r| r.width).fold(0.0_f64, f64::max);
    let total_h: f64 = rows
        .iter()
        .map(|r| r.ascent.max(0.6 * em) + r.descent.max(0.2 * em))
        .sum::<f64>()
        + row_gap * rows.len().saturating_sub(1) as f64;
    let axis_y = -0.26 * em;
    let mut cur_y = axis_y - 0.5 * total_h;
    let mut out = SubMathBox {
        width: max_w,
        ascent: (0.5 * total_h - axis_y).max(0.75 * em),
        descent: (0.5 * total_h + axis_y).max(0.2 * em),
        ..SubMathBox::default()
    };
    for row in rows {
        let r_asc = row.ascent.max(0.6 * em);
        let r_desc = row.descent.max(0.2 * em);
        out.append_at(row, 0.0, cur_y + r_asc);
        cur_y += r_asc + r_desc + row_gap;
    }
    out
}

fn layout_func(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let fname = find_omml_child(el, "fName")
        .map(|f| layout_omml_children(f, ctx, depth, script_level, budget))
        .unwrap_or_default();
    let arg = layout_child_e(el, ctx, depth, script_level, budget);
    let gap = 0.2 * em;
    let mut out = SubMathBox {
        width: fname.width + gap + arg.width,
        ..SubMathBox::default()
    };
    let arg_x = fname.width + gap;
    out.append_at(fname, 0.0, 0.0);
    out.append_at(arg, arg_x, 0.0);
    out
}

fn layout_lim(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
    upper: bool,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let lim = find_omml_child(el, "lim")
        .map(|l| layout_omml_children(l, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();
    let w = base.width.max(lim.width);
    let base_dx = 0.5 * (w - base.width);
    let lim_dx = 0.5 * (w - lim.width);
    let gap = 0.12 * em;
    let lim_dy = if upper {
        -(base.ascent + gap + lim.descent)
    } else {
        base.descent + gap + lim.ascent
    };
    let mut out = SubMathBox {
        width: w,
        ..SubMathBox::default()
    };
    out.append_at(base, base_dx, 0.0);
    out.append_at(lim, lim_dx, lim_dy);
    out
}

fn layout_group_chr(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let pr = find_omml_child(el, "groupChrPr");
    let is_top = pr
        .and_then(|p| find_omml_child(p, "pos"))
        .and_then(omml_val_attr)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("top"));
    let default_chr = if is_top { "\u{23DE}" } else { "\u{23DF}" };
    let chr = pr
        .and_then(|p| find_omml_child(p, "chr"))
        .and_then(omml_val_attr)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_chr);
    let vert_jc = pr
        .and_then(|p| find_omml_child(p, "vertJc"))
        .and_then(omml_val_attr)
        .map(str::trim);
    let align_delim_to_baseline = if is_top {
        vert_jc.is_some_and(|v| v.eq_ignore_ascii_case("top"))
    } else {
        vert_jc.is_some_and(|v| v.eq_ignore_ascii_case("bot"))
    };

    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let pad = (0.14 * em).max(1.2);
    let span_w = base.width.max(1.0 * em);
    let bar_h = (0.055 * em).max(0.6);
    let bracket_h = (0.28 * em).max(2.5);

    let custom_glyph = match chr {
        "\u{23DE}" | "\u{23DF}" | "\u{FE37}" | "\u{FE38}" | "{" | "}" | "\u{23B4}" | "\u{23B5}"
        | "[" | "]" | "\u{23DC}" | "\u{23DD}" | "(" | ")" | "_" | "\u{203E}" | "-" | "─" | "―" => {
            None
        }
        other => Some(shape_math_text_box(
            other,
            ctx,
            script_level,
            0.9,
            MathRunStyle::upright(),
        )),
    };

    let delim_h = match &custom_glyph {
        Some(g) => (g.ascent + g.descent).max(0.4 * em),
        None if matches!(chr, "_" | "\u{203E}" | "-" | "─" | "―") => bar_h,
        None => bracket_h,
    };

    let (base_dy, delim_top) = if is_top {
        if align_delim_to_baseline {
            let d_top = -0.5 * delim_h;
            let b_dy = 0.5 * delim_h + pad + base.ascent;
            (b_dy, d_top)
        } else {
            let d_top = -(base.ascent + pad + delim_h);
            (0.0, d_top)
        }
    } else if align_delim_to_baseline {
        let d_top = -0.5 * delim_h;
        let b_dy = -(base.descent + pad + 0.5 * delim_h);
        (b_dy, d_top)
    } else {
        let d_top = base.descent + pad;
        (0.0, d_top)
    };
    let delim_bot = delim_top + delim_h;

    let total_w = custom_glyph
        .as_ref()
        .map_or(span_w, |g| span_w.max(g.width));
    let base_dx = 0.5 * (total_w - base.width);
    let mut out = SubMathBox {
        width: total_w,
        ascent: base.ascent,
        descent: base.descent,
        ..SubMathBox::default()
    };
    out.append_at(base, base_dx, base_dy);

    if let Some(glyph_box) = custom_glyph {
        let g_dx = 0.5 * (total_w - glyph_box.width);
        let g_dy = delim_top + glyph_box.ascent;
        out.append_at(glyph_box, g_dx, g_dy);
    } else if matches!(chr, "_" | "\u{203E}" | "-" | "─" | "―") {
        out.rules
            .push(Rect::new(0.0, delim_top, total_w, delim_bot));
        out.ascent = out.ascent.max(-delim_top);
        out.descent = out.descent.max(delim_bot);
    } else {
        let path = build_group_chr_path(chr, is_top, total_w, delim_top, delim_bot, em);
        out.paths.push(path);
        out.ascent = out.ascent.max(-delim_top);
        out.descent = out.descent.max(delim_bot);
    }
    out
}

fn build_group_chr_path(
    chr: &str,
    is_top: bool,
    w: f64,
    delim_top: f64,
    delim_bot: f64,
    em: f64,
) -> BezPath {
    let mut path = BezPath::new();
    let mid_x = 0.5 * w;
    let arm_y = 0.5 * (delim_top + delim_bot);
    let tip = (0.16 * em).min(0.22 * w).max(0.5);
    match chr {
        "\u{23B4}" | "\u{23B5}" | "[" | "]" => {
            if is_top {
                path.move_to((0.0, delim_bot));
                path.line_to((0.0, delim_top));
                path.line_to((w, delim_top));
                path.line_to((w, delim_bot));
            } else {
                path.move_to((0.0, delim_top));
                path.line_to((0.0, delim_bot));
                path.line_to((w, delim_bot));
                path.line_to((w, delim_top));
            }
        }
        "\u{23DC}" | "\u{23DD}" | "(" | ")" => {
            if is_top {
                path.move_to((0.0, delim_bot));
                path.quad_to((mid_x, delim_top), (w, delim_bot));
            } else {
                path.move_to((0.0, delim_top));
                path.quad_to((mid_x, delim_bot), (w, delim_top));
            }
        }
        _ => {
            if is_top {
                path.move_to((0.0, delim_bot));
                path.quad_to((0.0, arm_y), (tip, arm_y));
                path.line_to(((mid_x - tip).max(tip), arm_y));
                path.quad_to((mid_x, arm_y), (mid_x, delim_top));
                path.quad_to((mid_x, arm_y), ((mid_x + tip).min(w - tip), arm_y));
                path.line_to(((w - tip).max(mid_x), arm_y));
                path.quad_to((w, arm_y), (w, delim_bot));
            } else {
                path.move_to((0.0, delim_top));
                path.quad_to((0.0, arm_y), (tip, arm_y));
                path.line_to(((mid_x - tip).max(tip), arm_y));
                path.quad_to((mid_x, arm_y), (mid_x, delim_bot));
                path.quad_to((mid_x, arm_y), ((mid_x + tip).min(w - tip), arm_y));
                path.line_to(((w - tip).max(mid_x), arm_y));
                path.quad_to((w, arm_y), (w, delim_top));
            }
        }
    }
    path
}

fn layout_border_box(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx.base_style, script_level);
    let inner = layout_child_e(el, ctx, depth, script_level, budget);
    let pad = 2.0;
    let t = (0.05 * em).max(0.6);
    let w = inner.width + 2.0 * pad;
    let top = -(inner.ascent + pad);
    let bot = inner.descent + pad;
    let mut out = SubMathBox {
        width: w,
        ascent: -top,
        descent: bot,
        ..SubMathBox::default()
    };
    out.rules.push(Rect::new(0.0, top, w, top + t));
    out.rules.push(Rect::new(0.0, bot - t, w, bot));
    out.rules.push(Rect::new(0.0, top, t, bot));
    out.rules.push(Rect::new(w - t, top, w, bot));
    out.append_at(inner, pad, 0.0);
    out
}

fn layout_child_e(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    find_omml_child(el, "e")
        .map(|e| layout_omml_children(e, ctx, depth, script_level, budget))
        .unwrap_or_default()
}

fn double_struck_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 4);
    for ch in text.chars() {
        let mapped = match ch {
            'C' => 'ℂ',
            'H' => 'ℍ',
            'N' => 'ℕ',
            'P' => 'ℙ',
            'Q' => 'ℚ',
            'R' => 'ℝ',
            'Z' => 'ℤ',
            'A'..='Z' => char::from_u32(0x1D538 + (ch as u32 - 'A' as u32)).unwrap_or(ch),
            'a'..='z' => char::from_u32(0x1D552 + (ch as u32 - 'a' as u32)).unwrap_or(ch),
            '0'..='9' => char::from_u32(0x1D7D8 + (ch as u32 - '0' as u32)).unwrap_or(ch),
            other => other,
        };
        out.push(mapped);
    }
    out
}

fn math_font_family_for_script(script: MathScriptKind) -> &'static str {
    match script {
        MathScriptKind::SansSerif => "Carlito",
        MathScriptKind::Monospace => "Liberation Mono",
        MathScriptKind::Default
        | MathScriptKind::DoubleStruck
        | MathScriptKind::Script
        | MathScriptKind::Fraktur => "Cambria Math",
    }
}

fn shape_math_text_box(
    text: &str,
    ctx: OmmlLayoutContext<'_>,
    script_level: usize,
    size_scale: f64,
    run_style: MathRunStyle,
) -> SubMathBox {
    if text.is_empty() {
        return SubMathBox::default();
    }
    let size = (font_size_for_level(ctx.base_style, script_level) * size_scale as f32).max(4.0);
    let primary_family = math_font_family_for_script(run_style.script);
    let spec = FontFallbackSpec {
        ascii: Some(primary_family),
        h_ansi: Some(primary_family),
        east_asia: ctx.base_style.font_family_east_asia.as_deref(),
        cs: Some("Calibri"),
        hint: None,
    };
    let opts = ShapingOptions {
        font_size_pt: f64::from(size),
        char_scale_pct: 100.0,
        tracking_pt: 0.0,
        optional_ligatures: false,
        kerning_min_pt: None,
        bold: run_style.bold || ctx.base_style.is_bold(),
        italic: run_style.italic || (run_style.allow_base_italic && ctx.base_style.is_italic()),
        small_caps: false,
        ..ShapingOptions::default()
    };

    let shaped = if run_style.script == MathScriptKind::DoubleStruck {
        let bb_text = double_struck_text(text);
        match ctx
            .measurer
            .shape_text(&bb_text, &spec, false, Script::Common, &opts)
        {
            Ok(s) if !s.glyphs.is_empty() && s.glyphs.iter().all(|g| g.glyph_id != 0) => s,
            _ => match ctx
                .measurer
                .shape_text(text, &spec, false, Script::Common, &opts)
            {
                Ok(s) => s,
                Err(_) => return leaf_placeholder_box(size),
            },
        }
    } else {
        match ctx
            .measurer
            .shape_text(text, &spec, false, Script::Common, &opts)
        {
            Ok(s) => s,
            Err(_) => return leaf_placeholder_box(size),
        }
    };

    let mut pen_x = 0.0_f64;
    let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
    for g in &shaped.glyphs {
        glyphs.push(GlyphPositionSlot {
            glyph_id: g.glyph_id,
            cluster_utf16: ctx.utf16_offset,
            x_pt: (pen_x + g.x_offset_pt) as f32,
            y_pt: g.y_offset_pt as f32,
            advance_pt: g.x_advance_pt as f32,
            utf16_len: 0,
        });
        pen_x += g.x_advance_pt;
    }
    let width = if glyphs.is_empty() {
        shaped.width_pt
    } else {
        pen_x
    };
    let ascent = shaped.ascent_pt.max(0.7 * f64::from(size));
    let descent = shaped.descent_pt.max(0.18 * f64::from(size));
    let color = ctx.base_style.color.unwrap_or(RgbColor::new(0, 0, 0));

    let run = PositionedRun {
        part_id: ctx.part_id.clone(),
        paragraph_id: ctx.paragraph_id,
        utf16_start: ctx.utf16_offset,
        utf16_len: 0,
        is_rtl: false,
        x_pt: 0.0,
        baseline_y_pt: 0.0,
        width_pt: width,
        ascent_pt: ascent,
        descent_pt: descent,
        font_key: shaped.font_key,
        font_size_pt: size,
        synthesis: shaped.synthesis,
        color,
        underline: UnderlineStyle::None,
        underline_color: None,
        strike: false,
        double_strike: false,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: None,
        glyphs: Arc::from(glyphs),
        extras: PositionedRunExtras::pack(
            ctx.base_style.variations().map(|v| Arc::new(v.to_vec())),
            None,
            ctx.base_style.text_effects_arc(),
        ),
        vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: ctx.base_style.legacy_effects(),
    };

    SubMathBox {
        width,
        ascent,
        descent,
        runs: vec![run],
        rules: Vec::new(),
        paths: Vec::new(),
    }
}

fn font_size_for_level(style: &ResolvedRunStyle, script_level: usize) -> f32 {
    let base = style.font_size_pt.max(1.0);
    let scale = match script_level {
        0 => 1.0,
        1 => 0.70,
        _ => 0.55,
    };
    (base * scale).max(4.0)
}

fn em_for_level(style: &ResolvedRunStyle, script_level: usize) -> f64 {
    f64::from(font_size_for_level(style, script_level))
}

fn leaf_placeholder_box(font_size_pt: f32) -> SubMathBox {
    let em = f64::from(font_size_pt);
    SubMathBox {
        width: 0.5 * em,
        ascent: 0.7 * em,
        descent: 0.2 * em,
        runs: Vec::new(),
        rules: Vec::new(),
        paths: Vec::new(),
    }
}

fn parse_omath_para_align(root: &OoxmlElement) -> OmmlParaAlign {
    let jc = find_omml_child(root, "oMathParaPr")
        .and_then(|pr| find_omml_child(pr, "jc"))
        .and_then(omml_val_attr);
    match jc {
        Some("left") => OmmlParaAlign::Left,
        Some("right") => OmmlParaAlign::Right,
        _ => OmmlParaAlign::Center,
    }
}

fn is_omml_property_tag(local: &str) -> bool {
    matches!(
        local,
        "oMathParaPr"
            | "rPr"
            | "fPr"
            | "sSupPr"
            | "sSubPr"
            | "sSubSupPr"
            | "sPrePr"
            | "radPr"
            | "dPr"
            | "naryPr"
            | "mPr"
            | "accPr"
            | "barPr"
            | "eqArrPr"
            | "funcPr"
            | "limLowPr"
            | "limUppPr"
            | "groupChrPr"
            | "borderBoxPr"
            | "boxPr"
            | "phantPr"
            | "ctrlPr"
    )
}

fn find_omml_child<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    el.children.iter().find_map(|c| match c {
        OoxmlNode::Element(ce) if ce.local_name.as_ref() == local => Some(ce.as_ref()),
        _ => None,
    })
}

fn omml_val_attr(el: &OoxmlElement) -> Option<&str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "val")
        .map(|a| a.value.as_ref())
}

fn omml_on_off(el: &OoxmlElement) -> bool {
    match omml_val_attr(el).map(str::trim) {
        None => true,
        Some(v) => {
            v.eq_ignore_ascii_case("1")
                || v.eq_ignore_ascii_case("true")
                || v.eq_ignore_ascii_case("on")
        }
    }
}

fn collect_text_only(el: &OoxmlElement) -> String {
    let mut out = String::new();
    for ch in &el.children {
        if let OoxmlNode::Text(t) = ch {
            out.push_str(&t.value);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rocx_contracts::{NodeId, PartId};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_store::{
        NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlText, PrefixTag, XmlNamespace,
    };

    use super::{
        OmmlLayoutContext, OmmlParaAlign, is_omml_root, layout_omml_root, shift_math_layout_box,
    };
    use crate::cascade::ResolvedRunStyle;
    use crate::limits::{MAX_MATH_DEPTH, MAX_MATH_NODES};

    fn omml_attr(name: &str, value: &str) -> OoxmlAttribute {
        OoxmlAttribute {
            namespace: XmlNamespace::Omml,
            local_name: Arc::from(name),
            prefix: Some(Arc::from("m")),
            value: Box::from(value),
        }
    }

    fn omml_el(local: &str, attrs: Vec<OoxmlAttribute>, children: Vec<OoxmlNode>) -> OoxmlElement {
        OoxmlElement {
            id: NodeId(1),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::M,
            namespace: XmlNamespace::Omml,
            local_name: Arc::from(local),
            meta: None,
            attributes: attrs.into_boxed_slice(),
            children: children.into_boxed_slice(),
        }
    }

    fn omml_node(local: &str, attrs: Vec<OoxmlAttribute>, children: Vec<OoxmlNode>) -> OoxmlNode {
        OoxmlNode::Element(Arc::new(omml_el(local, attrs, children)))
    }

    fn math_run(text: &str, plain: bool) -> OoxmlNode {
        let t_node = OoxmlNode::Element(Arc::new(omml_el(
            "t",
            Vec::new(),
            vec![OoxmlNode::Text(Arc::new(OoxmlText {
                id: NodeId(2),
                value: Box::from(text),
            }))],
        )));
        let mut children = Vec::new();
        if plain {
            children.push(omml_node(
                "rPr",
                Vec::new(),
                vec![omml_node("sty", vec![omml_attr("val", "p")], Vec::new())],
            ));
        }
        children.push(t_node);
        omml_node("r", Vec::new(), children)
    }

    fn e_box(children: Vec<OoxmlNode>) -> OoxmlNode {
        omml_node("e", Vec::new(), children)
    }

    fn test_measurer() -> ShapedTextMeasurer {
        let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        ShapedTextMeasurer::new(reg)
    }

    #[test]
    fn root_detection_and_para_alignment_variants() {
        let m_root = omml_el("oMath", Vec::new(), vec![math_run("x", false)]);
        let para_right = omml_el(
            "oMathPara",
            Vec::new(),
            vec![
                omml_node(
                    "oMathParaPr",
                    Vec::new(),
                    vec![omml_node("jc", vec![omml_attr("val", "right")], Vec::new())],
                ),
                OoxmlNode::Element(Arc::new(m_root.clone())),
            ],
        );
        let non_math = OoxmlElement {
            namespace: XmlNamespace::Wml,
            prefix_tag: PrefixTag::W,
            ..m_root.clone()
        };
        assert!(is_omml_root(&m_root));
        assert!(is_omml_root(&para_right));
        assert!(!is_omml_root(&non_math));

        let measurer = test_measurer();
        let style = ResolvedRunStyle::default();
        let part = PartId::new("word/document.xml").unwrap();
        let ctx = OmmlLayoutContext {
            part_id: &part,
            paragraph_id: NodeId(10),
            utf16_offset: 3,
            base_style: &style,
            measurer: &measurer,
        };

        let inline_res = layout_omml_root(&m_root, ctx);
        assert_eq!(inline_res.align, OmmlParaAlign::Left);
        assert!(inline_res.math.rect.width() > 0.0);

        let mut para_res = layout_omml_root(&para_right, ctx);
        assert_eq!(para_res.align, OmmlParaAlign::Right);
        let orig_x0 = para_res.math.rect.x0;
        let orig_base_y = para_res.math.baseline_y_pt;
        shift_math_layout_box(&mut para_res.math, 0.0, 0.0);
        assert_eq!(para_res.math.rect.x0, orig_x0);
        shift_math_layout_box(&mut para_res.math, 12.0, 8.0);
        assert!((para_res.math.rect.x0 - (orig_x0 + 12.0)).abs() < 1e-6);
        assert!((para_res.math.baseline_y_pt - (orig_base_y + 8.0)).abs() < 1e-6);
    }

    #[test]
    fn fraction_script_and_radical_variants_lay_out_rules_and_paths() {
        let measurer = test_measurer();
        let style = ResolvedRunStyle::default();
        let part = PartId::new("word/document.xml").unwrap();
        let ctx = OmmlLayoutContext {
            part_id: &part,
            paragraph_id: NodeId(11),
            utf16_offset: 0,
            base_style: &style,
            measurer: &measurer,
        };

        let make_frac = |ftype: &str| {
            omml_node(
                "f",
                Vec::new(),
                vec![
                    omml_node(
                        "fPr",
                        Vec::new(),
                        vec![omml_node("type", vec![omml_attr("val", ftype)], Vec::new())],
                    ),
                    omml_node("num", Vec::new(), vec![math_run("a+b", false)]),
                    omml_node("den", Vec::new(), vec![math_run("c", true)]),
                ],
            )
        };
        let root_frac = omml_el(
            "oMath",
            Vec::new(),
            vec![
                make_frac("bar"),
                make_frac("noBar"),
                make_frac("skw"),
                make_frac("lin"),
            ],
        );
        let frac_res = layout_omml_root(&root_frac, ctx);
        // Only "bar" emits a fraction rule; noBar/skw/lin emit 0 rules.
        assert_eq!(frac_res.math.rules.len(), 1);
        assert!(frac_res.math.runs.len() >= 4);

        let scripts_root = omml_el(
            "oMath",
            Vec::new(),
            vec![
                omml_node(
                    "sSup",
                    Vec::new(),
                    vec![
                        e_box(vec![math_run("x", false)]),
                        omml_node("sup", Vec::new(), vec![math_run("2", false)]),
                    ],
                ),
                omml_node(
                    "sSub",
                    Vec::new(),
                    vec![
                        e_box(vec![math_run("y", false)]),
                        omml_node("sub", Vec::new(), vec![math_run("i", false)]),
                    ],
                ),
                omml_node(
                    "sSubSup",
                    Vec::new(),
                    vec![
                        e_box(vec![math_run("z", false)]),
                        omml_node("sub", Vec::new(), vec![math_run("0", false)]),
                        omml_node("sup", Vec::new(), vec![math_run("n", false)]),
                    ],
                ),
                omml_node(
                    "sPre",
                    Vec::new(),
                    vec![
                        omml_node("sub", Vec::new(), vec![math_run("k", false)]),
                        omml_node("sup", Vec::new(), vec![math_run("m", false)]),
                        e_box(vec![math_run("F", false)]),
                    ],
                ),
                omml_node(
                    "rad",
                    Vec::new(),
                    vec![
                        omml_node("deg", Vec::new(), vec![math_run("3", false)]),
                        e_box(vec![math_run("x", false)]),
                    ],
                ),
                omml_node(
                    "rad",
                    Vec::new(),
                    vec![
                        omml_node(
                            "radPr",
                            Vec::new(),
                            vec![omml_node(
                                "degHide",
                                vec![omml_attr("val", "1")],
                                Vec::new(),
                            )],
                        ),
                        omml_node("deg", Vec::new(), vec![math_run("9", false)]),
                        e_box(vec![math_run("y", false)]),
                    ],
                ),
            ],
        );
        let script_res = layout_omml_root(&scripts_root, ctx);
        assert_eq!(script_res.math.paths.len(), 2);
        assert_eq!(script_res.math.rules.len(), 2);
        assert!(script_res.math.rect.height() > 10.0);
    }

    #[test]
    fn delimiters_nary_matrix_group_chr_and_bounds_cover_all_branches() {
        let measurer = test_measurer();
        let style = ResolvedRunStyle::default();
        let part = PartId::new("word/document.xml").unwrap();
        let ctx = OmmlLayoutContext {
            part_id: &part,
            paragraph_id: NodeId(12),
            utf16_offset: 0,
            base_style: &style,
            measurer: &measurer,
        };

        // Tall delimiter containing stacked fraction exercises stretched path branches for [, ], {, }, (, ), |.
        let tall_frac = omml_node(
            "f",
            Vec::new(),
            vec![
                omml_node("num", Vec::new(), vec![math_run("1", false)]),
                omml_node("den", Vec::new(), vec![math_run("2", false)]),
            ],
        );
        let mut delims = Vec::new();
        for (beg, end_c) in [("(", ")"), ("[", "]"), ("{", "}"), ("|", "<")] {
            delims.push(omml_node(
                "d",
                Vec::new(),
                vec![
                    omml_node(
                        "dPr",
                        Vec::new(),
                        vec![
                            omml_node("begChr", vec![omml_attr("val", beg)], Vec::new()),
                            omml_node("endChr", vec![omml_attr("val", end_c)], Vec::new()),
                            omml_node("sepChr", vec![omml_attr("val", "|")], Vec::new()),
                        ],
                    ),
                    e_box(vec![tall_frac.clone()]),
                    e_box(vec![tall_frac.clone()]),
                ],
            ));
        }
        delims.push(omml_node(
            "nary",
            Vec::new(),
            vec![
                omml_node(
                    "naryPr",
                    Vec::new(),
                    vec![
                        omml_node("chr", vec![omml_attr("val", "∑")], Vec::new()),
                        omml_node("limLoc", vec![omml_attr("val", "undOvr")], Vec::new()),
                    ],
                ),
                omml_node("sub", Vec::new(), vec![math_run("i=1", false)]),
                omml_node("sup", Vec::new(), vec![math_run("N", false)]),
                e_box(vec![math_run("i", false)]),
            ],
        ));
        delims.push(omml_node(
            "nary",
            Vec::new(),
            vec![
                omml_node("sub", Vec::new(), vec![math_run("0", false)]),
                omml_node("sup", Vec::new(), vec![math_run("1", false)]),
                e_box(vec![math_run("dx", false)]),
            ],
        ));
        delims.push(omml_node(
            "m",
            Vec::new(),
            vec![
                omml_node(
                    "mr",
                    Vec::new(),
                    vec![
                        e_box(vec![math_run("1", false)]),
                        e_box(vec![math_run("0", false)]),
                    ],
                ),
                omml_node(
                    "mr",
                    Vec::new(),
                    vec![
                        e_box(vec![math_run("0", false)]),
                        e_box(vec![math_run("1", false)]),
                    ],
                ),
            ],
        ));
        delims.push(omml_node("m", Vec::new(), Vec::new()));
        delims.push(omml_node(
            "acc",
            Vec::new(),
            vec![e_box(vec![math_run("v", false)])],
        ));
        delims.push(omml_node(
            "bar",
            Vec::new(),
            vec![
                omml_node(
                    "barPr",
                    Vec::new(),
                    vec![omml_node("pos", vec![omml_attr("val", "bot")], Vec::new())],
                ),
                e_box(vec![math_run("u", false)]),
            ],
        ));
        delims.push(omml_node(
            "bar",
            Vec::new(),
            vec![e_box(vec![math_run("w", false)])],
        ));
        delims.push(omml_node(
            "eqArr",
            Vec::new(),
            vec![
                e_box(vec![math_run("a=1", false)]),
                e_box(vec![math_run("b=2", false)]),
            ],
        ));
        delims.push(omml_node(
            "func",
            Vec::new(),
            vec![
                omml_node("fName", Vec::new(), vec![math_run("sin", true)]),
                e_box(vec![math_run("t", false)]),
            ],
        ));
        delims.push(omml_node(
            "limLow",
            Vec::new(),
            vec![
                e_box(vec![math_run("lim", true)]),
                omml_node("lim", Vec::new(), vec![math_run("x→0", false)]),
            ],
        ));
        delims.push(omml_node(
            "limUpp",
            Vec::new(),
            vec![
                e_box(vec![math_run("op", true)]),
                omml_node("lim", Vec::new(), vec![math_run("*", false)]),
            ],
        ));
        for (pos, vert, chr) in [
            ("top", "top", "\u{23DE}"),
            ("bot", "bot", "["),
            ("top", "base", "("),
            ("bot", "base", "_"),
            ("bot", "base", "~"),
        ] {
            delims.push(omml_node(
                "groupChr",
                Vec::new(),
                vec![
                    omml_node(
                        "groupChrPr",
                        Vec::new(),
                        vec![
                            omml_node("pos", vec![omml_attr("val", pos)], Vec::new()),
                            omml_node("vertJc", vec![omml_attr("val", vert)], Vec::new()),
                            omml_node("chr", vec![omml_attr("val", chr)], Vec::new()),
                        ],
                    ),
                    e_box(vec![math_run("ab", false)]),
                ],
            ));
        }
        delims.push(omml_node(
            "borderBox",
            Vec::new(),
            vec![e_box(vec![math_run("M", false)])],
        ));
        delims.push(omml_node(
            "phant",
            Vec::new(),
            vec![e_box(vec![math_run("hide", false)])],
        ));
        delims.push(omml_node(
            "box",
            Vec::new(),
            vec![e_box(vec![math_run("b", false)])],
        ));

        let complex_root = omml_el("oMath", Vec::new(), delims);
        let res = layout_omml_root(&complex_root, ctx);
        assert!(res.math.paths.len() >= 10);
        assert!(res.math.rules.len() >= 7);
        assert!(res.math.rect.width() > 50.0);

        // Exceeding MAX_MATH_DEPTH returns bounded placeholder instead of overflowing stack.
        let mut deep = math_run("deep", false);
        for _ in 0..=MAX_MATH_DEPTH {
            deep = omml_node("box", Vec::new(), vec![deep]);
        }
        let deep_root = omml_el("oMath", Vec::new(), vec![deep]);
        let deep_res = layout_omml_root(&deep_root, ctx);
        assert!(deep_res.math.rect.width() >= 1.0);

        // Exceeding MAX_MATH_NODES caps visited nodes cleanly.
        let many: Vec<OoxmlNode> = (0..=MAX_MATH_NODES).map(|_| math_run("a", false)).collect();
        let wide_root = omml_el("oMath", Vec::new(), many);
        let wide_res = layout_omml_root(&wide_root, ctx);
        assert!(wide_res.math.rect.width() > 0.0);
    }

    #[test]
    fn latex_omml_layout_and_equation_rendering() {
        use rocx_store::{NodeIdAllocator, latex_omml::latex_to_omml};

        let measurer = test_measurer();
        let style = ResolvedRunStyle::default();
        let part = PartId::new("word/document.xml").unwrap();
        let ctx = OmmlLayoutContext {
            part_id: &part,
            paragraph_id: NodeId(99),
            utf16_offset: 0,
            base_style: &style,
            measurer: &measurer,
        };
        let mut alloc = NodeIdAllocator::new();

        // 1. \binom{n}{k}: no fraction bar rule, two stretched parentheses paths.
        let binom_el = latex_to_omml(r"\binom{n}{k}", false, &mut alloc).expect("binom");
        let binom_res = layout_omml_root(&binom_el, ctx);
        assert_eq!(binom_res.math.rules.len(), 0);
        assert_eq!(binom_res.math.paths.len(), 2);
        assert!(binom_res.math.rect.height() > 14.0);

        // 2. Single-sided cases: only left stretched brace (1 path), zero right delimiter path.
        let cases_el = latex_to_omml(
            r"\begin{cases} x^2 & x \geq 0 \\ -x & x < 0 \end{cases}",
            true,
            &mut alloc,
        )
        .expect("cases");
        let cases_res = layout_omml_root(&cases_el, ctx);
        assert_eq!(cases_res.math.paths.len(), 1);
        assert!(cases_res.math.runs.len() >= 4);

        // 3. <m:bar>, <m:groupChr>, and <m:rPr> bold/blackboard styling.
        let styled_el = latex_to_omml(
            r"\overline{x} + \underline{y} + \overbrace{a+b} + \underbrace{c+d} + \mathbf{v} + \mathbb{R}",
            false,
            &mut alloc,
        )
        .expect("styled");
        let styled_res = layout_omml_root(&styled_el, ctx);
        assert!(styled_res.math.rules.len() >= 2);
        assert!(styled_res.math.paths.len() >= 2);
        assert!(styled_res.math.runs.len() >= 4);
        let distinct_font_keys: std::collections::BTreeSet<_> =
            styled_res.math.runs.iter().map(|r| r.font_key).collect();
        assert!(
            distinct_font_keys.len() >= 2,
            "bold/blackboard runs should select distinct font face from italic default"
        );
    }
}
