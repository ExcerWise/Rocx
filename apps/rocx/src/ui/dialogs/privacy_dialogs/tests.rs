use rocx_commands::{CommandRequest, EditorSession, PathSandbox, SessionConfig};
use rocx_contracts::{
    CommandId, MergeConflictPolicy, PrivacyAuditReport, RedactionMark, RedactionStyle,
    RedactionTarget,
};

use super::super::compare_dialog::MergeDialogState;
use super::{PrivacyInspectorDialogState, RedactionDialogState};

#[test]
fn merge_privacy_and_redaction_dialogs_build_valid_commands() {
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::default());
    verify_merge_dialog_commands(cat);
    verify_privacy_dialog_commands();
    let redact = verify_redaction_dialog_commands(cat);
    verify_live_privacy_and_redaction_session(cat, redact);
}

fn verify_merge_dialog_commands(cat: &rocx_i18n::Catalog) {
    let mut merge = MergeDialogState::default();
    assert!(merge.build_command(cat).is_err());

    merge.base_path = "base.docx".to_string();
    merge.ours_path = "ours.docx".to_string();
    merge.theirs_path = "theirs.docx".to_string();
    for (row, key) in [
        "dialogs.merge.baseDocument",
        "dialogs.merge.oursDocument",
        "dialogs.merge.theirsDocument",
    ]
    .into_iter()
    .enumerate()
    {
        let mut invalid = merge.clone();
        match row {
            0 => invalid.base_path.clear(),
            1 => invalid.ours_path.clear(),
            _ => invalid.theirs_path.clear(),
        }
        assert!(
            invalid
                .build_command(cat)
                .unwrap_err()
                .contains(&cat.translate(key))
        );
    }
    merge.ours_author = "Alice".to_string();
    merge.theirs_author = "Bob".to_string();
    merge.conflict_policy = MergeConflictPolicy::PreferOurs;
    let merge_req = merge.build_command(cat).expect("valid merge request");
    assert_eq!(merge_req.command.as_str(), "compare.merge3Way");
    assert_eq!(merge_req.params["basePath"], "base.docx");
    assert_eq!(merge_req.params["oursPath"], "ours.docx");
    assert_eq!(merge_req.params["theirsPath"], "theirs.docx");
    assert_eq!(
        merge_req.params["conflictPolicy"],
        MergeConflictPolicy::PreferOurs.as_id_str()
    );
    assert_eq!(merge_req.params["oursAuthor"], "Alice");
    assert_eq!(merge_req.params["theirsAuthor"], "Bob");
}

fn verify_privacy_dialog_commands() {
    let report = PrivacyAuditReport {
        has_core_metadata: true,
        author: Some("Alice".to_string()),
        last_saved_by: Some("Bob".to_string()),
        company: Some("Acme".to_string()),
        custom_property_count: 1,
        comment_count: 2,
        revision_count: 3,
        rsid_count: 4,
        has_printer_settings: true,
        images_with_metadata: 1,
        people_count: 0,
        zotero_pref_count: 0,
    };
    let privacy = PrivacyInspectorDialogState::from_report(report);
    assert!(privacy.has_any_findings());
    assert!(!privacy.scrub.strip_comments);
    assert!(!privacy.scrub.accept_and_strip_revisions);
    let scrub_req = privacy
        .build_strip_command()
        .expect("valid strip metadata command");
    assert_eq!(scrub_req.command.as_str(), "privacy.stripMetadata");
    assert_eq!(scrub_req.params["stripCoreProperties"], true);
    assert_eq!(scrub_req.params["stripComments"], false);
    assert_eq!(scrub_req.params["stripRsids"], true);

    for locale in rocx_i18n::Locale::ALL {
        let cat = rocx_i18n::catalog(locale);
        let label = super::privacy_custom_props_label(cat, 3);
        assert!(label.contains('3'), "missing count in {locale:?}: {label}");
        assert!(
            !label.contains("{count}"),
            "unformatted placeholder in {locale:?}: {label}"
        );
    }
}

