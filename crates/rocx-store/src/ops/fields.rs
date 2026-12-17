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

fn scan_quoted_field_arg(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<String> {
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
    closed.then_some(buf)
}

fn scan_unquoted_field_arg(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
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
    buf
}

fn tokenize_field_args(rest: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if tokens.len() >= MAX_FIELD_ARGS_TOKENS {
            break;
        }
        if ch == '"' {
            tokens.push(scan_quoted_field_arg(&mut chars)?);
        } else {
            tokens.push(scan_unquoted_field_arg(&mut chars));
        }
    }
    Some(tokens)
}

/// Returns `true` when OOXML field switch `sw` for `field_kw` consumes the following argument token.
#[must_use]
pub fn field_switch_takes_value(field_kw: &str, sw: &str) -> bool {
    let lower = sw.to_ascii_lowercase();
    if matches!(lower.as_str(), "\\*" | "\\#" | "\\@") {
        return true;
    }
    match field_kw {
        "TOC" => matches!(
            lower.as_str(),
            "\\a" | "\\b" | "\\c" | "\\d" | "\\f" | "\\l" | "\\n" | "\\o" | "\\p" | "\\s" | "\\t"
        ),
        "INDEX" => matches!(
            lower.as_str(),
            "\\c" | "\\d" | "\\e" | "\\f" | "\\g" | "\\h" | "\\k" | "\\l" | "\\p" | "\\s"
        ),
        "SEQ" => matches!(lower.as_str(), "\\r" | "\\s"),
        "TC" => matches!(lower.as_str(), "\\f" | "\\l"),
        "XE" => matches!(lower.as_str(), "\\f" | "\\r" | "\\t" | "\\y"),
        "HYPERLINK" => matches!(lower.as_str(), "\\l" | "\\o" | "\\t"),
        "CITATION" => matches!(
            lower.as_str(),
            "\\l" | "\\p" | "\\f" | "\\s" | "\\v" | "\\m"
        ),
        "TA" => matches!(lower.as_str(), "\\c" | "\\l" | "\\s" | "\\r"),
        "TOA" => matches!(
            lower.as_str(),
            "\\c" | "\\d" | "\\e" | "\\g" | "\\l" | "\\s"
        ),
        "LISTNUM" => matches!(lower.as_str(), "\\l" | "\\s"),
        "SYMBOL" => matches!(lower.as_str(), "\\f" | "\\s"),
        "DISPLAYBARCODE" | "BARCODE" => matches!(
            lower.as_str(),
            "\\b" | "\\f" | "\\h" | "\\p" | "\\q" | "\\r" | "\\s"
        ),
        "MERGEFIELD" => matches!(lower.as_str(), "\\b" | "\\f"),
        "ADDRESSBLOCK" => matches!(lower.as_str(), "\\c" | "\\e" | "\\f" | "\\l"),
        "GREETINGLINE" => matches!(lower.as_str(), "\\e" | "\\f" | "\\l"),
        // In STYLEREF / REF / PAGEREF / DOCPROPERTY / TEMPLATE / FILESIZE, \l, \p, \n, \k, \m are valueless flags.
        _ => false,
    }
}

/// Returns the first non-switch positional argument for `field_kw` in `args`, skipping value-taking switches.
#[must_use]
pub fn first_field_positional_arg(field_kw: &str, args: &[String]) -> Option<String> {
    let mut idx = 0usize;
    while idx < args.len() {
        let tok = &args[idx];
        if tok.starts_with('\\') {
            if field_switch_takes_value(field_kw, tok) {
                idx += 2;
            } else {
                idx += 1;
            }
            continue;
        }
        return Some(tok.clone());
    }
    None
}

/// Extracts the positional source tag from a `CITATION` field instruction, skipping leading switches.
#[must_use]
pub fn extract_citation_tag(instr: &str) -> Option<String> {
    let trimmed = instr.trim();
    let mut split = trimmed.splitn(2, char::is_whitespace);
    let kw = split.next()?;
    if !kw.eq_ignore_ascii_case("CITATION") {
        return None;
    }
    let args = tokenize_field_args(split.next().unwrap_or(""))?;
    first_field_positional_arg("CITATION", &args)
        .map(|tag| tag.trim().to_owned())
        .filter(|tag| !tag.is_empty())
}

fn validate_hyperlink_field_args(rest: &str) -> bool {
    let Some(tokens) = tokenize_field_args(rest) else {
        return false;
    };
    let mut idx = 0usize;
    let mut target_url: Option<&str> = None;
    let mut local_bookmark: Option<&str> = None;
    while let Some(tok) = tokens.get(idx) {
        match tok.as_str() {
            "\\l" => {
                idx += 1;
                let Some(bm) = tokens.get(idx) else {
                    return false;
                };
                if bm.is_empty() {
                    return false;
                }
                local_bookmark = Some(bm.as_str());
            }
            "\\o" | "\\t" => {
                idx += 1;
                if tokens.get(idx).is_none() {
                    return false;
                }
            }
            s if s.starts_with('\\') => {}
            url => {
                if target_url.is_some() {
                    return false;
                }
                target_url = Some(url);
            }
        }
        idx += 1;
    }
    if let Some(url) = target_url {
        return sanitize_hyperlink_url(url).is_some();
    }
    local_bookmark.is_some()
}

/// Returns `true` when `instr` uses an allowlisted safe OOXML field instruction.
///
/// Explicitly rejects dangerous external-resource or command-execution field instructions such as
/// `DDE`, `DDEAUTO`, `INCLUDETEXT`, `INCLUDEPICTURE`, `IMPORT`, `LINK`, `EMBED`, `MACROBUTTON`,
/// `GOTOBUTTON`, `DATA`, `DATABASE`, and `RD`, as well as `HYPERLINK` targets rejected by
/// `rocx_contracts::sanitize_hyperlink_url`.
#[must_use]
pub fn is_allowed_field_instruction(instr: &str) -> bool {
    if !is_valid_xml_text(instr) || instr.contains(['\r', '\n']) {
        return false;
    }
    let trimmed = instr.trim();
    if trimmed.is_empty() || trimmed.starts_with('\\') {
        return false;
    }
    if trimmed.starts_with('=') {
        return is_allowed_formula_instruction(trimmed);
    }
    let mut split = trimmed.splitn(2, char::is_whitespace);
    let raw_kw = split.next().unwrap_or("");
    let rest = split.next().unwrap_or("").trim();
    let keyword = raw_kw.to_ascii_uppercase();

    if DISALLOWED_FIELD_KEYWORDS.contains(&keyword.as_str()) {
        return false;
    }
    if !ALLOWED_SAFE_FIELD_KEYWORDS.contains(&keyword.as_str()) {
        return false;
    }
    if keyword == "HYPERLINK" {
        return validate_hyperlink_field_args(rest);
    }
    true
}

fn validate_inline_text_value(label: &str, value: &str) -> Result<(), StoreRejection> {
    if !is_valid_xml_text(value) || value.contains(['\n', '\r']) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must be valid XML 1.0 text without line breaks"
        )));
    }
    Ok(())
}

fn wml_instr_text_elem(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    instr: &str,
) -> Arc<OoxmlElement> {
    let text_leaf = Arc::new(OoxmlText {
        id: alloc.alloc(),
        value: instr.into(),
    });
    builder.elem(
        alloc.alloc(),
        NodeKind::InstrText,
        "instrText",
        Vec::new(),
        vec![OoxmlNode::Text(text_leaf)],
    )
}

fn fld_char_run(
    fld_type: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, OoxmlNode) {
    let fc_id = alloc.alloc();
    let fc = builder.elem(
        fc_id,
        NodeKind::FldChar,
        "fldChar",
        vec![builder.attr("fldCharType", fld_type)],
        Vec::new(),
    );
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(fc)],
    );
    (fc_id, OoxmlNode::Element(run))
}

fn build_result_run(
    text: &str,
    rpr: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let mut children = Vec::with_capacity(2);
    if let Some(prop) = rpr {
        children.push(OoxmlNode::Element(clone_subtree_fresh_ids(prop, alloc)));
    }
    children.push(OoxmlNode::Element(builder.text_elem(alloc, text)));
    OoxmlNode::Element(builder.elem(alloc.alloc(), NodeKind::Run, "r", Vec::new(), children))
}

fn build_complex_field_runs(
    instruction: &str,
    result: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Vec<OoxmlNode>) {
    let (begin_fc_id, begin_run) = fld_char_run("begin", builder, alloc);
    let instr_node = wml_instr_text_elem(builder, alloc, &format!(" {} ", instruction.trim()));
    let instr_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(instr_node)],
    ));
    let (_, sep_run) = fld_char_run("separate", builder, alloc);
    let (_, end_run) = fld_char_run("end", builder, alloc);

    let mut runs = Vec::with_capacity(5);
    runs.push(begin_run);
    runs.push(instr_run);
    runs.push(sep_run);
    if let Some(res) = result
        && !res.is_empty()
    {
        runs.push(build_result_run(res, None, builder, alloc));
    }
    runs.push(end_run);
    (begin_fc_id, runs)
}

struct ComplexFieldInsertArgs<'a> {
    paragraph_id: NodeId,
    offset: usize,
    instruction: &'a str,
    result: Option<&'a str>,
}

fn insert_complex_field_at(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &ComplexFieldInsertArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let paragraph_id = args.paragraph_id;
    let offset = args.offset;
    let instruction = args.instruction;
    let result = args.result;
    if !is_allowed_field_instruction(instruction) {
        return Err(StoreRejection::InvalidArgs(format!(
            "disallowed field instruction `{instruction}`"
        )));
    }
    if let Some(res) = result {
        validate_inline_plain_text("field result", res)?;
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, offset, offset, true)?;
    let builder = WmlBuilder::for_part(&part);
    let (begin_id, runs) = build_complex_field_runs(instruction, result, &builder, alloc);
    let updated_para = insert_inline_nodes_at_offset(
        para,
        offset,
        runs,
        InlineInsertOptions {
            allow_inside_hyperlink: false,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![begin_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn extract_fld_simple_rpr(elem: &OoxmlElement) -> Option<&Arc<OoxmlElement>> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| is_run_like(e))
        .find_map(|r| find_rpr(r).map(|(_, p)| p))
}

fn find_first_fld_char_in_run(run: &OoxmlElement) -> Option<(usize, NodeId, &str)> {
    run.children
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.as_element().map(|e| (i, e)))
        .find(|(_, e)| {
            (e.kind == NodeKind::FldChar || (e.kind == NodeKind::Generic && e.is_wml("fldChar")))
                && e.wml_attr("fldCharType").is_some()
        })
        .and_then(|(i, e)| Some((i, e.id, e.wml_attr("fldCharType")?)))
}

struct ComplexFieldSpan {
    begin_run_idx: usize,
    sep_run_idx: Option<usize>,
    end_run_idx: usize,
    instruction: String,
    result_rpr: Option<Arc<OoxmlElement>>,
}

fn scan_run_for_field_span(
    run: &OoxmlElement,
    target_begin_id: Option<NodeId>,
    started: &mut bool,
    depth: &mut usize,
    instr: &mut String,
    seen_sep_at_depth1: &mut bool,
) -> (bool, bool, bool) {
    let mut found_sep_here = false;
    let mut found_end_here = false;
    let mut r_has_text_child = false;
    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if !*started {
            if target_begin_id.is_none_or(|tid| ce.id == tid)
                && (ce.kind == NodeKind::FldChar || ce.is_wml("fldChar"))
                && ce.wml_attr("fldCharType") == Some("begin")
            {
                *started = true;
                *depth = 1;
            }
            continue;
        }
        if ce.kind == NodeKind::FldChar || ce.is_wml("fldChar") {
            match ce.wml_attr("fldCharType") {
                Some("begin") => *depth += 1,
                Some("separate") if *depth == 1 && !*seen_sep_at_depth1 => {
                    *seen_sep_at_depth1 = true;
                    found_sep_here = true;
                }
                Some("end") => {
                    *depth = depth.saturating_sub(1);
                    if *depth == 0 {
                        found_end_here = true;
                        break;
                    }
                }
                _ => {}
            }
        } else if (ce.kind == NodeKind::InstrText || ce.is_wml("instrText"))
            && *depth == 1
            && !*seen_sep_at_depth1
        {
            for t in &ce.children {
                if let Some(txt) = t.as_text() {
                    instr.push_str(&txt.value);
                }
            }
        } else if *seen_sep_at_depth1 && (ce.kind == NodeKind::Text || ce.kind == NodeKind::Tab) {
            r_has_text_child = true;
        }
    }
    (found_sep_here, found_end_here, r_has_text_child)
}

fn expand_single_run_complex_field(
    run: &Arc<OoxmlElement>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<Arc<OoxmlElement>> {
    let rpr = find_rpr(run).map(|(_, p)| p);
    let mut split_runs = Vec::new();
    let mut pending_text = Vec::new();

    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_rpr(ce) {
            continue;
        }
        if ce.kind == NodeKind::FldChar || ce.is_wml("fldChar") {
            if !pending_text.is_empty() {
                let mut ch = Vec::new();
                if let Some(p) = rpr {
                    ch.push(OoxmlNode::Element(clone_subtree_fresh_ids(p, alloc)));
                }
                ch.append(&mut pending_text);
                split_runs.push(builder.elem(alloc.alloc(), NodeKind::Run, "r", Vec::new(), ch));
            }
            split_runs.push(builder.elem(
                alloc.alloc(),
                NodeKind::Run,
                "r",
                Vec::new(),
                vec![OoxmlNode::Element(Arc::clone(ce))],
            ));
        } else {
            pending_text.push(OoxmlNode::Element(Arc::clone(ce)));
        }
    }
    if !pending_text.is_empty() {
        let mut ch = Vec::new();
        if let Some(p) = rpr {
            ch.push(OoxmlNode::Element(clone_subtree_fresh_ids(p, alloc)));
        }
        ch.extend(pending_text);
        split_runs.push(builder.elem(alloc.alloc(), NodeKind::Run, "r", Vec::new(), ch));
    }
    split_runs
}

fn normalize_field_runs_if_packed(
    children: &[OoxmlNode],
    _begin_fc_id: NodeId,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut out = Vec::with_capacity(children.len());
    for node in children {
        let Some(ce) = node.as_element() else {
            out.push(node.clone());
            continue;
        };
        if is_run_like(ce) {
            let has_fld_char = ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.kind == NodeKind::FldChar || c.is_wml("fldChar"));
            let non_rpr_count = ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|c| !is_rpr(c))
                .count();
            if has_fld_char && non_rpr_count > 1 {
                for r in expand_single_run_complex_field(ce, builder, alloc) {
                    out.push(OoxmlNode::Element(r));
                }
                continue;
            }
        }
        out.push(node.clone());
    }
    out
}

