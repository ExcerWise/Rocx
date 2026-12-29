use super::*;

pub(in super::super) fn execute_privacy_strip_dialog(
    ws: &mut AppWorkspaceView,
    cat: &Catalog,
    window: &mut gpui_kit::Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if needs_confirmation(ws, false, window, cx) {
        return;
    }
    scrub_original(ws, cat, cx);
}
pub(in super::super) fn review_confirmation_required(
    st: &mut PrivacyInspectorDialogState,
    copy: bool,
) -> bool {
    if !st.has_selection() || st.review_confirmation.is_some() {
        return true;
    }
    if st.scrub.strip_comments || st.scrub.accept_and_strip_revisions {
        st.review_confirmation = Some(copy);
        return true;
    }
    false
}

fn needs_confirmation(
    ws: &mut AppWorkspaceView,
    copy: bool,
    window: &mut gpui_kit::Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    let was_pending = ws.dialog_host.privacy.review_confirmation.is_some();
    let needs = review_confirmation_required(&mut ws.dialog_host.privacy, copy);
    if needs && !was_pending && ws.dialog_host.privacy.review_confirmation.is_some() {
        ws.dialog_host.focus_safe_action(window, cx);
    }
    needs
}

pub(in super::super) fn scrub_original(
    ws: &mut AppWorkspaceView,
    cat: &Catalog,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cmd = match ws.dialog_host.privacy.build_strip_command() {
        Ok(c) => c,
        Err(err) => {
            ws.dialog_host.privacy.validation_error = Some(err);
            cx.notify();
            return;
        }
    };
    let outcome = match ws.state.session.execute_command(cmd) {
        Ok(out) => out,
        Err(err) => {
            ws.dialog_host.privacy.validation_error = Some(err.to_string());
            ws.dialog_host.privacy.status_message = None;
            cx.notify();
            return;
        }
    };
    let scrub_report = parse_scrub_report(&outcome.data);
    let fresh = ws.state.session.audit_privacy_metadata();
    ws.dialog_host.privacy = PrivacyInspectorDialogState::from_report(fresh);
    ws.dialog_host.privacy.last_scrub_report = Some(scrub_report);
    let total_removed = total_scrub_items(&scrub_report);
    ws.dialog_host.privacy.status_message = Some(format!(
        "{} ({total_removed})",
        cat.translate("dialogs.privacy.scrubComplete")
    ));
    ws.state.chrome.set_status_banner_opt(
        crate::state::StatusBannerKind::Success,
        ws.dialog_host.privacy.status_message.clone(),
    );
    ws.state.sync_chrome_from_session();
    cx.notify();
}

pub(super) fn parse_scrub_report(data: &Value) -> PrivacyScrubReport {
    let count = |key: &str| {
        data.get(key)
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0)
    };
    PrivacyScrubReport {
        cleared_core_fields: count("clearedCoreFields"),
        cleared_app_fields: count("clearedAppFields"),
        removed_custom_properties: count("removedCustomProperties"),
        removed_comments: count("removedComments"),
        resolved_revisions: count("resolvedRevisions"),
        stripped_rsids: count("strippedRsids"),
        removed_printer_settings: count("removedPrinterSettings"),
        scrubbed_images: count("scrubbedImages"),
        removed_people: count("removedPeople"),
    }
}

pub(super) const fn total_scrub_items(r: &PrivacyScrubReport) -> usize {
    r.cleared_core_fields
        + r.cleared_app_fields
        + r.removed_custom_properties
        + r.removed_comments
        + r.resolved_revisions
        + r.stripped_rsids
        + r.removed_printer_settings
        + r.scrubbed_images
        + r.removed_people
}

