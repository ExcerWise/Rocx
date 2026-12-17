use super::*;

impl DocumentCanvasView {
    pub(super) fn render_table_handle_overlays(
        &self,
        frame: &CanvasRenderFrame,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if frame.table_handles.is_empty() {
            return Vec::new();
        }
        let locale = self
            .workspace
            .upgrade()
            .map_or(Locale::En, |ws| ws.read(cx).state.session.locale());
        let cat = catalog(locale);
        let z = frame.geometry.zoom.max(0.1);
        let is_dragging_table = matches!(
            self.pointer_drag,
            Some(CanvasPointerDrag::TableResize { .. })
        );
        let mut out = Vec::new();
        for handles in &frame.table_handles {
            if !frame.visible_pages.contains(&handles.page_index) {
                continue;
            }
            let Some(page) = frame.geometry.page_screen_rect(handles.page_index) else {
                continue;
            };
            if (page.visible_y_max_pt - page.visible_y_min_pt) * z < TABLE_GRIP_SIZE_PX {
                continue;
            }
            let show_grip = Some((handles.page_index, handles.table_id)) == self.hovered_table
                || Some(handles.table_id) == frame.active_table_id;
            if show_grip {
                out.push(self.render_table_select_all_grip(frame, handles, page, cat, cx));
            }
        }
        if !is_dragging_table
            && let Some((page_idx, inserter_kind)) = self.hovered_table_inserter
            && let Some(pill) =
                hovered_pill_for_table_handle(&frame.table_handles, page_idx, inserter_kind)
            && frame.visible_pages.contains(&page_idx)
            && let Some(handles) = frame
                .table_handles
                .iter()
                .find(|h| h.page_index == page_idx && h.table_id == inserter_kind.table_id())
        {
            out.push(self.render_table_inserter_pill(frame, handles, inserter_kind, pill, cat, cx));
        }
        out
    }

