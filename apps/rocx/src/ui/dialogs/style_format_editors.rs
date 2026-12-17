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
        let hs_tw =
            (parse_bounded_length_pt(&self.h_space_pt, LengthUnit::Pt, 0.0, 1584.0, cat)? * 20.0)
                .round() as i32;
        let vs_tw =
            (parse_bounded_length_pt(&self.v_space_pt, LengthUnit::Pt, 0.0, 1584.0, cat)? * 20.0)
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
    pub format: StyleFormatDraft,
}

fn find_prop<'a>(props: &'a [OoxmlProperty], local_name: &str) -> Option<&'a OoxmlProperty> {
    props.iter().find(|p| p.local_name == local_name)
}

fn prop_toggle_on(props: &[OoxmlProperty], local_name: &str) -> bool {
    find_prop(props, local_name).is_some_and(|p| {
        p.attributes
            .get("val")
            .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
    })
}

fn format_twips_to_unit_str(twips: f64, unit: LengthUnit) -> String {
    format_length(twips / 20.0, unit)
}

fn parse_font_ext_from_r_pr(r_pr: &[OoxmlProperty]) -> StyleFontExtDraft {
    let mut font = StyleFontExtDraft::default();
    if let Some(u) = find_prop(r_pr, "u") {
        font.underline = u
            .attributes
            .get("val")
            .cloned()
            .unwrap_or_else(|| "single".to_owned());
        font.underline_color = u
            .attributes
            .get("color")
            .cloned()
            .unwrap_or_else(|| "auto".to_owned());
    }
    font.strike = prop_toggle_on(r_pr, "strike");
    font.double_strike = prop_toggle_on(r_pr, "dstrike");
    font.caps = prop_toggle_on(r_pr, "caps");
    font.small_caps = prop_toggle_on(r_pr, "smallCaps");
    if let Some(va) = find_prop(r_pr, "vertAlign").and_then(|p| p.attributes.get("val")) {
        font.subscript = va == "subscript";
        font.superscript = va == "superscript";
    }
    font.hidden = prop_toggle_on(r_pr, "vanish");
    if let Some(hl) = find_prop(r_pr, "highlight").and_then(|p| p.attributes.get("val")) {
        font.highlight = hl.clone();
    }
    if let Some(sp) = find_prop(r_pr, "spacing")
        && let Some(val) = sp.attributes.get("val").and_then(|v| v.parse::<f64>().ok())
    {
        font.spacing_pt = format_length(val / 20.0, LengthUnit::Pt);
    }
    if let Some(w) = find_prop(r_pr, "w")
        && let Some(val) = w.attributes.get("val").and_then(|v| v.parse::<u32>().ok())
    {
        font.scale_pct = val.to_string();
    }
    if let Some(pos) = find_prop(r_pr, "position")
        && let Some(val) = pos.attributes.get("val").and_then(|v| v.parse::<f64>().ok())
    {
        font.position_pt = format_length(val / 2.0, LengthUnit::Pt);
    }
    if let Some(k) = find_prop(r_pr, "kern")
        && let Some(val) = k.attributes.get("val").and_then(|v| v.parse::<f64>().ok())
    {
        font.kern_pt = format_length(val / 2.0, LengthUnit::Pt);
    }
    font
}

fn parse_para_ext_from_p_pr(p_pr: &[OoxmlProperty]) -> StyleParagraphExtDraft {
    let mut para = StyleParagraphExtDraft::default();
    if let Some(ol) = find_prop(p_pr, "outlineLvl")
        .and_then(|p| p.attributes.get("val"))
        .and_then(|v| v.parse::<u8>().ok())
    {
        para.outline_level = (ol < 9).then_some(ol + 1);
    }
    para.bidi = prop_toggle_on(p_pr, "bidi");
    if let Some(sp) = find_prop(p_pr, "spacing") {
        let rule = sp
            .attributes
            .get("lineRule")
            .map(String::as_str)
            .unwrap_or("auto");
        if let Some(line_raw) = sp.attributes.get("line").and_then(|v| v.parse::<f64>().ok()) {
            if matches!(rule, "exact" | "atLeast") {
                para.line_rule = rule.to_owned();
                para.line_value_text = format_length(line_raw / 20.0, LengthUnit::Pt);
            } else {
                para.line_rule = "multiple".to_owned();
                para.line_value_text = format_num_trim(line_raw / 240.0);
            }
        }
    }
    if let Some(ind) = find_prop(p_pr, "ind") {
        if let Some(l) = ind.attributes.get("left").and_then(|v| v.parse::<f64>().ok()) {
            para.left_indent_pt = format_twips_to_unit_str(l, LengthUnit::Pt);
        }
        if let Some(r) = ind.attributes.get("right").and_then(|v| v.parse::<f64>().ok()) {
            para.right_indent_pt = format_twips_to_unit_str(r, LengthUnit::Pt);
        }
        if let Some(fl) = ind
            .attributes
            .get("firstLine")
            .and_then(|v| v.parse::<f64>().ok())
            && fl > 0.0
        {
            para.special_indent = "firstLine".to_owned();
            para.special_by_pt = format_twips_to_unit_str(fl, LengthUnit::Pt);
        } else if let Some(hg) = ind
            .attributes
            .get("hanging")
            .and_then(|v| v.parse::<f64>().ok())
            && hg > 0.0
        {
            para.special_indent = "hanging".to_owned();
            para.special_by_pt = format_twips_to_unit_str(hg, LengthUnit::Pt);
        }
    }
    para.contextual_spacing = prop_toggle_on(p_pr, "contextualSpacing");
    if find_prop(p_pr, "widowControl").is_some() {
        para.widow_control = prop_toggle_on(p_pr, "widowControl");
    }
    para.keep_next = prop_toggle_on(p_pr, "keepNext");
    para.keep_lines = prop_toggle_on(p_pr, "keepLines");
    para.page_break_before = prop_toggle_on(p_pr, "pageBreakBefore");
    para.suppress_auto_hyphens = prop_toggle_on(p_pr, "suppressAutoHyphens");
    para.suppress_line_numbers = prop_toggle_on(p_pr, "suppressLineNumbers");
    para
}

fn parse_borders_from_def(def: &StyleDefinition) -> StyleBordersDraft {
    let mut b = StyleBordersDraft::default();
    for edge in &def.p_borders {
        let Some(parsed) = StyleBorderEdgeDraft::from_write(edge) else {
            continue;
        };
        match edge.edge {
            BorderEdgeName::Top => b.top = Some(parsed),
            BorderEdgeName::Bottom => b.bottom = Some(parsed),
            BorderEdgeName::Left => b.left = Some(parsed),
            BorderEdgeName::Right => b.right = Some(parsed),
            BorderEdgeName::Between => b.between = Some(parsed),
            BorderEdgeName::Bar => b.bar = Some(parsed),
        }
    }
    b.char_border = find_prop(&def.r_pr, "bdr").and_then(StyleBorderEdgeDraft::from_prop);
    if def.kind == StyleKind::Character {
        if let Some(fill) = find_prop(&def.r_pr, "shd")
            .and_then(|p| p.attributes.get("fill"))
            .filter(|v| v.as_str() != "auto")
        {
            b.shading_fill = fill.clone();
        }
    } else if let Some(fill) = find_prop(&def.p_pr, "shd")
        .and_then(|p| p.attributes.get("fill"))
        .filter(|v| v.as_str() != "auto")
    {
        b.shading_fill = fill.clone();
    }
    if let Some(sample) = b
        .top
        .as_ref()
        .or(b.bottom.as_ref())
        .or(b.left.as_ref())
        .or(b.right.as_ref())
        .or(b.between.as_ref())
        .or(b.bar.as_ref())
        .or(b.char_border.as_ref())
    {
        b.brush_style = sample.val.clone();
        b.brush_width_eighths = sample.size_eighths_pt;
        b.brush_color = sample.color.clone();
        b.brush_space_pt = sample.space_pt.to_string();
    }
    b
}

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

impl StyleFormatDraft {
    /// Initializes deep formatting draft from an existing `StyleDefinition` (for `ModifyStyle`) or blank (for `NewStyle`).
    #[must_use]
    pub fn from_style_def(
        def: Option<&StyleDefinition>,
        session: &EditorSession,
        target_style_id: Option<&str>,
    ) -> Self {
        let meas = MeasurementSystem::from_locale(session.locale());
        let unit = meas.default_length_unit();
        let installed_languages: Vec<String> = session
            .proof()
            .list_dictionary_packs()
            .into_iter()
            .map(|p| p.language)
            .collect();
        let available_defs: Vec<(String, String)> = list_numbering_definitions(session.package())
            .into_iter()
            .map(|d| {
                let label = format!("List #{}", d.num_id);
                (d.num_id, label)
            })
            .collect();
        let all_styles = rocx_store::list_styles(session.package());
        let doc_style_shortcuts: Vec<(String, String, ShortcutKeyChord)> = session
            .style_shortcuts()
            .into_iter()
            .map(|(sid, chord)| {
                let name = all_styles
                    .iter()
                    .find(|s| s.style_id == sid)
                    .map_or_else(|| sid.clone(), |s| s.name.clone());
                (sid, name, chord)
            })
            .collect();
        let own_shortcut = target_style_id.and_then(|sid| {
            doc_style_shortcuts
                .iter()
                .find(|(id, _, _)| id == sid)
                .map(|(_, _, c)| *c)
        });

        let Some(def) = def else {
            return Self {
                tab_pos_text: format_length(36.0, unit),
                measurement_system: meas,
                language: StyleLanguageDraft {
                    installed_languages,
                    ..StyleLanguageDraft::default()
                },
                numbering: StyleNumberingDraft {
                    existing_num_id: available_defs
                        .first()
                        .map(|(id, _)| id.clone())
                        .unwrap_or_default(),
                    available_defs,
                    ..StyleNumberingDraft::default()
                },
                shortcut: StyleShortcutDraft {
                    shortcut: None,
                    pending_chord: None,
                    capturing: false,
                    dirty: false,
                    doc_style_shortcuts,
                },
                ..Self::default()
            };
        };

        let mut language = StyleLanguageDraft {
            installed_languages,
            no_proof: prop_toggle_on(&def.r_pr, "noProof"),
            ..StyleLanguageDraft::default()
        };
        if let Some(l) = find_prop(&def.r_pr, "lang") {
            language.lang = l.attributes.get("val").cloned().unwrap_or_default();
            language.east_asia = l.attributes.get("eastAsia").cloned().unwrap_or_default();
            language.bidi = l.attributes.get("bidi").cloned().unwrap_or_default();
        }

        let mut numbering = StyleNumberingDraft {
            existing_num_id: available_defs
                .first()
                .map(|(id, _)| id.clone())
                .unwrap_or_default(),
            available_defs,
            ..StyleNumberingDraft::default()
        };
        if let Some(np) = &def.p_num_pr {
            numbering.ilvl = np.ilvl.min(8);
            if np.num_id == "0" {
                numbering.mode = StyleNumberingMode::Remove;
            } else {
                numbering.mode = StyleNumberingMode::Existing;
                numbering.existing_num_id = np.num_id.clone();
            }
        }

        let tabs = def
            .p_tabs
            .iter()
            .map(|t| StyleTabStopItem {
                position_twips: t.position_twips,
                alignment: t.alignment,
                leader: t.leader,
            })
            .collect();

        Self {
            base_r_pr: def.r_pr.clone(),
            base_p_pr: def.p_pr.clone(),
            font: parse_font_ext_from_r_pr(&def.r_pr),
            para: parse_para_ext_from_p_pr(&def.p_pr),
            tabs,
            tabs_dirty: false,
            tab_pos_text: format_length(36.0, unit),
            tab_alignment: "left".to_owned(),
            tab_leader: "none".to_owned(),
            tab_selected_idx: None,
            measurement_system: meas,
            borders: parse_borders_from_def(def),
            language,
            frame: StyleFrameDraft::from_prop(find_prop(&def.p_pr, "framePr")),
            numbering,
            shortcut: StyleShortcutDraft {
                shortcut: own_shortcut,
                pending_chord: own_shortcut,
                capturing: false,
                dirty: false,
                doc_style_shortcuts,
            },
        }
    }

