use super::{
    BTreeMap, BTreeSet, BlockBox, CaretPosition, CommandError, ComplianceConfig, ComplianceDomain,
    DocumentSelection, EditorSession, InlineToken, LanguageTag, LanguageToolConfig,
    MAX_COMPLIANCE_PACK_BYTES, MAX_DISABLED_COMPLIANCE_PACKS, MAX_DISABLED_COMPLIANCE_RULES,
    MAX_ENABLED_COMPLIANCE_PACKS, MAX_ENABLED_COMPLIANCE_RULES, MAX_PROOF_TEXT_ARG_CHARS,
    MarkupWalkOptions, NodeId, PageLayout, Path, ProofCategory, ProofSpan, SelectionMark,
    StoryScope, TrackedAuthoringEngine, TransactionOptions, TreeDocOp, Value,
    apply_structured_compliance_fix, block_del_context_in_part, build_cascade,
    build_document_compliance_snapshot, check_paragraphs_unprotected, extract_paragraph_proof_runs,
    find_element_in_part, is_xml_safe, json, obj_or_empty, opt_bool, opt_node_id, opt_str, opt_u64,
    opt_usize, parse_strict_bcp47_tag, read_sandboxed_regular_file, reject_unknown_keys, req_str,
    resolve_para_with_cascade, story_part, story_part_and_id, u32_to_usize,
    validate_languagetool_endpoint, walk_paragraph_inlines_for_mode, write_atomic_bytes,
};

pub(super) fn resolve_caret_run_language(
    session: &EditorSession,
) -> Result<LanguageTag, CommandError> {
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let (part_id, part) = story_part_and_id(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let para = find_element_in_part(part, ordered.start.paragraph_id)
        .ok_or_else(|| CommandError::BadRequest("caret paragraph missing".to_owned()))?;
    let cascade = build_cascade(session);
    let para_style = resolve_para_with_cascade(&cascade, para);
    let del_ctx = block_del_context_in_part(
        part,
        ordered.start.paragraph_id,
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
    let offset = ordered.start.utf16_offset;
    let mut edge_match: Option<String> = None;
    for tok in &walked.tokens {
        if let InlineToken::Text {
            utf16_start,
            utf16_len,
            style,
            vanish: false,
            ..
        } = tok
        {
            let end = utf16_start.saturating_add(*utf16_len);
            if offset > *utf16_start && offset < end {
                return Ok(LanguageTag::from_ooxml(style.lang.as_deref()));
            }
            if offset >= *utf16_start && offset <= end && edge_match.is_none() {
                edge_match = style.lang.as_deref().map(str::to_owned);
            }
        }
    }
    let fallback = edge_match.or_else(|| {
        para_style
            .default_run_style
            .lang
            .as_deref()
            .map(str::to_owned)
    });
    Ok(LanguageTag::from_ooxml(fallback.as_deref()))
}

pub(super) fn validate_non_empty_proof_text(
    raw: &str,
    label: &str,
) -> Result<String, CommandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_PROOF_TEXT_ARG_CHARS
        || !is_xml_safe(trimmed)
    {
        return Err(CommandError::BadRequest(format!(
            "`{label}` must be a non-empty valid string (<= {MAX_PROOF_TEXT_ARG_CHARS} chars)"
        )));
    }
    Ok(trimmed.to_owned())
}

/// Validates that `endpoint` is a safe loopback HTTP LanguageTool URL (`127.0.0.1`, `localhost`, or `::1`).
pub fn validate_loopback_languagetool_endpoint(endpoint: &str) -> Result<(), CommandError> {
    let cfg = LanguageToolConfig {
        enabled: true,
        endpoint: endpoint.trim().to_owned(),
        allow_remote: false,
        timeout_ms: LanguageToolConfig::DEFAULT_TIMEOUT_MS,
    };
    validate_languagetool_endpoint(&cfg)
        .map(|_| ())
        .map_err(CommandError::from)
}

pub(super) fn parse_strict_language_tag(raw: &str) -> Result<LanguageTag, CommandError> {
    let trimmed = raw.trim();
    if trimmed.len() > 64 || !is_xml_safe(trimmed) {
        return Err(CommandError::BadRequest(format!(
            "invalid BCP-47 language tag `{raw}`"
        )));
    }
    parse_strict_bcp47_tag(trimmed)
        .map_err(|_| CommandError::BadRequest(format!("invalid BCP-47 language tag `{raw}`")))
}

pub(super) fn validate_opt_lang_tag(
    val: Option<Option<String>>,
) -> Result<Option<Option<String>>, CommandError> {
    let Some(inner) = val else {
        return Ok(None);
    };
    let Some(raw) = inner else {
        return Ok(Some(None));
    };
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !is_xml_safe(trimmed)
        || !is_valid_bcp47_like(trimmed)
    {
        return Err(CommandError::BadRequest(format!(
            "invalid BCP-47 language tag `{raw}`"
        )));
    }
    let parsed = LanguageTag::parse(trimmed);
    Ok(Some(Some(parsed.as_str().to_owned())))
}

pub(super) fn is_valid_bcp47_like(tag: &str) -> bool {
    let mut parts = tag.split(['-', '_']);
    let Some(primary) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&primary.len()) || !primary.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    for sub in parts {
        if sub.is_empty() || sub.len() > 8 || !sub.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return false;
        }
    }
    true
}

