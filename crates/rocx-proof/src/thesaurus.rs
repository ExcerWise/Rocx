use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rocx_contracts::{ThesaurusEntry, ThesaurusSense};

use crate::ProofError;
pub use crate::bundled::BUNDLED_THESAURUS_LOCALES;
use crate::bundled::{BUNDLES, Bundle};
use crate::language::LanguageTag;
use crate::limits::{
    MAX_INSTALLED_DICTIONARIES, MAX_THESAURUS_BYTES, MAX_THESAURUS_RAW_IMPORT_BYTES,
    MAX_THESAURUS_SENSES, MAX_THESAURUS_SYNONYMS,
};
use crate::packs::{
    is_valid_canonical_bcp47, parse_strict_bcp47_tag, read_bounded_utf8_file_labeled,
    read_sorted_dir_entries, validate_dictionary_dir,
};

/// Pure-Rust offline MyThes `.dat` thesaurus index for a single locale.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThesaurusIndex {
    entries: BTreeMap<String, Vec<ThesaurusSense>>,
}

impl ThesaurusIndex {
    /// Parses a MyThes `.dat` payload into a deterministic [`ThesaurusIndex`].
    pub fn from_dat_str(raw: &str) -> Result<Self, ProofError> {
        if raw.len() > MAX_THESAURUS_BYTES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "thesaurus size {} bytes exceeds MAX_THESAURUS_BYTES ({MAX_THESAURUS_BYTES})",
                raw.len()
            )));
        }

        let content = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
        let mut lines = content
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .peekable();

        if let Some(&first) = lines.peek()
            && !first.contains('|')
            && is_encoding_header(first)
        {
            lines.next();
        }

        let mut entries: BTreeMap<String, Vec<ThesaurusSense>> = BTreeMap::new();
        while let Some(header_line) = lines.next() {
            let (headword, sense_count) = parse_entry_header(header_line)?;
            let mut senses = Vec::with_capacity(sense_count);
            for _ in 0..sense_count {
                let sense_line = lines.next().ok_or_else(|| {
                    ProofError::InvalidDictionary(format!(
                        "unexpected end of thesaurus while reading senses for '{headword}'"
                    ))
                })?;
                senses.push(parse_sense_line(sense_line, &headword)?);
            }
            let slot = entries.entry(headword).or_default();
            if slot.len().saturating_add(senses.len()) > MAX_THESAURUS_SENSES {
                return Err(ProofError::ResourceLimitExceeded(format!(
                    "thesaurus sense count exceeds MAX_THESAURUS_SENSES ({MAX_THESAURUS_SENSES})"
                )));
            }
            slot.extend(senses);
        }

        Ok(Self { entries })
    }

    /// Returns the number of distinct headwords indexed in this thesaurus.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when this index contains no headwords.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up `query` case-insensitively with deterministic morphological stem fallback.
    #[must_use]
    pub fn lookup(&self, query: &str, language: &LanguageTag) -> Option<ThesaurusEntry> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return None;
        }

        let lower = trimmed.to_lowercase();
        let (headword, raw_senses) = self.find_entry(&lower)?;
        let senses = raw_senses
            .iter()
            .map(|sense| ThesaurusSense {
                part_of_speech: sense.part_of_speech.clone(),
                meaning: apply_query_casing(trimmed, &sense.meaning),
                synonyms: sense
                    .synonyms
                    .iter()
                    .map(|syn| apply_query_casing(trimmed, syn))
                    .collect(),
                antonyms: sense
                    .antonyms
                    .iter()
                    .map(|ant| apply_query_casing(trimmed, ant))
                    .collect(),
            })
            .collect();

        Some(ThesaurusEntry {
            headword: headword.clone(),
            language: language.as_str().to_owned(),
            senses,
        })
    }

    fn find_entry(&self, lower_query: &str) -> Option<(&String, &Vec<ThesaurusSense>)> {
        if let Some(exact) = self.entries.get_key_value(lower_query) {
            return Some(exact);
        }
        for candidate in morphological_candidates(lower_query) {
            if let Some(matched) = self.entries.get_key_value(&candidate) {
                return Some(matched);
            }
        }
        None
    }
}

