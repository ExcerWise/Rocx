use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, NodeId, ResourceLimits};
use rocx_store::{NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, ops::find_element_in_part};
use serde_json::json;

use super::{
    DrawingHandleKind, commit_drawing_drag, read_existing_drawing_crop, selected_drawing_rect,
};

fn session_with_crafted_src_rect(l: &str, t: &str, r: &str, b: &str) -> (EditorSession, NodeId) {
    let mut seed = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let img = seed
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400
            }),
        ))
        .unwrap();
    let did = NodeId(img.data["drawingId"].as_u64().unwrap());
    seed.execute_command(CommandRequest::new(
        CommandId::new("image.crop").unwrap(),
        json!({
            "drawingId": did.0,
            "left": 1111,
            "top": 2222,
            "right": 3333,
            "bottom": 4444
        }),
    ))
    .unwrap();

    let seed_bytes = seed.package().to_bytes().unwrap();
    let raw_zip = rocx_store::read_zip_bounded(&seed_bytes, &ResourceLimits::DEFAULT).unwrap();
    let patched_entries: Vec<(String, Vec<u8>)> = raw_zip
        .entries
        .into_iter()
        .map(|entry| {
            if entry.raw_zip_name == "word/document.xml" {
                let xml = String::from_utf8(entry.bytes).unwrap();
                let replaced = xml
                    .replace(r#"l="1111""#, &format!(r#"l="{l}""#))
                    .replace(r#"t="2222""#, &format!(r#"t="{t}""#))
                    .replace(r#"r="3333""#, &format!(r#"r="{r}""#))
                    .replace(r#"b="4444""#, &format!(r#"b="{b}""#));
                assert_ne!(
                    replaced, xml,
                    "seed srcRect marker must exist in document.xml"
                );
                (entry.raw_zip_name, replaced.into_bytes())
            } else {
                (entry.raw_zip_name, entry.bytes)
            }
        })
        .collect();
    let borrowed: Vec<(String, &[u8])> = patched_entries
        .iter()
        .map(|(n, b)| (n.clone(), b.as_slice()))
        .collect();
    let patched_bytes = rocx_store::write_zip_deterministic(&borrowed).unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&patched_bytes, &ResourceLimits::DEFAULT).unwrap();
    let session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    fn first_drawing_id(el: &OoxmlElement) -> Option<NodeId> {
        if el.kind == NodeKind::Drawing {
            return Some(el.id);
        }
        el.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(|ce| first_drawing_id(ce))
    }
    let main_part = session
        .package()
        .part(session.package().main_part_id())
        .unwrap();
    let parsed_did = first_drawing_id(&main_part.root).expect("drawing in patched doc");
    let _ = find_element_in_part(main_part, parsed_did).unwrap();
    (session, parsed_did)
}

fn insert_test_image(
    session: &mut EditorSession,
    w_emu: i64,
    h_emu: i64,
    floating: Option<(i64, i64)>,
) -> NodeId {
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let mut params = json!({
        "bytesBase64": png_b64,
        "contentType": "image/png",
        "widthEmu": w_emu,
        "heightEmu": h_emu,
    });
    if let Some((ox, oy)) = floating {
        params["anchor"] = json!({
            "mode": "square",
            "relativeFromH": "page",
            "offsetXEmu": ox,
            "relativeFromV": "page",
            "offsetYEmu": oy,
        });
    }
    let res = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            params,
        ))
        .unwrap();
    NodeId(res.data["drawingId"].as_u64().unwrap())
}

