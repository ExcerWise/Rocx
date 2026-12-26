//! Zotero document preferences (`ZOTERO_PREF_1..N`) stored in `docProps/custom.xml`.

use std::io::Cursor;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use rocx_contracts::{
    CustomPropertyType, DocumentCustomProperty, MAX_CUSTOM_PROPERTIES, MAX_ZOTERO_PREF_CHUNK_CHARS,
    MAX_ZOTERO_PREF_XML_BYTES, ZoteroDocumentPrefs, ZoteroNoteType,
};

use crate::errors::StoreRejection;
use crate::ops::lifecycle::{
    LifecycleSummary, apply_set_custom_properties, read_custom_properties,
};
use crate::package::OoxmlPackage;

const ZOTERO_PREF_PREFIX: &str = "ZOTERO_PREF_";
const MAX_PREF_XML_DEPTH: usize = 8;

/// Returns `true` when `name` matches Zotero's chunked preference property naming (`ZOTERO_PREF_<N>`).
#[must_use]
pub fn is_zotero_pref_property_name(name: &str) -> bool {
    parse_zotero_pref_index(name).is_some()
}

fn parse_zotero_pref_index(name: &str) -> Option<u32> {
    let trimmed = name.trim();
    let suffix = if trimmed.len() > ZOTERO_PREF_PREFIX.len()
        && trimmed[..ZOTERO_PREF_PREFIX.len()].eq_ignore_ascii_case(ZOTERO_PREF_PREFIX)
    {
        &trimmed[ZOTERO_PREF_PREFIX.len()..]
    } else {
        return None;
    };

    if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }

    suffix.parse::<u32>().ok().filter(|&n| n >= 1)
}

/// Counts `ZOTERO_PREF_*` custom properties inside `pkg`.
#[must_use]
pub fn count_zotero_pref_properties(pkg: &OoxmlPackage) -> usize {
    read_custom_properties(pkg)
        .into_iter()
        .filter(|prop| is_zotero_pref_property_name(&prop.name))
        .count()
}

/// Reassembles and parses `ZOTERO_PREF_1..N` from `docProps/custom.xml`, if present and valid.
#[must_use]
pub fn read_zotero_document_prefs(pkg: &OoxmlPackage) -> Option<ZoteroDocumentPrefs> {
    let mut chunks: Vec<(u32, String)> = read_custom_properties(pkg)
        .into_iter()
        .filter_map(|prop| parse_zotero_pref_index(&prop.name).map(|idx| (idx, prop.value)))
        .collect();

    if chunks.is_empty() {
        return None;
    }

    chunks.sort_by_key(|(idx, _)| *idx);

    let mut xml = String::new();

    for (_, part) in chunks {
        if xml.len().saturating_add(part.len()) > MAX_ZOTERO_PREF_XML_BYTES {
            return None;
        }
        xml.push_str(&part);
    }

    parse_zotero_document_prefs_xml(&xml).ok()
}

fn attr_value(ev: &BytesStart<'_>, target: &str) -> Option<String> {
    for attr in ev.attributes().flatten() {
        if attr.key.as_ref() == target {
            return attr
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()
                .map(|v| v.into_owned());
        }
    }

    None
}

fn apply_data_attrs(ev: &BytesStart<'_>, prefs: &mut ZoteroDocumentPrefs) {
    if let Some(raw) = attr_value(ev, "data-version")
        && let Ok(ver) = raw.trim().parse::<u32>()
    {
        prefs.data_version = ver;
    }

    if let Some(ver) = attr_value(ev, "zotero-version") {
        prefs.zotero_version = ver;
    }
}

