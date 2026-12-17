use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use rocx_i18n::{Locale, catalog};
use rocx_store::{OoxmlPackage, convert_to_template};
use serde_json::{Value, json};

use super::{MasterApplyTemplateDialogState, MasterTemplateSourceMode};
use crate::profile::{ProfilePaths, ProfilePathsDesktopExt as _};

struct TempDirGuard(std::path::PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Ok(entries) = std::fs::read_dir(&self.0) {
            for entry in entries.flatten() {
                if let Ok(meta) = std::fs::metadata(entry.path())
                    && meta.permissions().readonly()
                {
                    let mut perms = meta.permissions();
                    #[allow(clippy::permissions_set_readonly_false)]
                    perms.set_readonly(false);
                    let _ = std::fs::set_permissions(entry.path(), perms);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_chapter_docx(path: &Path) {
    let pkg = OoxmlPackage::new_blank();
    let bytes = pkg.to_bytes().unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn write_custom_dotx(path: &Path, style_id: &str) {
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("style.create").unwrap(),
        json!({
            "styleId": style_id,
            "name": style_id,
            "kind": "paragraph",
            "rPr": [{ "local_name": "color", "attributes": { "val": "113355" } }]
        }),
    ))
    .unwrap();
    let dotx = convert_to_template(s.package()).unwrap();
    std::fs::write(path, dotx.to_bytes().unwrap()).unwrap();
}

#[test]
fn state_init_counts_writable_and_locked_plus_personal_templates() {
    let guard = TempDirGuard::new("rocx-master-tpl-init");
    let dir = guard.path();
    let profile = ProfilePaths::from_root(dir.join("profile"));
    let _ = profile.ensure_initialized().unwrap();

    let personal_dir = profile.locale_templates_dir("en-US");
    std::fs::create_dir_all(&personal_dir).unwrap();
    let corp_dotx = personal_dir.join("Corporate.dotx");
    write_custom_dotx(&corp_dotx, "CorpTitle");

    let ch1 = dir.join("ch1.docx");
    let ch2 = dir.join("ch2_locked.docx");
    let ch3 = dir.join("ch3_readonly.docx");
    write_chapter_docx(&ch1);
    write_chapter_docx(&ch2);
    write_chapter_docx(&ch3);
    let mut ro_perms = std::fs::metadata(&ch3).unwrap().permissions();
    ro_perms.set_readonly(true);
    std::fs::set_permissions(&ch3, ro_perms).unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": dir.join("master.docx").to_string_lossy() }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("master.insertSubDocument").unwrap(),
            json!({ "targetPath": "ch1.docx" }),
        ))
        .unwrap();
    let ins2 = session
        .execute_command(CommandRequest::new(
            CommandId::new("master.insertSubDocument").unwrap(),
            json!({ "targetPath": "ch2_locked.docx" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("master.insertSubDocument").unwrap(),
            json!({ "targetPath": "ch3_readonly.docx" }),
        ))
        .unwrap();
    let ch2_rel = ins2.data["relId"].as_str().unwrap().to_owned();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("master.setSubDocumentLock").unwrap(),
            json!({ "relId": ch2_rel, "locked": true }),
        ))
        .unwrap();

    // Collapsed state counts: 1 writable, 2 locked/read-only.
    let collapsed = MasterApplyTemplateDialogState::from_session_and_profile(&session, &profile);
    assert_eq!(collapsed.writable_subdoc_count, 1);
    assert_eq!(collapsed.locked_subdoc_count, 2);
    assert!(collapsed.overwrite_styles);
    assert!(collapsed.copy_theme);
    assert!(!collapsed.apply_page_setup);
    assert!(collapsed.attach_template);
    assert!(!collapsed.update_styles_on_open);
    assert!(collapsed.personal_templates.contains(&corp_dotx));

    // Expanded state counts match too.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("master.expandSubDocuments").unwrap(),
            json!({}),
        ))
        .unwrap();
    let expanded = MasterApplyTemplateDialogState::from_session_and_profile(&session, &profile);
    assert_eq!(expanded.writable_subdoc_count, 1);
    assert_eq!(expanded.locked_subdoc_count, 2);
}