fn assert_crop_mode_handle_positions() {
    let rect = kurbo::Rect::new(100.0, 100.0, 200.0, 160.0);
    let normal_handles = super::drawing_handle_positions_for_mode(rect, true, 1.0, false);
    assert_eq!(
        normal_handles,
        super::drawing_handle_positions(rect, true, 1.0)
    );
    assert!(
        normal_handles
            .iter()
            .any(|(k, _)| *k == DrawingHandleKind::Rotate)
    );
    assert!(
        normal_handles
            .iter()
            .any(|(k, _)| *k == DrawingHandleKind::Anchor)
    );
    assert!(
        normal_handles
            .iter()
            .any(|(k, _)| *k == DrawingHandleKind::TopLeft)
    );

    let crop_handles = super::drawing_handle_positions_for_mode(rect, true, 1.0, true);
    assert_eq!(crop_handles.len(), 8);
    for kind in [
        DrawingHandleKind::CropTopLeft,
        DrawingHandleKind::CropTop,
        DrawingHandleKind::CropTopRight,
        DrawingHandleKind::CropRight,
        DrawingHandleKind::CropBottomRight,
        DrawingHandleKind::CropBottom,
        DrawingHandleKind::CropBottomLeft,
        DrawingHandleKind::CropLeft,
    ] {
        let pos = crop_handles
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, p)| *p)
            .expect("crop handle present");
        assert_eq!(
            super::hit_test_drawing_handle_for_mode(rect, true, pos, 1.0, true),
            Some(kind)
        );
        let _ = kind.cursor_kind();
    }
    assert!(!crop_handles.iter().any(|(k, _)| matches!(
        k,
        DrawingHandleKind::TopLeft
            | DrawingHandleKind::BottomRight
            | DrawingHandleKind::Rotate
            | DrawingHandleKind::Anchor
    )));
}

