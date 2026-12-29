//! Scrollable all-pages thumbnail grid with bounded lazy batch loading and LRU eviction.
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    ImageSource, RenderImage, ScrollStrategy, StyledImage as _, UniformListScrollHandle, img,
    uniform_list,
};
use rocx_app_core::edition::EditionThumbnailSource;

use super::*;

const THUMB_GRID_COLUMNS: usize = 5;
const THUMB_ROW_HEIGHT_PX: f32 = 152.0;
const THUMB_SINGLE_ROW_VIEWPORT_HEIGHT_PX: f32 = 168.0;
const THUMB_MULTI_ROW_VIEWPORT_HEIGHT_PX: f32 = 268.0;
const MAX_CACHED_TILES: usize = 60;
const INITIAL_DEBOUNCE_MS: u64 = 160;
const SCROLL_DEBOUNCE_MS: u64 = 30;
const LOOKAHEAD_ROWS: usize = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct State {
    pub(super) retired: Vec<Arc<RenderImage>>,
    source: &'static str,
    total: usize,
    batch_size: usize,
    tiles: BTreeMap<usize, Option<Arc<RenderImage>>>,
    lru: VecDeque<usize>,
    request: Option<(usize, Arc<()>)>,
    error: Option<String>,
}

impl State {
    pub(super) fn has_retired(&self) -> bool {
        !self.retired.is_empty()
    }

    pub(super) fn invalidated_by(&self, field: &str) -> bool {
        field == self.source || field == "operation"
    }

    pub(super) fn clear(&mut self) {
        let mut retired = std::mem::take(&mut self.retired);
        retired.extend(self.tiles.values().flatten().cloned());
        *self = Self {
            retired,
            ..Default::default()
        };
    }

    fn clear_tiles_only(&mut self) {
        self.retired.extend(self.tiles.values().flatten().cloned());
        self.tiles.clear();
        self.lru.clear();
    }

    fn reset(&mut self, window: &mut Window) {
        for tile in self
            .tiles
            .values()
            .flatten()
            .cloned()
            .chain(self.retired.drain(..))
        {
            let _ = window.drop_image(tile);
        }
        *self = Self::default();
    }

    fn touch_lru(&mut self, page: usize) {
        if let Some(pos) = self.lru.iter().position(|&p| p == page) {
            self.lru.remove(pos);
        }
        self.lru.push_back(page);
    }

    fn insert_batch(
        &mut self,
        offset: usize,
        batch: Vec<Option<Arc<RenderImage>>>,
        keep_pages: Range<usize>,
    ) {
        for (i, tile) in batch.into_iter().enumerate() {
            let page = offset + i;
            if let Some(Some(old)) = self.tiles.insert(page, tile) {
                self.retired.push(old);
            }
            self.touch_lru(page);
        }
        while self.tiles.len() > MAX_CACHED_TILES {
            let Some(evict_pos) = self.lru.iter().position(|p| !keep_pages.contains(p)) else {
                break;
            };
            if let Some(page) = self.lru.remove(evict_pos)
                && let Some(Some(old)) = self.tiles.remove(&page)
            {
                self.retired.push(old);
            }
        }
    }

    fn next_missing_offset(
        &self,
        visible_rows: Range<usize>,
        lookahead_rows: usize,
    ) -> Option<usize> {
        if self.total == 0 {
            return None;
        }
        let start = visible_rows
            .start
            .saturating_mul(THUMB_GRID_COLUMNS)
            .min(self.total);
        let end = visible_rows
            .end
            .saturating_add(lookahead_rows)
            .saturating_mul(THUMB_GRID_COLUMNS)
            .min(self.total);
        (start..end).find(|page| !self.tiles.contains_key(page))
    }

    fn should_schedule_offset(
        in_flight: Option<usize>,
        batch_size: usize,
        window_pages: Range<usize>,
    ) -> bool {
        let Some(req_start) = in_flight else {
            return true;
        };
        let req_end = req_start.saturating_add(batch_size.max(1));
        req_end <= window_pages.start || req_start >= window_pages.end
    }

    fn grid_viewport_height_px(total_pages: usize) -> f32 {
        if total_pages.div_ceil(THUMB_GRID_COLUMNS) <= 1 {
            THUMB_SINGLE_ROW_VIEWPORT_HEIGHT_PX
        } else {
            THUMB_MULTI_ROW_VIEWPORT_HEIGHT_PX
        }
    }
}

struct ScheduleArgs {
    offset: usize,
    debounce_ms: u64,
    keep_pages: Range<usize>,
    slot: EditionActionSlot,
}

