//! Desktop chrome tokens, Euro-Office soft light/dark themes, and Word-faithful canvas surface tokens.

use std::rc::Rc;

use gpui_kit::component::scroll::ScrollbarMode;
use gpui_kit::component::{Theme, ThemeConfig, ThemeMode, ThemeSet};
use gpui_kit::{App, Hsla, Window, px, rgb};
use rocx_contracts::{UiScale, UiThemePreference};

const EURO_OFFICE_THEMES_JSON: &str = r##"{
  "name": "Euro-Office",
  "themes": [
    {
      "is_default": true,
      "name": "Euro-Office Light",
      "mode": "light",
      "radius": 4,
      "radius.lg": 6,
      "shadow": false,
      "colors": {
        "background": "#ffffff",
        "foreground": "#333333",
        "muted.background": "#f3f3f3",
        "muted.foreground": "#666666",
        "popover.background": "#ffffff",
        "popover.foreground": "#333333",
        "border": "#d4d4d4",
        "input.border": "#cccccc",
        "ring": "#4473ca",
        "accent.background": "#eaeaea",
        "accent.foreground": "#222222",
        "primary.background": "#446995",
        "primary.hover.background": "#365985",
        "primary.active.background": "#2b4a73",
        "primary.foreground": "#ffffff",
        "secondary.background": "#efefef",
        "secondary.hover.background": "#e5e5e5",
        "secondary.active.background": "#d9d9d9",
        "secondary.foreground": "#333333",
        "group_box.background": "#f7f7f7",
        "group_box.foreground": "#333333",
        "list.background": "#ffffff",
        "list.even.background": "#fafafa",
        "list.hover.background": "#eaeaea",
        "list.active.background": "#44699526",
        "list.active.border": "#446995",
        "list.highlight.foreground": "#446995",
        "sidebar.background": "#f3f3f3",
        "sidebar.border": "#dcdcdc",
        "sidebar.foreground": "#333333",
        "sidebar.accent.background": "#e5e5e5",
        "sidebar.accent.foreground": "#222222",
        "sidebar.primary.background": "#446995",
        "sidebar.primary.foreground": "#ffffff",
        "tab_bar.background": "#f3f3f3",
        "tab.background": "#00000000",
        "tab.foreground": "#555555",
        "tab.active.background": "#ffffff",
        "tab.active.foreground": "#222222",
        "title_bar.background": "#f3f3f3",
        "title_bar.border": "#cbcbcb",
        "status_bar.background": "#f3f3f3",
        "status_bar.border": "#cbcbcb",
        "scrollbar.background": "#efefef80",
        "scrollbar.thumb.background": "#b0b0b0d0",
        "scrollbar.thumb.hover.background": "#8c8c8c",
        "slider.bar.background": "#446995",
        "slider.thumb.background": "#ffffff",
        "switch.background": "#cbcbcb",
        "selection.background": "#4473ca",
        "caret": "#333333",
        "link.foreground": "#445799",
        "link.hover.foreground": "#2a5bb9",
        "link.active.foreground": "#1d4faf",
        "danger.background": "#c94a4a",
        "danger.foreground": "#ffffff",
        "warning.background": "#d99b26",
        "warning.foreground": "#ffffff",
        "success.background": "#3a8056",
        "success.foreground": "#ffffff",
        "info.background": "#446995",
        "info.foreground": "#ffffff",
        "overlay": "#00000033",
        "window.border": "#cbcbcb"
      }
    },
    {
      "is_default": true,
      "name": "Euro-Office Dark",
      "mode": "dark",
      "radius": 4,
      "radius.lg": 6,
      "shadow": false,
      "colors": {
        "background": "#333333",
        "foreground": "#d6d6d6",
        "muted.background": "#404040",
        "muted.foreground": "#a3a3a3",
        "popover.background": "#313131",
        "popover.foreground": "#d8d8d8",
        "border": "#555555",
        "input.border": "#666666",
        "ring": "#6e96c4",
        "accent.background": "#525252",
        "accent.foreground": "#ebebeb",
        "primary.background": "#486f9e",
        "primary.hover.background": "#557fb3",
        "primary.active.background": "#3c5e88",
        "primary.foreground": "#f0f4f8",
        "secondary.background": "#454545",
        "secondary.hover.background": "#525252",
        "secondary.active.background": "#5e5e5e",
        "secondary.foreground": "#d6d6d6",
        "group_box.background": "#3b3b3b",
        "group_box.foreground": "#d6d6d6",
        "list.background": "#2e2e2e",
        "list.even.background": "#343434",
        "list.hover.background": "#474747",
        "list.active.background": "#486f9e44",
        "list.active.border": "#6e96c4",
        "list.highlight.foreground": "#8bb8e8",
        "sidebar.background": "#383838",
        "sidebar.border": "#525252",
        "sidebar.foreground": "#d6d6d6",
        "sidebar.accent.background": "#4d4d4d",
        "sidebar.accent.foreground": "#ebebeb",
        "sidebar.primary.background": "#486f9e",
        "sidebar.primary.foreground": "#f0f4f8",
        "tab_bar.background": "#2a2a2a",
        "tab.background": "#00000000",
        "tab.foreground": "#b8b8b8",
        "tab.active.background": "#3c3c3c",
        "tab.active.foreground": "#e8e8e8",
        "title_bar.background": "#2a2a2a",
        "title_bar.border": "#4e4e4e",
        "status_bar.background": "#2a2a2a",
        "status_bar.border": "#505050",
        "scrollbar.background": "#2e2e2e80",
        "scrollbar.thumb.background": "#7a7a7ac8",
        "scrollbar.thumb.hover.background": "#9e9e9e",
        "slider.bar.background": "#6e96c4",
        "slider.thumb.background": "#d6d6d6",
        "switch.background": "#5c5c5c",
        "selection.background": "#486f9e",
        "caret": "#d6d6d6",
        "link.foreground": "#9acbf0",
        "link.hover.foreground": "#b8dcfa",
        "link.active.foreground": "#82b8e6",
        "danger.background": "#b94a48",
        "danger.foreground": "#f5eaea",
        "warning.background": "#b8862b",
        "warning.foreground": "#faf4e6",
        "success.background": "#3f8a5a",
        "success.foreground": "#eaf5ee",
        "info.background": "#486f9e",
        "info.foreground": "#eef4fa",
        "overlay": "#00000066",
        "window.border": "#505050"
      }
    },
    {
      "is_default": false,
      "name": "Euro-Office Contrast Dark",
      "mode": "dark",
      "radius": 4,
      "radius.lg": 6,
      "shadow": false,
      "colors": {
        "background": "#000000",
        "foreground": "#ffffff",
        "muted.background": "#141414",
        "muted.foreground": "#d4d4d4",
        "popover.background": "#0a0a0a",
        "popover.foreground": "#ffffff",
        "border": "#a6a6a6",
        "input.border": "#c0c0c0",
        "ring": "#66b2ff",
        "accent.background": "#1f3a5c",
        "accent.foreground": "#ffffff",
        "primary.background": "#1e5fb4",
        "primary.hover.background": "#2872cc",
        "primary.active.background": "#174b8f",
        "primary.foreground": "#ffffff",
        "secondary.background": "#1a1a1a",
        "secondary.hover.background": "#2b2b2b",
        "secondary.active.background": "#3a3a3a",
        "secondary.foreground": "#ffffff",
        "group_box.background": "#0d0d0d",
        "group_box.foreground": "#ffffff",
        "list.background": "#000000",
        "list.even.background": "#0d0d0d",
        "list.hover.background": "#1f2937",
        "list.active.background": "#2563eb55",
        "list.active.border": "#70b8ff",
        "list.highlight.foreground": "#70b8ff",
        "sidebar.background": "#0a0a0a",
        "sidebar.border": "#a6a6a6",
        "sidebar.foreground": "#ffffff",
        "sidebar.accent.background": "#1f2937",
        "sidebar.accent.foreground": "#ffffff",
        "sidebar.primary.background": "#1e5fb4",
        "sidebar.primary.foreground": "#ffffff",
        "tab_bar.background": "#000000",
        "tab.background": "#00000000",
        "tab.foreground": "#e0e0e0",
        "tab.active.background": "#1a1a1a",
        "tab.active.foreground": "#ffffff",
        "title_bar.background": "#000000",
        "title_bar.border": "#a6a6a6",
        "status_bar.background": "#000000",
        "status_bar.border": "#a6a6a6",
        "scrollbar.background": "#0d0d0d",
        "scrollbar.thumb.background": "#a6a6a6",
        "scrollbar.thumb.hover.background": "#ffffff",
        "slider.bar.background": "#70b8ff",
        "slider.thumb.background": "#ffffff",
        "switch.background": "#737373",
        "selection.background": "#2563eb",
        "caret": "#ffffff",
        "link.foreground": "#7cc4ff",
        "link.hover.foreground": "#a8d8ff",
        "link.active.foreground": "#5ab0ff",
        "danger.background": "#d93036",
        "danger.foreground": "#ffffff",
        "warning.background": "#d98200",
        "warning.foreground": "#000000",
        "success.background": "#228b4e",
        "success.foreground": "#ffffff",
        "info.background": "#1e5fb4",
        "info.foreground": "#ffffff",
        "overlay": "#000000aa",
        "window.border": "#c0c0c0"
      }
    }
  ]
}"##;

