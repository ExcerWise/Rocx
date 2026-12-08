#![forbid(unsafe_code)]

//! First-run and re-runnable Onboarding Wizard dialog (`ActiveDialog::OnboardingWizard`).

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity,
    Window, div, px,
};
use rocx_commands::CommandRequest;
use rocx_contracts::CommandId;
use rocx_i18n::{Catalog, Locale};
use serde_json::json;

use crate::cli::CliArgs;
use crate::feature_groups::{FeatureGroup, FeatureVisibility, OnboardingPreset};
use crate::profile::DesktopSettings;
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::locale_display_name;

use super::{DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, lucide_15_icon, section_heading};

/// Steps of the Onboarding Wizard modal flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnboardingStep {
    #[default]
    Language = 0,
    Welcome = 1,
    DocumentTypes = 2,
    AdvancedTools = 3,
    Summary = 4,
}

impl OnboardingStep {
    /// All five wizard steps in display order.
    pub const ALL: [Self; 5] = [
        Self::Language,
        Self::Welcome,
        Self::DocumentTypes,
        Self::AdvancedTools,
        Self::Summary,
    ];

    /// Zero-based index of this step (`0..=4`).
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Localization key for the compact step indicator pill.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Language => "onboarding.stepLanguage",
            Self::Welcome => "onboarding.stepWelcome",
            Self::DocumentTypes => "onboarding.stepDocuments",
            Self::AdvancedTools => "onboarding.stepTools",
            Self::Summary => "onboarding.stepSummary",
        }
    }
}

/// Persistent modal state backing [`crate::state::ActiveDialog::OnboardingWizard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnboardingWizardDialogState {
    pub step: OnboardingStep,
    pub selected_locale: Locale,
    pub selected_preset: Option<OnboardingPreset>,
    pub visibility: FeatureVisibility,
    pub first_run: bool,
    pub applied: bool,
}

impl Default for OnboardingWizardDialogState {
    fn default() -> Self {
        Self::from_visibility(FeatureVisibility::all_enabled(), Locale::En, false)
    }
}

impl OnboardingWizardDialogState {
    /// Initializes wizard state from existing visibility settings and current UI locale.
    ///
    /// Starts at [`OnboardingStep::Language`] so the user chooses their application language first.
    /// On first launch (`first_run == true`), pre-selects [`OnboardingPreset::Minimal`] so
    /// stepping through to Finish creates a focused workspace, while leaving `applied = false`
    /// so skipping or closing preserves `current` groups with `onboarding_completed = true`.
    #[must_use]
    pub fn from_visibility(
        current: FeatureVisibility,
        current_locale: Locale,
        first_run: bool,
    ) -> Self {
        if first_run {
            let mut visibility = FeatureVisibility::from_preset(OnboardingPreset::Minimal);
            visibility.onboarding_completed = current.onboarding_completed;
            Self {
                step: OnboardingStep::Language,
                selected_locale: current_locale,
                selected_preset: Some(OnboardingPreset::Minimal),
                visibility,
                first_run: true,
                applied: false,
            }
        } else {
            Self {
                step: OnboardingStep::Language,
                selected_locale: current_locale,
                selected_preset: current.matching_preset(),
                visibility: current,
                first_run: false,
                applied: false,
            }
        }
    }

    /// Updates the selected application language in the wizard state.
    pub fn select_locale(&mut self, locale: Locale) {
        self.selected_locale = locale;
    }

    /// Applies an onboarding preset while keeping completion uncommitted until Finish.
    pub fn apply_preset(&mut self, preset: OnboardingPreset) {
        let completed = self.visibility.onboarding_completed;
        self.visibility = FeatureVisibility::from_preset(preset);
        self.visibility.onboarding_completed = completed;
        self.selected_preset = Some(preset);
    }

    /// Toggles one feature group and updates `selected_preset` to match if an exact preset fits.
    pub fn toggle_group(&mut self, group: FeatureGroup) {
        let next = !self.visibility.is_enabled(group);
        self.visibility.set_enabled(group, next);
        self.selected_preset = self.visibility.matching_preset();
    }

