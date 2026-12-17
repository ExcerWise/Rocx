use super::{
    BTreeSet, BibSource, BibliographyStore, BodyParaScan, CommandError, ConcordanceRule,
    DocumentLayout, DocumentProtectionEdit, EditorSession, EngineError, FieldKind, IndexEntrySpec,
    MAX_CONCORDANCE_BYTES, MAX_CONCORDANCE_ENTRIES, NodeId, NodeKind, OoxmlElement, OoxmlNode,
    OoxmlPart, PartUpdateTarget, Reverse, StoreRejection, StoryScope, TransactionOptions,
    TreeDocOp, Value, XmlNamespace, append_text_children, build_alphabetical_index_entries,
    ensure_selection_editable, format_bibliography_entry, format_index_paragraphs,
    is_bibliography_sdt_updatable, is_index_sdt_updatable, is_inline_unit_atom,
    is_paragraph_forms_protected, is_xml_safe, json, obj_or_empty, paragraph_has_revision_markup,
    paragraph_touches_revision_span, parse_field_instruction, parse_index_spec,
    project_final_paragraph_text, read_bounded_file, read_document_protection, reject_unknown_keys,
    req_str, resolve_read_str, sort_bibliography_sources,
};

pub(super) fn decode_concordance_level(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && matches!(next, ':' | '"' | '\\')
        {
            chars.next();
            out.push(next);
            continue;
        }
        out.push(c);
    }
    out
}

pub(super) fn split_concordance_entry(raw: &str) -> Result<(String, Option<String>), CommandError> {
    let mut split_byte = None;
    let mut escaped = false;
    for (idx, ch) in raw.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == ':' {
            split_byte = Some(idx);
            break;
        }
    }
    let (main_raw, sub_raw) = match split_byte {
        Some(pos) => (&raw[..pos], Some(&raw[pos + 1..])),
        None => (raw, None),
    };
    let main = decode_concordance_level(main_raw).trim().to_owned();
    let sub = sub_raw
        .map(decode_concordance_level)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if main.is_empty() || !is_xml_safe(&main) || main.contains(['\n', '\r']) {
        return Err(CommandError::BadRequest(
            "concordance entry contains invalid characters or empty main term".to_owned(),
        ));
    }
    if let Some(ref s) = sub
        && (!is_xml_safe(s) || s.contains(['\n', '\r']))
    {
        return Err(CommandError::BadRequest(
            "concordance subentry contains invalid characters".to_owned(),
        ));
    }
    Ok((main, sub))
}

pub(super) fn parse_concordance_rules(text: &str) -> Result<Vec<ConcordanceRule>, CommandError> {
    let clean = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut rules = Vec::new();
    for (idx, line) in clean.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((raw_term, raw_entry)) = line.split_once('\t') else {
            return Err(CommandError::BadRequest(format!(
                "concordance line {} is missing tab delimiter",
                idx + 1
            )));
        };
        let term = raw_term.trim();
        let entry = raw_entry.trim();
        if term.is_empty() || entry.is_empty() {
            return Err(CommandError::BadRequest(format!(
                "concordance line {} has empty search term or index entry",
                idx + 1
            )));
        }
        if rules.len() >= MAX_CONCORDANCE_ENTRIES {
            return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                format!("concordance rules exceed limit of {MAX_CONCORDANCE_ENTRIES}"),
            )));
        }
        let (main_entry, sub_entry) = split_concordance_entry(entry)?;
        rules.push(ConcordanceRule {
            search_term: term.to_owned(),
            spec: IndexEntrySpec {
                main_entry,
                sub_entry,
                cross_ref: None,
                range_bookmark: None,
                bold: false,
                italic: false,
            },
        });
    }
    Ok(rules)
}

