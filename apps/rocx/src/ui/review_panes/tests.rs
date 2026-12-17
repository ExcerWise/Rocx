use std::sync::Arc;

use rocx_commands::{CommandRequest, EditorSession, SessionConfig, execute_slot};
use rocx_contracts::{AuthorIdentity, CommandId, MarkupViewMode, ResourceLimits};
use rocx_i18n::{Locale, catalog};
use rocx_store::{OoxmlAttribute, OoxmlElement, OoxmlPackage, PrefixTag, XmlNamespace};
use serde_json::json;

use super::{
    CommentsPaneModel, ReviewingPaneModel, all_review_pane_i18n_keys, create_comment_command,
    delete_comment_command, edit_comment_command, jump_to_comment, reply_comment_command,
    resolve_comment_command,
};
use crate::chrome_router::{ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks};
use crate::profile::{DesktopSettings, ProfilePaths};
use crate::state::DocumentWindowState;
use crate::ui::slot_widgets::{
    clear_reviewer_filter_payload, toggle_markup_category_payload, toggle_reviewer_filter_payload,
};

fn with_protection_mode(session: &EditorSession, edit_mode: &str) -> EditorSession {
    let mut pkg = session.package().clone();
    rocx_store::ensure_settings_part(&mut pkg).expect("settings part");
    let prot = OoxmlElement {
        id: rocx_contracts::NodeId(0),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("documentProtection"),
        meta: None,
        attributes: Box::new([
            OoxmlAttribute::new(
                XmlNamespace::Wml,
                Arc::from("edit"),
                Some(Arc::from("w")),
                edit_mode,
            ),
            OoxmlAttribute::new(
                XmlNamespace::Wml,
                Arc::from("enforcement"),
                Some(Arc::from("w")),
                "1",
            ),
        ]),
        children: Box::new([]),
    };
    rocx_store::upsert_settings_element(&mut pkg, "documentProtection", Some(prot))
        .expect("upsert protection");
    let bytes = pkg.to_bytes().expect("serialize protected");
    let (reloaded, _) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload protected");
    EditorSession::from_package(reloaded, None, SessionConfig::default()).expect("session")
}

fn cmd(name: &str, params: serde_json::Value) -> CommandRequest {
    CommandRequest::new(CommandId::new(name).expect("valid command"), params)
}

#[test]
fn comments_pane_model_and_actions_cover_crud_replies_resolve_and_protection() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session.set_markup_mode(MarkupViewMode::AllMarkup);
    session
        .execute_command(cmd("edit.insertText", json!({ "text": "Target sentence" })))
        .expect("insert text");
    let _ = session.ensure_layout().expect("layout");
    let initial_layout = session.cached_layout().cloned();

    let empty_model = CommentsPaneModel::from_session(&session, initial_layout.as_deref());
    assert!(empty_model.threads.is_empty());
    assert!(
        empty_model.can_create && !empty_model.can_mutate_comments && !empty_model.can_navigate
    );
    assert_eq!(
        empty_model.disabled_reason.as_deref(),
        Some(
            catalog(Locale::En)
                .translate("disabledReason.noComments")
                .as_str()
        )
    );

    let (first_id, second_id) = create_two_anchored_comments(&mut session);
    assert_reply_edit_resolve_reopen(&mut session, &first_id);

    // Jumping updates active selection highlight and computes layout scroll target.
    let _ = session.ensure_layout().expect("layout before jump");
    assert!(jump_to_comment(&mut session, &second_id).is_some());
    let jumped_model =
        CommentsPaneModel::from_session(&session, session.cached_layout().map(Arc::as_ref));
    assert!(!jumped_model.threads[0].active && jumped_model.threads[1].active);

    assert_comment_protection_gating(&session);

    // Delete second thread and verify active state clears cleanly.
    session
        .execute_command(delete_comment_command(&second_id).expect("cmd"))
        .expect("delete second comment");
    let after_delete = CommentsPaneModel::from_session(&session, None);
    assert_eq!(after_delete.threads.len(), 1);
    assert_eq!(after_delete.threads[0].comment_id, first_id);
    assert!(after_delete.active_comment_id.is_none());
}

