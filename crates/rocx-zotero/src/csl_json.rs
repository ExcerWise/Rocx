//! Defensive parsing of Zotero Web/Local JSON payloads and conversion to OOXML `BibSource`.

use std::collections::BTreeMap;

use rocx_contracts::{ZoteroCollectionSummary, ZoteroGroupSummary, ZoteroItemSummary};
use rocx_store::{BibAuthor, BibSource, BibSourceType};
use serde_json::{Map, Value};

use crate::error::ZoteroError;

fn str_field(obj: &Map<String, Value>, key: &str) -> String {
    obj.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

/// Extracts a 4-digit year string from a CSL-JSON `issued` object or Zotero `date` string.
#[must_use]
pub fn extract_csl_year(csl: &Value) -> String {
    if let Some(parts) = csl
        .get("issued")
        .and_then(|i| i.get("date-parts"))
        .and_then(Value::as_array)
        .and_then(|outer| outer.first())
        .and_then(Value::as_array)
        .and_then(|inner| inner.first())
    {
        if let Some(n) = parts.as_i64() {
            return n.to_string();
        }
        if let Some(s) = parts.as_str() {
            return s.trim().to_owned();
        }
    }

    if let Some(literal) = csl
        .get("issued")
        .and_then(|i| i.get("literal").or_else(|| i.get("raw")))
        .and_then(Value::as_str)
    {
        return extract_year_from_raw_date(literal);
    }

    String::new()
}

fn extract_year_from_raw_date(raw: &str) -> String {
    let bytes = raw.as_bytes();

    for win in bytes.windows(4) {
        if win.iter().all(u8::is_ascii_digit)
            && let Ok(s) = std::str::from_utf8(win)
        {
            return s.to_owned();
        }
    }

    raw.trim().to_owned()
}

/// Formats a compact human-readable creator list from CSL-JSON `author` or `editor` entries.
#[must_use]
pub fn format_csl_creators_display(csl: &Value) -> String {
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
            let obj = p.as_object()?;

            if let Some(lit) = obj.get("literal").and_then(Value::as_str)
                && !lit.trim().is_empty()
            {
                return Some(lit.trim().to_owned());
            }

            let family = str_field(obj, "family");
            let given = str_field(obj, "given");

            if !family.is_empty() && !given.is_empty() {
                let init = given
                    .chars()
                    .next()
                    .map(|c| format!("{c}."))
                    .unwrap_or_default();
                return Some(format!("{family}, {init}"));
            }

            if !family.is_empty() {
                return Some(family);
            }

            (!given.is_empty()).then_some(given)
        })
        .collect();

    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        2 => format!("{} & {}", names[0], names[1]),
        _ => format!("{} et al.", names[0]),
    }
}

fn parse_summary_from_csl(
    key: String,
    uri: String,
    csl: Value,
    from_document_cache: bool,
) -> ZoteroItemSummary {
    let obj = csl.as_object();
    let item_type = obj.map_or_else(|| "misc".to_owned(), |m| str_field(m, "type"));
    let title = obj.map_or_else(String::new, |m| str_field(m, "title"));
    let container_title = obj.map_or_else(String::new, |m| {
        let ct = str_field(m, "container-title");

        if !ct.is_empty() {
            ct
        } else {
            str_field(m, "publisher")
        }
    });
    let doi = obj.map(|m| str_field(m, "DOI")).filter(|s| !s.is_empty());
    let creators_display = format_csl_creators_display(&csl);
    let year = extract_csl_year(&csl);

    ZoteroItemSummary {
        key,
        uri,
        item_type,
        title,
        creators_display,
        year,
        container_title,
        doi,
        csl_json: csl,
        from_document_cache,
    }
}