    /// Rebuilds `<w:rPr>` non-destructively: retains unknown/untouched properties while applying
    /// quick-bar + Font + Language + Character Border/Shading properties.
    pub fn build_r_pr(
        &self,
        input: StyleRunPropInput<'_>,
        cat: &Catalog,
    ) -> Result<Vec<OoxmlProperty>, String> {
        let StyleRunPropInput {
            kind,
            font_family,
            font_size_pt,
            bold,
            italic,
            color_hex,
        } = input;
        const MANAGED_RPR: &[&str] = &[
            "rFonts",
            "sz",
            "szCs",
            "b",
            "bCs",
            "i",
            "iCs",
            "color",
            "u",
            "strike",
            "dstrike",
            "caps",
            "smallCaps",
            "vertAlign",
            "vanish",
            "highlight",
            "spacing",
            "w",
            "position",
            "kern",
            "lang",
            "noProof",
        ];
        let mut props: Vec<OoxmlProperty> = self
            .base_r_pr
            .iter()
            .filter(|p| {
                !MANAGED_RPR.contains(&p.local_name.as_str())
                    && !(kind == StyleKind::Character
                        && matches!(p.local_name.as_str(), "bdr" | "shd"))
            })
            .cloned()
            .collect();

        let fam = font_family.trim();
        if !fam.is_empty() {
            props.push(OoxmlProperty::with_attrs(
                "rFonts",
                [
                    ("ascii", fam),
                    ("hAnsi", fam),
                    ("cs", fam),
                    ("eastAsia", fam),
                ],
            ));
        }
        let size_pt = parse_bounded_length_pt(font_size_pt, LengthUnit::Pt, 1.0, 1638.0, cat)?;
        let hp_str = ((size_pt * 2.0).round() as u32).to_string();
        props.push(OoxmlProperty::val("sz", &hp_str));
        props.push(OoxmlProperty::val("szCs", &hp_str));
        if bold {
            props.push(OoxmlProperty::flag("b"));
        } else if self.base_r_pr.iter().any(|p| p.local_name == "b") {
            props.push(OoxmlProperty::val("b", "0"));
        }
        if italic {
            props.push(OoxmlProperty::flag("i"));
        } else if self.base_r_pr.iter().any(|p| p.local_name == "i") {
            props.push(OoxmlProperty::val("i", "0"));
        }
        if let Some(hex) = normalize_hex_or_auto(color_hex, true, cat)? {
            props.push(OoxmlProperty::val("color", &hex));
        }
        self.append_font_ext_props(&mut props, cat)?;
        self.append_language_props(&mut props);
        if kind == StyleKind::Character {
            self.append_character_border_shading(&mut props, cat)?;
        }
        Ok(props)
    }

    fn append_font_ext_props(
        &self,
        props: &mut Vec<OoxmlProperty>,
        cat: &Catalog,
    ) -> Result<(), String> {
        let f = &self.font;
        if f.underline != "none" {
            let ul_col = normalize_hex_or_auto(&f.underline_color, true, cat)?;
            let mut attrs = vec![("val", f.underline.as_str())];
            let col_owned;
            if let Some(c) = ul_col
                && c != "auto"
            {
                col_owned = c;
                attrs.push(("color", col_owned.as_str()));
            }
            props.push(OoxmlProperty::with_attrs("u", attrs));
        }
        if f.strike {
            props.push(OoxmlProperty::flag("strike"));
        }
        if f.double_strike {
            props.push(OoxmlProperty::flag("dstrike"));
        }
        if f.caps {
            props.push(OoxmlProperty::flag("caps"));
        } else if f.small_caps {
            props.push(OoxmlProperty::flag("smallCaps"));
        }
        if f.superscript {
            props.push(OoxmlProperty::val("vertAlign", "superscript"));
        } else if f.subscript {
            props.push(OoxmlProperty::val("vertAlign", "subscript"));
        }
        if f.hidden {
            props.push(OoxmlProperty::flag("vanish"));
        }
        if f.highlight != "none" && !f.highlight.trim().is_empty() {
            props.push(OoxmlProperty::val("highlight", f.highlight.trim()));
        }
        let sp_pt = parse_bounded_length_pt(&f.spacing_pt, LengthUnit::Pt, -1584.0, 1584.0, cat)?;
        let sp_tw = (sp_pt * 20.0).round() as i32;
        if sp_tw != 0 {
            let s = sp_tw.to_string();
            props.push(OoxmlProperty::val("spacing", &s));
        }
        let scale = parse_bounded_usize(&f.scale_pct, 1, 600, cat)?;
        if scale != 100 {
            let s = scale.to_string();
            props.push(OoxmlProperty::val("w", &s));
        }
        let pos_pt = parse_bounded_length_pt(&f.position_pt, LengthUnit::Pt, -1584.0, 1584.0, cat)?;
        let pos_hp = (pos_pt * 2.0).round() as i32;
        if pos_hp != 0 {
            let s = pos_hp.to_string();
            props.push(OoxmlProperty::val("position", &s));
        }
        let kern_pt = parse_bounded_length_pt(&f.kern_pt, LengthUnit::Pt, 0.0, 1638.0, cat)?;
        let kern_hp = (kern_pt * 2.0).round() as i32;
        if kern_hp > 0 {
            let s = kern_hp.to_string();
            props.push(OoxmlProperty::val("kern", &s));
        }
        Ok(())
    }

    fn append_language_props(&self, props: &mut Vec<OoxmlProperty>) {
        let mut attrs: Vec<(&str, &str)> = Vec::new();
        if !self.language.lang.trim().is_empty() {
            attrs.push(("val", self.language.lang.trim()));
        }
        if !self.language.east_asia.trim().is_empty() {
            attrs.push(("eastAsia", self.language.east_asia.trim()));
        }
        if !self.language.bidi.trim().is_empty() {
            attrs.push(("bidi", self.language.bidi.trim()));
        }
        if !attrs.is_empty() {
            props.push(OoxmlProperty::with_attrs("lang", attrs));
        }
        if self.language.no_proof {
            props.push(OoxmlProperty::flag("noProof"));
        }
    }

    fn append_character_border_shading(
        &self,
        props: &mut Vec<OoxmlProperty>,
        cat: &Catalog,
    ) -> Result<(), String> {
        if let Some(edge) = &self.borders.char_border {
            let sz = edge.size_eighths_pt.to_string();
            let sp = edge.space_pt.to_string();
            props.push(OoxmlProperty::with_attrs(
                "bdr",
                [
                    ("val", edge.val.as_str()),
                    ("sz", sz.as_str()),
                    ("space", sp.as_str()),
                    ("color", edge.color.as_str()),
                ],
            ));
        }
        let shd = normalize_hex_or_auto(&self.borders.shading_fill, true, cat)?
            .unwrap_or_else(|| "clear".to_owned());
        if shd != "clear" && shd != "auto" {
            props.push(OoxmlProperty::with_attrs(
                "shd",
                [("val", "clear"), ("color", "auto"), ("fill", shd.as_str())],
            ));
        }
        Ok(())
    }

    /// Rebuilds `<w:pPr>` non-destructively for Paragraph/Table styles.
    pub fn build_p_pr(
        &self,
        alignment: &str,
        space_before_pt: &str,
        space_after_pt: &str,
        cat: &Catalog,
    ) -> Result<Vec<OoxmlProperty>, String> {
        const MANAGED_PPR: &[&str] = &[
            "jc",
            "spacing",
            "ind",
            "outlineLvl",
            "bidi",
            "contextualSpacing",
            "widowControl",
            "keepNext",
            "keepLines",
            "pageBreakBefore",
            "suppressAutoHyphens",
            "suppressLineNumbers",
            "framePr",
            "shd",
        ];
        let mut props: Vec<OoxmlProperty> = self
            .base_p_pr
            .iter()
            .filter(|p| !MANAGED_PPR.contains(&p.local_name.as_str()))
            .cloned()
            .collect();

        props.push(OoxmlProperty::val("jc", alignment));
        self.append_paragraph_spacing_indent(&mut props, space_before_pt, space_after_pt, cat)?;
        let p = &self.para;
        if let Some(lvl) = p.outline_level {
            let val = lvl.saturating_sub(1).min(8).to_string();
            props.push(OoxmlProperty::val("outlineLvl", &val));
        }
        if p.bidi {
            props.push(OoxmlProperty::flag("bidi"));
        }
        if p.contextual_spacing {
            props.push(OoxmlProperty::flag("contextualSpacing"));
        }
        props.push(OoxmlProperty::val(
            "widowControl",
            if p.widow_control { "1" } else { "0" },
        ));
        if p.keep_next {
            props.push(OoxmlProperty::flag("keepNext"));
        }
        if p.keep_lines {
            props.push(OoxmlProperty::flag("keepLines"));
        }
        if p.page_break_before {
            props.push(OoxmlProperty::flag("pageBreakBefore"));
        }
        if p.suppress_auto_hyphens {
            props.push(OoxmlProperty::flag("suppressAutoHyphens"));
        }
        if p.suppress_line_numbers {
            props.push(OoxmlProperty::flag("suppressLineNumbers"));
        }
        if let Some(frame_prop) = self.frame.to_frame_pr_prop(cat)? {
            props.push(frame_prop);
        }
        let shd = normalize_hex_or_auto(&self.borders.shading_fill, true, cat)?
            .unwrap_or_else(|| "clear".to_owned());
        if shd != "clear" && shd != "auto" {
            props.push(OoxmlProperty::with_attrs(
                "shd",
                [("val", "clear"), ("color", "auto"), ("fill", shd.as_str())],
            ));
        }
        Ok(props)
    }

    fn append_paragraph_spacing_indent(
        &self,
        props: &mut Vec<OoxmlProperty>,
        space_before_pt: &str,
        space_after_pt: &str,
        cat: &Catalog,
    ) -> Result<(), String> {
        let before = parse_bounded_length_pt(space_before_pt, LengthUnit::Pt, 0.0, 1584.0, cat)?;
        let after = parse_bounded_length_pt(space_after_pt, LengthUnit::Pt, 0.0, 1584.0, cat)?;
        let b_tw = ((before * 20.0).round() as i32).to_string();
        let a_tw = ((after * 20.0).round() as i32).to_string();
        let (line_tw, line_rule) = if self.para.line_rule == "multiple" {
            let mult = self
                .para
                .line_value_text
                .trim()
                .parse::<f64>()
                .unwrap_or(1.15)
                .clamp(0.25, 132.0);
            (((mult * 240.0).round() as i32).to_string(), "auto")
        } else {
            let pt = parse_bounded_length_pt(
                &self.para.line_value_text,
                LengthUnit::Pt,
                1.0,
                1584.0,
                cat,
            )?;
            (
                ((pt * 20.0).round() as i32).to_string(),
                self.para.line_rule.as_str(),
            )
        };
        props.push(OoxmlProperty::with_attrs(
            "spacing",
            [
                ("before", b_tw.as_str()),
                ("after", a_tw.as_str()),
                ("line", line_tw.as_str()),
                ("lineRule", line_rule),
            ],
        ));

        let l_tw = ((parse_bounded_length_pt(
            &self.para.left_indent_pt,
            LengthUnit::Pt,
            -1584.0,
            1584.0,
            cat,
        )? * 20.0)
            .round() as i32)
            .to_string();
        let r_tw = ((parse_bounded_length_pt(
            &self.para.right_indent_pt,
            LengthUnit::Pt,
            -1584.0,
            1584.0,
            cat,
        )? * 20.0)
            .round() as i32)
            .to_string();
        let sp_tw = ((parse_bounded_length_pt(
            &self.para.special_by_pt,
            LengthUnit::Pt,
            0.0,
            1584.0,
            cat,
        )? * 20.0)
            .round() as i32)
            .to_string();
        let mut ind_attrs = vec![("left", l_tw.as_str()), ("right", r_tw.as_str())];
        if self.para.special_indent == "firstLine" {
            ind_attrs.push(("firstLine", sp_tw.as_str()));
        } else if self.para.special_indent == "hanging" {
            ind_attrs.push(("hanging", sp_tw.as_str()));
        }
        props.push(OoxmlProperty::with_attrs("ind", ind_attrs));
        Ok(())
    }

