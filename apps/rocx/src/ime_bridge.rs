#![forbid(unsafe_code)]

//! GPUI [`gpui_kit::EntityInputHandler`] backing controller over [`EditorSession`].

use std::ops::Range;

use gpui_kit::{Bounds, Pixels, Point, UTF16Selection, point, px, size};
use rocx_app_core::ime::DocumentImeController as CoreImeController;
use rocx_commands::{CommandError, EditorSession};
use rocx_layout::{CaretRect, HitTestScope, caret_at};

use crate::ui::canvas::DocumentViewportGeometry;

/// Maps a laid-out [`CaretRect`] into GPUI window coordinates relative to `element_bounds`.
#[must_use]
pub fn caret_to_window_bounds(
    caret: &CaretRect,
    geometry: &DocumentViewportGeometry,
    element_bounds: Bounds<Pixels>,
    scroll_offset_px: (f64, f64),
) -> Option<Bounds<Pixels>> {
    let origin = (
        f64::from(f32::from(element_bounds.origin.x)),
        f64::from(f32::from(element_bounds.origin.y)),
    );
    let (wx, wy) = geometry.page_to_window_point(
        origin,
        scroll_offset_px,
        caret.page_index,
        (caret.x_pt, caret.top_pt),
    )?;
    let height_px = (caret.height_pt * geometry.zoom.max(0.1)).max(1.0) as f32;
    Some(Bounds {
        origin: point(px(wx as f32), px(wy as f32)),
        size: size(px(1.0), px(height_px)),
    })
}

/// Stateless UTF-16 <-> `EditorSession` IME bridge backing `DocumentCanvasView`'s `EntityInputHandler`.
pub struct DocumentImeController;

impl DocumentImeController {
    /// Returns the active paragraph's projected plain text in the current `StoryScope` and markup mode.
    #[must_use]
    pub fn active_paragraph_text(session: &EditorSession) -> Option<String> {
        CoreImeController::active_paragraph_text(session)
    }

    /// Returns total UTF-16 code units of the active paragraph.
    #[must_use]
    pub fn text_length_utf16(session: &EditorSession) -> Option<usize> {
        CoreImeController::text_length_utf16(session)
    }

    /// Slices `range_utf16` from the active paragraph and writes the clamped `adjusted_range`.
    #[must_use]
    pub fn text_for_range(
        session: &EditorSession,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
    ) -> Option<String> {
        CoreImeController::text_for_range(session, range_utf16, adjusted_range)
    }

    /// Returns the active selection's UTF-16 range within the focus paragraph.
    #[must_use]
    pub fn selected_text_range(session: &EditorSession) -> Option<UTF16Selection> {
        CoreImeController::selected_text_range(session).map(|sel| UTF16Selection {
            range: sel.range,
            reversed: sel.reversed,
        })
    }

    /// Updates selection within the focus paragraph by UTF-16 range, canceling stale preedit.
    pub fn set_selected_text_range(session: &mut EditorSession, range_utf16: Range<usize>) -> bool {
        CoreImeController::set_selected_text_range(session, range_utf16)
    }

    /// Returns the currently marked (composing) UTF-16 range inside the paragraph.
    #[must_use]
    pub fn marked_text_range(session: &EditorSession) -> Option<Range<usize>> {
        CoreImeController::marked_text_range(session)
    }

    /// Starts or updates an active IME composition preedit span.
    pub fn replace_and_mark_text_in_range(
        session: &mut EditorSession,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
    ) -> Result<bool, CommandError> {
        CoreImeController::replace_and_mark_text_in_range(
            session,
            range_utf16,
            new_text,
            new_selected_range,
        )
    }

    /// Commits IME composition or replaces `range_utf16` with plain `text`.
    pub fn replace_text_in_range(
        session: &mut EditorSession,
        range_utf16: Option<Range<usize>>,
        text: &str,
    ) -> Result<bool, CommandError> {
        CoreImeController::replace_text_in_range(session, range_utf16, text)
    }

    /// Cancels/unmarks active preedit cleanly when aborted before commit.
    pub fn unmark_text(session: &mut EditorSession) -> Result<bool, CommandError> {
        CoreImeController::unmark_text(session)
    }

