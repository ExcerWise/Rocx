#![forbid(unsafe_code)]

//! Detailed Color Picker dialog (2D SV square, Hue bar, RGB, HSL, Hex) and shared color selector.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Bounds, Context, Hsla, InteractiveElement as _, IntoElement as _, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement as _, Pixels, ScrollEvent, SharedString,
    Styled as _, WeakEntity, Window, canvas, div, fill, point, px, rgb, size,
};
use rocx_i18n::Catalog;

use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::{ColorSwatch, lucide_15_icon};

use super::{dialog_footer_ok_cancel, error_banner, input_control, section_heading};

/// Default window width (in logical pixels) for [`ActiveDialog::ColorPicker`].
pub(super) const COLOR_PICKER_DIALOG_WIDTH_PX: f32 = 640.0;
/// Default window height (in logical pixels) for [`ActiveDialog::ColorPicker`].
pub(super) const COLOR_PICKER_DIALOG_HEIGHT_PX: f32 = 470.0;
const COLOR_PICKER_SV_WIDTH_PX: f32 = 248.0;
const COLOR_PICKER_SV_HEIGHT_PX: f32 = 252.0;
const COLOR_PICKER_SWATCH_BLOCK_WIDTH_PX: f32 = 118.0;
const COLOR_PICKER_HEX_INPUT_WIDTH_PX: f32 = 118.0;
const COLOR_PICKER_CHANNEL_LABEL_WIDTH_PX: f32 = 76.0;
const COLOR_PICKER_CHANNEL_BAR_MIN_WIDTH_PX: f32 = 120.0;
const COLOR_PICKER_CHANNEL_INPUT_WIDTH_PX: f32 = 64.0;
const COLOR_PICKER_COLUMN_GAP_PX: f32 = 20.0;

/// Destination updated when the user confirms [`ActiveDialog::ColorPicker`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColorPickerTarget {
    /// Ribbon / Classic / Mini-toolbar slot (`text.color`, `paragraph.shading`, `table.cellFill`, `design.pageColor`, `shape.fillColor`, `shape.outlineColor`, `text.highlight`).
    Slot(&'static str),
    /// A hex color field inside another modal dialog (`return_dialog` re-opens on OK/Cancel).
    DialogField {
        return_dialog: ActiveDialog,
        field_key: &'static str,
    },
    /// Border color inside the contextual Table sidepanel.
    TablePaneBorder,
    /// Cell background color inside the contextual Table sidepanel.
    TablePaneBackground,
}

impl Default for ColorPickerTarget {
    fn default() -> Self {
        Self::Slot("text.color")
    }
}

/// Callback invoked from menus/buttons to open the Color Picker modal for `target` and initial hex.
pub type ColorPickerDispatcher =
    Rc<dyn Fn(ColorPickerTarget, Option<String>, &mut Window, &mut App)>;

/// Channel identifier for interactive RGB/HSL slider bars in the Color Picker dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorChannel {
    Red,
    Green,
    Blue,
    Hue,
    Saturation,
    Lightness,
}

/// Live state for [`ActiveDialog::ColorPicker`].
#[derive(Debug, Clone, PartialEq)]
pub struct ColorPickerDialogState {
    pub target: ColorPickerTarget,
    pub original_rgb: (u8, u8, u8),
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// Hue in `[0.0, 360.0)`.
    pub h: f32,
    /// HSL saturation in `[0.0, 100.0]`.
    pub s: f32,
    /// HSL lightness in `[0.0, 100.0]`.
    pub l: f32,
    /// HSV saturation in `[0.0, 1.0]` for the 2D SV square.
    pub sv_s: f32,
    /// HSV value in `[0.0, 1.0]` for the 2D SV square.
    pub sv_v: f32,
    pub hex_text: String,
    pub r_text: String,
    pub g_text: String,
    pub b_text: String,
    pub h_text: String,
    pub s_text: String,
    pub l_text: String,
    pub syncing_inputs: bool,
    pub dragging_sv: bool,
    pub dragging_channel: Option<ColorChannel>,
    pub validation_error: Option<String>,
}

impl Default for ColorPickerDialogState {
    fn default() -> Self {
        Self::new(ColorPickerTarget::default(), (0x44, 0x72, 0xC4))
    }
}

impl ColorPickerDialogState {
    /// Creates a new Color Picker state initialized to `initial_rgb`.
    #[must_use]
    pub fn new(target: ColorPickerTarget, initial_rgb: (u8, u8, u8)) -> Self {
        let mut st = Self {
            target,
            original_rgb: initial_rgb,
            r: initial_rgb.0,
            g: initial_rgb.1,
            b: initial_rgb.2,
            h: 0.0,
            s: 0.0,
            l: 0.0,
            sv_s: 0.0,
            sv_v: 0.0,
            hex_text: String::new(),
            r_text: String::new(),
            g_text: String::new(),
            b_text: String::new(),
            h_text: String::new(),
            s_text: String::new(),
            l_text: String::new(),
            syncing_inputs: false,
            dragging_sv: false,
            dragging_channel: None,
            validation_error: None,
        };
        st.set_from_rgb(initial_rgb.0, initial_rgb.1, initial_rgb.2);
        st
    }

    /// Creates state from an optional hex/color string (`"#RRGGBB"`, `"RRGGBB"`, `"auto"`, `"clear"`).
    #[must_use]
    pub fn from_optional_color(target: ColorPickerTarget, initial: Option<&str>) -> Self {
        let rgb_tuple = initial
            .and_then(parse_hex_rgb)
            .unwrap_or((0x44, 0x72, 0xC4));
        Self::new(target, rgb_tuple)
    }

    /// Updates RGB, HSL, HSV, Hex, and text representations from `(r, g, b)`.
    pub fn set_from_rgb(&mut self, r: u8, g: u8, b: u8) {
        self.r = r;
        self.g = g;
        self.b = b;
        let (h, s, l) = rgb_to_hsl(r, g, b);
        let (hsv_h, sv_s, sv_v) = rgb_to_hsv(r, g, b);
        // Preserve hue when color is achromatic (black/white/gray) if already set meaningfully.
        if sv_s > 0.001 && sv_v > 0.001 {
            self.h = hsv_h;
        } else if s > 0.001 {
            self.h = h;
        }
        self.s = s;
        self.l = l;
        self.sv_s = sv_s;
        self.sv_v = sv_v;
        self.refresh_text_fields();
        self.validation_error = None;
    }

