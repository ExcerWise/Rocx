//! OOXML `ADDIN ZOTERO_ITEM CSL_CITATION` and `ADDIN ZOTERO_BIBL` field parsing,
//! rich-run result building, multi-paragraph bibliography replacement, and unlinking.

use rocx_contracts::{
    MAX_ZOTERO_FIELD_JSON_BYTES, MAX_ZOTERO_ITEMS_PER_CLUSTER, NodeId, PartId, ZoteroBibOptions,
    ZoteroCitationCluster, ZoteroCitationItem, ZoteroLocatorLabel,
};
use serde_json::{Value, json};

use super::is_valid_xml_text;
use crate::errors::StoreRejection;
use crate::store::StoryScope;

mod apply;
mod scan;

pub(super) use self::apply::{
    ZoteroInsertBibArgs, ZoteroInsertCitationArgs, ZoteroReplaceBibArgs, ZoteroUpdateCitationArgs,
    apply_insert_zotero_bibliography, apply_insert_zotero_citation,
    apply_replace_zotero_bibliography, apply_unlink_zotero_fields, apply_update_zotero_citation,
};
pub use self::scan::{
    find_zotero_citation_at_cursor, scan_zotero_bibliographies, scan_zotero_citations,
};

pub(super) const ZOTERO_ITEM_PREFIX: &str = "ADDIN ZOTERO_ITEM CSL_CITATION ";
pub(super) const ZOTERO_BIBL_PREFIX: &str = "ADDIN ZOTERO_BIBL ";
pub(super) const ZOTERO_BIBL_SUFFIX: &str = "CSL_BIBLIOGRAPHY";

/// One `ADDIN ZOTERO_ITEM` citation discovered in a package during a reading-order scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedZoteroCitation {
    /// Story holding the citation field.
    pub story: StoryScope,
    /// OPC part containing the citation paragraph.
    pub part_id: PartId,
    /// Enclosing paragraph node ID.
    pub paragraph_id: NodeId,
    /// Node ID of the opening `<w:fldChar w:fldCharType="begin"/>`.
    pub begin_fld_char_id: NodeId,
    /// Parsed Zotero citation cluster JSON payload.
    pub cluster: ZoteroCitationCluster,
}

/// One `ADDIN ZOTERO_BIBL` bibliography field span discovered in `word/document.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedZoteroBibliography {
    /// Node ID of the opening `<w:fldChar w:fldCharType="begin"/>`.
    pub begin_fld_char_id: NodeId,
    /// Optional wrapping SDT node ID when enclosed inside `<w:sdt>`.
    pub sdt_id: Option<NodeId>,
    /// Container element node ID holding the bibliography paragraphs.
    pub container_id: NodeId,
    /// Inclusive index of the first paragraph inside `container_id`.
    pub start_para_idx: usize,
    /// Inclusive index of the last paragraph inside `container_id`.
    pub end_para_idx: usize,
    /// Parsed bibliography JSON options.
    pub options: ZoteroBibOptions,
}

/// Validates that an `ADDIN` field instruction strictly matches a bounded Zotero citation or bibliography.
#[must_use]
pub fn is_allowed_zotero_addin_instruction(instr: &str) -> bool {
    if !is_valid_xml_text(instr) || instr.contains(['\r', '\n']) {
        return false;
    }

    let trimmed = instr.trim();

    if let Some(json_str) = strip_prefix_ci(trimmed, ZOTERO_ITEM_PREFIX) {
        return is_valid_bounded_json_object(json_str.trim());
    }

    if let Some(rest) = strip_prefix_ci(trimmed, ZOTERO_BIBL_PREFIX) {
        let rest = rest.trim();
        let Some(json_str) = strip_suffix_ci(rest, ZOTERO_BIBL_SUFFIX) else {
            return false;
        };

        return is_valid_bounded_json_object(json_str.trim());
    }

    false
}

pub(super) fn is_zotero_instr_text(instr: &str) -> bool {
    let trimmed = instr.trim();

    strip_prefix_ci(trimmed, ZOTERO_ITEM_PREFIX).is_some()
        || strip_prefix_ci(trimmed, ZOTERO_BIBL_PREFIX).is_some()
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if text.len() >= prefix.len() && text[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&text[prefix.len()..])
    } else {
        None
    }
}

