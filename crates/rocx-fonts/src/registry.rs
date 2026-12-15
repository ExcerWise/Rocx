use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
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

fn opentype_feature_name(tag: &[u8; 4]) -> Option<&'static str> {
    OPENTYPE_FEATURE_CATALOG
        .iter()
        .find(|(known, _)| known == tag)
        .map(|(_, label)| *label)
}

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

#[derive(Debug, Clone)]
struct FontDataEntry {
    bytes: FontData,
    face_index: u32,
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
    shaper_fonts: Arc<RwLock<BTreeMap<FontKey, Arc<harfrust::Font>>>>,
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

impl FontRegistry {
    /// Creates a new font registry using the requested [`DiscoveryMode`].
    ///
    /// Loads all 26 bundled Word metric-twin faces deterministically into `BTreeMap` indices.
    /// System fonts are discovered via `fontique` only when `mode == DiscoveryMode::BundledAndSystem`.
    #[must_use]
    pub fn new(mode: DiscoveryMode) -> Self {
        let (system_cache, system_discovery) = match mode {
            DiscoveryMode::BundledOnly => (None, None),
            DiscoveryMode::BundledAndSystem => (
                Some(Arc::new(RwLock::new(SystemFontCache::default()))),
                Some(Arc::new(Mutex::new(SystemDiscoveryState::new()))),
            ),
        };
        let mut registry = Self {
            mode,
            font_data: BTreeMap::new(),
            by_family: BTreeMap::new(),
            custom_metric_twins: BTreeMap::new(),
            registration_count: 0,
            system_cache,
            system_discovery,
            shaper_fonts: Arc::new(RwLock::new(BTreeMap::new())),
            math_cache: Arc::new(RwLock::new(BTreeMap::new())),
            bg_registration_started: Arc::new(AtomicBool::new(false)),
            bg_registration_complete: Arc::new(AtomicBool::new(mode == DiscoveryMode::BundledOnly)),
        };

        for asset in BUNDLED_ASSETS {
            let key = FontKey::from_font_bytes(asset.bytes, 0);
            let family: Arc<str> = Arc::from(asset.family);
            let registration = FaceRegistration {
                key,
                family,
                weight: asset.weight,
                style: asset.style,
                bundled: true,
            };
            registry
                .insert_registration(registration, FontData::Static(asset.bytes), 0)
                .expect("bundled assets fit within MAX_REGISTERED_FACES");
        }

        registry
    }

    /// Returns the configured [`DiscoveryMode`].
    #[must_use]
    pub const fn mode(&self) -> DiscoveryMode {
        self.mode
    }

    /// Returns the number of registered and bundled family-face entries held directly in the registry.
    #[must_use]
    pub const fn face_count(&self) -> usize {
        self.registration_count
    }

    /// Creates a registry sharing this instance's cached/discovered system fonts and shaper cache
    /// so document-local embedded fonts can be overlaid without losing pre-registered system fonts.
    #[must_use]
    pub fn clone_sharing_system_fonts(&self) -> Self {
        Self {
            mode: self.mode,
            font_data: self.font_data.clone(),
            by_family: self.by_family.clone(),
            custom_metric_twins: self.custom_metric_twins.clone(),
            registration_count: self.registration_count,
            system_cache: self.system_cache.clone(),
            system_discovery: self.system_discovery.clone(),
            shaper_fonts: Arc::clone(&self.shaper_fonts),
            math_cache: Arc::clone(&self.math_cache),
            bg_registration_started: Arc::clone(&self.bg_registration_started),
            bg_registration_complete: Arc::clone(&self.bg_registration_complete),
        }
    }

    /// Returns `true` when background system font registration has completed (or in `BundledOnly`).
    #[must_use]
    pub fn background_registration_complete(&self) -> bool {
        self.bg_registration_complete.load(Ordering::Acquire)
    }

    /// Synchronously resolves and caches `families` against system fonts in priority order.
    ///
    /// No-op returning `0` under [`DiscoveryMode::BundledOnly`].
    pub fn prewarm_families(&self, families: &[String]) -> usize {
        if self.mode != DiscoveryMode::BundledAndSystem {
            return 0;
        }
        let mut seen = BTreeSet::new();
        let mut count = 0usize;
        for raw in families {
            let norm = normalize_family(raw);
            if norm.is_empty() || !seen.insert(norm) {
                continue;
            }
            if self.prewarm_family_variants(raw.trim()) {
                count += 1;
            }
        }
        count
    }

