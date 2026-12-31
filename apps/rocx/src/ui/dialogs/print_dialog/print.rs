use super::*;

pub(super) const fn bytes_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

pub(super) const fn find_paper_format_const(id: &str) -> &'static PaperFormatSpec {
    let mut i = 0;
    while i < PAPER_FORMATS.len() {
        if bytes_eq(PAPER_FORMATS[i].id.as_bytes(), id.as_bytes()) {
            return &PAPER_FORMATS[i];
        }
        i += 1;
    }
    &PAPER_FORMATS[0]
}

pub(super) fn detect_sheet_size_from_session(session: &EditorSession) -> SheetSizeChoice {
    let pkg = session.package();
    if let Some(sect_el) = find_body_sect_pr(&pkg.main_part().root)
        && let Some(pg_sz) = find_wml_child(sect_el, "pgSz")
        && let (Some(w_tw), Some(h_tw)) = (parse_attr_i32(pg_sz, "w"), parse_attr_i32(pg_sz, "h"))
        && w_tw > 0
        && h_tw > 0
    {
        let id = detect_paper_format_id(w_tw, h_tw);
        if let Some(spec) = paper_format_by_id(id) {
            return SheetSizeChoice::Preset(spec);
        }
        return SheetSizeChoice::Custom {
            width_twips: w_tw.min(h_tw) as u32,
            height_twips: w_tw.max(h_tw) as u32,
        };
    }
    let proofing_lang = resolve_caret_formatting(session).proofing_lang;
    let lang_tag = proofing_lang
        .as_deref()
        .unwrap_or_else(|| session.locale().bcp47_tag());
    SheetSizeChoice::from_preset_id(default_paper_format_id_for_lang(lang_tag))
}

pub(crate) fn print_sheet_dropdown_options(
    selected: SheetSizeChoice,
    unit: LengthUnit,
    cat: &Catalog,
) -> (Vec<SheetSizeChoice>, Vec<String>, usize) {
    let mut choices = Vec::with_capacity(PAPER_FORMATS.len() + 1);
    let mut labels = Vec::with_capacity(PAPER_FORMATS.len() + 1);
    for spec in PAPER_FORMATS {
        choices.push(SheetSizeChoice::Preset(spec));
        labels.push(paper_format_option_label(spec, unit, cat));
    }
    if let SheetSizeChoice::Custom {
        width_twips,
        height_twips,
    } = selected
    {
        choices.push(selected);
        let custom_label = cat.translate("dialogs.pageSetup.custom");
        let w_str = format_length(f64::from(width_twips) / TWIPS_PER_PT, unit);
        let h_str = format_length(f64::from(height_twips) / TWIPS_PER_PT, unit);
        labels.push(format!("{custom_label} ({w_str} × {h_str})"));
    }
    let selected_idx = choices.iter().position(|c| *c == selected).unwrap_or(0);
    (choices, labels, selected_idx)
}

pub(super) fn default_printer_list() -> Vec<PrinterCapabilityInfo> {
    vec![PrinterCapabilityInfo {
        name: "System Default".to_owned(),
        is_default: true,
        supports_duplex: true,
        supports_color: true,
        trays: vec![PaperTrayInfo {
            id: "Auto".to_owned(),
            display_name: "Auto".to_owned(),
        }],
    }]
}

pub(super) fn collect_printable_comments(session: &mut EditorSession) -> Vec<PrintableCommentItem> {
    let layout = session.ensure_print_layout_arc().ok();
    let threads =
        CommentService::list_threads(session.package(), layout.as_deref()).unwrap_or_default();
    let mut items = Vec::new();
    for thread in threads {
        let page_index = thread.anchor_page.unwrap_or(0);
        let anchor_y_pt = thread.anchor_y_pt.unwrap_or(72.0);
        items.push(PrintableCommentItem {
            index: items.len() + 1,
            page_index,
            anchor_y_pt,
            author: thread.root.author,
            timestamp: thread.root.date.unwrap_or_default(),
            text: thread.root.text,
            resolved: thread.done,
        });
        for reply in thread.replies {
            items.push(PrintableCommentItem {
                index: items.len() + 1,
                page_index,
                anchor_y_pt,
                author: reply.author,
                timestamp: reply.date.unwrap_or_default(),
                text: reply.text,
                resolved: thread.done,
            });
        }
    }
    items
}

