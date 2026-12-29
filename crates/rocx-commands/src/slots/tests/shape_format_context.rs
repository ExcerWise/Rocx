use super::*;

#[test]
fn shape_format_context_tab_and_classic_slots_have_parity() {
    use super::super::{ContextKind, context_is_active};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!context_is_active(&session, ContextKind::Shape));
    assert!(!context_is_active(&session, ContextKind::Picture));

    // Raster pic:pic activates Picture context, NOT Shape context.
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    execute_slot(
        &mut session,
        "insert.image",
        Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
    )
    .unwrap();
    assert!(context_is_active(&session, ContextKind::Picture));
    assert!(!context_is_active(&session, ContextKind::Shape));
    assert!(!slot_state(&session, "shape.properties").enabled);

    // Vector wps:wsp shape activates Shape context, NOT Picture context.
    execute_slot(
        &mut session,
        "insert.shape",
        Some(json!({ "preset": "star5" })),
    )
    .unwrap();
    assert!(context_is_active(&session, ContextKind::Shape));
    assert!(!context_is_active(&session, ContextKind::Picture));
    assert!(slot_state(&session, "shape.properties").enabled);

    // Text box (wps:wsp with txbx) also activates Shape context.
    execute_slot(&mut session, "insert.textBox", None).unwrap();
    assert!(context_is_active(&session, ContextKind::Shape));
    assert!(!context_is_active(&session, ContextKind::Picture));

    // Contextual Shape Format Ribbon tab & 5 required groups.
    let shape_tab = RIBBON_TABS
        .iter()
        .find(|t| t.context == Some(ContextKind::Shape))
        .expect("contextual Shape Format tab must exist");
    assert_eq!(shape_tab.id, "shape");
    let group_ids: Vec<&str> = shape_tab.groups.iter().map(|g| g.id).collect();
    assert_eq!(
        group_ids,
        vec![
            "shape.insert",
            "shape.style",
            "shape.textBox",
            "shape.arrange",
            "shape.size",
        ]
    );

    // Insert -> Illustrations Ribbon group includes insert.image, insert.shape, insert.textBox.
    let insert_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "insert")
        .expect("insert tab");
    let illustrations = insert_tab
        .groups
        .iter()
        .find(|g| g.id == "insert.illustrations")
        .expect("insert.illustrations group");
    assert!(illustrations.slots.contains(&"insert.shape"));
    assert!(illustrations.slots.contains(&"insert.textBox"));

    // Classic Insert and Format menus expose shape slots with Ribbon parity.
    let menu_slots_for = |menu_id: &str| -> BTreeSet<&'static str> {
        let menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == menu_id)
            .expect("classic menu");
        let mut slots = Vec::new();
        let mut labels = Vec::new();
        collect_menu_slots_and_labels(menu.items, &mut slots, &mut labels);
        slots.into_iter().collect()
    };
    let insert_menu = menu_slots_for("insert");
    let format_menu = menu_slots_for("format");
    assert!(insert_menu.contains("insert.shape"));
    assert!(insert_menu.contains("insert.textBox"));
    assert!(format_menu.contains("insert.shape"));
    assert!(format_menu.contains("insert.textBox"));
    assert!(format_menu.contains("shape.properties"));
    for grp in shape_tab.groups {
        for &sid in grp.slots {
            assert!(
                insert_menu.contains(sid) || format_menu.contains(sid),
                "Classic Insert/Format menus missing Shape Format slot `{sid}`"
            );
        }
    }

    // All labels resolve across all 14 locales.
    let mut all_labels = Vec::new();
    collect_and_validate_registry(&mut all_labels);
    collect_and_validate_chrome_layouts(&mut all_labels);
    verify_labels_across_all_locales(&all_labels);
}

