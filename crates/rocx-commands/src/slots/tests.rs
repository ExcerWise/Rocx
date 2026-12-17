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

#[test]
fn both_chrome_modes_share_valid_slot_ids_commands_and_14_locale_labels() {
    assert!(!SLOT_REGISTRY.is_empty(), "SLOT_REGISTRY must not be empty");
    assert!(!RIBBON_TABS.is_empty(), "RIBBON_TABS must not be empty");
    assert!(!CLASSIC_MENUS.is_empty(), "CLASSIC_MENUS must not be empty");
    assert!(
        !CLASSIC_TOOLBARS.is_empty(),
        "CLASSIC_TOOLBARS must not be empty"
    );

    let mut all_label_keys: Vec<&'static str> = Vec::new();
    collect_and_validate_registry(&mut all_label_keys);
    collect_and_validate_chrome_layouts(&mut all_label_keys);
    verify_labels_across_all_locales(&all_label_keys);

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let shared_slots = [
        "text.bold",
        "text.italic",
        "edit.undo",
        "edit.redo",
        "file.save",
        "paragraph.alignLeft",
        "paragraph.listBullet",
        "table.insertRowAbove",
        "image.wrap",
        "edit.cut",
        "file.print",
    ];

    assert_eq!(session.chrome_mode(), ChromeMode::ModernRibbon);
    let ribbon_states: Vec<_> = shared_slots
        .iter()
        .map(|id| slot_state(&session, id))
        .collect();

    execute_slot(&mut session, "view.chrome_mode", None).unwrap();
    assert_eq!(session.chrome_mode(), ChromeMode::ClassicMenus);
    let classic_states: Vec<_> = shared_slots
        .iter()
        .map(|id| slot_state(&session, id))
        .collect();

    assert_eq!(ribbon_states, classic_states);
}

#[test]
fn unwired_slots_render_disabled_with_engine_reason() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    for unwired in [
        "file.print",
        "styles.inspector",
        "view.ruler",
        "view.paragraphMarks",
        "view.navigationPane",
        "window.newWindow",
        "help.about",
        "slot.nonExistent",
    ] {
        let state = slot_state(&session, unwired);
        assert!(!state.enabled, "expected `{unwired}` disabled");
        assert!(!state.active);
        assert_eq!(state.reason_key, Some("disabledReason.notWired"));
        assert!(!state.disabled_reason.is_empty());

        let err = execute_slot(&mut session, unwired, None)
            .expect_err("unwired slot execution must fail cleanly");
        assert_eq!(err.control_error_code(), ControlErrorCode::UnknownCommand);
    }

    // Wired style gallery, design, pasteSpecial, and format.tabs slots resolve enabled and execute cleanly.
    assert!(slot_state(&session, "styles.gallery").enabled);
    assert!(slot_state(&session, "format.tabs").enabled);
    assert!(slot_state(&session, "design.themes").enabled);
    assert!(slot_state(&session, "design.colors").enabled);
    assert!(slot_state(&session, "design.fonts").enabled);
    assert!(slot_state(&session, "edit.pasteSpecial").enabled);
    execute_slot(&mut session, "styles.gallery", Some(json!("Normal"))).unwrap();
    execute_slot(
        &mut session,
        "format.tabs",
        Some(json!({ "stops": [{ "positionTwips": 1440, "alignment": "left" }] })),
    )
    .unwrap();
}

