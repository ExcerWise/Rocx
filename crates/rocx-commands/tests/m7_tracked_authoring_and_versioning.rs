#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_commands::{
    CaretDirection, CaretMoveUnit, ClipboardPayload, CommandError, CommandRequest,
    DocumentSelection, EditorSession, FindOptions, PasteMode, SessionConfig, execute_slot,
    find_all, import_clipboard_payload, slot_state,
};
use rocx_contracts::{
    AuthorIdentity, CommandId, ControlErrorCode, MarkupFilter, MarkupViewMode, ResourceLimits,
    RevisionChangeId,
};
use rocx_layout::CaretPosition;
use rocx_review::ReviewError;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, StoryScope, WML_NS, ops::find_element_in_part,
    project_paragraph_for_markup_mode, read_zip_bounded, serialize_ooxml_part,
    validate_package_invariants, write_zip_deterministic,
};
use rocx_versioning::{
    VersionKind, VersionLock, VersionStore, VersionStoreConfig, VersioningError,
};
use serde_json::json;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "docx-commands-m7-t5-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self { path: dir }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn build_package_with_body_and_settings(body_xml: &str, settings_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{settings_xml}</w:settings>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("deterministic zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("parse pkg")
        .0
}

fn cmd(id: &str) -> CommandId {
    CommandId::new(id).expect("valid command id")
}

fn exec(
    session: &mut EditorSession,
    id: &str,
    params: serde_json::Value,
) -> Result<rocx_commands::CommandOutcome, CommandError> {
    session.execute_command(CommandRequest::new(cmd(id), params))
}

fn main_xml(session: &EditorSession) -> String {
    String::from_utf8(serialize_ooxml_part(session.package().main_part()).expect("serialize main"))
        .expect("utf8")
}

fn select_para_span(
    session: &mut EditorSession,
    para_id: rocx_contracts::NodeId,
    start: u32,
    end: u32,
) {
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: para_id,
                    utf16_offset: start,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: para_id,
                    utf16_offset: end,
                },
            )
            .expect("valid selection"),
        )
        .expect("set selection");
}

