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

#[test]
fn review_commands_navigate_accept_reject_and_respect_protection_and_filters() {
    let body = r#"
            <w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t xml:space="preserve">Hello </w:t></w:r></w:ins><w:r><w:t>world</w:t></w:r></w:p>
            <w:p><w:moveFromRangeStart w:id="2" w:name="mv1" w:author="Alice"/><w:moveFrom w:id="3" w:author="Alice"><w:r><w:delText>moved</w:delText></w:r></w:moveFrom><w:moveFromRangeEnd w:id="2"/></w:p>
            <w:p><w:moveToRangeStart w:id="4" w:name="mv1" w:author="Bob"/><w:moveTo w:id="5" w:author="Bob"><w:r><w:t>moved</w:t></w:r></w:moveTo><w:moveToRangeEnd w:id="4"/></w:p>
            <w:p><w:del w:id="6" w:author="Alice" w:date="2026-11-22T10:05:00Z"><w:r><w:delText>obsolete</w:delText></w:r></w:del></w:p>
        "#;
    let mut session = EditorSession::from_package(
        build_pkg(body, ""),
        None,
        SessionConfig {
            author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            ..SessionConfig::default()
        },
    )
    .expect("session");
    let paras = session.store().body().index().paragraphs().to_vec();

    assert_review_toggles_and_modes(&mut session);
    let (g0, g1) = assert_review_list_and_navigation(&mut session, &paras);
    assert_review_filter_refusals(&mut session, g1);
    assert_review_accept_reject_and_undo(&mut session, &paras, g0, g1);
    assert_review_tracked_changes_protection();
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

#[test]
fn comment_commands_crud_navigate_and_honor_comments_protection() {
    let pkg = build_pkg(
        "<w:p><w:r><w:t>Alpha beta</w:t></w:r></w:p><w:p><w:r><w:t>Gamma delta</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
    );
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            markup_mode: MarkupViewMode::AllMarkup,
            ..SessionConfig::default()
        },
    )
    .expect("comments-protected session");

    assert_eq!(
        session.can_execute(&cmd("edit.insertText")).reason_key,
        Some("disabledReason.viewing")
    );
    assert!(session.can_execute(&cmd("comment.create")).enabled);

    let paras = session.store().body().index().paragraphs().to_vec();
    let (c1_id, c2_id) = seed_two_comments_and_reply(&mut session, &paras);
    assert_comment_edit_resolve_and_reopen(&mut session, &c1_id);
    assert_comment_navigation_and_delete(&mut session, &paras, &c1_id, &c2_id);
    assert_comment_readonly_and_forms_protection();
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

#[test]
fn comment_create_excludes_hidden_insertions_in_original_and_all_markup_modes() {
    let pkg = build_pkg(
        r#"<w:p><w:r><w:t xml:space="preserve">Hello </w:t></w:r><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t xml:space="preserve">added </w:t></w:r></w:ins><w:r><w:t>world</w:t></w:r></w:p>
               <w:p><w:r><w:t>Next para</w:t></w:r></w:p>"#,
        "",
    );
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            markup_mode: MarkupViewMode::Original,
            ..SessionConfig::default()
        },
    )
    .expect("session");
    let part_id = session.package().main_part_id().clone();
    let paras = session.store().body().index().paragraphs().to_vec();

    // In Original mode, projected paragraph text is "Hello world"; selecting "world" [6, 11)
    // must anchor over "world" [12, 17) rather than [6, 17) (which includes <w:ins>"added "</w:ins>).
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 6,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 11,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let c_orig = exec(
        &mut session,
        "comment.create",
        json!({ "text": "Orig span" }),
    )
    .expect("create in Original mode");
    let c_orig_id = c_orig.data["commentId"].as_str().unwrap().to_owned();
    let p0_orig = find_element_in_part(session.package().main_part(), paras[0]).unwrap();
    assert_eq!(collect_comment_span_text(p0_orig, &c_orig_id), "world");

    // Cross-paragraph selection starting at "world" in Original mode must also skip hidden <w:ins>.
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 6,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[1],
                    utf16_offset: 4,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let c_cross = exec(
        &mut session,
        "comment.create",
        json!({ "text": "Cross span" }),
    )
    .expect("create cross-paragraph in Original mode");
    let c_cross_id = c_cross.data["commentId"].as_str().unwrap().to_owned();
    let p0_cross = find_element_in_part(session.package().main_part(), paras[0]).unwrap();
    assert_eq!(collect_comment_span_text(p0_cross, &c_cross_id), "world");

    // In AllMarkup mode, "world" is at [12, 17) and also anchors exclusively over "world".
    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("switch to AllMarkup");
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 12,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: paras[0],
                    utf16_offset: 17,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let c_all = exec(
        &mut session,
        "comment.create",
        json!({ "text": "All span" }),
    )
    .expect("create in AllMarkup mode");
    let c_all_id = c_all.data["commentId"].as_str().unwrap().to_owned();
    let p0_all = find_element_in_part(session.package().main_part(), paras[0]).unwrap();
    assert_eq!(collect_comment_span_text(p0_all, &c_all_id), "world");
}

