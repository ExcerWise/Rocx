use std::collections::BTreeSet;

use rocx_contracts::CommandId;
use serde_json::{Value, json};

use super::{DEFAULT_SHORTCUTS, KeyCode, KeyModifiers, KeyPlatform, lookup_shortcut};
use crate::commands::CommandRegistry;
use crate::session::{EditorSession, SessionConfig};

fn mods_ctrl() -> KeyModifiers {
    KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    }
}

fn mods_cmd() -> KeyModifiers {
    KeyModifiers {
        meta: true,
        ..KeyModifiers::default()
    }
}

fn mods_ctrl_shift() -> KeyModifiers {
    KeyModifiers {
        ctrl: true,
        shift: true,
        ..KeyModifiers::default()
    }
}

fn mods_cmd_shift() -> KeyModifiers {
    KeyModifiers {
        meta: true,
        shift: true,
        ..KeyModifiers::default()
    }
}

#[test]
fn windows_and_macos_word_shortcuts_map_to_canonical_commands() {
    let win_cases = [
        (mods_ctrl(), KeyCode::Char('b'), "text.bold", json!({})),
        (mods_ctrl(), KeyCode::Char('i'), "text.italic", json!({})),
        (mods_ctrl(), KeyCode::Char('u'), "text.underline", json!({})),
        (mods_ctrl(), KeyCode::Char('z'), "edit.undo", json!({})),
        (mods_ctrl(), KeyCode::Char('y'), "edit.redo", json!({})),
        (mods_ctrl(), KeyCode::Char('s'), "file.save", json!({})),
        (mods_ctrl(), KeyCode::Char('f'), "ui.openFind", json!({})),
        (mods_ctrl(), KeyCode::Char('h'), "ui.openReplace", json!({})),
        (mods_ctrl(), KeyCode::Char('p'), "ui.openPrint", json!({})),
        (
            mods_ctrl_shift(),
            KeyCode::Char('l'),
            "paragraph.listToggle",
            json!({"kind": "bullet"}),
        ),
    ];

    for (mods, key, expected_cmd, expected_params) in win_cases {
        let req = lookup_shortcut(KeyPlatform::Windows, mods, key)
            .unwrap_or_else(|| panic!("expected Windows shortcut for {key:?} -> {expected_cmd}"));
        assert_eq!(req.command.as_str(), expected_cmd);
        assert_eq!(req.params, expected_params);
    }

    let mac_cases = [
        (mods_cmd(), KeyCode::Char('b'), "text.bold", json!({})),
        (mods_cmd(), KeyCode::Char('i'), "text.italic", json!({})),
        (mods_cmd(), KeyCode::Char('u'), "text.underline", json!({})),
        (mods_cmd(), KeyCode::Char('z'), "edit.undo", json!({})),
        (mods_cmd_shift(), KeyCode::Char('z'), "edit.redo", json!({})),
        (mods_cmd(), KeyCode::Char('s'), "file.save", json!({})),
        (mods_cmd(), KeyCode::Char('f'), "ui.openFind", json!({})),
        (
            mods_cmd_shift(),
            KeyCode::Char('h'),
            "ui.openReplace",
            json!({}),
        ),
        (mods_cmd(), KeyCode::Char('p'), "ui.openPrint", json!({})),
        (
            mods_cmd_shift(),
            KeyCode::Char('l'),
            "paragraph.listToggle",
            json!({"kind": "bullet"}),
        ),
    ];

    for (mods, key, expected_cmd, expected_params) in mac_cases {
        let req = lookup_shortcut(KeyPlatform::MacOs, mods, key)
            .unwrap_or_else(|| panic!("expected macOS shortcut for {key:?} -> {expected_cmd}"));
        assert_eq!(req.command.as_str(), expected_cmd);
        assert_eq!(req.params, expected_params);
    }

    // Cross-platform primary modifier drift & OS-reservation guards:
    assert_eq!(
        lookup_shortcut(KeyPlatform::Windows, mods_cmd(), KeyCode::Char('b')),
        None
    );
    assert_eq!(
        lookup_shortcut(KeyPlatform::MacOs, mods_ctrl(), KeyCode::Char('b')),
        None
    );
    assert_eq!(
        lookup_shortcut(KeyPlatform::MacOs, mods_cmd(), KeyCode::Char('h')),
        None
    );
    // Normalized `primary: true` and uppercase keycaps resolve identically.
    assert_eq!(
        lookup_shortcut(
            KeyPlatform::Windows,
            KeyModifiers::PRIMARY,
            KeyCode::Char('B')
        ),
        lookup_shortcut(KeyPlatform::Windows, mods_ctrl(), KeyCode::Char('b'))
    );
    assert_eq!(
        lookup_shortcut(
            KeyPlatform::MacOs,
            KeyModifiers::PRIMARY,
            KeyCode::Char('B')
        ),
        lookup_shortcut(KeyPlatform::MacOs, mods_cmd(), KeyCode::Char('b'))
    );
}

