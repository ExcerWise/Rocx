//! Master document (`<w:subDoc>`) inspection, validation, and deterministic multi-file book assembly.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use rocx_contracts::{EngineError, NodeId, PartId};
use serde::{Deserialize, Serialize};

use crate::bibliography::{
    BibSource, BibliographyStore, MAX_BIB_SOURCES, read_bibliography_from_package,
    write_bibliography_to_package_with_parts,
};
use crate::errors::{PackageInvariantCode, StoreError, StoreRejection};
use crate::namespaces::{BIB_NS, XmlNamespace};
use crate::opc::relationships::{REL_TYPE_CHART, REL_TYPE_DIAGRAM_DRAWING};
use crate::opc::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE,
    CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_EXTENDED_PROPERTIES,
    CONTENT_TYPE_FOOTER, CONTENT_TYPE_HEADER, CONTENT_TYPE_PEOPLE, CONTENT_TYPE_SETTINGS,
    REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE,
    REL_TYPE_COMMENTS_IDS, REL_TYPE_CORE_PROPERTIES, REL_TYPE_DIAGRAM_COLORS,
    REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_LAYOUT, REL_TYPE_DIAGRAM_QUICK_STYLE,
    REL_TYPE_ENDNOTES, REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES,
    REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_NUMBERING, REL_TYPE_PEOPLE, REL_TYPE_SETTINGS,
    REL_TYPE_SUBDOCUMENT, REL_TYPE_THEME, TargetMode, is_payload_relationship_type,
};
use crate::opc_names::{part_name_key, rels_part_for};
use crate::ops::WmlBuilder;
use crate::ops::lifecycle::{
    LifecycleSummary, allocate_positive_note_id, ensure_notes_part_with_separators,
    insert_abstract_and_num_in_order, next_unused_wml_id, resolve_notes_part_id,
};
use crate::ops::section::{body_sect_pr, find_body, upsert_sect_child};
use crate::ops::{replace_element_in_part, validate_ncname};
use crate::package::OoxmlPackage;
use crate::package_edit::{
    add_relationship, add_relationship_preserving_id, ensure_numbering_part, ensure_part,
    ensure_raw_part, remove_part, remove_relationship, validate_package_invariants,
};
use crate::serialize::serialize_ooxml_part;
use crate::store::{NoteKind, StoryScope};
use crate::styles::model::styles_part;
use crate::styles::ops::import_styles_from_template;
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    OoxmlText,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::{is_valid_xml_text, parse_i64_bytes};

/// Maximum number of `<w:subDoc>` chapters admitted in a single master document.
pub const MAX_MASTER_SUBDOCS: usize = 64;

/// Maximum aggregate expanded payload across master + subdocuments (`64 MiB`).
pub const MAX_MASTER_AGGREGATE_BYTES: usize = 64 * 1024 * 1024;

/// Maximum UTF-8 byte length permitted for a `<w:subDoc>` external target path.
pub const MAX_SUBDOC_TARGET_LEN: usize = 1_024;

const MAX_WALK_DEPTH: usize = 32;
const MAX_BOOKMARK_NAME_LEN: usize = 40;
const MAX_BIB_TAG_LEN: usize = 64;
const MAX_COMMENT_THREAD_DEPTH: usize = 256;
const MAX_COMMENT_THREAD_ITERS: usize = 10_000;

const REL_TYPE_FONT_TABLE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/fontTable";
const CONTENT_TYPE_FONT_TABLE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml";
const REL_TYPE_WEB_SETTINGS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/webSettings";
const CONTENT_TYPE_WEB_SETTINGS: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.webSettings+xml";

/// One linked `<w:subDoc>` entry resolved from `word/document.xml` and its `.rels` part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasterSubDocEntry {
    /// Authored OPC relationship identifier (`r:id`).
    pub rel_id: String,
    /// Verbatim `External` relationship `Target` string (never auto-fetched).
    pub target_path: String,
    /// Canonical `NodeId` of the `<w:subDoc>` element inside `w:body`.
    pub node_id: NodeId,
    /// Zero-based document order index among `<w:subDoc>` entries.
    pub order: usize,
}

/// Span metadata mapping an expanded chapter in `w:body` back to its `<w:subDoc>` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpandedSubdocProjection {
    /// Authored OPC relationship identifier (`r:id`) of the `<w:subDoc>` entry.
    pub rel_id: String,
    /// Verbatim `External` relationship `Target` string.
    pub target_path: String,
    /// Canonical `NodeId`s of the expanded body blocks belonging to this chapter.
    pub block_ids: Vec<NodeId>,
    /// Optional `NodeId` of the leading section-break paragraph inserted before this chapter.
    pub leading_break_id: Option<NodeId>,
    /// Optional `NodeId` of the trailing section-break paragraph inserted after this chapter.
    pub trailing_break_id: Option<NodeId>,
}

/// Block-index range and target URI specifying one subdocument split in [`build_master_document_from_splits`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasterSplitSpec {
    /// Inclusive starting body block index in the source package.
    pub start_block_idx: usize,
    /// Exclusive ending body block index in the source package.
    pub end_block_idx: usize,
    /// Validated `<w:subDoc>` target path or URI (e.g., `"chapters/ch1.docx"`).
    pub target_uri: String,
}

/// Extracted standalone subdocument package produced by [`build_master_document_from_splits`].
#[derive(Debug, Clone)]
pub struct ConvertedSubDocument {
    /// Validated `<w:subDoc>` target path or URI matching the input [`MasterSplitSpec`].
    pub target_uri: String,
    /// Inclusive starting body block index in the source package.
    pub start_block_idx: usize,
    /// Exclusive ending body block index in the source package.
    pub end_block_idx: usize,
    /// Standalone subdocument OOXML package.
    pub package: OoxmlPackage,
}

/// Complete master document and extracted subdocument packages produced by [`build_master_document_from_splits`].
#[derive(Debug, Clone)]
pub struct ConvertedMasterBundle {
    /// Resulting master document package containing `<w:subDoc>` links and optional preamble.
    pub master_package: OoxmlPackage,
    /// Extracted subdocument packages in split order.
    pub subdocuments: Vec<ConvertedSubDocument>,
    /// Number of leading body blocks retained in `master_package` as preamble.
    pub preamble_block_count: usize,
}

fn map_store_err(err: StoreError) -> StoreRejection {
    match err {
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

fn map_rej_to_store_err(rej: StoreRejection) -> StoreError {
    match rej {
        StoreRejection::TreeInvariant(code) => StoreError::TreeInvariant {
            code,
            message: rej.to_string(),
        },
        StoreRejection::PackageInvariant(code) => StoreError::PackageInvariant {
            code,
            message: rej.to_string(),
        },
        other => StoreError::InvalidArgs(other.to_string()),
    }
}

fn push_unique_part(list: &mut Vec<PartId>, part_id: PartId) {
    if !list.contains(&part_id) {
        list.push(part_id);
    }
}

fn is_reserved_dos_device(segment: &str) -> bool {
    let stem = segment
        .trim_end_matches([' ', '.'])
        .split('.')
        .next()
        .unwrap_or("");
    if stem.eq_ignore_ascii_case("CON")
        || stem.eq_ignore_ascii_case("PRN")
        || stem.eq_ignore_ascii_case("AUX")
        || stem.eq_ignore_ascii_case("NUL")
    {
        return true;
    }
    let bytes = stem.as_bytes();
    bytes.len() == 4
        && matches!(bytes[3], b'1'..=b'9')
        && (stem[..3].eq_ignore_ascii_case("COM") || stem[..3].eq_ignore_ascii_case("LPT"))
}

fn has_disallowed_colon(target_path: &str) -> bool {
    let bytes = target_path.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b':' {
            let valid_drive = idx == 1
                && bytes[0].is_ascii_alphabetic()
                && bytes.get(2).is_some_and(|c| *c == b'\\' || *c == b'/');
            if !valid_drive {
                return true;
            }
        }
    }
    false
}

fn starts_with_unc_or_mixed_sep(s: &str) -> bool {
    s.starts_with("\\\\") || s.starts_with("//") || s.starts_with("/\\") || s.starts_with("\\/")
}

fn is_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn extract_uri_scheme(s: &str) -> Option<&str> {
    let first_sep = s.find(['/', '\\']);
    let colon_idx = s.find(':')?;
    if let Some(sep_idx) = first_sep
        && colon_idx > sep_idx
    {
        return None;
    }
    if colon_idx == 1 && is_windows_drive_prefix(s) {
        return None;
    }
    let scheme = &s[..colon_idx];
    (!scheme.is_empty()).then_some(scheme)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_utf8(input: &str, strict_percent: bool) -> Result<String, StoreRejection> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'%' {
            let hi = bytes.get(idx + 1).copied().and_then(hex_nibble);
            let lo = bytes.get(idx + 2).copied().and_then(hex_nibble);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                decoded.push((hi << 4) | lo);
                idx += 3;
                continue;
            }
            if strict_percent {
                return Err(StoreRejection::InvalidArgs(
                    "subdocument URI contains malformed percent-encoding".to_owned(),
                ));
            }
        }
        decoded.push(bytes[idx]);
        idx += 1;
    }
    String::from_utf8(decoded).map_err(|_| {
        StoreRejection::InvalidArgs(
            "subdocument target contains invalid UTF-8 percent-encoding".to_owned(),
        )
    })
}

fn strip_leading_slash_for_windows_drive(path: &str) -> String {
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && (bytes[0] == b'/' || bytes[0] == b'\\')
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || bytes[3] == b'/' || bytes[3] == b'\\')
    {
        return path[1..].to_owned();
    }
    path.to_owned()
}

fn parse_local_file_uri(raw_target: &str) -> Result<String, StoreRejection> {
    let after_colon = &raw_target[5..];
    let Some(after_slashes) = after_colon.strip_prefix("//") else {
        return Err(StoreRejection::InvalidArgs(format!(
            "subdocument target `{raw_target}` must be a local `file:///` URI"
        )));
    };
    let (raw_host, raw_rest) = match after_slashes.find(['/', '\\']) {
        Some(idx) => (&after_slashes[..idx], &after_slashes[idx..]),
        None => (after_slashes, ""),
    };
    let host = percent_decode_utf8(raw_host, true)?;
    if host.contains(['/', '\\']) || (!host.is_empty() && !host.eq_ignore_ascii_case("localhost")) {
        return Err(StoreRejection::InvalidArgs(format!(
            "subdocument URI `{raw_target}` cannot reference a non-local host"
        )));
    }
    if raw_rest.is_empty() || raw_rest == "/" || raw_rest == "\\" {
        return Err(StoreRejection::InvalidArgs(format!(
            "subdocument URI `{raw_target}` has an empty path"
        )));
    }
    if starts_with_unc_or_mixed_sep(raw_rest) {
        return Err(StoreRejection::InvalidArgs(format!(
            "subdocument URI `{raw_target}` cannot reference a UNC path"
        )));
    }
    let rest = percent_decode_utf8(raw_rest, true)?;
    if starts_with_unc_or_mixed_sep(&rest) {
        return Err(StoreRejection::InvalidArgs(format!(
            "subdocument URI `{raw_target}` cannot reference a UNC path"
        )));
    }
    let stripped = strip_leading_slash_for_windows_drive(&rest);
    if stripped == "/" || stripped == "\\" || stripped.is_empty() {
        return Err(StoreRejection::InvalidArgs(format!(
            "subdocument URI `{raw_target}` has an empty path"
        )));
    }
    Ok(stripped)
}

fn normalize_path_separators(raw: &str) -> String {
    let sep = std::path::MAIN_SEPARATOR;
    let mut out = String::with_capacity(raw.len());
    let mut prev_sep = false;
    for ch in raw.chars() {
        if ch == '/' || ch == '\\' {
            if !prev_sep {
                out.push(sep);
                prev_sep = true;
            }
        } else {
            out.push(ch);
            prev_sep = false;
        }
    }
    out
}

/// Decodes a `<w:subDoc>` target string (`file:///` URI or relative/local path with `%XX` UTF-8 escapes)
/// into a normalized [`PathBuf`], allowing `..` segments for caller `PathSandbox` confinement checks
/// while rejecting control/non-XML characters, UNC shares, non-`file` URIs, and reserved DOS devices.
pub fn decode_subdoc_target_to_path(raw_target: &str) -> Result<PathBuf, StoreRejection> {
    if raw_target.is_empty() || raw_target.len() > MAX_SUBDOC_TARGET_LEN {
        return Err(StoreRejection::InvalidArgs(format!(
            "subdocument target length must be in 1..={MAX_SUBDOC_TARGET_LEN}"
        )));
    }
    if raw_target.chars().any(char::is_control) || !is_valid_xml_text(raw_target) {
        return Err(StoreRejection::InvalidArgs(
            "subdocument target contains forbidden control or non-XML characters".to_owned(),
        ));
    }
    if starts_with_unc_or_mixed_sep(raw_target) {
        return Err(StoreRejection::InvalidArgs(format!(
            "subdocument target `{raw_target}` cannot be a UNC path"
        )));
    }

    let decoded = if raw_target
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("file:"))
    {
        parse_local_file_uri(raw_target)?
    } else if raw_target.contains("://") || extract_uri_scheme(raw_target).is_some() {
        return Err(StoreRejection::InvalidArgs(format!(
            "subdocument target `{raw_target}` uses an unsupported URI scheme"
        )));
    } else {
        percent_decode_utf8(raw_target, false)?
    };

    if decoded.is_empty() || decoded.len() > MAX_SUBDOC_TARGET_LEN {
        return Err(StoreRejection::InvalidArgs(format!(
            "subdocument target length must be in 1..={MAX_SUBDOC_TARGET_LEN}"
        )));
    }
    if decoded.chars().any(char::is_control) || !is_valid_xml_text(&decoded) {
        return Err(StoreRejection::InvalidArgs(
            "subdocument target contains forbidden control or non-XML characters".to_owned(),
        ));
    }
    if starts_with_unc_or_mixed_sep(&decoded)
        || decoded.contains("://")
        || has_disallowed_colon(&decoded)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "subdocument target `{raw_target}` cannot be a UNC, URL, or device path"
        )));
    }

    let mut has_non_empty_seg = false;
    for seg in decoded.split(['/', '\\']) {
        if !seg.is_empty() {
            has_non_empty_seg = true;
        }
        if is_reserved_dos_device(seg) {
            return Err(StoreRejection::InvalidArgs(format!(
                "subdocument target `{raw_target}` contains disallowed segment `{seg}`"
            )));
        }
    }
    if !has_non_empty_seg {
        return Err(StoreRejection::InvalidArgs(format!(
            "subdocument target `{raw_target}` has no path segments"
        )));
    }

    Ok(PathBuf::from(normalize_path_separators(&decoded)))
}

/// Percent-encodes spaces and URI-unsafe bytes in `path_str` while preserving `/`, `:`, `.`,
/// `-`, `_`, `~`, ASCII alphanumerics, and normalizing `\` separators to `/`.
#[must_use]
pub fn encode_subdoc_target_uri(path_str: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(path_str.len());
    for &b in path_str.as_bytes() {
        if b == b'\\' {
            out.push('/');
        } else if b.is_ascii_alphanumeric()
            || matches!(b, b'/' | b':' | b'.' | b'-' | b'_' | b'~')
        {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

/// Validates a `<w:subDoc>` external target path (non-empty, bounded, XML-safe, non-UNC, no NUL/DOS device).
///
/// Accepts valid Word targets including `%XX`-escaped names, sandbox-checked relative `..` segments,
/// and local `file:///` URIs; callers enforce directory confinement via `PathSandbox`.
pub fn validate_subdoc_target_path(target_path: &str) -> Result<(), StoreRejection> {
    decode_subdoc_target_to_path(target_path).map(|_| ())
}

fn is_subdoc_elem(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::SubDoc || elem.is_wml("subDoc")
}

fn collect_body_subdocs<'a>(elem: &'a OoxmlElement, depth: usize, out: &mut Vec<&'a OoxmlElement>) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("sectPr") {
            continue;
        }
        if is_subdoc_elem(ce) {
            out.push(ce);
        } else {
            collect_body_subdocs(ce, depth + 1, out);
        }
    }
}

/// Inspects `<w:subDoc r:id="..."/>` entries in `w:body` and resolves verbatim `External` targets
/// from `REL_TYPE_SUBDOCUMENT` relationships without performing filesystem I/O.
#[must_use]
pub fn list_master_subdocs(pkg: &OoxmlPackage) -> Vec<MasterSubDocEntry> {
    let main_id = pkg.main_part_id();
    let Some(body) = find_body(pkg.main_part()).ok() else {
        return Vec::new();
    };
    let mut elems = Vec::new();
    collect_body_subdocs(body, 0, &mut elems);

    let mut out = Vec::with_capacity(elems.len());
    for elem in elems {
        let Some(rel_id) = elem.attr(&XmlNamespace::Rels, "id") else {
            continue;
        };
        let Some(rel) = pkg.relationships().find_by_id(Some(main_id), rel_id) else {
            continue;
        };
        if rel.rel_type != REL_TYPE_SUBDOCUMENT || rel.target_mode != TargetMode::External {
            continue;
        }
        out.push(MasterSubDocEntry {
            rel_id: rel.id.clone(),
            target_path: rel.raw_target.clone(),
            node_id: elem.id,
            order: out.len(),
        });
    }
    out
}

fn subtree_has_subdoc(elem: &OoxmlElement, depth: usize) -> bool {
    if depth > MAX_WALK_DEPTH {
        return false;
    }
    if is_subdoc_elem(elem) {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| subtree_has_subdoc(ce, depth + 1))
}

/// Returns `true` when `pkg` contains any `<w:subDoc>` element or `REL_TYPE_SUBDOCUMENT` relationship.
#[must_use]
pub fn package_has_subdocs(pkg: &OoxmlPackage) -> bool {
    pkg.relationships()
        .all()
        .any(|rel| rel.rel_type == REL_TYPE_SUBDOCUMENT)
        || subtree_has_subdoc(&pkg.main_part().root, 0)
}

/// Computes the aggregate expanded byte payload across all modeled XML and raw parts in `pkg`.
pub fn package_expanded_bytes(pkg: &OoxmlPackage) -> Result<usize, StoreError> {
    let mut total: usize = 0;
    for bytes in pkg.raw_parts().values() {
        total = total.saturating_add(bytes.len());
    }
    for part in pkg.parts().values() {
        let xml_bytes = serialize_ooxml_part(part)?;
        total = total.saturating_add(xml_bytes.len());
    }
    Ok(total)
}

fn ensure_part_rels_binding(part: &mut OoxmlPart) {
    let bindings = part.root.namespace_bindings();
    let has_rels = bindings
        .iter()
        .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels);
    let has_conflict = !has_rels && bindings.iter().any(|b| b.prefix == "r");
    if has_rels || has_conflict {
        return;
    }
    let mut next_bindings = bindings.to_vec();
    next_bindings.push(NamespaceBinding {
        prefix: "r".to_owned(),
        namespace: XmlNamespace::Rels,
    });
    let custom_prefix = part
        .root
        .meta
        .as_deref()
        .and_then(|m| m.custom_prefix.clone());
    part.root = Arc::new(OoxmlElement {
        id: part.root.id,
        kind: part.root.kind,
        prefix_tag: part.root.prefix_tag,
        namespace: part.root.namespace.clone(),
        local_name: Arc::clone(&part.root.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(next_bindings)),
        attributes: part.root.attributes.clone(),
        children: part.root.children.clone(),
    });
}

fn make_subdoc_element(
    id: NodeId,
    rel_id: &str,
    builder: &WmlBuilder,
    bind_rels_here: bool,
) -> Arc<OoxmlElement> {
    let bindings = if bind_rels_here {
        vec![NamespaceBinding {
            prefix: "r".to_owned(),
            namespace: XmlNamespace::Rels,
        }]
    } else {
        Vec::new()
    };
    Arc::new(OoxmlElement {
        id,
        kind: NodeKind::SubDoc,
        prefix_tag: builder.prefix_tag,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("subDoc"),
        meta: ElementMeta::from_parts(builder.custom_prefix.clone(), Arc::from(bindings)),
        attributes: Box::new([OoxmlAttribute {
            namespace: XmlNamespace::Rels,
            local_name: Arc::from("id"),
            prefix: Some(Arc::from("r")),
            value: Box::from(rel_id),
        }]),
        children: Box::new([]),
    })
}

fn body_has_r_conflict(root: &OoxmlElement) -> bool {
    let bindings = root.namespace_bindings();
    !bindings
        .iter()
        .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels)
        && bindings.iter().any(|b| b.prefix == "r")
}

fn para_has_non_ppr_content(para: &OoxmlElement) -> bool {
    para.children.iter().any(|c| match c {
        OoxmlNode::Element(ce) => !ce.is_wml("pPr"),
        OoxmlNode::Text(t) => !t.value.trim().is_empty(),
    })
}

fn collect_para_subdocs_in_p<'a>(
    elem: &'a OoxmlElement,
    depth: usize,
    out: &mut Vec<&'a OoxmlElement>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::Paragraph || ce.is_wml("p") {
            continue;
        }
        if is_subdoc_elem(ce) {
            out.push(ce);
        } else {
            collect_para_subdocs_in_p(ce, depth + 1, out);
        }
    }
}

/// Executes [`crate::ops::LifecycleOp::InsertSubDocument`].
pub(crate) fn apply_insert_subdocument(
    pkg: &mut OoxmlPackage,
    insert_after_block_id: Option<NodeId>,
    target_path: &str,
) -> Result<LifecycleSummary, StoreRejection> {
    validate_subdoc_target_path(target_path)?;
    if list_master_subdocs(pkg).len() >= MAX_MASTER_SUBDOCS {
        return Err(StoreRejection::InvalidArgs(format!(
            "master document cannot exceed {MAX_MASTER_SUBDOCS} subdocuments"
        )));
    }

    let main_id = pkg.main_part_id().clone();
    let mut main_part = pkg.main_part().clone();
    let body = find_body(&main_part)?.clone();

    let insert_idx = match insert_after_block_id {
        Some(after_id) => {
            let pos = body
                .children
                .iter()
                .position(|n| {
                    n.as_element()
                        .is_some_and(|e| e.id == after_id && !e.is_wml("sectPr"))
                })
                .ok_or(StoreRejection::NodeNotFound)?;
            pos + 1
        }
        None => body
            .children
            .iter()
            .rposition(|n| n.as_element().is_some_and(|e| e.is_wml("sectPr")))
            .unwrap_or(body.children.len()),
    };

    let rel_id = add_relationship(
        pkg,
        Some(&main_id),
        REL_TYPE_SUBDOCUMENT,
        target_path,
        TargetMode::External,
    )
    .map_err(map_store_err)?;

    ensure_part_rels_binding(&mut main_part);
    let bind_rels_here = body_has_r_conflict(&main_part.root);
    let builder = WmlBuilder::for_part(&main_part);
    let mut alloc = NodeIdAllocator::from_part(&main_part);
    let para_id = alloc.alloc();
    let subdoc_id = alloc.alloc();
    let subdoc_elem = make_subdoc_element(subdoc_id, &rel_id, &builder, bind_rels_here);
    let para_elem = builder.elem(
        para_id,
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(subdoc_elem)],
    );

    let mut next_body_children = body.children.to_vec();
    next_body_children.insert(insert_idx, OoxmlNode::Element(para_elem));
    let updated_body = body.with_children(next_body_children);
    let index = crate::tree::PartIndex::build(&main_part);
    let updated_main = replace_element_in_part(&main_part, &index, body.id, updated_body)?;
    ensure_part(pkg, updated_main).map_err(map_store_err)?;

    let mut touched = vec![main_id.clone()];
    if let Ok(rels_id) = rels_part_for(Some(&main_id)) {
        push_unique_part(&mut touched, rels_id);
    }
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: vec![para_id, subdoc_id],
        created_nodes: vec![para_id, subdoc_id],
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn remove_subdoc_from_elem(
    elem: &Arc<OoxmlElement>,
    rel_id: &str,
    deleted: &mut Vec<NodeId>,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_WALK_DEPTH {
        return Arc::clone(elem);
    }
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if is_subdoc_elem(ce) && ce.attr(&XmlNamespace::Rels, "id") == Some(rel_id) {
            deleted.push(ce.id);
            changed = true;
            continue;
        }
        let updated = remove_subdoc_from_elem(ce, rel_id, deleted, depth + 1);
        if !Arc::ptr_eq(&updated, ce) {
            changed = true;
            if (updated.kind == NodeKind::Paragraph || updated.is_wml("p"))
                && !para_has_non_ppr_content(&updated)
            {
                deleted.push(ce.id);
                continue;
            }
        }
        next_children.push(OoxmlNode::Element(updated));
    }
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

/// Executes [`crate::ops::LifecycleOp::RemoveSubDocument`].
pub(crate) fn apply_remove_subdocument(
    pkg: &mut OoxmlPackage,
    rel_id: &str,
) -> Result<LifecycleSummary, StoreRejection> {
    validate_ncname("subdocument relId", rel_id)?;
    let main_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part().clone();
    let body = find_body(&main_part)?.clone();

    let mut deleted_nodes = Vec::new();
    let updated_body = remove_subdoc_from_elem(&body, rel_id, &mut deleted_nodes, 0);
    let rel_existed = pkg
        .relationships()
        .find_by_id(Some(&main_id), rel_id)
        .is_some_and(|r| r.rel_type == REL_TYPE_SUBDOCUMENT);

    if deleted_nodes.is_empty() && !rel_existed {
        return Err(StoreRejection::NodeNotFound);
    }

    let mut touched = Vec::new();
    if !deleted_nodes.is_empty() {
        let index = crate::tree::PartIndex::build(&main_part);
        let updated_main = replace_element_in_part(&main_part, &index, body.id, updated_body)?;
        ensure_part(pkg, updated_main).map_err(map_store_err)?;
        push_unique_part(&mut touched, main_id.clone());
    }
    if rel_existed {
        remove_relationship(pkg, Some(&main_id), rel_id).map_err(map_store_err)?;
        if let Ok(rels_id) = rels_part_for(Some(&main_id)) {
            push_unique_part(&mut touched, rels_id);
        }
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes,
        touched_parts: touched,
    })
}

/// Executes [`crate::ops::LifecycleOp::ReorderSubDocuments`].
pub(crate) fn apply_reorder_subdocuments(
    pkg: &mut OoxmlPackage,
    rel_ids: &[String],
) -> Result<LifecycleSummary, StoreRejection> {
    let current = list_master_subdocs(pkg);
    if current.len() != rel_ids.len() {
        return Err(StoreRejection::InvalidArgs(format!(
            "reorder rel_ids count ({}) must match subdocument count ({})",
            rel_ids.len(),
            current.len()
        )));
    }
    let current_set: BTreeSet<&str> = current.iter().map(|e| e.rel_id.as_str()).collect();
    let mut requested_set: BTreeSet<&str> = BTreeSet::new();
    for id in rel_ids {
        validate_ncname("subdocument relId", id)?;
        if !current_set.contains(id.as_str()) || !requested_set.insert(id.as_str()) {
            return Err(StoreRejection::InvalidArgs(format!(
                "invalid or duplicate subdocument relId `{id}` in reorder request"
            )));
        }
    }
    if current
        .iter()
        .map(|e| e.rel_id.as_str())
        .eq(rel_ids.iter().map(String::as_str))
    {
        return Ok(LifecycleSummary {
            story: StoryScope::Body,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let main_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part().clone();
    let body = find_body(&main_part)?.clone();

    let mut subdoc_by_rel: BTreeMap<String, Arc<OoxmlElement>> = BTreeMap::new();
    let mut slot_indices = Vec::with_capacity(current.len());
    for (idx, node) in body.children.iter().enumerate() {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if is_subdoc_elem(ce)
            && let Some(rid) = ce.attr(&XmlNamespace::Rels, "id")
            && current_set.contains(rid)
        {
            subdoc_by_rel.insert(rid.to_owned(), Arc::clone(ce));
            slot_indices.push(idx);
        } else if ce.kind == NodeKind::Paragraph || ce.is_wml("p") {
            let mut inner = Vec::new();
            collect_para_subdocs_in_p(ce, 0, &mut inner);
            let matching: Vec<&str> = inner
                .iter()
                .filter_map(|e| e.attr(&XmlNamespace::Rels, "id"))
                .filter(|rid| current_set.contains(rid))
                .collect();
            if matching.len() == 1 {
                subdoc_by_rel.insert(matching[0].to_owned(), Arc::clone(ce));
                slot_indices.push(idx);
            }
        }
    }
    if slot_indices.len() != rel_ids.len() {
        return Err(StoreRejection::InvalidOperation(
            "cannot reorder subdocuments nested inside non-body wrappers".to_owned(),
        ));
    }

    let mut next_children = body.children.to_vec();
    let mut dirty_nodes = Vec::with_capacity(rel_ids.len());
    for (slot_pos, target_rid) in slot_indices.into_iter().zip(rel_ids.iter()) {
        let elem = subdoc_by_rel
            .get(target_rid)
            .ok_or(StoreRejection::NodeNotFound)?;
        dirty_nodes.push(elem.id);
        next_children[slot_pos] = OoxmlNode::Element(Arc::clone(elem));
    }

    let updated_body = body.with_children(next_children);
    let index = crate::tree::PartIndex::build(&main_part);
    let updated_main = replace_element_in_part(&main_part, &index, body.id, updated_body)?;
    ensure_part(pkg, updated_main).map_err(map_store_err)?;

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![main_id],
    })
}

enum RawParaSplitPiece {
    Runs(Vec<OoxmlNode>),
    Subdoc(NodeId),
}

enum HoistedParaPiece {
    Paragraph(Arc<OoxmlElement>),
    Subdoc(NodeId),
}

fn clone_ppr_for_split(
    ppr: &OoxmlElement,
    keep_sect_pr: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let cloned = adapt_element_fresh(ppr, builder, alloc);
    if keep_sect_pr {
        return Some(cloned);
    }
    let filtered: Vec<OoxmlNode> = cloned
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
        .cloned()
        .collect();
    if filtered.is_empty() && cloned.attributes.is_empty() {
        None
    } else {
        Some(cloned.with_children(filtered))
    }
}

fn nodes_have_non_ws_content(nodes: &[OoxmlNode]) -> bool {
    nodes.iter().any(|n| match n {
        OoxmlNode::Element(_) => true,
        OoxmlNode::Text(t) => !t.value.trim().is_empty(),
    })
}

fn split_para_around_subdocs<F>(
    para: &OoxmlElement,
    is_target_subdoc: F,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Vec<HoistedParaPiece>>
where
    F: Fn(&OoxmlElement) -> bool,
{
    if para.kind != NodeKind::Paragraph && !para.is_wml("p") {
        return None;
    }
    let has_target = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| is_subdoc_elem(c) && is_target_subdoc(c));
    if !has_target {
        return None;
    }

    let ppr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .map(Arc::as_ref);

    let mut raw_pieces = Vec::new();
    let mut pending = Vec::new();
    for child in &para.children {
        if let Some(ce) = child.as_element() {
            if ce.is_wml("pPr") {
                continue;
            }
            if is_subdoc_elem(ce) && is_target_subdoc(ce) {
                if nodes_have_non_ws_content(&pending) {
                    raw_pieces.push(RawParaSplitPiece::Runs(std::mem::take(&mut pending)));
                } else {
                    pending.clear();
                }
                raw_pieces.push(RawParaSplitPiece::Subdoc(ce.id));
                continue;
            }
        }
        pending.push(child.clone());
    }
    if nodes_have_non_ws_content(&pending) {
        raw_pieces.push(RawParaSplitPiece::Runs(pending));
    }

    let total = raw_pieces.len();
    let mut out = Vec::with_capacity(total);
    for (idx, piece) in raw_pieces.into_iter().enumerate() {
        match piece {
            RawParaSplitPiece::Subdoc(id) => out.push(HoistedParaPiece::Subdoc(id)),
            RawParaSplitPiece::Runs(runs) => {
                let is_last = idx + 1 == total;
                let mut children = Vec::with_capacity(runs.len() + 1);
                if let Some(ppr_elem) = ppr
                    && let Some(cloned_ppr) = clone_ppr_for_split(ppr_elem, is_last, builder, alloc)
                {
                    children.push(OoxmlNode::Element(cloned_ppr));
                }
                children.extend(runs);
                let custom_prefix = para.meta.as_deref().and_then(|m| m.custom_prefix.clone());
                let p_elem = Arc::new(OoxmlElement {
                    id: alloc.alloc(),
                    kind: NodeKind::Paragraph,
                    prefix_tag: para.prefix_tag,
                    namespace: para.namespace.clone(),
                    local_name: Arc::clone(&para.local_name),
                    meta: ElementMeta::from_parts(
                        custom_prefix,
                        Arc::from(para.namespace_bindings().to_vec()),
                    ),
                    attributes: para.attributes.clone(),
                    children: children.into_boxed_slice(),
                });
                out.push(HoistedParaPiece::Paragraph(p_elem));
            }
        }
    }
    Some(out)
}

fn build_hoisted_rest_tail(
    remaining_pieces: &[HoistedParaPiece],
    parent_rest: &[OoxmlNode],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut tail = Vec::with_capacity(remaining_pieces.len() + parent_rest.len());
    for piece in remaining_pieces {
        match piece {
            HoistedParaPiece::Paragraph(p) => tail.push(OoxmlNode::Element(Arc::clone(p))),
            HoistedParaPiece::Subdoc(_) => {
                // Non-sect placeholder so `has_following` accurately reflects a subsequent subdoc.
                let placeholder = builder.elem(
                    alloc.alloc(),
                    NodeKind::Paragraph,
                    "p",
                    Vec::new(),
                    Vec::new(),
                );
                tail.push(OoxmlNode::Element(placeholder));
            }
        }
    }
    tail.extend(parent_rest.iter().cloned());
    tail
}

/// Executes [`crate::ops::LifecycleOp::ReplaceSubDocumentWithBlocks`].
pub(crate) fn apply_replace_subdocument_with_blocks(
    pkg: &mut OoxmlPackage,
    rel_id: &str,
    subdoc_package: &OoxmlPackage,
    insert_section_break: bool,
) -> Result<LifecycleSummary, StoreRejection> {
    validate_ncname("subdocument relId", rel_id)?;
    if package_has_subdocs(subdoc_package) {
        return Err(StoreRejection::InvalidOperation(
            "nested subdocument recursion is forbidden".to_owned(),
        ));
    }
    let agg_bytes = package_expanded_bytes(pkg)
        .map_err(map_store_err)?
        .saturating_add(package_expanded_bytes(subdoc_package).map_err(map_store_err)?);
    if agg_bytes > MAX_MASTER_AGGREGATE_BYTES {
        return Err(StoreRejection::InvalidArgs(format!(
            "master aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes"
        )));
    }

    let entries = list_master_subdocs(pkg);
    let target_entry = entries
        .into_iter()
        .find(|e| e.rel_id == rel_id)
        .ok_or(StoreRejection::NodeNotFound)?;

    let before_parts: BTreeMap<PartId, OoxmlPart> = pkg.parts().clone();
    let before_raw: BTreeMap<PartId, Vec<u8>> = pkg.raw_parts().clone();
    let mut bookmarks = BookmarkAllocator::from_package(pkg);
    let mut main_alloc = NodeIdAllocator::from_part(pkg.main_part());
    let merged = merge_single_subdoc(
        pkg,
        subdoc_package,
        target_entry.order,
        &mut bookmarks,
        &mut main_alloc,
    )
    .map_err(map_store_err)?;

    let main_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part().clone();
    let body = find_body(&main_part)?.clone();
    let trailing_sect = body_sect_pr(&body).cloned();
    let builder = WmlBuilder::for_part(&main_part);

    let mut replaced = false;
    let mut created_nodes = Vec::new();
    let mut deleted_nodes = vec![target_entry.node_id];
    let mut next_children = Vec::with_capacity(body.children.len() + merged.blocks.len() + 2);
    let mut replacement_body_sect: Option<Arc<OoxmlElement>> = None;
    let mut skip_next_empty_sect = false;
    for (idx, node) in body.children.iter().enumerate() {
        if skip_next_empty_sect {
            skip_next_empty_sect = false;
            if is_empty_sect_para(node) {
                continue;
            }
        }
        let Some(ce) = node.as_element() else {
            next_children.push(node.clone());
            continue;
        };
        if !replaced && is_subdoc_elem(ce) && ce.attr(&XmlNamespace::Rels, "id") == Some(rel_id) {
            replaced = true;
            let mut sub_ctx = SubdocSlotCtx {
                insert_breaks: insert_section_break,
                master_trailing_sect: trailing_sect.as_deref(),
                builder: &builder,
                alloc: &mut main_alloc,
            };
            let rest = &body.children[idx + 1..];
            let outcome = emit_subdoc_replacement_into_body(
                &merged,
                rest,
                &mut next_children,
                &mut sub_ctx,
                true,
            );
            created_nodes.extend(outcome.created_ids);
            replacement_body_sect = outcome.body_trailing_sect;
            skip_next_empty_sect = outcome.skip_next_empty_sect;
            continue;
        }
        if !replaced
            && let Some(pieces) = split_para_around_subdocs(
                ce,
                |sub_ce| sub_ce.attr(&XmlNamespace::Rels, "id") == Some(rel_id),
                &builder,
                &mut main_alloc,
            )
        {
            replaced = true;
            deleted_nodes.push(ce.id);
            let parent_rest = &body.children[idx + 1..];
            for (p_idx, piece) in pieces.iter().enumerate() {
                match piece {
                    HoistedParaPiece::Paragraph(p) => {
                        created_nodes.push(p.id);
                        next_children.push(OoxmlNode::Element(Arc::clone(p)));
                    }
                    HoistedParaPiece::Subdoc(_) => {
                        let tail_owned;
                        let rest = if p_idx + 1 == pieces.len() {
                            parent_rest
                        } else {
                            tail_owned = build_hoisted_rest_tail(
                                &pieces[p_idx + 1..],
                                parent_rest,
                                &builder,
                                &mut main_alloc,
                            );
                            &tail_owned
                        };
                        let mut sub_ctx = SubdocSlotCtx {
                            insert_breaks: insert_section_break,
                            master_trailing_sect: trailing_sect.as_deref(),
                            builder: &builder,
                            alloc: &mut main_alloc,
                        };
                        let outcome = emit_subdoc_replacement_into_body(
                            &merged,
                            rest,
                            &mut next_children,
                            &mut sub_ctx,
                            true,
                        );
                        created_nodes.extend(outcome.created_ids);
                        replacement_body_sect = outcome.body_trailing_sect;
                        skip_next_empty_sect = outcome.skip_next_empty_sect;
                    }
                }
            }
            continue;
        }
        if ce.is_wml("sectPr")
            && let Some(new_sect) = replacement_body_sect.take()
        {
            created_nodes.push(new_sect.id);
            next_children.push(OoxmlNode::Element(new_sect));
            continue;
        }
        next_children.push(node.clone());
    }
    if let Some(new_sect) = replacement_body_sect.take() {
        created_nodes.push(new_sect.id);
        next_children.push(OoxmlNode::Element(new_sect));
    }

    if !replaced {
        return Err(StoreRejection::InvalidOperation(
            "cannot unlink subdocument nested inside non-body wrappers".to_owned(),
        ));
    }

    let updated_body = body.with_children(next_children);
    let index = crate::tree::PartIndex::build(&main_part);
    let mut updated_main = replace_element_in_part(&main_part, &index, body.id, updated_body)?;
    ensure_part_rels_binding(&mut updated_main);
    ensure_part(pkg, updated_main).map_err(map_store_err)?;
    remove_relationship(pkg, Some(&main_id), rel_id).map_err(map_store_err)?;
    gc_unreferenced_main_hf_parts(pkg).map_err(map_store_err)?;
    validate_package_invariants(pkg).map_err(map_store_err)?;

    let mut touched = vec![main_id];
    for (pid, part) in pkg.parts() {
        if before_parts.get(pid).is_none_or(|old| old != part) {
            push_unique_part(&mut touched, pid.clone());
        }
    }
    for pid in before_parts.keys() {
        if !pkg.parts().contains_key(pid) {
            push_unique_part(&mut touched, pid.clone());
        }
    }
    for (pid, bytes) in pkg.raw_parts() {
        if before_raw.get(pid).is_none_or(|old| old != bytes) {
            push_unique_part(&mut touched, pid.clone());
        }
    }
    for pid in before_raw.keys() {
        if !pkg.raw_parts().contains_key(pid) {
            push_unique_part(&mut touched, pid.clone());
        }
    }
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes,
        deleted_nodes,
        touched_parts: touched,
    })
}

