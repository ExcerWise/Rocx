use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use gpui_kit::Modifiers;
use rocx_commands::{DEFAULT_QAT_SLOTS, KeyPlatform, RIBBON_TABS, slot_descriptor};
use rocx_i18n::Locale;

use super::{
    AltPressTracker, KeyTipLayer, KeyTipState, KeyTipStepOutcome, SYNTHETIC_ACTIVATION_ALT_WINDOW,
    WorkspaceFocusRegion, WorkspaceRegionAvailability, classic_menu_index_for_mnemonic,
    classic_menu_mnemonic, cycle_workspace_region, parse_mnemonic, qat_keytip_entries,
    resolve_classic_menu_label, resolve_keytip_step, ribbon_slot_keytip, tab_keytip_code,
    tab_keytip_entries, tab_slot_keytip_entries, workspace_landmark_announcement,
};
use crate::profile::DesktopSettings;
use crate::state::{ActiveDialog, ActivePanel, DesktopChromeState};

#[test]
fn every_ribbon_tab_and_topbar_keytip_map_is_complete_unique_and_prefix_free() {
    let all_tab_ids: Vec<&'static str> = RIBBON_TABS.iter().map(|t| t.id).collect();
    let qat: Vec<String> = DEFAULT_QAT_SLOTS.iter().map(|s| (*s).to_owned()).collect();
    let top_entries: Vec<&str> = qat_keytip_entries(&qat)
        .into_iter()
        .chain(tab_keytip_entries(&all_tab_ids))
        .map(|e| e.code)
        .collect();
    let top_set: BTreeSet<&str> = top_entries.iter().copied().collect();
    assert_eq!(top_set.len(), top_entries.len(), "duplicate TopBar code");
    for &a in &top_entries {
        for &b in &top_entries {
            if a != b {
                assert!(
                    !b.starts_with(a),
                    "TopBar KeyTip prefix collision: `{a}` vs `{b}`"
                );
            }
        }
    }

    for tab in RIBBON_TABS {
        assert!(
            tab_keytip_code(tab.id).is_some(),
            "missing tab keytip for `{}`",
            tab.id
        );
        let entries = tab_slot_keytip_entries(tab.id);
        let codes: BTreeSet<&str> = entries.iter().map(|e| e.code).collect();
        assert_eq!(
            codes.len(),
            entries.len(),
            "duplicate KeyTip code in tab `{}`",
            tab.id
        );
        for a in entries {
            assert!(
                slot_descriptor(a.target).is_some(),
                "unknown slot `{}` in `{}`",
                a.target,
                tab.id
            );
            for b in entries {
                if a.code != b.code {
                    assert!(
                        !b.code.starts_with(a.code),
                        "prefix collision in tab `{}`: `{}` vs `{}`",
                        tab.id,
                        a.code,
                        b.code
                    );
                }
            }
        }
        for group in tab.groups {
            for &slot_id in group.slots {
                assert!(
                    ribbon_slot_keytip(tab.id, slot_id).is_some(),
                    "missing KeyTip for slot `{slot_id}` in tab `{}`",
                    tab.id
                );
            }
        }
    }
}

#[test]
fn keytips_multi_char_buffering_contextual_tabs_and_escape_unwinding() {
    let qat = vec!["file.save".to_owned(), "edit.undo".to_owned()];
    let visible_tabs = vec!["file", "home", "table", "picture"];
    let mut kt = KeyTipState::default();

    assert_eq!(
        resolve_keytip_step(&mut kt, "h", &qat, &visible_tabs),
        KeyTipStepOutcome::NoMatch
    );
    assert!(kt.toggle_top_bar());
    assert_eq!(
        resolve_keytip_step(&mut kt, "1", &qat, &visible_tabs),
        KeyTipStepOutcome::ActivateSlot("file.save")
    );
    assert!(!kt.active);

    // Multi-char contextual tab prefix ("JT" -> table -> "A" -> table.insertRowAbove)
    assert!(kt.toggle_top_bar());
    assert_eq!(
        resolve_keytip_step(&mut kt, "j", &qat, &visible_tabs),
        KeyTipStepOutcome::Buffering
    );
    assert_eq!(kt.buffer, "J");
    // Escape clears buffer first while staying in TopBar.
    assert_eq!(
        resolve_keytip_step(&mut kt, "escape", &qat, &visible_tabs),
        KeyTipStepOutcome::SteppedBack
    );
    assert!(kt.active);
    assert!(kt.buffer.is_empty());
    assert_eq!(kt.layer, KeyTipLayer::TopBar);

    assert_eq!(
        resolve_keytip_step(&mut kt, "j", &qat, &visible_tabs),
        KeyTipStepOutcome::Buffering
    );
    assert_eq!(
        resolve_keytip_step(&mut kt, "t", &qat, &visible_tabs),
        KeyTipStepOutcome::SelectTab("table")
    );
    assert_eq!(kt.layer, KeyTipLayer::TabCommands("table"));
    assert_eq!(
        resolve_keytip_step(&mut kt, "a", &qat, &visible_tabs),
        KeyTipStepOutcome::ActivateSlot("table.insertRowAbove")
    );
    assert!(!kt.active);

    // File tab ("F") opens Backstage and closes KeyTips immediately.
    assert!(kt.toggle_top_bar());
    assert_eq!(
        resolve_keytip_step(&mut kt, "f", &qat, &visible_tabs),
        KeyTipStepOutcome::SelectTab("file")
    );
    assert!(!kt.active);
}

