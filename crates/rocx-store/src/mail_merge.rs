//! Offline, zero-network OOXML Mail Merge (`<w:mailMerge>`) settings,
//! bounded local dataset parsers (CSV / JSON / in-memory), shared merge field
//! assembly helpers, and deterministic `.docx` batch materialization.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{PartId, ResourceLimits};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::errors::{StoreError, WarningCollector};
use crate::field_switches::{
    apply_store_switches_to_text, is_valid_compare_op, parse_store_general_switches,
    split_embedded_compare_op,
};
use crate::namespaces::XmlNamespace;
use crate::opc::{
    CONTENT_TYPE_FOOTER, CONTENT_TYPE_HEADER, REL_TYPE_FOOTER, REL_TYPE_HEADER, TargetMode,
};
use crate::ops::WmlBuilder;
use crate::package::OoxmlPackage;
use crate::package_edit::{
    SettingsEditOutcome, add_relationship, ensure_part, settings_part_id,
    upsert_settings_element, validate_package_invariants,
};
use crate::tree::{
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart, OoxmlText,
    build_ooxml_part,
};
use crate::xml::{NamespaceBinding, RawXmlElement, RawXmlNode, read_xml_bounded};
use crate::xml_util::{is_valid_xml_text, parse_i64_bytes};

/// Maximum number of dataset rows accepted in a single Mail Merge dataset.
pub const MAX_MAIL_MERGE_ROWS: usize = 50_000;
/// Maximum number of columns accepted in a single Mail Merge dataset.
pub const MAX_MAIL_MERGE_COLS: usize = 256;
/// Maximum UTF-8 byte length of a single dataset cell or header name.
pub const MAX_MAIL_MERGE_CELL_BYTES: usize = 32_768;
/// Maximum raw source file bytes accepted for CSV / JSON Mail Merge datasets (`32 MiB`).
pub const MAX_MAIL_MERGE_SOURCE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum `<w:fieldMapData>` entries persisted inside `<w:mailMerge>`.
pub const MAX_MAIL_MERGE_FIELD_MAPS: usize = 256;
/// Maximum UTF-8 byte length of any single `<w:mailMerge>` string metadata value.
pub const MAX_MAIL_MERGE_STR_LEN: usize = 4_096;
/// Maximum JSON nesting depth permitted for Mail Merge JSON datasets.
pub const MAX_MAIL_MERGE_JSON_DEPTH: usize = 16;
/// Maximum XML tree recursion depth when cloning/materializing Mail Merge parts.
pub const MAX_MAIL_MERGE_XML_DEPTH: usize = 256;
/// Maximum lookahead record window passed into live layout preview (`NEXT` / `NEXTIF`).
pub const MAX_MAIL_MERGE_PREVIEW_WINDOW: usize = 256;

const MAX_MATERIALIZED_BODY_BLOCKS: usize = 500_000;
const MAX_INSTR_LEN: usize = 8_192;
const MAX_FIELD_ARGS: usize = 128;

/// Errors returned by offline Mail Merge dataset parsing, validation, or batch execution.
#[derive(Debug, Error)]
pub enum MailMergeError {
    /// Dataset source or table exceeded configured `ResourceLimits` or Mail Merge bounds.
    #[error("mail merge limit exceeded: {0}")]
    LimitExceeded(String),
    /// Malformed CSV, JSON, UTF-8, or invalid XML 1.0 text in dataset or settings.
    #[error("invalid mail merge data: {0}")]
    InvalidData(String),
    /// Underlying canonical OOXML package or serialization error.
    #[error("mail merge package error: {0}")]
    Store(#[from] StoreError),
}

/// OOXML `ST_MailMergeDocType` (`<w:mainDocumentType w:val="..."/>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MailMergeMainDocType {
    /// Form letters (`formLetters`).
    #[default]
    FormLetters,
    /// Mailing labels (`mailingLabels`).
    MailingLabels,
    /// Envelopes (`envelopes`).
    Envelopes,
    /// E-mail messages (`email`).
    Email,
    /// Directory / catalog (`catalog`).
    Catalog,
    /// Fax (`fax`).
    Fax,
    /// Preserved unrecognized OOXML `ST_MailMergeDocType` token.
    Other(String),
}

impl MailMergeMainDocType {
    /// Parses an OOXML `w:val` string into [`MailMergeMainDocType`].
    #[must_use]
    pub fn from_wml(raw: &str) -> Self {
        match raw.trim() {
            "formLetters" => Self::FormLetters,
            "mailingLabels" => Self::MailingLabels,
            "envelopes" => Self::Envelopes,
            "email" => Self::Email,
            "catalog" => Self::Catalog,
            "fax" => Self::Fax,
            other => Self::Other(other.to_owned()),
        }
    }

    /// Returns the canonical OOXML `w:val` string.
    #[must_use]
    pub fn as_wml(&self) -> &str {
        match self {
            Self::FormLetters => "formLetters",
            Self::MailingLabels => "mailingLabels",
            Self::Envelopes => "envelopes",
            Self::Email => "email",
            Self::Catalog => "catalog",
            Self::Fax => "fax",
            Self::Other(s) => s.as_str(),
        }
    }
}

/// OOXML `ST_MailMergeDataType` (`<w:dataType w:val="..."/>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MailMergeDataType {
    /// Text file (`textFile`), e.g. CSV / TSV.
    #[default]
    TextFile,
    /// Native (`native`).
    Native,
    /// ODBC (`odbc`) — stored inertly, never auto-connected.
    Odbc,
    /// Office Data Source (`odb`).
    Odb,
    /// Database (`database`) — stored inertly, never auto-connected.
    Database,
    /// Spreadsheet (`spreadsheet`).
    Spreadsheet,
    /// Query (`query`).
    Query,
    /// Preserved unrecognized `ST_MailMergeDataType` token.
    Other(String),
}

impl MailMergeDataType {
    /// Parses an OOXML `w:val` string into [`MailMergeDataType`].
    #[must_use]
    pub fn from_wml(raw: &str) -> Self {
        match raw.trim() {
            "textFile" => Self::TextFile,
            "native" => Self::Native,
            "odbc" => Self::Odbc,
            "odb" => Self::Odb,
            "database" => Self::Database,
            "spreadsheet" => Self::Spreadsheet,
            "query" => Self::Query,
            other => Self::Other(other.to_owned()),
        }
    }

    /// Returns the canonical OOXML `w:val` string.
    #[must_use]
    pub fn as_wml(&self) -> &str {
        match self {
            Self::TextFile => "textFile",
            Self::Native => "native",
            Self::Odbc => "odbc",
            Self::Odb => "odb",
            Self::Database => "database",
            Self::Spreadsheet => "spreadsheet",
            Self::Query => "query",
            Self::Other(s) => s.as_str(),
        }
    }
}

/// OOXML `ST_MailMergeDest` (`<w:destination w:val="..."/>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MailMergeDestination {
    /// Merge into a new document (`newDocument`).
    #[default]
    NewDocument,
    /// Merge to printer (`printer`).
    Printer,
    /// Merge to e-mail (`email`).
    Email,
    /// Merge to fax (`fax`).
    Fax,
    /// Preserved unrecognized `ST_MailMergeDest` token.
    Other(String),
}

impl MailMergeDestination {
    /// Parses an OOXML `w:val` string into [`MailMergeDestination`].
    #[must_use]
    pub fn from_wml(raw: &str) -> Self {
        match raw.trim() {
            "newDocument" => Self::NewDocument,
            "printer" => Self::Printer,
            "email" => Self::Email,
            "fax" => Self::Fax,
            other => Self::Other(other.to_owned()),
        }
    }

    /// Returns the canonical OOXML `w:val` string.
    #[must_use]
    pub fn as_wml(&self) -> &str {
        match self {
            Self::NewDocument => "newDocument",
            Self::Printer => "printer",
            Self::Email => "email",
            Self::Fax => "fax",
            Self::Other(s) => s.as_str(),
        }
    }
}

/// One canonical-to-dataset column mapping inside `<w:fieldMapData>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergeFieldMapData {
    /// Mapping type (`<w:type w:val="..."/>`, e.g. `"dbColumn"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_type: Option<String>,
    /// Canonical OOXML field name (`<w:name w:val="..."/>`, e.g. `"First Name"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_name: Option<String>,
    /// Dataset column header name (`<w:mappedName w:val="..."/>`, e.g. `"first_name"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapped_name: Option<String>,
    /// Zero-based dataset column index (`<w:column w:val="..."/>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    /// Language ID (`<w:lid w:val="..."/>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lid: Option<String>,
    /// Dynamic address flag (`<w:dynamicAddress w:val="..."/>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_address: Option<u32>,
}

/// Inert Office Data Source Object (`<w:odso>`) metadata stored inside `<w:mailMerge>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergeOdso {
    /// Inert UDL connection string (`<w:udl w:val="..."/>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub udl: Option<String>,
    /// Inert table/sheet name (`<w:table w:val="..."/>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    /// Inert relationship id (`<w:src r:id="..."/>`), preserved without auto-opening.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src_rel_id: Option<String>,
    /// Column delimiter codepoint (`<w:colDelim w:val="..."/>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col_delim: Option<u32>,
    /// Whether first row contains headers (`<w:fHdr w:val="..."/>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_row_header: Option<bool>,
    /// Canonical-to-column mappings (`<w:fieldMapData>`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_map_data: Vec<MailMergeFieldMapData>,
}

/// Complete OOXML `<w:mailMerge>` configuration stored in `word/settings.xml`.
///
/// Connection strings, queries, and source references are stored strictly as inert
/// metadata and are NEVER opened or executed automatically on document load.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergeSettings {
    /// Main document type (`<w:mainDocumentType>`).
    pub main_document_type: MailMergeMainDocType,
    /// Link-to-query flag (`<w:linkToQuery/>`).
    #[serde(default)]
    pub link_to_query: bool,
    /// Data source type (`<w:dataType>`).
    pub data_type: MailMergeDataType,
    /// Default SQL flag (`<w:defaultSQL/>`).
    #[serde(default)]
    pub default_sql: bool,
    /// Do not suppress blank lines (`<w:doNotSuppressBlankLines/>`).
    #[serde(default)]
    pub do_not_suppress_blank_lines: bool,
    /// Merge destination (`<w:destination>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<MailMergeDestination>,
    /// Mail as attachment flag (`<w:mailAsAttachment/>`).
    #[serde(default)]
    pub mail_as_attachment: bool,
    /// View merged data flag (`<w:viewMergedData/>`).
    #[serde(default)]
    pub view_merged_data: bool,
    /// 1-based active preview record (`<w:activeRecord>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_record: Option<u32>,
    /// Error checking mode (`<w:checkErrors>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_errors: Option<u32>,
    /// Inert connection string (`<w:connectString>`), never executed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_string: Option<String>,
    /// Inert query string (`<w:query>`), never executed as SQL/ODBC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Inert data-source relationship ID (`<w:dataSource r:id="..."/>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_source_rel_id: Option<String>,
    /// Inert header-source relationship ID (`<w:headerSource r:id="..."/>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_source_rel_id: Option<String>,
    /// Address field name (`<w:addressFieldName>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address_field_name: Option<String>,
    /// E-mail subject line (`<w:mailSubject>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail_subject: Option<String>,
    /// ODSO metadata and `<w:fieldMapData>` list (`<w:odso>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub odso: Option<MailMergeOdso>,
}

impl MailMergeSettings {
    /// Returns the configured `<w:fieldMapData>` mappings, if any.
    #[must_use]
    pub fn field_maps(&self) -> &[MailMergeFieldMapData] {
        self.odso
            .as_ref()
            .map_or(&[], |odso| odso.field_map_data.as_slice())
    }

    /// Replaces the `<w:fieldMapData>` list, creating `<w:odso>` if needed.
    pub fn set_field_maps(&mut self, maps: Vec<MailMergeFieldMapData>) {
        let odso = self.odso.get_or_insert_with(MailMergeOdso::default);
        odso.field_map_data = maps;
    }
}

/// Validates that `settings` uses valid XML 1.0 text and bounded sizes.
pub fn validate_mail_merge_settings(settings: &MailMergeSettings) -> Result<(), MailMergeError> {
    validate_opt_str("mainDocumentType", Some(settings.main_document_type.as_wml()))?;
    validate_opt_str("dataType", Some(settings.data_type.as_wml()))?;
    if let Some(dest) = &settings.destination {
        validate_opt_str("destination", Some(dest.as_wml()))?;
    }
    validate_opt_str("connectString", settings.connect_string.as_deref())?;
    validate_opt_str("query", settings.query.as_deref())?;
    validate_opt_str("dataSource", settings.data_source_rel_id.as_deref())?;
    validate_opt_str("headerSource", settings.header_source_rel_id.as_deref())?;
    validate_opt_str("addressFieldName", settings.address_field_name.as_deref())?;
    validate_opt_str("mailSubject", settings.mail_subject.as_deref())?;
    if let Some(odso) = &settings.odso {
        validate_opt_str("odso.udl", odso.udl.as_deref())?;
        validate_opt_str("odso.table", odso.table.as_deref())?;
        validate_opt_str("odso.src", odso.src_rel_id.as_deref())?;
        if odso.field_map_data.len() > MAX_MAIL_MERGE_FIELD_MAPS {
            return Err(MailMergeError::LimitExceeded(format!(
                "fieldMapData count {} exceeds maximum {MAX_MAIL_MERGE_FIELD_MAPS}",
                odso.field_map_data.len()
            )));
        }
        for fm in &odso.field_map_data {
            validate_opt_str("fieldMapData.type", fm.map_type.as_deref())?;
            validate_opt_str("fieldMapData.name", fm.canonical_name.as_deref())?;
            validate_opt_str("fieldMapData.mappedName", fm.mapped_name.as_deref())?;
            validate_opt_str("fieldMapData.lid", fm.lid.as_deref())?;
        }
    }
    Ok(())
}

fn validate_opt_str(label: &str, value: Option<&str>) -> Result<(), MailMergeError> {
    let Some(s) = value else {
        return Ok(());
    };
    if s.len() > MAX_MAIL_MERGE_STR_LEN {
        return Err(MailMergeError::LimitExceeded(format!(
            "{label} exceeds maximum length {MAX_MAIL_MERGE_STR_LEN}"
        )));
    }
    if !is_valid_xml_text(s) || s.contains(['\r', '\n']) {
        return Err(MailMergeError::InvalidData(format!(
            "{label} must be valid XML 1.0 text without line breaks"
        )));
    }
    Ok(())
}

/// Reads `<w:mailMerge>` from `word/settings.xml` (modeled or raw XML), returning `None` if absent.
///
/// Connection strings, queries, and relationships are read strictly as inert metadata.
#[must_use]
pub fn read_mail_merge_settings(pkg: &OoxmlPackage) -> Option<MailMergeSettings> {
    let sid = settings_part_id(pkg)?;
    if let Some(part) = pkg.part(&sid) {
        let mm = part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("mailMerge") || e.local_name.as_ref() == "mailMerge")?;
        return Some(parse_mail_merge_ooxml(mm));
    }
    if let Some(raw_bytes) = pkg.raw_part(&sid)
        && let Ok(root) = read_xml_bounded(raw_bytes, &ResourceLimits::DEFAULT)
    {
        let mm = root
            .children
            .iter()
            .filter_map(|n| match n {
                RawXmlNode::Element(e) => Some(e),
                RawXmlNode::Text(_) => None,
            })
            .find(|e| e.local_name.as_ref() == "mailMerge")?;
        return Some(parse_mail_merge_raw(mm));
    }
    None
}

