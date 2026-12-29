use std::collections::BTreeSet;

use rocx_contracts::{
    AuthorIdentity, CommandId, ControlErrorCode, MarkupFilter, MarkupViewMode, NodeId,
    ResourceLimits, RevisionChangeId,
};
use rocx_layout::CaretPosition;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, StoryScope, WML_NS, ops::find_element_in_part, project_final_paragraph_text,
    serialize_ooxml_part, write_zip_deterministic,
};
use serde_json::{Value, json};

use crate::commands::{CommandOutcome, CommandRequest};
use crate::error::CommandError;
use crate::selection::DocumentSelection;
use crate::session::{EditorSession, SessionConfig};

fn cmd(id: &str) -> CommandId {
    CommandId::new(id).expect("valid CommandId")
}

fn exec(
    session: &mut EditorSession,
    id: &str,
    params: Value,
) -> Result<CommandOutcome, CommandError> {
    session.execute_command(CommandRequest::new(cmd(id), params))
}

fn build_pkg(body_xml: &str, settings_xml: &str) -> OoxmlPackage {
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
    let styles = format!(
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
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("parse pkg")
        .0
}

fn assert_review_toggles_and_modes(session: &mut EditorSession) {
    assert!(!session.snapshot().track_revisions);
    let tc1 = exec(session, "review.toggleTrackChanges", json!({})).expect("toggle on");
    assert!(tc1.changed);
    assert!(session.snapshot().track_revisions);
    let tc2 = exec(
        session,
        "review.toggleTrackChanges",
        json!({ "enabled": false }),
    )
    .expect("toggle off");
    assert!(tc2.changed);
    assert!(!session.snapshot().track_revisions);

    exec(
        session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("set allMarkup");
    assert_eq!(session.markup_mode(), MarkupViewMode::AllMarkup);
    assert!(
        exec(
            session,
            "review.setMarkupMode",
            json!({ "mode": "invalidMode" })
        )
        .is_err()
    );

    let pane_on = exec(session, "review.toggleReviewingPane", json!({})).expect("pane on");
    assert!(pane_on.snapshot.reviewing_pane_open);
    let pane_off = exec(
        session,
        "review.toggleReviewingPane",
        json!({ "open": false }),
    )
    .expect("pane off");
    assert!(!pane_off.snapshot.reviewing_pane_open);
}

fn assert_review_list_and_navigation(session: &mut EditorSession, paras: &[NodeId]) -> (u64, u64) {
    let list = exec(session, "review.listChanges", json!({})).expect("listChanges");
    let changes = list.data["changes"].as_array().expect("changes array");
    assert_eq!(changes.len(), 3);
    assert_eq!(list.data["reviewers"], json!(["Alice", "Bob"]));
    assert!(list.data["authorColors"]["Alice"].is_number());
    assert!(list.data["authorColors"]["Bob"].is_number());
    let g0 = changes[0]["groupId"].as_u64().expect("g0");
    let g1 = changes[1]["groupId"].as_u64().expect("g1");

    let n1 = exec(session, "review.nextChange", json!({})).expect("next 1");
    assert_eq!(n1.snapshot.active_change_id.map(|id| id.0), Some(g0));
    assert_eq!(n1.snapshot.selection.focus().paragraph_id, paras[0]);

    let n2 = exec(session, "review.nextChange", json!({})).expect("next 2");
    assert_eq!(n2.snapshot.active_change_id.map(|id| id.0), Some(g1));
    assert_eq!(n2.snapshot.selection.focus().paragraph_id, paras[1]);

    let p_back = exec(session, "review.prevChange", json!({})).expect("prev");
    assert_eq!(p_back.snapshot.active_change_id.map(|id| id.0), Some(g0));
    assert_eq!(p_back.snapshot.selection.focus().paragraph_id, paras[0]);
    (g0, g1)
}

fn assert_review_filter_refusals(session: &mut EditorSession, g1: u64) {
    exec(
        session,
        "review.setMarkupFilter",
        json!({ "hiddenAuthors": ["Bob"] }),
    )
    .expect("hide Bob");
    assert_eq!(
        session.markup_filter(),
        &MarkupFilter {
            hidden_authors: BTreeSet::from(["Bob".to_owned()]),
            ..MarkupFilter::default()
        }
    );
    let inc_single = exec(session, "review.acceptChange", json!({ "groupId": g1 }))
        .expect_err("incomplete group must refuse");
    assert_eq!(
        inc_single.disabled_reason_key(),
        Some("review.refusedIncompleteGroup")
    );
    let inc_all = exec(session, "review.acceptAll", json!({}))
        .expect_err("acceptAll with partial group must refuse");
    assert_eq!(
        inc_all.disabled_reason_key(),
        Some("review.refusedIncompleteGroup")
    );
    exec(
        session,
        "review.setMarkupFilter",
        json!({ "hiddenAuthors": [] }),
    )
    .expect("clear filter");
}

fn assert_review_accept_reject_and_undo(
    session: &mut EditorSession,
    paras: &[NodeId],
    _g0: u64,
    g1: u64,
) {
    let acc_next = exec(session, "review.acceptAndNext", json!({})).expect("acceptAndNext");
    assert!(acc_next.changed);
    assert_eq!(acc_next.snapshot.active_change_id.map(|id| id.0), Some(g1));
    assert_eq!(acc_next.snapshot.selection.focus().paragraph_id, paras[1]);
    let p0_elem = find_element_in_part(session.package().main_part(), paras[0]).unwrap();
    assert_eq!(project_final_paragraph_text(p0_elem), "Hello world");
    assert!(
        !String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap()
            .contains("<w:ins")
    );

    let rej_all = exec(session, "review.rejectAll", json!({})).expect("rejectAll");
    assert!(rej_all.changed);
    assert_eq!(rej_all.snapshot.active_change_id, None);
    let list_empty = exec(session, "review.listChanges", json!({})).expect("list after");
    assert_eq!(list_empty.data["changes"].as_array().unwrap().len(), 0);
    assert!(session.undo().is_some());
    let list_restored = exec(session, "review.listChanges", json!({})).expect("list after undo");
    assert_eq!(list_restored.data["changes"].as_array().unwrap().len(), 2);
}

fn assert_review_tracked_changes_protection() {
    let mut tc_prot = EditorSession::from_package(
            build_pkg(
                r#"<w:p><w:ins w:id="1" w:author="Alice"><w:r><w:t>Locked</w:t></w:r></w:ins></w:p>"#,
                r#"<w:trackRevisions/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
            ),
            None,
            SessionConfig::default(),
        )
        .expect("tc session");
    assert_eq!(
        tc_prot
            .can_execute(&cmd("review.toggleTrackChanges"))
            .reason_key,
        Some("disabledReason.trackedOnly")
    );
    assert_eq!(
        tc_prot.can_execute(&cmd("review.acceptAll")).reason_key,
        Some("disabledReason.trackedOnly")
    );
    let err_disable = exec(
        &mut tc_prot,
        "review.toggleTrackChanges",
        json!({ "enabled": false }),
    )
    .expect_err("cannot disable tracking under TrackedChanges protection");
    assert_eq!(
        err_disable.disabled_reason_key(),
        Some("disabledReason.trackedOnly")
    );
    let err_accept = exec(&mut tc_prot, "review.acceptAll", json!({}))
        .expect_err("cannot acceptAll under TrackedChanges protection");
    assert_eq!(err_accept.control_error_code(), ControlErrorCode::Rejected);
    assert_eq!(
        err_accept.disabled_reason_key(),
        Some("disabledReason.trackedOnly")
    );
}

fn seed_two_comments_and_reply(session: &mut EditorSession, paras: &[NodeId]) -> (String, String) {
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 5,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let c1_out = exec(session, "comment.create", json!({ "text": "Root 1" }))
        .expect("create c1 under Comments protection");
    let c1_id = c1_out.data["commentId"].as_str().unwrap().to_owned();

    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: paras[1],
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let c2_out = exec(session, "comment.create", json!({ "text": "Root 2" })).expect("c2");
    let c2_id = c2_out.data["commentId"].as_str().unwrap().to_owned();

    let r_out = exec(
        session,
        "comment.reply",
        json!({ "parentCommentId": c1_id, "text": "Reply 1" }),
    )
    .expect("reply");
    assert!(r_out.changed);
    (c1_id, c2_id)
}

fn assert_comment_edit_resolve_and_reopen(session: &mut EditorSession, c1_id: &str) {
    exec(
        session,
        "comment.edit",
        json!({ "commentId": c1_id, "text": "Edited root 1" }),
    )
    .expect("edit");
    exec(session, "comment.resolve", json!({ "commentId": c1_id })).expect("resolve");
    let listed_resolved = exec(session, "comment.listThreads", json!({})).expect("listThreads");
    let threads_res = listed_resolved.data["threads"].as_array().unwrap();
    assert_eq!(threads_res.len(), 2);
    assert_eq!(threads_res[0]["root"]["text"], "Edited root 1");
    assert_eq!(threads_res[0]["replies"].as_array().unwrap().len(), 1);
    assert_eq!(threads_res[0]["done"], true);
    assert_eq!(threads_res[0]["anchorPage"], 0);
    assert!(threads_res[0]["anchorYPt"].is_number());
    assert_eq!(threads_res[1]["anchorPage"], 0);
    assert!(threads_res[1]["anchorYPt"].is_number());

    exec(session, "comment.reopen", json!({ "commentId": c1_id })).expect("reopen");
    let pane = exec(session, "comment.togglePane", json!({})).expect("toggle pane");
    assert!(pane.snapshot.comments_pane_open);
}

fn assert_comment_navigation_and_delete(
    session: &mut EditorSession,
    paras: &[NodeId],
    c1_id: &str,
    c2_id: &str,
) {
    let nav_1 = exec(session, "comment.next", json!({})).expect("next 1");
    assert_eq!(nav_1.snapshot.active_comment_id.as_deref(), Some(c2_id));
    assert_eq!(nav_1.snapshot.selection.focus().paragraph_id, paras[1]);

    let nav_2 = exec(session, "comment.next", json!({})).expect("next 2");
    assert_eq!(nav_2.snapshot.active_comment_id.as_deref(), Some(c1_id));
    assert_eq!(nav_2.snapshot.selection.focus().paragraph_id, paras[0]);

    let nav_prev = exec(session, "comment.prev", json!({})).expect("prev");
    assert_eq!(nav_prev.snapshot.active_comment_id.as_deref(), Some(c2_id));
    assert_eq!(nav_prev.snapshot.selection.focus().paragraph_id, paras[1]);

    let nav_prev_back = exec(session, "comment.prev", json!({})).expect("prev back");
    assert_eq!(
        nav_prev_back.snapshot.active_comment_id.as_deref(),
        Some(c1_id)
    );
    assert_eq!(
        nav_prev_back.snapshot.selection.focus().paragraph_id,
        paras[0]
    );

    let del = exec(session, "comment.delete", json!({ "commentId": c1_id })).expect("delete");
    assert!(del.changed);
    assert_eq!(del.snapshot.active_comment_id, None);
    let after_del = exec(session, "comment.listThreads", json!({})).expect("list after");
    assert_eq!(after_del.data["threads"].as_array().unwrap().len(), 1);
}

fn assert_comment_readonly_and_forms_protection() {
    let ro_pkg = build_pkg(
        "<w:p><w:r><w:t>ReadOnly</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
    );
    let mut ro_session =
        EditorSession::from_package(ro_pkg, None, SessionConfig::default()).expect("ro");
    assert_eq!(
        ro_session.can_execute(&cmd("comment.create")).reason_key,
        Some("disabledReason.viewing")
    );
    let err_ro = exec(
        &mut ro_session,
        "comment.create",
        json!({ "text": "Blocked" }),
    )
    .expect_err("ReadOnly must block comment.create");
    assert_eq!(err_ro.disabled_reason_key(), Some("disabledReason.viewing"));
    assert_eq!(
        ro_session.can_execute(&cmd("comment.next")).reason_key,
        Some("disabledReason.noComments")
    );

    let forms_pkg = build_pkg(
        r#"<w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>LockedSec</w:t></w:r></w:p>
               <w:p><w:r><w:t>OpenSec</w:t></w:r></w:p>
               <w:sectPr><w:formProt w:val="0"/></w:sectPr>"#,
        r#"<w:documentProtection w:edit="forms" w:enforcement="1"/>"#,
    );
    let mut forms_session =
        EditorSession::from_package(forms_pkg, None, SessionConfig::default()).expect("forms");
    let forms_paras = forms_session.store().body().index().paragraphs().to_vec();
    let forms_part = forms_session.package().main_part_id().clone();
    assert_eq!(
        forms_session.can_execute(&cmd("comment.create")).reason_key,
        Some("disabledReason.viewing")
    );
    forms_session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: forms_part,
                paragraph_id: forms_paras[1],
                utf16_offset: 0,
            },
        ))
        .unwrap();
    assert!(forms_session.can_execute(&cmd("comment.create")).enabled);
}