/// Parses and returns the built-in `(light, dark, contrast_dark)` Euro-Office theme configurations.
#[must_use]
pub fn euro_office_theme_palette() -> (Rc<ThemeConfig>, Rc<ThemeConfig>, Rc<ThemeConfig>) {
    let Ok(set) = serde_json::from_str::<ThemeSet>(EURO_OFFICE_THEMES_JSON) else {
        let fallback = Rc::new(ThemeConfig::default());
        return (Rc::clone(&fallback), Rc::clone(&fallback), fallback);
    };
    let mut light = None;
    let mut dark = None;
    let mut contrast_dark = None;
    for cfg in set.themes {
        match cfg.name.as_ref() {
            "Euro-Office Light" => light = Some(Rc::new(cfg)),
            "Euro-Office Dark" => dark = Some(Rc::new(cfg)),
            "Euro-Office Contrast Dark" => contrast_dark = Some(Rc::new(cfg)),
            _ => {}
        }
    }
    let fallback = Rc::new(ThemeConfig::default());
    let light_cfg = light.unwrap_or_else(|| Rc::clone(&fallback));
    let dark_cfg = dark.unwrap_or_else(|| Rc::clone(&fallback));
    let contrast_cfg = contrast_dark.unwrap_or_else(|| Rc::clone(&dark_cfg));
    (light_cfg, dark_cfg, contrast_cfg)
}