/// Parses a Zotero `/items` response (`format=json&include=data,csljson` or `format=csljson`).
pub fn parse_zotero_items_response(bytes: &[u8]) -> Result<Vec<ZoteroItemSummary>, ZoteroError> {
    let val: Value = serde_json::from_slice(bytes)
        .map_err(|err| ZoteroError::Parse(format!("invalid Zotero items JSON: {err}")))?;

    if let Some(items_arr) = val.get("items").and_then(Value::as_array) {
        return Ok(items_arr
            .iter()
            .filter_map(|csl| {
                let key = csl
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let uri = format!("http://zotero.org/users/0/items/{key}");

                (!key.is_empty()).then(|| parse_summary_from_csl(key, uri, csl.clone(), false))
            })
            .collect());
    }

    let arr = val
        .as_array()
        .ok_or_else(|| ZoteroError::Parse("expected JSON array for Zotero items".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());

    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let key = str_field(obj, "key");
        let uri = obj
            .get("links")
            .and_then(|l| l.get("self"))
            .and_then(|s| s.get("href"))
            .and_then(Value::as_str)
            .map(|s| s.replace("https://api.zotero.org/", "http://zotero.org/"))
            .unwrap_or_else(|| format!("http://zotero.org/users/0/items/{key}"));

        let csl = obj
            .get("csljson")
            .cloned()
            .or_else(|| obj.get("data").map(zotero_data_to_csl_json))
            .unwrap_or_else(|| entry.clone());

        let item_type = csl
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();

        if matches!(item_type.as_str(), "attachment" | "note" | "annotation") {
            continue;
        }

        out.push(parse_summary_from_csl(key, uri, csl, false));
    }

    Ok(out)
}

/// Parses a `format=csljson` batch response into a `key -> CSL-JSON` map.
pub fn parse_csljson_map(bytes: &[u8]) -> Result<BTreeMap<String, Value>, ZoteroError> {
    let val: Value = serde_json::from_slice(bytes)
        .map_err(|err| ZoteroError::Parse(format!("invalid CSL-JSON response: {err}")))?;
    let mut map = BTreeMap::new();

    let items = if let Some(arr) = val.get("items").and_then(Value::as_array) {
        arr.as_slice()
    } else if let Some(arr) = val.as_array() {
        arr.as_slice()
    } else {
        return Err(ZoteroError::Parse(
            "expected CSL-JSON items array".to_owned(),
        ));
    };

    for item in items {
        if let Some(id) = item.get("id").and_then(Value::as_str) {
            map.insert(id.to_owned(), item.clone());
        } else if let Some(n) = item.get("id").and_then(Value::as_i64) {
            map.insert(n.to_string(), item.clone());
        }
    }

    Ok(map)
}

/// Parses a Zotero `/collections` JSON array.
pub fn parse_zotero_collections(bytes: &[u8]) -> Result<Vec<ZoteroCollectionSummary>, ZoteroError> {
    let arr: Vec<Value> = serde_json::from_slice(bytes)
        .map_err(|err| ZoteroError::Parse(format!("invalid collections JSON: {err}")))?;

    Ok(arr
        .into_iter()
        .filter_map(|v| {
            let obj = v.as_object()?;
            let key = str_field(obj, "key");
            let data = obj.get("data").and_then(Value::as_object).unwrap_or(obj);
            let name = str_field(data, "name");

            if key.is_empty() || name.is_empty() {
                return None;
            }

            let parent_key = data
                .get("parentCollection")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let item_count = obj
                .get("meta")
                .and_then(|m| m.get("numItems"))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());

            Some(ZoteroCollectionSummary {
                key,
                name,
                parent_key,
                item_count,
            })
        })
        .collect())
}

/// Parses a Zotero `/groups` JSON array.
pub fn parse_zotero_groups(bytes: &[u8]) -> Result<Vec<ZoteroGroupSummary>, ZoteroError> {
    let arr: Vec<Value> = serde_json::from_slice(bytes)
        .map_err(|err| ZoteroError::Parse(format!("invalid groups JSON: {err}")))?;

    Ok(arr
        .into_iter()
        .filter_map(|v| {
            let obj = v.as_object()?;
            let id = obj
                .get("id")
                .and_then(|v| {
                    v.as_u64()
                        .map(|n| n.to_string())
                        .or_else(|| v.as_str().map(ToOwned::to_owned))
                })
                .unwrap_or_default();
            let data = obj.get("data").and_then(Value::as_object).unwrap_or(obj);
            let name = str_field(data, "name");
            let group_type = str_field(data, "type");

            if id.is_empty() || name.is_empty() {
                return None;
            }

            Some(ZoteroGroupSummary {
                id,
                name,
                group_type,
            })
        })
        .collect())
}

