#![forbid(unsafe_code)]

//! Word-parity "Format ▾" menu and 8 inline sub-editors for Style Editor (`NewStyle` / `ModifyStyle`).

use std::collections::BTreeSet;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement as _, KeyDownEvent,
    MouseButton, ParentElement as _, SharedString, Styled as _, WeakEntity, Window, div, px,
};
use rocx_commands::{
    EditorSession, KeyPlatform, ShortcutKeyChord, format_chord, list_effective_shortcuts,
};
use rocx_i18n::{Catalog, catalog};
use rocx_store::{
    BorderEdgeName, BorderEdgeWrite, OoxmlProperty, StyleDefinition, StyleKind, TabAlignment,
    TabLeader, list_numbering_definitions, validate_frame_pr_property,
};
use serde_json::{Map, Value, json};

use crate::chrome_router::ensure_menu_ellipsis;
use crate::keymap_bridge::current_key_platform;
use crate::measurement::{LengthUnit, MeasurementSystem, format_length, format_num_trim};
use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::dialogs::proofing_templates::language_preset_dropdown_options_with_installed;
use crate::ui::dialogs::steppers_previews::{
    NumericStepperConfig, StepperValueKind, render_numeric_stepper,
};
use crate::ui::slot_widgets::{
    highlight_color_swatches, lucide_15_icon, shading_color_swatches, text_color_swatches,
};

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, DialogHost, error_banner, fmt_key, form_grid_pair, form_row,
    info_banner, input_control, input_control_full_width, normalize_hex_or_auto, option_pill,
    parse_bounded_length_pt, parse_bounded_usize, render_checkbox_line,
    render_dropdown_index_selector, section_heading,
};

/// Which style dialog hosts the active inline sub-editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleEditorHostKind {
    New,
    Modify,
}

impl StyleEditorHostKind {
    #[must_use]
    pub const fn to_active_dialog(self) -> ActiveDialog {
        match self {
            Self::New => ActiveDialog::NewStyle,
            Self::Modify => ActiveDialog::ModifyStyle,
        }
    }

    #[must_use]
    pub const fn id_prefix(self) -> &'static str {
        match self {
            Self::New => "ns-fmt",
            Self::Modify => "ms-fmt",
        }
    }
}

/// All 8 Word-parity sub-editors reachable from the Style Editor "Format ▾" menu.
/// Note: intentionally omits "Text Effects...".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleSubEditor {
    Font,
    Paragraph,
    Tabs,
    Border,
    Language,
    Frame,
    Numbering,
    ShortcutKey,
}

impl StyleSubEditor {
    /// Ordered list matching Word's Style Editor Format menu.
    pub const ALL: [Self; 8] = [
        Self::Font,
        Self::Paragraph,
        Self::Tabs,
        Self::Border,
        Self::Language,
        Self::Frame,
        Self::Numbering,
        Self::ShortcutKey,
    ];

    /// Whether this item only applies to paragraph-bearing styles (`false` disabled for Character styles).
    #[must_use]
    pub const fn is_paragraph_only(self) -> bool {
        matches!(
            self,
            Self::Paragraph | Self::Tabs | Self::Frame | Self::Numbering
        )
    }

    #[must_use]
    pub const fn menu_label_key(self) -> &'static str {
        match self {
            Self::Font => "stylesDialog.formatMenu.font",
            Self::Paragraph => "stylesDialog.formatMenu.paragraph",
            Self::Tabs => "stylesDialog.formatMenu.tabs",
            Self::Border => "stylesDialog.formatMenu.border",
            Self::Language => "stylesDialog.formatMenu.language",
            Self::Frame => "stylesDialog.formatMenu.frame",
            Self::Numbering => "stylesDialog.formatMenu.numbering",
            Self::ShortcutKey => "stylesDialog.formatMenu.shortcutKey",
        }
    }
}

/// Extended character formatting edited in `Format -> Font...` beyond the quick bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleFontExtDraft {
    pub typography: rocx_store::StyleTypography,
    pub typography_dirty: bool,
    pub underline: String,
    pub underline_color: String,
    pub strike: bool,
    pub double_strike: bool,
    pub caps: bool,
    pub small_caps: bool,
    pub subscript: bool,
    pub superscript: bool,
    pub hidden: bool,
    pub highlight: String,
    pub spacing_pt: String,
    pub scale_pct: String,
    pub position_pt: String,
    pub kern_pt: String,
}

