use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::{CommandId, ControlErrorCode, ResourceLimits};
use rocx_io::{FormatId, FormatRegistry, ImportOptions};
use rocx_layout::CaretPosition;
use rocx_recovery::{DocumentId, RecoveryConfig, RecoveryStore, RecoveryWorker};
use rocx_store::{
    OoxmlPackage, StoryScope, StyleDefinition, StyleKind, StyleOp, TransactionOptions,
    canonical_ooxml_hash, embedded_default_normal_dotx, get_style, project_final_paragraph_text,
};
use serde_json::{Value, json};

use super::{CommandRegistry, CommandRequest};
use crate::error::CommandError;
use crate::limits::MAX_COMMAND_PARAMS_DEPTH;
use crate::selection::DocumentSelection;
use crate::session::{ChromeMode, EditorSession, SessionConfig};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_cmd_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn cmd(id: &str) -> CommandId {
    CommandId::new(id).expect("valid CommandId")
}

fn exec(
    session: &mut EditorSession,
    id: &str,
    params: Value,
) -> Result<super::CommandOutcome, CommandError> {
    session.execute_command(CommandRequest::new(cmd(id), params))
}

fn verify_editing_formatting_proofing(
    session: &mut EditorSession,
    part_id: &rocx_contracts::PartId,
    p0: rocx_contracts::NodeId,
) {
    let ins = exec(session, "edit.insertText", json!({ "text": "Hllo world" })).unwrap();
    assert!(ins.changed);
    assert_eq!(ins.snapshot.word_count, 2);
    assert_eq!(ins.snapshot.selection.focus().utf16_offset, 10);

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
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 4,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let before_bold = session.can_execute(&cmd("text.bold"));
    assert!(before_bold.enabled && !before_bold.active);

    let bold_out = exec(session, "text.bold", json!({})).unwrap();
    assert!(bold_out.changed);
    let after_bold = session.can_execute(&cmd("text.bold"));
    assert!(after_bold.enabled && after_bold.active);

    let align_out = exec(session, "paragraph.align", json!({ "align": "center" })).unwrap();
    assert!(align_out.changed);
    assert!(session.can_execute(&cmd("paragraph.align")).enabled);

    let proof_out = exec(session, "proof.checkDocument", json!({})).unwrap();
    let spans = proof_out.data["spans"]
        .as_array()
        .expect("proof spans array");
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0]["utf16Start"], 0);
    assert_eq!(spans[0]["utf16End"], 4);

    let fix_out = exec(
        session,
        "proof.replaceMisspelling",
        json!({
            "paragraphId": p0.0,
            "start": 0,
            "end": 4,
            "replacement": "Hello"
        }),
    )
    .unwrap();
    assert!(fix_out.changed);
    let p0_elem = rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
    assert_eq!(project_final_paragraph_text(p0_elem), "Hello world");

    let proof_after_fix = exec(session, "proof.checkDocument", json!({})).unwrap();
    assert_eq!(proof_after_fix.data["spans"].as_array().unwrap().len(), 0);
}

fn verify_save_as_markdown_from_styled_docx(dir: &Path) {
    let mut docx_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(
        &mut docx_session,
        "edit.insertText",
        json!({ "text": "Styled Docx Text" }),
    )
    .unwrap();
    exec(&mut docx_session, "edit.selectAll", json!({})).unwrap();
    exec(
        &mut docx_session,
        "text.color",
        json!({ "color": "#0000FF" }),
    )
    .unwrap();
    let saved_md = dir.join("converted.md");
    let save_as_md = exec(
        &mut docx_session,
        "file.saveAs",
        json!({ "path": saved_md.to_string_lossy() }),
    )
    .unwrap();
    assert!(!save_as_md.snapshot.requires_save_as);
    assert!(!save_as_md.snapshot.dirty);
    assert_eq!(save_as_md.data["syncedFromMarkdown"], true);
    assert_eq!(save_as_md.snapshot.source_path, Some(saved_md.clone()));
    assert_eq!(docx_session.lifecycle().opened_format, FormatId::Markdown);
    assert!(
        !docx_session
            .inspect_markdown_save_loss()
            .has_unsupported_formatting()
    );
}

fn seed_clean_odt_file(odt_path: &Path) {
    let mut seed = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(
        &mut seed,
        "edit.insertText",
        json!({ "text": "Title line" }),
    )
    .unwrap();
    exec(&mut seed, "edit.selectAll", json!({})).unwrap();
    exec(&mut seed, "text.bold", json!({ "value": true })).unwrap();
    let before_source = seed.lifecycle().source_path.clone();
    let before_fmt = seed.lifecycle().opened_format.clone();
    let exp = exec(
        &mut seed,
        "file.export",
        json!({ "path": odt_path.to_string_lossy(), "format": "odt" }),
    )
    .unwrap();
    assert!(exp.data["bytes"].as_u64().unwrap() > 0);
    assert_eq!(seed.lifecycle().source_path, before_source);
    assert_eq!(seed.lifecycle().opened_format, before_fmt);
    assert!(seed.snapshot().dirty);
}

