use std::path::PathBuf;

use rocx_commands::{CommandRequest, EditorSession, PathSandbox, SessionConfig};
use rocx_contracts::{CommandId, NodeId, PartId, ResourceLimits, TemplateTargetPolicy};
use rocx_i18n::{Locale, catalog};
use rocx_layout::CaretPosition;
use rocx_store::{AttachedTemplateStatus, OoxmlPackage, StoryScope, inspect_attached_template};
use serde_json::json;

use crate::profile::{ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::{OdtSaveMode, PendingOdtSave};
use crate::ui::dialogs::fmt_key;
use crate::ui::status_bar::resolve_caret_formatting;
use rocx_commands::DocumentSelection;

use super::{
    LanguageDialogState, SpellingDialogState, TemplatesDialogState, should_cancel_unsaved_on_close,
};

fn unique_tmp_profile() -> ProfilePaths {
    let dir = std::env::temp_dir().join(format!(
        "rocx-proofing-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("create tmp");
    ProfilePaths::from_root(dir)
}

#[test]
fn proofing_and_template_dialogs_collect_state_from_session() {
    let profile = unique_tmp_profile();
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "hte" }),
        ))
        .expect("insert");

    let cat = catalog(Locale::En);
    let mut sp = SpellingDialogState::from_session(&mut session);
    assert!(!sp.spans.is_empty());

    // Sandbox must block custom dictionary write outside write_roots.
    let blocked_session_cfg = SessionConfig {
        sandbox: PathSandbox::confined(Vec::new(), Vec::new()),
        ..SessionConfig::default()
    };
    let mut confined_session = EditorSession::new_blank(blocked_session_cfg).expect("confined");
    confined_session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "hte" }),
        ))
        .expect("insert confined");
    assert!(
        sp.add_current_to_dictionary(&profile, &mut confined_session, cat)
            .is_err()
    );

    // Test SpellingDialogState::change_current + ignore_current on misspelled spans.
    let mut edit_session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    edit_session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "hte wrld" }),
        ))
        .expect("insert two misspellings");
    let mut walk = SpellingDialogState::from_session(&mut edit_session);
    assert_eq!(walk.spans.len(), 2);
    walk.replacement_text = "the".to_owned();
    walk.change_current(&mut edit_session)
        .expect("change first");
    assert_eq!(walk.spans.len(), 1);
    walk.ignore_current(&mut edit_session)
        .expect("ignore second");
    assert!(walk.spans.is_empty());

    // Allowed custom dictionary write succeeds and clears misspelling.
    sp.add_current_to_dictionary(&profile, &mut session, cat)
        .expect("add custom word");
    assert!(sp.spans.is_empty());

    let mut lang_collapsed = LanguageDialogState::from_session(&session);
    assert_eq!(
        lang_collapsed.scope,
        super::LanguageApplyScope::WholeDocument
    );
    assert_eq!(
        lang_collapsed.to_command(cat).expect("whole doc ok").params["scope"],
        "document"
    );
    lang_collapsed.scope = super::LanguageApplyScope::SelectedText;
    assert!(lang_collapsed.to_command(cat).is_err());

    // Select text and apply French proofing language.
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 3,
                },
            )
            .unwrap(),
        )
        .expect("select");
    let mut lang = LanguageDialogState::from_session(&session);
    assert_eq!(lang.scope, super::LanguageApplyScope::SelectedText);
    lang.lang = "fr-FR".to_owned();
    session
        .execute_command(lang.to_command(cat).expect("lang cmd"))
        .expect("exec lang");

    // Multi-paragraph selection also defaults to WholeDocument and rejects SelectedText.
    session
        .execute_command(super::cmd_req("edit.splitParagraph", json!({})))
        .expect("insert para break");
    let paras = session.store().body().index().paragraphs().to_vec();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: session.package().main_part_id().clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: session.package().main_part_id().clone(),
                    paragraph_id: paras[1],
                    utf16_offset: 0,
                },
            )
            .unwrap(),
        )
        .expect("multi para select");
    let mut multi_lang = LanguageDialogState::from_session(&session);
    assert_eq!(multi_lang.scope, super::LanguageApplyScope::WholeDocument);
    assert_eq!(
        multi_lang.to_command(cat).expect("multi whole doc").params["scope"],
        "document"
    );
    multi_lang.scope = super::LanguageApplyScope::SelectedText;
    assert!(multi_lang.to_command(cat).is_err());

    // Block remote/UNC attachedTemplate regardless of confirm flag.
    let tpl_blocked = TemplatesDialogState {
        attached: Some(AttachedTemplateStatus {
            rel_id: Some("rId1".to_owned()),
            raw_target: "https://evil.example/evil.dotx".to_owned(),
            policy: TemplateTargetPolicy::BlockRemote,
            local_path: None,
            update_styles_on_open: true,
        }),
        trusted_dir_label: None,
        status_message: None,
        validation_error: None,
    };
    assert!(
        tpl_blocked
            .build_update_command(&profile, &PathSandbox::unrestricted(), true, cat)
            .is_err()
    );
    let _ = NodeId(0);
    let _ = PartId::new("word/document.xml");
    let _ = OoxmlPackage::from_bytes(&[], &ResourceLimits::DEFAULT);
    let _ = PathBuf::from(".");
    let _ = std::fs::remove_dir_all(profile.root());
}