#[test]
fn tracked_editing_and_formatting_commands_emit_revisions_and_undo_cleanly() {
    let pkg = build_package_with_body_and_settings(
        "<w:p><w:r><w:t>Hello baseline</w:t></w:r></w:p>",
        "<w:trackRevisions/>",
    );
    let alice = AuthorIdentity::new("Alice Reviewer", Some("AR")).expect("valid author");
    let cfg = SessionConfig {
        author: alice,
        date_override: Some("2026-11-22T12:00:00Z".to_owned()),
        ..SessionConfig::default()
    };
    let mut session = EditorSession::from_package(pkg, None, cfg).expect("session");
    assert!(session.snapshot().track_revisions);

    let p0 = session.store().body().index().paragraphs()[0];
    select_para_span(&mut session, p0, 14, 14);

    // 1. Insert text under trackRevisions emits <w:ins>.
    exec(&mut session, "edit.insertText", json!({ "text": " extra" })).expect("insert tracked");
    let xml_after_ins = main_xml(&session);
    assert!(xml_after_ins.contains("<w:ins "), "xml: {xml_after_ins}");
    assert!(
        xml_after_ins.contains("Alice Reviewer"),
        "xml: {xml_after_ins}"
    );

    // 2. Toggle bold on range emits <w:rPrChange>.
    select_para_span(&mut session, p0, 0, 5);
    exec(&mut session, "text.bold", json!({ "value": true })).expect("bold tracked");
    assert!(main_xml(&session).contains("<w:rPrChange "));

    // 3. Collapsed bold + insertText applies bold without hitting SetParagraphMarkProperties rejection.
    select_para_span(&mut session, p0, 20, 20);
    exec(&mut session, "text.bold", json!({ "value": true })).expect("collapsed bold");
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": " boldins" }),
    )
    .expect("insert after collapsed bold");

    // 4. Paragraph alignment emits <w:pPrChange>.
    execute_slot(&mut session, "paragraph.alignCenter", None).expect("alignCenter tracked");
    assert!(main_xml(&session).contains("<w:pPrChange "));

    // 5. Same-author backward delete shrinks/removes own <w:ins> cleanly.
    select_para_span(&mut session, p0, 20, 28);
    exec(&mut session, "edit.deleteBackward", json!({})).expect("same-author delete selection");
    let xml_after_same_del = main_xml(&session);
    assert!(
        !xml_after_same_del.contains("boldins"),
        "same-author ins should be removed"
    );

    // 6. Cross-author selection deletion creates <w:del> by Bob.
    session.set_author(AuthorIdentity::new("Bob Editor", Some("BE")).expect("bob"));
    select_para_span(&mut session, p0, 14, 20);
    exec(&mut session, "edit.deleteForward", json!({})).expect("cross-author delete selection");
    let xml_after_bob_del = main_xml(&session);
    assert!(
        xml_after_bob_del.contains("<w:del "),
        "xml: {xml_after_bob_del}"
    );
    assert!(
        xml_after_bob_del.contains("Bob Editor"),
        "xml: {xml_after_bob_del}"
    );

    // 7. doc.replace executes tracked deletion + insertion.
    exec(
        &mut session,
        "doc.replace",
        json!({ "query": "baseline", "replacement": "updated" }),
    )
    .expect("tracked replace");
    assert!(main_xml(&session).contains("updated"));

    // 8. Split paragraph creates tracked paragraph mark insertion.
    let p_cur = session.store().body().index().paragraphs()[0];
    select_para_span(&mut session, p_cur, 5, 5);
    exec(&mut session, "edit.splitParagraph", json!({})).expect("split tracked");
    assert_eq!(session.store().body().index().paragraphs().len(), 2);

    // 9. Layout reflects AllMarkup vs NoMarkup properly.
    session.set_markup_mode(MarkupViewMode::AllMarkup);
    let all_layout = session.ensure_layout().expect("all markup layout");
    let has_rev_dec = all_layout.pages.iter().any(|pg| {
        pg.columns.iter().any(|col| {
            col.blocks.iter().any(|blk| match blk {
                rocx_layout::BlockBox::Paragraph(pb) => pb
                    .lines
                    .iter()
                    .any(|ln| ln.runs.iter().any(|r| r.revision_decoration.is_some())),
                rocx_layout::BlockBox::Table(_) | rocx_layout::BlockBox::SubDocument(_) => false,
            })
        })
    });
    assert!(
        has_rev_dec,
        "AllMarkup layout must expose RevisionDecoration on runs"
    );

    session.set_markup_mode(MarkupViewMode::NoMarkup);
    let no_layout = session.ensure_layout().expect("no markup layout");
    let has_no_rev_dec = no_layout.pages.iter().all(|pg| {
        pg.columns.iter().all(|col| {
            col.blocks.iter().all(|blk| match blk {
                rocx_layout::BlockBox::Paragraph(pb) => pb
                    .lines
                    .iter()
                    .all(|ln| ln.runs.iter().all(|r| r.revision_decoration.is_none())),
                rocx_layout::BlockBox::Table(_) | rocx_layout::BlockBox::SubDocument(_) => true,
            })
        })
    });
    assert!(
        has_no_rev_dec,
        "NoMarkup layout must clear RevisionDecoration"
    );

    // 10. Undo/Redo restore cleanly.
    let rev_before_undo = session.store().revision();
    exec(&mut session, "edit.undo", json!({})).expect("undo split");
    assert_eq!(session.store().body().index().paragraphs().len(), 1);
    exec(&mut session, "edit.redo", json!({})).expect("redo split");
    assert_eq!(session.store().body().index().paragraphs().len(), 2);
    assert_ne!(session.store().revision(), rev_before_undo);
}

