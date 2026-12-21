//! Offline, zero-network OOXML Mail Merge (`<w:mailMerge>`) settings,
//! bounded local dataset parsers (CSV / JSON / in-memory), shared merge field
//! assembly helpers, and deterministic `.docx` batch materialization.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::sync::Arc;

use quick_xml::XmlVersion;
use quick_xml::encoding::DecodingReader;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::reader::Reader as XmlReader;
use rocx_contracts::{PartId, ResourceLimits};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zip::ZipArchive;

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
const MAX_XLSX_SHEETS: usize = 256;
const MAX_XLSX_SHARED_STRINGS: usize = 500_000;
const MAX_XLSX_ENTRY_BYTES: usize = 128 * 1024 * 1024;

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
    /// JSON array of flat objects (or a single flat object).
    Json,
    /// Excel OpenXML workbook worksheet (`.xlsx`).
    Xlsx,
    /// Explicit user-initiated read-only ODBC query.
    Odbc,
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

    /// Parses a bounded JSON array-of-objects (or single flat object) byte slice into a [`MailMergeDataset`].
    pub fn parse_json(bytes: &[u8], limits: &ResourceLimits) -> Result<Self, MailMergeError> {
        check_source_byte_budget(bytes.len(), limits)?;
        let raw_text = std::str::from_utf8(bytes).map_err(|_| {
            MailMergeError::InvalidData("JSON dataset must be valid UTF-8".to_owned())
        })?;
        let text = raw_text.strip_prefix('\u{FEFF}').unwrap_or(raw_text);
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|err| MailMergeError::InvalidData(format!("invalid JSON dataset: {err}")))?;
        check_json_depth(&value, 0)?;
        let items: &[serde_json::Value] = match &value {
            serde_json::Value::Array(arr) => arr.as_slice(),
            serde_json::Value::Object(_) => std::slice::from_ref(&value),
            _ => {
                return Err(MailMergeError::InvalidData(
                    "JSON mail merge dataset must be a top-level array of objects or a single object"
                        .to_owned(),
                ));
            }
        };
        if items.len() > MAX_MAIL_MERGE_ROWS {
            return Err(MailMergeError::LimitExceeded(format!(
                "JSON row count {} exceeds maximum {MAX_MAIL_MERGE_ROWS}",
                items.len()
            )));
        }
        let mut headers = Vec::new();
        let mut seen_headers = BTreeSet::new();
        for item in items {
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
        let mut rows = Vec::with_capacity(items.len());
        for item in items {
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

    /// Lists worksheet names from an `.xlsx` workbook byte slice in workbook order.
    pub fn list_xlsx_sheets(
        bytes: &[u8],
        limits: &ResourceLimits,
    ) -> Result<Vec<String>, MailMergeError> {
        check_source_byte_budget(bytes.len(), limits)?;
        let mut archive = open_xlsx_archive(bytes, limits)?;
        let mut total_decompressed = 0usize;
        let sheets = read_xlsx_workbook_sheets(&mut archive, limits, &mut total_decompressed)?;
        Ok(sheets.into_iter().map(|s| s.name).collect())
    }

    /// Parses a bounded `.xlsx` worksheet into a [`MailMergeDataset`].
    ///
    /// When `sheet_name` is `None`, the first worksheet declared in `xl/workbook.xml` is loaded.
    /// Row 1 (first non-empty row) provides column headers; subsequent non-empty rows are padded or
    /// truncated to the header width and validated via [`Self::from_records`].
    pub fn parse_xlsx(
        bytes: &[u8],
        sheet_name: Option<&str>,
        limits: &ResourceLimits,
    ) -> Result<Self, MailMergeError> {
        check_source_byte_budget(bytes.len(), limits)?;
        let mut archive = open_xlsx_archive(bytes, limits)?;
        let mut total_decompressed = 0usize;
        let sheets = read_xlsx_workbook_sheets(&mut archive, limits, &mut total_decompressed)?;
        if sheets.is_empty() {
            return Err(MailMergeError::InvalidData(
                "XLSX workbook contains no worksheets".to_owned(),
            ));
        }
        let target_sheet = match sheet_name {
            Some(wanted) => sheets
                .iter()
                .find(|s| s.name == wanted)
                .ok_or_else(|| {
                    MailMergeError::InvalidData(format!(
                        "worksheet `{wanted}` not found in XLSX workbook"
                    ))
                })?,
            None => &sheets[0],
        };
        let sheet_path = resolve_xlsx_sheet_path(
            &mut archive,
            &target_sheet.rel_id,
            limits,
            &mut total_decompressed,
        )?;
        let shared_strings = match read_xlsx_entry_opt(
            &mut archive,
            "xl/sharedStrings.xml",
            limits,
            &mut total_decompressed,
        )? {
            Some(ss_bytes) => parse_xlsx_shared_strings(&ss_bytes, limits)?,
            None => Vec::new(),
        };
        let sheet_bytes = read_xlsx_entry_opt(
            &mut archive,
            &sheet_path,
            limits,
            &mut total_decompressed,
        )?
        .ok_or_else(|| {
            MailMergeError::InvalidData(format!(
                "XLSX worksheet part `{sheet_path}` is missing from archive"
            ))
        })?;
        let (headers, rows) = parse_xlsx_worksheet(&sheet_bytes, &shared_strings, limits)?;
        Self::from_records(headers, rows, MailMergeDataSourceKind::Xlsx, limits)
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

struct XlsxSheetMeta {
    name: String,
    rel_id: String,
}

fn open_xlsx_archive<'a>(
    bytes: &'a [u8],
    limits: &ResourceLimits,
) -> Result<ZipArchive<Cursor<&'a [u8]>>, MailMergeError> {
    let archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|err| MailMergeError::InvalidData(format!("invalid XLSX ZIP archive: {err}")))?;
    if archive.len() > limits.max_package_entries {
        return Err(MailMergeError::LimitExceeded(format!(
            "XLSX archive entry count {} exceeds maximum {}",
            archive.len(),
            limits.max_package_entries
        )));
    }
    Ok(archive)
}