#[must_use]
pub fn rasterize_print_preview_sheet(
    sheet: &PageDisplayList,
    fonts: &FontRegistry,
) -> Option<Arc<RenderImage>> {
    let w_pt = sheet.width_pt.max(1.0);
    let h_pt = sheet.height_pt.max(1.0);
    let sx = f64::from(PREVIEW_MAX_WIDTH_PX) / w_pt;
    let sy = f64::from(PREVIEW_MAX_HEIGHT_PX) / h_pt;
    let scale = sx.min(sy).clamp(0.1, 2.0);
    let width_px = (w_pt * scale).round().clamp(16.0, 1200.0) as u32;
    let height_px = (h_pt * scale).round().clamp(16.0, 1600.0) as u32;
    let req = TileRequest {
        scale_factor: scale,
        origin_px: (0, 0),
        width_px,
        height_px,
    };
    let tile = rasterize_page_tile(sheet, &req, &FontRegistryGlyphProvider(fonts)).ok()?;
    rgba_tile_into_render_image(tile).ok()
}

pub fn execute_print_submission_sync(
    pages: &[PageDisplayList],
    fonts: &FontRegistry,
    cfg: &PrintPipelineConfig,
    job_title: &str,
) -> Result<String, String> {
    execute_print_submission_with_comments_sync(pages, &[], fonts, cfg, job_title)
}

pub fn execute_print_submission_with_comments_sync(
    pages: &[PageDisplayList],
    comments: &[PrintableCommentItem],
    fonts: &FontRegistry,
    cfg: &PrintPipelineConfig,
    job_title: &str,
) -> Result<String, String> {
    let bytes =
        build_print_pdf_with_comments(pages, comments, fonts, cfg).map_err(|e| e.to_string())?;
    let staged =
        submit_pdf_to_os_print_with_options(&bytes, job_title, cfg).map_err(|e| e.to_string())?;
    Ok(staged.to_string_lossy().into_owned())
}

pub(super) fn remap_pages_and_comments_for_plan(
    pages: &[PageDisplayList],
    comments: &[PrintableCommentItem],
    single_job: &PrintJobConfig,
    plan: &[usize],
) -> (Vec<PageDisplayList>, Vec<PrintableCommentItem>) {
    let selected_pages: Vec<PageDisplayList> = plan
        .iter()
        .enumerate()
        .map(|(new_idx, &old_idx)| {
            let mut cloned = pages[old_idx].clone();
            cloned.page_index = new_idx;
            cloned
        })
        .collect();
    if single_job.range_spec.is_none() && single_job.parity == PrintParity::All {
        return (selected_pages, comments.to_vec());
    }
    let mut page_map: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (new_idx, &old_idx) in plan.iter().enumerate() {
        page_map.entry(old_idx).or_default().push(new_idx);
    }
    let mut remapped = Vec::new();
    for item in comments {
        if let Some(new_indices) = page_map.get(&item.page_index) {
            for &new_idx in new_indices {
                let mut cloned = item.clone();
                cloned.page_index = new_idx;
                remapped.push(cloned);
            }
        }
    }
    (selected_pages, remapped)
}

