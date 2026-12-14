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
    Hsla, ImageSource, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    Pixels, Render, RenderImage, Result as GpuiResult, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, SvgRenderer, SvgSize,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, img, px, size,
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

impl InstallerWizardView {
    fn new(identity: InstallIdentity, cx: &mut Context<Self>) -> Self {
        let engine = InstallEngine::new(identity, NativeBackend::default());
        let state = InstallerWizardState::from_engine(&engine);
        let is_dark = cx.theme().is_dark();
        let cached_logo = rasterize_logo(is_dark, cx).map(|img| (is_dark, img));
        Self {
            state,
            engine,
            cached_logo,
        }
    }

    fn advance_or_run(&mut self, cx: &mut Context<Self>) {
        let next = self.state.next_step_kind();
        if next == WizardStep::Result {
            self.state.execute_with_engine(&self.engine, None);
        } else {
            self.state.step = next;
        }
        cx.notify();
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let is_dark = theme.is_dark();
        let logo_el = self
            .cached_logo
            .as_ref()
            .filter(|(d, _)| *d == is_dark)
            .map(|(_, image)| {
                img(ImageSource::Render(Arc::clone(image)))
                    .w(px(160.0))
                    .h(px(64.0))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            })
            .unwrap_or_else(|| {
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child(format!("{} Setup", self.engine.identity().edition.display_name))
                    .into_any_element()
            });

        let subtitle = match self.state.step {
            WizardStep::Welcome => "Setup & Document Type Registration",
            WizardStep::Options => "Installation Scope & Location",
            WizardStep::Associations => "Optional Document-Type Associations",
            WizardStep::Result => "Setup Summary",
        };

        h_flex()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .pb_3()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex().items_center().gap_3().child(logo_el).child(
                    v_flex()
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("Rocx Installer v{}", env!("CARGO_PKG_VERSION"))),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(subtitle),
                        ),
                ),
            )
            .into_any_element()
    }

    fn render_welcome_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let installed = self
            .state
            .existing_status
            .as_ref()
            .is_some_and(|s| s.installed);
        let status_line = if let Some(ref st) = self.state.existing_status
            && st.installed
        {
            format!(
                "Existing installation detected at {} (version {}).",
                st.install_dir.display(),
                st.installed_version.as_deref().unwrap_or("unknown")
            )
        } else {
            "Rocx is not currently installed for this scope.".to_owned()
        };

        let content = v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(status_line),
            )
            .child(action_card(
                "act-install",
                if installed {
                    "Upgrade / Reinstall Rocx"
                } else {
                    "Install Rocx"
                },
                "Install the Rocx editor, CLI (`rocx-cli`), and sandbox worker, and choose optional document types.",
                self.state.action == WizardAction::InstallOrUpgrade,
                cx.listener(|this, _, _, cx| {
                    this.state.set_action(WizardAction::InstallOrUpgrade);
                    cx.notify();
                }),
                cx,
            ))
            .child(action_card(
                "act-assoc",
                "Modify Document-Type Associations",
                "Register or clear supported formats (.docx, .dotx, .odt, .md, .pdf, ...) without reinstalling binaries.",
                self.state.action == WizardAction::ModifyAssociations,
                cx.listener(|this, _, _, cx| {
                    this.state.set_action(WizardAction::ModifyAssociations);
                    cx.notify();
                }),
                cx,
            ))
            .child(action_card(
                "act-uninstall",
                "Uninstall Rocx",
                "Remove Rocx binaries, shortcuts, PATH entry, and Rocx-owned file associations.",
                self.state.action == WizardAction::Uninstall,
                cx.listener(|this, _, _, cx| {
                    this.state.set_action(WizardAction::Uninstall);
                    cx.notify();
                }),
                cx,
            ));

        scrollable_step_body("installer-welcome-scroll", content).into_any_element()
    }

    fn render_options_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let is_uninstall = self.state.action == WizardAction::Uninstall;
        let dir_text = self.state.effective_install_dir().display().to_string();

        let mut body = v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Installation Scope"),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        pill_btn(
                            "scope-user",
                            "Per-User (Recommended)",
                            self.state.scope == InstallScope::User,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.set_scope(InstallScope::User, &this.engine);
                            cx.notify();
                        })),
                    )
                    .child(
                        pill_btn(
                            "scope-system",
                            "System-Wide (All Users)",
                            self.state.scope == InstallScope::System,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.set_scope(InstallScope::System, &this.engine);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Installation Directory"),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.secondary)
                            .text_sm()
                            .child(dir_text),
                    )
                    .child(
                        Button::new("browse-dir")
                            .outline()
                            .label("Browse...")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let start = this.state.effective_install_dir().clone();
                                if let Some(picked) =
                                    rfd::FileDialog::new().set_directory(start).pick_folder()
                                {
                                    this.state.custom_dir = Some(picked);
                                    cx.notify();
                                }
                            })),
                    ),
            );

        if is_uninstall {
            body = body.child(
                Checkbox::new("chk-purge")
                    .label("Also delete user profile data (Normal.dotx, settings, recovery)")
                    .checked(self.state.purge_profile)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.purge_profile = !this.state.purge_profile;
                        cx.notify();
                    })),
            );
        } else {
            body = body
                .child(
                    Checkbox::new("chk-path")
                        .label("Add rocx-cli to PATH")
                        .checked(self.state.add_to_path)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.add_to_path = !this.state.add_to_path;
                            cx.notify();
                        })),
                )
                .child(
                    Checkbox::new("chk-desktop")
                        .label("Create Desktop shortcut")
                        .checked(self.state.desktop_shortcut)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.desktop_shortcut = !this.state.desktop_shortcut;
                            cx.notify();
                        })),
                );
        }
        scrollable_step_body("installer-options-scroll", body).into_any_element()
    }

    fn render_associations_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let active_preset = self.state.associations.matching_preset();
        let presets = h_flex()
            .flex_shrink_0()
            .gap_2()
            .flex_wrap()
            .child(
                pill_btn(
                    "pre-rec",
                    "Recommended (.docx, .dotx)",
                    active_preset == Some(AssociationPreset::Recommended),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.apply_preset(AssociationPreset::Recommended);
                    cx.notify();
                })),
            )
            .child(
                pill_btn(
                    "pre-office",
                    "Office & Rich Text",
                    active_preset == Some(AssociationPreset::Office),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.apply_preset(AssociationPreset::Office);
                    cx.notify();
                })),
            )
            .child(
                pill_btn(
                    "pre-all",
                    format!("All Supported ({})", ASSOCIATION_CATALOG.len()),
                    active_preset == Some(AssociationPreset::All),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.apply_preset(AssociationPreset::All);
                    cx.notify();
                })),
            )
            .child(
                pill_btn(
                    "pre-none",
                    "None",
                    active_preset == Some(AssociationPreset::None),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.apply_preset(AssociationPreset::None);
                    cx.notify();
                })),
            );

        let mut list = v_flex().gap_3();
        for group in AssociationGroup::ALL {
            let mut group_col = v_flex().gap_1().child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(group.display_name()),
            );
            for spec in ASSOCIATION_CATALOG.iter().filter(|s| s.group == group) {
                let fmt = spec.format.clone();
                let exts = spec
                    .extensions
                    .iter()
                    .map(|e| format!(".{e}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let suffix = if spec.import_only {
                    " (imports into editable doc)"
                } else {
                    ""
                };
                let label = format!("{} ({exts}){suffix}", spec.display_name);
                let checked = self.state.associations.contains(&fmt);
                group_col = group_col.child(
                    Checkbox::new(SharedString::from(format!("assoc-{}", spec.id)))
                        .label(label)
                        .checked(checked)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.toggle_format(fmt.clone());
                            cx.notify();
                        })),
                );
            }
            list = list.child(group_col);
        }

        v_flex()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .gap_3()
            .child(
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Select optional document types to open with Rocx (can be changed anytime in Settings):"),
            )
            .child(presets)
            .child(associations_list_frame(
                associations_list_viewport(list),
                theme.border,
                theme.background,
            ))
            .into_any_element()
    }

    fn render_result_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        if let Some(ref err) = self.state.last_error {
            let err_col = v_flex().gap_3().child(
                div()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.danger)
                    .text_sm()
                    .child(format!("Setup failed: {err}")),
            );
            return scrollable_step_body("installer-result-error-scroll", err_col).into_any_element();
        }

        let Some(ref report) = self.state.last_report else {
            return div().child("Completed.").into_any_element();
        };

        let formats_str = if report.registered_formats.is_empty() {
            "None".to_owned()
        } else {
            report.registered_formats.join(", ")
        };

        let mut col = v_flex()
            .gap_3()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Setup completed successfully."),
            )
            .child(
                div()
                    .text_sm()
                    .child(format!("Location: {}", report.install_dir.display())),
            )
            .child(
                div()
                    .text_sm()
                    .child(format!("Registered document formats: {formats_str}")),
            );

        for note in &report.notes {
            col = col.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(note.clone()),
            );
        }

        let mut actions = h_flex().flex_shrink_0().gap_2().pt_2();
        if self.state.action != WizardAction::Uninstall {
            let exe = self
                .engine
                .backend()
                .desktop_executable_path(self.engine.identity(), &report.install_dir);
            if exe.is_file() {
                actions = actions.child(
                    Button::new("launch-rocx")
                        .primary()
                        .label("Launch Rocx")
                        .on_click(move |_, _, cx| {
                            let _ = Command::new(&exe).spawn();
                            cx.quit();
                        }),
                );
            }
        }
        if PlatformKind::current() == PlatformKind::Windows
            && report.requires_os_default_apps_confirmation
        {
            actions = actions.child(
                Button::new("open-win-defaults")
                    .outline()
                    .label("Open Windows Default Apps")
                    .on_click(cx.listener(|this, _, _, _| {
                        let _ = this.engine.open_os_default_apps_settings(this.state.scope);
                    })),
            );
        }
        v_flex()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .gap_3()
            .child(scrollable_step_body("installer-result-scroll", col))
            .child(actions)
            .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let can_back = matches!(
            self.state.step,
            WizardStep::Options | WizardStep::Associations
        ) || (self.state.step == WizardStep::Result
            && self.state.last_error.is_some());

        let mut row = h_flex()
            .w_full()
            .flex_shrink_0()
            .pt_3()
            .border_t_1()
            .border_color(theme.border)
            .justify_between();

        row = row.child(
            Button::new("wiz-back")
                .outline()
                .label("Back")
                .disabled(!can_back)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.go_back();
                    cx.notify();
                })),
        );

        let mut right = h_flex().gap_2();
        if self.state.step == WizardStep::Result {
            right = right.child(
                Button::new("wiz-finish")
                    .primary()
                    .label("Close")
                    .on_click(|_, _, cx| cx.quit()),
            );
        } else {
            let next_label = if self.state.next_step_kind() == WizardStep::Result {
                match self.state.action {
                    WizardAction::InstallOrUpgrade => "Install",
                    WizardAction::ModifyAssociations => "Apply Associations",
                    WizardAction::Uninstall => "Uninstall",
                }
            } else {
                "Next"
            };
            right = right
                .child(
                    Button::new("wiz-cancel")
                        .outline()
                        .label("Cancel")
                        .on_click(|_, _, cx| cx.quit()),
                )
                .child(
                    Button::new("wiz-next")
                        .primary()
                        .label(next_label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.advance_or_run(cx);
                        })),
                );
        }
        row.child(right).into_any_element()
    }
}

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
mod tests {
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use gpui_kit::{
        Bounds, Display, FlexDirection, Hsla, IntoElement as _, Length, Overflow, Styled as _, div,
        point, px, size,
    };
    use rocx_install::platform::mock::MockBackend;
    use rocx_install::{
        AssociationPreset, InstallEngine, InstallIdentity, InstallScope, PayloadSource,
        PlatformKind,
    };
    use rocx_io::FormatId;

