use super::*;

pub(super) fn render_reviewing_header_bar(
    props: &ReviewingPaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let count_text = cat
        .format(
            "navigation.goTo.countFiltered",
            &[
                ("shown", &props.model.visible_count.to_string()),
                ("total", &props.model.total_count.to_string()),
            ],
        )
        .unwrap_or_else(|_| format!("{}/{}", props.model.visible_count, props.model.total_count));

    let prev_slot = slot_state(&props.state.session, "review.prev_change");
    let next_slot = slot_state(&props.state.session, "review.next_change");
    let accept_all_slot = slot_state(&props.state.session, "review.accept_all");
    let reject_all_slot = slot_state(&props.state.session, "review.reject_all");

    let on_prev = Rc::clone(&props.on_slot);
    let on_next = Rc::clone(&props.on_slot);
    let on_accept_all = Rc::clone(&props.on_slot);
    let on_reject_all = Rc::clone(&props.on_slot);

    v_flex()
        .flex_none()
        .w_full()
        .p_2()
        .gap_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().muted_foreground)
                        .child(count_text),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .gap_1()
                        .child(render_slot_icon_button(
                            "reviewing-pane-prev-btn",
                            IconName::ChevronUp,
                            cat.translate("review.previousChange"),
                            &prev_slot,
                            move |w, cx| on_prev("review.prev_change", None, w, cx),
                        ))
                        .child(render_slot_icon_button(
                            "reviewing-pane-next-btn",
                            IconName::ChevronDown,
                            cat.translate("review.nextChange"),
                            &next_slot,
                            move |w, cx| on_next("review.next_change", None, w, cx),
                        )),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1()
                .child(render_slot_label_button(
                    "reviewing-pane-accept-all-btn",
                    cat.translate("review.acceptAllChanges"),
                    &accept_all_slot,
                    props.model.disabled_reason.as_deref(),
                    move |w, cx| on_accept_all("review.accept_all", None, w, cx),
                ))
                .child(render_slot_label_button(
                    "reviewing-pane-reject-all-btn",
                    cat.translate("review.rejectAllChanges"),
                    &reject_all_slot,
                    props.model.disabled_reason.as_deref(),
                    move |w, cx| on_reject_all("review.reject_all", None, w, cx),
                )),
        )
        .into_any_element()
}

pub(super) fn render_reviewing_filters(
    props: &ReviewingPaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let all_selected = props.model.filter.hidden_authors.is_empty();
    let on_all = Rc::clone(&props.on_slot);
    let mut reviewer_chips =
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_1()
            .child(render_filter_chip(
                "reviewing-filter-all",
                cat.translate("reviewers.all"),
                all_selected,
                None,
                props.tokens,
                move |w, cx| {
                    on_all(
                        "review.show_markup",
                        Some(clear_reviewer_filter_payload()),
                        w,
                        cx,
                    )
                },
                cx,
            ));

    for (idx, reviewer) in props.model.reviewers.iter().enumerate() {
        let on_rev = Rc::clone(&props.on_slot);
        let payload = toggle_reviewer_filter_payload(&props.model.filter, reviewer);
        let visible = props.model.filter.is_author_visible(reviewer);
        let color = props
            .model
            .author_colors
            .get(reviewer)
            .copied()
            .unwrap_or_default();
        reviewer_chips = reviewer_chips.child(render_filter_chip(
            &format!("reviewing-filter-author-{idx}"),
            reviewer.clone(),
            visible,
            Some(rgba_to_hex(author_markup_color(color))),
            props.tokens,
            move |w, cx| on_rev("review.show_markup", Some(payload.clone()), w, cx),
            cx,
        ));
    }

    let on_ins = Rc::clone(&props.on_slot);
    let ins_payload =
        toggle_markup_category_payload(&props.model.filter, "showInsertionsDeletions");
    let on_fmt = Rc::clone(&props.on_slot);
    let fmt_payload = toggle_markup_category_payload(&props.model.filter, "showFormatting");

    v_flex()
        .flex_none()
        .w_full()
        .p_2()
        .gap_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("reviewers.label")),
        )
        .child(reviewer_chips)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1()
                .child(render_filter_chip(
                    "reviewing-cat-insdel",
                    cat.translate("review.showInsertionsDeletions"),
                    props.model.filter.show_insertions_deletions,
                    None,
                    props.tokens,
                    move |w, cx| on_ins("review.show_markup", Some(ins_payload.clone()), w, cx),
                    cx,
                ))
                .child(render_filter_chip(
                    "reviewing-cat-fmt",
                    cat.translate("review.showFormatting"),
                    props.model.filter.show_formatting,
                    None,
                    props.tokens,
                    move |w, cx| on_fmt("review.show_markup", Some(fmt_payload.clone()), w, cx),
                    cx,
                )),
        )
        .into_any_element()
}

