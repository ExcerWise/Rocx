use gpui_kit::{Keystroke, Modifiers};
use rocx_commands::{CommandRequest, KeyPlatform};
use rocx_contracts::CommandId;
use serde_json::json;

use super::{KeyDispatch, translate_keystroke};
use crate::chrome_router::HostRequestedAction;
use crate::state::ActiveDialog;

fn gpui_key(modifiers: Modifiers, key: &str, key_char: Option<&str>) -> Keystroke {
    Keystroke {
        modifiers,
        key: key.to_owned(),
        key_char: key_char.map(ToOwned::to_owned),
    }
}

#[test]
fn windows_alt_gr_printable_char_bypasses_primary_alt_shortcuts_dm3() {
    let ctrl_alt = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };

    for (raw_key, composed) in [("c", "ć"), ("q", "@"), ("e", "€"), ("7", "{")] {
        let ks = gpui_key(ctrl_alt, raw_key, Some(composed));
        assert_eq!(
            translate_keystroke(&ks, KeyPlatform::Windows, false),
            KeyDispatch::InsertText(composed.to_owned()),
            "AltGr+{raw_key} -> `{composed}` must insert text"
        );
    }

    // Control-only chord with `key_char: None` (true Ctrl+Alt+C / Ctrl+Alt+F) stays a shortcut.
    let painter = gpui_key(ctrl_alt, "c", None);
    assert_eq!(
        translate_keystroke(&painter, KeyPlatform::Windows, false),
        KeyDispatch::Shortcut(CommandRequest::new(
            CommandId::new("edit.formatPainterToggle").unwrap(),
            json!({})
        ))
    );

    let footnote = gpui_key(ctrl_alt, "f", None);
    assert_eq!(
        translate_keystroke(&footnote, KeyPlatform::Windows, false),
        KeyDispatch::Shortcut(CommandRequest::new(
            CommandId::new("insert.footnote").unwrap(),
            json!({})
        ))
    );
}

#[test]
fn zoom_in_subscript_superscript_and_shift_backspace_normalize_cleanly_dm4() {
    let ctrl = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    let ctrl_shift = Modifiers {
        control: true,
        shift: true,
        ..Modifiers::default()
    };
    let cmd = Modifiers {
        platform: true,
        ..Modifiers::default()
    };
    let cmd_shift = Modifiers {
        platform: true,
        shift: true,
        ..Modifiers::default()
    };
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };

    for key in ["+", "add", "kp_add"] {
        assert_eq!(
            translate_keystroke(&gpui_key(ctrl, key, None), KeyPlatform::Windows, false),
            KeyDispatch::Shortcut(CommandRequest::new(
                CommandId::new("view.zoom_in").unwrap(),
                json!({})
            ))
        );
    }

    for key in ["-", "subtract", "kp_subtract"] {
        assert_eq!(
            translate_keystroke(&gpui_key(ctrl, key, None), KeyPlatform::Windows, false),
            KeyDispatch::Shortcut(CommandRequest::new(
                CommandId::new("view.zoom_out").unwrap(),
                json!({})
            ))
        );
    }

    assert_eq!(
        translate_keystroke(&gpui_key(ctrl, "=", None), KeyPlatform::Windows, false),
        KeyDispatch::Shortcut(CommandRequest::new(
            CommandId::new("text.subscript").unwrap(),
            json!({})
        ))
    );

    assert_eq!(
        translate_keystroke(
            &gpui_key(ctrl_shift, "=", None),
            KeyPlatform::Windows,
            false
        ),
        KeyDispatch::Shortcut(CommandRequest::new(
            CommandId::new("text.superscript").unwrap(),
            json!({})
        ))
    );
    assert_eq!(
        translate_keystroke(&gpui_key(cmd_shift, "=", None), KeyPlatform::MacOs, false),
        KeyDispatch::Shortcut(CommandRequest::new(
            CommandId::new("text.superscript").unwrap(),
            json!({})
        ))
    );

    assert_eq!(
        translate_keystroke(
            &gpui_key(shift, "backspace", None),
            KeyPlatform::Windows,
            false
        ),
        KeyDispatch::Shortcut(CommandRequest::new(
            CommandId::new("edit.deleteBackward").unwrap(),
            json!({"unit": "char"})
        ))
    );

    assert_eq!(
        translate_keystroke(&gpui_key(ctrl, "b", None), KeyPlatform::Windows, false),
        KeyDispatch::Shortcut(CommandRequest::new(
            CommandId::new("text.bold").unwrap(),
            json!({})
        ))
    );
    assert_eq!(
        translate_keystroke(&gpui_key(cmd, "b", None), KeyPlatform::MacOs, false),
        KeyDispatch::Shortcut(CommandRequest::new(
            CommandId::new("text.bold").unwrap(),
            json!({})
        ))
    );

    assert_eq!(
        translate_keystroke(
            &gpui_key(Modifiers::default(), "a", Some("A")),
            KeyPlatform::Windows,
            false
        ),
        KeyDispatch::InsertText("A".to_owned())
    );
}