pub(in super::super) fn build_print_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.print;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.extend(info_banner(st.status_message.as_deref(), cx));

    let left_controls = build_print_left_controls(ws, weak.clone(), cat, cx);
    let right_preview = build_print_preview_pane(st, weak.clone(), cat, cx);
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .min_h(px(0.0))
            .min_w_0()
            .gap_4()
            .items_stretch()
            .w_full()
            .child(left_controls)
            .child(right_preview)
            .into_any_element(),
    );

    let w_print = weak.clone();
    let w_cancel = weak;
    let can_print =
        st.validation_error.is_none() && !st.imposed_pages.is_empty() && !st.is_printing;
    let print_lbl = if st.is_printing {
        cat.translate("print.printing")
    } else {
        cat.translate("print.submitPrint")
    };
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::super::option_pill_with_mnemonic(
                "pr-cancel",
                Some('C'),
                &cat.translate("common.cancel"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
            }),
        )
        .child({
            let btn = super::super::option_pill_with_icon_and_mnemonic(
                "pr-submit",
                IconName::Printer,
                Some('P'),
                &print_lbl,
                true,
                cx,
            );
            if can_print {
                btn.on_click(move |_, _, app| {
                    let _ = w_print.update(app, |view, cx| {
                        view.trigger_async_print_submit(cx);
                    });
                })
            } else {
                btn
            }
        })
        .into_any_element();
    (body, footer)
}

pub(super) fn build_print_left_controls(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.print;
    let host = &ws.dialog_host;

    let w_range = weak.clone();
    let range_opts = [
        (true, cat.translate("print.allPages")),
        (false, cat.translate("dialogs.pageSetup.custom")),
    ];
    let range_mode = render_radio_selector(
        "pr-range-radio",
        &range_opts,
        st.range_all,
        radio_horizontal_for_narrow_pane(range_opts.len()),
        move |range_all, window, app| {
            let _ = w_range.update(app, |view, cx| {
                view.dialog_host.print.range_all = range_all;
                if !range_all
                    && view.dialog_host.print.page_range_text.trim().is_empty()
                    && !view.dialog_host.print.source_pages.is_empty()
                {
                    let default_rng = format!("1-{}", view.dialog_host.print.source_pages.len());
                    view.dialog_host.print.page_range_text = default_rng.clone();
                    view.dialog_host
                        .set_input_text("print.range", &default_rng, window, cx);
                }
                view.refresh_print_dialog_preview(window, cx);
            });
        },
        cx,
    );

    let parities = [
        (PrintParity::All, cat.translate("print.allPages")),
        (PrintParity::OddOnly, cat.translate("print.oddOnly")),
        (PrintParity::EvenOnly, cat.translate("print.evenOnly")),
    ];
    let w_par = weak.clone();
    let par_row = render_radio_selector(
        "pr-parity-radio",
        &parities,
        st.parity,
        radio_horizontal_for_narrow_pane(parities.len()),
        move |par, window, app| {
            let _ = w_par.update(app, |view, cx| {
                view.dialog_host.print.parity = par;
                view.refresh_print_dialog_preview(window, cx);
            });
        },
        cx,
    );

    let imps = [
        (
            ImpositionChoice::Single,
            cat.translate("print.normalSingle"),
        ),
        (ImpositionChoice::NUp2, cat.translate("print.nupTwo")),
        (ImpositionChoice::NUp4, cat.translate("print.nupFour")),
        (ImpositionChoice::NUp6, cat.translate("print.nupSix")),
        (ImpositionChoice::NUp9, cat.translate("print.nupNine")),
        (ImpositionChoice::NUp16, cat.translate("print.nupSixteen")),
        (
            ImpositionChoice::BookletLeft,
            cat.translate("print.bookletLeft"),
        ),
        (
            ImpositionChoice::BookletRight,
            cat.translate("print.bookletRight"),
        ),
    ];
    let w_imp = weak.clone();
    let imp_row = render_dropdown_selector(
        "pr-nup-dd",
        &imps,
        st.imposition,
        200.0,
        move |choice, window, app| {
            let _ = w_imp.update(app, |view, cx| {
                view.dialog_host.print.imposition = choice;
                view.dialog_host.print.preview_sheet_index = 0;
                view.refresh_print_dialog_preview(window, cx);
            });
        },
        cx,
    );

    let (sheet_choices, sheet_labels, selected_sheet_idx) = print_sheet_dropdown_options(
        st.sheet_size,
        st.measurement_system.default_length_unit(),
        cat,
    );
    let w_sh = weak.clone();
    let sh_row = render_dropdown_index_selector(
        "pr-sheet-dd",
        &sheet_labels,
        Some(selected_sheet_idx),
        220.0,
        move |idx, window, app| {
            if let Some(&choice) = sheet_choices.get(idx) {
                let _ = w_sh.update(app, |view, cx| {
                    view.dialog_host.print.sheet_size = choice;
                    view.refresh_print_dialog_preview(window, cx);
                });
            }
        },
        cx,
    );

    let w_col = weak.clone();
    let hw_controls = build_print_hardware_controls(st, weak.clone(), cat, cx);
    v_flex()
        .w(px(410.0))
        .flex_shrink_0()
        .h_full()
        .min_h(px(0.0))
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_2p5()
        .child(hw_controls)
        .child(form_grid_pair(
            form_row(
                cat.translate("print.copies"),
                super::super::steppers_previews::wrap_numeric_input_with_scroll(
                    weak.clone(),
                    host,
                    "print.copies",
                    Some(85.0),
                    super::super::steppers_previews::StepperValueKind::Integer {
                        step: 1,
                        min: 1,
                        max: 999,
                    },
                    crate::measurement::MeasurementSystem::Metric,
                ),
                cx,
            ),
            render_checkbox_line(
                "pr-collate",
                cat.translate("print.collate"),
                st.collate,
                move |v, _, app| {
                    let _ = w_col.update(app, |view, cx| {
                        view.dialog_host.print.collate = *v;
                        cx.notify();
                    });
                },
            ),
            cx,
        ))
        .child(form_row(
            cat.translate("print.pageRange"),
            v_flex()
                .w_full()
                .min_w_0()
                .gap_1p5()
                .child(range_mode)
                .child(input_control_full_width(host, "print.range")),
            cx,
        ))
        .child(form_row(cat.translate("print.pageParity"), par_row, cx))
        .child(form_row(cat.translate("print.nup"), imp_row, cx))
        .child(form_row(cat.translate("print.paperSize"), sh_row, cx))
        .into_any_element()
}

