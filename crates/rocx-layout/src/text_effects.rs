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
mod tests {
    use super::*;
    use crate::cascade::StyleCascade;
    use crate::{
        BlockBox, CompatibilityProfile, InlineSpacerKind, LayoutOptions, layout_document_full,
    };
    use rocx_contracts::PartId;
    use rocx_store::{DRAWINGML_NS, W14_NS, WML_NS, WPS_NS};

    fn parse_doc_first_child_named(xml: &str, local: &str) -> OoxmlElement {
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = crate::tests::build_test_pkg(xml, &styles, &settings, None, None);
        let part = pkg
            .part(&PartId::new("word/document.xml").expect("part id"))
            .expect("document part");
        find_descendant(&part.root, local).expect("target element").clone()
    }

    fn find_descendant<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
        if el.local_name.as_ref() == local {
            return Some(el);
        }
        for ch in &el.children {
            if let Some(ce) = ch.as_element()
                && let Some(found) = find_descendant(ce, local)
            {
                return Some(found);
            }
        }
        None
    }

    #[test]
    fn parses_all_seven_w14_effects_and_theme_transforms() {
        let theme_xml = format!(
            r#"<a:theme xmlns:a="{DRAWINGML_NS}" name="Test">
                <a:themeElements>
                    <a:clrScheme name="Test">
                        <a:dk1><a:srgbClr val="000000"/></a:dk1>
                        <a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>
                        <a:dk2><a:srgbClr val="1F497D"/></a:dk2>
                        <a:lt2><a:srgbClr val="EEECE1"/></a:lt2>
                        <a:accent1><a:srgbClr val="4472C4"/></a:accent1>
                        <a:accent2><a:srgbClr val="ED7D31"/></a:accent2>
                        <a:accent3><a:srgbClr val="A5A5A5"/></a:accent3>
                        <a:accent4><a:srgbClr val="FFC000"/></a:accent4>
                        <a:accent5><a:srgbClr val="5B9BD5"/></a:accent5>
                        <a:accent6><a:srgbClr val="70AD47"/></a:accent6>
                        <a:hlink><a:srgbClr val="0563C1"/></a:hlink>
                        <a:folHlink><a:srgbClr val="954F72"/></a:folHlink>
                    </a:clrScheme>
                    <a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme>
                    <a:fmtScheme name="Office"/>
                </a:themeElements>
            </a:theme>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:body><w:p><w:r><w:rPr>
                <w14:glow w14:rad="101600">
                    <w14:schemeClr w14:val="accent1">
                        <w14:alpha w14:val="60000"/>
                        <w14:lumMod w14:val="75000"/>
                        <w14:lumOff w14:val="25000"/>
                    </w14:schemeClr>
                </w14:glow>
                <w14:shadow w14:blurRad="50800" w14:dist="38100" w14:dir="2700000"
                            w14:sx="90000" w14:sy="85000" w14:kx="600000" w14:ky="-300000" w14:algn="tl">
                    <w14:srgbClr w14:val="112233"><w14:alpha w14:val="50000"/></w14:srgbClr>
                </w14:shadow>
                <w14:reflection w14:blurRad="12700" w14:stA="80000" w14:stPos="10000"
                                w14:endA="5000" w14:endPos="90000" w14:dist="25400"
                                w14:dir="5400000" w14:fadeDir="5400000" w14:sx="100000" w14:sy="-100000"
                                w14:algn="bl"/>
                <w14:textOutline w14:w="19050" w14:cap="rnd" w14:cmpd="dbl" w14:algn="ctr">
                    <w14:gradFill>
                        <w14:gsLst>
                            <w14:gs w14:pos="0"><w14:srgbClr w14:val="FF0000"/></w14:gs>
                            <w14:gs w14:pos="100000"><w14:srgbClr w14:val="0000FF"><w14:alpha w14:val="50%"/></w14:srgbClr></w14:gs>
                        </w14:gsLst>
                        <w14:lin w14:ang="5400000" w14:scaled="1"/>
                    </w14:gradFill>
                    <w14:prstDash w14:val="dashDot"/>
                    <w14:miter w14:lim="800000"/>
                </w14:textOutline>
                <w14:textFill>
                    <w14:gradFill>
                        <w14:gsLst>
                            <w14:gs w14:pos="0"><w14:srgbClr w14:val="00FF00"/></w14:gs>
                            <w14:gs w14:pos="100000"><w14:srgbClr w14:val="FFFF00"/></w14:gs>
                        </w14:gsLst>
                        <w14:path w14:path="circle"><w14:fillToRect w14:l="25000" w14:t="25000" w14:r="25000" w14:b="25000"/></w14:path>
                    </w14:gradFill>
                </w14:textFill>
                <w14:scene3d>
                    <w14:camera w14:prst="isometricTopUp">
                        <w14:rot w14:lat="1200000" w14:lon="2400000" w14:rev="0"/>
                    </w14:camera>
                    <w14:lightRig w14:rig="contrasting" w14:dir="tr"/>
                </w14:scene3d>
                <w14:props3d w14:extrusionH="127000" w14:contourW="12700" w14:z="25400" w14:prstMaterial="metal">
                    <w14:bevelT w14:w="38100" w14:h="25400" w14:prst="angle"/>
                    <w14:bevelB w14:w="12700" w14:h="12700" w14:prst="circle"/>
                    <w14:extrusionClr><w14:srgbClr w14:val="404040"/></w14:extrusionClr>
                    <w14:contourClr><w14:srgbClr w14:val="AABBCC"/></w14:contourClr>
                </w14:props3d>
            </w:rPr><w:t>X</w:t></w:r></w:p></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = crate::tests::build_test_pkg(&doc_xml, &styles, &settings, Some(&theme_xml), None);
        let theme = ThemeCatalog::from_package(&pkg);
        let doc_part = pkg
            .part(&PartId::new("word/document.xml").expect("part id"))
            .expect("doc");
        let rpr = find_descendant(&doc_part.root, "rPr").expect("rPr");
        let fx = parse_w14_text_effects(rpr, &theme).expect("parsed w14 effects");
        assert_parsed_w14_glow_shadow_refl(&fx);
        assert_parsed_w14_outline_fill_3d(&fx);
    }

    fn assert_parsed_w14_glow_shadow_refl(fx: &TextEffectsSpec) {
        let glow = fx.glow.expect("glow");
        assert!((glow.radius_pt - 8.0).abs() < 1e-3);
        assert!((glow.alpha - 0.6).abs() < 1e-3);
        assert_ne!(glow.color, RgbColor::new(0x44, 0x72, 0xC4));

        let sh = fx.shadow.expect("shadow");
        assert!((sh.blur_radius_pt - 4.0).abs() < 1e-3);
        assert!((sh.dist_pt - 3.0).abs() < 1e-3);
        assert!((sh.dir_deg - 45.0).abs() < 1e-3);
        assert_eq!(sh.align, EffectRectAlign::TopLeft);
        assert_eq!(sh.color, RgbColor::new(0x11, 0x22, 0x33));

        let refl = fx.reflection.expect("reflection");
        assert!((refl.start_alpha - 0.8).abs() < 1e-3);
        assert!((refl.sy + 1.0).abs() < 1e-3);
        assert_eq!(refl.align, EffectRectAlign::BottomLeft);
    }

    fn assert_parsed_w14_outline_fill_3d(fx: &TextEffectsSpec) {
        let outline = fx.text_outline.as_ref().expect("textOutline");
        assert!((outline.width_pt - 1.5).abs() < 1e-3);
        assert_eq!(outline.cap, TextOutlineCap::Round);
        assert_eq!(outline.compound, TextOutlineCompound::Double);
        assert_eq!(outline.dash, TextOutlineDash::DashDot);
        assert!(matches!(outline.join, TextOutlineJoin::Miter { limit } if (limit - 8.0).abs() < 1e-3));
        assert!(matches!(outline.fill, TextOutlineFill::LinearGradient { ref stops, .. } if stops.len() == 2));

        assert!(matches!(
            fx.text_fill,
            Some(TextFillEffect::RadialGradient { center_x, center_y, ref stops })
                if (center_x - 0.5).abs() < 1e-3 && (center_y - 0.5).abs() < 1e-3 && stops.len() == 2
        ));

        let sc = fx.scene_3d.expect("scene3d");
        assert_eq!(sc.camera_preset, CameraPreset3d::IsometricTopUp);
        assert_eq!(sc.light_rig, LightRig3d::Contrasting);
        assert_eq!(sc.light_dir, EffectRectAlign::TopRight);

        let p3 = fx.props_3d.expect("props3d");
        assert!((p3.extrusion_h_pt - 10.0).abs() < 1e-3);
        assert!((p3.contour_w_pt - 1.0).abs() < 1e-3);
        assert_eq!(p3.material, MaterialPreset3d::Metal);
        assert_eq!(p3.bevel_top.expect("bevelT").preset, BevelPreset3d::Angle);
        assert_eq!(p3.extrusion_color, Some((RgbColor::new(0x40, 0x40, 0x40), 1.0)));
        assert_eq!(p3.contour_color, Some((RgbColor::new(0xAA, 0xBB, 0xCC), 1.0)));
    }

    #[test]
    fn hostile_w14_values_and_excess_stops_are_bounded() {
        let mut stops_xml = String::new();
        for i in 0..48 {
            stops_xml.push_str(&format!(
                r#"<w14:gs w14:pos="{}"><w14:srgbClr w14:val="FF0000"/></w14:gs>"#,
                i * 2000
            ));
        }
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:body><w:p><w:r><w:rPr>
                <w14:glow w14:rad="99999999999"><w14:srgbClr w14:val="123456"><w14:alpha w14:val="999999"/></w14:srgbClr></w14:glow>
                <w14:textOutline w14:w="999999999">
                    <w14:gradFill><w14:gsLst>{stops_xml}</w14:gsLst><w14:lin w14:ang="5400000"/></w14:gradFill>
                </w14:textOutline>
                <w14:props3d w14:extrusionH="-50000" w14:contourW="999999999"/>
            </w:rPr><w:t>X</w:t></w:r></w:p></w:body></w:document>"#
        );
        let rpr = parse_doc_first_child_named(&doc_xml, "rPr");
        let fx = parse_w14_text_effects(&rpr, &ThemeCatalog::default()).expect("bounded parse");
        let glow = fx.glow.expect("glow");
        assert!((glow.radius_pt - MAX_EFFECT_RADIUS_PT).abs() < 1e-4);
        assert!((glow.alpha - 1.0).abs() < 1e-4);
        let outline = fx.text_outline.expect("outline");
        assert!((outline.width_pt - MAX_EFFECT_OUTLINE_PT).abs() < 1e-4);
        match outline.fill {
            TextOutlineFill::LinearGradient { stops, .. } => assert_eq!(stops.len(), MAX_GRADIENT_STOPS),
            other => panic!("expected linear gradient, got {other:?}"),
        }
        let p3 = fx.props_3d.expect("props3d");
        assert_eq!(p3.extrusion_h_pt, 0.0);
        assert!((p3.contour_w_pt - MAX_EFFECT_CONTOUR_PT).abs() < 1e-4);
    }

    #[test]
    fn parses_all_37_wordart_presets_and_bounded_av_lst() {
        let tokens = [
            ("textNoShape", None),
            ("textPlain", None),
            ("textArchUp", Some(TextWarpPreset::ArchUp)),
            ("textArchDown", Some(TextWarpPreset::ArchDown)),
            ("textArchUpPour", Some(TextWarpPreset::ArchUpPour)),
            ("textArchDownPour", Some(TextWarpPreset::ArchDownPour)),
            ("textCircle", Some(TextWarpPreset::Circle)),
            ("textCirclePour", Some(TextWarpPreset::CirclePour)),
            ("textButton", Some(TextWarpPreset::Button)),
            ("textButtonPour", Some(TextWarpPreset::ButtonPour)),
            ("textCurveUp", Some(TextWarpPreset::CurveUp)),
            ("textCurveDown", Some(TextWarpPreset::CurveDown)),
            ("textCanUp", Some(TextWarpPreset::CanUp)),
            ("textCanDown", Some(TextWarpPreset::CanDown)),
            ("textWave1", Some(TextWarpPreset::Wave1)),
            ("textWave2", Some(TextWarpPreset::Wave2)),
            ("textWave4", Some(TextWarpPreset::Wave4)),
            ("textDoubleWave1", Some(TextWarpPreset::DoubleWave1)),
            ("textInflate", Some(TextWarpPreset::Inflate)),
            ("textDeflate", Some(TextWarpPreset::Deflate)),
            ("textInflateBottom", Some(TextWarpPreset::InflateBottom)),
            ("textDeflateBottom", Some(TextWarpPreset::DeflateBottom)),
            ("textInflateTop", Some(TextWarpPreset::InflateTop)),
            ("textDeflateTop", Some(TextWarpPreset::DeflateTop)),
            ("textChevron", Some(TextWarpPreset::Chevron)),
            ("textChevronInverted", Some(TextWarpPreset::ChevronInverted)),
            ("textTriangle", Some(TextWarpPreset::Triangle)),
            ("textTriangleInverted", Some(TextWarpPreset::TriangleInverted)),
            ("textSlantUp", Some(TextWarpPreset::SlantUp)),
            ("textSlantDown", Some(TextWarpPreset::SlantDown)),
            ("textCascadeUp", Some(TextWarpPreset::CascadeUp)),
            ("textCascadeDown", Some(TextWarpPreset::CascadeDown)),
            ("textFadeRight", Some(TextWarpPreset::FadeRight)),
            ("textFadeLeft", Some(TextWarpPreset::FadeLeft)),
            ("textFadeUp", Some(TextWarpPreset::FadeUp)),
            ("textFadeDown", Some(TextWarpPreset::FadeDown)),
            ("textStop", Some(TextWarpPreset::Stop)),
        ];
        assert_eq!(tokens.len(), 37);
        for (tok, expected) in tokens {
            let xml = format!(
                r#"<w:document xmlns:w="{WML_NS}" xmlns:a="{DRAWINGML_NS}"><w:body>
                    <a:bodyPr>
                        <a:prstTxWarp prst="{tok}">
                            <a:avLst>
                                <a:gd name="adj1" fmla="val 25000"/>
                                <a:gd name="adj2" fmla="val -10000"/>
                            </a:avLst>
                        </a:prstTxWarp>
                    </a:bodyPr>
                </w:body></w:document>"#
            );
            let el = parse_doc_first_child_named(&xml, "bodyPr");
            let parsed = parse_prst_tx_warp(&el);
            assert_eq!(parsed.as_ref().map(|w| w.preset), expected, "preset {tok}");
            if let Some(w) = parsed {
                assert_eq!(w.adj1, Some(25_000.0));
                assert_eq!(w.adj2, Some(-10_000.0));
            }
        }

        let hostile = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:a="{DRAWINGML_NS}"><w:body>
                <a:bodyPr>
                    <a:prstTxWarp prst="textWave1">
                        <a:avLst>
                            <a:gd name="adj1" fmla="val NaN"/>
                            <a:gd name="adj2" fmla="val 999999999999999"/>
                        </a:avLst>
                    </a:prstTxWarp>
                </a:bodyPr>
            </w:body></w:document>"#
        );
        let parsed = parse_prst_tx_warp(&parse_doc_first_child_named(&hostile, "bodyPr"))
            .expect("hostile warp");
        assert_eq!(parsed.adj1, None);
        assert_eq!(parsed.adj2, Some(MAX_WARP_ADJ_MAGNITUDE));
    }

    #[test]
    fn legacy_effects_and_w14_cascade_across_styles_tables_and_cache_token() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}">
                <w:body>
                    <w:p>
                        <w:pPr><w:pStyle w:val="FancyPara"/></w:pPr>
                        <w:r><w:t>Inherited</w:t></w:r>
                        <w:r><w:rPr><w:outline w:val="0"/></w:rPr><w:t>DirectOff</w:t></w:r>
                        <w:r><w:rPr><w:rStyle w:val="GlowChar"/><w:color w:val="AA0000"/></w:rPr><w:t>CharColorClearsFill</w:t></w:r>
                    </w:p>
                    <w:tbl>
                        <w:tblPr><w:tblStyle w:val="FxTable"/><w:tblLook w:val="0020" w:firstRow="1"/></w:tblPr>
                        <w:tr><w:trPr><w:cnfStyle w:firstRow="1"/></w:trPr><w:tc><w:p>
                            <w:r><w:t>HeaderFx</w:t></w:r>
                        </w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles_a = format!(
            r#"<w:styles xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr>
                    <w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/>
                    <w:shadow/>
                </w:rPr></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"/>
                <w:style w:type="paragraph" w:styleId="FancyPara">
                    <w:basedOn w:val="Normal"/>
                    <w:rPr>
                        <w:outline/>
                        <w14:textFill><w14:solidFill><w14:srgbClr w14:val="0055FF"/></w14:solidFill></w14:textFill>
                        <w14:shadow w14:dist="25400" w14:dir="2700000"><w14:srgbClr w14:val="000000"/></w14:shadow>
                    </w:rPr>
                </w:style>
                <w:style w:type="character" w:styleId="GlowChar">
                    <w:rPr>
                        <w:outline/>
                        <w:emboss/>
                        <w14:glow w14:rad="63500"><w14:srgbClr w14:val="FFCC00"/></w14:glow>
                    </w:rPr>
                </w:style>
                <w:style w:type="table" w:styleId="FxTable">
                    <w:tblStylePr w:type="firstRow">
                        <w:rPr>
                            <w:imprint/>
                            <w14:reflection w14:stA="50000" w14:endA="0"/>
                        </w:rPr>
                    </w:tblStylePr>
                </w:style>
            </w:styles>"#
        );
        let styles_b = styles_a.replace("w14:rad=\"63500\"", "w14:rad=\"127000\"");
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

        let pkg_a = crate::tests::build_test_pkg(&doc_xml, &styles_a, &settings, None, None);
        let pkg_b = crate::tests::build_test_pkg(&doc_xml, &styles_b, &settings, None, None);
        let tok_a = StyleCascade::from_package(
            &pkg_a,
            &ThemeCatalog::default(),
            &CompatibilityProfile::from_package(&pkg_a),
        )
        .cache_token();
        let tok_b = StyleCascade::from_package(
            &pkg_b,
            &ThemeCatalog::default(),
            &CompatibilityProfile::from_package(&pkg_b),
        )
        .cache_token();
        assert_ne!(tok_a, tok_b, "w14 effect change must invalidate StyleCascade cache_token");

        let measurer = crate::tests::bundled_measurer();
        let layout_a = layout_document_full(&pkg_a, &measurer, None, &LayoutOptions::default())
            .expect("layout a");
        let layout_b = layout_document_full(&pkg_b, &measurer, None, &LayoutOptions::default())
            .expect("layout b");
        assert_ne!(
            layout_a.pages[0].content_hash(),
            layout_b.pages[0].content_hash(),
            "w14 effect change must update PageLayout content_hash"
        );

        let paras = crate::tests::collect_paragraphs(&layout_a, 0);
        let p0_runs: Vec<_> = paras[0].lines.iter().flat_map(|l| l.runs.iter()).collect();
        assert_eq!(p0_runs.len(), 3, "expected 3 distinct effect runs");
        assert_cascaded_para_runs(&p0_runs);

        let tbl_run = first_table_run(&layout_a.pages[0]).expect("table HeaderFx run");
        assert_eq!(tbl_run.utf16_len, "HeaderFx".encode_utf16().count() as u32);
        assert!(tbl_run.legacy_effects.is_imprint());
        assert!(tbl_run.text_effects().is_some_and(|f| f.reflection.is_some()));
    }

    fn assert_cascaded_para_runs(p0_runs: &[&crate::PositionedRun]) {
        let r0 = p0_runs[0];
        assert_eq!(r0.utf16_len, "Inherited".encode_utf16().count() as u32);
        assert!(r0.legacy_effects.is_shadow(), "inherited docDefaults shadow");
        assert!(r0.legacy_effects.is_outline(), "inherited FancyPara outline");
        assert!(r0.text_effects().is_some_and(|f| f.shadow.is_some() && f.text_fill.is_some()));

        let r1 = p0_runs[1];
        assert_eq!(r1.utf16_len, "DirectOff".encode_utf16().count() as u32);
        assert!(!r1.legacy_effects.is_outline(), "direct w:outline w:val=0 clears inherited outline");
        assert!(r1.legacy_effects.is_shadow());

        let r2 = p0_runs[2];
        assert_eq!(r2.utf16_len, "CharColorClearsFill".encode_utf16().count() as u32);
        assert!(!r2.legacy_effects.is_outline(), "rStyle w:outline XOR-toggles FancyPara outline OFF");
        assert!(r2.legacy_effects.is_emboss());
        let fx2 = r2.text_effects().expect("fx2");
        assert!(fx2.glow.is_some(), "char style glow retained");
        assert!(fx2.shadow.is_some(), "para shadow retained across slots");
        assert!(fx2.text_fill.is_none(), "direct w:color clears inherited w14:textFill");
    }

    fn first_table_run(page: &crate::PageLayout) -> Option<&crate::PositionedRun> {
        page.columns
            .iter()
            .flat_map(|col| col.blocks.iter())
            .filter_map(|blk| match blk {
                BlockBox::Table(tbl) => Some(tbl),
                _ => None,
            })
            .flat_map(|tbl| tbl.rows.iter())
            .flat_map(|row| row.cells.iter())
            .flat_map(|cell| cell.blocks.iter())
            .filter_map(|b| match b {
                BlockBox::Paragraph(p) => Some(p),
                _ => None,
            })
            .flat_map(|p| p.lines.iter())
            .flat_map(|l| l.runs.iter())
            .next()
    }

    #[test]
    fn wordart_prst_tx_warp_flows_to_drawing_box_and_content_hash() {
        let make_doc = |prst: &str| {
            format!(
                r#"<w:document xmlns:w="{WML_NS}"
                    xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
                    xmlns:a="{DRAWINGML_NS}"
                    xmlns:wps="{WPS_NS}">
                    <w:body>
                        <w:p><w:r><w:drawing><wp:inline>
                            <wp:extent cx="2743200" cy="914400"/>
                            <a:graphic><a:graphicData uri="{WPS_NS}">
                                <wps:wsp>
                                    <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                    <wps:txbx><w:txbxContent><w:p><w:r><w:t>WordArt</w:t></w:r></w:p></w:txbxContent></wps:txbx>
                                    <wps:bodyPr>
                                        <a:prstTxWarp prst="{prst}"><a:avLst><a:gd name="adj1" fmla="val 18000"/></a:avLst></a:prstTxWarp>
                                    </wps:bodyPr>
                                </wps:wsp>
                            </a:graphicData></a:graphic>
                        </wp:inline></w:drawing></w:r></w:p>
                        <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                    </w:body>
                </w:document>"#
            )
        };
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"/></w:styles>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg1 = crate::tests::build_test_pkg(&make_doc("textArchUp"), &styles, &settings, None, None);
        let pkg2 = crate::tests::build_test_pkg(&make_doc("textWave1"), &styles, &settings, None, None);
        let measurer = crate::tests::bundled_measurer();
        let l1 = layout_document_full(&pkg1, &measurer, None, &LayoutOptions::default()).expect("l1");
        let l2 = layout_document_full(&pkg2, &measurer, None, &LayoutOptions::default()).expect("l2");
        assert_ne!(l1.pages[0].content_hash(), l2.pages[0].content_hash());
        let paras1 = crate::tests::collect_paragraphs(&l1, 0);
        let db1 = paras1[0]
            .lines
            .iter()
            .flat_map(|l| l.spacers.iter())
            .find_map(|sp| match &sp.kind {
                InlineSpacerKind::InlineDrawing(Some(d)) => Some(d),
                _ => None,
            })
            .expect("inline wordart drawing");
        let warp = db1.text_warp.as_ref().expect("text_warp attached");
        assert_eq!(warp.preset, TextWarpPreset::ArchUp);
        assert_eq!(warp.adj1, Some(18_000.0));
    }

    #[test]
    fn dml_txbody_forwards_italic_latin_typeface_and_ln_dash_cap() {
        let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{wp_ns}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
                <w:body>
                    <w:p><w:r><w:drawing><wp:inline>
                        <wp:extent cx="2743200" cy="914400"/>
                        <a:graphic><a:graphicData uri="{DRAWINGML_NS}">
                            <a:sp>
                                <a:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></a:spPr>
                                <a:txBody>
                                    <a:bodyPr><a:prstTxWarp prst="textCurveUp"><a:avLst/></a:prstTxWarp></a:bodyPr>
                                    <a:p>
                                        <a:r>
                                            <a:rPr sz="2400"><a:latin typeface="Calibri"/></a:rPr>
                                            <a:t>Plain </a:t>
                                        </a:r>
                                        <a:r>
                                            <a:rPr sz="2400" b="1" i="1">
                                                <a:latin typeface="Liberation Serif"/>
                                                <a:solidFill><a:srgbClr val="1155AA"/></a:solidFill>
                                                <a:ln w="19050" cap="rnd">
                                                    <a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>
                                                    <a:prstDash val="dash"/>
                                                </a:ln>
                                            </a:rPr>
                                            <a:t>DmlStyled</a:t>
                                        </a:r>
                                    </a:p>
                                </a:txBody>
                            </a:sp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"/></w:styles>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = crate::tests::build_test_pkg(&doc_xml, &styles, &settings, None, None);
        let measurer = crate::tests::bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let paras = crate::tests::collect_paragraphs(&layout, 0);
        let db = paras[0]
            .lines
            .iter()
            .flat_map(|l| l.spacers.iter())
            .find_map(|sp| match &sp.kind {
                InlineSpacerKind::InlineDrawing(Some(d)) => Some(d),
                _ => None,
            })
            .expect("dml drawing");
        assert_eq!(db.text_warp.as_ref().map(|w| w.preset), Some(TextWarpPreset::CurveUp));
        let BlockBox::Paragraph(p) = &db.textbox_blocks[0] else {
            panic!("expected textbox paragraph");
        };
        let plain_run = &p.lines[0].runs[0];
        let styled_run = &p.lines[0].runs[1];
        assert!(
            styled_run.font_key != plain_run.font_key
                || (styled_run.synthesis.faux_italic && styled_run.synthesis.faux_bold),
            "expected a:latin typeface / bold / italic to change shaped font_key or synthesis"
        );
        let outline = styled_run
            .text_effects()
            .and_then(|fx| fx.text_outline.as_ref())
            .expect("a:ln text_outline");
        assert_eq!(outline.cap, TextOutlineCap::Round);
        assert_eq!(outline.dash, TextOutlineDash::Dash);
        assert!((outline.width_pt - 1.5).abs() < 1e-3);
    }
}
