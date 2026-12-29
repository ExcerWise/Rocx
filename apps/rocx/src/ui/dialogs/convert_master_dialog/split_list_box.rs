use super::*;

/// Returns `true` when `session` represents a `.dotx`/`.dotm` template document.
#[must_use]
pub fn is_template_document(session: &EditorSession) -> bool {
    if session.package().package_kind().is_template()
        || matches!(
            session.lifecycle().opened_format,
            FormatId::Dotx | FormatId::Dotm
        )
    {
        return true;
    }
    session
        .lifecycle()
        .source_path
        .as_deref()
        .and_then(|p| p.extension())
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dotx") || ext.eq_ignore_ascii_case("dotm"))
}

/// Evaluates whether the loaded non-template document should trigger the Master Document offer.
///
/// Each loaded [`DocumentId`](rocx_contracts::DocumentId) is evaluated at most once.
#[must_use]
pub fn evaluate_master_conversion_offer(
    state: &mut DocumentWindowState,
) -> Option<MasterConversionAssessment> {
    if state.chrome.start_screen.visible
        || state.chrome.active_dialog != ActiveDialog::None
        || state.session.lifecycle().source_path.is_none()
        || is_template_document(&state.session)
    {
        return None;
    }

    let doc_id = state.session.document_id().clone();
    if state.last_master_offer_evaluated_doc_id.as_ref() == Some(&doc_id) {
        return None;
    }
    state.last_master_offer_evaluated_doc_id = Some(doc_id);

    if !state
        .chrome
        .feature_visibility
        .is_enabled(crate::feature_groups::FeatureGroup::LargeDocuments)
        || state.settings.suppress_master_doc_conversion_prompt
    {
        return None;
    }

    let assessment = assess_document_for_master_conversion_opt(
        state.session.package(),
        state.session.cached_layout().map(Arc::as_ref),
    );
    assessment.should_offer.then_some(assessment)
}

pub(super) fn count_movable_body_blocks(pkg: &OoxmlPackage) -> usize {
    let Some(body) = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    else {
        return 0;
    };
    body.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .take_while(|e| !e.is_wml("sectPr"))
        .count()
}

pub(super) fn extract_block_title(
    pkg: &OoxmlPackage,
    start_block_idx: usize,
    fallback_num: usize,
) -> String {
    let Some(body) = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    else {
        return format!("Section {fallback_num}");
    };
    let blocks: Vec<&OoxmlElement> = body
        .children
        .iter()
        .filter_map(|n| n.as_element().map(Arc::as_ref))
        .take_while(|e| !e.is_wml("sectPr"))
        .collect();
    let end = (start_block_idx + TITLE_LOOKAHEAD_BLOCKS).min(blocks.len());
    for block in blocks.get(start_block_idx..end).into_iter().flatten() {
        if let Some(txt) = first_nonempty_paragraph_text(block) {
            return txt;
        }
    }
    format!("Section {fallback_num}")
}

pub(super) fn first_nonempty_paragraph_text(elem: &OoxmlElement) -> Option<String> {
    let mut stack: Vec<(&OoxmlElement, usize)> = vec![(elem, 0)];
    while let Some((cur, depth)) = stack.pop() {
        if cur.kind == NodeKind::Paragraph {
            let raw = project_final_paragraph_text(cur);
            let normalized: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            if !normalized.is_empty() {
                if normalized.chars().count() <= MAX_BLOCK_TITLE_CHARS {
                    return Some(normalized);
                }
                let prefix: String = normalized.chars().take(MAX_BLOCK_TITLE_CHARS - 1).collect();
                return Some(format!("{}…", prefix.trim_end()));
            }
            continue;
        }
        if depth >= 32 {
            continue;
        }
        for child in cur.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((ce, depth + 1));
            }
        }
    }
    None
}

pub(super) fn default_target_dir_string(source_path: Option<&Path>) -> String {
    source_path
        .and_then(Path::parent)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(super) fn default_master_filename(source_path: Option<&Path>) -> String {
    let Some(stem) = source_path
        .and_then(Path::file_stem)
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return "MasterDocument.docx".to_owned();
    };
    format!("{stem}_master.docx")
}

pub(super) fn normalized_path_for_compare(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    if let Some(parent) = path.parent()
        && let Some(name) = path.file_name()
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return canon_parent.join(name);
    }
    path.to_path_buf()
}