pub(super) fn build_print_hardware_controls(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let printer_row = build_printer_selector_row(st, weak.clone(), cat, cx);
    let tray_row = build_tray_selector_row(st, weak.clone(), cat, cx);
    let duplex_row = build_duplex_selector_row(st, weak.clone(), cat, cx);
    let color_row = build_color_selector_row(st, weak.clone(), cat, cx);
    let comments_row = build_comments_selector_row(st, weak, cat, cx);

    v_flex()
        .gap_2p5()
        .child(form_row(
            cat.translate("dialogs.print.printer"),
            printer_row,
            cx,
        ))
        .child(form_row(cat.translate("dialogs.print.tray"), tray_row, cx))
        .child(form_row(
            cat.translate("dialogs.print.duplex"),
            duplex_row,
            cx,
        ))
        .child(form_row(
            cat.translate("dialogs.print.colorMode"),
            color_row,
            cx,
        ))
        .child(form_row(
            cat.translate("dialogs.print.commentsMode"),
            comments_row,
            cx,
        ))
        .into_any_element()
}

pub(super) fn build_printer_selector_row(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let labels: Vec<String> = st
        .printers
        .iter()
        .map(|printer| {
            if printer.name == "System Default" {
                cat.translate("dialogs.print.systemDefault")
            } else {
                printer.name.clone()
            }
        })
        .collect();
    let selected_idx = st
        .printers
        .get(st.selected_printer_index)
        .map(|_| st.selected_printer_index);
    render_dropdown_index_selector(
        "pr-printer-dd",
        &labels,
        selected_idx,
        220.0,
        move |idx, window, app| {
            let _ = weak.update(app, |view, cx| {
                select_print_dialog_printer(&mut view.dialog_host.print, idx);
                view.refresh_print_dialog_preview(window, cx);
            });
        },
        cx,
    )
}