fn is_encoding_header(line: &str) -> bool {
    let upper = line.trim().to_ascii_uppercase();
    upper == "UTF-8"
        || upper == "UTF8"
        || upper == "SET UTF-8"
        || upper.starts_with("ISO8859")
        || upper.starts_with("ISO-8859")
        || upper == "KOI8-R"
}

/// Normalizes an upstream MyThes `.dat` byte payload (handling legacy encodings, glued POS labels,
/// empty headwords, and Rocx resource bounds) into canonical UTF-8 MyThes `.dat` text.
pub fn normalize_mythes_dat(raw_bytes: &[u8]) -> Result<String, ProofError> {
    if raw_bytes.len() > MAX_THESAURUS_RAW_IMPORT_BYTES {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "raw thesaurus size {} bytes exceeds MAX_THESAURUS_RAW_IMPORT_BYTES ({MAX_THESAURUS_RAW_IMPORT_BYTES})",
            raw_bytes.len()
        )));
    }

    let decoded = decode_mythes_bytes(raw_bytes)?;
    let content = decoded.strip_prefix('\u{FEFF}').unwrap_or(&decoded);
    let mut lines = content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .peekable();

    let mut had_non_empty_content = false;
    if let Some(&first) = lines.peek() {
        had_non_empty_content = true;
        if !first.contains('|') && is_encoding_header(first) {
            lines.next();
        }
    }

    let entries = parse_tolerant_mythes_entries(&mut lines)?;
    if entries.is_empty() {
        if had_non_empty_content && lines.peek().is_none() {
            // Encoding-only or empty payload is accepted only if there was no content after header;
            // wait: garbage non-empty lines already errored in parse_tolerant_mythes_entries.
            return Err(ProofError::InvalidDictionary(
                "thesaurus contains no valid entries".to_owned(),
            ));
        }
        return Err(ProofError::InvalidDictionary(
            "thesaurus contains no valid entries".to_owned(),
        ));
    }

    Ok(serialize_bounded_mythes(&entries))
}

fn decode_mythes_bytes(raw_bytes: &[u8]) -> Result<String, ProofError> {
    let bytes = raw_bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF])
        .unwrap_or(raw_bytes);
    let first_line = bytes
        .split(|&b| b == b'\n' || b == b'\r')
        .map(trim_ascii_bytes)
        .find(|line| !line.is_empty())
        .unwrap_or(&[]);

    if !first_line.contains(&b'|')
        && let Ok(header) = std::str::from_utf8(first_line)
    {
        let upper = header.trim().to_ascii_uppercase();
        let encoding = if upper.starts_with("ISO8859-15") || upper.starts_with("ISO-8859-15") {
            Some(encoding_rs::ISO_8859_15)
        } else if upper.starts_with("ISO8859-2") || upper.starts_with("ISO-8859-2") {
            Some(encoding_rs::ISO_8859_2)
        } else if upper.starts_with("ISO8859-1") || upper.starts_with("ISO-8859-1") {
            Some(encoding_rs::WINDOWS_1252)
        } else if upper == "KOI8-R" {
            Some(encoding_rs::KOI8_R)
        } else {
            None
        };
        if let Some(enc) = encoding {
            let (cow, _, _) = enc.decode(bytes);
            return Ok(cow.into_owned());
        }
    }

    String::from_utf8(bytes.to_vec()).map_err(|_| {
        ProofError::InvalidDictionary("thesaurus payload is not valid UTF-8".to_owned())
    })
}

