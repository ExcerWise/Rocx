use gpui_kit::component::Theme;

use super::{ChromeUiTokens, DocumentSurfaceTokens, euro_office_theme_configs};

#[test]
fn euro_office_theme_configs_parse_and_soften_dark_mode_contrast() {
    let (light, dark) = euro_office_theme_configs();
    assert!(!light.mode.is_dark());
    assert!(dark.mode.is_dark());

    let mut dark_theme = Theme::default();
    dark_theme.apply_config(&dark);
    assert!(
        dark_theme.background.l >= 0.17 && dark_theme.background.l <= 0.25,
        "dark window background lightness should stay softened around #333333, got {}",
        dark_theme.background.l
    );
    assert!(
        dark_theme.foreground.l >= 0.72 && dark_theme.foreground.l <= 0.88,
        "dark foreground lightness should stay softened around #D4D4D4, got {}",
        dark_theme.foreground.l
    );
    let dark_primary = dark_theme.primary.to_rgb();
    assert!(
        dark_primary.b > dark_primary.r,
        "dark primary should remain Euro-Office steel-blue, got {dark_primary:?}"
    );

    let mut light_theme = Theme::default();
    light_theme.apply_config(&light);
    assert!(light_theme.background.l >= 0.90);
    let light_primary = light_theme.primary.to_rgb();
    assert!(light_primary.b > light_primary.r);

    let surface_dark = DocumentSurfaceTokens::for_surface(true, false);
    assert!(surface_dark.paper_bg.l > 0.99);
    assert!(surface_dark.workspace_bg.l >= 0.25 && surface_dark.workspace_bg.l <= 0.40);

    let chrome_dark = ChromeUiTokens::for_dark_mode(true);
    assert!(chrome_dark.qat_bg.l >= 0.14 && chrome_dark.qat_bg.l <= 0.22);
    assert!(chrome_dark.ribbon_strip_bg.l > chrome_dark.qat_bg.l);

    let chrome_hc = ChromeUiTokens::for_theme(true, true);
    assert!(chrome_hc.qat_bg.l < 0.01);
    assert!(chrome_hc.ribbon_border.l > chrome_dark.ribbon_border.l);
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn verify_apply_ui_theme_preference_in_app(cx: &mut gpui_kit::App) {
    use gpui_kit::component::ActiveTheme as _;
    use rocx_contracts::UiThemePreference;

    use super::apply_ui_theme_preference;

    super::install_euro_office_theme(cx);

    apply_ui_theme_preference(UiThemePreference::Light, cx);
    assert!(!cx.theme().is_dark());
    assert_eq!(cx.theme().theme_name().as_ref(), "Euro-Office Light");
    assert_eq!(
        cx.theme().scrollbar_mode,
        gpui_kit::component::scroll::ScrollbarMode::Always
    );
    assert!(cx.theme().background.l >= 0.90);

    apply_ui_theme_preference(UiThemePreference::Dark, cx);
    assert!(cx.theme().is_dark());
    assert_eq!(cx.theme().theme_name().as_ref(), "Euro-Office Dark");
    assert_eq!(
        cx.theme().scrollbar_mode,
        gpui_kit::component::scroll::ScrollbarMode::Always
    );
    let soft_dark_bg_l = cx.theme().background.l;
    assert!((0.17..=0.25).contains(&soft_dark_bg_l));

    apply_ui_theme_preference(UiThemePreference::HighContrastDark, cx);
    assert!(cx.theme().is_dark());
    assert_eq!(
        cx.theme().theme_name().as_ref(),
        "Euro-Office Contrast Dark"
    );
    assert_eq!(
        cx.theme().scrollbar_mode,
        gpui_kit::component::scroll::ScrollbarMode::Always
    );
    assert!(cx.theme().background.l < soft_dark_bg_l);
    assert!(cx.theme().foreground.l > 0.98);

    apply_ui_theme_preference(UiThemePreference::System, cx);
    assert_eq!(
        cx.theme().scrollbar_mode,
        gpui_kit::component::scroll::ScrollbarMode::Always
    );
    assert_ne!(
        cx.theme().theme_name().as_ref(),
        "Euro-Office Contrast Dark"
    );
}

#[test]
fn independent_ui_scale_updates_chrome_rem_without_mutating_canvas_zoom() {
    use rocx_commands::{EditorSession, SessionConfig, execute_slot};
    use rocx_contracts::UiScale;
    use serde_json::json;

    use crate::ui::canvas::DocumentViewportGeometry;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let layout = session.ensure_layout().expect("layout").clone();
    let initial_zoom = session.zoom();
    let baseline_geom = DocumentViewportGeometry::from_layout(&layout, 1024.0, initial_zoom, 1.0);

    for (factor, exp_rem, exp_font) in [
        (0.75_f32, 12.0_f32, 10.5_f32),
        (1.25_f32, 20.0_f32, 17.5_f32),
        (1.50_f32, 24.0_f32, 21.0_f32),
        (2.00_f32, 32.0_f32, 28.0_f32),
    ] {
        let scale = UiScale::new(factor).expect("valid ui scale");
        let (rem_px, font_px) = super::ui_scale_rem_and_font_size_px(scale);
        assert!((rem_px - exp_rem).abs() < 1e-4);
        assert!((font_px - exp_font).abs() < 1e-4);

        execute_slot(&mut session, "view.uiScale", Some(json!(factor))).expect("set ui scale");
        assert!((session.ui_scale().factor() - factor).abs() < 1e-4);
        assert!((session.zoom() - initial_zoom).abs() < 1e-9);

        let geom = DocumentViewportGeometry::from_layout(&layout, 1024.0, session.zoom(), 1.0);
        assert_eq!(geom.pages, baseline_geom.pages);
        assert!((geom.zoom - baseline_geom.zoom).abs() < 1e-9);
    }
}

#[test]
fn issue4_hf_inactive_dim_token_differs_from_paper_bg() {
    for dark in [false, true] {
        let tokens = super::DocumentSurfaceTokens::for_surface(dark, dark);
        assert!(tokens.hf_inactive_dim.a > 0.2);
        assert!((tokens.hf_inactive_dim.l - tokens.paper_bg.l).abs() > 0.1);
    }
}

fn relative_luminance(color: gpui_kit::Hsla) -> f32 {
    let rgb = color.to_rgb();
    let linear = |c: f32| {
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b)
}

fn contrast_ratio(a: gpui_kit::Hsla, b: gpui_kit::Hsla) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[test]
fn status_banner_tokens_are_distinct_and_meet_aa_contrast_on_qat_bg() {
    use crate::state::StatusBannerKind;

    for (is_dark, high_contrast) in [(false, false), (true, false), (true, true)] {
        let tokens = ChromeUiTokens::for_theme(is_dark, high_contrast);
        let err = tokens.status_banner_fg(StatusBannerKind::Error);
        let warn = tokens.status_banner_fg(StatusBannerKind::Warning);
        let ok = tokens.status_banner_fg(StatusBannerKind::Success);

        assert_ne!(err, warn);
        assert_ne!(warn, ok);
        assert_ne!(err, ok);

        let err_rgb = err.to_rgb();
        let warn_rgb = warn.to_rgb();
        let ok_rgb = ok.to_rgb();
        assert!(
            err_rgb.r > err_rgb.g && err_rgb.r > err_rgb.b,
            "error must be red"
        );
        assert!(
            warn_rgb.r > warn_rgb.g && warn_rgb.g > warn_rgb.b,
            "warning must be orange"
        );
        assert!(
            ok_rgb.g > ok_rgb.r && ok_rgb.g > ok_rgb.b,
            "success must be green"
        );

        for (name, fg) in [("error", err), ("warning", warn), ("success", ok)] {
            let ratio = contrast_ratio(fg, tokens.qat_bg);
            assert!(
                ratio >= 4.5,
                "{name} contrast on qat_bg (dark={is_dark}, hc={high_contrast}) was {ratio:.2}:1"
            );
        }
    }
}