    /// Inserts `pBorders`, `pTabs`, `pNumPr`/`numberingPreset`, and `shortcut` into a command payload.
    pub fn insert_command_fields(
        &self,
        kind: StyleKind,
        obj: &mut Map<String, Value>,
        is_create: bool,
    ) -> Result<(), String> {
        if kind != StyleKind::Character && (self.borders.dirty || (is_create && self.borders.preset_kind(kind) != StyleBorderPreset::None)) {
            let writes = self.borders.to_p_border_writes()?;
            let arr: Vec<Value> = writes
                .iter()
                .map(|w| {
                    json!({
                        "edge": w.edge.as_wml_local(),
                        "val": w.val,
                        "sizeEighthsPt": w.size_eighths_pt,
                        "spacePt": w.space_pt,
                        "color": w.color,
                    })
                })
                .collect();
            obj.insert("pBorders".to_owned(), Value::Array(arr));
        }

        if kind != StyleKind::Character && (self.tabs_dirty || (is_create && !self.tabs.is_empty())) {
            let tabs_json: Vec<Value> = self
                .tabs
                .iter()
                .map(|t| {
                    json!({
                        "positionTwips": t.position_twips,
                        "alignment": t.alignment.as_wml_str(),
                        "leader": t.leader.as_wml_str(),
                    })
                })
                .collect();
            obj.insert("pTabs".to_owned(), Value::Array(tabs_json));
        }

        if kind != StyleKind::Character && self.numbering.dirty {
            match self.numbering.mode {
                StyleNumberingMode::Inherit => {
                    obj.insert("pNumPr".to_owned(), Value::Null);
                }
                StyleNumberingMode::Remove => {
                    obj.insert("pNumPr".to_owned(), json!({ "numId": "0", "ilvl": 0 }));
                }
                StyleNumberingMode::Existing => {
                    if self.numbering.existing_num_id.is_empty() {
                        return Err("select a numbering list or choose Preset".to_owned());
                    }
                    obj.insert(
                        "pNumPr".to_owned(),
                        json!({
                            "numId": self.numbering.existing_num_id,
                            "ilvl": self.numbering.ilvl,
                        }),
                    );
                }
                StyleNumberingMode::Preset => {
                    obj.insert(
                        "numberingPreset".to_owned(),
                        json!({
                            "preset": self.numbering.preset_id,
                            "ilvl": self.numbering.ilvl,
                        }),
                    );
                }
            }
        }

        if self.shortcut.dirty {
            match self.shortcut.shortcut {
                Some(chord) => {
                    obj.insert("shortcut".to_owned(), json!(chord));
                }
                None => {
                    obj.insert("shortcut".to_owned(), Value::Null);
                }
            }
        }
        Ok(())
    }

    /// Generates a concise Word-style formatting description string for the preview summary.
    #[must_use]
    pub fn human_summary(
        &self,
        kind: StyleKind,
        font_family: &str,
        font_size_pt: &str,
        bold: bool,
        italic: bool,
    ) -> String {
        let mut parts = vec![format!(
            "{} {}",
            if font_family.trim().is_empty() {
                "Default"
            } else {
                font_family.trim()
            },
            font_size_pt.trim()
        )];
        if bold {
            parts.push("Bold".to_owned());
        }
        if italic {
            parts.push("Italic".to_owned());
        }
        if self.font.underline != "none" {
            parts.push(format!("Underline ({})", self.font.underline));
        }
        if self.font.hidden {
            parts.push("Hidden".to_owned());
        }
        if !self.language.lang.trim().is_empty() {
            parts.push(self.language.lang.trim().to_owned());
        }
        if kind != StyleKind::Character {
            if self.borders.preset_kind(kind) != StyleBorderPreset::None {
                parts.push("Borders".to_owned());
            }
            if !self.tabs.is_empty() {
                parts.push(format!("{} tab(s)", self.tabs.len()));
            }
            if self.frame.enabled {
                parts.push("Frame".to_owned());
            }
            match self.numbering.mode {
                StyleNumberingMode::Existing | StyleNumberingMode::Preset => {
                    parts.push(format!("List lvl {}", self.numbering.ilvl + 1));
                }
                StyleNumberingMode::Remove => parts.push("No numbering".to_owned()),
                StyleNumberingMode::Inherit => {}
            }
        }
        if let Some(chord) = self.shortcut.shortcut {
            parts.push(format!(
                "Key: {}",
                format_chord(current_key_platform(), chord)
            ));
        }
        parts.join(" · ")
    }
}

/// Syncs all `style_fmt.*` persistent `InputState` values when entering a sub-editor.
pub(super) fn sync_style_fmt_inputs(
    ws: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    sub: StyleSubEditor,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    let (fam, sz, col, before, after, fmt) = match target {
        StyleEditorHostKind::New => {
            let st = &ws.dialog_host.new_style;
            (
                st.font_family.clone(),
                st.font_size_pt.clone(),
                st.color_hex.clone(),
                st.space_before_pt.clone(),
                st.space_after_pt.clone(),
                st.format.clone(),
            )
        }
        StyleEditorHostKind::Modify => {
            let st = &ws.dialog_host.modify_style;
            (
                st.font_family.clone(),
                st.font_size_pt.clone(),
                st.color_hex.clone(),
                st.space_before_pt.clone(),
                st.space_after_pt.clone(),
                st.format.clone(),
            )
        }
    };
    match sub {
        StyleSubEditor::Font => {
            super::sync_input_pair(ws, "style_fmt.font_family", &fam, "", window, cx);
            super::sync_input_pair(ws, "style_fmt.font_size", &sz, "11 pt", window, cx);
            super::sync_input_pair(ws, "style_fmt.font_color", &col, "auto", window, cx);
            super::sync_input_pair(
                ws,
                "style_fmt.ul_color",
                &fmt.font.underline_color,
                "auto",
                window,
                cx,
            );
            super::sync_input_pair(
                ws,
                "style_fmt.spacing",
                &fmt.font.spacing_pt,
                "0 pt",
                window,
                cx,
            );
            super::sync_input_pair(ws, "style_fmt.scale", &fmt.font.scale_pct, "100", window, cx);
            super::sync_input_pair(
                ws,
                "style_fmt.position",
                &fmt.font.position_pt,
                "0 pt",
                window,
                cx,
            );
            super::sync_input_pair(ws, "style_fmt.kern", &fmt.font.kern_pt, "0 pt", window, cx);
        }
        StyleSubEditor::Paragraph => {
            super::sync_input_pair(ws, "style_fmt.p_before", &before, "0 pt", window, cx);
            super::sync_input_pair(ws, "style_fmt.p_after", &after, "8 pt", window, cx);
            super::sync_input_pair(
                ws,
                "style_fmt.p_line",
                &fmt.para.line_value_text,
                "1.15",
                window,
                cx,
            );
            super::sync_input_pair(
                ws,
                "style_fmt.p_left",
                &fmt.para.left_indent_pt,
                "0 pt",
                window,
                cx,
            );
            super::sync_input_pair(
                ws,
                "style_fmt.p_right",
                &fmt.para.right_indent_pt,
                "0 pt",
                window,
                cx,
            );
            super::sync_input_pair(
                ws,
                "style_fmt.p_special",
                &fmt.para.special_by_pt,
                "0 pt",
                window,
                cx,
            );
        }
        StyleSubEditor::Tabs => {
            super::sync_input_pair(
                ws,
                "style_fmt.tab_pos",
                &fmt.tab_pos_text,
                "1.27 cm",
                window,
                cx,
            );
        }
        StyleSubEditor::Border => {
            super::sync_input_pair(
                ws,
                "style_fmt.bdr_color",
                &fmt.borders.brush_color,
                "000000",
                window,
                cx,
            );
            super::sync_input_pair(
                ws,
                "style_fmt.bdr_space",
                &fmt.borders.brush_space_pt,
                "4",
                window,
                cx,
            );
            super::sync_input_pair(
                ws,
                "style_fmt.shd_fill",
                &fmt.borders.shading_fill,
                "clear",
                window,
                cx,
            );
        }
        StyleSubEditor::Language => {
            super::sync_input_pair(
                ws,
                "style_fmt.lang_val",
                &fmt.language.lang,
                "en-US",
                window,
                cx,
            );
            super::sync_input_pair(
                ws,
                "style_fmt.lang_ea",
                &fmt.language.east_asia,
                "",
                window,
                cx,
            );
            super::sync_input_pair(
                ws,
                "style_fmt.lang_bidi",
                &fmt.language.bidi,
                "",
                window,
                cx,
            );
        }
        StyleSubEditor::Frame => {
            super::sync_input_pair(ws, "style_fmt.frame_w", &fmt.frame.w_pt, "144 pt", window, cx);
            super::sync_input_pair(ws, "style_fmt.frame_h", &fmt.frame.h_pt, "0 pt", window, cx);
            super::sync_input_pair(ws, "style_fmt.frame_x", &fmt.frame.x_pt, "0 pt", window, cx);
            super::sync_input_pair(ws, "style_fmt.frame_y", &fmt.frame.y_pt, "0 pt", window, cx);
            super::sync_input_pair(
                ws,
                "style_fmt.frame_hspace",
                &fmt.frame.h_space_pt,
                "9 pt",
                window,
                cx,
            );
            super::sync_input_pair(
                ws,
                "style_fmt.frame_vspace",
                &fmt.frame.v_space_pt,
                "0 pt",
                window,
                cx,
            );
        }
        StyleSubEditor::Numbering | StyleSubEditor::ShortcutKey => {}
    }
}

/// Applies edits from `style_fmt.*` inputs into the currently open style editor draft.
pub(super) fn apply_style_fmt_input(
    h: &mut DialogHost,
    key: &str,
    val: String,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    if h.new_style.active_sub_editor.is_some() {
        apply_style_fmt_input_to_target(
            StyleFmtInputTarget {
                font_family: &mut h.new_style.font_family,
                font_size_pt: &mut h.new_style.font_size_pt,
                color_hex: &mut h.new_style.color_hex,
                before_pt: &mut h.new_style.space_before_pt,
                after_pt: &mut h.new_style.space_after_pt,
                fmt: &mut h.new_style.format,
            },
            key,
            val,
        );
        h.new_style.validation_error = None;
        cx.notify();
    } else if h.modify_style.active_sub_editor.is_some() {
        apply_style_fmt_input_to_target(
            StyleFmtInputTarget {
                font_family: &mut h.modify_style.font_family,
                font_size_pt: &mut h.modify_style.font_size_pt,
                color_hex: &mut h.modify_style.color_hex,
                before_pt: &mut h.modify_style.space_before_pt,
                after_pt: &mut h.modify_style.space_after_pt,
                fmt: &mut h.modify_style.format,
            },
            key,
            val,
        );
        h.modify_style.validation_error = None;
        cx.notify();
    }
}

struct StyleFmtInputTarget<'a> {
    font_family: &'a mut String,
    font_size_pt: &'a mut String,
    color_hex: &'a mut String,
    before_pt: &'a mut String,
    after_pt: &'a mut String,
    fmt: &'a mut StyleFormatDraft,
}