fn wml_attr_val<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attr(&XmlNamespace::Wml, local)
        .or_else(|| elem.attr(&XmlNamespace::None, local))
}

fn rels_attr_id(elem: &OoxmlElement) -> Option<&str> {
    elem.attr(&XmlNamespace::Rels, "id")
        .or_else(|| elem.attr(&XmlNamespace::None, "id"))
}

fn parse_wml_bool_val(raw: Option<&str>) -> bool {
    match raw.map(str::trim) {
        None => true,
        Some(v) => matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "on"),
    }
}

fn parse_mail_merge_ooxml(mm: &OoxmlElement) -> MailMergeSettings {
    let mut out = MailMergeSettings::default();
    let mut direct_field_maps = Vec::new();
    for child in mm.children.iter().filter_map(OoxmlNode::as_element) {
        let local = child.local_name.as_ref();
        match local {
            "mainDocumentType" => {
                if let Some(v) = wml_attr_val(child, "val") {
                    out.main_document_type = MailMergeMainDocType::from_wml(v);
                }
            }
            "linkToQuery" => out.link_to_query = parse_wml_bool_val(wml_attr_val(child, "val")),
            "dataType" => {
                if let Some(v) = wml_attr_val(child, "val") {
                    out.data_type = MailMergeDataType::from_wml(v);
                }
            }
            "defaultSQL" => out.default_sql = parse_wml_bool_val(wml_attr_val(child, "val")),
            "doNotSuppressBlankLines" => {
                out.do_not_suppress_blank_lines = parse_wml_bool_val(wml_attr_val(child, "val"));
            }
            "destination" => {
                out.destination = wml_attr_val(child, "val").map(MailMergeDestination::from_wml);
            }
            "mailAsAttachment" => {
                out.mail_as_attachment = parse_wml_bool_val(wml_attr_val(child, "val"));
            }
            "viewMergedData" => {
                out.view_merged_data = parse_wml_bool_val(wml_attr_val(child, "val"));
            }
            "activeRecord" => {
                out.active_record =
                    wml_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "checkErrors" => {
                out.check_errors =
                    wml_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "connectString" => out.connect_string = wml_attr_val(child, "val").map(str::to_owned),
            "query" => out.query = wml_attr_val(child, "val").map(str::to_owned),
            "dataSource" => out.data_source_rel_id = rels_attr_id(child).map(str::to_owned),
            "headerSource" => out.header_source_rel_id = rels_attr_id(child).map(str::to_owned),
            "addressFieldName" => {
                out.address_field_name = wml_attr_val(child, "val").map(str::to_owned);
            }
            "mailSubject" => out.mail_subject = wml_attr_val(child, "val").map(str::to_owned),
            "odso" => out.odso = Some(parse_odso_ooxml(child)),
            "fieldMapData" if direct_field_maps.len() < MAX_MAIL_MERGE_FIELD_MAPS => {
                direct_field_maps.push(parse_field_map_ooxml(child));
            }
            _ => {}
        }
    }
    if !direct_field_maps.is_empty() {
        let odso = out.odso.get_or_insert_with(MailMergeOdso::default);
        let room = MAX_MAIL_MERGE_FIELD_MAPS.saturating_sub(odso.field_map_data.len());
        odso.field_map_data
            .extend(direct_field_maps.into_iter().take(room));
    }
    out
}

fn parse_odso_ooxml(odso_el: &OoxmlElement) -> MailMergeOdso {
    let mut odso = MailMergeOdso::default();
    for child in odso_el.children.iter().filter_map(OoxmlNode::as_element) {
        match child.local_name.as_ref() {
            "udl" => odso.udl = wml_attr_val(child, "val").map(str::to_owned),
            "table" => odso.table = wml_attr_val(child, "val").map(str::to_owned),
            "src" => odso.src_rel_id = rels_attr_id(child).map(str::to_owned),
            "colDelim" => {
                odso.col_delim =
                    wml_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "fHdr" => odso.first_row_header = Some(parse_wml_bool_val(wml_attr_val(child, "val"))),
            "fieldMapData" if odso.field_map_data.len() < MAX_MAIL_MERGE_FIELD_MAPS => {
                odso.field_map_data.push(parse_field_map_ooxml(child));
            }
            _ => {}
        }
    }
    odso
}

fn parse_field_map_ooxml(fm: &OoxmlElement) -> MailMergeFieldMapData {
    let mut out = MailMergeFieldMapData::default();
    for child in fm.children.iter().filter_map(OoxmlNode::as_element) {
        match child.local_name.as_ref() {
            "type" => out.map_type = wml_attr_val(child, "val").map(str::to_owned),
            "name" => out.canonical_name = wml_attr_val(child, "val").map(str::to_owned),
            "mappedName" => out.mapped_name = wml_attr_val(child, "val").map(str::to_owned),
            "column" => {
                out.column = wml_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "lid" => out.lid = wml_attr_val(child, "val").map(str::to_owned),
            "dynamicAddress" => {
                out.dynamic_address =
                    wml_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            _ => {}
        }
    }
    out
}

fn raw_attr_val<'a>(elem: &'a RawXmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

fn parse_mail_merge_raw(mm: &RawXmlElement) -> MailMergeSettings {
    let mut out = MailMergeSettings::default();
    let mut direct_field_maps = Vec::new();
    for child in mm.children.iter().filter_map(|n| match n {
        RawXmlNode::Element(e) => Some(e),
        RawXmlNode::Text(_) => None,
    }) {
        match child.local_name.as_ref() {
            "mainDocumentType" => {
                if let Some(v) = raw_attr_val(child, "val") {
                    out.main_document_type = MailMergeMainDocType::from_wml(v);
                }
            }
            "linkToQuery" => out.link_to_query = parse_wml_bool_val(raw_attr_val(child, "val")),
            "dataType" => {
                if let Some(v) = raw_attr_val(child, "val") {
                    out.data_type = MailMergeDataType::from_wml(v);
                }
            }
            "defaultSQL" => out.default_sql = parse_wml_bool_val(raw_attr_val(child, "val")),
            "doNotSuppressBlankLines" => {
                out.do_not_suppress_blank_lines = parse_wml_bool_val(raw_attr_val(child, "val"));
            }
            "destination" => {
                out.destination = raw_attr_val(child, "val").map(MailMergeDestination::from_wml);
            }
            "mailAsAttachment" => {
                out.mail_as_attachment = parse_wml_bool_val(raw_attr_val(child, "val"));
            }
            "viewMergedData" => {
                out.view_merged_data = parse_wml_bool_val(raw_attr_val(child, "val"));
            }
            "activeRecord" => {
                out.active_record =
                    raw_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "checkErrors" => {
                out.check_errors =
                    raw_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "connectString" => out.connect_string = raw_attr_val(child, "val").map(str::to_owned),
            "query" => out.query = raw_attr_val(child, "val").map(str::to_owned),
            "dataSource" => out.data_source_rel_id = raw_attr_val(child, "id").map(str::to_owned),
            "headerSource" => {
                out.header_source_rel_id = raw_attr_val(child, "id").map(str::to_owned);
            }
            "addressFieldName" => {
                out.address_field_name = raw_attr_val(child, "val").map(str::to_owned);
            }
            "mailSubject" => out.mail_subject = raw_attr_val(child, "val").map(str::to_owned),
            "odso" => out.odso = Some(parse_odso_raw(child)),
            "fieldMapData" if direct_field_maps.len() < MAX_MAIL_MERGE_FIELD_MAPS => {
                direct_field_maps.push(parse_field_map_raw(child));
            }
            _ => {}
        }
    }
    if !direct_field_maps.is_empty() {
        let odso = out.odso.get_or_insert_with(MailMergeOdso::default);
        let room = MAX_MAIL_MERGE_FIELD_MAPS.saturating_sub(odso.field_map_data.len());
        odso.field_map_data
            .extend(direct_field_maps.into_iter().take(room));
    }
    out
}

fn parse_odso_raw(odso_el: &RawXmlElement) -> MailMergeOdso {
    let mut odso = MailMergeOdso::default();
    for child in odso_el.children.iter().filter_map(|n| match n {
        RawXmlNode::Element(e) => Some(e),
        RawXmlNode::Text(_) => None,
    }) {
        match child.local_name.as_ref() {
            "udl" => odso.udl = raw_attr_val(child, "val").map(str::to_owned),
            "table" => odso.table = raw_attr_val(child, "val").map(str::to_owned),
            "src" => odso.src_rel_id = raw_attr_val(child, "id").map(str::to_owned),
            "colDelim" => {
                odso.col_delim =
                    raw_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "fHdr" => odso.first_row_header = Some(parse_wml_bool_val(raw_attr_val(child, "val"))),
            "fieldMapData" if odso.field_map_data.len() < MAX_MAIL_MERGE_FIELD_MAPS => {
                odso.field_map_data.push(parse_field_map_raw(child));
            }
            _ => {}
        }
    }
    odso
}

fn parse_field_map_raw(fm: &RawXmlElement) -> MailMergeFieldMapData {
    let mut out = MailMergeFieldMapData::default();
    for child in fm.children.iter().filter_map(|n| match n {
        RawXmlNode::Element(e) => Some(e),
        RawXmlNode::Text(_) => None,
    }) {
        match child.local_name.as_ref() {
            "type" => out.map_type = raw_attr_val(child, "val").map(str::to_owned),
            "name" => out.canonical_name = raw_attr_val(child, "val").map(str::to_owned),
            "mappedName" => out.mapped_name = raw_attr_val(child, "val").map(str::to_owned),
            "column" => {
                out.column = raw_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "lid" => out.lid = raw_attr_val(child, "val").map(str::to_owned),
            "dynamicAddress" => {
                out.dynamic_address =
                    raw_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            _ => {}
        }
    }
    out
}

fn wml_val_child(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    local_name: &str,
    val: &str,
) -> OoxmlNode {
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        local_name,
        vec![builder.attr("val", val)],
        Vec::new(),
    ))
}

fn wml_flag_child(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    local_name: &str,
) -> OoxmlNode {
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        local_name,
        Vec::new(),
        Vec::new(),
    ))
}

fn rels_id_child(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    local_name: &str,
    rel_id: &str,
) -> OoxmlNode {
    let attr = OoxmlAttribute::new(XmlNamespace::Rels, "id", Some(Arc::from("r")), rel_id);
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        local_name,
        vec![attr],
        Vec::new(),
    ))
}

fn build_mail_merge_element(settings: &MailMergeSettings) -> OoxmlElement {
    let builder = WmlBuilder::for_bindings(&[NamespaceBinding {
        prefix: "w".to_owned(),
        namespace: XmlNamespace::Wml,
    }]);
    let mut alloc = NodeIdAllocator::new();
    let mut children = Vec::new();
    children.push(wml_val_child(
        &builder,
        &mut alloc,
        "mainDocumentType",
        settings.main_document_type.as_wml(),
    ));
    if settings.link_to_query {
        children.push(wml_flag_child(&builder, &mut alloc, "linkToQuery"));
    }
    children.push(wml_val_child(
        &builder,
        &mut alloc,
        "dataType",
        settings.data_type.as_wml(),
    ));
    if settings.default_sql {
        children.push(wml_flag_child(&builder, &mut alloc, "defaultSQL"));
    }
    if settings.do_not_suppress_blank_lines {
        children.push(wml_flag_child(
            &builder,
            &mut alloc,
            "doNotSuppressBlankLines",
        ));
    }
    if let Some(dest) = &settings.destination {
        children.push(wml_val_child(
            &builder,
            &mut alloc,
            "destination",
            dest.as_wml(),
        ));
    }
    if settings.mail_as_attachment {
        children.push(wml_flag_child(&builder, &mut alloc, "mailAsAttachment"));
    }
    if settings.view_merged_data {
        children.push(wml_flag_child(&builder, &mut alloc, "viewMergedData"));
    }
    if let Some(active) = settings.active_record {
        children.push(wml_val_child(
            &builder,
            &mut alloc,
            "activeRecord",
            &active.to_string(),
        ));
    }
    if let Some(err_mode) = settings.check_errors {
        children.push(wml_val_child(
            &builder,
            &mut alloc,
            "checkErrors",
            &err_mode.to_string(),
        ));
    }
    if let Some(conn) = &settings.connect_string {
        children.push(wml_val_child(&builder, &mut alloc, "connectString", conn));
    }
    if let Some(q) = &settings.query {
        children.push(wml_val_child(&builder, &mut alloc, "query", q));
    }
    if let Some(rid) = &settings.data_source_rel_id {
        children.push(rels_id_child(&builder, &mut alloc, "dataSource", rid));
    }
    if let Some(rid) = &settings.header_source_rel_id {
        children.push(rels_id_child(&builder, &mut alloc, "headerSource", rid));
    }
    if let Some(afn) = &settings.address_field_name {
        children.push(wml_val_child(&builder, &mut alloc, "addressFieldName", afn));
    }
    if let Some(subj) = &settings.mail_subject {
        children.push(wml_val_child(&builder, &mut alloc, "mailSubject", subj));
    }
    if let Some(odso) = &settings.odso {
        children.push(build_odso_node(&builder, &mut alloc, odso));
    }
    Arc::try_unwrap(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        "mailMerge",
        Vec::new(),
        children,
    ))
    .expect("freshly built element has single Arc owner")
}

fn build_odso_node(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    odso: &MailMergeOdso,
) -> OoxmlNode {
    let mut children = Vec::new();
    if let Some(udl) = &odso.udl {
        children.push(wml_val_child(builder, alloc, "udl", udl));
    }
    if let Some(table) = &odso.table {
        children.push(wml_val_child(builder, alloc, "table", table));
    }
    if let Some(rid) = &odso.src_rel_id {
        children.push(rels_id_child(builder, alloc, "src", rid));
    }
    if let Some(delim) = odso.col_delim {
        children.push(wml_val_child(
            builder,
            alloc,
            "colDelim",
            &delim.to_string(),
        ));
    }
    if let Some(fhdr) = odso.first_row_header {
        children.push(wml_val_child(
            builder,
            alloc,
            "fHdr",
            if fhdr { "1" } else { "0" },
        ));
    }
    for fm in odso.field_map_data.iter().take(MAX_MAIL_MERGE_FIELD_MAPS) {
        let mut fm_children = Vec::new();
        if let Some(t) = &fm.map_type {
            fm_children.push(wml_val_child(builder, alloc, "type", t));
        }
        if let Some(name) = &fm.canonical_name {
            fm_children.push(wml_val_child(builder, alloc, "name", name));
        }
        if let Some(mapped) = &fm.mapped_name {
            fm_children.push(wml_val_child(builder, alloc, "mappedName", mapped));
        }
        if let Some(col) = fm.column {
            fm_children.push(wml_val_child(builder, alloc, "column", &col.to_string()));
        }
        if let Some(lid) = &fm.lid {
            fm_children.push(wml_val_child(builder, alloc, "lid", lid));
        }
        if let Some(dyn_addr) = fm.dynamic_address {
            fm_children.push(wml_val_child(
                builder,
                alloc,
                "dynamicAddress",
                &dyn_addr.to_string(),
            ));
        }
        children.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Generic,
            "fieldMapData",
            Vec::new(),
            fm_children,
        )));
    }
    OoxmlNode::Element(builder.elem(alloc.alloc(), NodeKind::Generic, "odso", Vec::new(), children))
}