#[test]
fn equation_tools_ribbon_slots_have_valid_keys_and_context() {
    let eq_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "equation")
        .expect("contextual Equation Tools tab must exist");
    assert_eq!(eq_tab.context, Some(super::super::ContextKind::Equation));

    let tab_slots: Vec<&'static str> = eq_tab
        .groups
        .iter()
        .flat_map(|g| g.slots.iter().copied())
        .collect();

    let required_slots = [
        "equation.edit",
        "equation.fraction",
        "equation.sqrt",
        "equation.integral",
        "equation.sum",
        "equation.matrix",
        "equation.brackets",
        "equation.superscript",
        "equation.subscript",
        "equation.remove",
    ];

    for &slot_id in &required_slots {
        assert!(
            tab_slots.contains(&slot_id),
            "Equation Tools tab missing required slot `{slot_id}`"
        );
        let desc = slot_descriptor(slot_id)
            .unwrap_or_else(|| panic!("missing slot `{slot_id}` in SLOT_REGISTRY"));
        assert_eq!(
            desc.context,
            Some(super::super::ContextKind::Equation),
            "slot `{slot_id}` must require ContextKind::Equation"
        );
        for locale in Locale::ALL {
            let text = catalog(locale).translate(desc.label_key);
            assert!(
                !text.trim().is_empty() && !text.starts_with("??"),
                "missing i18n label `{}` for slot `{slot_id}` in {locale:?}",
                desc.label_key
            );
        }
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    for &slot_id in &[
        "equation.fraction",
        "equation.sqrt",
        "equation.integral",
        "equation.sum",
        "equation.matrix",
        "equation.brackets",
        "equation.superscript",
        "equation.subscript",
    ] {
        execute_slot(&mut session, slot_id, None)
            .unwrap_or_else(|e| panic!("execute_slot `{slot_id}` failed: {e}"));
    }
}

