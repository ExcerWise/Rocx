use super::{
    BTreeMap, BTreeSet, BlockDelContext, CommandError, CommentMatchTarget, CommentScanContext,
    DocumentProtectionEdit, EditorSession, FindMatch, FindOptions, FindScope, FormatFieldsRef,
    HighlightColor, InternalMatch, MAX_CLIPBOARD_BYTES, MAX_COMMENT_AUTHOR_BYTES,
    MAX_COMMENT_TEXT_BYTES, MAX_FIND_MATCHES, MAX_FIND_PATTERN_BYTES, MAX_STYLE_ID_BYTES,
    MarkupFilter, MarkupViewMode, NodeId, NodeKind, NoteKind, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, ParaFormatContext, ParagraphAlignment, PartId, REL_TYPE_COMMENTS,
    REL_TYPE_FOOTER, REL_TYPE_HEADER, ReplaceReport, RgbColor, SearchMatcher, SearchProjContext,
    SearchWalkState, StoreRejection, StoryScope, TargetMode, VisibleParagraphMap, WordCountStats,
    build_replace_batches, collect_visible_story_paragraphs_for_mode,
    commit_replace_all_atomically, compute_selection_counts, compute_utf16_prefix_map,
    execute_single_comment_replace, execute_single_story_replace, find_element_in_part,
    find_selected_or_next_match, is_valid_xml_text, is_xml_safe, list_comments, part_name_key,
    pick_next_match, prepare_comment_updates, push_char_mapped, read_document_protection,
    resolve_para_for_mode, scan_map_matches, scan_paragraph_matches, story_part_and_id,
    validate_hex_rgb, walk_searchable_inline, word_count_with_options,
};

pub(super) const fn default_wrap() -> bool {
    true
}

/// Finds all non-overlapping occurrences of `pattern` in linear time, capped at `MAX_FIND_MATCHES`.
pub fn find_all(
    session: &EditorSession,
    pattern: &str,
    options: &FindOptions,
) -> Result<Vec<FindMatch>, CommandError> {
    let (matches, _) = find_all_bounded(session, pattern, options)?;
    Ok(matches)
}

/// Internal helper returning `(matches, truncated_at_cap)`.
pub(crate) fn find_all_bounded(
    session: &EditorSession,
    pattern: &str,
    options: &FindOptions,
) -> Result<(Vec<FindMatch>, bool), CommandError> {
    let (internal, truncated) = find_all_internal(session, pattern, None, options)?;
    Ok((internal.into_iter().map(|m| m.hit).collect(), truncated))
}

/// Finds the next occurrence of `pattern` after the active selection, wrapping if `options.wrap` is set.
pub fn find_next(
    session: &EditorSession,
    pattern: &str,
    options: &FindOptions,
) -> Result<Option<FindMatch>, CommandError> {
    let (matches, _) = find_all_bounded(session, pattern, options)?;
    Ok(pick_next_match(session, options, matches, |_| true))
}

/// Replaces the currently selected match or the next match found after the selection.
pub fn replace_match(
    session: &mut EditorSession,
    pattern: &str,
    replacement: &str,
    options: &FindOptions,
) -> Result<Option<FindMatch>, CommandError> {
    validate_replace_inputs(pattern, replacement, options)?;
    ensure_mutation_allowed(session.package(), options.scope)?;
    flush_ime_if_active(session)?;

    let target = find_selected_or_next_match(session, pattern, replacement, options)?;
    let Some(matched) = target else {
        return Ok(None);
    };
    if matched.hit.comment_id.is_some() {
        return execute_single_comment_replace(session, &matched);
    }
    execute_single_story_replace(session, &matched, replacement, options)
}

