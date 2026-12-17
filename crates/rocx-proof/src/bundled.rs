//! Shared catalog. Listing installed packs must not inflate all 52 datasets.
use std::sync::{Arc, LazyLock};

use crate::hunspell::{DictionaryProvider, HunspellDictionary, decompress_bundled_utf8};
use crate::limits::{MAX_DICTIONARY_BYTES, MAX_THESAURUS_BYTES};
use crate::thesaurus::ThesaurusIndex;

#[derive(Debug)]
pub(crate) struct Bundle {
    pub locale: &'static str,
    pub thesaurus_key: &'static str,
    pub name: &'static str,
    pub words: usize,
    pub dictionary: LazyLock<Arc<HunspellDictionary>>,
    pub thesaurus: LazyLock<Arc<ThesaurusIndex>>,
}

impl DictionaryProvider for &'static Bundle {
    fn check(&self, word: &str) -> bool {
        self.dictionary.check(word)
    }

    fn suggest(&self, word: &str, out: &mut Vec<String>) {
        self.dictionary.suggest(word, out);
    }
}

fn dictionary(aff: &[u8], dic: &[u8]) -> Arc<HunspellDictionary> {
    let aff = decompress_bundled_utf8(aff, MAX_DICTIONARY_BYTES).expect("bundled affix");
    let dic = decompress_bundled_utf8(dic, MAX_DICTIONARY_BYTES).expect("bundled dictionary");
    Arc::new(HunspellDictionary::from_aff_dic_bytes(&aff, &dic).expect("validated Hunspell asset"))
}

fn thesaurus(dat: &[u8]) -> Arc<ThesaurusIndex> {
    let raw = decompress_bundled_utf8(dat, MAX_THESAURUS_BYTES).expect("bundled thesaurus");
    Arc::new(ThesaurusIndex::from_dat_str(&raw).expect("validated MyThes asset"))
}

// Region-specific thesauri take precedence over the shared primary language.
macro_rules! bundles {
    (@key $lang:literal, $key:literal) => { $key };
    (@key $lang:literal) => { $lang };
    ($(($lang:literal, $region:literal, $name:literal, $words:literal $(, $key:literal)?)),+ $(,)?) => {
        pub const BUNDLED_SPELL_LOCALES: [&str; 26] = [$(concat!($lang, "-", $region)),+];
        pub const BUNDLED_THESAURUS_LOCALES: [&str; 26] = [$(bundles!(@key $lang $(, $key)?)),+];
        pub(crate) static BUNDLES: [Bundle; 26] = [$(Bundle {
            thesaurus_key: bundles!(@key $lang $(, $key)?),
            locale: concat!($lang, "-", $region),
            name: $name,
            words: $words,
            dictionary: LazyLock::new(|| dictionary(
                include_bytes!(concat!("../assets/", $lang, "_", $region, ".aff.gz")),
                include_bytes!(concat!("../assets/", $lang, "_", $region, ".dic.gz")),
            )),
            thesaurus: LazyLock::new(|| thesaurus(
                include_bytes!(concat!("../assets/thesaurus_", bundles!(@key $lang $(, $key)?), ".dat.gz")),
            )),
        }),+];
    };
}

bundles! {
    ("bg", "BG", "Български", 15_997),
    ("cs", "CZ", "Čeština", 48_412),
    ("da", "DK", "Dansk", 11_266),
    ("de", "DE", "Deutsch", 211_066),
    ("el", "GR", "Ελληνικά", 164_030),
    ("en", "GB", "English (UK)", 49_601, "en-GB"),
    ("en", "US", "English (US)", 668_462),
    ("es", "ES", "Español", 103_449),
    ("et", "EE", "Eesti", 12_735),
    ("fi", "FI", "Suomi", 126_528),
    ("fr", "FR", "Français", 346_287),
    ("ga", "IE", "Gaeilge", 54_173),
    ("hr", "HR", "Hrvatski", 51_458),
    ("hu", "HU", "Magyar", 44_638),
    ("it", "IT", "Italiano", 54_407),
    ("lt", "LT", "Lietuvių", 26_156),
    ("lv", "LV", "Latviešu", 18_192),
    ("mt", "MT", "Malti", 46_803),
    ("nl", "NL", "Nederlands", 186_311),
    ("pl", "PL", "Polski", 116_277),
    ("pt", "BR", "Português (Brasil)", 312_368, "pt-BR"),
    ("pt", "PT", "Português (Portugal)", 73_449),
    ("ro", "RO", "Română", 76_198),
    ("sk", "SK", "Slovenčina", 17_286),
    ("sl", "SI", "Slovenščina", 7_758),
    ("sv", "SE", "Svenska", 84_888),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LanguageTag, ProofEngine};

    #[test]
    fn all_bundled_packs_match_their_metadata_and_resolve_for_regional_tags() {
        let engine = ProofEngine::with_bundled_packs();
        let packs = engine.list_dictionary_packs();
        assert_eq!(packs.len(), 26);
        let samples = [
            ("bg-BG", "къща"),
            ("cs-CZ", "dům"),
            ("da-DK", "hus"),
            ("de-DE", "abbauen"),
            ("el-GR", "σπίτι"),
            ("en-GB", "house"),
            ("en-US", "house"),
            ("es-ES", "casa"),
            ("et-EE", "aasta"),
            ("fi-FI", "talo"),
            ("fr-FR", "maison"),
            ("ga-IE", "abair"),
            ("hr-HR", "kuća"),
            ("hu-HU", "ház"),
            ("it-IT", "casa"),
            ("lt-LT", "abejonė"),
            ("lv-LV", "māja"),
            ("mt-MT", "ajruport"),
            ("nl-NL", "huis"),
            ("pl-PL", "dom"),
            ("pt-BR", "casa"),
            ("pt-PT", "ab-rogar"),
            ("ro-RO", "abandon"),
            ("sk-SK", "abeceda"),
            ("sl-SI", "adijo"),
            ("sv-SE", "hus"),
        ];
        assert_eq!(packs.len(), samples.len());
        for ((pack, bundle), (locale, word)) in packs.iter().zip(&BUNDLES).zip(samples) {
            assert_eq!(pack.language, locale);
            assert_eq!(pack.language, bundle.locale);
            assert_eq!(
                pack.word_count,
                bundle.dictionary.word_count(),
                "{}",
                bundle.locale
            );
            assert!(pack.has_thesaurus);
            assert!(bundle.check(word), "{locale}: {word}");
            let tag = LanguageTag::parse(locale);
            assert!(std::ptr::eq(
                engine.thesaurus().resolve(&tag).unwrap(),
                bundle.thesaurus.as_ref()
            ));
            assert!(
                engine.lookup_thesaurus(word, &tag).is_some(),
                "{locale}: {word}"
            );
            assert!(crate::catalog::catalog_language_display_name(bundle.locale).is_some());
        }
    }
}
