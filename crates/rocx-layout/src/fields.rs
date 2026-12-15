//! Bounded OOXML field instruction parser, package metadata extractor,
//! TOC/TC/XE collector, and two-pass dynamic field evaluator.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    AuthorIdentity, BarcodeSymbology, CitationStyle, NodeId, PartId, QrErrorCorrection,
    ResourceLimits, RevisionDecoration, sanitize_hyperlink_url,
};
use rocx_store::{
    AddressBlockArgs, BarcodeSpec, BibliographyStore, DEFAULT_BARCODE_HEIGHT_EMU,
    DEFAULT_BARCODE_WIDTH_EMU, DEFAULT_LINEAR_BARCODE_HEIGHT_EMU,
    DEFAULT_LINEAR_BARCODE_WIDTH_EMU, GreetingLineArgs, MailMergeFieldMapData, MergeFieldArgs,
    OoxmlElement, OoxmlNode, OoxmlPackage, REL_TYPE_ATTACHED_TEMPLATE, REL_TYPE_SETTINGS,
    RawXmlElement, RawXmlNode, TableFormulaGrid, XmlNamespace, assemble_address_block,
    assemble_greeting_line, evaluate_table_cell_formula, format_inline_citation,
    format_merge_field_with_affixes, parse_address_block_args, parse_ec_level_str,
    parse_greeting_line_args, parse_mergefield_args, read_doc_variables, read_xml_bounded,
    resolve_merge_field_in_record, settings_part_id,
};

use crate::cascade::ResolvedRunStyle;
pub use crate::field_eq::{EqNode, eq_nodes_to_plain_text, parse_eq_field};
pub(crate) use crate::field_eq::eq_nodes_to_omml_element;
pub use crate::field_switches::{
    FieldCaseTransform, FieldPreserveFormat, GeneralFieldSwitches, apply_case_transform,
    format_datetime, format_numeric_picture, format_numeric_str_picture, parse_iso8601_datetime,
};
use crate::field_switches::{apply_general_switches_to_text, parse_general_switches};
pub use crate::field_toa::{
    CollectedTaEntry, CollectedTaField, CompiledToaEntry, CompiledToaGroup, ToaRegion, ToaSpec,
    build_toa_entries, toa_category_heading,
};
use crate::field_toa::parse_toa_switches;
use crate::limits::{MAX_FIELD_EXPANSION_DEPTH, MAX_PARAGRAPH_REF_OUTPUT_BYTES};
use crate::model::{
    BookmarkPageLocation, CollectedCaptionEntry, CollectedIndexEntry, CollectedTocEntry,
    PositionedRunKind,
};
use crate::numbering::NumberFormat;
use crate::walker::{
    BidiOverrideDir, FldCharKind, InlineToken, LegacyFormField, LegacyFormKind, PositionalTabSpec,
    RubyWalkData, WalkedParagraph,
};

pub(crate) const MAX_FIELD_INSTR_LEN: usize = 8_192;
const MAX_FIELD_TOKENS: usize = 128;

const DISALLOWED_FIELD_KEYWORDS: &[&str] = &[
    "DDE",
    "DDEAUTO",
    "INCLUDETEXT",
    "INCLUDEPICTURE",
    "IMPORT",
    "LINK",
    "EMBED",
    "MACROBUTTON",
    "GOTOBUTTON",
    "DATA",
    "DATABASE",
    "RD",
    "PRINT",
    "PRIVATE",
];

/// Deterministic date/time input for `DATE` and `TIME` field evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FieldDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Bounded read-only mail-merge record context passed to layout field evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct MailMergePreviewData {
    /// 1-based record number in the source dataset (`MERGEREC`).
    pub record_number: u32,
    /// 1-based sequential non-skipped output count (`MERGESEQ`).
    pub merge_seq: u32,
    /// Ordered record maps starting at the previewed record (`[0]` is active; `[1..]` used by `NEXT`/`NEXTIF`).
    pub records: Vec<BTreeMap<String, String>>,
    /// Canonical-to-dataset column mappings from `<w:mailMerge>/<w:fieldMapData>`.
    pub field_map: Vec<MailMergeFieldMapData>,
}

/// Document metadata extracted safely from `docProps/core.xml`, `custom.xml`, `app.xml`, and `word/settings.xml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageMetadata {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub last_saved_by: Option<String>,
    pub comments: Option<String>,
    pub created: Option<String>,
    pub modified: Option<String>,
    pub last_printed: Option<String>,
    pub revision: Option<String>,
    pub attached_template: Option<String>,
    pub doc_variables: BTreeMap<String, String>,
    pub custom_properties: BTreeMap<String, String>,
}

impl PackageMetadata {
    /// Extracts core, custom, app, and settings metadata from `pkg` using modeled parts or bounded raw XML parsing.
    #[must_use]
    pub fn from_package(pkg: &OoxmlPackage) -> Self {
        let mut meta = Self::default();
        if let Some(part) = find_modeled_doc_prop_part(pkg, "docProps/core.xml") {
            extract_core_properties_ooxml(&part.root, &mut meta);
        } else if let Some(core_bytes) = find_raw_doc_prop_bytes(pkg, "docProps/core.xml")
            && let Ok(root) = read_xml_bounded(core_bytes, &ResourceLimits::DEFAULT)
        {
            extract_core_properties(&root, &mut meta);
        }

        if let Some(part) = find_modeled_doc_prop_part(pkg, "docProps/app.xml") {
            extract_app_properties_ooxml(&part.root, &mut meta);
        } else if let Some(app_bytes) = find_raw_doc_prop_bytes(pkg, "docProps/app.xml")
            && let Ok(root) = read_xml_bounded(app_bytes, &ResourceLimits::DEFAULT)
        {
            extract_app_properties(&root, &mut meta);
        }

        if let Some(part) = find_modeled_doc_prop_part(pkg, "docProps/custom.xml") {
            extract_custom_properties_ooxml(&part.root, &mut meta);
        } else if let Some(custom_bytes) = find_raw_doc_prop_bytes(pkg, "docProps/custom.xml")
            && let Ok(root) = read_xml_bounded(custom_bytes, &ResourceLimits::DEFAULT)
        {
            extract_custom_properties(&root, &mut meta);
        }

        meta.doc_variables = read_doc_variables(pkg);
        meta.attached_template = extract_attached_template_target(pkg);
        meta
    }

    /// Resolves a named property case-insensitively (`TITLE`, `AUTHOR`, or `DOCPROPERTY`).
    #[must_use]
    pub fn get_property(&self, name: &str) -> Option<&str> {
        let key = name.trim().to_ascii_lowercase();
        match key.as_str() {
            "title" => self.title.as_deref(),
            "author" | "creator" => self.author.as_deref(),
            "subject" => self.subject.as_deref(),
            "keywords" => self.keywords.as_deref(),
            "lastsavedby" | "lastmodifiedby" => self.last_saved_by.as_deref(),
            "comments" | "description" => self.comments.as_deref(),
            "createdate" | "created" => self.created.as_deref(),
            "savedate" | "modified" => self.modified.as_deref(),
            "printdate" | "lastprinted" => self.last_printed.as_deref(),
            "revnum" | "revision" => self.revision.as_deref(),
            "edittime" => self.custom_properties.get("totaltime").map(String::as_str),
            "__proto__" | "constructor" | "prototype" => None,
            other => self.custom_properties.get(other).map(String::as_str),
        }
    }

    /// Resolves a document variable (`DOCVARIABLE`) from `word/settings.xml` (`w:docVars`),
    /// trying exact match first and then ASCII case-insensitive fallback.
    #[must_use]
    pub fn get_doc_variable(&self, name: &str) -> Option<&str> {
        let key = name.trim();
        if key.is_empty() {
            return None;
        }
        if let Some(v) = self.doc_variables.get(key) {
            return Some(v.as_str());
        }
        self.doc_variables
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

fn sanitize_template_target(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("data:")
        || trimmed.starts_with("\\\\")
        || trimmed.starts_with("//")
    {
        return None;
    }
    let cleaned = if lower.starts_with("file:///") {
        &trimmed[8..]
    } else if lower.starts_with("file://") {
        return None;
    } else {
        trimmed
    };
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

fn extract_attached_template_target(pkg: &OoxmlPackage) -> Option<String> {
    let pid = settings_part_id(pkg)
        .or_else(|| {
            pkg.relationships()
                .find_by_type(Some(pkg.main_part_id()), REL_TYPE_SETTINGS)
                .and_then(|r| r.resolved_target.clone())
        })
        .or_else(|| PartId::new("word/settings.xml").ok())?;

    let rel_id = if let Some(part) = pkg.part(&pid) {
        part.root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("attachedTemplate") || e.local_name.as_ref() == "attachedTemplate")
            .and_then(|e| {
                e.attr(&XmlNamespace::Rels, "id")
                    .or_else(|| e.attr(&XmlNamespace::None, "id"))
                    .map(str::to_owned)
            })
    } else if let Some(raw_bytes) = pkg.raw_part(&pid)
        && let Ok(root) = read_xml_bounded(raw_bytes, &ResourceLimits::DEFAULT)
    {
        root.children
            .iter()
            .filter_map(|n| match n {
                RawXmlNode::Element(e) => Some(e),
                RawXmlNode::Text(_) => None,
            })
            .find(|e| e.local_name.as_ref() == "attachedTemplate")
            .and_then(|e| {
                e.attributes
                    .iter()
                    .find(|a| a.local_name.as_ref() == "id")
                    .map(|a| a.value.to_string())
            })
    } else {
        None
    }?;

    let rel = pkg.relationships().find_by_id(Some(&pid), &rel_id)?;
    if rel.rel_type != REL_TYPE_ATTACHED_TEMPLATE && !rel.rel_type.is_empty() {
        return None;
    }
    sanitize_template_target(&rel.raw_target)
}

fn find_modeled_doc_prop_part<'a>(
    pkg: &'a OoxmlPackage,
    path: &str,
) -> Option<&'a rocx_store::OoxmlPart> {
    if let Ok(id) = PartId::new(path)
        && let Some(part) = pkg.part(&id)
    {
        return Some(part);
    }
    pkg.parts()
        .iter()
        .find(|(k, _)| k.as_str().eq_ignore_ascii_case(path))
        .map(|(_, p)| p)
}

fn find_raw_doc_prop_bytes<'a>(pkg: &'a OoxmlPackage, path: &str) -> Option<&'a [u8]> {
    if let Ok(id) = PartId::new(path)
        && let Some(bytes) = pkg.raw_part(&id)
    {
        return Some(bytes);
    }
    pkg.raw_parts()
        .iter()
        .find(|(k, _)| k.as_str().eq_ignore_ascii_case(path))
        .map(|(_, v)| v.as_slice())
}

fn extract_core_properties_ooxml(root: &OoxmlElement, meta: &mut PackageMetadata) {
    for node in &root.children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        let val = collect_ooxml_text(elem).trim().to_owned();
        if val.is_empty() {
            continue;
        }
        match elem.local_name.as_ref() {
            "title" => meta.title = Some(val),
            "creator" => meta.author = Some(val),
            "subject" => meta.subject = Some(val),
            "keywords" => meta.keywords = Some(val),
            "lastModifiedBy" => meta.last_saved_by = Some(val),
            "description" => meta.comments = Some(val),
            "created" => meta.created = Some(val),
            "modified" => meta.modified = Some(val),
            "lastPrinted" => meta.last_printed = Some(val),
            "revision" => meta.revision = Some(val),
            _ => {}
        }
    }
}

fn extract_app_properties_ooxml(root: &OoxmlElement, meta: &mut PackageMetadata) {
    for node in &root.children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        let val = collect_ooxml_text(elem).trim().to_owned();
        if val.is_empty() {
            continue;
        }
        let key = elem.local_name.to_ascii_lowercase();
        if !matches!(key.as_str(), "__proto__" | "constructor" | "prototype") {
            meta.custom_properties.entry(key).or_insert(val);
        }
    }
}

fn extract_custom_properties_ooxml(root: &OoxmlElement, meta: &mut PackageMetadata) {
    for node in &root.children {
        let Some(prop) = node.as_element() else {
            continue;
        };
        if prop.local_name.as_ref() != "property" {
            continue;
        }
        let Some(name) = prop
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "name" && a.namespace == XmlNamespace::None)
            .map(|a| a.value.trim().to_ascii_lowercase())
        else {
            continue;
        };
        if name.is_empty() || matches!(name.as_str(), "__proto__" | "constructor" | "prototype") {
            continue;
        }
        let val = collect_ooxml_text(prop).trim().to_owned();
        if !val.is_empty() {
            meta.custom_properties.insert(name, val);
        }
    }
}

fn collect_ooxml_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for node in &elem.children {
        match node {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(e) => out.push_str(&collect_ooxml_text(e)),
        }
    }
    out
}

fn extract_core_properties(root: &RawXmlElement, meta: &mut PackageMetadata) {
    for node in &root.children {
        let RawXmlNode::Element(elem) = node else {
            continue;
        };
        let val = collect_raw_text(elem).trim().to_owned();
        if val.is_empty() {
            continue;
        }
        match elem.local_name.as_ref() {
            "title" => meta.title = Some(val),
            "creator" => meta.author = Some(val),
            "subject" => meta.subject = Some(val),
            "keywords" => meta.keywords = Some(val),
            "lastModifiedBy" => meta.last_saved_by = Some(val),
            "description" => meta.comments = Some(val),
            "created" => meta.created = Some(val),
            "modified" => meta.modified = Some(val),
            "lastPrinted" => meta.last_printed = Some(val),
            "revision" => meta.revision = Some(val),
            _ => {}
        }
    }
}

fn extract_app_properties(root: &RawXmlElement, meta: &mut PackageMetadata) {
    for node in &root.children {
        let RawXmlNode::Element(elem) = node else {
            continue;
        };
        let val = collect_raw_text(elem).trim().to_owned();
        if val.is_empty() {
            continue;
        }
        let key = elem.local_name.to_ascii_lowercase();
        if !matches!(key.as_str(), "__proto__" | "constructor" | "prototype") {
            meta.custom_properties.entry(key).or_insert(val);
        }
    }
}

fn extract_custom_properties(root: &RawXmlElement, meta: &mut PackageMetadata) {
    for node in &root.children {
        let RawXmlNode::Element(prop) = node else {
            continue;
        };
        if prop.local_name.as_ref() != "property" {
            continue;
        }
        let Some(name) = prop
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "name" && a.namespace == XmlNamespace::None)
            .map(|a| a.value.trim().to_ascii_lowercase())
        else {
            continue;
        };
        if name.is_empty() || matches!(name.as_str(), "__proto__" | "constructor" | "prototype") {
            continue;
        }
        let val = collect_raw_text(prop).trim().to_owned();
        if !val.is_empty() {
            meta.custom_properties.insert(name, val);
        }
    }
}

fn collect_raw_text(elem: &RawXmlElement) -> String {
    let mut out = String::new();
    for node in &elem.children {
        match node {
            RawXmlNode::Text(t) => out.push_str(t),
            RawXmlNode::Element(e) => out.push_str(&collect_raw_text(e)),
        }
    }
    out
}

/// Multi-pass field settlement state shared between Pass 1 and Pass 2.
#[derive(Debug, Clone, Default)]
pub struct FieldSettlementState {
    /// Settled total document page count (`NUMPAGES`).
    pub total_pages: usize,
    /// Settled bookmark locations across pages (`REF`, `PAGEREF`).
    pub bookmarks: BTreeMap<String, BookmarkPageLocation>,
    /// Bookmark `w:id` -> `w:name` mapping used to resolve cross-paragraph `w:bookmarkEnd` pages.
    pub(crate) bookmark_id_to_name: BTreeMap<String, String>,
    /// Bookmarks involved in or reaching a `REF` cycle or exceeding `MAX_FIELD_EXPANSION_DEPTH`.
    pub(crate) blocked_ref_bookmarks: BTreeSet<String>,
    /// Collected TOC entries from headings, outline levels, and `TC` fields.
    pub toc_entries: Vec<CollectedTocEntry>,
    /// Collected caption entries from paragraphs containing `SEQ <label>` fields.
    pub caption_entries: Vec<CollectedCaptionEntry>,
    /// Collected index entries from `XE` fields.
    pub index_entries: Vec<CollectedIndexEntry>,
    /// Collected authority entries from `TA` fields.
    pub ta_entries: Vec<CollectedTaEntry>,
    /// Settled document-scoped `SET` bookmark/variable definitions.
    pub set_variables: BTreeMap<String, String>,
    /// Settled total body word count (`NUMWORDS`, excluding self-stat fields).
    pub total_words: u64,
    /// Settled total body non-whitespace character count (`NUMCHARS`, excluding self-stat fields).
    pub total_chars: u64,
    /// Running `SEQ` identifier counters in document order.
    pub seq_counters: BTreeMap<String, u32>,
    /// Style occurrences by lowercased style ID/name: `(page_index, text)`.
    pub style_occurrences: BTreeMap<String, Vec<(usize, String)>>,
    /// Style paragraph-number occurrences by lowercased style ID/name: `(page_index, number)`.
    pub style_number_occurrences: BTreeMap<String, Vec<(usize, String)>>,
    /// Heading outline-level (`1..=9`) paragraph-number occurrences: `(page_index, number)`.
    pub heading_number_occurrences: BTreeMap<u8, Vec<(usize, String)>>,
    /// Per-paragraph settled `(page_index, display_page_number, formatted_page_number, section_index, section_page_count)`.
    pub paragraph_pages: BTreeMap<NodeId, ParagraphPageInfo>,
    /// Document reading-order index per paragraph `NodeId` (used for `\p` above/below resolution).
    pub paragraph_order: BTreeMap<NodeId, usize>,
    /// Distinct cited source tags encountered in document reading order (used for IEEE numbering).
    pub cited_tags: Vec<String>,
    /// True when any `SKIPIF` mail-merge field evaluated to true during the layout pass.
    pub mail_merge_skipped: bool,
}

/// Settled page assignment metadata for a single paragraph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParagraphPageInfo {
    pub page_index: usize,
    pub display_page_number: u32,
    pub formatted_page_number: String,
    pub section_index: usize,
    pub section_page_count: usize,
    pub page_number_format: NumberFormat,
    pub chapter_prefix: Option<String>,
}

/// Parsed `TOC` field switches (`\o`, `\h`, `\u`, `\z`, `\n`, `\t`, `\f`, `\c`, `\a`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocSpec {
    pub outline_range: Option<(u8, u8)>,
    pub use_outline_levels: bool,
    pub hyperlinked: bool,
    pub hide_tab_in_web: bool,
    pub omit_page_levels: Option<(u8, u8)>,
    pub custom_styles: BTreeMap<String, u8>,
    pub include_tc: bool,
    pub tc_identifier: Option<String>,
    pub caption_label: Option<String>,
    pub include_caption_label_and_number: bool,
}

impl Default for TocSpec {
    fn default() -> Self {
        Self {
            outline_range: Some((1, 3)),
            use_outline_levels: true,
            hyperlinked: false,
            hide_tab_in_web: false,
            omit_page_levels: None,
            custom_styles: BTreeMap::new(),
            include_tc: false,
            tc_identifier: None,
            caption_label: None,
            include_caption_label_and_number: true,
        }
    }
}

/// Span of paragraphs in story blocks owned by a single `TOC` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocRegion {
    pub start_para_idx: usize,
    pub end_para_idx: usize,
    pub spec: TocSpec,
}

/// Parsed `INDEX` field switches (`\c`, `\h`, `\e`, `\r`, `\f`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexSpec {
    /// Column count (`\c 1..=4`, default `1`).
    pub columns: u8,
    /// Optional alphabetical heading template (`\h "A"`).
    pub heading_template: Option<String>,
    /// Separator string between entry text and page numbers (`\e`, default `", "`).
    pub separator: String,
    /// Run-in subentries (`\r`, default `false`).
    pub run_in: bool,
    /// Optional `XE` entry type filter (`\f`).
    pub entry_type: Option<String>,
}

impl Default for IndexSpec {
    fn default() -> Self {
        Self {
            columns: 1,
            heading_template: None,
            separator: ", ".to_owned(),
            run_in: false,
            entry_type: None,
        }
    }
}

/// Collected `XE` field payload propagated from inline field evaluation to settlement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CollectedXeField {
    pub(crate) text: String,
    pub(crate) main_entry: String,
    pub(crate) sub_entry: Option<String>,
    pub(crate) sub_sub_entry: Option<String>,
    pub(crate) cross_ref_text: Option<String>,
    pub(crate) range_bookmark: Option<String>,
    pub(crate) bold_page: bool,
    pub(crate) italic_page: bool,
    pub(crate) entry_type: Option<String>,
}

/// One formatted page reference or collapsed range inside a [`CompiledIndexEntry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledIndexPageRef {
    /// Formatted page or range text (for example `"3"`, `"3–5"`, or `"iv"`).
    pub text: String,
    /// Bold page formatting flag (`\b`).
    pub bold: bool,
    /// Italic page formatting flag (`\i`).
    pub italic: bool,
}

/// One compiled entry row (level `1..=3`) inside a [`CompiledIndexGroup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledIndexEntry {
    /// Indentation level (`1` = main, `2` = subentry, `3` = sub-subentry).
    pub level: u8,
    /// Display entry label for this level.
    pub text: String,
    /// Sorted, deduplicated, and range-collapsed page references.
    pub page_refs: Vec<CompiledIndexPageRef>,
    /// Comma-joined formatted page numbers/ranges (e.g. `"1, 3–5"`).
    pub pages_text: String,
    /// Preserved `\t "See ..."` cross-reference text, if present.
    pub cross_ref_text: Option<String>,
    /// True if any page reference for this entry is bold (`\b`).
    pub bold_page: bool,
    /// True if any page reference for this entry is italic (`\i`).
    pub italic_page: bool,
    /// Sorted child subentries (`level + 1`).
    pub sub_entries: Vec<CompiledIndexEntry>,
}

/// Alphabetical letter group (`#` or `A..Z`) produced by [`build_alphabetical_index_entries`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledIndexGroup {
    /// Leading group heading (`"A"`..`"Z"` or `"#"`).
    pub heading: String,
    /// Sorted level-1 entries inside this group.
    pub entries: Vec<CompiledIndexEntry>,
}

/// Recognized OOXML field instruction variants.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldKind {
    Page {
        format: Option<NumberFormat>,
        picture: Option<String>,
    },
    NumPages {
        format: Option<NumberFormat>,
        picture: Option<String>,
    },
    SectionPages {
        format: Option<NumberFormat>,
        picture: Option<String>,
    },
    Section {
        format: Option<NumberFormat>,
        picture: Option<String>,
    },
    Date {
        picture: Option<String>,
    },
    CreateDate {
        picture: Option<String>,
    },
    SaveDate {
        picture: Option<String>,
    },
    PrintDate {
        picture: Option<String>,
    },
    Time {
        picture: Option<String>,
    },
    DocProperty {
        name: String,
    },
    DocVariable {
        name: String,
    },
    FileName {
        include_path: bool,
    },
    Template {
        include_path: bool,
    },
    NumWords {
        format: Option<NumberFormat>,
        picture: Option<String>,
    },
    NumChars {
        format: Option<NumberFormat>,
        picture: Option<String>,
    },
    EditTime {
        format: Option<NumberFormat>,
        picture: Option<String>,
    },
    RevNum {
        format: Option<NumberFormat>,
        picture: Option<String>,
    },
    FileSize {
        kilobytes: bool,
        megabytes: bool,
        format: Option<NumberFormat>,
        picture: Option<String>,
    },
    UserName {
        override_name: Option<String>,
    },
    UserInitials {
        override_initials: Option<String>,
    },
    UserAddress {
        override_address: Option<String>,
    },
    If {
        expr1: String,
        op: String,
        expr2: String,
        true_text: String,
        false_text: String,
    },
    Compare {
        expr1: String,
        op: String,
        expr2: String,
    },
    Set {
        bookmark: String,
        value: String,
    },
    Quote {
        text: String,
    },
    ListNum {
        name: String,
        level: Option<u8>,
        start_at: Option<u32>,
    },
    AutoNum,
    AutoNumLgl {
        no_trailing_period: bool,
    },
    AutoNumOut,
    Symbol {
        glyph: char,
        font_family: Option<String>,
        font_size_pt: Option<f32>,
    },
    Eq {
        nodes: Vec<EqNode>,
    },
    DisplayBarcode(BarcodeSpec),
    Ta(CollectedTaField),
    Toa(ToaSpec),
    Seq {
        identifier: String,
        repeat_current: bool,
        reset_to: Option<u32>,
        hide: bool,
        format: Option<NumberFormat>,
        picture: Option<String>,
    },
    Ref {
        bookmark: String,
        hyperlink: bool,
        relative_position: bool,
    },
    PageRef {
        bookmark: String,
        format: Option<NumberFormat>,
        hyperlink: bool,
        relative_position: bool,
    },
    NoteRef {
        bookmark: String,
        hyperlink: bool,
        relative_position: bool,
    },
    StyleRef {
        style_name: String,
        last_on_page: bool,
        number_only: bool,
    },
    Toc(TocSpec),
    Index(IndexSpec),
    Tc {
        text: String,
        level: u8,
        identifier: Option<String>,
    },
    Xe {
        text: String,
        main_entry: String,
        sub_entry: Option<String>,
        sub_sub_entry: Option<String>,
        cross_ref_text: Option<String>,
        range_bookmark: Option<String>,
        bold_page: bool,
        italic_page: bool,
        entry_type: Option<String>,
    },
    FormCheckBox,
    FormDropDown,
    FormText,
    Formula {
        expr: String,
        number_format: Option<String>,
    },
    Hyperlink {
        target: Option<Arc<str>>,
    },
    Citation {
        tag: String,
        pages: Option<String>,
        suppress_author: bool,
        suppress_year: bool,
        suppress_title: bool,
    },
    Bibliography,
    MergeField(MergeFieldArgs),
    Next,
    NextIf {
        expr1: String,
        op: String,
        expr2: String,
    },
    SkipIf {
        expr1: String,
        op: String,
        expr2: String,
    },
    MergeRec {
        format: Option<NumberFormat>,
        picture: Option<String>,
    },
    MergeSeq {
        format: Option<NumberFormat>,
        picture: Option<String>,
    },
    AddressBlock(AddressBlockArgs),
    GreetingLine(GreetingLineArgs),
    Inert,
}

/// Mutable document-order runtime state carried across paragraphs during field evaluation.
#[derive(Debug, Clone, Default)]
pub struct FieldEvalRuntime {
    pub set_variables: BTreeMap<String, String>,
    pub listnum_counters: BTreeMap<String, [u32; 9]>,
    pub autonum_counters: [u32; 9],
    pub extra_ta_entries: Vec<CollectedTaField>,
    pub self_stat_words: u64,
    pub self_stat_chars: u64,
    pub mail_merge_record_offset: usize,
    pub mail_merge_skipped: bool,
}

impl FieldEvalRuntime {
    pub(crate) fn stable_digest(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update((self.set_variables.len() as u64).to_le_bytes());
        for (k, v) in &self.set_variables {
            h.update((k.len() as u64).to_le_bytes());
            h.update(k.as_bytes());
            h.update((v.len() as u64).to_le_bytes());
            h.update(v.as_bytes());
        }
        h.update((self.listnum_counters.len() as u64).to_le_bytes());
        for (k, arr) in &self.listnum_counters {
            h.update((k.len() as u64).to_le_bytes());
            h.update(k.as_bytes());
            for v in arr {
                h.update(v.to_le_bytes());
            }
        }
        for v in &self.autonum_counters {
            h.update(v.to_le_bytes());
        }
        h.update((self.mail_merge_record_offset as u64).to_le_bytes());
        h.update([u8::from(self.mail_merge_skipped)]);
        h.finalize().into()
    }
}

/// Evaluation inputs passed to inline field resolution.
pub struct FieldEvalCtx<'a> {
    pub metadata: &'a PackageMetadata,
    pub settlement: &'a FieldSettlementState,
    pub page_info: &'a ParagraphPageInfo,
    pub current_paragraph_id: Option<NodeId>,
    pub document_filename: Option<&'a str>,
    pub reference_datetime: Option<FieldDateTime>,
    pub field_overrides: &'a BTreeMap<String, String>,
    pub style_aliases: &'a BTreeMap<String, String>,
    pub is_pass_two: bool,
    pub seq_counters: &'a mut BTreeMap<String, u32>,
    pub extra_tc_entries: &'a mut Vec<(String, u8, Option<String>)>,
    pub(crate) extra_xe_entries: &'a mut Vec<CollectedXeField>,
    pub extra_seq_entries: &'a mut Vec<(String, u32)>,
    pub table_formula_results: Option<&'a BTreeMap<NodeId, String>>,
    pub bibliography: Option<&'a BibliographyStore>,
    pub extra_citation_tags: &'a mut Vec<String>,
    pub user_identity: Option<&'a AuthorIdentity>,
    pub user_address: Option<&'a str>,
    pub package_byte_size: Option<u64>,
    pub current_outline_level: Option<u8>,
    pub mail_merge_preview: Option<&'a MailMergePreviewData>,
    pub runtime: &'a mut FieldEvalRuntime,
}

/// Resolved inline piece emitted after field evaluation, ready for BiDi & line breaking.
#[derive(Debug, Clone)]
pub enum ResolvedInlinePiece {
    Text {
        node_id: NodeId,
        text: String,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        hyperlink: Option<Arc<str>>,
        kind: PositionedRunKind,
        no_proof: bool,
        revision_decoration: Option<RevisionDecoration>,
    },
    Hidden {
        node_id: NodeId,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
    },
    Tab {
        node_id: NodeId,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        hyperlink: Option<Arc<str>>,
        positional: Option<PositionalTabSpec>,
        revision_decoration: Option<RevisionDecoration>,
    },
    Break {
        node_id: NodeId,
        kind: crate::walker::InlineBreakKind,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        revision_decoration: Option<RevisionDecoration>,
    },
    SoftHyphen {
        node_id: NodeId,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        revision_decoration: Option<RevisionDecoration>,
    },
    Drawing {
        node_id: NodeId,
        element: Arc<rocx_store::OoxmlElement>,
        is_anchored: bool,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        revision_decoration: Option<RevisionDecoration>,
    },
    Math {
        node_id: NodeId,
        element: Arc<rocx_store::OoxmlElement>,
        is_display: bool,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        revision_decoration: Option<RevisionDecoration>,
    },
    AttachmentCard {
        node_id: NodeId,
        element: Arc<rocx_store::OoxmlElement>,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        revision_decoration: Option<RevisionDecoration>,
    },
    Ruby {
        node_id: NodeId,
        data: Arc<RubyWalkData>,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        revision_decoration: Option<RevisionDecoration>,
    },
    NoteReference {
        node_id: NodeId,
        note_id: i32,
        is_footnote: bool,
        custom_mark_follows: bool,
        is_note_ref_marker: bool,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        hyperlink: Option<Arc<str>>,
        revision_decoration: Option<RevisionDecoration>,
    },
    NoteSeparator {
        node_id: NodeId,
        is_continuation: bool,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        revision_decoration: Option<RevisionDecoration>,
    },
    BidiControl {
        node_id: NodeId,
        utf16_start: u32,
        utf16_len: u32,
        dir: BidiOverrideDir,
        style: ResolvedRunStyle,
    },
    Barcode {
        node_id: NodeId,
        spec: BarcodeSpec,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        hyperlink: Option<Arc<str>>,
        revision_decoration: Option<RevisionDecoration>,
    },
}

