#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_proof::{DictionaryProvider, HunspellDictionary};
use zip::ZipArchive;

use super::bundle::{
    CompiledLanguageDict, LexiconTier, PackMeta, build_deterministic_bundle_zip,
    write_dictionary_repo, write_pack_to_repo,
};
use super::hunspell_gen::{
    AffixProfile, build_and_validate_hunspell, build_and_validate_hunspell_profile,
    validate_upstream_hunspell,
};
use super::normalize::{
    CleanPolicy, collect_clean_words, extract_conllu_tokens, extract_lexc_stems,
    extract_unimorph_forms, is_valid_orthographic_word, normalize_latin_nfc, parse_csv_records,
    strip_wikitext_markup,
};
use super::sources::{SourceRecord, index_cldf_forms};
use super::{PackSelection, classify_lexicon_tier, parse_build_args};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempGuard {
    path: PathBuf,
}

impl TempGuard {
    fn new(label: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rocx-xtask-dict-{label}-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn csv_and_cldf_indexing_handle_quotes_and_filter_targets() {
    let csv = "ID,Language_ID,Form,Value\n\
               1,173,pata,\"pata, \"\"place\"\"\"\n\
               2,999,ignored,ignored\n\
               3,173,non,non\n";
    let rows = parse_csv_records(csv).expect("valid csv");
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[1][3], "pata, \"place\"");

    let targets: BTreeSet<&str> = ["173"].into_iter().collect();
    let map = index_cldf_forms(csv, &targets).expect("indexed forms");
    assert_eq!(map.len(), 1);
    assert!(map["173"].contains(&"pata".to_owned()));
    assert!(map["173"].contains(&"non".to_owned()));
    assert!(parse_csv_records("\"unterminated").is_err());
}

#[test]
fn conllu_extractor_keeps_lexical_tokens_and_skips_punct_and_ranges() {
    let conllu = "\
# sent_id = 1
1-2\tab\t_\t_\t_
1\tPupỹkary\tpupỹkary\tNOUN\t_
2\tĩthupa\tĩthupa\tNOUN\t_
3\t,\t,\tPUNCT\t_
4\t42\t42\tNUM\t_
5\tʔara\tʔar\tNOUN\t_
";
    let toks = extract_conllu_tokens(conllu);
    assert_eq!(
        toks,
        vec!["Pupỹkary", "pupỹkary", "ĩthupa", "42", "ʔara", "ʔar"]
    );
}

#[test]
fn normalization_preserves_indigenous_diacritics_and_filters_ipa_noise() {
    let combined_g = "a\u{0303}g\u{0303}uay\u{0303}";
    let nfc = normalize_latin_nfc(combined_g);
    assert_eq!(nfc, "ãg\u{0303}uaỹ");

    let policy = CleanPolicy::default();
    let mut out = BTreeSet::new();
    collect_clean_words(
        "kaʼa (forest), mba’e, ’re, kẽso-kãme, *proto, maʃitʰa, 1234, https://example.org",
        policy,
        &mut out,
    );
    assert!(out.contains("ka'a"));
    assert!(out.contains("mba'e"));
    assert!(out.contains("'re"));
    assert!(out.contains("kẽso-kãme"));
    assert!(out.contains("kẽso"));
    assert!(out.contains("kãme"));
    assert!(!out.iter().any(|w| w.contains("proto")));
    assert!(!out.iter().any(|w| w.contains('ʃ')));
    assert!(!out.iter().any(|w| w.contains("1234")));
    assert!(!out.iter().any(|w| w.contains("http")));
    assert!(!is_valid_orthographic_word("a", policy));

    let wiki = "{{Infobox|x=1}} '''Kẽso''' [[Wp/kgp/Vẽnh|vẽnh]] [[Category:Test]] <ref>123</ref>";
    let stripped = strip_wikitext_markup(wiki);
    assert!(stripped.contains("Kẽso") && stripped.contains("vẽnh"));
    assert!(!stripped.contains("Infobox") && !stripped.contains("Category"));
}

#[test]
fn hunspell_generator_and_upstream_validator_roundtrip_via_spellbook() {
    let mut words = BTreeSet::new();
    for w in ["nheengatu", "paraná", "ka'a", "g\u{0303}uaig\u{0303}ui", "ỹrỹ"] {
        words.insert(w.to_owned());
    }
    let generated = build_and_validate_hunspell(&words, false, &["nheengatu", "ka'a", "ka’a", "g\u{0303}uaig\u{0303}ui"])
        .expect("hunspell generation");
    assert_eq!(generated.word_count, 5);
    assert!(generated.aff.contains("SET UTF-8"));
    assert!(generated.aff.contains("ICONV ’ '"));

    let dict = HunspellDictionary::from_aff_dic_bytes(&generated.aff, &generated.dic).expect("parse generated");
    assert!(dict.check("kaʼa"));
    assert!(dict.check("y\u{0303}ry\u{0303}"));

    let up = validate_upstream_hunspell(
        "SET UTF-8\r\nWORDCHARS '̃\r\n",
        "2 wordlist\r\nág\u{0303}a\r\nñanduti\r\n",
        &["ág\u{0303}a", "ñanduti"],
    )
    .expect("upstream validation");
    assert_eq!(up.word_count, 2);
}

#[test]
fn deterministic_bundle_zip_and_repo_output_are_reproducible() {
    let mut words = BTreeSet::new();
    words.insert("paraná".to_owned());
    words.insert("ka'a".to_owned());
    let generated = build_and_validate_hunspell(&words, false, &["paraná"]).expect("hunspell");

    let compiled = vec![CompiledLanguageDict {
        bcp47: "yrl-BR".to_owned(),
        display_name: "Nheengatu".to_owned(),
        native_name: "Nheengatu".to_owned(),
        family: "Tupi-Guaraní".to_owned(),
        tier: LexiconTier::Core,
        word_count: generated.word_count,
        license: "CC-BY-SA-4.0".to_owned(),
        sources: vec!["Test Source".to_owned()],
        aff: generated.aff,
        dic: generated.dic,
    }];
    let excluded = vec![("arr-BR".to_owned(), 120)];
    let sources = vec![SourceRecord {
        id: "test".to_owned(),
        name: "Test".to_owned(),
        url: "https://example.org/data".to_owned(),
        license: "CC-BY-4.0".to_owned(),
        sha256: "0".repeat(64),
        bytes: 10,
    }];

    let dir_a = TempGuard::new("repo-a");
    let dir_b = TempGuard::new("repo-b");
    let (sha_a, bytes_a) = write_dictionary_repo(&dir_a.path, &compiled, &excluded, &sources)
        .expect("write repo a");
    let (sha_b, bytes_b) = write_dictionary_repo(&dir_b.path, &compiled, &excluded, &sources)
        .expect("write repo b");
    assert_eq!(sha_a, sha_b);
    assert_eq!(bytes_a, bytes_b);
    assert!(dir_a.path.join("dictionaries/yrl-BR/yrl-BR.aff").is_file());
    assert!(dir_a.path.join("packs/br-indigenous-v1.manifest.json").is_file());
    assert!(dir_a.path.join("sources.json").is_file());
    assert!(dir_a.path.join("ATTRIBUTION.md").is_file());

    let zip_bytes = fs::read(dir_a.path.join("packs/br-indigenous-v1.zip")).expect("read zip");
    let mut archive = ZipArchive::new(std::io::Cursor::new(zip_bytes)).expect("open zip");
    let mut names = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).expect("entry");
        names.push(entry.name().expect("valid utf8 zip entry name").into_owned());
        let mut content = String::new();
        entry.read_to_string(&mut content).expect("utf8 entry");
        assert!(!content.is_empty());
    }
    assert_eq!(
        names,
        vec![
            "ATTRIBUTION.md",
            "manifest.json",
            "yrl-BR.aff",
            "yrl-BR.dic"
        ]
    );
    let zip2 = build_deterministic_bundle_zip(&compiled, "{}", "# attr").expect("zip2");
    assert!(!zip2.is_empty());
}

