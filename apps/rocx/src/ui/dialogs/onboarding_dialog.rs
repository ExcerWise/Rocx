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

mod onboarding;
pub use self::onboarding::should_open_onboarding_on_launch;
pub(super) use self::onboarding::{build_onboarding_wizard_dialog, commit_onboarding_visibility};

#[cfg(test)]
mod tests;