fn create_two_anchored_comments(session: &mut EditorSession) -> (String, String) {
    session
        .execute_command(create_comment_command("First review note").expect("cmd"))
        .expect("create first comment");
    session
        .execute_command(create_comment_command("Second review note").expect("cmd"))
        .expect("create second comment");
    let _ = session.ensure_layout().expect("layout after create");
    let model = CommentsPaneModel::from_session(session, session.cached_layout().map(Arc::as_ref));
    assert_eq!(model.threads.len(), 2);
    assert_eq!(model.threads[0].text, "First review note");
    assert_eq!(model.threads[1].text, "Second review note");
    assert_eq!(model.threads[0].anchor_page, Some(0));
    assert!(model.threads[0].anchor_y_pt.is_some());
    (
        model.threads[0].comment_id.clone(),
        model.threads[1].comment_id.clone(),
    )
}

fn assert_reply_edit_resolve_reopen(session: &mut EditorSession, first_id: &str) {
    session
        .execute_command(reply_comment_command(first_id, "Follow-up reply").expect("cmd"))
        .expect("reply");
    session
        .execute_command(edit_comment_command(first_id, "Updated first note").expect("cmd"))
        .expect("edit");
    session
        .execute_command(resolve_comment_command(first_id, true).expect("cmd"))
        .expect("resolve");
    let resolved_model = CommentsPaneModel::from_session(session, None);
    assert_eq!(resolved_model.threads[0].text, "Updated first note");
    assert_eq!(resolved_model.threads[0].replies.len(), 1);
    assert_eq!(resolved_model.threads[0].replies[0].text, "Follow-up reply");
    assert!(resolved_model.threads[0].done);

    session
        .execute_command(resolve_comment_command(first_id, false).expect("cmd"))
        .expect("reopen");
    assert!(!CommentsPaneModel::from_session(session, None).threads[0].done);
}

fn assert_comment_protection_gating(session: &EditorSession) {
    let comments_prot = with_protection_mode(session, "comments");
    let comments_model = CommentsPaneModel::from_session(&comments_prot, None);
    assert!(
        comments_model.can_create
            && comments_model.can_mutate_comments
            && comments_model.can_navigate
    );
    assert!(comments_model.disabled_reason.is_none());

    let readonly_prot = with_protection_mode(session, "readOnly");
    let readonly_model = CommentsPaneModel::from_session(&readonly_prot, None);
    assert!(!readonly_model.can_create && !readonly_model.can_mutate_comments);
    assert!(readonly_model.can_navigate);
    assert_eq!(
        readonly_model.disabled_reason.as_deref(),
        Some(
            catalog(Locale::En)
                .translate("disabledReason.viewing")
                .as_str()
        )
    );
}