#[test]
fn execute_slot_drives_real_session_formatting_lists_tables_and_mode_toggles() {
    let dir = TempDirGuard::new("exec");
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Chrome text".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 6,
                },
            )
            .unwrap(),
        )
        .unwrap();

    assert!(!slot_state(&session, "text.bold").active);
    execute_slot(&mut session, "text.bold", None).unwrap();
    assert!(slot_state(&session, "text.bold").active);

    execute_slot(&mut session, "font.family", Some(json!("Georgia"))).unwrap();
    execute_slot(&mut session, "font.size", Some(json!(14.0))).unwrap();
    execute_slot(&mut session, "text.color", Some(json!("1F4E79"))).unwrap();
    execute_slot(&mut session, "text.highlight", Some(json!("yellow"))).unwrap();

    assert!(slot_state(&session, "paragraph.alignLeft").active);
    assert!(!slot_state(&session, "paragraph.alignCenter").active);
    execute_slot(&mut session, "paragraph.alignCenter", None).unwrap();
    assert!(slot_state(&session, "paragraph.alignCenter").active);
    assert!(!slot_state(&session, "paragraph.alignLeft").active);
    execute_slot(&mut session, "paragraph.alignJustify", None).unwrap();
    assert!(slot_state(&session, "paragraph.alignJustify").active);

    execute_slot(&mut session, "paragraph.lineSpacing", Some(json!(1.5))).unwrap();
    execute_slot(&mut session, "paragraph.increaseIndent", None).unwrap();
    execute_slot(&mut session, "paragraph.decreaseIndent", None).unwrap();
    execute_slot(&mut session, "paragraph.contextualSpacing", None).unwrap();
    assert!(slot_state(&session, "paragraph.contextualSpacing").active);

    assert!(!slot_state(&session, "paragraph.listBullet").active);
    execute_slot(&mut session, "paragraph.listBullet", None).unwrap();
    assert!(slot_state(&session, "paragraph.listBullet").active);
    assert!(!slot_state(&session, "paragraph.listOrdered").active);
    execute_slot(&mut session, "paragraph.listBullet", None).unwrap();
    assert!(!slot_state(&session, "paragraph.listBullet").active);

    execute_slot(&mut session, "paragraph.listOrdered", None).unwrap();
    assert!(slot_state(&session, "paragraph.listOrdered").active);
    assert!(!slot_state(&session, "paragraph.listBullet").active);

    // Contextual table slots start disabled outside table and become enabled after insert.
    assert!(!slot_state(&session, "table.insertRowBelow").enabled);
    execute_slot(&mut session, "insert.table", None).unwrap();
    assert!(slot_state(&session, "table.insertRowBelow").enabled);
    execute_slot(&mut session, "table.insertRowBelow", None).unwrap();
    execute_slot(&mut session, "table.cellFill", Some(json!("D9E1F2"))).unwrap();

    // Mode toggles, zoom, locale, saveAs, and export.
    execute_slot(&mut session, "view.direction", None).unwrap();
    assert_eq!(session.direction(), TextDirection::Rtl);
    assert!(slot_state(&session, "view.direction").active);
    execute_slot(&mut session, "view.setLocale", Some(json!("de"))).unwrap();
    assert_eq!(session.locale(), Locale::De);
    assert_eq!(session.direction(), TextDirection::Ltr);

    execute_slot(&mut session, "view.zoom", Some(json!(1.25))).unwrap();
    assert!((session.zoom() - 1.25).abs() < 1e-6);

    let save_path = dir.0.join("chrome_out.docx");
    execute_slot(
        &mut session,
        "file.saveAs",
        Some(json!({ "path": save_path.to_string_lossy() })),
    )
    .unwrap();
    assert!(save_path.exists());

    let md_path = dir.0.join("chrome_out.md");
    execute_slot(
        &mut session,
        "file.exportMarkdown",
        Some(json!(md_path.to_string_lossy())),
    )
    .unwrap();
    assert!(md_path.exists());

    let bad_type = execute_slot(&mut session, "font.family", Some(json!(123)));
    assert!(bad_type.is_err());
}