/// Inserts, replaces, or removes `<w:mailMerge>` in `word/settings.xml` at `CT_Settings` schema position.
pub fn write_mail_merge_settings(
    pkg: &mut OoxmlPackage,
    settings: Option<&MailMergeSettings>,
) -> Result<SettingsEditOutcome, StoreError> {
    let elem = settings.map(build_mail_merge_element);
    upsert_settings_element(pkg, "mailMerge", elem)
}

/// Source kind of an explicit user-supplied Mail Merge dataset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MailMergeDataSourceKind {
    /// Delimited text (`CSV` / `TSV`).
    #[default]
    Csv,
    /// JSON array of flat objects.
    Json,
    /// Explicit caller-supplied in-memory table.
    InMemory,
}

/// Bounded tabular dataset used for offline Mail Merge preview and batch execution.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergeDataset {
    /// Column header names.
    pub headers: Vec<String>,
    /// Data rows (each normalized to `headers.len()`).
    pub rows: Vec<Vec<String>>,
    /// Origin dataset format kind.
    pub source_kind: MailMergeDataSourceKind,
}

impl MailMergeDataset {
    /// Constructs a validated, bounded dataset from explicit headers and rows.
    pub fn from_records(
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
        source_kind: MailMergeDataSourceKind,
        limits: &ResourceLimits,
    ) -> Result<Self, MailMergeError> {
        if headers.is_empty() {
            return Err(MailMergeError::InvalidData(
                "mail merge dataset requires at least one column header".to_owned(),
            ));
        }
        if headers.len() > MAX_MAIL_MERGE_COLS {
            return Err(MailMergeError::LimitExceeded(format!(
                "dataset column count {} exceeds maximum {MAX_MAIL_MERGE_COLS}",
                headers.len()
            )));
        }
        if rows.len() > MAX_MAIL_MERGE_ROWS {
            return Err(MailMergeError::LimitExceeded(format!(
                "dataset row count {} exceeds maximum {MAX_MAIL_MERGE_ROWS}",
                rows.len()
            )));
        }
        let max_chars = limits.max_text_chars.max(1);
        let max_mem = limits.max_memory_bytes.max(1024);
        let mut total_chars = 0usize;
        let mut total_bytes = 0usize;
        for header in &headers {
            validate_dataset_cell("header", header)?;
            total_chars = total_chars.saturating_add(header.chars().count());
            total_bytes = total_bytes.saturating_add(header.len());
        }
        let col_count = headers.len();
        let mut norm_rows = Vec::with_capacity(rows.len());
        for mut row in rows {
            if row.len() > MAX_MAIL_MERGE_COLS {
                return Err(MailMergeError::LimitExceeded(format!(
                    "row column count {} exceeds maximum {MAX_MAIL_MERGE_COLS}",
                    row.len()
                )));
            }
            for cell in &row {
                validate_dataset_cell("cell", cell)?;
                total_chars = total_chars.saturating_add(cell.chars().count());
                total_bytes = total_bytes.saturating_add(cell.len());
                if total_chars > max_chars || total_bytes > max_mem {
                    return Err(MailMergeError::LimitExceeded(
                        "dataset text exceeds configured ResourceLimits".to_owned(),
                    ));
                }
            }
            row.resize(col_count, String::new());
            norm_rows.push(row);
        }
        Ok(Self {
            headers,
            rows: norm_rows,
            source_kind,
        })
    }

    /// Parses a bounded RFC 4180 CSV/TSV byte slice into a [`MailMergeDataset`].
    ///
    /// When `delimiter` is `None`, auto-detects `,`, `;`, or `\t` from the header line.
    pub fn parse_csv(
        bytes: &[u8],
        delimiter: Option<char>,
        limits: &ResourceLimits,
    ) -> Result<Self, MailMergeError> {
        check_source_byte_budget(bytes.len(), limits)?;
        let raw_text = std::str::from_utf8(bytes).map_err(|_| {
            MailMergeError::InvalidData("CSV dataset must be valid UTF-8".to_owned())
        })?;
        let text = raw_text.strip_prefix('\u{FEFF}').unwrap_or(raw_text);
        let delim = delimiter.unwrap_or_else(|| detect_csv_delimiter(text));
        if !matches!(delim, ',' | ';' | '\t') {
            return Err(MailMergeError::InvalidData(format!(
                "unsupported CSV delimiter `{delim}`"
            )));
        }
        let mut parsed_rows = parse_rfc4180_rows(text, delim)?;
        if parsed_rows.is_empty() {
            return Err(MailMergeError::InvalidData(
                "CSV dataset has no header row".to_owned(),
            ));
        }
        let headers = parsed_rows.remove(0);
        Self::from_records(headers, parsed_rows, MailMergeDataSourceKind::Csv, limits)
    }

    /// Parses a bounded JSON array-of-objects byte slice into a [`MailMergeDataset`].
    pub fn parse_json(bytes: &[u8], limits: &ResourceLimits) -> Result<Self, MailMergeError> {
        check_source_byte_budget(bytes.len(), limits)?;
        let raw_text = std::str::from_utf8(bytes).map_err(|_| {
            MailMergeError::InvalidData("JSON dataset must be valid UTF-8".to_owned())
        })?;
        let text = raw_text.strip_prefix('\u{FEFF}').unwrap_or(raw_text);
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|err| MailMergeError::InvalidData(format!("invalid JSON dataset: {err}")))?;
        check_json_depth(&value, 0)?;
        let arr = value.as_array().ok_or_else(|| {
            MailMergeError::InvalidData(
                "JSON mail merge dataset must be a top-level array of objects".to_owned(),
            )
        })?;
        if arr.len() > MAX_MAIL_MERGE_ROWS {
            return Err(MailMergeError::LimitExceeded(format!(
                "JSON row count {} exceeds maximum {MAX_MAIL_MERGE_ROWS}",
                arr.len()
            )));
        }
        let mut headers = Vec::new();
        let mut seen_headers = BTreeSet::new();
        for item in arr {
            let obj = item.as_object().ok_or_else(|| {
                MailMergeError::InvalidData(
                    "every element of JSON mail merge array must be an object".to_owned(),
                )
            })?;
            let first_new = headers.len();
            for key in obj.keys() {
                if seen_headers.insert(key.clone()) {
                    if headers.len() >= MAX_MAIL_MERGE_COLS {
                        return Err(MailMergeError::LimitExceeded(format!(
                            "JSON column count exceeds maximum {MAX_MAIL_MERGE_COLS}"
                        )));
                    }
                    headers.push(key.clone());
                }
            }
            // A desktop dependency enables serde_json's preserve_order feature.
            // Keep earlier columns fixed and order each row's new fields consistently.
            headers[first_new..].sort_unstable();
        }
        if headers.is_empty() {
            return Err(MailMergeError::InvalidData(
                "JSON mail merge dataset has no columns".to_owned(),
            ));
        }
        let mut rows = Vec::with_capacity(arr.len());
        for item in arr {
            let obj = item.as_object().expect("checked object above");
            let mut row = Vec::with_capacity(headers.len());
            for col in &headers {
                let cell = match obj.get(col) {
                    None | Some(serde_json::Value::Null) => String::new(),
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(serde_json::Value::Bool(b)) => {
                        if *b { "true" } else { "false" }.to_owned()
                    }
                    Some(serde_json::Value::Number(n)) => n.to_string(),
                    Some(_) => {
                        return Err(MailMergeError::InvalidData(format!(
                            "nested array/object values are not supported for field `{col}`"
                        )));
                    }
                };
                row.push(cell);
            }
            rows.push(row);
        }
        Self::from_records(headers, rows, MailMergeDataSourceKind::Json, limits)
    }

    /// Converts row `row_idx` into a column-keyed map.
    #[must_use]
    pub fn row_map(&self, row_idx: usize) -> Option<BTreeMap<String, String>> {
        let row = self.rows.get(row_idx)?;
        let mut map = BTreeMap::new();
        for (idx, header) in self.headers.iter().enumerate() {
            let val = row.get(idx).cloned().unwrap_or_default();
            map.insert(header.clone(), val);
        }
        Some(map)
    }

    /// Collects up to `max_rows` record maps starting at `start_row` for bounded layout preview.
    #[must_use]
    pub fn preview_window(
        &self,
        start_row: usize,
        max_rows: usize,
    ) -> Vec<BTreeMap<String, String>> {
        let cap = max_rows.min(MAX_MAIL_MERGE_PREVIEW_WINDOW);
        let end = start_row.saturating_add(cap).min(self.rows.len());
        if start_row >= end {
            return Vec::new();
        }
        (start_row..end).filter_map(|i| self.row_map(i)).collect()
    }
}

fn check_source_byte_budget(len: usize, limits: &ResourceLimits) -> Result<(), MailMergeError> {
    let cap = limits.max_part_bytes.min(MAX_MAIL_MERGE_SOURCE_BYTES);
    if len > cap {
        return Err(MailMergeError::LimitExceeded(format!(
            "dataset size {len} bytes exceeds maximum {cap} bytes"
        )));
    }
    Ok(())
}

fn validate_dataset_cell(label: &str, text: &str) -> Result<(), MailMergeError> {
    if text.len() > MAX_MAIL_MERGE_CELL_BYTES {
        return Err(MailMergeError::LimitExceeded(format!(
            "dataset {label} exceeds maximum {MAX_MAIL_MERGE_CELL_BYTES} bytes"
        )));
    }
    if !is_valid_xml_text(text) {
        return Err(MailMergeError::InvalidData(format!(
            "dataset {label} contains invalid XML 1.0 characters"
        )));
    }
    Ok(())
}

fn check_json_depth(val: &serde_json::Value, depth: usize) -> Result<(), MailMergeError> {
    if depth > MAX_MAIL_MERGE_JSON_DEPTH {
        return Err(MailMergeError::LimitExceeded(format!(
            "JSON nesting depth exceeds maximum {MAX_MAIL_MERGE_JSON_DEPTH}"
        )));
    }
    match val {
        serde_json::Value::Array(items) => {
            for item in items {
                check_json_depth(item, depth + 1)?;
            }
        }
        serde_json::Value::Object(map) => {
            for v in map.values() {
                check_json_depth(v, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn detect_csv_delimiter(text: &str) -> char {
    let first_line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let mut in_quotes = false;
    let mut commas = 0usize;
    let mut semis = 0usize;
    let mut tabs = 0usize;
    for ch in first_line.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => commas += 1,
            ';' if !in_quotes => semis += 1,
            '\t' if !in_quotes => tabs += 1,
            _ => {}
        }
    }
    if tabs > commas && tabs >= semis {
        '\t'
    } else if semis > commas {
        ';'
    } else {
        ','
    }
}

fn parse_rfc4180_rows(text: &str, delim: char) -> Result<Vec<Vec<String>>, MailMergeError> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut in_quotes = false;
    let mut field_started = false;
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    push_csv_char(&mut cell, '"')?;
                } else {
                    in_quotes = false;
                }
            } else {
                push_csv_char(&mut cell, ch)?;
            }
            continue;
        }
        if ch == '"' && !field_started {
            in_quotes = true;
            field_started = true;
        } else if ch == delim {
            push_csv_cell(&mut current_row, &mut cell, &mut field_started)?;
        } else if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            if field_started || !current_row.is_empty() {
                push_csv_cell(&mut current_row, &mut cell, &mut field_started)?;
                push_csv_row(&mut rows, &mut current_row)?;
            }
        } else {
            field_started = true;
            push_csv_char(&mut cell, ch)?;
        }
    }
    if in_quotes {
        return Err(MailMergeError::InvalidData(
            "unterminated quoted CSV field".to_owned(),
        ));
    }
    if field_started || !current_row.is_empty() {
        push_csv_cell(&mut current_row, &mut cell, &mut field_started)?;
        push_csv_row(&mut rows, &mut current_row)?;
    }
    Ok(rows)
}

fn push_csv_char(cell: &mut String, ch: char) -> Result<(), MailMergeError> {
    if cell.len().saturating_add(ch.len_utf8()) > MAX_MAIL_MERGE_CELL_BYTES {
        return Err(MailMergeError::LimitExceeded(format!(
            "CSV cell exceeds maximum {MAX_MAIL_MERGE_CELL_BYTES} bytes"
        )));
    }
    cell.push(ch);
    Ok(())
}

fn push_csv_cell(
    row: &mut Vec<String>,
    cell: &mut String,
    field_started: &mut bool,
) -> Result<(), MailMergeError> {
    if row.len() >= MAX_MAIL_MERGE_COLS {
        return Err(MailMergeError::LimitExceeded(format!(
            "CSV column count exceeds maximum {MAX_MAIL_MERGE_COLS}"
        )));
    }
    row.push(std::mem::take(cell));
    *field_started = false;
    Ok(())
}

fn push_csv_row(rows: &mut Vec<Vec<String>>, row: &mut Vec<String>) -> Result<(), MailMergeError> {
    if rows.len() > MAX_MAIL_MERGE_ROWS {
        return Err(MailMergeError::LimitExceeded(format!(
            "CSV row count exceeds maximum {MAX_MAIL_MERGE_ROWS}"
        )));
    }
    rows.push(std::mem::take(row));
    Ok(())
}

/// Parsed arguments for `MERGEFIELD`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MergeFieldArgs {
    /// Target column or mapped field name.
    pub field_name: String,
    /// Optional prefix text emitted only when the field value is non-empty (`\b`).
    pub before: Option<String>,
    /// Optional suffix text emitted only when the field value is non-empty (`\f`).
    pub after: Option<String>,
    /// Mapped field lookup priority flag (`\m`).
    pub mapped: bool,
    /// Vertical formatting / newline preservation flag (`\v`).
    pub vertical_formatting: bool,
}

/// Parsed arguments for `ADDRESSBLOCK`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AddressBlockArgs {
    /// Country inclusion mode (`\c`: 0 = omit, 1 = include, 2 = include if different from `\e`).
    pub country_inclusion: u8,
    /// Sender country/region compared when `\d` or `\c 2` is active (`\e`).
    pub excluded_country: Option<String>,
    /// Omit country/region if it matches `\e` (`\d`).
    pub omit_country_if_same: bool,
    /// Optional custom template (`\f`) containing `<<Field Name>>` placeholders.
    pub format: Option<String>,
    /// Optional language identifier (`\l`).
    pub lang_id: Option<String>,
}

/// Parsed arguments for `GREETINGLINE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GreetingLineArgs {
    /// Optional custom template (`\f`) containing `<<Field Name>>` placeholders.
    pub format: Option<String>,
    /// Fallback greeting emitted when recipient name parts are all empty (`\e`).
    pub fallback: String,
    /// Optional language identifier (`\l`).
    pub lang_id: Option<String>,
}

impl Default for GreetingLineArgs {
    fn default() -> Self {
        Self {
            format: None,
            fallback: "Dear Sir or Madam,".to_owned(),
            lang_id: None,
        }
    }
}

