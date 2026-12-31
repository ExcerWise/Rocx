use super::*;

pub(super) fn outline_action_btn(
    id: &'static str,
    icon: IconName,
    label: String,
    enabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    Button::new(SharedString::from(id))
        .icon(lucide_15_icon(icon))
        .label(label)
        .disabled(!enabled)
        .small()
        .ghost()
        .on_click(move |_, window, cx| on_click(window, cx))
        .into_any_element()
}

pub(super) fn render_master_document_outline_strip(
    props: &OutlineWorkspaceProps<'_>,
    caps: &OutlineMasterToolbarCaps,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let master_st = slot_state(props.session, "master.manage");
    let expand_label = cat.translate(if caps.expanded {
        "outline.collapseSubdocuments"
    } else {
        "outline.expandSubdocuments"
    });
    let expand_icon = if caps.expanded {
        IconName::FoldVertical
    } else {
        IconName::UnfoldVertical
    };
    let lock_label = cat.translate(if caps.active_locked {
        "outline.unlockSubdocument"
    } else {
        "outline.lockSubdocument"
    });
    let lock_icon = if caps.active_locked {
        IconName::LockOpen
    } else {
        IconName::Lock
    };

    let d_expand = Rc::clone(&props.on_slot);
    let d_create = Rc::clone(&props.on_slot);
    let d_insert = Rc::clone(&props.on_slot);
    let d_unlink = Rc::clone(&props.on_slot);
    let d_merge = Rc::clone(&props.on_slot);
    let d_split = Rc::clone(&props.on_slot);
    let d_lock = Rc::clone(&props.on_slot);

    let create_payload = caps
        .create_start_block_id
        .map(|id| json!({ "startBlockId": id.0 }));
    let insert_payload = caps
        .insert_after_block_id
        .map(|id| json!({ "insertAfterBlockId": id.0 }));
    let unlink_payload = caps
        .unlink_rel_id
        .as_ref()
        .map(|rid| json!({ "relId": rid }));
    let merge_payload =
        (!caps.merge_rel_ids.is_empty()).then(|| json!({ "relIds": caps.merge_rel_ids }));
    let split_payload = caps
        .split_node_id
        .map(|id| json!({ "splitBeforeNodeId": id.0 }));
    let lock_payload = caps.active_rel_id.as_ref().map(|rid| {
        json!({
            "relId": rid,
            "locked": !caps.active_locked,
        })
    });

    h_flex()
        .id("outline-master-doc-strip")
        .flex_row_dir(cx)
        .w_full()
        .px_3()
        .py_1()
        .gap_1p5()
        .flex_wrap()
        .items_center()
        .bg(props.tokens.pane_bg)
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .px_1p5()
                .child(cat.translate("outline.subdocumentBadge")),
        )
        .child(outline_action_btn(
            "outline-master-expand-collapse",
            expand_icon,
            expand_label,
            caps.can_expand_collapse,
            move |window, cx| d_expand("master.expandCollapse", None, window, cx),
        ))
        .child(outline_action_btn(
            "outline-master-create",
            IconName::FilePlus,
            cat.translate("outline.createSubdocument"),
            caps.can_create,
            move |window, cx| {
                d_create(
                    "master.createSubDocument",
                    create_payload.clone(),
                    window,
                    cx,
                );
            },
        ))
        .child(outline_action_btn(
            "outline-master-insert",
            IconName::FolderOpen,
            cat.translate("outline.insertSubdocument"),
            caps.can_insert,
            move |window, cx| {
                d_insert(
                    "master.insertSubDocument",
                    insert_payload.clone(),
                    window,
                    cx,
                );
            },
        ))
        .child(outline_action_btn(
            "outline-master-unlink",
            IconName::Unlink,
            cat.translate("outline.unlinkSubdocument"),
            caps.can_unlink,
            move |window, cx| {
                d_unlink(
                    "master.unlinkSubDocument",
                    unlink_payload.clone(),
                    window,
                    cx,
                );
            },
        ))
        .child(outline_action_btn(
            "outline-master-merge",
            IconName::GitMerge,
            cat.translate("outline.mergeSubdocuments"),
            caps.can_merge,
            move |window, cx| {
                d_merge(
                    "master.mergeSubDocuments",
                    merge_payload.clone(),
                    window,
                    cx,
                );
            },
        ))
        .child(outline_action_btn(
            "outline-master-split",
            IconName::SquareSplitVertical,
            cat.translate("outline.splitSubdocument"),
            caps.can_split,
            move |window, cx| {
                d_split("master.splitSubDocument", split_payload.clone(), window, cx);
            },
        ))
        .child(outline_action_btn(
            "outline-master-lock",
            lock_icon,
            lock_label,
            caps.can_toggle_lock,
            move |window, cx| {
                d_lock("master.toggleLock", lock_payload.clone(), window, cx);
            },
        ))
        .child(outline_slot_btn(
            "master.manage",
            IconName::BookOpenText,
            cat.translate("outline.manageSubdocuments"),
            &master_st,
            &props.on_slot,
        ))
        .into_any_element()
}