fn apply_style_fmt_input_to_target(t: StyleFmtInputTarget<'_>, key: &str, val: String) {
    let StyleFmtInputTarget {
        font_family,
        font_size_pt,
        color_hex,
        before_pt,
        after_pt,
        fmt,
    } = t;
    match key {
        "style_fmt.font_family" => *font_family = val,
        "style_fmt.font_size" => *font_size_pt = val,
        "style_fmt.font_color" => *color_hex = val,
        "style_fmt.ul_color" => fmt.font.underline_color = val,
        "style_fmt.spacing" => fmt.font.spacing_pt = val,
        "style_fmt.scale" => fmt.font.scale_pct = val,
        "style_fmt.position" => fmt.font.position_pt = val,
        "style_fmt.kern" => fmt.font.kern_pt = val,
        "style_fmt.p_before" => *before_pt = val,
        "style_fmt.p_after" => *after_pt = val,
        "style_fmt.p_line" => fmt.para.line_value_text = val,
        "style_fmt.p_left" => fmt.para.left_indent_pt = val,
        "style_fmt.p_right" => fmt.para.right_indent_pt = val,
        "style_fmt.p_special" => fmt.para.special_by_pt = val,
        "style_fmt.tab_pos" => fmt.tab_pos_text = val,
        "style_fmt.bdr_color" => fmt.borders.brush_color = val,
        "style_fmt.bdr_space" => fmt.borders.brush_space_pt = val,
        "style_fmt.shd_fill" => {
            fmt.borders.shading_fill = val;
            fmt.borders.dirty = true;
        }
        "style_fmt.lang_val" => fmt.language.lang = val,
        "style_fmt.lang_ea" => fmt.language.east_asia = val,
        "style_fmt.lang_bidi" => fmt.language.bidi = val,
        "style_fmt.frame_w" => fmt.frame.w_pt = val,
        "style_fmt.frame_h" => fmt.frame.h_pt = val,
        "style_fmt.frame_x" => fmt.frame.x_pt = val,
        "style_fmt.frame_y" => fmt.frame.y_pt = val,
        "style_fmt.frame_hspace" => fmt.frame.h_space_pt = val,
        "style_fmt.frame_vspace" => fmt.frame.v_space_pt = val,
        _ => {}
    }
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
    format: &'a mut StyleFormatDraft,
    active_sub_editor: &'a mut Option<StyleSubEditor>,
    sub_editor_snapshot: &'a mut Option<StyleFormatSnapshot>,
    validation_error: &'a mut Option<String>,
}

fn mutate_host_target<R>(
    view: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    f: impl FnOnce(StyleTargetMut<'_>) -> R,
) -> R {
    match target {
        StyleEditorHostKind::New => {
            let s = &mut view.dialog_host.new_style;
            f(StyleTargetMut {
                kind: s.kind,
                font_family: &mut s.font_family,
                font_size_pt: &mut s.font_size_pt,
                bold: &mut s.bold,
                italic: &mut s.italic,
                color_hex: &mut s.color_hex,
                alignment: &mut s.alignment,
                space_before_pt: &mut s.space_before_pt,
                space_after_pt: &mut s.space_after_pt,
                format: &mut s.format,
                active_sub_editor: &mut s.active_sub_editor,
                sub_editor_snapshot: &mut s.sub_editor_snapshot,
                validation_error: &mut s.validation_error,
            })
        }
        StyleEditorHostKind::Modify => {
            let s = &mut view.dialog_host.modify_style;
            f(StyleTargetMut {
                kind: s.kind,
                font_family: &mut s.font_family,
                font_size_pt: &mut s.font_size_pt,
                bold: &mut s.bold,
                italic: &mut s.italic,
                color_hex: &mut s.color_hex,
                alignment: &mut s.alignment,
                space_before_pt: &mut s.space_before_pt,
                space_after_pt: &mut s.space_after_pt,
                format: &mut s.format,
                active_sub_editor: &mut s.active_sub_editor,
                sub_editor_snapshot: &mut s.sub_editor_snapshot,
                validation_error: &mut s.validation_error,
            })
        }
    }
}

fn render_str_dropdown(
    id: impl Into<gpui_kit::ElementId>,
    options: &[(String, String)],
    selected: &str,
    width_px: f32,
    on_select: impl Fn(&str, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let labels: Vec<String> = options.iter().map(|(_, lbl)| lbl.clone()).collect();
    let values: Vec<String> = options.iter().map(|(val, _)| val.clone()).collect();
    let sel_idx = options.iter().position(|(val, _)| val == selected);
    render_dropdown_index_selector(
        id,
        &labels,
        sel_idx,
        width_px,
        move |idx, window, app| {
            if let Some(val) = values.get(idx) {
                on_select(val.as_str(), window, app);
            }
        },
        cx,
    )
}

pub(super) fn open_style_sub_editor(
    view: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    sub: StyleSubEditor,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    mutate_host_target(view, target, |t| {
        *t.sub_editor_snapshot = Some(StyleFormatSnapshot {
            font_family: t.font_family.clone(),
            font_size_pt: t.font_size_pt.clone(),
            bold: *t.bold,
            italic: *t.italic,
            color_hex: t.color_hex.clone(),
            alignment: t.alignment.clone(),
            space_before_pt: t.space_before_pt.clone(),
            space_after_pt: t.space_after_pt.clone(),
            format: t.format.clone(),
        });
        t.format.shortcut.capturing = false;
        *t.active_sub_editor = Some(sub);
        *t.validation_error = None;
    });
    sync_style_fmt_inputs(view, target, sub, window, cx);
    cx.notify();
}

pub(super) fn cancel_style_sub_editor(
    view: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) -> bool {
    let handled = mutate_host_target(view, target, |t| {
        let Some(sub) = *t.active_sub_editor else {
            return false;
        };
        if sub == StyleSubEditor::ShortcutKey && t.format.shortcut.capturing {
            t.format.shortcut.capturing = false;
            return true;
        }
        if let Some(prev) = t.sub_editor_snapshot.take() {
            *t.font_family = prev.font_family;
            *t.font_size_pt = prev.font_size_pt;
            *t.bold = prev.bold;
            *t.italic = prev.italic;
            *t.color_hex = prev.color_hex;
            *t.alignment = prev.alignment;
            *t.space_before_pt = prev.space_before_pt;
            *t.space_after_pt = prev.space_after_pt;
            *t.format = prev.format;
        }
        *t.active_sub_editor = None;
        *t.validation_error = None;
        true
    });
    if handled {
        sync_parent_style_inputs(view, target, window, cx);
        cx.notify();
    }
    handled
}

pub(super) fn confirm_style_sub_editor(
    view: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) -> bool {
    let locale = view.state.session.locale();
    let cat = catalog(locale);
    let active = match target {
        StyleEditorHostKind::New => view.dialog_host.new_style.active_sub_editor,
        StyleEditorHostKind::Modify => view.dialog_host.modify_style.active_sub_editor,
    };
    let Some(sub) = active else {
        return false;
    };
    let res = mutate_host_target(view, target, |mut t| {
        let check = validate_sub_editor_draft(sub, &mut t, cat);
        match check {
            Ok(()) => {
                t.format.shortcut.capturing = false;
                *t.active_sub_editor = None;
                *t.sub_editor_snapshot = None;
                *t.validation_error = None;
                Ok(())
            }
            Err(msg) => {
                *t.validation_error = Some(msg);
                Err(())
            }
        }
    });
    if res.is_ok() {
        sync_parent_style_inputs(view, target, window, cx);
    }
    cx.notify();
    true
}

fn validate_sub_editor_draft(
    sub: StyleSubEditor,
    t: &mut StyleTargetMut<'_>,
    cat: &Catalog,
) -> Result<(), String> {
    match sub {
        StyleSubEditor::Font | StyleSubEditor::Language => {
            let _ = t.format.build_r_pr(
                StyleRunPropInput {
                    kind: t.kind,
                    font_family: t.font_family,
                    font_size_pt: t.font_size_pt,
                    bold: *t.bold,
                    italic: *t.italic,
                    color_hex: t.color_hex,
                },
                cat,
            )?;
        }
        StyleSubEditor::Paragraph | StyleSubEditor::Frame => {
            let _ = t
                .format
                .build_p_pr(t.alignment, t.space_before_pt, t.space_after_pt, cat)?;
        }
        StyleSubEditor::Border => {
            let _ = t.format.borders.current_brush(cat)?;
            let _ = t.format.borders.to_p_border_writes()?;
            let _ = normalize_hex_or_auto(&t.format.borders.shading_fill, true, cat)?;
        }
        StyleSubEditor::Tabs => {}
        StyleSubEditor::Numbering => {
            if t.format.numbering.dirty
                && t.format.numbering.mode == StyleNumberingMode::Existing
                && t.format.numbering.existing_num_id.is_empty()
            {
                return Err(cat.translate("dialogs.validation.invalidNumber"));
            }
        }
        StyleSubEditor::ShortcutKey => {
            if let Some(pending) = t.format.shortcut.pending_chord
                && t.format.shortcut.shortcut != Some(pending)
                && t.format.shortcut.capturing
            {
                t.format.shortcut.shortcut = Some(pending);
                t.format.shortcut.dirty = true;
            }
        }
    }
    Ok(())
}

fn sync_parent_style_inputs(
    view: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    match target {
        StyleEditorHostKind::New => {
            let sz = view.dialog_host.new_style.font_size_pt.clone();
            let bef = view.dialog_host.new_style.space_before_pt.clone();
            let aft = view.dialog_host.new_style.space_after_pt.clone();
            view.dialog_host.set_input_text("style.new_size", &sz, window, cx);
            view.dialog_host.set_input_text("style.new_before", &bef, window, cx);
            view.dialog_host.set_input_text("style.new_after", &aft, window, cx);
        }
        StyleEditorHostKind::Modify => view.dialog_host.sync_modify_style_inputs(window, cx),
    }
}

/// Builds the footer-left `"Format ▾"` button with the 8 Word-parity style formatting items.
pub(super) fn build_format_menu_button(
    target: StyleEditorHostKind,
    kind: StyleKind,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let pfx = target.id_prefix();
    let label = cat.translate("stylesDialog.formatMenu");
    let menu_items: Vec<(StyleSubEditor, String, bool)> = StyleSubEditor::ALL
        .iter()
        .map(|&item| {
            let disabled = item.is_paragraph_only() && kind == StyleKind::Character;
            let txt = ensure_menu_ellipsis(cat.translate(item.menu_label_key()));
            (item, txt, disabled)
        })
        .collect();
    Button::new(SharedString::from(format!("{pfx}-btn")))
        .outline()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(label)
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            for (item, txt, disabled) in &menu_items {
                let sub = *item;
                let w = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(txt.clone())
                        .disabled(*disabled)
                        .on_click(move |_, window, app| {
                            let _ = w.update(app, |view, cx| {
                                open_style_sub_editor(view, target, sub, window, cx);
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

/// Builds the full dialog footer `[Format ▾] ... [Cancel] [OK]`.
pub(super) fn build_style_editor_footer_with_format(
    target: StyleEditorHostKind,
    kind: StyleKind,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .child(build_format_menu_button(target, kind, weak, cat, cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .child(
                    Button::new("style-editor-cancel")
                        .outline()
                        .label(cat.translate("common.cancel"))
                        .on_click(move |_, w, a| on_cancel(w, a)),
                )
                .child(
                    Button::new("style-editor-ok")
                        .primary()
                        .label(cat.translate("dialogs.paragraph.ok"))
                        .on_click(move |_, w, a| on_ok(w, a)),
                ),
        )
        .into_any_element()
}

struct QuickFmtSnap<'a> {
    kind: StyleKind,
    style_id: &'a str,
    bold: bool,
    italic: bool,
    alignment: &'a str,
    format: &'a StyleFormatDraft,
    err: Option<&'a str>,
}

/// Renders the active inline sub-editor (`(body, footer)`), replacing parent Style Editor content while open.
pub(super) fn build_active_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    sub: StyleSubEditor,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let snap = match target {
        StyleEditorHostKind::New => {
            let s = &ws.dialog_host.new_style;
            QuickFmtSnap {
                kind: s.kind,
                style_id: s.style_id.as_str(),
                bold: s.bold,
                italic: s.italic,
                alignment: s.alignment.as_str(),
                format: &s.format,
                err: s.validation_error.as_deref(),
            }
        }
        StyleEditorHostKind::Modify => {
            let s = &ws.dialog_host.modify_style;
            QuickFmtSnap {
                kind: s.kind,
                style_id: s.style_id.as_str(),
                bold: s.bold,
                italic: s.italic,
                alignment: s.alignment.as_str(),
                format: &s.format,
                err: s.validation_error.as_deref(),
            }
        }
    };

    let mut body = Vec::new();
    body.push(section_heading(cat.translate(sub.menu_label_key()), cx));
    body.extend(error_banner(snap.err, cx));

    let items = match sub {
        StyleSubEditor::Font => build_font_sub_editor(ws, target, &snap, &weak, cat, cx),
        StyleSubEditor::Paragraph => {
            build_para_sub_editor(ws, target, snap.alignment, &snap.format.para, &weak, cat, cx)
        }
        StyleSubEditor::Tabs => build_tabs_sub_editor(ws, target, snap.format, &weak, cat, cx),
        StyleSubEditor::Border => build_border_sub_editor(
            ws,
            target,
            snap.kind,
            &snap.format.borders,
            &weak,
            cat,
            cx,
        ),
        StyleSubEditor::Language => {
            build_language_sub_editor(ws, target, &snap.format.language, &weak, cat, cx)
        }
        StyleSubEditor::Frame => build_frame_sub_editor(ws, target, &snap.format.frame, &weak, cat, cx),
        StyleSubEditor::Numbering => {
            build_numbering_sub_editor(target, &snap.format.numbering, &weak, cat, cx)
        }
        StyleSubEditor::ShortcutKey => build_shortcut_sub_editor(
            ws,
            target,
            snap.style_id,
            &snap.format.shortcut,
            &weak,
            cat,
            cx,
        ),
    };

    let scroll = v_flex()
        .id("style-sub-editor-scroll")
        .flex_1()
        .min_h(px(0.0))
        .max_h(px(480.0))
        .w_full()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_2()
        .children(items)
        .into_any_element();
    body.push(scroll);

    let w_cancel = weak.clone();
    let w_ok = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .justify_flex_end()
        .gap_2()
        .child(
            Button::new("style-sub-cancel")
                .outline()
                .label(cat.translate("common.cancel"))
                .on_click(move |_, window, app| {
                    let _ = w_cancel.update(app, |view, cx| {
                        let _ = cancel_style_sub_editor(view, target, window, cx);
                    });
                }),
        )
        .child(
            Button::new("style-sub-ok")
                .primary()
                .label(cat.translate("dialogs.paragraph.ok"))
                .on_click(move |_, window, app| {
                    let _ = w_ok.update(app, |view, cx| {
                        let _ = confirm_style_sub_editor(view, target, window, cx);
                    });
                }),
        )
        .into_any_element();
    (body, footer)
}

fn build_font_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    snap: &QuickFmtSnap<'_>,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let bold = snap.bold;
    let italic = snap.italic;
    let font = &snap.format.font;
    let host = &ws.dialog_host;
    let mut items = Vec::new();

    items.push(form_grid_pair(
        form_row(
            cat.translate("revisions.formattingDetails.fontFamily"),
            input_control_full_width(host, "style_fmt.font_family"),
            cx,
        ),
        form_row(
            cat.translate("revisions.formattingDetails.fontSize"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "style_fmt.font_size",
                    kind: StepperValueKind::FontSizePt,
                    system: MeasurementSystem::Metric,
                    width_px: 150.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("formattingBar.fontColor"),
            input_control_full_width(host, "style_fmt.font_color"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFont.underlineColor"),
            input_control_full_width(host, "style_fmt.ul_color"),
            cx,
        ),
        cx,
    ));

    let ul_opts = [
        ("none".to_owned(), cat.translate("revisions.formattingDetails.none")),
        ("single".to_owned(), cat.translate("revisions.formattingDetails.single")),
        ("double".to_owned(), cat.translate("revisions.formattingDetails.double")),
        ("dotted".to_owned(), cat.translate("stylesDialog.fmtBorder.dotted")),
        ("dash".to_owned(), cat.translate("stylesDialog.fmtBorder.dashed")),
        ("wave".to_owned(), cat.translate("dialogs.insertShape.presetWave")),
    ];
    let w_ul = weak.clone();
    let hl_opts = build_highlight_options(cat);
    let w_hl = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("formattingBar.underline"),
            render_str_dropdown(
                "style-fmt-ul",
                &ul_opts,
                &font.underline,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_ul.update(app, |view, cx| {
                        mutate_host_target(view, target, |t| {
                            t.format.font.underline = next_s;
                        });
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFont.highlight"),
            render_str_dropdown(
                "style-fmt-hl",
                &hl_opts,
                &font.highlight,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_hl.update(app, |view, cx| {
                        mutate_host_target(view, target, |t| {
                            t.format.font.highlight = next_s;
                        });
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    let w_b = weak.clone();
    let w_i = weak.clone();
    let w_s = weak.clone();
    let w_ds = weak.clone();
    let w_cap = weak.clone();
    let w_sc = weak.clone();
    let w_sup = weak.clone();
    let w_sub = weak.clone();
    let w_hid = weak.clone();

    items.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_3()
            .child(render_checkbox_line("sfmt-bold", cat.translate("formattingBar.bold"), bold, move |c, _, app| {
                let _ = w_b.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| *t.bold = *c);
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-ital", cat.translate("formattingBar.italic"), italic, move |c, _, app| {
                let _ = w_i.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| *t.italic = *c);
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-strike", cat.translate("formattingBar.strikethrough"), font.strike, move |c, _, app| {
                let _ = w_s.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| t.format.font.strike = *c);
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-dstrike", cat.translate("dialogs.font.doubleStrike"), font.double_strike, move |c, _, app| {
                let _ = w_ds.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| t.format.font.double_strike = *c);
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-caps", cat.translate("dialogs.font.allCaps"), font.caps, move |c, _, app| {
                let _ = w_cap.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| {
                        t.format.font.caps = *c;
                        if *c { t.format.font.small_caps = false; }
                    });
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-scaps", cat.translate("dialogs.font.smallCaps"), font.small_caps, move |c, _, app| {
                let _ = w_sc.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| {
                        t.format.font.small_caps = *c;
                        if *c { t.format.font.caps = false; }
                    });
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-sup", cat.translate("formattingBar.superscript"), font.superscript, move |c, _, app| {
                let _ = w_sup.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| {
                        t.format.font.superscript = *c;
                        if *c { t.format.font.subscript = false; }
                    });
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-sub", cat.translate("formattingBar.subscript"), font.subscript, move |c, _, app| {
                let _ = w_sub.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| {
                        t.format.font.subscript = *c;
                        if *c { t.format.font.superscript = false; }
                    });
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-hid", cat.translate("stylesDialog.fmtFont.hidden"), font.hidden, move |c, _, app| {
                let _ = w_hid.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| t.format.font.hidden = *c);
                    cx.notify();
                });
            }))
            .into_any_element(),
    );

    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.font.letterSpacing"),
            input_control_full_width(host, "style_fmt.spacing"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.font.charScale"),
            input_control_full_width(host, "style_fmt.scale"),
            cx,
        ),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.font.position"),
            input_control_full_width(host, "style_fmt.position"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.font.kerningThreshold"),
            input_control_full_width(host, "style_fmt.kern"),
            cx,
        ),
        cx,
    ));

    let _ = text_color_swatches();
    items
}

