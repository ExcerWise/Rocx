use super::*;

impl AppWorkspaceView {
    /// Mounts (or replaces) the active modal dialog in a draggable native window with persisted
    /// multi-monitor coordinates.
    pub(crate) fn mount_active_dialog(
        &mut self,
        dialog: ActiveDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if dialog == ActiveDialog::None {
            persist_and_close_dialog_window(self, window, cx);
            return;
        }
        self.dismiss_keyboard_chrome_mode(window, cx);
        self.classic_menu.clear_popup();
        if self.dialog_host.dialog_window_handle.is_some() {
            persist_and_close_dialog_window(self, window, cx);
        }

        let cat = catalog(self.state.session.locale());
        let title = resolve_dialog_window_title(self, dialog, cat);
        let width_px = dialog_width_for_kind(&dialog);
        let height_px = if dialog == ActiveDialog::WordCount {
            self.dialog_host
                .word_count
                .open_from_session(&mut self.state.session);
            find_replace::word_count_dialog_height_px(
                self.dialog_host.word_count.stats.has_selection,
                self.state.active_workspace.is_some(),
            )
        } else {
            dialog_default_height_for_kind(&dialog)
        };

        let options = self.build_dialog_window_options(
            title,
            (width_px, height_px),
            dialog_persistence_key(&dialog),
            dialog_is_resizable(&dialog),
            window,
            cx,
        );

        let mount_gen = self.dialog_host.begin_dialog_mount(dialog);
        let weak = cx.entity().downgrade();
        // Open the native dialog window outside any active `AppWorkspaceView` entity lease;
        // `gpui_kit::open_window` returns an async `Task` whose builder updates `AppWorkspaceView`.
        cx.defer(move |app| {
            open_deferred_dialog_window(weak, dialog, mount_gen, options, app);
        });
    }

