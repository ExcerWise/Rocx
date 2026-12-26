//! One visible batch per dialog. A replaced request cannot update the new selection.
use gpui_kit::{ImageSource, RenderImage, StyledImage as _, img};
use rocx_app_core::edition::EditionThumbnailSource;
use std::sync::Arc;

use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct State {
    pub(super) retired: Vec<Arc<RenderImage>>,
    source: &'static str,
    offset: usize,
    total: usize,
    batch_size: usize,
    tiles: Vec<Option<Arc<RenderImage>>>,
    request: Option<Arc<()>>,
    error: Option<String>,
}

impl State {
    pub(super) fn invalidated_by(&self, field: &str) -> bool {
        field == self.source || field == "operation"
    }

    pub(super) fn clear(&mut self) {
        let mut retired = std::mem::take(&mut self.retired);
        retired.extend(self.tiles.drain(..).flatten());
        *self = Self {
            retired,
            ..Default::default()
        };
    }

    fn reset(&mut self, offset: usize, window: &mut Window) {
        for tile in self.tiles.drain(..).flatten().chain(self.retired.drain(..)) {
            let _ = window.drop_image(tile);
        }
        *self = Self {
            offset,
            batch_size: self.batch_size,
            ..Default::default()
        };
    }
}

fn schedule(
    st: &EditionActionDialogState,
    job: EditionThumbnailSource,
    slot: EditionActionSlot,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) {
    let source = job.source;
    let path = st.values.get(source).cloned();
    let mode = st.values.get("operation").cloned();
    let offset = st.thumbnails.offset;
    let action = st.action.as_ref().map(|a| a.id.clone());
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
                || st.thumbnails.offset != offset
                || st.thumbnails.request.is_some()
                || st.thumbnails.total != 0
                || st.thumbnails.error.is_some()
            {
                return None;
            }
            st.thumbnails.source = source;
            let token = Arc::new(());
            st.thumbnails.request = Some(token.clone());
            Some(Arc::downgrade(&token))
        }) else {
            return;
        };
        let bg = cx.background_executor().clone();
        bg.timer(std::time::Duration::from_millis(160)).await;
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
                .is_some_and(|r| Arc::downgrade(r).ptr_eq(&token))
            {
                return;
            }
            st.thumbnails.request = None;
            match result {
                Err(err) => st.thumbnails.error = Some(err),
                Ok(batch) => {
                    let old = st
                        .values
                        .insert("thumbnail_revision".into(), batch.revision.clone());
                    if old.is_some_and(|v| v != batch.revision) {
                        st.clear_results();
                    }
                    st.thumbnails.total = batch.total;
                    st.thumbnails.batch_size = st.thumbnails.batch_size.max(batch.tiles.len());
                    st.thumbnails.tiles = batch
                        .tiles
                        .into_iter()
                        .map(|tile| {
                            tile.and_then(|t| {
                                crate::tile_cache::rgba_tile_into_render_image(t).ok()
                            })
                        })
                        .collect();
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

pub(super) fn render(
    ws: &AppWorkspaceView,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Option<AnyElement> {
    let st = ws.dialog_host.edition_action_state(slot);
    let source = ws.state.edition_hooks.ui_action_thumbnails(
        &ws.state.session,
        &st.action.as_ref()?.id,
        &st.values,
    )?;
    let state = &st.thumbnails;
    let navigate = |id: &'static str, label: &str, offset: usize| {
        let w = weak.clone();
        Button::new(id)
            .label(cat.translate(label))
            .small()
            .outline()
            .on_click(move |_, win, app| {
                let _ = w.update(app, |view, cx| {
                    let st = view.dialog_host.edition_action_state_mut(slot);
                    st.thumbnails.reset(offset, win);
                    cx.notify();
                });
            })
    };
    let mut controls = h_flex().flex_wrap().gap_1().items_center();
    if let Some(err) = &state.error {
        return Some(
            controls
                .child(div().text_sm().child(err.clone()))
                .child(navigate("tiles-refresh", "documentLibrary.refresh", 0))
                .into_any_element(),
        );
    }
    if state.total == 0 {
        if state.request.is_none() {
            schedule(st, source, slot, weak.clone(), cx);
        }
        return Some(div().text_sm().child("…").into_any_element());
    }
    let range = source.range;
    let raw = st.values.get(range).map_or("", String::as_str);
    let total = state.total;
    let pages = Arc::new((source.parse)(raw, total).unwrap_or_default());
    let next = state.offset + state.tiles.len();
    let count = cat
        .translate("documentLibrary.selectedCount")
        .replace("{count}", &pages.len().to_string());
    let w = weak.clone();
    controls = controls
        .child(div().text_sm().child(format!(
            "{}–{} / {}  ·  {}",
            state.offset + 1,
            next,
            total,
            count
        )))
        .child(
            Button::new("tiles-all")
                .small()
                .outline()
                .label(cat.translate("dialogs.batchExport.selectAll"))
                .on_click(move |_, win, app| {
                    let _ = w.update(app, |view, cx| {
                        set_range(view, slot, range, format!("1-{total}"), win, cx)
                    });
                }),
        );
    if state.offset > 0 {
        controls = controls.child(navigate(
            "tiles-prev",
            "dialogs.goTo.previous",
            state.offset.saturating_sub(state.batch_size),
        ));
    }
    if next < total {
        controls = controls.child(navigate("tiles-next", "dialogs.goTo.next", next));
    }
    let mut grid = h_flex().w_full().flex_wrap().gap_1();
    for (i, tile) in state.tiles.iter().enumerate() {
        let number = state.offset + i + 1;
        let chosen = pages.contains(&number);
        let caption = if chosen {
            format!("✓ {number}")
        } else {
            number.to_string()
        };
        let selection = if raw.trim().is_empty() {
            None
        } else {
            Some(pages.clone())
        };
        let w = weak.clone();
        let picture = match tile {
            Some(image) => img(ImageSource::Render(image.clone()))
                .w(px(90.))
                .h(px(108.))
                .object_fit(gpui_kit::ObjectFit::Contain)
                .into_any_element(),
            None => div().h(px(108.)).child("—").into_any_element(),
        };
        let button = Button::new(SharedString::from(format!("tile-{number}")))
            .outline()
            .accessibility_label(format!(
                "{} {caption}",
                cat.translate("dialogs.insertCitation.pages")
            ))
            .w(px(102.))
            .h(px(140.))
            .child(v_flex().items_center().child(picture).child(caption))
            .on_click(move |_, win, app| {
                let _ = w.update(app, |view, cx| {
                    let value = range_after_click(
                        selection.as_deref().cloned().unwrap_or_default(),
                        number,
                    );
                    set_range(view, slot, range, value, win, cx)
                });
            });
        grid = grid.child(if chosen {
            button.border_color(cx.theme().primary)
        } else {
            button
        });
    }
    Some(
        v_flex()
            .gap_1()
            .w_full()
            .child(controls)
            .child(grid)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests;
