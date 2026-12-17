use super::{
    BUILTIN_RULE_METADATA, FlattenedParagraph, MAX_SPANS_PER_PARAGRAPH, ProofRuleMetadata,
    ProofSpan, ProofSpanRequest, Range, UnicodeSegmentation, WordToken, is_email, is_url,
    is_word_token,
};

/// Returns static metadata descriptors for all 14 built-in grammar and style rules.
#[must_use]
pub const fn builtin_rule_metadata() -> &'static [ProofRuleMetadata] {
    &BUILTIN_RULE_METADATA
}

pub(super) fn push_span(
    flattened: &FlattenedParagraph,
    out: &mut Vec<ProofSpan>,
    req: ProofSpanRequest<'_>,
) -> bool {
    if out.len() >= MAX_SPANS_PER_PARAGRAPH || flattened.overlaps_no_proof(req.byte_range.clone()) {
        return out.len() < MAX_SPANS_PER_PARAGRAPH;
    }
    out.push(ProofSpan {
        paragraph_id: req.paragraph_id,
        utf16_start: flattened.utf16_at_byte(req.byte_range.start),
        utf16_end: flattened.utf16_at_byte(req.byte_range.end),
        category: req.category,
        severity: req.severity,
        code: req.code.to_owned(),
        message: req.message,
        suggestions: req.suggestions,
        compliance: None,
    });
    out.len() < MAX_SPANS_PER_PARAGRAPH
}

pub(super) fn collect_word_tokens<'a>(
    flattened: &'a FlattenedParagraph,
    excluded: &[Range<usize>],
) -> Vec<WordToken<'a>> {
    let mut tokens = Vec::new();
    for (byte_start, word) in flattened.text.split_word_bound_indices() {
        if !is_word_token(word) {
            continue;
        }
        let byte_end = byte_start + word.len();
        let skip = flattened.overlaps_no_proof(byte_start..byte_end)
            || is_excluded(byte_start..byte_end, excluded);
        tokens.push(WordToken {
            text: word,
            lower: word.to_lowercase(),
            start: byte_start,
            end: byte_end,
            skip,
        });
    }
    tokens
}

pub(crate) fn collect_excluded_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut idx = 0usize;
    while idx < text.len() {
        let Some(rel_start) = text[idx..].find(|c: char| !c.is_whitespace()) else {
            break;
        };
        let chunk_start = idx + rel_start;
        let chunk_end = text[chunk_start..]
            .find(char::is_whitespace)
            .map_or(text.len(), |rel| chunk_start + rel);
        let chunk = &text[chunk_start..chunk_end];
        let (trim_start, trim_end) = trim_wrapper_bounds(chunk, chunk_start);
        if trim_start < trim_end {
            let trimmed = &text[trim_start..trim_end];
            if is_url(trimmed) || is_email(trimmed) {
                ranges.push(trim_start..trim_end);
            }
        }
        idx = chunk_end;
    }
    ranges
}

pub(super) fn wrapper_open_slot(ch: char) -> Option<usize> {
    match ch {
        '(' => Some(0),
        '[' => Some(1),
        '{' => Some(2),
        '<' => Some(3),
        _ => None,
    }
}

pub(super) fn wrapper_close_slot(ch: char) -> Option<usize> {
    match ch {
        ')' => Some(0),
        ']' => Some(1),
        '}' => Some(2),
        '>' => Some(3),
        _ => None,
    }
}

pub(super) fn is_non_bracket_wrapper(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\'' | '“' | '”' | '‘' | '’' | ',' | '.' | ';' | ':' | '!' | '?' | '«' | '»'
    )
}

