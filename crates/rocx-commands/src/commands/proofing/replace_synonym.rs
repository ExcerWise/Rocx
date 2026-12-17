use super::{
    BTreeSet, CaretPosition, CommandError, DocumentSelection, EditorSession,
    HyphenationAcrossPageRule, HyphenationSettings, LanguageToolConfig, LifecycleOp,
    LoopbackHttpTransport, MAX_DICTIONARY_BYTES, MAX_DISABLED_RULES_COUNT, Map, MarkupWalkOptions,
    NodeId, ParagraphProofRun, Path, ProofRuleConfig, ProofRunInput, SelectionMark, StoryScope,
    TrackedAuthoringEngine, TransactionOptions, TreeDocOp, UnicodeSegmentation, Value,
    WordSpacingControl, apply_query_casing, block_del_context_in_part, build_cascade,
    builtin_rule_metadata, check_paragraph_with_languagetool, check_paragraphs_unprotected,
    find_element_in_part, hash_paragraph_runs, json, layout_extract_paragraph_proof_runs,
    obj_or_empty, opt_bool, opt_node_id, opt_str, opt_u32, opt_u64, opt_usize,
    parse_strict_language_tag, read_hyphenation_settings, read_sandboxed_regular_file,
    reject_unknown_keys, req_str, resolve_caret_run_language, resolve_para_with_cascade,
    serialize_proof_span, slice_utf16, story_part, story_part_and_id, u32_to_usize,
    validate_languagetool_endpoint, validate_non_empty_proof_text, walk_paragraph_inlines_for_mode,
};

pub(super) fn read_sandboxed_utf8_dict(
    session: &EditorSession,
    raw: &str,
) -> Result<String, CommandError> {
    let (_, bytes) = read_sandboxed_regular_file(
        session.sandbox(),
        Path::new(raw.trim()),
        MAX_DICTIONARY_BYTES,
    )?;
    String::from_utf8(bytes).map_err(|_| {
        CommandError::BadRequest(format!("dictionary file `{raw}` is not valid UTF-8"))
    })
}

pub(super) fn exec_remove_dictionary(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["language"])?;
    let lang = parse_strict_language_tag(req_str(map, "language")?)?;
    let removed = session.proof_mut().remove_user_dictionary(&lang)?;
    Ok((
        removed,
        json!({ "language": lang.as_str(), "removed": removed }),
    ))
}

pub(super) fn exec_list_custom_words(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let words: Vec<String> = session
        .proof()
        .custom_dictionary()
        .words()
        .iter()
        .cloned()
        .collect();
    Ok((false, json!({ "words": words })))
}

pub(super) fn exec_remove_custom_word(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["word"])?;
    let word = validate_non_empty_proof_text(req_str(map, "word")?, "custom word")?;
    let removed = session.proof_mut().remove_custom_word(&word);
    Ok((removed, json!({ "word": word, "removed": removed })))
}

pub(super) fn exec_get_grammar_config(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let config = session.proof().rule_config();
    let language_tool = session.proof().languagetool_config();
    let rules = builtin_rule_metadata();
    Ok((
        false,
        json!({
            "config": config,
            "languageTool": language_tool,
            "rules": rules,
        }),
    ))
}

pub(super) fn exec_set_grammar_config(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "checkSpelling",
            "checkGrammar",
            "checkStyle",
            "disabledRules",
            "languageTool",
        ],
    )?;
    if map.is_empty() {
        return Err(CommandError::BadRequest(
            "proof.setGrammarConfig requires at least one configuration field".to_owned(),
        ));
    }

    let next_rules = parse_rule_config_patch(map, session.proof().rule_config())?;
    let next_lt = parse_languagetool_patch(map, session.proof().languagetool_config())?;
    if let Some(ref lt_cfg) = next_lt {
        lt_cfg.validate()?;
        if lt_cfg.enabled {
            validate_languagetool_endpoint(lt_cfg)?;
        }
    }

    let mut changed = false;
    if let Some(lt_cfg) = next_lt {
        if *session.proof().languagetool_config() != lt_cfg {
            changed = true;
        }
        session.proof_mut().set_languagetool_config(lt_cfg)?;
    }
    if *session.proof().rule_config() != next_rules {
        changed = true;
        session.proof_mut().set_rule_config(next_rules);
    }

    Ok((
        changed,
        json!({
            "config": session.proof().rule_config(),
            "languageTool": session.proof().languagetool_config(),
        }),
    ))
}

