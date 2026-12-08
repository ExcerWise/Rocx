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

fn find_enclosing_paragraph(
    elem: &OoxmlElement,
    target: NodeId,
    cur_p: Option<NodeId>,
) -> Option<NodeId> {
    let next_p = if elem.is_wml("p") {
        Some(elem.id)
    } else {
        cur_p
    };
    if elem.id == target {
        return next_p;
    }
    for child in &elem.children {
        if let OoxmlNode::Element(ce) = child
            && let Some(found) = find_enclosing_paragraph(ce, target, next_p)
        {
            return Some(found);
        }
    }
    None
}

fn resolve_rel_natural_size_pt(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    rel_id: &str,
) -> Option<(f64, f64)> {
    let rel = pkg.relationships().find_by_id(Some(part_id), rel_id)?;
    if rel.target_mode != TargetMode::Internal {
        return None;
    }
    let target = rel.resolved_target.as_ref()?;
    let bytes = pkg.raw_part(target)?;
    probe_image_natural_size_pt(bytes, None)
}

fn parse_crop_fraction(el: &OoxmlElement, attr: &str) -> f64 {
    el.attr(&XmlNamespace::None, attr)
        .and_then(|s| s.parse::<f64>().ok())
        .map_or(0.0, |v| (v / 100_000.0).clamp(0.0, 0.99))
}