pub(super) fn trim_wrapper_bounds(chunk: &str, base: usize) -> (usize, usize) {
    let mut leading = 0usize;
    let mut stripped_lead = [0usize; 4];
    for ch in chunk.chars() {
        if let Some(slot) = wrapper_open_slot(ch) {
            stripped_lead[slot] += 1;
            leading += ch.len_utf8();
        } else if wrapper_close_slot(ch).is_some() || is_non_bracket_wrapper(ch) {
            leading += ch.len_utf8();
        } else {
            break;
        }
    }

    let inner = &chunk[leading..];
    let mut open_counts = [0usize; 4];
    let mut close_counts = [0usize; 4];
    for ch in inner.chars() {
        if let Some(slot) = wrapper_open_slot(ch) {
            open_counts[slot] += 1;
        } else if let Some(slot) = wrapper_close_slot(ch) {
            close_counts[slot] += 1;
        }
    }

    let mut trailing = 0usize;
    for ch in inner.chars().rev() {
        if is_non_bracket_wrapper(ch) || wrapper_open_slot(ch).is_some() {
            trailing += ch.len_utf8();
        } else if let Some(slot) = wrapper_close_slot(ch) {
            if stripped_lead[slot] > 0 || close_counts[slot] > open_counts[slot] {
                stripped_lead[slot] = stripped_lead[slot].saturating_sub(1);
                close_counts[slot] = close_counts[slot].saturating_sub(1);
                trailing += ch.len_utf8();
            } else {
                break;
            }
        } else {
            break;
        }
    }

    let start = base + leading;
    let end = (base + chunk.len()).saturating_sub(trailing);
    (start, end)
}

pub(crate) fn is_excluded(range: Range<usize>, excluded: &[Range<usize>]) -> bool {
    let idx = excluded.partition_point(|ex| ex.end <= range.start);
    excluded
        .get(idx)
        .is_some_and(|ex| ex.start < range.end && range.start < ex.end)
}

pub(super) fn is_english_at(flattened: &FlattenedParagraph, byte_offset: usize) -> bool {
    flattened
        .language_at_byte(byte_offset)
        .is_some_and(|tag| tag.language() == "en")
}

pub(super) fn capitalize_first(word: &str) -> String {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().collect();
    out.push_str(chars.as_str());
    out
}

pub(super) fn match_leading_case(source: &str, replacement: &str) -> String {
    if source.chars().next().is_some_and(char::is_uppercase) {
        capitalize_first(replacement)
    } else {
        replacement.to_owned()
    }
}

pub(super) fn is_mid_sentence_label(text: &str, tokens: &[WordToken<'_>], idx: usize) -> bool {
    let Some(prev) = idx.checked_sub(1).and_then(|i| tokens.get(i)) else {
        return false;
    };
    let gap = &text[prev.end..tokens[idx].start];
    !gap.contains(['.', '!', '?', '\n', '\r', ':', '"', '“', '('])
}

pub(super) fn is_non_article_follower(lower: &str) -> bool {
    matches!(
        lower,
        "and"
            | "or"
            | "nor"
            | "is"
            | "are"
            | "was"
            | "were"
            | "be"
            | "been"
            | "equals"
            | "vs"
            | "versus"
    )
}

pub(super) fn expected_article_for_word(
    word: &str,
    lower: &str,
    after: &str,
) -> Option<&'static str> {
    let stem = lower
        .strip_suffix("'s")
        .or_else(|| lower.strip_suffix("’s"))
        .unwrap_or(lower);
    if is_silent_h_word(stem) {
        return Some("an");
    }
    if is_consonant_u_eu_o_word(stem) {
        return Some("a");
    }
    if is_ascii_initialism_token(word) {
        return expected_article_for_initialism(word, after);
    }
    let first = word.chars().next()?.to_lowercase().next()?;
    if is_vowel_letter(first) {
        Some("an")
    } else if first.is_alphabetic() {
        Some("a")
    } else {
        None
    }
}

pub(super) fn is_silent_h_word(stem: &str) -> bool {
    stem.starts_with("hour")
        || stem.starts_with("honest")
        || stem.starts_with("honor")
        || stem.starts_with("honour")
        || stem.starts_with("heir")
        || matches!(stem, "herb" | "herbs" | "herbal" | "herbaceous")
}

