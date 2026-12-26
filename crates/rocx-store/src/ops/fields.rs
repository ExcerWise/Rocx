//! Field, Table of Contents (TOC), OMML equation, and legacy form field operations.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use rocx_contracts::{CitationStyle, NodeId, PartId, ResourceLimits, sanitize_hyperlink_url};
use serde::{Deserialize, Serialize};

use crate::bibliography::{format_inline_citation, read_bibliography_from_package};
use crate::errors::{StoreRejection, WarningCollector};
use crate::latex_omml::latex_to_omml;
use crate::namespaces::{OMML_NS, WML_NS, XmlNamespace};
use crate::opc::{REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER};
use crate::opc_names::resolve_internal_target;
use crate::ops::links::allocate_bookmark_id;
use crate::ops::table::{
    TableMatrix, enclosing_table_id, is_valid_block_container, require_table_editable,
};
use crate::ops::text::{
    InlineInsertOptions, check_block_subtree_removable, insert_inline_nodes_at_offset, is_run_like,
    require_paragraph_editable, sdt_content_index, validate_inline_plain_text,
};
use crate::ops::{
    AppliedOpSummary, ImpactClass, TreeDocOp, WmlBuilder, ancestor_sdt_lock,
    clone_subtree_fresh_ids, collect_subtree_ids, commit_part_to_package,
    ensure_ns_bindings_if_absent, find_element_indexed, find_ppr, find_rpr, has_revision_ancestor,
    is_ppr, is_rpr, replace_element_in_part, subtree_has_locked_sdt, subtree_has_revision_markup,
    validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{settings_part_id, upsert_settings_element};
use crate::revision_view::project_final_paragraph_text;
use crate::store::is_paragraph_forms_protected;
use crate::table_formula::{
    TableFormulaGrid, evaluate_table_cell_formula, extract_table_formula_grid,
    find_table_and_cell_coords, is_allowed_formula_instruction, strip_formula_picture,
};
use crate::tree::{
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPart, OoxmlText, PartIndex,
    build_ooxml_part,
};
use crate::xml::read_xml_bounded;
use crate::xml_util::{is_valid_xml_text, parse_i32_bytes};

const DISALLOWED_FIELD_KEYWORDS: [&str; 14] = [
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

const ALLOWED_SAFE_FIELD_KEYWORDS: [&str; 61] = [
    "PAGE",
    "NUMPAGES",
    "SECTIONPAGES",
    "SECTION",
    "PAGEREF",
    "REF",
    "NOTEREF",
    "STYLEREF",
    "SEQ",
    "AUTONUM",
    "AUTONUMLGL",
    "AUTONUMOUT",
    "LISTNUM",
    "TOC",
    "TC",
    "XE",
    "INDEX",
    "TA",
    "TOA",
    "CITATION",
    "BIBLIOGRAPHY",
    "DATE",
    "TIME",
    "CREATEDATE",
    "SAVEDATE",
    "PRINTDATE",
    "EDITTIME",
    "REVNUM",
    "FILESIZE",
    "TEMPLATE",
    "NUMWORDS",
    "NUMCHARS",
    "FILENAME",
    "AUTHOR",
    "TITLE",
    "SUBJECT",
    "KEYWORDS",
    "LASTSAVEDBY",
    "COMMENTS",
    "DOCPROPERTY",
    "DOCVARIABLE",
    "USERNAME",
    "USERINITIALS",
    "USERADDRESS",
    "IF",
    "COMPARE",
    "SET",
    "QUOTE",
    "SYMBOL",
    "EQ",
    "DISPLAYBARCODE",
    "BARCODE",
    "HYPERLINK",
    "MERGEFIELD",
    "NEXT",
    "NEXTIF",
    "SKIPIF",
    "MERGEREC",
    "MERGESEQ",
    "ADDRESSBLOCK",
    "GREETINGLINE",
];

const DEFAULT_TOC_INSTR: &str = r#"TOC \o "1-3" \h \z \u"#;

/// Dynamic page-numbering field code kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PageFieldKind {
    /// Current page number (`PAGE`).
    Page,
    /// Total page count (`NUMPAGES`).
    NumPages,
    /// Total pages in the current section (`SECTIONPAGES`).
    SectionPages,
}

impl PageFieldKind {
    /// Returns the OOXML field instruction keyword for this page field kind.
    #[must_use]
    pub const fn as_instr(self) -> &'static str {
        match self {
            Self::Page => "PAGE",
            Self::NumPages => "NUMPAGES",
            Self::SectionPages => "SECTIONPAGES",
        }
    }
}

