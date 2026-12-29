use super::*;

impl Focusable for DocumentCanvasView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DocumentCanvasView {
    pub(super) fn render_textbox_badge_overlays(
        &self,
        frame: &CanvasRenderFrame,
    ) -> Vec<AnyElement> {
        if frame.textbox_badges.is_empty()
            || matches!(
                frame.geometry.view_mode,
                DocumentViewMode::PrintPreview | DocumentViewMode::ReadMode
            )
        {
            return Vec::new();
        }
        let z = frame.geometry.zoom.max(0.1);
        let pane_tag = if self.pane == SplitPaneFocus::Bottom {
            "-bottom"
        } else {
            ""
        };
        let mut out = Vec::new();
        for &page_index in &frame.visible_pages {
            let Some(page) = frame.geometry.page_screen_rect(page_index) else {
                continue;
            };
            for badge in visible_textbox_badges_for_page(frame, page) {
                push_textbox_badge_elements(frame, page, &badge, pane_tag, z, &mut out);
            }
        }
        out
    }

    pub(super) fn render_inspector_highlight_overlays(
        &self,
        frame: &CanvasRenderFrame,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if frame.inspector_highlights.is_empty()
            || matches!(
                frame.geometry.view_mode,
                DocumentViewMode::PrintPreview | DocumentViewMode::ReadMode
            )
        {
            return Vec::new();
        }
        let z = frame.geometry.zoom.max(0.1);
        let pane_tag = if self.pane == SplitPaneFocus::Bottom {
            "-bottom"
        } else {
            ""
        };
        let mut out = Vec::new();
        for (idx, hl) in frame.inspector_highlights.iter().enumerate() {
            if !frame.visible_pages.contains(&hl.page_index) {
                continue;
            }
            let Some(page) = frame.geometry.page_screen_rect(hl.page_index) else {
                continue;
            };
            let Some(anchor) = hl.rects_pt.first() else {
                continue;
            };
            if anchor.y1 < page.visible_y_min_pt || anchor.y0 > page.visible_y_max_pt {
                continue;
            }
            let left_px = (page.screen_x_px + anchor.x0 * z) as f32;
            let right_px = (page.screen_x_px + anchor.x1 * z) as f32;
            let top_px = (page.screen_y_px + (anchor.y0 - page.visible_y_min_pt) * z) as f32;
            let bottom_px = (page.screen_y_px + (anchor.y1 - page.visible_y_min_pt) * z) as f32;
            let accent = match hl.tone.as_str() {
                "error" => rgb(0xDC2626),
                "warning" => rgb(0xD97706),
                "info" => rgb(0x2563EB),
                _ => rgb(0x64748B),
            };
            let tip = hl.tooltip.clone();
            let badge_id = SharedString::from(format!("inspector-hl-badge-{idx}{pane_tag}"));
            let badge = div()
                .id(badge_id)
                .absolute()
                .left(px((right_px - 6.0).max(left_px)))
                .top(px((top_px - 7.0).max(page.screen_y_px as f32)))
                .w(px(14.0))
                .h(px(14.0))
                .rounded_full()
                .bg(accent)
                .border_1()
                .border_color(rgb(0xFFFFFF))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(0xFFFFFF))
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .child("!")
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .into_any_element();
            out.push(badge);
            if hl.primary && !hl.tooltip.is_empty() {
                let page_right = (page.screen_x_px + page.screen_width_px) as f32;
                let callout_w = 320.0_f32.min((page.screen_width_px as f32 - 16.0).max(160.0));
                let callout_x = left_px
                    .max(page.screen_x_px as f32 + 8.0)
                    .min((page_right - callout_w - 8.0).max(page.screen_x_px as f32 + 8.0));
                let callout_y = if top_px - page.screen_y_px as f32 >= 56.0 {
                    top_px - 48.0
                } else {
                    bottom_px + 6.0
                };
                let dismiss_id =
                    SharedString::from(format!("inspector-hl-dismiss-{idx}{pane_tag}"));
                let callout_id =
                    SharedString::from(format!("inspector-hl-callout-{idx}{pane_tag}"));
                let callout = h_flex()
                    .id(callout_id)
                    .absolute()
                    .left(px(callout_x))
                    .top(px(callout_y))
                    .max_w(px(callout_w))
                    .gap_2()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(5.0))
                    .border_1()
                    .border_l_4()
                    .border_color(accent)
                    .bg(cx.theme().popover)
                    .shadow_md()
                    .items_start()
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(cx.theme().popover_foreground)
                            .child(hl.tooltip.clone()),
                    )
                    .child(
                        Button::new(dismiss_id)
                            .xsmall()
                            .ghost()
                            .label("×")
                            .on_click(cx.listener(|view, _, _, cx| {
                                cx.stop_propagation();
                                let _ = view.workspace.update(cx, |ws, ws_cx| {
                                    ws.clear_inspector_highlights();
                                    ws_cx.notify();
                                });
                                cx.notify();
                            })),
                    )
                    .into_any_element();
                out.push(callout);
            }
        }
        out
    }

    pub(super) fn select_comment_balloon(&mut self, comment_id: &str, cx: &mut Context<Self>) {
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            ws.select_comment_and_open_pane(comment_id, ws_cx);
        });
        cx.notify();
    }

    pub(super) fn render_comment_icon_overlays(
        &self,
        frame: &CanvasRenderFrame,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if frame.comment_icons.is_empty() {
            return Vec::new();
        }
        let locale = self
            .workspace
            .upgrade()
            .map_or(Locale::En, |ws| ws.read(cx).state.session.locale());
        let cat = catalog(locale);
        frame
            .comment_icons
            .iter()
            .map(|icon| self.render_single_comment_icon(icon, cat, cx))
            .collect()
    }

    pub(super) fn render_single_comment_icon(
        &self,
        icon: &CanvasCommentIcon,
        cat: &Catalog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent_rgba = author_markup_color(icon.color_index);
        let accent_u24 = rgba8_to_u24(accent_rgba);
        let author_label = if icon.author.trim().is_empty() {
            cat.translate("comments.unknown")
        } else {
            icon.author.clone()
        };
        let mut tip = if icon.preview_text.is_empty() {
            author_label
        } else {
            format!("{author_label}: {}", icon.preview_text)
        };
        if icon.reply_count > 0 {
            let reply_badge = cat
                .format(
                    "review.replyCount",
                    &[("count", &icon.reply_count.to_string())],
                )
                .unwrap_or_else(|_| icon.reply_count.to_string());
            tip.push_str(&format!(" ({reply_badge})"));
        }
        let cid_click = icon.comment_id.clone();
        let glyph = if icon.resolved {
            IconName::MessageSquareCheck
        } else {
            IconName::MessageSquare
        };
        let icon_id = if self.pane == SplitPaneFocus::Bottom {
            format!("comment-border-icon-{}-bottom", icon.comment_id)
        } else {
            format!("comment-border-icon-{}", icon.comment_id)
        };

        let mut marker = div()
            .id(SharedString::from(icon_id))
            .absolute()
            .left(px(icon.icon_x_px as f32))
            .top(px(icon.icon_y_px as f32))
            .w(px(icon.icon_size_px as f32))
            .h(px(icon.icon_size_px as f32))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .cursor(CursorStyle::PointingHand)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.select_comment_balloon(&cid_click, cx);
                }),
            );

        if icon.active {
            marker = marker
                .bg(rgb(accent_u24))
                .border_2()
                .border_color(rgb(accent_u24))
                .child(
                    lucide_15_icon(glyph)
                        .size(px(14.0))
                        .text_color(rgb(0xFFFFFF)),
                );
        } else {
            marker = marker
                .bg(cx.theme().popover)
                .border_1()
                .border_color(rgb(accent_u24))
                .hover(|s| s.bg(cx.theme().secondary))
                .when(icon.resolved, |d| d.opacity(0.7))
                .child(
                    lucide_15_icon(glyph)
                        .size(px(14.0))
                        .text_color(rgb(accent_u24)),
                );
        }
        marker.into_any_element()
    }

    pub(super) fn apply_ime_bridge_update(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: impl FnOnce(&mut rocx_commands::EditorSession) -> Result<bool, rocx_commands::CommandError>,
    ) {
        let changed = self
            .workspace
            .update(cx, |ws, ws_cx| {
                ws.mini_toolbar.on_typing();
                match op(&mut ws.state.session) {
                    Ok(true) => {
                        ws.invalidate_document_caches();
                        ws.ensure_caret_visible();
                        ws_cx.notify();
                        true
                    }
                    Ok(false) => false,
                    Err(err) => {
                        ws.state.chrome.set_status_banner(
                            crate::state::StatusBannerKind::Error,
                            err.to_string(),
                        );
                        ws_cx.notify();
                        false
                    }
                }
            })
            .unwrap_or(false);
        if changed {
            self.notify_ime_and_selection(window, cx);
            cx.notify();
        }
    }
}

