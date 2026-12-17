use super::{
    AddressBlockArgs, Arc, BatchRecordCtx, CondPart, CondToken, GreetingLineArgs, InstrPiece,
    MAX_FIELD_ARGS, MAX_INSTR_LEN, MAX_MAIL_MERGE_XML_DEPTH, MailMergeError, MergeFieldArgs,
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlText, WmlBuilder,
    XmlNamespace, apply_store_switches_to_text, assemble_address_block, assemble_greeting_line,
    eval_mail_merge_compare, format_merge_field_with_affixes, is_valid_compare_op,
    parse_store_general_switches, resolve_merge_field_in_record, split_embedded_compare_op,
    wml_attr_val,
};

pub(super) fn resolve_instr_pieces(pieces: &[InstrPiece], ctx: &mut BatchRecordCtx<'_>) -> String {
    let mut out = String::new();
    for piece in pieces {
        match piece {
            InstrPiece::Text(t) => out.push_str(t),
            InstrPiece::NestedSpan(sub) => {
                if let Some(sub_instr) = extract_complex_field_instr_text(sub)
                    && let Some(val) = evaluate_batch_field_instr(&sub_instr, ctx)
                {
                    out.push_str(&val);
                }
            }
        }
        if out.len() >= MAX_INSTR_LEN {
            break;
        }
    }
    out
}

pub(super) fn span_contains_mail_merge_field(span: &[OoxmlNode], depth: usize) -> bool {
    if depth >= MAX_MAIL_MERGE_XML_DEPTH {
        return false;
    }
    if let Some(sub_instr) = extract_complex_field_instr_text(span)
        && is_mail_merge_field_instr(&sub_instr)
    {
        return true;
    }
    let mut idx = 1usize;
    while idx < span.len() {
        let Some(el) = span[idx].as_element() else {
            idx += 1;
            continue;
        };
        if (el.is_wml("r") || el.kind == NodeKind::Run)
            && find_fld_char_type(el) == Some("begin")
            && let Some(nested_end) = find_matching_fld_end(span, idx)
        {
            if span_contains_mail_merge_field(&span[idx..=nested_end], depth + 1) {
                return true;
            }
            idx = nested_end + 1;
            continue;
        }
        if el.is_wml("fldSimple")
            && let Some(sub_instr) = wml_attr_val(el, "instr")
            && is_mail_merge_field_instr(sub_instr)
        {
            return true;
        }
        idx += 1;
    }
    false
}

pub(super) fn evaluate_conditional_with_nested(
    kw: &str,
    pieces: &[InstrPiece],
    ctx: &mut BatchRecordCtx<'_>,
) -> Result<Option<String>, MailMergeError> {
    let tokens = tokenize_cond_pieces(pieces)?;
    // Skip leading keyword token ("IF" / "NEXTIF" / "SKIPIF") and gather general switches.
    let mut pos = Vec::new();
    let mut switch_args = Vec::new();
    let mut idx = 1usize;
    while idx < tokens.len() {
        let tok = &tokens[idx];
        if !tok.was_quoted
            && tok.parts.len() == 1
            && let CondPart::Lit(ref s) = tok.parts[0]
            && s.starts_with('\\')
        {
            let lower = s.to_ascii_lowercase();
            switch_args.push(s.clone());
            if matches!(lower.as_str(), "\\*" | "\\#" | "\\@") {
                if let Some(arg_tok) = tokens.get(idx + 1) {
                    switch_args.push(eval_cond_token(arg_tok, ctx));
                }
                idx += 2;
            } else {
                idx += 1;
            }
            continue;
        }
        pos.push(tok);
        idx += 1;
    }
    let Some((cond, branch_start)) = eval_cond_with_getter(pos.len(), |i| {
        let tok = pos.get(i)?;
        Some((eval_cond_token(tok, ctx), tok.was_quoted))
    }) else {
        return Ok(None);
    };
    match kw {
        "SKIPIF" => {
            if cond {
                ctx.runtime.skipped = true;
            }
            Ok(Some(String::new()))
        }
        "NEXTIF" => {
            if cond {
                ctx.runtime.record_offset = ctx.runtime.record_offset.saturating_add(1);
            }
            Ok(Some(String::new()))
        }
        "IF" => {
            let chosen = if cond {
                pos.get(branch_start)
            } else {
                pos.get(branch_start + 1)
            };
            let raw = chosen.map_or_else(String::new, |t| eval_cond_token(t, ctx));
            let switches = parse_store_general_switches(&switch_args);
            Ok(Some(apply_store_switches_to_text(raw, &switches, true)))
        }
        _ => Ok(None),
    }
}

