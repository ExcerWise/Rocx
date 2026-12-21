#![forbid(unsafe_code)]

//! Ribbon `Alt` KeyTips, Classic Menu `&` Mnemonics, lone-`Alt` tracking (`AltGr`/IME-safe),
//! and `F6` / `Shift+F6` workspace landmark traversal (`L4`, `L7`).

use std::time::{Duration, Instant};

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, FontWeight, HighlightStyle, IntoElement, Modifiers, ParentElement as _,
    Styled as _, StyledText, UnderlineStyle, div, px,
};
use rocx_commands::{KeyPlatform, sanitize_qat_slots, slot_descriptor};
use rocx_i18n::{Locale, catalog};

use crate::feature_groups::FeatureVisibility;
use crate::keymap_bridge::is_escape_key;
use crate::state::{ActiveDialog, ActivePanel, DesktopChromeState};

const QAT_KEYTIP_CODES: [&str; 9] = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// Active Ribbon KeyTips overlay layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyTipLayer {
    /// Top bar displaying QAT (`1..9`) and Ribbon tab (`F`, `H`, `N`, ...) KeyTips.
    #[default]
    TopBar,
    /// Active Ribbon tab strip displaying per-slot KeyTips for `tab_id`.
    TabCommands(&'static str),
}

/// Interactive state machine for Ribbon `Alt` KeyTips.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeyTipState {
    pub active: bool,
    pub layer: KeyTipLayer,
    pub buffer: String,
}

impl KeyTipState {
    /// Toggles the top-bar KeyTips overlay on or off, returning the new `active` state.
    pub fn toggle_top_bar(&mut self) -> bool {
        if self.active {
            self.reset();
            false
        } else {
            self.active = true;
            self.layer = KeyTipLayer::TopBar;
            self.buffer.clear();
            true
        }
    }

    /// Exits KeyTips and clears any buffered multi-key prefix.
    pub fn reset(&mut self) -> bool {
        let was_active = self.active || !self.buffer.is_empty();
        self.active = false;
        self.layer = KeyTipLayer::TopBar;
        self.buffer.clear();
        was_active
    }

    /// Steps back one KeyTip layer (`buffer` -> `TabCommands` -> `TopBar` -> exited).
    pub fn step_back(&mut self) -> bool {
        if !self.active {
            return false;
        }
        if !self.buffer.is_empty() {
            self.buffer.pop();
            return true;
        }
        match self.layer {
            KeyTipLayer::TabCommands(_) => {
                self.layer = KeyTipLayer::TopBar;
                true
            }
            KeyTipLayer::TopBar => {
                self.active = false;
                false
            }
        }
    }
}

/// One deterministic KeyTip code mapped to a Ribbon tab or slot identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyTipEntry {
    pub code: &'static str,
    pub target: &'static str,
}

/// Result of advancing [`KeyTipState`] by one key input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyTipStepOutcome {
    /// Key did not match any KeyTip in the active layer.
    NoMatch,
    /// Multi-character KeyTip prefix buffered (waiting for next character).
    Buffering,
    /// `Escape` stepped back to the parent layer while keeping KeyTips active.
    SteppedBack,
    /// Selected Ribbon tab (`"file"` opens Backstage; other tabs enter `TabCommands`).
    SelectTab(&'static str),
    /// Invoked a QAT or Ribbon slot.
    ActivateSlot(&'static str),
    /// Dismissed KeyTips overlay.
    Exited,
}

mod editing_keys;
use self::editing_keys::{FILE_SLOT_KEYTIPS, HOME_SLOT_KEYTIPS, INSERT_SLOT_KEYTIPS};

mod document_keys;
use self::document_keys::{
    DESIGN_SLOT_KEYTIPS, LAYOUT_SLOT_KEYTIPS, REFERENCES_SLOT_KEYTIPS, REVIEW_SLOT_KEYTIPS,
    TOOLS_SLOT_KEYTIPS, VIEW_SLOT_KEYTIPS,
};

mod contextual_keys;
use self::contextual_keys::{
    EQUATION_SLOT_KEYTIPS, HEADER_FOOTER_SLOT_KEYTIPS, PICTURE_SLOT_KEYTIPS, SHAPE_SLOT_KEYTIPS,
    TABLE_SLOT_KEYTIPS,
};

mod classic_mnemonic_label;
#[cfg(test)]
use self::classic_mnemonic_label::plan_classic_mnemonic_render;
pub use self::classic_mnemonic_label::{
    classic_menu_index_for_mnemonic, classic_menu_mnemonic, cycle_workspace_region,
    inline_mnemonic_byte_range, is_standalone_alt_key, is_windows_alt_gr_modifiers, parse_mnemonic,
    qat_keytip_entries, render_classic_mnemonic_label, render_keytip_badge,
    resolve_classic_menu_label, resolve_keytip_step, resolve_keytip_step_for_visibility,
    ribbon_slot_keytip, tab_keytip_code, tab_keytip_entries, tab_slot_keytip_entries,
    workspace_landmark_announcement, wrap_with_keytip_badge,
};

/// Deterministic top-level Classic Menu mnemonic bindings (`F`, `E`, `V`, `I`, `O`, `T`, `A`, `R`, `W`, `H`).
pub const CLASSIC_MENU_MNEMONICS: [(&str, char); 10] = [
    ("file", 'F'),
    ("edit", 'E'),
    ("view", 'V'),
    ("insert", 'I'),
    ("format", 'O'),
    ("tools", 'T'),
    ("table", 'A'),
    ("review", 'R'),
    ("window", 'W'),
    ("help", 'H'),
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum ClassicMnemonicRenderPlan {
    Plain(String),
    Inline {
        prefix: String,
        mnemonic: String,
        suffix: String,
        ltr_flex: bool,
    },
    SuffixBadge {
        clean: String,
        suffix_char: char,
        outer_locale_dir: bool,
        badge_ltr_flex: bool,
    },
}

/// Outcome of processing a `ModifiersChangedEvent` in [`AltPressTracker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AltModifierTransition {
    /// Current state of `Alt` held alone (used to show Classic menu underlines while `Alt` is down).
    pub alt_held: bool,
    /// `true` once when a lone `Alt` press+release completed without intervening keys, `AltGr`, or IME.
    pub lone_alt_released: bool,
}

/// Duration during which a synthetic `Alt` (`VK_MENU`) press/release pair injected by
/// `gpui-pre-windows`'s `WindowsWindow::activate()` is ignored after programmatic window
/// reactivation (for example, returning to the workspace window when a modal dialog closes).
pub const SYNTHETIC_ACTIVATION_ALT_WINDOW: Duration = Duration::from_millis(300);

/// Tracks lone `Alt` press/release while rejecting `Alt+<key>`, `Alt+Mouse`, Windows `AltGr`, and IME.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AltPressTracker {
    alt_down: bool,
    other_input_while_alt: bool,
    ignore_synthetic_alt_until: Option<Instant>,
    synthetic_alt_pressed: bool,
}