/// Atomically replaces all matches (up to `MAX_FIND_MATCHES`) in one single undo step.
pub fn replace_all(
    session: &mut EditorSession,
    pattern: &str,
    replacement: &str,
    options: &FindOptions,
) -> Result<ReplaceReport, CommandError> {
    validate_replace_inputs(pattern, replacement, options)?;
    ensure_mutation_allowed(session.package(), options.scope)?;
    flush_ime_if_active(session)?;

    let (matches, truncated) = find_all_internal(session, pattern, Some(replacement), options)?;
    let batches = build_replace_batches(
        session,
        matches,
        replacement,
        options.replace_format.as_ref(),
    )?;
    let comment_updates = prepare_comment_updates(session.package(), &batches.comment_batches)?;
    let replaced_count = batches.story_plans.len()
        + batches
            .comment_batches
            .iter()
            .map(|b| b.edits.len())
            .sum::<usize>();
    if replaced_count == 0 {
        return Ok(ReplaceReport {
            replaced_count: 0,
            truncated,
            revision: session.store().revision(),
        });
    }

    commit_replace_all_atomically(
        session,
        &batches.story_plans,
        &comment_updates,
        options.replace_format.as_ref(),
    )?;

    Ok(ReplaceReport {
        replaced_count,
        truncated,
        revision: session.store().revision(),
    })
}

/// Computes visible document and selection word/character/paragraph counts including footnotes/endnotes, excluding `<w:vanish/>`.
#[must_use]
pub fn compute_word_count(session: &EditorSession) -> WordCountStats {
    word_count_with_options(session, true)
}

/// Recomputes only selection word/character/paragraph counts against cached document totals.
#[must_use]
pub fn compute_selection_word_count(
    session: &EditorSession,
    base: &WordCountStats,
) -> WordCountStats {
    let mut scratch = String::new();
    let sel = compute_selection_counts(session, base.method, &mut scratch);
    let mut updated = *base;
    updated.selection_words = sel.totals.words;
    updated.selection_chars_with_spaces = sel.totals.chars_with_spaces;
    updated.selection_chars_no_spaces = sel.totals.chars_no_spaces;
    updated.selection_paragraphs = sel.totals.paragraphs;
    updated.has_selection = sel.has_selection;
    updated
}

pub(super) fn validate_format_fields(fields: &FormatFieldsRef<'_>) -> Result<(), CommandError> {
    if let Some(fam) = fields.font_family {
        let trimmed = fam.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_STYLE_ID_BYTES || !is_xml_safe(trimmed) {
            return Err(CommandError::BadRequest(
                "invalid fontFamily in format options".to_owned(),
            ));
        }
    }
    if let Some(pt) = fields.font_size_pt
        && (!pt.is_finite() || !(1.0..=1638.0).contains(&pt))
    {
        return Err(CommandError::BadRequest(
            "fontSizePt must be within 1.0..=1638.0".to_owned(),
        ));
    }
    if let Some(color) = fields.color_hex {
        let _ = normalize_color_hex_or_auto(color)?;
    }
    if let Some(hl) = fields.highlight {
        let _ = validate_highlight_token(hl)?;
    }
    if let Some(p_style) = fields.para_style_id {
        validate_style_id_field("paraStyleId", p_style)?;
    }
    if let Some(c_style) = fields.char_style_id {
        validate_style_id_field("charStyleId", c_style)?;
    }
    if let Some(align) = fields.alignment {
        let _ = canonical_alignment_wml(align)?;
    }
    Ok(())
}

pub(super) fn validate_style_id_field(field: &str, value: &str) -> Result<(), CommandError> {
    if value.is_empty() || value.len() > MAX_STYLE_ID_BYTES || !is_xml_safe(value) {
        return Err(CommandError::BadRequest(format!(
            "invalid `{field}` in format options"
        )));
    }
    Ok(())
}

pub(super) fn normalize_color_hex_or_auto(raw: &str) -> Result<String, CommandError> {
    if raw.eq_ignore_ascii_case("auto") {
        return Ok("auto".to_owned());
    }
    validate_hex_rgb(raw)
}

pub(super) fn matches_resolved_color(target: &str, resolved: Option<RgbColor>) -> bool {
    if target.eq_ignore_ascii_case("auto") {
        return resolved.is_none();
    }
    normalize_color_hex_or_auto(target)
        .ok()
        .and_then(|hex| RgbColor::from_hex(&hex))
        .is_some_and(|rgb| resolved == Some(rgb))
}

