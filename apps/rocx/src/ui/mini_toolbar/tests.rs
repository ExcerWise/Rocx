use gpui_kit::{Bounds, Size, point, size};
use rocx_commands::{DocumentSelection, EditorSession, SessionConfig};
use rocx_contracts::DocumentViewMode;
use rocx_layout::CaretPosition;
use rocx_store::{StoryScope, TransactionOptions, TreeDocOp};

use crate::profile::DesktopSettings;
use crate::state::{ActiveDialog, DesktopChromeState};

use super::{FloatingMiniToolbarState, compute_mini_toolbar_origin, step_font_size_pt};

fn make_session_with_text(text: &str) -> EditorSession {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: text.to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert text");
    session
}

fn select_range(session: &mut EditorSession, start: u32, end: u32) {
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    let sel = DocumentSelection::new(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p0,
            utf16_offset: start,
        },
        CaretPosition {
            part_id,
            paragraph_id: p0,
            utf16_offset: end,
        },
    )
    .expect("selection");
    session.set_selection(sel).expect("set selection");
}

fn assert_geometry_clamping(viewport: Size<f32>, toolbar: Size<f32>) {
    let mid_sel = Bounds {
        origin: point(200.0, 250.0),
        size: size(120.0, 18.0),
    };
    let mid_origin = compute_mini_toolbar_origin(mid_sel, viewport, toolbar);
    assert!(mid_origin.x >= 8.0 && mid_origin.x + toolbar.width <= viewport.width - 8.0);
    assert!(mid_origin.y + toolbar.height <= mid_sel.origin.y && mid_origin.y >= 8.0);

    let top_sel = Bounds {
        origin: point(160.0, 20.0),
        size: size(100.0, 18.0),
    };
    let top_origin = compute_mini_toolbar_origin(top_sel, viewport, toolbar);
    assert!(top_origin.y >= top_sel.origin.y + top_sel.size.height);
    assert!(top_origin.y + toolbar.height <= viewport.height - 8.0);

    let left_sel = Bounds {
        origin: point(-25.0, 220.0),
        size: size(40.0, 18.0),
    };
    assert!(compute_mini_toolbar_origin(left_sel, viewport, toolbar).x >= 8.0);

    let right_sel = Bounds {
        origin: point(760.0, 220.0),
        size: size(40.0, 18.0),
    };
    let right_origin = compute_mini_toolbar_origin(right_sel, viewport, toolbar);
    assert!(right_origin.x + toolbar.width <= viewport.width - 8.0);
}

