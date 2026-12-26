use super::*;

/// Returns all `rocx-i18n` translation keys rendered by the Comments and Reviewing side panes.
#[must_use]
pub const fn all_review_pane_i18n_keys() -> &'static [&'static str] {
    REVIEW_PANE_I18N_KEYS
}

/// Builds a `comment.create` command request for `text`.
pub fn create_comment_command(text: &str) -> Result<CommandRequest, EngineError> {
    make_command_request("comment.create", json!({ "text": text }))
}

/// Builds a `comment.reply` command request targeting `parent_comment_id`.
pub fn reply_comment_command(
    parent_comment_id: &str,
    text: &str,
) -> Result<CommandRequest, EngineError> {
    make_command_request(
        "comment.reply",
        json!({ "parentCommentId": parent_comment_id, "text": text }),
    )
}

/// Builds a `comment.edit` command request updating `comment_id` text.
pub fn edit_comment_command(comment_id: &str, text: &str) -> Result<CommandRequest, EngineError> {
    make_command_request(
        "comment.edit",
        json!({ "commentId": comment_id, "text": text }),
    )
}

/// Builds a `comment.resolve` (`done == true`) or `comment.reopen` (`done == false`) command request.
pub fn resolve_comment_command(
    comment_id: &str,
    done: bool,
) -> Result<CommandRequest, EngineError> {
    let name = if done {
        "comment.resolve"
    } else {
        "comment.reopen"
    };
    make_command_request(name, json!({ "commentId": comment_id }))
}

/// Builds a `comment.delete` command request for `comment_id`.
pub fn delete_comment_command(comment_id: &str) -> Result<CommandRequest, EngineError> {
    make_command_request("comment.delete", json!({ "commentId": comment_id }))
}

/// Selects `comment_id`, moves `session`'s selection to its anchor paragraph when found,
/// and returns `(page_index, y_pt)` for viewport scrolling when layout geometry exists.
pub fn jump_to_comment(session: &mut EditorSession, comment_id: &str) -> Option<(usize, f64)> {
    session.set_active_comment_id(Some(comment_id.to_owned()));
    let threads = CommentService::list_threads(session.package(), None).unwrap_or_default();
    let matched = threads
        .iter()
        .find(|t| t.root.id == comment_id || t.replies.iter().any(|reply| reply.id == comment_id));
    let anchor_id = matched.map_or(comment_id, |t| t.root.id.as_str());
    let preferred_part = matched.and_then(|t| t.anchored_part.as_ref());

    if let Some((part_id, para_id)) =
        find_comment_anchor_paragraph(session.package(), anchor_id, preferred_part)
    {
        move_selection_to_part_paragraph(session, &part_id, para_id);
    }

    if let Some(layout) = session.cached_layout()
        && let Some((page_index, y_pt)) = find_comment_anchor_in_layout(layout, anchor_id)
    {
        return Some((page_index, y_pt));
    }

    session
        .caret_rect()
        .ok()
        .flatten()
        .map(|rect| (rect.page_index, rect.top_pt))
}

/// Selects `group_id`, moves `session`'s selection to the change paragraph when found,
/// and returns `(page_index, y_pt)` for viewport scrolling when layout geometry exists.
pub fn jump_to_change_group(
    session: &mut EditorSession,
    group_id: RevisionChangeId,
) -> Option<(usize, f64)> {
    let inv = RevisionInventory::scan(session.package()).ok()?;
    let group = inv.group(group_id)?.clone();
    session.set_active_change_id(Some(group_id));
    if let Some((part_id, para_id)) = find_group_paragraph(session.package(), &group) {
        move_selection_to_part_paragraph(session, &part_id, para_id);
    }
    session
        .caret_rect()
        .ok()
        .flatten()
        .map(|rect| (rect.page_index, rect.top_pt))
}

/// Renders the body contents of the Comments side pane (`ActivePanel::Comments`) without outer dock chrome.
#[must_use]
pub(crate) fn render_comments_pane_body(props: &CommentsPaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let mut body = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(render_comments_toolbar(props, cat, cx))
        .child(render_comments_composer(props, cat, cx));

    if !props.model.can_create
        && let Some(reason) = props.model.disabled_reason.as_ref()
    {
        body = body.child(render_pane_notice_banner(reason.clone(), props.tokens, cx));
    }

    body.child(render_comments_thread_list(props, cat, cx))
        .into_any_element()
}