pub(super) fn is_skipped_body_sdt(sdt: &OoxmlElement) -> bool {
    sdt_has_gallery_in(
        sdt,
        &[
            "Table of Contents",
            "Table of Figures",
            "Index",
            "Bibliography",
            "Bibliographies",
        ],
    ) || extract_sdt_field_instruction_by_kw(sdt, "TOC").is_some()
        || extract_sdt_field_instruction_by_kw(sdt, "INDEX").is_some()
        || extract_sdt_field_instruction_by_kw(sdt, "BIBLIOGRAPHY").is_some()
        || super::super::sdt_content_is_locked(sdt)
}

pub(super) fn collect_editable_body_paragraphs<'a>(
    elem: &'a OoxmlElement,
    out: &mut Vec<&'a OoxmlElement>,
) {
    if (elem.kind == NodeKind::ContentControl || elem.is_wml("sdt")) && is_skipped_body_sdt(elem) {
        return;
    }
    if elem.is_wml("del")
        || elem.is_wml("moveFrom")
        || matches!(
            elem.kind,
            NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
        )
    {
        return;
    }
    if elem.kind == NodeKind::Paragraph {
        out.push(elem);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_editable_body_paragraphs(ce, out);
        }
    }
}

pub(super) fn body_para_in_toc_or_index_span(paras: &[&OoxmlElement]) -> Vec<bool> {
    let mut skip = vec![false; paras.len()];
    let mut stack: Vec<(usize, String, bool)> = Vec::new();
    for (p_idx, para) in paras.iter().enumerate() {
        scan_para_field_spans(para, p_idx, &mut stack, &mut skip);
    }
    skip
}

pub(super) fn scan_para_field_spans(
    elem: &OoxmlElement,
    p_idx: usize,
    stack: &mut Vec<(usize, String, bool)>,
    skip: &mut [bool],
) {
    if elem.kind == NodeKind::FldChar {
        match elem.wml_attr("fldCharType") {
            Some("begin") => stack.push((p_idx, String::new(), false)),
            Some("separate") => {
                if let Some(top) = stack.last_mut() {
                    top.2 = true;
                }
            }
            Some("end") => {
                if let Some((start_idx, instr, _)) = stack.pop()
                    && matches!(
                        parse_field_instruction(&instr),
                        FieldKind::Toc(_) | FieldKind::Index(_)
                    )
                {
                    for flag in &mut skip[start_idx..=p_idx] {
                        *flag = true;
                    }
                }
            }
            _ => {}
        }
        return;
    }
    if elem.kind == NodeKind::InstrText
        && let Some(top) = stack.last_mut()
        && !top.2
    {
        append_text_children(elem, &mut top.1);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            scan_para_field_spans(ce, p_idx, stack, skip);
        }
    }
}

pub(super) fn elem_is_run_vanish(run: &OoxmlElement) -> bool {
    run.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::RunProperties || e.is_wml("rPr"))
        .is_some_and(|rpr| {
            rpr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|p| {
                    p.is_wml("vanish") && !matches!(p.wml_attr("val"), Some("0" | "false" | "off"))
                })
        })
}

pub(super) fn elem_has_rpr_change(run: &OoxmlElement) -> bool {
    run.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::RunProperties || e.is_wml("rPr"))
        .is_some_and(|rpr| {
            rpr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|p| {
                    p.is_wml("rPrChange")
                        || p.is_wml("ins")
                        || p.is_wml("del")
                        || p.kind.is_content_revision_kind()
                })
        })
}

pub(super) fn is_scan_skipped_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::DeletedText
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "del" | "moveFrom" | "delText" | "delInstrText"
            ))
}

pub(super) fn is_scan_recursable_container(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Run
            | NodeKind::RevisionInsert
            | NodeKind::RevisionMoveTo
            | NodeKind::Hyperlink
            | NodeKind::ContentControl
    ) || elem.is_wml("sdt")
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "r" | "ins" | "moveTo" | "smartTag" | "dir" | "bdo" | "customXml"
            ))
}

