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
    let b_1x =
        caret_to_window_bounds(&caret, &geom_1x, element_bounds, (0.0, 0.0)).expect("1x bounds");
    let page_1x = geom_1x.page_screen_rect(caret.page_index).unwrap();
    assert!(b_1x.size.height > px(0.0));
    assert!(
        page_1x.screen_x_px > 100.0,
        "page must be horizontally centered"
    );
    assert!(
        (f32::from(b_1x.origin.x) - (120.0 + page_1x.screen_x_px as f32 + caret.x_pt as f32)).abs()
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