pub(super) fn validate_highlight_token(raw: &str) -> Result<&'static str, CommandError> {
    match raw {
        "none" => Ok("none"),
        "black" => Ok("black"),
        "blue" => Ok("blue"),
        "cyan" => Ok("cyan"),
        "green" => Ok("green"),
        "magenta" => Ok("magenta"),
        "red" => Ok("red"),
        "yellow" => Ok("yellow"),
        "white" => Ok("white"),
        "darkBlue" => Ok("darkBlue"),
        "darkCyan" => Ok("darkCyan"),
        "darkGreen" => Ok("darkGreen"),
        "darkMagenta" => Ok("darkMagenta"),
        "darkRed" => Ok("darkRed"),
        "darkYellow" => Ok("darkYellow"),
        "darkGray" => Ok("darkGray"),
        "lightGray" => Ok("lightGray"),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported highlight color `{raw}`"
        ))),
    }
}

pub(super) fn highlight_from_str(raw: &str) -> HighlightColor {
    match raw {
        "black" => HighlightColor::Black,
        "blue" => HighlightColor::Blue,
        "cyan" => HighlightColor::Cyan,
        "green" => HighlightColor::Green,
        "magenta" => HighlightColor::Magenta,
        "red" => HighlightColor::Red,
        "yellow" => HighlightColor::Yellow,
        "white" => HighlightColor::White,
        "darkBlue" => HighlightColor::DarkBlue,
        "darkCyan" => HighlightColor::DarkCyan,
        "darkGreen" => HighlightColor::DarkGreen,
        "darkMagenta" => HighlightColor::DarkMagenta,
        "darkRed" => HighlightColor::DarkRed,
        "darkYellow" => HighlightColor::DarkYellow,
        "darkGray" => HighlightColor::DarkGray,
        "lightGray" => HighlightColor::LightGray,
        _ => HighlightColor::None,
    }
}

pub(super) fn parse_alignment_kind(raw: &str) -> Result<ParagraphAlignment, CommandError> {
    match raw {
        "left" | "start" => Ok(ParagraphAlignment::Left),
        "center" => Ok(ParagraphAlignment::Center),
        "right" | "end" => Ok(ParagraphAlignment::Right),
        "both" | "justify" => Ok(ParagraphAlignment::Both),
        "distribute" => Ok(ParagraphAlignment::Distribute),
        "lowKashida" => Ok(ParagraphAlignment::LowKashida),
        "mediumKashida" => Ok(ParagraphAlignment::MediumKashida),
        "highKashida" => Ok(ParagraphAlignment::HighKashida),
        "thaiDistribute" => Ok(ParagraphAlignment::ThaiDistribute),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported paragraph alignment `{raw}`"
        ))),
    }
}

pub(super) fn canonical_alignment_wml(raw: &str) -> Result<&'static str, CommandError> {
    match parse_alignment_kind(raw)? {
        ParagraphAlignment::Left => Ok("left"),
        ParagraphAlignment::Center => Ok("center"),
        ParagraphAlignment::Right => Ok("right"),
        ParagraphAlignment::Both => Ok("both"),
        ParagraphAlignment::Distribute => Ok("distribute"),
        ParagraphAlignment::LowKashida => Ok("lowKashida"),
        ParagraphAlignment::MediumKashida => Ok("mediumKashida"),
        ParagraphAlignment::HighKashida => Ok("highKashida"),
        ParagraphAlignment::ThaiDistribute => Ok("thaiDistribute"),
    }
}

pub(super) fn validate_find_args(pattern: &str, options: &FindOptions) -> Result<(), CommandError> {
    if let Some(ref fmt) = options.find_format {
        fmt.validate()?;
    }
    if let Some(ref repl_fmt) = options.replace_format {
        repl_fmt.validate()?;
    }
    if let Some(ref author) = options.comment_author
        && (author.len() > MAX_COMMENT_AUTHOR_BYTES || !is_xml_safe(author))
    {
        return Err(CommandError::BadRequest(
            "invalid commentAuthor filter".to_owned(),
        ));
    }
    let has_format = options.find_format.as_ref().is_some_and(|f| !f.is_empty());
    if pattern.is_empty() {
        if !has_format {
            return Err(CommandError::BadRequest(
                "search pattern cannot be empty".to_owned(),
            ));
        }
        return Ok(());
    }
    if pattern.len() > MAX_FIND_PATTERN_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "search pattern length {} exceeds {MAX_FIND_PATTERN_BYTES} bytes",
            pattern.len()
        )));
    }
    Ok(())
}