    /// Starts low-priority background system font registration once per shared [`FontRegistry`].
    ///
    /// Registers `priority_families` first, then iterates remaining system font families in the
    /// background, yielding between families so active UI and layout threads stay responsive.
    /// Returns `None` under [`DiscoveryMode::BundledOnly`] or if already started.
    pub fn spawn_background_system_registration(
        self: &Arc<Self>,
        priority_families: Vec<String>,
    ) -> Option<std::thread::JoinHandle<()>> {
        if self.mode != DiscoveryMode::BundledAndSystem {
            return None;
        }
        if self
            .bg_registration_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        let weak = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("rocx-font-reg".to_owned())
            .spawn(move || {
                run_background_system_registration(weak, priority_families);
            })
            .ok()
    }

    fn prewarm_family_variants(&self, family: &str) -> bool {
        let mut resolved_any = false;
        for (weight, italic) in [
            (FontWeight::NORMAL, false),
            (FontWeight::BOLD, false),
            (FontWeight::NORMAL, true),
            (FontWeight::BOLD, true),
        ] {
            if self.resolve_system_family(family, weight, italic).is_some() {
                resolved_any = true;
            }
        }
        resolved_any
    }

    fn system_faces_at_capacity(&self) -> bool {
        self.system_cache
            .as_ref()
            .and_then(|cache| {
                cache
                    .read()
                    .ok()
                    .map(|g| g.faces.len() >= MAX_REGISTERED_FACES)
            })
            .unwrap_or(true)
    }

    /// Resolves a font request against embedded, registered, optional system, and bundled
    /// metric-twin faces, bounded by [`MAX_FALLBACK_CHAIN`].
    #[must_use]
    pub fn resolve(&self, query: &FontResolveQuery<'_>) -> Option<ResolvedFace> {
        if let Some(face) = self.resolve_single_family(query.family, query.weight, query.italic) {
            return Some(face);
        }

        for fallback in query.fallback_chain.iter().take(MAX_FALLBACK_CHAIN) {
            if let Some(face) = self.resolve_single_family(fallback, query.weight, query.italic) {
                return Some(face);
            }
        }

        None
    }

    /// Registers a custom metric-twin family alias mapping `requested_family` to `target_family`.
    ///
    /// Aliases are consulted after explicit/system/direct-bundled matches and before built-in
    /// metric-twin substitutions.
    pub fn register_metric_twin_alias(
        &mut self,
        requested_family: &str,
        target_family: &str,
        metrics: Option<WordLineMetricsOverride>,
    ) -> Result<(), FontError> {
        let req_norm = normalize_family(requested_family);
        let target_trimmed = target_family.trim();
        if req_norm.is_empty() || target_trimmed.is_empty() {
            return Err(FontError::InvalidFontData(
                "metric-twin alias requires non-empty requested and target family names".to_owned(),
            ));
        }
        if !self.custom_metric_twins.contains_key(&req_norm)
            && self.custom_metric_twins.len() >= MAX_CUSTOM_METRIC_TWINS
        {
            return Err(FontError::ResourceLimitExceeded(format!(
                "custom metric-twin count exceeds MAX_CUSTOM_METRIC_TWINS ({MAX_CUSTOM_METRIC_TWINS})"
            )));
        }
        self.custom_metric_twins
            .insert(req_norm.clone(), (target_trimmed.to_owned(), metrics));
        if let Some(cache) = &self.system_cache
            && let Ok(mut guard) = cache.write()
        {
            guard.resolved.retain(|(fam, _, _), _| fam != &req_norm);
        }
        Ok(())
    }

    /// Validates and registers raw SFNT font bytes into the registry.
    pub fn register_font_bytes(
        &mut self,
        family_override: Option<&str>,
        bytes: Vec<u8>,
        face_index: u32,
    ) -> Result<FontKey, FontError> {
        if bytes.len() > MAX_EMBEDDED_FONT_BYTES {
            return Err(FontError::ResourceLimitExceeded(format!(
                "font buffer ({} bytes) exceeds MAX_EMBEDDED_FONT_BYTES ({MAX_EMBEDDED_FONT_BYTES})",
                bytes.len()
            )));
        }

        let key = FontKey::from_font_bytes(&bytes, face_index);
        let font_ref = FontRef::from_index(&bytes, face_index).map_err(|err| {
            FontError::InvalidFontData(format!("invalid SFNT font at index {face_index}: {err}"))
        })?;
        let (family, weight, style) = extract_sfnt_metadata(&font_ref, family_override)?;

        let registration = FaceRegistration {
            key,
            family,
            weight,
            style,
            bundled: false,
        };
        let font_bytes = FontData::Owned(Arc::from(bytes));
        self.insert_registration(registration, font_bytes, face_index)?;
        Ok(key)
    }

    /// De-obfuscates an ECMA-376 `.odttf` payload and registers it into the registry.
    pub fn register_embedded_odttf(
        &mut self,
        family_override: Option<&str>,
        guid: &str,
        obfuscated: &[u8],
        face_index: u32,
    ) -> Result<FontKey, FontError> {
        let restored = deobfuscate_odttf(guid, obfuscated)?;
        self.register_font_bytes(family_override, restored, face_index)
    }