pub(super) fn is_scan_protected_container(elem: &OoxmlElement) -> bool {
    let is_run = elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r"));
    elem.kind == NodeKind::Hyperlink
        || matches!(
            elem.kind,
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
        )
        || (elem.namespace == XmlNamespace::Wml
            && matches!(elem.local_name.as_ref(), "ins" | "moveTo"))
        || (is_run && (elem_is_run_vanish(elem) || elem_has_rpr_change(elem)))
        || ((elem.kind == NodeKind::ContentControl || elem.is_wml("sdt"))
            && super::super::sdt_content_is_locked(elem))
}

pub(super) fn scan_body_para_nodes(nodes: &[OoxmlNode], protected: bool, st: &mut BodyParaScan) {
    for node in nodes {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if is_scan_skipped_elem(ce) {
            continue;
        }
        if ce.kind == NodeKind::FldSimple {
            if let Some(ins) = ce.wml_attr("instr") {
                st.record_xe_instr(st.utf16_cursor, ins);
            }
            st.break_chunk = true;
            scan_body_para_nodes(&ce.children, true, st);
            st.break_chunk = true;
            continue;
        }
        if ce.kind == NodeKind::FldChar || (ce.kind == NodeKind::Generic && ce.is_wml("fldChar")) {
            match ce.wml_attr("fldCharType") {
                Some("begin") => {
                    st.field_depth += 1;
                    if st.field_depth == 1 {
                        st.active_xe_start = st.utf16_cursor;
                        st.active_xe_instr.clear();
                        st.in_instr = true;
                    }
                }
                Some("separate") if st.field_depth == 1 => st.in_instr = false,
                Some("end") => {
                    if st.field_depth == 1 {
                        let instr = std::mem::take(&mut st.active_xe_instr);
                        st.record_xe_instr(st.active_xe_start, &instr);
                        st.in_instr = false;
                    }
                    st.field_depth = st.field_depth.saturating_sub(1);
                }
                _ => {}
            }
            st.break_chunk = true;
            continue;
        }
        if ce.kind == NodeKind::InstrText
            || (ce.kind == NodeKind::Generic && ce.is_wml("instrText"))
        {
            if st.field_depth == 1 && st.in_instr {
                append_text_children(ce, &mut st.active_xe_instr);
            }
            continue;
        }
        if ce.kind == NodeKind::Text {
            let mut txt = String::new();
            append_text_children(ce, &mut txt);
            if !protected && st.field_depth == 0 {
                st.push_visible_text(&txt);
            } else {
                st.break_chunk = true;
                st.utf16_cursor += txt.encode_utf16().count();
            }
            continue;
        }
        if is_inline_unit_atom(ce) {
            st.break_chunk = true;
            st.utf16_cursor += 1;
            continue;
        }
        if !is_scan_recursable_container(ce) {
            st.break_chunk = true;
            continue;
        }
        let child_protected = protected || is_scan_protected_container(ce);
        if child_protected {
            st.break_chunk = true;
        }
        let children = if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
            ce.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
                .map_or(&[][..], |c| &c.children)
        } else {
            &ce.children
        };
        scan_body_para_nodes(children, child_protected, st);
        if child_protected {
            st.break_chunk = true;
        }
    }
}