pub(super) fn validate_story_replacement_text(replacement: &str) -> Result<(), CommandError> {
    if replacement.len() > MAX_CLIPBOARD_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "replacement text exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    if !is_valid_xml_text(replacement) || replacement.contains(['\r', '\n']) {
        return Err(CommandError::BadRequest(
            "replacement text must be valid XML 1.0 text without CR/LF breaks".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_comment_text_bounds(text: &str) -> Result<(), CommandError> {
    if text.len() > MAX_COMMENT_TEXT_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "comment text exceeds {MAX_COMMENT_TEXT_BYTES} UTF-8 bytes"
        )));
    }
    if !is_valid_xml_text(text) || text.contains('\r') {
        return Err(CommandError::BadRequest(
            "comment text must be valid XML 1.0 text without CR".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_replace_inputs(
    pattern: &str,
    replacement: &str,
    options: &FindOptions,
) -> Result<(), CommandError> {
    validate_find_args(pattern, options)?;
    if options.scope == FindScope::Comments {
        validate_comment_text_bounds(replacement)?;
        if replacement.is_empty()
            && options
                .replace_format
                .as_ref()
                .is_some_and(|f| !f.is_empty())
        {
            return Err(CommandError::BadRequest(
                "formatting replacement is not supported in comment scope".to_owned(),
            ));
        }
    } else {
        validate_story_replacement_text(replacement)?;
    }
    Ok(())
}

pub(super) fn ensure_mutation_allowed(
    pkg: &OoxmlPackage,
    scope: FindScope,
) -> Result<(), CommandError> {
    let prot = read_document_protection(pkg);
    if !prot.enforced {
        return Ok(());
    }
    match prot.edit {
        DocumentProtectionEdit::ReadOnly => {
            Err(CommandError::Rejected(StoreRejection::DocumentProtected))
        }
        DocumentProtectionEdit::Comments if scope != FindScope::Comments => {
            Err(CommandError::Rejected(StoreRejection::DocumentProtected))
        }
        DocumentProtectionEdit::None
        | DocumentProtectionEdit::Comments
        | DocumentProtectionEdit::TrackedChanges
        | DocumentProtectionEdit::Forms => Ok(()),
    }
}

pub(super) fn flush_ime_if_active(session: &mut EditorSession) -> Result<(), CommandError> {
    if session.ime().active().is_some() {
        let _ = session.commit_ime_composition(None)?;
    }
    Ok(())
}

pub(super) fn find_all_internal(
    session: &EditorSession,
    pattern: &str,
    replacement_template: Option<&str>,
    options: &FindOptions,
) -> Result<(Vec<InternalMatch>, bool), CommandError> {
    validate_find_args(pattern, options)?;
    let matcher = SearchMatcher::compile(pattern, options)?;
    let cascade_opt = options
        .find_format
        .as_ref()
        .filter(|f| !f.is_empty())
        .map(|_| session.style_cascade());
    let format_filter = options.find_format.as_ref().filter(|f| !f.is_empty());
    let mut matches = Vec::new();
    let mut truncated = false;
    let mut total_steps = 0usize;

    let story_targets = collect_story_targets(session, options)?;
    for (story, part_id) in story_targets {
        let Some(part) = session.package().part(&part_id) else {
            continue;
        };
        let format_ctx = cascade_opt.as_ref().map(|c| ParaFormatContext {
            cascade: c,
            filter: format_filter,
        });
        let ctx = SearchProjContext {
            story: &story,
            part_id: &part_id,
            mode: session.markup_mode(),
            filter: session.markup_filter(),
            format_ctx,
            replacement_template,
            match_mode: options.match_mode,
            whole_word: options.whole_word,
        };
        if scan_story_part(&ctx, part, &matcher, &mut total_steps, &mut matches)? {
            truncated = true;
            break;
        }
    }

    if !truncated
        && matches!(
            options.scope,
            FindScope::Comments | FindScope::DocumentAndComments
        )
    {
        let comment_ctx = CommentScanContext {
            cascade: cascade_opt.as_deref(),
            format_filter,
            author_filter: options.comment_author.as_deref(),
            matcher: &matcher,
            replacement_template,
            match_mode: options.match_mode,
            whole_word: options.whole_word,
        };
        if scan_comments_matches(
            session.package(),
            &comment_ctx,
            &mut total_steps,
            &mut matches,
        )? {
            truncated = true;
        }
    }

    Ok((matches, truncated))
}

pub(super) fn collect_story_targets(
    session: &EditorSession,
    options: &FindOptions,
) -> Result<Vec<(StoryScope, PartId)>, CommandError> {
    let pkg = session.package();
    match options.scope {
        FindScope::Comments => Ok(Vec::new()),
        FindScope::ActiveStory => {
            let story = options
                .story
                .clone()
                .unwrap_or_else(|| session.selection().story().clone());
            let (part_id, _) = story_part_and_id(pkg, &story).ok_or_else(|| {
                CommandError::BadRequest(format!("missing story part for `{story:?}`"))
            })?;
            Ok(vec![(story, part_id)])
        }
        FindScope::AllStories | FindScope::DocumentAndComments => Ok(collect_all_story_scopes(pkg)),
    }
}

pub(super) fn collect_all_story_scopes(pkg: &OoxmlPackage) -> Vec<(StoryScope, PartId)> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    push_story_if_present(pkg, StoryScope::Body, &mut seen, &mut out);

    let main_id = pkg.main_part_id();
    for rel_type in [REL_TYPE_HEADER, REL_TYPE_FOOTER] {
        for rel in pkg.relationships().for_owner(Some(main_id)) {
            if rel.target_mode == TargetMode::Internal && rel.rel_type == rel_type {
                let scope = StoryScope::HeaderFooter {
                    rel_id: rel.id.clone(),
                };
                push_story_if_present(pkg, scope, &mut seen, &mut out);
            }
        }
    }
    push_story_if_present(
        pkg,
        StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        },
        &mut seen,
        &mut out,
    );
    push_story_if_present(
        pkg,
        StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        },
        &mut seen,
        &mut out,
    );
    out
}