/// Parses and returns the built-in `(light, dark)` Euro-Office theme configurations.
#[must_use]
pub fn euro_office_theme_configs() -> (Rc<ThemeConfig>, Rc<ThemeConfig>) {
    let (light, dark, _) = euro_office_theme_palette();
    (light, dark)
}

/// Applies the user's in-app [`UiThemePreference`] (`System`, `Light`, `Dark`, or `HighContrastDark`).
pub fn apply_ui_theme_preference(pref: UiThemePreference, cx: &mut App) {
    let (light, dark, contrast_dark) = euro_office_theme_palette();
    let active_dark = if pref == UiThemePreference::HighContrastDark {
        contrast_dark
    } else {
        dark
    };
    Theme::update(cx, move |theme| {
        theme.light_theme = light;
        theme.dark_theme = active_dark;
    });
    match pref {
        UiThemePreference::System => Theme::sync_system_appearance(None, cx),
        UiThemePreference::Light => Theme::change(ThemeMode::Light, None, cx),
        UiThemePreference::Dark | UiThemePreference::HighContrastDark => {
            Theme::change(ThemeMode::Dark, None, cx);
        }
    }
    Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);
}

/// Installs the Euro-Office light and dark themes and syncs with system appearance.
pub fn install_euro_office_theme(cx: &mut App) {
    apply_ui_theme_preference(UiThemePreference::System, cx);
}

/// Computes `(rem_size_px, theme_font_size_px)` for independent UI chrome scaling (`0.75..=2.00`).
#[must_use]
pub fn ui_scale_rem_and_font_size_px(scale: UiScale) -> (f32, f32) {
    let factor = scale.sanitized().factor();
    (16.0 * factor, 14.0 * factor)
}

/// Applies independent UI chrome scaling (`75%–200%`) to `window` rem sizing and `Theme::font_size`
/// without mutating document canvas zoom or raster DPI.
pub fn apply_ui_scale(scale: UiScale, window: &mut Window, cx: &mut App) {
    let (rem_px, font_px) = ui_scale_rem_and_font_size_px(scale);
    window.set_rem_size(px(rem_px));
    Theme::update(cx, move |theme| {
        theme.font_size = px(font_px);
    });
}

