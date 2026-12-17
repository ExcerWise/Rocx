use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use crate::ProofError;
use crate::hunspell::should_skip_token;
use crate::language::LanguageTag;
use crate::limits::{MAX_HYPHEN_PATTERNS_BYTES, MAX_HYPHEN_WORD_CHARS, MAX_INSTALLED_DICTIONARIES};
use crate::packs::{
    is_valid_canonical_bcp47, parse_strict_bcp47_tag, read_bounded_utf8_file_labeled,
    read_sorted_dir_entries, validate_dictionary_dir,
};

/// Canonical BCP-47 language tags for all 8 bundled offline Liang hyphenation packs.
pub const BUNDLED_HYPHEN_LOCALES: [&str; 8] = [
    "en-US", "en-GB", "de-DE", "fr-FR", "es-ES", "it-IT", "pt-BR", "nl-NL",
];

const BUNDLED_HYPH_EN_US: &str = include_str!("../assets/hyph_en_US.pat");
const BUNDLED_HYPH_EN_GB: &str = include_str!("../assets/hyph_en_GB.pat");
const BUNDLED_HYPH_DE_DE: &str = include_str!("../assets/hyph_de_DE.pat");
const BUNDLED_HYPH_FR_FR: &str = include_str!("../assets/hyph_fr_FR.pat");
const BUNDLED_HYPH_ES_ES: &str = include_str!("../assets/hyph_es_ES.pat");
const BUNDLED_HYPH_IT_IT: &str = include_str!("../assets/hyph_it_IT.pat");
const BUNDLED_HYPH_PT_BR: &str = include_str!("../assets/hyph_pt_BR.pat");
const BUNDLED_HYPH_NL_NL: &str = include_str!("../assets/hyph_nl_NL.pat");

static HYPH_CACHE_EN_US: OnceLock<Option<Arc<LiangHyphenator>>> = OnceLock::new();
static HYPH_CACHE_EN_GB: OnceLock<Option<Arc<LiangHyphenator>>> = OnceLock::new();
static HYPH_CACHE_DE_DE: OnceLock<Option<Arc<LiangHyphenator>>> = OnceLock::new();
static HYPH_CACHE_FR_FR: OnceLock<Option<Arc<LiangHyphenator>>> = OnceLock::new();
static HYPH_CACHE_ES_ES: OnceLock<Option<Arc<LiangHyphenator>>> = OnceLock::new();
static HYPH_CACHE_IT_IT: OnceLock<Option<Arc<LiangHyphenator>>> = OnceLock::new();
static HYPH_CACHE_PT_BR: OnceLock<Option<Arc<LiangHyphenator>>> = OnceLock::new();
static HYPH_CACHE_NL_NL: OnceLock<Option<Arc<LiangHyphenator>>> = OnceLock::new();

fn cached_bundled_hyphenator(
    slot: &OnceLock<Option<Arc<LiangHyphenator>>>,
    raw: &str,
) -> Option<Arc<LiangHyphenator>> {
    slot.get_or_init(|| LiangHyphenator::from_pattern_str(raw).ok().map(Arc::new))
        .clone()
}

fn bundled_hyphenator_for_locale(locale: &str) -> Option<Arc<LiangHyphenator>> {
    match locale {
        "en-US" => cached_bundled_hyphenator(&HYPH_CACHE_EN_US, BUNDLED_HYPH_EN_US),
        "en-GB" => cached_bundled_hyphenator(&HYPH_CACHE_EN_GB, BUNDLED_HYPH_EN_GB),
        "de-DE" => cached_bundled_hyphenator(&HYPH_CACHE_DE_DE, BUNDLED_HYPH_DE_DE),
        "fr-FR" => cached_bundled_hyphenator(&HYPH_CACHE_FR_FR, BUNDLED_HYPH_FR_FR),
        "es-ES" => cached_bundled_hyphenator(&HYPH_CACHE_ES_ES, BUNDLED_HYPH_ES_ES),
        "it-IT" => cached_bundled_hyphenator(&HYPH_CACHE_IT_IT, BUNDLED_HYPH_IT_IT),
        "pt-BR" => cached_bundled_hyphenator(&HYPH_CACHE_PT_BR, BUNDLED_HYPH_PT_BR),
        "nl-NL" => cached_bundled_hyphenator(&HYPH_CACHE_NL_NL, BUNDLED_HYPH_NL_NL),
        _ => None,
    }
}