    /// Updates RGB, HSV, Hex, and text representations from `(h, s, l)`.
    pub fn set_from_hsl(&mut self, h: f32, s: f32, l: f32) {
        let h_clamped = h.rem_euclid(360.0);
        let s_clamped = s.clamp(0.0, 100.0);
        let l_clamped = l.clamp(0.0, 100.0);
        let (r, g, b) = hsl_to_rgb(h_clamped, s_clamped, l_clamped);
        self.h = h_clamped;
        self.s = s_clamped;
        self.l = l_clamped;
        self.r = r;
        self.g = g;
        self.b = b;
        let (_, sv_s, sv_v) = rgb_to_hsv(r, g, b);
        self.sv_s = sv_s;
        self.sv_v = sv_v;
        self.refresh_text_fields();
        self.validation_error = None;
    }

    /// Updates RGB, HSL, Hex, and text representations from `(h, sv_s, sv_v)`.
    pub fn set_from_hsv(&mut self, h: f32, sv_s: f32, sv_v: f32) {
        let h_clamped = h.rem_euclid(360.0);
        let s_clamped = sv_s.clamp(0.0, 1.0);
        let v_clamped = sv_v.clamp(0.0, 1.0);
        let (r, g, b) = hsv_to_rgb(h_clamped, s_clamped, v_clamped);
        self.h = h_clamped;
        self.sv_s = s_clamped;
        self.sv_v = v_clamped;
        self.r = r;
        self.g = g;
        self.b = b;
        let (_, hsl_s, hsl_l) = rgb_to_hsl(r, g, b);
        self.s = hsl_s;
        self.l = hsl_l;
        self.refresh_text_fields();
        self.validation_error = None;
    }

    /// Parses `hex` (`#RRGGBB` or `RRGGBB`) and updates all color channels when valid.
    pub fn set_from_hex(&mut self, hex: &str) -> bool {
        let Some((r, g, b)) = parse_hex_rgb(hex) else {
            return false;
        };
        self.set_from_rgb(r, g, b);
        true
    }

    /// Returns the selected 6-digit uppercase hex RGB string without `#` (e.g. `"4472C4"`).
    #[must_use]
    pub fn selected_hex_no_hash(&self) -> String {
        rgb_to_hex(self.r, self.g, self.b)
    }

    /// Returns packed 24-bit `0xRRGGBB` integer for `gpui_kit::rgb(...)`.
    #[must_use]
    pub fn selected_u24(&self) -> u32 {
        (u32::from(self.r) << 16) | (u32::from(self.g) << 8) | u32::from(self.b)
    }

    /// Returns packed 24-bit `0xRRGGBB` integer for the initial color before editing.
    #[must_use]
    pub fn original_u24(&self) -> u32 {
        (u32::from(self.original_rgb.0) << 16)
            | (u32::from(self.original_rgb.1) << 8)
            | u32::from(self.original_rgb.2)
    }

    fn refresh_text_fields(&mut self) {
        self.hex_text = format!("#{}", rgb_to_hex(self.r, self.g, self.b));
        self.r_text = self.r.to_string();
        self.g_text = self.g.to_string();
        self.b_text = self.b.to_string();
        self.h_text = (self.h.round() as i32).rem_euclid(360).to_string();
        self.s_text = (self.s.round() as i32).clamp(0, 100).to_string();
        self.l_text = (self.l.round() as i32).clamp(0, 100).to_string();
    }
}

/// Converts `(r, g, b)` to uppercase 6-digit hex without `#`.
#[must_use]
pub fn rgb_to_hex(r: u8, g: u8, b: u8) -> String {
    format!("{r:02X}{g:02X}{b:02X}")
}

/// Parses `"#RRGGBB"`, `"RRGGBB"`, or `#`-prefixed `"#RGB"` into `(r, g, b)`.
#[must_use]
pub fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let trimmed = raw.trim();
    let has_hash = trimmed.starts_with('#');
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some((r, g, b))
        }
        3 if has_hash => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some((r, g, b))
        }
        _ => None,
    }
}

/// Parses an RGB channel value from decimal (`0..=255`) or `#`-prefixed hex (`#0`..`#ff`).
#[must_use]
pub fn parse_color_channel_u8(raw: &str) -> Option<u8> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.is_empty() || hex.len() > 2 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return u8::from_str_radix(hex, 16).ok();
    }
    trimmed
        .parse::<u16>()
        .ok()
        .filter(|&v| v <= 255)
        .map(|v| v as u8)
}

/// Parses a continuous channel value (e.g. Hue `0..=360`, S/L `0..=100`) from decimal or `#`-prefixed hex.
#[must_use]
pub fn parse_color_channel_f32(raw: &str, max: f32) -> Option<f32> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.is_empty() || hex.len() > 3 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let val = u32::from_str_radix(hex, 16).ok()? as f32;
        return (val <= max).then_some(val);
    }
    trimmed
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && (0.0..=max).contains(v))
}

/// Converts `(r, g, b)` (`0..=255`) into `(h [0..360), s [0..100], l [0..100])`.
#[must_use]
pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d <= 1e-6 {
        return (0.0, 0.0, l * 100.0);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - rf).abs() <= 1e-6 {
        (gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }
    } else if (max - gf).abs() <= 1e-6 {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    };
    h *= 60.0;
    (
        h.rem_euclid(360.0),
        (s * 100.0).clamp(0.0, 100.0),
        (l * 100.0).clamp(0.0, 100.0),
    )
}