fn find_complex_field_span(
    children: &[OoxmlNode],
    begin_fc_id: NodeId,
) -> Result<ComplexFieldSpan, StoreRejection> {
    let mut started = false;
    let mut depth = 0usize;
    let mut begin_run_idx = None;
    let mut sep_run_idx = None;
    let mut seen_sep = false;
    let mut instr = String::new();
    let mut result_rpr = None;

    for (idx, node) in children.iter().enumerate() {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if subtree_has_revision_markup(ce) && started {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }
        if !is_run_like(ce) {
            if started && subtree_has_locked_sdt(ce) {
                return Err(StoreRejection::ContentControlLocked);
            }
            continue;
        }
        let was_started = started;
        let (sep_here, end_here, has_txt) = scan_run_for_field_span(
            ce,
            (!was_started).then_some(begin_fc_id),
            &mut started,
            &mut depth,
            &mut instr,
            &mut seen_sep,
        );
        if started && subtree_has_revision_markup(ce) {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }
        if !was_started && started {
            begin_run_idx = Some(idx);
        }
        if sep_here {
            sep_run_idx = Some(idx);
        } else if seen_sep && !end_here && has_txt && result_rpr.is_none() {
            result_rpr = find_rpr(ce).map(|(_, p)| Arc::clone(p));
        }
        if end_here {
            return Ok(ComplexFieldSpan {
                begin_run_idx: begin_run_idx.ok_or(StoreRejection::NodeNotFound)?,
                sep_run_idx,
                end_run_idx: idx,
                instruction: instr,
                result_rpr,
            });
        }
    }
    if begin_run_idx.is_none() {
        Err(StoreRejection::NodeNotFound)
    } else {
        Err(StoreRejection::InvalidOperation(
            "unterminated complex field without end delimiter".to_owned(),
        ))
    }
}

fn replace_complex_field_result_in_children(
    children: &[OoxmlNode],
    begin_fc_id: NodeId,
    new_result: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(Vec<OoxmlNode>, String), StoreRejection> {
    let normalized = normalize_field_runs_if_packed(children, begin_fc_id, builder, alloc);
    let span = find_complex_field_span(&normalized, begin_fc_id)?;

    let mut out = Vec::with_capacity(normalized.len() + 2);
    let prefix_end = span.sep_run_idx.unwrap_or(span.end_run_idx - 1);
    for node in &normalized[..=prefix_end] {
        out.push(node.clone());
    }
    if span.sep_run_idx.is_none() {
        let (_, sep_run) = fld_char_run("separate", builder, alloc);
        out.push(sep_run);
    }
    if !new_result.is_empty() {
        out.push(build_result_run(
            new_result,
            span.result_rpr.as_ref(),
            builder,
            alloc,
        ));
    }
    for node in &normalized[span.end_run_idx..] {
        out.push(node.clone());
    }
    let _ = span.begin_run_idx;
    Ok((out, span.instruction))
}

fn resolve_complex_field_container(
    part: &OoxmlPart,
    index: &PartIndex,
    field_start_id: NodeId,
    target: &OoxmlElement,
) -> Option<(NodeId, NodeId)> {
    let (begin_fc_id, run_id) =
        if target.kind == NodeKind::FldChar && target.wml_attr("fldCharType") == Some("begin") {
            let pid = index.parent_of(target.id)?;
            (target.id, pid)
        } else if is_run_like(target)
            && let Some((_, fc_id, "begin")) = find_first_fld_char_in_run(target)
        {
            (fc_id, target.id)
        } else {
            return None;
        };
    let container_id = index.parent_of(run_id)?;
    let _ = find_element_indexed(part, index, container_id)?;
    let _ = find_element_indexed(part, index, field_start_id)?;
    Some((begin_fc_id, container_id))
}

/// Returns `true` when `field_start_id` in `part_id` can be updated via `SetFieldResult`.
#[must_use]
pub fn is_field_updatable(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    field_start_id: NodeId,
) -> bool {
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    let Some(target) = find_element_indexed(part, index, field_start_id) else {
        return false;
    };
    if has_revision_ancestor(part, index, field_start_id) || subtree_has_revision_markup(target) {
        return false;
    }
    let lock = ancestor_sdt_lock(part, index, field_start_id);
    if lock.content_locked || lock.data_bound {
        return false;
    }
    if is_paragraph_forms_protected(pkg, part_id, index, field_start_id) {
        return false;
    }
    if target.kind == NodeKind::FldSimple {
        return true;
    }
    let Some((begin_fc_id, container_id)) =
        resolve_complex_field_container(part, index, field_start_id, target)
    else {
        return false;
    };
    let Some(container) = find_element_indexed(part, index, container_id) else {
        return false;
    };
    let builder = WmlBuilder::for_part(part);
    let mut local_alloc = NodeIdAllocator::new();
    let normalized = normalize_field_runs_if_packed(
        &container.children,
        begin_fc_id,
        &builder,
        &mut local_alloc,
    );
    find_complex_field_span(&normalized, begin_fc_id).is_ok()
}

fn apply_set_field_result(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    field_start_id: NodeId,
    result: &str,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_inline_text_value("field result", result)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let target =
        find_element_indexed(&part, index, field_start_id).ok_or(StoreRejection::NodeNotFound)?;
    if has_revision_ancestor(&part, index, field_start_id) || subtree_has_revision_markup(target) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, field_start_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let builder = WmlBuilder::for_part(&part);
    if target.kind == NodeKind::FldSimple {
        let rpr = extract_fld_simple_rpr(target).cloned();
        let next_children = if result.is_empty() {
            Vec::new()
        } else {
            vec![build_result_run(result, rpr.as_ref(), &builder, alloc)]
        };
        let updated = target.with_children(next_children);
        let updated_part = replace_element_in_part(&part, index, field_start_id, updated)?;
        commit_part_to_package(pkg, index, updated_part);
        let dirty = index.parent_of(field_start_id).unwrap_or(field_start_id);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: vec![dirty],
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: vec![target_part.clone()],
        });
    }

    let (begin_fc_id, run_id) =
        if target.kind == NodeKind::FldChar && target.wml_attr("fldCharType") == Some("begin") {
            let pid = index
                .parent_of(target.id)
                .ok_or(StoreRejection::NodeNotFound)?;
            (target.id, pid)
        } else if is_run_like(target)
            && let Some((_, fc_id, "begin")) = find_first_fld_char_in_run(target)
        {
            (fc_id, target.id)
        } else {
            return Err(StoreRejection::InvalidOperation(
                "SetFieldResult target must be fldChar(begin) or fldSimple".to_owned(),
            ));
        };

    let container_id = index
        .parent_of(run_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let container =
        find_element_indexed(&part, index, container_id).ok_or(StoreRejection::NodeNotFound)?;
    let (next_children, _) = replace_complex_field_result_in_children(
        &container.children,
        begin_fc_id,
        result,
        &builder,
        alloc,
    )?;
    let updated_container = container.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, container_id, updated_container)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![container_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

struct FieldEvalContext {
    bookmarks: BTreeMap<String, String>,
    style_texts: BTreeMap<String, String>,
    seq_counters: BTreeMap<String, usize>,
    autonum: usize,
}

fn collect_bookmark_texts_in_children(
    children: &[OoxmlNode],
    open_bms: &mut BTreeMap<String, String>,
    out: &mut BTreeMap<String, String>,
    id_to_name: &mut BTreeMap<String, String>,
) {
    for node in children {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::BookmarkStart {
            if let (Some(id), Some(name)) = (ce.wml_attr("id"), ce.wml_attr("name")) {
                id_to_name.insert(id.to_owned(), name.to_owned());
                open_bms.insert(id.to_owned(), String::new());
            }
        } else if ce.kind == NodeKind::BookmarkEnd {
            if let Some(id) = ce.wml_attr("id")
                && let Some(text) = open_bms.remove(id)
                && let Some(name) = id_to_name.get(id)
            {
                out.entry(name.clone()).or_insert(text);
            }
        } else if !open_bms.is_empty() {
            let chunk = match ce.kind {
                NodeKind::Run => project_final_run_text(ce),
                _ => {
                    collect_bookmark_texts_in_children(&ce.children, open_bms, out, id_to_name);
                    String::new()
                }
            };
            if !chunk.is_empty() {
                for buf in open_bms.values_mut() {
                    buf.push_str(&chunk);
                }
            }
        } else {
            collect_bookmark_texts_in_children(&ce.children, open_bms, out, id_to_name);
        }
    }
}

fn project_final_run_text(run: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::Text {
            for t in &ce.children {
                if let Some(txt) = t.as_text() {
                    out.push_str(&txt.value);
                }
            }
        } else if ce.kind == NodeKind::Tab {
            out.push('\t');
        }
    }
    out
}

fn build_eval_context(part: &OoxmlPart) -> FieldEvalContext {
    let mut bookmarks = BTreeMap::new();
    let mut style_texts = BTreeMap::new();
    let mut open_bms = BTreeMap::new();
    let mut id_to_name = BTreeMap::new();

    fn walk(
        elem: &OoxmlElement,
        open_bms: &mut BTreeMap<String, String>,
        bookmarks: &mut BTreeMap<String, String>,
        id_to_name: &mut BTreeMap<String, String>,
        style_texts: &mut BTreeMap<String, String>,
    ) {
        if elem.kind == NodeKind::Paragraph {
            collect_bookmark_texts_in_children(&elem.children, open_bms, bookmarks, id_to_name);
            if let Some((_, ppr)) = find_ppr(elem)
                && let Some(style) = ppr
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("pStyle"))
                    .and_then(|c| c.wml_attr("val"))
            {
                let text = project_final_paragraph_text(elem);
                if !text.is_empty() {
                    style_texts.entry(style.to_owned()).or_insert(text);
                }
            }
            return;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                walk(ce, open_bms, bookmarks, id_to_name, style_texts);
            }
        }
    }

    walk(
        &part.root,
        &mut open_bms,
        &mut bookmarks,
        &mut id_to_name,
        &mut style_texts,
    );
    FieldEvalContext {
        bookmarks,
        style_texts,
        seq_counters: BTreeMap::new(),
        autonum: 0,
    }
}

fn evaluate_field_instruction(
    instr: &str,
    overrides: &BTreeMap<String, String>,
    ctx: &mut FieldEvalContext,
) -> Option<String> {
    if !is_allowed_field_instruction(instr) {
        return None;
    }
    let trimmed = instr.trim();
    if let Some(v) = overrides.get(trimmed) {
        return Some(v.clone());
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let keyword = parts.next().unwrap_or("").to_ascii_uppercase();
    let rest = parts.next().unwrap_or("").trim();
    if let Some(v) = overrides
        .iter()
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(trimmed))
        .or_else(|| {
            overrides
                .iter()
                .find(|(k, _)| k.trim().eq_ignore_ascii_case(&keyword))
        })
        .map(|(_, v)| v)
    {
        return Some(v.clone());
    }
    match keyword.as_str() {
        "SEQ" => evaluate_seq_instruction(rest, &mut ctx.seq_counters),
        "AUTONUM" | "AUTONUMLGL" | "AUTONUMOUT" => {
            ctx.autonum += 1;
            Some(format!("{}.", ctx.autonum))
        }
        "REF" => {
            let args = tokenize_field_args(rest)?;
            let bm = args.into_iter().find(|t| !t.starts_with('\\'))?;
            ctx.bookmarks.get(&bm).cloned()
        }
        "STYLEREF" => {
            let args = tokenize_field_args(rest)?;
            let style = args.into_iter().find(|t| !t.starts_with('\\'))?;
            if let Some(txt) = ctx.style_texts.get(&style) {
                return Some(txt.clone());
            }
            if matches!(
                style.trim(),
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"
            ) {
                let heading_key = format!("Heading{}", style.trim());
                return ctx.style_texts.get(&heading_key).cloned();
            }
            None
        }
        _ => None,
    }
}

fn evaluate_seq_instruction(
    rest: &str,
    seq_counters: &mut BTreeMap<String, usize>,
) -> Option<String> {
    let args = tokenize_field_args(rest)?;
    let ident = first_seq_identifier(&args)?.to_ascii_uppercase();
    let mut reset_to = None;
    let mut repeat_current = false;
    let mut hide = false;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].to_ascii_lowercase().as_str() {
            "\\r" => {
                if let Some(v) = args.get(i + 1).and_then(|s| s.trim().parse::<usize>().ok()) {
                    reset_to = Some(v);
                }
                i += 2;
            }
            "\\c" => {
                repeat_current = true;
                i += 1;
            }
            "\\h" => {
                hide = true;
                i += 1;
            }
            "\\s" | "\\*" | "\\#" => i += 2,
            _ => i += 1,
        }
    }
    let count = seq_counters.entry(ident).or_insert(0);
    if let Some(r) = reset_to {
        *count = r;
    } else if !repeat_current {
        *count += 1;
    } else if *count == 0 {
        *count = 1;
    }
    if hide {
        Some(String::new())
    } else {
        Some(count.to_string())
    }
}

fn first_seq_identifier(args: &[String]) -> Option<&str> {
    let mut i = 0usize;
    while i < args.len() {
        let tok = args[i].as_str();
        if tok.starts_with('\\') {
            if matches!(
                tok.to_ascii_lowercase().as_str(),
                "\\r" | "\\s" | "\\*" | "\\#"
            ) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        return Some(tok);
    }
    None
}

fn refresh_inline_container(
    elem: &Arc<OoxmlElement>,
    overrides: &BTreeMap<String, String>,
    ctx: &mut FieldEvalContext,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    dirty: &mut Vec<NodeId>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let mut cur_children = elem.children.to_vec();
    let mut changed = false;

    let mut i = 0usize;
    while i < cur_children.len() {
        let Some(ce) = cur_children[i].as_element().cloned() else {
            i += 1;
            continue;
        };
        if ce.kind == NodeKind::FldSimple {
            if let Some(instr) = ce.wml_attr("instr")
                && let Some(val) = evaluate_field_instruction(instr, overrides, ctx)
            {
                let rpr = extract_fld_simple_rpr(&ce).cloned();
                let next_ch = if val.is_empty() {
                    Vec::new()
                } else {
                    vec![build_result_run(&val, rpr.as_ref(), builder, alloc)]
                };
                cur_children[i] = OoxmlNode::Element(ce.with_children(next_ch));
                changed = true;
            }
            i += 1;
            continue;
        }
        if is_run_like(&ce)
            && let Some((_, fc_id, "begin")) = find_first_fld_char_in_run(&ce)
        {
            let normalized = normalize_field_runs_if_packed(&cur_children, fc_id, builder, alloc);
            if let Ok(span) = find_complex_field_span(&normalized, fc_id) {
                if let Some(val) = evaluate_field_instruction(&span.instruction, overrides, ctx) {
                    let (updated_children, _) = replace_complex_field_result_in_children(
                        &normalized,
                        fc_id,
                        &val,
                        builder,
                        alloc,
                    )?;
                    cur_children = updated_children;
                    changed = true;
                    i = find_complex_field_span(&cur_children, fc_id)
                        .map_or(i + 1, |new_span| new_span.end_run_idx + 1);
                    continue;
                }
                i = span.end_run_idx + 1;
                cur_children = normalized;
                continue;
            }
        }
        if matches!(
            ce.kind,
            NodeKind::Hyperlink | NodeKind::ContentControl | NodeKind::ContentControlContent
        ) || (ce.kind == NodeKind::Generic
            && matches!(
                ce.local_name.as_ref(),
                "smartTag" | "dir" | "bdo" | "customXml" | "sdt" | "sdtContent"
            ))
        {
            if subtree_has_locked_sdt(&ce) || subtree_has_revision_markup(&ce) {
                i += 1;
                continue;
            }
            let updated_sub = refresh_inline_container(&ce, overrides, ctx, builder, alloc, dirty)?;
            if !Arc::ptr_eq(&updated_sub, &ce) {
                cur_children[i] = OoxmlNode::Element(updated_sub);
                changed = true;
            }
        }
        i += 1;
    }

    if changed {
        if !dirty.contains(&elem.id) {
            dirty.push(elem.id);
        }
        Ok(elem.with_children(cur_children))
    } else {
        Ok(Arc::clone(elem))
    }
}

fn refresh_tree_walk(
    elem: &Arc<OoxmlElement>,
    overrides: &BTreeMap<String, String>,
    ctx: &mut FieldEvalContext,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    dirty: &mut Vec<NodeId>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if elem.kind.is_content_revision_kind()
        || ((elem.kind == NodeKind::ContentControl || elem.is_wml("sdt"))
            && subtree_has_locked_sdt(elem))
    {
        return Ok(Arc::clone(elem));
    }
    if elem.kind == NodeKind::Paragraph {
        if subtree_has_revision_markup(elem) {
            return Ok(Arc::clone(elem));
        }
        return refresh_inline_container(elem, overrides, ctx, builder, alloc, dirty);
    }
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        let updated = refresh_tree_walk(ce, overrides, ctx, builder, alloc, dirty)?;
        if !Arc::ptr_eq(&updated, ce) {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(updated));
    }
    if changed {
        Ok(elem.with_children(next_children))
    } else {
        Ok(Arc::clone(elem))
    }
}