fn assert_dismissal_triggers(
    mini: &mut FloatingMiniToolbarState,
    session: &EditorSession,
    chrome: &DesktopChromeState,
    sel_rect: Bounds<f32>,
    viewport: Size<f32>,
    toolbar: Size<f32>,
) {
    assert!(mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
    assert!(mini.visible && !mini.dismissed_for_selection);

    mini.on_scroll();
    assert!(!mini.visible && mini.dismissed_for_selection);

    assert!(mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
    mini.on_typing();
    assert!(!mini.visible);

    assert!(mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
    assert!(mini.on_escape() && !mini.visible);
    assert!(!mini.on_escape());
}

fn assert_readonly_and_overlay_suppression(
    mini: &mut FloatingMiniToolbarState,
    session: &mut EditorSession,
    chrome: &mut DesktopChromeState,
    sel_rect: Bounds<f32>,
    viewport: Size<f32>,
    toolbar: Size<f32>,
) {
    for ro_view in [
        DocumentViewMode::ReadMode,
        DocumentViewMode::PrintPreview,
        DocumentViewMode::Outline,
    ] {
        session.set_view_mode(ro_view);
        assert!(!mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
        assert!(!mini.visible);
    }
    session.set_view_mode(DocumentViewMode::PrintLayout);

    assert!(mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
    chrome.active_dialog = ActiveDialog::Font;
    mini.sync_context(session, chrome);
    assert!(!mini.visible);
    chrome.active_dialog = ActiveDialog::None;

    chrome.start_screen.visible = true;
    assert!(!mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
    chrome.start_screen.visible = false;

    assert!(mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
    select_range(session, 3, 3);
    mini.sync_context(session, chrome);
    assert!(!mini.visible);
}

#[test]
fn floating_mini_toolbar_clamps_to_viewport_and_suppresses_in_readonly_or_collapsed_selection() {
    let viewport = size(800.0, 600.0);
    let toolbar = size(340.0, 72.0);
    let mid_sel = Bounds {
        origin: point(200.0, 250.0),
        size: size(120.0, 18.0),
    };
    assert_geometry_clamping(viewport, toolbar);

    let mut session = make_session_with_text("Hello world");
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = false;
    let mut mini = FloatingMiniToolbarState::default();

    select_range(&mut session, 2, 2);
    assert!(!mini.show_for_selection(&session, &chrome, mid_sel, viewport, toolbar));
    assert!(!mini.visible);

    select_range(&mut session, 0, 5);
    assert_dismissal_triggers(&mut mini, &session, &chrome, mid_sel, viewport, toolbar);
    assert_readonly_and_overlay_suppression(
        &mut mini,
        &mut session,
        &mut chrome,
        mid_sel,
        viewport,
        toolbar,
    );

    assert_eq!(step_font_size_pt(11.0, true), 12.0);
    assert_eq!(step_font_size_pt(11.0, false), 10.0);
    assert_eq!(step_font_size_pt(72.0, true), 82.0);
    assert_eq!(step_font_size_pt(8.0, false), 7.0);
    assert_eq!(step_font_size_pt(7.0, false), 6.0);
    assert_eq!(step_font_size_pt(1.0, false), 1.0);
    assert_eq!(step_font_size_pt(1.5, false), 1.0);
    assert_eq!(step_font_size_pt(4.0, true), 5.0);
    assert_eq!(step_font_size_pt(7.5, true), 8.0);
    assert_eq!(step_font_size_pt(150.0, true), 160.0);
    assert_eq!(step_font_size_pt(150.0, false), 140.0);
    assert_eq!(step_font_size_pt(78.0, false), 72.0);
    assert_eq!(step_font_size_pt(1635.0, true), 1638.0);
    assert_eq!(step_font_size_pt(1638.0, true), 1638.0);
    assert_eq!(step_font_size_pt(f32::NAN, true), 12.0);
}

#[test]
fn mini_toolbar_handles_non_finite_inputs_comments_protection_and_drawing_selection() {
    use rocx_commands::{CommandRequest, execute_slot};
    use rocx_contracts::CommandId;

    let viewport = size(640.0, 480.0);
    let toolbar = size(340.0, 72.0);
    let bad_sel = Bounds {
        origin: point(f32::NAN, f32::INFINITY),
        size: size(f32::NEG_INFINITY, f32::NAN),
    };
    let safe_origin = compute_mini_toolbar_origin(bad_sel, viewport, toolbar);
    assert!(safe_origin.x.is_finite() && safe_origin.y.is_finite());
    assert!(safe_origin.x >= 8.0 && safe_origin.y >= 8.0);

    let mut session = make_session_with_text("Editable paragraph");
    select_range(&mut session, 0, 8);
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = false;
    let mut mini = FloatingMiniToolbarState::default();

    let sel1 = Bounds {
        origin: point(120.0, 200.0),
        size: size(80.0, 18.0),
    };
    assert!(mini.show_for_selection(&session, &chrome, sel1, viewport, toolbar));
    let sel2 = Bounds {
        origin: point(220.0, 280.0),
        size: size(80.0, 18.0),
    };
    mini.refresh_anchor(&session, &chrome, sel2, viewport, toolbar);
    assert!(mini.visible);
    assert!(mini.anchor_px.x >= 220.0 - 1.0);

    // Enforce Comments-only protection -> formatting disabled -> suppresses mini-toolbar.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            serde_json::json!({ "edit": "comments", "enforcement": true }),
        ))
        .unwrap();
    mini.sync_context(&session, &chrome);
    assert!(!mini.visible);

    // Unprotect and insert/select an image -> drawing selection suppresses mini-toolbar.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            serde_json::json!({ "edit": "none", "enforcement": false }),
        ))
        .unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    execute_slot(
        &mut session,
        "insert.image",
        Some(serde_json::json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
    )
    .unwrap();
    assert!(!mini.show_for_selection(&session, &chrome, sel1, viewport, toolbar));
}