fn schedule(
    st: &EditionActionDialogState,
    job: EditionThumbnailSource,
    args: ScheduleArgs,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) {
    let source = job.source;
    let path = st.values.get(source).cloned();
    let mode = st.values.get("operation").cloned();
    let action = st.action.as_ref().map(|a| a.id.clone());
    let slot = args.slot;
    let offset = args.offset;
    let debounce_ms = args.debounce_ms;
    let keep_pages = args.keep_pages;
    cx.spawn(async move |cx| {
        let Ok(Some(token)) = weak.update(cx, |view, _| {
            if slot == EditionActionSlot::Modal
                && view.state.chrome.active_dialog != crate::state::ActiveDialog::EditionAction
            {
                return None;
            }
            let st = view.dialog_host.edition_action_state_mut(slot);
            if st.values.get("operation") != mode.as_ref()
                || st.values.get(source) != path.as_ref()
                || st.action.as_ref().map(|a| &a.id) != action.as_ref()
                || st.thumbnails.error.is_some()
                || (st.thumbnails.total > 0 && offset >= st.thumbnails.total)
            {
                return None;
            }
            st.thumbnails.source = source;
            let token = Arc::new(());
            st.thumbnails.request = Some((offset, token.clone()));
            Some(Arc::downgrade(&token))
        }) else {
            return;
        };
        let bg = cx.background_executor().clone();
        bg.timer(std::time::Duration::from_millis(debounce_ms))
            .await;
        if token.strong_count() == 0 {
            return;
        }
        let check = token.clone();
        let result = bg.spawn(async move { (job.load)(offset, check) }).await;
        let _ = weak.update(cx, |view, cx| {
            let st = view.dialog_host.edition_action_state_mut(slot);
            if !st
                .thumbnails
                .request
                .as_ref()
                .is_some_and(|(_, r)| Arc::downgrade(r).ptr_eq(&token))
            {
                return;
            }
            st.thumbnails.request = None;
            match result {
                Err(err) => st.thumbnails.error = Some(err),
                Ok(batch) => {
                    if batch.tiles.is_empty() {
                        st.thumbnails.error = Some("Unable to load page previews.".into());
                        cx.notify();
                        return;
                    }
                    let old = st
                        .values
                        .insert("thumbnail_revision".into(), batch.revision.clone());
                    if old.is_some_and(|v| v != batch.revision) {
                        st.thumbnails.clear_tiles_only();
                        st.clear_results();
                    }
                    st.thumbnails.total = batch.total;
                    st.thumbnails.batch_size = st.thumbnails.batch_size.max(batch.tiles.len());
                    let rendered = batch
                        .tiles
                        .into_iter()
                        .map(|tile| {
                            tile.and_then(|t| {
                                crate::tile_cache::rgba_tile_into_render_image(t).ok()
                            })
                        })
                        .collect();
                    st.thumbnails.insert_batch(offset, rendered, keep_pages);
                }
            }
            cx.notify();
        });
    })
    .detach();
}

fn range_after_click(mut pages: Vec<usize>, number: usize) -> String {
    if let Some(position) = pages.iter().position(|&n| n == number) {
        pages.remove(position);
    } else {
        pages.push(number);
    }
    let mut parts = Vec::new();
    let mut iter = pages.into_iter().peekable();
    while let Some(first) = iter.next() {
        let mut last = first;
        while iter.peek().is_some_and(|&n| last.checked_add(1) == Some(n)) {
            last += 1;
            iter.next();
        }
        parts.push(if last == first {
            first.to_string()
        } else {
            format!("{first}-{last}")
        });
    }
    parts.join(", ")
}

fn set_range(
    view: &mut AppWorkspaceView,
    slot: EditionActionSlot,
    range: &str,
    value: String,
    win: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let st = view.dialog_host.edition_action_state_mut(slot);
    st.set_value(range, value.clone());
    let key = st
        .text_slot_bindings()
        .into_iter()
        .find(|(_, id, _, _)| *id == range)
        .map(|t| t.0);
    if let Some(key) = key {
        view.dialog_host.set_input_text(key, &value, win, cx);
    }
    cx.notify();
}

struct TileCellCtx<'a> {
    number: usize,
    tile: Option<&'a Option<Arc<RenderImage>>>,
    pages: &'a Arc<Vec<usize>>,
    raw_is_empty: bool,
    range_field: &'static str,
    pages_label: &'a str,
    slot: EditionActionSlot,
    weak: &'a WeakEntity<AppWorkspaceView>,
}