    /// Extracts an unpositioned glyph outline in page-oriented Y-down point coordinates.
    #[must_use]
    pub fn glyph_outline(
        &self,
        key: FontKey,
        glyph_id: u32,
        size_pt: f32,
    ) -> Option<kurbo::BezPath> {
        self.glyph_outline_with_variations(key, glyph_id, size_pt, &[])
    }

    /// Extracts an unpositioned glyph outline instantiated at `variations` in page-oriented
    /// Y-down point coordinates.
    #[must_use]
    pub fn glyph_outline_with_variations(
        &self,
        key: FontKey,
        glyph_id: u32,
        size_pt: f32,
        variations: &[FontVariationCoord],
    ) -> Option<kurbo::BezPath> {
        if !size_pt.is_finite() || size_pt <= 0.0 || size_pt > MAX_OUTLINE_SIZE_PT {
            return None;
        }
        let (bytes, face_index) = self.font_bytes(key)?;
        let font_ref = FontRef::from_index(bytes.as_slice(), face_index).ok()?;
        let gid = GlyphId::new(glyph_id);
        let glyph = font_ref.outline_glyphs().get(gid)?;
        let mut pen = KurboPen::default();
        if variations.is_empty() {
            let settings = DrawSettings::unhinted(Size::new(size_pt), LocationRef::default());
            glyph.draw(settings, &mut pen).ok()?;
        } else {
            let loc = font_ref.axes().location(
                variations
                    .iter()
                    .filter(|coord| coord.value.is_finite())
                    .map(|coord| (skrifa::Tag::new(&coord.tag), coord.value)),
            );
            let settings =
                DrawSettings::unhinted(Size::new(size_pt), LocationRef::new(loc.coords()));
            glyph.draw(settings, &mut pen).ok()?;
        }
        Some(pen.path)
    }

    /// Inspects supported user-facing OpenType GSUB/GPOS features, variable-font axes, and
    /// named instances for `family`.
    #[must_use]
    pub fn inspect_font_capabilities(&self, family: &str) -> FontCapabilities {
        let trimmed = family.trim();
        let Some(resolved) = self.resolve(&FontResolveQuery {
            family: trimmed,
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        }) else {
            return FontCapabilities {
                family: trimmed.to_owned(),
                ..FontCapabilities::default()
            };
        };
        let Some((bytes, face_index)) = self.font_bytes(resolved.key) else {
            return FontCapabilities {
                family: resolved.family.to_string(),
                ..FontCapabilities::default()
            };
        };
        let Ok(font_ref) = FontRef::from_index(bytes.as_slice(), face_index) else {
            return FontCapabilities {
                family: resolved.family.to_string(),
                ..FontCapabilities::default()
            };
        };

        let open_type_features = collect_opentype_features(&font_ref);
        let variation_axes = collect_variation_axes(&font_ref);
        let named_instances = collect_named_instances(&font_ref, &variation_axes);

        FontCapabilities {
            family: resolved.family.to_string(),
            open_type_features,
            variation_axes,
            named_instances,
        }
    }

    /// Returns `true` when the identified font face maps `ch` to a non-`.notdef` glyph.
    #[must_use]
    pub fn has_glyph(&self, key: FontKey, ch: char) -> bool {
        let Some((bytes, face_index)) = self.font_bytes(key) else {
            return false;
        };
        let Ok(font_ref) = FontRef::from_index(bytes.as_slice(), face_index) else {
            return false;
        };
        font_ref
            .charmap()
            .map(ch)
            .is_some_and(|gid| gid != GlyphId::NOTDEF)
    }

    fn insert_registration(
        &mut self,
        registration: FaceRegistration,
        bytes: FontData,
        face_index: u32,
    ) -> Result<(), FontError> {
        let norm = normalize_family(&registration.family);
        if norm.is_empty() {
            return Err(FontError::InvalidFontData(
                "font registration has empty normalized family name".to_owned(),
            ));
        }

        let is_existing = self.by_family.get(&norm).is_some_and(|entries| {
            entries
                .iter()
                .any(|item| item.key == registration.key && item.bundled == registration.bundled)
        });
        if !is_existing && self.registration_count >= MAX_REGISTERED_FACES {
            return Err(FontError::ResourceLimitExceeded(format!(
                "registered face count reached MAX_REGISTERED_FACES ({MAX_REGISTERED_FACES})"
            )));
        }

        self.font_data
            .entry(registration.key)
            .or_insert_with(|| FontDataEntry { bytes, face_index });

        let entries = self.by_family.entry(norm).or_default();
        if let Some(existing) = entries
            .iter_mut()
            .find(|item| item.key == registration.key && item.bundled == registration.bundled)
        {
            *existing = registration;
        } else {
            entries.push(registration);
            entries.sort_by_key(|item| (item.bundled, item.style, item.weight, item.key));
            self.registration_count += 1;
        }
        Ok(())
    }