pub(super) fn parse_rule_config_patch(
    map: &Map<String, Value>,
    base: &ProofRuleConfig,
) -> Result<ProofRuleConfig, CommandError> {
    let mut next = base.clone();
    if let Some(v) = opt_bool(map, "checkSpelling")? {
        next.check_spelling = v;
    }
    if let Some(v) = opt_bool(map, "checkGrammar")? {
        next.check_grammar = v;
    }
    if let Some(v) = opt_bool(map, "checkStyle")? {
        next.check_style = v;
    }
    if let Some(raw_rules) = map.get("disabledRules")
        && !raw_rules.is_null()
    {
        next.disabled_rules = parse_disabled_rules_array(raw_rules)?;
    }
    Ok(next)
}

pub(super) fn parse_disabled_rules_array(raw: &Value) -> Result<BTreeSet<String>, CommandError> {
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`disabledRules` must be an array".to_owned()))?;
    if arr.len() > MAX_DISABLED_RULES_COUNT {
        return Err(CommandError::BadRequest(format!(
            "`disabledRules` exceeds {MAX_DISABLED_RULES_COUNT} entries"
        )));
    }
    let mut rules = BTreeSet::new();
    for item in arr {
        let s = item.as_str().ok_or_else(|| {
            CommandError::BadRequest("each entry in `disabledRules` must be a string".to_owned())
        })?;
        rules.insert(validate_non_empty_proof_text(s, "ruleId")?);
    }
    Ok(rules)
}

pub(super) fn parse_languagetool_patch(
    map: &Map<String, Value>,
    base: &LanguageToolConfig,
) -> Result<Option<LanguageToolConfig>, CommandError> {
    let Some(raw) = map.get("languageTool") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let lt_map = raw.as_object().ok_or_else(|| {
        CommandError::BadRequest("`languageTool` must be a JSON object".to_owned())
    })?;
    reject_unknown_keys(
        lt_map,
        &[
            "enabled",
            "endpoint",
            "allowRemote",
            "allow_remote",
            "timeoutMs",
            "timeout_ms",
        ],
    )?;

    let mut next = base.clone();
    if let Some(enabled) = opt_bool(lt_map, "enabled")? {
        next.enabled = enabled;
    }
    if let Some(endpoint) = opt_str(lt_map, "endpoint")? {
        next.endpoint = endpoint.trim().to_owned();
    }
    if let Some(allow_remote) = parse_camel_or_snake_bool(lt_map, "allowRemote", "allow_remote")? {
        next.allow_remote = allow_remote;
    }
    if let Some(timeout_ms) = parse_camel_or_snake_u32(lt_map, "timeoutMs", "timeout_ms")? {
        next.timeout_ms = timeout_ms;
    }
    Ok(Some(next))
}

pub(super) fn parse_camel_or_snake_bool(
    map: &Map<String, Value>,
    camel: &str,
    snake: &str,
) -> Result<Option<bool>, CommandError> {
    match (opt_bool(map, camel)?, opt_bool(map, snake)?) {
        (Some(a), Some(b)) if a != b => Err(CommandError::BadRequest(format!(
            "`{camel}` and `{snake}` must not disagree"
        ))),
        (Some(a), _) => Ok(Some(a)),
        (None, b) => Ok(b),
    }
}

pub(super) fn parse_camel_or_snake_u32(
    map: &Map<String, Value>,
    camel: &str,
    snake: &str,
) -> Result<Option<u32>, CommandError> {
    match (opt_u32(map, camel)?, opt_u32(map, snake)?) {
        (Some(a), Some(b)) if a != b => Err(CommandError::BadRequest(format!(
            "`{camel}` and `{snake}` must not disagree"
        ))),
        (Some(a), _) => Ok(Some(a)),
        (None, b) => Ok(b),
    }
}

