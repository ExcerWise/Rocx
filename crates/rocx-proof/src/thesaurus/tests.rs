use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use super::{
    BUNDLED_THESAURUS_LOCALES, ThesaurusIndex, ThesaurusRegistry, apply_query_casing,
    normalize_mythes_dat,
};
use crate::{
    LanguageTag, MAX_INSTALLED_DICTIONARIES, MAX_THESAURUS_BYTES, MAX_THESAURUS_RAW_IMPORT_BYTES,
    MAX_THESAURUS_SENSES, MAX_THESAURUS_SYNONYMS, ProofEngine, ProofError,
};

static THES_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = THES_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rocx-proof-thes-{label}-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn thesaurus_returns_senses_antonyms_morphology_and_preserves_casing() {
    let engine = ProofEngine::with_bundled_packs();
    assert_bundled_oncelock_counts();
    assert_english_senses_and_morphology(&engine);
    assert_multilocale_and_pack_capabilities(&engine);
}

fn assert_bundled_oncelock_counts() {
    let reg_a = ThesaurusRegistry::with_bundled_packs();
    let reg_b = ThesaurusRegistry::with_bundled_packs();
    assert_eq!(reg_a.len(), BUNDLED_THESAURUS_LOCALES.len());
    for locale in BUNDLED_THESAURUS_LOCALES {
        let a = reg_a.get(locale).expect("bundled locale present");
        let b = reg_b.get(locale).expect("bundled locale cached");
        assert!(Arc::ptr_eq(a, b), "OnceLock must share Arc for {locale}");
        let min_entries = if locale == "en" { 500 } else { 60 };
        assert!(
            a.len() >= min_entries,
            "locale {locale} has {} entries, expected >= {min_entries}",
            a.len()
        );
    }
}

fn assert_english_senses_and_morphology(engine: &ProofEngine) {
    let en_us = LanguageTag::parse("en-US");
    let fast = engine
        .lookup_thesaurus("fast", &en_us)
        .expect("fast entry found");
    assert_eq!(fast.headword, "fast");
    assert_eq!(fast.language, "en-US");
    let adj = fast
        .senses
        .iter()
        .find(|s| s.part_of_speech == "adj" && s.synonyms.iter().any(|w| w == "rapid"))
        .expect("fast adj sense");
    assert!(adj.synonyms.iter().any(|s| s == "quick"));
    assert!(adj.synonyms.iter().any(|s| s == "rapid"));
    // Antonyms are optional in MyThes. Test explicit markers with a fixed fixture.
    let fixture =
        ThesaurusIndex::from_dat_str("UTF-8\nfast|1\n(adj)|quick|slow (antonym)\n").unwrap();
    assert_eq!(
        fixture.lookup("fast", &en_us).unwrap().senses[0].antonyms,
        ["slow"]
    );
    assert!(fast.senses.iter().any(|s| s.part_of_speech == "adv"));

    let running = engine
        .lookup_thesaurus("Running", &en_us)
        .expect("Running resolves in bundled English thesaurus");
    assert!(
        running.headword == "running" || running.headword == "run",
        "unexpected headword for Running: {}",
        running.headword
    );
    assert!(
        running.senses[0]
            .synonyms
            .iter()
            .all(|s| s.chars().next().is_some_and(char::is_uppercase))
    );

    let stem_only = ThesaurusIndex::from_dat_str(
            "UTF-8\nrun|1\n(verb)|sprint|dash\nmake|1\n(verb)|create|build\nstop|1\n(verb)|halt|cease\ncarry|1\n(verb)|bear|haul\nfast|1\n(adj)|quick|rapid\nhappy|1\n(adj)|glad|joyful\n",
        )
        .expect("stem fixture parses");
    for (query, expected) in [
        ("Running", "run"),
        ("making", "make"),
        ("stopped", "stop"),
        ("carries", "carry"),
        ("fastest", "fast"),
        ("happily", "happy"),
    ] {
        let matched = stem_only.lookup(query, &en_us).expect("stem match");
        assert_eq!(matched.headword, expected, "stem for {query}");
    }

    let happy = engine
        .lookup_thesaurus("HAPPY", &en_us)
        .expect("HAPPY entry found");
    assert!(happy.senses[0].synonyms.iter().all(|s| {
        s.chars()
            .filter(|c| c.is_alphabetic())
            .all(char::is_uppercase)
    }));

    assert_eq!(apply_query_casing("fast", "quick"), "quick");
    assert_eq!(apply_query_casing("Fast", "quick"), "Quick");
    assert_eq!(apply_query_casing("FAST", "quick"), "QUICK");
    assert_eq!(apply_query_casing("", "quick"), "quick");
    assert_eq!(apply_query_casing("Fast", ""), "");
}

