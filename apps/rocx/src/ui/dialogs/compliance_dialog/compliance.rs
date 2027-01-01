use super::*;

fn batch_fix_phase(action: Option<&ComplianceFixAction>) -> u8 {
    match action {
        Some(ComplianceFixAction::SetSectionPageSetup { .. }) => 0,
        Some(ComplianceFixAction::SetParagraphFormat { .. }) => 1,
        Some(ComplianceFixAction::SetRunFormat { .. }) => 2,
        Some(ComplianceFixAction::Composite { .. }) => 3,
        Some(ComplianceFixAction::ReplaceText { .. }) | None => 4,
    }
}

fn is_safe_batch_candidate(issue: &ComplianceIssueItem) -> bool {
    if !issue.auto_fix_safe {
        return false;
    }
    match issue.fix_action.as_ref() {
        Some(ComplianceFixAction::ReplaceText { .. }) | None => {
            issue.utf16_start < issue.utf16_end
                && issue.suggestions.first().is_some_and(|s| !s.is_empty())
        }
        Some(_) => true,
    }
}

/// Selects safe auto-fixable issues ordered in deterministic offset-safe phases:
/// `SetSectionPageSetup` (dedup per section) -> `SetParagraphFormat` (dedup per paragraph)
/// -> `SetRunFormat` (skip overlapping ranges) -> `Composite` -> `ReplaceText` (descending
/// `utf16_start` per paragraph, skipping overlapping ranges).
#[must_use]
pub fn select_safe_batch_fixes(issues: &[ComplianceIssueItem]) -> Vec<ComplianceIssueItem> {
    let mut section_fixes = Vec::new();
    let mut para_fixes = Vec::new();
    let mut run_fixes = Vec::new();
    let mut composite_fixes = Vec::new();
    let mut text_fixes = Vec::new();

    for issue in issues.iter().filter(|i| is_safe_batch_candidate(i)) {
        match batch_fix_phase(issue.fix_action.as_ref()) {
            0 => section_fixes.push(issue.clone()),
            1 => para_fixes.push(issue.clone()),
            2 => run_fixes.push(issue.clone()),
            3 => composite_fixes.push(issue.clone()),
            _ => text_fixes.push(issue.clone()),
        }
    }

    let mut out = Vec::with_capacity(issues.len());
    let mut seen_sections = std::collections::BTreeSet::new();
    for issue in section_fixes {
        let sec_idx = match issue.fix_action.as_ref() {
            Some(ComplianceFixAction::SetSectionPageSetup { section_index, .. }) => *section_index,
            _ => 0,
        };
        if seen_sections.insert(sec_idx) {
            out.push(issue);
        }
    }

    let mut seen_paras = std::collections::BTreeSet::new();
    for issue in para_fixes {
        if seen_paras.insert(issue.paragraph_id) {
            out.push(issue);
        }
    }

    out.extend(dedup_non_overlapping_desc(run_fixes));
    out.extend(composite_fixes);
    out.extend(dedup_non_overlapping_desc(text_fixes));
    out
}

fn dedup_non_overlapping_desc(
    mut candidates: Vec<ComplianceIssueItem>,
) -> Vec<ComplianceIssueItem> {
    candidates.sort_by(|a, b| {
        a.paragraph_id
            .cmp(&b.paragraph_id)
            .then_with(|| b.utf16_start.cmp(&a.utf16_start))
            .then_with(|| b.utf16_end.cmp(&a.utf16_end))
    });
    let mut out = Vec::with_capacity(candidates.len());
    let mut current_para: Option<(u64, u32)> = None;
    for issue in candidates {
        match current_para {
            Some((pid, accepted_start)) if pid == issue.paragraph_id => {
                if issue.utf16_end <= accepted_start {
                    current_para = Some((pid, issue.utf16_start));
                    out.push(issue);
                }
            }
            _ => {
                current_para = Some((issue.paragraph_id, issue.utf16_start));
                out.push(issue);
            }
        }
    }
    out
}

