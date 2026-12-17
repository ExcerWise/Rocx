use super::{Deserialize, EngineError, Serialize, validate_effect_offset};

/// Image color adjustment mode (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ImageColorMode {
    /// Unmodified original image colors (default).
    #[default]
    Normal = 0,
    /// Desaturated grayscale luminance rendering.
    Grayscale = 1,
    /// High-contrast bilevel black-and-white threshold rendering.
    BlackWhite = 2,
    /// Lightened, reduced-contrast washout watermark rendering.
    Washout = 3,
    /// Warm sepia tone rendering.
    Sepia = 4,
    /// Inverted RGB channel rendering.
    Invert = 5,
}

impl ImageColorMode {
    /// Returns the canonical identifier string for this color mode.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Grayscale => "grayscale",
            Self::BlackWhite => "blackWhite",
            Self::Washout => "washout",
            Self::Sepia => "sepia",
            Self::Invert => "invert",
        }
    }

    /// Parses a color mode identifier string (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "normal" => Some(Self::Normal),
            "grayscale" => Some(Self::Grayscale),
            "blackwhite" | "black_white" | "black-white" => Some(Self::BlackWhite),
            "washout" => Some(Self::Washout),
            "sepia" => Some(Self::Sepia),
            "invert" => Some(Self::Invert),
            _ => None,
        }
    }
}

/// Word 2010+ `<a14:imgEffect>` artistic filter kind (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ArtisticImageEffect {
    /// No artistic filter applied (default).
    #[default]
    None = 0,
    /// `<a14:artisticBlur>` soft focus blur.
    Blur = 1,
    /// `<a14:artisticGrayscale>` artistic grayscale.
    Grayscale = 2,
    /// `<a14:artisticInvert>` color inversion.
    Invert = 3,
    /// `<a14:artisticLightScreen>` halftone light-screen grid.
    LightScreen = 4,
    /// `<a14:artisticMarker>` quantized marker posterization.
    Marker = 5,
    /// `<a14:artisticMosaicBubbles>` mosaic cell quantization.
    MosaicBubbles = 6,
    /// `<a14:artisticPencilGrayscale>` grayscale edge-enhanced pencil sketch.
    PencilGrayscale = 7,
    /// `<a14:artisticPencilSketch>` color-tinted edge-enhanced pencil sketch.
    PencilSketch = 8,
    /// `<a14:artisticGlowEdges>` neon edge highlight.
    GlowEdges = 9,
    /// `<a14:artisticSharpenSoften>` directional sharpen or soften filter.
    SharpenSoften = 10,
    /// `<a14:artisticBrightnessContrast>` brightness/contrast adjustment.
    BrightnessContrast = 11,
    /// `<a14:artisticColorTemperature>` white-balance Kelvin shift.
    ColorTemperature = 12,
    /// `<a14:artisticSaturation>` saturation multiplier.
    Saturation = 13,
}

impl ArtisticImageEffect {
    /// Parses an `<a14:imgEffect>` child local element name.
    #[must_use]
    pub fn from_a14_local_name(name: &str) -> Option<Self> {
        match name.trim() {
            "artisticBlur" => Some(Self::Blur),
            "artisticGrayscale" => Some(Self::Grayscale),
            "artisticInvert" => Some(Self::Invert),
            "artisticLightScreen" => Some(Self::LightScreen),
            "artisticMarker" => Some(Self::Marker),
            "artisticMosaicBubbles" => Some(Self::MosaicBubbles),
            "artisticPencilGrayscale" => Some(Self::PencilGrayscale),
            "artisticPencilSketch" => Some(Self::PencilSketch),
            "artisticGlowEdges" => Some(Self::GlowEdges),
            "artisticSharpenSoften" => Some(Self::SharpenSoften),
            "artisticBrightnessContrast" => Some(Self::BrightnessContrast),
            "artisticColorTemperature" => Some(Self::ColorTemperature),
            "artisticSaturation" => Some(Self::Saturation),
            _ => None,
        }
    }
}