#[test]
fn m18_dual_chrome_slots_and_labels_have_complete_parity() {
    let insert_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "insert")
        .expect("insert tab");
    let forms_group = insert_tab
        .groups
        .iter()
        .find(|g| g.id == "insert.forms")
        .expect("Insert -> Forms ribbon group must exist");
    for &sid in &[
        "insert.contentControl",
        "form.properties",
        "form.designMode",
        "form.prevField",
        "form.nextField",
        "form.validateAll",
        "form.removeControl",
    ] {
        assert!(
            forms_group.slots.contains(&sid),
            "Insert -> Forms ribbon group missing `{sid}`"
        );
    }

    let menu_slots_for = |menu_id: &str| -> BTreeSet<&'static str> {
        let menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == menu_id)
            .expect("classic menu");
        let mut slots = Vec::new();
        let mut labels = Vec::new();
        collect_menu_slots_and_labels(menu.items, &mut slots, &mut labels);
        slots.into_iter().collect()
    };
    let insert_menu = menu_slots_for("insert");
    let format_menu = menu_slots_for("format");

    for &sid in &[
        "insert.image",
        "insert.shape",
        "insert.textBox",
        "insert.smartArt",
        "insert.equation",
        "insert.barcode",
        "insert.oleObject",
        "insert.media",
        "insert.contentControl",
    ] {
        assert!(
            insert_menu.contains(sid),
            "Classic Insert menu missing M18 slot `{sid}`"
        );
    }
    for &sid in &["image.compress", "shape.properties", "form.properties"] {
        assert!(
            format_menu.contains(sid),
            "Classic Format menu missing M18 slot `{sid}`"
        );
    }

    for tab in RIBBON_TABS {
        if matches!(tab.id, "picture" | "shape" | "equation") || tab.id == "insert" {
            for grp in tab.groups {
                if tab.id == "insert"
                    && !matches!(
                        grp.id,
                        "insert.illustrations"
                            | "insert.symbols"
                            | "insert.forms"
                            | "insert.objects"
                    )
                {
                    continue;
                }
                for &sid in grp.slots {
                    assert!(
                        insert_menu.contains(sid) || format_menu.contains(sid),
                        "M18 Ribbon slot `{sid}` (in `{}`) missing Classic Insert/Format parity",
                        grp.id
                    );
                    let desc = slot_descriptor(sid)
                        .unwrap_or_else(|| panic!("missing `{sid}` in SLOT_REGISTRY"));
                    for locale in Locale::ALL {
                        let text = catalog(locale).translate(desc.label_key);
                        assert!(
                            !text.trim().is_empty() && !text.starts_with("??"),
                            "untranslated `{}` for slot `{sid}` in {locale:?}",
                            desc.label_key
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn m19_slots_and_ctrl_f7_shortcut_have_dual_chrome_parity() {
    use crate::keymap::{KeyCode, KeyModifiers, KeyPlatform, lookup_shortcut};

    let mut ribbon_slots = BTreeSet::new();
    for tab in RIBBON_TABS {
        for grp in tab.groups {
            for id in grp.slots {
                ribbon_slots.insert(*id);
            }
        }
    }

    let tools_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "tools")
        .expect("tools tab");
    let tools_proofing = tools_tab
        .groups
        .iter()
        .find(|g| g.id == "tools.proofing")
        .expect("tools.proofing group");
    assert!(tools_proofing.slots.contains(&"tools.thesaurus"));
    assert!(tools_proofing.slots.contains(&"tools.dictionaries"));
    let tools_utilities = tools_tab
        .groups
        .iter()
        .find(|g| g.id == "tools.utilities")
        .expect("tools.utilities group");
    assert!(tools_utilities.slots.contains(&"layout.hyphenation"));

    let layout_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "layout")
        .expect("layout tab");
    let layout_page_setup = layout_tab
        .groups
        .iter()
        .find(|g| g.id == "layout.pageSetup")
        .expect("layout.pageSetup group");
    assert!(layout_page_setup.slots.contains(&"layout.hyphenation"));

    let tools_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "tools")
        .expect("Classic Tools menu");
    let mut tools_slots = Vec::new();
    let mut tools_labels = Vec::new();
    collect_menu_slots_and_labels(tools_menu.items, &mut tools_slots, &mut tools_labels);

    let registry = CommandRegistry::default_builtin();
    for (slot_id, expected_cmd) in [
        ("tools.thesaurus", "proof.thesaurusLookup"),
        ("layout.hyphenation", "proof.getHyphenation"),
        ("tools.dictionaries", "proof.listDictionaries"),
    ] {
        let desc = slot_descriptor(slot_id)
            .unwrap_or_else(|| panic!("missing slot `{slot_id}` in SLOT_REGISTRY"));
        assert_eq!(desc.dispatch, super::super::SlotDispatchKind::Dialog);
        assert_eq!(desc.command, Some(expected_cmd));
        assert!(registry.contains(expected_cmd));
        assert!(
            ribbon_slots.contains(slot_id),
            "Modern RIBBON_TABS missing `{slot_id}`"
        );
        assert!(
            tools_slots.contains(&slot_id),
            "Classic Tools menu missing `{slot_id}`"
        );
        for locale in Locale::ALL {
            let text = catalog(locale).translate(desc.label_key);
            assert!(
                !text.trim().is_empty() && !text.starts_with("??"),
                "missing i18n label `{}` for `{slot_id}` in {locale:?}",
                desc.label_key
            );
        }
    }

    for platform in [KeyPlatform::Windows, KeyPlatform::MacOs] {
        let mods = match platform {
            KeyPlatform::Windows => KeyModifiers {
                ctrl: true,
                ..KeyModifiers::default()
            },
            KeyPlatform::MacOs => KeyModifiers {
                meta: true,
                ..KeyModifiers::default()
            },
        };
        let req = lookup_shortcut(platform, mods, KeyCode::F7)
            .expect("Mod+F7 must bind proof.thesaurusLookup");
        assert_eq!(req.command.as_str(), "proof.thesaurusLookup");
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(crate::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Happy" }),
        ))
        .unwrap();
    for slot_id in [
        "tools.thesaurus",
        "layout.hyphenation",
        "tools.dictionaries",
    ] {
        let modern_state = slot_state(&session, slot_id);
        assert!(modern_state.enabled);
        execute_slot(&mut session, "view.chrome_mode", Some(json!("classic"))).unwrap();
        let classic_state = slot_state(&session, slot_id);
        assert_eq!(modern_state, classic_state);
        execute_slot(&mut session, "view.chrome_mode", Some(json!("modern"))).unwrap();
        assert!(execute_slot(&mut session, slot_id, None).is_ok());
    }
}

#[test]
fn m20_slots_have_dual_chrome_parity_and_sandbox_rejects_escapes() {
    let dir = TempDirGuard::new("m20_slots_sandbox");
    let safe_read = dir.0.join("read");
    let safe_write = dir.0.join("write");
    let outside = dir.0.join("outside");
    std::fs::create_dir_all(&safe_read).expect("create read");
    std::fs::create_dir_all(&safe_write).expect("create write");
    std::fs::create_dir_all(&outside).expect("create outside");

    let file_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "file")
        .expect("file backstage tab");
    let backstage_slots: Vec<&str> = file_tab
        .groups
        .iter()
        .flat_map(|g| g.slots.iter().copied())
        .collect();
    let review_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "review")
        .expect("review tab");
    let ribbon_review_slots: Vec<&str> = review_tab
        .groups
        .iter()
        .flat_map(|g| g.slots.iter().copied())
        .collect();

    let file_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "file")
        .expect("classic file menu");
    let mut classic_file_slots = Vec::new();
    let mut unused_labels = Vec::new();
    collect_menu_slots_and_labels(file_menu.items, &mut classic_file_slots, &mut unused_labels);
    let review_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "review")
        .expect("classic review menu");
    let mut classic_review_slots = Vec::new();
    collect_menu_slots_and_labels(
        review_menu.items,
        &mut classic_review_slots,
        &mut unused_labels,
    );

    let registry = CommandRegistry::default_builtin();
    let new_slots = [
        ("file.exportFodt", true),
        ("file.exportHwpx", true),
        ("file.exportRtf", true),
        ("file.exportTxt", true),
        ("file.exportHtml", true),
        ("file.exportEpub", true),
        ("review.merge", false),
        ("review.inspectPrivacy", false),
        ("review.redact", false),
        ("review.redactSelection", false),
        ("review.redactExportPdf", false),
    ];

    for (slot_id, is_export) in new_slots {
        let desc = slot_descriptor(slot_id)
            .unwrap_or_else(|| panic!("missing slot `{slot_id}` in SLOT_REGISTRY"));
        let cmd_name = desc
            .command
            .unwrap_or_else(|| panic!("slot `{slot_id}` must wire a command"));
        assert!(
            registry.contains(cmd_name),
            "command `{cmd_name}` for `{slot_id}` missing from CommandRegistry"
        );
        if is_export {
            assert!(backstage_slots.contains(&slot_id));
            assert!(classic_file_slots.contains(&slot_id));
        } else {
            assert!(ribbon_review_slots.contains(&slot_id));
            assert!(classic_review_slots.contains(&slot_id));
        }
        for locale in Locale::ALL {
            let text = catalog(locale).translate(desc.label_key);
            assert!(
                !text.trim().is_empty() && !text.starts_with("??"),
                "missing i18n label `{}` for `{slot_id}` in {locale:?}",
                desc.label_key
            );
        }
    }

    for host_toggle_slot in ["review.redactArea", "review.redactPreview"] {
        let desc = slot_descriptor(host_toggle_slot)
            .unwrap_or_else(|| panic!("missing slot `{host_toggle_slot}` in SLOT_REGISTRY"));
        assert!(
            desc.command.is_none(),
            "host toggle slot `{host_toggle_slot}` should not bind a backend command"
        );
        assert!(ribbon_review_slots.contains(&host_toggle_slot));
        assert!(classic_review_slots.contains(&host_toggle_slot));
        for locale in Locale::ALL {
            let text = catalog(locale).translate(desc.label_key);
            assert!(
                !text.trim().is_empty() && !text.starts_with("??"),
                "missing i18n label `{}` for `{host_toggle_slot}` in {locale:?}",
                desc.label_key
            );
        }
    }

    let blank_bytes = OoxmlPackage::new_blank().to_bytes().expect("blank bytes");
    let safe_base = safe_read.join("base.docx");
    let safe_ours = safe_read.join("ours.docx");
    let safe_theirs = safe_read.join("theirs.docx");
    let outside_doc = outside.join("secret.docx");
    std::fs::write(&safe_base, &blank_bytes).unwrap();
    std::fs::write(&safe_ours, &blank_bytes).unwrap();
    std::fs::write(&safe_theirs, &blank_bytes).unwrap();
    std::fs::write(&outside_doc, &blank_bytes).unwrap();

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: crate::PathSandbox::confined(vec![safe_read], vec![safe_write]),
        ..SessionConfig::default()
    })
    .unwrap();

    for (slot_id, _) in new_slots {
        let modern = slot_state(&session, slot_id);
        execute_slot(&mut session, "view.chrome_mode", Some(json!("classic"))).unwrap();
        let classic = slot_state(&session, slot_id);
        assert_eq!(modern, classic, "parity mismatch for `{slot_id}`");
        execute_slot(&mut session, "view.chrome_mode", Some(json!("modern"))).unwrap();
    }

    let err_read = session
        .execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("compare.merge3Way").unwrap(),
            json!({
                "basePath": outside_doc.to_string_lossy(),
                "oursPath": safe_ours.to_string_lossy(),
                "theirsPath": safe_theirs.to_string_lossy(),
            }),
        ))
        .expect_err("out-of-sandbox read path must fail");
    assert!(matches!(err_read, CommandError::SandboxViolation(_)));

    let err_merge_write = session
        .execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("compare.merge3Way").unwrap(),
            json!({
                "basePath": safe_base.to_string_lossy(),
                "oursPath": safe_ours.to_string_lossy(),
                "theirsPath": safe_theirs.to_string_lossy(),
                "outputPath": outside.join("escaped.docx").to_string_lossy(),
            }),
        ))
        .expect_err("out-of-sandbox merge outputPath must fail");
    assert!(matches!(err_merge_write, CommandError::SandboxViolation(_)));

    let err_redact_write = session
        .execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("redact.exportFlattenedPdf").unwrap(),
            json!({
                "outputPath": outside.join("escaped.pdf").to_string_lossy(),
            }),
        ))
        .expect_err("out-of-sandbox redaction outputPath must fail");
    assert!(matches!(
        err_redact_write,
        CommandError::SandboxViolation(_)
    ));
}