    /// Zero-based step index (`0..=4`).
    #[must_use]
    pub const fn step_index(&self) -> usize {
        self.step.index()
    }

    /// Returns `true` when the user can navigate backwards.
    #[must_use]
    pub const fn can_go_back(&self) -> bool {
        !matches!(self.step, OnboardingStep::Language)
    }

    /// Returns `true` when the wizard is on the final summary step.
    #[must_use]
    pub const fn is_last_step(&self) -> bool {
        matches!(self.step, OnboardingStep::Summary)
    }

    /// Advances to the next step if not already at [`OnboardingStep::Summary`].
    pub fn next_step(&mut self) {
        self.step = match self.step {
            OnboardingStep::Language => OnboardingStep::Welcome,
            OnboardingStep::Welcome => OnboardingStep::DocumentTypes,
            OnboardingStep::DocumentTypes => OnboardingStep::AdvancedTools,
            OnboardingStep::AdvancedTools | OnboardingStep::Summary => OnboardingStep::Summary,
        };
    }

    /// Returns to the previous step if not already at [`OnboardingStep::Language`].
    pub fn prev_step(&mut self) {
        self.step = match self.step {
            OnboardingStep::Language | OnboardingStep::Welcome => OnboardingStep::Language,
            OnboardingStep::DocumentTypes => OnboardingStep::Welcome,
            OnboardingStep::AdvancedTools => OnboardingStep::DocumentTypes,
            OnboardingStep::Summary => OnboardingStep::AdvancedTools,
        };
    }

    /// Count of enabled optional feature groups (`0..=14`).
    #[must_use]
    pub fn enabled_count(&self) -> usize {
        self.visibility.enabled_count()
    }

    /// Returns all currently enabled optional feature groups in canonical display order.
    #[must_use]
    pub fn enabled_groups(&self) -> Vec<FeatureGroup> {
        FeatureGroup::ALL
            .into_iter()
            .filter(|&group| self.visibility.is_enabled(group))
            .collect()
    }

    /// Marks the wizard applied and returns the committed visibility with `onboarding_completed = true`.
    #[must_use]
    pub fn finalize_apply(&mut self) -> FeatureVisibility {
        self.applied = true;
        self.visibility.onboarding_completed = true;
        self.visibility
    }

    /// Preserves `current` group flags and marks `onboarding_completed = true` on Skip/Dismiss.
    #[must_use]
    pub const fn finalize_skip(mut current: FeatureVisibility) -> FeatureVisibility {
        current.onboarding_completed = true;
        current
    }
}

/// Returns `true` when interactive launch should present the Onboarding Wizard automatically.
#[must_use]
pub fn should_open_onboarding_on_launch(cli: &CliArgs, settings: &DesktopSettings) -> bool {
    !settings.feature_visibility.onboarding_completed
        && !cli.no_onboarding
        && !cli.headless_probe
        && cli.smoke_exit_ms.is_none()
        && cli.open_path.is_none()
        && cli.new_from_template.is_none()
}

/// Applies committed visibility flags to workspace chrome and persisted settings, reconciling hidden UI.
pub(super) fn commit_onboarding_visibility(
    ws: &mut AppWorkspaceView,
    visibility: FeatureVisibility,
) {
    ws.state.chrome.feature_visibility = visibility;
    ws.state.settings.feature_visibility = visibility;
    ws.state.reconcile_hidden_features();
    let _ = ws.state.sync_and_persist_settings();
}

/// Confirms the wizard from Finish (or advances one step when triggered via Enter before Summary).
pub(super) fn confirm_onboarding_wizard(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if !ws.dialog_host.onboarding.is_last_step() {
        ws.dialog_host.onboarding.next_step();
        cx.notify();
        return;
    }
    let committed = ws.dialog_host.onboarding.finalize_apply();
    commit_onboarding_visibility(ws, committed);
    close_active_modal(ws, window, cx);
}

