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
    for w in [
        "nheengatu",
        "paraná",
        "ka'a",
        "g\u{0303}uaig\u{0303}ui",
        "ỹrỹ",
    ] {
        words.insert(w.to_owned());
    }
    let generated = build_and_validate_hunspell(
        &words,
        false,
        &["nheengatu", "ka'a", "ka’a", "g\u{0303}uaig\u{0303}ui"],
    )
    .expect("hunspell generation");
    assert_eq!(generated.word_count, 5);
    assert!(generated.aff.contains("SET UTF-8"));
    assert!(generated.aff.contains("ICONV ’ '"));

    let dict = HunspellDictionary::from_aff_dic_bytes(&generated.aff, &generated.dic)
        .expect("parse generated");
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
    let (sha_a, bytes_a) =
        write_dictionary_repo(&dir_a.path, &compiled, &excluded, &sources).expect("write repo a");
    let (sha_b, bytes_b) =
        write_dictionary_repo(&dir_b.path, &compiled, &excluded, &sources).expect("write repo b");
    assert_eq!(sha_a, sha_b);
    assert_eq!(bytes_a, bytes_b);
    assert!(dir_a.path.join("dictionaries/yrl-BR/yrl-BR.aff").is_file());
    assert!(
        dir_a
            .path
            .join("packs/br-indigenous-v1.manifest.json")
            .is_file()
    );
    assert!(dir_a.path.join("sources.json").is_file());
    assert!(dir_a.path.join("ATTRIBUTION.md").is_file());

    let zip_bytes = fs::read(dir_a.path.join("packs/br-indigenous-v1.zip")).expect("read zip");
    let mut archive = ZipArchive::new(std::io::Cursor::new(zip_bytes)).expect("open zip");
    let mut names = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).expect("entry");
        names.push(
            entry
                .name()
                .expect("valid utf8 zip entry name")
                .into_owned(),
        );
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

    let opts = parse_build_args(
        [
            "--out",
            "out_dir",
            "--cache",
            "cache_dir",
            "--pack",
            "na-indigenous",
        ]
        .into_iter(),
    )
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
    collect_clean_words(
        "a\u{0328}\u{0301}ł shé:kon č̓ač̓aš lakȟóta bibədaʔ :bad",
        na_latin,
        &mut latin_words,
    );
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

    let chr_gen =
        build_and_validate_hunspell_profile(&chr_words, AffixProfile::NonLatinScript, &["ᏣᎳᎩ"])
            .expect("cherokee hunspell");
    let chr_dict =
        HunspellDictionary::from_aff_dic_bytes(&chr_gen.aff, &chr_gen.dic).expect("parse chr");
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
    let nav_dict =
        HunspellDictionary::from_aff_dic_bytes(&nav_gen.aff, &nav_gen.dic).expect("parse na");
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

#[test]
fn dict_pack_cli_and_hunspell_reject_invalid_inputs() {
    use super::run_dict_pack_cli;

    assert!(run_dict_pack_cli(std::iter::empty()).is_ok());
    assert!(run_dict_pack_cli(["--help"].into_iter()).is_ok());
    assert!(run_dict_pack_cli(["unknown-sub"].into_iter()).is_err());
    assert!(parse_build_args(["--help"].into_iter()).is_err());
    assert!(parse_build_args(["--out"].into_iter()).is_err());
    assert!(parse_build_args(["--cache"].into_iter()).is_err());
    assert!(parse_build_args(["--pack"].into_iter()).is_err());
    assert_eq!(
        parse_build_args(["--pack", "br-indigenous"].into_iter())
            .unwrap()
            .pack,
        PackSelection::BrIndigenous
    );
    assert_eq!(
        parse_build_args(["--pack", "all"].into_iter())
            .unwrap()
            .pack,
        PackSelection::All
    );

    assert!(build_and_validate_hunspell(&BTreeSet::new(), false, &[]).is_err());
    let tiny: BTreeSet<String> = ["paraná".to_owned()].into_iter().collect();
    assert!(build_and_validate_hunspell(&tiny, true, &["missingword"]).is_err());
}

