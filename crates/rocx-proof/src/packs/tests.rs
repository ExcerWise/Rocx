use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::DictionaryPackSource;

use super::{BUNDLED_SPELL_LOCALES, DictionaryRegistry};
use crate::{LanguageTag, MAX_DICTIONARY_BYTES, MAX_INSTALLED_DICTIONARIES, ProofError};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rocx-proof-packs-{label}-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn bundled_eu_packs_share_cached_instances() {
    let reg_a = DictionaryRegistry::with_bundled_packs();
    let reg_b = DictionaryRegistry::with_bundled_packs();

    assert_eq!(reg_a.len(), BUNDLED_SPELL_LOCALES.len());
    assert!(!reg_a.is_empty());

    for locale in BUNDLED_SPELL_LOCALES {
        let dict_a = reg_a.get(locale).expect("bundled locale present");
        let dict_b = reg_b.get(locale).expect("bundled locale present in second");
        assert!(
            Arc::ptr_eq(dict_a, dict_b),
            "OnceLock must reuse Arc for {locale}"
        );
        assert!(dict_a.word_count() > 100);
    }

    let listed = reg_a.list_packs_with_capabilities(|lang| (lang == "en-US", lang == "de-DE"));
    assert_eq!(listed.len(), 26);
    let en_us = listed
        .iter()
        .find(|p| p.language == "en-US")
        .expect("en-US listed");
    assert!(en_us.has_hyphenation);
    assert!(!en_us.has_thesaurus);
    assert_eq!(en_us.source, DictionaryPackSource::Bundled);
}

#[test]
fn safe_directory_loader_loads_sorted_packs_and_skips_missing_dir() {
    let mut reg = DictionaryRegistry::empty();
    assert!(reg.is_empty());

    let missing_dir = std::env::temp_dir().join("rocx-proof-definitely-missing-dir-12345");
    assert!(
        reg.load_user_packs_from_dir(&missing_dir)
            .expect("missing dir returns empty")
            .is_empty()
    );

    let valid_dir = TempDirGuard::new("valid");
    std::fs::write(valid_dir.path.join("sv-SE.aff"), "SET UTF-8\n").expect("write sv aff");
    std::fs::write(valid_dir.path.join("sv-SE.dic"), "1\nhej\n").expect("write sv dic");
    std::fs::write(valid_dir.path.join("da_DK.aff"), "SET UTF-8\n").expect("write da aff");
    std::fs::write(valid_dir.path.join("da_DK.dic"), "1\nhej\n").expect("write da dic");
    std::fs::write(valid_dir.path.join("README.txt"), "ignored").expect("write readme");

    let loaded = reg
        .load_user_packs_from_dir(&valid_dir.path)
        .expect("valid dir loads");
    let tags: Vec<&str> = loaded.iter().map(|p| p.language.as_str()).collect();
    assert_eq!(tags, vec!["da-DK", "sv-SE"]);
    assert_eq!(reg.len(), 2);

    let ext_dir = TempDirGuard::new("ext-bcp47");
    std::fs::write(ext_dir.path.join("sr-Latn-RS.aff"), "SET UTF-8\n").expect("sr aff");
    std::fs::write(ext_dir.path.join("sr-Latn-RS.dic"), "1\nzdravo\n").expect("sr dic");
    std::fs::write(ext_dir.path.join("es-419.aff"), "SET UTF-8\n").expect("es-419 aff");
    std::fs::write(ext_dir.path.join("es-419.dic"), "1\nhola\n").expect("es-419 dic");
    let ext_loaded = reg
        .load_user_packs_from_dir(&ext_dir.path)
        .expect("extended bcp47 tags load");
    assert_eq!(ext_loaded.len(), 2);
}