fn trim_ascii_bytes(mut slice: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = slice.split_first() {
        if first.is_ascii_whitespace() {
            slice = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = slice.split_last() {
        if last.is_ascii_whitespace() {
            slice = rest;
        } else {
            break;
        }
    }
    slice
}

fn parse_tolerant_mythes_entries<'a, I>(
    lines: &mut std::iter::Peekable<I>,
) -> Result<BTreeMap<String, Vec<ThesaurusSense>>, ProofError>
where
    I: Iterator<Item = &'a str>,
{
    let mut entries: BTreeMap<String, Vec<ThesaurusSense>> = BTreeMap::new();
    while let Some(header_line) = lines.next() {
        let (word_raw, count_raw) = header_line.split_once('|').ok_or_else(|| {
            ProofError::InvalidDictionary(format!(
                "malformed thesaurus header line `{header_line}`"
            ))
        })?;
        let count: usize = count_raw.trim().parse().map_err(|_| {
            ProofError::InvalidDictionary(format!(
                "invalid sense count in thesaurus header `{header_line}`"
            ))
        })?;
        let headword = word_raw.trim().to_lowercase();
        let mut parsed_senses = Vec::new();
        for _ in 0..count {
            let sense_line = lines.next().ok_or_else(|| {
                ProofError::InvalidDictionary(format!(
                    "unexpected end of thesaurus while reading senses for `{headword}`"
                ))
            })?;
            if headword.is_empty() {
                continue;
            }
            if let Some(sense) = parse_tolerant_sense_line(sense_line, &headword) {
                parsed_senses.push(sense);
            }
        }
        if headword.is_empty() || parsed_senses.is_empty() {
            continue;
        }
        let slot = entries.entry(headword).or_default();
        for sense in parsed_senses {
            if slot.len() >= MAX_THESAURUS_SENSES {
                break;
            }
            slot.push(sense);
        }
    }
    Ok(entries)
}

fn parse_tolerant_sense_line(line: &str, headword: &str) -> Option<ThesaurusSense> {
    let (pos_raw, rest) = line.split_once('|')?;
    let (part_of_speech, glued_term) = normalize_pos_and_glued_term(pos_raw);
    let mut synonyms = Vec::new();
    let mut antonyms = Vec::new();
    let mut in_antonym_section = false;

    for raw_field in glued_term.into_iter().chain(rest.split('|')) {
        let field = raw_field.trim();
        if field.is_empty() {
            continue;
        }
        if is_antonym_section_marker(field) {
            in_antonym_section = true;
            continue;
        }
        if let Some(antonym) = strip_antonym_annotation(field) {
            push_term_capped(&mut antonyms, antonym, headword);
        } else if in_antonym_section {
            push_term_capped(&mut antonyms, clean_term_annotation(field), headword);
        } else {
            push_term_capped(&mut synonyms, clean_term_annotation(field), headword);
        }
    }

    if synonyms.is_empty() && antonyms.is_empty() {
        return None;
    }

    let meaning = synonyms
        .first()
        .or_else(|| antonyms.first())
        .cloned()
        .unwrap_or_default();
    Some(ThesaurusSense {
        part_of_speech,
        meaning,
        synonyms,
        antonyms,
    })
}

fn normalize_pos_and_glued_term(pos_raw: &str) -> (String, Option<&str>) {
    let trimmed = pos_raw.trim();
    let (label, glued) = if let Some(after_open) = trimmed.strip_prefix('(')
        && let Some((inner, after_close)) = after_open.split_once(')')
    {
        let tail = after_close.trim();
        (inner.trim(), (!tail.is_empty()).then_some(tail))
    } else {
        (trimmed, None)
    };
    let clean_label = label.replace('|', "").trim().to_owned();
    let pos = if clean_label.is_empty() || clean_label == "-" || clean_label == "--" {
        "term".to_owned()
    } else {
        clean_label
    };
    (pos, glued)
}

fn push_term_capped(target: &mut Vec<String>, term: &str, headword: &str) {
    let cleaned = term.trim();
    if cleaned.is_empty()
        || cleaned.eq_ignore_ascii_case(headword)
        || cleaned.to_lowercase() == headword
    {
        return;
    }
    if target.len() < MAX_THESAURUS_SYNONYMS && !target.iter().any(|existing| existing == cleaned) {
        target.push(cleaned.to_owned());
    }
}

fn serialize_bounded_mythes(entries: &BTreeMap<String, Vec<ThesaurusSense>>) -> String {
    let mut out = String::from("UTF-8\n");
    for (headword, senses) in entries {
        if senses.is_empty() {
            continue;
        }
        let mut block = format!("{headword}|{}\n", senses.len());
        for sense in senses {
            block.push('(');
            block.push_str(&sense.part_of_speech);
            block.push(')');
            for syn in &sense.synonyms {
                block.push('|');
                block.push_str(syn);
            }
            for ant in &sense.antonyms {
                block.push('|');
                block.push_str(ant);
                block.push_str(" (antonym)");
            }
            block.push('\n');
        }
        if out.len().saturating_add(block.len()) > MAX_THESAURUS_BYTES {
            break;
        }
        out.push_str(&block);
    }
    out
}

fn parse_entry_header(line: &str) -> Result<(String, usize), ProofError> {
    let (word_raw, count_raw) = line.split_once('|').ok_or_else(|| {
        ProofError::InvalidDictionary(format!("malformed thesaurus header line `{line}`"))
    })?;
    if count_raw.contains('|') {
        return Err(ProofError::InvalidDictionary(format!(
            "unexpected extra `|` in thesaurus header `{line}`"
        )));
    }
    let headword = word_raw.trim().to_lowercase();
    if headword.is_empty() {
        return Err(ProofError::InvalidDictionary(format!(
            "empty headword in thesaurus header `{line}`"
        )));
    }
    let count: usize = count_raw.trim().parse().map_err(|_| {
        ProofError::InvalidDictionary(format!("invalid sense count in thesaurus header `{line}`"))
    })?;
    if count == 0 {
        return Err(ProofError::InvalidDictionary(format!(
            "zero sense count in thesaurus header `{line}`"
        )));
    }
    if count > MAX_THESAURUS_SENSES {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "thesaurus sense count {count} exceeds MAX_THESAURUS_SENSES ({MAX_THESAURUS_SENSES})"
        )));
    }
    Ok((headword, count))
}

