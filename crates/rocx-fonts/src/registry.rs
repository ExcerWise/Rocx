use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use fontique::{Collection, CollectionOptions, SourceCache, SourceCacheOptions};
use rocx_contracts::FontVariationCoord;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use skrifa::attribute::Style as SkrifaStyle;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::string::StringId;
use skrifa::{FontRef, GlyphId, MetadataProvider};

use crate::FontError;
use crate::limits::{
    MAX_CUSTOM_METRIC_TWINS, MAX_EMBEDDED_FONT_BYTES, MAX_FALLBACK_CHAIN, MAX_REGISTERED_FACES,
};
use crate::math_metrics::CachedMathConstants;
use crate::metrics::{WordLineMetricsOverride, metric_twin_family, word_line_metrics_override};
use crate::odttf::deobfuscate_odttf;

const MAX_OUTLINE_SIZE_PT: f32 = 10_000.0;

/// Controls whether font discovery uses only bundled assets or also inspects host system fonts.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DiscoveryMode {
    BundledOnly,
    BundledAndSystem,
}

/// Deterministic 64-bit face identifier derived from SHA-256 of `(ttf_bytes_sha256, face_index)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FontKey(pub u64);

impl FontKey {
    /// Computes the canonical deterministic [`FontKey`] from raw SFNT bytes and `face_index`.
    #[must_use]
    pub fn from_font_bytes(bytes: &[u8], face_index: u32) -> Self {
        let bytes_digest = Sha256::digest(bytes);
        let mut hasher = Sha256::new();
        hasher.update(bytes_digest);
        hasher.update(face_index.to_le_bytes());
        let combined = hasher.finalize();
        let mut prefix = [0u8; 8];
        prefix.copy_from_slice(&combined[..8]);
        Self(u64::from_le_bytes(prefix))
    }
}

/// OpenType CSS-style numeric font weight (`100..=1000`, `400` = normal, `700` = bold).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FontWeight(pub u16);

impl FontWeight {
    /// Standard regular font weight (`400`).
    pub const NORMAL: Self = Self(400);
    /// Standard bold font weight (`700`).
    pub const BOLD: Self = Self(700);
}

impl Default for FontWeight {
    fn default() -> Self {
        Self::NORMAL
    }
}

/// Font posture classification.
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
pub enum FontStyle {
    #[default]
    Normal,
    Italic,
    Oblique,
}

/// Query passed to [`FontRegistry::resolve`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FontResolveQuery<'a> {
    pub family: &'a str,
    pub weight: FontWeight,
    pub italic: bool,
    pub fallback_chain: &'a [&'a str],
}

/// Resolved concrete face and synthesis metadata returned by [`FontRegistry::resolve`].
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedFace {
    pub key: FontKey,
    pub family: Arc<str>,
    pub faux_bold: bool,
    pub faux_italic: bool,
    pub metric_scale_to_requested: Option<WordLineMetricsOverride>,
}

const OPENTYPE_FEATURE_CATALOG: &[([u8; 4], &str)] = &[
    (*b"liga", "Standard Ligatures"),
    (*b"clig", "Contextual Ligatures"),
    (*b"dlig", "Discretionary Ligatures"),
    (*b"hlig", "Historical Ligatures"),
    (*b"calt", "Contextual Alternates"),
    (*b"smcp", "Small Capitals"),
    (*b"c2sc", "Capitals to Small Capitals"),
    (*b"lnum", "Lining Figures"),
    (*b"onum", "Oldstyle Figures"),
    (*b"pnum", "Proportional Figures"),
    (*b"tnum", "Tabular Figures"),
    (*b"frac", "Fractions"),
    (*b"zero", "Slashed Zero"),
    (*b"swsh", "Swash"),
    (*b"kern", "Kerning"),
    (*b"ss01", "Stylistic Set 1"),
    (*b"ss02", "Stylistic Set 2"),
    (*b"ss03", "Stylistic Set 3"),
    (*b"ss04", "Stylistic Set 4"),
    (*b"ss05", "Stylistic Set 5"),
    (*b"ss06", "Stylistic Set 6"),
    (*b"ss07", "Stylistic Set 7"),
    (*b"ss08", "Stylistic Set 8"),
    (*b"ss09", "Stylistic Set 9"),
    (*b"ss10", "Stylistic Set 10"),
    (*b"ss11", "Stylistic Set 11"),
    (*b"ss12", "Stylistic Set 12"),
    (*b"ss13", "Stylistic Set 13"),
    (*b"ss14", "Stylistic Set 14"),
    (*b"ss15", "Stylistic Set 15"),
    (*b"ss16", "Stylistic Set 16"),
    (*b"ss17", "Stylistic Set 17"),
    (*b"ss18", "Stylistic Set 18"),
    (*b"ss19", "Stylistic Set 19"),
    (*b"ss20", "Stylistic Set 20"),
];

