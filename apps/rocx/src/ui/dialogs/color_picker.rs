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

mod channel_bar;
#[cfg(test)]
use self::channel_bar::channel_fraction;
pub(crate) use self::channel_bar::{apply_color_picker_input_change, sync_color_picker_inputs};
use self::channel_bar::{channel_row, hsla_from_rgb, render_sv_square};
pub use self::channel_bar::{
    hsl_to_rgb, hsv_to_rgb, nearest_highlight_token, parse_color_channel_f32,
    parse_color_channel_u8, parse_hex_rgb, rgb_to_hex, rgb_to_hsl, rgb_to_hsv,
};

mod color;
#[cfg(test)]
use self::color::apply_hex_to_dialog_field;
pub(super) use self::color::build_color_picker_dialog;
pub(crate) use self::color::{
    cancel_color_picker_dialog, confirm_color_picker_dialog, render_dialog_color_selector,
};

struct ChannelRowSpec {
    label: String,
    bar_id: &'static str,
    input_key: &'static str,
    channel: ColorChannel,
}

#[cfg(test)]
mod tests;