/// Skips/dismisses the wizard while marking onboarding completed so it does not auto-reopen.
pub(super) fn skip_onboarding_wizard(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let committed = OnboardingWizardDialogState::finalize_skip(ws.state.chrome.feature_visibility);
    ws.dialog_host.onboarding.applied = true;
    commit_onboarding_visibility(ws, committed);
    close_active_modal(ws, window, cx);
}

/// Applies the chosen UI language immediately so remaining wizard steps and the host update live.
pub(super) fn apply_onboarding_locale(
    ws: &mut AppWorkspaceView,
    locale: Locale,
    _window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    ws.dialog_host.onboarding.select_locale(locale);
    if let Ok(cmd_id) = CommandId::new("view.set_locale") {
        let req = CommandRequest::new(cmd_id, json!({ "locale": locale.bcp47_tag() }));
        if ws.state.session.execute_command(req).is_ok() {
            ws.state.sync_chrome_from_session();
            ws.sync_layout_direction(cx);
            ws.invalidate_visual_settings_caches();
        }
    }
    cx.notify();
}

pub(super) fn build_onboarding_wizard_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let wiz = &ws.dialog_host.onboarding;
    let body = vec![
        build_step_indicator(wiz.step, cat, cx),
        match wiz.step {
            OnboardingStep::Language => build_language_step(wiz, weak.clone(), cat, cx),
            OnboardingStep::Welcome => build_welcome_step(wiz, weak.clone(), cat, cx),
            OnboardingStep::DocumentTypes => build_group_step(
                wiz,
                2,
                "onboarding.documentsHeading",
                "onboarding.documentsSubtitle",
                weak.clone(),
                cat,
                cx,
            ),
            OnboardingStep::AdvancedTools => build_group_step(
                wiz,
                3,
                "onboarding.toolsHeading",
                "onboarding.toolsSubtitle",
                weak.clone(),
                cat,
                cx,
            ),
            OnboardingStep::Summary => build_summary_step(wiz, cat, cx),
        },
    ];
    let footer = build_wizard_footer(wiz, weak, cat, cx);
    (body, footer)
}

fn build_step_indicator(active: OnboardingStep, cat: &Catalog, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let mut row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .items_center()
        .gap_2()
        .pb_2()
        .border_b_1()
        .border_color(theme.border);

    for (idx, step) in OnboardingStep::ALL.into_iter().enumerate() {
        let is_active = step == active;
        let is_done = idx < active.index();
        let pill_bg = if is_active {
            theme.accent
        } else if is_done {
            theme.muted
        } else {
            theme.secondary
        };
        let badge_text = format!("{}", idx + 1);
        let label = cat.translate(step.label_key());
        row = row.child(
            h_flex()
                .flex_row_dir(cx)
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if is_active { theme.ring } else { theme.border })
                .bg(pill_bg)
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(20.0))
                        .h(px(20.0))
                        .rounded_full()
                        .bg(if is_active {
                            theme.primary
                        } else {
                            theme.border
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if is_active {
                            theme.primary_foreground
                        } else {
                            theme.foreground
                        })
                        .child(if is_done {
                            Icon::new(IconName::Check).size_3().into_any_element()
                        } else {
                            SharedString::from(badge_text).into_any_element()
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .line_height(gpui_kit::relative(1.4))
                        .text_color(theme.foreground)
                        .child(label),
                ),
        );
    }

    row.into_any_element()
}

