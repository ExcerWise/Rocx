use super::*;

pub(super) fn render_virtual_grid(props: &DocumentLibraryProps<'_>) -> AnyElement {
    let Some(entity) = props.workspace_weak.upgrade() else {
        return div().into_any_element();
    };
    let layout = props.layout.clone();
    let callbacks = props.callbacks.clone();
    let tokens = props.tokens;
    let weak = props.workspace_weak.clone();
    let input = props.search_input.clone();
    let scroll = props.scroll.clone();
    let list_handle = scroll.clone();
    let list = v_virtual_list(
        entity,
        "doc-lib-grid",
        layout.sizes.clone(),
        move |view, range, _window, cx| {
            let cat = catalog(view.state.session.locale());
            let mut previews = std::collections::BTreeMap::new();
            for row in &layout.rows[range.clone()] {
                if let LibraryRow::Cards(paths, _) = row {
                    for path in &layout.model.visible_paths_order[paths.clone()] {
                        if previews.len() < crate::limits::MAX_LIBRARY_PREVIEWS {
                            previews.insert(path, view.library_preview(path, cx));
                        }
                    }
                }
            }
            // Keep version metadata bounded too, including failed probes for unsupported previews.
            if view.library_preview_keys.len() > crate::limits::MAX_LIBRARY_PREVIEWS * 2 {
                view.library_preview_keys.retain(|path, (_, key)| {
                    previews.contains_key(path)
                        || key
                            .as_ref()
                            .is_some_and(|k| view.library_preview_cache.contains(k))
                });
            }
            let props = DocumentLibraryProps {
                state: &view.state,
                layout: &layout,
                scroll: &list_handle,
                search_input: &input,
                due_picker: view.library_due_picker.as_ref().map(|(picker, _)| picker),
                workspace_weak: &weak,
                tokens,
                callbacks: callbacks.clone(),
            };
            range
                .map(|index| match &layout.rows[index] {
                    LibraryRow::Header(i, sub) => {
                        let root = &layout.model.sections[*i];
                        let (folder, title, hidden, collapsed, total, depth) = match sub {
                            Some(j) => {
                                let s = &root.subsections[*j];
                                (
                                    &s.folder_path,
                                    &s.title,
                                    s.show_hidden,
                                    s.collapsed,
                                    s.total_unfiltered_docs,
                                    s.depth,
                                )
                            }
                            None => (
                                &root.root_path,
                                &root.title,
                                root.show_hidden,
                                root.collapsed,
                                root.total_unfiltered_docs,
                                0,
                            ),
                        };
                        let header = render_folder_section_header(
                            FolderHeaderSpec {
                                id_prefix: format!("doc-lib-header-{index}"),
                                folder_path: folder.clone(),
                                title: title.clone(),
                                count: total,
                                show_hidden: hidden,
                                collapsed,
                                on_remove: Some({
                                    let owner = root.root_path.clone();
                                    let remove = props.callbacks.on_remove_folder.clone();
                                    Rc::new(move |folder, window, app| {
                                        remove(owner.clone(), folder, window, app)
                                    })
                                }),
                            },
                            &props,
                            cat,
                            cx,
                        );
                        div()
                            .w_full()
                            .ps(px(indent(depth)), cx)
                            .child(header)
                            .into_any_element()
                    }
                    LibraryRow::Message(key) => {
                        render_section_message(cat.translate(key), &props, cx)
                    }
                    LibraryRow::Cards(paths, depth) => {
                        let mut row = h_flex()
                            .flex_row_dir(cx)
                            .w_full()
                            .ps(px(indent(*depth)), cx)
                            .gap(px(12.));
                        for i in paths.clone() {
                            let path = &layout.model.visible_paths_order[i];
                            let item = DocumentLibraryCard {
                                file_name: path
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .into_owned(),
                                format_badge: format_badge_for_path(path),
                                is_hidden: layout
                                    .model
                                    .hidden_keys
                                    .contains(&crate::document_library::normalize_library_key(path)),
                                is_selected: view
                                    .state
                                    .chrome
                                    .document_library
                                    .selected_paths
                                    .iter()
                                    .any(|p| p == path),
                                preview: previews.remove(path).flatten(),
                                path: path.clone(),
                            };
                            row = row.child(render_library_card(
                                i.to_string(),
                                &item,
                                &props,
                                cat,
                                cx,
                            ));
                        }
                        row.into_any_element()
                    }
                })
                .collect::<Vec<_>>()
        },
    )
    .size_full()
    .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
    .track_scroll(&scroll);
    let drag_scroll = scroll.clone();
    div()
        .on_drag_move::<LibraryDrag>(move |event, window, _| {
            let pos = event.event.position;
            if event.bounds.contains(&pos) {
                let step = drag_scroll_step(
                    (pos.y - event.bounds.origin.y).into(),
                    event.bounds.size.height.into(),
                );
                if step != 0.0 {
                    let mut offset = drag_scroll.offset();
                    offset.y = (offset.y + px(step)).clamp(-drag_scroll.max_offset().y, px(0.0));
                    drag_scroll.set_offset(offset);
                    window.refresh();
                }
            }
        })
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .child(list)
        .child(
            div().absolute().inset_0().child(
                Scrollbar::new(&scroll)
                    .id("doc-lib-scrollbar")
                    .axis(ScrollbarAxis::Vertical)
                    .mode(ScrollbarMode::Always)
                    .viewport_from_layout(),
            ),
        )
        .into_any_element()
}

