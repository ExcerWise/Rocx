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
                target
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(target)
                    .to_owned()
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
        } => evaluate_filesize_field(*kilobytes, *megabytes, *format, picture.as_deref(), ctx),
        FieldKind::UserName { override_name } => {
            evaluate_username_field(override_name.as_deref(), input.cached_tokens, ctx)
        }
        FieldKind::UserInitials { override_initials } => {
            evaluate_userinitials_field(override_initials.as_deref(), input.cached_tokens, ctx)
        }
        FieldKind::UserAddress { override_address } => {
            evaluate_useraddress_field(override_address.as_deref(), input.cached_tokens, ctx)
        }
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
                let bounded =
                    truncate_utf8_bytes_local(value, crate::limits::MAX_BOOKMARK_TEXT_BYTES);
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