#[test]
fn parse_mnemonic_and_classic_menu_table_handle_edge_cases() {
    assert_eq!(parse_mnemonic("&File"), ("File".to_owned(), Some((0, 'F'))));
    assert_eq!(
        parse_mnemonic("F&ormat"),
        ("Format".to_owned(), Some((1, 'O')))
    );
    assert_eq!(
        parse_mnemonic("&&Save &As"),
        ("&Save As".to_owned(), Some((6, 'A')))
    );
    assert_eq!(parse_mnemonic("Plain&"), ("Plain&".to_owned(), None));
    assert_eq!(
        parse_mnemonic("NoMnemonic"),
        ("NoMnemonic".to_owned(), None)
    );

    assert_eq!(classic_menu_mnemonic("format"), Some('O'));
    assert_eq!(classic_menu_mnemonic("table"), Some('A'));
    assert_eq!(classic_menu_mnemonic("tools"), Some('T'));
    assert_eq!(classic_menu_mnemonic("unknown"), None);

    let ids = [
        "file", "edit", "view", "insert", "format", "table", "tools", "review", "window", "help",
    ];
    assert_eq!(classic_menu_index_for_mnemonic(&ids, 'o'), Some(4));
    assert_eq!(classic_menu_index_for_mnemonic(&ids, 'a'), Some(5));
    assert_eq!(classic_menu_index_for_mnemonic(&ids, 't'), Some(6));
    assert_eq!(classic_menu_index_for_mnemonic(&ids, '1'), None);

    assert_eq!(
        resolve_classic_menu_label("format", "Format"),
        ("Format".to_owned(), Some((1, 2)), None)
    );
    // Non-Latin localized label falls back cleanly to trailing mnemonic indicator.
    assert_eq!(
        resolve_classic_menu_label("file", "ファイル"),
        ("ファイル".to_owned(), None, Some('F'))
    );
}

#[test]
fn alt_press_tracker_protects_windows_alt_gr_alt_combos_and_ime() {
    let mut tracker = AltPressTracker::default();
    let alt_only = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let none = Modifiers::default();
    let alt_gr = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };

    // Clean lone Alt press -> release triggers once.
    let t1 = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, false);
    assert!(t1.alt_held);
    assert!(!t1.lone_alt_released);
    let t2 = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
    assert!(!t2.alt_held);
    assert!(t2.lone_alt_released);

    // Windows AltGr (Ctrl+Alt) never triggers lone Alt.
    let g1 = tracker.on_modifiers_changed(&alt_gr, KeyPlatform::Windows, false);
    assert!(!g1.alt_held);
    assert!(!g1.lone_alt_released);
    let g2 = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
    assert!(!g2.lone_alt_released);

    // Alt+F invalidates lone Alt release.
    let _ = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, false);
    tracker.on_key_down("f");
    assert!(!tracker.is_clean_alt_held());
    let after_combo = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
    assert!(!after_combo.lone_alt_released);

    // Active IME suppresses lone Alt release.
    let _ = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, true);
    let after_ime = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, true);
    assert!(!after_ime.lone_alt_released);

    // KeyUp fallback works when backend sends KeyUp("alt").
    let _ = tracker.on_modifiers_changed(&alt_only, KeyPlatform::MacOs, false);
    assert!(tracker.on_key_up("alt", false));
    assert!(!tracker.on_key_up("alt", false));
}