pub(super) fn privacy_finding_row<F>(
    spec: PrivacyFindingRowSpec,
    weak: WeakEntity<AppWorkspaceView>,
    update: F,
    cx: &App,
) -> AnyElement
where
    F: Fn(&mut PrivacyScrubOptions, bool) + 'static,
{
    let icon = if spec.has_finding {
        IconName::ShieldAlert
    } else {
        IconName::ShieldCheck
    };
    let badge = if spec.has_finding {
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_1p5()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().warning.opacity(0.45))
            .bg(cx.theme().warning.opacity(0.16))
            .child(
                lucide_15_icon(icon)
                    .size(px(13.0))
                    .text_color(cx.theme().warning),
            )
            .child(div_badge_text(spec.badge, cx.theme().foreground))
    } else {
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_1p5()
            .child(
                lucide_15_icon(icon)
                    .size(px(13.0))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(div_badge_text(spec.badge, cx.theme().muted_foreground))
    };
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_3()
        .w_full()
        .px_2p5()
        .py_1p5()
        .rounded_md()
        .bg(cx.theme().secondary.opacity(0.35))
        .child(render_checkbox_line(
            spec.id,
            spec.label,
            spec.checked,
            move |next, _, app| {
                let _ = weak.update(app, |view, cx| {
                    update(&mut view.dialog_host.privacy.scrub, *next);
                    view.dialog_host.privacy.validation_error = None;
                    cx.notify();
                });
            },
        ))
        .child(badge)
        .into_any_element()
}

pub(super) fn privacy_custom_props_label(cat: &Catalog, count: usize) -> String {
    let count_str = count.to_string();
    fmt_key(cat, "dialogs.privacy.customProps", &[("count", &count_str)])
}

pub(super) fn div_badge_text(text: String, fg: gpui_kit::Hsla) -> AnyElement {
    gpui_kit::div()
        .text_xs()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_color(fg)
        .child(text)
        .into_any_element()
}

