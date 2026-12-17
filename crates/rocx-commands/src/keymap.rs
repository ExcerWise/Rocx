//! Platform-normalized Microsoft Word keyboard shortcut bindings.

use std::collections::BTreeMap;

use rocx_contracts::CommandId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::commands::{CommandRequest, validate_json_depth};
use crate::limits::MAX_COMMAND_PARAMS_DEPTH;

/// Hard bound on persisted user-customizable shortcut overrides.
pub const MAX_CUSTOM_SHORTCUTS: usize = 256;

/// Target desktop operating system family for modifier normalization.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum KeyPlatform {
    /// Windows (`primary` maps to `Ctrl` without `Meta`).
    Windows,
    /// macOS (`primary` maps to `Cmd`/`Meta`).
    MacOs,
}

/// Keyboard modifier chord passed to [`lookup_shortcut`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct KeyModifiers {
    /// Cross-platform primary accelerator (`Ctrl` on Windows, `Cmd` on macOS).
    pub primary: bool,
    /// Physical `Control` key.
    pub ctrl: bool,
    /// `Shift` key.
    pub shift: bool,
    /// `Alt` / `Option` key.
    pub alt: bool,
    /// `Meta` / `Command` / `Win` key.
    pub meta: bool,
}

impl KeyModifiers {
    /// No modifiers held.
    pub const NONE: Self = Self {
        primary: false,
        ctrl: false,
        shift: false,
        alt: false,
        meta: false,
    };
    /// Primary platform accelerator (`Ctrl` on Windows, `Cmd` on macOS).
    pub const PRIMARY: Self = Self {
        primary: true,
        ctrl: false,
        shift: false,
        alt: false,
        meta: false,
    };
    /// Primary platform accelerator + `Shift`.
    pub const PRIMARY_SHIFT: Self = Self {
        primary: true,
        ctrl: false,
        shift: true,
        alt: false,
        meta: false,
    };
    /// Primary platform accelerator + `Alt` / `Option`.
    pub const PRIMARY_ALT: Self = Self {
        primary: true,
        ctrl: false,
        shift: false,
        alt: true,
        meta: false,
    };
    /// `Shift` only.
    pub const SHIFT: Self = Self {
        primary: false,
        ctrl: false,
        shift: true,
        alt: false,
        meta: false,
    };
    /// `Alt` / `Option` only.
    pub const ALT: Self = Self {
        primary: false,
        ctrl: false,
        shift: false,
        alt: true,
        meta: false,
    };
    /// `Alt` / `Option` + `Shift`.
    pub const ALT_SHIFT: Self = Self {
        primary: false,
        ctrl: false,
        shift: true,
        alt: true,
        meta: false,
    };

    /// Normalizes physical `ctrl`/`meta` bits into `primary` according to `platform`.
    #[must_use]
    pub const fn normalized(self, platform: KeyPlatform) -> Self {
        match platform {
            KeyPlatform::Windows => Self {
                primary: self.primary || self.ctrl,
                ctrl: false,
                shift: self.shift,
                alt: self.alt,
                meta: self.meta,
            },
            KeyPlatform::MacOs => Self {
                primary: self.primary || self.meta,
                ctrl: self.ctrl,
                shift: self.shift,
                alt: self.alt,
                meta: false,
            },
        }
    }
}

/// Physical or logical key code matched by [`lookup_shortcut`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum KeyCode {
    /// Printable keycap character (letters normalized ASCII lowercase).
    Char(char),
    /// Return / Enter key.
    Enter,
    /// Tab key.
    Tab,
    /// Backspace key.
    Backspace,
    /// Forward Delete key.
    Delete,
    /// Escape key.
    Escape,
    /// Space bar.
    Space,
    /// Home navigation key.
    Home,
    /// End navigation key.
    End,
    /// PageUp navigation key.
    PageUp,
    /// PageDown navigation key.
    PageDown,
    /// Left arrow key.
    ArrowLeft,
    /// Right arrow key.
    ArrowRight,
    /// Up arrow key.
    ArrowUp,
    /// Down arrow key.
    ArrowDown,
    /// Function key `F1`.
    F1,
    /// Function key `F2`.
    F2,
    /// Function key `F3`.
    F3,
    /// Function key `F4`.
    F4,
    /// Function key `F5`.
    F5,
    /// Function key `F6`.
    F6,
    /// Function key `F7`.
    F7,
    /// Function key `F8`.
    F8,
    /// Function key `F9`.
    F9,
    /// Function key `F10`.
    F10,
    /// Function key `F11`.
    F11,
    /// Function key `F12`.
    F12,
}