    /// Returns the shared SFNT bytes and `face_index` for `key`, or `None` for an unknown key.
    ///
    /// The returned [`FontData`] is a cheap clone (static pointer or `Arc` bump), never a copy.
    #[must_use]
    pub fn face_data(&self, key: FontKey) -> Option<(FontData, u32)> {
        self.font_bytes(key)
    }

    pub(crate) fn font_bytes(&self, key: FontKey) -> Option<(FontData, u32)> {
        if let Some(entry) = self.font_data.get(&key) {
            return Some((entry.bytes.clone(), entry.face_index));
        }
        let cache = self.system_cache.as_ref()?;
        let guard = cache.read().ok()?;
        guard
            .faces
            .get(&key)
            .map(|entry| (entry.bytes.clone(), entry.face_index))
    }

    pub(crate) fn cached_harfrust_font(&self, key: FontKey) -> Option<Arc<harfrust::Font>> {
        if let Ok(guard) = self.shaper_fonts.read()
            && let Some(cached) = guard.get(&key)
        {
            return Some(Arc::clone(cached));
        }
        let (bytes, face_index) = self.font_bytes(key)?;
        let built = Arc::new(crate::shaper::make_harfrust_font(&bytes, face_index, &[]).ok()?);
        if let Ok(mut guard) = self.shaper_fonts.write()
            && guard.len() < MAX_REGISTERED_FACES
        {
            return Some(Arc::clone(
                guard.entry(key).or_insert_with(|| Arc::clone(&built)),
            ));
        }
        Some(built)
    }

    pub(crate) fn registered_custom_families(&self) -> Vec<Arc<str>> {
        let mut families = Vec::new();
        for entries in self.by_family.values() {
            if let Some(entry) = entries.iter().find(|item| !item.bundled) {
                families.push(entry.family.clone());
            }
        }
        families
    }

    fn resolve_single_family(
        &self,
        family: &str,
        weight: FontWeight,
        italic: bool,
    ) -> Option<ResolvedFace> {
        let trimmed = family.trim();
        if trimmed.is_empty() {
            return None;
        }

        // 1. Embedded / explicitly registered faces always outrank OS and bundled substitutes.
        if let Some(resolved) = self.resolve_local_family(trimmed, weight, italic, false, None) {
            return Some(resolved);
        }

        // 2. Host system fonts when `BundledAndSystem` is active.
        if let Some(resolved) = self.resolve_system_family(trimmed, weight, italic) {
            return Some(resolved);
        }

        // 3. Direct bundled faces (e.g., querying "Carlito" or "Selawik" directly).
        if let Some(resolved) = self.resolve_local_family(trimmed, weight, italic, true, None) {
            return Some(resolved);
        }

        // 4. Custom metric-twin aliases registered via extension hooks.
        if let Some((target_family, registered_metrics)) =
            self.custom_metric_twins.get(&normalize_family(trimmed))
        {
            let override_metrics =
                (*registered_metrics).or_else(|| word_line_metrics_override(trimmed, weight.0));
            if let Some(resolved) = self
                .resolve_local_family(target_family, weight, italic, false, override_metrics)
                .or_else(|| {
                    self.resolve_local_family(target_family, weight, italic, true, override_metrics)
                })
            {
                return Some(resolved);
            }
        }

        // 5. Word metric-twin substitutes (e.g., "Calibri" -> "Carlito", "Segoe UI" -> "Selawik").
        if let Some(twin) = metric_twin_family(trimmed) {
            let override_metrics = word_line_metrics_override(trimmed, weight.0);
            if let Some(resolved) =
                self.resolve_local_family(twin, weight, italic, true, override_metrics)
            {
                return Some(resolved);
            }
        }

        // 5. Generic fallback aliases (`sans-serif`, `serif`, `monospace`).
        if let Some(generic) = generic_bundled_alias(trimmed) {
            return self.resolve_local_family(generic, weight, italic, true, None);
        }

        None
    }

    fn resolve_local_family(
        &self,
        family: &str,
        weight: FontWeight,
        italic: bool,
        bundled_only: bool,
        metric_override: Option<WordLineMetricsOverride>,
    ) -> Option<ResolvedFace> {
        let norm = normalize_family(family);
        let candidates = self.by_family.get(&norm)?;
        let filtered: Vec<&FaceRegistration> = candidates
            .iter()
            .filter(|entry| entry.bundled == bundled_only)
            .collect();
        let (chosen, faux_bold, faux_italic) = select_best_face(&filtered, weight, italic)?;
        if !self.font_data.contains_key(&chosen.key) {
            return None;
        }
        Some(ResolvedFace {
            key: chosen.key,
            family: chosen.family.clone(),
            faux_bold,
            faux_italic,
            metric_scale_to_requested: metric_override,
        })
    }