#[test]
fn review_filter_hiding_active_change_clears_and_resolves_next_visible() {
    let body = r#"
            <w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>First</w:t></w:r></w:ins></w:p>
            <w:p><w:ins w:id="2" w:author="Bob" w:date="2026-11-22T10:05:00Z"><w:r><w:t>Second</w:t></w:r></w:ins></w:p>
        "#;
    let mut session =
        EditorSession::from_package(build_pkg(body, ""), None, SessionConfig::default())
            .expect("session");

    let list = exec(&mut session, "review.listChanges", json!({})).expect("list");
    let g_alice = RevisionChangeId(list.data["changes"][0]["groupId"].as_u64().unwrap());
    let g_bob = RevisionChangeId(list.data["changes"][1]["groupId"].as_u64().unwrap());

    let n1 = exec(&mut session, "review.nextChange", json!({})).expect("nextChange");
    assert_eq!(n1.snapshot.active_change_id, Some(g_alice));

    let filtered = exec(
        &mut session,
        "review.setMarkupFilter",
        json!({ "hiddenAuthors": ["Alice"] }),
    )
    .expect("hide Alice");
    assert!(filtered.changed);
    assert_eq!(filtered.snapshot.active_change_id, None);
    assert!(session.can_execute(&cmd("review.acceptAndNext")).enabled);

    let accepted = exec(&mut session, "review.acceptAndNext", json!({}))
        .expect("acceptAndNext skips hidden Alice and resolves Bob");
    assert!(accepted.changed);
    let remaining = exec(&mut session, "review.listChanges", json!({})).expect("list after");
    let rem_arr = remaining.data["changes"].as_array().unwrap();
    assert_eq!(rem_arr.len(), 1);
    assert_eq!(rem_arr[0]["author"], "Alice");

    // Defense in depth: even if active_change_id points to a hidden group, acceptChange skips to visible group.
    let mut s2 = EditorSession::from_package(build_pkg(body, ""), None, SessionConfig::default())
        .expect("s2");
    s2.set_markup_filter(MarkupFilter {
        hidden_authors: BTreeSet::from(["Alice".to_owned()]),
        ..MarkupFilter::default()
    });
    s2.set_active_change_id(Some(g_alice));
    let acc2 = exec(&mut s2, "review.acceptChange", json!({}))
        .expect("acceptChange skips hidden active group and resolves Bob");
    assert!(acc2.changed);
    assert_ne!(g_alice, g_bob);
    let rem2 = exec(&mut s2, "review.listChanges", json!({})).expect("list s2");
    assert_eq!(rem2.data["changes"][0]["author"], "Alice");
}

#[test]
fn comment_resolve_reopen_and_delete_require_comment_id() {
    let mut session = EditorSession::from_package(
        build_pkg("<w:p><w:r><w:t>Hello</w:t></w:r></w:p>", ""),
        None,
        SessionConfig {
            author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            ..SessionConfig::default()
        },
    )
    .expect("session");

    let created =
        exec(&mut session, "comment.create", json!({ "text": "Keep me" })).expect("create comment");
    assert!(session.active_comment_id().is_some());
    assert_eq!(created.data["commentId"], "1");

    for (id, payload) in [
        ("comment.resolve", json!({})),
        ("comment.resolve", json!({ "commentId": null })),
        ("comment.reopen", json!({})),
        ("comment.reopen", json!({ "commentId": null })),
        ("comment.delete", json!({})),
        ("comment.delete", json!({ "commentId": null })),
    ] {
        let err =
            exec(&mut session, id, payload).expect_err("missing/null required commentId must fail");
        assert!(
            matches!(err, CommandError::BadRequest(_)),
            "{id} returned {err:?}"
        );
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }

    let threads = exec(&mut session, "comment.listThreads", json!({})).expect("list");
    assert_eq!(threads.data["threads"].as_array().unwrap().len(), 1);
}