impl Default for StyleFontExtDraft {
    fn default() -> Self {
        Self {
            typography: Default::default(),
            typography_dirty: false,
            underline: "none".to_owned(),
            underline_color: "auto".to_owned(),
            strike: false,
            double_strike: false,
            caps: false,
            small_caps: false,
            subscript: false,
            superscript: false,
            hidden: false,
            highlight: "none".to_owned(),
            spacing_pt: "0 pt".to_owned(),
            scale_pct: "100".to_owned(),
            position_pt: "0 pt".to_owned(),
            kern_pt: "0 pt".to_owned(),
        }
    }
}

/// Extended paragraph formatting edited in `Format -> Paragraph...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleParagraphExtDraft {
    pub outline_level: Option<u8>,
    pub bidi: bool,
    pub line_rule: String,
    pub line_value_text: String,
    pub left_indent_pt: String,
    pub right_indent_pt: String,
    pub special_indent: String,
    pub special_by_pt: String,
    pub contextual_spacing: bool,
    pub widow_control: bool,
    pub keep_next: bool,
    pub keep_lines: bool,
    pub page_break_before: bool,
    pub suppress_auto_hyphens: bool,
    pub suppress_line_numbers: bool,
}

impl Default for StyleParagraphExtDraft {
    fn default() -> Self {
        Self {
            outline_level: None,
            bidi: false,
            line_rule: "multiple".to_owned(),
            line_value_text: "1.15".to_owned(),
            left_indent_pt: "0 pt".to_owned(),
            right_indent_pt: "0 pt".to_owned(),
            special_indent: "none".to_owned(),
            special_by_pt: "0 pt".to_owned(),
            contextual_spacing: false,
            widow_control: true,
            keep_next: false,
            keep_lines: false,
            page_break_before: false,
            suppress_auto_hyphens: false,
            suppress_line_numbers: false,
        }
    }
}

/// Single tab stop row inside the Style Tabs draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleTabStopItem {
    pub position_twips: i32,
    pub alignment: TabAlignment,
    pub leader: TabLeader,
}

/// Per-edge border configuration (Option B: distinct style/width/color/space per edge).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleBorderEdgeDraft {
    pub val: String,
    pub size_eighths_pt: u32,
    pub space_pt: u32,
    pub color: String,
}

impl StyleBorderEdgeDraft {
    fn from_write(w: &BorderEdgeWrite) -> Option<Self> {
        let val = w.val.as_str();
        if val == "none" {
            return None;
        }
        Some(Self {
            val: val.to_owned(),
            size_eighths_pt: w.size_eighths_pt.unwrap_or(6),
            space_pt: w.space_pt.unwrap_or(4),
            color: w.color.clone().unwrap_or_else(|| "auto".to_owned()),
        })
    }

    fn from_prop(p: &OoxmlProperty) -> Option<Self> {
        let val = p.attributes.get("val").map(String::as_str)?;
        if val == "none" {
            return None;
        }
        let size_eighths_pt = p
            .attributes
            .get("sz")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(6);
        let space_pt = p
            .attributes
            .get("space")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(1);
        let color = p
            .attributes
            .get("color")
            .cloned()
            .unwrap_or_else(|| "auto".to_owned());
        Some(Self {
            val: val.to_owned(),
            size_eighths_pt,
            space_pt,
            color,
        })
    }
}

/// Preset highlight for Option B border editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleBorderPreset {
    None,
    Box,
    Custom,
}

/// Per-edge paragraph & character border + shading state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleBordersDraft {
    pub brush_style: String,
    pub brush_width_eighths: u32,
    pub brush_color: String,
    pub brush_space_pt: String,
    pub top: Option<StyleBorderEdgeDraft>,
    pub bottom: Option<StyleBorderEdgeDraft>,
    pub left: Option<StyleBorderEdgeDraft>,
    pub right: Option<StyleBorderEdgeDraft>,
    pub between: Option<StyleBorderEdgeDraft>,
    pub bar: Option<StyleBorderEdgeDraft>,
    pub char_border: Option<StyleBorderEdgeDraft>,
    pub shading_fill: String,
    pub dirty: bool,
}

impl Default for StyleBordersDraft {
    fn default() -> Self {
        Self {
            brush_style: "single".to_owned(),
            brush_width_eighths: 6,
            brush_color: "000000".to_owned(),
            brush_space_pt: "4".to_owned(),
            top: None,
            bottom: None,
            left: None,
            right: None,
            between: None,
            bar: None,
            char_border: None,
            shading_fill: "clear".to_owned(),
            dirty: false,
        }
    }
}

