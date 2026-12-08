use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use rocx_contracts::{DictionaryPackInfo, DictionaryPackSource};

use crate::ProofError;
use crate::hunspell::{
    BUNDLED_EN_US_AFF_GZ, BUNDLED_EN_US_DIC_GZ, HunspellDictionary, decompress_bundled_utf8,
};
use crate::language::LanguageTag;
use crate::limits::{MAX_DICTIONARY_BYTES, MAX_INSTALLED_DICTIONARIES};

/// Canonical BCP-47 language tags for all 8 bundled offline Hunspell dictionary packs.
pub const BUNDLED_SPELL_LOCALES: [&str; 8] = [
    "en-US", "en-GB", "de-DE", "fr-FR", "es-ES", "it-IT", "pt-BR", "nl-NL",
];

const BUNDLED_EN_GB_AFF_GZ: &[u8] = include_bytes!("../assets/en_GB.aff.gz");
const BUNDLED_EN_GB_DIC_GZ: &[u8] = include_bytes!("../assets/en_GB.dic.gz");
const BUNDLED_DE_DE_AFF_GZ: &[u8] = include_bytes!("../assets/de_DE.aff.gz");
const BUNDLED_DE_DE_DIC_GZ: &[u8] = include_bytes!("../assets/de_DE.dic.gz");
const BUNDLED_FR_FR_AFF_GZ: &[u8] = include_bytes!("../assets/fr_FR.aff.gz");
const BUNDLED_FR_FR_DIC_GZ: &[u8] = include_bytes!("../assets/fr_FR.dic.gz");
const BUNDLED_ES_ES_AFF_GZ: &[u8] = include_bytes!("../assets/es_ES.aff.gz");
const BUNDLED_ES_ES_DIC_GZ: &[u8] = include_bytes!("../assets/es_ES.dic.gz");
const BUNDLED_IT_IT_AFF_GZ: &[u8] = include_bytes!("../assets/it_IT.aff.gz");
const BUNDLED_IT_IT_DIC_GZ: &[u8] = include_bytes!("../assets/it_IT.dic.gz");
const BUNDLED_PT_BR_AFF_GZ: &[u8] = include_bytes!("../assets/pt_BR.aff.gz");
const BUNDLED_PT_BR_DIC_GZ: &[u8] = include_bytes!("../assets/pt_BR.dic.gz");
const BUNDLED_NL_NL_AFF_GZ: &[u8] = include_bytes!("../assets/nl_NL.aff.gz");
const BUNDLED_NL_NL_DIC_GZ: &[u8] = include_bytes!("../assets/nl_NL.dic.gz");

static CACHE_EN_US: OnceLock<Option<Arc<HunspellDictionary>>> = OnceLock::new();
static CACHE_EN_GB: OnceLock<Option<Arc<HunspellDictionary>>> = OnceLock::new();
static CACHE_DE_DE: OnceLock<Option<Arc<HunspellDictionary>>> = OnceLock::new();
static CACHE_FR_FR: OnceLock<Option<Arc<HunspellDictionary>>> = OnceLock::new();
static CACHE_ES_ES: OnceLock<Option<Arc<HunspellDictionary>>> = OnceLock::new();
static CACHE_IT_IT: OnceLock<Option<Arc<HunspellDictionary>>> = OnceLock::new();
static CACHE_PT_BR: OnceLock<Option<Arc<HunspellDictionary>>> = OnceLock::new();
static CACHE_NL_NL: OnceLock<Option<Arc<HunspellDictionary>>> = OnceLock::new();

fn cached_bundled_pack(
    slot: &OnceLock<Option<Arc<HunspellDictionary>>>,
    aff_gz: &[u8],
    dic_gz: &[u8],
) -> Option<Arc<HunspellDictionary>> {
    slot.get_or_init(|| {
        let aff = decompress_bundled_utf8(aff_gz, MAX_DICTIONARY_BYTES).ok()?;
        let dic = decompress_bundled_utf8(dic_gz, MAX_DICTIONARY_BYTES).ok()?;
        HunspellDictionary::from_aff_dic_bytes(&aff, &dic)
            .ok()
            .map(Arc::new)
    })
    .clone()
}