pub(super) fn render_outline_toolbar(
    props: &OutlineWorkspaceProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let promote_st = slot_state(props.session, "outline.promote");
    let demote_st = slot_state(props.session, "outline.demote");
    let demote_body_st = slot_state(props.session, "outline.demoteToBody");
    let move_up_st = slot_state(props.session, "outline.moveUp");
    let move_down_st = slot_state(props.session, "outline.moveDown");

    let selected_row = props
        .selected_node_id
        .and_then(|id| props.rows.iter().find(|r| r.node_id == id));
    let can_expand = selected_row.is_some_and(|r| r.has_children && r.is_collapsed);
    let can_collapse = selected_row.is_some_and(|r| r.has_children && !r.is_collapsed);

    let on_expand = Rc::clone(&props.on_expand_selected);
    let on_collapse = Rc::clone(&props.on_collapse_selected);
    let on_first_line = Rc::clone(&props.on_toggle_first_line_only);
    let on_formatting = Rc::clone(&props.on_toggle_text_formatting);
    let on_close = Rc::clone(&props.on_close_outline);
    let on_show_doc = Rc::clone(&props.on_slot);
    let show_doc_label = cat.translate(if props.state.show_master_document_tools {
        "outline.hideDocument"
    } else {
        "outline.showDocument"
    });

    let main_strip = h_flex()
        .id("outline-contextual-toolbar")
        .flex_row_dir(cx)
        .w_full()
        .px_3()
        .py_1p5()
        .gap_1p5()
        .flex_wrap()
        .items_center()
        .bg(props.tokens.pane_bg)
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().primary)
                .px_1p5()
                .child(cat.translate("outline.toolbarLabel")),
        )
        .child(outline_slot_btn(
            "outline.promote",
            IconName::ArrowLeft,
            cat.translate("outline.promote"),
            &promote_st,
            &props.on_slot,
        ))
        .child(outline_slot_btn(
            "outline.demote",
            IconName::ArrowRight,
            cat.translate("outline.demote"),
            &demote_st,
            &props.on_slot,
        ))
        .child(outline_slot_btn(
            "outline.demoteToBody",
            IconName::ChevronsRight,
            cat.translate("outline.demoteToBody"),
            &demote_body_st,
            &props.on_slot,
        ))
        .child(outline_slot_btn(
            "outline.moveUp",
            IconName::ArrowUp,
            cat.translate("outline.moveUp"),
            &move_up_st,
            &props.on_slot,
        ))
        .child(outline_slot_btn(
            "outline.moveDown",
            IconName::ArrowDown,
            cat.translate("outline.moveDown"),
            &move_down_st,
            &props.on_slot,
        ))
        .child(
            Button::new("outline-tb-expand")
                .icon(lucide_15_icon(IconName::SquarePlus))
                .label(cat.translate("outline.expand"))
                .disabled(!can_expand)
                .small()
                .ghost()
                .on_click(move |_, window, cx| on_expand(window, cx)),
        )
        .child(
            Button::new("outline-tb-collapse")
                .icon(lucide_15_icon(IconName::SquareMinus))
                .label(cat.translate("outline.collapse"))
                .disabled(!can_collapse)
                .small()
                .ghost()
                .on_click(move |_, window, cx| on_collapse(window, cx)),
        )
        .child(render_show_level_dropdown(
            props.state,
            cat,
            &props.on_set_show_level,
        ))
        .child(
            Button::new("outline-tb-formatting")
                .label(cat.translate("outline.showTextFormatting"))
                .selected(props.state.show_text_formatting)
                .small()
                .outline()
                .on_click(move |_, window, cx| on_formatting(window, cx)),
        )
        .child(
            Button::new("outline-tb-first-line")
                .label(cat.translate("outline.firstLineOnly"))
                .selected(props.state.show_first_line_only)
                .small()
                .outline()
                .on_click(move |_, window, cx| on_first_line(window, cx)),
        )
        .child(
            Button::new("outline-tb-show-document")
                .icon(lucide_15_icon(IconName::BookOpenText))
                .label(show_doc_label)
                .selected(props.state.show_master_document_tools)
                .small()
                .outline()
                .on_click(move |_, window, cx| {
                    on_show_doc("master.showDocument", None, window, cx)
                }),
        )
        .child(div().flex_1())
        .child(
            Button::new("outline-tb-close")
                .icon(lucide_15_icon(IconName::X))
                .label(cat.translate("outline.close"))
                .small()
                .outline()
                .on_click(move |_, window, cx| on_close(window, cx)),
        );

    if !props.state.show_master_document_tools {
        return main_strip.into_any_element();
    }

    let caps = compute_outline_master_toolbar_caps(
        props.session,
        props.state,
        props.rows,
        props.selected_node_id,
    );
    v_flex()
        .w_full()
        .child(main_strip)
        .child(render_master_document_outline_strip(props, &caps, cat, cx))
        .into_any_element()
}