impl StyleBordersDraft {
    /// Parses the active brush into a reusable [`StyleBorderEdgeDraft`].
    pub fn current_brush(&self, cat: &Catalog) -> Result<StyleBorderEdgeDraft, String> {
        let color = normalize_hex_or_auto(&self.brush_color, true, cat)?
            .unwrap_or_else(|| "auto".to_owned());
        let space = parse_bounded_usize(&self.brush_space_pt, 0, 31, cat)? as u32;
        Ok(StyleBorderEdgeDraft {
            val: self.brush_style.clone(),
            size_eighths_pt: self.brush_width_eighths.clamp(2, 96),
            space_pt: space,
            color,
        })
    }

    /// Computes active preset category for Paragraph vs Character styles.
    #[must_use]
    pub fn preset_kind(&self, kind: StyleKind) -> StyleBorderPreset {
        if kind == StyleKind::Character {
            return if self.char_border.is_some() {
                StyleBorderPreset::Box
            } else {
                StyleBorderPreset::None
            };
        }
        let all_off = self.top.is_none()
            && self.bottom.is_none()
            && self.left.is_none()
            && self.right.is_none()
            && self.between.is_none()
            && self.bar.is_none();
        if all_off {
            return StyleBorderPreset::None;
        }
        if let (Some(t), Some(b), Some(l), Some(r)) =
            (&self.top, &self.bottom, &self.left, &self.right)
            && self.between.is_none()
            && self.bar.is_none()
            && t == b
            && b == l
            && l == r
        {
            return StyleBorderPreset::Box;
        }
        StyleBorderPreset::Custom
    }

    /// Clears all paragraph & character edges (`None` preset).
    pub fn apply_none(&mut self) {
        self.top = None;
        self.bottom = None;
        self.left = None;
        self.right = None;
        self.between = None;
        self.bar = None;
        self.char_border = None;
        self.dirty = true;
    }

    /// Applies uniform box borders using the current brush (`Box` preset).
    pub fn apply_box(&mut self, kind: StyleKind, cat: &Catalog) -> Result<(), String> {
        let brush = self.current_brush(cat)?;
        if kind == StyleKind::Character {
            self.char_border = Some(brush);
        } else {
            self.top = Some(brush.clone());
            self.bottom = Some(brush.clone());
            self.left = Some(brush.clone());
            self.right = Some(brush);
            self.between = None;
            self.bar = None;
        }
        self.dirty = true;
        Ok(())
    }

    /// Option B per-edge interaction:
    /// - If edge is `None` -> apply active brush.
    /// - If edge matches active brush -> turn edge off (`None`).
    /// - If edge has different style/width/color -> update that edge to active brush.
    pub fn toggle_or_paint_edge(&mut self, edge: &str, cat: &Catalog) -> Result<(), String> {
        let brush = self.current_brush(cat)?;
        let slot = match edge {
            "top" => &mut self.top,
            "bottom" => &mut self.bottom,
            "left" => &mut self.left,
            "right" => &mut self.right,
            "between" => &mut self.between,
            "bar" => &mut self.bar,
            _ => return Ok(()),
        };
        if slot.as_ref() == Some(&brush) {
            *slot = None;
        } else {
            *slot = Some(brush);
        }
        self.dirty = true;
        Ok(())
    }

    /// Converts per-edge state into `BorderEdgeWrite` payloads for `style.create` / `style.modify`.
    pub fn to_p_border_writes(&self) -> Result<Vec<BorderEdgeWrite>, String> {
        let pairs = [
            (BorderEdgeName::Top, &self.top),
            (BorderEdgeName::Bottom, &self.bottom),
            (BorderEdgeName::Left, &self.left),
            (BorderEdgeName::Right, &self.right),
            (BorderEdgeName::Between, &self.between),
            (BorderEdgeName::Bar, &self.bar),
        ];
        let mut out = Vec::new();
        for (edge, opt) in pairs {
            let Some(st) = opt else {
                continue;
            };
            if st.val.trim().is_empty() {
                return Err("border style cannot be empty".to_owned());
            }
            out.push(BorderEdgeWrite {
                edge,
                val: st.val.clone(),
                size_eighths_pt: Some(st.size_eighths_pt),
                space_pt: Some(st.space_pt),
                color: Some(st.color.clone()),
                theme_color: None,
                theme_tint: None,
                theme_shade: None,
                shadow: None,
                frame: None,
            });
        }
        Ok(out)
    }