fn hue_to_rgb_component(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 0.5 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

/// Converts `(h [0..360), s [0..100], l [0..100])` into `(r, g, b)` (`0..=255`).
#[must_use]
pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let h_norm = h.rem_euclid(360.0) / 360.0;
    let s_norm = s.clamp(0.0, 100.0) / 100.0;
    let l_norm = l.clamp(0.0, 100.0) / 100.0;
    if s_norm <= 1e-6 {
        let v = (l_norm * 255.0).round().clamp(0.0, 255.0) as u8;
        return (v, v, v);
    }
    let q = if l_norm < 0.5 {
        l_norm * (1.0 + s_norm)
    } else {
        l_norm + s_norm - l_norm * s_norm
    };
    let p = 2.0 * l_norm - q;
    let r = (hue_to_rgb_component(p, q, h_norm + 1.0 / 3.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    let g = (hue_to_rgb_component(p, q, h_norm) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    let b = (hue_to_rgb_component(p, q, h_norm - 1.0 / 3.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    (r, g, b)
}

/// Converts `(r, g, b)` (`0..=255`) into `(h [0..360), s [0..1], v [0..1])`.
#[must_use]
pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let d = max - min;
    let s = if max <= 1e-6 { 0.0 } else { d / max };
    let h = if d <= 1e-6 {
        0.0
    } else if (max - rf).abs() <= 1e-6 {
        60.0 * (((gf - bf) / d).rem_euclid(6.0))
    } else if (max - gf).abs() <= 1e-6 {
        60.0 * ((bf - rf) / d + 2.0)
    } else {
        60.0 * ((rf - gf) / d + 4.0)
    };
    (h.rem_euclid(360.0), s.clamp(0.0, 1.0), max.clamp(0.0, 1.0))
}

/// Converts `(h [0..360), s [0..1], v [0..1])` into `(r, g, b)` (`0..=255`).
#[must_use]
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h_deg = h.rem_euclid(360.0);
    let s_c = s.clamp(0.0, 1.0);
    let v_c = v.clamp(0.0, 1.0);
    let c = v_c * s_c;
    let x = c * (1.0 - ((h_deg / 60.0) % 2.0 - 1.0).abs());
    let m = v_c - c;
    let (r1, g1, b1) = match (h_deg / 60.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// Maps any `(r, g, b)` color to the nearest OOXML `ST_HighlightColor` token.
#[must_use]
pub fn nearest_highlight_token(r: u8, g: u8, b: u8) -> &'static str {
    const PALETTE: &[(&str, u8, u8, u8)] = &[
        ("yellow", 255, 255, 0),
        ("green", 0, 255, 0),
        ("cyan", 0, 255, 255),
        ("magenta", 255, 0, 255),
        ("blue", 0, 0, 255),
        ("red", 255, 0, 0),
        ("darkBlue", 0, 0, 128),
        ("darkCyan", 0, 128, 128),
        ("darkGreen", 0, 128, 0),
        ("darkMagenta", 128, 0, 128),
        ("darkRed", 128, 0, 0),
        ("darkYellow", 128, 128, 0),
        ("darkGray", 128, 128, 128),
        ("lightGray", 211, 211, 211),
        ("black", 0, 0, 0),
        ("white", 255, 255, 255),
    ];
    let mut best_name = "yellow";
    let mut best_dist = i64::MAX;
    for &(name, pr, pg, pb) in PALETTE {
        let dr = i64::from(r) - i64::from(pr);
        let dg = i64::from(g) - i64::from(pg);
        let db = i64::from(b) - i64::from(pb);
        let dist = dr * dr + dg * dg + db * db;
        if dist < best_dist {
            best_dist = dist;
            best_name = name;
        }
    }
    best_name
}

fn hsla_from_rgb(r: u8, g: u8, b: u8) -> Hsla {
    let packed = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
    rgb(packed).into()
}

fn render_sv_square(st: &ColorPickerDialogState, weak: WeakEntity<AppWorkspaceView>) -> AnyElement {
    let hue = st.h;
    let marker_s = st.sv_s;
    let marker_v = st.sv_v;
    let bounds_cell = Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
    let bounds_paint = Rc::clone(&bounds_cell);
    let w_down = weak.clone();
    let w_move = weak.clone();
    let w_up = weak;
    let b_down = Rc::clone(&bounds_cell);
    let b_move = Rc::clone(&bounds_cell);

    div()
        .id("cp-sv-square")
        .w(px(COLOR_PICKER_SV_WIDTH_PX))
        .h(px(COLOR_PICKER_SV_HEIGHT_PX))
        .flex_shrink_0()
        .rounded_sm()
        .overflow_hidden()
        .border_1()
        .border_color(rgb(0x9CA3AF))
        .child(
            canvas(
                move |bounds, _, _| {
                    bounds_paint.set(bounds);
                },
                move |bounds, _, window, _| {
                    let cols = 32usize;
                    let rows = 24usize;
                    let cell_w = f32::from(bounds.size.width) / (cols as f32);
                    let cell_h = f32::from(bounds.size.height) / (rows as f32);
                    for row in 0..rows {
                        let v = 1.0 - ((row as f32 + 0.5) / (rows as f32));
                        for col in 0..cols {
                            let s = (col as f32 + 0.5) / (cols as f32);
                            let (cr, cg, cb) = hsv_to_rgb(hue, s, v);
                            let quad_bounds = Bounds::new(
                                point(
                                    bounds.origin.x + px(col as f32 * cell_w),
                                    bounds.origin.y + px(row as f32 * cell_h),
                                ),
                                size(px(cell_w + 0.75), px(cell_h + 0.75)),
                            );
                            window.paint_quad(fill(quad_bounds, hsla_from_rgb(cr, cg, cb)));
                        }
                    }
                    let mx = bounds.origin.x + px(marker_s * f32::from(bounds.size.width));
                    let my = bounds.origin.y + px((1.0 - marker_v) * f32::from(bounds.size.height));
                    let outer =
                        Bounds::new(point(mx - px(5.0), my - px(5.0)), size(px(10.0), px(10.0)));
                    let inner =
                        Bounds::new(point(mx - px(3.0), my - px(3.0)), size(px(6.0), px(6.0)));
                    window.paint_quad(fill(outer, rgb(0xFFFFFF)));
                    window.paint_quad(fill(inner, rgb(0x111827)));
                },
            )
            .size_full(),
        )
        .on_mouse_down(
            MouseButton::Left,
            move |ev: &MouseDownEvent, window, app| {
                let b = b_down.get();
                update_sv_from_pointer(&w_down, b, ev.position, true, window, app);
            },
        )
        .on_mouse_move(move |ev: &MouseMoveEvent, window, app| {
            let b = b_move.get();
            update_sv_from_pointer(&w_move, b, ev.position, false, window, app);
        })
        .on_mouse_up(MouseButton::Left, move |_, _, app| {
            let _ = w_up.update(app, |view, _| {
                view.dialog_host.color_picker.dragging_sv = false;
            });
        })
        .into_any_element()
}

fn update_sv_from_pointer(
    weak: &WeakEntity<AppWorkspaceView>,
    bounds: Bounds<Pixels>,
    pos: gpui_kit::Point<Pixels>,
    start_drag: bool,
    window: &mut Window,
    app: &mut App,
) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let sx = ((f32::from(pos.x) - f32::from(bounds.origin.x)) / w).clamp(0.0, 1.0);
    let vy = (1.0 - (f32::from(pos.y) - f32::from(bounds.origin.y)) / h).clamp(0.0, 1.0);
    let _ = weak.update(app, |view, cx| {
        if start_drag {
            view.dialog_host.color_picker.dragging_sv = true;
        } else if !view.dialog_host.color_picker.dragging_sv {
            return;
        }
        let hue = view.dialog_host.color_picker.h;
        view.dialog_host.color_picker.set_from_hsv(hue, sx, vy);
        sync_color_picker_inputs(view, window, cx);
        cx.notify();
    });
}

fn channel_fraction(st: &ColorPickerDialogState, ch: ColorChannel) -> f32 {
    match ch {
        ColorChannel::Red => f32::from(st.r) / 255.0,
        ColorChannel::Green => f32::from(st.g) / 255.0,
        ColorChannel::Blue => f32::from(st.b) / 255.0,
        ColorChannel::Hue => (st.h / 360.0).clamp(0.0, 1.0),
        ColorChannel::Saturation => (st.s / 100.0).clamp(0.0, 1.0),
        ColorChannel::Lightness => (st.l / 100.0).clamp(0.0, 1.0),
    }
}

fn channel_sample_rgb(st: &ColorPickerDialogState, ch: ColorChannel, t: f32) -> (u8, u8, u8) {
    let tc = t.clamp(0.0, 1.0);
    match ch {
        ColorChannel::Red => ((tc * 255.0).round() as u8, st.g, st.b),
        ColorChannel::Green => (st.r, (tc * 255.0).round() as u8, st.b),
        ColorChannel::Blue => (st.r, st.g, (tc * 255.0).round() as u8),
        ColorChannel::Hue => hsv_to_rgb(tc * 359.9, 1.0, 1.0),
        ColorChannel::Saturation => hsl_to_rgb(st.h, tc * 100.0, st.l),
        ColorChannel::Lightness => hsl_to_rgb(st.h, st.s, tc * 100.0),
    }
}

fn render_channel_bar(
    id: &'static str,
    channel: ColorChannel,
    st: &ColorPickerDialogState,
    weak: WeakEntity<AppWorkspaceView>,
) -> AnyElement {
    let frac = channel_fraction(st, channel).clamp(0.0, 1.0);
    let snapshot = st.clone();
    let bounds_cell = Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
    let bounds_paint = Rc::clone(&bounds_cell);
    let w_down = weak.clone();
    let w_move = weak.clone();
    let w_up = weak;
    let b_down = Rc::clone(&bounds_cell);
    let b_move = Rc::clone(&bounds_cell);

    div()
        .id(id)
        .flex_1()
        .min_w(px(COLOR_PICKER_CHANNEL_BAR_MIN_WIDTH_PX))
        .h(px(18.0))
        .rounded_xs()
        .overflow_hidden()
        .border_1()
        .border_color(rgb(0x9CA3AF))
        .child(
            canvas(
                move |bounds, _, _| bounds_paint.set(bounds),
                move |bounds, _, window, _| {
                    let steps = 24usize;
                    let w_px = f32::from(bounds.size.width);
                    let seg_w = w_px / (steps as f32);
                    for i in 0..steps {
                        let t = (i as f32 + 0.5) / (steps as f32);
                        let (cr, cg, cb) = channel_sample_rgb(&snapshot, channel, t);
                        let seg_bounds = Bounds::new(
                            point(bounds.origin.x + px(i as f32 * seg_w), bounds.origin.y),
                            size(px(seg_w + 0.75), bounds.size.height),
                        );
                        window.paint_quad(fill(seg_bounds, hsla_from_rgb(cr, cg, cb)));
                    }
                    let tx_rel = (frac * w_px).clamp(3.0, (w_px - 3.0).max(3.0));
                    let tx = bounds.origin.x + px(tx_rel);
                    let outer_thumb = Bounds::new(
                        point(tx - px(3.0), bounds.origin.y),
                        size(px(6.0), bounds.size.height),
                    );
                    let inner_thumb = Bounds::new(
                        point(tx - px(2.0), bounds.origin.y + px(1.0)),
                        size(px(4.0), (bounds.size.height - px(2.0)).max(px(1.0))),
                    );
                    window.paint_quad(fill(outer_thumb, rgb(0x111827)));
                    window.paint_quad(fill(inner_thumb, rgb(0xFFFFFF)));
                },
            )
            .size_full(),
        )
        .on_mouse_down(
            MouseButton::Left,
            move |ev: &MouseDownEvent, window, app| {
                update_channel_from_pointer(
                    &w_down,
                    channel,
                    b_down.get(),
                    ev.position,
                    true,
                    window,
                    app,
                );
            },
        )
        .on_mouse_move(move |ev: &MouseMoveEvent, window, app| {
            update_channel_from_pointer(
                &w_move,
                channel,
                b_move.get(),
                ev.position,
                false,
                window,
                app,
            );
        })
        .on_mouse_up(MouseButton::Left, move |_, _, app| {
            let _ = w_up.update(app, |view, _| {
                view.dialog_host.color_picker.dragging_channel = None;
            });
        })
        .into_any_element()
}

fn update_channel_from_pointer(
    weak: &WeakEntity<AppWorkspaceView>,
    channel: ColorChannel,
    bounds: Bounds<Pixels>,
    pos: gpui_kit::Point<Pixels>,
    start_drag: bool,
    window: &mut Window,
    app: &mut App,
) {
    let w = f32::from(bounds.size.width);
    if w <= 1.0 {
        return;
    }
    let t = ((f32::from(pos.x) - f32::from(bounds.origin.x)) / w).clamp(0.0, 1.0);
    let _ = weak.update(app, |view, cx| {
        if start_drag {
            view.dialog_host.color_picker.dragging_channel = Some(channel);
        } else if view.dialog_host.color_picker.dragging_channel != Some(channel) {
            return;
        }
        let cp = &mut view.dialog_host.color_picker;
        match channel {
            ColorChannel::Red => cp.set_from_rgb((t * 255.0).round() as u8, cp.g, cp.b),
            ColorChannel::Green => cp.set_from_rgb(cp.r, (t * 255.0).round() as u8, cp.b),
            ColorChannel::Blue => cp.set_from_rgb(cp.r, cp.g, (t * 255.0).round() as u8),
            ColorChannel::Hue => cp.set_from_hsv(t * 359.9, cp.sv_s, cp.sv_v),
            ColorChannel::Saturation => cp.set_from_hsl(cp.h, t * 100.0, cp.l),
            ColorChannel::Lightness => cp.set_from_hsl(cp.h, cp.s, t * 100.0),
        }
        sync_color_picker_inputs(view, window, cx);
        cx.notify();
    });
}

/// Synchronizes all Color Picker text inputs (`cp.hex`, `cp.r`, `cp.g`, `cp.b`, `cp.h`, `cp.s`, `cp.l`)
/// from `view.dialog_host.color_picker`.
pub(crate) fn sync_color_picker_inputs(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    sync_color_picker_inputs_except(view, None, window, cx);
}

fn sync_color_picker_inputs_except(
    view: &mut AppWorkspaceView,
    skip_key: Option<&str>,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    view.dialog_host.color_picker.syncing_inputs = true;
    let cp = view.dialog_host.color_picker.clone();
    let pairs = [
        ("cp.hex", cp.hex_text.as_str()),
        ("cp.r", cp.r_text.as_str()),
        ("cp.g", cp.g_text.as_str()),
        ("cp.b", cp.b_text.as_str()),
        ("cp.h", cp.h_text.as_str()),
        ("cp.s", cp.s_text.as_str()),
        ("cp.l", cp.l_text.as_str()),
    ];
    for (k, val) in pairs {
        if skip_key == Some(k) {
            continue;
        }
        view.dialog_host.set_input_text(k, val, window, cx);
    }
    view.dialog_host.color_picker.syncing_inputs = false;
}

/// Handles a user edit in one of the Color Picker inputs and keeps sibling fields synchronized.
pub(crate) fn apply_color_picker_input_change(
    view: &mut AppWorkspaceView,
    key: &str,
    val: &str,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if view.dialog_host.color_picker.syncing_inputs {
        return;
    }
    let cp = &mut view.dialog_host.color_picker;
    match key {
        "cp.hex" => {
            cp.hex_text = val.to_owned();
            if cp.set_from_hex(val) {
                sync_color_picker_inputs_except(view, Some(key), window, cx);
            }
        }
        "cp.r" | "cp.g" | "cp.b" => {
            if let Some(v) = parse_color_channel_u8(val) {
                let (mut r, mut g, mut b) = (cp.r, cp.g, cp.b);
                match key {
                    "cp.r" => r = v,
                    "cp.g" => g = v,
                    _ => b = v,
                }
                cp.set_from_rgb(r, g, b);
                sync_color_picker_inputs_except(view, Some(key), window, cx);
            }
        }
        "cp.h" | "cp.s" | "cp.l" => {
            let max = if key == "cp.h" { 360.0 } else { 100.0 };
            if let Some(num) = parse_color_channel_f32(val, max) {
                let (mut h, mut s, mut l) = (cp.h, cp.s, cp.l);
                match key {
                    "cp.h" => h = num,
                    "cp.s" => s = num,
                    _ => l = num,
                }
                cp.set_from_hsl(h, s, l);
                sync_color_picker_inputs_except(view, Some(key), window, cx);
            }
        }
        _ => {}
    }
}

fn step_color_channel_scroll(
    view: &mut AppWorkspaceView,
    input_key: &'static str,
    delta_steps: i32,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cp = &mut view.dialog_host.color_picker;
    match input_key {
        "cp.r" => {
            let next = (i32::from(cp.r) + delta_steps).clamp(0, 255) as u8;
            cp.set_from_rgb(next, cp.g, cp.b);
        }
        "cp.g" => {
            let next = (i32::from(cp.g) + delta_steps).clamp(0, 255) as u8;
            cp.set_from_rgb(cp.r, next, cp.b);
        }
        "cp.b" => {
            let next = (i32::from(cp.b) + delta_steps).clamp(0, 255) as u8;
            cp.set_from_rgb(cp.r, cp.g, next);
        }
        "cp.h" => {
            let next = (cp.h + delta_steps as f32).clamp(0.0, 360.0);
            cp.set_from_hsl(next, cp.s, cp.l);
        }
        "cp.s" => {
            let next = (cp.s + delta_steps as f32).clamp(0.0, 100.0);
            cp.set_from_hsl(cp.h, next, cp.l);
        }
        "cp.l" => {
            let next = (cp.l + delta_steps as f32).clamp(0.0, 100.0);
            cp.set_from_hsl(cp.h, cp.s, next);
        }
        _ => return,
    }
    sync_color_picker_inputs(view, window, cx);
    cx.notify();
}

struct ChannelRowSpec {
    label: String,
    bar_id: &'static str,
    input_key: &'static str,
    channel: ColorChannel,
}

fn channel_row(
    spec: ChannelRowSpec,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let w_scroll = weak.clone();
    let input_key = spec.input_key;
    let input_box = div()
        .id(SharedString::from(format!("cp-scroll-{input_key}")))
        .flex_shrink_0()
        .on_scroll(move |ev: &ScrollEvent, window, app| {
            let dir = super::steppers_previews::scroll_direction_from_delta(ev.delta);
            if dir == 0 {
                return;
            }
            app.stop_propagation();
            window.prevent_default();
            let mult = if ev.modifiers.shift { 10 } else { 1 };
            let _ = w_scroll.update(app, |view, cx| {
                step_color_channel_scroll(view, input_key, dir * mult, window, cx);
            });
        })
        .child(input_control(
            &ws.dialog_host,
            input_key,
            COLOR_PICKER_CHANNEL_INPUT_WIDTH_PX,
        ));

    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .gap_2()
        .items_center()
        .child(
            div()
                .w(px(COLOR_PICKER_CHANNEL_LABEL_WIDTH_PX))
                .flex_shrink_0()
                .text_xs()
                .child(spec.label),
        )
        .child(render_channel_bar(
            spec.bar_id,
            spec.channel,
            &ws.dialog_host.color_picker,
            weak,
        ))
        .child(input_box)
        .into_any_element()
}

fn build_color_preview_column(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.color_picker;
    let comparison_block = v_flex()
        .w(px(COLOR_PICKER_SWATCH_BLOCK_WIDTH_PX))
        .flex_shrink_0()
        .gap_1()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .justify_center()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("colorPicker.newColor")),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .justify_center()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("colorPicker.currentColor")),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .h(px(39.0))
                .rounded_sm()
                .overflow_hidden()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().flex_1().h_full().bg(rgb(st.selected_u24())))
                .child(div().flex_1().h_full().bg(rgb(st.original_u24()))),
        );

    let hex_block = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("colorPicker.hex")),
        )
        .child(input_control(
            &ws.dialog_host,
            "cp.hex",
            COLOR_PICKER_HEX_INPUT_WIDTH_PX,
        ));

    v_flex()
        .w(px(COLOR_PICKER_SV_WIDTH_PX))
        .flex_shrink_0()
        .gap_3()
        .child(render_sv_square(st, weak))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_end()
                .justify_between()
                .gap_3()
                .child(comparison_block)
                .child(hex_block),
        )
        .into_any_element()
}

