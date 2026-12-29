use super::*;

impl AppWorkspaceView {
    pub(super) fn resolve_split_pane_rulers(
        &self,
        split_mode: SplitViewMode,
        base_ruler: Option<RulerState>,
        layout: &DocumentLayout,
        primary_geom: &DocumentViewportGeometry,
        secondary_geom: Option<(&DocumentViewportGeometry, f64)>,
        scroll_args: (f64, f64, f64, usize),
    ) -> (usize, Option<RulerState>, usize, Option<RulerState>) {
        let (primary_scroll_y, primary_vp_h, sec_scroll_y, caret_page) = scroll_args;
        if !split_mode.is_side_by_side() {
            return (caret_page, base_ruler, caret_page, None);
        }
        let primary_page =
            resolve_pane_ruler_page_index(primary_geom, primary_scroll_y, primary_vp_h, caret_page);
        let primary_ruler = base_ruler
            .as_ref()
            .map(|r| r.for_page(layout, primary_page));
        let (sec_page, sec_ruler) = if let Some((sec_geom, sec_h)) = secondary_geom {
            let page = resolve_pane_ruler_page_index(sec_geom, sec_scroll_y, sec_h, caret_page);
            let ruler = base_ruler.as_ref().map(|r| r.for_page(layout, page));
            (page, ruler)
        } else {
            (caret_page, base_ruler)
        };
        (primary_page, primary_ruler, sec_page, sec_ruler)
    }

    pub(super) fn sync_secondary_split_frame(
        &mut self,
        sec: SplitSecondaryPaneSync,
        shared: &SharedPaneFrameInputs<'_>,
        cx: &mut Context<Self>,
    ) -> DocumentViewportGeometry {
        let (bot_visible, bot_tiles) = self.plan_pane_tiles(
            &sec.planner,
            &sec.scroll,
            (sec.vp_w, sec.vp_h, sec.zoom),
            sec.os_scale,
            cx,
        );
        let mut bot_frame = self.build_pane_canvas_frame(
            sec.geometry.clone(),
            bot_visible,
            bot_tiles,
            sec.drag_guide,
            shared,
        );
        bot_frame.active_page_index = sec.active_page_index;
        if !sec.is_preview {
            bot_frame.comment_icons =
                self.compute_comment_icons_for_geometry(shared.layout, &sec.geometry);
        }
        self.split_canvas_view
            .update(cx, |cv, _| cv.sync_frame(bot_frame));
        sec.geometry
    }

    pub(super) fn compute_comment_icons_for_geometry(
        &mut self,
        layout: &Arc<DocumentLayout>,
        geometry: &DocumentViewportGeometry,
    ) -> Vec<CanvasCommentIcon> {
        let _ = self
            .review_ui_cache
            .sync_with_layout(&self.state.session, Some(layout));
        let anchors: Vec<(usize, PageCommentAnchor)> = layout
            .pages
            .iter()
            .flat_map(|page| {
                page.comment_anchors
                    .iter()
                    .cloned()
                    .map(move |anchor| (page.page_index, anchor))
            })
            .collect();
        layout_page_border_comment_icons(
            &self.review_ui_cache.comment_threads,
            &anchors,
            geometry,
            self.state.session.markup_mode(),
            self.state.session.markup_filter(),
            self.state.session.active_comment_id(),
        )
    }

    pub(super) fn build_pane_canvas_frame(
        &self,
        geometry: DocumentViewportGeometry,
        visible_pages: Vec<usize>,
        tiles: Vec<PaintTileSlice>,
        ruler_drag_guide: Option<RulerDragGuide>,
        shared: &SharedPaneFrameInputs<'_>,
    ) -> CanvasRenderFrame {
        let band_by_page: BTreeMap<usize, (f64, f64)> = visible_pages
            .iter()
            .filter_map(|&idx| {
                geometry
                    .page_screen_rect(idx)
                    .map(|p| (idx, (p.visible_y_min_pt, p.visible_y_max_pt)))
            })
            .collect();
        let table_handles = if shared.suppress_table_handles {
            Vec::new()
        } else {
            extract_visible_table_handles(
                &self.state.session,
                shared.layout,
                &visible_pages,
                &band_by_page,
                geometry.zoom,
                shared.suppressed_crop_rect,
            )
        };
        let header_footer_overlays =
            collect_hf_overlays_for_pages(&self.state.session, shared.layout, &visible_pages);
        let textbox_badges = if shared.suppress_textbox_badges {
            Vec::new()
        } else {
            crate::ui::canvas_interaction::extract_visible_textbox_badges(
                shared.layout,
                &visible_pages,
                &band_by_page,
                geometry.zoom,
            )
        };
        CanvasRenderFrame {
            geometry,
            tiles,
            active_page_index: shared.active_page_index,
            visible_pages,
            selection_rects: shared.selection_rects.clone(),
            caret_rect: shared.caret_rect,
            ime_rects: shared.ime_rects.clone(),
            selected_drawing: shared.selected_drawing,
            selected_drawing_is_shape: shared.selected_drawing_is_shape,
            selected_drawing_is_embedded_object: shared.selected_drawing_is_embedded_object,
            selected_drawing_crop: shared.selected_drawing_crop,
            selected_drawing_rotation_deg: shared.selected_drawing_rotation_deg,
            selected_drawing_unrotated_rect: shared.selected_drawing_unrotated_rect,
            image_crop_mode: shared.image_crop_mode,
            redaction_area_draw_mode: shared.redaction_area_draw_mode,
            table_handles,
            active_table_id: shared.active_table_id,
            ruler_unit: shared.ruler_unit,
            ruler_drag_guide,
            comment_icons: shared.comment_icons.clone(),
            header_footer_overlays,
            textbox_badges,
            inspector_highlights: shared.inspector_highlights.clone(),
            tokens: shared.tokens,
            os_scale: shared.os_scale,
        }
    }