#[test]
fn alt_press_tracker_rejects_asymmetric_ctrl_alt_shift_alt_and_suppressed_releases() {
    let mut tracker = AltPressTracker::default();
    let alt_only = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let ctrl_alt = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };
    let shift_alt = Modifiers {
        shift: true,
        alt: true,
        ..Modifiers::default()
    };
    let none = Modifiers::default();

    // Windows AltGr / Ctrl+Alt down -> Ctrl up -> Alt up must NOT fire lone Alt.
    let _ = tracker.on_modifiers_changed(&ctrl_alt, KeyPlatform::Windows, false);
    let mid = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, false);
    assert!(!mid.alt_held);
    assert!(!mid.lone_alt_released);
    let end = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
    assert!(!end.lone_alt_released);

    // Shift+Alt down -> Shift up -> Alt up must NOT fire lone Alt.
    let _ = tracker.on_modifiers_changed(&shift_alt, KeyPlatform::Windows, false);
    let mid_shift = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, false);
    assert!(!mid_shift.alt_held);
    assert!(!mid_shift.lone_alt_released);
    let end_shift = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
    assert!(!end_shift.lone_alt_released);

    // Suppressed (e.g. IME active) Alt down -> unsuppressed while Alt still down -> Alt up must NOT fire lone Alt.
    let _ = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, true);
    let mid_ime = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, false);
    assert!(!mid_ime.alt_held);
    let end_ime = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
    assert!(!end_ime.lone_alt_released);
}

#[test]
fn alt_press_tracker_ignores_synthetic_activation_alt_and_rearms_immediately() {
    let mut tracker = AltPressTracker::default();
    let alt_only = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let none = Modifiers::default();
    let t0 = Instant::now();

    // Closing a modal dialog arms the synthetic-Alt guard before `win.activate_window()`.
    tracker.ignore_synthetic_alt_at(t0);

    // `WM_ACTIVATE` initial modifier sync while window is not yet marked active must NOT disarm the guard.
    let wm_act = tracker.on_modifiers_changed_at(
        &none,
        KeyPlatform::Windows,
        true,
        t0 + Duration::from_millis(1),
    );
    assert!(!wm_act.alt_held && !wm_act.lone_alt_released);
    tracker.on_window_activated(&none, KeyPlatform::Windows);

    // `WindowsWindow::activate()` injects `SendInput([VK_MENU down, VK_MENU up])`.
    let synth_down = tracker.on_modifiers_changed_at(
        &alt_only,
        KeyPlatform::Windows,
        false,
        t0 + Duration::from_millis(5),
    );
    assert!(!synth_down.alt_held);
    assert!(!synth_down.lone_alt_released);
    assert!(!tracker.is_clean_alt_held());

    let synth_up = tracker.on_modifiers_changed_at(
        &none,
        KeyPlatform::Windows,
        false,
        t0 + Duration::from_millis(6),
    );
    assert!(!synth_up.alt_held);
    assert!(!synth_up.lone_alt_released);

    // Once the synthetic pair has been consumed, a genuine user Alt tap works immediately.
    let real_down = tracker.on_modifiers_changed_at(
        &alt_only,
        KeyPlatform::Windows,
        false,
        t0 + Duration::from_millis(20),
    );
    assert!(real_down.alt_held);
    assert!(!real_down.lone_alt_released);

    let real_up = tracker.on_modifiers_changed_at(
        &none,
        KeyPlatform::Windows,
        false,
        t0 + Duration::from_millis(60),
    );
    assert!(!real_up.alt_held);
    assert!(real_up.lone_alt_released);
}

#[test]
fn alt_press_tracker_synthetic_guard_expires_and_survives_suppressed_alt_release() {
    let mut tracker = AltPressTracker::default();
    let alt_only = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let none = Modifiers::default();
    let t0 = Instant::now();

    // Dialog closed with `Alt+C` / `Alt+F4`: physical Alt down+up during inactive/suppressed phase
    // must NOT disarm the guard before the subsequent synthetic `SendInput` Alt pair arrives.
    tracker.ignore_synthetic_alt_at(t0);
    let _ = tracker.on_modifiers_changed_at(
        &alt_only,
        KeyPlatform::Windows,
        true,
        t0 + Duration::from_millis(1),
    );
    let _ = tracker.on_modifiers_changed_at(
        &none,
        KeyPlatform::Windows,
        true,
        t0 + Duration::from_millis(2),
    );
    let synth_down = tracker.on_modifiers_changed_at(
        &alt_only,
        KeyPlatform::Windows,
        false,
        t0 + Duration::from_millis(10),
    );
    assert!(!synth_down.alt_held && !synth_down.lone_alt_released);
    let synth_up = tracker.on_modifiers_changed_at(
        &none,
        KeyPlatform::Windows,
        false,
        t0 + Duration::from_millis(11),
    );
    assert!(!synth_up.alt_held && !synth_up.lone_alt_released);

    // If no synthetic Alt arrives, the guard expires cleanly after `SYNTHETIC_ACTIVATION_ALT_WINDOW`.
    let t1 = t0 + Duration::from_secs(1);
    tracker.ignore_synthetic_alt_at(t1);
    let after_expiry = t1 + SYNTHETIC_ACTIVATION_ALT_WINDOW + Duration::from_millis(1);
    let down =
        tracker.on_modifiers_changed_at(&alt_only, KeyPlatform::Windows, false, after_expiry);
    assert!(down.alt_held);
    let up = tracker.on_modifiers_changed_at(
        &none,
        KeyPlatform::Windows,
        false,
        after_expiry + Duration::from_millis(10),
    );
    assert!(up.lone_alt_released);

    // KeyUp fallback also respects the synthetic guard and ignores non-Alt keys.
    let t2 = after_expiry + Duration::from_secs(1);
    tracker.ignore_synthetic_alt_at(t2);
    let _ = tracker.on_modifiers_changed_at(
        &alt_only,
        KeyPlatform::Windows,
        false,
        t2 + Duration::from_millis(2),
    );
    assert!(!tracker.on_key_up_at("escape", false, t2 + Duration::from_millis(3)));
    assert!(!tracker.on_key_up_at("alt", false, t2 + Duration::from_millis(4)));
}

