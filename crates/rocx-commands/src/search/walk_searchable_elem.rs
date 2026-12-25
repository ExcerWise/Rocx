use super::{
    BTreeSet, CommandError, CompiledPattern, CompiledRegex, CountTotals, FindFormatFilter,
    FindMatch, FoldedText, InternalMatch, MAX_INLINE_DEPTH, MAX_WALK_DEPTH, MarkupViewMode,
    MatchOutputMeta, NodeKind, NoteKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId,
    REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, RegexSpanMatch, SearchMatcher, SearchProjContext,
    SearchWalkState, TargetMode, UnicodeSegmentation, VisibleParagraphMap, XmlNamespace,
    accumulate_visible_text_stats, build_searchable_paragraph, collect_visible_para_text,
    effective_run_r_style_id, elem_is_del_like, elem_is_ins_like, expand_replacement_template,
    is_skipped_visible_elem, run_has_vanish,
};

pub(super) fn push_char_mapped(
    state: &mut SearchWalkState<'_>,
    ch: char,
    synthetic_vanish_sep: bool,
    run_ok: bool,
) {
    let u16_len = if synthetic_vanish_sep {
        0
    } else {
        ch.len_utf16()
    };
    let byte_start = state.searchable.len();
    if synthetic_vanish_sep {
        state.synth_sentinel_bytes.insert(byte_start);
    }
    let start_u16 = *state.cursor_u16;
    state.searchable.push(ch);
    let byte_end = state.searchable.len();
    let end_u16 = start_u16 + u16_len;
    state.mapped_u16.resize(byte_end + 1, end_u16);
    state.mapped_u16[byte_start] = start_u16;
    *state.cursor_u16 = end_u16;

    if !synthetic_vanish_sep && run_ok && state.collect_spans {
        if let Some(last) = state.matching_byte_spans.last_mut()
            && last.1 == byte_start
        {
            last.1 = byte_end;
        } else {
            state.matching_byte_spans.push((byte_start, byte_end));
        }
    }
}

pub(super) fn is_search_suppressed_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::InstrText
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
            | NodeKind::MoveFromRangeStart
            | NodeKind::MoveFromRangeEnd
            | NodeKind::MoveToRangeStart
            | NodeKind::MoveToRangeEnd
            | NodeKind::CommentRangeStart
            | NodeKind::CommentRangeEnd
    ) || elem.kind.is_range_marker_kind()
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "delInstrText" | "instrText" | "fldChar"
            ))
}

pub(super) fn is_search_container_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Run | NodeKind::Hyperlink | NodeKind::FldSimple
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "r" | "smartTag" | "dir" | "bdo" | "customXml"
        ))
}

pub(super) fn walk_searchable_rev_wrapper(
    elem: &OoxmlElement,
    depth: usize,
    in_vanish: bool,
    allow_del_text: bool,
    run_ok: bool,
    state: &mut SearchWalkState<'_>,
) {
    let is_ins_like = elem_is_ins_like(elem);
    let (descend, next_allow_del) = match state.mode {
        MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => (is_ins_like, false),
        MarkupViewMode::Original => (!is_ins_like, true),
        MarkupViewMode::AllMarkup => {
            if is_ins_like {
                (true, allow_del_text)
            } else {
                let author = elem.wml_attr("author").unwrap_or("");
                let visible = state.filter.show_insertions_deletions
                    && state.filter.is_author_visible(author);
                (visible, true)
            }
        }
    };
    if descend {
        walk_searchable_inline(
            &elem.children,
            depth + 1,
            in_vanish,
            next_allow_del,
            run_ok,
            state,
        );
    }
}

pub(super) fn emit_searchable_text(
    elem: &OoxmlElement,
    in_vanish: bool,
    run_ok: bool,
    state: &mut SearchWalkState<'_>,
) {
    for t in elem.children.iter().filter_map(OoxmlNode::as_text) {
        if in_vanish {
            *state.cursor_u16 += t.value.encode_utf16().count();
        } else {
            for ch in t.value.chars() {
                push_char_mapped(state, ch, false, run_ok);
            }
        }
    }
}

pub(super) fn elem_is_wml_run(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r"))
}

pub(super) fn elem_is_del_text(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::DeletedText || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))
}

pub(super) fn elem_is_text(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Text || (elem.kind == NodeKind::Generic && elem.is_wml("t"))
}

pub(super) fn sdt_content_children(elem: &OoxmlElement) -> Option<&[OoxmlNode]> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| {
            c.kind == NodeKind::ContentControlContent
                || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
        })
        .map(|c| c.children.as_ref())
}