fn collect_drawing_attrs(drawing: &OoxmlElement) -> ExtractedDrawingAttrs {
    let mut out = ExtractedDrawingAttrs::default();
    let mut stack = vec![drawing];
    while let Some(el) = stack.pop() {
        inspect_drawing_element(el, &mut out);
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    out
}

fn inspect_drawing_element(el: &OoxmlElement, out: &mut ExtractedDrawingAttrs) {
    match el.local_name.as_ref() {
        "anchor" => {
            out.is_anchor = true;
            out.behind_doc = matches!(
                el.attr(&XmlNamespace::None, "behindDoc"),
                Some("1" | "true")
            );
        }
        "wrapSquare" => out.wrap_style = Some(ImageWrapStyle::Square),
        "wrapTight" => out.wrap_style = Some(ImageWrapStyle::Tight),
        "wrapThrough" => out.wrap_style = Some(ImageWrapStyle::Through),
        "wrapTopAndBottom" => out.wrap_style = Some(ImageWrapStyle::TopAndBottom),
        "wrapNone" => {
            out.wrap_style = Some(if out.behind_doc {
                ImageWrapStyle::BehindText
            } else {
                ImageWrapStyle::InFrontOfText
            });
        }
        "extent" if out.width_emu.is_none() => {
            out.width_emu = el
                .attr(&XmlNamespace::None, "cx")
                .and_then(|s| s.parse::<i64>().ok());
            out.height_emu = el
                .attr(&XmlNamespace::None, "cy")
                .and_then(|s| s.parse::<i64>().ok());
        }
        "xfrm" => {
            if let Some(rot) = el
                .attr(&XmlNamespace::None, "rot")
                .and_then(|s| s.parse::<i32>().ok())
            {
                out.rotation_60k = rot.rem_euclid(FULL_CIRCLE_60K);
            }
            out.flip_h = matches!(el.attr(&XmlNamespace::None, "flipH"), Some("1" | "true"));
            out.flip_v = matches!(el.attr(&XmlNamespace::None, "flipV"), Some("1" | "true"));
        }
        "blip" if el.namespace == XmlNamespace::DrawingMl => {
            if out.raster_rid.is_none() {
                out.raster_rid = el.attr(&XmlNamespace::Rels, "embed").map(ToOwned::to_owned);
            }
        }
        "svgBlip" if el.namespace.as_str() == ASVG_NS => {
            if out.svg_rid.is_none() {
                out.svg_rid = el.attr(&XmlNamespace::Rels, "embed").map(ToOwned::to_owned);
            }
        }
        "alphaModFix" => {
            if let Some(amt) = el
                .attr(&XmlNamespace::None, "amt")
                .and_then(|s| s.parse::<f64>().ok())
            {
                out.opacity_pct = Some((amt / 1000.0).round().clamp(0.0, 100.0) as i32);
            }
        }
        "srcRect" => {
            out.crop = CropRectFraction {
                left: parse_crop_fraction(el, "l"),
                top: parse_crop_fraction(el, "t"),
                right: parse_crop_fraction(el, "r"),
                bottom: parse_crop_fraction(el, "b"),
            };
        }
        "docPr" if out.alt_text.is_none() => {
            out.alt_text = el.attr(&XmlNamespace::None, "descr").map(ToOwned::to_owned);
        }
        _ => {}
    }
}

fn pt_to_emu(pt: f64) -> i64 {
    (pt * EMU_PER_PT)
        .round()
        .clamp(MIN_SIDEBAR_EMU as f64, MAX_SIDEBAR_EMU as f64) as i64
}

fn build_cmd(name: &str, params: serde_json::Value) -> CommandRequest {
    CommandRequest::new(
        CommandId::new(name).expect("static valid command id"),
        params,
    )
}

impl ImageSidebarModel {
    /// Reads the currently selected drawing from `session`, returning `None` when no drawing is selected.
    #[must_use]
    pub fn from_session(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Option<Self> {
        let drawing_id = session.selection().selected_drawing()?;
        let part = story_part_ref(session.package(), session.selection().story())?;
        let drawing = find_element_in_part(part, drawing_id)?;
        let attrs = collect_drawing_attrs(drawing);
        let width_emu = attrs.width_emu.filter(|w| *w > 0)?;
        let height_emu = attrs.height_emu.filter(|h| *h > 0)?;

        let pkg = session.package();
        let natural_size_pt = attrs
            .svg_rid
            .as_deref()
            .and_then(|rid| resolve_rel_natural_size_pt(pkg, &part.part_id, rid))
            .or_else(|| {
                attrs
                    .raster_rid
                    .as_deref()
                    .and_then(|rid| resolve_rel_natural_size_pt(pkg, &part.part_id, rid))
            });

        let enclosing_para_id = find_enclosing_paragraph(&part.root, drawing_id, None);
        let section_bounds_pt = resolve_section_content_size_pt(pkg, enclosing_para_id);
        let wrap_style = if !attrs.is_anchor {
            ImageWrapStyle::Inline
        } else {
            attrs.wrap_style.unwrap_or(ImageWrapStyle::Square)
        };

        let decorative = read_drawing_decorative(drawing);
        let effects = read_drawing_effects(drawing);
        Some(Self {
            drawing_id,
            width_emu,
            height_emu,
            natural_size_pt,
            section_bounds_pt,
            opacity_pct: attrs.opacity_pct.unwrap_or(100),
            rotation_60k: attrs.rotation_60k,
            flip_h: attrs.flip_h,
            flip_v: attrs.flip_v,
            wrap_style,
            crop: attrs.crop,
            alt_text: attrs.alt_text.unwrap_or_default(),
            decorative,
            effects,
            measurement_system,
        })
    }

    /// Formats the drawing width in `measurement_system`'s default linear unit (`cm` or `in`).
    #[must_use]
    pub fn formatted_width(&self) -> String {
        format_length(
            self.width_emu as f64 / EMU_PER_PT,
            self.measurement_system.default_length_unit(),
        )
    }

    /// Formats the drawing height in `measurement_system`'s default linear unit (`cm` or `in`).
    #[must_use]
    pub fn formatted_height(&self) -> String {
        format_length(
            self.height_emu as f64 / EMU_PER_PT,
            self.measurement_system.default_length_unit(),
        )
    }

    /// Formats the current opacity percentage (`"100 %"`).
    #[must_use]
    pub fn formatted_opacity(&self) -> String {
        format!("{} %", self.opacity_pct)
    }

    /// Parses user-entered opacity percentage (`"50"`, `"50%"`, `"50 %"`), clamping `0..=100`.
    #[must_use]
    pub fn parse_opacity_input(raw: &str) -> Option<i32> {
        let trimmed = raw.trim().trim_end_matches('%').trim();
        let val: f64 = trimmed.parse().ok()?;
        if !val.is_finite() || val < 0.0 || val > 100.0 {
            return None;
        }
        Some(val.round().clamp(0.0, 100.0) as i32)
    }

    /// Builds an `image.resize` command after editing Width (`edit_width = true`) or Height.
    #[must_use]
    pub fn dimension_change_command(
        &self,
        edit_width: bool,
        raw_text: &str,
        lock_aspect: bool,
    ) -> Option<CommandRequest> {
        let unit = self.measurement_system.default_length_unit();
        let parsed_pt = eval_length_pt(raw_text, unit).ok()?;
        if !parsed_pt.is_finite() || !(MIN_DIM_PT..=MAX_DIM_PT).contains(&parsed_pt) {
            return None;
        }
        let ratio = if self.height_emu > 0 {
            self.width_emu as f64 / self.height_emu as f64
        } else {
            1.0
        };
        let cur_w_pt = self.width_emu as f64 / EMU_PER_PT;
        let cur_h_pt = self.height_emu as f64 / EMU_PER_PT;
        let (new_w_pt, new_h_pt) = match (edit_width, lock_aspect) {
            (true, true) => (parsed_pt, (parsed_pt / ratio).clamp(MIN_DIM_PT, MAX_DIM_PT)),
            (true, false) => (parsed_pt, cur_h_pt),
            (false, true) => ((parsed_pt * ratio).clamp(MIN_DIM_PT, MAX_DIM_PT), parsed_pt),
            (false, false) => (cur_w_pt, parsed_pt),
        };
        Some(build_cmd(
            "image.resize",
            json!({
                "drawingId": self.drawing_id.0,
                "widthEmu": pt_to_emu(new_w_pt),
                "heightEmu": pt_to_emu(new_h_pt),
            }),
        ))
    }

    /// Builds an `image.resize` command restoring physical 100% size (respecting active crop).
    #[must_use]
    pub fn actual_size_command(&self) -> Option<CommandRequest> {
        let (nw_pt, nh_pt) = self.natural_size_pt?;
        let vis_w = (1.0 - self.crop.left - self.crop.right).clamp(0.01, 1.0);
        let vis_h = (1.0 - self.crop.top - self.crop.bottom).clamp(0.01, 1.0);
        let target_w = (nw_pt * vis_w).clamp(MIN_DIM_PT, MAX_DIM_PT);
        let target_h = (nh_pt * vis_h).clamp(MIN_DIM_PT, MAX_DIM_PT);
        Some(build_cmd(
            "image.resize",
            json!({
                "drawingId": self.drawing_id.0,
                "widthEmu": pt_to_emu(target_w),
                "heightEmu": pt_to_emu(target_h),
            }),
        ))
    }

    /// Builds an `image.resize` command fitting the current aspect ratio into the active margin/column bounds.
    #[must_use]
    pub fn fit_to_margin_command(&self) -> CommandRequest {
        let cur_w = (self.width_emu as f64 / EMU_PER_PT).max(1.0);
        let cur_h = (self.height_emu as f64 / EMU_PER_PT).max(1.0);
        let (fit_w, fit_h) = fit_image_size_to_bounds_pt(
            cur_w,
            cur_h,
            self.section_bounds_pt.column_width_pt,
            self.section_bounds_pt.margin_height_pt,
            true,
        );
        build_cmd(
            "image.resize",
            json!({
                "drawingId": self.drawing_id.0,
                "widthEmu": pt_to_emu(fit_w),
                "heightEmu": pt_to_emu(fit_h),
            }),
        )
    }

    /// Builds an `image.opacity` command clamped to `0..=100%`, optionally grouped for undo.
    #[must_use]
    pub fn opacity_command(&self, pct: i32, history_group: Option<u64>) -> CommandRequest {
        let clamped = pct.clamp(0, 100);
        let mut params = json!({
            "drawingId": self.drawing_id.0,
            "opacity1000": clamped * 1000,
        });
        if let Some(group) = history_group
            && let Some(obj) = params.as_object_mut()
        {
            obj.insert("historyGroup".to_owned(), json!(group));
        }
        build_cmd("image.opacity", params)
    }

    /// Builds an `image.transform` command rotating ±90° modulo 360°.
    #[must_use]
    pub fn rotate_90_command(&self, clockwise: bool) -> CommandRequest {
        let delta = if clockwise {
            QUARTER_TURN_60K
        } else {
            -QUARTER_TURN_60K
        };
        let next_rot = (self.rotation_60k + delta).rem_euclid(FULL_CIRCLE_60K);
        build_cmd(
            "image.transform",
            json!({
                "drawingId": self.drawing_id.0,
                "rotation60k": next_rot,
            }),
        )
    }

    /// Builds an `image.transform` command toggling horizontal or vertical flip.
    #[must_use]
    pub fn flip_command(&self, horizontal: bool) -> CommandRequest {
        if horizontal {
            build_cmd(
                "image.transform",
                json!({
                    "drawingId": self.drawing_id.0,
                    "flipH": !self.flip_h,
                }),
            )
        } else {
            build_cmd(
                "image.transform",
                json!({
                    "drawingId": self.drawing_id.0,
                    "flipV": !self.flip_v,
                }),
            )
        }
    }

    /// Builds an `image.wrap` command for `style`.
    #[must_use]
    pub fn wrap_command(&self, style: ImageWrapStyle) -> CommandRequest {
        build_cmd(
            "image.wrap",
            json!({
                "drawingId": self.drawing_id.0,
                "mode": style.wire_mode(),
            }),
        )
    }

    /// Builds an `image.altText` command toggling `<adec:decorative>`.
    #[must_use]
    pub fn decorative_command(&self, decorative: bool) -> CommandRequest {
        build_cmd(
            "image.altText",
            json!({
                "drawingId": self.drawing_id.0,
                "decorative": decorative,
            }),
        )
    }

    /// Builds an `image.altText` command updating `wp:docPr/@descr`.
    #[must_use]
    pub fn alt_text_command(&self, alt_text: &str) -> CommandRequest {
        build_cmd(
            "image.altText",
            json!({
                "drawingId": self.drawing_id.0,
                "altText": alt_text.trim(),
            }),
        )
    }

    /// Builds a partial `image.effects` command with optional undo coalescing `historyGroup`.
    #[must_use]
    pub fn effect_patch_command(
        &self,
        mut patch: serde_json::Map<String, serde_json::Value>,
        history_group: Option<u64>,
    ) -> CommandRequest {
        patch.insert("drawingId".to_owned(), json!(self.drawing_id.0));
        if let Some(group) = history_group {
            patch.insert("historyGroup".to_owned(), json!(group));
        }
        build_cmd("image.effects", serde_json::Value::Object(patch))
    }

    /// Builds an `image.effects` command selecting `mode`.
    #[must_use]
    pub fn color_mode_command(&self, mode: ImageColorMode) -> CommandRequest {
        let mut patch = serde_json::Map::new();
        patch.insert("colorMode".to_owned(), json!(mode.as_id_str()));
        self.effect_patch_command(patch, None)
    }

    /// Builds an `image.effects` command resetting all filters back to identity.
    #[must_use]
    pub fn reset_effects_command(&self) -> CommandRequest {
        build_cmd(
            "image.effects",
            json!({
                "drawingId": self.drawing_id.0,
                "reset": true,
            }),
        )
    }

    /// Builds `[image.crop, image.resize]` to crop centered to `ratio_w:ratio_h` without distortion.
    #[must_use]
    pub fn crop_aspect_commands(&self, ratio_w: f64, ratio_h: f64) -> Vec<CommandRequest> {
        if !ratio_w.is_finite() || !ratio_h.is_finite() || ratio_w <= 0.0 || ratio_h <= 0.0 {
            return Vec::new();
        }
        let target_ratio = ratio_w / ratio_h;
        let cur_w_pt = (self.width_emu as f64 / EMU_PER_PT).max(1.0);
        let cur_h_pt = (self.height_emu as f64 / EMU_PER_PT).max(1.0);
        let (src_w, src_h) = self.natural_size_pt.unwrap_or((cur_w_pt, cur_h_pt));
        let src_ratio = (src_w / src_h.max(1e-6)).max(1e-6);

        let (left, top, right, bottom) = if src_ratio > target_ratio {
            let vis_w = (target_ratio / src_ratio).clamp(0.01, 1.0);
            let trim = ((1.0 - vis_w) * 50_000.0).round() as i32;
            (trim, 0, trim, 0)
        } else {
            let vis_h = (src_ratio / target_ratio).clamp(0.01, 1.0);
            let trim = ((1.0 - vis_h) * 50_000.0).round() as i32;
            (0, trim, 0, trim)
        };

        let cand_h = cur_w_pt / target_ratio;
        let (new_w_pt, new_h_pt) = if cand_h <= cur_h_pt {
            (cur_w_pt, cand_h.max(MIN_DIM_PT))
        } else {
            ((cur_h_pt * target_ratio).max(MIN_DIM_PT), cur_h_pt)
        };

        vec![
            build_cmd(
                "image.crop",
                json!({
                    "drawingId": self.drawing_id.0,
                    "left": left,
                    "top": top,
                    "right": right,
                    "bottom": bottom,
                }),
            ),
            build_cmd(
                "image.resize",
                json!({
                    "drawingId": self.drawing_id.0,
                    "widthEmu": pt_to_emu(new_w_pt),
                    "heightEmu": pt_to_emu(new_h_pt),
                }),
            ),
        ]
    }

    /// Builds `image.crop` resetting all edges to zero, plus proportional `image.resize` when natural size is known.
    #[must_use]
    pub fn reset_crop_commands(&self) -> Vec<CommandRequest> {
        let mut cmds = vec![build_cmd(
            "image.crop",
            json!({
                "drawingId": self.drawing_id.0,
                "left": 0,
                "top": 0,
                "right": 0,
                "bottom": 0,
            }),
        )];
        if let Some((nw_pt, nh_pt)) = self.natural_size_pt
            && nw_pt > 0.0
            && nh_pt > 0.0
        {
            let target_w = (self.width_emu as f64 / EMU_PER_PT)
                .clamp(MIN_DIM_PT, self.section_bounds_pt.column_width_pt);
            let target_h = target_w * (nh_pt / nw_pt);
            let (fit_w, fit_h) = fit_image_size_to_bounds_pt(
                target_w,
                target_h,
                self.section_bounds_pt.column_width_pt,
                self.section_bounds_pt.margin_height_pt,
                false,
            );
            cmds.push(build_cmd(
                "image.resize",
                json!({
                    "drawingId": self.drawing_id.0,
                    "widthEmu": pt_to_emu(fit_w),
                    "heightEmu": pt_to_emu(fit_h),
                }),
            ));
        }
        cmds
    }
}

/// Callback taking `(ratio_w, ratio_h)`.
pub type CropAspectDispatcher = Rc<dyn Fn(f64, f64, &mut Window, &mut App)>;
/// Callback taking a boolean mode flag (`clockwise` / `horizontal` / `preserve_size`).
pub type FlagDispatcher = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// Callback taking an integer opacity step (`+5` / `-5`).
pub type StepOpacityDispatcher = Rc<dyn Fn(i32, &mut Window, &mut App)>;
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
    pub alt_text_input: &'a Entity<InputState>,
    pub opacity_slider: &'a Entity<SliderState>,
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
    pub on_select_color_mode: ColorModeDispatcher,
    pub on_reset_effects: CustomUiDispatcher,
    pub on_rotate_90: FlagDispatcher,
    pub on_flip: FlagDispatcher,
    pub on_select_wrap: WrapStyleDispatcher,
    pub on_toggle_decorative: FlagDispatcher,
    pub on_replace_image: FlagDispatcher,
    pub on_show_advanced: CustomUiDispatcher,
}

/// Renders the body contents of the contextual Image Settings side pane without outer dock chrome.
#[must_use]
pub(crate) fn render_image_settings_pane_body(props: &ImagePaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.locale);
    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .p_3()
        .gap_3()
        .child(render_size_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_adjust_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_opacity_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_rotation_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_wrap_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_accessibility_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_replace_and_advanced_section(props, cat, cx))
        .into_any_element()
}