#[test]
fn enforced_tracked_changes_protection_permits_text_edits_and_blocks_structural_ops() {
    let pkg = build_package_with_body_and_settings(
        "<w:p><w:r><w:t>Protected</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
    );
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let p0 = session.store().body().index().paragraphs()[0];
    select_para_span(&mut session, p0, 0, 9);

    assert!(session.can_execute(&cmd("edit.insertText")).enabled);
    assert!(session.can_execute(&cmd("text.bold")).enabled);
    assert!(session.can_execute(&cmd("paragraph.align")).enabled);
    assert!(session.can_execute(&cmd("edit.cut")).enabled);
    assert!(session.can_execute(&cmd("edit.paste")).enabled);
    assert!(session.can_execute(&cmd("doc.replace")).enabled);

    exec(&mut session, "text.bold", json!({ "value": true }))
        .expect("bold under tracked protection");
    select_para_span(&mut session, p0, 9, 9);
    exec(&mut session, "edit.insertText", json!({ "text": "!" }))
        .expect("insert under tracked protection");
    assert!(main_xml(&session).contains("<w:ins "));
    assert!(main_xml(&session).contains("<w:rPrChange "));

    // Structural ops remain strictly gated with disabledReason.trackedOnly.
    let table_st = session.can_execute(&cmd("table.insertRow"));
    assert!(!table_st.enabled);
    assert_eq!(table_st.reason_key, Some("disabledReason.trackedOnly"));

    let page_break_slot = slot_state(&session, "insert.pageBreak");
    assert!(!page_break_slot.enabled);
    assert_eq!(
        page_break_slot.reason_key,
        Some("disabledReason.trackedOnly")
    );

    let err_tbl = exec(
        &mut session,
        "table.insert",
        json!({ "rows": 1, "cols": 1 }),
    )
    .expect_err("table.insert must block under tracked protection");
    assert_eq!(err_tbl.control_error_code(), ControlErrorCode::Rejected);
    assert_eq!(
        err_tbl.disabled_reason_key(),
        Some("disabledReason.trackedOnly")
    );

    let err_pb = exec(&mut session, "edit.insertPageBreak", json!({}))
        .expect_err("pageBreak must block under tracked protection");
    assert_eq!(
        err_pb.disabled_reason_key(),
        Some("disabledReason.trackedOnly")
    );

    // Pasting non-trackable PNG image under tracking refuses cleanly without bypassing tracking.
    let png_bytes = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let err_png = import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            png_bytes: Some(png_bytes),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect_err("image paste must not silently bypass tracked protection");
    assert_eq!(
        err_png.disabled_reason_key(),
        Some("disabledReason.trackedOnly")
    );

    // Plain-text paste tracks as <w:ins>.
    exec(&mut session, "edit.paste", json!({ "plainText": " Added" }))
        .expect("plain text paste tracked");
    assert!(main_xml(&session).contains("Added"));
}

#[test]
fn save_to_path_records_deduped_auto_save_version_without_modifying_docx() {
    let temp = TempDirGuard::new("autosave");
    let versions_root = temp.path.join("versions");
    let docx_path = temp.path.join("sample.docx");
    let vstore = Arc::new(
        VersionStore::new(VersionStoreConfig::with_versions_root(&versions_root))
            .expect("version store"),
    );

    let cfg = SessionConfig {
        version_store: Some(Arc::clone(&vstore)),
        author: AuthorIdentity::new("Alice Author", Some("AA")).expect("author"),
        ..SessionConfig::default()
    };
    let mut session = EditorSession::new_blank(cfg).expect("session");

    let saved1 = session.save_to_path(&docx_path).expect("first save");
    let key = session.version_doc_key().expect("doc key");
    let list1 = vstore.list_versions(&key).expect("list 1");
    assert_eq!(list1.len(), 1);
    assert_eq!(list1[0].kind(), VersionKind::AutoSave);

    // Second save without changes deduplicates to 1 snapshot.
    let _ = session
        .save_to_path(&saved1)
        .expect("second save unchanged");
    let list2 = vstore.list_versions(&key).expect("list 2");
    assert_eq!(list2.len(), 1);

    // Edit document and save again -> 2 snapshots.
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Modified content" }),
    )
    .expect("insert text");
    let _ = session.save_to_path(&saved1).expect("third save edited");
    let list3 = vstore.list_versions(&key).expect("list 3");
    assert_eq!(list3.len(), 2);

    // Saved .docx remains 100% standard without custom version parts.
    let saved_bytes = fs::read(&saved1).expect("read saved docx");
    let zip = read_zip_bounded(&saved_bytes, &ResourceLimits::DEFAULT).expect("zip");
    assert!(
        !zip.entries
            .iter()
            .any(|e| e.key.contains("version") || e.key.contains("customxml")),
        "saved .docx must remain Keep Standard without custom version parts"
    );
    let (reopened, _) =
        OoxmlPackage::from_bytes(&saved_bytes, &ResourceLimits::DEFAULT).expect("reopen");
    validate_package_invariants(&reopened).expect("valid package invariants");

    // Lock contention during auto-save is non-fatal to .docx saving.
    let held_lock = VersionLock::try_acquire(&versions_root, &key).expect("acquire lock");
    exec(&mut session, "edit.insertText", json!({ "text": " more" })).expect("edit");
    let saved4 = session
        .save_to_path(&saved1)
        .expect("save succeeds even when version lock held");
    assert!(saved4.exists());
    assert!(
        session.last_versioning_warning().is_some(),
        "lock contention must record non-fatal warning"
    );
    drop(held_lock);
}