fn build_language_step(
    wiz: &OnboardingWizardDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let mut grid = v_flex()
        .id("onboarding-language-scroll")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .overflow_y_scrollbar()
        .pl(px(2.0))
        .pt(px(2.0))
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_2();

    for pair in Locale::ALL.chunks(2) {
        let mut row = h_flex().flex_row_dir(cx).w_full().gap_2();
        for &loc in pair {
            let selected = wiz.selected_locale == loc;
            let weak_click = weak.clone();
            row = row.child(
                div()
                    .id(("onboarding-locale", loc as usize))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .rounded_md()
                    .border_1()
                    .border_color(if selected {
                        theme.primary
                    } else {
                        theme.border
                    })
                    .bg(if selected {
                        theme.accent
                    } else {
                        theme.background
                    })
                    .px_3()
                    .py_2()
                    .on_click(move |_, window, app| {
                        let _ = weak_click.update(app, |ws, cx| {
                            apply_onboarding_locale(ws, loc, window, cx);
                        });
                    })
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .flex_row_dir(cx)
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(if selected {
                                                theme.primary
                                            } else {
                                                theme.muted_foreground
                                            })
                                            .child(Icon::new(IconName::Globe).size_4()),
                                    )
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .line_height(gpui_kit::relative(1.4))
                                                    .text_color(theme.foreground)
                                                    .truncate()
                                                    .child(locale_display_name(loc)),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .line_height(gpui_kit::relative(1.35))
                                                    .text_color(theme.muted_foreground)
                                                    .child(loc.bcp47_tag()),
                                            ),
                                    ),
                            )
                            .child(if selected {
                                div()
                                    .flex_shrink_0()
                                    .text_color(theme.primary)
                                    .child(Icon::new(IconName::Check).size_4())
                                    .into_any_element()
                            } else {
                                div().w(px(16.0)).into_any_element()
                            }),
                    ),
            );
        }
        grid = grid.child(row);
    }

    v_flex()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .gap_2()
        .child(section_heading(
            cat.translate("onboarding.languageHeading"),
            cx,
        ))
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.45))
                .text_color(theme.muted_foreground)
                .child(cat.translate("onboarding.languageSubtitle")),
        )
        .child(
            div()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .p_2()
                .flex()
                .flex_col()
                .child(grid),
        )
        .into_any_element()
}

fn build_welcome_step(
    wiz: &OnboardingWizardDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let mut cards_list = v_flex()
        .id("onboarding-welcome-scroll")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .overflow_y_scrollbar()
        .pl(px(2.0))
        .pt(px(2.0))
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_2();

    for preset in OnboardingPreset::ALL {
        let selected = wiz.selected_preset == Some(preset);
        let weak_click = weak.clone();
        cards_list = cards_list.child(
            div()
                .id(("onboarding-preset", preset as usize))
                .w_full()
                .cursor_pointer()
                .rounded_md()
                .border_1()
                .border_color(if selected {
                    theme.primary
                } else {
                    theme.border
                })
                .bg(if selected {
                    theme.accent
                } else {
                    theme.background
                })
                .px_3()
                .py_2p5()
                .on_click(move |_, _, app| {
                    let _ = weak_click.update(app, |ws, cx| {
                        ws.dialog_host.onboarding.apply_preset(preset);
                        cx.notify();
                    });
                })
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .w_full()
                        .items_start()
                        .justify_between()
                        .gap_3()
                        .child(
                            h_flex()
                                .flex_row_dir(cx)
                                .flex_1()
                                .min_w_0()
                                .items_start()
                                .gap_3()
                                .child(
                                    div()
                                        .pt(px(2.0))
                                        .text_color(if selected {
                                            theme.primary
                                        } else {
                                            theme.muted_foreground
                                        })
                                        .child(Icon::new(preset.icon()).size_4()),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .line_height(gpui_kit::relative(1.4))
                                                .text_color(theme.foreground)
                                                .child(cat.translate(preset.label_key())),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .line_height(gpui_kit::relative(1.45))
                                                .text_color(theme.muted_foreground)
                                                .child(cat.translate(preset.description_key())),
                                        ),
                                ),
                        )
                        .child(if selected {
                            div()
                                .flex_shrink_0()
                                .pt(px(2.0))
                                .text_color(theme.primary)
                                .child(Icon::new(IconName::Check).size_4())
                                .into_any_element()
                        } else {
                            div().w(px(16.0)).into_any_element()
                        }),
                ),
        );
    }

    v_flex()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .gap_2()
        .child(section_heading(
            cat.translate("onboarding.welcomeHeading"),
            cx,
        ))
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.45))
                .text_color(theme.muted_foreground)
                .child(cat.translate("onboarding.welcomeSubtitle")),
        )
        .child(
            div()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .p_2()
                .flex()
                .flex_col()
                .child(cards_list),
        )
        .into_any_element()
}