impl AltPressTracker {
    /// Returns `true` when `Alt` is currently held cleanly without intervening keys.
    #[must_use]
    pub const fn is_clean_alt_held(&self) -> bool {
        self.alt_down && !self.other_input_while_alt
    }

    /// Cancels any pending lone-`Alt` press (e.g. on modal dialog, shortcut, or IME preedit).
    pub fn cancel(&mut self) {
        self.alt_down = false;
        self.other_input_while_alt = false;
        self.synthetic_alt_pressed = false;
    }

    /// Arms a short suppression window to ignore a synthetic `Alt` press/release injected by
    /// `WindowsWindow::activate()` (`SendInput([VK_MENU down, VK_MENU up])`) on dialog close.
    pub fn ignore_synthetic_alt(&mut self) {
        self.ignore_synthetic_alt_at(Instant::now());
    }

    /// Testable variant of [`Self::ignore_synthetic_alt`] accepting an explicit timestamp.
    pub fn ignore_synthetic_alt_at(&mut self, now: Instant) {
        self.ignore_synthetic_alt_until = Some(now + SYNTHETIC_ACTIVATION_ALT_WINDOW);
        self.synthetic_alt_pressed = false;
        if self.alt_down {
            self.other_input_while_alt = true;
        }
    }

    /// Clears any in-flight lone-`Alt` press when the workspace window loses activation.
    pub fn on_window_deactivated(&mut self) {
        self.cancel();
    }

    /// Syncs `Alt` state when the workspace window regains activation without allowing a
    /// pre-held `Alt` (e.g. `Alt+F4`, `Alt+C`, or `Alt+Tab`) to fire a lone-`Alt` release.
    pub fn on_window_activated(&mut self, modifiers: &Modifiers, platform: KeyPlatform) {
        if modifiers.alt || is_windows_alt_gr_modifiers(modifiers, platform) {
            self.alt_down = true;
            self.other_input_while_alt = true;
            self.synthetic_alt_pressed = false;
        } else {
            self.cancel();
        }
    }

    /// Invalidates a pending lone-`Alt` release when pointer input occurs while `Alt` is held.
    pub fn on_pointer_down(&mut self) {
        if self.alt_down {
            self.other_input_while_alt = true;
        }
    }

    /// Updates state on any `KeyDownEvent`, invalidating lone-`Alt` if a non-`Alt` key is pressed.
    pub fn on_key_down(&mut self, key: &str) {
        if self.alt_down && !is_standalone_alt_key(key) {
            self.other_input_while_alt = true;
        }
    }

    /// Updates state from a `ModifiersChangedEvent`, returning whether a lone `Alt` release occurred.
    pub fn on_modifiers_changed(
        &mut self,
        modifiers: &Modifiers,
        platform: KeyPlatform,
        suppressed: bool,
    ) -> AltModifierTransition {
        self.on_modifiers_changed_at(modifiers, platform, suppressed, Instant::now())
    }

