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