pub(super) fn resolve_elem_run_ok(
    elem: &OoxmlElement,
    inherited_run_ok: bool,
    state: &SearchWalkState<'_>,
) -> bool {
    if !state.collect_spans || !elem_is_wml_run(elem) {
        return inherited_run_ok;
    }
    let Some(fc) = state.format_ctx else {
        return inherited_run_ok;
    };
    let Some(fmt) = fc.filter else {
        return inherited_run_ok;
    };
    if !fmt.has_run_criteria() {
        return true;
    }
    let Some(p_resolved) = state.para_resolved else {
        return inherited_run_ok;
    };
    let rpr = elem
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")));
    let r_style = effective_run_r_style_id(elem, state.mode);
    let resolved = fc.cascade.resolve_run_for_markup_mode(
        &p_resolved.default_run_style,
        r_style,
        rpr.map(|v| &**v),
        state.mode,
    );
    fmt.matches_run(&resolved, r_style)
}

pub(super) fn walk_searchable_inline(
    nodes: &[OoxmlNode],
    depth: usize,
    in_vanish: bool,
    allow_del_text: bool,
    run_ok: bool,
    state: &mut SearchWalkState<'_>,
) {
    if depth > MAX_INLINE_DEPTH {
        return;
    }
    for elem in nodes.iter().filter_map(OoxmlNode::as_element) {
        walk_searchable_elem(elem, depth, in_vanish, allow_del_text, run_ok, state);
    }
}

pub(super) fn walk_searchable_elem(
    elem: &OoxmlElement,
    depth: usize,
    in_vanish: bool,
    allow_del_text: bool,
    run_ok: bool,
    state: &mut SearchWalkState<'_>,
) {
    if elem.is_wml("txbxContent") || is_search_suppressed_elem(elem) {
        return;
    }
    if elem_is_ins_like(elem) || elem_is_del_like(elem) {
        walk_searchable_rev_wrapper(elem, depth, in_vanish, allow_del_text, run_ok, state);
        return;
    }
    let next_vanish = in_vanish || (elem_is_wml_run(elem) && run_has_vanish(elem));
    if next_vanish && !in_vanish && !state.searchable.is_empty() {
        push_char_mapped(state, '\u{FFFC}', true, false);
    }
    let next_run_ok = resolve_elem_run_ok(elem, run_ok, state);
    if elem_is_del_text(elem) {
        if allow_del_text {
            emit_searchable_text(elem, next_vanish, next_run_ok, state);
        }
        return;
    }
    if elem_is_text(elem) {
        emit_searchable_text(elem, next_vanish, next_run_ok, state);
        return;
    }
    if let Some(atom_ch) = unit_atom_char(elem) {
        if next_vanish {
            *state.cursor_u16 += 1;
        } else {
            push_char_mapped(state, atom_ch, false, next_run_ok);
        }
        return;
    }
    if elem.kind == NodeKind::ContentControl {
        if let Some(children) = sdt_content_children(elem) {
            walk_searchable_inline(
                children,
                depth + 1,
                next_vanish,
                allow_del_text,
                next_run_ok,
                state,
            );
        }
        return;
    }
    if is_search_container_elem(elem) {
        walk_searchable_inline(
            &elem.children,
            depth + 1,
            next_vanish,
            allow_del_text,
            next_run_ok,
            state,
        );
    }
}

pub(super) fn unit_atom_char(elem: &OoxmlElement) -> Option<char> {
    if elem.kind == NodeKind::Tab || elem.is_wml("tab") {
        return Some('\t');
    }
    if elem.kind == NodeKind::HardBreak || elem.is_wml("br") || elem.is_wml("cr") {
        let ch = if elem.local_name.as_ref() != "cr" && elem.wml_attr("type") == Some("page") {
            '\u{000C}'
        } else {
            '\n'
        };
        return Some(ch);
    }
    if elem.is_wml("noBreakHyphen") {
        return Some('\u{2011}');
    }
    if elem.is_wml("softHyphen") {
        return Some('\u{00AD}');
    }
    if elem.is_wml("sym") {
        return Some('(');
    }
    if matches!(
        elem.kind,
        NodeKind::Drawing | NodeKind::EmbeddedObject | NodeKind::NoteReference
    ) || elem.is_wml("drawing")
        || elem.is_wml("object")
        || elem.is_wml("footnoteReference")
        || elem.is_wml("endnoteReference")
    {
        return Some('\u{FFFC}');
    }
    None
}

