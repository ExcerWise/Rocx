use std::io::Cursor;

use image::{ImageBuffer, ImageFormat, Rgba};
use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, NodeId};
use serde_json::json;

use super::{ImageSidebarModel, ImageWrapStyle};
use crate::measurement::MeasurementSystem;

fn make_png(w: u32, h: u32) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    ImageBuffer::<Rgba<u8>, Vec<u8>>::new(w, h)
        .write_to(&mut buf, ImageFormat::Png)
        .expect("png");
    buf.into_inner()
}

fn insert_selected_image(session: &mut EditorSession, w_px: u32, h_px: u32) -> NodeId {
    let out = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytes": make_png(w_px, h_px),
                "contentType": "image/png",
            }),
        ))
        .expect("insert image");
    let did = NodeId(out.data["drawingId"].as_u64().unwrap());
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(did));
    session.set_selection(sel).unwrap();
    did
}

#[test]
fn model_reads_inline_and_anchored_properties() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).is_none());

    let did = insert_selected_image(&mut session, 200, 100);
    let inline_model =
        ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
    assert_eq!(inline_model.drawing_id, did);
    assert_eq!(inline_model.wrap_style, ImageWrapStyle::Inline);
    assert_eq!(inline_model.width_emu, 1_905_000);
    assert_eq!(inline_model.height_emu, 952_500);
    assert_eq!(inline_model.opacity_pct, 100);
    assert_eq!(inline_model.formatted_width(), "5.29 cm");
    assert_eq!(inline_model.formatted_height(), "2.65 cm");
    assert!(inline_model.natural_size_pt.is_some());

    session
        .execute_command(CommandRequest::new(
            CommandId::new("image.wrap").unwrap(),
            json!({ "drawingId": did.0, "mode": "behindText" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("image.opacity").unwrap(),
            json!({ "drawingId": did.0, "opacityPct": 65 }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("image.transform").unwrap(),
            json!({ "drawingId": did.0, "rotation60k": 5_400_000, "flipH": true, "flipV": true }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("image.crop").unwrap(),
            json!({ "drawingId": did.0, "left": 10_000, "top": 0, "right": 15_000, "bottom": 0 }),
        ))
        .unwrap();

    let anchored_model =
        ImageSidebarModel::from_session(&session, MeasurementSystem::Imperial).unwrap();
    assert_eq!(anchored_model.wrap_style, ImageWrapStyle::BehindText);
    assert_eq!(anchored_model.opacity_pct, 65);
    assert_eq!(anchored_model.formatted_opacity(), "65 %");
    assert_eq!(anchored_model.rotation_60k, 5_400_000);
    assert!(anchored_model.flip_h);
    assert!(anchored_model.flip_v);
    assert!((anchored_model.crop.left - 0.1).abs() < 1e-6);
    assert!((anchored_model.crop.right - 0.15).abs() < 1e-6);

    session
        .execute_command(CommandRequest::new(
            CommandId::new("image.wrap").unwrap(),
            json!({ "drawingId": did.0, "mode": "inFrontOfText" }),
        ))
        .unwrap();
    let front_model =
        ImageSidebarModel::from_session(&session, MeasurementSystem::Imperial).unwrap();
    assert_eq!(front_model.wrap_style, ImageWrapStyle::InFrontOfText);
}

#[test]
fn dimension_change_respects_aspect_lock_and_rejects_invalid() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    insert_selected_image(&mut session, 200, 100);
    let model = ImageSidebarModel::from_session(&session, MeasurementSystem::Imperial).unwrap();

    assert!(model.dimension_change_command(true, "", true).is_none());
    assert!(
        model
            .dimension_change_command(true, "-2 in", true)
            .is_none()
    );
    assert!(model.dimension_change_command(true, "abc", true).is_none());

    let locked = model
        .dimension_change_command(true, "4 in", true)
        .expect("locked resize");
    assert_eq!(locked.command.as_str(), "image.resize");
    assert_eq!(locked.params["widthEmu"].as_i64(), Some(3_657_600));
    assert_eq!(locked.params["heightEmu"].as_i64(), Some(1_828_800));

    let unlocked = model
        .dimension_change_command(true, "4 in", false)
        .expect("unlocked resize");
    assert_eq!(unlocked.params["widthEmu"].as_i64(), Some(3_657_600));
    assert_eq!(unlocked.params["heightEmu"].as_i64(), Some(952_500));
}

#[test]
fn actual_size_accounts_for_crop_and_fit_to_margin_uses_section_bounds() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let did = insert_selected_image(&mut session, 200, 100);
    session
        .execute_command(CommandRequest::new(
            CommandId::new("image.crop").unwrap(),
            json!({ "drawingId": did.0, "left": 25_000, "top": 0, "right": 25_000, "bottom": 0 }),
        ))
        .unwrap();
    let model = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();

    // Natural 150pt x 75pt cropped 50% horizontally -> 75pt x 75pt (952_500 x 952_500 EMU).
    let actual = model.actual_size_command().expect("actual size cmd");
    assert_eq!(actual.params["widthEmu"].as_i64(), Some(952_500));
    assert_eq!(actual.params["heightEmu"].as_i64(), Some(952_500));

    // US Letter margin width = 468pt -> 2:1 scales up to 468pt x 234pt (5_943_600 x 2_971_800 EMU).
    let fit = model.fit_to_margin_command();
    assert_eq!(fit.params["widthEmu"].as_i64(), Some(5_943_600));
    assert_eq!(fit.params["heightEmu"].as_i64(), Some(2_971_800));
}

#[test]
fn opacity_parse_and_command_clamping_and_history_group() {
    assert_eq!(ImageSidebarModel::parse_opacity_input("50"), Some(50));
    assert_eq!(ImageSidebarModel::parse_opacity_input(" 75 % "), Some(75));
    assert_eq!(ImageSidebarModel::parse_opacity_input("101"), None);
    assert_eq!(ImageSidebarModel::parse_opacity_input("-1"), None);
    assert_eq!(ImageSidebarModel::parse_opacity_input("bad"), None);

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    insert_selected_image(&mut session, 100, 100);
    let model = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();

    let grouped = model.opacity_command(120, Some(99));
    assert_eq!(grouped.command.as_str(), "image.opacity");
    assert_eq!(grouped.params["opacity1000"].as_i64(), Some(100_000));
    assert_eq!(grouped.params["historyGroup"].as_u64(), Some(99));

    let neg = model.opacity_command(-10, None);
    assert_eq!(neg.params["opacity1000"].as_i64(), Some(0));
    assert!(neg.params.get("historyGroup").is_none());
}

#[test]
fn rotate_90_wraps_modulo_360_and_flip_toggles() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    insert_selected_image(&mut session, 100, 100);
    let mut model = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();

    let ccw_from_zero = model.rotate_90_command(false);
    assert_eq!(
        ccw_from_zero.params["rotation60k"].as_i64(),
        Some(16_200_000)
    );

    model.rotation_60k = 16_200_000;
    let cw_wrap = model.rotate_90_command(true);
    assert_eq!(cw_wrap.params["rotation60k"].as_i64(), Some(0));

    let fh = model.flip_command(true);
    assert_eq!(fh.params["flipH"].as_bool(), Some(true));
    let fv = model.flip_command(false);
    assert_eq!(fv.params["flipV"].as_bool(), Some(true));
}