fn build_channel_sliders_column(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let rgb_section = v_flex()
        .w_full()
        .min_w_0()
        .gap_1p5()
        .child(section_heading(cat.translate("colorPicker.rgbSection"), cx))
        .child(channel_row(
            ChannelRowSpec {
                label: cat.translate("colorPicker.red"),
                bar_id: "cp-bar-r",
                input_key: "cp.r",
                channel: ColorChannel::Red,
            },
            ws,
            weak.clone(),
            cx,
        ))
        .child(channel_row(
            ChannelRowSpec {
                label: cat.translate("colorPicker.green"),
                bar_id: "cp-bar-g",
                input_key: "cp.g",
                channel: ColorChannel::Green,
            },
            ws,
            weak.clone(),
            cx,
        ))
        .child(channel_row(
            ChannelRowSpec {
                label: cat.translate("colorPicker.blue"),
                bar_id: "cp-bar-b",
                input_key: "cp.b",
                channel: ColorChannel::Blue,
            },
            ws,
            weak.clone(),
            cx,
        ));

    let hsl_section = v_flex()
        .w_full()
        .min_w_0()
        .gap_1p5()
        .child(section_heading(cat.translate("colorPicker.hslSection"), cx))
        .child(channel_row(
            ChannelRowSpec {
                label: cat.translate("colorPicker.hue"),
                bar_id: "cp-bar-hue",
                input_key: "cp.h",
                channel: ColorChannel::Hue,
            },
            ws,
            weak.clone(),
            cx,
        ))
        .child(channel_row(
            ChannelRowSpec {
                label: cat.translate("colorPicker.saturation"),
                bar_id: "cp-bar-s",
                input_key: "cp.s",
                channel: ColorChannel::Saturation,
            },
            ws,
            weak.clone(),
            cx,
        ))
        .child(channel_row(
            ChannelRowSpec {
                label: cat.translate("colorPicker.lightness"),
                bar_id: "cp-bar-l",
                input_key: "cp.l",
                channel: ColorChannel::Lightness,
            },
            ws,
            weak,
            cx,
        ));

    v_flex()
        .flex_1()
        .min_w_0()
        .gap_3()
        .child(rgb_section)
        .child(hsl_section)
        .into_any_element()
}