    fn resolve_system_family(
        &self,
        family: &str,
        weight: FontWeight,
        italic: bool,
    ) -> Option<ResolvedFace> {
        let cache = self.system_cache.as_ref()?;
        let cache_key = (normalize_family(family), weight, italic);
        if let Ok(guard) = cache.read()
            && let Some(cached) = guard.resolved.get(&cache_key)
        {
            return cached.clone();
        }

        let loaded = self.load_system_face_uncached(family, weight, italic);
        match loaded {
            Some((face, owned_entry)) => {
                let mut guard = cache.write().ok()?;
                let available = if guard.faces.contains_key(&face.key)
                    || self.font_data.contains_key(&face.key)
                {
                    true
                } else if guard.faces.len() >= MAX_REGISTERED_FACES {
                    false
                } else {
                    guard.faces.insert(face.key, owned_entry);
                    true
                };
                let final_face = available.then_some(face);
                guard.resolved.insert(cache_key, final_face.clone());
                final_face
            }
            None => {
                if let Ok(mut guard) = cache.write() {
                    guard.resolved.insert(cache_key, None);
                }
                None
            }
        }
    }

    fn load_system_face_uncached(
        &self,
        family: &str,
        weight: FontWeight,
        italic: bool,
    ) -> Option<(ResolvedFace, FontDataEntry)> {
        let discovery = self.system_discovery.as_ref()?;
        let mut guard = discovery.lock().ok()?;
        let SystemDiscoveryState {
            collection,
            source_cache,
        } = &mut *guard;
        let info = collection.family_by_name(family)?;
        let target_style = if italic {
            fontique::FontStyle::Italic
        } else {
            fontique::FontStyle::Normal
        };
        let target_weight = fontique::FontWeight::new(f32::from(weight.0));
        let font = info.match_font(
            fontique::FontWidth::NORMAL,
            target_style,
            target_weight,
            true,
        )?;
        let blob = font.load(Some(source_cache))?;
        let raw_bytes: &[u8] = blob.as_ref();
        if raw_bytes.len() > MAX_EMBEDDED_FONT_BYTES {
            return None;
        }
        let face_index = font.index();
        FontRef::from_index(raw_bytes, face_index).ok()?;
        let key = FontKey::from_font_bytes(raw_bytes, face_index);

        let matched_weight = font.weight().value().clamp(1.0, 1000.0).round() as u16;
        let matched_style = match font.style() {
            fontique::FontStyle::Normal => FontStyle::Normal,
            fontique::FontStyle::Italic => FontStyle::Italic,
            fontique::FontStyle::Oblique(_) => FontStyle::Oblique,
        };
        let faux_italic = italic && matched_style == FontStyle::Normal;
        let faux_bold = weight.0 >= 600 && matched_weight.saturating_add(200) <= weight.0;
        let resolved_family: Arc<str> = Arc::from(info.name());
        let face = ResolvedFace {
            key,
            family: resolved_family,
            faux_bold,
            faux_italic,
            metric_scale_to_requested: None,
        };
        let entry = FontDataEntry {
            bytes: FontData::Owned(Arc::from(raw_bytes)),
            face_index,
        };
        Some((face, entry))
    }
}

fn run_background_system_registration(
    weak: std::sync::Weak<FontRegistry>,
    priority_families: Vec<String>,
) {
    let mut seen_priority = BTreeSet::new();
    for raw in priority_families {
        let norm = normalize_family(&raw);
        if norm.is_empty() || !seen_priority.insert(norm) {
            continue;
        }
        let Some(reg) = weak.upgrade() else {
            return;
        };
        let _ = reg.prewarm_family_variants(raw.trim());
        drop(reg);
        std::thread::yield_now();
    }

    let remaining: Vec<String> = {
        let Some(reg) = weak.upgrade() else {
            return;
        };
        let Some(discovery) = reg.system_discovery.as_ref() else {
            return;
        };
        let Ok(mut disc) = discovery.lock() else {
            return;
        };
        disc.collection
            .family_names()
            .map(str::to_owned)
            .filter(|name| !seen_priority.contains(&normalize_family(name)))
            .collect()
    };

    for (idx, family) in remaining.into_iter().enumerate() {
        let Some(reg) = weak.upgrade() else {
            return;
        };
        if reg.system_faces_at_capacity() {
            break;
        }
        let _ = reg.prewarm_family_variants(&family);
        drop(reg);
        std::thread::yield_now();
        if idx % 4 == 3 {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    if let Some(reg) = weak.upgrade() {
        reg.bg_registration_complete.store(true, Ordering::Release);
    }
}

fn normalize_family(family: &str) -> String {
    family.trim().to_ascii_lowercase()
}

fn generic_bundled_alias(family: &str) -> Option<&'static str> {
    if family.eq_ignore_ascii_case("sans-serif") || family.eq_ignore_ascii_case("helvetica") {
        Some("Liberation Sans")
    } else if family.eq_ignore_ascii_case("serif") || family.eq_ignore_ascii_case("times") {
        Some("Liberation Serif")
    } else if family.eq_ignore_ascii_case("monospace") || family.eq_ignore_ascii_case("courier") {
        Some("Liberation Mono")
    } else {
        None
    }
}

fn extract_sfnt_metadata(
    font_ref: &FontRef<'_>,
    family_override: Option<&str>,
) -> Result<(Arc<str>, FontWeight, FontStyle), FontError> {
    let attrs = font_ref.attributes();
    let weight_num = attrs.weight.value().clamp(1.0, 1000.0).round() as u16;
    let style = match attrs.style {
        SkrifaStyle::Normal => FontStyle::Normal,
        SkrifaStyle::Italic => FontStyle::Italic,
        SkrifaStyle::Oblique(_) => FontStyle::Oblique,
    };

    let family_name = match family_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => name.to_owned(),
        None => read_sfnt_family_name(font_ref).ok_or_else(|| {
            FontError::InvalidFontData("font lacks a non-empty family name table entry".to_owned())
        })?,
    };

    Ok((Arc::from(family_name), FontWeight(weight_num), style))
}

fn read_localized_english_name(font_ref: &FontRef<'_>, id: StringId) -> Option<String> {
    let mut fallback: Option<String> = None;
    for entry in font_ref.localized_strings(id) {
        let value = entry.chars().collect::<String>();
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        if entry.language().is_some_and(|lang| lang.starts_with("en")) {
            return Some(trimmed.to_owned());
        }
        if fallback.is_none() {
            fallback = Some(trimmed.to_owned());
        }
    }
    fallback
}

fn read_sfnt_family_name(font_ref: &FontRef<'_>) -> Option<String> {
    for id in [StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME] {
        if let Some(name) = read_localized_english_name(font_ref, id) {
            return Some(name);
        }
    }
    None
}

fn collect_opentype_features(font_ref: &FontRef<'_>) -> Vec<OpenTypeFeatureInfo> {
    let mut present = BTreeSet::new();
    let lists = [
        font_ref.gsub().ok().and_then(|g| g.feature_list().ok()),
        font_ref.gpos().ok().and_then(|g| g.feature_list().ok()),
    ];
    for feature_list in lists.into_iter().flatten() {
        for rec in feature_list.feature_records() {
            let tag = rec.feature_tag().into_bytes();
            if opentype_feature_name(&tag).is_some() {
                present.insert(tag);
            }
        }
    }
    OPENTYPE_FEATURE_CATALOG
        .iter()
        .filter(|(tag, _)| present.contains(tag))
        .map(|&(tag, name)| OpenTypeFeatureInfo { tag, name })
        .collect()
}

fn collect_variation_axes(font_ref: &FontRef<'_>) -> Vec<VariableAxisInfo> {
    font_ref
        .axes()
        .iter()
        .filter_map(|axis| {
            let min_value = axis.min_value();
            let default_value = axis.default_value();
            let max_value = axis.max_value();
            if !min_value.is_finite() || !default_value.is_finite() || !max_value.is_finite() {
                return None;
            }
            let tag = axis.tag().into_bytes();
            let name = read_localized_english_name(font_ref, axis.name_id()).unwrap_or_else(|| {
                std::str::from_utf8(&tag)
                    .map(str::to_owned)
                    .unwrap_or_else(|_| String::from_utf8_lossy(&tag).into_owned())
            });
            Some(VariableAxisInfo {
                tag,
                name,
                min_value,
                default_value,
                max_value,
            })
        })
        .collect()
}

fn collect_named_instances(
    font_ref: &FontRef<'_>,
    axes: &[VariableAxisInfo],
) -> Vec<NamedFontInstance> {
    if axes.is_empty() {
        return Vec::new();
    }
    font_ref
        .named_instances()
        .iter()
        .enumerate()
        .map(|(idx, inst)| {
            let name = read_localized_english_name(font_ref, inst.subfamily_name_id())
                .unwrap_or_else(|| format!("Instance {}", idx + 1));
            let coords = axes
                .iter()
                .zip(inst.user_coords())
                .filter_map(|(axis, val)| FontVariationCoord::new(axis.tag, val).ok())
                .collect();
            NamedFontInstance { name, coords }
        })
        .collect()
}

fn select_best_face<'a>(
    candidates: &[&'a FaceRegistration],
    target_weight: FontWeight,
    target_italic: bool,
) -> Option<(&'a FaceRegistration, bool, bool)> {
    if candidates.is_empty() {
        return None;
    }

    let posture_pool: Vec<&'a FaceRegistration> = if target_italic {
        let italics: Vec<&'a FaceRegistration> = candidates
            .iter()
            .copied()
            .filter(|c| matches!(c.style, FontStyle::Italic | FontStyle::Oblique))
            .collect();
        if italics.is_empty() {
            candidates.to_vec()
        } else {
            italics
        }
    } else {
        let normals: Vec<&'a FaceRegistration> = candidates
            .iter()
            .copied()
            .filter(|c| c.style == FontStyle::Normal)
            .collect();
        if normals.is_empty() {
            candidates.to_vec()
        } else {
            normals
        }
    };