#[test]
fn set_document_protection_applies_and_removes_editing_restrictions() {
    use rocx_store::{DocumentProtectionEdit, StoreRejection, read_document_protection};

    let mut session = EditorSession::from_package(
        build_pkg("<w:p><w:r><w:t>Hello</w:t></w:r></w:p>", ""),
        None,
        SessionConfig::default(),
    )
    .expect("session");

    let prot_res = exec(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforcement": true }),
    )
    .expect("apply readOnly protection");
    assert!(prot_res.changed);
    assert!(
        session
            .can_execute(&cmd("review.setDocumentProtection"))
            .enabled
    );
    assert!(
        session
            .can_execute(&cmd("review.setDocumentProtection"))
            .active
    );
    assert_eq!(
        read_document_protection(session.package()).edit,
        DocumentProtectionEdit::ReadOnly
    );
    assert!(read_document_protection(session.package()).enforced);

    let blocked = exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Blocked" }),
    )
    .expect_err("readOnly must block insertText");
    assert!(matches!(
        blocked,
        CommandError::Rejected(StoreRejection::DocumentProtected)
    ));

    let unprot_res = exec(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "none", "enforcement": false }),
    )
    .expect("remove protection under readOnly");
    assert!(unprot_res.changed);
    assert!(
        !session
            .can_execute(&cmd("review.setDocumentProtection"))
            .active
    );

    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Unlocked " }),
    )
    .expect("insertText succeeds after protection removed");

    // Undo insertText, then undo protection removal -> ReadOnly is active again.
    exec(&mut session, "edit.undo", json!({})).expect("undo insertText");
    exec(&mut session, "edit.undo", json!({})).expect("undo protection removal");
    assert_eq!(
        read_document_protection(session.package()).edit,
        DocumentProtectionEdit::ReadOnly
    );
    assert!(read_document_protection(session.package()).enforced);
    assert!(exec(&mut session, "edit.insertText", json!({ "text": "Nope" })).is_err());

    // Redo protection removal -> unprotected and editable again.
    assert!(session.redo().is_some());
    assert_eq!(
        read_document_protection(session.package()).edit,
        DocumentProtectionEdit::None
    );
    exec(&mut session, "edit.insertText", json!({ "text": "Again" }))
        .expect("insertText succeeds after redo");

    // All other ST_DocProtect modes apply cleanly and remain switchable even while protected.
    for (wire, expected) in [
        ("Comments", DocumentProtectionEdit::Comments),
        ("trackedChanges", DocumentProtectionEdit::TrackedChanges),
        ("Forms", DocumentProtectionEdit::Forms),
    ] {
        exec(
            &mut session,
            "review.setDocumentProtection",
            json!({ "edit": wire, "enforced": true, "formattingRestrictions": true }),
        )
        .expect("switch protection mode");
        let prot = read_document_protection(session.package());
        assert_eq!(prot.edit, expected);
        assert!(prot.enforced);
    }

    // Reject invalid payloads cleanly.
    for bad in [
        json!({ "edit": "bogus" }),
        json!({ "edit": "none", "enforcement": true }),
        json!({ "edit": "readOnly", "enforcement": true, "enforced": false }),
        json!({ "edit": "readOnly", "unknownField": 1 }),
    ] {
        assert!(matches!(
            exec(&mut session, "review.setDocumentProtection", bad).unwrap_err(),
            CommandError::BadRequest(_)
        ));
    }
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
fn m20_privacy_redaction_merge_and_codec_commands_round_trip() {
    let dir = M20TempDir::new("all");
    let read_dir = dir.path().join("read");
    let write_dir = dir.path().join("write");
    std::fs::create_dir_all(&read_dir).expect("create read_dir");
    std::fs::create_dir_all(&write_dir).expect("create write_dir");

    assert_privacy_scrub_and_undo_round_trip();
    assert_redaction_and_flattened_pdf_round_trip(&write_dir);
    assert_merge3way_and_codecs_round_trip(&read_dir, &write_dir);
}

