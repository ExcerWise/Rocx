/// Maximum permitted byte size for a single embedded or registered font buffer (`32 MiB`).
pub const MAX_EMBEDDED_FONT_BYTES: usize = 32 * 1024 * 1024;

/// Maximum number of distinct font faces retained in a [`crate::FontRegistry`].
pub const MAX_REGISTERED_FACES: usize = 512;

/// Maximum byte length of a single paragraph text buffer accepted for shaping (`256 KiB`).
pub const MAX_PARAGRAPH_SHAPE_BYTES: usize = 256 * 1024;

/// Maximum length of a font fallback chain inspected during face resolution.
pub const MAX_FALLBACK_CHAIN: usize = 16;

/// Default maximum entry capacity for [`crate::ShapedTextMeasurer`]'s bounded LRU cache.
pub const DEFAULT_SHAPE_CACHE_CAPACITY: usize = 32_768;

/// Maximum text byte length eligible for memoization in [`crate::ShapedTextMeasurer`].
pub const MAX_SHAPE_CACHE_TEXT_BYTES: usize = 4_096;

/// Maximum number of custom metric-twin family aliases registered on a [`crate::FontRegistry`].
pub const MAX_CUSTOM_METRIC_TWINS: usize = 256;