#[test]
fn text_keys_respect_ime_active_and_cancel_on_escape() {
    assert_eq!(
        translate_keystroke(
            &gpui_key(Modifiers::default(), "escape", None),
            KeyPlatform::Windows,
            true
        ),
        KeyDispatch::CancelIme
    );
    for ks in [
        gpui_key(Modifiers::default(), "a", Some("a")),
        gpui_key(Modifiers::default(), "backspace", None),
        gpui_key(Modifiers::default(), "enter", None),
        gpui_key(
            Modifiers {
                control: true,
                ..Modifiers::default()
            },
            "b",
            None,
        ),
    ] {
        assert_eq!(
            translate_keystroke(&ks, KeyPlatform::Windows, true),
            KeyDispatch::Ignored
        );
    }
}

#[test]
fn ui_host_triggers_resolve_to_dialogs_and_actions() {
    let ctrl = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    let ctrl_shift = Modifiers {
        control: true,
        shift: true,
        ..Modifiers::default()
    };
    assert_eq!(
        translate_keystroke(&gpui_key(ctrl, "o", None), KeyPlatform::Windows, false),
        KeyDispatch::HostAction {
            trigger: "ui.openFile",
            action: HostRequestedAction::OpenFile,
        }
    );
    assert_eq!(
        translate_keystroke(
            &gpui_key(ctrl_shift, "s", None),
            KeyPlatform::Windows,
            false
        ),
        KeyDispatch::HostAction {
            trigger: "ui.openSaveAs",
            action: HostRequestedAction::SaveAs,
        }
    );
    assert_eq!(
        translate_keystroke(&gpui_key(ctrl, "p", None), KeyPlatform::Windows, false),
        KeyDispatch::HostDialog {
            trigger: "ui.openPrint",
            dialog: ActiveDialog::Print,
        }
    );
    assert_eq!(
        translate_keystroke(&gpui_key(ctrl, "f", None), KeyPlatform::Windows, false),
        KeyDispatch::HostDialog {
            trigger: "ui.openFind",
            dialog: ActiveDialog::FindReplace { replace: false },
        }
    );
    assert_eq!(
        translate_keystroke(&gpui_key(ctrl, "h", None), KeyPlatform::Windows, false),
        KeyDispatch::HostDialog {
            trigger: "ui.openReplace",
            dialog: ActiveDialog::FindReplace { replace: true },
        }
    );
    assert_eq!(
        translate_keystroke(&gpui_key(ctrl, "k", None), KeyPlatform::Windows, false),
        KeyDispatch::HostDialog {
            trigger: "ui.openHyperlink",
            dialog: ActiveDialog::Hyperlink,
        }
    );
    assert_eq!(
        translate_keystroke(
            &gpui_key(ctrl_shift, "f5", None),
            KeyPlatform::Windows,
            false
        ),
        KeyDispatch::HostDialog {
            trigger: "ui.openBookmark",
            dialog: ActiveDialog::Bookmark,
        }
    );
}

