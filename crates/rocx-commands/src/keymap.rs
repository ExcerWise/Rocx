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

mod list_effective_shortcuts;
use self::list_effective_shortcuts::{
    bind, default_empty_params_json, find_matching_binding, is_default_action,
    sanitize_override_entry,
};
pub use self::list_effective_shortcuts::{
    chord_to_word_kcm, format_chord, list_effective_shortcuts, lookup_shortcut,
    lookup_shortcut_with_overrides, shortcut_action_id, word_kcm_to_chord,
};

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

#[cfg(test)]
mod tests;