fn assert_keep_standard_docx_from_odt(session: &mut EditorSession, docx_path: &Path) {
    let out = exec(
        session,
        "file.saveAs",
        json!({ "path": docx_path.to_string_lossy() }),
    )
    .unwrap();
    assert!(!out.snapshot.lossy_source);
    assert!(!out.snapshot.requires_save_as);
    assert!(!out.snapshot.dirty);
    assert_eq!(out.data["syncedFromOdt"], false);
    assert_eq!(out.data["syncedFromMarkdown"], false);
    assert_eq!(out.data["strippedCategories"], json!([]));
    assert_eq!(session.lifecycle().opened_format, FormatId::Docx);

    let bytes = std::fs::read(docx_path).unwrap();
    let zip = rocx_store::read_zip_bounded(&bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(zip.get("word/document.xml").is_some());
    for odf_entry in [
        "mimetype",
        "content.xml",
        "styles.xml",
        "meta.xml",
        "settings.xml",
        "META-INF/manifest.xml",
    ] {
        assert!(
            zip.get(odf_entry).is_none(),
            "Keep-Standard .docx must not contain ODF entry `{odf_entry}`"
        );
    }
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    rocx_store::validate_package_invariants(&pkg).unwrap();
}

fn verify_save_as_odt_from_lossy_docx(dir: &Path) {
    let mut docx_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(
        &mut docx_session,
        "edit.insertText",
        json!({ "text": "Equation doc " }),
    )
    .unwrap();
    exec(
        &mut docx_session,
        "insert.equation",
        json!({ "linearText": "a+b=c" }),
    )
    .unwrap();
    exec(
        &mut docx_session,
        "insert.contentControl",
        json!({ "kind": "plainText", "alias": "Tag", "inline": false }),
    )
    .unwrap();

    let pre_loss = docx_session.inspect_odt_save_loss();
    assert!(pre_loss.has_unsupported_formatting());
    assert!(
        pre_loss
            .categories
            .contains(&crate::OdtLossCategory::MathEquations)
    );
    assert!(
        pre_loss
            .categories
            .contains(&crate::OdtLossCategory::ContentControlsAndForms)
    );

    let converted_odt = dir.join("converted.odt");
    let save_as_odt = exec(
        &mut docx_session,
        "file.saveAs",
        json!({ "path": converted_odt.to_string_lossy() }),
    )
    .unwrap();
    assert!(!save_as_odt.snapshot.requires_save_as);
    assert!(!save_as_odt.snapshot.dirty);
    assert!(!save_as_odt.snapshot.lossy_source);
    assert_eq!(save_as_odt.data["syncedFromOdt"], true);
    assert_eq!(save_as_odt.data["syncedFromMarkdown"], false);
    let stripped = save_as_odt.data["strippedCategories"].as_array().unwrap();
    assert!(stripped.iter().any(|v| v == "mathEquations"));
    assert!(stripped.iter().any(|v| v == "contentControlsAndForms"));
    assert_eq!(
        save_as_odt.snapshot.source_path,
        Some(converted_odt.clone())
    );
    assert_eq!(docx_session.lifecycle().opened_format, FormatId::Odt);
    assert!(
        !docx_session
            .inspect_odt_save_loss()
            .has_unsupported_formatting()
    );
}

fn validate_fs_path_unc_check() -> ControlErrorCode {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(
        &mut session,
        "file.open",
        json!({ "path": r"\\evil-smb\share\x.docx" }),
    )
    .expect_err("UNC rejected")
    .control_error_code()
}

fn build_session_with_body_xml(body_inner: &str, settings_inner: &str) -> EditorSession {
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}"><w:body>{body_inner}</w:body></w:document>"#,
        rocx_store::WML_NS
    );
    let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
    let settings = format!(
        r#"<w:settings xmlns:w="{}">{settings_inner}</w:settings>"#,
        rocx_store::WML_NS
    );
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
}

