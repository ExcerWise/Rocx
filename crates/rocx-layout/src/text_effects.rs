//! Legacy Word text effect flags, Word 2010 (`w14:*`) rich text effects, and DrawingML
//! WordArt text warp (`a:prstTxWarp`) specifications and bounded XML parsers.

use std::sync::Arc;

use rocx_contracts::{Angle60k, Percentage1000};
use rocx_store::{OoxmlElement, OoxmlNode, XmlNamespace};
use serde::{Deserialize, Serialize};

use crate::model::GradientStop;
use crate::theme::{RgbColor, ThemeCatalog};
use crate::theme_fmt::{ThemeFmtEffectStyle, parse_color_element, parse_color_entry};

const EMU_PER_PT: f64 = 12_700.0;
const MAX_EFFECT_RADIUS_PT: f32 = 64.0;
const MAX_EFFECT_DIST_PT: f32 = 200.0;
const MAX_EFFECT_OUTLINE_PT: f32 = 144.0;
const MAX_EFFECT_3D_PT: f32 = 72.0;
const MAX_EFFECT_CONTOUR_PT: f32 = 36.0;
const MAX_GRADIENT_STOPS: usize = 32;
const MAX_WARP_ADJ_MAGNITUDE: f64 = 1_000_000_000.0;

/// Hash sink shared between `StyleCascade` SHA-256 tokens and `PageLayout` content hashes.
pub(crate) trait EffectHashSink {
    fn put_u8(&mut self, v: u8);
    fn put_u32(&mut self, v: u32);
    fn put_u64(&mut self, v: u64);
    fn put_f32(&mut self, v: f32) {
        let bits = if v == 0.0 { 0.0_f32 } else { v }.to_bits();
        self.put_u32(bits);
    }
    fn put_f64(&mut self, v: f64) {
        let bits = if v == 0.0 { 0.0_f64 } else { v }.to_bits();
        self.put_u64(bits);
    }
    fn put_rgb(&mut self, c: RgbColor) {
        self.put_u8(c.r);
        self.put_u8(c.g);
        self.put_u8(c.b);
    }
}

/// Compact 1-byte bitflags for legacy WordprocessingML run effects (`w:shadow`, `w:emboss`,
/// `w:imprint`, `w:outline`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct LegacyTextEffects(pub u8);

impl LegacyTextEffects {
    /// Drop shadow (`w:shadow`).
    pub const SHADOW: u8 = 1 << 0;
    /// Raised embossed relief (`w:emboss`).
    pub const EMBOSS: u8 = 1 << 1;
    /// Engraved/imprinted relief (`w:imprint`).
    pub const IMPRINT: u8 = 1 << 2;
    /// Hollow stroked glyph outline (`w:outline`).
    pub const OUTLINE: u8 = 1 << 3;

    /// Packs boolean legacy effect toggles into a compact bitmask.
    #[must_use]
    pub const fn from_flags(shadow: bool, emboss: bool, imprint: bool, outline: bool) -> Self {
        let mut bits = 0_u8;
        if shadow {
            bits |= Self::SHADOW;
        }
        if emboss {
            bits |= Self::EMBOSS;
        }
        if imprint {
            bits |= Self::IMPRINT;
        }
        if outline {
            bits |= Self::OUTLINE;
        }
        Self(bits)
    }

    /// Returns `true` when no legacy run effect flags are set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` when `w:shadow` is active.
    #[must_use]
    pub const fn is_shadow(self) -> bool {
        (self.0 & Self::SHADOW) != 0
    }

    /// Returns `true` when `w:emboss` is active.
    #[must_use]
    pub const fn is_emboss(self) -> bool {
        (self.0 & Self::EMBOSS) != 0
    }

    /// Returns `true` when `w:imprint` is active.
    #[must_use]
    pub const fn is_imprint(self) -> bool {
        (self.0 & Self::IMPRINT) != 0
    }

    /// Returns `true` when `w:outline` is active.
    #[must_use]
    pub const fn is_outline(self) -> bool {
        (self.0 & Self::OUTLINE) != 0
    }
}

/// Alignment anchor for shadow/reflection transforms (`ST_RectAlignment`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum EffectRectAlign {
    TopLeft = 0,
    Top = 1,
    TopRight = 2,
    Left = 3,
    #[default]
    Center = 4,
    Right = 5,
    BottomLeft = 6,
    Bottom = 7,
    BottomRight = 8,
}

impl EffectRectAlign {
    fn from_ooxml(raw: &str) -> Option<Self> {
        match raw.trim() {
            "tl" => Some(Self::TopLeft),
            "t" => Some(Self::Top),
            "tr" => Some(Self::TopRight),
            "l" => Some(Self::Left),
            "ctr" => Some(Self::Center),
            "r" => Some(Self::Right),
            "bl" => Some(Self::BottomLeft),
            "b" => Some(Self::Bottom),
            "br" => Some(Self::BottomRight),
            _ => None,
        }
    }

    /// Normalized `(x_frac, y_frac)` anchor inside a bounding box (`0.0..=1.0`).
    #[must_use]
    pub const fn anchor_fractions(self) -> (f64, f64) {
        match self {
            Self::TopLeft => (0.0, 0.0),
            Self::Top => (0.5, 0.0),
            Self::TopRight => (1.0, 0.0),
            Self::Left => (0.0, 0.5),
            Self::Center => (0.5, 0.5),
            Self::Right => (1.0, 0.5),
            Self::BottomLeft => (0.0, 1.0),
            Self::Bottom => (0.5, 1.0),
            Self::BottomRight => (1.0, 1.0),
        }
    }
}

/// Word 2010 `w14:glow` outer halo effect.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextGlowEffect {
    /// Glow blur radius in points (`w14:rad` EMUs clamped to engine limits).
    pub radius_pt: f32,
    /// Resolved glow halo RGB color.
    pub color: RgbColor,
    /// Glow opacity (`0.0..=1.0`).
    pub alpha: f32,
}

/// Word 2010 `w14:shadow` rich drop shadow effect.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextShadowEffect {
    /// Gaussian blur radius in points (`w14:blurRad`).
    pub blur_radius_pt: f32,
    /// Shadow offset distance from glyphs in points (`w14:dist`).
    pub dist_pt: f32,
    /// Offset direction angle in degrees (`w14:dir`).
    pub dir_deg: f32,
    /// Horizontal shadow scale factor (`w14:sx`).
    pub sx: f32,
    /// Vertical shadow scale factor (`w14:sy`).
    pub sy: f32,
    /// Horizontal skew angle in degrees (`w14:kx`).
    pub kx_deg: f32,
    /// Vertical skew angle in degrees (`w14:ky`).
    pub ky_deg: f32,
    /// Transform alignment anchor (`w14:algn`).
    pub align: EffectRectAlign,
    /// Resolved shadow RGB color.
    pub color: RgbColor,
    /// Shadow opacity (`0.0..=1.0`).
    pub alpha: f32,
}

/// Word 2010 `w14:reflection` faded mirrored reflection effect.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextReflectionEffect {
    /// Reflection blur radius in points (`w14:blurRad`).
    pub blur_radius_pt: f32,
    /// Starting gradient opacity (`w14:stA`).
    pub start_alpha: f32,
    /// Starting fade stop position (`w14:stPos`, `0.0..=1.0`).
    pub start_pos: f32,
    /// Ending gradient opacity (`w14:endA`).
    pub end_alpha: f32,
    /// Ending fade stop position (`w14:endPos`, `0.0..=1.0`).
    pub end_pos: f32,
    /// Reflection offset distance in points (`w14:dist`).
    pub dist_pt: f32,
    /// Offset direction angle in degrees (`w14:dir`).
    pub dir_deg: f32,
    /// Gradient fade direction angle in degrees (`w14:fadeDir`).
    pub fade_dir_deg: f32,
    /// Horizontal reflection scale (`w14:sx`).
    pub sx: f32,
    /// Vertical reflection scale (`w14:sy`, typically `-1.0`).
    pub sy: f32,
    /// Horizontal skew angle in degrees (`w14:kx`).
    pub kx_deg: f32,
    /// Vertical skew angle in degrees (`w14:ky`).
    pub ky_deg: f32,
    /// Transform alignment anchor (`w14:algn`).
    pub align: EffectRectAlign,
}