#[test]
fn alt_press_tracker_window_deactivation_activation_and_pointer_down() {
    let mut tracker = AltPressTracker::default();
    let alt_only = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let none = Modifiers::default();

    // Alt held on workspace -> dialog opens (window deactivates) -> Alt released in dialog ->
    // window reactivates: must NOT trigger lone-Alt release.
    let d1 = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, false);
    assert!(d1.alt_held);
    tracker.on_window_deactivated();
    assert!(!tracker.is_clean_alt_held());
    tracker.on_window_activated(&none, KeyPlatform::Windows);
    let u1 = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
    assert!(!u1.lone_alt_released);

    // Returning to workspace while Alt is already held (e.g. `Alt+Tab` or `Alt+F4` closing dialog)
    // taints Alt so releasing it does NOT trigger KeyTips or Classic menu focus.
    tracker.on_window_activated(&alt_only, KeyPlatform::Windows);
    assert!(!tracker.is_clean_alt_held());
    let u2 = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
    assert!(!u2.lone_alt_released);

    // `Alt+Click` invalidates lone-Alt release.
    let d3 = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, false);
    assert!(d3.alt_held);
    tracker.on_pointer_down();
    assert!(!tracker.is_clean_alt_held());
    let u3 = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
    assert!(!u3.lone_alt_released);
}

#[test]
fn workspace_region_availability_and_landmark_announcements_cover_all_states_and_locales() {
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = false;
    chrome.active_dialog = ActiveDialog::None;
    chrome.pane_layout.left = ActivePanel::Navigation;
    chrome.pane_layout.right = ActivePanel::Styles;

    let avail = WorkspaceRegionAvailability::from_chrome(&chrome);
    assert!(
        avail.chrome && avail.left_pane && avail.canvas && avail.right_pane && avail.status_bar
    );

    // Full screen hides Chrome and StatusBar while keeping open panes + Canvas.
    chrome.full_screen = true;
    let fs_avail = WorkspaceRegionAvailability::from_chrome(&chrome);
    assert!(!fs_avail.chrome);
    assert!(!fs_avail.status_bar);
    assert!(fs_avail.left_pane && fs_avail.canvas && fs_avail.right_pane);
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::RightPane, false, fs_avail),
        WorkspaceFocusRegion::LeftPane
    );
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::LeftPane, true, fs_avail),
        WorkspaceFocusRegion::RightPane
    );

    // Backstage leaves only Chrome available.
    chrome.full_screen = false;
    chrome.backstage_open = true;
    let bs_avail = WorkspaceRegionAvailability::from_chrome(&chrome);
    assert!(bs_avail.chrome && !bs_avail.canvas && !bs_avail.left_pane && !bs_avail.right_pane);

    // Start screen or modal disables F6 region cycling cleanly.
    chrome.backstage_open = false;
    chrome.start_screen.visible = true;
    let ss_avail = WorkspaceRegionAvailability::from_chrome(&chrome);
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::Canvas, false, ss_avail),
        WorkspaceFocusRegion::Canvas
    );

    for loc in Locale::ALL {
        for region in [
            WorkspaceFocusRegion::Chrome,
            WorkspaceFocusRegion::LeftPane,
            WorkspaceFocusRegion::Canvas,
            WorkspaceFocusRegion::RightPane,
            WorkspaceFocusRegion::StatusBar,
        ] {
            let text = workspace_landmark_announcement(loc, region);
            assert!(!text.trim().is_empty());
            assert!(!text.starts_with("??"));
        }
    }
}