#[test]
fn reviewing_pane_model_filters_by_author_and_dispatches_accept_reject() {
    let dir = std::env::temp_dir().join(format!("rocx-review-pane-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let profile = ProfilePaths::from_root(dir.clone());
    let mut session = setup_two_author_tracked_session();

    let full_model = ReviewingPaneModel::from_session(&session);
    assert!(full_model.total_count >= 2 && full_model.visible_count == full_model.total_count);
    assert_eq!(
        full_model.reviewers,
        vec!["Alice".to_owned(), "Bob".to_owned()]
    );
    assert!(
        full_model.author_colors.contains_key("Alice")
            && full_model.author_colors.contains_key("Bob")
    );
    assert!(
        full_model.can_accept_all
            && full_model.can_reject_all
            && full_model.disabled_reason.is_none()
    );
    assert!(full_model.items.iter().all(|item| {
        !item.kind_label_key.is_empty() && !item.story_badge.is_empty() && !item.locked
    }));

    assert_author_and_category_filters(&mut session, full_model.total_count);
    assert_review_navigation_and_tracked_only(&mut session);
    assert_review_accept_reject_dispatch(session, profile);
    let _ = std::fs::remove_dir_all(&dir);
}

fn setup_two_author_tracked_session() -> EditorSession {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(cmd("edit.insertText", json!({ "text": "Base " })))
        .expect("base insert");
    session.set_markup_mode(MarkupViewMode::AllMarkup);
    execute_slot(&mut session, "review.track_changes", Some(json!(true)))
        .expect("enable track changes");

    session.set_author(AuthorIdentity {
        name: "Alice".to_owned(),
        initials: "AL".to_owned(),
    });
    session
        .execute_command(cmd("edit.selectAll", json!({})))
        .expect("select all");
    session
        .execute_command(cmd("text.bold", json!({ "enabled": true })))
        .expect("alice format");
    session
        .execute_command(cmd("edit.insertText", json!({ "text": "AliceEdit" })))
        .expect("alice insert");

    session.set_author(AuthorIdentity {
        name: "Bob".to_owned(),
        initials: "BO".to_owned(),
    });
    session
        .execute_command(cmd("edit.insertText", json!({ "text": "BobEdit" })))
        .expect("bob insert");
    session
}

fn assert_author_and_category_filters(session: &mut EditorSession, total_count: usize) {
    let hide_alice = toggle_reviewer_filter_payload(session.markup_filter(), "Alice");
    execute_slot(session, "review.show_markup", Some(hide_alice)).expect("hide Alice");
    let bob_only = ReviewingPaneModel::from_session(session);
    assert_eq!(bob_only.total_count, total_count);
    assert!(bob_only.visible_count >= 1 && bob_only.visible_count < bob_only.total_count);
    assert!(bob_only.items.iter().all(|i| i.author == "Bob"));

    execute_slot(
        session,
        "review.show_markup",
        Some(clear_reviewer_filter_payload()),
    )
    .expect("clear reviewer filter");
    let hide_ins_del =
        toggle_markup_category_payload(session.markup_filter(), "showInsertionsDeletions");
    execute_slot(session, "review.show_markup", Some(hide_ins_del)).expect("hide ins/del");
    let fmt_only = ReviewingPaneModel::from_session(session);
    assert!(fmt_only.visible_count >= 1 && fmt_only.visible_count < fmt_only.total_count);
    assert!(
        fmt_only
            .items
            .iter()
            .all(|i| i.kind_label_key == "revisions.runPropertiesChanged")
    );

    let show_ins_del =
        toggle_markup_category_payload(session.markup_filter(), "showInsertionsDeletions");
    execute_slot(session, "review.show_markup", Some(show_ins_del)).expect("show ins/del");
}

fn assert_review_navigation_and_tracked_only(session: &mut EditorSession) {
    session
        .execute_command(cmd("review.nextChange", json!({})))
        .expect("nextChange");
    let after_next = ReviewingPaneModel::from_session(session);
    assert_eq!(after_next.items.iter().filter(|i| i.active).count(), 1);
    let first_active = after_next
        .items
        .iter()
        .find(|i| i.active)
        .expect("active change")
        .group_id;

    session
        .execute_command(cmd("review.nextChange", json!({})))
        .expect("nextChange 2");
    session
        .execute_command(cmd("review.prevChange", json!({})))
        .expect("prevChange");
    assert_eq!(session.active_change_id(), Some(first_active));

    let tc_session = with_protection_mode(session, "trackedChanges");
    let tc_model = ReviewingPaneModel::from_session(&tc_session);
    assert!(!tc_model.can_accept_all && !tc_model.can_reject_all);
    assert_eq!(
        tc_model.disabled_reason.as_deref(),
        Some(
            catalog(Locale::En)
                .translate("disabledReason.trackedOnly")
                .as_str()
        )
    );
}

fn assert_review_accept_reject_dispatch(session: EditorSession, profile: ProfilePaths) {
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let mut cb = NoopChromeCallbacks;
    let accept_gid = ReviewingPaneModel::from_session(&state.session).items[0].group_id;
    let res = HostChromeRouter::activate_slot(
        &mut state,
        "review.accept",
        Some(json!({ "groupId": accept_gid.0 })),
        &mut cb,
    );
    assert!(matches!(
        res,
        ChromeActivationResult::Executed { changed: true, .. }
    ));
    let reject_gid = ReviewingPaneModel::from_session(&state.session).items[0].group_id;
    let res_rej = HostChromeRouter::activate_slot(
        &mut state,
        "review.reject",
        Some(json!({ "groupId": reject_gid.0 })),
        &mut cb,
    );
    assert!(matches!(
        res_rej,
        ChromeActivationResult::Executed { changed: true, .. }
    ));
    if ReviewingPaneModel::from_session(&state.session).total_count > 0 {
        let res_all =
            HostChromeRouter::activate_slot(&mut state, "review.accept_all", None, &mut cb);
        assert!(matches!(
            res_all,
            ChromeActivationResult::Executed { changed: true, .. }
        ));
    }
    assert_eq!(
        ReviewingPaneModel::from_session(&state.session).total_count,
        0
    );
}

#[test]
fn all_review_pane_i18n_keys_resolve_across_all_14_locales() {
    let keys = all_review_pane_i18n_keys();
    assert!(!keys.is_empty());
    for locale in Locale::ALL {
        let cat = catalog(locale);
        for &key in keys {
            assert!(
                cat.get(key).is_some(),
                "missing key `{key}` in locale {locale:?}"
            );
            if key == "review.replyCount" {
                let formatted = cat
                    .format(key, &[("count", "2")])
                    .unwrap_or_else(|e| panic!("failed format `{key}` in {locale:?}: {e}"));
                assert!(!formatted.trim().is_empty());
            } else {
                let translated = cat.translate(key);
                assert!(
                    !translated.starts_with("??") && !translated.trim().is_empty(),
                    "untranslated key `{key}` in locale {locale:?}: `{translated}`"
                );
            }
        }
    }
}

#[test]
fn comment_commands_and_jump_helpers_cover_valid_and_missing_targets() {
    assert_eq!(
        super::create_comment_command("Hello")
            .unwrap()
            .command
            .as_str(),
        "comment.create"
    );
    assert_eq!(
        super::reply_comment_command("1", "Reply")
            .unwrap()
            .command
            .as_str(),
        "comment.reply"
    );
    assert_eq!(
        super::edit_comment_command("1", "Edited")
            .unwrap()
            .command
            .as_str(),
        "comment.edit"
    );
    assert_eq!(
        super::resolve_comment_command("1", true)
            .unwrap()
            .command
            .as_str(),
        "comment.resolve"
    );
    assert_eq!(
        super::resolve_comment_command("1", false)
            .unwrap()
            .command
            .as_str(),
        "comment.reopen"
    );
    assert_eq!(
        super::delete_comment_command("1").unwrap().command.as_str(),
        "comment.delete"
    );

    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Commented text" }),
    ))
    .unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.selectAll").unwrap(),
        json!({}),
    ))
    .unwrap();
    let created = s
        .execute_command(super::create_comment_command("Note 1").unwrap())
        .unwrap();
    let cid = created.data["commentId"].as_str().unwrap().to_owned();
    let _ = s.ensure_layout();
    let jumped = super::jump_to_comment(&mut s, &cid);
    assert!(jumped.is_some());
    assert_eq!(
        super::jump_to_change_group(&mut s, rocx_contracts::RevisionChangeId(999_999)),
        None
    );
}