fn parse_sense_line(line: &str, headword: &str) -> Result<ThesaurusSense, ProofError> {
    let (pos_raw, rest) = line.split_once('|').ok_or_else(|| {
        ProofError::InvalidDictionary(format!("malformed thesaurus sense line `{line}`"))
    })?;
    let part_of_speech = pos_raw
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim()
        .to_owned();
    if part_of_speech.is_empty() {
        return Err(ProofError::InvalidDictionary(format!(
            "missing part-of-speech tag in thesaurus sense line `{line}`"
        )));
    }

    let mut synonyms = Vec::new();
    let mut antonyms = Vec::new();
    let mut in_antonym_section = false;

    for raw_field in rest.split('|') {
        let field = raw_field.trim();
        if field.is_empty() {
            continue;
        }
        if is_antonym_section_marker(field) {
            in_antonym_section = true;
            continue;
        }
        if let Some(antonym) = strip_antonym_annotation(field) {
            push_term_bounded(&mut antonyms, antonym, headword)?;
        } else if in_antonym_section {
            push_term_bounded(&mut antonyms, clean_term_annotation(field), headword)?;
        } else {
            push_term_bounded(&mut synonyms, clean_term_annotation(field), headword)?;
        }
    }

    if synonyms.is_empty() && antonyms.is_empty() {
        return Err(ProofError::InvalidDictionary(format!(
            "thesaurus sense line has no terms `{line}`"
        )));
    }

    let meaning = synonyms
        .first()
        .or_else(|| antonyms.first())
        .cloned()
        .unwrap_or_default();

    Ok(ThesaurusSense {
        part_of_speech,
        meaning,
        synonyms,
        antonyms,
    })
}