/// Per-word hyphenation constraints applied by [`LiangHyphenator::hyphenate_word`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HyphenationWordOptions {
    /// Minimum word character count required before automatic hyphenation applies.
    pub min_word_length: u8,
    /// Minimum Unicode scalar characters required before a split offset.
    pub min_leading_chars: u8,
    /// Minimum Unicode scalar characters required after a split offset.
    pub min_trailing_chars: u8,
    /// Whether ALL-CAPS words are eligible for automatic hyphenation.
    pub hyphenate_caps: bool,
}

impl Default for HyphenationWordOptions {
    fn default() -> Self {
        Self {
            min_word_length: 5,
            min_leading_chars: 2,
            min_trailing_chars: 2,
            hyphenate_caps: true,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct TrieNode {
    children: Vec<(char, u32)>,
    weights: Option<Vec<u8>>,
}

impl TrieNode {
    fn find_child(&self, ch: char) -> Option<u32> {
        self.children
            .binary_search_by_key(&ch, |(existing, _)| *existing)
            .ok()
            .map(|pos| self.children[pos].1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParseSection {
    TopLevel,
    Patterns,
    Hyphenation,
}

#[derive(Debug, Clone, Copy)]
struct SegmentLimits {
    total_word_len: usize,
    min_word_length: u8,
    min_lead: usize,
    min_trail: usize,
}

/// Pure-Rust Knuth-Liang automatic hyphenation engine for a single locale.
#[derive(Debug, Clone)]
pub struct LiangHyphenator {
    nodes: Vec<TrieNode>,
    exceptions: BTreeMap<String, Vec<usize>>,
    left_hyphen_min: Option<u8>,
    right_hyphen_min: Option<u8>,
    content_hash: u64,
}

impl Default for LiangHyphenator {
    fn default() -> Self {
        Self {
            nodes: vec![TrieNode::default()],
            exceptions: BTreeMap::new(),
            left_hyphen_min: None,
            right_hyphen_min: None,
            content_hash: 0,
        }
    }
}

fn fnv1a_mix_bytes(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x0100_0000_01b3);
    }
}

fn compute_hyphenator_content_hash(hyph: &LiangHyphenator) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    fnv1a_mix_bytes(
        &mut h,
        &[
            hyph.left_hyphen_min.unwrap_or(0),
            u8::from(hyph.left_hyphen_min.is_some()),
            hyph.right_hyphen_min.unwrap_or(0),
            u8::from(hyph.right_hyphen_min.is_some()),
        ],
    );
    fnv1a_mix_bytes(&mut h, &(hyph.exceptions.len() as u64).to_le_bytes());
    for (word, breaks) in &hyph.exceptions {
        fnv1a_mix_bytes(&mut h, &(word.len() as u64).to_le_bytes());
        fnv1a_mix_bytes(&mut h, word.as_bytes());
        fnv1a_mix_bytes(&mut h, &(breaks.len() as u64).to_le_bytes());
        for &pos in breaks {
            fnv1a_mix_bytes(&mut h, &(pos as u64).to_le_bytes());
        }
    }
    fnv1a_mix_bytes(&mut h, &(hyph.nodes.len() as u64).to_le_bytes());
    for node in &hyph.nodes {
        fnv1a_mix_bytes(&mut h, &(node.children.len() as u64).to_le_bytes());
        for &(ch, idx) in &node.children {
            fnv1a_mix_bytes(&mut h, &u32::from(ch).to_le_bytes());
            fnv1a_mix_bytes(&mut h, &idx.to_le_bytes());
        }
        match &node.weights {
            Some(w) => {
                fnv1a_mix_bytes(&mut h, &[1]);
                fnv1a_mix_bytes(&mut h, &(w.len() as u64).to_le_bytes());
                fnv1a_mix_bytes(&mut h, w);
            }
            None => fnv1a_mix_bytes(&mut h, &[0]),
        }
    }
    h
}

impl LiangHyphenator {
    /// Parses TeX/LibreOffice `.pat`/`.dic` UTF-8 pattern and exception definitions.
    pub fn from_pattern_str(raw: &str) -> Result<Self, ProofError> {
        if raw.len() > MAX_HYPHEN_PATTERNS_BYTES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "hyphenation patterns size {} bytes exceeds MAX_HYPHEN_PATTERNS_BYTES ({MAX_HYPHEN_PATTERNS_BYTES})",
                raw.len()
            )));
        }