#[test]
fn unsaved_alert_ok_preserves_pending_lifecycle_action_and_close_cancels() {
    assert!(!should_cancel_unsaved_on_close(
        crate::state::ActiveDialog::None
    ));
    assert!(should_cancel_unsaved_on_close(
        crate::state::ActiveDialog::UnsavedChangesPrompt
    ));

    let mut win_state = crate::state::DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).expect("blank"),
        crate::profile::ProfilePaths::from_root(std::env::temp_dir().join("pt-unsaved-c2")),
        crate::profile::DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    win_state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Dirty" }),
        ))
        .expect("dirty edit");
    assert!(!win_state.request_window_close());
    assert_eq!(
        win_state.chrome.active_dialog,
        crate::state::ActiveDialog::UnsavedChangesPrompt
    );
    assert_eq!(
        win_state.pending_lifecycle_action,
        Some(crate::state::PendingLifecycleAction::CloseWindow)
    );

    // Saving clears `active_dialog` before AlertDialog::on_close fires so pending action stays intact.
    win_state.chrome.active_dialog = crate::state::ActiveDialog::None;
    assert!(!should_cancel_unsaved_on_close(
        win_state.chrome.active_dialog
    ));
    assert!(win_state.pending_lifecycle_action.is_some());

    // Dismissing while prompt is active cancels the pending lifecycle action.
    win_state.chrome.active_dialog = crate::state::ActiveDialog::UnsavedChangesPrompt;
    if should_cancel_unsaved_on_close(win_state.chrome.active_dialog) {
        win_state.cancel_pending_lifecycle_action();
    }
    assert!(win_state.pending_lifecycle_action.is_none());
}

#[test]
fn proofing_and_language_dialog_empty_and_invalid_edges() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-proofing-edges"));

    let mut sp = SpellingDialogState::from_session(&mut session);
    assert!(sp.spans.is_empty());
    assert!(sp.current_span().is_none());
    sp.sync_replacement_from_current();
    assert!(sp.change_current(&mut session).is_ok());
    assert!(sp.ignore_current(&mut session).is_ok());
    assert!(
        sp.add_current_to_dictionary(&profile, &mut session, cat)
            .is_ok()
    );

    let mut lang = LanguageDialogState::from_session(&session);
    lang.lang = "invalid tag!".to_owned();
    assert!(lang.to_command(cat).is_err());

    let tpl = TemplatesDialogState::from_session(&session, &profile);
    assert!(tpl.attached.is_none());
    let _ = std::fs::remove_dir_all(profile.root());
}