    let chosen = pick_closest_weight(&posture_pool, target_weight.0)?;
    let faux_italic = target_italic && chosen.style == FontStyle::Normal;
    let faux_bold =
        target_weight.0 >= 600 && chosen.weight.0.saturating_add(200) <= target_weight.0;
    Some((chosen, faux_bold, faux_italic))
}

fn pick_closest_weight<'a>(
    pool: &[&'a FaceRegistration],
    target: u16,
) -> Option<&'a FaceRegistration> {
    if let Some(exact) = pool.iter().copied().find(|c| c.weight.0 == target) {
        return Some(exact);
    }

    if target < 400 {
        pool.iter()
            .copied()
            .filter(|c| c.weight.0 <= target)
            .max_by_key(|c| c.weight.0)
            .or_else(|| pool.iter().copied().min_by_key(|c| c.weight.0))
    } else if target <= 500 {
        pool.iter()
            .copied()
            .filter(|c| c.weight.0 >= target && c.weight.0 <= 500)
            .min_by_key(|c| c.weight.0)
            .or_else(|| {
                pool.iter()
                    .copied()
                    .filter(|c| c.weight.0 < target)
                    .max_by_key(|c| c.weight.0)
            })
            .or_else(|| pool.iter().copied().min_by_key(|c| c.weight.0))
    } else {
        pool.iter()
            .copied()
            .filter(|c| c.weight.0 >= target)
            .min_by_key(|c| c.weight.0)
            .or_else(|| pool.iter().copied().max_by_key(|c| c.weight.0))
    }
}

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
mod tests {
    use std::sync::Arc;

