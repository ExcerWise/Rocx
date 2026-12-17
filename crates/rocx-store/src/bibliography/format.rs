use super::{
    BTreeMap, BTreeSet, BibAuthor, BibSource, BibSourceType, CitationStyle, Ordering,
    author_inline_name, format_inline_authors, format_page_ref, wrap_parens,
};

pub(super) fn format_inline_ieee(ieee_index: Option<usize>, pages: Option<&str>) -> String {
    let num = ieee_index.unwrap_or(1).max(1);
    match pages {
        Some(p) => format!("[{num}, {}]", format_page_ref(p, true)),
        None => format!("[{num}]"),
    }
}

pub(super) fn format_inline_author_date(
    source: &BibSource,
    style: CitationStyle,
    pages: Option<&str>,
    suppress_author: bool,
    suppress_year: bool,
    suppress_title: bool,
) -> String {
    let amp_for_two = style == CitationStyle::Apa;
    let uppercase = style == CitationStyle::Iso690;
    let author_str = if suppress_author {
        String::new()
    } else {
        format_inline_authors(&source.authors, amp_for_two, uppercase)
    };
    let title_str = source.title.trim();
    let show_title = !suppress_title
        && !title_str.is_empty()
        && ((author_str.is_empty() && !suppress_author)
            || (suppress_author && (suppress_year || style == CitationStyle::Mla)));

    let lead = if !author_str.is_empty() {
        author_str
    } else if show_title {
        title_str.to_owned()
    } else {
        String::new()
    };

    if style == CitationStyle::Mla {
        let mut inner = lead;
        if inner.is_empty() && !suppress_year && !source.year.trim().is_empty() {
            inner = source.year.trim().to_owned();
        }
        if let Some(p) = pages {
            if inner.is_empty() {
                inner = format_page_ref(p, false);
            } else {
                inner.push(' ');
                inner.push_str(&format_page_ref(p, false));
            }
        }
        return if inner.is_empty() {
            String::new()
        } else {
            format!("({inner})")
        };
    }

    let year_val = if suppress_year {
        String::new()
    } else if !source.year.trim().is_empty() {
        source.year.trim().to_owned()
    } else if matches!(style, CitationStyle::Apa | CitationStyle::Harvard) && !lead.is_empty() {
        "n.d.".to_owned()
    } else {
        String::new()
    };

    if matches!(style, CitationStyle::Chicago | CitationStyle::Iso690) {
        let mut head = String::new();
        if !lead.is_empty() {
            head.push_str(&lead);
        }
        if !year_val.is_empty() {
            if !head.is_empty() {
                head.push(' ');
            }
            head.push_str(&year_val);
        }
        let mut parts = Vec::with_capacity(2);
        if !head.is_empty() {
            parts.push(head);
        }
        if let Some(p) = pages {
            parts.push(format_page_ref(p, style == CitationStyle::Iso690));
        }
        return wrap_parens(&parts);
    }

    let mut parts = Vec::with_capacity(3);
    if !lead.is_empty() {
        parts.push(lead);
    }
    if !year_val.is_empty() {
        parts.push(year_val);
    }
    if let Some(p) = pages {
        parts.push(format_page_ref(p, true));
    }
    wrap_parens(&parts)
}

/// Formats an inline citation display string for `source` under `style`.
#[must_use]
pub fn format_inline_citation(
    source: &BibSource,
    style: CitationStyle,
    ieee_index: Option<usize>,
    pages: Option<&str>,
    suppress_author: bool,
    suppress_year: bool,
    suppress_title: bool,
) -> String {
    let clean_pages = pages.map(str::trim).filter(|p| !p.is_empty());
    if style == CitationStyle::Ieee {
        return format_inline_ieee(ieee_index, clean_pages);
    }
    format_inline_author_date(
        source,
        style,
        clean_pages,
        suppress_author,
        suppress_year,
        suppress_title,
    )
}