/// Formats a concise human-readable summary of a non-text [`ComplianceFixAction`].
pub(super) fn format_fix_action_summary(action: &ComplianceFixAction) -> String {
    match action {
        ComplianceFixAction::ReplaceText { replacement } => {
            format!("Replace text: \"{replacement}\"")
        }
        ComplianceFixAction::SetRunFormat {
            font_family,
            font_size_half_pt,
            bold,
            italic,
            underline,
            all_caps,
            small_caps,
            superscript,
            subscript,
            color_rgb,
        } => {
            let mut parts = Vec::new();
            if let Some(fam) = font_family {
                parts.push(format!("Font: {fam}"));
            }
            if let Some(b) = bold {
                parts.push(if *b { "Bold" } else { "Not bold" }.to_owned());
            }
            if let Some(i) = italic {
                parts.push(if *i { "Italic" } else { "Not italic" }.to_owned());
            }
            if let Some(u) = underline {
                parts.push(if *u { "Underline" } else { "No underline" }.to_owned());
            }
            if *all_caps == Some(true) {
                parts.push("All caps".to_owned());
            }
            if *small_caps == Some(true) {
                parts.push("Small caps".to_owned());
            }
            if *superscript == Some(true) {
                parts.push("Superscript".to_owned());
            }
            if *subscript == Some(true) {
                parts.push("Subscript".to_owned());
            }
            if let Some(hp) = font_size_half_pt {
                parts.push(format!("{:.1} pt", f32::from(*hp) / 2.0));
            }
            if let Some([r, g, b]) = color_rgb {
                parts.push(format!("#{r:02X}{g:02X}{b:02X}"));
            }
            parts.join(" · ")
        }
        ComplianceFixAction::SetParagraphFormat {
            alignment,
            line_spacing,
            indent_left_twips,
            indent_first_line_twips,
            indent_hanging_twips,
            space_after_twips,
            ..
        } => {
            let mut parts = Vec::new();
            if let Some(a) = alignment {
                parts.push(format!("Align: {a:?}"));
            }
            if let Some(ls) = line_spacing {
                parts.push(format!("Spacing: {ls:?}"));
            }
            if let Some(l) = indent_left_twips {
                parts.push(format!("Left indent: {:.1} pt", *l as f32 / 20.0));
            }
            if let Some(fl) = indent_first_line_twips {
                parts.push(format!("First line: {:.1} pt", *fl as f32 / 20.0));
            }
            if let Some(hg) = indent_hanging_twips {
                parts.push(format!("Hanging: {:.1} pt", *hg as f32 / 20.0));
            }
            if let Some(sa) = space_after_twips {
                parts.push(format!("Space after: {:.1} pt", *sa as f32 / 20.0));
            }
            parts.join(" · ")
        }
        ComplianceFixAction::SetSectionPageSetup {
            paper_width_twips,
            paper_height_twips,
            margin_top_twips,
            margin_bottom_twips,
            margin_left_twips,
            margin_right_twips,
            mirror_margins,
            ..
        } => {
            let mut parts = Vec::new();
            if let (Some(w), Some(h)) = (paper_width_twips, paper_height_twips) {
                parts.push(format!(
                    "Paper: {:.1} × {:.1} pt",
                    *w as f32 / 20.0,
                    *h as f32 / 20.0
                ));
            }
            if margin_top_twips.is_some()
                || margin_bottom_twips.is_some()
                || margin_left_twips.is_some()
                || margin_right_twips.is_some()
            {
                let t = margin_top_twips.map_or("—".to_owned(), |v| {
                    format!("{:.2} cm", v as f32 / 566.929)
                });
                let b = margin_bottom_twips.map_or("—".to_owned(), |v| {
                    format!("{:.2} cm", v as f32 / 566.929)
                });
                let l = margin_left_twips.map_or("—".to_owned(), |v| {
                    format!("{:.2} cm", v as f32 / 566.929)
                });
                let r = margin_right_twips.map_or("—".to_owned(), |v| {
                    format!("{:.2} cm", v as f32 / 566.929)
                });
                parts.push(format!("Margins: {t} / {b} / {l} / {r}"));
            }
            if let Some(mm) = mirror_margins {
                parts.push(format!("Mirror margins: {mm}"));
            }
            parts.join(" · ")
        }
        ComplianceFixAction::Composite { actions } => actions
            .iter()
            .map(format_fix_action_summary)
            .collect::<Vec<_>>()
            .join(" + "),
    }
}

