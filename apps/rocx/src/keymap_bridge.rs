#![forbid(unsafe_code)]

//! Bridges GPUI [`Keystroke`] events to canonical `rocx-commands` shortcuts (`DM-3`/`DM-4`)
//! and desktop host UI triggers.

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::{Keystroke, ParentElement as _, Styled as _, div};
use rocx_commands::{
    CommandRequest, CustomKeymap, KeyCode, KeyModifiers, KeyPlatform, ShortcutKeyChord,
    format_chord, list_effective_shortcuts, lookup_shortcut_with_overrides, shortcut_action_id,
    slot_descriptor,
};

use crate::chrome_router::{HostRequestedAction, dialog_for_slot};
use crate::state::ActiveDialog;

/// Outcome of translating one GPUI [`Keystroke`] on the document editing canvas.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyDispatch {
    /// Insert plain or AltGr-composed Unicode text.
    InsertText(String),
    /// Execute a canonical `rocx-commands` shortcut.
    Shortcut(CommandRequest),
    /// Open a host modal dialog from a `ui.*` shortcut trigger.
    HostDialog {
        /// Original trigger identifier (`ui.openPrint`, `ui.openFind`, ...).
        trigger: &'static str,
        /// Target desktop modal dialog.
        dialog: ActiveDialog,
    },
    /// Invoke a host-level action from a `ui.*` shortcut trigger.
    HostAction {
        /// Original trigger identifier (`ui.openFile`, `ui.openSaveAs`).
        trigger: &'static str,
        /// Requested host action.
        action: HostRequestedAction,
    },
    /// Cancel active IME preedit composition on `Escape`.
    CancelIme,
    /// Ignore keystroke (let IME/platform input or higher chrome handle it).
    Ignored,
}

/// Returns the active desktop OS [`KeyPlatform`].
#[must_use]
pub const fn current_key_platform() -> KeyPlatform {
    if cfg!(target_os = "macos") {
        KeyPlatform::MacOs
    } else {
        KeyPlatform::Windows
    }
}

/// Translates `keystroke` for `platform` respecting `DM-3` Windows `AltGr` safety, `DM-4`
/// normalization (`R8`), active IME composition, user [`CustomKeymap`] overrides, and
/// document-specific style keyboard shortcuts (`word/customizations.xml`).
#[must_use]
pub fn translate_keystroke_with_keymap_and_styles<F>(
    keystroke: &Keystroke,
    platform: KeyPlatform,
    ime_active: bool,
    custom: &CustomKeymap,
    lookup_style_shortcut: F,
) -> KeyDispatch
where
    F: FnOnce(&ShortcutKeyChord, KeyPlatform) -> Option<String>,
{
    if ime_active {
        return if is_escape_key(&keystroke.key) {
            KeyDispatch::CancelIme
        } else {
            KeyDispatch::Ignored
        };
    }

    // DM-3: Windows AltGr reports Control+Alt alongside a printable composed `key_char`.
    if is_windows_alt_gr_text(keystroke, platform)
        && let Some(text) = printable_key_char(keystroke.key_char.as_deref())
    {
        return KeyDispatch::InsertText(text.to_owned());
    }

    if let Some(chord) = gpui_keystroke_to_chord(keystroke, platform)
        && let Some(style_id) = lookup_style_shortcut(&chord, platform)
        && let Ok(cmd_id) = rocx_contracts::CommandId::new("style.apply")
    {
        return KeyDispatch::Shortcut(CommandRequest::new(
            cmd_id,
            serde_json::json!({ "styleId": style_id }),
        ));
    }

    let mut mods = KeyModifiers {
        primary: false,
        ctrl: keystroke.modifiers.control,
        shift: keystroke.modifiers.shift,
        alt: keystroke.modifiers.alt,
        meta: keystroke.modifiers.platform,
    };

    if let Some(code) = gpui_key_to_keycode(&keystroke.key) {
        if code == KeyCode::Backspace && mods.shift && !mods.ctrl && !mods.alt && !mods.meta {
            mods.shift = false;
        }
        if let Some(req) = lookup_shortcut_with_overrides(platform, mods, code, custom) {
            return route_shortcut_command(req);
        }
    }

    if allows_plain_character_input(keystroke, platform)
        && let Some(text) = printable_key_char(keystroke.key_char.as_deref())
    {
        return KeyDispatch::InsertText(text.to_owned());
    }

    KeyDispatch::Ignored
}