pub(crate) fn bundled_pack_for_locale(locale: &str) -> Option<Arc<HunspellDictionary>> {
    match locale {
        "en-US" => cached_bundled_pack(&CACHE_EN_US, BUNDLED_EN_US_AFF_GZ, BUNDLED_EN_US_DIC_GZ),
        "en-GB" => cached_bundled_pack(&CACHE_EN_GB, BUNDLED_EN_GB_AFF_GZ, BUNDLED_EN_GB_DIC_GZ),
        "de-DE" => cached_bundled_pack(&CACHE_DE_DE, BUNDLED_DE_DE_AFF_GZ, BUNDLED_DE_DE_DIC_GZ),
        "fr-FR" => cached_bundled_pack(&CACHE_FR_FR, BUNDLED_FR_FR_AFF_GZ, BUNDLED_FR_FR_DIC_GZ),
        "es-ES" => cached_bundled_pack(&CACHE_ES_ES, BUNDLED_ES_ES_AFF_GZ, BUNDLED_ES_ES_DIC_GZ),
        "it-IT" => cached_bundled_pack(&CACHE_IT_IT, BUNDLED_IT_IT_AFF_GZ, BUNDLED_IT_IT_DIC_GZ),
        "pt-BR" => cached_bundled_pack(&CACHE_PT_BR, BUNDLED_PT_BR_AFF_GZ, BUNDLED_PT_BR_DIC_GZ),
        "nl-NL" => cached_bundled_pack(&CACHE_NL_NL, BUNDLED_NL_NL_AFF_GZ, BUNDLED_NL_NL_DIC_GZ),
        _ => None,
    }
}

/// Registry managing bundled offline Hunspell packs and user-installed dictionary overrides.
#[derive(Debug, Clone, Default)]
pub struct DictionaryRegistry {
    bundled: BTreeMap<String, Arc<HunspellDictionary>>,
    user: BTreeMap<String, Arc<HunspellDictionary>>,
}

impl DictionaryRegistry {
    /// Creates an empty registry with no bundled or user dictionary packs.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Creates a registry populated with all 8 cached bundled offline Hunspell packs.
    #[must_use]
    pub fn with_bundled_packs() -> Self {
        let mut bundled = BTreeMap::new();
        for locale in BUNDLED_SPELL_LOCALES {
            if let Some(dict) = bundled_pack_for_locale(locale) {
                bundled.insert(locale.to_owned(), dict);
            }
        }
        Self {
            bundled,
            user: BTreeMap::new(),
        }
    }

    /// Creates a registry containing only the bundled `en-US` pack for legacy `ProofEngine::new()`.
    #[must_use]
    pub(crate) fn bundled_en_us_only() -> Self {
        let mut bundled = BTreeMap::new();
        if let Some(dict) = bundled_pack_for_locale("en-US") {
            bundled.insert("en-US".to_owned(), dict);
        }
        Self {
            bundled,
            user: BTreeMap::new(),
        }
    }

    /// Returns the total number of distinct active language packs in this registry.
    #[must_use]
    pub fn len(&self) -> usize {
        self.all_language_keys().len()
    }