fn apply_refresh_field_results(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    overrides: &BTreeMap<String, String>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    for (k, v) in overrides {
        validate_non_empty_xml("field override key", k)?;
        validate_inline_text_value("field override value", v)?;
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let builder = WmlBuilder::for_part(&part);
    let mut ctx = build_eval_context(&part);
    let mut dirty = Vec::new();
    let next_root =
        refresh_tree_walk(&part.root, overrides, &mut ctx, &builder, alloc, &mut dirty)?;
    if Arc::ptr_eq(&next_root, &part.root) {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }
    let updated_part = OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: next_root,
    };
    commit_part_to_package(pkg, index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: dirty,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn allocate_unique_sdt_id(part: &OoxmlPart) -> i32 {
    let mut used = HashSet::new();
    let mut max_id = 0i32;

    fn scan(elem: &OoxmlElement, used: &mut HashSet<i32>, max_id: &mut i32) {
        if elem.kind == NodeKind::ContentControlProperties {
            for child in &elem.children {
                if let Some(ce) = child.as_element()
                    && ce.is_wml("id")
                    && let Some(val) = ce.wml_attr("val")
                    && let Some(id) = parse_i32_bytes(val.as_bytes())
                {
                    used.insert(id);
                    if id > *max_id {
                        *max_id = id;
                    }
                }
            }
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                scan(ce, used, max_id);
            }
        }
    }

    scan(&part.root, &mut used, &mut max_id);
    let mut candidate = max_id.saturating_add(1).max(1);
    while used.contains(&candidate) {
        candidate = candidate.saturating_add(1);
    }
    candidate
}

fn validate_toc_entries(entries: &[TocEntry]) -> Result<(), StoreRejection> {
    for entry in entries {
        if entry.level == 0 || entry.level > 9 {
            return Err(StoreRejection::InvalidArgs(format!(
                "TOC entry level {} must be in 1..=9",
                entry.level
            )));
        }
        validate_non_empty_xml("TOC entry title", &entry.title)?;
        validate_inline_plain_text("TOC entry title", &entry.title)?;
        validate_non_empty_xml("TOC entry page_number", &entry.page_number)?;
        validate_inline_plain_text("TOC entry page_number", &entry.page_number)?;
        if let Some(ref bm) = entry.bookmark {
            validate_non_empty_xml("TOC entry bookmark", bm)?;
            validate_inline_plain_text("TOC entry bookmark", bm)?;
        }
    }
    Ok(())
}

fn build_toc_entry_nodes(
    entry: &TocEntry,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let title_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(builder.text_elem(alloc, &entry.title))],
    ));
    let tab_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Tab,
            "tab",
            Vec::new(),
            Vec::new(),
        ))],
    ));
    let page_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(
            builder.text_elem(alloc, &entry.page_number),
        )],
    ));
    let items = vec![title_run, tab_run, page_run];
    if let Some(ref bm) = entry.bookmark {
        let link = builder.elem(
            alloc.alloc(),
            NodeKind::Hyperlink,
            "hyperlink",
            vec![builder.attr("anchor", bm.as_str())],
            items,
        );
        vec![OoxmlNode::Element(link)]
    } else {
        items
    }
}

fn is_tof_instruction(toc_instr: &str) -> bool {
    let trimmed = toc_instr.trim();
    let mut split = trimmed.splitn(2, char::is_whitespace);
    let Some(kw) = split.next() else {
        return false;
    };
    if !kw.eq_ignore_ascii_case("TOC") {
        return false;
    }
    let Some(args) = tokenize_field_args(split.next().unwrap_or("")) else {
        return false;
    };
    args.iter()
        .any(|t| t.eq_ignore_ascii_case("\\c") || t.eq_ignore_ascii_case("\\a"))
}

fn build_toc_content_paragraphs(
    toc_instr: &str,
    entries: &[TocEntry],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let is_tof = is_tof_instruction(toc_instr);
    let (_, begin_run) = fld_char_run("begin", builder, alloc);
    let instr_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(wml_instr_text_elem(
            builder,
            alloc,
            &format!(" {} ", toc_instr.trim()),
        ))],
    ));
    let (_, sep_run) = fld_char_run("separate", builder, alloc);
    let (_, end_run) = fld_char_run("end", builder, alloc);

    if entries.is_empty() {
        let p = builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            vec![begin_run, instr_run, sep_run, end_run],
        );
        return vec![OoxmlNode::Element(p)];
    }

    let total = entries.len();
    let mut paragraphs = Vec::with_capacity(total);
    for (idx, entry) in entries.iter().enumerate() {
        let style_val = if is_tof {
            "TableOfFigures".to_owned()
        } else {
            format!("TOC{}", entry.level)
        };
        let pstyle = builder.generic_wml(
            alloc.alloc(),
            "pStyle",
            vec![builder.attr("val", style_val)],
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
        if idx == 0 {
            children.push(begin_run.clone());
            children.push(instr_run.clone());
            children.push(sep_run.clone());
        }
        children.extend(build_toc_entry_nodes(entry, builder, alloc));
        if idx + 1 == total {
            children.push(end_run.clone());
        }
        let para = builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            children,
        );
        paragraphs.push(OoxmlNode::Element(para));
    }
    paragraphs
}

struct InsertTocArgs<'a> {
    anchor_block_id: NodeId,
    insert_after: bool,
    heading_max_level: u8,
    entries: &'a [TocEntry],
}

fn resolve_block_insertion(
    part: &OoxmlPart,
    index: &PartIndex,
    anchor_block_id: NodeId,
    insert_after: bool,
    op_label: &str,
) -> Result<(NodeId, Arc<OoxmlElement>, usize), StoreRejection> {
    let anchor =
        find_element_indexed(part, index, anchor_block_id).ok_or(StoreRejection::NodeNotFound)?;
    if !matches!(
        anchor.kind,
        NodeKind::Paragraph | NodeKind::Table | NodeKind::ContentControl
    ) {
        return Err(StoreRejection::InvalidOperation(format!(
            "{op_label} anchor must be a paragraph, table, or content control"
        )));
    }
    if has_revision_ancestor(part, index, anchor_block_id) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(part, index, anchor_block_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let loc = index
        .location(anchor_block_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let parent = find_element_indexed(part, index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if !is_valid_block_container(&parent) {
        return Err(StoreRejection::InvalidOperation(format!(
            "{op_label} requires anchor inside a block container"
        )));
    }
    let insert_pos = if insert_after {
        loc.child_index + 1
    } else {
        loc.child_index
    };
    Ok((parent_id, parent, insert_pos))
}

fn build_toc_sdt_element(
    part: &OoxmlPart,
    gallery: &str,
    toc_instr: &str,
    entries: &[TocEntry],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Arc<OoxmlElement>) {
    let sdt_num_id = allocate_unique_sdt_id(part);
    let doc_part_gallery = builder.generic_wml(
        alloc.alloc(),
        "docPartGallery",
        vec![builder.attr("val", gallery)],
        Vec::new(),
    );
    let doc_part_unique =
        builder.generic_wml(alloc.alloc(), "docPartUnique", Vec::new(), Vec::new());
    let doc_part_obj = builder.generic_wml(
        alloc.alloc(),
        "docPartObj",
        Vec::new(),
        vec![
            OoxmlNode::Element(doc_part_gallery),
            OoxmlNode::Element(doc_part_unique),
        ],
    );
    let id_elem = builder.generic_wml(
        alloc.alloc(),
        "id",
        vec![builder.attr("val", sdt_num_id.to_string())],
        Vec::new(),
    );
    let sdt_pr = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlProperties,
        "sdtPr",
        Vec::new(),
        vec![
            OoxmlNode::Element(id_elem),
            OoxmlNode::Element(doc_part_obj),
        ],
    );
    let paras = build_toc_content_paragraphs(toc_instr, entries, builder, alloc);
    let sdt_content = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlContent,
        "sdtContent",
        Vec::new(),
        paras,
    );
    let sdt_id = alloc.alloc();
    let sdt = builder.elem(
        sdt_id,
        NodeKind::ContentControl,
        "sdt",
        Vec::new(),
        vec![OoxmlNode::Element(sdt_pr), OoxmlNode::Element(sdt_content)],
    );
    (sdt_id, sdt)
}

fn apply_insert_toc(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &InsertTocArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if args.heading_max_level == 0 || args.heading_max_level > 9 {
        return Err(StoreRejection::InvalidArgs(format!(
            "heading_max_level {} must be in 1..=9",
            args.heading_max_level
        )));
    }
    validate_toc_entries(args.entries)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (parent_id, parent, insert_pos) = resolve_block_insertion(
        &part,
        index,
        args.anchor_block_id,
        args.insert_after,
        "InsertToc",
    )?;
    let builder = WmlBuilder::for_part(&part);
    let toc_instr = format!(r#"TOC \o "1-{}" \h \z \u"#, args.heading_max_level);
    let (sdt_id, sdt) = build_toc_sdt_element(
        &part,
        "Table of Contents",
        &toc_instr,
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

fn validate_caption_label(kind: &str, label: &str) -> Result<String, StoreRejection> {
    validate_non_empty_xml(kind, label)?;
    validate_inline_plain_text(kind, label)?;
    let trimmed = label.trim();
    if trimmed.is_empty() || trimmed.contains(['"', '\\']) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{kind} cannot be empty or contain quotes/backslashes"
        )));
    }
    Ok(trimmed.to_owned())
}

fn count_existing_seq_before(elem: &OoxmlElement, target_label: &str, count: &mut usize) {
    if elem.kind == NodeKind::FldSimple
        && let Some(instr) = elem.wml_attr("instr")
    {
        let mut parts = instr.trim().splitn(2, char::is_whitespace);
        if parts
            .next()
            .is_some_and(|kw| kw.eq_ignore_ascii_case("SEQ"))
            && let Some(args) = tokenize_field_args(parts.next().unwrap_or(""))
            && let Some(id) = first_seq_identifier(&args)
            && id.eq_ignore_ascii_case(target_label)
        {
            *count += 1;
        }
        return;
    }
    if elem.kind == NodeKind::InstrText || elem.is_wml("instrText") {
        let mut s = String::new();
        for c in &elem.children {
            if let Some(t) = c.as_text() {
                s.push_str(&t.value);
            }
        }
        let mut parts = s.trim().splitn(2, char::is_whitespace);
        if parts
            .next()
            .is_some_and(|kw| kw.eq_ignore_ascii_case("SEQ"))
            && let Some(args) = tokenize_field_args(parts.next().unwrap_or(""))
            && let Some(id) = first_seq_identifier(&args)
            && id.eq_ignore_ascii_case(target_label)
        {
            *count += 1;
        }
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            count_existing_seq_before(ce, target_label, count);
        }
    }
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

fn build_fld_simple(
    instr: &str,
    cached_text: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let text_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(builder.text_elem(alloc, cached_text))],
    ));
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::FldSimple,
        "fldSimple",
        vec![builder.attr("instr", instr)],
        vec![text_run],
    ))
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

fn find_body_insertion_tail(
    part: &OoxmlPart,
    index: &PartIndex,
) -> Result<(NodeId, Arc<OoxmlElement>, usize), StoreRejection> {
    let body = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body)
        .ok_or_else(|| StoreRejection::InvalidOperation("document is missing <w:body>".to_owned()))?
        .clone();
    if has_revision_ancestor(part, index, body.id) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let pos = body
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.is_wml("sectPr")))
        .unwrap_or(body.children.len());
    Ok((body.id, body, pos))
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

fn find_field_instruction_by_kw(elem: &OoxmlElement, kw_upper: &str) -> Option<String> {
    if elem.kind == NodeKind::InstrText || elem.is_wml("instrText") {
        let mut s = String::new();
        for c in &elem.children {
            if let Some(t) = c.as_text() {
                s.push_str(&t.value);
            }
        }
        if s.split_whitespace()
            .next()
            .is_some_and(|kw| kw.eq_ignore_ascii_case(kw_upper))
        {
            return Some(s.trim().to_owned());
        }
    }
    if elem.kind == NodeKind::FldSimple
        && let Some(instr) = elem.wml_attr("instr")
        && instr
            .split_whitespace()
            .next()
            .is_some_and(|kw| kw.eq_ignore_ascii_case(kw_upper))
    {
        return Some(instr.trim().to_owned());
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_field_instruction_by_kw(ce, kw_upper)
        {
            return Some(found);
        }
    }
    None
}

fn find_toc_instruction(elem: &OoxmlElement) -> Option<String> {
    find_field_instruction_by_kw(elem, "TOC")
}

fn find_index_instruction(elem: &OoxmlElement) -> Option<String> {
    find_field_instruction_by_kw(elem, "INDEX")
}

fn has_doc_part_gallery(sdt: &OoxmlElement, galleries: &[&str]) -> bool {
    let Some(pr) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlProperties || e.is_wml("sdtPr"))
    else {
        return false;
    };
    for child in &pr.children {
        if let Some(ce) = child.as_element()
            && ce.is_wml("docPartObj")
            && ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|g| {
                    g.is_wml("docPartGallery")
                        && g.wml_attr("val").is_some_and(|v| galleries.contains(&v))
                })
        {
            return true;
        }
    }
    false
}

fn is_toc_sdt(sdt: &OoxmlElement) -> bool {
    if sdt.kind != NodeKind::ContentControl {
        return false;
    }
    has_doc_part_gallery(sdt, &["Table of Contents", "Table of Figures"])
        || find_toc_instruction(sdt).is_some()
}

fn is_index_sdt(sdt: &OoxmlElement) -> bool {
    if sdt.kind != NodeKind::ContentControl {
        return false;
    }
    has_doc_part_gallery(sdt, &["Index"]) || find_index_instruction(sdt).is_some()
}