pub(super) fn resolve_target_word(
    session: &mut EditorSession,
    explicit: Option<&str>,
) -> Result<String, CommandError> {
    if let Some(w) = explicit {
        let trimmed = w.trim();
        if trimmed.is_empty() || !is_xml_safe(trimmed) {
            return Err(CommandError::BadRequest(
                "ignored/custom word must be non-empty".to_owned(),
            ));
        }
        return Ok(trimmed.to_owned());
    }
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let part = story_part(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let para = find_element_in_part(part, ordered.start.paragraph_id)
        .ok_or_else(|| CommandError::BadRequest("caret paragraph missing".to_owned()))?;
    let text = session.project_paragraph_text(para);
    let mut spans = collect_all_proof_spans(session)?;
    let snapshot = build_document_compliance_snapshot(session)?;
    let doc_spans = session.proof().check_document_compliance(&snapshot);
    let mut seen_compliance: BTreeSet<(u64, u32, u32, String, String)> = spans
        .iter()
        .filter(|s| s.category == ProofCategory::Compliance)
        .map(|s| {
            (
                s.paragraph_id.0,
                s.utf16_start,
                s.utf16_end,
                s.code.clone(),
                s.message.clone(),
            )
        })
        .collect();
    for dsp in doc_spans {
        let key = (
            dsp.paragraph_id.0,
            dsp.utf16_start,
            dsp.utf16_end,
            dsp.code.clone(),
            dsp.message.clone(),
        );
        if seen_compliance.insert(key) {
            spans.push(dsp);
        }
    }
    if let Some(sp) = spans.into_iter().find(|s| {
        s.paragraph_id == ordered.start.paragraph_id
            && ordered.start.utf16_offset >= s.utf16_start
            && ordered.start.utf16_offset <= s.utf16_end
    }) && let Some(word) = slice_utf16(
        &text,
        u32_to_usize(sp.utf16_start),
        u32_to_usize(sp.utf16_end),
    ) && !word.trim().is_empty()
    {
        return Ok(word);
    }
    Err(CommandError::BadRequest(
        "provide `word` or place caret on a word".to_owned(),
    ))
}

pub(super) fn slice_utf16(text: &str, start: usize, end: usize) -> Option<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if start >= end || end > units.len() {
        return None;
    }
    String::from_utf16(&units[start..end]).ok()
}

pub(super) fn collect_all_proof_spans(
    session: &mut EditorSession,
) -> Result<Vec<ProofSpan>, CommandError> {
    let layout = session.ensure_layout()?;
    let mut out = Vec::new();
    let mut seen: BTreeSet<(u64, u32, u32, String)> = BTreeSet::new();
    for page in layout.pages.iter() {
        collect_page_proof_spans(page, &mut out, &mut seen);
    }
    Ok(out)
}

