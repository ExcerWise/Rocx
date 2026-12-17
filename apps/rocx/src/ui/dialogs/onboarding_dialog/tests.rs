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
