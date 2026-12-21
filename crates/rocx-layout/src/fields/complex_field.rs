use super::{
    Arc, BTreeMap, BTreeSet, ComplexFieldInit, FieldEvalCtx, FieldKind, FieldToken, FldCharKind,
    IndexSpec, InlineToken, InstrSegment, LazyCondKind, LazyMailMergeInstr,
    MAX_FIELD_EXPANSION_DEPTH, MAX_FIELD_INSTR_LEN, RefDfsFrame, RefDfsState, RefEvalState,
    RefFieldInstrStack, ResolvedInlinePiece, ResolvedRunStyle, SimpleFieldInput, ToaRegion,
    TocRegion, TocSpec, WalkedParagraph, apply_toc_switch, detect_lazy_cond_segments,
    evaluate_instr_segments, extract_switch_arg, first_positional_arg, first_resolved_token_style,
    first_token_hyperlink, first_token_revision_decoration, has_switch_flag,
    parse_field_instruction, push_non_field_token, push_resolved_pieces_to_cached_tokens,
    resolve_lazy_if_complex, resolve_lazy_mail_merge_cond, resolve_simple_field,
    sanitize_hyperlink_url, skip_balanced_field, takes_switch_value, truncate_utf8_bytes_local,
    update_range_from_token,
};

/// Parses a `TOC` / Table of Figures field instruction into a [`TocSpec`].
#[must_use]
pub fn parse_toc_spec(raw: &str) -> Option<TocSpec> {
    match parse_field_instruction(raw) {
        FieldKind::Toc(spec) => Some(spec),
        _ => None,
    }
}