pub(super) fn collect_page_proof_spans(
    page: &PageLayout,
    out: &mut Vec<ProofSpan>,
    seen: &mut BTreeSet<(u64, u32, u32, String)>,
) {
    for col in page.columns.iter() {
        collect_blocks_proof_spans(&col.blocks, out, seen);
    }
    for hf in page.headers.iter() {
        collect_blocks_proof_spans(&hf.blocks, out, seen);
    }
    for hf in page.footers.iter() {
        collect_blocks_proof_spans(&hf.blocks, out, seen);
    }
    collect_blocks_proof_spans(&page.footnotes, out, seen);
    collect_blocks_proof_spans(&page.endnotes, out, seen);
}

pub(super) fn collect_blocks_proof_spans(
    blocks: &[BlockBox],
    out: &mut Vec<ProofSpan>,
    seen: &mut BTreeSet<(u64, u32, u32, String)>,
) {
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => {
                for sp in p.proof_spans.iter() {
                    let key = (
                        sp.paragraph_id.0,
                        sp.utf16_start,
                        sp.utf16_end,
                        sp.code.clone(),
                    );
                    if seen.insert(key) {
                        out.push(sp.clone());
                    }
                }
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_blocks_proof_spans(&cell.blocks, out, seen);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn serialize_proof_span(sp: &ProofSpan) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("paragraphId".to_owned(), json!(sp.paragraph_id.0));
    obj.insert("utf16Start".to_owned(), json!(sp.utf16_start));
    obj.insert("utf16End".to_owned(), json!(sp.utf16_end));
    obj.insert("category".to_owned(), json!(sp.category));
    obj.insert("severity".to_owned(), json!(sp.severity));
    obj.insert("code".to_owned(), json!(sp.code));
    obj.insert("message".to_owned(), json!(sp.message));
    obj.insert("suggestions".to_owned(), json!(sp.suggestions));
    if let Some(meta) = &sp.compliance {
        obj.insert("compliance".to_owned(), json!(meta));
    }
    Value::Object(obj)
}

pub(super) fn parse_compliance_domain_str(raw: &str) -> Result<ComplianceDomain, CommandError> {
    match raw {
        "writing" => Ok(ComplianceDomain::Writing),
        "orthography" => Ok(ComplianceDomain::Orthography),
        "typography" => Ok(ComplianceDomain::Typography),
        "layout" => Ok(ComplianceDomain::Layout),
        "structure" => Ok(ComplianceDomain::Structure),
        other => Err(CommandError::BadRequest(format!(
            "unsupported compliance domain `{other}`"
        ))),
    }
}

pub(super) fn find_story_for_paragraph(
    session: &EditorSession,
    pid: NodeId,
) -> Option<(StoryScope, rocx_contracts::PartId)> {
    let active_story = session.selection().story().clone();
    if let Some((part_id, part)) = story_part_and_id(session.package(), &active_story)
        && find_element_in_part(part, pid).is_some()
    {
        return Some((active_story, part_id));
    }
    let pkg = session.package();
    for scope in [
        StoryScope::Body,
        StoryScope::NotesPart {
            note_kind: rocx_store::NoteKind::Footnote,
        },
        StoryScope::NotesPart {
            note_kind: rocx_store::NoteKind::Endnote,
        },
    ] {
        if let Some((part_id, part)) = story_part_and_id(pkg, &scope)
            && find_element_in_part(part, pid).is_some()
        {
            return Some((scope, part_id));
        }
    }
    for rel in pkg.relationships().for_owner(Some(pkg.main_part_id())) {
        if rel.rel_type == rocx_store::REL_TYPE_HEADER
            || rel.rel_type == rocx_store::REL_TYPE_FOOTER
        {
            let scope = StoryScope::HeaderFooter {
                rel_id: rel.id.clone(),
            };
            if let Some((part_id, part)) = story_part_and_id(pkg, &scope)
                && find_element_in_part(part, pid).is_some()
            {
                return Some((scope, part_id));
            }
        }
    }
    None
}

pub(super) fn paragraph_text_for_id(session: &EditorSession, pid: NodeId) -> Option<String> {
    let (_, part_id) = find_story_for_paragraph(session, pid)?;
    let part = session.package().part(&part_id)?;
    let para = find_element_in_part(part, pid)?;
    Some(session.project_paragraph_text(para))
}

pub(super) fn extract_context_windows(
    text: &str,
    start_utf16: usize,
    end_utf16: usize,
) -> (String, String) {
    let units: Vec<u16> = text.encode_utf16().collect();
    let s = start_utf16.min(units.len());
    let e = end_utf16.clamp(s, units.len());
    let before_start = s.saturating_sub(24);
    let after_end = e.saturating_add(24).min(units.len());
    let before = String::from_utf16_lossy(&units[before_start..s]);
    let after = String::from_utf16_lossy(&units[e..after_end]);
    (before, after)
}

pub(super) fn exec_get_compliance_config(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["language"])?;
    let filter_tag = opt_str(map, "language")?
        .map(parse_strict_language_tag)
        .transpose()?;
    let config = session.proof().compliance_config().clone();
    let packs = session.proof().list_compliance_packs();
    let rules = session.proof().list_compliance_rules(filter_tag.as_ref());
    let ignored_count = session.proof().ignored_compliance_occurrence_count();
    Ok((
        false,
        json!({
            "config": config,
            "packs": packs,
            "rules": rules,
            "ignoredOccurrenceCount": ignored_count,
        }),
    ))
}

