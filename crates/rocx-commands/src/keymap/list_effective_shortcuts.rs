use super::{
    BTreeMap, CommandId, CommandRequest, CustomKeymap, DEFAULT_SHORTCUTS, EffectiveShortcutEntry,
    KeyCode, KeyModifiers, KeyPlatform, MAX_COMMAND_PARAMS_DEPTH, ShortcutBinding,
    ShortcutKeyChord, ShortcutOverride, Value, validate_json_depth,
};

pub(super) const fn bind(
    platform: Option<KeyPlatform>,
    modifiers: KeyModifiers,
    key: KeyCode,
    command: &'static str,
    params_json: &'static str,
) -> ShortcutBinding {
    ShortcutBinding {
        platform,
        modifiers,
        key,
        command,
        params_json,
    }
}

pub(super) fn find_matching_binding(
    platform: KeyPlatform,
    norm_mods: KeyModifiers,
    norm_key: KeyCode,
) -> Option<&'static ShortcutBinding> {
    if let Some(binding) = DEFAULT_SHORTCUTS.iter().find(|b| {
        b.platform == Some(platform) && b.modifiers == norm_mods && b.key.normalized() == norm_key
    }) {
        return Some(binding);
    }
    DEFAULT_SHORTCUTS.iter().find(|b| {
        b.platform.is_none() && b.modifiers == norm_mods && b.key.normalized() == norm_key
    })
}

pub(super) fn default_empty_params_json() -> String {
    "{}".to_owned()
}

pub(super) fn word_vk_from_key(key: KeyCode) -> Option<u8> {
    match key.normalized() {
        KeyCode::Char(c @ 'a'..='z') => Some(c.to_ascii_uppercase() as u8),
        KeyCode::Char(c @ '0'..='9') => Some(c as u8),
        KeyCode::F1 => Some(0x70),
        KeyCode::F2 => Some(0x71),
        KeyCode::F3 => Some(0x72),
        KeyCode::F4 => Some(0x73),
        KeyCode::F5 => Some(0x74),
        KeyCode::F6 => Some(0x75),
        KeyCode::F7 => Some(0x76),
        KeyCode::F8 => Some(0x77),
        KeyCode::F9 => Some(0x78),
        KeyCode::F10 => Some(0x79),
        KeyCode::F11 => Some(0x7A),
        KeyCode::F12 => Some(0x7B),
        KeyCode::Backspace => Some(0x08),
        KeyCode::Tab => Some(0x09),
        KeyCode::Enter => Some(0x0D),
        KeyCode::Space => Some(0x20),
        KeyCode::PageUp => Some(0x21),
        KeyCode::PageDown => Some(0x22),
        KeyCode::End => Some(0x23),
        KeyCode::Home => Some(0x24),
        KeyCode::ArrowLeft => Some(0x25),
        KeyCode::ArrowUp => Some(0x26),
        KeyCode::ArrowRight => Some(0x27),
        KeyCode::ArrowDown => Some(0x28),
        KeyCode::Delete => Some(0x2E),
        KeyCode::Char(';') => Some(0xBA),
        KeyCode::Char('=') => Some(0xBB),
        KeyCode::Char(',') => Some(0xBC),
        KeyCode::Char('-') => Some(0xBD),
        KeyCode::Char('.') => Some(0xBE),
        KeyCode::Char('/') => Some(0xBF),
        KeyCode::Char('`') => Some(0xC0),
        KeyCode::Char('[') => Some(0xDB),
        KeyCode::Char('\\') => Some(0xDC),
        KeyCode::Char(']') => Some(0xDD),
        KeyCode::Char('\'') => Some(0xDE),
        _ => None,
    }
}