fn build_session_with_settings(doc_text: &str, settings_inner: &str) -> EditorSession {
    let body_inner = format!(r#"<w:p><w:r><w:t>{doc_text}</w:t></w:r></w:p>"#);
    build_session_with_body_xml(&body_inner, settings_inner)
}

fn write_test_dotx(path: &Path, style_id: &str) {
    let mut tpl_store = rocx_store::TreePackageStore::new(embedded_default_normal_dotx());
    let mut style = StyleDefinition::new(StyleKind::Paragraph, style_id, style_id);
    style.based_on = Some("Normal".to_owned());
    tpl_store
        .apply_style_op(StyleOp::CreateStyle(style))
        .unwrap();
    std::fs::write(path, tpl_store.package().to_bytes().unwrap()).unwrap();
}

#[cfg(windows)]
fn create_dir_link(target_dir: &Path, link_dir: &Path) {
    let status = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &link_dir.to_string_lossy(),
            &target_dir.to_string_lossy(),
        ])
        .output()
        .expect("invoke mklink /J");
    assert!(
        status.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
}

#[cfg(unix)]
fn create_dir_link(target_dir: &Path, link_dir: &Path) {
    std::os::unix::fs::symlink(target_dir, link_dir).expect("create symlink");
}

fn para_text(session: &EditorSession, pid: rocx_contracts::NodeId) -> String {
    let elem = rocx_store::ops::find_element_in_part(session.package().main_part(), pid).unwrap();
    project_final_paragraph_text(elem)
}

fn assert_protected_clipboard_search(mut session: EditorSession, expected_reason: &'static str) {
    let p0 = session.store().body().index().paragraphs()[0];
    let part = session.package().main_part_id().clone();
    let len16 = u32::try_from(para_text(&session, p0).encode_utf16().count()).unwrap();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: part,
                    paragraph_id: p0,
                    utf16_offset: len16,
                },
            )
            .unwrap(),
        )
        .unwrap();
    for mut_cmd in ["edit.cut", "edit.paste", "doc.replace", "doc.replaceAll"] {
        assert_eq!(
            session.can_execute(&cmd(mut_cmd)).reason_key,
            Some(expected_reason)
        );
    }
    assert!(session.can_execute(&cmd("edit.copy")).enabled);
    assert!(session.can_execute(&cmd("doc.find")).enabled);
    assert!(session.can_execute(&cmd("doc.wordCount")).enabled);
    assert!(exec(&mut session, "edit.copy", json!({})).is_ok());
    assert!(exec(&mut session, "doc.find", json!({ "query": "a" })).is_ok());
    assert!(exec(&mut session, "doc.wordCount", json!({})).is_ok());
}

fn m15_assert_shell_view_commands(session: &mut EditorSession) {
    assert_eq!(session.ui_scale().factor(), 1.0);
    let scale_out = exec(session, "view.setUiScale", json!({ "scale": 1.25 })).unwrap();
    assert!(scale_out.changed);
    assert_eq!(session.ui_scale().factor(), 1.25);
    assert_eq!(scale_out.snapshot.ui_scale.factor(), 1.25);
    for bad_scale in [json!({ "scale": 0.5 }), json!({ "scale": 3.0 }), json!({})] {
        assert_eq!(
            exec(session, "view.setUiScale", bad_scale)
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::BadRequest
        );
    }

    assert!(!session.show_style_spotlight());
    let spot_out = exec(session, "view.toggleStyleSpotlight", json!({})).unwrap();
    assert!(spot_out.changed);
    assert!(session.show_style_spotlight());
    assert!(spot_out.snapshot.show_style_spotlight);

    assert!(!session.ribbon_collapsed());
    let rib_out = exec(session, "view.toggleRibbonCollapsed", json!({})).unwrap();
    assert!(rib_out.changed);
    assert!(session.ribbon_collapsed());
    assert!(rib_out.snapshot.ribbon_collapsed);
}

fn m15_assert_core_properties_commands(session: &mut EditorSession) {
    let initial_props = exec(session, "doc.getProperties", json!({})).unwrap();
    assert!(!initial_props.changed);
    assert!(initial_props.data["core"]["title"].is_null());

    let set_props = exec(
        session,
        "doc.setProperties",
        json!({
            "title": "Design Spec",
            "creator": "Ada Lovelace",
            "keywords": "rust, ooxml"
        }),
    )
    .unwrap();
    assert!(set_props.changed);
    assert_eq!(set_props.data["core"]["title"], "Design Spec");
    assert_eq!(set_props.data["core"]["creator"], "Ada Lovelace");

    let read_back = exec(session, "doc.getProperties", json!({})).unwrap();
    assert_eq!(read_back.data["core"]["title"], "Design Spec");
    assert_eq!(read_back.data["core"]["keywords"], "rust, ooxml");

    for bad in [
        json!({ "title": "Bad\u{0000}Title" }),
        json!({ "description": "x".repeat(4097) }),
        json!({}),
    ] {
        assert!(exec(session, "doc.setProperties", bad).is_err());
    }

    exec(session, "edit.undo", json!({})).unwrap();
    let after_undo_props = exec(session, "doc.getProperties", json!({})).unwrap();
    assert!(after_undo_props.data["core"]["title"].is_null());
    exec(session, "edit.redo", json!({})).unwrap();
    let after_redo_props = exec(session, "doc.getProperties", json!({})).unwrap();
    assert_eq!(after_redo_props.data["core"]["title"], "Design Spec");
}