fn strip_suffix_ci<'a>(text: &'a str, suffix: &str) -> Option<&'a str> {
    let start = text.len().checked_sub(suffix.len())?;

    if text[start..].eq_ignore_ascii_case(suffix) {
        Some(&text[..start])
    } else {
        None
    }
}

fn is_valid_bounded_json_object(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > MAX_ZOTERO_FIELD_JSON_BYTES {
        return false;
    }

    matches!(serde_json::from_str::<Value>(raw), Ok(Value::Object(_)))
}

fn opt_non_empty_str(obj: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .filter(|s| !s.is_empty())
}

fn parse_item_uris(obj: &serde_json::Map<String, Value>) -> Vec<String> {
    if let Some(arr) = obj.get("uris").and_then(Value::as_array) {
        let uris: Vec<String> = arr
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect();

        if !uris.is_empty() {
            return uris;
        }
    }

    obj.get("uri")
        .and_then(Value::as_str)
        .map(|u| vec![u.to_owned()])
        .unwrap_or_default()
}

fn parse_citation_item(val: &Value) -> Option<ZoteroCitationItem> {
    let obj = val.as_object()?;
    let label = obj
        .get("label")
        .and_then(Value::as_str)
        .and_then(ZoteroLocatorLabel::from_csl_str);
    let suppress_author = obj
        .get("suppress-author")
        .and_then(Value::as_bool)
        .or_else(|| obj.get("suppressAuthor").and_then(Value::as_bool))
        .unwrap_or(false);

    Some(ZoteroCitationItem {
        id: obj.get("id").cloned().unwrap_or(Value::Null),
        uris: parse_item_uris(obj),
        item_data: obj
            .get("itemData")
            .cloned()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new())),
        locator: opt_non_empty_str(obj, "locator"),
        label,
        prefix: opt_non_empty_str(obj, "prefix"),
        suffix: opt_non_empty_str(obj, "suffix"),
        suppress_author,
    })
}