#[test]
fn markup_view_modes_align_layout_selection_cursor_and_search() {
    let pkg = build_package_with_body_and_settings(
        r#"<w:p><w:r><w:t xml:space="preserve">Hi </w:t></w:r><w:del w:id="1" w:author="A" w:date="2026-11-22T00:00:00Z"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:ins w:id="2" w:author="B" w:date="2026-11-22T00:00:00Z"><w:r><w:t>new</w:t></w:r></w:ins></w:p>"#,
        "<w:trackRevisions/>",
    );
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let p0 = session.store().body().index().paragraphs()[0];

    for mode in [
        MarkupViewMode::NoMarkup,
        MarkupViewMode::SimpleMarkup,
        MarkupViewMode::AllMarkup,
        MarkupViewMode::Original,
    ] {
        session.set_markup_mode(mode);
        let expected = project_paragraph_for_markup_mode(
            find_element_in_part(session.package().main_part(), p0).expect("para"),
            mode,
            session.markup_filter(),
        )
        .text;
        let actual = session.project_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).expect("para"),
        );
        assert_eq!(actual, expected, "mismatch in {mode:?}");

        let layout = session.ensure_layout().expect("layout");
        assert_eq!(layout.pages[0].columns[0].blocks.len(), 1);

        let end_u32 = u32::try_from(expected.encode_utf16().count()).unwrap();
        select_para_span(&mut session, p0, end_u32, end_u32);
        assert!(session.caret_rect().expect("caret_rect").is_some());

        session
            .move_caret(CaretMoveUnit::Char, CaretDirection::Left, false)
            .expect("move left");
        assert_eq!(
            session.selection().focus().utf16_offset,
            end_u32.saturating_sub(1)
        );
    }

    // AllMarkup search finds both deleted "old" and live "new".
    session.set_markup_mode(MarkupViewMode::AllMarkup);
    let hits_del = find_all(&session, "old", &FindOptions::default()).expect("find old");
    assert_eq!(hits_del.len(), 1);
    assert_eq!(hits_del[0].start_utf16, 3);
    assert_eq!(hits_del[0].end_utf16, 6);

    let hits_new = find_all(&session, "new", &FindOptions::default()).expect("find new");
    assert_eq!(hits_new.len(), 1);
    assert_eq!(hits_new[0].start_utf16, 7);
    assert_eq!(hits_new[0].end_utf16, 10);

    // Replace in AllMarkup updates live "new" at Final coordinates without corrupting <w:del>.
    exec(
        &mut session,
        "doc.replace",
        json!({ "query": "new", "replacement": "fresh" }),
    )
    .expect("replace in AllMarkup");
    let no_markup_after = project_paragraph_for_markup_mode(
        find_element_in_part(session.package().main_part(), p0).expect("para"),
        MarkupViewMode::NoMarkup,
        &MarkupFilter::default(),
    )
    .text;
    assert_eq!(no_markup_after, "Hi fresh");

    // Pane toggles, active change/comment ids, compare handoff, and error disabled_reason_key.
    session.set_active_change_id(Some(RevisionChangeId(42)));
    session.set_active_comment_id(Some("c-7".to_owned()));
    session.set_reviewing_pane_open(true);
    session.set_comments_pane_open(true);
    session.set_version_history_pane_open(true);
    let snap = session.snapshot();
    assert_eq!(snap.active_change_id, Some(RevisionChangeId(42)));
    assert_eq!(snap.active_comment_id.as_deref(), Some("c-7"));
    assert!(snap.reviewing_pane_open);
    assert!(snap.comments_pane_open);
    assert!(snap.version_history_pane_open);
    assert_eq!(
        CommandError::Review(ReviewError::LockedContent).disabled_reason_key(),
        Some("disabledReason.reviewLockedChanges")
    );
    assert_eq!(
        CommandError::Versioning(VersioningError::VersionNotFound("v1".to_owned()))
            .disabled_reason_key(),
        Some("disabledReason.noVersionHistory")
    );
}