/// Fixed paper/workspace color tokens ensuring white printed paper never inherits dark chrome.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DocumentSurfaceTokens {
    /// Neutral non-themed workspace backdrop behind pages.
    pub workspace_bg: Hsla,
    /// Word-faithful printed paper sheet background (`#FFFFFF`).
    pub paper_bg: Hsla,
    /// Crisp hairline border framing each page sheet.
    pub page_border: Hsla,
    /// Accent border highlighting the active page holding the selection caret.
    pub active_page_border: Hsla,
    /// Subtle multi-pass drop shadow underneath each paper sheet.
    pub page_shadow: Hsla,
    /// Ruler track background.
    pub ruler_bg: Hsla,
    /// Ruler shaded non-printable margin regions.
    pub ruler_margin_bg: Hsla,
    /// Ruler baseline and border stroke.
    pub ruler_border: Hsla,
    /// Ruler tick marks and numeric labels.
    pub ruler_tick: Hsla,
    /// Active indent / tab stop marker fill on the horizontal ruler.
    pub ruler_marker: Hsla,
    /// Primary text insertion caret color.
    pub caret: Hsla,
    /// Translucent text selection highlight fill.
    pub selection_fill: Hsla,
    /// Active IME preedit underline stroke color.
    pub ime_underline: Hsla,
    /// Selected drawing bounding border and handle stroke color.
    pub drawing_outline: Hsla,
    /// Selected drawing handle interior fill color.
    pub drawing_handle_fill: Hsla,
    /// Translucent greyout veil covering non-header/footer page body areas while editing headers or footers.
    pub hf_inactive_dim: Hsla,
}

impl DocumentSurfaceTokens {
    /// Resolves workspace surface tokens calibrated for light/dark desktop chrome and optional
    /// dark document canvas (`#1E1E1E` charcoal sheet + `#E5E7EB` caret when `dark_canvas == true`).
    #[must_use]
    pub fn for_surface(chrome_is_dark: bool, dark_canvas: bool) -> Self {
        let workspace_bg = if chrome_is_dark {
            rgb(0x4E4E4E).into()
        } else {
            rgb(0xECEEEF).into()
        };
        let ruler_bg = if chrome_is_dark {
            rgb(0x464646).into()
        } else {
            rgb(0xFFFFFF).into()
        };
        let ruler_margin_bg = if chrome_is_dark {
            rgb(0x3A3A3A).into()
        } else {
            rgb(0xE0E0E0).into()
        };
        let ruler_border = if chrome_is_dark {
            rgb(0x5E5E5E).into()
        } else {
            rgb(0xCBCBCB).into()
        };
        let ruler_tick = if chrome_is_dark {
            rgb(0xB6B6B6).into()
        } else {
            rgb(0x555555).into()
        };
        let page_border = if chrome_is_dark {
            rgb(0x616161).into()
        } else if dark_canvas {
            rgb(0x3A3A3A).into()
        } else {
            rgb(0xCCCCCC).into()
        };
        let active_page_border = if chrome_is_dark {
            rgb(0x6E96C4).into()
        } else {
            rgb(0x446995).into()
        };
        let ruler_marker = active_page_border;
        let page_shadow = if chrome_is_dark {
            Hsla {
                h: 0.0,
                s: 0.0,
                l: 0.0,
                a: 0.28,
            }
        } else {
            Hsla {
                h: 0.62,
                s: 0.14,
                l: 0.15,
                a: 0.16,
            }
        };
        let (
            paper_bg,
            caret,
            selection_fill,
            ime_underline,
            drawing_outline,
            drawing_handle_fill,
            hf_inactive_dim,
        ) = if dark_canvas {
            (
                rgb(0x1E1E1E).into(),
                rgb(0xE5E7EB).into(),
                Hsla {
                    h: 0.60,
                    s: 0.78,
                    l: 0.60,
                    a: 0.34,
                },
                rgb(0x60A5FA).into(),
                rgb(0x60A5FA).into(),
                rgb(0x1E1E1E).into(),
                Hsla {
                    h: 0.60,
                    s: 0.08,
                    l: 0.0,
                    a: 0.48,
                },
            )
        } else {
            (
                rgb(0xFFFFFF).into(),
                rgb(0x111827).into(),
                Hsla {
                    h: 0.60,
                    s: 0.78,
                    l: 0.45,
                    a: 0.28,
                },
                rgb(0x2563EB).into(),
                rgb(0x2563EB).into(),
                rgb(0xFFFFFF).into(),
                Hsla {
                    h: 0.60,
                    s: 0.06,
                    l: 0.42,
                    a: 0.28,
                },
            )
        };
        Self {
            workspace_bg,
            paper_bg,
            page_border,
            active_page_border,
            page_shadow,
            ruler_bg,
            ruler_margin_bg,
            ruler_border,
            ruler_tick,
            ruler_marker,
            caret,
            selection_fill,
            ime_underline,
            drawing_outline,
            drawing_handle_fill,
            hf_inactive_dim,
        }
    }
}