#[test]
fn crop_aspect_ratios_and_reset_crop_preserve_proportions() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    insert_selected_image(&mut session, 200, 100);
    let model = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();

    // 2:1 natural image cropped to 1:1 -> 25% left & 25% right trimmed, box becomes square 75x75pt.
    let crop_1x1 = model.crop_aspect_commands(1.0, 1.0);
    assert_eq!(crop_1x1.len(), 2);
    assert_eq!(crop_1x1[0].params["left"].as_i64(), Some(25_000));
    assert_eq!(crop_1x1[0].params["right"].as_i64(), Some(25_000));
    assert_eq!(crop_1x1[0].params["top"].as_i64(), Some(0));
    assert_eq!(crop_1x1[0].params["bottom"].as_i64(), Some(0));
    assert_eq!(crop_1x1[1].params["widthEmu"].as_i64(), Some(952_500));
    assert_eq!(crop_1x1[1].params["heightEmu"].as_i64(), Some(952_500));

    let reset = model.reset_crop_commands();
    assert_eq!(reset.len(), 2);
    assert_eq!(reset[0].params["left"].as_i64(), Some(0));
    assert_eq!(reset[1].params["widthEmu"].as_i64(), Some(1_905_000));
    assert_eq!(reset[1].params["heightEmu"].as_i64(), Some(952_500));
}