pub(super) fn render_section_message(
    message: String,
    props: &DocumentLibraryProps<'_>,
    cx: &App,
) -> AnyElement {
    div()
        .p_3()
        .rounded_sm()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.ribbon_group_bg)
        .text_xs()
        .line_height(relative(1.35))
        .text_color(cx.theme().muted_foreground)
        .child(message)
        .into_any_element()
}

pub(super) fn render_library_card(
    card_id: String,
    item: &DocumentLibraryCard,
    props: &DocumentLibraryProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let on_click = Rc::clone(&props.callbacks.on_card_click);
    let on_right = Rc::clone(&props.callbacks.on_card_right_click);
    let menu_actions = LibraryContextMenuActions {
        open: Rc::clone(&props.callbacks.on_context_open),
        open_as_copy: Rc::clone(&props.callbacks.on_context_open_as_copy),
        create_master: Rc::clone(&props.callbacks.on_context_create_master),
        hide: Rc::clone(&props.callbacks.on_context_hide),
        show: Rc::clone(&props.callbacks.on_context_show),
    };

    let click_path = item.path.clone();
    let right_path = item.path.clone();
    let menu_path = item.path.clone();
    let ws_weak = props.workspace_weak.clone();

    let border_color = if item.is_selected {
        cx.theme().primary
    } else {
        props.tokens.ribbon_border
    };
    let card_bg = if item.is_selected {
        cx.theme().primary.opacity(0.10)
    } else {
        props.tokens.ribbon_group_bg
    };

    let preview_size = props.state.settings.document_library.preview_size;
    let thumb = render_document_card_thumbnail(
        item.preview.as_ref(),
        IconName::FileText,
        preview_size,
        props.tokens,
        cat,
        cx,
    );

    let drag = LibraryDrag {
        path: item.path.clone(),
        workspace: ws_weak.clone(),
    };
    let locale = props.state.session.locale();
    let card = v_flex()
        .id(SharedString::from(format!("doc-lib-card-{card_id}")))
        .w(px(preview_size.document_card_width_px()))
        .p_3()
        .gap_2()
        .rounded_sm()
        .border_1()
        .border_color(border_color)
        .bg(card_bg)
        .cursor_pointer()
        .when(item.is_hidden, |el| el.opacity(0.68))
        .on_drag(drag, move |drag, _, _, app| {
            app.new(|_| DragLabel {
                locale,
                file: drag
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            })
        })
        .on_click(move |event, window, cx| {
            on_click(
                click_path.clone(),
                event.modifiers(),
                event.click_count(),
                window,
                cx,
            );
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            on_right(right_path.clone(), window, cx);
        })
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .gap_1p5()
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1p5()
                        .child(lucide_15_icon(IconName::FileText).text_color(cx.theme().primary))
                        .child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_xs()
                                .bg(cx.theme().secondary)
                                .text_xs()
                                .line_height(relative(1.35))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(item.format_badge.clone()),
                        ),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1()
                        .when(item.is_hidden, |row| {
                            row.child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_xs()
                                    .bg(cx.theme().muted)
                                    .text_xs()
                                    .line_height(relative(1.35))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(cat.translate("documentLibrary.hiddenBadge")),
                            )
                        })
                        .when(item.is_selected, |row| {
                            row.child(
                                lucide_15_icon(IconName::Check).text_color(cx.theme().primary),
                            )
                        }),
                ),
        )
        .child(div().w_full().flex().justify_center().child(thumb))
        .child(
            div()
                .w_full()
                .text_sm()
                .line_height(relative(1.35))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(item.file_name.clone()),
        );

    card.context_menu(move |menu, _window, cx| {
        build_library_card_context_menu(menu, &menu_path, &ws_weak, &menu_actions, cx)
    })
    .into_any_element()
}