/// Looks up `name` in `record` using `<w:fieldMapData>` mappings and case-insensitive column matching.
#[must_use]
pub fn resolve_merge_field_in_record(
    record: &BTreeMap<String, String>,
    field_map: &[MailMergeFieldMapData],
    name: &str,
    prefer_mapped: bool,
) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    if prefer_mapped
        && let Some(mapped_col) = lookup_mapped_column(field_map, trimmed)
        && let Some(val) = lookup_record_column(record, mapped_col)
    {
        return Some(val.to_owned());
    }
    if let Some(val) = lookup_record_column(record, trimmed) {
        return Some(val.to_owned());
    }
    if !prefer_mapped
        && let Some(mapped_col) = lookup_mapped_column(field_map, trimmed)
        && let Some(val) = lookup_record_column(record, mapped_col)
    {
        return Some(val.to_owned());
    }
    // Check common canonical aliases (e.g. "FirstName" vs "First Name")
    let compact = compact_ascii_alnum(trimmed);
    for fm in field_map {
        if let Some(canon) = fm.canonical_name.as_deref()
            && compact_ascii_alnum(canon) == compact
            && let Some(mapped) = fm.mapped_name.as_deref()
            && let Some(val) = lookup_record_column(record, mapped)
        {
            return Some(val.to_owned());
        }
    }
    record
        .iter()
        .find(|(k, _)| compact_ascii_alnum(k) == compact)
        .map(|(_, v)| v.clone())
}

fn lookup_mapped_column<'a>(
    field_map: &'a [MailMergeFieldMapData],
    canonical: &str,
) -> Option<&'a str> {
    field_map
        .iter()
        .find(|fm| {
            fm.canonical_name
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case(canonical))
        })
        .and_then(|fm| fm.mapped_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn lookup_record_column<'a>(record: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    if let Some(v) = record.get(name) {
        return Some(v.as_str());
    }
    record
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn compact_ascii_alnum(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Applies `\b` (before) and `\f` (after) affixes ONLY when `value` is non-empty.
///
/// When `vertical_formatting` (`\v`) is `false`, line breaks inside `value` are collapsed to spaces.
#[must_use]
pub fn format_merge_field_with_affixes(
    value: &str,
    before: Option<&str>,
    after: Option<&str>,
    vertical_formatting: bool,
) -> String {
    let normalized = if vertical_formatting {
        value.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        value
            .replace("\r\n", " ")
            .replace(['\r', '\n'], " ")
    };
    if normalized.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    if let Some(b) = before {
        out.push_str(b);
    }
    out.push_str(&normalized);
    if let Some(a) = after {
        out.push_str(a);
    }
    out
}

fn resolve_canonical_part(
    record: &BTreeMap<String, String>,
    field_map: &[MailMergeFieldMapData],
    canonical: &str,
) -> String {
    resolve_merge_field_in_record(record, field_map, canonical, true)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn render_placeholder_template(
    template: &str,
    record: &BTreeMap<String, String>,
    field_map: &[MailMergeFieldMapData],
) -> String {
    let mut out = String::new();
    let mut rest = template.replace("\r\n", "\n").replace('\r', "\n");
    while let Some(start) = rest.find("<<") {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + 2..];
        if let Some(end) = after_start.find(">>") {
            let key = after_start[..end].trim();
            let mapped = canonical_alias_from_placeholder(key);
            if let Some(val) = resolve_merge_field_in_record(record, field_map, mapped, true) {
                out.push_str(val.trim());
            }
            rest = after_start[end + 2..].to_owned();
        } else {
            out.push_str("<<");
            rest = after_start.to_owned();
        }
    }
    out.push_str(&rest);
    out.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn canonical_alias_from_placeholder(token: &str) -> &str {
    match token.trim() {
        "_TITLE0_" => "Courtesy Title",
        "_FIRST0_" => "First Name",
        "_MIDDLE0_" => "Middle Name",
        "_LAST0_" => "Last Name",
        "_SUFFIX0_" => "Suffix",
        "_COMPANY_" => "Company",
        "_STREET1_" => "Address 1",
        "_STREET2_" => "Address 2",
        "_CITY_" => "City",
        "_STATE_" => "State",
        "_POSTAL_" => "Postal Code",
        "_COUNTRY_" => "Country or Region",
        other => other,
    }
}

/// Assembles a canonical postal address block from `record` and `<w:fieldMapData>`, omitting blank lines.
#[must_use]
pub fn assemble_address_block(
    record: &BTreeMap<String, String>,
    field_map: &[MailMergeFieldMapData],
    args: &AddressBlockArgs,
) -> String {
    if let Some(fmt) = args.format.as_deref().filter(|s| !s.trim().is_empty()) {
        return render_placeholder_template(fmt, record, field_map);
    }
    let mut lines = Vec::new();
    let name_parts: Vec<String> = [
        "Courtesy Title",
        "First Name",
        "Middle Name",
        "Last Name",
        "Suffix",
    ]
    .into_iter()
    .map(|k| resolve_canonical_part(record, field_map, k))
    .filter(|v| !v.is_empty())
    .collect();
    if !name_parts.is_empty() {
        lines.push(name_parts.join(" "));
    }
    let company = resolve_canonical_part(record, field_map, "Company");
    if !company.is_empty() {
        lines.push(company);
    }
    for street_key in ["Address 1", "Address 2"] {
        let street = resolve_canonical_part(record, field_map, street_key);
        if !street.is_empty() {
            lines.push(street);
        }
    }
    let city = resolve_canonical_part(record, field_map, "City");
    let state = resolve_canonical_part(record, field_map, "State");
    let postal = resolve_canonical_part(record, field_map, "Postal Code");
    let mut city_line = String::new();
    if !city.is_empty() {
        city_line.push_str(&city);
    }
    let state_postal = [state, postal]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !state_postal.is_empty() {
        if !city_line.is_empty() {
            city_line.push_str(", ");
        }
        city_line.push_str(&state_postal);
    }
    if !city_line.is_empty() {
        lines.push(city_line);
    }
    let country = resolve_canonical_part(record, field_map, "Country or Region");
    let omit_country = args.country_inclusion == 0
        || (!country.is_empty()
            && (args.omit_country_if_same || args.country_inclusion == 2)
            && args
                .excluded_country
                .as_deref()
                .is_some_and(|ex| ex.trim().eq_ignore_ascii_case(&country)));
    if !country.is_empty() && !omit_country {
        lines.push(country);
    }
    lines.join("\n")
}

/// Assembles a greeting line from `record` and `<w:fieldMapData>`, using `\e` fallback when empty.
#[must_use]
pub fn assemble_greeting_line(
    record: &BTreeMap<String, String>,
    field_map: &[MailMergeFieldMapData],
    args: &GreetingLineArgs,
) -> String {
    let name_parts: Vec<String> = ["Courtesy Title", "First Name", "Last Name"]
        .into_iter()
        .map(|k| resolve_canonical_part(record, field_map, k))
        .filter(|v| !v.is_empty())
        .collect();
    if name_parts.is_empty() {
        return args.fallback.clone();
    }
    if let Some(fmt) = args.format.as_deref().filter(|s| !s.trim().is_empty()) {
        let rendered = render_placeholder_template(fmt, record, field_map);
        if !rendered.is_empty() {
            return rendered;
        }
        return args.fallback.clone();
    }
    format!("Dear {},", name_parts.join(" "))
}

/// Evaluates an OOXML comparison condition (`=`, `==`, `<>`, `!=`, `<`, `<=`, `>`, `>=`)
/// identically for `IF`, `COMPARE`, `NEXTIF`, and `SKIPIF`.
#[must_use]
pub fn eval_mail_merge_compare(lhs: &str, op: &str, rhs: &str) -> Option<bool> {
    let a = lhs.trim();
    let b = rhs.trim();
    if let (Ok(na), Ok(nb)) = (a.parse::<f64>(), b.parse::<f64>())
        && na.is_finite()
        && nb.is_finite()
    {
        return Some(match op {
            "=" | "==" => (na - nb).abs() < 1e-12,
            "<>" | "!=" => (na - nb).abs() >= 1e-12,
            "<" => na < nb,
            "<=" => na <= nb,
            ">" => na > nb,
            ">=" => na >= nb,
            _ => return None,
        });
    }
    Some(match op {
        "=" | "==" => a == b,
        "<>" | "!=" => a != b,
        "<" => a < b,
        "<=" => a <= b,
        ">" => a > b,
        ">=" => a >= b,
        _ => return None,
    })
}

/// Batch execution options for Mail Merge `.docx` materialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MailMergeBatchOptions {
    /// Optional cap on the number of dataset records processed (still capped by `MAX_MAIL_MERGE_ROWS`).
    pub max_records: Option<usize>,
}

/// One materialized output record from separate-document Mail Merge execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailMergeRecordArtifact {
    /// 1-based source record number (`MERGEREC`).
    pub record_number: u32,
    /// 1-based sequential non-skipped output number (`MERGESEQ`).
    pub merge_seq: u32,
    /// Validated OOXML `.docx` ZIP bytes with `<w:mailMerge>` stripped.
    pub docx_bytes: Vec<u8>,
}

/// Result returned by [`materialize_mail_merge_single_docx`].
#[derive(Debug, Clone)]
pub struct MailMergeSingleDocxResult {
    /// Number of dataset rows inspected.
    pub total_records: usize,
    /// Number of non-skipped output records merged.
    pub merged_records: usize,
    /// Number of records skipped by `SKIPIF`.
    pub skipped_records: usize,
    /// Materialized stitched package with `<w:mailMerge>` stripped.
    pub package: OoxmlPackage,
    /// Deterministic `.docx` ZIP bytes.
    pub docx_bytes: Vec<u8>,
}

/// Result returned by [`materialize_mail_merge_separate_docx`].
#[derive(Debug, Clone)]
pub struct MailMergeSeparateDocxResult {
    /// Number of dataset rows inspected.
    pub total_records: usize,
    /// Number of non-skipped output records emitted.
    pub merged_records: usize,
    /// Number of records skipped by `SKIPIF`.
    pub skipped_records: usize,
    /// Per-record materialized `.docx` artifacts.
    pub records: Vec<MailMergeRecordArtifact>,
    /// Per-record `(record_number, merge_seq, OoxmlPackage)` values for downstream PDF export.
    pub packages: Vec<(u32, u32, OoxmlPackage)>,
}

#[derive(Debug, Clone)]
struct MaterializedRecordOutcome {
    record_number: u32,
    merge_seq: u32,
    consumed_records: usize,
    skipped: bool,
    package: OoxmlPackage,
}

#[derive(Debug, Clone, Default)]
struct BatchEvalRuntime {
    record_offset: usize,
    skipped: bool,
}

struct BatchRecordCtx<'a> {
    base_record_index: usize,
    merge_seq: u32,
    dataset: &'a MailMergeDataset,
    field_map: &'a [MailMergeFieldMapData],
    runtime: BatchEvalRuntime,
}

impl<'a> BatchRecordCtx<'a> {
    fn current_record(&self) -> Option<BTreeMap<String, String>> {
        self.dataset
            .row_map(self.base_record_index.saturating_add(self.runtime.record_offset))
    }

    fn current_record_number(&self) -> u32 {
        u32::try_from(
            self.base_record_index
                .saturating_add(self.runtime.record_offset)
                .saturating_add(1),
        )
        .unwrap_or(u32::MAX)
    }
}

/// Materializes all non-skipped records into one stitched `.docx` package separated by Next Page
/// section breaks, stripping `<w:mailMerge>` from `word/settings.xml`.
pub fn materialize_mail_merge_single_docx(
    template: &OoxmlPackage,
    dataset: &MailMergeDataset,
    opts: &MailMergeBatchOptions,
) -> Result<MailMergeSingleDocxResult, MailMergeError> {
    let (total_records, skipped_records, outcomes) = run_batch_records(template, dataset, opts)?;
    let merged_records = outcomes.len();
    let mut out_pkg = template.clone();
    write_mail_merge_settings(&mut out_pkg, None)?;

    if outcomes.is_empty() {
        let builder = WmlBuilder::for_part(out_pkg.main_part());
        let mut alloc = NodeIdAllocator::from_part(out_pkg.main_part());
        let mut main = out_pkg.main_part().clone();
        if let Some(body) = main
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body") || e.local_name.as_ref() == "body")
        {
            let sect = body
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("sectPr") || e.local_name.as_ref() == "sectPr")
                .map(|s| OoxmlNode::Element(clone_elem_fresh(s, &mut alloc, 0)));
            let empty_p = OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Paragraph,
                "p",
                Vec::new(),
                Vec::new(),
            ));
            let mut new_body_children = vec![empty_p];
            if let Some(s) = sect {
                new_body_children.push(s);
            }
            main = replace_body_children(&main, new_body_children, &mut alloc);
            ensure_part(&mut out_pkg, main)?;
        }
        validate_package_invariants(&out_pkg)?;
        let docx_bytes = out_pkg.to_bytes()?;
        return Ok(MailMergeSingleDocxResult {
            total_records,
            merged_records: 0,
            skipped_records,
            package: out_pkg,
            docx_bytes,
        });
    }

    let first_pkg = &outcomes[0].package;
    out_pkg = first_pkg.clone();
    write_mail_merge_settings(&mut out_pkg, None)?;

    if outcomes.len() > 1 {
        let mut alloc = NodeIdAllocator::from_part(out_pkg.main_part());
        let mut next_bm_id = max_bookmark_id_in_part(out_pkg.main_part()).saturating_add(1);
        let mut combined_blocks: Vec<OoxmlNode> = Vec::new();
        let mut final_sect_pr: Option<Arc<OoxmlElement>> = None;

        for (idx, rec_out) in outcomes.iter().enumerate() {
            let is_last = idx + 1 == outcomes.len();
            let (mut blocks, rec_sect) = split_body_blocks_and_sect_pr(rec_out.package.main_part());
            if idx > 0 {
                blocks = blocks
                    .into_iter()
                    .map(|n| clone_node_fresh_and_remap(&n, &mut alloc, &mut next_bm_id, 0))
                    .collect();
            }
            let sect_cloned = rec_sect.map(|s| clone_elem_fresh(&s, &mut alloc, 0));
            let remapped_sect = if idx > 0 {
                match sect_cloned {
                    Some(s) => Some(clone_section_hf_parts_if_needed(
                        &mut out_pkg,
                        &rec_out.package,
                        &s,
                        rec_out.merge_seq,
                    )?),
                    None => None,
                }
            } else {
                sect_cloned
            };

            if combined_blocks.len().saturating_add(blocks.len()) > MAX_MATERIALIZED_BODY_BLOCKS {
                return Err(MailMergeError::LimitExceeded(format!(
                    "merged document exceeds maximum {MAX_MATERIALIZED_BODY_BLOCKS} body blocks"
                )));
            }
            combined_blocks.extend(blocks);
            if is_last {
                final_sect_pr = remapped_sect;
            } else {
                let break_p = build_section_break_paragraph(
                    out_pkg.main_part(),
                    remapped_sect.as_deref(),
                    &mut alloc,
                );
                combined_blocks.push(break_p);
            }
        }
        if let Some(sect) = final_sect_pr {
            combined_blocks.push(OoxmlNode::Element(sect));
        }
        let updated_main = replace_body_children(out_pkg.main_part(), combined_blocks, &mut alloc);
        ensure_part(&mut out_pkg, updated_main)?;
    }

    validate_package_invariants(&out_pkg)?;
    let docx_bytes = out_pkg.to_bytes()?;
    Ok(MailMergeSingleDocxResult {
        total_records,
        merged_records,
        skipped_records,
        package: out_pkg,
        docx_bytes,
    })
}