fn zotero_type_to_csl_type(raw: &str) -> &'static str {
    match raw {
        "journalArticle" => "article-journal",
        "magazineArticle" => "article-magazine",
        "newspaperArticle" => "article-newspaper",
        "book" => "book",
        "bookSection" => "chapter",
        "conferencePaper" => "paper-conference",
        "thesis" => "thesis",
        "report" => "report",
        "webpage" | "blogPost" | "forumPost" => "webpage",
        "patent" => "patent",
        "case" => "legal_case",
        "film" | "videoRecording" => "motion_picture",
        "interview" => "interview",
        "computerProgram" => "software",
        "dataset" => "dataset",
        _ => "document",
    }
}

/// Converts a raw Zotero `data` object into a minimal CSL-JSON object when `include=csljson` is absent.
#[must_use]
pub fn zotero_data_to_csl_json(data: &Value) -> Value {
    let Some(obj) = data.as_object() else {
        return Value::Object(Map::new());
    };
    let mut out = Map::new();

    if let Some(key) = obj.get("key") {
        out.insert("id".to_owned(), key.clone());
    }

    let ztype = str_field(obj, "itemType");
    out.insert(
        "type".to_owned(),
        Value::String(zotero_type_to_csl_type(&ztype).to_owned()),
    );

    for (zkey, ckey) in [
        ("title", "title"),
        ("publicationTitle", "container-title"),
        ("bookTitle", "container-title"),
        ("proceedingsTitle", "container-title"),
        ("volume", "volume"),
        ("issue", "issue"),
        ("pages", "page"),
        ("publisher", "publisher"),
        ("place", "publisher-place"),
        ("DOI", "DOI"),
        ("url", "URL"),
        ("edition", "edition"),
    ] {
        let val = str_field(obj, zkey);

        if !val.is_empty() {
            out.insert(ckey.to_owned(), Value::String(val));
        }
    }

    let date_raw = str_field(obj, "date");

    if !date_raw.is_empty() {
        let year = extract_year_from_raw_date(&date_raw);

        if let Ok(y) = year.parse::<i64>() {
            out.insert(
                "issued".to_owned(),
                serde_json::json!({ "date-parts": [[y]] }),
            );
        } else {
            out.insert(
                "issued".to_owned(),
                serde_json::json!({ "literal": date_raw }),
            );
        }
    }

    if let Some(creators) = obj.get("creators").and_then(Value::as_array) {
        let authors: Vec<Value> = creators
            .iter()
            .filter_map(|c| {
                let co = c.as_object()?;
                let mut a = Map::new();

                if let Some(name) = co.get("name").and_then(Value::as_str)
                    && !name.trim().is_empty()
                {
                    a.insert("literal".to_owned(), Value::String(name.trim().to_owned()));
                    return Some(Value::Object(a));
                }

                let last = str_field(co, "lastName");
                let first = str_field(co, "firstName");

                if !last.is_empty() {
                    a.insert("family".to_owned(), Value::String(last));
                }

                if !first.is_empty() {
                    a.insert("given".to_owned(), Value::String(first));
                }

                (!a.is_empty()).then_some(Value::Object(a))
            })
            .collect();

        if !authors.is_empty() {
            out.insert("author".to_owned(), Value::Array(authors));
        }
    }

    Value::Object(out)
}