/// Applies a picked `.json` compliance rule package from the native OS file picker.
pub(crate) fn apply_picked_compliance_pack_file(
    ws: &mut AppWorkspaceView,
    path: &Path,
    _window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let profile = ws.state.profile.clone();
    match ws
        .dialog_host
        .compliance
        .install_pack_from_file(&profile, path, &mut ws.state.session)
    {
        Ok(info) => {
            ws.dialog_host.compliance.status_message = Some(format!(
                "{} (v{}, {} rules)",
                info.language, info.version, info.rule_count
            ));
            ws.invalidate_document_caches();
        }
        Err(err) => {
            ws.dialog_host.compliance.error_message = Some(err);
        }
    }
    cx.notify();
}

/// Exports a compliance pack to the destination path picked from the native save dialog.
pub(crate) fn apply_exported_compliance_pack_file(
    ws: &mut AppWorkspaceView,
    pack_id: &str,
    path: &Path,
    cx: &mut Context<AppWorkspaceView>,
) {
    let profile = ws.state.profile.clone();
    let cat = rocx_i18n::catalog(ws.state.session.locale());
    match ws
        .dialog_host
        .compliance
        .export_pack_to_file(&profile, pack_id, path, &ws.state.session)
    {
        Ok(written) => {
            let display = written.display().to_string();
            ws.dialog_host.compliance.status_message = Some(fmt_key(
                cat,
                "compliance.exportedPackStatus",
                &[("path", &display)],
            ));
        }
        Err(err) => {
            ws.dialog_host.compliance.error_message = Some(err);
        }
    }
    cx.notify();
}

pub(super) fn domain_label(domain: ComplianceDomain, cat: &Catalog) -> String {
    match domain {
        ComplianceDomain::Writing => cat.translate("compliance.domainWriting"),
        ComplianceDomain::Orthography => cat.translate("compliance.domainOrthography"),
        ComplianceDomain::Typography => cat.translate("compliance.domainTypography"),
        ComplianceDomain::Layout => cat.translate("compliance.domainLayout"),
        ComplianceDomain::Structure => cat.translate("compliance.domainStructure"),
    }
}

fn is_academic_pack(pack: &CompliancePackInfo) -> bool {
    rocx_proof::BUNDLED_ACADEMIC_PACK_IDS.contains(&pack.id.as_str())
}

fn pack_source_badges(pack: &CompliancePackInfo, cat: &Catalog, cx: &App) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).items_center().flex_wrap().gap_1();
    let chip = |label: String, highlight: bool| {
        div()
            .px_1p5()
            .py_0p5()
            .rounded_sm()
            .bg(if highlight {
                cx.theme().primary.opacity(0.18)
            } else {
                cx.theme().secondary
            })
            .text_xs()
            .line_height(gpui_kit::relative(1.3))
            .text_color(cx.theme().foreground)
            .child(label)
    };
    match pack.source {
        DictionaryPackSource::Managed => {
            row = row.child(chip(cat.translate("compliance.badgeManaged"), true));
        }
        DictionaryPackSource::User => {
            row = row.child(chip(cat.translate("compliance.badgeUser"), false));
        }
        DictionaryPackSource::Bundled if is_academic_pack(pack) => {
            row = row.child(chip(cat.translate("compliance.badgeAcademic"), false));
        }
        DictionaryPackSource::Bundled => {}
    }
    if pack.locked {
        row = row.child(chip(cat.translate("compliance.badgeLocked"), true));
    }
    row.into_any_element()
}

pub(super) fn domain_badge(domain: ComplianceDomain, cat: &Catalog, cx: &App) -> AnyElement {
    div()
        .px_2()
        .py_0p5()
        .rounded_md()
        .bg(cx.theme().primary.opacity(0.14))
        .text_color(cx.theme().foreground)
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .font_weight(FontWeight::SEMIBOLD)
        .child(domain_label(domain, cat))
        .into_any_element()
}

pub(in super::super) fn finish_compliance_correct_dialog(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if ws.dialog_host.compliance_correct.return_to_overview {
        ws.dialog_host.compliance_correct.return_to_overview = false;
        ws.dialog_host
            .compliance
            .refresh_from_session(&mut ws.state.session);
        ws.dialog_host.pending_preserve_dialog = Some(ActiveDialog::Compliance);
        ws.open_dialog_for_kind(ActiveDialog::Compliance, window, cx);
    } else {
        close_active_modal(ws, window, cx);
    }
}