#[test]
fn build_command_payload_for_modes_and_option_combinations() {
    // 1. ApplyTemplateFile with .dotx + attach + update_styles_on_open
    let mut st = MasterApplyTemplateDialogState {
        mode: MasterTemplateSourceMode::ApplyTemplateFile,
        template_path: "  C:\\templates\\Corp.DOTX  ".to_owned(),
        overwrite_styles: true,
        copy_theme: false,
        apply_page_setup: true,
        attach_template: true,
        update_styles_on_open: true,
        writable_subdoc_count: 2,
        locked_subdoc_count: 1,
        ..MasterApplyTemplateDialogState::default()
    };
    assert!(st.is_dotx_selected());
    assert!(st.can_apply());
    let cmd_dotx = st.build_command().unwrap();
    assert_eq!(cmd_dotx.command.as_str(), "master.applyTemplateToAll");
    assert_eq!(
        cmd_dotx.params,
        json!({
            "templatePath": "C:\\templates\\Corp.DOTX",
            "overwriteExistingStyles": true,
            "copyTheme": false,
            "applyPageSetup": true,
            "attachTemplate": true,
            "updateStylesOnOpen": true,
            "applyToMaster": true,
        })
    );

    // 2. ApplyTemplateFile with .dotx + attach=false => updateStylesOnOpen is null
    st.attach_template = false;
    let cmd_no_attach = st.build_command().unwrap();
    assert_eq!(cmd_no_attach.params["attachTemplate"], json!(false));
    assert_eq!(cmd_no_attach.params["updateStylesOnOpen"], Value::Null);

    // 3. ApplyTemplateFile with .docx => attachTemplate=false, updateStylesOnOpen=null
    st.attach_template = true;
    st.template_path = "/docs/Source.docx".to_owned();
    assert!(!st.is_dotx_selected());
    let cmd_docx = st.build_command().unwrap();
    assert_eq!(cmd_docx.params["templatePath"], json!("/docs/Source.docx"));
    assert_eq!(cmd_docx.params["attachTemplate"], json!(false));
    assert_eq!(cmd_docx.params["updateStylesOnOpen"], Value::Null);
    assert_eq!(cmd_docx.params["applyToMaster"], json!(true));

    // 4. SyncFromMaster => templatePath null, applyToMaster false, attach false, updateStylesOnOpen null
    st.mode = MasterTemplateSourceMode::SyncFromMaster;
    st.template_path.clear();
    assert!(st.can_apply());
    let cmd_sync = st.build_command().unwrap();
    assert_eq!(
        cmd_sync.params,
        json!({
            "templatePath": Value::Null,
            "overwriteExistingStyles": true,
            "copyTheme": false,
            "applyPageSetup": true,
            "attachTemplate": false,
            "updateStylesOnOpen": Value::Null,
            "applyToMaster": false,
        })
    );
}

#[test]
fn build_command_rejects_missing_subdocs_and_missing_template_path() {
    let cat = catalog(Locale::En);
    let no_subdocs = MasterApplyTemplateDialogState {
        mode: MasterTemplateSourceMode::SyncFromMaster,
        writable_subdoc_count: 0,
        locked_subdoc_count: 0,
        ..MasterApplyTemplateDialogState::default()
    };
    assert!(!no_subdocs.can_apply());
    assert_eq!(
        no_subdocs.build_command().unwrap_err(),
        cat.translate("dialogs.masterTemplate.errorNoSubdocs")
    );

    let missing_path = MasterApplyTemplateDialogState {
        mode: MasterTemplateSourceMode::ApplyTemplateFile,
        template_path: "   ".to_owned(),
        writable_subdoc_count: 1,
        locked_subdoc_count: 0,
        ..MasterApplyTemplateDialogState::default()
    };
    assert!(!missing_path.can_apply());
    assert_eq!(
        missing_path.build_command().unwrap_err(),
        cat.translate("dialogs.masterTemplate.errorTemplateRequired")
    );
}