#[test]
fn odt_save_loss_spec_hides_docx_button_on_export_and_localizes_all_14_locales() {
    use rocx_commands::OdtLossCategory;

    let categories = vec![
        OdtLossCategory::ContentControlsAndForms,
        OdtLossCategory::MathEquations,
        OdtLossCategory::DrawingsAndShapes,
        OdtLossCategory::EmbeddedObjectsAndMacros,
        OdtLossCategory::DocumentProtectionAndTemplates,
        OdtLossCategory::AdvancedSectionAndFieldFeatures,
        OdtLossCategory::AdvancedReviewAndTracking,
    ];

    let direct = PendingOdtSave {
        mode: OdtSaveMode::DirectSave,
        categories: categories.clone(),
        target_display_name: "report.odt".to_owned(),
    };
    let direct_spec = super::build_odt_save_loss_spec(&direct);
    assert!(direct_spec.allow_save_as_docx);
    assert_eq!(direct_spec.confirm_key, "odtSave.saveAsOdt");
    assert_eq!(direct_spec.save_as_docx_key, "odtSave.saveAsDocx");

    let save_as = PendingOdtSave {
        mode: OdtSaveMode::SaveAs {
            path: PathBuf::from("copy.odt"),
        },
        categories: categories.clone(),
        target_display_name: "copy.odt".to_owned(),
    };
    assert!(super::build_odt_save_loss_spec(&save_as).allow_save_as_docx);

    let export = PendingOdtSave {
        mode: OdtSaveMode::Export {
            path: PathBuf::from("out.odt"),
        },
        categories: categories.clone(),
        target_display_name: "out.odt".to_owned(),
    };
    let export_spec = super::build_odt_save_loss_spec(&export);
    assert!(!export_spec.allow_save_as_docx);

    for loc in Locale::ALL {
        let cat = catalog(loc);
        let intro = fmt_key(
            cat,
            direct_spec.body_key,
            &[("name", direct_spec.target_display_name)],
        );
        assert!(intro.contains("report.odt"));
        for key in [
            "common.cancel",
            "odtSave.title",
            "odtSave.continueNote",
            "odtSave.saveAsDocx",
            "odtSave.saveAsOdt",
            "odtSave.savedStrippedBanner",
        ] {
            let text = cat.translate(key);
            assert!(
                !text.starts_with("??"),
                "missing `{key}` in locale {}",
                loc.bcp47_tag()
            );
        }
        for cat_key in &direct_spec.category_keys {
            let text = cat.translate(cat_key);
            assert!(
                !text.starts_with("??"),
                "missing category key `{cat_key}` in locale {}",
                loc.bcp47_tag()
            );
        }
    }
}

fn verify_thesaurus_walkthrough(cat: &rocx_i18n::Catalog) {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(super::cmd_req(
            "edit.insertText",
            json!({ "text": "happy" }),
        ))
        .expect("insert happy");
    let mut th = super::ThesaurusDialogState::from_session(&mut session);
    assert_eq!(th.active_word, "happy");
    assert!(th.entry.is_some());
    th.drill_down(&mut session, "glad", cat)
        .expect("drill down glad");
    assert_eq!(th.history, vec!["happy".to_owned()]);
    assert_eq!(th.active_word, "glad");
    th.go_back(&mut session, cat).expect("go back");
    assert!(th.history.is_empty());
    assert_eq!(th.active_word, "happy");
    th.select_term("cheerful");
    let rep_cmd = th.to_replace_command(cat).expect("replace cmd");
    assert_eq!(rep_cmd.command.as_str(), "proof.replaceWithSynonym");
    session.execute_command(rep_cmd).expect("exec replace");
    let p0 = session.store().body().index().paragraphs()[0];
    let para_el = rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
    assert_eq!(super::project_final_paragraph_text(para_el), "cheerful");
}

