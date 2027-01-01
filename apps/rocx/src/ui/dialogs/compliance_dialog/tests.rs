use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, ComplianceDomain};
use serde_json::json;

use super::{
    ComplianceCorrectDialogState, ComplianceDialogState, ComplianceIssueItem,
    select_safe_batch_fixes,
};
use crate::ui::canvas_interaction::ContextMenuComplianceDiagnostic;

#[test]
fn correct_dialog_state_applies_fix_and_ignores_cleanly() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "The colour--in order to draft." }),
        ))
        .unwrap();

    let state = ComplianceDialogState::from_session(&mut session);
    assert!(state.issues.len() >= 2);
    let first = state.issues[0].clone();

    let mut st = ComplianceCorrectDialogState::from_overview_issue(&first);
    assert!(st.return_to_overview);
    assert!(!st.replacement_text.is_empty());
    st.apply_fix(&mut session).expect("apply fix");

    let refreshed = ComplianceDialogState::from_session(&mut session);
    assert!(!refreshed.issues.iter().any(|i| i.rule_id == first.rule_id));

    let remaining = refreshed.issues[0].clone();
    let mut ctx_st =
        ComplianceCorrectDialogState::from_context_issue(&ContextMenuComplianceDiagnostic {
            paragraph_id: remaining.paragraph_id,
            utf16_start: remaining.utf16_start,
            utf16_end: remaining.utf16_end,
            pack_id: remaining.pack_id.clone(),
            rule_id: remaining.rule_id.clone(),
            rule_title: remaining.rule_title.clone(),
            domain: remaining.domain,
            language: remaining.language.clone(),
            message: remaining.message.clone(),
            source_ref: remaining.source_ref.clone(),
            occurrence_hash: remaining.occurrence_hash,
            current_text: remaining.current_text.clone(),
            context_before: remaining.context_before.clone(),
            context_after: remaining.context_after.clone(),
            suggestions: remaining.suggestions.clone(),
            fix_action: remaining.fix_action.clone(),
        });
    assert!(!ctx_st.return_to_overview);
    ctx_st
        .ignore_occurrence(&mut session)
        .expect("ignore occurrence");

    let mut after_ignore = ComplianceDialogState::from_session(&mut session);
    assert_eq!(after_ignore.ignored_count, 1);
    after_ignore
        .reset_ignored(&mut session)
        .expect("reset ignored");
    assert_eq!(after_ignore.ignored_count, 0);
}

#[test]
fn select_safe_batch_fixes_orders_phases_and_deduplicates_sections_and_paragraphs() {
    use rocx_contracts::{ComplianceAlignment, ComplianceFixAction};

    let mk_action =
        |pid: u64, s: u32, e: u32, action: Option<ComplianceFixAction>| ComplianceIssueItem {
            paragraph_id: pid,
            utf16_start: s,
            utf16_end: e,
            pack_id: "test.pack".to_owned(),
            rule_id: format!("r.{pid}.{s}.{e}"),
            rule_title: "Rule".to_owned(),
            domain: ComplianceDomain::Layout,
            language: "*".to_owned(),
            message: "Msg".to_owned(),
            source_ref: "Ref".to_owned(),
            occurrence_hash: pid + u64::from(s),
            auto_fix_safe: true,
            current_text: if s < e { "x".to_owned() } else { String::new() },
            context_before: String::new(),
            context_after: String::new(),
            suggestions: if action.is_none() {
                vec!["y".to_owned()]
            } else {
                Vec::new()
            },
            fix_action: action,
            page_number: Some(1),
        };

    let picked = select_safe_batch_fixes(&[
        mk_action(1, 0, 1, None),
        mk_action(1, 5, 6, None),
        mk_action(
            2,
            0,
            5,
            Some(ComplianceFixAction::SetRunFormat {
                font_family: Some("Inter".to_owned()),
                font_size_half_pt: None,
                bold: None,
                italic: Some(true),
                underline: None,
                all_caps: None,
                small_caps: None,
                superscript: None,
                subscript: None,
                color_rgb: None,
            }),
        ),
        mk_action(
            2,
            0,
            0,
            Some(ComplianceFixAction::SetParagraphFormat {
                alignment: Some(ComplianceAlignment::Justify),
                line_spacing: None,
                indent_left_twips: None,
                indent_right_twips: None,
                indent_first_line_twips: None,
                indent_hanging_twips: None,
                space_before_twips: None,
                space_after_twips: None,
            }),
        ),
        // Duplicate paragraph format on same paragraph must be deduplicated.
        mk_action(
            2,
            0,
            0,
            Some(ComplianceFixAction::SetParagraphFormat {
                alignment: Some(ComplianceAlignment::Left),
                line_spacing: None,
                indent_left_twips: None,
                indent_right_twips: None,
                indent_first_line_twips: None,
                indent_hanging_twips: None,
                space_before_twips: None,
                space_after_twips: None,
            }),
        ),
        mk_action(
            1,
            0,
            0,
            Some(ComplianceFixAction::SetSectionPageSetup {
                section_index: 0,
                paper_width_twips: Some(11906),
                paper_height_twips: Some(16838),
                margin_top_twips: None,
                margin_bottom_twips: None,
                margin_left_twips: None,
                margin_right_twips: None,
                mirror_margins: None,
            }),
        ),
        // Duplicate section setup must be deduplicated.
        mk_action(
            3,
            0,
            0,
            Some(ComplianceFixAction::SetSectionPageSetup {
                section_index: 0,
                paper_width_twips: Some(12240),
                paper_height_twips: Some(15840),
                margin_top_twips: None,
                margin_bottom_twips: None,
                margin_left_twips: None,
                margin_right_twips: None,
                mirror_margins: None,
            }),
        ),
    ]);

    assert_eq!(picked.len(), 5);
    assert!(matches!(
        picked[0].fix_action,
        Some(ComplianceFixAction::SetSectionPageSetup { .. })
    ));
    assert!(matches!(
        picked[1].fix_action,
        Some(ComplianceFixAction::SetParagraphFormat { .. })
    ));
    assert!(matches!(
        picked[2].fix_action,
        Some(ComplianceFixAction::SetRunFormat { .. })
    ));
    assert_eq!((picked[3].utf16_start, picked[4].utf16_start), (5, 0));
}

