#![forbid(unsafe_code)]

//! Borderless startup splashscreen window rendering full-color `Rocx` vector branding.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, FocusHandle, Focusable, FontWeight,
    ImageSource, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ObjectFit, ParentElement as _, Pixels, Render, RenderImage, Role,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Task, Window, WindowBounds,
    WindowDecorations, WindowOptions, div, img, px, size,
};

use crate::branding::{render_brand_logo, should_use_dark_branding};

/// Logical width of the centered borderless splashscreen window in pixels.
pub const SPLASH_WIDTH_PX: f32 = 540.0;

/// Logical height of the centered borderless splashscreen window in pixels.
pub const SPLASH_HEIGHT_PX: f32 = 250.0;

/// Minimum display duration for the startup splashscreen before automatic handoff in milliseconds.
pub const SPLASH_MIN_DURATION_MS: u64 = 900;

/// HiDPI 2x raster width in pixels for the startup splashscreen logo.
pub const SPLASH_LOGO_RASTER_WIDTH_PX: u32 = 880;

/// HiDPI 2x raster height in pixels for the startup splashscreen logo.
pub const SPLASH_LOGO_RASTER_HEIGHT_PX: u32 = 352;

const SPLASH_LOGO_LOGICAL_WIDTH_PX: f32 = 440.0;
const SPLASH_LOGO_LOGICAL_HEIGHT_PX: f32 = 176.0;

type SplashHandoffCallback = Box<dyn FnOnce(&mut App) + 'static>;

/// Idempotent one-shot transition state ensuring the splashscreen opens the main window at most once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SplashTransitionState {
    dismissed: bool,
}

impl SplashTransitionState {
    /// Attempts to claim the single splash-to-main handoff; returns `true` only on the first call.
    pub fn begin_handoff(&mut self) -> bool {
        if self.dismissed {
            return false;
        }
        self.dismissed = true;
        true
    }

    /// Returns `true` once the splashscreen handoff has been triggered.
    #[must_use]
    pub const fn is_dismissed(&self) -> bool {
        self.dismissed
    }

    /// Runs `open_main` strictly before `close_splash`, at most once across competing triggers.
    pub fn complete_handoff(
        &mut self,
        open_main: impl FnOnce(),
        close_splash: impl FnOnce(),
    ) -> bool {
        if !self.begin_handoff() {
            return false;
        }
        open_main();
        close_splash();
        true
    }
}

/// Builds centered, borderless, non-resizable [`WindowOptions`] for the startup splashscreen.
#[must_use]
pub fn splash_window_options(cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(SPLASH_WIDTH_PX), px(SPLASH_HEIGHT_PX)), cx);
    splash_window_options_for_bounds(bounds)
}

#[must_use]
fn splash_window_options_for_bounds(bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: true,
        show: true,
        is_resizable: false,
        is_minimizable: false,
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

/// Borderless startup splashscreen view displaying full-color `Rocx` vector branding.
pub struct SplashscreenView {
    focus_handle: FocusHandle,
    cached_logo: Option<(bool, Arc<RenderImage>)>,
    transition: SplashTransitionState,
    on_handoff: Option<SplashHandoffCallback>,
    initial_focus_set: bool,
    _timer_task: Task<()>,
}

impl SplashscreenView {
    /// Creates the splashscreen view, pre-caches the theme-matched SVG logo, and arms the handoff timer.
    #[must_use]
    pub fn new(
        on_handoff: Option<SplashHandoffCallback>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let is_dark = should_use_dark_branding(cx);
        let cached_logo = render_brand_logo(
            is_dark,
            SPLASH_LOGO_RASTER_WIDTH_PX,
            SPLASH_LOGO_RASTER_HEIGHT_PX,
            cx,
        )
        .map(|image| (is_dark, image));

        let window_handle = window.window_handle();
        let timer_task = cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SPLASH_MIN_DURATION_MS))
                .await;
            cx.update(|app| {
                let _ = window_handle.update(app, |_, window, app| {
                    let _ = weak.update(app, |view, cx| {
                        view.trigger_handoff(window, cx);
                    });
                });
            });
        });

        Self {
            focus_handle,
            cached_logo,
            transition: SplashTransitionState::default(),
            on_handoff,
            initial_focus_set: false,
            _timer_task: timer_task,
        }
    }

    fn resolve_logo(&mut self, cx: &App) -> Option<Arc<RenderImage>> {
        let is_dark = should_use_dark_branding(cx);
        if let Some((cached_dark, image)) = self.cached_logo.as_ref()
            && *cached_dark == is_dark
        {
            return Some(Arc::clone(image));
        }

        let rendered = render_brand_logo(
            is_dark,
            SPLASH_LOGO_RASTER_WIDTH_PX,
            SPLASH_LOGO_RASTER_HEIGHT_PX,
            cx,
        );
        if let Some(ref image) = rendered {
            self.cached_logo = Some((is_dark, Arc::clone(image)));
        }
        rendered
    }

    fn trigger_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on_handoff = &mut self.on_handoff;
        self.transition.complete_handoff(
            || {
                if let Some(handoff) = on_handoff.take() {
                    handoff(cx);
                }
            },
            || {
                window.remove_window();
            },
        );
    }
}

impl Focusable for SplashscreenView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SplashscreenView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.initial_focus_set {
            self.initial_focus_set = true;
            window.focus(&self.focus_handle, cx);
        }

        let logo = self.resolve_logo(cx);
        let version_caption = format!("Version {}", env!("CARGO_PKG_VERSION"));
        let logo_element = match logo {
            Some(image) => img(ImageSource::Render(image))
                .w(px(SPLASH_LOGO_LOGICAL_WIDTH_PX))
                .h(px(SPLASH_LOGO_LOGICAL_HEIGHT_PX))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .child("Rocx")
                .into_any_element(),
        };

        v_flex()
            .id("rocx-splash")
            .role(Role::Application)
            .aria_label("Rocx")
            .track_focus(&self.focus_handle)
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .px_6()
            .py_4()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .text_color(cx.theme().foreground)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _: &MouseDownEvent, window, cx| {
                    view.trigger_handoff(window, cx);
                }),
            )
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke.key;
                if key.eq_ignore_ascii_case("escape") || key.eq_ignore_ascii_case("esc") {
                    view.trigger_handoff(window, cx);
                }
            }))
            .child(logo_element)
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(version_caption),
            )
    }
}

/// Opens the centered borderless splashscreen and invokes `on_handoff` at most once before closing.
pub fn open_splash_and_handoff(
    cx: &mut App,
    on_handoff: impl FnOnce(&mut App) + 'static,
) -> gpui_kit::Result<AnyWindowHandle> {
    let options = splash_window_options(cx);
    let mut handoff_slot = Some(Box::new(on_handoff) as SplashHandoffCallback);
    let (handle, _) = gpui_kit::open_window(options, cx, move |window, cx| {
        let on_handoff = handoff_slot.take();
        cx.new(|cx| SplashscreenView::new(on_handoff, window, cx))
    })?;
    Ok(handle)
}

#[cfg(test)]
mod tests {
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
                cx.quit();
            });
    }
}
