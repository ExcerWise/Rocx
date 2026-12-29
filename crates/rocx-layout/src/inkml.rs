//! Bounded offline InkML (`<inkml:ink>`) trace and brush parser.

use std::collections::BTreeMap;

use rocx_store::{OoxmlElement, OoxmlNode};

use crate::limits::{
    MAX_DRAWING_EXTENT_PT, MAX_INK_POINTS, MAX_INK_STROKES, MAX_INK_XML_BYTES, MAX_INK_XML_NODES,
};
use crate::model::InkStroke;
use crate::theme::RgbColor;

const HIMETRIC_TO_PT: f64 = 72.0 / 2540.0;

#[derive(Debug, Clone)]
pub(crate) struct ParsedInkml {
    pub strokes: Vec<InkStroke>,
    pub width_pt: f64,
    pub height_pt: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InkUnit {
    Pt,
    Px,
    Himetric,
    Mm,
    Cm,
    Inch,
    Dev,
}

impl InkUnit {
    fn parse(raw: Option<&str>) -> Self {
        match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("himetric" | "0.01mm") => Self::Himetric,
            Some("mm") => Self::Mm,
            Some("cm") => Self::Cm,
            Some("in" | "inch" | "inches") => Self::Inch,
            Some("px") => Self::Px,
            Some("dev") => Self::Dev,
            _ => Self::Pt,
        }
    }