/// Renders the collapsible Comments side pane (`ActivePanel::Comments`) with composer, thread cards, and RTL divider.
#[must_use]
pub fn render_comments_pane(props: &CommentsPaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let pane = v_flex()
        .id("rocx-comments-pane")
        .flex_none()
        .w(px(crate::ui::side_panes::DEFAULT_PANE_WIDTH_PX))
        .h_full();
    let header_title = cat.translate("review.showComments");
    let close_tip = cat.translate("common.close");
    let body = render_comments_pane_body(props, cx);

    let border_edge = SidePaneLogicalDividerEdge::for_panel(ActivePanel::Comments)
        .unwrap_or(SidePaneLogicalDividerEdge::Start);
    border_edge
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            header_title,
            close_tip,
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(body)
        .into_any_element()
}

/// Renders the body contents of the Reviewing side pane (`ActivePanel::Reviewing`) without outer dock chrome.
#[must_use]
pub(crate) fn render_reviewing_pane_body(props: &ReviewingPaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let mut body = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(render_reviewing_header_bar(props, cat, cx))
        .child(render_reviewing_filters(props, cat, cx));

    if let Some(reason) = props.model.disabled_reason.as_ref()
        && props.model.visible_count > 0
    {
        body = body.child(render_pane_notice_banner(reason.clone(), props.tokens, cx));
    }

    body.child(render_reviewing_change_list(props, cat, cx))
        .into_any_element()
}

/// Renders the collapsible Reviewing side pane (`ActivePanel::Reviewing`) with filters, summary, cards, and RTL divider.
#[must_use]
pub fn render_reviewing_pane(props: &ReviewingPaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let pane = v_flex()
        .id("rocx-reviewing-pane")
        .flex_none()
        .w(px(crate::ui::side_panes::DEFAULT_PANE_WIDTH_PX))
        .h_full();
    let body = render_reviewing_pane_body(props, cx);

    let border_edge = SidePaneLogicalDividerEdge::for_panel(ActivePanel::Reviewing)
        .unwrap_or(SidePaneLogicalDividerEdge::Start);
    border_edge
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            cat.translate("review.reviewingPane"),
            cat.translate("common.close"),
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(body)
        .into_any_element()
}

pub(super) fn render_comments_toolbar(
    props: &CommentsPaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let prev_slot = slot_state(&props.state.session, "comment.prev");
    let next_slot = slot_state(&props.state.session, "comment.next");
    let on_prev = Rc::clone(&props.on_slot);
    let on_next = Rc::clone(&props.on_slot);

    h_flex()
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .px_2()
        .py_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(props.model.threads.len().to_string()),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1()
                .child(render_slot_icon_button(
                    "comments-pane-prev-btn",
                    IconName::ChevronUp,
                    cat.translate("comments.previous"),
                    &prev_slot,
                    move |w, cx| on_prev("comment.prev", None, w, cx),
                ))
                .child(render_slot_icon_button(
                    "comments-pane-next-btn",
                    IconName::ChevronDown,
                    cat.translate("comments.next"),
                    &next_slot,
                    move |w, cx| on_next("comment.next", None, w, cx),
                )),
        )
        .into_any_element()
}

pub(super) fn render_comments_composer(
    props: &CommentsPaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let input = props.composer_input.clone();
    let on_create = Rc::clone(&props.on_create_comment);
    let enabled = props.model.can_create;
    let tip = if enabled {
        cat.translate("comments.newComment")
    } else {
        props
            .model
            .disabled_reason
            .clone()
            .unwrap_or_else(|| cat.translate("disabledReason.viewing"))
    };

    v_flex()
        .flex_none()
        .w_full()
        .p_2()
        .gap_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(Input::new(props.composer_input).small())
        .child(
            h_flex().flex_row_dir(cx).justify_end().child(
                Button::new("comments-pane-create-btn")
                    .icon(lucide_15_icon(CommentPaneAction::Create.icon()))
                    .label(cat.translate("common.comment"))
                    .xsmall()
                    .primary()
                    .disabled(!enabled)
                    .tooltip(tip)
                    .when(!enabled, |b| b.opacity(0.5).cursor_not_allowed())
                    .when(enabled, |b| {
                        b.on_click(move |_, window, cx| {
                            let text = input.read(cx).value().to_string();
                            on_create(None, text, window, cx);
                        })
                    }),
            ),
        )
        .into_any_element()
}

