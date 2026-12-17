#![forbid(unsafe_code)]

//! Native `gpui-kit` multi-step installer and document-association wizard for `Rocx`.

use std::borrow::Cow;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use gpui_kit::assets::AllAssets as KitAssets;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, AssetSource, Bounds, Context, DevicePixels, Div, FontWeight,
    Hsla, ImageSource, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Pixels,
    Render, RenderImage, Result as GpuiResult, SharedString, Size, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, SvgRenderer, SvgSize, TitlebarOptions, Window, WindowBounds,
    WindowOptions, div, img, px, size,
};
use rocx_install::{
    ASSOCIATION_CATALOG, AssociationGroup, AssociationPreset, AssociationSelection, InstallEngine,
    InstallIdentity, InstallOptions, InstallReport, InstallScope, InstallStatus,
    ModifyAssociationsOptions, NativeBackend, PayloadSource, PlatformKind, SystemBackend,
    UninstallOptions,
};
use rocx_io::FormatId;

use crate::cli::resolve_payload_source;

const BASIC_LOGO_SVG: &[u8] = include_bytes!("../../../docs/assets/basic-logo.svg");
const DARKMODE_BASIC_LOGO_SVG: &[u8] =
    include_bytes!("../../../docs/assets/darkmode-basic-logo.svg");
const ICON_SVG: &[u8] = include_bytes!("../../../docs/assets/icon.svg");

const WIZARD_WIDTH_PX: f32 = 760.0;
const WIZARD_HEIGHT_PX: f32 = 590.0;
const WIZARD_MIN_WIDTH_PX: f32 = 640.0;
const WIZARD_MIN_HEIGHT_PX: f32 = 480.0;
const WIZARD_SCROLLBAR_GUTTER_PX: f32 = 18.0;

#[derive(Debug, Clone, Copy, Default)]
struct InstallerAssets;

impl AssetSource for InstallerAssets {
    fn load(&self, path: &str) -> GpuiResult<Option<Cow<'static, [u8]>>> {
        match path {
            "rocx-installer/basic-logo.svg" => Ok(Some(Cow::Borrowed(BASIC_LOGO_SVG))),
            "rocx-installer/dark-logo.svg" => Ok(Some(Cow::Borrowed(DARKMODE_BASIC_LOGO_SVG))),
            "rocx-installer/icon.svg" => Ok(Some(Cow::Borrowed(ICON_SVG))),
            _ => KitAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> GpuiResult<Vec<SharedString>> {
        KitAssets.list(path)
    }
}

/// Wizard action selected by the user on the Welcome screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardAction {
    InstallOrUpgrade,
    ModifyAssociations,
    Uninstall,
}

/// Current step in the setup wizard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardStep {
    Welcome,
    Options,
    Associations,
    Result,
}

/// Pure, deterministic state machine backing the GUI installer wizard.
#[derive(Debug, Clone)]
pub struct InstallerWizardState {
    pub step: WizardStep,
    pub action: WizardAction,
    pub scope: InstallScope,
    pub custom_dir: Option<PathBuf>,
    pub resolved_default_dir: PathBuf,
    pub existing_status: Option<InstallStatus>,
    pub add_to_path: bool,
    pub desktop_shortcut: bool,
    pub purge_profile: bool,
    pub associations: AssociationSelection,
    pub last_report: Option<InstallReport>,
    pub last_error: Option<String>,
}

impl InstallerWizardState {
    /// Initializes wizard state from `engine` status for `InstallScope::User`.
    #[must_use]
    pub fn from_engine<B: SystemBackend>(engine: &InstallEngine<B>) -> Self {
        let status = engine.query_status(InstallScope::User, None, None).ok();
        let default_dir = status
            .as_ref()
            .map(|s| s.install_dir.clone())
            .unwrap_or_else(|| PathBuf::from("Rocx"));
        let already_installed = status.as_ref().is_some_and(|s| s.installed);
        let initial_assoc = status
            .as_ref()
            .filter(|s| s.installed && !s.registered_formats.is_empty())
            .and_then(|s| {
                AssociationSelection::parse_cli_spec(&s.registered_formats.join(",")).ok()
            })
            .unwrap_or_else(|| AssociationSelection::from_preset(AssociationPreset::Recommended));

        Self {
            step: WizardStep::Welcome,
            action: WizardAction::InstallOrUpgrade,
            scope: InstallScope::User,
            custom_dir: None,
            resolved_default_dir: default_dir,
            existing_status: status,
            add_to_path: true,
            desktop_shortcut: false,
            purge_profile: false,
            associations: if already_installed {
                initial_assoc
            } else {
                AssociationSelection::from_preset(AssociationPreset::Recommended)
            },
            last_report: None,
            last_error: None,
        }
    }

