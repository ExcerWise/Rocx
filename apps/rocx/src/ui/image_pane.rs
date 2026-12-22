//! Contextual Image Settings side pane (`ActivePanel::ImageSettings`).

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::slider::{Slider, SliderState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use rocx_commands::{CommandRequest, EditorSession};
use rocx_contracts::{CommandId, ImageColorMode, ImageEffectsSpec, NodeId, PartId};
use rocx_i18n::{Catalog, Locale, catalog};
use rocx_layout::{
    CropRectFraction, SectionContentBoundsPt, fit_image_size_to_bounds_pt,
    probe_image_natural_size_pt, resolve_section_content_size_pt,
};
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    OoxmlElement, OoxmlNode, OoxmlPackage, TargetMode, XmlNamespace, read_drawing_decorative,
    read_drawing_effects,
};
use serde_json::json;

use crate::measurement::{MeasurementSystem, eval_length_pt, format_length};
use crate::state::ActivePanel;
use crate::ui::ribbon::{SidePaneLogicalDividerEdge, pane_header};
use crate::ui::slot_widgets::{CustomUiDispatcher, lucide_15_icon};
use crate::ui::status_bar::story_part_ref;
use crate::ui::theme::ChromeUiTokens;

const EMU_PER_PT: f64 = 12_700.0;
const MIN_SIDEBAR_EMU: i64 = 9_525;
const MAX_SIDEBAR_EMU: i64 = 27_273_042_316_900;
const FULL_CIRCLE_60K: i32 = 21_600_000;
const QUARTER_TURN_60K: i32 = 5_400_000;
const MIN_DIM_PT: f64 = 0.5;
const MAX_DIM_PT: f64 = 1584.0;
const ASVG_NS: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";

/// WordprocessingML drawing wrapping styles supported by the Image Settings sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageWrapStyle {
    Inline,
    Square,
    Tight,
    Through,
    TopAndBottom,
    InFrontOfText,
    BehindText,
}

impl ImageWrapStyle {
    /// Ordered list of all 7 wrapping styles shown in the dropdown menu.
    pub const ALL: [Self; 7] = [
        Self::Inline,
        Self::Square,
        Self::Tight,
        Self::Through,
        Self::TopAndBottom,
        Self::InFrontOfText,
        Self::BehindText,
    ];

    /// Three quick-access wrapping styles displayed as visual schematic tiles.
    pub const PRIMARY_TILES: [Self; 3] = [Self::Inline, Self::Square, Self::Tight];

    /// Returns the `image.wrap` command `"mode"` wire string.
    #[must_use]
    pub const fn wire_mode(self) -> &'static str {
        match self {
            Self::Inline => "inline",
            Self::Square => "square",
            Self::Tight => "tight",
            Self::Through => "through",
            Self::TopAndBottom => "topAndBottom",
            Self::InFrontOfText => "inFrontOfText",
            Self::BehindText => "behindText",
        }
    }

    /// Returns the `rocx-i18n` localization key for this wrapping style.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Inline => "imageWrap.inline",
            Self::Square => "imageWrap.square",
            Self::Tight => "imageWrap.tight",
            Self::Through => "imageWrap.through",
            Self::TopAndBottom => "imageWrap.topAndBottom",
            Self::InFrontOfText => "imageWrap.inFrontOfText",
            Self::BehindText => "imageWrap.behindText",
        }
    }

    /// Returns `true` when represented by one of the three inline schematic tiles.
    #[must_use]
    pub const fn is_primary_tile(self) -> bool {
        matches!(self, Self::Inline | Self::Square | Self::Tight)
    }
}

/// Snapshot of the currently selected drawing properties projected for the sidebar.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageSidebarModel {
    pub drawing_id: NodeId,
    pub width_emu: i64,
    pub height_emu: i64,
    pub natural_size_pt: Option<(f64, f64)>,
    pub section_bounds_pt: SectionContentBoundsPt,
    pub opacity_pct: i32,
    pub rotation_60k: i32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub wrap_style: ImageWrapStyle,
    pub crop: CropRectFraction,
    pub alt_text: String,
    pub decorative: bool,
    pub effects: ImageEffectsSpec,
    pub measurement_system: MeasurementSystem,
}