/// Word 2010 `w14:textFill` body fill specification.
#[derive(Debug, Clone, PartialEq)]
pub enum TextFillEffect {
    /// Suppresses text interior fill (`w14:noFill`).
    NoFill,
    /// Solid fill with explicit opacity (`w14:solidFill`).
    Solid {
        /// Fill RGB color.
        color: RgbColor,
        /// Fill opacity (`0.0..=1.0`).
        alpha: f32,
    },
    /// Linear gradient fill (`w14:gradFill/w14:lin`).
    LinearGradient {
        /// Gradient angle in degrees.
        angle_deg: f64,
        /// Ordered gradient stops.
        stops: Arc<[GradientStop]>,
    },
    /// Radial gradient fill (`w14:gradFill/w14:path`).
    RadialGradient {
        /// Normalized center X (`0.0..=1.0`).
        center_x: f64,
        /// Normalized center Y (`0.0..=1.0`).
        center_y: f64,
        /// Ordered gradient stops.
        stops: Arc<[GradientStop]>,
    },
}

/// Stroke fill inside `w14:textOutline`.
#[derive(Debug, Clone, PartialEq)]
pub enum TextOutlineFill {
    /// Suppresses outline stroke (`w14:noFill`).
    None,
    /// Solid outline stroke (`w14:solidFill`).
    Solid {
        /// Stroke RGB color.
        color: RgbColor,
        /// Stroke opacity (`0.0..=1.0`).
        alpha: f32,
    },
    /// Linear gradient outline stroke (`w14:gradFill/w14:lin`).
    LinearGradient {
        /// Gradient angle in degrees.
        angle_deg: f64,
        /// Ordered gradient stops.
        stops: Arc<[GradientStop]>,
    },
    /// Radial gradient outline stroke (`w14:gradFill/w14:path`).
    RadialGradient {
        /// Normalized center X (`0.0..=1.0`).
        center_x: f64,
        /// Normalized center Y (`0.0..=1.0`).
        center_y: f64,
        /// Ordered gradient stops.
        stops: Arc<[GradientStop]>,
    },
}

/// Line cap style (`w14:textOutline/@w14:cap`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextOutlineCap {
    #[default]
    Butt = 0,
    Round = 1,
    Square = 2,
}

/// Line join style (`w14:round` / `w14:bevel` / `w14:miter`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TextOutlineJoin {
    /// Rounded join (`w14:round`).
    Round,
    /// Beveled join (`w14:bevel`).
    Bevel,
    /// Mitered join with bounded miter limit (`w14:miter/@w14:lim`).
    Miter {
        /// Miter limit ratio (`1.0..=20.0`).
        limit: f32,
    },
}

impl Default for TextOutlineJoin {
    fn default() -> Self {
        Self::Miter { limit: 4.0 }
    }
}

/// Compound line style (`w14:textOutline/@w14:cmpd`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextOutlineCompound {
    #[default]
    Single = 0,
    Double = 1,
    ThickThin = 2,
    ThinThick = 3,
    Triple = 4,
}

/// Preset dash pattern (`w14:prstDash/@w14:val`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextOutlineDash {
    #[default]
    Solid = 0,
    Dot = 1,
    Dash = 2,
    LgDash = 3,
    DashDot = 4,
    LgDashDot = 5,
    LgDashDotDot = 6,
    SysDot = 7,
    SysDash = 8,
    SysDashDot = 9,
    SysDashDotDot = 10,
}

/// Word 2010 `w14:textOutline` glyph outline stroke effect.
#[derive(Debug, Clone, PartialEq)]
pub struct TextOutlineEffect {
    /// Stroke width in points (`w14:w`).
    pub width_pt: f32,
    /// Line end cap style (`w14:cap`).
    pub cap: TextOutlineCap,
    /// Corner join style.
    pub join: TextOutlineJoin,
    /// Compound line count (`w14:cmpd`).
    pub compound: TextOutlineCompound,
    /// Preset dash pattern (`w14:prstDash`).
    pub dash: TextOutlineDash,
    /// Stroke paint brush (`w14:noFill` / `w14:solidFill` / `w14:gradFill`).
    pub fill: TextOutlineFill,
}

/// Camera preset for `w14:scene3d/w14:camera`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum CameraPreset3d {
    #[default]
    OrthographicFront = 0,
    PerspectiveFront = 1,
    PerspectiveAbove = 2,
    PerspectiveBelow = 3,
    PerspectiveLeft = 4,
    PerspectiveRight = 5,
    IsometricTopUp = 6,
    IsometricTopDown = 7,
    IsometricBottomUp = 8,
    IsometricBottomDown = 9,
    IsometricLeftUp = 10,
    IsometricLeftDown = 11,
    IsometricRightUp = 12,
    IsometricRightDown = 13,
    ObliqueTopLeft = 14,
    ObliqueTop = 15,
    ObliqueTopRight = 16,
    ObliqueLeft = 17,
    ObliqueRight = 18,
    ObliqueBottomLeft = 19,
    ObliqueBottom = 20,
    ObliqueBottomRight = 21,
}

impl CameraPreset3d {
    fn from_ooxml(raw: &str) -> Self {
        match raw.trim() {
            "perspectiveFront" => Self::PerspectiveFront,
            "perspectiveAbove" | "perspectiveAboveLeftFacing" | "perspectiveAboveRightFacing" => {
                Self::PerspectiveAbove
            }
            "perspectiveBelow" => Self::PerspectiveBelow,
            "perspectiveLeft" | "perspectiveHeroicExtremeLeftFacing" | "perspectiveRelaxedModerately" => {
                Self::PerspectiveLeft
            }
            "perspectiveRight" | "perspectiveHeroicExtremeRightFacing" => Self::PerspectiveRight,
            "isometricTopUp" => Self::IsometricTopUp,
            "isometricTopDown" => Self::IsometricTopDown,
            "isometricBottomUp" => Self::IsometricBottomUp,
            "isometricBottomDown" => Self::IsometricBottomDown,
            "isometricLeftUp" | "isometricOffAxis1Left" | "isometricOffAxis2Left" => {
                Self::IsometricLeftUp
            }
            "isometricLeftDown" | "isometricOffAxis3Left" | "isometricOffAxis4Left" => {
                Self::IsometricLeftDown
            }
            "isometricRightUp" | "isometricOffAxis1Right" | "isometricOffAxis2Right" => {
                Self::IsometricRightUp
            }
            "isometricRightDown" | "isometricOffAxis3Right" | "isometricOffAxis4Right" => {
                Self::IsometricRightDown
            }
            "obliqueTopLeft" => Self::ObliqueTopLeft,
            "obliqueTop" => Self::ObliqueTop,
            "obliqueTopRight" => Self::ObliqueTopRight,
            "obliqueLeft" => Self::ObliqueLeft,
            "obliqueRight" => Self::ObliqueRight,
            "obliqueBottomLeft" => Self::ObliqueBottomLeft,
            "obliqueBottom" => Self::ObliqueBottom,
            "obliqueBottomRight" => Self::ObliqueBottomRight,
            _ => Self::OrthographicFront,
        }
    }