    use super::{
        InstallerWizardState, WIZARD_HEIGHT_PX, WIZARD_MIN_HEIGHT_PX, WIZARD_MIN_WIDTH_PX,
        WIZARD_SCROLLBAR_GUTTER_PX, WIZARD_WIDTH_PX, WizardAction, WizardStep,
        associations_list_frame, associations_list_viewport, scrollable_step_body,
        wizard_body_slot, wizard_window_options,
    };

    #[test]
    fn wizard_state_navigates_and_executes_install_modify_uninstall() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-installer-gui-test-{nanos}"));
        let payload_dir = root.join("payload");
        std::fs::create_dir_all(&payload_dir).unwrap();
        std::fs::write(payload_dir.join("rocx.exe"), b"rocx").unwrap();
        std::fs::write(payload_dir.join("rocx-cli.exe"), b"cli").unwrap();
        std::fs::write(payload_dir.join("rocx-sandbox-worker.exe"), b"worker").unwrap();

        let backend = MockBackend::new(PlatformKind::Windows, root.join("os"));
        let engine = InstallEngine::new(InstallIdentity::community("0.1.0"), backend);
        let mut state = InstallerWizardState::from_engine(&engine);

        assert_eq!(state.step, WizardStep::Welcome);
        assert_eq!(state.next_step_kind(), WizardStep::Options);
        state.step = state.next_step_kind();
        assert_eq!(state.next_step_kind(), WizardStep::Associations);
        state.step = state.next_step_kind();
        state.apply_preset(AssociationPreset::Office);
        assert!(state.associations.contains(&FormatId::Odt));
        state.toggle_format(FormatId::Pdf);
        assert!(state.associations.contains(&FormatId::Pdf));

