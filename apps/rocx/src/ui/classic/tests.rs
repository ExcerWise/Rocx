use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::{Bounds, ClickEvent, KeyboardButton, KeyboardClickEvent, MouseClickEvent};
use rocx_commands::{
    CLASSIC_MENUS, CLASSIC_TOOLBARS, ChromeMode, CommandRequest, EditorSession, RIBBON_TABS,
    SessionConfig, SlotState, execute_slot,
};
use rocx_contracts::CommandId;
use rocx_i18n::{Locale, TextDirection, catalog};
use rocx_paint_ir::Rgba8;
use rocx_paint_ir::painter::PaintOptions;
use rocx_store::TemplateUpdateOutcome;
use serde_json::json;

use crate::chrome_router::{HostChromeRouter, ProjectedClassicMenuItem};
use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::{ActiveDialog, DesktopChromeState, DocumentWindowState};
use crate::tile_cache::PagePaintCache;
use crate::ui::handle_workspace_escape_state;
use crate::ui::ribbon::{
    backstage_update_template_payload, filter_recent_files_for_sandbox, visible_ribbon_tabs,
};

use super::{
    ClassicMenuBarState, ClassicToolbarKind, MenuBarNavOutcome, all_classic_menu_label_keys,
    should_activate_trigger_on_click, toggle_classic_toolbar_visibility, visible_classic_menus,
    visible_classic_toolbars,
};

fn collect_menu_slot_states(
    items: &[ProjectedClassicMenuItem],
    out: &mut BTreeMap<String, SlotState>,
) {
    for item in items {
        match item {
            ProjectedClassicMenuItem::Slot(slot) => {
                out.insert(slot.descriptor.id.to_owned(), slot.state.clone());
            }
            ProjectedClassicMenuItem::Separator => {}
            ProjectedClassicMenuItem::Submenu { items, .. } => {
                collect_menu_slot_states(items, out);
            }
        }
    }
}

#[test]
fn classic_menus_and_toolbars_project_identical_slot_states_to_modern_ribbon() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    execute_slot(&mut session, "insert.table", None).expect("insert table");
    let chrome = DesktopChromeState::from_settings(&DesktopSettings::default());

    let ribbon = visible_ribbon_tabs(&session, &chrome);
    let menus = visible_classic_menus(&session, &chrome);
    let toolbars = visible_classic_toolbars(&session, &chrome);

    let menu_ids: Vec<&str> = menus.iter().map(|m| m.id).collect();
    assert_eq!(
        menu_ids,
        vec![
            "file", "edit", "view", "insert", "format", "table", "tools", "review", "window",
            "help"
        ]
    );
    assert!(menus.iter().any(|m| m.id.eq_ignore_ascii_case("review")));

    let toolbar_ids: Vec<&str> = toolbars.iter().map(|t| t.id).collect();
    assert_eq!(toolbar_ids, vec!["standard", "formatting", "redaction"]);

    let mut ribbon_states: BTreeMap<String, SlotState> = BTreeMap::new();
    for tab in &ribbon {
        for grp in &tab.groups {
            for slot in &grp.slots {
                ribbon_states.insert(slot.descriptor.id.to_owned(), slot.state.clone());
            }
        }
    }

    let mut classic_states: BTreeMap<String, SlotState> = BTreeMap::new();
    for menu in &menus {
        collect_menu_slot_states(&menu.items, &mut classic_states);
    }
    for tb in &toolbars {
        for slot in &tb.slots {
            classic_states.insert(slot.descriptor.id.to_owned(), slot.state.clone());
        }
    }

    for menu in CLASSIC_MENUS {
        assert!(menus.iter().any(|m| m.id == menu.id));
    }
    for tb in CLASSIC_TOOLBARS {
        if tb.id != "reviewing" {
            assert!(toolbars.iter().any(|t| t.id == tb.id));
        }
    }
    assert!(RIBBON_TABS.iter().any(|tab| tab.id == "review"));

    for (id, classic_st) in &classic_states {
        if let Some(ribbon_st) = ribbon_states.get(id) {
            assert_eq!(
                classic_st, ribbon_st,
                "SlotState parity mismatch for `{id}`"
            );
        } else {
            assert_eq!(
                classic_st,
                &HostChromeRouter::slot_state(&session, &chrome, id)
            );
        }
    }
}