fn push_term_bounded(
    target: &mut Vec<String>,
    term: &str,
    headword: &str,
) -> Result<(), ProofError> {
    let cleaned = term.trim();
    if cleaned.is_empty() || cleaned.eq_ignore_ascii_case(headword) {
        return Ok(());
    }
    if !target.iter().any(|existing| existing == cleaned) {
        if target.len() >= MAX_THESAURUS_SYNONYMS {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "thesaurus term count exceeds MAX_THESAURUS_SYNONYMS ({MAX_THESAURUS_SYNONYMS})"
            )));
        }
        target.push(cleaned.to_owned());
    }
    Ok(())
}

fn is_antonym_section_marker(field: &str) -> bool {
    field.eq_ignore_ascii_case("(antonym)") || field.eq_ignore_ascii_case("(ant)")
}

fn strip_antonym_annotation(field: &str) -> Option<&str> {
    const SUFFIXES: [&str; 2] = ["(antonym)", "(ant)"];
    let lower = field.to_ascii_lowercase();
    for marker in SUFFIXES {
        if lower.ends_with(marker) {
            let cut = field.len().saturating_sub(marker.len());
            return Some(field[..cut].trim());
        }
        if lower.starts_with(marker) {
            return Some(field[marker.len()..].trim());
        }
    }
    None
}

fn clean_term_annotation(field: &str) -> &str {
    const ANNOTATIONS: [&str; 3] = ["(generic term)", "(related term)", "(similar term)"];
    let lower = field.to_ascii_lowercase();
    for marker in ANNOTATIONS {
        if lower.ends_with(marker) {
            let cut = field.len().saturating_sub(marker.len());
            return field[..cut].trim();
        }
    }
    field.trim()
}

/// Applies the capitalization pattern of `query` (`UPPER`, `Title`, or `lower`) to `candidate`.
#[must_use]
pub fn apply_query_casing(query: &str, candidate: &str) -> String {
    if query.is_empty() || candidate.is_empty() {
        return candidate.to_owned();
    }

    let mut alpha_count = 0usize;
    let mut all_upper = true;
    let mut first_upper = false;

    for ch in query.chars() {
        if !ch.is_alphabetic() {
            continue;
        }
        if alpha_count == 0 {
            first_upper = ch.is_uppercase();
        }
        if !ch.is_uppercase() {
            all_upper = false;
        }
        alpha_count += 1;
    }

    if alpha_count >= 2 && all_upper {
        return candidate.to_uppercase();
    }
    if first_upper {
        return title_case_first_char(candidate);
    }
    candidate.to_lowercase()
}

fn title_case_first_char(candidate: &str) -> String {
    let mut chars = candidate.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(candidate.len());
    for uc in first.to_uppercase() {
        out.push(uc);
    }
    for ch in chars {
        for lc in ch.to_lowercase() {
            out.push(lc);
        }
    }
    out
}

fn morphological_candidates(word: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (suffix, replacement) in [
        ("ies", "y"),
        ("ied", "y"),
        ("ier", "y"),
        ("iest", "y"),
        ("ily", "y"),
    ] {
        if let Some(stem) = word.strip_suffix(suffix)
            && stem.chars().count() >= 2
        {
            push_unique(&mut out, format!("{stem}{replacement}"));
        }
    }

    if let Some(stem) = word.strip_suffix("es")
        && stem.chars().count() >= 2
    {
        push_unique(&mut out, stem.to_owned());
        push_unique(&mut out, format!("{stem}e"));
    }
    if let Some(stem) = word.strip_suffix('s')
        && !word.ends_with("ss")
        && stem.chars().count() >= 2
    {
        push_unique(&mut out, stem.to_owned());
    }

    for suffix in ["ing", "ed", "er", "est"] {
        if let Some(stem) = word.strip_suffix(suffix)
            && stem.chars().count() >= 2
        {
            push_stem_variants(&mut out, stem, suffix == "ing");
        }
    }

    if let Some(stem) = word.strip_suffix("ly")
        && stem.chars().count() >= 2
    {
        push_unique(&mut out, stem.to_owned());
        push_unique(&mut out, format!("{stem}e"));
        if let Some(base) = stem.strip_suffix("al")
            && base.ends_with("ic")
        {
            push_unique(&mut out, base.to_owned());
        }
    }
    if let Some(stem) = word.strip_suffix("en")
        && stem.chars().count() >= 3
    {
        push_unique(&mut out, stem.to_owned());
    }
    if let Some(stem) = word.strip_suffix('e')
        && stem.chars().count() >= 3
    {
        push_unique(&mut out, stem.to_owned());
    }
    out
}

