use super::{
    ALLOWED_SAFE_FIELD_KEYWORDS, AppliedOpSummary, Arc, ComplexFieldInsertArgs, ComplexFieldSpan,
    DISALLOWED_FIELD_KEYWORDS, ImpactClass, InlineInsertOptions, MAX_FIELD_ARGS_TOKENS, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlText, PartId,
    PartIndex, StoreRejection, WmlBuilder, ancestor_sdt_lock, clone_subtree_fresh_ids,
    commit_part_to_package, find_element_indexed, find_rpr, has_revision_ancestor,
    insert_inline_nodes_at_offset, is_allowed_formula_instruction, is_paragraph_forms_protected,
    is_rpr, is_run_like, is_valid_xml_text, replace_element_in_part, require_paragraph_editable,
    sanitize_hyperlink_url, subtree_has_locked_sdt, subtree_has_revision_markup,
    validate_inline_plain_text,
};

pub(super) fn scan_quoted_field_arg(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Option<String> {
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

pub(super) fn scan_unquoted_field_arg(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> String {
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

pub(super) fn tokenize_field_args(rest: &str) -> Option<Vec<String>> {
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

pub(super) fn validate_hyperlink_field_args(rest: &str) -> bool {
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

    if keyword == "ADDIN" {
        return super::is_allowed_zotero_addin_instruction(trimmed);
    }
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

pub(super) fn validate_inline_text_value(label: &str, value: &str) -> Result<(), StoreRejection> {
    if !is_valid_xml_text(value) || value.contains(['\n', '\r']) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must be valid XML 1.0 text without line breaks"
        )));
    }
    Ok(())
}

pub(super) fn wml_instr_text_elem(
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

pub(super) fn fld_char_run(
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

pub(super) fn build_result_run(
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

pub(super) fn build_complex_field_runs(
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

pub(super) fn insert_complex_field_at(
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

pub(super) fn extract_fld_simple_rpr(elem: &OoxmlElement) -> Option<&Arc<OoxmlElement>> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| is_run_like(e))
        .find_map(|r| find_rpr(r).map(|(_, p)| p))
}

pub(super) fn find_first_fld_char_in_run(run: &OoxmlElement) -> Option<(usize, NodeId, &str)> {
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

pub(super) fn scan_run_for_field_span(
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

pub(super) fn expand_single_run_complex_field(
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

pub(super) fn normalize_field_runs_if_packed(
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

pub(super) fn find_complex_field_span(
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

fn strip_wml_dirty_attr(elem: &mut OoxmlElement) {
    elem.attributes = elem
        .attributes
        .iter()
        .filter(|a| {
            !(a.namespace == crate::namespaces::XmlNamespace::Wml
                && a.local_name.as_ref() == "dirty")
        })
        .cloned()
        .collect();
}

fn clear_begin_fld_char_dirty(node: &OoxmlNode, begin_fc_id: NodeId) -> OoxmlNode {
    let Some(run) = node.as_element() else {
        return node.clone();
    };
    let mut updated_children = Vec::with_capacity(run.children.len());
    let mut changed = false;
    for ch in &run.children {
        if let Some(el) = ch.as_element()
            && el.kind == NodeKind::FldChar
            && (el.id == begin_fc_id || el.wml_attr("fldCharType") == Some("begin"))
            && el.wml_attr("dirty").is_some()
        {
            let mut cleaned = (**el).clone();
            strip_wml_dirty_attr(&mut cleaned);
            updated_children.push(OoxmlNode::Element(Arc::new(cleaned)));
            changed = true;
        } else {
            updated_children.push(ch.clone());
        }
    }
    if changed {
        OoxmlNode::Element(run.with_children(updated_children))
    } else {
        node.clone()
    }
}

pub(super) fn replace_complex_field_result_in_children(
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
    for (idx, node) in normalized[..=prefix_end].iter().enumerate() {
        if idx == span.begin_run_idx {
            out.push(clear_begin_fld_char_dirty(node, begin_fc_id));
        } else {
            out.push(node.clone());
        }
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

pub(super) fn resolve_complex_field_container(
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

pub(super) fn apply_set_field_result(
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
        let mut updated = target.with_children(next_children);
        strip_wml_dirty_attr(Arc::make_mut(&mut updated));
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
