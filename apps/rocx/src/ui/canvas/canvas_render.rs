use super::*;

impl DocumentCanvasView {
    pub(super) fn build_text_drop_caret_overlay(&self, cx: &App) -> Option<TextDropCaretOverlay> {
        let CanvasPointerDrag::TextMove(drag) = self.pointer_drag.as_ref()? else {
            return None;
        };
        if !drag.activated {
            return None;
        }
        let (target_pos, caret) = drag.target_caret.as_ref()?;
        let ws_ent = self.workspace.upgrade()?;
        let session = &ws_ent.read(cx).state.session;
        if is_text_move_self_drop(
            session,
            &drag.source_story,
            &drag.source_selection,
            target_pos,
            drag.copy_mode,
        ) {
            return None;
        }
        let key = if drag.copy_mode {
            "canvas.dragCopyTooltip"
        } else {
            "canvas.dragMoveTooltip"
        };
        let tooltip = SharedString::from(catalog(session.locale()).translate(key));
        Some(TextDropCaretOverlay {
            caret: *caret,
            pointer_window_pt_px: drag.current_window_pt_px,
            tooltip,
        })
    }
}

impl Render for DocumentCanvasView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_focus_subscriptions(window, cx);
        let is_bottom = self.pane == SplitPaneFocus::Bottom;
        let Some(frame) = self.frame.clone() else {
            return div()
                .id(if is_bottom {
                    "document-canvas-empty-bottom"
                } else {
                    "document-canvas-empty"
                })
                .size_full()
                .into_any_element();
        };

        let total_w = frame.geometry.total_width_px.max(1.0) as f32;
        let total_h = frame.geometry.total_height_px.max(1.0) as f32;
        let (drag_preview, rotation_preview) = match &self.pointer_drag {
            Some(CanvasPointerDrag::Drawing {
                page_index,
                handle: DrawingHandleKind::Rotate,
                unrotated_rect,
                base_rotation_deg,
                start_page_pt,
                raw_delta_pt,
                constrain_proportions,
                ..
            }) => {
                let current_pt = (
                    start_page_pt.0 + raw_delta_pt.0,
                    start_page_pt.1 + raw_delta_pt.1,
                );
                let angle_deg = preview_drawing_rotation_deg(
                    *unrotated_rect,
                    *base_rotation_deg,
                    *start_page_pt,
                    current_pt,
                    *constrain_proportions,
                );
                (
                    None,
                    Some(DrawingRotationPreview {
                        page_index: *page_index,
                        rect: *unrotated_rect,
                        angle_deg,
                        snapped_5_deg: *constrain_proportions,
                    }),
                )
            }
            Some(CanvasPointerDrag::Drawing {
                page_index,
                handle,
                unrotated_rect,
                base_rotation_deg,
                current_delta_pt,
                constrain_proportions,
                ..
            }) => {
                let preview = if handle.is_crop_handle() {
                    preview_crop_drag_rotated(
                        *unrotated_rect,
                        *base_rotation_deg,
                        *handle,
                        *current_delta_pt,
                        frame.selected_drawing_crop,
                    )
                } else {
                    preview_drawing_drag_rotated(
                        *unrotated_rect,
                        *base_rotation_deg,
                        *handle,
                        *current_delta_pt,
                        *constrain_proportions,
                    )
                };
                (Some((*page_index, preview)), None)
            }
            _ => (None, None),
        };
        let table_resize_preview = match &self.pointer_drag {
            Some(CanvasPointerDrag::TableResize {
                page_index,
                preview,
                ..
            }) => Some((*page_index, (**preview).clone())),
            _ => None,
        };
        let redaction_area_preview = match &self.pointer_drag {
            Some(CanvasPointerDrag::RedactionArea {
                page_index,
                start_page_pt,
                current_page_pt,
            }) => frame.geometry.page_screen_rect(*page_index).map(|page| {
                (
                    *page_index,
                    normalized_redaction_area_rect(
                        *start_page_pt,
                        *current_page_pt,
                        (page.width_pt, page.height_pt),
                    ),
                )
            }),
            _ => None,
        };
        let hovered_table_inserter = if table_resize_preview.is_none() {
            self.hovered_table_inserter
        } else {
            None
        };
        let text_drop_caret = self.build_text_drop_caret_overlay(cx);
        let menu_snapshot = Rc::clone(&self.context_menu_snapshot);
        let ws_menu = self.workspace.clone();
        let canvas_menu = cx.entity().downgrade();

        let comment_icon_overlays = self.render_comment_icon_overlays(&frame, cx);
        let table_overlays = self.render_table_handle_overlays(&frame, cx);
        let hf_pill_overlays = self.render_header_footer_pill_overlays(&frame, cx);
        let textbox_badge_overlays = self.render_textbox_badge_overlays(&frame);
        let inspector_highlight_overlays = self.render_inspector_highlight_overlays(&frame, cx);
        let form_picker_overlay = self.render_inline_form_picker_overlay(&frame, cx);
        let elem = DocumentCanvasElement {
            frame,
            pane: self.pane,
            overlay_extras: CanvasOverlayExtras {
                drawing_preview: drag_preview,
                drawing_rotation_preview: rotation_preview,
                table_resize_preview,
                hovered_table_inserter,
                hovered_hf_target: self.hovered_hf_target,
                text_drop_caret,
                redaction_area_preview,
            },
            caret_visible: self.caret_visible
                && self.focus_handle.is_focused(window)
                && !self.is_read_only_workspace(cx),
            focus_handle: self.focus_handle.clone(),
            canvas_entity: cx.entity(),
            workspace: self.workspace.clone(),
            last_canvas_origin_px: Rc::clone(&self.last_canvas_origin_px),
            cached_a11y: Rc::clone(&self.cached_a11y),
        };

        div()
            .id(if is_bottom {
                "document-canvas-surface-bottom"
            } else {
                "document-canvas-surface"
            })
            .relative()
            .role(Role::Document)
            .aria_label("Document workspace")
            .w(px(total_w))
            .h(px(total_h))
            .cursor(self.hover_cursor)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_left_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, event: &MouseUpEvent, window, cx| {
                    view.on_mouse_up(event, window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, event: &MouseUpEvent, window, cx| {
                    view.on_mouse_up(event, window, cx);
                }),
            )
            .context_menu(move |menu, window, cx| {
                let snap = menu_snapshot.borrow().clone();
                build_canvas_context_menu(
                    menu,
                    &snap,
                    ws_menu.clone(),
                    canvas_menu.clone(),
                    window,
                    cx,
                )
            })
            .child(elem)
            .children(comment_icon_overlays)
            .children(table_overlays)
            .children(hf_pill_overlays)
            .children(textbox_badge_overlays)
            .children(inspector_highlight_overlays)
            .children(form_picker_overlay)
            .into_any_element()
    }
}