pub(super) fn is_consonant_u_eu_o_word(stem: &str) -> bool {
    stem.starts_with("eu")
        || matches!(stem, "ewe" | "ewes" | "one" | "once")
        || stem.starts_with("univers")
        || stem.starts_with("uniform")
        || stem.starts_with("unique")
        || stem.starts_with("unify")
        || stem.starts_with("unific")
        || stem.starts_with("unilat")
        || stem.starts_with("union")
        || stem.starts_with("unisex")
        || stem.starts_with("unicorn")
        || stem.starts_with("unicycl")
        || stem.starts_with("unival")
        || matches!(
            stem,
            "unit"
                | "units"
                | "unitary"
                | "unity"
                | "unite"
                | "united"
                | "unites"
                | "uniting"
                | "use"
                | "used"
                | "uses"
        )
        || stem.starts_with("user")
        || stem.starts_with("usag")
        || stem.starts_with("usabl")
        || stem.starts_with("useful")
        || stem.starts_with("useless")
        || stem.starts_with("usual")
        || stem.starts_with("usurp")
        || stem.starts_with("utensil")
        || stem.starts_with("utilit")
        || stem.starts_with("utiliz")
        || stem.starts_with("utop")
        || stem.starts_with("ukulel")
        || stem.starts_with("uranium")
        || stem.starts_with("urinal")
        || stem.starts_with("urolog")
        || stem.starts_with("uvula")
}

pub(super) fn is_ascii_initialism_token(word: &str) -> bool {
    let bytes = word.as_bytes();
    !bytes.is_empty()
        && bytes[0].is_ascii_uppercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

pub(super) fn expected_article_for_initialism(word: &str, after: &str) -> Option<&'static str> {
    let first = word.as_bytes()[0];
    if word.len() == 1 {
        return if after.starts_with('-') {
            Some(if is_vowel_sound_letter(first) {
                "an"
            } else {
                "a"
            })
        } else {
            None
        };
    }

    let alpha_only: String = word.chars().filter(|ch| ch.is_ascii_uppercase()).collect();
    let has_digits = word.bytes().any(|b| b.is_ascii_digit());
    if has_digits && alpha_only.len() == 1 {
        return Some(if is_vowel_sound_letter(first) {
            "an"
        } else {
            "a"
        });
    }
    if is_known_vowel_initialism(word) || is_known_vowel_initialism(&alpha_only) {
        return Some("an");
    }
    if is_known_consonant_initialism(word)
        || is_known_consonant_initialism(&alpha_only)
        || (has_digits && first == b'U')
    {
        return Some("a");
    }
    let has_vowel = alpha_only
        .bytes()
        .any(|b| matches!(b, b'A' | b'E' | b'I' | b'O' | b'U' | b'Y'));
    if !has_vowel {
        return Some(if is_vowel_sound_letter(first) {
            "an"
        } else {
            "a"
        });
    }
    Some(if matches!(first, b'A' | b'E' | b'I' | b'O' | b'U') {
        "an"
    } else {
        "a"
    })
}

pub(super) fn is_vowel_sound_letter(ch: u8) -> bool {
    matches!(
        ch,
        b'A' | b'E' | b'F' | b'H' | b'I' | b'L' | b'M' | b'N' | b'O' | b'R' | b'S' | b'X'
    )
}

pub(super) fn is_known_vowel_initialism(word: &str) -> bool {
    matches!(
        word,
        "MBA"
            | "MFA"
            | "MPA"
            | "MSA"
            | "MVA"
            | "MIT"
            | "MRI"
            | "MSN"
            | "MSI"
            | "FBI"
            | "FDA"
            | "FHA"
            | "FMLA"
            | "FOIA"
            | "FYI"
            | "HMO"
            | "HBO"
            | "HSA"
            | "HUD"
            | "LED"
            | "LRU"
            | "NBA"
            | "NCAA"
            | "NDA"
            | "NGO"
            | "NRA"
            | "NSA"
            | "OPEC"
            | "OS"
            | "RFI"
            | "RFP"
            | "RFQ"
            | "RMA"
            | "ROI"
            | "RSA"
            | "SBA"
            | "SEC"
            | "SEO"
            | "SLA"
            | "SLR"
            | "SME"
            | "SNA"
            | "SOA"
            | "SOP"
            | "SRE"
            | "SSO"
            | "SUV"
            | "XHTML"
            | "XRAY"
            | "AI"
            | "API"
            | "AR"
            | "ER"
            | "ES"
            | "EU"
    )
}

