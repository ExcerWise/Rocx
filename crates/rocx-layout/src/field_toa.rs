//! Table of Authorities (`TA` / `TOA`) field switches, entry collection,
//! category grouping, and passim page-reference formatting.

use std::collections::{BTreeMap, BTreeSet};

use rocx_contracts::NodeId;

/// Parsed `TOA` field switches (`\c`, `\h`, `\p`, `\f`, `\e`, `\l`, `\g`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToaSpec {
    /// Category number (`1..=16` via `\c`), or `None` to include all categories.
    pub category: Option<u8>,
    /// Include category heading (`\h`).
    pub include_heading: bool,
    /// Use `"passim"` when an authority appears on 5 or more distinct pages (`\p`).
    pub use_passim: bool,
    /// Omit `\b`/`\i` formatting from entries (`\f`).
    pub omit_formatting: bool,
    /// Entry-to-page separator (`\e`, default `"\t"`).
    pub separator: String,
    /// Page-number list separator (`\l`, default `", "`).
    pub page_separator: String,
    /// Page range separator (`\g`, default `"-"`).
    pub range_separator: String,
}

impl Default for ToaSpec {
    fn default() -> Self {
        Self {
            category: None,
            include_heading: false,
            use_passim: false,
            omit_formatting: false,
            separator: "\t".to_owned(),
            page_separator: ", ".to_owned(),
            range_separator: "-".to_owned(),
        }
    }
}

/// Span of paragraphs in story blocks owned by a single `TOA` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToaRegion {
    pub start_para_idx: usize,
    pub end_para_idx: usize,
    pub spec: ToaSpec,
}

/// Collected `TA` field payload propagated from inline field evaluation to settlement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedTaField {
    pub long_citation: String,
    pub short_citation: Option<String>,
    pub category: u8,
    pub bold_page: bool,
    pub italic_page: bool,
    pub range_bookmark: Option<String>,
}

/// Settled `TA` authority entry with resolved page index and formatted page number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedTaEntry {
    pub long_citation: String,
    pub short_citation: Option<String>,
    pub category: u8,
    pub bold_page: bool,
    pub italic_page: bool,
    pub range_bookmark: Option<String>,
    pub page_index: usize,
    pub page_number: String,
    pub paragraph_id: NodeId,
}

/// One compiled authority row in a [`CompiledToaGroup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledToaEntry {
    pub long_citation: String,
    pub pages_text: String,
    pub bold_page: bool,
    pub italic_page: bool,
}

/// One category group inside a compiled Table of Authorities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledToaGroup {
    pub category: u8,
    pub heading: String,
    pub entries: Vec<CompiledToaEntry>,
}

/// Standard Word Table of Authorities category heading for `1..=16`.
#[must_use]
pub fn toa_category_heading(category: u8) -> &'static str {
    match category {
        1 => "Cases",
        2 => "Statutes",
        3 => "Other Authorities",
        4 => "Rules",
        5 => "Treatises",
        6 => "Regulations",
        7 => "Constitutional Provisions",
        8 => "Category 8",
        9 => "Category 9",
        10 => "Category 10",
        11 => "Category 11",
        12 => "Category 12",
        13 => "Category 13",
        14 => "Category 14",
        15 => "Category 15",
        16 => "Category 16",
        _ => "Authorities",
    }
}

pub(crate) fn parse_toa_switches(args: &[String]) -> ToaSpec {
    let mut spec = ToaSpec::default();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].to_ascii_lowercase().as_str() {
            "\\c" => {
                if let Some(val) = args.get(i + 1)
                    && let Ok(cat) = val.trim().parse::<u8>()
                {
                    spec.category = Some(cat.clamp(1, 16));
                }
                i += 2;
            }
            "\\h" => {
                spec.include_heading = true;
                i += 1;
            }
            "\\p" => {
                spec.use_passim = true;
                i += 1;
            }
            "\\f" => {
                spec.omit_formatting = true;
                i += 1;
            }
            "\\e" => {
                if let Some(v) = args.get(i + 1) {
                    spec.separator = v.clone();
                }
                i += 2;
            }
            "\\l" => {
                if let Some(v) = args.get(i + 1) {
                    spec.page_separator = v.clone();
                }
                i += 2;
            }
            "\\g" => {
                if let Some(v) = args.get(i + 1) {
                    spec.range_separator = v.clone();
                }
                i += 2;
            }
            "\\d" | "\\s" => i += 2,
            _ => i += 1,
        }
    }
    spec
}