fn push_stem_variants(out: &mut Vec<String>, stem: &str, allow_y_to_ie: bool) {
    if ends_with_doubled_consonant(stem) {
        push_unique(out, stem.to_owned());
        push_unique(out, stem[..stem.len() - 1].to_owned());
        return;
    }
    if ends_with_single_vowel_single_consonant(stem) {
        push_unique(out, format!("{stem}e"));
        push_unique(out, stem.to_owned());
    } else {
        push_unique(out, stem.to_owned());
        push_unique(out, format!("{stem}e"));
    }
    if allow_y_to_ie && let Some(prefix) = stem.strip_suffix('y') {
        push_unique(out, format!("{prefix}ie"));
    }
}

fn push_unique(out: &mut Vec<String>, candidate: String) {
    if !candidate.is_empty() && !out.iter().any(|existing| existing == &candidate) {
        out.push(candidate);
    }
}

fn is_ascii_consonant(b: u8) -> bool {
    b.is_ascii_lowercase() && !matches!(b, b'a' | b'e' | b'i' | b'o' | b'u')
}

fn ends_with_doubled_consonant(stem: &str) -> bool {
    let bytes = stem.as_bytes();
    let len = bytes.len();
    len >= 3 && bytes[len - 1] == bytes[len - 2] && is_ascii_consonant(bytes[len - 1])
}

fn ends_with_single_vowel_single_consonant(stem: &str) -> bool {
    let bytes = stem.as_bytes();
    let len = bytes.len();
    if len < 2 {
        return false;
    }
    let last = bytes[len - 1];
    let prev = bytes[len - 2];
    let prev_is_vowel = matches!(prev, b'a' | b'e' | b'i' | b'o' | b'u');
    let before_prev_is_vowel =
        len >= 3 && matches!(bytes[len - 3], b'a' | b'e' | b'i' | b'o' | b'u');
    is_ascii_consonant(last) && prev_is_vowel && !before_prev_is_vowel
}

#[derive(Debug, Clone)]
enum IndexSource {
    Bundled(&'static Bundle),
    Registered(Arc<ThesaurusIndex>),
}

impl IndexSource {
    fn index(&self) -> &Arc<ThesaurusIndex> {
        match self {
            Self::Bundled(bundle) => &bundle.thesaurus,
            Self::Registered(index) => index,
        }
    }
}

/// Registry of shared offline MyThes indexes and user-installed overrides.
#[derive(Debug, Clone, Default)]
pub struct ThesaurusRegistry {
    bundled: BTreeMap<String, IndexSource>,
    user: BTreeMap<String, Arc<ThesaurusIndex>>,
}

impl ThesaurusRegistry {
    /// Creates an empty thesaurus registry.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Registers all offline thesauri without inflating them until lookup.
    #[must_use]
    pub fn with_bundled_packs() -> Self {
        let bundled = BUNDLES
            .iter()
            .map(|b| (b.thesaurus_key.to_owned(), IndexSource::Bundled(b)))
            .collect();
        Self {
            bundled,
            user: BTreeMap::new(),
        }
    }

    /// Returns the number of distinct active thesaurus packs.
    #[must_use]
    pub fn len(&self) -> usize {
        self.all_language_keys().len()
    }

    /// Returns `true` when no thesaurus packs are installed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bundled.is_empty() && self.user.is_empty()
    }

    /// Returns an exact-match thesaurus index for canonical `language`, preferring user overrides.
    #[must_use]
    pub fn get(&self, language: &str) -> Option<&Arc<ThesaurusIndex>> {
        self.user
            .get(language)
            .or_else(|| self.bundled.get(language).map(IndexSource::index))
    }