#[test]
fn ctrl_shift_j_and_read_only_filter_dispatch_cleanly() {
    let ctrl_shift = Modifiers {
        control: true,
        shift: true,
        ..Modifiers::default()
    };
    let cmd_shift = Modifiers {
        platform: true,
        shift: true,
        ..Modifiers::default()
    };
    let ctrl = Modifiers {
        control: true,
        ..Modifiers::default()
    };

    let win_fs = translate_keystroke(
        &gpui_key(ctrl_shift, "j", None),
        KeyPlatform::Windows,
        false,
    );
    assert_eq!(
        win_fs,
        KeyDispatch::Shortcut(CommandRequest::new(
            CommandId::new("view.toggleFullScreen").unwrap(),
            json!({})
        ))
    );
    assert!(super::is_allowed_read_only_dispatch(&win_fs));

    let mac_fs = translate_keystroke(&gpui_key(cmd_shift, "J", None), KeyPlatform::MacOs, false);
    assert_eq!(mac_fs, win_fs);

    let copy = translate_keystroke(&gpui_key(ctrl, "c", None), KeyPlatform::Windows, false);
    assert!(super::is_allowed_read_only_dispatch(&copy));

    let find = translate_keystroke(&gpui_key(ctrl, "f", None), KeyPlatform::Windows, false);
    assert!(super::is_allowed_read_only_dispatch(&find));

    let bold = translate_keystroke(&gpui_key(ctrl, "b", None), KeyPlatform::Windows, false);
    assert!(!super::is_allowed_read_only_dispatch(&bold));

    let replace = translate_keystroke(&gpui_key(ctrl, "h", None), KeyPlatform::Windows, false);
    assert!(!super::is_allowed_read_only_dispatch(&replace));

    let win_pp = translate_keystroke(
        &gpui_key(ctrl_shift, "o", None),
        KeyPlatform::Windows,
        false,
    );
    assert_eq!(
        win_pp,
        KeyDispatch::Shortcut(CommandRequest::new(
            CommandId::new("view.printPreview").unwrap(),
            json!({})
        ))
    );
    assert!(super::is_allowed_read_only_dispatch(&win_pp));

    let mac_pp = translate_keystroke(&gpui_key(cmd_shift, "O", None), KeyPlatform::MacOs, false);
    assert_eq!(mac_pp, win_pp);
    assert!(super::is_allowed_read_only_dispatch(&mac_pp));

    let insert = translate_keystroke(
        &gpui_key(Modifiers::default(), "a", Some("a")),
        KeyPlatform::Windows,
        false,
    );
    assert!(!super::is_allowed_read_only_dispatch(&insert));

    let goto = translate_keystroke(&gpui_key(ctrl, "g", None), KeyPlatform::Windows, false);
    assert_eq!(
        goto,
        KeyDispatch::HostDialog {
            trigger: "ui.openGoTo",
            dialog: ActiveDialog::GoTo,
        }
    );
    assert!(super::is_allowed_read_only_dispatch(&goto));

    let settings = translate_keystroke(&gpui_key(ctrl, ",", None), KeyPlatform::Windows, false);
    assert_eq!(
        settings,
        KeyDispatch::HostDialog {
            trigger: "ui.openSettings",
            dialog: ActiveDialog::Settings,
        }
    );
    assert!(super::is_allowed_read_only_dispatch(&settings));
}

#[test]
fn m17_word_shortcuts_alt_shift_x_o_and_f9_translate_on_windows_and_macos() {
    let alt_shift = Modifiers {
        alt: true,
        shift: true,
        ..Modifiers::default()
    };
    for platform in [KeyPlatform::Windows, KeyPlatform::MacOs] {
        assert_eq!(
            translate_keystroke(&gpui_key(alt_shift, "x", None), platform, false),
            KeyDispatch::Shortcut(CommandRequest::new(
                CommandId::new("insert.markIndexEntry").unwrap(),
                json!({})
            ))
        );
        assert_eq!(
            translate_keystroke(&gpui_key(alt_shift, "o", None), platform, false),
            KeyDispatch::Shortcut(CommandRequest::new(
                CommandId::new("insert.markTcEntry").unwrap(),
                json!({})
            ))
        );
        assert_eq!(
            translate_keystroke(&gpui_key(Modifiers::default(), "f9", None), platform, false),
            KeyDispatch::Shortcut(CommandRequest::new(
                CommandId::new("fields.updateAll").unwrap(),
                json!({})
            ))
        );
    }
}