#[derive(Default)]
struct ExtractedDrawingAttrs {
    width_emu: Option<i64>,
    height_emu: Option<i64>,
    is_anchor: bool,
    behind_doc: bool,
    wrap_style: Option<ImageWrapStyle>,
    rotation_60k: i32,
    flip_h: bool,
    flip_v: bool,
    opacity_pct: Option<i32>,
    crop: CropRectFraction,
    raster_rid: Option<String>,
    svg_rid: Option<String>,
    alt_text: Option<String>,
}

mod command;

mod adjust_section;
pub use self::adjust_section::render_image_settings_pane;
pub(crate) use self::adjust_section::render_image_settings_pane_body;
use self::adjust_section::{
    build_cmd, collect_drawing_attrs, find_enclosing_paragraph, pt_to_emu,
    resolve_rel_natural_size_pt, section_heading_el,
};

mod schematic;
use self::schematic::{
    render_accessibility_section, render_replace_and_advanced_section, render_wrap_schematic_tile,
};

/// Callback taking `(ratio_w, ratio_h)`.
pub type CropAspectDispatcher = Rc<dyn Fn(f64, f64, &mut Window, &mut App)>;
/// Callback taking a boolean mode flag (`clockwise` / `horizontal` / `preserve_size`).
pub type FlagDispatcher = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// Callback taking an integer opacity step (`+5` / `-5`).
pub type StepOpacityDispatcher = Rc<dyn Fn(i32, &mut Window, &mut App)>;
/// Callback taking `(delta_deg, ctrl_snap_5)`.
pub type StepRotationDispatcher = Rc<dyn Fn(f64, bool, &mut Window, &mut App)>;
/// Callback selecting an [`ImageWrapStyle`].
pub type WrapStyleDispatcher = Rc<dyn Fn(ImageWrapStyle, &mut Window, &mut App)>;
/// Callback selecting an [`ImageColorMode`].
pub type ColorModeDispatcher = Rc<dyn Fn(ImageColorMode, &mut Window, &mut App)>;

/// Props passed from [`AppWorkspaceView`](super::AppWorkspaceView) to [`render_image_settings_pane`].
pub struct ImagePaneProps<'a> {
    pub locale: Locale,
    pub tokens: ChromeUiTokens,
    pub model: Option<&'a ImageSidebarModel>,
    pub width_input: &'a Entity<InputState>,
    pub height_input: &'a Entity<InputState>,
    pub opacity_input: &'a Entity<InputState>,
    pub rotation_input: &'a Entity<InputState>,
    pub alt_text_input: &'a Entity<InputState>,
    pub opacity_slider: &'a Entity<SliderState>,
    pub rotation_slider: &'a Entity<SliderState>,
    pub brightness_slider: &'a Entity<SliderState>,
    pub contrast_slider: &'a Entity<SliderState>,
    pub saturation_slider: &'a Entity<SliderState>,
    pub gamma_slider: &'a Entity<SliderState>,
    pub lock_aspect: bool,
    pub crop_mode: bool,
    pub on_close: CustomUiDispatcher,
    pub on_toggle_lock_aspect: CustomUiDispatcher,
    pub on_actual_size: CustomUiDispatcher,
    pub on_fit_to_margin: CustomUiDispatcher,
    pub on_toggle_crop_mode: CustomUiDispatcher,
    pub on_apply_crop: CustomUiDispatcher,
    pub on_cancel_crop: CustomUiDispatcher,
    pub on_open_crop_dialog: CustomUiDispatcher,
    pub on_crop_aspect: CropAspectDispatcher,
    pub on_reset_crop: CustomUiDispatcher,
    pub on_step_opacity: StepOpacityDispatcher,
    pub on_step_rotation: StepRotationDispatcher,
    pub on_select_color_mode: ColorModeDispatcher,
    pub on_reset_effects: CustomUiDispatcher,
    pub on_rotate_90: FlagDispatcher,
    pub on_flip: FlagDispatcher,
    pub on_select_wrap: WrapStyleDispatcher,
    pub on_toggle_decorative: FlagDispatcher,
    pub on_replace_image: FlagDispatcher,
    pub on_show_advanced: CustomUiDispatcher,
}

const COLOR_MODES: [ImageColorMode; 6] = [
    ImageColorMode::Normal,
    ImageColorMode::Grayscale,
    ImageColorMode::BlackWhite,
    ImageColorMode::Washout,
    ImageColorMode::Sepia,
    ImageColorMode::Invert,
];

#[cfg(test)]
mod tests;
