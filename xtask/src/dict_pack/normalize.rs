#![forbid(unsafe_code)]

use std::collections::BTreeSet;

/// Cleaning policy flags tailored to a language's orthographic conventions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanPolicy {
    /// Permit ASCII Latin letters (`A-Z`, `a-z`).
    pub allow_ascii_latin: bool,
    /// Permit barred-i (`ɨ`/`Ɨ`) and barred-u (`ʉ`/`Ʉ`) used in Tupian/Amazonian orthographies.
    pub allow_barred_vowels: bool,
    /// Permit glottal `ʔ` (saltillo/glottal) used in TuDeT and Salish orthographies.
    pub allow_saltillo_glottal: bool,
    /// Permit word-initial apostrophe/glottal stop (`'`, `ʼ`, `ꞌ`) such as Kaingang `'Ó` or Xavante `'re`.
    pub allow_initial_apostrophe: bool,
    /// Permit North American Indigenous extended Latin letters (ogonek, barred-l, caron, macron, eng, Lushootseed).
    pub allow_extended_latin: bool,
    /// Permit medial `:` for vowel length (e.g. Mohawk `shé:kon`).
    pub allow_medial_colon: bool,
    /// Permit Cherokee syllabary (`U+13A0..=U+13FF`, `U+AB70..=U+ABBF`).
    pub allow_cherokee: bool,
    /// Permit Unified Canadian Aboriginal Syllabics (`U+1400..=U+167F`, `U+18B0..=U+18FF`).
    pub allow_ucas: bool,
}

impl Default for CleanPolicy {
    fn default() -> Self {
        Self {
            allow_ascii_latin: true,
            allow_barred_vowels: true,
            allow_saltillo_glottal: false,
            allow_initial_apostrophe: true,
            allow_extended_latin: false,
            allow_medial_colon: false,
            allow_cherokee: false,
            allow_ucas: false,
        }
    }
}

/// Parses RFC-4180 CSV text (supporting quoted fields, escaped `""`, and CRLF/LF line endings).
pub fn parse_csv_records(input: &str) -> Result<Vec<Vec<String>>, String> {
    let text = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut in_quotes = false;

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            '"' if field.is_empty() => in_quotes = true,
            ',' => {
                row.push(std::mem::take(&mut field));
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                push_csv_row(&mut rows, &mut row, &mut field);
            }
            '\n' => push_csv_row(&mut rows, &mut row, &mut field),
            other => field.push(other),
        }
    }
    if in_quotes {
        return Err("unterminated quoted field in CSV".to_owned());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

fn push_csv_row(rows: &mut Vec<Vec<String>>, row: &mut Vec<String>, field: &mut String) {
    row.push(std::mem::take(field));
    if row.len() > 1 || !row[0].is_empty() {
        rows.push(std::mem::take(row));
    } else {
        row.clear();
    }
}

/// Extracts surface orthographic stems from a GiellaLT / Apertium `.lexc` file.
pub fn extract_lexc_stems(lexc: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut skip_section = true;

    for raw_line in lexc.lines() {
        let line = strip_lexc_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix("LEXICON") {
            let sec = name.trim();
            skip_section =
                sec.eq_ignore_ascii_case("Root") || sec.eq_ignore_ascii_case("Punctuation");
            continue;
        }
        if line.starts_with("Multichar_Symbols") || line.starts_with("Definitions") {
            skip_section = true;
            continue;
        }
        if skip_section {
            continue;
        }
        if let Some(stem) = parse_lexc_entry_stem(line) {
            out.push(stem);
        }
    }
    out
}

fn strip_lexc_comment(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            i = i.saturating_add(2);
            continue;
        }
        if bytes[i] == b'!' {
            return &raw[..i];
        }
        i += 1;
    }
    raw
}