pub(super) fn render_comments_thread_list(
    props: &CommentsPaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .py_2()
        .pl_2()
        .pr(px(
            crate::ui::side_panes::side_pane_scroll_padding_right_px(8.0),
        ))
        .gap_2();

    if props.model.threads.is_empty() {
        return list
            .child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("disabledReason.noComments")),
            )
            .into_any_element();
    }

    for (idx, thread) in props.model.threads.iter().enumerate() {
        list = list.child(render_comment_thread_card(props, thread, idx, cat, cx));
    }

    list.into_any_element()
}

pub(super) fn render_comment_thread_card(
    props: &CommentsPaneProps<'_>,
    thread: &CommentsPaneThreadItem,
    idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let card_border = if thread.active {
        props.tokens.active_chip_border
    } else {
        props.tokens.ribbon_border
    };
    let card_bg = if thread.active {
        props.tokens.active_chip_bg
    } else {
        props.tokens.ribbon_group_bg
    };

    let mut card = v_flex()
        .id(SharedString::from(format!("comments-thread-card-{idx}")))
        .w_full()
        .p_2()
        .gap_1p5()
        .rounded_sm()
        .border_1()
        .border_color(card_border)
        .bg(card_bg)
        .child(render_comment_card_header(props, thread, idx, cat, cx));

    if props.editing_comment_id == Some(thread.comment_id.as_str()) {
        card = card.child(render_comment_inline_edit(
            props,
            &thread.comment_id,
            &format!("root-{idx}"),
            cat,
            cx,
        ));
    } else {
        card = card.child(render_comment_jump_body(
            &format!("comments-thread-jump-{idx}"),
            &thread.comment_id,
            &thread.text,
            thread.done,
            Rc::clone(&props.on_jump_comment),
            cx,
        ));
    }

    card = card.child(render_comment_root_actions(props, thread, idx, cat, cx));

    if !thread.replies.is_empty() {
        card = card.child(render_comment_replies(props, thread, idx, cat, cx));
    }

    if props.active_reply_comment_id == Some(thread.comment_id.as_str()) {
        card = card.child(render_comment_inline_reply(
            props,
            &thread.comment_id,
            idx,
            cat,
            cx,
        ));
    }

    card.into_any_element()
}

pub(super) fn render_comment_card_header(
    props: &CommentsPaneProps<'_>,
    thread: &CommentsPaneThreadItem,
    idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let on_jump = Rc::clone(&props.on_jump_comment);
    let cid = thread.comment_id.clone();
    let author = display_author(&thread.author, cat);
    let color_hex = rgba_to_hex(author_markup_color(thread.color_index));
    let page_badge = thread.anchor_page.map(|p| (p + 1).to_string());

    h_flex()
        .id(SharedString::from(format!("comments-thread-head-{idx}")))
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .on_click(move |_, window, cx| on_jump(cid.clone(), window, cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .min_w_0()
                .child(
                    div()
                        .size(px(8.0))
                        .rounded_full()
                        .bg(gpui_kit::rgb(color_hex)),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(author),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .when(thread.done, |row| {
                    row.child(
                        div()
                            .px_1()
                            .rounded_xs()
                            .bg(props.tokens.active_chip_bg)
                            .text_xs()
                            .child(cat.translate("review.resolved")),
                    )
                })
                .when_some(page_badge, |row, p| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(p),
                    )
                }),
        )
        .into_any_element()
}