#[test]
fn cli_arg_parser_and_tier_thresholds_enforce_rules() {
    assert_eq!(classify_lexicon_tier(0), None);
    assert_eq!(classify_lexicon_tier(299), None);
    assert_eq!(classify_lexicon_tier(300), Some(LexiconTier::Core));
    assert_eq!(classify_lexicon_tier(499), Some(LexiconTier::Core));
    assert_eq!(classify_lexicon_tier(500), Some(LexiconTier::Standard));

    let opts = parse_build_args(["--out", "out_dir", "--cache", "cache_dir", "--pack", "na-indigenous"].into_iter())
        .expect("parse args");
    assert_eq!(opts.out_dir, PathBuf::from("out_dir"));
    assert_eq!(opts.cache_dir, PathBuf::from("cache_dir"));
    assert_eq!(opts.pack, PackSelection::NaIndigenous);
    assert!(parse_build_args(["--unknown"].into_iter()).is_err());
    assert!(parse_build_args(["--pack", "invalid"].into_iter()).is_err());
}

#[test]
fn lexc_and_unimorph_extractors_filter_fst_syntax_and_keep_surface_stems() {
    let lexc = "\
Multichar_Symbols
+N +V
LEXICON Root
Noun ;
LEXICON Nouns
! comment line
alleroq Z1_qoZmorf ; ! gloss
allernaq+Sem/Aich:allernaq Z1Zmorf ;
č̓ač̓as+v2+N:č̓ač̓aš N_with_PL_RED2 \"child\" ;
xxxsik SIKgemin ;
< [0|1] > TEST ;
%<ipfv%>:%>ahaʼan Intrans ;
0:w Verb ;
jachaʼ:jacha Pr ;
";
    let stems = extract_lexc_stems(lexc);
    assert_eq!(stems, vec!["alleroq", "allernaq", "č̓ač̓aš", "jacha"]);

    let tsv = "# header\náʼázhoozh\tbíʼázhoozh\tN;PSS3\nabid\tshibid\tN;PSS1S\n";
    let forms = extract_unimorph_forms(tsv);
    assert_eq!(forms, vec!["áʼázhoozh", "bíʼázhoozh", "abid", "shibid"]);
}