pub(super) fn paths_refer_to_same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let na = normalized_path_for_compare(a);
    let nb = normalized_path_for_compare(b);
    if na == nb {
        return true;
    }
    #[cfg(windows)]
    {
        na.to_string_lossy()
            .eq_ignore_ascii_case(&nb.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Rasterizes a single page thumbnail into a dialog-owned `RenderImage` on a background thread.
#[must_use]
pub fn rasterize_master_preview_thumbnail(
    pkg: &OoxmlPackage,
    layout: &DocumentLayout,
    fonts: &FontRegistry,
    page_index: usize,
    dark_canvas: bool,
) -> Option<Arc<RenderImage>> {
    let page = layout.pages.get(page_index)?;
    let opts = PaintOptions {
        dark_canvas,
        ..PaintOptions::default()
    };
    let display_list = paint_single_page_layout(layout, page_index, pkg, fonts, &opts).ok()?;
    let w_pt = page.width_pt.max(1.0);
    let h_pt = page.height_pt.max(1.0);
    let sx = f64::from(THUMB_RASTER_MAX_W_PX) / w_pt;
    let sy = f64::from(THUMB_RASTER_MAX_H_PX) / h_pt;
    let scale = sx.min(sy).clamp(0.05, 1.5);
    let width_px = (w_pt * scale).round().clamp(16.0, 400.0) as u32;
    let height_px = (h_pt * scale).round().clamp(16.0, 560.0) as u32;
    let req = TileRequest {
        scale_factor: scale,
        origin_px: (0, 0),
        width_px,
        height_px,
    };
    let tile = rasterize_page_tile(&display_list, &req, &FontRegistryGlyphProvider(fonts)).ok()?;
    rgba_tile_into_render_image(tile).ok()
}

/// Executes non-destructive Master Document conversion against a cloned read-only `OoxmlPackage`.
pub fn execute_master_conversion_snapshot(
    pkg: &OoxmlPackage,
    source_path: Option<PathBuf>,
    fonts: Arc<FontRegistry>,
    sandbox: PathSandbox,
    params: serde_json::Value,
) -> Result<(PathBuf, usize), String> {
    let cfg = SessionConfig {
        font_registry: Some(fonts),
        discovery_mode: DiscoveryMode::BundledOnly,
        sandbox,
        ..SessionConfig::default()
    };
    let mut temp_session =
        EditorSession::from_package(pkg.clone(), source_path, cfg).map_err(|e| e.to_string())?;
    let cmd_id = CommandId::new("master.convertToMaster").map_err(|e| e.to_string())?;
    let outcome = temp_session
        .execute_command(CommandRequest::new(cmd_id, params))
        .map_err(|e| e.to_string())?;
    let master_path = outcome.data["masterPath"]
        .as_str()
        .map(PathBuf::from)
        .ok_or_else(|| "master conversion did not return `masterPath`".to_owned())?;
    let subdoc_count = outcome.data["subdocCount"].as_u64().unwrap_or(0) as usize;
    Ok((master_path, subdoc_count))
}

/// Builds the [`ActiveDialog::ConvertToMasterPrompt`] dialog body and footer.
pub(in super::super) fn build_convert_master_prompt_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.convert_master_prompt;
    let mut body = Vec::new();
    body.push(
        div()
            .w_full()
            .text_sm()
            .line_height(relative(1.45))
            .text_color(cx.theme().foreground)
            .child(st.message(cat))
            .into_any_element(),
    );
    body.extend(info_banner(
        Some(&cat.translate("dialogs.convertMasterPrompt.copyNote")),
        cx,
    ));

    let w_dont_ask = weak.clone();
    body.push(render_checkbox_line(
        "cm-prompt-dont-ask",
        cat.translate("dialogs.convertMasterPrompt.dontAskAgain"),
        st.dont_ask_again,
        move |checked, _, app| {
            let _ = w_dont_ask.update(app, |view, cx| {
                view.dialog_host.convert_master_prompt.dont_ask_again = *checked;
                cx.notify();
            });
        },
    ));
    if st.dont_ask_again {
        body.extend(info_banner(
            Some(&format!(
                "{} → {}",
                cat.translate("dialogs.settings.dialogTitle"),
                cat.translate("dialogs.settings.offerMasterDocConversion")
            )),
            cx,
        ));
    }

    let w_not_now = weak.clone();
    let w_convert = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .justify_end()
        .gap_2()
        .child(
            Button::new("cm-prompt-not-now")
                .small()
                .outline()
                .label(cat.translate("dialogs.convertMasterPrompt.notNow"))
                .on_click(move |_, window, app| {
                    let _ = w_not_now.update(app, |view, cx| {
                        if let Err(err) = view
                            .dialog_host
                            .convert_master_prompt
                            .persist_suppression_if_checked(
                                &mut view.state.settings,
                                &view.state.profile,
                            )
                        {
                            view.state.chrome.set_status_banner(
                                crate::state::StatusBannerKind::Error,
                                err.to_string(),
                            );
                        }
                        close_active_modal(view, window, cx);
                    });
                }),
        )
        .child(
            Button::new("cm-prompt-convert")
                .small()
                .primary()
                .icon(lucide_15_icon(IconName::SquareSplitVertical))
                .label(cat.translate("dialogs.convertMasterPrompt.convertButton"))
                .on_click(move |_, window, app| {
                    let _ = w_convert.update(app, |view, cx| {
                        if let Err(err) = view
                            .dialog_host
                            .convert_master_prompt
                            .persist_suppression_if_checked(
                                &mut view.state.settings,
                                &view.state.profile,
                            )
                        {
                            view.state.chrome.set_status_banner(
                                crate::state::StatusBannerKind::Error,
                                err.to_string(),
                            );
                        }
                        close_active_modal(view, window, cx);
                        run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
                            ws.open_dialog_for_kind(
                                ActiveDialog::ConvertToMasterDocument,
                                ws_win,
                                ws_cx,
                            );
                        });
                    });
                }),
        )
        .into_any_element();

    (body, footer)
}

