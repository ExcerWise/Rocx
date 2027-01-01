//! Declarative document zone resolution and scope matching for Scope 3/4 compliance rules.

use std::collections::{BTreeMap, BTreeSet};

use unicode_segmentation::UnicodeSegmentation;

use crate::compliance::compile::parse_length_to_twips;
use crate::compliance::document::ParagraphComplianceInput;
use crate::compliance::schema::{
    CompiledZoneRegexes, ComplianceRuleScope, ComplianceStory, ZoneSelector,
};

/// Resolved mapping from zone name to matching paragraph indices inside a document snapshot.
#[derive(Debug, Clone, Default)]
pub(crate) struct ResolvedDocumentZones {
    /// Custom and pseudo-zones indexed by paragraph position (`Vec<bool>` or `BTreeSet<usize>`).
    by_name: BTreeMap<String, BTreeSet<usize>>,
    /// Per-paragraph built-in pseudo-zones stored in lockstep with `snapshot.paragraphs`.
    pseudo_by_para: Vec<BTreeSet<String>>,
    /// Cached paragraph texts and word counts in lockstep with `snapshot.paragraphs`.
    pub(crate) texts: Vec<String>,
    pub(crate) word_counts: Vec<u32>,
}

impl ResolvedDocumentZones {
    /// Returns the ordered paragraph indices belonging to `zone_name`.
    #[must_use]
    pub(crate) fn indices_for_zone(&self, zone_name: &str) -> Vec<usize> {
        let lower = zone_name.trim().to_ascii_lowercase();
        if let Some(set) = self.by_name.get(&lower) {
            return set.iter().copied().collect();
        }
        let mut out = Vec::new();
        for (idx, pseudos) in self.pseudo_by_para.iter().enumerate() {
            if pseudos.contains(&lower) {
                out.push(idx);
            }
        }
        out
    }

    /// Returns `true` when paragraph index `para_idx` belongs to `zone_name`.
    #[must_use]
    pub(crate) fn paragraph_in_zone(&self, para_idx: usize, zone_name: &str) -> bool {
        let lower = zone_name.trim().to_ascii_lowercase();
        if let Some(set) = self.by_name.get(&lower) {
            return set.contains(&para_idx);
        }
        self.pseudo_by_para
            .get(para_idx)
            .is_some_and(|set| set.contains(&lower))
    }

    /// Returns the first zone name matching `para_idx` from `preferred`, or `"body"`.
    #[must_use]
    pub(crate) fn label_for_paragraph(&self, para_idx: usize, preferred: &[String]) -> String {
        for z in preferred {
            if self.paragraph_in_zone(para_idx, z) {
                return z.clone();
            }
        }
        if let Some(set) = self.pseudo_by_para.get(para_idx)
            && let Some(first) = set.iter().next()
        {
            return first.clone();
        }
        "body".to_owned()
    }

    /// Returns `true` when `para_idx` matches both `scope` and optional `extra_zones`.
    #[must_use]
    pub(crate) fn matches_scope(
        &self,
        para_idx: usize,
        para: &ParagraphComplianceInput,
        scope: Option<&ComplianceRuleScope>,
        extra_zones: &[String],
    ) -> bool {
        if !extra_zones.is_empty()
            && !extra_zones
                .iter()
                .any(|z| self.paragraph_in_zone(para_idx, z))
        {
            return false;
        }
        let Some(sc) = scope else {
            return true;
        };
        if !sc.zones.is_empty() && !sc.zones.iter().any(|z| self.paragraph_in_zone(para_idx, z)) {
            return false;
        }
        if sc
            .exclude_zones
            .iter()
            .any(|z| self.paragraph_in_zone(para_idx, z))
        {
            return false;
        }
        if !sc.stories.is_empty() && !sc.stories.contains(&para.story) {
            return false;
        }
        if !sc.style_ids.is_empty() && !matches_style_id(para, &sc.style_ids) {
            return false;
        }
        if !sc.outline_levels.is_empty()
            && !para
                .outline_level
                .is_some_and(|lvl| sc.outline_levels.contains(&lvl))
        {
            return false;
        }
        if let Some(min_lines) = sc.min_lines
            && para.laid_out_lines < min_lines
        {
            return false;
        }
        if let Some(max_lines) = sc.max_lines
            && para.laid_out_lines > max_lines
        {
            return false;
        }
        if let Some(min_words) = sc.min_words
            && self.word_counts.get(para_idx).copied().unwrap_or(0) < min_words
        {
            return false;
        }
        true
    }
}

/// Counts UAX #29 alphabetic/numeric word tokens in `text`.
#[must_use]
pub(crate) fn count_words(text: &str) -> u32 {
    text.unicode_words().count().min(u32::MAX as usize) as u32
}