#[test]
fn offline_cache_seeded_sources_compile_br_and_na_targets_without_network() {
    use std::collections::BTreeMap;

    use sha2::{Digest, Sha256};

    use super::na_sources::{NaLanguageSpec, compile_na_language};
    use super::sources::{
        CHACO_COMMIT, CachedFetcher, IDS_COMMIT, LO_COMMIT, LanguageSpec,
        fetch_incubator_article_extracts, fetch_incubator_headwords, fetch_libreoffice_gug,
        fetch_ud_tokens, fetch_wiktionary_category_words, load_chaco_forms, load_ids_forms,
        push_record,
    };
    use super::{compile_libreoffice_gug, compile_target_language, print_build_summary};

    fn seed_cache(cache_dir: &std::path::Path, url: &str, content: &str) {
        let key = const_hex::encode(Sha256::digest(url.as_bytes()));
        fs::write(cache_dir.join(format!("{key}.bin")), content.as_bytes()).expect("seed cache");
    }

    let cache = TempGuard::new("offline-cache");
    let fetcher = CachedFetcher::new(&cache.path).expect("init cached fetcher");

    // Seed LibreOffice gug (.aff + .dic).
    let aff_url = format!(
        "https://raw.githubusercontent.com/LibreOffice/dictionaries/{LO_COMMIT}/gug/gug.aff"
    );
    let dic_url = format!(
        "https://raw.githubusercontent.com/LibreOffice/dictionaries/{LO_COMMIT}/gug/gug.dic"
    );
    seed_cache(&cache.path, &aff_url, "SET UTF-8\nWORDCHARS '̃\n");
    seed_cache(&cache.path, &dic_url, "2\nág\u{0303}a\nñanduti\n");
    let mut records = Vec::new();
    let (aff, dic) = fetch_libreoffice_gug(&fetcher, &mut records).expect("cached gug");
    assert!(aff.contains("SET UTF-8") && dic.contains("ñanduti"));
    let gug = compile_libreoffice_gug(&fetcher, &mut records).expect("compile gug");
    assert_eq!(gug.bcp47, "gug");
    // Duplicate push_record deduplicates by URL.
    let before_recs = records.len();
    push_record(&mut records, "dup", "dup", &aff_url, "MIT", b"x");
    assert_eq!(records.len(), before_recs);

    // Seed IDS & Chaco CLDF CSVs.
    let ids_url = format!(
        "https://raw.githubusercontent.com/intercontinental-dictionary-series/ids/{IDS_COMMIT}/cldf/forms.csv"
    );
    let chaco_url = format!(
        "https://raw.githubusercontent.com/lexibank/chacolanguages/{CHACO_COMMIT}/cldf/forms.csv"
    );
    let mut ids_csv = String::from("ID,Language_ID,Form,Value\n");
    for i in 0..320 {
        ids_csv.push_str(&format!("{i},173,abword{i},abval{i}\n"));
    }
    seed_cache(&cache.path, &ids_url, &ids_csv);
    seed_cache(
        &cache.path,
        &chaco_url,
        "ID,Language_ID,Form,Value\n1,ch1,chacoword,chacoval\n",
    );
    let ids_targets: BTreeSet<&str> = ["173"].into_iter().collect();
    let ids_map = load_ids_forms(&fetcher, &ids_targets, &mut records).expect("cached ids");
    assert!(ids_map["173"].len() >= 320);
    let chaco_targets: BTreeSet<&str> = ["ch1"].into_iter().collect();
    let chaco_map = load_chaco_forms(&fetcher, &chaco_targets, &mut records).expect("cached chaco");
    assert!(chaco_map["ch1"].contains(&"chacoword".to_owned()));
    assert!(index_cldf_forms("A,B\n1,2\n", &ids_targets).is_err());

    // Seed UD CoNLL-U, paginated Wiktionary (en & pt), Incubator Wt & Wp.
    let ud_url = "https://raw.githubusercontent.com/test/ud/deadbeef/sample.conllu";
    seed_cache(
        &cache.path,
        ud_url,
        "# sent = 1\n1\ttudword\ttudlemma\tNOUN\t_\n",
    );
    let ud_toks = fetch_ud_tokens(
        &fetcher,
        "test/ud",
        "deadbeef",
        "sample.conllu",
        &mut records,
    )
    .expect("cached ud");
    assert!(ud_toks.contains(&"tudword".to_owned()));

    let en_p1 = "https://en.wiktionary.org/w/api.php?action=query&list=categorymembers&cmtitle=Category%3ATest%20lemmas&cmnamespace=0&cmlimit=500&format=json";
    let en_p2 = "https://en.wiktionary.org/w/api.php?action=query&list=categorymembers&cmtitle=Category%3ATest%20lemmas&cmnamespace=0&cmlimit=500&format=json&cmcontinue=page2";
    seed_cache(
        &cache.path,
        en_p1,
        r#"{"query":{"categorymembers":[{"title":"enwiktone"},{"title":"Skip/languages list"}]},"continue":{"cmcontinue":"page2"}}"#,
    );
    seed_cache(
        &cache.path,
        en_p2,
        r#"{"query":{"categorymembers":[{"title":"enwikttwo"}]}}"#,
    );
    let pt_p1 = "https://pt.wiktionary.org/w/api.php?action=query&list=categorymembers&cmtitle=Categoria%3ATeste&cmnamespace=0&cmlimit=500&format=json";
    seed_cache(
        &cache.path,
        pt_p1,
        r#"{"query":{"categorymembers":[{"title":"ptwiktone"}]}}"#,
    );
    let wt_p1 = "https://incubator.wikimedia.org/w/api.php?action=query&list=allpages&apprefix=Wt%2Ftst%2F&aplimit=500&format=json";
    let wt_p2 = "https://incubator.wikimedia.org/w/api.php?action=query&list=allpages&apprefix=Wt%2Ftst%2F&aplimit=500&format=json&apcontinue=wt2";
    seed_cache(
        &cache.path,
        wt_p1,
        r#"{"query":{"allpages":[{"title":"Wt/tst/incwordone"},{"title":"Wt/tst/Bad:Skip"}]},"continue":{"apcontinue":"wt2"}}"#,
    );
    seed_cache(
        &cache.path,
        wt_p2,
        r#"{"query":{"allpages":[{"title":"Wt/tst/incwordtwo"}]}}"#,
    );
    let wp_p1 = "https://incubator.wikimedia.org/w/api.php?action=query&generator=allpages&gapprefix=Wp%2Ftst%2F&gaplimit=50&prop=revisions&rvprop=content&rvslots=main&format=json";
    seed_cache(
        &cache.path,
        wp_p1,
        r##"{"query":{"pages":{"1":{"title":"Wp/tst/Main","revisions":[{"slots":{"main":{"*":"'''artwordone''' [[Wp/tst/Sub|artwordtwo]]"}}}]},"2":{"title":"Wp/tst/Redir","revisions":[{"slots":{"main":{"*":"#REDIRECT [[Main]]"}}}]},"3":{"title":"Wp/tst/Cat:Skip","revisions":[{"slots":{"main":{"*":"skipped"}}}]}}}}"##,
    );

    let mut w = BTreeSet::new();
    assert_eq!(
        fetch_wiktionary_category_words(
            &fetcher,
            "en.wiktionary.org",
            "Category:Test lemmas",
            CleanPolicy::default(),
            &mut w
        )
        .expect("en wikt"),
        2
    );
    assert_eq!(
        fetch_incubator_headwords(&fetcher, "Wt/tst/", CleanPolicy::default(), &mut w).expect("wt"),
        2
    );
    assert_eq!(
        fetch_incubator_article_extracts(&fetcher, "Wp/tst/", CleanPolicy::default(), &mut w)
            .expect("wp"),
        1
    );

    // Compile full BR target spec (>= 300 words via IDS + all source types) and an excluded spec (< 300).
    let mut big_ids = BTreeMap::new();
    let alpha_words: Vec<String> = (0..310)
        .map(|i| {
            let a = (b'a' + (i / 26) as u8) as char;
            let b = (b'a' + (i % 26) as u8) as char;
            format!("parana{a}{b}")
        })
        .collect();
    big_ids.insert("173".to_owned(), alpha_words.clone());

    let br_spec = LanguageSpec {
        bcp47: "tst-BR",
        display_name: "Test BR",
        native_name: "Test BR",
        family: "Test",
        policy: CleanPolicy::default(),
        sample_checks: &["paranaaa", "tudword"],
        ud_conllu: Some(("test/ud", "deadbeef", "sample.conllu")),
        en_wikt_cats: &["Category:Test lemmas"],
        pt_wikt_cats: &["Categoria:Teste"],
        incubator_wt_prefix: Some("Wt/tst/"),
        incubator_wp_prefix: Some("Wp/tst/"),
        ids_lang_id: Some("173"),
        chaco_lang_id: Some("ch1"),
    };
    let br_dict = compile_target_language(&br_spec, &fetcher, &big_ids, &chaco_map, &mut records)
        .expect("compile br")
        .expect("br included");
    assert!(br_dict.word_count >= 310);

    let small_br_spec = LanguageSpec {
        ids_lang_id: None,
        chaco_lang_id: None,
        en_wikt_cats: &[],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ud_conllu: None,
        sample_checks: &[],
        ..br_spec
    };
    assert!(
        compile_target_language(&small_br_spec, &fetcher, &big_ids, &chaco_map, &mut records)
            .expect("compile small br")
            .is_err()
    );

    print_build_summary(
        "br-indigenous-v1",
        &cache.path,
        &[br_dict],
        &[("tiny-BR".to_owned(), 12)],
        "abc",
        2048,
    );

    // Seed NA .lexc + unimorph and compile NA target language (both included and excluded).
    let lexc_url = "https://raw.githubusercontent.com/test/lexc/deadbeef/nouns.lexc";
    seed_cache(&cache.path, lexc_url, "LEXICON Nouns\nlexcstem Noun ;\n");
    let unimorph_url = "https://raw.githubusercontent.com/test/uni/deadbeef/forms";
    seed_cache(&cache.path, unimorph_url, "unistem\tunival\tN\n");
    static TEST_LEXC: &[(&str, &str, &str, &str, &str)] =
        &[("t-lexc", "test/lexc", "deadbeef", "nouns.lexc", "GPL-3.0")];
    let na_spec = NaLanguageSpec {
        bcp47: "tst-US",
        display_name: "Test NA",
        native_name: "Test NA",
        family: "Test",
        policy: CleanPolicy::default(),
        affix_profile: AffixProfile::NorthAmericanLatin {
            include_saltillo_wordchar: false,
            include_medial_colon: false,
        },
        sample_checks: &["paranaaa", "lexcstem", "unistem"],
        lexc_sources: TEST_LEXC,
        ud_conllu: Some(("test/ud", "deadbeef", "sample.conllu")),
        unimorph: Some(("test/uni", "deadbeef", "forms", "CC-BY-SA-3.0")),
        en_wikt_cats: &["Category:Test lemmas"],
        ids_lang_id: Some("173"),
    };
    let na_dict = compile_na_language(
        &na_spec,
        &fetcher,
        &big_ids,
        &mut records,
        classify_lexicon_tier,
    )
    .expect("compile na")
    .expect("na included");
    assert!(na_dict.word_count >= 310);

    let small_na_spec = NaLanguageSpec {
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[],
        ids_lang_id: None,
        sample_checks: &[],
        ..na_spec
    };
    assert!(
        compile_na_language(
            &small_na_spec,
            &fetcher,
            &big_ids,
            &mut records,
            classify_lexicon_tier
        )
        .expect("compile small na")
        .is_err()
    );
}