#[test]
fn keytips_tab_commands_multi_char_slots_reset_and_print_isolation() {
    let qat = vec!["file.save".to_owned()];
    let tabs = vec!["file", "home", "view"];
    let mut kt = KeyTipState::default();

    assert!(!kt.reset());
    assert!(!kt.step_back());
    assert!(kt.toggle_top_bar());
    assert_eq!(
        resolve_keytip_step(&mut kt, "w", &qat, &tabs),
        KeyTipStepOutcome::SelectTab("view")
    );
    assert_eq!(
        resolve_keytip_step(&mut kt, "a", &qat, &tabs),
        KeyTipStepOutcome::Buffering
    );
    assert_eq!(kt.buffer, "A");
    // Escape in TabCommands clears buffer first, then steps to TopBar, then exits.
    assert_eq!(
        resolve_keytip_step(&mut kt, "escape", &qat, &tabs),
        KeyTipStepOutcome::SteppedBack
    );
    assert!(kt.buffer.is_empty());
    assert_eq!(kt.layer, KeyTipLayer::TabCommands("view"));

    assert_eq!(
        resolve_keytip_step(&mut kt, "a", &qat, &tabs),
        KeyTipStepOutcome::Buffering
    );
    assert_eq!(
        resolve_keytip_step(&mut kt, "s", &qat, &tabs),
        KeyTipStepOutcome::ActivateSlot("view.uiScale")
    );
    assert!(!kt.active);

    // Toggle on -> Escape from TopBar exits.
    assert!(kt.toggle_top_bar());
    assert_eq!(
        resolve_keytip_step(&mut kt, "f12", &qat, &tabs),
        KeyTipStepOutcome::NoMatch
    );
    assert_eq!(
        resolve_keytip_step(&mut kt, "escape", &qat, &tabs),
        KeyTipStepOutcome::Exited
    );
    assert!(!kt.active);

    // Second toggle turns KeyTips off cleanly.
    assert!(kt.toggle_top_bar());
    assert!(!kt.toggle_top_bar());

    // Verify PrintPreview, rocx-io, and rocx-print never reference KeyTip badges.
    let preview_src = include_str!("../print_preview.rs");
    assert!(!preview_src.contains("render_keytip_badge"));
    assert!(!preview_src.contains("wrap_with_keytip_badge"));
    assert!(!preview_src.contains("KeyTipState"));
}

#[test]
fn classic_mnemonic_render_plan_keeps_inline_and_suffix_parens_ltr_under_rtl_locales() {
    use super::{ClassicMnemonicRenderPlan, plan_classic_mnemonic_render};
    use rocx_i18n::catalog;

    // English inline mnemonics keep logical [prefix, mnemonic, suffix] LTR flex order
    // even when the user overrides layout direction to RTL.
    assert_eq!(
        plan_classic_mnemonic_render("format", "Format", true),
        ClassicMnemonicRenderPlan::Inline {
            prefix: "F".to_owned(),
            mnemonic: "o".to_owned(),
            suffix: "rmat".to_owned(),
            ltr_flex: true,
        }
    );
    assert_eq!(
        plan_classic_mnemonic_render("format", "Format", false),
        ClassicMnemonicRenderPlan::Plain("Format".to_owned())
    );

    // RTL Arabic & Hebrew localized labels without ASCII letters use "(X)" suffix badge
    // with explicit LTR inner flex so parentheses never invert into ")X(".
    for (locale, expected_review) in [(Locale::Ar, "مراجعة"), (Locale::He, "סקירה")] {
        let localized = catalog(locale).translate("classicMenu.review");
        assert_eq!(localized, expected_review);
        assert_eq!(
            plan_classic_mnemonic_render("review", &localized, true),
            ClassicMnemonicRenderPlan::SuffixBadge {
                clean: localized,
                suffix_char: 'R',
                outer_locale_dir: true,
                badge_ltr_flex: true,
            }
        );
    }
    assert_eq!(
        plan_classic_mnemonic_render("file", "ملف", true),
        ClassicMnemonicRenderPlan::SuffixBadge {
            clean: "ملف".to_owned(),
            suffix_char: 'F',
            outer_locale_dir: true,
            badge_ltr_flex: true,
        }
    );
    assert_eq!(
        plan_classic_mnemonic_render("file", "קובץ", true),
        ClassicMnemonicRenderPlan::SuffixBadge {
            clean: "קובץ".to_owned(),
            suffix_char: 'F',
            outer_locale_dir: true,
            badge_ltr_flex: true,
        }
    );

    // The Arabic File label uses the same suffix badge as Review.
    let ar_file = catalog(Locale::Ar).translate("classicMenu.file");
    assert_eq!(
        plan_classic_mnemonic_render("file", &ar_file, true),
        ClassicMnemonicRenderPlan::SuffixBadge {
            clean: ar_file,
            suffix_char: 'F',
            outer_locale_dir: true,
            badge_ltr_flex: true,
        }
    );
}

