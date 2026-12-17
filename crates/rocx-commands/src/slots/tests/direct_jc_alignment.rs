use super::*;

#[test]
fn direct_jc_alignment_uses_last_wins_matching_style_cascade() {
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
    let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            (
                "word/document.xml".to_owned(),
                format!(
                    r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:pPr><w:jc w:val="left"/><w:jc w:val="right"/></w:pPr><w:r><w:t>Dup jc</w:t></w:r></w:p></w:body></w:document>"#
                )
                .as_bytes(),
            ),
            (
                "word/styles.xml".to_owned(),
                format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
            ),
            (
                "word/settings.xml".to_owned(),
                format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
            ),
        ])
        .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    assert!(slot_state(&session, "paragraph.alignRight").active);
    assert!(!slot_state(&session, "paragraph.alignLeft").active);
}

#[test]
fn review_ribbon_tab_classic_menu_and_reviewing_toolbar_have_100_percent_slot_and_i18n_parity() {
    let (ribbon_slots, menu_slots, toolbar_slots) = verify_review_chrome_structure_and_i18n();

    // 1. Normal blank document: toggles, panes, markup mode, and disabled states match.
    let mut normal = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert_ribbon_vs_classic_review_parity(
        &mut normal,
        &ribbon_slots,
        &menu_slots,
        &toolbar_slots,
        "normal",
    );
    assert!(!slot_state(&normal, "review.track_changes").active);
    assert!(!slot_state(&normal, "review.accept").enabled);
    assert_eq!(
        slot_state(&normal, "review.accept").reason_key,
        Some("disabledReason.noReviewChanges")
    );
    assert!(!slot_state(&normal, "comment.delete").enabled);
    assert_eq!(
        slot_state(&normal, "comment.delete").reason_key,
        Some("disabledReason.noComments")
    );
    assert_eq!(
        slot_state(&normal, "version.save_named").reason_key,
        Some("disabledReason.noVersionHistory")
    );
    execute_slot(&mut normal, "review.track_changes", None).unwrap();
    assert!(slot_state(&normal, "review.track_changes").active);
    execute_slot(&mut normal, "review.reviewing_pane", None).unwrap();
    assert!(slot_state(&normal, "review.reviewing_pane").active);
    execute_slot(&mut normal, "comment.show_pane", None).unwrap();
    assert!(slot_state(&normal, "comment.show_pane").active);
    execute_slot(&mut normal, "version.history", None).unwrap();
    assert!(slot_state(&normal, "version.history").active);
    execute_slot(&mut normal, "review.markup_mode", Some(json!("allMarkup"))).unwrap();
    assert_eq!(
        normal.snapshot().markup_mode,
        rocx_contracts::MarkupViewMode::AllMarkup
    );
    assert_slots_reject_none_and_null(
        &mut normal,
        &[
            "review.markup_mode",
            "review.show_markup",
            "comment.new",
            "comment.delete",
            "compare.documents",
            "version.save_named",
            "review.protectDocument",
        ],
    );

    // 2. Tracked document with TrackedChanges protection.
    let tracked_pkg = build_m7_slot_test_pkg(
        r#"<w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>Tracked</w:t></w:r></w:ins></w:p>"#,
        r#"<w:trackRevisions/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
    );
    let mut tracked =
        EditorSession::from_package(tracked_pkg, None, SessionConfig::default()).unwrap();
    assert_eq!(
        slot_state(&tracked, "review.track_changes").reason_key,
        Some("disabledReason.trackedOnly")
    );
    assert_eq!(
        slot_state(&tracked, "review.accept_all").reason_key,
        Some("disabledReason.trackedOnly")
    );
    assert!(slot_state(&tracked, "review.next_change").enabled);
    assert_ribbon_vs_classic_review_parity(
        &mut tracked,
        &ribbon_slots,
        &menu_slots,
        &toolbar_slots,
        "tracked_protected",
    );

    // 3. Comments protection: comment.new/delete/prev/next enabled; accept/reject disabled.
    let comments_pkg = build_m7_slot_test_pkg(
        r#"<w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>Body</w:t></w:r></w:ins></w:p>"#,
        r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
    );
    let mut comments =
        EditorSession::from_package(comments_pkg, None, SessionConfig::default()).unwrap();
    execute_slot(&mut comments, "comment.new", Some(json!("Review note"))).unwrap();
    assert!(slot_state(&comments, "comment.delete").enabled);
    assert!(slot_state(&comments, "comment.next").enabled);
    assert_eq!(
        slot_state(&comments, "review.accept").reason_key,
        Some("disabledReason.viewing")
    );
    assert_ribbon_vs_classic_review_parity(
        &mut comments,
        &ribbon_slots,
        &menu_slots,
        &toolbar_slots,
        "comments",
    );

    // 4. ReadOnly protection: mutating review/comment slots disabled; read-only nav/panes enabled.
    let ro_pkg = build_m7_slot_test_pkg(
        r#"<w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>ReadOnly</w:t></w:r></w:ins></w:p>"#,
        r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
    );
    let mut readonly = EditorSession::from_package(ro_pkg, None, SessionConfig::default()).unwrap();
    assert_eq!(
        slot_state(&readonly, "comment.new").reason_key,
        Some("disabledReason.viewing")
    );
    assert_eq!(
        slot_state(&readonly, "review.reject_all").reason_key,
        Some("disabledReason.viewing")
    );
    assert!(slot_state(&readonly, "review.prev_change").enabled);
    assert!(slot_state(&readonly, "review.markup_mode").enabled);
    assert!(slot_state(&readonly, "review.protectDocument").enabled);
    assert!(slot_state(&readonly, "review.protectDocument").active);
    assert_ribbon_vs_classic_review_parity(
        &mut readonly,
        &ribbon_slots,
        &menu_slots,
        &toolbar_slots,
        "read_only",
    );
}

