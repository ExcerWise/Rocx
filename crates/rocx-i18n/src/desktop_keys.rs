use crate::Locale;

mod generated {
    include!(concat!(env!("OUT_DIR"), "/desktop.rs"));
}
pub use generated::DESKTOP_EN_KEYS;

/// Returns the number of desktop-native English keys in [`DESKTOP_EN_KEYS`].
#[must_use]
pub const fn desktop_key_count() -> usize {
    DESKTOP_EN_KEYS.len()
}

/// Looks up a desktop-native English fallback key without allocating.
#[must_use]
pub fn lookup_desktop_key(key: &str) -> Option<&'static str> {
    DESKTOP_EN_KEYS
        .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
        .ok()
        .map(|idx| DESKTOP_EN_KEYS[idx].1)
}

/// Looks up a localized desktop-native key for `locale` without allocating.
#[must_use]
pub fn lookup_desktop_key_for_locale(locale: Locale, key: &str) -> Option<&'static str> {
    let entries = generated::entries(locale.bcp47_tag());
    entries
        .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
        .ok()
        .map(|idx| entries[idx].1)
}

#[cfg(test)]
mod tests;

#[test]
fn desktop_catalogs_have_identical_keys() {
    for locale in Locale::ALL {
        let entries = generated::entries(locale.bcp47_tag());
        assert_eq!(entries.len(), DESKTOP_EN_KEYS.len(), "{locale}");
        for ((key, value), (english_key, _)) in entries.iter().zip(DESKTOP_EN_KEYS) {
            assert_eq!(key, english_key, "{locale}");
            assert!(!value.trim().is_empty(), "{locale}: {key}");
        }
    }
}