pub(crate) fn sdt_is_locked(sdt: &OoxmlElement, check_wrapper: bool, check_content: bool) -> bool {
    let Some(pr) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlProperties || e.is_wml("sdtPr"))
    else {
        return false;
    };
    let mut wrapper = false;
    let mut content = false;
    let mut bound = false;
    for child in &pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::ContentControlDataBinding || ce.is_wml("dataBinding") {
            bound = true;
        } else if ce.is_wml("lock")
            && let Some(val) = ce.wml_attr("val")
        {
            match val {
                "sdtLocked" => wrapper = true,
                "contentLocked" => content = true,
                "sdtContentLocked" => {
                    wrapper = true;
                    content = true;
                }
                _ => {}
            }
        }
    }
    (check_wrapper && wrapper) || (check_content && (content || bound))
}

fn require_editable_toc_sdt<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    toc_id: NodeId,
    check_wrapper: bool,
) -> Result<&'a Arc<OoxmlElement>, StoreRejection> {
    let sdt = find_element_indexed(part, index, toc_id).ok_or(StoreRejection::NodeNotFound)?;
    if !is_toc_sdt(sdt) {
        return Err(StoreRejection::InvalidOperation(
            "target content control is not a Table of Contents".to_owned(),
        ));
    }
    if has_revision_ancestor(part, index, toc_id) || subtree_has_revision_markup(sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(part, index, toc_id);
    if anc.content_locked
        || anc.data_bound
        || (check_wrapper && anc.wrapper_locked)
        || sdt_is_locked(sdt, check_wrapper, true)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(sdt)
}

/// Returns `true` when `toc_id` in `part_id` can be replaced without lock, revision, or `Forms` rejection.
#[must_use]
pub fn is_toc_sdt_updatable(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    toc_id: NodeId,
) -> bool {
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    let Ok(sdt) = require_editable_toc_sdt(part, index, toc_id, false) else {
        return false;
    };
    let Some(content_idx) = sdt_content_index(sdt) else {
        return false;
    };
    let Some(content) = sdt.children[content_idx].as_element() else {
        return false;
    };
    !subtree_has_locked_sdt(content) && !is_paragraph_forms_protected(pkg, part_id, index, toc_id)
}

fn apply_replace_toc_result(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    toc_id: NodeId,
    entries: &[TocEntry],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_toc_entries(entries)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = require_editable_toc_sdt(&part, index, toc_id, false)?.clone();
    let content_idx = sdt_content_index(&sdt).ok_or_else(|| {
        StoreRejection::InvalidOperation("TOC SDT is missing sdtContent".to_owned())
    })?;
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_locked_sdt(content) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let instr = find_toc_instruction(&sdt).unwrap_or_else(|| DEFAULT_TOC_INSTR.to_owned());
    let builder = WmlBuilder::for_part(&part);
    let next_paras = build_toc_content_paragraphs(&instr, entries, &builder, alloc);
    let updated_content = content.with_children(next_paras);

    let mut deleted = Vec::new();
    collect_subtree_ids(content, &mut deleted);

    let mut next_sdt_children = sdt.children.to_vec();
    next_sdt_children[content_idx] = OoxmlNode::Element(updated_content);
    let updated_sdt = sdt.with_children(next_sdt_children);
    let updated_part = replace_element_in_part(&part, index, toc_id, updated_sdt)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![toc_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_remove_toc(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    toc_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = require_editable_toc_sdt(&part, index, toc_id, true)?.clone();
    if let Some(idx) = sdt_content_index(&sdt)
        && let Some(content) = sdt.children[idx].as_element()
        && subtree_has_locked_sdt(content)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    let loc = index.location(toc_id).ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let doomed = check_block_subtree_removable(&part, index, &sdt, parent_id, loc.story_root)?;

    let parent = find_element_indexed(&part, index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut next_children = parent.children.to_vec();
    next_children.remove(loc.child_index);
    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: Vec::new(),
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}

fn escape_field_quoted_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '"') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn escape_xe_level_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '"' | ':') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn build_tc_instruction(
    text: &str,
    level: u8,
    identifier: Option<&str>,
) -> Result<String, StoreRejection> {
    if !(1..=9).contains(&level) {
        return Err(StoreRejection::InvalidArgs(format!(
            "TC entry level {level} must be in 1..=9"
        )));
    }
    validate_non_empty_xml("TC entry text", text)?;
    validate_inline_plain_text("TC entry text", text)?;
    if text.trim().is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "TC entry text cannot be blank".to_owned(),
        ));
    }
    let mut instr = format!(r#"TC "{}" \l {level}"#, escape_field_quoted_arg(text));
    if let Some(id) = identifier {
        let clean = validate_caption_label("TC identifier", id)?;
        instr.push_str(&format!(r#" \f "{clean}""#));
    }
    Ok(instr)
}

fn build_xe_instruction(spec: &IndexEntrySpec) -> Result<String, StoreRejection> {
    validate_non_empty_xml("XE main_entry", &spec.main_entry)?;
    validate_inline_plain_text("XE main_entry", &spec.main_entry)?;
    if spec.main_entry.trim().is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "XE main_entry cannot be blank".to_owned(),
        ));
    }
    let mut full_entry = escape_xe_level_text(spec.main_entry.trim());
    if let Some(ref sub) = spec.sub_entry {
        validate_non_empty_xml("XE sub_entry", sub)?;
        validate_inline_plain_text("XE sub_entry", sub)?;
        if sub.trim().is_empty() {
            return Err(StoreRejection::InvalidArgs(
                "XE sub_entry cannot be blank".to_owned(),
            ));
        }
        full_entry.push(':');
        full_entry.push_str(&escape_xe_level_text(sub.trim()));
    }
    let mut instr = format!(r#"XE "{full_entry}""#);
    if let Some(ref xref) = spec.cross_ref {
        validate_non_empty_xml("XE cross_ref", xref)?;
        validate_inline_plain_text("XE cross_ref", xref)?;
        if xref.trim().is_empty() {
            return Err(StoreRejection::InvalidArgs(
                "XE cross_ref cannot be blank".to_owned(),
            ));
        }
        instr.push_str(&format!(
            r#" \t "{}""#,
            escape_field_quoted_arg(xref.trim())
        ));
    }
    if let Some(ref bm) = spec.range_bookmark {
        let clean_bm = validate_caption_label("XE range_bookmark", bm)?;
        instr.push_str(&format!(r#" \r "{clean_bm}""#));
    }
    if spec.bold {
        instr.push_str(r" \b");
    }
    if spec.italic {
        instr.push_str(r" \i");
    }
    Ok(instr)
}

fn apply_insert_tc_entry(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &(NodeId, usize, &str, u8, Option<&str>),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (paragraph_id, offset, text, level, identifier) = *args;
    let instr = build_tc_instruction(text, level, identifier)?;
    insert_complex_field_at(
        pkg,
        index,
        target_part,
        &ComplexFieldInsertArgs {
            paragraph_id,
            offset,
            instruction: &instr,
            result: None,
        },
        alloc,
    )
}

fn apply_insert_xe_entry(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    spec: &IndexEntrySpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let instr = build_xe_instruction(spec)?;
    insert_complex_field_at(
        pkg,
        index,
        target_part,
        &ComplexFieldInsertArgs {
            paragraph_id,
            offset,
            instruction: &instr,
            result: None,
        },
        alloc,
    )
}

fn validate_index_paragraphs(paragraphs: &[CompiledIndexParagraph]) -> Result<(), StoreRejection> {
    for p in paragraphs {
        validate_non_empty_xml("index style_id", &p.style_id)?;
        validate_inline_plain_text("index style_id", &p.style_id)?;
        validate_inline_plain_text("index paragraph text", &p.text)?;
    }
    Ok(())
}

fn build_index_content_paragraphs(
    index_instr: &str,
    paragraphs_in: &[CompiledIndexParagraph],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let (_, begin_run) = fld_char_run("begin", builder, alloc);
    let instr_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(wml_instr_text_elem(
            builder,
            alloc,
            &format!(" {} ", index_instr.trim()),
        ))],
    ));
    let (_, sep_run) = fld_char_run("separate", builder, alloc);
    let (_, end_run) = fld_char_run("end", builder, alloc);

    if paragraphs_in.is_empty() {
        let p = builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            vec![begin_run, instr_run, sep_run, end_run],
        );
        return vec![OoxmlNode::Element(p)];
    }

    let total = paragraphs_in.len();
    let mut paragraphs = Vec::with_capacity(total);
    for (idx, entry) in paragraphs_in.iter().enumerate() {
        let pstyle = builder.generic_wml(
            alloc.alloc(),
            "pStyle",
            vec![builder.attr("val", entry.style_id.as_str())],
            Vec::new(),
        );
        let ppr = builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            vec![OoxmlNode::Element(pstyle)],
        );
        let mut children = Vec::with_capacity(6);
        children.push(OoxmlNode::Element(ppr));
        if idx == 0 {
            children.push(begin_run.clone());
            children.push(instr_run.clone());
            children.push(sep_run.clone());
        }
        let text_run = OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            vec![OoxmlNode::Element(builder.text_elem(alloc, &entry.text))],
        ));
        children.push(text_run);
        if idx + 1 == total {
            children.push(end_run.clone());
        }
        let para = builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            children,
        );
        paragraphs.push(OoxmlNode::Element(para));
    }
    paragraphs
}

fn build_index_sdt_element(
    part: &OoxmlPart,
    index_instr: &str,
    paragraphs: &[CompiledIndexParagraph],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Arc<OoxmlElement>) {
    let sdt_num_id = allocate_unique_sdt_id(part);
    let doc_part_gallery = builder.generic_wml(
        alloc.alloc(),
        "docPartGallery",
        vec![builder.attr("val", "Index")],
        Vec::new(),
    );
    let doc_part_unique =
        builder.generic_wml(alloc.alloc(), "docPartUnique", Vec::new(), Vec::new());
    let doc_part_obj = builder.generic_wml(
        alloc.alloc(),
        "docPartObj",
        Vec::new(),
        vec![
            OoxmlNode::Element(doc_part_gallery),
            OoxmlNode::Element(doc_part_unique),
        ],
    );
    let id_elem = builder.generic_wml(
        alloc.alloc(),
        "id",
        vec![builder.attr("val", sdt_num_id.to_string())],
        Vec::new(),
    );
    let sdt_pr = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlProperties,
        "sdtPr",
        Vec::new(),
        vec![
            OoxmlNode::Element(id_elem),
            OoxmlNode::Element(doc_part_obj),
        ],
    );
    let paras = build_index_content_paragraphs(index_instr, paragraphs, builder, alloc);
    let sdt_content = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlContent,
        "sdtContent",
        Vec::new(),
        paras,
    );
    let sdt_id = alloc.alloc();
    let sdt = builder.elem(
        sdt_id,
        NodeKind::ContentControl,
        "sdt",
        Vec::new(),
        vec![OoxmlNode::Element(sdt_pr), OoxmlNode::Element(sdt_content)],
    );
    (sdt_id, sdt)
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