pub(super) fn select_print_dialog_printer(st: &mut PrintDialogState, idx: usize) {
    let Some(printer) = st.printers.get(idx).cloned() else {
        return;
    };
    st.selected_printer_index = idx;
    st.selected_tray = printer.trays.first().map(|t| t.id.clone());
    if !printer.supports_duplex {
        st.duplex = DuplexMode::Simplex;
    }
    if !printer.supports_color && st.color_mode == PrintColorMode::Color {
        st.color_mode = PrintColorMode::Grayscale;
    }
}

pub(super) fn build_tray_selector_row(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let trays = st.active_printer_trays();
    if trays.is_empty() {
        let fallback = [cat.translate("dialogs.print.trayAuto")];
        return render_dropdown_index_selector(
            "pr-tray-dd",
            &fallback,
            Some(0),
            180.0,
            |_, _, _| {},
            cx,
        );
    }
    let tray_ids: Vec<String> = trays.iter().map(|t| t.id.clone()).collect();
    let labels: Vec<String> = trays
        .iter()
        .map(|tray| {
            if tray.id == "Auto" && tray.display_name == "Auto" {
                cat.translate("dialogs.print.trayAuto")
            } else {
                tray.display_name.clone()
            }
        })
        .collect();
    let selected_idx = st
        .selected_tray
        .as_deref()
        .and_then(|sel| tray_ids.iter().position(|id| id == sel));
    render_dropdown_index_selector(
        "pr-tray-dd",
        &labels,
        selected_idx,
        180.0,
        move |idx, _, app| {
            if let Some(tray_id) = tray_ids.get(idx) {
                let _ = weak.update(app, |view, cx| {
                    view.dialog_host.print.selected_tray = Some(tray_id.clone());
                    cx.notify();
                });
            }
        },
        cx,
    )
}

pub(super) fn build_duplex_selector_row(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let supports_duplex = st.selected_printer().is_none_or(|p| p.supports_duplex);
    let options = [
        (
            DuplexMode::Simplex,
            cat.translate("dialogs.print.duplexSimplex"),
        ),
        (
            DuplexMode::LongEdge,
            cat.translate("dialogs.print.duplexLongEdge"),
        ),
        (
            DuplexMode::ShortEdge,
            cat.translate("dialogs.print.duplexShortEdge"),
        ),
    ];
    let disabled = [false, !supports_duplex, !supports_duplex];
    render_radio_selector_with_disabled(
        "pr-duplex-radio",
        &options,
        st.duplex,
        radio_horizontal_for_narrow_pane(options.len()),
        &disabled,
        move |mode, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.print.duplex = mode;
                cx.notify();
            });
        },
        cx,
    )
}

pub(super) fn build_color_selector_row(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let supports_color = st.selected_printer().is_none_or(|p| p.supports_color);
    let options = [
        (
            PrintColorMode::Color,
            cat.translate("dialogs.print.colorColor"),
        ),
        (
            PrintColorMode::Grayscale,
            cat.translate("dialogs.print.colorGrayscale"),
        ),
        (
            PrintColorMode::BlackTextOnly,
            cat.translate("dialogs.print.colorBlackText"),
        ),
    ];
    let disabled = [!supports_color, false, false];
    render_radio_selector_with_disabled(
        "pr-color-radio",
        &options,
        st.color_mode,
        radio_horizontal_for_narrow_pane(options.len()),
        &disabled,
        move |mode, window, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.print.color_mode = mode;
                view.refresh_print_dialog_preview(window, cx);
            });
        },
        cx,
    )
}

pub(super) fn build_comments_selector_row(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (
            PrintCommentsMode::None,
            cat.translate("dialogs.print.commentsNone"),
        ),
        (
            PrintCommentsMode::InMargins,
            cat.translate("dialogs.print.commentsInMargins"),
        ),
        (
            PrintCommentsMode::EndOfPage,
            cat.translate("dialogs.print.commentsEndOfPage"),
        ),
        (
            PrintCommentsMode::EndOfDocument,
            cat.translate("dialogs.print.commentsEndOfDocument"),
        ),
    ];
    render_dropdown_selector(
        "pr-comments-dd",
        &options,
        st.comments_mode,
        180.0,
        move |mode, window, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.print.comments_mode = mode;
                view.dialog_host.print.preview_sheet_index = 0;
                view.refresh_print_dialog_preview(window, cx);
            });
        },
        cx,
    )
}

