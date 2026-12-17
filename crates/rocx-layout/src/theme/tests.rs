use rocx_store::{DRAWINGML_NS, WML_NS};
use sha2::{Digest, Sha256};

use super::{RgbColor, ThemeCatalog, ThemeColorSlot, apply_theme_tint_shade};
use crate::tests::build_test_pkg;

#[test]
fn rgb_color_slots_fonts_and_hsl_tint_shade_edge_cases() {
    assert_eq!(
        RgbColor::from_hex("1A2B3C"),
        Some(RgbColor::new(0x1A, 0x2B, 0x3C))
    );
    assert_eq!(RgbColor::from_hex("#1A2B3C"), None);
    assert_eq!(RgbColor::from_hex("auto"), None);
    assert_eq!(RgbColor::from_hex("ZZZZZZ"), None);
    assert_eq!(RgbColor::new(0xAB, 0x05, 0xFF).to_hex(), "AB05FF");

    assert_eq!(
        ThemeColorSlot::from_scheme_name("folHlink"),
        Some(ThemeColorSlot::FolHlink)
    );
    assert_eq!(ThemeColorSlot::from_scheme_name("bogus"), None);
    assert_eq!(
        ThemeColorSlot::from_mapping_value("hyperlink"),
        Some(ThemeColorSlot::Hlink)
    );
    assert_eq!(ThemeColorSlot::from_mapping_value("unknown"), None);

    let grey = RgbColor::new(128, 128, 128);
    assert_eq!(apply_theme_tint_shade(grey, None, None), grey);
    assert!(apply_theme_tint_shade(grey, Some("80"), None).r > grey.r);
    assert!(apply_theme_tint_shade(grey, None, Some("80")).r < grey.r);
    let red = RgbColor::new(220, 40, 20);
    let green = RgbColor::new(20, 220, 40);
    let blue = RgbColor::new(20, 40, 220);
    assert!(apply_theme_tint_shade(red, Some("20"), None).r > red.r);
    assert_eq!(apply_theme_tint_shade(red, Some("FF"), None), red);
    assert_eq!(
        apply_theme_tint_shade(green, None, Some("00")),
        RgbColor::new(0, 0, 0)
    );
    assert_eq!(apply_theme_tint_shade(blue, Some("invalid"), None), blue);

    let theme_xml = format!(
        r#"<a:theme xmlns:a="{DRAWINGML_NS}"><a:themeElements>
                <a:clrScheme name="T"><a:dk1><a:srgbClr val="010203"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:accent6><a:srgbClr val="102030"/></a:accent6><a:hlink><a:srgbClr val="0000FF"/></a:hlink></a:clrScheme>
                <a:fontScheme name="T"><a:majorFont><a:latin typeface="Aptos Display"/><a:ea typeface="MS Mincho"/><a:cs typeface="Arial"/></a:majorFont><a:minorFont><a:latin typeface="Aptos"/><a:ea typeface="Meiryo"/><a:cs typeface="Tahoma"/></a:minorFont></a:fontScheme>
            </a:themeElements></a:theme>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, Some(&theme_xml), None);
    let cat = ThemeCatalog::from_package(&pkg);
    assert_eq!(cat.resolve_font("+mj-lt"), Some("Aptos Display"));
    assert_eq!(cat.resolve_font("+mn-ea"), Some("Meiryo"));
    assert_eq!(cat.resolve_font("+mj-cs"), Some("Arial"));
    assert_eq!(cat.resolve_font("bad"), None);
    assert!(
        cat.resolve_color_with_modifiers("accent6", Some("80"), None)
            .is_some()
    );
    assert!(ThemeCatalog::default().resolve_color("accent1").is_none());

    let mut h = Sha256::new();
    cat.update_hash(&mut h);
    assert_ne!(h.finalize().as_slice(), [0u8; 32]);
}

