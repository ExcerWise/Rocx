use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use rocx_contracts::{ThesaurusEntry, ThesaurusSense};

use crate::ProofError;
use crate::hunspell::decompress_bundled_utf8;
use crate::language::LanguageTag;
use crate::limits::{
    MAX_INSTALLED_DICTIONARIES, MAX_THESAURUS_BYTES, MAX_THESAURUS_RAW_IMPORT_BYTES,
    MAX_THESAURUS_SENSES, MAX_THESAURUS_SYNONYMS,
};
use crate::packs::{
    is_valid_canonical_bcp47, parse_strict_bcp47_tag, read_bounded_utf8_file_labeled,
    read_sorted_dir_entries, validate_dictionary_dir,
};

/// Canonical BCP-47 primary language tags for all 4 bundled offline MyThes thesaurus packs.
pub const BUNDLED_THESAURUS_LOCALES: [&str; 4] = ["en", "de", "fr", "es"];

const BUNDLED_THES_EN_GZ: &[u8] = include_bytes!("../assets/thesaurus_en.dat.gz");
const BUNDLED_THES_DE_GZ: &[u8] = include_bytes!("../assets/thesaurus_de.dat.gz");
const BUNDLED_THES_FR_GZ: &[u8] = include_bytes!("../assets/thesaurus_fr.dat.gz");
const BUNDLED_THES_ES_GZ: &[u8] = include_bytes!("../assets/thesaurus_es.dat.gz");

static THES_CACHE_EN: OnceLock<Option<Arc<ThesaurusIndex>>> = OnceLock::new();
static THES_CACHE_DE: OnceLock<Option<Arc<ThesaurusIndex>>> = OnceLock::new();
static THES_CACHE_FR: OnceLock<Option<Arc<ThesaurusIndex>>> = OnceLock::new();
static THES_CACHE_ES: OnceLock<Option<Arc<ThesaurusIndex>>> = OnceLock::new();

fn cached_bundled_thesaurus(
    slot: &OnceLock<Option<Arc<ThesaurusIndex>>>,
    gz_bytes: &[u8],
) -> Option<Arc<ThesaurusIndex>> {
    slot.get_or_init(|| {
        let raw = decompress_bundled_utf8(gz_bytes, MAX_THESAURUS_BYTES).ok()?;
        ThesaurusIndex::from_dat_str(&raw).ok().map(Arc::new)
    })
    .clone()
}

fn bundled_thesaurus_for_locale(locale: &str) -> Option<Arc<ThesaurusIndex>> {
    match locale {
        "en" => cached_bundled_thesaurus(&THES_CACHE_EN, BUNDLED_THES_EN_GZ),
        "de" => cached_bundled_thesaurus(&THES_CACHE_DE, BUNDLED_THES_DE_GZ),
        "fr" => cached_bundled_thesaurus(&THES_CACHE_FR, BUNDLED_THES_FR_GZ),
        "es" => cached_bundled_thesaurus(&THES_CACHE_ES, BUNDLED_THES_ES_GZ),
        _ => None,
    }
}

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
    let bytes = raw_bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw_bytes);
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
            ProofError::InvalidDictionary(format!("malformed thesaurus header line `{header_line}`"))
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

/// Registry managing bundled `OnceLock`-cached MyThes indices and user-installed `.dat` overrides.
#[derive(Debug, Clone, Default)]
pub struct ThesaurusRegistry {
    bundled: BTreeMap<String, Arc<ThesaurusIndex>>,
    user: BTreeMap<String, Arc<ThesaurusIndex>>,
}

impl ThesaurusRegistry {
    /// Creates an empty thesaurus registry.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Creates a registry populated with all 4 cached bundled offline MyThes datasets (`en`, `de`, `fr`, `es`).
    #[must_use]
    pub fn with_bundled_packs() -> Self {
        let mut bundled = BTreeMap::new();
        for locale in BUNDLED_THESAURUS_LOCALES {
            if let Some(index) = bundled_thesaurus_for_locale(locale) {
                bundled.insert(locale.to_owned(), index);
            }
        }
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
            .or_else(|| self.bundled.get(language))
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
            return Some(bundled_exact.as_ref());
        }
        if let Some(bundled_base) = self.bundled.get(primary) {
            return Some(bundled_base.as_ref());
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
            .map(|(_, idx)| idx.as_ref())
    }

    /// Returns `true` when a thesaurus index can be resolved for `tag`.
    #[must_use]
    pub fn has_pack(&self, tag: &LanguageTag) -> bool {
        self.resolve(tag).is_some()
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
        self.bundled.insert(tag_str.to_owned(), index);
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
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    use super::{
        BUNDLED_THESAURUS_LOCALES, ThesaurusIndex, ThesaurusRegistry, apply_query_casing,
        normalize_mythes_dat,
    };
    use crate::{
        LanguageTag, MAX_INSTALLED_DICTIONARIES, MAX_THESAURUS_BYTES,
        MAX_THESAURUS_RAW_IMPORT_BYTES, MAX_THESAURUS_SENSES, MAX_THESAURUS_SYNONYMS, ProofEngine,
        ProofError,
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
            .find(|s| s.part_of_speech == "adj")
            .expect("fast adj sense");
        assert!(adj.synonyms.iter().any(|s| s == "quick"));
        assert!(adj.synonyms.iter().any(|s| s == "rapid"));
        assert!(adj.antonyms.iter().any(|a| a == "slow"));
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
                .is_none()
        );

        for pack in engine.list_dictionary_packs() {
            let expected = matches!(
                pack.language.as_str(),
                "de-DE" | "en-GB" | "en-US" | "es-ES" | "fr-FR"
            );
            assert_eq!(
                pack.has_thesaurus, expected,
                "unexpected has_thesaurus for {}",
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
            "fast", "Running", "HAPPY", "making", "stopped", "carries", "good", "bad", "large",
            "small",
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
            syns_idx.lookup("term", &LanguageTag::en_us()).unwrap().senses[0]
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
}