/// Renders the contextual Image Settings side pane (`ActivePanel::ImageSettings`).
#[must_use]
pub fn render_image_settings_pane(props: &ImagePaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.locale);
    let pane = v_flex()
        .id("rocx-image-settings-pane")
        .flex_none()
        .w(px(280.0))
        .h_full()
        .min_h_0();
    let border_edge = SidePaneLogicalDividerEdge::for_panel(ActivePanel::ImageSettings)
        .unwrap_or(SidePaneLogicalDividerEdge::Start);
    let body = render_image_settings_pane_body(props, cx);

    border_edge
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            cat.translate("imageSidebar.title"),
            cat.translate("common.close"),
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(body)
        .into_any_element()
}

fn section_divider(tokens: ChromeUiTokens) -> AnyElement {
    div()
        .w_full()
        .h(px(1.0))
        .bg(tokens.ribbon_border)
        .into_any_element()
}

fn section_heading_el(title: String, cx: &App) -> AnyElement {
    div()
        .text_sm()
        .font_weight(FontWeight::BOLD)
        .text_color(cx.theme().foreground)
        .child(title)
        .into_any_element()
}

fn render_size_section(props: &ImagePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let has_model = props.model.is_some();
    let has_natural = props.model.is_some_and(|m| m.natural_size_pt.is_some());
    let on_lock = Rc::clone(&props.on_toggle_lock_aspect);
    let on_actual = Rc::clone(&props.on_actual_size);
    let on_fit = Rc::clone(&props.on_fit_to_margin);
    let lock_icon = if props.lock_aspect {
        IconName::Lock
    } else {
        IconName::LockOpen
    };

    let dims_row = h_flex()
        .w_full()
        .flex_row_dir(cx)
        .items_end()
        .gap_1p5()
        .child(labeled_dim_input(
            cat.translate("dialogs.imageProperties.widthLabel"),
            props.width_input,
            cx,
        ))
        .child(labeled_dim_input(
            cat.translate("dialogs.imageProperties.heightLabel"),
            props.height_input,
            cx,
        ))
        .child(
            Button::new("img-sidebar-lock-aspect")
                .icon(lucide_15_icon(lock_icon))
                .xsmall()
                .ghost()
                .selected(props.lock_aspect)
                .disabled(!has_model)
                .tooltip(cat.translate("dialogs.imageProperties.lockAspectRatio"))
                .on_click(move |_, window, app| on_lock(window, app)),
        );

    let actual_btn = Button::new("img-sidebar-actual-size")
        .label(cat.translate("imageSidebar.actualSize"))
        .outline()
        .small()
        .w_full()
        .disabled(!has_natural)
        .on_click(move |_, window, app| on_actual(window, app));

    let fit_btn = Button::new("img-sidebar-fit-margin")
        .label(cat.translate("imageSidebar.fitToMargin"))
        .outline()
        .small()
        .w_full()
        .disabled(!has_model)
        .on_click(move |_, window, app| on_fit(window, app));

    v_flex()
        .w_full()
        .gap_2()
        .child(section_heading_el(cat.translate("imageSidebar.size"), cx))
        .child(dims_row)
        .child(actual_btn)
        .child(fit_btn)
        .child(render_crop_split_button(props, cat, has_model))
        .when(props.crop_mode && has_model, |col| {
            col.child(render_crop_mode_bar(props, cat, cx))
        })
        .into_any_element()
}