#[test]
fn format_result_summary_covers_all_four_combinations() {
    let cat = catalog(Locale::En);

    let both_master_and_skipped = json!({
        "masterUpdated": true,
        "updatedSubdocs": ["a.docx", "b.docx"],
        "skippedLocked": ["c.docx"],
    });
    assert_eq!(
        MasterApplyTemplateDialogState::format_result_summary(&both_master_and_skipped, cat),
        "Updated Master Document and 2 subdocuments (1 locked or read-only skipped)."
    );

    let master_no_skipped = json!({
        "masterUpdated": true,
        "updatedSubdocs": ["a.docx", "b.docx"],
        "skippedLocked": [],
    });
    assert_eq!(
        MasterApplyTemplateDialogState::format_result_summary(&master_no_skipped, cat),
        "Updated Master Document and 2 subdocuments."
    );

    let sync_with_skipped = json!({
        "masterUpdated": false,
        "updatedSubdocs": ["a.docx"],
        "skippedLocked": ["c.docx", "d.docx"],
    });
    assert_eq!(
        MasterApplyTemplateDialogState::format_result_summary(&sync_with_skipped, cat),
        "Updated 1 subdocuments (2 locked or read-only skipped)."
    );

    let sync_no_skipped = json!({
        "masterUpdated": false,
        "updatedSubdocs": ["a.docx", "b.docx"],
        "skippedLocked": [],
    });
    assert_eq!(
        MasterApplyTemplateDialogState::format_result_summary(&sync_no_skipped, cat),
        "Updated 2 subdocuments."
    );
}

#[test]
fn end_to_end_session_applies_dotx_to_master_and_unlocked_subdoc_skipping_locked() {
    let guard = TempDirGuard::new("rocx-master-tpl-e2e");
    let dir = guard.path();
    let profile = ProfilePaths::from_root(dir.join("profile"));
    let _ = profile.ensure_initialized().unwrap();

    let dotx_path = dir.join("Brand.dotx");
    write_custom_dotx(&dotx_path, "BrandStyle");

    let ch1_path = dir.join("ch1.docx");
    let ch2_path = dir.join("ch2.docx");
    write_chapter_docx(&ch1_path);
    write_chapter_docx(&ch2_path);
    let ch2_before = std::fs::read(&ch2_path).unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": dir.join("master.docx").to_string_lossy() }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("master.insertSubDocument").unwrap(),
            json!({ "targetPath": "ch1.docx" }),
        ))
        .unwrap();
    let ins2 = session
        .execute_command(CommandRequest::new(
            CommandId::new("master.insertSubDocument").unwrap(),
            json!({ "targetPath": "ch2.docx" }),
        ))
        .unwrap();
    let ch2_rel = ins2.data["relId"].as_str().unwrap().to_owned();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("master.setSubDocumentLock").unwrap(),
            json!({ "relId": ch2_rel, "locked": true }),
        ))
        .unwrap();

    let mut dlg = MasterApplyTemplateDialogState::from_session_and_profile(&session, &profile);
    assert_eq!(dlg.writable_subdoc_count, 1);
    assert_eq!(dlg.locked_subdoc_count, 1);
    dlg.template_path = dotx_path.to_string_lossy().into_owned();
    dlg.update_styles_on_open = true;

    let cmd = dlg.build_command().unwrap();
    let out = session.execute_command(cmd).unwrap();
    assert_eq!(out.data["masterUpdated"], json!(true));
    assert_eq!(out.data["updatedSubdocs"], json!(["ch1.docx"]));
    assert_eq!(out.data["skippedLocked"], json!(["ch2.docx"]));

    let summary =
        MasterApplyTemplateDialogState::format_result_summary(&out.data, catalog(Locale::En));
    assert_eq!(
        summary,
        "Updated Master Document and 1 subdocuments (1 locked or read-only skipped)."
    );

    let ch1_after =
        OoxmlPackage::from_bytes(&std::fs::read(&ch1_path).unwrap(), &Default::default())
            .unwrap()
            .0;
    assert!(
        rocx_store::list_styles(&ch1_after)
            .iter()
            .any(|s| s.style_id == "BrandStyle")
    );
    assert_eq!(std::fs::read(&ch2_path).unwrap(), ch2_before);
}

#[test]
fn master_apply_template_dialog_scans_active_locale_templates() {
    let guard = TempDirGuard::new("rocx-master-tpl-locale");
    let profile = ProfilePaths::from_root(guard.path().join("profile"));
    let _ = profile.ensure_initialized().unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session.set_locale(Locale::De);

    let dlg = MasterApplyTemplateDialogState::from_session_and_profile(&session, &profile);
    let de_resume = profile
        .locale_templates_dir("de")
        .join("Moderner-Lebenslauf.dotx");
    assert!(
        dlg.personal_templates.contains(&de_resume),
        "expected active-locale template {} in {:?}",
        de_resume.display(),
        dlg.personal_templates
    );
    let en_resume = profile
        .locale_templates_dir("en")
        .join("Modern-Resume.dotx");
    assert!(!dlg.personal_templates.contains(&en_resume));
}