fn verify_hyphenation_dialog_commands(cat: &rocx_i18n::Catalog) {
    use rocx_contracts::HyphenationAcrossPageRule;
    use rocx_store::read_hyphenation_settings;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let invalid_hy = super::HyphenationDialogState {
        min_leading_chars_text: "4".to_owned(),
        min_trailing_chars_text: "4".to_owned(),
        min_word_length_text: "5".to_owned(),
        ..super::HyphenationDialogState::from_session(&session)
    };
    assert!(invalid_hy.to_command(cat).is_err());

    let hy = super::HyphenationDialogState {
        auto_hyphenation: true,
        hyphenate_caps: false,
        zone_pt_text: "24 pt".to_owned(),
        consecutive_limit_text: "2".to_owned(),
        min_word_length_text: "6".to_owned(),
        min_leading_chars_text: "2".to_owned(),
        min_trailing_chars_text: "3".to_owned(),
        across_page_rule: HyphenationAcrossPageRule::MoveWord,
        word_spacing_enabled: true,
        word_spacing_min_text: "75%".to_owned(),
        word_spacing_desired_text: "100%".to_owned(),
        word_spacing_max_text: "140%".to_owned(),
        validation_error: None,
    };
    let hy_cmd = hy.to_command(cat).expect("valid hyph cmd");
    assert_eq!(hy_cmd.command.as_str(), "proof.setHyphenation");
    session.execute_command(hy_cmd).expect("exec hyph");
    let persisted = read_hyphenation_settings(session.package());
    assert!(persisted.auto_hyphenation);
    assert!(!persisted.hyphenate_caps);
    assert_eq!(persisted.hyphenation_zone_twips, 480);
    assert_eq!(
        persisted.across_page_rule,
        HyphenationAcrossPageRule::MoveWord
    );
    assert_eq!(persisted.word_spacing.min_pct, 75);
}

fn verify_spelling_grammar_and_para_commands(cat: &rocx_i18n::Catalog) -> EditorSession {
    use rocx_proof::ProofCategory;

    use crate::ui::dialogs::formatting_dialogs::ParagraphDialogState;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(super::cmd_req(
            "edit.insertText",
            json!({ "text": "The the hte" }),
        ))
        .expect("insert grammar + spelling");
    let mut sp = SpellingDialogState::from_session(&mut session);
    let gram_idx = sp
        .spans
        .iter()
        .position(|s| s.category == ProofCategory::Grammar)
        .expect("grammar span present");
    let gram_span = &sp.spans[gram_idx];
    assert_eq!(gram_span.rule_code, "grammar.repeated_word");
    assert!(!gram_span.explanation.is_empty());
    sp.current_index = gram_idx;
    sp.disable_current_rule(&mut session).expect("disable rule");
    assert!(
        sp.spans
            .iter()
            .all(|s| s.rule_code != "grammar.repeated_word")
    );
    let count_before_once = sp.spans.len();
    sp.ignore_once();
    assert_eq!(sp.spans.len() + 1, count_before_once);

    let mut para = ParagraphDialogState::from_session(&session);
    para.suppress_auto_hyphens = true;
    let para_cmds = para.validate_and_commands(cat).expect("para cmds");
    assert!(
        para_cmds
            .iter()
            .any(|c| c.command.as_str() == "paragraph.suppressAutoHyphens")
    );
    for req in para_cmds {
        session.execute_command(req).expect("exec para");
    }
    assert!(ParagraphDialogState::from_session(&session).suppress_auto_hyphens);
    session
}

fn verify_settings_dict_and_rules_commands(
    cat: &rocx_i18n::Catalog,
    session: EditorSession,
    profile: &ProfilePaths,
) {
    use crate::profile::DesktopSettings;
    use crate::state::DocumentWindowState;
    use crate::ui::dialogs::shell_dialogs::SettingsDialogState;

    let win_state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut cfg = SettingsDialogState::from_state(&win_state);
    let mut ses_mut = win_state.session;
    cfg.new_dict_word = "CustomOne".to_owned();
    cfg.add_dictionary_word(profile, &mut ses_mut, cat)
        .expect("add word");
    assert!(cfg.custom_dict_words.contains(&"customone".to_owned()));
    assert!(
        cfg.remove_dictionary_word(profile, "customone", &mut ses_mut)
            .expect("remove word")
    );
    assert!(!cfg.custom_dict_words.contains(&"customone".to_owned()));
    cfg.toggle_proofing_rule("style.passive_voice", false);
    let (cmds, _) = cfg.build_commands_and_changes(cat).expect("settings cmds");
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "proof.setGrammarConfig")
    );
}