fn render_crop_mode_bar(props: &ImagePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let on_apply = Rc::clone(&props.on_apply_crop);
    let on_cancel = Rc::clone(&props.on_cancel_crop);
    h_flex()
        .w_full()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().primary)
        .bg(cx.theme().secondary)
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(lucide_15_icon(IconName::Crop).text_color(cx.theme().primary))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child(cat.translate("image.cropMode")),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(
                    Button::new("img-sidebar-crop-apply")
                        .icon(lucide_15_icon(IconName::Check))
                        .xsmall()
                        .primary()
                        .tooltip(cat.translate("image.cropApply"))
                        .on_click(move |_, window, app| on_apply(window, app)),
                )
                .child(
                    Button::new("img-sidebar-crop-cancel")
                        .icon(lucide_15_icon(IconName::X))
                        .xsmall()
                        .ghost()
                        .tooltip(cat.translate("image.cropCancel"))
                        .on_click(move |_, window, app| on_cancel(window, app)),
                ),
        )
        .into_any_element()
}

fn labeled_dim_input(label: String, input: &Entity<InputState>, cx: &App) -> AnyElement {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .truncate()
                .child(label),
        )
        .child(Input::new(input).xsmall().w_full())
        .into_any_element()
}

fn render_crop_split_button(
    props: &ImagePaneProps<'_>,
    cat: &Catalog,
    enabled: bool,
) -> AnyElement {
    let on_toggle = Rc::clone(&props.on_toggle_crop_mode);
    let on_toggle_menu = Rc::clone(&props.on_toggle_crop_mode);
    let on_open_menu = Rc::clone(&props.on_open_crop_dialog);
    let on_ratio = Rc::clone(&props.on_crop_aspect);
    let on_reset = Rc::clone(&props.on_reset_crop);
    let crop_active = props.crop_mode && enabled;
    let lbl_mode = cat.translate("image.cropMode");
    let lbl_custom = cat.translate("imageSidebar.cropCustom");
    let lbl_1x1 = cat.translate("imageSidebar.cropRatio1x1");
    let lbl_4x3 = cat.translate("imageSidebar.cropRatio4x3");
    let lbl_16x9 = cat.translate("imageSidebar.cropRatio16x9");
    let lbl_reset = cat.translate("imageSidebar.cropReset");

    DropdownButton::new("img-sidebar-crop-split")
        .w_full()
        .outline()
        .small()
        .disabled(!enabled)
        .button(
            Button::new("img-sidebar-crop-main")
                .flex_1()
                .icon(lucide_15_icon(IconName::Crop))
                .label(cat.translate("imageProperties.crop"))
                .selected(crop_active)
                .disabled(!enabled)
                .on_click(move |_, window, app| on_toggle(window, app)),
        )
        .dropdown_menu(move |menu: PopupMenu, _, _| {
            let toggle_cb = Rc::clone(&on_toggle_menu);
            let open_cb = Rc::clone(&on_open_menu);
            let r1 = Rc::clone(&on_ratio);
            let r2 = Rc::clone(&on_ratio);
            let r3 = Rc::clone(&on_ratio);
            let reset_cb = Rc::clone(&on_reset);
            menu.item(
                PopupMenuItem::new(lbl_mode.clone())
                    .checked(crop_active)
                    .on_click(move |_, window, app| toggle_cb(window, app)),
            )
            .item(
                PopupMenuItem::new(lbl_custom.clone())
                    .on_click(move |_, window, app| open_cb(window, app)),
            )
            .separator()
            .item(
                PopupMenuItem::new(lbl_1x1.clone())
                    .on_click(move |_, window, app| r1(1.0, 1.0, window, app)),
            )
            .item(
                PopupMenuItem::new(lbl_4x3.clone())
                    .on_click(move |_, window, app| r2(4.0, 3.0, window, app)),
            )
            .item(
                PopupMenuItem::new(lbl_16x9.clone())
                    .on_click(move |_, window, app| r3(16.0, 9.0, window, app)),
            )
            .separator()
            .item(
                PopupMenuItem::new(lbl_reset.clone())
                    .on_click(move |_, window, app| reset_cb(window, app)),
            )
        })
        .into_any_element()
}