pub(super) fn eval_cond_with_getter(
    len: usize,
    mut get_tok: impl FnMut(usize) -> Option<(String, bool)>,
) -> Option<(bool, usize)> {
    if len == 0 {
        return None;
    }
    let (expr1, quoted1) = get_tok(0)?;
    if !quoted1 && let Some((lhs, emb_op, rhs)) = split_embedded_compare_op(&expr1) {
        if !rhs.is_empty() {
            return eval_mail_merge_compare(&lhs, &emb_op, &rhs).map(|c| (c, 1));
        }
        let (op_or_rhs, _) = get_tok(1)?;
        return eval_mail_merge_compare(&lhs, &emb_op, &op_or_rhs).map(|c| (c, 2));
    }
    let (op_tok, quoted_op) = get_tok(1)?;
    let op_trim = op_tok.trim();
    if is_valid_compare_op(op_trim) {
        let (expr2, _) = get_tok(2)?;
        return eval_mail_merge_compare(&expr1, op_trim, &expr2).map(|c| (c, 3));
    }
    if !quoted_op
        && let Some((lhs2, emb_op2, rhs2)) = split_embedded_compare_op(op_trim)
        && lhs2.is_empty()
        && !rhs2.is_empty()
    {
        return eval_mail_merge_compare(&expr1, &emb_op2, &rhs2).map(|c| (c, 2));
    }
    None
}