pub(super) fn exec_ignore_rule(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["ruleId"])?;
    let rule_id = validate_non_empty_proof_text(req_str(map, "ruleId")?, "ruleId")?;
    let added = session.proof_mut().ignore_rule(&rule_id);
    Ok((added, json!({ "ruleId": rule_id, "added": added })))
}

pub(super) fn extract_paragraph_proof_runs(
    session: &EditorSession,
    story: &StoryScope,
    paragraph_id: NodeId,
) -> Result<Vec<ParagraphProofRun>, CommandError> {
    let (part_id, part) = story_part_and_id(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let para = find_element_in_part(part, paragraph_id).ok_or_else(|| {
        CommandError::BadRequest(format!("paragraph `{}` not found", paragraph_id.0))
    })?;
    let cascade = build_cascade(session);
    let para_style = resolve_para_with_cascade(&cascade, para);
    let del_ctx = block_del_context_in_part(
        part,
        paragraph_id,
        session.markup_mode(),
        session.markup_filter(),
    );
    let mut no_comments = Vec::new();
    let walked = walk_paragraph_inlines_for_mode(
        session.package(),
        &part_id,
        &cascade,
        &para_style,
        para,
        MarkupWalkOptions {
            mode: session.markup_mode(),
            filter: session.markup_filter(),
            catalog: None,
            enclosing_block_rev: None,
            block_allow_del_text: del_ctx.allow_del_text,
        },
        &mut no_comments,
    );
    let opts = session.print_layout_options();
    Ok(layout_extract_paragraph_proof_runs(
        session.package(),
        &walked,
        paragraph_id,
        &opts,
    ))
}

pub(super) fn exec_check_languagetool(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["paragraphId"])?;
    let lt_cfg = session.proof().languagetool_config().clone();
    if !lt_cfg.enabled {
        return Ok((
            false,
            json!({
                "enabled": false,
                "checkedParagraphs": 0,
                "matchCount": 0,
                "degradedReason": Value::Null,
                "spans": [],
            }),
        ));
    }
    validate_languagetool_endpoint(&lt_cfg)?;

    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let owned_runs = extract_paragraph_proof_runs(session, &story, paragraph_id)?;
    let run_refs: Vec<ProofRunInput<'_>> = owned_runs
        .iter()
        .map(|r| ProofRunInput {
            text: &r.text,
            lang: r.lang.as_deref(),
            no_proof: r.no_proof,
        })
        .collect();
    let content_hash = hash_paragraph_runs(&run_refs);
    let report = check_paragraph_with_languagetool(
        &LoopbackHttpTransport,
        &lt_cfg,
        paragraph_id,
        &run_refs,
    )?;

    if let Some(reason) = report.degraded_reason {
        return Ok((
            false,
            json!({
                "enabled": true,
                "paragraphId": paragraph_id.0,
                "checkedParagraphs": report.checked_paragraphs,
                "matchCount": report.match_count,
                "degradedReason": reason,
                "spans": [],
            }),
        ));
    }

    let serialized: Vec<Value> = report.spans.iter().map(serialize_proof_span).collect();
    session
        .proof_mut()
        .set_languagetool_overlay(paragraph_id, content_hash, report.spans);
    Ok((
        true,
        json!({
            "enabled": true,
            "paragraphId": paragraph_id.0,
            "checkedParagraphs": report.checked_paragraphs,
            "matchCount": report.match_count,
            "degradedReason": Value::Null,
            "spans": serialized,
        }),
    ))
}

pub(super) fn exec_get_hyphenation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let settings = read_hyphenation_settings(session.package());
    Ok((false, serde_json::to_value(settings)?))
}