pub(super) fn privacy_core_badge(report: &PrivacyAuditReport) -> String {
    let parts: Vec<&str> = [report.author.as_deref(), report.last_saved_by.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if !parts.is_empty() {
        parts.join(", ")
    } else if report.has_core_metadata {
        "Present".to_owned()
    } else {
        "0".to_owned()
    }
}

pub(in super::super) fn build_privacy_inspector_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.privacy;
    let r = &st.report;
    let mut items = Vec::new();
    if !r.has_findings()
        && let Some(clean) = info_banner(Some(&cat.translate("dialogs.privacy.cleanNotice")), cx)
    {
        items.push(clean);
    }

    let core_found = r.has_core_metadata || r.author.is_some() || r.last_saved_by.is_some();
    let app_found = r.company.is_some();
    let comment_str = r.comment_count.to_string();
    let rev_str = r.revision_count.to_string();
    let rsid_str = r.rsid_count.to_string();
    let img_str = r.images_with_metadata.to_string();

    items.push(
        v_flex()
            .gap_1p5()
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-core",
                    label: cat.translate("dialogs.privacy.coreProps"),
                    badge: privacy_core_badge(r),
                    has_finding: core_found,
                    checked: st.scrub.strip_core_properties,
                },
                weak.clone(),
                |o, v| o.strip_core_properties = v,
                cx,
            ))
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-app",
                    label: cat.translate("dialogs.privacy.appProps"),
                    badge: r.company.clone().unwrap_or_else(|| "0".to_owned()),
                    has_finding: app_found,
                    checked: st.scrub.strip_app_properties,
                },
                weak.clone(),
                |o, v| o.strip_app_properties = v,
                cx,
            ))
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-custom",
                    label: privacy_custom_props_label(cat, r.custom_property_count),
                    badge: r.custom_property_count.to_string(),
                    has_finding: r.custom_property_count > 0,
                    checked: st.scrub.strip_custom_properties,
                },
                weak.clone(),
                |o, v| o.strip_custom_properties = v,
                cx,
            ))
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-comments",
                    label: fmt_key(cat, "dialogs.privacy.comments", &[("count", &comment_str)]),
                    badge: comment_str.clone(),
                    has_finding: r.comment_count > 0,
                    checked: st.scrub.strip_comments,
                },
                weak.clone(),
                |o, v| o.strip_comments = v,
                cx,
            ))
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-revs",
                    label: fmt_key(
                        cat,
                        "dialogs.privacy.acceptRevisions",
                        &[("count", &rev_str)],
                    ),
                    badge: rev_str.clone(),
                    has_finding: r.revision_count > 0,
                    checked: st.scrub.accept_and_strip_revisions,
                },
                weak.clone(),
                |o, v| o.accept_and_strip_revisions = v,
                cx,
            ))
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-rsids",
                    label: fmt_key(cat, "dialogs.privacy.rsids", &[("count", &rsid_str)]),
                    badge: rsid_str.clone(),
                    has_finding: r.rsid_count > 0,
                    checked: st.scrub.strip_rsids,
                },
                weak.clone(),
                |o, v| o.strip_rsids = v,
                cx,
            ))
            .child({
                let author_or_printer = usize::from(r.has_printer_settings) + r.people_count;
                privacy_finding_row(
                    PrivacyFindingRowSpec {
                        id: "dlg-priv-printer",
                        label: cat.translate("dialogs.privacy.printerSettings"),
                        badge: author_or_printer.to_string(),
                        has_finding: author_or_printer > 0,
                        checked: st.scrub.strip_printer_and_author_settings,
                    },
                    weak.clone(),
                    |o, v| o.strip_printer_and_author_settings = v,
                    cx,
                )
            })
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-images",
                    label: fmt_key(cat, "dialogs.privacy.imageMeta", &[("count", &img_str)]),
                    badge: img_str.clone(),
                    has_finding: r.images_with_metadata > 0,
                    checked: st.scrub.strip_image_metadata,
                },
                weak.clone(),
                |o, v| o.strip_image_metadata = v,
                cx,
            ))
            .into_any_element(),
    );

    if let Some(info) = info_banner(st.status_message.as_deref(), cx) {
        items.push(info);
    }
    if let Some(err) = error_banner(st.validation_error.as_deref(), cx) {
        items.push(err);
    }

    let w_close = weak.clone();
    let w_copy = weak.clone();
    let confirming = st.review_confirmation;
    let mut close_button = Button::new("dlg-priv-close");
    if confirming.is_some()
        && let Some(focus) = ws.dialog_host.safe_action_focus.as_ref()
    {
        close_button = close_button.track_focus(focus);
    }
    let copy_label = cat.translate("dialogs.privacy.cleanCopy");
    let mut action = cat.translate("dialogs.privacy.scrubAction");
    if let Some(copy) = confirming {
        items.clear();
        if st.scrub.strip_comments {
            items.push(
                gpui_kit::div()
                    .child(fmt_key(
                        cat,
                        "dialogs.privacy.comments",
                        &[("count", &comment_str)],
                    ))
                    .into_any_element(),
            );
        }
        if st.scrub.accept_and_strip_revisions {
            items.push(
                gpui_kit::div()
                    .child(fmt_key(
                        cat,
                        "dialogs.privacy.acceptRevisions",
                        &[("count", &rev_str)],
                    ))
                    .into_any_element(),
            );
        }
        action = format!(
            "{} · {}",
            cat.translate("compliance.correctDialog.confirm"),
            if copy { &copy_label } else { &action }
        );
    }
    let footer = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            close_button
                .outline()
                .label(cat.translate(if confirming.is_some() {
                    "common.cancel"
                } else {
                    "common.close"
                }))
                .on_click(move |_, window, app| {
                    let _ = w_close.update(app, |view, cx| {
                        if view
                            .dialog_host
                            .privacy
                            .review_confirmation
                            .take()
                            .is_some()
                        {
                            cx.notify();
                        } else {
                            close_active_modal(view, window, cx);
                        }
                    });
                }),
        )
        .children(confirming.is_none().then(|| {
            Button::new("clean-copy")
                .outline()
                .disabled(!st.has_selection())
                .label(copy_label)
                .on_click(move |_, window, app| {
                    let _ = w_copy.update(app, |view, cx| {
                        if !needs_confirmation(view, true, window, cx) {
                            clean_copy(view, window, cx);
                        }
                    });
                })
        }))
        .child(
            super::super::mnemonics::button_with_mnemonic(
                if confirming.is_some() {
                    "confirm-review"
                } else {
                    "dlg-priv-scrub"
                },
                confirming.is_none().then_some('R'),
                &action,
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .disabled(!st.has_selection())
            .on_click(move |_, window, app| {
                let _ = weak.update(app, |view, cx| {
                    if view.dialog_host.privacy.review_confirmation != confirming {
                        return;
                    }
                    let cat = rocx_i18n::catalog(view.state.session.locale());
                    match view.dialog_host.privacy.review_confirmation.take() {
                        Some(true) => clean_copy(view, window, cx),
                        Some(false) => scrub_original(view, cat, cx),
                        None => execute_privacy_strip_dialog(view, cat, window, cx),
                    }
                });
            }),
        )
        .into_any_element();
    (
        vec![super::super::scrollable_dialog_body("privacy-list", items)],
        footer,
    )
}