#[test]
fn keymap_bridge_honors_custom_overrides_without_breaking_altgr_ime_or_readonly() {
    use rocx_commands::{CustomKeymap, KeyCode, KeyModifiers, ShortcutKeyChord, ShortcutOverride};

    use super::{is_allowed_read_only_dispatch, translate_keystroke_with_keymap};
    use crate::profile::DesktopSettings;

    let mut custom = CustomKeymap::default();
    // Rebind text.bold to Ctrl+Alt+B and rebind edit.copy to F9.
    custom.overrides.insert(
        "text.bold".to_owned(),
        ShortcutOverride {
            command: "text.bold".to_owned(),
            params_json: "{}".to_owned(),
            chord: Some(ShortcutKeyChord {
                modifiers: KeyModifiers::PRIMARY_ALT,
                key: KeyCode::Char('b'),
            }),
        },
    );
    custom.overrides.insert(
        "edit.copy".to_owned(),
        ShortcutOverride {
            command: "edit.copy".to_owned(),
            params_json: "{}".to_owned(),
            chord: Some(ShortcutKeyChord {
                modifiers: KeyModifiers::NONE,
                key: KeyCode::F9,
            }),
        },
    );
    // Also bind Ctrl+Alt+E to text.italic to verify Windows AltGr with key_char still wins.
    custom.overrides.insert(
        "text.italic".to_owned(),
        ShortcutOverride {
            command: "text.italic".to_owned(),
            params_json: "{}".to_owned(),
            chord: Some(ShortcutKeyChord {
                modifiers: KeyModifiers::PRIMARY_ALT,
                key: KeyCode::Char('e'),
            }),
        },
    );

    let ctrl = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    let ctrl_alt = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };

    // Custom Ctrl+Alt+B (key_char: None) dispatches text.bold.
    let bold_dispatch = translate_keystroke_with_keymap(
        &gpui_key(ctrl_alt, "b", None),
        KeyPlatform::Windows,
        false,
        &custom,
    );
    assert_eq!(
        bold_dispatch,
        KeyDispatch::Shortcut(CommandRequest::new(
            CommandId::new("text.bold").unwrap(),
            json!({})
        ))
    );
    // Read-only mode must still block custom editing shortcuts.
    assert!(!is_allowed_read_only_dispatch(&bold_dispatch));

    // Custom F9 dispatches edit.copy, which remains allowed in read-only mode.
    let copy_dispatch = translate_keystroke_with_keymap(
        &gpui_key(Modifiers::default(), "f9", None),
        KeyPlatform::Windows,
        false,
        &custom,
    );
    assert_eq!(
        copy_dispatch,
        KeyDispatch::Shortcut(CommandRequest::new(
            CommandId::new("edit.copy").unwrap(),
            json!({})
        ))
    );
    assert!(is_allowed_read_only_dispatch(&copy_dispatch));

    // Old Ctrl+B no longer fires text.bold.
    assert_eq!(
        translate_keystroke_with_keymap(
            &gpui_key(ctrl, "b", None),
            KeyPlatform::Windows,
            false,
            &custom,
        ),
        KeyDispatch::Ignored
    );

    // Windows AltGr printable character (Ctrl+Alt+E with key_char: Some("€")) still inserts text!
    assert_eq!(
        translate_keystroke_with_keymap(
            &gpui_key(ctrl_alt, "e", Some("€")),
            KeyPlatform::Windows,
            false,
            &custom,
        ),
        KeyDispatch::InsertText("€".to_owned())
    );

    // IME active state cancels on Escape and ignores custom shortcuts.
    assert_eq!(
        translate_keystroke_with_keymap(
            &gpui_key(Modifiers::default(), "escape", None),
            KeyPlatform::Windows,
            true,
            &custom,
        ),
        KeyDispatch::CancelIme
    );
    assert_eq!(
        translate_keystroke_with_keymap(
            &gpui_key(ctrl_alt, "b", None),
            KeyPlatform::Windows,
            true,
            &custom,
        ),
        KeyDispatch::Ignored
    );

    // DesktopSettings JSON round-trip and malformed/bare-char sanitization.
    let settings = DesktopSettings {
        custom_shortcuts: custom.clone(),
        ..DesktopSettings::default()
    };
    let json_str = serde_json::to_string(&settings).expect("serialize DesktopSettings");
    let parsed: DesktopSettings =
        serde_json::from_str(&json_str).expect("deserialize DesktopSettings");
    assert_eq!(parsed.custom_shortcuts, custom);

    let dir = std::env::temp_dir().join(format!("rocx-t8-settings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("settings.json");
    let mut dirty_json: serde_json::Value = serde_json::from_str(&json_str).expect("value");
    dirty_json["custom_shortcuts"]["overrides"]["bad.bare"] = json!({
        "command": "text.underline",
        "params_json": "{}",
        "chord": { "modifiers": { "primary": false, "ctrl": false, "shift": false, "alt": false, "meta": false }, "key": { "Char": "a" } }
    });
    std::fs::write(&path, serde_json::to_vec(&dirty_json).unwrap()).unwrap();
    let loaded = DesktopSettings::load(&path).expect("load sanitized settings");
    assert!(!loaded.custom_shortcuts.overrides.contains_key("bad.bare"));
    assert!(loaded.custom_shortcuts.overrides.contains_key("text.bold"));
    let _ = std::fs::remove_dir_all(&dir);

    // Recorder chord conversion ignores standalone modifier keys and normalizes real keys.
    assert_eq!(
        super::gpui_keystroke_to_chord(&gpui_key(ctrl, "control", None), KeyPlatform::Windows),
        None
    );
    assert_eq!(
        super::gpui_keystroke_to_chord(&gpui_key(ctrl, "B", None), KeyPlatform::Windows),
        Some(ShortcutKeyChord {
            modifiers: KeyModifiers::PRIMARY,
            key: KeyCode::Char('b'),
        })
    );

    // Windows AltGr (Control+Alt with printable key_char) must be rejected by the shortcut recorder.
    let alt_gr = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };
    for (raw_key, composed) in [("q", "@"), ("e", "€"), ("7", "{"), ("c", "ć")] {
        assert_eq!(
            super::gpui_keystroke_to_chord(
                &gpui_key(alt_gr, raw_key, Some(composed)),
                KeyPlatform::Windows
            ),
            None,
            "Windows AltGr+{raw_key} -> `{composed}` must not record as Ctrl+Alt+{raw_key}"
        );
    }
    // True Ctrl+Alt shortcut without printable AltGr character still converts for the recorder.
    assert_eq!(
        super::gpui_keystroke_to_chord(&gpui_key(alt_gr, "c", None), KeyPlatform::Windows),
        Some(ShortcutKeyChord {
            modifiers: KeyModifiers::PRIMARY_ALT,
            key: KeyCode::Char('c'),
        })
    );
}