fn parse_bounded_id_set(
    raw: &Value,
    field: &str,
    max_len: usize,
) -> Result<BTreeSet<String>, CommandError> {
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest(format!("`{field}` must be an array")))?;
    if arr.len() > max_len {
        return Err(CommandError::BadRequest(format!(
            "`{field}` exceeds {max_len} entries"
        )));
    }
    let mut out = BTreeSet::new();
    for item in arr {
        let s = item.as_str().ok_or_else(|| {
            CommandError::BadRequest(format!("each entry in `{field}` must be a string"))
        })?;
        out.insert(validate_non_empty_proof_text(s, field)?);
    }
    Ok(out)
}

fn assign_id_set_field(
    map: &serde_json::Map<String, Value>,
    field: &str,
    max_len: usize,
    dest: &mut BTreeSet<String>,
) -> Result<(), CommandError> {
    if let Some(raw) = map.get(field)
        && !raw.is_null()
    {
        *dest = parse_bounded_id_set(raw, field, max_len)?;
    }
    Ok(())
}

pub(super) fn exec_set_compliance_config(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "enabled",
            "checkWriting",
            "checkOrthography",
            "checkTypography",
            "checkLayout",
            "checkStructure",
            "disabledRules",
            "enabledRules",
            "disabledPacks",
            "enabledPacks",
        ],
    )?;
    if map.is_empty() {
        return Err(CommandError::BadRequest(
            "proof.setComplianceConfig requires at least one configuration field".to_owned(),
        ));
    }
    let mut next: ComplianceConfig = session.proof().compliance_config().clone();
    if let Some(v) = opt_bool(map, "enabled")? {
        next.enabled = v;
    }
    if let Some(v) = opt_bool(map, "checkWriting")? {
        next.check_writing = v;
    }
    if let Some(v) = opt_bool(map, "checkOrthography")? {
        next.check_orthography = v;
    }
    if let Some(v) = opt_bool(map, "checkTypography")? {
        next.check_typography = v;
    }
    if let Some(v) = opt_bool(map, "checkLayout")? {
        next.check_layout = v;
    }
    if let Some(v) = opt_bool(map, "checkStructure")? {
        next.check_structure = v;
    }
    assign_id_set_field(
        map,
        "disabledRules",
        MAX_DISABLED_COMPLIANCE_RULES,
        &mut next.disabled_rules,
    )?;
    assign_id_set_field(
        map,
        "enabledRules",
        MAX_ENABLED_COMPLIANCE_RULES,
        &mut next.enabled_rules,
    )?;
    assign_id_set_field(
        map,
        "disabledPacks",
        MAX_DISABLED_COMPLIANCE_PACKS,
        &mut next.disabled_packs,
    )?;
    assign_id_set_field(
        map,
        "enabledPacks",
        MAX_ENABLED_COMPLIANCE_PACKS,
        &mut next.enabled_packs,
    )?;
    let changed = *session.proof().compliance_config() != next;
    session.proof_mut().set_compliance_config(next);
    Ok((
        changed,
        json!({
            "config": session.proof().compliance_config(),
            "ignoredOccurrenceCount": session.proof().ignored_compliance_occurrence_count(),
        }),
    ))
}

