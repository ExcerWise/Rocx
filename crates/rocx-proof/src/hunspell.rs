use std::collections::BTreeSet;
use std::fmt;
use std::io::Read;

use flate2::read::GzDecoder;

use crate::ProofError;
use crate::limits::{MAX_DICTIONARY_BYTES, MAX_SUGGESTIONS_PER_WORD};

pub(crate) const BUNDLED_EN_US_AFF_GZ: &[u8] = include_bytes!("../assets/en_US.aff.gz");
pub(crate) const BUNDLED_EN_US_DIC_GZ: &[u8] = include_bytes!("../assets/en_US.dic.gz");

/// Decompresses a gzip-compressed bundled UTF-8 asset while enforcing a strict uncompressed cap.
pub(crate) fn decompress_bundled_utf8(
    gz_bytes: &[u8],
    max_bytes: usize,
) -> Result<String, ProofError> {
    let decoder = GzDecoder::new(gz_bytes);
    let cap = u64::try_from(max_bytes.saturating_add(1)).unwrap_or(u64::MAX);
    let mut out = Vec::new();
    decoder.take(cap).read_to_end(&mut out).map_err(|err| {
        ProofError::InvalidDictionary(format!("failed to decompress bundled asset: {err}"))
    })?;
    if out.len() > max_bytes {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "decompressed bundled asset exceeds limit ({max_bytes} bytes)"
        )));
    }
    String::from_utf8(out).map_err(|_| {
        ProofError::InvalidDictionary("decompressed bundled asset is not valid UTF-8".to_owned())
    })
}

/// Abstract spellcheck dictionary backend consumed by [`crate::ProofEngine`].
pub trait DictionaryProvider: Send + Sync {
    /// Returns `true` when `word` is accepted by the dictionary.
    fn check(&self, word: &str) -> bool;

    /// Populates `out` with replacement suggestions for a misspelled `word`.
    fn suggest(&self, word: &str, out: &mut Vec<String>);
}

/// Pure-Rust Hunspell dictionary backed by `spellbook::Dictionary`.
#[derive(Clone)]
pub struct HunspellDictionary {
    inner: spellbook::Dictionary,
    word_count: usize,
}

impl fmt::Debug for HunspellDictionary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HunspellDictionary")
            .field("word_count", &self.word_count)
            .finish_non_exhaustive()
    }
}

impl HunspellDictionary {
    /// Constructs the bundled offline `en_US` dictionary from checked-in compressed assets.
    #[must_use]
    pub fn bundled_en_us() -> Self {
        let aff = decompress_bundled_utf8(BUNDLED_EN_US_AFF_GZ, MAX_DICTIONARY_BYTES)
            .expect("bundled en_US Hunspell affix must decompress within resource limits");
        let dic = decompress_bundled_utf8(BUNDLED_EN_US_DIC_GZ, MAX_DICTIONARY_BYTES)
            .expect("bundled en_US Hunspell dictionary must decompress within resource limits");
        Self::from_aff_dic_bytes(&aff, &dic)
            .expect("bundled en_US Hunspell dictionary must parse within resource limits")
    }

    /// Parses a Hunspell `.aff` / `.dic` pair while enforcing [`MAX_DICTIONARY_BYTES`].
    pub fn from_aff_dic_bytes(aff: &str, dic: &str) -> Result<Self, ProofError> {
        let total_bytes = aff.len().saturating_add(dic.len());
        if total_bytes > MAX_DICTIONARY_BYTES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "dictionary size {total_bytes} bytes exceeds MAX_DICTIONARY_BYTES ({MAX_DICTIONARY_BYTES})"
            )));
        }

        let inner = spellbook::Dictionary::new(aff, dic)
            .map_err(|err| ProofError::InvalidDictionary(err.to_string()))?;
        let word_count = dic
            .lines()
            .skip(1)
            .filter(|line| !line.trim().is_empty())
            .count();
        Ok(Self { inner, word_count })
    }

    /// Returns an approximate count of stem entries in this dictionary's `.dic` table.
    #[must_use]
    pub const fn word_count(&self) -> usize {
        self.word_count
    }
}

impl DictionaryProvider for HunspellDictionary {
    fn check(&self, word: &str) -> bool {
        self.inner.check(word)
    }

    fn suggest(&self, word: &str, out: &mut Vec<String>) {
        self.inner.suggest(word, out);
        out.truncate(MAX_SUGGESTIONS_PER_WORD);
    }
}

/// Case-insensitive personal/document custom dictionary stored in deterministic sorted order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomDictionary {
    words: BTreeSet<String>,
}

impl CustomDictionary {
    /// Creates an empty custom dictionary.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Normalizes a custom dictionary word via trimming and Unicode lowercasing.
    #[must_use]
    pub fn normalize_word(word: &str) -> String {
        word.trim().to_lowercase()
    }

