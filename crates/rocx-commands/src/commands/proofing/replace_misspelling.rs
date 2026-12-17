use super::{
    BTreeMap, BTreeSet, CaretPosition, CollectedLangSpan, CommandError, DocumentProtectionEdit,
    DocumentSelection, EditorSession, EngineError, LangScanTarget, LanguageTag,
    MAX_DICTIONARY_BYTES, Map, NodeId, NoteKind, OoxmlPackage, ParagraphProofRun, ProofCategory,
    ProofSpan, REL_TYPE_FOOTER, REL_TYPE_HEADER, RunLanguagePatch, StoryScope, StyleOp,
    TransactionOptions, TreeDocOp, Value, build_language_short_badges, check_selection_editable,
    collect_all_proof_spans, collect_story_paragraphs, enabled_state, extract_paragraph_proof_runs,
    json, localized_disabled, normalize_bcp47_tag, obj_or_empty, opt_bool, opt_node_id, opt_str,
    opt_usize, parse_double_opt_str, parse_strict_language_tag, read_document_protection,
    read_hyphenation_settings, read_sandboxed_utf8_dict, read_tracking_settings,
    reject_unknown_keys, req_str, resolve_document_main_language, resolve_target_word,
    serialize_proof_span, story_part_and_id, u32_to_usize, validate_opt_lang_tag,
};

pub(super) fn can_always(_session: &EditorSession) -> super::super::CanExecuteState {
    enabled_state(false)
}

pub(super) fn can_replace(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    enabled_state(false)
}

pub(super) fn can_set_hyphenation(session: &EditorSession) -> super::super::CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced && prot.edit != DocumentProtectionEdit::None {
        return localized_disabled(session, "disabledReason.viewing");
    }
    let tracking = read_tracking_settings(session.package());
    if tracking.track_revisions || tracking.restricted_to_tracked_changes {
        return localized_disabled(session, "disabledReason.trackedOnly");
    }
    enabled_state(read_hyphenation_settings(session.package()).auto_hyphenation)
}

pub(super) fn resolve_span_language_from_runs(
    runs: &[ParagraphProofRun],
    utf16_start: u32,
) -> LanguageTag {
    let mut cursor = 0u32;
    let mut fallback: Option<&str> = None;
    for run in runs {
        if fallback.is_none() {
            fallback = run.lang.as_deref();
        }
        let len = u32::try_from(run.text.encode_utf16().count()).unwrap_or(u32::MAX);
        let end = cursor.saturating_add(len);
        if utf16_start >= cursor
            && utf16_start < end
            && let Some(tag) = run.lang.as_deref()
        {
            return LanguageTag::parse(tag);
        }
        cursor = end;
    }
    LanguageTag::parse(fallback.unwrap_or("en-US"))
}

pub(super) fn hydrate_spelling_suggestions(
    session: &mut EditorSession,
    spans: &mut [ProofSpan],
    max_hydrated_spans: usize,
) {
    let active_story = session.selection().story().clone();
    let mut para_runs_cache: BTreeMap<NodeId, Vec<ParagraphProofRun>> = BTreeMap::new();
    let mut hydrated = 0usize;

    for sp in spans.iter_mut() {
        if hydrated >= max_hydrated_spans {
            break;
        }
        if sp.category != ProofCategory::Spelling
            || sp.code != "spelling.unknown_word"
            || !sp.suggestions.is_empty()
        {
            continue;
        }
        let Some(word) = sp
            .message
            .strip_prefix("Unknown word \"")
            .and_then(|rest| rest.strip_suffix('"'))
        else {
            continue;
        };
        let runs = para_runs_cache.entry(sp.paragraph_id).or_insert_with(|| {
            extract_paragraph_proof_runs(session, &active_story, sp.paragraph_id)
                .or_else(|_| {
                    extract_paragraph_proof_runs(session, &StoryScope::Body, sp.paragraph_id)
                })
                .unwrap_or_default()
        });
        let lang = resolve_span_language_from_runs(runs, sp.utf16_start);
        sp.suggestions = session.proof_mut().suggest_word(word, &lang);
        hydrated += 1;
    }
}

pub(super) fn exec_check_document(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let mut spans = collect_all_proof_spans(session)?;
    hydrate_spelling_suggestions(session, &mut spans, 256);
    let serialized: Vec<Value> = spans.iter().map(serialize_proof_span).collect();
    Ok((false, json!({ "spans": serialized })))
}