#[test]
fn protection_modes_locked_sdt_markup_filter_and_compare_handoff() {
    // 1. ReadOnly & Comments remain blocked even if <w:trackRevisions/> is set.
    for edit_mode in ["readOnly", "comments"] {
        let pkg = build_package_with_body_and_settings(
            "<w:p><w:r><w:t>LockedBody</w:t></w:r></w:p>",
            &format!(
                r#"<w:trackRevisions/><w:documentProtection w:edit="{edit_mode}" w:enforcement="1"/>"#
            ),
        );
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let st = session.can_execute(&cmd("edit.insertText"));
        assert!(!st.enabled, "`{edit_mode}` must block insertText");
        assert_eq!(st.reason_key, Some("disabledReason.viewing"));
        let err = exec(&mut session, "text.bold", json!({ "value": true }))
            .expect_err("protected mode must refuse formatting");
        assert_eq!(err.disabled_reason_key(), Some("disabledReason.viewing"));
    }

    // 2. Forms protection blocks protected sections and allows unprotected (<w:formProt w:val="0"/>) sections.
    let forms_pkg = build_package_with_body_and_settings(
        r#"<w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>ProtectedSec</w:t></w:r></w:p>
           <w:p><w:r><w:t>FormSec</w:t></w:r></w:p>
           <w:sectPr><w:formProt w:val="0"/></w:sectPr>"#,
        r#"<w:documentProtection w:edit="forms" w:enforcement="1"/>"#,
    );
    let mut forms_session =
        EditorSession::from_package(forms_pkg, None, SessionConfig::default()).expect("forms");
    let form_paras = forms_session.store().body().index().paragraphs().to_vec();
    select_para_span(&mut forms_session, form_paras[0], 0, 0);
    let err_forms = exec(
        &mut forms_session,
        "edit.insertText",
        json!({ "text": "X" }),
    )
    .expect_err("protected section in Forms mode must fail");
    assert_eq!(
        err_forms.disabled_reason_key(),
        Some("disabledReason.viewing")
    );
    select_para_span(&mut forms_session, form_paras[1], 7, 7);
    exec(
        &mut forms_session,
        "edit.insertText",
        json!({ "text": "!" }),
    )
    .expect("unprotected formProt=0 section allows editing");

    // 3. Content-locked SDT stays blocked with contentLocked even when trackRevisions is enabled.
    let sdt_pkg = build_package_with_body_and_settings(
        r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Sdt</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
        "<w:trackRevisions/>",
    );
    let sdt_session =
        EditorSession::from_package(sdt_pkg, None, SessionConfig::default()).expect("sdt");
    assert_eq!(
        sdt_session.can_execute(&cmd("edit.insertText")).reason_key,
        Some("disabledReason.contentLocked")
    );
    assert_eq!(
        sdt_session.can_execute(&cmd("text.bold")).reason_key,
        Some("disabledReason.contentLocked")
    );

    // 4. set_markup_filter hides author deletions, invalidates layout, and updates search/projection.
    let filter_pkg = build_package_with_body_and_settings(
        r#"<w:p><w:r><w:t xml:space="preserve">Keep </w:t></w:r><w:del w:id="1" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:delText>Gone</w:delText></w:r></w:del></w:p>"#,
        "",
    );
    let mut f_session = EditorSession::from_package(
        filter_pkg,
        None,
        SessionConfig {
            markup_mode: MarkupViewMode::AllMarkup,
            author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
            date_override: Some("2026-11-22T15:00:00Z".to_owned()),
            ..SessionConfig::default()
        },
    )
    .expect("filter session");
    let _ = f_session.ensure_layout().expect("initial layout");
    assert!(
        !find_all(&f_session, "Gone", &FindOptions::default())
            .expect("find")
            .is_empty()
    );

    let mut hide_bob = MarkupFilter::default();
    hide_bob.hidden_authors.insert("Bob".to_owned());
    f_session.set_markup_filter(hide_bob);
    assert!(
        f_session.cached_layout().is_none(),
        "set_markup_filter must invalidate layout"
    );
    let p_f = f_session.store().body().index().paragraphs()[0];
    let para_el = find_element_in_part(f_session.package().main_part(), p_f).expect("para");
    assert_eq!(f_session.project_paragraph_text(para_el), "Keep ");
    assert!(
        find_all(&f_session, "Gone", &FindOptions::default())
            .expect("find hidden")
            .is_empty()
    );

    let acfg = f_session.authoring_config();
    assert_eq!(acfg.author.name, "Alice");
    assert_eq!(acfg.date_override.as_deref(), Some("2026-11-22T15:00:00Z"));

    // 5. Pending compare package handoff lifecycle.
    assert!(f_session.pending_compare_package().is_none());
    f_session.set_pending_compare_package(Some(OoxmlPackage::new_blank()));
    assert!(f_session.pending_compare_package().is_some());
    assert!(f_session.take_pending_compare_package().is_some());
    assert!(f_session.pending_compare_package().is_none());
}