#[test]
fn safe_directory_loader_rejects_symlinks_non_regular_utf8_and_unpaired() {
    let mut reg = DictionaryRegistry::empty();

    let utf8_dir = TempDirGuard::new("bad-utf8");
    std::fs::write(utf8_dir.path.join("fi-FI.aff"), "SET UTF-8\n").expect("write fi aff");
    std::fs::write(utf8_dir.path.join("fi-FI.dic"), [0xff, 0xfe, 0xfd]).expect("write bad dic");
    assert!(matches!(
        reg.load_user_packs_from_dir(&utf8_dir.path),
        Err(ProofError::InvalidDictionary(_))
    ));

    let subdir_dir = TempDirGuard::new("subdir");
    std::fs::create_dir_all(subdir_dir.path.join("nested")).expect("create nested dir");
    assert!(
        reg.load_user_packs_from_dir(&subdir_dir.path)
            .expect("unrelated subdir ignored")
            .is_empty()
    );
    std::fs::create_dir_all(subdir_dir.path.join("fr-FR.dic")).expect("create fake dic dir");
    assert!(matches!(
        reg.load_user_packs_from_dir(&subdir_dir.path),
        Err(ProofError::InvalidDictionary(_))
    ));

    let unpaired_dir = TempDirGuard::new("unpaired");
    std::fs::write(unpaired_dir.path.join("pl-PL.dic"), "1\ncześć\n").expect("write pl dic");
    assert!(matches!(
        reg.load_user_packs_from_dir(&unpaired_dir.path),
        Err(ProofError::InvalidDictionary(_))
    ));

    let bad_tag_dir = TempDirGuard::new("bad-tag");
    std::fs::write(bad_tag_dir.path.join("not_a_tag.aff"), "SET UTF-8\n").expect("aff");
    std::fs::write(bad_tag_dir.path.join("not_a_tag.dic"), "1\nfoo\n").expect("dic");
    assert!(matches!(
        reg.load_user_packs_from_dir(&bad_tag_dir.path),
        Err(ProofError::InvalidDictionary(_))
    ));

    let dup_dir = TempDirGuard::new("dup-tag");
    std::fs::write(dup_dir.path.join("da-DK.aff"), "SET UTF-8\n").expect("da-DK aff");
    std::fs::write(dup_dir.path.join("da-DK.dic"), "1\nhej\n").expect("da-DK dic");
    std::fs::write(dup_dir.path.join("da_DK.aff"), "SET UTF-8\n").expect("da_DK aff");
    std::fs::write(dup_dir.path.join("da_DK.dic"), "1\nhej\n").expect("da_DK dic");
    assert!(matches!(
        reg.load_user_packs_from_dir(&dup_dir.path),
        Err(ProofError::InvalidDictionary(_))
    ));

    let sym_dir = TempDirGuard::new("symlink");
    let target_dir = TempDirGuard::new("symlink-target");
    let link_path = sym_dir.path.join("linked");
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
        reg.load_user_packs_from_dir(&sym_dir.path),
        Err(ProofError::InvalidDictionary(_))
    ));
}

#[test]
fn safe_directory_loader_and_registry_enforce_resource_bounds() {
    let mut reg = DictionaryRegistry::empty();

    let big_dir = TempDirGuard::new("oversized");
    std::fs::write(big_dir.path.join("no-NO.aff"), "SET UTF-8\n").expect("aff");
    std::fs::write(
        big_dir.path.join("no-NO.dic"),
        vec![b'a'; MAX_DICTIONARY_BYTES + 1],
    )
    .expect("oversized dic");
    assert!(matches!(
        reg.load_user_packs_from_dir(&big_dir.path),
        Err(ProofError::ResourceLimitExceeded(_))
    ));

    let half_plus = (MAX_DICTIONARY_BYTES / 2) + 128;
    let combined_dir = TempDirGuard::new("combined-size");
    std::fs::write(combined_dir.path.join("nb-NO.aff"), vec![b' '; half_plus]).expect("half aff");
    std::fs::write(combined_dir.path.join("nb-NO.dic"), vec![b' '; half_plus]).expect("half dic");
    assert!(matches!(
        reg.load_user_packs_from_dir(&combined_dir.path),
        Err(ProofError::ResourceLimitExceeded(_))
    ));

    let mut bounded = DictionaryRegistry::empty();
    for i in 0..MAX_INSTALLED_DICTIONARIES {
        let code = format!(
            "{}{}-AA",
            char::from(b'a' + (i / 26) as u8),
            char::from(b'a' + (i % 26) as u8)
        );
        bounded
            .install_user_pack(LanguageTag::parse(&code), "SET UTF-8\n", "1\nfoo\n")
            .expect("within limit");
    }
    let overflow =
        bounded.install_user_pack(LanguageTag::parse("zz-ZZ"), "SET UTF-8\n", "1\nfoo\n");
    assert!(matches!(
        overflow,
        Err(ProofError::ResourceLimitExceeded(_))
    ));
}

