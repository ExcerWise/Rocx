//! Bounded HTTPS downloader and validator for extended Hunspell dictionaries and MyThes thesauri.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::time::Duration;

use rocx_proof::{
    DownloadablePackFile, DownloadablePackSpec, HunspellDictionary, LanguageTag,
    MAX_DICTIONARY_BYTES, MAX_INSTALLED_DICTIONARIES, MAX_THESAURUS_RAW_IMPORT_BYTES, PackFileRole,
    PackKind, ThesaurusIndex, decode_hunspell_bytes, normalize_mythes_dat, parse_strict_bcp47_tag,
    validate_catalog_url,
};
use sha2::{Digest, Sha256};
use thiserror::Error;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use zip::ZipArchive;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const PER_READ_TIMEOUT: Duration = Duration::from_secs(15);
const GLOBAL_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_BUNDLE_DECOMPRESSED_BYTES: usize = 32 * 1024 * 1024;

/// Errors returned when fetching or validating an extended proofing pack.
#[derive(Debug, Error)]
pub enum PackDownloadError {
    /// Upstream URL failed trust/scheme validation or attempted a redirect.
    #[error("untrusted pack URL: {0}")]
    UntrustedUrl(String),
    /// Network or HTTP error from the upstream host.
    #[error("network request failed: {0}")]
    Http(String),
    /// Downloaded payload exceeded configured memory/byte bounds.
    #[error("downloaded pack exceeded size limit: {0}")]
    SizeLimit(String),
    /// Downloaded file digest did not match the pinned catalog SHA-256.
    #[error("integrity mismatch for `{url}`: expected SHA-256 {expected}, got {actual}")]
    IntegrityMismatch {
        /// Catalog URL whose response failed digest verification.
        url: String,
        /// Expected pinned SHA-256 hex digest.
        expected: String,
        /// Computed SHA-256 hex digest of downloaded bytes.
        actual: String,
    },
    /// Downloaded payload failed Hunspell, MyThes, or BCP-47 validation.
    #[error("invalid pack data: {0}")]
    InvalidPack(String),
}

/// Abstract bounded HTTPS byte fetcher for extended pack downloads (mockable in tests).
pub trait PackHttpFetcher: Send + Sync {
    /// Downloads `url` into memory while enforcing a hard `max_bytes` upper bound.
    fn fetch_bounded(&self, url: &str, max_bytes: usize) -> Result<Vec<u8>, PackDownloadError>;
}

/// Production `ureq` HTTPS fetcher using `rustls` (`ring`) and OS-native platform root verification.
pub struct UreqPackFetcher {
    agent: ureq::Agent,
}

impl Default for UreqPackFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqPackFetcher {
    /// Constructs a hardened [`UreqPackFetcher`] with bounded timeouts and redirects disabled.
    #[must_use]
    pub fn new() -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let tls_config = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls_config)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_per_read(Some(PER_READ_TIMEOUT))
            .timeout_global(Some(GLOBAL_TIMEOUT))
            .max_redirects(0)
            .max_redirects_will_error(true)
            .build()
            .into();
        Self { agent }
    }
}

impl PackHttpFetcher for UreqPackFetcher {
    fn fetch_bounded(&self, url: &str, max_bytes: usize) -> Result<Vec<u8>, PackDownloadError> {
        validate_catalog_url(url).map_err(|e| PackDownloadError::UntrustedUrl(e.to_string()))?;

        let mut response = self
            .agent
            .get(url)
            .header("User-Agent", concat!("Rocx/", env!("CARGO_PKG_VERSION")))
            .call()
            .map_err(|err| PackDownloadError::Http(err.to_string()))?;

        let cap = u64::try_from(max_bytes.saturating_add(1)).unwrap_or(u64::MAX);
        let mut out = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(cap)
            .read_to_end(&mut out)
            .map_err(|err| PackDownloadError::Http(err.to_string()))?;

        if out.len() > max_bytes {
            return Err(PackDownloadError::SizeLimit(format!(
                "download from `{url}` exceeded {max_bytes} bytes"
            )));
        }
        Ok(out)
    }
}

