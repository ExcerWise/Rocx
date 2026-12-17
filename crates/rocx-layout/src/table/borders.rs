use std::sync::Arc;

use kurbo::Rect;
use rocx_store::{OoxmlElement, TableBorderEdge, TableBorderWrite, XmlNamespace};

use super::grid::ParsedTable;
use crate::limits::{MAX_BORDER_WIDTH_PT, MAX_TABLE_DEPTH};
use crate::line_break::wml_attr;
use crate::model::{BorderBox, BorderEdgeKind};
use crate::theme::{RgbColor, ThemeCatalog};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum BorderOwner {
    StyleDefault = 0,
    TableDefault = 1,
    StyleConditional = 2,
    RowEx = 3,
    Cell = 4,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct BorderSpec {
    pub(super) style_val: Arc<str>,
    pub(super) width_pt: f64,
    pub(super) width_eighths: u32,
    pub(super) color: RgbColor,
    pub(super) shadow: bool,
    pub(super) owner: BorderOwner,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(super) enum ThreeStateBorder {
    #[default]
    Omitted,
    None(BorderOwner),
    Edge(BorderSpec),
}

impl ThreeStateBorder {
    pub(super) const fn is_omitted(&self) -> bool {
        matches!(self, Self::Omitted)
    }

    pub(super) const fn owner(&self) -> Option<BorderOwner> {
        match self {
            Self::Omitted => None,
            Self::None(o) => Some(*o),
            Self::Edge(s) => Some(s.owner),
        }
    }

    pub(super) fn from_write(
        w: &TableBorderWrite,
        owner: BorderOwner,
        theme: &ThemeCatalog,
    ) -> Self {
        if matches!(w.val.as_str(), "nil" | "none") {
            return Self::None(owner);
        }
        let eighths = w.size_eighths_pt.unwrap_or(4).clamp(1, 96);
        let width_pt = (f64::from(eighths) / 8.0).clamp(0.5, MAX_BORDER_WIDTH_PT);
        let color = w
            .theme_color
            .as_deref()
            .and_then(|tc| {
                theme.resolve_color_with_modifiers(
                    tc,
                    w.theme_tint.as_deref(),
                    w.theme_shade.as_deref(),
                )
            })
            .or_else(|| w.color.as_deref().and_then(RgbColor::from_hex))
            .unwrap_or(RgbColor::new(0, 0, 0));
        Self::Edge(BorderSpec {
            style_val: Arc::from(w.val.as_str()),
            width_pt,
            width_eighths: eighths,
            color,
            shadow: w.shadow.unwrap_or(false),
            owner,
        })
    }

    pub(super) fn from_element(
        el: &OoxmlElement,
        owner: BorderOwner,
        theme: &ThemeCatalog,
    ) -> Self {
        let Some(val) = wml_attr(el, "val") else {
            return Self::Omitted;
        };
        if matches!(val, "nil" | "none") {
            return Self::None(owner);
        }
        let eighths = wml_attr(el, "sz")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(4)
            .clamp(1, 96);
        let width_pt = (f64::from(eighths) / 8.0).clamp(0.5, MAX_BORDER_WIDTH_PT);
        let color = wml_attr(el, "themeColor")
            .and_then(|tc| {
                theme.resolve_color_with_modifiers(
                    tc,
                    wml_attr(el, "themeTint"),
                    wml_attr(el, "themeShade"),
                )
            })
            .or_else(|| wml_attr(el, "color").and_then(RgbColor::from_hex))
            .unwrap_or(RgbColor::new(0, 0, 0));
        let shadow = wml_attr(el, "shadow").is_some_and(|v| !matches!(v, "0" | "false" | "off"));
        Self::Edge(BorderSpec {
            style_val: Arc::from(val),
            width_pt,
            width_eighths: eighths,
            color,
            shadow,
            owner,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct TableBorderBox {
    pub(super) top: ThreeStateBorder,
    pub(super) left: ThreeStateBorder,
    pub(super) bottom: ThreeStateBorder,
    pub(super) right: ThreeStateBorder,
    pub(super) inside_h: ThreeStateBorder,
    pub(super) inside_v: ThreeStateBorder,
}

impl TableBorderBox {
    pub(super) fn apply_writes(
        &mut self,
        writes: &[TableBorderWrite],
        owner: BorderOwner,
        theme: &ThemeCatalog,
    ) {
        for w in writes {
            let b = ThreeStateBorder::from_write(w, owner, theme);
            self.set_edge(w.edge, b);
        }
    }

    pub(super) fn apply_element(
        &mut self,
        container: &OoxmlElement,
        owner: BorderOwner,
        theme: &ThemeCatalog,
    ) {
        for node in &container.children {
            let Some(ce) = node.as_element() else {
                continue;
            };
            if ce.namespace != XmlNamespace::Wml {
                continue;
            }
            if let Some(edge) = parse_border_edge_name(ce.local_name.as_ref()) {
                let b = ThreeStateBorder::from_element(ce, owner, theme);
                self.set_edge(edge, b);
            }
        }
    }

    fn set_edge(&mut self, edge: TableBorderEdge, val: ThreeStateBorder) {
        if val.is_omitted() {
            return;
        }
        match edge {
            TableBorderEdge::Top => self.top = val,
            TableBorderEdge::Left => self.left = val,
            TableBorderEdge::Bottom => self.bottom = val,
            TableBorderEdge::Right => self.right = val,
            TableBorderEdge::InsideH => self.inside_h = val,
            TableBorderEdge::InsideV => self.inside_v = val,
            TableBorderEdge::Tl2Br | TableBorderEdge::Tr2Bl => {}
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct CellBorderBox {
    pub(super) top: ThreeStateBorder,
    pub(super) left: ThreeStateBorder,
    pub(super) bottom: ThreeStateBorder,
    pub(super) right: ThreeStateBorder,
    pub(super) inside_h: Option<ThreeStateBorder>,
    pub(super) inside_v: Option<ThreeStateBorder>,
    pub(super) tl2br: ThreeStateBorder,
    pub(super) tr2bl: ThreeStateBorder,
}

impl CellBorderBox {
    pub(super) fn apply_writes(
        &mut self,
        writes: &[TableBorderWrite],
        owner: BorderOwner,
        theme: &ThemeCatalog,
    ) {
        for w in writes {
            let b = ThreeStateBorder::from_write(w, owner, theme);
            self.set_edge(w.edge, b);
        }
    }

    pub(super) fn apply_element(
        &mut self,
        container: &OoxmlElement,
        owner: BorderOwner,
        theme: &ThemeCatalog,
    ) {
        for node in &container.children {
            let Some(ce) = node.as_element() else {
                continue;
            };
            if ce.namespace != XmlNamespace::Wml {
                continue;
            }
            if let Some(edge) = parse_border_edge_name(ce.local_name.as_ref()) {
                let b = ThreeStateBorder::from_element(ce, owner, theme);
                self.set_edge(edge, b);
            }
        }
    }

    fn set_edge(&mut self, edge: TableBorderEdge, val: ThreeStateBorder) {
        if val.is_omitted() {
            return;
        }
        match edge {
            TableBorderEdge::Top => self.top = val,
            TableBorderEdge::Left => self.left = val,
            TableBorderEdge::Bottom => self.bottom = val,
            TableBorderEdge::Right => self.right = val,
            TableBorderEdge::InsideH => self.inside_h = Some(val),
            TableBorderEdge::InsideV => self.inside_v = Some(val),
            TableBorderEdge::Tl2Br => self.tl2br = val,
            TableBorderEdge::Tr2Bl => self.tr2bl = val,
        }
    }
}

fn parse_border_edge_name(local: &str) -> Option<TableBorderEdge> {
    match local {
        "top" => Some(TableBorderEdge::Top),
        "left" | "start" => Some(TableBorderEdge::Left),
        "bottom" => Some(TableBorderEdge::Bottom),
        "right" | "end" => Some(TableBorderEdge::Right),
        "insideH" => Some(TableBorderEdge::InsideH),
        "insideV" => Some(TableBorderEdge::InsideV),
        "tl2br" => Some(TableBorderEdge::Tl2Br),
        "tr2bl" => Some(TableBorderEdge::Tr2Bl),
        _ => None,
    }
}

pub(super) fn style_weight(style: &str) -> u8 {
    match style {
        "nil" | "none" => 0,
        "dotted" => 1,
        "dashed" | "dashSmallGap" | "dotDash" | "dotDotDash" => 2,
        "thick" | "thinThickSmallGap" | "thickThinSmallGap" | "thinThickMediumGap"
        | "thickThinMediumGap" | "thinThickLargeGap" | "thickThinLargeGap" => 4,
        "double" | "thinThickThinSmallGap" | "thinThickThinMediumGap" | "thinThickThinLargeGap" => {
            5
        }
        "triple" => 6,
        _ => 3, // single and remaining named solid styles
    }
}

fn color_luminance_key(c: RgbColor) -> (u16, u16, u8) {
    let r = u16::from(c.r);
    let g = u16::from(c.g);
    let b = u16::from(c.b);
    (r + b + 2 * g, b + 2 * g, c.g)
}

pub(super) fn resolve_border_conflict(
    first: &ThreeStateBorder,
    second: &ThreeStateBorder,
    use_single_border: bool,
) -> Option<BorderSpec> {
    let _ = MAX_TABLE_DEPTH;
    if use_single_border {
        return match (first, second) {
            (ThreeStateBorder::Edge(a), ThreeStateBorder::Omitted)
            | (ThreeStateBorder::Omitted, ThreeStateBorder::Edge(a))
            | (ThreeStateBorder::None(_), ThreeStateBorder::Edge(a)) => Some(a.clone()),
            (ThreeStateBorder::Edge(_), ThreeStateBorder::Edge(b)) => Some(b.clone()),
            _ => None,
        };
    }
    match (first, second) {
        (ThreeStateBorder::Omitted, ThreeStateBorder::Edge(b))
        | (ThreeStateBorder::Edge(b), ThreeStateBorder::Omitted)
        | (ThreeStateBorder::None(_), ThreeStateBorder::Edge(b))
        | (ThreeStateBorder::Edge(b), ThreeStateBorder::None(_)) => Some(b.clone()),
        (ThreeStateBorder::Edge(a), ThreeStateBorder::Edge(b)) => {
            Some(pick_winning_edge(a, b).clone())
        }
        _ => None,
    }
}

fn pick_winning_edge<'a>(a: &'a BorderSpec, b: &'a BorderSpec) -> &'a BorderSpec {
    if a.width_eighths != b.width_eighths {
        return if a.width_eighths > b.width_eighths {
            a
        } else {
            b
        };
    }
    let sa = style_weight(&a.style_val);
    let sb = style_weight(&b.style_val);
    if sa != sb {
        return if sa > sb { a } else { b };
    }
    let ca = color_luminance_key(a.color);
    let cb = color_luminance_key(b.color);
    if ca != cb {
        return if ca < cb { a } else { b };
    }
    if a.owner != b.owner {
        return if a.owner > b.owner { a } else { b };
    }
    a
}

#[derive(Debug, Clone, Copy)]
pub(super) struct FragRowSlice {
    pub(super) src_row_idx: usize,
    pub(super) y0: f64,
    pub(super) y1: f64,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct BorderRunEdges {
    pub(super) top_interior: bool,
    pub(super) bottom_interior: bool,
    pub(super) outer_sides_interior: bool,
}

pub(super) fn emit_fragment_borders(
    parsed: &ParsedTable,
    col_xs: &[f64],
    frag_rows: &[FragRowSlice],
    edges: BorderRunEdges,
) -> Vec<BorderBox> {
    if frag_rows.is_empty() || col_xs.len() < 2 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let col_count = parsed.col_count;

    // Horizontal grid boundaries (0..=frag_rows.len()).
    for b_idx in 0..=frag_rows.len() {
        let y = if b_idx == 0 {
            frag_rows[0].y0
        } else {
            frag_rows[b_idx - 1].y1
        };
        let mut run_start_col = 0usize;
        let mut active_spec: Option<BorderSpec> = None;

        for c in 0..col_count {
            let spec = resolve_horizontal_cell_border(parsed, frag_rows, b_idx, c, edges);
            if same_border_visual(active_spec.as_ref(), spec.as_ref()) {
                continue;
            }
            if let Some(prev) = active_spec.take() {
                let (bx0, bx1) = super::ordered_pair(col_xs[run_start_col], col_xs[c]);
                push_horiz_border(&mut out, &prev, bx0, bx1, y);
            }
            run_start_col = c;
            active_spec = spec;
        }
        if let Some(prev) = active_spec {
            let (bx0, bx1) = super::ordered_pair(col_xs[run_start_col], col_xs[col_count]);
            push_horiz_border(&mut out, &prev, bx0, bx1, y);
        }
    }

    // Vertical grid boundaries (0..=col_count).
    for (c, &x) in col_xs.iter().enumerate().take(col_count + 1) {
        let mut run_start_r = 0usize;
        let mut active_spec: Option<BorderSpec> = None;

        for (fr_idx, fr) in frag_rows.iter().enumerate() {
            let spec =
                resolve_vertical_cell_border(parsed, fr.src_row_idx, c, edges.outer_sides_interior);
            if same_border_visual(active_spec.as_ref(), spec.as_ref()) {
                continue;
            }
            if let Some(prev) = active_spec.take() {
                push_vert_border(
                    &mut out,
                    &prev,
                    x,
                    frag_rows[run_start_r].y0,
                    frag_rows[fr_idx - 1].y1,
                );
            }
            run_start_r = fr_idx;
            active_spec = spec;
        }
        if let Some(prev) = active_spec {
            push_vert_border(
                &mut out,
                &prev,
                x,
                frag_rows[run_start_r].y0,
                frag_rows[frag_rows.len() - 1].y1,
            );
        }
    }

    out
}

fn resolve_horizontal_cell_border(
    parsed: &ParsedTable,
    frag_rows: &[FragRowSlice],
    boundary_idx: usize,
    col: usize,
    edges: BorderRunEdges,
) -> Option<BorderSpec> {
    if boundary_idx == 0 {
        let r0 = frag_rows[0].src_row_idx;
        let (ar, ac) = parsed.slot_map[r0][col]?;
        let cell = &parsed.rows[ar].cells[ac];
        let eff = effective_side(
            cell,
            &parsed.rows[r0],
            &parsed.table_borders,
            Side::Top,
            edges.top_interior,
        );
        return match eff {
            ThreeStateBorder::Edge(spec) => Some(spec),
            _ => None,
        };
    }
    if boundary_idx == frag_rows.len() {
        let r_last = frag_rows[frag_rows.len() - 1].src_row_idx;
        let (ar, ac) = parsed.slot_map[r_last][col]?;
        let cell = &parsed.rows[ar].cells[ac];
        let eff = effective_side(
            cell,
            &parsed.rows[r_last],
            &parsed.table_borders,
            Side::Bottom,
            edges.bottom_interior,
        );
        return match eff {
            ThreeStateBorder::Edge(spec) => Some(spec),
            _ => None,
        };
    }

    let r_above = frag_rows[boundary_idx - 1].src_row_idx;
    let r_below = frag_rows[boundary_idx].src_row_idx;
    let slot_a = parsed.slot_map[r_above][col];
    let slot_b = parsed.slot_map[r_below][col];
    if slot_a.is_some() && slot_a == slot_b {
        return None;
    }
    let cand_a = slot_a.map_or(ThreeStateBorder::Omitted, |(ar, ac)| {
        effective_side(
            &parsed.rows[ar].cells[ac],
            &parsed.rows[r_above],
            &parsed.table_borders,
            Side::Bottom,
            true,
        )
    });
    let cand_b = slot_b.map_or(ThreeStateBorder::Omitted, |(ar, ac)| {
        effective_side(
            &parsed.rows[ar].cells[ac],
            &parsed.rows[r_below],
            &parsed.table_borders,
            Side::Top,
            true,
        )
    });
    resolve_border_conflict(
        &cand_a,
        &cand_b,
        parsed.use_single_border_for_contiguous_cells,
    )
}

fn resolve_vertical_cell_border(
    parsed: &ParsedTable,
    row_idx: usize,
    boundary_col: usize,
    outer_sides_interior: bool,
) -> Option<BorderSpec> {
    let col_count = parsed.col_count;
    if boundary_col == 0 {
        let (ar, ac) = parsed.slot_map[row_idx][0]?;
        let eff = effective_side(
            &parsed.rows[ar].cells[ac],
            &parsed.rows[row_idx],
            &parsed.table_borders,
            Side::Left,
            outer_sides_interior,
        );
        return match eff {
            ThreeStateBorder::Edge(spec) => Some(spec),
            _ => None,
        };
    }
    if boundary_col == col_count {
        let (ar, ac) = parsed.slot_map[row_idx][col_count - 1]?;
        let eff = effective_side(
            &parsed.rows[ar].cells[ac],
            &parsed.rows[row_idx],
            &parsed.table_borders,
            Side::Right,
            outer_sides_interior,
        );
        return match eff {
            ThreeStateBorder::Edge(spec) => Some(spec),
            _ => None,
        };
    }

    let slot_l = parsed.slot_map[row_idx][boundary_col - 1];
    let slot_r = parsed.slot_map[row_idx][boundary_col];
    if slot_l.is_some() && slot_l == slot_r {
        return None;
    }
    let cand_l = slot_l.map_or(ThreeStateBorder::Omitted, |(ar, ac)| {
        effective_side(
            &parsed.rows[ar].cells[ac],
            &parsed.rows[row_idx],
            &parsed.table_borders,
            Side::Right,
            true,
        )
    });
    let cand_r = slot_r.map_or(ThreeStateBorder::Omitted, |(ar, ac)| {
        effective_side(
            &parsed.rows[ar].cells[ac],
            &parsed.rows[row_idx],
            &parsed.table_borders,
            Side::Left,
            true,
        )
    });
    resolve_border_conflict(
        &cand_l,
        &cand_r,
        parsed.use_single_border_for_contiguous_cells,
    )
}

#[derive(Clone, Copy)]
enum Side {
    Top,
    Left,
    Bottom,
    Right,
}

fn effective_side(
    cell: &super::grid::ParsedCell,
    row: &super::grid::ParsedRow,
    table_borders: &TableBorderBox,
    side: Side,
    interior: bool,
) -> ThreeStateBorder {
    let cell_b = match side {
        Side::Top => &cell.borders.top,
        Side::Left => &cell.borders.left,
        Side::Bottom => &cell.borders.bottom,
        Side::Right => &cell.borders.right,
    };
    let cell_cand = if !cell_b.is_omitted() {
        cell_b.clone()
    } else if interior {
        match side {
            Side::Top | Side::Bottom => cell
                .borders
                .inside_h
                .as_ref()
                .filter(|b| !b.is_omitted())
                .cloned()
                .unwrap_or(ThreeStateBorder::Omitted),
            Side::Left | Side::Right => cell
                .borders
                .inside_v
                .as_ref()
                .filter(|b| !b.is_omitted())
                .cloned()
                .unwrap_or(ThreeStateBorder::Omitted),
        }
    } else {
        ThreeStateBorder::Omitted
    };

    let tbl_b = row.row_ex_borders.as_ref().unwrap_or(table_borders);
    let tbl_cand = match (side, interior) {
        (Side::Top | Side::Bottom, true) => tbl_b.inside_h.clone(),
        (Side::Left | Side::Right, true) => tbl_b.inside_v.clone(),
        (Side::Top, false) => tbl_b.top.clone(),
        (Side::Left, false) => tbl_b.left.clone(),
        (Side::Bottom, false) => tbl_b.bottom.clone(),
        (Side::Right, false) => tbl_b.right.clone(),
    };

    match (cell_cand.owner(), tbl_cand.owner()) {
        (None, None) => ThreeStateBorder::Omitted,
        (Some(_), None) => cell_cand,
        (None, Some(_)) => tbl_cand,
        (Some(co), Some(to)) => {
            if co >= to {
                cell_cand
            } else {
                tbl_cand
            }
        }
    }
}

pub(super) fn cell_horiz_border_pad_pt(
    parsed: &super::grid::ParsedTable,
    r_idx: usize,
    c_idx: usize,
) -> f64 {
    let cell = &parsed.rows[r_idx].cells[c_idx];
    let end_r = cell.vmerge_end_row.min(parsed.rows.len().saturating_sub(1));
    let top_w = match effective_side(
        cell,
        &parsed.rows[r_idx],
        &parsed.table_borders,
        Side::Top,
        r_idx > 0,
    ) {
        ThreeStateBorder::Edge(spec) => spec.width_pt,
        _ => 0.0,
    };
    let bot_w = match effective_side(
        cell,
        &parsed.rows[end_r],
        &parsed.table_borders,
        Side::Bottom,
        end_r + 1 < parsed.rows.len(),
    ) {
        ThreeStateBorder::Edge(spec) => spec.width_pt,
        _ => 0.0,
    };
    0.5 * top_w + 0.5 * bot_w
}

fn same_border_visual(a: Option<&BorderSpec>, b: Option<&BorderSpec>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.style_val == y.style_val
                && (x.width_pt - y.width_pt).abs() < 1e-6
                && x.color == y.color
                && x.shadow == y.shadow
        }
        _ => false,
    }
}

fn push_horiz_border(out: &mut Vec<BorderBox>, spec: &BorderSpec, x0: f64, x1: f64, y: f64) {
    if x1 <= x0 {
        return;
    }
    let half = spec.width_pt * 0.5;
    out.push(BorderBox {
        edge: BorderEdgeKind::TableCell,
        rect: Rect::new(x0, y - half, x1, y + half),
        style_val: Arc::clone(&spec.style_val),
        width_pt: spec.width_pt,
        color: spec.color,
        shadow: spec.shadow,
    });
}

fn push_vert_border(out: &mut Vec<BorderBox>, spec: &BorderSpec, x: f64, y0: f64, y1: f64) {
    if y1 <= y0 {
        return;
    }
    let half = spec.width_pt * 0.5;
    out.push(BorderBox {
        edge: BorderEdgeKind::TableCell,
        rect: Rect::new(x - half, y0, x + half, y1),
        style_val: Arc::clone(&spec.style_val),
        width_pt: spec.width_pt,
        color: spec.color,
        shadow: spec.shadow,
    });
}

pub(super) fn push_diagonal_borders(
    out: &mut Vec<BorderBox>,
    borders: &CellBorderBox,
    crect: Rect,
) {
    if crect.width() <= 0.0 || crect.height() <= 0.0 {
        return;
    }
    if let ThreeStateBorder::Edge(spec) = &borders.tl2br {
        out.push(BorderBox {
            edge: BorderEdgeKind::TableCellTl2Br,
            rect: crect,
            style_val: Arc::clone(&spec.style_val),
            width_pt: spec.width_pt,
            color: spec.color,
            shadow: spec.shadow,
        });
    }
    if let ThreeStateBorder::Edge(spec) = &borders.tr2bl {
        out.push(BorderBox {
            edge: BorderEdgeKind::TableCellTr2Bl,
            rect: crect,
            style_val: Arc::clone(&spec.style_val),
            width_pt: spec.width_pt,
            color: spec.color,
            shadow: spec.shadow,
        });
    }
}

fn effective_separated_side(
    cell: &super::grid::ParsedCell,
    row: &super::grid::ParsedRow,
    table_borders: &TableBorderBox,
    side: Side,
    has_table_perimeter: bool,
) -> ThreeStateBorder {
    let cell_b = match side {
        Side::Top => &cell.borders.top,
        Side::Left => &cell.borders.left,
        Side::Bottom => &cell.borders.bottom,
        Side::Right => &cell.borders.right,
    };
    if !cell_b.is_omitted() {
        return cell_b.clone();
    }
    let cell_in = match side {
        Side::Top | Side::Bottom => cell.borders.inside_h.as_ref(),
        Side::Left | Side::Right => cell.borders.inside_v.as_ref(),
    };
    if let Some(b) = cell_in.filter(|b| !b.is_omitted()) {
        return b.clone();
    }
    let tbl_b = row.row_ex_borders.as_ref().unwrap_or(table_borders);
    let inside = match side {
        Side::Top | Side::Bottom => &tbl_b.inside_h,
        Side::Left | Side::Right => &tbl_b.inside_v,
    };
    if !inside.is_omitted() {
        return inside.clone();
    }
    if !has_table_perimeter {
        return match side {
            Side::Top => tbl_b.top.clone(),
            Side::Left => tbl_b.left.clone(),
            Side::Bottom => tbl_b.bottom.clone(),
            Side::Right => tbl_b.right.clone(),
        };
    }
    ThreeStateBorder::Omitted
}

pub(super) fn push_separated_cell_borders(
    out: &mut Vec<BorderBox>,
    parsed: &ParsedTable,
    r_idx: usize,
    end_r: usize,
    cell: &super::grid::ParsedCell,
    crect: Rect,
) {
    if crect.width() <= 0.0 || crect.height() <= 0.0 {
        return;
    }
    let row_top = &parsed.rows[r_idx];
    let row_bot = &parsed.rows[end_r];
    let has_perim = parsed.cell_spacing_pt > 0.0;
    if let ThreeStateBorder::Edge(spec) =
        effective_separated_side(cell, row_top, &parsed.table_borders, Side::Top, has_perim)
    {
        push_horiz_border(out, &spec, crect.x0, crect.x1, crect.y0);
    }
    if let ThreeStateBorder::Edge(spec) = effective_separated_side(
        cell,
        row_bot,
        &parsed.table_borders,
        Side::Bottom,
        has_perim,
    ) {
        push_horiz_border(out, &spec, crect.x0, crect.x1, crect.y1);
    }
    let (vis_left_side, vis_right_side) = if parsed.bidi_visual {
        (Side::Right, Side::Left)
    } else {
        (Side::Left, Side::Right)
    };
    if let ThreeStateBorder::Edge(spec) = effective_separated_side(
        cell,
        row_top,
        &parsed.table_borders,
        vis_left_side,
        has_perim,
    ) {
        push_vert_border(out, &spec, crect.x0, crect.y0, crect.y1);
    }
    if let ThreeStateBorder::Edge(spec) = effective_separated_side(
        cell,
        row_top,
        &parsed.table_borders,
        vis_right_side,
        has_perim,
    ) {
        push_vert_border(out, &spec, crect.x1, crect.y0, crect.y1);
    }
}

pub(super) fn emit_table_perimeter_borders(
    out: &mut Vec<BorderBox>,
    parsed: &ParsedTable,
    table_rect: Rect,
) {
    let tb = &parsed.table_borders;
    if let ThreeStateBorder::Edge(spec) = &tb.top {
        push_horiz_border(out, spec, table_rect.x0, table_rect.x1, table_rect.y0);
    }
    if let ThreeStateBorder::Edge(spec) = &tb.bottom {
        push_horiz_border(out, spec, table_rect.x0, table_rect.x1, table_rect.y1);
    }
    let (vis_left, vis_right) = if parsed.bidi_visual {
        (&tb.right, &tb.left)
    } else {
        (&tb.left, &tb.right)
    };
    if let ThreeStateBorder::Edge(spec) = vis_left {
        push_vert_border(out, spec, table_rect.x0, table_rect.y0, table_rect.y1);
    }
    if let ThreeStateBorder::Edge(spec) = vis_right {
        push_vert_border(out, spec, table_rect.x1, table_rect.y0, table_rect.y1);
    }
}