/// Parses an OOXML field instruction string cleanly without backtracking regexes.
#[must_use]
pub fn parse_field_instruction(raw: &str) -> FieldKind {
    if raw.len() > MAX_FIELD_INSTR_LEN {
        return FieldKind::Inert;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return FieldKind::Inert;
    }
    if trimmed.starts_with('=') {
        if rocx_store::is_allowed_formula_instruction(trimmed) {
            return FieldKind::Formula {
                expr: rocx_store::strip_formula_picture(trimmed),
                number_format: rocx_store::extract_formula_picture(trimmed),
            };
        }
        return FieldKind::Inert;
    }
    if let Some((head_kw, rest)) = trimmed.split_once(char::is_whitespace)
        && head_kw.eq_ignore_ascii_case("EQ")
    {
        let cleaned = strip_trailing_eq_preserve_switches(rest);
        return parse_eq_field(cleaned).map_or(FieldKind::Inert, |nodes| FieldKind::Eq { nodes });
    }
    let Some(raw_tokens) = tokenize_field_args_raw(trimmed) else {
        return FieldKind::Inert;
    };
    let Some(kw_raw) = raw_tokens.first().map(|t| &t.value) else {
        return FieldKind::Inert;
    };
    let kw = kw_raw.to_ascii_uppercase();
    if DISALLOWED_FIELD_KEYWORDS.contains(&kw.as_str()) {
        return FieldKind::Inert;
    }
    let raw_args = &raw_tokens[1..];
    let tokens: Vec<String> = raw_tokens.iter().map(|t| t.value.clone()).collect();
    let args = &tokens[1..];
    match kw.as_str() {
        "PAGE" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::Page { format, picture }
        }
        "NUMPAGES" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::NumPages { format, picture }
        }
        "SECTIONPAGES" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::SectionPages { format, picture }
        }
        "SECTION" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::Section { format, picture }
        }
        "DATE" => FieldKind::Date {
            picture: extract_switch_arg(args, "\\@"),
        },
        "CREATEDATE" => FieldKind::CreateDate {
            picture: extract_switch_arg(args, "\\@"),
        },
        "SAVEDATE" => FieldKind::SaveDate {
            picture: extract_switch_arg(args, "\\@"),
        },
        "PRINTDATE" => FieldKind::PrintDate {
            picture: extract_switch_arg(args, "\\@"),
        },
        "TIME" => FieldKind::Time {
            picture: extract_switch_arg(args, "\\@"),
        },
        "TITLE" | "AUTHOR" | "SUBJECT" | "KEYWORDS" | "LASTSAVEDBY" | "COMMENTS" => {
            FieldKind::DocProperty { name: kw }
        }
        "DOCPROPERTY" => first_positional_arg("DOCPROPERTY", args)
            .map_or(FieldKind::Inert, |name| FieldKind::DocProperty { name }),
        "DOCVARIABLE" => first_positional_arg("DOCVARIABLE", args)
            .map_or(FieldKind::Inert, |name| FieldKind::DocVariable { name }),
        "FILENAME" => FieldKind::FileName {
            include_path: has_switch_flag(args, "\\p"),
        },
        "TEMPLATE" => FieldKind::Template {
            include_path: has_switch_flag(args, "\\p"),
        },
        "NUMWORDS" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::NumWords { format, picture }
        }
        "NUMCHARS" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::NumChars { format, picture }
        }
        "EDITTIME" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::EditTime { format, picture }
        }
        "REVNUM" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::RevNum { format, picture }
        }
        "FILESIZE" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::FileSize {
                kilobytes: has_switch_flag(args, "\\k"),
                megabytes: has_switch_flag(args, "\\m"),
                format,
                picture,
            }
        }
        "USERNAME" => FieldKind::UserName {
            override_name: first_positional_arg("USERNAME", args),
        },
        "USERINITIALS" => FieldKind::UserInitials {
            override_initials: first_positional_arg("USERINITIALS", args),
        },
        "USERADDRESS" => FieldKind::UserAddress {
            override_address: first_positional_arg("USERADDRESS", args),
        },
        "IF" => parse_if_field(raw_args),
        "COMPARE" => parse_compare_field(raw_args),
        "SET" => parse_set_field(args),
        "QUOTE" => parse_quote_field(args),
        "LISTNUM" => parse_listnum_field(args),
        "AUTONUM" => FieldKind::AutoNum,
        "AUTONUMLGL" => FieldKind::AutoNumLgl {
            no_trailing_period: has_switch_flag(args, "\\e"),
        },
        "AUTONUMOUT" => FieldKind::AutoNumOut,
        "SYMBOL" => parse_symbol_field(args),
        "DISPLAYBARCODE" | "BARCODE" => parse_display_barcode_field(&kw, args),
        "SEQ" => parse_seq_field(args),
        "REF" => {
            first_positional_arg("REF", args).map_or(FieldKind::Inert, |bookmark| FieldKind::Ref {
                bookmark,
                hyperlink: has_switch_flag(args, "\\h"),
                relative_position: has_switch_flag(args, "\\p"),
            })
        }
        "PAGEREF" => {
            let (format, _) = parse_num_format_switches(args);
            first_positional_arg("PAGEREF", args).map_or(FieldKind::Inert, |bookmark| {
                FieldKind::PageRef {
                    bookmark,
                    format,
                    hyperlink: has_switch_flag(args, "\\h"),
                    relative_position: has_switch_flag(args, "\\p"),
                }
            })
        }
        "NOTEREF" => first_positional_arg("NOTEREF", args).map_or(FieldKind::Inert, |bookmark| {
            FieldKind::NoteRef {
                bookmark,
                hyperlink: has_switch_flag(args, "\\h"),
                relative_position: has_switch_flag(args, "\\p"),
            }
        }),
        "STYLEREF" => {
            first_positional_arg("STYLEREF", args).map_or(FieldKind::Inert, |style_name| {
                FieldKind::StyleRef {
                    style_name,
                    last_on_page: has_switch_flag(args, "\\l"),
                    number_only: has_switch_flag(args, "\\s") || has_switch_flag(args, "\\n"),
                }
            })
        }
        "TOC" => FieldKind::Toc(parse_toc_switches(args)),
        "INDEX" => FieldKind::Index(parse_index_switches(args)),
        "TC" => parse_tc_field(args),
        "XE" => parse_xe_field(raw_args, args),
        "TA" => parse_ta_field(args),
        "TOA" => FieldKind::Toa(parse_toa_switches(args)),
        "FORMCHECKBOX" => FieldKind::FormCheckBox,
        "FORMDROPDOWN" => FieldKind::FormDropDown,
        "FORMTEXT" => FieldKind::FormText,
        "HYPERLINK" => parse_hyperlink_field(args),
        "CITATION" => parse_citation_field(args),
        "BIBLIOGRAPHY" => FieldKind::Bibliography,
        "MERGEFIELD" => parse_mergefield_args(args).map_or(FieldKind::Inert, FieldKind::MergeField),
        "NEXT" => FieldKind::Next,
        "NEXTIF" => parse_mail_merge_cond_field(raw_args, true),
        "SKIPIF" => parse_mail_merge_cond_field(raw_args, false),
        "MERGEREC" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::MergeRec { format, picture }
        }
        "MERGESEQ" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::MergeSeq { format, picture }
        }
        "ADDRESSBLOCK" => FieldKind::AddressBlock(parse_address_block_args(args)),
        "GREETINGLINE" => FieldKind::GreetingLine(parse_greeting_line_args(args)),
        _ => FieldKind::Inert,
    }
}

struct FieldToken {
    value: String,
    raw_quoted: String,
    was_quoted: bool,
}

fn scan_quoted_field_token(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Option<FieldToken> {
    chars.next();
    let mut value = String::new();
    let mut raw_quoted = String::new();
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
            value.push(next);
            raw_quoted.push('\\');
            raw_quoted.push(next);
            continue;
        }
        value.push(c);
        raw_quoted.push(c);
    }
    closed.then_some(FieldToken {
        value,
        raw_quoted,
        was_quoted: true,
    })
}

fn tokenize_field_args(input: &str) -> Option<Vec<String>> {
    tokenize_field_args_raw(input).map(|v| v.into_iter().map(|t| t.value).collect())
}

fn tokenize_field_args_raw(input: &str) -> Option<Vec<FieldToken>> {
    let mut tokens = Vec::new();
    let mut chars = input.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if tokens.len() >= MAX_FIELD_TOKENS {
            break;
        }
        if ch == '"' {
            tokens.push(scan_quoted_field_token(&mut chars)?);
        } else {
            let mut buf = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() || (c == '\\' && !buf.is_empty()) {
                    break;
                }
                buf.push(c);
                chars.next();
                if buf.starts_with('\\') && buf.len() == 2 {
                    break;
                }
            }
            tokens.push(FieldToken {
                raw_quoted: buf.clone(),
                value: buf,
                was_quoted: false,
            });
        }
    }
    Some(tokens)
}

fn first_positional_arg(field_kw: &str, args: &[String]) -> Option<String> {
    rocx_store::first_field_positional_arg(field_kw, args)
}

fn takes_switch_value(field_kw: &str, sw: &str) -> bool {
    rocx_store::field_switch_takes_value(field_kw, sw)
}

fn has_switch_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|t| t.eq_ignore_ascii_case(flag))
}

fn extract_switch_arg(args: &[String], flag: &str) -> Option<String> {
    let mut i = 0usize;
    while i < args.len() {
        if args[i].eq_ignore_ascii_case(flag) {
            return args.get(i + 1).cloned();
        }
        i += 1;
    }
    None
}

fn parse_num_format_switches(args: &[String]) -> (Option<NumberFormat>, Option<String>) {
    let sw = parse_general_switches(args);
    (sw.number_format, sw.picture_num)
}

fn strip_trailing_eq_preserve_switches(rest: &str) -> &str {
    let trimmed = rest.trim();
    for pat in [r"\* MERGEFORMAT", r"\* CHARFORMAT"] {
        if trimmed.len() >= pat.len()
            && trimmed[trimmed.len() - pat.len()..].eq_ignore_ascii_case(pat)
        {
            return trimmed[..trimmed.len() - pat.len()].trim_end();
        }
    }
    trimmed
}

fn collect_positional_tokens_before_switches(
    field_kw: &str,
    raw_args: &[FieldToken],
) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    while idx < raw_args.len() {
        let tok = &raw_args[idx];
        if !tok.was_quoted && tok.value.starts_with('\\') {
            idx += if takes_switch_value(field_kw, &tok.value) {
                2
            } else {
                1
            };
            continue;
        }
        out.push((tok.value.clone(), tok.was_quoted));
        idx += 1;
    }
    out
}

fn split_if_compare_args(raw_args: &[FieldToken]) -> Vec<String> {
    let pos = collect_positional_tokens_before_switches("IF", raw_args);
    let mut out = Vec::with_capacity(pos.len() + 2);
    for (idx, (val, was_quoted)) in pos.into_iter().enumerate() {
        if !was_quoted && idx < 2 && out.len() < 3
            && let Some((lhs, op, rhs)) = split_embedded_compare_op(&val)
        {
            if !lhs.is_empty() {
                out.push(lhs);
            }
            out.push(op);
            if !rhs.is_empty() {
                out.push(rhs);
            }
            continue;
        }
        out.push(val);
    }
    out
}

fn split_embedded_compare_op(tok: &str) -> Option<(String, String, String)> {
    const OPS: [&str; 8] = ["==", "<>", "!=", "<=", ">=", "=", "<", ">"];
    if OPS.contains(&tok) {
        return None;
    }
    for op in OPS {
        if let Some(pos) = tok.find(op) {
            return Some((
                tok[..pos].to_owned(),
                op.to_owned(),
                tok[pos + op.len()..].to_owned(),
            ));
        }
    }
    None
}

fn is_valid_compare_op(op: &str) -> bool {
    matches!(op, "=" | "==" | "<>" | "!=" | "<" | "<=" | ">" | ">=")
}

fn parse_if_field(raw_args: &[FieldToken]) -> FieldKind {
    let args = split_if_compare_args(raw_args);
    if args.len() < 3 || !is_valid_compare_op(&args[1]) {
        return FieldKind::Inert;
    }
    FieldKind::If {
        expr1: args[0].clone(),
        op: args[1].clone(),
        expr2: args[2].clone(),
        true_text: args.get(3).cloned().unwrap_or_default(),
        false_text: args.get(4).cloned().unwrap_or_default(),
    }
}

fn parse_compare_field(raw_args: &[FieldToken]) -> FieldKind {
    let args = split_if_compare_args(raw_args);
    if args.len() < 3 || !is_valid_compare_op(&args[1]) {
        return FieldKind::Inert;
    }
    FieldKind::Compare {
        expr1: args[0].clone(),
        op: args[1].clone(),
        expr2: args[2].clone(),
    }
}

fn parse_mail_merge_cond_field(raw_args: &[FieldToken], is_next_if: bool) -> FieldKind {
    let args = split_if_compare_args(raw_args);
    if args.len() < 3 || !is_valid_compare_op(&args[1]) {
        return FieldKind::Inert;
    }
    let expr1 = args[0].clone();
    let op = args[1].clone();
    let expr2 = args[2].clone();
    if is_next_if {
        FieldKind::NextIf { expr1, op, expr2 }
    } else {
        FieldKind::SkipIf { expr1, op, expr2 }
    }
}

fn parse_set_field(args: &[String]) -> FieldKind {
    let mut pos = Vec::new();
    let mut idx = 0usize;
    while idx < args.len() {
        if args[idx].starts_with('\\') {
            idx += if takes_switch_value("SET", &args[idx]) {
                2
            } else {
                1
            };
            continue;
        }
        pos.push(args[idx].as_str());
        idx += 1;
    }
    let Some(&bookmark) = pos.first() else {
        return FieldKind::Inert;
    };
    if bookmark.trim().is_empty() {
        return FieldKind::Inert;
    }
    let value = if pos.len() > 1 {
        pos[1..].join(" ")
    } else {
        String::new()
    };
    FieldKind::Set {
        bookmark: bookmark.trim().to_owned(),
        value,
    }
}

fn parse_quote_field(args: &[String]) -> FieldKind {
    let mut parts = Vec::new();
    let mut idx = 0usize;
    while idx < args.len() {
        if args[idx].starts_with('\\') {
            idx += if takes_switch_value("QUOTE", &args[idx]) {
                2
            } else {
                1
            };
            continue;
        }
        parts.push(args[idx].as_str());
        idx += 1;
    }
    if parts.is_empty() {
        FieldKind::Inert
    } else {
        FieldKind::Quote {
            text: parts.join(" "),
        }
    }
}

fn parse_ta_field(args: &[String]) -> FieldKind {
    let long_citation = extract_switch_arg(args, "\\l")
        .or_else(|| first_positional_arg("TA", args))
        .unwrap_or_default();
    let short_citation = extract_switch_arg(args, "\\s").filter(|s| !s.trim().is_empty());
    if long_citation.trim().is_empty() && short_citation.is_none() {
        return FieldKind::Inert;
    }
    let category = extract_switch_arg(args, "\\c")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .unwrap_or(1)
        .clamp(1, 16);
    FieldKind::Ta(CollectedTaField {
        long_citation,
        short_citation,
        category,
        bold_page: has_switch_flag(args, "\\b"),
        italic_page: has_switch_flag(args, "\\i"),
        range_bookmark: extract_switch_arg(args, "\\r").filter(|s| !s.trim().is_empty()),
    })
}

/// Parses a `TOA` (Table of Authorities) field instruction into a [`ToaSpec`].
#[must_use]
pub fn parse_toa_spec(raw: &str) -> Option<ToaSpec> {
    match parse_field_instruction(raw) {
        FieldKind::Toa(spec) => Some(spec),
        _ => None,
    }
}

fn parse_listnum_field(args: &[String]) -> FieldKind {
    let name = first_positional_arg("LISTNUM", args)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "NumberDefault".to_owned());
    let level = extract_switch_arg(args, "\\l")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .map(|l| l.clamp(1, 9));
    let start_at = extract_switch_arg(args, "\\s").and_then(|v| v.trim().parse::<u32>().ok());
    FieldKind::ListNum {
        name,
        level,
        start_at,
    }
}

fn decode_cp1252_byte(b: u8) -> char {
    const HIGH: [char; 32] = [
        '\u{20AC}', '\u{FFFD}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{FFFD}',
        '\u{017D}', '\u{FFFD}', '\u{FFFD}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}',
        '\u{2022}', '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}',
        '\u{0153}', '\u{FFFD}', '\u{017E}', '\u{0178}',
    ];
    if (0x80..=0x9F).contains(&b) {
        HIGH[usize::from(b - 0x80)]
    } else {
        char::from(b)
    }
}

fn parse_symbol_field(args: &[String]) -> FieldKind {
    let Some(raw_num) = first_positional_arg("SYMBOL", args) else {
        return FieldKind::Inert;
    };
    let num_str = raw_num.trim();
    let code = if let Some(hex) = num_str.strip_prefix("0x").or_else(|| num_str.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        num_str.parse::<u32>().ok()
    };
    let Some(code) = code else {
        return FieldKind::Inert;
    };
    let font_family = extract_switch_arg(args, "\\f")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control));
    let font_size_pt = extract_switch_arg(args, "\\s")
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|pt| pt.is_finite() && *pt >= 1.0 && *pt <= 1638.0);
    let force_ansi = has_switch_flag(args, "\\a");
    let force_unicode = has_switch_flag(args, "\\u");

    let glyph = if !force_unicode && code <= 255 {
        if let Some(ref fam) = font_family
            && let Some(enc) = rocx_fonts::detect_symbol_encoding(fam)
        {
            rocx_fonts::remap_symbol_char(enc, char::from(code as u8))
        } else if force_ansi {
            decode_cp1252_byte(code as u8)
        } else {
            char::from_u32(code).unwrap_or('\u{FFFD}')
        }
    } else {
        let Some(c) = char::from_u32(code) else {
            return FieldKind::Inert;
        };
        c
    };
    if glyph.is_control() && glyph != '\t' {
        return FieldKind::Inert;
    }
    FieldKind::Symbol {
        glyph,
        font_family,
        font_size_pt,
    }
}

fn normalize_barcode_switch_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .or_else(|| trimmed.strip_prefix('#'))
        .unwrap_or(trimmed);
    rocx_store::normalize_hex_rgb(stripped).ok()
}

fn parse_display_barcode_field(kw: &str, args: &[String]) -> FieldKind {
    let mut positional = Vec::new();
    let mut idx = 0usize;
    while idx < args.len() {
        let tok = &args[idx];
        if tok.starts_with('\\') {
            idx += if takes_switch_value(kw, tok) { 2 } else { 1 };
            continue;
        }
        positional.push(tok.as_str());
        idx += 1;
    }
    let Some(&raw_payload) = positional.first() else {
        return FieldKind::Inert;
    };
    let type_token = positional
        .get(1)
        .copied()
        .unwrap_or(if kw == "BARCODE" { "CODE128" } else { "" });
    let upper_type = type_token.trim().to_ascii_uppercase();
    let (symbology, payload) = match upper_type.as_str() {
        "QR" | "QRCODE" => (BarcodeSymbology::QrCode, raw_payload.to_owned()),
        "CODE128" | "C128" => (BarcodeSymbology::Code128, raw_payload.to_owned()),
        "CODE39" | "C39" => (BarcodeSymbology::Code39, raw_payload.to_owned()),
        "EAN13" | "JAN13" => (BarcodeSymbology::Ean13, raw_payload.to_owned()),
        "UPCA"
            if matches!(raw_payload.len(), 11 | 12)
                && raw_payload.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (BarcodeSymbology::Ean13, format!("0{raw_payload}"))
        }
        "UPCA" => return FieldKind::Inert,
        _ => return FieldKind::Inert,
    };

    let ec_level = extract_switch_arg(args, "\\q")
        .and_then(|s| parse_ec_level_str(&s))
        .unwrap_or(QrErrorCorrection::M);
    let fg_hex = extract_switch_arg(args, "\\f")
        .and_then(|s| normalize_barcode_switch_color(&s))
        .unwrap_or_else(|| "000000".to_owned());
    let bg_hex = extract_switch_arg(args, "\\b")
        .and_then(|s| normalize_barcode_switch_color(&s))
        .or_else(|| Some("FFFFFF".to_owned()));
    let show_human_text = has_switch_flag(args, "\\t");
    let scale_pct = extract_switch_arg(args, "\\s")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(100)
        .clamp(10, 500);
    let (base_w, base_h) = if symbology == BarcodeSymbology::QrCode {
        (DEFAULT_BARCODE_WIDTH_EMU, DEFAULT_BARCODE_HEIGHT_EMU)
    } else {
        (
            DEFAULT_LINEAR_BARCODE_WIDTH_EMU,
            DEFAULT_LINEAR_BARCODE_HEIGHT_EMU,
        )
    };
    let explicit_h_emu = extract_switch_arg(args, "\\h")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .map(|twips| twips.saturating_mul(635).clamp(127_000, 9_144_000));
    let width_emu = (base_w * scale_pct / 100).clamp(127_000, 9_144_000);
    let height_emu = explicit_h_emu.unwrap_or_else(|| (base_h * scale_pct / 100).clamp(127_000, 9_144_000));

    let spec = BarcodeSpec {
        symbology,
        payload,
        ec_level,
        fg_hex,
        bg_hex,
        show_human_text,
        width_emu,
        height_emu,
    };
    if spec.validate().is_err() {
        return FieldKind::Inert;
    }
    FieldKind::DisplayBarcode(spec)
}

fn parse_citation_field(args: &[String]) -> FieldKind {
    let Some(tag) = first_positional_arg("CITATION", args) else {
        return FieldKind::Inert;
    };
    let tag = tag.trim().to_owned();
    if tag.is_empty() {
        return FieldKind::Inert;
    }
    let pages = extract_switch_arg(args, "\\p")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    FieldKind::Citation {
        tag,
        pages,
        suppress_author: has_switch_flag(args, "\\n"),
        suppress_year: has_switch_flag(args, "\\y"),
        suppress_title: has_switch_flag(args, "\\t"),
    }
}

fn parse_seq_field(args: &[String]) -> FieldKind {
    let Some(ident) = first_positional_arg("SEQ", args) else {
        return FieldKind::Inert;
    };
    let (format, picture) = parse_num_format_switches(args);
    let repeat_current = has_switch_flag(args, "\\c");
    let hide = has_switch_flag(args, "\\h");
    let reset_to = extract_switch_arg(args, "\\r").and_then(|v| v.trim().parse::<u32>().ok());
    FieldKind::Seq {
        identifier: ident.to_ascii_uppercase(),
        repeat_current,
        reset_to,
        hide,
        format,
        picture,
    }
}

/// Parses a `TOC` / Table of Figures field instruction into a [`TocSpec`].
#[must_use]
pub fn parse_toc_spec(raw: &str) -> Option<TocSpec> {
    match parse_field_instruction(raw) {
        FieldKind::Toc(spec) => Some(spec),
        _ => None,
    }
}

fn parse_toc_switches(args: &[String]) -> TocSpec {
    let mut spec = TocSpec::default();
    let mut explicit_outline = false;
    let mut explicit_u = false;
    let mut i = 0usize;
    while i < args.len() {
        i += apply_toc_switch(args, i, &mut spec, &mut explicit_outline, &mut explicit_u);
    }
    if !explicit_outline
        && !explicit_u
        && (!spec.custom_styles.is_empty() || spec.caption_label.is_some())
    {
        spec.outline_range = None;
        spec.use_outline_levels = false;
    }
    spec
}

fn apply_toc_switch(
    args: &[String],
    i: usize,
    spec: &mut TocSpec,
    explicit_outline: &mut bool,
    explicit_u: &mut bool,
) -> usize {
    match args[i].to_ascii_lowercase().as_str() {
        "\\o" => {
            if let Some(range) = args.get(i + 1)
                && let Some(parsed) = parse_level_range(range)
            {
                spec.outline_range = Some(parsed);
                *explicit_outline = true;
            }
            2
        }
        "\\u" => {
            spec.use_outline_levels = true;
            *explicit_u = true;
            1
        }
        "\\h" => {
            spec.hyperlinked = true;
            1
        }
        "\\z" => {
            spec.hide_tab_in_web = true;
            1
        }
        "\\n" => {
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('\\')
                && let Some(range) = parse_level_range(next)
            {
                spec.omit_page_levels = Some(range);
                2
            } else {
                spec.omit_page_levels = Some((1, 9));
                1
            }
        }
        "\\t" => {
            if let Some(mapping) = args.get(i + 1) {
                parse_toc_style_map(mapping, &mut spec.custom_styles);
            }
            2
        }
        "\\f" => {
            spec.include_tc = true;
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('\\')
            {
                spec.tc_identifier = Some(next.clone());
                2
            } else {
                1
            }
        }
        "\\c" => {
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('\\')
            {
                spec.caption_label = Some(next.clone());
                spec.include_caption_label_and_number = true;
                2
            } else {
                1
            }
        }
        "\\a" => {
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('\\')
            {
                spec.caption_label = Some(next.clone());
                spec.include_caption_label_and_number = false;
                2
            } else {
                1
            }
        }
        _ => 1,
    }
}

fn parse_level_range(raw: &str) -> Option<(u8, u8)> {
    let trimmed = raw.trim();
    if let Some((a, b)) = trimmed.split_once('-') {
        let min = a.trim().parse::<u8>().ok()?.clamp(1, 9);
        let max = b.trim().parse::<u8>().ok()?.clamp(1, 9);
        return Some((min.min(max), min.max(max)));
    }
    let single = trimmed.parse::<u8>().ok()?.clamp(1, 9);
    Some((single, single))
}

fn parse_toc_style_map(raw: &str, map: &mut BTreeMap<String, u8>) {
    let parts: Vec<&str> = raw.split(',').collect();
    let mut i = 0usize;
    while i + 1 < parts.len() {
        let style = parts[i].trim().to_ascii_lowercase();
        if !style.is_empty()
            && let Ok(lvl) = parts[i + 1].trim().parse::<u8>()
            && (1..=9).contains(&lvl)
        {
            map.insert(style, lvl);
        }
        i += 2;
    }
}

fn parse_tc_field(args: &[String]) -> FieldKind {
    let Some(text) = first_positional_arg("TC", args) else {
        return FieldKind::Inert;
    };
    let level = extract_switch_arg(args, "\\l")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .unwrap_or(1)
        .clamp(1, 9);
    let identifier = extract_switch_arg(args, "\\f");
    FieldKind::Tc {
        text,
        level,
        identifier,
    }
}

/// Splits raw `XE` entry text on unescaped `:` into at most 3 levels (`main`, `sub`, `sub_sub`),
/// decoding `\:`, `\"`, and `\\`.
pub(crate) fn split_xe_levels(raw: &str) -> (String, Option<String>, Option<String>) {
    let mut parts = [String::new(), String::new(), String::new()];
    let mut level = 0usize;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&next) = chars.peek()
                && matches!(next, ':' | '"' | '\\')
            {
                chars.next();
                parts[level].push(next);
                continue;
            }
            parts[level].push(c);
            continue;
        }
        if c == ':' && level < 2 {
            level += 1;
            continue;
        }
        parts[level].push(c);
    }
    let main = std::mem::take(&mut parts[0]);
    let mut sub = (!parts[1].trim().is_empty()).then(|| std::mem::take(&mut parts[1]));
    let mut sub_sub = (!parts[2].trim().is_empty()).then(|| std::mem::take(&mut parts[2]));
    if sub.is_none() && sub_sub.is_some() {
        sub = sub_sub.take();
    }
    (main, sub, sub_sub)
}

fn first_positional_raw_idx(field_kw: &str, args: &[String]) -> Option<usize> {
    let mut idx = 0usize;
    while idx < args.len() {
        let tok = &args[idx];
        if tok.starts_with('\\') {
            idx += if takes_switch_value(field_kw, tok) {
                2
            } else {
                1
            };
            continue;
        }
        return Some(idx);
    }
    None
}

fn parse_xe_field(raw_args: &[FieldToken], args: &[String]) -> FieldKind {
    let Some(pos) = first_positional_raw_idx("XE", args) else {
        return FieldKind::Inert;
    };
    let raw_text = &raw_args[pos].raw_quoted;
    let (main_entry, sub_entry, sub_sub_entry) = split_xe_levels(raw_text);
    let mut joined = main_entry.clone();
    if let Some(ref s) = sub_entry {
        joined.push(':');
        joined.push_str(s);
    }
    if let Some(ref ss) = sub_sub_entry {
        joined.push(':');
        joined.push_str(ss);
    }
    let cross_ref_text = extract_switch_arg(args, "\\t").filter(|s| !s.trim().is_empty());
    let range_bookmark = extract_switch_arg(args, "\\r").filter(|s| !s.trim().is_empty());
    let entry_type = extract_switch_arg(args, "\\f").filter(|s| !s.trim().is_empty());
    FieldKind::Xe {
        text: joined,
        main_entry,
        sub_entry,
        sub_sub_entry,
        cross_ref_text,
        range_bookmark,
        bold_page: has_switch_flag(args, "\\b"),
        italic_page: has_switch_flag(args, "\\i"),
        entry_type,
    }
}

/// Parses an `INDEX` field instruction into an [`IndexSpec`].
#[must_use]
pub fn parse_index_spec(raw: &str) -> Option<IndexSpec> {
    match parse_field_instruction(raw) {
        FieldKind::Index(spec) => Some(spec),
        _ => None,
    }
}

fn parse_index_switches(args: &[String]) -> IndexSpec {
    let mut spec = IndexSpec::default();
    let mut i = 0usize;
    while i < args.len() {
        i += apply_index_switch(args, i, &mut spec);
    }
    spec
}

fn apply_index_switch(args: &[String], i: usize, spec: &mut IndexSpec) -> usize {
    match args[i].to_ascii_lowercase().as_str() {
        "\\c" => {
            if let Some(cols_str) = args.get(i + 1)
                && let Ok(c) = cols_str.trim().parse::<u8>()
            {
                spec.columns = c.clamp(1, 4);
            }
            2
        }
        "\\h" => {
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('\\')
            {
                spec.heading_template = Some(next.clone());
                2
            } else {
                spec.heading_template = Some("A".to_owned());
                1
            }
        }
        "\\e" => {
            if let Some(sep) = args.get(i + 1) {
                spec.separator = sep.clone();
            }
            2
        }
        "\\r" => {
            spec.run_in = true;
            1
        }
        "\\f" => {
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('\\')
                && !next.trim().is_empty()
            {
                spec.entry_type = Some(next.trim().to_owned());
                2
            } else {
                1
            }
        }
        sw if takes_switch_value("INDEX", sw) => 2,
        _ => 1,
    }
}

fn parse_hyperlink_field(args: &[String]) -> FieldKind {
    let local_bm = extract_switch_arg(args, "\\l");
    let url = first_positional_arg("HYPERLINK", args);
    let target = if let Some(u) = url {
        sanitize_hyperlink_url(&u).map(|clean| Arc::from(clean.as_str()))
    } else {
        local_bm.map(|bm| Arc::from(format!("#{bm}")))
    };
    FieldKind::Hyperlink { target }
}