/// One entry inside a Table of Contents (`InsertToc` / `ReplaceTocResult`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TocEntry {
    /// Visible entry heading text.
    pub title: String,
    /// Displayed page number string (for example `"3"` or `"iv"`).
    pub page_number: String,
    /// Optional internal bookmark anchor for TOC hyperlink navigation (`w:hyperlink/@w:anchor`).
    pub bookmark: Option<String>,
    /// Heading outline level (`1..=9`), mapped to paragraph style `TOC{level}`.
    pub level: u8,
}

/// Placement of a caption paragraph relative to its anchor block (`1` byte).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum CaptionPosition {
    /// Place the caption paragraph above the anchor block.
    Above = 0,
    /// Place the caption paragraph below the anchor block (default).
    #[default]
    Below = 1,
}

/// Input payload for `TreeDocOp::InsertEquation` and `TreeDocOp::UpdateEquation`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EquationInput {
    /// Bounded and validated `<m:oMath>` or `<m:oMathPara>` OMML XML fragment.
    OmmlXml(String),
    /// Plain mathematical text wrapped into inline `<m:oMath><m:r><m:t>...</m:t></m:r></m:oMath>`.
    LinearText(String),
    /// Plain mathematical text wrapped into inline `<m:oMath>` or display `<m:oMathPara>`.
    Linear {
        /// Plain mathematical text expression.
        text: String,
        /// `true` emits display `<m:oMathPara>`, `false` emits inline `<m:oMath>`.
        display: bool,
    },
    /// Bounded LaTeX math source compiled into `<m:oMath>` or `<m:oMathPara>`.
    Latex {
        /// LaTeX mathematical expression.
        source: String,
        /// `true` emits display `<m:oMathPara>`, `false` emits inline `<m:oMath>`.
        display: bool,
    },
}

/// Input specification for an `XE` index entry field (`TreeDocOp::InsertXeEntry`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IndexEntrySpec {
    /// Primary index term.
    pub main_entry: String,
    /// Optional secondary index term (`main:sub`).
    pub sub_entry: Option<String>,
    /// Optional cross-reference text (`\t "See ..."`).
    pub cross_ref: Option<String>,
    /// Optional bookmark name spanning a page range (`\r "bm"`).
    pub range_bookmark: Option<String>,
    /// Bold page number flag (`\b`).
    pub bold: bool,
    /// Italic page number flag (`\i`).
    pub italic: bool,
}

/// Maximum number of dropdown items permitted in a legacy `FORMDROPDOWN` field.
pub const MAX_LEGACY_DROPDOWN_ENTRIES: usize = 256;
/// Maximum `w:maxLength` permitted on a legacy `FORMTEXT` field (`ST_DecimalNumber`).
pub const MAX_LEGACY_TEXT_MAX_LENGTH: u16 = 32_767;