/// Returns `true` if `text` starts and ends with quotation marks after trimming whitespace.
#[must_use]
pub(crate) fn has_outer_quotes(text: &str) -> bool {
    let trimmed = text.trim();
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    let Some(last) = trimmed.chars().next_back() else {
        return false;
    };
    if trimmed.chars().count() < 2 {
        return false;
    }
    let open = matches!(first, '"' | '“' | '«' | '„' | '\'');
    let close = matches!(last, '"' | '”' | '»' | '“' | '\'');
    open && close
}

/// Returns `true` if `text` begins with a quotation mark after trimming leading whitespace.
#[must_use]
pub(crate) fn starts_with_quote_mark(text: &str) -> bool {
    text.trim_start()
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '"' | '“' | '«' | '„' | '\''))
}

/// Resolves built-in pseudo-zones and pack-defined custom zones across `paragraphs`.
pub(crate) fn resolve_document_zones(
    paragraphs: &[ParagraphComplianceInput],
    zone_defs: &BTreeMap<String, ZoneSelector>,
    zone_regexes: &BTreeMap<String, CompiledZoneRegexes>,
) -> ResolvedDocumentZones {
    let mut texts = Vec::with_capacity(paragraphs.len());
    let mut word_counts = Vec::with_capacity(paragraphs.len());
    let mut pseudo_by_para = Vec::with_capacity(paragraphs.len());

    for para in paragraphs {
        let text = para.full_text();
        let words = count_words(&text);
        let pseudos = collect_builtin_pseudo_zones(para);
        texts.push(text);
        word_counts.push(words);
        pseudo_by_para.push(pseudos);
    }

    let mut by_name = BTreeMap::new();
    for (zone_name, selector) in zone_defs {
        let compiled = zone_regexes.get(zone_name);
        let matched = match selector {
            ZoneSelector::SectionByHeading {
                heading_outline_levels,
                heading_style_ids,
                include_heading,
                ..
            } => resolve_section_by_heading(
                paragraphs,
                &texts,
                compiled,
                heading_outline_levels,
                heading_style_ids,
                *include_heading,
            ),
            ZoneSelector::ParagraphPredicate { .. } => {
                resolve_paragraph_predicate(paragraphs, &texts, &word_counts, selector, compiled)
            }
        };
        by_name.insert(zone_name.trim().to_ascii_lowercase(), matched);
    }

    ResolvedDocumentZones {
        by_name,
        pseudo_by_para,
        texts,
        word_counts,
    }
}

fn collect_builtin_pseudo_zones(para: &ParagraphComplianceInput) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    let story_key = match para.story {
        ComplianceStory::Body => "body",
        ComplianceStory::Header => "header",
        ComplianceStory::Footer => "footer",
        ComplianceStory::Footnote => "footnote",
        ComplianceStory::Endnote => "endnote",
    };
    set.insert(story_key.to_owned());

    if let Some(lvl) = para.outline_level {
        set.insert("heading".to_owned());
        if (1..=6).contains(&lvl) {
            set.insert(format!("heading{lvl}"));
        }
    }
    if para.has_list_numbering {
        set.insert("listitem".to_owned());
    }
    if para.is_table_header_row {
        set.insert("tableheader".to_owned());
    } else if para.is_in_table {
        set.insert("tablecell".to_owned());
    }

    for candidate in [para.style_id.as_deref(), para.style_name.as_deref()]
        .into_iter()
        .flatten()
    {
        let norm = candidate
            .trim()
            .to_ascii_lowercase()
            .replace([' ', '_'], "");
        add_style_alias_zones(&norm, &mut set);
    }
    set
}

fn add_style_alias_zones(norm: &str, set: &mut BTreeSet<String>) {
    if norm == "title" || norm == "documenttitle" || norm == "título" {
        set.insert("title".to_owned());
    } else if norm == "subtitle" || norm == "subtítulo" {
        set.insert("subtitle".to_owned());
    } else if norm.contains("caption") || norm.contains("legenda") {
        set.insert("caption".to_owned());
    } else if norm.contains("quote") || norm.contains("citação") || norm.contains("citacao") {
        set.insert("quote".to_owned());
    } else if norm == "heading1" || norm == "título1" {
        set.insert("heading".to_owned());
        set.insert("heading1".to_owned());
    } else if norm == "heading2" || norm == "título2" {
        set.insert("heading".to_owned());
        set.insert("heading2".to_owned());
    } else if norm == "heading3" || norm == "título3" {
        set.insert("heading".to_owned());
        set.insert("heading3".to_owned());
    } else if norm == "heading4" {
        set.insert("heading".to_owned());
        set.insert("heading4".to_owned());
    } else if norm == "heading5" {
        set.insert("heading".to_owned());
        set.insert("heading5".to_owned());
    } else if norm == "heading6" {
        set.insert("heading".to_owned());
        set.insert("heading6".to_owned());
    }
}

fn matches_style_id(para: &ParagraphComplianceInput, allowed: &[String]) -> bool {
    allowed.iter().any(|target| {
        para.style_id
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(target))
            || para
                .style_name
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(target))
    })
}