/// Validated single-language Hunspell dictionary extracted from a downloadable pack or bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedDictionaryEntry {
    /// Normalized BCP-47 language tag.
    pub language: LanguageTag,
    /// UTF-8 Hunspell affix rules.
    pub aff: String,
    /// UTF-8 Hunspell wordlist.
    pub dic: String,
    /// Approximate stem count reported by `HunspellDictionary`.
    pub word_count: usize,
}

/// Validated, normalized pack payload ready for atomic profile persistence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadedPackPayload {
    /// Validated UTF-8 Hunspell `.aff` / `.dic` pair.
    Dictionary {
        /// Normalized BCP-47 language tag.
        language: LanguageTag,
        /// UTF-8 Hunspell affix rules.
        aff: String,
        /// UTF-8 Hunspell wordlist.
        dic: String,
        /// Approximate stem count reported by `HunspellDictionary`.
        word_count: usize,
    },
    /// Validated multi-language Hunspell dictionary bundle.
    DictionaryBundle {
        /// Sorted validated dictionaries contained in the bundle.
        entries: Vec<DownloadedDictionaryEntry>,
    },
    /// Validated normalized UTF-8 MyThes `.dat` thesaurus.
    Thesaurus {
        /// Normalized BCP-47 language tag.
        language: LanguageTag,
        /// Canonical UTF-8 MyThes `.dat` payload.
        dat: String,
        /// Distinct headword count indexed in `dat`.
        headword_count: usize,
    },
}

/// Downloads, verifies pinned SHA-256 digests, normalizes, and validates all files for `spec`.
pub fn download_and_prepare_pack(
    fetcher: &dyn PackHttpFetcher,
    spec: &DownloadablePackSpec,
) -> Result<DownloadedPackPayload, PackDownloadError> {
    download_and_prepare_pack_filtered(fetcher, spec, None)
}

/// Downloads, verifies pinned SHA-256 digests, and validates `spec`, optionally installing only `selected_languages` from a bundle.
pub fn download_and_prepare_pack_filtered(
    fetcher: &dyn PackHttpFetcher,
    spec: &DownloadablePackSpec,
    selected_languages: Option<&BTreeSet<String>>,
) -> Result<DownloadedPackPayload, PackDownloadError> {
    let language = parse_strict_bcp47_tag(spec.language)
        .map_err(|e| PackDownloadError::InvalidPack(e.to_string()))?;
    match spec.kind {
        PackKind::Dictionary => prepare_dictionary_pack(fetcher, spec, language),
        PackKind::DictionaryBundle => {
            prepare_dictionary_bundle_pack(fetcher, spec, selected_languages)
        }
        PackKind::Thesaurus => prepare_thesaurus_pack(fetcher, spec, language),
    }
}

fn fetch_verified_file(
    fetcher: &dyn PackHttpFetcher,
    file: &DownloadablePackFile,
    max_bytes: usize,
) -> Result<Vec<u8>, PackDownloadError> {
    let raw = fetcher.fetch_bounded(file.url, max_bytes)?;
    let actual = const_hex::encode(Sha256::digest(&raw));
    if !actual.eq_ignore_ascii_case(file.sha256) {
        return Err(PackDownloadError::IntegrityMismatch {
            url: file.url.to_owned(),
            expected: file.sha256.to_owned(),
            actual,
        });
    }
    Ok(raw)
}