/// Parses an `ADDIN ZOTERO_ITEM CSL_CITATION {...}` field instruction into a [`ZoteroCitationCluster`].
#[must_use]
pub fn parse_zotero_citation_instruction(instr: &str) -> Option<ZoteroCitationCluster> {
    let json_str = strip_prefix_ci(instr.trim(), ZOTERO_ITEM_PREFIX)?.trim();

    if json_str.is_empty() || json_str.len() > MAX_ZOTERO_FIELD_JSON_BYTES {
        return None;
    }

    let root = serde_json::from_str::<Value>(json_str).ok()?;
    let obj = root.as_object()?;
    let props = obj.get("properties").and_then(Value::as_object);
    let items = obj
        .get("citationItems")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(MAX_ZOTERO_ITEMS_PER_CLUSTER)
                .filter_map(parse_citation_item)
                .collect()
        })
        .unwrap_or_default();

    Some(ZoteroCitationCluster {
        citation_id: obj
            .get("citationID")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        note_index: props
            .and_then(|p| p.get("noteIndex"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0),
        formatted_citation: props
            .and_then(|p| p.get("formattedCitation"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        plain_citation: props
            .and_then(|p| p.get("plainCitation"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        unsorted: props
            .and_then(|p| p.get("unsorted"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        citation_items: items,
        schema: obj
            .get("schema")
            .and_then(Value::as_str)
            .unwrap_or(rocx_contracts::ZOTERO_CSL_CITATION_SCHEMA)
            .to_owned(),
    })
}

fn serialize_citation_item(item: &ZoteroCitationItem) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("id".to_owned(), item.id.clone());
    map.insert("uris".to_owned(), json!(item.uris));
    map.insert("uri".to_owned(), json!(item.uris));
    map.insert("itemData".to_owned(), item.item_data.clone());

    if let Some(ref loc) = item.locator
        && !loc.is_empty()
    {
        map.insert("locator".to_owned(), Value::String(loc.clone()));
        let label = item.label.unwrap_or(ZoteroLocatorLabel::Page);
        map.insert(
            "label".to_owned(),
            Value::String(label.as_csl_str().to_owned()),
        );
    }

    if let Some(ref prefix) = item.prefix
        && !prefix.is_empty()
    {
        map.insert("prefix".to_owned(), Value::String(prefix.clone()));
    }

    if let Some(ref suffix) = item.suffix
        && !suffix.is_empty()
    {
        map.insert("suffix".to_owned(), Value::String(suffix.clone()));
    }

    if item.suppress_author {
        map.insert("suppress-author".to_owned(), Value::Bool(true));
    }

    Value::Object(map)
}

/// Serializes a [`ZoteroCitationCluster`] into a Word-standard `ADDIN ZOTERO_ITEM CSL_CITATION {...}` instruction.
pub fn format_zotero_citation_instruction(
    cluster: &ZoteroCitationCluster,
) -> Result<String, StoreRejection> {
    if cluster.citation_items.len() > MAX_ZOTERO_ITEMS_PER_CLUSTER {
        return Err(StoreRejection::InvalidArgs(format!(
            "Zotero citation cluster exceeds {MAX_ZOTERO_ITEMS_PER_CLUSTER} items"
        )));
    }

    let items_json: Vec<Value> = cluster
        .citation_items
        .iter()
        .map(serialize_citation_item)
        .collect();
    let payload = json!({
        "citationID": cluster.citation_id,
        "properties": {
            "formattedCitation": cluster.formatted_citation,
            "plainCitation": cluster.plain_citation,
            "noteIndex": cluster.note_index,
            "unsorted": cluster.unsorted,
        },
        "citationItems": items_json,
        "schema": cluster.schema,
    });
    let json_str = serde_json::to_string(&payload).map_err(|err| {
        StoreRejection::InvalidArgs(format!("failed to serialize Zotero citation JSON: {err}"))
    })?;

    if json_str.len() > MAX_ZOTERO_FIELD_JSON_BYTES {
        return Err(StoreRejection::InvalidArgs(format!(
            "Zotero citation JSON exceeds {MAX_ZOTERO_FIELD_JSON_BYTES} bytes"
        )));
    }

    let instr = format!("{ZOTERO_ITEM_PREFIX}{json_str}");

    if !is_allowed_zotero_addin_instruction(&instr) {
        return Err(StoreRejection::InvalidArgs(
            "Zotero citation instruction contains invalid XML characters".to_owned(),
        ));
    }

    Ok(instr)
}

fn parse_uri_groups(obj: &serde_json::Map<String, Value>, key: &str) -> Vec<Vec<String>> {
    obj.get(key)
        .and_then(Value::as_array)
        .map(|groups| {
            groups
                .iter()
                .filter_map(Value::as_array)
                .map(|g| {
                    g.iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parses an `ADDIN ZOTERO_BIBL {...} CSL_BIBLIOGRAPHY` field instruction.
#[must_use]
pub fn parse_zotero_bibl_instruction(instr: &str) -> Option<ZoteroBibOptions> {
    let rest = strip_prefix_ci(instr.trim(), ZOTERO_BIBL_PREFIX)?.trim();
    let json_str = strip_suffix_ci(rest, ZOTERO_BIBL_SUFFIX)?.trim();

    if json_str.is_empty() || json_str.len() > MAX_ZOTERO_FIELD_JSON_BYTES {
        return None;
    }

    let root = serde_json::from_str::<Value>(json_str).ok()?;
    let obj = root.as_object()?;

    Some(ZoteroBibOptions {
        uncited: parse_uri_groups(obj, "uncited"),
        omitted: parse_uri_groups(obj, "omitted"),
        custom: obj
            .get("custom")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    })
}

/// Serializes [`ZoteroBibOptions`] into a Word-standard `ADDIN ZOTERO_BIBL {...} CSL_BIBLIOGRAPHY` instruction.
pub fn format_zotero_bibl_instruction(opts: &ZoteroBibOptions) -> Result<String, StoreRejection> {
    let payload = json!({
        "uncited": opts.uncited,
        "omitted": opts.omitted,
        "custom": opts.custom,
    });
    let json_str = serde_json::to_string(&payload).map_err(|err| {
        StoreRejection::InvalidArgs(format!(
            "failed to serialize Zotero bibliography JSON: {err}"
        ))
    })?;

    if json_str.len() > MAX_ZOTERO_FIELD_JSON_BYTES {
        return Err(StoreRejection::InvalidArgs(format!(
            "Zotero bibliography JSON exceeds {MAX_ZOTERO_FIELD_JSON_BYTES} bytes"
        )));
    }

    Ok(format!(
        "{ZOTERO_BIBL_PREFIX}{json_str} {ZOTERO_BIBL_SUFFIX}"
    ))
}