        let content = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
        let mut engine = Self::default();
        let mut section = ParseSection::TopLevel;

        for raw_line in content.lines() {
            let line = strip_pattern_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            section = engine.parse_line(line, section)?;
        }

        if section != ParseSection::TopLevel {
            return Err(ProofError::InvalidDictionary(
                "unclosed TeX hyphenation block (`{` without matching `}`)".to_owned(),
            ));
        }

        engine.content_hash = compute_hyphenator_content_hash(&engine);
        Ok(engine)
    }

    /// Returns a deterministic content hash over all parsed patterns, exceptions, and limits.
    #[must_use]
    pub const fn content_hash(&self) -> u64 {
        self.content_hash
    }

    /// Returns the optional `LEFTHYPHENMIN` value declared in the pattern header.
    #[must_use]
    pub const fn left_hyphen_min(&self) -> Option<u8> {
        self.left_hyphen_min
    }

    /// Returns the optional `RIGHTHYPHENMIN` value declared in the pattern header.
    #[must_use]
    pub const fn right_hyphen_min(&self) -> Option<u8> {
        self.right_hyphen_min
    }

    /// Returns sorted UTF-8 byte split offsets strictly inside `word` permitted for hyphenation.
    #[must_use]
    pub fn hyphenate_word(&self, word: &str, opts: HyphenationWordOptions) -> Vec<usize> {
        if word.is_empty() || should_skip_token(word) {
            return Vec::new();
        }
        if !opts.hyphenate_caps && is_all_caps_word(word) {
            return Vec::new();
        }

        let total_chars = word.chars().count();
        if total_chars < usize::from(opts.min_word_length) || total_chars > MAX_HYPHEN_WORD_CHARS {
            return Vec::new();
        }

        let min_lead = usize::from(opts.min_leading_chars)
            .max(usize::from(self.left_hyphen_min.unwrap_or(0)))
            .max(1);
        let min_trail = usize::from(opts.min_trailing_chars)
            .max(usize::from(self.right_hyphen_min.unwrap_or(0)))
            .max(1);

        let limits = SegmentLimits {
            total_word_len: word.len(),
            min_word_length: opts.min_word_length,
            min_lead,
            min_trail,
        };

        let mut breaks = BTreeSet::new();
        let mut seg_start = 0usize;

        for (idx, ch) in word.char_indices() {
            if ch == '-' {
                let seg = &word[seg_start..idx];
                self.hyphenate_segment(seg_start, seg, limits, &mut breaks);
                if has_non_hyphen_before(word, idx) && has_non_hyphen_after(word, idx + 1) {
                    breaks.insert(idx + 1);
                }
                seg_start = idx + 1;
            }
        }

        self.hyphenate_segment(seg_start, &word[seg_start..], limits, &mut breaks);

        breaks.into_iter().collect()
    }

    fn parse_line(
        &mut self,
        line: &str,
        mut section: ParseSection,
    ) -> Result<ParseSection, ProofError> {
        if section == ParseSection::TopLevel {
            if is_ignored_header_directive(line) {
                return Ok(section);
            }
            if self.try_parse_hyphen_min(line)? {
                return Ok(section);
            }
            if let Some(rest) = strip_tex_block_start(line, "\\patterns") {
                section = ParseSection::Patterns;
                return self.parse_block_tokens(rest, section);
            }
            if let Some(rest) = strip_tex_block_start(line, "\\hyphenation") {
                section = ParseSection::Hyphenation;
                return self.parse_block_tokens(rest, section);
            }
            for token in line.split_ascii_whitespace() {
                self.parse_top_level_token(token)?;
            }
            return Ok(section);
        }

        self.parse_block_tokens(line, section)
    }

    fn parse_top_level_token(&mut self, token: &str) -> Result<(), ProofError> {
        if token.contains('{') || token.contains('}') {
            return Err(ProofError::InvalidDictionary(format!(
                "unexpected brace in hyphenation token `{token}`"
            )));
        }
        if token.contains('-') && !token.chars().any(|c| c.is_ascii_digit()) {
            self.insert_exception(token)
        } else {
            self.insert_pattern(token)
        }
    }

    fn parse_block_tokens(
        &mut self,
        rest: &str,
        section: ParseSection,
    ) -> Result<ParseSection, ProofError> {
        let mut active = section;
        for token in rest.split_ascii_whitespace() {
            if active == ParseSection::TopLevel {
                self.parse_top_level_token(token)?;
                continue;
            }
            if token.contains('{') {
                return Err(ProofError::InvalidDictionary(format!(
                    "unexpected nested `{{` in hyphenation block token `{token}`"
                )));
            }
            if let Some(before_close) = token.strip_suffix('}') {
                if !before_close.is_empty() {
                    self.insert_block_token(before_close, active)?;
                }
                active = ParseSection::TopLevel;
                continue;
            }
            if token.contains('}') {
                return Err(ProofError::InvalidDictionary(format!(
                    "malformed closing brace in token `{token}`"
                )));
            }
            self.insert_block_token(token, active)?;
        }
        Ok(active)
    }

    fn insert_block_token(&mut self, token: &str, section: ParseSection) -> Result<(), ProofError> {
        match section {
            ParseSection::Patterns => self.insert_pattern(token),
            ParseSection::Hyphenation => self.insert_exception(token),
            ParseSection::TopLevel => Ok(()),
        }
    }

    fn try_parse_hyphen_min(&mut self, line: &str) -> Result<bool, ProofError> {
        let mut parts = line.split_ascii_whitespace();
        let Some(key) = parts.next() else {
            return Ok(false);
        };
        let is_left = key.eq_ignore_ascii_case("LEFTHYPHENMIN")
            || key.eq_ignore_ascii_case("COMPOUNDLEFTHYPHENMIN");
        let is_right = key.eq_ignore_ascii_case("RIGHTHYPHENMIN")
            || key.eq_ignore_ascii_case("COMPOUNDRIGHTHYPHENMIN");
        if !is_left && !is_right {
            return Ok(false);
        }

        let Some(val_str) = parts.next() else {
            return Err(ProofError::InvalidDictionary(format!(
                "missing numeric value for `{key}`"
            )));
        };
        if parts.next().is_some() {
            return Err(ProofError::InvalidDictionary(format!(
                "unexpected trailing tokens after `{key} {val_str}`"
            )));
        }
        let val: u8 = val_str.parse().map_err(|_| {
            ProofError::InvalidDictionary(format!("invalid `{key}` value `{val_str}`"))
        })?;
        if val == 0 {
            return Err(ProofError::InvalidDictionary(format!(
                "`{key}` must be at least 1"
            )));
        }

        if key.eq_ignore_ascii_case("LEFTHYPHENMIN") {
            self.left_hyphen_min = Some(val);
        } else if key.eq_ignore_ascii_case("RIGHTHYPHENMIN") {
            self.right_hyphen_min = Some(val);
        }
        Ok(true)
    }

    fn insert_pattern(&mut self, token: &str) -> Result<(), ProofError> {
        let (chars, weights) = parse_pattern_token(token)?;
        let mut node_idx = 0usize;
        for ch in chars {
            let next = get_or_insert_child(&mut self.nodes, node_idx, ch);
            node_idx = next as usize;
        }
        match &mut self.nodes[node_idx].weights {
            Some(existing) => {
                for (slot, w) in existing.iter_mut().zip(weights.iter()) {
                    *slot = (*slot).max(*w);
                }
            }
            slot @ None => *slot = Some(weights),
        }
        Ok(())
    }

    fn insert_exception(&mut self, token: &str) -> Result<(), ProofError> {
        let (word_lower, breaks) = parse_exception_token(token)?;
        self.exceptions.insert(word_lower, breaks);
        Ok(())
    }

    fn hyphenate_segment(
        &self,
        seg_offset: usize,
        seg: &str,
        limits: SegmentLimits,
        breaks: &mut BTreeSet<usize>,
    ) {
        if seg.is_empty() {
            return;
        }

        let mut clean_chars: Vec<(usize, char)> = Vec::new();
        let mut prev_was_shy = false;

        for (rel_idx, ch) in seg.char_indices() {
            if ch == '\u{00AD}' {
                let end = rel_idx + ch.len_utf8();
                if !prev_was_shy && !clean_chars.is_empty() && has_non_hyphen_after(seg, end) {
                    breaks.insert(seg_offset + end);
                }
                prev_was_shy = true;
            } else {
                prev_was_shy = false;
                clean_chars.push((seg_offset + rel_idx, ch));
            }
        }

        let clean_len = clean_chars.len();
        if clean_len < usize::from(limits.min_word_length)
            || clean_len < limits.min_lead + limits.min_trail
        {
            return;
        }

        let (lower, boundary_map) = build_lowercase_boundary_map(&clean_chars);
        let lower_word: String = lower.iter().collect();

        if let Some(exc_breaks) = self.exceptions.get(&lower_word) {
            for &lower_idx in exc_breaks {
                if let Some((clean_idx, byte_pos)) = boundary_map.get(lower_idx).copied().flatten()
                    && clean_idx >= limits.min_lead
                    && clean_idx <= clean_len - limits.min_trail
                    && byte_pos > 0
                    && byte_pos < limits.total_word_len
                {
                    breaks.insert(byte_pos);
                }
            }
            return;
        }

        let scores = self.score_liang_patterns(&lower);
        for lower_idx in 1..lower.len() {
            if scores[lower_idx + 1] % 2 == 1
                && let Some((clean_idx, byte_pos)) = boundary_map[lower_idx]
                && clean_idx >= limits.min_lead
                && clean_idx <= clean_len - limits.min_trail
                && byte_pos > 0
                && byte_pos < limits.total_word_len
            {
                breaks.insert(byte_pos);
            }
        }
    }

    fn score_liang_patterns(&self, lower: &[char]) -> Vec<u8> {
        let mut padded = Vec::with_capacity(lower.len() + 2);
        padded.push('.');
        padded.extend_from_slice(lower);
        padded.push('.');

        let mut scores = vec![0u8; padded.len() + 1];
        for start in 0..padded.len() {
            let mut node_idx = 0usize;
            for &ch in &padded[start..] {
                let Some(next) = self.nodes[node_idx].find_child(ch) else {
                    break;
                };
                node_idx = next as usize;
                if let Some(weights) = &self.nodes[node_idx].weights {
                    for (offset, &w) in weights.iter().enumerate() {
                        let score_idx = start + offset;
                        if score_idx < scores.len() {
                            scores[score_idx] = scores[score_idx].max(w);
                        }
                    }
                }
            }
        }
        scores
    }
}