pub(super) fn key_from_word_vk(vk: u8) -> Option<KeyCode> {
    match vk {
        b'A'..=b'Z' => Some(KeyCode::Char((vk as char).to_ascii_lowercase())),
        b'0'..=b'9' => Some(KeyCode::Char(vk as char)),
        0x70 => Some(KeyCode::F1),
        0x71 => Some(KeyCode::F2),
        0x72 => Some(KeyCode::F3),
        0x73 => Some(KeyCode::F4),
        0x74 => Some(KeyCode::F5),
        0x75 => Some(KeyCode::F6),
        0x76 => Some(KeyCode::F7),
        0x77 => Some(KeyCode::F8),
        0x78 => Some(KeyCode::F9),
        0x79 => Some(KeyCode::F10),
        0x7A => Some(KeyCode::F11),
        0x7B => Some(KeyCode::F12),
        0x08 => Some(KeyCode::Backspace),
        0x09 => Some(KeyCode::Tab),
        0x0D => Some(KeyCode::Enter),
        0x20 => Some(KeyCode::Space),
        0x21 => Some(KeyCode::PageUp),
        0x22 => Some(KeyCode::PageDown),
        0x23 => Some(KeyCode::End),
        0x24 => Some(KeyCode::Home),
        0x25 => Some(KeyCode::ArrowLeft),
        0x26 => Some(KeyCode::ArrowUp),
        0x27 => Some(KeyCode::ArrowRight),
        0x28 => Some(KeyCode::ArrowDown),
        0x2E => Some(KeyCode::Delete),
        0xBA => Some(KeyCode::Char(';')),
        0xBB => Some(KeyCode::Char('=')),
        0xBC => Some(KeyCode::Char(',')),
        0xBD => Some(KeyCode::Char('-')),
        0xBE => Some(KeyCode::Char('.')),
        0xBF => Some(KeyCode::Char('/')),
        0xC0 => Some(KeyCode::Char('`')),
        0xDB => Some(KeyCode::Char('[')),
        0xDC => Some(KeyCode::Char('\\')),
        0xDD => Some(KeyCode::Char(']')),
        0xDE => Some(KeyCode::Char('\'')),
        _ => None,
    }
}

/// Converts a [`ShortcutKeyChord`] into a Word `[MS-OE376]` `kcmPrimary` code, if representable.
#[must_use]
pub fn chord_to_word_kcm(chord: &ShortcutKeyChord, platform: KeyPlatform) -> Option<u16> {
    if CustomKeymap::validate_chord(*chord).is_err() {
        return None;
    }
    let norm = chord.modifiers.normalized(platform);
    if norm.meta {
        return None;
    }
    let mut mod_hi: u16 = 0;
    if norm.shift {
        mod_hi |= 0x01;
    }
    if norm.primary || norm.ctrl {
        mod_hi |= 0x02;
    }
    if norm.alt {
        mod_hi |= 0x04;
    }
    let vk = word_vk_from_key(chord.key)?;
    Some((mod_hi << 8) | u16::from(vk))
}

/// Converts a Word `[MS-OE376]` `kcmPrimary` code back into a [`ShortcutKeyChord`].
#[must_use]
pub fn word_kcm_to_chord(kcm_primary: u16) -> Option<ShortcutKeyChord> {
    let mod_hi = kcm_primary >> 8;
    let vk = (kcm_primary & 0x00FF) as u8;
    let key = key_from_word_vk(vk)?;
    let modifiers = KeyModifiers {
        primary: (mod_hi & 0x02) != 0,
        ctrl: false,
        shift: (mod_hi & 0x01) != 0,
        alt: (mod_hi & 0x04) != 0,
        meta: false,
    };
    let chord = ShortcutKeyChord { modifiers, key };
    CustomKeymap::validate_chord(chord).ok()?;
    Some(chord)
}

/// Computes the canonical stable action identifier for `(command, params_json)`.
#[must_use]
pub fn shortcut_action_id(command: &str, params_json: &str) -> String {
    let trimmed_cmd = command.trim();
    let compact = canonical_params_json(params_json).unwrap_or_else(|| "{}".to_owned());
    if compact == "{}" {
        trimmed_cmd.to_owned()
    } else {
        format!("{trimmed_cmd}::{compact}")
    }
}

pub(super) fn canonical_params_json(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some("{}".to_owned());
    }
    let val: Value = serde_json::from_str(trimmed).ok()?;
    if !val.is_object() {
        return None;
    }
    validate_json_depth(&val, MAX_COMMAND_PARAMS_DEPTH).ok()?;
    serde_json::to_string(&val).ok()
}