fn parse_lexc_entry_stem(line: &str) -> Option<String> {
    let before_semi = line.strip_suffix(';')?.trim();
    if before_semi.is_empty()
        || before_semi.starts_with('<')
        || before_semi.starts_with('#')
        || before_semi.contains("0:")
    {
        return None;
    }
    let without_gloss = strip_trailing_lexc_gloss(before_gloss_trim(before_semi));
    let mut parts = without_gloss.split_whitespace();
    let entry = parts.next()?;
    let _continuation = parts.next()?;

    let surface = match split_unescaped_colon(entry) {
        Some((_, lower)) => lower,
        None => entry,
    };
    if surface.is_empty()
        || surface == "0"
        || surface.starts_with("xxx")
        || surface.contains("%<")
        || surface.contains("%>")
        || surface.contains("%{")
        || surface.contains("%}")
        || surface.contains('@')
        || surface.contains('^')
        || surface.contains('+')
        || surface.contains('#')
        || surface.contains('>')
        || surface.contains('<')
    {
        return None;
    }
    let unescaped = unescape_lexc_token(surface);
    if unescaped.chars().any(char::is_numeric) {
        return None;
    }
    Some(unescaped)
}

fn before_gloss_trim(s: &str) -> &str {
    s.trim()
}

fn strip_trailing_lexc_gloss(s: &str) -> &str {
    if let Some(stripped) = s.strip_suffix('"')
        && let Some(open) = stripped.rfind('"')
    {
        return stripped[..open].trim();
    }
    s
}

fn split_unescaped_colon(entry: &str) -> Option<(&str, &str)> {
    let bytes = entry.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            i = i.saturating_add(2);
            continue;
        }
        if bytes[i] == b':' {
            return Some((&entry[..i], &entry[i + 1..]));
        }
        i += 1;
    }
    None
}

fn unescape_lexc_token(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '%'
            && let Some(next) = chars.next()
        {
            out.push(next);
            continue;
        }
        out.push(ch);
    }
    out
}

/// Extracts lemma and inflected surface forms from a UniMorph TSV file.
pub fn extract_unimorph_forms(tsv: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in tsv.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut cols = trimmed.split('\t');
        if let Some(lemma) = cols.next()
            && !lemma.trim().is_empty()
        {
            out.push(lemma.trim().to_owned());
        }
        if let Some(form) = cols.next()
            && !form.trim().is_empty()
        {
            out.push(form.trim().to_owned());
        }
    }
    out
}

/// Extracts surface `FORM` and `LEMMA` tokens from a CoNLL-U treebank payload.
pub fn extract_conllu_tokens(conllu: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in conllu.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('\t').collect();
        if cols.len() < 4 {
            continue;
        }
        let id = cols[0];
        if id.contains('-') || id.contains('.') {
            continue;
        }
        let upos = cols[3];
        if matches!(upos, "PUNCT" | "SYM" | "X") {
            continue;
        }
        if cols[1] != "_" {
            out.push(cols[1].to_owned());
        }
        if cols[2] != "_" && cols[2] != cols[1] {
            out.push(cols[2].to_owned());
        }
    }
    out
}

/// Normalizes common Latin combining sequences into NFC while keeping `g̃` (`g` + `\u{0303}`) intact.
#[must_use]
pub fn normalize_latin_nfc(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut iter = input.chars().peekable();
    while let Some(base) = iter.next() {
        if let Some(&comb) = iter.peek()
            && let Some(composed) = compose_latin_pair(base, comb)
        {
            iter.next();
            out.push(composed);
            continue;
        }
        out.push(base);
    }
    out
}