#[test]
fn comment_delete_slot_uses_active_comment_id_and_rejects_when_unset() {
    let mut del_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(del_session.active_comment_id().is_none());
    let unset_err = execute_slot(&mut del_session, "comment.delete", None)
        .expect_err("comment.delete(None) without active comment must reject");
    assert!(matches!(unset_err, CommandError::BadRequest(_)));

    execute_slot(&mut del_session, "comment.new", Some(json!("Target note"))).unwrap();
    assert!(del_session.active_comment_id().is_some());
    let deleted = execute_slot(&mut del_session, "comment.delete", None)
        .expect("comment.delete(None) must delete active comment");
    assert!(deleted.changed);
    assert!(del_session.active_comment_id().is_none());
    assert!(!slot_state(&del_session, "comment.delete").enabled);
    let cleared_err = execute_slot(&mut del_session, "comment.delete", None)
        .expect_err("comment.delete(None) after deletion must reject");
    assert!(matches!(cleared_err, CommandError::BadRequest(_)));
}

#[test]
fn modern_and_classic_chrome_expose_parity_slots() {
    let mut ribbon_slots = BTreeSet::new();
    for tab in RIBBON_TABS {
        for grp in tab.groups {
            for id in grp.slots {
                ribbon_slots.insert(*id);
            }
        }
    }
    let mut classic_slots = Vec::new();
    let mut classic_labels = Vec::new();
    for menu in CLASSIC_MENUS {
        collect_menu_slots_and_labels(menu.items, &mut classic_slots, &mut classic_labels);
    }
    let classic_set: BTreeSet<&'static str> = classic_slots.into_iter().collect();

    for required in [
        "format.font",
        "format.paragraph",
        "format.tabs",
        "format.bordersAndShading",
        "insert.watermark",
        "design.themes",
        "design.colors",
        "design.fonts",
        "design.pageColor",
        "design.pageBorders",
        "layout.columns",
        "layout.lineNumbers",
        "insert.sectionBreakEvenPage",
        "insert.sectionBreakOddPage",
        "edit.pasteSpecial",
        "review.protectDocument",
    ] {
        let desc = slot_descriptor(required)
            .unwrap_or_else(|| panic!("missing slot `{required}` in SLOT_REGISTRY"));
        assert!(
            desc.command.is_some(),
            "slot `{required}` must be wired to a canonical command"
        );
        assert!(
            ribbon_slots.contains(required),
            "Modern RIBBON_TABS missing parity slot `{required}`"
        );
        assert!(
            classic_set.contains(required),
            "Classic CLASSIC_MENUS missing parity slot `{required}`"
        );
    }
}