    /// 2.5D extrusion direction unit-ish vector `(dx, dy)` in Y-down page coordinates.
    #[must_use]
    pub const fn extrusion_dir(self) -> (f32, f32) {
        match self {
            Self::OrthographicFront | Self::PerspectiveFront => (0.65, 0.75),
            Self::PerspectiveAbove | Self::ObliqueTop | Self::IsometricTopUp => (0.0, -0.9),
            Self::PerspectiveBelow | Self::ObliqueBottom | Self::IsometricBottomDown => (0.0, 0.9),
            Self::PerspectiveLeft | Self::ObliqueLeft => (-0.85, 0.35),
            Self::PerspectiveRight | Self::ObliqueRight => (0.85, 0.35),
            Self::IsometricTopDown | Self::IsometricLeftUp | Self::ObliqueTopLeft => (-0.7, -0.7),
            Self::IsometricBottomUp | Self::IsometricRightUp | Self::ObliqueTopRight => {
                (0.7, -0.7)
            }
            Self::IsometricLeftDown | Self::ObliqueBottomLeft => (-0.7, 0.7),
            Self::IsometricRightDown | Self::ObliqueBottomRight => (0.7, 0.7),
        }
    }
}

/// Lighting rig preset for `w14:scene3d/w14:lightRig`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LightRig3d {
    #[default]
    ThreePt = 0,
    Balanced = 1,
    Soft = 2,
    Harsh = 3,
    Flat = 4,
    Warm = 5,
    Chilly = 6,
    Contrasting = 7,
}

impl LightRig3d {
    fn from_ooxml(raw: &str) -> Self {
        match raw.trim() {
            "balanced" => Self::Balanced,
            "soft" | "morning" | "sunrise" => Self::Soft,
            "harsh" | "flood" | "brightRoom" => Self::Harsh,
            "flat" | "legacyFlat1" | "legacyFlat2" | "legacyFlat3" | "legacyFlat4" => Self::Flat,
            "warm" | "glow" | "sunset" => Self::Warm,
            "chilly" | "freezing" => Self::Chilly,
            "contrasting" | "twoPt" => Self::Contrasting,
            _ => Self::ThreePt,
        }
    }
}

/// Bevel preset for `w14:bevelT` / `w14:bevelB`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BevelPreset3d {
    #[default]
    Circle = 0,
    RelaxedInset = 1,
    Cross = 2,
    CoolSlant = 3,
    Angle = 4,
    SoftRound = 5,
    Convex = 6,
    Slope = 7,
    Divot = 8,
    Riblet = 9,
    HardEdge = 10,
    ArtDeco = 11,
}

impl BevelPreset3d {
    fn from_ooxml(raw: &str) -> Self {
        match raw.trim() {
            "relaxedInset" => Self::RelaxedInset,
            "cross" => Self::Cross,
            "coolSlant" => Self::CoolSlant,
            "angle" => Self::Angle,
            "softRound" => Self::SoftRound,
            "convex" => Self::Convex,
            "slope" => Self::Slope,
            "divot" => Self::Divot,
            "riblet" => Self::Riblet,
            "hardEdge" => Self::HardEdge,
            "artDeco" => Self::ArtDeco,
            _ => Self::Circle,
        }
    }
}

/// Surface material preset for `w14:props3d/@w14:prstMaterial`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MaterialPreset3d {
    #[default]
    WarmMatte = 0,
    Matte = 1,
    Plastic = 2,
    Metal = 3,
    DarkEdge = 4,
    SoftEdge = 5,
    Flat = 6,
    Clear = 7,
    Powder = 8,
    TranslucentPowder = 9,
}

impl MaterialPreset3d {
    fn from_ooxml(raw: &str) -> Self {
        match raw.trim() {
            "matte" | "legacyMatte" => Self::Matte,
            "plastic" | "legacyPlastic" => Self::Plastic,
            "metal" | "legacyMetal" => Self::Metal,
            "dkEdge" => Self::DarkEdge,
            "softEdge" => Self::SoftEdge,
            "flat" | "legacyWireframe" => Self::Flat,
            "clear" => Self::Clear,
            "powder" => Self::Powder,
            "translucentPowder" => Self::TranslucentPowder,
            _ => Self::WarmMatte,
        }
    }
}

/// Word 2010 `w14:scene3d` camera and lighting configuration.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextScene3dEffect {
    /// Named 3D camera projection preset (`w14:camera/@w14:prst`).
    pub camera_preset: CameraPreset3d,
    /// Camera latitude angle in degrees (`w14:rot/@w14:lat`).
    pub lat_deg: f32,
    /// Camera longitude angle in degrees (`w14:rot/@w14:lon`).
    pub lon_deg: f32,
    /// Camera revolution roll angle in degrees (`w14:rot/@w14:rev`).
    pub rev_deg: f32,
    /// Lighting rig preset (`w14:lightRig/@w14:rig`).
    pub light_rig: LightRig3d,
    /// Primary light direction (`w14:lightRig/@w14:dir`).
    pub light_dir: EffectRectAlign,
}

/// Bevel dimensions and profile (`w14:bevelT` / `w14:bevelB`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextBevelSpec {
    /// Bevel width in points (`w14:w`).
    pub width_pt: f32,
    /// Bevel height in points (`w14:h`).
    pub height_pt: f32,
    /// Bevel contour profile (`w14:prst`).
    pub preset: BevelPreset3d,
}

/// Word 2010 `w14:props3d` 2.5D extrusion, bevel, and contour properties.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextProps3dEffect {
    /// Extrusion depth in points (`w14:extrusionH`).
    pub extrusion_h_pt: f32,
    /// 3D contour outline width in points (`w14:contourW`).
    pub contour_w_pt: f32,
    /// Z depth offset in points (`w14:z`).
    pub z_pt: f32,
    /// Surface shading material (`w14:prstMaterial`).
    pub material: MaterialPreset3d,
    /// Top face bevel specification (`w14:bevelT`).
    pub bevel_top: Option<TextBevelSpec>,
    /// Bottom face bevel specification (`w14:bevelB`).
    pub bevel_bottom: Option<TextBevelSpec>,
    /// Extrusion side-wall RGB color and alpha (`w14:extrusionClr`).
    pub extrusion_color: Option<(RgbColor, f32)>,
    /// Contour rim RGB color and alpha (`w14:contourClr`).
    pub contour_color: Option<(RgbColor, f32)>,
}

/// Cascaded Word 2010 `w14:*` rich text effects attached to a run.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextEffectsSpec {
    pub glow: Option<TextGlowEffect>,
    pub shadow: Option<TextShadowEffect>,
    pub reflection: Option<TextReflectionEffect>,
    pub text_outline: Option<TextOutlineEffect>,
    pub text_fill: Option<TextFillEffect>,
    pub scene_3d: Option<TextScene3dEffect>,
    pub props_3d: Option<TextProps3dEffect>,
}