/// Materializes each non-skipped record into its own standalone `.docx` package with
/// `<w:mailMerge>` stripped from `word/settings.xml`.
pub fn materialize_mail_merge_separate_docx(
    template: &OoxmlPackage,
    dataset: &MailMergeDataset,
    opts: &MailMergeBatchOptions,
) -> Result<MailMergeSeparateDocxResult, MailMergeError> {
    let (total_records, skipped_records, outcomes) = run_batch_records(template, dataset, opts)?;
    let mut records = Vec::with_capacity(outcomes.len());
    let mut packages = Vec::with_capacity(outcomes.len());
    for outcome in outcomes {
        let mut pkg = outcome.package;
        write_mail_merge_settings(&mut pkg, None)?;
        validate_package_invariants(&pkg)?;
        let docx_bytes = pkg.to_bytes()?;
        records.push(MailMergeRecordArtifact {
            record_number: outcome.record_number,
            merge_seq: outcome.merge_seq,
            docx_bytes,
        });
        packages.push((outcome.record_number, outcome.merge_seq, pkg));
    }
    Ok(MailMergeSeparateDocxResult {
        total_records,
        merged_records: records.len(),
        skipped_records,
        records,
        packages,
    })
}

fn run_batch_records(
    template: &OoxmlPackage,
    dataset: &MailMergeDataset,
    opts: &MailMergeBatchOptions,
) -> Result<(usize, usize, Vec<MaterializedRecordOutcome>), MailMergeError> {
    let settings = read_mail_merge_settings(template).unwrap_or_default();
    let field_map = settings.field_maps().to_vec();
    let cap = opts
        .max_records
        .unwrap_or(dataset.rows.len())
        .min(dataset.rows.len())
        .min(MAX_MAIL_MERGE_ROWS);

    let mut outcomes = Vec::new();
    let mut skipped_records = 0usize;
    let mut merge_seq = 0u32;
    let mut row_idx = 0usize;

    while row_idx < cap {
        let candidate_seq = merge_seq.saturating_add(1);
        let outcome = materialize_single_record_package(
            template,
            dataset,
            &field_map,
            row_idx,
            candidate_seq,
        )?;
        let step = outcome.consumed_records.max(1);
        if outcome.skipped {
            skipped_records = skipped_records.saturating_add(1);
        } else {
            merge_seq = candidate_seq;
            outcomes.push(outcome);
        }
        row_idx = row_idx.saturating_add(step);
    }
    Ok((cap, skipped_records, outcomes))
}

fn materialize_single_record_package(
    template: &OoxmlPackage,
    dataset: &MailMergeDataset,
    field_map: &[MailMergeFieldMapData],
    base_record_index: usize,
    merge_seq: u32,
) -> Result<MaterializedRecordOutcome, MailMergeError> {
    let mut pkg = template.clone();
    let mut ctx = BatchRecordCtx {
        base_record_index,
        merge_seq,
        dataset,
        field_map,
        runtime: BatchEvalRuntime::default(),
    };
    let story_part_ids = collect_merge_target_part_ids(&pkg);
    for pid in story_part_ids {
        if let Some(part) = pkg.part(&pid).cloned() {
            let updated = materialize_part(&part, &mut ctx)?;
            ensure_part(&mut pkg, updated)?;
        }
        if ctx.runtime.skipped {
            break;
        }
    }
    let record_number = u32::try_from(base_record_index.saturating_add(1)).unwrap_or(u32::MAX);
    let consumed_records = ctx.runtime.record_offset.saturating_add(1);
    Ok(MaterializedRecordOutcome {
        record_number,
        merge_seq,
        consumed_records,
        skipped: ctx.runtime.skipped,
        package: pkg,
    })
}

fn collect_merge_target_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    let mut ids = vec![pkg.main_part_id().clone()];
    for rel in pkg.relationships().for_owner(Some(pkg.main_part_id())) {
        if rel.target_mode == TargetMode::Internal
            && matches!(
                rel.rel_type.as_str(),
                REL_TYPE_HEADER | REL_TYPE_FOOTER
            )
            && let Some(target) = &rel.resolved_target
            && !ids.contains(target)
        {
            ids.push(target.clone());
        }
    }
    ids
}

fn materialize_part(
    part: &OoxmlPart,
    ctx: &mut BatchRecordCtx<'_>,
) -> Result<OoxmlPart, MailMergeError> {
    let builder = WmlBuilder::for_part(part);
    let mut alloc = NodeIdAllocator::from_part(part);
    let new_root = materialize_element(&part.root, &builder, &mut alloc, ctx, 0)?;
    let mut warnings = WarningCollector::new(16);
    build_ooxml_part(
        part.part_id.clone(),
        part.content_type.clone(),
        &to_raw_element(&new_root, 0)?,
        &mut warnings,
    )
    .or_else(|_| {
        Ok(OoxmlPart {
            part_id: part.part_id.clone(),
            content_type: part.content_type.clone(),
            root: new_root,
        })
    })
}

fn to_raw_element(elem: &OoxmlElement, depth: usize) -> Result<RawXmlElement, MailMergeError> {
    if depth > MAX_MAIL_MERGE_XML_DEPTH {
        return Err(MailMergeError::LimitExceeded(
            "XML nesting depth exceeded during mail merge materialization".to_owned(),
        ));
    }
    let mut children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Element(e) => {
                children.push(RawXmlNode::Element(to_raw_element(e, depth + 1)?));
            }
            OoxmlNode::Text(t) => {
                children.push(RawXmlNode::Text(t.value.clone()));
            }
        }
    }
    Ok(RawXmlElement {
        namespace: elem.namespace.clone(),
        prefix: elem.prefix().map(Arc::from),
        local_name: Arc::clone(&elem.local_name),
        namespace_bindings: elem.namespace_bindings().to_vec(),
        attributes: elem
            .attributes
            .iter()
            .map(|a| crate::xml::RawXmlAttr {
                namespace: a.namespace.clone(),
                prefix: a.prefix.clone(),
                local_name: Arc::clone(&a.local_name),
                value: a.value.clone(),
            })
            .collect(),
        children,
    })
}

fn materialize_element(
    elem: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    ctx: &mut BatchRecordCtx<'_>,
    depth: usize,
) -> Result<Arc<OoxmlElement>, MailMergeError> {
    if depth > MAX_MAIL_MERGE_XML_DEPTH {
        return Err(MailMergeError::LimitExceeded(
            "XML nesting depth exceeded during mail merge materialization".to_owned(),
        ));
    }
    if elem.is_wml("p") || elem.kind == NodeKind::Paragraph {
        return materialize_paragraph(elem, builder, alloc, ctx, depth);
    }
    let mut new_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        if ctx.runtime.skipped {
            break;
        }
        match child {
            OoxmlNode::Element(ce) => {
                new_children.push(OoxmlNode::Element(materialize_element(
                    ce,
                    builder,
                    alloc,
                    ctx,
                    depth + 1,
                )?));
            }
            OoxmlNode::Text(t) => {
                new_children.push(OoxmlNode::Text(Arc::new(OoxmlText {
                    id: alloc.alloc(),
                    value: t.value.clone(),
                })));
            }
        }
    }
    Ok(Arc::new(OoxmlElement {
        id: elem.id,
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: elem.attributes.clone(),
        children: new_children.into_boxed_slice(),
    }))
}

fn materialize_paragraph(
    para: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    ctx: &mut BatchRecordCtx<'_>,
    depth: usize,
) -> Result<Arc<OoxmlElement>, MailMergeError> {
    let mut out_children = Vec::with_capacity(para.children.len());
    let children = &para.children;
    let mut i = 0usize;
    while i < children.len() {
        if ctx.runtime.skipped {
            break;
        }
        let Some(ce) = children[i].as_element() else {
            out_children.push(children[i].clone());
            i += 1;
            continue;
        };
        if ce.is_wml("fldSimple") {
            let instr = wml_attr_val(ce, "instr").unwrap_or("");
            if is_mail_merge_field_instr(instr) {
                let sample_rpr = find_first_run_rpr(ce);
                let text = evaluate_batch_field_instr(instr, ctx);
                if let Some(val) = text {
                    append_materialized_runs(&val, sample_rpr.as_deref(), builder, alloc, &mut out_children);
                }
                i += 1;
                continue;
            }
        }
        if run_has_fld_char_begin(ce)
            && let Some(end_idx) = find_matching_fld_end(children, i)
            && let Some(replacement) =
                try_materialize_complex_field(&children[i..=end_idx], builder, alloc, ctx, depth)?
        {
            out_children.extend(replacement);
            i = end_idx + 1;
            continue;
        }
        out_children.push(OoxmlNode::Element(materialize_element(
            ce,
            builder,
            alloc,
            ctx,
            depth + 1,
        )?));
        i += 1;
    }
    Ok(para.with_children(out_children))
}

#[derive(Debug, Clone)]
enum InstrPiece {
    Text(String),
    NestedSpan(Vec<OoxmlNode>),
}

fn try_materialize_complex_field(
    span: &[OoxmlNode],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    ctx: &mut BatchRecordCtx<'_>,
    _depth: usize,
) -> Result<Option<Vec<OoxmlNode>>, MailMergeError> {
    let mut instr_pieces: Vec<InstrPiece> = Vec::new();
    let mut seen_separate = false;
    let mut has_nested_mm_simple = false;
    let mut sample_rpr: Option<Arc<OoxmlElement>> = None;
    let mut first_instr_rpr: Option<Arc<OoxmlElement>> = None;
    let mut idx = 1usize;
    let mut field_depth = 1usize;

    while idx < span.len() {
        let Some(el) = span[idx].as_element() else {
            idx += 1;
            continue;
        };
        if el.is_wml("r") || el.kind == NodeKind::Run {
            if let Some(fc) = find_fld_char_type(el) {
                match fc {
                    "begin" => {
                        if !seen_separate && let Some(nested_end) = find_matching_fld_end(span, idx)
                        {
                            instr_pieces.push(InstrPiece::NestedSpan(span[idx..=nested_end].to_vec()));
                            idx = nested_end + 1;
                            continue;
                        }
                        field_depth += 1;
                    }
                    "separate" if field_depth == 1 => {
                        seen_separate = true;
                        idx += 1;
                        continue;
                    }
                    "end" => {
                        field_depth = field_depth.saturating_sub(1);
                        if field_depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if seen_separate {
                if sample_rpr.is_none() {
                    sample_rpr = extract_run_rpr(el);
                }
            } else {
                if first_instr_rpr.is_none() {
                    first_instr_rpr = extract_run_rpr(el);
                }
                for child in el.children.iter().filter_map(OoxmlNode::as_element) {
                    if child.is_wml("instrText") {
                        let txt = collect_element_text(child);
                        instr_pieces.push(InstrPiece::Text(txt));
                    }
                }
            }
        } else if !seen_separate && el.is_wml("fldSimple") {
            let sub_instr = wml_attr_val(el, "instr").unwrap_or("");
            if is_mail_merge_field_instr(sub_instr) {
                has_nested_mm_simple = true;
                let eval = evaluate_batch_field_instr(sub_instr, ctx).unwrap_or_default();
                instr_pieces.push(InstrPiece::Text(eval));
            } else {
                instr_pieces.push(InstrPiece::Text(collect_element_text(el)));
            }
        }
        idx += 1;
    }

    let raw_head = instr_pieces
        .iter()
        .filter_map(|p| match p {
            InstrPiece::Text(t) => Some(t.as_str()),
            InstrPiece::NestedSpan(_) => None,
        })
        .collect::<String>();
    let head_kw = raw_head
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();

    let is_mm_direct = is_mail_merge_keyword(&head_kw);
    let has_nested_mm = has_nested_mm_simple
        || instr_pieces
            .iter()
            .any(|p| matches!(p, InstrPiece::NestedSpan(sub) if span_contains_mail_merge_field(sub, 0)));
    if !is_mm_direct && !(head_kw == "IF" && has_nested_mm) {
        return Ok(None);
    }

    let rpr = sample_rpr.or(first_instr_rpr);
    let mut out = Vec::new();
    if matches!(head_kw.as_str(), "IF" | "NEXTIF" | "SKIPIF") && has_nested_mm {
        if let Some(val) = evaluate_conditional_with_nested(&head_kw, &instr_pieces, ctx)? {
            append_materialized_runs(&val, rpr.as_deref(), builder, alloc, &mut out);
        }
        return Ok(Some(out));
    }

    let full_instr = resolve_instr_pieces(&instr_pieces, ctx);
    if let Some(val) = evaluate_batch_field_instr(&full_instr, ctx) {
        append_materialized_runs(&val, rpr.as_deref(), builder, alloc, &mut out);
    }
    Ok(Some(out))
}

fn resolve_instr_pieces(pieces: &[InstrPiece], ctx: &mut BatchRecordCtx<'_>) -> String {
    let mut out = String::new();
    for piece in pieces {
        match piece {
            InstrPiece::Text(t) => out.push_str(t),
            InstrPiece::NestedSpan(sub) => {
                if let Some(sub_instr) = extract_complex_field_instr_text(sub)
                    && let Some(val) = evaluate_batch_field_instr(&sub_instr, ctx)
                {
                    out.push_str(&val);
                }
            }
        }
        if out.len() >= MAX_INSTR_LEN {
            break;
        }
    }
    out
}

fn span_contains_mail_merge_field(span: &[OoxmlNode], depth: usize) -> bool {
    if depth >= MAX_MAIL_MERGE_XML_DEPTH {
        return false;
    }
    if let Some(sub_instr) = extract_complex_field_instr_text(span)
        && is_mail_merge_field_instr(&sub_instr)
    {
        return true;
    }
    let mut idx = 1usize;
    while idx < span.len() {
        let Some(el) = span[idx].as_element() else {
            idx += 1;
            continue;
        };
        if (el.is_wml("r") || el.kind == NodeKind::Run)
            && find_fld_char_type(el) == Some("begin")
            && let Some(nested_end) = find_matching_fld_end(span, idx)
        {
            if span_contains_mail_merge_field(&span[idx..=nested_end], depth + 1) {
                return true;
            }
            idx = nested_end + 1;
            continue;
        }
        if el.is_wml("fldSimple")
            && let Some(sub_instr) = wml_attr_val(el, "instr")
            && is_mail_merge_field_instr(sub_instr)
        {
            return true;
        }
        idx += 1;
    }
    false
}

fn evaluate_conditional_with_nested(
    kw: &str,
    pieces: &[InstrPiece],
    ctx: &mut BatchRecordCtx<'_>,
) -> Result<Option<String>, MailMergeError> {
    let tokens = tokenize_cond_pieces(pieces)?;
    // Skip leading keyword token ("IF" / "NEXTIF" / "SKIPIF") and gather general switches.
    let mut pos = Vec::new();
    let mut switch_args = Vec::new();
    let mut idx = 1usize;
    while idx < tokens.len() {
        let tok = &tokens[idx];
        if !tok.was_quoted
            && tok.parts.len() == 1
            && let CondPart::Lit(ref s) = tok.parts[0]
            && s.starts_with('\\')
        {
            let lower = s.to_ascii_lowercase();
            switch_args.push(s.clone());
            if matches!(lower.as_str(), "\\*" | "\\#" | "\\@") {
                if let Some(arg_tok) = tokens.get(idx + 1) {
                    switch_args.push(eval_cond_token(arg_tok, ctx));
                }
                idx += 2;
            } else {
                idx += 1;
            }
            continue;
        }
        pos.push(tok);
        idx += 1;
    }
    let Some((cond, branch_start)) = eval_cond_with_getter(pos.len(), |i| {
        let tok = pos.get(i)?;
        Some((eval_cond_token(tok, ctx), tok.was_quoted))
    }) else {
        return Ok(None);
    };
    match kw {
        "SKIPIF" => {
            if cond {
                ctx.runtime.skipped = true;
            }
            Ok(Some(String::new()))
        }
        "NEXTIF" => {
            if cond {
                ctx.runtime.record_offset = ctx.runtime.record_offset.saturating_add(1);
            }
            Ok(Some(String::new()))
        }
        "IF" => {
            let chosen = if cond {
                pos.get(branch_start)
            } else {
                pos.get(branch_start + 1)
            };
            let raw = chosen.map_or_else(String::new, |t| eval_cond_token(t, ctx));
            let switches = parse_store_general_switches(&switch_args);
            Ok(Some(apply_store_switches_to_text(raw, &switches, true)))
        }
        _ => Ok(None),
    }
}

fn eval_cond_with_getter(
    len: usize,
    mut get_tok: impl FnMut(usize) -> Option<(String, bool)>,
) -> Option<(bool, usize)> {
    if len == 0 {
        return None;
    }
    let (expr1, quoted1) = get_tok(0)?;
    if !quoted1
        && let Some((lhs, emb_op, rhs)) = split_embedded_compare_op(&expr1)
    {
        if !rhs.is_empty() {
            return eval_mail_merge_compare(&lhs, &emb_op, &rhs).map(|c| (c, 1));
        }
        let (op_or_rhs, _) = get_tok(1)?;
        return eval_mail_merge_compare(&lhs, &emb_op, &op_or_rhs).map(|c| (c, 2));
    }
    let (op_tok, quoted_op) = get_tok(1)?;
    let op_trim = op_tok.trim();
    if is_valid_compare_op(op_trim) {
        let (expr2, _) = get_tok(2)?;
        return eval_mail_merge_compare(&expr1, op_trim, &expr2).map(|c| (c, 3));
    }
    if !quoted_op
        && let Some((lhs2, emb_op2, rhs2)) = split_embedded_compare_op(op_trim)
        && lhs2.is_empty()
        && !rhs2.is_empty()
    {
        return eval_mail_merge_compare(&expr1, &emb_op2, &rhs2).map(|c| (c, 2));
    }
    None
}

enum CondPart<'a> {
    Lit(String),
    Nested(&'a [OoxmlNode]),
}

struct CondToken<'a> {
    parts: Vec<CondPart<'a>>,
    was_quoted: bool,
}

fn tokenize_cond_pieces<'a>(pieces: &'a [InstrPiece]) -> Result<Vec<CondToken<'a>>, MailMergeError> {
    let mut out = Vec::new();
    let mut cur_parts: Vec<CondPart<'a>> = Vec::new();
    let mut buf = String::new();
    let mut in_quotes = false;
    for piece in pieces {
        if out.len() >= MAX_FIELD_ARGS {
            break;
        }
        match piece {
            InstrPiece::Text(t) => {
                let mut chars = t.chars().peekable();
                while let Some(ch) = chars.next() {
                    if in_quotes {
                        if ch == '"' {
                            if !buf.is_empty() {
                                cur_parts.push(CondPart::Lit(std::mem::take(&mut buf)));
                            }
                            out.push(CondToken {
                                parts: std::mem::take(&mut cur_parts),
                                was_quoted: true,
                            });
                            in_quotes = false;
                        } else if ch == '\\'
                            && let Some(&next) = chars.peek()
                            && matches!(next, '"' | '\\')
                        {
                            chars.next();
                            buf.push(next);
                        } else {
                            buf.push(ch);
                        }
                        continue;
                    }
                    if ch.is_whitespace() {
                        if !buf.is_empty() || !cur_parts.is_empty() {
                            if !buf.is_empty() {
                                cur_parts.push(CondPart::Lit(std::mem::take(&mut buf)));
                            }
                            out.push(CondToken {
                                parts: std::mem::take(&mut cur_parts),
                                was_quoted: false,
                            });
                        }
                    } else if ch == '"' {
                        if !buf.is_empty() || !cur_parts.is_empty() {
                            if !buf.is_empty() {
                                cur_parts.push(CondPart::Lit(std::mem::take(&mut buf)));
                            }
                            out.push(CondToken {
                                parts: std::mem::take(&mut cur_parts),
                                was_quoted: false,
                            });
                        }
                        in_quotes = true;
                    } else {
                        buf.push(ch);
                    }
                }
            }
            InstrPiece::NestedSpan(sub) => {
                if !buf.is_empty() {
                    cur_parts.push(CondPart::Lit(std::mem::take(&mut buf)));
                }
                cur_parts.push(CondPart::Nested(sub));
            }
        }
    }
    if !buf.is_empty() || !cur_parts.is_empty() {
        if !buf.is_empty() {
            cur_parts.push(CondPart::Lit(buf));
        }
        out.push(CondToken {
            parts: cur_parts,
            was_quoted: false,
        });
    }
    Ok(out)
}