#[test]
fn default_shortcuts_are_unique_valid_and_execute_cleanly() {
    let registry = CommandRegistry::default_builtin();
    let mut seen = BTreeSet::new();

    for binding in DEFAULT_SHORTCUTS {
        CommandId::new(binding.command).expect("valid shortcut CommandId");
        let params: Value = serde_json::from_str(binding.params_json)
            .unwrap_or_else(|e| panic!("invalid JSON for `{}`: {e}", binding.command));
        assert!(params.is_object(), "params must be JSON object");
        assert!(
            seen.insert((binding.platform, binding.modifiers, binding.key)),
            "duplicate shortcut binding ({:?}, {:?}, {:?})",
            binding.platform,
            binding.modifiers,
            binding.key
        );

        // Every shortcut outside `ui.*` host triggers must exist in CommandRegistry::default_builtin().
        if !binding.command.starts_with("ui.") {
            assert!(
                registry.contains(binding.command),
                "shortcut command `{}` missing from CommandRegistry",
                binding.command
            );
        }
    }

    // Verify navigation, alignment, spacing, and formatting shortcuts execute on a real session.
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .execute_command(crate::CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello world" }),
        ))
        .unwrap();

    let home_req =
        lookup_shortcut(KeyPlatform::Windows, KeyModifiers::NONE, KeyCode::Home).unwrap();
    session.execute_command(home_req).unwrap();
    assert_eq!(session.selection().focus().paragraph_id, p0);
    assert_eq!(session.selection().focus().utf16_offset, 0);

    let align_req = lookup_shortcut(KeyPlatform::MacOs, mods_cmd(), KeyCode::Char('e')).unwrap();
    session.execute_command(align_req).unwrap();

    let spacing_req =
        lookup_shortcut(KeyPlatform::Windows, mods_ctrl(), KeyCode::Char('2')).unwrap();
    session.execute_command(spacing_req).unwrap();

    let sub_req = lookup_shortcut(KeyPlatform::Windows, mods_ctrl(), KeyCode::Char('=')).unwrap();
    assert_eq!(sub_req.command.as_str(), "text.subscript");
    session.execute_command(sub_req).unwrap();

    let sup_req =
        lookup_shortcut(KeyPlatform::MacOs, mods_cmd_shift(), KeyCode::Char('=')).unwrap();
    assert_eq!(sup_req.command.as_str(), "text.superscript");
    session.execute_command(sup_req).unwrap();

    let tc_req =
        lookup_shortcut(KeyPlatform::Windows, mods_ctrl_shift(), KeyCode::Char('e')).unwrap();
    assert_eq!(tc_req.command.as_str(), "review.toggleTrackChanges");
    session.execute_command(tc_req).unwrap();
    assert!(session.snapshot().track_revisions);

    let ctrl_alt = KeyModifiers {
        ctrl: true,
        alt: true,
        ..KeyModifiers::default()
    };
    let comment_req = lookup_shortcut(KeyPlatform::Windows, ctrl_alt, KeyCode::Char('m')).unwrap();
    assert_eq!(comment_req.command.as_str(), "comment.create");
    let comment_out = session.execute_command(comment_req).unwrap();
    assert!(comment_out.data["commentId"].as_str().is_some());
    assert!(session.active_comment_id().is_some());
}