impl KeyCode {
    const fn normalized(self) -> Self {
        match self {
            Self::Char(c) => Self::Char(c.to_ascii_lowercase()),
            other => other,
        }
    }
}

/// One static keyboard shortcut entry mapping `(platform, modifiers, key)` to a [`CommandRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ShortcutBinding {
    /// Target OS override (`None` applies to both Windows and macOS).
    pub platform: Option<KeyPlatform>,
    /// Required normalized modifier chord.
    pub modifiers: KeyModifiers,
    /// Required key code.
    pub key: KeyCode,
    /// Target canonical command or host UI trigger identifier.
    pub command: &'static str,
    /// Static JSON parameters template serialized into [`CommandRequest::params`].
    pub params_json: &'static str,
}

const fn bind(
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

/// Default Word keyboard shortcut table shared across Modern Ribbon and Classic Menus.
pub const DEFAULT_SHORTCUTS: &[ShortcutBinding] = &[
    // File & host dialog triggers
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('n'),
        "file.newBlank",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('o'),
        "ui.openFile",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('s'),
        "file.save",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::Char('s'),
        "ui.openSaveAs",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('p'),
        "ui.openPrint",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('f'),
        "ui.openFind",
        "{}",
    ),
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::PRIMARY,
        KeyCode::Char('h'),
        "ui.openReplace",
        "{}",
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::Char('h'),
        "ui.openReplace",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('k'),
        "ui.openHyperlink",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::F5,
        "ui.openBookmark",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('g'),
        "ui.openGoTo",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char(','),
        "ui.openSettings",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::F7,
        "proof.checkDocument",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::F7,
        "proof.thesaurusLookup",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::F1,
        "view.toggleRibbonCollapsed",
        "{}",
    ),
    // Undo / Redo (Ctrl+Y on Windows, Cmd+Shift+Z on macOS)
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('z'),
        "edit.undo",
        "{}",
    ),
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::PRIMARY,
        KeyCode::Char('y'),
        "edit.redo",
        "{}",
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::Char('z'),
        "edit.redo",
        "{}",
    ),
    // Clipboard & Format Painter
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('x'),
        "edit.cut",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('c'),
        "edit.copy",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('v'),
        "edit.paste",
        r#"{"mode":"keepSourceFormatting"}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::Char('v'),
        "edit.paste",
        r#"{"mode":"keepTextOnly"}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_ALT,
        KeyCode::Char('c'),
        "edit.formatPainterToggle",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_ALT,
        KeyCode::Char('v'),
        "edit.formatPainterApply",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('a'),
        "edit.selectAll",
        "{}",
    ),
    // Run formatting
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('b'),
        "text.bold",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('i'),
        "text.italic",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('u'),
        "text.underline",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Space,
        "text.clearFormatting",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('='),
        "text.subscript",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::Char('='),
        "text.superscript",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::Char('+'),
        "text.superscript",
        "{}",
    ),
    // Equations & Forms
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::ALT,
        KeyCode::Char('='),
        "insert.equation",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::F6,
        "form.nextField",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::SHIFT,
        KeyCode::F6,
        "form.prevField",
        "{}",
    ),
    // Paragraph alignment, spacing, indent, and lists
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('l'),
        "paragraph.align",
        r#"{"align":"left"}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('e'),
        "paragraph.align",
        r#"{"align":"center"}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('r'),
        "paragraph.align",
        r#"{"align":"right"}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('j'),
        "paragraph.align",
        r#"{"align":"both"}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('1'),
        "paragraph.lineSpacing",
        r#"{"multiple":1.0}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('5'),
        "paragraph.lineSpacing",
        r#"{"multiple":1.5}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('2'),
        "paragraph.lineSpacing",
        r#"{"multiple":2.0}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('m'),
        "paragraph.indent",
        r#"{"deltaTwips":720}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::Char('m'),
        "paragraph.indent",
        r#"{"deltaTwips":-720}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::Char('l'),
        "paragraph.listToggle",
        r#"{"kind":"bullet"}"#,
    ),
    // Footnotes / Endnotes
    bind(
        None,
        KeyModifiers::PRIMARY_ALT,
        KeyCode::Char('f'),
        "insert.footnote",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_ALT,
        KeyCode::Char('d'),
        "insert.endnote",
        "{}",
    ),
    // References, Index, TOC & Fields
    bind(
        None,
        KeyModifiers::ALT_SHIFT,
        KeyCode::Char('x'),
        "insert.markIndexEntry",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::ALT_SHIFT,
        KeyCode::Char('o'),
        "insert.markTcEntry",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::F9,
        "fields.updateAll",
        "{}",
    ),
    // Review & Comments
    bind(
        None,
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::Char('e'),
        "review.toggleTrackChanges",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_ALT,
        KeyCode::Char('m'),
        "comment.create",
        r#"{"text":""}"#,
    ),
    // Zoom
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('+'),
        "view.zoom_in",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('-'),
        "view.zoom_out",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Char('0'),
        "view.set_zoom",
        r#"{"zoom":1.0}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::Char('j'),
        "view.toggleFullScreen",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::Char('o'),
        "view.printPreview",
        "{}",
    ),
    // Breaks, deletions, and structural editing
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::Enter,
        "edit.splitParagraph",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::SHIFT,
        KeyCode::Enter,
        "edit.insertHardBreak",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Enter,
        "edit.insertPageBreak",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::Tab,
        "edit.insertTab",
        "{}",
    ),
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::Backspace,
        "edit.deleteBackward",
        r#"{"unit":"char"}"#,
    ),
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::PRIMARY,
        KeyCode::Backspace,
        "edit.deleteBackward",
        r#"{"unit":"word"}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::ALT,
        KeyCode::Backspace,
        "edit.deleteBackward",
        r#"{"unit":"word"}"#,
    ),
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::Delete,
        "edit.deleteForward",
        r#"{"unit":"char"}"#,
    ),
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::PRIMARY,
        KeyCode::Delete,
        "edit.deleteForward",
        r#"{"unit":"word"}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::ALT,
        KeyCode::Delete,
        "edit.deleteForward",
        r#"{"unit":"word"}"#,
    ),
    // Caret navigation (platform-specific overrides before shared fallbacks)
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::PRIMARY,
        KeyCode::ArrowLeft,
        "edit.moveCaret",
        r#"{"unit":"word","direction":"left","extend":false}"#,
    ),
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::ArrowLeft,
        "edit.moveCaret",
        r#"{"unit":"word","direction":"left","extend":true}"#,
    ),
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::PRIMARY,
        KeyCode::ArrowRight,
        "edit.moveCaret",
        r#"{"unit":"word","direction":"right","extend":false}"#,
    ),
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::ArrowRight,
        "edit.moveCaret",
        r#"{"unit":"word","direction":"right","extend":true}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::ALT,
        KeyCode::ArrowLeft,
        "edit.moveCaret",
        r#"{"unit":"word","direction":"left","extend":false}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::ALT_SHIFT,
        KeyCode::ArrowLeft,
        "edit.moveCaret",
        r#"{"unit":"word","direction":"left","extend":true}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::ALT,
        KeyCode::ArrowRight,
        "edit.moveCaret",
        r#"{"unit":"word","direction":"right","extend":false}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::ALT_SHIFT,
        KeyCode::ArrowRight,
        "edit.moveCaret",
        r#"{"unit":"word","direction":"right","extend":true}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::PRIMARY,
        KeyCode::ArrowLeft,
        "edit.moveCaret",
        r#"{"unit":"line","direction":"start","extend":false}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::ArrowLeft,
        "edit.moveCaret",
        r#"{"unit":"line","direction":"start","extend":true}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::PRIMARY,
        KeyCode::ArrowRight,
        "edit.moveCaret",
        r#"{"unit":"line","direction":"end","extend":false}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::ArrowRight,
        "edit.moveCaret",
        r#"{"unit":"line","direction":"end","extend":true}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::PRIMARY,
        KeyCode::ArrowUp,
        "edit.moveCaret",
        r#"{"unit":"document","direction":"start","extend":false}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::ArrowUp,
        "edit.moveCaret",
        r#"{"unit":"document","direction":"start","extend":true}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::PRIMARY,
        KeyCode::ArrowDown,
        "edit.moveCaret",
        r#"{"unit":"document","direction":"end","extend":false}"#,
    ),
    bind(
        Some(KeyPlatform::MacOs),
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::ArrowDown,
        "edit.moveCaret",
        r#"{"unit":"document","direction":"end","extend":true}"#,
    ),
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::PRIMARY,
        KeyCode::ArrowUp,
        "edit.moveCaret",
        r#"{"unit":"paragraph","direction":"start","extend":false}"#,
    ),
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::ArrowUp,
        "edit.moveCaret",
        r#"{"unit":"paragraph","direction":"start","extend":true}"#,
    ),
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::PRIMARY,
        KeyCode::ArrowDown,
        "edit.moveCaret",
        r#"{"unit":"paragraph","direction":"end","extend":false}"#,
    ),
    bind(
        Some(KeyPlatform::Windows),
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::ArrowDown,
        "edit.moveCaret",
        r#"{"unit":"paragraph","direction":"end","extend":true}"#,
    ),
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::ArrowLeft,
        "edit.moveCaret",
        r#"{"unit":"char","direction":"left","extend":false}"#,
    ),
    bind(
        None,
        KeyModifiers::SHIFT,
        KeyCode::ArrowLeft,
        "edit.moveCaret",
        r#"{"unit":"char","direction":"left","extend":true}"#,
    ),
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::ArrowRight,
        "edit.moveCaret",
        r#"{"unit":"char","direction":"right","extend":false}"#,
    ),
    bind(
        None,
        KeyModifiers::SHIFT,
        KeyCode::ArrowRight,
        "edit.moveCaret",
        r#"{"unit":"char","direction":"right","extend":true}"#,
    ),
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::ArrowUp,
        "edit.moveCaret",
        r#"{"unit":"line","direction":"up","extend":false}"#,
    ),
    bind(
        None,
        KeyModifiers::SHIFT,
        KeyCode::ArrowUp,
        "edit.moveCaret",
        r#"{"unit":"line","direction":"up","extend":true}"#,
    ),
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::ArrowDown,
        "edit.moveCaret",
        r#"{"unit":"line","direction":"down","extend":false}"#,
    ),
    bind(
        None,
        KeyModifiers::SHIFT,
        KeyCode::ArrowDown,
        "edit.moveCaret",
        r#"{"unit":"line","direction":"down","extend":true}"#,
    ),
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::Home,
        "edit.moveCaret",
        r#"{"unit":"line","direction":"start","extend":false}"#,
    ),
    bind(
        None,
        KeyModifiers::SHIFT,
        KeyCode::Home,
        "edit.moveCaret",
        r#"{"unit":"line","direction":"start","extend":true}"#,
    ),
    bind(
        None,
        KeyModifiers::NONE,
        KeyCode::End,
        "edit.moveCaret",
        r#"{"unit":"line","direction":"end","extend":false}"#,
    ),
    bind(
        None,
        KeyModifiers::SHIFT,
        KeyCode::End,
        "edit.moveCaret",
        r#"{"unit":"line","direction":"end","extend":true}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::Home,
        "edit.moveCaret",
        r#"{"unit":"document","direction":"start","extend":false}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::Home,
        "edit.moveCaret",
        r#"{"unit":"document","direction":"start","extend":true}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY,
        KeyCode::End,
        "edit.moveCaret",
        r#"{"unit":"document","direction":"end","extend":false}"#,
    ),
    bind(
        None,
        KeyModifiers::PRIMARY_SHIFT,
        KeyCode::End,
        "edit.moveCaret",
        r#"{"unit":"document","direction":"end","extend":true}"#,
    ),
];

