use super::{
    emu_to_hwpunit, format_hwpx_color, half_pt_to_hwpunit, hwpunit_to_emu, hwpunit_to_half_pt,
    hwpunit_to_twips, parse_hwpx_color, twips_to_hwpunit,
};

#[test]
fn twips_conversions_round_and_clamp() {
    assert_eq!(twips_to_hwpunit(0), 0);
    assert_eq!(twips_to_hwpunit(1440), 7200);
    assert_eq!(twips_to_hwpunit(-240), -1200);

    assert_eq!(hwpunit_to_twips(0), 0);
    assert_eq!(hwpunit_to_twips(2), 0);
    assert_eq!(hwpunit_to_twips(3), 1);
    assert_eq!(hwpunit_to_twips(7), 1);
    assert_eq!(hwpunit_to_twips(8), 2);
    assert_eq!(hwpunit_to_twips(-2), 0);
    assert_eq!(hwpunit_to_twips(-3), -1);
    assert_eq!(hwpunit_to_twips(-8), -2);
    assert_eq!(hwpunit_to_twips(7200), 1440);

    assert_eq!(hwpunit_to_twips(i64::MAX), i32::MAX);
    assert_eq!(hwpunit_to_twips(i64::MIN), i32::MIN);
    assert_eq!(hwpunit_to_twips(twips_to_hwpunit(i32::MAX)), i32::MAX);
    assert_eq!(hwpunit_to_twips(twips_to_hwpunit(i32::MIN)), i32::MIN);
}

#[test]
fn half_pt_conversions_round_and_clamp_non_negative() {
    assert_eq!(half_pt_to_hwpunit(0), 0);
    assert_eq!(half_pt_to_hwpunit(20), 1000); // 10 pt
    assert_eq!(half_pt_to_hwpunit(24), 1200); // 12 pt

    assert_eq!(hwpunit_to_half_pt(-500), 0);
    assert_eq!(hwpunit_to_half_pt(0), 0);
    assert_eq!(hwpunit_to_half_pt(24), 0);
    assert_eq!(hwpunit_to_half_pt(25), 1);
    assert_eq!(hwpunit_to_half_pt(74), 1);
    assert_eq!(hwpunit_to_half_pt(75), 2);
    assert_eq!(hwpunit_to_half_pt(1000), 20);
    assert_eq!(hwpunit_to_half_pt(i64::MAX), u32::MAX);
}

#[test]
fn emu_conversions_round_and_saturate() {
    assert_eq!(hwpunit_to_emu(0), 0);
    assert_eq!(hwpunit_to_emu(7200), 914_400); // 1 inch
    assert_eq!(hwpunit_to_emu(-10), -1270);
    assert_eq!(hwpunit_to_emu(i64::MAX), i64::MAX);
    assert_eq!(hwpunit_to_emu(i64::MIN), i64::MIN);

    assert_eq!(emu_to_hwpunit(0), 0);
    assert_eq!(emu_to_hwpunit(63), 0);
    assert_eq!(emu_to_hwpunit(64), 1);
    assert_eq!(emu_to_hwpunit(127), 1);
    assert_eq!(emu_to_hwpunit(914_400), 7200);
    assert_eq!(emu_to_hwpunit(-63), 0);
    assert_eq!(emu_to_hwpunit(-64), -1);
    assert_eq!(emu_to_hwpunit(-127), -1);
    assert_eq!(emu_to_hwpunit(i64::MAX), i64::MAX / 127);
    assert_eq!(emu_to_hwpunit(i64::MIN), i64::MIN / 127);
}

#[test]
fn color_parsing_and_formatting_handle_hex_shorthand_and_none() {
    assert_eq!(parse_hwpx_color("#1f4e79"), Some("1F4E79".to_owned()));
    assert_eq!(parse_hwpx_color("  #aBc "), Some("AABBCC".to_owned()));
    assert_eq!(parse_hwpx_color("00ff88"), Some("00FF88".to_owned()));
    assert_eq!(parse_hwpx_color("none"), None);
    assert_eq!(parse_hwpx_color("NONE"), None);
    assert_eq!(parse_hwpx_color("auto"), None);
    assert_eq!(parse_hwpx_color(""), None);
    assert_eq!(parse_hwpx_color("#12345"), None);
    assert_eq!(parse_hwpx_color("#GGGGGG"), None);
    assert_eq!(parse_hwpx_color("#12"), None);

    assert_eq!(format_hwpx_color(Some("1f4e79")), "#1F4E79");
    assert_eq!(format_hwpx_color(Some("#abc")), "#AABBCC");
    assert_eq!(format_hwpx_color(Some("none")), "none");
    assert_eq!(format_hwpx_color(Some("auto")), "none");
    assert_eq!(format_hwpx_color(None), "none");
}
