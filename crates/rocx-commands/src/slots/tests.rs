use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::{ControlErrorCode, ResourceLimits};
use rocx_i18n::{Locale, TextDirection, catalog};
use rocx_layout::CaretPosition;
use rocx_store::{OoxmlPackage, StoryScope, TransactionOptions, TreeDocOp, WML_NS, XmlNamespace};
use serde_json::{Value, json};

use super::{
    CLASSIC_MENUS, CLASSIC_TOOLBARS, ClassicMenuItem, RIBBON_TABS, SLOT_REGISTRY, SlotDispatchKind,
    execute_slot, find_picture_xfrm, slot_descriptor, slot_state,
};
use crate::commands::CommandRegistry;
use crate::error::CommandError;
use crate::selection::DocumentSelection;
use crate::session::{ChromeMode, EditorSession, SessionConfig};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_slots_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn collect_menu_slots_and_labels(
    items: &[ClassicMenuItem],
    slots: &mut Vec<&'static str>,
    labels: &mut Vec<&'static str>,
) {
    for item in items {
        match item {
            ClassicMenuItem::Slot(id) => slots.push(*id),
            ClassicMenuItem::Separator => {}
            ClassicMenuItem::Submenu { label_key, items } => {
                labels.push(*label_key);
                collect_menu_slots_and_labels(items, slots, labels);
            }
        }
    }
}

fn collect_and_validate_registry(all_label_keys: &mut Vec<&'static str>) {
    let registry = CommandRegistry::default_builtin();
    let mut seen_slots = BTreeSet::new();

    for desc in SLOT_REGISTRY {
        assert!(
            seen_slots.insert(desc.id),
            "duplicate SlotId `{}` in SLOT_REGISTRY",
            desc.id
        );
        all_label_keys.push(desc.label_key);
        if let Some(tip) = desc.tooltip_key {
            all_label_keys.push(tip);
        }
        if let Some(cmd) = desc.command {
            assert!(
                registry.contains(cmd),
                "R8 violation: slot `{}` references unregistered command `{cmd}`",
                desc.id
            );
        } else if matches!(
            desc.dispatch,
            SlotDispatchKind::Save | SlotDispatchKind::Export
        ) {
            panic!("Save/Export slot `{}` should reference command", desc.id);
        }
    }
}

fn collect_and_validate_chrome_layouts(all_label_keys: &mut Vec<&'static str>) {
    for tab in RIBBON_TABS {
        all_label_keys.push(tab.label_key);
        for grp in tab.groups {
            all_label_keys.push(grp.label_key);
            for slot_id in grp.slots {
                assert!(
                    slot_descriptor(slot_id).is_some(),
                    "Ribbon tab `{}` group `{}` references unknown slot `{slot_id}`",
                    tab.id,
                    grp.id
                );
            }
        }
    }

    for menu in CLASSIC_MENUS {
        all_label_keys.push(menu.label_key);
        let mut menu_slots = Vec::new();
        collect_menu_slots_and_labels(menu.items, &mut menu_slots, all_label_keys);
        for slot_id in menu_slots {
            assert!(
                slot_descriptor(slot_id).is_some(),
                "Classic menu `{}` references unknown slot `{slot_id}`",
                menu.id
            );
        }
    }

    for tb in CLASSIC_TOOLBARS {
        all_label_keys.push(tb.label_key);
        for slot_id in tb.slots {
            assert!(
                slot_descriptor(slot_id).is_some(),
                "Classic toolbar `{}` references unknown slot `{slot_id}`",
                tb.id
            );
        }
    }
}

