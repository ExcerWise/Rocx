use super::{
    BRAND_MIXED_CASE_ALLOWLIST, FlattenedParagraph, NodeId, ProofCategory, ProofSeverity,
    ProofSpan, ProofSpanRequest, Range, SpanishQuoteState, WORDY_PHRASES, WordToken,
    capitalize_first, is_excluded, is_horizontal_whitespace_only, push_span,
};

pub(super) fn mixed_case_suggestions(word: &str, lower: &str) -> Option<Vec<String>> {
    if word.chars().count() < 2 || !word.chars().all(char::is_alphabetic) {
        return None;
    }
    if BRAND_MIXED_CASE_ALLOWLIST.contains(&word) {
        return None;
    }
    if word.chars().all(char::is_lowercase) || word.chars().all(char::is_uppercase) {
        return None;
    }
    if is_title_case(word) || is_plural_acronym(word) || is_camel_or_pascal(word) {
        return None;
    }
    let titled = capitalize_first(lower);
    if is_shift_slip_word(word) {
        Some(vec![titled])
    } else {
        Some(vec![titled, lower.to_owned()])
    }
}

pub(super) fn is_title_case(word: &str) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_uppercase() && chars.all(char::is_lowercase)
}

pub(super) fn is_plural_acronym(word: &str) -> bool {
    let stem = word
        .strip_suffix("es")
        .or_else(|| word.strip_suffix('s'))
        .unwrap_or("");
    stem.len() >= 2 && stem.bytes().all(|b| b.is_ascii_uppercase())
}

pub(super) fn is_camel_or_pascal(word: &str) -> bool {
    let mut chars = word.chars().peekable();
    let Some(first) = chars.next() else {
        return false;
    };
    if first.is_lowercase() {
        while chars.next_if(|c| c.is_lowercase()).is_some() {}
    } else if !first.is_uppercase() {
        return false;
    } else {
        let mut lower_count = 0usize;
        while chars.next_if(|c| c.is_lowercase()).is_some() {
            lower_count += 1;
        }
        if lower_count == 0 {
            return false;
        }
    }
    let mut segment_count = 0usize;
    while let Some(ch) = chars.next() {
        if !ch.is_uppercase() {
            return false;
        }
        let mut tail_lower = 0usize;
        while chars.next_if(|c| c.is_lowercase()).is_some() {
            tail_lower += 1;
        }
        if tail_lower == 0 {
            return false;
        }
        segment_count += 1;
    }
    segment_count > 0
}

pub(super) fn is_shift_slip_word(word: &str) -> bool {
    let leading_upper = word.chars().take_while(|c| c.is_uppercase()).count();
    let trailing_lower = word.chars().skip(leading_upper).all(char::is_lowercase);
    leading_upper >= 2 && trailing_lower
}