#[test]
fn export_odt_slot_writes_valid_odt_without_rebinding_session() {
    let dir = TempDirGuard::new("export_odt_slot");
    let desc = slot_descriptor("file.exportOdt").expect("file.exportOdt descriptor");
    assert_eq!(desc.label_key, "toolbar.exportOdt");
    assert_eq!(desc.command, Some("file.export"));
    assert_eq!(desc.dispatch, SlotDispatchKind::Export);

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Slot export ODT".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    let save_path = dir.0.join("bound.docx");
    execute_slot(
        &mut session,
        "file.saveAs",
        Some(json!({ "path": save_path.to_string_lossy() })),
    )
    .unwrap();

    let odt_path = dir.0.join("chrome_out.odt");
    execute_slot(
        &mut session,
        "file.exportOdt",
        Some(json!(odt_path.to_string_lossy())),
    )
    .unwrap();
    assert!(odt_path.exists());

    let odt_bytes = std::fs::read(&odt_path).unwrap();
    let odt_zip = rocx_store::read_zip_bounded(&odt_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(
        odt_zip.get("mimetype").map(|e| e.bytes.as_slice()),
        Some(b"application/vnd.oasis.opendocument.text".as_slice())
    );
    assert!(odt_zip.get("content.xml").is_some());
    assert_eq!(session.lifecycle().source_path, Some(save_path));
    assert_eq!(session.lifecycle().opened_format, rocx_io::FormatId::Docx);
}

#[test]
fn tracked_changes_mode_disables_mutating_slots_with_localized_engine_reason() {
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
                    r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
                )
                .as_bytes(),
            ),
            (
                "word/styles.xml".to_owned(),
                format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
            ),
            (
                "word/settings.xml".to_owned(),
                format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#)
                    .as_bytes(),
            ),
        ])
        .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    // Structural controls remain disabled under trackRevisions with localized trackedOnly reason.
    let pb_state = slot_state(&session, "insert.pageBreak");
    assert!(!pb_state.enabled);
    assert_eq!(pb_state.reason_key, Some("disabledReason.trackedOnly"));
    assert!(!pb_state.disabled_reason.is_empty());

    execute_slot(&mut session, "view.setLocale", Some(json!("fr"))).unwrap();
    let fr_pb = slot_state(&session, "insert.pageBreak");
    assert_eq!(fr_pb.reason_key, Some("disabledReason.trackedOnly"));
    assert_ne!(fr_pb.disabled_reason, pb_state.disabled_reason);

    for structural_slot in ["insert.table", "table.insertRowBelow", "styles.new"] {
        assert_eq!(
            slot_state(&session, structural_slot).reason_key,
            Some("disabledReason.trackedOnly"),
            "`{structural_slot}` must remain disabled under trackRevisions"
        );
    }

    // Non-mutating chrome controls remain enabled under trackRevisions.
    assert!(slot_state(&session, "view.chrome_mode").enabled);
    assert!(slot_state(&session, "view.zoom_in").enabled);
    assert!(slot_state(&session, "tools.spelling").enabled);
    assert!(slot_state(&session, "edit.find").enabled);
    assert!(slot_state(&session, "tools.wordCount").enabled);

    // Text formatting, paste, replace, and selected cut now execute through TrackedAuthoringEngine.
    assert!(slot_state(&session, "text.bold").enabled);
    assert!(slot_state(&session, "edit.paste").enabled);
    assert!(slot_state(&session, "edit.pastePlain").enabled);
    assert!(slot_state(&session, "edit.replace").enabled);
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 5,
                },
            )
            .unwrap(),
        )
        .unwrap();
    assert!(slot_state(&session, "edit.cut").enabled);
}

#[test]
fn task6_clipboard_find_replace_and_word_count_slots_execute_cleanly() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    execute_slot(
        &mut session,
        "edit.pastePlain",
        Some(json!({
            "plainText": "Hello World",
            "wordHtml": "<p><b>Hello World</b></p>"
        })),
    )
    .unwrap();
    let elem = rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(elem),
        "Hello World"
    );
    let xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert!(!xml.contains("<w:b/") && !xml.contains("<w:b "));

    let wc = execute_slot(&mut session, "tools.wordCount", None).unwrap();
    assert_eq!(wc.data["words"], 2);

    // Missing query on edit.find / edit.replace returns BadRequest cleanly (no panic).
    let find_empty = execute_slot(&mut session, "edit.find", None).unwrap_err();
    assert_eq!(
        find_empty.control_error_code(),
        ControlErrorCode::BadRequest
    );
    let replace_empty = execute_slot(&mut session, "edit.replace", None).unwrap_err();
    assert_eq!(
        replace_empty.control_error_code(),
        ControlErrorCode::BadRequest
    );

    let found = execute_slot(&mut session, "edit.find", Some(json!("World"))).unwrap();
    assert_eq!(found.data["totalMatches"], 1);

    let replaced = execute_slot(
        &mut session,
        "edit.replace",
        Some(json!({ "query": "World", "replacement": "Rust" })),
    )
    .unwrap();
    assert_eq!(replaced.data["replaced"], true);

    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 5,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let cut = execute_slot(&mut session, "edit.cut", None).unwrap();
    assert_eq!(cut.data["plainText"], "Hello");
    let paste = execute_slot(&mut session, "edit.paste", None).unwrap();
    assert_eq!(paste.data["pasted"], true);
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