fn apply_style_attrs(ev: &BytesStart<'_>, prefs: &mut ZoteroDocumentPrefs) {
    if let Some(id) = attr_value(ev, "id") {
        prefs.style_id = id;
    }

    if let Some(locale) = attr_value(ev, "locale") {
        prefs.locale = locale;
    }

    if let Some(has_bib) = attr_value(ev, "hasBibliography") {
        prefs.has_bibliography = matches!(
            has_bib.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        );
    }

    if let Some(note_type) = attr_value(ev, "noteType") {
        prefs.note_type = ZoteroNoteType::from_pref_value(&note_type);
    }
}

fn apply_pref_attrs(ev: &BytesStart<'_>, prefs: &mut ZoteroDocumentPrefs) {
    let Some(name) = attr_value(ev, "name") else {
        return;
    };
    let val = attr_value(ev, "value").unwrap_or_default();

    match name.as_str() {
        "fieldType" => prefs.field_type = val,
        "noteType" => prefs.note_type = ZoteroNoteType::from_pref_value(&val),
        "automaticJournalAbbreviations" => {
            prefs.automatic_journal_abbreviations = matches!(
                val.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            );
        }
        _ => {}
    }
}

fn handle_prefs_start(ev: &BytesStart<'_>, prefs: &mut ZoteroDocumentPrefs, seen_data: &mut bool) {
    match ev.name().as_ref() {
        "data" => {
            *seen_data = true;
            apply_data_attrs(ev, prefs);
        }
        "session" => {
            if let Some(id) = attr_value(ev, "id") {
                prefs.session_id = id;
            }
        }
        "style" => apply_style_attrs(ev, prefs),
        "pref" => apply_pref_attrs(ev, prefs),
        _ => {}
    }
}

/// Parses a reassembled Zotero `<data ...>` preference XML blob safely with bounded depth/size.
pub fn parse_zotero_document_prefs_xml(xml: &str) -> Result<ZoteroDocumentPrefs, StoreRejection> {
    if xml.len() > MAX_ZOTERO_PREF_XML_BYTES {
        return Err(StoreRejection::InvalidArgs(format!(
            "Zotero prefs XML exceeds {MAX_ZOTERO_PREF_XML_BYTES} bytes"
        )));
    }

    let mut reader = Reader::from_reader(Cursor::new(xml.as_bytes()));
    let mut prefs = ZoteroDocumentPrefs::default();
    let mut seen_data = false;
    let mut depth = 0usize;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ev)) => {
                depth += 1;

                if depth > MAX_PREF_XML_DEPTH {
                    return Err(StoreRejection::InvalidArgs(
                        "Zotero prefs XML exceeds maximum nesting depth".to_owned(),
                    ));
                }

                handle_prefs_start(&ev, &mut prefs, &mut seen_data);
            }
            Ok(Event::Empty(ev)) => {
                handle_prefs_start(&ev, &mut prefs, &mut seen_data);
            }
            Ok(Event::End(_)) => {
                depth = depth.saturating_sub(1);
            }
            Ok(Event::Eof) => break,
            Err(err) => {
                return Err(StoreRejection::InvalidArgs(format!(
                    "invalid Zotero prefs XML: {err}"
                )));
            }
            _ => {}
        }
        buf.clear();
    }

    if !seen_data {
        return Err(StoreRejection::InvalidArgs(
            "Zotero prefs XML missing <data> root element".to_owned(),
        ));
    }

    Ok(prefs)
}

fn escape_xml_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());

    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }

    out
}