#[test]
fn na_scripts_orthographies_and_multipack_repo_merging_work_end_to_end() {
    let na_latin = CleanPolicy {
        allow_ascii_latin: true,
        allow_barred_vowels: true,
        allow_saltillo_glottal: true,
        allow_initial_apostrophe: true,
        allow_extended_latin: true,
        allow_medial_colon: true,
        allow_cherokee: false,
        allow_ucas: false,
    };
    let mut latin_words = BTreeSet::new();
    collect_clean_words("a\u{0328}\u{0301}ł shé:kon č̓ač̓aš lakȟóta bibədaʔ :bad", na_latin, &mut latin_words);
    assert!(latin_words.contains("ą\u{0301}ł"));
    assert!(latin_words.contains("shé:kon"));
    assert!(latin_words.contains("č̓ač̓aš"));
    assert!(latin_words.contains("lakȟóta"));
    assert!(latin_words.contains("bibədaʔ"));
    assert!(!is_valid_orthographic_word(":bad", na_latin));
    assert!(!is_valid_orthographic_word("bad:", na_latin));

    let chr_policy = CleanPolicy {
        allow_ascii_latin: false,
        allow_barred_vowels: false,
        allow_saltillo_glottal: false,
        allow_initial_apostrophe: false,
        allow_extended_latin: false,
        allow_medial_colon: false,
        allow_cherokee: true,
        allow_ucas: false,
    };
    let mut chr_words = BTreeSet::new();
    collect_clean_words("ᏣᎳᎩ english_ignored ᎦᏬᏂᎯᏍᏗ", chr_policy, &mut chr_words);
    assert!(chr_words.contains("ᏣᎳᎩ"));
    assert!(!chr_words.contains("english_ignored"));

    let chr_gen = build_and_validate_hunspell_profile(
        &chr_words,
        AffixProfile::NonLatinScript,
        &["ᏣᎳᎩ"],
    )
    .expect("cherokee hunspell");
    let chr_dict = HunspellDictionary::from_aff_dic_bytes(&chr_gen.aff, &chr_gen.dic).expect("parse chr");
    assert!(chr_dict.check("ᏣᎳᎩ"));

    let nav_gen = build_and_validate_hunspell_profile(
        &latin_words,
        AffixProfile::NorthAmericanLatin {
            include_saltillo_wordchar: true,
            include_medial_colon: true,
        },
        &["ą\u{0301}ł", "shé:kon", "lakȟóta"],
    )
    .expect("na latin hunspell");
    let nav_dict = HunspellDictionary::from_aff_dic_bytes(&nav_gen.aff, &nav_gen.dic).expect("parse na");
    assert!(nav_dict.check("shé:kon"));
    assert!(nav_dict.check("lakȟóta"));

    let dir = TempGuard::new("multipack");
    let br_compiled = vec![CompiledLanguageDict {
        bcp47: "yrl-BR".to_owned(),
        display_name: "Nheengatu".to_owned(),
        native_name: "Nheengatu".to_owned(),
        family: "Tupi-Guaraní".to_owned(),
        tier: LexiconTier::Standard,
        word_count: nav_gen.word_count,
        license: "CC-BY-SA-4.0".to_owned(),
        sources: vec!["Test BR".to_owned()],
        aff: nav_gen.aff.clone(),
        dic: nav_gen.dic.clone(),
    }];
    let br_src = vec![SourceRecord {
        id: "br-src".to_owned(),
        name: "BR Source".to_owned(),
        url: "https://example.org/br".to_owned(),
        license: "CC-BY-4.0".to_owned(),
        sha256: "1".repeat(64),
        bytes: 10,
    }];
    write_dictionary_repo(&dir.path, &br_compiled, &[], &br_src).expect("write br");

    let na_compiled = vec![CompiledLanguageDict {
        bcp47: "chr-US".to_owned(),
        display_name: "Cherokee".to_owned(),
        native_name: "ᏣᎳᎩ".to_owned(),
        family: "Iroquoian".to_owned(),
        tier: LexiconTier::Standard,
        word_count: chr_gen.word_count,
        license: "CC-BY-SA-4.0".to_owned(),
        sources: vec!["Test NA".to_owned()],
        aff: chr_gen.aff,
        dic: chr_gen.dic,
    }];
    let na_src = vec![SourceRecord {
        id: "na-src".to_owned(),
        name: "NA Source".to_owned(),
        url: "https://example.org/na".to_owned(),
        license: "CC-BY-SA-4.0".to_owned(),
        sha256: "2".repeat(64),
        bytes: 20,
    }];
    let na_meta = PackMeta {
        id: "pack-na-indigenous".to_owned(),
        slug: "na-indigenous".to_owned(),
        display_name: "North American Indigenous Languages".to_owned(),
        license_summary: "CC-BY-SA-4.0".to_owned(),
    };
    write_pack_to_repo(&dir.path, &na_meta, &na_compiled, &[], &na_src).expect("write na");

    assert!(dir.path.join("packs/br-indigenous-v1.zip").is_file());
    assert!(dir.path.join("packs/na-indigenous-v1.zip").is_file());
    let merged_sources = fs::read_to_string(dir.path.join("sources.json")).expect("sources");
    assert!(merged_sources.contains("br-src") && merged_sources.contains("na-src"));
    let readme = fs::read_to_string(dir.path.join("README.md")).expect("readme");
    assert!(readme.contains("pack-br-indigenous") && readme.contains("pack-na-indigenous"));
}