#[test]
fn contextual_picture_slots_follow_drawing_selection_and_execute() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let before = slot_state(&session, "image.wrap");
    assert!(!before.enabled);
    assert_eq!(before.reason_key, Some("disabledReason.noDrawing"));

    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    execute_slot(
        &mut session,
        "insert.image",
        Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
    )
    .unwrap();

    assert!(slot_state(&session, "image.wrap").enabled);
    assert!(slot_state(&session, "image.rotateClockwise").enabled);
    assert!(slot_state(&session, "image.flipHorizontal").enabled);
    assert!(slot_state(&session, "image.flipVertical").enabled);
    assert!(slot_state(&session, "image.delete").enabled);

    // Inline drawing (<wp:inline>): 4-step 90-deg rotation wrap and flipH/flipV toggles.
    for expected_rot in ["5400000", "10800000", "16200000", "0"] {
        execute_slot(&mut session, "image.rotateClockwise", None).unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session).0.as_deref(),
            Some(expected_rot)
        );
    }
    for expected_h in ["1", "0", "1"] {
        execute_slot(&mut session, "image.flipHorizontal", None).unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session).1.as_deref(),
            Some(expected_h)
        );
    }
    for expected_v in ["1", "0", "1"] {
        execute_slot(&mut session, "image.flipVertical", None).unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session).2.as_deref(),
            Some(expected_v)
        );
    }

    // Convert to floating (<wp:anchor>) and verify rotation wrap + flip toggles still work.
    execute_slot(&mut session, "image.wrap", Some(json!("square"))).unwrap();
    for expected_rot in ["5400000", "10800000", "16200000", "0"] {
        execute_slot(&mut session, "image.rotateClockwise", None).unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session).0.as_deref(),
            Some(expected_rot)
        );
    }
    for expected_h in ["0", "1"] {
        execute_slot(&mut session, "image.flipHorizontal", None).unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session).1.as_deref(),
            Some(expected_h)
        );
    }
    for expected_v in ["0", "1"] {
        execute_slot(&mut session, "image.flipVertical", None).unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session).2.as_deref(),
            Some(expected_v)
        );
    }

    // Explicit parameter overrides still apply directly.
    execute_slot(
        &mut session,
        "image.rotateClockwise",
        Some(json!({ "rotation60k": 2_700_000, "flipH": false })),
    )
    .unwrap();
    assert_eq!(
        selected_drawing_xfrm_attrs(&session),
        (
            Some("2700000".to_owned()),
            Some("0".to_owned()),
            Some("1".to_owned())
        )
    );

    execute_slot(
        &mut session,
        "image.properties",
        Some(json!({ "altText": "Diagram" })),
    )
    .unwrap();
    execute_slot(&mut session, "image.delete", None).unwrap();

    let after_delete = slot_state(&session, "image.wrap");
    assert!(!after_delete.enabled);
    assert_eq!(after_delete.reason_key, Some("disabledReason.noDrawing"));
}