#[test]
fn m20_edge_cases_redaction_limits_apply_and_merge_policies() {
    let dir = M20TempDir::new("edge");
    let allowed_dir = dir.path().join("allowed");
    let outside_dir = dir.path().join("outside");
    std::fs::create_dir_all(&allowed_dir).expect("create allowed");
    std::fs::create_dir_all(&outside_dir).expect("create outside");

    let pkg = build_pkg(
        "<w:p><w:r><w:t>Keep first para</w:t></w:r></w:p><w:p><w:r><w:t>Drop second block</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>SecretCell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>",
        "",
    );
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            sandbox: crate::PathSandbox::confined(
                vec![allowed_dir.clone()],
                vec![allowed_dir.clone()],
            ),
            ..SessionConfig::default()
        },
    )
    .expect("session");

    let paras = session.store().body().index().paragraphs().to_vec();
    let tables = session.store().body().index().tables().to_vec();
    let part_id = session.package().main_part_id().clone();
    assert!(paras.len() >= 2);
    assert_eq!(tables.len(), 1);

    let r1 = exec(
        &mut session,
        "redact.addRect",
        json!({
            "pageIndex": 0,
            "xPt": 72.0,
            "yPt": 72.0,
            "widthPt": 100.0,
            "heightPt": 24.0,
            "style": "white",
            "label": "Logo"
        }),
    )
    .expect("redact.addRect");
    let id1 = r1.data["mark"]["id"].as_u64().expect("id1");
    let removed =
        exec(&mut session, "redact.removeMark", json!({ "id": id1 })).expect("redact.removeMark");
    assert_eq!(removed.data["removed"], json!(true));
    let missing_err =
        exec(&mut session, "redact.removeMark", json!({ "id": id1 })).expect_err("missing mark id");
    assert_eq!(
        missing_err.control_error_code(),
        rocx_contracts::ControlErrorCode::BadRequest
    );

    let r2 = exec(
            &mut session,
            "redact.addRect",
            json!({ "pageIndex": 0, "xPt": 72.0, "yPt": 100.0, "widthPt": 80.0, "heightPt": 16.0, "style": "white" }),
        )
        .expect("second rect");
    let id2 = r2.data["mark"]["id"].as_u64().expect("id2");
    assert!(id2 > id1, "redaction mark IDs must remain monotonic");

    session
        .add_redaction_mark(
            rocx_contracts::RedactionTarget::BlockNode {
                part_id: part_id.clone(),
                node_id: paras[1],
            },
            rocx_contracts::RedactionStyle::Black,
            Some("WholePara".to_owned()),
        )
        .expect("add Paragraph BlockNode mark");
    session
        .add_redaction_mark(
            rocx_contracts::RedactionTarget::BlockNode {
                part_id,
                node_id: tables[0],
            },
            rocx_contracts::RedactionStyle::Black,
            Some("WholeTable".to_owned()),
        )
        .expect("add Table BlockNode mark");

    let bad_dpi_low = session
        .build_flattened_redacted_pdf(&rocx_contracts::RedactionPdfOptions {
            dpi: 71,
            style: rocx_contracts::RedactionStyle::White,
            strip_all_metadata: true,
        })
        .expect_err("dpi 71 must fail");
    assert_eq!(
        bad_dpi_low.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );
    let bad_dpi_high = session
        .build_flattened_redacted_pdf(&rocx_contracts::RedactionPdfOptions {
            dpi: 301,
            style: rocx_contracts::RedactionStyle::Black,
            strip_all_metadata: true,
        })
        .expect_err("dpi 301 must fail");
    assert_eq!(
        bad_dpi_high.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );

    let pdf_min_dpi = session
        .build_flattened_redacted_pdf(&rocx_contracts::RedactionPdfOptions {
            dpi: 72,
            style: rocx_contracts::RedactionStyle::White,
            strip_all_metadata: true,
        })
        .expect("dpi 72 flattened pdf");
    assert!(pdf_min_dpi.starts_with(b"%PDF-1."));

    let applied =
        exec(&mut session, "redact.applyToDocument", json!({})).expect("apply blocks + page rect");
    assert_eq!(applied.data["appliedCount"], json!(2));
    assert_eq!(applied.data["skippedRects"], json!(1));
    let p_after = find_element_in_part(session.package().main_part(), paras[1])
        .expect("redacted para remains");
    assert_eq!(project_final_paragraph_text(p_after), "[REDACTED]");
    assert!(
        find_element_in_part(session.package().main_part(), tables[0]).is_none(),
        "Table BlockNode redaction mark must delete table"
    );

    let escape_pdf = outside_dir.join("escape.pdf");
    let sandbox_err = exec(
        &mut session,
        "redact.exportFlattenedPdf",
        json!({ "outputPath": escape_pdf.to_string_lossy() }),
    )
    .expect_err("sandbox must reject escape PDF path");
    assert_eq!(
        sandbox_err.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );

    exec(&mut session, "redact.clearMarks", json!({})).expect("clear marks");
    let batch: Vec<_> = (0..=crate::MAX_REDACTION_MARKS)
        .map(|i| {
            (
                rocx_contracts::RedactionTarget::PageRect {
                    page_index: 0,
                    x_pt: 1.0 + i as f64,
                    y_pt: 1.0,
                    width_pt: 2.0,
                    height_pt: 2.0,
                },
                rocx_contracts::RedactionStyle::Black,
                None,
            )
        })
        .collect();
    assert!(session.add_redaction_marks_batch(batch).is_err());

    let base_p = allowed_dir.join("base.docx");
    let ours_p = allowed_dir.join("ours.docx");
    let theirs_p = allowed_dir.join("theirs.docx");
    let esc_in = outside_dir.join("esc.docx");
    let esc_out = outside_dir.join("merged.docx");
    write_docx(
        &base_p,
        &build_pkg("<w:p><w:r><w:t>Base</w:t></w:r></w:p>", ""),
    );
    write_docx(
        &ours_p,
        &build_pkg("<w:p><w:r><w:t>Ours</w:t></w:r></w:p>", ""),
    );
    write_docx(
        &theirs_p,
        &build_pkg("<w:p><w:r><w:t>Theirs</w:t></w:r></w:p>", ""),
    );
    write_docx(
        &esc_in,
        &build_pkg("<w:p><w:r><w:t>Esc</w:t></w:r></w:p>", ""),
    );

    for policy in ["preferOurs", "preferTheirs"] {
        let res = exec(
            &mut session,
            "compare.merge3Way",
            json!({
                "basePath": base_p.to_string_lossy(),
                "oursPath": ours_p.to_string_lossy(),
                "theirsPath": theirs_p.to_string_lossy(),
                "conflictPolicy": policy,
                "returnBase64": true,
                "activatePreview": true
            }),
        )
        .expect("merge policy");
        assert!(res.changed);
        assert_eq!(res.data["conflictPolicy"], json!(policy));
        assert!(!res.data["docxBase64"].as_str().unwrap_or("").is_empty());
    }

    let err_in = exec(
        &mut session,
        "compare.merge3Way",
        json!({
            "basePath": esc_in.to_string_lossy(),
            "oursPath": ours_p.to_string_lossy(),
            "theirsPath": theirs_p.to_string_lossy(),
        }),
    )
    .expect_err("escape input rejected");
    assert_eq!(
        err_in.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );

    let err_out = exec(
        &mut session,
        "compare.merge3Way",
        json!({
            "basePath": base_p.to_string_lossy(),
            "oursPath": ours_p.to_string_lossy(),
            "theirsPath": theirs_p.to_string_lossy(),
            "outputPath": esc_out.to_string_lossy(),
        }),
    )
    .expect_err("escape output rejected");
    assert_eq!(
        err_out.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );
}