fn apply_insert_index(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &InsertIndexArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if !(1..=4).contains(&args.columns) {
        return Err(StoreRejection::InvalidArgs(format!(
            "index columns {} must be in 1..=4",
            args.columns
        )));
    }
    let clean_entry_type = match args.entry_type {
        Some(et) => {
            validate_non_empty_xml("index entry_type", et)?;
            validate_inline_plain_text("index entry_type", et)?;
            let trimmed = et.trim();
            if trimmed.is_empty() || trimmed.starts_with('\\') {
                return Err(StoreRejection::InvalidArgs(
                    "index entry_type cannot be blank or start with `\\`".to_owned(),
                ));
            }
            Some(trimmed)
        }
        None => None,
    };
    if let Some(sep) = args.separator {
        validate_inline_plain_text("index separator", sep)?;
    }
    validate_index_paragraphs(args.paragraphs)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (parent_id, parent, insert_pos) = match args.insert_after_paragraph_id {
        Some(anchor_id) => resolve_block_insertion(&part, index, anchor_id, true, "InsertIndex")?,
        None => find_body_insertion_tail(&part, index)?,
    };

    let mut instr = format!(r#"INDEX \c "{}""#, args.columns);
    if args.heading_letter {
        instr.push_str(r#" \h "A""#);
    }
    if args.run_in {
        instr.push_str(r" \r");
    }
    if let Some(et) = clean_entry_type {
        instr.push_str(&format!(r#" \f "{}""#, escape_field_quoted_arg(et)));
    }
    if let Some(sep) = args.separator
        && sep != ", "
    {
        instr.push_str(&format!(r#" \e "{}""#, escape_field_quoted_arg(sep)));
    }
    let builder = WmlBuilder::for_part(&part);
    let (sdt_id, sdt) = build_index_sdt_element(&part, &instr, args.paragraphs, &builder, alloc);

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

fn require_editable_index_sdt<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    index_id: NodeId,
    check_wrapper: bool,
) -> Result<&'a Arc<OoxmlElement>, StoreRejection> {
    let sdt = find_element_indexed(part, index, index_id).ok_or(StoreRejection::NodeNotFound)?;
    if !is_index_sdt(sdt) {
        return Err(StoreRejection::InvalidOperation(
            "target content control is not an Index".to_owned(),
        ));
    }
    if has_revision_ancestor(part, index, index_id) || subtree_has_revision_markup(sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(part, index, index_id);
    if anc.content_locked
        || anc.data_bound
        || (check_wrapper && anc.wrapper_locked)
        || sdt_is_locked(sdt, check_wrapper, true)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(sdt)
}

/// Returns `true` when `index_id` in `part_id` can be replaced without lock, revision, or `Forms` rejection.
#[must_use]
pub fn is_index_sdt_updatable(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    index_id: NodeId,
) -> bool {
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    let Ok(sdt) = require_editable_index_sdt(part, index, index_id, false) else {
        return false;
    };
    let Some(content_idx) = sdt_content_index(sdt) else {
        return false;
    };
    let Some(content) = sdt.children[content_idx].as_element() else {
        return false;
    };
    !subtree_has_locked_sdt(content) && !is_paragraph_forms_protected(pkg, part_id, index, index_id)
}

fn apply_replace_index_result(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    index_id: NodeId,
    paragraphs: &[CompiledIndexParagraph],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_index_paragraphs(paragraphs)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = require_editable_index_sdt(&part, index, index_id, false)?.clone();
    let content_idx = sdt_content_index(&sdt).ok_or_else(|| {
        StoreRejection::InvalidOperation("Index SDT is missing sdtContent".to_owned())
    })?;
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_locked_sdt(content) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let instr = find_index_instruction(&sdt).unwrap_or_else(|| r#"INDEX \c "2" \h "A""#.to_owned());
    let builder = WmlBuilder::for_part(&part);
    let next_paras = build_index_content_paragraphs(&instr, paragraphs, &builder, alloc);
    let updated_content = content.with_children(next_paras);

    let mut deleted = Vec::new();
    collect_subtree_ids(content, &mut deleted);

    let mut next_sdt_children = sdt.children.to_vec();
    next_sdt_children[content_idx] = OoxmlNode::Element(updated_content);
    let updated_sdt = sdt.with_children(next_sdt_children);
    let updated_part = replace_element_in_part(&part, index, index_id, updated_sdt)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![index_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_remove_index(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    index_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = require_editable_index_sdt(&part, index, index_id, true)?.clone();
    if let Some(idx) = sdt_content_index(&sdt)
        && let Some(content) = sdt.children[idx].as_element()
        && subtree_has_locked_sdt(content)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    let loc = index
        .location(index_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let doomed = check_block_subtree_removable(&part, index, &sdt, parent_id, loc.story_root)?;

    let parent = find_element_indexed(&part, index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut next_children = parent.children.to_vec();
    next_children.remove(loc.child_index);
    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: Vec::new(),
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}

fn validate_citation_tag(tag: &str) -> Result<(), StoreRejection> {
    if tag.is_empty()
        || tag.len() > 64
        || !is_valid_xml_text(tag)
        || !tag
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
    {
        return Err(StoreRejection::InvalidArgs(
            "citation tag must be 1..=64 printable ASCII chars without quotes or backslashes"
                .to_owned(),
        ));
    }
    Ok(())
}

fn is_deleted_revision_elem(elem: &OoxmlElement) -> bool {
    elem.is_wml("del")
        || elem.is_wml("moveFrom")
        || matches!(
            elem.kind,
            NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
        )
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

fn collect_existing_citation_tags_in_elem(elem: &OoxmlElement, tags: &mut Vec<String>) {
    if is_deleted_revision_elem(elem) {
        return;
    }
    if elem.kind == NodeKind::Paragraph {
        let mut scanner = CitationTagScanner::default();
        scanner.step(elem, tags);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_existing_citation_tags_in_elem(ce, tags);
        }
    }
}

fn collect_existing_citation_tags_in_package(
    pkg: &OoxmlPackage,
    target_part: &PartId,
    tags: &mut Vec<String>,
) {
    let mut visited = BTreeSet::new();
    let main_id = pkg.main_part_id();
    if visited.insert(main_id.clone()) {
        collect_existing_citation_tags_in_elem(&pkg.main_part().root, tags);
    }
    for rel_type in [
        REL_TYPE_FOOTNOTES,
        REL_TYPE_ENDNOTES,
        REL_TYPE_HEADER,
        REL_TYPE_FOOTER,
    ] {
        for rel in pkg.relationships().for_owner(Some(main_id)) {
            if rel.rel_type.as_str() == rel_type
                && let Ok(pid) = resolve_internal_target(Some(main_id), &rel.raw_target)
                && visited.insert(pid.clone())
                && let Some(part) = pkg.part(&pid)
            {
                collect_existing_citation_tags_in_elem(&part.root, tags);
            }
        }
    }
    if visited.insert(target_part.clone())
        && let Some(part) = pkg.part(target_part)
    {
        collect_existing_citation_tags_in_elem(&part.root, tags);
    }
}

fn record_citation_tag_from_instr(instr: &str, tags: &mut Vec<String>) {
    if let Some(tag) = extract_citation_tag(instr)
        && !tags.contains(&tag)
    {
        tags.push(tag);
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

fn apply_insert_citation(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &InsertCitationArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_citation_tag(args.tag)?;
    let clean_pages = match args.pages {
        Some(p) => {
            validate_inline_plain_text("citation pages", p)?;
            let trimmed = p.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        }
        None => None,
    };

    let bib_store = read_bibliography_from_package(pkg);
    let source = bib_store.sources.get(args.tag).ok_or_else(|| {
        StoreRejection::InvalidArgs(format!("unknown bibliography source tag `{}`", args.tag))
    })?;

    if pkg.part(target_part).is_none() {
        return Err(StoreRejection::NodeNotFound);
    }
    let ieee_index = if bib_store.selected_style == CitationStyle::Ieee {
        let mut seen = Vec::new();
        collect_existing_citation_tags_in_package(pkg, target_part, &mut seen);
        let mut count = 0usize;
        let mut found = None;
        for t in seen
            .iter()
            .filter(|t| bib_store.sources.contains_key(t.as_str()))
        {
            if t == args.tag {
                found = Some(count + 1);
                break;
            }
            count += 1;
        }
        Some(found.unwrap_or(count + 1))
    } else {
        None
    };

    let display = format_inline_citation(
        source,
        bib_store.selected_style,
        ieee_index,
        clean_pages,
        args.suppress_author,
        args.suppress_year,
        args.suppress_title,
    );

    let mut instr = format!("CITATION {} \\l 1033", args.tag);
    if let Some(p) = clean_pages {
        instr.push_str(&format!(r#" \p "{}""#, escape_field_quoted_arg(p)));
    }
    if args.suppress_author {
        instr.push_str(r" \n");
    }
    if args.suppress_year {
        instr.push_str(r" \y");
    }
    if args.suppress_title {
        instr.push_str(r" \t");
    }

    insert_complex_field_at(
        pkg,
        index,
        target_part,
        &ComplexFieldInsertArgs {
            paragraph_id: args.paragraph_id,
            offset: args.offset,
            instruction: &instr,
            result: Some(&display),
        },
        alloc,
    )
}

fn is_bibliography_sdt(sdt: &OoxmlElement) -> bool {
    if sdt.kind != NodeKind::ContentControl {
        return false;
    }
    has_doc_part_gallery(sdt, &["Bibliography", "Bibliographies"])
        || find_field_instruction_by_kw(sdt, "BIBLIOGRAPHY").is_some()
}

fn build_styled_para(
    style_id: &str,
    mut runs: Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let pstyle = builder.generic_wml(
        alloc.alloc(),
        "pStyle",
        vec![builder.attr("val", style_id)],
        Vec::new(),
    );
    let ppr = builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![OoxmlNode::Element(pstyle)],
    );
    let mut children = Vec::with_capacity(runs.len() + 1);
    children.push(OoxmlNode::Element(ppr));
    children.append(&mut runs);
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        children,
    ))
}

fn build_bibliography_field_paragraphs(
    entries: &[String],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let (_, begin_run) = fld_char_run("begin", builder, alloc);
    let instr_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(wml_instr_text_elem(
            builder,
            alloc,
            " BIBLIOGRAPHY ",
        ))],
    ));
    let (_, sep_run) = fld_char_run("separate", builder, alloc);
    let (_, end_run) = fld_char_run("end", builder, alloc);

    if entries.is_empty() {
        return vec![build_styled_para(
            "Bibliography",
            vec![begin_run, instr_run, sep_run, end_run],
            builder,
            alloc,
        )];
    }

    let total = entries.len();
    let mut paragraphs = Vec::with_capacity(total);
    for (idx, entry) in entries.iter().enumerate() {
        let mut runs = Vec::with_capacity(5);
        if idx == 0 {
            runs.push(begin_run.clone());
            runs.push(instr_run.clone());
            runs.push(sep_run.clone());
        }
        runs.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            vec![OoxmlNode::Element(builder.text_elem(alloc, entry))],
        )));
        if idx + 1 == total {
            runs.push(end_run.clone());
        }
        paragraphs.push(build_styled_para("Bibliography", runs, builder, alloc));
    }
    paragraphs
}

fn build_bibliography_sdt_element(
    part: &OoxmlPart,
    title: &str,
    entries: &[String],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Arc<OoxmlElement>) {
    let sdt_num_id = allocate_unique_sdt_id(part);
    let doc_part_gallery = builder.generic_wml(
        alloc.alloc(),
        "docPartGallery",
        vec![builder.attr("val", "Bibliography")],
        Vec::new(),
    );
    let doc_part_unique =
        builder.generic_wml(alloc.alloc(), "docPartUnique", Vec::new(), Vec::new());
    let doc_part_obj = builder.generic_wml(
        alloc.alloc(),
        "docPartObj",
        Vec::new(),
        vec![
            OoxmlNode::Element(doc_part_gallery),
            OoxmlNode::Element(doc_part_unique),
        ],
    );
    let id_elem = builder.generic_wml(
        alloc.alloc(),
        "id",
        vec![builder.attr("val", sdt_num_id.to_string())],
        Vec::new(),
    );
    let sdt_pr = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlProperties,
        "sdtPr",
        Vec::new(),
        vec![
            OoxmlNode::Element(id_elem),
            OoxmlNode::Element(doc_part_obj),
        ],
    );

    let mut paras = Vec::new();
    let trimmed_title = title.trim();
    if !trimmed_title.is_empty() {
        let title_run = OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            vec![OoxmlNode::Element(builder.text_elem(alloc, trimmed_title))],
        ));
        paras.push(build_styled_para(
            "BibliographyHeading",
            vec![title_run],
            builder,
            alloc,
        ));
    }
    paras.extend(build_bibliography_field_paragraphs(entries, builder, alloc));

    let sdt_content = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlContent,
        "sdtContent",
        Vec::new(),
        paras,
    );
    let sdt_id = alloc.alloc();
    let sdt = builder.elem(
        sdt_id,
        NodeKind::ContentControl,
        "sdt",
        Vec::new(),
        vec![OoxmlNode::Element(sdt_pr), OoxmlNode::Element(sdt_content)],
    );
    (sdt_id, sdt)
}

fn validate_bib_entries(entries: &[String]) -> Result<(), StoreRejection> {
    for entry in entries {
        validate_inline_plain_text("bibliography entry", entry)?;
    }
    Ok(())
}

fn apply_insert_bibliography(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    insert_after_paragraph_id: Option<NodeId>,
    title: &str,
    entries: &[String],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_inline_plain_text("bibliography title", title)?;
    validate_bib_entries(entries)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (parent_id, parent, insert_pos) = match insert_after_paragraph_id {
        Some(anchor_id) => {
            resolve_block_insertion(&part, index, anchor_id, true, "InsertBibliography")?
        }
        None => find_body_insertion_tail(&part, index)?,
    };

    let builder = WmlBuilder::for_part(&part);
    let (sdt_id, sdt) = build_bibliography_sdt_element(&part, title, entries, &builder, alloc);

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

fn para_has_pstyle(para: &OoxmlElement, target_style: &str) -> bool {
    find_ppr(para).is_some_and(|(_, ppr)| {
        ppr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("pStyle") && c.wml_attr("val") == Some(target_style))
    })
}

fn check_bibliography_sdt_updatable(
    part: &OoxmlPart,
    index: &PartIndex,
    bibliography_id: NodeId,
) -> Result<(Arc<OoxmlElement>, usize), StoreRejection> {
    let sdt = find_element_indexed(part, index, bibliography_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if !is_bibliography_sdt(&sdt) {
        return Err(StoreRejection::InvalidOperation(
            "target content control is not a Bibliography".to_owned(),
        ));
    }
    if has_revision_ancestor(part, index, bibliography_id) || subtree_has_revision_markup(&sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(part, index, bibliography_id);
    if anc.content_locked || anc.data_bound || sdt_is_locked(&sdt, false, true) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let content_idx = sdt_content_index(&sdt).ok_or_else(|| {
        StoreRejection::InvalidOperation("Bibliography SDT is missing sdtContent".to_owned())
    })?;
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_locked_sdt(content) {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok((sdt, content_idx))
}

/// Returns `true` when `bibliography_id` in `part` can be replaced without lock or revision rejection.
#[must_use]
pub fn is_bibliography_sdt_updatable(
    part: &OoxmlPart,
    index: &PartIndex,
    bibliography_id: NodeId,
) -> bool {
    check_bibliography_sdt_updatable(part, index, bibliography_id).is_ok()
}

fn apply_replace_bibliography_result(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    bibliography_id: NodeId,
    entries: &[String],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_bib_entries(entries)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (sdt, content_idx) = check_bibliography_sdt_updatable(&part, index, bibliography_id)?;
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;

    let mut next_paras = Vec::new();
    for ch in &content.children {
        if let Some(ce) = ch.as_element()
            && ce.kind == NodeKind::Paragraph
            && para_has_pstyle(ce, "BibliographyHeading")
            && find_field_instruction_by_kw(ce, "BIBLIOGRAPHY").is_none()
        {
            next_paras.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
        } else {
            break;
        }
    }
    let builder = WmlBuilder::for_part(&part);
    next_paras.extend(build_bibliography_field_paragraphs(
        entries, &builder, alloc,
    ));
    let updated_content = content.with_children(next_paras);

    let mut deleted = Vec::new();
    collect_subtree_ids(content, &mut deleted);

    let mut next_sdt_children = sdt.children.to_vec();
    next_sdt_children[content_idx] = OoxmlNode::Element(updated_content);
    let updated_sdt = sdt.with_children(next_sdt_children);
    let updated_part = replace_element_in_part(&part, index, bibliography_id, updated_sdt)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![bibliography_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts: vec![target_part.clone()],
    })
}

fn rewrite_page_num_in_nodes(
    nodes: &mut [OoxmlNode],
    new_page: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> bool {
    // Prefer updating last text-bearing run (after tab / PAGEREF result).
    for idx in (0..nodes.len()).rev() {
        let Some(ce) = nodes[idx].as_element().cloned() else {
            continue;
        };
        if ce.kind == NodeKind::Hyperlink {
            let mut inner = ce.children.to_vec();
            if rewrite_page_num_in_nodes(&mut inner, new_page, builder, alloc) {
                nodes[idx] = OoxmlNode::Element(ce.with_children(inner));
                return true;
            }
        } else if is_run_like(&ce)
            && ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.kind == NodeKind::Text)
        {
            let rpr = find_rpr(&ce).map(|(_, p)| p);
            let mut ch = Vec::with_capacity(2);
            if let Some(p) = rpr {
                ch.push(OoxmlNode::Element(clone_subtree_fresh_ids(p, alloc)));
            }
            ch.push(OoxmlNode::Element(builder.text_elem(alloc, new_page)));
            nodes[idx] = OoxmlNode::Element(ce.with_children(ch));
            return true;
        }
    }
    false
}

fn extract_toc_entry_keys(para: &OoxmlElement) -> (Option<String>, String) {
    let mut anchor = None;
    for child in &para.children {
        if let Some(ce) = child.as_element()
            && ce.kind == NodeKind::Hyperlink
            && let Some(a) = ce.wml_attr("anchor")
        {
            anchor = Some(a.to_owned());
            break;
        }
    }
    let full_text = project_final_paragraph_text(para);
    let title = full_text
        .split('\t')
        .next()
        .unwrap_or(&full_text)
        .trim()
        .to_owned();
    (anchor, title)
}

fn apply_rewrite_toc_page_numbers(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    toc_id: NodeId,
    page_numbers: &BTreeMap<String, String>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    for (k, v) in page_numbers {
        validate_non_empty_xml("TOC key", k)?;
        validate_non_empty_xml("TOC page number", v)?;
        validate_inline_plain_text("TOC page number", v)?;
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = require_editable_toc_sdt(&part, index, toc_id, false)?.clone();
    let content_idx = sdt_content_index(&sdt).ok_or_else(|| {
        StoreRejection::InvalidOperation("TOC SDT is missing sdtContent".to_owned())
    })?;
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_locked_sdt(content) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let builder = WmlBuilder::for_part(&part);
    let mut next_paras = content.children.to_vec();
    let mut dirty = Vec::new();
    for node in &mut next_paras {
        let Some(para) = node.as_element().cloned() else {
            continue;
        };
        if para.kind != NodeKind::Paragraph {
            continue;
        }
        let (anchor, title) = extract_toc_entry_keys(&para);
        let replacement = anchor
            .as_deref()
            .and_then(|a| page_numbers.get(a))
            .or_else(|| page_numbers.get(&title));
        if let Some(new_page) = replacement {
            let mut ch = para.children.to_vec();
            if rewrite_page_num_in_nodes(&mut ch, new_page, &builder, alloc) {
                dirty.push(para.id);
                *node = OoxmlNode::Element(para.with_children(ch));
            }
        }
    }

    let mut next_sdt_children = sdt.children.to_vec();
    next_sdt_children[content_idx] = OoxmlNode::Element(content.with_children(next_paras));
    let updated_sdt = sdt.with_children(next_sdt_children);
    let updated_part = replace_element_in_part(&part, index, toc_id, updated_sdt)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: dirty,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn subtree_has_rels_attr(elem: &OoxmlElement) -> bool {
    if elem
        .attributes
        .iter()
        .any(|a| a.namespace == XmlNamespace::Rels)
    {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| subtree_has_rels_attr(ce))
}

fn parse_omml_fragment(
    xml: &str,
    part: &OoxmlPart,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let trimmed = xml.trim();
    if trimmed.is_empty() || trimmed.starts_with("<?") || trimmed.starts_with("<!") {
        return Err(StoreRejection::InvalidArgs(
            "OMML XML must be a single <m:oMath> or <m:oMathPara> element without XML declarations or DTDs"
                .to_owned(),
        ));
    }
    let wrapped = format!(r#"<w:p xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">{trimmed}</w:p>"#);
    if wrapped.len() > ResourceLimits::DEFAULT.max_part_bytes {
        return Err(StoreRejection::InvalidArgs(
            "OMML XML fragment exceeds size limit".to_owned(),
        ));
    }
    let raw = read_xml_bounded(wrapped.as_bytes(), &ResourceLimits::DEFAULT)
        .map_err(|e| StoreRejection::InvalidArgs(format!("invalid OMML XML: {e}")))?;
    let mut warnings = WarningCollector::new(16);
    let wrapper_id = PartId::new("word/document.xml")
        .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    let built = build_ooxml_part(wrapper_id, "application/xml", &raw, &mut warnings)
        .map_err(|e| StoreRejection::InvalidArgs(format!("invalid OMML XML: {e}")))?;

    let elems: Vec<&Arc<OoxmlElement>> = built
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .collect();
    if elems.len() != 1 || !built.root.children.iter().all(|c| !c.is_text()) {
        return Err(StoreRejection::InvalidArgs(
            "OMML fragment must parse to a single <m:oMath> or <m:oMathPara> element".to_owned(),
        ));
    }
    let eq = elems[0];
    if eq.namespace != XmlNamespace::Omml
        || !matches!(eq.local_name.as_ref(), "oMath" | "oMathPara")
    {
        return Err(StoreRejection::InvalidArgs(
            "equation root must be <m:oMath> or <m:oMathPara>".to_owned(),
        ));
    }
    if subtree_has_revision_markup(eq) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    if subtree_has_rels_attr(eq) {
        return Err(StoreRejection::InvalidArgs(
            "raw OMML fragments cannot reference external relationships".to_owned(),
        ));
    }
    let cloned = clone_subtree_fresh_ids(eq, alloc);
    Ok(ensure_ns_bindings_if_absent(
        part,
        cloned,
        &[("m", XmlNamespace::Omml)],
    ))
}

fn build_linear_omml_elem(
    text: &str,
    display: bool,
    part: &OoxmlPart,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let root = crate::latex_omml::linear_text_to_omml(text, display, alloc);
    ensure_ns_bindings_if_absent(part, root, &[("m", XmlNamespace::Omml)])
}

fn build_equation_element(
    equation: &EquationInput,
    part: &OoxmlPart,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    match equation {
        EquationInput::OmmlXml(xml) => parse_omml_fragment(xml, part, alloc),
        EquationInput::LinearText(text) => {
            validate_non_empty_xml("equation text", text)?;
            validate_inline_plain_text("equation text", text)?;
            Ok(build_linear_omml_elem(text, false, part, alloc))
        }
        EquationInput::Linear { text, display } => {
            validate_non_empty_xml("equation text", text)?;
            validate_inline_plain_text("equation text", text)?;
            Ok(build_linear_omml_elem(text, *display, part, alloc))
        }
        EquationInput::Latex { source, display } => {
            let elem = latex_to_omml(source, *display, alloc).map_err(|err| {
                StoreRejection::InvalidArgs(format!(
                    "invalid LaTeX equation at offset {}: {}",
                    err.offset, err.message
                ))
            })?;
            Ok(ensure_ns_bindings_if_absent(
                part,
                elem,
                &[("m", XmlNamespace::Omml)],
            ))
        }
    }
}

fn find_enclosing_paragraph_id(
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
) -> Option<NodeId> {
    let mut cur = index.parent_of(node_id);
    for _ in 0..1024 {
        let id = cur?;
        if let Some(elem) = find_element_indexed(part, index, id)
            && elem.kind == NodeKind::Paragraph
        {
            return Some(id);
        }
        cur = index.parent_of(id);
    }
    None
}

fn apply_insert_equation(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    equation: &EquationInput,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, offset, offset, true)?;
    let eq_elem = build_equation_element(equation, &part, alloc)?;
    let eq_id = eq_elem.id;
    let builder = WmlBuilder::for_part(&part);
    let updated_para = insert_inline_nodes_at_offset(
        para,
        offset,
        vec![OoxmlNode::Element(eq_elem)],
        InlineInsertOptions {
            allow_inside_hyperlink: false,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![eq_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_update_equation(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    equation_id: NodeId,
    equation: &EquationInput,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let eq = find_element_indexed(&part, index, equation_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if eq.namespace != XmlNamespace::Omml
        || !matches!(eq.local_name.as_ref(), "oMath" | "oMathPara")
    {
        return Err(StoreRejection::InvalidOperation(
            "UpdateEquation target must be <m:oMath> or <m:oMathPara>".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, equation_id) || subtree_has_revision_markup(&eq) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, equation_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let mut new_eq = build_equation_element(equation, &part, alloc)?;
    let mut target_id = equation_id;
    let mut target_old = eq;

    // Avoid nesting <m:oMathPara> inside an enclosing <m:oMathPara>.
    if target_old.local_name.as_ref() == "oMath"
        && new_eq.local_name.as_ref() == "oMathPara"
        && let Some(parent_id) = index.parent_of(equation_id)
        && let Some(parent) = find_element_indexed(&part, index, parent_id)
        && parent.namespace == XmlNamespace::Omml
        && parent.local_name.as_ref() == "oMathPara"
    {
        let omath_count = parent
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.namespace == XmlNamespace::Omml && e.local_name.as_ref() == "oMath")
            .count();
        if omath_count <= 1 {
            target_id = parent_id;
            target_old = Arc::clone(parent);
        } else if let Some(inner) = new_eq
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.namespace == XmlNamespace::Omml && e.local_name.as_ref() == "oMath")
        {
            new_eq = ensure_ns_bindings_if_absent(
                &part,
                Arc::clone(inner),
                &[("m", XmlNamespace::Omml)],
            );
        }
    }

    let replacement = new_eq.with_id(target_id);
    let mut deleted_nodes = Vec::new();
    collect_subtree_ids(&target_old, &mut deleted_nodes);
    deleted_nodes.retain(|&id| id != target_id);

    let mut created_nodes = Vec::new();
    collect_subtree_ids(&replacement, &mut created_nodes);
    created_nodes.retain(|&id| id != target_id);

    let mut dirty_nodes = Vec::with_capacity(2);
    if let Some(para_id) = find_enclosing_paragraph_id(&part, index, target_id) {
        dirty_nodes.push(para_id);
    }
    dirty_nodes.push(target_id);

    let updated_part = replace_element_in_part(&part, index, target_id, replacement)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes,
        created_nodes,
        deleted_nodes,
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_remove_equation(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    equation_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let eq = find_element_indexed(&part, index, equation_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if eq.namespace != XmlNamespace::Omml
        || !matches!(eq.local_name.as_ref(), "oMath" | "oMathPara")
    {
        return Err(StoreRejection::InvalidOperation(
            "RemoveEquation target must be <m:oMath> or <m:oMathPara>".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, equation_id) || subtree_has_revision_markup(&eq) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, equation_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let loc = index
        .location(equation_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let parent = find_element_indexed(&part, index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let mut doomed = Vec::new();
    collect_subtree_ids(&eq, &mut doomed);

    let mut next_children = parent.children.to_vec();
    next_children.remove(loc.child_index);

    // Collapse parent <m:oMathPara> if removing its final <m:oMath>.
    if parent.namespace == XmlNamespace::Omml
        && parent.local_name.as_ref() == "oMathPara"
        && !next_children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.namespace == XmlNamespace::Omml && e.local_name.as_ref() == "oMath")
        && let Some(gp_loc) = index.location(parent_id)
        && let Some(gp_id) = gp_loc.parent
    {
        let gp = find_element_indexed(&part, index, gp_id)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        doomed.push(parent_id);
        let mut gp_children = gp.children.to_vec();
        gp_children.remove(gp_loc.child_index);
        let updated_gp = gp.with_children(gp_children);
        let updated_part = replace_element_in_part(&part, index, gp_id, updated_gp)?;
        commit_part_to_package(pkg, index, updated_part);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: vec![gp_id],
            created_nodes: Vec::new(),
            deleted_nodes: doomed,
            touched_parts: vec![target_part.clone()],
        });
    }

    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![parent_id],
        created_nodes: Vec::new(),
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}

fn find_fld_char_id_for_form(
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
) -> Option<NodeId> {
    let mut cur = Some(node_id);
    for _ in 0..8 {
        let id = cur?;
        let elem = find_element_indexed(part, index, id)?;
        if elem.kind == NodeKind::FldChar && elem.wml_attr("fldCharType") == Some("begin") {
            return Some(elem.id);
        }
        cur = index.parent_of(id);
    }
    None
}

fn ensure_legacy_form_editable<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    fld_char_id: NodeId,
    expected_kind_local: &str,
) -> Result<(NodeId, &'a Arc<OoxmlElement>, usize), StoreRejection> {
    let fc_id = find_fld_char_id_for_form(part, index, fld_char_id).ok_or_else(|| {
        StoreRejection::InvalidOperation("legacy form field requires <w:fldChar begin>".to_owned())
    })?;
    let fc = find_element_indexed(part, index, fc_id).ok_or(StoreRejection::NodeNotFound)?;
    if has_revision_ancestor(part, index, fc_id) || subtree_has_revision_markup(fc) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(part, index, fc_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }
    let ff_idx = fc
        .children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| e.is_wml("ffData")))
        .ok_or_else(|| {
            StoreRejection::InvalidOperation("fldChar does not contain <w:ffData>".to_owned())
        })?;
    let ff_data = fc.children[ff_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    if ff_data
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("enabled"))
        .and_then(|c| c.wml_attr("val"))
        .is_some_and(|v| matches!(v, "0" | "false" | "off"))
    {
        return Err(StoreRejection::InvalidOperation(
            "legacy form field is disabled (<w:enabled w:val=\"0\"/>)".to_owned(),
        ));
    }
    let kind_idx = ff_data
        .children
        .iter()
        .position(|c| {
            c.as_element()
                .is_some_and(|e| e.is_wml(expected_kind_local))
        })
        .ok_or_else(|| {
            StoreRejection::InvalidOperation(format!(
                "legacy form field does not contain <w:{expected_kind_local}>"
            ))
        })?;
    Ok((fc_id, ff_data, kind_idx))
}

fn update_complex_field_result_if_present(
    part: OoxmlPart,
    index: &mut PartIndex,
    begin_fc_id: NodeId,
    new_result: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(OoxmlPart, NodeId), StoreRejection> {
    let run_id = index
        .parent_of(begin_fc_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let container_id = index
        .parent_of(run_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let container =
        find_element_indexed(&part, index, container_id).ok_or(StoreRejection::NodeNotFound)?;
    let normalized =
        normalize_field_runs_if_packed(&container.children, begin_fc_id, builder, alloc);
    match find_complex_field_span(&normalized, begin_fc_id) {
        Ok(span) if span.sep_run_idx.is_some() => {
            let (next_ch, _) = replace_complex_field_result_in_children(
                &normalized,
                begin_fc_id,
                new_result,
                builder,
                alloc,
            )?;
            let updated_part = replace_element_in_part(
                &part,
                index,
                container_id,
                container.with_children(next_ch),
            )?;
            Ok((updated_part, container_id))
        }
        Ok(_) | Err(StoreRejection::NodeNotFound) => Ok((part, container_id)),
        Err(err) => Err(err),
    }
}

fn apply_set_legacy_checkbox(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    fld_char_id: NodeId,
    checked: bool,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (fc_id, ff_data, kind_idx) =
        ensure_legacy_form_editable(&part, index, fld_char_id, "checkBox")?;
    let ff_data = Arc::clone(ff_data);
    let cb = ff_data.children[kind_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let builder = WmlBuilder::for_part(&part);

    // CT_FFCheckBox sequence: (size | sizeAuto)?, default?, checked?
    let mut next_cb_children: Vec<OoxmlNode> = cb
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("checked")))
        .cloned()
        .collect();
    next_cb_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "checked",
        vec![builder.attr("val", if checked { "1" } else { "0" })],
        Vec::new(),
    )));

    let mut next_ff_children = ff_data.children.to_vec();
    next_ff_children[kind_idx] = OoxmlNode::Element(cb.with_children(next_cb_children));
    let updated_ff = ff_data.with_children(next_ff_children);
    let updated_part = replace_element_in_part(&part, index, ff_data.id, updated_ff)?;
    let dirty_para = index
        .parent_of(fc_id)
        .and_then(|r| index.parent_of(r))
        .unwrap_or(fc_id);
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![dirty_para],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_set_legacy_dropdown(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    fld_char_id: NodeId,
    selected_index: usize,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (fc_id, ff_data, kind_idx) =
        ensure_legacy_form_editable(&part, index, fld_char_id, "ddList")?;
    let ff_data = Arc::clone(ff_data);
    let dd = ff_data.children[kind_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let entries: Vec<&str> = dd
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("listEntry"))
        .filter_map(|e| e.wml_attr("val"))
        .collect();
    let selected_val = (*entries
        .get(selected_index)
        .ok_or(StoreRejection::OutOfBounds)?)
    .to_owned();

    let builder = WmlBuilder::for_part(&part);
    // CT_FFDDList sequence: result?, default?, listEntry*
    let mut next_dd_children = Vec::with_capacity(dd.children.len() + 1);
    next_dd_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "result",
        vec![builder.attr("val", selected_index.to_string())],
        Vec::new(),
    )));
    for ch in &dd.children {
        if ch.as_element().is_none_or(|e| !e.is_wml("result")) {
            next_dd_children.push(ch.clone());
        }
    }

    let mut next_ff_children = ff_data.children.to_vec();
    next_ff_children[kind_idx] = OoxmlNode::Element(dd.with_children(next_dd_children));
    let updated_part = replace_element_in_part(
        &part,
        index,
        ff_data.id,
        ff_data.with_children(next_ff_children),
    )?;
    let mut working_index = PartIndex::build(&updated_part);
    let (final_part, dirty_node) = update_complex_field_result_if_present(
        updated_part,
        &mut working_index,
        fc_id,
        &selected_val,
        &builder,
        alloc,
    )?;
    commit_part_to_package(pkg, index, final_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![dirty_node],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_set_text_form_field_default(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    fld_char_id: NodeId,
    default_text: &str,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_inline_plain_text("default_text", default_text)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (fc_id, ff_data, kind_idx) =
        ensure_legacy_form_editable(&part, index, fld_char_id, "textInput")?;
    let ff_data = Arc::clone(ff_data);
    let ti = ff_data.children[kind_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;

    if let Some(max_len) = ti
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("maxLength"))
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| parse_i32_bytes(v.as_bytes()))
        && max_len > 0
        && default_text.chars().count() > usize::try_from(max_len).unwrap_or(usize::MAX)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "default_text exceeds textInput maxLength {max_len}"
        )));
    }

    let builder = WmlBuilder::for_part(&part);
    // CT_FFTextInput sequence: type?, default?, maxLength?, format?
    let mut next_ti_children: Vec<OoxmlNode> = ti
        .children
        .iter()
        .filter(|c| c.as_element().is_none_or(|e| !e.is_wml("default")))
        .cloned()
        .collect();
    let default_elem = builder.generic_wml(
        alloc.alloc(),
        "default",
        vec![builder.attr("val", default_text)],
        Vec::new(),
    );
    let insert_idx = usize::from(
        next_ti_children
            .first()
            .and_then(OoxmlNode::as_element)
            .is_some_and(|e| e.is_wml("type")),
    );
    next_ti_children.insert(insert_idx, OoxmlNode::Element(default_elem));

    let mut next_ff_children = ff_data.children.to_vec();
    next_ff_children[kind_idx] = OoxmlNode::Element(ti.with_children(next_ti_children));
    let updated_part = replace_element_in_part(
        &part,
        index,
        ff_data.id,
        ff_data.with_children(next_ff_children),
    )?;
    let mut working_index = PartIndex::build(&updated_part);
    let (final_part, dirty_node) = update_complex_field_result_if_present(
        updated_part,
        &mut working_index,
        fc_id,
        default_text,
        &builder,
        alloc,
    )?;
    commit_part_to_package(pkg, index, final_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![dirty_node],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn validate_legacy_text_input(
    default_text: Option<&str>,
    max_length: Option<u16>,
    format: Option<&str>,
    text_type: Option<&str>,
) -> Result<(), StoreRejection> {
    if let Some(max_len) = max_length
        && (max_len == 0 || max_len > MAX_LEGACY_TEXT_MAX_LENGTH)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "legacy textInput max_length must be in 1..={MAX_LEGACY_TEXT_MAX_LENGTH}"
        )));
    }
    if let Some(def) = default_text {
        validate_inline_text_value("legacy textInput default_text", def)?;
        if let Some(max_len) = max_length
            && def.chars().count() > usize::from(max_len)
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "legacy textInput default_text exceeds max_length {max_len}"
            )));
        }
    }
    if let Some(fmt) = format {
        validate_non_empty_xml("legacy textInput format", fmt)?;
        validate_inline_text_value("legacy textInput format", fmt)?;
    }
    if let Some(tt) = text_type
        && !matches!(
            tt,
            "regular" | "number" | "date" | "currentDate" | "currentTime" | "calculation"
        )
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "unsupported legacy textInput type `{tt}`"
        )));
    }
    Ok(())
}