pub(super) fn exec_set_hyphenation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "autoHyphenation",
            "hyphenateCaps",
            "hyphenationZoneTwips",
            "consecutiveHyphenLimit",
            "minWordLength",
            "minLeadingChars",
            "minTrailingChars",
            "acrossPageRule",
            "wordSpacing",
        ],
    )?;
    if map.is_empty() {
        return Err(CommandError::BadRequest(
            "proof.setHyphenation requires at least one setting field".to_owned(),
        ));
    }

    let before = read_hyphenation_settings(session.package());
    let next = parse_hyphenation_patch(map, before)?;
    next.validate()
        .map_err(|err| CommandError::BadRequest(err.to_string()))?;
    session.apply_lifecycle_op(
        &LifecycleOp::SetHyphenationSettings(next),
        TransactionOptions::interactive(),
    )?;
    Ok((before != next, serde_json::to_value(next)?))
}

pub(super) fn parse_hyphenation_patch(
    map: &Map<String, Value>,
    base: HyphenationSettings,
) -> Result<HyphenationSettings, CommandError> {
    let mut next = base;
    if let Some(v) = opt_bool(map, "autoHyphenation")? {
        next.auto_hyphenation = v;
    }
    if let Some(v) = opt_bool(map, "hyphenateCaps")? {
        next.hyphenate_caps = v;
    }
    if let Some(v) = opt_u32(map, "hyphenationZoneTwips")? {
        next.hyphenation_zone_twips = v;
    }
    if let Some(v) = opt_u64(map, "consecutiveHyphenLimit")? {
        next.consecutive_hyphen_limit = u16::try_from(v).map_err(|_| {
            CommandError::BadRequest("`consecutiveHyphenLimit` exceeds u16 range".to_owned())
        })?;
    }
    if let Some(v) = opt_u8_field(map, "minWordLength")? {
        next.min_word_length = v;
    }
    if let Some(v) = opt_u8_field(map, "minLeadingChars")? {
        next.min_leading_chars = v;
    }
    if let Some(v) = opt_u8_field(map, "minTrailingChars")? {
        next.min_trailing_chars = v;
    }
    if let Some(rule_raw) = opt_str(map, "acrossPageRule")? {
        next.across_page_rule =
            HyphenationAcrossPageRule::from_id_str(rule_raw).ok_or_else(|| {
                CommandError::BadRequest(format!("unsupported acrossPageRule `{rule_raw}`"))
            })?;
    }
    if let Some(ws_raw) = map.get("wordSpacing")
        && !ws_raw.is_null()
    {
        next.word_spacing = parse_word_spacing_patch(ws_raw, next.word_spacing)?;
    }
    Ok(next)
}

pub(super) fn opt_u8_field(
    map: &Map<String, Value>,
    key: &str,
) -> Result<Option<u8>, CommandError> {
    let Some(v) = opt_u64(map, key)? else {
        return Ok(None);
    };
    u8::try_from(v)
        .map(Some)
        .map_err(|_| CommandError::BadRequest(format!("`{key}` exceeds u8 range")))
}

pub(super) fn parse_word_spacing_patch(
    raw: &Value,
    base: WordSpacingControl,
) -> Result<WordSpacingControl, CommandError> {
    let ws_map = raw.as_object().ok_or_else(|| {
        CommandError::BadRequest("`wordSpacing` must be a JSON object".to_owned())
    })?;
    reject_unknown_keys(
        ws_map,
        &[
            "enabled",
            "minPct",
            "min_pct",
            "desiredPct",
            "desired_pct",
            "maxPct",
            "max_pct",
        ],
    )?;
    let mut next = base;
    if let Some(enabled) = opt_bool(ws_map, "enabled")? {
        next.enabled = enabled;
    }
    if let Some(min_pct) = parse_camel_or_snake_u16(ws_map, "minPct", "min_pct")? {
        next.min_pct = min_pct;
    }
    if let Some(desired_pct) = parse_camel_or_snake_u16(ws_map, "desiredPct", "desired_pct")? {
        next.desired_pct = desired_pct;
    }
    if let Some(max_pct) = parse_camel_or_snake_u16(ws_map, "maxPct", "max_pct")? {
        next.max_pct = max_pct;
    }
    Ok(next)
}