fn build_highlight_options(cat: &Catalog) -> Vec<(String, String)> {
    let mut opts = vec![("none".to_owned(), cat.translate("dialogs.paragraph.specialNone"))];
    for sw in highlight_color_swatches() {
        opts.push((sw.payload.to_owned(), cat.translate(sw.label_key)));
    }
    opts
}

fn build_para_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    align: &str,
    para: &StyleParagraphExtDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let mut items = Vec::new();
    let align_opts = [
        ("left".to_owned(), cat.translate("dialogs.paragraph.alignLeft")),
        ("center".to_owned(), cat.translate("dialogs.paragraph.alignCenter")),
        ("right".to_owned(), cat.translate("dialogs.paragraph.alignRight")),
        ("both".to_owned(), cat.translate("dialogs.paragraph.alignJustify")),
    ];
    let outline_opts = build_outline_options(cat);
    let w_al = weak.clone();
    let w_ol = weak.clone();
    let ol_cur = para.outline_level.map_or_else(|| "body".to_owned(), |l| l.to_string());
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.paragraph.alignment"),
            render_str_dropdown(
                "sfmt-para-align",
                &align_opts,
                align,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_al.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| *t.alignment = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("styleInspector.outlineLevel"),
            render_str_dropdown(
                "sfmt-para-outline",
                &outline_opts,
                &ol_cur,
                160.0,
                move |next, _, app| {
                    let next_s = next.parse::<u8>().ok().filter(|n| (1..=9).contains(n));
                    let _ = w_ol.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.outline_level = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("revisions.formattingDetails.leftIndent"),
            input_control_full_width(host, "style_fmt.p_left"),
            cx,
        ),
        form_row(
            cat.translate("revisions.formattingDetails.rightIndent"),
            input_control_full_width(host, "style_fmt.p_right"),
            cx,
        ),
        cx,
    ));

    let sp_opts = [
        ("none".to_owned(), cat.translate("dialogs.paragraph.specialNone")),
        ("firstLine".to_owned(), cat.translate("dialogs.paragraph.specialFirstLine")),
        ("hanging".to_owned(), cat.translate("dialogs.paragraph.specialHanging")),
    ];
    let w_sp = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.paragraph.special"),
            render_str_dropdown(
                "sfmt-para-special",
                &sp_opts,
                &para.special_indent,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_sp.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.special_indent = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.paragraph.by"),
            input_control_full_width(host, "style_fmt.p_special"),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.paragraph.spaceBefore"),
            input_control_full_width(host, "style_fmt.p_before"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.paragraph.spaceAfter"),
            input_control_full_width(host, "style_fmt.p_after"),
            cx,
        ),
        cx,
    ));

    let lr_opts = [
        ("multiple".to_owned(), cat.translate("dialogs.paragraph.ruleMultiple")),
        ("atLeast".to_owned(), cat.translate("dialogs.paragraph.ruleAtLeast")),
        ("exact".to_owned(), cat.translate("dialogs.paragraph.ruleExactly")),
    ];
    let w_lr = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.paragraph.lineSpacing"),
            render_str_dropdown(
                "sfmt-para-linerule",
                &lr_opts,
                &para.line_rule,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_lr.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.line_rule = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.paragraph.at"),
            input_control_full_width(host, "style_fmt.p_line"),
            cx,
        ),
        cx,
    ));

    let w_c = weak.clone();
    let w_w = weak.clone();
    let w_kn = weak.clone();
    let w_kl = weak.clone();
    let w_pb = weak.clone();
    let w_hy = weak.clone();
    let w_ln = weak.clone();
    let w_rtl = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_3()
            .child(render_checkbox_line("sfmt-ctx", cat.translate("dialogs.paragraph.contextualSpacing"), para.contextual_spacing, move |c, _, app| {
                let _ = w_c.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| t.format.para.contextual_spacing = *c);
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-widow", cat.translate("dialogs.paragraph.widowControl"), para.widow_control, move |c, _, app| {
                let _ = w_w.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| t.format.para.widow_control = *c);
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-knext", cat.translate("dialogs.paragraph.keepNext"), para.keep_next, move |c, _, app| {
                let _ = w_kn.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| t.format.para.keep_next = *c);
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-klines", cat.translate("dialogs.paragraph.keepLines"), para.keep_lines, move |c, _, app| {
                let _ = w_kl.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| t.format.para.keep_lines = *c);
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-pbb", cat.translate("dialogs.paragraph.pageBreakBefore"), para.page_break_before, move |c, _, app| {
                let _ = w_pb.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| t.format.para.page_break_before = *c);
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-hyp", cat.translate("dialogs.hyphenation.suppressParagraph"), para.suppress_auto_hyphens, move |c, _, app| {
                let _ = w_hy.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| t.format.para.suppress_auto_hyphens = *c);
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-lnum", cat.translate("dialogs.paragraph.suppressLineNumbers"), para.suppress_line_numbers, move |c, _, app| {
                let _ = w_ln.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| t.format.para.suppress_line_numbers = *c);
                    cx.notify();
                });
            }))
            .child(render_checkbox_line("sfmt-bidi", cat.translate("dialogs.paragraph.directionRtl"), para.bidi, move |c, _, app| {
                let _ = w_rtl.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| t.format.para.bidi = *c);
                    cx.notify();
                });
            }))
            .into_any_element(),
    );

    items
}