fn get_or_insert_child(nodes: &mut Vec<TrieNode>, node_idx: usize, ch: char) -> u32 {
    match nodes[node_idx]
        .children
        .binary_search_by_key(&ch, |(existing, _)| *existing)
    {
        Ok(pos) => nodes[node_idx].children[pos].1,
        Err(pos) => {
            let next_idx = u32::try_from(nodes.len()).unwrap_or(u32::MAX);
            nodes.push(TrieNode::default());
            nodes[node_idx].children.insert(pos, (ch, next_idx));
            next_idx
        }
    }
}

fn build_lowercase_boundary_map(
    clean_chars: &[(usize, char)],
) -> (Vec<char>, Vec<Option<(usize, usize)>>) {
    let mut lower = Vec::with_capacity(clean_chars.len());
    let mut boundary_map = Vec::with_capacity(clean_chars.len() + 1);

    for (clean_idx, &(byte_pos, ch)) in clean_chars.iter().enumerate() {
        let mut first = true;
        for lc in ch.to_lowercase() {
            lower.push(lc);
            if first {
                boundary_map.push(Some((clean_idx, byte_pos)));
                first = false;
            } else {
                boundary_map.push(None);
            }
        }
    }
    boundary_map.push(None);
    (lower, boundary_map)
}

fn strip_pattern_comment(line: &str) -> &str {
    match line.find(['%', '#']) {
        Some(idx) => &line[..idx],
        None => line,
    }
}