fn prepare_dictionary_pack(
    fetcher: &dyn PackHttpFetcher,
    spec: &DownloadablePackSpec,
    language: LanguageTag,
) -> Result<DownloadedPackPayload, PackDownloadError> {
    let aff_file = spec
        .files
        .iter()
        .find(|f| f.role == PackFileRole::Aff)
        .ok_or_else(|| PackDownloadError::InvalidPack("missing .aff catalog entry".to_owned()))?;
    let dic_file = spec
        .files
        .iter()
        .find(|f| f.role == PackFileRole::Dic)
        .ok_or_else(|| PackDownloadError::InvalidPack("missing .dic catalog entry".to_owned()))?;

    let aff_raw = fetch_verified_file(fetcher, aff_file, MAX_DICTIONARY_BYTES)?;
    let dic_raw = fetch_verified_file(fetcher, dic_file, MAX_DICTIONARY_BYTES)?;
    let aff = decode_hunspell_bytes(&aff_raw, MAX_DICTIONARY_BYTES)
        .map_err(|e| PackDownloadError::InvalidPack(e.to_string()))?;
    let dic = decode_hunspell_bytes(&dic_raw, MAX_DICTIONARY_BYTES)
        .map_err(|e| PackDownloadError::InvalidPack(e.to_string()))?;
    if aff.len().saturating_add(dic.len()) > MAX_DICTIONARY_BYTES {
        return Err(PackDownloadError::SizeLimit(format!(
            "combined dictionary size exceeds MAX_DICTIONARY_BYTES ({MAX_DICTIONARY_BYTES})"
        )));
    }
    let dict = HunspellDictionary::from_aff_dic_bytes(&aff, &dic)
        .map_err(|e| PackDownloadError::InvalidPack(e.to_string()))?;
    let word_count = dict.word_count();
    Ok(DownloadedPackPayload::Dictionary {
        language,
        aff,
        dic,
        word_count,
    })
}

fn prepare_thesaurus_pack(
    fetcher: &dyn PackHttpFetcher,
    spec: &DownloadablePackSpec,
    language: LanguageTag,
) -> Result<DownloadedPackPayload, PackDownloadError> {
    let dat_file = spec
        .files
        .iter()
        .find(|f| f.role == PackFileRole::ThesaurusDat)
        .ok_or_else(|| PackDownloadError::InvalidPack("missing .dat catalog entry".to_owned()))?;

    let raw_bytes = fetch_verified_file(fetcher, dat_file, MAX_THESAURUS_RAW_IMPORT_BYTES)?;
    let dat = normalize_mythes_dat(&raw_bytes)
        .map_err(|e| PackDownloadError::InvalidPack(e.to_string()))?;
    let index = ThesaurusIndex::from_dat_str(&dat)
        .map_err(|e| PackDownloadError::InvalidPack(e.to_string()))?;
    Ok(DownloadedPackPayload::Thesaurus {
        language,
        dat,
        headword_count: index.len(),
    })
}

#[derive(Default)]
struct RawBundlePair {
    aff: Option<Vec<u8>>,
    dic: Option<Vec<u8>>,
}

fn prepare_dictionary_bundle_pack(
    fetcher: &dyn PackHttpFetcher,
    spec: &DownloadablePackSpec,
    selected_languages: Option<&BTreeSet<String>>,
) -> Result<DownloadedPackPayload, PackDownloadError> {
    if spec.members.is_empty() {
        return Err(PackDownloadError::InvalidPack(
            "bundle catalog entry has no declared languages".to_owned(),
        ));
    }
    validate_bundle_selection(spec, selected_languages)?;
    let bundle_file = spec
        .files
        .iter()
        .find(|f| f.role == PackFileRole::BundleZip)
        .ok_or_else(|| {
            PackDownloadError::InvalidPack("missing bundle zip catalog entry".to_owned())
        })?;

    let raw_zip = fetch_verified_file(fetcher, bundle_file, MAX_DICTIONARY_BYTES)?;
    let raw_pairs = extract_bundle_pairs(&raw_zip)?;
    let entries = validate_bundle_entries(spec, raw_pairs, selected_languages)?;
    Ok(DownloadedPackPayload::DictionaryBundle { entries })
}