fn find_matching_binding(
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

fn default_empty_params_json() -> String {
    "{}".to_owned()
}

/// Serializable `(modifiers, key)` shortcut chord used by [`ShortcutOverride`] and [`CustomKeymap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ShortcutKeyChord {
    /// Required modifier keys.
    pub modifiers: KeyModifiers,
    /// Primary key code.
    pub key: KeyCode,
}

impl ShortcutKeyChord {
    /// Normalizes platform-specific primary modifiers and ASCII keycap casing.
    #[must_use]
    pub const fn normalized(self, platform: KeyPlatform) -> Self {
        Self {
            modifiers: self.modifiers.normalized(platform),
            key: self.key.normalized(),
        }
    }
}

/// One user-defined shortcut override (`chord: None` explicitly unbinds a default shortcut).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutOverride {
    /// Target canonical command or host UI trigger identifier.
    pub command: String,
    /// JSON object parameter template serialized into [`CommandRequest::params`].
    #[serde(default = "default_empty_params_json")]
    pub params_json: String,
    /// Replacement chord, or `None` to unbind the default shortcut.
    #[serde(default)]
    pub chord: Option<ShortcutKeyChord>,
}

/// Conflict detected when assigning a chord already bound to another action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutConflict {
    /// Action identifier currently holding the conflicting chord.
    pub existing_action_id: String,
    /// Command identifier currently holding the conflicting chord.
    pub existing_command: String,
    /// Canonical JSON parameter string of the conflicting action.
    pub existing_params_json: String,
    /// Conflicting shortcut chord.
    pub chord: ShortcutKeyChord,
}