#[derive(Default)]
struct RawToaAcc {
    long_citation: String,
    bold_page: bool,
    italic_page: bool,
    numeric_pages: BTreeSet<u32>,
    other_pages: Vec<(usize, String)>,
    distinct_page_indices: BTreeSet<usize>,
}

/// Groups settled `TA` entries by category, deduplicates short/long citations,
/// sorts alphabetically, and applies `\p` passim when >= 5 distinct pages appear.
#[must_use]
pub fn build_toa_entries(entries: &[CollectedTaEntry], spec: &ToaSpec) -> Vec<CompiledToaGroup> {
    let mut by_cat: BTreeMap<u8, BTreeMap<String, RawToaAcc>> = BTreeMap::new();
    let mut short_to_key: BTreeMap<(u8, String), String> = BTreeMap::new();

    for entry in entries {
        if let Some(want_cat) = spec.category
            && entry.category != want_cat
        {
            continue;
        }
        let long_trimmed = entry.long_citation.trim();
        let short_trimmed = entry
            .short_citation
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let key_source = if !long_trimmed.is_empty() {
            long_trimmed
        } else if let Some(s) = short_trimmed {
            s
        } else {
            continue;
        };
        let canonical = short_trimmed
            .and_then(|s| short_to_key.get(&(entry.category, s.to_ascii_lowercase())).cloned())
            .unwrap_or_else(|| key_source.to_ascii_lowercase());
        if let Some(s) = short_trimmed {
            short_to_key
                .entry((entry.category, s.to_ascii_lowercase()))
                .or_insert_with(|| canonical.clone());
        }

        let acc = by_cat
            .entry(entry.category)
            .or_default()
            .entry(canonical)
            .or_insert_with(|| RawToaAcc {
                long_citation: key_source.to_owned(),
                ..RawToaAcc::default()
            });
        if acc.long_citation.is_empty() && !long_trimmed.is_empty() {
            acc.long_citation = long_trimmed.to_owned();
        }
        if !spec.omit_formatting {
            acc.bold_page |= entry.bold_page;
            acc.italic_page |= entry.italic_page;
        }
        acc.distinct_page_indices.insert(entry.page_index);
        let pg = entry.page_number.trim();
        if let Ok(n) = pg.parse::<u32>() {
            acc.numeric_pages.insert(n);
        } else if !pg.is_empty()
            && !acc
                .other_pages
                .iter()
                .any(|(pi, p)| *pi == entry.page_index && p == pg)
        {
            acc.other_pages.push((entry.page_index, pg.to_owned()));
        }
    }

    by_cat
        .into_iter()
        .map(|(category, map)| {
            let mut compiled: Vec<CompiledToaEntry> = map
                .into_values()
                .map(|acc| compile_toa_acc(acc, spec))
                .collect();
            compiled.sort_by(|a, b| {
                a.long_citation
                    .to_ascii_lowercase()
                    .cmp(&b.long_citation.to_ascii_lowercase())
                    .then_with(|| a.long_citation.cmp(&b.long_citation))
            });
            CompiledToaGroup {
                category,
                heading: toa_category_heading(category).to_owned(),
                entries: compiled,
            }
        })
        .collect()
}