/// Executes **Confirm** on [`ActiveDialog::ComplianceCorrect`].
pub(in super::super) fn confirm_compliance_correct_action(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match ws
        .dialog_host
        .compliance_correct
        .apply_fix(&mut ws.state.session)
    {
        Ok(()) => {
            ws.invalidate_document_caches();
            finish_compliance_correct_dialog(ws, window, cx);
        }
        Err(err) => {
            ws.dialog_host.compliance_correct.error_message = Some(err);
            cx.notify();
        }
    }
}

/// Builds body + footer for [`ActiveDialog::ComplianceCorrect`].
pub(in super::super) fn build_compliance_correct_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.compliance_correct;
    let mut body = Vec::new();

    if let Some(banner) = error_banner(st.error_message.as_deref(), cx) {
        body.push(banner);
    }

    let header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .flex_wrap()
        .gap_2()
        .child(domain_badge(st.domain, cat, cx))
        .child(
            div()
                .text_sm()
                .line_height(gpui_kit::relative(1.4))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(st.rule_title.clone()),
        )
        .child(
            div()
                .px_1p5()
                .py_0p5()
                .rounded_sm()
                .bg(cx.theme().secondary)
                .text_xs()
                .line_height(gpui_kit::relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(st.language.clone()),
        );
    body.push(header.into_any_element());

    if !st.message.trim().is_empty() {
        body.extend(info_banner(Some(st.message.as_str()), cx));
    }

    if !st.source_ref.trim().is_empty() {
        body.push(form_row(
            cat.translate("compliance.correctDialog.source"),
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(st.source_ref.clone()),
            cx,
        ));
    }

    let current_preview = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .flex_wrap()
        .gap_1()
        .w_full()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .text_sm()
        .line_height(gpui_kit::relative(1.45))
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(st.context_before.clone()),
        )
        .child(
            div()
                .px_1()
                .rounded_sm()
                .bg(cx.theme().primary.opacity(0.18))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(st.current_text.clone()),
        )
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(st.context_after.clone()),
        );

    body.push(form_row(
        cat.translate("compliance.correctDialog.currentText"),
        current_preview,
        cx,
    ));

    let is_structured_non_text = st
        .fix_action
        .as_ref()
        .is_some_and(|a| !matches!(a, ComplianceFixAction::ReplaceText { .. }));
    if is_structured_non_text && let Some(ref action) = st.fix_action {
        let summary_card = div()
            .w_full()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .text_sm()
            .line_height(gpui_kit::relative(1.45))
            .text_color(cx.theme().foreground)
            .child(format_fix_action_summary(action));
        body.push(form_row(
            cat.translate("compliance.correctDialog.correctedText"),
            summary_card,
            cx,
        ));
    } else {
        body.push(form_row(
            cat.translate("compliance.correctDialog.correctedText"),
            input_control_full_width(&ws.dialog_host, "compliance.replacement"),
            cx,
        ));
    }

    if !is_structured_non_text && st.suggestions.len() > 1 {
        let mut chips = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
        for (idx, sug) in st.suggestions.iter().enumerate() {
            let selected = sug == &st.replacement_text;
            let next_val = sug.clone();
            let w_chip = weak.clone();
            chips = chips.child(
                option_pill(
                    gpui_kit::SharedString::from(format!("compliance-sug-{idx}")),
                    sug.clone(),
                    selected,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_chip.update(app, |view, cx| {
                        view.dialog_host.compliance_correct.replacement_text = next_val.clone();
                        view.dialog_host.set_input_text(
                            "compliance.replacement",
                            &next_val,
                            window,
                            cx,
                        );
                        cx.notify();
                    });
                }),
            );
        }
        body.push(form_row("", chips, cx));
    }

    let w_cancel = weak.clone();
    let w_ignore = weak.clone();
    let w_confirm = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .w_full()
        .gap_2()
        .child(
            Button::new("compliance-correct-ignore")
                .outline()
                .label(cat.translate("compliance.contextMenu.dontCheckThis"))
                .on_click(move |_, window, app| {
                    let _ = w_ignore.update(app, |view, cx| {
                        match view
                            .dialog_host
                            .compliance_correct
                            .ignore_occurrence(&mut view.state.session)
                        {
                            Ok(()) => {
                                view.invalidate_document_caches();
                                finish_compliance_correct_dialog(view, window, cx);
                            }
                            Err(err) => {
                                view.dialog_host.compliance_correct.error_message = Some(err);
                                cx.notify();
                            }
                        }
                    });
                }),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .child(
                    Button::new("compliance-correct-cancel")
                        .outline()
                        .label(cat.translate("compliance.correctDialog.cancel"))
                        .on_click(move |_, window, app| {
                            let _ = w_cancel.update(app, |view, cx| {
                                finish_compliance_correct_dialog(view, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new("compliance-correct-confirm")
                        .primary()
                        .label(cat.translate("compliance.correctDialog.confirm"))
                        .on_click(move |_, window, app| {
                            let _ = w_confirm.update(app, |view, cx| {
                                confirm_compliance_correct_action(view, window, cx);
                            });
                        }),
                ),
        )
        .into_any_element();

    (body, footer)
}

pub(super) fn build_overview_tab(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.compliance;
    let mut items = Vec::new();

    let langs_summary = if st.detected_languages.is_empty() {
        "-".to_owned()
    } else {
        st.detected_languages
            .iter()
            .map(|(lang, count)| format!("{lang} ({count})"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    items.push(form_row(
        cat.translate("compliance.detectedLanguages"),
        div()
            .text_xs()
            .line_height(gpui_kit::relative(1.4))
            .text_color(cx.theme().foreground)
            .child(langs_summary),
        cx,
    ));

    let visible_issues = st.filtered_issues();
    let visible_owned: Vec<ComplianceIssueItem> = visible_issues.iter().copied().cloned().collect();
    let safe_fix_count = select_safe_batch_fixes(&visible_owned).len();

    let domain_options = compliance_domain_filter_options(st, cat);
    let w_domain = weak.clone();
    let filters_and_actions = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .flex_wrap()
        .justify_between()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().child(render_radio_selector(
            "comp-domain-radio",
            &domain_options,
            st.domain_filter,
            true,
            move |domain, _, app| {
                let _ = w_domain.update(app, |view, cx| {
                    view.dialog_host.compliance.domain_filter = domain;
                    cx.notify();
                });
            },
            cx,
        )));
    items.push(filters_and_actions.into_any_element());

    let w_verify = weak.clone();
    let w_safe = weak.clone();
    let w_reset = weak.clone();
    let safe_label = if safe_fix_count > 0 {
        format!(
            "{} ({safe_fix_count})",
            cat.translate("compliance.correctAllSafe")
        )
    } else {
        cat.translate("compliance.correctAllSafe")
    };
    let reset_label = fmt_key(
        cat,
        "compliance.resetIgnored",
        &[("count", &st.ignored_count.to_string())],
    );
    let action_bar = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .flex_wrap()
        .gap_2()
        .child(
            Button::new("comp-verify-btn")
                .small()
                .outline()
                .label(cat.translate("compliance.verifyDocument"))
                .on_click(move |_, _, app| {
                    let _ = w_verify.update(app, |view, cx| {
                        view.dialog_host
                            .compliance
                            .refresh_from_session(&mut view.state.session);
                        view.invalidate_document_caches();
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("comp-correct-safe-btn")
                .small()
                .primary()
                .label(safe_label)
                .disabled(safe_fix_count == 0)
                .on_click(move |_, _, app| {
                    let _ = w_safe.update(app, |view, cx| {
                        match view
                            .dialog_host
                            .compliance
                            .apply_all_safe(&mut view.state.session)
                        {
                            Ok(_) => view.invalidate_document_caches(),
                            Err(err) => view.dialog_host.compliance.error_message = Some(err),
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("comp-reset-ignored-btn")
                .small()
                .outline()
                .label(reset_label)
                .disabled(st.ignored_count == 0)
                .on_click(move |_, _, app| {
                    let _ = w_reset.update(app, |view, cx| {
                        match view
                            .dialog_host
                            .compliance
                            .reset_ignored(&mut view.state.session)
                        {
                            Ok(()) => view.invalidate_document_caches(),
                            Err(err) => view.dialog_host.compliance.error_message = Some(err),
                        }
                        cx.notify();
                    });
                }),
        );
    items.push(action_bar.into_any_element());

    // Bordered outer container prevents the border from scrolling with its inner viewport.
    let list_body: AnyElement = if visible_issues.is_empty() {
        div()
            .w_full()
            .h(px(280.0))
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .line_height(gpui_kit::relative(1.4))
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("compliance.noViolations"))
            .into_any_element()
    } else {
        let mut list = v_flex()
            .w_full()
            .min_w_0()
            .max_h(px(300.0))
            .overflow_y_scrollbar()
            .p_2()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .pb_2()
            .gap_2();
        for (idx, issue) in visible_issues.into_iter().enumerate() {
            let sug_preview = issue
                .suggestions
                .first()
                .map(|s| format!(" -> {s}"))
                .unwrap_or_default();
            let issue_correct = issue.clone();
            let issue_jump = issue.clone();
            let issue_ignore = issue.clone();
            let w_corr = weak.clone();
            let w_jump = weak.clone();
            let w_ign = weak.clone();

            let mut header_row = h_flex()
                .flex_row_dir(cx)
                .items_center()
                .flex_wrap()
                .gap_1p5()
                .child(domain_badge(issue.domain, cat, cx))
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground)
                        .child(issue.rule_title.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.35))
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("[{}] {}", issue.language, issue.source_ref)),
                );
            if let Some(page) = issue.page_number {
                let page_label = fmt_key(
                    cat,
                    "dialogs.convertMaster.pageBadge",
                    &[("page", &page.to_string())],
                );
                header_row = header_row.child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(cx.theme().muted)
                        .text_xs()
                        .line_height(gpui_kit::relative(1.35))
                        .text_color(cx.theme().muted_foreground)
                        .child(page_label),
                );
            }

            let row = v_flex()
                .w_full()
                .min_w_0()
                .p_2()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border.opacity(0.6))
                .bg(cx.theme().secondary.opacity(0.35))
                .child(header_row)
                .child(
                    div()
                        .w_full()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .text_color(cx.theme().foreground)
                        .child(match issue.fix_action.as_ref() {
                            Some(action)
                                if !matches!(action, ComplianceFixAction::ReplaceText { .. }) =>
                            {
                                format!("{} — {}", format_fix_action_summary(action), issue.message)
                            }
                            _ => format!(
                                "\"{}\"{} — {}",
                                issue.current_text, sug_preview, issue.message
                            ),
                        }),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .justify_flex_end()
                        .gap_1p5()
                        .child(
                            Button::new(gpui_kit::SharedString::from(format!(
                                "comp-row-jump-{idx}"
                            )))
                            .small()
                            .outline()
                            .label(cat.translate("compliance.correctDialog.jumpTo"))
                            .on_click(move |_, window, app| {
                                let _ = w_jump.update(app, |view, cx| {
                                    match view
                                        .dialog_host
                                        .compliance
                                        .jump_to_issue(&mut view.state.session, &issue_jump)
                                    {
                                        Ok(()) => {
                                            view.dialog_host.compliance.error_message = None;
                                            view.state.sync_chrome_from_session();
                                            reveal_selection_in_workspace(view, window, cx);
                                        }
                                        Err(err) => {
                                            view.dialog_host.compliance.error_message = Some(err);
                                        }
                                    }
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            Button::new(gpui_kit::SharedString::from(format!(
                                "comp-row-ign-{idx}"
                            )))
                            .small()
                            .outline()
                            .label(cat.translate("compliance.contextMenu.dontCheckThis"))
                            .on_click(move |_, _, app| {
                                let _ = w_ign.update(app, |view, cx| {
                                    match view
                                        .dialog_host
                                        .compliance
                                        .ignore_issue(&mut view.state.session, &issue_ignore)
                                    {
                                        Ok(()) => view.invalidate_document_caches(),
                                        Err(err) => {
                                            view.dialog_host.compliance.error_message = Some(err);
                                        }
                                    }
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            Button::new(gpui_kit::SharedString::from(format!(
                                "comp-row-corr-{idx}"
                            )))
                            .small()
                            .primary()
                            .label(cat.translate("compliance.correctDialog.correct"))
                            .on_click(move |_, window, app| {
                                let _ = w_corr.update(app, |view, cx| {
                                    view.dialog_host.compliance_correct =
                                        ComplianceCorrectDialogState::from_overview_issue(
                                            &issue_correct,
                                        );
                                    view.dialog_host.pending_preserve_dialog =
                                        Some(ActiveDialog::ComplianceCorrect);
                                    view.open_dialog_for_kind(
                                        ActiveDialog::ComplianceCorrect,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                        ),
                );
            list = list.child(row);
        }
        list.into_any_element()
    };

    items.push(
        div()
            .w_full()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(list_body)
            .into_any_element(),
    );

    items
}

pub(super) fn build_settings_tab(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.compliance;
    let mut items = Vec::new();

    if st.managed_locked {
        let msg = cat.translate("compliance.policyLockedBanner");
        items.extend(info_banner(Some(msg.as_str()), cx));
    }
    if st.user_packs_blocked {
        let msg = cat.translate("compliance.policyBlockedBanner");
        items.extend(info_banner(Some(msg.as_str()), cx));
    }

    let w_en = weak.clone();
    items.push(render_checkbox_line(
        "comp-set-enabled",
        cat.translate("compliance.enableMonitoring"),
        st.config.enabled,
        move |checked, _, app| {
            let _ = w_en.update(app, |view, cx| {
                view.dialog_host.compliance.config.enabled = *checked;
                cx.notify();
            });
        },
    ));

    let w_wr = weak.clone();
    let w_or = weak.clone();
    let w_ty = weak.clone();
    let w_la = weak.clone();
    let w_st = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_4()
            .child(render_checkbox_line(
                "comp-set-writing",
                cat.translate("compliance.domainWriting"),
                st.config.check_writing,
                move |checked, _, app| {
                    let _ = w_wr.update(app, |view, cx| {
                        view.dialog_host.compliance.config.check_writing = *checked;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "comp-set-orthography",
                cat.translate("compliance.domainOrthography"),
                st.config.check_orthography,
                move |checked, _, app| {
                    let _ = w_or.update(app, |view, cx| {
                        view.dialog_host.compliance.config.check_orthography = *checked;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "comp-set-typography",
                cat.translate("compliance.domainTypography"),
                st.config.check_typography,
                move |checked, _, app| {
                    let _ = w_ty.update(app, |view, cx| {
                        view.dialog_host.compliance.config.check_typography = *checked;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "comp-set-layout",
                cat.translate("compliance.domainLayout"),
                st.config.check_layout,
                move |checked, _, app| {
                    let _ = w_la.update(app, |view, cx| {
                        view.dialog_host.compliance.config.check_layout = *checked;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "comp-set-structure",
                cat.translate("compliance.domainStructure"),
                st.config.check_structure,
                move |checked, _, app| {
                    let _ = w_st.update(app, |view, cx| {
                        view.dialog_host.compliance.config.check_structure = *checked;
                        cx.notify();
                    });
                },
            ))
            .into_any_element(),
    );

    items.push(section_heading(cat.translate("compliance.rulePacks"), cx));

    let (pack_labels, pack_selected_idx) =
        compliance_rule_pack_dropdown_options(&st.packs, st.selected_pack_id.as_deref());
    let pack_ids: Vec<String> = st.packs.iter().map(|p| p.id.clone()).collect();
    let w_pk = weak.clone();
    items.push(render_dropdown_index_selector(
        "comp-pack-dd",
        &pack_labels,
        pack_selected_idx,
        320.0,
        move |idx, _, app| {
            if let Some(id) = pack_ids.get(idx).cloned() {
                let _ = w_pk.update(app, |view, cx| {
                    view.dialog_host.compliance.selected_pack_id = Some(id);
                    cx.notify();
                });
            }
        },
        cx,
    ));

    let selected_pack = st
        .selected_pack_id
        .as_deref()
        .and_then(|id| st.packs.iter().find(|p| p.id == id));
    if let Some(pack) = selected_pack {
        let meta_line = format!(
            "{} (v{}, {} rules) — {}",
            pack.language,
            pack.version,
            pack.rule_count,
            pack.sources.join("; ")
        );
        let pack_checked = st.effective_pack_checked(pack);
        let pack_clone = pack.clone();
        let w_pt = weak.clone();
        items.push(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(render_checkbox_line_disabled(
                    "comp-pack-enabled",
                    cat.translate("compliance.enablePack"),
                    pack_checked,
                    pack.locked,
                    move |checked, _, app| {
                        let _ = w_pt.update(app, |view, cx| {
                            view.dialog_host
                                .compliance
                                .toggle_pack(&pack_clone, *checked);
                            cx.notify();
                        });
                    },
                ))
                .child(pack_source_badges(pack, cat, cx))
                .into_any_element(),
        );
        items.extend(info_banner(Some(meta_line.as_str()), cx));
    }

    let sel_id = st.selected_pack_id.as_deref();
    let mut rules_list = v_flex()
        .w_full()
        .min_w_0()
        .min_h(px(90.0))
        .max_h(px(196.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_1p5();
    let mut shown_rules = 0usize;
    for rule in &st.rules {
        if let Some(id) = sel_id
            && rule.pack_id != id
        {
            continue;
        }
        shown_rules += 1;
        let enabled = st.effective_rule_checked(rule);
        let rule_id = rule.id.clone();
        let default_on = rule.enabled_by_default;
        let locked = rule.locked;
        let w_r = weak.clone();
        let label = format!(
            "[{}] {} ({})",
            domain_label(rule.domain, cat),
            rule.title,
            rule.source_ref
        );
        rules_list = rules_list.child(render_checkbox_line_disabled(
            gpui_kit::SharedString::from(format!("comp-rule-{shown_rules}")),
            label,
            enabled,
            locked,
            move |checked, _, app| {
                let _ = w_r.update(app, |view, cx| {
                    view.dialog_host
                        .compliance
                        .toggle_rule_with_default(&rule_id, default_on, *checked);
                    cx.notify();
                });
            },
        ));
    }
    items.push(
        div()
            .w_full()
            .min_w_0()
            .flex_1()
            .min_h(px(90.0))
            .max_h(px(196.0))
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(rules_list)
            .into_any_element(),
    );

    let is_user_pack = selected_pack.is_some_and(|p| p.source == DictionaryPackSource::User);
    let export_pack_id = selected_pack.map(|p| p.id.clone());
    let w_imp = weak.clone();
    let w_exp = weak.clone();
    let w_open = weak.clone();
    let w_rem = weak;
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_shrink_0()
            .justify_between()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("comp-import-pack")
                            .small()
                            .outline()
                            .label(cat.translate("compliance.importPack"))
                            .disabled(st.user_packs_blocked)
                            .on_click(move |_, window, app| {
                                let _ = w_imp.update(app, |view, cx| {
                                    view.open_native_file_dialog(
                                        FileDialogKind::InstallCompliancePack,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    )
                    .child(
                        Button::new("comp-export-pack")
                            .small()
                            .outline()
                            .label(cat.translate("compliance.exportPack"))
                            .disabled(export_pack_id.is_none())
                            .on_click(move |_, window, app| {
                                if let Some(ref id) = export_pack_id {
                                    let id_owned = id.clone();
                                    let _ = w_exp.update(app, |view, cx| {
                                        view.open_native_export_compliance_pack_dialog(
                                            id_owned, window, cx,
                                        );
                                    });
                                }
                            }),
                    )
                    .child(
                        Button::new("comp-open-folder")
                            .small()
                            .outline()
                            .label(cat.translate("compliance.openFolder"))
                            .on_click(move |_, _, app| {
                                let _ = w_open.update(app, |view, cx| {
                                    let dir = view.state.profile.compliance_dir();
                                    let res = if !dir.exists() {
                                        std::fs::create_dir_all(&dir)
                                            .map_err(|e| e.to_string())
                                            .and_then(|()| {
                                                open_folder_in_file_manager(&dir)
                                                    .map_err(|e| e.to_string())
                                            })
                                    } else {
                                        open_folder_in_file_manager(&dir).map_err(|e| e.to_string())
                                    };
                                    if let Err(err) = res {
                                        view.dialog_host.compliance.error_message = Some(err);
                                    }
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .child(
                Button::new("comp-remove-pack")
                    .small()
                    .outline()
                    .label(cat.translate("compliance.removePack"))
                    .disabled(!is_user_pack || st.user_packs_blocked)
                    .on_click(move |_, _, app| {
                        let _ = w_rem.update(app, |view, cx| {
                            let profile = view.state.profile.clone();
                            match view
                                .dialog_host
                                .compliance
                                .remove_selected_user_pack(&profile, &mut view.state.session)
                            {
                                Ok(_) => view.invalidate_document_caches(),
                                Err(err) => view.dialog_host.compliance.error_message = Some(err),
                            }
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );

    items
}