    /// Returns the active installation directory (`custom_dir` or `resolved_default_dir`).
    #[must_use]
    pub fn effective_install_dir(&self) -> &PathBuf {
        self.custom_dir
            .as_ref()
            .unwrap_or(&self.resolved_default_dir)
    }

    /// Switches scope and refreshes `resolved_default_dir` and `existing_status`.
    pub fn set_scope<B: SystemBackend>(&mut self, scope: InstallScope, engine: &InstallEngine<B>) {
        self.scope = scope;
        if let Ok(status) = engine.query_status(scope, None, None) {
            self.resolved_default_dir = status.install_dir.clone();
            self.existing_status = Some(status);
        } else if let Ok(paths) = engine.resolve_paths(scope, None) {
            self.resolved_default_dir = paths.install_dir;
            self.existing_status = None;
        }
    }

    /// Selects a wizard action.
    pub fn set_action(&mut self, action: WizardAction) {
        self.action = action;
    }

    /// Applies a preset selection.
    pub fn apply_preset(&mut self, preset: AssociationPreset) {
        self.associations = AssociationSelection::from_preset(preset);
    }

    /// Toggles one format in the association selection.
    pub fn toggle_format(&mut self, format: FormatId) {
        let enabled = !self.associations.contains(&format);
        self.associations.set_enabled(format, enabled);
    }

    /// Computes the next wizard step without executing side effects.
    #[must_use]
    pub fn next_step_kind(&self) -> WizardStep {
        match (self.step, self.action) {
            (WizardStep::Welcome, WizardAction::ModifyAssociations) => WizardStep::Associations,
            (WizardStep::Welcome, _) => WizardStep::Options,
            (WizardStep::Options, WizardAction::Uninstall) => WizardStep::Result,
            (WizardStep::Options, _) => WizardStep::Associations,
            (WizardStep::Associations, _) | (WizardStep::Result, _) => WizardStep::Result,
        }
    }

    /// Moves backward one step.
    pub fn go_back(&mut self) {
        self.last_error = None;
        self.step = match (self.step, self.action) {
            (WizardStep::Options, _) => WizardStep::Welcome,
            (WizardStep::Associations, WizardAction::ModifyAssociations) => WizardStep::Welcome,
            (WizardStep::Associations, _) => WizardStep::Options,
            (WizardStep::Result, WizardAction::Uninstall) => WizardStep::Options,
            (WizardStep::Result, _) => WizardStep::Associations,
            (WizardStep::Welcome, _) => WizardStep::Welcome,
        };
    }

    /// Builds [`InstallOptions`] from current state and `payload`.
    #[must_use]
    pub fn build_install_options(&self, payload: PayloadSource) -> InstallOptions {
        InstallOptions {
            scope: self.scope,
            install_dir: self.custom_dir.clone(),
            associations: self.associations.clone(),
            add_to_path: self.add_to_path,
            desktop_shortcut: self.desktop_shortcut,
            payload,
            dry_run: false,
        }
    }

    /// Builds [`ModifyAssociationsOptions`] from current state.
    #[must_use]
    pub fn build_modify_options(&self) -> ModifyAssociationsOptions {
        ModifyAssociationsOptions {
            scope: self.scope,
            install_dir: self.custom_dir.clone(),
            desktop_exe_override: None,
            associations: self.associations.clone(),
            dry_run: false,
        }
    }

    /// Builds [`UninstallOptions`] from current state.
    #[must_use]
    pub fn build_uninstall_options(&self) -> UninstallOptions {
        UninstallOptions {
            scope: self.scope,
            install_dir: self.custom_dir.clone(),
            purge_profile: self.purge_profile,
            dry_run: false,
        }
    }

    /// Executes the selected wizard action against `engine` and transitions to `WizardStep::Result`.
    pub fn execute_with_engine<B: SystemBackend>(
        &mut self,
        engine: &InstallEngine<B>,
        payload: Option<PayloadSource>,
    ) {
        self.last_error = None;
        let outcome = match self.action {
            WizardAction::InstallOrUpgrade => {
                let src = match payload {
                    Some(p) => Ok(p),
                    None => resolve_payload_source(None),
                };
                match src {
                    Ok(p) => engine.install(&self.build_install_options(p), &mut |_| {}),
                    Err(e) => Err(e),
                }
            }
            WizardAction::ModifyAssociations => {
                engine.modify_associations(&self.build_modify_options())
            }
            WizardAction::Uninstall => {
                engine.uninstall(&self.build_uninstall_options(), &mut |_| {})
            }
        };

        match outcome {
            Ok(report) => {
                self.last_report = Some(report);
                self.existing_status = engine
                    .query_status(self.scope, self.custom_dir.as_deref(), None)
                    .ok();
            }
            Err(err) => {
                self.last_report = None;
                self.last_error = Some(err.to_string());
            }
        }
        self.step = WizardStep::Result;
    }
}