fn render_tile_cell(cell: TileCellCtx<'_>, cx: &App) -> AnyElement {
    let number = cell.number;
    let chosen = cell.pages.contains(&number);
    let caption = if chosen {
        format!("✓ {number}")
    } else {
        number.to_string()
    };
    let selection = if cell.raw_is_empty {
        None
    } else {
        Some(Arc::clone(cell.pages))
    };
    let paper_placeholder = |text: &'static str| {
        div()
            .w(px(90.))
            .h(px(108.))
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element()
    };
    let picture = match cell.tile {
        Some(Some(image)) => img(ImageSource::Render(image.clone()))
            .w(px(90.))
            .h(px(108.))
            .object_fit(gpui_kit::ObjectFit::Contain)
            .into_any_element(),
        Some(None) => paper_placeholder("—"),
        None => paper_placeholder("…"),
    };
    let w = cell.weak.clone();
    let range_field = cell.range_field;
    let slot = cell.slot;
    let mut button = Button::new(SharedString::from(format!("tile-{number}")))
        .outline()
        .accessibility_label(format!("{} {caption}", cell.pages_label))
        .w(px(102.))
        .h(px(140.))
        .child(
            v_flex()
                .items_center()
                .gap_1()
                .child(picture)
                .child(caption),
        )
        .on_click(move |_, win, app| {
            let _ = w.update(app, |view, cx| {
                let value =
                    range_after_click(selection.as_deref().cloned().unwrap_or_default(), number);
                set_range(view, slot, range_field, value, win, cx)
            });
        });
    if chosen {
        button = button
            .border_color(cx.theme().primary)
            .bg(cx.theme().primary.opacity(0.10));
    }
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .justify_center()
        .child(button)
        .into_any_element()
}

fn schedule_visible_batch(
    view: &mut AppWorkspaceView,
    slot: EditionActionSlot,
    action_id: &str,
    visible_rows: Range<usize>,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) {
    let st = view.dialog_host.edition_action_state(slot);
    if st.action.as_ref().map(|a| a.id.as_str()) != Some(action_id)
        || st.thumbnails.error.is_some()
        || st.thumbnails.total == 0
    {
        return;
    }
    let Some(next_offset) = st
        .thumbnails
        .next_missing_offset(visible_rows.clone(), LOOKAHEAD_ROWS)
    else {
        return;
    };
    let total = st.thumbnails.total;
    let window_pages = visible_rows
        .start
        .saturating_mul(THUMB_GRID_COLUMNS)
        .min(total)
        ..visible_rows
            .end
            .saturating_add(LOOKAHEAD_ROWS)
            .saturating_mul(THUMB_GRID_COLUMNS)
            .min(total);
    let in_flight = st.thumbnails.request.as_ref().map(|(off, _)| *off);
    if !State::should_schedule_offset(in_flight, st.thumbnails.batch_size, window_pages.clone()) {
        return;
    }
    let Some(job) =
        view.state
            .edition_hooks
            .ui_action_thumbnails(&view.state.session, action_id, &st.values)
    else {
        return;
    };
    schedule(
        st,
        job,
        ScheduleArgs {
            offset: next_offset,
            debounce_ms: SCROLL_DEBOUNCE_MS,
            keep_pages: window_pages,
            slot,
        },
        weak.clone(),
        cx,
    );
}

struct ScrollGridArgs {
    action_id: String,
    range_field: &'static str,
    raw_is_empty: bool,
    pages: Arc<Vec<usize>>,
    pages_label: String,
    scroll_handle: UniformListScrollHandle,
    slot: EditionActionSlot,
}