fn assert_multilocale_and_pack_capabilities(engine: &ProofEngine) {
    for (locale, word) in [
        ("de-DE", "schnell"),
        ("fr-FR", "rapide"),
        ("es-ES", "rápido"),
        ("en-GB", "fast"),
    ] {
        let entry = engine
            .lookup_thesaurus(word, &LanguageTag::parse(locale))
            .expect("bundled locale lookup");
        assert!(!entry.senses.is_empty());
    }
    assert!(
        engine
            .lookup_thesaurus("veloce", &LanguageTag::parse("it-IT"))
            .is_some()
    );
    assert!(
        engine
            .lookup_thesaurus("veloce", &LanguageTag::parse("ja-JP"))
            .is_none()
    );
    for pack in engine.list_dictionary_packs() {
        assert!(
            pack.has_thesaurus,
            "missing thesaurus for {}",
            pack.language
        );
    }
}

#[test]
fn thesaurus_lookup_latency_and_bomb_bounds() {
    assert_lookup_latency();
    assert_parser_bomb_and_malformed_bounds();
    assert_dir_loader_isolation_and_limits();
}

fn assert_lookup_latency() {
    let reg = ThesaurusRegistry::with_bundled_packs();
    let en = LanguageTag::parse("en-US");
    let en_index = reg.resolve(&en).expect("en index present");

    let _ = en_index.lookup("fast", &en);
    let probes = [
        "fast", "Running", "HAPPY", "making", "stopped", "carries", "good", "bad", "large", "small",
    ];
    let start = Instant::now();
    for i in 0..100 {
        let word = probes[i % probes.len()];
        assert!(en_index.lookup(word, &en).is_some());
    }
    let elapsed = start.elapsed();
    assert!(
        elapsed.as_millis() < 50,
        "100 thesaurus lookups took {:?}, expected < 50ms",
        elapsed
    );
}

fn assert_parser_bomb_and_malformed_bounds() {
    let en = LanguageTag::parse("en-US");
    let oversized = "a".repeat(MAX_THESAURUS_BYTES + 1);
    assert!(matches!(
        ThesaurusIndex::from_dat_str(&oversized),
        Err(ProofError::ResourceLimitExceeded(_))
    ));

    let mut too_many_senses = format!("word|{}\n", MAX_THESAURUS_SENSES + 1);
    for i in 0..=MAX_THESAURUS_SENSES {
        too_many_senses.push_str(&format!("(noun)|syn{i}\n"));
    }
    assert!(matches!(
        ThesaurusIndex::from_dat_str(&too_many_senses),
        Err(ProofError::ResourceLimitExceeded(_))
    ));

    let mut too_many_syns = String::from("word|1\n(noun)");
    for i in 0..=MAX_THESAURUS_SYNONYMS {
        too_many_syns.push_str(&format!("|syn{i}"));
    }
    too_many_syns.push('\n');
    assert!(matches!(
        ThesaurusIndex::from_dat_str(&too_many_syns),
        Err(ProofError::ResourceLimitExceeded(_))
    ));

    for bad in [
        "not_a_thesaurus\n",
        "fast|1|extra\n(adj)|quick\n",
        "|1\n(adj)|quick\n",
        "fast|abc\n(adj)|quick\n",
        "fast|0\n",
        "fast|2\n(adj)|quick\n",
        "fast|1\nno_pipe_here\n",
        "fast|1\n()|quick\n",
        "fast|1\n(adj)|\n",
    ] {
        assert!(matches!(
            ThesaurusIndex::from_dat_str(bad),
            Err(ProofError::InvalidDictionary(_))
        ));
    }

    assert!(ThesaurusIndex::from_dat_str("").expect("empty").is_empty());
    let alt_idx = ThesaurusIndex::from_dat_str(
        "\u{FEFF}brisk|1\n(adj)|lively|energetic|(antonym)|sluggish|lethargic\n",
    )
    .expect("BOM + section antonym marker");
    let brisk = alt_idx.lookup("brisk", &en).expect("brisk found");
    assert_eq!(brisk.senses[0].synonyms, vec!["lively", "energetic"]);
    assert_eq!(brisk.senses[0].antonyms, vec!["sluggish", "lethargic"]);
    assert!(alt_idx.lookup("   ", &en).is_none());
}