#[test]
fn page_layout_slots_dispatch_and_reject_invalid_values() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(
        execute_slot(&mut session, "layout.columns", Some(json!("two")))
            .unwrap()
            .changed
    );
    assert!(
        execute_slot(&mut session, "layout.columns", Some(json!(3)))
            .unwrap()
            .changed
    );
    assert!(
        execute_slot(&mut session, "design.pageColor", Some(json!("#EEF2FF")))
            .unwrap()
            .changed
    );
    assert!(
        execute_slot(&mut session, "design.pageColor", Some(json!("clear")))
            .unwrap()
            .changed
    );
    assert!(
        execute_slot(&mut session, "insert.sectionBreakEvenPage", None)
            .unwrap()
            .changed
    );
    assert!(
        execute_slot(&mut session, "insert.sectionBreakOddPage", None)
            .unwrap()
            .changed
    );
    for bad in [json!("bogus"), json!(0), json!(46)] {
        assert_eq!(
            execute_slot(&mut session, "layout.columns", Some(bad))
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::BadRequest
        );
    }
    assert!(
        execute_slot(
            &mut session,
            "layout.lineNumbers",
            Some(json!("restartPage"))
        )
        .unwrap()
        .changed
    );
    assert_eq!(
        execute_slot(&mut session, "layout.lineNumbers", Some(json!("bogus")))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::BadRequest
    );
}

#[test]
fn m13_view_slots_have_modern_and_classic_parity() {
    let mut ribbon_slots = BTreeSet::new();
    for tab in RIBBON_TABS {
        for grp in tab.groups {
            for id in grp.slots {
                ribbon_slots.insert(*id);
            }
        }
    }
    let mut classic_slots = Vec::new();
    let mut classic_labels = Vec::new();
    for menu in CLASSIC_MENUS {
        collect_menu_slots_and_labels(menu.items, &mut classic_slots, &mut classic_labels);
    }
    let classic_set: BTreeSet<&'static str> = classic_slots.into_iter().collect();

    for required in [
        "view.printLayout",
        "view.webLayout",
        "view.draftView",
        "view.outlineView",
        "view.readMode",
        "view.fullScreen",
        "view.printPreview",
        "view.singlePage",
        "view.multiPage",
        "view.bookView",
        "view.hideWhitespace",
        "view.splitView",
        "view.splitSideBySide",
    ] {
        let desc = slot_descriptor(required)
            .unwrap_or_else(|| panic!("missing slot `{required}` in SLOT_REGISTRY"));
        assert!(
            desc.command.is_some(),
            "slot `{required}` must be wired to a canonical command"
        );
        assert!(
            ribbon_slots.contains(required),
            "Modern RIBBON_TABS missing parity slot `{required}`"
        );
        assert!(
            classic_set.contains(required),
            "Classic CLASSIC_MENUS missing parity slot `{required}`"
        );
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
    execute_slot(&mut session, "view.splitView", None).expect("splitView on");
    assert!(slot_state(&session, "view.splitView").active);
    assert!(!slot_state(&session, "view.splitSideBySide").active);

    execute_slot(&mut session, "view.splitSideBySide", None).expect("splitSideBySide on");
    assert!(!slot_state(&session, "view.splitView").active);
    assert!(slot_state(&session, "view.splitSideBySide").active);

    execute_slot(&mut session, "view.splitSideBySide", Some(json!(false)))
        .expect("splitSideBySide off");
    assert!(!slot_state(&session, "view.splitView").active);
    assert!(!slot_state(&session, "view.splitSideBySide").active);
}

#[test]
fn m15_slots_have_modern_and_classic_parity() {
    let mut ribbon_slots = BTreeSet::new();
    for tab in RIBBON_TABS {
        for grp in tab.groups {
            for id in grp.slots {
                ribbon_slots.insert(*id);
            }
        }
    }
    let mut classic_slots = Vec::new();
    let mut classic_labels = Vec::new();
    for menu in CLASSIC_MENUS {
        collect_menu_slots_and_labels(menu.items, &mut classic_slots, &mut classic_labels);
    }
    let classic_set: BTreeSet<&'static str> = classic_slots.into_iter().collect();

    for required in [
        "file.properties",
        "edit.goTo",
        "insert.symbol",
        "bibliography.insertCitation",
        "bibliography.manageSources",
        "bibliography.style",
        "bibliography.insertBibliography",
        "view.styleSpotlight",
    ] {
        let desc = slot_descriptor(required)
            .unwrap_or_else(|| panic!("missing slot `{required}` in SLOT_REGISTRY"));
        assert!(
            desc.command.is_some(),
            "slot `{required}` must be wired to a canonical command"
        );
        assert!(
            ribbon_slots.contains(required),
            "Modern RIBBON_TABS missing parity slot `{required}`"
        );
        assert!(
            classic_set.contains(required),
            "Classic CLASSIC_MENUS missing parity slot `{required}`"
        );
    }

    // Issue 2: global settings belong in Settings dialog rather than Classic View menu.
    let view_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "view")
        .expect("classic view menu");
    let mut view_slots = Vec::new();
    let mut view_labels = Vec::new();
    collect_menu_slots_and_labels(view_menu.items, &mut view_slots, &mut view_labels);
    for excluded in [
        "view.chrome_mode",
        "view.direction",
        "view.setLocale",
        "view.theme",
        "view.darkCanvas",
        "view.uiScale",
        "view.ribbonCollapsed",
    ] {
        assert!(
            !view_slots.contains(&excluded),
            "global settings slot `{excluded}` must not appear in Classic View menu"
        );
    }
}