pub(super) fn exec_check_compliance(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["domain", "language"])?;
    let domain_filter = opt_str(map, "domain")?
        .map(parse_compliance_domain_str)
        .transpose()?;
    let lang_filter = opt_str(map, "language")?
        .map(parse_strict_language_tag)
        .transpose()?;

    let mut spans = collect_all_proof_spans(session)?;
    let snapshot = build_document_compliance_snapshot(session)?;
    let doc_spans = session.proof().check_document_compliance(&snapshot);
    let mut seen_compliance: BTreeSet<(u64, u32, u32, String, String)> = spans
        .iter()
        .filter(|s| s.category == ProofCategory::Compliance)
        .map(|s| {
            (
                s.paragraph_id.0,
                s.utf16_start,
                s.utf16_end,
                s.code.clone(),
                s.message.clone(),
            )
        })
        .collect();
    for dsp in doc_spans {
        let key = (
            dsp.paragraph_id.0,
            dsp.utf16_start,
            dsp.utf16_end,
            dsp.code.clone(),
            dsp.message.clone(),
        );
        if seen_compliance.insert(key) {
            spans.push(dsp);
        }
    }
    let mut detected_languages: BTreeMap<String, usize> = BTreeMap::new();
    for pid in session.store().body().index().paragraphs() {
        if let Ok(runs) = extract_paragraph_proof_runs(session, &StoryScope::Body, *pid) {
            let mut para_langs = BTreeSet::new();
            for r in runs {
                if !r.no_proof && !r.text.is_empty() {
                    let tag = LanguageTag::from_ooxml(r.lang.as_deref());
                    let resolved = session
                        .proof()
                        .resolve_compliance_pack_language(&tag)
                        .unwrap_or_else(|| tag.as_str())
                        .to_owned();
                    para_langs.insert(resolved);
                }
            }
            for lang in para_langs {
                *detected_languages.entry(lang).or_insert(0) += 1;
            }
        }
    }

    let mut para_texts: BTreeMap<u64, String> = BTreeMap::new();
    let mut issues = Vec::new();
    let mut writing_count = 0usize;
    let mut orthography_count = 0usize;
    let mut typography_count = 0usize;
    let mut layout_count = 0usize;
    let mut structure_count = 0usize;

    for sp in spans {
        if sp.category != ProofCategory::Compliance {
            continue;
        }
        let Some(meta) = sp.compliance.as_ref() else {
            continue;
        };
        if let Some(df) = domain_filter
            && meta.domain != df
        {
            continue;
        }
        if let Some(ref lf) = lang_filter {
            let expected = session
                .proof()
                .resolve_compliance_pack_language(lf)
                .unwrap_or_else(|| lf.as_str());
            if meta.language != expected {
                continue;
            }
        }
        match meta.domain {
            ComplianceDomain::Writing => writing_count += 1,
            ComplianceDomain::Orthography => orthography_count += 1,
            ComplianceDomain::Typography => typography_count += 1,
            ComplianceDomain::Layout => layout_count += 1,
            ComplianceDomain::Structure => structure_count += 1,
        }
        let text = para_texts
            .entry(sp.paragraph_id.0)
            .or_insert_with(|| paragraph_text_for_id(session, sp.paragraph_id).unwrap_or_default());
        let start = u32_to_usize(sp.utf16_start);
        let end = u32_to_usize(sp.utf16_end);
        let current_text = slice_utf16(text, start, end).unwrap_or_default();
        let (context_before, context_after) = extract_context_windows(text, start, end);
        let mut issue_obj = json!({
            "paragraphId": sp.paragraph_id.0,
            "utf16Start": sp.utf16_start,
            "utf16End": sp.utf16_end,
            "packId": meta.pack_id,
            "ruleId": sp.code,
            "ruleTitle": meta.rule_title,
            "domain": meta.domain,
            "severity": sp.severity,
            "language": meta.language,
            "message": sp.message,
            "sourceRef": meta.source_ref,
            "occurrenceHash": meta.occurrence_hash,
            "autoFixSafe": meta.auto_fix_safe,
            "currentText": current_text,
            "contextBefore": context_before,
            "contextAfter": context_after,
            "suggestions": sp.suggestions,
        });
        if let Some(ref fix_action) = meta.fix_action
            && let Some(map) = issue_obj.as_object_mut()
        {
            map.insert("fixAction".to_owned(), json!(fix_action));
        }
        issues.push(issue_obj);
    }

    let total = issues.len();
    Ok((
        false,
        json!({
            "issues": issues,
            "detectedLanguages": detected_languages,
            "summary": {
                "total": total,
                "writing": writing_count,
                "orthography": orthography_count,
                "typography": typography_count,
                "layout": layout_count,
                "structure": structure_count,
                "ignoredCount": session.proof().ignored_compliance_occurrence_count(),
            },
        }),
    ))
}