/// Legacy Word form field type (`FORMTEXT`, `FORMCHECKBOX`, `FORMDROPDOWN`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LegacyFormFieldKind {
    /// Text input form field (`FORMTEXT`, `<w:textInput>`).
    TextInput {
        /// Optional default value (`<w:default w:val="..."/>`).
        default_text: Option<String>,
        /// Optional maximum character length (`<w:maxLength w:val="..."/>`, `1..=32_767`).
        max_length: Option<u16>,
        /// Optional input formatting string (`<w:format w:val="..."/>`).
        format: Option<String>,
        /// Optional text input type (`regular`, `number`, `date`, `currentDate`, `currentTime`, `calculation`).
        text_type: Option<String>,
    },
    /// Checkbox form field (`FORMCHECKBOX`, `<w:checkBox>`).
    CheckBox {
        /// Initial checked state (`<w:checked w:val="0"|"1"/>`).
        checked: bool,
        /// Optional explicit size in half-points (`None` emits `<w:sizeAuto/>`).
        size_half_pt: Option<u16>,
    },
    /// Dropdown list form field (`FORMDROPDOWN`, `<w:ddList>`).
    DropDown {
        /// Selectable list entries (`<w:listEntry w:val="..."/>`).
        entries: Vec<String>,
        /// Zero-based default selected index (`<w:result w:val="..."/>`).
        selected_index: usize,
    },
}

/// Specification for `TreeDocOp::InsertLegacyFormField`.
///
/// Security: `w:entryMacro` and `w:exitMacro` are strictly omitted/inert and never executed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LegacyFormFieldSpec {
    /// Optional bookmark/form field name (`<w:name w:val="..."/>`).
    pub name: Option<String>,
    /// Enabled flag (`<w:enabled/>` when `true`; `<w:enabled w:val="0"/>` when `false`).
    pub enabled: bool,
    /// Calculate on exit flag (`<w:calcOnExit/>` when `true`).
    pub calc_on_exit: bool,
    /// Optional F1 help text (`<w:helpText w:type="text" w:val="..."/>`).
    pub help_text: Option<String>,
    /// Optional status bar text (`<w:statusText w:type="text" w:val="..."/>`).
    pub status_text: Option<String>,
    /// Legacy form field kind and type-specific configuration.
    pub kind: LegacyFormFieldKind,
}

/// One formatted paragraph inside a compiled Alphabetical Index (`InsertIndex` / `ReplaceIndexResult`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CompiledIndexParagraph {
    /// Visible paragraph text.
    pub text: String,
    /// OOXML paragraph style identifier (`IndexHeading`, `Index1`, `Index2`, or `Index3`).
    pub style_id: String,
    /// `true` when this paragraph is an alphabetical letter group heading (`IndexHeading`).
    pub is_heading: bool,
}

const MAX_FIELD_ARGS_TOKENS: usize = 128;

mod field;
use self::field::{
    apply_set_field_result, build_result_run, extract_fld_simple_rpr, find_complex_field_span,
    find_first_fld_char_in_run, fld_char_run, insert_complex_field_at,
    normalize_field_runs_if_packed, replace_complex_field_result_in_children, tokenize_field_args,
    validate_inline_text_value, wml_instr_text_elem,
};
pub use self::field::{
    extract_citation_tag, field_switch_takes_value, first_field_positional_arg,
    is_allowed_field_instruction, is_field_updatable,
};

mod refresh_inline_container;
pub(crate) use self::refresh_inline_container::allocate_unique_sdt_id;
use self::refresh_inline_container::{
    apply_insert_toc, apply_refresh_field_results, build_toc_content_paragraphs,
    build_toc_sdt_element, first_seq_identifier, project_final_run_text, resolve_block_insertion,
    validate_toc_entries,
};

mod index_content_paragraphs;
pub(crate) use self::index_content_paragraphs::sdt_is_locked;
use self::index_content_paragraphs::{
    apply_insert_index, apply_insert_tc_entry, apply_insert_xe_entry, apply_remove_index,
    apply_remove_toc, apply_replace_index_result, apply_replace_toc_result, build_fld_simple,
    count_existing_seq_before, escape_field_quoted_arg, find_body_insertion_tail,
    find_field_instruction_by_kw, has_doc_part_gallery, require_editable_toc_sdt,
    validate_caption_label,
};
pub use self::index_content_paragraphs::{is_index_sdt_updatable, is_toc_sdt_updatable};

mod citation;
pub use self::citation::is_bibliography_sdt_updatable;
use self::citation::{
    apply_insert_bibliography, apply_insert_citation, apply_replace_bibliography_result,
    apply_rewrite_toc_page_numbers, build_equation_element, is_deleted_revision_elem,
    record_citation_tag_from_instr,
};