pub(super) fn tokenize_cond_pieces<'a>(
    pieces: &'a [InstrPiece],
) -> Result<Vec<CondToken<'a>>, MailMergeError> {
    let mut out = Vec::new();
    let mut cur_parts: Vec<CondPart<'a>> = Vec::new();
    let mut buf = String::new();
    let mut in_quotes = false;
    for piece in pieces {
        if out.len() >= MAX_FIELD_ARGS {
            break;
        }
        match piece {
            InstrPiece::Text(t) => {
                let mut chars = t.chars().peekable();
                while let Some(ch) = chars.next() {
                    if in_quotes {
                        if ch == '"' {
                            if !buf.is_empty() {
                                cur_parts.push(CondPart::Lit(std::mem::take(&mut buf)));
                            }
                            out.push(CondToken {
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
                            if !buf.is_empty() {
                                cur_parts.push(CondPart::Lit(std::mem::take(&mut buf)));
                            }
                            out.push(CondToken {
                                parts: std::mem::take(&mut cur_parts),
                                was_quoted: false,
                            });
                        }
                    } else if ch == '"' {
                        if !buf.is_empty() || !cur_parts.is_empty() {
                            if !buf.is_empty() {
                                cur_parts.push(CondPart::Lit(std::mem::take(&mut buf)));
                            }
                            out.push(CondToken {
                                parts: std::mem::take(&mut cur_parts),
                                was_quoted: false,
                            });
                        }
                        in_quotes = true;
                    } else {
                        buf.push(ch);
                    }
                }
            }
            InstrPiece::NestedSpan(sub) => {
                if !buf.is_empty() {
                    cur_parts.push(CondPart::Lit(std::mem::take(&mut buf)));
                }
                cur_parts.push(CondPart::Nested(sub));
            }
        }
    }
    if !buf.is_empty() || !cur_parts.is_empty() {
        if !buf.is_empty() {
            cur_parts.push(CondPart::Lit(buf));
        }
        out.push(CondToken {
            parts: cur_parts,
            was_quoted: false,
        });
    }
    Ok(out)
}

pub(super) fn eval_cond_token(tok: &CondToken<'_>, ctx: &mut BatchRecordCtx<'_>) -> String {
    let mut out = String::new();
    for part in &tok.parts {
        match part {
            CondPart::Lit(s) => out.push_str(s),
            CondPart::Nested(sub) => {
                if let Some(sub_instr) = extract_complex_field_instr_text(sub)
                    && let Some(val) = evaluate_batch_field_instr(&sub_instr, ctx)
                {
                    out.push_str(&val);
                }
            }
        }
    }
    out
}

pub(super) fn extract_complex_field_instr_text(span: &[OoxmlNode]) -> Option<String> {
    let mut out = String::new();
    let mut depth = 0usize;
    for node in span {
        let Some(el) = node.as_element() else {
            continue;
        };
        if let Some(fc) = find_fld_char_type(el) {
            match fc {
                "begin" => {
                    depth += 1;
                    continue;
                }
                "separate" if depth == 1 => break,
                "end" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
        for child in el.children.iter().filter_map(OoxmlNode::as_element) {
            if child.is_wml("instrText") {
                out.push_str(&collect_element_text(child));
            }
        }
    }
    (!out.trim().is_empty()).then_some(out)
}

pub(super) fn is_mail_merge_keyword(upper_kw: &str) -> bool {
    matches!(
        upper_kw,
        "MERGEFIELD"
            | "NEXT"
            | "NEXTIF"
            | "SKIPIF"
            | "MERGEREC"
            | "MERGESEQ"
            | "ADDRESSBLOCK"
            | "GREETINGLINE"
    )
}

pub(super) fn is_mail_merge_field_instr(instr: &str) -> bool {
    let kw = instr
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    is_mail_merge_keyword(&kw)
}

pub(super) fn extract_cond_positional_tokens(tokens: &[(String, bool)]) -> Vec<(String, bool)> {
    let mut pos = Vec::new();
    let mut idx = 0usize;
    while idx < tokens.len() {
        let (tok, was_quoted) = &tokens[idx];
        if !*was_quoted && tok.starts_with('\\') {
            idx += if matches!(tok.to_ascii_lowercase().as_str(), "\\*" | "\\#" | "\\@") {
                2
            } else {
                1
            };
            continue;
        }
        pos.push((tok.clone(), *was_quoted));
        idx += 1;
    }
    pos
}

pub(super) fn evaluate_batch_field_instr(
    instr: &str,
    ctx: &mut BatchRecordCtx<'_>,
) -> Option<String> {
    let trimmed = instr.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_INSTR_LEN {
        return None;
    }
    let raw_tokens = tokenize_simple_args_with_quotes(trimmed)?;
    let kw = raw_tokens.first()?.0.to_ascii_uppercase();
    let arg_pairs = &raw_tokens[1..];
    let args: Vec<String> = arg_pairs.iter().map(|(s, _)| s.clone()).collect();
    let switches = parse_store_general_switches(&args);
    match kw.as_str() {
        "MERGEFIELD" => {
            let parsed = parse_mergefield_args(&args)?;
            let val = ctx
                .current_record()
                .and_then(|rec| {
                    resolve_merge_field_in_record(
                        &rec,
                        ctx.field_map,
                        &parsed.field_name,
                        parsed.mapped,
                    )
                })
                .unwrap_or_default();
            let formatted = apply_store_switches_to_text(val, &switches, true);
            Some(format_merge_field_with_affixes(
                &formatted,
                parsed.before.as_deref(),
                parsed.after.as_deref(),
                parsed.vertical_formatting,
            ))
        }
        "MERGEREC" => Some(apply_store_switches_to_text(
            ctx.current_record_number().to_string(),
            &switches,
            true,
        )),
        "MERGESEQ" => Some(apply_store_switches_to_text(
            ctx.merge_seq.to_string(),
            &switches,
            true,
        )),
        "NEXT" => {
            ctx.runtime.record_offset = ctx.runtime.record_offset.saturating_add(1);
            Some(String::new())
        }
        "NEXTIF" => {
            let pos = extract_cond_positional_tokens(arg_pairs);
            if let Some((true, _)) = eval_cond_with_getter(pos.len(), |i| pos.get(i).cloned()) {
                ctx.runtime.record_offset = ctx.runtime.record_offset.saturating_add(1);
            }
            Some(String::new())
        }
        "SKIPIF" => {
            let pos = extract_cond_positional_tokens(arg_pairs);
            if let Some((true, _)) = eval_cond_with_getter(pos.len(), |i| pos.get(i).cloned()) {
                ctx.runtime.skipped = true;
            }
            Some(String::new())
        }
        "ADDRESSBLOCK" => {
            let parsed = parse_address_block_args(&args);
            let rec = ctx.current_record().unwrap_or_default();
            let raw = assemble_address_block(&rec, ctx.field_map, &parsed);
            Some(apply_store_switches_to_text(raw, &switches, false))
        }
        "GREETINGLINE" => {
            let parsed = parse_greeting_line_args(&args);
            let rec = ctx.current_record().unwrap_or_default();
            let raw = assemble_greeting_line(&rec, ctx.field_map, &parsed);
            Some(apply_store_switches_to_text(raw, &switches, false))
        }
        _ => None,
    }
}

/// Parses `MERGEFIELD` instruction arguments (`fieldName [\b "..."] [\f "..."] [\m] [\v]`).
#[must_use]
pub fn parse_mergefield_args(args: &[String]) -> Option<MergeFieldArgs> {
    let mut out = MergeFieldArgs::default();
    let mut i = 0usize;
    while i < args.len() {
        let tok = &args[i];
        match tok.to_ascii_lowercase().as_str() {
            "\\b" => {
                out.before = args.get(i + 1).cloned();
                i += 2;
            }
            "\\f" => {
                out.after = args.get(i + 1).cloned();
                i += 2;
            }
            "\\m" => {
                out.mapped = true;
                i += 1;
            }
            "\\v" => {
                out.vertical_formatting = true;
                i += 1;
            }
            "\\*" | "\\#" | "\\@" => {
                i += 2;
            }
            s if s.starts_with('\\') => {
                i += 1;
            }
            _ => {
                if out.field_name.is_empty() {
                    out.field_name = tok.clone();
                }
                i += 1;
            }
        }
    }
    (!out.field_name.trim().is_empty()).then_some(out)
}

/// Parses `ADDRESSBLOCK` instruction switches (`\c`, `\d`, `\e`, `\f`, `\l`).
#[must_use]
pub fn parse_address_block_args(args: &[String]) -> AddressBlockArgs {
    let mut out = AddressBlockArgs {
        country_inclusion: 1,
        ..AddressBlockArgs::default()
    };
    let mut i = 0usize;
    while i < args.len() {
        match args[i].to_ascii_lowercase().as_str() {
            "\\c" => {
                if let Some(v) = args.get(i + 1).and_then(|s| s.trim().parse::<u8>().ok()) {
                    out.country_inclusion = v;
                }
                i += 2;
            }
            "\\d" => {
                out.omit_country_if_same = true;
                i += 1;
            }
            "\\e" => {
                out.excluded_country = args.get(i + 1).cloned();
                i += 2;
            }
            "\\f" => {
                out.format = args.get(i + 1).cloned();
                i += 2;
            }
            "\\l" => {
                out.lang_id = args.get(i + 1).cloned();
                i += 2;
            }
            "\\*" | "\\#" | "\\@" => i += 2,
            _ => i += 1,
        }
    }
    out
}

/// Parses `GREETINGLINE` instruction switches (`\e`, `\f`, `\l`).
#[must_use]
pub fn parse_greeting_line_args(args: &[String]) -> GreetingLineArgs {
    let mut out = GreetingLineArgs::default();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].to_ascii_lowercase().as_str() {
            "\\e" => {
                if let Some(fb) = args.get(i + 1) {
                    out.fallback = fb.clone();
                }
                i += 2;
            }
            "\\f" => {
                out.format = args.get(i + 1).cloned();
                i += 2;
            }
            "\\l" => {
                out.lang_id = args.get(i + 1).cloned();
                i += 2;
            }
            "\\*" | "\\#" | "\\@" => i += 2,
            _ => i += 1,
        }
    }
    out
}

pub(super) fn tokenize_simple_args_with_quotes(raw: &str) -> Option<Vec<(String, bool)>> {
    let mut tokens = Vec::new();
    let mut chars = raw.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if tokens.len() >= MAX_FIELD_ARGS {
            break;
        }
        if ch == '"' {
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
            if !closed {
                return None;
            }
            tokens.push((buf, true));
        } else {
            let mut buf = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() || ((c == '\\' || c == '"') && !buf.is_empty()) {
                    break;
                }
                buf.push(c);
                chars.next();
                if buf.starts_with('\\') && buf.len() == 2 {
                    break;
                }
            }
            tokens.push((buf, false));
        }
    }
    Some(tokens)
}