    #[must_use]
    pub fn edge_ref(&self, edge: &str) -> Option<&StyleBorderEdgeDraft> {
        match edge {
            "top" => self.top.as_ref(),
            "bottom" => self.bottom.as_ref(),
            "left" => self.left.as_ref(),
            "right" => self.right.as_ref(),
            "between" => self.between.as_ref(),
            "bar" => self.bar.as_ref(),
            _ => None,
        }
    }
}

/// Language + proofing exemption state edited in `Format -> Language...`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StyleLanguageDraft {
    pub lang: String,
    pub east_asia: String,
    pub bidi: String,
    pub no_proof: bool,
    pub installed_languages: Vec<String>,
}

/// Paragraph frame properties (`w:pPr/w:framePr`) edited in `Format -> Frame...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleFrameDraft {
    pub enabled: bool,
    pub wrap: String,
    pub w_pt: String,
    pub h_pt: String,
    pub h_rule: String,
    pub h_anchor: String,
    pub x_align: String,
    pub x_pt: String,
    pub h_space_pt: String,
    pub v_anchor: String,
    pub y_align: String,
    pub y_pt: String,
    pub v_space_pt: String,
    pub anchor_lock: bool,
}

impl Default for StyleFrameDraft {
    fn default() -> Self {
        Self {
            enabled: false,
            wrap: "around".to_owned(),
            w_pt: "144 pt".to_owned(),
            h_pt: "0 pt".to_owned(),
            h_rule: "auto".to_owned(),
            h_anchor: "text".to_owned(),
            x_align: String::new(),
            x_pt: "0 pt".to_owned(),
            h_space_pt: "9 pt".to_owned(),
            v_anchor: "text".to_owned(),
            y_align: String::new(),
            y_pt: "0 pt".to_owned(),
            v_space_pt: "0 pt".to_owned(),
            anchor_lock: false,
        }
    }
}

impl StyleFrameDraft {
    /// Clears frame positioning so `framePr` is removed on save.
    pub fn remove_frame(&mut self) {
        self.enabled = false;
    }

    fn from_prop(prop: Option<&OoxmlProperty>) -> Self {
        let Some(p) = prop else {
            return Self::default();
        };
        let twips_to_pt = |attr: &str, default_pt: f64| -> String {
            let pt = p
                .attributes
                .get(attr)
                .and_then(|v| v.parse::<f64>().ok())
                .map_or(default_pt, |tw| tw / 20.0);
            format_length(pt, LengthUnit::Pt)
        };
        Self {
            enabled: true,
            wrap: p
                .attributes
                .get("wrap")
                .cloned()
                .unwrap_or_else(|| "around".to_owned()),
            w_pt: twips_to_pt("w", 144.0),
            h_pt: twips_to_pt("h", 0.0),
            h_rule: p
                .attributes
                .get("hRule")
                .cloned()
                .unwrap_or_else(|| "auto".to_owned()),
            h_anchor: p
                .attributes
                .get("hAnchor")
                .cloned()
                .unwrap_or_else(|| "text".to_owned()),
            x_align: p.attributes.get("xAlign").cloned().unwrap_or_default(),
            x_pt: twips_to_pt("x", 0.0),
            h_space_pt: twips_to_pt("hSpace", 9.0),
            v_anchor: p
                .attributes
                .get("vAnchor")
                .cloned()
                .unwrap_or_else(|| "text".to_owned()),
            y_align: p.attributes.get("yAlign").cloned().unwrap_or_default(),
            y_pt: twips_to_pt("y", 0.0),
            v_space_pt: twips_to_pt("vSpace", 0.0),
            anchor_lock: p
                .attributes
                .get("anchorLock")
                .is_some_and(|v| !matches!(v.as_str(), "0" | "false" | "off")),
        }
    }