/// Builds body + footer for [`ActiveDialog::ColorPicker`].
pub(super) fn build_color_picker_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.color_picker;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let columns = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_start()
        .gap(px(COLOR_PICKER_COLUMN_GAP_PX))
        .child(build_color_preview_column(ws, weak.clone(), cat, cx))
        .child(build_channel_sliders_column(ws, weak.clone(), cat, cx))
        .into_any_element();
    body.push(columns);

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                confirm_color_picker_dialog(view, window, cx);
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| {
                cancel_color_picker_dialog(view, window, cx);
            });
        },
    );
    (body, footer)
}

/// Applies the chosen color to `target` and either closes the modal or returns to `return_dialog`.
pub(crate) fn confirm_color_picker_dialog(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    let cp = view.dialog_host.color_picker.clone();
    let hex = cp.selected_hex_no_hash();
    match cp.target {
        ColorPickerTarget::Slot(slot_id) => {
            let param = if slot_id == "text.highlight" {
                serde_json::Value::String(nearest_highlight_token(cp.r, cp.g, cp.b).to_owned())
            } else {
                serde_json::Value::String(hex)
            };
            super::close_active_modal(view, window, cx);
            super::run_on_workspace_window(view, cx, move |ws, ws_win, ws_cx| {
                ws.activate_chrome_slot(slot_id, Some(param), ws_win, ws_cx);
            });
            true
        }
        ColorPickerTarget::DialogField {
            return_dialog,
            field_key,
        } => {
            apply_hex_to_dialog_field(&mut view.dialog_host, field_key, &hex);
            view.dialog_host.pending_preserve_dialog = Some(return_dialog);
            view.state.chrome.active_dialog = return_dialog;
            view.sync_active_dialog_to_window(window, cx);
            cx.notify();
            true
        }
        ColorPickerTarget::TablePaneBorder => {
            view.dialog_host.table_pane_border_color_hex = hex;
            view.state.chrome.active_dialog = ActiveDialog::None;
            view.sync_active_dialog_to_window(window, cx);
            cx.notify();
            true
        }
        ColorPickerTarget::TablePaneBackground => {
            view.dialog_host.table_pane_cell_fill_hex = hex.clone();
            super::close_active_modal(view, window, cx);
            super::run_on_workspace_window(view, cx, move |ws, ws_win, ws_cx| {
                ws.activate_chrome_slot(
                    "table.cellFill",
                    Some(serde_json::Value::String(hex)),
                    ws_win,
                    ws_cx,
                );
                ws_cx.notify();
            });
            true
        }
    }
}