pub(super) fn append_materialized_runs(
    text: &str,
    rpr: Option<&OoxmlElement>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) {
    if text.is_empty() {
        return;
    }
    let mut children = Vec::new();
    if let Some(props) = rpr {
        children.push(OoxmlNode::Element(clone_elem_fresh(props, alloc, 0)));
    }
    let lines: Vec<&str> = text.split('\n').collect();
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            children.push(OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Generic,
                "br",
                Vec::new(),
                Vec::new(),
            )));
        }
        if !line.is_empty() {
            let t_attr = vec![OoxmlAttribute::new(
                XmlNamespace::Xml,
                "space",
                Some(Arc::from("xml")),
                "preserve",
            )];
            let t_node = OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: Box::from(*line),
            }));
            children.push(OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Text,
                "t",
                t_attr,
                vec![t_node],
            )));
        }
    }
    if !children.is_empty() {
        out.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            children,
        )));
    }
}

pub(super) fn find_fld_char_type(run: &OoxmlElement) -> Option<&str> {
    if !run.is_wml("r") && run.kind != NodeKind::Run {
        return None;
    }
    run.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("fldChar"))
        .and_then(|fc| wml_attr_val(fc, "fldCharType"))
}

pub(super) fn run_has_fld_char_begin(node: &OoxmlElement) -> bool {
    find_fld_char_type(node) == Some("begin")
}