#[test]
fn thesaurus_hyphenation_spelling_and_settings_dialogs_emit_valid_commands() {
    let cat = catalog(Locale::En);
    let profile = unique_tmp_profile();
    verify_thesaurus_walkthrough(cat);
    verify_hyphenation_dialog_commands(cat);
    let session = verify_spelling_grammar_and_para_commands(cat);
    verify_settings_dict_and_rules_commands(cat, session, &profile);
    let _ = std::fs::remove_dir_all(profile.root());
}

#[test]
fn m19_dialogs_reject_invalid_inputs_and_empty_selections() {
    let cat = catalog(Locale::En);

    let hy_zone = super::HyphenationDialogState {
        zone_pt_text: "999 pt".to_owned(),
        ..Default::default()
    };
    assert!(hy_zone.to_command(cat).is_err());

    let hy_cons = super::HyphenationDialogState {
        consecutive_limit_text: "999".to_owned(),
        ..Default::default()
    };
    assert!(hy_cons.to_command(cat).is_err());

    let hy_min = super::HyphenationDialogState {
        min_word_length_text: "1".to_owned(),
        ..Default::default()
    };
    assert!(hy_min.to_command(cat).is_err());

    let hy_ws_min = super::HyphenationDialogState {
        word_spacing_min_text: "110%".to_owned(),
        word_spacing_desired_text: "100%".to_owned(),
        ..Default::default()
    };
    assert!(hy_ws_min.to_command(cat).is_err());

    let hy_ws_max = super::HyphenationDialogState {
        word_spacing_desired_text: "150%".to_owned(),
        word_spacing_max_text: "120%".to_owned(),
        ..Default::default()
    };
    assert!(hy_ws_max.to_command(cat).is_err());
    assert!(hy_ws_max.live_summary_or_error(cat).is_err());

    let th_empty = super::ThesaurusDialogState::default();
    assert!(th_empty.to_replace_command(cat).is_err());
    let mut th_no_sel = super::ThesaurusDialogState {
        has_target_word: true,
        ..Default::default()
    };
    let invalid_num = cat.translate("dialogs.validation.invalidNumber");
    let sel_err = th_no_sel
        .to_replace_command(cat)
        .expect_err("missing synonym must error");
    assert_eq!(sel_err, cat.translate("dialogs.thesaurus.selectSynonym"));
    assert_ne!(sel_err, invalid_num);
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let lookup_err = th_no_sel
        .lookup_word(&mut session, "   ", true, cat)
        .expect_err("empty lookup must error");
    assert_eq!(lookup_err, cat.translate("dialogs.thesaurus.enterWord"));
    assert_ne!(lookup_err, invalid_num);

    let mut sp = SpellingDialogState::from_session(&mut session);
    assert!(sp.check_current_with_languagetool(&mut session).is_ok());
    assert!(sp.status_message.is_none());
}

#[test]
fn language_preset_dropdown_options_handle_presets_and_custom_tag() {
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let (presets, labels_fr, idx_fr) = super::language_preset_dropdown_options("fr-FR", cat);
    assert_eq!(presets.len(), 11);
    assert_eq!(labels_fr.len(), 11);
    assert_eq!(idx_fr, 2);
    assert_eq!(presets[idx_fr].0, "fr-FR");
    assert!(super::super::dropdown_scroll_max_height(labels_fr.len()).is_some());

    let (presets_ko, labels_ko, idx_ko) = super::language_preset_dropdown_options("ko-KR", cat);
    assert_eq!(presets_ko[idx_ko].0, "ko-KR");
    assert_eq!(labels_ko[idx_ko], "한국어");

    let (_, labels_custom, idx_custom) = super::language_preset_dropdown_options("pt-BR", cat);
    assert_eq!(labels_custom.len(), 12);
    assert_eq!(idx_custom, 11);
    assert_eq!(
        labels_custom[idx_custom],
        cat.translate("dialogs.caption.labelOther")
    );

    let installed = vec!["pt-BR".to_owned(), "yrl-BR".to_owned(), "gug".to_owned()];
    let (inst_presets, inst_labels, inst_idx) =
        super::language_preset_dropdown_options_with_installed("yrl-BR", &installed, cat);
    assert_eq!(inst_presets.len(), 14);
    assert_eq!(inst_presets[inst_idx].0, "yrl-BR");
    assert_eq!(inst_labels[inst_idx], "Nheengatu (yrl-BR)");
    assert!(inst_labels.iter().any(|l| l == "Guaraní (gug)"));
}