fn validate_bundle_selection(
    spec: &DownloadablePackSpec,
    selected_languages: Option<&BTreeSet<String>>,
) -> Result<(), PackDownloadError> {
    let Some(selected) = selected_languages else {
        return Ok(());
    };
    if selected.is_empty() {
        return Err(PackDownloadError::InvalidPack(
            "select at least one language to install from the bundle".to_owned(),
        ));
    }
    for lang in selected {
        if !spec.members.iter().any(|m| m.language == lang) {
            return Err(PackDownloadError::InvalidPack(format!(
                "selected language `{lang}` is not a member of `{}`",
                spec.id
            )));
        }
    }
    Ok(())
}

fn extract_bundle_pairs(
    raw_zip: &[u8],
) -> Result<BTreeMap<String, RawBundlePair>, PackDownloadError> {
    let mut archive = ZipArchive::new(Cursor::new(raw_zip))
        .map_err(|e| PackDownloadError::InvalidPack(format!("invalid bundle zip: {e}")))?;
    let max_entries = MAX_INSTALLED_DICTIONARIES * 2 + 16;
    if archive.len() > max_entries {
        return Err(PackDownloadError::SizeLimit(format!(
            "bundle zip contains {} entries (limit {max_entries})",
            archive.len()
        )));
    }

    let mut pairs: BTreeMap<String, RawBundlePair> = BTreeMap::new();
    let mut total_uncompressed = 0usize;

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| PackDownloadError::InvalidPack(format!("zip entry {idx}: {e}")))?;
        if entry.is_dir() || is_zip_symlink(entry.unix_mode()) {
            return Err(PackDownloadError::InvalidPack(
                "bundle zip must not contain directories or symlinks".to_owned(),
            ));
        }
        let name = entry
            .name()
            .map_err(|e| PackDownloadError::InvalidPack(format!("zip entry name: {e}")))?
            .into_owned();
        validate_flat_zip_entry_name(&name)?;
        if is_allowed_bundle_metadata(&name) {
            continue;
        }
        let Some((stem, is_aff)) = split_bundle_dict_filename(&name) else {
            return Err(PackDownloadError::InvalidPack(format!(
                "unexpected file `{name}` in dictionary bundle"
            )));
        };
        let tag = parse_strict_bcp47_tag(stem)
            .map_err(|e| PackDownloadError::InvalidPack(e.to_string()))?;
        let bytes = read_bounded_zip_entry(&mut entry, &name, &mut total_uncompressed)?;
        let slot = pairs.entry(tag.as_str().to_owned()).or_default();
        insert_raw_bundle_component(slot, &name, is_aff, bytes)?;
    }

    Ok(pairs)
}

fn is_zip_symlink(unix_mode: Option<u32>) -> bool {
    unix_mode.is_some_and(|mode| (mode & 0o170000) == 0o120000)
}

fn validate_flat_zip_entry_name(name: &str) -> Result<(), PackDownloadError> {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name == "."
        || name == ".."
        || name.contains("..")
        || name.chars().any(char::is_control)
    {
        return Err(PackDownloadError::InvalidPack(format!(
            "unsafe zip entry path `{name}`"
        )));
    }
    Ok(())
}

fn is_allowed_bundle_metadata(name: &str) -> bool {
    name == "manifest.json" || name == "ATTRIBUTION.md" || name.starts_with("LICENSE")
}

fn split_bundle_dict_filename(name: &str) -> Option<(&str, bool)> {
    if let Some(stem) = name.strip_suffix(".aff") {
        return Some((stem, true));
    }
    if let Some(stem) = name.strip_suffix(".dic") {
        return Some((stem, false));
    }
    None
}