pub(super) fn compute_utf16_prefix_map(text: &str) -> Vec<usize> {
    let mut map = vec![0usize; text.len() + 1];
    let mut u16 = 0usize;
    for (idx, ch) in text.char_indices() {
        map[idx] = u16;
        u16 += ch.len_utf16();
        let next = idx + ch.len_utf8();
        for slot in &mut map[idx + 1..=next] {
            *slot = u16;
        }
    }
    map
}

pub(super) fn scan_paragraph_matches(
    ctx: &SearchProjContext<'_>,
    para: &OoxmlElement,
    block_allow_del_text: bool,
    matcher: &SearchMatcher<'_>,
    limit: usize,
    total_steps: &mut usize,
    out: &mut Vec<InternalMatch>,
) -> Result<bool, CommandError> {
    let format_filter = ctx.format_ctx.as_ref().and_then(|fc| fc.filter);
    let collect_spans = matches!(matcher, SearchMatcher::FormatOnly)
        || format_filter.is_some_and(FindFormatFilter::has_run_criteria);
    let map = build_searchable_paragraph(
        para,
        ctx.mode,
        ctx.filter,
        block_allow_del_text,
        ctx.format_ctx.as_ref(),
        collect_spans,
    );
    if !map.para_matches {
        return Ok(false);
    }
    let meta = MatchOutputMeta {
        story: ctx.story,
        part_id: ctx.part_id,
        paragraph_id: para.id,
        comment_id: None,
        comment_author: None,
        replacement_template: ctx.replacement_template,
        match_mode: ctx.match_mode,
        whole_word: ctx.whole_word,
    };
    scan_with_matcher(&meta, &map, matcher, format_filter, limit, total_steps, out)
}

pub(super) fn scan_with_matcher(
    meta: &MatchOutputMeta<'_>,
    map: &VisibleParagraphMap,
    matcher: &SearchMatcher<'_>,
    format_filter: Option<&FindFormatFilter>,
    limit: usize,
    total_steps: &mut usize,
    out: &mut Vec<InternalMatch>,
) -> Result<bool, CommandError> {
    match matcher {
        SearchMatcher::FormatOnly => {
            Ok(scan_format_only_spans(meta, map, format_filter, limit, out))
        }
        SearchMatcher::Literal(pat) => {
            if map.searchable.is_empty() {
                return Ok(false);
            }
            if pat.match_case {
                Ok(scan_case_sensitive(meta, map, pat, limit, out))
            } else {
                Ok(scan_case_folded(meta, map, pat, limit, out))
            }
        }
        SearchMatcher::Regex(re) => scan_with_regex(meta, map, re, limit, total_steps, out),
    }
}

pub(super) fn scan_format_only_spans(
    meta: &MatchOutputMeta<'_>,
    map: &VisibleParagraphMap,
    format_filter: Option<&FindFormatFilter>,
    limit: usize,
    out: &mut Vec<InternalMatch>,
) -> bool {
    if map.searchable.is_empty() {
        let allow_empty_para =
            format_filter.is_some_and(|f| !f.has_run_criteria() && f.has_para_criteria());
        if !allow_empty_para {
            return false;
        }
        if limit == 0 {
            return true;
        }
        out.push(build_internal_match(meta, map, (0, 0), None));
        return false;
    }
    let mut added = 0usize;
    for &(s, e) in &map.matching_byte_spans {
        if s >= e {
            continue;
        }
        if added >= limit {
            return true;
        }
        out.push(build_internal_match(meta, map, (s, e), None));
        added += 1;
    }
    false
}

pub(super) fn scan_with_regex(
    meta: &MatchOutputMeta<'_>,
    map: &VisibleParagraphMap,
    re: &CompiledRegex,
    limit: usize,
    total_steps: &mut usize,
    out: &mut Vec<InternalMatch>,
) -> Result<bool, CommandError> {
    let haystack = &map.searchable;
    if haystack.is_empty() {
        return Ok(false);
    }
    let max_scan = haystack
        .len()
        .saturating_add(1)
        .max(limit.saturating_add(1));
    let (hits, _) = re.find_iter_bounded(haystack, max_scan, total_steps)?;
    let mut boundaries: Option<Vec<usize>> = None;
    let mut added = 0usize;
    for span in hits {
        if map.has_vanish_or_synth
            && spans_synthetic_sep(&map.synth_sentinel_bytes, span.start, span.end)
        {
            continue;
        }
        if meta.whole_word {
            let bounds = boundaries.get_or_insert_with(|| word_boundaries(haystack));
            if !is_boundary(bounds, span.start) || !is_boundary(bounds, span.end) {
                continue;
            }
        }
        if map.has_run_filter && !span_matches_run_format(map, span.start, span.end) {
            continue;
        }
        if added >= limit {
            return Ok(true);
        }
        out.push(build_internal_match(
            meta,
            map,
            (span.start, span.end),
            Some(&span),
        ));
        added += 1;
    }
    Ok(false)
}