/// Effective keyboard shortcut row combining defaults with [`CustomKeymap`] overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveShortcutEntry {
    /// Stable action identifier (`command` or `command::{compact_params}`).
    pub action_id: String,
    /// Target canonical command or host UI trigger identifier.
    pub command: String,
    /// Canonical JSON parameter string.
    pub params_json: String,
    /// Default platform shortcut chord, if one exists.
    pub default_chord: Option<ShortcutKeyChord>,
    /// Active effective chord (`None` when unbound).
    pub effective_chord: Option<ShortcutKeyChord>,
    /// `true` when overridden or unbound by [`CustomKeymap`].
    pub is_customized: bool,
}

fn word_vk_from_key(key: KeyCode) -> Option<u8> {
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

fn key_from_word_vk(vk: u8) -> Option<KeyCode> {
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

fn canonical_params_json(raw: &str) -> Option<String> {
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

fn sanitize_override_entry(ov: &ShortcutOverride) -> Option<(String, ShortcutOverride)> {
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

fn is_default_action(action_id: &str) -> bool {
    DEFAULT_SHORTCUTS
        .iter()
        .any(|b| shortcut_action_id(b.command, b.params_json) == action_id)
}

/// Bounded map of user-customized shortcut overrides keyed by canonical action ID.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomKeymap {
    /// Overrides keyed by `action_id` (`<= MAX_CUSTOM_SHORTCUTS`).
    pub overrides: BTreeMap<String, ShortcutOverride>,
}

impl CustomKeymap {
    /// Rejects bare printable characters (`KeyCode::Char(_)` or `Space` without `Ctrl`/`Alt`/`Meta`)
    /// so normal typing is never shadowed, while allowing `F1..F12` and modified chords.
    pub fn validate_chord(chord: ShortcutKeyChord) -> Result<(), String> {
        let has_command_mod = chord.modifiers.primary
            || chord.modifiers.ctrl
            || chord.modifiers.alt
            || chord.modifiers.meta;
        match chord.key {
            KeyCode::Char(c) if c.is_control() => {
                Err("control characters cannot be bound as shortcuts".to_owned())
            }
            KeyCode::Char(_) if !has_command_mod => {
                Err("printable character shortcuts require Ctrl, Alt, or Cmd/Meta".to_owned())
            }
            KeyCode::Space if !has_command_mod => {
                Err("Space shortcut requires Ctrl, Alt, or Cmd/Meta".to_owned())
            }
            _ => Ok(()),
        }
    }

    /// Returns a bounded copy dropping malformed commands, invalid JSON params, or bare-char chords.
    #[must_use]
    pub fn sanitized(&self) -> Self {
        let mut out = BTreeMap::new();
        for ov in self.overrides.values() {
            if out.len() >= MAX_CUSTOM_SHORTCUTS {
                break;
            }
            if let Some((action_id, clean)) = sanitize_override_entry(ov) {
                out.entry(action_id).or_insert(clean);
            }
        }
        Self { overrides: out }
    }

    fn find_valid_override_for(
        &self,
        action_id: &str,
        command: &str,
        params_json: &str,
    ) -> Option<(String, ShortcutOverride)> {
        if let Some(ov) = self.overrides.get(action_id)
            && let Some(clean) = sanitize_override_entry(ov)
        {
            return Some(clean);
        }
        let target_id = shortcut_action_id(command, params_json);
        for ov in self.overrides.values() {
            if let Some((ov_id, clean)) = sanitize_override_entry(ov)
                && ov_id == target_id
            {
                return Some((ov_id, clean));
            }
        }
        None
    }

    /// Detects whether `chord` on `platform` is currently assigned to a different action.
    #[must_use]
    pub fn detect_conflict(
        &self,
        platform: KeyPlatform,
        chord: ShortcutKeyChord,
        target_action_id: &str,
    ) -> Option<ShortcutConflict> {
        let target = chord.normalized(platform);
        for ov in self.overrides.values() {
            let Some((ov_id, clean)) = sanitize_override_entry(ov) else {
                continue;
            };
            if let Some(ov_chord) = clean.chord
                && ov_chord.normalized(platform) == target
                && ov_id != target_action_id
            {
                return Some(ShortcutConflict {
                    existing_action_id: ov_id,
                    existing_command: clean.command,
                    existing_params_json: clean.params_json,
                    chord,
                });
            }
        }
        let binding = find_matching_binding(platform, target.modifiers, target.key)?;
        let default_id = shortcut_action_id(binding.command, binding.params_json);
        if default_id != target_action_id
            && self
                .find_valid_override_for(&default_id, binding.command, binding.params_json)
                .is_none()
        {
            return Some(ShortcutConflict {
                existing_action_id: default_id,
                existing_command: binding.command.to_owned(),
                existing_params_json: binding.params_json.to_owned(),
                chord,
            });
        }
        None
    }

    /// Assigns `chord` to `(command, params_json)` on `platform`, optionally reassigning any conflict.
    pub fn bind_shortcut(
        &mut self,
        platform: KeyPlatform,
        command: &str,
        params_json: &str,
        chord: ShortcutKeyChord,
        reassign_conflicts: bool,
    ) -> Result<Option<ShortcutConflict>, String> {
        Self::validate_chord(chord)?;
        let raw = ShortcutOverride {
            command: command.to_owned(),
            params_json: params_json.to_owned(),
            chord: Some(chord.normalized(platform)),
        };
        let (action_id, clean) =
            sanitize_override_entry(&raw).ok_or_else(|| "invalid shortcut target".to_owned())?;
        if let Some(conflict) = self.detect_conflict(platform, chord, &action_id) {
            if !reassign_conflicts {
                return Ok(Some(conflict));
            }
            self.unbind_shortcut(&conflict.existing_command, &conflict.existing_params_json)?;
        }
        if !self.overrides.contains_key(&action_id) && self.overrides.len() >= MAX_CUSTOM_SHORTCUTS
        {
            return Err(format!(
                "maximum custom shortcuts limit ({MAX_CUSTOM_SHORTCUTS}) reached"
            ));
        }
        self.overrides.insert(action_id, clean);
        Ok(None)
    }

    /// Explicitly unbinds `(command, params_json)` (`chord: None` for defaults, removes custom-only entries).
    pub fn unbind_shortcut(&mut self, command: &str, params_json: &str) -> Result<(), String> {
        let raw = ShortcutOverride {
            command: command.to_owned(),
            params_json: params_json.to_owned(),
            chord: None,
        };
        let (action_id, clean) =
            sanitize_override_entry(&raw).ok_or_else(|| "invalid shortcut target".to_owned())?;
        if is_default_action(&action_id) {
            if !self.overrides.contains_key(&action_id)
                && self.overrides.len() >= MAX_CUSTOM_SHORTCUTS
            {
                return Err(format!(
                    "maximum custom shortcuts limit ({MAX_CUSTOM_SHORTCUTS}) reached"
                ));
            }
            self.overrides.insert(action_id, clean);
        } else {
            self.overrides.remove(&action_id);
        }
        Ok(())
    }

    /// Restores a single action back to its default shortcut (or removes it if custom-only).
    pub fn reset_action(&mut self, action_id: &str) {
        self.overrides.remove(action_id);
    }

    /// Clears all custom overrides, restoring `DEFAULT_SHORTCUTS`.
    pub fn reset_all(&mut self) {
        self.overrides.clear();
    }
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

fn keycode_label(key: KeyCode) -> String {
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

#[cfg(test)]
mod tests {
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
            let req = lookup_shortcut(KeyPlatform::Windows, mods, key).unwrap_or_else(|| {
                panic!("expected Windows shortcut for {key:?} -> {expected_cmd}")
            });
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

        let align_req =
            lookup_shortcut(KeyPlatform::MacOs, mods_cmd(), KeyCode::Char('e')).unwrap();
        session.execute_command(align_req).unwrap();

        let spacing_req =
            lookup_shortcut(KeyPlatform::Windows, mods_ctrl(), KeyCode::Char('2')).unwrap();
        session.execute_command(spacing_req).unwrap();

        let sub_req =
            lookup_shortcut(KeyPlatform::Windows, mods_ctrl(), KeyCode::Char('=')).unwrap();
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
        let comment_req =
            lookup_shortcut(KeyPlatform::Windows, ctrl_alt, KeyCode::Char('m')).unwrap();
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
            CustomKeymap, ShortcutKeyChord, ShortcutOverride, format_chord,
            list_effective_shortcuts, lookup_shortcut_with_overrides,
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
        let hit = lookup_shortcut_with_overrides(
            KeyPlatform::Windows,
            mods_ctrl(),
            KeyCode::Char('i'),
            &km,
        )
        .expect("reassigned Ctrl+I");
        assert_eq!(hit.command.as_str(), "text.bold");
        assert_eq!(
            lookup_shortcut_with_overrides(
                KeyPlatform::Windows,
                mods_ctrl(),
                KeyCode::Char('b'),
                &km
            ),
            None
        );

        // Resetting text.bold restores Ctrl+B and frees Ctrl+I (while text.italic stays unbound until reset).
        km.reset_action("text.bold");
        assert_eq!(
            lookup_shortcut_with_overrides(
                KeyPlatform::Windows,
                mods_ctrl(),
                KeyCode::Char('b'),
                &km
            )
            .unwrap()
            .command
            .as_str(),
            "text.bold"
        );
        assert_eq!(
            lookup_shortcut_with_overrides(
                KeyPlatform::Windows,
                mods_ctrl(),
                KeyCode::Char('i'),
                &km
            ),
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
            lookup_shortcut_with_overrides(
                KeyPlatform::Windows,
                KeyModifiers::NONE,
                KeyCode::F11,
                &km
            )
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
            lookup_shortcut_with_overrides(
                KeyPlatform::Windows,
                KeyModifiers::NONE,
                KeyCode::F11,
                &km
            ),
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
}