    /// Returns `true` when `language` is installed as a user thesaurus override/pack.
    #[must_use]
    pub fn is_user_installed(&self, language: &str) -> bool {
        self.user.contains_key(language)
    }

    /// Returns all user-installed thesaurus canonical language tags in sorted order.
    #[must_use]
    pub fn user_installed_locales(&self) -> Vec<String> {
        self.user.keys().cloned().collect()
    }

    /// Resolves a thesaurus index using exact tag, primary subtag, `en-* -> en-US`, and prefix fallback.
    #[must_use]
    pub fn resolve(&self, tag: &LanguageTag) -> Option<&ThesaurusIndex> {
        if let Some(exact) = self.user.get(tag.as_str()) {
            return Some(exact.as_ref());
        }
        let primary = tag.language();
        if let Some(user_base) = self.user.get(primary) {
            return Some(user_base.as_ref());
        }
        if let Some(bundled_exact) = self.bundled.get(tag.as_str()) {
            return Some(bundled_exact.index().as_ref());
        }
        if let Some(bundled_base) = self.bundled.get(primary) {
            return Some(bundled_base.index().as_ref());
        }
        if primary == "en"
            && let Some(en_us) = self.get("en-US")
        {
            return Some(en_us.as_ref());
        }
        let prefix = format!("{primary}-");
        if let Some((_, user_idx)) = self.user.iter().find(|(key, _)| key.starts_with(&prefix)) {
            return Some(user_idx.as_ref());
        }
        self.bundled
            .iter()
            .find(|(key, _)| key.starts_with(&prefix))
            .map(|(_, idx)| idx.index().as_ref())
    }

    /// Returns `true` when a thesaurus index can be resolved for `tag`.
    #[must_use]
    pub fn has_pack(&self, tag: &LanguageTag) -> bool {
        self.bundled.contains_key(tag.language()) || self.resolve(tag).is_some()
    }

    /// Looks up `query` in the thesaurus resolved for `language`.
    #[must_use]
    pub fn lookup(&self, query: &str, language: &LanguageTag) -> Option<ThesaurusEntry> {
        self.resolve(language)
            .and_then(|index| index.lookup(query, language))
    }