/// Adaptive UI chrome surface tokens for Ribbon, File Backstage, Side Panes, and Status Bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChromeUiTokens {
    pub qat_bg: Hsla,
    pub ribbon_tab_bar_bg: Hsla,
    pub ribbon_strip_bg: Hsla,
    pub ribbon_group_bg: Hsla,
    pub ribbon_border: Hsla,
    pub contextual_table_accent: Hsla,
    pub contextual_picture_accent: Hsla,
    pub backstage_rail_bg: Hsla,
    pub backstage_rail_hover: Hsla,
    pub backstage_rail_fg: Hsla,
    pub backstage_panel_bg: Hsla,
    pub active_chip_bg: Hsla,
    pub active_chip_border: Hsla,
    pub pane_bg: Hsla,
    pub pane_header_bg: Hsla,
    pub status_bar_bg: Hsla,
}

impl ChromeUiTokens {
    /// Derives chrome tokens from active dark/light theme preference.
    #[must_use]
    pub fn for_dark_mode(is_dark: bool) -> Self {
        Self::for_theme(is_dark, false)
    }

    /// Derives chrome tokens calibrated for light, softened dark, or high-contrast dark mode.
    #[must_use]
    pub fn for_theme(is_dark: bool, high_contrast: bool) -> Self {
        if is_dark && high_contrast {
            return Self {
                qat_bg: rgb(0x000000).into(),
                ribbon_tab_bar_bg: rgb(0x000000).into(),
                ribbon_strip_bg: rgb(0x0D0D0D).into(),
                ribbon_group_bg: rgb(0x0D0D0D).into(),
                ribbon_border: rgb(0xA6A6A6).into(),
                contextual_table_accent: rgb(0x70B8FF).into(),
                contextual_picture_accent: rgb(0xD8A8FF).into(),
                backstage_rail_bg: rgb(0x0A192F).into(),
                backstage_rail_hover: rgb(0x1E3A5F).into(),
                backstage_rail_fg: rgb(0xFFFFFF).into(),
                backstage_panel_bg: rgb(0x000000).into(),
                active_chip_bg: rgb(0x1F3A5C).into(),
                active_chip_border: rgb(0x70B8FF).into(),
                pane_bg: rgb(0x0A0A0A).into(),
                pane_header_bg: rgb(0x000000).into(),
                status_bar_bg: rgb(0x000000).into(),
            };
        }
        if is_dark {
            Self {
                qat_bg: rgb(0x2A2A2A).into(),
                ribbon_tab_bar_bg: rgb(0x2A2A2A).into(),
                ribbon_strip_bg: rgb(0x3C3C3C).into(),
                ribbon_group_bg: rgb(0x3C3C3C).into(),
                ribbon_border: rgb(0x555555).into(),
                contextual_table_accent: rgb(0x7AB3E0).into(),
                contextual_picture_accent: rgb(0xC297E8).into(),
                backstage_rail_bg: rgb(0x2E435C).into(),
                backstage_rail_hover: rgb(0x3A5473).into(),
                backstage_rail_fg: rgb(0xE6ECF2).into(),
                backstage_panel_bg: rgb(0x333333).into(),
                active_chip_bg: rgb(0x3B4D63).into(),
                active_chip_border: rgb(0x6E96C4).into(),
                pane_bg: rgb(0x383838).into(),
                pane_header_bg: rgb(0x313131).into(),
                status_bar_bg: rgb(0x2A2A2A).into(),
            }
        } else {
            Self {
                qat_bg: rgb(0xF3F3F3).into(),
                ribbon_tab_bar_bg: rgb(0xF3F3F3).into(),
                ribbon_strip_bg: rgb(0xFFFFFF).into(),
                ribbon_group_bg: rgb(0xFFFFFF).into(),
                ribbon_border: rgb(0xDCDCDC).into(),
                contextual_table_accent: rgb(0x446995).into(),
                contextual_picture_accent: rgb(0x74589E).into(),
                backstage_rail_bg: rgb(0x446995).into(),
                backstage_rail_hover: rgb(0x365985).into(),
                backstage_rail_fg: rgb(0xFFFFFF).into(),
                backstage_panel_bg: rgb(0xF7F7F7).into(),
                active_chip_bg: rgb(0xE8F0FA).into(),
                active_chip_border: rgb(0x446995).into(),
                pane_bg: rgb(0xF3F3F3).into(),
                pane_header_bg: rgb(0xECECEC).into(),
                status_bar_bg: rgb(0xF3F3F3).into(),
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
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
        let baseline_geom =
            DocumentViewportGeometry::from_layout(&layout, 1024.0, initial_zoom, 1.0);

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
}