/// Deterministically merges `subdocs` into `master`, replacing `<w:subDoc>` entries in order
/// and returning both the assembled package and exact [`ExpandedSubdocProjection`] spans.
pub fn merge_subdocs_into_master_with_spans(
    master: &OoxmlPackage,
    subdocs: &[(&str, &OoxmlPackage)],
    insert_chapter_section_breaks: bool,
) -> Result<(OoxmlPackage, Vec<ExpandedSubdocProjection>), StoreError> {
    let entries = list_master_subdocs(master);
    if entries.len() > MAX_MASTER_SUBDOCS || subdocs.len() > MAX_MASTER_SUBDOCS {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!("master document chapters exceed limit of {MAX_MASTER_SUBDOCS}"),
        )));
    }
    let resolved_pairs = match_subdocs_to_entries(&entries, subdocs)?;

    let mut total_bytes = package_expanded_bytes(master)?;
    for (_, sub_pkg) in &resolved_pairs {
        if package_has_subdocs(sub_pkg) {
            return Err(StoreError::InvalidArgs(
                "nested subdocument recursion is forbidden".to_owned(),
            ));
        }
        total_bytes = total_bytes.saturating_add(package_expanded_bytes(sub_pkg)?);
        if total_bytes > MAX_MASTER_AGGREGATE_BYTES {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!(
                    "master document aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes"
                ),
            )));
        }
    }

    let mut out_pkg = master.clone();
    let mut bookmarks = BookmarkAllocator::from_package(&out_pkg);
    let mut alloc = NodeIdAllocator::from_part(out_pkg.main_part());
    let mut replacement_blocks: BTreeMap<NodeId, MergedSubdocBlocks> = BTreeMap::new();
    let mut entry_meta: BTreeMap<NodeId, (&str, &str)> = BTreeMap::new();

    for (entry, sub_pkg) in &resolved_pairs {
        let merged = merge_single_subdoc(
            &mut out_pkg,
            sub_pkg,
            entry.order,
            &mut bookmarks,
            &mut alloc,
        )?;
        replacement_blocks.insert(entry.node_id, merged);
        entry_meta.insert(
            entry.node_id,
            (entry.rel_id.as_str(), entry.target_path.as_str()),
        );
    }

    let main_id = out_pkg.main_part_id().clone();
    let mut main_part = out_pkg.main_part().clone();
    ensure_part_rels_binding(&mut main_part);
    let body = find_body(&main_part).map_err(map_rej_to_store_err)?.clone();
    let trailing_sect = body_sect_pr(&body).cloned();
    let builder = WmlBuilder::for_part(&main_part);

    let body_arc = Arc::clone(&body);
    let mut spans_by_node: BTreeMap<NodeId, ExpandedSubdocProjection> = BTreeMap::new();
    let mut replace_ctx = ReplaceSubdocsCtx {
        replacements: &replacement_blocks,
        entry_meta: &entry_meta,
        spans_out: &mut spans_by_node,
        insert_breaks: insert_chapter_section_breaks,
        trailing_sect: trailing_sect.as_deref(),
        builder: &builder,
        alloc: &mut alloc,
    };
    let next_body = replace_subdocs_in_elem(&body_arc, &mut replace_ctx, 0);
    let index = crate::tree::PartIndex::build(&main_part);
    let updated_main = replace_element_in_part(&main_part, &index, body.id, next_body)
        .map_err(map_rej_to_store_err)?;
    ensure_part(&mut out_pkg, updated_main)?;

    let subdoc_rids: Vec<String> = out_pkg
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_SUBDOCUMENT)
        .map(|r| r.id.clone())
        .collect();
    for rid in subdoc_rids {
        remove_relationship(&mut out_pkg, Some(&main_id), &rid)?;
    }
    gc_unreferenced_main_hf_parts(&mut out_pkg)?;

    if package_expanded_bytes(&out_pkg)? > MAX_MASTER_AGGREGATE_BYTES {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!("assembled book exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes"),
        )));
    }
    validate_package_invariants(&out_pkg)?;

    let mut ordered_spans = Vec::with_capacity(entries.len());
    for entry in &entries {
        if let Some(span) = spans_by_node.remove(&entry.node_id) {
            ordered_spans.push(span);
        }
    }
    Ok((out_pkg, ordered_spans))
}

/// Deterministically merges `subdocs` into `master`, replacing `<w:subDoc>` entries in order,
/// remapping conflicting IDs/parts, merging styles/numbering/bibliography/bookmarks, and validating invariants.
pub fn assemble_master_document(
    master: &OoxmlPackage,
    subdocs: &[(&str, &OoxmlPackage)],
    insert_chapter_section_breaks: bool,
) -> Result<OoxmlPackage, StoreError> {
    merge_subdocs_into_master_with_spans(master, subdocs, insert_chapter_section_breaks)
        .map(|(pkg, _)| pkg)
}

fn match_subdocs_to_entries<'a, 'b>(
    entries: &'b [MasterSubDocEntry],
    subdocs: &[(&str, &'a OoxmlPackage)],
) -> Result<Vec<(&'b MasterSubDocEntry, &'a OoxmlPackage)>, StoreError> {
    let mut out = Vec::with_capacity(entries.len());
    for (idx, entry) in entries.iter().enumerate() {
        let matched = if subdocs.len() == entries.len()
            && (subdocs[idx].0 == entry.rel_id || subdocs[idx].0 == entry.target_path)
        {
            Some(subdocs[idx].1)
        } else {
            subdocs
                .iter()
                .find(|(k, _)| *k == entry.rel_id)
                .or_else(|| subdocs.iter().find(|(k, _)| *k == entry.target_path))
                .map(|(_, pkg)| *pkg)
        };
        let pkg = matched.ok_or_else(|| {
            StoreError::InvalidArgs(format!(
                "missing subdocument package for `{}` ({})",
                entry.target_path, entry.rel_id
            ))
        })?;
        out.push((entry, pkg));
    }
    Ok(out)
}

struct ReplaceSubdocsCtx<'a> {
    replacements: &'a BTreeMap<NodeId, MergedSubdocBlocks>,
    entry_meta: &'a BTreeMap<NodeId, (&'a str, &'a str)>,
    spans_out: &'a mut BTreeMap<NodeId, ExpandedSubdocProjection>,
    insert_breaks: bool,
    trailing_sect: Option<&'a OoxmlElement>,
    builder: &'a WmlBuilder,
    alloc: &'a mut NodeIdAllocator,
}

struct SubdocSlotCtx<'a> {
    insert_breaks: bool,
    master_trailing_sect: Option<&'a OoxmlElement>,
    builder: &'a WmlBuilder,
    alloc: &'a mut NodeIdAllocator,
}

struct SubdocSlotOutcome {
    created_ids: Vec<NodeId>,
    block_ids: Vec<NodeId>,
    leading_break_id: Option<NodeId>,
    trailing_break_id: Option<NodeId>,
    body_trailing_sect: Option<Arc<OoxmlElement>>,
    skip_next_empty_sect: bool,
}

fn is_non_empty_body_block(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    if elem.is_wml("sectPr") {
        return false;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        return elem.children.iter().any(|c| match c {
            OoxmlNode::Element(ce) => !ce.is_wml("pPr"),
            OoxmlNode::Text(t) => !t.value.trim().is_empty(),
        });
    }
    true
}

fn node_ends_with_sect_pr(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|e| {
        e.is_wml("p")
            && e.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|ppr| {
                    ppr.is_wml("pPr")
                        && ppr
                            .children
                            .iter()
                            .filter_map(OoxmlNode::as_element)
                            .any(|c| c.is_wml("sectPr"))
                })
    })
}

fn is_empty_sect_para(node: &OoxmlNode) -> bool {
    node_ends_with_sect_pr(node)
        && node.as_element().is_some_and(|e| {
            !e.children.iter().any(|c| match c {
                OoxmlNode::Element(ce) => !ce.is_wml("pPr"),
                OoxmlNode::Text(t) => !t.value.trim().is_empty(),
            })
        })
}

fn emit_subdoc_replacement_into_body(
    merged: &MergedSubdocBlocks,
    rest_children: &[OoxmlNode],
    next_children: &mut Vec<OoxmlNode>,
    ctx: &mut SubdocSlotCtx<'_>,
    at_body_root: bool,
) -> SubdocSlotOutcome {
    let mut created_ids = Vec::with_capacity(merged.blocks.len() + 2);
    let mut block_ids = Vec::with_capacity(merged.blocks.len());
    let has_preceding = next_children.iter().any(is_non_empty_body_block);
    let prev_has_sect = next_children.last().is_some_and(node_ends_with_sect_pr);
    let has_following = rest_children
        .iter()
        .any(|n| n.as_element().is_some_and(|e| !e.is_wml("sectPr")));

    let mut leading_break_id = None;
    if ctx.insert_breaks && has_preceding && !prev_has_sect {
        let brk = build_next_page_sect_paragraph(ctx.master_trailing_sect, ctx.builder, ctx.alloc);
        leading_break_id = Some(brk.id);
        created_ids.push(brk.id);
        next_children.push(OoxmlNode::Element(brk));
    }

    for blk in &merged.blocks {
        block_ids.push(blk.id);
        created_ids.push(blk.id);
        next_children.push(OoxmlNode::Element(Arc::clone(blk)));
    }

    let mut trailing_break_id = None;
    let mut body_trailing_sect = None;
    let mut skip_next_empty_sect = false;
    if ctx.insert_breaks {
        if has_following {
            let next_is_empty = rest_children.first().is_some_and(is_empty_sect_para);
            if !next_is_empty || merged.trailing_sect.is_some() {
                let ch_sect = merged.trailing_sect.as_deref().or(ctx.master_trailing_sect);
                let brk = build_next_page_sect_paragraph(ch_sect, ctx.builder, ctx.alloc);
                trailing_break_id = Some(brk.id);
                created_ids.push(brk.id);
                next_children.push(OoxmlNode::Element(brk));
                skip_next_empty_sect = next_is_empty;
            }
        } else if at_body_root && let Some(ch_sect) = merged.trailing_sect.as_deref() {
            body_trailing_sect = Some(build_body_trailing_sect(
                ch_sect,
                has_preceding,
                ctx.builder,
                ctx.alloc,
            ));
        }
    }

    SubdocSlotOutcome {
        created_ids,
        block_ids,
        leading_break_id,
        trailing_break_id,
        body_trailing_sect,
        skip_next_empty_sect,
    }
}

fn record_span_for_slot(
    ctx: &mut ReplaceSubdocsCtx<'_>,
    subdoc_node_id: NodeId,
    outcome: &SubdocSlotOutcome,
) {
    if let Some(&(rel_id, target_path)) = ctx.entry_meta.get(&subdoc_node_id) {
        ctx.spans_out.insert(
            subdoc_node_id,
            ExpandedSubdocProjection {
                rel_id: rel_id.to_owned(),
                target_path: target_path.to_owned(),
                block_ids: outcome.block_ids.clone(),
                leading_break_id: outcome.leading_break_id,
                trailing_break_id: outcome.trailing_break_id,
            },
        );
    }
}

fn replace_subdocs_in_elem(
    elem: &Arc<OoxmlElement>,
    ctx: &mut ReplaceSubdocsCtx<'_>,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_WALK_DEPTH {
        return Arc::clone(elem);
    }
    let at_body_root = depth == 0 || elem.is_wml("body");
    let mut next_children = Vec::with_capacity(elem.children.len());
    let mut final_body_sect: Option<Arc<OoxmlElement>> = None;
    let mut skip_next_empty_sect = false;

    for (idx, child) in elem.children.iter().enumerate() {
        if skip_next_empty_sect {
            skip_next_empty_sect = false;
            if is_empty_sect_para(child) {
                continue;
            }
        }
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if is_subdoc_elem(ce)
            && let Some(merged) = ctx.replacements.get(&ce.id)
        {
            let mut slot_ctx = SubdocSlotCtx {
                insert_breaks: ctx.insert_breaks,
                master_trailing_sect: ctx.trailing_sect,
                builder: ctx.builder,
                alloc: ctx.alloc,
            };
            let outcome = emit_subdoc_replacement_into_body(
                merged,
                &elem.children[idx + 1..],
                &mut next_children,
                &mut slot_ctx,
                at_body_root,
            );
            record_span_for_slot(ctx, ce.id, &outcome);
            if outcome.body_trailing_sect.is_some() {
                final_body_sect = outcome.body_trailing_sect;
            }
            skip_next_empty_sect = outcome.skip_next_empty_sect;
            continue;
        }
        if let Some(pieces) = split_para_around_subdocs(
            ce,
            |sub_ce| ctx.replacements.contains_key(&sub_ce.id),
            ctx.builder,
            ctx.alloc,
        ) {
            let parent_rest = &elem.children[idx + 1..];
            for (p_idx, piece) in pieces.iter().enumerate() {
                match piece {
                    HoistedParaPiece::Paragraph(p) => {
                        next_children.push(OoxmlNode::Element(Arc::clone(p)));
                    }
                    HoistedParaPiece::Subdoc(sub_id) => {
                        let Some(merged) = ctx.replacements.get(sub_id) else {
                            continue;
                        };
                        let tail_owned;
                        let rest = if p_idx + 1 == pieces.len() {
                            parent_rest
                        } else {
                            tail_owned = build_hoisted_rest_tail(
                                &pieces[p_idx + 1..],
                                parent_rest,
                                ctx.builder,
                                ctx.alloc,
                            );
                            &tail_owned
                        };
                        let mut slot_ctx = SubdocSlotCtx {
                            insert_breaks: ctx.insert_breaks,
                            master_trailing_sect: ctx.trailing_sect,
                            builder: ctx.builder,
                            alloc: ctx.alloc,
                        };
                        let outcome = emit_subdoc_replacement_into_body(
                            merged,
                            rest,
                            &mut next_children,
                            &mut slot_ctx,
                            at_body_root,
                        );
                        record_span_for_slot(ctx, *sub_id, &outcome);
                        if outcome.body_trailing_sect.is_some() {
                            final_body_sect = outcome.body_trailing_sect;
                        }
                        skip_next_empty_sect = outcome.skip_next_empty_sect;
                    }
                }
            }
            continue;
        }
        if at_body_root
            && ce.is_wml("sectPr")
            && let Some(body_sect) = final_body_sect.take()
        {
            next_children.push(OoxmlNode::Element(body_sect));
            continue;
        }
        let updated = replace_subdocs_in_elem(ce, ctx, depth + 1);
        next_children.push(OoxmlNode::Element(updated));
    }
    if at_body_root && let Some(body_sect) = final_body_sect.take() {
        next_children.push(OoxmlNode::Element(body_sect));
    }
    elem.with_children(next_children)
}

fn clone_sect_children(
    base_sect: Option<&OoxmlElement>,
    force_next_page: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Vec<OoxmlNode>, Vec<NamespaceBinding>) {
    let mut sect_children = match base_sect {
        Some(base) => base
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|c| !c.is_wml("sectPrChange") && !(force_next_page && c.is_wml("type")))
            .map(|c| OoxmlNode::Element(adapt_element_fresh(c, builder, alloc)))
            .collect::<Vec<_>>(),
        None => Vec::new(),
    };
    if force_next_page {
        let type_elem = builder.generic_wml(
            alloc.alloc(),
            "type",
            vec![builder.attr("val", "nextPage")],
            Vec::new(),
        );
        upsert_sect_child(&mut sect_children, "type", type_elem);
    }
    let bindings = base_sect
        .map(|b| b.namespace_bindings().to_vec())
        .unwrap_or_default();
    (sect_children, bindings)
}

fn build_body_trailing_sect(
    base_sect: &OoxmlElement,
    force_next_page: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let (sect_children, bindings) =
        clone_sect_children(Some(base_sect), force_next_page, builder, alloc);
    let sect_elem = builder.generic_wml(alloc.alloc(), "sectPr", Vec::new(), sect_children);
    attach_missing_bindings(sect_elem, &bindings)
}

fn build_next_page_sect_paragraph(
    base_sect: Option<&OoxmlElement>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let (sect_children, bindings) = clone_sect_children(base_sect, true, builder, alloc);
    let sect_elem = builder.generic_wml(alloc.alloc(), "sectPr", Vec::new(), sect_children);
    let sect_elem = attach_missing_bindings(sect_elem, &bindings);
    let ppr_elem = builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![OoxmlNode::Element(sect_elem)],
    );
    builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(ppr_elem)],
    )
}

fn adapt_element_fresh(
    elem: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let children = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) => OoxmlNode::Element(adapt_element_fresh(ce, builder, alloc)),
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
        })
        .collect::<Vec<_>>();
    let (prefix_tag, custom_prefix) = if elem.namespace == XmlNamespace::Wml {
        (builder.prefix_tag, builder.custom_prefix.clone())
    } else {
        (
            elem.prefix_tag,
            elem.meta.as_deref().and_then(|m| m.custom_prefix.clone()),
        )
    };
    let attrs: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
        .map(|a| {
            if a.namespace == XmlNamespace::Wml {
                builder.attr(&a.local_name, a.value.as_ref())
            } else {
                a.clone()
            }
        })
        .collect();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(elem.namespace_bindings().to_vec())),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

struct BookmarkAllocator {
    used_ids: BTreeSet<i64>,
    next_id: i64,
    used_names: BTreeSet<String>,
}

impl BookmarkAllocator {
    fn from_package(pkg: &OoxmlPackage) -> Self {
        let mut alloc = Self {
            used_ids: BTreeSet::new(),
            next_id: 1,
            used_names: BTreeSet::new(),
        };
        for part in pkg.parts().values() {
            alloc.scan_elem(&part.root, 0);
        }
        alloc
    }

    fn scan_elem(&mut self, elem: &OoxmlElement, depth: usize) {
        if depth > MAX_WALK_DEPTH {
            return;
        }
        if elem.kind == NodeKind::BookmarkStart || elem.is_wml("bookmarkStart") {
            if let Some(id) = elem
                .wml_attr("id")
                .and_then(|v| parse_i64_bytes(v.as_bytes()))
            {
                self.used_ids.insert(id);
                if id >= self.next_id {
                    self.next_id = id.saturating_add(1);
                }
            }
            if let Some(name) = elem.wml_attr("name") {
                self.used_names.insert(name.to_ascii_lowercase());
            }
        } else if (elem.kind == NodeKind::BookmarkEnd || elem.is_wml("bookmarkEnd"))
            && let Some(id) = elem
                .wml_attr("id")
                .and_then(|v| parse_i64_bytes(v.as_bytes()))
        {
            self.used_ids.insert(id);
            if id >= self.next_id {
                self.next_id = id.saturating_add(1);
            }
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                self.scan_elem(ce, depth + 1);
            }
        }
    }

    fn allocate_id(&mut self, preferred: Option<&str>) -> String {
        if let Some(raw) = preferred
            && let Some(parsed) = parse_i64_bytes(raw.as_bytes())
            && self.used_ids.insert(parsed)
        {
            if parsed >= self.next_id {
                self.next_id = parsed.saturating_add(1);
            }
            return parsed.to_string();
        }
        while self.used_ids.contains(&self.next_id) {
            self.next_id = self.next_id.saturating_add(1);
        }
        let chosen = self.next_id;
        self.used_ids.insert(chosen);
        self.next_id = self.next_id.saturating_add(1);
        chosen.to_string()
    }

    fn allocate_name(&mut self, raw_name: &str, chapter_idx: usize) -> String {
        let low = raw_name.to_ascii_lowercase();
        if self.used_names.insert(low) {
            return raw_name.to_owned();
        }
        let suffix_base = format!("_ch{}", chapter_idx + 1);
        let first_cand = truncate_with_suffix(raw_name, &suffix_base, MAX_BOOKMARK_NAME_LEN);
        if self.used_names.insert(first_cand.to_ascii_lowercase()) {
            return first_cand;
        }
        let mut seq = 2usize;
        loop {
            let suffix = format!("_ch{}_{}", chapter_idx + 1, seq);
            let cand = truncate_with_suffix(raw_name, &suffix, MAX_BOOKMARK_NAME_LEN);
            if self.used_names.insert(cand.to_ascii_lowercase()) {
                return cand;
            }
            seq = seq.saturating_add(1);
        }
    }
}

fn truncate_with_suffix(base: &str, suffix: &str, max_len: usize) -> String {
    let keep = max_len.saturating_sub(suffix.len());
    let mut end = 0usize;
    for (idx, ch) in base.char_indices() {
        if idx + ch.len_utf8() <= keep {
            end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    let mut out = base[..end].to_owned();
    out.push_str(suffix);
    out
}

struct MergedSubdocBlocks {
    blocks: Vec<Arc<OoxmlElement>>,
    trailing_sect: Option<Arc<OoxmlElement>>,
}

#[derive(Default)]
struct ChapterRemapCtx {
    rid_map: BTreeMap<String, String>,
    num_id_map: BTreeMap<String, String>,
    fn_id_map: BTreeMap<String, String>,
    en_id_map: BTreeMap<String, String>,
    comment_id_map: BTreeMap<String, String>,
    para_id_map: BTreeMap<String, String>,
    durable_id_map: BTreeMap<String, String>,
    bm_id_map: BTreeMap<String, String>,
    bm_name_map: BTreeMap<String, String>,
    bib_tag_map: BTreeMap<String, String>,
}

fn merge_single_subdoc(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    chapter_idx: usize,
    bookmarks: &mut BookmarkAllocator,
    alloc: &mut NodeIdAllocator,
) -> Result<MergedSubdocBlocks, StoreError> {
    let num_id_map = merge_subdoc_numbering(out_pkg, sub_pkg)?;
    merge_subdoc_styles(out_pkg, sub_pkg, &num_id_map)?;
    let bib_tag_map = merge_subdoc_bibliography(out_pkg, sub_pkg, chapter_idx)?;

    let mut ctx = ChapterRemapCtx {
        num_id_map,
        bib_tag_map,
        ..ChapterRemapCtx::default()
    };

    let sub_main = sub_pkg.main_part();
    let sub_body = find_body(sub_main).map_err(map_rej_to_store_err)?;
    collect_subdoc_bookmarks(sub_body, chapter_idx, bookmarks, &mut ctx, 0);

    let mut copied_parts = BTreeMap::new();
    ctx.comment_id_map = merge_subdoc_comments(
        out_pkg,
        sub_pkg,
        chapter_idx,
        bookmarks,
        &ctx,
        &mut copied_parts,
    )?;
    ctx.fn_id_map = merge_subdoc_notes(
        out_pkg,
        sub_pkg,
        NoteKind::Footnote,
        chapter_idx,
        bookmarks,
        &ctx,
        &mut copied_parts,
    )?;
    ctx.en_id_map = merge_subdoc_notes(
        out_pkg,
        sub_pkg,
        NoteKind::Endnote,
        chapter_idx,
        bookmarks,
        &ctx,
        &mut copied_parts,
    )?;
    ctx.rid_map = copy_owner_relationships(
        out_pkg,
        sub_pkg,
        sub_pkg.main_part_id(),
        out_pkg.main_part_id().clone(),
        chapter_idx,
        true,
        &ctx,
        bookmarks,
        &mut copied_parts,
    )?;

    let extra_bindings = merge_subdoc_root_bindings(out_pkg, sub_pkg)?;
    let out_main = out_pkg.main_part();
    let builder = WmlBuilder::for_part(out_main);
    let mut blocks = Vec::new();
    let mut trailing_sect = None;
    for child in &sub_body.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        let cloned = remap_cloned_element(ce, &ctx, &builder, alloc, 0);
        let with_bindings = attach_missing_bindings(cloned, &extra_bindings);
        if ce.is_wml("sectPr") {
            trailing_sect = Some(with_bindings);
            continue;
        }
        blocks.push(with_bindings);
    }

    Ok(MergedSubdocBlocks {
        blocks,
        trailing_sect,
    })
}

fn collect_referenced_hf_rids(elem: &OoxmlElement, out: &mut BTreeSet<String>) {
    if (elem.is_wml("headerReference") || elem.is_wml("footerReference"))
        && let Some(rid) = elem.attr(&XmlNamespace::Rels, "id")
    {
        out.insert(rid.to_owned());
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_referenced_hf_rids(ce, out);
        }
    }
}

fn is_part_targeted(pkg: &OoxmlPackage, target: &PartId) -> bool {
    let key = part_name_key(target.as_str());
    pkg.relationships().all().any(|rel| {
        rel.target_mode == TargetMode::Internal
            && rel
                .resolved_target
                .as_ref()
                .is_some_and(|t| part_name_key(t.as_str()) == key)
    })
}

fn gc_unreferenced_main_hf_parts(pkg: &mut OoxmlPackage) -> Result<(), StoreError> {
    let main_id = pkg.main_part_id().clone();
    let mut referenced = BTreeSet::new();
    collect_referenced_hf_rids(&pkg.main_part().root, &mut referenced);

    let stale: Vec<(String, Option<PartId>)> = pkg
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .filter(|r| {
            (r.rel_type == REL_TYPE_HEADER || r.rel_type == REL_TYPE_FOOTER)
                && !referenced.contains(&r.id)
        })
        .map(|r| {
            let target = (r.target_mode == TargetMode::Internal)
                .then(|| r.resolved_target.clone())
                .flatten();
            (r.id.clone(), target)
        })
        .collect();

    for (rid, target_part) in stale {
        remove_relationship(pkg, Some(&main_id), &rid)?;
        let Some(hf_part_id) = target_part else {
            continue;
        };
        if is_part_targeted(pkg, &hf_part_id) {
            continue;
        }
        let child_targets: Vec<PartId> = pkg
            .relationships()
            .for_owner(Some(&hf_part_id))
            .iter()
            .filter_map(|r| {
                (r.target_mode == TargetMode::Internal)
                    .then(|| r.resolved_target.clone())
                    .flatten()
            })
            .collect();
        let _ = remove_part(pkg, &hf_part_id)?;
        for child_id in child_targets {
            if !is_part_targeted(pkg, &child_id) {
                let _ = remove_part(pkg, &child_id)?;
            }
        }
    }
    Ok(())
}

fn merge_root_bindings(
    target_part: &mut OoxmlPart,
    inherited: &[NamespaceBinding],
) -> (bool, Vec<NamespaceBinding>) {
    let mut root_bindings = target_part.root.namespace_bindings().to_vec();
    let mut root_changed = false;
    let mut per_node_fallback = Vec::new();

    for b in inherited {
        if b.prefix.is_empty() {
            continue;
        }
        if let Some(existing) = root_bindings.iter().find(|x| x.prefix == b.prefix) {
            if existing.namespace != b.namespace {
                per_node_fallback.push(b.clone());
            }
        } else {
            root_bindings.push(b.clone());
            root_changed = true;
        }
    }

    if root_changed {
        let custom_prefix = target_part
            .root
            .meta
            .as_deref()
            .and_then(|m| m.custom_prefix.clone());
        target_part.root = Arc::new(OoxmlElement {
            id: target_part.root.id,
            kind: target_part.root.kind,
            prefix_tag: target_part.root.prefix_tag,
            namespace: target_part.root.namespace.clone(),
            local_name: Arc::clone(&target_part.root.local_name),
            meta: ElementMeta::from_parts(custom_prefix, Arc::from(root_bindings)),
            attributes: target_part.root.attributes.clone(),
            children: target_part.root.children.clone(),
        });
    }

    (root_changed, per_node_fallback)
}

fn merge_subdoc_root_bindings(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
) -> Result<Vec<NamespaceBinding>, StoreError> {
    let sub_main = sub_pkg.main_part();
    let mut inherited = sub_main.root.namespace_bindings().to_vec();
    if let Ok(sub_body) = find_body(sub_main) {
        for b in sub_body.namespace_bindings() {
            if !inherited.iter().any(|x| x.prefix == b.prefix) {
                inherited.push(b.clone());
            }
        }
    }

    let mut main_part = out_pkg.main_part().clone();
    let (root_changed, per_block_fallback) = merge_root_bindings(&mut main_part, &inherited);
    if root_changed {
        ensure_part(out_pkg, main_part)?;
    }

    Ok(per_block_fallback)
}

fn attach_missing_bindings(
    elem: Arc<OoxmlElement>,
    extra: &[NamespaceBinding],
) -> Arc<OoxmlElement> {
    if extra.is_empty() {
        return elem;
    }
    let mut bindings = elem.namespace_bindings().to_vec();
    let mut changed = false;
    for b in extra {
        if !bindings.iter().any(|x| x.prefix == b.prefix) {
            bindings.push(b.clone());
            changed = true;
        }
    }
    if !changed {
        return elem;
    }
    let custom_prefix = elem.meta.as_deref().and_then(|m| m.custom_prefix.clone());
    Arc::new(OoxmlElement {
        id: elem.id,
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: elem.attributes.clone(),
        children: elem.children.clone(),
    })
}

fn collect_subdoc_bookmarks(
    elem: &OoxmlElement,
    chapter_idx: usize,
    bookmarks: &mut BookmarkAllocator,
    ctx: &mut ChapterRemapCtx,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if elem.kind == NodeKind::BookmarkStart || elem.is_wml("bookmarkStart") {
        if let Some(old_id) = elem.wml_attr("id")
            && !ctx.bm_id_map.contains_key(old_id)
        {
            let new_id = bookmarks.allocate_id(Some(old_id));
            ctx.bm_id_map.insert(old_id.to_owned(), new_id);
        }
        if let Some(old_name) = elem.wml_attr("name")
            && !ctx.bm_name_map.contains_key(old_name)
        {
            let new_name = bookmarks.allocate_name(old_name, chapter_idx);
            if new_name != old_name {
                ctx.bm_name_map.insert(old_name.to_owned(), new_name);
            }
        }
    } else if (elem.kind == NodeKind::BookmarkEnd || elem.is_wml("bookmarkEnd"))
        && let Some(old_id) = elem.wml_attr("id")
        && !ctx.bm_id_map.contains_key(old_id)
    {
        let new_id = bookmarks.allocate_id(Some(old_id));
        ctx.bm_id_map.insert(old_id.to_owned(), new_id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_subdoc_bookmarks(ce, chapter_idx, bookmarks, ctx, depth + 1);
        }
    }
}

fn sanitize_media_filename(part_path: &str) -> String {
    let raw_name = part_path.rsplit('/').next().unwrap_or("asset.bin");
    let mut out = String::with_capacity(raw_name.len().min(64));
    for ch in raw_name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            out.push(ch);
        } else {
            out.push('_');
        }
        if out.len() >= 64 {
            break;
        }
    }
    if out.is_empty() || out.starts_with('.') {
        format!("asset{out}")
    } else {
        out
    }
}

fn infer_media_mime(part_path: &str) -> &'static str {
    let ext = part_path.rsplit('.').next().map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("tif" | "tiff") => "image/tiff",
        Some("webp") => "image/webp",
        Some("jxl") => "image/jxl",
        Some("svg") => "image/svg+xml",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("xlsm") => "application/vnd.ms-excel.sheet.macroEnabled.12",
        Some("xls") => "application/vnd.ms-excel",
        Some("bin") => "application/vnd.openxmlformats-officedocument.oleObject",
        _ => "application/octet-stream",
    }
}

fn part_name_exists(pkg: &OoxmlPackage, candidate: &PartId) -> bool {
    let key = part_name_key(candidate.as_str());
    pkg.parts()
        .keys()
        .any(|id| part_name_key(id.as_str()) == key)
        || pkg
            .raw_parts()
            .keys()
            .any(|id| part_name_key(id.as_str()) == key)
}

fn allocate_unique_part_in_dir(
    pkg: &OoxmlPackage,
    chapter_idx: usize,
    src_part: &PartId,
    default_dir: &str,
) -> Result<PartId, StoreError> {
    let dir = src_part
        .as_str()
        .rsplit_once('/')
        .map_or(default_dir, |(d, _)| d);
    let clean = sanitize_media_filename(src_part.as_str());
    let first = PartId::new(format!("{dir}/subdoc_{}_{}", chapter_idx + 1, clean))?;
    if !part_name_exists(pkg, &first) {
        return Ok(first);
    }
    let mut seq = 2usize;
    loop {
        let cand = PartId::new(format!("{dir}/subdoc_{}_{}_{}", chapter_idx + 1, seq, clean))?;
        if !part_name_exists(pkg, &cand) {
            return Ok(cand);
        }
        seq = seq.saturating_add(1);
    }
}

fn allocate_unique_media_part_id(
    pkg: &OoxmlPackage,
    chapter_idx: usize,
    src_part: &PartId,
) -> Result<PartId, StoreError> {
    allocate_unique_part_in_dir(pkg, chapter_idx, src_part, "word/media")
}

fn allocate_unique_hf_part_id(
    pkg: &OoxmlPackage,
    chapter_idx: usize,
    is_header: bool,
) -> Result<PartId, StoreError> {
    let stem = if is_header { "header" } else { "footer" };
    let mut seq = 1usize;
    loop {
        let cand = PartId::new(format!(
            "word/{stem}_subdoc_{}_{}.xml",
            chapter_idx + 1,
            seq
        ))?;
        if !part_name_exists(pkg, &cand) {
            return Ok(cand);
        }
        seq = seq.saturating_add(1);
    }
}

fn rel_target_from_owner(owner: &PartId, target: &PartId) -> String {
    match owner.as_str().rsplit_once('/') {
        Some((dir, _)) => {
            let prefix = format!("{dir}/");
            target
                .as_str()
                .strip_prefix(&prefix)
                .map_or_else(|| format!("/{}", target.as_str()), str::to_owned)
        }
        None => target.as_str().to_owned(),
    }
}

fn is_diagram_or_chart_rel_type(rel_type: &str) -> bool {
    matches!(
        rel_type,
        REL_TYPE_DIAGRAM_DATA
            | REL_TYPE_DIAGRAM_LAYOUT
            | REL_TYPE_DIAGRAM_COLORS
            | REL_TYPE_DIAGRAM_QUICK_STYLE
            | REL_TYPE_DIAGRAM_DRAWING
            | REL_TYPE_CHART
    )
}