#[test]
fn shortcut_label_for_slot_resolves_windows_bindings_overrides_and_unbound() {
    let defaults = rocx_commands::CustomKeymap::default();
    assert_eq!(
        super::shortcut_label_for_slot("edit.copy", &defaults).as_deref(),
        Some("Ctrl+C")
    );
    assert_eq!(
        super::shortcut_label_for_slot("file.open", &defaults).as_deref(),
        Some("Ctrl+O")
    );
    assert_eq!(
        super::shortcut_label_for_slot("edit.pastePlain", &defaults).as_deref(),
        Some("Ctrl+Shift+V")
    );
    assert_eq!(
        super::shortcut_label_for_slot("help.about", &defaults),
        None
    );

    let mut custom = rocx_commands::CustomKeymap::default();
    custom.overrides.insert(
        "edit.copy".to_owned(),
        rocx_commands::ShortcutOverride {
            command: "edit.copy".to_owned(),
            params_json: "{}".to_owned(),
            chord: Some(rocx_commands::ShortcutKeyChord {
                modifiers: rocx_commands::KeyModifiers::PRIMARY_SHIFT,
                key: rocx_commands::KeyCode::Char('c'),
            }),
        },
    );
    assert_eq!(
        super::shortcut_label_for_slot("edit.copy", &custom).as_deref(),
        Some("Ctrl+Shift+C")
    );
}

#[test]
fn runtime_style_shortcut_dispatch_matches_document_chord_and_preserves_altgr_safety() {
    let ctrl_shift = Modifiers {
        control: true,
        shift: true,
        ..Modifiers::default()
    };
    let dispatch = super::translate_keystroke_with_keymap_and_styles(
        &gpui_key(ctrl_shift, "k", None),
        KeyPlatform::Windows,
        false,
        &rocx_commands::CustomKeymap::default(),
        |chord, _| {
            if chord.key == rocx_commands::KeyCode::Char('k') {
                Some("CalloutStyle".to_owned())
            } else {
                None
            }
        },
    );
    match dispatch {
        KeyDispatch::Shortcut(req) => {
            assert_eq!(req.command.as_str(), "style.apply");
            assert_eq!(req.params["styleId"], "CalloutStyle");
        }
        other => panic!("expected Shortcut(style.apply), got {other:?}"),
    }

    // Windows AltGr printable input still wins over style shortcut matching.
    let alt_gr = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };
    let altgr_dispatch = super::translate_keystroke_with_keymap_and_styles(
        &gpui_key(alt_gr, "e", Some("€")),
        KeyPlatform::Windows,
        false,
        &rocx_commands::CustomKeymap::default(),
        |_, _| Some("ShouldNotFire".to_owned()),
    );
    assert_eq!(altgr_dispatch, KeyDispatch::InsertText("€".to_owned()));
}