pub(super) fn render_reviewing_change_list(
    props: &ReviewingPaneProps<'_>,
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

    if props.model.items.is_empty() {
        return list
            .child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("disabledReason.noReviewChanges")),
            )
            .into_any_element();
    }

    for (idx, item) in props.model.items.iter().enumerate() {
        list = list.child(render_reviewing_change_card(props, item, idx, cat, cx));
    }

    list.into_any_element()
}

pub(super) fn render_reviewing_change_card(
    props: &ReviewingPaneProps<'_>,
    item: &ReviewingPaneChangeItem,
    idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let border_color = if item.active {
        props.tokens.active_chip_border
    } else {
        props.tokens.ribbon_border
    };
    let bg_color = if item.active {
        props.tokens.active_chip_bg
    } else {
        props.tokens.ribbon_group_bg
    };
    let color_hex = rgba_to_hex(author_markup_color(item.color_index));
    let author = display_author(&item.author, cat);
    let kind_label = cat.translate(item.kind_label_key);
    let gid = item.group_id;
    let on_jump = Rc::clone(&props.on_jump_change);

    let clickable_body = v_flex()
        .id(SharedString::from(format!("reviewing-item-jump-{idx}")))
        .w_full()
        .gap_1()
        .cursor_pointer()
        .on_click(move |_, window, cx| on_jump(gid, window, cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_between()
                .items_center()
                .gap_1()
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
                    div()
                        .px_1()
                        .rounded_xs()
                        .bg(props.tokens.pane_header_bg)
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(item.story_badge.clone()),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child(kind_label),
                )
                .when(!item.snippet.is_empty(), |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(item.snippet.clone()),
                    )
                }),
        );

    let item_enabled = props.model.can_accept_all && !item.locked;
    let locked_tip = if item.locked {
        Some(cat.translate("disabledReason.reviewLockedChanges"))
    } else {
        props.model.disabled_reason.clone()
    };
    let on_accept = Rc::clone(&props.on_slot);
    let on_reject = Rc::clone(&props.on_slot);

    v_flex()
        .id(SharedString::from(format!("reviewing-change-card-{idx}")))
        .w_full()
        .p_2()
        .gap_1p5()
        .rounded_sm()
        .border_1()
        .border_color(border_color)
        .bg(bg_color)
        .child(clickable_body)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1()
                .child(render_text_action_btn(
                    &format!("reviewing-accept-btn-{idx}"),
                    None,
                    cat.translate("review.accept"),
                    item_enabled,
                    locked_tip.as_deref(),
                    move |w, cx| {
                        on_accept("review.accept", Some(json!({ "groupId": gid.0 })), w, cx);
                    },
                ))
                .child(render_text_action_btn(
                    &format!("reviewing-reject-btn-{idx}"),
                    None,
                    cat.translate("review.reject"),
                    item_enabled,
                    locked_tip.as_deref(),
                    move |w, cx| {
                        on_reject("review.reject", Some(json!({ "groupId": gid.0 })), w, cx);
                    },
                )),
        )
        .into_any_element()
}

pub(super) fn render_pane_notice_banner(
    message: String,
    tokens: ChromeUiTokens,
    cx: &App,
) -> AnyElement {
    div()
        .flex_none()
        .w_full()
        .px_2()
        .py_1p5()
        .border_b_1()
        .border_color(tokens.ribbon_border)
        .bg(tokens.ribbon_group_bg)
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(message)
        .into_any_element()
}

pub(super) fn render_filter_chip<F>(
    id: &str,
    label: String,
    active: bool,
    dot_hex: Option<u32>,
    tokens: ChromeUiTokens,
    on_click: F,
    cx: &App,
) -> AnyElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    div()
        .id(SharedString::from(id.to_owned()))
        .px_1p5()
        .py_0p5()
        .rounded_xs()
        .border_1()
        .border_color(if active {
            tokens.active_chip_border
        } else {
            tokens.ribbon_border
        })
        .bg(if active {
            tokens.active_chip_bg
        } else {
            tokens.ribbon_group_bg
        })
        .cursor_pointer()
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .when_some(dot_hex, |row, hex| {
                    row.child(div().size(px(6.0)).rounded_full().bg(gpui_kit::rgb(hex)))
                })
                .child(div().text_xs().child(label)),
        )
        .into_any_element()
}