pub(crate) fn execute_redact_command(
    ws: &mut AppWorkspaceView,
    cmd_result: Result<CommandRequest, String>,
    success_msg: Option<String>,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cmd = match cmd_result {
        Ok(c) => c,
        Err(err) => {
            ws.dialog_host.redaction.validation_error = Some(err);
            ws.dialog_host.redaction.status_message = None;
            cx.notify();
            return;
        }
    };
    match ws.state.session.execute_command(cmd) {
        Ok(_) => {
            ws.dialog_host
                .redaction
                .sync_marks_from_session(&ws.state.session);
            ws.dialog_host.redaction.validation_error = None;
            if let Some(msg) = success_msg {
                ws.dialog_host.redaction.status_message = Some(msg);
            }
        }
        Err(err) => {
            ws.dialog_host.redaction.validation_error = Some(err.to_string());
            ws.dialog_host.redaction.status_message = None;
        }
    }
    cx.notify();
}

pub(crate) fn execute_apply_redactions_command(
    ws: &mut AppWorkspaceView,
    cat: &Catalog,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cmd = match ws.dialog_host.redaction.build_apply_to_document_command() {
        Ok(c) => c,
        Err(err) => {
            ws.dialog_host.redaction.validation_error = Some(err);
            ws.dialog_host.redaction.status_message = None;
            cx.notify();
            return;
        }
    };
    match ws.state.session.execute_command(cmd) {
        Ok(outcome) => {
            ws.dialog_host
                .redaction
                .sync_marks_from_session(&ws.state.session);
            let count = outcome
                .data
                .get("appliedCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let skipped_rects = outcome
                .data
                .get("skippedRects")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let skipped_nodes = outcome
                .data
                .get("skippedNodes")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            ws.dialog_host.redaction.validation_error = None;
            ws.dialog_host.redaction.status_message = Some(format!(
                "{} {}",
                fmt_key(
                    cat,
                    "dialogs.redaction.appliedToDocument",
                    &[("count", &count.to_string())]
                ),
                exclusions(cat, skipped_rects, skipped_nodes)
            ));
            ws.state.sync_chrome_from_session();
        }
        Err(err) => {
            ws.dialog_host.redaction.validation_error = Some(err.to_string());
            ws.dialog_host.redaction.status_message = None;
        }
    }
    cx.notify();
}

fn apply_picked_redacted_pdf_path(
    ws: &mut AppWorkspaceView,
    path: &Path,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cat = rocx_i18n::catalog(ws.state.session.locale());
    let resolved = match ws.state.session.sandbox().resolve_write_path(path) {
        Ok(p) => p,
        Err(err) => {
            ws.dialog_host.redaction.validation_error = Some(err.to_string());
            ws.dialog_host.redaction.status_message = None;
            cx.notify();
            return;
        }
    };
    let cmd = ws
        .dialog_host
        .redaction
        .build_export_flattened_pdf_command(&resolved, cat);
    let path_str = resolved.display().to_string();
    let done_msg = fmt_key(
        cat,
        "dialogs.redaction.exportedSanitizedPdf",
        &[("path", &path_str)],
    );
    execute_redact_command(ws, cmd, Some(done_msg.clone()), cx);
    if ws.dialog_host.redaction.validation_error.is_none() {
        ws.state
            .chrome
            .set_status_banner(crate::state::StatusBannerKind::Success, done_msg);
    }
}

pub(in super::super) fn apply_clean_copy_to_path(
    view: &mut AppWorkspaceView,
    expected_id: &rocx_recovery::DocumentId,
    expected_revision: rocx_contracts::RevisionId,
    options: &rocx_contracts::PrivacyScrubOptions,
    dest: &Path,
) -> bool {
    if view.state.chrome.active_dialog != crate::state::ActiveDialog::PrivacyInspector
        || view.state.session.document_id() != expected_id
        || view.state.session.store().revision() != expected_revision
    {
        return false;
    }
    let st = &mut view.dialog_host.privacy;
    st.validation_error = None;
    st.status_message = None;
    match view.state.session.export_clean_copy(dest, options) {
        Ok(path) => {
            st.status_message = Some(format!(
                "{} · {}",
                rocx_i18n::catalog(view.state.session.locale())
                    .translate("dialogs.privacy.scrubComplete"),
                path.display()
            ));
            true
        }
        Err(error) => {
            st.validation_error = Some(error.to_string());
            false
        }
    }
}

fn clean_copy(
    ws: &mut AppWorkspaceView,
    window: &mut gpui_kit::Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let id = ws.state.session.document_id().clone();
    let revision = ws.state.session.store().revision();
    let options = ws.dialog_host.privacy.scrub;
    let picker = rfd::AsyncFileDialog::new()
        .set_parent(window)
        .add_filter("DOCX", &["docx"])
        .set_file_name("clean.docx")
        .save_file();
    let weak = cx.entity().downgrade();
    cx.notify();
    cx.spawn(async move |_, cx| {
        let Some(file) = picker.await else {
            return;
        };
        cx.update(|app| {
            let _ = weak.update(app, |view, cx| {
                apply_clean_copy_to_path(view, &id, revision, &options, file.path());
                cx.notify();
            });
        });
    })
    .detach();
}

pub(crate) fn exclusions(cat: &Catalog, rects: u64, nodes: u64) -> String {
    let mut result = Vec::new();
    if rects != 0 {
        result.push(format!(
            "{} × {rects} → {}",
            cat.translate("dialogs.redaction.markPageArea"),
            cat.translate("dialogs.redaction.applyAndExport")
        ));
    }
    if nodes != 0 {
        result.push(format!(
            "{} × {nodes} · {}",
            cat.translate("navigator.objectsTab"),
            cat.translate("dialogs.redaction.cannotApply")
        ));
    }
    result.join(" · ")
}

pub(in super::super) fn execute_export_redacted_pdf_dialog(
    ws: &mut AppWorkspaceView,
    cx: &mut Context<AppWorkspaceView>,
) -> Result<(), String> {
    let Some(path) = ws.dialog_host.redaction.pending_export_path.clone() else {
        let msg =
            rocx_i18n::catalog(ws.state.session.locale()).translate("dialogs.validation.required");
        ws.dialog_host.redaction.validation_error = Some(msg.clone());
        cx.notify();
        return Err(msg);
    };
    apply_picked_redacted_pdf_path(ws, &path, cx);
    if let Some(err) = ws.dialog_host.redaction.validation_error.clone() {
        Err(err)
    } else {
        ws.dialog_host.redaction.pending_export_path = None;
        Ok(())
    }
}

pub(in super::super) fn build_export_redacted_pdf_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.redaction;
    let w_style = weak.clone();
    let w_dpi = weak.clone();
    let w_strip = weak.clone();
    let w_cancel = weak.clone();
    let w_export = weak;

    let style_options = [
        (
            RedactionStyle::Black,
            cat.translate("dialogs.redaction.styleBlack"),
        ),
        (
            RedactionStyle::White,
            cat.translate("dialogs.redaction.styleWhite"),
        ),
    ];
    let dpi_options = [
        (72u16, "72 DPI".to_owned()),
        (150u16, "150 DPI".to_owned()),
        (300u16, "300 DPI".to_owned()),
    ];
    let path_label = st
        .pending_export_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();

    let mut items: Vec<AnyElement> = vec![
        v_flex()
            .w_full()
            .gap_1()
            .child(crate::ui::dialogs::section_heading(
                cat.translate("dialogs.redaction.outputLocation"),
                cx,
            ))
            .child(
                gpui_kit::div()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .px_2()
                    .py_1p5()
                    .rounded_sm()
                    .bg(cx.theme().secondary.opacity(0.35))
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(path_label),
            )
            .into_any_element(),
        v_flex()
            .w_full()
            .gap_1p5()
            .child(crate::ui::dialogs::section_heading(
                cat.translate("dialogs.redaction.style"),
                cx,
            ))
            .child(crate::ui::dialogs::render_radio_selector(
                "dlg-redact-style-radio",
                &style_options,
                st.style,
                true,
                move |style, _, app| {
                    let _ = w_style.update(app, |view, cx| {
                        view.dialog_host.redaction.style = style;
                        cx.notify();
                    });
                },
                cx,
            ))
            .child(crate::ui::dialogs::section_heading(
                cat.translate("dialogs.redaction.dpi"),
                cx,
            ))
            .child(crate::ui::dialogs::render_radio_selector(
                "dlg-redact-dpi-radio",
                &dpi_options,
                st.dpi,
                true,
                move |dpi_val, _, app| {
                    let _ = w_dpi.update(app, |view, cx| {
                        view.dialog_host.redaction.dpi = dpi_val;
                        cx.notify();
                    });
                },
                cx,
            ))
            .child(render_checkbox_line(
                "dlg-redact-strip-meta",
                cat.translate("dialogs.redaction.stripMetadata"),
                st.strip_all_metadata,
                move |next, _, app| {
                    let _ = w_strip.update(app, |view, cx| {
                        view.dialog_host.redaction.strip_all_metadata = *next;
                        cx.notify();
                    });
                },
            ))
            .into_any_element(),
    ];
    if let Some(warn) = info_banner(
        Some(&cat.translate("dialogs.redaction.warningIrreversible")),
        cx,
    ) {
        items.push(warn);
    }
    if let Some(err) = error_banner(st.validation_error.as_deref(), cx) {
        items.push(err);
    }

    let can_export = st.pending_export_path.is_some();
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "dlg-redact-export-cancel",
                Some('C'),
                &cat.translate("common.cancel"),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_cancel.update(app, |view, cx| {
                    view.dialog_host.redaction.pending_export_path = None;
                    view.dialog_host.redaction.validation_error = None;
                    close_active_modal(view, window, cx);
                });
            }),
        )
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "dlg-redact-export-confirm",
                Some('E'),
                &cat.translate("dialogs.redaction.applyAndExport"),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .disabled(!can_export)
            .icon(lucide_15_icon(IconName::FileDown))
            .on_click(move |_, window, app| {
                let _ = w_export.update(app, |view, cx| {
                    if execute_export_redacted_pdf_dialog(view, cx).is_ok() {
                        close_active_modal(view, window, cx);
                    }
                });
            }),
        )
        .into_any_element();

    (items, footer)
}