fn validate_legacy_dropdown(entries: &[String], selected_index: usize) -> Result<(), StoreRejection> {
    if entries.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "legacy ddList requires at least one entry".to_owned(),
        ));
    }
    if entries.len() > MAX_LEGACY_DROPDOWN_ENTRIES {
        return Err(StoreRejection::InvalidArgs(format!(
            "legacy ddList entries exceed {MAX_LEGACY_DROPDOWN_ENTRIES}"
        )));
    }
    if selected_index >= entries.len() {
        return Err(StoreRejection::OutOfBounds);
    }
    for entry in entries {
        validate_non_empty_xml("legacy ddList entry", entry)?;
        validate_inline_text_value("legacy ddList entry", entry)?;
    }
    Ok(())
}

fn validate_legacy_form_field_spec(spec: &LegacyFormFieldSpec) -> Result<(), StoreRejection> {
    if let Some(name) = spec.name.as_deref() {
        validate_non_empty_xml("legacy form field name", name)?;
        validate_inline_text_value("legacy form field name", name)?;
        if name.len() > 64 {
            return Err(StoreRejection::InvalidArgs(
                "legacy form field name exceeds 64 bytes".to_owned(),
            ));
        }
    }
    if let Some(help) = spec.help_text.as_deref() {
        validate_inline_text_value("legacy form field help_text", help)?;
        if help.len() > 255 {
            return Err(StoreRejection::InvalidArgs(
                "legacy form field help_text exceeds 255 bytes".to_owned(),
            ));
        }
    }
    if let Some(status) = spec.status_text.as_deref() {
        validate_inline_text_value("legacy form field status_text", status)?;
        if status.len() > 138 {
            return Err(StoreRejection::InvalidArgs(
                "legacy form field status_text exceeds 138 bytes".to_owned(),
            ));
        }
    }
    match &spec.kind {
        LegacyFormFieldKind::TextInput {
            default_text,
            max_length,
            format,
            text_type,
        } => validate_legacy_text_input(
            default_text.as_deref(),
            *max_length,
            format.as_deref(),
            text_type.as_deref(),
        ),
        LegacyFormFieldKind::CheckBox { size_half_pt, .. } => {
            if let Some(sz) = size_half_pt
                && (*sz < 2 || *sz > 3_168)
            {
                return Err(StoreRejection::InvalidArgs(
                    "legacy checkBox size_half_pt must be in 2..=3168".to_owned(),
                ));
            }
            Ok(())
        }
        LegacyFormFieldKind::DropDown {
            entries,
            selected_index,
        } => validate_legacy_dropdown(entries, *selected_index),
    }
}