fn is_ignored_header_directive(line: &str) -> bool {
    line.eq_ignore_ascii_case("UTF-8")
        || line.eq_ignore_ascii_case("UTF8")
        || line.eq_ignore_ascii_case("SET UTF-8")
        || line.eq_ignore_ascii_case("NEXTLEVEL")
        || line.to_ascii_uppercase().starts_with("ISO8859")
}

fn strip_tex_block_start<'a>(line: &'a str, directive: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(directive)?;
    let trimmed = rest.trim_start();
    trimmed.strip_prefix('{')
}

fn parse_pattern_token(token: &str) -> Result<(Vec<char>, Vec<u8>), ProofError> {
    if token.is_empty() {
        return Err(ProofError::InvalidDictionary(
            "empty Liang pattern token".to_owned(),
        ));
    }

    let mut chars = Vec::new();
    let mut weights = vec![0u8];
    let mut saw_digit = false;
    let mut has_letter = false;

    for (idx, ch) in token.char_indices() {
        if let Some(digit) = ch.to_digit(10) {
            if saw_digit {
                return Err(ProofError::InvalidDictionary(format!(
                    "consecutive digits in Liang pattern `{token}`"
                )));
            }
            if let Some(last) = weights.last_mut() {
                *last = digit as u8;
            }
            saw_digit = true;
            continue;
        }
        saw_digit = false;

        if ch == '.' {
            let is_edge = idx == 0 || idx + 1 == token.len();
            if !is_edge {
                return Err(ProofError::InvalidDictionary(format!(
                    "unexpected `.` inside Liang pattern `{token}`"
                )));
            }
            chars.push('.');
            weights.push(0);
            continue;
        }

        if !is_valid_pattern_letter(ch) {
            return Err(ProofError::InvalidDictionary(format!(
                "invalid character `{ch}` in Liang pattern `{token}`"
            )));
        }
        has_letter = true;
        for lc in ch.to_lowercase() {
            chars.push(lc);
            weights.push(0);
        }
    }

    if !has_letter {
        return Err(ProofError::InvalidDictionary(format!(
            "Liang pattern `{token}` has no alphabetic characters"
        )));
    }
    Ok((chars, weights))
}