pub(super) fn render_comment_jump_body(
    id: &str,
    comment_id: &str,
    text: &str,
    muted: bool,
    on_jump: CommentIdDispatcher,
    cx: &App,
) -> AnyElement {
    let cid = comment_id.to_owned();
    let body = text.to_owned();
    div()
        .id(SharedString::from(id.to_owned()))
        .text_xs()
        .when(muted, |d| d.text_color(cx.theme().muted_foreground))
        .cursor_pointer()
        .on_click(move |_, window, cx| on_jump(cid.clone(), window, cx))
        .child(body)
        .into_any_element()
}

pub(super) fn render_comment_root_actions(
    props: &CommentsPaneProps<'_>,
    thread: &CommentsPaneThreadItem,
    idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let enabled = props.model.can_mutate_comments;
    let tip_override = if enabled {
        None
    } else {
        props.model.disabled_reason.as_deref()
    };
    let on_reply = Rc::clone(&props.on_start_reply);
    let on_edit = Rc::clone(&props.on_start_edit);
    let on_resolve = Rc::clone(&props.on_toggle_resolve);
    let on_delete = Rc::clone(&props.on_delete_comment);
    let id_reply = thread.comment_id.clone();
    let id_edit = thread.comment_id.clone();
    let id_resolve = thread.comment_id.clone();
    let id_delete = thread.comment_id.clone();
    let resolve_label = if thread.done {
        cat.translate("comments.reopen")
    } else {
        cat.translate("comments.resolve")
    };

    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_1()
        .child(render_text_action_btn(
            &format!("comment-reply-btn-{idx}"),
            Some(CommentPaneAction::Reply.icon()),
            cat.translate("review.reply"),
            enabled,
            tip_override,
            move |w, cx| on_reply(id_reply.clone(), w, cx),
        ))
        .child(render_text_action_btn(
            &format!("comment-edit-btn-{idx}"),
            Some(CommentPaneAction::Edit.icon()),
            cat.translate("comments.edit"),
            enabled,
            tip_override,
            move |w, cx| on_edit(id_edit.clone(), w, cx),
        ))
        .child(render_text_action_btn(
            &format!("comment-resolve-btn-{idx}"),
            Some(CommentPaneAction::resolve_toggle(thread.done).icon()),
            resolve_label,
            enabled,
            tip_override,
            move |w, cx| on_resolve(id_resolve.clone(), w, cx),
        ))
        .child(render_text_action_btn(
            &format!("comment-delete-btn-{idx}"),
            Some(CommentPaneAction::Delete.icon()),
            cat.translate("comments.delete"),
            enabled,
            tip_override,
            move |w, cx| on_delete(id_delete.clone(), w, cx),
        ))
        .into_any_element()
}

pub(super) fn render_comment_replies(
    props: &CommentsPaneProps<'_>,
    thread: &CommentsPaneThreadItem,
    thread_idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let count_text = cat
        .format(
            "review.replyCount",
            &[("count", &thread.replies.len().to_string())],
        )
        .unwrap_or_else(|_| thread.replies.len().to_string());
    let mut box_col = v_flex().w_full().gap_1().ps(px(10.0), cx).child(
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(count_text),
    );

    for (reply_idx, reply) in thread.replies.iter().enumerate() {
        box_col = box_col.child(render_single_reply_card(
            props, reply, thread_idx, reply_idx, cat, cx,
        ));
    }
    box_col.into_any_element()
}