pub(super) fn build_library_card_context_menu(
    mut menu: PopupMenu,
    card_path: &Path,
    ws_weak: &WeakEntity<AppWorkspaceView>,
    actions: &LibraryContextMenuActions,
    cx: &App,
) -> PopupMenu {
    let Some(ws_ent) = ws_weak.upgrade() else {
        return menu;
    };
    let ws = ws_ent.read(cx);
    let cat = catalog(ws.state.session.locale());
    let spec = resolve_library_context_menu_spec(&ws.state, card_path);

    let open_targets = spec.targets.clone();
    let open_cb = Rc::clone(&actions.open);
    menu = menu.item(
        PopupMenuItem::new(cat.translate("documentLibrary.open"))
            .icon(lucide_15_icon(IconName::FileText))
            .on_click(move |_, window, app| open_cb(open_targets.clone(), window, app)),
    );

    let copy_targets = spec.targets.clone();
    let copy_cb = Rc::clone(&actions.open_as_copy);
    menu = menu.item(
        PopupMenuItem::new(cat.translate("documentLibrary.openAsCopy"))
            .icon(lucide_15_icon(IconName::Copy))
            .on_click(move |_, window, app| copy_cb(copy_targets.clone(), window, app)),
    );

    if spec.show_create_master {
        let master_targets = spec.targets.clone();
        let master_cb = Rc::clone(&actions.create_master);
        menu = menu.item(
            PopupMenuItem::new(cat.translate("documentLibrary.createMaster"))
                .icon(lucide_15_icon(IconName::BookMarked))
                .disabled(!spec.enable_create_master)
                .on_click(move |_, window, app| master_cb(master_targets.clone(), window, app)),
        );
    }

    if let Some(bar_labels) = ws.state.edition_hooks.library_bar_labels(&ws.state.session)
        && let Some(meta_id) = ws
            .state
            .edition_hooks
            .library_metadata_action_id(&ws.state.session)
    {
        let meta_targets = spec.targets.clone();
        let w_meta = ws_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(bar_labels.edit_metadata)
                .icon(lucide_15_icon(IconName::Pencil))
                .on_click(move |_, window, app| {
                    let targets = meta_targets.clone();
                    let _ = w_meta.update(app, |view, cx| {
                        view.state.chrome.document_library.selected_paths = targets;
                        view.open_library_metadata_dialog(meta_id, window, cx);
                    });
                }),
        );
    }

    menu = menu.separator();
    if spec.show_hide {
        let hide_targets = spec.targets.clone();
        let hide_cb = Rc::clone(&actions.hide);
        menu = menu.item(
            PopupMenuItem::new(cat.translate("documentLibrary.hide"))
                .icon(lucide_15_icon(IconName::EyeOff))
                .on_click(move |_, window, app| hide_cb(hide_targets.clone(), window, app)),
        );
    }
    if spec.show_unhide {
        let show_targets = spec.targets.clone();
        let show_cb = Rc::clone(&actions.show);
        menu = menu.item(
            PopupMenuItem::new(cat.translate("documentLibrary.show"))
                .icon(lucide_15_icon(IconName::Eye))
                .on_click(move |_, window, app| show_cb(show_targets.clone(), window, app)),
        );
    }
    menu
}
