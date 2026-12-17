use super::*;

pub(in super::super) fn execute_privacy_strip_dialog(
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
    ws.state.chrome.last_status_banner = ws.dialog_host.privacy.status_message.clone();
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

    let w_scrub = weak.clone();
    let w_close = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "dlg-priv-close",
                Some('C'),
                &cat.translate("common.close"),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
            }),
        )
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "dlg-priv-scrub",
                Some('R'),
                &cat.translate("dialogs.privacy.scrubAction"),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .icon(lucide_15_icon(IconName::ShieldCheck))
            .on_click(move |_, _, app| {
                let _ = w_scrub.update(app, |view, cx| {
                    let cat = rocx_i18n::catalog(view.state.session.locale());
                    execute_privacy_strip_dialog(view, cat, cx);
                });
            }),
        )
        .into_any_element();

    (items, footer)
}

pub(in super::super) fn execute_redact_command(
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

pub(super) fn execute_apply_redactions_command(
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
            let skipped = skipped_rects.saturating_add(skipped_nodes);
            let count_str = count.to_string();
            let skipped_str = skipped.to_string();
            ws.dialog_host.redaction.validation_error = None;
            ws.dialog_host.redaction.status_message = Some(if skipped == 0 {
                fmt_key(
                    cat,
                    "dialogs.redaction.appliedToDocument",
                    &[("count", &count_str)],
                )
            } else {
                fmt_key(
                    cat,
                    "dialogs.redaction.appliedToDocumentWithSkipped",
                    &[("count", &count_str), ("skipped", &skipped_str)],
                )
            });
            ws.state.sync_chrome_from_session();
        }
        Err(err) => {
            ws.dialog_host.redaction.validation_error = Some(err.to_string());
            ws.dialog_host.redaction.status_message = None;
        }
    }
    cx.notify();
}

pub(crate) fn apply_picked_redacted_pdf_path(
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
        ws.state.chrome.last_status_banner = Some(done_msg);
    }
}