    pub(super) fn resolve_or_schedule_tiles(
        &mut self,
        scheduled: Vec<ScheduledTile>,
        preview_gen: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Vec<PaintTileSlice> {
        let miss_count = scheduled
            .iter()
            .filter(|tile| {
                if preview_gen.is_some() {
                    !self.preview_tile_cache.contains(&tile.key)
                } else {
                    !self.tile_cache.contains(&tile.key)
                }
            })
            .count();
        let allow_sync_fast_path = miss_count > 0 && miss_count <= 2;
        let sync_start = std::time::Instant::now();
        let sync_budget = std::time::Duration::from_millis(8);
        let fonts = self.state.session.fonts_arc().clone();
        let mut slices = Vec::with_capacity(scheduled.len());

        for tile in scheduled {
            let (image, is_exact) = if preview_gen.is_some() {
                self.preview_tile_cache.get_or_stale(&tile.key)
            } else {
                self.tile_cache.get_or_stale(&tile.key)
            };
            if is_exact && let Some(exact_img) = image {
                slices.push(PaintTileSlice {
                    scheduled: tile,
                    image: Some(exact_img),
                });
                continue;
            }
            let page_list = if preview_gen.is_some() {
                self.preview_paint_cache.page(tile.key.page_index)
            } else {
                self.paint_cache.page(tile.key.page_index)
            };
            let mut resolved_img = image;
            if let Some((page_list, _)) = page_list {
                if allow_sync_fast_path && sync_start.elapsed() < sync_budget {
                    let sync_res = if preview_gen.is_some() {
                        self.preview_tile_cache
                            .rasterize_sync_if_missing(&page_list, &tile, &fonts)
                    } else {
                        self.tile_cache
                            .rasterize_sync_if_missing(&page_list, &tile, &fonts)
                    };
                    if let Ok(fresh) = sync_res {
                        resolved_img = Some(fresh);
                    } else {
                        self.spawn_tile_rasterization(&tile, page_list, preview_gen, cx);
                    }
                } else {
                    self.spawn_tile_rasterization(&tile, page_list, preview_gen, cx);
                }
            }
            slices.push(PaintTileSlice {
                scheduled: tile,
                image: resolved_img,
            });
        }
        slices
    }

    pub(super) fn notify_tile_updated(
        &mut self,
        key: TileKey,
        img: Arc<gpui_kit::RenderImage>,
        cx: &mut Context<Self>,
    ) {
        let mut patched = self.canvas_view.update(cx, |cv, cv_cx| {
            if cv.update_tile_image(key, Arc::clone(&img)) {
                cv_cx.notify();
                true
            } else {
                false
            }
        });
        if is_split_view_rendered(&self.state.session) {
            patched |= self.split_canvas_view.update(cx, |cv, cv_cx| {
                if cv.update_tile_image(key, Arc::clone(&img)) {
                    cv_cx.notify();
                    true
                } else {
                    false
                }
            });
        }
        if !patched {
            cx.notify();
        }
    }

    pub(super) fn spawn_tile_rasterization(
        &mut self,
        scheduled: &ScheduledTile,
        page_list: Arc<rocx_paint_ir::PageDisplayList>,
        preview_gen: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let marked = if preview_gen.is_some() {
            self.preview_tile_cache.mark_in_flight(scheduled.key)
        } else {
            self.tile_cache.mark_in_flight(scheduled.key)
        };
        if !marked {
            return;
        }
        let key = scheduled.key;
        let req = scheduled.request;
        let fonts = self.state.session.fonts_arc().clone();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let rendered =
                        rasterize_page_tile(&page_list, &req, &FontRegistryGlyphProvider(&fonts))
                            .map_err(RenderOrTileError::Render)?;
                    let byte_size = rendered.pixels.len();
                    let img = rgba_tile_into_render_image(rendered)?;
                    Ok::<_, RenderOrTileError>((byte_size, img))
                })
                .await;

            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    let current_scale_milli = scale_key_milli(effective_raster_scale(
                        view.state.session.zoom(),
                        view.last_os_scale,
                    ));
                    if let Some(preview_id) = preview_gen {
                        let Ok((byte_size, img)) = result else {
                            view.preview_tile_cache.clear_in_flight(&key);
                            return;
                        };
                        if view.active_preview_generation() != Some(preview_id) {
                            view.preview_tile_cache.clear_in_flight(&key);
                            return;
                        }
                        if view.preview_tile_cache.accept_rasterized_tile_for_slot(
                            key,
                            byte_size,
                            Arc::clone(&img),
                            current_scale_milli,
                        ) {
                            view.notify_tile_updated(key, img, cx);
                        }
                        return;
                    }

                    let Ok((byte_size, img)) = result else {
                        view.tile_cache.clear_in_flight(&key);
                        return;
                    };
                    if view.tile_cache.accept_rasterized_tile_for_slot(
                        key,
                        byte_size,
                        Arc::clone(&img),
                        current_scale_milli,
                    ) {
                        view.notify_tile_updated(key, img, cx);
                    }
                });
            });
        })
        .detach();
    }
}