fn eval_cond_token(tok: &CondToken<'_>, ctx: &mut BatchRecordCtx<'_>) -> String {
    let mut out = String::new();
    for part in &tok.parts {
        match part {
            CondPart::Lit(s) => out.push_str(s),
            CondPart::Nested(sub) => {
                if let Some(sub_instr) = extract_complex_field_instr_text(sub)
                    && let Some(val) = evaluate_batch_field_instr(&sub_instr, ctx)
                {
                    out.push_str(&val);
                }
            }
        }
    }
    out
}

fn extract_complex_field_instr_text(span: &[OoxmlNode]) -> Option<String> {
    let mut out = String::new();
    let mut depth = 0usize;
    for node in span {
        let Some(el) = node.as_element() else {
            continue;
        };
        if let Some(fc) = find_fld_char_type(el) {
            match fc {
                "begin" => {
                    depth += 1;
                    continue;
                }
                "separate" if depth == 1 => break,
                "end" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
        for child in el.children.iter().filter_map(OoxmlNode::as_element) {
            if child.is_wml("instrText") {
                out.push_str(&collect_element_text(child));
            }
        }
    }
    (!out.trim().is_empty()).then_some(out)
}

fn is_mail_merge_keyword(upper_kw: &str) -> bool {
    matches!(
        upper_kw,
        "MERGEFIELD"
            | "NEXT"
            | "NEXTIF"
            | "SKIPIF"
            | "MERGEREC"
            | "MERGESEQ"
            | "ADDRESSBLOCK"
            | "GREETINGLINE"
    )
}

fn is_mail_merge_field_instr(instr: &str) -> bool {
    let kw = instr
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    is_mail_merge_keyword(&kw)
}

fn extract_cond_positional_tokens(tokens: &[(String, bool)]) -> Vec<(String, bool)> {
    let mut pos = Vec::new();
    let mut idx = 0usize;
    while idx < tokens.len() {
        let (tok, was_quoted) = &tokens[idx];
        if !*was_quoted && tok.starts_with('\\') {
            idx += if matches!(tok.to_ascii_lowercase().as_str(), "\\*" | "\\#" | "\\@") {
                2
            } else {
                1
            };
            continue;
        }
        pos.push((tok.clone(), *was_quoted));
        idx += 1;
    }
    pos
}

fn evaluate_batch_field_instr(instr: &str, ctx: &mut BatchRecordCtx<'_>) -> Option<String> {
    let trimmed = instr.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_INSTR_LEN {
        return None;
    }
    let raw_tokens = tokenize_simple_args_with_quotes(trimmed)?;
    let kw = raw_tokens.first()?.0.to_ascii_uppercase();
    let arg_pairs = &raw_tokens[1..];
    let args: Vec<String> = arg_pairs.iter().map(|(s, _)| s.clone()).collect();
    let switches = parse_store_general_switches(&args);
    match kw.as_str() {
        "MERGEFIELD" => {
            let parsed = parse_mergefield_args(&args)?;
            let val = ctx
                .current_record()
                .and_then(|rec| {
                    resolve_merge_field_in_record(
                        &rec,
                        ctx.field_map,
                        &parsed.field_name,
                        parsed.mapped,
                    )
                })
                .unwrap_or_default();
            let formatted = apply_store_switches_to_text(val, &switches, true);
            Some(format_merge_field_with_affixes(
                &formatted,
                parsed.before.as_deref(),
                parsed.after.as_deref(),
                parsed.vertical_formatting,
            ))
        }
        "MERGEREC" => Some(apply_store_switches_to_text(
            ctx.current_record_number().to_string(),
            &switches,
            true,
        )),
        "MERGESEQ" => Some(apply_store_switches_to_text(
            ctx.merge_seq.to_string(),
            &switches,
            true,
        )),
        "NEXT" => {
            ctx.runtime.record_offset = ctx.runtime.record_offset.saturating_add(1);
            Some(String::new())
        }
        "NEXTIF" => {
            let pos = extract_cond_positional_tokens(arg_pairs);
            if let Some((true, _)) = eval_cond_with_getter(pos.len(), |i| pos.get(i).cloned()) {
                ctx.runtime.record_offset = ctx.runtime.record_offset.saturating_add(1);
            }
            Some(String::new())
        }
        "SKIPIF" => {
            let pos = extract_cond_positional_tokens(arg_pairs);
            if let Some((true, _)) = eval_cond_with_getter(pos.len(), |i| pos.get(i).cloned()) {
                ctx.runtime.skipped = true;
            }
            Some(String::new())
        }
        "ADDRESSBLOCK" => {
            let parsed = parse_address_block_args(&args);
            let rec = ctx.current_record().unwrap_or_default();
            let raw = assemble_address_block(&rec, ctx.field_map, &parsed);
            Some(apply_store_switches_to_text(raw, &switches, false))
        }
        "GREETINGLINE" => {
            let parsed = parse_greeting_line_args(&args);
            let rec = ctx.current_record().unwrap_or_default();
            let raw = assemble_greeting_line(&rec, ctx.field_map, &parsed);
            Some(apply_store_switches_to_text(raw, &switches, false))
        }
        _ => None,
    }
}

/// Parses `MERGEFIELD` instruction arguments (`fieldName [\b "..."] [\f "..."] [\m] [\v]`).
#[must_use]
pub fn parse_mergefield_args(args: &[String]) -> Option<MergeFieldArgs> {
    let mut out = MergeFieldArgs::default();
    let mut i = 0usize;
    while i < args.len() {
        let tok = &args[i];
        match tok.to_ascii_lowercase().as_str() {
            "\\b" => {
                out.before = args.get(i + 1).cloned();
                i += 2;
            }
            "\\f" => {
                out.after = args.get(i + 1).cloned();
                i += 2;
            }
            "\\m" => {
                out.mapped = true;
                i += 1;
            }
            "\\v" => {
                out.vertical_formatting = true;
                i += 1;
            }
            "\\*" | "\\#" | "\\@" => {
                i += 2;
            }
            s if s.starts_with('\\') => {
                i += 1;
            }
            _ => {
                if out.field_name.is_empty() {
                    out.field_name = tok.clone();
                }
                i += 1;
            }
        }
    }
    (!out.field_name.trim().is_empty()).then_some(out)
}

/// Parses `ADDRESSBLOCK` instruction switches (`\c`, `\d`, `\e`, `\f`, `\l`).
#[must_use]
pub fn parse_address_block_args(args: &[String]) -> AddressBlockArgs {
    let mut out = AddressBlockArgs {
        country_inclusion: 1,
        ..AddressBlockArgs::default()
    };
    let mut i = 0usize;
    while i < args.len() {
        match args[i].to_ascii_lowercase().as_str() {
            "\\c" => {
                if let Some(v) = args.get(i + 1).and_then(|s| s.trim().parse::<u8>().ok()) {
                    out.country_inclusion = v;
                }
                i += 2;
            }
            "\\d" => {
                out.omit_country_if_same = true;
                i += 1;
            }
            "\\e" => {
                out.excluded_country = args.get(i + 1).cloned();
                i += 2;
            }
            "\\f" => {
                out.format = args.get(i + 1).cloned();
                i += 2;
            }
            "\\l" => {
                out.lang_id = args.get(i + 1).cloned();
                i += 2;
            }
            "\\*" | "\\#" | "\\@" => i += 2,
            _ => i += 1,
        }
    }
    out
}

/// Parses `GREETINGLINE` instruction switches (`\e`, `\f`, `\l`).
#[must_use]
pub fn parse_greeting_line_args(args: &[String]) -> GreetingLineArgs {
    let mut out = GreetingLineArgs::default();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].to_ascii_lowercase().as_str() {
            "\\e" => {
                if let Some(fb) = args.get(i + 1) {
                    out.fallback = fb.clone();
                }
                i += 2;
            }
            "\\f" => {
                out.format = args.get(i + 1).cloned();
                i += 2;
            }
            "\\l" => {
                out.lang_id = args.get(i + 1).cloned();
                i += 2;
            }
            "\\*" | "\\#" | "\\@" => i += 2,
            _ => i += 1,
        }
    }
    out
}

fn tokenize_simple_args_with_quotes(raw: &str) -> Option<Vec<(String, bool)>> {
    let mut tokens = Vec::new();
    let mut chars = raw.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if tokens.len() >= MAX_FIELD_ARGS {
            break;
        }
        if ch == '"' {
            chars.next();
            let mut buf = String::new();
            let mut closed = false;
            while let Some(c) = chars.next() {
                if c == '"' {
                    closed = true;
                    break;
                }
                if c == '\\'
                    && let Some(&next) = chars.peek()
                    && matches!(next, '"' | '\\')
                {
                    chars.next();
                    buf.push(next);
                    continue;
                }
                buf.push(c);
            }
            if !closed {
                return None;
            }
            tokens.push((buf, true));
        } else {
            let mut buf = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() || ((c == '\\' || c == '"') && !buf.is_empty()) {
                    break;
                }
                buf.push(c);
                chars.next();
                if buf.starts_with('\\') && buf.len() == 2 {
                    break;
                }
            }
            tokens.push((buf, false));
        }
    }
    Some(tokens)
}

fn append_materialized_runs(
    text: &str,
    rpr: Option<&OoxmlElement>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) {
    if text.is_empty() {
        return;
    }
    let mut children = Vec::new();
    if let Some(props) = rpr {
        children.push(OoxmlNode::Element(clone_elem_fresh(props, alloc, 0)));
    }
    let lines: Vec<&str> = text.split('\n').collect();
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            children.push(OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Generic,
                "br",
                Vec::new(),
                Vec::new(),
            )));
        }
        if !line.is_empty() {
            let t_attr = vec![OoxmlAttribute::new(
                XmlNamespace::Xml,
                "space",
                Some(Arc::from("xml")),
                "preserve",
            )];
            let t_node = OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: Box::from(*line),
            }));
            children.push(OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Text,
                "t",
                t_attr,
                vec![t_node],
            )));
        }
    }
    if !children.is_empty() {
        out.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            children,
        )));
    }
}

fn find_fld_char_type(run: &OoxmlElement) -> Option<&str> {
    if !run.is_wml("r") && run.kind != NodeKind::Run {
        return None;
    }
    run.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("fldChar"))
        .and_then(|fc| wml_attr_val(fc, "fldCharType"))
}

fn run_has_fld_char_begin(node: &OoxmlElement) -> bool {
    find_fld_char_type(node) == Some("begin")
}