pub(super) fn find_matching_fld_end(nodes: &[OoxmlNode], begin_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, node) in nodes[begin_idx..].iter().enumerate() {
        let Some(el) = node.as_element() else {
            continue;
        };
        if let Some(fc) = find_fld_char_type(el) {
            match fc {
                "begin" => depth += 1,
                "end" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(begin_idx + offset);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

pub(super) fn extract_run_rpr(run: &OoxmlElement) -> Option<Arc<OoxmlElement>> {
    run.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr") || e.kind == NodeKind::RunProperties)
        .cloned()
}

pub(super) fn find_first_run_rpr(parent: &OoxmlElement) -> Option<Arc<OoxmlElement>> {
    parent
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r") || e.kind == NodeKind::Run)
        .and_then(|run| extract_run_rpr(run))
}

pub(super) fn collect_element_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &elem.children {
        match child {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(ce) => out.push_str(&collect_element_text(ce)),
        }
    }
    out
}

pub(super) fn clone_elem_fresh(
    elem: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_MAIL_MERGE_XML_DEPTH {
        return Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: elem.kind,
            prefix_tag: elem.prefix_tag,
            namespace: elem.namespace.clone(),
            local_name: Arc::clone(&elem.local_name),
            meta: elem.meta.clone(),
            attributes: elem.attributes.clone(),
            children: Box::new([]),
        });
    }
    let children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) => OoxmlNode::Element(clone_elem_fresh(ce, alloc, depth + 1)),
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
        })
        .collect();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: elem.attributes.clone(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn clone_node_fresh_and_remap(
    node: &OoxmlNode,
    alloc: &mut NodeIdAllocator,
    next_bm_id: &mut i64,
    depth: usize,
) -> OoxmlNode {
    match node {
        OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: t.value.clone(),
        })),
        OoxmlNode::Element(el) => {
            OoxmlNode::Element(clone_elem_fresh_and_remap(el, alloc, next_bm_id, depth))
        }
    }
}

pub(super) fn clone_elem_fresh_and_remap(
    elem: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
    next_bm_id: &mut i64,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_MAIL_MERGE_XML_DEPTH {
        return clone_elem_fresh(elem, alloc, depth);
    }
    let mut attrs = elem.attributes.to_vec();
    if elem.is_wml("bookmarkStart") || elem.is_wml("bookmarkEnd") {
        let new_id = *next_bm_id;
        *next_bm_id = next_bm_id.saturating_add(1);
        for a in &mut attrs {
            if a.local_name.as_ref() == "id" {
                a.value = Box::from(new_id.to_string());
            }
        }
    }
    let children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| clone_node_fresh_and_remap(c, alloc, next_bm_id, depth + 1))
        .collect();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}