pub(super) fn push_story_if_present(
    pkg: &OoxmlPackage,
    scope: StoryScope,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<(StoryScope, PartId)>,
) {
    if let Some((part_id, _)) = story_part_and_id(pkg, &scope)
        && seen.insert(part_name_key(part_id.as_str()))
    {
        out.push((scope, part_id));
    }
}

pub(super) fn scan_story_part(
    ctx: &SearchProjContext<'_>,
    part: &OoxmlPart,
    matcher: &SearchMatcher<'_>,
    total_steps: &mut usize,
    out: &mut Vec<InternalMatch>,
) -> Result<bool, CommandError> {
    let mut para_entries = Vec::new();
    collect_visible_story_paragraphs_for_mode(
        &part.root,
        0,
        BlockDelContext::default(),
        ctx.mode,
        ctx.filter,
        &mut para_entries,
    );
    for (pid, allow_del) in para_entries {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let remaining = MAX_FIND_MATCHES.saturating_sub(out.len());
        if scan_paragraph_matches(ctx, para, allow_del, matcher, remaining, total_steps, out)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn find_comments_part(pkg: &OoxmlPackage) -> Option<&OoxmlPart> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_COMMENTS
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    PartId::new("word/comments.xml")
        .ok()
        .and_then(|id| pkg.part(&id))
}

pub(super) fn scan_comments_matches(
    pkg: &OoxmlPackage,
    ctx: &CommentScanContext<'_>,
    total_steps: &mut usize,
    out: &mut Vec<InternalMatch>,
) -> Result<bool, CommandError> {
    let Some(comments_part) = find_comments_part(pkg) else {
        return Ok(false);
    };
    let elem_by_id = index_comment_elements(comments_part);
    let author_filter = ctx.author_filter.map(str::trim).filter(|s| !s.is_empty());

    for summary in list_comments(pkg) {
        if let Some(expected_author) = author_filter
            && summary.author.trim() != expected_author
        {
            continue;
        }
        let Some(comment_elem) = elem_by_id.get(summary.id.as_str()).copied() else {
            continue;
        };
        let para_id = first_comment_para_id(comment_elem);
        let map = build_comment_searchable_map(&summary.text, comment_elem, ctx);
        let remaining = MAX_FIND_MATCHES.saturating_sub(out.len());
        let mut raw_hits = Vec::new();
        let hit_cap = scan_map_matches(
            &CommentMatchTarget {
                part_id: &comments_part.part_id,
                paragraph_id: para_id,
                comment_id: &summary.id,
                comment_author: &summary.author,
                ctx,
            },
            &map,
            remaining,
            total_steps,
            &mut raw_hits,
        )?;
        out.extend(raw_hits);
        if hit_cap {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn index_comment_elements(comments_part: &OoxmlPart) -> BTreeMap<&str, &OoxmlElement> {
    let mut map = BTreeMap::new();
    for child in &comments_part.root.children {
        if let Some(elem) = child.as_element()
            && elem.kind == NodeKind::Comment
            && let Some(id) = elem.wml_attr("id")
        {
            map.entry(id).or_insert(elem.as_ref());
        }
    }
    map
}

pub(super) fn first_comment_para_id(comment_elem: &OoxmlElement) -> NodeId {
    comment_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)
        .map_or(comment_elem.id, |p| p.id)
}

pub(super) fn build_comment_searchable_map(
    summary_text: &str,
    comment_elem: &OoxmlElement,
    ctx: &CommentScanContext<'_>,
) -> VisibleParagraphMap {
    let Some(filter) = ctx.format_filter else {
        return plain_visible_map(summary_text);
    };
    let Some(cascade) = ctx.cascade else {
        return plain_visible_map(summary_text);
    };
    let paras: Vec<&OoxmlElement> = comment_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::Paragraph)
        .map(std::ops::Deref::deref)
        .collect();
    if paras.is_empty() {
        return plain_visible_map(summary_text);
    }

    let mut searchable = String::with_capacity(summary_text.len());
    let mut mapped_u16 = vec![0usize; 1];
    let mut synth_sentinel_bytes = BTreeSet::new();
    let mut matching_byte_spans = Vec::new();
    let mut cursor_u16 = 0usize;
    let mut any_para_matched = false;

    for (idx, para) in paras.iter().enumerate() {
        let p_resolved = resolve_para_for_mode(cascade, para, MarkupViewMode::NoMarkup);
        let para_ok = filter.matches_paragraph(&p_resolved);
        if para_ok {
            any_para_matched = true;
        }
        if idx > 0 {
            let mut sep_state = SearchWalkState {
                mode: MarkupViewMode::NoMarkup,
                filter: &MarkupFilter::default(),
                searchable: &mut searchable,
                mapped_u16: &mut mapped_u16,
                synth_sentinel_bytes: &mut synth_sentinel_bytes,
                matching_byte_spans: &mut matching_byte_spans,
                cursor_u16: &mut cursor_u16,
                collect_spans: false,
                format_ctx: None,
                para_resolved: None,
            };
            push_char_mapped(&mut sep_state, '\n', false, false);
        }
        let para_fmt = ParaFormatContext {
            cascade,
            filter: para_ok.then_some(filter),
        };
        let mut state = SearchWalkState {
            mode: MarkupViewMode::NoMarkup,
            filter: &MarkupFilter::default(),
            searchable: &mut searchable,
            mapped_u16: &mut mapped_u16,
            synth_sentinel_bytes: &mut synth_sentinel_bytes,
            matching_byte_spans: &mut matching_byte_spans,
            cursor_u16: &mut cursor_u16,
            collect_spans: para_ok,
            format_ctx: para_ok.then_some(&para_fmt),
            para_resolved: para_ok.then_some(&p_resolved),
        };
        let base_run_ok = para_ok
            && (!filter.has_run_criteria()
                || filter.matches_run(&p_resolved.default_run_style, None));
        walk_searchable_inline(&para.children, 0, false, false, base_run_ok, &mut state);
    }

    VisibleParagraphMap {
        projected_full: summary_text.to_owned(),
        searchable,
        orig_byte_to_proj_u16: mapped_u16,
        has_vanish_or_synth: !synth_sentinel_bytes.is_empty(),
        synth_sentinel_bytes,
        matching_byte_spans,
        has_run_filter: true,
        para_matches: any_para_matched,
    }
}

pub(super) fn plain_visible_map(text: &str) -> VisibleParagraphMap {
    let orig_byte_to_proj_u16 = compute_utf16_prefix_map(text);
    VisibleParagraphMap {
        projected_full: text.to_owned(),
        searchable: text.to_owned(),
        orig_byte_to_proj_u16,
        has_vanish_or_synth: false,
        synth_sentinel_bytes: BTreeSet::new(),
        matching_byte_spans: Vec::new(),
        has_run_filter: false,
        para_matches: true,
    }
}