#[test]
fn normalize_csv_lexc_nfc_wikitext_and_orthographic_edge_cases() {
    use super::normalize::{
        CleanPolicy, collect_clean_words, extract_lexc_stems, extract_unimorph_forms,
        is_valid_orthographic_word, normalize_latin_nfc, parse_csv_records, strip_wikitext_markup,
    };

    // CSV: UTF-8 BOM, CRLF, escaped quotes, blank line, and unterminated quote error.
    let rows = parse_csv_records("\u{FEFF}a,b\r\n\r\n\"x\"\"y\",z\r\n").expect("csv ok");
    assert_eq!(rows, vec![vec!["a", "b"], vec!["x\"y", "z"]]);
    assert!(parse_csv_records("\"unterminated").is_err());

    // LEXC: skip Root/Punctuation/Multichar_Symbols/Definitions, keep escaped chars & strip glosses.
    let lexc = concat!(
        "Multichar_Symbols +N\n",
        "Definitions V = a ;\n",
        "LEXICON Root\nIgnored Noun ;\n",
        "LEXICON Punctuation\n! comment\n. # ;\n",
        "LEXICON Nouns\n",
        "stem%!:lower%:stem Noun \"gloss\" ; ! trailing comment\n",
        "0:zero Noun ;\n",
        "xxxbad Noun ;\n",
        "num123 Noun ;\n",
        "goodstem Noun ;\n",
    );
    let stems = extract_lexc_stems(lexc);
    assert!(stems.contains(&"lower:stem".to_owned()));
    assert!(stems.contains(&"goodstem".to_owned()));
    assert!(
        !stems
            .iter()
            .any(|s| s.contains("Ignored") || s.contains("num123"))
    );

    // UniMorph: skip comments and blanks.
    assert_eq!(
        extract_unimorph_forms("# comment\n\nlemma\tform\tN\n"),
        vec!["lemma", "form"]
    );

    // NFC composition across all supported combining sequences (both cases).
    let nfd = concat!(
        "a\u{0300}a\u{0301}a\u{0302}a\u{0303}a\u{0304}a\u{0308}a\u{0328}",
        "A\u{0300}A\u{0301}A\u{0302}A\u{0303}A\u{0304}A\u{0308}A\u{0328}",
        "c\u{030C}C\u{030C}c\u{0327}C\u{0327}",
        "e\u{0300}e\u{0301}e\u{0302}e\u{0303}e\u{0304}e\u{0308}e\u{0328}",
        "E\u{0300}E\u{0301}E\u{0302}E\u{0303}E\u{0304}E\u{0308}E\u{0328}",
        "g\u{030C}G\u{030C}h\u{030C}H\u{030C}",
        "i\u{0300}i\u{0301}i\u{0302}i\u{0303}i\u{0304}i\u{0308}i\u{0328}",
        "I\u{0300}I\u{0301}I\u{0302}I\u{0303}I\u{0304}I\u{0308}I\u{0328}",
        "n\u{0303}N\u{0303}",
        "o\u{0300}o\u{0301}o\u{0302}o\u{0303}o\u{0304}o\u{0308}o\u{0328}",
        "O\u{0300}O\u{0301}O\u{0302}O\u{0303}O\u{0304}O\u{0308}O\u{0328}",
        "s\u{030C}S\u{030C}z\u{030C}Z\u{030C}",
        "u\u{0300}u\u{0301}u\u{0302}u\u{0303}u\u{0304}u\u{0308}",
        "U\u{0300}U\u{0301}U\u{0302}U\u{0303}U\u{0304}U\u{0308}",
        "y\u{0301}y\u{0303}y\u{0308}Y\u{0301}Y\u{0303}",
    );
    let nfc = normalize_latin_nfc(nfd);
    assert!(
        nfc.contains("àáâãāäą")
            && nfc.contains("čČçÇ")
            && nfc.contains("ǧǦȟȞ")
            && nfc.contains("šŠžŽ")
    );

    // Wikitext stripping: nested templates, tables, XML tags, categories, Wp/ prefix, unclosed [[.
    let wiki = "{{outer {{inner}}}}\n{| class=\"w\"\n|-\n! style=\"x\"|Hdr\n| style=\"y\"|Cell\n|}\n<b>Bold</b> [[Category:X]] [[Wp/tst/Page]] [[unclosed";
    let plain = strip_wikitext_markup(wiki);
    assert!(
        plain.contains("Hdr")
            && plain.contains("Cell")
            && plain.contains("Bold")
            && plain.contains("Page")
    );
    assert!(!plain.contains("Category"));

    // Word validation & clean-word policies.
    let ext_policy = CleanPolicy {
        allow_extended_latin: true,
        allow_medial_colon: true,
        allow_saltillo_glottal: true,
        ..CleanPolicy::default()
    };
    assert!(is_valid_orthographic_word("shé:kon", ext_policy));
    assert!(is_valid_orthographic_word("ʔaƛ", ext_policy));
    assert!(!is_valid_orthographic_word(
        "https://example.com",
        ext_policy
    ));
    assert!(!is_valid_orthographic_word("-leading", ext_policy));
    assert!(!is_valid_orthographic_word(":leading", ext_policy));
    assert!(!is_valid_orthographic_word(&"a".repeat(65), ext_policy));
    let mut words = BTreeSet::new();
    collect_clean_words(
        "(gloss) [ipa] *proto key=val 'a shé:kon-word",
        ext_policy,
        &mut words,
    );
    assert!(words.contains("shé:kon-word") && words.contains("shé:kon") && words.contains("word"));
}