#[test]
fn parameter_requiring_dialog_slots_reject_none_without_stripping_formatting() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Styled text".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 11,
                },
            )
            .unwrap(),
        )
        .unwrap();

    execute_slot(
        &mut session,
        "format.font",
        Some(json!({ "family": "Georgia" })),
    )
    .unwrap();
    execute_slot(
        &mut session,
        "format.bordersAndShading",
        Some(json!({
            "edges": [{ "edge": "top", "val": "single", "sizeEighthsPt": 8, "color": "1F4E79" }]
        })),
    )
    .unwrap();

    let rev_before = session.snapshot().revision;
    let xml_before =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert!(xml_before.contains("w:rFonts"));
    assert!(xml_before.contains("Georgia"));
    assert!(xml_before.contains("w:pBdr"));

    for slot_id in [
        "format.font",
        "format.bordersAndShading",
        "paragraph.borders",
        "format.paragraph",
        "format.tabs",
        "edit.find",
        "edit.replace",
        "file.open",
        "file.saveAs",
        "styles.new",
        "styles.modify",
        "insert.hyperlink",
        "insert.bookmark",
        "insert.equation",
        "insert.watermark",
        "design.pageColor",
        "design.pageBorders",
        "layout.columns",
        "layout.lineNumbers",
        "layout.pageSetup",
        "tools.language",
        "insert.image",
    ] {
        let err = execute_slot(&mut session, slot_id, None)
            .expect_err(&format!("`{slot_id}` must reject None"));
        assert!(
            matches!(err, CommandError::BadRequest(_)),
            "expected BadRequest for `{slot_id}` with None, got {err:?}"
        );
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }

    // Preserve <w:rFonts> and <w:pBdr> and revision across rejected parameterless calls.
    assert_eq!(session.snapshot().revision, rev_before);
    let xml_after_text_slots =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert_eq!(xml_after_text_slots, xml_before);

    // Table context: table.properties and table.cellBorders reject None without empty edits.
    execute_slot(&mut session, "insert.table", None).unwrap();
    let rev_table = session.snapshot().revision;
    for table_slot in ["table.properties", "table.cellBorders"] {
        let err = execute_slot(&mut session, table_slot, None)
            .expect_err(&format!("`{table_slot}` must reject None"));
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }
    assert_eq!(session.snapshot().revision, rev_table);
    execute_slot(&mut session, "table.splitCell", None).unwrap();

    // Picture context: image.properties, image.crop, and image.resize reject None.
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    execute_slot(
        &mut session,
        "insert.image",
        Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
    )
    .unwrap();
    let rev_img = session.snapshot().revision;
    for img_slot in ["image.properties", "image.crop", "image.resize"] {
        let err = execute_slot(&mut session, img_slot, None)
            .expect_err(&format!("`{img_slot}` must reject None"));
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }
    assert_eq!(session.snapshot().revision, rev_img);

    // Intentionally parameterless Dialog/Command slots remain operational on None.
    assert!(execute_slot(&mut session, "tools.wordCount", None).is_ok());
    assert!(execute_slot(&mut session, "tools.spelling", None).is_ok());
    assert!(execute_slot(&mut session, "styles.manage", None).is_ok());
    assert!(execute_slot(&mut session, "file.updateAttachedTemplate", None).is_ok());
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