fn build_group_step(
    wiz: &OnboardingWizardDialogState,
    wizard_step: u8,
    heading_key: &'static str,
    subtitle_key: &'static str,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let mut list = v_flex()
        .id(("onboarding-groups-scroll", usize::from(wizard_step)))
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .overflow_y_scrollbar()
        .pl(px(2.0))
        .pt(px(2.0))
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_2();

    for group in FeatureGroup::ALL
        .into_iter()
        .filter(|g| g.wizard_step() == wizard_step)
    {
        let enabled = wiz.visibility.is_enabled(group);
        let weak_row = weak.clone();
        let weak_cb = weak.clone();
        list = list.child(
            div()
                .id(("onboarding-group-card", group as usize))
                .w_full()
                .cursor_pointer()
                .rounded_md()
                .border_1()
                .border_color(if enabled { theme.ring } else { theme.border })
                .bg(if enabled {
                    theme.accent
                } else {
                    theme.background
                })
                .px_3()
                .py_2()
                .on_click(move |_, _, app| {
                    let _ = weak_row.update(app, |ws, cx| {
                        ws.dialog_host.onboarding.toggle_group(group);
                        cx.notify();
                    });
                })
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .w_full()
                        .items_start()
                        .justify_between()
                        .gap_3()
                        .child(
                            h_flex()
                                .flex_row_dir(cx)
                                .flex_1()
                                .min_w_0()
                                .items_start()
                                .gap_2p5()
                                .child(
                                    div()
                                        .pt(px(3.0))
                                        .text_color(if enabled {
                                            theme.primary
                                        } else {
                                            theme.muted_foreground
                                        })
                                        .child(Icon::new(group.icon()).size_4()),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .line_height(gpui_kit::relative(1.4))
                                                .text_color(theme.foreground)
                                                .child(cat.translate(group.question_key())),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .line_height(gpui_kit::relative(1.45))
                                                .text_color(theme.muted_foreground)
                                                .child(format!(
                                                    "{} — {}",
                                                    cat.translate(group.label_key()),
                                                    cat.translate(group.description_key()),
                                                )),
                                        ),
                                ),
                        )
                        .child(
                            div().flex_shrink_0().pt(px(2.0)).child(
                                Checkbox::new(("onboarding-group-check", group as usize))
                                    .checked(enabled)
                                    .accessibility_label(cat.translate(group.label_key()))
                                    .on_click(move |_, _, app| {
                                        let _ = weak_cb.update(app, |ws, cx| {
                                            ws.dialog_host.onboarding.toggle_group(group);
                                            cx.notify();
                                        });
                                    }),
                            ),
                        ),
                ),
        );
    }

    v_flex()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .gap_2()
        .child(section_heading(cat.translate(heading_key), cx))
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.45))
                .text_color(theme.muted_foreground)
                .child(cat.translate(subtitle_key)),
        )
        .child(
            div()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .p_2()
                .flex()
                .flex_col()
                .child(list),
        )
        .into_any_element()
}