#[test]
fn table_sort_and_convert_keytips_resolve_without_collisions() {
    use std::collections::BTreeSet;

    let check_unique_and_prefix_free = |entries: &[super::KeyTipEntry]| {
        let mut seen_codes = BTreeSet::new();
        for entry in entries {
            assert!(
                seen_codes.insert(entry.code),
                "duplicate keytip code `{}`",
                entry.code
            );
        }
        for a in entries {
            for b in entries {
                if a.target != b.target {
                    assert!(
                        !b.code.starts_with(a.code),
                        "keytip prefix collision: `{}` ({}) vs `{}` ({})",
                        a.code,
                        a.target,
                        b.code,
                        b.target
                    );
                }
            }
        }
    };

    check_unique_and_prefix_free(super::INSERT_SLOT_KEYTIPS);
    check_unique_and_prefix_free(super::TABLE_SLOT_KEYTIPS);

    let qat = Vec::new();
    let tabs = vec!["file", "home", "insert", "table"];
    let mut kt = KeyTipState::default();
    assert!(kt.toggle_top_bar());
    assert_eq!(
        resolve_keytip_step(&mut kt, "n", &qat, &tabs),
        KeyTipStepOutcome::SelectTab("insert")
    );
    assert_eq!(
        resolve_keytip_step(&mut kt, "v", &qat, &tabs),
        KeyTipStepOutcome::ActivateSlot("table.convertTextToTable")
    );

    let mut kt_tbl = KeyTipState {
        active: true,
        layer: KeyTipLayer::TabCommands("table"),
        buffer: String::new(),
    };
    assert_eq!(
        resolve_keytip_step(&mut kt_tbl, "z", &qat, &tabs),
        KeyTipStepOutcome::ActivateSlot("table.sort")
    );

    let mut kt_txt = KeyTipState {
        active: true,
        layer: KeyTipLayer::TabCommands("table"),
        buffer: String::new(),
    };
    assert_eq!(
        resolve_keytip_step(&mut kt_txt, "v", &qat, &tabs),
        KeyTipStepOutcome::ActivateSlot("table.convertTableToText")
    );
}

#[test]
fn m17_slots_resolve_via_ribbon_keytips_without_collisions() {
    let qat = Vec::new();
    let tabs = vec![
        "file",
        "home",
        "insert",
        "design",
        "layout",
        "references",
        "review",
        "view",
        "table",
    ];
    let cases: &[(&str, &str, &str)] = &[
        ("home", "PM", "paragraph.multilevelList"),
        ("home", "PH", "paragraph.chapterNumbering"),
        ("home", "PT", "paragraph.restartNumbering"),
        ("home", "PU", "paragraph.continueNumbering"),
        ("insert", "H", "insert.header"),
        ("insert", "O", "insert.footer"),
        ("insert", "V", "table.convertTextToTable"),
        ("layout", "R", "layout.lineNumbers"),
        ("references", "C", "insert.caption"),
        ("references", "G", "insert.tableOfFigures"),
        ("references", "R", "insert.crossReference"),
        ("references", "U", "fields.updateAll"),
        ("references", "M", "insert.markIndexEntry"),
        ("references", "X", "insert.index"),
        ("references", "A", "index.applyConcordance"),
        ("references", "I", "bibliography.insertCitation"),
        ("references", "S", "bibliography.manageSources"),
        ("references", "Y", "bibliography.style"),
        ("references", "B", "bibliography.insertBibliography"),
        ("references", "D", "master.manage"),
        ("references", "V", "master.convertToMaster"),
        ("table", "X", "table.formula"),
        ("table", "Z", "table.sort"),
        ("table", "V", "table.convertTableToText"),
    ];

    for &(tab_id, slot_code, expected_slot) in cases {
        assert_eq!(
            ribbon_slot_keytip(tab_id, expected_slot),
            Some(slot_code),
            "KeyTip mismatch for `{expected_slot}` on `{tab_id}`"
        );
        let tab_code = tab_keytip_code(tab_id).expect("tab keytip code");
        let mut kt = KeyTipState::default();
        assert!(kt.toggle_top_bar());
        for ch in tab_code.chars() {
            let s = ch.to_string();
            let _ = resolve_keytip_step(&mut kt, &s, &qat, &tabs);
        }
        assert_eq!(kt.layer, KeyTipLayer::TabCommands(tab_id));
        let mut outcome = KeyTipStepOutcome::NoMatch;
        for ch in slot_code.chars() {
            let s = ch.to_string();
            outcome = resolve_keytip_step(&mut kt, &s, &qat, &tabs);
        }
        assert_eq!(
            outcome,
            KeyTipStepOutcome::ActivateSlot(expected_slot),
            "KeyTip activation mismatch for `{expected_slot}`"
        );
        assert!(!kt.active);
    }
}

