use crate::Locale;

mod english;
pub use english::DESKTOP_EN_KEYS;

const fn locale_table_index(locale: Locale) -> usize {
    match locale {
        Locale::Ar => 0,
        Locale::De => 1,
        Locale::En => 2,
        Locale::Es => 3,
        Locale::Fr => 4,
        Locale::He => 5,
        Locale::Hi => 6,
        Locale::Id => 7,
        Locale::Ja => 8,
        Locale::Ko => 9,
        Locale::Pl => 10,
        Locale::PtBr => 11,
        Locale::Ru => 12,
        Locale::Tr => 13,
        Locale::ZhCn => 14,
    }
}

mod localized;
use localized::DESKTOP_LOCALIZED_KEYS;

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
    DESKTOP_LOCALIZED_KEYS
        .binary_search_by_key(&key, |(entry_key, _)| *entry_key)
        .ok()
        .map(|idx| DESKTOP_LOCALIZED_KEYS[idx].1[locale_table_index(locale)])
}

#[cfg(test)]
mod tests;