const COLOR_MODES: [ImageColorMode; 6] = [
    ImageColorMode::Normal,
    ImageColorMode::Grayscale,
    ImageColorMode::BlackWhite,
    ImageColorMode::Washout,
    ImageColorMode::Sepia,
    ImageColorMode::Invert,
];

const fn color_mode_label_key(mode: ImageColorMode) -> &'static str {
    match mode {
        ImageColorMode::Normal => "picture.modeNormal",
        ImageColorMode::Grayscale => "picture.modeGrayscale",
        ImageColorMode::BlackWhite => "picture.modeBlackWhite",
        ImageColorMode::Washout => "picture.modeWashout",
        ImageColorMode::Sepia => "picture.modeSepia",
        ImageColorMode::Invert => "picture.modeInvert",
    }
}

fn render_effect_slider_row(
    label: String,
    slider: &Entity<SliderState>,
    value_text: String,
    enabled: bool,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .w_full()
        .gap_0p5()
        .child(
            h_flex()
                .w_full()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .child(div().text_xs().text_color(muted).child(label))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .child(value_text),
                ),
        )
        .child(
            div()
                .w_full()
                .child(Slider::new(slider).horizontal().disabled(!enabled)),
        )
        .into_any_element()
}

fn render_adjust_section(props: &ImagePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let enabled = props.model.is_some();
    let fx = props.model.map(|m| m.effects).unwrap_or_default();
    let mode_label = cat.translate(color_mode_label_key(fx.color_mode));
    let mode_items: Vec<(ImageColorMode, String, bool)> = COLOR_MODES
        .iter()
        .map(|&m| {
            (
                m,
                cat.translate(color_mode_label_key(m)),
                fx.color_mode == m,
            )
        })
        .collect();
    let on_mode = Rc::clone(&props.on_select_color_mode);
    let on_reset = Rc::clone(&props.on_reset_effects);

    let mode_picker = v_flex()
        .w_full()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("picture.colorMode")),
        )
        .child(
            Button::new("img-sidebar-color-mode")
                .icon(lucide_15_icon(IconName::Palette))
                .label(mode_label)
                .outline()
                .small()
                .w_full()
                .disabled(!enabled)
                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                    for (mode, lbl, checked) in &mode_items {
                        let cb = Rc::clone(&on_mode);
                        let m = *mode;
                        menu = menu.item(
                            PopupMenuItem::new(lbl.clone())
                                .checked(*checked)
                                .on_click(move |_, window, app| cb(m, window, app)),
                        );
                    }
                    menu
                }),
        );

    let fmt_signed = |v: i16| {
        if v > 0 {
            format!("+{v}")
        } else {
            v.to_string()
        }
    };

    let reset_btn = Button::new("img-sidebar-reset-effects")
        .icon(lucide_15_icon(IconName::RotateCcw))
        .label(cat.translate("picture.resetEffects"))
        .outline()
        .small()
        .w_full()
        .disabled(!enabled || fx.is_identity())
        .on_click(move |_, window, app| on_reset(window, app));

    v_flex()
        .w_full()
        .gap_2()
        .child(section_heading_el(cat.translate("picture.adjust"), cx))
        .child(mode_picker)
        .child(render_effect_slider_row(
            cat.translate("picture.brightness"),
            props.brightness_slider,
            fmt_signed(fx.brightness),
            enabled,
            cx,
        ))
        .child(render_effect_slider_row(
            cat.translate("picture.contrast"),
            props.contrast_slider,
            fmt_signed(fx.contrast),
            enabled,
            cx,
        ))
        .child(render_effect_slider_row(
            cat.translate("picture.saturation"),
            props.saturation_slider,
            fmt_signed(fx.saturation),
            enabled,
            cx,
        ))
        .child(render_effect_slider_row(
            cat.translate("picture.gamma"),
            props.gamma_slider,
            format!("{:.2}", fx.gamma),
            enabled,
            cx,
        ))
        .child(reset_btn)
        .into_any_element()
}

fn render_opacity_section(props: &ImagePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let enabled = props.model.is_some();
    let on_up = Rc::clone(&props.on_step_opacity);
    let on_down = Rc::clone(&props.on_step_opacity);
    let muted = cx.theme().muted_foreground;

    let steppers = v_flex()
        .flex_none()
        .child(
            Button::new("img-sidebar-opacity-up")
                .icon(lucide_15_icon(IconName::ChevronUp))
                .xsmall()
                .ghost()
                .compact()
                .h(px(12.0))
                .disabled(!enabled)
                .on_click(move |_, window, app| on_up(5, window, app)),
        )
        .child(
            Button::new("img-sidebar-opacity-down")
                .icon(lucide_15_icon(IconName::ChevronDown))
                .xsmall()
                .ghost()
                .compact()
                .h(px(12.0))
                .disabled(!enabled)
                .on_click(move |_, window, app| on_down(-5, window, app)),
        );

    let row = h_flex()
        .w_full()
        .flex_row_dir(cx)
        .items_center()
        .gap_1p5()
        .child(div().text_xs().text_color(muted).child("0"))
        .child(
            div().flex_1().min_w(px(56.0)).child(
                Slider::new(props.opacity_slider)
                    .horizontal()
                    .disabled(!enabled),
            ),
        )
        .child(div().text_xs().text_color(muted).child("100"))
        .child(
            h_flex()
                .flex_none()
                .items_center()
                .gap_0p5()
                .child(
                    div()
                        .w(px(54.0))
                        .child(Input::new(props.opacity_input).xsmall()),
                )
                .child(steppers),
        );

    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_heading_el(
            cat.translate("imageSidebar.opacity"),
            cx,
        ))
        .child(row)
        .into_any_element()
}

