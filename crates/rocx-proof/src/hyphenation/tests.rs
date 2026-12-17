use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{BUNDLED_HYPHEN_LOCALES, HyphenationWordOptions, HyphenatorRegistry, LiangHyphenator};
use crate::{
    LanguageTag, MAX_HYPHEN_PATTERNS_BYTES, MAX_HYPHEN_WORD_CHARS, MAX_INSTALLED_DICTIONARIES,
    ProofEngine, ProofError,
};

static HYPH_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = HYPH_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rocx-proof-hyph-{label}-{}-{seq}",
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

fn split_parts(word: &str, splits: &[usize]) -> Vec<String> {
    let mut out = Vec::new();
    let mut prev = 0;
    for &idx in splits {
        assert!(idx > prev && idx < word.len());
        assert!(word.is_char_boundary(idx));
        out.push(word[prev..idx].to_owned());
        prev = idx;
    }
    out.push(word[prev..].to_owned());
    out
}

fn assert_bundled_locales_split(registry_a: &HyphenatorRegistry, opts: HyphenationWordOptions) {
    let registry_b = HyphenatorRegistry::with_bundled_packs();
    assert_eq!(registry_a.len(), BUNDLED_HYPHEN_LOCALES.len());
    assert!(!registry_a.is_empty());

    for locale in BUNDLED_HYPHEN_LOCALES {
        let a = registry_a.get(locale).expect("bundled locale present");
        let b = registry_b.get(locale).expect("bundled locale cached");
        assert!(Arc::ptr_eq(a, b), "OnceLock must share Arc for {locale}");
        assert_eq!(a.left_hyphen_min(), Some(2));
        assert_eq!(a.right_hyphen_min(), Some(2));
    }

    let samples = [
        ("en-US", "documentation"),
        ("en-GB", "organisation"),
        ("de-DE", "Donaudampfschifffahrt"),
        ("de-DE", "Bundesrepublik"),
        ("de-DE", "Übersetzung"),
        ("fr-FR", "développement"),
        ("es-ES", "documentación"),
        ("it-IT", "documentazione"),
        ("pt-BR", "documentação"),
        ("nl-NL", "verantwoordelijkheid"),
    ];

    for (locale, word) in samples {
        let tag = LanguageTag::parse(locale);
        let hyph = registry_a
            .resolve(&tag)
            .expect("bundled hyphenator resolved");
        let splits = hyph.hyphenate_word(word, opts);
        assert!(
            !splits.is_empty(),
            "expected hyphenation points for {locale} '{word}'"
        );
        let parts = split_parts(word, &splits);
        assert!(parts.len() >= 2);
        assert_eq!(parts.concat(), word);
    }

    let de_de = registry_a
        .resolve(&LanguageTag::parse("de-DE"))
        .expect("de-DE");
    let donau_parts = split_parts(
        "Donaudampfschifffahrt",
        &de_de.hyphenate_word("Donaudampfschifffahrt", opts),
    );
    assert!(
        donau_parts.contains(&"Schiff".to_owned()) || donau_parts.contains(&"schiff".to_owned()),
        "expected Schiff-fahrt boundary in {donau_parts:?}"
    );
    let bundes_parts = split_parts(
        "Bundesrepublik",
        &de_de.hyphenate_word("Bundesrepublik", opts),
    );
    assert!(
        bundes_parts.len() >= 3,
        "expected >=3 syllables in {bundes_parts:?}"
    );
}

fn assert_caps_mins_and_skip_tokens(en_us: &LiangHyphenator, opts: HyphenationWordOptions) {
    assert!(en_us.hyphenate_word("HYPHENATION", opts).is_empty());
    assert!(
        !en_us
            .hyphenate_word(
                "HYPHENATION",
                HyphenationWordOptions {
                    hyphenate_caps: true,
                    ..opts
                }
            )
            .is_empty()
    );
    assert!(!en_us.hyphenate_word("Hyphenation", opts).is_empty());

    assert!(en_us.hyphenate_word("", opts).is_empty());
    assert!(en_us.hyphenate_word("able", opts).is_empty());
    assert!(
        en_us
            .hyphenate_word("https://example.com/documentation", opts)
            .is_empty()
    );
    assert!(en_us.hyphenate_word("user@example.com", opts).is_empty());
    assert!(en_us.hyphenate_word("1234567890", opts).is_empty());
    assert!(en_us.hyphenate_word("0xdeadbeef12", opts).is_empty());

    let strict_mins = HyphenationWordOptions {
        min_word_length: 5,
        min_leading_chars: 4,
        min_trailing_chars: 4,
        hyphenate_caps: false,
    };
    for idx in en_us.hyphenate_word("documentation", strict_mins) {
        assert!(
            "documentation"[..idx].chars().count() >= 4,
            "min_leading_chars violated at {idx}"
        );
        assert!(
            "documentation"[idx..].chars().count() >= 4,
            "min_trailing_chars violated at {idx}"
        );
    }
}