    fn to_pt_factor(self) -> f64 {
        match self {
            Self::Pt | Self::Dev => 1.0,
            Self::Px => 72.0 / 96.0,
            Self::Himetric => HIMETRIC_TO_PT,
            Self::Mm => 72.0 / 25.4,
            Self::Cm => 72.0 / 2.54,
            Self::Inch => 72.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TraceFormatSpec {
    x_idx: usize,
    y_idx: usize,
    x_unit: InkUnit,
    y_unit: InkUnit,
}

impl Default for TraceFormatSpec {
    fn default() -> Self {
        Self {
            x_idx: 0,
            y_idx: 1,
            x_unit: InkUnit::Pt,
            y_unit: InkUnit::Pt,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct InkBrushSpec {
    color: RgbColor,
    width_pt: f64,
    alpha: f32,
}

impl Default for InkBrushSpec {
    fn default() -> Self {
        Self {
            color: RgbColor::new(0, 0, 0),
            width_pt: 2.0,
            alpha: 1.0,
        }
    }
}

#[derive(Default)]
struct InkRegistry {
    formats: BTreeMap<String, TraceFormatSpec>,
    brushes: BTreeMap<String, InkBrushSpec>,
    default_format: TraceFormatSpec,
    default_brush: InkBrushSpec,
}

struct InkCollector {
    reg: InkRegistry,
    strokes: Vec<InkStroke>,
    total_points: usize,
    saw_dev_units: bool,
}

impl InkCollector {
    fn new() -> Self {
        Self {
            reg: InkRegistry::default(),
            strokes: Vec::new(),
            total_points: 0,
            saw_dev_units: false,
        }
    }

    fn finish(mut self, extent_pt: Option<(f64, f64)>) -> Option<ParsedInkml> {
        if self.strokes.is_empty() {
            return None;
        }
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        );
        let mut max_w = 1.0_f64;
        for stroke in &self.strokes {
            max_w = max_w.max(stroke.width_pt);
            for &(x, y) in &stroke.points_pt {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
        if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
            return None;
        }

        let (box_w, box_h) = if let Some((ew, eh)) = extent_pt
            && ew.is_finite()
            && eh.is_finite()
            && ew > 0.0
            && eh > 0.0
        {
            (
                ew.clamp(1.0, MAX_DRAWING_EXTENT_PT),
                eh.clamp(1.0, MAX_DRAWING_EXTENT_PT),
            )
        } else {
            let pad = max_w.clamp(1.0, 24.0);
            (
                ((max_x - min_x) + pad * 2.0).clamp(1.0, MAX_DRAWING_EXTENT_PT),
                ((max_y - min_y) + pad * 2.0).clamp(1.0, MAX_DRAWING_EXTENT_PT),
            )
        };

        let needs_fit = extent_pt.is_none()
            || self.saw_dev_units
            || min_x < 0.0
            || min_y < 0.0
            || max_x > box_w * 1.05
            || max_y > box_h * 1.05;
        if needs_fit {
            let pad = (max_w * 0.5).min(box_w * 0.1).min(box_h * 0.1);
            let span_x = (max_x - min_x).max(1e-6);
            let span_y = (max_y - min_y).max(1e-6);
            let avail_w = (box_w - pad * 2.0).max(1.0);
            let avail_h = (box_h - pad * 2.0).max(1.0);
            let scale = if extent_pt.is_none() {
                1.0
            } else {
                (avail_w / span_x).min(avail_h / span_y)
            };
            let base_x = if extent_pt.is_none() {
                max_w.clamp(1.0, 24.0)
            } else {
                pad + (avail_w - span_x * scale) * 0.5
            };
            let base_y = if extent_pt.is_none() {
                max_w.clamp(1.0, 24.0)
            } else {
                pad + (avail_h - span_y * scale) * 0.5
            };
            for stroke in &mut self.strokes {
                for pt in &mut stroke.points_pt {
                    pt.0 = (pt.0 - min_x) * scale + base_x;
                    pt.1 = (pt.1 - min_y) * scale + base_y;
                }
            }
        }

        Some(ParsedInkml {
            strokes: self.strokes,
            width_pt: box_w,
            height_pt: box_h,
        })
    }
}

/// Lightweight unified XML cursor supporting both [`OoxmlElement`] and [`usvg::roxmltree::Node`].
#[derive(Clone, Copy)]
enum InkNode<'a> {
    Ooxml(&'a OoxmlElement),
    Roxml(usvg::roxmltree::Node<'a, 'a>),
}

impl<'a> InkNode<'a> {
    fn local_name(self) -> &'a str {
        match self {
            Self::Ooxml(el) => el.local_name.as_ref(),
            Self::Roxml(node) => node.tag_name().name(),
        }
    }

    fn attr(self, local: &str) -> Option<&'a str> {
        match self {
            Self::Ooxml(el) => el
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == local)
                .map(|a| a.value.as_ref()),
            Self::Roxml(node) => node
                .attributes()
                .find(|a| a.name() == local)
                .map(|a| a.value()),
        }
    }

    fn child_elements(self) -> Vec<InkNode<'a>> {
        match self {
            Self::Ooxml(el) => el
                .children
                .iter()
                .filter_map(|c| match c {
                    OoxmlNode::Element(ce) => Some(Self::Ooxml(ce.as_ref())),
                    _ => None,
                })
                .collect(),
            Self::Roxml(node) => node
                .children()
                .filter(|c| c.is_element())
                .map(Self::Roxml)
                .collect(),
        }
    }

    fn text_content(self) -> String {
        match self {
            Self::Ooxml(el) => {
                let mut buf = String::new();
                for c in &el.children {
                    if let OoxmlNode::Text(t) = c {
                        buf.push_str(&t.value);
                    }
                }
                buf
            }
            Self::Roxml(node) => {
                let mut buf = String::new();
                for c in node.children() {
                    if let Some(t) = c.text() {
                        buf.push_str(t);
                    }
                }
                buf
            }
        }
    }
}

/// Parses an inline `<inkml:ink>` [`OoxmlElement`] into bounded [`InkStroke`]s.
pub(crate) fn parse_inkml_from_element(
    ink_el: &OoxmlElement,
    extent_pt: Option<(f64, f64)>,
) -> Option<ParsedInkml> {
    parse_ink_node(InkNode::Ooxml(ink_el), extent_pt)
}

/// Parses raw XML bytes from an embedded `word/ink/ink*.xml` part into bounded [`InkStroke`]s.
pub(crate) fn parse_inkml_from_xml_bytes(
    bytes: &[u8],
    extent_pt: Option<(f64, f64)>,
) -> Option<ParsedInkml> {
    if bytes.is_empty() || bytes.len() > MAX_INK_XML_BYTES {
        return None;
    }
    let raw = std::str::from_utf8(bytes).ok()?;
    let trimmed = raw.trim_start_matches('\u{FEFF}');
    let opts = usvg::roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_INK_XML_NODES,
        ..usvg::roxmltree::ParsingOptions::default()
    };
    let doc = usvg::roxmltree::Document::parse_with_options(trimmed, opts).ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "ink" {
        return None;
    }
    parse_ink_node(InkNode::Roxml(root), extent_pt)
}

fn parse_ink_node(root: InkNode<'_>, extent_pt: Option<(f64, f64)>) -> Option<ParsedInkml> {
    let mut collector = InkCollector::new();
    collect_definitions(root, &mut collector.reg, 0);
    let init_fmt = collector.reg.default_format;
    let init_brush = collector.reg.default_brush;
    walk_ink_children(root, init_fmt, init_brush, &mut collector, 0);
    collector.finish(extent_pt)
}

fn strip_ref_hash(val: &str) -> &str {
    val.trim().trim_start_matches('#')
}

fn collect_definitions(node: InkNode<'_>, reg: &mut InkRegistry, depth: usize) {
    if depth >= 16 {
        return;
    }
    for child in node.child_elements() {
        match child.local_name() {
            "definitions" => collect_definitions(child, reg, depth + 1),
            "traceFormat" => {
                let fmt = parse_trace_format(child);
                if let Some(id) = child.attr("id") {
                    reg.formats.insert(id.to_owned(), fmt);
                } else {
                    reg.default_format = fmt;
                }
            }
            "inkSource" => {
                for sub in child.child_elements() {
                    if sub.local_name() == "traceFormat" {
                        let fmt = parse_trace_format(sub);
                        if let Some(id) = child.attr("id") {
                            reg.formats.insert(id.to_owned(), fmt);
                        }
                        if let Some(fid) = sub.attr("id") {
                            reg.formats.insert(fid.to_owned(), fmt);
                        }
                    }
                }
            }
            "context" => {
                if let Some(fmt_el) = find_ink_descendant(child, "traceFormat", 0) {
                    let fmt = parse_trace_format(fmt_el);
                    if let Some(id) = child.attr("id") {
                        reg.formats.insert(id.to_owned(), fmt);
                    } else if child.attr("contextRef").is_none() {
                        reg.default_format = fmt;
                    }
                } else if let Some(cref) = child.attr("contextRef")
                    && let Some(&fmt) = reg.formats.get(strip_ref_hash(cref))
                    && child.attr("id").is_none()
                {
                    reg.default_format = fmt;
                }
                if let Some(brush_el) = find_ink_descendant(child, "brush", 0) {
                    let b = parse_brush(brush_el, reg.default_brush);
                    if let Some(id) = child.attr("id") {
                        reg.brushes.insert(id.to_owned(), b);
                    } else {
                        reg.default_brush = b;
                    }
                } else if let Some(bref) = child.attr("brushRef")
                    && let Some(&b) = reg.brushes.get(strip_ref_hash(bref))
                    && child.attr("id").is_none()
                {
                    reg.default_brush = b;
                }
            }
            "brush" => {
                let b = parse_brush(child, reg.default_brush);
                if let Some(id) = child.attr("id") {
                    reg.brushes.insert(id.to_owned(), b);
                } else if child.attr("brushRef").is_none() {
                    reg.default_brush = b;
                }
            }
            _ => {}
        }
    }
}

fn find_ink_descendant<'a>(node: InkNode<'a>, target: &str, depth: usize) -> Option<InkNode<'a>> {
    if depth >= 8 {
        return None;
    }
    for child in node.child_elements() {
        if child.local_name() == target {
            return Some(child);
        }
        if let Some(found) = find_ink_descendant(child, target, depth + 1) {
            return Some(found);
        }
    }
    None
}

