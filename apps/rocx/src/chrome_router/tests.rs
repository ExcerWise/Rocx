use std::collections::BTreeMap;

use rocx_commands::{EditorSession, SessionConfig, SlotState};
use rocx_store::TemplateUpdateOutcome;

use super::{
    ChromeActivationResult, ChromeHostCallbacks, HostChromeRouter, HostRequestedAction,
    ProjectedClassicMenuItem,
};
use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::{ActiveDialog, ActivePanel, DocumentWindowState};

#[derive(Default)]
struct RecordingCallbacks {
    view_toggles: Vec<(&'static str, bool)>,
    dialogs: Vec<(&'static str, ActiveDialog)>,
    host_actions: Vec<(&'static str, HostRequestedAction)>,
}

impl ChromeHostCallbacks for RecordingCallbacks {
    fn on_view_toggled(&mut self, slot_id: &'static str, active: bool) {
        self.view_toggles.push((slot_id, active));
    }

    fn on_open_dialog(&mut self, slot_id: &'static str, dialog: ActiveDialog) {
        self.dialogs.push((slot_id, dialog));
    }

    fn on_host_action(&mut self, slot_id: &'static str, action: HostRequestedAction) {
        self.host_actions.push((slot_id, action));
    }
}

fn collect_menu_slots(items: &[ProjectedClassicMenuItem], out: &mut BTreeMap<String, SlotState>) {
    for item in items {
        match item {
            ProjectedClassicMenuItem::Slot(slot) => {
                out.insert(slot.descriptor.id.to_owned(), slot.state.clone());
            }
            ProjectedClassicMenuItem::Separator => {}
            ProjectedClassicMenuItem::Submenu { items, .. } => {
                collect_menu_slots(items, out);
            }
        }
    }
}

fn collect_ribbon_and_classic_slots(
    state: &DocumentWindowState,
) -> (BTreeMap<String, SlotState>, BTreeMap<String, SlotState>) {
    let ribbon = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
    let menus = HostChromeRouter::project_classic_menus(&state.session, &state.chrome);
    let toolbars = HostChromeRouter::project_classic_toolbars(&state.session, &state.chrome);

    // Both Modern Ribbon and Classic Menu projections include the Review tab/menu.
    assert!(ribbon.iter().any(|t| t.id.eq_ignore_ascii_case("review")));
    assert!(menus.iter().any(|m| m.id.eq_ignore_ascii_case("review")));

    let mut ribbon_slots = BTreeMap::new();
    for tab in &ribbon {
        for grp in &tab.groups {
            for slot in &grp.slots {
                ribbon_slots.insert(slot.descriptor.id.to_owned(), slot.state.clone());
            }
        }
    }
    let mut classic_slots = BTreeMap::new();
    for menu in &menus {
        collect_menu_slots(&menu.items, &mut classic_slots);
    }
    for tb in &toolbars {
        for slot in &tb.slots {
            classic_slots.insert(slot.descriptor.id.to_owned(), slot.state.clone());
        }
    }
    (ribbon_slots, classic_slots)
}

fn assert_design_slots_enabled_and_wired(
    state: &mut DocumentWindowState,
    ribbon_slots: &BTreeMap<String, SlotState>,
    classic_slots: &BTreeMap<String, SlotState>,
) {
    for (design_slot, preset) in [
        ("design.themes", "Facet"),
        ("design.colors", "Ion"),
        ("design.fonts", "Organic"),
    ] {
        let st = ribbon_slots
            .get(design_slot)
            .expect("design slot in ribbon");
        let cls = classic_slots
            .get(design_slot)
            .expect("design slot in classic menus");
        assert!(st.enabled, "{design_slot} should be enabled");
        assert_eq!(st, cls, "design parity mismatch for `{design_slot}`");
        let mut cb = RecordingCallbacks::default();
        let res = HostChromeRouter::activate_slot(
            state,
            design_slot,
            Some(serde_json::Value::String(preset.to_owned())),
            &mut cb,
        );
        assert!(matches!(
            res,
            ChromeActivationResult::Executed { changed: true, .. }
        ));
    }
}

fn assert_host_callbacks_fire(state: &mut DocumentWindowState) {
    let mut cb = RecordingCallbacks::default();
    assert!(matches!(
        HostChromeRouter::activate_slot(state, "view.ruler", None, &mut cb),
        ChromeActivationResult::HostViewToggled {
            slot_id: "view.ruler",
            active: false
        }
    ));
    assert!(matches!(
        HostChromeRouter::activate_slot(state, "view.paragraphMarks", None, &mut cb),
        ChromeActivationResult::HostViewToggled {
            slot_id: "view.paragraphMarks",
            active: true
        }
    ));
    assert!(matches!(
        HostChromeRouter::activate_slot(state, "view.navigationPane", None, &mut cb),
        ChromeActivationResult::HostViewToggled {
            slot_id: "view.navigationPane",
            active: true
        }
    ));
    assert_eq!(state.chrome.active_panel, ActivePanel::Navigation);

    assert!(matches!(
        HostChromeRouter::activate_slot(state, "styles.inspector", None, &mut cb),
        ChromeActivationResult::HostViewToggled {
            slot_id: "styles.inspector",
            active: true
        }
    ));
    assert_eq!(state.chrome.active_panel, ActivePanel::StyleInspector);

    for (slot_id, expected_dialog) in [
        ("file.print", ActiveDialog::Print),
        ("format.tabs", ActiveDialog::Tabs),
        ("edit.pasteSpecial", ActiveDialog::PasteSpecial),
        ("help.about", ActiveDialog::About),
    ] {
        match HostChromeRouter::activate_slot(state, slot_id, None, &mut cb) {
            ChromeActivationResult::DialogOpened { dialog, .. } => {
                assert_eq!(dialog, expected_dialog);
            }
            other => panic!("expected DialogOpened for `{slot_id}`, got {other:?}"),
        }
    }
    assert!(matches!(
        HostChromeRouter::activate_slot(state, "window.newWindow", None, &mut cb),
        ChromeActivationResult::HostActionRequested {
            slot_id: "window.newWindow",
            action: HostRequestedAction::NewWindow
        }
    ));

    assert_eq!(
        cb.view_toggles,
        vec![
            ("view.ruler", false),
            ("view.paragraphMarks", true),
            ("view.navigationPane", true),
            ("styles.inspector", true),
        ]
    );
    assert_eq!(
        cb.dialogs,
        vec![
            ("file.print", ActiveDialog::Print),
            ("format.tabs", ActiveDialog::Tabs),
            ("edit.pasteSpecial", ActiveDialog::PasteSpecial),
            ("help.about", ActiveDialog::About),
        ]
    );
    assert_eq!(
        cb.host_actions,
        vec![("window.newWindow", HostRequestedAction::NewWindow)]
    );
}

fn build_table_and_drawing_session(extra_settings: &str) -> DocumentWindowState {
    use std::sync::Arc;

    use rocx_contracts::{NodeId, ResourceLimits};
    use rocx_store::{
        NodeKind, OoxmlAttribute, OoxmlElement, OoxmlPackage, PrefixTag, XmlNamespace,
        ensure_settings_part, upsert_settings_element,
    };

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    rocx_commands::execute_slot(&mut session, "insert.table", None).unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    rocx_commands::execute_slot(
        &mut session,
        "insert.image",
        Some(serde_json::json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
    )
    .unwrap();
    let saved_sel = session.selection().clone();

    let mut pkg = session.package().clone();
    ensure_settings_part(&mut pkg).unwrap();
    match extra_settings {
        "trackRevisions" => {
            let elem = OoxmlElement {
                id: NodeId(0),
                kind: NodeKind::Generic,
                prefix_tag: PrefixTag::W,
                namespace: XmlNamespace::Wml,
                local_name: Arc::from("trackRevisions"),
                meta: None,
                attributes: Box::new([]),
                children: Box::new([]),
            };
            upsert_settings_element(&mut pkg, "trackRevisions", Some(elem)).unwrap();
        }
        "readOnly" => {
            let elem = OoxmlElement {
                id: NodeId(0),
                kind: NodeKind::Generic,
                prefix_tag: PrefixTag::W,
                namespace: XmlNamespace::Wml,
                local_name: Arc::from("documentProtection"),
                meta: None,
                attributes: Box::new([
                    OoxmlAttribute::new(
                        XmlNamespace::Wml,
                        Arc::from("edit"),
                        Some(Arc::from("w")),
                        "readOnly",
                    ),
                    OoxmlAttribute::new(
                        XmlNamespace::Wml,
                        Arc::from("enforcement"),
                        Some(Arc::from("w")),
                        "1",
                    ),
                ]),
                children: Box::new([]),
            };
            upsert_settings_element(&mut pkg, "documentProtection", Some(elem)).unwrap();
        }
        other => panic!("unexpected settings mode `{other}`"),
    }

    let bytes = pkg.to_bytes().unwrap();
    let (reloaded_pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut reloaded_session =
        EditorSession::from_package(reloaded_pkg, None, SessionConfig::default()).unwrap();
    reloaded_session.set_selection(saved_sel).unwrap();

    let settings = DesktopSettings::default();
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-router-test"));
    DocumentWindowState::from_startup(
        reloaded_session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    )
}

fn assert_contextual_tab_parity(mode: &str, expected_reason: &str, text_bold_enabled: bool) {
    let state = build_table_and_drawing_session(mode);
    let ribbon = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
    assert!(
        ribbon.iter().any(|t| t.id == "table"),
        "table contextual tab must stay visible under `{mode}`"
    );
    assert!(
        ribbon.iter().any(|t| t.id == "picture"),
        "picture contextual tab must stay visible under `{mode}`"
    );

    let (ribbon_slots, classic_slots) = collect_ribbon_and_classic_slots(&state);
    let mut overlap = 0usize;
    for (id, rib_state) in &ribbon_slots {
        if let Some(cls_state) = classic_slots.get(id) {
            assert_eq!(
                rib_state, cls_state,
                "parity mismatch `{id}` under `{mode}`"
            );
            overlap += 1;
        }
    }
    assert!(overlap >= 30);

    for disabled_slot in [
        "table.insertRowBelow",
        "image.delete",
        "insert.pageBreak",
        "styles.new",
        "styles.modify",
    ] {
        let st = ribbon_slots.get(disabled_slot).expect("slot in ribbon");
        assert!(!st.enabled, "`{disabled_slot}` must disable under `{mode}`");
        assert_eq!(st.reason_key, Some(expected_reason));
    }
    let bold_st = ribbon_slots.get("text.bold").expect("text.bold in ribbon");
    assert_eq!(
        bold_st.enabled, text_bold_enabled,
        "unexpected text.bold enabled state under `{mode}`"
    );
    if !text_bold_enabled {
        assert_eq!(bold_st.reason_key, Some(expected_reason));
    }
    let import_st = HostChromeRouter::import_styles_state(&state.session);
    assert!(
        !import_st.enabled,
        "style.importFromTemplate must disable under `{mode}`"
    );
    assert_eq!(import_st.reason_key, Some(expected_reason));
    assert!(HostChromeRouter::slot_state(&state.session, &state.chrome, "styles.manage").enabled);
    assert!(
        HostChromeRouter::slot_state(&state.session, &state.chrome, "styles.inspector").enabled
    );
}

fn assert_lossy_and_dotx_save_routes_save_as() {
    // Native Markdown binds its source path while lossy PDF import and .dotx opened as new
    // document route file.save -> HostRequestedAction::SaveAs.
    let registry = rocx_io::FormatRegistry::with_builtin_codecs();
    let md_import = registry
        .import_with_auto_detect(
            b"# Heading\n\nNative markdown body",
            Some("md"),
            None,
            &rocx_io::ImportOptions::default(),
        )
        .unwrap();
    let md_session = EditorSession::from_import_result(
        md_import,
        Some(std::path::PathBuf::from("notes.md")),
        SessionConfig::default(),
    )
    .unwrap();
    assert!(!md_session.requires_save_as());
    assert!(!md_session.lifecycle().lossy_source);

    let mut seed_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    seed_session.ensure_layout().unwrap();
    let pdf_artifact = registry
        .export_bytes(
            &rocx_io::FormatId::Pdf,
            &rocx_io::ExportContext {
                package: seed_session.package(),
                layout: seed_session.cached_layout().map(std::sync::Arc::as_ref),
                fonts: None,
            },
            &rocx_io::ExportOptions::default(),
        )
        .unwrap();
    let pdf_import = registry
        .import_with_auto_detect(
            &pdf_artifact.bytes,
            Some("pdf"),
            None,
            &rocx_io::ImportOptions::default(),
        )
        .unwrap();
    let pdf_session = EditorSession::from_import_result(
        pdf_import,
        Some(std::path::PathBuf::from("scan.pdf")),
        SessionConfig::default(),
    )
    .unwrap();
    assert!(pdf_session.requires_save_as());
    assert!(pdf_session.lifecycle().lossy_source);

    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-router-test"));
    let mut pdf_state = DocumentWindowState::from_startup(
        pdf_session,
        profile.clone(),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut cb_pdf = RecordingCallbacks::default();
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut pdf_state, "file.save", None, &mut cb_pdf),
        ChromeActivationResult::HostActionRequested {
            slot_id: "file.save",
            action: HostRequestedAction::SaveAs
        }
    ));

    let dotx_bytes = rocx_store::embedded_default_normal_dotx()
        .to_bytes()
        .unwrap();
    let dotx_import = registry
        .import_with_auto_detect(
            &dotx_bytes,
            Some("dotx"),
            None,
            &rocx_io::ImportOptions {
                template_open_mode: rocx_io::TemplateOpenMode::OpenAsNewDocument,
                ..rocx_io::ImportOptions::default()
            },
        )
        .unwrap();
    let dotx_session = EditorSession::from_import_result(
        dotx_import,
        Some(std::path::PathBuf::from("Template.dotx")),
        SessionConfig::default(),
    )
    .unwrap();
    assert!(dotx_session.requires_save_as());
    let mut dotx_state = DocumentWindowState::from_startup(
        dotx_session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut cb_dotx = RecordingCallbacks::default();
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut dotx_state, "file.save", None, &mut cb_dotx),
        ChromeActivationResult::HostActionRequested {
            slot_id: "file.save",
            action: HostRequestedAction::SaveAs
        }
    ));
    assert_eq!(
        cb_pdf.host_actions,
        vec![("file.save", HostRequestedAction::SaveAs)]
    );
    assert_eq!(
        cb_dotx.host_actions,
        vec![("file.save", HostRequestedAction::SaveAs)]
    );
}

const REVIEW_SLOT_IDS: &[&str] = &[
    "review.track_changes",
    "review.markup_mode",
    "review.show_markup",
    "review.reviewing_pane",
    "review.accept",
    "review.accept_next",
    "review.accept_all",
    "review.reject",
    "review.reject_next",
    "review.reject_all",
    "review.prev_change",
    "review.next_change",
    "comment.new",
    "comment.delete",
    "comment.prev",
    "comment.next",
    "comment.show_pane",
    "compare.documents",
    "version.history",
    "version.save_named",
    "review.protectDocument",
];

fn build_protected_review_state(
    protection_edit: Option<&str>,
    with_version_store: bool,
) -> DocumentWindowState {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_contracts::{NodeId, ResourceLimits};
    use rocx_store::{
        NodeKind, OoxmlAttribute, OoxmlElement, OoxmlPackage, PrefixTag, XmlNamespace,
        ensure_settings_part, upsert_settings_element,
    };
    use rocx_versioning::{VersionStore, VersionStoreConfig};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("rocx-router-rev-{nanos}-{seq}"));
    let profile = ProfilePaths::from_root(root.clone());
    let settings = profile.ensure_initialized().unwrap();
    let version_store = with_version_store.then(|| {
        Arc::new(
            VersionStore::new(VersionStoreConfig::with_versions_root(
                profile.versions_dir(),
            ))
            .expect("version store"),
        )
    });
    let session = EditorSession::new_blank(SessionConfig {
        version_store,
        ..SessionConfig::default()
    })
    .unwrap();
    let final_session = if let Some(edit_val) = protection_edit {
        let mut pkg = session.package().clone();
        ensure_settings_part(&mut pkg).unwrap();
        let prot = OoxmlElement {
            id: NodeId(0),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("documentProtection"),
            meta: None,
            attributes: Box::new([
                OoxmlAttribute::new(
                    XmlNamespace::Wml,
                    Arc::from("edit"),
                    Some(Arc::from("w")),
                    edit_val,
                ),
                OoxmlAttribute::new(
                    XmlNamespace::Wml,
                    Arc::from("enforcement"),
                    Some(Arc::from("w")),
                    "1",
                ),
            ]),
            children: Box::new([]),
        };
        upsert_settings_element(&mut pkg, "documentProtection", Some(prot)).unwrap();
        let bytes = pkg.to_bytes().unwrap();
        let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap()
    } else {
        session
    };
    DocumentWindowState::from_startup(
        final_session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    )
}