    /// Computes window-space character bounds for IME candidate window positioning.
    #[must_use]
    pub fn bounds_for_range(
        session: &mut EditorSession,
        geometry: &DocumentViewportGeometry,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        scroll_offset_px: (f64, f64),
    ) -> Option<Bounds<Pixels>> {
        let pos = CoreImeController::caret_position_for_range_end(session, range_utf16)?;
        let layout = session.ensure_layout().ok()?;
        let caret = caret_at(layout, &pos)?;
        caret_to_window_bounds(&caret, geometry, element_bounds, scroll_offset_px)
    }

    /// Maps a window point to UTF-16 paragraph offset via layout hit-testing.
    #[must_use]
    pub fn character_index_for_point(
        session: &mut EditorSession,
        geometry: &DocumentViewportGeometry,
        window_pt: Point<Pixels>,
        element_bounds: Bounds<Pixels>,
        scroll_offset_px: (f64, f64),
    ) -> Option<usize> {
        let origin = (
            f64::from(f32::from(element_bounds.origin.x)),
            f64::from(f32::from(element_bounds.origin.y)),
        );
        let wpt = (
            f64::from(f32::from(window_pt.x)),
            f64::from(f32::from(window_pt.y)),
        );
        let (page_idx, page_pt) = geometry.window_to_page_point(origin, scroll_offset_px, wpt)?;
        let hit = session
            .hit_test(
                page_idx,
                kurbo::Point::new(page_pt.0, page_pt.1),
                HitTestScope::All,
            )
            .ok()??;
        Some(hit.position.utf16_offset as usize)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, point, px, size};
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_layout::CaretPosition;
    use serde_json::json;

    use super::caret_to_window_bounds;
    use crate::ui::canvas::DocumentViewportGeometry;

    #[test]
    fn caret_rect_maps_to_window_bounds_across_zoom_scroll_and_centering() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "שלום" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.align").unwrap(),
                json!({ "align": "right" }),
            ))
            .unwrap();

        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.store().body().target_part_id().clone();
        session
            .set_selection(rocx_commands::DocumentSelection::collapsed(
                rocx_store::StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 2,
                },
            ))
            .unwrap();
        let _ = session.ensure_layout().unwrap();
        let layout = session.cached_layout().unwrap().clone();
        let caret = session.caret_rect().unwrap().expect("caret rect");

        let element_bounds = Bounds {
            origin: point(px(120.0), px(90.0)),
            size: size(px(1280.0), px(720.0)),
        };

        let geom_1x = DocumentViewportGeometry::from_layout(&layout, 1280.0, 1.0, 1.0);
        let b_1x = caret_to_window_bounds(&caret, &geom_1x, element_bounds, (0.0, 0.0))
            .expect("1x bounds");
        let page_1x = geom_1x.page_screen_rect(caret.page_index).unwrap();
        assert!(b_1x.size.height > px(0.0));
        assert!(
            page_1x.screen_x_px > 100.0,
            "page must be horizontally centered"
        );
        assert!(
            (f32::from(b_1x.origin.x) - (120.0 + page_1x.screen_x_px as f32 + caret.x_pt as f32))
                .abs()
                < 0.01
        );
        assert!(
            (f32::from(b_1x.origin.y) - (90.0 + page_1x.screen_y_px as f32 + caret.top_pt as f32))
                .abs()
                < 0.01
        );

        let geom_15x = DocumentViewportGeometry::from_layout(&layout, 1280.0, 1.5, 2.0);
        let scroll = (-40.0, -220.0);
        let b_15x = caret_to_window_bounds(&caret, &geom_15x, element_bounds, scroll)
            .expect("1.5x scrolled bounds");
        let page_15x = geom_15x.page_screen_rect(caret.page_index).unwrap();
        let expected_x = 120.0 + (-40.0) + page_15x.screen_x_px + caret.x_pt * 1.5;
        let expected_y = 90.0 + (-220.0) + page_15x.screen_y_px + caret.top_pt * 1.5;
        assert!((f64::from(f32::from(b_15x.origin.x)) - expected_x).abs() < 0.02);
        assert!((f64::from(f32::from(b_15x.origin.y)) - expected_y).abs() < 0.02);
        assert!((f64::from(f32::from(b_15x.size.height)) - caret.height_pt * 1.5).abs() < 0.02);
    }
}