#[derive(Debug, Clone)]
pub(super) struct TextDropCaretOverlay {
    pub(super) caret: CaretRect,
    pub(super) pointer_window_pt_px: (f64, f64),
    pub(super) tooltip: SharedString,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct DrawingRotationPreview {
    pub(super) page_index: usize,
    pub(super) rect: kurbo::Rect,
    pub(super) angle_deg: f64,
    pub(super) snapped_5_deg: bool,
}

#[derive(Debug, Clone)]
pub(super) struct CanvasOverlayExtras {
    pub(super) drawing_preview: Option<(usize, kurbo::Rect)>,
    pub(super) drawing_rotation_preview: Option<DrawingRotationPreview>,
    pub(super) table_resize_preview: Option<(usize, TableResizePreview)>,
    pub(super) hovered_table_inserter: Option<(usize, TableHandleKind)>,
    pub(super) hovered_hf_target: Option<(usize, HeaderFooterKind)>,
    pub(super) text_drop_caret: Option<TextDropCaretOverlay>,
    pub(super) redaction_area_preview: Option<(usize, kurbo::Rect)>,
}

pub(super) struct DocumentCanvasElement {
    pub(super) frame: CanvasRenderFrame,
    pub(super) pane: SplitPaneFocus,
    pub(super) overlay_extras: CanvasOverlayExtras,
    pub(super) caret_visible: bool,
    pub(super) focus_handle: FocusHandle,
    pub(super) canvas_entity: Entity<DocumentCanvasView>,
    pub(super) workspace: WeakEntity<AppWorkspaceView>,
    pub(super) last_canvas_origin_px: Rc<Cell<(f64, f64)>>,
    pub(super) cached_a11y: Rc<RefCell<Option<A11yCacheEntry>>>,
}

pub(super) struct DocumentCanvasPrepaint {
    pub(super) a11y_snapshot: A11yDocumentSnapshot,
}

impl IntoElement for DocumentCanvasElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for DocumentCanvasElement {
    type RequestLayoutState = ();
    type PrepaintState = DocumentCanvasPrepaint;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name(
            document_canvas_element_id(self.pane).into(),
        ))
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn a11y_role(&self) -> Option<Role> {
        Some(Role::TextInput)
    }

    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        node.set_label("Document editor surface");
        node.add_action(accesskit::Action::Focus);
    }

    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut Self::PrepaintState,
        builder: &mut A11ySubtreeBuilder,
    ) {
        emit_canvas_a11y_children(&prepaint.a11y_snapshot, self.frame.os_scale, builder);
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = gpui_kit::Style::default();
        style.size.width = px(self.frame.geometry.total_width_px.max(1.0) as f32).into();
        style.size.height = px(self.frame.geometry.total_height_px.max(1.0) as f32).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let origin = (
            f64::from(f32::from(bounds.origin.x)),
            f64::from(f32::from(bounds.origin.y)),
        );
        self.last_canvas_origin_px.set(origin);
        let a11y_snapshot = if window.is_a11y_active() {
            resolve_a11y_snapshot_cached(
                &self.cached_a11y,
                &self.workspace,
                &self.frame,
                origin,
                cx,
            )
        } else {
            A11yDocumentSnapshot::default()
        };
        DocumentCanvasPrepaint { a11y_snapshot }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.handle_input(
            &self.focus_handle,
            ElementInputHandler::new(bounds, self.canvas_entity.clone()),
            cx,
        );
        paint_canvas_sheets_and_tiles(&self.frame, bounds, window);
        paint_header_footer_dim_veils(&self.frame, bounds, window);
        paint_canvas_overlays(
            &self.frame,
            &self.overlay_extras,
            self.caret_visible,
            bounds,
            window,
            cx,
        );
        paint_canvas_page_borders(&self.frame, bounds, window);
    }
}