pub(super) fn render_slot_icon_button<F>(
    id: &'static str,
    icon: IconName,
    enabled_tip: String,
    slot: &rocx_commands::SlotState,
    on_click: F,
) -> AnyElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let tip = if slot.enabled || slot.disabled_reason.is_empty() {
        enabled_tip
    } else {
        slot.disabled_reason.clone()
    };
    Button::new(id)
        .icon(lucide_15_icon(icon))
        .xsmall()
        .ghost()
        .compact()
        .disabled(!slot.enabled)
        .tooltip(tip)
        .when(!slot.enabled, |b| b.opacity(0.5).cursor_not_allowed())
        .when(slot.enabled, |b| {
            b.on_click(move |_, w, cx| on_click(w, cx))
        })
        .into_any_element()
}

pub(super) fn render_slot_label_button<F>(
    id: &'static str,
    label: String,
    slot: &rocx_commands::SlotState,
    fallback_tip: Option<&str>,
    on_click: F,
) -> AnyElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let tip = if slot.enabled {
        label.clone()
    } else if !slot.disabled_reason.is_empty() {
        slot.disabled_reason.clone()
    } else {
        fallback_tip.unwrap_or(&label).to_owned()
    };
    Button::new(id)
        .label(label)
        .xsmall()
        .outline()
        .disabled(!slot.enabled)
        .tooltip(tip)
        .when(!slot.enabled, |b| b.opacity(0.5).cursor_not_allowed())
        .when(slot.enabled, |b| {
            b.on_click(move |_, w, cx| on_click(w, cx))
        })
        .into_any_element()
}

pub(super) fn render_text_action_btn<F>(
    id: &str,
    icon: Option<IconName>,
    label: String,
    enabled: bool,
    disabled_tip: Option<&str>,
    on_click: F,
) -> AnyElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let tip = if enabled {
        label.clone()
    } else {
        disabled_tip.unwrap_or(&label).to_owned()
    };
    Button::new(SharedString::from(id.to_owned()))
        .when_some(icon, |b, ic| b.icon(lucide_15_icon(ic)))
        .label(label)
        .xsmall()
        .outline()
        .disabled(!enabled)
        .tooltip(tip)
        .when(!enabled, |b| b.opacity(0.5).cursor_not_allowed())
        .when(enabled, |b| b.on_click(move |_, w, cx| on_click(w, cx)))
        .into_any_element()
}

pub(super) fn project_comment_thread(
    thread: &CommentThread,
    active_comment_id: Option<&str>,
    author_colors: &BTreeMap<String, AuthorColorIndex>,
) -> CommentsPaneThreadItem {
    let replies = thread
        .replies
        .iter()
        .map(|reply| CommentsPaneReplyItem {
            comment_id: reply.id.clone(),
            author: reply.author.clone(),
            initials: reply.initials.clone(),
            date: reply.date.clone(),
            text: reply.text.clone(),
            color_index: if reply.author == thread.root.author {
                thread.author_color
            } else {
                author_colors
                    .get(&reply.author)
                    .copied()
                    .unwrap_or(thread.author_color)
            },
        })
        .collect();
    let active = active_comment_id.is_some_and(|cid| {
        thread.root.id == cid || thread.replies.iter().any(|reply| reply.id == cid)
    });

    CommentsPaneThreadItem {
        comment_id: thread.root.id.clone(),
        author: thread.root.author.clone(),
        initials: thread.root.initials.clone(),
        date: thread.root.date.clone(),
        text: thread.root.text.clone(),
        done: thread.done,
        color_index: thread.author_color,
        anchor_page: thread.anchor_page,
        anchor_y_pt: thread.anchor_y_pt,
        replies,
        active,
    }
}

pub(super) fn can_execute_cmd(
    session: &EditorSession,
    name: &str,
) -> rocx_commands::CanExecuteState {
    let Ok(cmd_id) = CommandId::new(name) else {
        return rocx_commands::CanExecuteState {
            enabled: false,
            active: false,
            reason_key: Some("disabledReason.unavailable"),
            reason: catalog(session.locale()).translate("disabledReason.unavailable"),
        };
    };
    session.can_execute(&cmd_id)
}

pub(super) fn disabled_reason_from(state: rocx_commands::CanExecuteState) -> Option<String> {
    if state.enabled || state.reason.trim().is_empty() {
        None
    } else {
        Some(state.reason)
    }
}

