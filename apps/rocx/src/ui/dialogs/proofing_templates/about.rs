use super::*;

#[must_use]
pub(crate) fn detect_os_info() -> String {
    static OS_INFO: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    OS_INFO.get_or_init(detect_os_info_uncached).clone()
}

#[must_use]
pub(crate) fn format_about_info_with_extras(
    version: &str,
    build_date: &str,
    os_info: &str,
    extra_lines: &[String],
    cat: &Catalog,
) -> String {
    let ver_line = fmt_key(
        cat,
        "about.versionFreeBuild",
        &[("version", version), ("date", build_date)],
    );
    let os_line = fmt_key(cat, "about.osInfo", &[("os", os_info)]);
    let mut lines = Vec::with_capacity(2 + extra_lines.len());
    lines.push(ver_line);
    for line in extra_lines {
        if !line.trim().is_empty() {
            lines.push(line.clone());
        }
    }
    lines.push(os_line);
    lines.join("\n")
}

pub(in super::super) fn build_about_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let is_dark = should_use_dark_branding(cx);
    let version = env!("CARGO_PKG_VERSION");
    let build_date = env!("ROCX_BUILD_DATE");
    let os_info = detect_os_info();
    let ver_line = fmt_key(
        cat,
        "about.versionFreeBuild",
        &[("version", version), ("date", build_date)],
    );
    let os_line = fmt_key(cat, "about.osInfo", &[("os", &os_info)]);
    let copy_payload = format_about_info_with_extras(
        version,
        build_date,
        &os_info,
        &ws.dialog_host.about.edition_lines,
        cat,
    );

    let mut items = Vec::new();
    if let Some(logo) = render_brand_logo(is_dark, 560, 224, cx) {
        items.push(
            h_flex()
                .w_full()
                .justify_center()
                .pb_2()
                .child(
                    img(ImageSource::Render(logo))
                        .w(px(280.0))
                        .h(px(112.0))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
        );
    }
    items.push(
        div()
            .text_sm()
            .line_height(px(22.0))
            .font_weight(FontWeight::MEDIUM)
            .child(ver_line)
            .into_any_element(),
    );
    for line in &ws.dialog_host.about.edition_lines {
        if line.trim().is_empty() {
            continue;
        }
        items.push(
            div()
                .text_sm()
                .line_height(px(22.0))
                .text_color(cx.theme().foreground)
                .child(line.clone())
                .into_any_element(),
        );
    }
    items.push(
        div()
            .text_sm()
            .line_height(px(22.0))
            .text_color(cx.theme().muted_foreground)
            .child(os_line)
            .into_any_element(),
    );
    if let Some(license_el) = build_about_license_section(ws, &weak, cx) {
        items.push(license_el);
    }

    let w_copy = weak.clone();
    let w_logs = weak.clone();
    let w_close = weak;
    let logs_tip = ws.state.profile.logs_dir().display().to_string();

    items.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .items_center()
            .gap_2()
            .pt_2()
            .child(
                Button::new("about-copy-info")
                    .outline()
                    .icon(lucide_15_icon(IconName::Copy))
                    .label(cat.translate("about.copyInfo"))
                    .tooltip(cat.translate("about.copyInfo"))
                    .on_click(move |_, _, app| {
                        let payload = copy_payload.clone();
                        let _ = w_copy.update(app, |view, cx| {
                            let c = catalog(view.state.session.locale());
                            cx.write_to_clipboard(ClipboardItem::new_string(payload));
                            view.dialog_host.about.error_message = None;
                            view.dialog_host.about.status_message =
                                Some(c.translate("about.copiedInfo"));
                            cx.notify();
                        });
                    }),
            )
            .child(
                Button::new("about-report-issue")
                    .outline()
                    .icon(lucide_15_icon(IconName::Github))
                    .label(cat.translate("about.reportIssue"))
                    .tooltip(GITHUB_NEW_ISSUE_URL)
                    .on_click(move |_, _, app| {
                        app.open_url(GITHUB_NEW_ISSUE_URL);
                    }),
            )
            .child(
                Button::new("about-open-logs")
                    .outline()
                    .icon(lucide_15_icon(IconName::FolderOpen))
                    .label(cat.translate("about.openLogs"))
                    .tooltip(logs_tip)
                    .on_click(move |_, _, app| {
                        let _ = w_logs.update(app, |view, cx| {
                            let c = catalog(view.state.session.locale());
                            match view
                                .state
                                .profile
                                .ensure_logs_dir()
                                .map_err(|err| err.to_string())
                                .and_then(|dir| {
                                    open_folder_in_file_manager(&dir).map_err(|err| err.to_string())
                                }) {
                                Ok(()) => {
                                    view.dialog_host.about.error_message = None;
                                    view.dialog_host.about.status_message = None;
                                }
                                Err(detail) => {
                                    view.dialog_host.about.status_message = None;
                                    view.dialog_host.about.error_message = Some(fmt_key(
                                        c,
                                        "about.openLogsError",
                                        &[("detail", &detail)],
                                    ));
                                }
                            }
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );

    items.extend(error_banner(
        ws.dialog_host.about.error_message.as_deref(),
        cx,
    ));
    items.extend(info_banner(
        ws.dialog_host.about.status_message.as_deref(),
        cx,
    ));

    let body = vec![scrollable_dialog_body("about-body-scroll", items)];

    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

pub(super) fn build_about_license_section(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> Option<AnyElement> {
    let prompt = ws.dialog_host.about.license_prompt.as_ref()?;
    let mut section = v_flex().w_full().gap_2().pt_2();

    if let Some(ref hint) = prompt.status_hint {
        section = section.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(hint.clone()),
        );
    }

    if !ws.dialog_host.about.show_license_import {
        let w_open = weak.clone();
        section = section.child(
            h_flex().child(
                Button::new("about-have-license")
                    .primary()
                    .icon(lucide_15_icon(IconName::FileLock))
                    .label(prompt.button_label.clone())
                    .on_click(move |_, _, app| {
                        let _ = w_open.update(app, |view, cx| {
                            view.dialog_host.about.show_license_import = true;
                            view.dialog_host.about.error_message = None;
                            view.dialog_host.about.status_message = None;
                            cx.notify();
                        });
                    }),
            ),
        );
        return Some(section.into_any_element());
    }

    let can_save = !ws.dialog_host.about.license_paste_text.trim().is_empty();
    let w_pick = weak.clone();
    let w_paste = weak.clone();
    let w_save = weak.clone();
    let w_cancel = weak.clone();

    let card = v_flex()
        .w_full()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .child("Import License File or Paste Contents"),
        )
        .child(
            h_flex().child(
                Button::new("about-select-license-file")
                    .small()
                    .outline()
                    .icon(lucide_15_icon(IconName::FolderOpen))
                    .label("Select License File...")
                    .on_click(move |_, window, app| {
                        let _ = w_pick.update(app, |view, cx| {
                            view.open_native_file_dialog(
                                FileDialogKind::ImportEditionLicense,
                                window,
                                cx,
                            );
                        });
                    }),
            ),
        )
        .child(super::super::input_control_full_width(
            &ws.dialog_host,
            "about.license_paste",
        ))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    Button::new("about-paste-license-clipboard")
                        .small()
                        .outline()
                        .icon(lucide_15_icon(IconName::ClipboardPaste))
                        .label("Paste from Clipboard")
                        .on_click(move |_, window, app| {
                            let _ = w_paste.update(app, |view, cx| {
                                let text = cx
                                    .read_from_clipboard()
                                    .and_then(|item| item.text())
                                    .unwrap_or_default();
                                if text.trim().is_empty() {
                                    view.dialog_host.about.error_message =
                                        Some("Clipboard does not contain license text.".to_owned());
                                } else {
                                    view.dialog_host.about.license_paste_text = text.clone();
                                    view.dialog_host.set_input_text(
                                        "about.license_paste",
                                        &text,
                                        window,
                                        cx,
                                    );
                                    view.dialog_host.about.error_message = None;
                                }
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("about-save-pasted-license")
                        .small()
                        .primary()
                        .icon(lucide_15_icon(IconName::Check))
                        .label("Save License")
                        .disabled(!can_save)
                        .on_click(move |_, window, app| {
                            let _ = w_save.update(app, |view, cx| {
                                apply_pasted_edition_license(view, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new("about-cancel-license-import")
                        .small()
                        .outline()
                        .label("Cancel")
                        .on_click(move |_, window, app| {
                            let _ = w_cancel.update(app, |view, cx| {
                                view.dialog_host.about.show_license_import = false;
                                view.dialog_host.about.license_paste_text.clear();
                                view.dialog_host.about.error_message = None;
                                view.dialog_host.set_input_text(
                                    "about.license_paste",
                                    "",
                                    window,
                                    cx,
                                );
                                cx.notify();
                            });
                        }),
                ),
        );

    Some(section.child(card).into_any_element())
}

pub(super) fn validate_bcp47_tag(raw: &str, cat: &Catalog) -> Result<LanguageTag, String> {
    if raw.len() > 35
        || raw.starts_with('-')
        || raw.ends_with('-')
        || !raw.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(cat.translate("dialogs.validation.invalidNumber"));
    }
    Ok(LanguageTag::parse(raw))
}

pub(super) fn parse_proof_span_item(
    session: &EditorSession,
    val: &Value,
) -> Option<SpellingSpanItem> {
    let obj = val.as_object()?;
    let paragraph_id = obj.get("paragraphId")?.as_u64()?;
    let start = usize::try_from(obj.get("utf16Start")?.as_u64()?).ok()?;
    let end = usize::try_from(obj.get("utf16End")?.as_u64()?).ok()?;
    let word = extract_paragraph_utf16_word(session, NodeId(paragraph_id), start, end)?;
    let category = obj
        .get("category")
        .cloned()
        .and_then(|v| serde_json::from_value::<ProofCategory>(v).ok())
        .unwrap_or(ProofCategory::Spelling);
    let severity = obj
        .get("severity")
        .cloned()
        .and_then(|v| serde_json::from_value::<ProofSeverity>(v).ok())
        .unwrap_or(ProofSeverity::Error);
    let rule_code = obj
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("spelling.unknown_word")
        .to_owned();
    let explanation = obj
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let suggestions = obj
        .get("suggestions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Some(SpellingSpanItem {
        paragraph_id,
        start,
        end,
        word,
        suggestions,
        category,
        severity,
        rule_code,
        explanation,
    })
}

pub(super) fn extract_paragraph_utf16_word(
    session: &EditorSession,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
) -> Option<String> {
    for part in session.package().parts().values() {
        if let Some(el) = find_element_in_part(part, paragraph_id) {
            let text = project_final_paragraph_text(el);
            let units: Vec<u16> = text.encode_utf16().collect();
            if start <= end && end <= units.len() {
                return String::from_utf16(&units[start..end]).ok();
            }
        }
    }
    None
}