fn normalize_xlsx_zip_path(raw: &str) -> String {
    raw.replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase()
}

fn read_xlsx_entry_opt(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    target: &str,
    limits: &ResourceLimits,
    total_decompressed: &mut usize,
) -> Result<Option<Vec<u8>>, MailMergeError> {
    let wanted = normalize_xlsx_zip_path(target);
    let mut found_idx = None;
    for idx in 0..archive.len() {
        let entry = archive.by_index_raw(idx).map_err(|err| {
            MailMergeError::InvalidData(format!("invalid XLSX archive entry: {err}"))
        })?;
        let raw_name = entry.name().map_err(|err| {
            MailMergeError::InvalidData(format!("invalid XLSX archive entry name: {err}"))
        })?;
        if normalize_xlsx_zip_path(&raw_name) == wanted {
            found_idx = Some(idx);
            break;
        }
    }
    let Some(idx) = found_idx else {
        return Ok(None);
    };
    let entry = archive
        .by_index(idx)
        .map_err(|err| MailMergeError::InvalidData(format!("unable to open XLSX entry `{target}`: {err}")))?;
    let entry_name = entry
        .name()
        .map_err(|err| {
            MailMergeError::InvalidData(format!("invalid XLSX archive entry name: {err}"))
        })?
        .into_owned();
    let compressed = entry.compressed_size();
    let remaining = limits.max_package_bytes.saturating_sub(*total_decompressed);
    let entry_cap = limits
        .max_part_bytes
        .min(MAX_XLSX_ENTRY_BYTES)
        .min(remaining);
    let take_limit = u64::try_from(entry_cap.saturating_add(1)).unwrap_or(u64::MAX);
    let mut buf = Vec::new();
    entry
        .take(take_limit)
        .read_to_end(&mut buf)
        .map_err(|err| {
            MailMergeError::InvalidData(format!("failed reading XLSX entry `{entry_name}`: {err}"))
        })?;
    if buf.len() > entry_cap {
        return Err(MailMergeError::LimitExceeded(format!(
            "XLSX entry `{entry_name}` exceeds decompressed size limit {entry_cap} bytes"
        )));
    }
    if buf.len() > limits.inflate_ratio_floor_bytes {
        let eff_compressed = usize::try_from(compressed.max(1)).unwrap_or(usize::MAX);
        let max_allowed = eff_compressed.saturating_mul(limits.max_inflate_ratio.max(1));
        if buf.len() > max_allowed {
            return Err(MailMergeError::LimitExceeded(format!(
                "XLSX entry `{entry_name}` inflation ratio exceeds limit {}x",
                limits.max_inflate_ratio
            )));
        }
    }
    *total_decompressed = total_decompressed.saturating_add(buf.len());
    Ok(Some(buf))
}