impl EntityInputHandler for DocumentCanvasView {
    fn accepts_text_input(&self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ws) = self.workspace.upgrade() else {
            return false;
        };
        canvas_accepts_text_input(&ws.read(cx).state.session)
    }

    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let ws = self.workspace.upgrade()?;
        DocumentImeController::text_for_range(
            &ws.read(cx).state.session,
            range_utf16,
            adjusted_range,
        )
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let ws = self.workspace.upgrade()?;
        DocumentImeController::selected_text_range(&ws.read(cx).state.session)
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let ok = DocumentImeController::set_selected_text_range(
                    &mut ws.state.session,
                    range_utf16,
                );
                if ok {
                    ws_cx.notify();
                }
                ok
            })
            .unwrap_or(false);
        if changed {
            self.notify_ime_and_selection(window, cx);
            cx.notify();
        }
    }

    fn text_length_utf16(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        let ws = self.workspace.upgrade()?;
        DocumentImeController::text_length_utf16(&ws.read(cx).state.session)
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let ws = self.workspace.upgrade()?;
        DocumentImeController::marked_text_range(&ws.read(cx).state.session)
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_ime_bridge_update(window, cx, DocumentImeController::unmark_text);
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_read_only_workspace(cx) {
            return;
        }
        let handled = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let mut backend = ArboardClipboard;
                let mode = ws.state.settings.default_paste_mode.to_paste_mode();
                match paste_from_backend(&mut ws.state.session, mode, &mut backend) {
                    Ok(outcome) => {
                        if outcome.changed {
                            ws.invalidate_document_caches();
                            ws_cx.notify();
                        }
                        true
                    }
                    Err(NativeIoError::ClipboardUnavailable(_)) => false,
                    Err(err) => {
                        ws.state.chrome.set_status_banner(
                            crate::state::StatusBannerKind::Error,
                            err.to_string(),
                        );
                        ws_cx.notify();
                        true
                    }
                }
            })
            .unwrap_or(false);

        if handled {
            self.notify_ime_and_selection(window, cx);
            cx.notify();
            return;
        }
        if let Some(text) = item.text() {
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only_workspace(cx) {
            return;
        }
        self.apply_ime_bridge_update(window, cx, |session| {
            DocumentImeController::replace_text_in_range(session, range, text)
        });
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only_workspace(cx) {
            return;
        }
        self.apply_ime_bridge_update(window, cx, |session| {
            DocumentImeController::replace_and_mark_text_in_range(
                session,
                range_utf16,
                new_text,
                new_selected_range,
            )
        });
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let geom = self.frame.as_ref()?.geometry.clone();
        self.workspace
            .update(cx, |ws, _| {
                DocumentImeController::bounds_for_range(
                    &mut ws.state.session,
                    &geom,
                    range_utf16,
                    element_bounds,
                    (0.0, 0.0),
                )
            })
            .ok()
            .flatten()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let geom = self.frame.as_ref()?.geometry.clone();
        let origin = self.last_canvas_origin_px.get();
        let element_bounds = Bounds {
            origin: gpui_kit::point(px(origin.0 as f32), px(origin.1 as f32)),
            size: size(
                px(geom.total_width_px.max(1.0) as f32),
                px(geom.total_height_px.max(1.0) as f32),
            ),
        };
        self.workspace
            .update(cx, |ws, _| {
                DocumentImeController::character_index_for_point(
                    &mut ws.state.session,
                    &geom,
                    point,
                    element_bounds,
                    (0.0, 0.0),
                )
            })
            .ok()
            .flatten()
    }
}