pub(super) fn row_indent_px(level: Option<u8>) -> f32 {
    match level {
        Some(lvl) => f32::from(lvl.saturating_sub(1)) * INDENT_STEP_PX,
        None => BODY_INDENT_OFFSET_PX,
    }
}

pub(super) const OUTLINE_ROW_LINE_HEIGHT_RATIO: f32 = 1.5;

pub(super) fn row_line_height_px(font_px: f32) -> f32 {
    (font_px.max(1.0) * OUTLINE_ROW_LINE_HEIGHT_RATIO).ceil()
}

pub(super) fn row_font_size_px(row: &OutlineRow, show_formatting: bool) -> f32 {
    if !show_formatting {
        return 13.5;
    }
    if let Some(half_pt) = row.font_size_half_pt {
        return (half_pt as f32 * 0.5).clamp(11.0, 26.0);
    }
    match row.level {
        Some(1) => 19.0,
        Some(2) => 16.0,
        Some(3) => 14.5,
        Some(4..=9) => 13.5,
        _ => 13.0,
    }
}

pub(super) fn render_outline_twisty(
    row: &OutlineRow,
    cat: &Catalog,
    on_toggle_collapse: &OutlineNodeDispatcher,
    cx: &App,
) -> AnyElement {
    if let Some(_lvl) = row.level {
        let icon = if row.is_collapsed {
            IconName::SquarePlus
        } else {
            IconName::SquareMinus
        };
        let tip = if row.is_collapsed {
            cat.translate("outline.expand")
        } else {
            cat.translate("outline.collapse")
        };
        let node_id = row.node_id;
        let toggle = Rc::clone(on_toggle_collapse);
        Button::new(SharedString::from(format!("outline-twisty-{}", node_id.0)))
            .icon(lucide_15_icon(icon))
            .tooltip(tip)
            .disabled(!row.has_children)
            .xsmall()
            .ghost()
            .on_click(move |_, window, cx| {
                toggle(node_id, window, cx);
            })
            .into_any_element()
    } else {
        div()
            .w(px(22.0))
            .h(px(22.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child(lucide_15_icon(IconName::CircleDot).size(px(12.0)))
            .into_any_element()
    }
}

pub(super) fn render_outline_row_content(
    row: &OutlineRow,
    is_selected: bool,
    font_px: f32,
    props: &OutlineWorkspaceProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let show_fmt = props.state.show_text_formatting;
    let is_bold = show_fmt && (row.bold || row.level.is_some());
    let is_italic = show_fmt && row.italic;
    let line_height_px = row_line_height_px(font_px);

    if row.subdoc_target.is_none()
        && is_selected
        && !row.is_table
        && props.can_edit_inline
        && let Some(input) = props.inline_input
    {
        return Input::new(input)
            .cleanable(false)
            .appearance(false)
            .flex_1()
            .min_w_0()
            .h_auto()
            .min_h(px(line_height_px))
            .py_0()
            .px_0()
            .text_size(px(font_px))
            .line_height(px(line_height_px))
            .into_any_element();
    }

    if let Some(target_path) = row.subdoc_target.as_deref() {
        return render_subdocument_outline_card(
            row.node_id,
            target_path,
            row.subdoc_rel_id.as_deref().unwrap_or(""),
            props,
            cat,
            cx,
        );
    }

    let is_empty = row.text.trim().is_empty();
    let display_text = if is_empty {
        cat.translate("outline.emptyParagraph")
    } else {
        row.text.clone()
    };
    let mut text_div = div()
        .flex_1()
        .min_w_0()
        .text_size(px(font_px))
        .line_height(px(line_height_px))
        .when(is_empty, |el| el.text_color(cx.theme().muted_foreground))
        .when(!is_empty && show_fmt, |el| {
            if let Some(ref hex) = row.color_hex {
                el.text_color(rgb(parse_rgb_hex_u24(hex)))
            } else {
                el
            }
        })
        .when(is_bold, |el| el.font_weight(FontWeight::SEMIBOLD))
        .when(is_italic, |el| el.italic());
    if props.state.show_first_line_only {
        text_div = text_div.truncate();
    }
    text_div.child(display_text).into_any_element()
}

pub(super) fn outline_click_modifiers(ev: &ClickEvent) -> (bool, bool) {
    match ev {
        ClickEvent::Mouse(m) => (
            m.down.modifiers.control
                || m.down.modifiers.platform
                || m.up.modifiers.control
                || m.up.modifiers.platform,
            m.down.modifiers.shift || m.up.modifiers.shift,
        ),
        _ => (false, false),
    }
}

pub(super) fn subdoc_display_filename(target_path: &str) -> &str {
    Path::new(target_path)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(target_path)
}

pub(super) fn render_subdocument_outline_card(
    node_id: NodeId,
    target_path: &str,
    rel_id: &str,
    props: &OutlineWorkspaceProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let dispatch_expand = Rc::clone(&props.on_slot);
    let dispatch_manage = Rc::clone(&props.on_slot);
    let on_open = Rc::clone(&props.on_open_subdoc);
    let on_select_subdoc = Rc::clone(&props.on_select_subdoc);
    let on_select_row = Rc::clone(&props.on_select_row);

    let badge = cat.translate("outline.subdocumentBadge");
    let expand_lbl = cat.translate("outline.expand");
    let open_lbl = cat.translate("common.open");
    let manage_lbl = cat.translate("outline.manageSubdocuments");
    let locked_lbl = cat.translate("dialogs.masterDocument.badgeLocked");

    let is_locked = !rel_id.is_empty() && props.session.subdoc_lock_state(rel_id);
    let is_subdoc_selected =
        !rel_id.is_empty() && props.state.selected_subdoc_rel_ids.contains(rel_id);
    let can_expand = slot_state(props.session, "master.expandCollapse").enabled;
    let detail = if rel_id.is_empty() {
        target_path.to_owned()
    } else {
        format!("{target_path} [{rel_id}]")
    };
    let rel_owned = rel_id.to_owned();
    let target_owned = target_path.to_owned();

    h_flex()
        .id(SharedString::from(format!(
            "outline-subdoc-card-{}",
            node_id.0
        )))
        .flex_row_dir(cx)
        .flex_1()
        .min_w_0()
        .min_h(px(30.0))
        .items_center()
        .gap_2()
        .px_2p5()
        .py_1()
        .rounded_sm()
        .border_1()
        .border_color(if is_subdoc_selected {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .bg(if is_subdoc_selected {
            cx.theme().primary.opacity(0.08)
        } else {
            cx.theme().muted
        })
        .on_click(move |ev, window, cx| {
            let (multi, shift) = outline_click_modifiers(ev);
            if !rel_owned.is_empty() {
                on_select_subdoc(rel_owned.clone(), multi, shift, window, cx);
            }
            on_select_row(node_id, window, cx);
        })
        .child(lucide_15_icon(IconName::FileText))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().primary)
                .child(badge),
        )
        .when(is_locked, |el| {
            el.child(
                h_flex()
                    .flex_row_dir(cx)
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(cx.theme().warning.opacity(0.18))
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(lucide_15_icon(IconName::Lock).size(px(11.0)))
                    .child(locked_lbl.clone()),
            )
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .line_height(gpui_kit::relative(OUTLINE_ROW_LINE_HEIGHT_RATIO))
                .child(detail),
        )
        .child(
            Button::new(SharedString::from(format!(
                "outline-subdoc-expand-{}",
                node_id.0
            )))
            .label(expand_lbl)
            .disabled(!can_expand)
            .xsmall()
            .outline()
            .on_click(move |_, window, cx| {
                dispatch_expand("master.expandCollapse", None, window, cx);
            }),
        )
        .child(
            Button::new(SharedString::from(format!(
                "outline-subdoc-open-{}",
                node_id.0
            )))
            .icon(lucide_15_icon(IconName::FolderOpen))
            .label(open_lbl)
            .xsmall()
            .outline()
            .on_click(move |_, window, cx| {
                on_open(target_owned.clone(), window, cx);
            }),
        )
        .child(
            Button::new(SharedString::from(format!(
                "outline-subdoc-manage-{}",
                node_id.0
            )))
            .label(manage_lbl)
            .xsmall()
            .outline()
            .on_click(move |_, window, cx| {
                dispatch_manage("master.manage", None, window, cx);
            }),
        )
        .into_any_element()
}

pub(super) fn render_expanded_subdoc_header(
    entry: &ExpandedSubdocState,
    idx: usize,
    props: &OutlineWorkspaceProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_selected = props.state.selected_subdoc_rel_ids.contains(&entry.rel_id);
    let filename = subdoc_display_filename(&entry.target_path).to_owned();
    let locked_lbl = cat.translate("dialogs.masterDocument.badgeLocked");
    let ro_lbl = cat.translate("dialogs.masterDocument.badgeReadOnly");
    let mod_lbl = cat.translate("dialogs.masterDocument.badgeModified");
    let open_lbl = cat.translate("common.open");
    let on_select = Rc::clone(&props.on_select_subdoc);
    let on_open = Rc::clone(&props.on_open_subdoc);
    let rel_owned = entry.rel_id.clone();
    let target_owned = entry.target_path.clone();

    h_flex()
        .id(("outline-expanded-subdoc-hdr", idx))
        .flex_row_dir(cx)
        .w_full()
        .min_h(px(26.0))
        .items_center()
        .gap_2()
        .px_2p5()
        .py_1()
        .mt_1()
        .rounded_t_sm()
        .border_t_1()
        .border_l_2()
        .border_color(if entry.locked {
            cx.theme().warning
        } else if is_selected {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .bg(if is_selected {
            cx.theme().primary.opacity(0.12)
        } else {
            cx.theme().muted.opacity(0.65)
        })
        .cursor_pointer()
        .on_click(move |ev, window, cx| {
            let (multi, shift) = outline_click_modifiers(ev);
            on_select(rel_owned.clone(), multi, shift, window, cx);
        })
        .child(lucide_15_icon(IconName::FileText).size(px(13.0)))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(filename),
        )
        .when(entry.dirty, |el| {
            el.child(
                div()
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded_full()
                    .bg(cx.theme().primary),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().primary)
                    .child(mod_lbl),
            )
        })
        .when(entry.locked, |el| {
            el.child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(cx.theme().warning.opacity(0.18))
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(lucide_15_icon(IconName::Lock).size(px(11.0)))
                    .child(locked_lbl),
            )
        })
        .when(entry.os_read_only, |el| {
            el.child(
                div()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(cx.theme().secondary)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(ro_lbl),
            )
        })
        .child(div().flex_1())
        .child(
            Button::new(("outline-expanded-subdoc-open", idx))
                .icon(lucide_15_icon(IconName::FolderOpen))
                .label(open_lbl)
                .xsmall()
                .ghost()
                .on_click(move |_, window, cx| {
                    on_open(target_owned.clone(), window, cx);
                }),
        )
        .into_any_element()
}

pub(super) fn render_expanded_subdoc_footer(entry: &ExpandedSubdocState, cx: &App) -> AnyElement {
    let filename = subdoc_display_filename(&entry.target_path).to_owned();
    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_h(px(18.0))
        .items_center()
        .gap_2()
        .px_2p5()
        .py_0p5()
        .mb_1()
        .border_b_1()
        .border_l_2()
        .border_color(if entry.locked {
            cx.theme().warning.opacity(0.6)
        } else {
            cx.theme().border
        })
        .child(div().flex_1().h(px(1.0)).bg(cx.theme().border))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(filename),
        )
        .into_any_element()
}

pub(super) fn render_outline_row(
    row: &OutlineRow,
    owning_subdoc: Option<&ExpandedSubdocState>,
    props: &OutlineWorkspaceProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_selected = props.selected_node_id == Some(row.node_id);
    let indent = row_indent_px(row.level);
    let font_px = row_font_size_px(row, props.state.show_text_formatting);
    let level_badge = match row.level {
        Some(lvl) => format!("H{lvl}"),
        None if row.is_table => "TBL".to_owned(),
        None if row.subdoc_target.is_some() => "DOC".to_owned(),
        None => "•".to_owned(),
    };
    let on_select = Rc::clone(&props.on_select_row);
    let node_id = row.node_id;
    let content_elem = render_outline_row_content(row, is_selected, font_px, props, cat, cx);

    let mut row_el = h_flex()
        .id(ElementId::Name(SharedString::from(format!(
            "outline-row-{}",
            row.node_id.0
        ))))
        .flex_row_dir(cx)
        .w_full()
        .min_h(px(26.0))
        .items_center()
        .gap_2()
        .py_1()
        .pr_3()
        .pl(px(12.0 + indent))
        .rounded_sm()
        .border_1()
        .border_color(if is_selected {
            cx.theme().ring
        } else {
            gpui_kit::transparent_black()
        })
        .bg(if is_selected {
            cx.theme().list_active
        } else if owning_subdoc.is_some() {
            cx.theme().muted.opacity(0.25)
        } else {
            gpui_kit::transparent_black()
        });

    if let Some(sub) = owning_subdoc {
        row_el = row_el.border_l_2().border_color(if sub.locked {
            cx.theme().warning.opacity(0.75)
        } else {
            cx.theme().primary.opacity(0.45)
        });
    }

    row_el
        .hover(|s| {
            if is_selected {
                s
            } else {
                s.bg(cx.theme().list_hover)
            }
        })
        .on_click(move |_, window, cx| {
            on_select(node_id, window, cx);
        })
        .child(render_outline_twisty(
            row,
            cat,
            &props.on_toggle_collapse,
            cx,
        ))
        .child(
            div()
                .w(px(28.0))
                .flex_shrink_0()
                .text_xs()
                .line_height(gpui_kit::relative(OUTLINE_ROW_LINE_HEIGHT_RATIO))
                .text_color(cx.theme().muted_foreground)
                .child(level_badge),
        )
        .child(content_elem)
        .into_any_element()
}

/// Renders the contextual Outline toolbar and scrollable editable outline canvas.
#[must_use]
pub fn render_outline_workspace(props: &OutlineWorkspaceProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.session.locale());
    let toolbar = render_outline_toolbar(props, cat, cx);

    let surface_tokens =
        DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), props.session.dark_canvas());
    let mut list = v_flex()
        .id("outline-rows-list")
        .w_full()
        .max_w(px(980.0))
        .mx_auto()
        .my_4()
        .p_5()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(cx.theme().background);

    let expanded = props.session.is_master_expanded();
    let row_owners: Vec<Option<&ExpandedSubdocState>> = props
        .rows
        .iter()
        .map(|row| {
            if expanded {
                props.session.owning_subdoc_for_node(row.node_id)
            } else {
                None
            }
        })
        .collect();

    for (idx, row) in props.rows.iter().enumerate() {
        let cur_owner = row_owners[idx];
        let prev_rel = idx
            .checked_sub(1)
            .and_then(|pi| row_owners[pi].map(|e| e.rel_id.as_str()));
        let next_rel = row_owners
            .get(idx + 1)
            .and_then(|o| o.map(|e| e.rel_id.as_str()));

        if let Some(entry) = cur_owner
            && prev_rel != Some(entry.rel_id.as_str())
        {
            list = list.child(render_expanded_subdoc_header(entry, idx, props, cat, cx));
        }

        list = list.child(render_outline_row(row, cur_owner, props, cat, cx));

        if let Some(entry) = cur_owner
            && next_rel != Some(entry.rel_id.as_str())
        {
            list = list.child(render_expanded_subdoc_footer(entry, cx));
        }
    }

    v_flex()
        .id("outline-workspace")
        .flex_1()
        .w_full()
        .h_full()
        .min_h_0()
        .bg(surface_tokens.workspace_bg)
        .child(toolbar)
        .child(
            div()
                .id("outline-scroll-container")
                .flex_1()
                .w_full()
                .min_h_0()
                .px_4()
                .overflow_y_scrollbar()
                .child(list),
        )
        .into_any_element()
}