fn parse_trace_format(el: InkNode<'_>) -> TraceFormatSpec {
    let mut spec = TraceFormatSpec::default();
    let mut idx = 0usize;
    for child in el.child_elements() {
        if child.local_name() != "channel" {
            continue;
        }
        let unit = InkUnit::parse(child.attr("units"));
        match child.attr("name").map(str::trim) {
            Some("X") => {
                spec.x_idx = idx;
                spec.x_unit = unit;
            }
            Some("Y") => {
                spec.y_idx = idx;
                spec.y_unit = unit;
            }
            _ => {}
        }
        idx += 1;
    }
    spec
}

fn parse_brush(el: InkNode<'_>, base: InkBrushSpec) -> InkBrushSpec {
    let mut brush = base;
    for child in el.child_elements() {
        if child.local_name() != "brushProperty" {
            continue;
        }
        let Some(name) = child.attr("name").map(str::trim) else {
            continue;
        };
        let Some(val) = child.attr("value").map(str::trim) else {
            continue;
        };
        match name.to_ascii_lowercase().as_str() {
            "color" => {
                if let Some((rgb, a)) = parse_ink_color(val) {
                    brush.color = rgb;
                    if a < 1.0 {
                        brush.alpha = a;
                    }
                }
            }
            "width" => {
                if let Ok(raw) = val.parse::<f64>()
                    && raw.is_finite()
                    && raw > 0.0
                {
                    let unit = InkUnit::parse(child.attr("units"));
                    let factor = if unit == InkUnit::Dev {
                        1.0
                    } else {
                        unit.to_pt_factor()
                    };
                    brush.width_pt = (raw * factor).clamp(0.25, 72.0);
                }
            }
            "transparency" => {
                if let Ok(raw) = val.parse::<f64>()
                    && raw.is_finite()
                {
                    let frac = if raw > 1.0 { raw / 255.0 } else { raw };
                    brush.alpha = (1.0 - frac).clamp(0.0, 1.0) as f32;
                }
            }
            _ => {}
        }
    }
    brush
}