pub(super) fn collect_para_xe_matches(
    p_idx: usize,
    para: &OoxmlElement,
    rules: &[ConcordanceRule],
    matches: &mut Vec<(usize, NodeId, usize, usize, IndexEntrySpec)>,
) {
    let mut scan = BodyParaScan::new();
    scan_body_para_nodes(&para.children, false, &mut scan);
    let has_revisions = paragraph_has_revision_markup(para);
    let mut seen_here: BTreeSet<(usize, String, Option<String>)> = BTreeSet::new();
    for chunk in &scan.chunks {
        let bounds = crate::search::word_boundaries(&chunk.text);
        for (r_idx, rule) in rules.iter().enumerate() {
            let mut cursor = 0usize;
            while let Some(rel) = chunk.text[cursor..].find(&rule.search_term) {
                let s = cursor + rel;
                let e = s + rule.search_term.len();
                if crate::search::is_boundary(&bounds, s) && crate::search::is_boundary(&bounds, e)
                {
                    let end_u16 = chunk.utf16_start + chunk.byte_to_utf16[e];
                    let key = (
                        end_u16,
                        rule.spec.main_entry.to_lowercase(),
                        rule.spec.sub_entry.as_ref().map(|x| x.to_lowercase()),
                    );
                    let already_marked = scan
                        .existing_xe
                        .get(&end_u16)
                        .is_some_and(|set| set.contains(&(key.1.clone(), key.2.clone())));
                    let touches_revision =
                        has_revisions && paragraph_touches_revision_span(para, end_u16, end_u16);
                    if !already_marked && !touches_revision && seen_here.insert(key) {
                        matches.push((p_idx, para.id, end_u16, r_idx, rule.spec.clone()));
                    }
                    cursor = e;
                } else {
                    cursor = chunk.text[s..]
                        .chars()
                        .next()
                        .map_or(chunk.text.len(), |c| s + c.len_utf8());
                }
            }
        }
    }
}

pub(super) fn collect_body_xe_ops_for_rules(
    part: &OoxmlPart,
    rules: &[ConcordanceRule],
) -> Vec<TreeDocOp> {
    if rules.is_empty() {
        return Vec::new();
    }
    let mut body_paras = Vec::new();
    collect_editable_body_paragraphs(&part.root, &mut body_paras);
    let skip_flags = body_para_in_toc_or_index_span(&body_paras);

    let mut matches: Vec<(usize, NodeId, usize, usize, IndexEntrySpec)> = Vec::new();
    for (p_idx, para) in body_paras.into_iter().enumerate() {
        if skip_flags[p_idx] {
            continue;
        }
        collect_para_xe_matches(p_idx, para, rules, &mut matches);
    }

    matches.sort_by_key(|(p_idx, _, offset, r_idx, _)| (*p_idx, Reverse(*offset), *r_idx));
    matches
        .into_iter()
        .map(
            |(_, paragraph_id, offset, _, spec)| TreeDocOp::InsertXeEntry {
                paragraph_id,
                offset,
                spec,
            },
        )
        .collect()
}

pub(super) fn exec_index_apply_concordance(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["path"])?;
    ensure_selection_editable(session)?;
    let prot = read_document_protection(session.package());
    if prot.enforced
        && matches!(
            prot.edit,
            DocumentProtectionEdit::ReadOnly | DocumentProtectionEdit::Comments
        )
    {
        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
    }

    let raw_path = req_str(map, "path")?;
    if raw_path.trim().is_empty() {
        return Err(CommandError::BadRequest(
            "concordance `path` cannot be empty".to_owned(),
        ));
    }
    let resolved = resolve_read_str(session, raw_path)?;
    let bytes = read_bounded_file(&resolved, MAX_CONCORDANCE_BYTES)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        CommandError::BadRequest("concordance file must be valid UTF-8 text".to_owned())
    })?;
    let rules = parse_concordance_rules(text)?;

    let ops = collect_body_xe_ops_for_rules(session.package().main_part(), &rules);
    let marked_count = ops.len();
    if marked_count > 0 {
        session.transact_story(StoryScope::Body, ops, TransactionOptions::interactive())?;
    }
    Ok((
        marked_count > 0,
        json!({
            "ruleCount": rules.len(),
            "markedCount": marked_count,
        }),
    ))
}