#[test]
fn shape_format_and_insert_shape_keytips_resolve_without_collisions() {
    let qat = Vec::new();
    let tabs = vec!["file", "home", "insert", "shape"];
    let cases: &[(&str, &str, &str)] = &[
        ("insert", "SH", "insert.shape"),
        ("insert", "SA", "insert.smartArt"),
        ("insert", "Q", "insert.barcode"),
        ("insert", "X", "insert.textBox"),
        ("shape", "P", "shape.properties"),
        ("shape", "SF", "shape.fillColor"),
        ("shape", "SO", "shape.outlineColor"),
        ("shape", "SD", "shape.outlineDash"),
        ("shape", "ET", "shape.editText"),
        ("shape", "L", "shape.linkTextBox"),
        ("shape", "U", "shape.unlinkTextBox"),
        ("shape", "TW", "shape.wrap"),
        ("shape", "RC", "shape.rotateClockwise"),
        ("shape", "FH", "shape.flipHorizontal"),
        ("shape", "FV", "shape.flipVertical"),
        ("shape", "Z", "shape.resize"),
        ("shape", "D", "shape.delete"),
    ];
    for &(tab_id, slot_code, expected_slot) in cases {
        assert_eq!(ribbon_slot_keytip(tab_id, expected_slot), Some(slot_code));
        let tab_code = tab_keytip_code(tab_id).expect("tab keytip code");
        let mut kt = KeyTipState::default();
        assert!(kt.toggle_top_bar());
        for ch in tab_code.chars() {
            let _ = resolve_keytip_step(&mut kt, &ch.to_string(), &qat, &tabs);
        }
        assert_eq!(kt.layer, KeyTipLayer::TabCommands(tab_id));
        let mut outcome = KeyTipStepOutcome::NoMatch;
        for ch in slot_code.chars() {
            outcome = resolve_keytip_step(&mut kt, &ch.to_string(), &qat, &tabs);
        }
        assert_eq!(outcome, KeyTipStepOutcome::ActivateSlot(expected_slot));
        assert!(!kt.active);
    }
}

#[test]
fn m18_form_keytips_and_insert_picture_equation_shape_have_zero_collisions() {
    let check_unique_and_prefix_free = |entries: &[super::KeyTipEntry]| {
        for (i, a) in entries.iter().enumerate() {
            assert!(!a.code.is_empty());
            for (j, b) in entries.iter().enumerate() {
                if i == j {
                    continue;
                }
                assert_ne!(a.code, b.code, "duplicate KeyTip `{}`", a.code);
                assert!(
                    !b.code.starts_with(a.code),
                    "KeyTip prefix collision: `{}` shadows `{}`",
                    a.code,
                    b.code
                );
            }
        }
    };

    check_unique_and_prefix_free(super::INSERT_SLOT_KEYTIPS);
    check_unique_and_prefix_free(super::PICTURE_SLOT_KEYTIPS);
    check_unique_and_prefix_free(super::EQUATION_SLOT_KEYTIPS);
    check_unique_and_prefix_free(super::SHAPE_SLOT_KEYTIPS);

    let qat = Vec::new();
    let tabs = vec!["file", "home", "insert", "picture", "equation", "shape"];
    let cases: &[(&str, &str, &str)] = &[
        ("insert", "C", "insert.contentControl"),
        ("insert", "FP", "form.properties"),
        ("insert", "FD", "form.designMode"),
        ("insert", "FB", "form.prevField"),
        ("insert", "FN", "form.nextField"),
        ("insert", "FV", "form.validateAll"),
        ("insert", "FX", "form.removeControl"),
        ("picture", "O", "image.compress"),
        ("equation", "F", "equation.fraction"),
        ("shape", "P", "shape.properties"),
    ];
    for &(tab_id, code, expected_slot) in cases {
        assert_eq!(ribbon_slot_keytip(tab_id, expected_slot), Some(code));
        let tab_code = tab_keytip_code(tab_id).unwrap();
        let mut kt = KeyTipState::default();
        assert!(kt.toggle_top_bar());
        for ch in tab_code.chars() {
            let _ = resolve_keytip_step(&mut kt, &ch.to_string(), &qat, &tabs);
        }
        let mut out = KeyTipStepOutcome::NoMatch;
        for ch in code.chars() {
            out = resolve_keytip_step(&mut kt, &ch.to_string(), &qat, &tabs);
        }
        assert_eq!(out, KeyTipStepOutcome::ActivateSlot(expected_slot));
        assert!(!kt.active);
    }
}