pub(super) fn make_command_request(
    name: &str,
    params: serde_json::Value,
) -> Result<CommandRequest, EngineError> {
    Ok(CommandRequest::new(CommandId::new(name)?, params))
}

pub(super) fn parse_numeric_id(raw: &str) -> (bool, u64) {
    raw.parse::<u64>()
        .map_or((true, u64::MAX), |num| (false, num))
}

pub(super) fn display_author(raw: &str, cat: &Catalog) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        cat.translate("comments.unknown")
    } else {
        trimmed.to_owned()
    }
}

pub(super) const fn rgba_to_hex(color: rocx_paint_ir::Rgba8) -> u32 {
    ((color.r as u32) << 16) | ((color.g as u32) << 8) | (color.b as u32)
}

pub(super) const fn revision_kind_label_key(kind: RevisionKind) -> &'static str {
    match kind {
        RevisionKind::Insertion | RevisionKind::CustomXmlInsert => "review.inserted",
        RevisionKind::Deletion | RevisionKind::CustomXmlDelete => "review.deleted",
        RevisionKind::MoveFrom | RevisionKind::CustomXmlMoveFrom => "review.movedFrom",
        RevisionKind::MoveTo | RevisionKind::CustomXmlMoveTo => "review.movedTo",
        RevisionKind::FormatChange => "revisions.runPropertiesChanged",
        RevisionKind::NumberingChange => "revisions.structuralDetails.numberingInsert",
        RevisionKind::ParagraphMarkInsert => "revisions.paragraphMarkInserted",
        RevisionKind::ParagraphMarkDelete => "revisions.paragraphMarkDeleted",
        RevisionKind::TableRowInsert => "revisions.structuralDetails.rowInsert",
        RevisionKind::TableRowDelete => "revisions.structuralDetails.rowDelete",
        RevisionKind::TableCellInsert => "revisions.structuralDetails.cellInsert",
        RevisionKind::TableCellDelete => "revisions.structuralDetails.cellDelete",
        RevisionKind::TableCellMerge => "revisions.structuralDetails.cellMerge",
    }
}

pub(super) fn story_badge_key(pkg: &OoxmlPackage, part_id: &PartId) -> &'static str {
    match story_scope_for_part_id(pkg, part_id) {
        Some(StoryScope::Body) => "navigation.goTo.groups.body",
        Some(StoryScope::HeaderFooter { ref rel_id }) => {
            let main_id = pkg.main_part_id();
            let is_footer = pkg
                .relationships()
                .for_owner(Some(main_id))
                .iter()
                .any(|rel| rel.id == *rel_id && rel.rel_type == REL_TYPE_FOOTER);
            if is_footer {
                "navigation.goTo.places.footer"
            } else {
                "navigation.goTo.places.header"
            }
        }
        Some(StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        }) => "navigation.goTo.places.footnote",
        Some(StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        }) => "navigation.goTo.places.endnote",
        Some(StoryScope::Comments) => "common.comment",
        None => {
            let key = part_name_key(part_id.as_str());
            if key.contains("footer") {
                "navigation.goTo.places.footer"
            } else if key.contains("header") {
                "navigation.goTo.places.header"
            } else if key.contains("footnote") {
                "navigation.goTo.places.footnote"
            } else if key.contains("endnote") {
                "navigation.goTo.places.endnote"
            } else if key.contains("comment") {
                "common.comment"
            } else {
                "navigation.goTo.groups.body"
            }
        }
    }
}

pub(super) fn format_group_snippet(group: &ChangeGroup) -> String {
    let mut joined = String::new();
    for summary in group.atoms.iter().map(ChangeAtom::summary_text) {
        for word in summary.split_whitespace() {
            if !joined.is_empty() {
                joined.push(' ');
            }
            joined.push_str(word);
            if joined.chars().count() >= MAX_SNIPPET_CHARS {
                return truncate_chars_with_ellipsis(&joined, MAX_SNIPPET_CHARS);
            }
        }
    }
    joined
}