fn resolve_opc_rel_target(base_dir: &str, raw_target: &str) -> Result<String, MailMergeError> {
    let cleaned = raw_target.replace('\\', "/");
    let combined = if let Some(abs) = cleaned.strip_prefix('/') {
        abs.to_owned()
    } else if base_dir.is_empty() {
        cleaned
    } else {
        format!("{base_dir}/{cleaned}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in combined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(MailMergeError::InvalidData(format!(
                        "XLSX relationship target `{raw_target}` escapes archive root"
                    )));
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return Err(MailMergeError::InvalidData(format!(
            "XLSX relationship target `{raw_target}` is empty"
        )));
    }
    Ok(parts.join("/"))
}

fn read_xlsx_workbook_sheets(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    limits: &ResourceLimits,
    total_decompressed: &mut usize,
) -> Result<Vec<XlsxSheetMeta>, MailMergeError> {
    let wb_bytes = read_xlsx_entry_opt(archive, "xl/workbook.xml", limits, total_decompressed)?
        .ok_or_else(|| {
            MailMergeError::InvalidData("missing `xl/workbook.xml` in XLSX archive".to_owned())
        })?;
    let root = read_xml_bounded(&wb_bytes, limits).map_err(|err| {
        MailMergeError::InvalidData(format!("invalid `xl/workbook.xml`: {err}"))
    })?;
    let mut sheets = Vec::new();
    for node in &root.children {
        let RawXmlNode::Element(el) = node else {
            continue;
        };
        if el.local_name.as_ref() != "sheets" {
            continue;
        }
        for child in &el.children {
            let RawXmlNode::Element(sh) = child else {
                continue;
            };
            if sh.local_name.as_ref() != "sheet" {
                continue;
            }
            if sheets.len() >= MAX_XLSX_SHEETS {
                return Err(MailMergeError::LimitExceeded(format!(
                    "XLSX workbook sheet count exceeds maximum {MAX_XLSX_SHEETS}"
                )));
            }
            let name = sh
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "name")
                .map(|a| a.value.as_ref())
                .unwrap_or("")
                .to_owned();
            let rel_id = sh
                .attributes
                .iter()
                .find(|a| {
                    a.local_name.as_ref() == "id"
                        && (a.namespace == XmlNamespace::Rels
                            || a.prefix.as_deref() == Some("r")
                            || a.namespace == XmlNamespace::None)
                })
                .map(|a| a.value.as_ref())
                .unwrap_or("")
                .to_owned();
            if !name.is_empty() && !rel_id.is_empty() {
                sheets.push(XlsxSheetMeta { name, rel_id });
            }
        }
    }
    Ok(sheets)
}