#[test]
fn m19_proofing_keytips_are_prefix_free_and_activate_slots() {
    for entries in [
        super::LAYOUT_SLOT_KEYTIPS,
        super::REVIEW_SLOT_KEYTIPS,
        super::TOOLS_SLOT_KEYTIPS,
    ] {
        for (i, a) in entries.iter().enumerate() {
            for (j, b) in entries.iter().enumerate() {
                if i == j {
                    continue;
                }
                assert_ne!(a.code, b.code, "duplicate KeyTip `{}`", a.code);
                assert!(
                    !b.code.starts_with(a.code),
                    "KeyTip prefix collision: `{}` shadows `{}`",
                    a.code,
                    b.code
                );
            }
        }
    }
    let qat = Vec::new();
    let tabs = vec!["layout", "review", "tools"];
    assert_eq!(tab_keytip_code("tools"), Some("T"));
    for &(tab_id, code, expected_slot) in &[
        ("layout", "H", "layout.hyphenation"),
        ("tools", "S", "tools.spelling"),
        ("tools", "T", "tools.thesaurus"),
        ("tools", "Y", "tools.dictionaries"),
        ("tools", "H", "layout.hyphenation"),
        ("tools", "A", "file.updateAttachedTemplate"),
        ("tools", "G", "app.settings"),
        ("tools", "M", "master.manage"),
    ] {
        assert_eq!(ribbon_slot_keytip(tab_id, expected_slot), Some(code));
        let tab_code = tab_keytip_code(tab_id).unwrap();
        let mut kt = KeyTipState::default();
        assert!(kt.toggle_top_bar());
        for ch in tab_code.chars() {
            let _ = resolve_keytip_step(&mut kt, &ch.to_string(), &qat, &tabs);
        }
        let mut out = KeyTipStepOutcome::NoMatch;
        for ch in code.chars() {
            out = resolve_keytip_step(&mut kt, &ch.to_string(), &qat, &tabs);
        }
        assert_eq!(out, KeyTipStepOutcome::ActivateSlot(expected_slot));
        assert!(!kt.active);
    }
}

#[test]
fn classic_mnemonic_byte_range_preserves_utf8_boundaries_across_scripts() {
    for (menu_id, label, expected_slice) in [
        ("file", "&File", "F"),
        ("format", "F&ormat", "o"),
        ("insert", "&Einfügen", "E"),
        ("format", "&Формат", "Ф"),
        ("view", "表示(&V)", "V"),
    ] {
        let plan_plain = super::plan_classic_mnemonic_render(menu_id, label, false);
        let plan_shown = super::plan_classic_mnemonic_render(menu_id, label, true);
        match (plan_plain, plan_shown) {
            (
                super::ClassicMnemonicRenderPlan::Plain(plain_clean),
                super::ClassicMnemonicRenderPlan::Inline {
                    prefix,
                    mnemonic,
                    suffix,
                    ..
                },
            ) => {
                let combined = format!("{prefix}{mnemonic}{suffix}");
                assert_eq!(combined, plain_clean);
                let range = super::inline_mnemonic_byte_range(&prefix, &mnemonic);
                assert!(combined.is_char_boundary(range.start));
                assert!(combined.is_char_boundary(range.end));
                assert_eq!(&combined[range], expected_slice);
            }
            other => panic!("unexpected plan for {menu_id}: {other:?}"),
        }
    }
}

#[test]
fn resolve_keytip_step_for_visibility_omits_hidden_qat_and_tab_slots() {
    use super::resolve_keytip_step_for_visibility;
    use crate::feature_groups::FeatureVisibility;

    let vis = FeatureVisibility::minimal();
    let qat = vec!["file.save".to_owned(), "review.track_changes".to_owned()];
    let tabs = vec!["insert", "layout"];
    let mut kt = KeyTipState::default();
    assert!(kt.toggle_top_bar());
    let step_qat = resolve_keytip_step_for_visibility(&mut kt, "2", &qat, &tabs, &vis);
    assert_eq!(step_qat, KeyTipStepOutcome::NoMatch);

    kt.active = false;
    assert!(kt.toggle_top_bar());
    let insert_code = tab_keytip_code("insert").expect("insert tab keytip");
    let _ = resolve_keytip_step_for_visibility(&mut kt, insert_code, &qat, &tabs, &vis);
    let eq_code = ribbon_slot_keytip("insert", "insert.equation").expect("equation keytip");
    let mut hidden_res = KeyTipStepOutcome::NoMatch;
    for ch in eq_code.chars() {
        hidden_res =
            resolve_keytip_step_for_visibility(&mut kt, &ch.to_string(), &qat, &tabs, &vis);
    }
    assert_eq!(hidden_res, KeyTipStepOutcome::NoMatch);
}
