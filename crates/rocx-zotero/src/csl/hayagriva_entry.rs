//! Direct conversion from Zotero CSL-JSON objects to `hayagriva::Entry`.

use std::str::FromStr;

use hayagriva::Entry;
use hayagriva::types::{
    Date, EntryType, FormatString, MaybeTyped, Numeric, PageRanges, Person, Publisher,
};
use serde_json::{Map, Value};

fn str_val(obj: &Map<String, Value>, key: &str) -> String {
    obj.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn csl_type_to_entry_type(csl_type: &str) -> (EntryType, Option<EntryType>) {
    match csl_type {
        "article-journal" => (EntryType::Article, Some(EntryType::Periodical)),
        "article-magazine" => (EntryType::Article, Some(EntryType::Periodical)),
        "article-newspaper" => (EntryType::Article, Some(EntryType::Newspaper)),
        "chapter" => (EntryType::Chapter, Some(EntryType::Book)),
        "paper-conference" => (EntryType::Article, Some(EntryType::Proceedings)),
        "book" | "monograph" => (EntryType::Book, None),
        "thesis" => (EntryType::Thesis, None),
        "report" => (EntryType::Report, None),
        "webpage" | "post-weblog" | "post" => (EntryType::Web, None),
        "patent" => (EntryType::Patent, None),
        "legal_case" | "legislation" => (EntryType::Case, None),
        "motion_picture" => (EntryType::Video, None),
        "software" | "dataset" => (EntryType::Repository, None),
        _ => (EntryType::Misc, None),
    }
}

fn parse_csl_persons(obj: &Map<String, Value>, key: &str) -> Vec<Person> {
    obj.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let po = p.as_object()?;

                    if let Some(lit) = po.get("literal").and_then(Value::as_str)
                        && !lit.trim().is_empty()
                    {
                        return Some(Person {
                            name: lit.trim().to_owned(),
                            given_name: None,
                            prefix: None,
                            suffix: None,
                            comma_suffix: false,
                            alias: None,
                        });
                    }

                    let family = str_val(po, "family");
                    let given = str_val(po, "given");

                    if family.is_empty() && given.is_empty() {
                        return None;
                    }

                    Some(Person {
                        name: if family.is_empty() {
                            given.clone()
                        } else {
                            family
                        },
                        given_name: (!given.is_empty()).then_some(given),
                        prefix: None,
                        suffix: None,
                        comma_suffix: false,
                        alias: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_csl_date(obj: &Map<String, Value>) -> Option<Date> {
    let issued = obj.get("issued")?.as_object()?;

    if let Some(parts) = issued
        .get("date-parts")
        .and_then(Value::as_array)
        .and_then(|outer| outer.first())
        .and_then(Value::as_array)
    {
        let num = |idx: usize| -> Option<i32> {
            parts.get(idx).and_then(|v| {
                v.as_i64()
                    .and_then(|n| i32::try_from(n).ok())
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i32>().ok()))
            })
        };

        if let Some(year) = num(0) {
            let month = num(1).and_then(|m| (1..=12).contains(&m).then_some((m - 1) as u8));
            let day = num(2).and_then(|d| (1..=31).contains(&d).then_some((d - 1) as u8));

            return Some(Date {
                year,
                month,
                day,
                approximate: false,
                season: None,
            });
        }
    }

    let raw = issued
        .get("literal")
        .or_else(|| issued.get("raw"))
        .and_then(Value::as_str)?;

    Date::from_str(raw.trim()).ok()
}

fn fmt_str(s: &str) -> FormatString {
    FormatString::with_value(s)
}

fn apply_numeric_fields(entry: &mut Entry, obj: &Map<String, Value>) {
    let vol = str_val(obj, "volume");

    if !vol.is_empty() {
        entry.set_volume(
            Numeric::from_str(&vol).map_or_else(|_| MaybeTyped::String(vol), MaybeTyped::Typed),
        );
    }

    let issue = str_val(obj, "issue");

    if !issue.is_empty() {
        entry.set_issue(
            Numeric::from_str(&issue).map_or_else(|_| MaybeTyped::String(issue), MaybeTyped::Typed),
        );
    }

    let edition = str_val(obj, "edition");

    if !edition.is_empty() {
        entry.set_edition(
            Numeric::from_str(&edition)
                .map_or_else(|_| MaybeTyped::String(edition), MaybeTyped::Typed),
        );
    }

    let page = str_val(obj, "page");

    if !page.is_empty() {
        entry.set_page_range(
            PageRanges::from_str(&page)
                .map_or_else(|_| MaybeTyped::String(page), MaybeTyped::Typed),
        );
    }
}

/// Converts a Zotero CSL-JSON item object into a `hayagriva::Entry`.
#[must_use]
pub(super) fn csl_json_to_hayagriva_entry(csl: &Value, fallback_key: &str) -> Option<Entry> {
    let obj = csl.as_object()?;
    let key = obj
        .get("id")
        .and_then(|v| {
            v.as_str()
                .map(ToOwned::to_owned)
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_key.to_owned());
    let (entry_type, parent_type) = csl_type_to_entry_type(&str_val(obj, "type"));
    let mut entry = Entry::new(&key, entry_type);

    let title = str_val(obj, "title");

    if !title.is_empty() {
        entry.set_title(fmt_str(&title));
    }

    let authors = parse_csl_persons(obj, "author");

    if !authors.is_empty() {
        entry.set_authors(authors);
    }

    let editors = parse_csl_persons(obj, "editor");

    if !editors.is_empty() {
        entry.set_editors(editors);
    }

    if let Some(date) = parse_csl_date(obj) {
        entry.set_date(date);
    }

    let publisher = str_val(obj, "publisher");
    let place = str_val(obj, "publisher-place");

    if !publisher.is_empty() {
        entry.set_publisher(Publisher::new(
            (!publisher.is_empty()).then(|| fmt_str(&publisher)),
            (!place.is_empty()).then(|| fmt_str(&place)),
        ));
    } else if !place.is_empty() {
        entry.set_location(fmt_str(&place));
    }

    let doi = str_val(obj, "DOI");

    if !doi.is_empty() {
        entry.set_doi(doi);
    }

    let url = str_val(obj, "URL");

    if !url.is_empty()
        && let Ok(qurl) = hayagriva::types::QualifiedUrl::from_str(&url)
    {
        entry.set_url(qurl);
    }

    apply_numeric_fields(&mut entry, obj);

    let container = str_val(obj, "container-title");

    if !container.is_empty()
        && let Some(pt) = parent_type
    {
        let mut parent = Entry::new(&format!("{key}_parent"), pt);
        parent.set_title(fmt_str(&container));
        entry.set_parents(vec![parent]);
    }

    Some(entry)
}