fn build_ff_kind_elem(
    kind: &LegacyFormFieldKind,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (&'static str, Option<String>, Arc<OoxmlElement>) {
    match kind {
        LegacyFormFieldKind::TextInput {
            default_text,
            max_length,
            format,
            text_type,
        } => {
            let mut ch = Vec::new();
            if let Some(tt) = text_type.as_deref() {
                ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "type",
                    vec![builder.attr("val", tt)],
                    Vec::new(),
                )));
            }
            if let Some(def) = default_text.as_deref() {
                ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "default",
                    vec![builder.attr("val", def)],
                    Vec::new(),
                )));
            }
            if let Some(max_len) = max_length {
                ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "maxLength",
                    vec![builder.attr("val", max_len.to_string())],
                    Vec::new(),
                )));
            }
            if let Some(fmt) = format.as_deref() {
                ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "format",
                    vec![builder.attr("val", fmt)],
                    Vec::new(),
                )));
            }
            let display = default_text.clone().unwrap_or_else(|| "     ".to_owned());
            (
                "FORMTEXT",
                Some(display),
                builder.generic_wml(alloc.alloc(), "textInput", Vec::new(), ch),
            )
        }
        LegacyFormFieldKind::CheckBox {
            checked,
            size_half_pt,
        } => {
            let mut ch = Vec::with_capacity(3);
            match size_half_pt {
                Some(sz) => ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "size",
                    vec![builder.attr("val", sz.to_string())],
                    Vec::new(),
                ))),
                None => ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "sizeAuto",
                    Vec::new(),
                    Vec::new(),
                ))),
            }
            let val = if *checked { "1" } else { "0" };
            ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "default",
                vec![builder.attr("val", val)],
                Vec::new(),
            )));
            ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "checked",
                vec![builder.attr("val", val)],
                Vec::new(),
            )));
            (
                "FORMCHECKBOX",
                None,
                builder.generic_wml(alloc.alloc(), "checkBox", Vec::new(), ch),
            )
        }
        LegacyFormFieldKind::DropDown {
            entries,
            selected_index,
        } => {
            let mut ch = Vec::with_capacity(entries.len() + 2);
            ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "result",
                vec![builder.attr("val", selected_index.to_string())],
                Vec::new(),
            )));
            ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "default",
                vec![builder.attr("val", selected_index.to_string())],
                Vec::new(),
            )));
            for entry in entries {
                ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "listEntry",
                    vec![builder.attr("val", entry.as_str())],
                    Vec::new(),
                )));
            }
            let display = entries.get(*selected_index).cloned().unwrap_or_default();
            (
                "FORMDROPDOWN",
                Some(display),
                builder.generic_wml(alloc.alloc(), "ddList", Vec::new(), ch),
            )
        }
    }
}

fn build_ff_data_elem(
    spec: &LegacyFormFieldSpec,
    kind_elem: Arc<OoxmlElement>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    // CT_FFData schema order (entryMacro/exitMacro strictly omitted for inert security).
    let mut ch = Vec::new();
    if let Some(name) = spec.name.as_deref() {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "name",
            vec![builder.attr("val", name)],
            Vec::new(),
        )));
    }
    let enabled_attrs = if spec.enabled {
        Vec::new()
    } else {
        vec![builder.attr("val", "0")]
    };
    ch.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "enabled",
        enabled_attrs,
        Vec::new(),
    )));
    if spec.calc_on_exit {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "calcOnExit",
            vec![builder.attr("val", "1")],
            Vec::new(),
        )));
    }
    if let Some(help) = spec.help_text.as_deref() {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "helpText",
            vec![builder.attr("type", "text"), builder.attr("val", help)],
            Vec::new(),
        )));
    }
    if let Some(status) = spec.status_text.as_deref() {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "statusText",
            vec![builder.attr("type", "text"), builder.attr("val", status)],
            Vec::new(),
        )));
    }
    ch.push(OoxmlNode::Element(kind_elem));
    builder.generic_wml(alloc.alloc(), "ffData", Vec::new(), ch)
}

fn apply_insert_legacy_form_field(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    spec: &LegacyFormFieldSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_legacy_form_field_spec(spec)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, offset, offset, true)?;
    let builder = WmlBuilder::for_part(&part);

    let (instr_kw, display_opt, kind_elem) = build_ff_kind_elem(&spec.kind, &builder, alloc);
    let ff_data = build_ff_data_elem(spec, kind_elem, &builder, alloc);

    let begin_fc_id = alloc.alloc();
    let begin_fc = builder.elem(
        begin_fc_id,
        NodeKind::FldChar,
        "fldChar",
        vec![builder.attr("fldCharType", "begin")],
        vec![OoxmlNode::Element(ff_data)],
    );
    let begin_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(begin_fc)],
    ));
    let instr_elem = wml_instr_text_elem(&builder, alloc, &format!(" {instr_kw} "));
    let instr_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(instr_elem)],
    ));
    let (_, end_run) = fld_char_run("end", &builder, alloc);

    let mut runs = vec![begin_run, instr_run];
    if let Some(display) = display_opt {
        let (_, sep_run) = fld_char_run("separate", &builder, alloc);
        runs.push(sep_run);
        if !display.is_empty() {
            runs.push(build_result_run(&display, None, &builder, alloc));
        }
    }
    runs.push(end_run);

    let updated_para = insert_inline_nodes_at_offset(
        para,
        offset,
        runs,
        InlineInsertOptions {
            allow_inside_hyperlink: false,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![begin_fc_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn build_complex_field_runs_with_rpr(
    instruction: &str,
    result: Option<&str>,
    rpr: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Vec<OoxmlNode>) {
    let (begin_fc_id, begin_run) = fld_char_run("begin", builder, alloc);
    let instr_node = wml_instr_text_elem(builder, alloc, &format!(" {} ", instruction.trim()));
    let instr_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(instr_node)],
    ));
    let (_, sep_run) = fld_char_run("separate", builder, alloc);
    let (_, end_run) = fld_char_run("end", builder, alloc);

    let mut runs = Vec::with_capacity(5);
    runs.push(begin_run);
    runs.push(instr_run);
    runs.push(sep_run);
    if let Some(res) = result
        && !res.is_empty()
    {
        runs.push(build_result_run(res, rpr, builder, alloc));
    }
    runs.push(end_run);
    (begin_fc_id, runs)
}