mod single_family;

mod background_system_registration;
use self::background_system_registration::{
    collect_named_instances, collect_opentype_features, collect_variation_axes,
    extract_sfnt_metadata, generic_bundled_alias, normalize_family, opentype_feature_name,
    run_background_system_registration, select_best_face,
};

/// Supported user-facing OpenType GSUB/GPOS feature tag and display label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct OpenTypeFeatureInfo {
    /// 4-byte OpenType feature tag (for example `*b"liga"`).
    pub tag: [u8; 4],
    /// Human-readable display label for UI presentation.
    pub name: &'static str,
}

impl<'de> Deserialize<'de> for OpenTypeFeatureInfo {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct RawFeatureInfo {
            tag: [u8; 4],
            #[serde(default)]
            name: String,
        }
        let raw = RawFeatureInfo::deserialize(deserializer)?;
        let static_name = opentype_feature_name(&raw.tag).unwrap_or_else(|| {
            OPENTYPE_FEATURE_CATALOG
                .iter()
                .find(|(_, label)| *label == raw.name)
                .map_or("OpenType Feature", |(_, label)| *label)
        });
        Ok(Self {
            tag: raw.tag,
            name: static_name,
        })
    }
}

/// Variable-font design axis metadata from SFNT `fvar` and `name` tables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VariableAxisInfo {
    /// 4-byte OpenType axis tag (for example `*b"wght"`).
    pub tag: [u8; 4],
    /// Localized English (or fallback) axis display name.
    pub name: String,
    /// Minimum design-space axis coordinate.
    pub min_value: f32,
    /// Default design-space axis coordinate.
    pub default_value: f32,
    /// Maximum design-space axis coordinate.
    pub max_value: f32,
}

/// Predefined variable-font named instance from SFNT `fvar` and `name` tables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NamedFontInstance {
    /// Localized instance subfamily name (for example `"Bold"`).
    pub name: String,
    /// Axis coordinates defining this named instance.
    pub coords: Vec<FontVariationCoord>,
}

/// OpenType typographic features and variable-font axes/instances exposed by a font family.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FontCapabilities {
    /// Resolved font family name.
    pub family: String,
    /// Supported user-facing OpenType GSUB/GPOS features.
    pub open_type_features: Vec<OpenTypeFeatureInfo>,
    /// Variable-font `fvar` axes (empty for static fonts).
    pub variation_axes: Vec<VariableAxisInfo>,
    /// Variable-font named instances (empty for static fonts).
    pub named_instances: Vec<NamedFontInstance>,
}

/// Raw SFNT bytes of a registered face, shared without copying.
///
/// Cloning is `O(1)`: a static pointer copy for bundled faces or an `Arc` reference-count bump
/// for embedded and system faces.
#[derive(Clone)]
pub enum FontData {
    /// Bytes compiled into the binary (bundled Word metric twins).
    Static(&'static [u8]),
    /// Reference-counted bytes owned by the registry (embedded, registered, or system faces).
    Owned(Arc<[u8]>),
}

impl FontData {
    /// Returns a borrowed slice view of the underlying SFNT font bytes.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        match self {
            Self::Static(bytes) => bytes,
            Self::Owned(bytes) => bytes.as_ref(),
        }
    }

    /// Converts the font bytes into a shared, type-erased byte owner without copying the data.
    ///
    /// The result plugs into consumers that accept `Arc<dyn AsRef<[u8]> + Send + Sync>` (for
    /// example PDF font embedding) while `rocx-fonts` stays free of those dependencies.
    #[must_use]
    pub fn into_shared_bytes(self) -> Arc<dyn AsRef<[u8]> + Send + Sync> {
        match self {
            Self::Static(slice) => Arc::new(slice),
            Self::Owned(arc) => Arc::new(arc),
        }
    }
}

impl AsRef<[u8]> for FontData {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl std::fmt::Debug for FontData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FontData({} bytes)", self.as_slice().len())
    }
}