fn assert_review_slots_parity_for_mode(protection_edit: Option<&str>) {
    let state = build_protected_review_state(protection_edit, false);
    let ribbon = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
    let menus = HostChromeRouter::project_classic_menus(&state.session, &state.chrome);
    let toolbars = HostChromeRouter::project_classic_toolbars(&state.session, &state.chrome);

    let review_tab = ribbon
        .iter()
        .find(|t| t.id == "review")
        .expect("review ribbon tab must be visible");
    let review_menu = menus
        .iter()
        .find(|m| m.id == "review")
        .expect("review classic menu must be visible");
    let reviewing_tb = toolbars
        .iter()
        .find(|tb| tb.id == "reviewing")
        .expect("reviewing classic toolbar must be projected");

    let mut rib_map = BTreeMap::new();
    for grp in &review_tab.groups {
        for slot in &grp.slots {
            rib_map.insert(slot.descriptor.id.to_owned(), slot.state.clone());
        }
    }
    let mut menu_map = BTreeMap::new();
    collect_menu_slots(&review_menu.items, &mut menu_map);
    let mut tb_map = BTreeMap::new();
    for slot in &reviewing_tb.slots {
        tb_map.insert(slot.descriptor.id.to_owned(), slot.state.clone());
    }

    for slot_id in REVIEW_SLOT_IDS {
        let r = rib_map
            .get(*slot_id)
            .unwrap_or_else(|| panic!("missing `{slot_id}` in review ribbon"));
        let m = menu_map
            .get(*slot_id)
            .unwrap_or_else(|| panic!("missing `{slot_id}` in review classic menu"));
        let t = tb_map
            .get(*slot_id)
            .unwrap_or_else(|| panic!("missing `{slot_id}` in reviewing toolbar"));
        assert_eq!(
            r, m,
            "ribbon vs classic menu parity mismatch on `{slot_id}`"
        );
        assert_eq!(
            r, t,
            "ribbon vs reviewing toolbar parity mismatch on `{slot_id}`"
        );
    }
    if protection_edit == Some("trackedChanges") {
        assert!(!rib_map["review.track_changes"].enabled);
        assert!(!rib_map["review.accept"].enabled);
        assert!(rib_map["comment.new"].enabled);
    } else if protection_edit == Some("comments") {
        assert!(rib_map["comment.new"].enabled);
        assert!(!rib_map["review.accept"].enabled);
    } else if protection_edit == Some("readOnly") {
        assert!(!rib_map["comment.new"].enabled);
        assert!(!rib_map["review.accept"].enabled);
        assert!(rib_map["review.markup_mode"].enabled);
        assert!(rib_map["review.protectDocument"].enabled);
        assert!(rib_map["review.protectDocument"].active);
    }
    let _ = std::fs::remove_dir_all(state.profile.root());
}

