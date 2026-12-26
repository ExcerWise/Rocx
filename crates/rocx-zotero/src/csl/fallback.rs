//! Zero-dependency built-in fallback formatter for the 6 core academic citation styles.

use std::collections::BTreeMap;

use rocx_contracts::{
    CitationStyle, ZoteroBibOptions, ZoteroCitationCluster, ZoteroCitationItem, ZoteroLocatorLabel,
    ZoteroStyledParagraph, ZoteroStyledRun, sanitize_hyperlink_url,
};
use serde_json::Value;

use crate::csl::formatter::CslDocumentFormatOutput;
use crate::csl::html_runs::runs_to_plain_text;
use crate::csl_json::extract_csl_year;

fn str_val(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn author_surnames(csl: &Value) -> Vec<String> {
    csl.get("author")
        .or_else(|| csl.get("editor"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    if let Some(lit) = p.get("literal").and_then(Value::as_str)
                        && !lit.trim().is_empty()
                    {
                        return Some(lit.trim().to_owned());
                    }

                    let fam = str_val(p, "family");

                    if !fam.is_empty() {
                        Some(fam)
                    } else {
                        let giv = str_val(p, "given");
                        (!giv.is_empty()).then_some(giv)
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn author_full_list(csl: &Value) -> String {
    let arr = csl
        .get("author")
        .or_else(|| csl.get("editor"))
        .and_then(Value::as_array);
    let Some(list) = arr else {
        return String::new();
    };
    let names: Vec<String> = list
        .iter()
        .filter_map(|p| {
            if let Some(lit) = p.get("literal").and_then(Value::as_str)
                && !lit.trim().is_empty()
            {
                return Some(lit.trim().to_owned());
            }

            let fam = str_val(p, "family");
            let giv = str_val(p, "given");

            if !fam.is_empty() && !giv.is_empty() {
                let init = giv
                    .chars()
                    .next()
                    .map(|c| format!("{c}."))
                    .unwrap_or_default();
                Some(format!("{fam}, {init}"))
            } else if !fam.is_empty() {
                Some(fam)
            } else {
                (!giv.is_empty()).then_some(giv)
            }
        })
        .collect();

    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        2 => format!("{}, & {}", names[0], names[1]),
        _ => {
            let head = names[..names.len() - 1].join(", ");
            format!("{head}, & {}", names[names.len() - 1])
        }
    }
}

fn format_locator(item: &ZoteroCitationItem) -> Option<String> {
    let loc = item.locator.as_deref()?.trim();

    if loc.is_empty() {
        return None;
    }

    let label = item.label.unwrap_or(ZoteroLocatorLabel::Page);
    let prefix = match label {
        ZoteroLocatorLabel::Page => {
            if loc.contains(['-', '\u{2013}', ',']) {
                "pp. "
            } else {
                "p. "
            }
        }
        ZoteroLocatorLabel::Chapter => "ch. ",
        ZoteroLocatorLabel::Section => "sec. ",
        ZoteroLocatorLabel::Paragraph => "para. ",
        ZoteroLocatorLabel::Volume => "vol. ",
        ZoteroLocatorLabel::Issue => "no. ",
        ZoteroLocatorLabel::Figure => "fig. ",
        other => return Some(format!("{} {loc}", other.as_csl_str())),
    };

    Some(format!("{prefix}{loc}"))
}

fn format_item_inline(
    item: &ZoteroCitationItem,
    style: CitationStyle,
    number_map: &mut BTreeMap<String, usize>,
) -> String {
    let key = item
        .uris
        .first()
        .cloned()
        .or_else(|| {
            item.item_data
                .get("id")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| str_val(&item.item_data, "title"));

    if style == CitationStyle::Ieee {
        let next_num = number_map.len() + 1;
        let num = *number_map.entry(key).or_insert(next_num);
        let mut s = num.to_string();

        if let Some(loc) = format_locator(item) {
            s.push_str(", ");
            s.push_str(&loc);
        }

        return s;
    }

    let authors = author_surnames(&item.item_data);
    let author_str = match authors.len() {
        0 => str_val(&item.item_data, "title"),
        1 => authors[0].clone(),
        2 => {
            let sep = if style == CitationStyle::Apa {
                " & "
            } else {
                " and "
            };
            format!("{}{sep}{}", authors[0], authors[1])
        }
        _ => format!("{} et al.", authors[0]),
    };
    let year = extract_csl_year(&item.item_data);
    let mut parts = Vec::new();

    if !item.suppress_author && !author_str.is_empty() {
        parts.push(if style == CitationStyle::Iso690 {
            author_str.to_uppercase()
        } else {
            author_str
        });
    }

    if style != CitationStyle::Mla && !year.is_empty() {
        parts.push(year);
    }

    if let Some(loc) = format_locator(item) {
        parts.push(loc);
    }

    let mut out = if style == CitationStyle::Apa {
        parts.join(", ")
    } else {
        parts.join(" ")
    };

    if let Some(ref pre) = item.prefix
        && !pre.is_empty()
    {
        out = format!("{pre}{out}");
    }

    if let Some(ref suf) = item.suffix
        && !suf.is_empty()
    {
        out.push_str(suf);
    }

    out
}

fn format_bib_entry_runs(csl: &Value, style: CitationStyle, index: usize) -> Vec<ZoteroStyledRun> {
    let mut runs = Vec::new();
    let authors = author_full_list(csl);
    let year = extract_csl_year(csl);
    let title = str_val(csl, "title");
    let container = str_val(csl, "container-title");
    let volume = str_val(csl, "volume");
    let issue = str_val(csl, "issue");
    let pages = str_val(csl, "page");
    let publisher = str_val(csl, "publisher");
    let doi = str_val(csl, "DOI");
    let url = str_val(csl, "URL");

    if style == CitationStyle::Ieee {
        runs.push(ZoteroStyledRun::plain(format!("[{index}] ")));
    }

    if !authors.is_empty() {
        runs.push(ZoteroStyledRun::plain(format!("{authors} ")));
    }

    if !year.is_empty() {
        runs.push(ZoteroStyledRun::plain(format!("({year}). ")));
    }

    let is_article = !container.is_empty();

    if !title.is_empty() {
        if is_article {
            runs.push(ZoteroStyledRun::plain(format!("{title}. ")));
        } else {
            runs.push(ZoteroStyledRun {
                text: title,
                italic: true,
                ..ZoteroStyledRun::default()
            });
            runs.push(ZoteroStyledRun::plain(". "));
        }
    }

    if is_article {
        runs.push(ZoteroStyledRun {
            text: container,
            italic: true,
            ..ZoteroStyledRun::default()
        });

        if !volume.is_empty() {
            runs.push(ZoteroStyledRun::plain(format!(", {volume}")));
        }

        if !issue.is_empty() {
            runs.push(ZoteroStyledRun::plain(format!("({issue})")));
        }

        if !pages.is_empty() {
            runs.push(ZoteroStyledRun::plain(format!(", {pages}")));
        }

        runs.push(ZoteroStyledRun::plain(". "));
    } else if !publisher.is_empty() {
        runs.push(ZoteroStyledRun::plain(format!("{publisher}. ")));
    }

    if !doi.is_empty() {
        let doi_url = format!("https://doi.org/{doi}");
        runs.push(ZoteroStyledRun {
            text: doi_url.clone(),
            hyperlink_url: sanitize_hyperlink_url(&doi_url),
            ..ZoteroStyledRun::default()
        });
    } else if let Some(safe) = sanitize_hyperlink_url(&url) {
        runs.push(ZoteroStyledRun {
            text: safe.clone(),
            hyperlink_url: Some(safe),
            ..ZoteroStyledRun::default()
        });
    }

    runs
}

/// Formats citations and bibliography using Rocx's zero-dependency 6-style fallback engine.
#[must_use]
pub(super) fn format_with_builtin_style(
    clusters: &[ZoteroCitationCluster],
    bib_opts: Option<&ZoteroBibOptions>,
    style: CitationStyle,
) -> CslDocumentFormatOutput {
    let mut number_map: BTreeMap<String, usize> = BTreeMap::new();
    let mut cited_order: Vec<(String, Value)> = Vec::new();
    let mut cluster_runs = Vec::with_capacity(clusters.len());
    let mut cluster_plain = Vec::with_capacity(clusters.len());
    let omitted: Vec<&str> = bib_opts
        .map(|o| {
            o.omitted
                .iter()
                .flat_map(|g| g.iter().map(String::as_str))
                .collect()
        })
        .unwrap_or_default();

    for cluster in clusters {
        let mut pieces = Vec::new();

        for item in &cluster.citation_items {
            let key = item
                .uris
                .first()
                .cloned()
                .or_else(|| {
                    item.item_data
                        .get("id")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                })
                .unwrap_or_else(|| str_val(&item.item_data, "title"));

            if !cited_order.iter().any(|(k, _)| k == &key) && !omitted.contains(&key.as_str()) {
                cited_order.push((key, item.item_data.clone()));
            }

            pieces.push(format_item_inline(item, style, &mut number_map));
        }

        let joined = if style == CitationStyle::Ieee {
            format!("[{}]", pieces.join(", "))
        } else {
            format!("({})", pieces.join("; "))
        };
        let runs = vec![ZoteroStyledRun::plain(joined)];
        let plain = runs_to_plain_text(&runs);
        cluster_runs.push(runs);
        cluster_plain.push(plain);
    }

    if style != CitationStyle::Ieee {
        cited_order.sort_by(|a, b| {
            let ka = author_full_list(&a.1).to_lowercase();
            let kb = author_full_list(&b.1).to_lowercase();
            ka.cmp(&kb)
        });
    }

    let bibliography: Vec<ZoteroStyledParagraph> = cited_order
        .iter()
        .enumerate()
        .map(|(idx, (_, csl))| ZoteroStyledParagraph {
            runs: format_bib_entry_runs(csl, style, idx + 1),
            style_id: Some("Bibliography".to_owned()),
            hanging_indent_twips: Some(720),
        })
        .collect();

    CslDocumentFormatOutput {
        cluster_runs,
        cluster_plain,
        bibliography,
        used_fallback: true,
    }
}