impl TextEffectsSpec {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.glow.is_none()
            && self.shadow.is_none()
            && self.reflection.is_none()
            && self.text_outline.is_none()
            && self.text_fill.is_none()
            && self.scene_3d.is_none()
            && self.props_3d.is_none()
    }

    /// Merges higher-precedence `w14:*` slots over `self` (per-effect slot cascade).
    pub fn merge_from(&mut self, higher: &Self) {
        if higher.glow.is_some() {
            self.glow = higher.glow;
        }
        if higher.shadow.is_some() {
            self.shadow = higher.shadow;
        }
        if higher.reflection.is_some() {
            self.reflection = higher.reflection;
        }
        if higher.text_outline.is_some() {
            self.text_outline = higher.text_outline.clone();
        }
        if higher.text_fill.is_some() {
            self.text_fill = higher.text_fill.clone();
        }
        if higher.scene_3d.is_some() {
            self.scene_3d = higher.scene_3d;
        }
        if higher.props_3d.is_some() {
            self.props_3d = higher.props_3d;
        }
    }

    pub(crate) fn update_hash(&self, h: &mut dyn EffectHashSink) {
        hash_opt_glow(h, self.glow);
        hash_opt_shadow(h, self.shadow);
        hash_opt_reflection(h, self.reflection);
        hash_opt_outline(h, self.text_outline.as_ref());
        hash_opt_fill(h, self.text_fill.as_ref());
        hash_opt_scene3d(h, self.scene_3d);
        hash_opt_props3d(h, self.props_3d);
    }
}

/// DrawingML shape effects (`a:effectLst`, `a:scene3d`, `a:sp3d`, and `a:effectRef`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShapeEffectsSpec {
    pub outer_shadow: Option<TextShadowEffect>,
    pub inner_shadow: Option<TextShadowEffect>,
    pub glow: Option<TextGlowEffect>,
    pub reflection: Option<TextReflectionEffect>,
    pub soft_edge_pt: f32,
    pub blur_pt: f32,
    pub blur_grow: bool,
    pub scene_3d: Option<TextScene3dEffect>,
    pub props_3d: Option<TextProps3dEffect>,
}

impl Default for ShapeEffectsSpec {
    fn default() -> Self {
        Self {
            outer_shadow: None,
            inner_shadow: None,
            glow: None,
            reflection: None,
            soft_edge_pt: 0.0,
            blur_pt: 0.0,
            blur_grow: true,
            scene_3d: None,
            props_3d: None,
        }
    }
}

impl ShapeEffectsSpec {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.outer_shadow.is_none()
            && self.inner_shadow.is_none()
            && self.glow.is_none()
            && self.reflection.is_none()
            && self.soft_edge_pt <= 0.0
            && self.blur_pt <= 0.0
            && self.scene_3d.is_none()
            && self.props_3d.is_none()
    }

    pub(crate) fn update_hash(&self, h: &mut dyn EffectHashSink) {
        hash_opt_shadow(h, self.outer_shadow);
        hash_opt_shadow(h, self.inner_shadow);
        hash_opt_glow(h, self.glow);
        hash_opt_reflection(h, self.reflection);
        h.put_f32(self.soft_edge_pt);
        h.put_f32(self.blur_pt);
        h.put_u8(u8::from(self.blur_grow));
        hash_opt_scene3d(h, self.scene_3d);
        hash_opt_props3d(h, self.props_3d);
    }
}

/// Converts a theme `<a:effectStyle>` into a [`ShapeEffectsSpec`] substituting `phClr`.
pub(crate) fn shape_effects_from_fmt_style(
    style: &ThemeFmtEffectStyle,
    theme: &ThemeCatalog,
    ph_color: Option<(RgbColor, f32)>,
) -> ShapeEffectsSpec {
    let outer_shadow = style.outer_shadow.as_ref().and_then(|sh| {
        let (color, alpha) = sh.color.resolve(theme, ph_color)?;
        Some(TextShadowEffect {
            blur_radius_pt: emu_to_f32(sh.blur_rad_emu).clamp(0.0, MAX_EFFECT_RADIUS_PT),
            dist_pt: emu_to_f32(sh.dist_emu).clamp(0.0, MAX_EFFECT_DIST_PT),
            dir_deg: Angle60k(sh.dir_60k).to_degrees() as f32,
            sx: (Percentage1000(sh.sx_100k).to_fraction() as f32).clamp(-4.0, 4.0),
            sy: (Percentage1000(sh.sy_100k).to_fraction() as f32).clamp(-4.0, 4.0),
            kx_deg: (Angle60k(sh.kx_60k).to_degrees() as f32).clamp(-75.0, 75.0),
            ky_deg: (Angle60k(sh.ky_60k).to_degrees() as f32).clamp(-75.0, 75.0),
            align: EffectRectAlign::from_ooxml(&sh.align).unwrap_or(EffectRectAlign::Bottom),
            color,
            alpha,
        })
    });
    let glow = style.glow.as_ref().and_then(|(rad, entry)| {
        let (color, alpha) = entry.resolve(theme, ph_color)?;
        Some(TextGlowEffect {
            radius_pt: emu_to_f32(*rad).clamp(0.0, MAX_EFFECT_RADIUS_PT),
            color,
            alpha,
        })
    });
    ShapeEffectsSpec {
        outer_shadow,
        inner_shadow: None,
        glow,
        reflection: None,
        soft_edge_pt: emu_to_f32(style.soft_edge_emu).clamp(0.0, MAX_EFFECT_RADIUS_PT),
        blur_pt: emu_to_f32(style.blur_emu).clamp(0.0, MAX_EFFECT_RADIUS_PT),
        blur_grow: true,
        scene_3d: None,
        props_3d: None,
    }
}

/// Parses DrawingML `<a:effectLst>`, `<a:scene3d>`, and `<a:sp3d>` on `<spPr>`/`<grpSpPr>`,
/// layering onto an optional theme `<a:effectRef>` base.
pub(crate) fn parse_dml_sp_effects(
    sp_pr: &OoxmlElement,
    base: Option<ShapeEffectsSpec>,
    theme: &ThemeCatalog,
) -> Option<ShapeEffectsSpec> {
    let mut spec = base.unwrap_or_default();
    if let Some(eff_lst) = find_local_child(sp_pr, "effectLst") {
        if let Some(el) = find_local_child(eff_lst, "outerShdw")
            && let Some(sh) = parse_w14_shadow(el, theme)
        {
            spec.outer_shadow = Some(sh);
        }
        if let Some(el) = find_local_child(eff_lst, "innerShdw")
            && let Some(sh) = parse_w14_shadow(el, theme)
        {
            spec.inner_shadow = Some(sh);
        }
        if let Some(el) = find_local_child(eff_lst, "glow")
            && let Some(gl) = parse_w14_glow(el, theme)
        {
            spec.glow = Some(gl);
        }
        if let Some(el) = find_local_child(eff_lst, "reflection") {
            spec.reflection = Some(parse_w14_reflection(el));
        }
        if let Some(el) = find_local_child(eff_lst, "softEdge") {
            spec.soft_edge_pt = attr_w14_i64(el, "rad")
                .map_or(0.0, emu_to_f32)
                .clamp(0.0, MAX_EFFECT_RADIUS_PT);
        }
        if let Some(el) = find_local_child(eff_lst, "blur") {
            spec.blur_pt = attr_w14_i64(el, "rad")
                .map_or(0.0, emu_to_f32)
                .clamp(0.0, MAX_EFFECT_RADIUS_PT);
            spec.blur_grow = attr_w14_str(el, "grow").is_none_or(|v| v != "0" && v != "false");
        }
    }
    if let Some(sc) = find_local_child(sp_pr, "scene3d") {
        spec.scene_3d = Some(parse_w14_scene3d(sc));
    }
    if let Some(sp3d) = find_local_child(sp_pr, "sp3d") {
        spec.props_3d = Some(parse_w14_props3d(sp3d, theme));
    }
    (!spec.is_empty()).then_some(spec)
}