    /// Returns `true` when neither bundled nor user packs are installed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bundled.is_empty() && self.user.is_empty()
    }

    /// Returns the active dictionary for an exact canonical `language` tag, preferring user overrides.
    #[must_use]
    pub fn get(&self, language: &str) -> Option<&Arc<HunspellDictionary>> {
        self.user
            .get(language)
            .or_else(|| self.bundled.get(language))
    }

    /// Returns a deterministic sorted map of all active language packs (`User` shadowing `Bundled`).
    #[must_use]
    pub fn active_dictionaries(&self) -> BTreeMap<String, Arc<HunspellDictionary>> {
        let mut active = self.bundled.clone();
        for (lang, dict) in &self.user {
            active.insert(lang.clone(), Arc::clone(dict));
        }
        active
    }

    /// Installs or replaces a user Hunspell dictionary pack after validating tag, bounds, and syntax.
    pub fn install_user_pack(
        &mut self,
        language: LanguageTag,
        aff: &str,
        dic: &str,
    ) -> Result<DictionaryPackInfo, ProofError> {
        let tag_str = language.as_str();
        if !is_valid_canonical_bcp47(tag_str) {
            return Err(ProofError::InvalidDictionary(format!(
                "invalid BCP-47 language tag '{tag_str}'"
            )));
        }

        let is_new_slot = !self.bundled.contains_key(tag_str) && !self.user.contains_key(tag_str);
        if is_new_slot && self.len() >= MAX_INSTALLED_DICTIONARIES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "installed dictionary count exceeds MAX_INSTALLED_DICTIONARIES ({MAX_INSTALLED_DICTIONARIES})"
            )));
        }

        let (key, dict, info) = build_user_pack(&language, aff, dic)?;
        self.user.insert(key, dict);
        Ok(info)
    }

    /// Removes a user-installed dictionary pack for `language`.
    ///
    /// Rejects attempts to remove a bundled-only pack and cleanly reverts overridden bundled packs.
    pub fn remove_user_pack(&mut self, language: &LanguageTag) -> Result<bool, ProofError> {
        let key = language.as_str();
        if self.user.remove(key).is_some() {
            return Ok(true);
        }
        if self.bundled.contains_key(key) {
            return Err(ProofError::InvalidDictionary(format!(
                "cannot remove bundled dictionary pack '{key}'"
            )));
        }
        Ok(false)
    }

    /// Safely loads `<lang>.aff` + `<lang>.dic` user packs from `dir` in deterministic filename order.
    ///
    /// Loading is atomic: if any pack fails validation or the projected total exceeds
    /// [`MAX_INSTALLED_DICTIONARIES`], no packs from `dir` are committed.
    /// Missing directories return `Ok(Vec::new())`. Unrelated sibling files (`.pat`, `hyph_*.dic`,
    /// `thesaurus_*.dat`, notes) and unrelated non-symlink subdirectories are ignored, while symlinks/junctions
    /// on `dir` or entries, non-regular `.aff`/`.dic` files, invalid UTF-8, malformed BCP-47 filenames,
    /// unpaired files, and oversized payloads (`> MAX_DICTIONARY_BYTES`) are rejected.
    pub fn load_user_packs_from_dir(
        &mut self,
        dir: &Path,
    ) -> Result<Vec<DictionaryPackInfo>, ProofError> {
        if !validate_dictionary_dir(dir)? {
            return Ok(Vec::new());
        }

        let pairs = collect_sorted_pack_pairs(dir)?;
        let mut projected_keys = self.all_language_keys();
        for (language, _) in &pairs {
            projected_keys.insert(language.as_str().to_owned());
        }
        if projected_keys.len() > MAX_INSTALLED_DICTIONARIES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "installed dictionary count exceeds MAX_INSTALLED_DICTIONARIES ({MAX_INSTALLED_DICTIONARIES})"
            )));
        }

        let mut staged = Vec::with_capacity(pairs.len());
        for (language, pair) in pairs {
            let aff = read_bounded_utf8_file(&pair.aff_path, MAX_DICTIONARY_BYTES)?;
            let dic = read_bounded_utf8_file(&pair.dic_path, MAX_DICTIONARY_BYTES)?;
            let total_bytes = aff.len().saturating_add(dic.len());
            if total_bytes > MAX_DICTIONARY_BYTES {
                return Err(ProofError::ResourceLimitExceeded(format!(
                    "dictionary '{}' size {total_bytes} bytes exceeds MAX_DICTIONARY_BYTES ({MAX_DICTIONARY_BYTES})",
                    language.as_str()
                )));
            }
            staged.push(build_user_pack(&language, &aff, &dic)?);
        }

        let mut loaded = Vec::with_capacity(staged.len());
        for (key, dict, info) in staged {
            self.user.insert(key, dict);
            loaded.push(info);
        }
        Ok(loaded)
    }

    /// Lists all installed packs in deterministic BCP-47 sorted order.
    #[must_use]
    pub fn list_packs(&self) -> Vec<DictionaryPackInfo> {
        self.list_packs_with_capabilities(|_| (false, false))
    }

    /// Lists all installed packs in deterministic sorted order with external capability flags.
    #[must_use]
    pub fn list_packs_with_capabilities<F>(&self, mut capabilities: F) -> Vec<DictionaryPackInfo>
    where
        F: FnMut(&str) -> (bool, bool),
    {
        self.all_language_keys()
            .into_iter()
            .filter_map(|lang| {
                let (source, dict) = if let Some(user_dict) = self.user.get(&lang) {
                    (DictionaryPackSource::User, user_dict)
                } else {
                    let bundled_dict = self.bundled.get(&lang)?;
                    (DictionaryPackSource::Bundled, bundled_dict)
                };
                let (has_hyphenation, has_thesaurus) = capabilities(&lang);
                Some(DictionaryPackInfo {
                    language: lang,
                    source,
                    word_count: dict.word_count(),
                    has_hyphenation,
                    has_thesaurus,
                })
            })
            .collect()
    }

    fn all_language_keys(&self) -> BTreeSet<String> {
        let mut keys = BTreeSet::new();
        for key in self.bundled.keys() {
            keys.insert(key.clone());
        }
        for key in self.user.keys() {
            keys.insert(key.clone());
        }
        keys
    }
}