        assert_eq!(state.next_step_kind(), WizardStep::Result);
        state.execute_with_engine(&engine, Some(PayloadSource::Directory(payload_dir)));
        assert_eq!(state.step, WizardStep::Result);
        assert_eq!(state.last_error, None);
        assert!(state.last_report.as_ref().is_some());

        // Modify Associations skips Options step.
        let mut mod_state = InstallerWizardState::from_engine(&engine);
        mod_state.set_action(WizardAction::ModifyAssociations);
        assert_eq!(mod_state.next_step_kind(), WizardStep::Associations);
        mod_state.step = WizardStep::Associations;
        mod_state.apply_preset(AssociationPreset::None);
        mod_state.execute_with_engine(&engine, None);
        assert_eq!(
            mod_state.last_report.as_ref().unwrap().registered_formats,
            Vec::<String>::new()
        );

        // Uninstall skips Associations step.
        let mut uninst_state = InstallerWizardState::from_engine(&engine);
        uninst_state.set_action(WizardAction::Uninstall);
        uninst_state.step = WizardStep::Options;
        assert_eq!(uninst_state.next_step_kind(), WizardStep::Result);
        uninst_state.go_back();
        assert_eq!(uninst_state.step, WizardStep::Welcome);

        uninst_state.set_scope(InstallScope::System, &engine);
        assert!(uninst_state.effective_install_dir() != &PathBuf::from("Rocx"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wizard_body_slot_is_clipped_flex_column() {
        let mut slot = wizard_body_slot(div().into_any_element());
        let style = slot.style();
        assert_eq!(style.display, Some(Display::Flex));
        assert_eq!(style.flex_direction, Some(FlexDirection::Column));
        assert_eq!(style.flex_grow, Some(1.0));
        assert_eq!(style.min_size.height, Some(Length::from(px(0.0))));
        assert_eq!(style.min_size.width, Some(Length::from(px(0.0))));
        assert_eq!(style.overflow.y, Some(Overflow::Hidden));
    }

    #[test]
    fn associations_list_frame_owns_border_and_viewport_reserves_scrollbar_gutter() {
        let mut viewport = associations_list_viewport(div());
        let vp_style = viewport.style();
        assert!(
            vp_style.border_widths.top.is_none()
                && vp_style.border_widths.right.is_none()
                && vp_style.border_widths.bottom.is_none()
                && vp_style.border_widths.left.is_none(),
            "scrolling associations viewport must not carry borders that scroll with contents"
        );
        assert_eq!(vp_style.flex_grow, Some(1.0));
        assert_eq!(vp_style.min_size.height, Some(Length::from(px(0.0))));
        assert_eq!(
            vp_style.padding.right,
            Some(px(WIZARD_SCROLLBAR_GUTTER_PX).into()),
            "scrolling associations viewport must reserve right scrollbar gutter after p_3()"
        );

        let mut frame =
            associations_list_frame(viewport, Hsla::default(), Hsla::default());
        let frame_style = frame.style();
        assert_eq!(frame_style.flex_direction, Some(FlexDirection::Column));
        assert_eq!(frame_style.flex_grow, Some(1.0));
        assert_eq!(frame_style.min_size.height, Some(Length::from(px(0.0))));
        assert_eq!(frame_style.overflow.y, Some(Overflow::Hidden));
        assert!(
            frame_style.border_widths.top.is_some()
                && frame_style.border_widths.right.is_some()
                && frame_style.border_widths.bottom.is_some()
                && frame_style.border_widths.left.is_some(),
            "outer non-scrolling wrapper must own the border"
        );
    }

    #[test]
    fn scrollable_step_body_reserves_scrollbar_gutter_and_shrinks_within_slot() {
        let mut body = scrollable_step_body("test-step-scroll", div());
        let style = body.style();
        assert_eq!(style.flex_grow, Some(1.0));
        assert_eq!(style.min_size.height, Some(Length::from(px(0.0))));
        assert_eq!(
            style.padding.right,
            Some(px(WIZARD_SCROLLBAR_GUTTER_PX).into()),
            "scrollable step body must reserve right scrollbar gutter"
        );
        assert!(
            style.border_widths.top.is_none()
                && style.border_widths.right.is_none()
                && style.border_widths.bottom.is_none()
                && style.border_widths.left.is_none(),
            "scrollable step body must not carry borders"
        );
    }

    #[test]
    fn wizard_window_options_enables_resize_with_sane_minimum_bounds() {
        let bounds = Bounds::new(
            point(px(10.0), px(20.0)),
            size(px(WIZARD_WIDTH_PX), px(WIZARD_HEIGHT_PX)),
        );
        let opts = wizard_window_options("Rocx Setup".to_owned(), bounds);
        assert!(opts.is_resizable);
        assert_eq!(
            opts.window_min_size,
            Some(size(px(WIZARD_MIN_WIDTH_PX), px(WIZARD_MIN_HEIGHT_PX)))
        );
        const { assert!(WIZARD_MIN_WIDTH_PX <= WIZARD_WIDTH_PX) };
        const { assert!(WIZARD_MIN_HEIGHT_PX <= WIZARD_HEIGHT_PX) };
        assert_eq!(
            opts.titlebar.and_then(|tb| tb.title),
            Some("Rocx Setup".into())
        );
    }
}