fn assert_inline_vertical_crop_and_undo(s: &mut EditorSession) {
    let inline_id = insert_test_image(s, 1_270_000, 1_016_000, None);
    let _ = s.ensure_layout().unwrap();
    let (_, in_rect0, is_float0) =
        selected_drawing_rect(s.cached_layout().unwrap(), inline_id).unwrap();
    assert!(!is_float0);

    assert!(
        commit_drawing_drag(
            s,
            inline_id,
            DrawingHandleKind::CropTop,
            in_rect0,
            (0.0, 20.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let (_, in_rect1, _) = selected_drawing_rect(s.cached_layout().unwrap(), inline_id).unwrap();
    assert!((in_rect1.width() - 100.0).abs() < 0.25);
    assert!((in_rect1.height() - 60.0).abs() < 0.25);
    assert_eq!(read_existing_drawing_crop(s, inline_id), (0, 25_000, 0, 0));

    assert!(
        commit_drawing_drag(
            s,
            inline_id,
            DrawingHandleKind::CropBottom,
            in_rect1,
            (0.0, -15.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let (_, in_rect2, _) = selected_drawing_rect(s.cached_layout().unwrap(), inline_id).unwrap();
    assert!((in_rect2.width() - 100.0).abs() < 0.25);
    assert!((in_rect2.height() - 45.0).abs() < 0.25);
    assert_eq!(
        read_existing_drawing_crop(s, inline_id),
        (0, 25_000, 0, 18_750)
    );

    s.execute_command(CommandRequest::new(
        CommandId::new("edit.undo").unwrap(),
        json!({}),
    ))
    .unwrap();
    let _ = s.ensure_layout().unwrap();
    let (_, in_undo, _) = selected_drawing_rect(s.cached_layout().unwrap(), inline_id).unwrap();
    assert!((in_undo.height() - 60.0).abs() < 0.25);
    assert_eq!(read_existing_drawing_crop(s, inline_id), (0, 25_000, 0, 0));

    s.execute_command(CommandRequest::new(
        CommandId::new("edit.redo").unwrap(),
        json!({}),
    ))
    .unwrap();
    let _ = s.ensure_layout().unwrap();
    let (_, in_redo, _) = selected_drawing_rect(s.cached_layout().unwrap(), inline_id).unwrap();
    assert!((in_redo.height() - 45.0).abs() < 0.25);
    assert_eq!(
        read_existing_drawing_crop(s, inline_id),
        (0, 25_000, 0, 18_750)
    );
}

fn assert_floating_top_left_and_bottom_right_crop(s: &mut EditorSession) {
    let float_id = insert_test_image(s, 1_270_000, 1_016_000, Some((1_270_000, 1_270_000)));
    let _ = s.ensure_layout().unwrap();
    let (_, fl_rect0, is_fl) = selected_drawing_rect(s.cached_layout().unwrap(), float_id).unwrap();
    assert!(is_fl);

    assert!(
        commit_drawing_drag(
            s,
            float_id,
            DrawingHandleKind::CropTopLeft,
            fl_rect0,
            (20.0, 16.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let (_, fl_rect1, _) = selected_drawing_rect(s.cached_layout().unwrap(), float_id).unwrap();
    assert!((fl_rect1.width() - 80.0).abs() < 0.25);
    assert!((fl_rect1.height() - 64.0).abs() < 0.25);
    assert!((fl_rect1.x0 - (fl_rect0.x0 + 20.0)).abs() < 0.25);
    assert!((fl_rect1.y0 - (fl_rect0.y0 + 16.0)).abs() < 0.25);
    assert!((fl_rect1.x1 - fl_rect0.x1).abs() < 0.25);
    assert!((fl_rect1.y1 - fl_rect0.y1).abs() < 0.25);
    assert_eq!(
        read_existing_drawing_crop(s, float_id),
        (20_000, 20_000, 0, 0)
    );

    assert!(
        commit_drawing_drag(
            s,
            float_id,
            DrawingHandleKind::CropBottomRight,
            fl_rect1,
            (-16.0, -16.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let (_, fl_rect2, _) = selected_drawing_rect(s.cached_layout().unwrap(), float_id).unwrap();
    assert!((fl_rect2.width() - 64.0).abs() < 0.25);
    assert!((fl_rect2.height() - 48.0).abs() < 0.25);
    assert!((fl_rect2.x0 - fl_rect1.x0).abs() < 0.25);
    assert!((fl_rect2.y0 - fl_rect1.y0).abs() < 0.25);
    assert_eq!(
        read_existing_drawing_crop(s, float_id),
        (20_000, 20_000, 16_000, 20_000)
    );

    s.execute_command(CommandRequest::new(
        CommandId::new("edit.undo").unwrap(),
        json!({}),
    ))
    .unwrap();
    let _ = s.ensure_layout().unwrap();
    let (_, fl_undo, _) = selected_drawing_rect(s.cached_layout().unwrap(), float_id).unwrap();
    assert!((fl_undo.width() - 80.0).abs() < 0.25);
    assert!((fl_undo.height() - 64.0).abs() < 0.25);
    assert_eq!(
        read_existing_drawing_crop(s, float_id),
        (20_000, 20_000, 0, 0)
    );

    assert!(
        commit_drawing_drag(
            s,
            float_id,
            DrawingHandleKind::CropBottomRight,
            fl_undo,
            (-500.0, -500.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let (_, fl_ext, _) = selected_drawing_rect(s.cached_layout().unwrap(), float_id).unwrap();
    assert!((fl_ext.width() - super::MIN_DRAWING_EXTENT_PT).abs() < 0.25);
    assert!((fl_ext.height() - super::MIN_DRAWING_EXTENT_PT).abs() < 0.25);
    let (cl, ct, cr, cb) = read_existing_drawing_crop(s, float_id);
    assert!(cl + cr < 100_000);
    assert!(ct + cb < 100_000);
}

fn assert_floating_other_corners_preview_and_snap() {
    let mut s2 = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let f2_id = insert_test_image(&mut s2, 1_270_000, 1_016_000, Some((1_270_000, 1_270_000)));
    let _ = s2.ensure_layout().unwrap();
    let (_, r2_0, _) = selected_drawing_rect(s2.cached_layout().unwrap(), f2_id).unwrap();

    assert!(
        commit_drawing_drag(
            &mut s2,
            f2_id,
            DrawingHandleKind::CropTopRight,
            r2_0,
            (-20.0, 16.0)
        )
        .unwrap()
    );
    let _ = s2.ensure_layout().unwrap();
    let (_, r2_1, _) = selected_drawing_rect(s2.cached_layout().unwrap(), f2_id).unwrap();
    assert!((r2_1.x0 - r2_0.x0).abs() < 0.25);
    assert!((r2_1.y1 - r2_0.y1).abs() < 0.25);
    assert!((r2_1.width() - 80.0).abs() < 0.25);
    assert!((r2_1.height() - 64.0).abs() < 0.25);

    assert!(
        commit_drawing_drag(
            &mut s2,
            f2_id,
            DrawingHandleKind::CropBottomLeft,
            r2_1,
            (20.0, -16.0)
        )
        .unwrap()
    );
    let _ = s2.ensure_layout().unwrap();
    let (_, r2_2, _) = selected_drawing_rect(s2.cached_layout().unwrap(), f2_id).unwrap();
    assert!((r2_2.x1 - r2_1.x1).abs() < 0.25);
    assert!((r2_2.y0 - r2_1.y0).abs() < 0.25);
    assert!((r2_2.width() - 60.0).abs() < 0.25);
    assert!((r2_2.height() - 48.0).abs() < 0.25);

    let crop_frac = super::selected_drawing_crop_fraction(&s2, f2_id);
    let uncropped = super::expanded_uncropped_drawing_rect(r2_2, crop_frac);
    assert!((uncropped.x0 - r2_0.x0).abs() < 0.5);
    assert!((uncropped.y0 - r2_0.y0).abs() < 0.5);
    assert!((uncropped.x1 - r2_0.x1).abs() < 0.5);
    assert!((uncropped.y1 - r2_0.y1).abs() < 0.5);
    let clamped_out = super::preview_crop_drag(
        r2_2,
        DrawingHandleKind::CropTopLeft,
        (-200.0, -200.0),
        crop_frac,
    );
    assert!((clamped_out.x0 - uncropped.x0).abs() < 0.5);
    assert!((clamped_out.y0 - uncropped.y0).abs() < 0.5);

    let snapped = super::snap_drawing_drag_delta(
        r2_0,
        DrawingHandleKind::CropTopLeft,
        (11.0, 25.0),
        true,
        18.0,
        true,
        false,
    );
    assert_eq!(snapped, (8.0, 26.0));
    let unsnapped = super::snap_drawing_drag_delta(
        r2_0,
        DrawingHandleKind::CropTopLeft,
        (11.0, 25.0),
        true,
        18.0,
        true,
        true,
    );
    assert_eq!(unsnapped, (11.0, 25.0));

    // Non-multiple margin origin (54, 54) with 20pt grid spacing snaps to 54 + k * 20.
    let margin_snapped = super::snap_drawing_drag_delta_with_origin(
        kurbo::Rect::new(60.0, 60.0, 120.0, 100.0),
        DrawingHandleKind::Anchor,
        (18.0, 32.0),
        true,
        super::DrawingSnapGrid {
            origin_pt: (54.0, 54.0),
            spacing_pt: 20.0,
            enabled: true,
            alt_bypass: false,
        },
    );
    assert_eq!(
        (60.0 + margin_snapped.0, 60.0 + margin_snapped.1),
        (74.0, 94.0)
    );
    assert!(
        commit_drawing_drag(
            &mut s2,
            f2_id,
            DrawingHandleKind::CropTopLeft,
            r2_2,
            (f64::NAN, f64::INFINITY)
        )
        .is_ok()
    );
}

fn element_text(el: &OoxmlElement) -> String {
    el.children
        .iter()
        .filter_map(|n| match n {
            OoxmlNode::Text(t) => Some(t.value.as_ref()),
            _ => None,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

type AnchorAxisTuple = (String, Option<String>, Option<i64>);

fn read_anchor_position_xml(
    session: &EditorSession,
    drawing_id: NodeId,
) -> (AnchorAxisTuple, AnchorAxisTuple) {
    let drawing = super::find_drawing_element(session, drawing_id).expect("drawing element");
    let anchor = drawing
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.local_name.as_ref() == "anchor")
        .expect("anchor element");
    let parse_axis = |axis: &str| {
        let el = anchor
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.local_name.as_ref() == axis)
            .expect("position axis");
        let rel = el
            .attr(&super::XmlNamespace::None, "relativeFrom")
            .unwrap_or_default()
            .to_owned();
        let align = el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.local_name.as_ref() == "align")
            .map(|c| element_text(c));
        let offset = el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.local_name.as_ref() == "posOffset")
            .and_then(|c| element_text(c).parse::<i64>().ok());
        (rel, align, offset)
    };
    (parse_axis("positionH"), parse_axis("positionV"))
}

mod context_menu_snapshot;
mod crop_drag_commit;
mod free_rotation;
mod header_footer_canvas;
mod resize_constrain_aspect;
mod rotated_frame_handles;

#[test]
fn comment_author_match_handles_greek_final_sigma_and_whitespace() {
    assert!(super::is_comment_authored_by_current_user("ΝΙΚΟΣ", "νικος"));
    assert!(super::is_comment_authored_by_current_user(
        "  ΑΝΔΡΕΑΣ ",
        "ανδρεας"
    ));
    assert!(super::is_comment_authored_by_current_user("Alice", "alice"));
    assert!(!super::is_comment_authored_by_current_user(
        "ΝΙΚΟΣ",
        "νικοσ"
    ));
    assert!(!super::is_comment_authored_by_current_user("   ", "alice"));
    assert!(!super::is_comment_authored_by_current_user("alice", ""));
}