/// Immutable SFNT metrics/capabilities cached once per registered font face.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CachedFaceMeta {
    pub(crate) upem: u16,
    pub(crate) is_symbol_charmap: bool,
    pub(crate) supports_smcp: bool,
    pub(crate) hhea_metrics: Option<(f64, f64, f64)>,
    pub(crate) win_metrics: Option<(f64, f64, bool)>,
}

#[derive(Clone)]
struct FontDataEntry {
    bytes: FontData,
    face_index: u32,
    harfrust: Arc<OnceLock<Option<Arc<harfrust::Font>>>>,
    face_meta: Arc<OnceLock<Option<CachedFaceMeta>>>,
}

impl std::fmt::Debug for FontDataEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontDataEntry")
            .field("bytes", &self.bytes)
            .field("face_index", &self.face_index)
            .field("face_meta", &self.face_meta)
            .finish_non_exhaustive()
    }
}

impl FontDataEntry {
    fn new(bytes: FontData, face_index: u32) -> Self {
        Self {
            bytes,
            face_index,
            harfrust: Arc::new(OnceLock::new()),
            face_meta: Arc::new(OnceLock::new()),
        }
    }
}

#[derive(Debug, Clone)]
struct FaceRegistration {
    key: FontKey,
    family: Arc<str>,
    weight: FontWeight,
    style: FontStyle,
    bundled: bool,
}

#[derive(Debug, Default)]
struct SystemFontCache {
    faces: BTreeMap<FontKey, FontDataEntry>,
    resolved: BTreeMap<(String, FontWeight, bool), Option<ResolvedFace>>,
}

struct SystemDiscoveryState {
    collection: Collection,
    source_cache: SourceCache,
}

impl std::fmt::Debug for SystemDiscoveryState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemDiscoveryState")
            .finish_non_exhaustive()
    }
}

impl SystemDiscoveryState {
    fn new() -> Self {
        Self {
            collection: Collection::new(CollectionOptions {
                shared: false,
                system_fonts: true,
            }),
            source_cache: SourceCache::new(SourceCacheOptions { shared: false }),
        }
    }
}

/// Thread-safe, deterministic font registry supporting bundled metric twins, embedded fonts, and
/// optional host system discovery via `fontique`.
pub struct FontRegistry {
    mode: DiscoveryMode,
    font_data: BTreeMap<FontKey, FontDataEntry>,
    by_family: BTreeMap<String, Vec<FaceRegistration>>,
    custom_metric_twins: BTreeMap<String, (String, Option<WordLineMetricsOverride>)>,
    registration_count: usize,
    system_cache: Option<Arc<RwLock<SystemFontCache>>>,
    system_discovery: Option<Arc<Mutex<SystemDiscoveryState>>>,
    pub(crate) math_cache: Arc<RwLock<BTreeMap<FontKey, Option<Arc<CachedMathConstants>>>>>,
    bg_registration_started: Arc<AtomicBool>,
    bg_registration_complete: Arc<AtomicBool>,
}

impl std::fmt::Debug for FontRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontRegistry")
            .field("mode", &self.mode)
            .field("registration_count", &self.registration_count)
            .field(
                "bg_registration_complete",
                &self.bg_registration_complete.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}

struct BundledAsset {
    family: &'static str,
    weight: FontWeight,
    style: FontStyle,
    bytes: &'static [u8],
}