#[derive(Default)]
struct PendingPackPaths {
    aff: Option<PathBuf>,
    dic: Option<PathBuf>,
}

struct CompletePackPaths {
    aff_path: PathBuf,
    dic_path: PathBuf,
}

fn build_user_pack(
    language: &LanguageTag,
    aff: &str,
    dic: &str,
) -> Result<(String, Arc<HunspellDictionary>, DictionaryPackInfo), ProofError> {
    let tag_str = language.as_str();
    if !is_valid_canonical_bcp47(tag_str) {
        return Err(ProofError::InvalidDictionary(format!(
            "invalid BCP-47 language tag '{tag_str}'"
        )));
    }

    let dict = Arc::new(HunspellDictionary::from_aff_dic_bytes(aff, dic)?);
    let info = DictionaryPackInfo {
        language: tag_str.to_owned(),
        source: DictionaryPackSource::User,
        word_count: dict.word_count(),
        has_hyphenation: false,
        has_thesaurus: false,
    };
    Ok((tag_str.to_owned(), dict, info))
}

pub(crate) fn validate_dictionary_dir(dir: &Path) -> Result<bool, ProofError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(ProofError::InvalidDictionary(format!(
                    "unsafe dictionary directory `{}`",
                    dir.display()
                )));
            }
            Ok(true)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(ProofError::InvalidDictionary(format!(
            "failed to inspect dictionary directory `{}`: {err}",
            dir.display()
        ))),
    }
}

fn collect_sorted_pack_pairs(
    dir: &Path,
) -> Result<Vec<(LanguageTag, CompletePackPaths)>, ProofError> {
    let entries = read_sorted_dir_entries(dir)?;
    let mut pending: BTreeMap<String, PendingPackPaths> = BTreeMap::new();

    for (file_name, path) in entries {
        let meta = std::fs::symlink_metadata(&path).map_err(|err| {
            ProofError::InvalidDictionary(format!("failed to stat `{}`: {err}", path.display()))
        })?;
        if meta.file_type().is_symlink() {
            return Err(ProofError::InvalidDictionary(format!(
                "symbolic links are not permitted in dictionary directory: `{}`",
                path.display()
            )));
        }

        let Some((stem, ext)) = split_aff_or_dic_name(&file_name)? else {
            continue;
        };
        if !meta.is_file() {
            return Err(ProofError::InvalidDictionary(format!(
                "non-regular file is not permitted in dictionary directory: `{}`",
                path.display()
            )));
        }
        let tag = parse_strict_bcp47_tag(stem)?;
        let slot = pending.entry(tag.as_str().to_owned()).or_default();
        insert_pack_component(slot, ext, path)?;
    }

    finalize_pack_pairs(pending)
}