fn build_summary_step(wiz: &OnboardingWizardDialogState, cat: &Catalog, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let enabled = wiz.enabled_groups();
    let count_msg = cat
        .translate("onboarding.summaryCount")
        .replace("{count}", &enabled.len().to_string())
        .replace("{total}", &FeatureGroup::ALL.len().to_string());

    let mut summary_list = v_flex()
        .id("onboarding-summary-scroll")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .overflow_y_scrollbar()
        .pl(px(2.0))
        .pt(px(2.0))
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_1p5();

    if enabled.is_empty() {
        summary_list = summary_list.child(
            div()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.secondary)
                .px_3()
                .py_2p5()
                .text_xs()
                .line_height(gpui_kit::relative(1.45))
                .text_color(theme.foreground)
                .child(cat.translate("onboarding.summaryMinimalOnly")),
        );
    } else {
        for group in enabled {
            summary_list = summary_list.child(
                h_flex()
                    .flex_row_dir(cx)
                    .w_full()
                    .items_center()
                    .gap_2p5()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .px_3()
                    .py_1p5()
                    .child(
                        div()
                            .text_color(theme.primary)
                            .child(Icon::new(group.icon()).size_4()),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .line_height(gpui_kit::relative(1.4))
                                    .text_color(theme.foreground)
                                    .child(cat.translate(group.label_key())),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .line_height(gpui_kit::relative(1.4))
                                    .text_color(theme.muted_foreground)
                                    .child(cat.translate(group.description_key())),
                            ),
                    ),
            );
        }
    }

    let lang_msg = cat
        .format(
            "onboarding.summaryLanguage",
            &[("language", locale_display_name(wiz.selected_locale))],
        )
        .unwrap_or_else(|_| locale_display_name(wiz.selected_locale).to_owned());

    v_flex()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .gap_2()
        .child(section_heading(
            cat.translate("onboarding.summaryHeading"),
            cx,
        ))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .line_height(gpui_kit::relative(1.45))
                .text_color(theme.foreground)
                .child(format!("{lang_msg}  •  {count_msg}")),
        )
        .child(
            div()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .p_2()
                .flex()
                .flex_col()
                .child(summary_list),
        )
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.45))
                .text_color(theme.muted_foreground)
                .child(cat.translate("onboarding.summaryHint")),
        )
        .into_any_element()
}