/// Cancels the Color Picker dialog, returning to `return_dialog` if opened from a parent dialog.
pub(crate) fn cancel_color_picker_dialog(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if let ColorPickerTarget::DialogField { return_dialog, .. } =
        view.dialog_host.color_picker.target
    {
        view.dialog_host.pending_preserve_dialog = Some(return_dialog);
        view.state.chrome.active_dialog = return_dialog;
        view.sync_active_dialog_to_window(window, cx);
        cx.notify();
    } else {
        super::close_active_modal(view, window, cx);
    }
}

fn apply_hex_to_dialog_field(host: &mut super::DialogHost, field_key: &str, hex: &str) {
    match field_key {
        "font.color" => host.font.color_hex = hex.to_owned(),
        "borders.color" => host.borders.color_hex = hex.to_owned(),
        "borders.shading" => host.borders.shading_fill_hex = hex.to_owned(),
        "page_borders.color" => host.page_borders.color_hex = hex.to_owned(),
        "table.cell_fill" => host.table_props.cell_fill_hex = hex.to_owned(),
        "table.border_color" => host.table_props.border_color_hex = hex.to_owned(),
        "tstyle.fill" => host.table_style.cell_fill_hex = hex.to_owned(),
        "tstyle.tbl_fill" => host.table_style.tbl_fill_hex = hex.to_owned(),
        "tstyle.border_color" => host.table_style.border_color_hex = hex.to_owned(),
        "tstyle.text_color" => host.table_style.text_color_hex = hex.to_owned(),
        "style.new_color" => host.new_style.color_hex = hex.to_owned(),
        "style.mod_color" => host.modify_style.color_hex = hex.to_owned(),
        "find.fmt_color" => host.find_replace.set_find_color_text(hex.to_owned()),
        "find.rep_color" => host.find_replace.set_replace_color_text(hex.to_owned()),
        "barcode.fg_hex" => {
            host.barcode.fg_hex_text = hex.to_owned();
            host.barcode.validation_error = None;
        }
        "barcode.bg_hex" => {
            host.barcode.transparent_bg = false;
            host.barcode.bg_hex_text = hex.to_owned();
            host.barcode.validation_error = None;
        }
        "insert_table.border_color" => {
            host.insert_table.border_color_hex = hex.to_owned();
            host.insert_table_error = None;
        }
        "shape.fill_hex" => {
            host.shape_properties.no_fill = false;
            host.shape_properties.fill_hex_text = hex.to_owned();
            host.shape_properties.validation_error = None;
        }
        "shape.stroke_hex" => {
            host.shape_properties.no_stroke = false;
            host.shape_properties.stroke_hex_text = hex.to_owned();
            host.shape_properties.validation_error = None;
        }
        "watermark.color" => {
            host.watermark.color_hex = hex.to_owned();
            host.watermark.validation_error = None;
        }
        _ => {}
    }
}