    pub(super) fn render_table_select_all_grip(
        &self,
        frame: &CanvasRenderFrame,
        handles: &TableOverlayHandles,
        page: &PageViewportRect,
        cat: &Catalog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let z = frame.geometry.zoom.max(0.1);
        let left_px = (page.screen_x_px + handles.select_all_rect_pt.x0 * z) as f32;
        let top_px =
            (page.screen_y_px + (handles.select_all_rect_pt.y0 - page.visible_y_min_pt) * z) as f32;
        let id_str = if self.pane == SplitPaneFocus::Bottom {
            format!(
                "table-grip-{}-p{}-bottom",
                handles.table_id.0, handles.page_index
            )
        } else {
            format!("table-grip-{}-p{}", handles.table_id.0, handles.page_index)
        };
        let handles_click = handles.clone();
        let help_reg = self
            .workspace
            .upgrade()
            .and_then(|ws| ws.read(cx).help_registry_if_active());
        let grip_tip: SharedString = cat.translate("desktop.selectAll").into();
        h_flex()
            .id(SharedString::from(id_str))
            .absolute()
            .left(px(left_px))
            .top(px(top_px))
            .w(px(TABLE_GRIP_SIZE_PX as f32))
            .h(px(TABLE_GRIP_SIZE_PX as f32))
            .items_center()
            .justify_center()
            .rounded(px(3.0))
            .border_1()
            .border_color(frame.tokens.drawing_outline)
            .bg(frame.tokens.ruler_bg)
            .cursor(CursorStyle::PointingHand)
            .tooltip({
                let tip = grip_tip.clone();
                move |window, cx| Tooltip::new(tip.clone()).build(window, cx)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.activate_table_select_all(&handles_click, window, cx);
                }),
            )
            .child(
                lucide_15_icon(IconName::Grip)
                    .size(px(11.0))
                    .text_color(frame.tokens.drawing_outline),
            )
            .when_some(help_reg, |el, reg| {
                el.child(
                    canvas(
                        move |bounds, _, _| {
                            reg.record(
                                bounds,
                                HelpTarget::Workspace(WorkspaceHelpRegion::TableHandles),
                                HELP_PRIORITY_OVERLAY,
                                grip_tip.clone(),
                            );
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_table_inserter_pill(
        &self,
        frame: &CanvasRenderFrame,
        handles: &TableOverlayHandles,
        kind: TableHandleKind,
        pill: crate::ui::table_handles::TableInserterPill,
        cat: &Catalog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(page) = frame.geometry.page_screen_rect(handles.page_index) else {
            return div().into_any_element();
        };
        let z = frame.geometry.zoom.max(0.1);
        let left_px = (page.screen_x_px + pill.rect_pt.x0 * z) as f32;
        let top_px = (page.screen_y_px + (pill.rect_pt.y0 - page.visible_y_min_pt) * z) as f32;
        let (tip_key, suffix) = match kind {
            TableHandleKind::InsertRow { row_index, .. } => {
                ("table.addRowHandle", format!("r{row_index}"))
            }
            TableHandleKind::InsertColumn { col_index, .. } => {
                ("table.addColumnHandle", format!("c{col_index}"))
            }
            _ => ("table.addRowHandle", "other".to_owned()),
        };
        let id_str = if self.pane == SplitPaneFocus::Bottom {
            format!(
                "table-add-{}-{}-p{}-bottom",
                handles.table_id.0, suffix, handles.page_index
            )
        } else {
            format!(
                "table-add-{}-{}-p{}",
                handles.table_id.0, suffix, handles.page_index
            )
        };
        let handles_click = handles.clone();
        let help_reg = self
            .workspace
            .upgrade()
            .and_then(|ws| ws.read(cx).help_registry_if_active());
        let pill_tip: SharedString = cat.translate(tip_key).into();
        h_flex()
            .id(SharedString::from(id_str))
            .absolute()
            .left(px(left_px))
            .top(px(top_px))
            .w(px(TABLE_INSERTER_SIZE_PX as f32))
            .h(px(TABLE_INSERTER_SIZE_PX as f32))
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(frame.tokens.drawing_outline)
            .bg(frame.tokens.ruler_bg)
            .cursor(CursorStyle::PointingHand)
            .tooltip({
                let tip = pill_tip.clone();
                move |window, cx| Tooltip::new(tip.clone()).build(window, cx)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.activate_table_insert(&handles_click, kind, window, cx);
                }),
            )
            .child(
                lucide_15_icon(IconName::Plus)
                    .size(px(10.0))
                    .text_color(frame.tokens.drawing_outline),
            )
            .when_some(help_reg, |el, reg| {
                el.child(
                    canvas(
                        move |bounds, _, _| {
                            reg.record(
                                bounds,
                                HelpTarget::Workspace(WorkspaceHelpRegion::TableHandles),
                                HELP_PRIORITY_OVERLAY,
                                pill_tip.clone(),
                            );
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
            })
            .into_any_element()
    }

    pub(super) fn dispatch_hf_pill_action(
        &mut self,
        action: HeaderFooterPillAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_split_pane(cx);
        window.focus(&self.focus_handle, cx);
        let ok = self
            .workspace
            .update(cx, |ws, ws_cx| {
                if is_canvas_read_only(&ws.state.session) {
                    return false;
                }
                let changed = execute_header_footer_pill_action(&mut ws.state.session, action);
                if changed {
                    ws.state.sync_chrome_from_session();
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                }
                changed
            })
            .unwrap_or(false);
        if ok {
            self.hovered_hf_target = None;
            self.notify_ime_and_selection(window, cx);
            cx.notify();
        }
    }

    pub(super) fn render_header_footer_pill_overlays(
        &self,
        frame: &CanvasRenderFrame,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if frame.geometry.view_mode != DocumentViewMode::PrintLayout {
            return Vec::new();
        }
        let mut out = Vec::new();
        for overlay in &frame.header_footer_overlays {
            if !frame.visible_pages.contains(&overlay.page_index) {
                continue;
            }
            let Some(page) = frame.geometry.page_screen_rect(overlay.page_index) else {
                continue;
            };
            for pill in
                visible_header_footer_pills_for_page(frame, page, overlay, self.hovered_hf_target)
            {
                out.push(self.render_single_hf_pill(frame, page, pill, cx));
            }
        }
        out
    }

    pub(super) fn render_single_hf_pill(
        &self,
        frame: &CanvasRenderFrame,
        page: &PageViewportRect,
        pill: &HeaderFooterPill,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let z = frame.geometry.zoom.max(0.1);
        let left_px = (page.screen_x_px + pill.pill_rect_pt.x0 * z) as f32;
        let top_px = (page.screen_y_px + (pill.pill_rect_pt.y0 - page.visible_y_min_pt) * z) as f32;
        let kind_tag = match pill.kind {
            HeaderFooterKind::Header => "hdr",
            HeaderFooterKind::Footer => "ftr",
        };
        let pane_tag = if self.pane == SplitPaneFocus::Bottom {
            "-bottom"
        } else {
            ""
        };
        let pill_id = format!("hf-pill-{kind_tag}-p{}{pane_tag}", page.page_index);
        let pill_bg = rgb(0x0025_63EB);
        let pill_fg = rgb(0x00FF_FFFF);
        let primary_action = pill.primary_action.clone();
        let mut row = h_flex()
            .id(SharedString::from(pill_id))
            .absolute()
            .left(px(left_px))
            .top(px(top_px))
            .h(px(20.0))
            .px_2()
            .gap_1p5()
            .items_center()
            .rounded_full()
            .bg(pill_bg)
            .text_color(pill_fg)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .shadow_sm()
            .cursor(CursorStyle::PointingHand)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.dispatch_hf_pill_action(primary_action.clone(), window, cx);
                }),
            )
            .child(pill.label.clone());

        if pill.has_own_part {
            let rem_action = HeaderFooterPillAction::Remove {
                kind: pill.kind,
                hf_type: pill.hf_type,
                section_index: pill.section_index,
            };
            let rem_id = format!("hf-pill-rem-{kind_tag}-p{}{pane_tag}", page.page_index);
            row = row.child(
                div()
                    .id(SharedString::from(rem_id))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |view, _, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            view.dispatch_hf_pill_action(rem_action.clone(), window, cx);
                        }),
                    )
                    .child(
                        lucide_15_icon(IconName::Trash)
                            .size(px(11.0))
                            .text_color(pill_fg),
                    ),
            );
        }
        if pill.is_active {
            let close_id = format!("hf-pill-close-{kind_tag}-p{}{pane_tag}", page.page_index);
            row = row.child(
                div()
                    .id(SharedString::from(close_id))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |view, _, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            view.dispatch_hf_pill_action(HeaderFooterPillAction::Close, window, cx);
                        }),
                    )
                    .child(
                        lucide_15_icon(IconName::X)
                            .size(px(11.0))
                            .text_color(pill_fg),
                    ),
            );
        }
        row.into_any_element()
    }
}