fn render_rotation_section(props: &ImagePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let enabled = props.model.is_some();
    let flip_h = props.model.is_some_and(|m| m.flip_h);
    let flip_v = props.model.is_some_and(|m| m.flip_v);
    let on_ccw = Rc::clone(&props.on_rotate_90);
    let on_cw = Rc::clone(&props.on_rotate_90);
    let on_fh = Rc::clone(&props.on_flip);
    let on_fv = Rc::clone(&props.on_flip);
    let muted = cx.theme().muted_foreground;

    let rotate_col = v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(cat.translate("imageSidebar.rotate90")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1()
                .child(
                    Button::new("img-sidebar-rot-ccw")
                        .icon(lucide_15_icon(IconName::RotateCcw))
                        .ghost()
                        .small()
                        .disabled(!enabled)
                        .tooltip(cat.translate("imageTransform.rotateCounterClockwise"))
                        .on_click(move |_, window, app| on_ccw(false, window, app)),
                )
                .child(
                    Button::new("img-sidebar-rot-cw")
                        .icon(lucide_15_icon(IconName::RotateCw))
                        .ghost()
                        .small()
                        .disabled(!enabled)
                        .tooltip(cat.translate("imageTransform.rotateClockwise"))
                        .on_click(move |_, window, app| on_cw(true, window, app)),
                ),
        );

    let flip_col = v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(cat.translate("imageSidebar.flip")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1()
                .child(
                    Button::new("img-sidebar-flip-h")
                        .icon(lucide_15_icon(IconName::FlipHorizontal2))
                        .ghost()
                        .small()
                        .selected(flip_h)
                        .disabled(!enabled)
                        .tooltip(cat.translate("imageTransform.flipHorizontal"))
                        .on_click(move |_, window, app| on_fh(true, window, app)),
                )
                .child(
                    Button::new("img-sidebar-flip-v")
                        .icon(lucide_15_icon(IconName::FlipVertical2))
                        .ghost()
                        .small()
                        .selected(flip_v)
                        .disabled(!enabled)
                        .tooltip(cat.translate("imageTransform.flipVertical"))
                        .on_click(move |_, window, app| on_fv(false, window, app)),
                ),
        );

    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_heading_el(
            cat.translate("imageSidebar.rotation"),
            cx,
        ))
        .child(
            h_flex()
                .w_full()
                .flex_row_dir(cx)
                .gap_6()
                .child(rotate_col)
                .child(flip_col),
        )
        .into_any_element()
}

fn render_wrap_section(props: &ImagePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let active_wrap = props.model.map(|m| m.wrap_style);
    let enabled = active_wrap.is_some();
    let on_more = Rc::clone(&props.on_select_wrap);
    let all_items: Vec<(ImageWrapStyle, String, bool)> = ImageWrapStyle::ALL
        .iter()
        .map(|&s| (s, cat.translate(s.label_key()), active_wrap == Some(s)))
        .collect();
    let is_extra_active = active_wrap.is_some_and(|w| !w.is_primary_tile());

    let mut strip = h_flex()
        .w_full()
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .p(px(4.0))
        .rounded_md()
        .border_1()
        .border_color(props.tokens.ribbon_border);

    for tile_style in ImageWrapStyle::PRIMARY_TILES {
        let selected = active_wrap == Some(tile_style);
        let label = cat.translate(tile_style.label_key());
        strip = strip.child(render_wrap_schematic_tile(
            tile_style,
            label,
            selected,
            enabled,
            props.tokens,
            Rc::clone(&props.on_select_wrap),
            cx,
        ));
    }

    strip = strip
        .child(div().w(px(1.0)).h(px(30.0)).bg(props.tokens.ribbon_border))
        .child(
            Button::new("img-sidebar-wrap-more")
                .icon(lucide_15_icon(IconName::ChevronDown))
                .ghost()
                .xsmall()
                .h(px(36.0))
                .selected(is_extra_active)
                .disabled(!enabled)
                .tooltip(cat.translate("imageSidebar.moreWrapStyles"))
                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                    for (style, label, checked) in &all_items {
                        let cb = Rc::clone(&on_more);
                        let st = *style;
                        menu = menu.item(
                            PopupMenuItem::new(label.clone())
                                .checked(*checked)
                                .on_click(move |_, window, app| cb(st, window, app)),
                        );
                    }
                    menu
                }),
        );

    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_heading_el(
            cat.translate("imageSidebar.wrappingStyle"),
            cx,
        ))
        .child(strip)
        .when_some(
            active_wrap.filter(|w| !w.is_primary_tile()),
            |col, extra_style| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate(extra_style.label_key())),
                )
            },
        )
        .into_any_element()
}

fn schematic_line(width_px: f32, color: Hsla) -> AnyElement {
    div()
        .w(px(width_px))
        .h(px(1.5))
        .bg(color)
        .into_any_element()
}

fn render_wrap_schematic_tile(
    style: ImageWrapStyle,
    tooltip: String,
    selected: bool,
    enabled: bool,
    tokens: ChromeUiTokens,
    on_select: WrapStyleDispatcher,
    cx: &App,
) -> AnyElement {
    let line_color = cx.theme().muted_foreground;
    let obj_color = cx.theme().primary;
    let border_col = if selected {
        cx.theme().primary
    } else {
        tokens.ribbon_border
    };
    let tile_id = SharedString::from(format!("img-wrap-tile-{}", style.wire_mode()));

    let middle = match style {
        ImageWrapStyle::Inline => h_flex()
            .w_full()
            .items_end()
            .justify_between()
            .child(schematic_line(7.0, line_color))
            .child(div().w(px(14.0)).h(px(14.0)).rounded_xs().bg(obj_color))
            .child(schematic_line(7.0, line_color))
            .into_any_element(),
        ImageWrapStyle::Square => h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                v_flex()
                    .gap(px(3.0))
                    .child(schematic_line(8.0, line_color))
                    .child(schematic_line(8.0, line_color))
                    .child(schematic_line(8.0, line_color)),
            )
            .child(div().w(px(14.0)).h(px(14.0)).rounded_xs().bg(obj_color))
            .child(
                v_flex()
                    .gap(px(3.0))
                    .child(schematic_line(8.0, line_color))
                    .child(schematic_line(8.0, line_color))
                    .child(schematic_line(8.0, line_color)),
            )
            .into_any_element(),
        _ => h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                v_flex()
                    .gap(px(3.0))
                    .child(schematic_line(11.0, line_color))
                    .child(schematic_line(8.0, line_color))
                    .child(schematic_line(11.0, line_color)),
            )
            .child(div().w(px(12.0)).h(px(14.0)).rounded_xs().bg(obj_color))
            .child(
                v_flex()
                    .items_end()
                    .gap(px(3.0))
                    .child(schematic_line(11.0, line_color))
                    .child(schematic_line(8.0, line_color))
                    .child(schematic_line(11.0, line_color)),
            )
            .into_any_element(),
    };

    let glyph = v_flex()
        .w(px(36.0))
        .h(px(28.0))
        .justify_between()
        .items_center()
        .child(schematic_line(34.0, line_color))
        .child(middle)
        .child(schematic_line(34.0, line_color));

    Button::new(tile_id)
        .ghost()
        .flex_1()
        .h(px(40.0))
        .p_0()
        .rounded_sm()
        .border_1()
        .border_color(border_col)
        .when(selected, |b| b.border_2().bg(tokens.active_chip_bg))
        .disabled(!enabled)
        .tooltip(tooltip)
        .on_click(move |_, window, app| on_select(style, window, app))
        .child(glyph)
        .into_any_element()
}