fn verify_redaction_dialog_commands(cat: &rocx_i18n::Catalog) -> RedactionDialogState {
    let mut redact = RedactionDialogState::default();
    assert!(redact.build_find_and_mark_command(cat).is_err());
    redact.search_term = "Confidential".to_string();
    redact.match_case = true;
    redact.style = RedactionStyle::White;
    redact.dpi = 300;
    let find_req = redact
        .build_find_and_mark_command(cat)
        .expect("find and mark request");
    assert_eq!(find_req.command.as_str(), "redact.findAndMark");
    assert_eq!(find_req.params["query"], "Confidential");
    assert_eq!(find_req.params["matchCase"], true);

    let sel_req = redact
        .build_mark_selection_command()
        .expect("addSelection request");
    assert_eq!(sel_req.command.as_str(), "redact.addSelection");

    redact.marks.push(RedactionMark {
        id: 7,
        target: RedactionTarget::PageRect {
            page_index: 0,
            x_pt: 72.0,
            y_pt: 72.0,
            width_pt: 120.0,
            height_pt: 16.0,
        },
        label: Some("Test".to_string()),
        style: RedactionStyle::White,
    });
    let rm_req = redact
        .build_remove_mark_command(7)
        .expect("removeMark request");
    assert_eq!(rm_req.command.as_str(), "redact.removeMark");
    assert_eq!(rm_req.params["id"], 7);

    let clear_req = redact.build_clear_marks_command().expect("clearMarks");
    assert_eq!(clear_req.command.as_str(), "redact.clearMarks");

    let rect_req = redact
        .build_add_rect_command_for_bounds(0, 72.0, 72.0, 144.0, 24.0, cat)
        .expect("valid default addRect request");
    assert_eq!(rect_req.command.as_str(), "redact.addRect");
    assert_eq!(rect_req.params["pageIndex"], 0);
    assert_eq!(rect_req.params["xPt"], 72.0);
    assert_eq!(rect_req.params["yPt"], 72.0);
    assert_eq!(rect_req.params["widthPt"], 144.0);
    assert_eq!(rect_req.params["heightPt"], 24.0);

    assert!(
        redact
            .build_add_rect_command_for_bounds(0, -1.0, 72.0, 144.0, 24.0, cat)
            .is_err()
    );
    assert!(
        redact
            .build_add_rect_command_for_bounds(1, 72.0, 72.0, 0.0, 24.0, cat)
            .is_err()
    );
    assert!(
        redact
            .build_add_rect_command_for_bounds(1, 72.0, 72.0, 144.0, f64::NAN, cat)
            .is_err()
    );

    let norm = crate::ui::canvas::normalized_redaction_area_rect(
        (250.0, 300.0),
        (-10.0, 120.0),
        (612.0, 792.0),
    );
    assert_eq!(norm, kurbo::Rect::new(0.0, 120.0, 250.0, 300.0));
    let norm_over = crate::ui::canvas::normalized_redaction_area_rect(
        (50.0, 60.0),
        (900.0, 1200.0),
        (612.0, 792.0),
    );
    assert_eq!(norm_over, kurbo::Rect::new(50.0, 60.0, 612.0, 792.0));

    let apply_req = redact
        .build_apply_to_document_command()
        .expect("applyToDocument request");
    assert_eq!(apply_req.command.as_str(), "redact.applyToDocument");

    let export_req = redact
        .build_export_flattened_pdf_command(std::path::Path::new("out-redacted.pdf"), cat)
        .expect("export flattened pdf request");
    assert_eq!(export_req.command.as_str(), "redact.exportFlattenedPdf");
    assert_eq!(export_req.params["outputPath"], "out-redacted.pdf");
    assert_eq!(export_req.params["dpi"], 300);
    assert_eq!(export_req.params["stripAllMetadata"], true);
    redact.marks.clear();
    redact
}