#[test]
fn comment_pane_action_icons_resolve_and_load_from_assets() {
    use gpui_kit::AssetSource as _;
    use gpui_kit::assets::IconName;

    use super::CommentPaneAction;

    assert_eq!(
        CommentPaneAction::resolve_toggle(false),
        CommentPaneAction::Resolve
    );
    assert_eq!(
        CommentPaneAction::resolve_toggle(true),
        CommentPaneAction::Reopen
    );

    let expected = [
        (CommentPaneAction::Create, IconName::MessageSquarePlus),
        (CommentPaneAction::Reply, IconName::Reply),
        (CommentPaneAction::Edit, IconName::Pencil),
        (CommentPaneAction::Resolve, IconName::CircleCheck),
        (CommentPaneAction::Reopen, IconName::RotateCcw),
        (CommentPaneAction::Delete, IconName::Trash),
        (CommentPaneAction::SaveEdit, IconName::Check),
        (CommentPaneAction::Cancel, IconName::X),
    ];
    assert_eq!(expected.len(), CommentPaneAction::ALL.len());

    for (action, expected_icon) in expected {
        assert!(CommentPaneAction::ALL.contains(&action));
        assert_eq!(action.icon(), expected_icon);
        let path = crate::branding::lucide_icon_15px_path(action.icon());
        let bytes = crate::branding::RocxAssets
            .load(&path)
            .expect("load comment pane icon svg")
            .expect("comment pane icon svg present");
        let svg = std::str::from_utf8(&bytes).expect("utf8 svg");
        assert!(svg.contains("<svg"), "missing <svg for {action:?}");
        assert!(
            svg.contains("stroke-width=\"1.5\""),
            "missing 1.5px stroke width for {action:?}"
        );
    }
}