#[test]
fn proofing_and_style_active_state_align_with_all_and_original_markup() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
          <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
          <w:style w:type="character" w:styleId="EmphasisTag"><w:name w:val="EmphasisTag"/><w:rPr><w:i/></w:rPr></w:style>
        </w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
          <w:del w:id="1" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:delText xml:space="preserve">Oldbad </w:delText></w:r></w:del>
          <w:ins w:id="2" w:author="Alice" w:date="2026-11-22T00:00:00Z"><w:r><w:t xml:space="preserve">Added </w:t></w:r></w:ins>
          <w:r><w:rPr><w:rStyle w:val="EmphasisTag"/></w:rPr><w:t xml:space="preserve">Helo</w:t></w:r>
          <w:r><w:t xml:space="preserve"> teh plain</w:t></w:r>
        </w:p><w:sectPr/></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        (
            "word/settings.xml".to_owned(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("pkg");
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            markup_mode: MarkupViewMode::AllMarkup,
            ..SessionConfig::default()
        },
    )
    .expect("session");
    let p0 = session.store().body().index().paragraphs()[0];

    // AllMarkup projection: "Oldbad "(7) + "Added "(6) + "Helo"(4) + " teh plain"(10)
    // "Helo" is at projected 13..17; "teh" is at projected 18..21.
    select_para_span(&mut session, p0, 14, 14);
    assert!(session.can_execute(&cmd("style.apply")).active);
    let ig =
        exec(&mut session, "proof.ignoreWord", json!({})).expect("ignoreWord at AllMarkup caret");
    assert_eq!(ig.data["word"], "Helo");
    assert_eq!(ig.data["added"], true);

    select_para_span(&mut session, p0, 19, 19);
    assert!(!session.can_execute(&cmd("style.apply")).active);
    let add = exec(&mut session, "proof.addCustomWord", json!({}))
        .expect("addCustomWord at AllMarkup caret");
    assert_eq!(add.data["word"], "teh");
    assert_eq!(add.data["added"], true);

    select_para_span(&mut session, p0, 13, 17);
    assert!(session.can_execute(&cmd("style.apply")).active);
    select_para_span(&mut session, p0, 17, 27);
    assert!(!session.can_execute(&cmd("style.apply")).active);

    // Original projection hides "Added ": "Oldbad "(7) + "Helo"(4) + " teh plain"(10)
    session.proof_mut().clear_ignored_words();
    session.set_markup_mode(MarkupViewMode::Original);
    select_para_span(&mut session, p0, 8, 8);
    assert!(session.can_execute(&cmd("style.apply")).active);
    let ig_orig =
        exec(&mut session, "proof.ignoreWord", json!({})).expect("ignoreWord in Original");
    assert_eq!(ig_orig.data["word"], "Helo");
    select_para_span(&mut session, p0, 7, 11);
    assert!(session.can_execute(&cmd("style.apply")).active);
    select_para_span(&mut session, p0, 12, 15);
    assert!(!session.can_execute(&cmd("style.apply")).active);

    // Replace "teh" -> "the" using Original projected coordinates (12..15).
    exec(
        &mut session,
        "proof.replaceMisspelling",
        json!({ "start": 12, "end": 15, "replacement": "the" }),
    )
    .expect("replaceMisspelling in Original mode");
    let para_el = find_element_in_part(session.package().main_part(), p0).expect("para");
    let final_after = project_paragraph_for_markup_mode(
        para_el,
        MarkupViewMode::NoMarkup,
        &MarkupFilter::default(),
    )
    .text;
    assert_eq!(final_after, "Added Helo the plain");
}