pub(super) fn exec_apply_compliance_fix(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "paragraphId",
            "start",
            "end",
            "replacement",
            "expectedText",
            "fixAction",
            "sectionIndex",
        ],
    )?;
    if let Some(raw_action) = map.get("fixAction") {
        let mut action: rocx_contracts::ComplianceFixAction =
            serde_json::from_value(raw_action.clone()).map_err(|err| {
                CommandError::BadRequest(format!("invalid `fixAction` payload: {err}"))
            })?;
        if let Some(sec_idx) = opt_usize(map, "sectionIndex")?
            && let rocx_contracts::ComplianceFixAction::SetSectionPageSetup {
                ref mut section_index,
                ..
            } = action
        {
            *section_index = sec_idx;
        }
        let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(NodeId(0));
        let start_proj = opt_usize(map, "start")?;
        let end_proj = opt_usize(map, "end")?;
        let expected_text = opt_str(map, "expectedText")?;
        return apply_structured_compliance_fix(
            session,
            paragraph_id,
            start_proj,
            end_proj,
            expected_text,
            &action,
        );
    }
    let paragraph_id = opt_node_id(map, "paragraphId")?.ok_or_else(|| {
        CommandError::BadRequest(
            "`paragraphId` is required for proof.applyComplianceFix".to_owned(),
        )
    })?;
    let start_proj = opt_usize(map, "start")?.ok_or_else(|| {
        CommandError::BadRequest("`start` is required for proof.applyComplianceFix".to_owned())
    })?;
    let end_proj = opt_usize(map, "end")?.ok_or_else(|| {
        CommandError::BadRequest("`end` is required for proof.applyComplianceFix".to_owned())
    })?;
    let replacement = req_str(map, "replacement")?;
    if !is_xml_safe(replacement) {
        return Err(CommandError::BadRequest(
            "`replacement` contains disallowed XML characters".to_owned(),
        ));
    }
    if start_proj >= end_proj {
        return Err(CommandError::BadRequest(
            "`start` must be less than `end`".to_owned(),
        ));
    }

    let (story, part_id) = find_story_for_paragraph(session, paragraph_id).ok_or_else(|| {
        CommandError::BadRequest(format!("paragraph `{}` not found", paragraph_id.0))
    })?;
    let part_root = story_part(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("target story missing".to_owned()))?
        .root
        .clone();
    check_paragraphs_unprotected(session, &story, &part_id, &part_root, &[paragraph_id])?;

    let para_text = {
        let part = session
            .package()
            .part(&part_id)
            .ok_or_else(|| CommandError::BadRequest("target part missing".to_owned()))?;
        let para = find_element_in_part(part, paragraph_id)
            .ok_or_else(|| CommandError::BadRequest("target paragraph missing".to_owned()))?;
        session.project_paragraph_text(para)
    };
    let current_slice = slice_utf16(&para_text, start_proj, end_proj).ok_or_else(|| {
        CommandError::BadRequest("compliance span lies outside paragraph text".to_owned())
    })?;
    if let Some(expected) = opt_str(map, "expectedText")?
        && expected != current_slice
    {
        return Err(CommandError::BadRequest(format!(
            "target text changed (`{current_slice}` != `{expected}`)"
        )));
    }

    let final_ranges =
        session.projected_to_final_ranges(&story, paragraph_id, start_proj, end_proj);
    let first_start = final_ranges
        .iter()
        .find(|&&(fs, fe)| fs < fe)
        .map(|&(fs, _)| fs)
        .ok_or_else(|| {
            CommandError::BadRequest("compliance span lies outside live paragraph text".to_owned())
        })?;

    let next_final = first_start.saturating_add(replacement.encode_utf16().count());
    let tracked = session.tracked_authoring_config_opt();
    let selection_before = Some(session.final_selection_mark());
    let rep_owned = replacement.to_owned();
    session.with_atomic_package_undo(story.clone(), selection_before, |store| {
        if let Some(cfg) = tracked.as_ref() {
            for &(fs, fe) in final_ranges.iter().rev().filter(|&&(s, e)| s < e) {
                TrackedAuthoringEngine::delete_range(store, &part_id, paragraph_id, fs, fe, cfg)?;
            }
            if !rep_owned.is_empty() {
                TrackedAuthoringEngine::insert_text(
                    store,
                    &part_id,
                    paragraph_id,
                    first_start,
                    &rep_owned,
                    cfg,
                )?;
            }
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
            if !rep_owned.is_empty() {
                ops.push(TreeDocOp::InsertText {
                    paragraph_id,
                    offset: first_start,
                    text: rep_owned.clone(),
                });
            }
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
            "replaced": current_slice,
            "replacement": replacement,
            "paragraphId": paragraph_id.0,
            "utf16Start": start_proj,
            "utf16End": next_off,
            "utf16Offset": next_off,
        }),
    ))
}