fn read_bounded_zip_entry<R: Read>(
    entry: &mut R,
    name: &str,
    total_uncompressed: &mut usize,
) -> Result<Vec<u8>, PackDownloadError> {
    let cap = u64::try_from(MAX_DICTIONARY_BYTES.saturating_add(1)).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    entry
        .take(cap)
        .read_to_end(&mut bytes)
        .map_err(|e| PackDownloadError::InvalidPack(format!("read zip entry `{name}`: {e}")))?;
    if bytes.len() > MAX_DICTIONARY_BYTES {
        return Err(PackDownloadError::SizeLimit(format!(
            "zip entry `{name}` exceeded MAX_DICTIONARY_BYTES ({MAX_DICTIONARY_BYTES})"
        )));
    }
    *total_uncompressed = total_uncompressed.saturating_add(bytes.len());
    if *total_uncompressed > MAX_BUNDLE_DECOMPRESSED_BYTES {
        return Err(PackDownloadError::SizeLimit(format!(
            "bundle uncompressed payload exceeded {MAX_BUNDLE_DECOMPRESSED_BYTES} bytes"
        )));
    }
    Ok(bytes)
}

fn insert_raw_bundle_component(
    slot: &mut RawBundlePair,
    name: &str,
    is_aff: bool,
    bytes: Vec<u8>,
) -> Result<(), PackDownloadError> {
    let target = if is_aff { &mut slot.aff } else { &mut slot.dic };
    if target.is_some() {
        return Err(PackDownloadError::InvalidPack(format!(
            "duplicate component `{name}` in bundle"
        )));
    }
    *target = Some(bytes);
    Ok(())
}

fn validate_bundle_entries(
    spec: &DownloadablePackSpec,
    mut pairs: BTreeMap<String, RawBundlePair>,
    selected_languages: Option<&BTreeSet<String>>,
) -> Result<Vec<DownloadedDictionaryEntry>, PackDownloadError> {
    if pairs.len() > MAX_INSTALLED_DICTIONARIES {
        return Err(PackDownloadError::SizeLimit(format!(
            "bundle contains {} languages (limit {MAX_INSTALLED_DICTIONARIES})",
            pairs.len()
        )));
    }

    let mut entries =
        Vec::with_capacity(selected_languages.map_or(spec.members.len(), BTreeSet::len));
    for member in spec.members {
        let Some(pair) = pairs.remove(member.language) else {
            return Err(PackDownloadError::InvalidPack(format!(
                "bundle missing declared language `{}`",
                member.language
            )));
        };
        let (Some(aff_raw), Some(dic_raw)) = (pair.aff, pair.dic) else {
            return Err(PackDownloadError::InvalidPack(format!(
                "incomplete dictionary pair for `{}` in bundle",
                member.language
            )));
        };
        if let Some(selected) = selected_languages
            && !selected.contains(member.language)
        {
            continue;
        }
        let aff = decode_hunspell_bytes(&aff_raw, MAX_DICTIONARY_BYTES)
            .map_err(|e| PackDownloadError::InvalidPack(e.to_string()))?;
        let dic = decode_hunspell_bytes(&dic_raw, MAX_DICTIONARY_BYTES)
            .map_err(|e| PackDownloadError::InvalidPack(e.to_string()))?;
        if aff.len().saturating_add(dic.len()) > MAX_DICTIONARY_BYTES {
            return Err(PackDownloadError::SizeLimit(format!(
                "dictionary `{}` exceeded MAX_DICTIONARY_BYTES ({MAX_DICTIONARY_BYTES})",
                member.language
            )));
        }
        let dict = HunspellDictionary::from_aff_dic_bytes(&aff, &dic)
            .map_err(|e| PackDownloadError::InvalidPack(e.to_string()))?;
        entries.push(DownloadedDictionaryEntry {
            language: LanguageTag::parse(member.language),
            aff,
            dic,
            word_count: dict.word_count(),
        });
    }
    if let Some((extra, _)) = pairs.into_iter().next() {
        return Err(PackDownloadError::InvalidPack(format!(
            "bundle contains undeclared language `{extra}`"
        )));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests;
