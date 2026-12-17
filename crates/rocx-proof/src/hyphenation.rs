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
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{
        BUNDLED_HYPHEN_LOCALES, HyphenationWordOptions, HyphenatorRegistry, LiangHyphenator,
    };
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
            donau_parts.contains(&"Schiff".to_owned())
                || donau_parts.contains(&"schiff".to_owned()),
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

    fn assert_explicit_hyphens_and_exceptions(
        en_us: &LiangHyphenator,
        opts: HyphenationWordOptions,
    ) {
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
}