fn assert_explicit_hyphens_and_exceptions(en_us: &LiangHyphenator, opts: HyphenationWordOptions) {
    let shy_word = "hy\u{00AD}phenation";
    let shy_splits = en_us.hyphenate_word(shy_word, opts);
    assert!(shy_splits.contains(&4));
    assert!(!shy_splits.contains(&2));
    assert_eq!(split_parts(shy_word, &shy_splits).concat(), shy_word);

    let dash_word = "well-documented";
    let dash_splits = en_us.hyphenate_word(dash_word, opts);
    assert!(dash_splits.contains(&5));
    assert!(!dash_splits.contains(&4));
    assert_eq!(split_parts(dash_word, &dash_splits).concat(), dash_word);

    assert!(!en_us.hyphenate_word("-documentation", opts).contains(&1));
    assert!(!en_us.hyphenate_word("documentation-", opts).contains(&13));

    let custom_pat = r#"
% comment
# hash comment
LEFTHYPHENMIN 2
RIGHTHYPHENMIN 2
\patterns{
ma4n
m4a
1sc
}
\hyphenation{
man-u-script
}
"#;
    let custom_hyph = LiangHyphenator::from_pattern_str(custom_pat).expect("parse custom pat");
    assert_eq!(custom_hyph.hyphenate_word("manuscript", opts), vec![3, 4]);

    let plain_pat = "UTF-8\nLEFTHYPHENMIN 3\nRIGHTHYPHENMIN 3\na1b\nman-u-script\n";
    let plain_hyph = LiangHyphenator::from_pattern_str(plain_pat).expect("plain pat");
    assert_eq!(plain_hyph.left_hyphen_min(), Some(3));
    assert_eq!(plain_hyph.right_hyphen_min(), Some(3));
    assert_eq!(plain_hyph.hyphenate_word("manuscript", opts), vec![3, 4]);
}

fn assert_fallback_and_engine_integration() {
    let mut engine = ProofEngine::with_bundled_packs();
    assert!(engine.hyphenators().has_pack(&LanguageTag::parse("en-AU")));
    assert!(
        engine
            .hyphenator_for(&LanguageTag::parse("en-AU"))
            .is_some()
    );
    assert!(
        engine
            .hyphenator_for(&LanguageTag::parse("de-AT"))
            .is_some()
    );
    assert!(
        engine
            .hyphenator_for(&LanguageTag::parse("ja-JP"))
            .is_none()
    );

    let packs = engine.list_dictionary_packs();
    for pack in packs {
        assert_eq!(
            pack.has_hyphenation,
            engine
                .hyphenator_for(&LanguageTag::parse(&pack.language))
                .is_some()
        );
    }

    assert!(
        engine
            .hyphenators_mut()
            .remove_user_pattern(&LanguageTag::parse("en-US"))
            .is_err()
    );
    engine
        .hyphenators_mut()
        .install_user_pattern(LanguageTag::parse("en-US"), "cu1s\n")
        .expect("install user override");
    assert!(
        engine
            .hyphenators_mut()
            .remove_user_pattern(&LanguageTag::parse("en-US"))
            .expect("remove user override")
    );
}

#[test]
fn liang_hyphenator_splits_eight_bundled_locales_respecting_caps_and_char_mins() {
    let registry = HyphenatorRegistry::with_bundled_packs();
    let opts = HyphenationWordOptions {
        min_word_length: 5,
        min_leading_chars: 2,
        min_trailing_chars: 2,
        hyphenate_caps: false,
    };
    assert_bundled_locales_split(&registry, opts);

    let en_us = registry
        .resolve(&LanguageTag::parse("en-US"))
        .expect("en-US");
    assert_caps_mins_and_skip_tokens(en_us, opts);
    assert_explicit_hyphens_and_exceptions(en_us, opts);
    assert_fallback_and_engine_integration();
}