fn compile_toa_acc(mut acc: RawToaAcc, spec: &ToaSpec) -> CompiledToaEntry {
    let pages_text = if spec.use_passim && acc.distinct_page_indices.len() >= 5 {
        "passim".to_owned()
    } else {
        acc.other_pages.sort_by_key(|(pi, _)| *pi);
        let mut parts: Vec<String> = acc.other_pages.into_iter().map(|(_, s)| s).collect();
        let nums: Vec<u32> = acc.numeric_pages.into_iter().collect();
        let mut i = 0usize;
        while i < nums.len() {
            let start = nums[i];
            let mut end_idx = i;
            while end_idx + 1 < nums.len() && nums[end_idx + 1] == nums[end_idx] + 1 {
                end_idx += 1;
            }
            let end = nums[end_idx];
            if end.saturating_sub(start) >= 2 {
                parts.push(format!("{start}{}{end}", spec.range_separator));
            } else {
                for &n in &nums[i..=end_idx] {
                    parts.push(n.to_string());
                }
            }
            i = end_idx + 1;
        }
        parts.join(&spec.page_separator)
    };
    CompiledToaEntry {
        long_citation: acc.long_citation,
        pages_text,
        bold_page: acc.bold_page,
        italic_page: acc.italic_page,
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::NodeId;

    use super::{CollectedTaEntry, build_toa_entries, parse_toa_switches, toa_category_heading};

    #[test]
    fn toa_switches_grouping_passim_and_range_collapse() {
        let spec = parse_toa_switches(&[
            "\\c".to_owned(),
            "1".to_owned(),
            "\\h".to_owned(),
            "\\p".to_owned(),
            "\\g".to_owned(),
            "--".to_owned(),
        ]);
        assert_eq!(spec.category, Some(1));
        assert!(spec.include_heading);
        assert!(spec.use_passim);
        assert_eq!(spec.range_separator, "--");
        assert_eq!(toa_category_heading(1), "Cases");
        assert_eq!(toa_category_heading(99), "Authorities");

        let mut entries = Vec::new();
        for p in 1usize..=5 {
            entries.push(CollectedTaEntry {
                long_citation: "Marbury v. Madison, 5 U.S. 137".to_owned(),
                short_citation: Some("Marbury".to_owned()),
                category: 1,
                bold_page: true,
                italic_page: false,
                range_bookmark: None,
                page_index: p - 1,
                page_number: p.to_string(),
                paragraph_id: NodeId(p as u64),
            });
        }
        for p in [1usize, 2, 3, 7] {
            entries.push(CollectedTaEntry {
                long_citation: "Brown v. Board, 347 U.S. 483".to_owned(),
                short_citation: Some("Brown".to_owned()),
                category: 1,
                bold_page: false,
                italic_page: true,
                range_bookmark: None,
                page_index: p - 1,
                page_number: p.to_string(),
                paragraph_id: NodeId(100 + p as u64),
            });
        }
        entries.push(CollectedTaEntry {
            long_citation: "42 U.S.C. 1983".to_owned(),
            short_citation: None,
            category: 2,
            bold_page: false,
            italic_page: false,
            range_bookmark: None,
            page_index: 0,
            page_number: "1".to_owned(),
            paragraph_id: NodeId(200),
        });

        let groups = build_toa_entries(&entries, &spec);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].heading, "Cases");
        assert_eq!(groups[0].entries.len(), 2);
        assert_eq!(groups[0].entries[0].long_citation, "Brown v. Board, 347 U.S. 483");
        assert_eq!(groups[0].entries[0].pages_text, "1--3, 7");
        assert!(groups[0].entries[0].italic_page);
        assert_eq!(groups[0].entries[1].pages_text, "passim");

        let mut no_fmt_spec = spec;
        no_fmt_spec.omit_formatting = true;
        no_fmt_spec.use_passim = false;
        let groups2 = build_toa_entries(&entries, &no_fmt_spec);
        assert!(!groups2[0].entries[0].italic_page);
        assert_eq!(groups2[0].entries[1].pages_text, "1--5");
    }
}