mod legacy;
use self::legacy::{
    apply_insert_equation, apply_remove_equation, apply_set_legacy_checkbox,
    apply_set_legacy_dropdown, apply_set_text_form_field_default, apply_update_equation,
    validate_legacy_form_field_spec,
};

mod ff_kind_elem;
use self::ff_kind_elem::{
    apply_insert_legacy_form_field, apply_refresh_table_formulas, apply_set_doc_variable,
    apply_set_table_cell_formula,
};
pub use self::ff_kind_elem::{is_table_formula_updatable, read_doc_variables, set_doc_variable};

mod zotero;
pub use self::zotero::{
    ScannedZoteroBibliography, ScannedZoteroCitation, find_zotero_citation_at_cursor,
    format_zotero_bibl_instruction, format_zotero_citation_instruction,
    is_allowed_zotero_addin_instruction, parse_zotero_bibl_instruction,
    parse_zotero_citation_instruction, scan_zotero_bibliographies, scan_zotero_citations,
};
use self::zotero::{
    ZoteroInsertBibArgs, ZoteroInsertCitationArgs, ZoteroReplaceBibArgs, ZoteroUpdateCitationArgs,
    apply_insert_zotero_bibliography, apply_insert_zotero_citation,
    apply_replace_zotero_bibliography, apply_unlink_zotero_fields, apply_update_zotero_citation,
};

struct ComplexFieldInsertArgs<'a> {
    paragraph_id: NodeId,
    offset: usize,
    instruction: &'a str,
    result: Option<&'a str>,
}

struct ComplexFieldSpan {
    begin_run_idx: usize,
    sep_run_idx: Option<usize>,
    end_run_idx: usize,
    instruction: String,
    result_rpr: Option<Arc<OoxmlElement>>,
}

struct FieldEvalContext {
    bookmarks: BTreeMap<String, String>,
    style_texts: BTreeMap<String, String>,
    seq_counters: BTreeMap<String, usize>,
    autonum: usize,
}

struct InsertTocArgs<'a> {
    anchor_block_id: NodeId,
    insert_after: bool,
    heading_max_level: u8,
    entries: &'a [TocEntry],
}

struct InsertCaptionArgs<'a> {
    anchor_paragraph_id: NodeId,
    label: &'a str,
    text: &'a str,
    separator: &'a str,
    position: CaptionPosition,
    include_chapter_level: Option<u8>,
    bookmark_name: Option<&'a str>,
}

fn build_caption_paragraph(
    part: &OoxmlPart,
    args: &InsertCaptionArgs<'_>,
    label: &str,
    initial_seq: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Arc<OoxmlElement>) {
    let pstyle = builder.generic_wml(
        alloc.alloc(),
        "pStyle",
        vec![builder.attr("val", "Caption")],
        Vec::new(),
    );
    let ppr = builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![OoxmlNode::Element(pstyle)],
    );
    let mut children = Vec::with_capacity(8);
    children.push(OoxmlNode::Element(ppr));

    let bm_id_str = args.bookmark_name.map(|bm_name| {
        let bm_id = allocate_bookmark_id(part).to_string();
        let bm_start = builder.elem(
            alloc.alloc(),
            NodeKind::BookmarkStart,
            "bookmarkStart",
            vec![
                builder.attr("id", bm_id.as_str()),
                builder.attr("name", bm_name),
            ],
            Vec::new(),
        );
        children.push(OoxmlNode::Element(bm_start));
        bm_id
    });

    children.push(build_result_run(&format!("{label} "), None, builder, alloc));
    if let Some(level) = args.include_chapter_level {
        let style_instr = format!(r"STYLEREF {level} \s");
        children.push(build_fld_simple(&style_instr, "1", builder, alloc));
        children.push(build_result_run("-", None, builder, alloc));
    }

    let seq_instr = if label.contains(char::is_whitespace) {
        format!(r#"SEQ "{label}" \* ARABIC"#)
    } else {
        format!(r"SEQ {label} \* ARABIC")
    };
    children.push(build_fld_simple(
        &seq_instr,
        &initial_seq.to_string(),
        builder,
        alloc,
    ));

    if !args.text.is_empty() {
        if !args.separator.is_empty() {
            children.push(build_result_run(args.separator, None, builder, alloc));
        }
        children.push(build_result_run(args.text, None, builder, alloc));
    }

    if let Some(bm_id) = bm_id_str {
        let bm_end = builder.elem(
            alloc.alloc(),
            NodeKind::BookmarkEnd,
            "bookmarkEnd",
            vec![builder.attr("id", bm_id)],
            Vec::new(),
        );
        children.push(OoxmlNode::Element(bm_end));
    }

    let para_id = alloc.alloc();
    let para = builder.elem(para_id, NodeKind::Paragraph, "p", Vec::new(), children);
    (para_id, para)
}