/// DrawingML WordArt preset text warp (`a:prstTxWarp/@prst`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TextWarpPreset {
    #[default]
    NoShape = 0,
    Plain = 1,
    ArchUp = 2,
    ArchDown = 3,
    ArchUpPour = 4,
    ArchDownPour = 5,
    Circle = 6,
    CirclePour = 7,
    Button = 8,
    ButtonPour = 9,
    CurveUp = 10,
    CurveDown = 11,
    CanUp = 12,
    CanDown = 13,
    Wave1 = 14,
    Wave2 = 15,
    Wave4 = 16,
    DoubleWave1 = 17,
    Inflate = 18,
    Deflate = 19,
    InflateBottom = 20,
    DeflateBottom = 21,
    InflateTop = 22,
    DeflateTop = 23,
    Chevron = 24,
    ChevronInverted = 25,
    Triangle = 26,
    TriangleInverted = 27,
    SlantUp = 28,
    SlantDown = 29,
    CascadeUp = 30,
    CascadeDown = 31,
    FadeRight = 32,
    FadeLeft = 33,
    FadeUp = 34,
    FadeDown = 35,
    Stop = 36,
}

impl TextWarpPreset {
    /// Parses an OOXML `ST_TextShapeType` token into a [`TextWarpPreset`].
    #[must_use]
    pub fn from_ooxml_str(raw: &str) -> Option<Self> {
        match raw.trim() {
            "textNoShape" => Some(Self::NoShape),
            "textPlain" => Some(Self::Plain),
            "textArchUp" => Some(Self::ArchUp),
            "textArchDown" => Some(Self::ArchDown),
            "textArchUpPour" => Some(Self::ArchUpPour),
            "textArchDownPour" => Some(Self::ArchDownPour),
            "textCircle" => Some(Self::Circle),
            "textCirclePour" => Some(Self::CirclePour),
            "textButton" => Some(Self::Button),
            "textButtonPour" => Some(Self::ButtonPour),
            "textCurveUp" => Some(Self::CurveUp),
            "textCurveDown" => Some(Self::CurveDown),
            "textCanUp" => Some(Self::CanUp),
            "textCanDown" => Some(Self::CanDown),
            "textWave1" => Some(Self::Wave1),
            "textWave2" => Some(Self::Wave2),
            "textWave4" => Some(Self::Wave4),
            "textDoubleWave1" => Some(Self::DoubleWave1),
            "textInflate" => Some(Self::Inflate),
            "textDeflate" => Some(Self::Deflate),
            "textInflateBottom" => Some(Self::InflateBottom),
            "textDeflateBottom" => Some(Self::DeflateBottom),
            "textInflateTop" => Some(Self::InflateTop),
            "textDeflateTop" => Some(Self::DeflateTop),
            "textChevron" => Some(Self::Chevron),
            "textChevronInverted" => Some(Self::ChevronInverted),
            "textTriangle" => Some(Self::Triangle),
            "textTriangleInverted" => Some(Self::TriangleInverted),
            "textSlantUp" => Some(Self::SlantUp),
            "textSlantDown" => Some(Self::SlantDown),
            "textCascadeUp" => Some(Self::CascadeUp),
            "textCascadeDown" => Some(Self::CascadeDown),
            "textFadeRight" => Some(Self::FadeRight),
            "textFadeLeft" => Some(Self::FadeLeft),
            "textFadeUp" => Some(Self::FadeUp),
            "textFadeDown" => Some(Self::FadeDown),
            "textStop" => Some(Self::Stop),
            _ => None,
        }
    }

    #[must_use]
    pub const fn is_identity(self) -> bool {
        matches!(self, Self::NoShape | Self::Plain)
    }
}

/// Parsed DrawingML `<a:prstTxWarp>` specification with bounded adjustment handles.
#[derive(Debug, Clone, PartialEq)]
pub struct TextWarpSpec {
    /// WordArt warp preset identifier (`@prst`).
    pub preset: TextWarpPreset,
    /// Optional first adjustment guide (`adj` / `adj1` in OOXML units).
    pub adj1: Option<f64>,
    /// Optional second adjustment guide (`adj2` in OOXML units).
    pub adj2: Option<f64>,
}

impl TextWarpSpec {
    pub(crate) fn update_hash(&self, h: &mut dyn EffectHashSink) {
        h.put_u8(self.preset as u8);
        match self.adj1 {
            Some(v) => {
                h.put_u8(1);
                h.put_f64(v);
            }
            None => h.put_u8(0),
        }
        match self.adj2 {
            Some(v) => {
                h.put_u8(1);
                h.put_f64(v);
            }
            None => h.put_u8(0),
        }
    }
}

/// Parses `<a:prstTxWarp prst="...">` inside `<a:bodyPr>` or `<wps:bodyPr>`.
#[must_use]
pub fn parse_prst_tx_warp(body_pr: &OoxmlElement) -> Option<TextWarpSpec> {
    let warp = find_local_child(body_pr, "prstTxWarp")?;
    let prst_raw = attr_local_str(warp, "prst")?;
    let preset = TextWarpPreset::from_ooxml_str(prst_raw)?;
    if preset.is_identity() {
        return None;
    }
    let mut adj1 = None;
    let mut adj2 = None;
    if let Some(av_lst) = find_local_child(warp, "avLst") {
        for child in &av_lst.children {
            let Some(gd) = child.as_element() else {
                continue;
            };
            if gd.local_name.as_ref() != "gd" {
                continue;
            }
            let Some(name) = attr_local_str(gd, "name") else {
                continue;
            };
            let Some(fmla) = attr_local_str(gd, "fmla") else {
                continue;
            };
            let Some(raw) = fmla.trim().strip_prefix("val ") else {
                continue;
            };
            let Ok(val) = fast_float2::parse::<f64, _>(raw.trim()) else {
                continue;
            };
            if !val.is_finite() {
                continue;
            }
            let clamped = val.clamp(-MAX_WARP_ADJ_MAGNITUDE, MAX_WARP_ADJ_MAGNITUDE);
            match name.trim() {
                "adj" | "adj1" => adj1 = Some(clamped),
                "adj2" => adj2 = Some(clamped),
                _ => {}
            }
        }
    }
    Some(TextWarpSpec { preset, adj1, adj2 })
}

/// Parses Word 2010 `w14:*` rich text effects from a `<w:rPr>` element.
#[must_use]
pub fn parse_w14_text_effects(
    rpr: &OoxmlElement,
    theme: &ThemeCatalog,
) -> Option<TextEffectsSpec> {
    let mut out = TextEffectsSpec::default();
    let mut any = false;
    for child in &rpr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::W14 {
            continue;
        }
        match ce.local_name.as_ref() {
            "glow" => {
                if let Some(g) = parse_w14_glow(ce, theme) {
                    out.glow = Some(g);
                    any = true;
                }
            }
            "shadow" => {
                if let Some(s) = parse_w14_shadow(ce, theme) {
                    out.shadow = Some(s);
                    any = true;
                }
            }
            "reflection" => {
                out.reflection = Some(parse_w14_reflection(ce));
                any = true;
            }
            "textOutline" => {
                out.text_outline = Some(parse_w14_text_outline(ce, theme));
                any = true;
            }
            "textFill" => {
                if let Some(f) = parse_w14_text_fill(ce, theme) {
                    out.text_fill = Some(f);
                    any = true;
                }
            }
            "scene3d" => {
                out.scene_3d = Some(parse_w14_scene3d(ce));
                any = true;
            }
            "props3d" => {
                out.props_3d = Some(parse_w14_props3d(ce, theme));
                any = true;
            }
            _ => {}
        }
    }
    any.then_some(out)
}

