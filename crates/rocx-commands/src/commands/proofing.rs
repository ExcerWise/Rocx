//! Spellcheck, proofing suggestions, ignored/custom dictionaries (R10), and run language (R9) commands.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rocx_contracts::{
    ComplianceConfig, ComplianceDomain, EngineError, HyphenationAcrossPageRule,
    HyphenationSettings, LanguageToolConfig, MAX_DISABLED_COMPLIANCE_RULES, NodeId,
    ProofRuleConfig, WordSpacingControl,
};
use rocx_layout::{
    BlockBox, CaretPosition, MarkupWalkOptions, PageLayout, ParagraphProofRun,
    build_language_short_badges,
    extract_paragraph_proof_runs as layout_extract_paragraph_proof_runs,
    normalize_bcp47_tag, resolve_document_main_language, walk_paragraph_inlines_for_mode,
    walker::InlineToken,
};
use rocx_proof::{
    LanguageTag, LoopbackHttpTransport, MAX_COMPLIANCE_PACK_BYTES, MAX_DICTIONARY_BYTES,
    ProofCategory, ProofRunInput, ProofSpan, apply_query_casing, builtin_rule_metadata,
    check_paragraph_with_languagetool, hash_paragraph_runs, parse_strict_bcp47_tag,
    validate_languagetool_endpoint,
};
use rocx_review::TrackedAuthoringEngine;
use rocx_store::{
    DocumentProtectionEdit, LifecycleOp, NoteKind, OoxmlPackage, REL_TYPE_FOOTER, REL_TYPE_HEADER,
    SelectionMark, StoryScope, StyleOp, TransactionOptions, TreeDocOp, ops::find_element_in_part,
    read_document_protection, read_hyphenation_settings, read_tracking_settings,
};
use serde_json::{Map, Value, json};
use unicode_segmentation::UnicodeSegmentation;

use super::formatting::{build_cascade, is_xml_safe, resolve_para_with_cascade};
use super::{
    RegisteredCommand, check_paragraphs_unprotected, check_selection_editable,
    collect_story_paragraphs, enabled_state, localized_disabled, obj_or_empty, opt_bool,
    opt_node_id, opt_str, opt_u32, opt_u64, opt_usize, parse_double_opt_str, register_cmd,
    reject_unknown_keys, req_str, story_part, story_part_and_id, u32_to_usize,
};
use crate::error::CommandError;
use crate::markup_map::block_del_context_in_part;
use crate::sandbox::read_sandboxed_regular_file;
use crate::selection::DocumentSelection;
use crate::session::EditorSession;

const MAX_PROOF_TEXT_ARG_CHARS: usize = 128;
const MAX_DISABLED_RULES_COUNT: usize = 256;

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "proof.checkDocument",
        false,
        false,
        can_always,
        exec_check_document,
    );
    register_cmd(
        entries,
        "proof.suggestionsAtCaret",
        false,
        false,
        can_always,
        exec_suggestions_at_caret,
    );
    register_cmd(
        entries,
        "proof.replaceMisspelling",
        true,
        true,
        can_replace,
        exec_replace_misspelling,
    );
    register_cmd(
        entries,
        "proof.ignoreWord",
        false,
        false,
        can_always,
        exec_ignore_word,
    );
    register_cmd(
        entries,
        "proof.addCustomWord",
        false,
        false,
        can_always,
        exec_add_custom_word,
    );
    register_cmd(
        entries,
        "proof.setRunLanguage",
        true,
        true,
        can_replace,
        exec_set_run_language,
    );
    register_cmd(
        entries,
        "proof.listLanguageSpans",
        false,
        false,
        can_always,
        exec_list_language_spans,
    );
    register_cmd(
        entries,
        "proof.listDictionaries",
        false,
        false,
        can_always,
        exec_list_dictionaries,
    );
    register_cmd(
        entries,
        "proof.installDictionary",
        false,
        false,
        can_always,
        exec_install_dictionary,
    );
    register_cmd(
        entries,
        "proof.removeDictionary",
        false,
        false,
        can_always,
        exec_remove_dictionary,
    );
    register_cmd(
        entries,
        "proof.listCustomWords",
        false,
        false,
        can_always,
        exec_list_custom_words,
    );
    register_cmd(
        entries,
        "proof.removeCustomWord",
        false,
        false,
        can_always,
        exec_remove_custom_word,
    );
    register_cmd(
        entries,
        "proof.getGrammarConfig",
        false,
        false,
        can_always,
        exec_get_grammar_config,
    );
    register_cmd(
        entries,
        "proof.setGrammarConfig",
        false,
        false,
        can_always,
        exec_set_grammar_config,
    );
    register_cmd(
        entries,
        "proof.ignoreRule",
        false,
        false,
        can_always,
        exec_ignore_rule,
    );
    register_cmd(
        entries,
        "proof.checkLanguageTool",
        false,
        false,
        can_always,
        exec_check_languagetool,
    );
    register_cmd(
        entries,
        "proof.getHyphenation",
        false,
        false,
        can_always,
        exec_get_hyphenation,
    );
    register_cmd(
        entries,
        "proof.setHyphenation",
        true,
        true,
        can_set_hyphenation,
        exec_set_hyphenation,
    );
    register_cmd(
        entries,
        "proof.thesaurusLookup",
        false,
        false,
        can_always,
        exec_thesaurus_lookup,
    );
    register_cmd(
        entries,
        "proof.replaceWithSynonym",
        true,
        false,
        can_replace,
        exec_replace_with_synonym,
    );
    register_cmd(
        entries,
        "proof.getComplianceConfig",
        false,
        false,
        can_always,
        exec_get_compliance_config,
    );
    register_cmd(
        entries,
        "proof.setComplianceConfig",
        false,
        false,
        can_always,
        exec_set_compliance_config,
    );
    register_cmd(
        entries,
        "proof.checkCompliance",
        false,
        false,
        can_always,
        exec_check_compliance,
    );
    register_cmd(
        entries,
        "proof.applyComplianceFix",
        true,
        true,
        can_replace,
        exec_apply_compliance_fix,
    );
    register_cmd(
        entries,
        "proof.ignoreComplianceOccurrence",
        false,
        false,
        can_always,
        exec_ignore_compliance_occurrence,
    );
    register_cmd(
        entries,
        "proof.clearIgnoredComplianceOccurrences",
        false,
        false,
        can_always,
        exec_clear_ignored_compliance_occurrences,
    );
    register_cmd(
        entries,
        "proof.listCompliancePacks",
        false,
        false,
        can_always,
        exec_list_compliance_packs,
    );
    register_cmd(
        entries,
        "proof.installCompliancePack",
        false,
        false,
        can_always,
        exec_install_compliance_pack,
    );
    register_cmd(
        entries,
        "proof.removeCompliancePack",
        false,
        false,
        can_always,
        exec_remove_compliance_pack,
    );
}