/// Serializes `prefs` to Zotero's canonical `<data data-version="3" ...>` XML payload.
pub fn serialize_zotero_document_prefs_xml(
    prefs: &ZoteroDocumentPrefs,
) -> Result<String, StoreRejection> {
    let has_bib = if prefs.has_bibliography { "1" } else { "0" };
    let auto_abbr = if prefs.automatic_journal_abbreviations {
        "true"
    } else {
        "false"
    };
    let field_type = if prefs.field_type.trim().is_empty() {
        "Field"
    } else {
        prefs.field_type.trim()
    };
    let xml = format!(
        r#"<data data-version="{}" zotero-version="{}"><session id="{}"/><style id="{}" locale="{}" hasBibliography="{}"/><prefs><pref name="fieldType" value="{}"/><pref name="noteType" value="{}"/><pref name="automaticJournalAbbreviations" value="{}"/></prefs></data>"#,
        prefs.data_version,
        escape_xml_attr(&prefs.zotero_version),
        escape_xml_attr(&prefs.session_id),
        escape_xml_attr(&prefs.style_id),
        escape_xml_attr(&prefs.locale),
        has_bib,
        escape_xml_attr(field_type),
        prefs.note_type.as_pref_code(),
        auto_abbr,
    );

    if xml.len() > MAX_ZOTERO_PREF_XML_BYTES {
        return Err(StoreRejection::InvalidArgs(format!(
            "serialized Zotero prefs XML exceeds {MAX_ZOTERO_PREF_XML_BYTES} bytes"
        )));
    }

    Ok(xml)
}

/// Splits `xml` on UTF-8 char boundaries into `ZOTERO_PREF_1..N` entries of at most
/// [`MAX_ZOTERO_PREF_CHUNK_CHARS`] UTF-16 code units each.
pub fn chunk_zotero_pref_properties(
    xml: &str,
) -> Result<Vec<DocumentCustomProperty>, StoreRejection> {
    if xml.len() > MAX_ZOTERO_PREF_XML_BYTES {
        return Err(StoreRejection::InvalidArgs(format!(
            "Zotero prefs XML exceeds {MAX_ZOTERO_PREF_XML_BYTES} bytes"
        )));
    }

    let mut props = Vec::new();
    let mut chunk = String::new();
    let mut utf16_units = 0usize;

    for ch in xml.chars() {
        let ch_units = ch.len_utf16();

        if !chunk.is_empty() && utf16_units + ch_units > MAX_ZOTERO_PREF_CHUNK_CHARS {
            let idx = props.len() + 1;
            props.push(DocumentCustomProperty {
                name: format!("{ZOTERO_PREF_PREFIX}{idx}"),
                prop_type: CustomPropertyType::Text,
                value: std::mem::take(&mut chunk),
            });
            utf16_units = 0;
        }

        chunk.push(ch);
        utf16_units += ch_units;
    }

    if !chunk.is_empty() {
        let idx = props.len() + 1;
        props.push(DocumentCustomProperty {
            name: format!("{ZOTERO_PREF_PREFIX}{idx}"),
            prop_type: CustomPropertyType::Text,
            value: chunk,
        });
    }

    if props.len() > MAX_CUSTOM_PROPERTIES {
        return Err(StoreRejection::InvalidArgs(format!(
            "Zotero prefs require {} properties, exceeding {MAX_CUSTOM_PROPERTIES}",
            props.len()
        )));
    }

    Ok(props)
}

/// Replaces or removes only `ZOTERO_PREF_*` entries in `docProps/custom.xml`, preserving all
/// non-Zotero custom document properties verbatim.
pub(crate) fn apply_set_zotero_document_prefs(
    pkg: &mut OoxmlPackage,
    prefs: Option<&ZoteroDocumentPrefs>,
) -> Result<LifecycleSummary, StoreRejection> {
    let mut merged: Vec<DocumentCustomProperty> = read_custom_properties(pkg)
        .into_iter()
        .filter(|prop| !is_zotero_pref_property_name(&prop.name))
        .collect();

    if let Some(p) = prefs {
        let xml = serialize_zotero_document_prefs_xml(p)?;
        let chunks = chunk_zotero_pref_properties(&xml)?;

        if merged.len().saturating_add(chunks.len()) > MAX_CUSTOM_PROPERTIES {
            return Err(StoreRejection::InvalidArgs(format!(
                "custom properties with Zotero prefs exceed {MAX_CUSTOM_PROPERTIES}"
            )));
        }

        merged.extend(chunks);
    }

    apply_set_custom_properties(pkg, &merged)
}

#[cfg(test)]
mod tests;