#[test]
fn ribbon_collapse_qat_customization_and_contextual_tabs_project_cleanly() {
    use super::super::{
        ContextKind, DEFAULT_QAT_SLOTS, QAT_CUSTOMIZABLE_SLOTS, sanitize_qat_slots,
    };
    assert_eq!(DEFAULT_QAT_SLOTS.len(), 5);
    assert!(!QAT_CUSTOMIZABLE_SLOTS.is_empty());
    for id in DEFAULT_QAT_SLOTS {
        assert!(
            QAT_CUSTOMIZABLE_SLOTS.contains(id),
            "default QAT slot `{id}` must be in QAT_CUSTOMIZABLE_SLOTS"
        );
    }
    for id in QAT_CUSTOMIZABLE_SLOTS {
        let desc = slot_descriptor(id)
            .unwrap_or_else(|| panic!("unknown QAT slot `{id}` in QAT_CUSTOMIZABLE_SLOTS"));
        assert!(
            desc.context.is_none(),
            "QAT slot `{id}` must not require a contextual selection"
        );
    }

    let sanitized = sanitize_qat_slots(&[
        "file.save".to_owned(),
        "nonexistent.bogus".to_owned(),
        "edit.undo".to_owned(),
        "file.save".to_owned(),
    ]);
    assert_eq!(sanitized, vec!["file.save", "edit.undo"]);

    let hf_tab = RIBBON_TABS
        .iter()
        .find(|t| t.context == Some(ContextKind::HeaderFooter))
        .expect("contextual Header & Footer tab must exist");
    assert!(!hf_tab.groups.is_empty());

    let eq_tab = RIBBON_TABS
        .iter()
        .find(|t| t.context == Some(ContextKind::Equation))
        .expect("contextual Equation tab must exist");
    assert!(!eq_tab.groups.is_empty());

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!slot_state(&session, "headerFooter.differentFirstPage").active);
    assert!(!slot_state(&session, "headerFooter.differentOddEven").active);
    execute_slot(&mut session, "headerFooter.differentFirstPage", None).unwrap();
    execute_slot(&mut session, "headerFooter.differentOddEven", None).unwrap();
    assert!(slot_state(&session, "headerFooter.differentFirstPage").active);
    assert!(slot_state(&session, "headerFooter.differentOddEven").active);
    execute_slot(&mut session, "headerFooter.totalPages", None).unwrap();

    execute_slot(&mut session, "equation.fraction", None).unwrap();
    execute_slot(&mut session, "equation.sqrt", None).unwrap();
    execute_slot(&mut session, "equation.superscript", None).unwrap();
    execute_slot(&mut session, "equation.subscript", None).unwrap();
    execute_slot(&mut session, "equation.remove", None).unwrap();
}