#[allow(clippy::too_many_arguments)]
fn copy_payload_relationship(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    out_owner: &PartId,
    rel: &crate::opc::Relationship,
    chapter_idx: usize,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<Option<String>, StoreError> {
    if rel.target_mode == TargetMode::External {
        let new_id = add_relationship(
            out_pkg,
            Some(out_owner),
            &rel.rel_type,
            &rel.raw_target,
            TargetMode::External,
        )?;
        return Ok(Some(new_id));
    }
    let Some(target) = &rel.resolved_target else {
        return Ok(None);
    };
    let key = part_name_key(target.as_str());
    let dest_id = if let Some(existing) = copied_parts.get(&key) {
        existing.clone()
    } else {
        let allocated = allocate_unique_media_part_id(out_pkg, chapter_idx, target)?;
        if let Some(bytes) = sub_pkg.raw_part(target) {
            let ct = sub_pkg
                .content_types()
                .resolve(target.as_str())
                .unwrap_or_else(|| infer_media_mime(target.as_str()));
            ensure_raw_part(out_pkg, allocated.clone(), ct, bytes.to_vec())?;
        } else if let Some(part) = sub_pkg.part(target) {
            let mut cloned = part.clone();
            cloned.part_id = allocated.clone();
            ensure_part(out_pkg, cloned)?;
        } else {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::DanglingRelationshipTarget,
                message: format!("subdocument media part `{}` is missing", target.as_str()),
            });
        }
        copied_parts.insert(key, allocated.clone());
        allocated
    };
    let rel_target = rel_target_from_owner(out_owner, &dest_id);
    let new_id = add_relationship(
        out_pkg,
        Some(out_owner),
        &rel.rel_type,
        &rel_target,
        TargetMode::Internal,
    )?;
    Ok(Some(new_id))
}

#[allow(clippy::too_many_arguments)]
fn copy_nested_part_graph(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    out_owner: &PartId,
    rel: &crate::opc::Relationship,
    chapter_idx: usize,
    base_ctx: &ChapterRemapCtx,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
    depth: usize,
) -> Result<Option<String>, StoreError> {
    if rel.target_mode == TargetMode::External {
        let new_id = add_relationship(
            out_pkg,
            Some(out_owner),
            &rel.rel_type,
            &rel.raw_target,
            TargetMode::External,
        )?;
        return Ok(Some(new_id));
    }
    let Some(target) = &rel.resolved_target else {
        return Ok(None);
    };
    let key = part_name_key(target.as_str());
    let dest_id = if let Some(existing) = copied_parts.get(&key) {
        existing.clone()
    } else if depth > MAX_WALK_DEPTH {
        return Ok(None);
    } else {
        let allocated = allocate_unique_part_in_dir(out_pkg, chapter_idx, target, "word/media")?;
        copied_parts.insert(key, allocated.clone());
        if let Some(src_part) = sub_pkg.part(target) {
            let mut dest_part = OoxmlPart {
                part_id: allocated.clone(),
                content_type: src_part.content_type.clone(),
                root: Arc::clone(&src_part.root),
            };
            ensure_part(out_pkg, dest_part.clone())?;

            let mut nested_rid_map = BTreeMap::new();
            for child_rel in sub_pkg.relationships().for_owner(Some(target)) {
                if let Some(new_child_rid) = copy_nested_part_graph(
                    out_pkg,
                    sub_pkg,
                    &allocated,
                    child_rel,
                    chapter_idx,
                    base_ctx,
                    bookmarks,
                    copied_parts,
                    depth + 1,
                )? {
                    nested_rid_map.insert(child_rel.id.clone(), new_child_rid);
                }
            }

            let mut nested_ctx = ChapterRemapCtx {
                rid_map: nested_rid_map,
                num_id_map: base_ctx.num_id_map.clone(),
                fn_id_map: base_ctx.fn_id_map.clone(),
                en_id_map: base_ctx.en_id_map.clone(),
                comment_id_map: base_ctx.comment_id_map.clone(),
                para_id_map: base_ctx.para_id_map.clone(),
                durable_id_map: base_ctx.durable_id_map.clone(),
                bm_id_map: BTreeMap::new(),
                bm_name_map: base_ctx.bm_name_map.clone(),
                bib_tag_map: base_ctx.bib_tag_map.clone(),
            };
            collect_subdoc_bookmarks(
                &dest_part.root,
                chapter_idx,
                bookmarks,
                &mut nested_ctx,
                0,
            );
            let builder = WmlBuilder::for_part(&dest_part);
            let mut alloc = NodeIdAllocator::from_part(&dest_part);
            dest_part.root =
                remap_cloned_element(&dest_part.root, &nested_ctx, &builder, &mut alloc, 0);
            ensure_part(out_pkg, dest_part)?;
        } else if let Some(bytes) = sub_pkg.raw_part(target) {
            let ct = sub_pkg
                .content_types()
                .resolve(target.as_str())
                .unwrap_or_else(|| infer_media_mime(target.as_str()));
            ensure_raw_part(out_pkg, allocated.clone(), ct, bytes.to_vec())?;
        } else {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::DanglingRelationshipTarget,
                message: format!("subdocument nested part `{}` is missing", target.as_str()),
            });
        }
        allocated
    };

    let rel_target = rel_target_from_owner(out_owner, &dest_id);
    let new_id = add_relationship(
        out_pkg,
        Some(out_owner),
        &rel.rel_type,
        &rel_target,
        TargetMode::Internal,
    )?;
    Ok(Some(new_id))
}

#[allow(clippy::too_many_arguments)]
fn copy_header_footer_relationship(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    out_owner: &PartId,
    rel: &crate::opc::Relationship,
    chapter_idx: usize,
    base_ctx: &ChapterRemapCtx,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<Option<String>, StoreError> {
    if rel.target_mode != TargetMode::Internal {
        return Ok(None);
    }
    let Some(src_part_id) = &rel.resolved_target else {
        return Ok(None);
    };
    let Some(src_part) = sub_pkg.part(src_part_id) else {
        return Ok(None);
    };
    let is_header = rel.rel_type == REL_TYPE_HEADER;
    let dest_id = allocate_unique_hf_part_id(out_pkg, chapter_idx, is_header)?;
    let expected_ct = if is_header {
        CONTENT_TYPE_HEADER
    } else {
        CONTENT_TYPE_FOOTER
    };
    let mut dest_part = OoxmlPart {
        part_id: dest_id.clone(),
        content_type: expected_ct.to_owned(),
        root: Arc::clone(&src_part.root),
    };
    ensure_part(out_pkg, dest_part.clone())?;
    let hf_rid_map = copy_owner_relationships(
        out_pkg,
        sub_pkg,
        src_part_id,
        dest_id.clone(),
        chapter_idx,
        false,
        base_ctx,
        bookmarks,
        copied_parts,
    )?;
    let mut hf_ctx = ChapterRemapCtx {
        rid_map: hf_rid_map,
        num_id_map: base_ctx.num_id_map.clone(),
        fn_id_map: base_ctx.fn_id_map.clone(),
        en_id_map: base_ctx.en_id_map.clone(),
        comment_id_map: base_ctx.comment_id_map.clone(),
        para_id_map: base_ctx.para_id_map.clone(),
        durable_id_map: base_ctx.durable_id_map.clone(),
        bm_id_map: BTreeMap::new(),
        bm_name_map: base_ctx.bm_name_map.clone(),
        bib_tag_map: base_ctx.bib_tag_map.clone(),
    };
    collect_subdoc_bookmarks(&dest_part.root, chapter_idx, bookmarks, &mut hf_ctx, 0);
    if !hf_ctx.rid_map.is_empty()
        || !hf_ctx.num_id_map.is_empty()
        || !hf_ctx.bm_id_map.is_empty()
        || !hf_ctx.bm_name_map.is_empty()
        || !hf_ctx.bib_tag_map.is_empty()
        || !hf_ctx.comment_id_map.is_empty()
    {
        let builder = WmlBuilder::for_part(&dest_part);
        let mut alloc = NodeIdAllocator::from_part(&dest_part);
        dest_part.root =
            remap_cloned_element(&dest_part.root, &hf_ctx, &builder, &mut alloc, 0);
        ensure_part(out_pkg, dest_part)?;
    }
    let rel_target = rel_target_from_owner(out_owner, &dest_id);
    let new_id = add_relationship(
        out_pkg,
        Some(out_owner),
        &rel.rel_type,
        &rel_target,
        TargetMode::Internal,
    )?;
    Ok(Some(new_id))
}

#[allow(clippy::too_many_arguments)]
fn copy_owner_relationships(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    sub_owner: &PartId,
    out_owner: PartId,
    chapter_idx: usize,
    allow_hf: bool,
    base_ctx: &ChapterRemapCtx,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<BTreeMap<String, String>, StoreError> {
    let mut rid_map = BTreeMap::new();
    for rel in sub_pkg.relationships().for_owner(Some(sub_owner)) {
        if is_payload_relationship_type(&rel.rel_type) {
            if let Some(new_id) = copy_payload_relationship(
                out_pkg,
                sub_pkg,
                &out_owner,
                rel,
                chapter_idx,
                copied_parts,
            )? {
                rid_map.insert(rel.id.clone(), new_id);
            }
        } else if rel.rel_type == REL_TYPE_HYPERLINK {
            if rel.target_mode == TargetMode::External {
                let new_id = add_relationship(
                    out_pkg,
                    Some(&out_owner),
                    REL_TYPE_HYPERLINK,
                    &rel.raw_target,
                    TargetMode::External,
                )?;
                rid_map.insert(rel.id.clone(), new_id);
            }
        } else if is_diagram_or_chart_rel_type(&rel.rel_type) {
            if let Some(new_id) = copy_nested_part_graph(
                out_pkg,
                sub_pkg,
                &out_owner,
                rel,
                chapter_idx,
                base_ctx,
                bookmarks,
                copied_parts,
                0,
            )? {
                rid_map.insert(rel.id.clone(), new_id);
            }
        } else if allow_hf
            && (rel.rel_type == REL_TYPE_HEADER || rel.rel_type == REL_TYPE_FOOTER)
            && let Some(new_id) = copy_header_footer_relationship(
                out_pkg,
                sub_pkg,
                &out_owner,
                rel,
                chapter_idx,
                base_ctx,
                bookmarks,
                copied_parts,
            )?
        {
            rid_map.insert(rel.id.clone(), new_id);
        }
    }
    Ok(rid_map)
}

fn resolve_numbering_part_id(pkg: &OoxmlPackage) -> Option<PartId> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_NUMBERING
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    PartId::new("word/numbering.xml")
        .ok()
        .filter(|id| pkg.part(id).is_some())
}

fn merge_subdoc_numbering(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
) -> Result<BTreeMap<String, String>, StoreError> {
    let Some(sub_num_id) = resolve_numbering_part_id(sub_pkg) else {
        return Ok(BTreeMap::new());
    };
    let Some(sub_num_part) = sub_pkg.part(&sub_num_id) else {
        return Ok(BTreeMap::new());
    };
    let has_entries = sub_num_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| e.is_wml("abstractNum") || e.is_wml("num"));
    if !has_entries {
        return Ok(BTreeMap::new());
    }

    let out_num_id = ensure_numbering_part(out_pkg)?;
    let mut out_num_part = out_pkg
        .part(&out_num_id)
        .ok_or_else(|| StoreError::MissingPart(out_num_id.clone()))?
        .clone();

    let mut abs_id_map: BTreeMap<String, String> = BTreeMap::new();
    let mut num_id_map: BTreeMap<String, String> = BTreeMap::new();
    let builder = WmlBuilder::for_part(&out_num_part);
    let mut alloc = NodeIdAllocator::from_part(&out_num_part);

    let mut next_abs = next_unused_wml_id(&out_num_part, "abstractNum", "abstractNumId", 0);
    let mut next_num = next_unused_wml_id(&out_num_part, "num", "numId", 1);

    let mut pending_abs = Vec::new();
    for child in &sub_num_part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.is_wml("abstractNum")
            && let Some(old_abs) = elem.wml_attr("abstractNumId")
        {
            let new_abs = next_abs.to_string();
            next_abs = next_abs.saturating_add(1);
            abs_id_map.insert(old_abs.to_owned(), new_abs.clone());
            let cloned = adapt_element_with_attr_override(
                elem,
                "abstractNumId",
                &new_abs,
                &builder,
                &mut alloc,
            );
            pending_abs.push(cloned);
        }
    }

    let mut pending_nums = Vec::new();
    for child in &sub_num_part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.is_wml("num")
            && let Some(old_num) = elem.wml_attr("numId")
        {
            let new_num = next_num.to_string();
            next_num = next_num.saturating_add(1);
            num_id_map.insert(old_num.to_owned(), new_num.clone());
            let cloned = remap_num_element(elem, &new_num, &abs_id_map, &builder, &mut alloc);
            pending_nums.push(cloned);
        }
    }

    for abs in pending_abs {
        let dummy_num = pending_nums.first().cloned();
        if let Some(num) = dummy_num {
            out_num_part.root =
                insert_abstract_and_num_in_order(&out_num_part.root, Some(abs), num);
            pending_nums.remove(0);
        } else {
            out_num_part.root = insert_abstract_only(&out_num_part.root, abs);
        }
    }
    for num in pending_nums {
        out_num_part.root = insert_abstract_and_num_in_order(&out_num_part.root, None, num);
    }

    ensure_part(out_pkg, out_num_part)?;
    Ok(num_id_map)
}

fn insert_abstract_only(root: &Arc<OoxmlElement>, abs: Arc<OoxmlElement>) -> Arc<OoxmlElement> {
    let mut next_children = Vec::with_capacity(root.children.len() + 1);
    let mut inserted = false;
    for child in &root.children {
        let is_num_or_cleanup = child
            .as_element()
            .is_some_and(|e| e.is_wml("num") || e.is_wml("numIdMacAtCleanup"));
        if is_num_or_cleanup && !inserted {
            next_children.push(OoxmlNode::Element(Arc::clone(&abs)));
            inserted = true;
        }
        next_children.push(child.clone());
    }
    if !inserted {
        next_children.push(OoxmlNode::Element(abs));
    }
    root.with_children(next_children)
}

fn adapt_element_with_attr_override(
    elem: &OoxmlElement,
    attr_local: &str,
    new_val: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let adapted = adapt_element_fresh(elem, builder, alloc);
    let mut attrs = Vec::with_capacity(adapted.attributes.len() + 1);
    let mut replaced = false;
    for a in &adapted.attributes {
        if a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == attr_local {
            attrs.push(builder.attr(attr_local, new_val));
            replaced = true;
        } else {
            attrs.push(a.clone());
        }
    }
    if !replaced {
        attrs.push(builder.attr(attr_local, new_val));
    }
    adapted.with_attributes(attrs)
}

fn remap_num_element(
    elem: &OoxmlElement,
    new_num_id: &str,
    abs_id_map: &BTreeMap<String, String>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut base = adapt_element_with_attr_override(elem, "numId", new_num_id, builder, alloc);
    let mut changed = false;
    let next_children = base
        .children
        .iter()
        .map(|node| {
            let Some(ce) = node.as_element() else {
                return node.clone();
            };
            if ce.is_wml("abstractNumId")
                && let Some(old_abs) = ce.wml_attr("val")
                && let Some(new_abs) = abs_id_map.get(old_abs)
            {
                changed = true;
                return OoxmlNode::Element(adapt_element_with_attr_override(
                    ce, "val", new_abs, builder, alloc,
                ));
            }
            node.clone()
        })
        .collect::<Vec<_>>();
    if changed {
        base = base.with_children(next_children);
    }
    base
}

fn merge_subdoc_styles(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    num_id_map: &BTreeMap<String, String>,
) -> Result<(), StoreError> {
    let report = import_styles_from_template(out_pkg, sub_pkg, None, false, false)
        .map_err(map_rej_to_store_err)?;
    if report.imported_style_ids.is_empty() || num_id_map.is_empty() {
        return Ok(());
    }
    let Some(styles) = styles_part(out_pkg).cloned() else {
        return Ok(());
    };
    let imported: BTreeSet<&str> = report
        .imported_style_ids
        .iter()
        .map(String::as_str)
        .collect();
    let builder = WmlBuilder::for_part(&styles);
    let mut alloc = NodeIdAllocator::from_part(&styles);
    let empty_ctx = ChapterRemapCtx {
        num_id_map: num_id_map.clone(),
        ..ChapterRemapCtx::default()
    };
    let mut changed = false;
    let next_children = styles
        .root
        .children
        .iter()
        .map(|node| {
            let Some(ce) = node.as_element() else {
                return node.clone();
            };
            if ce.is_wml("style")
                && ce
                    .wml_attr("styleId")
                    .is_some_and(|sid| imported.contains(sid))
            {
                changed = true;
                return OoxmlNode::Element(remap_cloned_element(
                    ce, &empty_ctx, &builder, &mut alloc, 0,
                ));
            }
            node.clone()
        })
        .collect::<Vec<_>>();
    if changed {
        ensure_part(
            out_pkg,
            OoxmlPart {
                part_id: styles.part_id,
                content_type: styles.content_type,
                root: styles.root.with_children(next_children),
            },
        )?;
    }
    Ok(())
}

fn sources_equal_ignoring_tag(a: &BibSource, b: &BibSource) -> bool {
    a.source_type == b.source_type
        && a.title == b.title
        && a.authors == b.authors
        && a.year == b.year
        && a.publisher == b.publisher
        && a.city == b.city
        && a.journal_name == b.journal_name
        && a.volume == b.volume
        && a.issue == b.issue
        && a.pages == b.pages
        && a.url == b.url
        && a.doi == b.doi
        && a.access_date == b.access_date
}

fn allocate_bib_tag(
    existing: &BTreeMap<String, BibSource>,
    base_tag: &str,
    chapter_idx: usize,
) -> String {
    let first = truncate_with_suffix(
        base_tag,
        &format!("_ch{}", chapter_idx + 1),
        MAX_BIB_TAG_LEN,
    );
    if !existing.contains_key(&first) {
        return first;
    }
    let mut seq = 2usize;
    loop {
        let cand = truncate_with_suffix(
            base_tag,
            &format!("_ch{}_{}", chapter_idx + 1, seq),
            MAX_BIB_TAG_LEN,
        );
        if !existing.contains_key(&cand) {
            return cand;
        }
        seq = seq.saturating_add(1);
    }
}

fn merge_subdoc_bibliography(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    chapter_idx: usize,
) -> Result<BTreeMap<String, String>, StoreError> {
    let sub_bib = read_bibliography_from_package(sub_pkg);
    if sub_bib.sources.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut out_bib = read_bibliography_from_package(out_pkg);
    let mut tag_map = BTreeMap::new();

    for (tag, mut src) in sub_bib.sources {
        if let Some(existing) = out_bib.sources.get(&tag) {
            if sources_equal_ignoring_tag(existing, &src) {
                continue;
            }
            if out_bib.sources.len() >= MAX_BIB_SOURCES {
                return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                    format!("merged bibliography exceeds {MAX_BIB_SOURCES} sources"),
                )));
            }
            let new_tag = allocate_bib_tag(&out_bib.sources, &tag, chapter_idx);
            src.tag = new_tag.clone();
            out_bib.sources.insert(new_tag.clone(), src);
            tag_map.insert(tag, new_tag);
        } else {
            if out_bib.sources.len() >= MAX_BIB_SOURCES {
                return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                    format!("merged bibliography exceeds {MAX_BIB_SOURCES} sources"),
                )));
            }
            out_bib.sources.insert(tag, src);
        }
    }

    write_bibliography_to_package_with_parts(out_pkg, &out_bib)?;
    Ok(tag_map)
}

fn resolve_main_related_part_id(
    pkg: &OoxmlPackage,
    rel_type: &str,
    fallback_path: &str,
) -> Option<PartId> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    PartId::new(fallback_path)
        .ok()
        .filter(|id| pkg.part(id).is_some())
}

fn ensure_owner_rel_to_part(
    pkg: &mut OoxmlPackage,
    owner: Option<&PartId>,
    rel_type: &str,
    target_id: &PartId,
) -> Result<(), StoreError> {
    let has_rel = pkg.relationships().for_owner(owner).iter().any(|r| {
        r.rel_type == rel_type
            && r.target_mode == TargetMode::Internal
            && r.resolved_target
                .as_ref()
                .is_some_and(|t| part_name_key(t.as_str()) == part_name_key(target_id.as_str()))
    });
    if !has_rel {
        let rel_target = match owner {
            Some(owner_id) => rel_target_from_owner(owner_id, target_id),
            None => target_id.as_str().to_owned(),
        };
        add_relationship(pkg, owner, rel_type, &rel_target, TargetMode::Internal)?;
    }
    Ok(())
}

fn ensure_main_rel_to_part(
    pkg: &mut OoxmlPackage,
    rel_type: &str,
    target_id: &PartId,
) -> Result<(), StoreError> {
    let main_id = pkg.main_part_id().clone();
    ensure_owner_rel_to_part(pkg, Some(&main_id), rel_type, target_id)
}

fn collect_all_hex_attr_values(
    pkg: &OoxmlPackage,
    local_names: &[&str],
) -> BTreeSet<String> {
    let mut used = BTreeSet::new();
    let mut stack = Vec::new();
    for (part_id, part) in pkg.parts() {
        if part_id.as_str().ends_with(".rels") {
            continue;
        }
        stack.push(part.root.as_ref());
        while let Some(elem) = stack.pop() {
            for attr in &elem.attributes {
                if local_names.contains(&attr.local_name.as_ref()) {
                    used.insert(attr.value.to_ascii_uppercase());
                }
            }
            for child in &elem.children {
                if let Some(ce) = child.as_element() {
                    stack.push(ce.as_ref());
                }
            }
        }
    }
    used
}

fn allocate_fresh_8hex(used: &mut BTreeSet<String>, seed: &mut u32) -> String {
    loop {
        if *seed == 0 {
            *seed = 1;
        }
        let cand = format!("{:08X}", *seed);
        *seed = seed.wrapping_add(1);
        if used.insert(cand.clone()) {
            return cand;
        }
    }
}

fn collect_subdoc_hex_ids_from_elem(
    elem: &OoxmlElement,
    local_names: &[&str],
    used: &mut BTreeSet<String>,
    remap: &mut BTreeMap<String, String>,
    seed: &mut u32,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for attr in &elem.attributes {
        if local_names.contains(&attr.local_name.as_ref()) {
            let upper = attr.value.to_ascii_uppercase();
            if !remap.contains_key(&upper) && !used.insert(upper.clone()) {
                let fresh = allocate_fresh_8hex(used, seed);
                remap.insert(upper, fresh);
            }
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_subdoc_hex_ids_from_elem(ce, local_names, used, remap, seed, depth + 1);
        }
    }
}

fn ensure_comments_target_part(
    out_pkg: &mut OoxmlPackage,
    rel_type: &str,
    default_path: &str,
    default_ct: &str,
    template_root: &OoxmlElement,
) -> Result<OoxmlPart, StoreError> {
    if let Some(existing_id) = resolve_main_related_part_id(out_pkg, rel_type, default_path) {
        ensure_main_rel_to_part(out_pkg, rel_type, &existing_id)?;
        return out_pkg
            .part(&existing_id)
            .cloned()
            .ok_or(StoreError::MissingPart(existing_id));
    }
    let part_id = PartId::new(default_path)?;
    let mut alloc = NodeIdAllocator::new();
    let custom_prefix = template_root
        .meta
        .as_deref()
        .and_then(|m| m.custom_prefix.clone());
    let root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: template_root.kind,
        prefix_tag: template_root.prefix_tag,
        namespace: template_root.namespace.clone(),
        local_name: Arc::clone(&template_root.local_name),
        meta: ElementMeta::from_parts(
            custom_prefix,
            Arc::from(template_root.namespace_bindings().to_vec()),
        ),
        attributes: template_root.attributes.clone(),
        children: Box::new([]),
    });
    let part = OoxmlPart {
        part_id: part_id.clone(),
        content_type: default_ct.to_owned(),
        root,
    };
    ensure_part(out_pkg, part.clone())?;
    ensure_main_rel_to_part(out_pkg, rel_type, &part_id)?;
    Ok(part)
}

fn merge_comment_extension_part(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    rel_type: &str,
    default_path: &str,
    default_ct: &str,
    ctx: &ChapterRemapCtx,
) -> Result<(), StoreError> {
    let Some(sub_part_id) = resolve_main_related_part_id(sub_pkg, rel_type, default_path) else {
        return Ok(());
    };
    let Some(sub_part) = sub_pkg.part(&sub_part_id) else {
        return Ok(());
    };
    let entries: Vec<&Arc<OoxmlElement>> = sub_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .collect();
    if entries.is_empty() {
        return Ok(());
    }
    let mut out_part = ensure_comments_target_part(
        out_pkg,
        rel_type,
        default_path,
        default_ct,
        &sub_part.root,
    )?;
    let (_, extra_bindings) =
        merge_root_bindings(&mut out_part, sub_part.root.namespace_bindings());
    let builder = WmlBuilder::for_part(&out_part);
    let mut alloc = NodeIdAllocator::from_part(&out_part);
    let mut next_children = out_part.root.children.to_vec();
    for entry in entries {
        let cloned = remap_cloned_element(entry, ctx, &builder, &mut alloc, 0);
        let with_bindings = attach_missing_bindings(cloned, &extra_bindings);
        next_children.push(OoxmlNode::Element(with_bindings));
    }
    out_part.root = out_part.root.with_children(next_children);
    ensure_part(out_pkg, out_part)?;
    Ok(())
}

fn merge_subdoc_comments(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    chapter_idx: usize,
    bookmarks: &mut BookmarkAllocator,
    base_ctx: &ChapterRemapCtx,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<BTreeMap<String, String>, StoreError> {
    let Some(sub_comments_id) =
        resolve_main_related_part_id(sub_pkg, REL_TYPE_COMMENTS, "word/comments.xml")
    else {
        return Ok(BTreeMap::new());
    };
    let Some(sub_comments_part) = sub_pkg.part(&sub_comments_id) else {
        return Ok(BTreeMap::new());
    };
    let sub_comments: Vec<&Arc<OoxmlElement>> = sub_comments_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::Comment || e.is_wml("comment"))
        .collect();
    if sub_comments.is_empty() {
        return Ok(BTreeMap::new());
    }

    let mut out_comments_part = ensure_comments_target_part(
        out_pkg,
        REL_TYPE_COMMENTS,
        "word/comments.xml",
        CONTENT_TYPE_COMMENTS,
        &sub_comments_part.root,
    )?;
    let (_, extra_bindings) = merge_root_bindings(
        &mut out_comments_part,
        sub_comments_part.root.namespace_bindings(),
    );

    let mut used_comment_ids = BTreeSet::new();
    let mut next_comment_num: i64 = 0;
    for child in &out_comments_part.root.children {
        if let Some(ce) = child.as_element()
            && (ce.kind == NodeKind::Comment || ce.is_wml("comment"))
            && let Some(id) = ce.wml_attr("id")
        {
            used_comment_ids.insert(id.to_owned());
            if let Some(parsed) = parse_i64_bytes(id.as_bytes())
                && parsed >= next_comment_num
            {
                next_comment_num = parsed.saturating_add(1);
            }
        }
    }

    let mut used_para_ids = collect_all_hex_attr_values(out_pkg, &["paraId", "paraIdParent"]);
    let mut used_durable_ids = collect_all_hex_attr_values(out_pkg, &["durableId"]);
    let mut para_id_map = BTreeMap::new();
    let mut durable_id_map = BTreeMap::new();
    let mut hex_seed: u32 = ((chapter_idx as u32) + 1).saturating_mul(0x1000);

    collect_subdoc_hex_ids_from_elem(
        &sub_comments_part.root,
        &["paraId"],
        &mut used_para_ids,
        &mut para_id_map,
        &mut hex_seed,
        0,
    );
    for (rel_type, fallback_path, attr_names) in [
        (
            REL_TYPE_COMMENTS_EXTENDED,
            "word/commentsExtended.xml",
            &["paraId", "paraIdParent"][..],
        ),
        (
            REL_TYPE_COMMENTS_IDS,
            "word/commentsIds.xml",
            &["paraId"][..],
        ),
    ] {
        if let Some(pid) = resolve_main_related_part_id(sub_pkg, rel_type, fallback_path)
            && let Some(part) = sub_pkg.part(&pid)
        {
            collect_subdoc_hex_ids_from_elem(
                &part.root,
                attr_names,
                &mut used_para_ids,
                &mut para_id_map,
                &mut hex_seed,
                0,
            );
        }
    }
    for (rel_type, fallback_path) in [
        (REL_TYPE_COMMENTS_IDS, "word/commentsIds.xml"),
        (REL_TYPE_COMMENTS_EXTENSIBLE, "word/commentsExtensible.xml"),
    ] {
        if let Some(pid) = resolve_main_related_part_id(sub_pkg, rel_type, fallback_path)
            && let Some(part) = sub_pkg.part(&pid)
        {
            collect_subdoc_hex_ids_from_elem(
                &part.root,
                &["durableId"],
                &mut used_durable_ids,
                &mut durable_id_map,
                &mut hex_seed,
                0,
            );
        }
    }

    let comment_rid_map = copy_owner_relationships(
        out_pkg,
        sub_pkg,
        &sub_comments_id,
        out_comments_part.part_id.clone(),
        chapter_idx,
        false,
        base_ctx,
        bookmarks,
        copied_parts,
    )?;

    let mut comment_ctx = ChapterRemapCtx {
        rid_map: comment_rid_map,
        num_id_map: base_ctx.num_id_map.clone(),
        fn_id_map: base_ctx.fn_id_map.clone(),
        en_id_map: base_ctx.en_id_map.clone(),
        comment_id_map: BTreeMap::new(),
        para_id_map: para_id_map.clone(),
        durable_id_map: durable_id_map.clone(),
        bm_id_map: BTreeMap::new(),
        bm_name_map: base_ctx.bm_name_map.clone(),
        bib_tag_map: base_ctx.bib_tag_map.clone(),
    };
    for c in &sub_comments {
        collect_subdoc_bookmarks(c, chapter_idx, bookmarks, &mut comment_ctx, 0);
    }

    let mut comment_id_map = BTreeMap::new();
    let builder = WmlBuilder::for_part(&out_comments_part);
    let mut alloc = NodeIdAllocator::from_part(&out_comments_part);
    let mut next_children = out_comments_part.root.children.to_vec();

    for c in sub_comments {
        let Some(old_id) = c.wml_attr("id") else {
            continue;
        };
        let new_id = if used_comment_ids.insert(old_id.to_owned()) {
            if let Some(parsed) = parse_i64_bytes(old_id.as_bytes())
                && parsed >= next_comment_num
            {
                next_comment_num = parsed.saturating_add(1);
            }
            old_id.to_owned()
        } else {
            loop {
                let cand = next_comment_num.to_string();
                next_comment_num = next_comment_num.saturating_add(1);
                if used_comment_ids.insert(cand.clone()) {
                    break cand;
                }
            }
        };
        comment_id_map.insert(old_id.to_owned(), new_id.clone());
        let remapped = remap_cloned_element(c, &comment_ctx, &builder, &mut alloc, 0);
        let updated = adapt_existing_elem_wml_attr(&remapped, "id", &new_id, &builder);
        let updated = attach_missing_bindings(updated, &extra_bindings);
        next_children.push(OoxmlNode::Element(updated));
    }

    out_comments_part.root = out_comments_part.root.with_children(next_children);
    ensure_part(out_pkg, out_comments_part)?;

    let ext_ctx = ChapterRemapCtx {
        para_id_map,
        durable_id_map,
        ..ChapterRemapCtx::default()
    };
    merge_comment_extension_part(
        out_pkg,
        sub_pkg,
        REL_TYPE_COMMENTS_EXTENDED,
        "word/commentsExtended.xml",
        CONTENT_TYPE_COMMENTS_EXTENDED,
        &ext_ctx,
    )?;
    merge_comment_extension_part(
        out_pkg,
        sub_pkg,
        REL_TYPE_COMMENTS_IDS,
        "word/commentsIds.xml",
        CONTENT_TYPE_COMMENTS_IDS,
        &ext_ctx,
    )?;
    merge_comment_extension_part(
        out_pkg,
        sub_pkg,
        REL_TYPE_COMMENTS_EXTENSIBLE,
        "word/commentsExtensible.xml",
        CONTENT_TYPE_COMMENTS_EXTENSIBLE,
        &ext_ctx,
    )?;

    Ok(comment_id_map)
}

fn merge_subdoc_notes(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    note_kind: NoteKind,
    chapter_idx: usize,
    bookmarks: &mut BookmarkAllocator,
    base_ctx: &ChapterRemapCtx,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<BTreeMap<String, String>, StoreError> {
    let Some(sub_notes_id) = resolve_notes_part_id(sub_pkg, note_kind) else {
        return Ok(BTreeMap::new());
    };
    let Some(sub_notes_part) = sub_pkg.part(&sub_notes_id) else {
        return Ok(BTreeMap::new());
    };
    let positive_notes: Vec<&Arc<OoxmlElement>> = sub_notes_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            e.kind == NodeKind::Note
                && e.wml_attr("id")
                    .and_then(|v| parse_i64_bytes(v.as_bytes()))
                    .is_some_and(|id| id >= 1)
        })
        .collect();
    if positive_notes.is_empty() {
        return Ok(BTreeMap::new());
    }

    let mut touched = Vec::new();
    let mut out_notes_part = ensure_notes_part_with_separators(out_pkg, note_kind, &mut touched)
        .map_err(map_rej_to_store_err)?;
    let (_, extra_bindings) = merge_root_bindings(
        &mut out_notes_part,
        sub_notes_part.root.namespace_bindings(),
    );
    let note_rid_map = copy_owner_relationships(
        out_pkg,
        sub_pkg,
        &sub_notes_id,
        out_notes_part.part_id.clone(),
        chapter_idx,
        false,
        base_ctx,
        bookmarks,
        copied_parts,
    )?;

    let mut note_ctx = ChapterRemapCtx {
        rid_map: note_rid_map,
        num_id_map: base_ctx.num_id_map.clone(),
        comment_id_map: base_ctx.comment_id_map.clone(),
        para_id_map: base_ctx.para_id_map.clone(),
        durable_id_map: base_ctx.durable_id_map.clone(),
        bm_name_map: base_ctx.bm_name_map.clone(),
        bib_tag_map: base_ctx.bib_tag_map.clone(),
        ..ChapterRemapCtx::default()
    };
    for note in &positive_notes {
        collect_subdoc_bookmarks(note, chapter_idx, bookmarks, &mut note_ctx, 0);
    }

    let mut note_id_map = BTreeMap::new();
    let builder = WmlBuilder::for_part(&out_notes_part);
    let mut alloc = NodeIdAllocator::from_part(&out_notes_part);
    let mut next_children = out_notes_part.root.children.to_vec();

    for note in positive_notes {
        let Some(old_id) = note.wml_attr("id") else {
            continue;
        };
        let new_id = allocate_positive_note_id(&out_notes_part).to_string();
        note_id_map.insert(old_id.to_owned(), new_id.clone());
        let remapped = remap_cloned_element(note, &note_ctx, &builder, &mut alloc, 0);
        let updated = adapt_existing_elem_wml_attr(&remapped, "id", &new_id, &builder);
        let updated = attach_missing_bindings(updated, &extra_bindings);
        next_children.push(OoxmlNode::Element(updated));
        out_notes_part.root = out_notes_part.root.with_children(next_children.clone());
    }

    ensure_part(out_pkg, out_notes_part)?;
    Ok(note_id_map)
}

fn adapt_existing_elem_wml_attr(
    elem: &OoxmlElement,
    attr_local: &str,
    new_val: &str,
    builder: &WmlBuilder,
) -> Arc<OoxmlElement> {
    let mut attrs = Vec::with_capacity(elem.attributes.len() + 1);
    let mut replaced = false;
    for a in &elem.attributes {
        if a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == attr_local {
            attrs.push(builder.attr(attr_local, new_val));
            replaced = true;
        } else {
            attrs.push(a.clone());
        }
    }
    if !replaced {
        attrs.push(builder.attr(attr_local, new_val));
    }
    elem.with_attributes(attrs)
}

struct FieldInstrToken {
    replace_start: usize,
    replace_end: usize,
    value: String,
    quoted: bool,
    has_escapes: bool,
}

fn scan_quoted_field_token(instr: &str, quote_start: usize) -> Option<(FieldInstrToken, usize)> {
    let inner_start = quote_start + 1;
    let mut value = String::new();
    let mut has_escapes = false;
    let mut chars = instr[inner_start..].char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '"' {
            let end_cursor = inner_start + idx + 1;
            let (replace_start, replace_end) = if has_escapes {
                (quote_start, end_cursor)
            } else {
                (inner_start, inner_start + idx)
            };
            return Some((
                FieldInstrToken {
                    replace_start,
                    replace_end,
                    value,
                    quoted: true,
                    has_escapes,
                },
                end_cursor,
            ));
        }
        if ch == '\\'
            && let Some(&(_, next)) = chars.peek()
            && matches!(next, '"' | '\\')
        {
            chars.next();
            value.push(next);
            has_escapes = true;
            continue;
        }
        value.push(ch);
    }
    None
}

