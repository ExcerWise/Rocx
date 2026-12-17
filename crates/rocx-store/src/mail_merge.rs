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
    SettingsEditOutcome, add_relationship, ensure_part, settings_part_id, upsert_settings_element,
    validate_package_invariants,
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

mod mail_merge_element;
use self::mail_merge_element::{
    check_json_depth, check_source_byte_budget, detect_csv_delimiter, parse_rfc4180_rows,
    rels_attr_id, validate_dataset_cell, wml_attr_val,
};
pub use self::mail_merge_element::{
    read_mail_merge_settings, resolve_merge_field_in_record, validate_mail_merge_settings,
    write_mail_merge_settings,
};

mod materialize_mail_merge;
pub use self::materialize_mail_merge::{
    assemble_address_block, assemble_greeting_line, eval_mail_merge_compare,
    format_merge_field_with_affixes, materialize_mail_merge_separate_docx,
    materialize_mail_merge_single_docx,
};
use self::materialize_mail_merge::{
    compact_ascii_alnum, lookup_mapped_column, lookup_record_column,
};

mod tokenize_cond_pieces;
use self::tokenize_cond_pieces::{
    append_materialized_runs, clone_elem_fresh, clone_node_fresh_and_remap, collect_element_text,
    evaluate_batch_field_instr, evaluate_conditional_with_nested, extract_run_rpr,
    find_first_run_rpr, find_fld_char_type, find_matching_fld_end, is_mail_merge_field_instr,
    is_mail_merge_keyword, resolve_instr_pieces, run_has_fld_char_begin,
    span_contains_mail_merge_field,
};
pub use self::tokenize_cond_pieces::{
    parse_address_block_args, parse_greeting_line_args, parse_mergefield_args,
};

mod clone_section_hf;
use self::clone_section_hf::{
    build_section_break_paragraph, clone_section_hf_parts_if_needed, max_bookmark_id_in_part,
    replace_body_children, split_body_blocks_and_sect_pr,
};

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
        self.dataset.row_map(
            self.base_record_index
                .saturating_add(self.runtime.record_offset),
        )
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

#[derive(Debug, Clone)]
enum InstrPiece {
    Text(String),
    NestedSpan(Vec<OoxmlNode>),
}

enum CondPart<'a> {
    Lit(String),
    Nested(&'a [OoxmlNode]),
}

struct CondToken<'a> {
    parts: Vec<CondPart<'a>>,
    was_quoted: bool,
}

#[cfg(test)]
mod tests;
