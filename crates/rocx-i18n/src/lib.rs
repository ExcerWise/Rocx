#![forbid(unsafe_code)]

//! Layer 1 localization catalogs, RTL metadata, and bounded message interpolation.

pub mod catalog;
pub mod desktop_keys;
pub mod limits;

pub use catalog::{
    Catalog, I18nError, Locale, LocaleOverlay, TextDirection, catalog,
    clear_all_runtime_locale_overlays, clear_runtime_locale_overlay, runtime_locale_overlay,
    set_runtime_locale_overlay,
};
pub use desktop_keys::{DESKTOP_EN_KEYS, desktop_key_count};
pub use limits::{
    MAX_CATALOG_KEYS, MAX_INTERPOLATED_BYTES, MAX_INTERPOLATION_PARAMS, MAX_KEY_BYTES,
    MAX_LOCALE_JSON_DEPTH, MAX_PLACEHOLDER_VALUE_BYTES,
};

#[cfg(test)]
mod tests;
