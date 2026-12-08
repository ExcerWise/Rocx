/// Maximum byte length permitted for a single formatted output string (`16 KiB`).
pub const MAX_INTERPOLATED_BYTES: usize = 16_384;

/// Maximum byte length permitted for a single placeholder value (`4 KiB`).
pub const MAX_PLACEHOLDER_VALUE_BYTES: usize = 4_096;

/// Maximum number of parameters accepted by a single [`crate::Catalog::format`] call.
pub const MAX_INTERPOLATION_PARAMS: usize = 64;

/// Maximum byte length permitted for a translation key, parameter name, or BCP-47 tag.
pub const MAX_KEY_BYTES: usize = 512;

/// Maximum JSON object nesting depth accepted when flattening a locale catalog.
pub const MAX_LOCALE_JSON_DEPTH: usize = 16;

/// Maximum number of imported translation keys permitted in a single locale catalog.
pub const MAX_CATALOG_KEYS: usize = 4_096;
