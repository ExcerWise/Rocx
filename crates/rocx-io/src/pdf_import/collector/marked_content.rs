use super::{ExtractedGlyphSpan, Rect, Rgba8};

pub(super) struct GlyphBoxMeta {
    pub(super) bounds: (f64, f64, f64, f64, f64, f64),
    pub(super) vertical_dir: i8,
    pub(super) font_size_pt: f64,
    pub(super) font_family: String,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) color: Rgba8,
    pub(super) invisible: bool,
}

pub(super) struct MarkedContentFrame {
    pub(super) mark: Option<(u32, usize)>,
    pub(super) actual_text: Option<String>,
    pub(super) glyph_bounds: Option<(f64, f64, f64, f64)>,
    pub(super) baseline_x: f64,
    pub(super) baseline_y: f64,
    pub(super) vertical_dir: i8,
    pub(super) font_size_pt: f64,
    pub(super) font_family: String,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) color: Rgba8,
    pub(super) invisible: bool,
    pub(super) path_bounds: Option<(f64, f64, f64, f64)>,
    pub(super) path_color: Rgba8,
}

impl MarkedContentFrame {
    pub(super) fn new(actual_text: Option<String>) -> Self {
        Self {
            mark: None,
            actual_text,
            glyph_bounds: None,
            baseline_x: 0.0,
            baseline_y: 0.0,
            vertical_dir: 0,
            font_size_pt: 0.0,
            font_family: "Calibri".to_owned(),
            bold: false,
            italic: false,
            color: Rgba8::BLACK,
            invisible: false,
            path_bounds: None,
            path_color: Rgba8::BLACK,
        }
    }

    pub(super) fn record_glyph_box(&mut self, meta: GlyphBoxMeta) {
        let (gx0, gy0, gx1, gy1, base_x, base_y) = meta.bounds;
        if let Some((bx0, by0, bx1, by1)) = self.glyph_bounds.as_mut() {
            *bx0 = bx0.min(gx0);
            *by0 = by0.min(gy0);
            *bx1 = bx1.max(gx1);
            *by1 = by1.max(gy1);
        } else {
            self.glyph_bounds = Some((gx0, gy0, gx1, gy1));
            self.baseline_x = base_x;
            self.baseline_y = base_y;
            self.vertical_dir = meta.vertical_dir;
            self.font_size_pt = meta.font_size_pt;
            self.font_family = meta.font_family;
            self.bold = meta.bold;
            self.italic = meta.italic;
            self.color = meta.color;
            self.invisible = meta.invisible;
        }
    }

    pub(super) fn record_path_rect(&mut self, rect: Rect, color: Rgba8) {
        if self.glyph_bounds.is_some()
            || color.a == 0
            || !rect.is_finite()
            || rect.width() <= 0.0
            || rect.height() <= 0.0
        {
            return;
        }
        if let Some((bx0, by0, bx1, by1)) = self.path_bounds.as_mut() {
            *bx0 = bx0.min(rect.x0);
            *by0 = by0.min(rect.y0);
            *bx1 = bx1.max(rect.x1);
            *by1 = by1.max(rect.y1);
        } else {
            self.path_bounds = Some((rect.x0, rect.y0, rect.x1, rect.y1));
            self.path_color = color;
        }
    }

    pub(super) fn into_span(self, preceded_by_space: bool) -> Option<ExtractedGlyphSpan> {
        let text = self.actual_text?;
        if let Some((x0, y0, x1, y1)) = self.glyph_bounds {
            return Some(ExtractedGlyphSpan {
                text,
                x0,
                y0,
                x1,
                y1,
                baseline_y: self.baseline_y,
                baseline_x: self.baseline_x,
                vertical_dir: self.vertical_dir,
                font_size_pt: self.font_size_pt.max(1.0),
                font_family: self.font_family,
                bold: self.bold,
                italic: self.italic,
                color: self.color,
                preceded_by_space,
                followed_by_space: false,
                from_actual_text: true,
                invisible: self.invisible,
            });
        }
        let (x0, y0, x1, y1) = self.path_bounds?;
        let font_size_pt = (y1 - y0).clamp(6.0, 144.0);
        let baseline_y = y1 - 0.15 * font_size_pt;
        Some(ExtractedGlyphSpan {
            text,
            x0,
            y0,
            x1,
            y1,
            baseline_y,
            baseline_x: x0,
            vertical_dir: 0,
            font_size_pt,
            font_family: "Calibri".to_owned(),
            bold: false,
            italic: false,
            color: self.path_color,
            preceded_by_space,
            followed_by_space: false,
            from_actual_text: true,
            invisible: false,
        })
    }
}