pub(super) fn exec_ignore_compliance_occurrence(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["paragraphId", "ruleId", "occurrenceHash"])?;
    let paragraph_id = opt_node_id(map, "paragraphId")?
        .ok_or_else(|| CommandError::BadRequest("`paragraphId` is required".to_owned()))?;
    let rule_id = validate_non_empty_proof_text(req_str(map, "ruleId")?, "ruleId")?;
    let occurrence_hash = opt_u64(map, "occurrenceHash")?
        .ok_or_else(|| CommandError::BadRequest("`occurrenceHash` is required".to_owned()))?;
    let ignored =
        session
            .proof_mut()
            .ignore_compliance_occurrence(paragraph_id, &rule_id, occurrence_hash);
    Ok((
        ignored,
        json!({
            "ignored": ignored,
            "paragraphId": paragraph_id.0,
            "ruleId": rule_id,
            "occurrenceHash": occurrence_hash,
            "ignoredOccurrenceCount": session.proof().ignored_compliance_occurrence_count(),
        }),
    ))
}

pub(super) fn exec_clear_ignored_compliance_occurrences(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let had_any = session.proof().ignored_compliance_occurrence_count() > 0;
    session.proof_mut().clear_ignored_compliance_occurrences();
    Ok((
        had_any,
        json!({ "cleared": true, "ignoredOccurrenceCount": 0 }),
    ))
}

pub(super) fn exec_list_compliance_packs(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let packs = session.proof().list_compliance_packs();
    Ok((false, json!({ "packs": packs })))
}

pub(super) fn exec_install_compliance_pack(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["path"])?;
    let raw_path = req_str(map, "path")?;
    let (_, bytes) = read_sandboxed_regular_file(
        session.sandbox(),
        Path::new(raw_path.trim()),
        MAX_COMPLIANCE_PACK_BYTES,
    )?;
    let raw_json = String::from_utf8(bytes).map_err(|_| {
        CommandError::BadRequest(format!("compliance pack `{raw_path}` is not valid UTF-8"))
    })?;
    let pack = session
        .proof_mut()
        .install_user_compliance_pack_json(&raw_json)?;
    session.record_compliance_audit_event(format!(
        "action=install,id={},language={}",
        pack.id, pack.language
    ))?;
    Ok((true, json!({ "pack": pack })))
}

