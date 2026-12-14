//! Bounded OOXML field instruction parser, package metadata extractor,
//! TOC/TC/XE collector, and two-pass dynamic field evaluator.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    CitationStyle, NodeId, PartId, ResourceLimits, RevisionDecoration, sanitize_hyperlink_url,
};
use rocx_store::{
    BibliographyStore, OoxmlElement, OoxmlNode, OoxmlPackage, RawXmlElement, RawXmlNode,
    XmlNamespace, format_inline_citation, read_xml_bounded,
};

use crate::cascade::ResolvedRunStyle;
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

/// Document metadata extracted safely from `docProps/core.xml`, `custom.xml`, and `app.xml`.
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
    pub custom_properties: BTreeMap<String, String>,
}

impl PackageMetadata {
    /// Extracts core, custom, and app properties from `pkg` using modeled parts or bounded raw XML parsing.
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
            "__proto__" | "constructor" | "prototype" => None,
            other => self.custom_properties.get(other).map(String::as_str),
        }
    }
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
#[derive(Debug, Clone, PartialEq, Eq)]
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
    Time {
        picture: Option<String>,
    },
    DocProperty {
        name: String,
    },
    FileName {
        include_path: bool,
    },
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
    Inert,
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
        "DATE" | "CREATEDATE" | "SAVEDATE" => FieldKind::Date {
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
        "FILENAME" => FieldKind::FileName {
            include_path: has_switch_flag(args, "\\p"),
        },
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
        "FORMCHECKBOX" => FieldKind::FormCheckBox,
        "FORMDROPDOWN" => FieldKind::FormDropDown,
        "FORMTEXT" => FieldKind::FormText,
        "HYPERLINK" => parse_hyperlink_field(args),
        "CITATION" => parse_citation_field(args),
        "BIBLIOGRAPHY" => FieldKind::Bibliography,
        _ => FieldKind::Inert,
    }
}

struct FieldToken {
    value: String,
    raw_quoted: String,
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
    closed.then_some(FieldToken { value, raw_quoted })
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
    let mut fmt = None;
    let mut picture = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "\\*" => {
                if let Some(arg) = args.get(i + 1)
                    && let Some(parsed) = parse_star_number_format(arg)
                {
                    fmt = Some(parsed);
                }
                i += 2;
            }
            "\\#" => {
                if let Some(arg) = args.get(i + 1) {
                    picture = Some(arg.clone());
                }
                i += 2;
            }
            _ => i += 1,
        }
    }
    (fmt, picture)
}