/// Non-destructive raster image tone, channel, color-mode, and artistic effect specification.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageEffectsSpec {
    /// Color adjustment preset mode.
    pub color_mode: ImageColorMode,
    /// Brightness adjustment offset (`-100..=100`, default `0`).
    pub brightness: i16,
    /// Contrast adjustment offset (`-100..=100`, default `0`).
    pub contrast: i16,
    /// Saturation adjustment offset (`-100..=100`, default `0`).
    pub saturation: i16,
    /// Finite gamma curve exponent (`0.10..=10.0`, default `1.0`).
    pub gamma: f32,
    /// Red channel offset (`-100..=100`, default `0`).
    pub red_offset: i16,
    /// Green channel offset (`-100..=100`, default `0`).
    pub green_offset: i16,
    /// Blue channel offset (`-100..=100`, default `0`).
    pub blue_offset: i16,
    /// Luminance cutoff (`0..=255`, default `128`) used in [`ImageColorMode::BlackWhite`].
    pub bilevel_threshold: u8,
    /// Optional `<a:duotone>` dark/light RGBA8 endpoint pair mapping luminance `0..=255`.
    pub duotone: Option<[[u8; 4]; 2]>,
    /// Optional `<a:clrChange>` source RGBA8 key color (`clrFrom`).
    pub color_change_from: Option<[u8; 4]>,
    /// Optional `<a:clrChange>` replacement RGBA8 color (`clrTo`).
    pub color_change_to: Option<[u8; 4]>,
    /// Optional `<a:clrRepl>` solid replacement RGBA8 color preserving alpha.
    pub color_replace: Option<[u8; 4]>,
    /// DrawingML `<a:hsl>` hue rotation in degrees (`-360..=360`, default `0`).
    pub hue_shift_deg: i16,
    /// DrawingML `<a:hsl>` luminance shift (`-100..=100`, default `0`).
    pub lum_shift: i16,
    /// DrawingML `<a:tint>` hue angle in degrees (`0..=360`, default `0`).
    pub tint_hue_deg: i16,
    /// DrawingML `<a:tint>` intensity (`-100..=100`, default `0`).
    pub tint_amount: i16,
    /// DrawingML `<a:blur>` radius in pixels (`0.0..=64.0`, default `0.0`).
    pub blur_radius_px: f32,
    /// Optional Word 2010+ `<a14:imgEffect>` artistic filter.
    pub artistic_effect: ArtisticImageEffect,
    /// Primary integer parameter for [`Self::artistic_effect`].
    pub artistic_param: i16,
    /// Secondary integer parameter for [`Self::artistic_effect`].
    pub artistic_param2: i16,
}

impl ImageEffectsSpec {
    /// Minimum allowed tone or RGB channel offset.
    pub const MIN_OFFSET: i16 = -100;
    /// Maximum allowed tone or RGB channel offset.
    pub const MAX_OFFSET: i16 = 100;
    /// Minimum allowed gamma exponent.
    pub const MIN_GAMMA: f32 = 0.10;
    /// Maximum allowed gamma exponent.
    pub const MAX_GAMMA: f32 = 10.0;
    /// Default neutral gamma exponent.
    pub const DEFAULT_GAMMA: f32 = 1.0;
    /// Default midpoint threshold for [`ImageColorMode::BlackWhite`].
    pub const DEFAULT_BILEVEL_THRESHOLD: u8 = 128;
    /// Maximum allowed DrawingML blur radius in pixels.
    pub const MAX_BLUR_RADIUS_PX: f32 = 64.0;

