//! Token-based word counting algorithms across visible document text.

use rocx_contracts::WordCountMethod;
use unicode_segmentation::UnicodeSegmentation;

/// Counts words in `text` using the selected [`WordCountMethod`].
///
/// Every method is strictly token-based, deterministic, allocation-free, and additive across
/// paragraphs and cursor-split halves.
#[must_use]
pub fn count_words_in_text(text: &str, method: WordCountMethod) -> usize {
    match method {
        WordCountMethod::Uax29 => text.unicode_words().count(),
        WordCountMethod::MicrosoftWord => count_microsoft_word(text),
        WordCountMethod::LibreOfficeWriter => count_libreoffice_writer(text),
        WordCountMethod::Whitespace => count_whitespace(text),
        WordCountMethod::AlphabeticOnly => text
            .unicode_words()
            .filter(|w| w.chars().any(char::is_alphabetic))
            .count(),
    }
}

fn count_whitespace(text: &str) -> usize {
    text.split(|ch: char| ch.is_whitespace() || ch == '\u{FFFC}')
        .filter(|tok| !tok.is_empty())
        .count()
}

fn is_ms_dash_separator(ch: char) -> bool {
    matches!(ch, '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}')
}

fn is_ms_separator(ch: char) -> bool {
    ch.is_whitespace() || ch == '\u{FFFC}' || is_ms_dash_separator(ch)
}

fn is_han_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{323AF}'
    )
}

fn is_hiragana_char(ch: char) -> bool {
    matches!(ch, '\u{3040}'..='\u{309F}')
}

fn is_katakana_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{30A0}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}'
    )
}

fn is_bopomofo_char(ch: char) -> bool {
    matches!(ch, '\u{3100}'..='\u{312F}' | '\u{31A0}'..='\u{31BF}')
}

fn is_east_asian_word_char(ch: char) -> bool {
    is_han_char(ch) || is_hiragana_char(ch) || is_katakana_char(ch) || is_bopomofo_char(ch)
}

fn is_invisible_format_char(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{00AD}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
        )
}

fn is_dash_adjacent_quote_or_punct(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\''
            | '.'
            | ','
            | '!'
            | '?'
            | ';'
            | ':'
            | '('
            | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '\u{2018}'
            | '\u{2019}'
            | '\u{201C}'
            | '\u{201D}'
            | '\u{00AB}'
            | '\u{00BB}'
            | '\u{3001}'
            | '\u{3002}'
            | '\u{300C}'
            | '\u{300D}'
            | '\u{300E}'
            | '\u{300F}'
            | '\u{FF01}'
            | '\u{FF0C}'
            | '\u{FF0E}'
            | '\u{FF1F}'
    )
}

#[derive(Default)]
struct MsRunState {
    count: usize,
    in_run: bool,
    has_visible: bool,
    has_non_quote_punct: bool,
    started_after_dash: bool,
    prev_was_dash: bool,
}

impl MsRunState {
    fn flush(&mut self, ended_by_dash: bool) {
        if self.in_run && self.has_visible {
            let pure_dash_adjacent_punct =
                !self.has_non_quote_punct && (self.started_after_dash || ended_by_dash);
            if !pure_dash_adjacent_punct {
                self.count = self.count.saturating_add(1);
            }
        }
        self.in_run = false;
        self.has_visible = false;
        self.has_non_quote_punct = false;
        self.started_after_dash = false;
    }

    fn push_non_cjk(&mut self, ch: char) {
        if !self.in_run {
            self.in_run = true;
            self.started_after_dash = self.prev_was_dash;
        }
        if !is_invisible_format_char(ch) {
            self.has_visible = true;
            if !is_dash_adjacent_quote_or_punct(ch) {
                self.has_non_quote_punct = true;
            }
        }
        self.prev_was_dash = false;
    }
}

fn count_microsoft_word(text: &str) -> usize {
    let mut st = MsRunState::default();
    for ch in text.chars() {
        if is_ms_separator(ch) {
            let is_dash = is_ms_dash_separator(ch);
            st.flush(is_dash);
            st.prev_was_dash = is_dash;
        } else if is_east_asian_word_char(ch) {
            st.flush(false);
            st.count = st.count.saturating_add(1);
            st.prev_was_dash = false;
        } else {
            st.push_non_cjk(ch);
        }
    }
    st.flush(false);
    st.count
}

fn is_joinable_hyphen_seg(seg: &str) -> bool {
    matches!(seg, "-" | "\u{2010}" | "\u{2011}")
}

fn segment_is_word_like(seg: &str) -> bool {
    seg.chars().any(|c| c.is_alphabetic() || c.is_numeric())
}

fn count_east_asian_in_segment(seg: &str) -> usize {
    seg.chars().filter(|&c| is_east_asian_word_char(c)).count()
}

fn count_libreoffice_writer(text: &str) -> usize {
    let mut count = 0usize;
    let mut prev_joinable_word = false;
    let mut pending_hyphen = false;

    for seg in text.split_word_bounds() {
        if is_joinable_hyphen_seg(seg) {
            if prev_joinable_word && !pending_hyphen {
                pending_hyphen = true;
            } else {
                prev_joinable_word = false;
                pending_hyphen = false;
            }
            continue;
        }
        if !segment_is_word_like(seg) {
            prev_joinable_word = false;
            pending_hyphen = false;
            continue;
        }

        let ea_count = count_east_asian_in_segment(seg);
        if ea_count > 0
            && seg
                .chars()
                .all(|c| is_east_asian_word_char(c) || is_invisible_format_char(c))
        {
            count = count.saturating_add(ea_count);
            prev_joinable_word = false;
            pending_hyphen = false;
            continue;
        }

        if !(prev_joinable_word && pending_hyphen) {
            count = count.saturating_add(1);
        }
        prev_joinable_word = true;
        pending_hyphen = false;
    }

    count
}

#[cfg(test)]
mod tests;