#[test]
fn m20_redaction_paragraph_range_remaps_across_markup_mode_and_filter_changes() {
    let dir = M20TempDir::new("remap_markup");
    let write_dir = dir.path().join("write");
    std::fs::create_dir_all(&write_dir).expect("create write_dir");

    let pkg = build_pkg(
        r#"<w:p><w:r><w:t xml:space="preserve">Prefix </w:t></w:r><w:del w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">REMOVED_TEXT </w:delText></w:r></w:del><w:r><w:t xml:space="preserve">SSN 123-45-6789 end</w:t></w:r></w:p><w:p><w:del w:id="2" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">OLD </w:delText></w:r></w:del><w:r><w:t>TAIL_SECRET</w:t></w:r></w:p><w:p><w:ins w:id="3" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t xml:space="preserve">ADDED_ONLY </w:t></w:r></w:ins><w:r><w:t>KeepLive</w:t></w:r></w:p>"#,
        "",
    );
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            sandbox: crate::PathSandbox::confined(Vec::new(), vec![write_dir.clone()]),
            ..SessionConfig::default()
        },
    )
    .expect("session");
    let paras = session.store().body().index().paragraphs().to_vec();
    assert_eq!(paras.len(), 3);

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("set allMarkup");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "123-45-6789", "matchCase": true }),
    )
    .expect("mark 123-45-6789");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "REMOVED_TEXT", "matchCase": true }),
    )
    .expect("mark deleted span");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "TAIL_SECRET", "matchCase": true }),
    )
    .expect("mark tail after del");

    assert_eq!(session.redaction_marks().len(), 3);
    assert_eq!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[0],
            utf16_start: 24,
            utf16_end: 35,
        }
    );

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "noMarkup" }),
    )
    .expect("switch to noMarkup");

    assert_eq!(
        session.redaction_marks().len(),
        2,
        "deleted-only span must drop when switching to noMarkup"
    );
    assert_eq!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[0],
            utf16_start: 11,
            utf16_end: 22,
        }
    );
    assert_eq!(
        session.redaction_marks()[1].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[1],
            utf16_start: 0,
            utf16_end: 11,
        }
    );

    let pdf_path = write_dir.join("nomarkup_redacted.pdf");
    exec(
        &mut session,
        "redact.exportFlattenedPdf",
        json!({ "outputPath": pdf_path.to_string_lossy(), "dpi": 100 }),
    )
    .expect("export flattened PDF in noMarkup");
    let pdf_bytes = std::fs::read(&pdf_path).expect("read pdf");
    assert!(pdf_bytes.starts_with(b"%PDF-1."));
    assert!(!contains_subslice(&pdf_bytes, b"123-45-6789"));
    assert!(!contains_subslice(&pdf_bytes, b"TAIL_SECRET"));
    let imported = rocx_io::DocumentImporter::import(
        &rocx_io::PdfImporter,
        &pdf_bytes,
        &rocx_io::ImportOptions::default(),
    )
    .expect("PdfImporter parses flattened PDF");
    assert_eq!(collect_text_chars(&imported.package.main_part().root), 0);

    let boundary_mark_id = session.redaction_marks()[1].id;
    exec(
        &mut session,
        "redact.removeMark",
        json!({ "id": boundary_mark_id }),
    )
    .expect("remove mark sitting directly on <w:del> boundary before untracked store edit");

    let applied = exec(&mut session, "redact.applyToDocument", json!({}))
        .expect("apply remapped redaction in noMarkup");
    assert_eq!(applied.data["appliedCount"], json!(1));
    let p0 = find_element_in_part(session.package().main_part(), paras[0]).expect("p0");
    assert_eq!(
        project_final_paragraph_text(p0),
        "Prefix SSN [REDACTED] end"
    );

    assert!(session.undo().is_some(), "undo redaction");
    exec(&mut session, "redact.clearMarks", json!({})).expect("clear marks");

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("back to allMarkup");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "123-45-6789", "matchCase": true }),
    )
    .expect("mark 123-45-6789 again");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "TAIL_SECRET", "matchCase": true }),
    )
    .expect("mark TAIL_SECRET again");

    exec(
        &mut session,
        "review.setMarkupFilter",
        json!({ "hiddenAuthors": ["Bob"] }),
    )
    .expect("hide Bob");
    assert_eq!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[0],
            utf16_start: 11,
            utf16_end: 22,
        }
    );
    assert_eq!(
        session.redaction_marks()[1].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[1],
            utf16_start: 0,
            utf16_end: 11,
        }
    );

    exec(
        &mut session,
        "review.setMarkupFilter",
        json!({ "hiddenAuthors": [] }),
    )
    .expect("restore Bob");
    assert_eq!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[0],
            utf16_start: 24,
            utf16_end: 35,
        }
    );
    assert_eq!(
        session.redaction_marks()[1].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[1],
            utf16_start: 4,
            utf16_end: 15,
        }
    );

    exec(&mut session, "redact.clearMarks", json!({})).expect("clear marks");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "ADDED_ONLY", "matchCase": true }),
    )
    .expect("mark ins-only span");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "KeepLive", "matchCase": true }),
    )
    .expect("mark live span after ins");
    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "original" }),
    )
    .expect("switch to original");
    assert_eq!(
        session.redaction_marks().len(),
        1,
        "insertion-only span must drop in Original mode"
    );
    assert_eq!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[2],
            utf16_start: 0,
            utf16_end: 8,
        }
    );
}