/// Translates `keystroke` for `platform` respecting `DM-3` Windows `AltGr` safety, `DM-4`
/// normalization (`R8`), active IME composition, and user [`CustomKeymap`] overrides.
#[must_use]
pub fn translate_keystroke_with_keymap(
    keystroke: &Keystroke,
    platform: KeyPlatform,
    ime_active: bool,
    custom: &CustomKeymap,
) -> KeyDispatch {
    translate_keystroke_with_keymap_and_styles(keystroke, platform, ime_active, custom, |_, _| None)
}

/// Translates `keystroke` for `platform` using the built-in default shortcuts.
#[must_use]
pub fn translate_keystroke(
    keystroke: &Keystroke,
    platform: KeyPlatform,
    ime_active: bool,
) -> KeyDispatch {
    translate_keystroke_with_keymap(keystroke, platform, ime_active, &CustomKeymap::default())
}

/// Converts a GPUI [`Keystroke`] into a normalized [`ShortcutKeyChord`] for shortcut recording,
/// returning `None` for standalone modifier keys.
#[must_use]
pub(crate) fn gpui_keystroke_to_chord(
    keystroke: &Keystroke,
    platform: KeyPlatform,
) -> Option<ShortcutKeyChord> {
    if is_windows_alt_gr_text(keystroke, platform) {
        return None;
    }
    let lower = keystroke.key.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "control"
            | "ctrl"
            | "shift"
            | "alt"
            | "option"
            | "meta"
            | "platform"
            | "super"
            | "command"
            | "cmd"
            | "win"
            | "capslock"
            | "numlock"
            | "scrolllock"
    ) {
        return None;
    }
    let key = gpui_key_to_keycode(&keystroke.key)?;
    let modifiers = KeyModifiers {
        primary: false,
        ctrl: keystroke.modifiers.control,
        shift: keystroke.modifiers.shift,
        alt: keystroke.modifiers.alt,
        meta: keystroke.modifiers.platform,
    }
    .normalized(platform);
    Some(ShortcutKeyChord { modifiers, key }.normalized(platform))
}

/// Returns `true` when `dispatch` is permitted on a read-only viewer canvas (`ReadMode` / `PrintPreview`).
#[must_use]
pub fn is_allowed_read_only_dispatch(dispatch: &KeyDispatch) -> bool {
    match dispatch {
        KeyDispatch::CancelIme | KeyDispatch::Ignored => true,
        KeyDispatch::InsertText(_) => false,
        KeyDispatch::HostDialog { dialog, .. } => {
            matches!(
                dialog,
                ActiveDialog::FindReplace { replace: false }
                    | ActiveDialog::Print
                    | ActiveDialog::Settings
                    | ActiveDialog::DocumentProperties
                    | ActiveDialog::GoTo
            )
        }
        KeyDispatch::HostAction { action, .. } => {
            matches!(
                action,
                HostRequestedAction::OpenFile | HostRequestedAction::SaveAs
            )
        }
        KeyDispatch::Shortcut(req) => matches!(
            req.command.as_str(),
            "edit.copy"
                | "edit.selectAll"
                | "edit.moveCaret"
                | "view.printPreview"
                | "view.setPrintPreviewGrid"
                | "view.toggleFullScreen"
                | "view.zoom_in"
                | "view.zoom_out"
                | "view.set_zoom"
        ),
    }
}

pub(crate) fn is_escape_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    lower == "escape" || lower == "esc"
}

pub(crate) fn is_windows_alt_gr_text(keystroke: &Keystroke, platform: KeyPlatform) -> bool {
    platform == KeyPlatform::Windows
        && keystroke.modifiers.control
        && keystroke.modifiers.alt
        && !keystroke.modifiers.platform
        && printable_key_char(keystroke.key_char.as_deref()).is_some()
}

fn allows_plain_character_input(keystroke: &Keystroke, platform: KeyPlatform) -> bool {
    match platform {
        KeyPlatform::Windows => {
            !keystroke.modifiers.control
                && !keystroke.modifiers.alt
                && !keystroke.modifiers.platform
        }
        KeyPlatform::MacOs => !keystroke.modifiers.control && !keystroke.modifiers.platform,
    }
}