fn parse_ink_color(raw: &str) -> Option<(RgbColor, f32)> {
    let hex = raw.trim().strip_prefix('#')?;
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some((RgbColor::new(r, g, b), 1.0))
    } else if hex.len() == 8 {
        let a = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let r = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let g = u8::from_str_radix(&hex[4..6], 16).ok()?;
        let b = u8::from_str_radix(&hex[6..8], 16).ok()?;
        Some((RgbColor::new(r, g, b), f32::from(a) / 255.0))
    } else {
        None
    }
}

fn resolve_node_state(
    node: InkNode<'_>,
    parent_fmt: TraceFormatSpec,
    parent_brush: InkBrushSpec,
    reg: &InkRegistry,
) -> (TraceFormatSpec, InkBrushSpec) {
    let mut fmt = node
        .attr("contextRef")
        .and_then(|r| reg.formats.get(strip_ref_hash(r)).copied())
        .unwrap_or(parent_fmt);
    if let Some(tf_ref) = node
        .attr("traceFormatRef")
        .and_then(|r| reg.formats.get(strip_ref_hash(r)).copied())
    {
        fmt = tf_ref;
    }
    let mut brush = node
        .attr("brushRef")
        .and_then(|r| reg.brushes.get(strip_ref_hash(r)).copied())
        .unwrap_or(parent_brush);
    for child in node.child_elements() {
        if child.local_name() == "brush" {
            if let Some(bref) = child.attr("brushRef")
                && let Some(&b) = reg.brushes.get(strip_ref_hash(bref))
            {
                brush = b;
            }
            brush = parse_brush(child, brush);
        }
    }
    (fmt, brush)
}