fn assert_non_prompting_language_changes(
    session: &mut EditorSession,
    profile: &ProfilePaths,
    cat: &rocx_i18n::Catalog,
) {
    // Selection-only language change does NOT trigger linked-template prompt.
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 2,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let mut sel_lang = LanguageDialogState::from_session(session);
    sel_lang.lang = "de-DE".to_owned();
    assert!(
        matches!(
            sel_lang
                .evaluate_confirm(profile, session.sandbox(), cat)
                .expect("sel ok"),
            super::LanguageConfirmOutcome::ApplyCommands(_)
        ),
        "selection-only language change must not prompt template switch"
    );

    // Whole-document change to same language does NOT trigger prompt.
    let mut same_lang = LanguageDialogState::from_session(session);
    same_lang.scope = super::LanguageApplyScope::WholeDocument;
    same_lang.lang = "en-US".to_owned();
    assert!(matches!(
        same_lang
            .evaluate_confirm(profile, session.sandbox(), cat)
            .expect("same ok"),
        super::LanguageConfirmOutcome::ApplyCommands(_)
    ));

    // Whole-document change to unsupported folder tag (uk-UA) does NOT prompt.
    let mut uk_lang = LanguageDialogState::from_session(session);
    uk_lang.scope = super::LanguageApplyScope::WholeDocument;
    uk_lang.lang = "uk-UA".to_owned();
    assert!(matches!(
        uk_lang
            .evaluate_confirm(profile, session.sandbox(), cat)
            .expect("uk ok"),
        super::LanguageConfirmOutcome::ApplyCommands(_)
    ));
}

fn assert_language_template_undo_and_redo(session: &mut EditorSession, profile: &ProfilePaths) {
    // Single Ctrl+Z undo reverts language, attached template, and page setup together.
    assert!(session.undo().is_some(), "expected single undo entry");
    assert!(
        inspect_attached_template(session.package(), &profile.templates_dir()).is_none(),
        "single undo must detach linked template"
    );
    let ps_undone = super::super::formatting_dialogs::PageSetupDialogState::from_session(session);
    assert_eq!(
        ps_undone.preset, "letter",
        "single undo must restore Letter page size"
    );
    assert_eq!(
        resolve_caret_formatting(session).proofing_lang.as_deref(),
        Some("de-DE"),
        "single undo must restore prior de-DE proofing language"
    );

    // Single redo re-applies all three atomically; an invalid command rolls back completely.
    assert!(session.redo().is_some());
    assert!(inspect_attached_template(session.package(), &profile.templates_dir()).is_some());
    assert_eq!(
        super::super::formatting_dialogs::PageSetupDialogState::from_session(session).preset,
        "a4"
    );
}