#[test]
fn editor_mode_slot_resolves_and_executes_roundtrip() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let desc = slot_descriptor("view.editorMode").expect("view.editorMode registered");
    assert_eq!(desc.shape, super::super::SlotShape::Dropdown);
    assert_eq!(desc.command, Some("view.setEditorMode"));
    assert!(slot_state(&session, "view.editorMode").enabled);

    execute_slot(&mut session, "view.editorMode", Some(json!("viewing"))).unwrap();
    assert_eq!(session.editor_mode(), rocx_contracts::EditorMode::Viewing);

    execute_slot(
        &mut session,
        "view.editorMode",
        Some(json!({ "mode": "reviewing" })),
    )
    .unwrap();
    assert_eq!(session.editor_mode(), rocx_contracts::EditorMode::Reviewing);

    execute_slot(&mut session, "view.editorMode", Some(json!("editing"))).unwrap();
    assert_eq!(session.editor_mode(), rocx_contracts::EditorMode::Editing);

    let missing = execute_slot(&mut session, "view.editorMode", None).unwrap_err();
    assert!(matches!(missing, CommandError::BadRequest(_)));
}

#[test]
fn issue11_export_submenu_has_separator_and_export_multi_slot_enabled() {
    let desc = slot_descriptor("file.exportMulti").expect("file.exportMulti descriptor");
    assert_eq!(desc.dispatch, SlotDispatchKind::Dialog);
    let file_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "file")
        .expect("classic file menu");
    let export_items = file_menu
        .items
        .iter()
        .find_map(|item| match item {
            ClassicMenuItem::Submenu { label_key, items } if *label_key == "toolbar.export" => {
                Some(*items)
            }
            _ => None,
        })
        .expect("toolbar.export submenu");
    let len = export_items.len();
    assert!(len >= 3);
    assert!(matches!(export_items[len - 2], ClassicMenuItem::Separator));
    assert!(matches!(
        export_items[len - 1],
        ClassicMenuItem::Slot("file.exportMulti")
    ));

    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
    let st = slot_state(&session, "file.exportMulti");
    assert!(st.enabled, "file.exportMulti must be enabled");
}