fn assert_dir_loader_isolation_and_limits() {
    let shared_dir = TempDirGuard::new("shared");
    std::fs::create_dir_all(shared_dir.path.join("nested_subdir")).expect("mkdir");
    std::fs::write(shared_dir.path.join("it-IT.aff"), "SET UTF-8\n").expect("aff");
    std::fs::write(shared_dir.path.join("it-IT.dic"), "1\nciao\n").expect("dic");
    std::fs::write(shared_dir.path.join("hyph_it_IT.pat"), "LEFTHYPHENMIN 2\n").expect("pat");
    std::fs::write(shared_dir.path.join("README.txt"), "ignore me").expect("txt");
    std::fs::write(
        shared_dir.path.join("thesaurus_it-IT.dat"),
        "UTF-8\nveloce|1\n(adj)|rapido|svelto|lento (antonym)\n",
    )
    .expect("it dat");

    let mut user_reg = ThesaurusRegistry::with_bundled_packs();
    let loaded = user_reg
        .load_user_thesauri_from_dir(&shared_dir.path)
        .expect("shared dir loads it-IT ignoring unrelated siblings and subdirs");
    assert_eq!(loaded, vec![LanguageTag::parse("it-IT")]);
    let it_entry = user_reg
        .lookup("Veloce", &LanguageTag::parse("it-IT"))
        .expect("it-IT entry available");
    assert_eq!(it_entry.senses[0].synonyms, vec!["Rapido", "Svelto"]);
    assert_eq!(it_entry.senses[0].antonyms, vec!["Lento"]);

    assert!(
        user_reg
            .remove_user_thesaurus(&LanguageTag::parse("it-IT"))
            .expect("remove user it-IT")
    );
    assert!(
        !user_reg
            .remove_user_thesaurus(&LanguageTag::parse("it-IT"))
            .expect("second remove returns false")
    );
    assert!(matches!(
        user_reg.remove_user_thesaurus(&LanguageTag::parse("en")),
        Err(ProofError::InvalidDictionary(_))
    ));

    assert_symlink_atomic_oversize_and_cap(&mut user_reg);
}

fn assert_symlink_atomic_oversize_and_cap(user_reg: &mut ThesaurusRegistry) {
    let sym_dir = TempDirGuard::new("symlink");
    let target_dir = TempDirGuard::new("symlink-target");
    let link_path = sym_dir.path.join("thesaurus_it-IT.dat");
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link_path)
            .arg(&target_dir.path)
            .status()
            .expect("mklink /J");
        assert!(status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target_dir.path, &link_path).expect("symlink");
    }
    assert!(matches!(
        user_reg.load_user_thesauri_from_dir(&sym_dir.path),
        Err(ProofError::InvalidDictionary(_))
    ));

    let atomic_dir = TempDirGuard::new("atomic");
    std::fs::write(
        atomic_dir.path.join("thesaurus_pl-PL.dat"),
        "szybki|1\n(adj)|prędki\n",
    )
    .expect("pl");
    std::fs::write(atomic_dir.path.join("thesaurus_sv-SE.dat"), "malformed\n").expect("sv");
    let mut atomic_reg = ThesaurusRegistry::empty();
    assert!(matches!(
        atomic_reg.load_user_thesauri_from_dir(&atomic_dir.path),
        Err(ProofError::InvalidDictionary(_))
    ));
    assert!(atomic_reg.is_empty());

    let big_dir = TempDirGuard::new("oversized");
    std::fs::write(
        big_dir.path.join("thesaurus_no-NO.dat"),
        vec![b'a'; MAX_THESAURUS_BYTES + 1],
    )
    .expect("write oversized");
    assert!(matches!(
        atomic_reg.load_user_thesauri_from_dir(&big_dir.path),
        Err(ProofError::ResourceLimitExceeded(_))
    ));

    let mut cap_reg = ThesaurusRegistry::empty();
    for i in 0..MAX_INSTALLED_DICTIONARIES {
        let code = format!(
            "{}{}-AA",
            char::from(b'a' + (i / 26) as u8),
            char::from(b'a' + (i % 26) as u8)
        );
        cap_reg
            .install_user_thesaurus(LanguageTag::parse(&code), "a|1\n(noun)|b\n")
            .expect("within limit");
    }
    assert!(matches!(
        cap_reg.install_user_thesaurus(LanguageTag::parse("zz-ZZ"), "a|1\n(noun)|b\n"),
        Err(ProofError::ResourceLimitExceeded(_))
    ));
}