fn parse_w14_glow(el: &OoxmlElement, theme: &ThemeCatalog) -> Option<TextGlowEffect> {
    let radius_pt = attr_w14_i64(el, "rad")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_RADIUS_PT);
    let (color, alpha) = resolve_w14_color_rgba(el, theme)?;
    Some(TextGlowEffect {
        radius_pt,
        color,
        alpha,
    })
}

fn parse_w14_shadow(el: &OoxmlElement, theme: &ThemeCatalog) -> Option<TextShadowEffect> {
    let (color, alpha) = resolve_w14_color_rgba(el, theme)?;
    let blur_radius_pt = attr_w14_i64(el, "blurRad")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_RADIUS_PT);
    let dist_pt = attr_w14_i64(el, "dist")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_DIST_PT);
    let dir_deg = attr_w14_angle_deg(el, "dir").unwrap_or(0.0);
    let sx = attr_w14_pct_frac(el, "sx")
        .map_or(1.0, |v| (v as f32).clamp(-4.0, 4.0));
    let sy = attr_w14_pct_frac(el, "sy")
        .map_or(1.0, |v| (v as f32).clamp(-4.0, 4.0));
    let kx_deg = attr_w14_angle_deg(el, "kx")
        .map_or(0.0, |v| v.clamp(-75.0, 75.0));
    let ky_deg = attr_w14_angle_deg(el, "ky")
        .map_or(0.0, |v| v.clamp(-75.0, 75.0));
    let align = attr_w14_str(el, "algn")
        .and_then(EffectRectAlign::from_ooxml)
        .unwrap_or(EffectRectAlign::Bottom);
    Some(TextShadowEffect {
        blur_radius_pt,
        dist_pt,
        dir_deg,
        sx,
        sy,
        kx_deg,
        ky_deg,
        align,
        color,
        alpha,
    })
}

fn parse_w14_reflection(el: &OoxmlElement) -> TextReflectionEffect {
    let blur_radius_pt = attr_w14_i64(el, "blurRad")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_RADIUS_PT);
    let start_alpha = attr_w14_pct_frac(el, "stA")
        .map_or(1.0, |v| (v as f32).clamp(0.0, 1.0));
    let start_pos = attr_w14_pct_frac(el, "stPos")
        .map_or(0.0, |v| (v as f32).clamp(0.0, 1.0));
    let end_alpha = attr_w14_pct_frac(el, "endA")
        .map_or(0.0, |v| (v as f32).clamp(0.0, 1.0));
    let end_pos = attr_w14_pct_frac(el, "endPos")
        .map_or(1.0, |v| (v as f32).clamp(0.0, 1.0));
    let dist_pt = attr_w14_i64(el, "dist")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_DIST_PT);
    let dir_deg = attr_w14_angle_deg(el, "dir").unwrap_or(90.0);
    let fade_dir_deg = attr_w14_angle_deg(el, "fadeDir").unwrap_or(90.0);
    let sx = attr_w14_pct_frac(el, "sx")
        .map_or(1.0, |v| (v as f32).clamp(-4.0, 4.0));
    let sy = attr_w14_pct_frac(el, "sy")
        .map_or(-1.0, |v| (v as f32).clamp(-4.0, 4.0));
    let kx_deg = attr_w14_angle_deg(el, "kx")
        .map_or(0.0, |v| v.clamp(-75.0, 75.0));
    let ky_deg = attr_w14_angle_deg(el, "ky")
        .map_or(0.0, |v| v.clamp(-75.0, 75.0));
    let align = attr_w14_str(el, "algn")
        .and_then(EffectRectAlign::from_ooxml)
        .unwrap_or(EffectRectAlign::BottomLeft);
    TextReflectionEffect {
        blur_radius_pt,
        start_alpha,
        start_pos,
        end_alpha,
        end_pos,
        dist_pt,
        dir_deg,
        fade_dir_deg,
        sx,
        sy,
        kx_deg,
        ky_deg,
        align,
    }
}

fn parse_w14_text_fill(el: &OoxmlElement, theme: &ThemeCatalog) -> Option<TextFillEffect> {
    if find_local_child(el, "noFill").is_some() {
        return Some(TextFillEffect::NoFill);
    }
    if let Some(solid) = find_local_child(el, "solidFill")
        && let Some((color, alpha)) = resolve_w14_color_rgba(solid, theme)
    {
        return Some(TextFillEffect::Solid { color, alpha });
    }
    if let Some(gf) = find_local_child(el, "gradFill") {
        return parse_w14_grad_fill(gf, theme).map(|g| match g {
            ParsedGradient::Linear { angle_deg, stops } => {
                TextFillEffect::LinearGradient { angle_deg, stops }
            }
            ParsedGradient::Radial {
                center_x,
                center_y,
                stops,
            } => TextFillEffect::RadialGradient {
                center_x,
                center_y,
                stops,
            },
        });
    }
    None
}

pub(crate) fn parse_w14_text_outline(el: &OoxmlElement, theme: &ThemeCatalog) -> TextOutlineEffect {
    parse_outline_inner(el, theme, true)
}

pub(crate) fn parse_dml_ln_outline(el: &OoxmlElement, theme: &ThemeCatalog) -> TextOutlineEffect {
    parse_outline_inner(el, theme, false)
}

fn parse_outline_inner(
    el: &OoxmlElement,
    theme: &ThemeCatalog,
    default_black_when_omitted: bool,
) -> TextOutlineEffect {
    let width_pt = attr_w14_i64(el, "w")
        .map_or(0.75, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_OUTLINE_PT);
    let cap = match attr_w14_str(el, "cap").map(str::trim) {
        Some("rnd") => TextOutlineCap::Round,
        Some("sq") => TextOutlineCap::Square,
        _ => TextOutlineCap::Butt,
    };
    let compound = match attr_w14_str(el, "cmpd").map(str::trim) {
        Some("dbl") => TextOutlineCompound::Double,
        Some("thickThin") => TextOutlineCompound::ThickThin,
        Some("thinThick") => TextOutlineCompound::ThinThick,
        Some("tri") => TextOutlineCompound::Triple,
        _ => TextOutlineCompound::Single,
    };
    let dash = find_local_child(el, "prstDash")
        .and_then(|d| attr_w14_str(d, "val"))
        .map_or(TextOutlineDash::Solid, |v| match v.trim() {
            "dot" => TextOutlineDash::Dot,
            "dash" => TextOutlineDash::Dash,
            "lgDash" => TextOutlineDash::LgDash,
            "dashDot" => TextOutlineDash::DashDot,
            "lgDashDot" => TextOutlineDash::LgDashDot,
            "lgDashDotDot" => TextOutlineDash::LgDashDotDot,
            "sysDot" => TextOutlineDash::SysDot,
            "sysDash" => TextOutlineDash::SysDash,
            "sysDashDot" => TextOutlineDash::SysDashDot,
            "sysDashDotDot" => TextOutlineDash::SysDashDotDot,
            _ => TextOutlineDash::Solid,
        });
    let join = if find_local_child(el, "round").is_some() {
        TextOutlineJoin::Round
    } else if find_local_child(el, "bevel").is_some() {
        TextOutlineJoin::Bevel
    } else if let Some(miter) = find_local_child(el, "miter") {
        let limit = attr_w14_pct_frac(miter, "lim")
            .map_or(4.0, |v| (v as f32).clamp(1.0, 20.0));
        TextOutlineJoin::Miter { limit }
    } else {
        TextOutlineJoin::default()
    };

    let fill = if find_local_child(el, "noFill").is_some() {
        TextOutlineFill::None
    } else if let Some(solid) = find_local_child(el, "solidFill")
        && let Some((color, alpha)) = resolve_w14_color_rgba(solid, theme)
    {
        TextOutlineFill::Solid { color, alpha }
    } else if let Some(gf) = find_local_child(el, "gradFill")
        && let Some(grad) = parse_w14_grad_fill(gf, theme)
    {
        match grad {
            ParsedGradient::Linear { angle_deg, stops } => {
                TextOutlineFill::LinearGradient { angle_deg, stops }
            }
            ParsedGradient::Radial {
                center_x,
                center_y,
                stops,
            } => TextOutlineFill::RadialGradient {
                center_x,
                center_y,
                stops,
            },
        }
    } else if let Some((color, alpha)) = resolve_w14_color_rgba(el, theme) {
        TextOutlineFill::Solid { color, alpha }
    } else if default_black_when_omitted {
        TextOutlineFill::Solid {
            color: RgbColor::new(0, 0, 0),
            alpha: 1.0,
        }
    } else {
        TextOutlineFill::None
    };

    TextOutlineEffect {
        width_pt,
        cap,
        join,
        compound,
        dash,
        fill,
    }
}