pub(super) fn parse_toc_switches(args: &[String]) -> TocSpec {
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

pub(super) fn parse_level_range(raw: &str) -> Option<(u8, u8)> {
    let trimmed = raw.trim();
    if let Some((a, b)) = trimmed.split_once('-') {
        let min = a.trim().parse::<u8>().ok()?.clamp(1, 9);
        let max = b.trim().parse::<u8>().ok()?.clamp(1, 9);
        return Some((min.min(max), min.max(max)));
    }
    let single = trimmed.parse::<u8>().ok()?.clamp(1, 9);
    Some((single, single))
}

pub(super) fn parse_toc_style_map(raw: &str, map: &mut BTreeMap<String, u8>) {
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

pub(super) fn parse_tc_field(args: &[String]) -> FieldKind {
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

pub(super) fn first_positional_raw_idx(field_kw: &str, args: &[String]) -> Option<usize> {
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

pub(super) fn parse_xe_field(raw_args: &[FieldToken], args: &[String]) -> FieldKind {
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

pub(super) fn parse_index_switches(args: &[String]) -> IndexSpec {
    let mut spec = IndexSpec::default();
    let mut i = 0usize;
    while i < args.len() {
        i += apply_index_switch(args, i, &mut spec);
    }
    spec
}

pub(super) fn apply_index_switch(args: &[String], i: usize, spec: &mut IndexSpec) -> usize {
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

pub(super) fn parse_hyperlink_field(args: &[String]) -> FieldKind {
    let local_bm = extract_switch_arg(args, "\\l");
    let url = first_positional_arg("HYPERLINK", args);
    let target = if let Some(u) = url {
        sanitize_hyperlink_url(&u).map(|clean| Arc::from(clean.as_str()))
    } else {
        local_bm.map(|bm| Arc::from(format!("#{bm}")))
    };
    FieldKind::Hyperlink { target }
}

fn token_has_body_content(tok: &InlineToken) -> bool {
    match tok {
        InlineToken::Text { text, .. } => !text.is_empty(),
        InlineToken::BookmarkStart { .. }
        | InlineToken::BookmarkEnd { .. }
        | InlineToken::BidiControl { .. }
        | InlineToken::FldChar { .. }
        | InlineToken::InstrText { .. } => false,
        _ => true,
    }
}

fn token_starts_post_field_content(tok: &InlineToken) -> bool {
    token_has_body_content(tok)
        || matches!(
            tok,
            InlineToken::FldChar {
                kind: FldCharKind::Begin,
                ..
            }
        )
}

pub(super) fn detect_field_regions<T>(
    para_tokens: &[&[InlineToken]],
    mut make_region: impl FnMut(&str, usize, usize) -> Option<T>,
) -> Vec<T> {
    let mut regions = Vec::new();
    let mut stack: Vec<(usize, String, bool)> = Vec::new();
    let mut over_depth = 0usize;

    for (p_idx, tokens) in para_tokens.iter().enumerate() {
        for (tok_idx, tok) in tokens.iter().enumerate() {
            match tok {
                InlineToken::FldSimple { instr, .. } => {
                    if over_depth == 0
                        && stack.len() < MAX_FIELD_EXPANSION_DEPTH
                        && let Some(r) = make_region(instr, p_idx, p_idx)
                    {
                        regions.push(r);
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
                        } else if let Some((start_idx, instr, _)) = stack.pop() {
                            // Word frequently places a multi-paragraph TOC/TOA closing
                            // `fldChar="end"` at the start of the following heading paragraph.
                            // Exclude that paragraph from the replaced region when all body
                            // content on `p_idx` comes after the closing marker.
                            let end_idx = if p_idx > start_idx
                                && !tokens[..tok_idx].iter().any(token_has_body_content)
                                && tokens[tok_idx + 1..]
                                    .iter()
                                    .any(token_starts_post_field_content)
                            {
                                p_idx - 1
                            } else {
                                p_idx
                            };
                            if let Some(r) = make_region(&instr, start_idx, end_idx) {
                                regions.push(r);
                            }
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

/// Detects single-paragraph and cross-paragraph `TOC` field regions across story paragraphs.
#[must_use]
pub fn detect_toc_regions(para_tokens: &[&[InlineToken]]) -> Vec<TocRegion> {
    detect_field_regions(para_tokens, |instr, start_para_idx, end_para_idx| {
        if let FieldKind::Toc(spec) = parse_field_instruction(instr) {
            Some(TocRegion {
                start_para_idx,
                end_para_idx,
                spec,
            })
        } else {
            None
        }
    })
}

/// Detects single-paragraph and cross-paragraph `TOA` field regions across story paragraphs.
#[must_use]
pub fn detect_toa_regions(para_tokens: &[&[InlineToken]]) -> Vec<ToaRegion> {
    detect_field_regions(para_tokens, |instr, start_para_idx, end_para_idx| {
        if let FieldKind::Toa(spec) = parse_field_instruction(instr) {
            Some(ToaRegion {
                start_para_idx,
                end_para_idx,
                spec,
            })
        } else {
            None
        }
    })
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

pub(super) fn visit_ref_dfs_component<'a>(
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

pub(super) fn inspect_ref_neighbor<'a>(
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

pub(super) fn record_ref_target_from_instr(instr: &str, out: &mut BTreeSet<String>) {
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

pub(super) fn record_citation_positions_since(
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

pub(super) fn resolve_paragraph_tokens_internal(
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

pub(super) fn resolve_token_slice(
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
                if depth > 0 {
                    break;
                }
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
                        first_instr_style: None,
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

pub(super) fn resolve_complex_field(
    tokens: &[InlineToken],
    idx: &mut usize,
    init: ComplexFieldInit<'_>,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    let depth = init.depth;
    let mut instr_segments: Vec<InstrSegment> = Vec::new();
    let mut instr_text_len = 0usize;
    let mut first_instr_style: Option<ResolvedRunStyle> = None;
    let mut result_tokens = Vec::new();
    let mut in_result = false;
    let mut start_utf16 = None;
    let mut end_utf16 = None;

    while *idx < tokens.len() {
        let cur_idx = *idx;
        match &tokens[cur_idx] {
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
                let slice_start = *idx;
                skip_balanced_field(tokens, idx);
                let slice_end = *idx;
                if depth + 1 >= MAX_FIELD_EXPANSION_DEPTH {
                    continue;
                }
                if !in_result {
                    instr_segments.push(InstrSegment::Complex {
                        begin_id: *nested_id,
                        begin_utf16: *nested_offset,
                        legacy_form: nested_form.clone(),
                        begin_style: nested_style.clone(),
                        slice_start,
                        slice_end,
                    });
                } else {
                    let mut nested_out = Vec::new();
                    let mut sub_idx = 0usize;
                    resolve_complex_field(
                        &tokens[slice_start..slice_end],
                        &mut sub_idx,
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
                    push_resolved_pieces_to_cached_tokens(
                        &nested_out,
                        &mut start_utf16,
                        &mut end_utf16,
                        &mut result_tokens,
                    );
                }
            }
            InlineToken::InstrText { text, style } if !in_result => {
                if first_instr_style.is_none() {
                    first_instr_style = Some(style.clone());
                }
                if instr_text_len < MAX_FIELD_INSTR_LEN {
                    let rem = MAX_FIELD_INSTR_LEN - instr_text_len;
                    let chunk = truncate_utf8_bytes_local(text, rem);
                    instr_text_len += chunk.len();
                    instr_segments.push(InstrSegment::Text(chunk.to_owned()));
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
                if !in_result {
                    instr_segments.push(InstrSegment::Simple(cur_idx));
                } else {
                    let mut nested_out = Vec::new();
                    resolve_simple_field(
                        SimpleFieldInput {
                            node_id: *node_id,
                            instr,
                            cached_tokens,
                            utf16_start: *utf16_start,
                            cached_utf16_len: *cached_utf16_len,
                            style,
                            first_instr_style: None,
                            hyperlink: hyperlink.as_ref(),
                            legacy_form: None,
                            revision_decoration: *revision_decoration,
                        },
                        depth + 1,
                        ctx,
                        ref_state,
                        &mut nested_out,
                    );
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

    if let Some(cond_kind) = detect_lazy_cond_segments(&instr_segments) {
        let lazy_input = SimpleFieldInput {
            node_id: init.begin_node_id,
            instr: "",
            cached_tokens: &result_tokens,
            utf16_start,
            cached_utf16_len,
            style: &result_style,
            first_instr_style: first_instr_style.as_ref(),
            hyperlink: link.as_ref(),
            legacy_form: init.legacy_form,
            revision_decoration: result_rev_dec,
        };
        match cond_kind {
            LazyCondKind::If => resolve_lazy_if_complex(
                tokens,
                &instr_segments,
                &lazy_input,
                depth,
                ctx,
                ref_state,
                out,
            ),
            LazyCondKind::NextIf | LazyCondKind::SkipIf => resolve_lazy_mail_merge_cond(
                LazyMailMergeInstr {
                    kind: cond_kind,
                    segments: &instr_segments,
                },
                tokens,
                &lazy_input,
                depth,
                ctx,
                ref_state,
                out,
            ),
        }
        return;
    }

    let instr_buf = evaluate_instr_segments(tokens, &instr_segments, depth, ctx, ref_state);
    resolve_simple_field(
        SimpleFieldInput {
            node_id: init.begin_node_id,
            instr: &instr_buf,
            cached_tokens: &result_tokens,
            utf16_start,
            cached_utf16_len,
            style: &result_style,
            first_instr_style: first_instr_style.as_ref(),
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