    use super::{
        DiscoveryMode, FontData, FontDataEntry, FontKey, FontRegistry, FontResolveQuery,
        FontWeight, MAX_REGISTERED_FACES,
    };

    #[test]
    fn system_cache_at_capacity_never_returns_dangling_font_key() {
        let reg = FontRegistry::new(DiscoveryMode::BundledAndSystem);
        let sample = include_bytes!("../assets/Selawik-Regular.ttf");
        let mut distinct = sample.to_vec();
        let head_checksum_offset = sfnt_head_checksum_offset(&distinct);
        distinct[head_checksum_offset..head_checksum_offset + 4]
            .copy_from_slice(&0xDEAD_BEEFu32.to_be_bytes());

        {
            let mut disc = reg
                .system_discovery
                .as_ref()
                .expect("system discovery")
                .lock()
                .unwrap();
            let blob = fontique::Blob::new(Arc::new(distinct));
            disc.collection.register_fonts(
                blob,
                Some(fontique::FontInfoOverride {
                    family_name: Some("SyntheticSystemOnly"),
                    ..Default::default()
                }),
            );
            let mut cache = reg
                .system_cache
                .as_ref()
                .expect("system cache")
                .write()
                .unwrap();
            for idx in 0..MAX_REGISTERED_FACES {
                cache.faces.insert(
                    FontKey(idx as u64 + 1),
                    FontDataEntry {
                        bytes: FontData::Static(sample),
                        face_index: 0,
                    },
                );
            }
        }

        // System state is full and SyntheticSystemOnly has a new FontKey not in font_data:
        // must return None rather than a dangling FontKey absent from font_bytes.
        assert!(
            reg.resolve(&FontResolveQuery {
                family: "SyntheticSystemOnly",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .is_none()
        );

        // With a fallback chain, it cleanly falls back to bundled Carlito whose FontKey resolves.
        let resolved = reg
            .resolve(&FontResolveQuery {
                family: "SyntheticSystemOnly",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &["Calibri"],
            })
            .expect("falls back to bundled twin");
        assert_eq!(resolved.family.as_ref(), "Carlito");
        assert!(reg.has_glyph(resolved.key, 'A'));
    }

    #[test]
    fn system_cache_and_clone_sharing_preserve_cached_resolutions_and_negative_misses() {
        let reg = FontRegistry::new(DiscoveryMode::BundledAndSystem);
        let sample = include_bytes!("../assets/Selawik-Regular.ttf").to_vec();
        {
            let mut disc = reg
                .system_discovery
                .as_ref()
                .expect("system discovery")
                .lock()
                .unwrap();
            disc.collection.register_fonts(
                fontique::Blob::new(Arc::new(sample)),
                Some(fontique::FontInfoOverride {
                    family_name: Some("CachedSyntheticSystem"),
                    ..Default::default()
                }),
            );
        }

        let warmed = reg.prewarm_families(&[
            "CachedSyntheticSystem".to_owned(),
            "CachedSyntheticSystem".to_owned(),
            "DefinitelyMissingFontFamilyXYZ".to_owned(),
        ]);
        assert_eq!(warmed, 1);

        let shared_clone = reg.clone_sharing_system_fonts();
        let face = shared_clone
            .resolve(&FontResolveQuery {
                family: "CachedSyntheticSystem",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("shared clone sees prewarmed system font");
        assert_eq!(face.family.as_ref(), "CachedSyntheticSystem");

        let cache = shared_clone
            .system_cache
            .as_ref()
            .expect("system cache")
            .read()
            .unwrap();
        assert_eq!(
            cache.resolved.get(&(
                "definitelymissingfontfamilyxyz".to_owned(),
                FontWeight::NORMAL,
                false
            )),
            Some(&None)
        );
    }

    #[test]
    fn background_system_registration_handles_bundled_only_and_priority_idempotency() {
        let bundled = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        assert!(bundled.background_registration_complete());
        assert!(
            bundled
                .spawn_background_system_registration(vec!["Arial".to_owned()])
                .is_none()
        );

        let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledAndSystem));
        let handle = reg
            .spawn_background_system_registration(vec!["Carlito".to_owned()])
            .expect("starts once in BundledAndSystem");
        assert!(
            reg.spawn_background_system_registration(Vec::new())
                .is_none(),
            "second call must be idempotent no-op"
        );
        handle
            .join()
            .expect("background registration thread joins cleanly");
        assert!(reg.background_registration_complete());
    }

    fn sfnt_head_checksum_offset(font_bytes: &[u8]) -> usize {
        let num_tables = u16::from_be_bytes([font_bytes[4], font_bytes[5]]) as usize;
        for idx in 0..num_tables {
            let record = 12 + idx * 16;
            if &font_bytes[record..record + 4] == b"head" {
                let table_offset = u32::from_be_bytes([
                    font_bytes[record + 8],
                    font_bytes[record + 9],
                    font_bytes[record + 10],
                    font_bytes[record + 11],
                ]) as usize;
                return table_offset + 8;
            }
        }
        panic!("Selawik-Regular.ttf must contain a head table");
    }

    #[test]
    fn custom_metric_twin_alias_resolves_case_insensitively_and_enforces_limits() {
        use crate::FontError;
        use crate::limits::MAX_CUSTOM_METRIC_TWINS;
        use crate::metrics::WordLineMetricsOverride;

        let mut reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let custom_metrics = WordLineMetricsOverride {
            ascent_ratio: 1.0,
            descent_ratio: 0.25,
            line_gap_ratio: 0.0,
        };
        reg.register_metric_twin_alias("Custom Sans", "Carlito", Some(custom_metrics))
            .expect("register custom metric twin");

        let resolved = reg
            .resolve(&FontResolveQuery {
                family: "  custom sans ",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("custom alias resolves");
        assert_eq!(resolved.family.as_ref(), "Carlito");
        assert_eq!(resolved.metric_scale_to_requested, Some(custom_metrics));

        // Built-in metric twins remain intact.
        let calibri = reg
            .resolve(&FontResolveQuery {
                family: "Calibri",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Calibri built-in twin resolves");
        assert_eq!(calibri.family.as_ref(), "Carlito");

        // Empty family names are rejected.
        assert!(matches!(
            reg.register_metric_twin_alias("   ", "Carlito", None),
            Err(FontError::InvalidFontData(_))
        ));
        assert!(matches!(
            reg.register_metric_twin_alias("ValidName", "", None),
            Err(FontError::InvalidFontData(_))
        ));

        // Capacity cap is enforced for distinct aliases; overwriting an existing alias still succeeds.
        for idx in 1..MAX_CUSTOM_METRIC_TWINS {
            reg.register_metric_twin_alias(&format!("AliasFamily{idx}"), "Carlito", None)
                .expect("within MAX_CUSTOM_METRIC_TWINS");
        }
        reg.register_metric_twin_alias("Custom Sans", "Caladea", None)
            .expect("updating existing alias within cap succeeds");
        assert!(matches!(
            reg.register_metric_twin_alias("OverflowAlias", "Carlito", None),
            Err(FontError::ResourceLimitExceeded(_))
        ));
    }
}