fn scan_unquoted_field_token(instr: &str, tok_start: usize) -> Option<(FieldInstrToken, usize)> {
    let mut end_rel = 0usize;
    let mut chars = instr[tok_start..].char_indices();
    if let Some((idx, ch)) = chars.next() {
        end_rel = idx + ch.len_utf8();
        if ch == '\\' {
            if let Some((n_idx, n_ch)) = chars.next()
                && !n_ch.is_whitespace()
            {
                end_rel = n_idx + n_ch.len_utf8();
            }
        } else {
            for (c_idx, c_ch) in chars {
                if c_ch.is_whitespace() || c_ch == '\\' {
                    break;
                }
                end_rel = c_idx + c_ch.len_utf8();
            }
        }
    }
    if end_rel == 0 {
        return None;
    }
    let tok_end = tok_start + end_rel;
    Some((
        FieldInstrToken {
            replace_start: tok_start,
            replace_end: tok_end,
            value: instr[tok_start..tok_end].to_owned(),
            quoted: false,
            has_escapes: false,
        },
        tok_end,
    ))
}

fn next_field_token(instr: &str, cursor: &mut usize) -> Option<FieldInstrToken> {
    let ws_skip = instr[*cursor..]
        .char_indices()
        .find(|(_, c)| !c.is_whitespace())
        .map(|(i, _)| i)?;
    *cursor += ws_skip;
    let (tok, next_cursor) = if instr[*cursor..].starts_with('"') {
        scan_quoted_field_token(instr, *cursor)?
    } else {
        scan_unquoted_field_token(instr, *cursor)?
    };
    *cursor = next_cursor;
    Some(tok)
}

fn field_switch_takes_arg(kw: &str, sw: &str) -> bool {
    let lower = sw.to_ascii_lowercase();
    matches!(lower.as_str(), "\\*" | "\\#" | "\\@")
        || (kw.eq_ignore_ascii_case("CITATION")
            && matches!(
                lower.as_str(),
                "\\l" | "\\p" | "\\f" | "\\s" | "\\v" | "\\m"
            ))
}

fn escape_field_quotes(val: &str) -> String {
    let mut out = String::with_capacity(val.len() + 2);
    out.push('"');
    for ch in val.chars() {
        if matches!(ch, '"' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

fn find_field_target_replacement(
    instr: &str,
    ctx: &ChapterRemapCtx,
) -> Option<(usize, usize, String)> {
    let mut cursor = 0usize;
    let kw_tok = next_field_token(instr, &mut cursor)?;
    let kw = kw_tok.value.as_str();
    let is_citation = kw.eq_ignore_ascii_case("CITATION");
    let is_ref = kw.eq_ignore_ascii_case("REF")
        || kw.eq_ignore_ascii_case("PAGEREF")
        || kw.eq_ignore_ascii_case("NOTEREF");
    if !is_citation && !is_ref {
        return None;
    }

    while let Some(tok) = next_field_token(instr, &mut cursor) {
        if !tok.quoted && tok.value.starts_with('\\') {
            if field_switch_takes_arg(kw, &tok.value) {
                let _ = next_field_token(instr, &mut cursor)?;
            }
            continue;
        }
        let mapped = if is_citation {
            ctx.bib_tag_map.get(&tok.value)
        } else {
            ctx.bm_name_map.get(&tok.value)
        }?;
        let replacement = if tok.quoted && tok.has_escapes {
            escape_field_quotes(mapped)
        } else {
            mapped.clone()
        };
        return Some((tok.replace_start, tok.replace_end, replacement));
    }
    None
}

fn rewrite_field_instruction(instr: &str, ctx: &ChapterRemapCtx) -> Option<String> {
    let (start, end, new_tok) = find_field_target_replacement(instr, ctx)?;
    let mut out = String::with_capacity(instr.len() + new_tok.len());
    out.push_str(&instr[..start]);
    out.push_str(&new_tok);
    out.push_str(&instr[end..]);
    Some(out)
}

fn collect_segments_rewrite(
    segs: &[(NodeId, String)],
    ctx: &ChapterRemapCtx,
    out: &mut BTreeMap<NodeId, String>,
) {
    if segs.is_empty() {
        return;
    }
    let total_len: usize = segs.iter().map(|(_, s)| s.len()).sum();
    let mut full = String::with_capacity(total_len);
    for (_, s) in segs {
        full.push_str(s);
    }
    let Some((span_start, span_end, new_tok)) = find_field_target_replacement(&full, ctx) else {
        return;
    };
    if span_start >= span_end {
        return;
    }
    let mut offset = 0usize;
    let mut inserted = false;
    for (nid, seg) in segs {
        let seg_start = offset;
        let seg_end = offset + seg.len();
        offset = seg_end;
        if seg_end <= span_start || seg_start >= span_end {
            continue;
        }
        let local_start = span_start.saturating_sub(seg_start);
        let local_end = (span_end - seg_start).min(seg.len());
        let mut next = String::with_capacity(seg.len() + new_tok.len());
        next.push_str(&seg[..local_start]);
        if !inserted {
            next.push_str(&new_tok);
            inserted = true;
        }
        next.push_str(&seg[local_end..]);
        out.insert(*nid, next);
    }
}

fn collect_elem_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for n in &elem.children {
        if let Some(t) = n.as_text() {
            out.push_str(&t.value);
        }
    }
    out
}

fn scan_para_field_runs(
    elem: &OoxmlElement,
    ctx: &ChapterRemapCtx,
    stack: &mut Vec<(bool, Vec<(NodeId, String)>)>,
    rewrites: &mut BTreeMap<NodeId, String>,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if depth > 0 && (ce.kind == NodeKind::Paragraph || ce.is_wml("p")) {
            continue;
        }
        if ce.kind == NodeKind::FldChar || ce.is_wml("fldChar") {
            match ce.wml_attr("fldCharType") {
                Some("begin") => stack.push((false, Vec::new())),
                Some("separate") => {
                    if let Some(top) = stack.last_mut() {
                        top.0 = true;
                    }
                }
                Some("end") => {
                    if let Some((_, segs)) = stack.pop() {
                        collect_segments_rewrite(&segs, ctx, rewrites);
                    }
                }
                _ => {}
            }
        } else if ce.kind == NodeKind::InstrText || ce.is_wml("instrText") {
            let txt = collect_elem_text(ce);
            if let Some((in_result, segs)) = stack.last_mut() {
                if !*in_result {
                    segs.push((ce.id, txt));
                }
            } else {
                collect_segments_rewrite(&[(ce.id, txt)], ctx, rewrites);
            }
        } else {
            scan_para_field_runs(ce, ctx, stack, rewrites, depth + 1);
        }
    }
}

fn apply_para_instr_rewrites(
    elem: &Arc<OoxmlElement>,
    rewrites: &BTreeMap<NodeId, String>,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_WALK_DEPTH {
        return Arc::clone(elem);
    }
    if (elem.kind == NodeKind::InstrText || elem.is_wml("instrText"))
        && let Some(next_val) = rewrites.get(&elem.id)
    {
        let next_children = if next_val.is_empty() {
            Vec::new()
        } else {
            vec![OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: Box::from(next_val.as_str()),
            }))]
        };
        return elem.with_children(next_children);
    }
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if depth > 0 && (ce.kind == NodeKind::Paragraph || ce.is_wml("p")) {
            next_children.push(child.clone());
            continue;
        }
        let updated = apply_para_instr_rewrites(ce, rewrites, alloc, depth + 1);
        if !Arc::ptr_eq(&updated, ce) {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(updated));
    }
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

fn rewrite_para_complex_fields(
    para: Arc<OoxmlElement>,
    ctx: &ChapterRemapCtx,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if ctx.bm_name_map.is_empty() && ctx.bib_tag_map.is_empty() {
        return para;
    }
    let mut stack = Vec::new();
    let mut rewrites = BTreeMap::new();
    scan_para_field_runs(&para, ctx, &mut stack, &mut rewrites, 0);
    if rewrites.is_empty() {
        return para;
    }
    apply_para_instr_rewrites(&para, &rewrites, alloc, 0)
}

fn remap_cloned_element(
    elem: &OoxmlElement,
    ctx: &ChapterRemapCtx,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_WALK_DEPTH {
        return adapt_element_fresh(elem, builder, alloc);
    }

    let mut children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Element(ce) => {
                if (ce.is_wml("headerReference") || ce.is_wml("footerReference"))
                    && ce
                        .attr(&XmlNamespace::Rels, "id")
                        .is_none_or(|id| !ctx.rid_map.contains_key(id))
                {
                    continue;
                }
                children.push(OoxmlNode::Element(remap_cloned_element(
                    ce,
                    ctx,
                    builder,
                    alloc,
                    depth + 1,
                )));
            }
            OoxmlNode::Text(t) => {
                children.push(OoxmlNode::Text(Arc::new(OoxmlText {
                    id: alloc.alloc(),
                    value: t.value.clone(),
                })));
            }
        }
    }

    let attrs = remap_element_attributes(elem, ctx, builder);
    let (prefix_tag, custom_prefix) = if elem.namespace == XmlNamespace::Wml {
        (builder.prefix_tag, builder.custom_prefix.clone())
    } else {
        (
            elem.prefix_tag,
            elem.meta.as_deref().and_then(|m| m.custom_prefix.clone()),
        )
    };
    let rebuilt = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(elem.namespace_bindings().to_vec())),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    });
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        rewrite_para_complex_fields(rebuilt, ctx, alloc)
    } else {
        rebuilt
    }
}

fn remap_element_attributes(
    elem: &OoxmlElement,
    ctx: &ChapterRemapCtx,
    builder: &WmlBuilder,
) -> Vec<OoxmlAttribute> {
    elem.attributes
        .iter()
        .map(|attr| {
            if attr.namespace == XmlNamespace::Rels
                && let Some(new_rid) = ctx.rid_map.get(attr.value.as_ref())
            {
                return OoxmlAttribute {
                    namespace: XmlNamespace::Rels,
                    local_name: Arc::clone(&attr.local_name),
                    prefix: attr.prefix.clone(),
                    value: Box::from(new_rid.as_str()),
                };
            }
            if attr.namespace == XmlNamespace::None
                && attr.local_name.as_ref() == "relId"
                && elem.local_name.as_ref() == "dataModelExt"
                && let Some(new_rid) = ctx.rid_map.get(attr.value.as_ref())
            {
                return OoxmlAttribute {
                    namespace: XmlNamespace::None,
                    local_name: Arc::clone(&attr.local_name),
                    prefix: attr.prefix.clone(),
                    value: Box::from(new_rid.as_str()),
                };
            }
            if matches!(attr.local_name.as_ref(), "paraId" | "paraIdParent")
                && let Some(new_pid) = ctx.para_id_map.get(&attr.value.to_ascii_uppercase())
            {
                return OoxmlAttribute {
                    namespace: attr.namespace.clone(),
                    local_name: Arc::clone(&attr.local_name),
                    prefix: attr.prefix.clone(),
                    value: Box::from(new_pid.as_str()),
                };
            }
            if attr.local_name.as_ref() == "durableId"
                && let Some(new_did) = ctx.durable_id_map.get(&attr.value.to_ascii_uppercase())
            {
                return OoxmlAttribute {
                    namespace: attr.namespace.clone(),
                    local_name: Arc::clone(&attr.local_name),
                    prefix: attr.prefix.clone(),
                    value: Box::from(new_did.as_str()),
                };
            }
            if attr.local_name.as_ref() == "parentId"
                && let Some(new_parent) = ctx
                    .durable_id_map
                    .get(&attr.value.to_ascii_uppercase())
                    .or_else(|| ctx.para_id_map.get(&attr.value.to_ascii_uppercase()))
            {
                return OoxmlAttribute {
                    namespace: attr.namespace.clone(),
                    local_name: Arc::clone(&attr.local_name),
                    prefix: attr.prefix.clone(),
                    value: Box::from(new_parent.as_str()),
                };
            }
            if attr.namespace != XmlNamespace::Wml {
                return attr.clone();
            }
            let local = attr.local_name.as_ref();
            let val = attr.value.as_ref();
            let mapped: Option<&str> = match () {
                _ if elem.is_wml("numId") && local == "val" && val != "0" => {
                    ctx.num_id_map.get(val).map(String::as_str)
                }
                _ if elem.is_wml("footnoteReference") && local == "id" => {
                    ctx.fn_id_map.get(val).map(String::as_str)
                }
                _ if elem.is_wml("endnoteReference") && local == "id" => {
                    ctx.en_id_map.get(val).map(String::as_str)
                }
                _ if (elem.kind == NodeKind::CommentRangeStart
                    || elem.kind == NodeKind::CommentRangeEnd
                    || elem.kind == NodeKind::CommentReference
                    || elem.is_wml("commentRangeStart")
                    || elem.is_wml("commentRangeEnd")
                    || elem.is_wml("commentReference"))
                    && local == "id" =>
                {
                    ctx.comment_id_map.get(val).map(String::as_str)
                }
                _ if (elem.kind == NodeKind::BookmarkStart
                    || elem.kind == NodeKind::BookmarkEnd
                    || elem.is_wml("bookmarkStart")
                    || elem.is_wml("bookmarkEnd"))
                    && local == "id" =>
                {
                    ctx.bm_id_map.get(val).map(String::as_str)
                }
                _ if (elem.kind == NodeKind::BookmarkStart || elem.is_wml("bookmarkStart"))
                    && local == "name" =>
                {
                    ctx.bm_name_map.get(val).map(String::as_str)
                }
                _ if (elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink"))
                    && local == "anchor" =>
                {
                    ctx.bm_name_map.get(val).map(String::as_str)
                }
                _ => None,
            };
            if let Some(new_val) = mapped {
                return builder.attr(local, new_val);
            }
            if (elem.kind == NodeKind::FldSimple || elem.is_wml("fldSimple"))
                && local == "instr"
                && let Some(rewritten) = rewrite_field_instruction(val, ctx)
            {
                return builder.attr(local, rewritten);
            }
            builder.attr(local, val)
        })
        .collect()
}

/// Collapses an expanded master package back into `<w:p><w:subDoc r:id="..."/></w:p>` links
/// using `spans`, removing injected section-break paragraphs and preserving authored relationships.
pub fn collapse_expanded_master_package(
    expanded: &OoxmlPackage,
    spans: &[ExpandedSubdocProjection],
) -> Result<OoxmlPackage, StoreError> {
    if spans.len() > MAX_MASTER_SUBDOCS {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!("master document chapters exceed limit of {MAX_MASTER_SUBDOCS}"),
        )));
    }
    for span in spans {
        validate_ncname("subdocument relId", &span.rel_id).map_err(map_rej_to_store_err)?;
        validate_subdoc_target_path(&span.target_path).map_err(map_rej_to_store_err)?;
    }

    let mut out_pkg = expanded.clone();
    let main_id = out_pkg.main_part_id().clone();
    let mut main_part = out_pkg.main_part().clone();
    ensure_part_rels_binding(&mut main_part);
    let body = find_body(&main_part).map_err(map_rej_to_store_err)?.clone();

    let mut span_rel_ids = Vec::with_capacity(spans.len());
    for span in spans {
        let resolved_rid = match out_pkg.relationships().find_by_id(Some(&main_id), &span.rel_id) {
            Some(existing)
                if existing.rel_type == REL_TYPE_SUBDOCUMENT
                    && existing.target_mode == TargetMode::External =>
            {
                existing.id.clone()
            }
            Some(_) => add_relationship(
                &mut out_pkg,
                Some(&main_id),
                REL_TYPE_SUBDOCUMENT,
                &span.target_path,
                TargetMode::External,
            )?,
            None => add_relationship_preserving_id(
                &mut out_pkg,
                Some(&main_id),
                &span.rel_id,
                REL_TYPE_SUBDOCUMENT,
                &span.target_path,
                TargetMode::External,
            )?,
        };
        span_rel_ids.push(resolved_rid);
    }

    let mut break_ids = BTreeSet::new();
    let mut block_to_span = BTreeMap::new();
    let mut surviving_blocks_by_span = vec![false; spans.len()];
    for (s_idx, span) in spans.iter().enumerate() {
        if let Some(id) = span.leading_break_id {
            break_ids.insert(id);
        }
        if let Some(id) = span.trailing_break_id {
            break_ids.insert(id);
        }
        for &bid in &span.block_ids {
            block_to_span.insert(bid, s_idx);
        }
    }
    for child in &body.children {
        if let Some(ce) = child.as_element()
            && let Some(&s_idx) = block_to_span.get(&ce.id)
        {
            surviving_blocks_by_span[s_idx] = true;
        }
    }
    let mut break_anchor_to_span = BTreeMap::new();
    for (s_idx, span) in spans.iter().enumerate() {
        if !surviving_blocks_by_span[s_idx]
            && let Some(bid) = span.leading_break_id.or(span.trailing_break_id)
        {
            break_anchor_to_span.insert(bid, s_idx);
        }
    }

    let bind_rels_here = body_has_r_conflict(&main_part.root);
    let builder = WmlBuilder::for_part(&main_part);
    let mut alloc = NodeIdAllocator::from_part(&main_part);
    let mut emitted = vec![false; spans.len()];
    let mut next_children = Vec::with_capacity(body.children.len());

    let make_subdoc_para = |rid: &str, alloc: &mut NodeIdAllocator| -> OoxmlNode {
        let p_id = alloc.alloc();
        let sub_id = alloc.alloc();
        let sub_elem = make_subdoc_element(sub_id, rid, &builder, bind_rels_here);
        let p_elem = builder.elem(
            p_id,
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            vec![OoxmlNode::Element(sub_elem)],
        );
        OoxmlNode::Element(p_elem)
    };

    for child in &body.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if let Some(&s_idx) = block_to_span.get(&ce.id) {
            if !emitted[s_idx] {
                emitted[s_idx] = true;
                next_children.push(make_subdoc_para(&span_rel_ids[s_idx], &mut alloc));
            }
            continue;
        }
        if break_ids.contains(&ce.id) {
            if let Some(&s_idx) = break_anchor_to_span.get(&ce.id)
                && !emitted[s_idx]
            {
                emitted[s_idx] = true;
                next_children.push(make_subdoc_para(&span_rel_ids[s_idx], &mut alloc));
            }
            continue;
        }
        if ce.is_wml("sectPr") {
            for (s_idx, was_emitted) in emitted.iter_mut().enumerate() {
                if !*was_emitted {
                    *was_emitted = true;
                    next_children.push(make_subdoc_para(&span_rel_ids[s_idx], &mut alloc));
                }
            }
        }
        next_children.push(child.clone());
    }
    for (s_idx, was_emitted) in emitted.iter_mut().enumerate() {
        if !*was_emitted {
            *was_emitted = true;
            next_children.push(make_subdoc_para(&span_rel_ids[s_idx], &mut alloc));
        }
    }

    let updated_body = body.with_children(next_children);
    let index = crate::tree::PartIndex::build(&main_part);
    let updated_main = replace_element_in_part(&main_part, &index, body.id, updated_body)
        .map_err(map_rej_to_store_err)?;
    ensure_part(&mut out_pkg, updated_main)?;
    gc_unreferenced_main_hf_parts(&mut out_pkg)?;
    validate_package_invariants(&out_pkg)?;
    Ok(out_pkg)
}

/// Merges `others` sequentially into `base`, remapping conflicting IDs/parts and optionally
/// inserting next-page section breaks between merged chapters.
pub fn merge_subdoc_packages(
    base: &OoxmlPackage,
    others: &[&OoxmlPackage],
    insert_section_breaks: bool,
) -> Result<OoxmlPackage, StoreError> {
    if others.len() > MAX_MASTER_SUBDOCS {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!("merge chapter count exceeds limit of {MAX_MASTER_SUBDOCS}"),
        )));
    }
    if package_has_subdocs(base) {
        return Err(StoreError::InvalidArgs(
            "nested subdocument recursion is forbidden".to_owned(),
        ));
    }
    let mut total_bytes = package_expanded_bytes(base)?;
    for other in others {
        if package_has_subdocs(other) {
            return Err(StoreError::InvalidArgs(
                "nested subdocument recursion is forbidden".to_owned(),
            ));
        }
        total_bytes = total_bytes.saturating_add(package_expanded_bytes(other)?);
        if total_bytes > MAX_MASTER_AGGREGATE_BYTES {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!(
                    "merged subdocuments exceed {MAX_MASTER_AGGREGATE_BYTES} bytes"
                ),
            )));
        }
    }

    let mut out_pkg = base.clone();
    if others.is_empty() {
        validate_package_invariants(&out_pkg)?;
        return Ok(out_pkg);
    }

    let mut bookmarks = BookmarkAllocator::from_package(&out_pkg);
    let mut alloc = NodeIdAllocator::from_part(out_pkg.main_part());
    let mut main_part = out_pkg.main_part().clone();
    ensure_part_rels_binding(&mut main_part);
    ensure_part(&mut out_pkg, main_part)?;

    let init_main = out_pkg.main_part().clone();
    let init_body = find_body(&init_main).map_err(map_rej_to_store_err)?.clone();
    let mut current_trailing_sect = body_sect_pr(&init_body).cloned();
    let mut next_children: Vec<OoxmlNode> = init_body
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
        .cloned()
        .collect();

    for (idx, other_pkg) in others.iter().enumerate() {
        let merged = merge_single_subdoc(
            &mut out_pkg,
            other_pkg,
            idx + 1,
            &mut bookmarks,
            &mut alloc,
        )?;
        let cur_main = out_pkg.main_part();
        let builder = WmlBuilder::for_part(cur_main);
        let has_preceding = next_children.iter().any(is_non_empty_body_block);
        let prev_has_sect = next_children.last().is_some_and(node_ends_with_sect_pr);

        if insert_section_breaks && has_preceding && !prev_has_sect {
            let brk = build_next_page_sect_paragraph(
                current_trailing_sect.as_deref(),
                &builder,
                &mut alloc,
            );
            next_children.push(OoxmlNode::Element(brk));
        }
        for blk in merged.blocks {
            next_children.push(OoxmlNode::Element(blk));
        }
        if insert_section_breaks
            && let Some(ch_sect) = merged.trailing_sect.as_deref()
        {
            current_trailing_sect = Some(build_body_trailing_sect(
                ch_sect,
                has_preceding,
                &builder,
                &mut alloc,
            ));
        }
    }

    if let Some(final_sect) = current_trailing_sect {
        next_children.push(OoxmlNode::Element(final_sect));
    }

    let final_main = out_pkg.main_part().clone();
    let final_body = find_body(&final_main).map_err(map_rej_to_store_err)?.clone();
    let updated_body = final_body.with_children(next_children);
    let index = crate::tree::PartIndex::build(&final_main);
    let updated_main = replace_element_in_part(&final_main, &index, final_body.id, updated_body)
        .map_err(map_rej_to_store_err)?;
    ensure_part(&mut out_pkg, updated_main)?;
    gc_unreferenced_main_hf_parts(&mut out_pkg)?;

    if package_expanded_bytes(&out_pkg)? > MAX_MASTER_AGGREGATE_BYTES {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!("merged subdocuments exceed {MAX_MASTER_AGGREGATE_BYTES} bytes"),
        )));
    }
    validate_package_invariants(&out_pkg)?;
    Ok(out_pkg)
}

#[derive(Default)]
struct ExtractedRefs {
    body_rids: BTreeSet<String>,
    hf_rids: BTreeSet<String>,
    fn_ids: BTreeSet<String>,
    en_ids: BTreeSet<String>,
    comment_ids: BTreeSet<String>,
    num_ids: BTreeSet<String>,
    style_ids: BTreeSet<String>,
    bib_tags: BTreeSet<String>,
}

fn collect_citation_tag_from_instr(instr: &str, out: &mut BTreeSet<String>) {
    let mut cursor = 0usize;
    let Some(kw) = next_field_token(instr, &mut cursor) else {
        return;
    };
    if !kw.value.eq_ignore_ascii_case("CITATION") {
        return;
    }
    while let Some(tok) = next_field_token(instr, &mut cursor) {
        if !tok.quoted && tok.value.starts_with('\\') {
            if field_switch_takes_arg(&kw.value, &tok.value)
                && next_field_token(instr, &mut cursor).is_none()
            {
                break;
            }
            continue;
        }
        if !tok.value.is_empty() {
            out.insert(tok.value);
        }
        break;
    }
}

fn scan_para_citations(
    elem: &OoxmlElement,
    stack: &mut Vec<(bool, String)>,
    out: &mut BTreeSet<String>,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if depth > 0 && (ce.kind == NodeKind::Paragraph || ce.is_wml("p")) {
            continue;
        }
        if ce.kind == NodeKind::FldChar || ce.is_wml("fldChar") {
            match ce.wml_attr("fldCharType") {
                Some("begin") => stack.push((false, String::new())),
                Some("separate") => {
                    if let Some(top) = stack.last_mut() {
                        top.0 = true;
                    }
                }
                Some("end") => {
                    if let Some((_, buf)) = stack.pop() {
                        collect_citation_tag_from_instr(&buf, out);
                    }
                }
                _ => {}
            }
        } else if ce.kind == NodeKind::InstrText || ce.is_wml("instrText") {
            let txt = collect_elem_text(ce);
            if let Some((in_result, buf)) = stack.last_mut() {
                if !*in_result {
                    buf.push_str(&txt);
                }
            } else {
                collect_citation_tag_from_instr(&txt, out);
            }
        } else {
            scan_para_citations(ce, stack, out, depth + 1);
        }
    }
}

fn collect_extracted_refs_from_elem(
    elem: &OoxmlElement,
    refs: &mut ExtractedRefs,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if elem.is_wml("headerReference") || elem.is_wml("footerReference") {
        if let Some(rid) = elem.attr(&XmlNamespace::Rels, "id") {
            refs.hf_rids.insert(rid.to_owned());
        }
    } else {
        for attr in &elem.attributes {
            if attr.namespace == XmlNamespace::Rels
                || (attr.namespace == XmlNamespace::None
                    && attr.local_name.as_ref() == "relId"
                    && elem.local_name.as_ref() == "dataModelExt")
            {
                refs.body_rids.insert(attr.value.as_ref().to_owned());
            }
        }
    }

    if elem.is_wml("footnoteReference")
        && let Some(id) = elem.wml_attr("id")
    {
        refs.fn_ids.insert(id.to_owned());
    }
    if elem.is_wml("endnoteReference")
        && let Some(id) = elem.wml_attr("id")
    {
        refs.en_ids.insert(id.to_owned());
    }
    if (elem.kind == NodeKind::CommentRangeStart
        || elem.kind == NodeKind::CommentRangeEnd
        || elem.kind == NodeKind::CommentReference
        || elem.is_wml("commentRangeStart")
        || elem.is_wml("commentRangeEnd")
        || elem.is_wml("commentReference"))
        && let Some(id) = elem.wml_attr("id")
    {
        refs.comment_ids.insert(id.to_owned());
    }
    if elem.is_wml("numId")
        && let Some(val) = elem.wml_attr("val")
        && val != "0"
    {
        refs.num_ids.insert(val.to_owned());
    }
    if (elem.is_wml("pStyle") || elem.is_wml("rStyle") || elem.is_wml("tblStyle"))
        && let Some(val) = elem.wml_attr("val")
    {
        refs.style_ids.insert(val.to_owned());
    }
    if (elem.kind == NodeKind::FldSimple || elem.is_wml("fldSimple"))
        && let Some(instr) = elem.wml_attr("instr")
    {
        collect_citation_tag_from_instr(instr, &mut refs.bib_tags);
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        let mut stack = Vec::new();
        scan_para_citations(elem, &mut stack, &mut refs.bib_tags, 0);
    }

    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_extracted_refs_from_elem(ce, refs, depth + 1);
        }
    }
}

fn collect_style_num_ids(master: &OoxmlPackage, style_ids: &BTreeSet<String>, num_ids: &mut BTreeSet<String>) {
    let Some(styles) = styles_part(master) else {
        return;
    };
    let mut by_id: BTreeMap<&str, &OoxmlElement> = BTreeMap::new();
    for child in &styles.root.children {
        if let Some(ce) = child.as_element()
            && ce.is_wml("style")
            && let Some(sid) = ce.wml_attr("styleId")
        {
            by_id.insert(sid, ce.as_ref());
        }
    }
    let mut visited = BTreeSet::new();
    let mut queue: Vec<String> = style_ids.iter().cloned().collect();
    while let Some(sid) = queue.pop() {
        if !visited.insert(sid.clone()) {
            continue;
        }
        let Some(style_elem) = by_id.get(sid.as_str()) else {
            continue;
        };
        let mut style_refs = ExtractedRefs::default();
        collect_extracted_refs_from_elem(style_elem, &mut style_refs, 0);
        num_ids.extend(style_refs.num_ids);
        for child in &style_elem.children {
            if let Some(ce) = child.as_element()
                && (ce.is_wml("basedOn") || ce.is_wml("next") || ce.is_wml("link"))
                && let Some(next_id) = ce.wml_attr("val")
            {
                queue.push(next_id.to_owned());
            }
        }
    }
}

fn is_extract_stripped_rel_type(rel_type: &str) -> bool {
    is_payload_relationship_type(rel_type)
        || is_diagram_or_chart_rel_type(rel_type)
        || matches!(
            rel_type,
            REL_TYPE_HYPERLINK
                | REL_TYPE_HEADER
                | REL_TYPE_FOOTER
                | REL_TYPE_FOOTNOTES
                | REL_TYPE_ENDNOTES
                | REL_TYPE_COMMENTS
                | REL_TYPE_COMMENTS_EXTENDED
                | REL_TYPE_COMMENTS_IDS
                | REL_TYPE_COMMENTS_EXTENSIBLE
                | REL_TYPE_NUMBERING
                | REL_TYPE_SUBDOCUMENT
        )
}

fn clean_cloned_base_subdoc(pkg: &mut OoxmlPackage) -> Result<bool, StoreError> {
    let main_id = pkg.main_part_id().clone();
    let mut had_bib = false;

    let bib_ns = XmlNamespace::from_uri(BIB_NS);
    let mut bib_custom_xml_parts = Vec::new();
    for (pid, part) in pkg.parts() {
        if part.root.namespace == bib_ns && part.root.local_name.as_ref() == "Sources" {
            had_bib = true;
            bib_custom_xml_parts.push(pid.clone());
        }
    }

    let stale_rels: Vec<(String, Option<PartId>)> = pkg
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .filter(|r| is_extract_stripped_rel_type(&r.rel_type))
        .map(|r| {
            let target = (r.target_mode == TargetMode::Internal)
                .then(|| r.resolved_target.clone())
                .flatten();
            (r.id.clone(), target)
        })
        .collect();

    for (rid, _) in &stale_rels {
        remove_relationship(pkg, Some(&main_id), rid)?;
    }

    // Also drop sub-relationships and parts from previously linked content parts so stale
    // images, headers/footers, notes, comments, diagrams, charts, or numbering don't linger.
    let mut queue: Vec<PartId> = stale_rels
        .into_iter()
        .filter_map(|(_, target)| target)
        .collect();
    while let Some(part_id) = queue.pop() {
        if is_part_targeted(pkg, &part_id) {
            continue;
        }
        let child_rels: Vec<(String, Option<PartId>)> = pkg
            .relationships()
            .for_owner(Some(&part_id))
            .iter()
            .map(|r| {
                let target = (r.target_mode == TargetMode::Internal)
                    .then(|| r.resolved_target.clone())
                    .flatten();
                (r.id.clone(), target)
            })
            .collect();
        for (crid, ctarget) in child_rels {
            remove_relationship(pkg, Some(&part_id), &crid)?;
            if let Some(t) = ctarget {
                queue.push(t);
            }
        }
        let _ = remove_part(pkg, &part_id)?;
    }

    // Keep base customXml bibliography slot intact for overwrite/clear, or drop non-bib leftovers?
    // Non-bib customXml stays untouched because REL_TYPE_CUSTOM_XML wasn't stripped.
    let _ = bib_custom_xml_parts;
    Ok(had_bib)
}