#[test]
fn value_slots_reject_none_and_null_without_stripping_formatting() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Styled text".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 11,
                },
            )
            .unwrap(),
        )
        .unwrap();

    execute_slot(&mut session, "font.family", Some(json!("Georgia"))).unwrap();
    execute_slot(&mut session, "font.size", Some(json!(14.0))).unwrap();
    execute_slot(&mut session, "text.color", Some(json!("1F4E79"))).unwrap();
    execute_slot(&mut session, "text.highlight", Some(json!("yellow"))).unwrap();
    execute_slot(&mut session, "paragraph.lineSpacing", Some(json!(1.5))).unwrap();
    execute_slot(&mut session, "paragraph.shading", Some(json!("EDEDED"))).unwrap();

    let rev_before = session.snapshot().revision;
    let xml_before =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert!(xml_before.contains("w:rFonts"));
    assert!(xml_before.contains("w:sz"));
    assert!(xml_before.contains("w:color"));
    assert!(xml_before.contains("w:highlight"));
    assert!(xml_before.contains("w:spacing"));
    assert!(xml_before.contains("w:shd"));

    assert_slots_reject_none_and_null(
        &mut session,
        &[
            "edit.find",
            "font.family",
            "font.size",
            "text.color",
            "text.highlight",
            "paragraph.lineSpacing",
            "paragraph.shading",
            "styles.gallery",
            "layout.margins",
            "layout.orientation",
            "layout.pageSize",
            "view.zoom",
            "view.setLocale",
        ],
    );

    assert_eq!(session.snapshot().revision, rev_before);
    let xml_after_text =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert_eq!(xml_after_text, xml_before);

    // Table context: table.cellFill and table.cellAlign reject None and Value::Null.
    execute_slot(&mut session, "insert.table", None).unwrap();
    execute_slot(&mut session, "table.cellFill", Some(json!("D9E1F2"))).unwrap();
    execute_slot(&mut session, "table.cellAlign", Some(json!("center"))).unwrap();
    let rev_table = session.snapshot().revision;
    let xml_table_before =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert!(xml_table_before.contains("D9E1F2"));
    assert!(xml_table_before.contains("w:vAlign"));

    assert_slots_reject_none_and_null(&mut session, &["table.cellFill", "table.cellAlign"]);
    assert_eq!(session.snapshot().revision, rev_table);
    let xml_table_after =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert_eq!(xml_table_after, xml_table_before);

    // Picture context: image.wrap rejects None and Value::Null.
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    execute_slot(
        &mut session,
        "insert.image",
        Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
    )
    .unwrap();
    execute_slot(&mut session, "image.wrap", Some(json!("square"))).unwrap();
    let rev_img = session.snapshot().revision;
    let xml_img_before =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();

    assert_slots_reject_none_and_null(&mut session, &["image.wrap"]);
    assert_eq!(session.snapshot().revision, rev_img);
    let xml_img_after =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert_eq!(xml_img_after, xml_img_before);
}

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
    let view_idx = RIBBON_TABS
        .iter()
        .position(|t| t.id == "view")
        .expect("view tab");
    assert_eq!(review_tab_idx, ref_idx + 1);
    assert_eq!(view_idx, review_tab_idx + 1);

    let review_tab = &RIBBON_TABS[review_tab_idx];
    let group_ids: Vec<&str> = review_tab.groups.iter().map(|g| g.id).collect();
    assert_eq!(
        group_ids,
        vec![
            "review.proofing",
            "review.comments",
            "review.tracking",
            "review.changes",
            "review.compare",
            "review.history",
        ]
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
    use super::{ContextKind, DEFAULT_QAT_SLOTS, QAT_CUSTOMIZABLE_SLOTS, sanitize_qat_slots};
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
    assert!(super::QAT_CUSTOMIZABLE_SLOTS.contains(&"file.startScreen"));

    let lib_desc = slot_descriptor("file.documentLibrary").expect("file.documentLibrary");
    assert_eq!(lib_desc.label_key, "file.documentLibrary");
    assert_eq!(lib_desc.tooltip_key, Some("file.documentLibraryTooltip"));
    assert!(ribbon_slots.contains("file.documentLibrary"));
    assert!(file_menu.contains("file.documentLibrary"));
    assert!(super::QAT_CUSTOMIZABLE_SLOTS.contains(&"file.documentLibrary"));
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

#[test]
fn shape_format_context_tab_and_classic_slots_have_parity() {
    use super::{ContextKind, context_is_active};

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
    assert_eq!(eq_tab.context, Some(super::ContextKind::Equation));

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
            Some(super::ContextKind::Equation),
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

    let review_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "review")
        .expect("review tab");
    let review_proofing = review_tab
        .groups
        .iter()
        .find(|g| g.id == "review.proofing")
        .expect("review.proofing group");
    assert!(review_proofing.slots.contains(&"tools.thesaurus"));
    assert!(review_proofing.slots.contains(&"tools.dictionaries"));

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
        assert_eq!(desc.dispatch, super::SlotDispatchKind::Dialog);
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
    assert_eq!(desc.shape, super::SlotShape::Dropdown);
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
    assert_eq!(desc.shape, super::SlotShape::Icon);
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
    assert_eq!(desc.shape, super::SlotShape::Icon);
    assert_eq!(desc.command_id(), None);

    let review_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "review")
        .expect("ribbon review tab");
    assert!(
        review_tab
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
        assert_eq!(desc.shape, super::SlotShape::Icon);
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