#[test]
fn proof_engine_thesaurus_mut_override_and_missing_dir_behave_cleanly() {
    let mut engine = ProofEngine::new();
    let missing = std::env::temp_dir().join("rocx-proof-thes-missing-dir-99999");
    assert!(
        engine
            .thesaurus_mut()
            .load_user_thesauri_from_dir(&missing)
            .expect("missing dir returns empty")
            .is_empty()
    );

    let fr = LanguageTag::parse("fr-FR");
    assert!(!engine.thesaurus().is_user_installed("fr-FR"));
    engine
        .thesaurus_mut()
        .install_user_thesaurus(fr.clone(), "rapide|1\n(adj)|fulgurant\n")
        .expect("install user override");
    assert!(engine.thesaurus().is_user_installed("fr-FR"));
    assert_eq!(
        engine.thesaurus().user_installed_locales(),
        vec!["fr-FR".to_owned()]
    );
    let entry = engine
        .lookup_thesaurus("rapide", &fr)
        .expect("user override shadows bundled");
    assert_eq!(entry.senses[0].synonyms, vec!["fulgurant"]);
    assert!(engine.thesaurus().has_pack(&fr));
}

#[test]
fn normalize_mythes_dat_handles_legacy_encodings_glued_pos_and_bounds() {
    // ISO8859-1 with `-` POS, empty headword skip, glued POS `(Sinônimo)anexar`, and generic tags
    let mut iso = b"ISO8859-1\n|1\n-|skipme\nr\xE1pido|2\n(-)|veloz (generic term)|lento (antonym)\n(Sin\xF4nimo)anexar|ligar\n".to_vec();
    let normalized = normalize_mythes_dat(&iso).expect("ISO-8859-1 normalizes cleanly");
    assert!(normalized.starts_with("UTF-8\n"));
    let idx = ThesaurusIndex::from_dat_str(&normalized).expect("normalized output parses");
    let entry = idx
        .lookup("rápido", &LanguageTag::parse("es-ES"))
        .expect("rápido found");
    assert_eq!(entry.senses.len(), 2);
    assert_eq!(entry.senses[0].part_of_speech, "term");
    assert_eq!(entry.senses[0].synonyms, vec!["veloz"]);
    assert_eq!(entry.senses[0].antonyms, vec!["lento"]);
    assert_eq!(entry.senses[1].part_of_speech, "Sinônimo");
    assert_eq!(entry.senses[1].synonyms, vec!["anexar", "ligar"]);

    // Excessive senses and synonyms are capped rather than rejected
    let mut oversized_senses = format!("word|{}\n", MAX_THESAURUS_SENSES + 5);
    for i in 0..(MAX_THESAURUS_SENSES + 5) {
        oversized_senses.push_str(&format!("(noun)|syn{i}\n"));
    }
    let capped_norm =
        normalize_mythes_dat(oversized_senses.as_bytes()).expect("sense overflow capped");
    let capped_idx = ThesaurusIndex::from_dat_str(&capped_norm).expect("capped parses");
    assert_eq!(
        capped_idx
            .lookup("word", &LanguageTag::en_us())
            .unwrap()
            .senses
            .len(),
        MAX_THESAURUS_SENSES
    );

    let mut many_syns = String::from("term|1\n(noun)");
    for i in 0..(MAX_THESAURUS_SYNONYMS + 10) {
        many_syns.push_str(&format!("|item{i}"));
    }
    many_syns.push('\n');
    let capped_syns = normalize_mythes_dat(many_syns.as_bytes()).expect("syn overflow capped");
    let syns_idx = ThesaurusIndex::from_dat_str(&capped_syns).expect("capped syns parse");
    assert_eq!(
        syns_idx
            .lookup("term", &LanguageTag::en_us())
            .unwrap()
            .senses[0]
            .synonyms
            .len(),
        MAX_THESAURUS_SYNONYMS
    );

    // Raw byte limit and invalid UTF-8 / empty rejections
    iso.clear();
    assert!(matches!(
        normalize_mythes_dat(&iso),
        Err(ProofError::InvalidDictionary(_))
    ));
    assert!(matches!(
        normalize_mythes_dat(&[0xFF, 0xFE, 0xFD]),
        Err(ProofError::InvalidDictionary(_))
    ));
    let too_big = vec![b'a'; MAX_THESAURUS_RAW_IMPORT_BYTES + 1];
    assert!(matches!(
        normalize_mythes_dat(&too_big),
        Err(ProofError::ResourceLimitExceeded(_))
    ));
}