    /// Adds a word to the custom dictionary. Returns `false` if empty or already present.
    pub fn add(&mut self, word: &str) -> bool {
        let normalized = Self::normalize_word(word);
        if normalized.is_empty() {
            return false;
        }
        self.words.insert(normalized)
    }

    /// Removes a word from the custom dictionary.
    pub fn remove(&mut self, word: &str) -> bool {
        let normalized = Self::normalize_word(word);
        self.words.remove(&normalized)
    }

    /// Returns `true` when `word` matches an entry case-insensitively.
    #[must_use]
    pub fn contains(&self, word: &str) -> bool {
        let normalized = Self::normalize_word(word);
        !normalized.is_empty() && self.words.contains(&normalized)
    }

    /// Clears all custom dictionary entries.
    pub fn clear(&mut self) {
        self.words.clear();
    }

    /// Returns the number of entries in the custom dictionary.
    #[must_use]
    pub fn len(&self) -> usize {
        self.words.len()
    }

    /// Returns `true` when the custom dictionary contains no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Returns the sorted set of normalized custom words.
    #[must_use]
    pub fn words(&self) -> &BTreeSet<String> {
        &self.words
    }
}

/// Returns `true` when `token` looks like an HTTP/HTTPS/FTP/mailto URL or `www.` host.
#[must_use]
pub fn is_url(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ftp://")
        || lower.starts_with("ftps://")
        || lower.starts_with("mailto:")
    {
        return lower.len() > 7;
    }
    if let Some(rest) = lower.strip_prefix("www.") {
        return rest.contains('.') && !rest.starts_with('.') && !rest.ends_with('.');
    }
    false
}

/// Returns `true` when `token` looks like an email address (`local@domain.tld`).
#[must_use]
pub fn is_email(token: &str) -> bool {
    let Some((local, domain)) = token.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return false;
    }
    if token.chars().any(char::is_whitespace) {
        return false;
    }
    domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
}

/// Returns `true` when `token` represents a numeric literal, measurement, or currency figure.
#[must_use]
pub fn is_numeric_token(token: &str) -> bool {
    let mut has_digit = false;
    for ch in token.chars() {
        if ch.is_numeric() {
            has_digit = true;
            continue;
        }
        if !matches!(
            ch,
            '.' | ',' | '-' | '+' | '%' | '$' | '€' | '£' | '₩' | '¥' | '_'
        ) {
            return false;
        }
    }
    has_digit
}

/// Returns `true` when `token` looks like a hexadecimal identifier, color literal, or UUID.
#[must_use]
pub fn is_hex_id(token: &str) -> bool {
    if let Some(hex) = token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
    {
        return !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if let Some(hex) = token.strip_prefix('#') {
        return matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if is_uuid(token) {
        return true;
    }
    token.len() >= 6
        && token.bytes().all(|b| b.is_ascii_hexdigit())
        && token.bytes().any(|b| b.is_ascii_digit())
}

fn is_uuid(token: &str) -> bool {
    let segments: Vec<&str> = token.split('-').collect();
    if segments.len() != 5 {
        return false;
    }
    let expected = [8usize, 4, 4, 4, 12];
    segments
        .iter()
        .zip(expected)
        .all(|(seg, len)| seg.len() == len && seg.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Returns `true` when `token` should bypass spellchecking (URL, email, numeric, or hex ID).
#[must_use]
pub fn should_skip_token(token: &str) -> bool {
    is_url(token) || is_email(token) || is_numeric_token(token) || is_hex_id(token)
}

#[cfg(test)]
mod tests {
    use super::{DictionaryProvider, HunspellDictionary, is_numeric_token, should_skip_token};

    #[test]
    fn won_and_yen_currency_tokens_are_numeric_and_skipped() {
        assert!(is_numeric_token("₩15,000"));
        assert!(should_skip_token("₩15,000"));
        assert!(is_numeric_token("¥1,200"));
        assert!(should_skip_token("¥1,200"));
        assert!(!is_numeric_token("₩"));
        assert!(!is_numeric_token("¥"));
    }

    #[test]
    fn hangul_iconv_oconv_dictionary_checks_and_suggests() {
        let aff = "\
SET UTF-8
TRY 한글긇
ICONV 3
ICONV 한 \u{1112}\u{1161}\u{11AB}
ICONV 글 \u{1100}\u{1173}\u{11AF}
ICONV 한글 \u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}
OCONV 3
OCONV \u{1112}\u{1161}\u{11AB} 한
OCONV \u{1100}\u{1173}\u{11AF} 글
OCONV \u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF} 한글
";
        let dic = "1\n\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}\n";
        let dict = HunspellDictionary::from_aff_dic_bytes(aff, dic)
            .expect("synthetic Hangul dictionary parses");

        assert!(dict.check("한글"));
        assert!(!dict.check("한긇"));

        let mut suggestions = Vec::new();
        dict.suggest("한긇", &mut suggestions);
        assert!(
            suggestions.iter().any(|s| s == "한글"),
            "expected '한글' suggestion for '한긇', got {suggestions:?}"
        );
    }
}