#[test]
fn file_exit_slot_is_registered_and_placed_at_end_of_file_menus() {
    let desc = slot_descriptor("file.exit").expect("file.exit descriptor");
    assert_eq!(desc.label_key, "file.exit");
    assert_eq!(desc.shape, super::super::SlotShape::Icon);
    assert_eq!(desc.command_id(), None);

    let file_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "file")
        .expect("ribbon file tab");
    assert!(
        file_tab
            .groups
            .iter()
            .flat_map(|g| g.slots.iter())
            .any(|&s| s == "file.exit")
    );

    let file_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "file")
        .expect("classic file menu");
    let len = file_menu.items.len();
    assert!(len >= 2);
    assert!(matches!(
        file_menu.items[len - 2],
        ClassicMenuItem::Separator
    ));
    assert!(matches!(
        file_menu.items[len - 1],
        ClassicMenuItem::Slot("file.exit")
    ));

    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
    let st = slot_state(&session, "file.exit");
    assert!(!st.enabled);
    assert_eq!(st.reason_key, Some("disabledReason.notWired"));
}

#[test]
fn tools_font_viewer_slot_is_registered_in_tools_menu_and_ribbon() {
    let desc = slot_descriptor("tools.fontViewer").expect("tools.fontViewer descriptor");
    assert_eq!(desc.dispatch, SlotDispatchKind::Dialog);
    assert_eq!(desc.label_key, "tools.fontViewer");
    assert_eq!(desc.shape, super::super::SlotShape::Icon);
    assert_eq!(desc.command_id(), None);

    let tools_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "tools")
        .expect("ribbon tools tab");
    assert!(
        tools_tab
            .groups
            .iter()
            .flat_map(|g| g.slots.iter())
            .any(|&s| s == "tools.fontViewer")
    );

    let tools_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "tools")
        .expect("classic tools menu");
    assert!(
        tools_menu
            .items
            .iter()
            .any(|item| matches!(item, ClassicMenuItem::Slot("tools.fontViewer")))
    );
}