fn build_outline_options(cat: &Catalog) -> Vec<(String, String)> {
    let mut out = vec![("body".to_owned(), cat.translate("dialogs.paragraph.outlineBodyText"))];
    for lvl in 1..=9 {
        out.push((lvl.to_string(), format!("Level {lvl}")));
    }
    out
}

fn build_tabs_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    fmt: &StyleFormatDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let mut items = Vec::new();
    let aligns = [
        ("left".to_owned(), cat.translate("dialogs.paragraph.tabAlignLeft")),
        ("center".to_owned(), cat.translate("dialogs.paragraph.tabAlignCenter")),
        ("right".to_owned(), cat.translate("dialogs.paragraph.tabAlignRight")),
        ("decimal".to_owned(), cat.translate("dialogs.paragraph.tabAlignDecimal")),
        ("bar".to_owned(), cat.translate("dialogs.paragraph.tabAlignBar")),
    ];
    let leaders = [
        ("none".to_owned(), cat.translate("dialogs.paragraph.tabNone")),
        ("dot".to_owned(), cat.translate("dialogs.paragraph.tabLeaderDot")),
        ("hyphen".to_owned(), cat.translate("dialogs.paragraph.tabLeaderHyphen")),
        ("underscore".to_owned(), cat.translate("dialogs.paragraph.tabLeaderUnderscore")),
    ];
    let w_al = weak.clone();
    let w_ld = weak.clone();

    items.push(form_row(
        cat.translate("dialogs.paragraph.tabPosition"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "style_fmt.tab_pos",
                kind: StepperValueKind::LengthPt {
                    step_pt: 6.0,
                    min_pt: 0.0,
                    max_pt: 1584.0,
                },
                system: fmt.measurement_system,
                width_px: 160.0,
                cat,
            },
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.paragraph.tabAlignment"),
            render_str_dropdown(
                "sfmt-tab-align",
                &aligns,
                &fmt.tab_alignment,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_al.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.tab_alignment = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.paragraph.tabLeader"),
            render_str_dropdown(
                "sfmt-tab-leader",
                &leaders,
                &fmt.tab_leader,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_ld.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.tab_leader = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    let w_set = weak.clone();
    let w_clr = weak.clone();
    let w_clr_all = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .gap_2()
            .child(
                Button::new("sfmt-tab-set")
                    .small()
                    .primary()
                    .label(cat.translate("dialogs.paragraph.tabAdd"))
                    .on_click(move |_, _, app| {
                        let _ = w_set.update(app, |v, cx| {
                            let c = catalog(v.state.session.locale());
                            mutate_host_target(v, target, |t| {
                                let f = t.format;
                                match parse_bounded_length_pt(
                                    &f.tab_pos_text,
                                    f.measurement_system.default_length_unit(),
                                    0.0,
                                    1584.0,
                                    c,
                                ) {
                                    Ok(pt) => {
                                        let tw = (pt * 20.0).round() as i32;
                                        let al = TabAlignment::from_wml_str(&f.tab_alignment)
                                            .unwrap_or(TabAlignment::Left);
                                        let ld = TabLeader::from_wml_str(&f.tab_leader)
                                            .unwrap_or(TabLeader::None);
                                        f.tabs.retain(|tb| tb.position_twips != tw);
                                        f.tabs.push(StyleTabStopItem {
                                            position_twips: tw,
                                            alignment: al,
                                            leader: ld,
                                        });
                                        f.tabs.sort_by_key(|tb| tb.position_twips);
                                        f.tabs_dirty = true;
                                        *t.validation_error = None;
                                    }
                                    Err(e) => *t.validation_error = Some(e),
                                }
                            });
                            cx.notify();
                        });
                    }),
            )
            .child(
                Button::new("sfmt-tab-clear")
                    .small()
                    .outline()
                    .disabled(fmt.tab_selected_idx.is_none())
                    .label(cat.translate("dialogs.paragraph.tabRemove"))
                    .on_click(move |_, _, app| {
                        let _ = w_clr.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                if let Some(idx) = t.format.tab_selected_idx.take()
                                    && idx < t.format.tabs.len()
                                {
                                    t.format.tabs.remove(idx);
                                    t.format.tabs_dirty = true;
                                }
                            });
                            cx.notify();
                        });
                    }),
            )
            .child(
                Button::new("sfmt-tab-clear-all")
                    .small()
                    .outline()
                    .disabled(fmt.tabs.is_empty())
                    .label(cat.translate("dialogs.paragraph.tabClearAll"))
                    .on_click(move |_, _, app| {
                        let _ = w_clr_all.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                t.format.tabs.clear();
                                t.format.tab_selected_idx = None;
                                t.format.tabs_dirty = true;
                            });
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );

    let unit = fmt.measurement_system.default_length_unit();
    let mut list_inner = v_flex()
        .w_full()
        .min_w_0()
        .max_h(px(160.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1();
    for (idx, stop) in fmt.tabs.iter().enumerate() {
        let selected = fmt.tab_selected_idx == Some(idx);
        let w_row = weak.clone();
        let label = format!(
            "{} — {} ({})",
            format_twips_to_unit_str(f64::from(stop.position_twips), unit),
            stop.alignment.as_wml_str(),
            stop.leader.as_wml_str()
        );
        list_inner = list_inner.child(
            option_pill(
                SharedString::from(format!("sfmt-tab-row-{idx}")),
                label,
                selected,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_row.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| {
                        t.format.tab_selected_idx = Some(idx);
                    });
                    cx.notify();
                });
            }),
        );
    }
    items.push(
        div()
            .w_full()
            .rounded(px(6.0))
            .border_1()
            .border_color(cx.theme().border)
            .child(list_inner)
            .into_any_element(),
    );
    items
}

fn build_border_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    kind: StyleKind,
    b: &StyleBordersDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let mut items = Vec::new();
    let preset = b.preset_kind(kind);

    let w_none = weak.clone();
    let w_box = weak.clone();
    items.push(form_row(
        cat.translate("stylesDialog.fmtBorder.setting"),
        h_flex()
            .flex_row_dir(cx)
            .gap_2()
            .child(
                option_pill(
                    "sfmt-bdr-none",
                    cat.translate("dialogs.paragraph.specialNone"),
                    preset == StyleBorderPreset::None,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_none.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.borders.apply_none();
                            *t.validation_error = None;
                        });
                        cx.notify();
                    });
                }),
            )
            .child(
                option_pill(
                    "sfmt-bdr-box",
                    cat.translate("stylesDialog.fmtBorder.box"),
                    preset == StyleBorderPreset::Box,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_box.update(app, |v, cx| {
                        let c = catalog(v.state.session.locale());
                        mutate_host_target(v, target, |t| {
                            if let Err(e) = t.format.borders.apply_box(t.kind, c) {
                                *t.validation_error = Some(e);
                            } else {
                                *t.validation_error = None;
                            }
                        });
                        cx.notify();
                    });
                }),
            )
            .child(option_pill(
                "sfmt-bdr-custom",
                cat.translate("stylesDialog.fmtBorder.custom"),
                preset == StyleBorderPreset::Custom,
                cx,
            ))
            .into_any_element(),
        cx,
    ));

    let style_opts = [
        ("single".to_owned(), cat.translate("stylesDialog.fmtBorder.single")),
        ("double".to_owned(), cat.translate("stylesDialog.fmtBorder.double")),
        ("dotted".to_owned(), cat.translate("stylesDialog.fmtBorder.dotted")),
        ("dashed".to_owned(), cat.translate("stylesDialog.fmtBorder.dashed")),
        ("dashDotStroked".to_owned(), "Dash Dot".to_owned()),
        ("triple".to_owned(), "Triple".to_owned()),
        ("thickThinSmallGap".to_owned(), "Thick Thin".to_owned()),
    ];
    let width_opts = [
        ("2".to_owned(), "0.25 pt".to_owned()),
        ("4".to_owned(), "0.5 pt".to_owned()),
        ("6".to_owned(), "0.75 pt".to_owned()),
        ("8".to_owned(), "1 pt".to_owned()),
        ("12".to_owned(), "1.5 pt".to_owned()),
        ("18".to_owned(), "2.25 pt".to_owned()),
        ("24".to_owned(), "3 pt".to_owned()),
        ("36".to_owned(), "4.5 pt".to_owned()),
        ("48".to_owned(), "6 pt".to_owned()),
    ];
    let w_st = weak.clone();
    let w_wd = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtBorder.brushStyle"),
            render_str_dropdown(
                "sfmt-bdr-style",
                &style_opts,
                &b.brush_style,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_st.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.borders.brush_style = next_s;
                        });
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtBorder.brushWidth"),
            render_str_dropdown(
                "sfmt-bdr-width",
                &width_opts,
                &b.brush_width_eighths.to_string(),
                160.0,
                move |next, _, app| {
                    if let Ok(w) = next.parse::<u32>() {
                        let _ = w_wd.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                t.format.borders.brush_width_eighths = w;
                            });
                            cx.notify();
                        });
                    }
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtBorder.brushColor"),
            input_control_full_width(host, "style_fmt.bdr_color"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtBorder.paddingPt"),
            input_control_full_width(host, "style_fmt.bdr_space"),
            cx,
        ),
        cx,
    ));

    if kind != StyleKind::Character {
        items.push(build_per_edge_border_box(target, b, weak, cat, cx));
    }

    let mut shd_swatches = h_flex().flex_row_dir(cx).flex_wrap().items_center().gap_1();
    for (idx, sw) in shading_color_swatches().iter().take(6).enumerate() {
        let w_sw = weak.clone();
        let hex = sw.payload.to_owned();
        let active = b.shading_fill.eq_ignore_ascii_case(&hex);
        shd_swatches = shd_swatches.child(
            option_pill(
                SharedString::from(format!("sfmt-shd-{idx}")),
                cat.translate(sw.label_key),
                active,
                cx,
            )
            .on_click(move |_, window, app| {
                let hex_val = hex.clone();
                let _ = w_sw.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| {
                        t.format.borders.shading_fill = hex_val.clone();
                        t.format.borders.dirty = true;
                    });
                    v.dialog_host.set_input_text("style_fmt.shd_fill", &hex_val, window, cx);
                    cx.notify();
                });
            }),
        );
    }
    items.push(form_row(
        cat.translate("stylesDialog.fmtBorder.shading"),
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_2()
            .child(input_control(host, "style_fmt.shd_fill", 96.0))
            .child(shd_swatches)
            .into_any_element(),
        cx,
    ));

    items
}