fn walk_ink_children(
    node: InkNode<'_>,
    cur_fmt: TraceFormatSpec,
    cur_brush: InkBrushSpec,
    collector: &mut InkCollector,
    depth: usize,
) {
    if depth >= 32 || collector.strokes.len() >= MAX_INK_STROKES {
        return;
    }
    let mut active_fmt = cur_fmt;
    let mut active_brush = cur_brush;
    for child in node.child_elements() {
        if collector.strokes.len() >= MAX_INK_STROKES || collector.total_points >= MAX_INK_POINTS {
            break;
        }
        match child.local_name() {
            "definitions" => {}
            "context" => {
                if let Some(cref) = child.attr("contextRef")
                    && let Some(&f) = collector.reg.formats.get(strip_ref_hash(cref))
                {
                    active_fmt = f;
                }
                if let Some(bref) = child.attr("brushRef")
                    && let Some(&b) = collector.reg.brushes.get(strip_ref_hash(bref))
                {
                    active_brush = b;
                }
            }
            "brush" => {
                if let Some(bref) = child.attr("brushRef")
                    && let Some(&b) = collector.reg.brushes.get(strip_ref_hash(bref))
                {
                    active_brush = b;
                } else {
                    active_brush = parse_brush(child, active_brush);
                }
            }
            "traceGroup" => {
                let (grp_fmt, grp_brush) =
                    resolve_node_state(child, active_fmt, active_brush, &collector.reg);
                walk_ink_children(child, grp_fmt, grp_brush, collector, depth + 1);
            }
            "trace" => {
                let (tr_fmt, tr_brush) =
                    resolve_node_state(child, active_fmt, active_brush, &collector.reg);
                if tr_fmt.x_unit == InkUnit::Dev || tr_fmt.y_unit == InkUnit::Dev {
                    collector.saw_dev_units = true;
                }
                let text = child.text_content();
                let remaining = MAX_INK_POINTS.saturating_sub(collector.total_points);
                let pts = parse_trace_points(&text, tr_fmt, remaining);
                if !pts.is_empty() {
                    collector.total_points = collector.total_points.saturating_add(pts.len());
                    collector.strokes.push(InkStroke {
                        points_pt: pts,
                        width_pt: tr_brush.width_pt,
                        color: tr_brush.color,
                        alpha: tr_brush.alpha,
                    });
                }
            }
            _ => {}
        }
    }
}

fn parse_trace_points(raw: &str, fmt: TraceFormatSpec, limit: usize) -> Vec<(f64, f64)> {
    if limit == 0 {
        return Vec::new();
    }
    let sx = fmt.x_unit.to_pt_factor();
    let sy = fmt.y_unit.to_pt_factor();
    let mut pts = Vec::new();
    let mut prev_val = [0.0_f64; 2];
    let mut prev_delta = [0.0_f64; 2];
    let mut mode = [0_u8; 2]; // 0=abs, 1=vel ('), 2=accel (")

    for sample in raw.split(',') {
        if pts.len() >= limit {
            break;
        }
        let tokens = tokenize_sample_values(sample);
        let Some(&(tx, mx)) = tokens.get(fmt.x_idx) else {
            continue;
        };
        let Some(&(ty, my)) = tokens.get(fmt.y_idx) else {
            continue;
        };
        if !tx.is_finite() || !ty.is_finite() {
            continue;
        }
        if let Some(m) = mx {
            mode[0] = m;
        }
        if let Some(m) = my {
            mode[1] = m;
        }
        let x = advance_channel(tx, mode[0], &mut prev_val[0], &mut prev_delta[0]);
        let y = advance_channel(ty, mode[1], &mut prev_val[1], &mut prev_delta[1]);
        pts.push((x * sx, y * sy));
    }
    pts
}

fn advance_channel(val: f64, mode: u8, prev_val: &mut f64, prev_delta: &mut f64) -> f64 {
    match mode {
        1 => {
            *prev_delta = val;
            *prev_val += val;
            *prev_val
        }
        2 => {
            *prev_delta += val;
            *prev_val += *prev_delta;
            *prev_val
        }
        _ => {
            *prev_delta = val - *prev_val;
            *prev_val = val;
            val
        }
    }
}

fn tokenize_sample_values(sample: &str) -> Vec<(f64, Option<u8>)> {
    let mut out = Vec::new();
    let bytes = sample.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let mode = match bytes[i] {
            b'!' => {
                i += 1;
                Some(0_u8)
            }
            b'\'' => {
                i += 1;
                Some(1_u8)
            }
            b'"' => {
                i += 1;
                Some(2_u8)
            }
            _ => None,
        };
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'!' | b'\'' | b'"')
        {
            i += 1;
        }
        if i > start
            && let Ok(v) = sample[start..i].parse::<f64>()
        {
            out.push((v, mode));
        }
    }
    out
}