pub(super) fn sanitize_override_entry(ov: &ShortcutOverride) -> Option<(String, ShortcutOverride)> {
    let cmd = CommandId::new(ov.command.trim()).ok()?;
    let compact_params = canonical_params_json(&ov.params_json)?;
    if let Some(chord) = ov.chord {
        CustomKeymap::validate_chord(chord).ok()?;
    }
    let action_id = shortcut_action_id(cmd.as_str(), &compact_params);
    let clean_chord = ov.chord.map(|c| ShortcutKeyChord {
        modifiers: c.modifiers,
        key: c.key.normalized(),
    });
    Some((
        action_id,
        ShortcutOverride {
            command: cmd.as_str().to_owned(),
            params_json: compact_params,
            chord: clean_chord,
        },
    ))
}

pub(super) fn is_default_action(action_id: &str) -> bool {
    DEFAULT_SHORTCUTS
        .iter()
        .any(|b| shortcut_action_id(b.command, b.params_json) == action_id)
}

/// Resolves `(platform, modifiers, key)` against `custom` overrides first, then `DEFAULT_SHORTCUTS`.
#[must_use]
pub fn lookup_shortcut_with_overrides(
    platform: KeyPlatform,
    modifiers: KeyModifiers,
    key: KeyCode,
    custom: &CustomKeymap,
) -> Option<CommandRequest> {
    let norm_mods = modifiers.normalized(platform);
    let norm_key = key.normalized();

    for ov in custom.overrides.values() {
        let Some((_, clean)) = sanitize_override_entry(ov) else {
            continue;
        };
        if let Some(ov_chord) = clean.chord {
            let norm_ov = ov_chord.normalized(platform);
            if norm_ov.modifiers == norm_mods && norm_ov.key == norm_key {
                let cmd = CommandId::new(&clean.command).ok()?;
                let params: Value = serde_json::from_str(&clean.params_json).ok()?;
                return Some(CommandRequest::new(cmd, params));
            }
        }
    }

    let binding = find_matching_binding(platform, norm_mods, norm_key)?;
    let action_id = shortcut_action_id(binding.command, binding.params_json);
    if custom
        .find_valid_override_for(&action_id, binding.command, binding.params_json)
        .is_some()
    {
        return None;
    }
    let cmd = CommandId::new(binding.command).ok()?;
    let params: Value = serde_json::from_str(binding.params_json).ok()?;
    Some(CommandRequest::new(cmd, params))
}

/// Resolves `(platform, modifiers, key)` to a canonical [`CommandRequest`] without OS-specific drift.
#[must_use]
pub fn lookup_shortcut(
    platform: KeyPlatform,
    modifiers: KeyModifiers,
    key: KeyCode,
) -> Option<CommandRequest> {
    lookup_shortcut_with_overrides(platform, modifiers, key, &CustomKeymap::default())
}

pub(super) fn keycode_label(key: KeyCode) -> String {
    match key.normalized() {
        KeyCode::Char(c) => c.to_ascii_uppercase().to_string(),
        KeyCode::Enter => "Enter".to_owned(),
        KeyCode::Tab => "Tab".to_owned(),
        KeyCode::Backspace => "Backspace".to_owned(),
        KeyCode::Delete => "Delete".to_owned(),
        KeyCode::Escape => "Esc".to_owned(),
        KeyCode::Space => "Space".to_owned(),
        KeyCode::Home => "Home".to_owned(),
        KeyCode::End => "End".to_owned(),
        KeyCode::PageUp => "PageUp".to_owned(),
        KeyCode::PageDown => "PageDown".to_owned(),
        KeyCode::ArrowLeft => "Left".to_owned(),
        KeyCode::ArrowRight => "Right".to_owned(),
        KeyCode::ArrowUp => "Up".to_owned(),
        KeyCode::ArrowDown => "Down".to_owned(),
        KeyCode::F1 => "F1".to_owned(),
        KeyCode::F2 => "F2".to_owned(),
        KeyCode::F3 => "F3".to_owned(),
        KeyCode::F4 => "F4".to_owned(),
        KeyCode::F5 => "F5".to_owned(),
        KeyCode::F6 => "F6".to_owned(),
        KeyCode::F7 => "F7".to_owned(),
        KeyCode::F8 => "F8".to_owned(),
        KeyCode::F9 => "F9".to_owned(),
        KeyCode::F10 => "F10".to_owned(),
        KeyCode::F11 => "F11".to_owned(),
        KeyCode::F12 => "F12".to_owned(),
    }
}