fn resolve_xlsx_sheet_path(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    rel_id: &str,
    limits: &ResourceLimits,
    total_decompressed: &mut usize,
) -> Result<String, MailMergeError> {
    let rels_bytes = read_xlsx_entry_opt(
        archive,
        "xl/_rels/workbook.xml.rels",
        limits,
        total_decompressed,
    )?
    .ok_or_else(|| {
        MailMergeError::InvalidData("missing `xl/_rels/workbook.xml.rels` in XLSX archive".to_owned())
    })?;
    let root = read_xml_bounded(&rels_bytes, limits).map_err(|err| {
        MailMergeError::InvalidData(format!("invalid `xl/_rels/workbook.xml.rels`: {err}"))
    })?;
    for node in &root.children {
        let RawXmlNode::Element(rel) = node else {
            continue;
        };
        if rel.local_name.as_ref() != "Relationship" {
            continue;
        }
        let id = rel
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "Id")
            .map(|a| a.value.as_ref());
        if id != Some(rel_id) {
            continue;
        }
        let target_mode = rel
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "TargetMode")
            .map(|a| a.value.as_ref());
        if target_mode.is_some_and(|m| m.eq_ignore_ascii_case("external")) {
            return Err(MailMergeError::InvalidData(format!(
                "external worksheet relationship `{rel_id}` is not allowed"
            )));
        }
        let target = rel
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "Target")
            .map(|a| a.value.as_ref())
            .ok_or_else(|| {
                MailMergeError::InvalidData(format!(
                    "missing Target attribute for worksheet relationship `{rel_id}`"
                ))
            })?;
        return resolve_opc_rel_target("xl", target);
    }
    Err(MailMergeError::InvalidData(format!(
        "worksheet relationship `{rel_id}` not found in `xl/_rels/workbook.xml.rels`"
    )))
}

fn xml_local_name<'a>(tag: &'a BytesStart<'_>) -> &'a str {
    let raw = tag.name().into_inner();
    raw.rsplit_once(':').map_or(raw, |(_, local)| local)
}

fn xml_attr_value(tag: &BytesStart<'_>, wanted: &str) -> Result<Option<String>, MailMergeError> {
    for attr_res in tag.attributes() {
        let attr = attr_res
            .map_err(|err| MailMergeError::InvalidData(format!("malformed XLSX XML attribute: {err}")))?;
        if attr.key.as_ref() == wanted {
            let val = attr
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|err| {
                    MailMergeError::InvalidData(format!("invalid XLSX XML attribute value: {err}"))
                })?;
            return Ok(Some(val.into_owned()));
        }
    }
    Ok(None)
}

fn resolve_xlsx_general_ref(r: &BytesRef<'_>) -> Result<char, MailMergeError> {
    let name: &str = r;
    match name {
        "amp" => Ok('&'),
        "lt" => Ok('<'),
        "gt" => Ok('>'),
        "quot" => Ok('"'),
        "apos" => Ok('\''),
        _ if r.is_char_ref() => r
            .resolve_char_ref()
            .map_err(|err| MailMergeError::InvalidData(format!("invalid character ref: {err}")))?
            .ok_or_else(|| MailMergeError::InvalidData("forbidden XML entity reference".to_owned())),
        _ => Err(MailMergeError::InvalidData(format!(
            "forbidden XML entity reference `&{name};`"
        ))),
    }
}

fn push_bounded_cell_text(
    target: &mut String,
    chunk: &str,
    total_chars: &mut usize,
    total_bytes: &mut usize,
    limits: &ResourceLimits,
) -> Result<(), MailMergeError> {
    if target.len().saturating_add(chunk.len()) > MAX_MAIL_MERGE_CELL_BYTES {
        return Err(MailMergeError::LimitExceeded(format!(
            "XLSX cell text exceeds maximum {MAX_MAIL_MERGE_CELL_BYTES} bytes"
        )));
    }
    *total_chars = total_chars.saturating_add(chunk.chars().count());
    *total_bytes = total_bytes.saturating_add(chunk.len());
    if *total_chars > limits.max_text_chars.max(1)
        || *total_bytes > limits.max_memory_bytes.max(1024)
    {
        return Err(MailMergeError::LimitExceeded(
            "XLSX text exceeds configured ResourceLimits".to_owned(),
        ));
    }
    target.push_str(chunk);
    Ok(())
}

fn check_xlsx_xml_limits(
    depth: usize,
    nodes: &mut usize,
    max_depth: usize,
    max_nodes: usize,
) -> Result<(), MailMergeError> {
    if depth > max_depth {
        return Err(MailMergeError::LimitExceeded(format!(
            "XLSX XML depth {depth} exceeds maximum {max_depth}"
        )));
    }
    *nodes = nodes.saturating_add(1);
    if *nodes > max_nodes {
        return Err(MailMergeError::LimitExceeded(format!(
            "XLSX XML node count {} exceeds maximum {max_nodes}",
            *nodes
        )));
    }
    Ok(())
}