pub(super) fn span_matches_run_format(map: &VisibleParagraphMap, s: usize, e: usize) -> bool {
    let spans = &map.matching_byte_spans;
    if spans.is_empty() {
        return false;
    }
    let idx = spans.partition_point(|&(bs, _)| bs <= s);
    idx > 0 && spans[idx - 1].1 >= e
}

pub(super) fn build_internal_match(
    meta: &MatchOutputMeta<'_>,
    map: &VisibleParagraphMap,
    byte_range: (usize, usize),
    regex_hit: Option<&RegexSpanMatch>,
) -> InternalMatch {
    let (s, e) = byte_range;
    let start_utf16 = map.orig_byte_to_proj_u16.get(s).copied().unwrap_or(0);
    let end_utf16 = map
        .orig_byte_to_proj_u16
        .get(e)
        .copied()
        .unwrap_or(start_utf16);
    let matched_text = map.searchable.get(s..e).unwrap_or("").to_owned();
    let captures = regex_hit.map_or_else(Vec::new, |hit| {
        hit.captures
            .iter()
            .map(|cap| {
                cap.and_then(|(cs, ce)| map.searchable.get(cs..ce))
                    .unwrap_or("")
                    .to_owned()
            })
            .collect()
    });
    let expanded_replacement = match (meta.replacement_template, regex_hit) {
        (Some(tpl), Some(hit)) => {
            expand_replacement_template(tpl, meta.match_mode, &map.searchable, hit)
        }
        (Some(tpl), None) => tpl.to_owned(),
        (None, _) => String::new(),
    };
    InternalMatch {
        hit: FindMatch {
            story: meta.story.clone(),
            part_id: meta.part_id.clone(),
            paragraph_id: meta.paragraph_id,
            start_utf16,
            end_utf16,
            matched_text,
            paragraph_text: map.projected_full.clone(),
            comment_id: meta.comment_id.map(str::to_owned),
            comment_author: meta.comment_author.map(str::to_owned),
            captures,
        },
        expanded_replacement,
    }
}

pub(super) fn scan_case_sensitive(
    meta: &MatchOutputMeta<'_>,
    map: &VisibleParagraphMap,
    pattern: &CompiledPattern<'_>,
    limit: usize,
    out: &mut Vec<InternalMatch>,
) -> bool {
    let haystack = &map.searchable;
    let mut boundaries: Option<Vec<usize>> = None;
    let mut cursor = 0usize;
    let mut added = 0usize;

    while let Some(rel) = haystack[cursor..].find(pattern.raw) {
        let s = cursor + rel;
        let e = s + pattern.raw.len();
        if map.has_vanish_or_synth && spans_synthetic_sep(&map.synth_sentinel_bytes, s, e) {
            cursor = next_char_after(haystack, s);
            continue;
        }
        if pattern.whole_word {
            let bounds = boundaries.get_or_insert_with(|| word_boundaries(haystack));
            if !is_boundary(bounds, s) || !is_boundary(bounds, e) {
                cursor = next_char_after(haystack, s);
                continue;
            }
        }
        if map.has_run_filter && !span_matches_run_format(map, s, e) {
            cursor = next_char_after(haystack, s);
            continue;
        }
        if added >= limit {
            return true;
        }
        out.push(build_internal_match(meta, map, (s, e), None));
        added += 1;
        cursor = e;
    }
    false
}

pub(super) fn build_folded_text(orig: &str) -> FoldedText {
    let mut folded = String::with_capacity(orig.len());
    let mut byte_to_orig_byte_start = Vec::with_capacity(orig.len() + 1);
    let mut char_boundary_valid = Vec::with_capacity(orig.len() + 1);

    for (orig_start, ch) in orig.char_indices() {
        let mut first_lc = true;
        for lc in ch.to_lowercase() {
            let f_start = folded.len();
            folded.push(lc);
            let f_end = folded.len();
            while byte_to_orig_byte_start.len() < f_end {
                byte_to_orig_byte_start.push(orig_start);
                char_boundary_valid.push(false);
            }
            if first_lc {
                char_boundary_valid[f_start] = true;
                first_lc = false;
            }
        }
    }
    byte_to_orig_byte_start.push(orig.len());
    char_boundary_valid.push(true);

    FoldedText {
        folded,
        byte_to_orig_byte_start,
        char_boundary_valid,
    }
}