pub(super) fn exec_suggestions_at_caret(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let ordered = session.ordered_selection();
    let target_para = ordered.start.paragraph_id;
    let offset = ordered.start.utf16_offset;
    let spans = collect_all_proof_spans(session)?;
    let mut matching: Vec<ProofSpan> = spans
        .into_iter()
        .filter(|sp| {
            sp.paragraph_id == target_para && offset >= sp.utf16_start && offset <= sp.utf16_end
        })
        .collect();
    let max_hydrated = matching.len();
    hydrate_spelling_suggestions(session, &mut matching, max_hydrated);
    let mut suggestions: Vec<String> = Vec::new();
    let mut seen = BTreeSet::new();
    for sp in &matching {
        for s in &sp.suggestions {
            if seen.insert(s.clone()) {
                suggestions.push(s.clone());
            }
        }
    }
    let serialized: Vec<Value> = matching.iter().map(serialize_proof_span).collect();
    Ok((
        false,
        json!({ "spans": serialized, "suggestions": suggestions }),
    ))
}

pub(super) fn exec_replace_misspelling(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let replacement = super::super::req_str(map, "replacement")?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let part_id = ordered.start.part_id.clone();

    let (paragraph_id, start_proj, end_proj) = match (
        opt_node_id(map, "paragraphId")?,
        opt_usize(map, "start")?,
        opt_usize(map, "end")?,
    ) {
        (pid, Some(s), Some(e)) => (pid.unwrap_or(ordered.start.paragraph_id), s, e),
        _ => {
            let spans = collect_all_proof_spans(session)?;
            let found = spans
                .into_iter()
                .find(|sp| {
                    sp.paragraph_id == ordered.start.paragraph_id
                        && ordered.start.utf16_offset >= sp.utf16_start
                        && ordered.start.utf16_offset <= sp.utf16_end
                })
                .ok_or_else(|| {
                    CommandError::BadRequest(
                        "no misspelling span at caret and explicit start/end not provided"
                            .to_owned(),
                    )
                })?;
            (
                found.paragraph_id,
                u32_to_usize(found.utf16_start),
                u32_to_usize(found.utf16_end),
            )
        }
    };

    if start_proj >= end_proj {
        return Err(CommandError::BadRequest(
            "misspelling span `start` must be less than `end`".to_owned(),
        ));
    }

    let final_ranges =
        session.projected_to_final_ranges(&story, paragraph_id, start_proj, end_proj);
    let Some(&(first_start, _)) = final_ranges.first() else {
        return Err(CommandError::BadRequest(
            "misspelling span lies outside live paragraph text".to_owned(),
        ));
    };
    let mut ops: Vec<TreeDocOp> = final_ranges
        .into_iter()
        .rev()
        .filter(|&(fs, fe)| fs < fe)
        .map(|(fs, fe)| TreeDocOp::DeleteText {
            paragraph_id,
            start: fs,
            end: fe,
        })
        .collect();
    if !replacement.is_empty() {
        ops.push(TreeDocOp::InsertText {
            paragraph_id,
            offset: first_start,
            text: replacement.to_owned(),
        });
    }
    session.transact_story(story.clone(), ops, TransactionOptions::interactive())?;
    let next_final = first_start.saturating_add(replacement.encode_utf16().count());
    let next_off = session.final_to_projected_offset(&story, paragraph_id, next_final);
    session.set_selection(DocumentSelection::collapsed(
        story,
        CaretPosition {
            part_id,
            paragraph_id,
            utf16_offset: next_off,
        },
    ))?;
    Ok((true, json!({ "utf16Offset": next_off })))
}

pub(super) fn exec_ignore_word(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let word = resolve_target_word(session, opt_str(map, "word")?)?;
    let inserted = session.proof_mut().ignore_word(&word);
    Ok((inserted, json!({ "word": word, "added": inserted })))
}

pub(super) fn exec_add_custom_word(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let word = resolve_target_word(session, opt_str(map, "word")?)?;
    let inserted = session.proof_mut().add_custom_word(&word);
    Ok((inserted, json!({ "word": word, "added": inserted })))
}

