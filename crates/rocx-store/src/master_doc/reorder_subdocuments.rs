use super::{
    Arc, BTreeMap, BTreeSet, ElementMeta, LifecycleSummary, MAX_MASTER_SUBDOCS,
    MAX_SUBDOC_TARGET_LEN, MAX_WALK_DEPTH, MasterSubDocEntry, NamespaceBinding, NodeId,
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart,
    PartId, PathBuf, REL_TYPE_SUBDOCUMENT, StoreError, StoreRejection, StoryScope, TargetMode,
    WmlBuilder, XmlNamespace, add_relationship, ensure_part, find_body, is_valid_xml_text,
    rels_part_for, remove_relationship, replace_element_in_part, serialize_ooxml_part,
    validate_ncname,
};

pub(super) fn map_store_err(err: StoreError) -> StoreRejection {
    match err {
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

pub(super) fn map_rej_to_store_err(rej: StoreRejection) -> StoreError {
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

pub(super) fn push_unique_part(list: &mut Vec<PartId>, part_id: PartId) {
    if !list.contains(&part_id) {
        list.push(part_id);
    }
}

pub(super) fn is_reserved_dos_device(segment: &str) -> bool {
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

pub(super) fn has_disallowed_colon(target_path: &str) -> bool {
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

pub(super) fn starts_with_unc_or_mixed_sep(s: &str) -> bool {
    s.starts_with("\\\\") || s.starts_with("//") || s.starts_with("/\\") || s.starts_with("\\/")
}

pub(super) fn is_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

pub(super) fn extract_uri_scheme(s: &str) -> Option<&str> {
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

pub(super) fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(super) fn percent_decode_utf8(
    input: &str,
    strict_percent: bool,
) -> Result<String, StoreRejection> {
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

pub(super) fn strip_leading_slash_for_windows_drive(path: &str) -> String {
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

pub(super) fn parse_local_file_uri(raw_target: &str) -> Result<String, StoreRejection> {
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

pub(super) fn normalize_path_separators(raw: &str) -> String {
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
        } else if b.is_ascii_alphanumeric() || matches!(b, b'/' | b':' | b'.' | b'-' | b'_' | b'~')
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

pub(super) fn is_subdoc_elem(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::SubDoc || elem.is_wml("subDoc")
}

pub(super) fn collect_body_subdocs<'a>(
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

pub(super) fn subtree_has_subdoc(elem: &OoxmlElement, depth: usize) -> bool {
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

pub(super) fn ensure_part_rels_binding(part: &mut OoxmlPart) {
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

pub(super) fn make_subdoc_element(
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

pub(super) fn body_has_r_conflict(root: &OoxmlElement) -> bool {
    let bindings = root.namespace_bindings();
    !bindings
        .iter()
        .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels)
        && bindings.iter().any(|b| b.prefix == "r")
}

pub(super) fn para_has_non_ppr_content(para: &OoxmlElement) -> bool {
    para.children.iter().any(|c| match c {
        OoxmlNode::Element(ce) => !ce.is_wml("pPr"),
        OoxmlNode::Text(t) => !t.value.trim().is_empty(),
    })
}

pub(super) fn collect_para_subdocs_in_p<'a>(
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

pub(super) fn remove_subdoc_from_elem(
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