pub(super) fn scan_case_folded(
    meta: &MatchOutputMeta<'_>,
    map: &VisibleParagraphMap,
    pattern: &CompiledPattern<'_>,
    limit: usize,
    out: &mut Vec<InternalMatch>,
) -> bool {
    if pattern.folded.is_empty() {
        return false;
    }
    let orig = &map.searchable;
    let ft = build_folded_text(orig);
    let mut boundaries: Option<Vec<usize>> = None;
    let mut cursor = 0usize;
    let mut added = 0usize;

    while let Some(rel) = ft.folded[cursor..].find(&pattern.folded) {
        let fs = cursor + rel;
        let fe = fs + pattern.folded.len();
        if !ft.char_boundary_valid[fs] || !ft.char_boundary_valid[fe] {
            cursor = next_char_after(&ft.folded, fs);
            continue;
        }
        let s = ft.byte_to_orig_byte_start[fs];
        let e = ft.byte_to_orig_byte_start[fe];
        if map.has_vanish_or_synth && spans_synthetic_sep(&map.synth_sentinel_bytes, s, e) {
            cursor = next_char_after(&ft.folded, fs);
            continue;
        }
        if pattern.whole_word {
            let bounds = boundaries.get_or_insert_with(|| word_boundaries(orig));
            if !is_boundary(bounds, s) || !is_boundary(bounds, e) {
                cursor = next_char_after(&ft.folded, fs);
                continue;
            }
        }
        if map.has_run_filter && !span_matches_run_format(map, s, e) {
            cursor = next_char_after(&ft.folded, fs);
            continue;
        }
        if added >= limit {
            return true;
        }
        out.push(build_internal_match(meta, map, (s, e), None));
        added += 1;
        cursor = fe;
    }
    false
}

pub(super) fn spans_synthetic_sep(sentinels: &BTreeSet<usize>, start: usize, end: usize) -> bool {
    sentinels.range(start..end).next().is_some()
}

pub(super) fn next_char_after(s: &str, idx: usize) -> usize {
    s[idx..]
        .chars()
        .next()
        .map_or(s.len(), |c| idx + c.len_utf8())
}

pub(crate) fn word_boundaries(s: &str) -> Vec<usize> {
    let mut out: Vec<usize> = s.split_word_bound_indices().map(|(i, _)| i).collect();
    if out.last().copied() != Some(s.len()) {
        out.push(s.len());
    }
    out
}

pub(crate) fn is_boundary(bounds: &[usize], pos: usize) -> bool {
    bounds.binary_search(&pos).is_ok()
}

pub(super) fn count_elem_tree(
    elem: &OoxmlElement,
    depth: usize,
    method: super::WordCountMethod,
    scratch: &mut String,
    totals: &mut CountTotals,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if elem.kind == NodeKind::Paragraph {
        scratch.clear();
        collect_visible_para_text(&elem.children, 0, scratch);
        totals.paragraphs = totals.paragraphs.saturating_add(1);
        let breaks = count_visible_line_breaks(&elem.children, 0);
        totals.lines = totals.lines.saturating_add(1usize.saturating_add(breaks));
        accumulate_visible_text_stats(scratch, method, totals);
        return;
    }
    if is_word_count_skipped_container(elem) {
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            count_elem_tree(ce, depth + 1, method, scratch, totals);
        }
    }
}

pub(super) fn is_word_count_skipped_container(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
    ) || elem.is_wml("sectPr")
}

pub(super) fn count_visible_line_breaks(children: &[OoxmlNode], depth: usize) -> usize {
    if depth > MAX_INLINE_DEPTH {
        return 0;
    }
    let mut count = 0usize;
    for child in children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if is_skipped_visible_elem(elem) {
            continue;
        }
        if elem_is_wml_run(elem) && run_has_vanish(elem) {
            continue;
        }
        if elem.kind == NodeKind::HardBreak || elem.is_wml("br") || elem.is_wml("cr") {
            count = count.saturating_add(1);
            continue;
        }
        count = count.saturating_add(count_visible_line_breaks(&elem.children, depth + 1));
    }
    count
}

pub(super) fn resolve_notes_part_for_count(
    pkg: &OoxmlPackage,
    kind: NoteKind,
) -> Option<&OoxmlPart> {
    let main_id = pkg.main_part_id();
    let (default_path, rel_type) = match kind {
        NoteKind::Footnote => ("word/footnotes.xml", REL_TYPE_FOOTNOTES),
        NoteKind::Endnote => ("word/endnotes.xml", REL_TYPE_ENDNOTES),
    };
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    PartId::new(default_path).ok().and_then(|id| pkg.part(&id))
}