#[test]
fn hyphenation_loader_rejects_oversized_and_symlinked_pattern_files() {
    let oversized = "a1b\n".repeat((MAX_HYPHEN_PATTERNS_BYTES / 4) + 16);
    assert!(matches!(
        LiangHyphenator::from_pattern_str(&oversized),
        Err(ProofError::ResourceLimitExceeded(_))
    ));

    let hyph = HyphenatorRegistry::with_bundled_packs();
    let en_us = hyph
        .resolve(&LanguageTag::parse("en-US"))
        .expect("en-US present");
    let long_word = "a".repeat(MAX_HYPHEN_WORD_CHARS + 1);
    assert!(
        en_us
            .hyphenate_word(&long_word, HyphenationWordOptions::default())
            .is_empty()
    );

    let dir = TempDirGuard::new("mixed-and-valid");
    std::fs::write(dir.path.join("en-US.aff"), "SET UTF-8\n").expect("aff");
    std::fs::write(dir.path.join("en-US.dic"), "1\nhello\n").expect("dic");
    std::fs::write(dir.path.join("thesaurus_en_US.dat"), "UTF-8\n").expect("dat");
    std::fs::write(dir.path.join("hyph_sv_SE.pat"), "UTF-8\nhe1j\n").expect("pat");

    let mut user_reg = HyphenatorRegistry::empty();
    let loaded = user_reg
        .load_user_patterns_from_dir(&dir.path)
        .expect("unrelated aff/dic/dat ignored while hyph_sv_SE.pat loads");
    assert_eq!(loaded, vec![LanguageTag::parse("sv-SE")]);
    assert!(user_reg.has_pack(&LanguageTag::parse("sv-SE")));

    // Missing directory returns empty Ok.
    let missing = std::env::temp_dir().join("rocx-proof-missing-hyph-dir-99999");
    assert!(
        user_reg
            .load_user_patterns_from_dir(&missing)
            .expect("missing dir")
            .is_empty()
    );

    // Oversized file in dir is rejected atomically.
    let big_dir = TempDirGuard::new("oversized-file");
    std::fs::write(big_dir.path.join("hyph_da_DK.pat"), "UTF-8\nhe1j\n").expect("valid pat");
    std::fs::write(
        big_dir.path.join("hyph_fi_FI.pat"),
        vec![b'a'; MAX_HYPHEN_PATTERNS_BYTES + 1],
    )
    .expect("oversized pat");
    assert!(matches!(
        user_reg.load_user_patterns_from_dir(&big_dir.path),
        Err(ProofError::ResourceLimitExceeded(_))
    ));
    assert!(!user_reg.has_pack(&LanguageTag::parse("da-DK")));

    // Invalid UTF-8 and invalid BCP-47 tags are rejected atomically.
    let bad_utf8 = TempDirGuard::new("bad-utf8");
    std::fs::write(bad_utf8.path.join("hyph_fi_FI.dic"), [0xff, 0xfe]).expect("bad utf8");
    assert!(matches!(
        user_reg.load_user_patterns_from_dir(&bad_utf8.path),
        Err(ProofError::InvalidDictionary(_))
    ));

    let bad_tag = TempDirGuard::new("bad-tag");
    std::fs::write(bad_tag.path.join("hyph_not_valid_tag.pat"), "a1b\n").expect("bad tag");
    assert!(matches!(
        user_reg.load_user_patterns_from_dir(&bad_tag.path),
        Err(ProofError::InvalidDictionary(_))
    ));

    // Symlinked hyph_*.pat (or junction) is rejected.
    let sym_dir = TempDirGuard::new("symlink-pat");
    let target_dir = TempDirGuard::new("symlink-target");
    let target_file = target_dir.path.join("hyph_nb_NO.pat");
    std::fs::write(&target_file, "UTF-8\nhe1j\n").expect("target pat");
    let link_file = sym_dir.path.join("hyph_nb_NO.pat");
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_file(&target_file, &link_file).is_err() {
            let junction = sym_dir.path.join("linked_dir");
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junction)
                .arg(&target_dir.path)
                .status()
                .expect("mklink /J");
            assert!(status.success());
        }
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target_file, &link_file).expect("symlink");
    }
    assert!(matches!(
        user_reg.load_user_patterns_from_dir(&sym_dir.path),
        Err(ProofError::InvalidDictionary(_))
    ));

    // Enforce MAX_INSTALLED_DICTIONARIES cap.
    let mut capped = HyphenatorRegistry::empty();
    for i in 0..MAX_INSTALLED_DICTIONARIES {
        let code = format!(
            "{}{}-AA",
            char::from(b'a' + (i / 26) as u8),
            char::from(b'a' + (i % 26) as u8)
        );
        capped
            .install_user_pattern(LanguageTag::parse(&code), "a1b\n")
            .expect("within limit");
    }
    assert!(matches!(
        capped.install_user_pattern(LanguageTag::parse("zz-ZZ"), "a1b\n"),
        Err(ProofError::ResourceLimitExceeded(_))
    ));
}