pub(super) fn truncate_chars_with_ellipsis(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

pub(super) fn find_comment_anchor_in_layout(
    layout: &DocumentLayout,
    comment_id: &str,
) -> Option<(usize, f64)> {
    for page in layout.pages.iter() {
        for anchor in &page.comment_anchors {
            if anchor.comment_id == comment_id && anchor.anchor_y_pt.is_finite() {
                return Some((page.page_index, anchor.anchor_y_pt));
            }
        }
    }
    None
}

pub(super) fn story_scope_for_part_id(pkg: &OoxmlPackage, part_id: &PartId) -> Option<StoryScope> {
    let target_key = part_name_key(part_id.as_str());
    let main_id = pkg.main_part_id();
    if target_key == part_name_key(main_id.as_str()) {
        return Some(StoryScope::Body);
    }
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        let Some(target) = rel.resolved_target.as_ref() else {
            continue;
        };
        if rel.target_mode != TargetMode::Internal || part_name_key(target.as_str()) != target_key {
            continue;
        }
        match rel.rel_type.as_str() {
            REL_TYPE_HEADER | REL_TYPE_FOOTER => {
                return Some(StoryScope::HeaderFooter {
                    rel_id: rel.id.clone(),
                });
            }
            REL_TYPE_FOOTNOTES => {
                return Some(StoryScope::NotesPart {
                    note_kind: NoteKind::Footnote,
                });
            }
            REL_TYPE_ENDNOTES => {
                return Some(StoryScope::NotesPart {
                    note_kind: NoteKind::Endnote,
                });
            }
            REL_TYPE_COMMENTS => {
                return Some(StoryScope::Comments);
            }
            _ => {}
        }
    }
    match target_key.as_str() {
        "word/footnotes.xml" => Some(StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        }),
        "word/endnotes.xml" => Some(StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        }),
        "word/comments.xml" => Some(StoryScope::Comments),
        _ => None,
    }
}

pub(super) fn move_selection_to_part_paragraph(
    session: &mut EditorSession,
    part_id: &PartId,
    paragraph_id: NodeId,
) {
    let Some(story) = story_scope_for_part_id(session.package(), part_id) else {
        return;
    };
    let pos = CaretPosition {
        part_id: part_id.clone(),
        paragraph_id,
        utf16_offset: 0,
    };
    let _ = session.set_selection(DocumentSelection::collapsed(story, pos));
}

pub(super) fn find_group_paragraph(
    pkg: &OoxmlPackage,
    group: &ChangeGroup,
) -> Option<(PartId, NodeId)> {
    if let Some(found) = group
        .atoms
        .iter()
        .find_map(|atom| atom.paragraph_id.map(|pid| (atom.part_id.clone(), pid)))
    {
        return Some(found);
    }
    let part = pkg.part(&group.primary_part_id)?;
    if let Some(node) = find_element_in_part(part, group.primary_node_id)
        && let Some(pid) = first_paragraph_descendant(node, 0)
    {
        return Some((group.primary_part_id.clone(), pid));
    }
    first_paragraph_descendant(&part.root, 0).map(|pid| (group.primary_part_id.clone(), pid))
}

pub(super) fn first_paragraph_descendant(elem: &OoxmlElement, depth: usize) -> Option<NodeId> {
    if depth > MAX_SCAN_DEPTH {
        return None;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        return Some(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = first_paragraph_descendant(ce, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn find_comment_anchor_paragraph(
    pkg: &OoxmlPackage,
    comment_id: &str,
    preferred_part: Option<&PartId>,
) -> Option<(PartId, NodeId)> {
    if let Some(pid) = preferred_part
        && let Some(part) = pkg.part(pid)
        && let Some(para_id) = find_comment_anchor_in_part(part, comment_id)
    {
        return Some((pid.clone(), para_id));
    }
    if let Some(para_id) = find_comment_anchor_in_part(pkg.main_part(), comment_id) {
        return Some((pkg.main_part_id().clone(), para_id));
    }
    for (part_id, part) in pkg.parts() {
        if part_id == pkg.main_part_id() || preferred_part == Some(part_id) {
            continue;
        }
        if let Some(para_id) = find_comment_anchor_in_part(part, comment_id) {
            return Some((part_id.clone(), para_id));
        }
    }
    None
}

pub(super) fn find_comment_anchor_in_part(part: &OoxmlPart, comment_id: &str) -> Option<NodeId> {
    let mut stack = vec![(&part.root, None::<NodeId>, 0usize)];
    while let Some((elem, cur_para, depth)) = stack.pop() {
        if depth > MAX_SCAN_DEPTH {
            continue;
        }
        let next_para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            Some(elem.id)
        } else {
            cur_para
        };
        if (elem.is_wml("commentRangeStart")
            || elem.is_wml("commentRangeEnd")
            || elem.is_wml("commentReference"))
            && elem.wml_attr("id") == Some(comment_id)
            && let Some(pid) = next_para
        {
            return Some(pid);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((ce, next_para, depth + 1));
            }
        }
    }
    None
}