fn render_accessibility_section(props: &ImagePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let enabled = props.model.is_some();
    let is_decorative = props.model.is_some_and(|m| m.decorative);
    let on_toggle = Rc::clone(&props.on_toggle_decorative);

    v_flex()
        .w_full()
        .gap_2()
        .child(section_heading_el(
            cat.translate("imageSidebar.accessibility"),
            cx,
        ))
        .child(
            Checkbox::new("img-sidebar-decorative")
                .label(cat.translate("dialogs.imageProperties.markAsDecorative"))
                .checked(is_decorative)
                .disabled(!enabled)
                .on_click(move |checked, window, app| on_toggle(*checked, window, app)),
        )
        .child(
            v_flex()
                .w_full()
                .gap_0p5()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("dialogs.imageProperties.altText")),
                )
                .child(
                    Input::new(props.alt_text_input)
                        .xsmall()
                        .w_full()
                        .disabled(!enabled || is_decorative),
                ),
        )
        .into_any_element()
}

fn render_replace_and_advanced_section(
    props: &ImagePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let enabled = props.model.is_some();
    let on_replace_default = Rc::clone(&props.on_replace_image);
    let on_replace_menu = Rc::clone(&props.on_replace_image);
    let on_advanced = Rc::clone(&props.on_show_advanced);
    let lbl_from_file = cat.translate("imageSidebar.replaceFromFile");
    let lbl_keep_size = cat.translate("imageSidebar.replaceKeepSize");

    let replace_btn = DropdownButton::new("img-sidebar-replace-split")
        .w_full()
        .outline()
        .small()
        .disabled(!enabled)
        .button(
            Button::new("img-sidebar-replace-main")
                .flex_1()
                .label(cat.translate("imageSidebar.replaceImage"))
                .disabled(!enabled)
                .on_click(move |_, window, app| on_replace_default(false, window, app)),
        )
        .dropdown_menu(move |menu: PopupMenu, _, _| {
            let cb1 = Rc::clone(&on_replace_menu);
            let cb2 = Rc::clone(&on_replace_menu);
            menu.item(
                PopupMenuItem::new(lbl_from_file.clone())
                    .on_click(move |_, window, app| cb1(false, window, app)),
            )
            .item(
                PopupMenuItem::new(lbl_keep_size.clone())
                    .on_click(move |_, window, app| cb2(true, window, app)),
            )
        });

    let advanced_link = h_flex().w_full().justify_center().pt_1().child(
        div()
            .id("img-sidebar-show-advanced")
            .text_sm()
            .text_color(cx.theme().foreground)
            .underline()
            .when(enabled, |d| {
                d.cursor_pointer()
                    .on_click(move |_, window, app| on_advanced(window, app))
            })
            .child(cat.translate("imageSidebar.showAdvanced")),
    );

    v_flex()
        .w_full()
        .gap_2()
        .child(replace_btn)
        .child(advanced_link)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageBuffer, ImageFormat, Rgba};
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::{CommandId, NodeId};
    use serde_json::json;

    use super::{ImageSidebarModel, ImageWrapStyle};
    use crate::measurement::MeasurementSystem;

    fn make_png(w: u32, h: u32) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        ImageBuffer::<Rgba<u8>, Vec<u8>>::new(w, h)
            .write_to(&mut buf, ImageFormat::Png)
            .expect("png");
        buf.into_inner()
    }

    fn insert_selected_image(session: &mut EditorSession, w_px: u32, h_px: u32) -> NodeId {
        let out = session
            .execute_command(CommandRequest::new(
                CommandId::new("image.insert").unwrap(),
                json!({
                    "bytes": make_png(w_px, h_px),
                    "contentType": "image/png",
                }),
            ))
            .expect("insert image");
        let did = NodeId(out.data["drawingId"].as_u64().unwrap());
        let mut sel = session.selection().clone();
        sel.set_selected_drawing(Some(did));
        session.set_selection(sel).unwrap();
        did
    }

    #[test]
    fn model_reads_inline_and_anchored_properties() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).is_none());

        let did = insert_selected_image(&mut session, 200, 100);
        let inline_model =
            ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
        assert_eq!(inline_model.drawing_id, did);
        assert_eq!(inline_model.wrap_style, ImageWrapStyle::Inline);
        assert_eq!(inline_model.width_emu, 1_905_000);
        assert_eq!(inline_model.height_emu, 952_500);
        assert_eq!(inline_model.opacity_pct, 100);
        assert_eq!(inline_model.formatted_width(), "5.29 cm");
        assert_eq!(inline_model.formatted_height(), "2.65 cm");
        assert!(inline_model.natural_size_pt.is_some());

        session
            .execute_command(CommandRequest::new(
                CommandId::new("image.wrap").unwrap(),
                json!({ "drawingId": did.0, "mode": "behindText" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("image.opacity").unwrap(),
                json!({ "drawingId": did.0, "opacityPct": 65 }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("image.transform").unwrap(),
                json!({ "drawingId": did.0, "rotation60k": 5_400_000, "flipH": true, "flipV": true }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("image.crop").unwrap(),
                json!({ "drawingId": did.0, "left": 10_000, "top": 0, "right": 15_000, "bottom": 0 }),
            ))
            .unwrap();

        let anchored_model =
            ImageSidebarModel::from_session(&session, MeasurementSystem::Imperial).unwrap();
        assert_eq!(anchored_model.wrap_style, ImageWrapStyle::BehindText);
        assert_eq!(anchored_model.opacity_pct, 65);
        assert_eq!(anchored_model.formatted_opacity(), "65 %");
        assert_eq!(anchored_model.rotation_60k, 5_400_000);
        assert!(anchored_model.flip_h);
        assert!(anchored_model.flip_v);
        assert!((anchored_model.crop.left - 0.1).abs() < 1e-6);
        assert!((anchored_model.crop.right - 0.15).abs() < 1e-6);

        session
            .execute_command(CommandRequest::new(
                CommandId::new("image.wrap").unwrap(),
                json!({ "drawingId": did.0, "mode": "inFrontOfText" }),
            ))
            .unwrap();
        let front_model =
            ImageSidebarModel::from_session(&session, MeasurementSystem::Imperial).unwrap();
        assert_eq!(front_model.wrap_style, ImageWrapStyle::InFrontOfText);
    }

    #[test]
    fn dimension_change_respects_aspect_lock_and_rejects_invalid() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        insert_selected_image(&mut session, 200, 100);
        let model = ImageSidebarModel::from_session(&session, MeasurementSystem::Imperial).unwrap();

        assert!(model.dimension_change_command(true, "", true).is_none());
        assert!(
            model
                .dimension_change_command(true, "-2 in", true)
                .is_none()
        );
        assert!(model.dimension_change_command(true, "abc", true).is_none());

        let locked = model
            .dimension_change_command(true, "4 in", true)
            .expect("locked resize");
        assert_eq!(locked.command.as_str(), "image.resize");
        assert_eq!(locked.params["widthEmu"].as_i64(), Some(3_657_600));
        assert_eq!(locked.params["heightEmu"].as_i64(), Some(1_828_800));

        let unlocked = model
            .dimension_change_command(true, "4 in", false)
            .expect("unlocked resize");
        assert_eq!(unlocked.params["widthEmu"].as_i64(), Some(3_657_600));
        assert_eq!(unlocked.params["heightEmu"].as_i64(), Some(952_500));
    }

    #[test]
    fn actual_size_accounts_for_crop_and_fit_to_margin_uses_section_bounds() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let did = insert_selected_image(&mut session, 200, 100);
        session
            .execute_command(CommandRequest::new(
                CommandId::new("image.crop").unwrap(),
                json!({ "drawingId": did.0, "left": 25_000, "top": 0, "right": 25_000, "bottom": 0 }),
            ))
            .unwrap();
        let model = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();

        // Natural 150pt x 75pt cropped 50% horizontally -> 75pt x 75pt (952_500 x 952_500 EMU).
        let actual = model.actual_size_command().expect("actual size cmd");
        assert_eq!(actual.params["widthEmu"].as_i64(), Some(952_500));
        assert_eq!(actual.params["heightEmu"].as_i64(), Some(952_500));

        // US Letter margin width = 468pt -> 2:1 scales up to 468pt x 234pt (5_943_600 x 2_971_800 EMU).
        let fit = model.fit_to_margin_command();
        assert_eq!(fit.params["widthEmu"].as_i64(), Some(5_943_600));
        assert_eq!(fit.params["heightEmu"].as_i64(), Some(2_971_800));
    }

    #[test]
    fn opacity_parse_and_command_clamping_and_history_group() {
        assert_eq!(ImageSidebarModel::parse_opacity_input("50"), Some(50));
        assert_eq!(ImageSidebarModel::parse_opacity_input(" 75 % "), Some(75));
        assert_eq!(ImageSidebarModel::parse_opacity_input("101"), None);
        assert_eq!(ImageSidebarModel::parse_opacity_input("-1"), None);
        assert_eq!(ImageSidebarModel::parse_opacity_input("bad"), None);

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        insert_selected_image(&mut session, 100, 100);
        let model = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();

        let grouped = model.opacity_command(120, Some(99));
        assert_eq!(grouped.command.as_str(), "image.opacity");
        assert_eq!(grouped.params["opacity1000"].as_i64(), Some(100_000));
        assert_eq!(grouped.params["historyGroup"].as_u64(), Some(99));

        let neg = model.opacity_command(-10, None);
        assert_eq!(neg.params["opacity1000"].as_i64(), Some(0));
        assert!(neg.params.get("historyGroup").is_none());
    }

    #[test]
    fn rotate_90_wraps_modulo_360_and_flip_toggles() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        insert_selected_image(&mut session, 100, 100);
        let mut model =
            ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();

        let ccw_from_zero = model.rotate_90_command(false);
        assert_eq!(
            ccw_from_zero.params["rotation60k"].as_i64(),
            Some(16_200_000)
        );

        model.rotation_60k = 16_200_000;
        let cw_wrap = model.rotate_90_command(true);
        assert_eq!(cw_wrap.params["rotation60k"].as_i64(), Some(0));

        let fh = model.flip_command(true);
        assert_eq!(fh.params["flipH"].as_bool(), Some(true));
        let fv = model.flip_command(false);
        assert_eq!(fv.params["flipV"].as_bool(), Some(true));
    }

    #[test]
    fn crop_aspect_ratios_and_reset_crop_preserve_proportions() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        insert_selected_image(&mut session, 200, 100);
        let model = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();

        // 2:1 natural image cropped to 1:1 -> 25% left & 25% right trimmed, box becomes square 75x75pt.
        let crop_1x1 = model.crop_aspect_commands(1.0, 1.0);
        assert_eq!(crop_1x1.len(), 2);
        assert_eq!(crop_1x1[0].params["left"].as_i64(), Some(25_000));
        assert_eq!(crop_1x1[0].params["right"].as_i64(), Some(25_000));
        assert_eq!(crop_1x1[0].params["top"].as_i64(), Some(0));
        assert_eq!(crop_1x1[0].params["bottom"].as_i64(), Some(0));
        assert_eq!(crop_1x1[1].params["widthEmu"].as_i64(), Some(952_500));
        assert_eq!(crop_1x1[1].params["heightEmu"].as_i64(), Some(952_500));

        let reset = model.reset_crop_commands();
        assert_eq!(reset.len(), 2);
        assert_eq!(reset[0].params["left"].as_i64(), Some(0));
        assert_eq!(reset[1].params["widthEmu"].as_i64(), Some(1_905_000));
        assert_eq!(reset[1].params["heightEmu"].as_i64(), Some(952_500));
    }

    #[test]
    fn sidebar_reads_and_toggles_decorative_and_alt_text() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let did = insert_selected_image(&mut session, 120, 80);

        let initial = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
        assert!(!initial.decorative);
        assert!(initial.alt_text.is_empty());

        let alt_cmd = initial.alt_text_command("  Architecture chart  ");
        assert_eq!(alt_cmd.command.as_str(), "image.altText");
        assert_eq!(alt_cmd.params["altText"], json!("Architecture chart"));
        session.execute_command(alt_cmd).unwrap();

        let dec_cmd = initial.decorative_command(true);
        assert_eq!(dec_cmd.command.as_str(), "image.altText");
        assert_eq!(dec_cmd.params["drawingId"], json!(did.0));
        assert_eq!(dec_cmd.params["decorative"], json!(true));
        session.execute_command(dec_cmd).unwrap();

        let updated = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
        assert!(updated.decorative);
        assert_eq!(updated.alt_text, "Architecture chart");

        session
            .execute_command(updated.decorative_command(false))
            .unwrap();
        let cleared = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
        assert!(!cleared.decorative);
    }

    #[test]
    fn sidebar_reads_and_builds_color_mode_slider_and_reset_effect_commands() {
        use rocx_contracts::ImageColorMode;

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let did = insert_selected_image(&mut session, 120, 80);

        let initial = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
        assert!(initial.effects.is_identity());

        let sepia_cmd = initial.color_mode_command(ImageColorMode::Sepia);
        assert_eq!(sepia_cmd.command.as_str(), "image.effects");
        assert_eq!(sepia_cmd.params["colorMode"], json!("sepia"));
        session.execute_command(sepia_cmd).unwrap();

        let mut patch = serde_json::Map::new();
        patch.insert("brightness".to_owned(), json!(25));
        patch.insert("gamma".to_owned(), json!(1.6));
        let slider_cmd = initial.effect_patch_command(patch, Some(77));
        assert_eq!(slider_cmd.params["historyGroup"], json!(77));
        session.execute_command(slider_cmd).unwrap();

        let updated = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
        assert_eq!(updated.drawing_id, did);
        assert_eq!(updated.effects.color_mode, ImageColorMode::Sepia);
        assert_eq!(updated.effects.brightness, 25);
        assert!((updated.effects.gamma - 1.6).abs() < 1e-4);

        let reset_cmd = updated.reset_effects_command();
        assert_eq!(reset_cmd.params["reset"], json!(true));
        session.execute_command(reset_cmd).unwrap();

        let after_reset =
            ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
        assert!(after_reset.effects.is_identity());
    }
}