#[test]
fn pattern_parser_rejects_malformed_syntax_and_handles_unicode_expansion() {
    assert!(LiangHyphenator::from_pattern_str("\\patterns{\na1b\n").is_err());
    assert!(LiangHyphenator::from_pattern_str("a1b}").is_err());
    assert!(LiangHyphenator::from_pattern_str("a12b").is_err());
    assert!(LiangHyphenator::from_pattern_str("a.b").is_err());
    assert!(LiangHyphenator::from_pattern_str("..").is_err());
    assert!(LiangHyphenator::from_pattern_str("LEFTHYPHENMIN 0").is_err());
    assert!(LiangHyphenator::from_pattern_str("\\hyphenation{\n--bad\n}").is_err());
    assert!(LiangHyphenator::from_pattern_str("\\hyphenation{\na--b\n}").is_err());

    // Turkish dotted capital 'İ' expands to 2 chars under to_lowercase(); splits must remain char boundaries.
    let hyph = LiangHyphenator::from_pattern_str("i1s\nt1a\n").expect("valid patterns");
    let word = "İstanbul";
    let splits = hyph.hyphenate_word(word, HyphenationWordOptions::default());
    for idx in splits {
        assert!(word.is_char_boundary(idx));
    }

    // Exception containing case-expanding 'İ' must resolve via boundary_map into original UTF-8 bytes.
    let exc_hyph =
        LiangHyphenator::from_pattern_str("\\hyphenation{\nİstan-bul\n}\n").expect("exc");
    let exc_splits = exc_hyph.hyphenate_word("İstanbul", HyphenationWordOptions::default());
    assert_eq!(split_parts("İstanbul", &exc_splits), vec!["İstan", "bul"]);
}

#[test]
fn registry_fingerprint_tracks_same_count_user_overrides_and_removals() {
    let mut reg = HyphenatorRegistry::with_bundled_packs();
    let bundled_fp = reg.fingerprint();
    let bundled_len = reg.len();
    assert_eq!(
        bundled_fp,
        HyphenatorRegistry::with_bundled_packs().fingerprint()
    );

    reg.install_user_pattern(
        LanguageTag::parse("en-US"),
        "\\hyphenation{in-ternationalization}\n",
    )
    .expect("override en-US");
    assert_eq!(reg.len(), bundled_len);
    let overridden_fp = reg.fingerprint();
    assert_ne!(overridden_fp, bundled_fp);

    // Replacing same locale with another distinct pattern pack must also change fingerprint.
    reg.install_user_pattern(
        LanguageTag::parse("en-US"),
        "\\hyphenation{inter-nationalization}\n",
    )
    .expect("replace en-US override");
    assert_ne!(reg.fingerprint(), overridden_fp);

    // Reverting restores exact bundled fingerprint.
    assert!(
        reg.remove_user_pattern(&LanguageTag::parse("en-US"))
            .expect("remove")
    );
    assert_eq!(reg.fingerprint(), bundled_fp);
}

#[test]
fn load_user_patterns_from_dir_ignores_regular_subdirs_and_non_pattern_files() {
    let dir = TempDirGuard::new("coexist-subdir");
    std::fs::create_dir_all(dir.path.join("notes_subdir/nested")).expect("mkdir nested");
    std::fs::write(dir.path.join("README.txt"), "notes").expect("readme");
    std::fs::write(dir.path.join("sv-SE.aff"), "SET UTF-8\n").expect("aff");
    std::fs::write(dir.path.join("hyph_sv-SE.pat"), "UTF-8\nhä1s\n").expect("sv pat");

    let mut user_reg = HyphenatorRegistry::empty();
    let loaded = user_reg
        .load_user_patterns_from_dir(&dir.path)
        .expect("regular subdirectories and non-hyph files must be ignored");
    assert_eq!(loaded, vec![LanguageTag::parse("sv-SE")]);
    assert!(user_reg.has_pack(&LanguageTag::parse("sv-SE")));

    // Directory masquerading as hyph_*.pat must still be rejected.
    let bad_dir = TempDirGuard::new("hyph-dir-entry");
    std::fs::create_dir_all(bad_dir.path.join("hyph_en-US.pat")).expect("mkdir hyph dir");
    assert!(matches!(
        user_reg.load_user_patterns_from_dir(&bad_dir.path),
        Err(ProofError::InvalidDictionary(_))
    ));
}
