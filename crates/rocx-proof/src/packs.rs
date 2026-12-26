use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rocx_contracts::{DictionaryPackInfo, DictionaryPackSource};

use crate::ProofError;
pub use crate::bundled::BUNDLED_SPELL_LOCALES;
use crate::bundled::{BUNDLES, Bundle};
use crate::hunspell::{DictionaryProvider, HunspellDictionary};
use crate::language::LanguageTag;
use crate::limits::{MAX_DICTIONARY_BYTES, MAX_INSTALLED_DICTIONARIES};

/// Registry managing bundled offline Hunspell packs and user-installed dictionary overrides.
#[derive(Debug, Clone, Default)]
pub struct DictionaryRegistry {
    bundled: BTreeMap<String, &'static Bundle>,
    user: BTreeMap<String, Arc<HunspellDictionary>>,
}

impl DictionaryRegistry {
    /// Creates an empty registry with no bundled or user dictionary packs.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Registers all bundled dictionaries without parsing unused languages.
    #[must_use]
    pub fn with_bundled_packs() -> Self {
        let bundled = BUNDLES.iter().map(|b| (b.locale.to_owned(), b)).collect();
        Self {
            bundled,
            user: BTreeMap::new(),
        }
    }

    /// Creates a registry containing only the bundled `en-US` pack for legacy `ProofEngine::new()`.
    #[must_use]
    pub(crate) fn bundled_en_us_only() -> Self {
        let mut registry = Self::with_bundled_packs();
        registry.bundled.retain(|lang, _| lang == "en-US");
        registry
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
            .or_else(|| self.bundled.get(language).map(|b| &*b.dictionary))
    }

    /// Returns a deterministic sorted map of all active language packs (`User` shadowing `Bundled`).
    #[must_use]
    pub fn active_dictionaries(&self) -> BTreeMap<String, Arc<HunspellDictionary>> {
        let mut active: BTreeMap<_, _> = self
            .bundled
            .iter()
            .map(|(lang, b)| (lang.clone(), Arc::clone(&b.dictionary)))
            .collect();
        for (lang, dict) in &self.user {
            active.insert(lang.clone(), Arc::clone(dict));
        }
        active
    }

    pub(crate) fn providers(&self) -> BTreeMap<String, Arc<dyn DictionaryProvider>> {
        let mut active: BTreeMap<_, _> = self
            .bundled
            .iter()
            .map(|(lang, bundle)| {
                (
                    lang.clone(),
                    Arc::new(*bundle) as Arc<dyn DictionaryProvider>,
                )
            })
            .collect();
        for (lang, dict) in &self.user {
            active.insert(lang.clone(), dict.clone());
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
                let (source, word_count) = if let Some(user_dict) = self.user.get(&lang) {
                    (DictionaryPackSource::User, user_dict.word_count())
                } else {
                    (
                        DictionaryPackSource::Bundled,
                        self.bundled.get(&lang)?.words,
                    )
                };
                let (has_hyphenation, has_thesaurus) = capabilities(&lang);
                Some(DictionaryPackInfo {
                    language: lang,
                    source,
                    word_count,
                    has_hyphenation,
                    has_thesaurus,
                })
            })
            .collect()
    }

    fn all_language_keys(&self) -> BTreeSet<String> {
        merged_language_keys(&self.bundled, &self.user)
    }
}

pub(crate) fn merged_language_keys<A, B>(
    bundled: &BTreeMap<String, A>,
    user: &BTreeMap<String, B>,
) -> BTreeSet<String> {
    bundled.keys().chain(user.keys()).cloned().collect()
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
mod tests;