#[test]
fn review_shortcuts_resolve_on_windows_and_macos() {
    let ctrl_alt = KeyModifiers {
        ctrl: true,
        alt: true,
        ..KeyModifiers::default()
    };
    let cmd_alt = KeyModifiers {
        meta: true,
        alt: true,
        ..KeyModifiers::default()
    };

    let win_tc = lookup_shortcut(KeyPlatform::Windows, mods_ctrl_shift(), KeyCode::Char('e'))
        .expect("Windows Ctrl+Shift+E must resolve");
    assert_eq!(win_tc.command.as_str(), "review.toggleTrackChanges");
    assert_eq!(win_tc.params, json!({}));

    let mac_tc = lookup_shortcut(KeyPlatform::MacOs, mods_cmd_shift(), KeyCode::Char('e'))
        .expect("macOS Cmd+Shift+E must resolve");
    assert_eq!(mac_tc.command.as_str(), "review.toggleTrackChanges");
    assert_eq!(mac_tc.params, json!({}));

    let win_comment = lookup_shortcut(KeyPlatform::Windows, ctrl_alt, KeyCode::Char('m'))
        .expect("Windows Ctrl+Alt+M must resolve");
    assert_eq!(win_comment.command.as_str(), "comment.create");
    assert_eq!(win_comment.params, json!({ "text": "" }));

    let mac_comment = lookup_shortcut(KeyPlatform::MacOs, cmd_alt, KeyCode::Char('m'))
        .expect("macOS Cmd+Alt+M must resolve");
    assert_eq!(mac_comment.command.as_str(), "comment.create");
    assert_eq!(mac_comment.params, json!({ "text": "" }));

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let res = session.execute_command(mac_comment).unwrap();
    assert!(res.changed);
    assert!(session.active_comment_id().is_some());

    // Cross-platform modifier guards: Windows rejects Cmd+Shift+E, macOS rejects Ctrl+Shift+E.
    assert_eq!(
        lookup_shortcut(KeyPlatform::Windows, mods_cmd_shift(), KeyCode::Char('e')),
        None
    );
    assert_eq!(
        lookup_shortcut(KeyPlatform::MacOs, mods_ctrl_shift(), KeyCode::Char('e')),
        None
    );
}

#[test]
fn ctrl_shift_j_maps_to_toggle_full_screen() {
    let win_fs = lookup_shortcut(KeyPlatform::Windows, mods_ctrl_shift(), KeyCode::Char('j'))
        .expect("Windows Ctrl+Shift+J must map to view.toggleFullScreen");
    assert_eq!(win_fs.command.as_str(), "view.toggleFullScreen");
    assert_eq!(win_fs.params, json!({}));

    let mac_fs = lookup_shortcut(KeyPlatform::MacOs, mods_cmd_shift(), KeyCode::Char('j'))
        .expect("macOS Cmd+Shift+J must map to view.toggleFullScreen");
    assert_eq!(mac_fs.command.as_str(), "view.toggleFullScreen");
    assert_eq!(mac_fs.params, json!({}));

    assert_eq!(
        lookup_shortcut(KeyPlatform::Windows, mods_cmd_shift(), KeyCode::Char('j')),
        None
    );
    assert_eq!(
        lookup_shortcut(KeyPlatform::MacOs, mods_ctrl_shift(), KeyCode::Char('j')),
        None
    );
}

#[test]
fn ctrl_shift_o_maps_to_print_preview() {
    let win_pp = lookup_shortcut(KeyPlatform::Windows, mods_ctrl_shift(), KeyCode::Char('o'))
        .expect("Windows Ctrl+Shift+O must map to view.printPreview");
    assert_eq!(win_pp.command.as_str(), "view.printPreview");
    assert_eq!(win_pp.params, json!({}));

    let mac_pp = lookup_shortcut(KeyPlatform::MacOs, mods_cmd_shift(), KeyCode::Char('o'))
        .expect("macOS Cmd+Shift+O must map to view.printPreview");
    assert_eq!(mac_pp.command.as_str(), "view.printPreview");
    assert_eq!(mac_pp.params, json!({}));

    assert_eq!(
        lookup_shortcut(KeyPlatform::Windows, mods_cmd_shift(), KeyCode::Char('o')),
        None
    );
    assert_eq!(
        lookup_shortcut(KeyPlatform::MacOs, mods_ctrl_shift(), KeyCode::Char('o')),
        None
    );
}