#[test]
fn m15_task7_settings_and_classic_insert_table_slots_project_with_parity() {
    let mut ribbon_slots = BTreeSet::new();
    for tab in RIBBON_TABS {
        for grp in tab.groups {
            for id in grp.slots {
                ribbon_slots.insert(*id);
            }
        }
    }
    let mut classic_slots = Vec::new();
    let mut classic_labels = Vec::new();
    for menu in CLASSIC_MENUS {
        collect_menu_slots_and_labels(menu.items, &mut classic_slots, &mut classic_labels);
    }
    let classic_set: BTreeSet<&'static str> = classic_slots.into_iter().collect();

    assert!(slot_descriptor("app.settings").is_some());
    assert!(ribbon_slots.contains("app.settings"));
    assert!(classic_set.contains("app.settings"));

    let insert_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "insert")
        .expect("classic insert menu");
    let mut ins_slots = Vec::new();
    let mut ins_labels = Vec::new();
    collect_menu_slots_and_labels(insert_menu.items, &mut ins_slots, &mut ins_labels);
    assert!(
        ins_slots.contains(&"insert.table"),
        "Classic Insert menu must include insert.table"
    );
}

#[test]
fn m17_dual_chrome_slots_and_shortcuts_have_complete_parity() {
    use crate::keymap::{KeyCode, KeyModifiers, KeyPlatform, lookup_shortcut};

    let mut ribbon_slots = BTreeSet::new();
    for tab in RIBBON_TABS {
        for grp in tab.groups {
            for id in grp.slots {
                ribbon_slots.insert(*id);
            }
        }
    }

    let menu_slots_for = |menu_id: &str| -> BTreeSet<&'static str> {
        let menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == menu_id)
            .unwrap_or_else(|| panic!("missing Classic menu `{menu_id}`"));
        let mut slots = Vec::new();
        let mut labels = Vec::new();
        collect_menu_slots_and_labels(menu.items, &mut slots, &mut labels);
        slots.into_iter().collect()
    };

    let insert_menu = menu_slots_for("insert");
    let format_menu = menu_slots_for("format");
    let table_menu = menu_slots_for("table");
    let view_menu = menu_slots_for("view");
    let tools_menu = menu_slots_for("tools");

    let m17_insert = [
        "insert.header",
        "insert.footer",
        "insert.caption",
        "insert.crossReference",
        "insert.tableOfFigures",
        "insert.markIndexEntry",
        "insert.markTcEntry",
        "insert.index",
        "index.applyConcordance",
        "bibliography.insertCitation",
        "bibliography.style",
        "bibliography.insertBibliography",
    ];
    let m17_format = [
        "paragraph.multilevelList",
        "paragraph.chapterNumbering",
        "paragraph.restartNumbering",
        "paragraph.continueNumbering",
        "layout.lineNumbers",
    ];
    let m17_table = [
        "table.formula",
        "table.sort",
        "table.convertTextToTable",
        "table.convertTableToText",
    ];
    let m17_view_tools = [
        "master.manage",
        "bibliography.manageSources",
        "fields.updateAll",
    ];

    let registry = CommandRegistry::default_builtin();
    for (menu_name, menu_set, expected) in [
        ("insert", &insert_menu, m17_insert.as_slice()),
        ("format", &format_menu, m17_format.as_slice()),
        ("table", &table_menu, m17_table.as_slice()),
    ] {
        for &id in expected {
            let desc = slot_descriptor(id)
                .unwrap_or_else(|| panic!("missing slot `{id}` in SLOT_REGISTRY"));
            let cmd = desc
                .command
                .unwrap_or_else(|| panic!("slot `{id}` must reference a command"));
            assert!(registry.contains(cmd), "unregistered command `{cmd}`");
            assert!(
                ribbon_slots.contains(id),
                "Modern RIBBON_TABS missing `{id}`"
            );
            assert!(
                menu_set.contains(id),
                "Classic `{menu_name}` menu missing `{id}`"
            );
        }
    }

    for id in m17_view_tools {
        let desc =
            slot_descriptor(id).unwrap_or_else(|| panic!("missing slot `{id}` in SLOT_REGISTRY"));
        let cmd = desc
            .command
            .unwrap_or_else(|| panic!("slot `{id}` must reference a command"));
        assert!(registry.contains(cmd), "unregistered command `{cmd}`");
        assert!(
            ribbon_slots.contains(id),
            "Modern RIBBON_TABS missing `{id}`"
        );
        assert!(
            view_menu.contains(id) || tools_menu.contains(id),
            "Classic `view` or `tools` menu missing `{id}`"
        );
    }
    assert!(
        !view_menu.contains("master.manage"),
        "Classic `view` menu should not expose `master.manage`"
    );
    assert!(
        !insert_menu.contains("master.manage"),
        "Classic `insert` menu should not expose `master.manage`"
    );
    assert!(
        tools_menu.contains("master.manage"),
        "Classic `tools` menu should expose `master.manage`"
    );
    assert!(
        tools_menu.contains("bibliography.manageSources"),
        "Classic `tools` menu should expose `bibliography.manageSources`"
    );
    assert!(
        tools_menu.contains("fields.updateAll"),
        "Classic `tools` menu should expose `fields.updateAll`"
    );
    assert!(
        tools_menu.contains("tools.compliance"),
        "Classic `tools` menu should expose `tools.compliance`"
    );
    assert!(
        ribbon_slots.contains("tools.compliance"),
        "Modern RIBBON_TABS should expose `tools.compliance`"
    );

    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    for id in m17_insert
        .iter()
        .chain(m17_format.iter())
        .chain(m17_table.iter())
        .chain(m17_view_tools.iter())
    {
        let _ = slot_state(&session, id);
    }

    for platform in [KeyPlatform::Windows, KeyPlatform::MacOs] {
        let mark_xe = lookup_shortcut(platform, KeyModifiers::ALT_SHIFT, KeyCode::Char('x'))
            .expect("Alt+Shift+X must bind insert.markIndexEntry");
        assert_eq!(mark_xe.command.as_str(), "insert.markIndexEntry");

        let mark_tc = lookup_shortcut(platform, KeyModifiers::ALT_SHIFT, KeyCode::Char('o'))
            .expect("Alt+Shift+O must bind insert.markTcEntry");
        assert_eq!(mark_tc.command.as_str(), "insert.markTcEntry");

        let update_all = lookup_shortcut(platform, KeyModifiers::NONE, KeyCode::F9)
            .expect("F9 must bind fields.updateAll");
        assert_eq!(update_all.command.as_str(), "fields.updateAll");
    }
}