#[test]
fn classic_toolbar_visibility_toggles_standard_and_formatting_bars_independently() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-classic-tb-{nanos}"));
    let profile = ProfilePaths::from_root(root.clone());
    let settings = profile.ensure_initialized().expect("init profile");
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    assert_eq!(
        visible_classic_toolbars(&state.session, &state.chrome)
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>(),
        vec!["standard", "formatting", "redaction"]
    );

    let std_visible = toggle_classic_toolbar_visibility(&mut state, ClassicToolbarKind::Standard);
    assert!(!std_visible);
    assert!(!state.chrome.show_classic_standard_toolbar);
    assert!(state.chrome.show_classic_formatting_toolbar);
    assert_eq!(
        visible_classic_toolbars(&state.session, &state.chrome)
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>(),
        vec!["formatting", "redaction"]
    );

    let reloaded_1 = DesktopSettings::load(&profile.settings_path()).expect("reload 1");
    assert!(!reloaded_1.show_classic_standard_toolbar);
    assert!(reloaded_1.show_classic_formatting_toolbar);

    let fmt_visible = toggle_classic_toolbar_visibility(&mut state, ClassicToolbarKind::Formatting);
    assert!(!fmt_visible);
    assert_eq!(
        visible_classic_toolbars(&state.session, &state.chrome)
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>(),
        vec!["redaction"]
    );

    let reloaded_2 = DesktopSettings::load(&profile.settings_path()).expect("reload 2");
    assert!(!reloaded_2.show_classic_standard_toolbar);
    assert!(!reloaded_2.show_classic_formatting_toolbar);
    assert!(reloaded_2.show_classic_redaction_toolbar);

    let redact_visible =
        toggle_classic_toolbar_visibility(&mut state, ClassicToolbarKind::Redaction);
    assert!(!redact_visible);
    assert!(visible_classic_toolbars(&state.session, &state.chrome).is_empty());

    let reloaded_3 = DesktopSettings::load(&profile.settings_path()).expect("reload 3");
    assert!(!reloaded_3.show_classic_redaction_toolbar);

    let std_restored = toggle_classic_toolbar_visibility(&mut state, ClassicToolbarKind::Standard);
    assert!(std_restored);
    assert_eq!(
        visible_classic_toolbars(&state.session, &state.chrome)
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>(),
        vec!["standard"]
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn live_switching_between_modern_ribbon_and_classic_menus_preserves_revision_selection_undo_and_dirty_state()
 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-live-switch-{nanos}"));
    let profile = ProfilePaths::from_root(root.clone());
    let settings = profile.ensure_initialized().expect("init profile");
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello Classic" }),
        ))
        .expect("insert text");
    execute_slot(&mut session, "text.bold", Some(json!(true))).expect("bold");
    execute_slot(&mut session, "insert.table", None).expect("insert table");

    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let rev_before = state.session.snapshot().revision;
    let sel_before = state.session.selection().clone();
    let dirty_before = state.session.snapshot().dirty;
    let can_undo_before = state.session.snapshot().can_undo;
    assert!(dirty_before);
    assert!(can_undo_before);

    let layout_before = state
        .session
        .ensure_layout()
        .expect("layout before")
        .clone();
    let paint_opts = PaintOptions {
        include_proofing_squiggles: true,
        include_selection_highlights: Vec::new(),
        paper_color: Rgba8::WHITE,
        ..PaintOptions::default()
    };
    let mut paint_cache_before = PagePaintCache::default();
    paint_cache_before
        .ensure_painted(
            rev_before,
            &layout_before,
            state.session.package(),
            state.session.fonts(),
            &paint_opts,
        )
        .expect("paint before");
    let page_hashes_before = paint_cache_before.page_hashes().to_vec();

    execute_slot(&mut state.session, "view.chrome_mode", None).expect("to classic");
    state.chrome.chrome_mode = state.session.chrome_mode();
    assert_eq!(state.session.chrome_mode(), ChromeMode::ClassicMenus);
    state.sync_and_persist_settings().expect("persist classic");

    let saved_classic = DesktopSettings::load(&profile.settings_path()).expect("load classic");
    assert_eq!(saved_classic.chrome_mode, ChromeMode::ClassicMenus);

    execute_slot(&mut state.session, "view.chrome_mode", None).expect("back to modern");
    state.chrome.chrome_mode = state.session.chrome_mode();
    assert_eq!(state.session.chrome_mode(), ChromeMode::ModernRibbon);

    for (loc, expected_dir) in [
        (Locale::En, TextDirection::Ltr),
        (Locale::Ar, TextDirection::Rtl),
        (Locale::He, TextDirection::Rtl),
        (Locale::Fr, TextDirection::Ltr),
        (Locale::ZhCn, TextDirection::Ltr),
    ] {
        execute_slot(
            &mut state.session,
            "view.setLocale",
            Some(json!(loc.bcp47_tag())),
        )
        .expect("setLocale");
        assert_eq!(state.session.direction(), expected_dir);
    }
    state.sync_and_persist_settings().expect("persist locale");
    let saved_locale = DesktopSettings::load(&profile.settings_path()).expect("load locale");
    assert_eq!(saved_locale.locale, Locale::ZhCn);

    execute_slot(&mut state.session, "view.direction", None).expect("toggle direction rtl");
    assert_eq!(state.session.direction(), TextDirection::Rtl);
    execute_slot(&mut state.session, "view.direction", None).expect("toggle direction ltr");
    assert_eq!(state.session.direction(), TextDirection::Ltr);

    assert_eq!(state.session.snapshot().revision, rev_before);
    assert_eq!(state.session.selection(), &sel_before);
    assert_eq!(state.session.snapshot().dirty, dirty_before);
    assert_eq!(state.session.snapshot().can_undo, can_undo_before);
    assert!(state.session.cached_layout().is_some());

    let layout_after = state.session.ensure_layout().expect("layout after").clone();
    let mut paint_cache_after = PagePaintCache::default();
    paint_cache_after
        .ensure_painted(
            rev_before,
            &layout_after,
            state.session.package(),
            state.session.fonts(),
            &paint_opts,
        )
        .expect("paint after");
    assert_eq!(
        paint_cache_after.page_hashes(),
        page_hashes_before.as_slice()
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn all_classic_menu_and_submenu_labels_resolve_non_missing_across_all_14_locales() {
    let keys = all_classic_menu_label_keys();
    assert!(!keys.is_empty());
    assert!(keys.contains(&"classicMenu.toolbars"));
    assert!(keys.contains(&"classicMenu.toolbarStandard"));
    assert!(keys.contains(&"classicMenu.toolbarFormatting"));
    assert!(keys.contains(&"classicToolbar.reviewing"));

    for loc in Locale::ALL {
        let cat = catalog(loc);
        for key in &keys {
            let text = cat.translate(key);
            assert!(
                !text.trim().is_empty() && !text.starts_with("??"),
                "missing or empty i18n key `{key}` in locale {}",
                loc.bcp47_tag()
            );
        }
    }
}

#[test]
fn classic_menu_bar_keyboard_traversal_and_rtl_mirroring_behave_deterministically() {
    let mut bar = ClassicMenuBarState::default();
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    let visible_menus = visible_classic_menus(&session, &chrome);
    assert_eq!(bar.menu_count, 10);
    assert_eq!(bar.menu_count, visible_menus.len());

    assert_eq!(
        bar.handle_key("f10", false),
        MenuBarNavOutcome::FocusMenu(0)
    );
    assert_eq!(
        bar.handle_key("left", false),
        MenuBarNavOutcome::FocusMenu(9)
    );
    assert_eq!(
        bar.handle_key("down", false),
        MenuBarNavOutcome::OpenMenu(9)
    );
    assert!(visible_menus.get(9).is_some());
    bar.active_menu = None;
    bar.focused_menu = Some(9);
    assert_eq!(
        bar.handle_key("right", false),
        MenuBarNavOutcome::FocusMenu(0)
    );
    assert_eq!(
        bar.handle_key("down", false),
        MenuBarNavOutcome::OpenMenu(0)
    );
    assert_eq!(bar.active_menu, Some(0));

    // Hover while open switches top menu immediately; hover when closed is ignored.
    assert_eq!(bar.hover_at(2), Some(2));
    assert_eq!(bar.active_menu, Some(2));

    // In LTR, visual Right advances to 3; in RTL, visual Left advances to 4 and visual Right goes back to 3.
    assert_eq!(
        bar.handle_key("right", false),
        MenuBarNavOutcome::OpenMenu(3)
    );
    assert_eq!(bar.handle_key("left", true), MenuBarNavOutcome::OpenMenu(4));
    assert_eq!(
        bar.handle_key("right", true),
        MenuBarNavOutcome::OpenMenu(3)
    );

    // Escape restores focus to canvas and clears open/hover switching.
    assert_eq!(
        bar.handle_key("escape", false),
        MenuBarNavOutcome::RestoreCanvasFocus
    );
    assert_eq!(bar.active_menu, None);
    assert_eq!(bar.focused_menu, None);
    assert_eq!(bar.hover_at(1), None);
}

#[test]
fn classic_file_and_template_helpers_honor_sandbox_and_confirm_payload() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-classic-sb-{nanos}"));
    let allowed_dir = root.join("allowed");
    let outside_dir = root.join("outside");
    let profile = ProfilePaths::from_root(root.join("profile"));
    profile.ensure_initialized().expect("init profile");
    std::fs::create_dir_all(&allowed_dir).expect("mkdir allowed");
    std::fs::create_dir_all(&outside_dir).expect("mkdir outside");

    let allowed_doc = allowed_dir.join("in.docx");
    let outside_doc = outside_dir.join("out.docx");
    std::fs::write(&allowed_doc, b"ok").expect("write allowed");
    std::fs::write(&outside_doc, b"no").expect("write outside");

    let sandbox =
        rocx_commands::PathSandbox::confined(vec![allowed_dir.clone()], vec![allowed_dir]);
    let filtered = filter_recent_files_for_sandbox(&[allowed_doc.clone(), outside_doc], &sandbox);
    assert_eq!(filtered, vec![allowed_doc]);

    let confined_payload = backstage_update_template_payload(&profile, &sandbox);
    assert!(confined_payload.get("templatesDir").is_none());

    let open_sandbox = rocx_commands::PathSandbox::unrestricted();
    let ok_payload = backstage_update_template_payload(&profile, &open_sandbox);
    assert_eq!(
        ok_payload.get("confirm").and_then(|v| v.as_bool()),
        Some(true)
    );
    let templates_dir = ok_payload
        .get("templatesDir")
        .and_then(|v| v.as_str())
        .map(PathBuf::from)
        .expect("templatesDir present");
    assert_eq!(templates_dir, profile.templates_dir());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tab_focused_menu_trigger_resolution_and_non_mouse_click_activation() {
    let mut bar = ClassicMenuBarState::default();
    assert_eq!(bar.focused_or_active_index(), None);

    // Simulate Tab focus landing directly on trigger 3 (`insert`) without prior F10.
    for key in ["enter", "space", "down"] {
        let mut key_bar = ClassicMenuBarState::default();
        key_bar.sync_live_focus(Some(3));
        assert_eq!(key_bar.focused_or_active_index(), Some(3));
        assert_eq!(
            key_bar.handle_key(key, false),
            MenuBarNavOutcome::OpenMenu(3)
        );
    }

    // Left/Right arrow navigation from a Tab-focused trigger works in both LTR and RTL.
    bar.sync_live_focus(Some(2));
    assert_eq!(
        bar.handle_key("left", false),
        MenuBarNavOutcome::FocusMenu(1)
    );
    assert_eq!(
        bar.handle_key("right", false),
        MenuBarNavOutcome::FocusMenu(2)
    );
    assert_eq!(
        bar.handle_key("left", true),
        MenuBarNavOutcome::FocusMenu(3)
    );
    assert_eq!(
        bar.handle_key("right", true),
        MenuBarNavOutcome::FocusMenu(2)
    );

    // `.on_click` activates only for keyboard / UIA Invoke, skipping mouse clicks already handled on mouse_down.
    let mouse_click = ClickEvent::Mouse(MouseClickEvent::default());
    assert!(!should_activate_trigger_on_click(&mouse_click));

    for button in [KeyboardButton::Enter, KeyboardButton::Space] {
        let kb_click = ClickEvent::Keyboard(KeyboardClickEvent {
            button,
            bounds: Bounds::default(),
        });
        assert!(should_activate_trigger_on_click(&kb_click));
    }
}

#[test]
fn focus_out_clears_stale_menu_focus_so_escape_and_f10_do_not_hijack() {
    let mut bar = ClassicMenuBarState::default();
    assert_eq!(
        bar.handle_key("f10", false),
        MenuBarNavOutcome::FocusMenu(0)
    );
    assert_eq!(bar.focused_or_active_index(), Some(0));

    // Opening a dropdown moves focus to the PopupMenu; blur must not clear while a menu is open.
    assert_eq!(bar.open_menu(0), MenuBarNavOutcome::OpenMenu(0));
    assert!(!bar.clear_stale_focus_on_blur(None));
    assert_eq!(bar.active_menu, Some(0));

    // Dismiss popup, re-focus menu bar via F10, then blur focus to canvas / open dialog.
    assert_eq!(
        bar.close_restore_canvas(),
        MenuBarNavOutcome::RestoreCanvasFocus
    );
    assert_eq!(
        bar.handle_key("f10", false),
        MenuBarNavOutcome::FocusMenu(0)
    );
    assert!(bar.clear_stale_focus_on_blur(None));
    assert_eq!(bar.focused_or_active_index(), None);

    // Stale menu state is gone: Escape closes the active dialog cleanly and next F10 focuses File.
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.active_dialog = ActiveDialog::Font;
    assert_eq!(handle_workspace_escape_state(&mut chrome), (true, None));
    assert_eq!(chrome.active_dialog, ActiveDialog::None);
    assert_eq!(
        bar.handle_key("f10", false),
        MenuBarNavOutcome::FocusMenu(0)
    );
}

#[test]
fn classic_menu_build_data_tracks_manage_styles_slot_parity() {
    let session = EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-classic-mng"));
    let state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let callbacks = super::ClassicMenuCallbacks {
        on_slot: std::rc::Rc::new(|_, _, _, _| {}),
        on_save_as_template: std::rc::Rc::new(|_, _| {}),
        on_open_recent: std::rc::Rc::new(|_, _, _| {}),
        on_new_from_template_path: std::rc::Rc::new(|_, _, _| {}),
        on_toggle_toolbar: std::rc::Rc::new(|_, _, _| {}),
        on_reset_toolbar_rows: std::rc::Rc::new(|_, _| {}),
        on_open_color_picker: None,
    };
    let expected_enabled =
        HostChromeRouter::slot_state(&state.session, &state.chrome, "styles.manage").enabled;
    let data = super::ClassicMenuBuildData::from_workspace(
        super::ClassicMenuWorkspaceInputs {
            state: &state,
            styles: &[],
            active_style_id: None,
            recent_files: None,
            personal_templates: &[],
            reviewers: &[],
            author_colors: &BTreeMap::new(),
        },
        callbacks,
    );
    assert_eq!(data.manage_styles_enabled, expected_enabled);
    assert!(!data.show_reviewing);
    assert_eq!(
        data.toolbar_reviewing_label,
        catalog(state.session.locale()).translate("classicToolbar.reviewing")
    );
}

#[test]
fn classic_menu_triggers_do_not_drop_or_reorder_menus() {
    let count = HostChromeRouter::visible_classic_menu_headers(
        &EditorSession::new_blank(SessionConfig::default()).expect("blank"),
    )
    .len();
    assert_eq!(count, CLASSIC_MENUS.len());
}

#[test]
fn classic_review_menu_and_reviewing_toolbar_toggle_and_wrap_at_ten_menus() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-classic-rev-{nanos}"));
    let profile = ProfilePaths::from_root(root.clone());
    let settings = profile.ensure_initialized().expect("init profile");
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let mut bar = ClassicMenuBarState::default();
    let visible_menus = visible_classic_menus(&state.session, &state.chrome);
    assert_eq!(bar.menu_count, 10);
    assert_eq!(visible_menus.len(), 10);
    assert_eq!(visible_menus[7].id, "review");

    assert_eq!(
        bar.handle_key("f10", false),
        MenuBarNavOutcome::FocusMenu(0)
    );
    assert_eq!(
        bar.handle_key("left", false),
        MenuBarNavOutcome::FocusMenu(9)
    );
    assert_eq!(
        bar.handle_key("right", false),
        MenuBarNavOutcome::FocusMenu(0)
    );

    assert!(!state.chrome.show_classic_reviewing_toolbar);
    assert!(
        !visible_classic_toolbars(&state.session, &state.chrome)
            .iter()
            .any(|tb| tb.id == "reviewing")
    );

    let shown = toggle_classic_toolbar_visibility(&mut state, ClassicToolbarKind::Reviewing);
    assert!(shown);
    assert!(state.chrome.show_classic_reviewing_toolbar);
    assert!(
        visible_classic_toolbars(&state.session, &state.chrome)
            .iter()
            .any(|tb| tb.id == "reviewing")
    );
    let reloaded_on = DesktopSettings::load(&profile.settings_path()).expect("reload on");
    assert!(reloaded_on.show_classic_reviewing_toolbar);

    let hidden = toggle_classic_toolbar_visibility(&mut state, ClassicToolbarKind::Reviewing);
    assert!(!hidden);
    assert!(!state.chrome.show_classic_reviewing_toolbar);
    let reloaded_off = DesktopSettings::load(&profile.settings_path()).expect("reload off");
    assert!(!reloaded_off.show_classic_reviewing_toolbar);

    all_classic_menu_and_submenu_labels_resolve_non_missing_across_all_14_locales();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn classic_redaction_toolbar_defaults_visible_and_toggles_with_persistence() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-classic-red-{nanos}"));
    let profile = ProfilePaths::from_root(root.clone());
    let settings = profile.ensure_initialized().expect("init profile");
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    assert!(state.chrome.show_classic_redaction_toolbar);
    assert!(
        visible_classic_toolbars(&state.session, &state.chrome)
            .iter()
            .any(|tb| tb.id == "redaction")
    );
    assert!(
        HostChromeRouter::slot_state(&state.session, &state.chrome, "review.redactPreview").enabled
    );
    assert!(
        HostChromeRouter::slot_state(&state.session, &state.chrome, "review.redactPreview").active
    );

    let hidden = toggle_classic_toolbar_visibility(&mut state, ClassicToolbarKind::Redaction);
    assert!(!hidden);
    let reloaded_off = DesktopSettings::load(&profile.settings_path()).expect("reload off");
    assert!(!reloaded_off.show_classic_redaction_toolbar);

    let shown = toggle_classic_toolbar_visibility(&mut state, ClassicToolbarKind::Redaction);
    assert!(shown);
    let reloaded_on = DesktopSettings::load(&profile.settings_path()).expect("reload on");
    assert!(reloaded_on.show_classic_redaction_toolbar);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn classic_menu_scroll_max_height_only_enables_scrolling_when_menu_exceeds_viewport() {
    assert_eq!(
        super::classic_menu_scroll_max_height(10, 2, 68.0, 800.0),
        None
    );
    assert_eq!(
        super::classic_menu_scroll_max_height(20, 3, 68.0, 900.0),
        None
    );
    assert_eq!(
        super::classic_menu_scroll_max_height(40, 4, 68.0, 600.0),
        Some(520.0)
    );
    assert_eq!(
        super::classic_menu_scroll_max_height(0, 0, 68.0, 150.0),
        None
    );
    assert_eq!(
        super::classic_menu_scroll_max_height(10, 2, f32::NAN, 600.0),
        None
    );
    assert_eq!(
        super::classic_menu_scroll_max_height(10, 2, 68.0, f32::INFINITY),
        None
    );
}

#[test]
fn classic_menu_scroll_max_height_caps_to_available_below_trigger() {
    // Trigger near top bar (bottom 34px) in 500px viewport -> 500 - 34 - 12 = 454px.
    let near_top = super::classic_menu_scroll_max_height(20, 3, 34.0, 500.0)
        .expect("tall menu must cap below top trigger");
    assert!((near_top - 454.0).abs() < 0.01);
    assert!(
        34.0 + super::CLASSIC_MENU_ATTACH_OFFSET_Y_PX
            + near_top
            + super::CLASSIC_MENU_OUTER_CHROME_ALLOWANCE_PX
            <= 500.0 - super::CLASSIC_MENU_VIEWPORT_SNAP_MARGIN_PX
    );

    // Trigger below titlebar + menu bar (bottom 68px) in 500px viewport -> 420px.
    let below_bar = super::classic_menu_scroll_max_height(20, 3, 68.0, 500.0)
        .expect("tall menu must cap below menu bar");
    assert!((below_bar - 420.0).abs() < 0.01);
    assert!(
        68.0 + super::CLASSIC_MENU_ATTACH_OFFSET_Y_PX
            + below_bar
            + super::CLASSIC_MENU_OUTER_CHROME_ALLOWANCE_PX
            <= 500.0 - super::CLASSIC_MENU_VIEWPORT_SNAP_MARGIN_PX
    );

    // Very small viewport clamps available height to >= 120.0.
    assert_eq!(
        super::classic_menu_scroll_max_height(10, 2, 68.0, 150.0),
        Some(120.0)
    );
    assert_eq!(
        super::classic_menu_scroll_max_height(10, 2, 68.0, 40.0),
        Some(120.0)
    );

    // Scaled chrome (e.g. 1.5x UI scale) enables scrolling sooner while keeping the same pixel cap.
    assert_eq!(
        super::classic_menu_scroll_max_height_for_scale(15, 2, 68.0, 650.0, 1.0),
        None
    );
    let scaled = super::classic_menu_scroll_max_height_for_scale(15, 2, 68.0, 650.0, 1.5)
        .expect("1.5x scaled menu must cap below bar");
    assert!((scaled - 570.0).abs() < 0.01);
    assert!(
        68.0 + super::CLASSIC_MENU_ATTACH_OFFSET_Y_PX
            + scaled
            + super::CLASSIC_MENU_OUTER_CHROME_ALLOWANCE_PX
            <= 650.0 - super::CLASSIC_MENU_VIEWPORT_SNAP_MARGIN_PX
    );
}

#[test]
fn classic_menu_entry_count_and_scrollbar_gutter_cover_tall_menus() {
    use gpui_kit::component::scroll::Scrollbar;
    use rocx_commands::{EditorSession, SessionConfig};

    use crate::chrome_router::HostChromeRouter;
    use crate::profile::{DesktopSettings, ProfilePaths};
    use crate::state::DocumentWindowState;

    assert!(
        super::CLASSIC_MENU_SCROLLBAR_GUTTER_PX >= f32::from(Scrollbar::width()),
        "scrollbar gutter must reserve at least Scrollbar::width()"
    );
    const {
        assert!(super::CLASSIC_MENU_FALLBACK_OFFSET_Y_PX >= 34.0);
    }

    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-classic-counts"));
    let state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let callbacks = super::ClassicMenuCallbacks {
        on_slot: std::rc::Rc::new(|_, _, _, _| {}),
        on_save_as_template: std::rc::Rc::new(|_, _| {}),
        on_open_recent: std::rc::Rc::new(|_, _, _| {}),
        on_new_from_template_path: std::rc::Rc::new(|_, _, _| {}),
        on_toggle_toolbar: std::rc::Rc::new(|_, _, _| {}),
        on_reset_toolbar_rows: std::rc::Rc::new(|_, _| {}),
        on_open_color_picker: None,
    };
    let data = super::ClassicMenuBuildData::from_workspace(
        super::ClassicMenuWorkspaceInputs {
            state: &state,
            styles: &[],
            active_style_id: None,
            recent_files: None,
            personal_templates: &[],
            reviewers: &[],
            author_colors: &BTreeMap::new(),
        },
        callbacks,
    );

    let menus = HostChromeRouter::project_classic_menus(&state.session, &state.chrome);
    let view_menu = menus.iter().find(|m| m.id == "view").expect("view menu");
    let (view_items, view_seps) = super::count_classic_menu_entries(view_menu, &data);
    let tools = menus.iter().find(|m| m.id == "tools").expect("tools menu");
    let (tools_items, tools_seps) = super::count_classic_menu_entries(tools, &data);
    assert!(data.edition_tools.is_empty());
    let mut extended = data.clone();
    extended
        .edition_tools
        .push(("Extra tool".into(), std::rc::Rc::new(|_, _| {})));
    assert_eq!(
        super::count_classic_menu_entries(tools, &extended),
        (tools_items + 1, tools_seps + 1)
    );
    assert_eq!(
        super::count_classic_menu_entries(view_menu, &extended),
        (view_items, view_seps)
    );
    assert!(view_items > 10);
    assert!(view_seps >= 1);
    assert!(
        super::classic_menu_scroll_max_height(view_items, view_seps, 68.0, 500.0).is_some(),
        "View menu must scroll on a 500px viewport"
    );

    let file_menu = menus.iter().find(|m| m.id == "file").expect("file menu");
    let (file_items_no_recent, file_seps_no_recent) =
        super::count_classic_menu_entries(file_menu, &data);
    let mut data_with_recent = data.clone();
    data_with_recent
        .recent_files
        .push(std::path::PathBuf::from("sample.docx"));
    let (file_items_with_recent, file_seps_with_recent) =
        super::count_classic_menu_entries(file_menu, &data_with_recent);
    assert_eq!(file_items_with_recent, file_items_no_recent + 1);
    assert_eq!(file_seps_with_recent, file_seps_no_recent + 1);

    let lib_idx = file_menu
        .items
        .iter()
        .position(|item| {
            matches!(
                item,
                crate::chrome_router::ProjectedClassicMenuItem::Slot(s)
                    if s.descriptor.id == "file.documentLibrary"
            )
        })
        .expect("file.documentLibrary in projected file menu");
    let props_idx = file_menu
        .items
        .iter()
        .position(|item| {
            matches!(
                item,
                crate::chrome_router::ProjectedClassicMenuItem::Slot(s)
                    if s.descriptor.id == "file.properties"
            )
        })
        .expect("file.properties in projected file menu");
    assert_eq!(lib_idx, props_idx + 1);
}

#[test]
fn resolve_trigger_bottom_px_handles_missing_zero_height_and_valid_bounds() {
    use gpui_kit::{Bounds, point, px, size};

    assert!((super::resolve_trigger_bottom_px(None) - 68.0).abs() < 0.01);

    let zero_height = Bounds {
        origin: point(px(12.0), px(34.0)),
        size: size(px(48.0), px(0.0)),
    };
    assert!((super::resolve_trigger_bottom_px(Some(zero_height)) - 68.0).abs() < 0.01);

    let valid = Bounds {
        origin: point(px(12.0), px(34.0)),
        size: size(px(48.0), px(30.0)),
    };
    assert!((super::resolve_trigger_bottom_px(Some(valid)) - 64.0).abs() < 0.01);
}

#[test]
fn classic_leaf_popup_menu_item_filters_empty_shortcuts_and_applies_gutter() {
    use gpui_kit::component::menu::PopupMenuItem;

    assert_eq!(
        super::resolve_classic_leaf_row_layout(None, 0.0),
        (None, None)
    );
    assert_eq!(
        super::resolve_classic_leaf_row_layout(Some(String::new()), -4.0),
        (None, None)
    );
    assert_eq!(
        super::resolve_classic_leaf_row_layout(Some("Ctrl+O".to_owned()), 0.0),
        (Some("Ctrl+O".to_owned()), None)
    );
    assert_eq!(
        super::resolve_classic_leaf_row_layout(Some(String::new()), f32::NAN),
        (None, None)
    );
    assert_eq!(
        super::resolve_classic_leaf_row_layout(
            Some("Ctrl+O".to_owned()),
            super::CLASSIC_MENU_SCROLLBAR_GUTTER_PX
        ),
        (
            Some("Ctrl+O".to_owned()),
            Some(super::CLASSIC_MENU_SCROLLBAR_GUTTER_PX)
        )
    );

    assert!(matches!(
        super::classic_leaf_popup_menu_item("Open".to_owned(), None, 0.0),
        PopupMenuItem::Item { ref label, .. } if label == "Open"
    ));
    assert!(matches!(
        super::classic_leaf_popup_menu_item("Open".to_owned(), Some(String::new()), -2.0),
        PopupMenuItem::Item { ref label, .. } if label == "Open"
    ));
    assert!(matches!(
        super::classic_leaf_popup_menu_item("Open".to_owned(), Some("Ctrl+O".to_owned()), 0.0),
        PopupMenuItem::ElementItem { .. }
    ));
    assert!(matches!(
        super::classic_leaf_popup_menu_item(
            "Open".to_owned(),
            None,
            super::CLASSIC_MENU_SCROLLBAR_GUTTER_PX
        ),
        PopupMenuItem::ElementItem { .. }
    ));
    assert!(matches!(
        super::classic_leaf_popup_menu_item(
            "Open".to_owned(),
            Some(String::new()),
            super::CLASSIC_MENU_SCROLLBAR_GUTTER_PX
        ),
        PopupMenuItem::ElementItem { .. }
    ));
    assert!(matches!(
        super::classic_leaf_popup_menu_item(
            "Open".to_owned(),
            Some("Ctrl+O".to_owned()),
            super::CLASSIC_MENU_SCROLLBAR_GUTTER_PX
        ),
        PopupMenuItem::ElementItem { .. }
    ));
}

#[test]
fn classic_view_menu_marks_style_spotlight_checkable_and_tracks_session_state() {
    use rocx_commands::{EditorSession, SessionConfig};

    use crate::chrome_router::HostChromeRouter;
    use crate::profile::DesktopSettings;
    use crate::state::DesktopChromeState;

    assert!(super::is_checkable_menu_slot("view.styleSpotlight"));
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    let menus_off = HostChromeRouter::project_classic_menus(&session, &chrome);
    let view_off = menus_off
        .iter()
        .find(|m| m.id == "view")
        .expect("view menu");
    let spot_off = view_off
        .items
        .iter()
        .find_map(|item| match item {
            crate::chrome_router::ProjectedClassicMenuItem::Slot(s)
                if s.descriptor.id == "view.styleSpotlight" =>
            {
                Some(s)
            }
            _ => None,
        })
        .expect("view.styleSpotlight in Classic View menu");
    assert!(!spot_off.state.active);

    session.set_show_style_spotlight(true);
    chrome.show_style_spotlight = true;
    let menus_on = HostChromeRouter::project_classic_menus(&session, &chrome);
    let view_on = menus_on.iter().find(|m| m.id == "view").expect("view menu");
    let spot_on = view_on
        .items
        .iter()
        .find_map(|item| match item {
            crate::chrome_router::ProjectedClassicMenuItem::Slot(s)
                if s.descriptor.id == "view.styleSpotlight" =>
            {
                Some(s)
            }
            _ => None,
        })
        .expect("view.styleSpotlight in Classic View menu");
    assert!(spot_on.state.active);
}

#[test]
fn issue12_format_recent_menu_entry_splits_filename_and_full_path() {
    let p = std::path::PathBuf::from("P:/Work/Reports/Q4-Summary.docx");
    let (name, parent_dir) = super::format_recent_menu_entry(&p);
    assert_eq!(name, "Q4-Summary.docx");
    assert!(parent_dir.contains("Reports") && !parent_dir.contains("Q4-Summary.docx"));

    let root_like = std::path::Path::new("/");
    let (fallback_name, fallback_parent) = super::format_recent_menu_entry(root_like);
    assert_eq!(fallback_name, "Document.docx");
    assert_eq!(fallback_parent, "");
}

#[test]
fn resolve_recent_submenu_max_widths_respects_scale_viewport_and_invalid_inputs() {
    let eps = 1e-4;

    // Standard viewport and default 16px rem size.
    let (popup, text) = super::resolve_recent_submenu_max_widths_px(1280.0, 16.0);
    assert!((popup - 500.0).abs() < eps);
    assert!((text - 456.0).abs() < eps);

    // UI chrome scaling: 0.75x (12px), 1.5x (24px), 2.0x (32px).
    for rem in [12.0_f32, 24.0, 32.0] {
        let (popup, text) = super::resolve_recent_submenu_max_widths_px(2560.0, rem);
        let expected_popup = 31.25 * rem;
        let expected_chrome = 2.75 * rem;
        assert!((popup - expected_popup).abs() < eps);
        assert!(((popup - text) - expected_chrome).abs() < eps);
    }

    // Narrow viewport at default rem.
    let (popup, text) = super::resolve_recent_submenu_max_widths_px(400.0, 16.0);
    assert!((popup - 368.0).abs() < eps);
    assert!((text - 324.0).abs() < eps);

    // Narrow viewport with large rem.
    let (popup, text) = super::resolve_recent_submenu_max_widths_px(600.0, 24.0);
    assert!((popup - 568.0).abs() < eps);
    assert!(((popup - text) - (2.75 * 24.0)).abs() < eps);

    // Extreme narrow viewport with large scale keeps minimum text column width.
    let (popup, text) = super::resolve_recent_submenu_max_widths_px(150.0, 32.0);
    assert!(text >= 96.0 - eps);
    assert!(((popup - text) - (2.75 * 32.0)).abs() < eps);

    // Non-finite, zero, and negative inputs fall back safely.
    for (vw, rem) in [
        (f32::NAN, f32::NAN),
        (f32::INFINITY, f32::INFINITY),
        (f32::NEG_INFINITY, f32::NEG_INFINITY),
        (0.0, 0.0),
        (-50.0, -16.0),
    ] {
        let (popup, text) = super::resolve_recent_submenu_max_widths_px(vw, rem);
        assert!(popup.is_finite() && text.is_finite());
        assert!((popup - 500.0).abs() < eps);
        assert!((text - 456.0).abs() < eps);
    }
}