fn parse_xlsx_shared_strings(
    bytes: &[u8],
    limits: &ResourceLimits,
) -> Result<Vec<String>, MailMergeError> {
    let decoder = DecodingReader::new(Cursor::new(bytes));
    let mut reader = XmlReader::from_reader(decoder);
    reader.config_mut().check_comments = true;

    let max_depth = limits.max_xml_depth.min(MAX_MAIL_MERGE_XML_DEPTH);
    let max_nodes = limits.max_xml_nodes.max(1);
    let mut depth = 0usize;
    let mut nodes = 0usize;
    let mut total_chars = 0usize;
    let mut total_bytes = 0usize;
    let mut in_si = false;
    let mut rph_depth = 0usize;
    let mut in_t = false;
    let mut current = String::new();
    let mut strings = Vec::new();
    let mut buf = Vec::new();

    loop {
        buf.clear();
        let ev = reader
            .read_event_into(&mut buf)
            .map_err(|err| MailMergeError::InvalidData(format!("invalid `xl/sharedStrings.xml`: {err}")))?;
        match ev {
            Event::DocType(_) => {
                return Err(MailMergeError::InvalidData(
                    "DTD is forbidden in XLSX XML".to_owned(),
                ));
            }
            Event::Start(tag) => {
                depth = depth.saturating_add(1);
                check_xlsx_xml_limits(depth, &mut nodes, max_depth, max_nodes)?;
                match xml_local_name(&tag) {
                    "si" => {
                        in_si = true;
                        rph_depth = 0;
                        current.clear();
                    }
                    "rPh" if in_si => rph_depth = rph_depth.saturating_add(1),
                    "t" if in_si && rph_depth == 0 => in_t = true,
                    _ => {}
                }
            }
            Event::Empty(tag) => {
                check_xlsx_xml_limits(depth.saturating_add(1), &mut nodes, max_depth, max_nodes)?;
                if xml_local_name(&tag) == "si" {
                    if strings.len() >= MAX_XLSX_SHARED_STRINGS {
                        return Err(MailMergeError::LimitExceeded(format!(
                            "XLSX shared strings count exceeds maximum {MAX_XLSX_SHARED_STRINGS}"
                        )));
                    }
                    strings.push(String::new());
                }
            }
            Event::End(tag) => {
                let raw = tag.name().into_inner();
                let local = raw.rsplit_once(':').map_or(raw, |(_, l)| l);
                match local {
                    "t" => in_t = false,
                    "rPh" if rph_depth > 0 => rph_depth -= 1,
                    "si" if in_si => {
                        if strings.len() >= MAX_XLSX_SHARED_STRINGS {
                            return Err(MailMergeError::LimitExceeded(format!(
                                "XLSX shared strings count exceeds maximum {MAX_XLSX_SHARED_STRINGS}"
                            )));
                        }
                        strings.push(std::mem::take(&mut current));
                        in_si = false;
                        in_t = false;
                        rph_depth = 0;
                    }
                    _ => {}
                }
                depth = depth.saturating_sub(1);
            }
            Event::Text(t) if in_t => {
                let text = t.xml10_content();
                push_bounded_cell_text(
                    &mut current,
                    &text,
                    &mut total_chars,
                    &mut total_bytes,
                    limits,
                )?;
            }
            Event::CData(c) if in_t => {
                let text = c.xml10_content();
                push_bounded_cell_text(
                    &mut current,
                    &text,
                    &mut total_chars,
                    &mut total_bytes,
                    limits,
                )?;
            }
            Event::GeneralRef(r) if in_t => {
                let ch = resolve_xlsx_general_ref(&r)?;
                let mut utf8 = [0u8; 4];
                push_bounded_cell_text(
                    &mut current,
                    ch.encode_utf8(&mut utf8),
                    &mut total_chars,
                    &mut total_bytes,
                    limits,
                )?;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(strings)
}

fn parse_xlsx_col_index(cell_ref: &str) -> Option<usize> {
    let mut col = 0usize;
    let mut saw_letter = false;
    for b in cell_ref.bytes() {
        let digit = match b {
            b'A'..=b'Z' => usize::from(b - b'A' + 1),
            b'a'..=b'z' => usize::from(b - b'a' + 1),
            _ => break,
        };
        saw_letter = true;
        col = col.checked_mul(26)?.checked_add(digit)?;
    }
    if saw_letter { col.checked_sub(1) } else { None }
}

fn finalize_xlsx_cell_value(
    cell_type: &str,
    raw_value: &str,
    inline_text: &str,
    shared_strings: &[String],
) -> Result<String, MailMergeError> {
    match cell_type {
        "s" => {
            let trimmed = raw_value.trim();
            if trimmed.is_empty() {
                return Ok(String::new());
            }
            let idx = trimmed.parse::<usize>().map_err(|_| {
                MailMergeError::InvalidData(format!("invalid XLSX shared string index `{trimmed}`"))
            })?;
            shared_strings.get(idx).cloned().ok_or_else(|| {
                MailMergeError::InvalidData(format!(
                    "XLSX shared string index {idx} out of range (len {})",
                    shared_strings.len()
                ))
            })
        }
        "inlineStr" => Ok(inline_text.to_owned()),
        "b" => {
            let trimmed = raw_value.trim();
            if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") {
                Ok("true".to_owned())
            } else if trimmed == "0" || trimmed.eq_ignore_ascii_case("false") {
                Ok("false".to_owned())
            } else {
                Ok(trimmed.to_owned())
            }
        }
        _ => Ok(raw_value.to_owned()),
    }
}

fn store_xlsx_row_cell(
    row: &mut Vec<String>,
    col_idx: usize,
    value: String,
    header_len: Option<usize>,
) -> Result<(), MailMergeError> {
    if let Some(max_cols) = header_len {
        if col_idx >= max_cols {
            return Ok(());
        }
    } else if col_idx >= MAX_MAIL_MERGE_COLS {
        return Err(MailMergeError::LimitExceeded(format!(
            "XLSX column index {} exceeds maximum {MAX_MAIL_MERGE_COLS}",
            col_idx + 1
        )));
    }
    if row.len() <= col_idx {
        row.resize(col_idx + 1, String::new());
    }
    row[col_idx] = value;
    Ok(())
}

fn parse_xlsx_worksheet(
    bytes: &[u8],
    shared_strings: &[String],
    limits: &ResourceLimits,
) -> Result<(Vec<String>, Vec<Vec<String>>), MailMergeError> {
    let decoder = DecodingReader::new(Cursor::new(bytes));
    let mut reader = XmlReader::from_reader(decoder);
    reader.config_mut().check_comments = true;

    let max_depth = limits.max_xml_depth.min(MAX_MAIL_MERGE_XML_DEPTH);
    let max_nodes = limits.max_xml_nodes.max(1);
    let mut depth = 0usize;
    let mut nodes = 0usize;
    let mut total_chars = 0usize;
    let mut total_bytes = 0usize;

    let mut headers: Option<Vec<String>> = None;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut in_row = false;
    let mut current_row: Vec<String> = Vec::new();
    let mut next_col = 0usize;
    let mut in_cell = false;
    let mut cell_col = 0usize;
    let mut cell_type = String::new();
    let mut in_v = false;
    let mut in_is = false;
    let mut rph_depth = 0usize;
    let mut in_inline_t = false;
    let mut raw_value = String::new();
    let mut inline_text = String::new();
    let mut buf = Vec::new();

    loop {
        buf.clear();
        let ev = reader
            .read_event_into(&mut buf)
            .map_err(|err| MailMergeError::InvalidData(format!("invalid XLSX worksheet XML: {err}")))?;
        match ev {
            Event::DocType(_) => {
                return Err(MailMergeError::InvalidData(
                    "DTD is forbidden in XLSX XML".to_owned(),
                ));
            }
            Event::Start(tag) => {
                depth = depth.saturating_add(1);
                check_xlsx_xml_limits(depth, &mut nodes, max_depth, max_nodes)?;
                match xml_local_name(&tag) {
                    "row" => {
                        in_row = true;
                        current_row.clear();
                        next_col = 0;
                    }
                    "c" if in_row => {
                        in_cell = true;
                        let col = xml_attr_value(&tag, "r")?
                            .and_then(|r| parse_xlsx_col_index(&r))
                            .unwrap_or(next_col);
                        cell_col = col;
                        next_col = col.saturating_add(1);
                        cell_type = xml_attr_value(&tag, "t")?.unwrap_or_default();
                        raw_value.clear();
                        inline_text.clear();
                        in_v = false;
                        in_is = false;
                        rph_depth = 0;
                        in_inline_t = false;
                    }
                    "v" if in_cell => in_v = true,
                    "is" if in_cell => {
                        in_is = true;
                        rph_depth = 0;
                    }
                    "rPh" if in_is => rph_depth = rph_depth.saturating_add(1),
                    "t" if in_is && rph_depth == 0 => in_inline_t = true,
                    _ => {}
                }
            }
            Event::Empty(tag) => {
                check_xlsx_xml_limits(depth.saturating_add(1), &mut nodes, max_depth, max_nodes)?;
                if in_row && xml_local_name(&tag) == "c" {
                    let col = xml_attr_value(&tag, "r")?
                        .and_then(|r| parse_xlsx_col_index(&r))
                        .unwrap_or(next_col);
                    next_col = col.saturating_add(1);
                }
            }
            Event::End(tag) => {
                let raw = tag.name().into_inner();
                let local = raw.rsplit_once(':').map_or(raw, |(_, l)| l);
                match local {
                    "v" => in_v = false,
                    "t" => in_inline_t = false,
                    "rPh" if rph_depth > 0 => rph_depth -= 1,
                    "is" => in_is = false,
                    "c" if in_cell => {
                        let val = finalize_xlsx_cell_value(
                            &cell_type,
                            &raw_value,
                            &inline_text,
                            shared_strings,
                        )?;
                        let header_len = headers.as_ref().map(Vec::len);
                        store_xlsx_row_cell(&mut current_row, cell_col, val, header_len)?;
                        in_cell = false;
                    }
                    "row" if in_row => {
                        in_row = false;
                        let has_content = current_row.iter().any(|c| !c.is_empty());
                        if !has_content {
                            current_row.clear();
                        } else if let Some(ref hdrs) = headers {
                            if rows.len() >= MAX_MAIL_MERGE_ROWS {
                                return Err(MailMergeError::LimitExceeded(format!(
                                    "XLSX row count exceeds maximum {MAX_MAIL_MERGE_ROWS}"
                                )));
                            }
                            let mut row = std::mem::take(&mut current_row);
                            row.resize(hdrs.len(), String::new());
                            rows.push(row);
                        } else {
                            headers = Some(std::mem::take(&mut current_row));
                        }
                    }
                    _ => {}
                }
                depth = depth.saturating_sub(1);
            }
            Event::Text(t) if in_v || in_inline_t => {
                let text = t.xml10_content();
                let target = if in_v {
                    &mut raw_value
                } else {
                    &mut inline_text
                };
                push_bounded_cell_text(
                    target,
                    &text,
                    &mut total_chars,
                    &mut total_bytes,
                    limits,
                )?;
            }
            Event::CData(c) if in_v || in_inline_t => {
                let text = c.xml10_content();
                let target = if in_v {
                    &mut raw_value
                } else {
                    &mut inline_text
                };
                push_bounded_cell_text(
                    target,
                    &text,
                    &mut total_chars,
                    &mut total_bytes,
                    limits,
                )?;
            }
            Event::GeneralRef(r) if in_v || in_inline_t => {
                let ch = resolve_xlsx_general_ref(&r)?;
                let mut utf8 = [0u8; 4];
                let target = if in_v {
                    &mut raw_value
                } else {
                    &mut inline_text
                };
                push_bounded_cell_text(
                    target,
                    ch.encode_utf8(&mut utf8),
                    &mut total_chars,
                    &mut total_bytes,
                    limits,
                )?;
            }
            Event::Eof => break,
            _ => {}
        }
    }

    let headers = headers.ok_or_else(|| {
        MailMergeError::InvalidData("XLSX worksheet contains no header row".to_owned())
    })?;
    Ok((headers, rows))
}

#[cfg(test)]
mod tests;
