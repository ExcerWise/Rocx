use std::cell::RefCell;
use std::sync::Arc;

use gpui_kit::component::ThemeMode;
use gpui_kit::{
    AssetSource as _, Bounds, DevicePixels, Size, SvgRenderer, SvgSize, WindowAppearance,
    WindowBounds, WindowDecorations, point, px, size,
};

use super::{
    SPLASH_HEIGHT_PX, SPLASH_LOGO_RASTER_HEIGHT_PX, SPLASH_LOGO_RASTER_WIDTH_PX,
    SPLASH_MIN_DURATION_MS, SPLASH_WIDTH_PX, SplashTransitionState,
    splash_window_options_for_bounds,
};
use crate::branding::{BASIC_LOGO_ASSET_PATH, DARKMODE_BASIC_LOGO_ASSET_PATH, RocxAssets};

#[test]
fn splash_transition_is_idempotent_and_orders_main_before_close() {
    assert!((SPLASH_WIDTH_PX - 540.0).abs() < f32::EPSILON);
    assert!((SPLASH_HEIGHT_PX - 250.0).abs() < f32::EPSILON);
    assert_eq!(SPLASH_MIN_DURATION_MS, 900);

    let mut transition = SplashTransitionState::default();
    assert!(!transition.is_dismissed());

    let events: RefCell<Vec<&'static str>> = RefCell::new(Vec::new());
    // Simultaneous triggers: timer + mouse click + Escape key.
    assert!(transition.complete_handoff(
        || events.borrow_mut().push("open_main"),
        || events.borrow_mut().push("close_splash"),
    ));
    assert!(transition.is_dismissed());
    assert!(!transition.begin_handoff());
    assert!(!transition.complete_handoff(
        || events.borrow_mut().push("open_main_click"),
        || events.borrow_mut().push("close_splash_click"),
    ));
    assert!(!transition.complete_handoff(
        || events.borrow_mut().push("open_main_escape"),
        || events.borrow_mut().push("close_splash_escape"),
    ));
    assert_eq!(events.into_inner(), vec!["open_main", "close_splash"]);

    let bounds = Bounds::new(
        point(px(120.0), px(80.0)),
        size(px(SPLASH_WIDTH_PX), px(SPLASH_HEIGHT_PX)),
    );
    let options = splash_window_options_for_bounds(bounds);
    assert_eq!(options.window_bounds, Some(WindowBounds::Windowed(bounds)));
    assert!(options.titlebar.is_none());
    assert_eq!(options.window_decorations, Some(WindowDecorations::Client));
    assert!(!options.is_resizable);
    assert!(!options.is_minimizable);
    assert!(options.focus);
    assert!(options.show);
}

#[cfg(not(target_os = "macos"))]
fn verify_brand_theme_and_2x_logos_in_app(cx: &mut gpui_kit::App) {
    use gpui_kit::component::Theme;

    use crate::branding::{render_brand_logo, should_use_dark_branding};

    gpui_kit::init(cx);
    assert!(
        !should_use_dark_branding(cx),
        "gpui_kit::init resets ThemeMode to Light before appearance sync"
    );

    Theme::change(WindowAppearance::Dark, None, cx);
    assert!(should_use_dark_branding(cx));
    let dark_logo = render_brand_logo(
        should_use_dark_branding(cx),
        SPLASH_LOGO_RASTER_WIDTH_PX,
        SPLASH_LOGO_RASTER_HEIGHT_PX,
        cx,
    )
    .expect("render 2x dark brand logo");

    Theme::change(WindowAppearance::Light, None, cx);
    assert!(!should_use_dark_branding(cx));
    let light_logo = render_brand_logo(
        should_use_dark_branding(cx),
        SPLASH_LOGO_RASTER_WIDTH_PX,
        SPLASH_LOGO_RASTER_HEIGHT_PX,
        cx,
    )
    .expect("render 2x light brand logo");

    assert_eq!(
        light_logo.size(0),
        Size::new(DevicePixels(880), DevicePixels(352))
    );
    assert_eq!(
        dark_logo.size(0),
        Size::new(DevicePixels(880), DevicePixels(352))
    );
    assert_ne!(light_logo.as_bytes(0), dark_logo.as_bytes(0));
    let light_cached = render_brand_logo(false, 880, 352, cx).expect("cached light logo");
    assert!(Arc::ptr_eq(&light_logo, &light_cached));

    // Flip mode away from the system appearance and confirm sync_system_appearance restores it.
    let system_dark = ThemeMode::from(cx.window_appearance()).is_dark();
    let opposite = if system_dark {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    };
    Theme::change(opposite, None, cx);
    assert_eq!(should_use_dark_branding(cx), !system_dark);
    Theme::sync_system_appearance(None, cx);
    assert_eq!(should_use_dark_branding(cx), system_dark);
}

#[test]
fn splash_theme_mode_and_appearance_select_distinct_2x_brand_logos() {
    assert_eq!(SPLASH_LOGO_RASTER_WIDTH_PX, 880);
    assert_eq!(SPLASH_LOGO_RASTER_HEIGHT_PX, 352);
    assert!(!ThemeMode::from(WindowAppearance::Light).is_dark());
    assert!(!ThemeMode::from(WindowAppearance::VibrantLight).is_dark());
    assert!(ThemeMode::from(WindowAppearance::Dark).is_dark());
    assert!(ThemeMode::from(WindowAppearance::VibrantDark).is_dark());

    let assets = RocxAssets;
    let light_svg = assets
        .load(BASIC_LOGO_ASSET_PATH)
        .expect("load light logo")
        .expect("light logo bytes");
    let dark_svg = assets
        .load(DARKMODE_BASIC_LOGO_ASSET_PATH)
        .expect("load dark logo")
        .expect("dark logo bytes");
    assert_ne!(light_svg.as_ref(), dark_svg.as_ref());

    let renderer = SvgRenderer::new(Arc::new(RocxAssets));
    let expected_size = SvgSize::ExactSize(Size::new(DevicePixels(880), DevicePixels(352)));
    let light_raster = renderer
        .render_parsed(
            &renderer.parse_svg(&light_svg).expect("parse light svg"),
            expected_size,
        )
        .expect("render 880x352 light svg");
    let dark_raster = renderer
        .render_parsed(
            &renderer.parse_svg(&dark_svg).expect("parse dark svg"),
            expected_size,
        )
        .expect("render 880x352 dark svg");
    assert_ne!(light_raster.as_bytes(0), dark_raster.as_bytes(0));

    #[cfg(not(target_os = "macos"))]
    gpui_kit::platform::headless()
        .with_assets(RocxAssets)
        .run(|cx: &mut gpui_kit::App| {
            verify_brand_theme_and_2x_logos_in_app(cx);
            crate::ui::theme::tests::verify_apply_ui_theme_preference_in_app(cx);
            // GPUI on Windows cannot restart a second headless runtime in this process.
            crate::ui::dialogs::verify_dialog_builders_in_app(cx);
            // Linux starts calloop after this callback and clears any earlier stop request.
            cx.spawn(async |cx| cx.update(|cx| cx.quit())).detach();
        });
}
