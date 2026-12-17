use super::{
    COLOR_PICKER_CHANNEL_BAR_MIN_WIDTH_PX, COLOR_PICKER_CHANNEL_INPUT_WIDTH_PX,
    COLOR_PICKER_CHANNEL_LABEL_WIDTH_PX, COLOR_PICKER_COLUMN_GAP_PX, COLOR_PICKER_DIALOG_HEIGHT_PX,
    COLOR_PICKER_DIALOG_WIDTH_PX, COLOR_PICKER_HEX_INPUT_WIDTH_PX, COLOR_PICKER_SV_HEIGHT_PX,
    COLOR_PICKER_SV_WIDTH_PX, COLOR_PICKER_SWATCH_BLOCK_WIDTH_PX, ColorChannel,
    ColorPickerDialogState, ColorPickerTarget, channel_fraction, hsl_to_rgb, hsv_to_rgb,
    nearest_highlight_token, parse_hex_rgb, rgb_to_hex, rgb_to_hsl, rgb_to_hsv,
};

#[test]
fn rgb_hsl_hsv_hex_roundtrips_are_accurate() {
    for (r, g, b) in [
        (0, 0, 0),
        (255, 255, 255),
        (255, 0, 0),
        (0, 255, 0),
        (0, 0, 255),
        (0x44, 0x72, 0xC4),
        (0xED, 0x7D, 0x31),
    ] {
        let hex = rgb_to_hex(r, g, b);
        assert_eq!(parse_hex_rgb(&hex), Some((r, g, b)));
        assert_eq!(parse_hex_rgb(&format!("#{hex}")), Some((r, g, b)));

        let (h, s, l) = rgb_to_hsl(r, g, b);
        let (r2, g2, b2) = hsl_to_rgb(h, s, l);
        assert!(
            (i16::from(r) - i16::from(r2)).abs() <= 1
                && (i16::from(g) - i16::from(g2)).abs() <= 1
                && (i16::from(b) - i16::from(b2)).abs() <= 1,
            "HSL roundtrip mismatch for ({r},{g},{b}) -> ({h},{s},{l}) -> ({r2},{g2},{b2})"
        );

        let (vh, vs, vv) = rgb_to_hsv(r, g, b);
        let (r3, g3, b3) = hsv_to_rgb(vh, vs, vv);
        assert!(
            (i16::from(r) - i16::from(r3)).abs() <= 1
                && (i16::from(g) - i16::from(g3)).abs() <= 1
                && (i16::from(b) - i16::from(b3)).abs() <= 1,
            "HSV roundtrip mismatch for ({r},{g},{b})"
        );
    }
    assert_eq!(parse_hex_rgb("auto"), None);
    assert_eq!(parse_hex_rgb("12345"), None);
    assert_eq!(parse_hex_rgb("ZZZZZZ"), None);
}

#[test]
fn color_picker_state_syncs_channels_and_maps_nearest_highlight() {
    let mut st = ColorPickerDialogState::from_optional_color(
        ColorPickerTarget::Slot("text.color"),
        Some("#FF0000"),
    );
    assert_eq!((st.r, st.g, st.b), (255, 0, 0));
    assert_eq!(st.hex_text, "#FF0000");
    assert!((st.h - 0.0).abs() < 1e-3);
    assert!((st.s - 100.0).abs() < 1e-3);
    assert!((st.l - 50.0).abs() < 1e-3);

    st.set_from_hsl(120.0, 100.0, 50.0);
    assert_eq!((st.r, st.g, st.b), (0, 255, 0));
    assert_eq!(st.selected_hex_no_hash(), "00FF00");

    assert!(!st.set_from_hex("bad"));
    assert!(st.set_from_hex("1F4E79"));
    assert_eq!((st.r, st.g, st.b), (0x1F, 0x4E, 0x79));

    assert_eq!(nearest_highlight_token(250, 250, 10), "yellow");
    assert_eq!(nearest_highlight_token(250, 10, 10), "red");
    assert_eq!(nearest_highlight_token(10, 10, 250), "blue");
}

#[test]
fn hex_channel_and_shorthand_parsers_handle_hash_prefixes_and_bounds() {
    assert_eq!(super::parse_color_channel_u8("#ff"), Some(255));
    assert_eq!(super::parse_color_channel_u8("#FF"), Some(255));
    assert_eq!(super::parse_color_channel_u8(" #0a "), Some(10));
    assert_eq!(super::parse_color_channel_u8("#f"), Some(15));
    assert_eq!(super::parse_color_channel_u8("#00"), Some(0));
    assert_eq!(super::parse_color_channel_u8("200"), Some(200));
    assert_eq!(super::parse_color_channel_u8("#1ff"), None);
    assert_eq!(super::parse_color_channel_u8("256"), None);
    assert_eq!(super::parse_color_channel_u8("#"), None);

    assert_eq!(super::parse_color_channel_f32("#ff", 360.0), Some(255.0));
    assert_eq!(super::parse_color_channel_f32("#64", 100.0), Some(100.0));
    assert_eq!(super::parse_color_channel_f32("#ff", 100.0), None);

    assert_eq!(parse_hex_rgb("#f0a"), Some((0xFF, 0x00, 0xAA)));
    assert_eq!(parse_hex_rgb("#abc"), Some((0xAA, 0xBB, 0xCC)));
    assert_eq!(parse_hex_rgb("abc"), None);
}