const BUNDLED_ASSETS: &[BundledAsset] = &[
    BundledAsset {
        family: "Caladea",
        weight: FontWeight(400),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/Caladea-Regular.ttf"),
    },
    BundledAsset {
        family: "Caladea",
        weight: FontWeight(700),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/Caladea-Bold.ttf"),
    },
    BundledAsset {
        family: "Caladea",
        weight: FontWeight(400),
        style: FontStyle::Italic,
        bytes: include_bytes!("../assets/Caladea-Italic.ttf"),
    },
    BundledAsset {
        family: "Caladea",
        weight: FontWeight(700),
        style: FontStyle::Italic,
        bytes: include_bytes!("../assets/Caladea-BoldItalic.ttf"),
    },
    BundledAsset {
        family: "Carlito",
        weight: FontWeight(400),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/Carlito-Regular.ttf"),
    },
    BundledAsset {
        family: "Carlito",
        weight: FontWeight(700),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/Carlito-Bold.ttf"),
    },
    BundledAsset {
        family: "Carlito",
        weight: FontWeight(400),
        style: FontStyle::Italic,
        bytes: include_bytes!("../assets/Carlito-Italic.ttf"),
    },
    BundledAsset {
        family: "Carlito",
        weight: FontWeight(700),
        style: FontStyle::Italic,
        bytes: include_bytes!("../assets/Carlito-BoldItalic.ttf"),
    },
    BundledAsset {
        family: "Liberation Mono",
        weight: FontWeight(400),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/LiberationMono-Regular.ttf"),
    },
    BundledAsset {
        family: "Liberation Mono",
        weight: FontWeight(700),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/LiberationMono-Bold.ttf"),
    },
    BundledAsset {
        family: "Liberation Mono",
        weight: FontWeight(400),
        style: FontStyle::Italic,
        bytes: include_bytes!("../assets/LiberationMono-Italic.ttf"),
    },
    BundledAsset {
        family: "Liberation Mono",
        weight: FontWeight(700),
        style: FontStyle::Italic,
        bytes: include_bytes!("../assets/LiberationMono-BoldItalic.ttf"),
    },
    BundledAsset {
        family: "Liberation Sans",
        weight: FontWeight(400),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/LiberationSans-Regular.ttf"),
    },
    BundledAsset {
        family: "Liberation Sans",
        weight: FontWeight(700),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/LiberationSans-Bold.ttf"),
    },
    BundledAsset {
        family: "Liberation Sans",
        weight: FontWeight(400),
        style: FontStyle::Italic,
        bytes: include_bytes!("../assets/LiberationSans-Italic.ttf"),
    },
    BundledAsset {
        family: "Liberation Sans",
        weight: FontWeight(700),
        style: FontStyle::Italic,
        bytes: include_bytes!("../assets/LiberationSans-BoldItalic.ttf"),
    },
    BundledAsset {
        family: "Liberation Serif",
        weight: FontWeight(400),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/LiberationSerif-Regular.ttf"),
    },
    BundledAsset {
        family: "Liberation Serif",
        weight: FontWeight(700),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/LiberationSerif-Bold.ttf"),
    },
    BundledAsset {
        family: "Liberation Serif",
        weight: FontWeight(400),
        style: FontStyle::Italic,
        bytes: include_bytes!("../assets/LiberationSerif-Italic.ttf"),
    },
    BundledAsset {
        family: "Liberation Serif",
        weight: FontWeight(700),
        style: FontStyle::Italic,
        bytes: include_bytes!("../assets/LiberationSerif-BoldItalic.ttf"),
    },
    BundledAsset {
        family: "Selawik",
        weight: FontWeight(400),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/Selawik-Regular.ttf"),
    },
    BundledAsset {
        family: "Selawik",
        weight: FontWeight(700),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/Selawik-Bold.ttf"),
    },
    BundledAsset {
        family: "TeX Gyre Adventor",
        weight: FontWeight(400),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/TeXGyreAdventor-Regular.otf"),
    },
    BundledAsset {
        family: "TeX Gyre Adventor",
        weight: FontWeight(700),
        style: FontStyle::Normal,
        bytes: include_bytes!("../assets/TeXGyreAdventor-Bold.otf"),
    },
    BundledAsset {
        family: "TeX Gyre Adventor",
        weight: FontWeight(400),
        style: FontStyle::Italic,
        bytes: include_bytes!("../assets/TeXGyreAdventor-Italic.otf"),
    },
    BundledAsset {
        family: "TeX Gyre Adventor",
        weight: FontWeight(700),
        style: FontStyle::Italic,
        bytes: include_bytes!("../assets/TeXGyreAdventor-BoldItalic.otf"),
    },
];

#[derive(Default)]
struct KurboPen {
    path: kurbo::BezPath,
}

impl OutlinePen for KurboPen {
    fn move_to(&mut self, x: f32, y: f32) {
        // Font outline coordinates are Y-up; page display-list coordinates are Y-down.
        self.path.move_to((f64::from(x), -f64::from(y)));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to((f64::from(x), -f64::from(y)));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.path.quad_to(
            (f64::from(cx0), -f64::from(cy0)),
            (f64::from(x), -f64::from(y)),
        );
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.path.curve_to(
            (f64::from(cx0), -f64::from(cy0)),
            (f64::from(cx1), -f64::from(cy1)),
            (f64::from(x), -f64::from(y)),
        );
    }

    fn close(&mut self) {
        self.path.close_path();
    }
}

#[cfg(test)]
mod tests;