fn parse_w14_scene3d(el: &OoxmlElement) -> TextScene3dEffect {
    let camera = find_local_child(el, "camera");
    let camera_preset = camera
        .and_then(|c| attr_w14_str(c, "prst"))
        .map_or(CameraPreset3d::OrthographicFront, CameraPreset3d::from_ooxml);
    let rot = camera.and_then(|c| find_local_child(c, "rot"));
    let lat_deg = rot.and_then(|r| attr_w14_angle_deg(r, "lat")).unwrap_or(0.0);
    let lon_deg = rot.and_then(|r| attr_w14_angle_deg(r, "lon")).unwrap_or(0.0);
    let rev_deg = rot.and_then(|r| attr_w14_angle_deg(r, "rev")).unwrap_or(0.0);

    let rig_el = find_local_child(el, "lightRig");
    let light_rig = rig_el
        .and_then(|r| attr_w14_str(r, "rig"))
        .map_or(LightRig3d::ThreePt, LightRig3d::from_ooxml);
    let light_dir = rig_el
        .and_then(|r| attr_w14_str(r, "dir"))
        .and_then(EffectRectAlign::from_ooxml)
        .unwrap_or(EffectRectAlign::TopLeft);

    TextScene3dEffect {
        camera_preset,
        lat_deg,
        lon_deg,
        rev_deg,
        light_rig,
        light_dir,
    }
}

fn parse_w14_props3d(el: &OoxmlElement, theme: &ThemeCatalog) -> TextProps3dEffect {
    let extrusion_h_pt = attr_w14_i64(el, "extrusionH")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_3D_PT);
    let contour_w_pt = attr_w14_i64(el, "contourW")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_CONTOUR_PT);
    let z_pt = attr_w14_i64(el, "z")
        .map_or(0.0, emu_to_f32)
        .clamp(-MAX_EFFECT_3D_PT, MAX_EFFECT_3D_PT);
    let material = attr_w14_str(el, "prstMaterial")
        .map_or(MaterialPreset3d::WarmMatte, MaterialPreset3d::from_ooxml);
    let bevel_top = find_local_child(el, "bevelT").map(parse_bevel);
    let bevel_bottom = find_local_child(el, "bevelB").map(parse_bevel);
    let extrusion_color =
        find_local_child(el, "extrusionClr").and_then(|c| resolve_w14_color_rgba(c, theme));
    let contour_color =
        find_local_child(el, "contourClr").and_then(|c| resolve_w14_color_rgba(c, theme));
    TextProps3dEffect {
        extrusion_h_pt,
        contour_w_pt,
        z_pt,
        material,
        bevel_top,
        bevel_bottom,
        extrusion_color,
        contour_color,
    }
}

fn parse_bevel(el: &OoxmlElement) -> TextBevelSpec {
    let width_pt = attr_w14_i64(el, "w")
        .map_or(6.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_CONTOUR_PT);
    let height_pt = attr_w14_i64(el, "h")
        .map_or(6.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_CONTOUR_PT);
    let preset = attr_w14_str(el, "prst")
        .map_or(BevelPreset3d::Circle, BevelPreset3d::from_ooxml);
    TextBevelSpec {
        width_pt,
        height_pt,
        preset,
    }
}

enum ParsedGradient {
    Linear {
        angle_deg: f64,
        stops: Arc<[GradientStop]>,
    },
    Radial {
        center_x: f64,
        center_y: f64,
        stops: Arc<[GradientStop]>,
    },
}

fn parse_w14_grad_fill(gf: &OoxmlElement, theme: &ThemeCatalog) -> Option<ParsedGradient> {
    let gs_lst = find_local_child(gf, "gsLst")?;
    let mut stops = Vec::new();
    for ch in &gs_lst.children {
        if stops.len() >= MAX_GRADIENT_STOPS {
            break;
        }
        let Some(gs) = ch.as_element() else {
            continue;
        };
        if gs.local_name.as_ref() != "gs" {
            continue;
        }
        let pos = attr_w14_pct_frac(gs, "pos")
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        if let Some((color, alpha)) = resolve_w14_color_rgba(gs, theme) {
            stops.push(GradientStop { pos, color, alpha });
        }
    }
    if stops.is_empty() {
        return None;
    }
    stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    if let Some(path_el) = find_local_child(gf, "path") {
        let (cx, cy) = find_local_child(path_el, "fillToRect").map_or((0.5, 0.5), |r| {
            let l = attr_w14_pct_frac(r, "l").unwrap_or(0.5);
            let t = attr_w14_pct_frac(r, "t").unwrap_or(0.5);
            let rr = attr_w14_pct_frac(r, "r").unwrap_or(0.5);
            let b = attr_w14_pct_frac(r, "b").unwrap_or(0.5);
            (
                (0.5 * (l + (1.0 - rr))).clamp(0.0, 1.0),
                (0.5 * (t + (1.0 - b))).clamp(0.0, 1.0),
            )
        });
        return Some(ParsedGradient::Radial {
            center_x: cx,
            center_y: cy,
            stops: Arc::from(stops),
        });
    }
    let angle_deg = find_local_child(gf, "lin")
        .and_then(|lin| attr_w14_i64(lin, "ang"))
        .map_or(0.0, |v| {
            Angle60k(v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32).to_degrees()
        });
    Some(ParsedGradient::Linear {
        angle_deg,
        stops: Arc::from(stops),
    })
}

/// Resolves any DrawingML or `w14:*` color container (`srgbClr`, `schemeClr`, `hslClr`, `sysClr`,
/// `prstClr`, `scrgbClr`) with optional `phClr` substitution and ordered color transforms.
pub(crate) fn resolve_color_rgba_ex(
    container: &OoxmlElement,
    theme: &ThemeCatalog,
    ph_color: Option<(RgbColor, f32)>,
) -> Option<(RgbColor, f32)> {
    parse_color_entry(container)?.resolve(theme, ph_color)
}

/// Resolves a single DrawingML color element (`srgbClr`, `schemeClr`, etc.) directly.
pub(crate) fn resolve_color_element_rgba(
    color_el: &OoxmlElement,
    theme: &ThemeCatalog,
) -> Option<(RgbColor, f32)> {
    parse_color_element(color_el)?.resolve(theme, None)
}

/// Resolves a `w14:*` or `a:*` color container without placeholder color substitution.
pub(crate) fn resolve_w14_color_rgba(
    container: &OoxmlElement,
    theme: &ThemeCatalog,
) -> Option<(RgbColor, f32)> {
    resolve_color_rgba_ex(container, theme, None)
}

fn find_local_child<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    el.children.iter().find_map(|c| match c {
        OoxmlNode::Element(ce) if ce.local_name.as_ref() == local => Some(ce.as_ref()),
        _ => None,
    })
}