fn verify_live_privacy_and_redaction_session(
    cat: &rocx_i18n::Catalog,
    mut redact: RedactionDialogState,
) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-priv-redact-e2e-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]),
        ..SessionConfig::default()
    })
    .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Project Confidential Plan" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("comment.create").unwrap(),
            serde_json::json!({ "text": "Internal note" }),
        ))
        .unwrap();

    let mut live_priv = PrivacyInspectorDialogState::from_session(&session);
    assert!(live_priv.has_any_findings());
    assert!(!live_priv.scrub.strip_comments);
    session
        .execute_command(live_priv.build_strip_command().unwrap())
        .unwrap();
    assert_eq!(session.audit_privacy_metadata().comment_count, 1);
    live_priv.scrub.strip_comments = true;
    let copy = dir.join("clean.docx");
    session.export_clean_copy(&copy, &live_priv.scrub).unwrap();
    assert!(session.export_clean_copy(&copy, &live_priv.scrub).is_err());
    assert_eq!(session.audit_privacy_metadata().comment_count, 1);
    let mut reopened = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]),
        ..SessionConfig::default()
    })
    .unwrap();
    reopened.open_file(&copy).unwrap();
    assert_eq!(reopened.audit_privacy_metadata().comment_count, 0);
    session
        .execute_command(live_priv.build_strip_command().unwrap())
        .expect("strip comments");
    assert_eq!(session.audit_privacy_metadata().comment_count, 0);

    session
        .execute_command(
            redact
                .build_add_rect_command_for_bounds(0, 72.0, 72.0, 144.0, 24.0, cat)
                .unwrap(),
        )
        .expect("add page area mark");
    session
        .execute_command(redact.build_find_and_mark_command(cat).unwrap())
        .expect("find and mark Confidential");
    redact.sync_marks_from_session(&session);
    assert_eq!(redact.marks.len(), 2);
    let pdf_out = dir.join("sanitized.pdf");
    session
        .execute_command(
            redact
                .build_export_flattened_pdf_command(&pdf_out, cat)
                .unwrap(),
        )
        .expect("export flattened pdf");
    assert!(pdf_out.exists());
    let apply_out = session
        .execute_command(redact.build_apply_to_document_command().unwrap())
        .expect("apply redactions to document");
    assert_eq!(apply_out.data["appliedCount"], serde_json::json!(1));
    assert_eq!(apply_out.data["skippedRects"], serde_json::json!(1));
    assert_eq!(session.redaction_eligibility().unwrap(), (false, 1, 0));
    assert!(session.undo().is_some());
    assert_eq!(session.redaction_eligibility().unwrap(), (true, 1, 0));
    assert!(session.redo().is_some());
    assert_eq!(session.redaction_eligibility().unwrap(), (false, 1, 0));
    for x in 1..=12 {
        session
            .execute_command(
                redact
                    .build_add_rect_command_for_bounds(0, f64::from(x), 72.0, 144.0, 24.0, cat)
                    .unwrap(),
            )
            .unwrap();
    }
    redact.sync_marks_from_session(&session);
    let last = redact.marks[12].id;
    session
        .execute_command(redact.build_remove_mark_command(last).unwrap())
        .unwrap();
    redact.sync_marks_from_session(&session);
    assert_eq!(redact.marks.len(), 12);
    assert!(redact.marks.iter().all(|m| m.id != last));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn privacy_confirmation_and_redaction_exclusions_cover_all_branches() {
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    assert_eq!(super::privacy::exclusions(cat, 0, 0), "");
    let rect_only = super::privacy::exclusions(cat, 2, 0);
    assert!(rect_only.contains("2"));
    assert!(rect_only.contains(&cat.translate("dialogs.redaction.applyAndExport")));
    let nodes_only = super::privacy::exclusions(cat, 0, 3);
    assert!(nodes_only.contains("3"));
    assert!(nodes_only.contains(&cat.translate("dialogs.redaction.cannotApply")));
    let both = super::privacy::exclusions(cat, 2, 3);
    assert!(both.contains(&rect_only) && both.contains(&nodes_only));

    let mut st = PrivacyInspectorDialogState::default();
    st.scrub = rocx_contracts::PrivacyScrubOptions {
        strip_core_properties: false,
        strip_app_properties: false,
        strip_custom_properties: false,
        strip_comments: false,
        accept_and_strip_revisions: false,
        strip_rsids: false,
        strip_printer_and_author_settings: false,
        strip_image_metadata: false,
        ..rocx_contracts::PrivacyScrubOptions::default()
    };
    // Nothing selected blocks without arming review confirmation.
    assert!(super::privacy::review_confirmation_required(&mut st, false));
    assert_eq!(st.review_confirmation, None);

    // Metadata-only bypasses confirmation.
    st.scrub.strip_core_properties = true;
    assert!(!super::privacy::review_confirmation_required(
        &mut st, false
    ));
    assert_eq!(st.review_confirmation, None);

    // Review actions arm confirmation with requested copy flag and stay blocked while pending.
    st.scrub.strip_comments = true;
    assert!(super::privacy::review_confirmation_required(&mut st, true));
    assert_eq!(st.review_confirmation, Some(true));
    assert!(super::privacy::review_confirmation_required(&mut st, false));
    assert_eq!(st.review_confirmation, Some(true));
}