fn build_wizard_footer(
    wiz: &OnboardingWizardDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let weak_skip = weak.clone();
    let weak_back = weak.clone();
    let weak_next = weak;

    let mut trailing = h_flex().flex_row_dir(cx).items_center().gap_2();
    if wiz.can_go_back() {
        trailing = trailing.child(
            Button::new("onboarding-back")
                .outline()
                .icon(lucide_15_icon(IconName::ChevronLeft))
                .label(cat.translate("onboarding.back"))
                .on_click(move |_, _, app| {
                    let _ = weak_back.update(app, |ws, cx| {
                        ws.dialog_host.onboarding.prev_step();
                        cx.notify();
                    });
                }),
        );
    }

    let next_btn = if wiz.is_last_step() {
        Button::new("onboarding-finish")
            .primary()
            .icon(lucide_15_icon(IconName::Check))
            .label(cat.translate("onboarding.finish"))
    } else {
        Button::new("onboarding-next")
            .primary()
            .icon(lucide_15_icon(IconName::ChevronRight))
            .label(cat.translate("onboarding.next"))
    };
    trailing = trailing.child(next_btn.on_click(move |_, window, app| {
        let _ = weak_next.update(app, |ws, cx| {
            confirm_onboarding_wizard(ws, window, cx);
        });
    }));

    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            Button::new("onboarding-skip")
                .ghost()
                .label(cat.translate("onboarding.skip"))
                .on_click(move |_, window, app| {
                    let _ = weak_skip.update(app, |ws, cx| {
                        skip_onboarding_wizard(ws, window, cx);
                    });
                }),
        )
        .child(trailing)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn first_run_defaults_to_minimal_and_unapplied_while_skip_keeps_all() {
        let current = FeatureVisibility::new_first_run();
        let mut st = OnboardingWizardDialogState::from_visibility(current, Locale::De, true);
        assert_eq!(st.step, OnboardingStep::Language);
        assert_eq!(st.selected_locale, Locale::De);
        assert_eq!(st.selected_preset, Some(OnboardingPreset::Minimal));
        assert_eq!(st.enabled_count(), 0);
        assert!(!st.applied);
        assert!(!st.visibility.onboarding_completed);

        st.select_locale(Locale::Fr);
        assert_eq!(st.selected_locale, Locale::Fr);

        let skipped = OnboardingWizardDialogState::finalize_skip(current);
        assert!(skipped.onboarding_completed);
        assert_eq!(skipped.enabled_count(), FeatureGroup::ALL.len());

        let applied = st.finalize_apply();
        assert!(st.applied);
        assert!(applied.onboarding_completed);
        assert_eq!(applied.enabled_count(), 0);
    }

    #[test]
    fn rerun_preserves_existing_visibility_and_detects_matching_preset() {
        let academic = FeatureVisibility::from_preset(OnboardingPreset::Academic);
        let mut st = OnboardingWizardDialogState::from_visibility(academic, Locale::Ja, false);
        assert_eq!(st.step, OnboardingStep::Language);
        assert_eq!(st.selected_locale, Locale::Ja);
        assert_eq!(st.selected_preset, Some(OnboardingPreset::Academic));
        assert!(st.visibility.is_enabled(FeatureGroup::Scientific));
        assert!(!st.visibility.is_enabled(FeatureGroup::Forms));

        st.toggle_group(FeatureGroup::Forms);
        assert_eq!(st.selected_preset, None);
        assert!(st.visibility.is_enabled(FeatureGroup::Forms));

        st.toggle_group(FeatureGroup::Forms);
        assert_eq!(st.selected_preset, Some(OnboardingPreset::Academic));
    }

    #[test]
    fn preset_switch_and_step_navigation_work_within_bounds() {
        let mut st = OnboardingWizardDialogState::from_visibility(
            FeatureVisibility::new_first_run(),
            Locale::En,
            true,
        );
        assert!(!st.can_go_back());
        st.prev_step();
        assert_eq!(st.step, OnboardingStep::Language);

        st.next_step();
        assert_eq!(st.step, OnboardingStep::Welcome);
        assert!(st.can_go_back());

        st.apply_preset(OnboardingPreset::Business);
        assert_eq!(st.selected_preset, Some(OnboardingPreset::Business));
        assert!(st.visibility.is_enabled(FeatureGroup::Reviewing));
        assert!(!st.visibility.is_enabled(FeatureGroup::Math));

        st.next_step();
        assert_eq!(st.step, OnboardingStep::DocumentTypes);
        st.next_step();
        assert_eq!(st.step, OnboardingStep::AdvancedTools);
        st.next_step();
        assert_eq!(st.step, OnboardingStep::Summary);
        assert!(st.is_last_step());
        st.next_step();
        assert_eq!(st.step, OnboardingStep::Summary);

        st.prev_step();
        assert_eq!(st.step, OnboardingStep::AdvancedTools);
    }

    #[test]
    fn should_open_onboarding_respects_cli_flags_and_completion_state() {
        let mut settings = DesktopSettings {
            feature_visibility: FeatureVisibility::new_first_run(),
            ..DesktopSettings::default()
        };
        let base_cli = CliArgs::default();
        assert!(should_open_onboarding_on_launch(&base_cli, &settings));

        assert!(!should_open_onboarding_on_launch(
            &CliArgs {
                no_onboarding: true,
                ..base_cli.clone()
            },
            &settings
        ));
        assert!(!should_open_onboarding_on_launch(
            &CliArgs {
                headless_probe: true,
                ..base_cli.clone()
            },
            &settings
        ));
        assert!(!should_open_onboarding_on_launch(
            &CliArgs {
                smoke_exit_ms: Some(250),
                ..base_cli.clone()
            },
            &settings
        ));
        assert!(!should_open_onboarding_on_launch(
            &CliArgs {
                open_path: Some(PathBuf::from("doc.docx")),
                ..base_cli.clone()
            },
            &settings
        ));
        assert!(!should_open_onboarding_on_launch(
            &CliArgs {
                new_from_template: Some(PathBuf::from("tpl.dotx")),
                ..base_cli.clone()
            },
            &settings
        ));

        settings.feature_visibility.onboarding_completed = true;
        assert!(!should_open_onboarding_on_launch(&base_cli, &settings));
    }
}