pub(super) fn is_known_consonant_initialism(word: &str) -> bool {
    matches!(
        word,
        "URL"
            | "URI"
            | "URN"
            | "USB"
            | "UI"
            | "UX"
            | "UUID"
            | "UDP"
            | "UTF"
            | "USA"
            | "US"
            | "UK"
            | "UN"
            | "UFO"
            | "UHF"
            | "UCLA"
            | "UPS"
            | "UNESCO"
            | "UNICEF"
            | "USSR"
    )
}

pub(super) fn is_vowel_letter(ch: char) -> bool {
    matches!(
        ch,
        'a' | 'e'
            | 'i'
            | 'o'
            | 'u'
            | 'á'
            | 'à'
            | 'â'
            | 'ä'
            | 'é'
            | 'è'
            | 'ê'
            | 'ë'
            | 'í'
            | 'ì'
            | 'î'
            | 'ï'
            | 'ó'
            | 'ò'
            | 'ô'
            | 'ö'
            | 'ú'
            | 'ù'
            | 'û'
            | 'ü'
    )
}

pub(super) fn should_skip_sentence_dot(text: &str, dot_idx: usize) -> bool {
    if text[..dot_idx].ends_with('.') || text[dot_idx + 1..].starts_with('.') {
        return true;
    }
    if text[..dot_idx].ends_with(". ") || text[dot_idx + 1..].starts_with(" .") {
        return true;
    }
    let chunk_start = text[..dot_idx]
        .char_indices()
        .rev()
        .find(|&(_, ch)| ch.is_whitespace())
        .map_or(0, |(ws_idx, ch)| ws_idx + ch.len_utf8());
    let raw_token = &text[chunk_start..=dot_idx];
    let trimmed = raw_token.trim_start_matches(['(', '[', '{', '"', '\'', '“', '‘', '«']);
    if is_abbreviation_dot(trimmed) {
        return true;
    }
    let before_chunk = &text[..chunk_start];
    let digits = trimmed.trim_end_matches('.');
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && before_chunk.chars().all(|c| c == ' ' || c == '\t')
}

pub(super) fn is_abbreviation_dot(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    if let Some(prefix) = lower.strip_suffix('.')
        && prefix.contains('.')
    {
        return true;
    }
    matches!(
        lower.as_str(),
        "e.g."
            | "i.e."
            | "etc."
            | "vs."
            | "v."
            | "dr."
            | "mr."
            | "mrs."
            | "ms."
            | "prof."
            | "fig."
            | "no."
            | "st."
            | "jr."
            | "sr."
            | "inc."
            | "ltd."
            | "corp."
            | "co."
            | "est."
            | "approx."
            | "cf."
            | "al."
            | "p."
            | "pp."
            | "vol."
            | "ch."
            | "sec."
            | "dept."
            | "gov."
            | "gen."
            | "col."
            | "lt."
            | "sgt."
            | "capt."
            | "rev."
            | "hon."
            | "jan."
            | "feb."
            | "mar."
            | "apr."
            | "aug."
            | "sep."
            | "sept."
            | "oct."
            | "nov."
            | "dec."
            | "mon."
            | "tue."
            | "wed."
            | "thu."
            | "fri."
            | "sat."
            | "sun."
    )
}

pub(super) fn next_sentence_word(text: &str, after_punct: usize) -> Option<(usize, usize, &str)> {
    let mut cursor = after_punct;
    while let Some(ch) = text[cursor..].chars().next() {
        if matches!(ch, ')' | ']' | '"' | '\'' | '”' | '’' | '»') {
            cursor += ch.len_utf8();
        } else {
            break;
        }
    }
    let ws_start = cursor;
    while let Some(ch) = text[cursor..].chars().next() {
        if ch.is_whitespace() {
            cursor += ch.len_utf8();
        } else {
            break;
        }
    }
    if cursor == ws_start {
        return None;
    }
    let (rel_start, token) = text[cursor..].split_word_bound_indices().next()?;
    if rel_start != 0 || !is_word_token(token) {
        return None;
    }
    Some((cursor, cursor + token.len(), token))
}