fn assert_review_panel_toggles(state: &mut DocumentWindowState) {
    let mut cb = RecordingCallbacks::default();
    assert_eq!(
        HostChromeRouter::activate_slot(state, "review.reviewing_pane", None, &mut cb),
        ChromeActivationResult::HostViewToggled {
            slot_id: "review.reviewing_pane",
            active: true,
        }
    );
    assert_eq!(state.chrome.active_panel, ActivePanel::Reviewing);
    assert!(state.session.reviewing_pane_open());
    assert!(!state.session.comments_pane_open());

    assert_eq!(
        HostChromeRouter::activate_slot(state, "comment.show_pane", None, &mut cb),
        ChromeActivationResult::HostViewToggled {
            slot_id: "comment.show_pane",
            active: true,
        }
    );
    assert_eq!(state.chrome.active_panel, ActivePanel::Comments);
    assert!(state.session.comments_pane_open());
    assert!(!state.session.reviewing_pane_open());

    assert_eq!(
        HostChromeRouter::activate_slot(state, "version.history", None, &mut cb),
        ChromeActivationResult::HostViewToggled {
            slot_id: "version.history",
            active: true,
        }
    );
    assert_eq!(state.chrome.active_panel, ActivePanel::VersionHistory);
    assert!(state.session.version_history_pane_open());
    assert!(!state.session.comments_pane_open());

    assert_eq!(
        HostChromeRouter::activate_slot(state, "version.history", None, &mut cb),
        ChromeActivationResult::HostViewToggled {
            slot_id: "version.history",
            active: false,
        }
    );
    assert_eq!(state.chrome.active_panel, ActivePanel::None);
    assert!(!state.session.version_history_pane_open());
}