fn parse_star_number_format(arg: &str) -> Option<NumberFormat> {
    let first_upper = arg.chars().next().is_some_and(char::is_uppercase);
    match arg.to_ascii_uppercase().as_str() {
        "ARABIC" => Some(NumberFormat::Decimal),
        "ARABICDASH" => Some(NumberFormat::NumberInDash),
        "ROMAN" => Some(if first_upper {
            NumberFormat::UpperRoman
        } else {
            NumberFormat::LowerRoman
        }),
        "ALPHABETIC" => Some(if first_upper {
            NumberFormat::UpperLetter
        } else {
            NumberFormat::LowerLetter
        }),
        "ORDINAL" => Some(NumberFormat::Ordinal),
        "CARDTEXT" => Some(NumberFormat::CardinalText),
        "ORDTEXT" => Some(NumberFormat::OrdinalText),
        "HEX" => Some(NumberFormat::Hex),
        _ => None,
    }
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

/// Detects single-paragraph and cross-paragraph `TOC` field regions across story paragraphs.
#[must_use]
pub fn detect_toc_regions(para_tokens: &[&[InlineToken]]) -> Vec<TocRegion> {
    let mut regions = Vec::new();
    let mut stack: Vec<(usize, String, bool)> = Vec::new();
    let mut over_depth = 0usize;

    for (p_idx, tokens) in para_tokens.iter().enumerate() {
        for tok in *tokens {
            match tok {
                InlineToken::FldSimple { instr, .. } => {
                    if over_depth == 0
                        && stack.len() < MAX_FIELD_EXPANSION_DEPTH
                        && let FieldKind::Toc(spec) = parse_field_instruction(instr)
                    {
                        regions.push(TocRegion {
                            start_para_idx: p_idx,
                            end_para_idx: p_idx,
                            spec,
                        });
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
                            && let FieldKind::Toc(spec) = parse_field_instruction(&instr)
                        {
                            regions.push(TocRegion {
                                start_para_idx: start_idx,
                                end_para_idx: p_idx,
                                spec,
                            });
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

fn resolve_complex_field(
    tokens: &[InlineToken],
    idx: &mut usize,
    init: ComplexFieldInit<'_>,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    let depth = init.depth;
    let mut instr_buf = String::new();
    let mut result_tokens = Vec::new();
    let mut in_result = false;
    let mut start_utf16 = None;
    let mut end_utf16 = None;

    while *idx < tokens.len() {
        match &tokens[*idx] {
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
                if depth + 1 >= MAX_FIELD_EXPANSION_DEPTH {
                    skip_balanced_field(tokens, idx);
                    continue;
                }
                let mut nested_out = Vec::new();
                resolve_complex_field(
                    tokens,
                    idx,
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
                if !in_result {
                    append_resolved_text(&nested_out, &mut instr_buf);
                } else {
                    push_resolved_pieces_to_cached_tokens(
                        &nested_out,
                        &mut start_utf16,
                        &mut end_utf16,
                        &mut result_tokens,
                    );
                }
            }
            InlineToken::InstrText { text, .. } if !in_result => {
                if instr_buf.len() < MAX_FIELD_INSTR_LEN {
                    instr_buf.push_str(text);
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
                let mut nested_out = Vec::new();
                resolve_simple_field(
                    SimpleFieldInput {
                        node_id: *node_id,
                        instr,
                        cached_tokens,
                        utf16_start: *utf16_start,
                        cached_utf16_len: *cached_utf16_len,
                        style,
                        hyperlink: hyperlink.as_ref(),
                        legacy_form: None,
                        revision_decoration: *revision_decoration,
                    },
                    depth + 1,
                    ctx,
                    ref_state,
                    &mut nested_out,
                );
                if !in_result {
                    append_resolved_text(&nested_out, &mut instr_buf);
                } else {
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
    resolve_simple_field(
        SimpleFieldInput {
            node_id: init.begin_node_id,
            instr: &instr_buf,
            cached_tokens: &result_tokens,
            utf16_start,
            cached_utf16_len,
            style: &result_style,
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
    hyperlink: Option<&'a Arc<str>>,
    legacy_form: Option<&'a LegacyFormField>,
    revision_decoration: Option<RevisionDecoration>,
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
        FieldKind::Toc(_) | FieldKind::Index(_) | FieldKind::Bibliography => {
            // Standalone TOC/INDEX/BIBLIOGRAPHY regions keep cached non-chrome runs during inline resolution.
            emit_cached_tokens(input.cached_tokens, out);
        }
        FieldKind::Inert => {
            emit_cached_tokens(input.cached_tokens, out);
        }
        other => {
            if let Some(evaluated) = evaluate_dynamic_field(&other, &input, ctx, ref_state) {
                if !evaluated.is_empty() {
                    let kind = if matches!(other, FieldKind::FormCheckBox | FieldKind::FormDropDown)
                    {
                        PositionedRunKind::SdtControl
                    } else {
                        PositionedRunKind::FieldResult
                    };
                    let hyperlink = resolved_field_hyperlink(&other, input.hyperlink);
                    out.push(ResolvedInlinePiece::Text {
                        node_id: input.node_id,
                        text: evaluated,
                        utf16_start: input.utf16_start,
                        utf16_len: input.cached_utf16_len,
                        style: input.style.clone(),
                        hyperlink,
                        kind,
                        no_proof: true,
                        revision_decoration: input.revision_decoration,
                    });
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
        FieldKind::Time { picture } => ctx
            .reference_datetime
            .map(|dt| format_datetime(dt, picture.as_deref().unwrap_or("HH:mm"))),
        FieldKind::DocProperty { name } => ctx.metadata.get_property(name).map(str::to_owned),
        FieldKind::FileName { include_path } => ctx.document_filename.map(|name| {
            if *include_path {
                name.to_owned()
            } else {
                name.rsplit(['/', '\\']).next().unwrap_or(name).to_owned()
            }
        }),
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
        FieldKind::Formula { .. } => ctx
            .table_formula_results
            .and_then(|results| results.get(&input.node_id))
            .cloned(),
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
    format.format_value(value)
}

/// Formats a numeric value using an OOXML `\#` numeric picture string (e.g. `#,##0.00`).
#[must_use]
pub fn format_numeric_picture(value: f64, picture: &str) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let clean = picture.trim().trim_matches('"');
    if clean.is_empty() {
        return None;
    }
    let decimals = clean.split_once('.').map_or(0usize, |(_, frac)| {
        frac.chars().filter(|c| *c == '0' || *c == '#').count()
    });
    let use_commas = clean.contains(',');
    let rounded = format!("{value:.decimals$}");
    if !use_commas {
        return Some(rounded);
    }
    let (int_part, frac_part) = rounded.split_once('.').unwrap_or((&rounded, ""));
    let grouped = insert_thousands_commas(int_part);
    if frac_part.is_empty() {
        Some(grouped)
    } else {
        Some(format!("{grouped}.{frac_part}"))
    }
}

/// Parses a numeric string with `fast_float2` and formats via [`format_numeric_picture`].
#[must_use]
pub fn format_numeric_str_picture(raw: &str, picture: &str) -> Option<String> {
    let val = fast_float2::parse::<f64, _>(raw.trim()).ok()?;
    format_numeric_picture(val, picture)
}

fn insert_thousands_commas(digits: &str) -> String {
    let (sign, rest) = digits.strip_prefix('-').map_or(("", digits), |r| ("-", r));
    let mut rev = String::with_capacity(rest.len() + rest.len() / 3);
    for (idx, ch) in rest.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            rev.push(',');
        }
        rev.push(ch);
    }
    let mut out = String::from(sign);
    out.extend(rev.chars().rev());
    out
}

fn format_datetime(dt: FieldDateTime, picture: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = picture.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '\'' {
            i += 1;
            while i < chars.len() && chars[i] != '\'' {
                out.push(chars[i]);
                i += 1;
            }
            i += 1;
            continue;
        }
        let ch = chars[i];
        let mut run_len = 1usize;
        while i + run_len < chars.len() && chars[i + run_len] == ch {
            run_len += 1;
        }
        match (ch, run_len) {
            ('y', 4..) => out.push_str(&format!("{:04}", dt.year)),
            ('y', 1..=3) => out.push_str(&format!("{:02}", dt.year.rem_euclid(100))),
            ('M', 4..) => out.push_str(month_full_name(dt.month)),
            ('M', 3) => out.push_str(month_short_name(dt.month)),
            ('M', 2) => out.push_str(&format!("{:02}", dt.month)),
            ('M', 1) => out.push_str(&dt.month.to_string()),
            ('d', 2) => out.push_str(&format!("{:02}", dt.day)),
            ('d', 1) => out.push_str(&dt.day.to_string()),
            ('H', 2..) => out.push_str(&format!("{:02}", dt.hour)),
            ('H', 1) => out.push_str(&dt.hour.to_string()),
            ('h', 2..) => out.push_str(&format!("{:02}", hour_12(dt.hour))),
            ('h', 1) => out.push_str(&hour_12(dt.hour).to_string()),
            ('m', 2..) => out.push_str(&format!("{:02}", dt.minute)),
            ('m', 1) => out.push_str(&dt.minute.to_string()),
            ('s', 2..) => out.push_str(&format!("{:02}", dt.second)),
            ('s', 1) => out.push_str(&dt.second.to_string()),
            ('a' | 'A', _) if slice_matches_ci(&chars[i..], "am/pm") => {
                let am = dt.hour < 12;
                let upper = ch == 'A';
                out.push_str(match (am, upper) {
                    (true, true) => "AM",
                    (true, false) => "am",
                    (false, true) => "PM",
                    (false, false) => "pm",
                });
                i += 5;
                continue;
            }
            _ => {
                for _ in 0..run_len {
                    out.push(ch);
                }
            }
        }
        i += run_len;
    }
    out
}

fn slice_matches_ci(chars: &[char], target: &str) -> bool {
    if chars.len() < target.len() {
        return false;
    }
    chars
        .iter()
        .zip(target.chars())
        .all(|(a, b)| a.eq_ignore_ascii_case(&b))
}

const fn hour_12(hour24: u8) -> u8 {
    let h = hour24 % 12;
    if h == 0 { 12 } else { h }
}

const fn month_short_name(month: u8) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "",
    }
}

const fn month_full_name(month: u8) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    }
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

fn push_field_result_text(
    input: &SimpleFieldInput<'_>,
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
        style: input.style.clone(),
        hyperlink: input.hyperlink.cloned(),
        kind: PositionedRunKind::FieldResult,
        no_proof: true,
        revision_decoration: input.revision_decoration,
    });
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
        FieldEvalCtx, FieldKind, FieldSettlementState, PackageMetadata, ParagraphPageInfo,
        ResolvedInlinePiece, collect_ref_targets_from_tokens, compute_blocked_ref_bookmarks,
        detect_toc_regions, parse_field_instruction, resolve_paragraph_tokens,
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
        use super::{
            FieldDateTime, format_datetime, hour_12, month_full_name, month_short_name,
            slice_matches_ci,
        };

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
}