pub(super) fn is_lowercase_sentence_candidate(word: &str) -> bool {
    let Some(first) = word.chars().next() else {
        return false;
    };
    if !first.is_lowercase() {
        return false;
    }
    !word.chars().skip(1).any(char::is_uppercase)
}

pub(super) fn handle_ascii_quote(
    text: &str,
    byte_idx: usize,
    open_quote: &mut Option<(usize, usize)>,
) {
    if open_quote.is_some() {
        *open_quote = None;
        return;
    }
    let prev_is_digit = text[..byte_idx]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_ascii_digit());
    let next_is_alpha = text[byte_idx + 1..]
        .chars()
        .next()
        .is_some_and(char::is_alphabetic);
    if prev_is_digit && !next_is_alpha {
        return;
    }
    *open_quote = Some((byte_idx, byte_idx + 1));
}

pub(super) fn find_math_interval_end(text: &str, open_idx: usize, open_ch: char) -> Option<usize> {
    let target_close = if open_ch == '(' { ']' } else { ')' };
    let rest = &text[open_idx + 1..];
    let mut has_comma = false;
    for (rel_idx, ch) in rest.char_indices() {
        if ch == target_close {
            return has_comma.then_some(open_idx + 1 + rel_idx + 1);
        }
        if ch == ',' {
            has_comma = true;
            continue;
        }
        if !matches!(ch, '0'..='9' | '.' | '-' | '+' | ' ' | '∞') {
            return None;
        }
    }
    None
}

pub(super) fn pop_matching_opener(
    expected_open: char,
    stack: &mut Vec<(char, usize, usize)>,
    unmatched: &mut Vec<(usize, usize, char)>,
) -> bool {
    let Some(pos) = stack
        .iter()
        .rposition(|&(open, _, _)| open == expected_open)
    else {
        return false;
    };
    while stack.len() > pos + 1 {
        if let Some((unclosed, start, open_end)) = stack.pop() {
            unmatched.push((start, open_end, unclosed));
        }
    }
    stack.pop();
    true
}

pub(super) fn handle_guillemet(
    flattened: &FlattenedParagraph,
    ch: char,
    byte_idx: usize,
    end: usize,
    stack: &mut Vec<(char, usize, usize)>,
    unmatched: &mut Vec<(usize, usize, char)>,
) {
    let is_de = flattened
        .language_at_byte(byte_idx)
        .is_some_and(|l| l.language() == "de");
    if ch == '«' {
        if is_de && pop_matching_opener('»', stack, unmatched) {
            return;
        }
        stack.push(('«', byte_idx, end));
        return;
    }
    if pop_matching_opener('«', stack, unmatched) {
        return;
    }
    if is_de {
        stack.push(('»', byte_idx, end));
    } else {
        unmatched.push((byte_idx, end, '»'));
    }
}

pub(super) fn handle_closing_bracket(
    flattened: &FlattenedParagraph,
    close_ch: char,
    byte_idx: usize,
    end: usize,
    stack: &mut Vec<(char, usize, usize)>,
    unmatched: &mut Vec<(usize, usize, char)>,
) {
    let expected_open = match close_ch {
        ')' => '(',
        ']' => '[',
        '}' => '{',
        _ => return,
    };
    if pop_matching_opener(expected_open, stack, unmatched) {
        return;
    }
    if close_ch == ')'
        && stack.is_empty()
        && (is_list_label_before(&flattened.text, byte_idx)
            || is_emoticon_before(&flattened.text, byte_idx))
    {
        return;
    }
    unmatched.push((byte_idx, end, close_ch));
}

pub(super) fn is_list_label_before(text: &str, close_idx: usize) -> bool {
    let prefix = text[..close_idx].trim_start_matches([' ', '\t']);
    (1..=4).contains(&prefix.len()) && prefix.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub(super) fn is_emoticon_before(text: &str, close_idx: usize) -> bool {
    let before = &text[..close_idx];
    before.ends_with(':')
        || before.ends_with(';')
        || before.ends_with(":-")
        || before.ends_with(";-")
}