pub(super) fn parse_camel_or_snake_u16(
    map: &Map<String, Value>,
    camel: &str,
    snake: &str,
) -> Result<Option<u16>, CommandError> {
    let a = opt_u64(map, camel)?
        .map(|n| {
            u16::try_from(n)
                .map_err(|_| CommandError::BadRequest(format!("`{camel}` exceeds u16 range")))
        })
        .transpose()?;
    let b = opt_u64(map, snake)?
        .map(|n| {
            u16::try_from(n)
                .map_err(|_| CommandError::BadRequest(format!("`{snake}` exceeds u16 range")))
        })
        .transpose()?;
    match (a, b) {
        (Some(x), Some(y)) if x != y => Err(CommandError::BadRequest(format!(
            "`{camel}` and `{snake}` must not disagree"
        ))),
        (Some(x), _) => Ok(Some(x)),
        (None, y) => Ok(y),
    }
}

pub(super) fn exec_thesaurus_lookup(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["word", "language"])?;
    let query = match opt_str(map, "word")? {
        Some(raw) => validate_non_empty_proof_text(raw, "word")?,
        None => resolve_word_span_at_selection(session)?.3,
    };
    let lang = match opt_str(map, "language")? {
        Some(raw) => parse_strict_language_tag(raw)?,
        None => resolve_caret_run_language(session)?,
    };
    let entry = session.proof().lookup_thesaurus(&query, &lang);
    Ok((
        false,
        json!({
            "found": entry.is_some(),
            "query": query,
            "language": lang.as_str(),
            "entry": entry,
        }),
    ))
}

pub(super) fn exec_replace_with_synonym(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["synonym", "paragraphId", "start", "end"])?;
    let synonym = validate_non_empty_proof_text(req_str(map, "synonym")?, "synonym")?;

    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let part_id = ordered.start.part_id.clone();
    let (paragraph_id, start_proj, end_proj, target_word) =
        resolve_synonym_target_span(session, map, &story)?;

    let part_root = story_part(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?
        .root
        .clone();
    check_paragraphs_unprotected(session, &story, &part_id, &part_root, &[paragraph_id])?;

    let cased = apply_query_casing(&target_word, &synonym);
    let final_ranges =
        session.projected_to_final_ranges(&story, paragraph_id, start_proj, end_proj);
    let first_start = final_ranges
        .iter()
        .find(|&&(fs, fe)| fs < fe)
        .map(|&(fs, _)| fs)
        .ok_or_else(|| {
            CommandError::BadRequest("target word lies outside live paragraph text".to_owned())
        })?;

    let next_final = first_start.saturating_add(cased.encode_utf16().count());
    let tracked = session.tracked_authoring_config_opt();
    let selection_before = Some(session.final_selection_mark());
    session.with_atomic_package_undo(story.clone(), selection_before, |store| {
        if let Some(cfg) = tracked.as_ref() {
            for &(fs, fe) in final_ranges.iter().rev().filter(|&&(s, e)| s < e) {
                TrackedAuthoringEngine::delete_range(store, &part_id, paragraph_id, fs, fe, cfg)?;
            }
            TrackedAuthoringEngine::insert_text(
                store,
                &part_id,
                paragraph_id,
                first_start,
                &cased,
                cfg,
            )?;
        } else {
            let mut ops: Vec<TreeDocOp> = final_ranges
                .iter()
                .rev()
                .copied()
                .filter(|&(fs, fe)| fs < fe)
                .map(|(fs, fe)| TreeDocOp::DeleteText {
                    paragraph_id,
                    start: fs,
                    end: fe,
                })
                .collect();
            ops.push(TreeDocOp::InsertText {
                paragraph_id,
                offset: first_start,
                text: cased.clone(),
            });
            store.transact_story(story.clone(), ops, TransactionOptions::with_history(false))?;
        }
        let mark = SelectionMark {
            paragraph_id,
            start: next_final,
            end: next_final,
        };
        Ok(((), Some(mark)))
    })?;

    let next_off = session.final_to_projected_offset(&story, paragraph_id, next_final);
    session.set_selection(DocumentSelection::collapsed(
        story,
        CaretPosition {
            part_id,
            paragraph_id,
            utf16_offset: next_off,
        },
    ))?;
    Ok((
        true,
        json!({
            "replaced": target_word,
            "replacement": cased,
            "paragraphId": paragraph_id.0,
            "utf16Start": start_proj,
            "utf16End": next_off,
            "utf16Offset": next_off,
        }),
    ))
}