fn build_per_edge_border_box(
    target: StyleEditorHostKind,
    b: &StyleBordersDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let edge_btn = |edge: &'static str, key: &'static str| -> AnyElement {
        let w = weak.clone();
        let on = b.edge_ref(edge).is_some();
        let hint = b
            .edge_ref(edge)
            .map(|e| format!("{} ({}px)", cat.translate(key), (e.size_eighths_pt / 4).max(1)))
            .unwrap_or_else(|| cat.translate(key));
        option_pill(SharedString::from(format!("sfmt-edge-{edge}")), hint, on, cx)
            .on_click(move |_, _, app| {
                let _ = w.update(app, |v, cx| {
                    let c = catalog(v.state.session.locale());
                    mutate_host_target(v, target, |t| {
                        if let Err(e) = t.format.borders.toggle_or_paint_edge(edge, c) {
                            *t.validation_error = Some(e);
                        } else {
                            *t.validation_error = None;
                        }
                    });
                    cx.notify();
                });
            })
            .into_any_element()
    };

    let edge_color = |opt: Option<&StyleBorderEdgeDraft>| -> gpui_kit::Hsla {
        match opt {
            Some(e) => {
                let rgb = u32::from_str_radix(&e.color, 16).unwrap_or(0x111827);
                gpui_kit::rgb(rgb).into()
            }
            None => cx.theme().border,
        }
    };
    let preview_box = div()
        .w(px(170.0))
        .h(px(64.0))
        .rounded(px(4.0))
        .border_t(px(if b.top.is_some() { 3.0 } else { 1.0 }))
        .border_b(px(if b.bottom.is_some() { 3.0 } else { 1.0 }))
        .border_l(px(if b.left.is_some() { 3.0 } else { 1.0 }))
        .border_r(px(if b.right.is_some() { 3.0 } else { 1.0 }))
        .border_color(edge_color(b.top.as_ref().or(b.bottom.as_ref()).or(b.left.as_ref()).or(b.right.as_ref())))
        .bg(
            u32::from_str_radix(&b.shading_fill, 16)
                .map(|c| gpui_kit::rgb(c).into())
                .unwrap_or_else(|_| cx.theme().background),
        )
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .text_color(cx.theme().foreground)
        .child(cat.translate("stylesDialog.previewSample"));

    v_flex()
        .w_full()
        .gap_2()
        .p_2()
        .rounded(px(6.0))
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("stylesDialog.fmtBorder.perEdgeHint")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_center()
                .child(edge_btn("top", "stylesDialog.fmtBorder.top")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_center()
                .gap_3()
                .child(edge_btn("left", "stylesDialog.fmtBorder.left"))
                .child(preview_box)
                .child(edge_btn("right", "stylesDialog.fmtBorder.right")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_center()
                .gap_2()
                .child(edge_btn("bottom", "stylesDialog.fmtBorder.bottom"))
                .child(edge_btn("between", "stylesDialog.fmtBorder.between"))
                .child(edge_btn("bar", "stylesDialog.fmtBorder.bar")),
        )
        .into_any_element()
}

fn build_language_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    lang: &StyleLanguageDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let mut items = Vec::new();
    let (presets, labels, selected_idx) =
        language_preset_dropdown_options_with_installed(&lang.lang, &lang.installed_languages, cat);
    let w_pre = weak.clone();
    items.push(form_row(
        cat.translate("styleInspector.language"),
        render_dropdown_index_selector(
            "sfmt-lang-preset",
            &labels,
            Some(selected_idx),
            240.0,
            move |idx, window, app| {
                if let Some((tag, _)) = presets.get(idx).cloned() {
                    let _ = w_pre.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.language.lang = tag.clone();
                        });
                        v.dialog_host.set_input_text("style_fmt.lang_val", &tag, window, cx);
                        cx.notify();
                    });
                }
            },
            cx,
        ),
        cx,
    ));

    items.push(form_row(
        cat.translate("proofing.languagePrimary"),
        input_control_full_width(host, "style_fmt.lang_val"),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("proofing.eastAsiaLanguage"),
            input_control_full_width(host, "style_fmt.lang_ea"),
            cx,
        ),
        form_row(
            cat.translate("proofing.languageBidi"),
            input_control_full_width(host, "style_fmt.lang_bidi"),
            cx,
        ),
        cx,
    ));
    let w_np = weak.clone();
    items.push(render_checkbox_line(
        "sfmt-lang-noproof",
        cat.translate("proofing.doNotCheck"),
        lang.no_proof,
        move |checked, _, app| {
            let _ = w_np.update(app, |v, cx| {
                mutate_host_target(v, target, |t| {
                    t.format.language.no_proof = *checked;
                });
                cx.notify();
            });
        },
    ));
    items
}

fn build_frame_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    frame: &StyleFrameDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let mut items = Vec::new();
    let w_en = weak.clone();
    let w_rm = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .justify_between()
            .child(render_checkbox_line(
                "sfmt-frame-en",
                cat.translate("stylesDialog.fmtFrame.enable"),
                frame.enabled,
                move |checked, _, app| {
                    let _ = w_en.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.frame.enabled = *checked;
                        });
                        cx.notify();
                    });
                },
            ))
            .child(
                Button::new("sfmt-frame-remove")
                    .small()
                    .outline()
                    .disabled(!frame.enabled)
                    .label(cat.translate("stylesDialog.fmtFrame.removeFrame"))
                    .on_click(move |_, _, app| {
                        let _ = w_rm.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                t.format.frame.remove_frame();
                            });
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );

    if !frame.enabled {
        return items;
    }

    let wrap_opts = [
        ("auto".to_owned(), cat.translate("stylesDialog.fmtFrame.wrapAuto")),
        ("around".to_owned(), cat.translate("stylesDialog.fmtFrame.wrapAround")),
        ("notBeside".to_owned(), cat.translate("stylesDialog.fmtFrame.wrapNotBeside")),
        ("none".to_owned(), cat.translate("dialogs.paragraph.specialNone")),
    ];
    let hrule_opts = [
        ("auto".to_owned(), cat.translate("stylesDialog.fmtFrame.hRuleAuto")),
        ("atLeast".to_owned(), cat.translate("dialogs.paragraph.ruleAtLeast")),
        ("exact".to_owned(), cat.translate("dialogs.paragraph.ruleExactly")),
    ];
    let w_wr = weak.clone();
    let w_hr = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.wrapping"),
            render_str_dropdown(
                "sfmt-frame-wrap",
                &wrap_opts,
                &frame.wrap,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_wr.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.frame.wrap = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.heightRule"),
            render_str_dropdown(
                "sfmt-frame-hrule",
                &hrule_opts,
                &frame.h_rule,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_hr.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.frame.h_rule = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.width"),
            input_control_full_width(host, "style_fmt.frame_w"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.height"),
            input_control_full_width(host, "style_fmt.frame_h"),
            cx,
        ),
        cx,
    ));

    let anchor_opts = [
        ("text".to_owned(), cat.translate("stylesDialog.fmtFrame.anchorText")),
        ("margin".to_owned(), cat.translate("stylesDialog.fmtFrame.anchorMargin")),
        ("page".to_owned(), cat.translate("stylesDialog.fmtFrame.anchorPage")),
    ];
    let w_ha = weak.clone();
    let w_va = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.hAnchor"),
            render_str_dropdown(
                "sfmt-frame-hanc",
                &anchor_opts,
                &frame.h_anchor,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_ha.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.frame.h_anchor = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.vAnchor"),
            render_str_dropdown(
                "sfmt-frame-vanc",
                &anchor_opts,
                &frame.v_anchor,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_va.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.frame.v_anchor = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.hPos"),
            input_control_full_width(host, "style_fmt.frame_x"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.vPos"),
            input_control_full_width(host, "style_fmt.frame_y"),
            cx,
        ),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.hSpace"),
            input_control_full_width(host, "style_fmt.frame_hspace"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.vSpace"),
            input_control_full_width(host, "style_fmt.frame_vspace"),
            cx,
        ),
        cx,
    ));

    let w_lock = weak.clone();
    items.push(render_checkbox_line(
        "sfmt-frame-lock",
        cat.translate("stylesDialog.fmtFrame.lockAnchor"),
        frame.anchor_lock,
        move |checked, _, app| {
            let _ = w_lock.update(app, |v, cx| {
                mutate_host_target(v, target, |t| t.format.frame.anchor_lock = *checked);
                cx.notify();
            });
        },
    ));
    items
}

fn build_numbering_sub_editor(
    target: StyleEditorHostKind,
    num: &StyleNumberingDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut items = Vec::new();
    let mode_btn = |mode: StyleNumberingMode, label_key: &'static str, id: &'static str| {
        let w = weak.clone();
        let disabled = mode == StyleNumberingMode::Existing && num.available_defs.is_empty();
        option_pill(SharedString::from(id), cat.translate(label_key), num.mode == mode, cx)
            .disabled(disabled)
            .on_click(move |_, _, app| {
                let _ = w.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| {
                        t.format.numbering.mode = mode;
                        t.format.numbering.dirty = true;
                    });
                    cx.notify();
                });
            })
    };

    items.push(form_row(
        cat.translate("stylesDialog.fmtNumbering.mode"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_2()
            .child(mode_btn(StyleNumberingMode::Inherit, "stylesDialog.fmtNumbering.inherit", "sfmt-num-inh"))
            .child(mode_btn(StyleNumberingMode::Remove, "stylesDialog.fmtNumbering.none", "sfmt-num-rm"))
            .child(mode_btn(StyleNumberingMode::Existing, "stylesDialog.fmtNumbering.existing", "sfmt-num-ex"))
            .child(mode_btn(StyleNumberingMode::Preset, "stylesDialog.fmtNumbering.preset", "sfmt-num-pre"))
            .into_any_element(),
        cx,
    ));

    if num.mode == StyleNumberingMode::Existing && !num.available_defs.is_empty() {
        let w_ex = weak.clone();
        items.push(form_row(
            cat.translate("stylesDialog.fmtNumbering.existingList"),
            render_str_dropdown(
                "sfmt-num-existing-dd",
                &num.available_defs,
                &num.existing_num_id,
                240.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_ex.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.numbering.existing_num_id = next_s;
                            t.format.numbering.dirty = true;
                        });
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ));
    }

    if num.mode == StyleNumberingMode::Preset {
        let preset_opts = [
            ("decimalOutline".to_owned(), "1 / 1.1 / 1.1.1 (Decimal Outline)".to_owned()),
            ("headingChapter".to_owned(), "Chapter / Heading".to_owned()),
            ("legal".to_owned(), "Article / Section (Legal)".to_owned()),
            ("romanAlpha".to_owned(), "I / A / 1 (Roman / Alpha)".to_owned()),
        ];
        let w_pr = weak.clone();
        items.push(form_row(
            cat.translate("stylesDialog.fmtNumbering.preset"),
            render_str_dropdown(
                "sfmt-num-preset-dd",
                &preset_opts,
                &num.preset_id,
                240.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_pr.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.numbering.preset_id = next_s;
                            t.format.numbering.dirty = true;
                        });
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ));
    }

    if matches!(
        num.mode,
        StyleNumberingMode::Existing | StyleNumberingMode::Preset
    ) {
        let lvl_opts: Vec<(String, String)> = (0..9_u8)
            .map(|i| (i.to_string(), format!("Level {}", i + 1)))
            .collect();
        let w_lvl = weak.clone();
        items.push(form_row(
            cat.translate("stylesDialog.fmtNumbering.level"),
            render_str_dropdown(
                "sfmt-num-lvl-dd",
                &lvl_opts,
                &num.ilvl.to_string(),
                140.0,
                move |next, _, app| {
                    if let Ok(lvl) = next.parse::<u8>() {
                        let _ = w_lvl.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                t.format.numbering.ilvl = lvl.min(8);
                                t.format.numbering.dirty = true;
                            });
                            cx.notify();
                        });
                    }
                },
                cx,
            ),
            cx,
        ));
    }
    items
}

fn handle_style_shortcut_recorder_key_down(
    view: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    ev: &KeyDownEvent,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    let plat = current_key_platform();
    let capturing = match target {
        StyleEditorHostKind::New => view.dialog_host.new_style.format.shortcut.capturing,
        StyleEditorHostKind::Modify => view.dialog_host.modify_style.format.shortcut.capturing,
    };
    if !capturing {
        let mods = &ev.keystroke.modifiers;
        let key_lower = ev.keystroke.key.trim().to_ascii_lowercase();
        if !mods.control
            && !mods.alt
            && !mods.platform
            && !mods.shift
            && matches!(key_lower.as_str(), "enter" | "return" | "space" | " ")
        {
            mutate_host_target(view, target, |t| t.format.shortcut.capturing = true);
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
        }
        return;
    }
    if crate::keymap_bridge::is_escape_key(&ev.keystroke.key) {
        mutate_host_target(view, target, |t| t.format.shortcut.capturing = false);
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
        return;
    }
    if crate::keymap_bridge::is_windows_alt_gr_text(&ev.keystroke, plat) {
        cx.stop_propagation();
        window.prevent_default();
        return;
    }
    if let Some(chord) = crate::keymap_bridge::gpui_keystroke_to_chord(&ev.keystroke, plat) {
        mutate_host_target(view, target, |t| {
            t.format.shortcut.pending_chord = Some(chord);
            t.format.shortcut.capturing = false;
        });
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }
}