pub(super) fn table_has_formula_field(tbl: &OoxmlElement) -> bool {
    if tbl.kind == NodeKind::FldSimple
        && tbl
            .wml_attr("instr")
            .is_some_and(|i| i.trim_start().starts_with('='))
    {
        return true;
    }
    if tbl.kind == NodeKind::InstrText
        && tbl
            .children
            .iter()
            .filter_map(OoxmlNode::as_text)
            .any(|t| t.value.trim_start().starts_with('='))
    {
        return true;
    }
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| table_has_formula_field(c))
}

pub(super) fn extract_sdt_field_instruction_by_kw(
    sdt: &OoxmlElement,
    kw_upper: &str,
) -> Option<String> {
    let content = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlContent || e.is_wml("sdtContent"))?;
    let mut stack = vec![content];
    let mut instr_buf = String::new();
    let mut collecting = false;
    while let Some(el) = stack.pop() {
        if el.kind == NodeKind::FldSimple
            && let Some(ins) = el.wml_attr("instr")
            && ins
                .split_whitespace()
                .next()
                .is_some_and(|kw| kw.eq_ignore_ascii_case(kw_upper))
        {
            return Some(ins.to_owned());
        }
        if el.kind == NodeKind::FldChar {
            match el.wml_attr("fldCharType") {
                Some("begin") => collecting = true,
                Some("separate") | Some("end") if collecting && !instr_buf.is_empty() => {
                    if instr_buf
                        .split_whitespace()
                        .next()
                        .is_some_and(|kw| kw.eq_ignore_ascii_case(kw_upper))
                    {
                        return Some(instr_buf);
                    }
                    instr_buf.clear();
                    collecting = false;
                }
                _ => {}
            }
        } else if collecting && el.kind == NodeKind::InstrText {
            for ch in &el.children {
                if let Some(t) = ch.as_text() {
                    instr_buf.push_str(&t.value);
                }
            }
        }
        for ch in el.children.iter().rev() {
            if let Some(ce) = ch.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

pub(super) fn extract_sdt_toc_instruction(sdt: &OoxmlElement) -> Option<String> {
    extract_sdt_field_instruction_by_kw(sdt, "TOC")
}

pub(super) fn sdt_has_gallery_in(sdt: &OoxmlElement, galleries: &[&str]) -> bool {
    let Some(pr) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlProperties || e.is_wml("sdtPr"))
    else {
        return false;
    };
    pr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| {
            c.is_wml("docPartObj")
                && c.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|g| {
                        g.is_wml("docPartGallery")
                            && g.wml_attr("val").is_some_and(|v| galleries.contains(&v))
                    })
        })
}

pub(super) fn is_index_sdt_elem(sdt: &OoxmlElement) -> bool {
    (sdt.kind == NodeKind::ContentControl || sdt.is_wml("sdt"))
        && (sdt_has_gallery_in(sdt, &["Index"])
            || extract_sdt_field_instruction_by_kw(sdt, "INDEX").is_some())
}

pub(super) fn current_sdt_index_paragraphs(sdt: &OoxmlElement) -> Vec<(String, String)> {
    let Some(content) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlContent || e.is_wml("sdtContent"))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ch in &content.children {
        let Some(p) = ch.as_element().filter(|e| e.kind == NodeKind::Paragraph) else {
            continue;
        };
        let style_id = p
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::ParagraphProperties || e.is_wml("pPr"))
            .and_then(|ppr| {
                ppr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("pStyle"))
                    .and_then(|c| c.wml_attr("val"))
            })
            .unwrap_or("")
            .to_owned();
        let text = project_final_paragraph_text(p);
        if style_id.is_empty() && text.is_empty() {
            continue;
        }
        out.push((style_id, text));
    }
    out
}