#[test]
fn m20_redact_apply_to_document_removes_selected_drawing_and_supports_undo_redo() {
    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    let change = session
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: TINY_PNG.to_vec(),
                name: "ConfidentialPic".to_owned(),
                alt_text: None,
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert drawing");
    let drawing_id = *change
        .created_nodes
        .iter()
        .find(|&&id| {
            find_element_in_part(session.package().main_part(), id)
                .is_some_and(|e| e.kind == rocx_store::NodeKind::Drawing)
        })
        .expect("created drawing");
    assert_eq!(session.store().body().index().drawings(), &[drawing_id]);

    let mut sel = DocumentSelection::collapsed(
        rocx_store::StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p0,
            utf16_offset: 0,
        },
    );
    sel.set_selected_drawing(Some(drawing_id));
    session.set_selection(sel).expect("select drawing");

    let marked = exec(
        &mut session,
        "redact.addSelection",
        json!({ "style": "black", "label": "SecretPic" }),
    )
    .expect("redact.addSelection drawing");
    assert!(marked.changed);
    assert_eq!(session.redaction_marks().len(), 1);
    assert_eq!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::BlockNode {
            part_id: part_id.clone(),
            node_id: drawing_id,
        }
    );

    let applied =
        exec(&mut session, "redact.applyToDocument", json!({})).expect("redact.applyToDocument");
    assert!(applied.changed, "drawing redaction must modify document");
    assert_eq!(applied.data["appliedCount"], json!(1));
    assert_eq!(applied.data["skippedNodes"], json!(0));
    assert!(
        find_element_in_part(session.package().main_part(), drawing_id).is_none(),
        "drawing node must be removed from main part"
    );
    assert!(
        session.store().body().index().drawings().is_empty(),
        "drawing index must be updated"
    );
    assert!(
        session.selection().selected_drawing().is_none(),
        "selected_drawing must clear after removal"
    );
    rocx_store::validate_package_invariants(session.package())
        .expect("package invariants remain valid after drawing redaction");

    // Applying again with the stale drawing mark reports it instead of silently succeeding.
    let second = exec(&mut session, "redact.applyToDocument", json!({}))
        .expect("re-apply with stale drawing mark");
    assert!(!second.changed);
    assert_eq!(second.data["appliedCount"], json!(0));
    assert_eq!(second.data["skippedNodes"], json!(1));
    assert_eq!(second.data["unremovableNodes"], json!([drawing_id.0]));

    assert!(session.undo().is_some(), "undo must restore drawing");
    assert!(
        find_element_in_part(session.package().main_part(), drawing_id).is_some(),
        "drawing must be restored on undo"
    );
    rocx_store::validate_package_invariants(session.package())
        .expect("package invariants valid after undo");

    assert!(session.redo().is_some(), "redo must remove drawing again");
    assert!(
        find_element_in_part(session.package().main_part(), drawing_id).is_none(),
        "drawing must be removed again on redo"
    );
    rocx_store::validate_package_invariants(session.package())
        .expect("package invariants valid after redo");
}