#[test]
fn help_menu_registers_online_help_how_to_and_about_slots() {
    for (id, key) in [
        ("help.onlineHelp", "help.onlineHelp"),
        ("help.howTo", "help.howTo"),
        ("help.checkForUpdates", "help.checkForUpdates"),
    ] {
        let desc = slot_descriptor(id).expect("help slot descriptor");
        assert_eq!(desc.dispatch, SlotDispatchKind::Command);
        assert_eq!(desc.shape, super::super::SlotShape::Icon);
        assert_eq!(desc.label_key, key);
        assert_eq!(desc.command_id(), None);
    }

    let help_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "help")
        .expect("classic help menu");
    assert!(matches!(
        help_menu.items,
        [
            ClassicMenuItem::Slot("help.onlineHelp"),
            ClassicMenuItem::Slot("help.howTo"),
            ClassicMenuItem::Separator,
            ClassicMenuItem::Slot("help.checkForUpdates"),
            ClassicMenuItem::Slot("help.about"),
        ]
    ));
}

#[test]
fn classic_menus_place_master_manage_sources_and_content_controls_without_duplicates() {
    let menu_by_id = |id: &str| {
        CLASSIC_MENUS
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("missing classic menu `{id}`"))
    };
    let collect_all_slots = |items: &[ClassicMenuItem]| -> Vec<&'static str> {
        let mut slots = Vec::new();
        let mut labels = Vec::new();
        collect_menu_slots_and_labels(items, &mut slots, &mut labels);
        slots
    };
    let top_level_slots = |items: &[ClassicMenuItem]| -> Vec<&'static str> {
        items
            .iter()
            .filter_map(|item| match item {
                ClassicMenuItem::Slot(id) => Some(*id),
                _ => None,
            })
            .collect()
    };

    let view_slots = collect_all_slots(menu_by_id("view").items);
    assert!(
        !view_slots.contains(&"master.manage"),
        "Classic `view` menu must not contain `master.manage`"
    );

    let insert_menu = menu_by_id("insert");
    let insert_top_slots = top_level_slots(insert_menu.items);
    for excluded in [
        "master.manage",
        "bibliography.manageSources",
        "insert.contentControl",
    ] {
        assert!(
            !insert_top_slots.contains(&excluded),
            "Classic `insert` top-level menu must not contain `{excluded}`"
        );
    }

    let insert_all_slots = collect_all_slots(insert_menu.items);
    assert!(
        !insert_all_slots.contains(&"master.manage"),
        "Classic `insert` menu must not contain `master.manage`"
    );
    assert!(
        !insert_all_slots.contains(&"bibliography.manageSources"),
        "Classic `insert` menu must not contain `bibliography.manageSources`"
    );

    let forms_submenu = insert_menu
        .items
        .iter()
        .find_map(|item| match *item {
            ClassicMenuItem::Submenu {
                label_key: "forms.group",
                items,
            } => Some(items),
            _ => None,
        })
        .expect("Classic `insert` menu must contain `forms.group` submenu");
    let forms_slots = collect_all_slots(forms_submenu);
    assert!(
        forms_slots.contains(&"insert.contentControl"),
        "Classic `insert -> forms.group` submenu must contain `insert.contentControl`"
    );

    let tools_slots = collect_all_slots(menu_by_id("tools").items);
    assert!(
        tools_slots.contains(&"master.manage"),
        "Classic `tools` menu must contain `master.manage`"
    );
    assert!(
        tools_slots.contains(&"master.convertToMaster"),
        "Classic `tools` menu must contain `master.convertToMaster`"
    );
    assert!(
        tools_slots.contains(&"bibliography.manageSources"),
        "Classic `tools` menu must contain `bibliography.manageSources`"
    );
}