#[test]
fn select_safe_batch_fixes_sorts_descending_and_skips_overlaps() {
    let mk = |pid: u64, s: u32, e: u32, safe: bool| ComplianceIssueItem {
        paragraph_id: pid,
        utf16_start: s,
        utf16_end: e,
        pack_id: "compliance.en-US".to_owned(),
        rule_id: format!("r.{s}.{e}"),
        rule_title: "Rule".to_owned(),
        domain: ComplianceDomain::Typography,
        language: "en-US".to_owned(),
        message: "Msg".to_owned(),
        source_ref: "Ref".to_owned(),
        occurrence_hash: u64::from(s) + 1,
        auto_fix_safe: safe,
        current_text: "x".to_owned(),
        context_before: String::new(),
        context_after: String::new(),
        suggestions: vec!["y".to_owned()],
        fix_action: None,
        page_number: None,
    };
    let picked = select_safe_batch_fixes(&[
        mk(1, 2, 6, true),
        mk(1, 4, 9, true),    // overlaps [2,6) -> [4,9) kept first, [2,6) skipped
        mk(1, 12, 15, true),  // safe after
        mk(1, 20, 24, false), // unsafe -> skipped
        mk(2, 0, 3, true),
    ]);
    let coords: Vec<(u64, u32, u32)> = picked
        .iter()
        .map(|i| (i.paragraph_id, i.utf16_start, i.utf16_end))
        .collect();
    assert_eq!(coords, vec![(1, 12, 15), (1, 4, 9), (2, 0, 3)]);
}

#[test]
fn overview_and_settings_batch_fix_filter_and_toggle_work() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "The colour and centre--in order to work." }),
        ))
        .unwrap();

    let mut st = ComplianceDialogState::from_session(&mut session);
    assert_eq!(st.packs.len(), 26);
    assert!(!st.rules.is_empty());

    st.domain_filter = Some(ComplianceDomain::Writing);
    assert!(
        st.filtered_issues()
            .iter()
            .all(|i| i.domain == ComplianceDomain::Writing)
    );
    st.domain_filter = None;

    let applied = st.apply_all_safe(&mut session).expect("apply all safe");
    assert!(applied >= 2);

    let target_rule = st.rules[0].id.clone();
    st.toggle_rule(&target_rule, false);
    st.config.check_writing = false;
    st.apply_settings(&mut session).expect("apply settings");
    assert!(!session.proof().compliance_config().check_writing);
    assert!(
        session
            .proof()
            .compliance_config()
            .disabled_rules
            .contains(&target_rule)
    );
}