fn csl_type_to_bib_source_type(csl_type: &str) -> BibSourceType {
    match csl_type {
        "article-journal" => BibSourceType::JournalArticle,
        "article-magazine" | "article-newspaper" | "article" => BibSourceType::ArticleInAPeriodical,
        "book" | "thesis" | "monograph" => BibSourceType::Book,
        "chapter" => BibSourceType::BookSection,
        "paper-conference" => BibSourceType::ConferenceProceedings,
        "report" => BibSourceType::Report,
        "webpage" | "post-weblog" | "post" => BibSourceType::InternetSite,
        "patent" => BibSourceType::Patent,
        "legal_case" | "legislation" => BibSourceType::Case,
        "motion_picture" | "broadcast" => BibSourceType::Film,
        "interview" => BibSourceType::Interview,
        "software" | "dataset" => BibSourceType::ElectronicSource,
        "song" => BibSourceType::SoundRecording,
        "graphic" => BibSourceType::Art,
        _ => BibSourceType::Misc,
    }
}

fn sanitize_bib_tag(raw: &str) -> String {
    let cleaned: String = raw
        .bytes()
        .filter(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
        .take(64)
        .map(char::from)
        .collect();

    if cleaned.is_empty() {
        "ZoteroRef".to_owned()
    } else {
        cleaned
    }
}

fn clamp_bib_field(val: String) -> String {
    let single_line = val.replace(['\r', '\n'], " ");

    if single_line.len() <= rocx_store::MAX_BIB_FIELD_LEN {
        return single_line;
    }

    let mut end = rocx_store::MAX_BIB_FIELD_LEN;

    while end > 0 && !single_line.is_char_boundary(end) {
        end -= 1;
    }

    single_line[..end].to_owned()
}

/// Converts a Zotero CSL-JSON item into a validated Rocx OOXML [`BibSource`].
pub fn csl_json_to_bib_source(csl: &Value, fallback_tag: &str) -> Result<BibSource, ZoteroError> {
    let obj = csl
        .as_object()
        .ok_or_else(|| ZoteroError::Parse("CSL-JSON item must be an object".to_owned()))?;
    let raw_tag = obj
        .get("id")
        .and_then(|v| {
            v.as_str()
                .map(ToOwned::to_owned)
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        })
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| fallback_tag.to_owned());
    let authors: Vec<BibAuthor> = obj
        .get("author")
        .or_else(|| obj.get("editor"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(rocx_store::MAX_BIB_AUTHORS)
                .filter_map(|entry| {
                    let ao = entry.as_object()?;

                    if let Some(lit) = ao.get("literal").and_then(Value::as_str)
                        && !lit.trim().is_empty()
                    {
                        return Some(BibAuthor {
                            corporate: Some(clamp_bib_field(lit.trim().to_owned())),
                            ..BibAuthor::default()
                        });
                    }

                    let first = clamp_bib_field(str_field(ao, "given"));
                    let last = clamp_bib_field(str_field(ao, "family"));

                    if first.is_empty() && last.is_empty() {
                        return None;
                    }

                    Some(BibAuthor {
                        first,
                        middle: String::new(),
                        last,
                        corporate: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let url = str_field(obj, "URL");
    let safe_url = rocx_contracts::sanitize_hyperlink_url(&url).unwrap_or_default();
    let source = BibSource {
        tag: sanitize_bib_tag(&raw_tag),
        source_type: csl_type_to_bib_source_type(&str_field(obj, "type")),
        title: clamp_bib_field(str_field(obj, "title")),
        authors,
        year: clamp_bib_field(extract_csl_year(csl)),
        publisher: clamp_bib_field(str_field(obj, "publisher")),
        city: clamp_bib_field(str_field(obj, "publisher-place")),
        journal_name: clamp_bib_field(str_field(obj, "container-title")),
        volume: clamp_bib_field(str_field(obj, "volume")),
        issue: clamp_bib_field(str_field(obj, "issue")),
        pages: clamp_bib_field(str_field(obj, "page")),
        url: clamp_bib_field(safe_url),
        doi: clamp_bib_field(str_field(obj, "DOI")),
        access_date: String::new(),
    };

    source
        .validate()
        .map_err(|err| ZoteroError::Parse(err.to_string()))?;
    Ok(source)
}