#[test]
fn master_document_slots_are_registered_localized_and_dispatch_cleanly() {
    let master_slots = [
        "master.convertToMaster",
        "master.showDocument",
        "master.expandCollapse",
        "master.createSubDocument",
        "master.insertSubDocument",
        "master.unlinkSubDocument",
        "master.mergeSubDocuments",
        "master.splitSubDocument",
        "master.toggleLock",
        "master.applyTemplateToAll",
    ];
    for id in master_slots {
        let desc = slot_descriptor(id)
            .unwrap_or_else(|| panic!("missing master slot `{id}` in SLOT_REGISTRY"));
        assert!(desc.command.is_some(), "slot `{id}` must wire to a command");
        for locale in Locale::ALL {
            let text = catalog(locale).get(desc.label_key).unwrap_or_else(|| {
                panic!(
                    "missing i18n key `{}` for `{id}` in {}",
                    desc.label_key,
                    locale.bcp47_tag()
                )
            });
            assert!(!text.trim().is_empty());
        }
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(slot_state(&session, "master.convertToMaster").enabled);
    assert!(slot_state(&session, "master.showDocument").enabled);
    assert!(!slot_state(&session, "master.showDocument").active);
    assert!(!slot_state(&session, "master.expandCollapse").enabled);
    assert!(slot_state(&session, "master.createSubDocument").enabled);
    assert!(slot_state(&session, "master.insertSubDocument").enabled);
    assert!(!slot_state(&session, "master.unlinkSubDocument").enabled);
    assert!(!slot_state(&session, "master.mergeSubDocuments").enabled);
    assert!(!slot_state(&session, "master.splitSubDocument").enabled);
    assert!(!slot_state(&session, "master.toggleLock").enabled);
    assert!(!slot_state(&session, "master.applyTemplateToAll").enabled);

    // Even in viewing/read-only mode, convertToMaster remains enabled.
    session.set_viewing_mode(true);
    assert!(slot_state(&session, "master.convertToMaster").enabled);
    session.set_viewing_mode(false);

    // When document already has a subdocument, convertToMaster is disabled with alreadyMasterDocument.
    let root = std::env::temp_dir().join(format!("rocx_slot_master_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let sub_path = root.join("sub.docx");
    let sub_pkg = EditorSession::new_blank(SessionConfig::default())
        .unwrap()
        .package()
        .clone();
    std::fs::write(&sub_path, sub_pkg.to_bytes().unwrap()).unwrap();
    session
        .execute_command(crate::CommandRequest::new(
            rocx_contracts::CommandId::new("master.insertSubDocument").unwrap(),
            serde_json::json!({ "targetPath": sub_path.to_string_lossy() }),
        ))
        .unwrap();
    let converted_state = slot_state(&session, "master.convertToMaster");
    assert!(!converted_state.enabled);
    assert_eq!(
        converted_state.reason_key,
        Some("disabledReason.alreadyMasterDocument")
    );
    assert!(slot_state(&session, "master.applyTemplateToAll").enabled);
    session.set_viewing_mode(true);
    assert!(!slot_state(&session, "master.applyTemplateToAll").enabled);
    session.set_viewing_mode(false);
    let sync_outcome = execute_slot(&mut session, "master.applyTemplateToAll", None).unwrap();
    assert_eq!(sync_outcome.data["masterUpdated"], serde_json::json!(false));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn format_ruby_and_emphasis_mark_slots_execute_and_report_state() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(slot_state(&session, "format.emphasisMark").enabled);
    assert!(slot_state(&session, "format.ruby").enabled);

    session
        .execute_command(crate::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "東京" }),
        ))
        .unwrap();
    let pid = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part().part_id.clone();
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: pid,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: pid,
                    utf16_offset: 2,
                },
            )
            .unwrap(),
        )
        .unwrap();

    let em_out = execute_slot(
        &mut session,
        "format.emphasisMark",
        Some(serde_json::json!("dot")),
    )
    .expect("execute format.emphasisMark slot");
    assert_eq!(em_out.data["mark"], serde_json::json!("dot"));

    let ruby_out = execute_slot(
        &mut session,
        "format.ruby",
        Some(serde_json::json!({ "rubyText": "とうきょう" })),
    )
    .expect("execute format.ruby slot");
    assert_eq!(ruby_out.data["action"], serde_json::json!("insert"));
    let xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert!(xml.contains(r#"<w:em w:val="dot"/>"#));
    assert!(xml.contains("<w:ruby>"));
}