fn apply_insert_caption(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &InsertCaptionArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let label = validate_caption_label("caption label", args.label)?;
    validate_inline_plain_text("caption text", args.text)?;
    validate_inline_plain_text("caption separator", args.separator)?;
    if let Some(lvl) = args.include_chapter_level
        && !(1..=9).contains(&lvl)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "include_chapter_level {lvl} must be in 1..=9"
        )));
    }
    if let Some(bm) = args.bookmark_name {
        validate_non_empty_xml("caption bookmark_name", bm)?;
        validate_inline_plain_text("caption bookmark_name", bm)?;
        if index.bookmark(bm).is_some() {
            return Err(StoreRejection::InvalidArgs(format!(
                "bookmark `{bm}` already exists"
            )));
        }
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let insert_after = matches!(args.position, CaptionPosition::Below);
    let (parent_id, parent, insert_pos) = resolve_block_insertion(
        &part,
        index,
        args.anchor_paragraph_id,
        insert_after,
        "InsertCaption",
    )?;

    let mut existing_seq = 0usize;
    for child in parent.children.iter().take(insert_pos) {
        if let Some(ce) = child.as_element() {
            count_existing_seq_before(ce, &label, &mut existing_seq);
        }
    }
    let builder = WmlBuilder::for_part(&part);
    let (para_id, para) = build_caption_paragraph(
        &part,
        args,
        &label,
        existing_seq.saturating_add(1),
        &builder,
        alloc,
    );

    let mut next_children = parent.children.to_vec();
    next_children.insert(insert_pos, OoxmlNode::Element(para));
    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: vec![para_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

struct InsertTofArgs<'a> {
    insert_after_paragraph_id: Option<NodeId>,
    label: &'a str,
    include_label_and_number: bool,
    entries: &'a [TocEntry],
}

fn apply_insert_table_of_figures(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &InsertTofArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let clean_label = validate_caption_label("table of figures label", args.label)?;
    validate_toc_entries(args.entries)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (parent_id, parent, insert_pos) = match args.insert_after_paragraph_id {
        Some(anchor_id) => {
            resolve_block_insertion(&part, index, anchor_id, true, "InsertTableOfFigures")?
        }
        None => find_body_insertion_tail(&part, index)?,
    };

    let tof_instr = if args.include_label_and_number {
        format!(r#"TOC \h \z \c "{clean_label}""#)
    } else {
        format!(r#"TOC \h \z \a "{clean_label}""#)
    };
    let builder = WmlBuilder::for_part(&part);
    let (sdt_id, sdt) = build_toc_sdt_element(
        &part,
        "Table of Figures",
        &tof_instr,
        args.entries,
        &builder,
        alloc,
    );

    let mut next_children = parent.children.to_vec();
    next_children.insert(insert_pos, OoxmlNode::Element(sdt));
    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: vec![sdt_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

struct InsertIndexArgs<'a> {
    insert_after_paragraph_id: Option<NodeId>,
    columns: u8,
    heading_letter: bool,
    run_in: bool,
    entry_type: Option<&'a str>,
    separator: Option<&'a str>,
    paragraphs: &'a [CompiledIndexParagraph],
}

#[derive(Default)]
struct CitationTagScanner {
    depth: usize,
    in_instr: bool,
    instr_buf: String,
}

impl CitationTagScanner {
    fn step(&mut self, elem: &OoxmlElement, tags: &mut Vec<String>) {
        if is_deleted_revision_elem(elem) {
            return;
        }
        if elem.kind == NodeKind::FldSimple {
            if let Some(instr) = elem.wml_attr("instr") {
                record_citation_tag_from_instr(instr, tags);
            }
            return;
        }
        if elem.kind == NodeKind::FldChar {
            self.handle_fld_char(elem, tags);
            return;
        }
        if elem.kind == NodeKind::InstrText || elem.is_wml("instrText") {
            self.handle_instr_text(elem, tags);
            return;
        }
        for ch in &elem.children {
            if let Some(ce) = ch.as_element() {
                self.step(ce, tags);
            }
        }
    }

    fn handle_fld_char(&mut self, elem: &OoxmlElement, tags: &mut Vec<String>) {
        match elem.wml_attr("fldCharType") {
            Some("begin") => {
                self.depth += 1;
                if self.depth == 1 {
                    self.instr_buf.clear();
                    self.in_instr = true;
                }
            }
            Some("separate") if self.depth == 1 => {
                if self.in_instr {
                    record_citation_tag_from_instr(&self.instr_buf, tags);
                }
                self.in_instr = false;
                self.instr_buf.clear();
            }
            Some("end") => {
                if self.depth == 1 {
                    if self.in_instr {
                        record_citation_tag_from_instr(&self.instr_buf, tags);
                    }
                    self.in_instr = false;
                    self.instr_buf.clear();
                }
                self.depth = self.depth.saturating_sub(1);
            }
            _ => {}
        }
    }

    fn handle_instr_text(&mut self, elem: &OoxmlElement, tags: &mut Vec<String>) {
        let mut s = String::new();
        for c in &elem.children {
            if let Some(t) = c.as_text() {
                s.push_str(&t.value);
            }
        }
        if self.depth == 1 && self.in_instr {
            self.instr_buf.push_str(&s);
        } else if self.depth == 0 {
            record_citation_tag_from_instr(&s, tags);
        }
    }
}

struct InsertCitationArgs<'a> {
    paragraph_id: NodeId,
    offset: usize,
    tag: &'a str,
    pages: Option<&'a str>,
    suppress_author: bool,
    suppress_year: bool,
    suppress_title: bool,
}

struct FormulaRefreshTarget<'a> {
    grid: &'a TableFormulaGrid,
    row: usize,
    col: usize,
}

pub(crate) fn apply_field_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::InsertPageField {
            paragraph_id,
            offset,
            kind,
            placeholder,
        } => insert_complex_field_at(
            pkg,
            index,
            target_part,
            &ComplexFieldInsertArgs {
                paragraph_id: *paragraph_id,
                offset: *offset,
                instruction: kind.as_instr(),
                result: Some(placeholder.as_deref().unwrap_or("1")),
            },
            alloc,
        ),
        TreeDocOp::InsertComplexField {
            paragraph_id,
            offset,
            instruction,
            result,
        } => insert_complex_field_at(
            pkg,
            index,
            target_part,
            &ComplexFieldInsertArgs {
                paragraph_id: *paragraph_id,
                offset: *offset,
                instruction,
                result: result.as_deref(),
            },
            alloc,
        ),
        TreeDocOp::SetFieldResult {
            field_start_id,
            result,
        } => apply_set_field_result(pkg, index, target_part, *field_start_id, result, alloc),
        TreeDocOp::RefreshFieldResults { overrides } => {
            apply_refresh_field_results(pkg, index, target_part, overrides, alloc)
        }
        TreeDocOp::SetTableCellFormula {
            cell_id,
            formula,
            number_format,
        } => apply_set_table_cell_formula(
            pkg,
            index,
            target_part,
            *cell_id,
            formula,
            number_format.as_deref(),
            alloc,
        ),
        TreeDocOp::RefreshTableFormulas { table_id } => {
            apply_refresh_table_formulas(pkg, index, target_part, *table_id, alloc)
        }
        TreeDocOp::InsertToc {
            anchor_block_id,
            insert_after,
            heading_max_level,
            entries,
        } => apply_insert_toc(
            pkg,
            index,
            target_part,
            &InsertTocArgs {
                anchor_block_id: *anchor_block_id,
                insert_after: *insert_after,
                heading_max_level: *heading_max_level,
                entries,
            },
            alloc,
        ),
        TreeDocOp::InsertCaption {
            anchor_paragraph_id,
            label,
            text,
            separator,
            position,
            include_chapter_level,
            bookmark_name,
        } => apply_insert_caption(
            pkg,
            index,
            target_part,
            &InsertCaptionArgs {
                anchor_paragraph_id: *anchor_paragraph_id,
                label,
                text,
                separator,
                position: *position,
                include_chapter_level: *include_chapter_level,
                bookmark_name: bookmark_name.as_deref(),
            },
            alloc,
        ),
        TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id,
            label,
            include_label_and_number,
            entries,
        } => apply_insert_table_of_figures(
            pkg,
            index,
            target_part,
            &InsertTofArgs {
                insert_after_paragraph_id: *insert_after_paragraph_id,
                label,
                include_label_and_number: *include_label_and_number,
                entries,
            },
            alloc,
        ),
        TreeDocOp::ReplaceTocResult { toc_id, entries } => {
            apply_replace_toc_result(pkg, index, target_part, *toc_id, entries, alloc)
        }
        TreeDocOp::RemoveToc { toc_id } => apply_remove_toc(pkg, index, target_part, *toc_id),
        TreeDocOp::RewriteTocPageNumbers {
            toc_id,
            page_numbers,
        } => apply_rewrite_toc_page_numbers(pkg, index, target_part, *toc_id, page_numbers, alloc),
        TreeDocOp::InsertTcEntry {
            paragraph_id,
            offset,
            text,
            level,
            identifier,
        } => apply_insert_tc_entry(
            pkg,
            index,
            target_part,
            &(*paragraph_id, *offset, text, *level, identifier.as_deref()),
            alloc,
        ),
        TreeDocOp::InsertXeEntry {
            paragraph_id,
            offset,
            spec,
        } => apply_insert_xe_entry(pkg, index, target_part, *paragraph_id, *offset, spec, alloc),
        TreeDocOp::InsertIndex {
            insert_after_paragraph_id,
            columns,
            heading_letter,
            run_in,
            entry_type,
            separator,
            paragraphs,
        } => apply_insert_index(
            pkg,
            index,
            target_part,
            &InsertIndexArgs {
                insert_after_paragraph_id: *insert_after_paragraph_id,
                columns: *columns,
                heading_letter: *heading_letter,
                run_in: *run_in,
                entry_type: entry_type.as_deref(),
                separator: separator.as_deref(),
                paragraphs,
            },
            alloc,
        ),
        TreeDocOp::ReplaceIndexResult {
            index_id,
            paragraphs,
        } => apply_replace_index_result(pkg, index, target_part, *index_id, paragraphs, alloc),
        TreeDocOp::RemoveIndex { index_id } => {
            apply_remove_index(pkg, index, target_part, *index_id)
        }
        TreeDocOp::InsertCitation {
            paragraph_id,
            offset,
            tag,
            pages,
            suppress_author,
            suppress_year,
            suppress_title,
        } => apply_insert_citation(
            pkg,
            index,
            target_part,
            &InsertCitationArgs {
                paragraph_id: *paragraph_id,
                offset: *offset,
                tag,
                pages: pages.as_deref(),
                suppress_author: *suppress_author,
                suppress_year: *suppress_year,
                suppress_title: *suppress_title,
            },
            alloc,
        ),
        TreeDocOp::InsertBibliography {
            insert_after_paragraph_id,
            title,
            entries,
        } => apply_insert_bibliography(
            pkg,
            index,
            target_part,
            *insert_after_paragraph_id,
            title,
            entries,
            alloc,
        ),
        TreeDocOp::ReplaceBibliographyResult {
            bibliography_id,
            entries,
        } => apply_replace_bibliography_result(
            pkg,
            index,
            target_part,
            *bibliography_id,
            entries,
            alloc,
        ),
        TreeDocOp::InsertEquation {
            paragraph_id,
            offset,
            equation,
        } => apply_insert_equation(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            equation,
            alloc,
        ),
        TreeDocOp::UpdateEquation {
            equation_id,
            equation,
        } => apply_update_equation(pkg, index, target_part, *equation_id, equation, alloc),
        TreeDocOp::RemoveEquation { equation_id } => {
            apply_remove_equation(pkg, index, target_part, *equation_id)
        }
        TreeDocOp::SetLegacyCheckbox {
            fld_char_id,
            checked,
        } => apply_set_legacy_checkbox(pkg, index, target_part, *fld_char_id, *checked, alloc),
        TreeDocOp::SetLegacyDropdown {
            fld_char_id,
            selected_index,
        } => apply_set_legacy_dropdown(
            pkg,
            index,
            target_part,
            *fld_char_id,
            *selected_index,
            alloc,
        ),
        TreeDocOp::SetTextFormFieldDefault {
            fld_char_id,
            default_text,
        } => apply_set_text_form_field_default(
            pkg,
            index,
            target_part,
            *fld_char_id,
            default_text,
            alloc,
        ),
        TreeDocOp::SetDocVariable { name, value } => {
            apply_set_doc_variable(pkg, name, value.as_deref(), alloc)
        }
        TreeDocOp::InsertLegacyFormField {
            paragraph_id,
            offset,
            spec,
        } => apply_insert_legacy_form_field(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            spec,
            alloc,
        ),
        TreeDocOp::InsertZoteroCitation {
            paragraph_id,
            offset,
            instruction,
            runs,
        } => apply_insert_zotero_citation(
            pkg,
            index,
            target_part,
            &ZoteroInsertCitationArgs {
                paragraph_id: *paragraph_id,
                offset: *offset,
                instruction,
                runs,
            },
            alloc,
        ),
        TreeDocOp::UpdateZoteroCitation {
            begin_fld_char_id,
            instruction,
            runs,
        } => apply_update_zotero_citation(
            pkg,
            index,
            target_part,
            &ZoteroUpdateCitationArgs {
                begin_fld_char_id: *begin_fld_char_id,
                instruction: instruction.as_deref(),
                runs,
            },
            alloc,
        ),
        TreeDocOp::InsertZoteroBibliography {
            insert_after_paragraph_id,
            instruction,
            paragraphs,
        } => apply_insert_zotero_bibliography(
            pkg,
            index,
            target_part,
            &ZoteroInsertBibArgs {
                insert_after_paragraph_id: *insert_after_paragraph_id,
                instruction,
                paragraphs,
            },
            alloc,
        ),
        TreeDocOp::ReplaceZoteroBibliography {
            begin_fld_char_id,
            instruction,
            paragraphs,
        } => apply_replace_zotero_bibliography(
            pkg,
            index,
            target_part,
            &ZoteroReplaceBibArgs {
                begin_fld_char_id: *begin_fld_char_id,
                instruction: instruction.as_deref(),
                paragraphs,
            },
            alloc,
        ),
        TreeDocOp::UnlinkZoteroFields => apply_unlink_zotero_fields(pkg, index, target_part),
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-field op in apply_field_op".to_owned(),
        )),
    }
}

const MAX_DOC_VAR_NAME_BYTES: usize = 255;
const MAX_DOC_VAR_VALUE_BYTES: usize = 65_536;
const MAX_DOC_VARS_COUNT: usize = 4_096;

#[cfg(test)]
mod tests;