#[test]
fn language_dialog_whole_doc_change_prompts_and_applies_template_switch() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-lang-tpl-prompt-{nanos}"));
    let profile = ProfilePaths::from_root(root.join("profile"));
    profile.ensure_initialized().expect("init profile");

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let en_tpl = rocx_store::embedded_default_normal_dotx_for_lang("en-US");
    let pkg = rocx_store::new_document_from_template(&en_tpl, None, true).expect("blank en-US");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    session
        .execute_command(super::cmd_req(
            "edit.insertText",
            json!({ "text": "Hello" }),
        ))
        .expect("insert text");

    assert_non_prompting_language_changes(&mut session, &profile, cat);

    // Whole-document change from en-US to de-DE DOES prompt for de/Normal.dotx.
    let mut de_lang = LanguageDialogState::from_session(&session);
    de_lang.scope = super::LanguageApplyScope::WholeDocument;
    de_lang.lang = "de-DE".to_owned();
    let pending = match de_lang
        .evaluate_confirm(&profile, session.sandbox(), cat)
        .expect("de ok")
    {
        super::LanguageConfirmOutcome::PromptTemplateSwitch(p) => p,
        other => panic!("expected PromptTemplateSwitch, got {other:?}"),
    };
    assert_eq!(pending.folder, "de");
    assert_eq!(pending.display_rel_path, "de/Normal.dotx");

    // Declining ("Keep Current Template") updates language only, keeping Letter pgSz and no attachedTemplate.
    let lang_cmd = de_lang.to_command(cat).expect("cmd");
    super::apply_language_template_decision(&mut session, &pending, false, &lang_cmd)
        .expect("keep template");
    assert!(inspect_attached_template(session.package(), &profile.templates_dir()).is_none());
    let ps_kept = super::super::formatting_dialogs::PageSetupDialogState::from_session(&session);
    assert_eq!(ps_kept.preset, "letter");

    // Confirming ("Apply Language & Switch Template") to en-GB updates language, attaches en-GB/Normal.dotx, and applies A4 pgSz.
    let mut gb_lang = LanguageDialogState::from_session(&session);
    gb_lang.scope = super::LanguageApplyScope::WholeDocument;
    gb_lang.lang = "en-GB".to_owned();
    let gb_pending = match gb_lang
        .evaluate_confirm(&profile, session.sandbox(), cat)
        .expect("gb ok")
    {
        super::LanguageConfirmOutcome::PromptTemplateSwitch(p) => p,
        other => panic!("expected PromptTemplateSwitch for en-GB, got {other:?}"),
    };
    assert_eq!(gb_pending.folder, "en-GB");
    for locale in Locale::ALL {
        let prompt_body = super::format_language_template_prompt_body(catalog(locale), &gb_pending);
        assert!(
            prompt_body.contains(&gb_pending.display_rel_path),
            "missing template path in {:?} prompt: {prompt_body}",
            locale
        );
        assert!(
            !prompt_body.contains('{') && !prompt_body.contains('}'),
            "unreplaced placeholder in {:?} prompt: {prompt_body}",
            locale
        );
    }

    let gb_cmd = gb_lang.to_command(cat).expect("gb cmd");
    super::apply_language_template_decision(&mut session, &gb_pending, true, &gb_cmd)
        .expect("switch template");
    let attached = inspect_attached_template(session.package(), &profile.templates_dir())
        .expect("attached template after switch");
    assert_eq!(attached.policy, TemplateTargetPolicy::AllowAutoUpdate);
    assert!(attached.raw_target.contains("en-GB/Normal.dotx"));
    let ps_switched =
        super::super::formatting_dialogs::PageSetupDialogState::from_session(&session);
    assert_eq!(ps_switched.preset, "a4");
    assert_eq!(
        resolve_caret_formatting(&session).proofing_lang.as_deref(),
        Some("en-GB")
    );

    assert_language_template_undo_and_redo(&mut session, &profile);
    let bad_cmd = CommandRequest::new(CommandId::new("proof.setRunLanguage").unwrap(), json!({}));
    assert!(
        super::apply_language_template_decision(&mut session, &pending, true, &bad_cmd).is_err()
    );
    assert!(
        inspect_attached_template(session.package(), &profile.templates_dir())
            .is_some_and(|st| st.raw_target.contains("en-GB/Normal.dotx")),
        "failed language command must not leave attached template altered"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn about_info_formats_two_line_free_version_and_os_without_extra_notices() {
    assert_eq!(
        super::GITHUB_NEW_ISSUE_URL,
        "https://github.com/ExcerWise/Rocx/issues/new"
    );
    let os_info = super::detect_os_info();
    assert!(!os_info.trim().is_empty());
    assert!(os_info.contains(std::env::consts::ARCH));

    let en_text = super::format_about_info_en("0.1.0", "2026-12-04", "Windows 11 (x86_64)");
    let lines: Vec<&str> = en_text.lines().collect();
    assert_eq!(lines.len(), 2, "about info must have strictly two lines");
    assert_eq!(lines[0], "Version 0.1.0 Free, 2026-12-04");
    assert_eq!(lines[1], "OS: Windows 11 (x86_64)");
    assert!(!en_text.contains("clean-room"));
    assert!(!en_text.contains("HarfBuzz"));

    for locale in Locale::ALL {
        let localized = super::format_about_info("0.1.0", "2026-12-04", &os_info, catalog(locale));
        let loc_lines: Vec<&str> = localized.lines().collect();
        assert_eq!(
            loc_lines.len(),
            2,
            "localized about info must have 2 lines in {locale:?}"
        );
        assert!(loc_lines[0].contains("0.1.0"));
        assert!(loc_lines[0].contains("2026-12-04"));
        assert!(loc_lines[1].contains(&os_info));
        assert!(!localized.contains('{') && !localized.contains('}'));
    }

    assert_eq!(
        super::parse_windows_ver_output("Microsoft Windows [Version 10.0.26100.2605]", "x86_64"),
        "Windows 11 (build 26100, x86_64)"
    );
    assert_eq!(
        super::parse_windows_ver_output("Microsoft Windows [Version 10.0.19045.5131]", "x86_64"),
        "Windows 10 (build 19045, x86_64)"
    );

    let extras = vec![
        "License ID: ROCX-20261207-AAAA-BBBB-CCCC".to_owned(),
        "Owner: Acme Corp".to_owned(),
        "Expires: 2027-12-31".to_owned(),
    ];
    let with_extras = super::format_about_info_with_extras(
        "0.1.0",
        "2026-12-04",
        "Windows 11 (x86_64)",
        &extras,
        catalog(Locale::En),
    );
    let extra_lines: Vec<&str> = with_extras.lines().collect();
    assert_eq!(
        extra_lines,
        vec![
            "Version 0.1.0 Free, 2026-12-04",
            "License ID: ROCX-20261207-AAAA-BBBB-CCCC",
            "Owner: Acme Corp",
            "Expires: 2027-12-31",
            "OS: Windows 11 (x86_64)",
        ]
    );
    assert!(
        <crate::launcher::CommunityHooks as crate::launcher::EditionHooks>::about_info_lines(
            &crate::launcher::CommunityHooks,
            &crate::profile::ProfilePaths::from_root("."),
        )
        .is_empty()
    );
}

#[test]
fn about_license_import_hooks_and_state_transitions() {
    let profile = crate::profile::ProfilePaths::from_root(".");
    assert!(
        <crate::launcher::CommunityHooks as crate::launcher::EditionHooks>::about_license_prompt(
            &crate::launcher::CommunityHooks,
            &profile,
        )
        .is_none()
    );
    assert!(
        <crate::launcher::CommunityHooks as crate::launcher::EditionHooks>::install_license_bytes(
            &crate::launcher::CommunityHooks,
            &profile,
            b"{}",
        )
        .is_err()
    );
    assert!(
        <crate::launcher::CommunityHooks as crate::launcher::EditionHooks>::install_license_file(
            &crate::launcher::CommunityHooks,
            &profile,
            std::path::Path::new("missing.rocxlic"),
        )
        .is_err()
    );

    let filters = crate::native_io::file_filters_for_kind(
        crate::native_io::FileDialogKind::ImportEditionLicense,
    );
    assert!(filters.iter().any(|f| f.extensions.contains(&"rocxlic")));

    let mut about_state = super::AboutDialogState {
        show_license_import: true,
        license_paste_text: "bad".to_owned(),
        ..super::AboutDialogState::default()
    };
    assert!(!super::apply_license_install_outcome(
        &mut about_state,
        &crate::launcher::CommunityHooks,
        &profile,
        Err("Invalid license".to_owned()),
    ));
    assert!(about_state.show_license_import);
    assert_eq!(
        about_state.error_message.as_deref(),
        Some("Invalid license")
    );

    assert!(super::apply_license_install_outcome(
        &mut about_state,
        &crate::launcher::CommunityHooks,
        &profile,
        Ok("License installed.".to_owned()),
    ));
    assert!(!about_state.show_license_import);
    assert!(about_state.license_paste_text.is_empty());
    assert_eq!(
        about_state.status_message.as_deref(),
        Some("License installed.")
    );
}
