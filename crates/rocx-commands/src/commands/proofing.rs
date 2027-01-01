//! Spellcheck, proofing suggestions, ignored/custom dictionaries (R10), and run language (R9) commands.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rocx_contracts::{
    ComplianceConfig, ComplianceDomain, EngineError, HyphenationAcrossPageRule,
    HyphenationSettings, LanguageToolConfig, MAX_DISABLED_COMPLIANCE_PACKS,
    MAX_DISABLED_COMPLIANCE_RULES, MAX_ENABLED_COMPLIANCE_PACKS, MAX_ENABLED_COMPLIANCE_RULES,
    NodeId, ProofRuleConfig, WordSpacingControl,
};
use rocx_layout::{
    BlockBox, CaretPosition, MarkupWalkOptions, PageLayout, ParagraphProofRun,
    build_language_short_badges,
    extract_paragraph_proof_runs as layout_extract_paragraph_proof_runs, normalize_bcp47_tag,
    resolve_document_main_language, walk_paragraph_inlines_for_mode, walker::InlineToken,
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
use crate::sandbox::{read_sandboxed_regular_file, write_atomic_bytes};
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
        false,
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
    register_cmd(
        entries,
        "proof.exportCompliancePack",
        false,
        false,
        can_always,
        exec_export_compliance_pack,
    );
    register_cmd(
        entries,
        "proof.validateCompliancePack",
        false,
        false,
        can_always,
        exec_validate_compliance_pack,
    );
}

mod replace_misspelling;
use self::replace_misspelling::{
    can_always, can_replace, can_set_hyphenation, exec_add_custom_word, exec_check_document,
    exec_ignore_word, exec_install_dictionary, exec_list_dictionaries, exec_list_language_spans,
    exec_replace_misspelling, exec_set_run_language, exec_suggestions_at_caret,
};

mod replace_synonym;
use self::replace_synonym::{
    exec_check_languagetool, exec_get_grammar_config, exec_get_hyphenation, exec_ignore_rule,
    exec_list_custom_words, exec_remove_custom_word, exec_remove_dictionary,
    exec_replace_with_synonym, exec_set_grammar_config, exec_set_hyphenation,
    exec_thesaurus_lookup, extract_paragraph_proof_runs, read_sandboxed_utf8_dict,
};

mod compliance_apply;
use self::compliance_apply::apply_structured_compliance_fix;
pub use self::compliance_apply::compliance_fix_batch_phase;

mod compliance_snapshot;
use self::compliance_snapshot::build_document_compliance_snapshot;

mod compliance_fix;
pub use self::compliance_fix::validate_loopback_languagetool_endpoint;
use self::compliance_fix::{
    collect_all_proof_spans, exec_apply_compliance_fix, exec_check_compliance,
    exec_clear_ignored_compliance_occurrences, exec_export_compliance_pack,
    exec_get_compliance_config, exec_ignore_compliance_occurrence, exec_install_compliance_pack,
    exec_list_compliance_packs, exec_remove_compliance_pack, exec_set_compliance_config,
    exec_validate_compliance_pack, parse_strict_language_tag, resolve_caret_run_language,
    resolve_target_word, serialize_proof_span, slice_utf16, validate_non_empty_proof_text,
    validate_opt_lang_tag,
};

struct RunLanguagePatch {
    lang: Option<Option<String>>,
    east_asia: Option<Option<String>>,
    bidi: Option<Option<String>>,
    no_proof: Option<bool>,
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

struct LangScanTarget<'a> {
    scope: &'a StoryScope,
    part_id_str: &'a str,
    story_kind: &'static str,
    main_language: &'a str,
}

#[cfg(test)]
mod tests;