fn resolve_section_by_heading(
    paragraphs: &[ParagraphComplianceInput],
    texts: &[String],
    compiled: Option<&CompiledZoneRegexes>,
    heading_outline_levels: &[u8],
    heading_style_ids: &[String],
    include_heading: bool,
) -> BTreeSet<usize> {
    let mut matched = BTreeSet::new();
    let Some(heading_rx) = compiled.and_then(|c| c.heading_regex.as_ref()) else {
        return matched;
    };
    let end_heading_rx = compiled.and_then(|c| c.end_heading_regex.as_ref());
    let end_para_rx = compiled.and_then(|c| c.end_paragraph_regex.as_ref());

    let mut active_level: Option<u8> = None;
    for (idx, para) in paragraphs.iter().enumerate() {
        if para.story != ComplianceStory::Body {
            continue;
        }
        let text = texts.get(idx).map_or("", String::as_str);
        let trimmed = text.trim();

        if let Some(open_lvl) = active_level {
            let closes_by_end_heading = end_heading_rx.is_some_and(|rx| {
                (is_heading_like(para) || is_short_heading_line(trimmed)) && rx.is_match(trimmed)
            });
            let closes_by_level = para
                .outline_level
                .is_some_and(|lvl| lvl <= open_lvl && !trimmed.is_empty());
            let closes_by_end_para = end_para_rx.is_some_and(|rx| rx.is_match(trimmed));
            if closes_by_end_heading || closes_by_level || closes_by_end_para {
                active_level = None;
            } else {
                matched.insert(idx);
                continue;
            }
        }

        let level_ok = heading_outline_levels.is_empty()
            || para
                .outline_level
                .is_some_and(|lvl| heading_outline_levels.contains(&lvl));
        let style_ok = heading_style_ids.is_empty() || matches_style_id(para, heading_style_ids);
        let heading_candidate = is_heading_like(para)
            || !heading_outline_levels.is_empty()
            || !heading_style_ids.is_empty()
            || is_short_heading_line(trimmed);

        if heading_candidate && level_ok && style_ok && heading_rx.is_match(trimmed) {
            if include_heading {
                matched.insert(idx);
            }
            active_level = Some(para.outline_level.unwrap_or(1));
        }
    }
    matched
}

fn is_heading_like(para: &ParagraphComplianceInput) -> bool {
    para.outline_level.is_some()
        || para
            .style_id
            .as_deref()
            .is_some_and(|s| s.to_ascii_lowercase().starts_with("heading"))
        || para
            .style_name
            .as_deref()
            .is_some_and(|s| s.to_ascii_lowercase().starts_with("heading"))
}

fn is_short_heading_line(trimmed: &str) -> bool {
    !trimmed.is_empty() && trimmed.chars().count() <= 120
}

fn resolve_paragraph_predicate(
    paragraphs: &[ParagraphComplianceInput],
    texts: &[String],
    word_counts: &[u32],
    selector: &ZoneSelector,
    compiled: Option<&CompiledZoneRegexes>,
) -> BTreeSet<usize> {
    let mut matched = BTreeSet::new();
    let ZoneSelector::ParagraphPredicate {
        stories,
        style_ids,
        outline_levels,
        min_indent_left,
        max_indent_left,
        min_lines,
        max_lines,
        min_words,
        max_words,
        starts_with_quote,
        in_table,
        in_table_header_row,
        ..
    } = selector
    else {
        return matched;
    };

    let min_indent_pt = min_indent_left
        .as_ref()
        .and_then(|s| parse_length_to_twips(s).ok())
        .map(|tw| tw as f32 / 20.0);
    let max_indent_pt = max_indent_left
        .as_ref()
        .and_then(|s| parse_length_to_twips(s).ok())
        .map(|tw| tw as f32 / 20.0);
    let text_rx = compiled.and_then(|c| c.text_regex.as_ref());

    for (idx, para) in paragraphs.iter().enumerate() {
        let text = texts.get(idx).map_or("", String::as_str);
        let words = word_counts.get(idx).copied().unwrap_or(0);
        if (!stories.is_empty() && !stories.contains(&para.story))
            || (!style_ids.is_empty() && !matches_style_id(para, style_ids))
            || (!outline_levels.is_empty()
                && !para
                    .outline_level
                    .is_some_and(|lvl| outline_levels.contains(&lvl)))
            || min_indent_pt.is_some_and(|min| para.indent_left_pt + 0.5 < min)
            || max_indent_pt.is_some_and(|max| para.indent_left_pt - 0.5 > max)
            || min_lines.is_some_and(|min| para.laid_out_lines < min)
            || max_lines.is_some_and(|max| para.laid_out_lines > max)
            || min_words.is_some_and(|min| words < min)
            || max_words.is_some_and(|max| words > max)
            || starts_with_quote.is_some_and(|req| starts_with_quote_mark(text) != req)
            || in_table.is_some_and(|req| para.is_in_table != req)
            || in_table_header_row.is_some_and(|req| para.is_table_header_row != req)
            || text_rx.is_some_and(|rx| !rx.is_match(text))
        {
            continue;
        }
        matched.insert(idx);
    }
    matched
}