struct InstallerWizardView {
    state: InstallerWizardState,
    engine: InstallEngine<NativeBackend>,
    cached_logo: Option<(bool, Arc<RenderImage>)>,
}

mod step;

impl Render for InstallerWizardView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.render_header(cx);
        let body = match self.state.step {
            WizardStep::Welcome => self.render_welcome_step(cx),
            WizardStep::Options => self.render_options_step(cx),
            WizardStep::Associations => self.render_associations_step(cx),
            WizardStep::Result => self.render_result_step(cx),
        };
        let footer = self.render_footer(cx);
        let theme = cx.theme();

        v_flex()
            .size_full()
            .p_5()
            .gap_4()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(header)
            .child(wizard_body_slot(body))
            .child(footer)
    }
}

fn wizard_body_slot(body: AnyElement) -> Div {
    v_flex()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .child(body)
}

fn scrollable_step_body(
    id: &'static str,
    content: impl IntoElement,
) -> impl gpui_kit::ParentElement + gpui_kit::Styled + IntoElement {
    v_flex()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .pr(px(WIZARD_SCROLLBAR_GUTTER_PX))
        .pb_1()
        .child(content)
        .overflow_y_scrollbar()
        .id(id)
}

fn associations_list_viewport(
    list: impl IntoElement,
) -> impl gpui_kit::ParentElement + gpui_kit::Styled + IntoElement {
    v_flex()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .p_3()
        .pr(px(WIZARD_SCROLLBAR_GUTTER_PX))
        .child(list)
        .overflow_y_scrollbar()
        .id("installer-assoc-list-scroll")
}

fn associations_list_frame(viewport: impl IntoElement, border: Hsla, bg: Hsla) -> Div {
    v_flex()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(bg)
        .overflow_hidden()
        .child(viewport)
}

fn wizard_window_options(title: String, bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        is_resizable: true,
        window_min_size: Some(size(px(WIZARD_MIN_WIDTH_PX), px(WIZARD_MIN_HEIGHT_PX))),
        ..Default::default()
    }
}

fn pill_btn(id: &'static str, label: impl Into<SharedString>, selected: bool) -> Button {
    let btn = Button::new(id).small().label(label);
    if selected {
        btn.primary()
    } else {
        btn.outline()
    }
}

fn action_card<F>(
    id: &'static str,
    title: &'static str,
    desc: &'static str,
    selected: bool,
    on_click: F,
    cx: &App,
) -> AnyElement
where
    F: Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
{
    let theme = cx.theme();
    let border = if selected {
        theme.primary
    } else {
        theme.border
    };
    let bg = if selected {
        theme.accent
    } else {
        theme.secondary
    };
    div()
        .id(id)
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(bg)
        .cursor_pointer()
        .on_click(on_click)
        .child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(desc),
                ),
        )
        .into_any_element()
}

fn rasterize_logo(is_dark: bool, cx: &App) -> Option<Arc<RenderImage>> {
    let svg = if is_dark {
        DARKMODE_BASIC_LOGO_SVG
    } else {
        BASIC_LOGO_SVG
    };
    let renderer = SvgRenderer::new(Arc::new(InstallerAssets));
    let parsed = renderer.parse_svg(svg).ok()?;
    let _ = cx;
    renderer
        .render_parsed(
            &parsed,
            SvgSize::ExactSize(Size::new(DevicePixels(320), DevicePixels(128))),
        )
        .ok()
}

/// Launches the interactive `gpui-kit` setup wizard using `identity`.
pub fn run_installer_gui_with_identity(identity: InstallIdentity) {
    let title = format!("{} Setup", identity.edition.display_name);
    let bin_name = identity.installer_binary_name.clone();
    gpui_kit::application()
        .with_assets(InstallerAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let bounds =
                Bounds::centered(None, size(px(WIZARD_WIDTH_PX), px(WIZARD_HEIGHT_PX)), cx);
            let options = wizard_window_options(title.clone(), bounds);
            let view_identity = identity.clone();
            if let Err(err) = gpui_kit::open_window(options, cx, move |_, cx| {
                cx.new(|cx| InstallerWizardView::new(view_identity, cx))
            }) {
                eprintln!("{bin_name}: failed to open wizard window: {err}");
                cx.quit();
                return;
            }
            cx.activate(true);
        });
}

/// Launches the interactive `gpui-kit` Rocx setup wizard.
pub fn run_installer_gui() {
    run_installer_gui_with_identity(InstallIdentity::community(env!("CARGO_PKG_VERSION")));
}

#[cfg(test)]
mod tests;
