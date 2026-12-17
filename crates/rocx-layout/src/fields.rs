//! Bounded OOXML field instruction parser, package metadata extractor,
//! TOC/TC/XE collector, and two-pass dynamic field evaluator.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    AuthorIdentity, BarcodeSymbology, CitationStyle, NodeId, PartId, QrErrorCorrection,
    ResourceLimits, RevisionDecoration, sanitize_hyperlink_url,
};
use rocx_store::field_switches::{is_valid_compare_op, split_embedded_compare_op};
use rocx_store::{
    AddressBlockArgs, BarcodeSpec, BibliographyStore, DEFAULT_BARCODE_HEIGHT_EMU,
    DEFAULT_BARCODE_WIDTH_EMU, DEFAULT_LINEAR_BARCODE_HEIGHT_EMU, DEFAULT_LINEAR_BARCODE_WIDTH_EMU,
    GreetingLineArgs, MailMergeFieldMapData, MergeFieldArgs, OoxmlElement, OoxmlNode, OoxmlPackage,
    REL_TYPE_ATTACHED_TEMPLATE, REL_TYPE_SETTINGS, RawXmlElement, RawXmlNode, TableFormulaGrid,
    XmlNamespace, assemble_address_block, assemble_greeting_line, evaluate_table_cell_formula,
    format_inline_citation, format_merge_field_with_affixes, parse_address_block_args,
    parse_ec_level_str, parse_greeting_line_args, parse_mergefield_args, read_doc_variables,
    read_xml_bounded, resolve_merge_field_in_record, settings_part_id,
};

use crate::cascade::ResolvedRunStyle;
pub(crate) use crate::field_eq::eq_nodes_to_omml_element;
pub use crate::field_eq::{EqNode, eq_nodes_to_plain_text, parse_eq_field};
pub use crate::field_switches::{
    FieldCaseTransform, FieldPreserveFormat, GeneralFieldSwitches, apply_case_transform,
    format_datetime, format_numeric_picture, format_numeric_str_picture, parse_iso8601_datetime,
};
use crate::field_switches::{apply_general_switches_to_text, parse_general_switches};
use crate::field_toa::parse_toa_switches;
pub use crate::field_toa::{
    CollectedTaEntry, CollectedTaField, CompiledToaEntry, CompiledToaGroup, ToaRegion, ToaSpec,
    build_toa_entries, toa_category_heading,
};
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
pub use rocx_store::field_switches::FieldDateTime;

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

mod display_barcode_field;
pub use self::display_barcode_field::parse_toa_spec;
use self::display_barcode_field::{
    extract_app_properties, extract_app_properties_ooxml, extract_attached_template_target,
    extract_core_properties, extract_core_properties_ooxml, extract_custom_properties,
    extract_custom_properties_ooxml, extract_switch_arg, find_modeled_doc_prop_part,
    find_raw_doc_prop_bytes, first_positional_arg, has_switch_flag, parse_citation_field,
    parse_compare_field, parse_display_barcode_field, parse_if_field, parse_listnum_field,
    parse_mail_merge_cond_field, parse_num_format_switches, parse_quote_field, parse_seq_field,
    parse_set_field, parse_symbol_field, parse_ta_field, strip_trailing_eq_preserve_switches,
    takes_switch_value, tokenize_field_args, tokenize_field_args_raw,
};

mod complex_field;
pub(crate) use self::complex_field::{
    collect_ref_targets_from_tokens, compute_blocked_ref_bookmarks, split_xe_levels,
};
pub use self::complex_field::{
    detect_toa_regions, detect_toc_regions, parse_index_spec, parse_toc_spec,
    resolve_paragraph_tokens, resolve_paragraph_tokens_with_citation_positions,
};
use self::complex_field::{
    parse_hyperlink_field, parse_index_switches, parse_level_range, parse_tc_field,
    parse_toc_style_map, parse_toc_switches, parse_xe_field, record_ref_target_from_instr,
    resolve_complex_field,
};

mod resolved_pieces_cached;
use self::resolved_pieces_cached::{
    detect_lazy_cond_segments, evaluate_instr_segments, first_token_revision_decoration,
    push_resolved_pieces_to_cached_tokens, resolve_lazy_if_complex, resolve_lazy_mail_merge_cond,
    truncate_utf8_bytes_local,
};

mod field;
use self::field::{
    derive_initials_from_name, effective_field_style, eval_compare_condition,
    evaluate_citation_field, evaluate_filesize_field, evaluate_mail_merge_field,
    evaluate_noteref_field, evaluate_pageref_field, evaluate_ref_field, extract_seq_raw_label,
    resolve_simple_field, resolve_styleref,
};
pub(crate) use self::field::{format_page_number_with_chapter, resolve_chapter_prefix};

mod non_field_token;
pub(crate) use self::non_field_token::format_number_or_picture;
use self::non_field_token::{
    append_resolved_text, emit_cached_tokens, emit_zero_width_hidden, evaluate_autonumlgl_field,
    evaluate_autonumout_field, evaluate_listnum_field, evaluate_useraddress_field,
    evaluate_userinitials_field, evaluate_username_field, lookup_override, push_field_result_text,
    push_field_result_text_with_style, push_multiline_field_result, push_non_field_token,
    skip_balanced_field, tokens_plain_text,
};

mod piece_token_range;
pub use self::piece_token_range::{build_alphabetical_index_entries, format_index_paragraphs};
use self::piece_token_range::{
    first_resolved_token_style, first_token_hyperlink, push_piece_as_token_range,
    update_range_from_token,
};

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

mod index_specs;
pub(crate) use self::index_specs::CollectedXeField;
pub use self::index_specs::{
    CompiledIndexEntry, CompiledIndexGroup, CompiledIndexPageRef, IndexSpec, TocRegion, TocSpec,
};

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

mod instruction_parser;
pub use self::instruction_parser::parse_field_instruction;
use self::instruction_parser::{FieldToken, RefDfsState, apply_toc_switch};

struct RefDfsFrame<'a> {
    node: &'a str,
    neighbors: Vec<&'a str>,
    next_idx: usize,
    any_child_blocked: bool,
    max_child_depth: usize,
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

struct RefEvalState {
    owned_bookmarks: BTreeSet<String>,
    visited_refs: BTreeSet<String>,
    ref_output_bytes: usize,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum LazyCondKind {
    If,
    NextIf,
    SkipIf,
}

struct LazyMailMergeInstr<'a> {
    kind: LazyCondKind,
    segments: &'a [InstrSegment],
}

enum IfPart<'a> {
    Lit(String),
    Seg(&'a InstrSegment),
}

struct IfToken<'a> {
    parts: Vec<IfPart<'a>>,
    was_quoted: bool,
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

mod dynamic_values;
use self::dynamic_values::evaluate_dynamic_field;

#[derive(Default)]
struct RawIndexNode {
    label: String,
    numeric_pages: BTreeMap<u32, (bool, bool)>,
    non_numeric_pages: BTreeMap<(usize, String), (bool, bool)>,
    range_refs: BTreeMap<(usize, String, String), (bool, bool)>,
    cross_refs: BTreeSet<String>,
    children: BTreeMap<(String, String), RawIndexNode>,
}

#[cfg(test)]
mod tests;