    /// Validates and builds `OoxmlProperty` (`framePr`) or returns `None` when disabled.
    pub fn to_frame_pr_prop(&self, cat: &Catalog) -> Result<Option<OoxmlProperty>, String> {
        if !self.enabled {
            return Ok(None);
        }
        let w_tw = (parse_bounded_length_pt(&self.w_pt, LengthUnit::Pt, 0.0, 1584.0, cat)? * 20.0)
            .round() as i32;
        let h_tw = (parse_bounded_length_pt(&self.h_pt, LengthUnit::Pt, 0.0, 1584.0, cat)? * 20.0)
            .round() as i32;
        let x_tw = (parse_bounded_length_pt(&self.x_pt, LengthUnit::Pt, -1584.0, 1584.0, cat)?
            * 20.0)
            .round() as i32;
        let y_tw = (parse_bounded_length_pt(&self.y_pt, LengthUnit::Pt, -1584.0, 1584.0, cat)?
            * 20.0)
            .round() as i32;
        let hs_tw = (parse_bounded_length_pt(&self.h_space_pt, LengthUnit::Pt, 0.0, 1584.0, cat)?
            * 20.0)
            .round() as i32;
        let vs_tw = (parse_bounded_length_pt(&self.v_space_pt, LengthUnit::Pt, 0.0, 1584.0, cat)?
            * 20.0)
            .round() as i32;

        let mut attrs: Vec<(String, String)> = vec![
            ("wrap".to_owned(), self.wrap.clone()),
            ("hRule".to_owned(), self.h_rule.clone()),
            ("hAnchor".to_owned(), self.h_anchor.clone()),
            ("vAnchor".to_owned(), self.v_anchor.clone()),
            ("hSpace".to_owned(), hs_tw.to_string()),
            ("vSpace".to_owned(), vs_tw.to_string()),
        ];
        if w_tw > 0 {
            attrs.push(("w".to_owned(), w_tw.to_string()));
        }
        if h_tw > 0 || self.h_rule != "auto" {
            attrs.push(("h".to_owned(), h_tw.to_string()));
        }
        if self.x_align.is_empty() {
            attrs.push(("x".to_owned(), x_tw.to_string()));
        } else {
            attrs.push(("xAlign".to_owned(), self.x_align.clone()));
        }
        if self.y_align.is_empty() {
            attrs.push(("y".to_owned(), y_tw.to_string()));
        } else {
            attrs.push(("yAlign".to_owned(), self.y_align.clone()));
        }
        if self.anchor_lock {
            attrs.push(("anchorLock".to_owned(), "1".to_owned()));
        }
        let prop = OoxmlProperty::with_attrs("framePr", attrs);
        validate_frame_pr_property(&prop).map_err(|e| e.to_string())?;
        Ok(Some(prop))
    }
}

/// Numbering assignment mode inside `Format -> Numbering...`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StyleNumberingMode {
    #[default]
    Inherit,
    Remove,
    Existing,
    Preset,
}

/// Numbering link (`w:pPr/w:numPr` or new preset) edited in `Format -> Numbering...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleNumberingDraft {
    pub mode: StyleNumberingMode,
    pub existing_num_id: String,
    pub preset_id: String,
    pub ilvl: u8,
    pub available_defs: Vec<(String, String)>,
    pub dirty: bool,
}

impl Default for StyleNumberingDraft {
    fn default() -> Self {
        Self {
            mode: StyleNumberingMode::Inherit,
            existing_num_id: String::new(),
            preset_id: "decimalOutline".to_owned(),
            ilvl: 0,
            available_defs: Vec::new(),
            dirty: false,
        }
    }
}

/// Shortcut conflict summary inside the document-scoped `Shortcut key...` editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleShortcutConflict {
    pub chord: ShortcutKeyChord,
    pub description: String,
}

/// Document/template-scoped style keyboard shortcut (`word/customizations.xml`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StyleShortcutDraft {
    pub shortcut: Option<ShortcutKeyChord>,
    pub pending_chord: Option<ShortcutKeyChord>,
    pub capturing: bool,
    pub dirty: bool,
    pub doc_style_shortcuts: Vec<(String, String, ShortcutKeyChord)>,
}

impl StyleShortcutDraft {
    /// Computes conflict against other document style shortcuts and user/app shortcuts.
    #[must_use]
    pub fn conflict(
        &self,
        current_style_id: &str,
        platform: KeyPlatform,
        custom_keymap: &rocx_commands::CustomKeymap,
    ) -> Option<StyleShortcutConflict> {
        let chord = self.pending_chord?;
        if let Some((_, name, _)) = self
            .doc_style_shortcuts
            .iter()
            .find(|(id, _, sc)| id != current_style_id && *sc == chord)
        {
            return Some(StyleShortcutConflict {
                chord,
                description: format!("Style: {name}"),
            });
        }
        let app_shortcuts = list_effective_shortcuts(platform, custom_keymap);
        if let Some(entry) = app_shortcuts
            .into_iter()
            .find(|e| e.effective_chord == Some(chord))
        {
            return Some(StyleShortcutConflict {
                chord,
                description: entry.command,
            });
        }
        None
    }
}