#[test]
fn m20_redaction_preserves_deleted_and_inserted_marks_across_view_transitions_and_pdf_export() {
    let dir = M20TempDir::new("preserve_marks");
    let write_dir = dir.path().join("write");
    std::fs::create_dir_all(&write_dir).expect("create write_dir");

    let pkg = build_pkg(
        r#"<w:p><w:r><w:t xml:space="preserve">Prefix </w:t></w:r><w:del w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">DELETED_SECRET </w:delText></w:r></w:del><w:ins w:id="2" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t xml:space="preserve">INSERTED_SECRET </w:t></w:r></w:ins><w:r><w:t>Live</w:t></w:r></w:p>"#,
        "",
    );
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            sandbox: crate::PathSandbox::confined(Vec::new(), vec![write_dir.clone()]),
            ..SessionConfig::default()
        },
    )
    .expect("session");

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("set allMarkup");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "DELETED_SECRET", "matchCase": true }),
    )
    .expect("mark deleted secret");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "INSERTED_SECRET", "matchCase": true }),
    )
    .expect("mark inserted secret");

    assert_eq!(session.redaction_marks().len(), 2);
    let del_mark = session.redaction_marks()[0].clone();
    let ins_mark = session.redaction_marks()[1].clone();

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "noMarkup" }),
    )
    .expect("switch to noMarkup");
    assert_eq!(session.redaction_marks().len(), 1);

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "original" }),
    )
    .expect("switch to original");
    assert!(session.redaction_marks().is_empty());

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("switch back to allMarkup");
    assert_eq!(session.redaction_marks().len(), 2);
    assert_eq!(session.redaction_marks()[0], del_mark);
    assert_eq!(session.redaction_marks()[1], ins_mark);

    exec(
        &mut session,
        "review.setMarkupFilter",
        json!({ "hiddenAuthors": ["Bob"] }),
    )
    .expect("hide Bob");
    assert_eq!(session.redaction_marks().len(), 1);
    exec(
        &mut session,
        "review.setMarkupFilter",
        json!({ "hiddenAuthors": [] }),
    )
    .expect("restore Bob");
    assert_eq!(session.redaction_marks().len(), 2);
    assert_eq!(session.redaction_marks()[0], del_mark);
    assert_eq!(session.redaction_marks()[1], ins_mark);

    let pdf_path = write_dir.join("restored_allmarkup_redacted.pdf");
    exec(
        &mut session,
        "redact.exportFlattenedPdf",
        json!({ "outputPath": pdf_path.to_string_lossy(), "dpi": 100 }),
    )
    .expect("export flattened pdf");
    let pdf_bytes = std::fs::read(&pdf_path).expect("read pdf");
    assert!(pdf_bytes.starts_with(b"%PDF-1."));
    assert!(!contains_subslice(&pdf_bytes, b"DELETED_SECRET"));
    assert!(!contains_subslice(&pdf_bytes, b"INSERTED_SECRET"));
    let imported = rocx_io::DocumentImporter::import(
        &rocx_io::PdfImporter,
        &pdf_bytes,
        &rocx_io::ImportOptions::default(),
    )
    .expect("parse flattened pdf");
    assert_eq!(collect_text_chars(&imported.package.main_part().root), 0);

    // Removing a suspended mark by ID or clearing all marks keeps hidden marks from resurrecting.
    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "noMarkup" }),
    )
    .expect("switch to noMarkup");
    let rm = exec(
        &mut session,
        "redact.removeMark",
        json!({ "id": del_mark.id }),
    )
    .expect("remove suspended mark by id");
    assert_eq!(rm.data["removed"], json!(true));
    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("back to allMarkup after removeMark");
    assert_eq!(session.redaction_marks(), &[ins_mark]);
}

#[test]
fn comment_create_switches_no_markup_to_simple_markup_preserving_explicit_modes() {
    let pkg = build_pkg(r#"<w:p><w:r><w:t>Hello</w:t></w:r></w:p>"#, "");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    assert_eq!(session.markup_mode(), MarkupViewMode::NoMarkup);

    exec(
        &mut session,
        "comment.create",
        json!({ "text": "Show comments" }),
    )
    .expect("create comment in NoMarkup");
    assert_eq!(session.markup_mode(), MarkupViewMode::SimpleMarkup);

    for explicit in [MarkupViewMode::AllMarkup, MarkupViewMode::Original] {
        session.set_markup_mode(explicit);
        exec(
            &mut session,
            "comment.create",
            json!({ "text": "Explicit mode" }),
        )
        .expect("create comment in explicit mode");
        assert_eq!(session.markup_mode(), explicit);
    }
}