fn parse_exception_token(token: &str) -> Result<(String, Vec<usize>), ProofError> {
    if token.is_empty() || token.starts_with('-') || token.ends_with('-') {
        return Err(ProofError::InvalidDictionary(format!(
            "invalid hyphenation exception `{token}`"
        )));
    }

    let mut word_lower = String::with_capacity(token.len());
    let mut breaks = Vec::new();
    let mut char_count = 0usize;
    let mut prev_dash = false;

    for ch in token.chars() {
        if ch == '-' {
            if prev_dash {
                return Err(ProofError::InvalidDictionary(format!(
                    "consecutive hyphens in exception `{token}`"
                )));
            }
            prev_dash = true;
            breaks.push(char_count);
            continue;
        }
        prev_dash = false;
        if !is_valid_pattern_letter(ch) {
            return Err(ProofError::InvalidDictionary(format!(
                "invalid character `{ch}` in exception `{token}`"
            )));
        }
        for lc in ch.to_lowercase() {
            word_lower.push(lc);
            char_count += 1;
        }
    }

    if word_lower.is_empty() {
        return Err(ProofError::InvalidDictionary(format!(
            "empty hyphenation exception `{token}`"
        )));
    }
    Ok((word_lower, breaks))
}

fn is_valid_pattern_letter(ch: char) -> bool {
    ch.is_alphabetic() || matches!(ch, '\'' | '’')
}