pub(crate) fn read_sorted_dir_entries(dir: &Path) -> Result<Vec<(String, PathBuf)>, ProofError> {
    let read_dir = std::fs::read_dir(dir).map_err(|err| {
        ProofError::InvalidDictionary(format!(
            "failed to read dictionary directory `{}`: {err}",
            dir.display()
        ))
    })?;
    let mut entries = Vec::new();
    for item in read_dir {
        let entry = item.map_err(|err| {
            ProofError::InvalidDictionary(format!(
                "failed to read directory entry in `{}`: {err}",
                dir.display()
            ))
        })?;
        let name = entry.file_name().into_string().map_err(|_| {
            ProofError::InvalidDictionary("dictionary filename is not valid UTF-8".to_owned())
        })?;
        entries.push((name, entry.path()));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}

fn split_aff_or_dic_name(file_name: &str) -> Result<Option<(&str, &str)>, ProofError> {
    if let Some(stem) = file_name.strip_suffix(".aff") {
        if stem.is_empty() {
            return Err(ProofError::InvalidDictionary(
                "dictionary filename missing language tag".to_owned(),
            ));
        }
        return Ok(Some((stem, "aff")));
    }
    if let Some(stem) = file_name.strip_suffix(".dic") {
        if file_name.starts_with("hyph_") {
            return Ok(None);
        }
        if stem.is_empty() {
            return Err(ProofError::InvalidDictionary(
                "dictionary filename missing language tag".to_owned(),
            ));
        }
        return Ok(Some((stem, "dic")));
    }
    Ok(None)
}

fn insert_pack_component(
    slot: &mut PendingPackPaths,
    ext: &str,
    path: PathBuf,
) -> Result<(), ProofError> {
    let target = if ext == "aff" {
        &mut slot.aff
    } else {
        &mut slot.dic
    };
    if target.is_some() {
        return Err(ProofError::InvalidDictionary(format!(
            "duplicate .{ext} file `{}` for same language pack",
            path.display()
        )));
    }
    *target = Some(path);
    Ok(())
}

fn finalize_pack_pairs(
    pending: BTreeMap<String, PendingPackPaths>,
) -> Result<Vec<(LanguageTag, CompletePackPaths)>, ProofError> {
    let mut complete = Vec::with_capacity(pending.len());
    for (lang_str, paths) in pending {
        match (paths.aff, paths.dic) {
            (Some(aff_path), Some(dic_path)) => {
                let tag = LanguageTag::parse(&lang_str);
                complete.push((tag, CompletePackPaths { aff_path, dic_path }));
            }
            _ => {
                return Err(ProofError::InvalidDictionary(format!(
                    "incomplete dictionary pack for '{lang_str}' (requires both .aff and .dic)"
                )));
            }
        }
    }
    Ok(complete)
}

fn read_bounded_utf8_file(path: &Path, max_bytes: usize) -> Result<String, ProofError> {
    read_bounded_utf8_file_labeled(path, max_bytes, "MAX_DICTIONARY_BYTES")
}

pub(crate) fn read_bounded_utf8_file_labeled(
    path: &Path,
    max_bytes: usize,
    limit_label: &str,
) -> Result<String, ProofError> {
    let meta = std::fs::symlink_metadata(path).map_err(|err| {
        ProofError::InvalidDictionary(format!("failed to stat `{}`: {err}", path.display()))
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(ProofError::InvalidDictionary(format!(
            "unsafe dictionary file `{}`",
            path.display()
        )));
    }
    if meta.len() > max_bytes as u64 {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "dictionary file `{}` exceeds {limit_label} ({max_bytes})",
            path.display()
        )));
    }

    let file = File::open(path).map_err(|err| {
        ProofError::InvalidDictionary(format!("failed to open `{}`: {err}", path.display()))
    })?;
    let cap = u64::try_from(max_bytes.saturating_add(1)).unwrap_or(u64::MAX);
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0).min(max_bytes));
    file.take(cap).read_to_end(&mut bytes).map_err(|err| {
        ProofError::InvalidDictionary(format!("failed to read `{}`: {err}", path.display()))
    })?;
    if bytes.len() > max_bytes {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "dictionary file `{}` exceeds {limit_label} ({max_bytes})",
            path.display()
        )));
    }

    String::from_utf8(bytes).map_err(|_| {
        ProofError::InvalidDictionary(format!(
            "dictionary file `{}` is not valid UTF-8",
            path.display()
        ))
    })
}