/// Fits `(sheet_width_pt, sheet_height_pt)` into `(max_width_px, max_height_px)` preserving aspect ratio.
#[must_use]
pub fn fit_print_preview_sheet_size(
    sheet_width_pt: f64,
    sheet_height_pt: f64,
    max_width_px: f32,
    max_height_px: f32,
) -> (f32, f32) {
    let w = if sheet_width_pt.is_finite() && sheet_width_pt > 0.0 {
        sheet_width_pt
    } else {
        612.0
    };
    let h = if sheet_height_pt.is_finite() && sheet_height_pt > 0.0 {
        sheet_height_pt
    } else {
        792.0
    };
    let max_w = f64::from(max_width_px.max(1.0));
    let max_h = f64::from(max_height_px.max(1.0));
    let scale = (max_w / w).min(max_h / h);
    let fitted_w = (w * scale).clamp(1.0, max_w) as f32;
    let fitted_h = (h * scale).clamp(1.0, max_h) as f32;
    (fitted_w, fitted_h)
}

/// Returns the aspect-ratio dimensions `(width_pt, height_pt)` of the active preview sheet,
/// falling back to the rasterized preview image's pixel size when no imposed sheet is present.
pub(super) fn print_preview_sheet_aspect_pt(st: &PrintDialogState) -> Option<(f64, f64)> {
    if let Some(s) = st.imposed_pages.get(st.preview_sheet_index) {
        Some((s.width_pt, s.height_pt))
    } else {
        let img = st.preview_image.as_ref()?;
        let px_size = img.size(0);
        Some((
            f64::from(px_size.width.0.max(1)),
            f64::from(px_size.height.0.max(1)),
        ))
    }
}