/// Reusable color selector button (swatch preview + dropdown of presets + "More Colors...")
/// shared across modal dialogs and side panes.
#[must_use]
pub(crate) fn render_dialog_color_selector(
    id: &'static str,
    current_hex: &str,
    swatches: &'static [ColorSwatch],
    cat: &Catalog,
    on_select: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    on_more_colors: impl Fn(&mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let parsed = parse_hex_rgb(current_hex);
    let display_label = match parsed {
        Some((r, g, b)) => format!("#{}", rgb_to_hex(r, g, b)),
        None if current_hex.eq_ignore_ascii_case("auto") => cat.translate("colorPicker.automatic"),
        None => cat.translate("colorPicker.noColor"),
    };
    let swatch_items: Vec<(String, &'static str, u32)> = swatches
        .iter()
        .map(|s| (cat.translate(s.label_key), s.payload, s.rgb_hex))
        .collect();
    let more_label = cat.translate("colorPicker.moreColors");

    let preview_box = match parsed {
        Some((r, g, b)) => div()
            .w(px(14.0))
            .h(px(14.0))
            .rounded_xs()
            .border_1()
            .border_color(cx.theme().border)
            .bg(hsla_from_rgb(r, g, b)),
        None if current_hex.eq_ignore_ascii_case("auto") => div()
            .w(px(14.0))
            .h(px(14.0))
            .rounded_xs()
            .border_1()
            .border_color(cx.theme().border)
            .bg(rgb(0x111827)),
        None => div()
            .w(px(14.0))
            .h(px(14.0))
            .rounded_xs()
            .border_1()
            .border_color(cx.theme().border)
            .bg(rgb(0xFFFFFF)),
    };

    Button::new(id)
        .small()
        .outline()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(preview_box)
                .child(div().text_xs().child(display_label))
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            for (idx, (label, payload, rgb_hex)) in swatch_items.iter().enumerate() {
                let cb = on_select.clone();
                let val = (*payload).to_owned();
                let hex = *rgb_hex;
                let text = label.clone();
                let item = PopupMenuItem::element(move |_, cx| {
                    h_flex()
                        .id(SharedString::from(format!("{id}-sw-{idx}")))
                        .flex_row_dir(cx)
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .w(px(14.0))
                                .h(px(14.0))
                                .rounded_xs()
                                .border_1()
                                .border_color(cx.theme().border)
                                .bg(rgb(hex)),
                        )
                        .child(div().text_xs().child(text.clone()))
                })
                .on_click(move |_, window, cx| cb(val.clone(), window, cx));
                menu = menu.item(item);
            }
            let more_cb = on_more_colors.clone();
            menu.separator().item(
                PopupMenuItem::new(more_label.clone())
                    .icon(lucide_15_icon(IconName::Palette))
                    .on_click(move |_, window, cx| more_cb(window, cx)),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{
        COLOR_PICKER_CHANNEL_BAR_MIN_WIDTH_PX, COLOR_PICKER_CHANNEL_INPUT_WIDTH_PX,
        COLOR_PICKER_CHANNEL_LABEL_WIDTH_PX, COLOR_PICKER_COLUMN_GAP_PX,
        COLOR_PICKER_DIALOG_HEIGHT_PX, COLOR_PICKER_DIALOG_WIDTH_PX,
        COLOR_PICKER_HEX_INPUT_WIDTH_PX, COLOR_PICKER_SV_HEIGHT_PX, COLOR_PICKER_SV_WIDTH_PX,
        COLOR_PICKER_SWATCH_BLOCK_WIDTH_PX, ColorChannel, ColorPickerDialogState,
        ColorPickerTarget, channel_fraction, hsl_to_rgb, hsv_to_rgb, nearest_highlight_token,
        parse_hex_rgb, rgb_to_hex, rgb_to_hsl, rgb_to_hsv,
    };

    #[test]
    fn rgb_hsl_hsv_hex_roundtrips_are_accurate() {
        for (r, g, b) in [
            (0, 0, 0),
            (255, 255, 255),
            (255, 0, 0),
            (0, 255, 0),
            (0, 0, 255),
            (0x44, 0x72, 0xC4),
            (0xED, 0x7D, 0x31),
        ] {
            let hex = rgb_to_hex(r, g, b);
            assert_eq!(parse_hex_rgb(&hex), Some((r, g, b)));
            assert_eq!(parse_hex_rgb(&format!("#{hex}")), Some((r, g, b)));

            let (h, s, l) = rgb_to_hsl(r, g, b);
            let (r2, g2, b2) = hsl_to_rgb(h, s, l);
            assert!(
                (i16::from(r) - i16::from(r2)).abs() <= 1
                    && (i16::from(g) - i16::from(g2)).abs() <= 1
                    && (i16::from(b) - i16::from(b2)).abs() <= 1,
                "HSL roundtrip mismatch for ({r},{g},{b}) -> ({h},{s},{l}) -> ({r2},{g2},{b2})"
            );

            let (vh, vs, vv) = rgb_to_hsv(r, g, b);
            let (r3, g3, b3) = hsv_to_rgb(vh, vs, vv);
            assert!(
                (i16::from(r) - i16::from(r3)).abs() <= 1
                    && (i16::from(g) - i16::from(g3)).abs() <= 1
                    && (i16::from(b) - i16::from(b3)).abs() <= 1,
                "HSV roundtrip mismatch for ({r},{g},{b})"
            );
        }
        assert_eq!(parse_hex_rgb("auto"), None);
        assert_eq!(parse_hex_rgb("12345"), None);
        assert_eq!(parse_hex_rgb("ZZZZZZ"), None);
    }

    #[test]
    fn color_picker_state_syncs_channels_and_maps_nearest_highlight() {
        let mut st = ColorPickerDialogState::from_optional_color(
            ColorPickerTarget::Slot("text.color"),
            Some("#FF0000"),
        );
        assert_eq!((st.r, st.g, st.b), (255, 0, 0));
        assert_eq!(st.hex_text, "#FF0000");
        assert!((st.h - 0.0).abs() < 1e-3);
        assert!((st.s - 100.0).abs() < 1e-3);
        assert!((st.l - 50.0).abs() < 1e-3);

        st.set_from_hsl(120.0, 100.0, 50.0);
        assert_eq!((st.r, st.g, st.b), (0, 255, 0));
        assert_eq!(st.selected_hex_no_hash(), "00FF00");

        assert!(!st.set_from_hex("bad"));
        assert!(st.set_from_hex("1F4E79"));
        assert_eq!((st.r, st.g, st.b), (0x1F, 0x4E, 0x79));

        assert_eq!(nearest_highlight_token(250, 250, 10), "yellow");
        assert_eq!(nearest_highlight_token(250, 10, 10), "red");
        assert_eq!(nearest_highlight_token(10, 10, 250), "blue");
    }

    #[test]
    fn hex_channel_and_shorthand_parsers_handle_hash_prefixes_and_bounds() {
        assert_eq!(super::parse_color_channel_u8("#ff"), Some(255));
        assert_eq!(super::parse_color_channel_u8("#FF"), Some(255));
        assert_eq!(super::parse_color_channel_u8(" #0a "), Some(10));
        assert_eq!(super::parse_color_channel_u8("#f"), Some(15));
        assert_eq!(super::parse_color_channel_u8("#00"), Some(0));
        assert_eq!(super::parse_color_channel_u8("200"), Some(200));
        assert_eq!(super::parse_color_channel_u8("#1ff"), None);
        assert_eq!(super::parse_color_channel_u8("256"), None);
        assert_eq!(super::parse_color_channel_u8("#"), None);

        assert_eq!(super::parse_color_channel_f32("#ff", 360.0), Some(255.0));
        assert_eq!(super::parse_color_channel_f32("#64", 100.0), Some(100.0));
        assert_eq!(super::parse_color_channel_f32("#ff", 100.0), None);

        assert_eq!(parse_hex_rgb("#f0a"), Some((0xFF, 0x00, 0xAA)));
        assert_eq!(parse_hex_rgb("#abc"), Some((0xAA, 0xBB, 0xCC)));
        assert_eq!(parse_hex_rgb("abc"), None);
    }

    #[test]
    fn channel_fraction_maps_and_clamps_all_channels() {
        let mut st = ColorPickerDialogState {
            r: 0,
            g: 128,
            b: 255,
            h: -15.0,
            s: -5.0,
            l: -20.0,
            ..ColorPickerDialogState::default()
        };
        assert_eq!(channel_fraction(&st, ColorChannel::Red), 0.0);
        assert!((channel_fraction(&st, ColorChannel::Green) - (128.0 / 255.0)).abs() < 1e-5);
        assert_eq!(channel_fraction(&st, ColorChannel::Blue), 1.0);
        assert_eq!(channel_fraction(&st, ColorChannel::Hue), 0.0);
        assert_eq!(channel_fraction(&st, ColorChannel::Saturation), 0.0);
        assert_eq!(channel_fraction(&st, ColorChannel::Lightness), 0.0);

        st.h = 180.0;
        st.s = 50.0;
        st.l = 50.0;
        assert!((channel_fraction(&st, ColorChannel::Hue) - 0.5).abs() < 1e-5);
        assert!((channel_fraction(&st, ColorChannel::Saturation) - 0.5).abs() < 1e-5);
        assert!((channel_fraction(&st, ColorChannel::Lightness) - 0.5).abs() < 1e-5);

        st.h = 420.0;
        st.s = 150.0;
        st.l = 200.0;
        assert_eq!(channel_fraction(&st, ColorChannel::Hue), 1.0);
        assert_eq!(channel_fraction(&st, ColorChannel::Saturation), 1.0);
        assert_eq!(channel_fraction(&st, ColorChannel::Lightness), 1.0);
    }

    #[test]
    fn color_picker_two_column_layout_fits_dialog_bounds() {
        // Left sub-row: swatch comparison block + 12px gap + hex input fits under SV square.
        let preview_row_w =
            COLOR_PICKER_SWATCH_BLOCK_WIDTH_PX + 12.0 + COLOR_PICKER_HEX_INPUT_WIDTH_PX;
        assert!(preview_row_w <= COLOR_PICKER_SV_WIDTH_PX);

        // Horizontal fit: 40px dialog padding + left col + col gap + min right col.
        let right_min_w = COLOR_PICKER_CHANNEL_LABEL_WIDTH_PX
            + 8.0
            + COLOR_PICKER_CHANNEL_BAR_MIN_WIDTH_PX
            + 8.0
            + COLOR_PICKER_CHANNEL_INPUT_WIDTH_PX;
        let min_total_w =
            40.0 + COLOR_PICKER_SV_WIDTH_PX + COLOR_PICKER_COLUMN_GAP_PX + right_min_w;
        assert!(min_total_w <= COLOR_PICKER_DIALOG_WIDTH_PX);

        // Vertical fit: both columns plus body padding, footer, and optional error banner.
        let left_col_h = COLOR_PICKER_SV_HEIGHT_PX + 12.0 + 60.0;
        let per_section_h = 24.0 + 3.0 * 39.2 + 3.0 * 6.0;
        let right_col_h = 2.0 * per_section_h + 12.0;
        let chrome_and_error_h = 24.0 + 64.0 + 50.0;
        assert!(left_col_h + chrome_and_error_h <= COLOR_PICKER_DIALOG_HEIGHT_PX);
        assert!(right_col_h + chrome_and_error_h <= COLOR_PICKER_DIALOG_HEIGHT_PX);
    }

    #[test]
    fn apply_hex_to_dialog_field_updates_find_and_replace_colors() {
        use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
        use rocx_contracts::CommandId;
        use rocx_i18n::{Locale, catalog};
        use serde_json::json;

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "alpha beta" }),
            ))
            .expect("insert text");

        let mut host = super::super::DialogHost::default();
        host.find_replace.find_text = "alpha".to_owned();
        assert_eq!(
            host.find_replace
                .execute_find(&mut session, catalog(Locale::En))
                .expect("find"),
            1
        );
        assert!(!host.find_replace.matches.is_empty());

        super::apply_hex_to_dialog_field(&mut host, "find.rep_color", "1F4E79");
        assert_eq!(
            host.find_replace.replace_format.color_hex.as_deref(),
            Some("1F4E79")
        );
        assert_eq!(host.find_replace.replace_color_text, "1F4E79");
        assert_eq!(host.find_replace.matches.len(), 1);

        super::apply_hex_to_dialog_field(&mut host, "find.fmt_color", "C00000");
        assert_eq!(
            host.find_replace.find_format.color_hex.as_deref(),
            Some("C00000")
        );
        assert_eq!(host.find_replace.find_color_text, "C00000");
        assert!(host.find_replace.matches.is_empty());

        super::apply_hex_to_dialog_field(&mut host, "barcode.fg_hex", "112233");
        assert_eq!(host.barcode.fg_hex_text, "112233");
        host.barcode.transparent_bg = true;
        super::apply_hex_to_dialog_field(&mut host, "barcode.bg_hex", "AABBCC");
        assert!(!host.barcode.transparent_bg);
        assert_eq!(host.barcode.bg_hex_text, "AABBCC");
        super::apply_hex_to_dialog_field(&mut host, "insert_table.border_color", "445566");
        assert_eq!(host.insert_table.border_color_hex, "445566");
    }
}