#[test]
fn literal_space_function_keys_slot_labels_and_read_only_routing_cover_edges() {
    use rocx_commands::KeyCode;

    assert_eq!(super::gpui_key_to_keycode(" "), Some(KeyCode::Space));
    assert_eq!(super::gpui_key_to_keycode("space"), Some(KeyCode::Space));
    assert_eq!(
        super::gpui_key_to_keycode("comma"),
        Some(KeyCode::Char(','))
    );
    assert_eq!(super::gpui_key_to_keycode("page_up"), Some(KeyCode::PageUp));
    assert_eq!(
        super::gpui_key_to_keycode("page_down"),
        Some(KeyCode::PageDown)
    );
    assert_eq!(super::gpui_key_to_keycode("tab"), Some(KeyCode::Tab));
    assert_eq!(super::gpui_key_to_keycode("delete"), Some(KeyCode::Delete));
    assert_eq!(super::gpui_key_to_keycode("esc"), Some(KeyCode::Escape));
    assert_eq!(super::gpui_key_to_keycode("unknown_multi"), None);

    let fkeys = [
        ("f1", KeyCode::F1),
        ("f2", KeyCode::F2),
        ("f3", KeyCode::F3),
        ("f4", KeyCode::F4),
        ("f5", KeyCode::F5),
        ("f6", KeyCode::F6),
        ("f7", KeyCode::F7),
        ("f8", KeyCode::F8),
        ("f9", KeyCode::F9),
        ("f10", KeyCode::F10),
        ("f11", KeyCode::F11),
        ("f12", KeyCode::F12),
    ];
    for (name, expected) in fkeys {
        assert_eq!(super::gpui_key_to_keycode(name), Some(expected));
    }

    // Standalone modifier keys and Windows AltGr return None from chord capture.
    for mod_key in ["Control", "Shift", "Alt", "Meta", "CapsLock", "ScrollLock"] {
        assert!(
            super::gpui_keystroke_to_chord(
                &gpui_key(Modifiers::default(), mod_key, None),
                KeyPlatform::Windows
            )
            .is_none()
        );
    }

    // All mapped slot labels resolve cleanly without panicking.
    let defaults = rocx_commands::CustomKeymap::default();
    for slot_id in [
        "file.new",
        "file.saveAs",
        "file.print",
        "edit.find",
        "edit.replace",
        "edit.goTo",
        "app.settings",
        "insert.hyperlink",
        "insert.bookmark",
        "edit.paste",
        "comment.new",
        "paragraph.listBullet",
        "paragraph.alignLeft",
        "paragraph.alignCenter",
        "paragraph.alignRight",
        "paragraph.alignJustify",
        "paragraph.increaseIndent",
        "paragraph.decreaseIndent",
        "view.fullScreen",
        "view.ribbonCollapsed",
        "tools.spelling",
        "tools.thesaurus",
        "edit.formatPainter",
        "review.track_changes",
        "insert.pageBreak",
        "insert.equation",
    ] {
        let _ = super::shortcut_label_for_slot(slot_id, &defaults);
    }

    // Route ui.* commands including unknown ui.* and read-only dispatch filtering.
    let unknown_ui = super::route_shortcut_command(CommandRequest::new(
        CommandId::new("ui.notARealDialog").unwrap(),
        json!({}),
    ));
    assert!(matches!(unknown_ui, KeyDispatch::Shortcut(_)));
    assert!(!super::is_allowed_read_only_dispatch(&unknown_ui));
    assert!(super::is_allowed_read_only_dispatch(&KeyDispatch::Ignored));
    assert!(!super::is_allowed_read_only_dispatch(
        &KeyDispatch::InsertText("x".to_owned())
    ));
    assert!(super::is_allowed_read_only_dispatch(
        &KeyDispatch::HostDialog {
            trigger: "ui.openGoTo",
            dialog: ActiveDialog::GoTo,
        }
    ));
    assert!(super::is_allowed_read_only_dispatch(
        &KeyDispatch::HostAction {
            trigger: "ui.openFile",
            action: HostRequestedAction::OpenFile,
        }
    ));
}