pub(super) fn render_single_reply_card(
    props: &CommentsPaneProps<'_>,
    reply: &CommentsPaneReplyItem,
    thread_idx: usize,
    reply_idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let color_hex = rgba_to_hex(author_markup_color(reply.color_index));
    let author = display_author(&reply.author, cat);
    let enabled = props.model.can_mutate_comments;
    let tip_override = if enabled {
        None
    } else {
        props.model.disabled_reason.as_deref()
    };
    let on_edit = Rc::clone(&props.on_start_edit);
    let on_delete = Rc::clone(&props.on_delete_comment);
    let id_edit = reply.comment_id.clone();
    let id_delete = reply.comment_id.clone();

    let mut reply_card = v_flex()
        .w_full()
        .gap_1()
        .ps(px(8.0), cx)
        .border_s(px(2.0), cx)
        .border_color(gpui_kit::rgb(color_hex))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(author),
        );

    if props.editing_comment_id == Some(reply.comment_id.as_str()) {
        reply_card = reply_card.child(render_comment_inline_edit(
            props,
            &reply.comment_id,
            &format!("reply-{thread_idx}-{reply_idx}"),
            cat,
            cx,
        ));
    } else {
        reply_card = reply_card
            .child(div().text_xs().child(reply.text.clone()))
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .flex_wrap()
                    .gap_1()
                    .child(render_text_action_btn(
                        &format!("reply-edit-btn-{thread_idx}-{reply_idx}"),
                        Some(CommentPaneAction::Edit.icon()),
                        cat.translate("comments.edit"),
                        enabled,
                        tip_override,
                        move |w, cx| on_edit(id_edit.clone(), w, cx),
                    ))
                    .child(render_text_action_btn(
                        &format!("reply-delete-btn-{thread_idx}-{reply_idx}"),
                        Some(CommentPaneAction::Delete.icon()),
                        cat.translate("comments.delete"),
                        enabled,
                        tip_override,
                        move |w, cx| on_delete(id_delete.clone(), w, cx),
                    )),
            );
    }

    reply_card.into_any_element()
}

pub(super) fn render_comment_inline_reply(
    props: &CommentsPaneProps<'_>,
    parent_id: &str,
    idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let input = props.reply_input.clone();
    let on_submit = Rc::clone(&props.on_submit_reply);
    let on_cancel = Rc::clone(&props.on_cancel_inline);
    let pid = parent_id.to_owned();
    let enabled = props.model.can_mutate_comments;

    v_flex()
        .w_full()
        .pt_1()
        .gap_1()
        .child(Input::new(props.reply_input).small())
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_end()
                .gap_1()
                .child(
                    Button::new(SharedString::from(format!("reply-cancel-btn-{idx}")))
                        .icon(lucide_15_icon(CommentPaneAction::Cancel.icon()))
                        .label(cat.translate("common.cancel"))
                        .xsmall()
                        .ghost()
                        .on_click(move |_, window, cx| on_cancel(window, cx)),
                )
                .child(
                    Button::new(SharedString::from(format!("reply-submit-btn-{idx}")))
                        .icon(lucide_15_icon(CommentPaneAction::Reply.icon()))
                        .label(cat.translate("review.reply"))
                        .xsmall()
                        .primary()
                        .disabled(!enabled)
                        .when(enabled, |b| {
                            b.on_click(move |_, window, cx| {
                                let text = input.read(cx).value().to_string();
                                on_submit(Some(pid.clone()), text, window, cx);
                            })
                        }),
                ),
        )
        .into_any_element()
}

pub(super) fn render_comment_inline_edit(
    props: &CommentsPaneProps<'_>,
    comment_id: &str,
    key_suffix: &str,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let input = props.edit_input.clone();
    let on_submit = Rc::clone(&props.on_submit_edit);
    let on_cancel = Rc::clone(&props.on_cancel_inline);
    let cid = comment_id.to_owned();
    let enabled = props.model.can_mutate_comments;

    v_flex()
        .w_full()
        .pt_1()
        .gap_1()
        .child(Input::new(props.edit_input).small())
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_end()
                .gap_1()
                .child(
                    Button::new(SharedString::from(format!("edit-cancel-{key_suffix}")))
                        .icon(lucide_15_icon(CommentPaneAction::Cancel.icon()))
                        .label(cat.translate("common.cancel"))
                        .xsmall()
                        .ghost()
                        .on_click(move |_, window, cx| on_cancel(window, cx)),
                )
                .child(
                    Button::new(SharedString::from(format!("edit-save-{key_suffix}")))
                        .icon(lucide_15_icon(CommentPaneAction::SaveEdit.icon()))
                        .label(cat.translate("comments.saveEdit"))
                        .xsmall()
                        .primary()
                        .disabled(!enabled)
                        .when(enabled, |b| {
                            b.on_click(move |_, window, cx| {
                                let text = input.read(cx).value().to_string();
                                on_submit(Some(cid.clone()), text, window, cx);
                            })
                        }),
                ),
        )
        .into_any_element()
}