#[test]
fn sidebar_reads_and_toggles_decorative_and_alt_text() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let did = insert_selected_image(&mut session, 120, 80);

    let initial = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
    assert!(!initial.decorative);
    assert!(initial.alt_text.is_empty());

    let alt_cmd = initial.alt_text_command("  Architecture chart  ");
    assert_eq!(alt_cmd.command.as_str(), "image.altText");
    assert_eq!(alt_cmd.params["altText"], json!("Architecture chart"));
    session.execute_command(alt_cmd).unwrap();

    let dec_cmd = initial.decorative_command(true);
    assert_eq!(dec_cmd.command.as_str(), "image.altText");
    assert_eq!(dec_cmd.params["drawingId"], json!(did.0));
    assert_eq!(dec_cmd.params["decorative"], json!(true));
    session.execute_command(dec_cmd).unwrap();

    let updated = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
    assert!(updated.decorative);
    assert_eq!(updated.alt_text, "Architecture chart");

    session
        .execute_command(updated.decorative_command(false))
        .unwrap();
    let cleared = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
    assert!(!cleared.decorative);
}

#[test]
fn sidebar_reads_and_builds_color_mode_slider_and_reset_effect_commands() {
    use rocx_contracts::ImageColorMode;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let did = insert_selected_image(&mut session, 120, 80);

    let initial = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
    assert!(initial.effects.is_identity());

    let sepia_cmd = initial.color_mode_command(ImageColorMode::Sepia);
    assert_eq!(sepia_cmd.command.as_str(), "image.effects");
    assert_eq!(sepia_cmd.params["colorMode"], json!("sepia"));
    session.execute_command(sepia_cmd).unwrap();

    let mut patch = serde_json::Map::new();
    patch.insert("brightness".to_owned(), json!(25));
    patch.insert("gamma".to_owned(), json!(1.6));
    let slider_cmd = initial.effect_patch_command(patch, Some(77));
    assert_eq!(slider_cmd.params["historyGroup"], json!(77));
    session.execute_command(slider_cmd).unwrap();

    let updated = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
    assert_eq!(updated.drawing_id, did);
    assert_eq!(updated.effects.color_mode, ImageColorMode::Sepia);
    assert_eq!(updated.effects.brightness, 25);
    assert!((updated.effects.gamma - 1.6).abs() < 1e-4);

    let reset_cmd = updated.reset_effects_command();
    assert_eq!(reset_cmd.params["reset"], json!(true));
    session.execute_command(reset_cmd).unwrap();

    let after_reset = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
    assert!(after_reset.effects.is_identity());
}

#[test]
fn free_rotation_parse_format_command_and_ctrl_5_deg_step() {
    assert_eq!(ImageSidebarModel::parse_rotation_input("0"), Some(0.0));
    assert_eq!(ImageSidebarModel::parse_rotation_input("37"), Some(37.0));
    assert_eq!(
        ImageSidebarModel::parse_rotation_input(" 37.5° "),
        Some(37.5)
    );
    assert_eq!(
        ImageSidebarModel::parse_rotation_input("45 deg"),
        Some(45.0)
    );
    assert_eq!(
        ImageSidebarModel::parse_rotation_input("-15"),
        Some(345.0)
    );
    assert_eq!(ImageSidebarModel::parse_rotation_input("360"), Some(0.0));
    assert_eq!(ImageSidebarModel::parse_rotation_input("4000"), None);
    assert_eq!(ImageSidebarModel::parse_rotation_input("NaN"), None);
    assert_eq!(ImageSidebarModel::parse_rotation_input("abc"), None);

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    insert_selected_image(&mut session, 100, 100);
    let mut model = ImageSidebarModel::from_session(&session, MeasurementSystem::Metric).unwrap();
    assert_eq!(model.formatted_rotation(), "0°");

    let cmd_free = model.rotation_command(37.5, Some(99));
    assert_eq!(cmd_free.params["rotation60k"], json!(2_250_000));
    assert_eq!(cmd_free.params["historyGroup"], json!(99));
    let cmd_no_grp = model.rotation_command(12.0, None);
    assert!(cmd_no_grp.params.get("historyGroup").is_none());

    model.rotation_60k = 720_000; // 12°
    assert_eq!(model.formatted_rotation(), "12°");
    assert_eq!(
        model.step_rotation_command(1.0, false).params["rotation60k"],
        json!(780_000)
    ); // 13°
    assert_eq!(
        model.step_rotation_command(1.0, true).params["rotation60k"],
        json!(900_000)
    ); // 15°
    assert_eq!(
        model.step_rotation_command(-1.0, true).params["rotation60k"],
        json!(600_000)
    ); // 10°

    model.rotation_60k = 900_000; // 15°
    assert_eq!(
        model.step_rotation_command(1.0, true).params["rotation60k"],
        json!(1_200_000)
    ); // 20°

    model.rotation_60k = 0; // 0°
    assert_eq!(
        model.step_rotation_command(-1.0, true).params["rotation60k"],
        json!(21_300_000)
    ); // 355°
}