pub(super) fn exec_remove_compliance_pack(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["packId", "language"])?;
    let pack_id = opt_str(map, "packId")?;
    let raw_lang = opt_str(map, "language")?;
    if let Some(id) = pack_id {
        let trimmed = validate_non_empty_proof_text(id, "packId")?;
        let removed = session
            .proof_mut()
            .remove_user_compliance_pack_by_id(&trimmed)?;
        if removed {
            session.record_compliance_audit_event(format!("action=remove,id={trimmed}"))?;
        }
        return Ok((removed, json!({ "packId": trimmed, "removed": removed })));
    }
    let lang = parse_strict_language_tag(raw_lang.ok_or_else(|| {
        CommandError::BadRequest(
            "proof.removeCompliancePack requires `packId` or `language`".to_owned(),
        )
    })?)?;
    let removed = session.proof_mut().remove_user_compliance_pack(&lang)?;
    if removed {
        session
            .record_compliance_audit_event(format!("action=remove,language={}", lang.as_str()))?;
    }
    Ok((
        removed,
        json!({ "language": lang.as_str(), "removed": removed }),
    ))
}

pub(super) fn exec_export_compliance_pack(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["packId", "language", "path"])?;
    let pack_id = opt_str(map, "packId")?;
    let raw_lang = opt_str(map, "language")?;
    let key = if let Some(id) = pack_id {
        validate_non_empty_proof_text(id, "packId")?
    } else if let Some(lang) = raw_lang {
        parse_strict_language_tag(lang)?.as_str().to_owned()
    } else {
        return Err(CommandError::BadRequest(
            "proof.exportCompliancePack requires `packId` or `language`".to_owned(),
        ));
    };
    let json_text = session.proof().export_compliance_pack_json(&key)?;
    let resolved_id = session
        .proof()
        .list_compliance_packs()
        .into_iter()
        .find(|p| p.id == key)
        .or_else(|| {
            session
                .proof()
                .list_compliance_packs()
                .into_iter()
                .find(|p| p.language == key)
        })
        .map_or_else(|| key.clone(), |p| p.id);
    let written_path = if let Some(raw_path) = opt_str(map, "path")? {
        let target = raw_path.trim();
        if target.is_empty() {
            return Err(CommandError::BadRequest(
                "`path` must be non-empty".to_owned(),
            ));
        }
        let written =
            write_atomic_bytes(session.sandbox(), Path::new(target), json_text.as_bytes())?;
        Some(written.to_string_lossy().into_owned())
    } else {
        None
    };
    Ok((
        false,
        json!({
            "packId": resolved_id,
            "json": json_text,
            "writtenPath": written_path,
        }),
    ))
}

pub(super) fn exec_validate_compliance_pack(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["json", "path", "sampleText", "sampleLanguage"])?;
    let inline_json = opt_str(map, "json")?;
    let raw_path = opt_str(map, "path")?;
    let raw_json = match (inline_json, raw_path) {
        (Some(text), None) => {
            if text.len() > MAX_COMPLIANCE_PACK_BYTES {
                return Err(CommandError::BadRequest(format!(
                    "`json` exceeds {MAX_COMPLIANCE_PACK_BYTES} bytes"
                )));
            }
            text.to_owned()
        }
        (None, Some(path_str)) => {
            let (_, bytes) = read_sandboxed_regular_file(
                session.sandbox(),
                Path::new(path_str.trim()),
                MAX_COMPLIANCE_PACK_BYTES,
            )?;
            String::from_utf8(bytes).map_err(|_| {
                CommandError::BadRequest(format!("compliance pack `{path_str}` is not valid UTF-8"))
            })?
        }
        _ => {
            return Err(CommandError::BadRequest(
                "proof.validateCompliancePack requires exactly one of `json` or `path`".to_owned(),
            ));
        }
    };
    let sample_text = opt_str(map, "sampleText")?;
    let sample_lang = opt_str(map, "sampleLanguage")?
        .map(parse_strict_language_tag)
        .transpose()?;
    let report = session.proof().validate_compliance_pack_json(
        &raw_json,
        sample_text,
        sample_lang.as_ref(),
    )?;
    let sample_spans: Vec<Value> = report
        .sample_spans
        .iter()
        .map(serialize_proof_span)
        .collect();
    Ok((
        false,
        json!({
            "valid": true,
            "pack": report.pack,
            "warnings": report.warnings,
            "sampleSpans": sample_spans,
        }),
    ))
}