fn find_matching_fld_end(nodes: &[OoxmlNode], begin_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, node) in nodes[begin_idx..].iter().enumerate() {
        let Some(el) = node.as_element() else {
            continue;
        };
        if let Some(fc) = find_fld_char_type(el) {
            match fc {
                "begin" => depth += 1,
                "end" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(begin_idx + offset);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn extract_run_rpr(run: &OoxmlElement) -> Option<Arc<OoxmlElement>> {
    run.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr") || e.kind == NodeKind::RunProperties)
        .cloned()
}

fn find_first_run_rpr(parent: &OoxmlElement) -> Option<Arc<OoxmlElement>> {
    parent
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r") || e.kind == NodeKind::Run)
        .and_then(|run| extract_run_rpr(run))
}

fn collect_element_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &elem.children {
        match child {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(ce) => out.push_str(&collect_element_text(ce)),
        }
    }
    out
}

fn clone_elem_fresh(
    elem: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_MAIL_MERGE_XML_DEPTH {
        return Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: elem.kind,
            prefix_tag: elem.prefix_tag,
            namespace: elem.namespace.clone(),
            local_name: Arc::clone(&elem.local_name),
            meta: elem.meta.clone(),
            attributes: elem.attributes.clone(),
            children: Box::new([]),
        });
    }
    let children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) => OoxmlNode::Element(clone_elem_fresh(ce, alloc, depth + 1)),
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
        })
        .collect();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: elem.attributes.clone(),
        children: children.into_boxed_slice(),
    })
}

fn clone_node_fresh_and_remap(
    node: &OoxmlNode,
    alloc: &mut NodeIdAllocator,
    next_bm_id: &mut i64,
    depth: usize,
) -> OoxmlNode {
    match node {
        OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: t.value.clone(),
        })),
        OoxmlNode::Element(el) => {
            OoxmlNode::Element(clone_elem_fresh_and_remap(el, alloc, next_bm_id, depth))
        }
    }
}

fn clone_elem_fresh_and_remap(
    elem: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
    next_bm_id: &mut i64,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_MAIL_MERGE_XML_DEPTH {
        return clone_elem_fresh(elem, alloc, depth);
    }
    let mut attrs = elem.attributes.to_vec();
    if elem.is_wml("bookmarkStart") || elem.is_wml("bookmarkEnd") {
        let new_id = *next_bm_id;
        *next_bm_id = next_bm_id.saturating_add(1);
        for a in &mut attrs {
            if a.local_name.as_ref() == "id" {
                a.value = Box::from(new_id.to_string());
            }
        }
    }
    let children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| clone_node_fresh_and_remap(c, alloc, next_bm_id, depth + 1))
        .collect();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

fn max_bookmark_id_in_part(part: &OoxmlPart) -> i64 {
    let mut max_id = 0i64;
    let mut stack = vec![part.root.as_ref()];
    while let Some(el) = stack.pop() {
        if (el.is_wml("bookmarkStart") || el.is_wml("bookmarkEnd"))
            && let Some(raw) = wml_attr_val(el, "id")
            && let Some(parsed) = parse_i64_bytes(raw.as_bytes())
        {
            max_id = max_id.max(parsed);
        }
        for c in &el.children {
            if let Some(ce) = c.as_element() {
                stack.push(ce.as_ref());
            }
        }
    }
    max_id
}

fn split_body_blocks_and_sect_pr(part: &OoxmlPart) -> (Vec<OoxmlNode>, Option<Arc<OoxmlElement>>) {
    let Some(body) = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body") || e.local_name.as_ref() == "body")
    else {
        return (Vec::new(), None);
    };
    let mut blocks = Vec::with_capacity(body.children.len());
    let mut sect_pr = None;
    for child in &body.children {
        if let Some(ce) = child.as_element()
            && (ce.is_wml("sectPr") || ce.local_name.as_ref() == "sectPr")
        {
            sect_pr = Some(Arc::clone(ce));
        } else {
            blocks.push(child.clone());
        }
    }
    (blocks, sect_pr)
}

fn replace_body_children(
    part: &OoxmlPart,
    new_body_children: Vec<OoxmlNode>,
    alloc: &mut NodeIdAllocator,
) -> OoxmlPart {
    let next_root_children: Vec<OoxmlNode> = part
        .root
        .children
        .iter()
        .map(|node| {
            if let Some(el) = node.as_element()
                && (el.is_wml("body") || el.local_name.as_ref() == "body")
            {
                OoxmlNode::Element(el.with_children(new_body_children.clone()))
            } else {
                node.clone()
            }
        })
        .collect();
    let _ = alloc;
    OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part.root.with_children(next_root_children),
    }
}

fn build_section_break_paragraph(
    main_part: &OoxmlPart,
    sect_pr: Option<&OoxmlElement>,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let builder = WmlBuilder::for_part(main_part);
    let sect_node = match sect_pr {
        Some(existing) => OoxmlNode::Element(ensure_next_page_sect_type(existing, &builder, alloc)),
        None => {
            let type_el = OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Generic,
                "type",
                vec![builder.attr("val", "nextPage")],
                Vec::new(),
            ));
            OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Generic,
                "sectPr",
                Vec::new(),
                vec![type_el],
            ))
        }
    };
    let ppr = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![sect_node],
    ));
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![ppr],
    ))
}

fn ensure_next_page_sect_type(
    sect_pr: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children: Vec<OoxmlNode> = sect_pr
        .children
        .iter()
        .filter(|n| {
            n.as_element()
                .is_none_or(|e| !e.is_wml("type") && e.local_name.as_ref() != "type")
        })
        .cloned()
        .collect();
    let type_node = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        "type",
        vec![builder.attr("val", "nextPage")],
        Vec::new(),
    ));
    let insert_idx = children
        .iter()
        .position(|n| {
            n.as_element().is_some_and(|e| {
                !e.is_wml("headerReference")
                    && !e.is_wml("footerReference")
                    && !e.is_wml("footnotePr")
                    && !e.is_wml("endnotePr")
            })
        })
        .unwrap_or(children.len());
    children.insert(insert_idx, type_node);
    sect_pr.with_children(children)
}