fn printable_key_char(raw: Option<&str>) -> Option<&str> {
    let text = raw?;
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    Some(text)
}

fn gpui_key_to_keycode(key: &str) -> Option<KeyCode> {
    let trimmed = key.trim();
    if trimmed == " " {
        return Some(KeyCode::Space);
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(special) = match_named_key(&lower) {
        return Some(special);
    }
    if let Some(fkey) = match_function_key(&lower) {
        return Some(fkey);
    }
    let mut chars = lower.chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) if !ch.is_control() => Some(KeyCode::Char(ch)),
        _ => None,
    }
}

fn match_named_key(lower: &str) -> Option<KeyCode> {
    Some(match lower {
        "+" | "add" | "kp_add" => KeyCode::Char('+'),
        "-" | "subtract" | "kp_subtract" => KeyCode::Char('-'),
        "=" => KeyCode::Char('='),
        "," | "comma" => KeyCode::Char(','),
        "pageup" | "page_up" => KeyCode::PageUp,
        "pagedown" | "page_down" => KeyCode::PageDown,
        "arrowleft" | "left" => KeyCode::ArrowLeft,
        "arrowright" | "right" => KeyCode::ArrowRight,
        "arrowup" | "up" => KeyCode::ArrowUp,
        "arrowdown" | "down" => KeyCode::ArrowDown,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "enter" | "return" => KeyCode::Enter,
        "tab" => KeyCode::Tab,
        "backspace" => KeyCode::Backspace,
        "delete" => KeyCode::Delete,
        "escape" | "esc" => KeyCode::Escape,
        "space" => KeyCode::Space,
        _ => return None,
    })
}

fn match_function_key(lower: &str) -> Option<KeyCode> {
    Some(match lower {
        "f1" => KeyCode::F1,
        "f2" => KeyCode::F2,
        "f3" => KeyCode::F3,
        "f4" => KeyCode::F4,
        "f5" => KeyCode::F5,
        "f6" => KeyCode::F6,
        "f7" => KeyCode::F7,
        "f8" => KeyCode::F8,
        "f9" => KeyCode::F9,
        "f10" => KeyCode::F10,
        "f11" => KeyCode::F11,
        "f12" => KeyCode::F12,
        _ => return None,
    })
}