fn compose_latin_pair(base: char, comb: char) -> Option<char> {
    match (base, comb) {
        ('a', '\u{0300}') => Some('à'),
        ('a', '\u{0301}') => Some('á'),
        ('a', '\u{0302}') => Some('â'),
        ('a', '\u{0303}') => Some('ã'),
        ('a', '\u{0304}') => Some('ā'),
        ('a', '\u{0308}') => Some('ä'),
        ('a', '\u{0328}') => Some('ą'),
        ('A', '\u{0300}') => Some('À'),
        ('A', '\u{0301}') => Some('Á'),
        ('A', '\u{0302}') => Some('Â'),
        ('A', '\u{0303}') => Some('Ã'),
        ('A', '\u{0304}') => Some('Ā'),
        ('A', '\u{0308}') => Some('Ä'),
        ('A', '\u{0328}') => Some('Ą'),
        ('c', '\u{030C}') => Some('č'),
        ('C', '\u{030C}') => Some('Č'),
        ('c', '\u{0327}') => Some('ç'),
        ('C', '\u{0327}') => Some('Ç'),
        ('e', '\u{0300}') => Some('è'),
        ('e', '\u{0301}') => Some('é'),
        ('e', '\u{0302}') => Some('ê'),
        ('e', '\u{0303}') => Some('ẽ'),
        ('e', '\u{0304}') => Some('ē'),
        ('e', '\u{0308}') => Some('ë'),
        ('e', '\u{0328}') => Some('ę'),
        ('E', '\u{0300}') => Some('È'),
        ('E', '\u{0301}') => Some('É'),
        ('E', '\u{0302}') => Some('Ê'),
        ('E', '\u{0303}') => Some('Ẽ'),
        ('E', '\u{0304}') => Some('Ē'),
        ('E', '\u{0308}') => Some('Ë'),
        ('E', '\u{0328}') => Some('Ę'),
        ('g', '\u{030C}') => Some('ǧ'),
        ('G', '\u{030C}') => Some('Ǧ'),
        ('h', '\u{030C}') => Some('ȟ'),
        ('H', '\u{030C}') => Some('Ȟ'),
        ('i', '\u{0300}') => Some('ì'),
        ('i', '\u{0301}') => Some('í'),
        ('i', '\u{0302}') => Some('î'),
        ('i', '\u{0303}') => Some('ĩ'),
        ('i', '\u{0304}') => Some('ī'),
        ('i', '\u{0308}') => Some('ï'),
        ('i', '\u{0328}') => Some('į'),
        ('I', '\u{0300}') => Some('Ì'),
        ('I', '\u{0301}') => Some('Í'),
        ('I', '\u{0302}') => Some('Î'),
        ('I', '\u{0303}') => Some('Ĩ'),
        ('I', '\u{0304}') => Some('Ī'),
        ('I', '\u{0308}') => Some('Ï'),
        ('I', '\u{0328}') => Some('Į'),
        ('n', '\u{0303}') => Some('ñ'),
        ('N', '\u{0303}') => Some('Ñ'),
        ('o', '\u{0300}') => Some('ò'),
        ('o', '\u{0301}') => Some('ó'),
        ('o', '\u{0302}') => Some('ô'),
        ('o', '\u{0303}') => Some('õ'),
        ('o', '\u{0304}') => Some('ō'),
        ('o', '\u{0308}') => Some('ö'),
        ('o', '\u{0328}') => Some('ǫ'),
        ('O', '\u{0300}') => Some('Ò'),
        ('O', '\u{0301}') => Some('Ó'),
        ('O', '\u{0302}') => Some('Ô'),
        ('O', '\u{0303}') => Some('Õ'),
        ('O', '\u{0304}') => Some('Ō'),
        ('O', '\u{0308}') => Some('Ö'),
        ('O', '\u{0328}') => Some('Ǫ'),
        ('s', '\u{030C}') => Some('š'),
        ('S', '\u{030C}') => Some('Š'),
        ('u', '\u{0300}') => Some('ù'),
        ('u', '\u{0301}') => Some('ú'),
        ('u', '\u{0302}') => Some('û'),
        ('u', '\u{0303}') => Some('ũ'),
        ('u', '\u{0304}') => Some('ū'),
        ('u', '\u{0308}') => Some('ü'),
        ('U', '\u{0300}') => Some('Ù'),
        ('U', '\u{0301}') => Some('Ú'),
        ('U', '\u{0302}') => Some('Û'),
        ('U', '\u{0303}') => Some('Ũ'),
        ('U', '\u{0304}') => Some('Ū'),
        ('U', '\u{0308}') => Some('Ü'),
        ('y', '\u{0301}') => Some('ý'),
        ('y', '\u{0303}') => Some('ỹ'),
        ('y', '\u{0308}') => Some('ÿ'),
        ('Y', '\u{0301}') => Some('Ý'),
        ('Y', '\u{0303}') => Some('Ỹ'),
        ('z', '\u{030C}') => Some('ž'),
        ('Z', '\u{030C}') => Some('Ž'),
        _ => None,
    }
}