fn attr_local_str<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

fn attr_w14_str<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attr(&XmlNamespace::W14, local)
        .or_else(|| el.attr(&XmlNamespace::None, local))
        .or_else(|| attr_local_str(el, local))
}

fn attr_w14_i64(el: &OoxmlElement, local: &str) -> Option<i64> {
    attr_w14_str(el, local)?.trim().parse::<i64>().ok()
}

fn attr_w14_angle_deg(el: &OoxmlElement, local: &str) -> Option<f32> {
    let raw = attr_w14_i64(el, local)?;
    let clamped = raw.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let deg = Angle60k(clamped).to_degrees() as f32;
    deg.is_finite().then_some(deg)
}

fn attr_w14_pct_frac(el: &OoxmlElement, local: &str) -> Option<f64> {
    parse_ooxml_pct_frac(attr_w14_str(el, local)?)
}

fn parse_ooxml_pct_frac(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if let Some(pct_str) = trimmed.strip_suffix('%') {
        let v = fast_float2::parse::<f64, _>(pct_str.trim()).ok()?;
        return v.is_finite().then_some(v / 100.0);
    }
    let v = trimmed.parse::<i64>().ok()?;
    let clamped = v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    Some(Percentage1000(clamped).to_fraction())
}

fn emu_to_f32(emu: i64) -> f32 {
    let v = (emu.max(0) as f64 / EMU_PER_PT) as f32;
    if v.is_finite() { v } else { 0.0 }
}

fn hash_opt_glow(h: &mut dyn EffectHashSink, glow: Option<TextGlowEffect>) {
    match glow {
        None => h.put_u8(0),
        Some(g) => {
            h.put_u8(1);
            h.put_f32(g.radius_pt);
            h.put_rgb(g.color);
            h.put_f32(g.alpha);
        }
    }
}

fn hash_opt_shadow(h: &mut dyn EffectHashSink, shadow: Option<TextShadowEffect>) {
    match shadow {
        None => h.put_u8(0),
        Some(s) => {
            h.put_u8(1);
            h.put_f32(s.blur_radius_pt);
            h.put_f32(s.dist_pt);
            h.put_f32(s.dir_deg);
            h.put_f32(s.sx);
            h.put_f32(s.sy);
            h.put_f32(s.kx_deg);
            h.put_f32(s.ky_deg);
            h.put_u8(s.align as u8);
            h.put_rgb(s.color);
            h.put_f32(s.alpha);
        }
    }
}

fn hash_opt_reflection(h: &mut dyn EffectHashSink, refl: Option<TextReflectionEffect>) {
    match refl {
        None => h.put_u8(0),
        Some(r) => {
            h.put_u8(1);
            h.put_f32(r.blur_radius_pt);
            h.put_f32(r.start_alpha);
            h.put_f32(r.start_pos);
            h.put_f32(r.end_alpha);
            h.put_f32(r.end_pos);
            h.put_f32(r.dist_pt);
            h.put_f32(r.dir_deg);
            h.put_f32(r.fade_dir_deg);
            h.put_f32(r.sx);
            h.put_f32(r.sy);
            h.put_f32(r.kx_deg);
            h.put_f32(r.ky_deg);
            h.put_u8(r.align as u8);
        }
    }
}

fn hash_stops(h: &mut dyn EffectHashSink, stops: &[GradientStop]) {
    h.put_u64(stops.len() as u64);
    for st in stops {
        h.put_f64(st.pos);
        h.put_rgb(st.color);
        h.put_f32(st.alpha);
    }
}

fn hash_opt_fill(h: &mut dyn EffectHashSink, fill: Option<&TextFillEffect>) {
    match fill {
        None => h.put_u8(0),
        Some(TextFillEffect::NoFill) => h.put_u8(1),
        Some(TextFillEffect::Solid { color, alpha }) => {
            h.put_u8(2);
            h.put_rgb(*color);
            h.put_f32(*alpha);
        }
        Some(TextFillEffect::LinearGradient { angle_deg, stops }) => {
            h.put_u8(3);
            h.put_f64(*angle_deg);
            hash_stops(h, stops);
        }
        Some(TextFillEffect::RadialGradient {
            center_x,
            center_y,
            stops,
        }) => {
            h.put_u8(4);
            h.put_f64(*center_x);
            h.put_f64(*center_y);
            hash_stops(h, stops);
        }
    }
}

fn hash_opt_outline(h: &mut dyn EffectHashSink, outline: Option<&TextOutlineEffect>) {
    match outline {
        None => h.put_u8(0),
        Some(o) => {
            h.put_u8(1);
            h.put_f32(o.width_pt);
            h.put_u8(o.cap as u8);
            match o.join {
                TextOutlineJoin::Round => h.put_u8(0),
                TextOutlineJoin::Bevel => h.put_u8(1),
                TextOutlineJoin::Miter { limit } => {
                    h.put_u8(2);
                    h.put_f32(limit);
                }
            }
            h.put_u8(o.compound as u8);
            h.put_u8(o.dash as u8);
            match &o.fill {
                TextOutlineFill::None => h.put_u8(0),
                TextOutlineFill::Solid { color, alpha } => {
                    h.put_u8(1);
                    h.put_rgb(*color);
                    h.put_f32(*alpha);
                }
                TextOutlineFill::LinearGradient { angle_deg, stops } => {
                    h.put_u8(2);
                    h.put_f64(*angle_deg);
                    hash_stops(h, stops);
                }
                TextOutlineFill::RadialGradient {
                    center_x,
                    center_y,
                    stops,
                } => {
                    h.put_u8(3);
                    h.put_f64(*center_x);
                    h.put_f64(*center_y);
                    hash_stops(h, stops);
                }
            }
        }
    }
}

fn hash_opt_scene3d(h: &mut dyn EffectHashSink, scene: Option<TextScene3dEffect>) {
    match scene {
        None => h.put_u8(0),
        Some(s) => {
            h.put_u8(1);
            h.put_u8(s.camera_preset as u8);
            h.put_f32(s.lat_deg);
            h.put_f32(s.lon_deg);
            h.put_f32(s.rev_deg);
            h.put_u8(s.light_rig as u8);
            h.put_u8(s.light_dir as u8);
        }
    }
}

fn hash_opt_bevel(h: &mut dyn EffectHashSink, bevel: Option<TextBevelSpec>) {
    match bevel {
        None => h.put_u8(0),
        Some(b) => {
            h.put_u8(1);
            h.put_f32(b.width_pt);
            h.put_f32(b.height_pt);
            h.put_u8(b.preset as u8);
        }
    }
}

fn hash_opt_rgba(h: &mut dyn EffectHashSink, rgba: Option<(RgbColor, f32)>) {
    match rgba {
        None => h.put_u8(0),
        Some((c, a)) => {
            h.put_u8(1);
            h.put_rgb(c);
            h.put_f32(a);
        }
    }
}

fn hash_opt_props3d(h: &mut dyn EffectHashSink, props: Option<TextProps3dEffect>) {
    match props {
        None => h.put_u8(0),
        Some(p) => {
            h.put_u8(1);
            h.put_f32(p.extrusion_h_pt);
            h.put_f32(p.contour_w_pt);
            h.put_f32(p.z_pt);
            h.put_u8(p.material as u8);
            hash_opt_bevel(h, p.bevel_top);
            hash_opt_bevel(h, p.bevel_bottom);
            hash_opt_rgba(h, p.extrusion_color);
            hash_opt_rgba(h, p.contour_color);
        }
    }
}

#[cfg(test)]
mod tests;