fn build_shortcut_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    style_id: &str,
    sc: &StyleShortcutDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut items = Vec::new();
    let plat = current_key_platform();
    items.extend(info_banner(
        Some(cat.translate("stylesDialog.fmtShortcut.docScopeNote").as_str()),
        cx,
    ));

    let current_txt = sc
        .shortcut
        .map(|c| format_chord(plat, c))
        .unwrap_or_else(|| cat.translate("dialogs.paragraph.specialNone"));
    items.push(form_row(
        cat.translate("stylesDialog.fmtShortcut.currentKeys"),
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(gpui_kit::relative(1.4))
            .text_color(cx.theme().foreground)
            .child(current_txt)
            .into_any_element(),
        cx,
    ));

    let prompt = if sc.capturing {
        cat.translate("dialogs.settings.keyboardCapturing")
    } else if let Some(pending) = sc.pending_chord {
        format!(
            "{} — {}",
            format_chord(plat, pending),
            cat.translate("dialogs.settings.keyboardCapturePrompt")
        )
    } else {
        cat.translate("dialogs.settings.keyboardCapturePrompt")
    };
    let w_click = weak.clone();
    let w_key = weak.clone();
    let mut recorder = h_flex()
        .id("style-kbd-recorder")
        .tab_index(0)
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .w_full()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(if sc.capturing {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .bg(if sc.capturing {
            cx.theme().primary.opacity(0.08)
        } else {
            cx.theme().secondary
        })
        .cursor_pointer()
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .text_color(cx.theme().foreground)
        .child(prompt)
        .on_mouse_down(MouseButton::Left, move |_, window, app| {
            let _ = w_click.update(app, |view, cx| {
                mutate_host_target(view, target, |t| t.format.shortcut.capturing = true);
                if let Some(focus) = view.dialog_host.keyboard_recorder_focus.clone() {
                    window.focus(&focus, cx);
                }
                cx.notify();
            });
        })
        .on_key_down(move |ev: &KeyDownEvent, window, app| {
            let _ = w_key.update(app, |view, cx| {
                handle_style_shortcut_recorder_key_down(view, target, ev, window, cx);
            });
        });
    if let Some(focus) = &ws.dialog_host.keyboard_recorder_focus {
        recorder = recorder.track_focus(focus);
    }
    items.push(form_row(
        cat.translate("dialogs.settings.keyboardShortcutCol"),
        recorder.into_any_element(),
        cx,
    ));

    if let Some(conflict) = sc.conflict(style_id, plat, &ws.state.settings.custom_shortcuts) {
        let chord_str = format_chord(plat, conflict.chord);
        let warn = fmt_key(
            cat,
            "stylesDialog.fmtShortcut.conflict",
            &[("chord", &chord_str), ("target", &conflict.description)],
        );
        items.extend(info_banner(Some(warn.as_str()), cx));
    }

    let w_assign = weak.clone();
    let w_rm = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .gap_2()
            .child(
                Button::new("sfmt-kbd-assign")
                    .small()
                    .primary()
                    .disabled(sc.pending_chord.is_none())
                    .label(cat.translate("dialogs.settings.keyboardReassign"))
                    .on_click(move |_, _, app| {
                        let _ = w_assign.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                if let Some(chord) = t.format.shortcut.pending_chord {
                                    t.format.shortcut.shortcut = Some(chord);
                                    t.format.shortcut.dirty = true;
                                    t.format.shortcut.capturing = false;
                                }
                            });
                            cx.notify();
                        });
                    }),
            )
            .child(
                Button::new("sfmt-kbd-remove")
                    .small()
                    .outline()
                    .disabled(sc.shortcut.is_none())
                    .label(cat.translate("dialogs.settings.keyboardResetSelected"))
                    .on_click(move |_, _, app| {
                        let _ = w_rm.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                t.format.shortcut.shortcut = None;
                                t.format.shortcut.pending_chord = None;
                                t.format.shortcut.dirty = true;
                                t.format.shortcut.capturing = false;
                            });
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );

    let _ = BTreeSet::<String>::new();
    items
}

#[cfg(test)]
mod tests {
    use rocx_commands::{CustomKeymap, EditorSession, KeyCode, KeyModifiers, KeyPlatform, SessionConfig, ShortcutKeyChord};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{OoxmlProperty, StyleDefinition, StyleKind};

    use super::{
        StyleBorderEdgeDraft, StyleBorderPreset, StyleFormatDraft, StyleNumberingMode,
        StyleRunPropInput, StyleSubEditor,
    };

    #[test]
    fn dialog_literal_labels_resolve_in_every_locale() {
        let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/dialogs")];
        let mut keys = std::collections::BTreeSet::new();
        while let Some(dir) = dirs.pop() {
            for item in std::fs::read_dir(dir).unwrap() {
                let path = item.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let source = std::fs::read_to_string(path).unwrap();
                    for marker in [concat!(".translate", "("), concat!(".format", "(")] {
                        for suffix in source.split(marker).skip(1) {
                            if let Some(literal) = suffix.trim_start().strip_prefix('"')
                                && let Some((key, _)) = literal.split_once('"')
                            {
                                keys.insert(key.to_owned());
                            }
                        }
                    }
                }
            }
        }
        assert!(keys.contains("dialogs.paragraph.ok"));
        for locale in Locale::ALL {
            let cat = catalog(locale);
            for key in &keys {
                assert!(cat.get(key).is_some_and(|v| !v.is_empty()), "{locale:?}: {key}");
            }
        }
    }

    #[test]
    fn format_menu_has_word_eight_items_without_text_effects_and_gates_character_styles() {
        assert_eq!(StyleSubEditor::ALL.len(), 8);
        assert!(!StyleSubEditor::Font.is_paragraph_only());
        assert!(!StyleSubEditor::Border.is_paragraph_only());
        assert!(!StyleSubEditor::Language.is_paragraph_only());
        assert!(!StyleSubEditor::ShortcutKey.is_paragraph_only());
        assert!(StyleSubEditor::Paragraph.is_paragraph_only());
        assert!(StyleSubEditor::Tabs.is_paragraph_only());
        assert!(StyleSubEditor::Frame.is_paragraph_only());
        assert!(StyleSubEditor::Numbering.is_paragraph_only());
    }

    #[test]
    fn non_destructive_round_trip_preserves_unknown_properties_and_writes_all_subeditors() {
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
        let cat = catalog(Locale::En);
        let mut def = StyleDefinition::new(StyleKind::Paragraph, "LeadNote", "Lead Note");
        def.r_pr = vec![
            OoxmlProperty::flag("rtl"),
            OoxmlProperty::val("color", "112233"),
            OoxmlProperty::flag("vanish"),
            OoxmlProperty::val("kern", "24"),
            OoxmlProperty::with_attrs("lang", [("val", "pt-BR")]),
        ];
        def.p_pr = vec![
            OoxmlProperty::flag("snapToGrid"),
            OoxmlProperty::flag("keepNext"),
            OoxmlProperty::with_attrs("framePr", [("w", "2880"), ("wrap", "around")]),
        ];

        let mut draft = StyleFormatDraft::from_style_def(Some(&def), &session, Some("LeadNote"));
        assert!(draft.font.hidden);
        assert_eq!(draft.language.lang, "pt-BR");
        assert!(draft.frame.enabled);

        let r_pr = draft
            .build_r_pr(
                StyleRunPropInput {
                    kind: StyleKind::Paragraph,
                    font_family: "Georgia",
                    font_size_pt: "12 pt",
                    bold: true,
                    italic: false,
                    color_hex: "112233",
                },
                cat,
            )
            .expect("build_r_pr");
        assert!(r_pr.iter().any(|p| p.local_name == "rtl"));
        assert!(r_pr.iter().any(|p| p.local_name == "vanish"));
        assert!(r_pr.iter().any(|p| p.local_name == "kern" && p.attributes.get("val").map(String::as_str) == Some("24")));

        draft.frame.remove_frame();
        let p_pr = draft
            .build_p_pr("center", "4 pt", "8 pt", cat)
            .expect("build_p_pr");
        assert!(p_pr.iter().any(|p| p.local_name == "snapToGrid"));
        assert!(p_pr.iter().any(|p| p.local_name == "keepNext"));
        assert!(!p_pr.iter().any(|p| p.local_name == "framePr"));
    }

    #[test]
    fn option_b_per_edge_borders_and_presets_and_character_border_work() {
        let cat = catalog(Locale::En);
        let mut draft = StyleFormatDraft::default();
        assert_eq!(draft.borders.preset_kind(StyleKind::Paragraph), StyleBorderPreset::None);

        draft.borders.brush_style = "double".to_owned();
        draft.borders.brush_width_eighths = 12;
        draft.borders.brush_color = "2563EB".to_owned();
        draft
            .borders
            .toggle_or_paint_edge("top", cat)
            .expect("paint top border");

        draft.borders.brush_style = "dashed".to_owned();
        draft.borders.brush_width_eighths = 4;
        draft.borders.brush_color = "64748B".to_owned();
        draft
            .borders
            .toggle_or_paint_edge("bottom", cat)
            .expect("paint bottom border");

        assert_eq!(draft.borders.preset_kind(StyleKind::Paragraph), StyleBorderPreset::Custom);
        assert_eq!(
            draft.borders.top,
            Some(StyleBorderEdgeDraft {
                val: "double".to_owned(),
                size_eighths_pt: 12,
                space_pt: 4,
                color: "2563EB".to_owned(),
            })
        );
        assert_eq!(
            draft.borders.bottom,
            Some(StyleBorderEdgeDraft {
                val: "dashed".to_owned(),
                size_eighths_pt: 4,
                space_pt: 4,
                color: "64748B".to_owned(),
            })
        );

        // Toggle same brush on bottom removes bottom; changing brush restyles instead.
        draft
            .borders
            .toggle_or_paint_edge("bottom", cat)
            .expect("toggle bottom off");
        assert!(draft.borders.bottom.is_none());

        draft
            .borders
            .apply_box(StyleKind::Character, cat)
            .expect("character border box");
        assert_eq!(draft.borders.preset_kind(StyleKind::Character), StyleBorderPreset::Box);
        let r_pr = draft
            .build_r_pr(
                StyleRunPropInput {
                    kind: StyleKind::Character,
                    font_family: "Calibri",
                    font_size_pt: "11 pt",
                    bold: false,
                    italic: false,
                    color_hex: "auto",
                },
                cat,
            )
            .expect("char bdr rPr");
        assert!(r_pr.iter().any(|p| p.local_name == "bdr"));
    }

    #[test]
    fn numbering_and_document_scoped_shortcut_emit_commands_and_detect_conflicts() {
        let mut draft = StyleFormatDraft::default();
        draft.numbering.mode = StyleNumberingMode::Preset;
        draft.numbering.preset_id = "decimalOutline".to_owned();
        draft.numbering.ilvl = 2;
        draft.numbering.dirty = true;

        let chord = ShortcutKeyChord {
            modifiers: KeyModifiers {
                primary: true,
                ctrl: false,
                shift: true,
                alt: false,
                meta: false,
            },
            key: KeyCode::Char('k'),
        };
        draft.shortcut.shortcut = Some(chord);
        draft.shortcut.dirty = true;
        draft.shortcut.pending_chord = Some(chord);
        draft
            .shortcut
            .doc_style_shortcuts
            .push(("OtherStyle".to_owned(), "Other Style".to_owned(), chord));

        let conflict = draft
            .shortcut
            .conflict("MyStyle", KeyPlatform::Windows, &CustomKeymap::default())
            .expect("conflict detected against document style");
        assert!(conflict.description.contains("Other Style"));

        let mut obj = serde_json::Map::new();
        draft
            .insert_command_fields(StyleKind::Paragraph, &mut obj, true)
            .expect("insert fields");
        assert_eq!(obj["numberingPreset"]["preset"], "decimalOutline");
        assert_eq!(obj["numberingPreset"]["ilvl"], 2);
        assert!(obj["shortcut"].is_object());
    }
}