fn collect_comment_span_text(para: &rocx_store::OoxmlElement, comment_id: &str) -> String {
    fn walk(
        elem: &rocx_store::OoxmlElement,
        comment_id: &str,
        inside: &mut bool,
        out: &mut String,
    ) {
        if elem.kind == rocx_store::NodeKind::CommentRangeStart
            && elem.wml_attr("id") == Some(comment_id)
        {
            *inside = true;
            return;
        }
        if elem.kind == rocx_store::NodeKind::CommentRangeEnd
            && elem.wml_attr("id") == Some(comment_id)
        {
            *inside = false;
            return;
        }
        for child in &elem.children {
            if let Some(text) = child.as_text() {
                if *inside {
                    out.push_str(&text.value);
                }
            } else if let Some(ce) = child.as_element() {
                walk(ce, comment_id, inside, out);
            }
        }
    }
    let mut inside = false;
    let mut out = String::new();
    walk(para, comment_id, &mut inside, &mut out);
    out
}

struct M20TempDir(std::path::PathBuf);

impl M20TempDir {
    fn new(prefix: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rocx_m20_review_{prefix}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create M20 temp dir");
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for M20TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn collect_text_chars(elem: &rocx_store::OoxmlElement) -> usize {
    let mut total = 0usize;
    for child in &elem.children {
        match child {
            rocx_store::OoxmlNode::Text(t) => {
                total += t.value.chars().filter(|c| !c.is_whitespace()).count();
            }
            rocx_store::OoxmlNode::Element(ce) => {
                total += collect_text_chars(ce);
            }
        }
    }
    total
}

fn write_docx(path: &std::path::Path, pkg: &OoxmlPackage) {
    let bytes = pkg.to_bytes().expect("serialize docx");
    std::fs::write(path, bytes).expect("write docx");
}

#[test]
fn metadata_only_copy_retains_deletions_and_comments_after_reopening() {
    let body = r#"<w:p><w:r><w:t>Keep</w:t></w:r><w:del w:id="7" w:author="Alex" w:date="2025-01-01T00:00:00Z"><w:r><w:delText>Pending</w:delText></w:r></w:del></w:p>"#;
    let mut session =
        EditorSession::from_package(build_pkg(body, ""), None, SessionConfig::default()).unwrap();
    exec(&mut session, "doc.setProperties", json!({"creator":"Pat"})).unwrap();
    exec(&mut session, "comment.create", json!({"text":"First note"})).unwrap();
    let rev = session.store().revision();
    let before = session.audit_privacy_metadata();
    assert_eq!(before.revision_count, 1);
    let copy = std::env::temp_dir().join(format!(
        "rocx-metadata-only-{}.docx",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let options = rocx_contracts::PrivacyScrubOptions {
        strip_core_properties: true,
        strip_comments: false,
        accept_and_strip_revisions: false,
        ..Default::default()
    };
    session.export_clean_copy(&copy, &options).unwrap();
    assert_eq!(session.store().revision(), rev);
    assert_eq!(session.audit_privacy_metadata(), before);
    let mut reopened = EditorSession::new_blank(SessionConfig::default()).unwrap();
    reopened.open_file(&copy).unwrap();
    let audit = reopened.audit_privacy_metadata();
    assert_eq!(audit.comment_count, 1);
    assert_eq!(audit.revision_count, 1);
    assert_ne!(audit.author.as_deref(), Some("Pat"));
    std::fs::remove_file(copy).unwrap();
}

fn assert_privacy_scrub_and_undo_round_trip() {
    let body = r#"<w:p w:rsidR="00AA11BB"><w:r><w:t>Confidential body</w:t></w:r></w:p>"#;
    let pkg = build_pkg(body, "");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session from pkg");

    exec(
        &mut session,
        "doc.setProperties",
        json!({ "creator": "SecretAuthor", "lastModifiedBy": "SecretEditor" }),
    )
    .expect("set core props");
    exec(
        &mut session,
        "comment.create",
        json!({ "text": "Internal review comment" }),
    )
    .expect("create comment");

    let audit_before = exec(&mut session, "privacy.auditMetadata", json!({}))
        .expect("privacy.auditMetadata before scrub");
    assert_eq!(audit_before.data["hasFindings"], json!(true));
    assert_eq!(audit_before.data["author"], json!("SecretAuthor"));
    assert_eq!(audit_before.data["commentCount"], json!(1));
    assert!(
        audit_before.data["rsidCount"].as_u64().unwrap_or(0) >= 1,
        "expected rsidCount >= 1"
    );

    let scrub = exec(
        &mut session,
        "privacy.stripMetadata",
        json!({
            "stripCoreProperties": true,
            "stripAppProperties": true,
            "stripCustomProperties": true,
            "stripComments": true,
            "acceptAndStripRevisions": true,
            "stripRsids": true,
            "stripPrinterAndAuthorSettings": true,
            "stripImageMetadata": true
        }),
    )
    .expect("privacy.stripMetadata");
    assert!(scrub.changed);
    assert!(scrub.data["clearedCoreFields"].as_u64().unwrap_or(0) >= 2);
    assert_eq!(scrub.data["removedComments"], json!(1));
    assert!(scrub.data["strippedRsids"].as_u64().unwrap_or(0) >= 1);

    let audit_after = exec(&mut session, "privacy.auditMetadata", json!({}))
        .expect("privacy.auditMetadata after scrub");
    assert_eq!(audit_after.data["hasFindings"], json!(false));
    assert_eq!(audit_after.data["commentCount"], json!(0));
    assert_eq!(audit_after.data["rsidCount"], json!(0));

    assert!(session.undo().is_some(), "undo must revert privacy scrub");
    let audit_undone = exec(&mut session, "privacy.auditMetadata", json!({}))
        .expect("privacy.auditMetadata after undo");
    assert_eq!(audit_undone.data["hasFindings"], json!(true));
    assert_eq!(audit_undone.data["author"], json!("SecretAuthor"));
    assert_eq!(audit_undone.data["commentCount"], json!(1));
}

#[test]
fn privacy_strip_metadata_preserves_accessibility_properties_when_requested() {
    use rocx_store::{
        CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_DOCUMENT_MAIN, CP_NS, DC_NS,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_CORE_PROPERTIES, REL_TYPE_OFFICE_DOCUMENT,
        WML_NS, read_core_language, read_core_properties, write_zip_deterministic,
    };

    let make_session = || {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>
            </Relationships>"#
        );
        let core = format!(
            r#"<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}">
                <dc:title>Accessibility Report</dc:title>
                <dc:language>en-US</dc:language>
                <dc:creator>SecretAuthor</dc:creator>
            </cp:coreProperties>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p w:rsidR="00AA11BB"><w:r><w:t>Body</w:t></w:r></w:p></w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("docProps/core.xml".to_owned(), core.as_bytes()),
        ])
        .expect("zip");
        let (pkg, _) =
            rocx_store::OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
                .expect("open pkg");
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session")
    };

    for params in [
        json!({ "all": true, "preserveAccessibilityProperties": true }),
        json!({ "preserveAccessibilityProperties": true }),
    ] {
        let mut session = make_session();
        exec(&mut session, "comment.create", json!({ "text": "Review" })).expect("create comment");
        let scrub = exec(&mut session, "privacy.stripMetadata", params).expect("strip metadata");
        assert!(scrub.changed);
        assert_eq!(scrub.data["clearedCoreFields"], json!(1));
        assert_eq!(scrub.data["removedComments"], json!(1));
        assert!(scrub.data["strippedRsids"].as_u64().unwrap_or(0) >= 1);
        assert_eq!(
            read_core_properties(session.package()).title.as_deref(),
            Some("Accessibility Report")
        );
        assert_eq!(
            read_core_language(session.package()).as_deref(),
            Some("en-US")
        );
        assert!(read_core_properties(session.package()).creator.is_none());
        assert!(!rocx_store::core_part_has_privacy_metadata(
            session.package()
        ));
    }
}

fn assert_redaction_and_flattened_pdf_round_trip(write_dir: &std::path::Path) {
    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: crate::PathSandbox::confined(Vec::new(), vec![write_dir.to_path_buf()]),
        ..SessionConfig::default()
    })
    .expect("blank session");
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Account SSN 123-45-6789 stays secret." }),
    )
    .expect("insert secret text");
    let para_id = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    let sel = DocumentSelection::new(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: para_id,
            utf16_offset: 0,
        },
        CaretPosition {
            part_id,
            paragraph_id: para_id,
            utf16_offset: 7,
        },
    )
    .expect("selection");
    session.set_selection(sel).expect("set selection");

    let add_sel = exec(
        &mut session,
        "redact.addSelection",
        json!({ "style": "black", "label": "PII" }),
    )
    .expect("redact.addSelection");
    assert!(add_sel.changed);
    let found = exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "123-45-6789", "matchCase": true, "wholeWord": false, "style": "black" }),
    )
    .expect("redact.findAndMark");
    assert_eq!(found.data["addedCount"], json!(1));
    assert_eq!(session.redaction_marks().len(), 2);

    let listed = exec(&mut session, "redact.listMarks", json!({})).expect("redact.listMarks");
    assert_eq!(listed.data["count"], json!(2));

    let pdf_path = write_dir.join("redacted.pdf");
    let exported = exec(
        &mut session,
        "redact.exportFlattenedPdf",
        json!({
            "outputPath": pdf_path.to_string_lossy(),
            "dpi": 150,
            "style": "black",
            "stripAllMetadata": true
        }),
    )
    .expect("redact.exportFlattenedPdf");
    assert!(exported.data["bytes"].as_u64().unwrap_or(0) > 0);

    let pdf_bytes = std::fs::read(&pdf_path).expect("read redacted pdf");
    assert!(pdf_bytes.starts_with(b"%PDF-1."));
    for forbidden in [
        b"/StructTreeRoot".as_slice(),
        b"/Outlines".as_slice(),
        b"/Annots".as_slice(),
        b"/Font".as_slice(),
        b"/Info".as_slice(),
        b"/Metadata".as_slice(),
        b"123-45-6789".as_slice(),
    ] {
        assert!(
            !contains_subslice(&pdf_bytes, forbidden),
            "redacted flattened PDF leaked {:?}",
            String::from_utf8_lossy(forbidden)
        );
    }
    let imported = rocx_io::DocumentImporter::import(
        &rocx_io::PdfImporter,
        &pdf_bytes,
        &rocx_io::ImportOptions::default(),
    )
    .expect("PdfImporter parses flattened PDF");
    assert_eq!(collect_text_chars(&imported.package.main_part().root), 0);

    let applied =
        exec(&mut session, "redact.applyToDocument", json!({})).expect("redact.applyToDocument");
    assert!(applied.changed);
    let p_after = find_element_in_part(session.package().main_part(), para_id).expect("para");
    let text_after = project_final_paragraph_text(p_after);
    assert!(text_after.contains("[REDACTED]"));
    assert!(!text_after.contains("123-45-6789"));
    assert!(session.undo().is_some(), "undo must restore redacted text");
    let p_undone = find_element_in_part(session.package().main_part(), para_id).expect("para");
    assert!(project_final_paragraph_text(p_undone).contains("123-45-6789"));

    let cleared = exec(&mut session, "redact.clearMarks", json!({})).expect("clearMarks");
    assert!(cleared.changed);
    assert!(session.redaction_marks().is_empty());
}