/// Builds the [`ActiveDialog::ConvertToMasterDocument`] dialog body and footer.
pub(in super::super) fn build_convert_master_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.convert_master;
    let host = &ws.dialog_host;

    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.extend(info_banner(
        Some(&cat.translate("dialogs.convertMaster.copyNotice")),
        cx,
    ));

    let left_pane = build_left_split_pane(st, &weak, host, cat, cx);
    let right_pane = build_right_preview_pane(st, &weak, host, cat, cx);
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .gap_3()
            .child(left_pane)
            .child(right_pane)
            .into_any_element(),
    );

    body.push(build_output_panel(st, &weak, host, cat, cx));

    let footer = build_convert_master_footer(st, weak, cat, cx);
    (body, footer)
}

pub(super) fn build_left_split_pane(
    st: &ConvertToMasterDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    host: &super::super::DialogHost,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let preset_labels = vec![
        cat.translate("dialogs.convertMaster.presetHeading1"),
        cat.translate("dialogs.convertMaster.presetHeading2"),
        cat.translate("dialogs.convertMaster.presetHeading3"),
        cat.translate("dialogs.convertMaster.presetSections"),
        fmt_key(
            cat,
            "dialogs.convertMaster.everyNPages",
            &[("count", &st.fixed_interval_pages.to_string())],
        ),
        cat.translate("dialogs.convertMaster.presetCustom"),
    ];
    let preset_idx = match st.strategy {
        SplitStrategy::Heading1 => Some(0),
        SplitStrategy::Heading2 => Some(1),
        SplitStrategy::Heading3 => Some(2),
        SplitStrategy::Sections => Some(3),
        SplitStrategy::PageInterval(_) => Some(4),
        SplitStrategy::Custom => Some(5),
    };
    let w_preset = weak.clone();
    let fixed_n = st.fixed_interval_pages;
    let preset_dropdown = render_dropdown_index_selector(
        "cm-preset-dd",
        &preset_labels,
        preset_idx,
        150.0,
        move |idx, _, app| {
            let _ = w_preset.update(app, |view, cx| {
                let next = match idx {
                    0 => SplitStrategy::Heading1,
                    1 => SplitStrategy::Heading2,
                    2 => SplitStrategy::Heading3,
                    3 => SplitStrategy::Sections,
                    4 => SplitStrategy::PageInterval(fixed_n),
                    _ => SplitStrategy::Custom,
                };
                view.dialog_host.convert_master.select_strategy(next);
                view.schedule_convert_master_thumbnails(cx);
                cx.notify();
            });
        },
        cx,
    );

    let w_reset = weak.clone();
    let reset_btn = Button::new("cm-reset-suggested")
        .small()
        .outline()
        .disabled(st.is_converting)
        .label(cat.translate("dialogs.convertMaster.resetSuggested"))
        .on_click(move |_, window, app| {
            let _ = w_reset.update(app, |view, cx| {
                view.dialog_host.convert_master.reset_to_suggested();
                let n_str = view.dialog_host.convert_master.fixed_interval_text.clone();
                view.dialog_host.set_input_text(
                    "convert_master.interval_pages",
                    &n_str,
                    window,
                    cx,
                );
                view.schedule_convert_master_thumbnails(cx);
                cx.notify();
            });
        });

    let preset_row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .text_xs()
                        .line_height(relative(1.4))
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("dialogs.convertMaster.presetLabel")),
                )
                .child(preset_dropdown),
        )
        .child(reset_btn);

    let is_interval = matches!(st.strategy, SplitStrategy::PageInterval(_));
    let w_dec = weak.clone();
    let w_inc = weak.clone();
    let interval_row = is_interval.then(|| {
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .line_height(relative(1.4))
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.convertMaster.presetPages")),
            )
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("cm-interval-dec")
                            .small()
                            .outline()
                            .disabled(st.fixed_interval_pages <= 1 || st.is_converting)
                            .label("−")
                            .on_click(move |_, window, app| {
                                let _ = w_dec.update(app, |view, cx| {
                                    let next = view
                                        .dialog_host
                                        .convert_master
                                        .fixed_interval_pages
                                        .saturating_sub(1)
                                        .max(1);
                                    view.dialog_host
                                        .convert_master
                                        .set_fixed_interval_pages(next);
                                    view.dialog_host.set_input_text(
                                        "convert_master.interval_pages",
                                        &next.to_string(),
                                        window,
                                        cx,
                                    );
                                    view.schedule_convert_master_thumbnails(cx);
                                    cx.notify();
                                });
                            }),
                    )
                    .child(input_control(host, "convert_master.interval_pages", 56.0))
                    .child(
                        Button::new("cm-interval-inc")
                            .small()
                            .outline()
                            .disabled(
                                st.fixed_interval_pages >= MAX_FIXED_INTERVAL_PAGES
                                    || st.is_converting,
                            )
                            .label("+")
                            .on_click(move |_, window, app| {
                                let _ = w_inc.update(app, |view, cx| {
                                    let next =
                                        (view.dialog_host.convert_master.fixed_interval_pages + 1)
                                            .min(MAX_FIXED_INTERVAL_PAGES);
                                    view.dialog_host
                                        .convert_master
                                        .set_fixed_interval_pages(next);
                                    view.dialog_host.set_input_text(
                                        "convert_master.interval_pages",
                                        &next.to_string(),
                                        window,
                                        cx,
                                    );
                                    view.schedule_convert_master_thumbnails(cx);
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .into_any_element()
    });

    let w_preamble = weak.clone();
    let preamble_cb = render_checkbox_line(
        "cm-keep-preamble",
        cat.translate("dialogs.convertMaster.keepPreamble"),
        st.keep_preamble,
        move |checked, _, app| {
            let _ = w_preamble.update(app, |view, cx| {
                view.dialog_host.convert_master.set_keep_preamble(*checked);
                cx.notify();
            });
        },
    );

    let list_header = div()
        .text_xs()
        .line_height(relative(1.4))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().foreground)
        .child(fmt_key(
            cat,
            "dialogs.convertMaster.splitListHeader",
            &[("count", &st.splits.len().to_string())],
        ));

    let split_list_box = render_split_list_box(st, weak, cat, cx);

    v_flex()
        .w(px(380.0))
        .flex_shrink_0()
        .h_full()
        .min_h(px(0.0))
        .gap_2()
        .child(preset_row)
        .children(interval_row)
        .child(preamble_cb)
        .child(list_header)
        .child(split_list_box)
        .into_any_element()
}

pub(super) fn render_split_list_box(
    st: &ConvertToMasterDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .id("cm-split-list-scroll")
        .size_full()
        .overflow_y_scrollbar()
        .p_1p5()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1();

    if let Some((start, end, count)) = st.front_matter_page_range() {
        let range_lbl = fmt_key(
            cat,
            "dialogs.convertMaster.pageRange",
            &[
                ("start", &start.to_string()),
                ("end", &end.to_string()),
                ("count", &count.to_string()),
            ],
        );
        list = list.child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_h(px(28.0))
                .items_center()
                .justify_between()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(cx.theme().secondary.opacity(0.65))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .line_height(relative(1.35))
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(cat.translate("dialogs.convertMaster.frontMatterRow")),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .line_height(relative(1.35))
                        .text_color(cx.theme().muted_foreground)
                        .child(range_lbl),
                ),
        );
    }

    if st.splits.is_empty() {
        list = list.child(
            div()
                .p_3()
                .text_xs()
                .line_height(relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.convertMaster.errorNoSplits")),
        );
    } else {
        let planned_subdocs = st.planned_paths.as_ref().ok().map(|p| p.subdocs.as_slice());
        for (idx, split) in st.splits.iter().enumerate() {
            let selected = st.selected_split_index == Some(idx);
            let file_name = planned_subdocs.and_then(|subs| subs.get(idx)).map_or_else(
                || format!("{:02}_subdoc.docx", idx + 1),
                |s| s.file_name.clone(),
            );
            let (start_p, end_p, count_p) = st.subdoc_page_range(idx);
            let range_lbl = fmt_key(
                cat,
                "dialogs.convertMaster.pageRange",
                &[
                    ("start", &start_p.to_string()),
                    ("end", &end_p.to_string()),
                    ("count", &count_p.to_string()),
                ],
            );
            let can_prev = !st.is_converting && st.can_shift_split(idx, -1);
            let can_next = !st.is_converting && st.can_shift_split(idx, 1);

            let w_sel = weak.clone();
            let w_prev = weak.clone();
            let w_next = weak.clone();
            let w_rem = weak.clone();

            list = list.child(
                v_flex()
                    .id(("cm-split-row", idx))
                    .w_full()
                    .min_h(px(46.0))
                    .px_2()
                    .py_1p5()
                    .gap_0p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .border_1()
                    .border_color(if selected {
                        cx.theme().accent
                    } else {
                        cx.theme().border.opacity(0.6)
                    })
                    .bg(if selected {
                        cx.theme().accent.opacity(0.14)
                    } else {
                        cx.theme().background
                    })
                    .on_click(move |_, _, app| {
                        let _ = w_sel.update(app, |view, cx| {
                            view.dialog_host.convert_master.selected_split_index = Some(idx);
                            view.schedule_convert_master_thumbnails(cx);
                            cx.notify();
                        });
                    })
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .line_height(relative(1.35))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(file_name),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(cx.theme().secondary)
                                    .text_xs()
                                    .line_height(relative(1.3))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(range_lbl),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .line_height(relative(1.35))
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(split.heading_title.clone()),
                            )
                            .child(
                                h_flex()
                                    .flex_row_dir(cx)
                                    .flex_shrink_0()
                                    .gap_0p5()
                                    .child(
                                        Button::new(("cm-shift-prev", idx))
                                            .xsmall()
                                            .outline()
                                            .disabled(!can_prev)
                                            .accessibility_label(
                                                cat.translate("dialogs.convertMaster.movePrevPage"),
                                            )
                                            .tooltip(
                                                cat.translate("dialogs.convertMaster.movePrevPage"),
                                            )
                                            .label("−1")
                                            .on_click(move |_, _, app| {
                                                let _ = w_prev.update(app, |view, cx| {
                                                    if view
                                                        .dialog_host
                                                        .convert_master
                                                        .shift_split_by_pages(idx, -1)
                                                    {
                                                        view.schedule_convert_master_thumbnails(cx);
                                                        cx.notify();
                                                    }
                                                });
                                            }),
                                    )
                                    .child(
                                        Button::new(("cm-shift-next", idx))
                                            .xsmall()
                                            .outline()
                                            .disabled(!can_next)
                                            .accessibility_label(
                                                cat.translate("dialogs.convertMaster.moveNextPage"),
                                            )
                                            .tooltip(
                                                cat.translate("dialogs.convertMaster.moveNextPage"),
                                            )
                                            .label("+1")
                                            .on_click(move |_, _, app| {
                                                let _ = w_next.update(app, |view, cx| {
                                                    if view
                                                        .dialog_host
                                                        .convert_master
                                                        .shift_split_by_pages(idx, 1)
                                                    {
                                                        view.schedule_convert_master_thumbnails(cx);
                                                        cx.notify();
                                                    }
                                                });
                                            }),
                                    )
                                    .child(
                                        Button::new(("cm-remove-split", idx))
                                            .xsmall()
                                            .outline()
                                            .disabled(st.is_converting)
                                            .accessibility_label(
                                                cat.translate("dialogs.convertMaster.removeSplit"),
                                            )
                                            .tooltip(
                                                cat.translate("dialogs.convertMaster.removeSplit"),
                                            )
                                            .icon(lucide_15_icon(IconName::X).size(px(12.0)))
                                            .on_click(move |_, _, app| {
                                                let _ = w_rem.update(app, |view, cx| {
                                                    view.dialog_host
                                                        .convert_master
                                                        .remove_split(idx);
                                                    view.schedule_convert_master_thumbnails(cx);
                                                    cx.notify();
                                                });
                                            }),
                                    ),
                            ),
                    ),
            );
        }
    }

    div()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(list)
        .into_any_element()
}