fn clone_section_hf_parts_if_needed(
    out_pkg: &mut OoxmlPackage,
    src_pkg: &OoxmlPackage,
    sect_pr: &OoxmlElement,
    merge_seq: u32,
) -> Result<Arc<OoxmlElement>, MailMergeError> {
    let main_id = out_pkg.main_part_id().clone();
    let mut rid_remap: BTreeMap<String, String> = BTreeMap::new();
    for child in sect_pr.children.iter().filter_map(OoxmlNode::as_element) {
        let is_hdr = child.is_wml("headerReference") || child.local_name.as_ref() == "headerReference";
        let is_ftr = child.is_wml("footerReference") || child.local_name.as_ref() == "footerReference";
        if !is_hdr && !is_ftr {
            continue;
        }
        let Some(old_rid) = rels_attr_id(child) else {
            continue;
        };
        if rid_remap.contains_key(old_rid) {
            continue;
        }
        let Some(rel) = src_pkg.relationships().find_by_id(Some(&main_id), old_rid) else {
            continue;
        };
        let Some(src_part_id) = &rel.resolved_target else {
            continue;
        };
        let Some(src_part) = src_pkg.part(src_part_id) else {
            continue;
        };
        let Some(out_existing) = out_pkg.part(src_part_id) else {
            continue;
        };
        if src_part.root == out_existing.root {
            continue;
        }
        let prefix = if is_hdr { "header" } else { "footer" };
        let new_part_name = format!("word/{prefix}_mm_{merge_seq}_{old_rid}.xml");
        let new_part_id = PartId::new(&new_part_name)
            .map_err(|err| MailMergeError::InvalidData(err.to_string()))?;
        let content_type = if is_hdr {
            CONTENT_TYPE_HEADER
        } else {
            CONTENT_TYPE_FOOTER
        };
        let rel_type = if is_hdr {
            REL_TYPE_HEADER
        } else {
            REL_TYPE_FOOTER
        };
        let cloned_part = OoxmlPart {
            part_id: new_part_id.clone(),
            content_type: content_type.to_owned(),
            root: Arc::clone(&src_part.root),
        };
        ensure_part(out_pkg, cloned_part)?;
        let raw_target = format!("{prefix}_mm_{merge_seq}_{old_rid}.xml");
        let new_rid = add_relationship(
            out_pkg,
            Some(&main_id),
            rel_type,
            &raw_target,
            TargetMode::Internal,
        )?;
        rid_remap.insert(old_rid.to_owned(), new_rid);
    }
    if rid_remap.is_empty() {
        return Ok(Arc::new(sect_pr.clone()));
    }
    let next_children: Vec<OoxmlNode> = sect_pr
        .children
        .iter()
        .map(|n| {
            let Some(ce) = n.as_element() else {
                return n.clone();
            };
            if let Some(old_rid) = rels_attr_id(ce)
                && let Some(new_rid) = rid_remap.get(old_rid)
            {
                let attrs: Vec<OoxmlAttribute> = ce
                    .attributes
                    .iter()
                    .map(|a| {
                        if a.local_name.as_ref() == "id" {
                            OoxmlAttribute::new(
                                a.namespace.clone(),
                                "id",
                                a.prefix.clone(),
                                new_rid.as_str(),
                            )
                        } else {
                            a.clone()
                        }
                    })
                    .collect();
                return OoxmlNode::Element(Arc::new(OoxmlElement {
                    id: ce.id,
                    kind: ce.kind,
                    prefix_tag: ce.prefix_tag,
                    namespace: ce.namespace.clone(),
                    local_name: Arc::clone(&ce.local_name),
                    meta: ce.meta.clone(),
                    attributes: attrs.into_boxed_slice(),
                    children: ce.children.clone(),
                }));
            }
            n.clone()
        })
        .collect();
    Ok(sect_pr.with_children(next_children))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rocx_contracts::{PartId, ResourceLimits};

    use super::{
        AddressBlockArgs, GreetingLineArgs, MailMergeBatchOptions, MailMergeDataSourceKind,
        MailMergeDataType, MailMergeDataset, MailMergeDestination, MailMergeError,
        MailMergeFieldMapData, MailMergeMainDocType, MailMergeOdso, MailMergeSettings,
        assemble_address_block, assemble_greeting_line, format_merge_field_with_affixes,
        materialize_mail_merge_separate_docx, materialize_mail_merge_single_docx,
        read_mail_merge_settings, resolve_merge_field_in_record, write_mail_merge_settings,
    };
    use crate::namespaces::WML_NS;
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, REL_TYPE_HEADER,
        REL_TYPE_OFFICE_DOCUMENT, write_zip_deterministic,
    };
    use crate::package::OoxmlPackage;
    use crate::package_edit::validate_package_invariants;
    use crate::revision_view::project_final_paragraph_text;
    use crate::tree::OoxmlNode;

    fn docx_with_body_xml(body_xml: &str) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>{body_xml}</w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .unwrap();
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    }

    fn all_body_paragraph_texts(pkg: &OoxmlPackage) -> Vec<String> {
        let mut out = Vec::new();
        for node in &pkg.main_part().root.children {
            let Some(body) = node.as_element() else {
                continue;
            };
            collect_para_texts(body, &mut out);
        }
        out
    }

    fn collect_para_texts(elem: &crate::tree::OoxmlElement, out: &mut Vec<String>) {
        if elem.is_wml("p") {
            out.push(project_final_paragraph_text(elem));
            return;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                collect_para_texts(ce, out);
            }
        }
    }

    #[test]
    fn settings_xml_mail_merge_round_trip_and_strip() {
        let mut pkg = OoxmlPackage::new_blank();
        assert!(read_mail_merge_settings(&pkg).is_none());

        let settings = MailMergeSettings {
            main_document_type: MailMergeMainDocType::FormLetters,
            link_to_query: false,
            data_type: MailMergeDataType::TextFile,
            default_sql: false,
            do_not_suppress_blank_lines: true,
            destination: Some(MailMergeDestination::NewDocument),
            mail_as_attachment: false,
            view_merged_data: true,
            active_record: Some(2),
            check_errors: Some(1),
            connect_string: Some("Provider=InertTest;Data Source=local.csv".to_owned()),
            query: Some("SELECT * FROM [local.csv]".to_owned()),
            data_source_rel_id: None,
            header_source_rel_id: None,
            address_field_name: Some("Email".to_owned()),
            mail_subject: Some("Hello".to_owned()),
            odso: Some(MailMergeOdso {
                udl: None,
                table: Some("contacts".to_owned()),
                src_rel_id: None,
                col_delim: Some(44),
                first_row_header: Some(true),
                field_map_data: vec![MailMergeFieldMapData {
                    map_type: Some("dbColumn".to_owned()),
                    canonical_name: Some("First Name".to_owned()),
                    mapped_name: Some("first_name".to_owned()),
                    column: Some(0),
                    lid: Some("1033".to_owned()),
                    dynamic_address: Some(0),
                }],
            }),
        };
        write_mail_merge_settings(&mut pkg, Some(&settings)).unwrap();
        validate_package_invariants(&pkg).unwrap();

        let bytes = pkg.to_bytes().unwrap();
        let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let read_back = read_mail_merge_settings(&reloaded).expect("mailMerge present");
        assert_eq!(read_back, settings);

        let mut stripped = reloaded;
        write_mail_merge_settings(&mut stripped, None).unwrap();
        validate_package_invariants(&stripped).unwrap();
        assert!(read_mail_merge_settings(&stripped).is_none());
    }

    #[test]
    fn csv_rfc4180_and_json_parsing_respects_bounds() {
        let csv = "\u{FEFF}first_name;last_name;note\r\n\"Ada\";\"Lovelace\";\"Hello; \"\"world\"\"\"\r\nGrace;Hopper;\r\n";
        let ds = MailMergeDataset::parse_csv(csv.as_bytes(), None, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(ds.source_kind, MailMergeDataSourceKind::Csv);
        assert_eq!(ds.headers, vec!["first_name", "last_name", "note"]);
        assert_eq!(ds.rows.len(), 2);
        assert_eq!(ds.rows[0][2], "Hello; \"world\"");
        assert_eq!(ds.rows[1][2], "");

        let json = br#"[{"first_name":"Ada","age":36,"vip":true},{"first_name":"Grace","note":null}]"#;
        let jds = MailMergeDataset::parse_json(json, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(jds.source_kind, MailMergeDataSourceKind::Json);
        assert_eq!(jds.headers, vec!["age", "first_name", "vip", "note"]);
        assert_eq!(jds.rows[0], vec!["36", "Ada", "true", ""]);
        assert_eq!(jds.rows[1], vec!["", "Grace", "", ""]);

        let tight = ResourceLimits {
            max_part_bytes: 16,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            MailMergeDataset::parse_csv(csv.as_bytes(), None, &tight),
            Err(MailMergeError::LimitExceeded(_))
        ));
        assert!(matches!(
            MailMergeDataset::parse_json(br#"{"not":"an_array"}"#, &ResourceLimits::DEFAULT),
            Err(MailMergeError::InvalidData(_))
        ));
        assert!(matches!(
            MailMergeDataset::parse_json(br#"[{"a":{"nested":1}}]"#, &ResourceLimits::DEFAULT),
            Err(MailMergeError::InvalidData(_))
        ));
    }

    #[test]
    fn merge_field_affixes_address_block_and_greeting_line_work() {
        assert_eq!(
            format_merge_field_with_affixes("", Some("Mr. "), Some("!"), false),
            ""
        );
        assert_eq!(
            format_merge_field_with_affixes("Ada", Some("Hello "), Some("!"), false),
            "Hello Ada!"
        );

        let mut rec = BTreeMap::new();
        rec.insert("f_name".to_owned(), "Ada".to_owned());
        rec.insert("l_name".to_owned(), "Lovelace".to_owned());
        rec.insert("street1".to_owned(), "10 Downing St".to_owned());
        rec.insert("city".to_owned(), "London".to_owned());
        rec.insert("zip".to_owned(), "SW1A 2AA".to_owned());
        rec.insert("country".to_owned(), "United Kingdom".to_owned());
        let maps = vec![
            MailMergeFieldMapData {
                canonical_name: Some("First Name".to_owned()),
                mapped_name: Some("f_name".to_owned()),
                ..Default::default()
            },
            MailMergeFieldMapData {
                canonical_name: Some("Last Name".to_owned()),
                mapped_name: Some("l_name".to_owned()),
                ..Default::default()
            },
            MailMergeFieldMapData {
                canonical_name: Some("Address 1".to_owned()),
                mapped_name: Some("street1".to_owned()),
                ..Default::default()
            },
            MailMergeFieldMapData {
                canonical_name: Some("City".to_owned()),
                mapped_name: Some("city".to_owned()),
                ..Default::default()
            },
            MailMergeFieldMapData {
                canonical_name: Some("Postal Code".to_owned()),
                mapped_name: Some("zip".to_owned()),
                ..Default::default()
            },
            MailMergeFieldMapData {
                canonical_name: Some("Country or Region".to_owned()),
                mapped_name: Some("country".to_owned()),
                ..Default::default()
            },
        ];

        assert_eq!(
            resolve_merge_field_in_record(&rec, &maps, "First Name", true).as_deref(),
            Some("Ada")
        );
        let addr = assemble_address_block(
            &rec,
            &maps,
            &AddressBlockArgs {
                country_inclusion: 1,
                omit_country_if_same: true,
                excluded_country: Some("United Kingdom".to_owned()),
                ..Default::default()
            },
        );
        assert_eq!(addr, "Ada Lovelace\n10 Downing St\nLondon, SW1A 2AA");

        let greet = assemble_greeting_line(&rec, &maps, &GreetingLineArgs::default());
        assert_eq!(greet, "Dear Ada Lovelace,");

        let empty_rec = BTreeMap::new();
        assert_eq!(
            assemble_greeting_line(&empty_rec, &maps, &GreetingLineArgs::default()),
            "Dear Sir or Madam,"
        );
    }

    #[test]
    fn batch_single_and_separate_docx_evaluate_skipif_nextif_next_and_strip_settings() {
        let body_clean = r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> SKIPIF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> MERGEFIELD Status </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve"> = &quot;Inactive&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
            <w:p><w:fldSimple w:instr="GREETINGLINE \e &quot;Dear Guest,&quot;"/></w:p>
            <w:p><w:fldSimple w:instr="MERGEFIELD FirstName \b &quot;Name: &quot;"/><w:r><w:t xml:space="preserve"> (#</w:t></w:r><w:fldSimple w:instr="MERGEREC"/><w:r><w:t>/</w:t></w:r><w:fldSimple w:instr="MERGESEQ"/><w:r><w:t>)</w:t></w:r></w:p>
            <w:p><w:fldSimple w:instr="ADDRESSBLOCK"/></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>"#;
        let mut template = docx_with_body_xml(body_clean);
        write_mail_merge_settings(&mut template, Some(&MailMergeSettings::default())).unwrap();

        let ds = MailMergeDataset::from_records(
            vec![
                "FirstName".to_owned(),
                "LastName".to_owned(),
                "Status".to_owned(),
                "City".to_owned(),
            ],
            vec![
                vec![
                    "Ada".to_owned(),
                    "Lovelace".to_owned(),
                    "Active".to_owned(),
                    "London".to_owned(),
                ],
                vec![
                    "SkipMe".to_owned(),
                    "Nobody".to_owned(),
                    "Inactive".to_owned(),
                    "Nowhere".to_owned(),
                ],
                vec![
                    "Grace".to_owned(),
                    "Hopper".to_owned(),
                    "Active".to_owned(),
                    "New York".to_owned(),
                ],
            ],
            MailMergeDataSourceKind::InMemory,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();

        let single =
            materialize_mail_merge_single_docx(&template, &ds, &MailMergeBatchOptions::default())
                .unwrap();
        assert_eq!(single.total_records, 3);
        assert_eq!(single.merged_records, 2);
        assert_eq!(single.skipped_records, 1);
        assert!(read_mail_merge_settings(&single.package).is_none());
        validate_package_invariants(&single.package).unwrap();

        let texts = all_body_paragraph_texts(&single.package);
        let joined = texts.join("\n");
        assert!(joined.contains("Name: Ada (#1/1)"));
        assert!(joined.contains("Name: Grace (#3/2)"));
        assert!(!joined.contains("SkipMe"));

        let separate =
            materialize_mail_merge_separate_docx(&template, &ds, &MailMergeBatchOptions::default())
                .unwrap();
        assert_eq!(separate.merged_records, 2);
        assert_eq!(separate.records[0].record_number, 1);
        assert_eq!(separate.records[0].merge_seq, 1);
        assert_eq!(separate.records[1].record_number, 3);
        assert_eq!(separate.records[1].merge_seq, 2);
        for rec in &separate.records {
            let (pkg, _) =
                OoxmlPackage::from_bytes(&rec.docx_bytes, &ResourceLimits::DEFAULT).unwrap();
            validate_package_invariants(&pkg).unwrap();
            assert!(read_mail_merge_settings(&pkg).is_none());
        }
    }

    #[test]
    fn next_and_nextif_advance_records_across_labels_and_clone_headers() {
        let mut template = docx_with_body_xml(
            r#"<w:tbl><w:tr>
              <w:tc><w:p><w:fldSimple w:instr="MERGEFIELD Name"/></w:p></w:tc>
              <w:tc><w:p><w:fldSimple w:instr="NEXT"/><w:fldSimple w:instr="MERGEFIELD Name"/></w:p></w:tc>
            </w:tr></w:tbl><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>"#,
        );
        // Add a header with MERGEFIELD to test per-section header cloning
        let hdr_id = PartId::new("word/header1.xml").unwrap();
        let hdr_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr="MERGEFIELD Batch"/></w:p></w:hdr>"#
        );
        let hdr_root = crate::read_xml_bounded(hdr_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
        let hdr_part = crate::build_ooxml_part(
            hdr_id.clone(),
            CONTENT_TYPE_HEADER,
            &hdr_root,
            &mut crate::WarningCollector::new(8),
        )
        .unwrap();
        crate::package_edit::ensure_part(&mut template, hdr_part).unwrap();
        let main_id = template.main_part_id().clone();
        let rid = crate::package_edit::add_relationship(
            &mut template,
            Some(&main_id),
            REL_TYPE_HEADER,
            "header1.xml",
            crate::TargetMode::Internal,
        )
        .unwrap();
        // attach headerReference to sectPr
        let mut main = template.main_part().clone();
        let builder = crate::ops::WmlBuilder::for_part(&main);
        let mut alloc = crate::tree::NodeIdAllocator::from_part(&main);
        let href = OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            crate::tree::NodeKind::Generic,
            "headerReference",
            vec![
                builder.attr("type", "default"),
                crate::tree::OoxmlAttribute::new(
                    crate::XmlNamespace::Rels,
                    "id",
                    Some(std::sync::Arc::from("r")),
                    rid.as_str(),
                ),
            ],
            Vec::new(),
        ));
        let mut root_kids = main.root.children.to_vec();
        if let Some(body) = root_kids[0].as_element() {
            let body_kids: Vec<OoxmlNode> = body
                .children
                .iter()
                .map(|n| {
                    if let Some(el) = n.as_element()
                        && el.is_wml("sectPr")
                    {
                        let mut sk = vec![href.clone()];
                        sk.extend(el.children.iter().cloned());
                        OoxmlNode::Element(el.with_children(sk))
                    } else {
                        n.clone()
                    }
                })
                .collect();
            root_kids[0] = OoxmlNode::Element(body.with_children(body_kids));
        }
        main.root = main.root.with_children(root_kids);
        crate::package_edit::ensure_part(&mut template, main).unwrap();

        let ds = MailMergeDataset::from_records(
            vec!["Name".to_owned(), "Batch".to_owned()],
            vec![
                vec!["Alice".to_owned(), "B1".to_owned()],
                vec!["Bob".to_owned(), "B1".to_owned()],
                vec!["Carol".to_owned(), "B2".to_owned()],
            ],
            MailMergeDataSourceKind::InMemory,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();

        let single =
            materialize_mail_merge_single_docx(&template, &ds, &MailMergeBatchOptions::default())
                .unwrap();
        assert_eq!(single.merged_records, 2);
        validate_package_invariants(&single.package).unwrap();
        let texts = all_body_paragraph_texts(&single.package).join(" | ");
        assert!(texts.contains("Alice"));
        assert!(texts.contains("Bob"));
        assert!(texts.contains("Carol"));
    }

    #[test]
    fn nextif_advances_only_when_condition_holds() {
        let template = docx_with_body_xml(
            r#"<w:p><w:fldSimple w:instr="MERGEFIELD Name"/><w:r><w:t>:</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> NEXTIF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> MERGEFIELD Advance </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve"> = &quot;yes&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:fldSimple w:instr="MERGEFIELD Name"/></w:p><w:sectPr/>"#,
        );
        let ds = MailMergeDataset::from_records(
            vec!["Name".to_owned(), "Advance".to_owned()],
            vec![
                vec!["One".to_owned(), "yes".to_owned()],
                vec!["Two".to_owned(), "no".to_owned()],
                vec!["Three".to_owned(), "no".to_owned()],
            ],
            MailMergeDataSourceKind::InMemory,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
        let res =
            materialize_mail_merge_separate_docx(&template, &ds, &MailMergeBatchOptions::default())
                .unwrap();
        assert_eq!(res.merged_records, 2);
        let (p1, _) =
            OoxmlPackage::from_bytes(&res.records[0].docx_bytes, &ResourceLimits::DEFAULT).unwrap();
        let (p2, _) =
            OoxmlPackage::from_bytes(&res.records[1].docx_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(all_body_paragraph_texts(&p1)[0], "One:Two");
        assert_eq!(all_body_paragraph_texts(&p2)[0], "Three:Three");
    }

    #[test]
    fn batch_materialization_evaluates_numeric_date_and_star_switches_like_layout_preview() {
        let template = docx_with_body_xml(
            r#"<w:p><w:fldSimple w:instr="MERGEFIELD Amount \# &quot;$#,##0.00&quot;"/></w:p>
            <w:p><w:fldSimple w:instr="MERGEFIELD Joined \@ &quot;MMM d, yyyy&quot;"/></w:p>
            <w:p><w:fldSimple w:instr="MERGEFIELD Name \* Caps"/></w:p>
            <w:p><w:fldSimple w:instr="MERGEREC \* ROMAN"/><w:r><w:t>:</w:t></w:r><w:fldSimple w:instr="MERGESEQ \* CardText"/><w:r><w:t>:</w:t></w:r><w:fldSimple w:instr="MERGEREC \* Ordinal"/><w:r><w:t>:</w:t></w:r><w:fldSimple w:instr="MERGESEQ \# &quot;000&quot;"/></w:p>
            <w:sectPr/>"#,
        );
        let ds = MailMergeDataset::from_records(
            vec!["Name".to_owned(), "Amount".to_owned(), "Joined".to_owned()],
            vec![
                vec!["ada lovelace".to_owned(), "1234.5".to_owned(), "2026-11-05".to_owned()],
                vec!["grace hopper".to_owned(), "42".to_owned(), "2024-02-29T14:05:09Z".to_owned()],
            ],
            MailMergeDataSourceKind::InMemory,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
        let res =
            materialize_mail_merge_separate_docx(&template, &ds, &MailMergeBatchOptions::default())
                .unwrap();
        assert_eq!(res.merged_records, 2);
        let (p1, _) =
            OoxmlPackage::from_bytes(&res.records[0].docx_bytes, &ResourceLimits::DEFAULT).unwrap();
        let (p2, _) =
            OoxmlPackage::from_bytes(&res.records[1].docx_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(
            all_body_paragraph_texts(&p1),
            vec!["$1,234.50", "Nov 5, 2026", "Ada Lovelace", "I:One:1st:001"]
        );
        assert_eq!(
            all_body_paragraph_texts(&p2),
            vec!["$42.00", "Feb 29, 2024", "Grace Hopper", "II:Two:2nd:002"]
        );
    }

    #[test]
    fn unrelated_if_page_field_remains_untouched_during_mail_merge() {
        let template = docx_with_body_xml(
            r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> IF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve"> = &quot;1&quot; &quot;Cover&quot; &quot;Body&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
            <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> IF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> MERGEFIELD Tier </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve"> = &quot;VIP&quot; &quot;Gold&quot; &quot;Std&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
            <w:sectPr/>"#,
        );
        let ds = MailMergeDataset::from_records(
            vec!["Tier".to_owned()],
            vec![vec!["VIP".to_owned()]],
            MailMergeDataSourceKind::InMemory,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
        let res =
            materialize_mail_merge_separate_docx(&template, &ds, &MailMergeBatchOptions::default())
                .unwrap();
        let (p1, _) =
            OoxmlPackage::from_bytes(&res.records[0].docx_bytes, &ResourceLimits::DEFAULT).unwrap();
        validate_package_invariants(&p1).unwrap();
        let main = p1.main_part();
        let body = main
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .unwrap();
        let p0 = body
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("p"))
            .unwrap();
        // First paragraph still preserves its IF/PAGE fldChar nodes intact!
        let has_fld_char = p0.children.iter().any(|n| {
            n.as_element()
                .is_some_and(|r| r.children.iter().any(|c| c.as_element().is_some_and(|e| e.is_wml("fldChar"))))
        });
        assert!(has_fld_char, "unrelated IF {{ PAGE }} field must not be flattened");
        assert_eq!(all_body_paragraph_texts(&p1)[1], "Gold");
    }

    #[test]
    fn unspaced_comparison_operators_work_in_nextif_and_skipif() {
        let template = docx_with_body_xml(
            r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> SKIPIF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> MERGEFIELD Status </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve">=&quot;Inactive&quot;</w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:fldSimple w:instr="MERGEFIELD Name"/><w:fldSimple w:instr="NEXTIF 10&gt;=5"/><w:r><w:t>+</w:t></w:r><w:fldSimple w:instr="MERGEFIELD Name"/></w:p><w:sectPr/>"#,
        );
        let ds = MailMergeDataset::from_records(
            vec!["Name".to_owned(), "Status".to_owned()],
            vec![
                vec!["SkipMe".to_owned(), "Inactive".to_owned()],
                vec!["Ada".to_owned(), "Active".to_owned()],
                vec!["Bob".to_owned(), "Active".to_owned()],
            ],
            MailMergeDataSourceKind::InMemory,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
        let res =
            materialize_mail_merge_separate_docx(&template, &ds, &MailMergeBatchOptions::default())
                .unwrap();
        assert_eq!(res.skipped_records, 1);
        assert_eq!(res.merged_records, 1);
        let (p1, _) =
            OoxmlPackage::from_bytes(&res.records[0].docx_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(all_body_paragraph_texts(&p1)[0], "Ada+Bob");
    }
}