/// Formats `chord` for display on `platform` (e.g. `"Ctrl+Shift+K"` on Windows, `"⌘⇧K"` on macOS).
#[must_use]
pub fn format_chord(platform: KeyPlatform, chord: ShortcutKeyChord) -> String {
    let mods = chord.modifiers.normalized(platform);
    let key_str = keycode_label(chord.key);
    match platform {
        KeyPlatform::Windows => {
            let mut parts: Vec<String> = Vec::with_capacity(5);
            if mods.primary || mods.ctrl {
                parts.push("Ctrl".to_owned());
            }
            if mods.alt {
                parts.push("Alt".to_owned());
            }
            if mods.shift {
                parts.push("Shift".to_owned());
            }
            if mods.meta {
                parts.push("Win".to_owned());
            }
            parts.push(key_str);
            parts.join("+")
        }
        KeyPlatform::MacOs => {
            let mut out = String::new();
            if mods.primary || mods.meta {
                out.push('⌘');
            }
            if mods.ctrl {
                out.push('⌃');
            }
            if mods.alt {
                out.push('⌥');
            }
            if mods.shift {
                out.push('⇧');
            }
            out.push_str(&key_str);
            out
        }
    }
}

/// Lists all effective shortcuts for `platform`, merging `DEFAULT_SHORTCUTS` and `custom`.
#[must_use]
pub fn list_effective_shortcuts(
    platform: KeyPlatform,
    custom: &CustomKeymap,
) -> Vec<EffectiveShortcutEntry> {
    let mut entries: Vec<EffectiveShortcutEntry> = Vec::new();
    let mut index_by_action: BTreeMap<String, usize> = BTreeMap::new();

    for binding in DEFAULT_SHORTCUTS {
        if binding.platform.is_some_and(|p| p != platform) {
            continue;
        }
        let action_id = shortcut_action_id(binding.command, binding.params_json);
        let default_chord = ShortcutKeyChord {
            modifiers: binding.modifiers,
            key: binding.key,
        };
        if let Some(&idx) = index_by_action.get(&action_id) {
            if binding.platform == Some(platform) {
                entries[idx].default_chord = Some(default_chord);
                if !entries[idx].is_customized {
                    entries[idx].effective_chord = Some(default_chord);
                }
            }
            continue;
        }
        let params_json =
            canonical_params_json(binding.params_json).unwrap_or_else(|| "{}".to_owned());
        let override_hit =
            custom.find_valid_override_for(&action_id, binding.command, &params_json);
        let (effective_chord, is_customized) = match override_hit {
            Some((_, ov)) => (ov.chord, true),
            None => (Some(default_chord), false),
        };
        let idx = entries.len();
        index_by_action.insert(action_id.clone(), idx);
        entries.push(EffectiveShortcutEntry {
            action_id,
            command: binding.command.to_owned(),
            params_json,
            default_chord: Some(default_chord),
            effective_chord,
            is_customized,
        });
    }

    for ov in custom.overrides.values() {
        let Some((action_id, clean)) = sanitize_override_entry(ov) else {
            continue;
        };
        if index_by_action.contains_key(&action_id) {
            continue;
        }
        index_by_action.insert(action_id.clone(), entries.len());
        entries.push(EffectiveShortcutEntry {
            action_id,
            command: clean.command,
            params_json: clean.params_json,
            default_chord: None,
            effective_chord: clean.chord,
            is_customized: true,
        });
    }

    entries
}