fn assert_review_dialog_and_comment_activations(state: &mut DocumentWindowState) {
    let mut cb = RecordingCallbacks::default();
    assert_eq!(
        HostChromeRouter::activate_slot(state, "comment.new", None, &mut cb),
        ChromeActivationResult::HostViewToggled {
            slot_id: "comment.new",
            active: true,
        }
    );
    assert_eq!(state.chrome.active_panel, ActivePanel::Comments);

    assert_eq!(
        HostChromeRouter::activate_slot(state, "compare.documents", None, &mut cb),
        ChromeActivationResult::DialogOpened {
            slot_id: "compare.documents",
            dialog: ActiveDialog::CompareDocuments,
        }
    );
    assert_eq!(state.chrome.active_dialog, ActiveDialog::CompareDocuments);

    assert_eq!(
        HostChromeRouter::activate_slot(state, "version.save_named", None, &mut cb),
        ChromeActivationResult::DialogOpened {
            slot_id: "version.save_named",
            dialog: ActiveDialog::SaveNamedVersion,
        }
    );
    assert_eq!(state.chrome.active_dialog, ActiveDialog::SaveNamedVersion);

    let mut no_store_state = build_protected_review_state(Some("readOnly"), false);
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut no_store_state, "comment.new", None, &mut cb),
        ChromeActivationResult::Disabled {
            reason_key: "disabledReason.viewing",
            ..
        }
    ));
    assert_eq!(no_store_state.chrome.active_panel, ActivePanel::None);
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut no_store_state, "version.save_named", None, &mut cb),
        ChromeActivationResult::Disabled {
            reason_key: "disabledReason.noVersionHistory",
            ..
        }
    ));
    let _ = std::fs::remove_dir_all(no_store_state.profile.root());
}

