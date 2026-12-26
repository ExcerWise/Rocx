use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::{
    Bounds, Display, FlexDirection, Hsla, IntoElement as _, Length, Overflow, Styled as _, div,
    point, px, size,
};
use rocx_install::platform::mock::MockBackend;
use rocx_install::{
    AssociationPreset, InstallEngine, InstallIdentity, InstallProgressEvent, InstallReport,
    InstallScope, PayloadSource, PlatformKind,
};
use rocx_io::FormatId;

use super::{
    InstallerWizardState, MAX_PROGRESS_LOG_LINES, WIZARD_HEIGHT_PX, WIZARD_MIN_HEIGHT_PX,
    WIZARD_MIN_WIDTH_PX, WIZARD_SCROLLBAR_GUTTER_PX, WIZARD_WIDTH_PX, WizardAction, WizardStep,
    associations_list_frame, associations_list_viewport, progress_log_viewport,
    scrollable_step_body, wizard_body_slot, wizard_window_options,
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

    let mut frame = associations_list_frame(viewport, Hsla::default(), Hsla::default());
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

#[test]
fn progress_state_transitions_cover_begin_apply_and_finish() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-installer-progress-test-{nanos}"));
    let backend = MockBackend::new(PlatformKind::Windows, root.join("os"));
    let engine = InstallEngine::new(InstallIdentity::community("0.1.0"), backend);
    let mut state = InstallerWizardState::from_engine(&engine);

    state.begin_progress("Verifying installer payload...");
    assert_eq!(state.step, WizardStep::Progress);
    assert!(state.in_progress);
    assert_eq!(state.progress_fraction, 0.0);
    assert_eq!(state.progress_step, 0);
    assert_eq!(state.progress_total_steps, 0);
    assert_eq!(state.progress_message, "Verifying installer payload...");
    assert_eq!(state.progress_detail, None);
    assert_eq!(state.progress_log, vec!["Verifying installer payload..."]);

    // go_back must be ignored while in_progress.
    state.go_back();
    assert_eq!(state.step, WizardStep::Progress);

    let ev1 = InstallProgressEvent::phase(1, 5, "Extracting application files")
        .with_item_progress(1, 2, "rocx.exe");
    state.apply_progress(&ev1);
    assert_eq!(state.progress_step, 1);
    assert_eq!(state.progress_total_steps, 5);
    assert!((state.progress_fraction - 0.1).abs() < 1e-6);
    assert_eq!(state.progress_detail.as_deref(), Some("rocx.exe"));
    assert_eq!(
        state.progress_log.last().map(String::as_str),
        Some("[1/5] Extracting application files - rocx.exe")
    );

    // Duplicate consecutive events do not duplicate log lines.
    state.apply_progress(&ev1);
    assert_eq!(state.progress_log.len(), 2);

    // Lower fraction event must not regress displayed fraction.
    let ev_lower = InstallProgressEvent::phase(1, 5, "Preparing");
    state.apply_progress(&ev_lower);
    assert!((state.progress_fraction - 0.1).abs() < 1e-6);
    assert_eq!(state.progress_detail, None);

    let report = InstallReport {
        platform: PlatformKind::Windows,
        scope: InstallScope::User,
        dry_run: false,
        install_dir: root.join("Rocx"),
        files_affected: 2,
        registered_formats: vec!["docx".to_owned()],
        requires_os_default_apps_confirmation: false,
        notes: Vec::new(),
    };
    state.finish_progress(Ok(report.clone()), None);
    assert_eq!(state.step, WizardStep::Result);
    assert!(!state.in_progress);
    assert_eq!(state.progress_fraction, 1.0);
    assert_eq!(state.progress_detail, None);
    assert_eq!(state.last_report, Some(report));
    assert_eq!(state.last_error, None);
    assert_eq!(
        state.progress_log.last().map(String::as_str),
        Some("Completed.")
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn progress_state_handles_error_finish_and_bounded_log_capacity() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-installer-progress-err-{nanos}"));
    let backend = MockBackend::new(PlatformKind::Windows, root.join("os"));
    let engine = InstallEngine::new(InstallIdentity::community("0.1.0"), backend);
    let mut state = InstallerWizardState::from_engine(&engine);

    // Error completion path.
    state.begin_progress("Removing Rocx...");
    state.finish_progress(Err("permission denied".to_owned()), None);
    assert_eq!(state.step, WizardStep::Result);
    assert!(!state.in_progress);
    assert_eq!(state.last_report, None);
    assert_eq!(state.last_error.as_deref(), Some("permission denied"));
    assert_eq!(
        state.progress_log.last().map(String::as_str),
        Some("Failed: permission denied")
    );

    // Log stays bounded at MAX_PROGRESS_LOG_LINES.
    state.begin_progress("Start");
    for i in 0..(MAX_PROGRESS_LOG_LINES + 20) {
        let ev = InstallProgressEvent::phase(1, 1, "Copy").with_item_progress(
            i as u64,
            (MAX_PROGRESS_LOG_LINES + 20) as u64,
            format!("f{i}"),
        );
        state.apply_progress(&ev);
    }
    assert_eq!(state.progress_log.len(), MAX_PROGRESS_LOG_LINES);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn progress_log_viewport_has_no_border_and_reserves_scrollbar_gutter() {
    let mut viewport = progress_log_viewport(div());
    let style = viewport.style();
    assert!(
        style.border_widths.top.is_none()
            && style.border_widths.right.is_none()
            && style.border_widths.bottom.is_none()
            && style.border_widths.left.is_none(),
        "progress log viewport must not carry borders that scroll with contents"
    );
    assert_eq!(style.flex_grow, Some(1.0));
    assert_eq!(style.min_size.height, Some(Length::from(px(0.0))));
    assert_eq!(
        style.padding.right,
        Some(px(WIZARD_SCROLLBAR_GUTTER_PX).into()),
        "progress log viewport must reserve right scrollbar gutter"
    );
}