#[test]
fn ctrl_g_and_ctrl_comma_map_to_goto_and_settings() {
    for platform in [KeyPlatform::Windows, KeyPlatform::MacOs] {
        let mods = if platform == KeyPlatform::Windows {
            mods_ctrl()
        } else {
            mods_cmd()
        };
        let goto = lookup_shortcut(platform, mods, KeyCode::Char('g'))
            .expect("Ctrl/Cmd+G must map to ui.openGoTo");
        assert_eq!(goto.command.as_str(), "ui.openGoTo");

        let settings = lookup_shortcut(platform, mods, KeyCode::Char(','))
            .expect("Ctrl/Cmd+, must map to ui.openSettings");
        assert_eq!(settings.command.as_str(), "ui.openSettings");
    }
}

#[test]
fn custom_keymap_overrides_unbinds_detects_conflicts_and_rejects_bare_chars() {
    use super::{
        CustomKeymap, ShortcutKeyChord, ShortcutOverride, format_chord, list_effective_shortcuts,
        lookup_shortcut_with_overrides,
    };

    let mut custom = CustomKeymap::default();
    let ctrl_alt_b = ShortcutKeyChord {
        modifiers: KeyModifiers::PRIMARY_ALT,
        key: KeyCode::Char('b'),
    };
    let ctrl_b = ShortcutKeyChord {
        modifiers: KeyModifiers::PRIMARY,
        key: KeyCode::Char('b'),
    };
    let ctrl_i = ShortcutKeyChord {
        modifiers: KeyModifiers::PRIMARY,
        key: KeyCode::Char('i'),
    };

    // Bare printable char without modifier must be rejected.
    assert!(
        CustomKeymap::validate_chord(ShortcutKeyChord {
            modifiers: KeyModifiers::NONE,
            key: KeyCode::Char('a'),
        })
        .is_err()
    );
    assert!(
        CustomKeymap::validate_chord(ShortcutKeyChord {
            modifiers: KeyModifiers::SHIFT,
            key: KeyCode::Char('a'),
        })
        .is_err()
    );
    assert!(
        CustomKeymap::validate_chord(ShortcutKeyChord {
            modifiers: KeyModifiers::NONE,
            key: KeyCode::F8,
        })
        .is_ok()
    );

    // Rebind text.bold to Ctrl+Alt+B.
    custom.overrides.insert(
        "text.bold".to_owned(),
        ShortcutOverride {
            command: "text.bold".to_owned(),
            params_json: "{}".to_owned(),
            chord: Some(ctrl_alt_b),
        },
    );
    let rebound = lookup_shortcut_with_overrides(
        KeyPlatform::Windows,
        mods_ctrl_alt(),
        KeyCode::Char('b'),
        &custom,
    )
    .expect("custom Ctrl+Alt+B must resolve to text.bold");
    assert_eq!(rebound.command.as_str(), "text.bold");
    assert_eq!(
        lookup_shortcut_with_overrides(
            KeyPlatform::Windows,
            mods_ctrl(),
            KeyCode::Char('b'),
            &custom,
        ),
        None,
        "old Ctrl+B must stop triggering text.bold once overridden"
    );

    // Conflict detection flags collision with text.italic on Ctrl+I, but not self on Ctrl+Alt+B.
    let conflict = custom
        .detect_conflict(KeyPlatform::Windows, ctrl_i, "text.bold")
        .expect("Ctrl+I must conflict with text.italic");
    assert_eq!(conflict.existing_command, "text.italic");
    assert_eq!(
        custom.detect_conflict(KeyPlatform::Windows, ctrl_alt_b, "text.bold"),
        None
    );
    assert_eq!(
        custom.detect_conflict(KeyPlatform::Windows, ctrl_b, "text.italic"),
        None,
        "freed Ctrl+B should no longer conflict"
    );

    // Explicit unbind suppresses default.
    custom.overrides.insert(
        "text.italic".to_owned(),
        ShortcutOverride {
            command: "text.italic".to_owned(),
            params_json: "{}".to_owned(),
            chord: None,
        },
    );
    assert_eq!(
        lookup_shortcut_with_overrides(
            KeyPlatform::Windows,
            mods_ctrl(),
            KeyCode::Char('i'),
            &custom,
        ),
        None
    );

    // Effective list and chord formatting.
    let entries = list_effective_shortcuts(KeyPlatform::Windows, &custom);
    let bold_entry = entries
        .iter()
        .find(|e| e.command == "text.bold")
        .expect("text.bold entry");
    assert!(bold_entry.is_customized);
    assert_eq!(bold_entry.effective_chord, Some(ctrl_alt_b));
    assert_eq!(
        format_chord(
            KeyPlatform::Windows,
            ShortcutKeyChord {
                modifiers: KeyModifiers::PRIMARY_SHIFT,
                key: KeyCode::Char('k'),
            }
        ),
        "Ctrl+Shift+K"
    );
    assert_eq!(
        format_chord(
            KeyPlatform::MacOs,
            ShortcutKeyChord {
                modifiers: KeyModifiers::PRIMARY_SHIFT,
                key: KeyCode::Char('k'),
            }
        ),
        "⌘⇧K"
    );

    // Reset all restores defaults.
    custom.reset_all();
    let restored = lookup_shortcut_with_overrides(
        KeyPlatform::Windows,
        mods_ctrl(),
        KeyCode::Char('b'),
        &custom,
    )
    .expect("Ctrl+B restored");
    assert_eq!(restored.command.as_str(), "text.bold");
}