pub(super) fn is_compound_subject_preceded(
    text: &str,
    tokens: &[WordToken<'_>],
    idx: usize,
) -> bool {
    let Some(prev) = idx.checked_sub(1).and_then(|i| tokens.get(i)) else {
        return false;
    };
    let gap = &text[prev.end..tokens[idx].start];
    is_horizontal_whitespace_only(gap) && matches!(prev.lower.as_str(), "and" | "or" | "nor")
}

pub(super) fn has_subjunctive_trigger(
    text: &str,
    preceding: &[WordToken<'_>],
    subj_start: usize,
) -> bool {
    let start_idx = preceding.len().saturating_sub(12);
    let window = &preceding[start_idx..];
    let Some(last) = window.last() else {
        return false;
    };
    if text[last.end..subj_start].contains(['.', '!', '?', ';', ':']) {
        return false;
    }
    for (pos, tok) in window.iter().enumerate().rev() {
        if pos + 1 < window.len() {
            let gap = &text[tok.end..window[pos + 1].start];
            if gap.contains(['.', '!', '?', ';', ':']) {
                break;
            }
        }
        if matches!(
            tok.lower.as_str(),
            "if" | "wish"
                | "wishes"
                | "wished"
                | "wishing"
                | "whether"
                | "suppose"
                | "supposing"
                | "lest"
        ) {
            return true;
        }
        if tok.lower == "though"
            && let Some(before) = pos.checked_sub(1).and_then(|i| window.get(i))
            && matches!(before.lower.as_str(), "as" | "even")
        {
            return true;
        }
        if tok.lower == "that"
            && let Some(before) = pos.checked_sub(1).and_then(|i| window.get(i))
            && before.lower == "would"
        {
            return true;
        }
    }
    false
}

pub(super) fn match_confused_pair(
    first: &str,
    second: &str,
    third: Option<&WordToken<'_>>,
) -> Option<String> {
    match (first, second) {
        ("could" | "should" | "would", "of") => {
            if third.is_some_and(|t| t.lower == "course") {
                None
            } else {
                Some(format!("{first} have"))
            }
        }
        ("their", "is" | "are") => Some(format!("there {second}")),
        ("better" | "more" | "less" | "greater", "then") => Some(format!("{first} than")),
        _ => None,
    }
}

pub(super) fn is_french_space_char(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\u{00A0}' | '\u{202F}' | '\u{2009}')
}

pub(super) fn check_french_char(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    byte_idx: usize,
    ch: char,
    out: &mut Vec<ProofSpan>,
) {
    let text = &flattened.text;
    let end = byte_idx + ch.len_utf8();
    if matches!(ch, ';' | ':' | '!' | '?') {
        let Some(prev) = text[..byte_idx].chars().next_back() else {
            return;
        };
        if is_french_space_char(prev)
            || matches!(prev, '!' | '?' | ':' | ';' | '(' | '[' | '{' | '«')
        {
            return;
        }
        if ch == ':'
            && prev.is_ascii_digit()
            && text[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        {
            return;
        }
        push_span(
            flattened,
            out,
            ProofSpanRequest {
                paragraph_id,
                byte_range: byte_idx..end,
                category: ProofCategory::Grammar,
                severity: ProofSeverity::Warning,
                code: rule_id,
                message: format!("French typography requires a space before '{ch}'"),
                suggestions: vec![format!("\u{00A0}{ch}"), format!(" {ch}")],
            },
        );
    } else if ch == '«'
        && let Some(next) = text[end..].chars().next()
        && !is_french_space_char(next)
        && next != '»'
    {
        push_span(
            flattened,
            out,
            ProofSpanRequest {
                paragraph_id,
                byte_range: byte_idx..end,
                category: ProofCategory::Grammar,
                severity: ProofSeverity::Warning,
                code: rule_id,
                message: "French guillemets require an inner space after '«'".to_owned(),
                suggestions: vec!["«\u{00A0}".to_owned(), "« ".to_owned()],
            },
        );
    } else if ch == '»'
        && let Some(prev) = text[..byte_idx].chars().next_back()
        && !is_french_space_char(prev)
        && prev != '«'
    {
        push_span(
            flattened,
            out,
            ProofSpanRequest {
                paragraph_id,
                byte_range: byte_idx..end,
                category: ProofCategory::Grammar,
                severity: ProofSeverity::Warning,
                code: rule_id,
                message: "French guillemets require an inner space before '»'".to_owned(),
                suggestions: vec!["\u{00A0}»".to_owned(), " »".to_owned()],
            },
        );
    }
}

pub(super) fn check_german_char(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    byte_idx: usize,
    ch: char,
    out: &mut Vec<ProofSpan>,
) {
    if !matches!(ch, ',' | '.') {
        return;
    }
    let text = &flattened.text;
    if ch == '.' && (text[..byte_idx].ends_with('.') || text[byte_idx + 1..].starts_with('.')) {
        return;
    }
    let Some(space_start) = horizontal_space_run_start(text, byte_idx) else {
        return;
    };
    if space_start == 0 {
        return;
    }
    let end = byte_idx + 1;
    let punct = ch.to_string();
    push_span(
        flattened,
        out,
        ProofSpanRequest {
            paragraph_id,
            byte_range: space_start..end,
            category: ProofCategory::Grammar,
            severity: ProofSeverity::Warning,
            code: rule_id,
            message: format!("German punctuation prohibits space before '{ch}'"),
            suggestions: vec![punct],
        },
    );
}

pub(super) fn check_spanish_char(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    range: Range<usize>,
    ch: char,
    state: &mut SpanishQuoteState,
    out: &mut Vec<ProofSpan>,
) {
    match ch {
        '¿' => {
            if let Some(prev) = state.open_iq.replace(range) {
                push_span(
                    flattened,
                    out,
                    ProofSpanRequest {
                        paragraph_id,
                        byte_range: prev,
                        category: ProofCategory::Grammar,
                        severity: ProofSeverity::Warning,
                        code: rule_id,
                        message: "Unclosed Spanish opening '¿'".to_owned(),
                        suggestions: Vec::new(),
                    },
                );
            }
        }
        '?' => {
            state.open_iq = None;
        }
        '¡' => {
            if let Some(prev) = state.open_ex.replace(range) {
                push_span(
                    flattened,
                    out,
                    ProofSpanRequest {
                        paragraph_id,
                        byte_range: prev,
                        category: ProofCategory::Grammar,
                        severity: ProofSeverity::Warning,
                        code: rule_id,
                        message: "Unclosed Spanish opening '¡'".to_owned(),
                        suggestions: Vec::new(),
                    },
                );
            }
        }
        '!' => {
            state.open_ex = None;
        }
        _ => {}
    }
}

pub(super) fn horizontal_space_run_start(text: &str, byte_idx: usize) -> Option<usize> {
    let mut start = byte_idx;
    while let Some(prev) = text[..start].chars().next_back() {
        if is_french_space_char(prev) {
            start -= prev.len_utf8();
        } else {
            break;
        }
    }
    (start < byte_idx).then_some(start)
}

pub(super) fn check_space_before_punctuation(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    byte_idx: usize,
    ch: char,
    out: &mut Vec<ProofSpan>,
) {
    let text = &flattened.text;
    let Some(space_start) = horizontal_space_run_start(text, byte_idx) else {
        return;
    };
    if space_start == 0 {
        return;
    }
    if matches!(ch, ';' | ':' | '!' | '?')
        && flattened
            .language_at_byte(byte_idx)
            .is_some_and(|tag| tag.language() == "fr")
    {
        return;
    }
    if ch == '.' && is_dot_spacing_exception(text, byte_idx) {
        return;
    }
    if ch == ':'
        && text[byte_idx + 1..]
            .chars()
            .next()
            .is_some_and(|next| matches!(next, ')' | '(' | '-'))
    {
        return;
    }

    push_span(
        flattened,
        out,
        ProofSpanRequest {
            paragraph_id,
            byte_range: space_start..byte_idx + 1,
            category: ProofCategory::Style,
            severity: ProofSeverity::Suggestion,
            code: rule_id,
            message: format!("Remove extra space before '{ch}'"),
            suggestions: vec![ch.to_string()],
        },
    );
}

pub(super) fn is_dot_spacing_exception(text: &str, dot_idx: usize) -> bool {
    if text[..dot_idx].ends_with('.') || text[dot_idx + 1..].starts_with('.') {
        return true;
    }
    if text[..dot_idx].ends_with(". ") || text[dot_idx + 1..].starts_with(" .") {
        return true;
    }
    let after = &text[dot_idx + 1..];
    let Some(next) = after.chars().next() else {
        return false;
    };
    if next.is_ascii_digit() {
        return true;
    }
    if next.is_ascii_lowercase() {
        let ext_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        return (1..=10).contains(&ext_len);
    }
    false
}

pub(super) fn check_missing_space_after_comma_semi(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    byte_idx: usize,
    ch: char,
    out: &mut Vec<ProofSpan>,
) {
    let text = &flattened.text;
    let end = byte_idx + 1;
    let Some(next) = text[end..].chars().next() else {
        return;
    };
    if !next.is_alphabetic() {
        return;
    }
    if ch == ';' && is_xml_entity_before(&text[..byte_idx]) {
        return;
    }
    push_span(
        flattened,
        out,
        ProofSpanRequest {
            paragraph_id,
            byte_range: byte_idx..end,
            category: ProofCategory::Style,
            severity: ProofSeverity::Suggestion,
            code: rule_id,
            message: format!("Add space after '{ch}'"),
            suggestions: vec![format!("{ch} ")],
        },
    );
}

pub(super) fn is_xml_entity_before(before: &str) -> bool {
    let Some(amp) = before.rfind('&') else {
        return false;
    };
    let entity = &before[amp + 1..];
    (2..=8).contains(&entity.len()) && entity.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub(super) fn is_relative_path_dotdot(text: &str, start: usize, end: usize) -> bool {
    text[end..].starts_with('/')
        || text[end..].starts_with('\\')
        || text[..start].ends_with('/')
        || text[..start].ends_with('\\')
}

pub(super) fn is_capitalized_proper_noun(word: &str) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_uppercase() && chars.any(char::is_lowercase)
}

pub(super) fn is_past_participle_token(lower: &str) -> bool {
    if matches!(
        lower,
        "written"
            | "built"
            | "sent"
            | "made"
            | "done"
            | "broken"
            | "chosen"
            | "driven"
            | "forgotten"
            | "forgiven"
            | "frozen"
            | "given"
            | "grown"
            | "hidden"
            | "known"
            | "paid"
            | "proven"
            | "shown"
            | "sold"
            | "spoken"
            | "stolen"
            | "taken"
            | "taught"
            | "thrown"
            | "told"
            | "understood"
            | "worn"
            | "won"
            | "caught"
            | "found"
            | "held"
            | "kept"
            | "led"
            | "left"
            | "lost"
            | "seen"
            | "spent"
            | "struck"
            | "torn"
            | "woken"
    ) {
        return true;
    }
    if lower.len() < 4 || !lower.ends_with("ed") || !lower.chars().all(char::is_alphabetic) {
        return false;
    }
    if matches!(
        lower,
        "red"
            | "bed"
            | "shed"
            | "sled"
            | "hundred"
            | "kindred"
            | "hatred"
            | "biped"
            | "quadruped"
            | "sacred"
            | "wicked"
            | "naked"
            | "crooked"
            | "jagged"
            | "ragged"
            | "rugged"
            | "wretched"
    ) {
        return false;
    }
    if lower.ends_with("eed")
        && !matches!(
            lower,
            "freed" | "agreed" | "disagreed" | "decreed" | "guaranteed" | "refereed"
        )
    {
        return false;
    }
    true
}

pub(super) fn match_wordy_phrase<'a>(
    text: &str,
    window: &[WordToken<'_>],
) -> Option<(usize, &'a str)> {
    for &(phrase, replacement) in WORDY_PHRASES {
        if window.len() < phrase.len() {
            continue;
        }
        let slice = &window[..phrase.len()];
        let all_match = slice
            .iter()
            .zip(phrase)
            .all(|(tok, expected)| !tok.skip && tok.lower == *expected);
        if !all_match {
            continue;
        }
        let contiguous = slice
            .windows(2)
            .all(|pair| is_horizontal_whitespace_only(&text[pair[0].end..pair[1].start]));
        if contiguous {
            return Some((phrase.len(), replacement));
        }
    }
    None
}

pub(super) fn check_double_hyphen(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    excluded: &[Range<usize>],
    start: usize,
    out: &mut Vec<ProofSpan>,
) -> usize {
    let bytes = flattened.text.as_bytes();
    let mut end = start;
    while end < bytes.len() && bytes[end] == b'-' {
        end += 1;
    }
    if end - start != 2
        || is_excluded(start..end, excluded)
        || flattened.overlaps_no_proof(start..end)
    {
        return end;
    }
    if is_dash_between_words(&flattened.text, start, end) {
        push_span(
            flattened,
            out,
            ProofSpanRequest {
                paragraph_id,
                byte_range: start..end,
                category: ProofCategory::Style,
                severity: ProofSeverity::Suggestion,
                code: rule_id,
                message: "Consider replacing \"--\" with an em dash \"—\"".to_owned(),
                suggestions: vec!["—".to_owned()],
            },
        );
    }
    end
}

pub(super) fn is_dash_between_words(text: &str, start: usize, end: usize) -> bool {
    let left_char = text[..start].chars().next_back();
    let right_char = text[end..].chars().next();
    let (Some(left), Some(right)) = (left_char, right_char) else {
        return false;
    };
    if is_dash_word_edge(left) && is_dash_word_edge(right) {
        return true;
    }
    if is_french_space_char(left) && is_french_space_char(right) {
        let left_word = text[..start]
            .trim_end_matches(is_french_space_char)
            .chars()
            .next_back();
        let right_word = text[end..]
            .trim_start_matches(is_french_space_char)
            .chars()
            .next();
        return left_word.is_some_and(is_dash_word_edge)
            && right_word.is_some_and(is_dash_word_edge);
    }
    false
}

pub(super) fn is_dash_word_edge(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '"' | '\'' | '”' | '’' | ')' | '“' | '‘' | '(')
}

pub(super) fn check_ascii_ellipsis(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    excluded: &[Range<usize>],
    start: usize,
    out: &mut Vec<ProofSpan>,
) -> usize {
    let bytes = flattened.text.as_bytes();
    let mut end = start;
    while end < bytes.len() && bytes[end] == b'.' {
        end += 1;
    }
    if end - start == 3
        && !is_excluded(start..end, excluded)
        && !flattened.overlaps_no_proof(start..end)
    {
        push_span(
            flattened,
            out,
            ProofSpanRequest {
                paragraph_id,
                byte_range: start..end,
                category: ProofCategory::Style,
                severity: ProofSeverity::Suggestion,
                code: rule_id,
                message: "Consider replacing \"...\" with ellipsis \"…\"".to_owned(),
                suggestions: vec!["…".to_owned()],
            },
        );
    }
    end
}