/// Non-destructive formatting container shared by `NewStyleDialogState` and `ModifyStyleDialogState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleFormatDraft {
    pub base_r_pr: Vec<OoxmlProperty>,
    pub base_p_pr: Vec<OoxmlProperty>,
    pub font: StyleFontExtDraft,
    pub para: StyleParagraphExtDraft,
    pub tabs: Vec<StyleTabStopItem>,
    pub tabs_dirty: bool,
    pub tab_pos_text: String,
    pub tab_alignment: String,
    pub tab_leader: String,
    pub tab_selected_idx: Option<usize>,
    pub measurement_system: MeasurementSystem,
    pub borders: StyleBordersDraft,
    pub language: StyleLanguageDraft,
    pub frame: StyleFrameDraft,
    pub numbering: StyleNumberingDraft,
    pub shortcut: StyleShortcutDraft,
}

impl Default for StyleFormatDraft {
    fn default() -> Self {
        Self {
            base_r_pr: Vec::new(),
            base_p_pr: Vec::new(),
            font: StyleFontExtDraft::default(),
            para: StyleParagraphExtDraft::default(),
            tabs: Vec::new(),
            tabs_dirty: false,
            tab_pos_text: "1.27 cm".to_owned(),
            tab_alignment: "left".to_owned(),
            tab_leader: "none".to_owned(),
            tab_selected_idx: None,
            measurement_system: MeasurementSystem::Metric,
            borders: StyleBordersDraft::default(),
            language: StyleLanguageDraft::default(),
            frame: StyleFrameDraft::default(),
            numbering: StyleNumberingDraft::default(),
            shortcut: StyleShortcutDraft::default(),
        }
    }
}

/// Snapshot of quick-bar + deep style formatting for Cancel rollback inside a sub-editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleFormatSnapshot {
    pub font_family: String,
    pub font_size_pt: String,
    pub bold: bool,
    pub italic: bool,
    pub color_hex: String,
    pub alignment: String,
    pub space_before_pt: String,
    pub space_after_pt: String,
    pub redact: bool,
    pub format: StyleFormatDraft,
}

mod append;

mod style;
pub(super) use self::style::{
    apply_style_fmt_input, cancel_style_sub_editor, confirm_style_sub_editor, open_style_sub_editor,
};
use self::style::{
    find_prop, format_twips_to_unit_str, mutate_host_target, parse_borders_from_def,
    parse_font_ext_from_r_pr, parse_para_ext_from_p_pr, prop_toggle_on, render_str_dropdown,
};

mod editor;
pub(super) use self::editor::{build_active_sub_editor, build_style_editor_footer_with_format};

mod tabs_sub_editor;
use self::tabs_sub_editor::{
    build_border_sub_editor, build_frame_sub_editor, build_language_sub_editor,
    build_numbering_sub_editor, build_tabs_sub_editor,
};

mod shortcut;
use self::shortcut::build_shortcut_sub_editor;

/// Scalar run formatting fields combined with `StyleFormatDraft` when rebuilding `<w:rPr>`.
#[derive(Clone, Copy, Debug)]
pub struct StyleRunPropInput<'a> {
    pub kind: StyleKind,
    pub font_family: &'a str,
    pub font_size_pt: &'a str,
    pub bold: bool,
    pub italic: bool,
    pub color_hex: &'a str,
}

struct StyleFmtInputTarget<'a> {
    font_family: &'a mut String,
    font_size_pt: &'a mut String,
    color_hex: &'a mut String,
    before_pt: &'a mut String,
    after_pt: &'a mut String,
    fmt: &'a mut StyleFormatDraft,
}

/// Mutable view into either `NewStyleDialogState` or `ModifyStyleDialogState` without >7 parameters.
struct StyleTargetMut<'a> {
    kind: StyleKind,
    font_family: &'a mut String,
    font_size_pt: &'a mut String,
    bold: &'a mut bool,
    italic: &'a mut bool,
    color_hex: &'a mut String,
    alignment: &'a mut String,
    space_before_pt: &'a mut String,
    space_after_pt: &'a mut String,
    redact: &'a mut bool,
    format: &'a mut StyleFormatDraft,
    active_sub_editor: &'a mut Option<StyleSubEditor>,
    sub_editor_snapshot: &'a mut Option<StyleFormatSnapshot>,
    validation_error: &'a mut Option<String>,
}

struct QuickFmtSnap<'a> {
    kind: StyleKind,
    style_id: &'a str,
    alignment: &'a str,
    redact: bool,
    format: &'a StyleFormatDraft,
    err: Option<&'a str>,
}

#[cfg(test)]
mod tests;