fn copy_theme_from_master(
    master: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<(), StoreError> {
    let master_main = master.main_part_id();
    let out_main = out_pkg.main_part_id().clone();
    let mut bookmarks = BookmarkAllocator::from_package(out_pkg);
    let empty_ctx = ChapterRemapCtx::default();
    for rel in master.relationships().for_owner(Some(master_main)) {
        if rel.rel_type == REL_TYPE_THEME && rel.target_mode == TargetMode::Internal {
            let _ = copy_nested_part_graph(
                out_pkg,
                master,
                &out_main,
                rel,
                0,
                &empty_ctx,
                &mut bookmarks,
                copied_parts,
                0,
            )?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn copy_selected_owner_relationships(
    out_pkg: &mut OoxmlPackage,
    src_pkg: &OoxmlPackage,
    src_owner: &PartId,
    out_owner: &PartId,
    selected_rids: &BTreeSet<String>,
    base_ctx: &ChapterRemapCtx,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<BTreeMap<String, String>, StoreError> {
    let mut rid_map = BTreeMap::new();
    for rel in src_pkg.relationships().for_owner(Some(src_owner)) {
        if !selected_rids.contains(&rel.id) {
            continue;
        }
        if is_payload_relationship_type(&rel.rel_type) {
            if let Some(new_id) =
                copy_payload_relationship(out_pkg, src_pkg, out_owner, rel, 0, copied_parts)?
            {
                rid_map.insert(rel.id.clone(), new_id);
            }
        } else if rel.rel_type == REL_TYPE_HYPERLINK {
            if rel.target_mode == TargetMode::External {
                let new_id = add_relationship(
                    out_pkg,
                    Some(out_owner),
                    REL_TYPE_HYPERLINK,
                    &rel.raw_target,
                    TargetMode::External,
                )?;
                rid_map.insert(rel.id.clone(), new_id);
            }
        } else if is_diagram_or_chart_rel_type(&rel.rel_type)
            && let Some(new_id) = copy_nested_part_graph(
                out_pkg,
                src_pkg,
                out_owner,
                rel,
                0,
                base_ctx,
                bookmarks,
                copied_parts,
                0,
            )?
        {
            rid_map.insert(rel.id.clone(), new_id);
        }
    }
    Ok(rid_map)
}

fn allocate_clean_hf_part_id(pkg: &OoxmlPackage, is_header: bool) -> Result<PartId, StoreError> {
    let stem = if is_header { "header" } else { "footer" };
    let mut seq = 1usize;
    loop {
        let cand = PartId::new(format!("word/{stem}{seq}.xml"))?;
        if !part_name_exists(pkg, &cand) {
            return Ok(cand);
        }
        seq = seq.saturating_add(1);
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_hf_parts_from_master(
    master: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    hf_rids: &BTreeSet<String>,
    global_refs: &mut ExtractedRefs,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<BTreeMap<String, String>, StoreError> {
    let mut rid_map = BTreeMap::new();
    let master_main = master.main_part_id();
    let out_main = out_pkg.main_part_id().clone();
    let mut copied_hf_by_src: BTreeMap<String, PartId> = BTreeMap::new();

    for rel in master.relationships().for_owner(Some(master_main)) {
        if !hf_rids.contains(&rel.id)
            || (rel.rel_type != REL_TYPE_HEADER && rel.rel_type != REL_TYPE_FOOTER)
            || rel.target_mode != TargetMode::Internal
        {
            continue;
        }
        let Some(src_part_id) = &rel.resolved_target else {
            continue;
        };
        let Some(src_part) = master.part(src_part_id) else {
            continue;
        };
        let src_key = part_name_key(src_part_id.as_str());
        let dest_id = if let Some(existing) = copied_hf_by_src.get(&src_key) {
            existing.clone()
        } else {
            let is_header = rel.rel_type == REL_TYPE_HEADER;
            let allocated = allocate_clean_hf_part_id(out_pkg, is_header)?;
            copied_hf_by_src.insert(src_key, allocated.clone());

            let expected_ct = if is_header {
                CONTENT_TYPE_HEADER
            } else {
                CONTENT_TYPE_FOOTER
            };
            let mut dest_part = OoxmlPart {
                part_id: allocated.clone(),
                content_type: expected_ct.to_owned(),
                root: Arc::clone(&src_part.root),
            };
            ensure_part(out_pkg, dest_part.clone())?;

            let mut hf_refs = ExtractedRefs::default();
            collect_extracted_refs_from_elem(&src_part.root, &mut hf_refs, 0);
            global_refs.num_ids.extend(hf_refs.num_ids);
            global_refs.style_ids.extend(hf_refs.style_ids);
            global_refs.comment_ids.extend(hf_refs.comment_ids);
            global_refs.bib_tags.extend(hf_refs.bib_tags);

            let empty_ctx = ChapterRemapCtx::default();
            let hf_rid_map = copy_selected_owner_relationships(
                out_pkg,
                master,
                src_part_id,
                &allocated,
                &hf_refs.body_rids,
                &empty_ctx,
                bookmarks,
                copied_parts,
            )?;
            if !hf_rid_map.is_empty() {
                let hf_ctx = ChapterRemapCtx {
                    rid_map: hf_rid_map,
                    ..ChapterRemapCtx::default()
                };
                let builder = WmlBuilder::for_part(&dest_part);
                let mut alloc = NodeIdAllocator::from_part(&dest_part);
                dest_part.root =
                    remap_cloned_element(&dest_part.root, &hf_ctx, &builder, &mut alloc, 0);
                ensure_part(out_pkg, dest_part)?;
            }
            allocated
        };

        let rel_target = rel_target_from_owner(&out_main, &dest_id);
        let new_id = add_relationship(
            out_pkg,
            Some(&out_main),
            &rel.rel_type,
            &rel_target,
            TargetMode::Internal,
        )?;
        rid_map.insert(rel.id.clone(), new_id);
    }
    Ok(rid_map)
}

fn extract_notes_from_master(
    master: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    note_kind: NoteKind,
    note_ids: &BTreeSet<String>,
    global_refs: &mut ExtractedRefs,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<(), StoreError> {
    if note_ids.is_empty() {
        return Ok(());
    }
    let Some(src_notes_id) = resolve_notes_part_id(master, note_kind) else {
        return Ok(());
    };
    let Some(src_notes_part) = master.part(&src_notes_id) else {
        return Ok(());
    };
    let selected_notes: Vec<&Arc<OoxmlElement>> = src_notes_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            e.kind == NodeKind::Note
                && e.wml_attr("id").is_some_and(|id| note_ids.contains(id))
        })
        .collect();
    if selected_notes.is_empty() {
        return Ok(());
    }

    let mut note_refs = ExtractedRefs::default();
    for note in &selected_notes {
        collect_extracted_refs_from_elem(note, &mut note_refs, 0);
    }
    global_refs.num_ids.extend(note_refs.num_ids);
    global_refs.style_ids.extend(note_refs.style_ids);
    global_refs.comment_ids.extend(note_refs.comment_ids);
    global_refs.bib_tags.extend(note_refs.bib_tags);

    let mut touched = Vec::new();
    let mut out_notes_part = ensure_notes_part_with_separators(out_pkg, note_kind, &mut touched)
        .map_err(map_rej_to_store_err)?;
    let (_, extra_bindings) = merge_root_bindings(
        &mut out_notes_part,
        src_notes_part.root.namespace_bindings(),
    );
    let empty_ctx = ChapterRemapCtx::default();
    let note_rid_map = copy_selected_owner_relationships(
        out_pkg,
        master,
        &src_notes_id,
        &out_notes_part.part_id,
        &note_refs.body_rids,
        &empty_ctx,
        bookmarks,
        copied_parts,
    )?;
    let note_ctx = ChapterRemapCtx {
        rid_map: note_rid_map,
        ..ChapterRemapCtx::default()
    };
    let builder = WmlBuilder::for_part(&out_notes_part);
    let mut alloc = NodeIdAllocator::from_part(&out_notes_part);
    let mut next_children = out_notes_part.root.children.to_vec();
    for note in selected_notes {
        let remapped = remap_cloned_element(note, &note_ctx, &builder, &mut alloc, 0);
        let with_bindings = attach_missing_bindings(remapped, &extra_bindings);
        next_children.push(OoxmlNode::Element(with_bindings));
    }
    out_notes_part.root = out_notes_part.root.with_children(next_children);
    ensure_part(out_pkg, out_notes_part)?;
    Ok(())
}

fn collect_elem_para_ids(elem: &OoxmlElement, out: &mut BTreeSet<String>, depth: usize) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for attr in &elem.attributes {
        if attr.local_name.as_ref() == "paraId" {
            out.insert(attr.value.to_ascii_uppercase());
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_elem_para_ids(ce, out, depth + 1);
        }
    }
}

fn attr_upper_by_local(elem: &OoxmlElement, local: &str) -> Option<String> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local && !a.value.is_empty())
        .map(|a| a.value.to_ascii_uppercase())
}

fn add_comment_thread_edge(adj: &mut BTreeMap<String, Vec<String>>, a: &str, b: &str) {
    if a.is_empty() || b.is_empty() || a == b {
        return;
    }
    adj.entry(a.to_owned()).or_default().push(b.to_owned());
    adj.entry(b.to_owned()).or_default().push(a.to_owned());
}

type CommentParaMaps = (BTreeMap<String, Vec<String>>, BTreeMap<String, Vec<String>>);

fn collect_comment_para_maps(src_comments_part: &OoxmlPart) -> CommentParaMaps {
    let mut comment_to_paras: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut para_to_comments: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for child in &src_comments_part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if !(ce.kind == NodeKind::Comment || ce.is_wml("comment")) {
            continue;
        }
        let Some(cid) = ce.wml_attr("id") else {
            continue;
        };
        let mut p_ids = BTreeSet::new();
        collect_elem_para_ids(ce, &mut p_ids, 0);
        for pid in p_ids {
            comment_to_paras
                .entry(cid.to_owned())
                .or_default()
                .push(pid.clone());
            para_to_comments
                .entry(pid)
                .or_default()
                .push(cid.to_owned());
        }
    }
    (comment_to_paras, para_to_comments)
}

fn collect_comment_thread_edges(
    master: &OoxmlPackage,
    para_to_comments: &BTreeMap<String, Vec<String>>,
) -> BTreeMap<String, Vec<String>> {
    let mut para_adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(ext_id) =
        resolve_main_related_part_id(master, REL_TYPE_COMMENTS_EXTENDED, "word/commentsExtended.xml")
        && let Some(ext_part) = master.part(&ext_id)
    {
        for ce in ext_part.root.children.iter().filter_map(OoxmlNode::as_element) {
            if let (Some(pid), Some(parent_pid)) = (
                attr_upper_by_local(ce, "paraId"),
                attr_upper_by_local(ce, "paraIdParent"),
            ) {
                add_comment_thread_edge(&mut para_adj, &parent_pid, &pid);
            }
        }
    }

    if let Some(ids_id) =
        resolve_main_related_part_id(master, REL_TYPE_COMMENTS_IDS, "word/commentsIds.xml")
        && let Some(ids_part) = master.part(&ids_id)
    {
        let mut durable_to_para: BTreeMap<String, String> = BTreeMap::new();
        for ce in ids_part.root.children.iter().filter_map(OoxmlNode::as_element) {
            if let (Some(pid), Some(did)) = (
                attr_upper_by_local(ce, "paraId"),
                attr_upper_by_local(ce, "durableId"),
            ) {
                durable_to_para.insert(did, pid);
            }
        }
        for ce in ids_part.root.children.iter().filter_map(OoxmlNode::as_element) {
            let Some(parent_ref) = attr_upper_by_local(ce, "parentId") else {
                continue;
            };
            let child_para = attr_upper_by_local(ce, "paraId").or_else(|| {
                attr_upper_by_local(ce, "durableId")
                    .and_then(|d| durable_to_para.get(&d).cloned())
            });
            let parent_para = durable_to_para.get(&parent_ref).cloned().or_else(|| {
                (para_to_comments.contains_key(&parent_ref) || para_adj.contains_key(&parent_ref))
                    .then_some(parent_ref)
            });
            if let (Some(p_para), Some(c_para)) = (parent_para, child_para) {
                add_comment_thread_edge(&mut para_adj, &p_para, &c_para);
            }
        }
    }
    para_adj
}

fn enqueue_comment_paras(
    pids: &[String],
    depth: usize,
    visited: &mut BTreeSet<String>,
    queue: &mut VecDeque<(String, usize)>,
) {
    for pid in pids {
        if visited.insert(pid.clone()) {
            queue.push_back((pid.clone(), depth));
        }
    }
}

fn expand_comment_thread_ids(
    master: &OoxmlPackage,
    src_comments_part: &OoxmlPart,
    initial_comment_ids: &BTreeSet<String>,
) -> BTreeSet<String> {
    if initial_comment_ids.is_empty() {
        return BTreeSet::new();
    }
    let (comment_to_paras, para_to_comments) = collect_comment_para_maps(src_comments_part);
    let para_adj = collect_comment_thread_edges(master, &para_to_comments);

    let mut expanded = initial_comment_ids.clone();
    let mut visited_paras = BTreeSet::new();
    let mut queue = VecDeque::new();
    for cid in initial_comment_ids {
        if let Some(pids) = comment_to_paras.get(cid) {
            enqueue_comment_paras(pids, 0, &mut visited_paras, &mut queue);
        }
    }

    let mut iters = 0usize;
    while iters < MAX_COMMENT_THREAD_ITERS
        && let Some((para_id, depth)) = queue.pop_front()
    {
        iters += 1;
        if let Some(cids) = para_to_comments.get(&para_id) {
            for cid in cids {
                if expanded.insert(cid.clone())
                    && depth < MAX_COMMENT_THREAD_DEPTH
                    && let Some(pids) = comment_to_paras.get(cid)
                {
                    enqueue_comment_paras(pids, depth + 1, &mut visited_paras, &mut queue);
                }
            }
        }
        if depth < MAX_COMMENT_THREAD_DEPTH
            && let Some(neighbors) = para_adj.get(&para_id)
        {
            enqueue_comment_paras(neighbors, depth + 1, &mut visited_paras, &mut queue);
        }
    }

    expanded
}

fn extract_comments_from_master(
    master: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    comment_ids: &BTreeSet<String>,
    global_refs: &mut ExtractedRefs,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<(), StoreError> {
    if comment_ids.is_empty() {
        return Ok(());
    }
    let Some(src_comments_id) =
        resolve_main_related_part_id(master, REL_TYPE_COMMENTS, "word/comments.xml")
    else {
        return Ok(());
    };
    let Some(src_comments_part) = master.part(&src_comments_id) else {
        return Ok(());
    };
    let expanded_comment_ids =
        expand_comment_thread_ids(master, src_comments_part, comment_ids);
    let selected_comments: Vec<&Arc<OoxmlElement>> = src_comments_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            (e.kind == NodeKind::Comment || e.is_wml("comment"))
                && e.wml_attr("id")
                    .is_some_and(|id| expanded_comment_ids.contains(id))
        })
        .collect();
    if selected_comments.is_empty() {
        return Ok(());
    }

    let mut c_refs = ExtractedRefs::default();
    let mut para_ids = BTreeSet::new();
    for c in &selected_comments {
        collect_extracted_refs_from_elem(c, &mut c_refs, 0);
        collect_elem_para_ids(c, &mut para_ids, 0);
    }
    global_refs.num_ids.extend(c_refs.num_ids);
    global_refs.style_ids.extend(c_refs.style_ids);
    global_refs.bib_tags.extend(c_refs.bib_tags);

    let mut out_comments_part = ensure_comments_target_part(
        out_pkg,
        REL_TYPE_COMMENTS,
        "word/comments.xml",
        CONTENT_TYPE_COMMENTS,
        &src_comments_part.root,
    )?;
    let (_, extra_bindings) = merge_root_bindings(
        &mut out_comments_part,
        src_comments_part.root.namespace_bindings(),
    );
    let empty_ctx = ChapterRemapCtx::default();
    let comment_rid_map = copy_selected_owner_relationships(
        out_pkg,
        master,
        &src_comments_id,
        &out_comments_part.part_id,
        &c_refs.body_rids,
        &empty_ctx,
        bookmarks,
        copied_parts,
    )?;
    let comment_ctx = ChapterRemapCtx {
        rid_map: comment_rid_map,
        ..ChapterRemapCtx::default()
    };
    let builder = WmlBuilder::for_part(&out_comments_part);
    let mut alloc = NodeIdAllocator::from_part(&out_comments_part);
    let mut next_children = out_comments_part.root.children.to_vec();
    for c in selected_comments {
        let remapped = remap_cloned_element(c, &comment_ctx, &builder, &mut alloc, 0);
        let with_bindings = attach_missing_bindings(remapped, &extra_bindings);
        next_children.push(OoxmlNode::Element(with_bindings));
    }
    out_comments_part.root = out_comments_part.root.with_children(next_children);
    ensure_part(out_pkg, out_comments_part)?;

    if let Some(src_ext_id) =
        resolve_main_related_part_id(master, REL_TYPE_COMMENTS_EXTENDED, "word/commentsExtended.xml")
        && let Some(src_ext_part) = master.part(&src_ext_id)
    {
        let matched: Vec<&Arc<OoxmlElement>> = src_ext_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| {
                e.attributes.iter().any(|a| {
                    a.local_name.as_ref() == "paraId"
                        && para_ids.contains(&a.value.to_ascii_uppercase())
                })
            })
            .collect();
        if !matched.is_empty() {
            let mut out_ext = ensure_comments_target_part(
                out_pkg,
                REL_TYPE_COMMENTS_EXTENDED,
                "word/commentsExtended.xml",
                CONTENT_TYPE_COMMENTS_EXTENDED,
                &src_ext_part.root,
            )?;
            let (_, ext_bindings) =
                merge_root_bindings(&mut out_ext, src_ext_part.root.namespace_bindings());
            let b = WmlBuilder::for_part(&out_ext);
            let mut a = NodeIdAllocator::from_part(&out_ext);
            let mut kids = out_ext.root.children.to_vec();
            for m in matched {
                let adapted = attach_missing_bindings(adapt_element_fresh(m, &b, &mut a), &ext_bindings);
                kids.push(OoxmlNode::Element(adapted));
            }
            out_ext.root = out_ext.root.with_children(kids);
            ensure_part(out_pkg, out_ext)?;
        }
    }

    let mut durable_ids = BTreeSet::new();
    if let Some(src_ids_id) =
        resolve_main_related_part_id(master, REL_TYPE_COMMENTS_IDS, "word/commentsIds.xml")
        && let Some(src_ids_part) = master.part(&src_ids_id)
    {
        let matched: Vec<&Arc<OoxmlElement>> = src_ids_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| {
                e.attributes.iter().any(|a| {
                    a.local_name.as_ref() == "paraId"
                        && para_ids.contains(&a.value.to_ascii_uppercase())
                })
            })
            .collect();
        if !matched.is_empty() {
            let mut out_ids = ensure_comments_target_part(
                out_pkg,
                REL_TYPE_COMMENTS_IDS,
                "word/commentsIds.xml",
                CONTENT_TYPE_COMMENTS_IDS,
                &src_ids_part.root,
            )?;
            let (_, ids_bindings) =
                merge_root_bindings(&mut out_ids, src_ids_part.root.namespace_bindings());
            let b = WmlBuilder::for_part(&out_ids);
            let mut a = NodeIdAllocator::from_part(&out_ids);
            let mut kids = out_ids.root.children.to_vec();
            for m in matched {
                for attr in &m.attributes {
                    if attr.local_name.as_ref() == "durableId" {
                        durable_ids.insert(attr.value.to_ascii_uppercase());
                    }
                }
                let adapted = attach_missing_bindings(adapt_element_fresh(m, &b, &mut a), &ids_bindings);
                kids.push(OoxmlNode::Element(adapted));
            }
            out_ids.root = out_ids.root.with_children(kids);
            ensure_part(out_pkg, out_ids)?;
        }
    }

    if !durable_ids.is_empty()
        && let Some(src_cex_id) = resolve_main_related_part_id(
            master,
            REL_TYPE_COMMENTS_EXTENSIBLE,
            "word/commentsExtensible.xml",
        )
        && let Some(src_cex_part) = master.part(&src_cex_id)
    {
        let matched: Vec<&Arc<OoxmlElement>> = src_cex_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| {
                e.attributes.iter().any(|a| {
                    a.local_name.as_ref() == "durableId"
                        && durable_ids.contains(&a.value.to_ascii_uppercase())
                })
            })
            .collect();
        if !matched.is_empty() {
            let mut out_cex = ensure_comments_target_part(
                out_pkg,
                REL_TYPE_COMMENTS_EXTENSIBLE,
                "word/commentsExtensible.xml",
                CONTENT_TYPE_COMMENTS_EXTENSIBLE,
                &src_cex_part.root,
            )?;
            let (_, cex_bindings) =
                merge_root_bindings(&mut out_cex, src_cex_part.root.namespace_bindings());
            let b = WmlBuilder::for_part(&out_cex);
            let mut a = NodeIdAllocator::from_part(&out_cex);
            let mut kids = out_cex.root.children.to_vec();
            for m in matched {
                let adapted = attach_missing_bindings(adapt_element_fresh(m, &b, &mut a), &cex_bindings);
                kids.push(OoxmlNode::Element(adapted));
            }
            out_cex.root = out_cex.root.with_children(kids);
            ensure_part(out_pkg, out_cex)?;
        }
    }

    Ok(())
}

fn extract_numbering_from_master(
    master: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    num_ids: &BTreeSet<String>,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<(), StoreError> {
    if num_ids.is_empty() {
        return Ok(());
    }
    let Some(src_num_id) = resolve_numbering_part_id(master) else {
        return Ok(());
    };
    let Some(src_num_part) = master.part(&src_num_id) else {
        return Ok(());
    };

    let selected_nums: Vec<&Arc<OoxmlElement>> = src_num_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("num") && e.wml_attr("numId").is_some_and(|id| num_ids.contains(id)))
        .collect();
    if selected_nums.is_empty() {
        return Ok(());
    }

    let mut abs_ids = BTreeSet::new();
    for num in &selected_nums {
        for child in &num.children {
            if let Some(ce) = child.as_element()
                && ce.is_wml("abstractNumId")
                && let Some(val) = ce.wml_attr("val")
            {
                abs_ids.insert(val.to_owned());
            }
        }
    }
    let selected_abs: Vec<&Arc<OoxmlElement>> = src_num_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            e.is_wml("abstractNum")
                && e.wml_attr("abstractNumId")
                    .is_some_and(|id| abs_ids.contains(id))
        })
        .collect();

    let mut num_refs = ExtractedRefs::default();
    for abs in &selected_abs {
        collect_extracted_refs_from_elem(abs, &mut num_refs, 0);
    }

    let out_num_id = ensure_numbering_part(out_pkg)?;
    let mut out_num_part = out_pkg
        .part(&out_num_id)
        .ok_or_else(|| StoreError::MissingPart(out_num_id.clone()))?
        .clone();
    let empty_ctx = ChapterRemapCtx::default();
    let num_rid_map = copy_selected_owner_relationships(
        out_pkg,
        master,
        &src_num_id,
        &out_num_id,
        &num_refs.body_rids,
        &empty_ctx,
        bookmarks,
        copied_parts,
    )?;
    let num_ctx = ChapterRemapCtx {
        rid_map: num_rid_map,
        ..ChapterRemapCtx::default()
    };
    let builder = WmlBuilder::for_part(&out_num_part);
    let mut alloc = NodeIdAllocator::from_part(&out_num_part);

    let mut pending_abs: Vec<Arc<OoxmlElement>> = selected_abs
        .into_iter()
        .map(|abs| remap_cloned_element(abs, &num_ctx, &builder, &mut alloc, 0))
        .collect();
    let mut pending_nums: Vec<Arc<OoxmlElement>> = selected_nums
        .into_iter()
        .map(|num| remap_cloned_element(num, &num_ctx, &builder, &mut alloc, 0))
        .collect();

    for abs in pending_abs.drain(..) {
        if !pending_nums.is_empty() {
            let num = pending_nums.remove(0);
            out_num_part.root =
                insert_abstract_and_num_in_order(&out_num_part.root, Some(abs), num);
        } else {
            out_num_part.root = insert_abstract_only(&out_num_part.root, abs);
        }
    }
    for num in pending_nums {
        out_num_part.root = insert_abstract_and_num_in_order(&out_num_part.root, None, num);
    }
    ensure_part(out_pkg, out_num_part)?;
    Ok(())
}

fn strip_nested_subdocs_from_elem(elem: &Arc<OoxmlElement>, depth: usize) -> Arc<OoxmlElement> {
    if depth > MAX_WALK_DEPTH {
        return Arc::clone(elem);
    }
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if is_subdoc_elem(ce) {
            changed = true;
            continue;
        }
        let updated = strip_nested_subdocs_from_elem(ce, depth + 1);
        if !Arc::ptr_eq(&updated, ce) {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(updated));
    }
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

#[derive(Default)]
struct CommentRangeScan {
    has_start: bool,
    has_end: bool,
    has_ref: bool,
    unclosed_start: bool,
    needs_prepend_start: bool,
}

#[derive(Default)]
struct MoveRangeScan {
    has_start: bool,
    unclosed_start: bool,
    needs_prepend_start: bool,
}

#[derive(Default)]
struct ReviewRangeTracker {
    comment_order: Vec<String>,
    comments: BTreeMap<String, CommentRangeScan>,
    move_from_order: Vec<String>,
    move_from: BTreeMap<String, MoveRangeScan>,
    move_to_order: Vec<String>,
    move_to: BTreeMap<String, MoveRangeScan>,
}

fn record_move_marker(
    order: &mut Vec<String>,
    map: &mut BTreeMap<String, MoveRangeScan>,
    id: &str,
    is_start: bool,
) {
    if !map.contains_key(id) {
        order.push(id.to_owned());
    }
    let st = map.entry(id.to_owned()).or_default();
    if is_start {
        st.has_start = true;
        st.unclosed_start = true;
    } else if st.unclosed_start {
        st.unclosed_start = false;
    } else if !st.has_start {
        st.needs_prepend_start = true;
    }
}

fn scan_review_markers_in_elem(
    elem: &OoxmlElement,
    tracker: &mut ReviewRangeTracker,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if (elem.kind == NodeKind::CommentRangeStart || elem.is_wml("commentRangeStart"))
        && let Some(id) = elem.wml_attr("id")
    {
        if !tracker.comments.contains_key(id) {
            tracker.comment_order.push(id.to_owned());
        }
        let st = tracker.comments.entry(id.to_owned()).or_default();
        st.has_start = true;
        st.unclosed_start = true;
    } else if (elem.kind == NodeKind::CommentRangeEnd || elem.is_wml("commentRangeEnd"))
        && let Some(id) = elem.wml_attr("id")
    {
        if !tracker.comments.contains_key(id) {
            tracker.comment_order.push(id.to_owned());
        }
        let st = tracker.comments.entry(id.to_owned()).or_default();
        st.has_end = true;
        if st.unclosed_start {
            st.unclosed_start = false;
        } else if !st.has_start {
            st.needs_prepend_start = true;
        }
    } else if (elem.kind == NodeKind::CommentReference || elem.is_wml("commentReference"))
        && let Some(id) = elem.wml_attr("id")
    {
        if !tracker.comments.contains_key(id) {
            tracker.comment_order.push(id.to_owned());
        }
        let st = tracker.comments.entry(id.to_owned()).or_default();
        st.has_ref = true;
        if !st.has_start {
            st.needs_prepend_start = true;
        }
    } else if (elem.kind == NodeKind::MoveFromRangeStart || elem.is_wml("moveFromRangeStart"))
        && let Some(id) = elem.wml_attr("id")
    {
        record_move_marker(&mut tracker.move_from_order, &mut tracker.move_from, id, true);
    } else if (elem.kind == NodeKind::MoveFromRangeEnd || elem.is_wml("moveFromRangeEnd"))
        && let Some(id) = elem.wml_attr("id")
    {
        record_move_marker(&mut tracker.move_from_order, &mut tracker.move_from, id, false);
    } else if (elem.kind == NodeKind::MoveToRangeStart || elem.is_wml("moveToRangeStart"))
        && let Some(id) = elem.wml_attr("id")
    {
        record_move_marker(&mut tracker.move_to_order, &mut tracker.move_to, id, true);
    } else if (elem.kind == NodeKind::MoveToRangeEnd || elem.is_wml("moveToRangeEnd"))
        && let Some(id) = elem.wml_attr("id")
    {
        record_move_marker(&mut tracker.move_to_order, &mut tracker.move_to, id, false);
    }

    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            scan_review_markers_in_elem(ce, tracker, depth + 1);
        }
    }
}

fn make_range_marker_node(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    kind: NodeKind,
    local_name: &str,
    id: &str,
) -> OoxmlNode {
    let elem = builder.elem(
        alloc.alloc(),
        kind,
        local_name,
        vec![builder.attr("id", id)],
        Vec::new(),
    );
    OoxmlNode::Element(elem)
}

fn balance_split_review_ranges(
    blocks: &mut Vec<Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    if blocks.is_empty() {
        return;
    }
    let mut tracker = ReviewRangeTracker::default();
    for blk in blocks.iter() {
        scan_review_markers_in_elem(blk, &mut tracker, 0);
    }

    let mut prepend_nodes = Vec::new();
    for id in &tracker.comment_order {
        if let Some(st) = tracker.comments.get_mut(id)
            && st.needs_prepend_start
        {
            prepend_nodes.push(make_range_marker_node(
                builder,
                alloc,
                NodeKind::CommentRangeStart,
                "commentRangeStart",
                id,
            ));
            if !st.has_end {
                st.unclosed_start = true;
            }
        }
    }
    for id in &tracker.move_from_order {
        if tracker.move_from.get(id).is_some_and(|s| s.needs_prepend_start) {
            prepend_nodes.push(make_range_marker_node(
                builder,
                alloc,
                NodeKind::MoveFromRangeStart,
                "moveFromRangeStart",
                id,
            ));
        }
    }
    for id in &tracker.move_to_order {
        if tracker.move_to.get(id).is_some_and(|s| s.needs_prepend_start) {
            prepend_nodes.push(make_range_marker_node(
                builder,
                alloc,
                NodeKind::MoveToRangeStart,
                "moveToRangeStart",
                id,
            ));
        }
    }

    let mut append_nodes = Vec::new();
    for id in &tracker.comment_order {
        if let Some(st) = tracker.comments.get(id)
            && st.unclosed_start
        {
            append_nodes.push(make_range_marker_node(
                builder,
                alloc,
                NodeKind::CommentRangeEnd,
                "commentRangeEnd",
                id,
            ));
            if !st.has_ref {
                let ref_marker = make_range_marker_node(
                    builder,
                    alloc,
                    NodeKind::CommentReference,
                    "commentReference",
                    id,
                );
                let run = builder.elem(
                    alloc.alloc(),
                    NodeKind::Run,
                    "r",
                    Vec::new(),
                    vec![ref_marker],
                );
                append_nodes.push(OoxmlNode::Element(run));
            }
        }
    }
    for id in &tracker.move_from_order {
        if tracker.move_from.get(id).is_some_and(|s| s.unclosed_start) {
            append_nodes.push(make_range_marker_node(
                builder,
                alloc,
                NodeKind::MoveFromRangeEnd,
                "moveFromRangeEnd",
                id,
            ));
        }
    }
    for id in &tracker.move_to_order {
        if tracker.move_to.get(id).is_some_and(|s| s.unclosed_start) {
            append_nodes.push(make_range_marker_node(
                builder,
                alloc,
                NodeKind::MoveToRangeEnd,
                "moveToRangeEnd",
                id,
            ));
        }
    }

    if !prepend_nodes.is_empty() {
        let first_is_para = blocks
            .first()
            .is_some_and(|p| p.kind == NodeKind::Paragraph || p.is_wml("p"));
        if first_is_para {
            let first = &mut blocks[0];
            let ppr_after_idx = first
                .children
                .iter()
                .position(|c| {
                    c.kind() == Some(NodeKind::ParagraphProperties)
                        || c.as_element().is_some_and(|e| e.is_wml("pPr"))
                })
                .map_or(0, |i| i + 1);
            let mut next_children =
                Vec::with_capacity(first.children.len() + prepend_nodes.len());
            next_children.extend_from_slice(&first.children[..ppr_after_idx]);
            next_children.extend(prepend_nodes);
            next_children.extend_from_slice(&first.children[ppr_after_idx..]);
            *first = first.with_children(next_children);
        } else {
            let para = builder.elem(
                alloc.alloc(),
                NodeKind::Paragraph,
                "p",
                Vec::new(),
                prepend_nodes,
            );
            blocks.insert(0, para);
        }
    }

    if !append_nodes.is_empty() {
        let last_is_para = blocks
            .last()
            .is_some_and(|p| p.kind == NodeKind::Paragraph || p.is_wml("p"));
        if last_is_para {
            if let Some(last) = blocks.last_mut() {
                let mut next_children =
                    Vec::with_capacity(last.children.len() + append_nodes.len());
                next_children.extend(last.children.iter().cloned());
                next_children.extend(append_nodes);
                *last = last.with_children(next_children);
            }
        } else {
            let para = builder.elem(
                alloc.alloc(),
                NodeKind::Paragraph,
                "p",
                Vec::new(),
                append_nodes,
            );
            blocks.push(para);
        }
    }
}

fn copy_main_related_xml_part(
    source: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    rel_type: &str,
    default_path: &str,
    canonical_ct: &str,
) -> Result<Option<(PartId, PartId)>, StoreError> {
    let Some(src_id) = resolve_main_related_part_id(source, rel_type, default_path) else {
        return Ok(None);
    };
    let Some(src_part) = source.part(&src_id) else {
        return Ok(None);
    };
    let out_id = PartId::new(default_path)?;
    let mut cloned = src_part.clone();
    cloned.part_id = out_id.clone();
    cloned.content_type = canonical_ct.to_owned();
    ensure_part(out_pkg, cloned)?;
    ensure_main_rel_to_part(out_pkg, rel_type, &out_id)?;
    Ok(Some((src_id, out_id)))
}

fn resolve_root_related_part_id(
    pkg: &OoxmlPackage,
    rel_type: &str,
    fallback_path: &str,
) -> Option<PartId> {
    for rel in pkg.relationships().for_owner(None) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    PartId::new(fallback_path)
        .ok()
        .filter(|id| pkg.part(id).is_some())
}

fn copy_root_related_xml_part(
    source: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    rel_type: &str,
    default_path: &str,
    canonical_ct: &str,
) -> Result<(), StoreError> {
    let Some(src_id) = resolve_root_related_part_id(source, rel_type, default_path) else {
        return Ok(());
    };
    let Some(src_part) = source.part(&src_id) else {
        return Ok(());
    };
    let out_id = PartId::new(default_path)?;
    let mut cloned = src_part.clone();
    cloned.part_id = out_id.clone();
    cloned.content_type = canonical_ct.to_owned();
    ensure_part(out_pkg, cloned)?;
    ensure_owner_rel_to_part(out_pkg, None, rel_type, &out_id)
}

fn copy_review_settings_and_people(
    source: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
) -> Result<(), StoreError> {
    if let Some((src_settings_id, out_settings_id)) = copy_main_related_xml_part(
        source,
        out_pkg,
        REL_TYPE_SETTINGS,
        "word/settings.xml",
        CONTENT_TYPE_SETTINGS,
    )? {
        for rel in source.relationships().for_owner(Some(&src_settings_id)) {
            if rel.target_mode == TargetMode::External
                && out_pkg
                    .relationships()
                    .find_by_id(Some(&out_settings_id), &rel.id)
                    .is_none()
            {
                add_relationship_preserving_id(
                    out_pkg,
                    Some(&out_settings_id),
                    &rel.id,
                    &rel.rel_type,
                    &rel.raw_target,
                    TargetMode::External,
                )?;
            }
        }
    }
    let _ = copy_main_related_xml_part(
        source,
        out_pkg,
        REL_TYPE_PEOPLE,
        "word/people.xml",
        CONTENT_TYPE_PEOPLE,
    )?;
    let _ = copy_main_related_xml_part(
        source,
        out_pkg,
        REL_TYPE_FONT_TABLE,
        "word/fontTable.xml",
        CONTENT_TYPE_FONT_TABLE,
    )?;
    Ok(())
}

fn copy_master_extra_metadata_parts(
    source: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
) -> Result<(), StoreError> {
    let _ = copy_main_related_xml_part(
        source,
        out_pkg,
        REL_TYPE_WEB_SETTINGS,
        "word/webSettings.xml",
        CONTENT_TYPE_WEB_SETTINGS,
    )?;
    copy_root_related_xml_part(
        source,
        out_pkg,
        REL_TYPE_CORE_PROPERTIES,
        "docProps/core.xml",
        CONTENT_TYPE_CORE_PROPERTIES,
    )?;
    copy_root_related_xml_part(
        source,
        out_pkg,
        REL_TYPE_EXTENDED_PROPERTIES,
        "docProps/app.xml",
        CONTENT_TYPE_EXTENDED_PROPERTIES,
    )?;
    Ok(())
}

fn is_empty_sect_elem(elem: &OoxmlElement) -> bool {
    let has_sect = (elem.kind == NodeKind::Paragraph || elem.is_wml("p"))
        && elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ppr| {
                (ppr.kind == NodeKind::ParagraphProperties || ppr.is_wml("pPr"))
                    && ppr
                        .children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .any(|c| c.is_wml("sectPr"))
            });
    has_sect
        && !elem.children.iter().any(|c| match c {
            OoxmlNode::Element(ce) => !ce.is_wml("pPr"),
            OoxmlNode::Text(t) => !t.value.trim().is_empty(),
        })
}

fn extract_para_ppr_sect_pr(elem: &OoxmlElement) -> Option<Arc<OoxmlElement>> {
    if !(elem.kind == NodeKind::Paragraph || elem.is_wml("p")) {
        return None;
    }
    let ppr = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties || c.is_wml("pPr"))?;
    ppr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("sectPr"))
        .cloned()
}