fn shortcut_lookup_action_for_slot(slot_id: &str) -> Option<String> {
    let mapped = match slot_id {
        "file.new" => ("file.newBlank", "{}"),
        "file.open" => ("ui.openFile", "{}"),
        "file.saveAs" => ("ui.openSaveAs", "{}"),
        "file.print" => ("ui.openPrint", "{}"),
        "edit.find" => ("ui.openFind", "{}"),
        "edit.replace" => ("ui.openReplace", "{}"),
        "edit.goTo" => ("ui.openGoTo", "{}"),
        "app.settings" => ("ui.openSettings", "{}"),
        "insert.hyperlink" => ("ui.openHyperlink", "{}"),
        "insert.bookmark" => ("ui.openBookmark", "{}"),
        "edit.paste" => ("edit.paste", r#"{"mode":"keepSourceFormatting"}"#),
        "edit.pastePlain" => ("edit.paste", r#"{"mode":"keepTextOnly"}"#),
        "comment.new" => ("comment.create", r#"{"text":""}"#),
        "paragraph.listBullet" => ("paragraph.listToggle", r#"{"kind":"bullet"}"#),
        "paragraph.alignLeft" => ("paragraph.align", r#"{"align":"left"}"#),
        "paragraph.alignCenter" => ("paragraph.align", r#"{"align":"center"}"#),
        "paragraph.alignRight" => ("paragraph.align", r#"{"align":"right"}"#),
        "paragraph.alignJustify" => ("paragraph.align", r#"{"align":"both"}"#),
        "paragraph.increaseIndent" => ("paragraph.indent", r#"{"deltaTwips":720}"#),
        "paragraph.decreaseIndent" => ("paragraph.indent", r#"{"deltaTwips":-720}"#),
        "view.fullScreen" => ("view.toggleFullScreen", "{}"),
        "view.ribbonCollapsed" => ("view.toggleRibbonCollapsed", "{}"),
        "tools.spelling" => ("proof.checkDocument", "{}"),
        "tools.thesaurus" => ("proof.thesaurusLookup", "{}"),
        "edit.formatPainter" => ("edit.formatPainterToggle", "{}"),
        "review.track_changes" => ("review.toggleTrackChanges", "{}"),
        "insert.pageBreak" => ("edit.insertPageBreak", "{}"),
        "insert.equation" | "equation.edit" => ("insert.equation", "{}"),
        _ => return None,
    };
    Some(shortcut_action_id(mapped.0, mapped.1))
}

/// Returns the formatted keyboard shortcut label (e.g. `"Ctrl+C"`) for `slot_id` on the
/// current OS platform honoring `custom`, or `None` when unassigned.
#[must_use]
pub(crate) fn shortcut_label_for_slot(slot_id: &str, custom: &CustomKeymap) -> Option<String> {
    let platform = current_key_platform();
    let entries = list_effective_shortcuts(platform, custom);
    let find_action = |action_id: &str| {
        entries
            .iter()
            .find(|e| e.action_id == action_id)
            .and_then(|e| e.effective_chord)
            .map(|c| format_chord(platform, c))
    };
    if let Some(mapped_id) = shortcut_lookup_action_for_slot(slot_id)
        && let Some(lbl) = find_action(&mapped_id)
    {
        return Some(lbl);
    }
    if let Some(lbl) = find_action(slot_id) {
        return Some(lbl);
    }
    slot_descriptor(slot_id)
        .and_then(|d| d.command)
        .and_then(find_action)
}

/// Builds a [`PopupMenuItem`] with `label` on the leading side and optional muted right-aligned `shortcut`.
pub(crate) fn popup_menu_item_with_shortcut(
    label: String,
    shortcut: Option<String>,
) -> PopupMenuItem {
    let Some(sc) = shortcut.filter(|s| !s.is_empty()) else {
        return PopupMenuItem::new(label);
    };
    PopupMenuItem::element(move |_, cx| {
        h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .w_full()
            .min_w_0()
            .gap_6()
            .items_center()
            .justify_between()
            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(sc.clone()),
            )
    })
}

fn route_shortcut_command(req: CommandRequest) -> KeyDispatch {
    match req.command.as_str() {
        "ui.openFile" => KeyDispatch::HostAction {
            trigger: "ui.openFile",
            action: HostRequestedAction::OpenFile,
        },
        "ui.openSaveAs" => KeyDispatch::HostAction {
            trigger: "ui.openSaveAs",
            action: HostRequestedAction::SaveAs,
        },
        "ui.openPrint" => KeyDispatch::HostDialog {
            trigger: "ui.openPrint",
            dialog: ActiveDialog::Print,
        },
        "ui.openFind" => KeyDispatch::HostDialog {
            trigger: "ui.openFind",
            dialog: ActiveDialog::FindReplace { replace: false },
        },
        "ui.openReplace" => KeyDispatch::HostDialog {
            trigger: "ui.openReplace",
            dialog: ActiveDialog::FindReplace { replace: true },
        },
        "ui.openHyperlink" => KeyDispatch::HostDialog {
            trigger: "ui.openHyperlink",
            dialog: ActiveDialog::Hyperlink,
        },
        "ui.openBookmark" => KeyDispatch::HostDialog {
            trigger: "ui.openBookmark",
            dialog: ActiveDialog::Bookmark,
        },
        "ui.openGoTo" => KeyDispatch::HostDialog {
            trigger: "ui.openGoTo",
            dialog: ActiveDialog::GoTo,
        },
        "ui.openSettings" => KeyDispatch::HostDialog {
            trigger: "ui.openSettings",
            dialog: ActiveDialog::Settings,
        },
        other if other.starts_with("ui.") => {
            if let Some(dialog) = dialog_for_slot(other) {
                KeyDispatch::HostDialog {
                    trigger: "ui.dialog",
                    dialog,
                }
            } else {
                KeyDispatch::Shortcut(req)
            }
        }
        _ => KeyDispatch::Shortcut(req),
    }
}

#[cfg(test)]
mod tests;