pub(super) fn exec_set_document_language(
    session: &mut EditorSession,
    map: &serde_json::Map<String, Value>,
    patch: &RunLanguagePatch,
) -> Result<(bool, Value), CommandError> {
    if map.contains_key("paragraphId")
        || map.contains_key("start")
        || map.contains_key("end")
        || map.contains_key("spans")
    {
        return Err(CommandError::BadRequest(
            "`paragraphId`, `start`, `end`, and `spans` cannot be combined with `scope: \"document\"`"
                .to_owned(),
        ));
    }
    let op = TreeDocOp::SetDocumentLanguage {
        lang: patch.lang.clone(),
        east_asia: patch.east_asia.clone(),
        bidi: patch.bidi.clone(),
        no_proof: patch.no_proof,
    };
    let updates_doc_defaults =
        patch.lang.is_some() || patch.east_asia.is_some() || patch.bidi.is_some();
    if !updates_doc_defaults {
        let change =
            session.transact_story(StoryScope::Body, [op], TransactionOptions::interactive())?;
        let updated_count = change.dirty_nodes.len();
        return Ok((
            updated_count > 0,
            json!({ "scope": "document", "paragraphsUpdated": updated_count }),
        ));
    }
    let (updated_count, updated_defaults) = session.commit_multi_step_tx(|s| {
        let tx_opts = TransactionOptions {
            records_history: false,
            ..TransactionOptions::interactive()
        };
        let change = s.transact_story(StoryScope::Body, [op], tx_opts.clone())?;
        let style_change = s.apply_style_op(
            StyleOp::SetDocDefaultsLanguage {
                lang: patch.lang.clone(),
                east_asia: patch.east_asia.clone(),
                bidi: patch.bidi.clone(),
            },
            tx_opts,
        )?;
        let defaults_changed = style_change.from_revision != style_change.to_revision
            || !style_change.touched_parts.is_empty();
        Ok((change.dirty_nodes.len(), defaults_changed))
    })?;
    Ok((
        updated_count > 0 || updated_defaults,
        json!({ "scope": "document", "paragraphsUpdated": updated_count }),
    ))
}

pub(super) fn collect_all_language_stories(pkg: &OoxmlPackage) -> Vec<(StoryScope, &'static str)> {
    let mut stories = vec![(StoryScope::Body, "body")];
    for rel in pkg.relationships().for_owner(Some(pkg.main_part_id())) {
        if rel.rel_type == REL_TYPE_HEADER {
            stories.push((
                StoryScope::HeaderFooter {
                    rel_id: rel.id.clone(),
                },
                "header",
            ));
        } else if rel.rel_type == REL_TYPE_FOOTER {
            stories.push((
                StoryScope::HeaderFooter {
                    rel_id: rel.id.clone(),
                },
                "footer",
            ));
        }
    }
    stories.push((
        StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        },
        "footnote",
    ));
    stories.push((
        StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        },
        "endnote",
    ));
    stories
}

pub(super) fn resolve_story_from_obj(
    session: &EditorSession,
    map: &Map<String, Value>,
) -> Result<Option<StoryScope>, CommandError> {
    if let Some(raw_story) = map.get("story")
        && !raw_story.is_null()
    {
        let scope = serde_json::from_value::<StoryScope>(raw_story.clone())
            .map_err(|e| CommandError::BadRequest(format!("invalid `story`: {e}")))?;
        return Ok(Some(scope));
    }
    if let Some(part_id_str) = opt_str(map, "partId")? {
        for (scope, _) in collect_all_language_stories(session.package()) {
            if story_part_and_id(session.package(), &scope)
                .is_some_and(|(pid, _)| pid.as_str() == part_id_str)
            {
                return Ok(Some(scope));
            }
        }
        return Err(CommandError::BadRequest(format!(
            "unknown story `partId` `{part_id_str}`"
        )));
    }
    Ok(None)
}