fn verify_m14_slot_activations_and_parity(
    state: &mut DocumentWindowState,
    cb: &mut RecordingCallbacks,
) {
    use rocx_contracts::UiThemePreference;

    for slot_id in [
        "view.darkCanvas",
        "view.gridlines",
        "view.snapToGrid",
        "view.baselineGrid",
        "view.boundaries",
    ] {
        assert!(HostChromeRouter::slot_state(&state.session, &state.chrome, slot_id).active);
        let res = HostChromeRouter::activate_slot(state, slot_id, None, cb);
        assert!(matches!(
            res,
            ChromeActivationResult::Executed { changed: true, .. }
        ));
        assert!(!HostChromeRouter::slot_state(&state.session, &state.chrome, slot_id).active);
    }
    let theme_res = HostChromeRouter::activate_slot(
        state,
        "view.theme",
        Some(serde_json::json!("highContrastDark")),
        cb,
    );
    assert!(matches!(
        theme_res,
        ChromeActivationResult::Executed { changed: true, .. }
    ));
    assert_eq!(
        state.chrome.ui_theme_preference,
        UiThemePreference::HighContrastDark
    );

    let (rib_modern, cls_modern) = collect_ribbon_and_classic_slots(state);
    for slot_id in [
        "view.gridlines",
        "view.snapToGrid",
        "view.baselineGrid",
        "view.boundaries",
        "view.gridConfig",
    ] {
        assert!(
            rib_modern.contains_key(slot_id),
            "missing modern slot `{slot_id}`"
        );
        assert_eq!(
            rib_modern.get(slot_id),
            cls_modern.get(slot_id),
            "parity mismatch for `{slot_id}`"
        );
    }
    for excluded_classic_view in ["view.theme", "view.darkCanvas"] {
        assert!(rib_modern.contains_key(excluded_classic_view));
        assert!(!cls_modern.contains_key(excluded_classic_view));
    }

    HostChromeRouter::activate_slot(
        state,
        "view.chrome_mode",
        Some(serde_json::json!("classic")),
        cb,
    );
    let (rib_classic, cls_classic) = collect_ribbon_and_classic_slots(state);
    assert_eq!(
        rib_classic.get("view.gridlines"),
        cls_classic.get("view.gridlines")
    );
    assert!(!cls_classic.contains_key("view.theme"));
}

mod file_exit_slot;
mod ribbon_classic_projections;
mod task7_dialogs_settings;
