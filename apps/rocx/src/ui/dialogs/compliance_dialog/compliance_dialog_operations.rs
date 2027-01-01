use super::*;

/// Builds body + footer for [`ActiveDialog::Compliance`].
pub(super) fn populate_issue_page_numbers(
    session: &mut EditorSession,
    issues: &mut [ComplianceIssueItem],
) {
    let _ = session.ensure_layout();
    let Some(layout) = session.cached_layout().cloned() else {
        return;
    };
    let main_part = session.package().main_part_id().clone();
    for issue in issues {
        let node_id = rocx_contracts::NodeId(issue.paragraph_id);
        let page_idx = rocx_layout::caret_at(
            &layout,
            &rocx_layout::CaretPosition {
                part_id: main_part.clone(),
                paragraph_id: node_id,
                utf16_offset: issue.utf16_start,
            },
        )
        .map(|caret| caret.page_index)
        .or_else(|| layout.page_indices_for_paragraph(node_id).first().copied());
        issue.page_number = page_idx.map(|idx| idx + 1);
    }
}

pub(super) fn reveal_selection_in_workspace(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let _ = view.scroll_to_selection_after_navigation();
    if let Some(ws_handle) = view.dialog_host.workspace_window_handle
        && ws_handle != window.window_handle()
    {
        super::super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
            let _ = ws.scroll_to_selection_after_navigation();
            ws.canvas_view.update(ws_cx, |cv, cv_cx| {
                cv.notify_ime_and_selection(ws_win, cv_cx)
            });
            ws_win.refresh();
            ws_cx.notify();
        });
    } else {
        view.canvas_view
            .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
        window.refresh();
    }
}

#[must_use]
pub(in super::super) fn compliance_domain_filter_options(
    st: &ComplianceDialogState,
    cat: &Catalog,
) -> [(Option<ComplianceDomain>, String); 6] {
    [
        (
            None,
            format!(
                "{} ({})",
                cat.translate("compliance.filterAll"),
                st.summary_total
            ),
        ),
        (
            Some(ComplianceDomain::Writing),
            format!(
                "{} ({})",
                cat.translate("compliance.domainWriting"),
                st.summary_writing
            ),
        ),
        (
            Some(ComplianceDomain::Orthography),
            format!(
                "{} ({})",
                cat.translate("compliance.domainOrthography"),
                st.summary_orthography
            ),
        ),
        (
            Some(ComplianceDomain::Typography),
            format!(
                "{} ({})",
                cat.translate("compliance.domainTypography"),
                st.summary_typography
            ),
        ),
        (
            Some(ComplianceDomain::Layout),
            format!(
                "{} ({})",
                cat.translate("compliance.domainLayout"),
                st.summary_layout
            ),
        ),
        (
            Some(ComplianceDomain::Structure),
            format!(
                "{} ({})",
                cat.translate("compliance.domainStructure"),
                st.summary_structure
            ),
        ),
    ]
}

#[must_use]
pub(in super::super) fn compliance_rule_pack_dropdown_options(
    packs: &[CompliancePackInfo],
    selected_pack_id: Option<&str>,
) -> (Vec<String>, Option<usize>) {
    let labels: Vec<String> = packs
        .iter()
        .map(|pack| {
            let base = if pack.name.trim().is_empty() {
                pack.id.as_str()
            } else {
                pack.name.as_str()
            };
            let suffix = match pack.source {
                DictionaryPackSource::Bundled => "",
                DictionaryPackSource::User => " *",
                DictionaryPackSource::Managed => " [M]",
            };
            format!("{base} ({}){suffix}", pack.language)
        })
        .collect();
    let selected_idx = selected_pack_id.and_then(|id| packs.iter().position(|p| p.id == id));
    (labels, selected_idx)
}

pub(in super::super) fn build_compliance_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.compliance;
    let mut body = Vec::new();

    if let Some(banner) = error_banner(st.error_message.as_deref(), cx) {
        body.push(banner);
    } else if let Some(info) = info_banner(st.status_message.as_deref(), cx) {
        body.push(info);
    }

    let w_ov = weak.clone();
    let w_set = weak.clone();
    let tabs = h_flex()
        .flex_row_dir(cx)
        .gap_2()
        .child(
            option_pill(
                "comp-tab-overview",
                cat.translate("compliance.tabOverview"),
                st.active_tab == ComplianceDialogTab::Overview,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_ov.update(app, |view, cx| {
                    view.dialog_host.compliance.active_tab = ComplianceDialogTab::Overview;
                    view.dialog_host
                        .compliance
                        .refresh_from_session(&mut view.state.session);
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill(
                "comp-tab-settings",
                cat.translate("compliance.tabSettings"),
                st.active_tab == ComplianceDialogTab::Settings,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_set.update(app, |view, cx| {
                    view.dialog_host.compliance.active_tab = ComplianceDialogTab::Settings;
                    cx.notify();
                });
            }),
        );
    body.push(tabs.into_any_element());

    match st.active_tab {
        ComplianceDialogTab::Overview => {
            body.extend(build_overview_tab(ws, weak.clone(), cat, cx));
        }
        ComplianceDialogTab::Settings => {
            body.extend(build_settings_tab(ws, weak.clone(), cat, cx));
        }
    }

    let w_close = weak.clone();
    let w_apply = weak;
    let footer = if st.active_tab == ComplianceDialogTab::Settings {
        super::super::dialog_footer_ok_cancel(
            cat,
            cx,
            move |window, app| {
                let _ = w_apply.update(app, |view, cx| {
                    match view
                        .dialog_host
                        .compliance
                        .apply_settings(&mut view.state.session)
                    {
                        Ok(()) => {
                            view.state.sync_chrome_from_session();
                            let _ = view
                                .state
                                .settings
                                .save(&view.state.profile.settings_path());
                            view.invalidate_document_caches();
                            close_active_modal(view, window, cx);
                        }
                        Err(err) => {
                            view.dialog_host.compliance.error_message = Some(err);
                            cx.notify();
                        }
                    }
                });
            },
            move |window, app| {
                let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
            },
        )
    } else {
        super::super::dialog_footer_close_only(cat, cx, move |window, app| {
            let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
        })
    };

    (body, footer)
}