#[test]
fn load_user_packs_from_dir_is_atomic_on_invalid_pack_or_limit_overflow() {
    // Case A: valid first pack + invalid second pack leaves registry untouched.
    let mut reg = DictionaryRegistry::empty();
    let partial_fail_dir = TempDirGuard::new("atomic-invalid");
    std::fs::write(partial_fail_dir.path.join("da-DK.aff"), "SET UTF-8\n").expect("da aff");
    std::fs::write(partial_fail_dir.path.join("da-DK.dic"), "1\nhej\n").expect("da dic");
    std::fs::write(partial_fail_dir.path.join("sv-SE.aff"), "SET UTF-8\n").expect("sv aff");
    std::fs::write(partial_fail_dir.path.join("sv-SE.dic"), "not_a_count\n").expect("bad dic");
    assert!(matches!(
        reg.load_user_packs_from_dir(&partial_fail_dir.path),
        Err(ProofError::InvalidDictionary(_))
    ));
    assert!(reg.is_empty(), "da-DK must not remain after sv-SE failure");
    assert!(reg.get("da-DK").is_none());

    // Case B: valid first pack + limit-overflowing second pack leaves registry untouched.
    for i in 0..(MAX_INSTALLED_DICTIONARIES - 1) {
        let code = format!(
            "{}{}-AA",
            char::from(b'a' + (i / 26) as u8),
            char::from(b'a' + (i % 26) as u8)
        );
        reg.install_user_pack(LanguageTag::parse(&code), "SET UTF-8\n", "1\nfoo\n")
            .expect("seed up to cap - 1");
    }
    let overflow_dir = TempDirGuard::new("atomic-overflow");
    std::fs::write(overflow_dir.path.join("da-DK.aff"), "SET UTF-8\n").expect("da aff");
    std::fs::write(overflow_dir.path.join("da-DK.dic"), "1\nhej\n").expect("da dic");
    std::fs::write(overflow_dir.path.join("sv-SE.aff"), "SET UTF-8\n").expect("sv aff");
    std::fs::write(overflow_dir.path.join("sv-SE.dic"), "1\nhej\n").expect("sv dic");
    assert!(matches!(
        reg.load_user_packs_from_dir(&overflow_dir.path),
        Err(ProofError::ResourceLimitExceeded(_))
    ));
    assert_eq!(reg.len(), MAX_INSTALLED_DICTIONARIES - 1);
    assert!(reg.get("da-DK").is_none());
    assert!(reg.get("sv-SE").is_none());
}

#[test]
fn load_user_packs_from_dir_coexists_with_hyphen_thesaurus_and_subdirs() {
    let shared = TempDirGuard::new("shared-coexist");
    std::fs::create_dir_all(shared.path.join("nested_subdir")).expect("mkdir nested");
    std::fs::write(shared.path.join("sv-SE.aff"), "SET UTF-8\n").expect("sv aff");
    std::fs::write(shared.path.join("sv-SE.dic"), "1\nhej\n").expect("sv dic");
    std::fs::write(
        shared.path.join("hyph_sv-SE.pat"),
        "LEFTHYPHENMIN 2\nRIGHTHYPHENMIN 2\n",
    )
    .expect("hyph pat");
    std::fs::write(
        shared.path.join("hyph_da-DK.dic"),
        "UTF-8\nLEFTHYPHENMIN 2\n",
    )
    .expect("hyph dic");
    std::fs::write(
        shared.path.join("thesaurus_sv-SE.dat"),
        "UTF-8\nsnabb|1\n(adj)|kvick|rask\n",
    )
    .expect("thesaurus dat");
    std::fs::write(shared.path.join("README.txt"), "notes").expect("readme");

    let mut dict_reg = DictionaryRegistry::empty();
    let loaded = dict_reg
        .load_user_packs_from_dir(&shared.path)
        .expect("shared directory must ignore .pat, hyph_*.dic, .dat, and subdirs");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].language, "sv-SE");

    // Symlinked dir itself and symlinked .dic file inside dir must still be strictly rejected.
    let sym_leaf_dir = TempDirGuard::new("sym-dic-leaf");
    let target_dir = TempDirGuard::new("sym-dic-target");
    std::fs::write(sym_leaf_dir.path.join("da-DK.aff"), "SET UTF-8\n").expect("aff");
    let link_dic = sym_leaf_dir.path.join("da-DK.dic");
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link_dic)
            .arg(&target_dir.path)
            .status()
            .expect("mklink /J");
        assert!(status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target_dir.path, &link_dic).expect("symlink");
    }
    assert!(matches!(
        dict_reg.load_user_packs_from_dir(&sym_leaf_dir.path),
        Err(ProofError::InvalidDictionary(_))
    ));

    let sym_root_parent = TempDirGuard::new("sym-root-parent");
    let sym_root = sym_root_parent.path.join("linked_dicts");
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&sym_root)
            .arg(&shared.path)
            .status()
            .expect("mklink /J");
        assert!(status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&shared.path, &sym_root).expect("symlink");
    }
    assert!(matches!(
        dict_reg.load_user_packs_from_dir(&sym_root),
        Err(ProofError::InvalidDictionary(_))
    ));
}