pub(super) fn exec_set_run_language(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let lang = validate_opt_lang_tag(parse_double_opt_str(map, "lang")?)?;
    let east_asia = validate_opt_lang_tag(parse_double_opt_str(map, "eastAsia")?)?;
    let bidi = validate_opt_lang_tag(parse_double_opt_str(map, "bidi")?)?;
    let no_proof = opt_bool(map, "noProof")?;

    if lang.is_none() && east_asia.is_none() && bidi.is_none() && no_proof.is_none() {
        return Err(CommandError::BadRequest(
            "proof.setRunLanguage requires at least one of `lang`, `eastAsia`, `bidi`, or `noProof`"
                .to_owned(),
        ));
    }
    let scope = opt_str(map, "scope")?.unwrap_or("selection");
    let patch = RunLanguagePatch {
        lang,
        east_asia,
        bidi,
        no_proof,
    };
    match scope {
        "selection" => {}
        "document" => return exec_set_document_language(session, map, &patch),
        other => {
            return Err(CommandError::BadRequest(format!(
                "invalid scope `{other}`: expected `selection` or `document`"
            )));
        }
    }

    if let Some(raw_spans) = map.get("spans")
        && !raw_spans.is_null()
    {
        return exec_set_run_language_batch(session, map, raw_spans, &patch);
    }

    let story = resolve_story_from_obj(session, map)?
        .unwrap_or_else(|| session.selection().story().clone());
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let (start_proj, end_proj) = match (opt_usize(map, "start")?, opt_usize(map, "end")?) {
        (Some(s), Some(e)) => (s, e),
        (None, None) => {
            if is_collapsed || ordered.start.paragraph_id != ordered.end.paragraph_id {
                return Err(CommandError::BadRequest(
                    "select a non-empty single-paragraph range or provide `paragraphId`, `start`, `end`"
                        .to_owned(),
                ));
            }
            (
                u32_to_usize(ordered.start.utf16_offset),
                u32_to_usize(ordered.end.utf16_offset),
            )
        }
        _ => {
            return Err(CommandError::BadRequest(
                "`start` and `end` must both be provided".to_owned(),
            ));
        }
    };
    if start_proj >= end_proj {
        return Err(CommandError::BadRequest(
            "`start` must be less than `end`".to_owned(),
        ));
    }
    let ops = build_span_language_ops(session, &story, paragraph_id, start_proj, end_proj, &patch)?;
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({ "scope": "selection" })))
}

pub(super) fn build_span_language_ops(
    session: &EditorSession,
    story: &StoryScope,
    paragraph_id: NodeId,
    start_proj: usize,
    end_proj: usize,
    patch: &RunLanguagePatch,
) -> Result<Vec<TreeDocOp>, CommandError> {
    let final_ranges = session.projected_to_final_ranges(story, paragraph_id, start_proj, end_proj);
    let ops: Vec<TreeDocOp> = final_ranges
        .into_iter()
        .filter(|&(fs, fe)| fs < fe)
        .map(|(start, end)| TreeDocOp::SetRunLanguage {
            paragraph_id,
            start,
            end,
            lang: patch.lang.clone(),
            east_asia: patch.east_asia.clone(),
            bidi: patch.bidi.clone(),
            no_proof: patch.no_proof,
        })
        .collect();
    if ops.is_empty() {
        return Err(CommandError::BadRequest(
            "selected range lies outside live paragraph text".to_owned(),
        ));
    }
    Ok(ops)
}

pub(super) fn exec_set_run_language_batch(
    session: &mut EditorSession,
    map: &Map<String, Value>,
    raw_spans: &Value,
    patch: &RunLanguagePatch,
) -> Result<(bool, Value), CommandError> {
    if map.contains_key("paragraphId") || map.contains_key("start") || map.contains_key("end") {
        return Err(CommandError::BadRequest(
            "`spans` cannot be combined with `paragraphId`, `start`, or `end`".to_owned(),
        ));
    }
    let items = raw_spans
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`spans` must be an array".to_owned()))?;
    if items.is_empty() {
        return Ok((false, json!({ "scope": "spans", "updatedSpans": 0 })));
    }
    let default_story = resolve_story_from_obj(session, map)?
        .unwrap_or_else(|| session.selection().story().clone());
    let mut grouped: BTreeMap<String, (StoryScope, Vec<TreeDocOp>)> = BTreeMap::new();
    for item in items {
        let obj = item.as_object().ok_or_else(|| {
            CommandError::BadRequest("each span entry must be an object".to_owned())
        })?;
        let story = resolve_story_from_obj(session, obj)?.unwrap_or_else(|| default_story.clone());
        let pid = opt_node_id(obj, "paragraphId")?.ok_or_else(|| {
            CommandError::BadRequest("each span entry requires `paragraphId`".to_owned())
        })?;
        let start = opt_usize(obj, "start")?.ok_or_else(|| {
            CommandError::BadRequest("each span entry requires `start`".to_owned())
        })?;
        let end = opt_usize(obj, "end")?
            .ok_or_else(|| CommandError::BadRequest("each span entry requires `end`".to_owned()))?;
        if start >= end {
            return Err(CommandError::BadRequest(
                "each span entry requires `start < end`".to_owned(),
            ));
        }
        let ops = build_span_language_ops(session, &story, pid, start, end, patch)?;
        let story_key = serde_json::to_string(&story).unwrap_or_default();
        let entry = grouped
            .entry(story_key)
            .or_insert_with(|| (story, Vec::new()));
        entry.1.extend(ops);
    }
    if grouped.len() == 1 {
        let (_, (story, ops)) = grouped.into_iter().next().expect("single story");
        session.transact_story(story, ops, TransactionOptions::interactive())?;
    } else {
        session.commit_multi_step_tx(|s| {
            let tx_opts = TransactionOptions {
                records_history: false,
                ..TransactionOptions::interactive()
            };
            for (_, (story, ops)) in grouped {
                s.transact_story(story, ops, tx_opts.clone())?;
            }
            Ok(())
        })?;
    }
    Ok((
        true,
        json!({ "scope": "spans", "updatedSpans": items.len() }),
    ))
}

