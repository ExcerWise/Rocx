//! Bounded HTML-subset parser converting Zotero server-formatted citations/bibliographies
//! into safe [`ZoteroStyledRun`] / [`ZoteroStyledParagraph`] values.

use rocx_contracts::{ZoteroStyledParagraph, ZoteroStyledRun, sanitize_hyperlink_url};

const MAX_HTML_INPUT_BYTES: usize = 256 * 1024;
const MAX_HTML_RUNS: usize = 512;

#[derive(Default, Clone)]
struct StyleState {
    bold: u32,
    italic: u32,
    underline: u32,
    sup: u32,
    sub: u32,
    small_caps: u32,
    href: Option<String>,
    skip: u32,
}

impl StyleState {
    fn to_run(&self, text: String) -> ZoteroStyledRun {
        ZoteroStyledRun {
            text,
            bold: self.bold > 0,
            italic: self.italic > 0,
            underline: self.underline > 0,
            superscript: self.sup > 0,
            subscript: self.sub > 0,
            small_caps: self.small_caps > 0,
            hyperlink_url: self.href.clone(),
        }
    }
}

fn decode_basic_entities(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;

    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp..];

        if let Some(semi) = after.find(';') {
            let entity = &after[1..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some('\u{00A0}'),
                "ndash" => Some('\u{2013}'),
                "mdash" => Some('\u{2014}'),
                e if e.starts_with('#') => e[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };

            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }

        out.push('&');
        rest = &after[1..];
    }

    out.push_str(rest);
    out
}

fn extract_attr(attrs: &str, name: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let needle = format!("{name}=");
    let pos = lower.find(&needle)?;
    let val_start = pos + needle.len();
    let rest = &attrs[val_start..];

    if let Some(quote) = rest.chars().next().filter(|&c| c == '"' || c == '\'') {
        let inner = &rest[1..];
        let end = inner.find(quote)?;

        return Some(decode_basic_entities(&inner[..end]));
    }

    let end = rest
        .find(|c: char| c.is_whitespace() || c == '>')
        .unwrap_or(rest.len());

    Some(decode_basic_entities(&rest[..end]))
}

fn apply_open_tag(tag_raw: &str, state: &mut StyleState) {
    let trimmed = tag_raw.trim().trim_end_matches('/').trim();
    let (name, attrs) = trimmed
        .split_once(char::is_whitespace)
        .unwrap_or((trimmed, ""));
    let lower = name.to_ascii_lowercase();

    match lower.as_str() {
        "b" | "strong" => state.bold += 1,
        "i" | "em" => state.italic += 1,
        "u" => state.underline += 1,
        "sup" => state.sup += 1,
        "sub" => state.sub += 1,
        "script" | "style" => state.skip += 1,
        "span" => {
            if let Some(style) = extract_attr(attrs, "style")
                && style
                    .to_ascii_lowercase()
                    .replace(' ', "")
                    .contains("font-variant:small-caps")
            {
                state.small_caps += 1;
            }
        }
        "a" => {
            if let Some(href) = extract_attr(attrs, "href") {
                state.href = sanitize_hyperlink_url(&href);
            }
        }
        _ => {}
    }
}

fn apply_close_tag(tag_raw: &str, state: &mut StyleState) {
    let name = tag_raw
        .trim_start_matches('/')
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    match name.as_str() {
        "b" | "strong" => state.bold = state.bold.saturating_sub(1),
        "i" | "em" => state.italic = state.italic.saturating_sub(1),
        "u" => state.underline = state.underline.saturating_sub(1),
        "sup" => state.sup = state.sup.saturating_sub(1),
        "sub" => state.sub = state.sub.saturating_sub(1),
        "script" | "style" => state.skip = state.skip.saturating_sub(1),
        "span" => state.small_caps = state.small_caps.saturating_sub(1),
        "a" => state.href = None,
        _ => {}
    }
}

fn flush_text(raw: &str, state: &StyleState, runs: &mut Vec<ZoteroStyledRun>) {
    if state.skip > 0 || raw.is_empty() || runs.len() >= MAX_HTML_RUNS {
        return;
    }

    let decoded = decode_basic_entities(raw);

    if decoded.is_empty() {
        return;
    }

    let candidate = state.to_run(decoded);

    if let Some(last) = runs.last_mut()
        && last.bold == candidate.bold
        && last.italic == candidate.italic
        && last.underline == candidate.underline
        && last.superscript == candidate.superscript
        && last.subscript == candidate.subscript
        && last.small_caps == candidate.small_caps
        && last.hyperlink_url == candidate.hyperlink_url
    {
        last.text.push_str(&candidate.text);
        return;
    }

    runs.push(candidate);
}

/// Parses a bounded HTML formatting fragment into safe [`ZoteroStyledRun`] entries.
#[must_use]
pub fn parse_html_styled_runs(html: &str) -> Vec<ZoteroStyledRun> {
    let slice = if html.len() > MAX_HTML_INPUT_BYTES {
        let mut end = MAX_HTML_INPUT_BYTES;

        while end > 0 && !html.is_char_boundary(end) {
            end -= 1;
        }
        &html[..end]
    } else {
        html
    };
    let mut state = StyleState::default();
    let mut runs = Vec::new();
    let mut rest = slice;

    while let Some(lt) = rest.find('<') {
        flush_text(&rest[..lt], &state, &mut runs);
        let after_lt = &rest[lt + 1..];

        let Some(gt) = after_lt.find('>') else {
            break;
        };
        let tag = &after_lt[..gt];

        if tag.starts_with('/') {
            apply_close_tag(tag, &mut state);
        } else if !tag.starts_with('!') && !tag.starts_with('?') {
            apply_open_tag(tag, &mut state);
        }

        rest = &after_lt[gt + 1..];
    }

    flush_text(rest, &state, &mut runs);
    runs
}

/// Parses a Zotero `format=bib` HTML response into styled bibliography entry paragraphs.
#[must_use]
pub fn parse_html_bib_paragraphs(html: &str) -> Vec<ZoteroStyledParagraph> {
    let mut paragraphs = Vec::new();
    let mut rest = html;

    while let Some(start) = rest.find("csl-entry") {
        let after_class = &rest[start..];
        let Some(gt) = after_class.find('>') else {
            break;
        };
        let inner_start = &after_class[gt + 1..];
        let end = inner_start.find("</div>").unwrap_or(inner_start.len());
        let entry_html = &inner_start[..end];
        let runs = parse_html_styled_runs(entry_html);

        if !runs.is_empty() {
            paragraphs.push(ZoteroStyledParagraph {
                runs,
                style_id: Some("Bibliography".to_owned()),
                hanging_indent_twips: Some(720),
            });
        }

        rest = if end < inner_start.len() {
            &inner_start[end + 6..]
        } else {
            ""
        };
    }

    if paragraphs.is_empty() {
        let runs = parse_html_styled_runs(html);

        if !runs.is_empty() {
            paragraphs.push(ZoteroStyledParagraph {
                runs,
                style_id: Some("Bibliography".to_owned()),
                hanging_indent_twips: Some(720),
            });
        }
    }

    paragraphs
}

/// Concatenates the plain text of styled runs.
#[must_use]
pub fn runs_to_plain_text(runs: &[ZoteroStyledRun]) -> String {
    let mut out = String::new();

    for r in runs {
        out.push_str(&r.text);
    }

    out
}