    fn build_dialog_window_options(
        &self,
        title: String,
        size_px: (f32, f32),
        persistence_key: &str,
        resizable: bool,
        window: &Window,
        cx: &App,
    ) -> WindowOptions {
        let (width_px, height_px) = size_px;
        let (display_ids, display_areas) = collect_display_work_areas(cx);
        let parent_bounds = self
            .dialog_host
            .workspace_window_bounds
            .unwrap_or_else(|| window.bounds());
        let parent_rect = RectF {
            x: f32::from(parent_bounds.origin.x),
            y: f32::from(parent_bounds.origin.y),
            width: f32::from(parent_bounds.size.width),
            height: f32::from(parent_bounds.size.height),
        };
        let saved = self.state.settings.dialog_positions.get(persistence_key);
        let (target_rect, matched_idx) = resolve_dialog_window_bounds(
            saved,
            &display_areas,
            Some(parent_rect),
            (width_px, height_px),
        );
        let display_id = matched_idx.and_then(|i| display_ids.get(i).copied());
        let bounds = Bounds::new(
            point(px(target_rect.x), px(target_rect.y)),
            size(px(target_rect.width), px(target_rect.height)),
        );
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id,
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            is_movable: true,
            is_resizable: resizable,
            is_minimizable: false,
            window_min_size: resizable.then_some(dialog_min_size(
                (width_px, height_px),
                (target_rect.width, target_rect.height),
            )),
            ..Default::default()
        }
    }

    /// Mounts or activates the independent modeless edition action window without closing any
    /// modal dialog.
    pub(crate) fn mount_modeless_edition_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .state
            .chrome
            .feature_visibility
            .is_dialog_visible(ActiveDialog::EditionAction)
        {
            return;
        }
        self.dismiss_keyboard_chrome_mode(window, cx);
        self.classic_menu.clear_popup();
        self.state.chrome.ribbon_flyout_tab = None;
        self.mini_toolbar.dismiss();
        self.pending_mini_toolbar_show = false;

        let title = self
            .dialog_host
            .modeless_edition_action
            .action
            .as_ref()
            .map_or_else(|| "Edition Action".to_owned(), |a| a.label.clone());
        let options = self.build_dialog_window_options(
            title,
            (
                edition_action_dialog::EDITION_ACTION_DIALOG_WIDTH_PX,
                edition_action_dialog::EDITION_ACTION_DIALOG_HEIGHT_PX,
            ),
            MODELESS_EDITION_PERSISTENCE_KEY,
            false,
            window,
            cx,
        );
        let weak = cx.entity().downgrade();
        if let Some(existing) = self.dialog_host.modeless_edition_window_handle {
            cx.defer(move |app| {
                let _ = weak.update(app, |view, _| {
                    #[cfg(target_os = "windows")]
                    view.alt_tracker.ignore_synthetic_alt();
                    view.keytips.reset();
                    view.classic_menu.clear_popup();
                });
                if existing
                    .update(app, |_, win, _| win.activate_window())
                    .is_err()
                {
                    let maybe_gen = weak
                        .update(app, |view, _| {
                            if view.dialog_host.modeless_edition_window_handle == Some(existing) {
                                view.dialog_host.modeless_edition_window_handle = None;
                            }
                            view.dialog_host
                                .should_mount_modeless_edition()
                                .then(|| view.dialog_host.begin_modeless_edition_mount())
                        })
                        .ok()
                        .flatten();
                    if let Some(mount_gen) = maybe_gen {
                        open_deferred_modeless_edition_window(weak, mount_gen, options, app);
                    }
                }
            });
            cx.notify();
            return;
        }
        if !self.dialog_host.should_mount_modeless_edition() {
            cx.notify();
            return;
        }
        let mount_gen = self.dialog_host.begin_modeless_edition_mount();
        cx.defer(move |app| {
            open_deferred_modeless_edition_window(weak, mount_gen, options, app);
        });
        cx.notify();
    }

    pub(crate) fn drain_dialog_gpu_drops(&mut self, window: &mut Window) {
        for img in self.dialog_host.take_pending_gpu_drops() {
            let _ = window.drop_image(img);
        }
    }

    pub(crate) fn sync_active_dialog_to_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drain_dialog_gpu_drops(window);
        let target = self.state.chrome.active_dialog;
        let mounted = self.dialog_host.mounted_dialog;
        if target == ActiveDialog::None {
            let had_open_window =
                mounted != ActiveDialog::None || self.dialog_host.dialog_window_handle.is_some();
            if had_open_window || self.dialog_host.pending_dialog_mount.is_some() {
                self.dialog_host.release_print_preview();
                self.dialog_host.release_smartart_preview();
                self.dialog_host.release_equation_preview();
                self.dialog_host.release_barcode_preview();
                self.dialog_host.release_convert_master_previews();
                self.dialog_host.edition_action.forget_thumbnails();
                persist_and_close_dialog_window(self, window, cx);
                if had_open_window {
                    focus_after_modal_dialog_close(self, window, cx);
                }
            }
        } else if self.dialog_host.should_mount_dialog(target) {
            self.mount_active_dialog(target, window, cx);
        }
    }

    pub(crate) fn open_color_picker_dialog(
        &mut self,
        target: color_picker::ColorPickerTarget,
        initial_color: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialog_host.color_picker = color_picker::ColorPickerDialogState::from_optional_color(
            target,
            initial_color.as_deref(),
        );
        self.state.chrome.active_dialog = ActiveDialog::ColorPicker;
        self.sync_active_dialog_to_window(window, cx);
        cx.notify();
    }

    pub(crate) fn refresh_smartart_dialog_preview(&mut self) {
        let dark = self.state.session.dark_canvas();
        let pkg = self.state.session.package();
        let fonts = self.state.session.fonts();
        self.dialog_host.smart_art.refresh_preview_image(
            pkg,
            fonts,
            dark,
            320,
            210,
            &mut self.dialog_host.pending_gpu_drops,
        );
    }

    pub(crate) fn refresh_barcode_dialog_preview(&mut self) {
        let dark = self.state.session.dark_canvas();
        let fonts = self.state.session.fonts();
        let cat = catalog(self.state.session.locale());
        self.dialog_host.barcode.refresh_preview_image(
            fonts,
            dark,
            220,
            200,
            cat,
            &mut self.dialog_host.pending_gpu_drops,
        );
    }

    pub(crate) fn refresh_equation_dialog_preview(&mut self) {
        let dark = self.state.session.dark_canvas();
        let pkg = self.state.session.package();
        let fonts = self.state.session.fonts();
        self.dialog_host.equation.refresh_preview_image(
            pkg,
            fonts,
            dark,
            680,
            108,
            &mut self.dialog_host.pending_gpu_drops,
        );
    }

    pub(crate) fn refresh_print_dialog_preview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = window;
        self.refresh_print_dialog_preview_cx(cx);
    }

    pub(crate) fn refresh_print_dialog_preview_cx(&mut self, cx: &mut Context<Self>) {
        let cat = catalog(self.state.session.locale());
        self.dialog_host.print.rebuild_plan_and_imposed(cat);
        if self.dialog_host.print.imposed_pages.is_empty() {
            self.dialog_host.release_print_preview();
            cx.notify();
            return;
        }
        self.schedule_print_preview_render_cx(cx);
    }

    pub(crate) fn schedule_print_preview_render(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.schedule_print_preview_render_cx(cx);
    }

    pub(crate) fn schedule_print_preview_render_cx(&mut self, cx: &mut Context<Self>) {
        self.dialog_host.print.preview_generation += 1;
        let preview_gen = self.dialog_host.print.preview_generation;
        let sheet = self
            .dialog_host
            .print
            .imposed_pages
            .get(self.dialog_host.print.preview_sheet_index)
            .cloned();
        let fonts = Arc::clone(self.state.session.fonts_arc());
        self.dialog_host.print.is_rendering_preview = sheet.is_some();
        cx.notify();

        let Some(sheet_page) = sheet else {
            self.dialog_host.release_print_preview();
            return;
        };
        cx.spawn(async move |weak, cx| {
            let rendered = cx
                .background_executor()
                .spawn(
                    async move { print_dialog::rasterize_print_preview_sheet(&sheet_page, &fonts) },
                )
                .await;
            let _ = weak.update(cx, |view, cx| {
                let active = view.state.chrome.active_dialog;
                if view
                    .dialog_host
                    .apply_print_preview_result(active, preview_gen, rendered)
                {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn trigger_async_printer_discovery(&mut self, cx: &mut Context<Self>) {
        self.dialog_host.print.printer_discovery_generation = self
            .dialog_host
            .print
            .printer_discovery_generation
            .wrapping_add(1);
        let discovery_gen = self.dialog_host.print.printer_discovery_generation;
        self.dialog_host.print.is_discovering_printers = true;

        cx.spawn(async move |weak, cx| {
            let discovered = cx
                .background_executor()
                .spawn(async move {
                    use rocx_print::PrinterDiscoveryProvider as _;
                    rocx_print::OsPrinterDiscovery.discover_printers()
                })
                .await;
            let _ = weak.update(cx, |view, cx| {
                if view.state.chrome.active_dialog != ActiveDialog::Print {
                    return;
                }
                let prev_color = view.dialog_host.print.color_mode;
                if view
                    .dialog_host
                    .print
                    .apply_discovered_printers(discovery_gen, discovered)
                {
                    if view.dialog_host.print.color_mode != prev_color {
                        view.refresh_print_dialog_preview_cx(cx);
                    } else {
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn trigger_async_print_submit(&mut self, cx: &mut Context<Self>) {
        let cat = catalog(self.state.session.locale());
        if let Err(err) =
            print_dialog::PrintDialogState::check_print_sandbox(self.state.session.sandbox())
        {
            self.dialog_host.print.validation_error = Some(err);
            cx.notify();
            return;
        }
        let cfg = match self.dialog_host.print.build_pipeline_config(cat) {
            Ok(c) => c,
            Err(err) => {
                self.dialog_host.print.validation_error = Some(err);
                cx.notify();
                return;
            }
        };
        let pages = self.dialog_host.print.source_pages.clone();
        if pages.is_empty() {
            return;
        }
        let comments = self.dialog_host.print.printable_comments.clone();
        let fonts = Arc::clone(self.state.session.fonts_arc());
        let job_title = print_dialog::title_stem_from_path(
            self.state.session.lifecycle().source_path.as_deref(),
            cat,
        );
        self.dialog_host.print.is_printing = true;
        self.dialog_host.print.validation_error = None;
        self.dialog_host.print.status_message = Some(cat.translate("toolbar.printPreparing"));
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    print_dialog::execute_print_submission_with_comments_sync(
                        &pages, &comments, &fonts, &cfg, &job_title,
                    )
                })
                .await;
            let _ = weak.update(cx, |view, cx| {
                let c = catalog(view.state.session.locale());
                view.dialog_host.print.is_printing = false;
                match result {
                    Ok(path_str) => {
                        view.dialog_host.print.status_message =
                            Some(fmt_key(c, "print.submitted", &[("path", &path_str)]));
                    }
                    Err(err) => {
                        view.dialog_host.print.validation_error = Some(fmt_key(
                            c,
                            "toolbar.printFailedMessage",
                            &[("message", &err)],
                        ));
                        view.dialog_host.print.status_message = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
pub(super) fn modal_body_max_height_px(viewport_height_px: f32) -> f32 {
    (viewport_height_px - 220.0).max(160.0)
}

fn dialog_min_size(
    requested: (f32, f32),
    available: (f32, f32),
) -> gpui_kit::Size<gpui_kit::Pixels> {
    size(
        px(requested.0.min(available.0).min(520.0)),
        px(requested.1.min(available.1).min(400.0)),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dialog_minimum_fits_small_work_area() {
        assert_eq!(
            dialog_min_size((1024.0, 720.0), (480.0, 340.0)),
            size(px(480.0), px(340.0))
        );
        assert_eq!(
            dialog_min_size((380.0, 280.0), (480.0, 340.0)),
            size(px(380.0), px(280.0))
        );
    }
}