pub(super) fn initials_from(first: &str, middle: &str) -> String {
    let mut parts = Vec::new();
    for word in first
        .split_whitespace()
        .chain(middle.split_whitespace())
        .filter(|w| !w.is_empty())
    {
        if let Some(ch) = word.chars().next() {
            parts.push(format!("{}.", ch.to_uppercase()));
        }
    }
    parts.join(" ")
}

pub(super) fn full_given_names(first: &str, middle: &str) -> String {
    [first.trim(), middle.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn format_single_bib_author(
    author: &BibAuthor,
    style: CitationStyle,
    is_first: bool,
) -> String {
    if let Some(corp) = author.corporate.as_deref().map(str::trim)
        && !corp.is_empty()
    {
        return corp.to_owned();
    }
    let last = author.last.trim();
    let given = full_given_names(&author.first, &author.middle);
    let inits = initials_from(&author.first, &author.middle);
    match style {
        CitationStyle::Apa | CitationStyle::Harvard => match (last.is_empty(), inits.is_empty()) {
            (false, false) => format!("{last}, {inits}"),
            (false, true) => last.to_owned(),
            (true, false) => inits,
            (true, true) => String::new(),
        },
        CitationStyle::Ieee => match (inits.is_empty(), last.is_empty()) {
            (false, false) => format!("{inits} {last}"),
            (false, true) => inits,
            (true, false) => last.to_owned(),
            (true, true) => String::new(),
        },
        CitationStyle::Iso690 => {
            let up_last = last.to_uppercase();
            match (up_last.is_empty(), given.is_empty()) {
                (false, false) => format!("{up_last}, {given}"),
                (false, true) => up_last,
                (true, false) => given,
                (true, true) => String::new(),
            }
        }
        CitationStyle::Mla | CitationStyle::Chicago => {
            if is_first {
                match (last.is_empty(), given.is_empty()) {
                    (false, false) => format!("{last}, {given}"),
                    (false, true) => last.to_owned(),
                    (true, false) => given,
                    (true, true) => String::new(),
                }
            } else {
                match (given.is_empty(), last.is_empty()) {
                    (false, false) => format!("{given} {last}"),
                    (false, true) => given,
                    (true, false) => last.to_owned(),
                    (true, true) => String::new(),
                }
            }
        }
    }
}

pub(super) fn format_bib_author_list(authors: &[BibAuthor], style: CitationStyle) -> String {
    let formatted: Vec<String> = authors
        .iter()
        .enumerate()
        .map(|(i, a)| format_single_bib_author(a, style, i == 0))
        .filter(|s| !s.is_empty())
        .collect();
    let n = formatted.len();
    if n == 0 {
        return String::new();
    }
    if n == 1 {
        return formatted[0].clone();
    }
    if style == CitationStyle::Mla && n >= 3 {
        return format!("{}, et al.", formatted[0]);
    }
    if style == CitationStyle::Iso690 {
        return formatted.join("; ");
    }
    let last_sep = match style {
        CitationStyle::Apa => ", & ",
        _ => ", and ",
    };
    if n == 2 && style != CitationStyle::Apa {
        return format!("{} and {}", formatted[0], formatted[1]);
    }
    let head = formatted[..n - 1].join(", ");
    format!("{head}{last_sep}{}", formatted[n - 1])
}

pub(super) fn format_doi_or_url(source: &BibSource) -> Option<String> {
    let doi = source.doi.trim();
    if !doi.is_empty() {
        return Some(if doi.starts_with("http") {
            doi.to_owned()
        } else {
            format!("https://doi.org/{doi}")
        });
    }
    let url = source.url.trim();
    (!url.is_empty()).then(|| url.to_owned())
}

pub(super) fn ensure_trailing_dot(s: &mut String) {
    if !s.is_empty() && !s.ends_with(['.', '!', '?', '"']) {
        s.push('.');
    }
}

pub(super) fn format_venue_apa(source: &BibSource) -> Option<String> {
    let journal = source.journal_name.trim();
    if !journal.is_empty() {
        let mut s = journal.to_owned();
        let vol = source.volume.trim();
        let iss = source.issue.trim();
        if !vol.is_empty() {
            s.push_str(", ");
            s.push_str(vol);
            if !iss.is_empty() {
                s.push('(');
                s.push_str(iss);
                s.push(')');
            }
        }
        let pages = source.pages.trim();
        if !pages.is_empty() {
            s.push_str(", ");
            s.push_str(pages);
        }
        s.push('.');
        return Some(s);
    }
    let pub_name = source.publisher.trim();
    (!pub_name.is_empty()).then(|| format!("{pub_name}."))
}

pub(super) fn format_entry_apa_or_harvard(source: &BibSource, style: CitationStyle) -> String {
    let authors = format_bib_author_list(&source.authors, style);
    let year = if source.year.trim().is_empty() {
        "n.d."
    } else {
        source.year.trim()
    };
    let title = source.title.trim();
    let mut out = String::new();
    if !authors.is_empty() {
        out.push_str(&authors);
        out.push_str(&format!(" ({year})"));
        if style == CitationStyle::Apa {
            out.push('.');
        }
    } else if !title.is_empty() {
        out.push_str(title);
        out.push_str(&format!(" ({year})"));
        if style == CitationStyle::Apa {
            out.push('.');
        }
    } else {
        out.push_str(&format!("({year})"));
        if style == CitationStyle::Apa {
            out.push('.');
        }
    }
    if !authors.is_empty() && !title.is_empty() {
        out.push(' ');
        out.push_str(title);
        if let Some(desc) = source.source_type.medium_descriptor() {
            out.push_str(&format!(" [{desc}]"));
        }
        ensure_trailing_dot(&mut out);
    } else if authors.is_empty()
        && !title.is_empty()
        && let Some(desc) = source.source_type.medium_descriptor()
    {
        out.push_str(&format!(" [{desc}]."));
    }
    if style == CitationStyle::Harvard
        && !source.city.trim().is_empty()
        && source.journal_name.trim().is_empty()
    {
        let city = source.city.trim();
        let pub_name = source.publisher.trim();
        if !pub_name.is_empty() {
            out.push_str(&format!(" {city}: {pub_name}."));
        } else {
            out.push_str(&format!(" {city}."));
        }
    } else if let Some(venue) = format_venue_apa(source) {
        out.push(' ');
        out.push_str(&venue);
    }
    if style == CitationStyle::Harvard {
        let url = source.url.trim();
        if !url.is_empty() {
            out.push_str(&format!(" Available at: {url}"));
            if !source.access_date.trim().is_empty() {
                out.push_str(&format!(" (Accessed: {})", source.access_date.trim()));
            }
            out.push('.');
        }
    } else if let Some(link) = format_doi_or_url(source) {
        out.push(' ');
        out.push_str(&link);
    }
    out
}

pub(super) fn format_entry_mla(source: &BibSource) -> String {
    let mut parts = Vec::new();
    let authors = format_bib_author_list(&source.authors, CitationStyle::Mla);
    if !authors.is_empty() {
        let mut a = authors;
        ensure_trailing_dot(&mut a);
        parts.push(a);
    }
    let title = source.title.trim();
    if !title.is_empty() {
        let is_article = source.source_type.is_quoted_title_work()
            || source.source_type == BibSourceType::InternetSite;
        if is_article {
            parts.push(format!("\"{title}.\""));
        } else {
            parts.push(format!("{title}."));
        }
    }
    if let Some(desc) = source.source_type.medium_descriptor() {
        parts.push(format!("{desc}."));
    }
    let mut pub_bits = Vec::new();
    if !source.journal_name.trim().is_empty() {
        pub_bits.push(source.journal_name.trim().to_owned());
    }
    if !source.volume.trim().is_empty() {
        pub_bits.push(format!("vol. {}", source.volume.trim()));
    }
    if !source.issue.trim().is_empty() {
        pub_bits.push(format!("no. {}", source.issue.trim()));
    }
    if !source.publisher.trim().is_empty() {
        pub_bits.push(source.publisher.trim().to_owned());
    }
    if !source.year.trim().is_empty() {
        pub_bits.push(source.year.trim().to_owned());
    }
    if !source.pages.trim().is_empty() {
        pub_bits.push(format!("pp. {}", source.pages.trim()));
    }
    if !pub_bits.is_empty() {
        parts.push(format!("{}.", pub_bits.join(", ")));
    }
    if let Some(link) = format_doi_or_url(source) {
        parts.push(format!("{link}."));
    }
    parts.join(" ")
}

pub(super) fn format_entry_chicago(source: &BibSource) -> String {
    let mut parts = Vec::new();
    let authors = format_bib_author_list(&source.authors, CitationStyle::Chicago);
    if !authors.is_empty() {
        let mut a = authors;
        ensure_trailing_dot(&mut a);
        parts.push(a);
    }
    if !source.year.trim().is_empty() {
        parts.push(format!("{}.", source.year.trim()));
    }
    let title = source.title.trim();
    if !title.is_empty() {
        if source.source_type.is_quoted_title_work() {
            parts.push(format!("\"{title}.\""));
        } else {
            parts.push(format!("{title}."));
        }
    }
    if let Some(desc) = source.source_type.medium_descriptor() {
        parts.push(format!("{desc}."));
    }
    if !source.journal_name.trim().is_empty() {
        let mut j = source.journal_name.trim().to_owned();
        if !source.volume.trim().is_empty() {
            j.push(' ');
            j.push_str(source.volume.trim());
        }
        if !source.issue.trim().is_empty() {
            j.push_str(", no. ");
            j.push_str(source.issue.trim());
        }
        if !source.pages.trim().is_empty() {
            j.push_str(": ");
            j.push_str(source.pages.trim());
        }
        j.push('.');
        parts.push(j);
    } else if !source.publisher.trim().is_empty() {
        let pub_s = if !source.city.trim().is_empty() {
            format!("{}: {}.", source.city.trim(), source.publisher.trim())
        } else {
            format!("{}.", source.publisher.trim())
        };
        parts.push(pub_s);
    }
    if let Some(link) = format_doi_or_url(source) {
        parts.push(format!("{link}."));
    }
    parts.join(" ")
}

pub(super) fn format_entry_ieee(source: &BibSource, ieee_index: Option<usize>) -> String {
    let prefix = ieee_index.map_or_else(String::new, |n| format!("[{n}] "));
    let mut segments = Vec::new();
    let authors = format_bib_author_list(&source.authors, CitationStyle::Ieee);
    if !authors.is_empty() {
        segments.push(authors);
    }
    let title = source.title.trim();
    if !title.is_empty() {
        if source.source_type.is_quoted_title_work() {
            segments.push(format!("\"{title},\""));
        } else {
            segments.push(format!("{title}."));
        }
    }
    if let Some(desc) = source.source_type.medium_descriptor() {
        segments.push(desc.to_owned());
    }
    if !source.journal_name.trim().is_empty() {
        segments.push(source.journal_name.trim().to_owned());
    }
    if !source.volume.trim().is_empty() {
        segments.push(format!("vol. {}", source.volume.trim()));
    }
    if !source.issue.trim().is_empty() {
        segments.push(format!("no. {}", source.issue.trim()));
    }
    if !source.pages.trim().is_empty() {
        segments.push(format!("pp. {}", source.pages.trim()));
    }
    if source.journal_name.trim().is_empty() && !source.publisher.trim().is_empty() {
        let pub_s = if !source.city.trim().is_empty() {
            format!("{}: {}", source.city.trim(), source.publisher.trim())
        } else {
            source.publisher.trim().to_owned()
        };
        segments.push(pub_s);
    }
    if !source.year.trim().is_empty() {
        segments.push(source.year.trim().to_owned());
    }
    let mut body = segments.join(", ");
    ensure_trailing_dot(&mut body);
    if !source.url.trim().is_empty() {
        body.push_str(&format!(" [Online]. Available: {}", source.url.trim()));
    } else if !source.doi.trim().is_empty() {
        body.push_str(&format!(" doi: {}.", source.doi.trim()));
    }
    format!("{prefix}{body}")
}

pub(super) fn format_entry_iso690(source: &BibSource) -> String {
    let mut parts = Vec::new();
    let authors = format_bib_author_list(&source.authors, CitationStyle::Iso690);
    if !authors.is_empty() {
        parts.push(format!("{authors}."));
    }
    if !source.title.trim().is_empty() {
        if let Some(desc) = source.source_type.medium_descriptor() {
            parts.push(format!("{} [{desc}].", source.title.trim()));
        } else {
            parts.push(format!("{}.", source.title.trim()));
        }
    }
    if !source.journal_name.trim().is_empty() {
        parts.push(format!("{}.", source.journal_name.trim()));
    }
    if !source.city.trim().is_empty() && !source.publisher.trim().is_empty() {
        parts.push(format!(
            "{}: {}.",
            source.city.trim(),
            source.publisher.trim()
        ));
    } else if !source.publisher.trim().is_empty() {
        parts.push(format!("{}.", source.publisher.trim()));
    }
    if !source.year.trim().is_empty() {
        parts.push(format!("{}.", source.year.trim()));
    }
    if !source.pages.trim().is_empty() {
        parts.push(format!("pp. {}.", source.pages.trim()));
    }
    if !source.url.trim().is_empty() {
        parts.push(format!("Available from: {}.", source.url.trim()));
    }
    parts.join(" ")
}

/// Formats a reference-list entry for `source` under `style`.
#[must_use]
pub fn format_bibliography_entry(
    source: &BibSource,
    style: CitationStyle,
    ieee_index: Option<usize>,
) -> String {
    match style {
        CitationStyle::Apa | CitationStyle::Harvard => format_entry_apa_or_harvard(source, style),
        CitationStyle::Mla => format_entry_mla(source),
        CitationStyle::Chicago => format_entry_chicago(source),
        CitationStyle::Ieee => format_entry_ieee(source, ieee_index),
        CitationStyle::Iso690 => format_entry_iso690(source),
    }
}

pub(super) fn author_sort_key(source: &BibSource) -> String {
    if let Some(first) = source.authors.first() {
        let name = author_inline_name(first, false);
        if !name.is_empty() {
            return name.to_lowercase();
        }
    }
    let title = source.title.trim();
    if !title.is_empty() {
        return title.to_lowercase();
    }
    source.tag.to_ascii_lowercase()
}

pub(super) fn cmp_author_date(a: &BibSource, b: &BibSource) -> Ordering {
    author_sort_key(a)
        .cmp(&author_sort_key(b))
        .then_with(|| a.year.trim().cmp(b.year.trim()))
        .then_with(|| {
            a.title
                .trim()
                .to_lowercase()
                .cmp(&b.title.trim().to_lowercase())
        })
        .then_with(|| a.tag.cmp(&b.tag))
}

/// Sorts `sources` deterministically for bibliography compilation and assigns IEEE 1-based numbers.
#[must_use]
pub fn sort_bibliography_sources<'a>(
    sources: &[&'a BibSource],
    style: CitationStyle,
    cited_order: &[String],
) -> Vec<(Option<usize>, &'a BibSource)> {
    if style == CitationStyle::Ieee {
        let known_tags: BTreeSet<&str> = sources.iter().map(|s| s.tag.as_str()).collect();
        let mut rank_map: BTreeMap<&str, usize> = BTreeMap::new();
        for tag in cited_order {
            if known_tags.contains(tag.as_str()) && !rank_map.contains_key(tag.as_str()) {
                let next = rank_map.len() + 1;
                rank_map.insert(tag.as_str(), next);
            }
        }
        let mut items: Vec<(Option<usize>, &'a BibSource)> = sources
            .iter()
            .copied()
            .map(|src| (rank_map.get(src.tag.as_str()).copied(), src))
            .collect();
        items.sort_by(|(ra, sa), (rb, sb)| match (ra, rb) {
            (Some(ia), Some(ib)) => ia.cmp(ib),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => cmp_author_date(sa, sb),
        });
        return items;
    }

    let mut items: Vec<&'a BibSource> = sources.to_vec();
    items.sort_by(|a, b| cmp_author_date(a, b));
    items.into_iter().map(|s| (None, s)).collect()
}