/// Strips MediaWiki templates, links, tables, tags, and formatting to extract plain prose words.
#[must_use]
pub fn strip_wikitext_markup(raw: &str) -> String {
    let no_templates = strip_nested_delimiters(raw, "{{", "}}");
    let no_tables = strip_wiki_table_attrs(&no_templates);
    let no_tags = strip_xml_tags(&no_tables);
    let mut out = String::with_capacity(no_tags.len());
    let mut rest = no_tags.as_str();
    while let Some(start) = rest.find("[[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else {
            rest = after;
            break;
        };
        let inner = &after[..end];
        let lower = inner.to_ascii_lowercase();
        if !lower.starts_with("category:")
            && !lower.starts_with("categoria:")
            && !lower.starts_with("file:")
            && !lower.starts_with("arquivo:")
            && !lower.starts_with("image:")
            && !lower.starts_with("wikipedia:")
            && !lower.contains(':')
        {
            let label = inner.rsplit_once('|').map_or(inner, |(_, r)| r);
            let clean = if label.starts_with("Wp/") || label.starts_with("Wt/") {
                label.rsplit_once('/').map_or(label, |(_, r)| r)
            } else {
                label
            };
            out.push_str(clean);
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out.replace("'''", " ")
        .replace("''", " ")
        .replace("==", " ")
}

fn strip_wiki_table_attrs(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("{|") || trimmed.starts_with("|}") || trimmed.starts_with("|-") {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix('|')
            .or_else(|| trimmed.strip_prefix('!'))
            && let Some((_, cell)) = rest.split_once('|')
        {
            out.push_str(cell);
            out.push('\n');
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn strip_nested_delimiters(input: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut depth = 0usize;
    let mut rest = input;
    while !rest.is_empty() {
        if rest.starts_with(open) {
            depth += 1;
            rest = &rest[open.len()..];
        } else if rest.starts_with(close) {
            depth = depth.saturating_sub(1);
            rest = &rest[close.len()..];
        } else if let Some(ch) = rest.chars().next() {
            if depth == 0 {
                out.push(ch);
            }
            rest = &rest[ch.len_utf8()..];
        }
    }
    out
}

fn strip_xml_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Cleans raw lexicon strings or prose extracts and inserts valid orthographic words into `out`.
pub fn collect_clean_words(raw: &str, policy: CleanPolicy, out: &mut BTreeSet<String>) {
    let without_glosses = strip_bracketed_glosses(raw);
    for segment in without_glosses
        .split(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';' | '/' | '~' | '|'))
    {
        if segment.starts_with('*') || segment.contains('=') {
            continue;
        }
        let trimmed = trim_outer_punctuation(segment, policy.allow_initial_apostrophe);
        if trimmed.is_empty() {
            continue;
        }
        let normalized = normalize_apostrophes_and_nfc(trimmed);
        emit_token_and_hyphen_parts(&normalized, policy, out);
    }
}

fn strip_bracketed_glosses(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut depth_paren = 0usize;
    let mut depth_sq = 0usize;
    for ch in input.chars() {
        match ch {
            '(' => depth_paren += 1,
            ')' => depth_paren = depth_paren.saturating_sub(1),
            '[' => depth_sq += 1,
            ']' => depth_sq = depth_sq.saturating_sub(1),
            _ if depth_paren == 0 && depth_sq == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

fn trim_outer_punctuation(raw: &str, allow_initial_apostrophe: bool) -> &str {
    let mut s = raw.trim_end_matches(|ch: char| {
        matches!(
            ch,
            '.' | ':'
                | '!'
                | '?'
                | '"'
                | '“'
                | '”'
                | '«'
                | '»'
                | '-'
                | '–'
                | '—'
                | '\''
                | '’'
                | '‘'
                | '`'
                | '*'
        )
    });
    s = s.trim_start_matches(|ch: char| {
        if allow_initial_apostrophe && matches!(ch, '\'' | '’' | 'ʼ' | 'ꞌ') {
            return false;
        }
        matches!(
            ch,
            '.' | ':'
                | '!'
                | '?'
                | '"'
                | '“'
                | '”'
                | '«'
                | '»'
                | '-'
                | '–'
                | '—'
                | '‘'
                | '`'
                | '*'
        )
    });
    // Strip unbalanced quote-style apostrophes only when followed by uppercase or very short noise.
    if s.starts_with(['\'', '’']) && s.chars().filter(|c| c.is_alphabetic()).count() < 2 {
        s = s.trim_start_matches(['\'', '’']);
    }
    s
}

fn normalize_apostrophes_and_nfc(raw: &str) -> String {
    let mapped: String = raw
        .chars()
        .map(|ch| match ch {
            '’' | 'ʼ' | 'ꞌ' | '`' => '\'',
            '\u{A789}' => ':',
            other => other,
        })
        .collect();
    normalize_latin_nfc(&mapped)
}

fn emit_token_and_hyphen_parts(token: &str, policy: CleanPolicy, out: &mut BTreeSet<String>) {
    if is_valid_orthographic_word(token, policy) {
        out.insert(token.to_owned());
    }
    if token.contains('-') {
        for part in token.split('-') {
            let trimmed = part.trim_matches('\'');
            if trimmed.chars().filter(|c| c.is_alphabetic()).count() >= 2
                && is_valid_orthographic_word(trimmed, policy)
            {
                out.insert(trimmed.to_owned());
            }
        }
    }
}

/// Returns `true` when `word` passes orthographic character checks for the configured lexicon policy.
#[must_use]
pub fn is_valid_orthographic_word(word: &str, policy: CleanPolicy) -> bool {
    let alpha_count = word.chars().filter(|c| c.is_alphabetic()).count();
    let min_alpha = if policy.allow_cherokee || policy.allow_ucas {
        1
    } else {
        2
    };
    if alpha_count < min_alpha || word.chars().count() > 64 {
        return false;
    }
    if word.contains("://") || word.starts_with("http") {
        return false;
    }
    if word.starts_with('-')
        || word.ends_with('-')
        || word.starts_with([':', '\u{A789}'])
        || word.ends_with([':', '\u{A789}'])
    {
        return false;
    }
    word.chars()
        .all(|ch| is_allowed_orthographic_char(ch, policy))
}

fn is_allowed_orthographic_char(ch: char, policy: CleanPolicy) -> bool {
    if policy.allow_cherokee && is_cherokee_char(ch) {
        return true;
    }
    if policy.allow_ucas && is_ucas_char(ch) {
        return true;
    }
    if policy.allow_ascii_latin && (ch.is_ascii_alphabetic() || matches!(ch, '\'' | '-')) {
        return true;
    }
    if policy.allow_medial_colon && matches!(ch, ':' | '\u{A789}') {
        return true;
    }
    if policy.allow_ascii_latin && is_common_latin_accent_or_mark(ch) {
        return true;
    }
    if policy.allow_barred_vowels && matches!(ch, 'ɨ' | 'Ɨ' | 'ʉ' | 'Ʉ') {
        return true;
    }
    if policy.allow_saltillo_glottal && matches!(ch, 'ʔ' | 'Ɂ' | 'ɂ') {
        return true;
    }
    policy.allow_extended_latin && is_na_extended_latin_char(ch)
}

fn is_cherokee_char(ch: char) -> bool {
    matches!(ch, '\u{13A0}'..='\u{13FF}' | '\u{AB70}'..='\u{ABBF}')
}

fn is_ucas_char(ch: char) -> bool {
    matches!(ch, '\u{1400}'..='\u{167F}' | '\u{18B0}'..='\u{18FF}')
}

fn is_common_latin_accent_or_mark(ch: char) -> bool {
    matches!(
        ch,
        '\u{0301}'
            | '\u{0302}'
            | '\u{0303}'
            | '\u{0304}'
            | '\u{0308}'
            | 'á'
            | 'à'
            | 'â'
            | 'ã'
            | 'ä'
            | 'é'
            | 'è'
            | 'ê'
            | 'ẽ'
            | 'ë'
            | 'í'
            | 'ì'
            | 'î'
            | 'ĩ'
            | 'ï'
            | 'ó'
            | 'ò'
            | 'ô'
            | 'õ'
            | 'ö'
            | 'ú'
            | 'ù'
            | 'û'
            | 'ũ'
            | 'ü'
            | 'ý'
            | 'ỹ'
            | 'ÿ'
            | 'ñ'
            | 'ç'
            | 'ű'
            | 'Á'
            | 'À'
            | 'Â'
            | 'Ã'
            | 'Ä'
            | 'É'
            | 'È'
            | 'Ê'
            | 'Ẽ'
            | 'Ë'
            | 'Í'
            | 'Ì'
            | 'Î'
            | 'Ĩ'
            | 'Ï'
            | 'Ó'
            | 'Ò'
            | 'Ô'
            | 'Õ'
            | 'Ö'
            | 'Ú'
            | 'Ù'
            | 'Û'
            | 'Ũ'
            | 'Ü'
            | 'Ý'
            | 'Ỹ'
            | 'Ñ'
            | 'Ç'
            | 'Ű'
    )
}

fn is_na_extended_latin_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{0300}'
            | '\u{030C}'
            | '\u{0313}'
            | '\u{0323}'
            | '\u{0328}'
            | '\u{0331}'
            | 'æ'
            | 'ø'
            | 'å'
            | 'Æ'
            | 'Ø'
            | 'Å'
            | 'ĸ'
            | 'ą'
            | 'ę'
            | 'į'
            | 'ǫ'
            | 'ų'
            | 'Ą'
            | 'Ę'
            | 'Į'
            | 'Ǫ'
            | 'Ų'
            | 'ł'
            | 'Ł'
            | 'ɬ'
            | 'č'
            | 'š'
            | 'ž'
            | 'ȟ'
            | 'ǧ'
            | 'ǩ'
            | 'ǰ'
            | 'Č'
            | 'Š'
            | 'Ž'
            | 'Ȟ'
            | 'Ǧ'
            | 'Ǩ'
            | 'ā'
            | 'ē'
            | 'ī'
            | 'ō'
            | 'ū'
            | 'ȳ'
            | 'Ā'
            | 'Ē'
            | 'Ī'
            | 'Ō'
            | 'Ū'
            | 'Ȳ'
            | 'ŋ'
            | 'Ŋ'
            | 'ə'
            | 'Ə'
            | 'ƛ'
            | 'ʷ'
            | 'ʸ'
            | 'ᶻ'
            | 'ḍ'
            | 'Ḍ'
            | 'ḥ'
            | 'Ḥ'
            | 'ṣ'
            | 'Ṣ'
            | 'ṭ'
            | 'Ṭ'
            | 'ȧ'
            | 'Ȧ'
            | 'ė'
            | 'Ė'
            | 'ȯ'
            | 'Ȯ'
            | 'ḣ'
            | 'Ḣ'
            | 'ḵ'
            | 'Ḵ'
            | 'ẍ'
            | 'Ẍ'
    )
}