#[test]
fn fmt_scheme_hsl_sys_colors_and_all_color_transforms() {
    use crate::theme_fmt::{ColorTransformOp, ThemeFmtFill, apply_color_transforms};

    let theme_xml = format!(
        r#"<a:theme xmlns:a="{DRAWINGML_NS}"><a:themeElements>
                <a:clrScheme name="T">
                    <a:dk1><a:sysClr val="highlight" lastClr="0078D7"/></a:dk1>
                    <a:lt1><a:sysClr val="window"/></a:lt1>
                    <a:dk2><a:hslClr hue="7200000" sat="100000" lum="50000"/></a:dk2>
                    <a:lt2><a:sysClr val="infoBk"/></a:lt2>
                    <a:accent1><a:srgbClr val="4472C4"/></a:accent1>
                </a:clrScheme>
                <a:fontScheme name="T"><a:majorFont><a:latin typeface="Calibri"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme>
                <a:fmtScheme name="Office">
                    <a:fillStyleLst>
                        <a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
                        <a:gradFill><a:gsLst><a:gs pos="0"><a:schemeClr val="phClr"><a:tint val="50000"/></a:schemeClr></a:gs><a:gs pos="100000"><a:schemeClr val="phClr"><a:shade val="50000"/></a:schemeClr></a:gs></a:gsLst><a:lin ang="5400000"/></a:gradFill>
                    </a:fillStyleLst>
                    <a:lnStyleLst>
                        <a:ln w="12700" cap="rnd" cmpd="dbl"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="dash"/><a:round/></a:ln>
                    </a:lnStyleLst>
                    <a:effectStyleLst>
                        <a:effectStyle><a:effectLst><a:outerShdw blurRad="38100" dist="25400" dir="2700000"><a:srgbClr val="000000"><a:alpha val="40000"/></a:srgbClr></a:outerShdw></a:effectLst></a:effectStyle>
                    </a:effectStyleLst>
                    <a:bgFillStyleLst>
                        <a:pattFill prst="pct25"><a:fgClr><a:schemeClr val="phClr"/></a:fgClr><a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr></a:pattFill>
                    </a:bgFillStyleLst>
                </a:fmtScheme>
            </a:themeElements></a:theme>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, Some(&theme_xml), None);
    let cat = ThemeCatalog::from_package(&pkg);

    assert_eq!(
        cat.resolve_color("dk1"),
        Some(RgbColor::new(0x00, 0x78, 0xD7))
    );
    assert_eq!(
        cat.resolve_color("lt1"),
        Some(RgbColor::new(0xFF, 0xFF, 0xFF))
    );
    // Hue 120deg (7_200_000 / 60_000), Sat 100%, Lum 50% -> pure green (0, 255, 0)
    assert_eq!(
        cat.resolve_color("dk2"),
        Some(RgbColor::new(0x00, 0xFF, 0x00))
    );

    let ph = Some((RgbColor::new(0x44, 0x72, 0xC4), 0.9));
    let Some(ThemeFmtFill::Solid(entry)) = cat.fmt_scheme().fill_by_idx(1) else {
        panic!("expected fill index 1");
    };
    assert_eq!(entry.resolve(&cat, ph), ph);
    assert!(matches!(
        cat.fmt_scheme().fill_by_idx(2),
        Some(ThemeFmtFill::LinearGrad { .. })
    ));
    assert!(matches!(
        cat.fmt_scheme().fill_by_idx(1001),
        Some(ThemeFmtFill::Pattern { .. })
    ));
    assert!(cat.fmt_scheme().fill_by_idx(0).is_none());
    assert_eq!(
        cat.fmt_scheme().line_by_idx(1).map(|l| l.width_emu),
        Some(12700)
    );
    assert!(
        cat.fmt_scheme()
            .effect_by_idx(1)
            .and_then(|e| e.outer_shadow.as_ref())
            .is_some()
    );

    // Exercise remaining ColorTransformOp variants including inv, comp, gray, gamma, invGamma, red/green/blue, hue/sat/lum, alpha.
    let ops = [
        ColorTransformOp::Hue(14_400_000),
        ColorTransformOp::HueOff(1_800_000),
        ColorTransformOp::HueMod(50_000),
        ColorTransformOp::Sat(80_000),
        ColorTransformOp::SatOff(5_000),
        ColorTransformOp::SatMod(90_000),
        ColorTransformOp::Lum(50_000),
        ColorTransformOp::LumOff(5_000),
        ColorTransformOp::LumMod(90_000),
        ColorTransformOp::Comp,
        ColorTransformOp::Red(50_000),
        ColorTransformOp::RedOff(10_000),
        ColorTransformOp::RedMod(80_000),
        ColorTransformOp::Green(40_000),
        ColorTransformOp::GreenOff(10_000),
        ColorTransformOp::GreenMod(120_000),
        ColorTransformOp::Blue(60_000),
        ColorTransformOp::BlueOff(-5_000),
        ColorTransformOp::BlueMod(90_000),
        ColorTransformOp::Gamma,
        ColorTransformOp::InvGamma,
        ColorTransformOp::Inv,
        ColorTransformOp::Gray,
        ColorTransformOp::Alpha(80_000),
        ColorTransformOp::AlphaOff(-10_000),
        ColorTransformOp::AlphaMod(50_000),
    ];
    let (out_rgb, out_alpha) = apply_color_transforms(RgbColor::new(100, 150, 200), 1.0, &ops);
    assert_eq!(out_rgb.r, out_rgb.g);
    assert_eq!(out_rgb.g, out_rgb.b);
    assert!((out_alpha - 0.35).abs() < 1e-4);
    assert_eq!(
        cat.resolve_color("lt2"),
        Some(RgbColor::new(0xFF, 0xFF, 0xE1))
    );
}