fn can_always(_session: &EditorSession) -> super::CanExecuteState {
    enabled_state(false)
}

fn can_replace(session: &EditorSession) -> super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    enabled_state(false)
}

fn can_set_hyphenation(session: &EditorSession) -> super::CanExecuteState {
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

fn resolve_span_language_from_runs(runs: &[ParagraphProofRun], utf16_start: u32) -> LanguageTag {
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

fn hydrate_spelling_suggestions(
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

fn exec_check_document(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let mut spans = collect_all_proof_spans(session)?;
    hydrate_spelling_suggestions(session, &mut spans, 256);
    let serialized: Vec<Value> = spans.iter().map(serialize_proof_span).collect();
    Ok((false, json!({ "spans": serialized })))
}

fn exec_suggestions_at_caret(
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

fn exec_replace_misspelling(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let replacement = super::req_str(map, "replacement")?;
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

fn exec_ignore_word(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let word = resolve_target_word(session, opt_str(map, "word")?)?;
    let inserted = session.proof_mut().ignore_word(&word);
    Ok((inserted, json!({ "word": word, "added": inserted })))
}

fn exec_add_custom_word(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let word = resolve_target_word(session, opt_str(map, "word")?)?;
    let inserted = session.proof_mut().add_custom_word(&word);
    Ok((inserted, json!({ "word": word, "added": inserted })))
}

struct RunLanguagePatch {
    lang: Option<Option<String>>,
    east_asia: Option<Option<String>>,
    bidi: Option<Option<String>>,
    no_proof: Option<bool>,
}

fn exec_set_document_language(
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

fn collect_all_language_stories(pkg: &OoxmlPackage) -> Vec<(StoryScope, &'static str)> {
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

fn resolve_story_from_obj(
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

fn exec_set_run_language(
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

fn build_span_language_ops(
    session: &EditorSession,
    story: &StoryScope,
    paragraph_id: NodeId,
    start_proj: usize,
    end_proj: usize,
    patch: &RunLanguagePatch,
) -> Result<Vec<TreeDocOp>, CommandError> {
    let final_ranges =
        session.projected_to_final_ranges(story, paragraph_id, start_proj, end_proj);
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

fn exec_set_run_language_batch(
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
        let obj = item
            .as_object()
            .ok_or_else(|| CommandError::BadRequest("each span entry must be an object".to_owned()))?;
        let story = resolve_story_from_obj(session, obj)?.unwrap_or_else(|| default_story.clone());
        let pid = opt_node_id(obj, "paragraphId")?.ok_or_else(|| {
            CommandError::BadRequest("each span entry requires `paragraphId`".to_owned())
        })?;
        let start = opt_usize(obj, "start")?.ok_or_else(|| {
            CommandError::BadRequest("each span entry requires `start`".to_owned())
        })?;
        let end = opt_usize(obj, "end")?.ok_or_else(|| {
            CommandError::BadRequest("each span entry requires `end`".to_owned())
        })?;
        if start >= end {
            return Err(CommandError::BadRequest(
                "each span entry requires `start < end`".to_owned(),
            ));
        }
        let ops = build_span_language_ops(session, &story, pid, start, end, patch)?;
        let story_key = serde_json::to_string(&story).unwrap_or_default();
        let entry = grouped.entry(story_key).or_insert_with(|| (story, Vec::new()));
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

struct CollectedLangSpan {
    story: StoryScope,
    part_id: String,
    story_kind: &'static str,
    paragraph_id: u64,
    utf16_start: u32,
    utf16_end: u32,
    language: String,
    text: String,
}

fn truncate_fragment(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count <= max_chars {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

struct LangScanTarget<'a> {
    scope: &'a StoryScope,
    part_id_str: &'a str,
    story_kind: &'static str,
    main_language: &'a str,
}

fn collect_paragraph_foreign_spans(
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

fn flush_open_lang_span(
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

fn exec_list_language_spans(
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

fn exec_list_dictionaries(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let packs = session.proof().list_dictionary_packs();
    Ok((false, json!({ "packs": packs })))
}

fn exec_install_dictionary(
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

fn read_install_dictionary_inputs(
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

fn read_sandboxed_utf8_dict(session: &EditorSession, raw: &str) -> Result<String, CommandError> {
    let (_, bytes) = read_sandboxed_regular_file(
        session.sandbox(),
        Path::new(raw.trim()),
        MAX_DICTIONARY_BYTES,
    )?;
    String::from_utf8(bytes).map_err(|_| {
        CommandError::BadRequest(format!("dictionary file `{raw}` is not valid UTF-8"))
    })
}

fn exec_remove_dictionary(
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

fn exec_list_custom_words(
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

fn exec_remove_custom_word(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["word"])?;
    let word = validate_non_empty_proof_text(req_str(map, "word")?, "custom word")?;
    let removed = session.proof_mut().remove_custom_word(&word);
    Ok((removed, json!({ "word": word, "removed": removed })))
}

fn exec_get_grammar_config(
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

fn exec_set_grammar_config(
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

fn parse_rule_config_patch(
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

fn parse_disabled_rules_array(raw: &Value) -> Result<BTreeSet<String>, CommandError> {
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

fn parse_languagetool_patch(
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

fn parse_camel_or_snake_bool(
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

fn parse_camel_or_snake_u32(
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

fn exec_ignore_rule(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["ruleId"])?;
    let rule_id = validate_non_empty_proof_text(req_str(map, "ruleId")?, "ruleId")?;
    let added = session.proof_mut().ignore_rule(&rule_id);
    Ok((added, json!({ "ruleId": rule_id, "added": added })))
}

fn extract_paragraph_proof_runs(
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

fn exec_check_languagetool(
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

fn exec_get_hyphenation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let settings = read_hyphenation_settings(session.package());
    Ok((false, serde_json::to_value(settings)?))
}

fn exec_set_hyphenation(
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

fn parse_hyphenation_patch(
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

fn opt_u8_field(map: &Map<String, Value>, key: &str) -> Result<Option<u8>, CommandError> {
    let Some(v) = opt_u64(map, key)? else {
        return Ok(None);
    };
    u8::try_from(v)
        .map(Some)
        .map_err(|_| CommandError::BadRequest(format!("`{key}` exceeds u8 range")))
}

fn parse_word_spacing_patch(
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

fn parse_camel_or_snake_u16(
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

fn exec_thesaurus_lookup(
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

fn exec_replace_with_synonym(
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

fn resolve_synonym_target_span(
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

fn resolve_word_span_at_selection(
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

fn resolve_caret_run_language(session: &EditorSession) -> Result<LanguageTag, CommandError> {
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

fn validate_non_empty_proof_text(raw: &str, label: &str) -> Result<String, CommandError> {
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

fn parse_strict_language_tag(raw: &str) -> Result<LanguageTag, CommandError> {
    let trimmed = raw.trim();
    if trimmed.len() > 64 || !is_xml_safe(trimmed) {
        return Err(CommandError::BadRequest(format!(
            "invalid BCP-47 language tag `{raw}`"
        )));
    }
    parse_strict_bcp47_tag(trimmed)
        .map_err(|_| CommandError::BadRequest(format!("invalid BCP-47 language tag `{raw}`")))
}

fn validate_opt_lang_tag(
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

fn is_valid_bcp47_like(tag: &str) -> bool {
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

fn resolve_target_word(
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
    let spans = collect_all_proof_spans(session)?;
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

fn slice_utf16(text: &str, start: usize, end: usize) -> Option<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if start >= end || end > units.len() {
        return None;
    }
    String::from_utf16(&units[start..end]).ok()
}

fn collect_all_proof_spans(session: &mut EditorSession) -> Result<Vec<ProofSpan>, CommandError> {
    let layout = session.ensure_layout()?;
    let mut out = Vec::new();
    let mut seen: BTreeSet<(u64, u32, u32, String)> = BTreeSet::new();
    for page in layout.pages.iter() {
        collect_page_proof_spans(page, &mut out, &mut seen);
    }
    Ok(out)
}

fn collect_page_proof_spans(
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

fn collect_blocks_proof_spans(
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

fn serialize_proof_span(sp: &ProofSpan) -> Value {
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

fn parse_compliance_domain_str(raw: &str) -> Result<ComplianceDomain, CommandError> {
    match raw {
        "writing" => Ok(ComplianceDomain::Writing),
        "orthography" => Ok(ComplianceDomain::Orthography),
        "typography" => Ok(ComplianceDomain::Typography),
        other => Err(CommandError::BadRequest(format!(
            "unsupported compliance domain `{other}`"
        ))),
    }
}

fn find_story_for_paragraph(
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

fn paragraph_text_for_id(session: &EditorSession, pid: NodeId) -> Option<String> {
    let (_, part_id) = find_story_for_paragraph(session, pid)?;
    let part = session.package().part(&part_id)?;
    let para = find_element_in_part(part, pid)?;
    Some(session.project_paragraph_text(para))
}

fn extract_context_windows(text: &str, start_utf16: usize, end_utf16: usize) -> (String, String) {
    let units: Vec<u16> = text.encode_utf16().collect();
    let s = start_utf16.min(units.len());
    let e = end_utf16.clamp(s, units.len());
    let before_start = s.saturating_sub(24);
    let after_end = e.saturating_add(24).min(units.len());
    let before = String::from_utf16_lossy(&units[before_start..s]);
    let after = String::from_utf16_lossy(&units[e..after_end]);
    (before, after)
}

fn exec_get_compliance_config(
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

fn exec_set_compliance_config(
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
            "disabledRules",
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
    if let Some(raw_rules) = map.get("disabledRules")
        && !raw_rules.is_null()
    {
        let parsed = parse_disabled_rules_array(raw_rules)?;
        if parsed.len() > MAX_DISABLED_COMPLIANCE_RULES {
            return Err(CommandError::BadRequest(format!(
                "`disabledRules` exceeds {MAX_DISABLED_COMPLIANCE_RULES} entries"
            )));
        }
        next.disabled_rules = parsed;
    }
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

fn exec_check_compliance(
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

    let spans = collect_all_proof_spans(session)?;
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
        }
        let text = para_texts
            .entry(sp.paragraph_id.0)
            .or_insert_with(|| paragraph_text_for_id(session, sp.paragraph_id).unwrap_or_default());
        let start = u32_to_usize(sp.utf16_start);
        let end = u32_to_usize(sp.utf16_end);
        let current_text = slice_utf16(text, start, end).unwrap_or_default();
        let (context_before, context_after) = extract_context_windows(text, start, end);
        issues.push(json!({
            "paragraphId": sp.paragraph_id.0,
            "utf16Start": sp.utf16_start,
            "utf16End": sp.utf16_end,
            "ruleId": sp.code,
            "ruleTitle": meta.rule_title,
            "domain": meta.domain,
            "language": meta.language,
            "message": sp.message,
            "sourceRef": meta.source_ref,
            "occurrenceHash": meta.occurrence_hash,
            "autoFixSafe": meta.auto_fix_safe,
            "currentText": current_text,
            "contextBefore": context_before,
            "contextAfter": context_after,
            "suggestions": sp.suggestions,
        }));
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
                "ignoredCount": session.proof().ignored_compliance_occurrence_count(),
            },
        }),
    ))
}

fn exec_apply_compliance_fix(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["paragraphId", "start", "end", "replacement", "expectedText"],
    )?;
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

fn exec_ignore_compliance_occurrence(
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

fn exec_clear_ignored_compliance_occurrences(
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

fn exec_list_compliance_packs(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let packs = session.proof().list_compliance_packs();
    Ok((false, json!({ "packs": packs })))
}

fn exec_install_compliance_pack(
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
    Ok((true, json!({ "pack": pack })))
}

fn exec_remove_compliance_pack(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["language"])?;
    let lang = parse_strict_language_tag(req_str(map, "language")?)?;
    let removed = session.proof_mut().remove_user_compliance_pack(&lang)?;
    Ok((
        removed,
        json!({ "language": lang.as_str(), "removed": removed }),
    ))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::CommandId;
    use rocx_layout::CaretPosition;
    use rocx_store::{OoxmlPackage, StoryScope, project_final_paragraph_text};
    use serde_json::json;

    use crate::commands::{CommandOutcome, CommandRequest};
    use crate::error::CommandError;
    use crate::selection::DocumentSelection;
    use crate::session::{EditorSession, SessionConfig};

    fn exec(
        s: &mut EditorSession,
        name: &str,
        params: serde_json::Value,
    ) -> Result<CommandOutcome, CommandError> {
        s.execute_command(CommandRequest::new(CommandId::new(name).unwrap(), params))
    }

    #[test]
    fn proofing_commands_cover_check_suggest_replace_ignore_custom_and_language_edges() {
        let mut s =
            EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
                .expect("blank");
        let empty_chk = exec(&mut s, "proof.checkDocument", json!({})).expect("check empty");
        assert!(empty_chk.data["spans"].as_array().unwrap().is_empty());

        exec(&mut s, "edit.insertText", json!({ "text": "Teh qwick" })).unwrap();
        let pid = s.store().body().index().paragraphs()[0];
        let part_id = s.package().main_part_id().clone();
        s.set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: pid,
                utf16_offset: 1,
            },
        ))
        .unwrap();

        let _sug = exec(&mut s, "proof.suggestionsAtCaret", json!({})).unwrap();
        assert!(
            exec(
                &mut s,
                "proof.replaceMisspelling",
                json!({ "replacement": "The", "start": 3, "end": 1 })
            )
            .is_err()
        );
        exec(
            &mut s,
            "proof.replaceMisspelling",
            json!({ "replacement": "The", "start": 0, "end": 3 }),
        )
        .unwrap();
        let text_after = {
            let para = rocx_store::ops::find_element_in_part(s.package().main_part(), pid).unwrap();
            project_final_paragraph_text(para)
        };
        assert!(text_after.starts_with("The"));

        assert!(exec(&mut s, "proof.ignoreWord", json!({ "word": "   " })).is_err());
        assert!(exec(&mut s, "proof.ignoreWord", json!({})).is_err());
        exec(&mut s, "proof.ignoreWord", json!({ "word": "qwick" })).unwrap();
        assert!(exec(&mut s, "proof.addCustomWord", json!({ "word": "" })).is_err());
        exec(&mut s, "proof.addCustomWord", json!({ "word": "Rocx" })).unwrap();

        assert!(exec(&mut s, "proof.setRunLanguage", json!({})).is_err());
        assert!(
            exec(
                &mut s,
                "proof.setRunLanguage",
                json!({ "lang": "invalid language!" })
            )
            .is_err()
        );
        assert!(
            exec(
                &mut s,
                "proof.setRunLanguage",
                json!({ "lang": "en-US", "start": 0 })
            )
            .is_err()
        );
        assert!(
            exec(
                &mut s,
                "proof.setRunLanguage",
                json!({ "lang": "en-US", "start": 4, "end": 2 })
            )
            .is_err()
        );
        s.set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: pid,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: pid,
                    utf16_offset: 3,
                },
            )
            .unwrap(),
        )
        .unwrap();
        exec(
            &mut s,
            "proof.setRunLanguage",
            json!({ "lang": "en-US", "noProof": true }),
        )
        .unwrap();
        exec(&mut s, "proof.setRunLanguage", json!({ "lang": null })).unwrap();
    }

    #[test]
    fn m19_proofing_hyphenation_and_thesaurus_commands_round_trip() {
        use std::sync::atomic::{AtomicU64, Ordering};

        static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_root =
            std::env::temp_dir().join(format!("rocx-m19-cmd-test-{}-{seq}", std::process::id()));
        let allowed_dir = temp_root.join("allowed");
        let outside_dir = temp_root.join("outside");
        std::fs::create_dir_all(&allowed_dir).expect("mkdir allowed");
        std::fs::create_dir_all(&outside_dir).expect("mkdir outside");

        let config = SessionConfig {
            sandbox: crate::PathSandbox::confined(
                vec![allowed_dir.clone()],
                vec![allowed_dir.clone()],
            ),
            ..SessionConfig::default()
        };
        let mut s = EditorSession::from_package(OoxmlPackage::new_blank(), None, config)
            .expect("confined blank session");

        verify_dictionaries_and_custom_words(&mut s, &allowed_dir, &outside_dir);
        verify_grammar_and_languagetool(&mut s);
        verify_hyphenation_and_suppress_auto_hyphens(&mut s);
        verify_thesaurus_and_protection(&mut s);

        let _ = std::fs::remove_dir_all(&temp_root);
    }

    fn verify_dictionaries_and_custom_words(
        s: &mut EditorSession,
        allowed_dir: &std::path::Path,
        outside_dir: &std::path::Path,
    ) {
        let sv_aff_allowed = allowed_dir.join("sv-SE.aff");
        let sv_dic_allowed = allowed_dir.join("sv-SE.dic");
        std::fs::write(&sv_aff_allowed, "SET UTF-8\n").expect("write allowed aff");
        std::fs::write(&sv_dic_allowed, "1\nhej\n").expect("write allowed dic");
        let sv_aff_outside = outside_dir.join("sv-SE.aff");
        let sv_dic_outside = outside_dir.join("sv-SE.dic");
        std::fs::write(&sv_aff_outside, "SET UTF-8\n").expect("write outside aff");
        std::fs::write(&sv_dic_outside, "1\nhej\n").expect("write outside dic");

        let dicts = exec(s, "proof.listDictionaries", json!({})).expect("proof.listDictionaries");
        let packs = dicts.data["packs"].as_array().expect("packs array");
        assert_eq!(packs.len(), 26);
        let en_us = packs
            .iter()
            .find(|p| p["language"] == "en-US")
            .expect("en-US pack");
        assert_eq!(en_us["has_hyphenation"], true);
        assert_eq!(en_us["has_thesaurus"], true);

        let outside_err = exec(
            s,
            "proof.installDictionary",
            json!({
                "language": "sv-SE",
                "affPath": sv_aff_outside,
                "dicPath": sv_dic_outside
            }),
        )
        .expect_err("outside sandbox path must fail");
        assert!(matches!(outside_err, CommandError::SandboxViolation(_)));

        assert!(
            exec(
                s,
                "proof.installDictionary",
                json!({
                    "language": "sv-SE",
                    "affPath": sv_aff_allowed,
                    "dicText": "1\nhej\n"
                })
            )
            .is_err()
        );

        exec(
            s,
            "proof.installDictionary",
            json!({
                "language": "sv-SE",
                "affPath": sv_aff_allowed,
                "dicPath": sv_dic_allowed
            }),
        )
        .expect("confined installDictionary via paths");
        let packs_after = exec(s, "proof.listDictionaries", json!({})).unwrap();
        assert!(
            packs_after.data["packs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["language"] == "sv-SE" && p["source"] == "User")
        );

        let rm_sv = exec(s, "proof.removeDictionary", json!({ "language": "sv-SE" }))
            .expect("remove user pack");
        assert_eq!(rm_sv.data["removed"], true);
        assert!(exec(s, "proof.removeDictionary", json!({ "language": "en-US" })).is_err());

        exec(
            s,
            "proof.installDictionary",
            json!({
                "language": "da-DK",
                "affText": "SET UTF-8\n",
                "dicText": "1\ntak\n"
            }),
        )
        .expect("installDictionary via bounded text");
        assert_eq!(
            exec(s, "proof.removeDictionary", json!({ "language": "da-DK" }))
                .unwrap()
                .data["removed"],
            true
        );

        exec(s, "proof.addCustomWord", json!({ "word": "RocxCustom" })).unwrap();
        let cw = exec(s, "proof.listCustomWords", json!({})).unwrap();
        assert_eq!(cw.data["words"], json!(["rocxcustom"]));
        let rm_cw = exec(s, "proof.removeCustomWord", json!({ "word": "RocxCustom" }))
            .expect("removeCustomWord");
        assert_eq!(rm_cw.data["removed"], true);
        let cw2 = exec(s, "proof.listCustomWords", json!({})).unwrap();
        assert_eq!(cw2.data["words"], json!([]));
    }

    fn verify_grammar_and_languagetool(s: &mut EditorSession) {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let gc = exec(s, "proof.getGrammarConfig", json!({})).expect("getGrammarConfig");
        assert_eq!(gc.data["rules"].as_array().unwrap().len(), 14);
        assert_eq!(gc.data["config"]["check_spelling"], true);
        assert_eq!(gc.data["languageTool"]["enabled"], false);

        assert!(
            exec(
                s,
                "proof.setGrammarConfig",
                json!({
                    "languageTool": {
                        "enabled": true,
                        "endpoint": "http://169.254.169.254/v2/check",
                        "allowRemote": false
                    }
                })
            )
            .is_err()
        );

        exec(s, "edit.insertText", json!({ "text": "The the Quick car" })).unwrap();
        let pid = s.store().body().index().paragraphs()[0];
        let spans_before = exec(s, "proof.checkDocument", json!({})).unwrap();
        assert!(
            spans_before.data["spans"]
                .as_array()
                .unwrap()
                .iter()
                .any(|sp| sp["code"] == "grammar.repeated_word")
        );

        exec(
            s,
            "proof.ignoreRule",
            json!({ "ruleId": "grammar.repeated_word" }),
        )
        .expect("ignoreRule");
        let spans_ignored = exec(s, "proof.checkDocument", json!({})).unwrap();
        assert!(
            !spans_ignored.data["spans"]
                .as_array()
                .unwrap()
                .iter()
                .any(|sp| sp["code"] == "grammar.repeated_word")
        );

        exec(
            s,
            "proof.setGrammarConfig",
            json!({
                "checkStyle": false,
                "disabledRules": ["grammar.mixed_case_word"]
            }),
        )
        .expect("setGrammarConfig");
        let gc2 = exec(s, "proof.getGrammarConfig", json!({})).unwrap();
        assert_eq!(gc2.data["config"]["check_style"], false);
        assert_eq!(
            gc2.data["config"]["disabled_rules"],
            json!(["grammar.mixed_case_word"])
        );

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LT");
        let port = listener.local_addr().unwrap().port();
        let server_thread = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let body = r#"{"matches":[{"message":"LT demo","offset":0,"length":3,"replacements":[{"value":"A"}],"rule":{"id":"LT_DEMO","issueType":"grammar"}}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        exec(
            s,
            "proof.setGrammarConfig",
            json!({
                "languageTool": {
                    "enabled": true,
                    "endpoint": format!("http://127.0.0.1:{port}/v2/check"),
                    "allowRemote": false,
                    "timeoutMs": 2000
                }
            }),
        )
        .expect("enable mock LT");
        let lt_res = exec(
            s,
            "proof.checkLanguageTool",
            json!({ "paragraphId": pid.0 }),
        )
        .expect("checkLanguageTool");
        let _ = server_thread.join();
        assert_eq!(lt_res.data["matchCount"], 1);
        let doc_with_lt = exec(s, "proof.checkDocument", json!({})).unwrap();
        assert!(
            doc_with_lt.data["spans"]
                .as_array()
                .unwrap()
                .iter()
                .any(|sp| sp["code"] == "languagetool.LT_DEMO")
        );

        exec(
            s,
            "proof.setGrammarConfig",
            json!({
                "languageTool": {
                    "enabled": true,
                    "endpoint": format!("http://127.0.0.1:{port}/v2/check"),
                    "timeoutMs": 200
                }
            }),
        )
        .unwrap();
        let lt_offline =
            exec(s, "proof.checkLanguageTool", json!({})).expect("offline LT degrades gracefully");
        assert!(lt_offline.data["degradedReason"].is_string());
    }

    fn verify_hyphenation_and_suppress_auto_hyphens(s: &mut EditorSession) {
        use rocx_contracts::{HyphenationAcrossPageRule, HyphenationSettings};
        use rocx_store::serialize_ooxml_part;

        let hyph0: HyphenationSettings = serde_json::from_value(
            exec(s, "proof.getHyphenation", json!({}))
                .expect("getHyphenation")
                .data,
        )
        .expect("deserialize HyphenationSettings");
        assert!(!hyph0.auto_hyphenation);

        exec(
            s,
            "proof.setHyphenation",
            json!({
                "autoHyphenation": true,
                "hyphenateCaps": false,
                "hyphenationZoneTwips": 480,
                "consecutiveHyphenLimit": 2,
                "minWordLength": 6,
                "minLeadingChars": 3,
                "minTrailingChars": 2,
                "acrossPageRule": "moveWord",
                "wordSpacing": {
                    "enabled": true,
                    "minPct": 75,
                    "desiredPct": 100,
                    "maxPct": 140
                }
            }),
        )
        .expect("setHyphenation");
        let hyph1: HyphenationSettings =
            serde_json::from_value(exec(s, "proof.getHyphenation", json!({})).unwrap().data)
                .unwrap();
        assert!(hyph1.auto_hyphenation);
        assert!(!hyph1.hyphenate_caps);
        assert_eq!(hyph1.across_page_rule, HyphenationAcrossPageRule::MoveWord);
        assert!(hyph1.word_spacing.enabled);
        assert_eq!(hyph1.word_spacing.min_pct, 75);

        exec(
            s,
            "paragraph.suppressAutoHyphens",
            json!({ "suppress": true }),
        )
        .expect("suppressAutoHyphens true");
        let xml1 =
            String::from_utf8(serialize_ooxml_part(s.package().main_part()).unwrap()).unwrap();
        assert!(xml1.contains("<w:suppressAutoHyphens/>"));

        exec(
            s,
            "paragraph.format",
            json!({ "suppressAutoHyphens": false }),
        )
        .expect("paragraph.format suppressAutoHyphens false");
        let xml2 =
            String::from_utf8(serialize_ooxml_part(s.package().main_part()).unwrap()).unwrap();
        assert!(!xml2.contains("<w:suppressAutoHyphens/>"));
    }

    fn verify_thesaurus_and_protection(s: &mut EditorSession) {
        use rocx_store::serialize_ooxml_part;

        let pid = s.store().body().index().paragraphs()[0];
        let part_id = s.package().main_part_id().clone();
        exec(s, "edit.selectAll", json!({})).unwrap();
        exec(s, "edit.insertText", json!({ "text": "Happy world" })).unwrap();
        s.set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: pid,
                utf16_offset: 2,
            },
        ))
        .unwrap();

        let th = exec(s, "proof.thesaurusLookup", json!({})).expect("thesaurusLookup at caret");
        assert_eq!(th.data["found"], true);
        let first_syn = th.data["entry"]["senses"][0]["synonyms"][0]
            .as_str()
            .expect("synonym string")
            .to_owned();

        exec(
            s,
            "proof.replaceWithSynonym",
            json!({ "synonym": first_syn.to_lowercase() }),
        )
        .expect("replaceWithSynonym preserves Title casing");
        let text_replaced = {
            let para = rocx_store::ops::find_element_in_part(s.package().main_part(), pid).unwrap();
            project_final_paragraph_text(para)
        };
        assert!(text_replaced.starts_with(&first_syn));

        exec(s, "edit.undo", json!({})).expect("undo replaceWithSynonym");
        let text_undone = {
            let para = rocx_store::ops::find_element_in_part(s.package().main_part(), pid).unwrap();
            project_final_paragraph_text(para)
        };
        assert_eq!(text_undone, "Happy world");
        exec(s, "edit.redo", json!({})).expect("redo replaceWithSynonym");

        exec(s, "review.toggleTrackChanges", json!({ "enabled": true })).unwrap();
        s.set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: pid,
                utf16_offset: 2,
            },
        ))
        .unwrap();
        exec(s, "proof.replaceWithSynonym", json!({ "synonym": "glad" }))
            .expect("tracked replaceWithSynonym");
        let xml_tracked =
            String::from_utf8(serialize_ooxml_part(s.package().main_part()).unwrap()).unwrap();
        assert!(xml_tracked.contains("<w:del"));
        assert!(xml_tracked.contains("<w:ins"));

        exec(
            s,
            "review.setDocumentProtection",
            json!({ "edit": "readOnly", "enforced": true }),
        )
        .unwrap();
        assert!(matches!(
            exec(
                s,
                "proof.setHyphenation",
                json!({ "autoHyphenation": false })
            ),
            Err(CommandError::Rejected(_))
        ));
        assert!(matches!(
            exec(
                s,
                "paragraph.suppressAutoHyphens",
                json!({ "suppress": true })
            ),
            Err(CommandError::Rejected(_))
        ));
        assert!(matches!(
            exec(
                s,
                "proof.replaceWithSynonym",
                json!({ "synonym": "joyful" })
            ),
            Err(CommandError::Rejected(_))
        ));
    }

    #[test]
    fn m19_proofing_and_hyphenation_edge_cases_and_validation() {
        use std::sync::atomic::{AtomicU64, Ordering};

        static EDGE_SEQ: AtomicU64 = AtomicU64::new(1);
        let seq = EDGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("rocx-m19-edge-{}-{seq}", std::process::id()));
        std::fs::create_dir_all(&root).expect("mkdir");
        let bad_utf8 = root.join("bad.aff");
        std::fs::write(&bad_utf8, [0xff, 0xfe]).expect("bad utf8");
        let ok_dic = root.join("ok.dic");
        std::fs::write(&ok_dic, "1\nfoo\n").expect("ok dic");

        let mut s = EditorSession::from_package(
            OoxmlPackage::new_blank(),
            None,
            SessionConfig {
                sandbox: crate::PathSandbox::confined(vec![root.clone()], vec![root.clone()]),
                ..SessionConfig::default()
            },
        )
        .expect("blank");

        verify_install_grammar_and_lt_edges(&mut s, &bad_utf8, &ok_dic);
        verify_hyphenation_and_thesaurus_edges(&mut s);

        let _ = std::fs::remove_dir_all(&root);
    }

    fn verify_install_grammar_and_lt_edges(
        s: &mut EditorSession,
        bad_utf8: &std::path::Path,
        ok_dic: &std::path::Path,
    ) {
        assert!(exec(s, "proof.listDictionaries", json!({ "extra": 1 })).is_err());
        assert!(
            exec(
                s,
                "proof.installDictionary",
                json!({ "language": "und", "affText": "SET UTF-8\n", "dicText": "1\nx\n" })
            )
            .is_err()
        );
        assert!(exec(s, "proof.installDictionary", json!({ "language": "sv-SE" })).is_err());
        assert!(
            exec(
                s,
                "proof.installDictionary",
                json!({ "language": "sv-SE", "affText": " ", "dicText": "1\nx\n" })
            )
            .is_err()
        );
        assert!(
            exec(
                s,
                "proof.installDictionary",
                json!({ "language": "sv-SE", "affPath": bad_utf8, "dicPath": ok_dic })
            )
            .is_err()
        );
        let huge = "a".repeat(rocx_proof::MAX_DICTIONARY_BYTES + 1);
        assert!(matches!(
            exec(
                s,
                "proof.installDictionary",
                json!({ "language": "sv-SE", "affText": huge, "dicText": "1\nx\n" })
            ),
            Err(CommandError::Engine(_))
        ));

        assert_eq!(
            exec(s, "proof.removeDictionary", json!({ "language": "ja-JP" }))
                .unwrap()
                .data["removed"],
            false
        );
        assert!(exec(s, "proof.removeDictionary", json!({ "language": "bad!" })).is_err());
        assert_eq!(
            exec(s, "proof.removeCustomWord", json!({ "word": "missing" }))
                .unwrap()
                .data["removed"],
            false
        );
        assert!(exec(s, "proof.removeCustomWord", json!({ "word": " " })).is_err());

        assert!(exec(s, "proof.setGrammarConfig", json!({})).is_err());
        assert!(
            exec(
                s,
                "proof.setGrammarConfig",
                json!({ "disabledRules": "notArray" })
            )
            .is_err()
        );
        assert!(
            exec(
                s,
                "proof.setGrammarConfig",
                json!({ "languageTool": { "allowRemote": true, "allow_remote": false } })
            )
            .is_err()
        );
        assert!(exec(s, "proof.ignoreRule", json!({ "ruleId": "  " })).is_err());
        assert_eq!(
            exec(
                s,
                "proof.ignoreRule",
                json!({ "ruleId": "style.wordiness" })
            )
            .unwrap()
            .data["added"],
            true
        );
        assert_eq!(
            exec(
                s,
                "proof.ignoreRule",
                json!({ "ruleId": "style.wordiness" })
            )
            .unwrap()
            .data["added"],
            false
        );

        let lt_disabled = exec(s, "proof.checkLanguageTool", json!({})).unwrap();
        assert_eq!(lt_disabled.data["enabled"], false);
        assert_eq!(lt_disabled.data["checkedParagraphs"], 0);
        exec(
            s,
            "proof.setGrammarConfig",
            json!({ "languageTool": { "enabled": true } }),
        )
        .unwrap();
        assert!(
            exec(
                s,
                "proof.checkLanguageTool",
                json!({ "paragraphId": 999_999 })
            )
            .is_err()
        );
    }

    fn verify_hyphenation_and_thesaurus_edges(s: &mut EditorSession) {
        assert!(exec(s, "proof.setHyphenation", json!({})).is_err());
        assert!(
            exec(
                s,
                "proof.setHyphenation",
                json!({ "acrossPageRule": "bogus" })
            )
            .is_err()
        );
        assert!(exec(s, "proof.setHyphenation", json!({ "minWordLength": 99 })).is_err());
        assert!(
            exec(
                s,
                "proof.setHyphenation",
                json!({ "wordSpacing": { "minPct": 70, "min_pct": 80 } })
            )
            .is_err()
        );

        exec(
            s,
            "proof.setHyphenation",
            json!({ "autoHyphenation": true }),
        )
        .unwrap();
        exec(s, "edit.undo", json!({})).unwrap();
        assert_eq!(
            exec(s, "proof.getHyphenation", json!({})).unwrap().data["auto_hyphenation"],
            false
        );
        exec(s, "edit.redo", json!({})).unwrap();
        assert_eq!(
            exec(s, "proof.getHyphenation", json!({})).unwrap().data["auto_hyphenation"],
            true
        );

        exec(s, "edit.insertText", json!({ "text": "   HAPPY" })).unwrap();
        let pid = s.store().body().index().paragraphs()[0];
        let part_id = s.package().main_part_id().clone();
        s.set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: pid,
                utf16_offset: 1,
            },
        ))
        .unwrap();
        assert!(exec(s, "proof.thesaurusLookup", json!({})).is_err());
        let not_found = exec(
            s,
            "proof.thesaurusLookup",
            json!({ "word": "zzzznotaword", "language": "en-US" }),
        )
        .unwrap();
        assert_eq!(not_found.data["found"], false);
        assert!(
            exec(
                s,
                "proof.thesaurusLookup",
                json!({ "word": "happy", "language": "bad!" })
            )
            .is_err()
        );

        // Caret run w:lang fallback (de-DE).
        exec(
            s,
            "proof.setRunLanguage",
            json!({ "lang": "de-DE", "paragraphId": pid.0, "start": 3, "end": 8 }),
        )
        .unwrap();
        s.set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: pid,
                utf16_offset: 5,
            },
        ))
        .unwrap();
        let lang_fallback = exec(s, "proof.thesaurusLookup", json!({})).unwrap();
        assert_eq!(lang_fallback.data["language"], "de-DE");

        assert!(
            exec(
                s,
                "proof.replaceWithSynonym",
                json!({ "synonym": "glad", "start": 3 })
            )
            .is_err()
        );
        assert!(
            exec(
                s,
                "proof.replaceWithSynonym",
                json!({ "synonym": "glad", "start": 5, "end": 3 })
            )
            .is_err()
        );
        exec(
            s,
            "proof.replaceWithSynonym",
            json!({ "synonym": "glad", "paragraphId": pid.0, "start": 3, "end": 8 }),
        )
        .expect("explicit range preserves ALL CAPS");
        let para = rocx_store::ops::find_element_in_part(s.package().main_part(), pid).unwrap();
        assert_eq!(project_final_paragraph_text(para), "   GLAD");
    }

    #[test]
    fn set_document_language_en_gb_updates_large_document_and_preserves_empty_paragraphs() {
        let mut text = String::new();
        for idx in 0..1000 {
            text.push_str(&format!("Sentence {idx}\n"));
        }
        let import = rocx_io::FormatRegistry::with_builtin_codecs()
            .import_bytes(
                &rocx_io::FormatId::PlainText,
                text.as_bytes(),
                &rocx_io::ImportOptions::default(),
            )
            .expect("import 1000 paragraphs");
        let mut s = EditorSession::from_import_result(import, None, SessionConfig::default())
            .expect("session");

        let start = std::time::Instant::now();
        let outcome = exec(
            &mut s,
            "proof.setRunLanguage",
            json!({ "scope": "document", "lang": "en-GB" }),
        )
        .expect("document-wide en-GB language update");
        assert_eq!(outcome.data["scope"], "document");
        assert_eq!(outcome.data["paragraphsUpdated"], 1000);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "expected fast document language command, took {:?}",
            start.elapsed()
        );
        let _ = s
            .ensure_layout()
            .expect("layout succeeds after en-GB change");
    }

    #[test]
    fn compliance_commands_check_apply_ignore_configure_and_undo_cleanly() {
        let mut s =
            EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
                .expect("blank");

        let cfg =
            exec(&mut s, "proof.getComplianceConfig", json!({})).expect("getComplianceConfig");
        assert_eq!(cfg.data["config"]["enabled"], true);
        assert_eq!(cfg.data["packs"].as_array().unwrap().len(), 18);

        exec(
            &mut s,
            "edit.insertText",
            json!({ "text": "The colour--is bad due to the fact that \"yes\"." }),
        )
        .unwrap();

        let report = exec(&mut s, "proof.checkCompliance", json!({})).expect("checkCompliance");
        let issues = report.data["issues"].as_array().unwrap();
        assert!(
            issues.len() >= 3,
            "expected >= 3 compliance issues, got {issues:?}"
        );
        assert!(report.data["summary"]["total"].as_u64().unwrap() >= 3);
        assert!(report.data["detectedLanguages"]["en-US"].as_u64().unwrap() >= 1);

        let colour_issue = issues
            .iter()
            .find(|i| i["ruleId"] == "compliance.en-US.orthography.colour_to_color")
            .expect("colour issue");
        let pid = colour_issue["paragraphId"].as_u64().unwrap();
        let start = colour_issue["utf16Start"].as_u64().unwrap();
        let end = colour_issue["utf16End"].as_u64().unwrap();
        let occ_hash = colour_issue["occurrenceHash"].as_u64().unwrap();

        // Stale expectedText must fail cleanly without mutating.
        assert!(
            exec(
                &mut s,
                "proof.applyComplianceFix",
                json!({
                    "paragraphId": pid,
                    "start": start,
                    "end": end,
                    "replacement": "color",
                    "expectedText": "wrong"
                })
            )
            .is_err()
        );

        // Apply valid compliance fix and verify undo restores original text.
        let fixed = exec(
            &mut s,
            "proof.applyComplianceFix",
            json!({
                "paragraphId": pid,
                "start": start,
                "end": end,
                "replacement": "color",
                "expectedText": "colour"
            }),
        )
        .expect("applyComplianceFix");
        assert_eq!(fixed.data["replaced"], "colour");
        assert_eq!(fixed.data["replacement"], "color");

        let para_after = {
            let para = rocx_store::ops::find_element_in_part(
                s.package().main_part(),
                rocx_contracts::NodeId(pid),
            )
            .unwrap();
            project_final_paragraph_text(para)
        };
        assert!(para_after.contains("color"));

        exec(&mut s, "edit.undo", json!({})).expect("undo compliance fix");
        let para_undone = {
            let para = rocx_store::ops::find_element_in_part(
                s.package().main_part(),
                rocx_contracts::NodeId(pid),
            )
            .unwrap();
            project_final_paragraph_text(para)
        };
        assert!(para_undone.contains("colour"));

        // Ignore occurrence ("Don't check this") and verify suppression + clear.
        let ign = exec(
            &mut s,
            "proof.ignoreComplianceOccurrence",
            json!({
                "paragraphId": pid,
                "ruleId": "compliance.en-US.orthography.colour_to_color",
                "occurrenceHash": occ_hash
            }),
        )
        .expect("ignoreComplianceOccurrence");
        assert_eq!(ign.data["ignored"], true);
        assert_eq!(ign.data["ignoredOccurrenceCount"], 1);

        let after_ign = exec(&mut s, "proof.checkCompliance", json!({})).unwrap();
        assert!(
            !after_ign.data["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["ruleId"] == "compliance.en-US.orthography.colour_to_color")
        );

        exec(&mut s, "proof.clearIgnoredComplianceOccurrences", json!({})).unwrap();
        let after_clr = exec(&mut s, "proof.checkCompliance", json!({})).unwrap();
        assert!(
            after_clr.data["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["ruleId"] == "compliance.en-US.orthography.colour_to_color")
        );

        // Domain filter + config toggles.
        exec(
            &mut s,
            "proof.setComplianceConfig",
            json!({ "checkWriting": false, "checkOrthography": false, "checkTypography": true }),
        )
        .unwrap();
        let typo_only = exec(&mut s, "proof.checkCompliance", json!({})).unwrap();
        assert_eq!(typo_only.data["summary"]["writing"], 0);
        assert_eq!(typo_only.data["summary"]["orthography"], 0);
        assert!(typo_only.data["summary"]["typography"].as_u64().unwrap() >= 1);

        let packs = exec(&mut s, "proof.listCompliancePacks", json!({})).unwrap();
        assert_eq!(packs.data["packs"].as_array().unwrap().len(), 18);
    }

    #[test]
    fn list_language_spans_and_batch_set_run_language_cover_stories_and_undo() {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS,
            CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            OoxmlPackage, REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
            REL_TYPE_STYLES, RELS_NS, WML_NS, write_zip_deterministic,
        };

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p>
                    <w:r><w:t>Hello </w:t></w:r>
                    <w:r><w:rPr><w:lang w:val="pt-BR"/></w:rPr><w:t xml:space="preserve">Bom </w:t></w:r>
                    <w:r><w:rPr><w:b/><w:lang w:val="pt-BR"/></w:rPr><w:t>dia</w:t></w:r>
                </w:p>
                <w:p><w:r><w:rPr><w:lang w:val="de-DE"/></w:rPr><w:t xml:space="preserve">   </w:t></w:r></w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rHdr"/></w:sectPr>
            </w:body></w:document>"#
        );
        let hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:rPr><w:lang w:val="fr-FR"/></w:rPr><w:t>Bonjour</w:t></w:r></w:p></w:hdr>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr><w:lang w:val="en-US"/></w:rPr></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/header1.xml".to_owned(), hdr.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let mut s = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        let listed = exec(&mut s, "proof.listLanguageSpans", json!({})).unwrap();
        assert_eq!(listed.data["mainLanguage"], "en-US");
        assert_eq!(listed.data["hasMultipleLanguages"], true);
        let spans = listed.data["spans"].as_array().unwrap();
        // Coalesces "Bom " + "dia" into one pt-BR span; includes whitespace-only de-DE; includes header fr-FR.
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0]["language"], "pt-BR");
        assert_eq!(spans[0]["shortTag"], "BR");
        assert_eq!(spans[0]["textFragment"], "Bom dia");
        assert_eq!(spans[0]["storyKind"], "body");
        assert_eq!(spans[1]["language"], "de-DE");
        assert_eq!(spans[1]["shortTag"], "DE");
        assert_eq!(spans[1]["textFragment"], "");
        assert_eq!(spans[1]["utf16Start"], 0);
        assert_eq!(spans[1]["utf16End"], 3);
        assert_eq!(spans[1]["storyKind"], "body");
        assert_eq!(spans[2]["language"], "fr-FR");
        assert_eq!(spans[2]["shortTag"], "FR");
        assert_eq!(spans[2]["storyKind"], "header");

        // Batch fix all spans to en-US in a single undoable transaction.
        let batch_items: Vec<serde_json::Value> = spans
            .iter()
            .map(|sp| {
                json!({
                    "partId": sp["partId"],
                    "paragraphId": sp["paragraphId"],
                    "start": sp["utf16Start"],
                    "end": sp["utf16End"],
                })
            })
            .collect();
        exec(
            &mut s,
            "proof.setRunLanguage",
            json!({ "lang": "en-US", "spans": batch_items }),
        )
        .unwrap();
        let after = exec(&mut s, "proof.listLanguageSpans", json!({})).unwrap();
        assert_eq!(after.data["hasMultipleLanguages"], false);
        assert_eq!(after.data["spans"].as_array().unwrap().len(), 0);
        s.ensure_layout().expect("layout after batch");
        let layout = s.cached_layout().expect("cached layout");
        let remaining_non_main = layout
            .pages
            .iter()
            .flat_map(|p| p.columns.iter())
            .flat_map(|c| c.blocks.iter())
            .filter_map(|b| match b {
                rocx_layout::BlockBox::Paragraph(para) => Some(para),
                _ => None,
            })
            .flat_map(|para| para.lines.iter())
            .flat_map(|line| line.language_spans.iter())
            .any(|sp| rocx_layout::normalize_bcp47_tag(sp.lang.as_ref()) != "en-US");
        assert!(
            !remaining_non_main,
            "expected zero non-main language_spans in layout after batch conversion"
        );

        // Single undo restores body, whitespace-only, and header foreign spans.
        assert!(s.undo().is_some());
        let undone = exec(&mut s, "proof.listLanguageSpans", json!({})).unwrap();
        assert_eq!(undone.data["hasMultipleLanguages"], true);
        assert_eq!(undone.data["spans"].as_array().unwrap().len(), 3);

        // Document-wide language change also updates docDefaults mainLanguage.
        exec(
            &mut s,
            "proof.setRunLanguage",
            json!({ "scope": "document", "lang": "pt-BR" }),
        )
        .unwrap();
        let after_doc = exec(&mut s, "proof.listLanguageSpans", json!({})).unwrap();
        assert_eq!(after_doc.data["mainLanguage"], "pt-BR");

    }

    #[test]
    fn toggle_language_tags_updates_session_and_command_result() {
        let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(!s.show_language_tags());
        let toggled = exec(&mut s, "view.toggleLanguageTags", json!({})).unwrap();
        assert_eq!(toggled.data["showLanguageTags"], true);
        assert!(s.show_language_tags());
    }
}