fn is_all_caps_word(word: &str) -> bool {
    let mut has_upper = false;
    for ch in word.chars() {
        if ch.is_lowercase() {
            return false;
        }
        if ch.is_uppercase() {
            has_upper = true;
        }
    }
    has_upper
}

fn has_non_hyphen_before(text: &str, end_byte: usize) -> bool {
    text[..end_byte]
        .chars()
        .next_back()
        .is_some_and(|ch| ch != '-' && ch != '\u{00AD}')
}

fn has_non_hyphen_after(text: &str, start_byte: usize) -> bool {
    text[start_byte..]
        .chars()
        .next()
        .is_some_and(|ch| ch != '-' && ch != '\u{00AD}')
}

/// Registry managing bundled `OnceLock`-cached Liang hyphenators and user-installed overrides.
#[derive(Debug, Clone, Default)]
pub struct HyphenatorRegistry {
    bundled: BTreeMap<String, Arc<LiangHyphenator>>,
    user: BTreeMap<String, Arc<LiangHyphenator>>,
}

impl HyphenatorRegistry {
    /// Creates an empty hyphenator registry.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Creates a registry populated with all 8 cached bundled offline Liang hyphenators.
    #[must_use]
    pub fn with_bundled_packs() -> Self {
        let mut bundled = BTreeMap::new();
        for locale in BUNDLED_HYPHEN_LOCALES {
            if let Some(hyph) = bundled_hyphenator_for_locale(locale) {
                bundled.insert(locale.to_owned(), hyph);
            }
        }
        Self {
            bundled,
            user: BTreeMap::new(),
        }
    }

    /// Returns the number of distinct active hyphenation packs.
    #[must_use]
    pub fn len(&self) -> usize {
        self.all_language_keys().len()
    }