fn detect_field_regions<T>(
    para_tokens: &[&[InlineToken]],
    mut make_region: impl FnMut(&str, usize, usize) -> Option<T>,
) -> Vec<T> {
    let mut regions = Vec::new();
    let mut stack: Vec<(usize, String, bool)> = Vec::new();
    let mut over_depth = 0usize;

    for (p_idx, tokens) in para_tokens.iter().enumerate() {
        for tok in *tokens {
            match tok {
                InlineToken::FldSimple { instr, .. } => {
                    if over_depth == 0
                        && stack.len() < MAX_FIELD_EXPANSION_DEPTH
                        && let Some(r) = make_region(instr, p_idx, p_idx)
                    {
                        regions.push(r);
                    }
                }
                InlineToken::FldChar { kind, .. } => match kind {
                    FldCharKind::Begin => {
                        if stack.len() < MAX_FIELD_EXPANSION_DEPTH {
                            stack.push((p_idx, String::new(), false));
                        } else {
                            over_depth += 1;
                        }
                    }
                    FldCharKind::Separate => {
                        if over_depth == 0
                            && let Some(top) = stack.last_mut()
                        {
                            top.2 = true;
                        }
                    }
                    FldCharKind::End => {
                        if over_depth > 0 {
                            over_depth -= 1;
                        } else if let Some((start_idx, instr, _)) = stack.pop()
                            && let Some(r) = make_region(&instr, start_idx, p_idx)
                        {
                            regions.push(r);
                        }
                    }
                },
                InlineToken::InstrText { text, .. } => {
                    if over_depth == 0
                        && let Some(top) = stack.last_mut()
                        && !top.2
                        && top.1.len() < MAX_FIELD_INSTR_LEN
                    {
                        let rem = MAX_FIELD_INSTR_LEN - top.1.len();
                        if text.len() <= rem {
                            top.1.push_str(text);
                        } else {
                            let mut end = rem;
                            while end > 0 && !text.is_char_boundary(end) {
                                end -= 1;
                            }
                            top.1.push_str(&text[..end]);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    regions
}

/// Detects single-paragraph and cross-paragraph `TOC` field regions across story paragraphs.
#[must_use]
pub fn detect_toc_regions(para_tokens: &[&[InlineToken]]) -> Vec<TocRegion> {
    detect_field_regions(para_tokens, |instr, start_para_idx, end_para_idx| {
        if let FieldKind::Toc(spec) = parse_field_instruction(instr) {
            Some(TocRegion {
                start_para_idx,
                end_para_idx,
                spec,
            })
        } else {
            None
        }
    })
}

/// Detects single-paragraph and cross-paragraph `TOA` field regions across story paragraphs.
#[must_use]
pub fn detect_toa_regions(para_tokens: &[&[InlineToken]]) -> Vec<ToaRegion> {
    detect_field_regions(para_tokens, |instr, start_para_idx, end_para_idx| {
        if let FieldKind::Toa(spec) = parse_field_instruction(instr) {
            Some(ToaRegion {
                start_para_idx,
                end_para_idx,
                spec,
            })
        } else {
            None
        }
    })
}

#[derive(Clone, Copy)]
enum RefDfsState {
    Gray,
    Black { blocked: bool, max_depth: usize },
}

struct RefDfsFrame<'a> {
    node: &'a str,
    neighbors: Vec<&'a str>,
    next_idx: usize,
    any_child_blocked: bool,
    max_child_depth: usize,
}

/// Computes the deterministic set of bookmark names whose `REF` expansion must be blocked
/// because they belong to or reach a directed cycle or exceed `MAX_FIELD_EXPANSION_DEPTH`.
#[must_use]
pub(crate) fn compute_blocked_ref_bookmarks(
    edges: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeSet<String> {
    let mut state: BTreeMap<&str, RefDfsState> = BTreeMap::new();
    let mut blocked = BTreeSet::new();
    for (start, targets) in edges {
        if state.contains_key(start.as_str()) {
            continue;
        }
        if targets.is_empty() {
            state.insert(
                start.as_str(),
                RefDfsState::Black {
                    blocked: false,
                    max_depth: 0,
                },
            );
            continue;
        }
        visit_ref_dfs_component(start.as_str(), edges, &mut state, &mut blocked);
    }
    blocked
}

fn visit_ref_dfs_component<'a>(
    start: &'a str,
    edges: &'a BTreeMap<String, BTreeSet<String>>,
    state: &mut BTreeMap<&'a str, RefDfsState>,
    blocked: &mut BTreeSet<String>,
) {
    let Some(start_targets) = edges.get(start) else {
        return;
    };
    state.insert(start, RefDfsState::Gray);
    let mut stack = vec![RefDfsFrame {
        node: start,
        neighbors: start_targets.iter().map(String::as_str).collect(),
        next_idx: 0,
        any_child_blocked: false,
        max_child_depth: 0,
    }];

    while let Some(frame) = stack.last_mut() {
        if frame.next_idx < frame.neighbors.len() {
            let next = frame.neighbors[frame.next_idx];
            frame.next_idx += 1;
            if let Some(pushed) = inspect_ref_neighbor(frame, next, edges, state) {
                stack.push(pushed);
            }
            continue;
        }
        let finished = stack.pop().expect("DFS frame present");
        let depth = finished.max_child_depth;
        let is_blocked = finished.any_child_blocked || depth > MAX_FIELD_EXPANSION_DEPTH;
        state.insert(
            finished.node,
            RefDfsState::Black {
                blocked: is_blocked,
                max_depth: depth,
            },
        );
        if is_blocked {
            blocked.insert(finished.node.to_owned());
        }
        if let Some(parent) = stack.last_mut() {
            parent.any_child_blocked |= is_blocked;
            parent.max_child_depth = parent.max_child_depth.max(depth.saturating_add(1));
        }
    }
}

fn inspect_ref_neighbor<'a>(
    frame: &mut RefDfsFrame<'a>,
    next: &'a str,
    edges: &'a BTreeMap<String, BTreeSet<String>>,
    state: &mut BTreeMap<&'a str, RefDfsState>,
) -> Option<RefDfsFrame<'a>> {
    match state.get(next).copied() {
        Some(RefDfsState::Gray) => {
            frame.any_child_blocked = true;
            None
        }
        Some(RefDfsState::Black { blocked, max_depth }) => {
            frame.any_child_blocked |= blocked;
            frame.max_child_depth = frame.max_child_depth.max(max_depth.saturating_add(1));
            None
        }
        None => {
            let Some(targets) = edges.get(next) else {
                frame.max_child_depth = frame.max_child_depth.max(1);
                return None;
            };
            if targets.is_empty() {
                state.insert(
                    next,
                    RefDfsState::Black {
                        blocked: false,
                        max_depth: 0,
                    },
                );
                frame.max_child_depth = frame.max_child_depth.max(1);
                return None;
            }
            state.insert(next, RefDfsState::Gray);
            Some(RefDfsFrame {
                node: next,
                neighbors: targets.iter().map(String::as_str).collect(),
                next_idx: 0,
                any_child_blocked: false,
                max_child_depth: 0,
            })
        }
    }
}

/// Bounded field-instruction stack extracting `REF` target bookmark names.
pub(crate) struct RefFieldInstrStack {
    frames: Vec<(String, bool)>,
    over_depth: usize,
}

impl RefFieldInstrStack {
    pub(crate) const fn new() -> Self {
        Self {
            frames: Vec::new(),
            over_depth: 0,
        }
    }

    pub(crate) fn begin(&mut self) {
        if self.frames.len() < MAX_FIELD_EXPANSION_DEPTH {
            self.frames.push((String::new(), false));
        } else {
            self.over_depth += 1;
        }
    }

    pub(crate) fn separate(&mut self) {
        if self.over_depth == 0
            && let Some(top) = self.frames.last_mut()
        {
            top.1 = true;
        }
    }

    pub(crate) fn push_instr(&mut self, text: &str) {
        if self.over_depth == 0
            && let Some(top) = self.frames.last_mut()
            && !top.1
            && top.0.len() < MAX_FIELD_INSTR_LEN
        {
            let rem = MAX_FIELD_INSTR_LEN - top.0.len();
            if text.len() <= rem {
                top.0.push_str(text);
            } else {
                let mut end = rem;
                while end > 0 && !text.is_char_boundary(end) {
                    end -= 1;
                }
                top.0.push_str(&text[..end]);
            }
        }
    }

    pub(crate) fn end(&mut self, out: &mut BTreeSet<String>) {
        if self.over_depth > 0 {
            self.over_depth -= 1;
        } else if let Some((instr, _)) = self.frames.pop() {
            record_ref_target_from_instr(&instr, out);
        }
    }

    pub(crate) fn simple(&self, instr: &str, out: &mut BTreeSet<String>) {
        if self.over_depth == 0 && self.frames.len() < MAX_FIELD_EXPANSION_DEPTH {
            record_ref_target_from_instr(instr, out);
        }
    }

    pub(crate) fn finish(mut self, out: &mut BTreeSet<String>) {
        while let Some((instr, _)) = self.frames.pop() {
            record_ref_target_from_instr(&instr, out);
        }
    }
}

fn record_ref_target_from_instr(instr: &str, out: &mut BTreeSet<String>) {
    if let FieldKind::Ref { bookmark, .. } = parse_field_instruction(instr) {
        out.insert(bookmark);
    }
}

/// Extracts `FieldKind::Ref { bookmark }` targets from simple and complex fields in `tokens`,
/// bounded by `MAX_FIELD_EXPANSION_DEPTH`.
pub(crate) fn collect_ref_targets_from_tokens(tokens: &[InlineToken], out: &mut BTreeSet<String>) {
    let mut stack = RefFieldInstrStack::new();
    for tok in tokens {
        match tok {
            InlineToken::FldSimple { instr, .. } => stack.simple(instr, out),
            InlineToken::FldChar { kind, .. } => match kind {
                FldCharKind::Begin => stack.begin(),
                FldCharKind::Separate => stack.separate(),
                FldCharKind::End => stack.end(out),
            },
            InlineToken::InstrText { text, .. } => stack.push_instr(text),
            _ => {}
        }
    }
    stack.finish(out);
}

struct RefEvalState {
    owned_bookmarks: BTreeSet<String>,
    visited_refs: BTreeSet<String>,
    ref_output_bytes: usize,
}

fn record_citation_positions_since(
    extra_citation_tags: &[String],
    prev_len: usize,
    piece_pos: usize,
    positions: &mut Option<&mut Vec<(usize, String)>>,
) {
    if let Some(dst) = positions.as_deref_mut() {
        for tag in &extra_citation_tags[prev_len..] {
            dst.push((piece_pos, tag.clone()));
        }
    }
}

fn resolve_paragraph_tokens_internal(
    walked: &WalkedParagraph,
    ctx: &mut FieldEvalCtx<'_>,
    citation_positions: Option<&mut Vec<(usize, String)>>,
) -> Vec<ResolvedInlinePiece> {
    let mut ref_state = RefEvalState {
        owned_bookmarks: walked
            .bookmark_spans
            .iter()
            .map(|(name, _, _)| name.clone())
            .collect(),
        visited_refs: BTreeSet::new(),
        ref_output_bytes: 0,
    };
    let mut idx = 0usize;
    resolve_token_slice(
        &walked.tokens,
        &mut idx,
        0,
        ctx,
        &mut ref_state,
        citation_positions,
    )
}

/// Resolves inline tokens of a paragraph into flat pieces, evaluating simple and complex fields
/// bounded by `MAX_FIELD_EXPANSION_DEPTH`.
pub fn resolve_paragraph_tokens(
    walked: &WalkedParagraph,
    ctx: &mut FieldEvalCtx<'_>,
) -> Vec<ResolvedInlinePiece> {
    resolve_paragraph_tokens_internal(walked, ctx, None)
}

/// Resolves inline tokens of a paragraph and records the starting output piece index for each
/// discovered citation tag so nested drawing textboxes can merge citations in document order.
pub fn resolve_paragraph_tokens_with_citation_positions(
    walked: &WalkedParagraph,
    ctx: &mut FieldEvalCtx<'_>,
) -> (Vec<ResolvedInlinePiece>, Vec<(usize, String)>) {
    let mut positions = Vec::new();
    let pieces = resolve_paragraph_tokens_internal(walked, ctx, Some(&mut positions));
    (pieces, positions)
}

fn resolve_token_slice(
    tokens: &[InlineToken],
    idx: &mut usize,
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
    mut citation_positions: Option<&mut Vec<(usize, String)>>,
) -> Vec<ResolvedInlinePiece> {
    let mut out = Vec::new();
    while *idx < tokens.len() {
        let piece_pos = out.len();
        let prev_cite_len = ctx.extra_citation_tags.len();
        let tok = &tokens[*idx];
        match tok {
            InlineToken::FldChar {
                kind: FldCharKind::End,
                ..
            } => {
                *idx += 1;
                break;
            }
            InlineToken::FldChar {
                kind: FldCharKind::Begin,
                utf16_offset,
                legacy_form,
                style,
                node_id,
            } => {
                *idx += 1;
                resolve_complex_field(
                    tokens,
                    idx,
                    ComplexFieldInit {
                        begin_node_id: *node_id,
                        begin_utf16_offset: *utf16_offset,
                        legacy_form: legacy_form.as_ref(),
                        begin_style: style,
                        depth,
                    },
                    ctx,
                    ref_state,
                    &mut out,
                );
            }
            InlineToken::FldSimple {
                node_id,
                instr,
                cached_tokens,
                utf16_start,
                cached_utf16_len,
                style,
                hyperlink,
                revision_decoration,
            } => {
                *idx += 1;
                resolve_simple_field(
                    SimpleFieldInput {
                        node_id: *node_id,
                        instr,
                        cached_tokens,
                        utf16_start: *utf16_start,
                        cached_utf16_len: *cached_utf16_len,
                        style,
                        first_instr_style: None,
                        hyperlink: hyperlink.as_ref(),
                        legacy_form: None,
                        revision_decoration: *revision_decoration,
                    },
                    depth,
                    ctx,
                    ref_state,
                    &mut out,
                );
            }
            other => {
                *idx += 1;
                push_non_field_token(other, &mut out);
            }
        }
        record_citation_positions_since(
            ctx.extra_citation_tags,
            prev_cite_len,
            piece_pos,
            &mut citation_positions,
        );
    }
    out
}

struct ComplexFieldInit<'a> {
    begin_node_id: NodeId,
    begin_utf16_offset: u32,
    legacy_form: Option<&'a LegacyFormField>,
    begin_style: &'a ResolvedRunStyle,
    depth: usize,
}

enum InstrSegment {
    Text(String),
    Complex {
        begin_id: NodeId,
        begin_utf16: u32,
        legacy_form: Option<LegacyFormField>,
        begin_style: ResolvedRunStyle,
        slice_start: usize,
        slice_end: usize,
    },
    Simple(usize),
}

fn resolve_complex_field(
    tokens: &[InlineToken],
    idx: &mut usize,
    init: ComplexFieldInit<'_>,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    let depth = init.depth;
    let mut instr_segments: Vec<InstrSegment> = Vec::new();
    let mut instr_text_len = 0usize;
    let mut first_instr_style: Option<ResolvedRunStyle> = None;
    let mut result_tokens = Vec::new();
    let mut in_result = false;
    let mut start_utf16 = None;
    let mut end_utf16 = None;

    while *idx < tokens.len() {
        let cur_idx = *idx;
        match &tokens[cur_idx] {
            InlineToken::FldChar {
                kind: FldCharKind::End,
                ..
            } => {
                *idx += 1;
                break;
            }
            InlineToken::FldChar {
                kind: FldCharKind::Separate,
                ..
            } => {
                in_result = true;
                *idx += 1;
            }
            InlineToken::FldChar {
                kind: FldCharKind::Begin,
                utf16_offset: nested_offset,
                legacy_form: nested_form,
                style: nested_style,
                node_id: nested_id,
            } => {
                *idx += 1;
                let slice_start = *idx;
                skip_balanced_field(tokens, idx);
                let slice_end = *idx;
                if depth + 1 >= MAX_FIELD_EXPANSION_DEPTH {
                    continue;
                }
                if !in_result {
                    instr_segments.push(InstrSegment::Complex {
                        begin_id: *nested_id,
                        begin_utf16: *nested_offset,
                        legacy_form: nested_form.clone(),
                        begin_style: nested_style.clone(),
                        slice_start,
                        slice_end,
                    });
                } else {
                    let mut nested_out = Vec::new();
                    let mut sub_idx = 0usize;
                    resolve_complex_field(
                        &tokens[slice_start..slice_end],
                        &mut sub_idx,
                        ComplexFieldInit {
                            begin_node_id: *nested_id,
                            begin_utf16_offset: *nested_offset,
                            legacy_form: nested_form.as_ref(),
                            begin_style: nested_style,
                            depth: depth + 1,
                        },
                        ctx,
                        ref_state,
                        &mut nested_out,
                    );
                    push_resolved_pieces_to_cached_tokens(
                        &nested_out,
                        &mut start_utf16,
                        &mut end_utf16,
                        &mut result_tokens,
                    );
                }
            }
            InlineToken::InstrText { text, style } if !in_result => {
                if first_instr_style.is_none() {
                    first_instr_style = Some(style.clone());
                }
                if instr_text_len < MAX_FIELD_INSTR_LEN {
                    let rem = MAX_FIELD_INSTR_LEN - instr_text_len;
                    let chunk = truncate_utf8_bytes_local(text, rem);
                    instr_text_len += chunk.len();
                    instr_segments.push(InstrSegment::Text(chunk.to_owned()));
                }
                *idx += 1;
            }
            InlineToken::FldSimple {
                instr,
                cached_tokens,
                utf16_start,
                cached_utf16_len,
                style,
                hyperlink,
                node_id,
                revision_decoration,
            } if depth + 1 < MAX_FIELD_EXPANSION_DEPTH => {
                *idx += 1;
                if !in_result {
                    instr_segments.push(InstrSegment::Simple(cur_idx));
                } else {
                    let mut nested_out = Vec::new();
                    resolve_simple_field(
                        SimpleFieldInput {
                            node_id: *node_id,
                            instr,
                            cached_tokens,
                            utf16_start: *utf16_start,
                            cached_utf16_len: *cached_utf16_len,
                            style,
                            first_instr_style: None,
                            hyperlink: hyperlink.as_ref(),
                            legacy_form: None,
                            revision_decoration: *revision_decoration,
                        },
                        depth + 1,
                        ctx,
                        ref_state,
                        &mut nested_out,
                    );
                    push_resolved_pieces_to_cached_tokens(
                        &nested_out,
                        &mut start_utf16,
                        &mut end_utf16,
                        &mut result_tokens,
                    );
                }
            }
            other => {
                if in_result {
                    update_range_from_token(other, &mut start_utf16, &mut end_utf16);
                    result_tokens.push(other.clone());
                }
                *idx += 1;
            }
        }
    }

    let utf16_start = start_utf16.unwrap_or(init.begin_utf16_offset);
    let cached_utf16_len = end_utf16.unwrap_or(utf16_start).saturating_sub(utf16_start);
    let result_style =
        first_resolved_token_style(&result_tokens).unwrap_or_else(|| init.begin_style.clone());
    let link = first_token_hyperlink(&result_tokens);
    let result_rev_dec = first_token_revision_decoration(&result_tokens);

    if let Some(cond_kind) = detect_lazy_cond_segments(&instr_segments) {
        let lazy_input = SimpleFieldInput {
            node_id: init.begin_node_id,
            instr: "",
            cached_tokens: &result_tokens,
            utf16_start,
            cached_utf16_len,
            style: &result_style,
            first_instr_style: first_instr_style.as_ref(),
            hyperlink: link.as_ref(),
            legacy_form: init.legacy_form,
            revision_decoration: result_rev_dec,
        };
        match cond_kind {
            LazyCondKind::If => resolve_lazy_if_complex(
                tokens,
                &instr_segments,
                &lazy_input,
                depth,
                ctx,
                ref_state,
                out,
            ),
            LazyCondKind::NextIf | LazyCondKind::SkipIf => resolve_lazy_mail_merge_cond(
                LazyMailMergeInstr {
                    kind: cond_kind,
                    segments: &instr_segments,
                },
                tokens,
                &lazy_input,
                depth,
                ctx,
                ref_state,
                out,
            ),
        }
        return;
    }

    let instr_buf = evaluate_instr_segments(
        tokens,
        &instr_segments,
        depth,
        ctx,
        ref_state,
    );
    resolve_simple_field(
        SimpleFieldInput {
            node_id: init.begin_node_id,
            instr: &instr_buf,
            cached_tokens: &result_tokens,
            utf16_start,
            cached_utf16_len,
            style: &result_style,
            first_instr_style: first_instr_style.as_ref(),
            hyperlink: link.as_ref(),
            legacy_form: init.legacy_form,
            revision_decoration: result_rev_dec,
        },
        depth,
        ctx,
        ref_state,
        out,
    );
}

fn truncate_utf8_bytes_local(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn eval_single_instr_segment(
    tokens: &[InlineToken],
    seg: &InstrSegment,
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
) -> Vec<ResolvedInlinePiece> {
    let mut nested_out = Vec::new();
    match seg {
        InstrSegment::Text(_) => {}
        InstrSegment::Complex {
            begin_id,
            begin_utf16,
            legacy_form,
            begin_style,
            slice_start,
            slice_end,
        } => {
            if depth + 1 < MAX_FIELD_EXPANSION_DEPTH {
                let mut sub_idx = 0usize;
                resolve_complex_field(
                    &tokens[*slice_start..*slice_end],
                    &mut sub_idx,
                    ComplexFieldInit {
                        begin_node_id: *begin_id,
                        begin_utf16_offset: *begin_utf16,
                        legacy_form: legacy_form.as_ref(),
                        begin_style,
                        depth: depth + 1,
                    },
                    ctx,
                    ref_state,
                    &mut nested_out,
                );
            }
        }
        InstrSegment::Simple(tok_idx) => {
            if depth + 1 < MAX_FIELD_EXPANSION_DEPTH
                && let Some(InlineToken::FldSimple {
                    node_id,
                    instr,
                    cached_tokens,
                    utf16_start,
                    cached_utf16_len,
                    style,
                    hyperlink,
                    revision_decoration,
                }) = tokens.get(*tok_idx)
            {
                resolve_simple_field(
                    SimpleFieldInput {
                        node_id: *node_id,
                        instr,
                        cached_tokens,
                        utf16_start: *utf16_start,
                        cached_utf16_len: *cached_utf16_len,
                        style,
                        first_instr_style: None,
                        hyperlink: hyperlink.as_ref(),
                        legacy_form: None,
                        revision_decoration: *revision_decoration,
                    },
                    depth + 1,
                    ctx,
                    ref_state,
                    &mut nested_out,
                );
            }
        }
    }
    nested_out
}

fn evaluate_instr_segments(
    tokens: &[InlineToken],
    segments: &[InstrSegment],
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
) -> String {
    let mut out = String::new();
    for seg in segments {
        match seg {
            InstrSegment::Text(t) => out.push_str(t),
            _ => {
                let pieces = eval_single_instr_segment(tokens, seg, depth, ctx, ref_state);
                append_resolved_text(&pieces, &mut out);
            }
        }
        if out.len() >= MAX_FIELD_INSTR_LEN {
            out.truncate(truncate_utf8_bytes_local(&out, MAX_FIELD_INSTR_LEN).len());
            break;
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LazyCondKind {
    If,
    NextIf,
    SkipIf,
}

fn detect_lazy_cond_segments(segments: &[InstrSegment]) -> Option<LazyCondKind> {
    let has_sub = segments
        .iter()
        .any(|s| !matches!(s, InstrSegment::Text(_)));
    if !has_sub {
        return None;
    }
    let mut head = String::new();
    for seg in segments {
        match seg {
            InstrSegment::Text(t) => {
                head.push_str(t);
                if head.trim_start().len() >= 8 {
                    break;
                }
            }
            _ => break,
        }
    }
    let kw = head
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    match kw.as_str() {
        "IF" => Some(LazyCondKind::If),
        "NEXTIF" => Some(LazyCondKind::NextIf),
        "SKIPIF" => Some(LazyCondKind::SkipIf),
        _ => None,
    }
}

struct LazyMailMergeInstr<'a> {
    kind: LazyCondKind,
    segments: &'a [InstrSegment],
}

fn resolve_lazy_mail_merge_cond(
    instr: LazyMailMergeInstr<'_>,
    tokens: &[InlineToken],
    input: &SimpleFieldInput<'_>,
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    if ctx.mail_merge_preview.is_none() || depth >= MAX_FIELD_EXPANSION_DEPTH {
        emit_cached_tokens(input.cached_tokens, out);
        return;
    }
    if let Some(if_tokens) = tokenize_if_segments(instr.segments) {
        let (pos, _) = split_if_switches_and_positional(if_tokens);
        if pos.len() >= 2
            && let Some((cond, _)) = resolve_if_condition(tokens, &pos, depth, ctx, ref_state)
            && cond
        {
            match instr.kind {
                LazyCondKind::NextIf => {
                    ctx.runtime.mail_merge_record_offset =
                        ctx.runtime.mail_merge_record_offset.saturating_add(1);
                }
                LazyCondKind::SkipIf => {
                    ctx.runtime.mail_merge_skipped = true;
                }
                LazyCondKind::If => {}
            }
        }
    }
    emit_zero_width_hidden(input, out);
}

enum IfPart<'a> {
    Lit(String),
    Seg(&'a InstrSegment),
}

struct IfToken<'a> {
    parts: Vec<IfPart<'a>>,
    was_quoted: bool,
}

fn push_if_lit<'a>(parts: &mut Vec<IfPart<'a>>, buf: &mut String) {
    if !buf.is_empty() {
        parts.push(IfPart::Lit(std::mem::take(buf)));
    }
}

fn tokenize_if_segments<'a>(segments: &'a [InstrSegment]) -> Option<Vec<IfToken<'a>>> {
    let mut out: Vec<IfToken<'a>> = Vec::new();
    let mut in_quotes = false;
    let mut cur_parts: Vec<IfPart<'a>> = Vec::new();
    let mut buf = String::new();

    for seg in segments {
        if out.len() >= MAX_FIELD_TOKENS {
            break;
        }
        match seg {
            InstrSegment::Text(t) => {
                let mut chars = t.chars().peekable();
                while let Some(ch) = chars.next() {
                    if in_quotes {
                        if ch == '"' {
                            push_if_lit(&mut cur_parts, &mut buf);
                            out.push(IfToken {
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
                            push_if_lit(&mut cur_parts, &mut buf);
                            out.push(IfToken {
                                parts: std::mem::take(&mut cur_parts),
                                was_quoted: false,
                            });
                        }
                    } else if ch == '"'
                        && ((buf.is_empty() && cur_parts.is_empty())
                            || ends_with_compare_op(&buf))
                    {
                        if !buf.is_empty() || !cur_parts.is_empty() {
                            push_if_lit(&mut cur_parts, &mut buf);
                            out.push(IfToken {
                                parts: std::mem::take(&mut cur_parts),
                                was_quoted: false,
                            });
                        }
                        in_quotes = true;
                    } else if ch == '\\' {
                        if !buf.is_empty() || !cur_parts.is_empty() {
                            push_if_lit(&mut cur_parts, &mut buf);
                            out.push(IfToken {
                                parts: std::mem::take(&mut cur_parts),
                                was_quoted: false,
                            });
                        }
                        buf.push('\\');
                        if let Some(next) = chars.next() {
                            buf.push(next);
                        }
                        push_if_lit(&mut cur_parts, &mut buf);
                        out.push(IfToken {
                            parts: std::mem::take(&mut cur_parts),
                            was_quoted: false,
                        });
                    } else {
                        buf.push(ch);
                    }
                }
            }
            sub => {
                push_if_lit(&mut cur_parts, &mut buf);
                cur_parts.push(IfPart::Seg(sub));
            }
        }
    }
    if in_quotes {
        return None;
    }
    if !buf.is_empty() || !cur_parts.is_empty() {
        push_if_lit(&mut cur_parts, &mut buf);
        out.push(IfToken {
            parts: cur_parts,
            was_quoted: false,
        });
    }
    Some(out)
}

fn eval_if_token_text(
    tokens: &[InlineToken],
    tok: &IfToken<'_>,
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
) -> String {
    let mut s = String::new();
    for part in &tok.parts {
        match part {
            IfPart::Lit(t) => s.push_str(t),
            IfPart::Seg(seg) => {
                let pieces = eval_single_instr_segment(tokens, seg, depth, ctx, ref_state);
                append_resolved_text(&pieces, &mut s);
            }
        }
    }
    s
}

fn split_if_switches_and_positional<'a>(
    if_tokens: Vec<IfToken<'a>>,
) -> (Vec<IfToken<'a>>, GeneralFieldSwitches) {
    let mut pos = Vec::new();
    let mut sw_args = Vec::new();
    let mut i = 1usize; // skip "IF"
    while i < if_tokens.len() {
        let tok = &if_tokens[i];
        if !tok.was_quoted
            && tok.parts.len() == 1
            && let IfPart::Lit(ref s) = tok.parts[0]
            && s.starts_with('\\')
        {
            sw_args.push(s.clone());
            if takes_switch_value("IF", s)
                && let Some(next) = if_tokens.get(i + 1)
                && next.parts.len() == 1
                && let IfPart::Lit(ref ns) = next.parts[0]
            {
                sw_args.push(ns.clone());
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        pos.push(IfToken {
            parts: if_tokens[i]
                .parts
                .iter()
                .map(|p| match p {
                    IfPart::Lit(s) => IfPart::Lit(s.clone()),
                    IfPart::Seg(seg) => IfPart::Seg(seg),
                })
                .collect(),
            was_quoted: tok.was_quoted,
        });
        i += 1;
    }
    let switches = parse_general_switches(&sw_args);
    (pos, switches)
}

fn ends_with_compare_op(buf: &str) -> bool {
    buf.ends_with("==")
        || buf.ends_with("<>")
        || buf.ends_with("!=")
        || buf.ends_with("<=")
        || buf.ends_with(">=")
        || buf.ends_with('=')
        || buf.ends_with('<')
        || buf.ends_with('>')
}

fn resolve_if_condition(
    tokens: &[InlineToken],
    pos: &[IfToken<'_>],
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
) -> Option<(bool, usize)> {
    let expr1 = eval_if_token_text(tokens, &pos[0], depth, ctx, ref_state);
    if !pos[0].was_quoted
        && let Some((lhs, emb_op, rhs)) = split_embedded_compare_op(&expr1)
    {
        if !rhs.is_empty() {
            return eval_compare_condition(&lhs, &emb_op, &rhs).map(|c| (c, 1));
        }
        let op_or_rhs = eval_if_token_text(tokens, pos.get(1)?, depth, ctx, ref_state);
        return eval_compare_condition(&lhs, &emb_op, &op_or_rhs).map(|c| (c, 2));
    }
    let op_tok = eval_if_token_text(tokens, pos.get(1)?, depth, ctx, ref_state);
    let op_trim = op_tok.trim();
    if is_valid_compare_op(op_trim) {
        let expr2 = eval_if_token_text(tokens, pos.get(2)?, depth, ctx, ref_state);
        return eval_compare_condition(&expr1, op_trim, &expr2).map(|c| (c, 3));
    }
    if !pos[1].was_quoted
        && let Some((lhs2, emb_op2, rhs2)) = split_embedded_compare_op(&op_tok)
        && lhs2.is_empty()
        && !rhs2.is_empty()
    {
        return eval_compare_condition(&expr1, &emb_op2, &rhs2).map(|c| (c, 2));
    }
    None
}

fn apply_charformat_to_pieces(pieces: &mut [ResolvedInlinePiece], style: &ResolvedRunStyle) {
    for p in pieces {
        match p {
            ResolvedInlinePiece::Text { style: s, .. }
            | ResolvedInlinePiece::Hidden { style: s, .. }
            | ResolvedInlinePiece::Tab { style: s, .. }
            | ResolvedInlinePiece::Break { style: s, .. }
            | ResolvedInlinePiece::SoftHyphen { style: s, .. }
            | ResolvedInlinePiece::Drawing { style: s, .. }
            | ResolvedInlinePiece::Math { style: s, .. }
            | ResolvedInlinePiece::AttachmentCard { style: s, .. }
            | ResolvedInlinePiece::Ruby { style: s, .. }
            | ResolvedInlinePiece::NoteReference { style: s, .. }
            | ResolvedInlinePiece::NoteSeparator { style: s, .. }
            | ResolvedInlinePiece::BidiControl { style: s, .. }
            | ResolvedInlinePiece::Barcode { style: s, .. } => *s = style.clone(),
        }
    }
}

fn resolve_lazy_if_complex(
    tokens: &[InlineToken],
    segments: &[InstrSegment],
    input: &SimpleFieldInput<'_>,
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    if depth >= MAX_FIELD_EXPANSION_DEPTH {
        emit_cached_tokens(input.cached_tokens, out);
        return;
    }
    let Some(if_tokens) = tokenize_if_segments(segments) else {
        emit_cached_tokens(input.cached_tokens, out);
        return;
    };
    let (pos, switches) = split_if_switches_and_positional(if_tokens);
    if pos.len() < 2 {
        emit_cached_tokens(input.cached_tokens, out);
        return;
    }
    let Some((cond, branch_start)) = resolve_if_condition(tokens, &pos, depth, ctx, ref_state)
    else {
        emit_cached_tokens(input.cached_tokens, out);
        return;
    };

    let chosen_opt = if cond {
        pos.get(branch_start)
    } else {
        pos.get(branch_start + 1)
    };
    let Some(chosen) = chosen_opt else {
        emit_zero_width_hidden(input, out);
        return;
    };

    let has_text_switches = switches.number_format.is_some()
        || switches.picture_num.is_some()
        || switches.picture_date.is_some()
        || switches.case_transform.is_some();

    if !has_text_switches
        && chosen.parts.len() == 1
        && let IfPart::Seg(seg) = chosen.parts[0]
    {
        if depth + 1 >= MAX_FIELD_EXPANSION_DEPTH {
            emit_cached_tokens(input.cached_tokens, out);
            return;
        }
        let mut pieces = eval_single_instr_segment(tokens, seg, depth, ctx, ref_state);
        if switches.preserve_format == Some(FieldPreserveFormat::CharFormat) {
            let eff_style = effective_field_style(input, &switches);
            apply_charformat_to_pieces(&mut pieces, &eff_style);
        }
        if pieces.is_empty() {
            emit_zero_width_hidden(input, out);
        } else {
            out.extend(pieces);
        }
        return;
    }

    let raw_text = eval_if_token_text(tokens, chosen, depth, ctx, ref_state);
    let final_text = apply_general_switches_to_text(raw_text, &switches, true);
    let eff_style = effective_field_style(input, &switches);
    push_field_result_text_with_style(input, eff_style, final_text, out);
}

fn first_token_revision_decoration(tokens: &[InlineToken]) -> Option<RevisionDecoration> {
    tokens.iter().find_map(|tok| match tok {
        InlineToken::Text {
            revision_decoration,
            ..
        }
        | InlineToken::Tab {
            revision_decoration,
            ..
        }
        | InlineToken::PositionalTab {
            revision_decoration,
            ..
        }
        | InlineToken::Break {
            revision_decoration,
            ..
        }
        | InlineToken::SoftHyphen {
            revision_decoration,
            ..
        }
        | InlineToken::Drawing {
            revision_decoration,
            ..
        }
        | InlineToken::EmbeddedObject {
            revision_decoration,
            ..
        }
        | InlineToken::Ruby {
            revision_decoration,
            ..
        }
        | InlineToken::Math {
            revision_decoration,
            ..
        }
        | InlineToken::NoteReference {
            revision_decoration,
            ..
        }
        | InlineToken::NoteSeparator {
            revision_decoration,
            ..
        }
        | InlineToken::Symbol {
            revision_decoration,
            ..
        }
        | InlineToken::FldSimple {
            revision_decoration,
            ..
        } => *revision_decoration,
        _ => None,
    })
}

fn push_resolved_pieces_to_cached_tokens(
    pieces: &[ResolvedInlinePiece],
    start: &mut Option<u32>,
    end: &mut Option<u32>,
    out_tokens: &mut Vec<InlineToken>,
) {
    for piece in pieces {
        push_piece_as_token_range(piece, start, end);
        match piece {
            ResolvedInlinePiece::Text {
                node_id,
                text,
                utf16_start,
                utf16_len,
                style,
                hyperlink,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::Text {
                node_id: *node_id,
                text: text.clone(),
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
                hyperlink: hyperlink.clone(),
                vanish: false,
                bidi_dir: None,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::Hidden {
                node_id,
                utf16_start,
                utf16_len,
                style,
            } => out_tokens.push(InlineToken::Text {
                node_id: *node_id,
                text: String::new(),
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
                hyperlink: None,
                vanish: true,
                bidi_dir: None,
                revision_decoration: None,
            }),
            ResolvedInlinePiece::Tab {
                node_id,
                utf16_start,
                style,
                hyperlink,
                positional,
                revision_decoration,
                ..
            } => {
                if let Some(spec) = positional {
                    out_tokens.push(InlineToken::PositionalTab {
                        node_id: *node_id,
                        utf16_start: *utf16_start,
                        spec: *spec,
                        style: style.clone(),
                        hyperlink: hyperlink.clone(),
                        vanish: false,
                        revision_decoration: *revision_decoration,
                    });
                } else {
                    out_tokens.push(InlineToken::Tab {
                        node_id: *node_id,
                        utf16_start: *utf16_start,
                        style: style.clone(),
                        hyperlink: hyperlink.clone(),
                        vanish: false,
                        revision_decoration: *revision_decoration,
                    });
                }
            }
            ResolvedInlinePiece::Break {
                node_id,
                kind,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::Break {
                node_id: *node_id,
                kind: *kind,
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::SoftHyphen {
                node_id,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::SoftHyphen {
                node_id: *node_id,
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::Drawing {
                node_id,
                element,
                is_anchored,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::Drawing {
                node_id: *node_id,
                element: Arc::clone(element),
                is_anchored: *is_anchored,
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::Math {
                node_id,
                element,
                is_display,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::Math {
                node_id: *node_id,
                element: Arc::clone(element),
                is_display: *is_display,
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::AttachmentCard {
                node_id,
                element,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::EmbeddedObject {
                node_id: *node_id,
                element: Arc::clone(element),
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::Ruby {
                node_id,
                data,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::Ruby {
                node_id: *node_id,
                data: Arc::clone(data),
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::NoteReference {
                node_id,
                note_id,
                is_footnote,
                custom_mark_follows,
                is_note_ref_marker,
                utf16_start,
                utf16_len,
                style,
                hyperlink,
                revision_decoration,
            } => out_tokens.push(InlineToken::NoteReference {
                node_id: *node_id,
                note_id: *note_id,
                is_footnote: *is_footnote,
                custom_mark_follows: *custom_mark_follows,
                is_note_ref_marker: *is_note_ref_marker,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
                hyperlink: hyperlink.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::NoteSeparator {
                node_id,
                is_continuation,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::NoteSeparator {
                node_id: *node_id,
                is_continuation: *is_continuation,
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::BidiControl {
                node_id,
                utf16_start,
                dir,
                style,
                ..
            } => out_tokens.push(InlineToken::BidiControl {
                node_id: *node_id,
                utf16_offset: *utf16_start,
                dir: *dir,
                style: style.clone(),
            }),
            ResolvedInlinePiece::Barcode { .. } => {}
        }
    }
}

struct SimpleFieldInput<'a> {
    node_id: NodeId,
    instr: &'a str,
    cached_tokens: &'a [InlineToken],
    utf16_start: u32,
    cached_utf16_len: u32,
    style: &'a ResolvedRunStyle,
    first_instr_style: Option<&'a ResolvedRunStyle>,
    hyperlink: Option<&'a Arc<str>>,
    legacy_form: Option<&'a LegacyFormField>,
    revision_decoration: Option<RevisionDecoration>,
}

fn effective_field_style(
    input: &SimpleFieldInput<'_>,
    switches: &GeneralFieldSwitches,
) -> ResolvedRunStyle {
    if switches.preserve_format == Some(FieldPreserveFormat::CharFormat)
        && let Some(instr_style) = input.first_instr_style
    {
        return instr_style.clone();
    }
    input.style.clone()
}

fn resolve_simple_field(
    input: SimpleFieldInput<'_>,
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    if depth >= MAX_FIELD_EXPANSION_DEPTH {
        emit_cached_tokens(input.cached_tokens, out);
        return;
    }
    if let Some(override_val) = lookup_override(ctx.field_overrides, input.instr) {
        push_field_result_text(&input, override_val.to_owned(), out);
        return;
    }

    let switches = tokenize_field_args(input.instr.trim())
        .map(|toks| parse_general_switches(toks.get(1..).unwrap_or(&[])))
        .unwrap_or_default();
    let eff_style = effective_field_style(&input, &switches);
    let kind = parse_field_instruction(input.instr);
    match kind {
        FieldKind::Tc {
            text,
            level,
            identifier,
        } => {
            ctx.extra_tc_entries.push((text, level, identifier));
            emit_zero_width_hidden(&input, out);
        }
        FieldKind::Xe {
            text,
            main_entry,
            sub_entry,
            sub_sub_entry,
            cross_ref_text,
            range_bookmark,
            bold_page,
            italic_page,
            entry_type,
        } => {
            ctx.extra_xe_entries.push(CollectedXeField {
                text,
                main_entry,
                sub_entry,
                sub_sub_entry,
                cross_ref_text,
                range_bookmark,
                bold_page,
                italic_page,
                entry_type,
            });
            emit_zero_width_hidden(&input, out);
        }
        FieldKind::Ta(ta) => {
            ctx.runtime.extra_ta_entries.push(ta);
            emit_zero_width_hidden(&input, out);
        }
        FieldKind::Symbol {
            glyph,
            font_family,
            font_size_pt,
        } => {
            let mut sym_style = eff_style;
            if let Some(fam) = font_family {
                sym_style.font_family = Some(Arc::from(fam.as_str()));
            }
            if let Some(pt) = font_size_pt {
                sym_style.font_size_pt = pt;
            }
            let text = apply_general_switches_to_text(glyph.to_string(), &switches, false);
            push_field_result_text_with_style(&input, sym_style, text, out);
        }
        FieldKind::Eq { nodes } => {
            let omath_el = eq_nodes_to_omml_element(&nodes, input.node_id);
            out.push(ResolvedInlinePiece::Math {
                node_id: input.node_id,
                element: omath_el,
                is_display: false,
                utf16_start: input.utf16_start,
                utf16_len: input.cached_utf16_len,
                style: eff_style,
                revision_decoration: input.revision_decoration,
            });
        }
        FieldKind::DisplayBarcode(spec) => {
            out.push(ResolvedInlinePiece::Barcode {
                node_id: input.node_id,
                spec,
                utf16_start: input.utf16_start,
                utf16_len: input.cached_utf16_len,
                style: eff_style,
                hyperlink: input.hyperlink.cloned(),
                revision_decoration: input.revision_decoration,
            });
        }
        FieldKind::Hyperlink { target } => {
            let link = target.or_else(|| input.hyperlink.cloned());
            for tok in input.cached_tokens {
                let mut tmp = Vec::new();
                push_non_field_token(tok, &mut tmp);
                for mut p in tmp {
                    if let ResolvedInlinePiece::Text { hyperlink, .. } = &mut p
                        && hyperlink.is_none()
                    {
                        *hyperlink = link.clone();
                    }
                    out.push(p);
                }
            }
        }
        FieldKind::Toc(_)
        | FieldKind::Toa(_)
        | FieldKind::Index(_)
        | FieldKind::Bibliography => {
            // Standalone TOC/TOA/INDEX/BIBLIOGRAPHY regions keep cached non-chrome runs during inline resolution.
            emit_cached_tokens(input.cached_tokens, out);
        }
        FieldKind::Inert => {
            emit_cached_tokens(input.cached_tokens, out);
        }
        other => {
            if let Some(evaluated) =
                evaluate_dynamic_field(&other, &switches, &input, ctx, ref_state)
            {
                let is_self_stat = matches!(
                    other,
                    FieldKind::NumWords { .. } | FieldKind::NumChars { .. }
                );
                let apply_num_date = !matches!(
                    other,
                    FieldKind::Page { .. }
                        | FieldKind::NumPages { .. }
                        | FieldKind::SectionPages { .. }
                        | FieldKind::Section { .. }
                        | FieldKind::Date { .. }
                        | FieldKind::CreateDate { .. }
                        | FieldKind::SaveDate { .. }
                        | FieldKind::PrintDate { .. }
                        | FieldKind::Time { .. }
                        | FieldKind::Seq { .. }
                        | FieldKind::PageRef { .. }
                        | FieldKind::NumWords { .. }
                        | FieldKind::NumChars { .. }
                        | FieldKind::EditTime { .. }
                        | FieldKind::RevNum { .. }
                        | FieldKind::FileSize { .. }
                        | FieldKind::Formula { .. }
                        | FieldKind::MergeRec { .. }
                        | FieldKind::MergeSeq { .. }
                );
                let formatted = if matches!(other, FieldKind::MergeField(_)) {
                    evaluated
                } else {
                    apply_general_switches_to_text(evaluated, &switches, apply_num_date)
                };
                if is_self_stat && !formatted.is_empty() {
                    ctx.runtime.self_stat_words = ctx
                        .runtime
                        .self_stat_words
                        .saturating_add(formatted.split_whitespace().count() as u64);
                    ctx.runtime.self_stat_chars = ctx.runtime.self_stat_chars.saturating_add(
                        formatted.chars().filter(|c| !c.is_whitespace()).count() as u64,
                    );
                }
                if !formatted.is_empty() {
                    let kind = if matches!(other, FieldKind::FormCheckBox | FieldKind::FormDropDown)
                    {
                        PositionedRunKind::SdtControl
                    } else {
                        PositionedRunKind::FieldResult
                    };
                    let hyperlink = resolved_field_hyperlink(&other, input.hyperlink);
                    push_multiline_field_result(
                        &input,
                        eff_style,
                        hyperlink,
                        kind,
                        &formatted,
                        out,
                    );
                } else {
                    emit_zero_width_hidden(&input, out);
                }
            } else {
                emit_cached_tokens(input.cached_tokens, out);
            }
        }
    }
}

fn resolved_field_hyperlink(kind: &FieldKind, fallback: Option<&Arc<str>>) -> Option<Arc<str>> {
    match kind {
        FieldKind::Ref {
            bookmark,
            hyperlink: true,
            ..
        }
        | FieldKind::PageRef {
            bookmark,
            hyperlink: true,
            ..
        }
        | FieldKind::NoteRef {
            bookmark,
            hyperlink: true,
            ..
        } => fallback
            .cloned()
            .or_else(|| Some(Arc::from(format!("#{bookmark}")))),
        _ => fallback.cloned(),
    }
}

fn extract_seq_raw_label(instr: &str, fallback: &str) -> String {
    let trimmed = instr.trim();
    let mut split = trimmed.splitn(2, char::is_whitespace);
    let _kw = split.next();
    let rest = split.next().unwrap_or("");
    tokenize_field_args(rest)
        .and_then(|args| first_positional_arg("SEQ", &args))
        .unwrap_or_else(|| fallback.to_owned())
}

fn resolve_relative_position(bm: &BookmarkPageLocation, ctx: &FieldEvalCtx<'_>) -> Option<String> {
    if let (Some(target_ord), Some(curr_id)) = (
        ctx.settlement.paragraph_order.get(&bm.paragraph_id),
        ctx.current_paragraph_id,
    ) && let Some(curr_ord) = ctx.settlement.paragraph_order.get(&curr_id)
    {
        if target_ord < curr_ord {
            return Some("above".to_owned());
        }
        if target_ord > curr_ord {
            return Some("below".to_owned());
        }
    }
    if bm.page_index < ctx.page_info.page_index {
        Some("above".to_owned())
    } else if bm.page_index > ctx.page_info.page_index {
        Some("below".to_owned())
    } else {
        None
    }
}

fn lookup_set_or_bookmark_text(name: &str, ctx: &FieldEvalCtx<'_>) -> Option<String> {
    if let Some(v) = ctx.runtime.set_variables.get(name) {
        return Some(v.clone());
    }
    if let Some((_, v)) = ctx
        .runtime
        .set_variables
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
    {
        return Some(v.clone());
    }
    if let Some(v) = ctx.settlement.set_variables.get(name) {
        return Some(v.clone());
    }
    ctx.settlement
        .set_variables
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
}

fn evaluate_ref_field(
    bookmark: &str,
    relative_position: bool,
    ctx: &FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
) -> Option<String> {
    if ctx.settlement.blocked_ref_bookmarks.contains(bookmark)
        || ref_state.owned_bookmarks.contains(bookmark)
    {
        return None;
    }
    if !relative_position && let Some(set_val) = lookup_set_or_bookmark_text(bookmark, ctx) {
        if !ref_state.visited_refs.insert(bookmark.to_owned()) {
            return None;
        }
        if ref_state.ref_output_bytes.saturating_add(set_val.len()) > MAX_PARAGRAPH_REF_OUTPUT_BYTES
        {
            return None;
        }
        ref_state.ref_output_bytes = ref_state.ref_output_bytes.saturating_add(set_val.len());
        return Some(set_val);
    }
    let bm = ctx.settlement.bookmarks.get(bookmark)?;
    if relative_position {
        return resolve_relative_position(bm, ctx);
    }
    if !ref_state.visited_refs.insert(bookmark.to_owned()) {
        return None;
    }
    if ref_state.ref_output_bytes.saturating_add(bm.text.len()) > MAX_PARAGRAPH_REF_OUTPUT_BYTES {
        return None;
    }
    ref_state.ref_output_bytes = ref_state.ref_output_bytes.saturating_add(bm.text.len());
    Some(bm.text.clone())
}

fn evaluate_pageref_field(
    bookmark: &str,
    format: Option<NumberFormat>,
    relative_position: bool,
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    let bm = ctx.settlement.bookmarks.get(bookmark)?;
    if relative_position {
        return resolve_relative_position(bm, ctx);
    }
    let target_info = ctx.settlement.paragraph_pages.get(&bm.paragraph_id);
    let page_num = target_info.map_or_else(
        || {
            bm.display_page_number
                .trim()
                .parse::<u32>()
                .unwrap_or((bm.page_index + 1) as u32)
        },
        |info| info.display_page_number,
    );
    Some(if let Some(fmt) = format {
        let base = fmt.format_value(page_num);
        if let Some(prefix) = target_info.and_then(|i| i.chapter_prefix.as_deref()) {
            format!("{prefix}{base}")
        } else {
            base
        }
    } else {
        bm.display_page_number.clone()
    })
}

fn evaluate_noteref_field(
    bookmark: &str,
    relative_position: bool,
    input: &SimpleFieldInput<'_>,
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    let bm = ctx.settlement.bookmarks.get(bookmark)?;
    if relative_position {
        return resolve_relative_position(bm, ctx);
    }
    let cached = tokens_plain_text(input.cached_tokens);
    if !cached.is_empty() {
        Some(cached)
    } else {
        None
    }
}

fn evaluate_dynamic_field(
    kind: &FieldKind,
    switches: &GeneralFieldSwitches,
    input: &SimpleFieldInput<'_>,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
) -> Option<String> {
    match kind {
        FieldKind::Page { format, picture } => {
            let base = format_number_or_picture(
                ctx.page_info.display_page_number,
                (*format).unwrap_or(ctx.page_info.page_number_format),
                picture.as_deref(),
            );
            Some(if let Some(prefix) = &ctx.page_info.chapter_prefix {
                format!("{prefix}{base}")
            } else {
                base
            })
        }
        FieldKind::NumPages { format, picture } => {
            let val = if ctx.is_pass_two {
                ctx.settlement.total_pages.max(1) as u32
            } else {
                1
            };
            Some(format_number_or_picture(
                val,
                (*format).unwrap_or(NumberFormat::Decimal),
                picture.as_deref(),
            ))
        }
        FieldKind::SectionPages { format, picture } => {
            let val = if ctx.is_pass_two {
                ctx.page_info.section_page_count.max(1) as u32
            } else {
                1
            };
            Some(format_number_or_picture(
                val,
                (*format).unwrap_or(NumberFormat::Decimal),
                picture.as_deref(),
            ))
        }
        FieldKind::Section { format, picture } => Some(format_number_or_picture(
            (ctx.page_info.section_index + 1) as u32,
            (*format).unwrap_or(NumberFormat::Decimal),
            picture.as_deref(),
        )),
        FieldKind::Date { picture } => ctx
            .reference_datetime
            .map(|dt| format_datetime(dt, picture.as_deref().unwrap_or("yyyy-MM-dd"))),
        FieldKind::CreateDate { picture } => ctx
            .metadata
            .created
            .as_deref()
            .and_then(parse_iso8601_datetime)
            .or(ctx.reference_datetime)
            .map(|dt| format_datetime(dt, picture.as_deref().unwrap_or("yyyy-MM-dd"))),
        FieldKind::SaveDate { picture } => ctx
            .metadata
            .modified
            .as_deref()
            .and_then(parse_iso8601_datetime)
            .or(ctx.reference_datetime)
            .map(|dt| format_datetime(dt, picture.as_deref().unwrap_or("yyyy-MM-dd"))),
        FieldKind::PrintDate { picture } => ctx
            .metadata
            .last_printed
            .as_deref()
            .and_then(parse_iso8601_datetime)
            .map(|dt| format_datetime(dt, picture.as_deref().unwrap_or("yyyy-MM-dd"))),
        FieldKind::Time { picture } => ctx
            .reference_datetime
            .map(|dt| format_datetime(dt, picture.as_deref().unwrap_or("HH:mm"))),
        FieldKind::DocProperty { name } => ctx.metadata.get_property(name).map(str::to_owned),
        FieldKind::DocVariable { name } => ctx.metadata.get_doc_variable(name).map(str::to_owned),
        FieldKind::FileName { include_path } => ctx.document_filename.map(|name| {
            if *include_path {
                name.to_owned()
            } else {
                name.rsplit(['/', '\\']).next().unwrap_or(name).to_owned()
            }
        }),
        FieldKind::Template { include_path } => {
            let target = ctx
                .metadata
                .attached_template
                .as_deref()
                .unwrap_or("Normal.dotm");
            Some(if *include_path {
                target.to_owned()
            } else {
                target.rsplit(['/', '\\']).next().unwrap_or(target).to_owned()
            })
        }
        FieldKind::NumWords { format, picture } => {
            let val = if ctx.is_pass_two {
                ctx.settlement.total_words.min(u64::from(u32::MAX)) as u32
            } else {
                0
            };
            Some(format_number_or_picture(
                val,
                (*format).unwrap_or(NumberFormat::Decimal),
                picture.as_deref(),
            ))
        }
        FieldKind::NumChars { format, picture } => {
            let val = if ctx.is_pass_two {
                ctx.settlement.total_chars.min(u64::from(u32::MAX)) as u32
            } else {
                0
            };
            Some(format_number_or_picture(
                val,
                (*format).unwrap_or(NumberFormat::Decimal),
                picture.as_deref(),
            ))
        }
        FieldKind::EditTime { format, picture } => ctx
            .metadata
            .custom_properties
            .get("totaltime")
            .and_then(|s| s.trim().parse::<u32>().ok())
            .map(|val| {
                format_number_or_picture(
                    val,
                    (*format).unwrap_or(NumberFormat::Decimal),
                    picture.as_deref(),
                )
            }),
        FieldKind::RevNum { format, picture } => ctx
            .metadata
            .revision
            .as_deref()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .map(|val| {
                format_number_or_picture(
                    val,
                    (*format).unwrap_or(NumberFormat::Decimal),
                    picture.as_deref(),
                )
            }),
        FieldKind::FileSize {
            kilobytes,
            megabytes,
            format,
            picture,
        } => evaluate_filesize_field(
            *kilobytes,
            *megabytes,
            *format,
            picture.as_deref(),
            ctx,
        ),
        FieldKind::UserName { override_name } => evaluate_username_field(
            override_name.as_deref(),
            input.cached_tokens,
            ctx,
        ),
        FieldKind::UserInitials { override_initials } => evaluate_userinitials_field(
            override_initials.as_deref(),
            input.cached_tokens,
            ctx,
        ),
        FieldKind::UserAddress { override_address } => evaluate_useraddress_field(
            override_address.as_deref(),
            input.cached_tokens,
            ctx,
        ),
        FieldKind::If {
            expr1,
            op,
            expr2,
            true_text,
            false_text,
        } => eval_compare_condition(expr1, op, expr2).map(|cond| {
            if cond {
                true_text.clone()
            } else {
                false_text.clone()
            }
        }),
        FieldKind::Compare { expr1, op, expr2 } => {
            eval_compare_condition(expr1, op, expr2).map(|c| if c { "1" } else { "0" }.to_owned())
        }
        FieldKind::Set { bookmark, value } => {
            if ctx.runtime.set_variables.len() < 4_096 {
                let bounded = truncate_utf8_bytes_local(value, crate::limits::MAX_BOOKMARK_TEXT_BYTES);
                ctx.runtime
                    .set_variables
                    .insert(bookmark.clone(), bounded.to_owned());
            }
            Some(String::new())
        }
        FieldKind::Quote { text } => Some(text.clone()),
        FieldKind::ListNum {
            name,
            level,
            start_at,
        } => Some(evaluate_listnum_field(name, *level, *start_at, ctx)),
        FieldKind::AutoNum => {
            let cnt = &mut ctx.runtime.autonum_counters[0];
            *cnt = cnt.saturating_add(1);
            Some(format!("{cnt}."))
        }
        FieldKind::AutoNumLgl { no_trailing_period } => {
            Some(evaluate_autonumlgl_field(*no_trailing_period, ctx))
        }
        FieldKind::AutoNumOut => Some(evaluate_autonumout_field(ctx)),
        FieldKind::Seq {
            identifier,
            repeat_current,
            reset_to,
            hide,
            format,
            picture,
        } => {
            let counter = ctx.seq_counters.entry(identifier.clone()).or_insert(0);
            if let Some(r) = reset_to {
                *counter = *r;
            } else if !repeat_current {
                *counter = counter.saturating_add(1);
            } else if *counter == 0 {
                *counter = 1;
            }
            if *hide {
                Some(String::new())
            } else {
                let raw_label = extract_seq_raw_label(input.instr, identifier);
                ctx.extra_seq_entries.push((raw_label, *counter));
                Some(format_number_or_picture(
                    *counter,
                    (*format).unwrap_or(NumberFormat::Decimal),
                    picture.as_deref(),
                ))
            }
        }
        FieldKind::Ref {
            bookmark,
            relative_position,
            ..
        } => evaluate_ref_field(bookmark, *relative_position, ctx, ref_state),
        FieldKind::PageRef {
            bookmark,
            format,
            relative_position,
            ..
        } => evaluate_pageref_field(bookmark, *format, *relative_position, ctx),
        FieldKind::NoteRef {
            bookmark,
            relative_position,
            ..
        } => evaluate_noteref_field(bookmark, *relative_position, input, ctx),
        FieldKind::StyleRef {
            style_name,
            last_on_page,
            number_only,
        } => resolve_styleref(style_name, *last_on_page, *number_only, ctx),
        FieldKind::FormCheckBox => {
            if let Some(LegacyFormField {
                kind: LegacyFormKind::CheckBox { checked },
                ..
            }) = input.legacy_form
            {
                Some(if *checked {
                    "\u{2612}".to_owned()
                } else {
                    "\u{2610}".to_owned()
                })
            } else {
                None
            }
        }
        FieldKind::FormDropDown => {
            if let Some(LegacyFormField {
                kind: LegacyFormKind::DropDown { selected },
                ..
            }) = input.legacy_form
            {
                selected.clone()
            } else {
                None
            }
        }
        FieldKind::FormText => {
            let cached = tokens_plain_text(input.cached_tokens);
            if !cached.is_empty() {
                Some(cached)
            } else if let Some(LegacyFormField {
                kind: LegacyFormKind::TextInput { default_text },
                ..
            }) = input.legacy_form
            {
                Some(default_text.clone())
            } else {
                None
            }
        }
        FieldKind::Formula {
            expr,
            number_format,
        } => ctx
            .table_formula_results
            .and_then(|results| results.get(&input.node_id))
            .cloned()
            .or_else(|| {
                let res = evaluate_table_cell_formula(
                    &TableFormulaGrid::default(),
                    0,
                    0,
                    expr,
                    number_format.as_deref(),
                );
                (!res.starts_with('!')).then_some(res)
            }),
        FieldKind::Citation {
            tag,
            pages,
            suppress_author,
            suppress_year,
            suppress_title,
        } => evaluate_citation_field(
            tag,
            pages.as_deref(),
            *suppress_author,
            *suppress_year,
            *suppress_title,
            ctx,
        ),
        FieldKind::MergeField(_)
        | FieldKind::Next
        | FieldKind::NextIf { .. }
        | FieldKind::SkipIf { .. }
        | FieldKind::MergeRec { .. }
        | FieldKind::MergeSeq { .. }
        | FieldKind::AddressBlock(_)
        | FieldKind::GreetingLine(_) => evaluate_mail_merge_field(kind, switches, ctx),
        _ => None,
    }
}

fn evaluate_mail_merge_field(
    kind: &FieldKind,
    switches: &GeneralFieldSwitches,
    ctx: &mut FieldEvalCtx<'_>,
) -> Option<String> {
    let preview = ctx.mail_merge_preview?;
    let active_rec = preview.records.get(ctx.runtime.mail_merge_record_offset);
    match kind {
        FieldKind::MergeField(args) => {
            let raw = active_rec
                .and_then(|rec| {
                    resolve_merge_field_in_record(
                        rec,
                        &preview.field_map,
                        &args.field_name,
                        args.mapped,
                    )
                })
                .unwrap_or_default();
            let formatted_val = apply_general_switches_to_text(raw, switches, true);
            Some(format_merge_field_with_affixes(
                &formatted_val,
                args.before.as_deref(),
                args.after.as_deref(),
                args.vertical_formatting,
            ))
        }
        FieldKind::Next => {
            ctx.runtime.mail_merge_record_offset =
                ctx.runtime.mail_merge_record_offset.saturating_add(1);
            Some(String::new())
        }
        FieldKind::NextIf { expr1, op, expr2 } => {
            if eval_compare_condition(expr1, op, expr2).unwrap_or(false) {
                ctx.runtime.mail_merge_record_offset =
                    ctx.runtime.mail_merge_record_offset.saturating_add(1);
            }
            Some(String::new())
        }
        FieldKind::SkipIf { expr1, op, expr2 } => {
            if eval_compare_condition(expr1, op, expr2).unwrap_or(false) {
                ctx.runtime.mail_merge_skipped = true;
            }
            Some(String::new())
        }
        FieldKind::MergeRec { format, picture } => {
            let rec_num = preview
                .record_number
                .saturating_add(u32::try_from(ctx.runtime.mail_merge_record_offset).unwrap_or(u32::MAX));
            Some(format_number_or_picture(
                rec_num,
                (*format).unwrap_or(NumberFormat::Decimal),
                picture.as_deref(),
            ))
        }
        FieldKind::MergeSeq { format, picture } => Some(format_number_or_picture(
            preview.merge_seq.max(1),
            (*format).unwrap_or(NumberFormat::Decimal),
            picture.as_deref(),
        )),
        FieldKind::AddressBlock(args) => {
            let empty = BTreeMap::new();
            let rec = active_rec.unwrap_or(&empty);
            Some(assemble_address_block(rec, &preview.field_map, args))
        }
        FieldKind::GreetingLine(args) => {
            let empty = BTreeMap::new();
            let rec = active_rec.unwrap_or(&empty);
            Some(assemble_greeting_line(rec, &preview.field_map, args))
        }
        _ => None,
    }
}

fn evaluate_citation_field(
    tag: &str,
    pages: Option<&str>,
    suppress_author: bool,
    suppress_year: bool,
    suppress_title: bool,
    ctx: &mut FieldEvalCtx<'_>,
) -> Option<String> {
    if !tag.is_empty()
        && !ctx
            .extra_citation_tags
            .iter()
            .any(|existing| existing == tag)
    {
        ctx.extra_citation_tags.push(tag.to_owned());
    }
    let bib = ctx.bibliography?;
    let source = bib.sources.get(tag)?;
    let ieee_index = if bib.selected_style == CitationStyle::Ieee {
        if ctx.is_pass_two {
            let pos = ctx
                .settlement
                .cited_tags
                .iter()
                .filter(|cited| bib.sources.contains_key(cited.as_str()))
                .position(|cited| cited == tag);
            Some(pos.map_or(1, |idx| idx + 1))
        } else {
            Some(1)
        }
    } else {
        None
    };
    Some(format_inline_citation(
        source,
        bib.selected_style,
        ieee_index,
        pages,
        suppress_author,
        suppress_year,
        suppress_title,
    ))
}

fn resolve_styleref(
    style_name: &str,
    last_on_page: bool,
    number_only: bool,
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    let raw_key = style_name.trim().to_ascii_lowercase();
    let lookup_key = if matches!(
        raw_key.as_str(),
        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"
    ) {
        format!("heading {raw_key}")
    } else {
        raw_key.clone()
    };
    let canonical = ctx
        .style_aliases
        .get(&lookup_key)
        .or_else(|| ctx.style_aliases.get(&format!("heading{raw_key}")))
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| lookup_key.clone());
    let occ_map = if number_only {
        &ctx.settlement.style_number_occurrences
    } else {
        &ctx.settlement.style_occurrences
    };
    let entries = occ_map
        .get(&canonical)
        .or_else(|| occ_map.get(&lookup_key))
        .or_else(|| occ_map.get(&raw_key))?;
    let page = ctx.page_info.page_index;
    let on_page: Vec<&str> = entries
        .iter()
        .filter(|(p, _)| *p == page)
        .map(|(_, t)| t.as_str())
        .collect();
    if !on_page.is_empty() {
        return Some(
            if last_on_page {
                on_page.last()
            } else {
                on_page.first()
            }
            .copied()
            .unwrap_or_default()
            .to_owned(),
        );
    }
    entries
        .iter()
        .rev()
        .find(|(p, _)| *p <= page)
        .map(|(_, t)| t.clone())
}

pub(crate) fn resolve_chapter_prefix(
    chap_style: Option<u8>,
    chap_sep: crate::section::ChapterSep,
    page_index: usize,
    settlement: &FieldSettlementState,
    style_aliases: &BTreeMap<String, String>,
) -> Option<String> {
    let lvl = chap_style.filter(|&l| (1..=9).contains(&l))?;
    let name_key = format!("heading {lvl}");
    let id_key = format!("heading{lvl}");
    let canonical = style_aliases
        .get(&name_key)
        .or_else(|| style_aliases.get(&id_key))
        .map(|s| s.to_ascii_lowercase());
    let entries = canonical
        .as_deref()
        .and_then(|c| settlement.style_number_occurrences.get(c))
        .or_else(|| settlement.style_number_occurrences.get(&name_key))
        .or_else(|| settlement.style_number_occurrences.get(&id_key))
        .or_else(|| settlement.heading_number_occurrences.get(&lvl))?;
    let active = entries
        .iter()
        .find(|(p, _)| *p == page_index)
        .or_else(|| entries.iter().rev().find(|(p, _)| *p < page_index))
        .map(|(_, num)| num.trim())
        .filter(|s| !s.is_empty())?;
    Some(format!("{active}{}", chap_sep.as_str()))
}

pub(crate) fn format_page_number_with_chapter(
    display_page_number: u32,
    spec: &crate::section::SectionSpec,
    page_index: usize,
    settlement: &FieldSettlementState,
    style_aliases: &BTreeMap<String, String>,
) -> (String, Option<String>) {
    let base = format_number_or_picture(display_page_number, spec.pg_num_fmt, None);
    let prefix = resolve_chapter_prefix(
        spec.pg_num_chap_style,
        spec.pg_num_chap_sep,
        page_index,
        settlement,
        style_aliases,
    );
    let formatted = if let Some(ref p) = prefix {
        format!("{p}{base}")
    } else {
        base
    };
    (formatted, prefix)
}

fn wildcard_match(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    let (mut ti, mut pi) = (0usize, 0usize);
    let (mut star_pi, mut match_ti) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            match_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            match_ti += 1;
            ti = match_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn eval_compare_condition(expr1: &str, op: &str, expr2: &str) -> Option<bool> {
    if !is_valid_compare_op(op) {
        return None;
    }
    if let (Ok(a), Ok(b)) = (
        fast_float2::parse::<f64, _>(expr1.trim()),
        fast_float2::parse::<f64, _>(expr2.trim()),
    ) && a.is_finite()
        && b.is_finite()
    {
        let eq = (a - b).abs() <= 1e-12 * a.abs().max(b.abs()).max(1e-12);
        return Some(match op {
            "=" | "==" => eq,
            "<>" | "!=" => !eq,
            "<" => a < b && !eq,
            "<=" => a < b || eq,
            ">" => a > b && !eq,
            ">=" => a > b || eq,
            _ => return None,
        });
    }
    let has_wild = expr2.contains(['*', '?']);
    Some(match op {
        "=" | "==" => {
            if has_wild {
                wildcard_match(expr1, expr2)
            } else {
                expr1 == expr2
            }
        }
        "<>" | "!=" => {
            if has_wild {
                !wildcard_match(expr1, expr2)
            } else {
                expr1 != expr2
            }
        }
        "<" => expr1 < expr2,
        "<=" => expr1 <= expr2,
        ">" => expr1 > expr2,
        ">=" => expr1 >= expr2,
        _ => return None,
    })
}

fn evaluate_filesize_field(
    kilobytes: bool,
    megabytes: bool,
    format: Option<NumberFormat>,
    picture: Option<&str>,
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    let raw_bytes = ctx
        .metadata
        .custom_properties
        .get("filesize")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .or(ctx.package_byte_size)?;
    let divisor = if megabytes {
        1_048_576.0
    } else if kilobytes {
        1_024.0
    } else {
        1.0
    };
    let scaled = raw_bytes as f64 / divisor;
    if let Some(pic) = picture
        && let Some(formatted) = format_numeric_picture(scaled, pic)
    {
        return Some(formatted);
    }
    if format.is_none() || format == Some(NumberFormat::Decimal) {
        let rounded_u64 = scaled.round().clamp(0.0, 1e15) as u64;
        return Some(rounded_u64.to_string());
    }
    let rounded = scaled.round().clamp(0.0, f64::from(u32::MAX)) as u32;
    Some(format_number_or_picture(
        rounded,
        format.unwrap_or(NumberFormat::Decimal),
        None,
    ))
}

fn derive_initials_from_name(name: &str) -> String {
    let mut out = String::new();
    for word in name.split_whitespace().take(3) {
        if let Some(ch) = word.chars().next() {
            for uc in ch.to_uppercase() {
                out.push(uc);
            }
        }
    }
    if out.is_empty() {
        "U".to_owned()
    } else {
        out
    }
}

fn evaluate_username_field(
    override_name: Option<&str>,
    cached_tokens: &[InlineToken],
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    if let Some(name) = override_name.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(name.to_owned());
    }
    if let Some(uid) = ctx.user_identity {
        return Some(uid.name.clone());
    }
    if let Some(author) = ctx.metadata.author.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(author.to_owned());
    }
    if tokens_plain_text(cached_tokens).is_empty() {
        Some("User".to_owned())
    } else {
        None
    }
}

fn evaluate_userinitials_field(
    override_initials: Option<&str>,
    cached_tokens: &[InlineToken],
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    if let Some(init) = override_initials.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(init.to_owned());
    }
    if let Some(uid) = ctx.user_identity {
        return Some(uid.initials.clone());
    }
    if let Some(author) = ctx.metadata.author.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(derive_initials_from_name(author));
    }
    if tokens_plain_text(cached_tokens).is_empty() {
        Some("U".to_owned())
    } else {
        None
    }
}

fn evaluate_useraddress_field(
    override_address: Option<&str>,
    cached_tokens: &[InlineToken],
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    if let Some(addr) = override_address.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(addr.to_owned());
    }
    if let Some(addr) = ctx.user_address {
        return Some(addr.to_owned());
    }
    if tokens_plain_text(cached_tokens).is_empty() {
        Some(String::new())
    } else {
        None
    }
}

fn format_outline_level_value(level: usize, val: u32) -> String {
    match level {
        1 => format!("{}.", NumberFormat::UpperRoman.format_value(val)),
        2 => format!("{}.", NumberFormat::UpperLetter.format_value(val)),
        3 | 7 => format!("{}.", NumberFormat::Decimal.format_value(val)),
        4 | 8 => format!("{}.", NumberFormat::LowerLetter.format_value(val)),
        5 => format!("({})", NumberFormat::Decimal.format_value(val)),
        6 => format!("({})", NumberFormat::LowerLetter.format_value(val)),
        _ => format!("{}.", NumberFormat::LowerRoman.format_value(val)),
    }
}

fn evaluate_listnum_field(
    name: &str,
    explicit_level: Option<u8>,
    start_at: Option<u32>,
    ctx: &mut FieldEvalCtx<'_>,
) -> String {
    let level = explicit_level
        .or(ctx.current_outline_level)
        .unwrap_or(1)
        .clamp(1, 9) as usize;
    let key = name.trim().to_ascii_lowercase();
    let counters = ctx.runtime.listnum_counters.entry(key.clone()).or_insert([0; 9]);
    if let Some(start) = start_at {
        counters[level - 1] = start;
    } else {
        counters[level - 1] = counters[level - 1].saturating_add(1);
    }
    for slot in &mut counters[level..] {
        *slot = 0;
    }
    if key == "legaldefault" {
        for slot in &mut counters[..level - 1] {
            if *slot == 0 {
                *slot = 1;
            }
        }
        let joined: Vec<String> = counters[..level].iter().map(u32::to_string).collect();
        return format!("{}.", joined.join("."));
    }
    let val = counters[level - 1].max(1);
    if key == "outlinedefault" {
        return format_outline_level_value(level, val);
    }
    match level {
        1 => format!("{})", NumberFormat::Decimal.format_value(val)),
        2 => format!("{})", NumberFormat::LowerLetter.format_value(val)),
        3 => format!("{})", NumberFormat::LowerRoman.format_value(val)),
        4 => format!("({})", NumberFormat::Decimal.format_value(val)),
        5 => format!("({})", NumberFormat::LowerLetter.format_value(val)),
        6 => format!("({})", NumberFormat::LowerRoman.format_value(val)),
        7 => format!("{}.", NumberFormat::Decimal.format_value(val)),
        8 => format!("{}.", NumberFormat::LowerLetter.format_value(val)),
        _ => format!("{}.", NumberFormat::LowerRoman.format_value(val)),
    }
}

fn evaluate_autonumlgl_field(no_trailing_period: bool, ctx: &mut FieldEvalCtx<'_>) -> String {
    let level = ctx.current_outline_level.unwrap_or(1).clamp(1, 9) as usize;
    ctx.runtime.autonum_counters[level - 1] =
        ctx.runtime.autonum_counters[level - 1].saturating_add(1);
    for slot in &mut ctx.runtime.autonum_counters[level..] {
        *slot = 0;
    }
    for slot in &mut ctx.runtime.autonum_counters[..level - 1] {
        if *slot == 0 {
            *slot = 1;
        }
    }
    let joined: Vec<String> = ctx.runtime.autonum_counters[..level]
        .iter()
        .map(u32::to_string)
        .collect();
    if no_trailing_period {
        joined.join(".")
    } else {
        format!("{}.", joined.join("."))
    }
}

fn evaluate_autonumout_field(ctx: &mut FieldEvalCtx<'_>) -> String {
    let level = ctx.current_outline_level.unwrap_or(1).clamp(1, 9) as usize;
    ctx.runtime.autonum_counters[level - 1] =
        ctx.runtime.autonum_counters[level - 1].saturating_add(1);
    for slot in &mut ctx.runtime.autonum_counters[level..] {
        *slot = 0;
    }
    let val = ctx.runtime.autonum_counters[level - 1];
    format_outline_level_value(level, val)
}

pub(crate) fn format_number_or_picture(
    value: u32,
    format: NumberFormat,
    picture: Option<&str>,
) -> String {
    if let Some(pic) = picture
        && let Some(formatted) = format_numeric_picture(f64::from(value), pic)
    {
        return formatted;
    }
    if format == NumberFormat::Decimal {
        return value.to_string();
    }
    format.format_value(value)
}

fn lookup_override<'a>(overrides: &'a BTreeMap<String, String>, instr: &str) -> Option<&'a str> {
    let trimmed = instr.trim();
    if let Some(v) = overrides.get(trimmed) {
        return Some(v.as_str());
    }
    overrides
        .iter()
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(trimmed))
        .map(|(_, v)| v.as_str())
}

fn push_multiline_field_result(
    input: &SimpleFieldInput<'_>,
    style: ResolvedRunStyle,
    hyperlink: Option<Arc<str>>,
    kind: PositionedRunKind,
    text: &str,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    if !text.contains('\n') {
        out.push(ResolvedInlinePiece::Text {
            node_id: input.node_id,
            text: text.to_owned(),
            utf16_start: input.utf16_start,
            utf16_len: input.cached_utf16_len,
            style,
            hyperlink,
            kind,
            no_proof: true,
            revision_decoration: input.revision_decoration,
        });
        return;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            out.push(ResolvedInlinePiece::Break {
                node_id: input.node_id,
                kind: crate::walker::InlineBreakKind::Line,
                utf16_start: input.utf16_start,
                utf16_len: 0,
                style: style.clone(),
                revision_decoration: input.revision_decoration,
            });
        }
        if !line.is_empty() {
            out.push(ResolvedInlinePiece::Text {
                node_id: input.node_id,
                text: (*line).to_owned(),
                utf16_start: input.utf16_start,
                utf16_len: if idx == 0 { input.cached_utf16_len } else { 0 },
                style: style.clone(),
                hyperlink: hyperlink.clone(),
                kind,
                no_proof: true,
                revision_decoration: input.revision_decoration,
            });
        }
    }
}

fn push_field_result_text_with_style(
    input: &SimpleFieldInput<'_>,
    style: ResolvedRunStyle,
    text: String,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    if text.is_empty() {
        emit_zero_width_hidden(input, out);
        return;
    }
    out.push(ResolvedInlinePiece::Text {
        node_id: input.node_id,
        text,
        utf16_start: input.utf16_start,
        utf16_len: input.cached_utf16_len,
        style,
        hyperlink: input.hyperlink.cloned(),
        kind: PositionedRunKind::FieldResult,
        no_proof: true,
        revision_decoration: input.revision_decoration,
    });
}

fn push_field_result_text(
    input: &SimpleFieldInput<'_>,
    text: String,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    push_field_result_text_with_style(input, input.style.clone(), text, out);
}

fn emit_zero_width_hidden(input: &SimpleFieldInput<'_>, out: &mut Vec<ResolvedInlinePiece>) {
    if input.cached_utf16_len > 0 || input.utf16_start > 0 {
        out.push(ResolvedInlinePiece::Hidden {
            node_id: input.node_id,
            utf16_start: input.utf16_start,
            utf16_len: input.cached_utf16_len,
            style: input.style.clone(),
        });
    }
}

fn emit_cached_tokens(tokens: &[InlineToken], out: &mut Vec<ResolvedInlinePiece>) {
    for tok in tokens {
        push_non_field_token(tok, out);
    }
}

fn push_non_field_token(tok: &InlineToken, out: &mut Vec<ResolvedInlinePiece>) {
    match tok {
        InlineToken::Text {
            node_id,
            text,
            utf16_start,
            utf16_len,
            style,
            hyperlink,
            vanish,
            revision_decoration,
            ..
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Text {
                    node_id: *node_id,
                    text: text.clone(),
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                    hyperlink: hyperlink.clone(),
                    kind: PositionedRunKind::Text,
                    no_proof: style.no_proof(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::Tab {
            node_id,
            utf16_start,
            style,
            hyperlink,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Tab {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    hyperlink: hyperlink.clone(),
                    positional: None,
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::PositionalTab {
            node_id,
            utf16_start,
            spec,
            style,
            hyperlink,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Tab {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    hyperlink: hyperlink.clone(),
                    positional: Some(*spec),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::Break {
            node_id,
            kind,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Break {
                    node_id: *node_id,
                    kind: *kind,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::SoftHyphen {
            node_id,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::SoftHyphen {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::Drawing {
            node_id,
            element,
            is_anchored,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Drawing {
                    node_id: *node_id,
                    element: Arc::clone(element),
                    is_anchored: *is_anchored,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::EmbeddedObject {
            node_id,
            element,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::AttachmentCard {
                    node_id: *node_id,
                    element: Arc::clone(element),
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::Ruby {
            node_id,
            data,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Ruby {
                    node_id: *node_id,
                    data: Arc::clone(data),
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::Math {
            node_id,
            element,
            is_display,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 0,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Math {
                    node_id: *node_id,
                    element: Arc::clone(element),
                    is_display: *is_display,
                    utf16_start: *utf16_start,
                    utf16_len: 0,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::NoteReference {
            node_id,
            note_id,
            is_footnote,
            custom_mark_follows,
            is_note_ref_marker,
            utf16_start,
            utf16_len,
            style,
            hyperlink,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::NoteReference {
                    node_id: *node_id,
                    note_id: *note_id,
                    is_footnote: *is_footnote,
                    custom_mark_follows: *custom_mark_follows,
                    is_note_ref_marker: *is_note_ref_marker,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                    hyperlink: hyperlink.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::NoteSeparator {
            node_id,
            is_continuation,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::NoteSeparator {
                    node_id: *node_id,
                    is_continuation: *is_continuation,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::Symbol {
            node_id,
            glyph_char,
            font_family,
            utf16_start,
            style,
            hyperlink,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                let mut sym_style = style.clone();
                if let Some(fam) = font_family {
                    sym_style.font_family = Some(Arc::clone(fam));
                }
                out.push(ResolvedInlinePiece::Text {
                    node_id: *node_id,
                    text: glyph_char.to_string(),
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: sym_style,
                    hyperlink: hyperlink.clone(),
                    kind: PositionedRunKind::Text,
                    no_proof: true,
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::BidiControl {
            node_id,
            utf16_offset,
            dir,
            style,
        } => {
            out.push(ResolvedInlinePiece::BidiControl {
                node_id: *node_id,
                utf16_start: *utf16_offset,
                utf16_len: 0,
                dir: *dir,
                style: style.clone(),
            });
        }
        _ => {}
    }
}

fn skip_balanced_field(tokens: &[InlineToken], idx: &mut usize) {
    let mut depth = 1usize;
    while *idx < tokens.len() && depth > 0 {
        if let InlineToken::FldChar { kind, .. } = &tokens[*idx] {
            match kind {
                FldCharKind::Begin => depth += 1,
                FldCharKind::End => depth -= 1,
                FldCharKind::Separate => {}
            }
        }
        *idx += 1;
    }
}

fn append_resolved_text(pieces: &[ResolvedInlinePiece], out: &mut String) {
    for p in pieces {
        if let ResolvedInlinePiece::Text { text, .. } = p {
            out.push_str(text);
        }
    }
}

fn tokens_plain_text(tokens: &[InlineToken]) -> String {
    let mut out = String::new();
    for tok in tokens {
        if let InlineToken::Text {
            text,
            vanish: false,
            ..
        } = tok
        {
            out.push_str(text);
        }
    }
    out
}

fn first_resolved_token_style(tokens: &[InlineToken]) -> Option<ResolvedRunStyle> {
    tokens.iter().find_map(|tok| match tok {
        InlineToken::Text { style, .. }
        | InlineToken::Tab { style, .. }
        | InlineToken::PositionalTab { style, .. }
        | InlineToken::Symbol { style, .. } => Some(style.clone()),
        _ => None,
    })
}

fn first_token_hyperlink(tokens: &[InlineToken]) -> Option<Arc<str>> {
    tokens.iter().find_map(|tok| match tok {
        InlineToken::Text { hyperlink, .. } => hyperlink.clone(),
        _ => None,
    })
}

fn update_range_from_token(tok: &InlineToken, start: &mut Option<u32>, end: &mut Option<u32>) {
    let (s, l) = match tok {
        InlineToken::Text {
            utf16_start,
            utf16_len,
            ..
        } => (*utf16_start, *utf16_len),
        InlineToken::Tab { utf16_start, .. }
        | InlineToken::PositionalTab { utf16_start, .. }
        | InlineToken::Break { utf16_start, .. }
        | InlineToken::SoftHyphen { utf16_start, .. }
        | InlineToken::Drawing { utf16_start, .. }
        | InlineToken::EmbeddedObject { utf16_start, .. }
        | InlineToken::NoteSeparator { utf16_start, .. }
        | InlineToken::Symbol { utf16_start, .. } => (*utf16_start, 1),
        InlineToken::NoteReference {
            utf16_start,
            utf16_len,
            ..
        } => (*utf16_start, *utf16_len),
        InlineToken::FldSimple {
            utf16_start,
            cached_utf16_len,
            ..
        } => (*utf16_start, *cached_utf16_len),
        _ => return,
    };
    *start = Some(start.map_or(s, |prev| prev.min(s)));
    *end = Some(end.map_or(s + l, |prev| prev.max(s + l)));
}

fn push_piece_as_token_range(
    piece: &ResolvedInlinePiece,
    start: &mut Option<u32>,
    end: &mut Option<u32>,
) {
    let (s, l) = match piece {
        ResolvedInlinePiece::Text {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Hidden {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Tab {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Break {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::SoftHyphen {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Drawing {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::AttachmentCard {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Ruby {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Math {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::NoteReference {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::NoteSeparator {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::BidiControl {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Barcode {
            utf16_start,
            utf16_len,
            ..
        } => (*utf16_start, *utf16_len),
    };
    *start = Some(start.map_or(s, |prev| prev.min(s)));
    *end = Some(end.map_or(s + l, |prev| prev.max(s + l)));
}

#[derive(Default)]
struct RawIndexNode {
    label: String,
    numeric_pages: BTreeMap<u32, (bool, bool)>,
    non_numeric_pages: BTreeMap<(usize, String), (bool, bool)>,
    range_refs: BTreeMap<(usize, String, String), (bool, bool)>,
    cross_refs: BTreeSet<String>,
    children: BTreeMap<(String, String), RawIndexNode>,
}

fn index_entry_matches_type(entry: &CollectedIndexEntry, spec: &IndexSpec) -> bool {
    let want = spec
        .entry_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let have = entry
        .entry_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (want, have) {
        (Some(w), Some(h)) => w.eq_ignore_ascii_case(h),
        (None, None) => true,
        _ => false,
    }
}

fn resolve_entry_levels(
    entry: &CollectedIndexEntry,
) -> Option<(String, Option<String>, Option<String>)> {
    let (main, mut sub, mut sub_sub) = if entry.main_entry.trim().is_empty() {
        if entry.text.trim().is_empty() {
            return None;
        }
        split_xe_levels(&entry.text)
    } else {
        (
            entry.main_entry.clone(),
            entry.sub_entry.clone().filter(|s| !s.trim().is_empty()),
            entry.sub_sub_entry.clone().filter(|s| !s.trim().is_empty()),
        )
    };
    if main.trim().is_empty() {
        return None;
    }
    if sub.is_none() && sub_sub.is_some() {
        sub = sub_sub.take();
    }
    Some((main, sub, sub_sub))
}

fn index_group_heading(main_entry: &str) -> String {
    let Some(ch) = main_entry.trim_start().chars().next() else {
        return "#".to_owned();
    };
    if ch.is_ascii_alphabetic() {
        ch.to_ascii_uppercase().to_string()
    } else if ch.is_alphabetic() {
        ch.to_uppercase().to_string()
    } else {
        "#".to_owned()
    }
}

fn record_page_into_raw_node(
    node: &mut RawIndexNode,
    page_index: usize,
    page_display: &str,
    bold: bool,
    italic: bool,
) {
    let trimmed = page_display.trim();
    if let Ok(num) = trimmed.parse::<u32>() {
        let flags = node.numeric_pages.entry(num).or_insert((false, false));
        flags.0 |= bold;
        flags.1 |= italic;
    } else if !trimmed.is_empty() {
        let flags = node
            .non_numeric_pages
            .entry((page_index, trimmed.to_owned()))
            .or_insert((false, false));
        flags.0 |= bold;
        flags.1 |= italic;
    }
}

fn record_entry_occurrence(
    node: &mut RawIndexNode,
    entry: &CollectedIndexEntry,
    bookmarks: &BTreeMap<String, BookmarkPageLocation>,
) {
    if let Some(ref xref) = entry.cross_ref_text
        && !xref.trim().is_empty()
    {
        node.cross_refs.insert(xref.trim().to_owned());
        return;
    }
    if let Some(ref bm_name) = entry.range_bookmark
        && let Some(bm) = bookmarks.get(bm_name)
    {
        let start_d = bm.display_page_number.trim();
        let end_d = bm.end_display_page_number.trim();
        if bm.end_page_index > bm.page_index && !end_d.is_empty() && end_d != start_d {
            let flags = node
                .range_refs
                .entry((bm.page_index, start_d.to_owned(), end_d.to_owned()))
                .or_insert((false, false));
            flags.0 |= entry.bold_page;
            flags.1 |= entry.italic_page;
            return;
        }
        record_page_into_raw_node(
            node,
            bm.page_index,
            start_d,
            entry.bold_page,
            entry.italic_page,
        );
        return;
    }
    record_page_into_raw_node(
        node,
        entry.page_index,
        &entry.page_number,
        entry.bold_page,
        entry.italic_page,
    );
}

fn sort_key_for_page_str(s: &str, fallback_idx: usize) -> (u8, u32, usize) {
    if let Ok(num) = s.trim().parse::<u32>() {
        (1, num, fallback_idx)
    } else {
        (0, 0, fallback_idx)
    }
}

fn push_collapsed_numeric_refs(
    numeric_pages: &BTreeMap<u32, (bool, bool)>,
    out: &mut Vec<((u8, u32, usize), CompiledIndexPageRef)>,
) {
    let nums: Vec<(u32, bool, bool)> = numeric_pages
        .iter()
        .map(|(&n, &(b, i))| (n, b, i))
        .collect();
    let mut idx = 0usize;
    while idx < nums.len() {
        let (start_n, bold, italic) = nums[idx];
        let mut end_idx = idx;
        while end_idx + 1 < nums.len() {
            let (next_n, nb, ni) = nums[end_idx + 1];
            if next_n == nums[end_idx].0 + 1 && nb == bold && ni == italic {
                end_idx += 1;
            } else {
                break;
            }
        }
        let end_n = nums[end_idx].0;
        if end_n.saturating_sub(start_n) >= 2 {
            out.push((
                (1, start_n, 0),
                CompiledIndexPageRef {
                    text: format!("{start_n}\u{2013}{end_n}"),
                    bold,
                    italic,
                },
            ));
        } else {
            for &(n, b, it) in &nums[idx..=end_idx] {
                out.push((
                    (1, n, 0),
                    CompiledIndexPageRef {
                        text: n.to_string(),
                        bold: b,
                        italic: it,
                    },
                ));
            }
        }
        idx = end_idx + 1;
    }
}

fn compile_raw_node(node: RawIndexNode, level: u8) -> CompiledIndexEntry {
    let mut sorted_refs: Vec<((u8, u32, usize), CompiledIndexPageRef)> = Vec::new();
    push_collapsed_numeric_refs(&node.numeric_pages, &mut sorted_refs);
    for ((page_idx, disp), (bold, italic)) in &node.non_numeric_pages {
        sorted_refs.push((
            (0, 0, *page_idx),
            CompiledIndexPageRef {
                text: disp.clone(),
                bold: *bold,
                italic: *italic,
            },
        ));
    }
    for ((start_idx, start_d, end_d), (bold, italic)) in &node.range_refs {
        sorted_refs.push((
            sort_key_for_page_str(start_d, *start_idx),
            CompiledIndexPageRef {
                text: format!("{start_d}\u{2013}{end_d}"),
                bold: *bold,
                italic: *italic,
            },
        ));
    }
    sorted_refs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.text.cmp(&b.1.text)));

    let page_refs: Vec<CompiledIndexPageRef> = sorted_refs.into_iter().map(|(_, r)| r).collect();
    let pages_text = page_refs
        .iter()
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let bold_page = page_refs.iter().any(|r| r.bold);
    let italic_page = page_refs.iter().any(|r| r.italic);
    let cross_ref_text = if node.cross_refs.is_empty() {
        None
    } else {
        Some(node.cross_refs.into_iter().collect::<Vec<_>>().join("; "))
    };
    let sub_entries = node
        .children
        .into_values()
        .map(|child| compile_raw_node(child, (level + 1).min(3)))
        .collect();

    CompiledIndexEntry {
        level,
        text: node.label,
        page_refs,
        pages_text,
        cross_ref_text,
        bold_page,
        italic_page,
        sub_entries,
    }
}

/// Compiles collected `XE` entries into deterministic alphabetical groups (`#`, `A`..`Z`),
/// splitting colon subentries up to 3 levels, deduplicating pages, collapsing 3+ consecutive
/// integer pages into `start–end` ranges, and resolving `\r` bookmark page ranges.
#[must_use]
pub fn build_alphabetical_index_entries(
    entries: &[CollectedIndexEntry],
    spec: &IndexSpec,
    bookmarks: &BTreeMap<String, BookmarkPageLocation>,
) -> Vec<CompiledIndexGroup> {
    let mut groups: BTreeMap<String, BTreeMap<(String, String), RawIndexNode>> = BTreeMap::new();
    for entry in entries {
        if !index_entry_matches_type(entry, spec) {
            continue;
        }
        let Some((main, sub, sub_sub)) = resolve_entry_levels(entry) else {
            continue;
        };
        let heading = index_group_heading(&main);
        let group_map = groups.entry(heading).or_default();
        let main_node = group_map
            .entry((main.to_lowercase(), main.clone()))
            .or_insert_with(|| RawIndexNode {
                label: main,
                ..RawIndexNode::default()
            });
        let target = if let Some(s) = sub {
            let sub_node = main_node
                .children
                .entry((s.to_lowercase(), s.clone()))
                .or_insert_with(|| RawIndexNode {
                    label: s,
                    ..RawIndexNode::default()
                });
            if let Some(ss) = sub_sub {
                sub_node
                    .children
                    .entry((ss.to_lowercase(), ss.clone()))
                    .or_insert_with(|| RawIndexNode {
                        label: ss,
                        ..RawIndexNode::default()
                    })
            } else {
                sub_node
            }
        } else {
            main_node
        };
        record_entry_occurrence(target, entry, bookmarks);
    }

    groups
        .into_iter()
        .map(|(heading, entries_map)| CompiledIndexGroup {
            heading,
            entries: entries_map
                .into_values()
                .map(|node| compile_raw_node(node, 1))
                .collect(),
        })
        .collect()
}

fn format_single_index_entry_text(entry: &CompiledIndexEntry, separator: &str) -> String {
    let sep = if separator.is_empty() {
        ", "
    } else {
        separator
    };
    match (
        !entry.pages_text.is_empty(),
        entry.cross_ref_text.as_deref(),
    ) {
        (true, Some(xref)) => format!("{}{sep}{}; {xref}", entry.text, entry.pages_text),
        (true, None) => format!("{}{sep}{}", entry.text, entry.pages_text),
        (false, Some(xref)) => format!("{}{sep}{xref}", entry.text),
        (false, None) => entry.text.clone(),
    }
}

fn push_run_in_parts(entry: &CompiledIndexEntry, separator: &str, parts: &mut Vec<String>) {
    parts.push(format_single_index_entry_text(entry, separator));
    for sub in &entry.sub_entries {
        push_run_in_parts(sub, separator, parts);
    }
}

fn push_indented_paragraphs(
    entry: &CompiledIndexEntry,
    separator: &str,
    out: &mut Vec<rocx_store::CompiledIndexParagraph>,
) {
    let style_id = match entry.level {
        1 => "Index1",
        2 => "Index2",
        _ => "Index3",
    };
    out.push(rocx_store::CompiledIndexParagraph {
        text: format_single_index_entry_text(entry, separator),
        style_id: style_id.to_owned(),
        is_heading: false,
    });
    for sub in &entry.sub_entries {
        push_indented_paragraphs(sub, separator, out);
    }
}

/// Converts compiled alphabetical index groups into OOXML paragraph payloads (`IndexHeading`/`Index1..3`).
#[must_use]
pub fn format_index_paragraphs(
    groups: &[CompiledIndexGroup],
    spec: &IndexSpec,
) -> Vec<rocx_store::CompiledIndexParagraph> {
    let mut out = Vec::new();
    for group in groups {
        if let Some(ref tmpl) = spec.heading_template {
            let heading_text = if tmpl.is_empty() {
                String::new()
            } else if tmpl == "a" && group.heading.chars().all(char::is_alphabetic) {
                group.heading.to_lowercase()
            } else {
                group.heading.clone()
            };
            out.push(rocx_store::CompiledIndexParagraph {
                text: heading_text,
                style_id: "IndexHeading".to_owned(),
                is_heading: true,
            });
        }
        for main in &group.entries {
            if spec.run_in {
                let mut parts = Vec::new();
                push_run_in_parts(main, &spec.separator, &mut parts);
                out.push(rocx_store::CompiledIndexParagraph {
                    text: parts.join("; "),
                    style_id: "Index1".to_owned(),
                    is_heading: false,
                });
            } else {
                push_indented_paragraphs(main, &spec.separator, &mut out);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use rocx_contracts::{NodeId, PartId};

    use super::{
        FieldEvalCtx, FieldEvalRuntime, FieldKind, FieldSettlementState, PackageMetadata,
        ParagraphPageInfo, ResolvedInlinePiece, collect_ref_targets_from_tokens,
        compute_blocked_ref_bookmarks, detect_toc_regions, parse_field_instruction,
        resolve_paragraph_tokens,
    };
    use crate::cascade::ResolvedRunStyle;
    use crate::limits::{
        MAX_BOOKMARK_TEXT_BYTES, MAX_FIELD_EXPANSION_DEPTH, MAX_PARAGRAPH_REF_OUTPUT_BYTES,
    };
    use crate::model::BookmarkPageLocation;
    use crate::numbering::NumberFormat;
    use crate::walker::{FldCharKind, InlineToken, WalkedParagraph};

    fn edge_set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn compute_blocked_ref_bookmarks_marks_cycles_reachers_and_excess_depth() {
        let mut edges = BTreeMap::new();
        edges.insert("cycA".to_owned(), edge_set(&["cycB"]));
        edges.insert("cycB".to_owned(), edge_set(&["cycA"]));
        edges.insert("reacher".to_owned(), edge_set(&["cycA", "safe"]));
        edges.insert("selfBm".to_owned(), edge_set(&["selfBm"]));
        edges.insert("safe".to_owned(), edge_set(&["leaf"]));
        edges.insert("leaf".to_owned(), BTreeSet::new());

        // Chain of exactly MAX_FIELD_EXPANSION_DEPTH edges (d0 -> d1 -> ... -> d16) is allowed.
        for i in 0..MAX_FIELD_EXPANSION_DEPTH {
            edges.insert(format!("d{i:02}"), edge_set(&[&format!("d{:02}", i + 1)]));
        }
        edges.insert(
            format!("d{:02}", MAX_FIELD_EXPANSION_DEPTH),
            BTreeSet::new(),
        );

        // Chain of MAX_FIELD_EXPANSION_DEPTH + 1 edges blocks only top node e00.
        for i in 0..=MAX_FIELD_EXPANSION_DEPTH {
            edges.insert(format!("e{i:02}"), edge_set(&[&format!("e{:02}", i + 1)]));
        }

        // Deep 2000-node chain verifies iterative DFS never stack-overflows.
        for i in 0..2_000 {
            edges.insert(
                format!("long{i:04}"),
                edge_set(&[&format!("long{:04}", i + 1)]),
            );
        }

        let blocked = compute_blocked_ref_bookmarks(&edges);
        assert!(blocked.contains("cycA"));
        assert!(blocked.contains("cycB"));
        assert!(blocked.contains("reacher"));
        assert!(blocked.contains("selfBm"));
        assert!(!blocked.contains("safe"));
        assert!(!blocked.contains("leaf"));
        assert!(!blocked.contains("d00"));
        assert!(blocked.contains("e00"));
        assert!(!blocked.contains("e01"));
        assert!(blocked.contains("long0000"));
        assert!(!blocked.contains(&format!("long{:04}", 2_000 - MAX_FIELD_EXPANSION_DEPTH)));
    }

    #[test]
    fn collect_ref_targets_handles_simple_complex_and_depth_cap() {
        let style = ResolvedRunStyle::default();
        let mut tokens = vec![
            InlineToken::FldSimple {
                node_id: NodeId(1),
                instr: r#" REF "bmSimple" "#.to_owned(),
                cached_tokens: Vec::new(),
                utf16_start: 0,
                cached_utf16_len: 0,
                style: style.clone(),
                hyperlink: None,
                revision_decoration: None,
            },
            InlineToken::FldChar {
                node_id: NodeId(2),
                kind: FldCharKind::Begin,
                utf16_offset: 0,
                legacy_form: None,
                style: style.clone(),
            },
            InlineToken::InstrText {
                text: " REF bmComplex ".to_owned(),
                style: style.clone(),
            },
            InlineToken::FldChar {
                node_id: NodeId(3),
                kind: FldCharKind::Separate,
                utf16_offset: 0,
                legacy_form: None,
                style: style.clone(),
            },
        ];
        // Nest beyond MAX_FIELD_EXPANSION_DEPTH to verify over-depth fields are skipped cleanly.
        for i in 0..(MAX_FIELD_EXPANSION_DEPTH + 2) {
            tokens.push(InlineToken::FldChar {
                node_id: NodeId((10 + i) as u64),
                kind: FldCharKind::Begin,
                utf16_offset: 0,
                legacy_form: None,
                style: style.clone(),
            });
            tokens.push(InlineToken::InstrText {
                text: format!(" REF bmDeep{i} "),
                style: style.clone(),
            });
        }
        for i in 0..(MAX_FIELD_EXPANSION_DEPTH + 2) {
            tokens.push(InlineToken::FldChar {
                node_id: NodeId((100 + i) as u64),
                kind: FldCharKind::End,
                utf16_offset: 0,
                legacy_form: None,
                style: style.clone(),
            });
        }
        tokens.push(InlineToken::FldChar {
            node_id: NodeId(4),
            kind: FldCharKind::End,
            utf16_offset: 0,
            legacy_form: None,
            style,
        });

        let mut out = BTreeSet::new();
        collect_ref_targets_from_tokens(&tokens, &mut out);
        assert!(out.contains("bmSimple"));
        assert!(out.contains("bmComplex"));
        assert!(!out.contains(&format!("bmDeep{}", MAX_FIELD_EXPANSION_DEPTH)));
    }

    #[test]
    fn resolve_paragraph_ref_enforces_owned_visited_and_byte_budget() {
        let style = ResolvedRunStyle::default();
        let part_id = PartId::new("word/document.xml").expect("part");
        let payload = "x".repeat(MAX_BOOKMARK_TEXT_BYTES);
        let mut settlement = FieldSettlementState::default();
        for i in 0..6 {
            let name = format!("bm{i}");
            settlement.bookmarks.insert(
                name.clone(),
                BookmarkPageLocation {
                    name,
                    part_id: part_id.clone(),
                    paragraph_id: NodeId(1 + i),
                    page_index: 0,
                    display_page_number: "1".to_owned(),
                    end_page_index: 0,
                    end_display_page_number: "1".to_owned(),
                    outline_level: None,
                    text: payload.clone(),
                },
            );
        }
        let mk_ref = |nid: u64, target: &str, cached: &str| InlineToken::FldSimple {
            node_id: NodeId(nid),
            instr: format!("REF {target}"),
            cached_tokens: vec![InlineToken::Text {
                node_id: NodeId(nid + 100),
                text: cached.to_owned(),
                utf16_start: 0,
                utf16_len: cached.len() as u32,
                style: style.clone(),
                hyperlink: None,
                vanish: false,
                bidi_dir: None,
                revision_decoration: None,
            }],
            utf16_start: 0,
            cached_utf16_len: cached.len() as u32,
            style: style.clone(),
            hyperlink: None,
            revision_decoration: None,
        };
        let walked = WalkedParagraph {
            tokens: vec![
                mk_ref(1, "bm0", "cached0"),
                mk_ref(2, "bm1", "cached1"),
                mk_ref(3, "bm1", "dupCached1"),
                mk_ref(4, "bm2", "cached2"),
                mk_ref(5, "bm3", "cached3"),
                mk_ref(6, "bm4", "overBudget"),
                mk_ref(7, "bm5", "ownedCached"),
            ],
            total_utf16_len: 0,
            sdt_controls: Vec::new(),
            bookmark_spans: vec![("bm5".to_owned(), 0, 0)],
            bookmark_start_ids: Vec::new(),
            bookmark_end_ids: Vec::new(),
            comment_spans: Vec::new(),
            change_markers: Vec::new(),
            ppr_change_author: None,
        };
        let meta = PackageMetadata::default();
        let page_info = ParagraphPageInfo {
            page_index: 0,
            display_page_number: 1,
            formatted_page_number: "1".to_owned(),
            section_index: 0,
            section_page_count: 1,
            page_number_format: NumberFormat::Decimal,
            chapter_prefix: None,
        };
        let overrides = BTreeMap::new();
        let aliases = BTreeMap::new();
        let mut seq = BTreeMap::new();
        let mut tc = Vec::new();
        let mut xe = Vec::new();
        let mut seq_entries = Vec::new();
        let mut citation_tags = Vec::new();
        let mut runtime = FieldEvalRuntime::default();
        let mut ctx = FieldEvalCtx {
            metadata: &meta,
            settlement: &settlement,
            page_info: &page_info,
            current_paragraph_id: None,
            document_filename: None,
            reference_datetime: None,
            field_overrides: &overrides,
            style_aliases: &aliases,
            is_pass_two: true,
            seq_counters: &mut seq,
            extra_tc_entries: &mut tc,
            extra_xe_entries: &mut xe,
            extra_seq_entries: &mut seq_entries,
            table_formula_results: None,
            bibliography: None,
            extra_citation_tags: &mut citation_tags,
            user_identity: None,
            user_address: None,
            package_byte_size: None,
            current_outline_level: None,
            mail_merge_preview: None,
            runtime: &mut runtime,
        };
        let pieces = resolve_paragraph_tokens(&walked, &mut ctx);
        let texts: Vec<&str> = pieces
            .iter()
            .filter_map(|p| match p {
                ResolvedInlinePiece::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        // 4 * 4096 = 16384 == MAX_PARAGRAPH_REF_OUTPUT_BYTES; duplicate bm1, 5th bm4, and owned bm5 fall back.
        assert_eq!(texts.len(), 7);
        assert_eq!(texts[0].len(), MAX_BOOKMARK_TEXT_BYTES);
        assert_eq!(texts[1].len(), MAX_BOOKMARK_TEXT_BYTES);
        assert_eq!(texts[2], "dupCached1");
        assert_eq!(texts[3].len(), MAX_BOOKMARK_TEXT_BYTES);
        assert_eq!(texts[4].len(), MAX_BOOKMARK_TEXT_BYTES);
        assert_eq!(texts[5], "overBudget");
        assert_eq!(texts[6], "ownedCached");
        assert_eq!(
            texts[0].len() + texts[1].len() + texts[3].len() + texts[4].len(),
            MAX_PARAGRAPH_REF_OUTPUT_BYTES
        );
    }

    #[test]
    fn field_switch_flags_do_not_consume_positional_arguments() {
        assert_eq!(
            parse_field_instruction(r"STYLEREF \l Heading1"),
            FieldKind::StyleRef {
                style_name: "Heading1".to_owned(),
                last_on_page: true,
                number_only: false,
            }
        );
        assert_eq!(
            parse_field_instruction(r#"STYLEREF "Heading 1" \l"#),
            FieldKind::StyleRef {
                style_name: "Heading 1".to_owned(),
                last_on_page: true,
                number_only: false,
            }
        );
        assert_eq!(
            parse_field_instruction(r"REF \p \n bm"),
            FieldKind::Ref {
                bookmark: "bm".to_owned(),
                hyperlink: false,
                relative_position: true,
            }
        );
        assert_eq!(
            parse_field_instruction(r"PAGEREF \p bm"),
            FieldKind::PageRef {
                bookmark: "bm".to_owned(),
                format: None,
                hyperlink: false,
                relative_position: true,
            }
        );
        assert_eq!(
            parse_field_instruction(r#"XE \b \n "IndexItem""#),
            FieldKind::Xe {
                text: "IndexItem".to_owned(),
                main_entry: "IndexItem".to_owned(),
                sub_entry: None,
                sub_sub_entry: None,
                cross_ref_text: None,
                range_bookmark: None,
                bold_page: true,
                italic_page: false,
                entry_type: None,
            }
        );
        assert_eq!(
            parse_field_instruction(r"SEQ \n Figure"),
            FieldKind::Seq {
                identifier: "FIGURE".to_owned(),
                repeat_current: false,
                reset_to: None,
                hide: false,
                format: None,
                picture: None,
            }
        );
        assert_eq!(
            parse_field_instruction(r#"TC \l 2 "Chapter""#),
            FieldKind::Tc {
                text: "Chapter".to_owned(),
                level: 2,
                identifier: None,
            }
        );
        assert_eq!(
            parse_field_instruction(r#"HYPERLINK \n "https://example.com""#),
            FieldKind::Hyperlink {
                target: Some(std::sync::Arc::from("https://example.com")),
            }
        );
        assert_eq!(
            parse_field_instruction(r#"HYPERLINK \l "localBm""#),
            FieldKind::Hyperlink {
                target: Some(std::sync::Arc::from("#localBm")),
            }
        );
    }

    #[test]
    fn detect_toc_regions_tracks_over_depth_nested_fields() {
        let style = ResolvedRunStyle::default();
        let p0 = vec![
            InlineToken::FldChar {
                node_id: NodeId(1),
                kind: FldCharKind::Begin,
                utf16_offset: 0,
                legacy_form: None,
                style: style.clone(),
            },
            InlineToken::InstrText {
                text: r#" TOC \o "1-3" "#.to_owned(),
                style: style.clone(),
            },
            InlineToken::FldChar {
                node_id: NodeId(2),
                kind: FldCharKind::Separate,
                utf16_offset: 0,
                legacy_form: None,
                style: style.clone(),
            },
        ];

        // Paragraph 1 has 20 nested fields (> MAX_FIELD_EXPANSION_DEPTH = 16) inside TOC body.
        let mut p1 = Vec::new();
        for i in 0..20 {
            p1.push(InlineToken::FldChar {
                node_id: NodeId(100 + i),
                kind: FldCharKind::Begin,
                utf16_offset: 0,
                legacy_form: None,
                style: style.clone(),
            });
            p1.push(InlineToken::InstrText {
                text: " PAGE ".to_owned(),
                style: style.clone(),
            });
        }
        for i in 0..20 {
            p1.push(InlineToken::FldChar {
                node_id: NodeId(200 + i),
                kind: FldCharKind::End,
                utf16_offset: 0,
                legacy_form: None,
                style: style.clone(),
            });
        }

        let p2 = vec![InlineToken::FldChar {
            node_id: NodeId(3),
            kind: FldCharKind::End,
            utf16_offset: 0,
            legacy_form: None,
            style,
        }];

        let regions = detect_toc_regions(&[&p0, &p1, &p2]);
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0].start_para_idx, 0);
        assert_eq!(regions[0].end_para_idx, 2);
        assert_eq!(regions[0].spec.outline_range, Some((1, 3)));
    }

    #[test]
    fn parse_field_instruction_covers_switches_disallowed_and_malformed_inputs() {
        assert_eq!(parse_field_instruction(""), FieldKind::Inert);
        assert_eq!(
            parse_field_instruction("= 1 + 2"),
            FieldKind::Formula {
                expr: "=1 + 2".to_owned(),
                number_format: None,
            }
        );
        assert_eq!(parse_field_instruction("=DDEAUTO()"), FieldKind::Inert);
        assert_eq!(
            parse_field_instruction(r#"TITLE "unclosed"#),
            FieldKind::Inert
        );
        assert_eq!(
            parse_field_instruction(&"X".repeat(super::MAX_FIELD_INSTR_LEN + 1)),
            FieldKind::Inert
        );
        assert_eq!(
            parse_field_instruction("DDEAUTO Word System"),
            FieldKind::Inert
        );
        assert_eq!(
            parse_field_instruction("INCLUDETEXT C:\\secret.txt"),
            FieldKind::Inert
        );
        assert_eq!(
            parse_field_instruction(r##"PAGE \* Roman \# "#,##0""##),
            FieldKind::Page {
                format: Some(NumberFormat::UpperRoman),
                picture: Some("#,##0".to_owned()),
            }
        );
        assert_eq!(
            parse_field_instruction(r#"NUMPAGES \* alphabEtic"#),
            FieldKind::NumPages {
                format: Some(NumberFormat::LowerLetter),
                picture: None,
            }
        );
        assert_eq!(
            parse_field_instruction(r#"SECTIONPAGES \* ALPHABETIC"#),
            FieldKind::SectionPages {
                format: Some(NumberFormat::UpperLetter),
                picture: None,
            }
        );
        assert_eq!(
            parse_field_instruction(r#"SECTIONPAGES \* UNKNOWNFMT"#),
            FieldKind::SectionPages {
                format: None,
                picture: None,
            }
        );
        assert_eq!(
            parse_field_instruction(r#"SECTION \* roman"#),
            FieldKind::Section {
                format: Some(NumberFormat::LowerRoman),
                picture: None,
            }
        );
        assert_eq!(
            parse_field_instruction(r#"DATE \@ "MMMM d, yyyy""#),
            FieldKind::Date {
                picture: Some("MMMM d, yyyy".to_owned()),
            }
        );
        assert_eq!(
            parse_field_instruction(r#"TIME \@ "h:mm am/pm""#),
            FieldKind::Time {
                picture: Some("h:mm am/pm".to_owned()),
            }
        );
        assert_eq!(
            parse_field_instruction(r#"DOCPROPERTY "Company""#),
            FieldKind::DocProperty {
                name: "Company".to_owned(),
            }
        );
        assert_eq!(
            parse_field_instruction(r"FILENAME \p"),
            FieldKind::FileName { include_path: true }
        );
        assert_eq!(
            parse_field_instruction(r#"SEQ Table \r 4 \c \h \* Arabic"#),
            FieldKind::Seq {
                identifier: "TABLE".to_owned(),
                repeat_current: true,
                reset_to: Some(4),
                hide: true,
                format: Some(NumberFormat::Decimal),
                picture: None,
            }
        );
        assert_eq!(
            parse_field_instruction("FORMCHECKBOX"),
            FieldKind::FormCheckBox
        );
        assert_eq!(
            parse_field_instruction("FORMDROPDOWN"),
            FieldKind::FormDropDown
        );
        assert_eq!(parse_field_instruction("FORMTEXT"), FieldKind::FormText);
        assert_eq!(
            parse_field_instruction(r#"HYPERLINK "javascript:alert(1)""#),
            FieldKind::Hyperlink { target: None }
        );
        assert!(matches!(
            parse_field_instruction(r#"TOC \o "2-4" \t "Head1,1,Head2,2" \n \h \u"#),
            FieldKind::Toc(spec) if spec.outline_range == Some((2, 4)) && spec.omit_page_levels.is_some() && spec.custom_styles.get("head1") == Some(&1)
        ));
    }

    #[test]
    fn numeric_datetime_and_dynamic_field_evaluation_edge_cases() {
        use super::{
            FieldDateTime, format_datetime, format_numeric_picture, format_numeric_str_picture,
        };
        use crate::walker::{LegacyFormField, LegacyFormKind};

        assert_eq!(format_numeric_picture(f64::NAN, "#,##0"), None);
        assert_eq!(format_numeric_picture(12.34, ""), None);
        assert_eq!(
            format_numeric_picture(1234567.891, r##""#,##0.00""##),
            Some("1,234,567.89".to_owned())
        );
        assert_eq!(
            format_numeric_picture(-4200.5, "#,##0.0"),
            Some("-4,200.5".to_owned())
        );
        assert_eq!(
            format_numeric_str_picture("  9876.5 ", "#,##0.00"),
            Some("9,876.50".to_owned())
        );
        assert_eq!(format_numeric_str_picture("not-a-num", "0"), None);

        let dt = FieldDateTime {
            year: 2026,
            month: 11,
            day: 5,
            hour: 15,
            minute: 4,
            second: 9,
        };
        assert_eq!(
            format_datetime(dt, "yyyy-MM-dd HH:mm:ss 'literal'"),
            "2026-11-05 15:04:09 literal"
        );
        assert_eq!(
            format_datetime(dt, "yy MMM MMMM M d h:mm AM/PM"),
            "26 Nov November 11 5 3:04 PM"
        );

        let mut meta = PackageMetadata {
            title: Some("Spec Title".to_owned()),
            author: Some("Author".to_owned()),
            subject: Some("Subj".to_owned()),
            keywords: Some("kw".to_owned()),
            last_saved_by: Some("Editor".to_owned()),
            comments: Some("Notes".to_owned()),
            created: Some("2026-01-01".to_owned()),
            modified: Some("2026-01-02".to_owned()),
            custom_properties: BTreeMap::from([("project".to_owned(), "Rocx".to_owned())]),
            ..PackageMetadata::default()
        };
        assert_eq!(meta.get_property("TITLE"), Some("Spec Title"));
        assert_eq!(meta.get_property("creator"), Some("Author"));
        assert_eq!(meta.get_property("lastSavedBy"), Some("Editor"));
        assert_eq!(meta.get_property("project"), Some("Rocx"));
        assert_eq!(meta.get_property("__proto__"), None);
        meta.custom_properties
            .insert("empty".to_owned(), String::new());
        assert_eq!(meta.get_property("empty"), Some(""));

        let style = ResolvedRunStyle::default();
        let mut settlement = FieldSettlementState {
            total_pages: 7,
            style_occurrences: BTreeMap::from([(
                "heading1".to_owned(),
                vec![(0, "Sec 1".to_owned()), (0, "Sec 1b".to_owned())],
            )]),
            ..FieldSettlementState::default()
        };
        settlement.bookmarks.insert(
            "mark".to_owned(),
            BookmarkPageLocation {
                name: "mark".to_owned(),
                part_id: PartId::new("word/document.xml").unwrap(),
                paragraph_id: NodeId(1),
                page_index: 2,
                display_page_number: "3".to_owned(),
                end_page_index: 2,
                end_display_page_number: "3".to_owned(),
                outline_level: None,
                text: "Marked".to_owned(),
            },
        );
        let page_info = ParagraphPageInfo {
            page_index: 1,
            display_page_number: 2,
            formatted_page_number: "2".to_owned(),
            section_index: 1,
            section_page_count: 5,
            page_number_format: NumberFormat::Decimal,
            chapter_prefix: None,
        };
        let overrides = BTreeMap::from([("DATE".to_owned(), "OVERRIDE".to_owned())]);
        let aliases = BTreeMap::new();
        let mut seq = BTreeMap::new();
        let mut tc = Vec::new();
        let mut xe = Vec::new();
        let make_simple = |id: u64, instr: &str| InlineToken::FldSimple {
            node_id: NodeId(id),
            instr: instr.to_owned(),
            cached_tokens: Vec::new(),
            utf16_start: 0,
            cached_utf16_len: 0,
            style: style.clone(),
            hyperlink: None,
            revision_decoration: None,
        };
        let form_tokens = vec![
            make_simple(1, "NUMPAGES"),
            make_simple(2, "SECTIONPAGES"),
            make_simple(3, "SECTION"),
            make_simple(4, "FILENAME"),
            make_simple(5, r"FILENAME \p"),
            make_simple(6, "DATE"),
            make_simple(7, "PAGEREF mark"),
            make_simple(8, "STYLEREF heading1"),
            make_simple(9, "SEQ Fig"),
            make_simple(10, "SEQ Fig \\c"),
            InlineToken::FldChar {
                node_id: NodeId(11),
                kind: FldCharKind::Begin,
                utf16_offset: 0,
                legacy_form: Some(LegacyFormField {
                    fld_char_id: NodeId(11),
                    name: Some(std::sync::Arc::from("cb")),
                    enabled: true,
                    kind: LegacyFormKind::CheckBox { checked: true },
                }),
                style: style.clone(),
            },
            InlineToken::InstrText {
                text: "FORMCHECKBOX".to_owned(),
                style: style.clone(),
            },
            InlineToken::FldChar {
                node_id: NodeId(12),
                kind: FldCharKind::End,
                utf16_offset: 0,
                legacy_form: None,
                style: style.clone(),
            },
        ];
        let walked = WalkedParagraph {
            tokens: form_tokens,
            total_utf16_len: 0,
            sdt_controls: Vec::new(),
            bookmark_spans: Vec::new(),
            bookmark_start_ids: Vec::new(),
            bookmark_end_ids: Vec::new(),
            comment_spans: Vec::new(),
            change_markers: Vec::new(),
            ppr_change_author: None,
        };
        let mut seq_entries = Vec::new();
        let mut citation_tags = Vec::new();
        let mut runtime = FieldEvalRuntime::default();
        let mut ctx = FieldEvalCtx {
            metadata: &meta,
            settlement: &settlement,
            page_info: &page_info,
            current_paragraph_id: None,
            document_filename: Some("C:/docs/spec.docx"),
            reference_datetime: Some(dt),
            field_overrides: &overrides,
            style_aliases: &aliases,
            is_pass_two: true,
            seq_counters: &mut seq,
            extra_tc_entries: &mut tc,
            extra_xe_entries: &mut xe,
            extra_seq_entries: &mut seq_entries,
            table_formula_results: None,
            bibliography: None,
            extra_citation_tags: &mut citation_tags,
            user_identity: None,
            user_address: None,
            package_byte_size: None,
            current_outline_level: None,
            mail_merge_preview: None,
            runtime: &mut runtime,
        };
        let pieces = resolve_paragraph_tokens(&walked, &mut ctx);
        let texts: Vec<&str> = pieces
            .iter()
            .filter_map(|p| match p {
                ResolvedInlinePiece::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            vec![
                "7",
                "5",
                "2",
                "spec.docx",
                "C:/docs/spec.docx",
                "OVERRIDE",
                "3",
                "Sec 1b",
                "1",
                "1",
                "\u{2612}",
            ]
        );
    }

    fn build_doc_props_test_pkg(modeled: bool) -> rocx_store::OoxmlPackage {
        use rocx_store::WML_NS;

        use crate::tests::{ExtraTestPart, build_test_pkg_extra};

        let doc = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let styles = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
        );
        let settings = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>"#
        );
        let core_xml = concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" "#,
            r#"xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/">"#,
            r#"<dc:title><x>Nested </x>Spec</dc:title><dc:creator>Ada</dc:creator>"#,
            r#"<dc:subject>Layout</dc:subject><cp:keywords>k1</cp:keywords>"#,
            r#"<cp:lastModifiedBy>Bob</cp:lastModifiedBy><dc:description>Notes</dc:description>"#,
            r#"<dcterms:created>2025-01-02T03:04:05Z</dcterms:created>"#,
            r#"<dcterms:modified>2025-02-03T04:05:06Z</dcterms:modified>"#,
            r#"<dc:language/><cp:revision>3</cp:revision></cp:coreProperties>"#,
        );
        let app_xml = concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            r#"<Properties><Company><Sub>Acme</Sub></Company><Empty/><constructor>bad</constructor></Properties>"#,
        );
        let custom_xml = concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            r#"<Properties xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">"#,
            r#"<property name="Project"><vt:lpwstr>Rocx</vt:lpwstr></property>"#,
            r#"<property name="Blank"><vt:lpwstr>  </vt:lpwstr></property>"#,
            r#"<property name="__proto__"><vt:lpwstr>bad</vt:lpwstr></property>"#,
            r#"<property><vt:lpwstr>no-name</vt:lpwstr></property><other/></Properties>"#,
        );
        let (core_ct, app_ct, custom_ct) = if modeled {
            (
                "application/vnd.openxmlformats-package.core-properties+xml",
                "application/vnd.openxmlformats-officedocument.extended-properties+xml",
                "application/vnd.openxmlformats-officedocument.custom-properties+xml",
            )
        } else {
            (
                "application/octet-stream",
                "application/octet-stream",
                "application/octet-stream",
            )
        };
        let extras = [
            ExtraTestPart {
                part_path: "docProps/Core.xml",
                content_type: core_ct,
                rel_id: "rId10",
                rel_type: "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties",
                target: "../docProps/Core.xml",
                xml: core_xml,
            },
            ExtraTestPart {
                part_path: "docProps/app.xml",
                content_type: app_ct,
                rel_id: "rId11",
                rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties",
                target: "../docProps/app.xml",
                xml: app_xml,
            },
            ExtraTestPart {
                part_path: "docProps/custom.xml",
                content_type: custom_ct,
                rel_id: "rId12",
                rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties",
                target: "../docProps/custom.xml",
                xml: custom_xml,
            },
        ];
        build_test_pkg_extra(&doc, &styles, &settings, None, None, &extras)
    }

    #[test]
    fn package_metadata_extracts_modeled_and_raw_doc_props_with_sanitization() {
        for modeled in [true, false] {
            let pkg = build_doc_props_test_pkg(modeled);
            let meta = PackageMetadata::from_package(&pkg);
            assert_eq!(meta.get_property("title"), Some("Nested Spec"));
            assert_eq!(meta.get_property("creator"), Some("Ada"));
            assert_eq!(meta.get_property("subject"), Some("Layout"));
            assert_eq!(meta.get_property("keywords"), Some("k1"));
            assert_eq!(meta.get_property("lastModifiedBy"), Some("Bob"));
            assert_eq!(meta.get_property("description"), Some("Notes"));
            assert_eq!(meta.get_property("created"), Some("2025-01-02T03:04:05Z"));
            assert_eq!(meta.get_property("modified"), Some("2025-02-03T04:05:06Z"));
            assert_eq!(meta.get_property("company"), Some("Acme"));
            assert_eq!(meta.get_property("project"), Some("Rocx"));
            assert_eq!(meta.get_property("__proto__"), None);
            assert_eq!(meta.get_property("constructor"), None);
            assert_eq!(meta.get_property("prototype"), None);
            assert_eq!(meta.get_property("blank"), None);
        }
    }

    #[test]
    fn nested_complex_fields_depth_skip_cached_pieces_and_form_text() {
        use std::sync::Arc;

        use rocx_contracts::{AuthorColorIndex, RevisionDecoration, RevisionKind};
        use rocx_store::OoxmlPackage;

        use crate::walker::{InlineBreakKind, LegacyFormField, LegacyFormKind};

        let dummy_elem = Arc::new(OoxmlPackage::new_blank().main_part().root.clone());
        let style = ResolvedRunStyle::default();
        let rev = Some(RevisionDecoration {
            kind: RevisionKind::Insertion,
            author_color: AuthorColorIndex(0),
        });
        let mk_char =
            |id: u64, kind: FldCharKind, form: Option<LegacyFormField>| InlineToken::FldChar {
                node_id: NodeId(id),
                kind,
                utf16_offset: 0,
                legacy_form: form,
                style: style.clone(),
            };
        let mk_instr = |s: &str| InlineToken::InstrText {
            text: s.to_owned(),
            style: style.clone(),
        };
        let mk_simple =
            |id: u64, instr: &str, cached_tokens: Vec<InlineToken>| InlineToken::FldSimple {
                node_id: NodeId(id),
                instr: instr.to_owned(),
                cached_tokens,
                utf16_start: 0,
                cached_utf16_len: 1,
                style: style.clone(),
                hyperlink: None,
                revision_decoration: None,
            };
        let mk_text =
            |id: u64, s: &str, vanish: bool, dec: Option<RevisionDecoration>| InlineToken::Text {
                node_id: NodeId(id),
                text: s.to_owned(),
                utf16_start: 0,
                utf16_len: s.len() as u32,
                style: style.clone(),
                hyperlink: None,
                vanish,
                bidi_dir: None,
                revision_decoration: dec,
            };

        let cached_all_variants = vec![
            mk_text(101, "vis", false, None),
            mk_text(102, "hid", true, None),
            InlineToken::Tab {
                node_id: NodeId(103),
                utf16_start: 3,
                style: style.clone(),
                hyperlink: None,
                vanish: false,
                revision_decoration: None,
            },
            InlineToken::Break {
                node_id: NodeId(104),
                kind: InlineBreakKind::Line,
                utf16_start: 4,
                style: style.clone(),
                vanish: false,
                revision_decoration: None,
            },
            InlineToken::SoftHyphen {
                node_id: NodeId(105),
                utf16_start: 5,
                style: style.clone(),
                vanish: false,
                revision_decoration: None,
            },
            InlineToken::Drawing {
                node_id: NodeId(106),
                element: Arc::clone(&dummy_elem),
                is_anchored: false,
                utf16_start: 6,
                style: style.clone(),
                vanish: false,
                revision_decoration: None,
            },
            InlineToken::Math {
                node_id: NodeId(107),
                element: Arc::clone(&dummy_elem),
                is_display: false,
                utf16_start: 7,
                style: style.clone(),
                vanish: false,
                revision_decoration: None,
            },
            InlineToken::NoteReference {
                node_id: NodeId(108),
                note_id: 1,
                is_footnote: true,
                custom_mark_follows: false,
                is_note_ref_marker: false,
                utf16_start: 8,
                utf16_len: 1,
                style: style.clone(),
                hyperlink: None,
                vanish: false,
                revision_decoration: rev,
            },
        ];

        let mut tokens = vec![
            // Nested complex + FldSimple in instruction buffer expands to "TITLE".
            mk_char(1, FldCharKind::Begin, None),
            mk_char(2, FldCharKind::Begin, None),
            mk_instr(r#"DOCPROPERTY "p""#),
            mk_char(3, FldCharKind::Separate, None),
            mk_char(4, FldCharKind::End, None),
            mk_simple(5, r#"DOCPROPERTY "q""#, Vec::new()),
            mk_char(6, FldCharKind::Separate, None),
            mk_char(7, FldCharKind::End, None),
            // Complex result containing FldSimple with all 8 ResolvedInlinePiece kinds + nested complex field.
            mk_char(10, FldCharKind::Begin, None),
            mk_instr("UNKNOWN_OUTER"),
            mk_char(11, FldCharKind::Separate, None),
            mk_simple(12, "UNKNOWN_INNER", cached_all_variants),
            mk_char(13, FldCharKind::Begin, None),
            mk_instr("UNKNOWN_C"),
            mk_char(14, FldCharKind::Separate, None),
            mk_text(15, "c", false, rev),
            mk_char(16, FldCharKind::End, None),
            mk_char(17, FldCharKind::End, None),
            // FORMTEXT variants: cached text, legacy default text, empty fallback.
            mk_char(20, FldCharKind::Begin, None),
            mk_instr("FORMTEXT"),
            mk_char(21, FldCharKind::Separate, None),
            mk_text(22, "filled", false, None),
            mk_char(23, FldCharKind::End, None),
            mk_char(
                24,
                FldCharKind::Begin,
                Some(LegacyFormField {
                    fld_char_id: NodeId(24),
                    name: None,
                    enabled: true,
                    kind: LegacyFormKind::TextInput {
                        default_text: "def".to_owned(),
                    },
                }),
            ),
            mk_instr("FORMTEXT"),
            mk_char(25, FldCharKind::Separate, None),
            mk_char(26, FldCharKind::End, None),
            mk_char(27, FldCharKind::Begin, None),
            mk_instr("FORMTEXT"),
            mk_char(28, FldCharKind::Separate, None),
            mk_char(29, FldCharKind::End, None),
            // TC / XE field instructions.
            mk_simple(30, r#"TC "Topic" \f C \l 2"#, Vec::new()),
            mk_simple(31, r#"XE "IndexEntry""#, Vec::new()),
        ];

        // Exceed MAX_FIELD_EXPANSION_DEPTH so skip_balanced_field consumes excess nesting safely.
        for i in 0..=(MAX_FIELD_EXPANSION_DEPTH + 1) {
            tokens.push(mk_char(200 + i as u64, FldCharKind::Begin, None));
        }
        tokens.push(mk_instr("PAGE"));
        tokens.push(mk_char(299, FldCharKind::Separate, None));
        tokens.push(mk_text(300, "deep", false, None));
        for i in 0..=(MAX_FIELD_EXPANSION_DEPTH + 1) {
            tokens.push(mk_char(400 + i as u64, FldCharKind::End, None));
        }

        let walked = WalkedParagraph {
            tokens,
            total_utf16_len: 0,
            sdt_controls: Vec::new(),
            bookmark_spans: Vec::new(),
            bookmark_start_ids: Vec::new(),
            bookmark_end_ids: Vec::new(),
            comment_spans: Vec::new(),
            change_markers: Vec::new(),
            ppr_change_author: None,
        };
        let meta = PackageMetadata {
            title: Some("ResolvedTitle".to_owned()),
            custom_properties: BTreeMap::from([
                ("p".to_owned(), "TI".to_owned()),
                ("q".to_owned(), "TLE".to_owned()),
            ]),
            ..PackageMetadata::default()
        };
        let settlement = FieldSettlementState::default();
        let page_info = ParagraphPageInfo {
            page_index: 0,
            display_page_number: 1,
            formatted_page_number: "1".to_owned(),
            section_index: 0,
            section_page_count: 1,
            page_number_format: NumberFormat::Decimal,
            chapter_prefix: None,
        };
        let overrides = BTreeMap::new();
        let aliases = BTreeMap::new();
        let mut seq = BTreeMap::new();
        let mut tc = Vec::new();
        let mut xe = Vec::new();
        let mut seq_entries = Vec::new();
        let mut citation_tags = Vec::new();
        let mut runtime = FieldEvalRuntime::default();
        let mut ctx = FieldEvalCtx {
            metadata: &meta,
            settlement: &settlement,
            page_info: &page_info,
            current_paragraph_id: None,
            document_filename: None,
            reference_datetime: None,
            field_overrides: &overrides,
            style_aliases: &aliases,
            is_pass_two: true,
            seq_counters: &mut seq,
            extra_tc_entries: &mut tc,
            extra_xe_entries: &mut xe,
            extra_seq_entries: &mut seq_entries,
            table_formula_results: None,
            bibliography: None,
            extra_citation_tags: &mut citation_tags,
            user_identity: None,
            user_address: None,
            package_byte_size: None,
            current_outline_level: None,
            mail_merge_preview: None,
            runtime: &mut runtime,
        };

        let pieces = resolve_paragraph_tokens(&walked, &mut ctx);
        let texts: Vec<&str> = pieces
            .iter()
            .filter_map(|p| match p {
                ResolvedInlinePiece::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["ResolvedTitle", "vis", "c", "filled", "def"]);
        assert!(
            pieces
                .iter()
                .any(|p| matches!(p, ResolvedInlinePiece::Hidden { .. }))
        );
        assert!(
            pieces
                .iter()
                .any(|p| matches!(p, ResolvedInlinePiece::Tab { .. }))
        );
        assert!(
            pieces
                .iter()
                .any(|p| matches!(p, ResolvedInlinePiece::Break { .. }))
        );
        assert!(
            pieces
                .iter()
                .any(|p| matches!(p, ResolvedInlinePiece::SoftHyphen { .. }))
        );
        assert!(
            pieces
                .iter()
                .any(|p| matches!(p, ResolvedInlinePiece::Drawing { .. }))
        );
        assert!(
            pieces
                .iter()
                .any(|p| matches!(p, ResolvedInlinePiece::Math { .. }))
        );
        assert!(
            pieces
                .iter()
                .any(|p| matches!(p, ResolvedInlinePiece::NoteReference { .. }))
        );
        assert_eq!(tc, vec![("Topic".to_owned(), 2, Some("C".to_owned()))]);
        assert_eq!(
            xe.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
            vec!["IndexEntry"]
        );
    }

    #[test]
    fn datetime_formatting_covers_all_months_12h_clock_and_case_insensitive_tokens() {
        use crate::field_switches::{hour_12, month_full_name, month_short_name, slice_matches_ci};
        use super::{FieldDateTime, format_datetime};

        let expected_short = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let expected_full = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        for (idx, m) in (1u8..=12).enumerate() {
            assert_eq!(month_short_name(m), expected_short[idx]);
            assert_eq!(month_full_name(m), expected_full[idx]);
        }
        assert_eq!(month_short_name(0), "");
        assert_eq!(month_short_name(13), "");
        assert_eq!(month_full_name(0), "");
        assert_eq!(month_full_name(13), "");

        assert_eq!(hour_12(0), 12);
        assert_eq!(hour_12(12), 12);
        assert_eq!(hour_12(13), 1);
        assert_eq!(hour_12(23), 11);

        assert!(!slice_matches_ci(&['a', 'm'], "am/pm"));
        assert!(slice_matches_ci(&['A', 'm', '/', 'p', 'M'], "am/pm"));
        assert!(!slice_matches_ci(&['x', 'm', '/', 'p', 'm'], "am/pm"));

        let am_dt = FieldDateTime {
            year: 2025,
            month: 3,
            day: 4,
            hour: 0,
            minute: 5,
            second: 6,
        };
        assert_eq!(
            format_datetime(
                am_dt,
                "yyyy-yy MMMM MMM MM M dd d 'at' HH H hh h mm m ss s AM/PM am/pm z"
            ),
            "2025-25 March Mar 03 3 04 4 at 00 0 12 12 05 5 06 6 AM am z"
        );

        let pm_dt = FieldDateTime {
            year: 2025,
            month: 11,
            day: 24,
            hour: 15,
            minute: 9,
            second: 8,
        };
        assert_eq!(
            format_datetime(pm_dt, "yyyy-MM-dd hh:mm:ss AM/PM / am/pm"),
            "2025-11-24 03:09:08 PM / pm"
        );
    }

    #[test]
    fn alphabetical_index_groups_subentries_collapses_ranges_and_formats_cross_refs() {
        use super::{IndexSpec, build_alphabetical_index_entries};
        use crate::model::CollectedIndexEntry;

        let entries = vec![
            CollectedIndexEntry {
                text: "42".to_owned(),
                main_entry: "42".to_owned(),
                sub_entry: None,
                sub_sub_entry: None,
                cross_ref_text: None,
                range_bookmark: None,
                bold_page: false,
                italic_page: false,
                entry_type: None,
                page_index: 0,
                page_number: "1".to_owned(),
                paragraph_id: NodeId(1),
            },
            CollectedIndexEntry {
                text: "Animals:Cats:Siamese".to_owned(),
                main_entry: "Animals".to_owned(),
                sub_entry: Some("Cats".to_owned()),
                sub_sub_entry: Some("Siamese".to_owned()),
                cross_ref_text: None,
                range_bookmark: None,
                bold_page: false,
                italic_page: false,
                entry_type: None,
                page_index: 2,
                page_number: "3".to_owned(),
                paragraph_id: NodeId(2),
            },
            CollectedIndexEntry {
                text: "Animals:Cats:Siamese".to_owned(),
                main_entry: "Animals".to_owned(),
                sub_entry: Some("Cats".to_owned()),
                sub_sub_entry: Some("Siamese".to_owned()),
                cross_ref_text: None,
                range_bookmark: None,
                bold_page: false,
                italic_page: false,
                entry_type: None,
                page_index: 3,
                page_number: "4".to_owned(),
                paragraph_id: NodeId(3),
            },
            CollectedIndexEntry {
                text: "Animals:Cats:Siamese".to_owned(),
                main_entry: "Animals".to_owned(),
                sub_entry: Some("Cats".to_owned()),
                sub_sub_entry: Some("Siamese".to_owned()),
                cross_ref_text: None,
                range_bookmark: None,
                bold_page: false,
                italic_page: false,
                entry_type: None,
                page_index: 4,
                page_number: "5".to_owned(),
                paragraph_id: NodeId(4),
            },
            CollectedIndexEntry {
                text: "Animals:Cats:Siamese".to_owned(),
                main_entry: "Animals".to_owned(),
                sub_entry: Some("Cats".to_owned()),
                sub_sub_entry: Some("Siamese".to_owned()),
                cross_ref_text: None,
                range_bookmark: None,
                bold_page: false,
                italic_page: false,
                entry_type: None,
                page_index: 4,
                page_number: "5".to_owned(),
                paragraph_id: NodeId(5),
            },
            CollectedIndexEntry {
                text: "Animals:Dogs".to_owned(),
                main_entry: "Animals".to_owned(),
                sub_entry: Some("Dogs".to_owned()),
                sub_sub_entry: None,
                cross_ref_text: None,
                range_bookmark: Some("bm_dogs".to_owned()),
                bold_page: true,
                italic_page: true,
                entry_type: None,
                page_index: 6,
                page_number: "7".to_owned(),
                paragraph_id: NodeId(6),
            },
            CollectedIndexEntry {
                text: "Felines".to_owned(),
                main_entry: "Felines".to_owned(),
                sub_entry: None,
                sub_sub_entry: None,
                cross_ref_text: Some("See Animals:Cats".to_owned()),
                range_bookmark: None,
                bold_page: false,
                italic_page: false,
                entry_type: None,
                page_index: 1,
                page_number: "2".to_owned(),
                paragraph_id: NodeId(7),
            },
            CollectedIndexEntry {
                text: "OtherType".to_owned(),
                main_entry: "OtherType".to_owned(),
                sub_entry: None,
                sub_sub_entry: None,
                cross_ref_text: None,
                range_bookmark: None,
                bold_page: false,
                italic_page: false,
                entry_type: Some("chem".to_owned()),
                page_index: 0,
                page_number: "1".to_owned(),
                paragraph_id: NodeId(8),
            },
        ];

        let mut bookmarks = BTreeMap::new();
        bookmarks.insert(
            "bm_dogs".to_owned(),
            BookmarkPageLocation {
                name: "bm_dogs".to_owned(),
                part_id: PartId::new("word/document.xml").unwrap(),
                paragraph_id: NodeId(6),
                page_index: 6,
                display_page_number: "7".to_owned(),
                end_page_index: 8,
                end_display_page_number: "9".to_owned(),
                outline_level: None,
                text: "Dogs section".to_owned(),
            },
        );

        let spec = IndexSpec {
            columns: 2,
            heading_template: Some("A".to_owned()),
            separator: ", ".to_owned(),
            run_in: false,
            entry_type: None,
        };
        let groups = build_alphabetical_index_entries(&entries, &spec, &bookmarks);
        let headings: Vec<&str> = groups.iter().map(|g| g.heading.as_str()).collect();
        assert_eq!(headings, vec!["#", "A", "F"]);

        let a_group = &groups[1];
        assert_eq!(a_group.entries[0].text, "Animals");
        assert_eq!(a_group.entries[0].sub_entries.len(), 2);
        assert_eq!(a_group.entries[0].sub_entries[0].text, "Cats");
        assert_eq!(
            a_group.entries[0].sub_entries[0].sub_entries[0].pages_text,
            "3\u{2013}5"
        );
        assert_eq!(a_group.entries[0].sub_entries[1].pages_text, "7\u{2013}9");
        assert!(a_group.entries[0].sub_entries[1].bold_page);
        assert!(a_group.entries[0].sub_entries[1].italic_page);

        let f_group = &groups[2];
        assert_eq!(
            f_group.entries[0].cross_ref_text.as_deref(),
            Some("See Animals:Cats")
        );
    }

    #[test]
    fn xe_escaped_colons_quotes_entry_type_filtering_and_index_spec_switches() {
        use super::{build_alphabetical_index_entries, format_index_paragraphs, parse_index_spec};
        use crate::model::CollectedIndexEntry;

        let parsed_xe = parse_field_instruction(
            r#"XE "Ratio\: \"A\"\\B:Sub\:1:Sub2:Ignored" \f "chem" \r "bm1" \b \i \t "See X""#,
        );
        assert_eq!(
            parsed_xe,
            FieldKind::Xe {
                text: r#"Ratio: "A"\B:Sub:1:Sub2:Ignored"#.to_owned(),
                main_entry: r#"Ratio: "A"\B"#.to_owned(),
                sub_entry: Some("Sub:1".to_owned()),
                sub_sub_entry: Some("Sub2:Ignored".to_owned()),
                cross_ref_text: Some("See X".to_owned()),
                range_bookmark: Some("bm1".to_owned()),
                bold_page: true,
                italic_page: true,
                entry_type: Some("chem".to_owned()),
            }
        );

        let spec = parse_index_spec(r#"INDEX \c "9" \h "a" \e "; " \r \f "chem""#)
            .expect("valid INDEX spec");
        assert_eq!(spec.columns, 4);
        assert_eq!(spec.heading_template.as_deref(), Some("a"));
        assert_eq!(spec.separator, "; ");
        assert!(spec.run_in);
        assert_eq!(spec.entry_type.as_deref(), Some("chem"));

        let empty_hdr_spec =
            parse_index_spec(r#"INDEX \c "0" \h """#).expect("valid empty header spec");
        assert_eq!(empty_hdr_spec.columns, 1);
        assert_eq!(empty_hdr_spec.heading_template.as_deref(), Some(""));

        let entries = vec![
            CollectedIndexEntry {
                text: "Water:Boiling".to_owned(),
                main_entry: "Water".to_owned(),
                sub_entry: Some("Boiling".to_owned()),
                sub_sub_entry: None,
                cross_ref_text: None,
                range_bookmark: None,
                bold_page: false,
                italic_page: false,
                entry_type: Some("chem".to_owned()),
                page_index: 1,
                page_number: "2".to_owned(),
                paragraph_id: NodeId(1),
            },
            CollectedIndexEntry {
                text: "Water:Density".to_owned(),
                main_entry: "Water".to_owned(),
                sub_entry: Some("Density".to_owned()),
                sub_sub_entry: None,
                cross_ref_text: None,
                range_bookmark: None,
                bold_page: false,
                italic_page: false,
                entry_type: Some("chem".to_owned()),
                page_index: 4,
                page_number: "5".to_owned(),
                paragraph_id: NodeId(2),
            },
            CollectedIndexEntry {
                text: "Widget".to_owned(),
                main_entry: "Widget".to_owned(),
                sub_entry: None,
                sub_sub_entry: None,
                cross_ref_text: None,
                range_bookmark: None,
                bold_page: false,
                italic_page: false,
                entry_type: None,
                page_index: 0,
                page_number: "1".to_owned(),
                paragraph_id: NodeId(3),
            },
        ];

        let groups = build_alphabetical_index_entries(&entries, &spec, &BTreeMap::new());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].entries.len(), 1);
        assert_eq!(groups[0].entries[0].text, "Water");

        let rendered = format_index_paragraphs(&groups, &spec);
        assert_eq!(rendered.len(), 2);
        assert_eq!(rendered[0].text, "w");
        assert!(rendered[0].is_heading);
        assert_eq!(rendered[1].style_id, "Index1");
        assert_eq!(rendered[1].text, "Water; Boiling; 2; Density; 5");
    }

    #[test]
    fn citation_and_bibliography_field_parsing_and_evaluation() {
        use super::{FieldKind, parse_field_instruction};
        use rocx_contracts::CitationStyle;
        use rocx_store::{BibAuthor, BibSource, BibSourceType, BibliographyStore};

        assert_eq!(
            parse_field_instruction(r#"CITATION Knuth97 \l 1033 \p "12-15" \n \y"#),
            FieldKind::Citation {
                tag: "Knuth97".to_owned(),
                pages: Some("12-15".to_owned()),
                suppress_author: true,
                suppress_year: true,
                suppress_title: false,
            }
        );
        assert_eq!(
            parse_field_instruction("BIBLIOGRAPHY"),
            FieldKind::Bibliography
        );

        let mut bib = BibliographyStore {
            selected_style: CitationStyle::Ieee,
            sources: BTreeMap::new(),
        };
        bib.sources.insert(
            "Beta20".to_owned(),
            BibSource {
                tag: "Beta20".to_owned(),
                source_type: BibSourceType::Book,
                title: "Beta Book".to_owned(),
                authors: vec![BibAuthor {
                    first: "Bob".to_owned(),
                    middle: String::new(),
                    last: "Beta".to_owned(),
                    corporate: None,
                }],
                year: "2020".to_owned(),
                publisher: "Press".to_owned(),
                city: String::new(),
                journal_name: String::new(),
                volume: String::new(),
                issue: String::new(),
                pages: String::new(),
                url: String::new(),
                doi: String::new(),
                access_date: String::new(),
            },
        );
        bib.sources.insert(
            "Alpha19".to_owned(),
            BibSource {
                tag: "Alpha19".to_owned(),
                source_type: BibSourceType::JournalArticle,
                title: "Alpha Paper".to_owned(),
                authors: vec![BibAuthor {
                    first: "Ada".to_owned(),
                    middle: String::new(),
                    last: "Alpha".to_owned(),
                    corporate: None,
                }],
                year: "2019".to_owned(),
                publisher: String::new(),
                city: String::new(),
                journal_name: "J. Computing".to_owned(),
                volume: "1".to_owned(),
                issue: "2".to_owned(),
                pages: "3-9".to_owned(),
                url: String::new(),
                doi: String::new(),
                access_date: String::new(),
            },
        );

        let meta = PackageMetadata::default();
        let settlement = FieldSettlementState {
            cited_tags: vec!["Beta20".to_owned(), "Alpha19".to_owned()],
            ..FieldSettlementState::default()
        };
        let page_info = ParagraphPageInfo {
            page_index: 0,
            display_page_number: 1,
            formatted_page_number: "1".to_owned(),
            section_index: 0,
            section_page_count: 1,
            page_number_format: NumberFormat::Decimal,
            chapter_prefix: None,
        };
        let overrides = BTreeMap::new();
        let aliases = BTreeMap::new();
        let mut seq = BTreeMap::new();
        let mut tc = Vec::new();
        let mut xe = Vec::new();
        let mut seq_entries = Vec::new();
        let mut citation_tags = Vec::new();
        let mut runtime = FieldEvalRuntime::default();
        let walked = WalkedParagraph {
            tokens: vec![
                InlineToken::FldSimple {
                    instr: r#"CITATION Alpha19 \l 1033 \p "42""#.to_owned(),
                    cached_tokens: vec![],
                    utf16_start: 0,
                    cached_utf16_len: 0,
                    style: ResolvedRunStyle::default(),
                    hyperlink: None,
                    node_id: NodeId(11),
                    revision_decoration: None,
                },
                InlineToken::FldSimple {
                    instr: "CITATION Beta20 \\l 1033".to_owned(),
                    cached_tokens: vec![],
                    utf16_start: 0,
                    cached_utf16_len: 0,
                    style: ResolvedRunStyle::default(),
                    hyperlink: None,
                    node_id: NodeId(12),
                    revision_decoration: None,
                },
            ],
            total_utf16_len: 0,
            ..WalkedParagraph::default()
        };
        let mut ctx = FieldEvalCtx {
            metadata: &meta,
            settlement: &settlement,
            page_info: &page_info,
            current_paragraph_id: None,
            document_filename: None,
            reference_datetime: None,
            field_overrides: &overrides,
            style_aliases: &aliases,
            is_pass_two: true,
            seq_counters: &mut seq,
            extra_tc_entries: &mut tc,
            extra_xe_entries: &mut xe,
            extra_seq_entries: &mut seq_entries,
            table_formula_results: None,
            bibliography: Some(&bib),
            extra_citation_tags: &mut citation_tags,
            user_identity: None,
            user_address: None,
            package_byte_size: None,
            current_outline_level: None,
            mail_merge_preview: None,
            runtime: &mut runtime,
        };
        let pieces = resolve_paragraph_tokens(&walked, &mut ctx);
        let texts: Vec<&str> = pieces
            .iter()
            .filter_map(|p| match p {
                ResolvedInlinePiece::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["[2, p. 42]", "[1]"]);
        assert_eq!(citation_tags, vec!["Alpha19", "Beta20"]);
    }

    #[test]
    fn pageref_formatted_branch_honors_settled_display_page_number_over_physical_index() {
        let mut settlement = FieldSettlementState {
            total_pages: 6,
            ..FieldSettlementState::default()
        };
        let target_pid = NodeId(77);
        settlement.bookmarks.insert(
            "TargetBM".to_owned(),
            BookmarkPageLocation {
                name: "TargetBM".to_owned(),
                part_id: PartId::new("word/document.xml").unwrap(),
                paragraph_id: target_pid,
                page_index: 0,
                display_page_number: "iv".to_owned(),
                end_page_index: 0,
                end_display_page_number: "iv".to_owned(),
                outline_level: None,
                text: "Start".to_owned(),
            },
        );
        settlement.paragraph_pages.insert(
            target_pid,
            ParagraphPageInfo {
                page_index: 0,
                display_page_number: 4,
                formatted_page_number: "iv".to_owned(),
                section_index: 0,
                section_page_count: 3,
                page_number_format: NumberFormat::LowerRoman,
                chapter_prefix: None,
            },
        );
        let meta = PackageMetadata::default();
        let page_info = ParagraphPageInfo {
            page_index: 0,
            display_page_number: 4,
            formatted_page_number: "iv".to_owned(),
            section_index: 0,
            section_page_count: 3,
            page_number_format: NumberFormat::LowerRoman,
            chapter_prefix: None,
        };
        let overrides = BTreeMap::new();
        let aliases = BTreeMap::new();
        let mut seq = BTreeMap::new();
        let mut tc = Vec::new();
        let mut xe = Vec::new();
        let mut seq_entries = Vec::new();
        let mut citation_tags = Vec::new();
        let mut runtime = FieldEvalRuntime::default();
        let walked = WalkedParagraph {
            tokens: vec![InlineToken::FldSimple {
                instr: "PAGEREF TargetBM \\* Roman".to_owned(),
                cached_tokens: vec![],
                utf16_start: 0,
                cached_utf16_len: 0,
                style: ResolvedRunStyle::default(),
                hyperlink: None,
                node_id: NodeId(89),
                revision_decoration: None,
            }],
            total_utf16_len: 0,
            ..WalkedParagraph::default()
        };
        let mut ctx = FieldEvalCtx {
            metadata: &meta,
            settlement: &settlement,
            page_info: &page_info,
            current_paragraph_id: None,
            document_filename: None,
            reference_datetime: None,
            field_overrides: &overrides,
            style_aliases: &aliases,
            is_pass_two: true,
            seq_counters: &mut seq,
            extra_tc_entries: &mut tc,
            extra_xe_entries: &mut xe,
            extra_seq_entries: &mut seq_entries,
            table_formula_results: None,
            bibliography: None,
            extra_citation_tags: &mut citation_tags,
            user_identity: None,
            user_address: None,
            package_byte_size: None,
            current_outline_level: None,
            mail_merge_preview: None,
            runtime: &mut runtime,
        };
        let pieces = resolve_paragraph_tokens(&walked, &mut ctx);
        let rendered: String = pieces
            .iter()
            .filter_map(|p| match p {
                ResolvedInlinePiece::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(rendered, "IV");
    }

    fn eval_single_walked(
        tokens: Vec<InlineToken>,
        meta: &PackageMetadata,
        settlement: &FieldSettlementState,
        runtime: &mut FieldEvalRuntime,
        options: &crate::line_break::LayoutOptions<'_>,
        package_byte_size: Option<u64>,
        outline_level: Option<u8>,
    ) -> Vec<ResolvedInlinePiece> {
        let aliases = BTreeMap::new();
        let mut seq = BTreeMap::new();
        let mut tc = Vec::new();
        let mut xe = Vec::new();
        let mut seq_entries = Vec::new();
        let mut cite_tags = Vec::new();
        let page_info = ParagraphPageInfo {
            page_index: 0,
            display_page_number: 1,
            formatted_page_number: "1".to_owned(),
            section_index: 0,
            section_page_count: 1,
            page_number_format: NumberFormat::Decimal,
            chapter_prefix: None,
        };
        let walked = WalkedParagraph {
            tokens,
            total_utf16_len: 0,
            ..WalkedParagraph::default()
        };
        let mut ctx = FieldEvalCtx {
            metadata: meta,
            settlement,
            page_info: &page_info,
            current_paragraph_id: Some(NodeId(1)),
            document_filename: options.document_filename,
            reference_datetime: options.reference_datetime,
            field_overrides: &options.field_overrides,
            style_aliases: &aliases,
            is_pass_two: true,
            seq_counters: &mut seq,
            extra_tc_entries: &mut tc,
            extra_xe_entries: &mut xe,
            extra_seq_entries: &mut seq_entries,
            table_formula_results: None,
            bibliography: None,
            extra_citation_tags: &mut cite_tags,
            user_identity: options.user_identity,
            user_address: options.user_address,
            package_byte_size,
            current_outline_level: outline_level,
            mail_merge_preview: options.mail_merge_preview,
            runtime,
        };
        resolve_paragraph_tokens(&walked, &mut ctx)
    }

    fn pieces_plain_text(pieces: &[ResolvedInlinePiece]) -> String {
        pieces
            .iter()
            .filter_map(|p| match p {
                ResolvedInlinePiece::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn fld_simple(instr: &str, id: u64) -> InlineToken {
        InlineToken::FldSimple {
            instr: instr.to_owned(),
            cached_tokens: vec![],
            utf16_start: 0,
            cached_utf16_len: 0,
            style: ResolvedRunStyle::default(),
            hyperlink: None,
            node_id: NodeId(id),
            revision_decoration: None,
        }
    }

    #[test]
    fn dates_edittime_revnum_filesize_template_docvariable_and_user_identity() {
        use rocx_contracts::{AuthorIdentity, ResourceLimits};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use super::FieldDateTime;

        let core_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
    xmlns:dcterms="http://purl.org/dc/terms/">
  <dcterms:created>2023-05-10T09:15:30Z</dcterms:created>
  <dcterms:modified>2024-11-20T18:45:00Z</dcterms:modified>
  <cp:lastPrinted>2024-12-01T08:05:00Z</cp:lastPrinted>
  <cp:revision>17</cp:revision>
</cp:coreProperties>"#;
        let app_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">
  <TotalTime>42</TotalTime>
</Properties>"#;
        let settings_xml = format!(
            r#"<w:settings xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <w:attachedTemplate r:id="rIdTpl"/>
  <w:docVars>
    <w:docVar w:name="ProjectCode" w:val="RCX-51"/>
  </w:docVars>
</w:settings>"#
        );
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rIdTpl" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate" Target="file:///C:/Templates/LegalBrief.dotx" TargetMode="External"/>
</Relationships>"#
        );
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip_bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/_rels/settings.xml.rels".to_owned(), settings_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("docProps/core.xml".to_owned(), core_xml.as_bytes()),
            ("docProps/app.xml".to_owned(), app_xml.as_bytes()),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).expect("pkg");

        let meta = PackageMetadata::from_package(&pkg);
        let settlement = FieldSettlementState::default();
        let mut rt = FieldEvalRuntime::default();
        let uid = AuthorIdentity {
            name: "Ada Lovelace".to_owned(),
            initials: "AL".to_owned(),
        };
        let opts = crate::line_break::LayoutOptions {
            reference_datetime: Some(FieldDateTime {
                year: 2020,
                month: 1,
                day: 2,
                hour: 3,
                minute: 4,
                second: 5,
            }),
            user_identity: Some(&uid),
            user_address: Some("10 Fleet Street"),
            ..Default::default()
        };

        let run = |instr: &str, rt: &mut FieldEvalRuntime, o: &crate::line_break::LayoutOptions<'_>| {
            pieces_plain_text(&eval_single_walked(
                vec![fld_simple(instr, 10)],
                &meta,
                &settlement,
                rt,
                o,
                Some(2097152),
                None,
            ))
        };

        assert_eq!(run("CREATEDATE \\@ \"yyyy-MM-dd\"", &mut rt, &opts), "2023-05-10");
        assert_eq!(run("SAVEDATE \\@ \"yyyy-MM-dd HH:mm\"", &mut rt, &opts), "2024-11-20 18:45");
        assert_eq!(run("PRINTDATE \\@ \"dddd MMM d\"", &mut rt, &opts), "Sunday Dec 1");
        assert_eq!(run("EDITTIME", &mut rt, &opts), "42");
        assert_eq!(run("REVNUM", &mut rt, &opts), "17");
        assert_eq!(run("FILESIZE", &mut rt, &opts), "2097152");
        assert_eq!(run("FILESIZE \\k", &mut rt, &opts), "2048");
        assert_eq!(run("FILESIZE \\m \\# \"0.0\"", &mut rt, &opts), "2.0");
        assert_eq!(run("TEMPLATE", &mut rt, &opts), "LegalBrief.dotx");
        assert_eq!(run("TEMPLATE \\p", &mut rt, &opts), "C:/Templates/LegalBrief.dotx");
        assert_eq!(run("DOCVARIABLE projectcode \\* Lower", &mut rt, &opts), "rcx-51");
        assert_eq!(run("USERNAME", &mut rt, &opts), "Ada Lovelace");
        assert_eq!(run("USERINITIALS", &mut rt, &opts), "AL");
        assert_eq!(run("USERADDRESS", &mut rt, &opts), "10 Fleet Street");

        // Fallback when metadata/options absent.
        let empty_meta = PackageMetadata::default();
        let empty_opts = crate::line_break::LayoutOptions {
            reference_datetime: opts.reference_datetime,
            ..Default::default()
        };
        let mut rt2 = FieldEvalRuntime::default();
        assert_eq!(
            pieces_plain_text(&eval_single_walked(
                vec![
                    fld_simple("CREATEDATE \\@ \"yyyy\"", 11),
                    fld_simple("PRINTDATE", 12),
                    fld_simple("TEMPLATE", 13),
                    fld_simple("USERNAME", 14),
                    fld_simple("USERINITIALS", 15),
                    fld_simple("USERADDRESS", 16),
                ],
                &empty_meta,
                &settlement,
                &mut rt2,
                &empty_opts,
                None,
                None,
            )),
            "2020Normal.dotmUserU"
        );
    }

    #[test]
    fn if_compare_set_quote_lazy_branch_and_depth_limit() {
        let meta = PackageMetadata::default();
        let settlement = FieldSettlementState::default();
        let opts = crate::line_break::LayoutOptions::default();

        // All 8 comparison operators + wildcards + lazy SET branch (untaken branch MUST NOT run).
        let mut tokens = vec![
            fld_simple("IF 10 > 2 \"gt\" \"le\"", 1),
            fld_simple("IF 2 >= 2 \"ge\" \"lt\"", 2),
            fld_simple("IF 1 < 2 \"lt\" \"ge\"", 3),
            fld_simple("IF 3 <= 3 \"le\" \"gt\"", 4),
            fld_simple("IF \"alpha\" = \"ALPHA\" \"eq\" \"ne\"", 5),
            fld_simple("IF \"alpha\" = \"alpha\" \"eq\" \"ne\"", 30),
            fld_simple("IF \"alpha\" == \"alpha\" \"ee\" \"ne\"", 6),
            fld_simple("IF \"a\" <> \"b\" \"neq\" \"eq\"", 7),
            fld_simple("IF 5 != 6 \"ne2\" \"eq\"", 8),
            fld_simple("IF \"Rocx-51\" = \"Rocx-*\" \"wild\" \"no\"", 9),
            fld_simple("IF \"cat\" = \"c?t\" \"q\" \"no\"", 10),
            fld_simple("COMPARE 42 >= 42", 11),
            fld_simple("COMPARE 1 = 2", 12),
            fld_simple("QUOTE \"hi\" \\* Upper", 13),
        ];
        // Complex IF with SET in untaken false branch vs taken true branch:
        // IF 1 = 1 { SET Chosen "Yes" } { SET Skipped "No" }
        tokens.extend([
            InlineToken::FldChar { kind: FldCharKind::Begin, style: ResolvedRunStyle::default(), node_id: NodeId(20), utf16_offset: 0, legacy_form: None },
            InlineToken::InstrText { text: "IF 1 = 1 \"".to_owned(), style: ResolvedRunStyle::default() },
            fld_simple("SET Chosen \"Yes\"", 22),
            InlineToken::InstrText { text: "\" \"".to_owned(), style: ResolvedRunStyle::default() },
            fld_simple("SET Skipped \"No\"", 24),
            InlineToken::InstrText { text: "\"".to_owned(), style: ResolvedRunStyle::default() },
            InlineToken::FldChar { kind: FldCharKind::Separate, style: ResolvedRunStyle::default(), node_id: NodeId(26), utf16_offset: 0, legacy_form: None },
            InlineToken::FldChar { kind: FldCharKind::End, style: ResolvedRunStyle::default(), node_id: NodeId(27), utf16_offset: 0, legacy_form: None },
            fld_simple("REF Chosen", 28),
            fld_simple("REF Skipped", 29),
        ]);

        let mut rt = FieldEvalRuntime::default();
        let pieces = eval_single_walked(tokens, &meta, &settlement, &mut rt, &opts, None, None);
        assert_eq!(pieces_plain_text(&pieces), "gtgeltleneeqeeneqne2wildq10HIYes");
        assert_eq!(rt.set_variables.get("Chosen").map(String::as_str), Some("Yes"));
        assert!(!rt.set_variables.contains_key("Skipped") && !rt.set_variables.contains_key("skipped"));

        // Compact IF forms without spaces around '=' MUST stay lazy (untaken branch SET never runs)
        // and IF ... \* CHARFORMAT must style bare subfield results.
        let mut cf_instr = ResolvedRunStyle::default();
        cf_instr.font_size_pt = 22.0;
        let compact_tokens = vec![
            InlineToken::FldChar { kind: FldCharKind::Begin, style: ResolvedRunStyle::default(), node_id: NodeId(31), utf16_offset: 0, legacy_form: None },
            InlineToken::InstrText { text: "IF ".to_owned(), style: ResolvedRunStyle::default() },
            fld_simple("QUOTE \"1\"", 32),
            InlineToken::InstrText { text: "=1 ".to_owned(), style: ResolvedRunStyle::default() },
            fld_simple("SET LazyHit \"Hit\"", 33),
            InlineToken::InstrText { text: " ".to_owned(), style: ResolvedRunStyle::default() },
            fld_simple("SET LazyMiss \"Miss\"", 34),
            InlineToken::FldChar { kind: FldCharKind::Separate, style: ResolvedRunStyle::default(), node_id: NodeId(35), utf16_offset: 0, legacy_form: None },
            InlineToken::FldChar { kind: FldCharKind::End, style: ResolvedRunStyle::default(), node_id: NodeId(36), utf16_offset: 0, legacy_form: None },
            InlineToken::FldChar { kind: FldCharKind::Begin, style: cf_instr.clone(), node_id: NodeId(37), utf16_offset: 0, legacy_form: None },
            InlineToken::InstrText { text: "IF ".to_owned(), style: cf_instr.clone() },
            fld_simple("QUOTE \"1\"", 38),
            InlineToken::InstrText { text: "=\"1\" ".to_owned(), style: cf_instr.clone() },
            fld_simple("REF LazyHit", 39),
            InlineToken::InstrText { text: " ".to_owned(), style: cf_instr.clone() },
            fld_simple("SET LazyMiss2 \"Miss2\"", 40),
            InlineToken::InstrText { text: " \\* CHARFORMAT".to_owned(), style: cf_instr.clone() },
            InlineToken::FldChar { kind: FldCharKind::Separate, style: cf_instr.clone(), node_id: NodeId(41), utf16_offset: 0, legacy_form: None },
            InlineToken::FldChar { kind: FldCharKind::End, style: cf_instr, node_id: NodeId(42), utf16_offset: 0, legacy_form: None },
        ];
        let mut rt_compact = FieldEvalRuntime::default();
        let compact_pieces = eval_single_walked(compact_tokens, &meta, &settlement, &mut rt_compact, &opts, None, None);
        assert_eq!(pieces_plain_text(&compact_pieces), "Hit");
        assert!(rt_compact.set_variables.contains_key("LazyHit"));
        assert!(!rt_compact.set_variables.contains_key("LazyMiss"));
        assert!(!rt_compact.set_variables.contains_key("LazyMiss2"));
        assert!(matches!(
            compact_pieces.iter().find(|p| matches!(p, ResolvedInlinePiece::Text { text, .. } if text == "Hit")),
            Some(ResolvedInlinePiece::Text { style, .. }) if (style.font_size_pt - 22.0).abs() < 0.01
        ));

        // Nested complex fields bounded at MAX_FIELD_EXPANSION_DEPTH (16).
        let mut deep_tokens = Vec::new();
        for i in 0..=MAX_FIELD_EXPANSION_DEPTH + 1 {
            deep_tokens.push(InlineToken::FldChar {
                kind: FldCharKind::Begin,
                style: ResolvedRunStyle::default(),
                node_id: NodeId(100 + i as u64),
                utf16_offset: 0,
                legacy_form: None,
            });
            deep_tokens.push(InlineToken::InstrText {
                text: "QUOTE \"".to_owned(),
                style: ResolvedRunStyle::default(),
            });
        }
        deep_tokens.push(InlineToken::InstrText {
            text: "deep".to_owned(),
            style: ResolvedRunStyle::default(),
        });
        for i in 0..=MAX_FIELD_EXPANSION_DEPTH + 1 {
            deep_tokens.push(InlineToken::InstrText {
                text: "\"".to_owned(),
                style: ResolvedRunStyle::default(),
            });
            deep_tokens.push(InlineToken::FldChar {
                kind: FldCharKind::End,
                style: ResolvedRunStyle::default(),
                node_id: NodeId(500 + i as u64),
                utf16_offset: 0,
                legacy_form: None,
            });
        }
        let mut rt_deep = FieldEvalRuntime::default();
        let deep_pieces = eval_single_walked(deep_tokens, &meta, &settlement, &mut rt_deep, &opts, None, None);
        // Should not panic and outer levels bound gracefully.
        let _ = pieces_plain_text(&deep_pieces);
    }

    #[test]
    fn listnum_autonum_symbol_and_charformat_vs_mergeformat() {
        let meta = PackageMetadata::default();
        let settlement = FieldSettlementState::default();
        let opts = crate::line_break::LayoutOptions::default();
        let mut rt = FieldEvalRuntime::default();

        let tokens = vec![
            fld_simple("LISTNUM NumberDefault \\l 1", 1),
            fld_simple("LISTNUM NumberDefault \\l 2", 2),
            fld_simple("LISTNUM NumberDefault \\l 1 \\s 5", 3),
            fld_simple("LISTNUM LegalDefault \\l 2", 4),
            fld_simple("AUTONUM", 5),
            fld_simple("AUTONUMLGL", 6),
            fld_simple("AUTONUMOUT", 7),
            fld_simple("SYMBOL 97 \\f \"Symbol\" \\s 14", 8),
        ];
        let pieces = eval_single_walked(tokens, &meta, &settlement, &mut rt, &opts, None, Some(2));
        assert_eq!(pieces_plain_text(&pieces), "1)a)5)1.1.1.1.1.B.α");
        assert!(matches!(pieces.last(), Some(ResolvedInlinePiece::Text { style, .. }) if (style.font_size_pt - 14.0).abs() < 0.01));

        // CHARFORMAT vs MERGEFORMAT style preservation.
        let mut instr_style = ResolvedRunStyle::default();
        instr_style.font_size_pt = 18.0;
        let mut cached_style = ResolvedRunStyle::default();
        cached_style.font_size_pt = 9.0;

        let cf_tokens = vec![
            InlineToken::FldChar { kind: FldCharKind::Begin, style: instr_style.clone(), node_id: NodeId(10), utf16_offset: 0, legacy_form: None },
            InlineToken::InstrText { text: "QUOTE \"abc\" \\* CHARFORMAT".to_owned(), style: instr_style.clone() },
            InlineToken::FldChar { kind: FldCharKind::Separate, style: instr_style.clone(), node_id: NodeId(12), utf16_offset: 0, legacy_form: None },
            InlineToken::Text { text: "old".to_owned(), style: cached_style.clone(), node_id: NodeId(13), utf16_start: 0, utf16_len: 3, hyperlink: None, vanish: false, bidi_dir: None, revision_decoration: None },
            InlineToken::FldChar { kind: FldCharKind::End, style: instr_style.clone(), node_id: NodeId(14), utf16_offset: 0, legacy_form: None },
        ];
        let cf_pieces = eval_single_walked(cf_tokens, &meta, &settlement, &mut rt, &opts, None, None);
        assert!(matches!(cf_pieces.first(), Some(ResolvedInlinePiece::Text { style, .. }) if (style.font_size_pt - 18.0).abs() < 0.01));

        let mf_tokens = vec![
            InlineToken::FldChar { kind: FldCharKind::Begin, style: instr_style.clone(), node_id: NodeId(20), utf16_offset: 0, legacy_form: None },
            InlineToken::InstrText { text: "QUOTE \"abc\" \\* MERGEFORMAT".to_owned(), style: instr_style.clone() },
            InlineToken::FldChar { kind: FldCharKind::Separate, style: instr_style.clone(), node_id: NodeId(22), utf16_offset: 0, legacy_form: None },
            InlineToken::Text { text: "old".to_owned(), style: cached_style, node_id: NodeId(23), utf16_start: 0, utf16_len: 3, hyperlink: None, vanish: false, bidi_dir: None, revision_decoration: None },
            InlineToken::FldChar { kind: FldCharKind::End, style: instr_style, node_id: NodeId(24), utf16_offset: 0, legacy_form: None },
        ];
        let mf_pieces = eval_single_walked(mf_tokens, &meta, &settlement, &mut rt, &opts, None, None);
        assert!(matches!(mf_pieces.first(), Some(ResolvedInlinePiece::Text { style, .. }) if (style.font_size_pt - 9.0).abs() < 0.01));
    }

    #[test]
    fn full_layout_end_to_end_numwords_toa_eq_barcode_filesize_and_disallowed_fields() {
        use rocx_store::WML_NS;

        use super::DISALLOWED_FIELD_KEYWORDS;
        use crate::line_break::{LayoutOptions, layout_document_full};
        use crate::model::{BlockBox, InlineSpacerKind};

        let mut ta_pages = String::new();
        for p in 1..=5 {
            ta_pages.push_str(&format!(
                r#"<w:p><w:r><w:t>Case ref {p}</w:t></w:r><w:fldSimple w:instr='TA \l "Marbury v. Madison" \s "Marbury" \c 1 \b'/><w:r><w:br w:type="page"/></w:r></w:p>"#
            ));
        }
        let blocked_flds: String = DISALLOWED_FIELD_KEYWORDS
            .iter()
            .map(|kw| format!(r#"<w:fldSimple w:instr="{kw} bad_payload"/>"#))
            .collect();

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t xml:space="preserve">Words: </w:t></w:r><w:fldSimple w:instr="NUMWORDS"/><w:r><w:t xml:space="preserve"> Chars: </w:t></w:r><w:fldSimple w:instr="NUMCHARS"/></w:p>
    <w:p><w:r><w:t xml:space="preserve">Bytes: </w:t></w:r><w:fldSimple w:instr="FILESIZE"/></w:p>
    <w:p><w:fldSimple w:instr="TOA \c 1 \h \p"/></w:p>
    <w:p><w:fldSimple w:instr="EQ \f(1,2)"/></w:p>
    <w:p><w:fldSimple w:instr='DISPLAYBARCODE "https://rocx.example" QR \h 1440'/></w:p>
    <w:p><w:fldSimple w:instr='BARCODE "123456" CODE128 \t'/></w:p>
    <w:p>{blocked_flds}<w:r><w:t>SafeTail</w:t></w:r></w:p>
    {ta_pages}
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
  </w:body>
</w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let expected_bytes = pkg.to_bytes().expect("pkg bytes").len();
        let measurer = crate::tests::bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("full layout");

        let mut all_synth_text = String::new();
        let mut math_boxes = 0usize;
        let mut barcode_drawings = 0usize;
        for page in layout.pages.iter() {
            for col in page.columns.iter() {
                for blk in col.blocks.iter() {
                    if let BlockBox::Paragraph(p) = blk {
                        for line in p.lines.iter() {
                            for r in line.runs.iter() {
                                if let Some(s) = r.synthetic_text() {
                                    all_synth_text.push_str(s);
                                    all_synth_text.push(' ');
                                }
                            }
                            for sp in line.spacers.iter() {
                                match &sp.kind {
                                    InlineSpacerKind::Equation(Some(_)) => math_boxes += 1,
                                    InlineSpacerKind::InlineDrawing(Some(db))
                                        if !db.diagram_shapes.is_empty() =>
                                    {
                                        barcode_drawings += 1;
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
        }

        // Body text words: "Words:", "Chars:", "Bytes:", "<filesize>", "SafeTail", and 5x ("Case", "ref", "{p}") => 5 + 15 = 20 words.
        assert!(all_synth_text.contains("20"), "unexpected NUMWORDS in: {all_synth_text}");
        assert!(all_synth_text.contains("70"), "unexpected NUMCHARS in: {all_synth_text}");
        assert!(
            all_synth_text.contains(&expected_bytes.to_string()),
            "missing FILESIZE {expected_bytes} in: {all_synth_text}"
        );
        assert!(all_synth_text.contains("Cases"), "missing TOA category heading in: {all_synth_text}");
        assert!(all_synth_text.contains("Marbury v. Madison"), "missing TOA entry in: {all_synth_text}");
        assert!(all_synth_text.contains("passim"), "missing TOA passim in: {all_synth_text}");
        assert!(!all_synth_text.contains("bad_payload"), "disallowed fields leaked into layout");
        assert!(math_boxes >= 1, "expected EQ lowered to OMML MathBox");
        assert_eq!(barcode_drawings, 2, "expected DISPLAYBARCODE and BARCODE rendered as DrawingBox.diagram_shapes");
    }

    #[test]
    fn toa_formatting_switches_and_separator_layout() {
        use rocx_store::WML_NS;

        use crate::line_break::{LayoutOptions, layout_document_full};
        use crate::model::BlockBox;

        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc_toa_fmt = format!(
            r#"<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:fldSimple w:instr='TOA \c 1 \e ": "'/></w:p>
    <w:p><w:fldSimple w:instr='TOA \c 1 \f \e "; "'/></w:p>
    <w:p><w:r><w:t>Case</w:t></w:r><w:fldSimple w:instr='TA \l "Alpha v. Beta" \c 1 \b \i'/></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
  </w:body>
</w:document>"#
        );
        let pkg_toa = crate::tests::build_test_pkg(&doc_toa_fmt, &styles, &settings, None, None);
        let measurer = crate::tests::bundled_measurer();
        let layout_toa = layout_document_full(&pkg_toa, &measurer, None, &LayoutOptions::default())
            .expect("toa fmt layout");
        let page_one_runs: Vec<_> = layout_toa
            .pages
            .iter()
            .flat_map(|p| p.columns.iter())
            .flat_map(|c| c.blocks.iter())
            .filter_map(|b| match b {
                BlockBox::Paragraph(p) => Some(p.lines.iter()),
                _ => None,
            })
            .flatten()
            .flat_map(|l| l.runs.iter())
            .filter(|r| r.synthetic_text() == Some("1"))
            .map(|r| (r.font_key, r.synthesis))
            .collect();
        let toa_synth: String = layout_toa
            .pages
            .iter()
            .flat_map(|p| p.columns.iter())
            .flat_map(|c| c.blocks.iter())
            .filter_map(|b| match b {
                BlockBox::Paragraph(p) => Some(p.lines.iter()),
                _ => None,
            })
            .flatten()
            .flat_map(|l| l.runs.iter())
            .filter_map(|r| r.synthetic_text())
            .collect();
        assert!(toa_synth.contains("Alpha v. Beta: 1"), "expected \\e ': ' separator in {toa_synth}");
        assert!(toa_synth.contains("Alpha v. Beta; 1"), "expected \\e '; ' separator in {toa_synth}");
        assert_eq!(page_one_runs.len(), 2, "expected 2 TOA page-number runs");
        assert_ne!(
            page_one_runs[0], page_one_runs[1],
            "TOA without \\f must carry distinct bold/italic styling vs TOA with \\f"
        );
    }

    #[test]
    fn mail_merge_fields_evaluate_affixes_next_table_skipif_and_incremental_switch() {
        use std::collections::BTreeMap;
        use super::MailMergePreviewData;
        use crate::incremental::{IncrementalLayoutCache, layout_document_incremental};
        use crate::line_break::{LayoutOptions, layout_document_full};
        use rocx_store::{MailMergeFieldMapData, ModelChange};

        let mut r1 = BTreeMap::new();
        r1.insert("first_name".to_owned(), "Ada".to_owned());
        r1.insert("last_name".to_owned(), "Lovelace".to_owned());
        r1.insert("Address 1".to_owned(), "10 Downing St".to_owned());
        r1.insert("City".to_owned(), "London".to_owned());
        r1.insert("amount".to_owned(), "1250".to_owned());
        r1.insert("note".to_owned(), String::new());
        r1.insert("status".to_owned(), "Active".to_owned());

        let mut r2 = BTreeMap::new();
        r2.insert("first_name".to_owned(), "Grace".to_owned());
        r2.insert("last_name".to_owned(), "Hopper".to_owned());
        r2.insert("amount".to_owned(), "2500".to_owned());
        r2.insert("note".to_owned(), "VIP".to_owned());
        r2.insert("status".to_owned(), "Inactive".to_owned());

        let field_map = vec![
            MailMergeFieldMapData {
                canonical_name: Some("First Name".to_owned()),
                mapped_name: Some("first_name".to_owned()),
                ..Default::default()
            },
            MailMergeFieldMapData {
                canonical_name: Some("Last Name".to_owned()),
                mapped_name: Some("last_name".to_owned()),
                ..Default::default()
            },
        ];

        let body = r#"
          <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> SKIPIF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> MERGEFIELD status </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve"> = &quot;Inactive&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
          <w:p><w:fldSimple w:instr="GREETINGLINE \e &quot;Dear Guest,&quot;"/></w:p>
          <w:p><w:fldSimple w:instr="ADDRESSBLOCK"/></w:p>
          <w:p><w:fldSimple w:instr="MERGEFIELD note \b &quot;[&quot; \f &quot;]&quot;"/><w:fldSimple w:instr="MERGEFIELD amount \# &quot;$#,##0&quot; \b &quot;Total: &quot;"/><w:r><w:t xml:space="preserve"> #</w:t></w:r><w:fldSimple w:instr="MERGEREC"/><w:r><w:t>/</w:t></w:r><w:fldSimple w:instr="MERGESEQ"/></w:p>
          <w:tbl><w:tr>
            <w:tc><w:p><w:fldSimple w:instr="MERGEFIELD &quot;First Name&quot; \m"/></w:p></w:tc>
            <w:tc><w:p><w:fldSimple w:instr="NEXT"/><w:fldSimple w:instr="MERGEFIELD first_name"/></w:p></w:tc>
          </w:tr></w:tbl>
        "#;
        let doc = format!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr/></w:body></w:document>"#
        );
        let styles = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#;
        let settings = r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#;
        let pkg = crate::tests::build_test_pkg(&doc, styles, settings, None, None);
        let measurer = crate::tests::bundled_measurer();

        let p1 = MailMergePreviewData {
            record_number: 1,
            merge_seq: 1,
            records: vec![r1.clone(), r2.clone()],
            field_map: field_map.clone(),
        };
        let opts1 = LayoutOptions {
            mail_merge_preview: Some(&p1),
            ..LayoutOptions::default()
        };
        let mut cache = IncrementalLayoutCache::default();
        let l1 = layout_document_incremental(&pkg, &measurer, None, &opts1, &mut cache, None)
            .expect("layout record 1");
        assert!(!l1.mail_merge_skipped);
        let text1 = collect_all_layout_text(&l1);
        assert!(text1.contains("Dear Ada Lovelace,"), "got: {text1}");
        assert!(text1.contains("10 Downing St"), "ADDRESSBLOCK got: {text1}");
        assert!(!text1.contains("["), "empty note must suppress \\b/[");
        assert!(text1.contains("Total: $1,25011"), "got: {text1}");
        assert!(text1.contains("Ada") && text1.contains("Grace"), "NEXT table got: {text1}");
        let addr_para = l1.pages[0].columns[0]
            .blocks
            .iter()
            .filter_map(|b| match b {
                crate::model::BlockBox::Paragraph(p) => Some(p),
                _ => None,
            })
            .nth(2)
            .expect("address block paragraph");
        assert_eq!(addr_para.lines.len(), 3, "ADDRESSBLOCK should span 3 lines");

        // Switch preview record to r2 (Inactive -> SKIPIF triggers)
        let p2 = MailMergePreviewData {
            record_number: 2,
            merge_seq: 2,
            records: vec![r2],
            field_map,
        };
        let opts2 = LayoutOptions {
            mail_merge_preview: Some(&p2),
            ..LayoutOptions::default()
        };
        let noop_change = ModelChange {
            from_revision: rocx_contracts::RevisionId(1),
            to_revision: rocx_contracts::RevisionId(1),
            origin: rocx_store::TransactionOrigin::Local,
            impact: rocx_store::ImpactClass::Global,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
            story: None,
            selection: None,
        };
        let l2 = layout_document_incremental(
            &pkg,
            &measurer,
            None,
            &opts2,
            &mut cache,
            Some(&noop_change),
        )
        .expect("layout record 2");
        assert!(l2.mail_merge_skipped);
        let text2 = collect_all_layout_text(&l2);
        assert!(text2.contains("Dear Grace Hopper,"), "got: {text2}");
        assert!(text2.contains("[VIP]Total: $2,50022"), "got: {text2}");

        // Baseline LayoutOptions::default() preserves cached text without error
        let base = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("baseline default layout");
        assert!(!base.mail_merge_skipped);
    }

    fn collect_all_layout_text(layout: &crate::model::DocumentLayout) -> String {
        use crate::model::BlockBox;
        let mut out = String::new();
        for page in layout.pages.iter() {
            for col in page.columns.iter() {
                for blk in col.blocks.iter() {
                    match blk {
                        BlockBox::Paragraph(p) => {
                            for line in p.lines.iter() {
                                for r in line.runs.iter() {
                                    if let Some(t) = r.synthetic_text() {
                                        out.push_str(t);
                                    }
                                }
                            }
                            out.push('\n');
                        }
                        BlockBox::Table(tbl) => {
                            for row in tbl.rows.iter() {
                                for cell in row.cells.iter() {
                                    for cb in cell.blocks.iter() {
                                        if let BlockBox::Paragraph(p) = cb {
                                            for line in p.lines.iter() {
                                                for r in line.runs.iter() {
                                                    if let Some(t) = r.synthetic_text() {
                                                        out.push_str(t);
                                                    }
                                                }
                                            }
                                            out.push('|');
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }
}