    /// Testable variant of [`Self::on_modifiers_changed`] accepting an explicit timestamp.
    pub fn on_modifiers_changed_at(
        &mut self,
        modifiers: &Modifiers,
        platform: KeyPlatform,
        suppressed: bool,
        now: Instant,
    ) -> AltModifierTransition {
        let ignoring_synthetic = self
            .ignore_synthetic_alt_until
            .is_some_and(|deadline| now <= deadline);
        if !ignoring_synthetic {
            self.ignore_synthetic_alt_until = None;
            self.synthetic_alt_pressed = false;
        }
        if suppressed || ignoring_synthetic || is_windows_alt_gr_modifiers(modifiers, platform) {
            if modifiers.alt {
                self.alt_down = true;
                self.other_input_while_alt = true;
                if ignoring_synthetic && !suppressed {
                    self.synthetic_alt_pressed = true;
                }
            } else {
                if ignoring_synthetic && self.synthetic_alt_pressed {
                    self.ignore_synthetic_alt_until = None;
                }
                self.cancel();
            }
            return AltModifierTransition::default();
        }
        if modifiers.alt {
            if modifiers.control || modifiers.shift || modifiers.platform {
                self.alt_down = true;
                self.other_input_while_alt = true;
            } else if !self.alt_down {
                self.alt_down = true;
                self.other_input_while_alt = false;
            }
            return AltModifierTransition {
                alt_held: self.is_clean_alt_held(),
                lone_alt_released: false,
            };
        }
        if self.alt_down {
            let clean = !self.other_input_while_alt
                && !modifiers.control
                && !modifiers.shift
                && !modifiers.platform;
            self.cancel();
            return AltModifierTransition {
                alt_held: false,
                lone_alt_released: clean,
            };
        }
        AltModifierTransition::default()
    }

    /// Fallback lone-`Alt` detection for backends emitting `KeyUpEvent` for standalone `Alt`.
    pub fn on_key_up(&mut self, key: &str, suppressed: bool) -> bool {
        self.on_key_up_at(key, suppressed, Instant::now())
    }

    /// Testable variant of [`Self::on_key_up`] accepting an explicit timestamp.
    pub fn on_key_up_at(&mut self, key: &str, suppressed: bool, now: Instant) -> bool {
        if !is_standalone_alt_key(key) {
            return false;
        }
        let ignoring_synthetic = self
            .ignore_synthetic_alt_until
            .is_some_and(|deadline| now <= deadline);
        if !ignoring_synthetic || self.synthetic_alt_pressed {
            self.ignore_synthetic_alt_until = None;
        }
        let clean =
            self.alt_down && !self.other_input_while_alt && !suppressed && !ignoring_synthetic;
        self.cancel();
        clean
    }
}

/// Top-level workspace landmarks traversed by `F6` / `Shift+F6`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum WorkspaceFocusRegion {
    Chrome = 0,
    LeftPane = 1,
    #[default]
    Canvas = 2,
    RightPane = 3,
    StatusBar = 4,
}

const REGION_RING: [WorkspaceFocusRegion; 5] = [
    WorkspaceFocusRegion::Chrome,
    WorkspaceFocusRegion::LeftPane,
    WorkspaceFocusRegion::Canvas,
    WorkspaceFocusRegion::RightPane,
    WorkspaceFocusRegion::StatusBar,
];

/// Visibility flags determining which [`WorkspaceFocusRegion`] stops are reachable via `F6`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WorkspaceRegionAvailability {
    pub chrome: bool,
    pub left_pane: bool,
    pub canvas: bool,
    pub right_pane: bool,
    pub status_bar: bool,
}

impl WorkspaceRegionAvailability {
    /// Derives landmark availability from [`DesktopChromeState`].
    #[must_use]
    pub const fn from_chrome(chrome: &DesktopChromeState) -> Self {
        if chrome.start_screen.visible
            || chrome.document_library.visible
            || !matches!(chrome.active_dialog, ActiveDialog::None)
        {
            return Self {
                chrome: false,
                left_pane: false,
                canvas: false,
                right_pane: false,
                status_bar: false,
            };
        }
        let is_full_screen = chrome.full_screen && !chrome.backstage_open;
        let show_workspace = !chrome.backstage_open;
        Self {
            chrome: !is_full_screen,
            left_pane: show_workspace && !matches!(chrome.pane_layout.left, ActivePanel::None),
            canvas: show_workspace,
            right_pane: show_workspace && !matches!(chrome.pane_layout.right, ActivePanel::None),
            status_bar: !is_full_screen,
        }
    }

    /// Returns `true` when `region` is currently visible and focusable.
    #[must_use]
    pub const fn is_available(self, region: WorkspaceFocusRegion) -> bool {
        match region {
            WorkspaceFocusRegion::Chrome => self.chrome,
            WorkspaceFocusRegion::LeftPane => self.left_pane,
            WorkspaceFocusRegion::Canvas => self.canvas,
            WorkspaceFocusRegion::RightPane => self.right_pane,
            WorkspaceFocusRegion::StatusBar => self.status_bar,
        }
    }
}

#[cfg(test)]
mod tests;