fn verify_labels_across_all_locales(label_keys: &[&'static str]) {
    for locale in Locale::ALL {
        let cat = catalog(locale);
        for key in label_keys {
            let text = cat.get(key).unwrap_or_else(|| {
                panic!("missing i18n key `{key}` in locale {}", locale.bcp47_tag())
            });
            assert!(
                !text.trim().is_empty(),
                "empty i18n key `{key}` in locale {}",
                locale.bcp47_tag()
            );
        }
    }
}

fn selected_drawing_xfrm_attrs(
    session: &EditorSession,
) -> (Option<String>, Option<String>, Option<String>) {
    let drawing_id = session
        .selection()
        .selected_drawing()
        .expect("drawing selected");
    let drawing = rocx_store::ops::find_element_in_part(session.package().main_part(), drawing_id)
        .expect("drawing element exists");
    let xfrm = find_picture_xfrm(drawing).expect("a:xfrm element exists");
    (
        xfrm.attr(&XmlNamespace::None, "rot").map(str::to_owned),
        xfrm.attr(&XmlNamespace::None, "flipH").map(str::to_owned),
        xfrm.attr(&XmlNamespace::None, "flipV").map(str::to_owned),
    )
}

fn assert_slots_reject_none_and_null(session: &mut EditorSession, slot_ids: &[&str]) {
    for slot_id in slot_ids {
        for val in [None, Some(Value::Null)] {
            let err = execute_slot(session, slot_id, val.clone()).unwrap_err();
            assert!(
                matches!(err, CommandError::BadRequest(_)),
                "expected BadRequest for `{slot_id}` with {val:?}, got {err:?}"
            );
            assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
        }
    }
}

const EXPECTED_M7_REVIEW_SLOTS: &[&str] = &[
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

fn build_m7_slot_test_pkg(body_xml: &str, settings_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS
    );
    let doc_xml =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{settings_xml}</w:settings>"#);
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn assert_ribbon_vs_classic_review_parity(
    session: &mut EditorSession,
    ribbon_slots: &[&str],
    classic_slots: &[&str],
    toolbar_slots: &[&str],
    label: &str,
) {
    assert_eq!(session.chrome_mode(), ChromeMode::ModernRibbon);
    let ribbon_states: Vec<_> = ribbon_slots
        .iter()
        .map(|id| slot_state(session, id))
        .collect();
    execute_slot(session, "view.chrome_mode", Some(json!("classic"))).unwrap();
    assert_eq!(session.chrome_mode(), ChromeMode::ClassicMenus);
    let menu_states: Vec<_> = classic_slots
        .iter()
        .map(|id| slot_state(session, id))
        .collect();
    let toolbar_states: Vec<_> = toolbar_slots
        .iter()
        .map(|id| slot_state(session, id))
        .collect();
    for id in EXPECTED_M7_REVIEW_SLOTS {
        let r_idx = ribbon_slots.iter().position(|s| s == id).unwrap();
        let m_idx = classic_slots.iter().position(|s| s == id).unwrap();
        let t_idx = toolbar_slots.iter().position(|s| s == id).unwrap();
        assert_eq!(
            ribbon_states[r_idx], menu_states[m_idx],
            "Ribbon vs Classic Menu parity mismatch on `{id}` ({label})"
        );
        assert_eq!(
            ribbon_states[r_idx], toolbar_states[t_idx],
            "Ribbon vs Reviewing Toolbar parity mismatch on `{id}` ({label})"
        );
    }
    execute_slot(session, "view.chrome_mode", Some(json!("modern"))).unwrap();
}

fn verify_review_chrome_structure_and_i18n()
-> (Vec<&'static str>, Vec<&'static str>, Vec<&'static str>) {
    let ref_idx = RIBBON_TABS
        .iter()
        .position(|t| t.id == "references")
        .expect("references tab");
    let review_tab_idx = RIBBON_TABS
        .iter()
        .position(|t| t.id == "review")
        .expect("review tab in RIBBON_TABS");
    let tools_tab_idx = RIBBON_TABS
        .iter()
        .position(|t| t.id == "tools")
        .expect("tools tab in RIBBON_TABS");
    let view_idx = RIBBON_TABS
        .iter()
        .position(|t| t.id == "view")
        .expect("view tab");
    assert_eq!(review_tab_idx, ref_idx + 1);
    assert_eq!(tools_tab_idx, review_tab_idx + 1);
    assert_eq!(view_idx, tools_tab_idx + 1);

    let review_tab = &RIBBON_TABS[review_tab_idx];
    let group_ids: Vec<&str> = review_tab.groups.iter().map(|g| g.id).collect();
    assert_eq!(
        group_ids,
        vec![
            "review.comments",
            "review.tracking",
            "review.redaction",
            "review.changes",
            "review.compare",
            "review.history",
        ]
    );

    let tools_tab = &RIBBON_TABS[tools_tab_idx];
    let tools_group_ids: Vec<&str> = tools_tab.groups.iter().map(|g| g.id).collect();
    assert_eq!(
        tools_group_ids,
        vec![
            "tools.proofing",
            "tools.utilities",
            "tools.master",
            "tools.settings",
        ]
    );
    let tools_ribbon_slots: Vec<&'static str> = tools_tab
        .groups
        .iter()
        .flat_map(|g| g.slots.iter().copied())
        .collect();
    let classic_tools_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "tools")
        .expect("classic tools menu");
    let mut classic_tools_slots = Vec::new();
    let mut classic_tools_labels = Vec::new();
    collect_menu_slots_and_labels(
        classic_tools_menu.items,
        &mut classic_tools_slots,
        &mut classic_tools_labels,
    );
    for slot_id in &classic_tools_slots {
        assert!(
            tools_ribbon_slots.contains(slot_id),
            "Tools ribbon tab missing Classic Tools menu slot `{slot_id}`"
        );
    }
    let file_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "file")
        .expect("file tab");
    assert!(
        !file_tab
            .groups
            .iter()
            .flat_map(|g| g.slots.iter())
            .any(|s| *s == "file.updateAttachedTemplate"),
        "file.updateAttachedTemplate belongs on Tools tab, not File backstage"
    );
    let view_show_group = RIBBON_TABS[view_idx]
        .groups
        .iter()
        .find(|g| g.id == "view.show")
        .expect("view.show group");
    assert!(
        !view_show_group
            .slots
            .iter()
            .any(|s| s.starts_with("tools.")),
        "view.show must not duplicate tools.* slots"
    );

    let tools_idx = CLASSIC_MENUS
        .iter()
        .position(|m| m.id == "tools")
        .expect("tools menu");
    let review_menu_idx = CLASSIC_MENUS
        .iter()
        .position(|m| m.id == "review")
        .expect("review menu in CLASSIC_MENUS");
    let window_idx = CLASSIC_MENUS
        .iter()
        .position(|m| m.id == "window")
        .expect("window menu");
    assert_eq!(review_menu_idx, tools_idx + 1);
    assert_eq!(window_idx, review_menu_idx + 1);

    let reviewing_tb = CLASSIC_TOOLBARS
        .iter()
        .find(|tb| tb.id == "reviewing")
        .expect("reviewing toolbar in CLASSIC_TOOLBARS");

    let ribbon_slots: Vec<&'static str> = review_tab
        .groups
        .iter()
        .flat_map(|g| g.slots.iter().copied())
        .collect();
    let mut menu_slots = Vec::new();
    let mut menu_labels = Vec::new();
    collect_menu_slots_and_labels(
        CLASSIC_MENUS[review_menu_idx].items,
        &mut menu_slots,
        &mut menu_labels,
    );
    let toolbar_slots: Vec<&'static str> = reviewing_tb.slots.to_vec();

    let registry = CommandRegistry::default_builtin();
    let mut keys = vec![
        review_tab.label_key,
        CLASSIC_MENUS[review_menu_idx].label_key,
        reviewing_tb.label_key,
    ];
    keys.extend(menu_labels);
    for grp in review_tab.groups {
        keys.push(grp.label_key);
    }
    for id in EXPECTED_M7_REVIEW_SLOTS {
        assert!(
            ribbon_slots.contains(id),
            "Ribbon Review tab missing `{id}`"
        );
        assert!(
            menu_slots.contains(id),
            "Classic Review menu missing `{id}`"
        );
        assert!(
            toolbar_slots.contains(id),
            "Classic Reviewing toolbar missing `{id}`"
        );
        let desc = slot_descriptor(id).unwrap_or_else(|| panic!("missing slot `{id}`"));
        let cmd = desc
            .command
            .unwrap_or_else(|| panic!("slot `{id}` must wire a command"));
        assert!(
            registry.contains(cmd),
            "slot `{id}` command `{cmd}` missing from CommandRegistry"
        );
        keys.push(desc.label_key);
        if let Some(tip) = desc.tooltip_key {
            keys.push(tip);
        }
    }
    verify_labels_across_all_locales(&keys);
    (ribbon_slots, menu_slots, toolbar_slots)
}

mod chrome_modes_share;
mod direct_jc_alignment;
mod shape_format_context;