fn render_scroll_grid(
    state: &State,
    args: ScrollGridArgs,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let ScrollGridArgs {
        action_id,
        range_field,
        raw_is_empty,
        pages,
        pages_label,
        scroll_handle,
        slot,
    } = args;
    let total = state.total;
    let row_count = total.div_ceil(THUMB_GRID_COLUMNS);
    let scrollable = row_count > 1;
    let viewport_h = State::grid_viewport_height_px(total);
    let tiles_snapshot = Arc::new(state.tiles.clone());
    let in_flight = state.request.as_ref().map(|(off, _)| *off);
    let batch_size = state.batch_size;
    let (list_id, scrollbar_id) = match slot {
        EditionActionSlot::Modal => ("edition-tiles-grid", "edition-tiles-scrollbar"),
        EditionActionSlot::Modeless => (
            "edition-tiles-grid-modeless",
            "edition-tiles-scrollbar-modeless",
        ),
    };
    let w_list = weak.clone();
    let list = uniform_list(list_id, row_count, move |range, _window, cx| {
        let win_start = range.start.saturating_mul(THUMB_GRID_COLUMNS).min(total);
        let win_end = range
            .end
            .saturating_add(LOOKAHEAD_ROWS)
            .saturating_mul(THUMB_GRID_COLUMNS)
            .min(total);
        let has_missing = (win_start..win_end).any(|page| !tiles_snapshot.contains_key(&page));
        if has_missing && State::should_schedule_offset(in_flight, batch_size, win_start..win_end) {
            let w_sched = w_list.clone();
            let aid = action_id.clone();
            let visible_rows = range.clone();
            cx.defer(move |app| {
                let w_inner = w_sched.clone();
                let _ = w_sched.update(app, |view, view_cx| {
                    schedule_visible_batch(view, slot, &aid, visible_rows, &w_inner, view_cx);
                });
            });
        }
        range
            .map(|row_idx| {
                let mut row = h_flex()
                    .flex_row_dir(cx)
                    .w_full()
                    .h(px(THUMB_ROW_HEIGHT_PX))
                    .pb_2()
                    .gap_2();
                for col in 0..THUMB_GRID_COLUMNS {
                    let page_idx = row_idx * THUMB_GRID_COLUMNS + col;
                    if page_idx >= total {
                        row = row.child(div().flex_1().min_w_0());
                        continue;
                    }
                    let cell = TileCellCtx {
                        number: page_idx + 1,
                        tile: tiles_snapshot.get(&page_idx),
                        pages: &pages,
                        raw_is_empty,
                        range_field,
                        pages_label: &pages_label,
                        slot,
                        weak: &w_list,
                    };
                    row = row.child(render_tile_cell(cell, cx));
                }
                row.into_any_element()
            })
            .collect::<Vec<_>>()
    })
    .size_full()
    .p_2()
    .when(scrollable, |l| l.pr(px(DIALOG_SCROLLBAR_GUTTER_PX)))
    .track_scroll(&scroll_handle);

    let mut frame = div()
        .relative()
        .w_full()
        .min_w_0()
        .h(px(viewport_h))
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary.opacity(0.25))
        .overflow_hidden()
        .child(list);
    if scrollable {
        frame = frame.child(
            div().absolute().inset_0().child(
                Scrollbar::new(&scroll_handle)
                    .id(scrollbar_id)
                    .axis(ScrollbarAxis::Vertical)
                    .mode(ScrollbarMode::Always)
                    .viewport_from_layout(),
            ),
        );
    }
    frame.into_any_element()
}

pub(super) fn render(
    ws: &AppWorkspaceView,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Option<AnyElement> {
    let st = ws.dialog_host.edition_action_state(slot);
    let action_id = st.action.as_ref()?.id.clone();
    let source =
        ws.state
            .edition_hooks
            .ui_action_thumbnails(&ws.state.session, &action_id, &st.values)?;
    let state = &st.thumbnails;
    let scroll_handle = ws.dialog_host.edition_thumbnail_scroll(slot).clone();
    if let Some(err) = &state.error {
        let w = weak.clone();
        return Some(
            h_flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(div().text_sm().child(err.clone()))
                .child(
                    Button::new("tiles-refresh")
                        .label(cat.translate("documentLibrary.refresh"))
                        .small()
                        .outline()
                        .on_click(move |_, win, app| {
                            let _ = w.update(app, |view, cx| {
                                view.dialog_host
                                    .edition_action_state_mut(slot)
                                    .thumbnails
                                    .reset(win);
                                view.dialog_host
                                    .edition_thumbnail_scroll(slot)
                                    .scroll_to_item(0, ScrollStrategy::Top);
                                cx.notify();
                            });
                        }),
                )
                .into_any_element(),
        );
    }
    if state.total == 0 {
        if state.request.is_none() {
            scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
            schedule(
                st,
                source,
                ScheduleArgs {
                    offset: 0,
                    debounce_ms: INITIAL_DEBOUNCE_MS,
                    keep_pages: 0..THUMB_GRID_COLUMNS * 2,
                    slot,
                },
                weak.clone(),
                cx,
            );
        }
        return Some(div().text_sm().child("…").into_any_element());
    }
    let range_field = source.range;
    let raw = st.values.get(range_field).map_or("", String::as_str);
    let total = state.total;
    let pages = Arc::new((source.parse)(raw, total).unwrap_or_default());
    let pages_label = cat.translate("dialogs.insertCitation.pages");
    let count = cat
        .translate("documentLibrary.selectedCount")
        .replace("{count}", &pages.len().to_string());
    let w = weak.clone();
    let controls = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .text_sm()
                .child(format!("{pages_label}: {total}  ·  {count}")),
        )
        .child(
            Button::new("tiles-all")
                .small()
                .outline()
                .label(cat.translate("dialogs.batchExport.selectAll"))
                .on_click(move |_, win, app| {
                    let _ = w.update(app, |view, cx| {
                        set_range(view, slot, range_field, format!("1-{total}"), win, cx)
                    });
                }),
        );
    let grid = render_scroll_grid(
        state,
        ScrollGridArgs {
            action_id,
            range_field,
            raw_is_empty: raw.trim().is_empty(),
            pages,
            pages_label,
            scroll_handle,
            slot,
        },
        weak,
        cx,
    );
    Some(
        v_flex()
            .gap_1p5()
            .w_full()
            .child(controls)
            .child(grid)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests;