fn assert_merge3way_and_codecs_round_trip(read_dir: &std::path::Path, write_dir: &std::path::Path) {
    let base_pkg = build_pkg("<w:p><w:r><w:t>Alpha</w:t></w:r></w:p>", "");
    let ours_pkg = build_pkg(
        "<w:p><w:r><w:t>Alpha</w:t></w:r></w:p><w:p><w:r><w:t>Ours addition</w:t></w:r></w:p>",
        "",
    );
    let theirs_pkg = build_pkg(
        "<w:p><w:r><w:t>Alpha</w:t></w:r></w:p><w:p><w:r><w:t>Theirs addition</w:t></w:r></w:p>",
        "",
    );
    let base_path = read_dir.join("base.docx");
    let ours_path = read_dir.join("ours.docx");
    let theirs_path = read_dir.join("theirs.docx");
    let merged_path = write_dir.join("merged.docx");
    write_docx(&base_path, &base_pkg);
    write_docx(&ours_path, &ours_pkg);
    write_docx(&theirs_path, &theirs_pkg);

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: crate::PathSandbox::confined(
            vec![read_dir.to_path_buf(), write_dir.to_path_buf()],
            vec![write_dir.to_path_buf()],
        ),
        ..SessionConfig::default()
    })
    .expect("sandboxed session");
    let merged = exec(
        &mut session,
        "compare.merge3Way",
        json!({
            "basePath": base_path.to_string_lossy(),
            "oursPath": ours_path.to_string_lossy(),
            "theirsPath": theirs_path.to_string_lossy(),
            "outputPath": merged_path.to_string_lossy(),
            "conflictPolicy": "keepBothAsTracked",
            "oursAuthor": "Alice",
            "theirsAuthor": "Bob"
        }),
    )
    .expect("compare.merge3Way");
    assert!(merged.data["oursInsertedBlocks"].as_u64().unwrap_or(0) >= 1);
    assert!(merged.data["theirsInsertedBlocks"].as_u64().unwrap_or(0) >= 1);
    assert!(merged_path.exists());

    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Codec export sample" }),
    )
    .expect("insert codec text");
    for (ext, fmt) in [
        ("rtf", "rtf"),
        ("txt", "txt"),
        ("html", "html"),
        ("epub", "epub"),
    ] {
        let loss = exec(
            &mut session,
            "file.inspectExportLoss",
            json!({ "format": fmt }),
        )
        .expect("file.inspectExportLoss");
        assert_eq!(loss.data["format"], json!(fmt));
        let out = write_dir.join(format!("doc.{ext}"));
        let exp = exec(
            &mut session,
            "file.export",
            json!({ "path": out.to_string_lossy(), "format": fmt }),
        )
        .expect("file.export");
        assert!(exp.data["bytes"].as_u64().unwrap_or(0) > 0);
        assert!(out.exists());
    }
}

#[test]
fn check_merge_input_validates_missing_corrupt_and_valid_docx_paths() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-check-merge-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
    let session = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();
    assert!(session.check_merge_input("").is_err());
    assert!(
        session
            .check_merge_input(&dir.join("absent.docx").to_string_lossy())
            .is_err()
    );
    let corrupt = dir.join("corrupt.docx");
    std::fs::write(&corrupt, b"not-a-docx-zip").unwrap();
    assert!(
        session
            .check_merge_input(&corrupt.to_string_lossy())
            .is_err()
    );
    let valid = dir.join("valid.docx");
    let pkg = build_pkg(
        r#"<w:p><w:r><w:t>Hello</w:t></w:r></w:p>"#,
        r#"<w:zoom w:percent="100"/>"#,
    );
    std::fs::write(&valid, pkg.to_bytes().unwrap()).unwrap();
    assert!(session.check_merge_input(&valid.to_string_lossy()).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

mod m20_redaction_paragraph;
mod review_commands_navigate;