fn m15_assert_symbol_and_doc_language(session: &mut EditorSession) {
    exec(session, "edit.insertText", json!({ "text": "Alpha" })).unwrap();
    exec(session, "edit.splitParagraph", json!({})).unwrap();
    exec(session, "edit.insertText", json!({ "text": "Beta" })).unwrap();

    let sym_out = exec(session, "insert.symbol", json!({ "symbol": "§" })).unwrap();
    assert!(sym_out.changed);
    let text_with_sym = exec(session, "doc.getText", json!({})).unwrap();
    assert!(
        text_with_sym.data["text"]
            .as_str()
            .unwrap()
            .contains("Beta§")
    );
    assert!(exec(session, "insert.symbol", json!({ "symbol": "\u{0000}" })).is_err());

    exec(session, "edit.undo", json!({})).unwrap();
    let text_no_sym = exec(session, "doc.getText", json!({})).unwrap();
    assert!(!text_no_sym.data["text"].as_str().unwrap().contains('§'));
    exec(session, "edit.redo", json!({})).unwrap();

    let lang_out = exec(
        session,
        "proof.setRunLanguage",
        json!({ "lang": "fr-FR", "scope": "document" }),
    )
    .unwrap();
    assert!(lang_out.changed);
    assert_eq!(lang_out.data["paragraphsUpdated"], 2);
    let xml_fr =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert_eq!(xml_fr.matches(r#"w:val="fr-FR""#).count(), 2);
    exec(session, "edit.undo", json!({})).unwrap();
    let xml_undone =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert!(!xml_undone.contains("fr-FR"));
    exec(session, "edit.redo", json!({})).unwrap();
    let xml_redone =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert_eq!(xml_redone.matches(r#"w:val="fr-FR""#).count(), 2);
}

fn m15_assert_objects_goto_and_readonly(session: &mut EditorSession) {
    exec(session, "insert.bookmark", json!({ "name": "TargetMark" })).unwrap();
    exec(
        session,
        "table.insert",
        json!({ "rows": 2, "cols": 2, "insertAfter": true }),
    )
    .unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let img_out = exec(
            session,
            "image.insert",
            json!({ "bytesBase64": png_b64, "contentType": "image/png", "name": "DecoImg", "altText": "Spacer" }),
        )
        .unwrap();
    let drawing_id = rocx_contracts::NodeId(img_out.data["drawingId"].as_u64().unwrap());
    exec(
        session,
        "image.altText",
        json!({ "drawingId": drawing_id.0, "decorative": true }),
    )
    .unwrap();

    let objs = exec(session, "doc.listObjects", json!({})).unwrap();
    assert!(!objs.changed);
    assert_eq!(objs.data["counts"]["tables"], 1);
    assert_eq!(objs.data["counts"]["images"], 1);
    assert_eq!(objs.data["counts"]["bookmarks"], 1);
    assert_eq!(objs.data["images"][0]["decorative"], true);

    let p0 = session.store().body().index().paragraphs()[0];
    let goto_bm = exec(
        session,
        "nav.goTo",
        json!({ "kind": "bookmark", "value": "TargetMark" }),
    )
    .unwrap();
    assert!(!goto_bm.changed);
    let goto_p1 = exec(session, "nav.goTo", json!({ "kind": "page", "value": 1 })).unwrap();
    assert_eq!(goto_p1.data["paragraphId"], p0.0);
    assert!(exec(session, "nav.goTo", json!({ "kind": "page", "value": 999 })).is_err());

    exec(
        session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    for (id, payload) in [
        ("doc.setProperties", json!({ "title": "Blocked" })),
        ("insert.symbol", json!({ "symbol": "©" })),
        (
            "proof.setRunLanguage",
            json!({ "lang": "de-DE", "scope": "document" }),
        ),
        (
            "image.altText",
            json!({ "drawingId": drawing_id.0, "decorative": false }),
        ),
    ] {
        let err = exec(session, id, payload).expect_err("ReadOnly protection must reject mutation");
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    }
}

mod editing_formatting_table;
mod formatting_d8_props;
mod inline_drawing_note;
mod zoom_bounds_allow;