pub(super) fn truncate_fragment(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count <= max_chars {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

pub(super) fn collect_paragraph_foreign_spans(
    session: &EditorSession,
    target: &LangScanTarget<'_>,
    pid: NodeId,
    detected_languages: &mut BTreeMap<String, usize>,
    out_spans: &mut Vec<CollectedLangSpan>,
) {
    let Ok(runs) = extract_paragraph_proof_runs(session, target.scope, pid) else {
        return;
    };
    let mut open: Option<CollectedLangSpan> = None;
    for r in runs {
        if r.utf16_len == 0 || r.text.is_empty() {
            continue;
        }
        let char_count = r.text.chars().filter(|c| !c.is_whitespace()).count();
        let norm_lang = r
            .lang
            .as_deref()
            .map(normalize_bcp47_tag)
            .unwrap_or_else(|| target.main_language.to_owned());
        if char_count > 0 {
            *detected_languages.entry(norm_lang.clone()).or_insert(0) += char_count;
        } else if norm_lang != target.main_language {
            detected_languages.entry(norm_lang.clone()).or_insert(0);
        }
        if norm_lang == target.main_language {
            flush_open_lang_span(&mut open, out_spans);
            continue;
        }
        let r_start = r.utf16_start;
        let r_end = r_start.saturating_add(r.utf16_len);
        match &mut open {
            Some(cur) if cur.language == norm_lang && cur.utf16_end == r_start => {
                cur.utf16_end = r_end;
                cur.text.push_str(&r.text);
            }
            _ => {
                flush_open_lang_span(&mut open, out_spans);
                open = Some(CollectedLangSpan {
                    story: target.scope.clone(),
                    part_id: target.part_id_str.to_owned(),
                    story_kind: target.story_kind,
                    paragraph_id: pid.0,
                    utf16_start: r_start,
                    utf16_end: r_end,
                    language: norm_lang,
                    text: r.text,
                });
            }
        }
    }
    flush_open_lang_span(&mut open, out_spans);
}

pub(super) fn flush_open_lang_span(
    open: &mut Option<CollectedLangSpan>,
    out_spans: &mut Vec<CollectedLangSpan>,
) {
    let Some(mut span) = open.take() else {
        return;
    };
    if span.utf16_start >= span.utf16_end {
        return;
    }
    span.text = truncate_fragment(&span.text, 120);
    out_spans.push(span);
}

pub(super) fn exec_list_language_spans(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;

    let main_language = resolve_document_main_language(session.package());
    let mut detected_languages: BTreeMap<String, usize> = BTreeMap::new();
    let mut raw_spans: Vec<CollectedLangSpan> = Vec::new();

    let stories = collect_all_language_stories(session.package());
    for (scope, story_kind) in stories {
        let Some((part_id, part)) = story_part_and_id(session.package(), &scope) else {
            continue;
        };
        let part_id_str = part_id.as_str().to_owned();
        let target = LangScanTarget {
            scope: &scope,
            part_id_str: &part_id_str,
            story_kind,
            main_language: &main_language,
        };
        for pid in collect_story_paragraphs(part) {
            collect_paragraph_foreign_spans(
                session,
                &target,
                pid,
                &mut detected_languages,
                &mut raw_spans,
            );
        }
    }

    let mut foreign_langs: BTreeSet<String> = BTreeSet::new();
    for sp in &raw_spans {
        foreign_langs.insert(sp.language.clone());
    }
    let sorted_foreign: Vec<String> = foreign_langs.into_iter().collect();
    let badges = build_language_short_badges(&sorted_foreign);
    let color_indices: BTreeMap<String, usize> = sorted_foreign
        .iter()
        .enumerate()
        .map(|(idx, tag)| (tag.clone(), idx))
        .collect();

    let spans_json: Vec<Value> = raw_spans
        .into_iter()
        .map(|sp| {
            let short_tag = badges
                .get(&sp.language)
                .cloned()
                .unwrap_or_else(|| sp.language.to_ascii_uppercase());
            let color_index = color_indices.get(&sp.language).copied().unwrap_or(0);
            json!({
                "story": sp.story,
                "partId": sp.part_id,
                "storyKind": sp.story_kind,
                "paragraphId": sp.paragraph_id,
                "utf16Start": sp.utf16_start,
                "utf16End": sp.utf16_end,
                "language": sp.language,
                "shortTag": short_tag,
                "colorIndex": color_index,
                "textFragment": sp.text,
            })
        })
        .collect();

    Ok((
        false,
        json!({
            "mainLanguage": main_language,
            "hasMultipleLanguages": !spans_json.is_empty(),
            "detectedLanguages": detected_languages,
            "spans": spans_json,
        }),
    ))
}

pub(super) fn exec_list_dictionaries(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let packs = session.proof().list_dictionary_packs();
    Ok((false, json!({ "packs": packs })))
}

pub(super) fn exec_install_dictionary(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["language", "affPath", "dicPath", "affText", "dicText"],
    )?;
    let lang = parse_strict_language_tag(req_str(map, "language")?)?;
    let (aff, dic) = read_install_dictionary_inputs(session, map)?;
    let info = session
        .proof_mut()
        .install_user_dictionary(lang, &aff, &dic)?;
    Ok((true, json!({ "pack": info })))
}

pub(super) fn read_install_dictionary_inputs(
    session: &EditorSession,
    map: &Map<String, Value>,
) -> Result<(String, String), CommandError> {
    let aff_path = opt_str(map, "affPath")?;
    let dic_path = opt_str(map, "dicPath")?;
    let aff_text = opt_str(map, "affText")?;
    let dic_text = opt_str(map, "dicText")?;

    let has_paths = aff_path.is_some() || dic_path.is_some();
    let has_texts = aff_text.is_some() || dic_text.is_some();
    if has_paths == has_texts {
        return Err(CommandError::BadRequest(
            "proof.installDictionary requires either (`affPath`, `dicPath`) or (`affText`, `dicText`)"
                .to_owned(),
        ));
    }

    let (aff, dic) = if has_paths {
        let (Some(ap), Some(dp)) = (aff_path, dic_path) else {
            return Err(CommandError::BadRequest(
                "both `affPath` and `dicPath` are required".to_owned(),
            ));
        };
        if ap.trim().is_empty() || dp.trim().is_empty() {
            return Err(CommandError::BadRequest(
                "`affPath` and `dicPath` must be non-empty".to_owned(),
            ));
        }
        (
            read_sandboxed_utf8_dict(session, ap)?,
            read_sandboxed_utf8_dict(session, dp)?,
        )
    } else {
        let (Some(at), Some(dt)) = (aff_text, dic_text) else {
            return Err(CommandError::BadRequest(
                "both `affText` and `dicText` are required".to_owned(),
            ));
        };
        if at.trim().is_empty() || dt.trim().is_empty() {
            return Err(CommandError::BadRequest(
                "`affText` and `dicText` must be non-empty".to_owned(),
            ));
        }
        if at.len() > MAX_DICTIONARY_BYTES || dt.len() > MAX_DICTIONARY_BYTES {
            return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                format!("dictionary text exceeds MAX_DICTIONARY_BYTES ({MAX_DICTIONARY_BYTES})"),
            )));
        }
        (at.to_owned(), dt.to_owned())
    };

    let combined = aff.len().saturating_add(dic.len());
    if combined > MAX_DICTIONARY_BYTES {
        return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
            format!(
                "dictionary size {combined} bytes exceeds MAX_DICTIONARY_BYTES ({MAX_DICTIONARY_BYTES})"
            ),
        )));
    }
    Ok((aff, dic))
}