fn normalize_formula_number_format(
    number_format: Option<&str>,
) -> Result<Option<String>, StoreRejection> {
    let Some(raw) = number_format else {
        return Ok(None);
    };
    validate_inline_text_value("number_format", raw)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("General") {
        return Ok(None);
    }
    if trimmed.contains(['"', '\\']) || trimmed.len() > 128 {
        return Err(StoreRejection::InvalidArgs(
            "number_format cannot contain quotes, backslashes, or exceed 128 bytes".to_owned(),
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

fn first_paragraph_run_rpr(para: &OoxmlElement) -> Option<Arc<OoxmlElement>> {
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_run_like(ce)
            && let Some((_, rpr)) = find_rpr(ce)
        {
            return Some(Arc::clone(rpr));
        }
        if ce.kind == NodeKind::FldSimple
            && let Some(rpr) = extract_fld_simple_rpr(ce)
        {
            return Some(Arc::clone(rpr));
        }
    }
    None
}

fn apply_set_table_cell_formula(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_id: NodeId,
    formula: &str,
    number_format: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_inline_text_value("formula", formula)?;
    let fmt = normalize_formula_number_format(number_format)?;
    let trimmed_formula = formula.trim();
    if !is_allowed_formula_instruction(trimmed_formula) {
        return Err(StoreRejection::InvalidArgs(format!(
            "disallowed or invalid table formula `{trimmed_formula}`"
        )));
    }
    let full_instr = match fmt {
        Some(ref pic) => {
            let base = strip_formula_picture(trimmed_formula);
            format!("{base} \\# \"{pic}\"")
        }
        None => trimmed_formula.to_owned(),
    };
    if !is_allowed_formula_instruction(&full_instr) {
        return Err(StoreRejection::InvalidArgs(format!(
            "disallowed or invalid table formula `{full_instr}`"
        )));
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let cell = find_element_indexed(&part, index, cell_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if cell.kind != NodeKind::TableCell {
        return Err(StoreRejection::InvalidOperation(
            "SetTableCellFormula target must be <w:tc>".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, cell_id) || subtree_has_revision_markup(&cell) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, cell_id);
    if lock.content_locked || lock.data_bound || subtree_has_locked_sdt(&cell) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let tbl_id = enclosing_table_id(&part, index, cell_id).ok_or_else(|| {
        StoreRejection::InvalidOperation("table cell has no enclosing <w:tbl>".to_owned())
    })?;
    let tbl = find_element_indexed(&part, index, tbl_id).ok_or(StoreRejection::NodeNotFound)?;
    let (grid, row, col) = find_table_and_cell_coords(tbl, cell_id).ok_or_else(|| {
        StoreRejection::InvalidOperation("cell coordinates not found in table grid".to_owned())
    })?;
    let cached = evaluate_table_cell_formula(&grid, row, col, &full_instr, fmt.as_deref());

    let builder = WmlBuilder::for_part(&part);
    let para_idx = cell.children.iter().position(|c| {
        c.as_element()
            .is_some_and(|e| e.kind == NodeKind::Paragraph)
    });
    let mut next_cell_children = cell.children.to_vec();
    let (para_id, deleted_nodes, created_nodes) = match para_idx {
        Some(idx) => {
            let old_para = cell.children[idx]
                .as_element()
                .ok_or(StoreRejection::NodeNotFound)?;
            let rpr = first_paragraph_run_rpr(old_para);
            let (begin_id, fld_runs) = build_complex_field_runs_with_rpr(
                &full_instr,
                Some(&cached),
                rpr.as_ref(),
                &builder,
                alloc,
            );
            let mut next_p_children = Vec::with_capacity(fld_runs.len() + 2);
            let mut deleted = Vec::new();
            for ch in &old_para.children {
                if let Some(ce) = ch.as_element()
                    && (is_ppr(ce)
                        || matches!(ce.kind, NodeKind::BookmarkStart | NodeKind::BookmarkEnd))
                {
                    next_p_children.push(ch.clone());
                } else if let Some(ce) = ch.as_element() {
                    collect_subtree_ids(ce, &mut deleted);
                }
            }
            next_p_children.extend(fld_runs);
            let updated_para = old_para.with_children(next_p_children);
            next_cell_children[idx] = OoxmlNode::Element(updated_para);
            (old_para.id, deleted, vec![begin_id])
        }
        None => {
            let new_pid = alloc.alloc();
            let (begin_id, fld_runs) = build_complex_field_runs_with_rpr(
                &full_instr,
                Some(&cached),
                None,
                &builder,
                alloc,
            );
            let new_para = builder.elem(new_pid, NodeKind::Paragraph, "p", Vec::new(), fld_runs);
            next_cell_children.push(OoxmlNode::Element(new_para));
            (new_pid, Vec::new(), vec![new_pid, begin_id])
        }
    };

    let updated_cell = cell.with_children(next_cell_children);
    let updated_part = replace_element_in_part(&part, index, cell_id, updated_cell)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![para_id],
        created_nodes,
        deleted_nodes,
        touched_parts: vec![target_part.clone()],
    })
}

fn project_fld_simple_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for ch in &elem.children {
        if let Some(ce) = ch.as_element()
            && is_run_like(ce)
        {
            out.push_str(&project_final_run_text(ce));
        }
    }
    out
}

fn extract_complex_span_result_text(children: &[OoxmlNode], span: &ComplexFieldSpan) -> String {
    let Some(sep_idx) = span.sep_run_idx else {
        return String::new();
    };
    let mut out = String::new();
    for node in children.iter().take(span.end_run_idx).skip(sep_idx + 1) {
        if let Some(ce) = node.as_element()
            && is_run_like(ce)
        {
            out.push_str(&project_final_run_text(ce));
        }
    }
    out
}

struct FormulaRefreshTarget<'a> {
    grid: &'a TableFormulaGrid,
    row: usize,
    col: usize,
}

fn fld_char_type(node: &OoxmlNode) -> Option<&str> {
    let e = node.as_element()?;
    (e.kind == NodeKind::FldChar || e.is_wml("fldChar"))
        .then(|| e.wml_attr("fldCharType"))
        .flatten()
}

fn span_has_trailing_fld_char(
    children: &[OoxmlNode],
    span: &ComplexFieldSpan,
    begin_fc_id: NodeId,
) -> bool {
    let mut started = false;
    let mut depth = 0usize;
    let mut ended = false;
    let fld_chars = children[span.begin_run_idx..=span.end_run_idx]
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| is_run_like(e))
        .flat_map(|r| r.children.iter())
        .filter_map(|n| {
            n.as_element()
                .and_then(|e| fld_char_type(n).map(|ty| (e.id, ty)))
        });
    for (id, ty) in fld_chars {
        if ended {
            return true;
        }
        if !started {
            started = id == begin_fc_id && ty == "begin";
            depth = usize::from(started);
        } else if ty == "begin" {
            depth += 1;
        } else if ty == "end" {
            depth = depth.saturating_sub(1);
            ended = depth == 0;
        }
    }
    false
}

fn advance_untouched_complex_field(
    cur_children: &mut Vec<OoxmlNode>,
    raw_span: &ComplexFieldSpan,
    fc_id: NodeId,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> usize {
    if span_has_trailing_fld_char(cur_children, raw_span, fc_id) {
        let normalized = normalize_field_runs_if_packed(cur_children, fc_id, builder, alloc);
        if let Ok(span) = find_complex_field_span(&normalized, fc_id) {
            *cur_children = normalized;
            return span.end_run_idx + 1;
        }
    }
    raw_span.end_run_idx + 1
}

fn try_refresh_complex_formula(
    cur_children: &mut Vec<OoxmlNode>,
    idx: usize,
    fc_id: NodeId,
    target: &FormulaRefreshTarget<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(usize, bool), StoreRejection> {
    let Ok(raw_span) = find_complex_field_span(cur_children, fc_id) else {
        return Ok((idx + 1, false));
    };
    if !raw_span.instruction.trim_start().starts_with('=') {
        let next_idx =
            advance_untouched_complex_field(cur_children, &raw_span, fc_id, builder, alloc);
        return Ok((next_idx, false));
    }
    let normalized = normalize_field_runs_if_packed(cur_children, fc_id, builder, alloc);
    let Ok(span) = find_complex_field_span(&normalized, fc_id) else {
        return Ok((raw_span.end_run_idx + 1, false));
    };
    let next_val = evaluate_table_cell_formula(
        target.grid,
        target.row,
        target.col,
        span.instruction.trim(),
        None,
    );
    let cur_val = extract_complex_span_result_text(&normalized, &span);
    if span.sep_run_idx.is_none() || cur_val != next_val {
        let (updated_children, _) = replace_complex_field_result_in_children(
            &normalized,
            fc_id,
            &next_val,
            builder,
            alloc,
        )?;
        *cur_children = updated_children;
        let next_idx =
            find_complex_field_span(cur_children, fc_id).map_or(idx + 1, |s| s.end_run_idx + 1);
        return Ok((next_idx, true));
    }
    let next_idx = advance_untouched_complex_field(cur_children, &raw_span, fc_id, builder, alloc);
    Ok((next_idx, false))
}

fn refresh_formula_in_paragraph(
    para: &Arc<OoxmlElement>,
    grid: &TableFormulaGrid,
    row: usize,
    col: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    dirty: &mut Vec<NodeId>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if subtree_has_revision_markup(para) || subtree_has_locked_sdt(para) {
        return Ok(Arc::clone(para));
    }
    let target = FormulaRefreshTarget { grid, row, col };
    let mut cur_children = para.children.to_vec();
    let mut changed = false;
    let mut i = 0usize;

    while i < cur_children.len() {
        let Some(ce) = cur_children[i].as_element().cloned() else {
            i += 1;
            continue;
        };
        if ce.kind == NodeKind::FldSimple {
            if let Some(instr) = ce.wml_attr("instr")
                && instr.trim_start().starts_with('=')
            {
                let next_val = evaluate_table_cell_formula(grid, row, col, instr, None);
                if project_fld_simple_text(&ce) != next_val {
                    let rpr = extract_fld_simple_rpr(&ce).cloned();
                    let next_ch = if next_val.is_empty() {
                        Vec::new()
                    } else {
                        vec![build_result_run(&next_val, rpr.as_ref(), builder, alloc)]
                    };
                    cur_children[i] = OoxmlNode::Element(ce.with_children(next_ch));
                    changed = true;
                }
            }
            i += 1;
            continue;
        }
        if is_run_like(&ce)
            && let Some((_, fc_id, "begin")) = find_first_fld_char_in_run(&ce)
        {
            let (next_i, updated) =
                try_refresh_complex_formula(&mut cur_children, i, fc_id, &target, builder, alloc)?;
            if updated {
                changed = true;
            }
            i = next_i;
            continue;
        }
        i += 1;
    }

    if changed {
        if !dirty.contains(&para.id) {
            dirty.push(para.id);
        }
        Ok(para.with_children(cur_children))
    } else {
        Ok(Arc::clone(para))
    }
}

fn refresh_formula_in_cell_block(
    elem: &Arc<OoxmlElement>,
    grid: &TableFormulaGrid,
    row: usize,
    col: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    dirty: &mut Vec<NodeId>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if elem.kind == NodeKind::Table {
        return Ok(Arc::clone(elem));
    }
    if elem.kind == NodeKind::Paragraph {
        return refresh_formula_in_paragraph(elem, grid, row, col, builder, alloc, dirty);
    }
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for ch in &elem.children {
        let Some(ce) = ch.as_element() else {
            next_children.push(ch.clone());
            continue;
        };
        let updated = refresh_formula_in_cell_block(ce, grid, row, col, builder, alloc, dirty)?;
        if !Arc::ptr_eq(&updated, ce) {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(updated));
    }
    if changed {
        Ok(elem.with_children(next_children))
    } else {
        Ok(Arc::clone(elem))
    }
}

/// Returns `true` when `table_id` in `part_id` can refresh formulas without lock, revision, or `Forms` rejection.
#[must_use]
pub fn is_table_formula_updatable(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    table_id: NodeId,
) -> bool {
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    require_table_editable(part, index, table_id, false).is_ok()
        && !is_paragraph_forms_protected(pkg, part_id, index, table_id)
}

fn apply_refresh_table_formulas(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let grid = extract_table_formula_grid(&tbl);
    let matrix = TableMatrix::from_table(&tbl)?;

    let mut cell_coords = BTreeMap::new();
    for r in &matrix.rows {
        for cell in &r.cells {
            if cell.anchor_row == cell.row_idx {
                cell_coords.insert(cell.elem.id, (cell.row_idx, cell.col_start));
            }
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let mut dirty = Vec::new();
    let mut tbl_changed = false;
    let mut next_tbl_children = tbl.children.to_vec();

    for tr_node in &mut next_tbl_children {
        let Some(tr) = tr_node.as_element().cloned() else {
            continue;
        };
        if tr.kind != NodeKind::TableRow {
            continue;
        }
        let mut tr_changed = false;
        let mut next_tr_children = tr.children.to_vec();
        for tc_node in &mut next_tr_children {
            let Some(tc) = tc_node.as_element().cloned() else {
                continue;
            };
            if tc.kind != NodeKind::TableCell {
                continue;
            }
            let Some(&(row, col)) = cell_coords.get(&tc.id) else {
                continue;
            };
            let updated_tc =
                refresh_formula_in_cell_block(&tc, &grid, row, col, &builder, alloc, &mut dirty)?;
            if !Arc::ptr_eq(&updated_tc, &tc) {
                *tc_node = OoxmlNode::Element(updated_tc);
                tr_changed = true;
            }
        }
        if tr_changed {
            *tr_node = OoxmlNode::Element(tr.with_children(next_tr_children));
            tbl_changed = true;
        }
    }

    if !tbl_changed {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let updated_tbl = tbl.with_children(next_tbl_children);
    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: dirty,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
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
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-field op in apply_field_op".to_owned(),
        )),
    }
}

const MAX_DOC_VAR_NAME_BYTES: usize = 255;
const MAX_DOC_VAR_VALUE_BYTES: usize = 65_536;
const MAX_DOC_VARS_COUNT: usize = 4_096;

fn doc_var_attr_wml_or_none<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.wml_attr(local)
        .or_else(|| elem.attr(&XmlNamespace::None, local))
}

fn collect_doc_vars_from_ooxml(root: &OoxmlElement, out: &mut BTreeMap<String, String>) {
    let Some(doc_vars) = root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("docVars") || e.local_name.as_ref() == "docVars")
    else {
        return;
    };
    for node in &doc_vars.children {
        if out.len() >= MAX_DOC_VARS_COUNT {
            break;
        }
        let Some(var) = node.as_element() else {
            continue;
        };
        if !(var.is_wml("docVar") || var.local_name.as_ref() == "docVar") {
            continue;
        }
        let Some(name) = doc_var_attr_wml_or_none(var, "name").map(str::trim) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let val = doc_var_attr_wml_or_none(var, "val").unwrap_or("");
        out.insert(name.to_owned(), val.to_owned());
    }
}

/// Reads `<w:docVars><w:docVar w:name="..." w:val="..."/></w:docVars>` from `word/settings.xml`,
/// handling both modeled XML parts and raw XML parts cleanly.
#[must_use]
pub fn read_doc_variables(pkg: &OoxmlPackage) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let settings_id = settings_part_id(pkg)
        .or_else(|| PartId::new("word/settings.xml").ok());
    if let Some(ref pid) = settings_id {
        if let Some(part) = pkg.part(pid) {
            collect_doc_vars_from_ooxml(&part.root, &mut out);
            return out;
        }
        if let Some(raw_bytes) = pkg.raw_part(pid)
            && let Ok(raw_root) = read_xml_bounded(raw_bytes, &ResourceLimits::DEFAULT)
        {
            let mut warnings = WarningCollector::new(ResourceLimits::DEFAULT.max_warnings);
            if let Ok(part) = build_ooxml_part(
                pid.clone(),
                "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml",
                &raw_root,
                &mut warnings,
            ) {
                collect_doc_vars_from_ooxml(&part.root, &mut out);
            }
        }
    }
    out
}

fn validate_doc_var_name(name: &str) -> Result<String, StoreRejection> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_DOC_VAR_NAME_BYTES
        || !is_valid_xml_text(trimmed)
        || trimmed.contains(['\r', '\n'])
    {
        return Err(StoreRejection::InvalidArgs(
            "document variable name must be non-empty XML 1.0 text (<= 255 bytes) without line breaks".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

fn validate_doc_var_value(value: &str) -> Result<(), StoreRejection> {
    if value.len() > MAX_DOC_VAR_VALUE_BYTES || !is_valid_xml_text(value) {
        return Err(StoreRejection::InvalidArgs(
            "document variable value must be valid XML 1.0 text (<= 65536 bytes)".to_owned(),
        ));
    }
    Ok(())
}

fn build_doc_vars_element(
    vars: &[(String, String)],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlElement {
    let children = vars
        .iter()
        .map(|(k, v)| {
            OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Generic,
                "docVar",
                vec![
                    builder.attr("name", k.as_str()),
                    builder.attr("val", v.as_str()),
                ],
                Vec::new(),
            ))
        })
        .collect();
    Arc::try_unwrap(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        "docVars",
        Vec::new(),
        children,
    ))
    .unwrap_or_else(|arc| (*arc).clone())
}

/// Inserts, updates, or removes a `<w:docVar>` entry inside `word/settings.xml`.
pub fn set_doc_variable(
    pkg: &mut OoxmlPackage,
    name: &str,
    value: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Result<(), StoreRejection> {
    let _ = apply_set_doc_variable(pkg, name, value, alloc)?;
    Ok(())
}

fn apply_set_doc_variable(
    pkg: &mut OoxmlPackage,
    name: &str,
    value: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let clean_name = validate_doc_var_name(name)?;
    if let Some(v) = value {
        validate_doc_var_value(v)?;
    }

    let mut existing: Vec<(String, String)> = read_doc_variables(pkg).into_iter().collect();
    if let Some(v) = value {
        if let Some(slot) = existing
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(&clean_name))
        {
            slot.0 = clean_name;
            slot.1 = v.to_owned();
        } else {
            if existing.len() >= MAX_DOC_VARS_COUNT {
                return Err(StoreRejection::InvalidArgs(format!(
                    "document variable count exceeds limit ({MAX_DOC_VARS_COUNT})"
                )));
            }
            existing.push((clean_name, v.to_owned()));
        }
    } else {
        existing.retain(|(k, _)| !k.eq_ignore_ascii_case(&clean_name));
    }

    let builder = settings_part_id(pkg)
        .and_then(|pid| pkg.part(&pid))
        .map_or_else(|| WmlBuilder::for_part(pkg.main_part()), WmlBuilder::for_part);
    let next_elem = (!existing.is_empty()).then(|| build_doc_vars_element(&existing, &builder, alloc));
    let outcome = upsert_settings_element(pkg, "docVars", next_elem)
        .map_err(|err| StoreRejection::InvalidOperation(err.to_string()))?;
    let touched_parts = outcome
        .settings_part_id
        .into_iter()
        .chain(outcome.rels_part_id)
        .collect();
    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

#[cfg(test)]
mod tests;