#[test]
fn channel_fraction_maps_and_clamps_all_channels() {
    let mut st = ColorPickerDialogState {
        r: 0,
        g: 128,
        b: 255,
        h: -15.0,
        s: -5.0,
        l: -20.0,
        ..ColorPickerDialogState::default()
    };
    assert_eq!(channel_fraction(&st, ColorChannel::Red), 0.0);
    assert!((channel_fraction(&st, ColorChannel::Green) - (128.0 / 255.0)).abs() < 1e-5);
    assert_eq!(channel_fraction(&st, ColorChannel::Blue), 1.0);
    assert_eq!(channel_fraction(&st, ColorChannel::Hue), 0.0);
    assert_eq!(channel_fraction(&st, ColorChannel::Saturation), 0.0);
    assert_eq!(channel_fraction(&st, ColorChannel::Lightness), 0.0);

    st.h = 180.0;
    st.s = 50.0;
    st.l = 50.0;
    assert!((channel_fraction(&st, ColorChannel::Hue) - 0.5).abs() < 1e-5);
    assert!((channel_fraction(&st, ColorChannel::Saturation) - 0.5).abs() < 1e-5);
    assert!((channel_fraction(&st, ColorChannel::Lightness) - 0.5).abs() < 1e-5);

    st.h = 420.0;
    st.s = 150.0;
    st.l = 200.0;
    assert_eq!(channel_fraction(&st, ColorChannel::Hue), 1.0);
    assert_eq!(channel_fraction(&st, ColorChannel::Saturation), 1.0);
    assert_eq!(channel_fraction(&st, ColorChannel::Lightness), 1.0);
}

#[test]
fn color_picker_two_column_layout_fits_dialog_bounds() {
    // Left sub-row: swatch comparison block + 12px gap + hex input fits under SV square.
    let preview_row_w = COLOR_PICKER_SWATCH_BLOCK_WIDTH_PX + 12.0 + COLOR_PICKER_HEX_INPUT_WIDTH_PX;
    assert!(preview_row_w <= COLOR_PICKER_SV_WIDTH_PX);

    // Horizontal fit: 40px dialog padding + left col + col gap + min right col.
    let right_min_w = COLOR_PICKER_CHANNEL_LABEL_WIDTH_PX
        + 8.0
        + COLOR_PICKER_CHANNEL_BAR_MIN_WIDTH_PX
        + 8.0
        + COLOR_PICKER_CHANNEL_INPUT_WIDTH_PX;
    let min_total_w = 40.0 + COLOR_PICKER_SV_WIDTH_PX + COLOR_PICKER_COLUMN_GAP_PX + right_min_w;
    assert!(min_total_w <= COLOR_PICKER_DIALOG_WIDTH_PX);

    // Vertical fit: both columns plus body padding, footer, and optional error banner.
    let left_col_h = COLOR_PICKER_SV_HEIGHT_PX + 12.0 + 60.0;
    let per_section_h = 24.0 + 3.0 * 39.2 + 3.0 * 6.0;
    let right_col_h = 2.0 * per_section_h + 12.0;
    let chrome_and_error_h = 24.0 + 64.0 + 50.0;
    assert!(left_col_h + chrome_and_error_h <= COLOR_PICKER_DIALOG_HEIGHT_PX);
    assert!(right_col_h + chrome_and_error_h <= COLOR_PICKER_DIALOG_HEIGHT_PX);
}

#[test]
fn apply_hex_to_dialog_field_updates_find_and_replace_colors() {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_i18n::{Locale, catalog};
    use serde_json::json;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "alpha beta" }),
        ))
        .expect("insert text");

    let mut host = super::super::DialogHost::default();
    host.find_replace.find_text = "alpha".to_owned();
    assert_eq!(
        host.find_replace
            .execute_find(&mut session, catalog(Locale::En))
            .expect("find"),
        1
    );
    assert!(!host.find_replace.matches.is_empty());

    super::apply_hex_to_dialog_field(&mut host, "find.rep_color", "1F4E79");
    assert_eq!(
        host.find_replace.replace_format.color_hex.as_deref(),
        Some("1F4E79")
    );
    assert_eq!(host.find_replace.replace_color_text, "1F4E79");
    assert_eq!(host.find_replace.matches.len(), 1);

    super::apply_hex_to_dialog_field(&mut host, "find.fmt_color", "C00000");
    assert_eq!(
        host.find_replace.find_format.color_hex.as_deref(),
        Some("C00000")
    );
    assert_eq!(host.find_replace.find_color_text, "C00000");
    assert!(host.find_replace.matches.is_empty());

    super::apply_hex_to_dialog_field(&mut host, "barcode.fg_hex", "112233");
    assert_eq!(host.barcode.fg_hex_text, "112233");
    host.barcode.transparent_bg = true;
    super::apply_hex_to_dialog_field(&mut host, "barcode.bg_hex", "AABBCC");
    assert!(!host.barcode.transparent_bg);
    assert_eq!(host.barcode.bg_hex_text, "AABBCC");
    super::apply_hex_to_dialog_field(&mut host, "insert_table.border_color", "445566");
    assert_eq!(host.insert_table.border_color_hex, "445566");
}
