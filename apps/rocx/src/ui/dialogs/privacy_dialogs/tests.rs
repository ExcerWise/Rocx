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
    let mut privacy = PrivacyInspectorDialogState::from_report(report);
    assert!(privacy.has_any_findings());
    privacy.scrub.strip_comments = false;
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
        .build_add_rect_command(cat)
        .expect("valid default addRect request");
    assert_eq!(rect_req.command.as_str(), "redact.addRect");
    assert_eq!(rect_req.params["pageIndex"], 0);
    assert_eq!(rect_req.params["xPt"], 72.0);
    assert_eq!(rect_req.params["yPt"], 72.0);
    assert_eq!(rect_req.params["widthPt"], 144.0);
    assert_eq!(rect_req.params["heightPt"], 24.0);

    redact.rect_page = "0".to_string();
    assert!(redact.build_add_rect_command(cat).is_err());
    redact.rect_page = "2".to_string();
    redact.rect_width_pt = "0".to_string();
    assert!(redact.build_add_rect_command(cat).is_err());
    redact.rect_width_pt = "144".to_string();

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
    assert_eq!(super::redaction_marks_overflow_label(12, cat), None);
    assert_eq!(
        super::redaction_marks_overflow_label(15, cat),
        Some("+3 more".to_string())
    );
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

    let live_priv = PrivacyInspectorDialogState::from_session(&session);
    assert!(live_priv.has_any_findings());
    assert!(live_priv.scrub.strip_comments);
    session
        .execute_command(live_priv.build_strip_command().unwrap())
        .expect("strip comments");
    assert_eq!(session.audit_privacy_metadata().comment_count, 0);

    session
        .execute_command(redact.build_add_rect_command(cat).unwrap())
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
    let _ = std::fs::remove_dir_all(&dir);
}