fn mods_ctrl_alt() -> KeyModifiers {
    KeyModifiers {
        ctrl: true,
        alt: true,
        ..KeyModifiers::default()
    }
}

#[test]
fn custom_keymap_reassignment_and_sanitization_bounds() {
    use super::{
        CustomKeymap, MAX_CUSTOM_SHORTCUTS, ShortcutKeyChord, ShortcutOverride,
        list_effective_shortcuts, lookup_shortcut_with_overrides, shortcut_action_id,
    };

    let mut km = CustomKeymap::default();
    let ctrl_i = ShortcutKeyChord {
        modifiers: KeyModifiers::PRIMARY,
        key: KeyCode::Char('i'),
    };
    // Binding text.bold to Ctrl+I without reassign returns conflict without mutating.
    let conflict = km
        .bind_shortcut(KeyPlatform::Windows, "text.bold", "{}", ctrl_i, false)
        .expect("bind check")
        .expect("conflict with text.italic");
    assert_eq!(conflict.existing_action_id, "text.italic");
    assert!(km.overrides.is_empty());

    // Binding with reassign_conflicts = true unbinds text.italic and binds text.bold.
    assert_eq!(
        km.bind_shortcut(KeyPlatform::Windows, "text.bold", "{}", ctrl_i, true)
            .expect("reassign"),
        None
    );
    let hit =
        lookup_shortcut_with_overrides(KeyPlatform::Windows, mods_ctrl(), KeyCode::Char('i'), &km)
            .expect("reassigned Ctrl+I");
    assert_eq!(hit.command.as_str(), "text.bold");
    assert_eq!(
        lookup_shortcut_with_overrides(KeyPlatform::Windows, mods_ctrl(), KeyCode::Char('b'), &km),
        None
    );

    // Resetting text.bold restores Ctrl+B and frees Ctrl+I (while text.italic stays unbound until reset).
    km.reset_action("text.bold");
    assert_eq!(
        lookup_shortcut_with_overrides(KeyPlatform::Windows, mods_ctrl(), KeyCode::Char('b'), &km)
            .unwrap()
            .command
            .as_str(),
        "text.bold"
    );
    assert_eq!(
        lookup_shortcut_with_overrides(KeyPlatform::Windows, mods_ctrl(), KeyCode::Char('i'), &km),
        None
    );

    // Unbinding a non-default custom command removes it rather than keeping chord: None.
    let f11 = ShortcutKeyChord {
        modifiers: KeyModifiers::NONE,
        key: KeyCode::F11,
    };
    km.bind_shortcut(
        KeyPlatform::Windows,
        "view.zoom_fit_width",
        "{}",
        f11,
        false,
    )
    .expect("bind non-default F11");
    assert_eq!(
        lookup_shortcut_with_overrides(KeyPlatform::Windows, KeyModifiers::NONE, KeyCode::F11, &km)
            .unwrap()
            .command
            .as_str(),
        "view.zoom_fit_width"
    );
    let list_with_custom = list_effective_shortcuts(KeyPlatform::Windows, &km);
    let custom_row = list_with_custom
        .iter()
        .find(|e| e.action_id == "view.zoom_fit_width")
        .expect("view.zoom_fit_width row");
    assert!(custom_row.is_customized);
    assert_eq!(custom_row.effective_chord, Some(f11));

    km.unbind_shortcut("view.zoom_fit_width", "{}")
        .expect("unbind view.zoom_fit_width");
    assert_eq!(
        lookup_shortcut_with_overrides(KeyPlatform::Windows, KeyModifiers::NONE, KeyCode::F11, &km),
        None
    );
    assert!(!km.overrides.contains_key("view.zoom_fit_width"));

    // Parameterized action_id formatting and validation checks.
    let align_id = shortcut_action_id("paragraph.align", r#"{"align":"center"}"#);
    assert_eq!(align_id, r#"paragraph.align::{"align":"center"}"#);
    assert!(
        CustomKeymap::validate_chord(ShortcutKeyChord {
            modifiers: KeyModifiers::NONE,
            key: KeyCode::Space,
        })
        .is_err()
    );
    assert!(
        CustomKeymap::validate_chord(ShortcutKeyChord {
            modifiers: KeyModifiers::PRIMARY,
            key: KeyCode::Char('\n'),
        })
        .is_err()
    );

    // Sanitization drops malformed command, non-object JSON, bare chars, and caps at 256.
    let mut dirty = CustomKeymap::default();
    dirty.overrides.insert(
        "bad.cmd".to_owned(),
        ShortcutOverride {
            command: "bad command!".to_owned(),
            params_json: "{}".to_owned(),
            chord: Some(f11),
        },
    );
    dirty.overrides.insert(
        "bad.params".to_owned(),
        ShortcutOverride {
            command: "text.bold".to_owned(),
            params_json: "[1,2,3]".to_owned(),
            chord: Some(f11),
        },
    );
    dirty.overrides.insert(
        "bad.bare".to_owned(),
        ShortcutOverride {
            command: "text.italic".to_owned(),
            params_json: "{}".to_owned(),
            chord: Some(ShortcutKeyChord {
                modifiers: KeyModifiers::NONE,
                key: KeyCode::Char('x'),
            }),
        },
    );
    for i in 0..(MAX_CUSTOM_SHORTCUTS + 10) {
        let cmd = format!("custom.cmd{i:03}");
        dirty.overrides.insert(
            cmd.clone(),
            ShortcutOverride {
                command: cmd,
                params_json: "{}".to_owned(),
                chord: Some(ShortcutKeyChord {
                    modifiers: KeyModifiers::PRIMARY_ALT,
                    key: KeyCode::F12,
                }),
            },
        );
    }
    let clean = dirty.sanitized();
    assert!(!clean.overrides.contains_key("bad.cmd"));
    assert!(!clean.overrides.contains_key("bad.params"));
    assert!(!clean.overrides.contains_key("bad.bare"));
    assert_eq!(clean.overrides.len(), MAX_CUSTOM_SHORTCUTS);
}

#[test]
fn custom_keymap_chord_formatting_and_word_encoding() {
    use super::{ShortcutKeyChord, format_chord};
    let mac_all = ShortcutKeyChord {
        modifiers: KeyModifiers {
            primary: true,
            ctrl: true,
            shift: true,
            alt: true,
            meta: false,
        },
        key: KeyCode::PageDown,
    };
    assert_eq!(format_chord(KeyPlatform::MacOs, mac_all), "⌘⌃⌥⇧PageDown");
    assert_eq!(
        format_chord(
            KeyPlatform::Windows,
            ShortcutKeyChord {
                modifiers: KeyModifiers {
                    primary: false,
                    ctrl: true,
                    shift: false,
                    alt: true,
                    meta: true,
                },
                key: KeyCode::Space,
            }
        ),
        "Ctrl+Alt+Win+Space"
    );

    let kcm_chord = ShortcutKeyChord {
        modifiers: KeyModifiers::PRIMARY_ALT,
        key: KeyCode::Char('1'),
    };
    let encoded = super::chord_to_word_kcm(&kcm_chord, KeyPlatform::Windows).expect("kcm");
    assert_eq!(encoded, 0x0631);
    assert_eq!(super::word_kcm_to_chord(encoded), Some(kcm_chord));
    assert!(
        super::chord_to_word_kcm(
            &ShortcutKeyChord {
                modifiers: KeyModifiers::NONE,
                key: KeyCode::Char('a'),
            },
            KeyPlatform::Windows
        )
        .is_none()
    );
}