pub(crate) fn is_valid_canonical_bcp47(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let Some(lang) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&lang.len())
        || !lang.bytes().all(|b| b.is_ascii_lowercase())
        || matches!(lang, "und" | "zxx")
    {
        return false;
    }
    match (parts.next(), parts.next()) {
        (None, None) => true,
        (Some(region), None) => is_valid_region_subtag(region),
        _ => false,
    }
}

/// Validates and normalizes a strict canonical BCP-47 dictionary/pack tag (`lang`, `lang-REGION`,
/// or `lang-Script-REGION`, rejecting `und`/`zxx` and arbitrary multi-word filenames).
pub fn parse_strict_bcp47_tag(raw: &str) -> Result<LanguageTag, ProofError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ProofError::InvalidDictionary(
            "empty BCP-47 language tag".to_owned(),
        ));
    }
    let parts: Vec<&str> = trimmed.split(['-', '_']).collect();
    if parts.iter().any(|p| p.is_empty()) || parts.len() > 3 {
        return Err(ProofError::InvalidDictionary(format!(
            "invalid BCP-47 language tag '{raw}'"
        )));
    }
    let lang = parts[0];
    if !(2..=3).contains(&lang.len())
        || !lang.bytes().all(|b| b.is_ascii_alphabetic())
        || matches!(lang.to_ascii_lowercase().as_str(), "und" | "zxx")
    {
        return Err(ProofError::InvalidDictionary(format!(
            "invalid BCP-47 language tag '{raw}'"
        )));
    }
    let valid_tail = match parts.len() {
        1 => true,
        2 => is_valid_region_subtag(parts[1]),
        3 => is_valid_script_subtag(parts[1]) && is_valid_region_subtag(parts[2]),
        _ => false,
    };
    if !valid_tail {
        return Err(ProofError::InvalidDictionary(format!(
            "invalid BCP-47 language tag '{raw}'"
        )));
    }
    Ok(LanguageTag::parse(trimmed))
}

fn is_valid_region_subtag(subtag: &str) -> bool {
    (subtag.len() == 2 && subtag.bytes().all(|b| b.is_ascii_alphabetic()))
        || (subtag.len() == 3 && subtag.bytes().all(|b| b.is_ascii_digit()))
}

fn is_valid_script_subtag(subtag: &str) -> bool {
    subtag.len() == 4 && subtag.bytes().all(|b| b.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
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
    fn bundled_eight_locale_packs_share_oncelock_instances() {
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
        assert_eq!(listed.len(), 8);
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
        std::fs::write(combined_dir.path.join("nb-NO.aff"), vec![b' '; half_plus])
            .expect("half aff");
        std::fs::write(combined_dir.path.join("nb-NO.dic"), vec![b' '; half_plus])
            .expect("half dic");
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
}