pub(super) fn collect_index_sdt_ops(
    target: &PartUpdateTarget<'_>,
    layout: &DocumentLayout,
    ops: &mut Vec<TreeDocOp>,
    covered_sdts: &mut BTreeSet<NodeId>,
) {
    let mut stack = vec![&target.part.root];
    while let Some(el) = stack.pop() {
        if is_index_sdt_elem(el) {
            covered_sdts.insert(el.id);
            if is_index_sdt_updatable(target.pkg, target.part_id, target.index, el.id) {
                let instr = extract_sdt_field_instruction_by_kw(el, "INDEX")
                    .unwrap_or_else(|| r#"INDEX \c "2" \h "A""#.to_owned());
                let spec = parse_index_spec(&instr).unwrap_or_default();
                let groups = build_alphabetical_index_entries(
                    &layout.index_entries,
                    &spec,
                    &layout.bookmarks,
                );
                let paragraphs = format_index_paragraphs(&groups, &spec);
                let existing = current_sdt_index_paragraphs(el);
                let same = existing.len() == paragraphs.len()
                    && existing
                        .iter()
                        .zip(&paragraphs)
                        .all(|((es, et), p)| es == &p.style_id && et == &p.text);
                if !same {
                    ops.push(TreeDocOp::ReplaceIndexResult {
                        index_id: el.id,
                        paragraphs,
                    });
                }
            }
            continue;
        }
        for ch in el.children.iter().rev() {
            if let Some(ce) = ch.as_element() {
                stack.push(ce);
            }
        }
    }
}

pub(super) fn is_bibliography_sdt_elem(sdt: &OoxmlElement) -> bool {
    (sdt.kind == NodeKind::ContentControl || sdt.is_wml("sdt"))
        && (sdt_has_gallery_in(sdt, &["Bibliography", "Bibliographies"])
            || extract_sdt_field_instruction_by_kw(sdt, "BIBLIOGRAPHY").is_some())
}

pub(super) fn current_sdt_bibliography_entries(sdt: &OoxmlElement) -> Vec<String> {
    let Some(content) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlContent || e.is_wml("sdtContent"))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ch in &content.children {
        let Some(p) = ch.as_element().filter(|e| e.kind == NodeKind::Paragraph) else {
            continue;
        };
        let is_heading = p
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::ParagraphProperties || e.is_wml("pPr"))
            .and_then(|ppr| {
                ppr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("pStyle"))
                    .and_then(|c| c.wml_attr("val"))
            })
            .is_some_and(|val| val == "BibliographyHeading");
        if is_heading {
            continue;
        }
        let text = project_final_paragraph_text(p);
        if !text.is_empty() {
            out.push(text);
        }
    }
    out
}

pub(super) fn format_bibliography_entries_from_store(
    bib: &BibliographyStore,
    cited_tags: &[String],
) -> Vec<String> {
    let refs: Vec<&BibSource> = bib.sources.values().collect();
    sort_bibliography_sources(&refs, bib.selected_style, cited_tags)
        .into_iter()
        .map(|(ieee_idx, source)| format_bibliography_entry(source, bib.selected_style, ieee_idx))
        .collect()
}

pub(super) fn collect_bibliography_sdt_ops(
    target: &PartUpdateTarget<'_>,
    bib: &BibliographyStore,
    cited_tags: &[String],
    ops: &mut Vec<TreeDocOp>,
    covered_sdts: &mut BTreeSet<NodeId>,
) {
    let entries = format_bibliography_entries_from_store(bib, cited_tags);
    let mut stack = vec![&target.part.root];
    while let Some(el) = stack.pop() {
        if is_bibliography_sdt_elem(el) {
            covered_sdts.insert(el.id);
            if is_bibliography_sdt_updatable(target.part, target.index, el.id)
                && !is_paragraph_forms_protected(target.pkg, target.part_id, target.index, el.id)
            {
                let existing = current_sdt_bibliography_entries(el);
                if existing != entries {
                    ops.push(TreeDocOp::ReplaceBibliographyResult {
                        bibliography_id: el.id,
                        entries: entries.clone(),
                    });
                }
            }
            continue;
        }
        for ch in el.children.iter().rev() {
            if let Some(ce) = ch.as_element() {
                stack.push(ce);
            }
        }
    }
}