    /// Returns `true` when no hyphenation packs are installed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bundled.is_empty() && self.user.is_empty()
    }

    /// Computes a deterministic fingerprint covering every active `(language, is_user, content_hash)`.
    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        for key in self.all_language_keys() {
            let is_user = self.user.contains_key(&key);
            if let Some(hyph) = self.get(&key) {
                fnv1a_mix_bytes(&mut h, &(key.len() as u64).to_le_bytes());
                fnv1a_mix_bytes(&mut h, key.as_bytes());
                fnv1a_mix_bytes(&mut h, &[u8::from(is_user)]);
                fnv1a_mix_bytes(&mut h, &hyph.content_hash().to_le_bytes());
            }
        }
        h
    }

    /// Returns an exact-match hyphenator for canonical `language`, preferring user overrides.
    #[must_use]
    pub fn get(&self, language: &str) -> Option<&Arc<LiangHyphenator>> {
        self.user
            .get(language)
            .or_else(|| self.bundled.get(language))
    }

    /// Resolves a hyphenator using exact tag, primary subtag, `en-* -> en-US`, and prefix fallback.
    #[must_use]
    pub fn resolve(&self, tag: &LanguageTag) -> Option<&LiangHyphenator> {
        if let Some(exact) = self.get(tag.as_str()) {
            return Some(exact.as_ref());
        }
        let primary = tag.language();
        if let Some(base) = self.get(primary) {
            return Some(base.as_ref());
        }
        if primary == "en"
            && let Some(en_us) = self.get("en-US")
        {
            return Some(en_us.as_ref());
        }
        let prefix = format!("{primary}-");
        if let Some((_, user_hyph)) = self.user.iter().find(|(key, _)| key.starts_with(&prefix)) {
            return Some(user_hyph.as_ref());
        }
        self.bundled
            .iter()
            .find(|(key, _)| key.starts_with(&prefix))
            .map(|(_, hyph)| hyph.as_ref())
    }

    /// Returns `true` when a hyphenator can be resolved for `tag`.
    #[must_use]
    pub fn has_pack(&self, tag: &LanguageTag) -> bool {
        self.resolve(tag).is_some()
    }

    /// Registers or replaces a built-in/extension hyphenation pack after validating tag and bounds.
    pub fn register(
        &mut self,
        language: LanguageTag,
        hyphenator: Arc<LiangHyphenator>,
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
                "installed hyphenation pack count exceeds MAX_INSTALLED_DICTIONARIES ({MAX_INSTALLED_DICTIONARIES})"
            )));
        }
        self.bundled.insert(tag_str.to_owned(), hyphenator);
        Ok(())
    }

    /// Installs or replaces a user hyphenation pattern pack after validating tag, bounds, and syntax.
    pub fn install_user_pattern(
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
                "installed hyphenation pack count exceeds MAX_INSTALLED_DICTIONARIES ({MAX_INSTALLED_DICTIONARIES})"
            )));
        }

        let hyph = Arc::new(LiangHyphenator::from_pattern_str(raw)?);
        self.user.insert(tag_str.to_owned(), hyph);
        Ok(())
    }

    /// Removes a user-installed hyphenation pack, reverting to bundled if present.
    pub fn remove_user_pattern(&mut self, language: &LanguageTag) -> Result<bool, ProofError> {
        let key = language.as_str();
        if self.user.remove(key).is_some() {
            return Ok(true);
        }
        if self.bundled.contains_key(key) {
            return Err(ProofError::InvalidDictionary(format!(
                "cannot remove bundled hyphenation pack '{key}'"
            )));
        }
        Ok(false)
    }

    /// Atomically loads `hyph_<lang>.pat` / `hyph_<lang>.dic` files from `dir`, ignoring unrelated files.
    pub fn load_user_patterns_from_dir(
        &mut self,
        dir: &Path,
    ) -> Result<Vec<LanguageTag>, ProofError> {
        if !validate_dictionary_dir(dir)? {
            return Ok(Vec::new());
        }

        let entries = collect_sorted_hyphen_files(dir)?;
        let mut projected_keys = self.all_language_keys();
        for (tag, _) in &entries {
            projected_keys.insert(tag.as_str().to_owned());
        }
        if projected_keys.len() > MAX_INSTALLED_DICTIONARIES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "installed hyphenation pack count exceeds MAX_INSTALLED_DICTIONARIES ({MAX_INSTALLED_DICTIONARIES})"
            )));
        }

        let mut staged = Vec::with_capacity(entries.len());
        for (tag, path) in entries {
            let raw = read_bounded_utf8_file_labeled(
                &path,
                MAX_HYPHEN_PATTERNS_BYTES,
                "MAX_HYPHEN_PATTERNS_BYTES",
            )?;
            let hyph = Arc::new(LiangHyphenator::from_pattern_str(&raw)?);
            staged.push((tag, hyph));
        }

        let mut loaded = Vec::with_capacity(staged.len());
        for (tag, hyph) in staged {
            self.user.insert(tag.as_str().to_owned(), hyph);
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

fn collect_sorted_hyphen_files(dir: &Path) -> Result<Vec<(LanguageTag, PathBuf)>, ProofError> {
    let entries = read_sorted_dir_entries(dir)?;
    let mut selected: BTreeMap<String, (LanguageTag, PathBuf)> = BTreeMap::new();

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

        let Some(stem) = split_hyphen_pattern_filename(&file_name)? else {
            continue;
        };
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
                "duplicate hyphenation pattern file `{}` for '{key}'",
                path.display()
            )));
        }
        selected.insert(key, (tag, path));
    }

    Ok(selected.into_values().collect())
}

fn split_hyphen_pattern_filename(file_name: &str) -> Result<Option<&str>, ProofError> {
    let Some(without_prefix) = file_name.strip_prefix("hyph_") else {
        return Ok(None);
    };
    let stem = without_prefix
        .strip_suffix(".pat")
        .or_else(|| without_prefix.strip_suffix(".dic"));
    let Some(stem) = stem else {
        return Ok(None);
    };
    if stem.is_empty() {
        return Err(ProofError::InvalidDictionary(
            "hyphenation filename missing language tag".to_owned(),
        ));
    }
    Ok(Some(stem))
}

#[cfg(test)]
mod tests;