    /// Registers or replaces a built-in/extension thesaurus index after validating tag and bounds.
    pub fn register(
        &mut self,
        language: LanguageTag,
        index: Arc<ThesaurusIndex>,
    ) -> Result<(), ProofError> {
        let tag_str = language.as_str();
        if !is_valid_canonical_bcp47(tag_str) {
            return Err(ProofError::InvalidDictionary(format!(
                "invalid BCP-47 language tag '{tag_str}'"
            )));
        }
        let is_new_slot = !self.bundled.contains_key(tag_str) && !self.user.contains_key(tag_str);
        if is_new_slot && self.len() >= MAX_INSTALLED_DICTIONARIES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "installed thesaurus pack count exceeds MAX_INSTALLED_DICTIONARIES ({MAX_INSTALLED_DICTIONARIES})"
            )));
        }
        self.bundled
            .insert(tag_str.to_owned(), IndexSource::Registered(index));
        Ok(())
    }

    /// Installs or replaces a user thesaurus `.dat` pack after validating tag, bounds, and syntax.
    pub fn install_user_thesaurus(
        &mut self,
        language: LanguageTag,
        raw: &str,
    ) -> Result<(), ProofError> {
        let tag_str = language.as_str();
        if !is_valid_canonical_bcp47(tag_str) {
            return Err(ProofError::InvalidDictionary(format!(
                "invalid BCP-47 language tag '{tag_str}'"
            )));
        }

        let is_new_slot = !self.bundled.contains_key(tag_str) && !self.user.contains_key(tag_str);
        if is_new_slot && self.len() >= MAX_INSTALLED_DICTIONARIES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "installed thesaurus pack count exceeds MAX_INSTALLED_DICTIONARIES ({MAX_INSTALLED_DICTIONARIES})"
            )));
        }

        let index = Arc::new(ThesaurusIndex::from_dat_str(raw)?);
        self.user.insert(tag_str.to_owned(), index);
        Ok(())
    }

    /// Removes a user-installed thesaurus pack, reverting to bundled if present.
    pub fn remove_user_thesaurus(&mut self, language: &LanguageTag) -> Result<bool, ProofError> {
        let key = language.as_str();
        if self.user.remove(key).is_some() {
            return Ok(true);
        }
        if self.bundled.contains_key(key) {
            return Err(ProofError::InvalidDictionary(format!(
                "cannot remove bundled thesaurus pack '{key}'"
            )));
        }
        Ok(false)
    }

    /// Atomically loads `thesaurus_<lang>.dat` files from `dir`, ignoring unrelated files and subdirectories.
    pub fn load_user_thesauri_from_dir(
        &mut self,
        dir: &Path,
    ) -> Result<Vec<LanguageTag>, ProofError> {
        if !validate_dictionary_dir(dir)? {
            return Ok(Vec::new());
        }

        let entries = collect_sorted_thesaurus_files(dir)?;
        let mut projected_keys = self.all_language_keys();
        for (tag, _) in &entries {
            projected_keys.insert(tag.as_str().to_owned());
        }
        if projected_keys.len() > MAX_INSTALLED_DICTIONARIES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "installed thesaurus pack count exceeds MAX_INSTALLED_DICTIONARIES ({MAX_INSTALLED_DICTIONARIES})"
            )));
        }

        let mut staged = Vec::with_capacity(entries.len());
        for (tag, path) in entries {
            let raw =
                read_bounded_utf8_file_labeled(&path, MAX_THESAURUS_BYTES, "MAX_THESAURUS_BYTES")?;
            let index = Arc::new(ThesaurusIndex::from_dat_str(&raw)?);
            staged.push((tag, index));
        }

        let mut loaded = Vec::with_capacity(staged.len());
        for (tag, index) in staged {
            self.user.insert(tag.as_str().to_owned(), index);
            loaded.push(tag);
        }
        Ok(loaded)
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

fn collect_sorted_thesaurus_files(dir: &Path) -> Result<Vec<(LanguageTag, PathBuf)>, ProofError> {
    let entries = read_sorted_dir_entries(dir)?;
    let mut selected: BTreeMap<String, (LanguageTag, PathBuf)> = BTreeMap::new();

    for (file_name, path) in entries {
        let Some(stem) = split_thesaurus_filename(&file_name)? else {
            continue;
        };
        let meta = std::fs::symlink_metadata(&path).map_err(|err| {
            ProofError::InvalidDictionary(format!("failed to stat `{}`: {err}", path.display()))
        })?;
        if meta.file_type().is_symlink() {
            return Err(ProofError::InvalidDictionary(format!(
                "symbolic links are not permitted in dictionary directory: `{}`",
                path.display()
            )));
        }
        if !meta.is_file() {
            return Err(ProofError::InvalidDictionary(format!(
                "non-regular file is not permitted in dictionary directory: `{}`",
                path.display()
            )));
        }

        let tag = parse_strict_bcp47_tag(stem)?;
        let key = tag.as_str().to_owned();
        if selected.contains_key(&key) {
            return Err(ProofError::InvalidDictionary(format!(
                "duplicate thesaurus file `{}` for '{key}'",
                path.display()
            )));
        }
        selected.insert(key, (tag, path));
    }

    Ok(selected.into_values().collect())
}

fn split_thesaurus_filename(file_name: &str) -> Result<Option<&str>, ProofError> {
    let Some(without_prefix) = file_name.strip_prefix("thesaurus_") else {
        return Ok(None);
    };
    let Some(stem) = without_prefix.strip_suffix(".dat") else {
        return Ok(None);
    };
    if stem.is_empty() {
        return Err(ProofError::InvalidDictionary(
            "thesaurus filename missing language tag".to_owned(),
        ));
    }
    Ok(Some(stem))
}

#[cfg(test)]
mod tests;