#[test]
fn compliance_domain_filter_radio_and_rule_pack_dropdown_helpers_work() {
    use rocx_contracts::{CompliancePackInfo, DictionaryPackSource};

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let st = ComplianceDialogState {
        summary_total: 15,
        summary_writing: 5,
        summary_orthography: 4,
        summary_typography: 3,
        summary_layout: 2,
        summary_structure: 1,
        ..Default::default()
    };
    let opts = super::compliance_domain_filter_options(&st, cat);
    assert_eq!(opts.len(), 6);
    assert_eq!(opts[0].0, None);
    assert!(opts[0].1.contains("(15)"));
    assert_eq!(opts[1].0, Some(ComplianceDomain::Writing));
    assert!(opts[1].1.contains("(5)"));
    assert_eq!(opts[2].0, Some(ComplianceDomain::Orthography));
    assert!(opts[2].1.contains("(4)"));
    assert_eq!(opts[3].0, Some(ComplianceDomain::Typography));
    assert!(opts[3].1.contains("(3)"));
    assert_eq!(opts[4].0, Some(ComplianceDomain::Layout));
    assert!(opts[4].1.contains("(2)"));
    assert_eq!(opts[5].0, Some(ComplianceDomain::Structure));
    assert!(opts[5].1.contains("(1)"));

    let packs = vec![
        CompliancePackInfo {
            id: "compliance.en-US".to_owned(),
            name: "English US".to_owned(),
            language: "en-US".to_owned(),
            version: "1.0".to_owned(),
            rule_count: 10,
            writing_count: 4,
            orthography_count: 3,
            typography_count: 3,
            sources: Vec::new(),
            source: DictionaryPackSource::Bundled,
            ..Default::default()
        },
        CompliancePackInfo {
            id: "user.fr".to_owned(),
            name: "French Custom".to_owned(),
            language: "fr-FR".to_owned(),
            version: "1.0".to_owned(),
            rule_count: 8,
            writing_count: 3,
            orthography_count: 3,
            typography_count: 2,
            sources: Vec::new(),
            source: DictionaryPackSource::User,
            ..Default::default()
        },
    ];
    let (labels, sel) = super::compliance_rule_pack_dropdown_options(&packs, Some("user.fr"));
    assert_eq!(
        labels,
        vec![
            "English US (en-US)".to_owned(),
            "French Custom (fr-FR) *".to_owned()
        ]
    );
    assert_eq!(sel, Some(1));

    let (empty_labels, empty_sel) = super::compliance_rule_pack_dropdown_options(&[], None);
    assert!(empty_labels.is_empty());
    assert_eq!(empty_sel, None);
}

#[test]
fn opt_in_rule_and_pack_toggles_respect_defaults_and_locks() {
    use rocx_contracts::CompliancePackInfo;

    let mut toggle_st = ComplianceDialogState::default();
    let opt_in_rule = rocx_contracts::ComplianceRuleSummary {
        id: "abnt.r1".to_owned(),
        enabled_by_default: false,
        ..Default::default()
    };
    assert!(!toggle_st.effective_rule_checked(&opt_in_rule));
    toggle_st.toggle_rule_with_default("abnt.r1", false, true);
    assert!(toggle_st.config.enabled_rules.contains("abnt.r1"));
    assert!(toggle_st.effective_rule_checked(&opt_in_rule));
    toggle_st.toggle_rule_with_default("abnt.r1", false, false);
    assert!(!toggle_st.config.enabled_rules.contains("abnt.r1"));
    assert!(!toggle_st.config.disabled_rules.contains("abnt.r1"));
    assert!(!toggle_st.effective_rule_checked(&opt_in_rule));

    let locked_pack = CompliancePackInfo {
        id: "corp.locked".to_owned(),
        locked: true,
        enabled_by_default: true,
        ..Default::default()
    };
    assert!(toggle_st.effective_pack_checked(&locked_pack));
    toggle_st.toggle_pack(&locked_pack, false);
    assert!(!toggle_st.config.disabled_packs.contains("corp.locked"));
}

#[test]
fn jump_to_issue_resolves_page_number_and_scroll_target_across_pages() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "The colour on page one." }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Another centre on page two." }),
        ))
        .unwrap();

    let state = ComplianceDialogState::from_session(&mut session);
    let p1_issue = state
        .issues
        .iter()
        .find(|i| i.current_text.eq_ignore_ascii_case("colour"))
        .expect("page 1 compliance issue")
        .clone();
    let p2_issue = state
        .issues
        .iter()
        .find(|i| i.current_text.eq_ignore_ascii_case("centre"))
        .expect("page 2 compliance issue")
        .clone();
    assert_eq!(p1_issue.page_number, Some(1));
    assert_eq!(p2_issue.page_number, Some(2));

    state
        .jump_to_issue(&mut session, &p2_issue)
        .expect("jump to page 2 issue");
    let (_, page2_idx, y2) =
        crate::ui::AppWorkspaceView::resolve_selection_scroll_target(&mut session)
            .expect("scroll target page 2");
    assert_eq!(page2_idx, 1);
    assert!(y2.is_finite() && y2 >= 0.0);

    state
        .jump_to_issue(&mut session, &p1_issue)
        .expect("jump to page 1 issue");
    let (_, page1_idx, y1) =
        crate::ui::AppWorkspaceView::resolve_selection_scroll_target(&mut session)
            .expect("scroll target page 1");
    assert_eq!(page1_idx, 0);
    assert!(y1.is_finite() && y1 >= 0.0);
}