fn strip_para_ppr_sect_pr(elem: &Arc<OoxmlElement>) -> Arc<OoxmlElement> {
    if !(elem.kind == NodeKind::Paragraph || elem.is_wml("p")) {
        return Arc::clone(elem);
    }
    let mut changed = false;
    let next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|child| {
            let Some(ppr) = child.as_element() else {
                return child.clone();
            };
            if !(ppr.kind == NodeKind::ParagraphProperties || ppr.is_wml("pPr")) {
                return child.clone();
            }
            let filtered: Vec<OoxmlNode> = ppr
                .children
                .iter()
                .filter(|c| c.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                .cloned()
                .collect();
            if filtered.len() != ppr.children.len() {
                changed = true;
                OoxmlNode::Element(ppr.with_children(filtered))
            } else {
                child.clone()
            }
        })
        .collect();
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

/// Extracts `block_ids` from `master`'s `w:body` (plus optional `trailing_sect_pr`) into a
/// standalone subdocument [`OoxmlPackage`], preserving `base_subdoc` metadata or inheriting
/// `master`'s `styles.xml` and theme, copying only referenced media/H-F/notes/comments/numbering/bibliography.
pub fn extract_blocks_to_subdocument_package(
    master: &OoxmlPackage,
    block_ids: &[NodeId],
    trailing_sect_pr: Option<&OoxmlElement>,
    base_subdoc: Option<&OoxmlPackage>,
) -> Result<OoxmlPackage, StoreError> {
    let master_body = find_body(master.main_part()).map_err(map_rej_to_store_err)?;
    let mut by_id: BTreeMap<NodeId, &Arc<OoxmlElement>> = BTreeMap::new();
    for child in &master_body.children {
        if let Some(ce) = child.as_element() {
            by_id.insert(ce.id, ce);
        }
    }

    let mut slice = Vec::with_capacity(block_ids.len());
    for &bid in block_ids {
        let elem = by_id.get(&bid).ok_or_else(|| {
            StoreError::InvalidArgs(format!(
                "block `{}` not found in master document body",
                bid.0
            ))
        })?;
        slice.push(Arc::clone(elem));
    }
    extract_block_slice_to_subdocument_package(master, &slice, trailing_sect_pr, base_subdoc)
}

fn extract_block_slice_to_subdocument_package(
    master: &OoxmlPackage,
    blocks: &[Arc<OoxmlElement>],
    trailing_sect_pr: Option<&OoxmlElement>,
    base_subdoc: Option<&OoxmlPackage>,
) -> Result<OoxmlPackage, StoreError> {
    let mut raw_blocks = Vec::with_capacity(blocks.len());
    for elem in blocks {
        if elem.is_wml("sectPr") || is_subdoc_elem(elem) {
            continue;
        }
        let stripped = strip_nested_subdocs_from_elem(elem, 0);
        if (stripped.kind == NodeKind::Paragraph || stripped.is_wml("p"))
            && !Arc::ptr_eq(&stripped, elem)
            && !para_has_non_ppr_content(&stripped)
        {
            continue;
        }
        raw_blocks.push(stripped);
    }

    let lead_trim = raw_blocks
        .iter()
        .position(|e| !is_empty_sect_elem(e))
        .unwrap_or(raw_blocks.len());
    if lead_trim > 0 {
        raw_blocks.drain(0..lead_trim);
    }
    while raw_blocks.last().is_some_and(|e| is_empty_sect_elem(e)) {
        raw_blocks.pop();
    }

    let src_builder = WmlBuilder::for_part(master.main_part());
    let mut tmp_alloc = NodeIdAllocator::new();
    balance_split_review_ranges(&mut raw_blocks, &src_builder, &mut tmp_alloc);

    let mut copied_parts = BTreeMap::new();
    let (mut out_pkg, base_had_bib) = if let Some(base) = base_subdoc {
        let mut cloned = base.clone();
        let had_bib = clean_cloned_base_subdoc(&mut cloned)?;
        import_styles_from_template(&mut cloned, master, None, false, false)
            .map_err(map_rej_to_store_err)?;
        (cloned, had_bib)
    } else {
        let mut blank = OoxmlPackage::new_blank();
        if let Some(master_styles) = styles_part(master) {
            let styles_id = styles_part(&blank)
                .map(|s| s.part_id.clone())
                .unwrap_or_else(|| PartId::new("word/styles.xml").expect("styles path"));
            let mut cloned_styles = master_styles.clone();
            cloned_styles.part_id = styles_id;
            ensure_part(&mut blank, cloned_styles)?;
        }
        copy_theme_from_master(master, &mut blank, &mut copied_parts)?;
        copy_review_settings_and_people(master, &mut blank)?;
        (blank, false)
    };

    let mut refs = ExtractedRefs::default();
    for blk in &raw_blocks {
        collect_extracted_refs_from_elem(blk, &mut refs, 0);
    }
    if let Some(sect) = trailing_sect_pr {
        collect_extracted_refs_from_elem(sect, &mut refs, 0);
    }

    let mut bookmarks = BookmarkAllocator::from_package(&out_pkg);
    let hf_rids = std::mem::take(&mut refs.hf_rids);
    let mut body_rid_map = extract_hf_parts_from_master(
        master,
        &mut out_pkg,
        &hf_rids,
        &mut refs,
        &mut bookmarks,
        &mut copied_parts,
    )?;

    let fn_ids = std::mem::take(&mut refs.fn_ids);
    extract_notes_from_master(
        master,
        &mut out_pkg,
        NoteKind::Footnote,
        &fn_ids,
        &mut refs,
        &mut bookmarks,
        &mut copied_parts,
    )?;
    let en_ids = std::mem::take(&mut refs.en_ids);
    extract_notes_from_master(
        master,
        &mut out_pkg,
        NoteKind::Endnote,
        &en_ids,
        &mut refs,
        &mut bookmarks,
        &mut copied_parts,
    )?;
    let comment_ids = std::mem::take(&mut refs.comment_ids);
    extract_comments_from_master(
        master,
        &mut out_pkg,
        &comment_ids,
        &mut refs,
        &mut bookmarks,
        &mut copied_parts,
    )?;

    let master_main = master.main_part_id();
    let out_main = out_pkg.main_part_id().clone();
    let empty_ctx = ChapterRemapCtx::default();
    let direct_rid_map = copy_selected_owner_relationships(
        &mut out_pkg,
        master,
        master_main,
        &out_main,
        &refs.body_rids,
        &empty_ctx,
        &mut bookmarks,
        &mut copied_parts,
    )?;
    body_rid_map.extend(direct_rid_map);

    collect_style_num_ids(master, &refs.style_ids, &mut refs.num_ids);
    extract_numbering_from_master(
        master,
        &mut out_pkg,
        &refs.num_ids,
        &mut bookmarks,
        &mut copied_parts,
    )?;

    let master_bib = read_bibliography_from_package(master);
    if !refs.bib_tags.is_empty() || base_had_bib {
        let mut filtered = BibliographyStore {
            selected_style: master_bib.selected_style,
            ..BibliographyStore::default()
        };
        for tag in &refs.bib_tags {
            if let Some(src) = master_bib.sources.get(tag) {
                filtered.sources.insert(tag.clone(), src.clone());
            }
        }
        if !filtered.sources.is_empty() || base_had_bib {
            write_bibliography_to_package_with_parts(&mut out_pkg, &filtered)?;
        }
    }

    let extra_bindings = merge_subdoc_root_bindings(&mut out_pkg, master)?;
    let mut main_part = out_pkg.main_part().clone();
    ensure_part_rels_binding(&mut main_part);
    let out_body = find_body(&main_part).map_err(map_rej_to_store_err)?.clone();
    let fallback_sect = body_sect_pr(&out_body).cloned();
    let builder = WmlBuilder::for_part(&main_part);
    let mut alloc = NodeIdAllocator::from_part(&main_part);
    let ctx = ChapterRemapCtx {
        rid_map: body_rid_map,
        ..ChapterRemapCtx::default()
    };

    let mut next_children = Vec::with_capacity(raw_blocks.len() + 1);
    for blk in &raw_blocks {
        let remapped = remap_cloned_element(blk, &ctx, &builder, &mut alloc, 0);
        let with_bindings = attach_missing_bindings(remapped, &extra_bindings);
        next_children.push(OoxmlNode::Element(with_bindings));
    }

    if let Some(sect) = trailing_sect_pr {
        let (sect_children, bindings) = clone_sect_children(Some(sect), false, &builder, &mut alloc);
        let sect_elem = builder.generic_wml(alloc.alloc(), "sectPr", Vec::new(), sect_children);
        let sect_elem = attach_missing_bindings(sect_elem, &bindings);
        let remapped_sect = remap_cloned_element(&sect_elem, &ctx, &builder, &mut alloc, 0);
        let remapped_sect = attach_missing_bindings(remapped_sect, &extra_bindings);
        next_children.push(OoxmlNode::Element(remapped_sect));
    } else if let Some(base_sect) = fallback_sect {
        let remapped_sect = adapt_element_fresh(&base_sect, &builder, &mut alloc);
        next_children.push(OoxmlNode::Element(remapped_sect));
    }

    let updated_body = out_body.with_children(next_children);
    let index = crate::tree::PartIndex::build(&main_part);
    let updated_main = replace_element_in_part(&main_part, &index, out_body.id, updated_body)
        .map_err(map_rej_to_store_err)?;
    ensure_part(&mut out_pkg, updated_main)?;
    validate_package_invariants(&out_pkg)?;
    Ok(out_pkg)
}

/// Converts a monolithic `source` package into a master document plus standalone subdocument packages
/// defined by `splits`, without mutating `source`.
///
/// When `keep_preamble_in_master` is `true` and `splits[0].start_block_idx > 0`, leading blocks
/// `0..splits[0].start_block_idx` are retained in `master_package` before the `<w:subDoc>` links;
/// when `keep_preamble_in_master` is `false`, no preamble blocks are retained in `master_package`
/// (`preamble_block_count == 0`).
pub fn build_master_document_from_splits(
    source: &OoxmlPackage,
    splits: &[MasterSplitSpec],
    keep_preamble_in_master: bool,
) -> Result<ConvertedMasterBundle, StoreError> {
    if package_has_subdocs(source) {
        return Err(StoreError::InvalidArgs(
            "cannot convert a package that already contains subdocuments".to_owned(),
        ));
    }
    if splits.is_empty() {
        return Err(StoreError::InvalidArgs(
            "at least one split specification is required".to_owned(),
        ));
    }
    if splits.len() > MAX_MASTER_SUBDOCS {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!("master document chapters exceed limit of {MAX_MASTER_SUBDOCS}"),
        )));
    }

    let src_body = find_body(source.main_part()).map_err(map_rej_to_store_err)?;
    let body_trailing_sect_pr = body_sect_pr(src_body).cloned();
    let movable_len = src_body
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.is_wml("sectPr")))
        .unwrap_or(src_body.children.len());
    let movable_blocks: Vec<Arc<OoxmlElement>> = src_body.children[..movable_len]
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect();

    let mut seen_uris = BTreeSet::new();
    for (idx, spec) in splits.iter().enumerate() {
        validate_subdoc_target_path(&spec.target_uri).map_err(map_rej_to_store_err)?;
        if !seen_uris.insert(spec.target_uri.to_ascii_lowercase()) {
            return Err(StoreError::InvalidArgs(format!(
                "duplicate subdocument target `{}`",
                spec.target_uri
            )));
        }
        if spec.start_block_idx >= spec.end_block_idx
            || spec.end_block_idx > movable_blocks.len()
        {
            return Err(StoreError::InvalidArgs(format!(
                "invalid split range {}..{} for {} body blocks",
                spec.start_block_idx,
                spec.end_block_idx,
                movable_blocks.len()
            )));
        }
        if idx > 0 && splits[idx - 1].end_block_idx > spec.start_block_idx {
            return Err(StoreError::InvalidArgs(format!(
                "overlapping or out-of-order split ranges at index {idx}"
            )));
        }
    }

    let sect_positions: Vec<(usize, Arc<OoxmlElement>)> = movable_blocks
        .iter()
        .enumerate()
        .filter_map(|(idx, elem)| extract_para_ppr_sect_pr(elem).map(|sect| (idx, sect)))
        .collect();

    let mut subdocuments = Vec::with_capacity(splits.len());
    for spec in splits {
        let last_idx = spec.end_block_idx - 1;
        let pos = sect_positions.partition_point(|&(idx, _)| idx < last_idx);
        let (effective_sect, owned_slice): (Option<&OoxmlElement>, Option<Vec<Arc<OoxmlElement>>>) =
            match sect_positions.get(pos) {
                Some((idx, sect)) if *idx == last_idx => {
                    let mut modified =
                        movable_blocks[spec.start_block_idx..spec.end_block_idx].to_vec();
                    if let Some(last) = modified.last_mut() {
                        *last = strip_para_ppr_sect_pr(last);
                    }
                    (Some(sect.as_ref()), Some(modified))
                }
                Some((_, sect)) => (Some(sect.as_ref()), None),
                None => (body_trailing_sect_pr.as_deref(), None),
            };
        let slice = owned_slice
            .as_deref()
            .unwrap_or(&movable_blocks[spec.start_block_idx..spec.end_block_idx]);
        let package =
            extract_block_slice_to_subdocument_package(source, slice, effective_sect, None)?;
        subdocuments.push(ConvertedSubDocument {
            target_uri: spec.target_uri.clone(),
            start_block_idx: spec.start_block_idx,
            end_block_idx: spec.end_block_idx,
            package,
        });
    }

    let preamble_end = if keep_preamble_in_master {
        splits[0].start_block_idx
    } else {
        0
    };
    let mut master_package = extract_block_slice_to_subdocument_package(
        source,
        &movable_blocks[..preamble_end],
        body_trailing_sect_pr.as_deref(),
        None,
    )?;
    let preamble_block_count = find_body(master_package.main_part())
        .map_err(map_rej_to_store_err)?
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| !e.is_wml("sectPr"))
        .count();

    copy_master_extra_metadata_parts(source, &mut master_package)?;
    for spec in splits {
        apply_insert_subdocument(&mut master_package, None, &spec.target_uri)
            .map_err(map_rej_to_store_err)?;
    }
    validate_package_invariants(&master_package)?;

    Ok(ConvertedMasterBundle {
        master_package,
        subdocuments,
        preamble_block_count,
    })
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{CitationStyle, PartId, ResourceLimits};

    use super::{
        MAX_MASTER_SUBDOCS, assemble_master_document, list_master_subdocs, package_has_subdocs,
    };
    use crate::bibliography::{
        BibAuthor, BibSource, BibSourceType, BibliographyStore, read_bibliography_from_package,
        write_bibliography_to_package_with_parts,
    };
    use crate::errors::StoreRejection;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTNOTES,
        CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
        REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
        REL_TYPE_SUBDOCUMENT, write_zip_deterministic,
    };
    use crate::ops::LifecycleOp;
    use crate::package::OoxmlPackage;
    use crate::package_edit::validate_package_invariants;
    use crate::revision_view::DocumentProtectionEdit;
    use crate::store::{TransactionOptions, TreePackageStore};

    fn build_chapter_package(
        chapter_text: &str,
        image_bytes: &[u8],
        hyperlink_url: &str,
        bookmark_name: &str,
        note_text: &str,
        custom_style_id: Option<&str>,
        bib_source: Option<BibSource>,
    ) -> OoxmlPackage {
        let ct_overrides = format!(
            r#"<Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/>"#
        );
        let ct = format!(r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">{ct_overrides}</Types>"#);
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/>
                <Relationship Id="rId2" Type="{REL_TYPE_HYPERLINK}" Target="{hyperlink_url}" TargetMode="External"/>
                <Relationship Id="rId3" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId4" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId5" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>
                <Relationship Id="rId6" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>
                <Relationship Id="rId7" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>
            </Relationships>"#
        );
        let p_style_xml = custom_style_id
            .map(|sid| format!(r#"<w:pStyle w:val="{sid}"/>"#))
            .unwrap_or_default();
        let extra_style_def = custom_style_id
            .map(|sid| {
                format!(
                    r#"<w:style w:type="paragraph" w:styleId="{sid}"><w:name w:val="{sid}"/><w:basedOn w:val="Normal"/></w:style>"#
                )
            })
            .unwrap_or_default();
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>{extra_style_def}</w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let numbering = format!(
            r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/></w:lvl></w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
            </w:numbering>"#
        );
        let footnotes = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>FN:{note_text}</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let endnotes = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote><w:endnote w:id="1"><w:p><w:r><w:t>EN:{note_text}</w:t></w:r></w:p></w:endnote></w:endnotes>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
              <w:body>
                <w:p>
                  <w:pPr>{p_style_xml}<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                  <w:bookmarkStart w:id="0" w:name="{bookmark_name}"/>
                  <w:r><w:t>{chapter_text}</w:t></w:r>
                  <w:bookmarkEnd w:id="0"/>
                  <w:hyperlink r:id="rId2"><w:r><w:t>Link</w:t></w:r></w:hyperlink>
                  <w:r><w:footnoteReference w:id="1"/></w:r>
                  <w:r><w:endnoteReference w:id="1"/></w:r>
                  <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/numbering.xml".to_owned(), numbering.as_bytes()),
            ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
            ("word/endnotes.xml".to_owned(), endnotes.as_bytes()),
            ("word/media/image1.png".to_owned(), image_bytes),
        ])
        .expect("zip");
        let mut pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open chapter")
            .0;
        if let Some(src) = bib_source {
            let mut store = BibliographyStore {
                selected_style: CitationStyle::Apa,
                ..BibliographyStore::default()
            };
            store.sources.insert(src.tag.clone(), src);
            write_bibliography_to_package_with_parts(&mut pkg, &store).expect("write bib");
        }
        pkg
    }

    #[test]
    fn master_doc_subdoc_crud_and_book_assembly_remaps_ids_and_validates() {
        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        assert!(list_master_subdocs(store.package()).is_empty());
        assert_invalid_targets_rejected(&mut store);

        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "chapters/ch1.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert ch1");
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "chapters/ch2.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert ch2");

        let entries = list_master_subdocs(store.package());
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].target_path, "chapters/ch1.docx");
        assert_eq!(entries[1].target_path, "chapters/ch2.docx");
        assert!(package_has_subdocs(store.package()));

        let r0 = entries[0].rel_id.clone();
        let r1 = entries[1].rel_id.clone();
        assert_reorder_undo_redo(&mut store, &r0, &r1);

        let ch1 = build_chapter_package(
            "Chapter One",
            b"PNG_ONE",
            "https://example.com/ch1",
            "Intro",
            "NoteOne",
            Some("ChapterOneStyle"),
            Some(BibSource {
                tag: "Smith2024".to_owned(),
                source_type: BibSourceType::Book,
                title: "First Book".to_owned(),
                authors: vec![BibAuthor {
                    first: "Alice".to_owned(),
                    middle: String::new(),
                    last: "Smith".to_owned(),
                    corporate: None,
                }],
                year: "2024".to_owned(),
                ..BibSource::default()
            }),
        );
        let ch2 = build_chapter_package(
            "Chapter Two",
            b"PNG_TWO",
            "https://example.com/ch2",
            "Intro",
            "NoteTwo",
            Some("ChapterTwoStyle"),
            Some(BibSource {
                tag: "Smith2024".to_owned(),
                source_type: BibSourceType::Book,
                title: "Different Second Book".to_owned(),
                authors: vec![BibAuthor {
                    first: "Bob".to_owned(),
                    middle: String::new(),
                    last: "Smith".to_owned(),
                    corporate: None,
                }],
                year: "2025".to_owned(),
                ..BibSource::default()
            }),
        );

        let assembled = assemble_master_document(
            store.package(),
            &[("chapters/ch1.docx", &ch1), ("chapters/ch2.docx", &ch2)],
            true,
        )
        .expect("assemble book");
        assert_assembled_book_invariants(&assembled);
        assert_unlink_remove_and_readonly_guard(&store, ch1, &r0, &r1);
        let _ = MAX_MASTER_SUBDOCS;
    }

    fn assert_invalid_targets_rejected(store: &mut TreePackageStore) {
        // `validate_subdoc_target_path` allows sandbox-checked relative `..` and local `file:///`
        // URIs (callers enforce directory confinement via `PathSandbox`), while rejecting empty,
        // oversized, UNC, non-file URLs, non-local `file://` hosts, control/NUL, and DOS devices.
        for bad in [
            "",
            "\\\\server\\share\\ch1.docx",
            "//server/share/ch1.docx",
            "/\\server\\share\\ch1.docx",
            "\\/server/share/ch1.docx",
            "bad\0.docx",
            "bad%00.docx",
            "https://example.com/ch1.docx",
            "file://evil-host/share/ch1.docx",
            "file:///%5c%5cevil-host/share/ch1.docx",
            "CON.docx",
            "chapters/LPT1.docx",
        ] {
            assert!(
                store
                    .apply_lifecycle_op(
                        &LifecycleOp::InsertSubDocument {
                            insert_after_block_id: None,
                            target_path: bad.to_owned(),
                        },
                        TransactionOptions::interactive(),
                    )
                    .is_err(),
                "expected invalid target `{bad}` to be rejected"
            );
        }
    }

    fn assert_reorder_undo_redo(store: &mut TreePackageStore, r0: &str, r1: &str) {
        store
            .apply_lifecycle_op(
                &LifecycleOp::ReorderSubDocuments {
                    rel_ids: vec![r1.to_owned(), r0.to_owned()],
                },
                TransactionOptions::interactive(),
            )
            .expect("reorder");
        assert_eq!(
            list_master_subdocs(store.package())
                .iter()
                .map(|e| e.target_path.as_str())
                .collect::<Vec<_>>(),
            vec!["chapters/ch2.docx", "chapters/ch1.docx"]
        );
        assert!(store.undo().is_some());
        assert_eq!(
            list_master_subdocs(store.package())
                .iter()
                .map(|e| e.target_path.as_str())
                .collect::<Vec<_>>(),
            vec!["chapters/ch1.docx", "chapters/ch2.docx"]
        );
        assert!(store.redo().is_some());
        assert!(store.undo().is_some());
    }

    fn assert_assembled_book_invariants(assembled: &OoxmlPackage) {
        validate_package_invariants(assembled).expect("valid assembled package");
        assert!(!package_has_subdocs(assembled));
        assert!(
            assembled
                .relationships()
                .for_owner(Some(assembled.main_part_id()))
                .iter()
                .all(|r| r.rel_type != REL_TYPE_SUBDOCUMENT)
        );
        assert!(
            assembled
                .raw_parts()
                .values()
                .any(|v| v.as_slice() == b"PNG_ONE")
        );
        assert!(
            assembled
                .raw_parts()
                .values()
                .any(|v| v.as_slice() == b"PNG_TWO")
        );
        assert!(
            assembled
                .raw_parts()
                .keys()
                .any(|k| k.as_str().starts_with("word/media/subdoc_1_"))
        );
        assert!(
            assembled
                .raw_parts()
                .keys()
                .any(|k| k.as_str().starts_with("word/media/subdoc_2_"))
        );

        let bib = read_bibliography_from_package(assembled);
        assert_eq!(bib.sources.len(), 2);

        let num_part = assembled
            .part(&PartId::new("word/numbering.xml").unwrap())
            .expect("numbering.xml merged");
        let num_count = num_part
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .filter(|e| e.is_wml("num"))
            .count();
        assert_eq!(num_count, 2);

        let styles = assembled
            .part(&PartId::new("word/styles.xml").unwrap())
            .expect("styles.xml merged");
        let style_ids: Vec<&str> = styles
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .filter_map(|e| e.wml_attr("styleId"))
            .collect();
        assert!(style_ids.contains(&"ChapterOneStyle"));
        assert!(style_ids.contains(&"ChapterTwoStyle"));

        let fn_part = assembled
            .part(&PartId::new("word/footnotes.xml").unwrap())
            .expect("footnotes.xml merged");
        let fn_ids: Vec<&str> = fn_part
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .filter(|e| e.kind == crate::NodeKind::Note)
            .filter_map(|e| e.wml_attr("id"))
            .filter(|id| id.parse::<i32>().is_ok_and(|n| n > 0))
            .collect();
        assert_eq!(fn_ids, vec!["1", "2"]);

        let mut bm_names = Vec::new();
        let mut bm_ids = Vec::new();
        collect_bookmarks_for_test(&assembled.main_part().root, &mut bm_ids, &mut bm_names);
        assert_eq!(bm_ids.len(), 2);
        assert_ne!(bm_ids[0], bm_ids[1]);
        assert_eq!(bm_names.len(), 2);
        assert_ne!(bm_names[0], bm_names[1]);

        let roundtrip_bytes = assembled.to_bytes().expect("to_bytes");
        let _ = OoxmlPackage::from_bytes(&roundtrip_bytes, &ResourceLimits::DEFAULT)
            .expect("round-trip assembled book");
    }

    fn collect_bookmarks_for_test(
        elem: &crate::OoxmlElement,
        ids: &mut Vec<String>,
        names: &mut Vec<String>,
    ) {
        if elem.kind == crate::NodeKind::BookmarkStart {
            if let Some(id) = elem.wml_attr("id") {
                ids.push(id.to_owned());
            }
            if let Some(name) = elem.wml_attr("name") {
                names.push(name.to_owned());
            }
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                collect_bookmarks_for_test(ce, ids, names);
            }
        }
    }

    fn assert_unlink_remove_and_readonly_guard(
        store: &TreePackageStore,
        ch1: OoxmlPackage,
        r0: &str,
        r1: &str,
    ) {
        let mut unlink_store = store.clone();
        unlink_store
            .apply_lifecycle_op(
                &LifecycleOp::ReplaceSubDocumentWithBlocks {
                    rel_id: r0.to_owned(),
                    subdoc_package: Box::new(ch1),
                    insert_section_break: true,
                },
                TransactionOptions::interactive(),
            )
            .expect("unlink ch1");
        assert_eq!(list_master_subdocs(unlink_store.package()).len(), 1);
        assert!(unlink_store.undo().is_some());
        assert_eq!(list_master_subdocs(unlink_store.package()).len(), 2);
        assert!(unlink_store.redo().is_some());
        assert_eq!(list_master_subdocs(unlink_store.package()).len(), 1);

        unlink_store
            .apply_lifecycle_op(
                &LifecycleOp::RemoveSubDocument {
                    rel_id: r1.to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("remove ch2");
        assert!(list_master_subdocs(unlink_store.package()).is_empty());

        unlink_store
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::ReadOnly,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .expect("protect readonly");
        let err = unlink_store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "chapters/ch3.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap_err();
        assert_eq!(err, StoreRejection::DocumentProtected);
    }

    #[test]
    fn master_doc_rejects_over_64_subdocs_and_nested_recursion() {
        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        for i in 0..MAX_MASTER_SUBDOCS {
            store
                .apply_lifecycle_op(
                    &LifecycleOp::InsertSubDocument {
                        insert_after_block_id: None,
                        target_path: format!("ch_{i}.docx"),
                    },
                    TransactionOptions::interactive(),
                )
                .expect("insert within cap");
        }
        assert!(
            store
                .apply_lifecycle_op(
                    &LifecycleOp::InsertSubDocument {
                        insert_after_block_id: None,
                        target_path: "ch_64.docx".to_owned(),
                    },
                    TransactionOptions::interactive(),
                )
                .is_err()
        );

        let mut single_master = TreePackageStore::new(OoxmlPackage::new_blank());
        single_master
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "nested.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        let mut nested_sub = TreePackageStore::new(OoxmlPackage::new_blank());
        nested_sub
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "leaf.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert!(
            assemble_master_document(
                single_master.package(),
                &[("nested.docx", nested_sub.package())],
                true,
            )
            .is_err()
        );
    }

    fn build_note_ns_chapter(
        chapter_tag: &str,
        note_img: &[u8],
        hyperlink_url: &str,
        custom_ns_uri: &str,
        bookmark_name: &str,
    ) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rId4" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/></Relationships>"#
        );
        let note_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/note_img.png"/><Relationship Id="rId2" Type="{REL_TYPE_HYPERLINK}" Target="{hyperlink_url}" TargetMode="External"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let note_body = format!(
            r#"<w:p cust:tag="{chapter_tag}">
                <w:hyperlink r:id="rId2"><w:r><w:t>NoteLink</w:t></w:r></w:hyperlink>
                <w:fldSimple w:instr="REF {bookmark_name} \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> REF {bookmark_name} </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>1</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
            </w:p>"#
        );
        let footnotes = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:cust="{custom_ns_uri}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:id="1">{note_body}</w:footnote></w:footnotes>"#
        );
        let endnotes = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:cust="{custom_ns_uri}"><w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote><w:endnote w:id="1">{note_body}</w:endnote></w:endnotes>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:bookmarkStart w:id="0" w:name="{bookmark_name}"/><w:r><w:t>{chapter_tag}</w:t></w:r><w:bookmarkEnd w:id="0"/><w:r><w:footnoteReference w:id="1"/></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            (
                "word/_rels/footnotes.xml.rels".to_owned(),
                note_rels.as_bytes(),
            ),
            (
                "word/_rels/endnotes.xml.rels".to_owned(),
                note_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
            ("word/endnotes.xml".to_owned(), endnotes.as_bytes()),
            ("word/media/note_img.png".to_owned(), note_img),
        ])
        .expect("zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open note ns chapter")
            .0
    }

    fn collect_field_instrs(elem: &crate::OoxmlElement, out: &mut Vec<String>) {
        if elem.is_wml("fldSimple")
            && let Some(instr) = elem.wml_attr("instr")
        {
            out.push(instr.to_owned());
        }
        if elem.is_wml("p") {
            let mut active: Vec<String> = Vec::new();
            let mut in_result: Vec<bool> = Vec::new();
            collect_complex_instrs_in_para(elem, &mut active, &mut in_result, out);
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                collect_field_instrs(ce, out);
            }
        }
    }

    fn collect_complex_instrs_in_para(
        elem: &crate::OoxmlElement,
        active: &mut Vec<String>,
        in_result: &mut Vec<bool>,
        out: &mut Vec<String>,
    ) {
        for child in &elem.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if ce.is_wml("p") {
                continue;
            }
            if ce.is_wml("fldChar") {
                match ce.wml_attr("fldCharType") {
                    Some("begin") => {
                        active.push(String::new());
                        in_result.push(false);
                    }
                    Some("separate") => {
                        if let Some(flag) = in_result.last_mut() {
                            *flag = true;
                        }
                    }
                    Some("end") => {
                        in_result.pop();
                        if let Some(instr) = active.pop() {
                            out.push(instr);
                        }
                    }
                    _ => {}
                }
            } else if ce.is_wml("instrText")
                && let Some(buf) = active.last_mut()
                && in_result.last().copied() == Some(false)
            {
                for n in &ce.children {
                    if let Some(t) = n.as_text() {
                        buf.push_str(&t.value);
                    }
                }
            } else {
                collect_complex_instrs_in_para(ce, active, in_result, out);
            }
        }
    }

    #[test]
    fn master_doc_merges_note_namespaces_and_body_bookmark_remaps() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr/></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let master_fn = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}" xmlns:cust="urn:master:ns"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/footnotes.xml".to_owned(), master_fn.as_bytes()),
        ])
        .unwrap();
        let master_pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut store = TreePackageStore::new(master_pkg);
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch1.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch2.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();

        let ch1 = build_note_ns_chapter(
            "Ch1",
            b"FN_PNG_1",
            "https://example.com/fn1",
            "urn:ch1:ns",
            "Intro",
        );
        let ch2 = build_note_ns_chapter(
            "Ch2",
            b"FN_PNG_2",
            "https://example.com/fn2",
            "urn:ch2:ns",
            "Intro",
        );

        let assembled = assemble_master_document(
            store.package(),
            &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
            true,
        )
        .expect("assemble book with note drawings/hyperlinks");
        validate_package_invariants(&assembled).expect("valid invariants");

        let roundtrip = assembled.to_bytes().expect("serialize assembled");
        let (reopened, _) = OoxmlPackage::from_bytes(&roundtrip, &ResourceLimits::DEFAULT)
            .expect("reopen valid XML");
        validate_package_invariants(&reopened).expect("reopened invariants");

        for part_path in ["word/footnotes.xml", "word/endnotes.xml"] {
            let part = reopened
                .part(&PartId::new(part_path).unwrap())
                .unwrap_or_else(|| panic!("missing {part_path}"));
            let prefixes: Vec<&str> = part
                .root
                .namespace_bindings()
                .iter()
                .map(|b| b.prefix.as_str())
                .collect();
            for req in ["w", "r", "a", "wp", "pic"] {
                assert!(
                    prefixes.contains(&req),
                    "{part_path} root missing xmlns:{req}, had {prefixes:?}"
                );
            }
            let mut instrs = Vec::new();
            collect_field_instrs(&part.root, &mut instrs);
            assert!(
                instrs.iter().any(|s| s.contains("Intro_ch2")),
                "{part_path} should remap body bookmark REF to Intro_ch2, got {instrs:?}"
            );
        }
    }

    #[test]
    fn master_doc_rewrites_substring_colliding_quoted_and_multirun_fields() {
        let build_field_chapter = |title: &str, year: &str, body_xml: &str| -> OoxmlPackage {
            let ct = format!(
                r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
            );
            let root_rels = format!(
                r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
            );
            let doc_rels = format!(
                r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
            );
            let doc = format!(
                r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
            );
            let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
            let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
            let bytes = write_zip_deterministic(&[
                ("[Content_Types].xml".to_owned(), ct.as_bytes()),
                ("_rels/.rels".to_owned(), root_rels.as_bytes()),
                (
                    "word/_rels/document.xml.rels".to_owned(),
                    doc_rels.as_bytes(),
                ),
                ("word/document.xml".to_owned(), doc.as_bytes()),
                ("word/styles.xml".to_owned(), styles.as_bytes()),
                ("word/settings.xml".to_owned(), settings.as_bytes()),
            ])
            .unwrap();
            let mut pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
                .unwrap()
                .0;
            let mut bib = BibliographyStore {
                selected_style: CitationStyle::Apa,
                ..BibliographyStore::default()
            };
            bib.sources.insert(
                "CIT".to_owned(),
                BibSource {
                    tag: "CIT".to_owned(),
                    source_type: BibSourceType::Book,
                    title: title.to_owned(),
                    authors: vec![BibAuthor {
                        first: "Ada".to_owned(),
                        middle: String::new(),
                        last: "Lovelace".to_owned(),
                        corporate: None,
                    }],
                    year: year.to_owned(),
                    ..BibSource::default()
                },
            );
            write_bibliography_to_package_with_parts(&mut pkg, &bib).unwrap();
            pkg
        };

        let ch1_body = r#"<w:p>
            <w:bookmarkStart w:id="0" w:name="F"/><w:bookmarkEnd w:id="0"/>
            <w:bookmarkStart w:id="1" w:name="PAGE"/><w:bookmarkEnd w:id="1"/>
            <w:bookmarkStart w:id="2" w:name="NOTE"/><w:bookmarkEnd w:id="2"/>
            <w:bookmarkStart w:id="3" w:name="Intro"/><w:bookmarkEnd w:id="3"/>
            <w:r><w:t>Chapter 1</w:t></w:r>
        </w:p>"#;
        let ch2_body = r#"<w:p>
            <w:bookmarkStart w:id="0" w:name="F"/><w:bookmarkEnd w:id="0"/>
            <w:bookmarkStart w:id="1" w:name="PAGE"/><w:bookmarkEnd w:id="1"/>
            <w:bookmarkStart w:id="2" w:name="NOTE"/><w:bookmarkEnd w:id="2"/>
            <w:bookmarkStart w:id="3" w:name="Intro"/><w:bookmarkEnd w:id="3"/>
            <w:fldSimple w:instr="CITATION CIT \l 1033"><w:r><w:t>(CIT)</w:t></w:r></w:fldSimple>
            <w:fldSimple w:instr="REF F \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
            <w:fldSimple w:instr="PAGEREF PAGE \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
            <w:fldSimple w:instr="NOTEREF NOTE \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
            <w:fldSimple w:instr='REF "Intro" \h'><w:r><w:t>1</w:t></w:r></w:fldSimple>
            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
            <w:r><w:instrText xml:space="preserve"> REF </w:instrText></w:r>
            <w:r><w:instrText>"In</w:instrText></w:r>
            <w:r><w:instrText>tro" \h </w:instrText></w:r>
            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
            <w:r><w:t>1</w:t></w:r>
            <w:r><w:fldChar w:fldCharType="end"/></w:r>
            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
            <w:r><w:instrText xml:space="preserve"> CITATION </w:instrText></w:r>
            <w:r><w:instrText>CIT </w:instrText></w:r>
            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
            <w:r><w:t>(CIT)</w:t></w:r>
            <w:r><w:fldChar w:fldCharType="end"/></w:r>
        </w:p>"#;
        let ch1 = build_field_chapter("Title One", "2020", ch1_body);
        let ch2 = build_field_chapter("Title Two", "2021", ch2_body);

        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch1.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch2.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();

        let assembled = assemble_master_document(
            store.package(),
            &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
            true,
        )
        .expect("assemble book");
        validate_package_invariants(&assembled).expect("valid invariants");

        let mut instrs = Vec::new();
        collect_field_instrs(&assembled.main_part().root, &mut instrs);
        assert!(
            instrs.iter().any(|s| s == r"CITATION CIT_ch2 \l 1033"),
            "got {instrs:?}"
        );
        assert!(
            instrs.iter().any(|s| s == r"REF F_ch2 \h"),
            "got {instrs:?}"
        );
        assert!(
            instrs.iter().any(|s| s == r"PAGEREF PAGE_ch2 \h"),
            "got {instrs:?}"
        );
        assert!(
            instrs.iter().any(|s| s == r"NOTEREF NOTE_ch2 \h"),
            "got {instrs:?}"
        );
        assert!(
            instrs.iter().any(|s| s == r#"REF "Intro_ch2" \h"#),
            "got {instrs:?}"
        );
        assert!(
            instrs.iter().any(|s| s == r#" REF "Intro_ch2" \h "#),
            "got {instrs:?}"
        );
        assert!(
            instrs.iter().any(|s| s == " CITATION CIT_ch2 "),
            "got {instrs:?}"
        );
    }

    fn collect_hf_rids_in_doc(
        elem: &crate::OoxmlElement,
        out: &mut std::collections::BTreeSet<String>,
    ) {
        if (elem.is_wml("headerReference") || elem.is_wml("footerReference"))
            && let Some(rid) = elem.attr(&crate::XmlNamespace::Rels, "id")
        {
            out.insert(rid.to_owned());
        }
        for c in &elem.children {
            if let Some(ce) = c.as_element() {
                collect_hf_rids_in_doc(ce, out);
            }
        }
    }

    fn assert_zero_orphan_hf_parts(pkg: &OoxmlPackage) {
        use crate::opc::{REL_TYPE_FOOTER, REL_TYPE_HEADER};
        let mut ref_rids = std::collections::BTreeSet::new();
        collect_hf_rids_in_doc(&pkg.main_part().root, &mut ref_rids);
        let rels = pkg.relationships().for_owner(Some(pkg.main_part_id()));
        let mut targeted_hf_parts = std::collections::BTreeSet::new();
        for rel in rels {
            if rel.rel_type == REL_TYPE_HEADER || rel.rel_type == REL_TYPE_FOOTER {
                assert!(
                    ref_rids.contains(&rel.id),
                    "orphaned H/F relationship `{}` -> `{}` not referenced in document.xml",
                    rel.id,
                    rel.raw_target
                );
                if let Some(target) = &rel.resolved_target {
                    targeted_hf_parts.insert(target.as_str().to_ascii_lowercase());
                }
            }
        }
        for part_id in pkg.parts().keys() {
            let lower = part_id.as_str().to_ascii_lowercase();
            if lower.starts_with("word/header") || lower.starts_with("word/footer") {
                assert!(
                    targeted_hf_parts.contains(&lower),
                    "orphaned H/F part `{}` not referenced by document.xml",
                    part_id.as_str()
                );
            }
        }
    }

    fn build_hf_chapter(
        body_text: &str,
        header_text: &str,
        footer_text: Option<&str>,
        w_twips: &str,
        h_twips: &str,
    ) -> OoxmlPackage {
        use crate::opc::{
            CONTENT_TYPE_FOOTER, CONTENT_TYPE_HEADER, REL_TYPE_FOOTER, REL_TYPE_HEADER,
        };
        let footer_override = footer_text
            .map(|_| format!(r#"<Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/>"#))
            .unwrap_or_default();
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>{footer_override}</Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let footer_rel = footer_text
            .map(|_| {
                format!(
                    r#"<Relationship Id="rId4" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>"#
                )
            })
            .unwrap_or_default();
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>{footer_rel}</Relationships>"#
        );
        let footer_ref = footer_text
            .map(|_| r#"<w:footerReference w:type="default" r:id="rId4"/>"#)
            .unwrap_or_default();
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t>{body_text}</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rId3"/>{footer_ref}<w:pgSz w:w="{w_twips}" w:h="{h_twips}"/></w:sectPr></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>{header_text}</w:t></w:r></w:p></w:hdr>"#
        );
        let mut entries: Vec<(String, &[u8])> = vec![
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/header1.xml".to_owned(), hdr.as_bytes()),
        ];
        let ftr_xml;
        if let Some(ft) = footer_text {
            ftr_xml = format!(
                r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>{ft}</w:t></w:r></w:p></w:ftr>"#
            );
            entries.push(("word/footer1.xml".to_owned(), ftr_xml.as_bytes()));
        }
        let bytes = write_zip_deterministic(&entries).unwrap();
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    }

    #[test]
    fn master_doc_preserves_chapter_sectpr_no_hf_orphans_and_breaks() {
        let master_pkg = build_hf_chapter("Master Cover", "Master Header", None, "12240", "15840");
        let ch1 = build_hf_chapter(
            "Chapter One",
            "Ch1 Header",
            Some("Ch1 Footer"),
            "15840",
            "12240",
        );
        let ch2 = build_hf_chapter("Chapter Two", "Ch2 Header", None, "11906", "16838");

        let mut store = TreePackageStore::new(master_pkg);
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch1.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch2.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();

        // 1) With section breaks enabled: cover section break + chapter 1 & 2 sectPrs & H/F preserved.
        let assembled = assemble_master_document(
            store.package(),
            &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
            true,
        )
        .expect("assemble with section breaks");
        validate_package_invariants(&assembled).expect("valid assembled");
        assert_zero_orphan_hf_parts(&assembled);

        let body = crate::ops::section::find_body(assembled.main_part()).unwrap();
        let mid_sects: Vec<&crate::OoxmlElement> = body
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .filter(|e| e.is_wml("p"))
            .filter_map(|p| {
                p.children
                    .iter()
                    .filter_map(|c| c.as_element())
                    .find(|c| c.is_wml("pPr"))
                    .and_then(|ppr| {
                        ppr.children
                            .iter()
                            .filter_map(|c| c.as_element())
                            .find(|c| c.is_wml("sectPr"))
                            .map(std::sync::Arc::as_ref)
                    })
            })
            .collect();
        // Cover break + Ch1 break = 2 mid-body sectPrs, plus Ch2 trailing body sectPr.
        assert_eq!(mid_sects.len(), 2, "expected cover break + ch1 break");
        let ch1_pg_sz = mid_sects[1]
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .find(|e| e.is_wml("pgSz"))
            .expect("ch1 pgSz");
        assert_eq!(ch1_pg_sz.wml_attr("w"), Some("15840"));

        let trailing = crate::ops::section::body_sect_pr(body).expect("trailing sectPr");
        let ch2_pg_sz = trailing
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .find(|e| e.is_wml("pgSz"))
            .expect("ch2 pgSz");
        assert_eq!(ch2_pg_sz.wml_attr("w"), Some("11906"));

        let bytes = assembled.to_bytes().unwrap();
        let _ = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

        // 2) With section breaks disabled: no orphaned ch1/ch2 H/F parts left behind.
        let flat = assemble_master_document(
            store.package(),
            &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
            false,
        )
        .expect("assemble without section breaks");
        validate_package_invariants(&flat).expect("valid flat");
        assert_zero_orphan_hf_parts(&flat);

        // 3) Middle-chapter unlinking between preceding Cover and following ch2 keeps leading + trailing breaks.
        let entries = list_master_subdocs(store.package());
        let r1 = entries[0].rel_id.clone();
        store
            .apply_lifecycle_op(
                &LifecycleOp::ReplaceSubDocumentWithBlocks {
                    rel_id: r1,
                    subdoc_package: Box::new(ch1),
                    insert_section_break: true,
                },
                TransactionOptions::interactive(),
            )
            .expect("unlink middle chapter");
        assert_zero_orphan_hf_parts(store.package());
        let unlinked_body = crate::ops::section::find_body(store.package().main_part()).unwrap();
        let unlink_mid_sects: Vec<&crate::OoxmlElement> = unlinked_body
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .filter(|e| e.is_wml("p"))
            .filter_map(|p| {
                p.children
                    .iter()
                    .filter_map(|c| c.as_element())
                    .find(|c| c.is_wml("pPr"))
                    .and_then(|ppr| {
                        ppr.children
                            .iter()
                            .filter_map(|c| c.as_element())
                            .find(|c| c.is_wml("sectPr"))
                            .map(std::sync::Arc::as_ref)
                    })
            })
            .collect();
        assert_eq!(
            unlink_mid_sects.len(),
            2,
            "middle chapter unlink must emit leading + trailing breaks"
        );
        let unlinked_ch1_pg_sz = unlink_mid_sects[1]
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .find(|e| e.is_wml("pgSz"))
            .expect("unlinked ch1 pgSz");
        assert_eq!(unlinked_ch1_pg_sz.wml_attr("w"), Some("15840"));
    }

    fn build_master_with_raw_body(body_inner_xml: &str, rels_xml: &str) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>{rels_xml}</Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_inner_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    }

    fn collect_all_para_texts(elem: &crate::OoxmlElement, out: &mut Vec<String>) {
        if elem.is_wml("p") {
            let mut text = String::new();
            fn gather_t(e: &crate::OoxmlElement, buf: &mut String) {
                if e.is_wml("t") {
                    for n in &e.children {
                        if let Some(t) = n.as_text() {
                            buf.push_str(&t.value);
                        }
                    }
                }
                for c in &e.children {
                    if let Some(ce) = c.as_element() {
                        gather_t(ce, buf);
                    }
                }
            }
            gather_t(elem, &mut text);
            out.push(text);
            return;
        }
        for c in &elem.children {
            if let Some(ce) = c.as_element() {
                collect_all_para_texts(ce, out);
            }
        }
    }

    #[test]
    fn master_doc_ecma376_paragraph_wrapping_and_legacy_mixed_compat() {
        // 1) InsertSubDocument wraps <w:subDoc/> inside <w:p> child of w:body.
        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch1.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        let body = crate::ops::section::find_body(store.package().main_part()).unwrap();
        let wrapper_p = body
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .find(|e| e.is_wml("p") && e.children.iter().any(|c| c.as_element().is_some_and(|s| s.is_wml("subDoc"))))
            .expect("inserted subDoc must be wrapped in w:p");
        assert_eq!(wrapper_p.kind, crate::NodeKind::Paragraph);
        let serialized = String::from_utf8(
            crate::serialize::serialize_ooxml_part(store.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(serialized.contains("<w:p><w:subDoc "));

        // 2) Mixed legacy bare <w:subDoc/> + <w:p><w:subDoc/></w:p> + <w:p> with sibling runs.
        let mixed_rels = format!(
            r#"<Relationship Id="rId10" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch1.docx" TargetMode="External"/>
               <Relationship Id="rId11" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch2.docx" TargetMode="External"/>
               <Relationship Id="rId12" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch3.docx" TargetMode="External"/>"#
        );
        let mixed_body = r#"
            <w:subDoc r:id="rId10"/>
            <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:subDoc r:id="rId11"/></w:p>
            <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Before</w:t></w:r><w:subDoc r:id="rId12"/><w:r><w:t>After</w:t></w:r></w:p>
        "#;
        let mixed_pkg = build_master_with_raw_body(mixed_body, &mixed_rels);
        assert_eq!(
            list_master_subdocs(&mixed_pkg)
                .iter()
                .map(|e| e.rel_id.as_str())
                .collect::<Vec<_>>(),
            vec!["rId10", "rId11", "rId12"]
        );

        // Reorder across mixed bare + wrapped hosts.
        let mut mixed_store = TreePackageStore::new(mixed_pkg);
        mixed_store
            .apply_lifecycle_op(
                &LifecycleOp::ReorderSubDocuments {
                    rel_ids: vec!["rId12".to_owned(), "rId10".to_owned(), "rId11".to_owned()],
                },
                TransactionOptions::interactive(),
            )
            .expect("reorder mixed hosts");
        assert_eq!(
            list_master_subdocs(mixed_store.package())
                .iter()
                .map(|e| e.rel_id.as_str())
                .collect::<Vec<_>>(),
            vec!["rId12", "rId10", "rId11"]
        );

        // Remove rId11 (only non-pPr child of w:p): removes enclosing w:p.
        let before_p_count = crate::ops::section::find_body(mixed_store.package().main_part())
            .unwrap()
            .children
            .iter()
            .filter(|n| n.as_element().is_some_and(|e| e.is_wml("p")))
            .count();
        mixed_store
            .apply_lifecycle_op(
                &LifecycleOp::RemoveSubDocument {
                    rel_id: "rId11".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("remove wrapped pure subdoc");
        let after_p_count = crate::ops::section::find_body(mixed_store.package().main_part())
            .unwrap()
            .children
            .iter()
            .filter(|n| n.as_element().is_some_and(|e| e.is_wml("p")))
            .count();
        assert_eq!(after_p_count, before_p_count - 1);

        // Remove rId12 (sibling runs present): preserves w:p and sibling runs!
        mixed_store
            .apply_lifecycle_op(
                &LifecycleOp::RemoveSubDocument {
                    rel_id: "rId12".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("remove inline subdoc with sibling runs");
        let mut texts = Vec::new();
        collect_all_para_texts(&mixed_store.package().main_part().root, &mut texts);
        assert!(texts.iter().any(|t| t == "BeforeAfter"));
        assert_eq!(list_master_subdocs(mixed_store.package()).len(), 1);

        // 3) Split & hoist on assemble_master_document and ReplaceSubDocumentWithBlocks.
        let ch1 = build_chapter_package("LegacyBody", b"P1", "https://a.test", "B1", "N1", None, None);
        let ch2 = build_chapter_package("PureWrapped", b"P2", "https://b.test", "B2", "N2", None, None);
        let ch3 = build_chapter_package("InlineSplit", b"P3", "https://c.test", "B3", "N3", None, None);

        let fresh_mixed = build_master_with_raw_body(mixed_body, &mixed_rels);
        let assembled = assemble_master_document(
            &fresh_mixed,
            &[("ch1.docx", &ch1), ("ch2.docx", &ch2), ("ch3.docx", &ch3)],
            false,
        )
        .expect("assemble mixed");
        validate_package_invariants(&assembled).expect("valid assembled");

        // Verify NO <w:p> is nested inside another <w:p>, and Before/InlineSplit/After are hoisted in order.
        let assembled_body = crate::ops::section::find_body(assembled.main_part()).unwrap();
        for child in &assembled_body.children {
            if let Some(p) = child.as_element()
                && p.is_wml("p")
            {
                assert!(
                    !p.children.iter().any(|c| c.as_element().is_some_and(|e| e.is_wml("p"))),
                    "w:p must never be nested inside w:p"
                );
            }
        }
        let mut body_texts = Vec::new();
        collect_all_para_texts(assembled_body, &mut body_texts);
        assert_eq!(
            body_texts,
            vec![
                "LegacyBodyLink",
                "PureWrappedLink",
                "Before",
                "InlineSplitLink",
                "After"
            ]
        );

        // Also verify ReplaceSubDocumentWithBlocks splits & hoists [Before, InlineSplitLink, After] with section breaks.
        let mut split_store = TreePackageStore::new(fresh_mixed);
        split_store
            .apply_lifecycle_op(
                &LifecycleOp::ReplaceSubDocumentWithBlocks {
                    rel_id: "rId12".to_owned(),
                    subdoc_package: Box::new(ch3),
                    insert_section_break: true,
                },
                TransactionOptions::interactive(),
            )
            .expect("unlink split subdoc");
        let mut unlink_texts = Vec::new();
        collect_all_para_texts(&split_store.package().main_part().root, &mut unlink_texts);
        assert!(unlink_texts.contains(&"Before".to_owned()));
        assert!(unlink_texts.contains(&"InlineSplitLink".to_owned()));
        assert!(unlink_texts.contains(&"After".to_owned()));
    }

    #[test]
    fn master_doc_subdoc_uri_and_path_helpers_cover_valid_and_hostile_inputs() {
        use std::path::PathBuf;
        use super::{
            MAX_SUBDOC_TARGET_LEN, decode_subdoc_target_to_path, encode_subdoc_target_uri,
            validate_subdoc_target_path,
        };

        assert_eq!(
            decode_subdoc_target_to_path("Chapter%201.docx").unwrap(),
            PathBuf::from("Chapter 1.docx")
        );
        assert_eq!(
            decode_subdoc_target_to_path("chapters/caf%C3%A9%201.docx").unwrap(),
            PathBuf::from("chapters/café 1.docx")
        );
        assert_eq!(
            decode_subdoc_target_to_path("../shared/ch%201.docx").unwrap(),
            PathBuf::from("../shared/ch 1.docx")
        );
        assert_eq!(
            decode_subdoc_target_to_path("file:///C:/Book/ch%201.docx").unwrap(),
            PathBuf::from("C:/Book/ch 1.docx")
        );
        assert_eq!(
            decode_subdoc_target_to_path("file://localhost/C:/Book/ch%201.docx").unwrap(),
            PathBuf::from("C:/Book/ch 1.docx")
        );
        assert_eq!(
            decode_subdoc_target_to_path("file:///dir/ch%201.docx").unwrap(),
            PathBuf::from("/dir/ch 1.docx")
        );

        assert!(validate_subdoc_target_path("Chapter%201.docx").is_ok());
        assert!(validate_subdoc_target_path("../shared/ch1.docx").is_ok());
        assert!(validate_subdoc_target_path("file:///C:/Book/ch1.docx").is_ok());

        assert_eq!(
            encode_subdoc_target_uri(r"chapters\Chapter 1 (Draft #2).docx"),
            "chapters/Chapter%201%20%28Draft%20%232%29.docx"
        );
        assert_eq!(
            encode_subdoc_target_uri("file:///C:/Book/ch 1_~v2.docx"),
            "file:///C:/Book/ch%201_~v2.docx"
        );
        let roundtrip = encode_subdoc_target_uri(r"sub dir\café #1.docx");
        assert_eq!(
            decode_subdoc_target_to_path(&roundtrip).unwrap(),
            PathBuf::from("sub dir/café #1.docx")
        );

        let oversized = format!("{}.docx", "a".repeat(MAX_SUBDOC_TARGET_LEN));
        for hostile in [
            "",
            oversized.as_str(),
            "bad\0.docx",
            "bad%00.docx",
            "bad\n.docx",
            "bad%0A.docx",
            "bad\u{0007}.docx",
            "\\\\server\\share\\ch1.docx",
            "//server/share/ch1.docx",
            "/\\server\\share\\ch1.docx",
            "\\/server/share/ch1.docx",
            "http://example.com/ch1.docx",
            "https://example.com/ch1.docx",
            "ftp://example.com/ch1.docx",
            "mailto:user@example.com",
            "file://evil-host/share/ch1.docx",
            "file:/relative/ch1.docx",
            "file:///",
            "file:///C:/Book/%ZZ.docx",
            "file:///C:/Book/%FF.docx",
            "file:///%5c%5cevil-host/share/ch1.docx",
            "C:relative.docx",
            "ch1.docx:stream",
            "CON.docx",
            "PRN",
            "AUX.docx",
            "NUL.docx",
            "chapters/COM1.docx",
            "chapters/lpt9.docx",
        ] {
            assert!(
                decode_subdoc_target_to_path(hostile).is_err(),
                "expected hostile target `{hostile}` to fail decode"
            );
            assert!(
                validate_subdoc_target_path(hostile).is_err(),
                "expected hostile target `{hostile}` to fail validate"
            );
        }
    }

    #[test]
    fn master_doc_merges_comments_threading_smartart_charts_and_hf_remaps() {
        use crate::namespaces::{DGM_NS, DSP_NS};
        use crate::opc::{
            CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE,
            CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_DIAGRAM_COLORS, CONTENT_TYPE_DIAGRAM_DATA,
            CONTENT_TYPE_DIAGRAM_LAYOUT, CONTENT_TYPE_DIAGRAM_QUICK_STYLE, CONTENT_TYPE_HEADER,
            REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE,
            REL_TYPE_COMMENTS_IDS, REL_TYPE_DIAGRAM_COLORS, REL_TYPE_DIAGRAM_DATA,
            REL_TYPE_DIAGRAM_LAYOUT, REL_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_HEADER,
            REL_TYPE_PACKAGE,
        };
        use crate::opc::relationships::{REL_TYPE_CHART, REL_TYPE_DIAGRAM_DRAWING};

        let build_rich_chapter = |tag: &str, chart_data: &[u8], img_data: &[u8], comment_img: &[u8]| -> OoxmlPackage {
            let ct = format!(
                r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                    <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                    <Default Extension="xml" ContentType="application/xml"/>
                    <Default Extension="png" ContentType="image/png"/>
                    <Default Extension="xlsx" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"/>
                    <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                    <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                    <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                    <Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>
                    <Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>
                    <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                    <Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/>
                    <Override PartName="/word/commentsIds.xml" ContentType="{CONTENT_TYPE_COMMENTS_IDS}"/>
                    <Override PartName="/word/commentsExtensible.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENSIBLE}"/>
                    <Override PartName="/word/diagrams/data1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_DATA}"/>
                    <Override PartName="/word/diagrams/layout1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_LAYOUT}"/>
                    <Override PartName="/word/diagrams/colors1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_COLORS}"/>
                    <Override PartName="/word/diagrams/quickStyle1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_QUICK_STYLE}"/>
                    <Override PartName="/word/diagrams/drawing1.xml" ContentType="application/vnd.ms-office.drawingml.diagramDrawing+xml"/>
                    <Override PartName="/word/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/>
                </Types>"#
            );
            let root_rels = format!(
                r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
            );
            let doc_rels = format!(
                r#"<Relationships xmlns="{OPC_RELS_NS}">
                    <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                    <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                    <Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>
                    <Relationship Id="rId4" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>
                    <Relationship Id="rId5" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                    <Relationship Id="rId6" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/>
                    <Relationship Id="rId7" Type="{REL_TYPE_COMMENTS_IDS}" Target="commentsIds.xml"/>
                    <Relationship Id="rId8" Type="{REL_TYPE_COMMENTS_EXTENSIBLE}" Target="commentsExtensible.xml"/>
                    <Relationship Id="rId9" Type="{REL_TYPE_DIAGRAM_DATA}" Target="diagrams/data1.xml"/>
                    <Relationship Id="rId10" Type="{REL_TYPE_DIAGRAM_LAYOUT}" Target="diagrams/layout1.xml"/>
                    <Relationship Id="rId11" Type="{REL_TYPE_DIAGRAM_COLORS}" Target="diagrams/colors1.xml"/>
                    <Relationship Id="rId12" Type="{REL_TYPE_DIAGRAM_QUICK_STYLE}" Target="diagrams/quickStyle1.xml"/>
                    <Relationship Id="rId13" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/>
                </Relationships>"#
            );
            let hdr_rels = format!(
                r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/hdr_img.png"/></Relationships>"#
            );
            let cmt_rels = format!(
                r#"<Relationships xmlns="{OPC_RELS_NS}">
                    <Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/cmt_img.png"/>
                    <Relationship Id="rId2" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com/{tag}" TargetMode="External"/>
                </Relationships>"#
            );
            let data_rels = format!(
                r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_DIAGRAM_DRAWING}" Target="drawing1.xml"/></Relationships>"#
            );
            let drw_rels = format!(
                r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="../media/hdr_img.png"/></Relationships>"#
            );
            let chart_rels = format!(
                r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_PACKAGE}" Target="../embeddings/data1.xlsx"/></Relationships>"#
            );

            let doc = format!(
                r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:dgm="{DGM_NS}" xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart">
                    <w:body>
                        <w:p>
                            <w:bookmarkStart w:id="0" w:name="Sec"/>
                            <w:commentRangeStart w:id="0"/>
                            <w:r><w:t>{tag}</w:t></w:r>
                            <w:commentRangeEnd w:id="0"/>
                            <w:r><w:commentReference w:id="0"/></w:r>
                            <w:commentRangeStart w:id="1"/>
                            <w:commentRangeEnd w:id="1"/>
                            <w:r><w:commentReference w:id="1"/></w:r>
                            <w:bookmarkEnd w:id="0"/>
                            <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><a:graphic><a:graphicData uri="{DGM_NS}"><dgm:relIds r:dm="rId9" r:lo="rId10" r:qs="rId12" r:cs="rId11"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                            <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart r:id="rId13"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                        </w:p>
                        <w:sectPr><w:headerReference w:type="default" r:id="rId4"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                    </w:body>
                </w:document>"#
            );
            let hdr = format!(
                r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
                    <w:p>
                        <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                        <w:fldSimple w:instr="REF Sec \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
                        <w:fldSimple w:instr="CITATION RefTag \l 1033"><w:r><w:t>(RefTag)</w:t></w:r></w:fldSimple>
                        <w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                    </w:p>
                </w:hdr>"#
            );
            let comments = format!(
                r#"<w:comments xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
                    <w:comment w:id="0" w:author="Alice">
                        <w:p w14:paraId="11111111">
                            <w:hyperlink r:id="rId2"><w:r><w:t>Root {tag}</w:t></w:r></w:hyperlink>
                            <w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                        </w:p>
                    </w:comment>
                    <w:comment w:id="1" w:author="Bob">
                        <w:p w14:paraId="22222222"><w:r><w:t>Reply {tag}</w:t></w:r></w:p>
                    </w:comment>
                </w:comments>"#
            );
            let comments_ex = r#"<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml">
                <w15:commentEx w15:paraId="11111111" w15:done="0"/>
                <w15:commentEx w15:paraId="22222222" w15:paraIdParent="11111111" w15:done="1"/>
            </w15:commentsEx>"#;
            let comments_ids = r#"<w16cid:commentsIds xmlns:w16cid="http://schemas.microsoft.com/office/word/2016/wordml/cid">
                <w16cid:commentId w16cid:paraId="11111111" w16cid:durableId="AAAAAAAA"/>
                <w16cid:commentId w16cid:paraId="22222222" w16cid:durableId="BBBBBBBB"/>
            </w16cid:commentsIds>"#;
            let comments_cex = r#"<w16cex:commentsExtensible xmlns:w16cex="http://schemas.microsoft.com/office/word/2018/wordml/cex">
                <w16cex:commentExtensible w16cex:durableId="AAAAAAAA" w16cex:dateUtc="2026-01-01T00:00:00Z"/>
                <w16cex:commentExtensible w16cex:durableId="BBBBBBBB" w16cex:dateUtc="2026-01-01T00:01:00Z"/>
            </w16cex:commentsExtensible>"#;
            let data1 = format!(
                r#"<dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:dsp="{DSP_NS}"><dgm:extLst><dgm:ext uri="http://schemas.microsoft.com/office/drawing/2008/diagram"><dsp:dataModelExt relId="rId1"/></dgm:ext></dgm:extLst></dgm:dataModel>"#
            );
            let drawing1 = format!(
                r#"<dsp:drawing xmlns:dsp="{DSP_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{RELS_NS}"><dsp:spTree><dsp:sp><a:blip r:embed="rId1"/></dsp:sp></dsp:spTree></dsp:drawing>"#
            );
            let layout1 = format!(r#"<dgm:layoutDef xmlns:dgm="{DGM_NS}"/>"#);
            let colors1 = format!(r#"<dgm:colorsDef xmlns:dgm="{DGM_NS}"/>"#);
            let qs1 = format!(r#"<dgm:styleDef xmlns:dgm="{DGM_NS}"/>"#);
            let chart1 = format!(
                r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:r="{RELS_NS}"><c:externalData r:id="rId1"/></c:chartSpace>"#
            );
            let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
            let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
            let numbering = format!(
                r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
            );
            let bytes = write_zip_deterministic(&[
                ("[Content_Types].xml".to_owned(), ct.as_bytes()),
                ("_rels/.rels".to_owned(), root_rels.as_bytes()),
                ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
                ("word/_rels/header1.xml.rels".to_owned(), hdr_rels.as_bytes()),
                ("word/_rels/comments.xml.rels".to_owned(), cmt_rels.as_bytes()),
                ("word/diagrams/_rels/data1.xml.rels".to_owned(), data_rels.as_bytes()),
                ("word/diagrams/_rels/drawing1.xml.rels".to_owned(), drw_rels.as_bytes()),
                ("word/charts/_rels/chart1.xml.rels".to_owned(), chart_rels.as_bytes()),
                ("word/document.xml".to_owned(), doc.as_bytes()),
                ("word/styles.xml".to_owned(), styles.as_bytes()),
                ("word/settings.xml".to_owned(), settings.as_bytes()),
                ("word/numbering.xml".to_owned(), numbering.as_bytes()),
                ("word/header1.xml".to_owned(), hdr.as_bytes()),
                ("word/comments.xml".to_owned(), comments.as_bytes()),
                ("word/commentsExtended.xml".to_owned(), comments_ex.as_bytes()),
                ("word/commentsIds.xml".to_owned(), comments_ids.as_bytes()),
                ("word/commentsExtensible.xml".to_owned(), comments_cex.as_bytes()),
                ("word/diagrams/data1.xml".to_owned(), data1.as_bytes()),
                ("word/diagrams/layout1.xml".to_owned(), layout1.as_bytes()),
                ("word/diagrams/colors1.xml".to_owned(), colors1.as_bytes()),
                ("word/diagrams/quickStyle1.xml".to_owned(), qs1.as_bytes()),
                ("word/diagrams/drawing1.xml".to_owned(), drawing1.as_bytes()),
                ("word/charts/chart1.xml".to_owned(), chart1.as_bytes()),
                ("word/media/hdr_img.png".to_owned(), img_data),
                ("word/media/cmt_img.png".to_owned(), comment_img),
                ("word/embeddings/data1.xlsx".to_owned(), chart_data),
            ])
            .unwrap();
            let mut pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
                .unwrap()
                .0;
            let mut bib = BibliographyStore {
                selected_style: CitationStyle::Apa,
                ..BibliographyStore::default()
            };
            bib.sources.insert(
                "RefTag".to_owned(),
                BibSource {
                    tag: "RefTag".to_owned(),
                    source_type: BibSourceType::Book,
                    title: format!("Book {tag}"),
                    authors: vec![BibAuthor {
                        first: "Ada".to_owned(),
                        middle: String::new(),
                        last: "Lovelace".to_owned(),
                        corporate: None,
                    }],
                    year: "2024".to_owned(),
                    ..BibSource::default()
                },
            );
            write_bibliography_to_package_with_parts(&mut pkg, &bib).unwrap();
            pkg
        };

        let ch1 = build_rich_chapter("One", b"XLSX_ONE", b"HDR_ONE", b"CMT_ONE");
        let ch2 = build_rich_chapter("Two", b"XLSX_TWO", b"HDR_TWO", b"CMT_TWO");

        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch1.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch2.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();

        let assembled = assemble_master_document(
            store.package(),
            &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
            true,
        )
        .expect("assemble rich chapters");
        validate_package_invariants(&assembled).expect("valid rich assembled package");

        // 1) Comments + threading + comment-owned media/hyperlinks merged without ID collisions.
        let comments_part = assembled
            .part(&PartId::new("word/comments.xml").unwrap())
            .expect("merged comments.xml");
        let comment_elems: Vec<&crate::OoxmlElement> = comments_part
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element().map(std::sync::Arc::as_ref))
            .filter(|e| e.kind == crate::NodeKind::Comment)
            .collect();
        assert_eq!(comment_elems.len(), 4);
        let cmt_ids: std::collections::BTreeSet<&str> =
            comment_elems.iter().filter_map(|e| e.wml_attr("id")).collect();
        assert_eq!(cmt_ids.len(), 4, "all 4 comment IDs must be unique");

        let cmt_ex = assembled
            .part(&PartId::new("word/commentsExtended.xml").unwrap())
            .expect("merged commentsExtended.xml");
        assert_eq!(cmt_ex.root.children.len(), 4);
        // Reply paraIdParent in ch2 must point to ch2's remapped root paraId (not ch1's "11111111").
        let ch2_root_para_id = comment_elems[2].children[0]
            .as_element()
            .unwrap()
            .attr(&crate::XmlNamespace::W14, "paraId")
            .unwrap()
            .to_owned();
        let ch2_reply_para_id = comment_elems[3].children[0]
            .as_element()
            .unwrap()
            .attr(&crate::XmlNamespace::W14, "paraId")
            .unwrap()
            .to_owned();
        assert_ne!(ch2_root_para_id, "11111111");
        let ch2_reply_ex = cmt_ex.root.children[3].as_element().unwrap();
        assert_eq!(
            ch2_reply_ex
                .attr(&crate::XmlNamespace::W15, "paraId")
                .unwrap()
                .to_ascii_uppercase(),
            ch2_reply_para_id.to_ascii_uppercase()
        );
        assert_eq!(
            ch2_reply_ex
                .attr(&crate::XmlNamespace::W15, "paraIdParent")
                .unwrap()
                .to_ascii_uppercase(),
            ch2_root_para_id.to_ascii_uppercase()
        );

        let cmt_ids_part = assembled
            .part(&PartId::new("word/commentsIds.xml").unwrap())
            .expect("merged commentsIds.xml");
        assert_eq!(cmt_ids_part.root.children.len(), 4);
        let cmt_cex_part = assembled
            .part(&PartId::new("word/commentsExtensible.xml").unwrap())
            .expect("merged commentsExtensible.xml");
        assert_eq!(cmt_cex_part.root.children.len(), 4);
        // Verify durableId remapping matches between commentsIds and commentsExtensible.
        let ch2_durable_in_ids = cmt_ids_part.root.children[2]
            .as_element()
            .unwrap()
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "durableId")
            .unwrap()
            .value
            .to_string();
        let ch2_durable_in_cex = cmt_cex_part.root.children[2]
            .as_element()
            .unwrap()
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "durableId")
            .unwrap()
            .value
            .to_string();
        assert_ne!(ch2_durable_in_ids, "AAAAAAAA");
        assert_eq!(ch2_durable_in_ids, ch2_durable_in_cex);

        assert!(assembled.raw_parts().values().any(|b| b.as_slice() == b"CMT_ONE"));
        assert!(assembled.raw_parts().values().any(|b| b.as_slice() == b"CMT_TWO"));

        // 2) SmartArt + Charts + nested embeddings/drawings preserved for both chapters.
        assert!(assembled.raw_parts().values().any(|b| b.as_slice() == b"XLSX_ONE"));
        assert!(assembled.raw_parts().values().any(|b| b.as_slice() == b"XLSX_TWO"));
        assert!(assembled.parts().keys().any(|p| p.as_str().starts_with("word/diagrams/subdoc_1_drawing")));
        assert!(assembled.parts().keys().any(|p| p.as_str().starts_with("word/diagrams/subdoc_2_drawing")));
        assert!(assembled.parts().keys().any(|p| p.as_str().starts_with("word/charts/subdoc_1_chart")));
        assert!(assembled.parts().keys().any(|p| p.as_str().starts_with("word/charts/subdoc_2_chart")));

        // 3) Header/Footer remapped numId, bm_name, bib_tag for ch2!
        let ch2_hdr_id = assembled
            .parts()
            .keys()
            .find(|p| p.as_str().starts_with("word/header_subdoc_2_"))
            .expect("ch2 header part")
            .clone();
        let ch2_hdr = assembled.part(&ch2_hdr_id).unwrap();
        let mut ch2_hdr_instrs = Vec::new();
        collect_field_instrs(&ch2_hdr.root, &mut ch2_hdr_instrs);
        assert!(
            ch2_hdr_instrs.iter().any(|i| i.contains("Sec_ch2")),
            "ch2 header must remap bookmark REF to Sec_ch2, got {ch2_hdr_instrs:?}"
        );
        assert!(
            ch2_hdr_instrs.iter().any(|i| i.contains("RefTag_ch2")),
            "ch2 header must remap CITATION to RefTag_ch2, got {ch2_hdr_instrs:?}"
        );
        // Check numId in ch2 header was remapped from 1 to 2.
        let serialized_ch2_hdr =
            String::from_utf8(crate::serialize::serialize_ooxml_part(ch2_hdr).unwrap()).unwrap();
        assert!(
            serialized_ch2_hdr.contains(r#"w:val="2""#),
            "ch2 header numId should remap to 2: {serialized_ch2_hdr}"
        );

        let bytes = assembled.to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        validate_package_invariants(&reopened).unwrap();
    }

    #[test]
    fn master_doc_expand_collapse_extract_and_merge_subdoc_packages_roundtrip() {
        use super::{
            collapse_expanded_master_package, extract_blocks_to_subdocument_package,
            merge_subdoc_packages, merge_subdocs_into_master_with_spans,
        };
        use crate::opc::{CONTENT_TYPE_THEME, REL_TYPE_THEME};

        // Build master with cover paragraph, custom style, theme, and 2 subdoc links.
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/>
            </Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t>Master Cover</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="MasterHeading"><w:name w:val="MasterHeading"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let theme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="RocxTheme"><a:themeElements/></a:theme>"#;
        let master_bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/theme/theme1.xml".to_owned(), theme.as_bytes()),
        ])
        .unwrap();
        let master_pkg = OoxmlPackage::from_bytes(&master_bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;

        let mut store = TreePackageStore::new(master_pkg);
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch1.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch2.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        let authored_entries = list_master_subdocs(store.package());

        let ch1 = build_chapter_package(
            "Chapter One",
            b"CH1_PNG",
            "https://example.com/1",
            "BmOne",
            "NoteOne",
            Some("StyleOne"),
            Some(BibSource {
                tag: "Cite1".to_owned(),
                source_type: BibSourceType::Book,
                title: "Book One".to_owned(),
                authors: vec![BibAuthor {
                    first: "A".to_owned(),
                    middle: String::new(),
                    last: "Author".to_owned(),
                    corporate: None,
                }],
                year: "2024".to_owned(),
                ..BibSource::default()
            }),
        );
        let ch2 = build_chapter_package(
            "Chapter Two",
            b"CH2_PNG",
            "https://example.com/2",
            "BmTwo",
            "NoteTwo",
            Some("StyleTwo"),
            None,
        );

        // 1) Expand with spans.
        let (expanded, spans) = merge_subdocs_into_master_with_spans(
            store.package(),
            &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
            true,
        )
        .expect("expand with spans");
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].rel_id, authored_entries[0].rel_id);
        assert_eq!(spans[0].target_path, "ch1.docx");
        assert!(spans[0].leading_break_id.is_some());
        assert!(spans[0].trailing_break_id.is_some());
        assert_eq!(spans[1].rel_id, authored_entries[1].rel_id);
        assert_eq!(spans[1].target_path, "ch2.docx");

        // 2) Extract chapter 1 blocks back into a fresh package (base_subdoc = None -> inherits styles + theme).
        let extracted_fresh = extract_blocks_to_subdocument_package(
            &expanded,
            &spans[0].block_ids,
            None,
            None,
        )
        .expect("extract fresh subdoc");
        validate_package_invariants(&extracted_fresh).expect("valid fresh extracted");
        assert!(extracted_fresh.raw_parts().values().any(|b| b.as_slice() == b"CH1_PNG"));
        assert!(!extracted_fresh.raw_parts().values().any(|b| b.as_slice() == b"CH2_PNG"));
        assert!(
            extracted_fresh
                .relationships()
                .for_owner(Some(extracted_fresh.main_part_id()))
                .iter()
                .any(|r| r.rel_type == REL_TYPE_THEME)
        );
        let fresh_styles = extracted_fresh
            .part(&PartId::new("word/styles.xml").unwrap())
            .unwrap();
        assert!(
            fresh_styles
                .root
                .children
                .iter()
                .filter_map(|n| n.as_element())
                .any(|e| e.wml_attr("styleId") == Some("MasterHeading"))
        );

        // 3) Extract chapter 1 blocks onto `base_subdoc = Some(&ch1)` -> preserves ch1's settings/theme.
        let extracted_roundtrip = extract_blocks_to_subdocument_package(
            &expanded,
            &spans[0].block_ids,
            None,
            Some(&ch1),
        )
        .expect("extract with base_subdoc");
        validate_package_invariants(&extracted_roundtrip).expect("valid base_subdoc extracted");
        assert!(
            extracted_roundtrip
                .raw_parts()
                .values()
                .any(|b| b.as_slice() == b"CH1_PNG")
        );
        assert!(
            !extracted_roundtrip
                .raw_parts()
                .values()
                .any(|b| b.as_slice() == b"CH2_PNG")
        );
        let rt_bytes = extracted_roundtrip.to_bytes().unwrap();
        let _ = OoxmlPackage::from_bytes(&rt_bytes, &ResourceLimits::DEFAULT).unwrap();

        // 4) Collapse expanded master package back to <w:p><w:subDoc/></w:p> links.
        let collapsed =
            collapse_expanded_master_package(&expanded, &spans).expect("collapse expanded");
        validate_package_invariants(&collapsed).expect("valid collapsed");
        let collapsed_entries = list_master_subdocs(&collapsed);
        assert_eq!(collapsed_entries.len(), 2);
        assert_eq!(collapsed_entries[0].rel_id, authored_entries[0].rel_id);
        assert_eq!(collapsed_entries[0].target_path, "ch1.docx");
        assert_eq!(collapsed_entries[1].rel_id, authored_entries[1].rel_id);
        assert_eq!(collapsed_entries[1].target_path, "ch2.docx");
        let mut collapsed_texts = Vec::new();
        collect_all_para_texts(&collapsed.main_part().root, &mut collapsed_texts);
        assert_eq!(
            collapsed_texts.into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>(),
            vec!["Master Cover"]
        );

        // 5) Merge subdoc packages directly.
        let merged_pkg =
            merge_subdoc_packages(&ch1, &[&ch2], true).expect("merge_subdoc_packages");
        validate_package_invariants(&merged_pkg).expect("valid merged subdoc package");
        let mut merged_texts = Vec::new();
        collect_all_para_texts(&merged_pkg.main_part().root, &mut merged_texts);
        assert!(merged_texts.contains(&"Chapter OneLink".to_owned()));
        assert!(merged_texts.contains(&"Chapter TwoLink".to_owned()));
        assert!(merged_pkg.raw_parts().values().any(|b| b.as_slice() == b"CH1_PNG"));
        assert!(merged_pkg.raw_parts().values().any(|b| b.as_slice() == b"CH2_PNG"));

        // 6) Collapse still restores subDoc link when all body blocks of a span were deleted.
        let mut span_deleted_spans = spans.clone();
        span_deleted_spans[1].block_ids.clear();
        let collapsed_empty_span =
            collapse_expanded_master_package(&expanded, &span_deleted_spans)
                .expect("collapse with deleted span blocks");
        validate_package_invariants(&collapsed_empty_span).expect("valid collapsed empty span");
        assert_eq!(list_master_subdocs(&collapsed_empty_span).len(), 2);
    }

    #[test]
    fn master_doc_extract_preserves_base_docprops_and_theme() {
        use super::{extract_blocks_to_subdocument_package, merge_subdocs_into_master_with_spans};

        let ch1 = build_chapter_package(
            "Chapter One",
            b"CH1_PNG",
            "https://example.com/1",
            "BmOne",
            "NoteOne",
            Some("StyleOne"),
            None,
        );
        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch1.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        let (expanded, spans) =
            merge_subdocs_into_master_with_spans(store.package(), &[("ch1.docx", &ch1)], true)
                .unwrap();

        let mut base_with_props = ch1.clone();
        let core_xml = br#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>UntouchedBaseTitle</dc:title></cp:coreProperties>"#;
        let core_id = PartId::new("docProps/core.xml").unwrap();
        let core_part = crate::build_ooxml_part(
            core_id.clone(),
            crate::opc::CONTENT_TYPE_CORE_PROPERTIES,
            &crate::read_xml_bounded(core_xml, &ResourceLimits::DEFAULT).unwrap(),
            &mut crate::WarningCollector::new(16),
        )
        .unwrap();
        crate::ensure_part(&mut base_with_props, core_part).unwrap();
        crate::add_relationship(
            &mut base_with_props,
            None,
            crate::opc::REL_TYPE_CORE_PROPERTIES,
            "docProps/core.xml",
            crate::opc::TargetMode::Internal,
        )
        .unwrap();
        let extracted_with_props = extract_blocks_to_subdocument_package(
            &expanded,
            &spans[0].block_ids,
            None,
            Some(&base_with_props),
        )
        .expect("extract preserving base docProps");
        validate_package_invariants(&extracted_with_props).unwrap();
        assert!(extracted_with_props.part(&core_id).is_some());
    }

    fn count_elem_name(elem: &crate::OoxmlElement, local: &str) -> usize {
        let mut count = usize::from(elem.local_name.as_ref() == local);
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                count += count_elem_name(ce, local);
            }
        }
        count
    }

    fn collect_marker_ids_by_local(elem: &crate::OoxmlElement, local: &str, out: &mut Vec<String>) {
        if elem.local_name.as_ref() == local
            && let Some(id) = elem.wml_attr("id")
        {
            out.push(id.to_owned());
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                collect_marker_ids_by_local(ce, local, out);
            }
        }
    }

    fn build_rich_monolithic_review_source() -> OoxmlPackage {
        use crate::opc::{
            CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED,
            CONTENT_TYPE_COMMENTS_EXTENSIBLE, CONTENT_TYPE_COMMENTS_IDS,
            CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_EXTENDED_PROPERTIES,
            CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, CONTENT_TYPE_PEOPLE, REL_TYPE_COMMENTS,
            REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS,
            REL_TYPE_CORE_PROPERTIES, REL_TYPE_ENDNOTES, REL_TYPE_EXTENDED_PROPERTIES,
            REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_PEOPLE,
        };

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Default Extension="png" ContentType="image/png"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/people.xml" ContentType="{CONTENT_TYPE_PEOPLE}"/>
                <Override PartName="/word/fontTable.xml" ContentType="{}"/>
                <Override PartName="/word/webSettings.xml" ContentType="{}"/>
                <Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>
                <Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>
                <Override PartName="/word/header2.xml" ContentType="{CONTENT_TYPE_HEADER}"/>
                <Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>
                <Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                <Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/>
                <Override PartName="/word/commentsIds.xml" ContentType="{CONTENT_TYPE_COMMENTS_IDS}"/>
                <Override PartName="/word/commentsExtensible.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENSIBLE}"/>
                <Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>
                <Override PartName="/docProps/app.xml" ContentType="{CONTENT_TYPE_EXTENDED_PROPERTIES}"/>
            </Types>"#,
            super::CONTENT_TYPE_FONT_TABLE,
            super::CONTENT_TYPE_WEB_SETTINGS,
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_EXTENDED_PROPERTIES}" Target="docProps/app.xml"/>
            </Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_PEOPLE}" Target="people.xml"/>
                <Relationship Id="rId4" Type="{}" Target="fontTable.xml"/>
                <Relationship Id="rId5" Type="{}" Target="webSettings.xml"/>
                <Relationship Id="rId6" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>
                <Relationship Id="rId7" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>
                <Relationship Id="rId8" Type="{REL_TYPE_HEADER}" Target="header2.xml"/>
                <Relationship Id="rId9" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>
                <Relationship Id="rId10" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>
                <Relationship Id="rId11" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                <Relationship Id="rId12" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/>
                <Relationship Id="rId13" Type="{REL_TYPE_COMMENTS_IDS}" Target="commentsIds.xml"/>
                <Relationship Id="rId14" Type="{REL_TYPE_COMMENTS_EXTENSIBLE}" Target="commentsExtensible.xml"/>
            </Relationships>"#,
            super::REL_TYPE_FONT_TABLE,
            super::REL_TYPE_WEB_SETTINGS,
        );
        let cmt_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/cmt_pic.png"/>
                <Relationship Id="rId2" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com/comment-thread" TargetMode="External"/>
            </Relationships>"#
        );
        let settings_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{}" Target="https://example.com/template.dotx" TargetMode="External"/>
            </Relationships>"#,
            crate::opc::REL_TYPE_ATTACHED_TEMPLATE
        );

        // Body blocks:
        // 0: Preamble paragraph with comment 10 (root 10 -> reply 11 -> reply 12)
        // 1: Chapter 1 paragraph 1: opens spanning comment 20 (root 20 -> reply 21), opens moveFromRangeStart 1, has <w:ins>, <w:pPrChange>, <w:rPrChange>, <w:moveFrom>
        // 2: Chapter 1 paragraph 2 (ends section 1 via pPr/sectPr A4 portrait referencing header1)
        // 3: Chapter 2 paragraph 1: closes spanning comment 20 (commentRangeEnd 20 + commentReference 20), closes moveFromRangeEnd 1, opens+closes moveToRange 2 + <w:moveTo> + <w:del>, footnoteReference 1, endnoteReference 1
        // 4: Chapter 2 table: no markers
        // Body trailing sectPr: US Letter landscape referencing header2
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">
                <w:body>
                    <w:p>
                        <w:commentRangeStart w:id="10"/>
                        <w:r><w:t>Preamble Intro</w:t></w:r>
                        <w:commentRangeEnd w:id="10"/>
                        <w:r><w:commentReference w:id="10"/></w:r>
                    </w:p>
                    <w:p>
                        <w:pPr>
                            <w:pStyle w:val="Heading1"/>
                            <w:pPrChange w:id="1" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:pPr/></w:pPrChange>
                        </w:pPr>
                        <w:commentRangeStart w:id="20"/>
                        <w:moveFromRangeStart w:id="1" w:name="mv1" w:author="Bob" w:date="2026-01-01T00:00:00Z"/>
                        <w:ins w:id="2" w:author="Alice" w:date="2026-01-01T00:00:00Z">
                            <w:r>
                                <w:rPr><w:b/><w:rPrChange w:id="3" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:rPr/></w:rPrChange></w:rPr>
                                <w:t>Chapter One Inserted</w:t>
                            </w:r>
                        </w:ins>
                        <w:moveFrom w:id="4" w:author="Bob" w:date="2026-01-01T00:00:00Z">
                            <w:r><w:delText>Moved Text</w:delText></w:r>
                        </w:moveFrom>
                    </w:p>
                    <w:p>
                        <w:pPr>
                            <w:sectPr>
                                <w:headerReference w:type="default" r:id="rId7"/>
                                <w:pgSz w:w="11906" w:h="16838"/>
                            </w:sectPr>
                        </w:pPr>
                        <w:r><w:t>Chapter One Tail</w:t></w:r>
                    </w:p>
                    <w:p>
                        <w:commentRangeEnd w:id="20"/>
                        <w:r><w:commentReference w:id="20"/></w:r>
                        <w:moveFromRangeEnd w:id="1"/>
                        <w:moveToRangeStart w:id="2" w:name="mv1" w:author="Bob" w:date="2026-01-01T00:00:00Z"/>
                        <w:moveTo w:id="5" w:author="Bob" w:date="2026-01-01T00:00:00Z">
                            <w:r><w:t>Moved Text</w:t></w:r>
                        </w:moveTo>
                        <w:moveToRangeEnd w:id="2"/>
                        <w:del w:id="6" w:author="Alice" w:date="2026-01-01T00:00:00Z">
                            <w:r><w:delText>Old Text</w:delText></w:r>
                        </w:del>
                        <w:r><w:footnoteReference w:id="1"/></w:r>
                        <w:r><w:endnoteReference w:id="1"/></w:r>
                    </w:p>
                    <w:tbl>
                        <w:tr><w:tc><w:p><w:r><w:t>Ch2 Cell</w:t></w:r></w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:sectPr>
                        <w:headerReference w:type="default" r:id="rId8"/>
                        <w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/>
                    </w:sectPr>
                </w:body>
            </w:document>"#
        );

        let hdr1 = format!(
            r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
                <w:p>
                    <w:commentRangeStart w:id="30"/>
                    <w:ins w:id="7" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t>Hdr1</w:t></w:r></w:ins>
                    <w:commentRangeEnd w:id="30"/>
                    <w:r><w:commentReference w:id="30"/></w:r>
                </w:p>
            </w:hdr>"#
        );
        let hdr2 = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr2</w:t></w:r></w:p></w:hdr>"#
        );
        let footnotes = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1">
                    <w:p>
                        <w:commentRangeStart w:id="40"/>
                        <w:ins w:id="8" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:t>Fn1</w:t></w:r></w:ins>
                        <w:commentRangeEnd w:id="40"/>
                        <w:r><w:commentReference w:id="40"/></w:r>
                    </w:p>
                </w:footnote>
            </w:footnotes>"#
        );
        let endnotes = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
                <w:endnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:endnote>
                <w:endnote w:id="1">
                    <w:p>
                        <w:commentRangeStart w:id="50"/>
                        <w:r><w:t>En1</w:t></w:r>
                        <w:commentRangeEnd w:id="50"/>
                        <w:r><w:commentReference w:id="50"/></w:r>
                    </w:p>
                </w:endnote>
            </w:endnotes>"#
        );

        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
                <w:comment w:id="10" w:author="Alice">
                    <w:p w14:paraId="10000001">
                        <w:pPr><w:pStyle w:val="CommentStyle"/></w:pPr>
                        <w:hyperlink r:id="rId2"><w:r><w:t>Root10</w:t></w:r></w:hyperlink>
                        <w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                    </w:p>
                </w:comment>
                <w:comment w:id="11" w:author="Bob"><w:p w14:paraId="10000002"><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Reply11</w:t></w:r></w:p></w:comment>
                <w:comment w:id="12" w:author="Alice"><w:p w14:paraId="10000003"><w:r><w:t>Reply12</w:t></w:r></w:p></w:comment>
                <w:comment w:id="20" w:author="Alice"><w:p w14:paraId="20000001"><w:r><w:t>Root20</w:t></w:r></w:p></w:comment>
                <w:comment w:id="21" w:author="Bob"><w:p w14:paraId="20000002"><w:r><w:t>Reply21</w:t></w:r></w:p></w:comment>
                <w:comment w:id="30" w:author="Alice"><w:p w14:paraId="30000001"><w:r><w:t>HdrCmt30</w:t></w:r></w:p></w:comment>
                <w:comment w:id="31" w:author="Bob"><w:p w14:paraId="30000002"><w:r><w:t>HdrReply31</w:t></w:r></w:p></w:comment>
                <w:comment w:id="40" w:author="Alice"><w:p w14:paraId="40000001"><w:r><w:t>FnCmt40</w:t></w:r></w:p></w:comment>
                <w:comment w:id="41" w:author="Bob"><w:p w14:paraId="40000002"><w:r><w:t>FnReply41</w:t></w:r></w:p></w:comment>
                <w:comment w:id="50" w:author="Alice"><w:p w14:paraId="50000001"><w:r><w:t>EnCmt50</w:t></w:r></w:p></w:comment>
                <w:comment w:id="51" w:author="Bob"><w:p w14:paraId="50000002"><w:r><w:t>EnReply51</w:t></w:r></w:p></w:comment>
            </w:comments>"#
        );
        let comments_ex = r#"<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml">
            <w15:commentEx w15:paraId="10000001" w15:done="0"/>
            <w15:commentEx w15:paraId="10000002" w15:paraIdParent="10000001" w15:done="1"/>
            <w15:commentEx w15:paraId="10000003" w15:paraIdParent="10000002" w15:done="0"/>
            <w15:commentEx w15:paraId="20000001" w15:done="0"/>
            <w15:commentEx w15:paraId="20000002" w15:paraIdParent="20000001" w15:done="1"/>
            <w15:commentEx w15:paraId="30000001" w15:done="0"/>
            <w15:commentEx w15:paraId="30000002" w15:paraIdParent="30000001" w15:done="0"/>
            <w15:commentEx w15:paraId="40000001" w15:done="0"/>
            <w15:commentEx w15:paraId="40000002" w15:paraIdParent="40000001" w15:done="0"/>
            <w15:commentEx w15:paraId="50000001" w15:done="0"/>
        </w15:commentsEx>"#;
        let comments_ids = r#"<w16cid:commentsIds xmlns:w16cid="http://schemas.microsoft.com/office/word/2016/wordml/cid">
            <w16cid:commentId w16cid:paraId="10000001" w16cid:durableId="D1000001"/>
            <w16cid:commentId w16cid:paraId="10000002" w16cid:durableId="D1000002"/>
            <w16cid:commentId w16cid:paraId="10000003" w16cid:durableId="D1000003"/>
            <w16cid:commentId w16cid:paraId="20000001" w16cid:durableId="D2000001"/>
            <w16cid:commentId w16cid:paraId="20000002" w16cid:durableId="D2000002"/>
            <w16cid:commentId w16cid:paraId="30000001" w16cid:durableId="D3000001"/>
            <w16cid:commentId w16cid:paraId="30000002" w16cid:durableId="D3000002"/>
            <w16cid:commentId w16cid:paraId="40000001" w16cid:durableId="D4000001"/>
            <w16cid:commentId w16cid:paraId="40000002" w16cid:durableId="D4000002"/>
            <w16cid:commentId w16cid:paraId="50000001" w16cid:durableId="D5000001"/>
            <w16cid:commentId w16cid:paraId="50000002" w16cid:durableId="D5000002" w16cid:parentId="D5000001"/>
        </w16cid:commentsIds>"#;
        let comments_cex = r#"<w16cex:commentsExtensible xmlns:w16cex="http://schemas.microsoft.com/office/word/2018/wordml/cex">
            <w16cex:commentExtensible w16cex:durableId="D1000001" w16cex:dateUtc="2026-01-01T00:00:00Z"/>
            <w16cex:commentExtensible w16cex:durableId="D1000002" w16cex:dateUtc="2026-01-01T00:01:00Z"/>
            <w16cex:commentExtensible w16cex:durableId="D2000001" w16cex:dateUtc="2026-01-01T00:02:00Z"/>
            <w16cex:commentExtensible w16cex:durableId="D5000002" w16cex:dateUtc="2026-01-01T00:03:00Z"/>
        </w16cex:commentsExtensible>"#;

        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style>
                <w:style w:type="paragraph" w:styleId="CommentStyle"><w:name w:val="Comment Text"/></w:style>
            </w:styles>"#
        );
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
                <w:attachedTemplate r:id="rId1"/>
                <w:trackRevisions/>
                <w:doNotTrackFormatting/>
                <w:doNotTrackMoves/>
                <w:revisionView w:markup="1" w:comments="1" w:insDel="1" w:formatting="1"/>
                <w:documentProtection w:edit="trackedChanges"/>
                <w:rsids><w:rsidRoot w:val="00AA11BB"/><w:rsid w:val="00AA11BB"/></w:rsids>
            </w:settings>"#
        );
        let people = r#"<w15:people xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml">
            <w15:person w15:author="Alice"><w15:presenceInfo w15:providerId="None" w15:userId="alice"/></w15:person>
            <w15:person w15:author="Bob"><w15:presenceInfo w15:providerId="None" w15:userId="bob"/></w15:person>
        </w15:people>"#;
        let font_table = format!(
            r#"<w:fonts xmlns:w="{WML_NS}"><w:font w:name="Calibri"/></w:fonts>"#
        );
        let web_settings = format!(r#"<w:webSettings xmlns:w="{WML_NS}"/>"#);
        let numbering = format!(
            r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/></w:lvl></w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
            </w:numbering>"#
        );
        let core_xml = r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Book Title</dc:title></cp:coreProperties>"#;
        let app_xml = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Application>Rocx</Application></Properties>"#;

        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/_rels/comments.xml.rels".to_owned(), cmt_rels.as_bytes()),
            ("word/_rels/settings.xml.rels".to_owned(), settings_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/people.xml".to_owned(), people.as_bytes()),
            ("word/fontTable.xml".to_owned(), font_table.as_bytes()),
            ("word/webSettings.xml".to_owned(), web_settings.as_bytes()),
            ("word/numbering.xml".to_owned(), numbering.as_bytes()),
            ("word/header1.xml".to_owned(), hdr1.as_bytes()),
            ("word/header2.xml".to_owned(), hdr2.as_bytes()),
            ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
            ("word/endnotes.xml".to_owned(), endnotes.as_bytes()),
            ("word/comments.xml".to_owned(), comments.as_bytes()),
            ("word/commentsExtended.xml".to_owned(), comments_ex.as_bytes()),
            ("word/commentsIds.xml".to_owned(), comments_ids.as_bytes()),
            ("word/commentsExtensible.xml".to_owned(), comments_cex.as_bytes()),
            ("word/media/cmt_pic.png".to_owned(), b"CMT_PNG_PAYLOAD"),
            ("docProps/core.xml".to_owned(), core_xml.as_bytes()),
            ("docProps/app.xml".to_owned(), app_xml.as_bytes()),
        ])
        .unwrap();
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    }

    fn collect_package_comment_ids(pkg: &OoxmlPackage) -> std::collections::BTreeSet<String> {
        let cpart = pkg
            .part(&PartId::new("word/comments.xml").unwrap())
            .expect("comments.xml");
        cpart
            .root
            .children
            .iter()
            .filter_map(|ch| ch.as_element()?.wml_attr("id").map(str::to_owned))
            .collect()
    }

    fn assert_master_preamble_review_metadata(master: &OoxmlPackage) {
        use crate::opc::{CONTENT_TYPE_PEOPLE, REL_TYPE_PEOPLE};

        validate_package_invariants(master).expect("valid master");
        assert_eq!(list_master_subdocs(master).len(), 2);
        for part_path in [
            "word/settings.xml",
            "word/people.xml",
            "word/fontTable.xml",
            "word/webSettings.xml",
            "docProps/core.xml",
            "docProps/app.xml",
        ] {
            assert!(
                master.part(&PartId::new(part_path).unwrap()).is_some(),
                "master missing {part_path}"
            );
        }
        assert_eq!(
            master.content_types().resolve("word/people.xml"),
            Some(CONTENT_TYPE_PEOPLE)
        );
        assert!(
            master
                .relationships()
                .find_by_type(Some(master.main_part_id()), REL_TYPE_PEOPLE)
                .is_some()
        );
        assert_eq!(
            collect_package_comment_ids(master),
            ["10", "11", "12"].into_iter().map(str::to_owned).collect()
        );
        assert!(
            master
                .raw_parts()
                .values()
                .any(|b| b.as_slice() == b"CMT_PNG_PAYLOAD")
        );
        assert!(
            master
                .part(&PartId::new("word/numbering.xml").unwrap())
                .is_some()
        );
        let master_ext = master
            .part(&PartId::new("word/commentsExtended.xml").unwrap())
            .unwrap();
        assert!(master_ext.root.children.iter().any(|n| {
            n.as_element().is_some_and(|e| {
                e.attributes
                    .iter()
                    .any(|a| a.local_name.as_ref() == "done" && a.value.as_ref() == "1")
            })
        }));
    }

    fn assert_converted_ch1(ch1: &OoxmlPackage) {
        validate_package_invariants(ch1).expect("valid ch1");
        assert!(ch1.part(&PartId::new("word/settings.xml").unwrap()).is_some());
        assert!(ch1.part(&PartId::new("word/people.xml").unwrap()).is_some());
        assert!(ch1.part(&PartId::new("word/fontTable.xml").unwrap()).is_some());
        let ch1_settings = ch1.part(&PartId::new("word/settings.xml").unwrap()).unwrap();
        assert_eq!(count_elem_name(&ch1_settings.root, "trackRevisions"), 1);
        assert_eq!(count_elem_name(&ch1_settings.root, "documentProtection"), 1);

        let ch1_body = crate::ops::section::find_body(ch1.main_part()).unwrap();
        let ch1_sect = crate::ops::section::body_sect_pr(ch1_body).unwrap();
        assert_eq!(
            crate::ops::section::sect_child(ch1_sect, "pgSz")
                .unwrap()
                .wml_attr("w"),
            Some("11906")
        );
        assert_eq!(count_elem_name(ch1_body, "sectPr"), 1);
        assert_eq!(count_elem_name(ch1_body, "ins"), 1);
        assert_eq!(count_elem_name(ch1_body, "pPrChange"), 1);
        assert_eq!(count_elem_name(ch1_body, "rPrChange"), 1);
        assert_eq!(count_elem_name(ch1_body, "moveFrom"), 1);
        assert_eq!(count_elem_name(ch1_body, "commentRangeStart"), 1);
        assert_eq!(count_elem_name(ch1_body, "commentRangeEnd"), 1);
        assert_eq!(count_elem_name(ch1_body, "commentReference"), 1);
        assert_eq!(count_elem_name(ch1_body, "moveFromRangeStart"), 1);
        assert_eq!(count_elem_name(ch1_body, "moveFromRangeEnd"), 1);
        assert_eq!(
            collect_package_comment_ids(ch1),
            ["20", "21", "30", "31"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        );
    }

    fn assert_converted_ch2(ch2: &OoxmlPackage) {
        validate_package_invariants(ch2).expect("valid ch2");
        let ch2_body = crate::ops::section::find_body(ch2.main_part()).unwrap();
        let ch2_sect = crate::ops::section::body_sect_pr(ch2_body).unwrap();
        assert_eq!(
            crate::ops::section::sect_child(ch2_sect, "pgSz")
                .unwrap()
                .wml_attr("orient"),
            Some("landscape")
        );
        assert_eq!(count_elem_name(ch2_body, "commentRangeStart"), 1);
        assert_eq!(count_elem_name(ch2_body, "commentRangeEnd"), 1);
        assert_eq!(count_elem_name(ch2_body, "commentReference"), 1);
        assert_eq!(count_elem_name(ch2_body, "moveFromRangeStart"), 1);
        assert_eq!(count_elem_name(ch2_body, "moveFromRangeEnd"), 1);
        assert_eq!(count_elem_name(ch2_body, "moveToRangeStart"), 1);
        assert_eq!(count_elem_name(ch2_body, "moveToRangeEnd"), 1);
        assert_eq!(count_elem_name(ch2_body, "moveTo"), 1);
        assert_eq!(count_elem_name(ch2_body, "del"), 1);
        assert_eq!(
            collect_package_comment_ids(ch2),
            ["20", "21", "40", "41", "50", "51"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        );
    }

    #[test]
    fn master_conversion_splits_preserve_review_threads_boundaries_sections_and_roundtrip() {
        use std::collections::BTreeSet;
        use super::{
            MasterSplitSpec, build_master_document_from_splits,
            merge_subdocs_into_master_with_spans,
        };
        use crate::oracle::{canonical_ooxml_hash, diff_semantic_digests, semantic_digest};

        let source = build_rich_monolithic_review_source();
        let before_hash = canonical_ooxml_hash(source.main_part());
        let before_digest = semantic_digest(&source);

        let splits = vec![
            MasterSplitSpec {
                start_block_idx: 1,
                end_block_idx: 3,
                target_uri: "chapters/ch1.docx".to_owned(),
            },
            MasterSplitSpec {
                start_block_idx: 3,
                end_block_idx: 5,
                target_uri: "chapters/ch2.docx".to_owned(),
            },
        ];

        // 1) Keep preamble in master and verify source is untouched.
        let bundle = build_master_document_from_splits(&source, &splits, true)
            .expect("convert with preamble");
        assert_eq!(bundle.preamble_block_count, 1);
        assert_eq!(bundle.subdocuments.len(), 2);
        assert_eq!(before_hash, canonical_ooxml_hash(source.main_part()));
        assert!(diff_semantic_digests(&before_digest, &semantic_digest(&source)).is_empty());

        assert_master_preamble_review_metadata(&bundle.master_package);
        let ch1 = &bundle.subdocuments[0].package;
        let ch2 = &bundle.subdocuments[1].package;
        assert_converted_ch1(ch1);
        assert_converted_ch2(ch2);

        // 2) Round-trip: ZIP serialize/reopen + merge_subdocs_into_master_with_spans.
        let ch1_reopened =
            OoxmlPackage::from_bytes(&ch1.to_bytes().unwrap(), &ResourceLimits::DEFAULT)
                .unwrap()
                .0;
        let ch2_reopened =
            OoxmlPackage::from_bytes(&ch2.to_bytes().unwrap(), &ResourceLimits::DEFAULT)
                .unwrap()
                .0;
        let master_reopened = OoxmlPackage::from_bytes(
            &bundle.master_package.to_bytes().unwrap(),
            &ResourceLimits::DEFAULT,
        )
        .unwrap()
        .0;
        let (reassembled, spans) = merge_subdocs_into_master_with_spans(
            &master_reopened,
            &[
                ("chapters/ch1.docx", &ch1_reopened),
                ("chapters/ch2.docx", &ch2_reopened),
            ],
            true,
        )
        .expect("reassemble converted master");
        validate_package_invariants(&reassembled).expect("valid reassembled");
        assert_eq!(spans.len(), 2);
        let reassembled_comments = reassembled
            .part(&PartId::new("word/comments.xml").unwrap())
            .unwrap();
        let mut reassembled_ids = BTreeSet::new();
        for ch in &reassembled_comments.root.children {
            if let Some(e) = ch.as_element()
                && let Some(id) = e.wml_attr("id")
            {
                assert!(
                    reassembled_ids.insert(id.to_owned()),
                    "duplicate comment id `{id}` after reassembly"
                );
            }
        }
        assert_eq!(reassembled_ids.len(), 13);

        // 3) Without preamble kept in master.
        let no_preamble_bundle = build_master_document_from_splits(&source, &splits, false)
            .expect("convert without preamble");
        assert_eq!(no_preamble_bundle.preamble_block_count, 0);
        validate_package_invariants(&no_preamble_bundle.master_package).unwrap();
        assert!(
            no_preamble_bundle
                .master_package
                .part(&PartId::new("word/comments.xml").unwrap())
                .is_none()
        );
        assert_eq!(list_master_subdocs(&no_preamble_bundle.master_package).len(), 2);
    }

    #[test]
    fn master_conversion_balances_table_boundary_and_forward_sectpr_inheritance() {
        use super::{MasterSplitSpec, build_master_document_from_splits};

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
            </Relationships>"#
        );
        // Block 0: table opening comment 7 and moveToRangeStart 9
        // Block 1: table closing comment 7 and moveToRangeEnd 9 (and empty section break paragraph after split 0)
        // Block 2: empty section break paragraph carrying pgSz w="9000"
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:tbl><w:tr><w:tc><w:p><w:commentRangeStart w:id="7"/><w:moveToRangeStart w:id="9"/><w:r><w:t>T1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    <w:tbl><w:tr><w:tc><w:p><w:commentRangeEnd w:id="7"/><w:r><w:commentReference w:id="7"/></w:r><w:moveToRangeEnd w:id="9"/><w:r><w:t>T2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    <w:p><w:pPr><w:sectPr><w:pgSz w:w="9000" w:h="14000"/></w:sectPr></w:pPr></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;

        let splits = vec![
            MasterSplitSpec {
                start_block_idx: 0,
                end_block_idx: 1,
                target_uri: "t1.docx".to_owned(),
            },
            MasterSplitSpec {
                start_block_idx: 1,
                end_block_idx: 2,
                target_uri: "t2.docx".to_owned(),
            },
        ];
        let bundle = build_master_document_from_splits(&pkg, &splits, false).unwrap();

        let t1 = &bundle.subdocuments[0].package;
        validate_package_invariants(t1).unwrap();
        let t1_body = crate::ops::section::find_body(t1.main_part()).unwrap();
        // Forward-scanned sectPr from block 2 (w=9000) inherited by t1 and t2.
        let t1_sect = crate::ops::section::body_sect_pr(t1_body).unwrap();
        assert_eq!(
            crate::ops::section::sect_child(t1_sect, "pgSz")
                .unwrap()
                .wml_attr("w"),
            Some("9000")
        );
        // Clean trailing paragraph created after table for closing markers.
        let mut t1_ends = Vec::new();
        collect_marker_ids_by_local(t1_body, "commentRangeEnd", &mut t1_ends);
        assert_eq!(t1_ends, vec!["7"]);
        assert_eq!(count_elem_name(t1_body, "commentReference"), 1);
        assert_eq!(count_elem_name(t1_body, "moveToRangeEnd"), 1);

        let t2 = &bundle.subdocuments[1].package;
        validate_package_invariants(t2).unwrap();
        let t2_body = crate::ops::section::find_body(t2.main_part()).unwrap();
        // Clean leading paragraph created before table for opening markers.
        let mut t2_starts = Vec::new();
        collect_marker_ids_by_local(t2_body, "commentRangeStart", &mut t2_starts);
        assert_eq!(t2_starts, vec!["7"]);
        assert_eq!(count_elem_name(t2_body, "moveToRangeStart"), 1);
    }

    #[test]
    fn master_conversion_rejects_invalid_splits_already_master_and_over_cap() {
        use rocx_contracts::EngineError;
        use super::{MasterSplitSpec, build_master_document_from_splits};
        use crate::StoreError;

        // Build source with 3 body paragraphs.
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
            </Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>0</w:t></w:r></w:p><w:p><w:r><w:t>1</w:t></w:r></w:p><w:p><w:r><w:t>2</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;

        // Empty splits.
        assert!(matches!(
            build_master_document_from_splits(&pkg, &[], false),
            Err(StoreError::InvalidArgs(_))
        ));
        // Empty range (start == end).
        assert!(matches!(
            build_master_document_from_splits(
                &pkg,
                &[MasterSplitSpec {
                    start_block_idx: 1,
                    end_block_idx: 1,
                    target_uri: "a.docx".to_owned(),
                }],
                false
            ),
            Err(StoreError::InvalidArgs(_))
        ));
        // Out-of-bounds range.
        assert!(matches!(
            build_master_document_from_splits(
                &pkg,
                &[MasterSplitSpec {
                    start_block_idx: 0,
                    end_block_idx: 4,
                    target_uri: "a.docx".to_owned(),
                }],
                false
            ),
            Err(StoreError::InvalidArgs(_))
        ));
        // Overlapping range.
        assert!(matches!(
            build_master_document_from_splits(
                &pkg,
                &[
                    MasterSplitSpec {
                        start_block_idx: 0,
                        end_block_idx: 2,
                        target_uri: "a.docx".to_owned(),
                    },
                    MasterSplitSpec {
                        start_block_idx: 1,
                        end_block_idx: 3,
                        target_uri: "b.docx".to_owned(),
                    },
                ],
                false
            ),
            Err(StoreError::InvalidArgs(_))
        ));
        // Duplicate target URI (case-insensitive).
        assert!(matches!(
            build_master_document_from_splits(
                &pkg,
                &[
                    MasterSplitSpec {
                        start_block_idx: 0,
                        end_block_idx: 1,
                        target_uri: "Ch1.docx".to_owned(),
                    },
                    MasterSplitSpec {
                        start_block_idx: 1,
                        end_block_idx: 2,
                        target_uri: "ch1.docx".to_owned(),
                    },
                ],
                false
            ),
            Err(StoreError::InvalidArgs(_))
        ));
        // Hostile/invalid target URIs.
        for bad_uri in ["https://example.com/escape.docx", "CON.docx", ""] {
            assert!(
                build_master_document_from_splits(
                    &pkg,
                    &[MasterSplitSpec {
                        start_block_idx: 0,
                        end_block_idx: 1,
                        target_uri: bad_uri.to_owned(),
                    }],
                    false
                )
                .is_err(),
                "expected `{bad_uri}` to be rejected"
            );
        }
        // Exceeding MAX_MASTER_SUBDOCS (64).
        let too_many: Vec<MasterSplitSpec> = (0..=MAX_MASTER_SUBDOCS)
            .map(|i| MasterSplitSpec {
                start_block_idx: i,
                end_block_idx: i + 1,
                target_uri: format!("ch_{i}.docx"),
            })
            .collect();
        assert!(matches!(
            build_master_document_from_splits(&pkg, &too_many, false),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));

        // Already-master package rejected.
        let valid_bundle = build_master_document_from_splits(
            &pkg,
            &[MasterSplitSpec {
                start_block_idx: 0,
                end_block_idx: 3,
                target_uri: "only.docx".to_owned(),
            }],
            false,
        )
        .unwrap();
        assert!(matches!(
            build_master_document_from_splits(
                &valid_bundle.master_package,
                &[MasterSplitSpec {
                    start_block_idx: 0,
                    end_block_idx: 1,
                    target_uri: "x.docx".to_owned(),
                }],
                false
            ),
            Err(StoreError::InvalidArgs(_))
        ));
    }

    #[test]
    fn master_conversion_extract_blocks_balances_comment_ref_only_and_copies_people() {
        use std::collections::BTreeSet;
        use super::extract_blocks_to_subdocument_package;
        use crate::opc::{CONTENT_TYPE_COMMENTS, CONTENT_TYPE_PEOPLE, REL_TYPE_COMMENTS, REL_TYPE_PEOPLE};

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/people.xml" ContentType="{CONTENT_TYPE_PEOPLE}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_PEOPLE}" Target="people.xml"/>
                <Relationship Id="rId4" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
            </Relationships>"#
        );
        // Single paragraph containing only <w:commentReference w:id="5"/> (without Start or End) + <w:moveFromRangeEnd w:id="3"/>.
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:pPr><w:pStyle w:val="Normal"/></w:pPr>
                        <w:moveFromRangeEnd w:id="3"/>
                        <w:r><w:t>RefOnly</w:t><w:commentReference w:id="5"/></w:r>
                    </w:p>
                    <w:sectPr/>
                </w:body>
            </w:document>"#
        );
        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">
                <w:comment w:id="5" w:author="Alice"><w:p w14:paraId="55550001"><w:r><w:t>Root5</w:t></w:r></w:p></w:comment>
            </w:comments>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
        let people = r#"<w15:people xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:person w15:author="Alice"/></w15:people>"#;
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/people.xml".to_owned(), people.as_bytes()),
            ("word/comments.xml".to_owned(), comments.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;

        let body = crate::ops::section::find_body(pkg.main_part()).unwrap();
        let p_id = body.children[0].as_element().unwrap().id;
        let extracted = extract_blocks_to_subdocument_package(&pkg, &[p_id], None, None).unwrap();
        validate_package_invariants(&extracted).unwrap();

        let ex_body = crate::ops::section::find_body(extracted.main_part()).unwrap();
        let ex_para = ex_body.children[0].as_element().unwrap();
        // pPr remains at index 0!
        assert!(ex_para.children[0].as_element().unwrap().is_wml("pPr"));
        assert_eq!(count_elem_name(ex_para, "commentRangeStart"), 1);
        assert_eq!(count_elem_name(ex_para, "commentRangeEnd"), 1);
        assert_eq!(count_elem_name(ex_para, "commentReference"), 1);
        assert_eq!(count_elem_name(ex_para, "moveFromRangeStart"), 1);
        assert_eq!(count_elem_name(ex_para, "moveFromRangeEnd"), 1);
        assert!(extracted.part(&PartId::new("word/people.xml").unwrap()).is_some());
        let ex_settings = extracted.part(&PartId::new("word/settings.xml").unwrap()).unwrap();
        assert_eq!(count_elem_name(&ex_settings.root, "trackRevisions"), 1);
        let ex_cmts = extracted.part(&PartId::new("word/comments.xml").unwrap()).unwrap();
        let ids: BTreeSet<&str> = ex_cmts
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element()?.wml_attr("id"))
            .collect();
        assert_eq!(ids, ["5"].into_iter().collect());
    }
}