pub(super) fn resolve_synonym_target_span(
    session: &EditorSession,
    map: &Map<String, Value>,
    story: &StoryScope,
) -> Result<(NodeId, usize, usize, String), CommandError> {
    let ordered = session.ordered_selection();
    let explicit_pid = opt_node_id(map, "paragraphId")?;
    match (opt_usize(map, "start")?, opt_usize(map, "end")?) {
        (Some(s), Some(e)) => {
            if s >= e {
                return Err(CommandError::BadRequest(
                    "`start` must be less than `end`".to_owned(),
                ));
            }
            let pid = explicit_pid.unwrap_or(ordered.start.paragraph_id);
            let part = story_part(session.package(), story)
                .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
            let para = find_element_in_part(part, pid)
                .ok_or_else(|| CommandError::BadRequest("target paragraph missing".to_owned()))?;
            let text = session.project_paragraph_text(para);
            let word = slice_utf16(&text, s, e)
                .filter(|w| !w.trim().is_empty())
                .ok_or_else(|| {
                    CommandError::BadRequest("explicit word span is invalid or blank".to_owned())
                })?;
            Ok((pid, s, e, word))
        }
        (None, None) => {
            if explicit_pid.is_some_and(|pid| pid != ordered.start.paragraph_id) {
                return Err(CommandError::BadRequest(
                    "`paragraphId` requires both `start` and `end`".to_owned(),
                ));
            }
            resolve_word_span_at_selection(session)
        }
        _ => Err(CommandError::BadRequest(
            "`start` and `end` must both be provided".to_owned(),
        )),
    }
}

pub(super) fn resolve_word_span_at_selection(
    session: &EditorSession,
) -> Result<(NodeId, usize, usize, String), CommandError> {
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let part = story_part(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let para_id = ordered.start.paragraph_id;
    let para = find_element_in_part(part, para_id)
        .ok_or_else(|| CommandError::BadRequest("caret paragraph missing".to_owned()))?;
    let text = session.project_paragraph_text(para);

    if !session.selection().is_collapsed() && ordered.start.paragraph_id == ordered.end.paragraph_id
    {
        let s = u32_to_usize(ordered.start.utf16_offset);
        let e = u32_to_usize(ordered.end.utf16_offset);
        if let Some(selected) = slice_utf16(&text, s, e)
            && !selected.trim().is_empty()
            && !selected.trim().chars().any(char::is_whitespace)
        {
            return Ok((para_id, s, e, selected.trim().to_owned()));
        }
    }

    let caret_utf16 = u32_to_usize(ordered.start.utf16_offset);
    let mut best: Option<(u8, usize, usize, String)> = None;
    let mut utf16_pos = 0usize;
    for tok in text.split_word_bounds() {
        let len16 = tok.encode_utf16().count();
        let tok_start = utf16_pos;
        let tok_end = utf16_pos.saturating_add(len16);
        utf16_pos = tok_end;
        if !tok.chars().any(char::is_alphanumeric) {
            continue;
        }
        let rank = if caret_utf16 > tok_start && caret_utf16 < tok_end {
            0
        } else if caret_utf16 == tok_start {
            1
        } else if caret_utf16 == tok_end {
            2
        } else {
            continue;
        };
        if best.as_ref().is_none_or(|b| rank < b.0) {
            best = Some((rank, tok_start, tok_end, tok.to_owned()));
        }
    }

    best.map(|(_, s, e, w)| (para_id, s, e, w)).ok_or_else(|| {
        CommandError::BadRequest("provide `word` or place caret on a word".to_owned())
    })
}