/// Fits a sheet into `(avail_width_px, avail_height_px)` preserving aspect ratio and returns the
/// centered `(offset_x, offset_y, fit_w, fit_h)` rect.
pub(super) fn fit_print_preview_rect(
    sheet_width_pt: f64,
    sheet_height_pt: f64,
    avail_width_px: f32,
    avail_height_px: f32,
) -> (f32, f32, f32, f32) {
    if !avail_width_px.is_finite()
        || !avail_height_px.is_finite()
        || avail_width_px <= 0.0
        || avail_height_px <= 0.0
    {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let (fit_w, fit_h) = fit_print_preview_sheet_size(
        sheet_width_pt,
        sheet_height_pt,
        avail_width_px,
        avail_height_px,
    );
    let offset_x = ((avail_width_px - fit_w) * 0.5).max(0.0);
    let offset_y = ((avail_height_px - fit_h) * 0.5).max(0.0);
    (offset_x, offset_y, fit_w, fit_h)
}

/// Computes proportional preview container `(width_px, height_px)` for the active sheet inside `280x360`.
#[must_use]
pub fn print_preview_box_dimensions(st: &PrintDialogState) -> Option<(f32, f32)> {
    let (w_pt, h_pt) = print_preview_sheet_aspect_pt(st)?;
    Some(fit_print_preview_sheet_size(
        w_pt,
        h_pt,
        PRINT_PREVIEW_BOX_MAX_W_PX,
        PRINT_PREVIEW_BOX_MAX_H_PX,
    ))
}

pub(super) fn build_print_preview_pane(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let total = st.imposed_sheet_count();
    let cur = if total == 0 {
        0
    } else {
        st.preview_sheet_index + 1
    };
    let sheet_lbl = fmt_key(
        cat,
        "print.previewSheet",
        &[("current", &cur.to_string()), ("total", &total.to_string())],
    );
    let w_prev = weak.clone();
    let w_next = weak;

    let preview_box = if let Some(img) = st.preview_image.clone() {
        let (sheet_w_pt, sheet_h_pt) = print_preview_sheet_aspect_pt(st).unwrap_or((612.0, 792.0));
        let border_color = cx.theme().border;
        let bg_color = cx.theme().background;
        div()
            .flex_1()
            .w_full()
            .min_w_0()
            .min_h(px(0.0))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let avail_w = f32::from(bounds.size.width);
                        let avail_h = f32::from(bounds.size.height);
                        if avail_w < 2.0 || avail_h < 2.0 {
                            return;
                        }
                        let (offset_x, offset_y, fit_w, fit_h) =
                            fit_print_preview_rect(sheet_w_pt, sheet_h_pt, avail_w, avail_h);
                        if fit_w < 2.0 || fit_h < 2.0 {
                            return;
                        }
                        let outer = Bounds::new(
                            point(
                                bounds.origin.x + px(offset_x),
                                bounds.origin.y + px(offset_y),
                            ),
                            size(px(fit_w), px(fit_h)),
                        );
                        let radius_px = 6.0_f32.min(fit_w * 0.5).min(fit_h * 0.5);
                        let inner_radius_px = (radius_px - 1.0).max(0.0);
                        let inner = Bounds::new(
                            point(outer.origin.x + px(1.0), outer.origin.y + px(1.0)),
                            size(px((fit_w - 2.0).max(1.0)), px((fit_h - 2.0).max(1.0))),
                        );
                        window.paint_quad(PaintQuad {
                            bounds: outer,
                            corner_radii: Corners::all(px(radius_px)),
                            background: bg_color.into(),
                            border_widths: Edges::default(),
                            border_color: transparent_black(),
                            border_style: BorderStyle::Solid,
                        });
                        let _ = window.paint_image(
                            inner,
                            inner,
                            Corners::all(px(inner_radius_px)),
                            Arc::clone(&img),
                            0,
                            false,
                        );
                        window.paint_quad(PaintQuad {
                            bounds: outer,
                            corner_radii: Corners::all(px(radius_px)),
                            background: transparent_black().into(),
                            border_widths: Edges::all(px(1.0)),
                            border_color,
                            border_style: BorderStyle::Solid,
                        });
                    },
                )
                .size_full(),
            )
            .into_any_element()
    } else {
        let msg = if st.is_rendering_preview {
            cat.translate("print.renderingPreview")
        } else {
            cat.translate("print.noPreview")
        };
        div()
            .flex_1()
            .w_full()
            .min_w_0()
            .min_h(px(0.0))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(msg),
            )
            .into_any_element()
    };

    v_flex()
        .flex_1()
        .h_full()
        .min_w_0()
        .min_h(px(0.0))
        .gap_2()
        .items_center()
        .child(div().flex_none().child(section_heading(sheet_lbl, cx)))
        .child(preview_box)
        .child(
            h_flex()
                .flex_none()
                .w_full()
                .justify_center()
                .flex_row_dir(cx)
                .gap_2()
                .child(
                    option_pill("pr-sh-prev", "<", false, cx).on_click(move |_, window, app| {
                        let _ = w_prev.update(app, |view, cx| {
                            if view.dialog_host.print.preview_sheet_index > 0 {
                                view.dialog_host.print.preview_sheet_index -= 1;
                                view.schedule_print_preview_render(window, cx);
                            }
                        });
                    }),
                )
                .child(option_pill("pr-sh-next", ">", false, cx).on_click(
                    move |_, window, app| {
                        let _ = w_next.update(app, |view, cx| {
                            let max_idx = view
                                .dialog_host
                                .print
                                .imposed_sheet_count()
                                .saturating_sub(1);
                            if view.dialog_host.print.preview_sheet_index < max_idx {
                                view.dialog_host.print.preview_sheet_index += 1;
                                view.schedule_print_preview_render(window, cx);
                            }
                        });
                    },
                )),
        )
        .into_any_element()
}

pub(in super::super) fn title_stem_from_path(path: Option<&Path>, cat: &Catalog) -> String {
    path.and_then(|p| p.file_stem())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| cat.translate("titleBar.untitled"))
}
