use super::*;

pub(super) fn build_output_panel(
    st: &ConvertToMasterDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    host: &super::super::DialogHost,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_browse = weak.clone();
    let folder_col = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.convertMaster.targetFolder")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .gap_1p5()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(input_control_full_width(host, "convert_master.target_dir")),
                )
                .child(
                    Button::new("cm-browse-folder")
                        .small()
                        .flex_shrink_0()
                        .outline()
                        .disabled(st.is_converting)
                        .icon(lucide_15_icon(IconName::FolderOpen))
                        .label(cat.translate("dialogs.convertMaster.browseFolder"))
                        .on_click(move |_, window, app| {
                            let _ = w_browse.update(app, |view, cx| {
                                view.open_native_folder_dialog_for_convert_master(window, cx);
                            });
                        }),
                ),
        );

    let master_col = v_flex()
        .w(px(230.0))
        .flex_shrink_0()
        .gap_1()
        .child(
            div()
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.convertMaster.masterFilename")),
        )
        .child(input_control_full_width(host, "convert_master.master_name"));

    let prefix_col = v_flex()
        .w(px(170.0))
        .flex_shrink_0()
        .gap_1()
        .child(
            div()
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.convertMaster.filenamePrefix")),
        )
        .child(input_control_full_width(host, "convert_master.prefix"));

    let layout_opts = [
        (
            MasterFolderLayout::SameFolder,
            cat.translate("dialogs.convertMaster.layoutSameFolder"),
        ),
        (
            MasterFolderLayout::AllInSubfolder,
            cat.translate("dialogs.convertMaster.layoutAllInSubfolder"),
        ),
        (
            MasterFolderLayout::SubdocsInSubfolder,
            cat.translate("dialogs.convertMaster.layoutSubdocsInSubfolder"),
        ),
    ];
    let w_layout = weak.clone();
    let layout_radio = render_radio_selector(
        "cm-folder-layout-radio",
        &layout_opts,
        st.folder_layout,
        false,
        move |mode, window, app| {
            let _ = w_layout.update(app, |view, cx| {
                view.dialog_host.convert_master.set_folder_layout(mode);
                let sub_name = view.dialog_host.convert_master.subfolder_name.clone();
                view.dialog_host
                    .set_input_text("convert_master.subfolder", &sub_name, window, cx);
                cx.notify();
            });
        },
        cx,
    );

    let show_subfolder = st.folder_layout != MasterFolderLayout::SameFolder;
    let subfolder_col = show_subfolder.then(|| {
        v_flex()
            .w(px(190.0))
            .flex_shrink_0()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .line_height(relative(1.35))
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.convertMaster.subfolderName")),
            )
            .child(input_control_full_width(host, "convert_master.subfolder"))
            .into_any_element()
    });

    let path_preview = match &st.planned_paths {
        Ok(planned) => Some(format!(
            "{}  |  {}",
            planned.master_path.display(),
            planned.subdoc_dir.display()
        )),
        Err(err) if !err.is_empty() => Some(err.clone()),
        Err(_) => None,
    };

    let w_open = weak.clone();
    let open_cb = render_checkbox_line(
        "cm-open-after-create",
        cat.translate("dialogs.convertMaster.openAfterCreate"),
        st.open_after_create,
        move |checked, _, app| {
            let _ = w_open.update(app, |view, cx| {
                view.dialog_host.convert_master.open_after_create = *checked;
                cx.notify();
            });
        },
    );

    let w_overwrite = weak.clone();
    let overwrite_cb = render_checkbox_line(
        "cm-overwrite-existing",
        cat.translate("dialogs.convertMaster.overwriteExisting"),
        st.overwrite_existing,
        move |checked, _, app| {
            let _ = w_overwrite.update(app, |view, cx| {
                view.dialog_host.convert_master.overwrite_existing = *checked;
                view.dialog_host.convert_master.validation_error = None;
                cx.notify();
            });
        },
    );

    v_flex()
        .w_full()
        .flex_shrink_0()
        .p_2()
        .gap_1p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted.opacity(0.35))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .gap_2()
                .child(folder_col)
                .child(master_col)
                .child(prefix_col),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_start()
                .gap_3()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(section_heading(
                            cat.translate("dialogs.convertMaster.placementLabel"),
                            cx,
                        ))
                        .child(layout_radio),
                )
                .children(subfolder_col),
        )
        .when_some(path_preview, |el, preview| {
            el.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .line_height(relative(1.35))
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(preview),
            )
        })
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .gap_4()
                .child(open_cb)
                .child(overwrite_cb),
        )
        .into_any_element()
}

pub(super) fn build_convert_master_footer(
    st: &ConvertToMasterDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let summary_text = if st.is_converting {
        cat.translate("dialogs.convertMaster.busyCreating")
    } else {
        fmt_key(
            cat,
            "dialogs.convertMaster.footerSummary",
            &[("count", &st.splits.len().to_string())],
        )
    };
    let w_cancel = weak.clone();
    let w_ok = weak;

    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .line_height(relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .truncate()
                .child(summary_text),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_shrink_0()
                .gap_2()
                .child(
                    Button::new("dlg-cancel")
                        .small()
                        .outline()
                        .disabled(st.is_converting)
                        .label(cat.translate("common.cancel"))
                        .on_click(move |_, window, app| {
                            let _ = w_cancel.update(app, |view, cx| {
                                if !view.dialog_host.convert_master.is_converting {
                                    close_active_modal(view, window, cx);
                                }
                            });
                        }),
                )
                .child(
                    Button::new("dlg-ok")
                        .small()
                        .primary()
                        .disabled(st.is_converting || st.splits.is_empty() || st.is_already_master)
                        .icon(lucide_15_icon(IconName::SquareSplitVertical))
                        .label(cat.translate("dialogs.convertMaster.createButton"))
                        .on_click(move |_, window, app| {
                            let _ = w_ok.update(app, |view, cx| {
                                view.start_convert_to_master_execution(window, cx);
                            });
                        }),
                ),
        )
        .into_any_element()
}

/// Applies text input edits for `convert_master.*` dialog fields.
pub(in super::super) fn apply_convert_master_text_edit(
    st: &mut ConvertToMasterDialogState,
    key: &str,
    val: String,
) -> bool {
    match key {
        "convert_master.target_dir" => {
            st.target_dir = val;
            st.validation_error = None;
            st.refresh_derived_paths();
            true
        }
        "convert_master.master_name" => {
            st.master_filename = val;
            st.validation_error = None;
            st.refresh_derived_paths();
            true
        }
        "convert_master.prefix" => {
            st.prefix = val;
            st.validation_error = None;
            st.refresh_derived_paths();
            true
        }
        "convert_master.subfolder" => {
            st.subfolder_name = val;
            st.validation_error = None;
            st.refresh_derived_paths();
            true
        }
        "convert_master.interval_pages" => {
            st.fixed_interval_text = val.clone();
            if let Ok(n) = val.trim().parse::<usize>()
                && n >= 1
            {
                let clamped = n.min(MAX_FIXED_INTERVAL_PAGES);
                st.fixed_interval_pages = clamped;
                st.select_strategy(SplitStrategy::PageInterval(clamped));
            }
            true
        }
        "convert_master.go_to_page" => {
            st.go_to_page_text = val;
            true
        }
        _ => false,
    }
}