#[test]
fn file_start_screen_and_header_footer_tab_have_parity() {
    let mut ribbon_slots = BTreeSet::new();
    for tab in RIBBON_TABS {
        for grp in tab.groups {
            for id in grp.slots {
                ribbon_slots.insert(*id);
            }
        }
    }
    let file_menu_spec = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "file")
        .expect("missing Classic menu `file`");
    let mut file_slots = Vec::new();
    let mut file_labels = Vec::new();
    collect_menu_slots_and_labels(file_menu_spec.items, &mut file_slots, &mut file_labels);
    let file_menu: BTreeSet<&'static str> = file_slots.into_iter().collect();

    assert!(slot_descriptor("file.startScreen").is_some());
    assert!(ribbon_slots.contains("file.startScreen"));
    assert!(file_menu.contains("file.startScreen"));
    assert!(super::super::QAT_CUSTOMIZABLE_SLOTS.contains(&"file.startScreen"));

    let lib_desc = slot_descriptor("file.documentLibrary").expect("file.documentLibrary");
    assert_eq!(lib_desc.label_key, "file.documentLibrary");
    assert_eq!(lib_desc.tooltip_key, Some("file.documentLibraryTooltip"));
    assert!(ribbon_slots.contains("file.documentLibrary"));
    assert!(file_menu.contains("file.documentLibrary"));
    assert!(super::super::QAT_CUSTOMIZABLE_SLOTS.contains(&"file.documentLibrary"));
    let lib_pos = file_menu_spec
        .items
        .iter()
        .position(|item| matches!(item, ClassicMenuItem::Slot("file.documentLibrary")))
        .expect("file.documentLibrary in classic file menu");
    let props_pos = file_menu_spec
        .items
        .iter()
        .position(|item| matches!(item, ClassicMenuItem::Slot("file.properties")))
        .expect("file.properties in classic file menu");
    assert_eq!(lib_pos, props_pos + 1);

    let hf_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "headerFooter")
        .expect("headerFooter tab");
    let mut hf_keys = vec![
        slot_descriptor("file.startScreen")
            .expect("file.startScreen")
            .label_key,
        hf_tab.label_key,
    ];
    for grp in hf_tab.groups {
        hf_keys.push(grp.label_key);
        for slot_id in grp.slots {
            let desc = slot_descriptor(slot_id)
                .unwrap_or_else(|| panic!("missing headerFooter slot `{slot_id}`"));
            hf_keys.push(desc.label_key);
        }
    }
    verify_labels_across_all_locales(&hf_keys);
}