    /// Returns `true` when this specification represents a no-op visual adjustment.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.color_mode == ImageColorMode::Normal
            && self.brightness == 0
            && self.contrast == 0
            && self.saturation == 0
            && (self.gamma - Self::DEFAULT_GAMMA).abs() < 1e-6
            && self.red_offset == 0
            && self.green_offset == 0
            && self.blue_offset == 0
            && self.duotone.is_none()
            && (self.color_change_from.is_none() || self.color_change_to.is_none())
            && self.color_replace.is_none()
            && self.hue_shift_deg == 0
            && self.lum_shift == 0
            && self.tint_amount == 0
            && self.blur_radius_px.abs() < 1e-6
            && self.artistic_effect == ArtisticImageEffect::None
    }

    /// Validates all tone/channel offsets (`-100..=100`), finite `gamma` (`0.10..=10.0`), and DrawingML effect bounds.
    pub fn validate(&self) -> Result<(), EngineError> {
        for (name, value) in [
            ("brightness", self.brightness),
            ("contrast", self.contrast),
            ("saturation", self.saturation),
            ("red_offset", self.red_offset),
            ("green_offset", self.green_offset),
            ("blue_offset", self.blue_offset),
            ("lum_shift", self.lum_shift),
            ("tint_amount", self.tint_amount),
        ] {
            validate_effect_offset(name, value)?;
        }
        if !self.gamma.is_finite() || !(Self::MIN_GAMMA..=Self::MAX_GAMMA).contains(&self.gamma) {
            return Err(EngineError::InvalidDimension(format!(
                "image effect `gamma` {} must be finite in {}..={}",
                self.gamma,
                Self::MIN_GAMMA,
                Self::MAX_GAMMA
            )));
        }
        if !(-360..=360).contains(&self.hue_shift_deg) {
            return Err(EngineError::InvalidDimension(format!(
                "image effect `hue_shift_deg` {} must be in -360..=360",
                self.hue_shift_deg
            )));
        }
        if !(0..=360).contains(&self.tint_hue_deg) {
            return Err(EngineError::InvalidDimension(format!(
                "image effect `tint_hue_deg` {} must be in 0..=360",
                self.tint_hue_deg
            )));
        }
        if !self.blur_radius_px.is_finite()
            || !(0.0..=Self::MAX_BLUR_RADIUS_PX).contains(&self.blur_radius_px)
        {
            return Err(EngineError::InvalidDimension(format!(
                "image effect `blur_radius_px` {} must be finite in 0.0..={}",
                self.blur_radius_px,
                Self::MAX_BLUR_RADIUS_PX
            )));
        }
        if self.color_change_from.is_some() != self.color_change_to.is_some() {
            return Err(EngineError::InvalidDimension(
                "image effect `color_change_from` and `color_change_to` must both be set or both None"
                    .to_owned(),
            ));
        }
        if !(-1000..=12_000).contains(&self.artistic_param)
            || !(-1000..=1000).contains(&self.artistic_param2)
        {
            return Err(EngineError::InvalidDimension(format!(
                "image effect artistic parameters ({}, {}) out of bounds",
                self.artistic_param, self.artistic_param2
            )));
        }
        Ok(())
    }
}

impl Default for ImageEffectsSpec {
    fn default() -> Self {
        Self {
            color_mode: ImageColorMode::Normal,
            brightness: 0,
            contrast: 0,
            saturation: 0,
            gamma: Self::DEFAULT_GAMMA,
            red_offset: 0,
            green_offset: 0,
            blue_offset: 0,
            bilevel_threshold: Self::DEFAULT_BILEVEL_THRESHOLD,
            duotone: None,
            color_change_from: None,
            color_change_to: None,
            color_replace: None,
            hue_shift_deg: 0,
            lum_shift: 0,
            tint_hue_deg: 0,
            tint_amount: 0,
            blur_radius_px: 0.0,
            artistic_effect: ArtisticImageEffect::None,
            artistic_param: 0,
            artistic_param2: 0,
        }
    }
}

/// Target resolution preset for image compression (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ImageCompressionPreset {
    /// Print quality (`220` PPI, default).
    #[default]
    Print220 = 0,
    /// Web / screen quality (`150` PPI).
    Web150 = 1,
    /// Compact email quality (`96` PPI).
    Email96 = 2,
    /// Custom target resolution.
    Custom = 3,
}

impl ImageCompressionPreset {
    /// Returns the preset target resolution in pixels per inch, or `None` for [`Self::Custom`].
    #[must_use]
    pub const fn target_ppi(self) -> Option<u16> {
        match self {
            Self::Print220 => Some(220),
            Self::Web150 => Some(150),
            Self::Email96 => Some(96),
            Self::Custom => None,
        }
    }
}

/// Output image encoding format chosen during compression (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ImageCompressionFormat {
    /// Preserve compatible format or choose JPEG/PNG automatically based on transparency (default).
    #[default]
    Auto = 0,
    /// Re-encode as JPEG.
    Jpeg = 1,
    /// Re-encode as PNG.
    Png = 2,
    /// Re-encode as JPEG XL.
    Jxl = 3,
}
