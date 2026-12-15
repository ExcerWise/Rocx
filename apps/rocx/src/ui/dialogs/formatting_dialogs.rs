//! Formatting, Page Setup, Table, Image, Hyperlink, Bookmark, Equation, and Watermark dialogs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement as _,
    ParentElement as _, PathBuilder, Pixels, SharedString, StatefulInteractiveElement as _,
    Styled as _, WeakEntity, Window, canvas, div, fill, point, px, size,
};
use rocx_commands::{
    CommandRequest, EditorSession, ImageCompressPlanOptions, ImageCompressPreview,
    preview_image_compression,
};
use rocx_contracts::{
    BarcodeSymbology, CitationStyle, CommandId, DropCapMode, DropCapSpec, FontVariationCoord,
    FormValidationRule, ImageCompressionFormat, ImageCompressionPreset, LineNumberRestart,
    MAX_VARIATION_AXES, NodeId, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing,
    ParagraphComposerMode, QrErrorCorrection, ShapePresetKind, ShapeStrokeDash,
    ShapeTemplateCategory, ShapeTemplateEntry, TableSortDirection, TableSortType,
    TextTableSeparator, shape_template_catalog,
};
use rocx_fonts::{FontCapabilities, VariableAxisInfo};
use rocx_i18n::{Catalog, Locale};
use rocx_layout::{
    BookmarkPageLocation, CollectedIndexEntry, IndexSpec, LineSpacingRule, ParagraphAlignment,
    TabStopAlignment, TabStopLeader, UnderlineStyle, VerticalAlign,
    build_alphabetical_index_entries, format_index_paragraphs,
};
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    BarcodeSpec, BibAuthor, BibSource, BibSourceType, ContentControlKind, ContentControlListItem,
    ContentControlLock, DEFAULT_BARCODE_HEIGHT_EMU, DEFAULT_BARCODE_WIDTH_EMU,
    DEFAULT_LINEAR_BARCODE_HEIGHT_EMU, DEFAULT_LINEAR_BARCODE_WIDTH_EMU, DocumentProtectionEdit,
    EmbeddedObjectKind, EmbeddedObjectSummary, MasterSubDocEntry, MultilevelListLevelSpec,
    MultilevelListSpec, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PAPER_FORMATS,
    PaperFormatSpec, REL_TYPE_HYPERLINK, ShapeVerticalAnchor, StoryScope, StyleKind, XmlNamespace,
    default_page_size_twips_for_lang, default_paper_format_id_for_lang, detect_paper_format_id,
    ec_level_id_str, format_bibliography_entry, format_inline_citation,
    list_document_content_controls, list_embedded_objects, list_master_subdocs,
    list_numbering_definitions, list_styles, normalize_hex_rgb, paper_format_by_id,
    read_barcode_spec, read_bibliography_from_package, read_default_tab_stop_twips,
    read_document_protection, read_drawing_decorative, read_drop_cap_spec, read_paragraph_composer,
    read_section_line_numbering, read_shape_summary, read_tracking_settings, render_barcode_svg,
    sanitize_online_media_url, settings_part_id, symbology_id_str, validate_form_field_value,
};
use serde_json::{Value, json};

use crate::measurement::{
    LengthUnit, MeasurementSystem, eval_length_pt, format_angle_deg, format_length, format_percent,
    split_measurement_list,
};
use crate::native_io::FileDialogKind;
use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::canvas_interaction::{SafeClickLink, resolve_safe_click_link};
use crate::ui::slot_widgets::{
    collect_package_font_names, lucide_15_icon, shading_color_swatches, text_color_swatches,
};
use crate::ui::status_bar::{find_wml_child, resolve_caret_formatting, story_part_ref};

use super::color_picker::{ColorPickerTarget, render_dialog_color_selector};

use super::steppers_previews::{
    NumericStepperConfig, StepperValueKind, default_length_step_pt, image_unit_step_pt,
    render_borders_live_preview, render_drop_cap_live_preview, render_font_live_preview,
    render_line_numbers_live_preview, render_multilevel_list_live_preview, render_numeric_stepper,
    render_page_borders_live_preview, render_page_setup_live_preview,
    render_paragraph_live_preview,
};
use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, apply_and_close_dialog, apply_dialog_commands, close_active_modal,
    cmd_req, dialog_footer_ok_cancel, error_banner, fmt_key, form_grid_pair, form_row,
    format_num_trim, horizontal_align_icon, icon_only_option_pill, info_banner, input_control,
    input_control_disabled, input_control_full_width, input_control_full_width_disabled,
    normalize_hex_or_auto, option_pill, option_pill_with_icon, parse_bounded_angle_deg,
    parse_bounded_f64, parse_bounded_length_pt, parse_bounded_percent, parse_bounded_usize,
    render_checkbox_line, render_checkbox_line_disabled, render_dropdown_index_selector,
    render_dropdown_selector, render_dropdown_selector_disabled, render_radio_selector,
    render_radio_selector_with_disabled, render_radio_selector_with_icons, scrollable_dialog_body,
    scrollable_tab_panel, section_heading, vertical_align_icon,
};

pub(crate) use super::dropdown_presets_with_custom;

const TWIPS_PER_PT: f64 = 20.0;
const EMU_PER_PT: f64 = 12_700.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontDialogTab {
    #[default]
    Font,
    AdvancedTypography,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontDialogState {
    pub active_tab: FontDialogTab,
    pub family: String,
    pub size_pt_text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: String,
    pub strike: bool,
    pub double_strike: bool,
    pub all_caps: bool,
    pub small_caps: bool,
    pub subscript: bool,
    pub superscript: bool,
    pub letter_spacing_text: String,
    pub position_text: String,
    pub color_hex: String,
    pub clear_formatting: bool,
    pub char_scale_pct_text: String,
    pub kerning_min_pt_text: String,
    pub ligatures: Option<OpenTypeLigatures>,
    pub num_form: OpenTypeNumForm,
    pub num_spacing: OpenTypeNumSpacing,
    pub contextual_alternates: Option<bool>,
    pub stylistic_sets: u32,
    pub variation_values: Vec<FontVariationCoord>,
    pub capabilities: Option<FontCapabilities>,
    pub validation_error: Option<String>,
    pub(super) initial_char_scale_pct_text: String,
    pub(super) initial_kerning_min_pt_text: String,
    pub(super) initial_ligatures: Option<OpenTypeLigatures>,
    pub(super) initial_num_form: OpenTypeNumForm,
    pub(super) initial_num_spacing: OpenTypeNumSpacing,
    pub(super) initial_contextual_alternates: Option<bool>,
    pub(super) initial_stylistic_sets: u32,
    pub(super) initial_variation_values: Vec<FontVariationCoord>,
}

impl Default for FontDialogState {
    fn default() -> Self {
        Self {
            active_tab: FontDialogTab::Font,
            family: "Calibri".to_owned(),
            size_pt_text: "11 pt".to_owned(),
            bold: false,
            italic: false,
            underline: "none".to_owned(),
            strike: false,
            double_strike: false,
            all_caps: false,
            small_caps: false,
            subscript: false,
            superscript: false,
            letter_spacing_text: "0 pt".to_owned(),
            position_text: "0 pt".to_owned(),
            color_hex: "auto".to_owned(),
            clear_formatting: false,
            char_scale_pct_text: "100%".to_owned(),
            kerning_min_pt_text: "0 pt".to_owned(),
            ligatures: None,
            num_form: OpenTypeNumForm::Default,
            num_spacing: OpenTypeNumSpacing::Default,
            contextual_alternates: None,
            stylistic_sets: 0,
            variation_values: Vec::new(),
            capabilities: None,
            validation_error: None,
            initial_char_scale_pct_text: "100%".to_owned(),
            initial_kerning_min_pt_text: "0 pt".to_owned(),
            initial_ligatures: None,
            initial_num_form: OpenTypeNumForm::Default,
            initial_num_spacing: OpenTypeNumSpacing::Default,
            initial_contextual_alternates: None,
            initial_stylistic_sets: 0,
            initial_variation_values: Vec::new(),
        }
    }
}

impl FontDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let caret = resolve_caret_formatting(session);
        let underline = match caret.run_style.underline {
            UnderlineStyle::None => "none",
            UnderlineStyle::Single => "single",
            UnderlineStyle::Double => "double",
            UnderlineStyle::Thick => "thick",
            UnderlineStyle::Dotted => "dotted",
            UnderlineStyle::Dash => "dash",
            UnderlineStyle::Wave => "wave",
            _ => "single",
        }
        .to_owned();
        let color_hex = caret.run_style.color.map_or_else(
            || "auto".to_owned(),
            |c| format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b),
        );
        let all_caps = caret.run_style.is_caps();
        let small_caps = !all_caps && caret.run_style.is_small_caps();
        let char_scale_pct = caret.run_style.horizontal_scale_pct.clamp(1, 600);
        let char_scale_pct_text = format_percent(f64::from(char_scale_pct));
        let kerning_min_pt = f64::from(caret.run_style.kerning_min_pt.max(0.0));
        let kerning_min_pt_text = format_length(kerning_min_pt, LengthUnit::Pt);
        let ot = caret.run_style.opentype();
        let variation_values = caret
            .run_style
            .variations()
            .map(|v| v.to_vec())
            .unwrap_or_default();
        let capabilities = Some(
            session
                .fonts()
                .inspect_font_capabilities(&caret.font_family),
        );
        Self {
            active_tab: FontDialogTab::Font,
            family: caret.font_family,
            size_pt_text: format_length(f64::from(caret.font_size_pt), LengthUnit::Pt),
            bold: caret.run_style.is_bold(),
            italic: caret.run_style.is_italic(),
            underline,
            strike: caret.run_style.is_strike(),
            double_strike: caret.run_style.is_double_strike(),
            all_caps,
            small_caps,
            subscript: caret.run_style.vertical_align == VerticalAlign::Subscript,
            superscript: caret.run_style.vertical_align == VerticalAlign::Superscript,
            letter_spacing_text: format_length(
                f64::from(caret.run_style.letter_spacing_pt),
                LengthUnit::Pt,
            ),
            position_text: format_length(
                f64::from(caret.run_style.baseline_shift_pt),
                LengthUnit::Pt,
            ),
            color_hex,
            clear_formatting: false,
            initial_char_scale_pct_text: char_scale_pct_text.clone(),
            initial_kerning_min_pt_text: kerning_min_pt_text.clone(),
            initial_ligatures: ot.ligatures,
            initial_num_form: ot.num_form,
            initial_num_spacing: ot.num_spacing,
            initial_contextual_alternates: ot.contextual_alternates,
            initial_stylistic_sets: ot.stylistic_sets,
            initial_variation_values: variation_values.clone(),
            char_scale_pct_text,
            kerning_min_pt_text,
            ligatures: ot.ligatures,
            num_form: ot.num_form,
            num_spacing: ot.num_spacing,
            contextual_alternates: ot.contextual_alternates,
            stylistic_sets: ot.stylistic_sets,
            variation_values,
            capabilities,
            validation_error: None,
        }
    }

    pub fn refresh_capabilities(&mut self, session: &mut EditorSession) {
        let family = self.family.trim();
        if family.is_empty() {
            self.capabilities = None;
            return;
        }
        let Ok(cmd_id) = CommandId::new("font.capabilities") else {
            return;
        };
        if let Ok(out) =
            session.execute_command(CommandRequest::new(cmd_id, json!({ "family": family })))
            && let Ok(caps) = serde_json::from_value::<FontCapabilities>(out.data)
        {
            self.capabilities = Some(caps);
        }
    }

    fn has_opentype_changes(&self) -> bool {
        self.ligatures != self.initial_ligatures
            || self.num_form != self.initial_num_form
            || self.num_spacing != self.initial_num_spacing
            || self.contextual_alternates != self.initial_contextual_alternates
            || self.stylistic_sets != self.initial_stylistic_sets
            || self.char_scale_pct_text != self.initial_char_scale_pct_text
            || self.kerning_min_pt_text != self.initial_kerning_min_pt_text
    }

    fn build_open_type_command(&self, scale_pct: u16, kern_pt: f64) -> CommandRequest {
        let lig_val = match self.ligatures {
            None => Value::Null,
            Some(lig) => json!(lig.as_w14_str()),
        };
        let nf_val = match self.num_form {
            OpenTypeNumForm::Default => "default",
            OpenTypeNumForm::Lining => "lining",
            OpenTypeNumForm::OldStyle => "oldStyle",
        };
        let ns_val = match self.num_spacing {
            OpenTypeNumSpacing::Default => "default",
            OpenTypeNumSpacing::Proportional => "proportional",
            OpenTypeNumSpacing::Tabular => "tabular",
        };
        let ss_tags: Vec<String> = (1u32..=20)
            .filter(|idx| (self.stylistic_sets & (1u32 << (idx - 1))) != 0)
            .map(|idx| format!("ss{idx:02}"))
            .collect();
        cmd_req(
            "text.openType",
            json!({
                "ligatures": lig_val,
                "numForm": nf_val,
                "numSpacing": ns_val,
                "contextualAlternates": self.contextual_alternates,
                "stylisticSets": ss_tags,
                "charScalePct": scale_pct,
                "kerningMinPt": kern_pt,
            }),
        )
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        if self.clear_formatting {
            return Ok(vec![cmd_req("text.clearFormatting", json!({}))]);
        }
        let family = self.family.trim();
        if family.is_empty() || family.len() > 256 || family.chars().any(char::is_control) {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        let size_pt =
            parse_bounded_length_pt(&self.size_pt_text, LengthUnit::Pt, 1.0, 1638.0, cat)?;
        let letter_spacing_pt = parse_bounded_length_pt(
            &self.letter_spacing_text,
            LengthUnit::Pt,
            -1584.0,
            1584.0,
            cat,
        )?;
        let position_pt =
            parse_bounded_length_pt(&self.position_text, LengthUnit::Pt, -1584.0, 1584.0, cat)?;
        let scale_f64 = parse_bounded_percent(&self.char_scale_pct_text, 1.0, 600.0, cat)?;
        let scale_pct = (scale_f64.round() as u16).clamp(1, 600);
        let kern_pt =
            parse_bounded_length_pt(&self.kerning_min_pt_text, LengthUnit::Pt, 0.0, 1638.0, cat)?;
        if self.variation_values.len() > MAX_VARIATION_AXES {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        for coord in &self.variation_values {
            FontVariationCoord::new(coord.tag, coord.value)
                .map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
        }
        let letter_spacing_twips = (letter_spacing_pt * TWIPS_PER_PT).round() as i32;
        let position_twips = (position_pt * TWIPS_PER_PT).round() as i32;
        let color =
            normalize_hex_or_auto(&self.color_hex, true, cat)?.unwrap_or_else(|| "auto".to_owned());
        let mut cmds = vec![
            cmd_req("text.fontFamily", json!({ "family": family })),
            cmd_req("text.fontSize", json!({ "sizePt": size_pt })),
            cmd_req("text.bold", json!({ "value": self.bold })),
            cmd_req("text.italic", json!({ "value": self.italic })),
            cmd_req("text.underline", json!({ "value": self.underline })),
            cmd_req("text.strike", json!({ "value": self.strike })),
            cmd_req("text.doubleStrike", json!({ "value": self.double_strike })),
            cmd_req("text.caps", json!({ "value": self.all_caps })),
            cmd_req(
                "text.smallCaps",
                json!({ "value": self.small_caps && !self.all_caps }),
            ),
            cmd_req(
                "text.letterSpacing",
                json!({ "twips": letter_spacing_twips }),
            ),
            cmd_req("text.position", json!({ "twips": position_twips })),
            cmd_req("text.color", json!({ "color": color })),
        ];
        if self.subscript {
            cmds.push(cmd_req("text.subscript", json!({ "value": true })));
        } else if self.superscript {
            cmds.push(cmd_req("text.superscript", json!({ "value": true })));
        } else {
            cmds.push(cmd_req("text.subscript", json!({ "value": false })));
        }
        if self.has_opentype_changes() {
            cmds.push(self.build_open_type_command(scale_pct, kern_pt));
        }
        if self.variation_values != self.initial_variation_values {
            let axes: Vec<Value> = self
                .variation_values
                .iter()
                .map(|c| json!({ "tag": c.tag_str(), "value": c.value }))
                .collect();
            cmds.push(cmd_req("text.fontVariations", json!({ "axes": axes })));
        }
        Ok(cmds)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpecialIndentKind {
    #[default]
    None,
    FirstLine,
    Hanging,
}

/// Active left-sidebar category in the 6-tab Paragraph dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParagraphDialogTab {
    #[default]
    IndentsAndSpacing,
    LineAndPageBreaks,
    BordersAndFill,
    Font,
    Tabs,
    Paddings,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParagraphDialogState {
    pub active_tab: ParagraphDialogTab,
    pub alignment: String,
    pub outline_level: Option<u8>,
    pub initial_outline_level: Option<u8>,
    pub bidi: bool,
    pub initial_bidi: bool,
    pub line_rule: String,
    pub line_value_text: String,
    pub space_before_pt_text: String,
    pub space_after_pt_text: String,
    pub left_indent_pt_text: String,
    pub right_indent_pt_text: String,
    pub special_indent: SpecialIndentKind,
    pub special_by_pt_text: String,
    pub contextual_spacing: bool,
    pub widow_control: bool,
    pub keep_next: bool,
    pub keep_lines: bool,
    pub page_break_before: bool,
    pub initial_suppress_auto_hyphens: bool,
    pub suppress_auto_hyphens: bool,
    pub suppress_auto_hyphens_editable: bool,
    pub initial_suppress_line_numbers: bool,
    pub suppress_line_numbers: bool,
    pub suppress_line_numbers_editable: bool,
    pub initial_composer_mode: ParagraphComposerMode,
    pub composer_mode: ParagraphComposerMode,
    pub composer_editable: bool,
    pub font: FontDialogState,
    pub font_dirty: bool,
    pub borders: BordersShadingDialogState,
    pub borders_dirty: bool,
    pub tabs: TabsDialogState,
    pub tabs_dirty: bool,
    pub default_tab_stop_text: String,
    pub default_tab_stop_dirty: bool,
    pub pad_top_pt_text: String,
    pub pad_bottom_pt_text: String,
    pub pad_left_pt_text: String,
    pub pad_right_pt_text: String,
    pub paddings_dirty: bool,
    pub measurement_system: MeasurementSystem,
    pub validation_error: Option<String>,
}

impl Default for ParagraphDialogState {
    fn default() -> Self {
        Self {
            active_tab: ParagraphDialogTab::IndentsAndSpacing,
            alignment: "left".to_owned(),
            outline_level: None,
            initial_outline_level: None,
            bidi: false,
            initial_bidi: false,
            line_rule: "auto".to_owned(),
            line_value_text: "1.15".to_owned(),
            space_before_pt_text: "0 pt".to_owned(),
            space_after_pt_text: "8 pt".to_owned(),
            left_indent_pt_text: "0 cm".to_owned(),
            right_indent_pt_text: "0 cm".to_owned(),
            special_indent: SpecialIndentKind::None,
            special_by_pt_text: "1.27 cm".to_owned(),
            contextual_spacing: false,
            widow_control: true,
            keep_next: false,
            keep_lines: false,
            page_break_before: false,
            initial_suppress_auto_hyphens: false,
            suppress_auto_hyphens: false,
            suppress_auto_hyphens_editable: true,
            initial_suppress_line_numbers: false,
            suppress_line_numbers: false,
            suppress_line_numbers_editable: true,
            initial_composer_mode: ParagraphComposerMode::Greedy,
            composer_mode: ParagraphComposerMode::Greedy,
            composer_editable: true,
            font: FontDialogState::default(),
            font_dirty: false,
            borders: BordersShadingDialogState::default(),
            borders_dirty: false,
            tabs: TabsDialogState::default(),
            tabs_dirty: false,
            default_tab_stop_text: "1.27 cm".to_owned(),
            default_tab_stop_dirty: false,
            pad_top_pt_text: "0 pt".to_owned(),
            pad_bottom_pt_text: "0 pt".to_owned(),
            pad_left_pt_text: "0 pt".to_owned(),
            pad_right_pt_text: "0 pt".to_owned(),
            paddings_dirty: false,
            measurement_system: MeasurementSystem::Metric,
            validation_error: None,
        }
    }
}

impl ParagraphDialogState {
    /// Returns the active indentation measurement unit (`cm` for Metric, `in` for Imperial).
    #[must_use]
    pub const fn indent_unit(&self) -> LengthUnit {
        self.measurement_system.default_length_unit()
    }

    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self::from_session_with_system(session, MeasurementSystem::from_locale(session.locale()))
    }

    #[must_use]
    pub fn from_session_with_system(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Self {
        let indent_unit = measurement_system.default_length_unit();
        let caret = resolve_caret_formatting(session);
        let p = &caret.paragraph_style;
        let alignment = match p.alignment {
            ParagraphAlignment::Center => "center",
            ParagraphAlignment::Right => "right",
            ParagraphAlignment::Both => "both",
            ParagraphAlignment::Distribute => "distribute",
            _ => "left",
        }
        .to_owned();
        let outline_level = p.outline_level.filter(|&lvl| lvl < 9);
        let bidi = p.bidi();
        let (line_rule, line_val) = match p.line_spacing.rule {
            LineSpacingRule::Auto => ("auto", (p.line_spacing.value / 240.0).max(0.1)),
            LineSpacingRule::Exact => ("exact", p.line_spacing.value.max(1.0)),
            LineSpacingRule::AtLeast => ("atLeast", p.line_spacing.value.max(1.0)),
        };
        let line_value_text = if line_rule == "auto" {
            format_num_trim(line_val)
        } else {
            format_length(line_val, LengthUnit::Pt)
        };
        let (special_indent, special_by) = if p.indent_first_line_pt > 0.05 {
            (SpecialIndentKind::FirstLine, p.indent_first_line_pt)
        } else if p.indent_hanging_pt > 0.05 {
            (SpecialIndentKind::Hanging, p.indent_hanging_pt)
        } else {
            (SpecialIndentKind::None, 36.0)
        };
        let suppress_auto_hyphens = p.suppress_auto_hyphens();
        let suppress_auto_hyphens_editable = CommandId::new("paragraph.suppressAutoHyphens")
            .is_ok_and(|id| session.can_execute(&id).enabled);
        let suppress_line_numbers = p.suppress_line_numbers();
        let suppress_line_numbers_editable = CommandId::new("paragraph.suppressLineNumbers")
            .is_ok_and(|id| session.can_execute(&id).enabled);
        let composer_mode = read_paragraph_composer(session.package());
        let composer_editable = CommandId::new("doc.setParagraphComposer")
            .is_ok_and(|id| session.can_execute(&id).enabled);
        let default_tab_twips = read_default_tab_stop_twips(session.package()).unwrap_or(720);
        let pad_top = p
            .borders
            .as_ref()
            .and_then(|b| b.top.as_ref())
            .map_or(0.0, |e| e.space_pt);
        let pad_bottom = p
            .borders
            .as_ref()
            .and_then(|b| b.bottom.as_ref())
            .map_or(0.0, |e| e.space_pt);
        let pad_left = p
            .borders
            .as_ref()
            .and_then(|b| b.left.as_ref())
            .map_or(0.0, |e| e.space_pt);
        let pad_right = p
            .borders
            .as_ref()
            .and_then(|b| b.right.as_ref())
            .map_or(0.0, |e| e.space_pt);
        Self {
            active_tab: ParagraphDialogTab::IndentsAndSpacing,
            alignment,
            outline_level,
            initial_outline_level: outline_level,
            bidi,
            initial_bidi: bidi,
            line_rule: line_rule.to_owned(),
            line_value_text,
            space_before_pt_text: format_length(p.space_before_pt.max(0.0), LengthUnit::Pt),
            space_after_pt_text: format_length(p.space_after_pt.max(0.0), LengthUnit::Pt),
            left_indent_pt_text: format_length(p.indent_left_pt, indent_unit),
            right_indent_pt_text: format_length(p.indent_right_pt, indent_unit),
            special_indent,
            special_by_pt_text: format_length(special_by, indent_unit),
            contextual_spacing: p.contextual_spacing(),
            widow_control: p.widow_control(),
            keep_next: p.keep_next(),
            keep_lines: p.keep_lines(),
            page_break_before: p.page_break_before(),
            initial_suppress_auto_hyphens: suppress_auto_hyphens,
            suppress_auto_hyphens,
            suppress_auto_hyphens_editable,
            initial_suppress_line_numbers: suppress_line_numbers,
            suppress_line_numbers,
            suppress_line_numbers_editable,
            initial_composer_mode: composer_mode,
            composer_mode,
            composer_editable,
            font: FontDialogState::from_session(session),
            font_dirty: false,
            borders: BordersShadingDialogState::from_session(session),
            borders_dirty: false,
            tabs: TabsDialogState::from_session_with_system(session, measurement_system),
            tabs_dirty: false,
            default_tab_stop_text: format_length(
                f64::from(default_tab_twips.max(1)) / TWIPS_PER_PT,
                indent_unit,
            ),
            default_tab_stop_dirty: false,
            pad_top_pt_text: format_length(pad_top.max(0.0), LengthUnit::Pt),
            pad_bottom_pt_text: format_length(pad_bottom.max(0.0), LengthUnit::Pt),
            pad_left_pt_text: format_length(pad_left.max(0.0), LengthUnit::Pt),
            pad_right_pt_text: format_length(pad_right.max(0.0), LengthUnit::Pt),
            paddings_dirty: false,
            measurement_system,
            validation_error: None,
        }
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let indent_u = self.indent_unit();
        let before_pt =
            parse_bounded_length_pt(&self.space_before_pt_text, LengthUnit::Pt, 0.0, 1584.0, cat)?;
        let after_pt =
            parse_bounded_length_pt(&self.space_after_pt_text, LengthUnit::Pt, 0.0, 1584.0, cat)?;
        let left_pt =
            parse_bounded_length_pt(&self.left_indent_pt_text, indent_u, -1584.0, 1584.0, cat)?;
        let right_pt =
            parse_bounded_length_pt(&self.right_indent_pt_text, indent_u, -1584.0, 1584.0, cat)?;
        let special_pt =
            parse_bounded_length_pt(&self.special_by_pt_text, indent_u, 0.0, 1584.0, cat)?;

        let spacing_params = if self.line_rule == "auto" {
            let mult = parse_bounded_f64(&self.line_value_text, 0.05, 100.0, cat)?;
            json!({
                "multiple": mult,
                "beforePt": before_pt,
                "afterPt": after_pt,
            })
        } else {
            let pt =
                parse_bounded_length_pt(&self.line_value_text, LengthUnit::Pt, 1.0, 1584.0, cat)?;
            json!({
                "lineRule": self.line_rule,
                "line": (pt * TWIPS_PER_PT).round(),
                "beforePt": before_pt,
                "afterPt": after_pt,
            })
        };

        let left_twips = (left_pt * TWIPS_PER_PT).round() as i32;
        let right_twips = (right_pt * TWIPS_PER_PT).round() as i32;
        let special_twips = (special_pt * TWIPS_PER_PT).round() as i32;
        let indent_params = match self.special_indent {
            SpecialIndentKind::None => json!({
                "leftTwips": left_twips,
                "rightTwips": right_twips,
                "firstLineTwips": 0,
            }),
            SpecialIndentKind::FirstLine => json!({
                "leftTwips": left_twips,
                "rightTwips": right_twips,
                "firstLineTwips": special_twips,
            }),
            SpecialIndentKind::Hanging => json!({
                "leftTwips": left_twips,
                "rightTwips": right_twips,
                "hangingTwips": special_twips,
            }),
        };

        let mut cmds = vec![
            cmd_req("paragraph.align", json!({ "align": self.alignment })),
            cmd_req("paragraph.lineSpacing", spacing_params),
            cmd_req("paragraph.indent", indent_params),
            cmd_req(
                "paragraph.contextualSpacing",
                json!({ "value": self.contextual_spacing }),
            ),
            cmd_req(
                "paragraph.pagination",
                json!({
                    "widowControl": self.widow_control,
                    "keepNext": self.keep_next,
                    "keepLines": self.keep_lines,
                    "pageBreakBefore": self.page_break_before,
                }),
            ),
        ];
        self.append_conditional_paragraph_commands(&mut cmds, indent_u, cat)?;
        Ok(cmds)
    }

    fn append_conditional_paragraph_commands(
        &self,
        cmds: &mut Vec<CommandRequest>,
        indent_u: LengthUnit,
        cat: &Catalog,
    ) -> Result<(), String> {
        if self.suppress_auto_hyphens != self.initial_suppress_auto_hyphens {
            cmds.push(cmd_req(
                "paragraph.suppressAutoHyphens",
                json!({ "suppress": self.suppress_auto_hyphens }),
            ));
        }
        if self.suppress_line_numbers != self.initial_suppress_line_numbers {
            cmds.push(cmd_req(
                "paragraph.suppressLineNumbers",
                json!({ "suppress": self.suppress_line_numbers }),
            ));
        }
        if self.outline_level != self.initial_outline_level || self.bidi != self.initial_bidi {
            let mut patch = serde_json::Map::new();
            if self.outline_level != self.initial_outline_level {
                patch.insert(
                    "outlineLevel".to_owned(),
                    match self.outline_level {
                        Some(lvl) => json!(lvl),
                        None => Value::Null,
                    },
                );
            }
            if self.bidi != self.initial_bidi {
                patch.insert("bidi".to_owned(), json!(self.bidi));
            }
            cmds.push(cmd_req("paragraph.format", Value::Object(patch)));
        }
        if self.composer_mode != self.initial_composer_mode {
            let mode_str = match self.composer_mode {
                ParagraphComposerMode::Greedy => "greedy",
                ParagraphComposerMode::MultiLine => "multiLine",
            };
            cmds.push(cmd_req(
                "doc.setParagraphComposer",
                json!({ "mode": mode_str }),
            ));
        }
        if self.borders_dirty || self.paddings_dirty {
            let spaces = [
                ("top", self.borders.top, &self.pad_top_pt_text),
                ("left", self.borders.left, &self.pad_left_pt_text),
                ("bottom", self.borders.bottom, &self.pad_bottom_pt_text),
                ("right", self.borders.right, &self.pad_right_pt_text),
            ];
            let color = normalize_hex_or_auto(&self.borders.color_hex, true, cat)?
                .unwrap_or_else(|| "auto".to_owned());
            let mut edges = Vec::with_capacity(4);
            for (name, on, text) in spaces {
                let space_pt = parse_bounded_length_pt(text, LengthUnit::Pt, 0.0, 31.0, cat)?;
                let val = if on {
                    self.borders.border_style.as_str()
                } else {
                    "none"
                };
                edges.push(json!({
                    "edge": name,
                    "val": val,
                    "sizeEighthsPt": self.borders.width_eighths_pt,
                    "spacePt": space_pt.round() as u32,
                    "color": color,
                }));
            }
            cmds.push(cmd_req("paragraph.borders", json!({ "edges": edges })));
        }
        if self.borders_dirty {
            let shading = normalize_hex_or_auto(&self.borders.shading_fill_hex, true, cat)?
                .unwrap_or_else(|| "clear".to_owned());
            cmds.push(cmd_req("paragraph.shading", json!({ "fill": shading })));
        }
        if self.font_dirty {
            cmds.extend(self.font.validate_and_commands(cat)?);
        }
        if self.tabs_dirty {
            cmds.push(self.tabs.to_command()?);
        }
        if self.default_tab_stop_dirty {
            let pt =
                parse_bounded_length_pt(&self.default_tab_stop_text, indent_u, 0.05, 1584.0, cat)?;
            let twips = (pt * TWIPS_PER_PT).round().clamp(1.0, 31_680.0) as i32;
            cmds.push(cmd_req("doc.setDefaultTabStop", json!({ "twips": twips })));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabStopDraft {
    pub position_twips: i32,
    pub alignment: String,
    pub leader: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabsDialogState {
    pub stops: Vec<TabStopDraft>,
    pub initial_positions_twips: Vec<i32>,
    pub selected_index: Option<usize>,
    pub position_pt_text: String,
    pub alignment: String,
    pub leader: String,
    pub measurement_system: MeasurementSystem,
    pub validation_error: Option<String>,
}

impl Default for TabsDialogState {
    fn default() -> Self {
        Self {
            stops: Vec::new(),
            initial_positions_twips: Vec::new(),
            selected_index: None,
            position_pt_text: "1.27 cm".to_owned(),
            alignment: "left".to_owned(),
            leader: "none".to_owned(),
            measurement_system: MeasurementSystem::Metric,
            validation_error: None,
        }
    }
}

impl TabsDialogState {
    /// Returns the default tab position unit (`cm` for Metric, `in` for Imperial).
    #[must_use]
    pub const fn unit(&self) -> LengthUnit {
        self.measurement_system.default_length_unit()
    }

    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self::from_session_with_system(session, MeasurementSystem::from_locale(session.locale()))
    }

    #[must_use]
    pub fn from_session_with_system(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Self {
        let unit = measurement_system.default_length_unit();
        let caret = resolve_caret_formatting(session);
        let stops: Vec<TabStopDraft> = caret
            .paragraph_style
            .tab_stops
            .iter()
            .filter(|t| t.alignment != TabStopAlignment::Clear)
            .map(|t| TabStopDraft {
                position_twips: (t.position_pt * TWIPS_PER_PT).round() as i32,
                alignment: tab_align_str(t.alignment).to_owned(),
                leader: tab_leader_str(t.leader).to_owned(),
            })
            .collect();
        let initial_positions_twips: Vec<i32> = stops.iter().map(|s| s.position_twips).collect();
        let selected_index = (!stops.is_empty()).then_some(0);
        let first_pt = stops
            .first()
            .map_or(36.0, |s| f64::from(s.position_twips) / TWIPS_PER_PT);
        Self {
            stops,
            initial_positions_twips,
            selected_index,
            position_pt_text: format_length(first_pt, unit),
            alignment: "left".to_owned(),
            leader: "none".to_owned(),
            measurement_system,
            validation_error: None,
        }
    }

    pub fn set_or_add_stop(&mut self, cat: &Catalog) -> Result<(), String> {
        let unit = self.unit();
        let pt = parse_bounded_length_pt(&self.position_pt_text, unit, 0.0, 1584.0, cat)?;
        let pos_twips = (pt * TWIPS_PER_PT).round() as i32;
        if let Some(existing) = self
            .stops
            .iter_mut()
            .find(|s| s.position_twips == pos_twips)
        {
            existing.alignment = self.alignment.clone();
            existing.leader = self.leader.clone();
        } else {
            self.stops.push(TabStopDraft {
                position_twips: pos_twips,
                alignment: self.alignment.clone(),
                leader: self.leader.clone(),
            });
            self.stops.sort_by_key(|s| s.position_twips);
        }
        self.selected_index = self
            .stops
            .iter()
            .position(|s| s.position_twips == pos_twips);
        self.position_pt_text = format_length(f64::from(pos_twips) / TWIPS_PER_PT, unit);
        self.validation_error = None;
        Ok(())
    }

    pub fn remove_selected(&mut self) {
        if let Some(idx) = self.selected_index
            && idx < self.stops.len()
        {
            self.stops.remove(idx);
            self.selected_index = if self.stops.is_empty() {
                None
            } else {
                Some(idx.min(self.stops.len() - 1))
            };
        }
    }

    pub fn clear_all(&mut self) {
        self.stops.clear();
        self.selected_index = None;
        self.validation_error = None;
    }

    pub fn to_command(&self) -> Result<CommandRequest, String> {
        let stops_json: Vec<Value> = self
            .stops
            .iter()
            .map(|s| {
                json!({
                    "positionTwips": s.position_twips,
                    "alignment": s.alignment,
                    "leader": s.leader,
                })
            })
            .collect();
        Ok(cmd_req(
            "paragraph.tabs",
            json!({
                "stops": stops_json,
                "inForcePositionsTwips": self.initial_positions_twips,
            }),
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BordersShadingDialogState {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
    pub border_style: String,
    pub width_eighths_pt: u32,
    pub color_hex: String,
    pub shading_fill_hex: String,
    pub validation_error: Option<String>,
}

impl Default for BordersShadingDialogState {
    fn default() -> Self {
        Self {
            top: false,
            bottom: false,
            left: false,
            right: false,
            border_style: "single".to_owned(),
            width_eighths_pt: 6,
            color_hex: "000000".to_owned(),
            shading_fill_hex: "clear".to_owned(),
            validation_error: None,
        }
    }
}

impl BordersShadingDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let caret = resolve_caret_formatting(session);
        let p = &caret.paragraph_style;
        let mut out = Self::default();
        if let Some(bdr) = &p.borders {
            out.top = bdr.top.as_ref().is_some_and(|e| e.val.as_ref() != "none");
            out.bottom = bdr
                .bottom
                .as_ref()
                .is_some_and(|e| e.val.as_ref() != "none");
            out.left = bdr.left.as_ref().is_some_and(|e| e.val.as_ref() != "none");
            out.right = bdr.right.as_ref().is_some_and(|e| e.val.as_ref() != "none");
            if let Some(edge) = bdr
                .top
                .as_ref()
                .or(bdr.bottom.as_ref())
                .or(bdr.left.as_ref())
                .or(bdr.right.as_ref())
            {
                if edge.val.as_ref() != "none" {
                    out.border_style = edge.val.to_string();
                }
                if let Some(c) = edge.color {
                    out.color_hex = format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b);
                }
            }
        }
        if let Some(fill) = p.shading_color {
            out.shading_fill_hex = format!("{:02X}{:02X}{:02X}", fill.r, fill.g, fill.b);
        }
        out
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let color =
            normalize_hex_or_auto(&self.color_hex, true, cat)?.unwrap_or_else(|| "auto".to_owned());
        let shading = normalize_hex_or_auto(&self.shading_fill_hex, true, cat)?
            .unwrap_or_else(|| "clear".to_owned());
        let mut edges = Vec::with_capacity(4);
        for (name, on) in [
            ("top", self.top),
            ("left", self.left),
            ("bottom", self.bottom),
            ("right", self.right),
        ] {
            let val = if on {
                self.border_style.as_str()
            } else {
                "none"
            };
            edges.push(json!({
                "edge": name,
                "val": val,
                "sizeEighthsPt": self.width_eighths_pt,
                "spacePt": 4,
                "color": color,
            }));
        }
        Ok(vec![
            cmd_req("paragraph.borders", json!({ "edges": edges })),
            cmd_req("paragraph.shading", json!({ "fill": shading })),
        ])
    }
}

/// Modal state backing [`crate::state::ActiveDialog::DropCap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropCapDialogState {
    pub mode: DropCapMode,
    pub font_family: String,
    pub lines_text: String,
    pub char_count_text: String,
    pub distance_pt_text: String,
    pub validation_error: Option<String>,
}

impl Default for DropCapDialogState {
    fn default() -> Self {
        Self {
            mode: DropCapMode::None,
            font_family: String::new(),
            lines_text: DropCapSpec::DEFAULT_LINES.to_string(),
            char_count_text: DropCapSpec::MIN_CHARS.to_string(),
            distance_pt_text: format_length(0.0, LengthUnit::Pt),
            validation_error: None,
        }
    }
}

fn find_preceding_sibling_para(
    elem: &OoxmlElement,
    target_id: rocx_contracts::NodeId,
) -> Option<&OoxmlElement> {
    let mut prev_para: Option<&OoxmlElement> = None;
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.id == target_id {
            return prev_para;
        }
        if ce.kind == NodeKind::Paragraph || ce.is_wml("p") {
            prev_para = Some(ce);
        } else if !rocx_store::is_non_content_block_marker(ce) {
            prev_para = None;
            if let Some(hit) = find_preceding_sibling_para(ce, target_id) {
                return Some(hit);
            }
        }
    }
    None
}

impl DropCapDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let sel = session.ordered_selection();
        let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
            return Self::default();
        };
        let target_id = sel.start.paragraph_id;
        let spec = find_element_in_part(part, target_id)
            .and_then(read_drop_cap_spec)
            .or_else(|| {
                find_preceding_sibling_para(&part.root, target_id).and_then(read_drop_cap_spec)
            });
        let Some(dc) = spec else {
            return Self::default();
        };
        Self {
            mode: dc.mode,
            font_family: dc.font_family.unwrap_or_default(),
            lines_text: dc.lines.to_string(),
            char_count_text: dc.char_count.to_string(),
            distance_pt_text: format_length(
                f64::from(dc.distance_twips) / TWIPS_PER_PT,
                LengthUnit::Pt,
            ),
            validation_error: None,
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let lines = parse_bounded_usize(
            &self.lines_text,
            usize::from(DropCapSpec::MIN_LINES),
            usize::from(DropCapSpec::MAX_LINES),
            cat,
        )?;
        let char_count = parse_bounded_usize(
            &self.char_count_text,
            usize::from(DropCapSpec::MIN_CHARS),
            usize::from(DropCapSpec::MAX_CHARS),
            cat,
        )?;
        let distance_pt =
            parse_bounded_length_pt(&self.distance_pt_text, LengthUnit::Pt, 0.0, 72.0, cat)?;
        if self.mode == DropCapMode::None {
            return Ok(cmd_req("paragraph.dropCap", json!({ "mode": "none" })));
        }
        let mode_str = match self.mode {
            DropCapMode::Dropped => "dropped",
            DropCapMode::InMargin => "inMargin",
            DropCapMode::None => "none",
        };
        let mut obj = serde_json::Map::new();
        obj.insert("mode".to_owned(), Value::String(mode_str.to_owned()));
        obj.insert("lines".to_owned(), json!(lines));
        obj.insert("charCount".to_owned(), json!(char_count));
        obj.insert("distancePt".to_owned(), json!(distance_pt));
        let trimmed_font = self.font_family.trim();
        if !trimmed_font.is_empty() {
            obj.insert(
                "fontFamily".to_owned(),
                Value::String(trimmed_font.to_owned()),
            );
        }
        Ok(cmd_req("paragraph.dropCap", Value::Object(obj)))
    }
}

/// Modal state backing [`crate::state::ActiveDialog::LineNumbers`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineNumbersDialogState {
    pub enabled: bool,
    pub restart: LineNumberRestart,
    pub start_at_text: String,
    pub count_by_text: String,
    pub from_text_pt_text: String,
    pub suppress_paragraph: bool,
    pub initial_suppress_paragraph: bool,
    pub validation_error: Option<String>,
}

impl Default for LineNumbersDialogState {
    fn default() -> Self {
        Self {
            enabled: false,
            restart: LineNumberRestart::NewPage,
            start_at_text: "1".to_owned(),
            count_by_text: "1".to_owned(),
            from_text_pt_text: format_length(18.0, LengthUnit::Pt),
            suppress_paragraph: false,
            initial_suppress_paragraph: false,
            validation_error: None,
        }
    }
}

impl LineNumbersDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let sel = session.ordered_selection();
        let anchor = matches!(session.selection().story(), StoryScope::Body)
            .then_some(sel.start.paragraph_id);
        let ln_opt = read_section_line_numbering(session.package(), anchor);
        let suppress = resolve_caret_formatting(session)
            .paragraph_style
            .suppress_line_numbers();
        match ln_opt {
            Some(ln) => Self {
                enabled: true,
                restart: ln.restart,
                start_at_text: ln.start.to_string(),
                count_by_text: ln.count_by.to_string(),
                from_text_pt_text: format_length(
                    ln.distance_twips
                        .map_or(18.0, |tw| f64::from(tw) / TWIPS_PER_PT),
                    LengthUnit::Pt,
                ),
                suppress_paragraph: suppress,
                initial_suppress_paragraph: suppress,
                validation_error: None,
            },
            None => Self {
                suppress_paragraph: suppress,
                initial_suppress_paragraph: suppress,
                ..Self::default()
            },
        }
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let mut cmds = Vec::with_capacity(2);
        if self.enabled {
            let start = parse_bounded_usize(&self.start_at_text, 1, 32_767, cat)?;
            let count_by = parse_bounded_usize(&self.count_by_text, 1, 100, cat)?;
            let from_text_pt =
                parse_bounded_length_pt(&self.from_text_pt_text, LengthUnit::Pt, 0.0, 720.0, cat)?;
            let distance_twips = (from_text_pt * TWIPS_PER_PT).round() as i32;
            let mode = match self.restart {
                LineNumberRestart::NewPage => "restartPage",
                LineNumberRestart::NewSection => "restartSection",
                LineNumberRestart::Continuous => "continuous",
            };
            cmds.push(cmd_req(
                "layout.lineNumbers",
                json!({
                    "mode": mode,
                    "start": start,
                    "countBy": count_by,
                    "distanceTwips": distance_twips,
                }),
            ));
        } else {
            cmds.push(cmd_req("layout.lineNumbers", json!({ "mode": "none" })));
        }
        if self.suppress_paragraph != self.initial_suppress_paragraph {
            cmds.push(cmd_req(
                "paragraph.suppressLineNumbers",
                json!({ "suppress": self.suppress_paragraph }),
            ));
        }
        Ok(cmds)
    }
}

/// Modal state backing [`crate::state::ActiveDialog::MultilevelList`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultilevelListDialogState {
    pub selected_preset: String,
    pub active_level: u8,
    pub levels: [MultilevelListLevelSpec; 9],
    pub available_styles: Vec<String>,
    pub list_style_name: String,
    pub loaded_style_id: Option<String>,
    pub loaded_style_name: String,
    pub apply_to_selection: bool,
    pub start_at_text: String,
    pub lvl_text_input: String,
    pub left_indent_pt_text: String,
    pub hanging_indent_pt_text: String,
    pub validation_error: Option<String>,
}

fn default_multilevel_levels(preset_id: &str) -> [MultilevelListLevelSpec; 9] {
    let spec = MultilevelListSpec::preset(preset_id)
        .or_else(|| MultilevelListSpec::preset("decimalOutline"));
    let mut out = std::array::from_fn(|idx| MultilevelListLevelSpec {
        ilvl: idx as u8,
        start: 1,
        num_fmt: "decimal".to_owned(),
        custom_format: None,
        lvl_text: format!("%{}.", idx + 1),
        lvl_jc: "left".to_owned(),
        suff: "tab".to_owned(),
        is_lgl: false,
        lvl_restart: None,
        linked_style_id: None,
        indent_left_twips: 360 * (idx as i32 + 1),
        hanging_twips: 360,
    });
    if let Some(s) = spec {
        for lvl in s.levels {
            if let Some(slot) = out.get_mut(usize::from(lvl.ilvl)) {
                *slot = lvl;
            }
        }
    }
    out
}

fn derive_style_id_from_name(raw_name: &str) -> Option<String> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(trimmed.len() + 4);
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        }
    }
    if out.is_empty()
        || !out
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        out.insert_str(0, "List");
    }
    Some(out.chars().take(64).collect())
}

impl Default for MultilevelListDialogState {
    fn default() -> Self {
        let levels = default_multilevel_levels("decimalOutline");
        let lvl0 = &levels[0];
        let available_styles = (1..=9).map(|n| format!("Heading{n}")).collect();
        Self {
            selected_preset: "decimalOutline".to_owned(),
            active_level: 0,
            start_at_text: lvl0.start.to_string(),
            lvl_text_input: lvl0.lvl_text.clone(),
            left_indent_pt_text: format_length(
                f64::from(lvl0.indent_left_twips) / TWIPS_PER_PT,
                LengthUnit::Pt,
            ),
            hanging_indent_pt_text: format_length(
                f64::from(lvl0.hanging_twips) / TWIPS_PER_PT,
                LengthUnit::Pt,
            ),
            levels,
            available_styles,
            list_style_name: String::new(),
            loaded_style_id: None,
            loaded_style_name: String::new(),
            apply_to_selection: true,
            validation_error: None,
        }
    }
}

impl MultilevelListDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self::default();
        let mut style_ids: BTreeSet<String> = (1..=9).map(|n| format!("Heading{n}")).collect();
        for s in list_styles(session.package()) {
            if s.kind == StyleKind::Paragraph {
                style_ids.insert(s.style_id);
            }
        }
        st.available_styles = style_ids.into_iter().collect();

        let caret_num_id = {
            let story = session.selection().story();
            let ordered = session.ordered_selection();
            story_part_ref(session.package(), story)
                .and_then(|part| find_element_in_part(part, ordered.start.paragraph_id))
                .and_then(|para| {
                    let cascade = rocx_layout::StyleCascade::from_package(
                        session.package(),
                        &rocx_layout::ThemeCatalog::from_package(session.package()),
                        &rocx_layout::CompatibilityProfile::from_package(session.package()),
                    );
                    let ppr = find_wml_child(para, "pPr");
                    let style_id = ppr
                        .and_then(|p| find_wml_child(p, "pStyle"))
                        .and_then(|s| s.wml_attr("val"));
                    let resolved = cascade.resolve_paragraph(style_id, ppr, None);
                    resolved
                        .num_id
                        .as_deref()
                        .map(|nid| (nid.to_owned(), resolved.ilvl.unwrap_or(0)))
                })
        };
        if let Some((num_id, ilvl)) = caret_num_id
            && let Some(def) = list_numbering_definitions(session.package())
                .into_iter()
                .find(|d| d.num_id == num_id)
        {
            for lvl in def.levels {
                if let Some(slot) = st.levels.get_mut(usize::from(lvl.ilvl)) {
                    *slot = lvl;
                }
            }
            st.selected_preset = "custom".to_owned();
            st.active_level = ilvl.min(8);
            if let Some(style_id) = def.style_id {
                let display = def.name.unwrap_or_else(|| style_id.clone());
                st.list_style_name = display.clone();
                st.loaded_style_name = display;
                st.loaded_style_id = Some(style_id);
            }
            st.sync_inputs_from_active_level();
        }
        st
    }

    pub fn sync_inputs_from_active_level(&mut self) {
        let lvl = &self.levels[usize::from(self.active_level.min(8))];
        self.start_at_text = lvl.start.to_string();
        self.lvl_text_input = lvl.lvl_text.clone();
        self.left_indent_pt_text = format_length(
            f64::from(lvl.indent_left_twips) / TWIPS_PER_PT,
            LengthUnit::Pt,
        );
        self.hanging_indent_pt_text =
            format_length(f64::from(lvl.hanging_twips) / TWIPS_PER_PT, LengthUnit::Pt);
    }

    pub fn flush_active_level_inputs(&mut self) {
        let idx = usize::from(self.active_level.min(8));
        if let Ok(start) = self.start_at_text.trim().parse::<u32>() {
            self.levels[idx].start = start.min(999_999);
        }
        self.levels[idx].lvl_text = self.lvl_text_input.chars().take(64).collect();
        if let Ok(left_pt) = eval_length_pt(&self.left_indent_pt_text, LengthUnit::Pt) {
            self.levels[idx].indent_left_twips =
                (left_pt.clamp(0.0, 1584.0) * TWIPS_PER_PT).round() as i32;
        }
        if let Ok(hang_pt) = eval_length_pt(&self.hanging_indent_pt_text, LengthUnit::Pt) {
            self.levels[idx].hanging_twips =
                (hang_pt.clamp(0.0, 1584.0) * TWIPS_PER_PT).round() as i32;
        }
    }

    pub fn apply_preset(&mut self, preset_id: &str) {
        self.selected_preset = preset_id.to_owned();
        self.levels = default_multilevel_levels(preset_id);
        self.apply_to_selection = !matches!(preset_id, "headingChapter" | "chapterPrefix");
        self.sync_inputs_from_active_level();
        self.validation_error = None;
    }

    pub fn select_level(&mut self, next_level: u8) {
        self.flush_active_level_inputs();
        self.active_level = next_level.min(8);
        self.sync_inputs_from_active_level();
        self.validation_error = None;
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let mut cloned = self.clone();
        let start = parse_bounded_usize(&self.start_at_text, 0, 999_999, cat)? as u32;
        let left_pt =
            parse_bounded_length_pt(&self.left_indent_pt_text, LengthUnit::Pt, 0.0, 1584.0, cat)?;
        let hang_pt = parse_bounded_length_pt(
            &self.hanging_indent_pt_text,
            LengthUnit::Pt,
            0.0,
            1584.0,
            cat,
        )?;
        if self.lvl_text_input.chars().count() > 64 {
            return Err(cat.translate("dialogs.invalidNumber"));
        }
        let idx = usize::from(cloned.active_level.min(8));
        cloned.levels[idx].start = start;
        cloned.levels[idx].lvl_text = self.lvl_text_input.clone();
        cloned.levels[idx].indent_left_twips = (left_pt * TWIPS_PER_PT).round() as i32;
        cloned.levels[idx].hanging_twips = (hang_pt * TWIPS_PER_PT).round() as i32;

        let levels_json: Vec<Value> = cloned
            .levels
            .iter()
            .map(|l| {
                json!({
                    "ilvl": l.ilvl,
                    "start": l.start,
                    "numFmt": l.num_fmt,
                    "lvlText": l.lvl_text,
                    "lvlJc": l.lvl_jc,
                    "suff": l.suff,
                    "isLgl": l.is_lgl,
                    "lvlRestart": l.lvl_restart,
                    "linkedStyleId": l.linked_style_id,
                    "indentLeftTwips": l.indent_left_twips,
                    "hangingTwips": l.hanging_twips,
                })
            })
            .collect();
        let mut payload = serde_json::Map::new();
        payload.insert("levels".to_owned(), Value::Array(levels_json));
        payload.insert("initialLevel".to_owned(), json!(cloned.active_level));
        payload.insert(
            "applyToSelection".to_owned(),
            json!(cloned.apply_to_selection),
        );
        let trimmed_name = cloned.list_style_name.trim();
        if !trimmed_name.is_empty() {
            payload.insert("name".to_owned(), Value::String(trimmed_name.to_owned()));
            let style_id = if trimmed_name == cloned.loaded_style_name.trim() {
                cloned
                    .loaded_style_id
                    .clone()
                    .or_else(|| derive_style_id_from_name(trimmed_name))
            } else {
                derive_style_id_from_name(trimmed_name)
            };
            if let Some(sid) = style_id {
                payload.insert("styleId".to_owned(), Value::String(sid));
            }
        }
        Ok(cmd_req("list.multilevel", Value::Object(payload)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSetupDialogState {
    pub preset: String,
    pub orientation: String,
    pub width_in_text: String,
    pub height_in_text: String,
    pub margin_top_in_text: String,
    pub margin_bottom_in_text: String,
    pub margin_left_in_text: String,
    pub margin_right_in_text: String,
    pub mirror_margins: bool,
    pub gutter_text: String,
    pub rtl_gutter: bool,
    pub vertical_align: String,
    pub columns_count_text: String,
    pub columns_space_text: String,
    pub columns_separator: bool,
    pub measurement_system: MeasurementSystem,
    pub validation_error: Option<String>,
}

impl Default for PageSetupDialogState {
    fn default() -> Self {
        Self {
            preset: "letter".to_owned(),
            orientation: "portrait".to_owned(),
            width_in_text: "21.59 cm".to_owned(),
            height_in_text: "27.94 cm".to_owned(),
            margin_top_in_text: "2.54 cm".to_owned(),
            margin_bottom_in_text: "2.54 cm".to_owned(),
            margin_left_in_text: "2.54 cm".to_owned(),
            margin_right_in_text: "2.54 cm".to_owned(),
            mirror_margins: false,
            gutter_text: "0.00 cm".to_owned(),
            rtl_gutter: false,
            vertical_align: "top".to_owned(),
            columns_count_text: "1".to_owned(),
            columns_space_text: "1.27 cm".to_owned(),
            columns_separator: false,
            measurement_system: MeasurementSystem::Metric,
            validation_error: None,
        }
    }
}

impl PageSetupDialogState {
    /// Returns the default page size/margin unit (`cm` for Metric, `in` for Imperial).
    #[must_use]
    pub const fn unit(&self) -> LengthUnit {
        self.measurement_system.default_length_unit()
    }

    #[must_use]
    pub fn default_for_lang(lang_tag: &str, measurement_system: MeasurementSystem) -> Self {
        let unit = measurement_system.default_length_unit();
        let (w_tw, h_tw) = default_page_size_twips_for_lang(lang_tag);
        let preset = default_paper_format_id_for_lang(lang_tag).to_owned();
        Self {
            preset,
            orientation: "portrait".to_owned(),
            width_in_text: format_length(f64::from(w_tw) / TWIPS_PER_PT, unit),
            height_in_text: format_length(f64::from(h_tw) / TWIPS_PER_PT, unit),
            margin_top_in_text: format_length(72.0, unit),
            margin_bottom_in_text: format_length(72.0, unit),
            margin_left_in_text: format_length(72.0, unit),
            margin_right_in_text: format_length(72.0, unit),
            mirror_margins: false,
            gutter_text: format_length(0.0, unit),
            rtl_gutter: false,
            vertical_align: "top".to_owned(),
            columns_count_text: "1".to_owned(),
            columns_space_text: format_length(36.0, unit),
            columns_separator: false,
            measurement_system,
            validation_error: None,
        }
    }

    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self::from_session_with_system(session, MeasurementSystem::from_locale(session.locale()))
    }

    #[must_use]
    pub fn from_session_with_system(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Self {
        let unit = measurement_system.default_length_unit();
        let pkg = session.package();
        let mirror_margins = settings_part_id(pkg)
            .and_then(|sid| pkg.part(&sid))
            .and_then(|part| find_wml_child(&part.root, "mirrorMargins"))
            .is_some_and(|el| !matches!(el.wml_attr("val"), Some("0" | "false" | "off")));
        let proofing_lang = resolve_caret_formatting(session).proofing_lang;
        let lang_tag = proofing_lang
            .as_deref()
            .unwrap_or_else(|| session.locale().bcp47_tag());
        let mut out = Self::default_for_lang(lang_tag, measurement_system);
        out.mirror_margins = mirror_margins;
        let sect = find_body_sect_pr(&pkg.main_part().root);
        let Some(sect_el) = sect else {
            return out;
        };
        if let Some(pg_sz) = find_wml_child(sect_el, "pgSz") {
            let (def_w_tw, def_h_tw) = default_page_size_twips_for_lang(lang_tag);
            let w_tw = parse_attr_i32(pg_sz, "w").unwrap_or(def_w_tw as i32);
            let h_tw = parse_attr_i32(pg_sz, "h").unwrap_or(def_h_tw as i32);
            let orient = pg_sz.wml_attr("orient").unwrap_or("portrait");
            out.orientation = if orient == "landscape" || w_tw > h_tw {
                "landscape".to_owned()
            } else {
                "portrait".to_owned()
            };
            out.width_in_text = format_length(f64::from(w_tw) / TWIPS_PER_PT, unit);
            out.height_in_text = format_length(f64::from(h_tw) / TWIPS_PER_PT, unit);
            out.preset = detect_paper_format_id(w_tw, h_tw).to_owned();
        }
        if let Some(pg_mar) = find_wml_child(sect_el, "pgMar") {
            let top = parse_attr_i32(pg_mar, "top").unwrap_or(1_440);
            let bottom = parse_attr_i32(pg_mar, "bottom").unwrap_or(1_440);
            let left = parse_attr_i32(pg_mar, "left").unwrap_or(1_440);
            let right = parse_attr_i32(pg_mar, "right").unwrap_or(1_440);
            let gutter = parse_attr_i32(pg_mar, "gutter").unwrap_or(0).max(0);
            out.margin_top_in_text = format_length(f64::from(top) / TWIPS_PER_PT, unit);
            out.margin_bottom_in_text = format_length(f64::from(bottom) / TWIPS_PER_PT, unit);
            out.margin_left_in_text = format_length(f64::from(left) / TWIPS_PER_PT, unit);
            out.margin_right_in_text = format_length(f64::from(right) / TWIPS_PER_PT, unit);
            out.gutter_text = format_length(f64::from(gutter) / TWIPS_PER_PT, unit);
        }
        out.rtl_gutter = find_wml_child(sect_el, "rtlGutter")
            .is_some_and(|el| !matches!(el.wml_attr("val"), Some("0" | "false" | "off")));
        if let Some(valign) = find_wml_child(sect_el, "vAlign").and_then(|e| e.wml_attr("val")) {
            out.vertical_align = match valign {
                "center" | "both" | "bottom" => valign.to_owned(),
                _ => "top".to_owned(),
            };
        }
        if let Some(cols) = find_wml_child(sect_el, "cols") {
            let count = parse_attr_i32(cols, "num").unwrap_or(1).clamp(1, 45);
            let space_tw = parse_attr_i32(cols, "space").unwrap_or(720).max(0);
            out.columns_count_text = count.to_string();
            out.columns_space_text = format_length(f64::from(space_tw) / TWIPS_PER_PT, unit);
            out.columns_separator = cols
                .wml_attr("sep")
                .is_some_and(|v| !matches!(v, "0" | "false" | "off"));
        }
        out
    }

    pub fn select_preset(&mut self, preset: &str) {
        self.preset = preset.to_owned();
        let Some(spec) = paper_format_by_id(preset) else {
            return;
        };
        let (pw_tw, ph_tw) = if self.orientation == "landscape" {
            (spec.height_twips, spec.width_twips)
        } else {
            (spec.width_twips, spec.height_twips)
        };
        let unit = self.unit();
        self.width_in_text = format_length(f64::from(pw_tw) / TWIPS_PER_PT, unit);
        self.height_in_text = format_length(f64::from(ph_tw) / TWIPS_PER_PT, unit);
    }

    pub fn select_orientation(&mut self, orientation: &str) {
        if self.orientation == orientation {
            return;
        }
        self.orientation = orientation.to_owned();
        std::mem::swap(&mut self.width_in_text, &mut self.height_in_text);
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let unit = self.unit();
        let w_pt = parse_bounded_length_pt(&self.width_in_text, unit, 72.0, 1584.0, cat)?;
        let h_pt = parse_bounded_length_pt(&self.height_in_text, unit, 72.0, 1584.0, cat)?;
        let m_top_pt = parse_bounded_length_pt(&self.margin_top_in_text, unit, 0.0, 720.0, cat)?;
        let m_bot_pt = parse_bounded_length_pt(&self.margin_bottom_in_text, unit, 0.0, 720.0, cat)?;
        let m_left_pt = parse_bounded_length_pt(&self.margin_left_in_text, unit, 0.0, 720.0, cat)?;
        let m_right_pt =
            parse_bounded_length_pt(&self.margin_right_in_text, unit, 0.0, 720.0, cat)?;
        let gutter_pt = parse_bounded_length_pt(&self.gutter_text, unit, 0.0, 720.0, cat)?;
        let col_count = parse_bounded_usize(&self.columns_count_text, 1, 45, cat)?;
        let col_space_pt =
            parse_bounded_length_pt(&self.columns_space_text, unit, 0.0, 720.0, cat)?;
        let (mut w_tw, mut h_tw) = (
            (w_pt * TWIPS_PER_PT).round() as i32,
            (h_pt * TWIPS_PER_PT).round() as i32,
        );
        if (self.orientation == "landscape" && w_tw < h_tw)
            || (self.orientation == "portrait" && w_tw > h_tw)
        {
            std::mem::swap(&mut w_tw, &mut h_tw);
        }
        Ok(vec![cmd_req(
            "section.pageSetupExtended",
            json!({
                "pageWidthTwips": w_tw,
                "pageHeightTwips": h_tw,
                "orientation": self.orientation,
                "marginTopTwips": (m_top_pt * TWIPS_PER_PT).round() as i32,
                "marginBottomTwips": (m_bot_pt * TWIPS_PER_PT).round() as i32,
                "marginLeftTwips": (m_left_pt * TWIPS_PER_PT).round() as i32,
                "marginRightTwips": (m_right_pt * TWIPS_PER_PT).round() as i32,
                "gutterTwips": (gutter_pt * TWIPS_PER_PT).round() as i32,
                "rtlGutter": self.rtl_gutter,
                "mirrorMargins": self.mirror_margins,
                "verticalAlign": self.vertical_align,
                "columns": {
                    "count": col_count,
                    "spaceTwips": (col_space_pt * TWIPS_PER_PT).round() as i32,
                    "equalWidth": true,
                    "separator": self.columns_separator,
                },
            }),
        )])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageBordersDialogState {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
    pub border_style: String,
    pub width_eighths_pt: u32,
    pub space_pt_text: String,
    pub color_hex: String,
    pub offset_from: String,
    pub display: String,
    pub z_order: String,
    pub validation_error: Option<String>,
}

impl Default for PageBordersDialogState {
    fn default() -> Self {
        Self {
            top: false,
            bottom: false,
            left: false,
            right: false,
            border_style: "single".to_owned(),
            width_eighths_pt: 6,
            space_pt_text: "24 pt".to_owned(),
            color_hex: "000000".to_owned(),
            offset_from: "page".to_owned(),
            display: "allPages".to_owned(),
            z_order: "front".to_owned(),
            validation_error: None,
        }
    }
}

impl PageBordersDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut out = Self::default();
        let Some(sect_el) = find_body_sect_pr(&session.package().main_part().root) else {
            return out;
        };
        let Some(pg_bdr) = find_wml_child(sect_el, "pgBorders") else {
            return out;
        };
        if let Some(off) = pg_bdr.wml_attr("offsetFrom")
            && (off == "page" || off == "text")
        {
            out.offset_from = off.to_owned();
        }
        if let Some(disp) = pg_bdr.wml_attr("display")
            && matches!(disp, "allPages" | "firstPage" | "notFirstPage")
        {
            out.display = disp.to_owned();
        }
        if let Some(zo) = pg_bdr.wml_attr("zOrder")
            && (zo == "front" || zo == "back")
        {
            out.z_order = zo.to_owned();
        }
        let mut sample: Option<&OoxmlElement> = None;
        for (edge_name, slot) in [
            ("top", &mut out.top),
            ("bottom", &mut out.bottom),
            ("left", &mut out.left),
            ("right", &mut out.right),
        ] {
            if let Some(edge) = find_wml_child(pg_bdr, edge_name)
                && !matches!(edge.wml_attr("val"), Some("none" | "nil"))
            {
                *slot = true;
                if sample.is_none() {
                    sample = Some(edge);
                }
            }
        }
        if let Some(edge) = sample {
            if let Some(val) = edge.wml_attr("val")
                && !matches!(val, "none" | "nil")
            {
                out.border_style = val.to_owned();
            }
            if let Some(sz) = parse_attr_i32(edge, "sz") {
                out.width_eighths_pt = sz.clamp(1, 255) as u32;
            }
            if let Some(sp) = parse_attr_i32(edge, "space") {
                out.space_pt_text = format!("{} pt", sp.clamp(0, 31));
            }
            if let Some(color) = edge.wml_attr("color") {
                let cleaned = color.trim().strip_prefix('#').unwrap_or(color.trim());
                if !cleaned.is_empty() {
                    out.color_hex = if cleaned.eq_ignore_ascii_case("auto") {
                        "auto".to_owned()
                    } else {
                        cleaned.to_ascii_uppercase()
                    };
                }
            }
        }
        out
    }

    pub fn apply_preset(&mut self, preset: &str) {
        match preset {
            "none" => {
                self.top = false;
                self.bottom = false;
                self.left = false;
                self.right = false;
            }
            "box" => {
                self.top = true;
                self.bottom = true;
                self.left = true;
                self.right = true;
                self.z_order = "front".to_owned();
            }
            "shadow" => {
                self.top = true;
                self.bottom = true;
                self.left = true;
                self.right = true;
                self.width_eighths_pt = self.width_eighths_pt.max(12);
                self.z_order = "back".to_owned();
            }
            _ => {}
        }
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let color =
            normalize_hex_or_auto(&self.color_hex, true, cat)?.unwrap_or_else(|| "auto".to_owned());
        let space_pt = parse_bounded_length_pt(&self.space_pt_text, LengthUnit::Pt, 0.0, 31.0, cat)?
            .round() as u32;
        let mut edges = Vec::new();
        for (name, enabled) in [
            ("top", self.top),
            ("left", self.left),
            ("bottom", self.bottom),
            ("right", self.right),
        ] {
            if enabled {
                edges.push(json!({
                    "edge": name,
                    "val": self.border_style,
                    "sizeEighthsPt": self.width_eighths_pt,
                    "spacePt": space_pt,
                    "color": color,
                }));
            }
        }
        Ok(vec![cmd_req(
            "section.pageBorders",
            json!({
                "offsetFrom": self.offset_from,
                "display": self.display,
                "zOrder": self.z_order,
                "edges": edges,
            }),
        )])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TableBorderScope {
    #[default]
    Keep,
    All,
    Outside,
    None,
}

/// Active category tab inside [`crate::state::ActiveDialog::TableProperties`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TableAdvancedTab {
    #[default]
    Table,
    Row,
    Column,
    Cell,
    BordersAndBackground,
    TablePosition,
    TextWrapping,
    AlternativeText,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TablePropertiesDialogState {
    pub has_table: bool,
    pub table_id: Option<u64>,
    pub table_alignment: String,
    pub table_width_pt_text: String,
    pub column_widths_pt_text: String,
    pub initial_column_widths_twips: Vec<i32>,
    pub column_count: usize,
    pub header_row_repeat: bool,
    pub cell_valign: String,
    pub cell_fill_hex: String,
    pub border_scope: TableBorderScope,
    pub border_style: String,
    pub border_color_hex: String,
    pub border_width_eighths: u32,
    pub measurement_system: MeasurementSystem,
    pub validation_error: Option<String>,
    pub active_tab: TableAdvancedTab,
    pub table_width_enabled: bool,
    pub table_width_unit: String,
    pub table_indent_pt_text: String,
    pub auto_fit: bool,
    pub def_mar_top_text: String,
    pub def_mar_left_text: String,
    pub def_mar_bottom_text: String,
    pub def_mar_right_text: String,
    pub cell_spacing_enabled: bool,
    pub cell_spacing_text: String,
    pub advanced_table_dirty: bool,
    pub row_ids: Vec<u64>,
    pub selected_row_index: usize,
    pub row_height_enabled: bool,
    pub row_height_text: String,
    pub row_height_rule: String,
    pub row_allow_break: bool,
    pub row_alignment: String,
    pub row_h_align: String,
    pub row_v_align: String,
    pub row_dirty: bool,
    pub selected_col_index: usize,
    pub col_width_enabled: bool,
    pub col_width_text: String,
    pub col_width_unit: String,
    pub col_h_align: String,
    pub col_v_align: String,
    pub col_dirty: bool,
    pub cell_width_enabled: bool,
    pub cell_width_text: String,
    pub cell_width_unit: String,
    pub cell_use_default_margins: bool,
    pub cell_mar_top_text: String,
    pub cell_mar_left_text: String,
    pub cell_mar_bottom_text: String,
    pub cell_mar_right_text: String,
    pub cell_wrap_text: bool,
    pub cell_h_align: String,
    pub cell_dirty: bool,
    pub wrap_around: bool,
    pub pos_horz_anchor: String,
    pub pos_vert_anchor: String,
    pub pos_x_text: String,
    pub pos_y_text: String,
    pub pos_dist_top_text: String,
    pub pos_dist_left_text: String,
    pub pos_dist_bottom_text: String,
    pub pos_dist_right_text: String,
    pub pos_allow_overlap: bool,
    pub alt_title: String,
    pub alt_description: String,
}

impl Default for TablePropertiesDialogState {
    fn default() -> Self {
        Self {
            has_table: false,
            table_id: None,
            table_alignment: "left".to_owned(),
            table_width_pt_text: "16.51 cm".to_owned(),
            column_widths_pt_text: String::new(),
            initial_column_widths_twips: Vec::new(),
            column_count: 0,
            header_row_repeat: false,
            cell_valign: "top".to_owned(),
            cell_fill_hex: "clear".to_owned(),
            border_scope: TableBorderScope::Keep,
            border_style: "single".to_owned(),
            border_color_hex: "000000".to_owned(),
            border_width_eighths: 4,
            measurement_system: MeasurementSystem::Metric,
            validation_error: None,
            active_tab: TableAdvancedTab::Table,
            table_width_enabled: true,
            table_width_unit: "dxa".to_owned(),
            table_indent_pt_text: "0 cm".to_owned(),
            auto_fit: true,
            def_mar_top_text: "0 cm".to_owned(),
            def_mar_left_text: "0.19 cm".to_owned(),
            def_mar_bottom_text: "0 cm".to_owned(),
            def_mar_right_text: "0.19 cm".to_owned(),
            cell_spacing_enabled: false,
            cell_spacing_text: "0 cm".to_owned(),
            advanced_table_dirty: false,
            row_ids: Vec::new(),
            selected_row_index: 0,
            row_height_enabled: false,
            row_height_text: "0.5 cm".to_owned(),
            row_height_rule: "atLeast".to_owned(),
            row_allow_break: true,
            row_alignment: "left".to_owned(),
            row_h_align: "left".to_owned(),
            row_v_align: "top".to_owned(),
            row_dirty: false,
            selected_col_index: 0,
            col_width_enabled: true,
            col_width_text: "3 cm".to_owned(),
            col_width_unit: "dxa".to_owned(),
            col_h_align: "left".to_owned(),
            col_v_align: "top".to_owned(),
            col_dirty: false,
            cell_width_enabled: false,
            cell_width_text: "3 cm".to_owned(),
            cell_width_unit: "dxa".to_owned(),
            cell_use_default_margins: true,
            cell_mar_top_text: "0 cm".to_owned(),
            cell_mar_left_text: "0.19 cm".to_owned(),
            cell_mar_bottom_text: "0 cm".to_owned(),
            cell_mar_right_text: "0.19 cm".to_owned(),
            cell_wrap_text: true,
            cell_h_align: "left".to_owned(),
            cell_dirty: false,
            wrap_around: false,
            pos_horz_anchor: "margin".to_owned(),
            pos_vert_anchor: "text".to_owned(),
            pos_x_text: "0 cm".to_owned(),
            pos_y_text: "0 cm".to_owned(),
            pos_dist_top_text: "0 cm".to_owned(),
            pos_dist_left_text: "0.32 cm".to_owned(),
            pos_dist_bottom_text: "0 cm".to_owned(),
            pos_dist_right_text: "0.32 cm".to_owned(),
            pos_allow_overlap: true,
            alt_title: String::new(),
            alt_description: String::new(),
        }
    }
}

fn read_first_para_h_align(tc: &OoxmlElement) -> Option<&'static str> {
    let p = tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)?;
    let p_pr = find_wml_child(p, "pPr")?;
    match find_wml_child(p_pr, "jc").and_then(|e| e.wml_attr("val")) {
        Some("left") => Some("left"),
        Some("center") => Some("center"),
        Some("right") => Some("right"),
        Some("both") => Some("both"),
        _ => None,
    }
}

fn hydrate_table_pr_advanced(
    tbl_pr: &OoxmlElement,
    unit: LengthUnit,
    out: &mut TablePropertiesDialogState,
) {
    if let Some(jc) = find_wml_child(tbl_pr, "jc").and_then(|e| e.wml_attr("val"))
        && matches!(jc, "left" | "center" | "right")
    {
        out.table_alignment = jc.to_owned();
    }
    if let Some(tw) = find_wml_child(tbl_pr, "tblW") {
        let typ = tw.wml_attr("type").unwrap_or("dxa");
        let w = parse_attr_i32(tw, "w").unwrap_or(0);
        match typ {
            "auto" => out.table_width_enabled = false,
            "pct" => {
                out.table_width_enabled = true;
                out.table_width_unit = "pct".to_owned();
                out.table_width_pt_text = format!("{}%", format_num_trim(f64::from(w) / 50.0));
            }
            _ => {
                out.table_width_enabled = true;
                out.table_width_unit = "dxa".to_owned();
                out.table_width_pt_text = format_length(f64::from(w) / TWIPS_PER_PT, unit);
            }
        }
    }
    if let Some(layout) = find_wml_child(tbl_pr, "tblLayout") {
        out.auto_fit = layout.wml_attr("type").unwrap_or("autofit") != "fixed";
    }
    if let Some(ind) = find_wml_child(tbl_pr, "tblInd").and_then(|e| parse_attr_i32(e, "w")) {
        out.table_indent_pt_text = format_length(f64::from(ind) / TWIPS_PER_PT, unit);
    }
    if let Some(sp) = find_wml_child(tbl_pr, "tblCellSpacing")
        && sp.wml_attr("type").unwrap_or("dxa") == "dxa"
        && let Some(val) = parse_attr_i32(sp, "w")
    {
        out.cell_spacing_enabled = val > 0;
        out.cell_spacing_text = format_length(f64::from(val) / TWIPS_PER_PT, unit);
    }
    if let Some(mar) = find_wml_child(tbl_pr, "tblCellMar") {
        for (edge, dst) in [
            ("top", &mut out.def_mar_top_text),
            ("left", &mut out.def_mar_left_text),
            ("bottom", &mut out.def_mar_bottom_text),
            ("right", &mut out.def_mar_right_text),
        ] {
            if let Some(v) = find_wml_child(mar, edge).and_then(|e| parse_attr_i32(e, "w")) {
                *dst = format_length(f64::from(v) / TWIPS_PER_PT, unit);
            }
        }
    }
    if let Some(fp) = find_wml_child(tbl_pr, "tblpPr") {
        out.wrap_around = true;
        if let Some(h) = fp.wml_attr("horzAnchor") {
            out.pos_horz_anchor = h.to_owned();
        }
        if let Some(v) = fp.wml_attr("vertAnchor") {
            out.pos_vert_anchor = v.to_owned();
        }
        if let Some(x) = parse_attr_i32(fp, "tblpX") {
            out.pos_x_text = format_length(f64::from(x) / TWIPS_PER_PT, unit);
        }
        if let Some(y) = parse_attr_i32(fp, "tblpY") {
            out.pos_y_text = format_length(f64::from(y) / TWIPS_PER_PT, unit);
        }
        for (attr, dst) in [
            ("topFromText", &mut out.pos_dist_top_text),
            ("leftFromText", &mut out.pos_dist_left_text),
            ("bottomFromText", &mut out.pos_dist_bottom_text),
            ("rightFromText", &mut out.pos_dist_right_text),
        ] {
            if let Some(d) = parse_attr_i32(fp, attr) {
                *dst = format_length(f64::from(d) / TWIPS_PER_PT, unit);
            }
        }
    }
    if let Some(ov) = find_wml_child(tbl_pr, "tblOverlap").and_then(|e| e.wml_attr("val")) {
        out.pos_allow_overlap = ov != "never";
    }
    if let Some(cap) = find_wml_child(tbl_pr, "tblCaption").and_then(|e| e.wml_attr("val")) {
        out.alt_title = cap.to_owned();
    }
    if let Some(desc) = find_wml_child(tbl_pr, "tblDescription").and_then(|e| e.wml_attr("val")) {
        out.alt_description = desc.to_owned();
    }
}

fn find_active_row_and_col<'a>(
    tbl: &'a OoxmlElement,
    target_tc: Option<&'a OoxmlElement>,
) -> (Vec<u64>, usize, Option<&'a OoxmlElement>, usize) {
    let rows: Vec<&'a OoxmlElement> = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .map(std::sync::Arc::as_ref)
        .collect();
    let row_ids: Vec<u64> = rows.iter().map(|r| r.id.0).collect();
    let target_id = target_tc.map(|c| c.id);
    for (r_idx, row) in rows.iter().enumerate() {
        let cells: Vec<&'a OoxmlElement> = row
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableCell)
            .map(std::sync::Arc::as_ref)
            .collect();
        for (c_idx, cell) in cells.iter().enumerate() {
            if Some(cell.id) == target_id {
                return (row_ids, r_idx, Some(*row), c_idx);
            }
        }
    }
    let first = rows.first().copied();
    (row_ids, 0, first, 0)
}

fn hydrate_cell_advanced(
    tc: &OoxmlElement,
    unit: LengthUnit,
    out: &mut TablePropertiesDialogState,
) {
    out.cell_mar_top_text = out.def_mar_top_text.clone();
    out.cell_mar_left_text = out.def_mar_left_text.clone();
    out.cell_mar_bottom_text = out.def_mar_bottom_text.clone();
    out.cell_mar_right_text = out.def_mar_right_text.clone();
    if let Some(h_align) = read_first_para_h_align(tc) {
        out.cell_h_align = h_align.to_owned();
        out.row_h_align = h_align.to_owned();
        out.col_h_align = h_align.to_owned();
    }
    if let Some(tc_pr) = find_wml_child(tc, "tcPr") {
        if let Some(va) = find_wml_child(tc_pr, "vAlign").and_then(|e| e.wml_attr("val"))
            && matches!(va, "top" | "center" | "bottom")
        {
            out.cell_valign = va.to_owned();
            out.row_v_align = va.to_owned();
            out.col_v_align = va.to_owned();
        }
        if let Some(fill) = find_wml_child(tc_pr, "shd").and_then(|e| e.wml_attr("fill"))
            && fill.len() == 6
        {
            out.cell_fill_hex = fill.to_ascii_uppercase();
        }
        if let Some(tcw) = find_wml_child(tc_pr, "tcW") {
            let typ = tcw.wml_attr("type").unwrap_or("dxa");
            let w = parse_attr_i32(tcw, "w").unwrap_or(0);
            match typ {
                "auto" => out.cell_width_enabled = false,
                "pct" => {
                    out.cell_width_enabled = true;
                    out.cell_width_unit = "pct".to_owned();
                    out.cell_width_text = format!("{}%", format_num_trim(f64::from(w) / 50.0));
                }
                _ => {
                    out.cell_width_enabled = w > 0;
                    out.cell_width_unit = "dxa".to_owned();
                    out.cell_width_text = format_length(f64::from(w) / TWIPS_PER_PT, unit);
                }
            }
        }
        if let Some(tc_mar) = find_wml_child(tc_pr, "tcMar") {
            out.cell_use_default_margins = false;
            for (edge, dst) in [
                ("top", &mut out.cell_mar_top_text),
                ("left", &mut out.cell_mar_left_text),
                ("bottom", &mut out.cell_mar_bottom_text),
                ("right", &mut out.cell_mar_right_text),
            ] {
                if let Some(v) = find_wml_child(tc_mar, edge).and_then(|e| parse_attr_i32(e, "w")) {
                    *dst = format_length(f64::from(v) / TWIPS_PER_PT, unit);
                }
            }
        }
        out.cell_wrap_text = find_wml_child(tc_pr, "noWrap").is_none();
    }
}

impl TablePropertiesDialogState {
    /// Returns the default table/column width unit (`cm` for Metric, `in` for Imperial).
    #[must_use]
    pub const fn unit(&self) -> LengthUnit {
        self.measurement_system.default_length_unit()
    }

    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self::from_session_with_system(session, MeasurementSystem::from_locale(session.locale()))
    }

    #[must_use]
    pub fn from_session_with_system(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Self {
        let unit = measurement_system.default_length_unit();
        let zero_len = format_length(0.0, unit);
        let side_mar = format_length(108.0 / TWIPS_PER_PT, unit);
        let row_h_def = format_length(400.0 / TWIPS_PER_PT, unit);
        let col_w_def = format_length(2400.0 / TWIPS_PER_PT, unit);
        let dist_lr = format_length(180.0 / TWIPS_PER_PT, unit);
        let mut out = Self {
            table_width_pt_text: format_length(468.0, unit),
            table_indent_pt_text: zero_len.clone(),
            def_mar_top_text: zero_len.clone(),
            def_mar_left_text: side_mar.clone(),
            def_mar_bottom_text: zero_len.clone(),
            def_mar_right_text: side_mar.clone(),
            cell_spacing_text: zero_len.clone(),
            row_height_text: row_h_def,
            col_width_text: col_w_def.clone(),
            cell_width_text: col_w_def,
            cell_mar_top_text: zero_len.clone(),
            cell_mar_left_text: side_mar.clone(),
            cell_mar_bottom_text: zero_len.clone(),
            cell_mar_right_text: side_mar,
            pos_x_text: zero_len.clone(),
            pos_y_text: zero_len.clone(),
            pos_dist_top_text: zero_len.clone(),
            pos_dist_left_text: dist_lr.clone(),
            pos_dist_bottom_text: zero_len,
            pos_dist_right_text: dist_lr,
            measurement_system,
            ..Self::default()
        };
        let ordered = session.ordered_selection();
        let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
            return out;
        };
        let Some((tbl, cell)) =
            find_enclosing_table_and_cell(&part.root, ordered.start.paragraph_id)
        else {
            return out;
        };
        out.has_table = true;
        out.table_id = Some(tbl.id.0);
        if let Some(tbl_pr) = find_wml_child(tbl, "tblPr") {
            hydrate_table_pr_advanced(tbl_pr, unit, &mut out);
        }
        let grid_twips = read_table_grid_widths(tbl);
        out.column_count = grid_twips.len();
        out.column_widths_pt_text = grid_twips
            .iter()
            .map(|w| format_length(f64::from(*w) / TWIPS_PER_PT, unit))
            .collect::<Vec<_>>()
            .join(", ");
        out.initial_column_widths_twips = grid_twips.clone();
        out.header_row_repeat = first_table_row_is_header(tbl);

        let (row_ids, r_idx, row_elem, c_idx) = find_active_row_and_col(tbl, cell);
        out.row_ids = row_ids;
        out.selected_row_index = r_idx;
        out.selected_col_index = c_idx.min(grid_twips.len().saturating_sub(1));
        if let Some(cw) = grid_twips.get(out.selected_col_index).copied() {
            out.col_width_enabled = true;
            out.col_width_text = format_length(f64::from(cw) / TWIPS_PER_PT, unit);
        }
        if let Some(row) = row_elem
            && let Some(tr_pr) = find_wml_child(row, "trPr")
        {
            out.row_allow_break = find_wml_child(tr_pr, "cantSplit").is_none();
            out.header_row_repeat = find_wml_child(tr_pr, "tblHeader").is_some();
            if let Some(tr_h) = find_wml_child(tr_pr, "trHeight") {
                if let Some(v) = parse_attr_i32(tr_h, "val") {
                    out.row_height_enabled = true;
                    out.row_height_text = format_length(f64::from(v) / TWIPS_PER_PT, unit);
                }
                if let Some(r) = tr_h.wml_attr("hRule")
                    && matches!(r, "atLeast" | "exact")
                {
                    out.row_height_rule = r.to_owned();
                }
            }
            if let Some(rjc) = find_wml_child(tr_pr, "jc").and_then(|e| e.wml_attr("val"))
                && matches!(rjc, "left" | "center" | "right")
            {
                out.row_alignment = rjc.to_owned();
            }
        }
        if let Some(tc) = cell {
            hydrate_cell_advanced(tc, unit, &mut out);
        }
        out
    }

    fn parse_column_widths_twips(&self, cat: &Catalog) -> Result<Option<Vec<i32>>, String> {
        let trimmed = self.column_widths_pt_text.trim();
        if self.column_count == 0 && trimmed.is_empty() {
            return Ok(None);
        }
        if trimmed.is_empty() {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        let unit = self.unit();
        let mut widths = Vec::new();
        for part in split_measurement_list(trimmed) {
            let pt = parse_bounded_length_pt(part, unit, 1.0, 1584.0, cat)?;
            widths.push((pt * TWIPS_PER_PT).round() as i32);
        }
        if self.column_count > 0 && widths.len() != self.column_count {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        if widths == self.initial_column_widths_twips {
            return Ok(None);
        }
        Ok(Some(widths))
    }

    fn parse_width_val_and_unit(
        &self,
        enabled: bool,
        text: &str,
        unit_kind: &str,
        cat: &Catalog,
    ) -> Result<(i32, &'static str), String> {
        if !enabled {
            return Ok((0, "auto"));
        }
        if unit_kind == "pct" {
            let pct = parse_bounded_percent(text, 0.0, 100.0, cat)?;
            return Ok(((pct * 50.0).round() as i32, "pct"));
        }
        let pt = parse_bounded_length_pt(text, self.unit(), 0.0, 1584.0, cat)?;
        Ok(((pt * TWIPS_PER_PT).round() as i32, "dxa"))
    }

    fn parse_u32_twips(&self, text: &str, max_pt: f64, cat: &Catalog) -> Result<u32, String> {
        let pt = parse_bounded_length_pt(text, self.unit(), 0.0, max_pt, cat)?;
        Ok((pt * TWIPS_PER_PT).round().max(0.0) as u32)
    }

    fn append_advanced_table_command(
        &self,
        cmds: &mut Vec<CommandRequest>,
        cat: &Catalog,
    ) -> Result<(), String> {
        let mut adv = serde_json::Map::new();
        if let Some(tid) = self.table_id {
            adv.insert("tableId".to_owned(), json!(tid));
        }
        let (w_val, w_unit) = self.parse_width_val_and_unit(
            self.table_width_enabled,
            &self.table_width_pt_text,
            &self.table_width_unit,
            cat,
        )?;
        adv.insert("widthVal".to_owned(), json!(w_val));
        adv.insert("widthUnit".to_owned(), json!(w_unit));
        let indent_pt =
            parse_bounded_length_pt(&self.table_indent_pt_text, self.unit(), 0.0, 720.0, cat)?;
        adv.insert(
            "indentTwips".to_owned(),
            json!((indent_pt * TWIPS_PER_PT).round() as i32),
        );
        adv.insert("autoFit".to_owned(), json!(self.auto_fit));
        adv.insert(
            "defaultCellMargins".to_owned(),
            json!({
                "top": self.parse_u32_twips(&self.def_mar_top_text, 144.0, cat)?,
                "left": self.parse_u32_twips(&self.def_mar_left_text, 144.0, cat)?,
                "bottom": self.parse_u32_twips(&self.def_mar_bottom_text, 144.0, cat)?,
                "right": self.parse_u32_twips(&self.def_mar_right_text, 144.0, cat)?,
            }),
        );
        if self.cell_spacing_enabled {
            adv.insert(
                "cellSpacingTwips".to_owned(),
                json!(self.parse_u32_twips(&self.cell_spacing_text, 144.0, cat)?),
            );
        } else {
            adv.insert("cellSpacingTwips".to_owned(), Value::Null);
        }
        if self.wrap_around {
            let x_pt = parse_bounded_length_pt(&self.pos_x_text, self.unit(), -720.0, 720.0, cat)?;
            let y_pt = parse_bounded_length_pt(&self.pos_y_text, self.unit(), -720.0, 720.0, cat)?;
            adv.insert(
                "floatingPosition".to_owned(),
                json!({
                    "horzAnchor": self.pos_horz_anchor,
                    "vertAnchor": self.pos_vert_anchor,
                    "tblpX": (x_pt * TWIPS_PER_PT).round() as i32,
                    "tblpY": (y_pt * TWIPS_PER_PT).round() as i32,
                    "topFromText": self.parse_u32_twips(&self.pos_dist_top_text, 144.0, cat)?,
                    "leftFromText": self.parse_u32_twips(&self.pos_dist_left_text, 144.0, cat)?,
                    "bottomFromText": self.parse_u32_twips(&self.pos_dist_bottom_text, 144.0, cat)?,
                    "rightFromText": self.parse_u32_twips(&self.pos_dist_right_text, 144.0, cat)?,
                    "overlap": if self.pos_allow_overlap { "overlap" } else { "never" },
                }),
            );
        } else {
            adv.insert("floatingPosition".to_owned(), Value::Null);
        }
        adv.insert(
            "caption".to_owned(),
            if self.alt_title.trim().is_empty() {
                Value::Null
            } else {
                json!(self.alt_title.trim())
            },
        );
        adv.insert(
            "description".to_owned(),
            if self.alt_description.trim().is_empty() {
                Value::Null
            } else {
                json!(self.alt_description.trim())
            },
        );
        cmds.push(cmd_req("table.advancedProperties", Value::Object(adv)));
        Ok(())
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let width_pt = if self.table_width_enabled && self.table_width_unit == "dxa" {
            parse_bounded_length_pt(&self.table_width_pt_text, self.unit(), 0.0, 1584.0, cat)?
        } else {
            0.0
        };
        let width_twips = (width_pt * TWIPS_PER_PT).round() as i32;
        let fill = normalize_hex_or_auto(&self.cell_fill_hex, true, cat)?
            .unwrap_or_else(|| "clear".to_owned());
        let bdr_color = normalize_hex_or_auto(&self.border_color_hex, true, cat)?
            .unwrap_or_else(|| "auto".to_owned());
        let col_widths = self.parse_column_widths_twips(cat)?;

        let mut props = serde_json::Map::new();
        if let Some(tid) = self.table_id {
            props.insert("tableId".to_owned(), json!(tid));
        }
        props.insert("alignment".to_owned(), json!(self.table_alignment));
        if width_twips > 0 {
            props.insert("widthTwips".to_owned(), json!(width_twips));
        }
        props.insert(
            "headerRowCount".to_owned(),
            json!(usize::from(self.header_row_repeat)),
        );

        let mut cmds = vec![
            cmd_req("table.properties", Value::Object(props)),
            cmd_req("table.cellAlign", json!({ "align": self.cell_valign })),
            cmd_req("table.cellFill", json!({ "fillHex": fill })),
        ];
        if let Some(widths) = col_widths {
            let mut cw = serde_json::Map::new();
            if let Some(tid) = self.table_id {
                cw.insert("tableId".to_owned(), json!(tid));
            }
            cw.insert("widthsTwips".to_owned(), json!(widths));
            cmds.push(cmd_req("table.columnWidths", Value::Object(cw)));
        }
        if self.border_scope != TableBorderScope::Keep {
            let edges = build_table_border_edges(
                self.border_scope,
                &self.border_style,
                self.border_width_eighths,
                &bdr_color,
            );
            cmds.push(cmd_req("table.cellBorders", json!({ "borders": edges })));
        }
        if self.advanced_table_dirty {
            self.append_advanced_table_command(&mut cmds, cat)?;
        }
        if self.row_dirty {
            let mut row_p = serde_json::Map::new();
            if let Some(&rid) = self.row_ids.get(self.selected_row_index) {
                row_p.insert("rowIds".to_owned(), json!([rid]));
            }
            if self.row_height_enabled {
                let h_pt =
                    parse_bounded_length_pt(&self.row_height_text, self.unit(), 0.5, 1584.0, cat)?;
                row_p.insert(
                    "heightTwips".to_owned(),
                    json!((h_pt * TWIPS_PER_PT).round() as i32),
                );
                row_p.insert("rule".to_owned(), json!(self.row_height_rule));
            } else {
                row_p.insert("heightTwips".to_owned(), Value::Null);
            }
            row_p.insert("allowBreak".to_owned(), json!(self.row_allow_break));
            row_p.insert("isHeader".to_owned(), json!(self.header_row_repeat));
            row_p.insert("rowAlignment".to_owned(), json!(self.row_alignment));
            row_p.insert("hAlign".to_owned(), json!(self.row_h_align));
            row_p.insert("vAlign".to_owned(), json!(self.row_v_align));
            cmds.push(cmd_req("table.rowProperties", Value::Object(row_p)));
        }
        if self.col_dirty {
            let (cw_val, cw_unit) = self.parse_width_val_and_unit(
                self.col_width_enabled,
                &self.col_width_text,
                &self.col_width_unit,
                cat,
            )?;
            let mut cp = serde_json::Map::new();
            if let Some(tid) = self.table_id {
                cp.insert("tableId".to_owned(), json!(tid));
            }
            cp.insert("colIndex".to_owned(), json!(self.selected_col_index));
            cp.insert("widthVal".to_owned(), json!(cw_val));
            cp.insert("widthUnit".to_owned(), json!(cw_unit));
            cp.insert("hAlign".to_owned(), json!(self.col_h_align));
            cp.insert("vAlign".to_owned(), json!(self.col_v_align));
            cmds.push(cmd_req("table.columnProperties", Value::Object(cp)));
        }
        if self.cell_dirty {
            let (cell_w, cell_u) = self.parse_width_val_and_unit(
                self.cell_width_enabled,
                &self.cell_width_text,
                &self.cell_width_unit,
                cat,
            )?;
            let mut cep = serde_json::Map::new();
            cep.insert("widthVal".to_owned(), json!(cell_w));
            cep.insert("widthUnit".to_owned(), json!(cell_u));
            cep.insert(
                "margins".to_owned(),
                if self.cell_use_default_margins {
                    Value::Null
                } else {
                    json!({
                        "top": self.parse_u32_twips(&self.cell_mar_top_text, 144.0, cat)?,
                        "left": self.parse_u32_twips(&self.cell_mar_left_text, 144.0, cat)?,
                        "bottom": self.parse_u32_twips(&self.cell_mar_bottom_text, 144.0, cat)?,
                        "right": self.parse_u32_twips(&self.cell_mar_right_text, 144.0, cat)?,
                    })
                },
            );
            cep.insert("wrapText".to_owned(), json!(self.cell_wrap_text));
            cep.insert("hAlign".to_owned(), json!(self.cell_h_align));
            cep.insert("vAlign".to_owned(), json!(self.cell_valign));
            cmds.push(cmd_req("table.cellProperties", Value::Object(cep)));
        }
        Ok(cmds)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitCellDialogState {
    pub rows_text: String,
    pub cols_text: String,
    pub validation_error: Option<String>,
}

impl Default for SplitCellDialogState {
    fn default() -> Self {
        Self {
            rows_text: "1".to_owned(),
            cols_text: "2".to_owned(),
            validation_error: None,
        }
    }
}

impl SplitCellDialogState {
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let rows = parse_bounded_usize(&self.rows_text, 1, 64, cat)?;
        let cols = parse_bounded_usize(&self.cols_text, 1, 32, cat)?;
        Ok(cmd_req(
            "table.splitCell",
            json!({ "rows": rows, "cols": cols }),
        ))
    }
}

const TABLE_FORMULA_FUNCTION_CHIPS: [&str; 8] = [
    "SUM", "AVERAGE", "COUNT", "MIN", "MAX", "PRODUCT", "IF", "ROUND",
];

fn split_lang_and_region(lang_tag: &str) -> (&str, Option<&str>) {
    let trimmed = lang_tag.trim();
    let clean = trimmed.split_once('@').map_or(trimmed, |(p, _)| p);
    let base = clean.split_once('.').map_or(clean, |(p, _)| p);
    let mut parts = base.split(['-', '_']).filter(|s| !s.is_empty());
    let lang = parts.next().unwrap_or("");
    let region = parts.find(|sub| {
        (sub.len() == 2 && sub.bytes().all(|b| b.is_ascii_alphabetic()))
            || (sub.len() == 3 && sub.bytes().all(|b| b.is_ascii_digit()))
    });
    (lang, region)
}

/// Returns language- and region-appropriate numeric picture presets `(value, display_label)`
/// for [`TableFormulaDialogState`], with `"General"` as the first entry.
#[must_use]
pub fn locale_table_formula_formats(lang_tag: &str) -> Vec<(String, String)> {
    let locale = Locale::from_bcp47(lang_tag);
    let general_label = rocx_i18n::catalog(locale).translate("dialogs.tableFormula.formatGeneral");
    let (_, region) = split_lang_and_region(lang_tag);
    let presets: [&str; 3] = match locale {
        Locale::En => {
            if region.is_some_and(|r| r.eq_ignore_ascii_case("GB")) {
                ["#,##0.00", "£#,##0.00", "0%"]
            } else {
                ["#,##0.00", "$#,##0.00", "0%"]
            }
        }
        Locale::De | Locale::Es => ["#.##0,00", "#.##0,00 €", "0%"],
        Locale::Fr => ["# ##0,00", "# ##0,00 €", "0%"],
        Locale::Pl => ["# ##0,00", "# ##0,00 zł", "0%"],
        Locale::PtBr => {
            if region.is_some_and(|r| r.eq_ignore_ascii_case("PT")) {
                ["#.##0,00", "#.##0,00 €", "0%"]
            } else {
                ["#.##0,00", "R$ #.##0,00", "0%"]
            }
        }
        Locale::Ru => ["# ##0,00", "# ##0,00 ₽", "0%"],
        Locale::Tr => ["#.##0,00", "₺#.##0,00", "0%"],
        Locale::Id => ["#.##0,00", "Rp#.##0,00", "0%"],
        Locale::Ja => ["#,##0.00", "¥#,##0", "0%"],
        Locale::Ko => ["#,##0.00", "₩#,##0", "0%"],
        Locale::ZhCn => ["#,##0.00", "¥#,##0.00", "0%"],
        Locale::Ar => ["#,##0.00", "#,##0.00 ر.س", "0%"],
        Locale::He => ["#,##0.00", "₪#,##0.00", "0%"],
        Locale::Hi => ["#,##0.00", "₹#,##0.00", "0%"],
    };
    let mut out = Vec::with_capacity(1 + presets.len());
    out.push(("General".to_owned(), general_label));
    for p in presets {
        out.push((p.to_owned(), p.to_owned()));
    }
    out
}

/// Modal state backing [`crate::state::ActiveDialog::TableFormula`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableFormulaDialogState {
    pub formula_text: String,
    pub number_format: String,
    pub lang_tag: String,
    pub preview_result: String,
    pub preview_is_error: bool,
    pub target_cell_id: Option<rocx_contracts::NodeId>,
    pub table_id: Option<rocx_contracts::NodeId>,
    pub row_index: usize,
    pub col_index: usize,
    pub validation_error: Option<String>,
}

impl Default for TableFormulaDialogState {
    fn default() -> Self {
        Self {
            formula_text: "=SUM(ABOVE)".to_owned(),
            number_format: "General".to_owned(),
            lang_tag: "en-US".to_owned(),
            preview_result: "0".to_owned(),
            preview_is_error: false,
            target_cell_id: None,
            table_id: None,
            row_index: 0,
            col_index: 0,
            validation_error: None,
        }
    }
}

fn find_table_cell_in_tree(
    elem: &OoxmlElement,
    target_cell: Option<rocx_contracts::NodeId>,
    target_para: rocx_contracts::NodeId,
) -> Option<(&OoxmlElement, rocx_contracts::NodeId)> {
    if elem.is_wml("tbl") {
        for tr_node in &elem.children {
            let Some(tr) = tr_node.as_element().filter(|e| e.is_wml("tr")) else {
                continue;
            };
            for tc_node in &tr.children {
                let Some(tc) = tc_node.as_element().filter(|e| e.is_wml("tc")) else {
                    continue;
                };
                if let Some(deeper) = find_table_cell_in_tree(tc, target_cell, target_para) {
                    return Some(deeper);
                }
                let matched = target_cell.map_or_else(
                    || element_contains_node_id(tc, target_para),
                    |cid| tc.id == cid,
                );
                if matched {
                    return Some((elem, tc.id));
                }
            }
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_table_cell_in_tree(ce, target_cell, target_para)
        {
            return Some(found);
        }
    }
    None
}

fn element_contains_node_id(elem: &OoxmlElement, target: rocx_contracts::NodeId) -> bool {
    if elem.id == target {
        return true;
    }
    elem.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|ce| element_contains_node_id(ce, target))
    })
}

fn find_session_table_and_cell(
    session: &EditorSession,
) -> Option<(&OoxmlElement, rocx_contracts::NodeId)> {
    let part = story_part_ref(session.package(), session.selection().story())?;
    let explicit_cell = session.selection().table_cells().first().copied();
    let para_id = session.ordered_selection().start.paragraph_id;
    find_table_cell_in_tree(&part.root, explicit_cell, para_id)
}

impl TableFormulaDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self {
            lang_tag: resolve_caret_formatting(session)
                .proofing_lang
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| session.locale().bcp47_tag().to_owned()),
            ..Self::default()
        };
        if let Some((tbl, cell_id)) = find_session_table_and_cell(session) {
            let grid = rocx_store::extract_table_formula_grid(tbl);
            let (row, col) = grid.cell_position(cell_id).unwrap_or((0, 0));
            st.table_id = Some(tbl.id);
            st.target_cell_id = Some(cell_id);
            st.row_index = row;
            st.col_index = col;
            if let Some((existing, pic)) = grid.cell_formula(row, col) {
                st.formula_text = rocx_store::strip_formula_picture(existing);
                st.number_format = pic.unwrap_or("General").to_owned();
            } else {
                st.formula_text = grid.suggest_default_formula(row, col).to_owned();
                st.number_format = "General".to_owned();
            }
        }
        st.refresh_preview(session);
        st
    }

    pub fn refresh_preview(&mut self, session: &EditorSession) {
        let fmt_opt = self.effective_number_format();
        let grid = self
            .table_id
            .and_then(|tid| {
                story_part_ref(session.package(), session.selection().story())
                    .and_then(|part| find_element_in_part(part, tid))
            })
            .map(rocx_store::extract_table_formula_grid)
            .unwrap_or_default();
        let res = rocx_store::evaluate_table_cell_formula(
            &grid,
            self.row_index,
            self.col_index,
            &self.formula_text,
            fmt_opt,
        );
        self.preview_is_error = res.starts_with('!');
        self.preview_result = res;
    }

    #[must_use]
    pub fn effective_number_format(&self) -> Option<&str> {
        let trimmed = self.number_format.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("General") {
            None
        } else {
            Some(trimmed)
        }
    }

    pub fn apply_function_chip(&mut self, func_name: &str, session: &EditorSession) -> String {
        let upper = func_name.trim().to_ascii_uppercase();
        let cur = self.formula_text.trim();
        let default_dir = if cur.to_ascii_uppercase().contains("LEFT") {
            "LEFT"
        } else {
            "ABOVE"
        };
        let next = if upper == "IF" {
            "=IF(A1>0, 1, 0)".to_owned()
        } else if upper == "ROUND" {
            let inner =
                extract_first_fn_inner(cur).unwrap_or_else(|| format!("SUM({default_dir})"));
            let wrapped = if matches!(
                inner.trim().to_ascii_uppercase().as_str(),
                "ABOVE" | "BELOW" | "LEFT" | "RIGHT"
            ) {
                format!("SUM({})", inner.trim())
            } else {
                inner
            };
            format!("=ROUND({wrapped}, 2)")
        } else {
            let arg = extract_first_fn_inner(cur).unwrap_or_else(|| default_dir.to_owned());
            format!("={upper}({arg})")
        };
        self.formula_text = next.clone();
        self.validation_error = None;
        self.refresh_preview(session);
        next
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let trimmed = self.formula_text.trim();
        let fmt_opt = self.effective_number_format();
        let full_check = match fmt_opt {
            Some(fmt) => {
                if fmt.contains('"') {
                    return Err(cat.translate("dialogs.tableFormula.invalidFormula"));
                }
                let base = rocx_store::strip_formula_picture(trimmed);
                format!("{base} \\# \"{fmt}\"")
            }
            None => trimmed.to_owned(),
        };
        if !trimmed.starts_with('=') || !rocx_store::is_allowed_formula_instruction(&full_check) {
            return Err(cat.translate("dialogs.tableFormula.invalidFormula"));
        }
        let mut params = serde_json::Map::new();
        params.insert("formula".to_owned(), json!(trimmed));
        if let Some(fmt) = fmt_opt {
            params.insert("numberFormat".to_owned(), json!(fmt));
        }
        if let Some(cid) = self.target_cell_id {
            params.insert("cellId".to_owned(), json!(cid.0));
        }
        Ok(cmd_req("table.formula", Value::Object(params)))
    }
}

/// One editable sort criterion row in [`TableSortDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableSortKeyState {
    pub column_index: usize,
    pub sort_type: TableSortType,
    pub direction: TableSortDirection,
}

impl Default for TableSortKeyState {
    fn default() -> Self {
        Self {
            column_index: 0,
            sort_type: TableSortType::Text,
            direction: TableSortDirection::Ascending,
        }
    }
}

/// Modal state backing [`crate::state::ActiveDialog::TableSort`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableSortDialogState {
    pub table_id: Option<NodeId>,
    pub column_count: usize,
    pub header_labels: Vec<String>,
    pub keys: [TableSortKeyState; 3],
    pub active_levels: usize,
    pub has_header_row: bool,
    pub case_sensitive: bool,
    pub validation_error: Option<String>,
}

impl Default for TableSortDialogState {
    fn default() -> Self {
        Self {
            table_id: None,
            column_count: 1,
            header_labels: Vec::new(),
            keys: [
                TableSortKeyState::default(),
                TableSortKeyState::default(),
                TableSortKeyState::default(),
            ],
            active_levels: 1,
            has_header_row: false,
            case_sensitive: false,
            validation_error: None,
        }
    }
}

fn first_row_has_tbl_header(tbl: &OoxmlElement) -> bool {
    let Some(first_tr) = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableRow)
    else {
        return false;
    };
    find_wml_child(first_tr, "trPr")
        .and_then(|pr| find_wml_child(pr, "tblHeader"))
        .is_some_and(|th| {
            th.wml_attr("val")
                .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
        })
}

fn first_row_cell_texts(tbl: &OoxmlElement, num_cols: usize) -> Vec<String> {
    let mut out = Vec::with_capacity(num_cols);
    let Some(first_tr) = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableRow)
    else {
        return out;
    };
    for tc in first_tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell)
    {
        let mut cell_text = String::new();
        for child in &tc.children {
            if let Some(p) = child.as_element().filter(|e| e.kind == NodeKind::Paragraph) {
                if !cell_text.is_empty() {
                    cell_text.push(' ');
                }
                cell_text.push_str(&rocx_store::project_final_paragraph_text(p));
            }
        }
        out.push(cell_text.trim().to_owned());
    }
    out
}

fn fallback_table_col_count(tbl: &OoxmlElement) -> usize {
    let grid_cols = find_wml_child(tbl, "tblGrid").map_or(0, |g| {
        g.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("gridCol"))
            .count()
    });
    if grid_cols > 0 {
        return grid_cols;
    }
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableRow)
        .map_or(1, |tr| {
            tr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.kind == NodeKind::TableCell)
                .count()
                .max(1)
        })
}

impl TableSortDialogState {
    /// Hydrates sort dialog options from the enclosing table in `session`.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self::default();
        if let Some((tbl, _)) = find_session_table_and_cell(session) {
            let grid = rocx_store::extract_table_formula_grid(tbl);
            let (cols, headers) = if grid.num_cols > 0 {
                let c = grid.num_cols;
                let h = (0..c)
                    .map(|col| {
                        grid.cell_text(0, col)
                            .map_or_else(String::new, |s| s.trim().to_owned())
                    })
                    .collect();
                (c, h)
            } else {
                let c = fallback_table_col_count(tbl);
                let h = first_row_cell_texts(tbl, c);
                (c, h)
            };
            st.table_id = Some(tbl.id);
            st.column_count = cols;
            st.has_header_row = first_row_has_tbl_header(tbl);
            st.header_labels = headers;
            if cols > 1 {
                st.keys[1].column_index = 1;
            }
            if cols > 2 {
                st.keys[2].column_index = 2;
            }
        }
        st
    }

    #[must_use]
    pub fn column_label(&self, col_idx: usize, cat: &Catalog) -> String {
        if self.has_header_row
            && let Some(hdr) = self.header_labels.get(col_idx)
            && !hdr.is_empty()
        {
            return hdr.clone();
        }
        let idx_str = (col_idx + 1).to_string();
        cat.format("dialogs.tableSort.column", &[("index", &idx_str)])
            .unwrap_or_else(|_| format!("Column {idx_str}"))
    }

    pub fn add_level(&mut self) {
        if self.active_levels < 3 {
            self.active_levels += 1;
        }
    }

    pub fn remove_level(&mut self) {
        if self.active_levels > 1 {
            self.active_levels -= 1;
        }
    }

    pub fn to_command(&self, _cat: &Catalog) -> Result<CommandRequest, String> {
        let count = self.active_levels.clamp(1, 3);
        let keys_json: Vec<Value> = self.keys[..count]
            .iter()
            .map(|k| {
                let sort_type = match k.sort_type {
                    TableSortType::Text => "text",
                    TableSortType::Number => "number",
                    TableSortType::Date => "date",
                };
                let direction = match k.direction {
                    TableSortDirection::Ascending => "asc",
                    TableSortDirection::Descending => "desc",
                };
                json!({
                    "columnIndex": k.column_index.min(self.column_count.saturating_sub(1)),
                    "sortType": sort_type,
                    "direction": direction,
                })
            })
            .collect();
        let mut params = serde_json::Map::new();
        if let Some(tid) = self.table_id {
            params.insert("tableId".to_owned(), json!(tid.0));
        }
        params.insert("keys".to_owned(), Value::Array(keys_json));
        params.insert("hasHeaderRow".to_owned(), json!(self.has_header_row));
        params.insert("caseSensitive".to_owned(), json!(self.case_sensitive));
        Ok(cmd_req("table.sort", Value::Object(params)))
    }
}

/// Separator choice in [`ConvertTextTableDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConvertSeparatorKind {
    #[default]
    Tab,
    Comma,
    Paragraph,
    Other,
}

/// Modal state backing [`crate::state::ActiveDialog::ConvertTextTable`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertTextTableDialogState {
    pub table_to_text: bool,
    pub table_id: Option<NodeId>,
    pub paragraph_ids: Vec<NodeId>,
    pub paragraph_texts: Vec<String>,
    pub separator_kind: ConvertSeparatorKind,
    pub custom_char_text: String,
    pub column_count_text: String,
    pub detected_rows: usize,
    pub detected_cols: usize,
    pub validation_error: Option<String>,
}

impl Default for ConvertTextTableDialogState {
    fn default() -> Self {
        Self {
            table_to_text: false,
            table_id: None,
            paragraph_ids: Vec::new(),
            paragraph_texts: Vec::new(),
            separator_kind: ConvertSeparatorKind::Tab,
            custom_char_text: ";".to_owned(),
            column_count_text: "1".to_owned(),
            detected_rows: 1,
            detected_cols: 1,
            validation_error: None,
        }
    }
}

fn find_parent_elem_for_dialog(root: &OoxmlElement, target: NodeId) -> Option<&OoxmlElement> {
    for child in &root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.id == target {
            return Some(root);
        }
        if let Some(found) = find_parent_elem_for_dialog(ce, target) {
            return Some(found);
        }
    }
    None
}

fn collect_selected_paragraphs_for_dialog(session: &EditorSession) -> (Vec<NodeId>, Vec<String>) {
    let sel = session.ordered_selection();
    let start_id = sel.start.paragraph_id;
    let end_id = sel.end.paragraph_id;
    let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
        return (vec![start_id], vec![String::new()]);
    };
    if start_id == end_id {
        let text = find_element_in_part(part, start_id)
            .map(rocx_store::project_final_paragraph_text)
            .unwrap_or_default();
        return (vec![start_id], vec![text]);
    }
    let Some(parent) = find_parent_elem_for_dialog(&part.root, start_id) else {
        let text = find_element_in_part(part, start_id)
            .map(rocx_store::project_final_paragraph_text)
            .unwrap_or_default();
        return (vec![start_id], vec![text]);
    };
    let s_idx = parent
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.id == start_id));
    let e_idx = parent
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.id == end_id));
    let (Some(lo), Some(hi)) = (s_idx, e_idx) else {
        let text = find_element_in_part(part, start_id)
            .map(rocx_store::project_final_paragraph_text)
            .unwrap_or_default();
        return (vec![start_id], vec![text]);
    };
    let (a, b) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    let mut ids = Vec::new();
    let mut texts = Vec::new();
    for node in &parent.children[a..=b] {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if elem.kind == NodeKind::Paragraph {
            ids.push(elem.id);
            texts.push(rocx_store::project_final_paragraph_text(elem));
        } else if matches!(
            elem.kind,
            NodeKind::Table | NodeKind::ContentControl | NodeKind::SubDoc
        ) {
            break;
        }
    }
    if ids.is_empty() {
        ids.push(start_id);
        texts.push(String::new());
    }
    (ids, texts)
}

impl ConvertTextTableDialogState {
    /// Hydrates Convert Text <-> Table modal state from `session`.
    #[must_use]
    pub fn from_session(session: &EditorSession, table_to_text: bool) -> Self {
        let mut st = Self {
            table_to_text,
            ..Self::default()
        };
        if table_to_text {
            if let Some((tbl, _)) = find_session_table_and_cell(session) {
                st.table_id = Some(tbl.id);
            }
            st.separator_kind = ConvertSeparatorKind::Tab;
            return st;
        }
        let (ids, texts) = collect_selected_paragraphs_for_dialog(session);
        let has_tab = texts.iter().any(|t| t.contains('\t'));
        let has_comma = texts.iter().any(|t| t.contains(','));
        st.separator_kind = if has_tab {
            ConvertSeparatorKind::Tab
        } else if has_comma {
            ConvertSeparatorKind::Comma
        } else {
            ConvertSeparatorKind::Paragraph
        };
        st.paragraph_ids = ids;
        st.paragraph_texts = texts;
        st.sync_auto_columns_and_preview();
        st
    }

    fn resolve_separator(&self, cat: &Catalog) -> Result<TextTableSeparator, String> {
        match self.separator_kind {
            ConvertSeparatorKind::Tab => Ok(TextTableSeparator::Tab),
            ConvertSeparatorKind::Comma => Ok(TextTableSeparator::Comma),
            ConvertSeparatorKind::Paragraph => Ok(TextTableSeparator::Paragraph),
            ConvertSeparatorKind::Other => {
                let mut chars = self.custom_char_text.chars();
                let Some(ch) = chars.next() else {
                    return Err(cat.translate("dialogs.convertTextTable.invalidCustomChar"));
                };
                if chars.next().is_some() {
                    return Err(cat.translate("dialogs.convertTextTable.invalidCustomChar"));
                }
                let sep = TextTableSeparator::Other(ch);
                if sep.validate().is_err() {
                    return Err(cat.translate("dialogs.convertTextTable.invalidCustomChar"));
                }
                Ok(sep)
            }
        }
    }

    fn natural_column_count(&self) -> usize {
        match self.separator_kind {
            ConvertSeparatorKind::Paragraph => 1,
            ConvertSeparatorKind::Tab => self
                .paragraph_texts
                .iter()
                .map(|t| t.split('\t').count())
                .max()
                .unwrap_or(1)
                .clamp(1, 63),
            ConvertSeparatorKind::Comma => self
                .paragraph_texts
                .iter()
                .map(|t| t.split(',').count())
                .max()
                .unwrap_or(1)
                .clamp(1, 63),
            ConvertSeparatorKind::Other => {
                let mut chars = self.custom_char_text.chars();
                let Some(ch) = chars.next().filter(|_| chars.next().is_none()) else {
                    return 1;
                };
                self.paragraph_texts
                    .iter()
                    .map(|t| t.split(ch).count())
                    .max()
                    .unwrap_or(1)
                    .clamp(1, 63)
            }
        }
    }

    /// Recomputes `column_count_text` and `(detected_rows, detected_cols)` after changing separator.
    pub fn sync_auto_columns_and_preview(&mut self) {
        let natural = self.natural_column_count();
        self.column_count_text = natural.to_string();
        self.recompute_preview();
    }

    /// Updates `(detected_rows, detected_cols)` from current separator and `column_count_text`.
    pub fn recompute_preview(&mut self) {
        let para_count = self.paragraph_texts.len().max(1);
        let explicit_cols = self
            .column_count_text
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|&n| (1..=63).contains(&n));
        match self.separator_kind {
            ConvertSeparatorKind::Paragraph => {
                let cols = explicit_cols.unwrap_or(1);
                self.detected_cols = cols;
                self.detected_rows = para_count.div_ceil(cols);
            }
            _ => {
                let natural = self.natural_column_count();
                self.detected_cols = explicit_cols.unwrap_or(natural);
                self.detected_rows = para_count;
            }
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let sep = self.resolve_separator(cat)?;
        let (sep_str, custom_char) = match sep {
            TextTableSeparator::Tab => ("tab", None),
            TextTableSeparator::Comma => ("comma", None),
            TextTableSeparator::Paragraph => ("paragraph", None),
            TextTableSeparator::Other(ch) => ("other", Some(ch.to_string())),
        };
        let mut params = serde_json::Map::new();
        params.insert("separator".to_owned(), json!(sep_str));
        if let Some(ch) = custom_char {
            params.insert("customChar".to_owned(), json!(ch));
        }
        if self.table_to_text {
            if let Some(tid) = self.table_id {
                params.insert("tableId".to_owned(), json!(tid.0));
            }
            return Ok(cmd_req("table.convertTableToText", Value::Object(params)));
        }
        let cols = parse_bounded_usize(&self.column_count_text, 1, 63, cat)
            .map_err(|_| cat.translate("dialogs.convertTextTable.invalidCols"))?;
        if !self.paragraph_ids.is_empty() {
            let ids: Vec<u64> = self.paragraph_ids.iter().map(|id| id.0).collect();
            params.insert("paragraphIds".to_owned(), json!(ids));
        }
        params.insert("columnCount".to_owned(), json!(cols));
        Ok(cmd_req("table.convertTextToTable", Value::Object(params)))
    }
}

fn extract_first_fn_inner(formula: &str) -> Option<String> {
    let open = formula.find('(')?;
    let close = formula.rfind(')')?;
    if close <= open + 1 {
        return None;
    }
    let inner = formula[open + 1..close].trim();
    (!inner.is_empty()).then(|| inner.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageDialogTab {
    #[default]
    SizeAndWrap,
    Crop,
    Metadata,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageDimensionUnit {
    Mm,
    #[default]
    Cm,
    Pt,
    Px,
    In,
}

impl ImageDimensionUnit {
    /// Maps this preset to the corresponding canonical [`LengthUnit`].
    #[must_use]
    pub const fn to_length_unit(self) -> LengthUnit {
        match self {
            Self::Mm => LengthUnit::Mm,
            Self::Cm => LengthUnit::Cm,
            Self::Pt => LengthUnit::Pt,
            Self::Px => LengthUnit::Px,
            Self::In => LengthUnit::In,
        }
    }

    /// Selects the OS default image dimension preset (`cm` for Metric, `in` for Imperial).
    #[must_use]
    pub const fn from_measurement_system(system: MeasurementSystem) -> Self {
        match system {
            MeasurementSystem::Metric => Self::Cm,
            MeasurementSystem::Imperial => Self::In,
        }
    }

    /// Canonical suffix displayed alongside formatted image dimensions.
    #[must_use]
    pub const fn suffix(self) -> &'static str {
        self.to_length_unit().suffix()
    }

    #[must_use]
    pub fn to_points(self, value: f64) -> f64 {
        self.to_length_unit().to_points(value)
    }

    #[must_use]
    pub fn convert_from_points(self, pt: f64) -> f64 {
        self.to_length_unit().from_points(pt)
    }

    #[must_use]
    pub fn min_value(self) -> f64 {
        match self {
            Self::Mm => 0.4,
            Self::Cm => 0.04,
            Self::Pt => 1.0,
            Self::Px => 1.33,
            Self::In => 0.015,
        }
    }

    #[must_use]
    pub fn max_value(self) -> f64 {
        match self {
            Self::Mm => 558.8,
            Self::Cm => 55.88,
            Self::Pt => 1584.0,
            Self::Px => 2112.0,
            Self::In => 22.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImageDialogState {
    pub tab: ImageDialogTab,
    pub is_shape: bool,
    pub unit: ImageDimensionUnit,
    pub drawing_id: Option<u64>,
    pub width_pt_text: String,
    pub height_pt_text: String,
    pub lock_aspect_ratio: bool,
    pub aspect_ratio: f64,
    pub wrap_mode: String,
    pub wrap_text: String,
    pub rotation_deg_text: String,
    pub flip_h: bool,
    pub flip_v: bool,
    pub crop_left_pct_text: String,
    pub crop_top_pct_text: String,
    pub crop_right_pct_text: String,
    pub crop_bottom_pct_text: String,
    pub alt_text: String,
    pub decorative: bool,
    pub title: String,
    pub hyperlink: String,
    pub validation_error: Option<String>,
}

impl Default for ImageDialogState {
    fn default() -> Self {
        Self {
            tab: ImageDialogTab::SizeAndWrap,
            is_shape: false,
            unit: ImageDimensionUnit::Cm,
            drawing_id: None,
            width_pt_text: "5.08 cm".to_owned(),
            height_pt_text: "5.08 cm".to_owned(),
            lock_aspect_ratio: true,
            aspect_ratio: 1.0,
            wrap_mode: "inline".to_owned(),
            wrap_text: "bothSides".to_owned(),
            rotation_deg_text: "0°".to_owned(),
            flip_h: false,
            flip_v: false,
            crop_left_pct_text: "0%".to_owned(),
            crop_top_pct_text: "0%".to_owned(),
            crop_right_pct_text: "0%".to_owned(),
            crop_bottom_pct_text: "0%".to_owned(),
            alt_text: String::new(),
            decorative: false,
            title: String::new(),
            hyperlink: String::new(),
            validation_error: None,
        }
    }
}

impl ImageDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self::from_session_with_system(session, MeasurementSystem::from_locale(session.locale()))
    }

    #[must_use]
    pub fn from_session_with_system(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Self {
        let unit = ImageDimensionUnit::from_measurement_system(measurement_system);
        let len_unit = unit.to_length_unit();
        let mut out = Self {
            unit,
            width_pt_text: format_length(144.0, len_unit),
            height_pt_text: format_length(144.0, len_unit),
            ..Self::default()
        };
        let Some(drawing_id) = session.selection().selected_drawing() else {
            return out;
        };
        out.drawing_id = Some(drawing_id.0);
        let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
            return out;
        };
        let Some(drawing) = find_element_in_part(part, drawing_id) else {
            return out;
        };
        out.is_shape = rocx_commands::selected_drawing_is_shape(session);
        read_drawing_details(drawing, part, session.package(), &mut out);
        out
    }

    pub fn sync_aspect_ratio_from_current(&mut self) {
        let u = self.unit.to_length_unit();
        if let (Ok(w), Ok(h)) = (
            eval_length_pt(&self.width_pt_text, u),
            eval_length_pt(&self.height_pt_text, u),
        ) && w.is_finite()
            && h.is_finite()
            && w > 0.0
            && h > 0.0
        {
            self.aspect_ratio = w / h;
        }
    }

    pub fn set_unit(&mut self, next: ImageDimensionUnit) {
        if self.unit == next {
            return;
        }
        let cur_u = self.unit.to_length_unit();
        let w_pt = eval_length_pt(&self.width_pt_text, cur_u)
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(144.0);
        let h_pt = eval_length_pt(&self.height_pt_text, cur_u)
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(144.0);
        self.unit = next;
        let next_u = next.to_length_unit();
        self.width_pt_text = format_length(w_pt, next_u);
        self.height_pt_text = format_length(h_pt, next_u);
    }

    pub fn on_width_text_changed(&mut self, next_width: String) -> Option<String> {
        self.width_pt_text = next_width;
        if !self.lock_aspect_ratio || !self.aspect_ratio.is_finite() || self.aspect_ratio <= 0.0 {
            return None;
        }
        let u = self.unit.to_length_unit();
        let w_pt = eval_length_pt(&self.width_pt_text, u).ok()?;
        if !w_pt.is_finite() || w_pt <= 0.0 {
            return None;
        }
        let next_h = format_length(w_pt / self.aspect_ratio, u);
        self.height_pt_text = next_h.clone();
        Some(next_h)
    }

    pub fn on_height_text_changed(&mut self, next_height: String) -> Option<String> {
        self.height_pt_text = next_height;
        if !self.lock_aspect_ratio || !self.aspect_ratio.is_finite() || self.aspect_ratio <= 0.0 {
            return None;
        }
        let u = self.unit.to_length_unit();
        let h_pt = eval_length_pt(&self.height_pt_text, u).ok()?;
        if !h_pt.is_finite() || h_pt <= 0.0 {
            return None;
        }
        let next_w = format_length(h_pt * self.aspect_ratio, u);
        self.width_pt_text = next_w.clone();
        Some(next_w)
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let len_u = self.unit.to_length_unit();
        let w_pt = parse_bounded_length_pt(&self.width_pt_text, len_u, 1.0, 1584.0, cat)?;
        let h_pt = parse_bounded_length_pt(&self.height_pt_text, len_u, 1.0, 1584.0, cat)?;
        let rot_deg = parse_bounded_angle_deg(&self.rotation_deg_text, -360.0, 360.0, cat)?;

        let mut base = serde_json::Map::new();
        if let Some(id) = self.drawing_id {
            base.insert("drawingId".to_owned(), json!(id));
        }

        let mut resize = base.clone();
        resize.insert(
            "widthEmu".to_owned(),
            json!((w_pt * EMU_PER_PT).round() as i64),
        );
        resize.insert(
            "heightEmu".to_owned(),
            json!((h_pt * EMU_PER_PT).round() as i64),
        );

        let mut wrap = base.clone();
        wrap.insert("mode".to_owned(), json!(self.wrap_mode));
        wrap.insert("wrapText".to_owned(), json!(self.wrap_text));

        let mut transform = base.clone();
        transform.insert(
            "rotation60k".to_owned(),
            json!((rot_deg * 60_000.0).round() as i32),
        );
        transform.insert("flipH".to_owned(), json!(self.flip_h));
        transform.insert("flipV".to_owned(), json!(self.flip_v));

        let mut cmds = vec![
            cmd_req("image.resize", Value::Object(resize)),
            cmd_req("image.wrap", Value::Object(wrap)),
            cmd_req("image.transform", Value::Object(transform)),
        ];
        if self.is_shape {
            return Ok(cmds);
        }

        let cl = parse_bounded_percent(&self.crop_left_pct_text, 0.0, 99.0, cat)?;
        let ct = parse_bounded_percent(&self.crop_top_pct_text, 0.0, 99.0, cat)?;
        let cr = parse_bounded_percent(&self.crop_right_pct_text, 0.0, 99.0, cat)?;
        let cb = parse_bounded_percent(&self.crop_bottom_pct_text, 0.0, 99.0, cat)?;

        let link = self.hyperlink.trim();
        let safe_link = if link.is_empty() {
            Value::Null
        } else {
            let safe = validate_safe_hyperlink_str(link, cat)?;
            Value::String(safe)
        };

        let mut crop = base.clone();
        crop.insert("left".to_owned(), json!((cl * 1000.0).round() as i32));
        crop.insert("top".to_owned(), json!((ct * 1000.0).round() as i32));
        crop.insert("right".to_owned(), json!((cr * 1000.0).round() as i32));
        crop.insert("bottom".to_owned(), json!((cb * 1000.0).round() as i32));

        let mut meta = base;
        meta.insert("altText".to_owned(), json!(self.alt_text.trim()));
        meta.insert("decorative".to_owned(), json!(self.decorative));
        meta.insert("title".to_owned(), json!(self.title.trim()));
        meta.insert("hyperlink".to_owned(), safe_link);

        cmds.push(cmd_req("image.crop", Value::Object(crop)));
        cmds.push(cmd_req("image.altText", Value::Object(meta)));
        Ok(cmds)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressImageDialogState {
    pub preset: ImageCompressionPreset,
    pub custom_ppi_text: String,
    pub jpeg_quality_text: String,
    pub format: ImageCompressionFormat,
    pub delete_cropped_areas: bool,
    pub apply_only_to_selected: bool,
    pub has_selected_drawing: bool,
    pub preview: Option<ImageCompressPreview>,
    pub validation_error: Option<String>,
}

impl Default for CompressImageDialogState {
    fn default() -> Self {
        Self {
            preset: ImageCompressionPreset::Web150,
            custom_ppi_text: "150".to_owned(),
            jpeg_quality_text: "85".to_owned(),
            format: ImageCompressionFormat::Auto,
            delete_cropped_areas: false,
            apply_only_to_selected: false,
            has_selected_drawing: false,
            preview: None,
            validation_error: None,
        }
    }
}

fn format_byte_count(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", (bytes as f64) / 1024.0)
    } else {
        format!("{:.2} MB", (bytes as f64) / (1024.0 * 1024.0))
    }
}

impl CompressImageDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let has_selected_drawing = session.selection().selected_drawing().is_some();
        let mut st = Self {
            has_selected_drawing,
            apply_only_to_selected: has_selected_drawing,
            ..Self::default()
        };
        st.refresh_preview(session);
        st
    }

    pub fn apply_jxl_rate(&mut self, quality: u8) {
        self.jpeg_quality_text = quality.to_string();
        self.validation_error = None;
    }

    pub fn plan_options(&self, cat: &Catalog) -> Result<ImageCompressPlanOptions, String> {
        let quality = parse_bounded_usize(&self.jpeg_quality_text, 10, 100, cat)?;
        let custom_ppi = if self.preset == ImageCompressionPreset::Custom {
            let ppi = parse_bounded_usize(&self.custom_ppi_text, 1, 2400, cat)?;
            Some(u16::try_from(ppi).unwrap_or(2400))
        } else {
            None
        };
        let quality_u8 = u8::try_from(quality).unwrap_or(85);
        Ok(ImageCompressPlanOptions {
            preset: self.preset,
            custom_ppi,
            jpeg_quality: quality_u8,
            jxl_quality: (self.format == ImageCompressionFormat::Jxl).then_some(quality_u8),
            format: self.format,
            delete_cropped_areas: self.delete_cropped_areas,
            apply_to_all: !self.apply_only_to_selected,
        })
    }

    pub fn refresh_preview(&mut self, session: &EditorSession) {
        let cat = rocx_i18n::catalog(session.locale());
        self.preview = self
            .plan_options(cat)
            .ok()
            .and_then(|opts| preview_image_compression(session, opts).ok());
    }

    #[must_use]
    pub fn format_preview_banner(&self, cat: &Catalog) -> String {
        match self.preview {
            Some(p) if p.target_count > 0 && p.saved_bytes() > 0 => {
                let after = format_byte_count(p.compressed_bytes);
                let saved = format_byte_count(p.saved_bytes());
                let pct = if p.original_bytes > 0 {
                    ((p.saved_bytes() as u128 * 100) / (p.original_bytes as u128)).min(100)
                } else {
                    0
                };
                fmt_key(
                    cat,
                    "dialogs.compressImage.previewSavings",
                    &[
                        ("after", &after),
                        ("saved", &saved),
                        ("percent", &pct.to_string()),
                    ],
                )
            }
            _ => cat.translate("dialogs.compressImage.noSavings"),
        }
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let opts = self.plan_options(cat)?;
        let preset_str = match opts.preset {
            ImageCompressionPreset::Print220 => "print220",
            ImageCompressionPreset::Web150 => "web150",
            ImageCompressionPreset::Email96 => "email96",
            ImageCompressionPreset::Custom => "custom",
        };
        let format_str = match opts.format {
            ImageCompressionFormat::Auto => "auto",
            ImageCompressionFormat::Jpeg => "jpeg",
            ImageCompressionFormat::Png => "png",
            ImageCompressionFormat::Jxl => "jxl",
        };
        let mut params = serde_json::Map::new();
        params.insert("preset".to_owned(), json!(preset_str));
        if let Some(ppi) = opts.custom_ppi {
            params.insert("targetPpi".to_owned(), json!(ppi));
        }
        params.insert("jpegQuality".to_owned(), json!(opts.jpeg_quality));
        if opts.format == ImageCompressionFormat::Jxl {
            params.insert("jxlQuality".to_owned(), json!(opts.effective_jxl_quality()));
        }
        params.insert("format".to_owned(), json!(format_str));
        params.insert(
            "deleteCroppedAreas".to_owned(),
            json!(opts.delete_cropped_areas),
        );
        params.insert("applyToAll".to_owned(), json!(opts.apply_to_all));
        Ok(vec![cmd_req("image.compress", Value::Object(params))])
    }
}

/// Preset fill + outline color swatch in the Insert Shape and Shape Properties dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapeColorPresetSwatch {
    pub id: &'static str,
    pub label_key: &'static str,
    pub fill_hex: Option<&'static str>,
    pub stroke_hex: Option<&'static str>,
}

/// Office-style preset fill/outline color swatches for shape creation and formatting.
pub const SHAPE_PRESET_COLOR_SWATCHES: &[ShapeColorPresetSwatch] = &[
    ShapeColorPresetSwatch {
        id: "blue",
        label_key: "colorPicker.colors.blue",
        fill_hex: Some("4F81BD"),
        stroke_hex: Some("2F5597"),
    },
    ShapeColorPresetSwatch {
        id: "darkBlue",
        label_key: "colorPicker.colors.darkBlue",
        fill_hex: Some("4472C4"),
        stroke_hex: Some("2F528F"),
    },
    ShapeColorPresetSwatch {
        id: "orange",
        label_key: "colorPicker.colors.orange",
        fill_hex: Some("ED7D31"),
        stroke_hex: Some("AE5A21"),
    },
    ShapeColorPresetSwatch {
        id: "green",
        label_key: "colorPicker.colors.green",
        fill_hex: Some("70AD47"),
        stroke_hex: Some("507E32"),
    },
    ShapeColorPresetSwatch {
        id: "yellow",
        label_key: "colorPicker.colors.yellow",
        fill_hex: Some("FFC000"),
        stroke_hex: Some("BC8C00"),
    },
    ShapeColorPresetSwatch {
        id: "purple",
        label_key: "colorPicker.colors.purple",
        fill_hex: Some("7030A0"),
        stroke_hex: Some("512274"),
    },
    ShapeColorPresetSwatch {
        id: "lightBlue",
        label_key: "colorPicker.colors.lightBlue",
        fill_hex: Some("DDEBF7"),
        stroke_hex: Some("4472C4"),
    },
    ShapeColorPresetSwatch {
        id: "lightGray",
        label_key: "colorPicker.colors.lightGray",
        fill_hex: Some("F3F4F6"),
        stroke_hex: Some("374151"),
    },
];

/// Active category section selected in [`InsertShapeDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertShapeSection {
    Recent,
    Category(ShapeTemplateCategory),
}

impl Default for InsertShapeSection {
    fn default() -> Self {
        Self::Category(ShapeTemplateCategory::Lines)
    }
}

impl InsertShapeSection {
    #[must_use]
    pub const fn default_for_recent(has_recent: bool) -> Self {
        if has_recent {
            Self::Recent
        } else {
            Self::Category(ShapeTemplateCategory::Lines)
        }
    }
}

/// Model state for [`crate::state::ActiveDialog::InsertShape`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertShapeDialogState {
    pub active_section: InsertShapeSection,
    pub template_id: String,
    pub preset: ShapePresetKind,
    pub fill_hex: Option<String>,
    pub stroke_hex: Option<String>,
    pub is_textbox: bool,
    pub head_end: Option<String>,
    pub tail_end: Option<String>,
    pub width_emu: i64,
    pub height_emu: i64,
    pub validation_error: Option<String>,
}

impl Default for InsertShapeDialogState {
    fn default() -> Self {
        Self {
            active_section: InsertShapeSection::default(),
            template_id: "rect".to_owned(),
            preset: ShapePresetKind::Rect,
            fill_hex: Some("4F81BD".to_owned()),
            stroke_hex: Some("2F5597".to_owned()),
            is_textbox: false,
            head_end: None,
            tail_end: None,
            width_emu: 1_828_800,
            height_emu: 914_400,
            validation_error: None,
        }
    }
}

impl InsertShapeDialogState {
    /// Selects a template entry from the catalog, updating preset, arrow heads, default fill, and textbox mode.
    pub fn select_template(&mut self, entry: &ShapeTemplateEntry) {
        self.template_id = entry.id.clone();
        self.preset = entry.preset_kind().unwrap_or(ShapePresetKind::Rect);
        self.head_end = entry.head_end.clone();
        self.tail_end = entry.tail_end.clone();
        self.is_textbox = entry.is_textbox;
        self.fill_hex = if entry.default_no_fill {
            None
        } else {
            Some(self.fill_hex.take().unwrap_or_else(|| "4F81BD".to_owned()))
        };
        if self.stroke_hex.is_none() {
            self.stroke_hex = Some("2F5597".to_owned());
        }
        self.validation_error = None;
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let fill = match self.fill_hex.as_deref() {
            Some(raw) => normalize_hex_or_auto(raw, false, cat)?,
            None => None,
        };
        let stroke = match self.stroke_hex.as_deref() {
            Some(raw) => normalize_hex_or_auto(raw, false, cat)?,
            None => None,
        };
        Ok(cmd_req(
            "insert.shape",
            json!({
                "preset": self.preset.as_prst_str(),
                "widthEmu": self.width_emu,
                "heightEmu": self.height_emu,
                "fillHex": fill,
                "strokeHex": stroke,
                "isTextbox": self.is_textbox,
                "headEnd": self.head_end,
                "tailEnd": self.tail_end,
            }),
        ))
    }
}

/// Model state for [`crate::state::ActiveDialog::ShapeProperties`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapePropertiesDialogState {
    pub drawing_id: Option<u64>,
    pub preset: ShapePresetKind,
    pub no_fill: bool,
    pub fill_hex_text: String,
    pub no_stroke: bool,
    pub stroke_hex_text: String,
    pub stroke_width_pt_text: String,
    pub stroke_dash: ShapeStrokeDash,
    pub is_textbox: bool,
    pub body_text: String,
    pub initial_body_text: String,
    pub vertical_anchor: ShapeVerticalAnchor,
    pub margin_left_pt_text: String,
    pub margin_top_pt_text: String,
    pub margin_right_pt_text: String,
    pub margin_bottom_pt_text: String,
    pub linked_txbx_id: Option<u32>,
    pub linked_txbx_seq: Option<u32>,
    pub available_link_targets: Vec<(u64, String)>,
    pub selected_link_target_id: Option<u64>,
    pub unlink_requested: bool,
    pub validation_error: Option<String>,
}

impl Default for ShapePropertiesDialogState {
    fn default() -> Self {
        Self {
            drawing_id: None,
            preset: ShapePresetKind::Rect,
            no_fill: false,
            fill_hex_text: "4F81BD".to_owned(),
            no_stroke: false,
            stroke_hex_text: "2F5597".to_owned(),
            stroke_width_pt_text: format_length(1.0, LengthUnit::Pt),
            stroke_dash: ShapeStrokeDash::Solid,
            is_textbox: false,
            body_text: String::new(),
            initial_body_text: String::new(),
            vertical_anchor: ShapeVerticalAnchor::Top,
            margin_left_pt_text: format_length(7.2, LengthUnit::Pt),
            margin_top_pt_text: format_length(3.6, LengthUnit::Pt),
            margin_right_pt_text: format_length(7.2, LengthUnit::Pt),
            margin_bottom_pt_text: format_length(3.6, LengthUnit::Pt),
            linked_txbx_id: None,
            linked_txbx_seq: None,
            available_link_targets: Vec::new(),
            selected_link_target_id: None,
            unlink_requested: false,
            validation_error: None,
        }
    }
}

fn collect_shape_link_targets(
    pkg: &OoxmlPackage,
    part: &OoxmlPart,
    current_drawing_id: NodeId,
) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    let mut stack = vec![&part.root];
    while let Some(elem) = stack.pop() {
        if elem.kind == NodeKind::Drawing && elem.id != current_drawing_id {
            if let Some(sum) = read_shape_summary(pkg, &part.part_id, elem.id)
                && sum.linked_txbx_id.is_none()
            {
                let base_name = sum.name.trim();
                let label = if base_name.is_empty() {
                    format!("Shape #{}", elem.id.0)
                } else {
                    format!("{base_name} (#{})", elem.id.0)
                };
                out.push((elem.id.0, label));
            }
            continue;
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    out
}

impl ShapePropertiesDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self::default();
        let Some(drawing_id) = session.selection().selected_drawing() else {
            return st;
        };
        let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
            return st;
        };
        let Some(summary) = read_shape_summary(session.package(), &part.part_id, drawing_id) else {
            return st;
        };
        st.drawing_id = Some(drawing_id.0);
        st.preset = summary.preset.unwrap_or(ShapePresetKind::Rect);
        match summary.fill_hex {
            Some(hex) => {
                st.no_fill = false;
                st.fill_hex_text = hex;
            }
            None => {
                st.no_fill = true;
                st.fill_hex_text = "FFFFFF".to_owned();
            }
        }
        match summary.stroke_hex {
            Some(hex) => {
                st.no_stroke = false;
                st.stroke_hex_text = hex;
            }
            None => {
                st.no_stroke = true;
                st.stroke_hex_text = "000000".to_owned();
            }
        }
        let width_pt = summary.stroke_width_emu.unwrap_or(12_700) as f64 / EMU_PER_PT;
        st.stroke_width_pt_text = format_length(width_pt, LengthUnit::Pt);
        st.stroke_dash = summary.stroke_dash;
        st.is_textbox = summary.is_textbox;
        st.body_text = summary.body_text.clone();
        st.initial_body_text = summary.body_text;
        st.vertical_anchor = summary.vertical_anchor;
        st.margin_left_pt_text = format_length(
            summary.text_insets.left_emu as f64 / EMU_PER_PT,
            LengthUnit::Pt,
        );
        st.margin_top_pt_text = format_length(
            summary.text_insets.top_emu as f64 / EMU_PER_PT,
            LengthUnit::Pt,
        );
        st.margin_right_pt_text = format_length(
            summary.text_insets.right_emu as f64 / EMU_PER_PT,
            LengthUnit::Pt,
        );
        st.margin_bottom_pt_text = format_length(
            summary.text_insets.bottom_emu as f64 / EMU_PER_PT,
            LengthUnit::Pt,
        );
        st.linked_txbx_id = summary.linked_txbx_id;
        st.linked_txbx_seq = summary.linked_txbx_seq;
        st.available_link_targets = collect_shape_link_targets(session.package(), part, drawing_id);
        st
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let fill_val = if self.no_fill {
            Value::Null
        } else {
            let hex = normalize_hex_or_auto(&self.fill_hex_text, false, cat)?
                .ok_or_else(|| cat.translate("colorPicker.invalidHex"))?;
            Value::String(hex)
        };
        let stroke_val = if self.no_stroke {
            Value::Null
        } else {
            let hex = normalize_hex_or_auto(&self.stroke_hex_text, false, cat)?
                .ok_or_else(|| cat.translate("colorPicker.invalidHex"))?;
            Value::String(hex)
        };
        let stroke_w_pt =
            parse_bounded_length_pt(&self.stroke_width_pt_text, LengthUnit::Pt, 0.0, 1584.0, cat)?;
        let ml_pt =
            parse_bounded_length_pt(&self.margin_left_pt_text, LengthUnit::Pt, 0.0, 360.0, cat)?;
        let mt_pt =
            parse_bounded_length_pt(&self.margin_top_pt_text, LengthUnit::Pt, 0.0, 360.0, cat)?;
        let mr_pt =
            parse_bounded_length_pt(&self.margin_right_pt_text, LengthUnit::Pt, 0.0, 360.0, cat)?;
        let mb_pt =
            parse_bounded_length_pt(&self.margin_bottom_pt_text, LengthUnit::Pt, 0.0, 360.0, cat)?;

        let mut style_params = serde_json::Map::new();
        if let Some(id) = self.drawing_id {
            style_params.insert("drawingId".to_owned(), json!(id));
        }
        style_params.insert("preset".to_owned(), json!(self.preset.as_prst_str()));
        style_params.insert("fillHex".to_owned(), fill_val);
        style_params.insert("strokeHex".to_owned(), stroke_val);
        style_params.insert(
            "strokeWidthEmu".to_owned(),
            json!((stroke_w_pt * EMU_PER_PT).round() as i64),
        );
        style_params.insert(
            "strokeDash".to_owned(),
            json!(self.stroke_dash.as_prst_str()),
        );
        style_params.insert(
            "verticalAnchor".to_owned(),
            json!(self.vertical_anchor.as_wml_str()),
        );
        style_params.insert(
            "textInsets".to_owned(),
            json!({
                "leftEmu": (ml_pt * EMU_PER_PT).round() as i64,
                "topEmu": (mt_pt * EMU_PER_PT).round() as i64,
                "rightEmu": (mr_pt * EMU_PER_PT).round() as i64,
                "bottomEmu": (mb_pt * EMU_PER_PT).round() as i64,
            }),
        );
        if self.body_text != self.initial_body_text {
            style_params.insert("bodyText".to_owned(), json!(self.body_text));
        }

        let mut cmds = vec![cmd_req("shape.style", Value::Object(style_params))];
        if self.unlink_requested {
            let unlink_params = match self.drawing_id {
                Some(id) => json!({ "drawingId": id }),
                None => json!({}),
            };
            cmds.push(cmd_req("shape.unlinkTextBox", unlink_params));
        } else if let (Some(src_id), Some(tgt_id)) = (self.drawing_id, self.selected_link_target_id)
        {
            cmds.push(cmd_req(
                "shape.linkTextBox",
                json!({
                    "sourceDrawingId": src_id,
                    "targetDrawingId": tgt_id,
                }),
            ));
        }
        Ok(cmds)
    }
}

#[derive(Debug, Clone)]
struct SmartArtFlatRow {
    id: String,
    label: String,
    depth: usize,
}

enum SmartArtDeleteRes {
    NotFound,
    Blocked,
    Deleted(Option<String>),
}

fn smartart_total_nodes(nodes: &[rocx_store::SmartArtNode]) -> usize {
    nodes
        .iter()
        .map(|n| 1 + smartart_total_nodes(&n.children))
        .sum()
}

fn smartart_max_depth(node: &rocx_store::SmartArtNode) -> usize {
    1 + node
        .children
        .iter()
        .map(smartart_max_depth)
        .max()
        .unwrap_or(0)
}

fn smartart_max_seq(nodes: &[rocx_store::SmartArtNode]) -> usize {
    let mut max_seq = 0usize;
    for node in nodes {
        if let Some(num) = node
            .id
            .strip_prefix('n')
            .and_then(|s| s.parse::<usize>().ok())
        {
            max_seq = max_seq.max(num);
        }
        max_seq = max_seq.max(smartart_max_seq(&node.children));
    }
    max_seq
}

fn smartart_node_exists(nodes: &[rocx_store::SmartArtNode], id: &str) -> bool {
    nodes
        .iter()
        .any(|n| n.id == id || smartart_node_exists(&n.children, id))
}

fn smartart_find_label<'a>(nodes: &'a [rocx_store::SmartArtNode], id: &str) -> Option<&'a str> {
    for node in nodes {
        if node.id == id {
            return Some(node.label.as_str());
        }
        if let Some(found) = smartart_find_label(&node.children, id) {
            return Some(found);
        }
    }
    None
}

fn smartart_update_label(nodes: &mut [rocx_store::SmartArtNode], id: &str, label: &str) -> bool {
    for node in nodes {
        if node.id == id {
            if node.label == label {
                return false;
            }
            node.label = label.to_owned();
            return true;
        }
        if smartart_update_label(&mut node.children, id, label) {
            return true;
        }
    }
    false
}

fn smartart_add_sibling_in(
    nodes: &mut Vec<rocx_store::SmartArtNode>,
    target_id: &str,
    new_node: &rocx_store::SmartArtNode,
) -> bool {
    if let Some(pos) = nodes.iter().position(|n| n.id == target_id) {
        nodes.insert(pos + 1, new_node.clone());
        return true;
    }
    for node in nodes.iter_mut() {
        if smartart_add_sibling_in(&mut node.children, target_id, new_node) {
            return true;
        }
    }
    false
}

fn smartart_add_child_in(
    nodes: &mut [rocx_store::SmartArtNode],
    depth: usize,
    target_id: &str,
    new_node: &rocx_store::SmartArtNode,
) -> bool {
    for node in nodes.iter_mut() {
        if node.id == target_id {
            if depth >= rocx_store::MAX_SMARTART_DEPTH {
                return false;
            }
            node.children.push(new_node.clone());
            return true;
        }
        if smartart_add_child_in(&mut node.children, depth + 1, target_id, new_node) {
            return true;
        }
    }
    false
}

fn smartart_promote_in(nodes: &mut Vec<rocx_store::SmartArtNode>, target_id: &str) -> bool {
    for p_idx in 0..nodes.len() {
        if let Some(c_idx) = nodes[p_idx].children.iter().position(|c| c.id == target_id) {
            let moved = nodes[p_idx].children.remove(c_idx);
            nodes.insert(p_idx + 1, moved);
            return true;
        }
        if smartart_promote_in(&mut nodes[p_idx].children, target_id) {
            return true;
        }
    }
    false
}

fn smartart_demote_in(
    nodes: &mut Vec<rocx_store::SmartArtNode>,
    slice_depth: usize,
    target_id: &str,
) -> bool {
    if let Some(idx) = nodes.iter().position(|n| n.id == target_id) {
        if idx == 0 {
            return false;
        }
        let subtree_depth = smartart_max_depth(&nodes[idx]);
        if slice_depth + subtree_depth > rocx_store::MAX_SMARTART_DEPTH {
            return false;
        }
        let moved = nodes.remove(idx);
        nodes[idx - 1].children.push(moved);
        return true;
    }
    for node in nodes.iter_mut() {
        if smartart_demote_in(&mut node.children, slice_depth + 1, target_id) {
            return true;
        }
    }
    false
}

fn smartart_move_in(nodes: &mut [rocx_store::SmartArtNode], target_id: &str, delta: isize) -> bool {
    if let Some(idx) = nodes.iter().position(|n| n.id == target_id) {
        let Some(target_idx) = idx.checked_add_signed(delta) else {
            return false;
        };
        if target_idx >= nodes.len() {
            return false;
        }
        nodes.swap(idx, target_idx);
        return true;
    }
    for node in nodes.iter_mut() {
        if smartart_move_in(&mut node.children, target_id, delta) {
            return true;
        }
    }
    false
}

fn smartart_delete_in(
    nodes: &mut Vec<rocx_store::SmartArtNode>,
    is_root: bool,
    target_id: &str,
) -> SmartArtDeleteRes {
    if let Some(idx) = nodes.iter().position(|n| n.id == target_id) {
        if is_root && nodes.len() <= 1 {
            return SmartArtDeleteRes::Blocked;
        }
        nodes.remove(idx);
        let next = nodes
            .get(idx)
            .or_else(|| idx.checked_sub(1).and_then(|p| nodes.get(p)))
            .map(|n| n.id.clone());
        return SmartArtDeleteRes::Deleted(next);
    }
    for parent in nodes.iter_mut() {
        match smartart_delete_in(&mut parent.children, false, target_id) {
            SmartArtDeleteRes::NotFound => {}
            SmartArtDeleteRes::Blocked => return SmartArtDeleteRes::Blocked,
            SmartArtDeleteRes::Deleted(next) => {
                return SmartArtDeleteRes::Deleted(next.or_else(|| Some(parent.id.clone())));
            }
        }
    }
    SmartArtDeleteRes::NotFound
}

fn smartart_flatten_rows(
    nodes: &[rocx_store::SmartArtNode],
    depth: usize,
    out: &mut Vec<SmartArtFlatRow>,
) {
    for node in nodes {
        out.push(SmartArtFlatRow {
            id: node.id.clone(),
            label: node.label.clone(),
            depth,
        });
        smartart_flatten_rows(&node.children, depth + 1, out);
    }
}

fn smartart_nodes_to_json(nodes: &[rocx_store::SmartArtNode]) -> Vec<Value> {
    nodes
        .iter()
        .map(|n| {
            let children = smartart_nodes_to_json(&n.children);
            if n.role == rocx_store::SmartArtNodeRole::Assistant {
                json!({
                    "id": n.id,
                    "label": n.label,
                    "role": "assistant",
                    "children": children,
                })
            } else {
                json!({
                    "id": n.id,
                    "label": n.label,
                    "children": children,
                })
            }
        })
        .collect()
}

fn smartart_nodes_valid(nodes: &[rocx_store::SmartArtNode]) -> bool {
    nodes.iter().all(|n| {
        rocx_store::is_valid_xml_text(&n.label)
            && n.label.chars().count() <= rocx_store::MAX_SMARTART_LABEL_CHARS
            && smartart_nodes_valid(&n.children)
    })
}

/// Model state for [`crate::state::ActiveDialog::SmartArt`].
#[derive(Clone, Debug)]
pub struct SmartArtDialogState {
    /// Selected drawing ID when editing an existing SmartArt diagram; `None` for insertion.
    pub editing_drawing_id: Option<u64>,
    /// Selected OOXML diagram layout family.
    pub layout: rocx_contracts::SmartArtLayoutKind,
    /// Selected theme-resolved palette variant.
    pub palette: rocx_contracts::SmartArtColorPalette,
    /// Diagram extent width in EMUs.
    pub width_emu: i64,
    /// Diagram extent height in EMUs.
    pub height_emu: i64,
    /// Hierarchical SmartArt nodes.
    pub nodes: Vec<rocx_store::SmartArtNode>,
    /// Currently selected node ID inside the tree editor.
    pub selected_node_id: Option<String>,
    /// Editable label text synced with `smartart.node_label` input.
    pub selected_label_text: String,
    /// Monotonic node sequence counter for generating unique node IDs.
    pub next_node_seq: usize,
    /// Rasterized live preview image rendered via `vello_cpu`.
    pub preview_image: Option<std::sync::Arc<gpui_kit::RenderImage>>,
    /// Validation message displayed inline inside the dialog.
    pub validation_error: Option<String>,
}

impl Default for SmartArtDialogState {
    fn default() -> Self {
        let spec = rocx_store::SmartArtSpec::default();
        let selected_node_id = spec.nodes.first().map(|n| n.id.clone());
        let selected_label_text = spec
            .nodes
            .first()
            .map_or_else(String::new, |n| n.label.clone());
        let next_node_seq = smartart_max_seq(&spec.nodes).saturating_add(1).max(4);
        Self {
            editing_drawing_id: None,
            layout: spec.layout,
            palette: spec.palette,
            width_emu: spec.width_emu,
            height_emu: spec.height_emu,
            nodes: spec.nodes,
            selected_node_id,
            selected_label_text,
            next_node_seq,
            preview_image: None,
            validation_error: None,
        }
    }
}

impl SmartArtDialogState {
    /// Populates the SmartArt modal state from an existing selected SmartArt drawing if present,
    /// or defaults to insertion mode with a 3-node template.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let Some(drawing_id) = session.selection().selected_drawing() else {
            return Self::default();
        };
        let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
            return Self::default();
        };
        let Some(spec) =
            rocx_store::read_smartart_spec(session.package(), &part.part_id, drawing_id)
        else {
            return Self::default();
        };
        let selected_node_id = spec.nodes.first().map(|n| n.id.clone());
        let selected_label_text = spec
            .nodes
            .first()
            .map_or_else(String::new, |n| n.label.clone());
        let next_node_seq = smartart_max_seq(&spec.nodes).saturating_add(1).max(1);
        Self {
            editing_drawing_id: Some(drawing_id.0),
            layout: spec.layout,
            palette: spec.palette,
            width_emu: spec.width_emu,
            height_emu: spec.height_emu,
            nodes: spec.nodes,
            selected_node_id,
            selected_label_text,
            next_node_seq,
            preview_image: None,
            validation_error: None,
        }
    }

    /// Replaces `preview_image` while deferring old GPU texture teardown into `drops`.
    pub fn replace_preview_image(
        &mut self,
        next: Option<std::sync::Arc<gpui_kit::RenderImage>>,
        drops: &mut Vec<std::sync::Arc<gpui_kit::RenderImage>>,
    ) {
        if let Some(prev) = self.preview_image.take() {
            drops.push(prev);
        }
        self.preview_image = next;
    }

    fn alloc_new_node(&mut self) -> rocx_store::SmartArtNode {
        while smartart_node_exists(&self.nodes, &format!("n{}", self.next_node_seq)) {
            self.next_node_seq += 1;
        }
        let seq = self.next_node_seq;
        self.next_node_seq += 1;
        rocx_store::SmartArtNode {
            id: format!("n{seq}"),
            label: format!("Item {seq}"),
            role: rocx_store::SmartArtNodeRole::Subordinate,
            children: Vec::new(),
        }
    }

    /// Selects `id` if it exists in the diagram hierarchy and syncs `selected_label_text`.
    pub fn select_node(&mut self, id: &str) {
        if let Some(label) = smartart_find_label(&self.nodes, id) {
            let owned = label.to_owned();
            self.selected_node_id = Some(id.to_owned());
            self.selected_label_text = owned;
        }
    }

    /// Updates the currently selected node label from input text. Returns `true` if changed.
    pub fn set_selected_label(&mut self, value: &str) -> bool {
        self.selected_label_text = value.to_owned();
        let Some(target) = self.selected_node_id.clone() else {
            return false;
        };
        smartart_update_label(&mut self.nodes, &target, value)
    }

    /// Inserts a sibling node immediately after the selected node.
    pub fn add_sibling(&mut self) -> bool {
        if smartart_total_nodes(&self.nodes) >= rocx_store::MAX_SMARTART_NODES {
            return false;
        }
        let new_node = self.alloc_new_node();
        let inserted = match self.selected_node_id.clone() {
            Some(target) => smartart_add_sibling_in(&mut self.nodes, &target, &new_node),
            None => false,
        };
        if !inserted {
            self.nodes.push(new_node.clone());
        }
        self.selected_node_id = Some(new_node.id);
        self.selected_label_text = new_node.label;
        true
    }

    /// Appends a child node under the selected node if depth and node budgets permit.
    pub fn add_child(&mut self) -> bool {
        if smartart_total_nodes(&self.nodes) >= rocx_store::MAX_SMARTART_NODES {
            return false;
        }
        let Some(target) = self.selected_node_id.clone() else {
            return false;
        };
        let new_node = self.alloc_new_node();
        if !smartart_add_child_in(&mut self.nodes, 1, &target, &new_node) {
            return false;
        }
        self.selected_node_id = Some(new_node.id);
        self.selected_label_text = new_node.label;
        true
    }

    /// Promotes the selected node one hierarchy level closer to root.
    pub fn promote(&mut self) -> bool {
        let Some(target) = self.selected_node_id.as_deref() else {
            return false;
        };
        smartart_promote_in(&mut self.nodes, target)
    }

    /// Demotes the selected node into its preceding sibling's children list.
    pub fn demote(&mut self) -> bool {
        let Some(target) = self.selected_node_id.as_deref() else {
            return false;
        };
        smartart_demote_in(&mut self.nodes, 1, target)
    }

    /// Moves the selected node earlier among its siblings.
    pub fn move_up(&mut self) -> bool {
        let Some(target) = self.selected_node_id.as_deref() else {
            return false;
        };
        smartart_move_in(&mut self.nodes, target, -1)
    }

    /// Moves the selected node later among its siblings.
    pub fn move_down(&mut self) -> bool {
        let Some(target) = self.selected_node_id.as_deref() else {
            return false;
        };
        smartart_move_in(&mut self.nodes, target, 1)
    }

    /// Deletes the selected node and subtree while keeping at least one root node.
    pub fn delete_selected(&mut self) -> bool {
        let Some(target) = self.selected_node_id.clone() else {
            return false;
        };
        let SmartArtDeleteRes::Deleted(next) = smartart_delete_in(&mut self.nodes, true, &target)
        else {
            return false;
        };
        let resolved = next.or_else(|| self.nodes.first().map(|n| n.id.clone()));
        self.selected_label_text = resolved
            .as_deref()
            .and_then(|id| smartart_find_label(&self.nodes, id))
            .map_or_else(String::new, str::to_owned);
        self.selected_node_id = resolved;
        true
    }

    #[must_use]
    fn to_spec(&self) -> rocx_store::SmartArtSpec {
        rocx_store::SmartArtSpec {
            layout: self.layout,
            palette: self.palette,
            width_emu: self.width_emu,
            height_emu: self.height_emu,
            nodes: self.nodes.clone(),
        }
    }

    /// Synthesizes vector shapes and rasterizes a live `vello_cpu` preview tile.
    pub fn render_preview_tile(
        &self,
        pkg: &rocx_store::OoxmlPackage,
        fonts: &rocx_fonts::FontRegistry,
        dark_canvas: bool,
        width_px: u32,
        height_px: u32,
    ) -> Result<rocx_render::RgbaTile, String> {
        let w_px = width_px.max(16);
        let h_px = height_px.max(16);
        let w_pt = f64::from(w_px);
        let h_pt = f64::from(h_px);
        let theme = rocx_layout::ThemeCatalog::from_package(pkg);
        let measurer = rocx_fonts::BorrowedTextMeasurer::new(fonts);
        let spec = self.to_spec();
        let bounds = kurbo::Rect::new(8.0, 8.0, (w_pt - 8.0).max(16.0), (h_pt - 8.0).max(16.0));
        let drawing_id = rocx_contracts::NodeId(self.editing_drawing_id.unwrap_or(1));
        let shapes = rocx_layout::smartart::synthesize_smartart_shapes(
            &spec,
            bounds,
            &theme,
            Some(&measurer),
            pkg.main_part_id(),
            drawing_id,
        );
        let list = rocx_paint_ir::paint_diagram_shapes_preview(&shapes, w_pt, h_pt, dark_canvas)
            .map_err(|e| e.to_string())?;
        let req = rocx_render::TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: w_px,
            height_px: h_px,
        };
        rocx_render::rasterize_page_tile(
            &list,
            &req,
            &rocx_render::FontRegistryGlyphProvider(fonts),
        )
        .map_err(|e| e.to_string())
    }

    /// Re-renders `preview_image` for live display inside the modal, queueing old textures for drop.
    pub fn refresh_preview_image(
        &mut self,
        pkg: &rocx_store::OoxmlPackage,
        fonts: &rocx_fonts::FontRegistry,
        dark_canvas: bool,
        width_px: u32,
        height_px: u32,
        drops: &mut Vec<std::sync::Arc<gpui_kit::RenderImage>>,
    ) {
        let next = self
            .render_preview_tile(pkg, fonts, dark_canvas, width_px, height_px)
            .ok()
            .and_then(|tile| crate::tile_cache::rgba_tile_into_render_image(tile).ok());
        self.replace_preview_image(next, drops);
    }

    /// Validates the diagram state and builds `insert.smartArt` or `smartArt.update`.
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let total = smartart_total_nodes(&self.nodes);
        if total == 0
            || total > rocx_store::MAX_SMARTART_NODES
            || !smartart_nodes_valid(&self.nodes)
        {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        let nodes_json = Value::Array(smartart_nodes_to_json(&self.nodes));
        if let Some(did) = self.editing_drawing_id {
            return Ok(cmd_req(
                "smartArt.update",
                json!({
                    "drawingId": did,
                    "layout": self.layout.as_id_str(),
                    "palette": self.palette.as_id_str(),
                    "widthEmu": self.width_emu,
                    "heightEmu": self.height_emu,
                    "nodes": nodes_json,
                }),
            ));
        }
        Ok(cmd_req(
            "insert.smartArt",
            json!({
                "layout": self.layout.as_id_str(),
                "palette": self.palette.as_id_str(),
                "widthEmu": self.width_emu,
                "heightEmu": self.height_emu,
                "nodes": nodes_json,
            }),
        ))
    }
}

const BARCODE_FG_SWATCHES: [&str; 6] = ["000000", "1E293B", "1D4ED8", "7F1D1D", "14532D", "581C87"];
const BARCODE_BG_SWATCHES: [&str; 6] = ["FFFFFF", "F8FAFC", "FEF9C3", "E0F2FE", "FCE7F3", "ECFDF5"];

const fn barcode_default_payload(sym: BarcodeSymbology) -> &'static str {
    match sym {
        BarcodeSymbology::QrCode => "https://github.com/Hefaistos68/rocx",
        BarcodeSymbology::Code128 => "ROCX-123456",
        BarcodeSymbology::Ean13 => "4006381333931",
        BarcodeSymbology::Code39 => "ROCX-1234",
    }
}

const fn barcode_default_emu(sym: BarcodeSymbology) -> (i64, i64) {
    match sym {
        BarcodeSymbology::QrCode => (DEFAULT_BARCODE_WIDTH_EMU, DEFAULT_BARCODE_HEIGHT_EMU),
        BarcodeSymbology::Code128 | BarcodeSymbology::Ean13 | BarcodeSymbology::Code39 => (
            DEFAULT_LINEAR_BARCODE_WIDTH_EMU,
            DEFAULT_LINEAR_BARCODE_HEIGHT_EMU,
        ),
    }
}

/// Persistent modal state for inserting or editing an offline vector Barcode / QR Code.
#[derive(Clone, Debug)]
pub struct BarcodeDialogState {
    /// Selected drawing ID when editing an existing barcode; `None` for insertion.
    pub editing_drawing_id: Option<u64>,
    /// Active barcode symbology tab.
    pub symbology: BarcodeSymbology,
    /// Payload text bound to `barcode.payload`.
    pub payload: String,
    /// QR error correction level (`L`, `M`, `Q`, `H`).
    pub ec_level: QrErrorCorrection,
    /// Foreground hex RGB text bound to `barcode.fg_hex`.
    pub fg_hex_text: String,
    /// Background hex RGB text bound to `barcode.bg_hex`.
    pub bg_hex_text: String,
    /// When `true`, omits the background `<rect>` (`bg_hex: None`).
    pub transparent_bg: bool,
    /// Whether to draw human-readable text below the code.
    pub show_human_text: bool,
    /// Width measurement text bound to `barcode.width`.
    pub width_pt_text: String,
    /// Height measurement text bound to `barcode.height`.
    pub height_pt_text: String,
    /// Active measurement unit system for parsing/formatting dimensions.
    pub measurement_system: MeasurementSystem,
    /// Rasterized live preview image rendered offline via `vello_cpu`.
    pub preview_image: Option<std::sync::Arc<gpui_kit::RenderImage>>,
    /// Live preview error message shown when the current draft payload/color is invalid.
    pub preview_error: Option<String>,
    /// Validation message displayed inline inside the dialog banner.
    pub validation_error: Option<String>,
}

impl Default for BarcodeDialogState {
    fn default() -> Self {
        Self::from_spec_and_system(None, BarcodeSpec::default(), MeasurementSystem::Metric)
    }
}

impl BarcodeDialogState {
    fn from_spec_and_system(
        editing_drawing_id: Option<u64>,
        spec: BarcodeSpec,
        measurement_system: MeasurementSystem,
    ) -> Self {
        let unit = measurement_system.default_length_unit();
        let w_pt = spec.width_emu as f64 / EMU_PER_PT;
        let h_pt = spec.height_emu as f64 / EMU_PER_PT;
        let (transparent_bg, bg_hex_text) = match spec.bg_hex {
            Some(bg) => (false, bg),
            None => (true, "FFFFFF".to_owned()),
        };
        Self {
            editing_drawing_id,
            symbology: spec.symbology,
            payload: spec.payload,
            ec_level: spec.ec_level,
            fg_hex_text: spec.fg_hex,
            bg_hex_text,
            transparent_bg,
            show_human_text: spec.show_human_text,
            width_pt_text: format_length(w_pt, unit),
            height_pt_text: format_length(h_pt, unit),
            measurement_system,
            preview_image: None,
            preview_error: None,
            validation_error: None,
        }
    }

    /// Populates barcode modal state from an existing selected barcode drawing if present.
    #[must_use]
    pub fn from_session_with_system(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Self {
        if let Some(drawing_id) = session.selection().selected_drawing()
            && let Some(part) = story_part_ref(session.package(), session.selection().story())
            && let Some(elem) = find_element_in_part(part, drawing_id)
            && let Some(spec) = read_barcode_spec(elem)
        {
            return Self::from_spec_and_system(Some(drawing_id.0), spec, measurement_system);
        }
        Self::from_spec_and_system(None, BarcodeSpec::default(), measurement_system)
    }

    /// Replaces `preview_image` while queueing old GPU textures into `drops`.
    pub fn replace_preview_image(
        &mut self,
        next: Option<std::sync::Arc<gpui_kit::RenderImage>>,
        drops: &mut Vec<std::sync::Arc<gpui_kit::RenderImage>>,
    ) {
        if let Some(prev) = self.preview_image.take() {
            drops.push(prev);
        }
        self.preview_image = next;
    }

    /// Switches symbology tab, adapting unmodified default payloads and extents in insert mode.
    pub fn select_symbology(&mut self, next: BarcodeSymbology) -> bool {
        if self.symbology == next {
            return false;
        }
        let prev = self.symbology;
        self.symbology = next;
        self.validation_error = None;
        if self.editing_drawing_id.is_none() {
            let trimmed = self.payload.trim();
            if trimmed.is_empty() || trimmed == barcode_default_payload(prev) {
                self.payload = barcode_default_payload(next).to_owned();
            }
            let unit = self.measurement_system.default_length_unit();
            let (pw, ph) = barcode_default_emu(prev);
            let def_w = format_length(pw as f64 / EMU_PER_PT, unit);
            let def_h = format_length(ph as f64 / EMU_PER_PT, unit);
            if self.width_pt_text == def_w && self.height_pt_text == def_h {
                let (nw, nh) = barcode_default_emu(next);
                self.width_pt_text = format_length(nw as f64 / EMU_PER_PT, unit);
                self.height_pt_text = format_length(nh as f64 / EMU_PER_PT, unit);
            }
        }
        true
    }

    fn build_spec(&self, cat: &Catalog) -> Result<BarcodeSpec, String> {
        let unit = self.measurement_system.default_length_unit();
        let w_pt = parse_bounded_length_pt(&self.width_pt_text, unit, 18.0, 720.0, cat)?;
        let h_pt = parse_bounded_length_pt(&self.height_pt_text, unit, 18.0, 720.0, cat)?;
        let fg_hex = normalize_hex_rgb(&self.fg_hex_text)
            .map_err(|_| cat.translate("dialogs.validation.invalidColor"))?;
        let bg_hex = if self.transparent_bg {
            None
        } else {
            Some(
                normalize_hex_rgb(&self.bg_hex_text)
                    .map_err(|_| cat.translate("dialogs.validation.invalidColor"))?,
            )
        };
        let spec = BarcodeSpec {
            symbology: self.symbology,
            payload: self.payload.clone(),
            ec_level: self.ec_level,
            fg_hex,
            bg_hex,
            show_human_text: self.show_human_text,
            width_emu: (w_pt * EMU_PER_PT).round() as i64,
            height_emu: (h_pt * EMU_PER_PT).round() as i64,
        };
        spec.validate()
            .map_err(|_| cat.translate("dialogs.barcode.invalidPayload"))?;
        Ok(spec)
    }

    /// Renders offline SVG and rasterizes a live `vello_cpu` preview tile.
    pub fn render_preview_tile(
        &self,
        fonts: &rocx_fonts::FontRegistry,
        dark_canvas: bool,
        width_px: u32,
        height_px: u32,
        cat: &Catalog,
    ) -> Result<rocx_render::RgbaTile, String> {
        let spec = self.build_spec(cat)?;
        let svg = render_barcode_svg(&spec).map_err(|e| e.to_string())?;
        let w_px = width_px.max(16);
        let h_px = height_px.max(16);
        let w_pt = f64::from(w_px);
        let h_pt = f64::from(h_px);
        let mut list =
            rocx_paint_ir::PageDisplayList::new(0, w_pt, h_pt).map_err(|e| e.to_string())?;
        if dark_canvas || spec.bg_hex.is_none() {
            let bg = if dark_canvas {
                rocx_paint_ir::DARK_CANVAS_PAPER_RGBA
            } else {
                rocx_paint_ir::Rgba8::WHITE
            };
            let rect = kurbo::Rect::new(0.0, 0.0, w_pt, h_pt);
            list.push(rocx_paint_ir::DisplayCommand::FillPath {
                path: kurbo::Shape::to_path(&rect, 0.1),
                color: bg,
            });
        }
        let pad = 8.0;
        let inner_w = (w_pt - pad * 2.0).max(16.0);
        let inner_h = (h_pt - pad * 2.0).max(16.0);
        let aspect = (spec.width_emu as f64 / spec.height_emu.max(1) as f64).clamp(0.2, 5.0);
        let (draw_w, draw_h) = if inner_w / inner_h > aspect {
            (inner_h * aspect, inner_h)
        } else {
            (inner_w, inner_w / aspect)
        };
        let x0 = (w_pt - draw_w) * 0.5;
        let y0 = (h_pt - draw_h) * 0.5;
        let cmds = rocx_paint_ir::images::translate_svg_to_commands(
            svg.as_bytes(),
            kurbo::Rect::new(x0, y0, x0 + draw_w, y0 + draw_h),
            0.0,
            false,
            false,
        )
        .map_err(|e| e.to_string())?;
        list.commands.extend(cmds);
        let req = rocx_render::TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: w_px,
            height_px: h_px,
        };
        rocx_render::rasterize_page_tile(
            &list,
            &req,
            &rocx_render::FontRegistryGlyphProvider(fonts),
        )
        .map_err(|e| e.to_string())
    }

    /// Re-renders `preview_image` for live display inside the modal, queueing old GPU drops.
    pub fn refresh_preview_image(
        &mut self,
        fonts: &rocx_fonts::FontRegistry,
        dark_canvas: bool,
        width_px: u32,
        height_px: u32,
        cat: &Catalog,
        drops: &mut Vec<std::sync::Arc<gpui_kit::RenderImage>>,
    ) {
        match self.render_preview_tile(fonts, dark_canvas, width_px, height_px, cat) {
            Ok(tile) => match crate::tile_cache::rgba_tile_into_render_image(tile) {
                Ok(img) => {
                    self.preview_error = None;
                    self.replace_preview_image(Some(img), drops);
                }
                Err(err) => {
                    self.preview_error = Some(err.to_string());
                    self.replace_preview_image(None, drops);
                }
            },
            Err(err) => {
                self.preview_error = Some(err);
                self.replace_preview_image(None, drops);
            }
        }
    }

    /// Validates editor state and constructs `insert.barcode` or `barcode.update`.
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let spec = self.build_spec(cat)?;
        let bg_json = match &spec.bg_hex {
            Some(bg) => Value::String(bg.clone()),
            None => Value::Null,
        };
        if let Some(did) = self.editing_drawing_id {
            return Ok(cmd_req(
                "barcode.update",
                json!({
                    "drawingId": did,
                    "symbology": symbology_id_str(spec.symbology),
                    "payload": spec.payload,
                    "ecLevel": ec_level_id_str(spec.ec_level),
                    "fgHex": spec.fg_hex,
                    "bgHex": bg_json,
                    "showHumanText": spec.show_human_text,
                    "widthEmu": spec.width_emu,
                    "heightEmu": spec.height_emu,
                }),
            ));
        }
        Ok(cmd_req(
            "insert.barcode",
            json!({
                "symbology": symbology_id_str(spec.symbology),
                "payload": spec.payload,
                "ecLevel": ec_level_id_str(spec.ec_level),
                "fgHex": spec.fg_hex,
                "bgHex": bg_json,
                "showHumanText": spec.show_human_text,
                "widthEmu": spec.width_emu,
                "heightEmu": spec.height_emu,
            }),
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HyperlinkDialogState {
    pub text: String,
    pub url: String,
    pub anchor: String,
    pub tooltip: String,
    pub validation_error: Option<String>,
}

impl HyperlinkDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self {
            text: selected_paragraph_snippet(session),
            url: String::new(),
            anchor: String::new(),
            tooltip: String::new(),
            validation_error: None,
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let raw_url = self.url.trim();
        let raw_anchor = self.anchor.trim();
        let (url_opt, anchor_opt) = if !raw_url.is_empty() {
            match InsertSpecialDialogsState::validate_hyperlink_url(raw_url, cat)? {
                Some(SafeClickLink::ExternalUrl(u)) => (Some(u), non_empty_owned(raw_anchor)),
                Some(SafeClickLink::InternalBookmark(bm)) => (None, Some(bm)),
                None => return Err(cat.translate("hyperlink.unsafeScheme")),
            }
        } else if !raw_anchor.is_empty() {
            let clean = raw_anchor.strip_prefix('#').unwrap_or(raw_anchor);
            if clean.is_empty() || clean.chars().any(char::is_control) {
                return Err(cat.translate("hyperlink.unsafeScheme"));
            }
            (None, Some(clean.to_owned()))
        } else {
            return Err(cat.translate("hyperlinkPopup.refused"));
        };

        let mut params = serde_json::Map::new();
        if let Some(u) = url_opt {
            params.insert("url".to_owned(), json!(u));
        }
        if let Some(a) = anchor_opt {
            params.insert("anchor".to_owned(), json!(a));
        }
        if !self.text.trim().is_empty() {
            params.insert("text".to_owned(), json!(self.text.trim()));
        }
        if !self.tooltip.trim().is_empty() {
            params.insert("tooltip".to_owned(), json!(self.tooltip.trim()));
        }
        Ok(cmd_req("insert.hyperlink", Value::Object(params)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BookmarkDialogState {
    pub name: String,
    pub existing: Vec<String>,
    pub selected: Option<String>,
    pub validation_error: Option<String>,
}

impl BookmarkDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let existing = collect_document_bookmarks(session);
        let selected = existing.first().cloned();
        Self {
            name: String::new(),
            existing,
            selected,
            validation_error: None,
        }
    }

    /// Returns whether the bookmark name is non-empty after trimming.
    #[must_use]
    pub fn can_add(&self) -> bool {
        !self.name.trim().is_empty()
    }

    pub fn validate_name(&self, cat: &Catalog) -> Result<String, String> {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            return Err(cat.translate("dialogs.bookmark.nameEmpty"));
        }
        if trimmed.chars().count() > 40 {
            return Err(cat.translate("dialogs.bookmark.nameTooLong"));
        }
        let mut chars = trimmed.chars();
        if !chars.next().is_some_and(char::is_alphabetic) {
            return Err(cat.translate("dialogs.bookmark.nameInvalidStart"));
        }
        if !chars.all(|c| c.is_alphanumeric() || c == '_') {
            return Err(cat.translate("dialogs.bookmark.nameInvalidCharacter"));
        }
        Ok(trimmed.to_owned())
    }

    pub fn add_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let name = self.validate_name(cat)?;
        Ok(cmd_req("insert.bookmark", json!({ "name": name })))
    }

    #[must_use]
    pub fn delete_command(&self) -> Option<CommandRequest> {
        let target = self
            .selected
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.name.trim());
        if target.is_empty() {
            None
        } else {
            Some(cmd_req("insert.deleteBookmark", json!({ "name": target })))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaptionLabelKind {
    #[default]
    Figure,
    Table,
    Equation,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptionDialogState {
    pub anchor_paragraph_id: NodeId,
    pub label_kind: CaptionLabelKind,
    pub custom_label: String,
    pub caption_text: String,
    pub position_above: bool,
    pub include_chapter_number: bool,
    pub next_seq_by_label: BTreeMap<String, u32>,
    pub validation_error: Option<String>,
}

impl Default for CaptionDialogState {
    fn default() -> Self {
        Self {
            anchor_paragraph_id: NodeId(0),
            label_kind: CaptionLabelKind::Figure,
            custom_label: String::new(),
            caption_text: String::new(),
            position_above: false,
            include_chapter_number: false,
            next_seq_by_label: BTreeMap::new(),
            validation_error: None,
        }
    }
}

impl CaptionDialogState {
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let anchor_paragraph_id = session.ordered_selection().start.paragraph_id;
        let mut counts: BTreeMap<String, u32> = BTreeMap::new();
        if let Ok(layout) = session.ensure_print_layout_arc() {
            for cap in layout.caption_entries.iter() {
                let entry = counts.entry(cap.label.to_ascii_lowercase()).or_insert(0);
                *entry = (*entry).max(cap.seq_value);
            }
        }
        Self {
            anchor_paragraph_id,
            next_seq_by_label: counts,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn effective_label(&self) -> String {
        match self.label_kind {
            CaptionLabelKind::Figure => "Figure".to_owned(),
            CaptionLabelKind::Table => "Table".to_owned(),
            CaptionLabelKind::Equation => "Equation".to_owned(),
            CaptionLabelKind::Custom => self.custom_label.trim().to_owned(),
        }
    }

    #[must_use]
    pub fn preview_text(&self) -> String {
        let lbl = self.effective_label();
        if lbl.is_empty() {
            return String::new();
        }
        let next_seq = self
            .next_seq_by_label
            .get(&lbl.to_ascii_lowercase())
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        let num_part = if self.include_chapter_number {
            format!("1-{next_seq}")
        } else {
            next_seq.to_string()
        };
        let body = self.caption_text.trim();
        if body.is_empty() {
            format!("{lbl} {num_part}")
        } else {
            format!("{lbl} {num_part}: {body}")
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let label = self.effective_label();
        if label.is_empty() || label.contains('"') || label.contains('\\') {
            return Err(cat.translate("dialogs.caption.invalidLabel"));
        }
        let mut params = json!({
            "label": label,
            "text": self.caption_text.trim(),
            "separator": ": ",
            "position": if self.position_above { "above" } else { "below" },
            "includeChapterNumber": self.include_chapter_number,
        });
        if self.anchor_paragraph_id.0 != 0 {
            params["anchorParagraphId"] = json!(self.anchor_paragraph_id.0);
        }
        Ok(cmd_req("insert.caption", params))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableOfFiguresDialogState {
    pub available_labels: Vec<String>,
    pub selected_label: String,
    pub include_label_and_number: bool,
    pub hyperlink: bool,
    pub validation_error: Option<String>,
}

impl Default for TableOfFiguresDialogState {
    fn default() -> Self {
        Self {
            available_labels: vec![
                "Equation".to_owned(),
                "Figure".to_owned(),
                "Table".to_owned(),
            ],
            selected_label: "Figure".to_owned(),
            include_label_and_number: true,
            hyperlink: true,
            validation_error: None,
        }
    }
}

impl TableOfFiguresDialogState {
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let mut labels = BTreeSet::from([
            "Equation".to_owned(),
            "Figure".to_owned(),
            "Table".to_owned(),
        ]);
        if let Ok(layout) = session.ensure_print_layout_arc() {
            for cap in layout.caption_entries.iter() {
                labels.insert(cap.label.clone());
            }
        }
        let available_labels: Vec<String> = labels.into_iter().collect();
        Self {
            available_labels,
            ..Self::default()
        }
    }

    pub fn to_command(&self) -> Result<CommandRequest, String> {
        Ok(cmd_req(
            "insert.tableOfFigures",
            json!({
                "label": self.selected_label,
                "includeLabelAndNumber": self.include_label_and_number,
                "hyperlink": self.hyperlink,
            }),
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossRefTargetItem {
    pub paragraph_id: Option<u64>,
    pub note_id: Option<i64>,
    pub bookmark: Option<String>,
    pub display: String,
    pub page_number: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossReferenceDialogState {
    pub target_kind: String,
    pub insert_as: String,
    pub hyperlink: bool,
    pub targets: Vec<CrossRefTargetItem>,
    pub selected_index: Option<usize>,
    pub validation_error: Option<String>,
}

impl Default for CrossReferenceDialogState {
    fn default() -> Self {
        Self {
            target_kind: "heading".to_owned(),
            insert_as: "text".to_owned(),
            hyperlink: true,
            targets: Vec::new(),
            selected_index: None,
            validation_error: None,
        }
    }
}

impl CrossReferenceDialogState {
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let mut st = Self::default();
        st.refresh_targets(session);
        if st.targets.is_empty() {
            st.target_kind = "caption".to_owned();
            st.refresh_targets(session);
            if st.targets.is_empty() {
                st.target_kind = "heading".to_owned();
            }
        }
        st
    }

    pub fn set_target_kind(&mut self, kind: &str, session: &mut EditorSession) {
        self.target_kind = kind.to_owned();
        let valid = self.valid_insert_as_options();
        if !valid.iter().any(|(id, _)| *id == self.insert_as) {
            self.insert_as = valid
                .first()
                .map_or_else(|| "text".to_owned(), |(id, _)| (*id).to_owned());
        }
        self.refresh_targets(session);
    }

    pub fn refresh_targets(&mut self, session: &mut EditorSession) {
        self.targets.clear();
        self.selected_index = None;
        let Ok(out) = session.execute_command(cmd_req(
            "doc.crossReferenceTargets",
            json!({ "targetKind": self.target_kind }),
        )) else {
            return;
        };
        if let Some(arr) = out.data["targets"].as_array() {
            for item in arr {
                self.targets.push(CrossRefTargetItem {
                    paragraph_id: item["paragraphId"].as_u64(),
                    note_id: item["noteId"].as_i64(),
                    bookmark: item["bookmark"].as_str().map(ToOwned::to_owned),
                    display: item["display"].as_str().unwrap_or("").to_owned(),
                    page_number: item["pageNumber"].as_str().map(ToOwned::to_owned),
                });
            }
        }
        if !self.targets.is_empty() {
            self.selected_index = Some(0);
        }
    }

    #[must_use]
    pub fn valid_insert_as_options(&self) -> &'static [(&'static str, &'static str)] {
        match self.target_kind.as_str() {
            "caption" => &[
                ("text", "dialogs.crossReference.text"),
                ("labelAndNumber", "dialogs.crossReference.labelAndNumber"),
                ("pageNumber", "dialogs.crossReference.pageNumber"),
                ("aboveBelow", "dialogs.crossReference.aboveBelow"),
            ],
            "footnote" | "endnote" => &[
                ("noteNumber", "dialogs.crossReference.noteNumber"),
                ("pageNumber", "dialogs.crossReference.pageNumber"),
                ("aboveBelow", "dialogs.crossReference.aboveBelow"),
            ],
            _ => &[
                ("text", "dialogs.crossReference.text"),
                ("pageNumber", "dialogs.crossReference.pageNumber"),
                ("aboveBelow", "dialogs.crossReference.aboveBelow"),
            ],
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let Some(target) = self.selected_index.and_then(|i| self.targets.get(i)) else {
            return Err(cat.translate("dialogs.crossReference.noTarget"));
        };
        let mut params = json!({
            "targetKind": self.target_kind,
            "insertAs": self.insert_as,
            "hyperlink": self.hyperlink,
        });
        if let Some(pid) = target.paragraph_id {
            params["paragraphId"] = json!(pid);
        }
        if let Some(ref bm) = target.bookmark {
            params["bookmark"] = json!(bm);
        }
        if let Some(nid) = target.note_id {
            params["noteId"] = json!(nid);
        }
        Ok(cmd_req("insert.crossReference", params))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IndexEntryOptionMode {
    #[default]
    CurrentPage,
    CrossReference,
    BookmarkRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkIndexEntryDialogState {
    pub main_entry: String,
    pub sub_entry: String,
    pub option_mode: IndexEntryOptionMode,
    pub cross_ref_text: String,
    pub available_bookmarks: Vec<String>,
    pub selected_bookmark: Option<String>,
    pub bold_page: bool,
    pub italic_page: bool,
    pub validation_error: Option<String>,
}

impl Default for MarkIndexEntryDialogState {
    fn default() -> Self {
        Self {
            main_entry: String::new(),
            sub_entry: String::new(),
            option_mode: IndexEntryOptionMode::CurrentPage,
            cross_ref_text: "See ".to_owned(),
            available_bookmarks: Vec::new(),
            selected_bookmark: None,
            bold_page: false,
            italic_page: false,
            validation_error: None,
        }
    }
}

impl MarkIndexEntryDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let main_entry = selected_paragraph_snippet(session).trim().to_owned();
        let available_bookmarks = collect_document_bookmarks(session);
        let selected_bookmark = available_bookmarks.first().cloned();
        Self {
            main_entry,
            available_bookmarks,
            selected_bookmark,
            ..Self::default()
        }
    }

    pub fn to_command(&self, mark_all: bool, cat: &Catalog) -> Result<CommandRequest, String> {
        let main = self.main_entry.trim();
        if main.is_empty() {
            return Err(cat.translate("dialogs.markIndexEntry.invalidMain"));
        }
        let mut params = json!({
            "mainEntry": main,
            "bold": self.bold_page,
            "italic": self.italic_page,
            "markAll": mark_all,
        });
        let sub = self.sub_entry.trim();
        if !sub.is_empty() {
            params["subEntry"] = json!(sub);
        }
        match self.option_mode {
            IndexEntryOptionMode::CurrentPage => {}
            IndexEntryOptionMode::CrossReference => {
                let cr = self.cross_ref_text.trim();
                if cr.is_empty() || cr.eq_ignore_ascii_case("see") {
                    return Err(cat.translate("dialogs.markIndexEntry.invalidCrossRef"));
                }
                params["crossRef"] = json!(cr);
            }
            IndexEntryOptionMode::BookmarkRange => {
                let Some(ref bm) = self.selected_bookmark else {
                    return Err(cat.translate("dialogs.markIndexEntry.invalidBookmark"));
                };
                if bm.trim().is_empty() {
                    return Err(cat.translate("dialogs.markIndexEntry.invalidBookmark"));
                }
                params["rangeBookmark"] = json!(bm.trim());
            }
        }
        Ok(cmd_req("insert.markIndexEntry", params))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkTocEntryDialogState {
    pub entry_text: String,
    pub identifier: String,
    pub level: u8,
    pub validation_error: Option<String>,
}

impl Default for MarkTocEntryDialogState {
    fn default() -> Self {
        Self {
            entry_text: String::new(),
            identifier: "C".to_owned(),
            level: 1,
            validation_error: None,
        }
    }
}

impl MarkTocEntryDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let entry_text = selected_paragraph_snippet(session).trim().to_owned();
        Self {
            entry_text,
            ..Self::default()
        }
    }

    pub fn set_level(&mut self, level: u8) {
        self.level = level.clamp(1, 9);
        self.validation_error = None;
    }

    pub fn step_level(&mut self, up: bool) {
        self.level = if up {
            self.level.saturating_add(1).min(9)
        } else {
            self.level.saturating_sub(1).max(1)
        };
        self.validation_error = None;
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let text = self.entry_text.trim();
        if text.is_empty() {
            return Err(cat.translate("dialogs.markTocEntry.invalidEntry"));
        }
        let ident = self.identifier.trim();
        if ident.len() != 1 || !ident.chars().all(|c| c.is_ascii_alphabetic()) {
            return Err(cat.translate("dialogs.markTocEntry.invalidIdentifier"));
        }
        let level = self.level.clamp(1, 9);
        Ok(cmd_req(
            "insert.markTcEntry",
            json!({
                "text": text,
                "level": level,
                "identifier": ident.to_ascii_uppercase(),
            }),
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertIndexPreviewRow {
    pub text: String,
    pub style_id: String,
    pub is_heading: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertIndexDialogState {
    pub columns_text: String,
    pub run_in: bool,
    pub heading_letter: bool,
    pub entries_snapshot: Vec<CollectedIndexEntry>,
    pub bookmarks_snapshot: BTreeMap<String, BookmarkPageLocation>,
    pub preview_rows: Vec<InsertIndexPreviewRow>,
    pub validation_error: Option<String>,
}

impl Default for InsertIndexDialogState {
    fn default() -> Self {
        let mut st = Self {
            columns_text: "2".to_owned(),
            run_in: false,
            heading_letter: true,
            entries_snapshot: Vec::new(),
            bookmarks_snapshot: BTreeMap::new(),
            preview_rows: Vec::new(),
            validation_error: None,
        };
        st.recompute_preview();
        st
    }
}

fn sample_index_preview_entries() -> Vec<CollectedIndexEntry> {
    let mk = |text: &str, main: &str, sub: Option<&str>, page: usize| CollectedIndexEntry {
        text: text.to_owned(),
        main_entry: main.to_owned(),
        sub_entry: sub.map(ToOwned::to_owned),
        sub_sub_entry: None,
        cross_ref_text: None,
        range_bookmark: None,
        bold_page: false,
        italic_page: false,
        entry_type: None,
        page_index: page.saturating_sub(1),
        page_number: page.to_string(),
        paragraph_id: NodeId(0),
    };
    vec![
        mk("Alpha", "Alpha", None, 1),
        mk("Alpha:Syntax", "Alpha", Some("Syntax"), 2),
        mk("Compiler", "Compiler", None, 3),
        mk("Compiler", "Compiler", None, 4),
        mk("Compiler", "Compiler", None, 5),
    ]
}

impl InsertIndexDialogState {
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let mut st = Self::default();
        st.refresh_from_session(session);
        st
    }

    pub fn refresh_from_session(&mut self, session: &mut EditorSession) {
        if let Ok(layout) = session.ensure_print_layout_arc() {
            self.entries_snapshot = layout.index_entries.to_vec();
            self.bookmarks_snapshot = layout.bookmarks.clone();
        }
        self.validation_error = None;
        self.recompute_preview();
    }

    #[must_use]
    pub fn columns_clamped(&self) -> u8 {
        self.columns_text
            .trim()
            .parse::<u8>()
            .map_or(2, |n| n.clamp(1, 4))
    }

    pub fn recompute_preview(&mut self) {
        let spec = IndexSpec {
            columns: self.columns_clamped(),
            heading_template: self.heading_letter.then(|| "A".to_owned()),
            separator: ", ".to_owned(),
            run_in: self.run_in,
            entry_type: None,
        };
        let samples = sample_index_preview_entries();
        let src: &[CollectedIndexEntry] = if self.entries_snapshot.is_empty() {
            &samples
        } else {
            &self.entries_snapshot
        };
        let groups = build_alphabetical_index_entries(src, &spec, &self.bookmarks_snapshot);
        self.preview_rows = format_index_paragraphs(&groups, &spec)
            .into_iter()
            .take(10)
            .map(|p| InsertIndexPreviewRow {
                text: p.text,
                style_id: p.style_id,
                is_heading: p.is_heading,
            })
            .collect();
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let cols_usize = parse_bounded_usize(&self.columns_text, 1, 4, cat)?;
        let cols =
            u8::try_from(cols_usize).map_err(|_| cat.translate("dialogs.insertIndex.columns"))?;
        Ok(cmd_req(
            "insert.index",
            json!({
                "columns": cols,
                "headingLetter": self.heading_letter,
                "runIn": self.run_in,
            }),
        ))
    }
}

pub(crate) const ALL_CITATION_STYLES: [CitationStyle; 6] = [
    CitationStyle::Apa,
    CitationStyle::Mla,
    CitationStyle::Chicago,
    CitationStyle::Ieee,
    CitationStyle::Harvard,
    CitationStyle::Iso690,
];

fn is_bib_lifecycle_protected(pkg: &OoxmlPackage) -> bool {
    if read_tracking_settings(pkg).track_revisions {
        return true;
    }
    let prot = read_document_protection(pkg);
    prot.enforced && prot.edit != DocumentProtectionEdit::None
}

pub(crate) fn bib_source_type_label(ty: BibSourceType, cat: &Catalog) -> String {
    let key = match ty {
        BibSourceType::Book => Some("dialogs.manageSources.typeBook"),
        BibSourceType::JournalArticle => Some("dialogs.manageSources.typeJournal"),
        BibSourceType::ConferenceProceedings => Some("dialogs.manageSources.typeConference"),
        BibSourceType::Report => Some("dialogs.manageSources.typeReport"),
        BibSourceType::InternetSite => Some("dialogs.manageSources.typeWebsite"),
        BibSourceType::BookSection => Some("dialogs.manageSources.typeBookSection"),
        BibSourceType::ArticleInAPeriodical => Some("dialogs.manageSources.typePeriodical"),
        BibSourceType::Misc => Some("dialogs.manageSources.typeMisc"),
        BibSourceType::SoundRecording => return "Sound Recording".to_owned(),
        BibSourceType::Performance => return "Performance".to_owned(),
        BibSourceType::Art => return "Art".to_owned(),
        BibSourceType::DocumentFromInternetSite => return "Document from Web Site".to_owned(),
        BibSourceType::Film => return "Film".to_owned(),
        BibSourceType::Interview => return "Interview".to_owned(),
        BibSourceType::Patent => return "Patent".to_owned(),
        BibSourceType::ElectronicSource => return "Electronic Source".to_owned(),
        BibSourceType::Case => return "Case".to_owned(),
    };
    key.map_or_else(String::new, |k| cat.translate(k))
}

fn source_matches_query(src: &BibSource, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    if src.tag.to_ascii_lowercase().contains(query_lower)
        || src.title.to_lowercase().contains(query_lower)
        || src.year.to_ascii_lowercase().contains(query_lower)
        || src.journal_name.to_lowercase().contains(query_lower)
        || src.publisher.to_lowercase().contains(query_lower)
    {
        return true;
    }
    src.authors.iter().any(|a| {
        a.first.to_lowercase().contains(query_lower)
            || a.middle.to_lowercase().contains(query_lower)
            || a.last.to_lowercase().contains(query_lower)
            || a.corporate
                .as_deref()
                .is_some_and(|c| c.to_lowercase().contains(query_lower))
    })
}

fn format_source_summary(src: &BibSource) -> String {
    let author = src
        .authors
        .first()
        .map(|a| {
            a.corporate
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map_or_else(
                    || {
                        let last = a.last.trim();
                        if last.is_empty() {
                            a.first.trim().to_owned()
                        } else {
                            last.to_owned()
                        }
                    },
                    ToOwned::to_owned,
                )
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Anon".to_owned());
    let year = if src.year.trim().is_empty() {
        "n.d."
    } else {
        src.year.trim()
    };
    let title = if src.title.trim().is_empty() {
        src.tag.as_str()
    } else {
        src.title.trim()
    };
    format!("[{}] {author} ({year}) — {title}", src.tag)
}

#[derive(Debug, Clone, Default)]
pub struct ManageSourcesDialogState {
    pub sources: Vec<BibSource>,
    pub selected_style: CitationStyle,
    pub search_query: String,
    pub selected_tag: Option<String>,
    pub source_type: BibSourceType,
    pub tag: String,
    pub title: String,
    pub author_first: String,
    pub author_middle: String,
    pub author_last: String,
    pub corporate_author: String,
    pub trailing_authors: Vec<BibAuthor>,
    pub year: String,
    pub publisher: String,
    pub city: String,
    pub journal_name: String,
    pub volume: String,
    pub issue: String,
    pub pages: String,
    pub url: String,
    pub doi: String,
    pub access_date: String,
    pub read_only: bool,
    pub validation_error: Option<String>,
}

impl ManageSourcesDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self::default();
        st.refresh_from_session(session, None);
        st
    }

    pub fn refresh_from_session(&mut self, session: &EditorSession, prefer_tag: Option<&str>) {
        let bib = read_bibliography_from_package(session.package());
        self.selected_style = bib.selected_style;
        self.sources = bib.sources.into_values().collect();
        self.read_only = is_bib_lifecycle_protected(session.package());
        self.validation_error = None;

        let target = prefer_tag
            .and_then(|t| self.sources.iter().find(|s| s.tag == t).cloned())
            .or_else(|| {
                self.selected_tag
                    .as_deref()
                    .and_then(|t| self.sources.iter().find(|s| s.tag == t).cloned())
            })
            .or_else(|| self.sources.first().cloned());

        if let Some(src) = target {
            self.load_from_source(&src);
        } else {
            self.clear_form_for_new();
        }
    }

    pub fn load_from_source(&mut self, src: &BibSource) {
        self.selected_tag = Some(src.tag.clone());
        self.source_type = src.source_type;
        self.tag = src.tag.clone();
        self.title = src.title.clone();
        if let Some(first) = src.authors.first() {
            self.author_first = first.first.clone();
            self.author_middle = first.middle.clone();
            self.author_last = first.last.clone();
            self.corporate_author = first.corporate.clone().unwrap_or_default();
            self.trailing_authors = src.authors[1..].to_vec();
        } else {
            self.author_first.clear();
            self.author_middle.clear();
            self.author_last.clear();
            self.corporate_author.clear();
            self.trailing_authors.clear();
        }
        self.year = src.year.clone();
        self.publisher = src.publisher.clone();
        self.city = src.city.clone();
        self.journal_name = src.journal_name.clone();
        self.volume = src.volume.clone();
        self.issue = src.issue.clone();
        self.pages = src.pages.clone();
        self.url = src.url.clone();
        self.doi = src.doi.clone();
        self.access_date = src.access_date.clone();
        self.validation_error = None;
    }

    pub fn clear_form_for_new(&mut self) {
        self.selected_tag = None;
        self.source_type = BibSourceType::Book;
        self.tag.clear();
        self.title.clear();
        self.author_first.clear();
        self.author_middle.clear();
        self.author_last.clear();
        self.corporate_author.clear();
        self.trailing_authors.clear();
        self.year.clear();
        self.publisher.clear();
        self.city.clear();
        self.journal_name.clear();
        self.volume.clear();
        self.issue.clear();
        self.pages.clear();
        self.url.clear();
        self.doi.clear();
        self.access_date.clear();
        self.validation_error = None;
    }

    #[must_use]
    pub fn filtered_sources(&self) -> Vec<&BibSource> {
        let q = self.search_query.trim().to_lowercase();
        self.sources
            .iter()
            .filter(|src| source_matches_query(src, &q))
            .collect()
    }

    fn assemble_source(&self, fallback_tag: Option<&str>) -> BibSource {
        let first = self.author_first.trim().to_owned();
        let middle = self.author_middle.trim().to_owned();
        let last = self.author_last.trim().to_owned();
        let corp = self.corporate_author.trim();
        let corporate = (!corp.is_empty()).then(|| corp.to_owned());
        let mut authors =
            if first.is_empty() && middle.is_empty() && last.is_empty() && corporate.is_none() {
                Vec::new()
            } else {
                vec![BibAuthor {
                    first,
                    middle,
                    last,
                    corporate,
                }]
            };
        authors.extend(self.trailing_authors.iter().cloned());
        let raw_tag = self.tag.trim();
        let tag = if raw_tag.is_empty() {
            fallback_tag.unwrap_or("").to_owned()
        } else {
            raw_tag.to_owned()
        };
        BibSource {
            tag,
            source_type: self.source_type,
            title: self.title.trim().to_owned(),
            authors,
            year: self.year.trim().to_owned(),
            publisher: self.publisher.trim().to_owned(),
            city: self.city.trim().to_owned(),
            journal_name: self.journal_name.trim().to_owned(),
            volume: self.volume.trim().to_owned(),
            issue: self.issue.trim().to_owned(),
            pages: self.pages.trim().to_owned(),
            url: self.url.trim().to_owned(),
            doi: self.doi.trim().to_owned(),
            access_date: self.access_date.trim().to_owned(),
        }
    }

    #[must_use]
    pub fn live_previews(&self) -> (String, String) {
        let src = self.assemble_source(Some("Preview"));
        let ieee_idx = (self.selected_style == CitationStyle::Ieee).then_some(1);
        (
            format_inline_citation(
                &src,
                self.selected_style,
                ieee_idx,
                None,
                false,
                false,
                false,
            ),
            format_bibliography_entry(&src, self.selected_style, ieee_idx),
        )
    }

    pub fn upsert_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let src = self.assemble_source(None);
        if let Err(err) = src.validate() {
            let msg = err.to_string();
            if src.tag.is_empty() || msg.contains("tag") {
                return Err(cat.translate("dialogs.manageSources.invalidTag"));
            }
            return Err(msg);
        }
        let authors_json: Vec<Value> = src
            .authors
            .iter()
            .map(|a| {
                json!({
                    "first": a.first,
                    "middle": a.middle,
                    "last": a.last,
                    "corporate": a.corporate,
                })
            })
            .collect();
        Ok(cmd_req(
            "bibliography.upsertSource",
            json!({
                "tag": src.tag,
                "sourceType": src.source_type.as_ooxml_str(),
                "title": src.title,
                "authors": authors_json,
                "year": src.year,
                "publisher": src.publisher,
                "city": src.city,
                "journalName": src.journal_name,
                "volume": src.volume,
                "issue": src.issue,
                "pages": src.pages,
                "url": src.url,
                "doi": src.doi,
                "accessDate": src.access_date,
            }),
        ))
    }

    #[must_use]
    pub fn delete_selected_command(&self) -> Option<CommandRequest> {
        let tag = self
            .selected_tag
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        Some(cmd_req("bibliography.deleteSource", json!({ "tag": tag })))
    }

    #[must_use]
    pub fn set_style_command(style: CitationStyle) -> CommandRequest {
        cmd_req(
            "bibliography.setStyle",
            json!({ "style": style.as_id_str() }),
        )
    }
}

pub(crate) fn apply_manage_sources_input(
    st: &mut ManageSourcesDialogState,
    key: &str,
    val: String,
) {
    match key {
        "bib.search" => st.search_query = val,
        "bib.tag" => st.tag = val,
        "bib.title" => st.title = val,
        "bib.first" => st.author_first = val,
        "bib.middle" => st.author_middle = val,
        "bib.last" => st.author_last = val,
        "bib.corporate" => st.corporate_author = val,
        "bib.year" => st.year = val,
        "bib.publisher" => st.publisher = val,
        "bib.city" => st.city = val,
        "bib.journal" => st.journal_name = val,
        "bib.volume" => st.volume = val,
        "bib.issue" => st.issue = val,
        "bib.pages" => st.pages = val,
        "bib.url" => st.url = val,
        "bib.doi" => st.doi = val,
        "bib.access_date" => st.access_date = val,
        _ => return,
    }
    st.validation_error = None;
}

#[derive(Debug, Clone, Default)]
pub struct InsertCitationDialogState {
    pub sources: Vec<BibSource>,
    pub selected_style: CitationStyle,
    pub cited_tags: Vec<String>,
    pub search_query: String,
    pub selected_tag: Option<String>,
    pub pages: String,
    pub suppress_author: bool,
    pub suppress_year: bool,
    pub suppress_title: bool,
    pub validation_error: Option<String>,
}

impl InsertCitationDialogState {
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let bib = read_bibliography_from_package(session.package());
        let cited_tags = session
            .ensure_print_layout_arc()
            .map(|layout| layout.cited_tags.to_vec())
            .unwrap_or_default();
        let sources: Vec<BibSource> = bib.sources.into_values().collect();
        let selected_tag = sources.first().map(|s| s.tag.clone());
        Self {
            sources,
            selected_style: bib.selected_style,
            cited_tags,
            search_query: String::new(),
            selected_tag,
            pages: String::new(),
            suppress_author: false,
            suppress_year: false,
            suppress_title: false,
            validation_error: None,
        }
    }

    #[must_use]
    pub fn filtered_sources(&self) -> Vec<&BibSource> {
        let q = self.search_query.trim().to_lowercase();
        self.sources
            .iter()
            .filter(|src| source_matches_query(src, &q))
            .collect()
    }

    fn preview_ieee_index(&self, tag: &str) -> Option<usize> {
        if self.selected_style != CitationStyle::Ieee {
            return None;
        }
        let mut count = 0usize;
        for cited in self
            .cited_tags
            .iter()
            .filter(|t| self.sources.iter().any(|s| s.tag == t.as_str()))
        {
            if cited == tag {
                return Some(count + 1);
            }
            count += 1;
        }
        Some(count + 1)
    }

    #[must_use]
    pub fn live_preview(&self) -> String {
        let Some(tag) = self.selected_tag.as_deref() else {
            return String::new();
        };
        let Some(src) = self.sources.iter().find(|s| s.tag == tag) else {
            return String::new();
        };
        let pages = self.pages.trim();
        let pages_opt = (!pages.is_empty()).then_some(pages);
        format_inline_citation(
            src,
            self.selected_style,
            self.preview_ieee_index(tag),
            pages_opt,
            self.suppress_author,
            self.suppress_year,
            self.suppress_title,
        )
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let Some(tag) = self
            .selected_tag
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err(cat.translate("dialogs.insertCitation.noSelection"));
        };
        let mut payload = json!({
            "tag": tag,
            "suppressAuthor": self.suppress_author,
            "suppressYear": self.suppress_year,
            "suppressTitle": self.suppress_title,
        });
        let pages = self.pages.trim();
        if !pages.is_empty()
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("pages".to_owned(), Value::String(pages.to_owned()));
        }
        Ok(cmd_req("bibliography.insertCitation", payload))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MasterSubdocEntryMeta {
    pub locked: bool,
    pub os_read_only: bool,
    pub dirty: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MasterDocumentDialogState {
    pub subdocs: Vec<MasterSubDocEntry>,
    pub row_meta: BTreeMap<String, MasterSubdocEntryMeta>,
    pub expanded: bool,
    pub selected_rel_id: Option<String>,
    pub selected_rel_ids: BTreeSet<String>,
    pub insert_after_block_id: Option<NodeId>,
    pub insert_section_breaks: bool,
    pub has_saved_master_path: bool,
    pub read_only: bool,
    pub can_create_from_selection: bool,
    pub can_split_at_selection: bool,
    pub active_selection_rel_id: Option<String>,
    pub status_summary: Option<String>,
    pub validation_error: Option<String>,
}

fn find_direct_body_block_for_node(pkg: &OoxmlPackage, target_id: NodeId) -> Option<NodeId> {
    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))?;
    for child in &body.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("sectPr") {
            break;
        }
        if ce.id == target_id || element_subtree_contains_node(ce, target_id, 0) {
            return Some(ce.id);
        }
    }
    None
}

fn element_subtree_contains_node(elem: &OoxmlElement, target: NodeId, depth: usize) -> bool {
    if elem.id == target {
        return true;
    }
    if depth >= 32 {
        return false;
    }
    for child in &elem.children {
        match child {
            OoxmlNode::Element(ce) if element_subtree_contains_node(ce, target, depth + 1) => {
                return true;
            }
            OoxmlNode::Text(t) if t.id == target => return true,
            _ => {}
        }
    }
    false
}

fn strip_win_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

fn canonical_or_normalized(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return strip_win_verbatim_prefix(&canon);
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
        && let Some(name) = path.file_name()
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return strip_win_verbatim_prefix(&canon_parent).join(name);
    }
    strip_win_verbatim_prefix(path)
}

fn compute_relative_subdoc_path(base_dir: &Path, target: &Path) -> Option<String> {
    use std::path::Component;
    let base_comps: Vec<Component<'_>> = base_dir.components().collect();
    let target_comps: Vec<Component<'_>> = target.components().collect();
    let mut common = 0usize;
    while common < base_comps.len()
        && common < target_comps.len()
        && base_comps[common] == target_comps[common]
    {
        common += 1;
    }
    let has_shared_normal = base_comps[..common]
        .iter()
        .any(|c| matches!(c, Component::Normal(_)));
    if !has_shared_normal {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    for comp in &base_comps[common..] {
        if matches!(comp, Component::Normal(_)) {
            parts.push("..".to_owned());
        }
    }
    for comp in &target_comps[common..] {
        if let Component::Normal(seg) = comp {
            parts.push(seg.to_string_lossy().into_owned());
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

impl MasterDocumentDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self {
            insert_section_breaks: true,
            ..Self::default()
        };
        st.capture_insert_anchor_from_session(session);
        st.refresh_from_session(session, None);
        st
    }

    pub fn capture_insert_anchor_from_session(&mut self, session: &EditorSession) {
        self.insert_after_block_id = if matches!(session.selection().story(), StoryScope::Body) {
            let pid = session.ordered_selection().start.paragraph_id;
            find_direct_body_block_for_node(session.package(), pid)
        } else {
            None
        };
    }

    pub fn refresh_from_session(&mut self, session: &EditorSession, prefer_rel_id: Option<&str>) {
        self.expanded = session.is_master_expanded();
        self.has_saved_master_path = session.lifecycle().source_path.is_some();
        self.read_only = is_bib_lifecycle_protected(session.package());
        self.validation_error = None;
        self.row_meta.clear();

        if self.expanded {
            let state = session.master_expansion_state();
            self.subdocs = state
                .entries
                .iter()
                .enumerate()
                .map(|(order, entry)| {
                    self.row_meta.insert(
                        entry.rel_id.clone(),
                        MasterSubdocEntryMeta {
                            locked: entry.locked,
                            os_read_only: entry.os_read_only,
                            dirty: entry.dirty,
                        },
                    );
                    MasterSubDocEntry {
                        rel_id: entry.rel_id.clone(),
                        target_path: entry.target_path.clone(),
                        node_id: entry.owned_block_ids.first().copied().unwrap_or(NodeId(0)),
                        order,
                    }
                })
                .collect();
        } else {
            self.subdocs = list_master_subdocs(session.package());
            let master_source = session.lifecycle().source_path.as_deref();
            for entry in &self.subdocs {
                let locked = session.subdoc_lock_state(&entry.rel_id);
                let os_read_only =
                    crate::native_io::resolve_master_subdoc_target(master_source, &entry.target_path)
                        .ok()
                        .and_then(|p| std::fs::metadata(&p).ok())
                        .is_some_and(|m| m.permissions().readonly());
                self.row_meta.insert(
                    entry.rel_id.clone(),
                    MasterSubdocEntryMeta {
                        locked,
                        os_read_only,
                        dirty: false,
                    },
                );
            }
        }

        self.active_selection_rel_id =
            if self.expanded && matches!(session.selection().story(), StoryScope::Body) {
                let pid = session.ordered_selection().start.paragraph_id;
                session
                    .owning_subdoc_for_node(pid)
                    .map(|e| e.rel_id.clone())
            } else {
                None
            };

        self.can_create_from_selection = !self.read_only
            && matches!(session.selection().story(), StoryScope::Body)
            && rocx_commands::slot_state(session, "master.createSubDocument").enabled
            && self.active_selection_rel_id.is_none();
        self.can_split_at_selection =
            !self.read_only && rocx_commands::slot_state(session, "master.splitSubDocument").enabled;

        let live_rids: BTreeSet<&str> = self.subdocs.iter().map(|e| e.rel_id.as_str()).collect();
        self.selected_rel_ids
            .retain(|rid| live_rids.contains(rid.as_str()));

        self.selected_rel_id = prefer_rel_id
            .and_then(|rid| {
                self.subdocs
                    .iter()
                    .find(|e| e.rel_id == rid)
                    .map(|e| e.rel_id.clone())
            })
            .or_else(|| {
                self.selected_rel_id.as_deref().and_then(|rid| {
                    self.subdocs
                        .iter()
                        .find(|e| e.rel_id == rid)
                        .map(|e| e.rel_id.clone())
                })
            })
            .or_else(|| self.active_selection_rel_id.clone())
            .or_else(|| self.subdocs.first().map(|e| e.rel_id.clone()));

        if self.selected_rel_ids.is_empty()
            && let Some(ref rid) = self.selected_rel_id
        {
            self.selected_rel_ids.insert(rid.clone());
        }
    }

    pub fn select_row(&mut self, rel_id: &str, multi: bool, shift: bool) {
        if !self.subdocs.iter().any(|e| e.rel_id == rel_id) {
            return;
        }
        if shift {
            let target_idx = self.subdocs.iter().position(|e| e.rel_id == rel_id);
            let anchor_idx = self
                .selected_rel_id
                .as_deref()
                .and_then(|rid| self.subdocs.iter().position(|e| e.rel_id == rid))
                .or(target_idx);
            if let (Some(a), Some(b)) = (anchor_idx, target_idx) {
                if !multi {
                    self.selected_rel_ids.clear();
                }
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                for entry in &self.subdocs[lo..=hi] {
                    self.selected_rel_ids.insert(entry.rel_id.clone());
                }
            }
            self.selected_rel_id = Some(rel_id.to_owned());
            return;
        }
        if multi {
            if !self.selected_rel_ids.insert(rel_id.to_owned()) {
                self.selected_rel_ids.remove(rel_id);
            }
            self.selected_rel_id = if self.selected_rel_ids.contains(rel_id) {
                Some(rel_id.to_owned())
            } else {
                self.selected_rel_ids.iter().next().cloned()
            };
            return;
        }
        self.selected_rel_ids.clear();
        self.selected_rel_ids.insert(rel_id.to_owned());
        self.selected_rel_id = Some(rel_id.to_owned());
    }

    #[must_use]
    pub fn entry_meta(&self, rel_id: &str) -> MasterSubdocEntryMeta {
        self.row_meta.get(rel_id).copied().unwrap_or_default()
    }

    #[must_use]
    pub fn is_selected_locked(&self) -> bool {
        self.selected_rel_id
            .as_deref()
            .is_some_and(|rid| self.entry_meta(rid).locked)
    }

    #[must_use]
    pub fn selected_index(&self) -> Option<usize> {
        let rid = self.selected_rel_id.as_deref()?;
        self.subdocs.iter().position(|e| e.rel_id == rid)
    }

    #[must_use]
    pub fn can_move_up(&self) -> bool {
        !self.read_only && !self.expanded && self.selected_index().is_some_and(|i| i > 0)
    }

    #[must_use]
    pub fn can_move_down(&self) -> bool {
        !self.read_only
            && !self.expanded
            && self
                .selected_index()
                .is_some_and(|i| i + 1 < self.subdocs.len())
    }

    #[must_use]
    pub fn selected_merge_rel_ids(&self) -> Option<Vec<String>> {
        if self.read_only {
            return None;
        }
        let mut indices = Vec::new();
        for (idx, entry) in self.subdocs.iter().enumerate() {
            if self.selected_rel_ids.contains(&entry.rel_id) {
                let meta = self.entry_meta(&entry.rel_id);
                if meta.locked || meta.os_read_only {
                    return None;
                }
                indices.push(idx);
            }
        }
        if indices.len() < 2 {
            return None;
        }
        if !indices.windows(2).all(|w| w[0] + 1 == w[1]) {
            return None;
        }
        Some(
            indices
                .into_iter()
                .map(|i| self.subdocs[i].rel_id.clone())
                .collect(),
        )
    }

    #[must_use]
    pub fn can_merge(&self) -> bool {
        self.selected_merge_rel_ids().is_some()
    }

    #[must_use]
    pub fn reorder_step_command(&self, delta: isize) -> Option<(CommandRequest, String)> {
        if self.expanded {
            return None;
        }
        let idx = self.selected_index()?;
        let next_idx = idx.checked_add_signed(delta)?;
        if next_idx >= self.subdocs.len() || idx == next_idx {
            return None;
        }
        let mut rel_ids: Vec<String> = self.subdocs.iter().map(|e| e.rel_id.clone()).collect();
        let moved = rel_ids[idx].clone();
        rel_ids.swap(idx, next_idx);
        Some((
            cmd_req("master.reorderSubDocuments", json!({ "relIds": rel_ids })),
            moved,
        ))
    }

    #[must_use]
    pub fn remove_link_command(&self) -> Option<CommandRequest> {
        if self.expanded {
            return None;
        }
        let rel_id = self.selected_rel_id.as_deref()?;
        Some(cmd_req(
            "master.removeSubDocument",
            json!({ "relId": rel_id }),
        ))
    }

    #[must_use]
    pub fn unlink_inline_command(&self) -> Option<CommandRequest> {
        if self.expanded {
            return None;
        }
        let rel_id = self.selected_rel_id.as_deref()?;
        Some(cmd_req(
            "master.unlinkSubDocument",
            json!({
                "relId": rel_id,
                "insertSectionBreak": self.insert_section_breaks,
            }),
        ))
    }

    #[must_use]
    pub fn expand_all_command(&self) -> CommandRequest {
        cmd_req(
            "master.expandSubDocuments",
            json!({ "insertChapterSectionBreaks": self.insert_section_breaks }),
        )
    }

    #[must_use]
    pub fn collapse_all_command(&self) -> CommandRequest {
        cmd_req(
            "master.collapseSubDocuments",
            json!({ "saveChanges": true }),
        )
    }

    #[must_use]
    pub fn toggle_lock_command(&self) -> Option<CommandRequest> {
        let rel_id = self.selected_rel_id.as_deref()?;
        let locked = self.entry_meta(rel_id).locked;
        Some(cmd_req(
            "master.setSubDocumentLock",
            json!({ "relId": rel_id, "locked": !locked }),
        ))
    }

    #[must_use]
    pub fn create_from_selection_command(&self) -> CommandRequest {
        cmd_req("master.createSubDocument", json!({}))
    }

    #[must_use]
    pub fn merge_selected_command(&self) -> Option<CommandRequest> {
        let rel_ids = self.selected_merge_rel_ids()?;
        Some(cmd_req(
            "master.mergeSubDocuments",
            json!({ "relIds": rel_ids }),
        ))
    }

    #[must_use]
    pub fn split_selected_command(&self) -> CommandRequest {
        cmd_req("master.splitSubDocument", json!({}))
    }

    #[must_use]
    pub fn compile_book_command(&self) -> CommandRequest {
        cmd_req(
            "master.compileBook",
            json!({
                "insertChapterSectionBreaks": self.insert_section_breaks,
            }),
        )
    }

    #[must_use]
    pub fn format_picked_chapter_target(session: &EditorSession, picked: &Path) -> String {
        if let Some(master_path) = session.lifecycle().source_path.as_deref()
            && let Some(master_dir) = master_path.parent().filter(|p| !p.as_os_str().is_empty())
        {
            let norm_dir = canonical_or_normalized(master_dir);
            let norm_picked = canonical_or_normalized(picked);
            if let Some(rel) = compute_relative_subdoc_path(&norm_dir, &norm_picked) {
                return rocx_store::encode_subdoc_target_uri(&rel);
            }
        }
        let abs = strip_win_verbatim_prefix(picked);
        rocx_store::encode_subdoc_target_uri(&abs.to_string_lossy())
    }
}

/// Input format selected inside [`EquationDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EquationInputMode {
    #[default]
    Latex,
    Linear,
}

/// Structure template palette categories (`9` categories).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EquationStructureCategory {
    #[default]
    Fractions,
    Scripts,
    Radicals,
    Integrals,
    LargeOperators,
    Brackets,
    Functions,
    Accents,
    MatricesCases,
}

/// Single graphical structure template item emitting clean LaTeX.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EquationTemplateItem {
    pub id_suffix: &'static str,
    pub display_label: &'static str,
    pub latex: &'static str,
}

impl EquationStructureCategory {
    pub const ALL: [Self; 9] = [
        Self::Fractions,
        Self::Scripts,
        Self::Radicals,
        Self::Integrals,
        Self::LargeOperators,
        Self::Brackets,
        Self::Functions,
        Self::Accents,
        Self::MatricesCases,
    ];

    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Fractions => "dialogs.equation.fractionsCat",
            Self::Scripts => "dialogs.equation.scriptsCat",
            Self::Radicals => "dialogs.equation.radicalsCat",
            Self::Integrals => "dialogs.equation.integralsCat",
            Self::LargeOperators => "dialogs.equation.largeOpsCat",
            Self::Brackets => "dialogs.equation.bracketsCat",
            Self::Functions => "dialogs.equation.functionsCat",
            Self::Accents => "dialogs.equation.accentCat",
            Self::MatricesCases => "dialogs.equation.matricesCat",
        }
    }

    #[must_use]
    pub const fn templates(self) -> &'static [EquationTemplateItem] {
        match self {
            Self::Fractions => &[
                EquationTemplateItem {
                    id_suffix: "frac",
                    display_label: "a/b",
                    latex: r"\frac{a}{b}",
                },
                EquationTemplateItem {
                    id_suffix: "dfrac",
                    display_label: "A/B",
                    latex: r"\dfrac{a}{b}",
                },
                EquationTemplateItem {
                    id_suffix: "tfrac",
                    display_label: "ᵃ⁄ᵦ",
                    latex: r"\tfrac{a}{b}",
                },
                EquationTemplateItem {
                    id_suffix: "binom",
                    display_label: "(n k)",
                    latex: r"\binom{n}{k}",
                },
                EquationTemplateItem {
                    id_suffix: "deriv",
                    display_label: "dy/dx",
                    latex: r"\frac{dy}{dx}",
                },
                EquationTemplateItem {
                    id_suffix: "pderiv",
                    display_label: "∂f/∂x",
                    latex: r"\frac{\partial f}{\partial x}",
                },
            ],
            Self::Scripts => &[
                EquationTemplateItem {
                    id_suffix: "sup",
                    display_label: "xⁿ",
                    latex: r"x^{n}",
                },
                EquationTemplateItem {
                    id_suffix: "sub",
                    display_label: "xᵢ",
                    latex: r"x_{i}",
                },
                EquationTemplateItem {
                    id_suffix: "subsup",
                    display_label: "xᵢⁿ",
                    latex: r"x_{i}^{2}",
                },
                EquationTemplateItem {
                    id_suffix: "prescript",
                    display_label: "ₐᵇX",
                    latex: r"{}_{a}^{b}X",
                },
                EquationTemplateItem {
                    id_suffix: "exp",
                    display_label: "eⁱπ",
                    latex: r"e^{i\pi}",
                },
                EquationTemplateItem {
                    id_suffix: "pow",
                    display_label: "(a+b)ⁿ",
                    latex: r"(a+b)^{n}",
                },
            ],
            Self::Radicals => &[
                EquationTemplateItem {
                    id_suffix: "sqrt",
                    display_label: "√x",
                    latex: r"\sqrt{x}",
                },
                EquationTemplateItem {
                    id_suffix: "nthroot",
                    display_label: "ⁿ√x",
                    latex: r"\sqrt[n]{x}",
                },
                EquationTemplateItem {
                    id_suffix: "cuberoot",
                    display_label: "³√x",
                    latex: r"\sqrt[3]{x}",
                },
                EquationTemplateItem {
                    id_suffix: "quad",
                    display_label: "−b±√Δ",
                    latex: r"\frac{-b \pm \sqrt{b^{2} - 4ac}}{2a}",
                },
                EquationTemplateItem {
                    id_suffix: "pyth",
                    display_label: "√(a²+b²)",
                    latex: r"\sqrt{a^{2} + b^{2}}",
                },
            ],
            Self::Integrals => &[
                EquationTemplateItem {
                    id_suffix: "int",
                    display_label: "∫ f(x)dx",
                    latex: r"\int f(x)\,dx",
                },
                EquationTemplateItem {
                    id_suffix: "defint",
                    display_label: "∫ₐᵇ f(x)dx",
                    latex: r"\int_{a}^{b} f(x)\,dx",
                },
                EquationTemplateItem {
                    id_suffix: "iint",
                    display_label: "∬ f dA",
                    latex: r"\iint_{D} f(x,y)\,dA",
                },
                EquationTemplateItem {
                    id_suffix: "iiint",
                    display_label: "∭ f dV",
                    latex: r"\iiint_{V} f\,dV",
                },
                EquationTemplateItem {
                    id_suffix: "oint",
                    display_label: "∮ F·dr",
                    latex: r"\oint_{C} \mathbf{F}\cdot d\mathbf{r}",
                },
            ],
            Self::LargeOperators => &[
                EquationTemplateItem {
                    id_suffix: "sum",
                    display_label: "∑ aᵢ",
                    latex: r"\sum_{i=1}^{n} a_{i}",
                },
                EquationTemplateItem {
                    id_suffix: "suminf",
                    display_label: "∑₀^∞ xⁿ",
                    latex: r"\sum_{n=0}^{\infty} x^{n}",
                },
                EquationTemplateItem {
                    id_suffix: "prod",
                    display_label: "∏ xᵢ",
                    latex: r"\prod_{i=1}^{n} x_{i}",
                },
                EquationTemplateItem {
                    id_suffix: "coprod",
                    display_label: "∐ Aᵢ",
                    latex: r"\coprod_{i \in I} A_{i}",
                },
                EquationTemplateItem {
                    id_suffix: "bigcup",
                    display_label: "⋃ Aᵢ",
                    latex: r"\bigcup_{i=1}^{n} A_{i}",
                },
                EquationTemplateItem {
                    id_suffix: "bigcap",
                    display_label: "⋂ Aᵢ",
                    latex: r"\bigcap_{i=1}^{n} A_{i}",
                },
            ],
            Self::Brackets => &[
                EquationTemplateItem {
                    id_suffix: "paren",
                    display_label: "( x )",
                    latex: r"\left( x \right)",
                },
                EquationTemplateItem {
                    id_suffix: "sq",
                    display_label: "[ x ]",
                    latex: r"\left[ x \right]",
                },
                EquationTemplateItem {
                    id_suffix: "brace",
                    display_label: "{ x }",
                    latex: r"\left\{ x \right\}",
                },
                EquationTemplateItem {
                    id_suffix: "abs",
                    display_label: "| x |",
                    latex: r"\left| x \right|",
                },
                EquationTemplateItem {
                    id_suffix: "norm",
                    display_label: "‖ x ‖",
                    latex: r"\left\| x \right\|",
                },
                EquationTemplateItem {
                    id_suffix: "angle",
                    display_label: "⟨x, y⟩",
                    latex: r"\left\langle x, y \right\rangle",
                },
                EquationTemplateItem {
                    id_suffix: "floor",
                    display_label: "⌊ x ⌋",
                    latex: r"\left\lfloor x \right\rfloor",
                },
                EquationTemplateItem {
                    id_suffix: "ceil",
                    display_label: "⌈ x ⌉",
                    latex: r"\left\lceil x \right\rceil",
                },
            ],
            Self::Functions => &[
                EquationTemplateItem {
                    id_suffix: "sin",
                    display_label: "sin(x)",
                    latex: r"\sin(x)",
                },
                EquationTemplateItem {
                    id_suffix: "cos",
                    display_label: "cos(x)",
                    latex: r"\cos(x)",
                },
                EquationTemplateItem {
                    id_suffix: "tan",
                    display_label: "tan(x)",
                    latex: r"\tan(x)",
                },
                EquationTemplateItem {
                    id_suffix: "ln",
                    display_label: "ln(x)",
                    latex: r"\ln(x)",
                },
                EquationTemplateItem {
                    id_suffix: "log",
                    display_label: "log_b(x)",
                    latex: r"\log_{b}(x)",
                },
                EquationTemplateItem {
                    id_suffix: "lim",
                    display_label: "lim f(x)",
                    latex: r"\lim_{x \to \infty} f(x)",
                },
                EquationTemplateItem {
                    id_suffix: "max",
                    display_label: "max f(x)",
                    latex: r"\max_{x \in S} f(x)",
                },
                EquationTemplateItem {
                    id_suffix: "det",
                    display_label: "det(A)",
                    latex: r"\det(A)",
                },
            ],
            Self::Accents => &[
                EquationTemplateItem {
                    id_suffix: "hat",
                    display_label: "x̂",
                    latex: r"\hat{x}",
                },
                EquationTemplateItem {
                    id_suffix: "bar",
                    display_label: "x̄",
                    latex: r"\bar{x}",
                },
                EquationTemplateItem {
                    id_suffix: "vec",
                    display_label: "v⃗",
                    latex: r"\vec{v}",
                },
                EquationTemplateItem {
                    id_suffix: "tilde",
                    display_label: "x̃",
                    latex: r"\tilde{x}",
                },
                EquationTemplateItem {
                    id_suffix: "dot",
                    display_label: "ẋ",
                    latex: r"\dot{x}",
                },
                EquationTemplateItem {
                    id_suffix: "ddot",
                    display_label: "ẍ",
                    latex: r"\ddot{x}",
                },
                EquationTemplateItem {
                    id_suffix: "overline",
                    display_label: "‾AB",
                    latex: r"\overline{AB}",
                },
                EquationTemplateItem {
                    id_suffix: "overbrace",
                    display_label: "⏞a+b",
                    latex: r"\overbrace{a+b}^{n}",
                },
            ],
            Self::MatricesCases => &[
                EquationTemplateItem {
                    id_suffix: "pmatrix",
                    display_label: "(a b; c d)",
                    latex: r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}",
                },
                EquationTemplateItem {
                    id_suffix: "bmatrix",
                    display_label: "[a b; c d]",
                    latex: r"\begin{bmatrix} a & b \\ c & d \end{bmatrix}",
                },
                EquationTemplateItem {
                    id_suffix: "vmatrix",
                    display_label: "|a b; c d|",
                    latex: r"\begin{vmatrix} a & b \\ c & d \end{vmatrix}",
                },
                EquationTemplateItem {
                    id_suffix: "matrix3",
                    display_label: "(I₃)",
                    latex: r"\begin{pmatrix} 1 & 0 & 0 \\ 0 & 1 & 0 \\ 0 & 0 & 1 \end{pmatrix}",
                },
                EquationTemplateItem {
                    id_suffix: "cases",
                    display_label: "{x² | x≥0",
                    latex: r"\begin{cases} x^{2} & x \geq 0 \\ -x & x < 0 \end{cases}",
                },
                EquationTemplateItem {
                    id_suffix: "aligned",
                    display_label: "a+b = c",
                    latex: r"\begin{aligned} a + b &= c \\ x - y &= z \end{aligned}",
                },
            ],
        }
    }
}

/// Math symbol palette categories (`5` categories).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EquationSymbolCategory {
    #[default]
    BasicMath,
    Greek,
    OperatorsRelations,
    Arrows,
    SetsLogic,
}

/// Single graphical symbol palette entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EquationSymbolItem {
    pub glyph: &'static str,
    pub latex: &'static str,
}

impl EquationSymbolCategory {
    pub const ALL: [Self; 5] = [
        Self::BasicMath,
        Self::Greek,
        Self::OperatorsRelations,
        Self::Arrows,
        Self::SetsLogic,
    ];

    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::BasicMath => "dialogs.equation.basicMathCat",
            Self::Greek => "dialogs.equation.greekCat",
            Self::OperatorsRelations => "dialogs.equation.operatorsCat",
            Self::Arrows => "dialogs.equation.arrowsCat",
            Self::SetsLogic => "dialogs.equation.setsLogicCat",
        }
    }

    #[must_use]
    pub const fn items(self) -> &'static [EquationSymbolItem] {
        match self {
            Self::BasicMath => &[
                EquationSymbolItem {
                    glyph: "±",
                    latex: r"\pm",
                },
                EquationSymbolItem {
                    glyph: "∓",
                    latex: r"\mp",
                },
                EquationSymbolItem {
                    glyph: "×",
                    latex: r"\times",
                },
                EquationSymbolItem {
                    glyph: "÷",
                    latex: r"\div",
                },
                EquationSymbolItem {
                    glyph: "⋅",
                    latex: r"\cdot",
                },
                EquationSymbolItem {
                    glyph: "∞",
                    latex: r"\infty",
                },
                EquationSymbolItem {
                    glyph: "∂",
                    latex: r"\partial",
                },
                EquationSymbolItem {
                    glyph: "∇",
                    latex: r"\nabla",
                },
                EquationSymbolItem {
                    glyph: "°",
                    latex: r"\degree",
                },
                EquationSymbolItem {
                    glyph: "′",
                    latex: r"\prime",
                },
                EquationSymbolItem {
                    glyph: "…",
                    latex: r"\ldots",
                },
                EquationSymbolItem {
                    glyph: "⋯",
                    latex: r"\cdots",
                },
            ],
            Self::Greek => &[
                EquationSymbolItem {
                    glyph: "α",
                    latex: r"\alpha",
                },
                EquationSymbolItem {
                    glyph: "β",
                    latex: r"\beta",
                },
                EquationSymbolItem {
                    glyph: "γ",
                    latex: r"\gamma",
                },
                EquationSymbolItem {
                    glyph: "δ",
                    latex: r"\delta",
                },
                EquationSymbolItem {
                    glyph: "ε",
                    latex: r"\varepsilon",
                },
                EquationSymbolItem {
                    glyph: "ζ",
                    latex: r"\zeta",
                },
                EquationSymbolItem {
                    glyph: "η",
                    latex: r"\eta",
                },
                EquationSymbolItem {
                    glyph: "θ",
                    latex: r"\theta",
                },
                EquationSymbolItem {
                    glyph: "λ",
                    latex: r"\lambda",
                },
                EquationSymbolItem {
                    glyph: "μ",
                    latex: r"\mu",
                },
                EquationSymbolItem {
                    glyph: "π",
                    latex: r"\pi",
                },
                EquationSymbolItem {
                    glyph: "ρ",
                    latex: r"\rho",
                },
                EquationSymbolItem {
                    glyph: "σ",
                    latex: r"\sigma",
                },
                EquationSymbolItem {
                    glyph: "τ",
                    latex: r"\tau",
                },
                EquationSymbolItem {
                    glyph: "φ",
                    latex: r"\varphi",
                },
                EquationSymbolItem {
                    glyph: "ψ",
                    latex: r"\psi",
                },
                EquationSymbolItem {
                    glyph: "ω",
                    latex: r"\omega",
                },
                EquationSymbolItem {
                    glyph: "Γ",
                    latex: r"\Gamma",
                },
                EquationSymbolItem {
                    glyph: "Δ",
                    latex: r"\Delta",
                },
                EquationSymbolItem {
                    glyph: "Θ",
                    latex: r"\Theta",
                },
                EquationSymbolItem {
                    glyph: "Λ",
                    latex: r"\Lambda",
                },
                EquationSymbolItem {
                    glyph: "Σ",
                    latex: r"\Sigma",
                },
                EquationSymbolItem {
                    glyph: "Φ",
                    latex: r"\Phi",
                },
                EquationSymbolItem {
                    glyph: "Ψ",
                    latex: r"\Psi",
                },
                EquationSymbolItem {
                    glyph: "Ω",
                    latex: r"\Omega",
                },
            ],
            Self::OperatorsRelations => &[
                EquationSymbolItem {
                    glyph: "≤",
                    latex: r"\leq",
                },
                EquationSymbolItem {
                    glyph: "≥",
                    latex: r"\geq",
                },
                EquationSymbolItem {
                    glyph: "≠",
                    latex: r"\neq",
                },
                EquationSymbolItem {
                    glyph: "≈",
                    latex: r"\approx",
                },
                EquationSymbolItem {
                    glyph: "≡",
                    latex: r"\equiv",
                },
                EquationSymbolItem {
                    glyph: "≅",
                    latex: r"\cong",
                },
                EquationSymbolItem {
                    glyph: "∼",
                    latex: r"\sim",
                },
                EquationSymbolItem {
                    glyph: "∝",
                    latex: r"\propto",
                },
                EquationSymbolItem {
                    glyph: "≪",
                    latex: r"\ll",
                },
                EquationSymbolItem {
                    glyph: "≫",
                    latex: r"\gg",
                },
                EquationSymbolItem {
                    glyph: "⊕",
                    latex: r"\oplus",
                },
                EquationSymbolItem {
                    glyph: "⊗",
                    latex: r"\otimes",
                },
                EquationSymbolItem {
                    glyph: "⊥",
                    latex: r"\perp",
                },
                EquationSymbolItem {
                    glyph: "∥",
                    latex: r"\parallel",
                },
                EquationSymbolItem {
                    glyph: "≜",
                    latex: r"\triangleq",
                },
            ],
            Self::Arrows => &[
                EquationSymbolItem {
                    glyph: "→",
                    latex: r"\to",
                },
                EquationSymbolItem {
                    glyph: "←",
                    latex: r"\gets",
                },
                EquationSymbolItem {
                    glyph: "↔",
                    latex: r"\leftrightarrow",
                },
                EquationSymbolItem {
                    glyph: "↑",
                    latex: r"\uparrow",
                },
                EquationSymbolItem {
                    glyph: "↓",
                    latex: r"\downarrow",
                },
                EquationSymbolItem {
                    glyph: "↦",
                    latex: r"\mapsto",
                },
                EquationSymbolItem {
                    glyph: "⇒",
                    latex: r"\Rightarrow",
                },
                EquationSymbolItem {
                    glyph: "⇐",
                    latex: r"\Leftarrow",
                },
                EquationSymbolItem {
                    glyph: "⇔",
                    latex: r"\Leftrightarrow",
                },
                EquationSymbolItem {
                    glyph: "⟹",
                    latex: r"\Longrightarrow",
                },
                EquationSymbolItem {
                    glyph: "⟺",
                    latex: r"\Longleftrightarrow",
                },
                EquationSymbolItem {
                    glyph: "↗",
                    latex: r"\nearrow",
                },
                EquationSymbolItem {
                    glyph: "↘",
                    latex: r"\searrow",
                },
            ],
            Self::SetsLogic => &[
                EquationSymbolItem {
                    glyph: "∀",
                    latex: r"\forall",
                },
                EquationSymbolItem {
                    glyph: "∃",
                    latex: r"\exists",
                },
                EquationSymbolItem {
                    glyph: "∄",
                    latex: r"\nexists",
                },
                EquationSymbolItem {
                    glyph: "¬",
                    latex: r"\neg",
                },
                EquationSymbolItem {
                    glyph: "∧",
                    latex: r"\wedge",
                },
                EquationSymbolItem {
                    glyph: "∨",
                    latex: r"\vee",
                },
                EquationSymbolItem {
                    glyph: "∈",
                    latex: r"\in",
                },
                EquationSymbolItem {
                    glyph: "∉",
                    latex: r"\notin",
                },
                EquationSymbolItem {
                    glyph: "∋",
                    latex: r"\ni",
                },
                EquationSymbolItem {
                    glyph: "⊂",
                    latex: r"\subset",
                },
                EquationSymbolItem {
                    glyph: "⊆",
                    latex: r"\subseteq",
                },
                EquationSymbolItem {
                    glyph: "⊃",
                    latex: r"\supset",
                },
                EquationSymbolItem {
                    glyph: "⊇",
                    latex: r"\supseteq",
                },
                EquationSymbolItem {
                    glyph: "∪",
                    latex: r"\cup",
                },
                EquationSymbolItem {
                    glyph: "∩",
                    latex: r"\cap",
                },
                EquationSymbolItem {
                    glyph: "∅",
                    latex: r"\emptyset",
                },
                EquationSymbolItem {
                    glyph: "∴",
                    latex: r"\therefore",
                },
                EquationSymbolItem {
                    glyph: "∵",
                    latex: r"\because",
                },
                EquationSymbolItem {
                    glyph: "ℝ",
                    latex: r"\mathbb{R}",
                },
                EquationSymbolItem {
                    glyph: "ℕ",
                    latex: r"\mathbb{N}",
                },
                EquationSymbolItem {
                    glyph: "ℤ",
                    latex: r"\mathbb{Z}",
                },
                EquationSymbolItem {
                    glyph: "ℂ",
                    latex: r"\mathbb{C}",
                },
            ],
        }
    }
}

fn equation_slot_template(slot_id: &str) -> Option<(EquationStructureCategory, &'static str)> {
    Some(match slot_id {
        "equation.fraction" => (EquationStructureCategory::Fractions, r"\frac{a}{b}"),
        "equation.sqrt" => (EquationStructureCategory::Radicals, r"\sqrt{x}"),
        "equation.integral" => (
            EquationStructureCategory::Integrals,
            r"\int_{a}^{b} f(x)\,dx",
        ),
        "equation.sum" => (
            EquationStructureCategory::LargeOperators,
            r"\sum_{i=1}^{n} a_{i}",
        ),
        "equation.matrix" => (
            EquationStructureCategory::MatricesCases,
            r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}",
        ),
        "equation.brackets" => (EquationStructureCategory::Brackets, r"\left( x \right)"),
        "equation.superscript" => (EquationStructureCategory::Scripts, r"x^{2}"),
        "equation.subscript" => (EquationStructureCategory::Scripts, r"x_{i}"),
        _ => return None,
    })
}

fn is_valid_linear_equation_text(text: &str) -> bool {
    rocx_store::xml_util::is_valid_xml_text(text) && !text.contains(['\n', '\r'])
}

fn equation_id_near_caret(session: &mut EditorSession) -> Option<NodeId> {
    if session.cached_layout().is_none() {
        let _ = session.ensure_layout();
    }
    let layout = session.cached_layout()?;
    let ordered = session.ordered_selection();
    let part_id = &ordered.start.part_id;
    let para_id = ordered.start.paragraph_id;
    let start_u16 = ordered.start.utf16_offset;
    let end_u16 = ordered.end.utf16_offset;
    let has_para_range = ordered.end.paragraph_id == para_id && end_u16 > start_u16;

    let find_in_layout = |strict_overlap: bool| {
        layout.pages.iter().find_map(|page| {
            crate::ui::canvas_interaction::find_inline_spacer_in_page(page, &|sp| {
                if sp.part_id != *part_id
                    || sp.paragraph_id != para_id
                    || !matches!(sp.kind, rocx_layout::InlineSpacerKind::Equation(_))
                {
                    return None;
                }
                let sp_end = sp.utf16_start.saturating_add(sp.utf16_len);
                let matched = if strict_overlap {
                    start_u16 < sp_end && end_u16 > sp.utf16_start
                } else {
                    start_u16 >= sp.utf16_start && start_u16 <= sp_end
                };
                matched.then_some(sp.node_id)
            })
        })
    };

    if has_para_range && let Some(id) = find_in_layout(true) {
        return Some(id);
    }
    find_in_layout(false)
}

fn append_equation_snippet(buffer: &mut String, snippet: &str) {
    if buffer.trim().is_empty() {
        *buffer = snippet.to_owned();
        return;
    }
    let needs_space = !buffer
        .chars()
        .next_back()
        .is_some_and(|ch| ch.is_whitespace() || matches!(ch, '{' | '(' | '['));
    if needs_space {
        buffer.push(' ');
    }
    buffer.push_str(snippet);
}

fn format_latex_error(err: &rocx_store::LatexError, cat: &Catalog) -> String {
    let offset_str = err.offset.to_string();
    crate::ui::dialogs::fmt_key(
        cat,
        "dialogs.equation.syntaxErrorOffset",
        &[("offset", &offset_str), ("message", &err.message)],
    )
}

/// Model state for [`crate::state::ActiveDialog::Equation`] (Graphical + Native LaTeX Equation Editor).
#[derive(Debug, Clone, Default)]
pub struct EquationDialogState {
    /// Target OMML equation `NodeId` when editing an existing equation; `None` for insertion.
    pub editing_equation_id: Option<u64>,
    /// Active editor input mode (`LaTeX` or `Linear`).
    pub mode: EquationInputMode,
    /// Placement mode: `true` for Display block (`<m:oMathPara>`), `false` for Inline (`<m:oMath>`).
    pub display: bool,
    /// Active editor buffer (`LaTeX` source or `Linear` text depending on `mode`).
    pub source_text: String,
    /// Selected category tab inside the 9-category Structure Palette.
    pub active_structure_cat: EquationStructureCategory,
    /// Selected category tab inside the 5-category Symbol Palette.
    pub active_symbol_cat: EquationSymbolCategory,
    /// Live rasterized `vello_cpu` preview image.
    pub preview_image: Option<std::sync::Arc<gpui_kit::RenderImage>>,
    /// Structured parse error emitted during live preview compilation.
    pub preview_error: Option<rocx_store::LatexError>,
    /// Validation message displayed inline on confirm failure.
    pub validation_error: Option<String>,
}

impl EquationDialogState {
    /// Populates the Equation Editor from `equation.inspect` when editing or invoking a contextual
    /// structure slot, or opens in clean insert mode for `insert.equation`.
    pub fn from_session(
        session: &mut EditorSession,
        target_equation_id: Option<u64>,
        template_slot_id: Option<&str>,
    ) -> Self {
        let mut st = Self::default();
        let is_context_slot =
            target_equation_id.is_some() || template_slot_id != Some("insert.equation");
        if is_context_slot && let Ok(cmd_id) = CommandId::new("equation.inspect") {
            let params = if let Some(id) = target_equation_id {
                json!({ "equationId": id })
            } else if let Some(near_id) = equation_id_near_caret(session) {
                json!({ "equationId": near_id.0 })
            } else {
                json!({})
            };
            if let Ok(out) = session.execute_command(CommandRequest::new(cmd_id, params)) {
                st.editing_equation_id = out.data["equationId"].as_u64();
                st.display = out.data["display"].as_bool().unwrap_or(false);
                st.source_text = out.data["latex"].as_str().unwrap_or("").to_owned();
                st.mode = EquationInputMode::Latex;
            }
        }
        if let Some(slot_id) = template_slot_id
            && let Some((cat, snip)) = equation_slot_template(slot_id)
        {
            st.active_structure_cat = cat;
            st.insert_structure_template(snip);
        }
        st
    }

    /// Inserts a LaTeX template from the Structure Palette into the editor buffer.
    pub fn insert_structure_template(&mut self, latex_snippet: &str) {
        self.mode = EquationInputMode::Latex;
        append_equation_snippet(&mut self.source_text, latex_snippet);
        self.validation_error = None;
    }

    /// Inserts a symbol from the Symbol Palette (`LaTeX` macro or Unicode glyph depending on `mode`).
    pub fn insert_symbol(&mut self, latex_snippet: &str, glyph: &str) {
        let text = match self.mode {
            EquationInputMode::Latex => latex_snippet,
            EquationInputMode::Linear => glyph,
        };
        append_equation_snippet(&mut self.source_text, text);
        self.validation_error = None;
    }

    /// Replaces `preview_image` while deferring previous GPU texture release into `drops`.
    pub fn replace_preview_image(
        &mut self,
        next: Option<std::sync::Arc<gpui_kit::RenderImage>>,
        drops: &mut Vec<std::sync::Arc<gpui_kit::RenderImage>>,
    ) {
        if let Some(prev) = self.preview_image.take() {
            drops.push(prev);
        }
        self.preview_image = next;
    }

    /// Compiles `source_text` into an OMML element for preview, updating `preview_error`.
    fn compile_preview_omml(
        &mut self,
        alloc: &mut rocx_store::NodeIdAllocator,
    ) -> Result<std::sync::Arc<OoxmlElement>, String> {
        let trimmed = self.source_text.trim();
        if trimmed.is_empty() {
            self.preview_error = None;
            return Err("empty equation".to_owned());
        }
        match self.mode {
            EquationInputMode::Latex => {
                match rocx_store::latex_to_omml(trimmed, self.display, alloc) {
                    Ok(elem) => {
                        self.preview_error = None;
                        Ok(elem)
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        self.preview_error = Some(err);
                        Err(msg)
                    }
                }
            }
            EquationInputMode::Linear => {
                if !is_valid_linear_equation_text(trimmed) {
                    let err = rocx_store::LatexError {
                        offset: 0,
                        message: "invalid XML 1.0 character in equation".to_owned(),
                    };
                    let msg = err.to_string();
                    self.preview_error = Some(err);
                    return Err(msg);
                }
                self.preview_error = None;
                Ok(rocx_store::linear_text_to_omml(
                    trimmed,
                    self.display,
                    alloc,
                ))
            }
        }
    }

    /// Compiles `source_text` via `latex_to_omml` -> `rocx-layout::omml` -> `rocx-paint-ir`
    /// and rasterizes a live `vello_cpu` preview tile.
    pub fn render_preview_tile(
        &mut self,
        pkg: &OoxmlPackage,
        fonts: &rocx_fonts::FontRegistry,
        dark_canvas: bool,
        width_px: u32,
        height_px: u32,
    ) -> Result<rocx_render::RgbaTile, String> {
        let mut alloc = rocx_store::NodeIdAllocator::new();
        let omml_root = self.compile_preview_omml(&mut alloc)?;
        let w_px = width_px.max(16);
        let h_px = height_px.max(16);
        let measurer = rocx_fonts::BorrowedTextMeasurer::new(fonts);
        let mut base_style = rocx_layout::ResolvedRunStyle::default();
        base_style.font_size_pt = 16.0;
        let math = rocx_layout::omml::layout_omml_preview(
            &omml_root,
            pkg.main_part_id(),
            &base_style,
            &measurer,
        );
        let list = rocx_paint_ir::paint_math_box_preview(
            &math,
            f64::from(w_px),
            f64::from(h_px),
            dark_canvas,
        )
        .map_err(|e| e.to_string())?;
        let req = rocx_render::TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: w_px,
            height_px: h_px,
        };
        rocx_render::rasterize_page_tile(
            &list,
            &req,
            &rocx_render::FontRegistryGlyphProvider(fonts),
        )
        .map_err(|e| e.to_string())
    }

    /// Re-renders `preview_image` for live display inside the modal, queueing old GPU drops.
    pub fn refresh_preview_image(
        &mut self,
        pkg: &OoxmlPackage,
        fonts: &rocx_fonts::FontRegistry,
        dark_canvas: bool,
        width_px: u32,
        height_px: u32,
        drops: &mut Vec<std::sync::Arc<gpui_kit::RenderImage>>,
    ) {
        let next = self
            .render_preview_tile(pkg, fonts, dark_canvas, width_px, height_px)
            .ok()
            .and_then(|tile| crate::tile_cache::rgba_tile_into_render_image(tile).ok());
        self.replace_preview_image(next, drops);
    }

    /// Validates editor state and constructs `insert.equation` or `equation.update`.
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let trimmed = self.source_text.trim();
        if trimmed.is_empty() {
            return Err(cat.translate("equationPopup.refused"));
        }
        let mut params = match self.mode {
            EquationInputMode::Latex => {
                let mut alloc = rocx_store::NodeIdAllocator::new();
                if let Err(err) = rocx_store::latex_to_omml(trimmed, self.display, &mut alloc) {
                    return Err(format_latex_error(&err, cat));
                }
                json!({
                    "latex": trimmed,
                    "display": self.display,
                })
            }
            EquationInputMode::Linear => {
                if !is_valid_linear_equation_text(trimmed) {
                    return Err(cat.translate("equationPopup.refused"));
                }
                json!({
                    "linearText": trimmed,
                    "display": self.display,
                })
            }
        };
        if let Some(eq_id) = self.editing_equation_id {
            if let Some(map) = params.as_object_mut() {
                map.insert("equationId".to_owned(), json!(eq_id));
            }
            Ok(cmd_req("equation.update", params))
        } else {
            Ok(cmd_req("insert.equation", params))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatermarkDialogState {
    pub kind: String,
    pub text: String,
    pub font_family: String,
    pub color_hex: String,
    pub diagonal: bool,
    pub semitransparent: bool,
    pub picture_path: String,
    pub picture_scale_pct: String,
    pub picture_washout: bool,
    pub validation_error: Option<String>,
}

impl Default for WatermarkDialogState {
    fn default() -> Self {
        Self {
            kind: "text".to_owned(),
            text: "CONFIDENTIAL".to_owned(),
            font_family: "Calibri".to_owned(),
            color_hex: "808080".to_owned(),
            diagonal: true,
            semitransparent: true,
            picture_path: String::new(),
            picture_scale_pct: "auto".to_owned(),
            picture_washout: true,
            validation_error: None,
        }
    }
}

impl WatermarkDialogState {
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        if self.kind == "none" {
            return Ok(cmd_req("insert.watermark", json!({ "spec": "none" })));
        }
        if self.kind == "picture" {
            let path = self.picture_path.trim();
            if path.is_empty() {
                return Err(cat.translate("dialogs.watermark.noPictureSelected"));
            }
            let raw_scale = self.picture_scale_pct.trim();
            let scale_val = if raw_scale.is_empty()
                || raw_scale.eq_ignore_ascii_case("auto")
                || raw_scale.eq_ignore_ascii_case(&cat.translate("dialogs.watermark.auto"))
            {
                json!("auto")
            } else {
                let pct = parse_bounded_percent(raw_scale, 10.0, 500.0, cat)?.round() as usize;
                json!(pct)
            };
            return Ok(cmd_req(
                "insert.watermark",
                json!({
                    "spec": "picture",
                    "path": path,
                    "washout": self.picture_washout,
                    "scalePct": scale_val,
                }),
            ));
        }
        let text = self.text.trim();
        if text.is_empty() {
            return Err(cat.translate("dialogs.watermark.refused"));
        }
        let color = normalize_hex_or_auto(&self.color_hex, false, cat)?
            .unwrap_or_else(|| "808080".to_owned());
        let mut params = json!({
            "spec": "text",
            "text": text,
            "colorHex": color,
            "diagonal": self.diagonal,
            "semitransparent": self.semitransparent,
        });
        if !self.font_family.trim().is_empty()
            && let Some(obj) = params.as_object_mut()
        {
            obj.insert("fontFamily".to_owned(), json!(self.font_family.trim()));
        }
        Ok(cmd_req("insert.watermark", params))
    }
}

pub(crate) fn apply_picked_watermark_image(
    ws: &mut AppWorkspaceView,
    path: &Path,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match ws.state.session.sandbox().resolve_read_path(path) {
        Ok(resolved) => {
            let text = resolved.to_string_lossy().into_owned();
            ws.dialog_host.watermark.picture_path = text.clone();
            ws.dialog_host.watermark.kind = "picture".to_owned();
            ws.dialog_host.watermark.validation_error = None;
            ws.dialog_host
                .set_input_text("watermark.pic_path", &text, window, cx);
        }
        Err(err) => {
            ws.dialog_host.watermark.validation_error = Some(err.to_string());
        }
    }
    cx.notify();
}

/// Active tab inside the inert OLE & Media insertion/properties dialog.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MediaOleTab {
    #[default]
    Ole = 0,
    Media = 1,
    Online = 2,
}

/// State backing [`crate::state::ActiveDialog::InsertMediaOle`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaOleDialogState {
    pub editing_node_id: Option<u64>,
    pub editing_summary: Option<EmbeddedObjectSummary>,
    pub active_tab: MediaOleTab,
    pub ole_path: String,
    pub media_path: String,
    pub poster_path: String,
    pub online_url: String,
    pub display_label: String,
    pub display_as_icon: bool,
    pub validation_error: Option<String>,
}

impl MediaOleDialogState {
    /// Initializes modal state from an existing selected `<w:object>` or media card if present,
    /// falling back to `default_tab` for fresh insertion.
    #[must_use]
    pub fn from_session(session: &EditorSession, default_tab: MediaOleTab) -> Self {
        if let Some(node_id) = session.selection().selected_drawing()
            && let Some(summary) = list_embedded_objects(session.package())
                .into_iter()
                .find(|s| s.node_id == node_id)
        {
            let active_tab = match summary.kind {
                EmbeddedObjectKind::OleObject => MediaOleTab::Ole,
                EmbeddedObjectKind::Audio | EmbeddedObjectKind::Video => MediaOleTab::Media,
                EmbeddedObjectKind::OnlineMedia => MediaOleTab::Online,
            };
            return Self {
                editing_node_id: Some(node_id.0),
                active_tab,
                online_url: summary.online_url.clone().unwrap_or_default(),
                display_label: summary.label.clone(),
                display_as_icon: summary.display_as_icon,
                editing_summary: Some(summary),
                ole_path: String::new(),
                media_path: String::new(),
                poster_path: String::new(),
                validation_error: None,
            };
        }
        Self {
            active_tab: default_tab,
            display_as_icon: true,
            ..Self::default()
        }
    }

    /// Validates draft inputs and constructs `insert.oleObject`, `insert.media`, or `media.update`.
    pub fn to_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let label = self.display_label.trim();
        match self.active_tab {
            MediaOleTab::Ole => self.ole_tab_commands(cat),
            MediaOleTab::Media => self.media_tab_commands(cat, label),
            MediaOleTab::Online => self.online_tab_commands(cat, label),
        }
    }

    fn single_command(name: &str, params: Value) -> Result<Vec<CommandRequest>, String> {
        let cmd_id = CommandId::new(name).map_err(|e| e.to_string())?;
        Ok(vec![CommandRequest::new(cmd_id, params)])
    }

    fn ole_tab_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let raw = self.ole_path.trim();
        if !raw.is_empty() {
            return Self::single_command(
                "insert.oleObject",
                json!({ "path": raw, "displayAsIcon": self.display_as_icon }),
            );
        }
        if let Some(existing) = &self.editing_summary
            && existing.kind == EmbeddedObjectKind::OleObject
        {
            if self.display_as_icon == existing.display_as_icon {
                return Ok(Vec::new());
            }
            return Self::single_command(
                "media.update",
                json!({
                    "nodeId": existing.node_id.0,
                    "displayAsIcon": self.display_as_icon,
                }),
            );
        }
        if self.editing_node_id.is_some() {
            return Ok(Vec::new());
        }
        Err(cat.translate("dialogs.mediaOle.selectedEmpty"))
    }

    fn media_tab_commands(
        &self,
        cat: &Catalog,
        label: &str,
    ) -> Result<Vec<CommandRequest>, String> {
        let raw = self.media_path.trim();
        let poster = self.poster_path.trim();
        if !raw.is_empty() {
            let mut obj = serde_json::Map::new();
            obj.insert("path".to_owned(), Value::String(raw.to_owned()));
            if !label.is_empty() {
                obj.insert("label".to_owned(), Value::String(label.to_owned()));
            }
            if !poster.is_empty() {
                obj.insert("posterPath".to_owned(), Value::String(poster.to_owned()));
            }
            return Self::single_command("insert.media", Value::Object(obj));
        }
        if let Some(existing) = &self.editing_summary
            && matches!(
                existing.kind,
                EmbeddedObjectKind::Audio | EmbeddedObjectKind::Video
            )
        {
            let label_changed = label != existing.label;
            let poster_changed = !poster.is_empty();
            if !label_changed && !poster_changed {
                return Ok(Vec::new());
            }
            let mut obj = serde_json::Map::new();
            obj.insert("nodeId".to_owned(), Value::from(existing.node_id.0));
            if label_changed {
                obj.insert("label".to_owned(), Value::String(label.to_owned()));
            }
            if poster_changed {
                obj.insert("posterPath".to_owned(), Value::String(poster.to_owned()));
            }
            return Self::single_command("media.update", Value::Object(obj));
        }
        if self.editing_node_id.is_some() {
            return Ok(Vec::new());
        }
        Err(cat.translate("dialogs.mediaOle.selectedEmpty"))
    }

    fn online_tab_commands(
        &self,
        cat: &Catalog,
        label: &str,
    ) -> Result<Vec<CommandRequest>, String> {
        let raw_url = self.online_url.trim();
        let editing_online = self
            .editing_summary
            .as_ref()
            .filter(|s| s.kind == EmbeddedObjectKind::OnlineMedia);
        if raw_url.is_empty() {
            if self.editing_node_id.is_some() && editing_online.is_none() {
                return Ok(Vec::new());
            }
            return Err(cat.translate("dialogs.mediaOle.onlineUrl"));
        }
        let clean = sanitize_online_media_url(raw_url).map_err(|e| e.to_string())?;
        if let Some(existing) = editing_online {
            if clean == existing.online_url.as_deref().unwrap_or("") && label == existing.label {
                return Ok(Vec::new());
            }
            return Self::single_command(
                "media.update",
                json!({
                    "nodeId": existing.node_id.0,
                    "url": clean,
                    "title": label,
                }),
            );
        }
        let mut obj = serde_json::Map::new();
        obj.insert("url".to_owned(), Value::String(clean));
        if !label.is_empty() {
            obj.insert("label".to_owned(), Value::String(label.to_owned()));
        }
        Self::single_command("insert.media", Value::Object(obj))
    }
}

pub(crate) fn apply_picked_media_ole_file(
    ws: &mut AppWorkspaceView,
    kind: FileDialogKind,
    path: &Path,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match ws.state.session.sandbox().resolve_read_path(path) {
        Ok(resolved) => {
            let text = resolved.to_string_lossy().into_owned();
            let leaf = resolved
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_owned();
            ws.dialog_host.media_ole.validation_error = None;
            match kind {
                FileDialogKind::OleAttachment => {
                    ws.dialog_host.media_ole.active_tab = MediaOleTab::Ole;
                    ws.dialog_host.media_ole.ole_path = text.clone();
                    if ws.dialog_host.media_ole.display_label.trim().is_empty() && !leaf.is_empty()
                    {
                        ws.dialog_host.media_ole.display_label = leaf;
                    }
                    ws.dialog_host
                        .set_input_text("media_ole.ole_path", &text, window, cx);
                }
                FileDialogKind::EmbeddedMedia => {
                    ws.dialog_host.media_ole.active_tab = MediaOleTab::Media;
                    ws.dialog_host.media_ole.media_path = text.clone();
                    if ws.dialog_host.media_ole.display_label.trim().is_empty() && !leaf.is_empty()
                    {
                        ws.dialog_host.media_ole.display_label = leaf.clone();
                        ws.dialog_host
                            .set_input_text("media_ole.label", &leaf, window, cx);
                    }
                    ws.dialog_host
                        .set_input_text("media_ole.media_path", &text, window, cx);
                }
                FileDialogKind::MediaPoster => {
                    ws.dialog_host.media_ole.poster_path = text.clone();
                    ws.dialog_host
                        .set_input_text("media_ole.poster_path", &text, window, cx);
                }
                _ => {}
            }
        }
        Err(err) => {
            ws.dialog_host.media_ole.validation_error = Some(err.to_string());
        }
    }
    cx.notify();
}

/// Paste fidelity option selectable in the Paste Special modal dialog.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PasteSpecialMode {
    /// Keep original fonts, colors, sizes, and styles (`"keepSource"`).
    KeepSource = 0,
    /// Keep emphasis, links, and tables while matching destination formatting (`"mergeFormatting"`).
    #[default]
    MergeFormatting = 1,
    /// Strip formatting and insert plain text (`"plainText"`).
    PlainText = 2,
}

impl PasteSpecialMode {
    /// Returns the wire mode string passed to `edit.paste`.
    #[must_use]
    pub const fn wire_str(self) -> &'static str {
        match self {
            Self::KeepSource => "keepSource",
            Self::MergeFormatting => "mergeFormatting",
            Self::PlainText => "plainText",
        }
    }

    /// Returns the localization key for the option title.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::KeepSource => "pasteSpecial.keepSource",
            Self::MergeFormatting => "pasteSpecial.mergeFormatting",
            Self::PlainText => "pasteSpecial.keepTextOnly",
        }
    }

    /// Returns the localization key for the option description.
    #[must_use]
    pub const fn desc_key(self) -> &'static str {
        match self {
            Self::KeepSource => "pasteSpecial.keepSourceDesc",
            Self::MergeFormatting => "pasteSpecial.mergeFormattingDesc",
            Self::PlainText => "pasteSpecial.keepTextOnlyDesc",
        }
    }

    /// Returns the Lucide icon name for this option.
    #[must_use]
    pub const fn icon_name(self) -> IconName {
        match self {
            Self::KeepSource => IconName::ClipboardPaste,
            Self::MergeFormatting => IconName::ClipboardList,
            Self::PlainText => IconName::ClipboardType,
        }
    }

    /// Maps a persisted [`crate::profile::DefaultPasteMode`] to the Paste Special selection.
    #[must_use]
    pub const fn from_default(mode: crate::profile::DefaultPasteMode) -> Self {
        match mode {
            crate::profile::DefaultPasteMode::KeepSourceFormatting => Self::KeepSource,
            crate::profile::DefaultPasteMode::MergeFormatting => Self::MergeFormatting,
            crate::profile::DefaultPasteMode::KeepTextOnly => Self::PlainText,
        }
    }

    /// Converts this Paste Special selection to [`crate::profile::DefaultPasteMode`].
    #[must_use]
    pub const fn to_default_paste_mode(self) -> crate::profile::DefaultPasteMode {
        match self {
            Self::KeepSource => crate::profile::DefaultPasteMode::KeepSourceFormatting,
            Self::MergeFormatting => crate::profile::DefaultPasteMode::MergeFormatting,
            Self::PlainText => crate::profile::DefaultPasteMode::KeepTextOnly,
        }
    }
}

/// Dialog state backing [`crate::state::ActiveDialog::PasteSpecial`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PasteSpecialDialogState {
    pub mode: PasteSpecialMode,
    pub use_as_default: bool,
    pub validation_error: Option<String>,
}

impl PasteSpecialDialogState {
    /// Initializes Paste Special from saved settings: preselects `last_selected` when present
    /// (falling back to `default_mode`) and checks `use_as_default` when `has_custom_default` is set.
    #[must_use]
    pub const fn from_saved(
        default_mode: crate::profile::DefaultPasteMode,
        last_selected: Option<crate::profile::DefaultPasteMode>,
        has_custom_default: bool,
    ) -> Self {
        let selected = match last_selected {
            Some(mode) => mode,
            None => default_mode,
        };
        Self {
            mode: PasteSpecialMode::from_default(selected),
            use_as_default: has_custom_default,
            validation_error: None,
        }
    }

    /// Initializes Paste Special with the saved default paste mode (with `use_as_default` unchecked).
    #[must_use]
    pub const fn from_default(default_mode: crate::profile::DefaultPasteMode) -> Self {
        Self::from_saved(default_mode, None, false)
    }

    /// Builds the `edit.paste` command request for the selected [`PasteSpecialMode`].
    pub fn to_command(&self) -> Result<CommandRequest, String> {
        Ok(cmd_req(
            "edit.paste",
            json!({ "mode": self.mode.wire_str() }),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InsertTableSizeMode {
    #[default]
    AutoFitWindow,
    FixedWidth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InsertTableBorderPreset {
    #[default]
    All,
    Box,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertTableDialogState {
    pub rows_text: String,
    pub cols_text: String,
    pub size_mode: InsertTableSizeMode,
    pub width_pt_text: String,
    pub measurement_system: MeasurementSystem,
    pub alignment: String,
    pub border_preset: InsertTableBorderPreset,
    pub border_style: String,
    pub border_color_hex: String,
}

impl Default for InsertTableDialogState {
    fn default() -> Self {
        Self::from_system(MeasurementSystem::Metric)
    }
}

impl InsertTableDialogState {
    #[must_use]
    pub fn from_system(sys: MeasurementSystem) -> Self {
        Self {
            rows_text: "3".to_owned(),
            cols_text: "3".to_owned(),
            size_mode: InsertTableSizeMode::AutoFitWindow,
            width_pt_text: format_length(468.0, sys.default_length_unit()),
            measurement_system: sys,
            alignment: "left".to_owned(),
            border_preset: InsertTableBorderPreset::All,
            border_style: "single".to_owned(),
            border_color_hex: "000000".to_owned(),
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let rows = parse_bounded_usize(&self.rows_text, 1, 64, cat)?;
        let cols = parse_bounded_usize(&self.cols_text, 1, 32, cat)?;
        let mut params = json!({ "rows": rows, "cols": cols });
        if self.size_mode == InsertTableSizeMode::FixedWidth {
            let width_pt = parse_bounded_length_pt(
                &self.width_pt_text,
                self.measurement_system.default_length_unit(),
                36.0,
                2160.0,
                cat,
            )?;
            let total_twips = (width_pt * TWIPS_PER_PT).round().max(360.0) as i32;
            let per_col = (total_twips / cols as i32).max(180);
            params["columnWidthsTwips"] = json!(vec![per_col; cols]);
        }
        Ok(cmd_req("table.insert", params))
    }

    pub fn to_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let insert_cmd = self.to_command(cat)?;
        let (width_val, width_unit, auto_fit) = match self.size_mode {
            InsertTableSizeMode::AutoFitWindow => (5000_i32, "pct", true),
            InsertTableSizeMode::FixedWidth => {
                let width_pt = parse_bounded_length_pt(
                    &self.width_pt_text,
                    self.measurement_system.default_length_unit(),
                    36.0,
                    2160.0,
                    cat,
                )?;
                let total_twips = (width_pt * TWIPS_PER_PT).round().max(360.0) as i32;
                (total_twips, "dxa", false)
            }
        };
        let color = if self.border_preset == InsertTableBorderPreset::None {
            "auto".to_owned()
        } else {
            normalize_hex_or_auto(&self.border_color_hex, true, cat)?
                .unwrap_or_else(|| "auto".to_owned())
        };
        let style = if self.border_style.is_empty() {
            "single"
        } else {
            self.border_style.as_str()
        };
        let borders: Vec<Value> = ["top", "left", "bottom", "right", "insideH", "insideV"]
            .into_iter()
            .map(|edge| {
                let is_inside = matches!(edge, "insideH" | "insideV");
                let val = match self.border_preset {
                    InsertTableBorderPreset::All => style,
                    InsertTableBorderPreset::Box => {
                        if is_inside {
                            "none"
                        } else {
                            style
                        }
                    }
                    InsertTableBorderPreset::None => "none",
                };
                if val == "none" {
                    json!({ "edge": edge, "val": "none" })
                } else {
                    json!({
                        "edge": edge,
                        "val": val,
                        "sizeEighthsPt": 4,
                        "spacePt": 0,
                        "color": color,
                    })
                }
            })
            .collect();
        let props_cmd = cmd_req(
            "table.advancedProperties",
            json!({
                "alignment": self.alignment,
                "autoFit": auto_fit,
                "widthVal": width_val,
                "widthUnit": width_unit,
                "borders": borders,
            }),
        );
        Ok(vec![insert_cmd, props_cmd])
    }
}

#[derive(Debug, Clone, Default)]
pub struct InsertSpecialDialogsState;

impl InsertSpecialDialogsState {
    pub fn validate_hyperlink_url(
        raw: &str,
        cat: &Catalog,
    ) -> Result<Option<SafeClickLink>, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        resolve_safe_click_link(trimmed)
            .map(Some)
            .ok_or_else(|| cat.translate("hyperlink.unsafeScheme"))
    }
}

fn validate_safe_hyperlink_str(raw: &str, cat: &Catalog) -> Result<String, String> {
    match InsertSpecialDialogsState::validate_hyperlink_url(raw, cat)? {
        Some(SafeClickLink::ExternalUrl(u)) => Ok(u),
        Some(SafeClickLink::InternalBookmark(bm)) => Ok(format!("#{bm}")),
        None => Err(cat.translate("hyperlink.unsafeScheme")),
    }
}

// --- GPUI Panel Builders ---

pub(super) fn build_font_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.font;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(build_font_dialog_tabs(st, weak.clone(), cat, cx));

    let mut tab_body = Vec::new();
    match st.active_tab {
        FontDialogTab::Font => build_font_basic_tab_for_target(
            FontEditorTarget::FontDialog,
            ws,
            weak.clone(),
            cat,
            cx,
            &mut tab_body,
        ),
        FontDialogTab::AdvancedTypography => {
            build_font_advanced_typography_tab(host, st, weak.clone(), ws, cat, cx, &mut tab_body);
        }
    }
    body.push(scrollable_tab_panel("font-tab-scroll", tab_body));
    body.push(render_font_live_preview(st, cat, cx));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.font.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.font.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_font_dialog_tabs(
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_font = weak.clone();
    let w_adv = weak;
    h_flex()
        .flex_row_dir(cx)
        .gap_2p5()
        .child(
            option_pill(
                "font-tab-basic",
                cat.translate("dialogs.font.fontTab"),
                st.active_tab == FontDialogTab::Font,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_font.update(app, |view, cx| {
                    view.dialog_host.font.active_tab = FontDialogTab::Font;
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill(
                "font-tab-advanced",
                cat.translate("dialogs.font.advancedTab"),
                st.active_tab == FontDialogTab::AdvancedTypography,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_adv.update(app, |view, cx| {
                    view.dialog_host.font.active_tab = FontDialogTab::AdvancedTypography;
                    view.dialog_host
                        .font
                        .refresh_capabilities(&mut view.state.session);
                    cx.notify();
                });
            }),
        )
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FontEditorTarget {
    FontDialog,
    ParagraphFont,
}

impl FontEditorTarget {
    const fn keys(
        self,
    ) -> (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
    ) {
        match self {
            Self::FontDialog => (
                "font.family",
                "font.size",
                "font.letter_spacing",
                "font.position",
                "font.color",
            ),
            Self::ParagraphFont => (
                "para.font_family",
                "para.font_size",
                "para.font_ls",
                "para.font_pos",
                "para.font_color",
            ),
        }
    }

    const fn prefix(self) -> &'static str {
        match self {
            Self::FontDialog => "font",
            Self::ParagraphFont => "para-font",
        }
    }

    const fn color_selector_id(self) -> &'static str {
        match self {
            Self::FontDialog => "font-color-selector",
            Self::ParagraphFont => "para-font-color-selector",
        }
    }

    const fn clear_fmt_id(self) -> &'static str {
        match self {
            Self::FontDialog => "font-clear-fmt",
            Self::ParagraphFont => "para-font-clear-fmt",
        }
    }

    const fn return_dialog(self) -> ActiveDialog {
        match self {
            Self::FontDialog => ActiveDialog::Font,
            Self::ParagraphFont => ActiveDialog::Paragraph,
        }
    }

    const fn state(self, host: &super::DialogHost) -> &FontDialogState {
        match self {
            Self::FontDialog => &host.font,
            Self::ParagraphFont => &host.paragraph.font,
        }
    }

    fn update_font(self, view: &mut AppWorkspaceView, f: impl FnOnce(&mut FontDialogState)) {
        match self {
            Self::FontDialog => f(&mut view.dialog_host.font),
            Self::ParagraphFont => {
                f(&mut view.dialog_host.paragraph.font);
                view.dialog_host.paragraph.font_dirty = true;
            }
        }
    }
}

fn build_font_basic_tab_for_target(
    target: FontEditorTarget,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let host = &ws.dialog_host;
    let st = target.state(host);
    let (fam_key, size_key, ls_key, pos_key, color_key) = target.keys();
    let fam_col = v_flex()
        .gap_2()
        .child(section_heading(
            cat.translate("revisions.formattingDetails.fontFamily"),
            cx,
        ))
        .child(input_control(host, fam_key, 210.0))
        .into_any_element();
    let sz_col = v_flex()
        .gap_2()
        .child(section_heading(
            cat.translate("revisions.formattingDetails.fontSize"),
            cx,
        ))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: size_key,
                kind: StepperValueKind::FontSizePt,
                system: ws.state.measurement_system,
                width_px: 148.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_grid_pair(fam_col, sz_col, cx));

    body.push(build_font_toggle_row(target, st, weak.clone(), cat, cx));
    body.push(build_font_effects_row(target, st, weak.clone(), cat, cx));

    let pt_fine_kind = StepperValueKind::LengthInUnit {
        unit: LengthUnit::Pt,
        step_pt: 0.5,
        min_pt: -1584.0,
        max_pt: 1584.0,
    };
    let ls_col = v_flex()
        .gap_2()
        .child(section_heading(
            cat.translate("dialogs.font.letterSpacing"),
            cx,
        ))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: ls_key,
                kind: pt_fine_kind,
                system: ws.state.measurement_system,
                width_px: 148.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    let pos_col = v_flex()
        .gap_2()
        .child(section_heading(cat.translate("dialogs.font.position"), cx))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: pos_key,
                kind: pt_fine_kind,
                system: ws.state.measurement_system,
                width_px: 148.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_grid_pair(ls_col, pos_col, cx));

    let ul_row = build_underline_selector(target, st, weak.clone(), cat, cx);
    body.push(form_row(
        cat.translate("formattingBar.underline"),
        ul_row,
        cx,
    ));

    let w_sel_font = weak.clone();
    let w_more_font = weak.clone();
    let cur_font_color = st.color_hex.clone();
    let color_row = h_flex()
        .flex_row_dir(cx)
        .gap_2()
        .items_center()
        .child(render_dialog_color_selector(
            target.color_selector_id(),
            &st.color_hex,
            text_color_swatches(),
            cat,
            move |hex, window, app| {
                let _ = w_sel_font.update(app, |view, cx| {
                    target.update_font(view, |f| f.color_hex = hex.clone());
                    view.dialog_host.set_input_text(color_key, &hex, window, cx);
                    cx.notify();
                });
            },
            move |window, app| {
                let initial = cur_font_color.clone();
                let _ = w_more_font.update(app, |view, cx| {
                    let ret = target.return_dialog();
                    view.dialog_host.pending_preserve_dialog = Some(ret);
                    view.open_color_picker_dialog(
                        ColorPickerTarget::DialogField {
                            return_dialog: ret,
                            field_key: color_key,
                        },
                        Some(initial),
                        window,
                        cx,
                    );
                });
            },
            cx,
        ))
        .child(input_control(host, color_key, 98.0))
        .into_any_element();
    body.push(form_row(
        cat.translate("formattingBar.fontColor"),
        color_row,
        cx,
    ));

    let w_clear = weak;
    body.push(render_checkbox_line(
        target.clear_fmt_id(),
        cat.translate("formattingBar.clearFormatting"),
        st.clear_formatting,
        move |checked, _, app| {
            let _ = w_clear.update(app, |view, cx| {
                target.update_font(view, |f| f.clear_formatting = *checked);
                cx.notify();
            });
        },
    ));
}

fn build_font_advanced_typography_tab(
    host: &super::DialogHost,
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    ws: &AppWorkspaceView,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let scale_col = v_flex()
        .gap_2()
        .child(section_heading(cat.translate("dialogs.font.charScale"), cx))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "font.char_scale",
                kind: StepperValueKind::Percent {
                    step: 5.0,
                    min: 1.0,
                    max: 600.0,
                },
                system: ws.state.measurement_system,
                width_px: 148.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    let kern_col = v_flex()
        .gap_2()
        .child(section_heading(
            cat.translate("dialogs.font.kerningThreshold"),
            cx,
        ))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "font.kerning_min",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 0.5,
                    min_pt: 0.0,
                    max_pt: 1638.0,
                },
                system: ws.state.measurement_system,
                width_px: 148.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_grid_pair(scale_col, kern_col, cx));

    body.push(section_heading(
        cat.translate("dialogs.font.openTypeFeatures"),
        cx,
    ));
    build_font_opentype_selectors(st, weak.clone(), cat, cx, body);
    body.push(build_font_stylistic_sets_grid(st, weak.clone(), cat, cx));

    body.push(section_heading(
        cat.translate("dialogs.font.variableAxes"),
        cx,
    ));
    build_font_variable_axes_section(st, weak, cat, cx, body);
}

fn build_font_opentype_selectors(
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let lig_opts = [
        (None, cat.translate("dialogs.font.optionDefault")),
        (
            Some(OpenTypeLigatures::None),
            cat.translate("dialogs.font.ligaturesNone"),
        ),
        (
            Some(OpenTypeLigatures::Standard),
            cat.translate("dialogs.font.ligaturesStandard"),
        ),
        (
            Some(OpenTypeLigatures::StandardContextual),
            cat.translate("dialogs.font.ligaturesStandardContextual"),
        ),
        (
            Some(OpenTypeLigatures::Historical),
            cat.translate("dialogs.font.ligaturesHistorical"),
        ),
        (
            Some(OpenTypeLigatures::Discretional),
            cat.translate("dialogs.font.ligaturesDiscretional"),
        ),
        (
            Some(OpenTypeLigatures::All),
            cat.translate("dialogs.font.ligaturesAll"),
        ),
    ];
    let w_lig = weak.clone();
    body.push(form_row(
        cat.translate("dialogs.font.ligatures"),
        render_dropdown_selector(
            "font-lig-dd",
            &lig_opts,
            st.ligatures,
            210.0,
            move |val, _, app| {
                let _ = w_lig.update(app, |view, cx| {
                    view.dialog_host.font.ligatures = val;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let nf_opts = [
        (
            OpenTypeNumForm::Default,
            cat.translate("dialogs.font.optionDefault"),
        ),
        (
            OpenTypeNumForm::Lining,
            cat.translate("dialogs.font.numFormLining"),
        ),
        (
            OpenTypeNumForm::OldStyle,
            cat.translate("dialogs.font.numFormOldStyle"),
        ),
    ];
    let w_nf = weak.clone();
    body.push(form_row(
        cat.translate("dialogs.font.numberForm"),
        render_radio_selector(
            "font-nf-radio",
            &nf_opts,
            st.num_form,
            true,
            move |val, _, app| {
                let _ = w_nf.update(app, |view, cx| {
                    view.dialog_host.font.num_form = val;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let ns_opts = [
        (
            OpenTypeNumSpacing::Default,
            cat.translate("dialogs.font.optionDefault"),
        ),
        (
            OpenTypeNumSpacing::Proportional,
            cat.translate("dialogs.font.numSpacingProportional"),
        ),
        (
            OpenTypeNumSpacing::Tabular,
            cat.translate("dialogs.font.numSpacingTabular"),
        ),
    ];
    let w_ns = weak.clone();
    body.push(form_row(
        cat.translate("dialogs.font.numberSpacing"),
        render_radio_selector(
            "font-ns-radio",
            &ns_opts,
            st.num_spacing,
            true,
            move |val, _, app| {
                let _ = w_ns.update(app, |view, cx| {
                    view.dialog_host.font.num_spacing = val;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let calt_opts = [
        (None, cat.translate("dialogs.font.optionDefault")),
        (Some(true), cat.translate("dialogs.font.optionOn")),
        (Some(false), cat.translate("dialogs.font.optionOff")),
    ];
    let w_calt = weak;
    body.push(form_row(
        cat.translate("dialogs.font.contextualAlternates"),
        render_radio_selector(
            "font-calt-radio",
            &calt_opts,
            st.contextual_alternates,
            true,
            move |val, _, app| {
                let _ = w_calt.update(app, |view, cx| {
                    view.dialog_host.font.contextual_alternates = val;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));
}

fn supported_stylistic_sets_mask(caps: Option<&FontCapabilities>) -> u32 {
    let mut mask = 0u32;
    let Some(caps) = caps else {
        return 0;
    };
    for feat in &caps.open_type_features {
        if let Ok(tag) = std::str::from_utf8(&feat.tag)
            && let Some(rest) = tag.strip_prefix("ss")
            && let Ok(num) = rest.parse::<u32>()
            && (1..=20).contains(&num)
        {
            mask |= 1u32 << (num - 1);
        }
    }
    mask
}

fn build_font_stylistic_sets_grid(
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let supported_mask = supported_stylistic_sets_mask(st.capabilities.as_ref());
    let mut grid = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for idx in 1u32..=20 {
        let bit = 1u32 << (idx - 1);
        let active = (st.stylistic_sets & bit) != 0;
        let supported = (supported_mask & bit) != 0;
        let tag = format!("ss{idx:02}");
        let label = if supported {
            format!("{tag} •")
        } else {
            tag.clone()
        };
        let w = weak.clone();
        let pill = option_pill(format!("font-ss-{idx:02}"), label, active, cx)
            .when(supported && !active, |p| {
                p.border_color(cx.theme().accent.opacity(0.65))
            })
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.font.stylistic_sets ^= bit;
                    cx.notify();
                });
            });
        grid = grid.child(pill);
    }
    form_row(
        cat.translate("dialogs.font.stylisticSets"),
        grid.into_any_element(),
        cx,
    )
}

fn axis_effective_value(coords: &[FontVariationCoord], axis: &VariableAxisInfo) -> f32 {
    coords
        .iter()
        .find(|c| c.tag == axis.tag)
        .map_or(axis.default_value, |c| c.value)
        .clamp(axis.min_value, axis.max_value)
}

fn set_axis_value(coords: &mut Vec<FontVariationCoord>, axis: &VariableAxisInfo, next_val: f32) {
    let clamped = next_val.clamp(axis.min_value, axis.max_value);
    if let Ok(coord) = FontVariationCoord::new(axis.tag, clamped) {
        if let Some(existing) = coords.iter_mut().find(|c| c.tag == axis.tag) {
            *existing = coord;
        } else if coords.len() < MAX_VARIATION_AXES {
            coords.push(coord);
        }
    }
}

fn build_font_variable_axes_section(
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let Some(caps) = st.capabilities.as_ref() else {
        body.push(render_static_font_note(cat, cx));
        return;
    };
    if caps.variation_axes.is_empty() {
        body.push(render_static_font_note(cat, cx));
        return;
    }
    if !caps.named_instances.is_empty() {
        let inst_presets: Vec<(usize, String)> = caps
            .named_instances
            .iter()
            .enumerate()
            .map(|(idx, inst)| (idx, inst.name.clone()))
            .collect();
        let matched_idx = caps
            .named_instances
            .iter()
            .position(|inst| inst.coords == st.variation_values)
            .unwrap_or(usize::MAX);
        let (labels, selected_idx) = dropdown_presets_with_custom(
            &inst_presets,
            &matched_idx,
            &cat.translate("dialogs.caption.labelOther"),
        );
        let instances_coords: Vec<Vec<FontVariationCoord>> = caps
            .named_instances
            .iter()
            .map(|inst| inst.coords.clone())
            .collect();
        let w = weak.clone();
        body.push(form_row(
            cat.translate("dialogs.font.namedInstances"),
            render_dropdown_index_selector(
                "font-inst-dd",
                &labels,
                Some(selected_idx),
                200.0,
                move |idx, _, app| {
                    if let Some(coords) = instances_coords.get(idx) {
                        let next_coords = coords.clone();
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.font.variation_values = next_coords.clone();
                            cx.notify();
                        });
                    }
                },
                cx,
            ),
            cx,
        ));
    }

    let w_reset = weak.clone();
    let header_row = h_flex()
        .flex_row_dir(cx)
        .justify_end()
        .child(
            Button::new("font-reset-axes")
                .outline()
                .icon(lucide_15_icon(IconName::RotateCcw))
                .label(cat.translate("dialogs.font.resetAxes"))
                .on_click(move |_, _, app| {
                    let _ = w_reset.update(app, |view, cx| {
                        view.dialog_host.font.variation_values.clear();
                        cx.notify();
                    });
                }),
        )
        .into_any_element();
    body.push(header_row);

    for (idx, axis) in caps.variation_axes.iter().enumerate() {
        body.push(build_variable_axis_row(idx, st, axis, weak.clone(), cx));
    }
}

fn render_static_font_note(cat: &Catalog, cx: &App) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .px_2p5()
        .py_2()
        .rounded_md()
        .bg(cx.theme().secondary)
        .child(lucide_15_icon(IconName::SlidersHorizontal).text_color(cx.theme().muted_foreground))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.font.staticFontNote")),
        )
        .into_any_element()
}

fn build_variable_axis_row(
    idx: usize,
    st: &FontDialogState,
    axis: &VariableAxisInfo,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let cur = axis_effective_value(&st.variation_values, axis);
    let span = (axis.max_value - axis.min_value).max(0.001);
    let step = if span >= 100.0 {
        25.0
    } else if span >= 10.0 {
        5.0
    } else {
        0.5
    };
    let ratio = ((cur - axis.min_value) / span).clamp(0.0, 1.0);
    let tag_str = String::from_utf8_lossy(&axis.tag).into_owned();
    let val_label = if (cur - cur.round()).abs() < 0.05 {
        format!("{cur:.0}")
    } else {
        format!("{cur:.1}")
    };

    let ax_dec = axis.clone();
    let w_dec = weak.clone();
    let ax_inc = axis.clone();
    let w_inc = weak;

    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(120.0))
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(format!("{} ({tag_str})", axis.name)),
        )
        .child(
            Button::new(SharedString::from(format!("font-axis-dec-{idx}")))
                .outline()
                .icon(lucide_15_icon(IconName::Minus))
                .on_click(move |_, _, app| {
                    let _ = w_dec.update(app, |view, cx| {
                        let c =
                            axis_effective_value(&view.dialog_host.font.variation_values, &ax_dec);
                        set_axis_value(
                            &mut view.dialog_host.font.variation_values,
                            &ax_dec,
                            c - step,
                        );
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .flex_1()
                .h(px(6.0))
                .rounded_full()
                .bg(cx.theme().border)
                .overflow_hidden()
                .child(div().h_full().w(px(140.0 * ratio)).bg(cx.theme().accent)),
        )
        .child(
            Button::new(SharedString::from(format!("font-axis-inc-{idx}")))
                .outline()
                .icon(lucide_15_icon(IconName::Plus))
                .on_click(move |_, _, app| {
                    let _ = w_inc.update(app, |view, cx| {
                        let c =
                            axis_effective_value(&view.dialog_host.font.variation_values, &ax_inc);
                        set_axis_value(
                            &mut view.dialog_host.font.variation_values,
                            &ax_inc,
                            c + step,
                        );
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .w(px(56.0))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().foreground)
                .child(val_label),
        )
        .into_any_element()
}

fn build_font_toggle_row(
    target: FontEditorTarget,
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w1 = weak.clone();
    let w2 = weak.clone();
    let w3 = weak.clone();
    let w4 = weak.clone();
    let w5 = weak;
    let pfx = target.prefix();
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-bold")),
                IconName::Bold,
                cat.translate("formattingBar.bold"),
                st.bold,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w1.update(app, |v, cx| {
                    target.update_font(v, |f| f.bold = !f.bold);
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-italic")),
                IconName::Italic,
                cat.translate("formattingBar.italic"),
                st.italic,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w2.update(app, |v, cx| {
                    target.update_font(v, |f| f.italic = !f.italic);
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-strike")),
                IconName::Strikethrough,
                cat.translate("formattingBar.strikethrough"),
                st.strike,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w3.update(app, |v, cx| {
                    target.update_font(v, |f| f.strike = !f.strike);
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-sub")),
                IconName::Subscript,
                cat.translate("formattingBar.subscript"),
                st.subscript,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w4.update(app, |v, cx| {
                    target.update_font(v, |f| {
                        f.subscript = !f.subscript;
                        if f.subscript {
                            f.superscript = false;
                        }
                    });
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-sup")),
                IconName::Superscript,
                cat.translate("formattingBar.superscript"),
                st.superscript,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w5.update(app, |v, cx| {
                    target.update_font(v, |f| {
                        f.superscript = !f.superscript;
                        if f.superscript {
                            f.subscript = false;
                        }
                    });
                    cx.notify();
                });
            }),
        )
        .into_any_element()
}

fn build_font_effects_row(
    target: FontEditorTarget,
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w1 = weak.clone();
    let w2 = weak.clone();
    let w3 = weak;
    let pfx = target.prefix();
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-double-strike")),
                IconName::Strikethrough,
                cat.translate("dialogs.font.doubleStrike"),
                st.double_strike,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w1.update(app, |v, cx| {
                    target.update_font(v, |f| f.double_strike = !f.double_strike);
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-all-caps")),
                IconName::ALargeSmall,
                cat.translate("dialogs.font.allCaps"),
                st.all_caps,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w2.update(app, |v, cx| {
                    target.update_font(v, |f| {
                        f.all_caps = !f.all_caps;
                        if f.all_caps {
                            f.small_caps = false;
                        }
                    });
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-small-caps")),
                IconName::ALargeSmall,
                cat.translate("dialogs.font.smallCaps"),
                st.small_caps,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w3.update(app, |v, cx| {
                    target.update_font(v, |f| {
                        f.small_caps = !f.small_caps;
                        if f.small_caps {
                            f.all_caps = false;
                        }
                    });
                    cx.notify();
                });
            }),
        )
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LineStrokePattern {
    Solid,
    Double,
    Thick,
    Dashed,
    Dotted,
    DashDot,
    Underscore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LineStrokeGeometry {
    pub y_fracs_hundredths: &'static [u16],
    pub thickness_tenths_px: u16,
    pub segments_hundredths: &'static [(u16, u16)],
}

const STROKE_SEG_FULL: &[(u16, u16)] = &[(0, 100)];
const STROKE_SEG_DASHED: &[(u16, u16)] = &[(0, 27), (36, 63), (72, 100)];
const STROKE_SEG_DOTTED: &[(u16, u16)] = &[(0, 11), (22, 33), (44, 55), (66, 77), (88, 100)];
const STROKE_SEG_DASHDOT: &[(u16, u16)] = &[(0, 30), (42, 52), (64, 94)];

pub(crate) const fn line_stroke_geometry(pattern: LineStrokePattern) -> LineStrokeGeometry {
    match pattern {
        LineStrokePattern::Solid => LineStrokeGeometry {
            y_fracs_hundredths: &[50],
            thickness_tenths_px: 20,
            segments_hundredths: STROKE_SEG_FULL,
        },
        LineStrokePattern::Double => LineStrokeGeometry {
            y_fracs_hundredths: &[32, 68],
            thickness_tenths_px: 15,
            segments_hundredths: STROKE_SEG_FULL,
        },
        LineStrokePattern::Thick => LineStrokeGeometry {
            y_fracs_hundredths: &[50],
            thickness_tenths_px: 40,
            segments_hundredths: STROKE_SEG_FULL,
        },
        LineStrokePattern::Dashed => LineStrokeGeometry {
            y_fracs_hundredths: &[50],
            thickness_tenths_px: 20,
            segments_hundredths: STROKE_SEG_DASHED,
        },
        LineStrokePattern::Dotted => LineStrokeGeometry {
            y_fracs_hundredths: &[50],
            thickness_tenths_px: 20,
            segments_hundredths: STROKE_SEG_DOTTED,
        },
        LineStrokePattern::DashDot => LineStrokeGeometry {
            y_fracs_hundredths: &[50],
            thickness_tenths_px: 20,
            segments_hundredths: STROKE_SEG_DASHDOT,
        },
        LineStrokePattern::Underscore => LineStrokeGeometry {
            y_fracs_hundredths: &[72],
            thickness_tenths_px: 20,
            segments_hundredths: STROKE_SEG_FULL,
        },
    }
}

pub(crate) fn underline_stroke_pattern(val: &str) -> Option<LineStrokePattern> {
    match val {
        "none" => None,
        "double" => Some(LineStrokePattern::Double),
        "thick" => Some(LineStrokePattern::Thick),
        "dotted" => Some(LineStrokePattern::Dotted),
        "dash" | "dashed" => Some(LineStrokePattern::Dashed),
        _ => Some(LineStrokePattern::Solid),
    }
}

pub(crate) fn tab_leader_stroke_pattern(val: &str) -> Option<LineStrokePattern> {
    match val {
        "none" => None,
        "dot" => Some(LineStrokePattern::Dotted),
        "hyphen" => Some(LineStrokePattern::Dashed),
        _ => Some(LineStrokePattern::Underscore),
    }
}

pub(crate) fn border_style_stroke_pattern(val: &str) -> LineStrokePattern {
    match val {
        "double" => LineStrokePattern::Double,
        "dashed" => LineStrokePattern::Dashed,
        "dotted" => LineStrokePattern::Dotted,
        "thick" => LineStrokePattern::Thick,
        _ => LineStrokePattern::Solid,
    }
}

pub(crate) const fn shape_dash_stroke_pattern(dash: ShapeStrokeDash) -> LineStrokePattern {
    match dash {
        ShapeStrokeDash::Solid => LineStrokePattern::Solid,
        ShapeStrokeDash::Dash => LineStrokePattern::Dashed,
        ShapeStrokeDash::Dot => LineStrokePattern::Dotted,
        ShapeStrokeDash::DashDot => LineStrokePattern::DashDot,
    }
}

pub(crate) const fn insert_table_border_preset_icon(preset: InsertTableBorderPreset) -> IconName {
    match preset {
        InsertTableBorderPreset::All => IconName::Grid2x2,
        InsertTableBorderPreset::Box => IconName::Square,
        InsertTableBorderPreset::None => IconName::Ban,
    }
}

fn paint_line_stroke_pattern(pattern: LineStrokePattern, color: Hsla) -> AnyElement {
    let geom = line_stroke_geometry(pattern);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x0 = f32::from(bounds.origin.x) + 4.0;
            let total_w = (f32::from(bounds.size.width) - 8.0).max(8.0);
            let stroke_h = f32::from(geom.thickness_tenths_px) / 10.0;
            let h = px(stroke_h);
            for &y_frac in geom.y_fracs_hundredths {
                let y_center = f32::from(bounds.origin.y)
                    + f32::from(bounds.size.height) * (f32::from(y_frac) / 100.0);
                let y = px(y_center - stroke_h * 0.5);
                for &(s, e) in geom.segments_hundredths {
                    let seg_x = x0 + total_w * (f32::from(s) / 100.0);
                    let seg_w = (total_w * (f32::from(e - s) / 100.0)).max(2.0);
                    window.paint_quad(fill(
                        Bounds::new(point(px(seg_x), y), size(px(seg_w), h)),
                        color,
                    ));
                }
            }
        },
    )
    .size_full()
    .into_any_element()
}

fn painted_stroke_option_pill(
    id: impl Into<gpui_kit::ElementId>,
    pattern: LineStrokePattern,
    tooltip_label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Button {
    let label: SharedString = tooltip_label.into();
    let fg = if selected {
        cx.theme().primary_foreground
    } else {
        cx.theme().foreground
    };
    let btn = Button::new(id)
        .small()
        .border_1()
        .w(px(38.0))
        .h(gpui_kit::rems(1.9))
        .p_0()
        .tooltip(label.clone())
        .accessibility_label(label)
        .child(paint_line_stroke_pattern(pattern, fg));
    if selected {
        btn.primary()
    } else {
        btn.outline()
    }
}

fn render_border_style_pills(
    id_prefix: &str,
    selected_style: &str,
    on_select: impl Fn(&'static str, &mut AppWorkspaceView, &mut Context<AppWorkspaceView>)
    + Clone
    + 'static,
    cat: &Catalog,
    cx: &App,
    weak: &WeakEntity<AppWorkspaceView>,
) -> AnyElement {
    let styles = [
        ("single", cat.translate("table.borderStyles.single")),
        ("double", cat.translate("table.borderStyles.double")),
        ("dashed", cat.translate("table.borderStyles.dashed")),
        ("dotted", cat.translate("table.borderStyles.dotted")),
        ("thick", cat.translate("table.borderStyles.thick")),
    ];
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (val, label) in styles {
        let w = weak.clone();
        let cb = on_select.clone();
        row = row.child(
            painted_stroke_option_pill(
                SharedString::from(format!("{id_prefix}-{val}")),
                border_style_stroke_pattern(val),
                label,
                selected_style == val,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    cb(val, view, cx);
                    cx.notify();
                });
            }),
        );
    }
    row.into_any_element()
}

fn render_border_width_preset_dropdown(
    id: impl Into<gpui_kit::ElementId>,
    width_eighths_pt: u32,
    on_select: impl Fn(u32, &mut AppWorkspaceView, &mut Window, &mut Context<AppWorkspaceView>)
    + 'static,
    cat: &Catalog,
    cx: &App,
    weak: WeakEntity<AppWorkspaceView>,
) -> AnyElement {
    let widths = [
        (4u32, cat.translate("table.borderWidths.halfPt")),
        (8, cat.translate("table.borderWidths.onePt")),
        (12, cat.translate("table.borderWidths.oneHalfPt")),
        (16, cat.translate("table.borderWidths.twoPt")),
        (24, cat.translate("table.borderWidths.threePt")),
    ];
    let (labels, selected_idx) = dropdown_presets_with_custom(
        &widths,
        &width_eighths_pt,
        &cat.translate("dialogs.caption.labelOther"),
    );
    let preset_vals: Vec<u32> = widths.iter().map(|(e, _)| *e).collect();
    render_dropdown_index_selector(
        id,
        &labels,
        Some(selected_idx),
        124.0,
        move |idx, window, app| {
            if let Some(&eighths) = preset_vals.get(idx) {
                let _ = weak.update(app, |view, cx| {
                    on_select(eighths, view, window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    )
}

fn build_underline_selector(
    target: FontEditorTarget,
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let items = [
        (
            "ul-none",
            "none",
            cat.translate("dialogs.paragraph.specialNone"),
        ),
        (
            "ul-single",
            "single",
            cat.translate("revisions.formattingDetails.single"),
        ),
        (
            "ul-double",
            "double",
            cat.translate("revisions.formattingDetails.double"),
        ),
        (
            "ul-thick",
            "thick",
            cat.translate("table.borderStyles.thick"),
        ),
        (
            "ul-dotted",
            "dotted",
            cat.translate("table.borderStyles.dotted"),
        ),
        (
            "ul-dash",
            "dash",
            cat.translate("table.borderStyles.dashed"),
        ),
    ];
    let pfx = target.prefix();
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (suffix, val, label) in items {
        let w = weak.clone();
        let id = SharedString::from(format!("{pfx}-{suffix}"));
        let selected = st.underline == val;
        let btn = match underline_stroke_pattern(val) {
            None => icon_only_option_pill(id, IconName::Ban, label, selected, cx),
            Some(pattern) => painted_stroke_option_pill(id, pattern, label, selected, cx),
        };
        row = row.child(btn.on_click(move |_, _, app| {
            let _ = w.update(app, |view, cx| {
                target.update_font(view, |f| f.underline = val.to_owned());
                cx.notify();
            });
        }));
    }
    row.into_any_element()
}

pub(super) fn build_paragraph_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.paragraph;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let mut tab_body = Vec::new();
    match st.active_tab {
        ParagraphDialogTab::IndentsAndSpacing => {
            build_paragraph_indents_tab(ws, weak.clone(), cat, cx, &mut tab_body);
        }
        ParagraphDialogTab::LineAndPageBreaks => {
            build_paragraph_pagination_tab(st, weak.clone(), cat, cx, &mut tab_body);
        }
        ParagraphDialogTab::BordersAndFill => {
            build_borders_editor_fields(
                BordersEditorTarget::ParagraphBorders,
                ws,
                weak.clone(),
                cat,
                cx,
                &mut tab_body,
            );
            tab_body.push(render_borders_live_preview(&st.borders, cat, cx));
        }
        ParagraphDialogTab::Font => {
            build_font_basic_tab_for_target(
                FontEditorTarget::ParagraphFont,
                ws,
                weak.clone(),
                cat,
                cx,
                &mut tab_body,
            );
            tab_body.push(render_font_live_preview(&st.font, cat, cx));
        }
        ParagraphDialogTab::Tabs => {
            build_paragraph_tabs_tab(ws, weak.clone(), cat, cx, &mut tab_body);
        }
        ParagraphDialogTab::Paddings => {
            build_paragraph_paddings_tab(ws, weak.clone(), cat, cx, &mut tab_body);
        }
    }

    let split = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .items_stretch()
        .gap_3()
        .child(build_paragraph_sidebar(
            st.active_tab,
            weak.clone(),
            cat,
            cx,
        ))
        .child(scrollable_tab_panel("para-tab-scroll", tab_body))
        .into_any_element();
    body.push(split);

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.paragraph.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.paragraph.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_paragraph_sidebar(
    active: ParagraphDialogTab,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let tabs = [
        (
            ParagraphDialogTab::IndentsAndSpacing,
            "para-tab-indents",
            "dialogs.paragraph.indentsTab",
        ),
        (
            ParagraphDialogTab::LineAndPageBreaks,
            "para-tab-breaks",
            "dialogs.paragraph.paginationTab",
        ),
        (
            ParagraphDialogTab::BordersAndFill,
            "para-tab-borders",
            "dialogs.paragraph.bordersTab",
        ),
        (
            ParagraphDialogTab::Font,
            "para-tab-font",
            "dialogs.paragraph.fontTab",
        ),
        (
            ParagraphDialogTab::Tabs,
            "para-tab-tabs",
            "dialogs.paragraph.tabsTab",
        ),
        (
            ParagraphDialogTab::Paddings,
            "para-tab-paddings",
            "dialogs.paragraph.paddingsTab",
        ),
    ];
    let mut sidebar = v_flex()
        .w(px(176.0))
        .flex_shrink_0()
        .gap_1()
        .pr_2()
        .border_r_1()
        .border_color(cx.theme().border);
    for (tab, id, key) in tabs {
        let w = weak.clone();
        sidebar = sidebar.child(
            option_pill(id, cat.translate(key), active == tab, cx).on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.paragraph.active_tab = tab;
                    view.dialog_host.paragraph.validation_error = None;
                    cx.notify();
                });
            }),
        );
    }
    sidebar.into_any_element()
}

fn build_paragraph_outline_row(
    outline_level: Option<u8>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut options: Vec<(Option<u8>, String)> = Vec::with_capacity(10);
    options.push((None, cat.translate("dialogs.paragraph.outlineBodyText")));
    for lvl in 0u8..9u8 {
        let display_lvl = (lvl + 1).to_string();
        let label = fmt_key(
            cat,
            "dialogs.paragraph.outlineLevelItem",
            &[("level", &display_lvl)],
        );
        options.push((Some(lvl), label));
    }
    let dd = render_dropdown_selector(
        "p-outline-dd",
        &options,
        outline_level,
        180.0,
        move |val, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.paragraph.outline_level = val;
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("styleInspector.outlineLevel"), dd, cx)
}

fn build_paragraph_indents_tab(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let st = &ws.dialog_host.paragraph;
    let host = &ws.dialog_host;
    body.push(section_heading(
        cat.translate("dialogs.paragraph.general"),
        cx,
    ));
    let aligns = [
        (
            "p-align-left",
            "left",
            cat.translate("dialogs.paragraph.alignLeft"),
        ),
        (
            "p-align-center",
            "center",
            cat.translate("dialogs.paragraph.alignCenter"),
        ),
        (
            "p-align-right",
            "right",
            cat.translate("dialogs.paragraph.alignRight"),
        ),
        (
            "p-align-both",
            "both",
            cat.translate("dialogs.paragraph.alignJustify"),
        ),
    ];
    let mut align_row = h_flex().flex_row_dir(cx).flex_wrap().gap_2();
    for (id, val, label) in aligns {
        let w = weak.clone();
        align_row = align_row.child(
            option_pill_with_icon(
                id,
                horizontal_align_icon(val),
                label,
                st.alignment == val,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.paragraph.alignment = val.to_owned();
                    cx.notify();
                });
            }),
        );
    }
    body.push(form_row(
        cat.translate("dialogs.paragraph.alignment"),
        align_row,
        cx,
    ));
    body.push(build_paragraph_outline_row(
        st.outline_level,
        weak.clone(),
        cat,
        cx,
    ));
    let w_bidi = weak.clone();
    body.push(render_checkbox_line(
        "para-bidi",
        cat.translate("dialogs.paragraph.directionRtl"),
        st.bidi,
        move |checked, _, app| {
            let _ = w_bidi.update(app, |view, cx| {
                view.dialog_host.paragraph.bidi = *checked;
                cx.notify();
            });
        },
    ));

    body.push(section_heading(
        cat.translate("dialogs.paragraph.indentation"),
        cx,
    ));
    let indent_sys = st.measurement_system;
    let indent_step = default_length_step_pt(indent_sys);
    let indent_kind = StepperValueKind::LengthPt {
        step_pt: indent_step,
        min_pt: -1584.0,
        max_pt: 1584.0,
    };
    let special_kind = StepperValueKind::LengthPt {
        step_pt: indent_step,
        min_pt: 0.0,
        max_pt: 1584.0,
    };
    let left_col = form_row(
        cat.translate("dialogs.paragraph.beforeText"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.left",
                kind: indent_kind,
                system: indent_sys,
                width_px: 132.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let right_col = form_row(
        cat.translate("dialogs.paragraph.afterText"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.right",
                kind: indent_kind,
                system: indent_sys,
                width_px: 132.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    body.push(form_grid_pair(left_col, right_col, cx));

    let sp_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .items_center()
        .child(build_special_indent_pills(st, weak.clone(), cat, cx))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.special",
                kind: special_kind,
                system: indent_sys,
                width_px: 144.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_row(
        cat.translate("dialogs.paragraph.special"),
        sp_row,
        cx,
    ));

    body.push(section_heading(
        cat.translate("dialogs.paragraph.spacing"),
        cx,
    ));
    let spacing_kind = StepperValueKind::LengthInUnit {
        unit: LengthUnit::Pt,
        step_pt: 2.0,
        min_pt: 0.0,
        max_pt: 1584.0,
    };
    let bef_col = form_row(
        cat.translate("dialogs.paragraph.spaceBefore"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.before",
                kind: spacing_kind,
                system: indent_sys,
                width_px: 132.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let aft_col = form_row(
        cat.translate("dialogs.paragraph.spaceAfter"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.after",
                kind: spacing_kind,
                system: indent_sys,
                width_px: 132.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    body.push(form_grid_pair(bef_col, aft_col, cx));

    let line_kind = if st.line_rule == "auto" {
        StepperValueKind::Scalar {
            step: 0.05,
            min: 0.05,
            max: 100.0,
        }
    } else {
        StepperValueKind::LengthInUnit {
            unit: LengthUnit::Pt,
            step_pt: 1.0,
            min_pt: 1.0,
            max_pt: 1584.0,
        }
    };
    let lr_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .items_center()
        .child(build_line_rule_pills(st, weak.clone(), cat, cx))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.line",
                kind: line_kind,
                system: indent_sys,
                width_px: 144.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_row(
        cat.translate("dialogs.paragraph.lineSpacing"),
        lr_row,
        cx,
    ));

    let w_ctx = weak;
    body.push(render_checkbox_line(
        "para-contextual",
        cat.translate("dialogs.paragraph.contextualSpacing"),
        st.contextual_spacing,
        move |checked, _, app| {
            let _ = w_ctx.update(app, |view, cx| {
                view.dialog_host.paragraph.contextual_spacing = *checked;
                cx.notify();
            });
        },
    ));
    body.push(render_paragraph_live_preview(st, cat, cx));
}

fn build_paragraph_pagination_tab(
    st: &ParagraphDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    body.push(section_heading(
        cat.translate("dialogs.paragraph.pagination"),
        cx,
    ));
    let w1 = weak.clone();
    body.push(render_checkbox_line(
        "para-widow-control",
        cat.translate("dialogs.paragraph.widowControl"),
        st.widow_control,
        move |checked, _, app| {
            let _ = w1.update(app, |view, cx| {
                view.dialog_host.paragraph.widow_control = *checked;
                cx.notify();
            });
        },
    ));
    let w2 = weak.clone();
    body.push(render_checkbox_line(
        "para-keep-next",
        cat.translate("dialogs.paragraph.keepNext"),
        st.keep_next,
        move |checked, _, app| {
            let _ = w2.update(app, |view, cx| {
                view.dialog_host.paragraph.keep_next = *checked;
                cx.notify();
            });
        },
    ));
    let w3 = weak.clone();
    body.push(render_checkbox_line(
        "para-keep-lines",
        cat.translate("dialogs.paragraph.keepLines"),
        st.keep_lines,
        move |checked, _, app| {
            let _ = w3.update(app, |view, cx| {
                view.dialog_host.paragraph.keep_lines = *checked;
                cx.notify();
            });
        },
    ));
    let w4 = weak.clone();
    body.push(render_checkbox_line(
        "para-page-break-before",
        cat.translate("dialogs.paragraph.pageBreakBefore"),
        st.page_break_before,
        move |checked, _, app| {
            let _ = w4.update(app, |view, cx| {
                view.dialog_host.paragraph.page_break_before = *checked;
                cx.notify();
            });
        },
    ));
    let w_ln = weak.clone();
    let ln_editable = st.suppress_line_numbers_editable;
    body.push(render_checkbox_line_disabled(
        "para-suppress-line-numbers",
        cat.translate("dialogs.paragraph.suppressLineNumbers"),
        st.suppress_line_numbers,
        !ln_editable,
        move |checked, _, app| {
            if !ln_editable {
                return;
            }
            let _ = w_ln.update(app, |view, cx| {
                view.dialog_host.paragraph.suppress_line_numbers = *checked;
                cx.notify();
            });
        },
    ));
    let w5 = weak.clone();
    let suppress_editable = st.suppress_auto_hyphens_editable;
    body.push(render_checkbox_line_disabled(
        "para-suppress-hyphens",
        cat.translate("dialogs.hyphenation.suppressParagraph"),
        st.suppress_auto_hyphens,
        !suppress_editable,
        move |checked, _, app| {
            if !suppress_editable {
                return;
            }
            let _ = w5.update(app, |view, cx| {
                view.dialog_host.paragraph.suppress_auto_hyphens = *checked;
                cx.notify();
            });
        },
    ));
    body.push(form_row(
        cat.translate("composer.mode"),
        build_paragraph_composer_pills(st, weak, cat, cx),
        cx,
    ));
    body.push(render_paragraph_live_preview(st, cat, cx));
}

fn build_paragraph_tabs_tab(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let st = &ws.dialog_host.paragraph;
    let host = &ws.dialog_host;
    let sys = st.measurement_system;
    body.push(form_row(
        cat.translate("dialogs.paragraph.defaultTabStops"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.tab_default",
                kind: StepperValueKind::LengthPt {
                    step_pt: default_length_step_pt(sys),
                    min_pt: 0.5,
                    max_pt: 1584.0,
                },
                system: sys,
                width_px: 156.0,
                cat,
            },
            cx,
        ),
        cx,
    ));
    build_tabs_editor_fields(TabsEditorTarget::ParagraphTabs, ws, weak, cat, cx, body);
}

fn build_paragraph_paddings_tab(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let st = &ws.dialog_host.paragraph;
    let host = &ws.dialog_host;
    body.push(section_heading(
        cat.translate("dialogs.paragraph.paddingDistance"),
        cx,
    ));
    let pad_kind = StepperValueKind::LengthInUnit {
        unit: LengthUnit::Pt,
        step_pt: 1.0,
        min_pt: 0.0,
        max_pt: 31.0,
    };
    let make_pad = |label_key: &str, key: &'static str| {
        form_row(
            cat.translate(label_key),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key,
                    kind: pad_kind,
                    system: st.measurement_system,
                    width_px: 132.0,
                    cat,
                },
                cx,
            ),
            cx,
        )
    };
    body.push(form_grid_pair(
        make_pad("dialogs.pageSetup.top", "para.pad_top"),
        make_pad("dialogs.pageSetup.bottom", "para.pad_bottom"),
        cx,
    ));
    body.push(form_grid_pair(
        make_pad("dialogs.pageSetup.left", "para.pad_left"),
        make_pad("dialogs.pageSetup.right", "para.pad_right"),
        cx,
    ));
}

fn build_paragraph_composer_pills(
    st: &ParagraphDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let items = [
        (
            ParagraphComposerMode::Greedy,
            cat.translate("composer.greedy"),
        ),
        (
            ParagraphComposerMode::MultiLine,
            cat.translate("composer.multiLine"),
        ),
    ];
    let disabled = [!st.composer_editable, !st.composer_editable];
    render_radio_selector_with_disabled(
        "p-comp-radio",
        &items,
        st.composer_mode,
        true,
        &disabled,
        move |mode, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.paragraph.composer_mode = mode;
                cx.notify();
            });
        },
        cx,
    )
}

fn build_special_indent_pills(
    st: &ParagraphDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let items = [
        (
            SpecialIndentKind::None,
            cat.translate("dialogs.paragraph.specialNone"),
        ),
        (
            SpecialIndentKind::FirstLine,
            cat.translate("dialogs.paragraph.specialFirstLine"),
        ),
        (
            SpecialIndentKind::Hanging,
            cat.translate("dialogs.paragraph.specialHanging"),
        ),
    ];
    render_radio_selector(
        "p-sp-radio",
        &items,
        st.special_indent,
        true,
        move |kind, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.paragraph.special_indent = kind;
                cx.notify();
            });
        },
        cx,
    )
}

fn build_line_rule_pills(
    st: &ParagraphDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let items = [
        ("auto", cat.translate("dialogs.paragraph.ruleMultiple")),
        ("exact", cat.translate("dialogs.paragraph.ruleExactly")),
        ("atLeast", cat.translate("dialogs.paragraph.ruleAtLeast")),
    ];
    let selected = items
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.line_rule)
        .unwrap_or("auto");
    render_dropdown_selector(
        "p-lr-dd",
        &items,
        selected,
        150.0,
        move |val, window, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.paragraph.line_rule = val.to_owned();
                let next_default = if val == "auto" { "1.15" } else { "14 pt" };
                view.dialog_host.paragraph.line_value_text = next_default.to_owned();
                view.dialog_host
                    .set_input_text("para.line", next_default, window, cx);
                cx.notify();
            });
        },
        cx,
    )
}

fn build_paragraph_tabs_list_section(
    target: TabsEditorTarget,
    st: &TabsDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let pfx = target.prefix();
    let pos_key = target.pos_key();
    let mut list = v_flex()
        .max_h(px(120.0))
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_2()
        .p_3()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md();
    if st.stops.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.paragraph.tabEmpty")),
        );
    } else {
        for (idx, stop) in st.stops.iter().enumerate() {
            let w_sel = weak.clone();
            let selected = st.selected_index == Some(idx);
            let label = format!(
                "{} ({}, {})",
                format_length(f64::from(stop.position_twips) / TWIPS_PER_PT, st.unit()),
                stop.alignment,
                stop.leader
            );
            list = list.child(
                option_pill(
                    SharedString::from(format!("{pfx}-item-{idx}")),
                    label,
                    selected,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_sel.update(app, |view, cx| {
                        let mut selected_pos: Option<String> = None;
                        target.update_tabs(view, |t| {
                            t.selected_index = Some(idx);
                            if let Some(item) = t.stops.get(idx).cloned() {
                                let pos_str = format_length(
                                    f64::from(item.position_twips) / TWIPS_PER_PT,
                                    t.unit(),
                                );
                                t.position_pt_text = pos_str.clone();
                                t.alignment = item.alignment;
                                t.leader = item.leader;
                                selected_pos = Some(pos_str);
                            }
                        });
                        if let Some(pos_str) = selected_pos {
                            view.dialog_host
                                .set_input_text(pos_key, &pos_str, window, cx);
                        }
                        cx.notify();
                    });
                }),
            );
        }
    }
    list.into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabsEditorTarget {
    ParagraphTabs,
}

impl TabsEditorTarget {
    const fn pos_key(self) -> &'static str {
        let _ = self;
        "para.tab_pos"
    }

    const fn prefix(self) -> &'static str {
        let _ = self;
        "para-tab"
    }

    const fn state(self, host: &super::DialogHost) -> &TabsDialogState {
        let _ = self;
        &host.paragraph.tabs
    }

    fn update_tabs(self, view: &mut AppWorkspaceView, f: impl FnOnce(&mut TabsDialogState)) {
        let _ = self;
        f(&mut view.dialog_host.paragraph.tabs);
        view.dialog_host.paragraph.tabs_dirty = true;
    }
}

fn build_tabs_editor_fields(
    target: TabsEditorTarget,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let host = &ws.dialog_host;
    let st = target.state(host);
    let pfx = target.prefix();
    let pos_key = target.pos_key();

    let pos_row = h_flex()
        .flex_row_dir(cx)
        .gap_2()
        .items_center()
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: pos_key,
                kind: StepperValueKind::LengthPt {
                    step_pt: default_length_step_pt(st.measurement_system),
                    min_pt: 0.0,
                    max_pt: 1584.0,
                },
                system: st.measurement_system,
                width_px: 156.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_row(
        cat.translate("dialogs.paragraph.tabPosition"),
        pos_row,
        cx,
    ));

    let aligns = [
        (
            "al-left",
            "left",
            cat.translate("dialogs.paragraph.tabAlignLeft"),
        ),
        (
            "al-center",
            "center",
            cat.translate("dialogs.paragraph.tabAlignCenter"),
        ),
        (
            "al-right",
            "right",
            cat.translate("dialogs.paragraph.tabAlignRight"),
        ),
        (
            "al-decimal",
            "decimal",
            cat.translate("dialogs.paragraph.tabAlignDecimal"),
        ),
        (
            "al-bar",
            "bar",
            cat.translate("dialogs.paragraph.tabAlignBar"),
        ),
    ];
    let mut align_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (suffix, val, label) in aligns {
        let w = weak.clone();
        align_row = align_row.child(
            icon_only_option_pill(
                SharedString::from(format!("{pfx}-{suffix}")),
                horizontal_align_icon(val),
                label,
                st.alignment == val,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    target.update_tabs(view, |t| t.alignment = val.to_owned());
                    cx.notify();
                });
            }),
        );
    }
    body.push(form_row(
        cat.translate("dialogs.paragraph.tabAlignment"),
        align_row,
        cx,
    ));

    let leaders = [
        (
            "ld-none",
            "none",
            cat.translate("dialogs.paragraph.tabNone"),
        ),
        (
            "ld-dot",
            "dot",
            cat.translate("dialogs.paragraph.tabLeaderDot"),
        ),
        (
            "ld-hyphen",
            "hyphen",
            cat.translate("dialogs.paragraph.tabLeaderHyphen"),
        ),
        (
            "ld-under",
            "underscore",
            cat.translate("dialogs.paragraph.tabLeaderUnderscore"),
        ),
    ];
    let mut leader_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (suffix, val, label) in leaders {
        let w = weak.clone();
        let id = SharedString::from(format!("{pfx}-{suffix}"));
        let selected = st.leader == val;
        let btn = match tab_leader_stroke_pattern(val) {
            None => icon_only_option_pill(id, IconName::Ban, label, selected, cx),
            Some(pattern) => painted_stroke_option_pill(id, pattern, label, selected, cx),
        };
        leader_row = leader_row.child(btn.on_click(move |_, _, app| {
            let _ = w.update(app, |view, cx| {
                target.update_tabs(view, |t| t.leader = val.to_owned());
                cx.notify();
            });
        }));
    }
    body.push(form_row(
        cat.translate("dialogs.paragraph.tabLeader"),
        leader_row,
        cx,
    ));

    let w_set = weak.clone();
    let w_rm = weak.clone();
    let w_clr = weak.clone();
    let stop_actions = h_flex()
        .flex_row_dir(cx)
        .gap_2()
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-set-btn")),
                IconName::Plus,
                cat.translate("dialogs.paragraph.tabAdd"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_set.update(app, |view, cx| {
                    let c = rocx_i18n::catalog(view.state.session.locale());
                    let mut next_pos: Option<String> = None;
                    let mut err_out: Option<String> = None;
                    target.update_tabs(view, |t| match t.set_or_add_stop(c) {
                        Ok(()) => next_pos = Some(t.position_pt_text.clone()),
                        Err(err) => err_out = Some(err),
                    });
                    if let Some(pos_text) = next_pos {
                        view.dialog_host
                            .set_input_text(pos_key, &pos_text, window, cx);
                    } else if let Some(err) = err_out {
                        view.dialog_host.paragraph.validation_error = Some(err);
                    }
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-rm-btn")),
                IconName::Trash,
                cat.translate("dialogs.paragraph.tabRemove"),
                false,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_rm.update(app, |view, cx| {
                    target.update_tabs(view, TabsDialogState::remove_selected);
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-clear-btn")),
                IconName::Eraser,
                cat.translate("dialogs.paragraph.tabClearAll"),
                false,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_clr.update(app, |view, cx| {
                    target.update_tabs(view, TabsDialogState::clear_all);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
    body.push(stop_actions);
    body.push(build_paragraph_tabs_list_section(target, st, weak, cat, cx));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BordersEditorTarget {
    BordersDialog,
    ParagraphBorders,
}

impl BordersEditorTarget {
    const fn keys(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::BordersDialog => ("borders.width", "borders.color", "borders.shading"),
            Self::ParagraphBorders => ("para.bdr_width", "para.bdr_color", "para.bdr_shading"),
        }
    }

    const fn prefix(self) -> &'static str {
        match self {
            Self::BordersDialog => "bdr",
            Self::ParagraphBorders => "para-bdr",
        }
    }

    const fn color_selector_id(self) -> &'static str {
        match self {
            Self::BordersDialog => "borders-color-selector",
            Self::ParagraphBorders => "para-bdr-color-selector",
        }
    }

    const fn shading_selector_id(self) -> &'static str {
        match self {
            Self::BordersDialog => "borders-shading-selector",
            Self::ParagraphBorders => "para-bdr-shading-selector",
        }
    }

    const fn return_dialog(self) -> ActiveDialog {
        match self {
            Self::BordersDialog => ActiveDialog::BordersAndShading,
            Self::ParagraphBorders => ActiveDialog::Paragraph,
        }
    }

    const fn state(self, host: &super::DialogHost) -> &BordersShadingDialogState {
        match self {
            Self::BordersDialog => &host.borders,
            Self::ParagraphBorders => &host.paragraph.borders,
        }
    }

    fn update_borders(
        self,
        view: &mut AppWorkspaceView,
        f: impl FnOnce(&mut BordersShadingDialogState),
    ) {
        match self {
            Self::BordersDialog => f(&mut view.dialog_host.borders),
            Self::ParagraphBorders => {
                f(&mut view.dialog_host.paragraph.borders);
                view.dialog_host.paragraph.borders_dirty = true;
            }
        }
    }
}

pub(super) fn build_borders_shading_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.borders;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items = Vec::new();
    build_borders_editor_fields(
        BordersEditorTarget::BordersDialog,
        ws,
        weak.clone(),
        cat,
        cx,
        &mut form_items,
    );
    form_items.push(render_borders_live_preview(st, cat, cx));
    body.push(scrollable_dialog_body("borders-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.borders.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.borders.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_borders_editor_fields(
    target: BordersEditorTarget,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let host = &ws.dialog_host;
    let st = target.state(host);
    let pfx = target.prefix();
    let (width_key, color_key, shading_key) = target.keys();

    let edge_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(build_border_edge_toggles(target, st, weak.clone(), cat, cx))
        .into_any_element();
    body.push(form_row(
        cat.translate("tableDialog.borderScope"),
        edge_row,
        cx,
    ));

    let st_row = render_border_style_pills(
        &format!("{pfx}-st"),
        &st.border_style,
        move |val, view, _| {
            target.update_borders(view, |b| b.border_style = val.to_owned());
        },
        cat,
        cx,
        &weak,
    );
    body.push(form_row(
        cat.translate("table.borders.styleAriaLabel"),
        st_row,
        cx,
    ));

    let w_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .items_center()
        .child(render_border_width_preset_dropdown(
            SharedString::from(format!("{pfx}-w-dd")),
            st.width_eighths_pt,
            move |eighths, view, window, cx| {
                target.update_borders(view, |b| b.width_eighths_pt = eighths);
                let formatted = format_length(f64::from(eighths) / 8.0, LengthUnit::Pt);
                view.dialog_host
                    .set_input_text(width_key, &formatted, window, cx);
            },
            cat,
            cx,
            weak.clone(),
        ))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: width_key,
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 0.25,
                    min_pt: 0.25,
                    max_pt: 12.0,
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_row(cat.translate("table.borderWidth"), w_row, cx));

    let w_b_col_sel = weak.clone();
    let w_b_col_more = weak.clone();
    let cur_b_col = st.color_hex.clone();
    let c1 = form_row(
        cat.translate("table.borderColor"),
        h_flex()
            .flex_row_dir(cx)
            .gap_1p5()
            .items_center()
            .child(render_dialog_color_selector(
                target.color_selector_id(),
                &st.color_hex,
                text_color_swatches(),
                cat,
                move |hex, window, app| {
                    let _ = w_b_col_sel.update(app, |view, cx| {
                        target.update_borders(view, |b| b.color_hex = hex.clone());
                        view.dialog_host.set_input_text(color_key, &hex, window, cx);
                        cx.notify();
                    });
                },
                move |window, app| {
                    let initial = cur_b_col.clone();
                    let _ = w_b_col_more.update(app, |view, cx| {
                        let ret = target.return_dialog();
                        view.dialog_host.pending_preserve_dialog = Some(ret);
                        view.open_color_picker_dialog(
                            ColorPickerTarget::DialogField {
                                return_dialog: ret,
                                field_key: color_key,
                            },
                            Some(initial),
                            window,
                            cx,
                        );
                    });
                },
                cx,
            ))
            .child(input_control(host, color_key, 98.0))
            .into_any_element(),
        cx,
    );
    let w_b_shd_sel = weak.clone();
    let w_b_shd_more = weak;
    let cur_b_shd = st.shading_fill_hex.clone();
    let c2 = form_row(
        cat.translate("desktop.paragraphShading"),
        h_flex()
            .flex_row_dir(cx)
            .gap_1p5()
            .items_center()
            .child(render_dialog_color_selector(
                target.shading_selector_id(),
                &st.shading_fill_hex,
                shading_color_swatches(),
                cat,
                move |hex, window, app| {
                    let _ = w_b_shd_sel.update(app, |view, cx| {
                        target.update_borders(view, |b| b.shading_fill_hex = hex.clone());
                        view.dialog_host
                            .set_input_text(shading_key, &hex, window, cx);
                        cx.notify();
                    });
                },
                move |window, app| {
                    let initial = cur_b_shd.clone();
                    let _ = w_b_shd_more.update(app, |view, cx| {
                        let ret = target.return_dialog();
                        view.dialog_host.pending_preserve_dialog = Some(ret);
                        view.open_color_picker_dialog(
                            ColorPickerTarget::DialogField {
                                return_dialog: ret,
                                field_key: shading_key,
                            },
                            Some(initial),
                            window,
                            cx,
                        );
                    });
                },
                cx,
            ))
            .child(input_control(host, shading_key, 98.0))
            .into_any_element(),
        cx,
    );
    body.push(c1);
    body.push(c2);
}

fn build_border_edge_toggles(
    target: BordersEditorTarget,
    st: &BordersShadingDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w1 = weak.clone();
    let w2 = weak.clone();
    let w3 = weak.clone();
    let w4 = weak;
    let pfx = target.prefix();
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(render_checkbox_line(
            SharedString::from(format!("{pfx}-top")),
            cat.translate("dialogs.pageSetup.top"),
            st.top,
            move |v, _, app| {
                let _ = w1.update(app, |view, cx| {
                    target.update_borders(view, |b| b.top = *v);
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            SharedString::from(format!("{pfx}-bot")),
            cat.translate("dialogs.pageSetup.bottom"),
            st.bottom,
            move |v, _, app| {
                let _ = w2.update(app, |view, cx| {
                    target.update_borders(view, |b| b.bottom = *v);
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            SharedString::from(format!("{pfx}-left")),
            cat.translate("dialogs.pageSetup.left"),
            st.left,
            move |v, _, app| {
                let _ = w3.update(app, |view, cx| {
                    target.update_borders(view, |b| b.left = *v);
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            SharedString::from(format!("{pfx}-right")),
            cat.translate("dialogs.pageSetup.right"),
            st.right,
            move |v, _, app| {
                let _ = w4.update(app, |view, cx| {
                    target.update_borders(view, |b| b.right = *v);
                    cx.notify();
                });
            },
        ))
        .into_any_element()
}

pub(crate) fn orientation_icon(orientation: &str) -> IconName {
    if orientation == "landscape" {
        IconName::RectangleHorizontal
    } else {
        IconName::RectangleVertical
    }
}

fn strip_trailing_paren_dimensions(label: &str) -> &str {
    let trimmed = label.trim();
    if let Some(stripped) = trimmed.strip_suffix(')')
        && let Some(idx) = stripped.rfind('(')
    {
        return stripped[..idx].trim_end();
    }
    if let Some(stripped) = trimmed.strip_suffix('）')
        && let Some(idx) = stripped.rfind('（')
    {
        return stripped[..idx].trim_end();
    }
    trimmed
}

pub(crate) fn paper_format_option_label(
    spec: &PaperFormatSpec,
    unit: LengthUnit,
    cat: &Catalog,
) -> String {
    let key = format!("dialogs.pageSetup.pageSizes.{}", spec.id);
    let translated = cat.translate(&key);
    let base_name = strip_trailing_paren_dimensions(&translated);
    let w_str = format_length(f64::from(spec.width_twips) / TWIPS_PER_PT, unit);
    let h_str = format_length(f64::from(spec.height_twips) / TWIPS_PER_PT, unit);
    format!("{base_name} ({w_str} × {h_str})")
}

pub(crate) fn paper_format_dropdown_options(
    st: &PageSetupDialogState,
    cat: &Catalog,
) -> (Vec<&'static str>, Vec<String>, usize) {
    let unit = st.unit();
    let mut ids = Vec::with_capacity(PAPER_FORMATS.len() + 1);
    let mut labels = Vec::with_capacity(PAPER_FORMATS.len() + 1);
    for spec in PAPER_FORMATS {
        ids.push(spec.id);
        labels.push(paper_format_option_label(spec, unit, cat));
    }
    ids.push("custom");
    labels.push(cat.translate("dialogs.pageSetup.custom"));
    let selected_idx = ids
        .iter()
        .position(|id| *id == st.preset.as_str())
        .unwrap_or_else(|| ids.len().saturating_sub(1));
    (ids, labels, selected_idx)
}

fn orientation_radio_option(id: &'static str, orientation: &str, label: String, cx: &App) -> Radio {
    Radio::new(id).accessibility_label(label.clone()).child(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_1p5()
            .line_height(gpui_kit::relative(1.4))
            .child(lucide_15_icon(orientation_icon(orientation)))
            .child(label),
    )
}

pub(super) fn build_page_setup_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.page_setup;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items = Vec::new();

    let (preset_ids, preset_labels, selected_preset_idx) = paper_format_dropdown_options(st, cat);
    let w_preset = weak.clone();
    let size_selector = render_dropdown_index_selector(
        "ps-size-dd",
        &preset_labels,
        Some(selected_preset_idx),
        260.0,
        move |idx, window, app| {
            if let Some(&val) = preset_ids.get(idx) {
                let _ = w_preset.update(app, |view, cx| {
                    view.dialog_host.page_setup.select_preset(val);
                    let w_str = view.dialog_host.page_setup.width_in_text.clone();
                    let h_str = view.dialog_host.page_setup.height_in_text.clone();
                    view.dialog_host
                        .set_input_text("page.width", &w_str, window, cx);
                    view.dialog_host
                        .set_input_text("page.height", &h_str, window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    );
    form_items.push(form_row(
        cat.translate("dialogs.pageSetup.sizeLabel"),
        size_selector,
        cx,
    ));

    let w_or = weak.clone();
    let orient_idx = usize::from(st.orientation == "landscape");
    let orient_radio = RadioGroup::horizontal("ps-orient")
        .selected_index(Some(orient_idx))
        .children([
            orientation_radio_option(
                "ps-port",
                "portrait",
                cat.translate("dialogs.pageSetup.portrait"),
                cx,
            ),
            orientation_radio_option(
                "ps-land",
                "landscape",
                cat.translate("dialogs.pageSetup.landscape"),
                cx,
            ),
        ])
        .on_change(move |idx, window, app| {
            let _ = w_or.update(app, |view, cx| {
                let next = if *idx == 1 { "landscape" } else { "portrait" };
                view.dialog_host.page_setup.select_orientation(next);
                let w_str = view.dialog_host.page_setup.width_in_text.clone();
                let h_str = view.dialog_host.page_setup.height_in_text.clone();
                view.dialog_host
                    .set_input_text("page.width", &w_str, window, cx);
                view.dialog_host
                    .set_input_text("page.height", &h_str, window, cx);
                cx.notify();
            });
        })
        .into_any_element();
    form_items.push(form_row(
        cat.translate("dialogs.pageSetup.orientation"),
        orient_radio,
        cx,
    ));

    let page_sys = st.measurement_system;
    let page_step = default_length_step_pt(page_sys);
    let page_size_kind = StepperValueKind::LengthPt {
        step_pt: page_step,
        min_pt: 72.0,
        max_pt: 1584.0,
    };
    let margin_kind = StepperValueKind::LengthPt {
        step_pt: page_step,
        min_pt: 0.0,
        max_pt: 720.0,
    };

    form_items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.imageProperties.widthLabel"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.width",
                    kind: page_size_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.imageProperties.heightLabel"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.height",
                    kind: page_size_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    form_items.push(section_heading(
        cat.translate("dialogs.pageSetup.margins"),
        cx,
    ));
    form_items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.top"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.m_top",
                    kind: margin_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.bottom"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.m_bottom",
                    kind: margin_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    form_items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.left"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.m_left",
                    kind: margin_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.right"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.m_right",
                    kind: margin_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    form_items.extend(build_page_setup_layout_section(
        st,
        host,
        weak.clone(),
        cat,
        cx,
    ));
    form_items.extend(build_page_setup_columns_section(
        st,
        host,
        weak.clone(),
        cat,
        cx,
    ));
    form_items.push(render_page_setup_live_preview(st, cat, cx));
    body.push(scrollable_dialog_body("pagesetup-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.page_setup.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.page_setup.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_page_setup_layout_section(
    st: &PageSetupDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    rows.push(section_heading(
        cat.translate("dialogs.pageSetup.layoutSection"),
        cx,
    ));
    let w_mm = weak.clone();
    let w_rtl = weak.clone();
    let page_sys = st.measurement_system;
    let gutter_kind = StepperValueKind::LengthPt {
        step_pt: default_length_step_pt(page_sys),
        min_pt: 0.0,
        max_pt: 720.0,
    };
    rows.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.gutter"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.gutter",
                    kind: gutter_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        v_flex()
            .gap_1p5()
            .child(render_checkbox_line(
                "ps-mirror-margins",
                cat.translate("dialogs.pageSetup.mirrorMargins"),
                st.mirror_margins,
                move |v, _, app| {
                    let _ = w_mm.update(app, |view, cx| {
                        view.dialog_host.page_setup.mirror_margins = *v;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "ps-rtl-gutter",
                cat.translate("dialogs.pageSetup.rtlGutter"),
                st.rtl_gutter,
                move |v, _, app| {
                    let _ = w_rtl.update(app, |view, cx| {
                        view.dialog_host.page_setup.rtl_gutter = *v;
                        cx.notify();
                    });
                },
            ))
            .into_any_element(),
        cx,
    ));

    let valigns = [
        ("top", cat.translate("tableAdvanced.top")),
        ("center", cat.translate("tableAdvanced.middle")),
        ("both", cat.translate("dialogs.pageSetup.valignJustified")),
        ("bottom", cat.translate("tableAdvanced.bottom")),
    ];
    let selected_va: &'static str = ["top", "center", "both", "bottom"]
        .into_iter()
        .find(|&v| v == st.vertical_align)
        .unwrap_or("");
    let w_va = weak.clone();
    let va_radio = render_radio_selector(
        "ps-valign-radio",
        &valigns,
        selected_va,
        true,
        move |val, _, app| {
            let _ = w_va.update(app, |view, cx| {
                view.dialog_host.page_setup.vertical_align = val.to_owned();
                cx.notify();
            });
        },
        cx,
    );
    rows.push(form_row(
        cat.translate("dialogs.pageSetup.verticalAlignment"),
        va_radio,
        cx,
    ));
    rows
}

fn build_page_setup_columns_section(
    st: &PageSetupDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    rows.push(section_heading(
        cat.translate("dialogs.pageSetup.columnsSection"),
        cx,
    ));
    let page_sys = st.measurement_system;
    rows.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.columnCount"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.cols_count",
                    kind: StepperValueKind::Integer {
                        step: 1,
                        min: 1,
                        max: 45,
                    },
                    system: page_sys,
                    width_px: 140.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.columnSpacing"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.cols_space",
                    kind: StepperValueKind::LengthPt {
                        step_pt: default_length_step_pt(page_sys),
                        min_pt: 0.0,
                        max_pt: 720.0,
                    },
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    rows.push(render_checkbox_line(
        "ps-cols-sep",
        cat.translate("dialogs.pageSetup.columnLineBetween"),
        st.columns_separator,
        move |v, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.page_setup.columns_separator = *v;
                cx.notify();
            });
        },
    ));
    rows
}

pub(super) fn build_page_borders_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.page_borders;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(form_row(
        cat.translate("dialogs.watermark.preset"),
        build_page_borders_presets_row(st, weak.clone(), cat, cx),
        cx,
    ));
    body.push(form_row(
        cat.translate("tableDialog.borderScope"),
        build_page_borders_edge_row(st, weak.clone(), cat, cx),
        cx,
    ));
    body.extend(build_page_borders_style_and_width(
        st,
        host,
        weak.clone(),
        cat,
        cx,
    ));
    body.extend(build_page_borders_options_rows(
        st,
        host,
        weak.clone(),
        cat,
        cx,
    ));
    body.push(render_page_borders_live_preview(st, cat, cx));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.page_borders.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.page_borders.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_page_borders_presets_row(
    st: &PageBordersDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let all_on = st.top && st.bottom && st.left && st.right;
    let none_on = !st.top && !st.bottom && !st.left && !st.right;
    let active_preset = if none_on {
        "none"
    } else if all_on && st.z_order == "back" {
        "shadow"
    } else if all_on {
        "box"
    } else {
        ""
    };
    let presets = [
        ("none", cat.translate("dialogs.paragraph.specialNone")),
        ("box", cat.translate("dialogs.pageBorders.box")),
        ("shadow", cat.translate("dialogs.pageBorders.shadow")),
    ];
    render_radio_selector(
        "pb-pre-radio",
        &presets,
        active_preset,
        true,
        move |preset, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.page_borders.apply_preset(preset);
                cx.notify();
            });
        },
        cx,
    )
}

fn build_page_borders_edge_row(
    st: &PageBordersDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w1 = weak.clone();
    let w2 = weak.clone();
    let w3 = weak.clone();
    let w4 = weak;
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(render_checkbox_line(
            "pb-top",
            cat.translate("dialogs.pageSetup.top"),
            st.top,
            move |v, _, app| {
                let _ = w1.update(app, |view, cx| {
                    view.dialog_host.page_borders.top = *v;
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "pb-bot",
            cat.translate("dialogs.pageSetup.bottom"),
            st.bottom,
            move |v, _, app| {
                let _ = w2.update(app, |view, cx| {
                    view.dialog_host.page_borders.bottom = *v;
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "pb-left",
            cat.translate("dialogs.pageSetup.left"),
            st.left,
            move |v, _, app| {
                let _ = w3.update(app, |view, cx| {
                    view.dialog_host.page_borders.left = *v;
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "pb-right",
            cat.translate("dialogs.pageSetup.right"),
            st.right,
            move |v, _, app| {
                let _ = w4.update(app, |view, cx| {
                    view.dialog_host.page_borders.right = *v;
                    cx.notify();
                });
            },
        ))
        .into_any_element()
}

fn build_page_borders_style_and_width(
    st: &PageBordersDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st_row = render_border_style_pills(
        "pb-st",
        &st.border_style,
        |val, view, _| {
            view.dialog_host.page_borders.border_style = val.to_owned();
        },
        cat,
        cx,
        &weak,
    );

    let w_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .items_center()
        .child(render_border_width_preset_dropdown(
            "pb-w-dd",
            st.width_eighths_pt,
            |eighths, view, window, cx| {
                view.dialog_host.page_borders.width_eighths_pt = eighths;
                let formatted = format_length(f64::from(eighths) / 8.0, LengthUnit::Pt);
                view.dialog_host
                    .set_input_text("page_borders.width", &formatted, window, cx);
            },
            cat,
            cx,
            weak.clone(),
        ))
        .child(render_numeric_stepper(
            host,
            weak,
            NumericStepperConfig {
                key: "page_borders.width",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 0.25,
                    min_pt: 0.25,
                    max_pt: 12.0,
                },
                system: MeasurementSystem::Metric,
                width_px: 136.0,
                cat,
            },
            cx,
        ))
        .into_any_element();

    vec![
        form_row(cat.translate("table.borders.styleAriaLabel"), st_row, cx),
        form_row(cat.translate("table.borderWidth"), w_row, cx),
    ]
}

fn build_page_borders_options_rows(
    st: &PageBordersDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let w_pb_col_sel = weak.clone();
    let w_pb_col_more = weak.clone();
    let cur_pb_col = st.color_hex.clone();
    let c1 = form_row(
        cat.translate("table.borderColor"),
        h_flex()
            .flex_row_dir(cx)
            .gap_1p5()
            .items_center()
            .child(render_dialog_color_selector(
                "page-borders-color-selector",
                &st.color_hex,
                text_color_swatches(),
                cat,
                move |hex, window, app| {
                    let _ = w_pb_col_sel.update(app, |view, cx| {
                        view.dialog_host.page_borders.color_hex = hex.clone();
                        view.dialog_host
                            .set_input_text("page_borders.color", &hex, window, cx);
                        cx.notify();
                    });
                },
                move |window, app| {
                    let initial = cur_pb_col.clone();
                    let _ = w_pb_col_more.update(app, |view, cx| {
                        view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::PageBorders);
                        view.open_color_picker_dialog(
                            ColorPickerTarget::DialogField {
                                return_dialog: ActiveDialog::PageBorders,
                                field_key: "page_borders.color",
                            },
                            Some(initial),
                            window,
                            cx,
                        );
                    });
                },
                cx,
            ))
            .child(input_control(host, "page_borders.color", 98.0))
            .into_any_element(),
        cx,
    );
    let c2 = form_row(
        cat.translate("dialogs.pageBorders.distanceFromEdge"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "page_borders.space",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 1.0,
                    min_pt: 0.0,
                    max_pt: 31.0,
                },
                system: MeasurementSystem::Metric,
                width_px: 144.0,
                cat,
            },
            cx,
        ),
        cx,
    );

    let offsets = [
        ("page", cat.translate("dialogs.pageBorders.measureFromPage")),
        ("text", cat.translate("dialogs.pageBorders.measureFromText")),
    ];
    let selected_off = offsets
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.offset_from)
        .unwrap_or("page");
    let w_off = weak.clone();
    let off_row = render_radio_selector(
        "pb-off-radio",
        &offsets,
        selected_off,
        true,
        move |val, _, app| {
            let _ = w_off.update(app, |view, cx| {
                view.dialog_host.page_borders.offset_from = val.to_owned();
                cx.notify();
            });
        },
        cx,
    );

    let displays = [
        ("allPages", cat.translate("dialogs.pageBorders.allPages")),
        (
            "firstPage",
            cat.translate("dialogs.pageBorders.firstPageOnly"),
        ),
        (
            "notFirstPage",
            cat.translate("dialogs.pageBorders.notFirstPage"),
        ),
    ];
    let selected_disp = displays
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.display)
        .unwrap_or("allPages");
    let disp_row = render_dropdown_selector(
        "pb-disp-dd",
        &displays,
        selected_disp,
        180.0,
        move |val, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.page_borders.display = val.to_owned();
                cx.notify();
            });
        },
        cx,
    );

    vec![
        form_grid_pair(c1, c2, cx),
        form_row(
            cat.translate("dialogs.pageBorders.measureFrom"),
            off_row,
            cx,
        ),
        form_row(cat.translate("dialogs.pageBorders.display"), disp_row, cx),
    ]
}

fn push_insert_table_controls(
    body: &mut Vec<AnyElement>,
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    sys: MeasurementSystem,
    cat: &Catalog,
    cx: &App,
) {
    let host = &ws.dialog_host;
    let st = &host.insert_table;
    body.push(section_heading(
        cat.translate("dialogs.insertTable.dialogTitle"),
        cx,
    ));
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.insertTable.columns"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "table.insert_cols",
                    kind: StepperValueKind::Integer {
                        step: 1,
                        min: 1,
                        max: 32,
                    },
                    system: sys,
                    width_px: 120.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.insertTable.rows"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "table.insert_rows",
                    kind: StepperValueKind::Integer {
                        step: 1,
                        min: 1,
                        max: 64,
                    },
                    system: sys,
                    width_px: 120.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    body.push(section_heading(
        cat.translate("tableAdvanced.preferredWidth"),
        cx,
    ));
    let size_opts = [
        (
            InsertTableSizeMode::AutoFitWindow,
            cat.translate("tableAdvanced.autoFit"),
        ),
        (
            InsertTableSizeMode::FixedWidth,
            cat.translate("tableAdvanced.measureMeasure"),
        ),
    ];
    let w_size = weak.clone();
    let size_radio = render_radio_selector(
        "instbl-size-radio",
        &size_opts,
        st.size_mode,
        true,
        move |mode, _, app| {
            let _ = w_size.update(app, |view, cx| {
                view.dialog_host.insert_table.size_mode = mode;
                view.dialog_host.insert_table_error = None;
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("tableSidebar.width"),
        size_radio,
        cx,
    ));
    if st.size_mode == InsertTableSizeMode::FixedWidth {
        let width_unit = st.measurement_system.default_length_unit();
        body.push(form_row(
            cat.translate("tableAdvanced.measureMeasure"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "table.insert_width",
                    kind: StepperValueKind::LengthInUnit {
                        unit: width_unit,
                        step_pt: default_length_step_pt(st.measurement_system),
                        min_pt: 36.0,
                        max_pt: 2160.0,
                    },
                    system: st.measurement_system,
                    width_px: 150.0,
                    cat,
                },
                cx,
            ),
            cx,
        ));
    }

    let align_opts = [
        ("left", cat.translate("tableAdvanced.alignTableLeft")),
        ("center", cat.translate("tableAdvanced.alignTableCenter")),
        ("right", cat.translate("tableAdvanced.alignTableRight")),
    ];
    let mut align_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (val, label) in align_opts {
        let w = weak.clone();
        align_row = align_row.child(
            icon_only_option_pill(
                SharedString::from(format!("instbl-align-{val}")),
                horizontal_align_icon(val),
                label,
                st.alignment == val,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.insert_table.alignment = val.to_owned();
                    view.dialog_host.insert_table_error = None;
                    cx.notify();
                });
            }),
        );
    }
    body.push(form_row(
        cat.translate("tableSidebar.alignment"),
        align_row,
        cx,
    ));

    body.push(section_heading(cat.translate("tableSidebar.borders"), cx));
    let preset_opts = [
        (
            InsertTableBorderPreset::All,
            "all",
            cat.translate("table.borders.all"),
        ),
        (
            InsertTableBorderPreset::Box,
            "box",
            cat.translate("table.borders.outside"),
        ),
        (
            InsertTableBorderPreset::None,
            "none",
            cat.translate("table.borders.none"),
        ),
    ];
    let mut preset_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (preset, id_suffix, label) in preset_opts {
        let w = weak.clone();
        preset_row = preset_row.child(
            icon_only_option_pill(
                SharedString::from(format!("instbl-bdr-{id_suffix}")),
                insert_table_border_preset_icon(preset),
                label,
                st.border_preset == preset,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.insert_table.border_preset = preset;
                    view.dialog_host.insert_table_error = None;
                    cx.notify();
                });
            }),
        );
    }
    body.push(form_row(
        cat.translate("tableSidebar.borders"),
        preset_row,
        cx,
    ));

    if st.border_preset != InsertTableBorderPreset::None {
        let style_row = render_border_style_pills(
            "instbl-bstyle",
            &st.border_style,
            |val, view, _| {
                view.dialog_host.insert_table.border_style = val.to_owned();
                view.dialog_host.insert_table_error = None;
            },
            cat,
            cx,
            weak,
        );
        body.push(form_row(cat.translate("table.borderStyle"), style_row, cx));

        let w_sel = weak.clone();
        let w_more = weak.clone();
        let cur_hex = st.border_color_hex.clone();
        body.push(form_row(
            cat.translate("table.borderColor"),
            render_dialog_color_selector(
                "instbl-bdr-color",
                &st.border_color_hex,
                text_color_swatches(),
                cat,
                move |hex, _, app| {
                    let _ = w_sel.update(app, |view, cx| {
                        view.dialog_host.insert_table.border_color_hex = hex;
                        view.dialog_host.insert_table_error = None;
                        cx.notify();
                    });
                },
                move |window, app| {
                    let initial = cur_hex.clone();
                    let _ = w_more.update(app, |view, cx| {
                        view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::InsertTable);
                        view.open_color_picker_dialog(
                            ColorPickerTarget::DialogField {
                                return_dialog: ActiveDialog::InsertTable,
                                field_key: "insert_table.border_color",
                            },
                            Some(initial),
                            window,
                            cx,
                        );
                    });
                },
                cx,
            ),
            cx,
        ));
    }
}

pub(super) fn build_insert_table_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let mut body = Vec::new();
    body.extend(error_banner(
        ws.dialog_host.insert_table_error.as_deref(),
        cx,
    ));
    let mut form_items = Vec::new();
    push_insert_table_controls(
        &mut form_items,
        ws,
        &weak,
        ws.state.measurement_system,
        cat,
        cx,
    );
    body.push(scrollable_dialog_body(
        "insert-table-body-scroll",
        form_items,
    ));
    let w_ins = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ins.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.insert_table.to_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.insert_table_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn render_h_align_pills(
    id_prefix: &'static str,
    selected: &str,
    cat: &Catalog,
    on_pick: impl Fn(&mut TablePropertiesDialogState, &'static str) + Clone + 'static,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let opts = [
        (
            "left",
            horizontal_align_icon("left"),
            cat.translate("dialogs.paragraph.alignLeft"),
        ),
        (
            "center",
            horizontal_align_icon("center"),
            cat.translate("dialogs.paragraph.alignCenter"),
        ),
        (
            "right",
            horizontal_align_icon("right"),
            cat.translate("dialogs.paragraph.alignRight"),
        ),
        (
            "both",
            horizontal_align_icon("both"),
            cat.translate("tableAdvanced.justify"),
        ),
    ];
    let selected_val = opts
        .iter()
        .map(|(v, _, _)| *v)
        .find(|&v| v == selected)
        .unwrap_or("");
    let w = weak.clone();
    render_radio_selector_with_icons(
        id_prefix,
        &opts,
        selected_val,
        true,
        move |val, _, app| {
            let _ = w.update(app, |view, cx| {
                on_pick(&mut view.dialog_host.table_props, val);
                cx.notify();
            });
        },
        cx,
    )
}

fn render_v_align_pills(
    id_prefix: &'static str,
    selected: &str,
    cat: &Catalog,
    on_pick: impl Fn(&mut TablePropertiesDialogState, &'static str) + Clone + 'static,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let opts = [
        (
            "top",
            vertical_align_icon("top"),
            cat.translate("tableAdvanced.top"),
        ),
        (
            "center",
            vertical_align_icon("center"),
            cat.translate("tableAdvanced.middle"),
        ),
        (
            "bottom",
            vertical_align_icon("bottom"),
            cat.translate("tableAdvanced.bottom"),
        ),
    ];
    let selected_val = opts
        .iter()
        .map(|(v, _, _)| *v)
        .find(|&v| v == selected)
        .unwrap_or("");
    let w = weak.clone();
    render_radio_selector_with_icons(
        id_prefix,
        &opts,
        selected_val,
        true,
        move |val, _, app| {
            let _ = w.update(app, |view, cx| {
                on_pick(&mut view.dialog_host.table_props, val);
                cx.notify();
            });
        },
        cx,
    )
}

fn render_measure_unit_pills(
    id_prefix: &'static str,
    selected: &str,
    cat: &Catalog,
    on_pick: impl Fn(&mut TablePropertiesDialogState, &'static str) + Clone + 'static,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let opts = [
        ("dxa", cat.translate("tableAdvanced.measureMeasure")),
        ("pct", cat.translate("tableAdvanced.measurePercent")),
    ];
    let selected_val = opts
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == selected)
        .unwrap_or("dxa");
    let w = weak.clone();
    render_dropdown_selector(
        id_prefix,
        &opts,
        selected_val,
        136.0,
        move |unit_val, _, app| {
            let _ = w.update(app, |view, cx| {
                on_pick(&mut view.dialog_host.table_props, unit_val);
                cx.notify();
            });
        },
        cx,
    )
}

fn table_length_stepper(
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    key: &'static str,
    sys: MeasurementSystem,
    width_px: f32,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    render_numeric_stepper(
        host,
        weak.clone(),
        NumericStepperConfig {
            key,
            kind: StepperValueKind::LengthPt {
                step_pt: default_length_step_pt(sys),
                min_pt: 0.0,
                max_pt: 1584.0,
            },
            system: sys,
            width_px,
            cat,
        },
        cx,
    )
}

fn build_table_adv_nav_rail(
    st: &TablePropertiesDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let entries = [
        (
            "nav-table",
            TableAdvancedTab::Table,
            cat.translate("tableAdvanced.tabTable"),
            true,
        ),
        (
            "nav-row",
            TableAdvancedTab::Row,
            cat.translate("tableAdvanced.tabRow"),
            true,
        ),
        (
            "nav-col",
            TableAdvancedTab::Column,
            cat.translate("tableAdvanced.tabColumn"),
            true,
        ),
        (
            "nav-cell",
            TableAdvancedTab::Cell,
            cat.translate("tableAdvanced.tabCell"),
            true,
        ),
        (
            "nav-borders",
            TableAdvancedTab::BordersAndBackground,
            cat.translate("tableAdvanced.tabBordersBackground"),
            true,
        ),
        (
            "nav-pos",
            TableAdvancedTab::TablePosition,
            cat.translate("tableAdvanced.tabPosition"),
            st.wrap_around,
        ),
        (
            "nav-wrap",
            TableAdvancedTab::TextWrapping,
            cat.translate("tableAdvanced.tabTextWrapping"),
            true,
        ),
        (
            "nav-alt",
            TableAdvancedTab::AlternativeText,
            cat.translate("tableAdvanced.tabAltText"),
            true,
        ),
    ];
    let mut rail = v_flex()
        .w(px(170.0))
        .flex_none()
        .gap_0p5()
        .p_1p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary);
    for (id, tab, label, enabled) in entries {
        let active = st.active_tab == tab;
        let bg = if active {
            cx.theme().primary
        } else {
            gpui_kit::transparent_black()
        };
        let fg = if !enabled {
            cx.theme().muted_foreground
        } else if active {
            cx.theme().primary_foreground
        } else {
            cx.theme().foreground
        };
        let w = weak.clone();
        let mut item = h_flex()
            .id(SharedString::from(id))
            .flex_row_dir(cx)
            .w_full()
            .items_center()
            .justify_flex_start()
            .px_2p5()
            .py_1p5()
            .rounded_sm()
            .bg(bg)
            .text_xs()
            .text_color(fg)
            .child(div().truncate().child(label));
        if enabled {
            item = item.cursor_pointer().on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.table_props.active_tab = tab;
                    cx.notify();
                });
            });
        } else {
            let tip: SharedString = format!(
                "{}: {}",
                cat.translate("tableAdvanced.tabTextWrapping"),
                cat.translate("tableAdvanced.wrapAround")
            )
            .into();
            item = item
                .opacity(0.6)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        }
        rail = rail.child(item);
    }
    rail.into_any_element()
}

fn build_table_adv_table_tab(
    st: &TablePropertiesDialogState,
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut items = vec![section_heading(
        cat.translate("tableAdvanced.tableSize"),
        cx,
    )];
    let w_pw = weak.clone();
    items.push(render_checkbox_line(
        "tbl-pref-w",
        cat.translate("tableAdvanced.preferredWidth"),
        st.table_width_enabled,
        move |checked, _, app| {
            let _ = w_pw.update(app, |view, cx| {
                view.dialog_host.table_props.table_width_enabled = *checked;
                view.dialog_host.table_props.advanced_table_dirty = true;
                cx.notify();
            });
        },
    ));
    let w_stepper = if st.table_width_enabled {
        table_length_stepper(
            host,
            weak,
            "table.width",
            st.measurement_system,
            130.0,
            cat,
            cx,
        )
    } else {
        input_control_disabled(host, "table.width", 130.0, true)
    };
    let w_unit = render_measure_unit_pills(
        "tbl-w-unit",
        &st.table_width_unit,
        cat,
        |tp, u| {
            tp.table_width_unit = u.to_owned();
            tp.advanced_table_dirty = true;
        },
        weak,
        cx,
    );
    items.push(form_grid_pair(
        form_row(cat.translate("tableDialog.tableWidth"), w_stepper, cx),
        form_row(cat.translate("tableAdvanced.measureIn"), w_unit, cx),
        cx,
    ));

    let aligns = [
        (
            "tbl-al-left",
            "left",
            cat.translate("tableAdvanced.alignTableLeft"),
        ),
        (
            "tbl-al-center",
            "center",
            cat.translate("tableAdvanced.alignTableCenter"),
        ),
        (
            "tbl-al-right",
            "right",
            cat.translate("tableAdvanced.alignTableRight"),
        ),
    ];
    let mut al_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (id, val, label) in aligns {
        let w = weak.clone();
        al_row = al_row.child(
            icon_only_option_pill(
                id,
                horizontal_align_icon(val),
                label,
                st.table_alignment == val,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.table_props.table_alignment = val.to_owned();
                    cx.notify();
                });
            }),
        );
    }
    items.push(form_row(
        cat.translate("tableAdvanced.tableAlignment"),
        al_row,
        cx,
    ));
    items.push(form_row(
        cat.translate("tableAdvanced.indentFromLeft"),
        table_length_stepper(
            host,
            weak,
            "table.indent",
            st.measurement_system,
            115.0,
            cat,
            cx,
        ),
        cx,
    ));

    let w_af = weak.clone();
    items.push(render_checkbox_line(
        "tbl-autofit",
        cat.translate("tableAdvanced.autoResizeToContent"),
        st.auto_fit,
        move |checked, _, app| {
            let _ = w_af.update(app, |view, cx| {
                view.dialog_host.table_props.auto_fit = *checked;
                view.dialog_host.table_props.advanced_table_dirty = true;
                cx.notify();
            });
        },
    ));
    let w_sp = weak.clone();
    items.push(form_grid_pair(
        render_checkbox_line(
            "tbl-spacing-on",
            cat.translate("tableAdvanced.allowCellSpacing"),
            st.cell_spacing_enabled,
            move |checked, _, app| {
                let _ = w_sp.update(app, |view, cx| {
                    view.dialog_host.table_props.cell_spacing_enabled = *checked;
                    view.dialog_host.table_props.advanced_table_dirty = true;
                    cx.notify();
                });
            },
        ),
        if st.cell_spacing_enabled {
            table_length_stepper(
                host,
                weak,
                "table.cell_spacing",
                st.measurement_system,
                115.0,
                cat,
                cx,
            )
        } else {
            input_control_disabled(host, "table.cell_spacing", 115.0, true)
        },
        cx,
    ));
    items.push(section_heading(
        cat.translate("tableAdvanced.defaultCellMargins"),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.marginTop"),
            table_length_stepper(
                host,
                weak,
                "table.def_mar_top",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.marginLeft"),
            table_length_stepper(
                host,
                weak,
                "table.def_mar_left",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.marginBottom"),
            table_length_stepper(
                host,
                weak,
                "table.def_mar_bottom",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.marginRight"),
            table_length_stepper(
                host,
                weak,
                "table.def_mar_right",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        cx,
    ));
    items
}

fn build_table_adv_row_tab(
    st: &TablePropertiesDialogState,
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let total_rows = st.row_ids.len().max(1);
    let cur_row = st.selected_row_index + 1;
    let w_prev = weak.clone();
    let w_next = weak.clone();
    let nav_row = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .child(section_heading(
            format!(
                "{} {cur_row} / {total_rows}",
                cat.translate("tableAdvanced.tabRow")
            ),
            cx,
        ))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1p5()
                .child(
                    Button::new("tbl-row-prev")
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::ChevronLeft))
                        .disabled(st.selected_row_index == 0)
                        .label(cat.translate("tableAdvanced.previousRow"))
                        .on_click(move |_, _, app| {
                            let _ = w_prev.update(app, |view, cx| {
                                let tp = &mut view.dialog_host.table_props;
                                tp.selected_row_index = tp.selected_row_index.saturating_sub(1);
                                tp.row_dirty = true;
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("tbl-row-next")
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::ChevronRight))
                        .disabled(st.selected_row_index + 1 >= total_rows)
                        .label(cat.translate("tableAdvanced.nextRow"))
                        .on_click(move |_, _, app| {
                            let _ = w_next.update(app, |view, cx| {
                                let tp = &mut view.dialog_host.table_props;
                                if tp.selected_row_index + 1 < tp.row_ids.len() {
                                    tp.selected_row_index += 1;
                                }
                                tp.row_dirty = true;
                                cx.notify();
                            });
                        }),
                ),
        )
        .into_any_element();

    let w_sh = weak.clone();
    let mut items = vec![
        nav_row,
        render_checkbox_line(
            "tbl-row-h-on",
            cat.translate("tableAdvanced.specifyHeight"),
            st.row_height_enabled,
            move |checked, _, app| {
                let _ = w_sh.update(app, |view, cx| {
                    view.dialog_host.table_props.row_height_enabled = *checked;
                    view.dialog_host.table_props.row_dirty = true;
                    cx.notify();
                });
            },
        ),
    ];
    let rh_ctrl = if st.row_height_enabled {
        table_length_stepper(
            host,
            weak,
            "table.row_height",
            st.measurement_system,
            120.0,
            cat,
            cx,
        )
    } else {
        input_control_disabled(host, "table.row_height", 120.0, true)
    };
    let rule_opts = [
        ("atLeast", cat.translate("tableAdvanced.heightAtLeast")),
        ("exact", cat.translate("tableAdvanced.heightExact")),
    ];
    let selected_rule = rule_opts
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.row_height_rule)
        .unwrap_or("atLeast");
    let w_rule = weak.clone();
    let rule_dd = render_dropdown_selector(
        "tbl-row-rule-dd",
        &rule_opts,
        selected_rule,
        140.0,
        move |rule_val, _, app| {
            let _ = w_rule.update(app, |view, cx| {
                view.dialog_host.table_props.row_height_rule = rule_val.to_owned();
                view.dialog_host.table_props.row_dirty = true;
                cx.notify();
            });
        },
        cx,
    );
    items.push(form_grid_pair(
        form_row(cat.translate("tableAdvanced.rowHeight"), rh_ctrl, cx),
        form_row(cat.translate("tableAdvanced.rowHeightIs"), rule_dd, cx),
        cx,
    ));

    let w_brk = weak.clone();
    items.push(render_checkbox_line(
        "tbl-row-break",
        cat.translate("tableAdvanced.allowBreakAcrossPages"),
        st.row_allow_break,
        move |checked, _, app| {
            let _ = w_brk.update(app, |view, cx| {
                view.dialog_host.table_props.row_allow_break = *checked;
                view.dialog_host.table_props.row_dirty = true;
                cx.notify();
            });
        },
    ));
    let w_hdr = weak.clone();
    items.push(render_checkbox_line(
        "tbl-hdr-repeat",
        cat.translate("tableDialog.headerRowRepeat"),
        st.header_row_repeat,
        move |checked, _, app| {
            let _ = w_hdr.update(app, |view, cx| {
                view.dialog_host.table_props.header_row_repeat = *checked;
                view.dialog_host.table_props.row_dirty = true;
                cx.notify();
            });
        },
    ));
    items.push(form_row(
        cat.translate("tableAdvanced.horizontalAlignment"),
        render_h_align_pills(
            "row-ha",
            &st.row_h_align,
            cat,
            |tp, v| {
                tp.row_h_align = v.to_owned();
                tp.row_dirty = true;
            },
            weak,
            cx,
        ),
        cx,
    ));
    items.push(form_row(
        cat.translate("tableAdvanced.verticalAlignment"),
        render_v_align_pills(
            "row-va",
            &st.row_v_align,
            cat,
            |tp, v| {
                tp.row_v_align = v.to_owned();
                tp.row_dirty = true;
            },
            weak,
            cx,
        ),
        cx,
    ));
    items
}

fn build_table_adv_col_tab(
    st: &TablePropertiesDialogState,
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let total_cols = st.column_count.max(1);
    let cur_col = st.selected_col_index + 1;
    let w_prev = weak.clone();
    let w_next = weak.clone();
    let nav_col = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .child(section_heading(
            format!(
                "{} {cur_col} / {total_cols}",
                cat.translate("tableAdvanced.tabColumn")
            ),
            cx,
        ))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1p5()
                .child(
                    Button::new("tbl-col-prev")
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::ChevronLeft))
                        .disabled(st.selected_col_index == 0)
                        .label(cat.translate("tableAdvanced.previousColumn"))
                        .on_click(move |_, _, app| {
                            let _ = w_prev.update(app, |view, cx| {
                                let tp = &mut view.dialog_host.table_props;
                                tp.selected_col_index = tp.selected_col_index.saturating_sub(1);
                                tp.col_dirty = true;
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("tbl-col-next")
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::ChevronRight))
                        .disabled(st.selected_col_index + 1 >= total_cols)
                        .label(cat.translate("tableAdvanced.nextColumn"))
                        .on_click(move |_, _, app| {
                            let _ = w_next.update(app, |view, cx| {
                                let tp = &mut view.dialog_host.table_props;
                                if tp.selected_col_index + 1 < tp.column_count {
                                    tp.selected_col_index += 1;
                                }
                                tp.col_dirty = true;
                                cx.notify();
                            });
                        }),
                ),
        )
        .into_any_element();

    let w_cw = weak.clone();
    let mut items = vec![
        nav_col,
        render_checkbox_line(
            "tbl-col-w-on",
            cat.translate("tableAdvanced.preferredWidth"),
            st.col_width_enabled,
            move |checked, _, app| {
                let _ = w_cw.update(app, |view, cx| {
                    view.dialog_host.table_props.col_width_enabled = *checked;
                    view.dialog_host.table_props.col_dirty = true;
                    cx.notify();
                });
            },
        ),
    ];
    let cw_ctrl = if st.col_width_enabled {
        table_length_stepper(
            host,
            weak,
            "table.col_width",
            st.measurement_system,
            120.0,
            cat,
            cx,
        )
    } else {
        input_control_disabled(host, "table.col_width", 120.0, true)
    };
    let cw_unit = render_measure_unit_pills(
        "col-w-unit",
        &st.col_width_unit,
        cat,
        |tp, u| {
            tp.col_width_unit = u.to_owned();
            tp.col_dirty = true;
        },
        weak,
        cx,
    );
    items.push(form_grid_pair(
        form_row(cat.translate("tableAdvanced.preferredWidth"), cw_ctrl, cx),
        form_row(cat.translate("tableAdvanced.measureIn"), cw_unit, cx),
        cx,
    ));
    if st.column_count > 0 {
        items.push(form_row(
            cat.translate("tableDialog.columnWidths"),
            input_control(host, "table.col_widths", 320.0),
            cx,
        ));
    }
    items.push(form_row(
        cat.translate("tableAdvanced.horizontalAlignment"),
        render_h_align_pills(
            "col-ha",
            &st.col_h_align,
            cat,
            |tp, v| {
                tp.col_h_align = v.to_owned();
                tp.col_dirty = true;
            },
            weak,
            cx,
        ),
        cx,
    ));
    items.push(form_row(
        cat.translate("tableAdvanced.verticalAlignment"),
        render_v_align_pills(
            "col-va",
            &st.col_v_align,
            cat,
            |tp, v| {
                tp.col_v_align = v.to_owned();
                tp.col_dirty = true;
            },
            weak,
            cx,
        ),
        cx,
    ));
    items
}

fn build_table_adv_cell_tab(
    st: &TablePropertiesDialogState,
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut items = vec![section_heading(cat.translate("tableAdvanced.cellSize"), cx)];
    let w_cw = weak.clone();
    items.push(render_checkbox_line(
        "tbl-cell-w-on",
        cat.translate("tableAdvanced.preferredWidth"),
        st.cell_width_enabled,
        move |checked, _, app| {
            let _ = w_cw.update(app, |view, cx| {
                view.dialog_host.table_props.cell_width_enabled = *checked;
                view.dialog_host.table_props.cell_dirty = true;
                cx.notify();
            });
        },
    ));
    let cell_w_ctrl = if st.cell_width_enabled {
        table_length_stepper(
            host,
            weak,
            "table.cell_width",
            st.measurement_system,
            120.0,
            cat,
            cx,
        )
    } else {
        input_control_disabled(host, "table.cell_width", 120.0, true)
    };
    let cell_u = render_measure_unit_pills(
        "cell-w-unit",
        &st.cell_width_unit,
        cat,
        |tp, u| {
            tp.cell_width_unit = u.to_owned();
            tp.cell_dirty = true;
        },
        weak,
        cx,
    );
    items.push(form_grid_pair(
        form_row(
            cat.translate("tableAdvanced.preferredWidth"),
            cell_w_ctrl,
            cx,
        ),
        form_row(cat.translate("tableAdvanced.measureIn"), cell_u, cx),
        cx,
    ));

    items.push(section_heading(
        cat.translate("tableAdvanced.cellMargins"),
        cx,
    ));
    let w_def = weak.clone();
    items.push(render_checkbox_line(
        "tbl-cell-def-mar",
        cat.translate("tableAdvanced.useDefaultMargins"),
        st.cell_use_default_margins,
        move |checked, _, app| {
            let _ = w_def.update(app, |view, cx| {
                view.dialog_host.table_props.cell_use_default_margins = *checked;
                view.dialog_host.table_props.cell_dirty = true;
                cx.notify();
            });
        },
    ));
    let mar_ctrl = |key: &'static str| {
        if st.cell_use_default_margins {
            input_control_disabled(host, key, 110.0, true)
        } else {
            table_length_stepper(host, weak, key, st.measurement_system, 110.0, cat, cx)
        }
    };
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.marginTop"),
            mar_ctrl("table.cell_mar_top"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.marginLeft"),
            mar_ctrl("table.cell_mar_left"),
            cx,
        ),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.marginBottom"),
            mar_ctrl("table.cell_mar_bottom"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.marginRight"),
            mar_ctrl("table.cell_mar_right"),
            cx,
        ),
        cx,
    ));

    items.push(section_heading(
        cat.translate("tableAdvanced.cellOptions"),
        cx,
    ));
    let w_wrap = weak.clone();
    items.push(render_checkbox_line(
        "tbl-cell-wrap",
        cat.translate("tableAdvanced.wrapText"),
        st.cell_wrap_text,
        move |checked, _, app| {
            let _ = w_wrap.update(app, |view, cx| {
                view.dialog_host.table_props.cell_wrap_text = *checked;
                view.dialog_host.table_props.cell_dirty = true;
                cx.notify();
            });
        },
    ));
    items.push(form_row(
        cat.translate("tableAdvanced.horizontalAlignment"),
        render_h_align_pills(
            "cell-ha",
            &st.cell_h_align,
            cat,
            |tp, v| {
                tp.cell_h_align = v.to_owned();
                tp.cell_dirty = true;
            },
            weak,
            cx,
        ),
        cx,
    ));
    items.push(form_row(
        cat.translate("tableAdvanced.verticalAlignment"),
        render_v_align_pills(
            "tc-va",
            &st.cell_valign,
            cat,
            |tp, v| {
                tp.cell_valign = v.to_owned();
                tp.cell_dirty = true;
            },
            weak,
            cx,
        ),
        cx,
    ));
    items
}

fn build_table_adv_borders_tab(
    st: &TablePropertiesDialogState,
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut items = Vec::new();
    let scopes = [
        (
            TableBorderScope::Keep,
            cat.translate("dialogs.paragraph.specialNone"),
        ),
        (TableBorderScope::All, cat.translate("table.borders.all")),
        (
            TableBorderScope::Outside,
            cat.translate("table.borders.outside"),
        ),
        (TableBorderScope::None, cat.translate("table.borders.none")),
    ];
    let w_sc = weak.clone();
    items.push(form_row(
        cat.translate("tableDialog.borderScope"),
        render_radio_selector(
            "tb-sc-radio",
            &scopes,
            st.border_scope,
            true,
            move |scope, _, app| {
                let _ = w_sc.update(app, |view, cx| {
                    view.dialog_host.table_props.border_scope = scope;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let styles = [
        ("single", cat.translate("table.borderStyles.single")),
        ("double", cat.translate("table.borderStyles.double")),
        ("dashed", cat.translate("table.borderStyles.dashed")),
        ("dotted", cat.translate("table.borderStyles.dotted")),
        ("thick", cat.translate("table.borderStyles.thick")),
    ];
    let selected_style = styles
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.border_style)
        .unwrap_or("single");
    let w_st = weak.clone();
    items.push(form_row(
        cat.translate("table.borderStyle"),
        render_dropdown_selector(
            "tb-sty-dd",
            &styles,
            selected_style,
            180.0,
            move |val, _, app| {
                let _ = w_st.update(app, |view, cx| {
                    view.dialog_host.table_props.border_style = val.to_owned();
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let w_b_sel = weak.clone();
    let w_b_more = weak.clone();
    let cur_b = st.border_color_hex.clone();
    items.push(form_row(
        cat.translate("table.borderColor"),
        render_dialog_color_selector(
            "table-border-color-sel",
            &st.border_color_hex,
            text_color_swatches(),
            cat,
            move |hex, _, app| {
                let _ = w_b_sel.update(app, |view, cx| {
                    view.dialog_host.table_props.border_color_hex = hex;
                    cx.notify();
                });
            },
            move |window, app| {
                let initial = cur_b.clone();
                let _ = w_b_more.update(app, |view, cx| {
                    view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::TableProperties);
                    view.open_color_picker_dialog(
                        ColorPickerTarget::DialogField {
                            return_dialog: ActiveDialog::TableProperties,
                            field_key: "table.border_color",
                        },
                        Some(initial),
                        window,
                        cx,
                    );
                });
            },
            cx,
        ),
        cx,
    ));

    let w_f_sel = weak.clone();
    let w_f_more = weak.clone();
    let cur_f = st.cell_fill_hex.clone();
    items.push(form_row(
        cat.translate("table.cellFillColor"),
        h_flex()
            .flex_row_dir(cx)
            .gap_1p5()
            .items_center()
            .child(render_dialog_color_selector(
                "table-cell-fill-sel",
                &st.cell_fill_hex,
                shading_color_swatches(),
                cat,
                move |hex, window, app| {
                    let _ = w_f_sel.update(app, |view, cx| {
                        view.dialog_host.table_props.cell_fill_hex = hex.clone();
                        view.dialog_host
                            .set_input_text("table.cell_fill", &hex, window, cx);
                        cx.notify();
                    });
                },
                move |window, app| {
                    let initial = cur_f.clone();
                    let _ = w_f_more.update(app, |view, cx| {
                        view.dialog_host.pending_preserve_dialog =
                            Some(ActiveDialog::TableProperties);
                        view.open_color_picker_dialog(
                            ColorPickerTarget::DialogField {
                                return_dialog: ActiveDialog::TableProperties,
                                field_key: "table.cell_fill",
                            },
                            Some(initial),
                            window,
                            cx,
                        );
                    });
                },
                cx,
            ))
            .child(input_control(host, "table.cell_fill", 98.0))
            .into_any_element(),
        cx,
    ));
    items
}

fn build_table_adv_pos_tab(
    st: &TablePropertiesDialogState,
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut items = vec![section_heading(
        cat.translate("tableAdvanced.tabPosition"),
        cx,
    )];
    items.push(form_grid_pair(
        form_row(
            cat.translate("tableAdvanced.horizontalPosition"),
            table_length_stepper(
                host,
                weak,
                "table.pos_x",
                st.measurement_system,
                115.0,
                cat,
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("tableAdvanced.verticalPosition"),
            table_length_stepper(
                host,
                weak,
                "table.pos_y",
                st.measurement_system,
                115.0,
                cat,
                cx,
            ),
            cx,
        ),
        cx,
    ));
    let rel_opts = [
        ("margin", cat.translate("tableAdvanced.relMargin")),
        ("page", cat.translate("tableAdvanced.relPage")),
        ("text", cat.translate("tableAdvanced.relColumn")),
    ];
    let selected_rel = rel_opts
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.pos_horz_anchor)
        .unwrap_or("text");
    let w_ha = weak.clone();
    items.push(form_row(
        cat.translate("tableAdvanced.relativeTo"),
        render_dropdown_selector(
            "pos-ha-dd",
            &rel_opts,
            selected_rel,
            180.0,
            move |val, _, app| {
                let _ = w_ha.update(app, |view, cx| {
                    view.dialog_host.table_props.pos_horz_anchor = val.to_owned();
                    view.dialog_host.table_props.advanced_table_dirty = true;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    items.push(section_heading(
        cat.translate("tableAdvanced.distanceFromText"),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.marginTop"),
            table_length_stepper(
                host,
                weak,
                "table.pos_top",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.marginLeft"),
            table_length_stepper(
                host,
                weak,
                "table.pos_left",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.marginBottom"),
            table_length_stepper(
                host,
                weak,
                "table.pos_bottom",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.marginRight"),
            table_length_stepper(
                host,
                weak,
                "table.pos_right",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        cx,
    ));
    let w_ov = weak.clone();
    items.push(render_checkbox_line(
        "tbl-pos-overlap",
        cat.translate("tableAdvanced.allowOverlap"),
        st.pos_allow_overlap,
        move |checked, _, app| {
            let _ = w_ov.update(app, |view, cx| {
                view.dialog_host.table_props.pos_allow_overlap = *checked;
                view.dialog_host.table_props.advanced_table_dirty = true;
                cx.notify();
            });
        },
    ));
    items
}

fn build_table_adv_wrap_tab(
    st: &TablePropertiesDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let wrap_opts = [
        (false, cat.translate("tableAdvanced.wrapNone")),
        (true, cat.translate("tableAdvanced.wrapAround")),
    ];
    let w_wrap = weak.clone();
    vec![
        section_heading(cat.translate("tableAdvanced.tabTextWrapping"), cx),
        render_radio_selector(
            "tbl-wrap-radio",
            &wrap_opts,
            st.wrap_around,
            true,
            move |around, _, app| {
                let _ = w_wrap.update(app, |view, cx| {
                    view.dialog_host.table_props.wrap_around = around;
                    view.dialog_host.table_props.advanced_table_dirty = true;
                    cx.notify();
                });
            },
            cx,
        ),
    ]
}

fn build_table_adv_alt_tab(host: &super::DialogHost, cat: &Catalog, cx: &App) -> Vec<AnyElement> {
    vec![
        section_heading(cat.translate("tableAdvanced.tabAltText"), cx),
        form_row(
            cat.translate("tableAdvanced.altTitle"),
            input_control(host, "table.alt_title", 360.0),
            cx,
        ),
        form_row(
            cat.translate("tableAdvanced.altDescription"),
            input_control(host, "table.alt_description", 360.0),
            cx,
        ),
    ]
}

pub(super) fn build_table_properties_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.table_props;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    if !st.has_table {
        push_insert_table_controls(&mut body, ws, &weak, st.measurement_system, cat, cx);
        let w_ins = weak.clone();
        let w_cancel = weak;
        let footer = dialog_footer_ok_cancel(
            cat,
            cx,
            move |window, app| {
                let _ = w_ins.update(app, |view, cx| {
                    let c = rocx_i18n::catalog(view.state.session.locale());
                    match view.dialog_host.insert_table.to_command(c) {
                        Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                        Err(err) => {
                            view.dialog_host.table_props.validation_error = Some(err);
                            cx.notify();
                        }
                    }
                });
            },
            move |window, app| {
                let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
            },
        );
        return (body, footer);
    }

    let tab_items = match st.active_tab {
        TableAdvancedTab::Table => build_table_adv_table_tab(st, host, &weak, cat, cx),
        TableAdvancedTab::Row => build_table_adv_row_tab(st, host, &weak, cat, cx),
        TableAdvancedTab::Column => build_table_adv_col_tab(st, host, &weak, cat, cx),
        TableAdvancedTab::Cell => build_table_adv_cell_tab(st, host, &weak, cat, cx),
        TableAdvancedTab::BordersAndBackground => {
            build_table_adv_borders_tab(st, host, &weak, cat, cx)
        }
        TableAdvancedTab::TablePosition => build_table_adv_pos_tab(st, host, &weak, cat, cx),
        TableAdvancedTab::TextWrapping => build_table_adv_wrap_tab(st, &weak, cat, cx),
        TableAdvancedTab::AlternativeText => build_table_adv_alt_tab(host, cat, cx),
    };
    let split = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_h(px(0.0))
        .items_stretch()
        .gap_3()
        .w_full()
        .child(build_table_adv_nav_rail(st, &weak, cat, cx))
        .child(scrollable_tab_panel("tbl-adv-tab-scroll", tab_items))
        .into_any_element();
    body.push(split);

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.table_props.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.table_props.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

pub(super) fn build_split_cell_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.split_cell;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(form_row(
        cat.translate("dialogs.splitCell.columns"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "table.split_cols",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 32,
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    ));
    body.push(form_row(
        cat.translate("dialogs.splitCell.rows"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "table.split_rows",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 64,
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.split_cell.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.split_cell.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn render_table_formula_chips_row(
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for (idx, func) in TABLE_FORMULA_FUNCTION_CHIPS.iter().enumerate() {
        let w_chip = weak.clone();
        let fn_name = (*func).to_owned();
        row = row.child(
            Button::new(SharedString::from(format!("tf-chip-{idx}")))
                .xsmall()
                .outline()
                .label(*func)
                .on_click(move |_, window, app| {
                    let f = fn_name.clone();
                    let _ = w_chip.update(app, |view, cx| {
                        let next = view
                            .dialog_host
                            .table_formula
                            .apply_function_chip(&f, &view.state.session);
                        view.dialog_host
                            .set_input_text("table.formula_expr", &next, window, cx);
                        cx.notify();
                    });
                }),
        );
    }
    form_row(
        cat.translate("dialogs.tableFormula.pasteFunction"),
        row.into_any_element(),
        cx,
    )
}

fn render_table_formula_formats_row(
    st: &TableFormulaDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let presets = locale_table_formula_formats(&st.lang_tag);
    let current_key = if st.effective_number_format().is_none() {
        "General".to_owned()
    } else {
        st.number_format.trim().to_owned()
    };
    let (labels, selected_idx) = dropdown_presets_with_custom(
        &presets,
        &current_key,
        &cat.translate("dialogs.caption.labelOther"),
    );
    let dd = render_dropdown_index_selector(
        "tf-fmt-dd",
        &labels,
        Some(selected_idx),
        160.0,
        move |idx, window, app| {
            if let Some((fmt_val, _)) = presets.get(idx) {
                let next_fmt = fmt_val.clone();
                let _ = weak.update(app, |view, cx| {
                    view.dialog_host.table_formula.number_format = next_fmt.clone();
                    view.dialog_host.table_formula.validation_error = None;
                    view.dialog_host
                        .set_input_text("table.formula_format", &next_fmt, window, cx);
                    view.dialog_host
                        .table_formula
                        .refresh_preview(&view.state.session);
                    cx.notify();
                });
            }
        },
        cx,
    );
    let row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(dd)
        .child(input_control(host, "table.formula_format", 168.0))
        .into_any_element();
    form_row(cat.translate("dialogs.tableFormula.numberFormat"), row, cx)
}

fn render_table_formula_preview_card(
    st: &TableFormulaDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let val_color = if st.preview_is_error {
        cx.theme().danger
    } else {
        cx.theme().foreground
    };
    v_flex()
        .w_full()
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted.opacity(0.25))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(lucide_15_icon(IconName::SquareFunction).text_color(cx.theme().primary))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("dialogs.tableFormula.preview")),
                ),
        )
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(val_color)
                .child(st.preview_result.clone()),
        )
        .into_any_element()
}

pub(super) fn build_table_formula_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.table_formula;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(form_row(
        cat.translate("dialogs.tableFormula.formulaLabel"),
        input_control(host, "table.formula_expr", 340.0),
        cx,
    ));
    body.push(render_table_formula_chips_row(weak.clone(), cat, cx));
    body.push(render_table_formula_formats_row(
        st,
        host,
        weak.clone(),
        cat,
        cx,
    ));
    body.push(render_table_formula_preview_card(st, cat, cx));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.table_formula.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.table_formula.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn render_sort_key_columns(
    st: &TableSortDialogState,
    level_idx: usize,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let visible_cols = st.column_count.clamp(1, 63);
    let labels: Vec<String> = (0..visible_cols)
        .map(|col_idx| st.column_label(col_idx, cat))
        .collect();
    let selected_idx = st.keys[level_idx].column_index.min(visible_cols - 1);
    render_dropdown_index_selector(
        SharedString::from(format!("ts-col-dd-{level_idx}")),
        &labels,
        Some(selected_idx),
        160.0,
        move |col_idx, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.table_sort.keys[level_idx].column_index = col_idx;
                cx.notify();
            });
        },
        cx,
    )
}

fn render_sort_key_type_and_dir(
    st: &TableSortDialogState,
    level_idx: usize,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let cur = st.keys[level_idx];
    let types = [
        (TableSortType::Text, cat.translate("dialogs.tableSort.text")),
        (
            TableSortType::Number,
            cat.translate("dialogs.tableSort.number"),
        ),
        (TableSortType::Date, cat.translate("dialogs.tableSort.date")),
    ];
    let w_ty = weak.clone();
    let type_dd = render_dropdown_selector(
        SharedString::from(format!("ts-type-dd-{level_idx}")),
        &types,
        cur.sort_type,
        130.0,
        move |next_ty, _, app| {
            let _ = w_ty.update(app, |view, cx| {
                view.dialog_host.table_sort.keys[level_idx].sort_type = next_ty;
                cx.notify();
            });
        },
        cx,
    );

    let dirs = [
        (
            TableSortDirection::Ascending,
            cat.translate("dialogs.tableSort.ascending"),
        ),
        (
            TableSortDirection::Descending,
            cat.translate("dialogs.tableSort.descending"),
        ),
    ];
    let dir_radio = render_radio_selector(
        SharedString::from(format!("ts-dir-radio-{level_idx}")),
        &dirs,
        cur.direction,
        true,
        move |next_dir, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.table_sort.keys[level_idx].direction = next_dir;
                cx.notify();
            });
        },
        cx,
    );

    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap_2()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("dialogs.tableSort.typeLabel")),
                )
                .child(type_dd),
        )
        .child(div().flex_1().min_w_0().child(dir_radio))
        .into_any_element()
}

fn render_sort_key_card(
    st: &TableSortDialogState,
    level_idx: usize,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let heading_key = if level_idx == 0 {
        "dialogs.tableSort.sortBy"
    } else {
        "dialogs.tableSort.thenBy"
    };
    let mut header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(lucide_15_icon(IconName::ListFilter).text_color(cx.theme().primary))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(cat.translate(heading_key)),
                ),
        );
    if level_idx > 0 && level_idx + 1 == st.active_levels {
        let w_rem = weak.clone();
        header = header.child(
            Button::new(SharedString::from(format!("ts-remove-{level_idx}")))
                .xsmall()
                .ghost()
                .icon(lucide_15_icon(IconName::Minus))
                .label(cat.translate("dialogs.tableSort.removeLevel"))
                .on_click(move |_, _, app| {
                    let _ = w_rem.update(app, |view, cx| {
                        view.dialog_host.table_sort.remove_level();
                        cx.notify();
                    });
                }),
        );
    }

    v_flex()
        .w_full()
        .gap_1p5()
        .p_2p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted.opacity(0.18))
        .child(header)
        .child(render_sort_key_columns(
            st,
            level_idx,
            weak.clone(),
            cat,
            cx,
        ))
        .child(render_sort_key_type_and_dir(st, level_idx, weak, cat, cx))
        .into_any_element()
}

pub(super) fn build_table_sort_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.table_sort;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    for level_idx in 0..st.active_levels {
        body.push(render_sort_key_card(st, level_idx, weak.clone(), cat, cx));
    }
    if st.active_levels < 3 {
        let w_add = weak.clone();
        body.push(
            h_flex()
                .flex_row_dir(cx)
                .justify_start()
                .child(
                    Button::new("ts-add-level")
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::Plus))
                        .label(cat.translate("dialogs.tableSort.addLevel"))
                        .on_click(move |_, _, app| {
                            let _ = w_add.update(app, |view, cx| {
                                view.dialog_host.table_sort.add_level();
                                cx.notify();
                            });
                        }),
                )
                .into_any_element(),
        );
    }

    let header_opts = [
        (true, cat.translate("dialogs.tableSort.hasHeaderRow")),
        (false, cat.translate("dialogs.tableSort.noHeaderRow")),
    ];
    let w_hdr = weak.clone();
    let header_row_radio = render_radio_selector(
        "ts-header-radio",
        &header_opts,
        st.has_header_row,
        true,
        move |has_hdr, _, app| {
            let _ = w_hdr.update(app, |view, cx| {
                view.dialog_host.table_sort.has_header_row = has_hdr;
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("dialogs.tableSort.myListHas"),
        header_row_radio,
        cx,
    ));

    let w_case = weak.clone();
    body.push(render_checkbox_line(
        "ts-case-sensitive",
        cat.translate("dialogs.tableSort.caseSensitive"),
        st.case_sensitive,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_case.update(app, |view, cx| {
                view.dialog_host.table_sort.case_sensitive = next;
                cx.notify();
            });
        },
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.table_sort.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.table_sort.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn render_convert_separator_pills(
    st: &ConvertTextTableDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (
            ConvertSeparatorKind::Paragraph,
            cat.translate("dialogs.convertTextTable.paragraph"),
        ),
        (
            ConvertSeparatorKind::Tab,
            cat.translate("dialogs.convertTextTable.tab"),
        ),
        (
            ConvertSeparatorKind::Comma,
            cat.translate("dialogs.convertTextTable.comma"),
        ),
        (
            ConvertSeparatorKind::Other,
            cat.translate("dialogs.convertTextTable.customChar"),
        ),
    ];
    render_radio_selector(
        "ctt-sep-radio",
        &options,
        st.separator_kind,
        true,
        move |next_kind, window, app| {
            let _ = weak.update(app, |view, cx| {
                let ctt = &mut view.dialog_host.convert_text_table;
                ctt.separator_kind = next_kind;
                ctt.validation_error = None;
                if !ctt.table_to_text {
                    ctt.sync_auto_columns_and_preview();
                    let col_str = ctt.column_count_text.clone();
                    view.dialog_host
                        .set_input_text("table.convert_cols", &col_str, window, cx);
                }
                cx.notify();
            });
        },
        cx,
    )
}

pub(super) fn build_convert_text_table_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.convert_text_table;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let custom_input = input_control_disabled(
        host,
        "table.convert_custom_sep",
        72.0,
        st.separator_kind != ConvertSeparatorKind::Other,
    );
    let sep_controls = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(render_convert_separator_pills(st, weak.clone(), cat, cx))
        .child(custom_input)
        .into_any_element();
    body.push(form_row(
        cat.translate("dialogs.convertTextTable.separateBy"),
        sep_controls,
        cx,
    ));

    if !st.table_to_text {
        body.push(form_row(
            cat.translate("dialogs.convertTextTable.colCount"),
            super::steppers_previews::wrap_numeric_input_with_scroll(
                weak.clone(),
                host,
                "table.convert_cols",
                Some(96.0),
                StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 63,
                },
                MeasurementSystem::Metric,
            ),
            cx,
        ));
        let rows_s = st.detected_rows.to_string();
        let cols_s = st.detected_cols.to_string();
        let preview_text = cat
            .format(
                "dialogs.convertTextTable.preview",
                &[("rows", &rows_s), ("cols", &cols_s)],
            )
            .unwrap_or_else(|_| format!("{rows_s} × {cols_s}"));
        body.push(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .p_2p5()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().muted.opacity(0.25))
                .child(lucide_15_icon(IconName::Table).text_color(cx.theme().primary))
                .child(div().text_xs().child(preview_text))
                .into_any_element(),
        );
    }

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.convert_text_table.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.convert_text_table.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

#[must_use]
pub(crate) const fn image_dialog_visible_tabs(is_shape: bool) -> &'static [ImageDialogTab] {
    if is_shape {
        &[ImageDialogTab::SizeAndWrap]
    } else {
        &[
            ImageDialogTab::SizeAndWrap,
            ImageDialogTab::Crop,
            ImageDialogTab::Metadata,
        ]
    }
}

pub(super) fn build_image_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.image;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let visible_tabs = image_dialog_visible_tabs(st.is_shape);
    let active_tab = if visible_tabs.contains(&st.tab) {
        st.tab
    } else {
        ImageDialogTab::SizeAndWrap
    };
    if visible_tabs.len() > 1 {
        let selected_idx = visible_tabs
            .iter()
            .position(|t| *t == active_tab)
            .unwrap_or(0);
        let tab_items: Vec<Tab> = visible_tabs
            .iter()
            .map(|&tab| {
                let label_key = match tab {
                    ImageDialogTab::SizeAndWrap => "image.sizeAndWrap",
                    ImageDialogTab::Crop => "image.cropSection",
                    ImageDialogTab::Metadata => "dialogs.imageProperties.altText",
                };
                Tab::new().label(cat.translate(label_key))
            })
            .collect();
        let w = weak.clone();
        let tabs_slice = visible_tabs;
        body.push(
            TabBar::new("img-prop-tabs")
                .underline()
                .selected_index(selected_idx)
                .children(tab_items)
                .on_click(move |ix, _, app| {
                    if let Some(&tab) = tabs_slice.get(*ix) {
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.image.tab = tab;
                            cx.notify();
                        });
                    }
                })
                .into_any_element(),
        );
    }

    let mut tab_body = Vec::new();
    match active_tab {
        ImageDialogTab::SizeAndWrap => {
            build_image_size_wrap_section(st, host, weak.clone(), cat, cx, &mut tab_body)
        }
        ImageDialogTab::Crop => {
            build_image_crop_section(host, weak.clone(), cat, cx, &mut tab_body)
        }
        ImageDialogTab::Metadata => {
            build_image_metadata_section(host, weak.clone(), cat, cx, &mut tab_body)
        }
    }
    body.push(scrollable_tab_panel("image-tab-scroll", tab_body));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.image.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.image.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_compress_preset_row(
    st: &CompressImageDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let presets = [
        (
            ImageCompressionPreset::Print220,
            cat.translate("dialogs.compressImage.print220"),
        ),
        (
            ImageCompressionPreset::Web150,
            cat.translate("dialogs.compressImage.web150"),
        ),
        (
            ImageCompressionPreset::Email96,
            cat.translate("dialogs.compressImage.email96"),
        ),
        (
            ImageCompressionPreset::Custom,
            cat.translate("dialogs.compressImage.customPpi"),
        ),
    ];
    let radio = render_radio_selector(
        "cmp-preset-radio",
        &presets,
        st.preset,
        true,
        move |preset_val, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.compress_image.preset = preset_val;
                view.dialog_host.compress_image.validation_error = None;
                view.dialog_host
                    .compress_image
                    .refresh_preview(&view.state.session);
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.compressImage.preset"), radio, cx)
}

fn build_compress_format_row(
    st: &CompressImageDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let formats = [
        (
            ImageCompressionFormat::Auto,
            cat.translate("dialogs.compressImage.formatAuto"),
        ),
        (ImageCompressionFormat::Jpeg, "JPEG".to_owned()),
        (ImageCompressionFormat::Png, "PNG".to_owned()),
        (ImageCompressionFormat::Jxl, "JPEG XL".to_owned()),
    ];
    let dd = render_dropdown_selector(
        "cmp-fmt-dd",
        &formats,
        st.format,
        180.0,
        move |fmt_val, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.compress_image.format = fmt_val;
                view.dialog_host.compress_image.validation_error = None;
                view.dialog_host
                    .compress_image
                    .refresh_preview(&view.state.session);
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.compressImage.format"), dd, cx)
}

fn build_compress_jxl_rate_row(
    st: &CompressImageDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let rates = [
        (55u8, cat.translate("dialogs.compressImage.rateCompact")),
        (75, cat.translate("dialogs.compressImage.rateBalanced")),
        (90, cat.translate("dialogs.compressImage.rateHigh")),
        (100, cat.translate("dialogs.compressImage.rateLossless")),
    ];
    let current = st.jpeg_quality_text.trim().parse::<u8>().unwrap_or(0);
    let (labels, selected_idx) = dropdown_presets_with_custom(
        &rates,
        &current,
        &cat.translate("dialogs.caption.labelOther"),
    );
    let rate_vals: Vec<u8> = rates.iter().map(|(r, _)| *r).collect();
    let dd = render_dropdown_index_selector(
        "cmp-jxl-rate-dd",
        &labels,
        Some(selected_idx),
        180.0,
        move |idx, window, app| {
            if let Some(&rate_val) = rate_vals.get(idx) {
                let _ = weak.update(app, |view, cx| {
                    view.dialog_host.compress_image.apply_jxl_rate(rate_val);
                    view.dialog_host.set_input_text(
                        "compress.quality",
                        &rate_val.to_string(),
                        window,
                        cx,
                    );
                    view.dialog_host
                        .compress_image
                        .refresh_preview(&view.state.session);
                    cx.notify();
                });
            }
        },
        cx,
    );
    form_row(cat.translate("dialogs.compressImage.jxlRate"), dd, cx)
}

pub(super) fn build_compress_image_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.compress_image;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items = Vec::new();

    form_items.push(build_compress_preset_row(st, weak.clone(), cat, cx));
    if st.preset == ImageCompressionPreset::Custom {
        form_items.push(form_row(
            cat.translate("dialogs.compressImage.customPpi"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "compress.custom_ppi",
                    kind: StepperValueKind::Integer {
                        step: 25,
                        min: 1,
                        max: 2400,
                    },
                    system: MeasurementSystem::Metric,
                    width_px: 150.0,
                    cat,
                },
                cx,
            ),
            cx,
        ));
    }

    let quality_label = if st.format == ImageCompressionFormat::Jxl {
        cat.translate("dialogs.compressImage.jxlQuality")
    } else {
        cat.translate("dialogs.compressImage.quality")
    };
    form_items.push(form_grid_pair(
        build_compress_format_row(st, weak.clone(), cat, cx),
        form_row(
            quality_label,
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "compress.quality",
                    kind: StepperValueKind::Integer {
                        step: 5,
                        min: 10,
                        max: 100,
                    },
                    system: MeasurementSystem::Metric,
                    width_px: 140.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    if st.format == ImageCompressionFormat::Jxl {
        form_items.push(build_compress_jxl_rate_row(st, weak.clone(), cat, cx));
    }

    let w_scope = weak.clone();
    let scope_cb = render_checkbox_line_disabled(
        "cmp-apply-selected",
        cat.translate("dialogs.compressImage.applySelected"),
        st.apply_only_to_selected,
        !st.has_selected_drawing,
        move |checked, _, app| {
            let _ = w_scope.update(app, |view, cx| {
                view.dialog_host.compress_image.apply_only_to_selected = *checked;
                view.dialog_host.compress_image.validation_error = None;
                view.dialog_host
                    .compress_image
                    .refresh_preview(&view.state.session);
                cx.notify();
            });
        },
    );

    let w_crop = weak.clone();
    let crop_cb = render_checkbox_line(
        "cmp-delete-cropped",
        cat.translate("dialogs.compressImage.deleteCropped"),
        st.delete_cropped_areas,
        move |checked, _, app| {
            let _ = w_crop.update(app, |view, cx| {
                view.dialog_host.compress_image.delete_cropped_areas = *checked;
                view.dialog_host.compress_image.validation_error = None;
                view.dialog_host
                    .compress_image
                    .refresh_preview(&view.state.session);
                cx.notify();
            });
        },
    );
    form_items.push(form_row(
        cat.translate("dialogs.compressImage.scope"),
        v_flex().gap_2().child(scope_cb).child(crop_cb),
        cx,
    ));

    form_items.extend(info_banner(Some(&st.format_preview_banner(cat)), cx));
    body.push(scrollable_dialog_body(
        "compress-image-body-scroll",
        form_items,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.compress_image.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.compress_image.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn push_flat_path_el(builder: &mut PathBuilder, el: kurbo::PathEl, ox: f64, oy: f64) {
    let to_pt = |p: kurbo::Point| point(px((ox + p.x) as f32), px((oy + p.y) as f32));
    match el {
        kurbo::PathEl::MoveTo(p) => builder.move_to(to_pt(p)),
        kurbo::PathEl::LineTo(p) => builder.line_to(to_pt(p)),
        kurbo::PathEl::ClosePath => builder.close(),
        _ => {}
    }
}

fn paint_shape_bez_path(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    bez: &kurbo::BezPath,
    fill_color: Option<Hsla>,
    stroke_color: Hsla,
) {
    let pad = 4.0_f64;
    let ox = f64::from(bounds.origin.x) + pad;
    let oy = f64::from(bounds.origin.y) + pad;
    let mut stroke_builder = PathBuilder::stroke(px(1.25));
    let mut fill_builder = fill_color.map(|_| PathBuilder::fill());
    kurbo::flatten(bez, 0.35, |el| {
        push_flat_path_el(&mut stroke_builder, el, ox, oy);
        if let Some(fb) = fill_builder.as_mut() {
            push_flat_path_el(fb, el, ox, oy);
        }
    });
    if let (Some(color), Some(fb)) = (fill_color, fill_builder)
        && let Ok(path) = fb.build()
    {
        window.paint_path(path, color);
    }
    if let Ok(path) = stroke_builder.build() {
        window.paint_path(path, stroke_color);
    }
}

fn render_shape_tile_button(
    id: SharedString,
    entry: &ShapeTemplateEntry,
    label: String,
    is_selected: bool,
    tile_size_px: f32,
    cx: &App,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    let tile_entry = entry.clone();
    let stroke_color = if is_selected {
        cx.theme().primary_foreground
    } else {
        cx.theme().foreground
    };
    let fill_color = if entry.default_no_fill {
        None
    } else if is_selected {
        Some(cx.theme().primary_foreground.opacity(0.28))
    } else {
        Some(cx.theme().primary.opacity(0.22))
    };
    Button::new(id)
        .w(px(tile_size_px))
        .h(px(tile_size_px))
        .p_0()
        .when(is_selected, |b| b.primary())
        .when(!is_selected, |b| b.outline())
        .tooltip(label)
        .on_click(move |_, window, app| on_click(window, app))
        .child(
            gpui_kit::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let w = (f64::from(bounds.size.width) - 8.0).max(4.0);
                    let h = (f64::from(bounds.size.height) - 8.0).max(4.0);
                    if let Some(bez) = tile_entry.to_bez_path(w, h) {
                        paint_shape_bez_path(window, bounds, &bez, fill_color, stroke_color);
                    }
                },
            )
            .size_full(),
        )
}

fn build_insert_shape_tile_grid<'a>(
    prefix: &str,
    entries: impl IntoIterator<Item = &'a ShapeTemplateEntry>,
    selected_id: &str,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut grid = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for entry in entries {
        let is_selected = selected_id == entry.id;
        let entry_owned = entry.clone();
        let w = weak.clone();
        let id = SharedString::from(format!("{prefix}{}", entry.id));
        grid = grid.child(render_shape_tile_button(
            id,
            entry,
            cat.translate(&entry.label_key),
            is_selected,
            30.0,
            cx,
            move |_, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.insert_shape.select_template(&entry_owned);
                    cx.notify();
                });
            },
        ));
    }
    div()
        .w_full()
        .h(px(268.0))
        .flex_shrink_0()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .bg(cx.theme().background)
        .overflow_hidden()
        .child(
            div()
                .id("ins-shp-tile-scroll")
                .size_full()
                .p_2()
                .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                .overflow_y_scrollbar()
                .child(grid),
        )
        .into_any_element()
}

pub(super) fn is_shape_color_preset_active(
    st: &InsertShapeDialogState,
    swatch: &ShapeColorPresetSwatch,
) -> bool {
    st.fill_hex.as_deref() == swatch.fill_hex && st.stroke_hex.as_deref() == swatch.stroke_hex
}

pub(super) const fn swatch_checkmark_rgb(fill_rgb: u32) -> u32 {
    let r = (fill_rgb >> 16) & 0xFF;
    let g = (fill_rgb >> 8) & 0xFF;
    let b = fill_rgb & 0xFF;
    if (299 * r + 587 * g + 114 * b) >= 160_000 {
        0x111827
    } else {
        0xFFFFFF
    }
}

fn build_insert_shape_color_row(
    st: &InsertShapeDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_1p5()
        .items_center();
    for swatch in SHAPE_PRESET_COLOR_SWATCHES {
        let is_active = is_shape_color_preset_active(st, swatch);
        let w = weak.clone();
        let fill_hex = swatch.fill_hex.map(str::to_owned);
        let stroke_hex = swatch.stroke_hex.map(str::to_owned);
        let fill_rgb =
            crate::ui::slot_widgets::parse_rgb_hex_u24(swatch.fill_hex.unwrap_or("FFFFFF"));
        let border_rgb =
            crate::ui::slot_widgets::parse_rgb_hex_u24(swatch.stroke_hex.unwrap_or("2F5597"));
        let check_rgb = swatch_checkmark_rgb(fill_rgb);
        let id = SharedString::from(format!("ins-shp-sw-{}", swatch.id));
        row = row.child(
            div()
                .id(id)
                .w(px(26.0))
                .h(px(22.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .border_2()
                .border_color(if is_active {
                    cx.theme().primary
                } else {
                    gpui_kit::rgb(border_rgb).into()
                })
                .bg(gpui_kit::rgb(fill_rgb))
                .cursor_pointer()
                .when(is_active, |el| {
                    el.child(
                        lucide_15_icon(IconName::Check)
                            .size(px(14.0))
                            .text_color(gpui_kit::rgb(check_rgb)),
                    )
                })
                .on_click(move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.insert_shape.fill_hex = fill_hex.clone();
                        view.dialog_host.insert_shape.stroke_hex = stroke_hex.clone();
                        view.dialog_host.insert_shape.validation_error = None;
                        cx.notify();
                    });
                }),
        );
    }
    let w_nofill = weak.clone();
    row = row.child(
        option_pill(
            "ins-shp-no-fill",
            cat.translate("shape.pane.noFill"),
            st.fill_hex.is_none(),
            cx,
        )
        .on_click(move |_, _, app| {
            let _ = w_nofill.update(app, |view, cx| {
                view.dialog_host.insert_shape.fill_hex = None;
                cx.notify();
            });
        }),
    );
    let w_nostroke = weak;
    row = row.child(
        option_pill(
            "ins-shp-no-stroke",
            cat.translate("shape.pane.noOutline"),
            st.stroke_hex.is_none(),
            cx,
        )
        .on_click(move |_, _, app| {
            let _ = w_nostroke.update(app, |view, cx| {
                view.dialog_host.insert_shape.stroke_hex = None;
                cx.notify();
            });
        }),
    );
    form_row(cat.translate("dialogs.insertShape.colorPresets"), row, cx)
}

pub(super) fn build_insert_shape_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.insert_shape;
    let catalog = shape_template_catalog();
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let recent_entries: Vec<&ShapeTemplateEntry> = ws
        .state
        .settings
        .recent_shapes
        .iter()
        .filter_map(|id| catalog.find_by_id(id))
        .collect();
    let has_recent = !recent_entries.is_empty();
    let active_section = match st.active_section {
        InsertShapeSection::Recent if !has_recent => {
            InsertShapeSection::Category(ShapeTemplateCategory::Lines)
        }
        other => other,
    };

    let mut sections: Vec<(InsertShapeSection, &'static str, String)> = Vec::new();
    if has_recent {
        sections.push((
            InsertShapeSection::Recent,
            "ins-shp-nav-recent",
            cat.translate("dialogs.insertShape.catRecent"),
        ));
    }
    for cat_kind in ShapeTemplateCategory::ALL {
        sections.push((
            InsertShapeSection::Category(cat_kind),
            cat_kind.label_key(),
            cat.translate(cat_kind.label_key()),
        ));
    }

    let mut nav_rail = v_flex().w(px(176.0)).flex_shrink_0().gap_0p5().pr_2();
    for (section, id_key, label) in &sections {
        let sec = *section;
        let selected = active_section == sec;
        let w = weak.clone();
        let btn = Button::new(SharedString::from(format!("ins-shp-sec-{id_key}")))
            .small()
            .h(px(26.0))
            .w_full()
            .justify_start()
            .label(label.clone());
        let btn = if selected { btn.primary() } else { btn.ghost() };
        nav_rail = nav_rail.child(btn.on_click(move |_, _, app| {
            let _ = w.update(app, |view, cx| {
                view.dialog_host.insert_shape.active_section = sec;
                cx.notify();
            });
        }));
    }

    let (active_heading, tile_grid) = match active_section {
        InsertShapeSection::Recent => (
            cat.translate("dialogs.insertShape.catRecent"),
            build_insert_shape_tile_grid(
                "ins-shp-rec-",
                recent_entries,
                &st.template_id,
                weak.clone(),
                cat,
                cx,
            ),
        ),
        InsertShapeSection::Category(cat_kind) => (
            cat.translate(cat_kind.label_key()),
            build_insert_shape_tile_grid(
                "ins-shp-",
                catalog.by_category(cat_kind),
                &st.template_id,
                weak.clone(),
                cat,
                cx,
            ),
        ),
    };

    let right_panel = v_flex()
        .flex_1()
        .min_w_0()
        .border_l_1()
        .border_color(cx.theme().border)
        .pl_3()
        .gap_2()
        .child(section_heading(active_heading, cx))
        .child(tile_grid);

    body.push(
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .min_w_0()
            .items_start()
            .child(nav_rail)
            .child(right_panel)
            .into_any_element(),
    );
    body.push(build_insert_shape_color_row(st, weak.clone(), cat, cx));

    let w_tb = weak.clone();
    body.push(render_checkbox_line(
        "ins-shp-textbox",
        cat.translate("insert.textBox"),
        st.is_textbox,
        move |checked, _, app| {
            let _ = w_tb.update(app, |view, cx| {
                view.dialog_host.insert_shape.is_textbox = *checked;
                cx.notify();
            });
        },
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.insert_shape.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.insert_shape.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_shape_preset_switcher_row(
    st: &ShapePropertiesDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    let mut seen_presets = BTreeSet::new();
    for entry in shape_template_catalog().entries() {
        if entry.is_textbox {
            continue;
        }
        let Some(preset) = entry.preset_kind() else {
            continue;
        };
        if !seen_presets.insert(preset) {
            continue;
        }
        let w = weak.clone();
        let id = SharedString::from(format!("shp-prst-{}", preset.as_prst_str()));
        row = row.child(render_shape_tile_button(
            id,
            entry,
            cat.translate(&entry.label_key),
            st.preset == preset,
            26.0,
            cx,
            move |_, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.shape_properties.preset = preset;
                    view.dialog_host.shape_properties.validation_error = None;
                    cx.notify();
                });
            },
        ));
    }
    let scroll_canvas = div()
        .w_full()
        .h(px(76.0))
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .bg(cx.theme().background)
        .overflow_hidden()
        .child(
            div()
                .id("shp-prst-scroll")
                .size_full()
                .p_1()
                .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                .overflow_y_scrollbar()
                .child(row),
        );
    form_row(
        cat.translate("dialogs.insertShape.preset"),
        scroll_canvas,
        cx,
    )
}

struct ShapeColorRowSpec<'a> {
    selector_id: &'static str,
    checkbox_id: &'static str,
    checkbox_label: String,
    checked: bool,
    current_hex: &'a str,
    field_key: &'static str,
    row_label: String,
    set_toggle: fn(&mut ShapePropertiesDialogState, bool),
    set_hex: fn(&mut ShapePropertiesDialogState, String),
}

fn render_shape_color_row(
    spec: ShapeColorRowSpec<'_>,
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_toggle = weak.clone();
    let w_sel = weak.clone();
    let w_more = weak.clone();
    let set_toggle = spec.set_toggle;
    let set_hex = spec.set_hex;
    let field_key = spec.field_key;
    let cur_hex = spec.current_hex.to_owned();
    let cb = render_checkbox_line(
        spec.checkbox_id,
        spec.checkbox_label,
        spec.checked,
        move |checked, _, app| {
            let _ = w_toggle.update(app, |view, cx| {
                set_toggle(&mut view.dialog_host.shape_properties, *checked);
                view.dialog_host.shape_properties.validation_error = None;
                cx.notify();
            });
        },
    );
    let selector = render_dialog_color_selector(
        spec.selector_id,
        spec.current_hex,
        text_color_swatches(),
        cat,
        move |hex, window, app| {
            let _ = w_sel.update(app, |view, cx| {
                set_toggle(&mut view.dialog_host.shape_properties, false);
                set_hex(&mut view.dialog_host.shape_properties, hex.clone());
                view.dialog_host.set_input_text(field_key, &hex, window, cx);
                view.dialog_host.shape_properties.validation_error = None;
                cx.notify();
            });
        },
        move |window, app| {
            let initial = cur_hex.clone();
            let _ = w_more.update(app, |view, cx| {
                view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::ShapeProperties);
                view.open_color_picker_dialog(
                    ColorPickerTarget::DialogField {
                        return_dialog: ActiveDialog::ShapeProperties,
                        field_key,
                    },
                    Some(initial),
                    window,
                    cx,
                );
            });
        },
        cx,
    );
    form_row(
        spec.row_label,
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(cb)
            .child(selector)
            .child(input_control_disabled(host, field_key, 90.0, spec.checked))
            .into_any_element(),
        cx,
    )
}

fn build_shape_color_pickers(
    st: &ShapePropertiesDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let fill_row = render_shape_color_row(
        ShapeColorRowSpec {
            selector_id: "shp-fill-color-sel",
            checkbox_id: "shp-no-fill",
            checkbox_label: cat.translate("shape.pane.noFill"),
            checked: st.no_fill,
            current_hex: &st.fill_hex_text,
            field_key: "shape.fill_hex",
            row_label: cat.translate("shape.pane.fillColor"),
            set_toggle: |s, val| s.no_fill = val,
            set_hex: |s, hex| s.fill_hex_text = hex,
        },
        host,
        &weak,
        cat,
        cx,
    );
    let stroke_row = render_shape_color_row(
        ShapeColorRowSpec {
            selector_id: "shp-stroke-color-sel",
            checkbox_id: "shp-no-stroke",
            checkbox_label: cat.translate("shape.pane.noOutline"),
            checked: st.no_stroke,
            current_hex: &st.stroke_hex_text,
            field_key: "shape.stroke_hex",
            row_label: cat.translate("shape.pane.outlineColor"),
            set_toggle: |s, val| s.no_stroke = val,
            set_hex: |s, hex| s.stroke_hex_text = hex,
        },
        host,
        &weak,
        cat,
        cx,
    );
    v_flex()
        .gap_2()
        .child(fill_row)
        .child(stroke_row)
        .into_any_element()
}

fn build_shape_stroke_dash_row(
    st: &ShapePropertiesDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let dashes = [
        (
            ShapeStrokeDash::Solid,
            cat.translate("shape.pane.dashes.solid"),
        ),
        (
            ShapeStrokeDash::Dash,
            cat.translate("shape.pane.dashes.dash"),
        ),
        (ShapeStrokeDash::Dot, cat.translate("shape.pane.dashes.dot")),
        (
            ShapeStrokeDash::DashDot,
            cat.translate("shape.pane.dashes.dashDot"),
        ),
    ];
    let mut dash_pills = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (dash, label) in dashes {
        let w = weak.clone();
        let selected = st.stroke_dash == dash;
        let id = SharedString::from(format!("shp-dash-{}", dash.as_prst_str()));
        dash_pills = dash_pills.child(
            painted_stroke_option_pill(id, shape_dash_stroke_pattern(dash), label, selected, cx)
                .on_click(move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.shape_properties.stroke_dash = dash;
                        view.dialog_host.shape_properties.validation_error = None;
                        cx.notify();
                    });
                }),
        );
    }
    let width_control = render_numeric_stepper(
        host,
        weak,
        NumericStepperConfig {
            key: "shape.stroke_width",
            kind: StepperValueKind::LengthInUnit {
                unit: LengthUnit::Pt,
                step_pt: 0.25,
                min_pt: 0.0,
                max_pt: 72.0,
            },
            system: MeasurementSystem::Metric,
            width_px: 132.0,
            cat,
        },
        cx,
    );
    form_grid_pair(
        form_row(cat.translate("shape.pane.width"), width_control, cx),
        form_row(cat.translate("shape.pane.dash"), dash_pills, cx),
        cx,
    )
}

fn build_shape_margins_grid(
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let make_margin = |label_key: &'static str, key: &'static str| {
        form_row(
            cat.translate(label_key),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key,
                    kind: StepperValueKind::LengthInUnit {
                        unit: LengthUnit::Pt,
                        step_pt: 1.0,
                        min_pt: 0.0,
                        max_pt: 360.0,
                    },
                    system: MeasurementSystem::Metric,
                    width_px: 120.0,
                    cat,
                },
                cx,
            ),
            cx,
        )
    };
    v_flex()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.shapeProperties.internalMargins"),
            cx,
        ))
        .child(form_grid_pair(
            make_margin("dialogs.pageSetup.left", "shape.margin_l"),
            make_margin("dialogs.pageSetup.right", "shape.margin_r"),
            cx,
        ))
        .child(form_grid_pair(
            make_margin("dialogs.pageSetup.top", "shape.margin_t"),
            make_margin("dialogs.pageSetup.bottom", "shape.margin_b"),
            cx,
        ))
        .into_any_element()
}

fn build_shape_linking_section(
    st: &ShapePropertiesDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let status_text = match (st.linked_txbx_id, st.linked_txbx_seq) {
        (Some(id), seq) => fmt_key(
            cat,
            "dialogs.shapeProperties.chainLinked",
            &[
                ("id", &id.to_string()),
                ("seq", &seq.unwrap_or(0).to_string()),
            ],
        ),
        (None, _) => cat.translate("dialogs.shapeProperties.chainStandalone"),
    };
    let mut section = v_flex()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.shapeProperties.linkTarget"),
            cx,
        ))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(status_text),
        );
    if st.linked_txbx_id.is_some() {
        let w_un = weak.clone();
        section = section.child(render_checkbox_line(
            "shp-unlink-cb",
            cat.translate("dialogs.shapeProperties.unlink"),
            st.unlink_requested,
            move |checked, _, app| {
                let _ = w_un.update(app, |view, cx| {
                    view.dialog_host.shape_properties.unlink_requested = *checked;
                    if *checked {
                        view.dialog_host.shape_properties.selected_link_target_id = None;
                    }
                    cx.notify();
                });
            },
        ));
    }
    if st.available_link_targets.is_empty() {
        section = section.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.shapeProperties.noTargets")),
        );
    } else {
        let mut labels = Vec::with_capacity(1 + st.available_link_targets.len());
        labels.push(cat.translate("dialogs.paragraph.specialNone"));
        let target_ids: Vec<u64> = st
            .available_link_targets
            .iter()
            .map(|(id, _)| *id)
            .collect();
        for (_, label) in &st.available_link_targets {
            labels.push(label.clone());
        }
        let selected_idx = st
            .selected_link_target_id
            .and_then(|tid| target_ids.iter().position(|id| *id == tid))
            .map_or(0, |pos| pos + 1);
        let w = weak;
        section = section.child(render_dropdown_index_selector(
            "shp-link-tgt-dd",
            &labels,
            Some(selected_idx),
            220.0,
            move |idx, _, app| {
                let next_tid = idx
                    .checked_sub(1)
                    .and_then(|pos| target_ids.get(pos).copied());
                let _ = w.update(app, |view, cx| {
                    match next_tid {
                        None => {
                            view.dialog_host.shape_properties.selected_link_target_id = None;
                            if view.dialog_host.shape_properties.linked_txbx_id.is_some() {
                                view.dialog_host.shape_properties.unlink_requested = true;
                            }
                        }
                        Some(tid) => {
                            view.dialog_host.shape_properties.selected_link_target_id = Some(tid);
                            view.dialog_host.shape_properties.unlink_requested = false;
                        }
                    }
                    cx.notify();
                });
            },
            cx,
        ));
    }
    section.into_any_element()
}

pub(super) fn build_shape_properties_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.shape_properties;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let mut content = v_flex()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_1p5();
    content = content
        .child(build_shape_preset_switcher_row(st, weak.clone(), cat, cx))
        .child(build_shape_color_pickers(st, host, weak.clone(), cat, cx))
        .child(build_shape_stroke_dash_row(st, host, weak.clone(), cat, cx))
        .child(form_row(
            cat.translate("dialogs.shapeProperties.bodyText"),
            input_control(host, "shape.body_text", 340.0),
            cx,
        ));
    if st.linked_txbx_seq.unwrap_or(0) > 0
        && let Some(chain_id) = st.linked_txbx_id
    {
        content = content.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(fmt_key(
                    cat,
                    "dialogs.shapeProperties.chainBodyHint",
                    &[("id", &chain_id.to_string())],
                )),
        );
    }

    let valigns = [
        (ShapeVerticalAnchor::Top, cat.translate("tableAdvanced.top")),
        (
            ShapeVerticalAnchor::Center,
            cat.translate("tableAdvanced.middle"),
        ),
        (
            ShapeVerticalAnchor::Bottom,
            cat.translate("tableAdvanced.bottom"),
        ),
    ];
    let mut va_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (anchor, label) in valigns {
        let w = weak.clone();
        let id = SharedString::from(format!("shp-va-{}", anchor.as_wml_str()));
        va_row = va_row.child(
            icon_only_option_pill(
                id,
                vertical_align_icon(anchor.as_wml_str()),
                label,
                st.vertical_anchor == anchor,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.shape_properties.vertical_anchor = anchor;
                    cx.notify();
                });
            }),
        );
    }
    content = content
        .child(form_row(
            cat.translate("tableAdvanced.verticalAlignment"),
            va_row,
            cx,
        ))
        .child(build_shape_margins_grid(host, weak.clone(), cat, cx))
        .child(build_shape_linking_section(st, weak.clone(), cat, cx));
    body.push(content.into_any_element());

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.shape_properties.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.shape_properties.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn smartart_layout_entries() -> [(rocx_contracts::SmartArtLayoutKind, &'static str, IconName); 11] {
    [
        (
            rocx_contracts::SmartArtLayoutKind::BasicBlockList,
            "dialogs.smartArt.layoutList",
            IconName::List,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::BasicProcess,
            "dialogs.smartArt.layoutProcess",
            IconName::ArrowRight,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::ChevronProcess,
            "dialogs.smartArt.layoutChevronProcess",
            IconName::ChevronsRight,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::BasicCycle,
            "dialogs.smartArt.layoutCycle",
            IconName::RotateCw,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::Hierarchy,
            "dialogs.smartArt.layoutHierarchy",
            IconName::ListTree,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::OrgChart,
            "dialogs.smartArt.layoutOrgChart",
            IconName::GitMerge,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::BasicMatrix,
            "dialogs.smartArt.layoutMatrix",
            IconName::Grid3x3,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::BasicPyramid,
            "dialogs.smartArt.layoutPyramid",
            IconName::ChevronUp,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::RadialVenn,
            "dialogs.smartArt.layoutRadialVenn",
            IconName::GitCompareArrows,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::PictureAccentList,
            "dialogs.smartArt.layoutPictureAccentList",
            IconName::Image,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::VerticalTimeline,
            "dialogs.smartArt.layoutVerticalTimeline",
            IconName::ListChevronsUpDown,
        ),
    ]
}

fn smartart_palette_entries() -> [(rocx_contracts::SmartArtColorPalette, &'static str, [u32; 3]); 6]
{
    [
        (
            rocx_contracts::SmartArtColorPalette::Accent1,
            "dialogs.smartArt.paletteAccent1",
            [0x4472C4, 0x8FAADC, 0x2F5597],
        ),
        (
            rocx_contracts::SmartArtColorPalette::Colorful,
            "dialogs.smartArt.paletteColorful",
            [0x4472C4, 0xED7D31, 0x70AD47],
        ),
        (
            rocx_contracts::SmartArtColorPalette::Accent2,
            "dialogs.smartArt.paletteAccent2",
            [0xED7D31, 0xF4B183, 0xC55A11],
        ),
        (
            rocx_contracts::SmartArtColorPalette::Accent3,
            "dialogs.smartArt.paletteAccent3",
            [0x70AD47, 0xA9D18E, 0x548235],
        ),
        (
            rocx_contracts::SmartArtColorPalette::Monochrome,
            "dialogs.smartArt.paletteMonochrome",
            [0x595959, 0x8C8C8C, 0x262626],
        ),
        (
            rocx_contracts::SmartArtColorPalette::HighContrast,
            "dialogs.smartArt.paletteHighContrast",
            [0x000000, 0x0000FF, 0xFFFF00],
        ),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SmartArtLayoutCardDescriptor {
    pub(super) kind: rocx_contracts::SmartArtLayoutKind,
    pub(super) id: String,
    pub(super) label: String,
    pub(super) icon: IconName,
}

#[must_use]
pub(super) fn smartart_layout_card_descriptors(cat: &Catalog) -> Vec<SmartArtLayoutCardDescriptor> {
    smartart_layout_entries()
        .into_iter()
        .map(|(kind, label_key, icon)| SmartArtLayoutCardDescriptor {
            kind,
            id: format!("sa-lay-{}", kind.as_id_str()),
            label: cat.translate(label_key),
            icon,
        })
        .collect()
}

fn build_smartart_layout_grid(
    selected: rocx_contracts::SmartArtLayoutKind,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for card in smartart_layout_card_descriptors(cat) {
        let w = weak.clone();
        let kind = card.kind;
        let is_sel = selected == kind;
        row = row.child(
            div()
                .id(SharedString::from(card.id))
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(if is_sel {
                    cx.theme().primary
                } else {
                    cx.theme().border
                })
                .bg(if is_sel {
                    cx.theme().primary.opacity(0.08)
                } else {
                    cx.theme().background
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_1p5()
                .child(lucide_15_icon(card.icon))
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.35))
                        .child(card.label),
                )
                .on_click(move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.smart_art.layout = kind;
                        view.dialog_host.smart_art.validation_error = None;
                        view.refresh_smartart_dialog_preview();
                        cx.notify();
                    });
                }),
        );
    }
    v_flex()
        .gap_1p5()
        .w_full()
        .child(section_heading(
            cat.translate("dialogs.smartArt.layout"),
            cx,
        ))
        .child(row)
        .into_any_element()
}

fn build_smartart_palette_row(
    selected: rocx_contracts::SmartArtColorPalette,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (palette, label_key, dots) in smartart_palette_entries() {
        let w = weak.clone();
        let id = SharedString::from(format!("sa-pal-{}", palette.as_id_str()));
        let is_sel = selected == palette;
        let mut swatch_dots = h_flex().flex_row_dir(cx).gap_0p5();
        for c in dots {
            swatch_dots = swatch_dots.child(
                div()
                    .w(px(8.0))
                    .h(px(8.0))
                    .rounded_full()
                    .bg(gpui_kit::rgb(c)),
            );
        }
        row = row.child(
            div()
                .id(id)
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if is_sel {
                    cx.theme().primary
                } else {
                    cx.theme().border
                })
                .bg(if is_sel {
                    cx.theme().secondary
                } else {
                    cx.theme().background
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_1p5()
                .child(swatch_dots)
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.35))
                        .child(cat.translate(label_key)),
                )
                .on_click(move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.smart_art.palette = palette;
                        view.dialog_host.smart_art.validation_error = None;
                        view.refresh_smartart_dialog_preview();
                        cx.notify();
                    });
                }),
        );
    }
    v_flex()
        .gap_1p5()
        .w_full()
        .child(section_heading(
            cat.translate("dialogs.smartArt.colorPalette"),
            cx,
        ))
        .child(row)
        .into_any_element()
}

fn smartart_action_btn<F>(
    id: &'static str,
    icon: IconName,
    label: String,
    disabled: bool,
    weak: WeakEntity<AppWorkspaceView>,
    op: F,
) -> Button
where
    F: Fn(&mut SmartArtDialogState) -> bool + 'static,
{
    Button::new(id)
        .outline()
        .small()
        .disabled(disabled)
        .icon(lucide_15_icon(icon))
        .label(label)
        .on_click(move |_, window, app| {
            let _ = weak.update(app, |view, cx| {
                if op(&mut view.dialog_host.smart_art) {
                    view.dialog_host.smart_art.validation_error = None;
                    view.dialog_host.sync_smartart_label_input(window, cx);
                    view.refresh_smartart_dialog_preview();
                    cx.notify();
                }
            });
        })
}

fn build_smartart_tree_toolbar(
    st: &SmartArtDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let at_cap = smartart_total_nodes(&st.nodes) >= rocx_store::MAX_SMARTART_NODES;
    let no_sel = st.selected_node_id.is_none();
    let only_one_root =
        st.nodes.len() <= 1 && st.nodes.first().is_some_and(|n| n.children.is_empty());
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_1()
        .child(smartart_action_btn(
            "sa-add-sib",
            IconName::Plus,
            cat.translate("dialogs.smartArt.addSibling"),
            at_cap,
            weak.clone(),
            SmartArtDialogState::add_sibling,
        ))
        .child(smartart_action_btn(
            "sa-add-ch",
            IconName::ListTree,
            cat.translate("dialogs.smartArt.addChild"),
            at_cap || no_sel,
            weak.clone(),
            SmartArtDialogState::add_child,
        ))
        .child(smartart_action_btn(
            "sa-promote",
            IconName::ListIndentDecrease,
            cat.translate("dialogs.smartArt.promote"),
            no_sel,
            weak.clone(),
            SmartArtDialogState::promote,
        ))
        .child(smartart_action_btn(
            "sa-demote",
            IconName::ListIndentIncrease,
            cat.translate("dialogs.smartArt.demote"),
            no_sel,
            weak.clone(),
            SmartArtDialogState::demote,
        ))
        .child(smartart_action_btn(
            "sa-up",
            IconName::ChevronUp,
            cat.translate("dialogs.smartArt.moveUp"),
            no_sel,
            weak.clone(),
            SmartArtDialogState::move_up,
        ))
        .child(smartart_action_btn(
            "sa-down",
            IconName::ChevronDown,
            cat.translate("dialogs.smartArt.moveDown"),
            no_sel,
            weak.clone(),
            SmartArtDialogState::move_down,
        ))
        .child(smartart_action_btn(
            "sa-del",
            IconName::Trash,
            cat.translate("dialogs.smartArt.deleteNode"),
            no_sel || only_one_root,
            weak,
            SmartArtDialogState::delete_selected,
        ))
        .into_any_element()
}

fn build_smartart_node_list(
    st: &SmartArtDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let mut rows = Vec::new();
    smartart_flatten_rows(&st.nodes, 0, &mut rows);
    let mut list = v_flex()
        .w_full()
        .h(px(154.0))
        .overflow_y_scrollbar()
        .gap_1()
        .p_1p5()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .bg(cx.theme().background);
    for (idx, row) in rows.into_iter().enumerate() {
        let is_sel = st.selected_node_id.as_deref() == Some(row.id.as_str());
        let w = weak.clone();
        let node_id = row.id;
        let indent_px = (row.depth.min(5) as f32) * 14.0;
        let display_lbl = if row.label.is_empty() {
            " ".to_owned()
        } else {
            row.label
        };
        list = list.child(
            div()
                .id(SharedString::from(format!("sa-node-{idx}")))
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(if is_sel {
                    cx.theme().primary
                } else {
                    cx.theme().transparent
                })
                .bg(if is_sel {
                    cx.theme().secondary
                } else {
                    cx.theme().transparent
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_1p5()
                .child(div().w(px(indent_px)))
                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(if is_sel {
                    cx.theme().primary
                } else {
                    cx.theme().muted_foreground
                }))
                .child(div().text_xs().child(display_lbl))
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.smart_art.select_node(&node_id);
                        view.dialog_host.sync_smartart_label_input(window, cx);
                        cx.notify();
                    });
                }),
        );
    }
    list.into_any_element()
}

fn build_smartart_preview_pane(st: &SmartArtDialogState, cat: &Catalog, cx: &App) -> AnyElement {
    let preview_box = if let Some(img) = st.preview_image.clone() {
        gpui_kit::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let _ = window.paint_image(
                    bounds,
                    bounds,
                    gpui_kit::Corners::default(),
                    std::sync::Arc::clone(&img),
                    0,
                    false,
                );
            },
        )
        .size_full()
        .into_any_element()
    } else {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.smartArt.preview"))
            .into_any_element()
    };
    v_flex()
        .w(px(320.0))
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.smartArt.preview"),
            cx,
        ))
        .child(
            div()
                .w(px(320.0))
                .h(px(210.0))
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .bg(cx.theme().background)
                .overflow_hidden()
                .child(preview_box),
        )
        .into_any_element()
}

pub(super) fn build_smartart_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.smart_art;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(build_smartart_layout_grid(st.layout, weak.clone(), cat, cx));
    body.push(build_smartart_palette_row(
        st.palette,
        weak.clone(),
        cat,
        cx,
    ));

    let editor_col = v_flex()
        .flex_1()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.smartArt.nodesHeading"),
            cx,
        ))
        .child(build_smartart_tree_toolbar(st, weak.clone(), cat, cx))
        .child(build_smartart_node_list(st, weak.clone(), cx))
        .child(form_row(
            cat.translate("dialogs.smartArt.nodeLabel"),
            input_control(host, "smartart.node_label", 220.0),
            cx,
        ));
    let preview_col = build_smartart_preview_pane(st, cat, cx);
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .items_start()
            .gap_3()
            .w_full()
            .child(editor_col)
            .child(preview_col)
            .into_any_element(),
    );

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.smart_art.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.smart_art.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_barcode_symbology_tabs(
    selected: BarcodeSymbology,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (
            BarcodeSymbology::QrCode,
            cat.translate("dialogs.barcode.qrCode"),
        ),
        (
            BarcodeSymbology::Code128,
            cat.translate("dialogs.barcode.code128"),
        ),
        (
            BarcodeSymbology::Ean13,
            cat.translate("dialogs.barcode.ean13"),
        ),
        (
            BarcodeSymbology::Code39,
            cat.translate("dialogs.barcode.code39"),
        ),
    ];
    let dd = render_dropdown_selector(
        "bc-symbology-dd",
        &options,
        selected,
        180.0,
        move |sym, window, app| {
            let _ = weak.update(app, |view, cx| {
                if view.dialog_host.barcode.select_symbology(sym) {
                    view.dialog_host.sync_barcode_inputs(window, cx);
                    view.refresh_barcode_dialog_preview();
                    cx.notify();
                }
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.barcode.symbology"), dd, cx)
}

fn build_barcode_ec_row(
    selected: QrErrorCorrection,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (QrErrorCorrection::L, cat.translate("dialogs.barcode.ecLow")),
        (
            QrErrorCorrection::M,
            cat.translate("dialogs.barcode.ecMedium"),
        ),
        (
            QrErrorCorrection::Q,
            cat.translate("dialogs.barcode.ecQuartile"),
        ),
        (
            QrErrorCorrection::H,
            cat.translate("dialogs.barcode.ecHigh"),
        ),
    ];
    let radio = render_radio_selector(
        "bc-ec-radio",
        &options,
        selected,
        true,
        move |level, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.barcode.ec_level = level;
                view.dialog_host.barcode.validation_error = None;
                view.refresh_barcode_dialog_preview();
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.barcode.errorCorrection"), radio, cx)
}

fn build_barcode_swatch_chip(
    chip_id: SharedString,
    hex: &'static str,
    is_bg: bool,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    div()
        .id(chip_id)
        .w(px(18.0))
        .h(px(18.0))
        .rounded_xs()
        .border_1()
        .border_color(cx.theme().border)
        .bg(gpui_kit::rgb(crate::ui::slot_widgets::parse_rgb_hex_u24(
            hex,
        )))
        .cursor_pointer()
        .on_click(move |_, window, app| {
            w_click_swatch(&weak, hex, is_bg, window, app);
        })
        .into_any_element()
}

fn w_click_swatch(
    weak: &WeakEntity<AppWorkspaceView>,
    hex: &'static str,
    is_bg: bool,
    window: &mut Window,
    app: &mut App,
) {
    let _ = weak.update(app, |view, cx| {
        view.dialog_host.syncing_barcode_fields = true;
        if is_bg {
            view.dialog_host.barcode.transparent_bg = false;
            view.dialog_host.barcode.bg_hex_text = hex.to_owned();
            view.dialog_host
                .set_input_text("barcode.bg_hex", hex, window, cx);
        } else {
            view.dialog_host.barcode.fg_hex_text = hex.to_owned();
            view.dialog_host
                .set_input_text("barcode.fg_hex", hex, window, cx);
        }
        view.dialog_host.syncing_barcode_fields = false;
        view.dialog_host.barcode.validation_error = None;
        view.refresh_barcode_dialog_preview();
        cx.notify();
    });
}

fn build_barcode_color_rows(
    st: &BarcodeDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (AnyElement, AnyElement) {
    let mut fg_chips = h_flex().flex_row_dir(cx).flex_wrap().gap_1().items_center();
    for (idx, &hex) in BARCODE_FG_SWATCHES.iter().enumerate() {
        fg_chips = fg_chips.child(build_barcode_swatch_chip(
            SharedString::from(format!("bc-fg-{idx}")),
            hex,
            false,
            weak.clone(),
            cx,
        ));
    }
    let w_fg_sel = weak.clone();
    let w_fg_more = weak.clone();
    let fg_cur = st.fg_hex_text.clone();
    let fg_selector = render_dialog_color_selector(
        "bc-fg-picker",
        &st.fg_hex_text,
        text_color_swatches(),
        cat,
        move |val, window, app| {
            let hex = if val.eq_ignore_ascii_case("auto") {
                "000000".to_owned()
            } else {
                val
            };
            let _ = w_fg_sel.update(app, |view, cx| {
                view.dialog_host.barcode.fg_hex_text = hex.clone();
                view.dialog_host.syncing_barcode_fields = true;
                view.dialog_host
                    .set_input_text("barcode.fg_hex", &hex, window, cx);
                view.dialog_host.syncing_barcode_fields = false;
                view.dialog_host.barcode.validation_error = None;
                view.refresh_barcode_dialog_preview();
                cx.notify();
            });
        },
        move |window, app| {
            let initial = fg_cur.clone();
            let _ = w_fg_more.update(app, |view, cx| {
                view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::InsertBarcode);
                view.open_color_picker_dialog(
                    ColorPickerTarget::DialogField {
                        return_dialog: ActiveDialog::InsertBarcode,
                        field_key: "barcode.fg_hex",
                    },
                    Some(initial),
                    window,
                    cx,
                );
            });
        },
        cx,
    );
    let fg_row = form_row(
        cat.translate("dialogs.barcode.foregroundColor"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_1p5()
            .items_center()
            .child(fg_selector)
            .child(input_control(host, "barcode.fg_hex", 76.0))
            .child(fg_chips),
        cx,
    );

    let w_tr = weak.clone();
    let tr_cb = render_checkbox_line(
        "bc-bg-transparent",
        cat.translate("dialogs.barcode.transparent"),
        st.transparent_bg,
        move |checked, _, app| {
            let _ = w_tr.update(app, |view, cx| {
                view.dialog_host.barcode.transparent_bg = *checked;
                view.dialog_host.barcode.validation_error = None;
                view.refresh_barcode_dialog_preview();
                cx.notify();
            });
        },
    );
    let mut bg_chips = h_flex().flex_row_dir(cx).flex_wrap().gap_1().items_center();
    for (idx, &hex) in BARCODE_BG_SWATCHES.iter().enumerate() {
        bg_chips = bg_chips.child(build_barcode_swatch_chip(
            SharedString::from(format!("bc-bg-{idx}")),
            hex,
            true,
            weak.clone(),
            cx,
        ));
    }
    let w_bg_sel = weak.clone();
    let w_bg_more = weak;
    let bg_cur = st.bg_hex_text.clone();
    let bg_selector = render_dialog_color_selector(
        "bc-bg-picker",
        if st.transparent_bg {
            "clear"
        } else {
            &st.bg_hex_text
        },
        shading_color_swatches(),
        cat,
        move |val, window, app| {
            let _ = w_bg_sel.update(app, |view, cx| {
                if val.eq_ignore_ascii_case("clear") {
                    view.dialog_host.barcode.transparent_bg = true;
                } else {
                    let hex = if val.eq_ignore_ascii_case("auto") {
                        "FFFFFF".to_owned()
                    } else {
                        val
                    };
                    view.dialog_host.barcode.transparent_bg = false;
                    view.dialog_host.barcode.bg_hex_text = hex.clone();
                    view.dialog_host.syncing_barcode_fields = true;
                    view.dialog_host
                        .set_input_text("barcode.bg_hex", &hex, window, cx);
                    view.dialog_host.syncing_barcode_fields = false;
                }
                view.dialog_host.barcode.validation_error = None;
                view.refresh_barcode_dialog_preview();
                cx.notify();
            });
        },
        move |window, app| {
            let initial = bg_cur.clone();
            let _ = w_bg_more.update(app, |view, cx| {
                view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::InsertBarcode);
                view.open_color_picker_dialog(
                    ColorPickerTarget::DialogField {
                        return_dialog: ActiveDialog::InsertBarcode,
                        field_key: "barcode.bg_hex",
                    },
                    Some(initial),
                    window,
                    cx,
                );
            });
        },
        cx,
    );
    let bg_row = form_row(
        cat.translate("dialogs.barcode.backgroundColor"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_1p5()
            .items_center()
            .child(tr_cb)
            .child(bg_selector)
            .child(input_control_disabled(
                host,
                "barcode.bg_hex",
                76.0,
                st.transparent_bg,
            ))
            .child(bg_chips),
        cx,
    );
    (fg_row, bg_row)
}

fn build_barcode_preview_pane(st: &BarcodeDialogState, cat: &Catalog, cx: &App) -> AnyElement {
    let inner = if let Some(img) = st.preview_image.clone() {
        gpui_kit::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let _ = window.paint_image(
                    bounds,
                    bounds,
                    gpui_kit::Corners::default(),
                    std::sync::Arc::clone(&img),
                    0,
                    false,
                );
            },
        )
        .size_full()
        .into_any_element()
    } else {
        let msg = st
            .preview_error
            .clone()
            .unwrap_or_else(|| cat.translate("dialogs.barcode.preview"));
        div()
            .size_full()
            .p_3()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(if st.preview_error.is_some() {
                cx.theme().danger
            } else {
                cx.theme().muted_foreground
            })
            .child(msg)
            .into_any_element()
    };
    v_flex()
        .w(px(236.0))
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.barcode.preview"),
            cx,
        ))
        .child(
            div()
                .w(px(236.0))
                .h(px(220.0))
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .bg(cx.theme().background)
                .overflow_hidden()
                .child(inner),
        )
        .into_any_element()
}

pub(super) fn build_barcode_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.barcode;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(build_barcode_symbology_tabs(
        st.symbology,
        weak.clone(),
        cat,
        cx,
    ));

    let mut left_col = v_flex().flex_1().gap_2p5().child(form_row(
        cat.translate("dialogs.barcode.payload"),
        input_control(host, "barcode.payload", 290.0),
        cx,
    ));
    if st.symbology == BarcodeSymbology::QrCode {
        left_col = left_col.child(build_barcode_ec_row(st.ec_level, weak.clone(), cat, cx));
    }
    let (fg_row, bg_row) = build_barcode_color_rows(st, host, weak.clone(), cat, cx);
    left_col = left_col.child(fg_row).child(bg_row);

    let w_txt = weak.clone();
    left_col = left_col.child(render_checkbox_line(
        "bc-show-human-text",
        cat.translate("dialogs.barcode.showHumanText"),
        st.show_human_text,
        move |checked, _, app| {
            let _ = w_txt.update(app, |view, cx| {
                view.dialog_host.barcode.show_human_text = *checked;
                view.dialog_host.barcode.validation_error = None;
                view.refresh_barcode_dialog_preview();
                cx.notify();
            });
        },
    ));

    let sys = st.measurement_system;
    let dim_kind = StepperValueKind::LengthPt {
        step_pt: default_length_step_pt(sys),
        min_pt: 18.0,
        max_pt: 720.0,
    };
    let width_row = form_row(
        cat.translate("dialogs.barcode.width"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "barcode.width",
                kind: dim_kind,
                system: sys,
                width_px: 148.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let height_row = form_row(
        cat.translate("dialogs.barcode.height"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "barcode.height",
                kind: dim_kind,
                system: sys,
                width_px: 148.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    left_col = left_col.child(width_row).child(height_row);

    let preview_col = build_barcode_preview_pane(st, cat, cx);
    body.push(scrollable_tab_panel(
        "barcode-tab-scroll",
        vec![
            h_flex()
                .flex_row_dir(cx)
                .items_start()
                .gap_3()
                .w_full()
                .min_w_0()
                .child(left_col.min_w_0())
                .child(preview_col)
                .into_any_element(),
        ],
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.barcode.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.barcode.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_media_ole_tabs(
    selected: MediaOleTab,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (MediaOleTab::Ole, cat.translate("dialogs.mediaOle.tabOle")),
        (
            MediaOleTab::Media,
            cat.translate("dialogs.mediaOle.tabMedia"),
        ),
        (
            MediaOleTab::Online,
            cat.translate("dialogs.mediaOle.tabOnline"),
        ),
    ];
    let radio = render_radio_selector(
        "mo-kind-radio",
        &options,
        selected,
        true,
        move |tab, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.media_ole.active_tab = tab;
                view.dialog_host.media_ole.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.mediaOle.kindLabel"), radio, cx)
}

fn build_media_ole_notice_box(text: String, icon_name: IconName, cx: &App) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .p_2p5()
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .child(lucide_15_icon(icon_name))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(text),
        )
        .into_any_element()
}

fn build_media_ole_existing_card(
    summary: &EmbeddedObjectSummary,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut actions = h_flex().flex_row_dir(cx).gap_1p5().items_center();
    if summary.kind != EmbeddedObjectKind::OnlineMedia {
        let nid = summary.node_id.0;
        let fname = summary
            .filename
            .clone()
            .unwrap_or_else(|| format!("attachment_{nid}"));
        let w_ext = weak.clone();
        actions = actions.child(
            Button::new("mo-extract-copy")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::Download))
                .label(cat.translate("dialogs.mediaOle.extractButton"))
                .on_click(move |_, window, app| {
                    let fname_cloned = fname.clone();
                    let _ = w_ext.update(app, |view, cx| {
                        view.open_native_extract_media_dialog(nid, &fname_cloned, window, cx);
                    });
                }),
        );
    }
    let nid_rm = summary.node_id.0;
    actions = actions.child(
        Button::new("mo-remove-existing")
            .danger()
            .small()
            .icon(lucide_15_icon(IconName::Trash))
            .label(cat.translate("dialogs.mediaOle.removeButton"))
            .on_click(move |_, window, app| {
                if let Ok(cmd_id) = CommandId::new("media.remove") {
                    let req = CommandRequest::new(cmd_id, json!({ "nodeId": nid_rm }));
                    let _ = weak.update(app, |view, cx| {
                        apply_and_close_dialog(view, &[req], window, cx);
                    });
                }
            }),
    );

    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_2()
        .p_2p5()
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .child(
            v_flex()
                .gap_0p5()
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .gap_1p5()
                        .items_center()
                        .child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_xs()
                                .bg(cx.theme().primary)
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(cx.theme().primary_foreground)
                                .child(summary.kind_badge.clone()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(summary.label.clone()),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(summary.size_label.clone()),
                ),
        )
        .child(actions)
        .into_any_element()
}

pub(super) fn build_media_ole_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.media_ole;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    if let Some(summary) = &st.editing_summary {
        body.push(build_media_ole_existing_card(
            summary,
            weak.clone(),
            cat,
            cx,
        ));
    }
    body.push(build_media_ole_tabs(st.active_tab, weak.clone(), cat, cx));

    let mut tab_body: Vec<AnyElement> = Vec::new();
    match st.active_tab {
        MediaOleTab::Ole => {
            let w_pick = weak.clone();
            let browse_btn = Button::new("mo-browse-ole")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::FolderOpen))
                .label(cat.translate("dialogs.mediaOle.browseFile"))
                .on_click(move |_, window, app| {
                    let _ = w_pick.update(app, |view, cx| {
                        view.open_native_file_dialog(FileDialogKind::OleAttachment, window, cx);
                    });
                });
            tab_body.push(form_row(
                cat.translate("dialogs.mediaOle.olePath"),
                h_flex()
                    .flex_row_dir(cx)
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(input_control_full_width(host, "media_ole.ole_path")),
                    )
                    .child(browse_btn),
                cx,
            ));
            let w_cb = weak.clone();
            tab_body.push(render_checkbox_line(
                "mo-display-icon",
                cat.translate("dialogs.mediaOle.displayAsIcon"),
                st.display_as_icon,
                move |checked, _, app| {
                    let _ = w_cb.update(app, |view, cx| {
                        view.dialog_host.media_ole.display_as_icon = *checked;
                        cx.notify();
                    });
                },
            ));
            tab_body.push(build_media_ole_notice_box(
                cat.translate("dialogs.mediaOle.allowedOleNote"),
                IconName::Paperclip,
                cx,
            ));
        }
        MediaOleTab::Media => {
            let w_pick = weak.clone();
            let browse_media = Button::new("mo-browse-media")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::FolderOpen))
                .label(cat.translate("dialogs.mediaOle.browseFile"))
                .on_click(move |_, window, app| {
                    let _ = w_pick.update(app, |view, cx| {
                        view.open_native_file_dialog(FileDialogKind::EmbeddedMedia, window, cx);
                    });
                });
            tab_body.push(form_row(
                cat.translate("dialogs.mediaOle.mediaPath"),
                h_flex()
                    .flex_row_dir(cx)
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(input_control_full_width(host, "media_ole.media_path")),
                    )
                    .child(browse_media),
                cx,
            ));
            tab_body.push(form_row(
                cat.translate("dialogs.mediaOle.labelField"),
                input_control_full_width(host, "media_ole.label"),
                cx,
            ));
            let w_poster = weak.clone();
            let browse_poster = Button::new("mo-browse-poster")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::Image))
                .label(cat.translate("dialogs.mediaOle.browsePoster"))
                .on_click(move |_, window, app| {
                    let _ = w_poster.update(app, |view, cx| {
                        view.open_native_file_dialog(FileDialogKind::MediaPoster, window, cx);
                    });
                });
            tab_body.push(form_row(
                cat.translate("dialogs.mediaOle.posterPath"),
                h_flex()
                    .flex_row_dir(cx)
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(input_control_full_width(host, "media_ole.poster_path")),
                    )
                    .child(browse_poster),
                cx,
            ));
            tab_body.push(build_media_ole_notice_box(
                cat.translate("dialogs.mediaOle.allowedMediaNote"),
                IconName::Film,
                cx,
            ));
        }
        MediaOleTab::Online => {
            tab_body.push(form_row(
                cat.translate("dialogs.mediaOle.onlineUrl"),
                input_control_full_width(host, "media_ole.online_url"),
                cx,
            ));
            tab_body.push(form_row(
                cat.translate("dialogs.mediaOle.labelField"),
                input_control_full_width(host, "media_ole.label"),
                cx,
            ));
        }
    }
    body.push(scrollable_tab_panel("media-ole-tab-scroll", tab_body));

    body.push(build_media_ole_notice_box(
        cat.translate("dialogs.mediaOle.securityNotice"),
        IconName::FileLock,
        cx,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.media_ole.to_commands(c) {
                    Ok(cmds) if cmds.is_empty() => close_active_modal(view, window, cx),
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.media_ole.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_image_size_wrap_section(
    st: &ImageDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let units = [
        (
            ImageDimensionUnit::Mm,
            ImageDimensionUnit::Mm.suffix().to_owned(),
        ),
        (
            ImageDimensionUnit::Cm,
            ImageDimensionUnit::Cm.suffix().to_owned(),
        ),
        (
            ImageDimensionUnit::Pt,
            ImageDimensionUnit::Pt.suffix().to_owned(),
        ),
        (
            ImageDimensionUnit::Px,
            ImageDimensionUnit::Px.suffix().to_owned(),
        ),
        (
            ImageDimensionUnit::In,
            ImageDimensionUnit::In.suffix().to_owned(),
        ),
    ];
    let w_unit = weak.clone();
    body.push(form_row(
        cat.translate("image.units"),
        render_dropdown_selector(
            "img-unit-dd",
            &units,
            st.unit,
            120.0,
            move |unit_val, window, app| {
                let _ = w_unit.update(app, |view, cx| {
                    view.dialog_host.image.set_unit(unit_val);
                    view.dialog_host.set_image_dimension_inputs(window, cx);
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let img_dim_kind = StepperValueKind::LengthInUnit {
        unit: st.unit.to_length_unit(),
        step_pt: image_unit_step_pt(st.unit),
        min_pt: 1.0,
        max_pt: 1584.0,
    };
    let img_sys = match st.unit {
        ImageDimensionUnit::In => MeasurementSystem::Imperial,
        _ => MeasurementSystem::Metric,
    };
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.imageProperties.widthLabel"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "image.width",
                    kind: img_dim_kind,
                    system: img_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.imageProperties.heightLabel"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "image.height",
                    kind: img_dim_kind,
                    system: img_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    let w_lock = weak.clone();
    body.push(render_checkbox_line(
        "img-lock-ar",
        cat.translate("dialogs.imageProperties.lockAspectRatio"),
        st.lock_aspect_ratio,
        move |checked, _, app| {
            let _ = w_lock.update(app, |view, cx| {
                view.dialog_host.image.lock_aspect_ratio = *checked;
                if *checked {
                    view.dialog_host.image.sync_aspect_ratio_from_current();
                }
                cx.notify();
            });
        },
    ));
    let wraps = [
        ("inline", cat.translate("imageWrap.inline")),
        ("square", cat.translate("imageWrap.square")),
        ("tight", cat.translate("imageWrap.tight")),
        ("through", cat.translate("imageWrap.through")),
        ("topAndBottom", cat.translate("imageWrap.topAndBottom")),
        ("none", cat.translate("imageWrap.inFrontOfText")),
        ("behindText", cat.translate("imageWrap.behindText")),
    ];
    let selected_wrap = wraps
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.wrap_mode)
        .unwrap_or("inline");
    let w_wrap = weak.clone();
    body.push(form_row(
        cat.translate("dialogs.imageProperties.textWrapping"),
        render_dropdown_selector(
            "img-wrap-dd",
            &wraps,
            selected_wrap,
            200.0,
            move |val, _, app| {
                let _ = w_wrap.update(app, |view, cx| {
                    view.dialog_host.image.wrap_mode = val.to_owned();
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let w_fh = weak.clone();
    let w_fv = weak.clone();
    let tf_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .items_center()
        .child(render_numeric_stepper(
            host,
            weak,
            NumericStepperConfig {
                key: "image.rot",
                kind: StepperValueKind::AngleDeg,
                system: MeasurementSystem::Metric,
                width_px: 138.0,
                cat,
            },
            cx,
        ))
        .child(
            option_pill_with_icon(
                "img-fh",
                IconName::FlipHorizontal2,
                cat.translate("imageTransform.flipHorizontal"),
                st.flip_h,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_fh.update(app, |v, cx| {
                    v.dialog_host.image.flip_h = !v.dialog_host.image.flip_h;
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                "img-fv",
                IconName::FlipVertical2,
                cat.translate("imageTransform.flipVertical"),
                st.flip_v,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_fv.update(app, |v, cx| {
                    v.dialog_host.image.flip_v = !v.dialog_host.image.flip_v;
                    cx.notify();
                });
            }),
        )
        .into_any_element();
    body.push(form_row(cat.translate("image.rotationDeg"), tf_row, cx));
}

fn build_image_crop_section(
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let crop_kind = StepperValueKind::Percent {
        step: 1.0,
        min: 0.0,
        max: 99.0,
    };
    body.push(form_grid_pair(
        form_row(
            cat.translate("imageProperties.cropLeft"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "image.crop_l",
                    kind: crop_kind,
                    system: MeasurementSystem::Metric,
                    width_px: 140.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("imageProperties.cropRight"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "image.crop_r",
                    kind: crop_kind,
                    system: MeasurementSystem::Metric,
                    width_px: 140.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    body.push(form_grid_pair(
        form_row(
            cat.translate("imageProperties.cropTop"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "image.crop_t",
                    kind: crop_kind,
                    system: MeasurementSystem::Metric,
                    width_px: 140.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("imageProperties.cropBottom"),
            render_numeric_stepper(
                host,
                weak,
                NumericStepperConfig {
                    key: "image.crop_b",
                    kind: crop_kind,
                    system: MeasurementSystem::Metric,
                    width_px: 140.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
}

fn build_image_metadata_section(
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let decorative = host.image.decorative;
    body.push(render_checkbox_line(
        "image-decorative",
        cat.translate("dialogs.imageProperties.markAsDecorative"),
        decorative,
        move |v, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.image.decorative = *v;
                cx.notify();
            });
        },
    ));
    body.push(form_row(
        cat.translate("dialogs.imageProperties.altText"),
        input_control_disabled(host, "image.alt", 280.0, decorative),
        cx,
    ));
    body.push(form_row(
        cat.translate("stylesDialog.styleName"),
        input_control(host, "image.title", 280.0),
        cx,
    ));
    body.push(form_row(
        cat.translate("imageProperties.hyperlink"),
        input_control(host, "image.link", 280.0),
        cx,
    ));
}

pub(super) fn build_hyperlink_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.hyperlink;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(form_row(
        cat.translate("hyperlinkPopup.displayTextPlaceholder"),
        input_control_full_width(host, "hyperlink.text"),
        cx,
    ));
    body.push(form_row(
        cat.translate("hyperlinkPopup.urlLabel"),
        input_control_full_width(host, "hyperlink.url"),
        cx,
    ));
    body.push(form_row(
        cat.translate("dialogs.bookmark.name"),
        input_control_full_width(host, "hyperlink.anchor"),
        cx,
    ));
    body.push(form_row(
        cat.translate("hyperlinkPopup.tooltip"),
        input_control_full_width(host, "hyperlink.tip"),
        cx,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.hyperlink.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.hyperlink.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

pub(super) fn build_bookmark_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.bookmark;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(form_row(
        cat.translate("dialogs.bookmark.name"),
        input_control(host, "bookmark.name", 260.0),
        cx,
    ));

    let mut list = v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_2()
        .p_2p5();
    if st.existing.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.bookmark.empty")),
        );
    } else {
        for (idx, name) in st.existing.iter().enumerate() {
            let w_sel = weak.clone();
            let chosen = st.selected.as_deref() == Some(name.as_str());
            let name_owned = name.clone();
            list = list.child(
                option_pill(
                    SharedString::from(format!("bm-item-{idx}")),
                    name.clone(),
                    chosen,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_sel.update(app, |view, cx| {
                        view.dialog_host.bookmark.selected = Some(name_owned.clone());
                        view.dialog_host.bookmark.name = name_owned.clone();
                        view.dialog_host
                            .set_input_text("bookmark.name", &name_owned, window, cx);
                        cx.notify();
                    });
                }),
            );
        }
    }
    body.push(
        div()
            .w_full()
            .h(px(160.0))
            .flex_shrink_0()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(list)
            .into_any_element(),
    );

    let w_add = weak.clone();
    let w_del = weak.clone();
    let w_close = weak;
    let action_row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .justify_flex_end()
        .gap_2()
        .child({
            let can_add = st.can_add();
            super::option_pill_with_icon_and_mnemonic(
                "bm-add-btn",
                IconName::BookmarkPlus,
                Some('A'),
                &cat.translate("dialogs.bookmark.add"),
                can_add,
                cx,
            )
            .disabled(!can_add)
            .on_click(move |_, window, app| {
                let _ = w_add.update(app, |view, cx| {
                    let c = rocx_i18n::catalog(view.state.session.locale());
                    match view.dialog_host.bookmark.add_command(c) {
                        Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                        Err(err) => {
                            view.dialog_host.bookmark.validation_error = Some(err);
                            cx.notify();
                        }
                    }
                });
            })
        })
        .child(
            super::option_pill_with_icon_and_mnemonic(
                "bm-del-btn",
                IconName::Trash,
                Some('D'),
                &cat.translate("dialogs.bookmark.delete"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_del.update(app, |view, cx| {
                    if let Some(cmd) = view.dialog_host.bookmark.delete_command() {
                        match apply_dialog_commands(view, &[cmd], window, cx) {
                            Ok(()) => {
                                view.dialog_host.bookmark =
                                    BookmarkDialogState::from_session(&view.state.session);
                                let next_name = view.dialog_host.bookmark.name.clone();
                                view.dialog_host.set_input_text(
                                    "bookmark.name",
                                    &next_name,
                                    window,
                                    cx,
                                );
                            }
                            Err(err) => {
                                view.dialog_host.bookmark.validation_error = Some(err);
                            }
                        }
                    }
                    cx.notify();
                });
            }),
        )
        .into_any_element();
    body.push(action_row);

    let footer = super::dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

fn build_equation_mode_and_placement_bar(
    st: &EquationDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_mode = weak.clone();
    let mode_options = [
        (
            EquationInputMode::Latex,
            cat.translate("dialogs.equation.latexMode"),
        ),
        (
            EquationInputMode::Linear,
            cat.translate("dialogs.equation.linearMode"),
        ),
    ];
    let mode_radio = render_radio_selector(
        "eq-mode-radio",
        &mode_options,
        st.mode,
        true,
        move |mode, _, app| {
            let _ = w_mode.update(app, |view, cx| {
                view.dialog_host.equation.mode = mode;
                view.dialog_host.equation.validation_error = None;
                view.refresh_equation_dialog_preview();
                cx.notify();
            });
        },
        cx,
    );
    let mode_group = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.equation.modeLabel")),
        )
        .child(div().flex_1().min_w_0().child(mode_radio))
        .into_any_element();

    let place_options = [
        (false, cat.translate("dialogs.equation.inlineMode")),
        (true, cat.translate("dialogs.equation.displayMode")),
    ];
    let place_radio = render_radio_selector(
        "eq-place-radio",
        &place_options,
        st.display,
        true,
        move |display, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.equation.display = display;
                view.dialog_host.equation.validation_error = None;
                view.refresh_equation_dialog_preview();
                cx.notify();
            });
        },
        cx,
    );
    let place_group = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.equation.placementLabel")),
        )
        .child(div().flex_1().min_w_0().child(place_radio))
        .into_any_element();

    form_grid_pair(mode_group, place_group, cx)
}

fn build_equation_preview_pane(st: &EquationDialogState, cat: &Catalog, cx: &App) -> AnyElement {
    let preview_body = if let Some(img) = st.preview_image.clone() {
        gpui_kit::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let _ = window.paint_image(
                    bounds,
                    bounds,
                    gpui_kit::Corners::default(),
                    std::sync::Arc::clone(&img),
                    0,
                    false,
                );
            },
        )
        .size_full()
        .into_any_element()
    } else if let Some(ref err) = st.preview_error {
        div()
            .size_full()
            .px_3()
            .flex()
            .items_center()
            .justify_center()
            .bg(cx.theme().danger.opacity(0.12))
            .text_xs()
            .text_color(cx.theme().foreground)
            .child(format_latex_error(err, cat))
            .into_any_element()
    } else {
        div()
            .size_full()
            .px_3()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.equation.emptyPreview"))
            .into_any_element()
    };

    v_flex()
        .w_full()
        .gap_1()
        .child(section_heading(
            cat.translate("dialogs.equation.previewHeading"),
            cx,
        ))
        .child(
            div()
                .w_full()
                .h(px(108.0))
                .border_1()
                .border_color(if st.preview_error.is_some() {
                    cx.theme().danger
                } else {
                    cx.theme().border
                })
                .rounded_md()
                .bg(cx.theme().background)
                .overflow_hidden()
                .child(preview_body),
        )
        .into_any_element()
}

fn build_equation_structure_palette(
    st: &EquationDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut tabs = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for (idx, &category) in EquationStructureCategory::ALL.iter().enumerate() {
        let w = weak.clone();
        tabs = tabs.child(
            option_pill(
                format!("eq-struct-cat-{idx}"),
                cat.translate(category.label_key()),
                st.active_structure_cat == category,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.equation.active_structure_cat = category;
                    cx.notify();
                });
            }),
        );
    }

    let mut chips = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for tpl in st.active_structure_cat.templates() {
        let w = weak.clone();
        let latex = tpl.latex;
        chips = chips.child(
            Button::new(SharedString::from(format!("eq-tpl-{}", tpl.id_suffix)))
                .outline()
                .small()
                .label(tpl.display_label)
                .tooltip(latex)
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.equation.insert_structure_template(latex);
                        view.dialog_host.sync_equation_text_input(window, cx);
                        view.refresh_equation_dialog_preview();
                        cx.notify();
                    });
                }),
        );
    }

    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.equation.structuresHeading"),
            cx,
        ))
        .child(tabs)
        .child(chips)
        .into_any_element()
}

fn build_equation_symbol_palette(
    st: &EquationDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut tabs = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for (idx, &category) in EquationSymbolCategory::ALL.iter().enumerate() {
        let w = weak.clone();
        tabs = tabs.child(
            option_pill(
                format!("eq-sym-cat-{idx}"),
                cat.translate(category.label_key()),
                st.active_symbol_cat == category,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.equation.active_symbol_cat = category;
                    cx.notify();
                });
            }),
        );
    }

    let mut grid = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for (idx, sym) in st.active_symbol_cat.items().iter().enumerate() {
        let w = weak.clone();
        let latex = sym.latex;
        let glyph = sym.glyph;
        grid = grid.child(
            Button::new(SharedString::from(format!("eq-sym-{idx}")))
                .outline()
                .small()
                .label(glyph)
                .tooltip(latex)
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.equation.insert_symbol(latex, glyph);
                        view.dialog_host.sync_equation_text_input(window, cx);
                        view.refresh_equation_dialog_preview();
                        cx.notify();
                    });
                }),
        );
    }

    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.equation.symbolsHeading"),
            cx,
        ))
        .child(tabs)
        .child(grid)
        .into_any_element()
}

pub(super) fn build_equation_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.equation;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let form_items = vec![
        build_equation_mode_and_placement_bar(st, weak.clone(), cat, cx),
        v_flex()
            .w_full()
            .gap_1()
            .child(section_heading(
                cat.translate("dialogs.equation.sourceLabel"),
                cx,
            ))
            .child(input_control(&ws.dialog_host, "equation.text", 708.0))
            .into_any_element(),
        build_equation_preview_pane(st, cat, cx),
        build_equation_structure_palette(st, weak.clone(), cat, cx),
        build_equation_symbol_palette(st, weak.clone(), cat, cx),
    ];
    body.push(scrollable_dialog_body("equation-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.equation.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.equation.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

pub(super) fn build_watermark_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.watermark;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let w_kind = weak.clone();
    let kind_idx = match st.kind.as_str() {
        "text" => 1,
        "picture" => 2,
        _ => 0,
    };
    body.push(form_row(
        cat.translate("dialogs.watermark.kind"),
        RadioGroup::horizontal("wm-kind")
            .selected_index(Some(kind_idx))
            .children([
                Radio::new("wm-none").label(cat.translate("dialogs.watermark.noWatermark")),
                Radio::new("wm-text").label(cat.translate("dialogs.watermark.text")),
                Radio::new("wm-picture").label(cat.translate("dialogs.watermark.picture")),
            ])
            .on_change(move |idx, _, app| {
                let _ = w_kind.update(app, |view, cx| {
                    view.dialog_host.watermark.kind = match *idx {
                        1 => "text",
                        2 => "picture",
                        _ => "none",
                    }
                    .to_owned();
                    view.dialog_host.watermark.validation_error = None;
                    cx.notify();
                });
            }),
        cx,
    ));

    let mut mode_body = Vec::new();
    if st.kind == "text" {
        mode_body.extend(build_text_watermark_fields(
            ws,
            st,
            host,
            weak.clone(),
            cat,
            cx,
        ));
    } else if st.kind == "picture" {
        mode_body.extend(build_picture_watermark_fields(
            st,
            host,
            weak.clone(),
            cat,
            cx,
        ));
    }
    body.push(scrollable_tab_panel("watermark-tab-scroll", mode_body));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.watermark.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.watermark.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_watermark_font_picker(
    ws: &AppWorkspaceView,
    current_family: &str,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let pkg_fonts = collect_package_font_names(ws.state.session.package());
    let families = if pkg_fonts.is_empty() {
        vec![
            "Calibri".to_owned(),
            "Arial".to_owned(),
            "Cambria".to_owned(),
            "Georgia".to_owned(),
            "Times New Roman".to_owned(),
            "Segoe UI".to_owned(),
        ]
    } else {
        pkg_fonts
    };
    let active = current_family.trim().to_owned();
    let label = if active.is_empty() {
        cat.translate("revisions.formattingDetails.default")
    } else {
        active.clone()
    };
    let w_menu = weak.clone();
    Button::new("wm-font-picker")
        .small()
        .outline()
        .min_w(px(140.0))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().text_xs().child(label))
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            menu = menu.scrollable(true).max_h(px(240.0));
            for fam in families.iter() {
                let w = w_menu.clone();
                let picked = fam.clone();
                let checked = active.eq_ignore_ascii_case(fam);
                menu = menu.item(PopupMenuItem::new(fam.clone()).checked(checked).on_click(
                    move |_, window, app| {
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.watermark.font_family = picked.clone();
                            view.dialog_host
                                .set_input_text("watermark.font", &picked, window, cx);
                            cx.notify();
                        });
                    },
                ));
            }
            menu
        })
        .into_any_element()
}

fn build_text_watermark_fields(
    ws: &AppWorkspaceView,
    st: &WatermarkDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let w_diag = weak.clone();
    let w_semi = weak.clone();
    let w_col_sel = weak.clone();
    let w_col_more = weak.clone();
    let cur_wm_hex = st.color_hex.clone();
    let font_picker = build_watermark_font_picker(ws, &st.font_family, &weak, cat, cx);
    let color_picker = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1p5()
        .child(render_dialog_color_selector(
            "wm-color-sel",
            &st.color_hex,
            text_color_swatches(),
            cat,
            move |hex, window, app| {
                let _ = w_col_sel.update(app, |view, cx| {
                    view.dialog_host.watermark.color_hex = hex.clone();
                    view.dialog_host
                        .set_input_text("watermark.color", &hex, window, cx);
                    view.dialog_host.watermark.validation_error = None;
                    cx.notify();
                });
            },
            move |window, app| {
                let initial = cur_wm_hex.clone();
                let _ = w_col_more.update(app, |view, cx| {
                    view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::Watermark);
                    view.open_color_picker_dialog(
                        ColorPickerTarget::DialogField {
                            return_dialog: ActiveDialog::Watermark,
                            field_key: "watermark.color",
                        },
                        Some(initial),
                        window,
                        cx,
                    );
                });
            },
            cx,
        ))
        .child(input_control(host, "watermark.color", 96.0))
        .into_any_element();
    vec![
        form_row(
            cat.translate("dialogs.watermark.textLabel"),
            input_control_full_width(host, "watermark.text"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.watermark.font"),
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(font_picker)
                .child(input_control(host, "watermark.font", 150.0))
                .into_any_element(),
            cx,
        ),
        form_row(cat.translate("dialogs.watermark.color"), color_picker, cx),
        h_flex()
            .flex_row_dir(cx)
            .gap_3()
            .child(render_checkbox_line(
                "wm-diag",
                cat.translate("watermark.diagonal"),
                st.diagonal,
                move |v, _, app| {
                    let _ = w_diag.update(app, |view, cx| {
                        view.dialog_host.watermark.diagonal = *v;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "wm-semi",
                cat.translate("watermark.semitransparent"),
                st.semitransparent,
                move |v, _, app| {
                    let _ = w_semi.update(app, |view, cx| {
                        view.dialog_host.watermark.semitransparent = *v;
                        cx.notify();
                    });
                },
            ))
            .into_any_element(),
    ]
}

fn build_picture_watermark_fields(
    st: &WatermarkDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let w_browse = weak.clone();
    let pic_row = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .child(input_control(host, "watermark.pic_path", 210.0))
        .child(
            Button::new("wm-browse-pic")
                .outline()
                .icon(lucide_15_icon(IconName::FolderOpen))
                .label(cat.translate("dialogs.watermark.selectPicture"))
                .on_click(move |_, window, app| {
                    let _ = w_browse.update(app, |view, cx| {
                        view.open_native_file_dialog(FileDialogKind::WatermarkImage, window, cx);
                    });
                }),
        )
        .into_any_element();

    let scale_presets = [
        ("auto", cat.translate("dialogs.watermark.auto")),
        ("100%", "100%".to_owned()),
        ("150%", "150%".to_owned()),
        ("200%", "200%".to_owned()),
    ];
    let trimmed_scale = st.picture_scale_pct.trim();
    let matched_scale = scale_presets
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| {
            trimmed_scale.eq_ignore_ascii_case(v)
                || (v == "auto"
                    && trimmed_scale.eq_ignore_ascii_case(&cat.translate("dialogs.watermark.auto")))
        })
        .unwrap_or("");
    let (scale_labels, scale_idx) = dropdown_presets_with_custom(
        &scale_presets,
        &matched_scale,
        &cat.translate("dialogs.caption.labelOther"),
    );
    let scale_vals: Vec<&'static str> = scale_presets.iter().map(|(v, _)| *v).collect();
    let w_sc = weak.clone();
    let scale_dd = render_dropdown_index_selector(
        "wm-sc-dd",
        &scale_labels,
        Some(scale_idx),
        120.0,
        move |idx, window, app| {
            if let Some(&val) = scale_vals.get(idx) {
                let _ = w_sc.update(app, |view, cx| {
                    view.dialog_host.watermark.picture_scale_pct = val.to_owned();
                    view.dialog_host
                        .set_input_text("watermark.pic_scale", val, window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    );
    let scale_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(scale_dd)
        .child(input_control(host, "watermark.pic_scale", 95.0));

    let w_wash = weak;
    vec![
        form_row(cat.translate("dialogs.watermark.picture"), pic_row, cx),
        form_row(
            cat.translate("dialogs.watermark.scale"),
            scale_row.into_any_element(),
            cx,
        ),
        render_checkbox_line(
            "wm-pic-washout",
            cat.translate("dialogs.watermark.washout"),
            st.picture_washout,
            move |v, _, app| {
                let _ = w_wash.update(app, |view, cx| {
                    view.dialog_host.watermark.picture_washout = *v;
                    cx.notify();
                });
            },
        ),
    ]
}

pub(super) fn build_drop_cap_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.drop_cap;
    let mode_idx = match st.mode {
        DropCapMode::None => 0,
        DropCapMode::Dropped => 1,
        DropCapMode::InMargin => 2,
    };
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items: Vec<AnyElement> = Vec::new();
    let w_mode = weak.clone();
    form_items.push(form_row(
        cat.translate("dropCap.title"),
        RadioGroup::horizontal("dropcap-mode")
            .selected_index(Some(mode_idx))
            .children([
                Radio::new("dropcap-none").label(cat.translate("dropCap.none")),
                Radio::new("dropcap-dropped").label(cat.translate("dropCap.dropped")),
                Radio::new("dropcap-margin").label(cat.translate("dropCap.inMargin")),
            ])
            .on_change(move |idx, _, app| {
                let _ = w_mode.update(app, |view, cx| {
                    view.dialog_host.drop_cap.mode = match *idx {
                        1 => DropCapMode::Dropped,
                        2 => DropCapMode::InMargin,
                        _ => DropCapMode::None,
                    };
                    view.dialog_host.drop_cap.validation_error = None;
                    cx.notify();
                });
            })
            .into_any_element(),
        cx,
    ));

    form_items.push(form_row(
        cat.translate("dropCap.font"),
        input_control(host, "dropcap.font", 220.0),
        cx,
    ));

    let lines_row = form_row(
        cat.translate("dropCap.linesToDrop"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "dropcap.lines",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: i32::from(DropCapSpec::MIN_LINES),
                    max: i32::from(DropCapSpec::MAX_LINES),
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let chars_row = form_row(
        cat.translate("dropCap.charCount"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "dropcap.chars",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: i32::from(DropCapSpec::MIN_CHARS),
                    max: i32::from(DropCapSpec::MAX_CHARS),
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    form_items.push(form_grid_pair(lines_row, chars_row, cx));

    form_items.push(form_row(
        cat.translate("dropCap.distanceFromText"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "dropcap.distance",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 1.0,
                    min_pt: 0.0,
                    max_pt: 72.0,
                },
                system: ws.state.measurement_system,
                width_px: 164.0,
                cat,
            },
            cx,
        ),
        cx,
    ));

    form_items.push(render_drop_cap_live_preview(st, cat, cx));
    body.push(scrollable_dialog_body("dropcap-body-scroll", form_items));
    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.drop_cap.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.drop_cap.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn render_line_numbers_restart_row(
    st: &LineNumbersDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let restart_idx = match st.restart {
        LineNumberRestart::NewPage => 0,
        LineNumberRestart::NewSection => 1,
        LineNumberRestart::Continuous => 2,
    };
    let w_restart = weak;
    form_row(
        cat.translate("dialogs.lineNumbers.restartMode"),
        RadioGroup::vertical("ln-restart")
            .selected_index(Some(restart_idx))
            .children([
                Radio::new("ln-page").label(cat.translate("dialogs.lineNumbers.restartEachPage")),
                Radio::new("ln-section")
                    .label(cat.translate("dialogs.lineNumbers.restartEachSection")),
                Radio::new("ln-cont").label(cat.translate("dialogs.lineNumbers.continuous")),
            ])
            .on_change(move |idx, _, app| {
                let _ = w_restart.update(app, |view, cx| {
                    view.dialog_host.line_numbers.restart = match *idx {
                        1 => LineNumberRestart::NewSection,
                        2 => LineNumberRestart::Continuous,
                        _ => LineNumberRestart::NewPage,
                    };
                    view.dialog_host.line_numbers.validation_error = None;
                    cx.notify();
                });
            })
            .into_any_element(),
        cx,
    )
}

pub(super) fn build_line_numbers_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.line_numbers;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items: Vec<AnyElement> = Vec::new();
    let w_en = weak.clone();
    form_items.push(render_checkbox_line(
        "ln-enable",
        cat.translate("dialogs.lineNumbers.addLineNumbering"),
        st.enabled,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_en.update(app, |view, cx| {
                view.dialog_host.line_numbers.enabled = next;
                view.dialog_host.line_numbers.validation_error = None;
                cx.notify();
            });
        },
    ));
    form_items.push(render_line_numbers_restart_row(st, weak.clone(), cat, cx));

    let start_row = form_row(
        cat.translate("dialogs.lineNumbers.startAt"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "ln.start",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 32_767,
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let count_row = form_row(
        cat.translate("dialogs.lineNumbers.countBy"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "ln.count_by",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 100,
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    form_items.push(form_grid_pair(start_row, count_row, cx));

    form_items.push(form_row(
        cat.translate("dialogs.lineNumbers.fromText"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "ln.distance",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 2.0,
                    min_pt: 0.0,
                    max_pt: 720.0,
                },
                system: ws.state.measurement_system,
                width_px: 164.0,
                cat,
            },
            cx,
        ),
        cx,
    ));

    let w_sup = weak.clone();
    form_items.push(render_checkbox_line(
        "ln-suppress",
        cat.translate("dialogs.lineNumbers.suppressParagraph"),
        st.suppress_paragraph,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_sup.update(app, |view, cx| {
                view.dialog_host.line_numbers.suppress_paragraph = next;
                view.dialog_host.line_numbers.validation_error = None;
                cx.notify();
            });
        },
    ));
    form_items.push(render_line_numbers_live_preview(st, cat, cx));
    body.push(scrollable_dialog_body("linenum-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.line_numbers.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.line_numbers.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn multilevel_preset_row(
    st: &MultilevelListDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    const PRESETS: [(&str, &str); 5] = [
        ("decimalOutline", "dialogs.multilevelList.presetDecimal"),
        (
            "headingChapter",
            "dialogs.multilevelList.presetHeadingChapter",
        ),
        (
            "chapterPrefix",
            "dialogs.multilevelList.presetChapterPrefix",
        ),
        ("legal", "dialogs.multilevelList.presetLegal"),
        ("romanAlpha", "dialogs.multilevelList.presetRomanAlpha"),
    ];
    let preset_opts: Vec<(&'static str, String)> = PRESETS
        .iter()
        .map(|&(id, key)| (id, cat.translate(key)))
        .collect();
    let current = PRESETS
        .iter()
        .map(|(id, _)| *id)
        .find(|&id| id == st.selected_preset)
        .unwrap_or("");
    let (labels, selected_idx) = dropdown_presets_with_custom(
        &preset_opts,
        &current,
        &cat.translate("dialogs.caption.labelOther"),
    );
    let dd = render_dropdown_index_selector(
        "ml-preset-dd",
        &labels,
        Some(selected_idx),
        220.0,
        move |idx, window, app| {
            if let Some(&(id, _)) = PRESETS.get(idx) {
                let _ = weak.update(app, |view, cx| {
                    view.dialog_host.multilevel_list.apply_preset(id);
                    view.dialog_host.sync_multilevel_inputs(window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    );
    form_row(cat.translate("dialogs.multilevelList.presets"), dd, cx)
}

fn multilevel_level_selector_row(
    st: &MultilevelListDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let labels: Vec<String> = (0..9_u8).map(|lvl| (lvl + 1).to_string()).collect();
    let selected_idx = usize::from(st.active_level.min(8));
    let dd = render_dropdown_index_selector(
        "ml-lvl-dd",
        &labels,
        Some(selected_idx),
        96.0,
        move |idx, window, app| {
            let lvl = (idx.min(8)) as u8;
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.multilevel_list.select_level(lvl);
                view.dialog_host.sync_multilevel_inputs(window, cx);
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.multilevelList.level"), dd, cx)
}

fn multilevel_num_fmt_dropdown(
    st: &MultilevelListDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    const NUM_FORMATS: [(&str, &str); 14] = [
        ("decimal", "1, 2, 3"),
        ("decimalZero", "01, 02, 03"),
        ("upperRoman", "I, II, III"),
        ("lowerRoman", "i, ii, iii"),
        ("upperLetter", "A, B, C"),
        ("lowerLetter", "a, b, c"),
        ("ordinal", "1st, 2nd, 3rd"),
        ("cardinalText", "One, Two, Three"),
        ("ordinalText", "First, Second, Third"),
        ("hex", "1, 2, ... A"),
        ("chicago", "*, †, ‡"),
        ("numberInDash", "- 1 -, - 2 -"),
        ("bullet", "•"),
        ("none", "(none)"),
    ];
    let idx = usize::from(st.active_level.min(8));
    let cur_fmt = st.levels[idx].num_fmt.clone();
    let label = NUM_FORMATS
        .iter()
        .find(|(k, _)| *k == cur_fmt)
        .map_or_else(|| cur_fmt.clone(), |(k, sample)| format!("{k} ({sample})"));
    let btn = Button::new("ml-num-fmt-dd")
        .label(label)
        .small()
        .outline()
        .icon(lucide_15_icon(IconName::ChevronDown))
        .dropdown_menu(move |mut menu, _, _| {
            for (fmt, sample) in NUM_FORMATS {
                let w = weak.clone();
                let active = cur_fmt == fmt;
                menu = menu.item(
                    PopupMenuItem::new(format!("{fmt} ({sample})"))
                        .checked(active)
                        .on_click(move |_, _, app| {
                            let _ = w.update(app, |view, cx| {
                                let i = usize::from(
                                    view.dialog_host.multilevel_list.active_level.min(8),
                                );
                                view.dialog_host.multilevel_list.levels[i].num_fmt = fmt.to_owned();
                                view.dialog_host.multilevel_list.selected_preset =
                                    "custom".to_owned();
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        });
    form_row(
        cat.translate("dialogs.multilevelList.numFmt"),
        btn.into_any_element(),
        cx,
    )
}

fn multilevel_link_style_dropdown(
    st: &MultilevelListDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let idx = usize::from(st.active_level.min(8));
    let cur_link = st.levels[idx].linked_style_id.clone();
    let no_link_lbl = cat.translate("dialogs.multilevelList.noLink");
    let active_lbl = cur_link.clone().unwrap_or_else(|| no_link_lbl.clone());
    let styles = st.available_styles.clone();
    let btn = Button::new("ml-link-style-dd")
        .label(active_lbl)
        .small()
        .outline()
        .icon(lucide_15_icon(IconName::ChevronDown))
        .dropdown_menu(move |mut menu, _, _| {
            let w_none = weak.clone();
            menu = menu.item(
                PopupMenuItem::new(no_link_lbl.clone())
                    .checked(cur_link.is_none())
                    .on_click(move |_, _, app| {
                        let _ = w_none.update(app, |view, cx| {
                            let i =
                                usize::from(view.dialog_host.multilevel_list.active_level.min(8));
                            view.dialog_host.multilevel_list.levels[i].linked_style_id = None;
                            cx.notify();
                        });
                    }),
            );
            menu = menu.separator();
            for sid in &styles {
                let w = weak.clone();
                let sid_owned = sid.clone();
                let checked = cur_link.as_deref() == Some(sid.as_str());
                menu = menu.item(PopupMenuItem::new(sid.clone()).checked(checked).on_click(
                    move |_, _, app| {
                        let _ = w.update(app, |view, cx| {
                            let i =
                                usize::from(view.dialog_host.multilevel_list.active_level.min(8));
                            view.dialog_host.multilevel_list.levels[i].linked_style_id =
                                Some(sid_owned.clone());
                            cx.notify();
                        });
                    },
                ));
            }
            menu
        });
    form_row(
        cat.translate("dialogs.multilevelList.linkStyle"),
        btn.into_any_element(),
        cx,
    )
}

fn multilevel_restart_after_dropdown(
    st: &MultilevelListDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let idx = usize::from(st.active_level.min(8));
    let cur_restart = st.levels[idx].lvl_restart;
    let never_lbl = cat.translate("dialogs.multilevelList.restartNever");
    let level_word = cat.translate("dialogs.multilevelList.level");
    let cur_lbl = match cur_restart {
        Some(0) => never_lbl.clone(),
        Some(n) => format!("{level_word} {n}"),
        None if st.active_level > 0 => format!("{level_word} {}", st.active_level),
        None => never_lbl.clone(),
    };
    let active_lvl = st.active_level;
    let btn = Button::new("ml-restart-dd")
        .label(cur_lbl)
        .small()
        .outline()
        .icon(lucide_15_icon(IconName::ChevronDown))
        .dropdown_menu(move |mut menu, _, _| {
            let w_never = weak.clone();
            menu = menu.item(
                PopupMenuItem::new(never_lbl.clone())
                    .checked(cur_restart == Some(0))
                    .on_click(move |_, _, app| {
                        let _ = w_never.update(app, |view, cx| {
                            let i =
                                usize::from(view.dialog_host.multilevel_list.active_level.min(8));
                            view.dialog_host.multilevel_list.levels[i].lvl_restart = Some(0);
                            cx.notify();
                        });
                    }),
            );
            for parent in 1..=active_lvl {
                let w = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("{level_word} {parent}"))
                        .checked(
                            cur_restart == Some(parent)
                                || (cur_restart.is_none() && parent == active_lvl),
                        )
                        .on_click(move |_, _, app| {
                            let _ = w.update(app, |view, cx| {
                                let i = usize::from(
                                    view.dialog_host.multilevel_list.active_level.min(8),
                                );
                                view.dialog_host.multilevel_list.levels[i].lvl_restart =
                                    Some(parent);
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        });
    form_row(
        cat.translate("dialogs.multilevelList.restartAfter"),
        btn.into_any_element(),
        cx,
    )
}

pub(super) fn build_multilevel_list_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.multilevel_list;
    let idx = usize::from(st.active_level.min(8));
    let is_lgl = st.levels[idx].is_lgl;

    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items: Vec<AnyElement> = Vec::new();
    form_items.push(multilevel_preset_row(st, weak.clone(), cat, cx));
    form_items.push(multilevel_level_selector_row(st, weak.clone(), cat, cx));

    let fmt_row = multilevel_num_fmt_dropdown(st, weak.clone(), cat, cx);
    let pattern_row = form_row(
        cat.translate("dialogs.multilevelList.lvlText"),
        input_control(host, "ml.lvl_text", 200.0),
        cx,
    );
    form_items.push(form_grid_pair(fmt_row, pattern_row, cx));

    let start_row = form_row(
        cat.translate("dialogs.multilevelList.startAt"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "ml.start",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 0,
                    max: 999_999,
                },
                system: ws.state.measurement_system,
                width_px: 148.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let restart_row = multilevel_restart_after_dropdown(st, weak.clone(), cat, cx);
    form_items.push(form_grid_pair(start_row, restart_row, cx));

    let left_row = form_row(
        cat.translate("dialogs.multilevelList.leftIndent"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "ml.left",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 6.0,
                    min_pt: 0.0,
                    max_pt: 1584.0,
                },
                system: ws.state.measurement_system,
                width_px: 156.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let hang_row = form_row(
        cat.translate("dialogs.multilevelList.hangingIndent"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "ml.hanging",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 6.0,
                    min_pt: 0.0,
                    max_pt: 1584.0,
                },
                system: ws.state.measurement_system,
                width_px: 156.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    form_items.push(form_grid_pair(left_row, hang_row, cx));

    let link_row = multilevel_link_style_dropdown(st, weak.clone(), cat, cx);
    let style_name_row = form_row(
        cat.translate("dialogs.multilevelList.listStyleName"),
        input_control(host, "ml.style_name", 200.0),
        cx,
    );
    form_items.push(form_grid_pair(link_row, style_name_row, cx));

    let w_lgl = weak.clone();
    form_items.push(render_checkbox_line(
        "ml-is-lgl",
        cat.translate("dialogs.multilevelList.isLgl"),
        is_lgl,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_lgl.update(app, |view, cx| {
                let i = usize::from(view.dialog_host.multilevel_list.active_level.min(8));
                view.dialog_host.multilevel_list.levels[i].is_lgl = next;
                cx.notify();
            });
        },
    ));
    let w_apply = weak.clone();
    form_items.push(render_checkbox_line(
        "ml-apply-sel",
        cat.translate("dialogs.multilevelList.applyToSelection"),
        st.apply_to_selection,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_apply.update(app, |view, cx| {
                view.dialog_host.multilevel_list.apply_to_selection = next;
                cx.notify();
            });
        },
    ));

    form_items.push(render_multilevel_list_live_preview(st, cat, cx));
    body.push(scrollable_dialog_body("ml-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.multilevel_list.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.multilevel_list.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn caption_label_pills(
    st: &CaptionDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (
            CaptionLabelKind::Figure,
            cat.translate("dialogs.caption.labelFigure"),
        ),
        (
            CaptionLabelKind::Table,
            cat.translate("dialogs.caption.labelTable"),
        ),
        (
            CaptionLabelKind::Equation,
            cat.translate("dialogs.caption.labelEquation"),
        ),
        (
            CaptionLabelKind::Custom,
            cat.translate("dialogs.caption.labelOther"),
        ),
    ];
    let dd = render_dropdown_selector(
        "cap-lbl-dd",
        &options,
        st.label_kind,
        180.0,
        move |kind, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.caption.label_kind = kind;
                view.dialog_host.caption.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.caption.label"), dd, cx)
}

pub(super) fn build_caption_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.caption;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(caption_label_pills(st, weak.clone(), cat, cx));

    if st.label_kind == CaptionLabelKind::Custom {
        body.push(form_row(
            cat.translate("dialogs.caption.customLabel"),
            input_control(host, "cap.custom_label", 240.0),
            cx,
        ));
    }
    body.push(form_row(
        cat.translate("dialogs.caption.text"),
        input_control(host, "cap.text", 320.0),
        cx,
    ));

    let w_pos = weak.clone();
    let pos_options = [
        (true, cat.translate("dialogs.caption.above")),
        (false, cat.translate("dialogs.caption.below")),
    ];
    let pos_radio = render_radio_selector(
        "cap-pos-radio",
        &pos_options,
        st.position_above,
        true,
        move |above, _, app| {
            let _ = w_pos.update(app, |view, cx| {
                view.dialog_host.caption.position_above = above;
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("dialogs.caption.position"),
        pos_radio,
        cx,
    ));

    let w_chap = weak.clone();
    body.push(render_checkbox_line(
        "cap-chapter-num",
        cat.translate("dialogs.caption.chapterNumber"),
        st.include_chapter_number,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_chap.update(app, |view, cx| {
                view.dialog_host.caption.include_chapter_number = next;
                cx.notify();
            });
        },
    ));

    let preview_box = div()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .text_sm()
        .child(st.preview_text());
    body.push(form_row(
        cat.translate("dialogs.caption.preview"),
        preview_box.into_any_element(),
        cx,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.caption.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.caption.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

pub(super) fn build_table_of_figures_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.table_of_figures;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let labels = st.available_labels.clone();
    let selected_idx = labels.iter().position(|lbl| *lbl == st.selected_label);
    let w_lbl = weak.clone();
    let label_dd = render_dropdown_index_selector(
        "tof-lbl-dd",
        &st.available_labels,
        selected_idx,
        180.0,
        move |idx, _, app| {
            if let Some(owned) = labels.get(idx).cloned() {
                let _ = w_lbl.update(app, |view, cx| {
                    view.dialog_host.table_of_figures.selected_label = owned;
                    cx.notify();
                });
            }
        },
        cx,
    );
    body.push(form_row(
        cat.translate("dialogs.tableOfFigures.captionLabel"),
        label_dd,
        cx,
    ));

    let w_inc = weak.clone();
    body.push(render_checkbox_line(
        "tof-include-lbl",
        cat.translate("dialogs.tableOfFigures.includeLabelAndNumber"),
        st.include_label_and_number,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_inc.update(app, |view, cx| {
                view.dialog_host.table_of_figures.include_label_and_number = next;
                cx.notify();
            });
        },
    ));
    let w_hl = weak.clone();
    body.push(render_checkbox_line(
        "tof-hyperlink",
        cat.translate("dialogs.tableOfFigures.hyperlink"),
        st.hyperlink,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_hl.update(app, |view, cx| {
                view.dialog_host.table_of_figures.hyperlink = next;
                cx.notify();
            });
        },
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                match view.dialog_host.table_of_figures.to_command() {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.table_of_figures.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn cross_ref_kind_pills(
    st: &CrossReferenceDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    const KINDS: [(&str, &str); 6] = [
        ("heading", "dialogs.crossReference.heading"),
        ("bookmark", "dialogs.crossReference.bookmark"),
        ("caption", "dialogs.crossReference.caption"),
        ("numberedItem", "dialogs.crossReference.numberedItem"),
        ("footnote", "dialogs.crossReference.footnote"),
        ("endnote", "dialogs.crossReference.endnote"),
    ];
    let options: Vec<(&'static str, String)> = KINDS
        .iter()
        .map(|(id, key)| (*id, cat.translate(key)))
        .collect();
    let current = KINDS
        .iter()
        .find(|(id, _)| *id == st.target_kind)
        .map_or("heading", |(id, _)| *id);
    let dd = render_dropdown_selector(
        "xref-kind-dd",
        &options,
        current,
        200.0,
        move |id, _, app| {
            let _ = weak.update(app, |view, cx| {
                let mut next = view.dialog_host.cross_reference.clone();
                next.set_target_kind(id, &mut view.state.session);
                next.validation_error = None;
                view.dialog_host.cross_reference = next;
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.crossReference.targetKind"), dd, cx)
}

fn cross_ref_insert_as_pills(
    st: &CrossReferenceDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let valid_opts = st.valid_insert_as_options();
    let options: Vec<(&'static str, String)> = valid_opts
        .iter()
        .map(|(id, key)| (*id, cat.translate(key)))
        .collect();
    let current = options
        .iter()
        .find(|(id, _)| *id == st.insert_as)
        .map_or_else(|| options.first().map_or("", |(id, _)| *id), |(id, _)| *id);
    let dd = render_dropdown_selector(
        "xref-as-dd",
        &options,
        current,
        200.0,
        move |id, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.cross_reference.insert_as = id.to_owned();
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.crossReference.insertAs"), dd, cx)
}

pub(super) fn build_cross_reference_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.cross_reference;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(cross_ref_kind_pills(st, weak.clone(), cat, cx));
    body.push(cross_ref_insert_as_pills(st, weak.clone(), cat, cx));

    let mut list = v_flex()
        .max_h(px(160.0))
        .overflow_y_scrollbar()
        .gap_1()
        .p_2()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md();
    if st.targets.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.crossReference.noTargets")),
        );
    } else {
        for (idx, item) in st.targets.iter().enumerate() {
            let w_pick = weak.clone();
            let chosen = st.selected_index == Some(idx);
            let label = match item.page_number.as_deref() {
                Some(p) if !p.is_empty() => format!("{} (p. {p})", item.display),
                _ => item.display.clone(),
            };
            list = list.child(
                option_pill(
                    SharedString::from(format!("xref-tgt-{idx}")),
                    label,
                    chosen,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_pick.update(app, |view, cx| {
                        view.dialog_host.cross_reference.selected_index = Some(idx);
                        view.dialog_host.cross_reference.validation_error = None;
                        cx.notify();
                    });
                }),
            );
        }
    }
    body.push(form_row(
        cat.translate("dialogs.crossReference.targets"),
        list.into_any_element(),
        cx,
    ));

    let w_hl = weak.clone();
    body.push(render_checkbox_line(
        "xref-hyperlink",
        cat.translate("dialogs.crossReference.hyperlink"),
        st.hyperlink,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_hl.update(app, |view, cx| {
                view.dialog_host.cross_reference.hyperlink = next;
                cx.notify();
            });
        },
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.cross_reference.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.cross_reference.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn mark_index_options_row(
    st: &MarkIndexEntryDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (
            IndexEntryOptionMode::CurrentPage,
            cat.translate("dialogs.markIndexEntry.currentPage"),
        ),
        (
            IndexEntryOptionMode::CrossReference,
            cat.translate("dialogs.markIndexEntry.crossReference"),
        ),
        (
            IndexEntryOptionMode::BookmarkRange,
            cat.translate("dialogs.markIndexEntry.pageRange"),
        ),
    ];
    let radio = render_radio_selector(
        "xe-opt-radio",
        &options,
        st.option_mode,
        true,
        move |mode, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.mark_index_entry.option_mode = mode;
                view.dialog_host.mark_index_entry.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.markIndexEntry.options"), radio, cx)
}

fn mark_index_bookmark_row(
    st: &MarkIndexEntryDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let control = if st.available_bookmarks.is_empty() {
        div()
            .text_xs()
            .line_height(gpui_kit::relative(1.4))
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.bookmark.empty"))
            .into_any_element()
    } else {
        let bookmarks = st.available_bookmarks.clone();
        let selected_idx = st
            .selected_bookmark
            .as_deref()
            .and_then(|cur| bookmarks.iter().position(|bm| bm == cur));
        render_dropdown_index_selector(
            "xe-bm-dd",
            &st.available_bookmarks,
            selected_idx,
            200.0,
            move |idx, _, app| {
                if let Some(owned) = bookmarks.get(idx).cloned() {
                    let _ = weak.update(app, |view, cx| {
                        view.dialog_host.mark_index_entry.selected_bookmark = Some(owned);
                        view.dialog_host.mark_index_entry.validation_error = None;
                        cx.notify();
                    });
                }
            },
            cx,
        )
    };
    form_row(
        cat.translate("dialogs.markIndexEntry.bookmark"),
        control,
        cx,
    )
}

fn mark_index_footer(weak: WeakEntity<AppWorkspaceView>, cat: &Catalog, cx: &App) -> AnyElement {
    let w_close = weak.clone();
    let w_all = weak.clone();
    let w_mark = weak;
    h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_2()
        .w_full()
        .child(
            super::mnemonics::button_with_mnemonic(
                "xe-mark-all",
                Some('L'),
                &cat.translate("dialogs.markIndexEntry.markAll"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_all.update(app, |view, cx| {
                    let c = rocx_i18n::catalog(view.state.session.locale());
                    match view.dialog_host.mark_index_entry.to_command(true, c) {
                        Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                        Err(err) => {
                            view.dialog_host.mark_index_entry.validation_error = Some(err);
                            cx.notify();
                        }
                    }
                });
            }),
        )
        .child(
            super::mnemonics::button_with_mnemonic(
                "xe-mark",
                Some('M'),
                &cat.translate("dialogs.markIndexEntry.mark"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .on_click(move |_, window, app| {
                let _ = w_mark.update(app, |view, cx| {
                    let c = rocx_i18n::catalog(view.state.session.locale());
                    match view.dialog_host.mark_index_entry.to_command(false, c) {
                        Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                        Err(err) => {
                            view.dialog_host.mark_index_entry.validation_error = Some(err);
                            cx.notify();
                        }
                    }
                });
            }),
        )
        .child(
            super::mnemonics::button_with_mnemonic(
                "xe-close",
                Some('C'),
                &cat.translate("common.close"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
            }),
        )
        .into_any_element()
}

pub(super) fn build_mark_index_entry_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.mark_index_entry;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    body.push(form_row(
        cat.translate("dialogs.markIndexEntry.mainEntry"),
        input_control(host, "mark_index.main", 300.0),
        cx,
    ));
    body.push(form_row(
        cat.translate("dialogs.markIndexEntry.subEntry"),
        input_control(host, "mark_index.sub", 300.0),
        cx,
    ));
    body.push(mark_index_options_row(st, weak.clone(), cat, cx));

    match st.option_mode {
        IndexEntryOptionMode::CurrentPage => {}
        IndexEntryOptionMode::CrossReference => {
            body.push(form_row(
                cat.translate("dialogs.markIndexEntry.crossReferenceText"),
                input_control(host, "mark_index.cross_ref", 300.0),
                cx,
            ));
        }
        IndexEntryOptionMode::BookmarkRange => {
            body.push(mark_index_bookmark_row(st, weak.clone(), cat, cx));
        }
    }

    let w_bold = weak.clone();
    let w_italic = weak.clone();
    let fmt_row = h_flex()
        .gap_4()
        .child(render_checkbox_line(
            "xe-bold-page",
            cat.translate("dialogs.markIndexEntry.boldPage"),
            st.bold_page,
            move |checked, _, app| {
                let next = *checked;
                let _ = w_bold.update(app, |view, cx| {
                    view.dialog_host.mark_index_entry.bold_page = next;
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "xe-italic-page",
            cat.translate("dialogs.markIndexEntry.italicPage"),
            st.italic_page,
            move |checked, _, app| {
                let next = *checked;
                let _ = w_italic.update(app, |view, cx| {
                    view.dialog_host.mark_index_entry.italic_page = next;
                    cx.notify();
                });
            },
        ));
    body.push(form_row(
        cat.translate("dialogs.markIndexEntry.pageNumberFormat"),
        fmt_row.into_any_element(),
        cx,
    ));

    (body, mark_index_footer(weak, cat, cx))
}

#[must_use]
pub(super) fn mark_toc_level_options() -> Vec<(u8, String)> {
    (1..=9_u8).map(|lvl| (lvl, lvl.to_string())).collect()
}

fn mark_toc_level_row(
    st: &MarkTocEntryDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_dec = weak.clone();
    let w_dd = weak.clone();
    let w_inc = weak;
    let options = mark_toc_level_options();
    let row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .child(
            Button::new("tc-lvl-dec")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::Minus))
                .on_click(move |_, _, app| {
                    let _ = w_dec.update(app, |view, cx| {
                        view.dialog_host.mark_toc_entry.step_level(false);
                        cx.notify();
                    });
                }),
        )
        .child(render_dropdown_selector(
            "tc-lvl-dd",
            &options,
            st.level,
            88.0,
            move |lvl, _, app| {
                let _ = w_dd.update(app, |view, cx| {
                    view.dialog_host.mark_toc_entry.set_level(lvl);
                    cx.notify();
                });
            },
            cx,
        ))
        .child(
            Button::new("tc-lvl-inc")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::Plus))
                .on_click(move |_, _, app| {
                    let _ = w_inc.update(app, |view, cx| {
                        view.dialog_host.mark_toc_entry.step_level(true);
                        cx.notify();
                    });
                }),
        );
    form_row(
        cat.translate("dialogs.markTocEntry.level"),
        row.into_any_element(),
        cx,
    )
}

fn mark_toc_footer(weak: WeakEntity<AppWorkspaceView>, cat: &Catalog, cx: &App) -> AnyElement {
    let w_close = weak.clone();
    let w_mark = weak;
    h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_2()
        .w_full()
        .child(
            Button::new("tc-close")
                .outline()
                .label(cat.translate("common.close"))
                .on_click(move |_, window, app| {
                    let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
                }),
        )
        .child(
            Button::new("tc-mark")
                .primary()
                .label(cat.translate("dialogs.markTocEntry.mark"))
                .on_click(move |_, window, app| {
                    let _ = w_mark.update(app, |view, cx| {
                        let c = rocx_i18n::catalog(view.state.session.locale());
                        match view.dialog_host.mark_toc_entry.to_command(c) {
                            Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                            Err(err) => {
                                view.dialog_host.mark_toc_entry.validation_error = Some(err);
                                cx.notify();
                            }
                        }
                    });
                }),
        )
        .into_any_element()
}

pub(super) fn build_mark_toc_entry_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.mark_toc_entry;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    body.push(form_row(
        cat.translate("dialogs.markTocEntry.entry"),
        input_control(host, "mark_toc.entry", 300.0),
        cx,
    ));
    body.push(form_row(
        cat.translate("dialogs.markTocEntry.identifier"),
        input_control(host, "mark_toc.identifier", 100.0),
        cx,
    ));
    body.push(mark_toc_level_row(st, weak.clone(), cat, cx));

    (body, mark_toc_footer(weak, cat, cx))
}

fn render_insert_index_preview(st: &InsertIndexDialogState, cx: &App) -> AnyElement {
    let cols = usize::from(st.columns_clamped()).max(1);
    let mut grid = h_flex()
        .w_full()
        .gap_3()
        .p_2p5()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .overflow_y_scrollbar();
    let chunk_size = st.preview_rows.len().div_ceil(cols).max(1);
    for col_idx in 0..cols {
        let start = col_idx * chunk_size;
        let end = (start + chunk_size).min(st.preview_rows.len());
        let mut col = v_flex().flex_1().gap_1();
        if start < end {
            for row in &st.preview_rows[start..end] {
                let line = div()
                    .text_xs()
                    .when(row.is_heading, |el| el.font_weight(FontWeight::BOLD))
                    .when(row.style_id == "Index2", |el| el.pl_3())
                    .when(row.style_id == "Index3", |el| el.pl_6())
                    .child(row.text.clone());
                col = col.child(line);
            }
        }
        grid = grid.child(col);
    }
    div()
        .w_full()
        .max_h(px(110.0))
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(grid)
        .into_any_element()
}

pub(super) fn build_insert_index_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.insert_index;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let w_type = weak.clone();
    let type_options = [
        (false, cat.translate("dialogs.insertIndex.indented")),
        (true, cat.translate("dialogs.insertIndex.runIn")),
    ];
    let type_radio = render_radio_selector(
        "idx-type-radio",
        &type_options,
        st.run_in,
        true,
        move |run_in, _, app| {
            let _ = w_type.update(app, |view, cx| {
                view.dialog_host.insert_index.run_in = run_in;
                view.dialog_host.insert_index.recompute_preview();
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("dialogs.insertIndex.type"),
        type_radio,
        cx,
    ));

    body.push(form_row(
        cat.translate("dialogs.insertIndex.columns"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "index.columns",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 4,
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    ));

    let w_hdr = weak.clone();
    body.push(render_checkbox_line(
        "idx-heading-letter",
        cat.translate("dialogs.insertIndex.headingLetter"),
        st.heading_letter,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_hdr.update(app, |view, cx| {
                view.dialog_host.insert_index.heading_letter = next;
                view.dialog_host.insert_index.recompute_preview();
                cx.notify();
            });
        },
    ));

    body.push(form_row(
        cat.translate("dialogs.insertIndex.preview"),
        render_insert_index_preview(st, cx),
        cx,
    ));

    let w_conc = weak.clone();
    body.push(
        h_flex()
            .child(
                Button::new("idx-automark-concordance")
                    .outline()
                    .icon(lucide_15_icon(IconName::FolderOpen))
                    .label(cat.translate("dialogs.insertIndex.autoMark"))
                    .on_click(move |_, window, app| {
                        let _ = w_conc.update(app, |view, cx| {
                            view.open_native_file_dialog(FileDialogKind::Concordance, window, cx);
                        });
                    }),
            )
            .into_any_element(),
    );

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.insert_index.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.insert_index.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

pub(super) fn sync_manage_sources_inputs(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let st = ws.dialog_host.manage_sources.clone();
    ws.dialog_host
        .set_input_text("bib.search", &st.search_query, window, cx);
    ws.dialog_host
        .set_input_text("bib.tag", &st.tag, window, cx);
    ws.dialog_host
        .set_input_text("bib.title", &st.title, window, cx);
    ws.dialog_host
        .set_input_text("bib.first", &st.author_first, window, cx);
    ws.dialog_host
        .set_input_text("bib.middle", &st.author_middle, window, cx);
    ws.dialog_host
        .set_input_text("bib.last", &st.author_last, window, cx);
    ws.dialog_host
        .set_input_text("bib.corporate", &st.corporate_author, window, cx);
    ws.dialog_host
        .set_input_text("bib.year", &st.year, window, cx);
    ws.dialog_host
        .set_input_text("bib.publisher", &st.publisher, window, cx);
    ws.dialog_host
        .set_input_text("bib.city", &st.city, window, cx);
    ws.dialog_host
        .set_input_text("bib.journal", &st.journal_name, window, cx);
    ws.dialog_host
        .set_input_text("bib.volume", &st.volume, window, cx);
    ws.dialog_host
        .set_input_text("bib.issue", &st.issue, window, cx);
    ws.dialog_host
        .set_input_text("bib.pages", &st.pages, window, cx);
    ws.dialog_host
        .set_input_text("bib.url", &st.url, window, cx);
    ws.dialog_host
        .set_input_text("bib.doi", &st.doi, window, cx);
    ws.dialog_host
        .set_input_text("bib.access_date", &st.access_date, window, cx);
}

pub(super) fn run_manage_sources_action(
    view: &mut AppWorkspaceView,
    cmd: CommandRequest,
    prefer_tag: Option<String>,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match apply_dialog_commands(view, &[cmd], window, cx) {
        Ok(()) => {
            view.dialog_host
                .manage_sources
                .refresh_from_session(&view.state.session, prefer_tag.as_deref());
            sync_manage_sources_inputs(view, window, cx);
        }
        Err(err) => {
            view.dialog_host.manage_sources.validation_error = Some(err);
        }
    }
    cx.notify();
}

fn render_manage_sources_style_row(
    st: &ManageSourcesDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let options: Vec<(CitationStyle, String)> = ALL_CITATION_STYLES
        .into_iter()
        .map(|style| (style, style.display_name().to_owned()))
        .collect();
    let w = weak.clone();
    render_dropdown_selector_disabled(
        "bib-style-dd",
        &options,
        st.selected_style,
        st.read_only,
        220.0,
        move |style, window, app| {
            let _ = w.update(app, |view, cx| {
                let cmd = ManageSourcesDialogState::set_style_command(style);
                let cur = view.dialog_host.manage_sources.selected_tag.clone();
                run_manage_sources_action(view, cmd, cur, window, cx);
            });
        },
        cx,
    )
}

fn render_manage_sources_list(
    st: &ManageSourcesDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let filtered = st.filtered_sources();
    let mut list = v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .p_1p5()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1();
    if filtered.is_empty() {
        list = list.child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.manageSources.emptyList")),
        );
    } else {
        for (idx, src) in filtered.into_iter().enumerate() {
            let selected = st.selected_tag.as_deref() == Some(src.tag.as_str());
            let cloned = src.clone();
            let w = weak.clone();
            list = list.child(
                div()
                    .id(("bib-src-row", idx))
                    .w_full()
                    .px_2p5()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .truncate()
                    .when(selected, |el| {
                        el.bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .on_click(move |_, window, app| {
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.manage_sources.load_from_source(&cloned);
                            sync_manage_sources_inputs(view, window, cx);
                            cx.notify();
                        });
                    })
                    .child(format_source_summary(src)),
            );
        }
    }
    div()
        .w_full()
        .h(px(170.0))
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(list)
        .into_any_element()
}

fn render_manage_sources_type_row(
    st: &ManageSourcesDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options: Vec<(BibSourceType, String)> = BibSourceType::ALL
        .into_iter()
        .map(|ty| (ty, bib_source_type_label(ty, cat)))
        .collect();
    let w = weak.clone();
    render_dropdown_selector_disabled(
        "bib-type-dd",
        &options,
        st.source_type,
        st.read_only,
        220.0,
        move |ty, _, app| {
            let _ = w.update(app, |view, cx| {
                view.dialog_host.manage_sources.source_type = ty;
                view.dialog_host.manage_sources.validation_error = None;
                cx.notify();
            });
        },
        cx,
    )
}

fn ms_compact_row(label: impl Into<SharedString>, control: AnyElement, cx: &App) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(
            div()
                .w(px(110.0))
                .flex_shrink_0()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(label.into()),
        )
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

fn render_manage_sources_form(
    host: &super::DialogHost,
    st: &ManageSourcesDialogState,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let ro = st.read_only;
    let field = |key: &'static str| input_control_full_width_disabled(host, key, ro);
    vec![
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.tag"),
                field("bib.tag"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.year"),
                field("bib.year"),
                cx,
            ),
            cx,
        ),
        ms_compact_row(
            cat.translate("dialogs.manageSources.titleField"),
            field("bib.title"),
            cx,
        ),
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.firstName"),
                field("bib.first"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.lastName"),
                field("bib.last"),
                cx,
            ),
            cx,
        ),
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.middleName"),
                field("bib.middle"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.corporateAuthor"),
                field("bib.corporate"),
                cx,
            ),
            cx,
        ),
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.journalName"),
                field("bib.journal"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.publisher"),
                field("bib.publisher"),
                cx,
            ),
            cx,
        ),
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.city"),
                field("bib.city"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.volume"),
                field("bib.volume"),
                cx,
            ),
            cx,
        ),
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.issue"),
                field("bib.issue"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.pages"),
                field("bib.pages"),
                cx,
            ),
            cx,
        ),
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.url"),
                field("bib.url"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.doi"),
                field("bib.doi"),
                cx,
            ),
            cx,
        ),
        ms_compact_row(
            cat.translate("dialogs.manageSources.accessDate"),
            field("bib.access_date"),
            cx,
        ),
    ]
}

fn render_manage_sources_preview(
    st: &ManageSourcesDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let (inline_prev, bib_prev) = st.live_previews();
    v_flex()
        .w_full()
        .gap_1()
        .p_2p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!(
                    "{}: {}",
                    cat.translate("dialogs.manageSources.citationPreview"),
                    inline_prev
                )),
        )
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "{}: {}",
                    cat.translate("dialogs.manageSources.bibliographyPreview"),
                    bib_prev
                )),
        )
        .into_any_element()
}

fn build_manage_sources_footer(
    st: &ManageSourcesDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_save = weak.clone();
    let w_close = weak;
    h_flex()
        .flex_row_dir(cx)
        .justify_end()
        .gap_2()
        .w_full()
        .child(
            super::mnemonics::button_with_mnemonic(
                "bib-save-btn",
                Some('S'),
                &cat.translate("dialogs.manageSources.saveSource"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .icon(lucide_15_icon(IconName::Save))
            .disabled(st.read_only)
            .on_click(move |_, window, app| {
                let _ = w_save.update(app, |view, cx| {
                    let c = rocx_i18n::catalog(view.state.session.locale());
                    match view.dialog_host.manage_sources.upsert_command(c) {
                        Ok(cmd) => {
                            let next_tag = view.dialog_host.manage_sources.tag.trim().to_owned();
                            run_manage_sources_action(view, cmd, Some(next_tag), window, cx);
                        }
                        Err(err) => {
                            view.dialog_host.manage_sources.validation_error = Some(err);
                            cx.notify();
                        }
                    }
                });
            }),
        )
        .child(
            super::mnemonics::button_with_mnemonic(
                "bib-close-btn",
                Some('C'),
                &cat.translate("common.close"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
            }),
        )
        .into_any_element()
}

pub(super) fn build_manage_sources_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.manage_sources;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    if st.read_only {
        let note = cat.translate("dialogs.manageSources.readOnlyNote");
        body.extend(info_banner(Some(note.as_str()), cx));
    }

    let w_new = weak.clone();
    let w_del = weak.clone();
    let left_col = v_flex()
        .w(px(300.0))
        .flex_shrink_0()
        .gap_2()
        .child(section_heading(
            cat.translate("dialogs.manageSources.style"),
            cx,
        ))
        .child(render_manage_sources_style_row(st, &weak, cx))
        .child(ms_compact_row(
            cat.translate("dialogs.manageSources.search"),
            input_control_full_width(host, "bib.search"),
            cx,
        ))
        .child(render_manage_sources_list(st, &weak, cat, cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .child(
                    super::mnemonics::button_with_mnemonic(
                        "bib-new-btn",
                        Some('N'),
                        &cat.translate("dialogs.manageSources.newSource"),
                        super::mnemonics::current_dialog_show_mnemonics(),
                        cx,
                    )
                    .outline()
                    .disabled(st.read_only)
                    .icon(lucide_15_icon(IconName::Plus))
                    .on_click(move |_, window, app| {
                        let _ = w_new.update(app, |view, cx| {
                            view.dialog_host.manage_sources.clear_form_for_new();
                            sync_manage_sources_inputs(view, window, cx);
                            cx.notify();
                        });
                    }),
                )
                .child(
                    super::mnemonics::button_with_mnemonic(
                        "bib-del-btn",
                        Some('D'),
                        &cat.translate("dialogs.manageSources.delete"),
                        super::mnemonics::current_dialog_show_mnemonics(),
                        cx,
                    )
                    .outline()
                    .disabled(st.read_only || st.selected_tag.is_none())
                    .icon(lucide_15_icon(IconName::Trash))
                    .on_click(move |_, window, app| {
                        let _ = w_del.update(app, |view, cx| {
                            if let Some(cmd) =
                                view.dialog_host.manage_sources.delete_selected_command()
                            {
                                run_manage_sources_action(view, cmd, None, window, cx);
                            }
                        });
                    }),
                ),
        )
        .child(render_manage_sources_preview(st, cat, cx));

    let right_col = v_flex()
        .flex_1()
        .min_w_0()
        .border_l_1()
        .border_color(cx.theme().border)
        .pl_4()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.manageSources.sourceType"),
            cx,
        ))
        .child(render_manage_sources_type_row(st, &weak, cat, cx))
        .children(render_manage_sources_form(host, st, cat, cx));

    body.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .gap_4()
            .items_start()
            .child(left_col)
            .child(right_col)
            .into_any_element(),
    );

    let footer = build_manage_sources_footer(st, weak, cat, cx);
    (body, footer)
}

fn build_insert_citation_source_picker(
    st: &InsertCitationDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let filtered = st.filtered_sources();
    let mut list = v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1()
        .p_1p5();
    if filtered.is_empty() {
        list = list.child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.insertCitation.emptySources")),
        );
    } else {
        for (idx, src) in filtered.into_iter().enumerate() {
            let selected = st.selected_tag.as_deref() == Some(src.tag.as_str());
            let tag = src.tag.clone();
            let w = weak.clone();
            list = list.child(
                div()
                    .id(("cite-src-row", idx))
                    .w_full()
                    .px_2p5()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .truncate()
                    .when(selected, |el| {
                        el.bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .on_click(move |_, _, app| {
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.insert_citation.selected_tag = Some(tag.clone());
                            view.dialog_host.insert_citation.validation_error = None;
                            cx.notify();
                        });
                    })
                    .child(format_source_summary(src)),
            );
        }
    }
    div()
        .w_full()
        .h(px(110.0))
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(list)
        .into_any_element()
}

pub(super) fn build_insert_citation_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.insert_citation;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items: Vec<AnyElement> = Vec::new();

    form_items.push(form_row(
        cat.translate("dialogs.insertCitation.search"),
        input_control_full_width(host, "cite.search"),
        cx,
    ));
    form_items.push(form_row(
        cat.translate("dialogs.insertCitation.source"),
        build_insert_citation_source_picker(st, &weak, cat, cx),
        cx,
    ));
    form_items.push(form_row(
        cat.translate("dialogs.insertCitation.pages"),
        input_control_full_width(host, "cite.pages"),
        cx,
    ));

    let w_auth = weak.clone();
    let w_year = weak.clone();
    let w_title = weak.clone();
    form_items.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_4()
            .child(render_checkbox_line(
                "cite-suppress-author",
                cat.translate("dialogs.insertCitation.suppressAuthor"),
                st.suppress_author,
                move |checked, _, app| {
                    let next = *checked;
                    let _ = w_auth.update(app, |view, cx| {
                        view.dialog_host.insert_citation.suppress_author = next;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "cite-suppress-year",
                cat.translate("dialogs.insertCitation.suppressYear"),
                st.suppress_year,
                move |checked, _, app| {
                    let next = *checked;
                    let _ = w_year.update(app, |view, cx| {
                        view.dialog_host.insert_citation.suppress_year = next;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "cite-suppress-title",
                cat.translate("dialogs.insertCitation.suppressTitle"),
                st.suppress_title,
                move |checked, _, app| {
                    let next = *checked;
                    let _ = w_title.update(app, |view, cx| {
                        view.dialog_host.insert_citation.suppress_title = next;
                        cx.notify();
                    });
                },
            ))
            .into_any_element(),
    );

    let preview = st.live_preview();
    form_items.push(form_row(
        cat.translate("dialogs.insertCitation.preview"),
        div()
            .px_2p5()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .child(if preview.is_empty() {
                "–".to_owned()
            } else {
                preview
            })
            .into_any_element(),
        cx,
    ));

    let w_add = weak.clone();
    form_items.push(
        h_flex()
            .child(
                Button::new("cite-add-source-btn")
                    .outline()
                    .icon(lucide_15_icon(IconName::BookOpen))
                    .label(cat.translate("dialogs.insertCitation.addNewSource"))
                    .on_click(move |_, window, app| {
                        let _ = w_add.update(app, |view, cx| {
                            view.state.chrome.active_dialog =
                                crate::state::ActiveDialog::ManageSources;
                            view.mount_active_dialog(
                                crate::state::ActiveDialog::ManageSources,
                                window,
                                cx,
                            );
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );
    body.push(scrollable_dialog_body("citation-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.insert_citation.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.insert_citation.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn master_click_modifiers(ev: &gpui_kit::ClickEvent) -> (bool, bool) {
    match ev {
        gpui_kit::ClickEvent::Mouse(m) => (
            m.down.modifiers.control
                || m.down.modifiers.platform
                || m.up.modifiers.control
                || m.up.modifiers.platform,
            m.down.modifiers.shift || m.up.modifiers.shift,
        ),
        _ => (false, false),
    }
}

fn format_master_dialog_error(locale: Locale, raw: String) -> String {
    let cat = rocx_i18n::catalog(locale);
    let lower = raw.to_ascii_lowercase();
    if lower.contains("unsaved changes") {
        return cat.translate("dialogs.masterDocument.unsavedSubdocsError");
    }
    if lower.contains("locked") || lower.contains("protected") {
        return cat.translate("dialogs.masterDocument.subdocLockedError");
    }
    raw
}

fn run_master_dialog_action(
    view: &mut AppWorkspaceView,
    cmd: CommandRequest,
    prefer_rel_id: Option<&str>,
    status_override: Option<String>,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match apply_dialog_commands(view, &[cmd], window, cx) {
        Ok(()) => {
            view.dialog_host
                .master_document
                .refresh_from_session(&view.state.session, prefer_rel_id);
            view.dialog_host.master_document.status_summary = status_override;
        }
        Err(err) => {
            let localized = format_master_dialog_error(view.state.session.locale(), err);
            view.dialog_host.master_document.validation_error = Some(localized);
            view.dialog_host.master_document.status_summary = None;
        }
    }
    cx.notify();
}

pub(crate) fn insert_picked_master_subdocs_batch(
    session: &mut EditorSession,
    state: &mut MasterDocumentDialogState,
    paths: &[PathBuf],
) -> usize {
    if paths.is_empty() {
        return 0;
    }
    let before: BTreeSet<String> = state.subdocs.iter().map(|e| e.rel_id.clone()).collect();
    let mut inserted = 0usize;
    let mut errors = Vec::new();
    let mut after_block_id = state.insert_after_block_id;
    for path in paths {
        if state.subdocs.len() + inserted >= rocx_store::MAX_MASTER_SUBDOCS {
            errors.push(format!(
                "master document cannot exceed {} subdocuments",
                rocx_store::MAX_MASTER_SUBDOCS
            ));
            break;
        }
        let target = MasterDocumentDialogState::format_picked_chapter_target(session, path);
        let params = match after_block_id {
            Some(id) => json!({ "targetPath": target, "insertAfterBlockId": id.0 }),
            None => json!({ "targetPath": target }),
        };
        let cmd = cmd_req("master.insertSubDocument", params);
        match session.execute_command(cmd) {
            Ok(outcome) => {
                inserted += 1;
                if let Some(subdoc_nid) = outcome.data.get("nodeId").and_then(Value::as_u64)
                    && let Some(block_id) =
                        find_direct_body_block_for_node(session.package(), NodeId(subdoc_nid))
                {
                    after_block_id = Some(block_id);
                }
            }
            Err(err) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("chapter");
                errors.push(format!("{name}: {err}"));
            }
        }
    }
    state.insert_after_block_id = after_block_id;
    state.refresh_from_session(session, None);
    if let Some(created) = state
        .subdocs
        .iter()
        .find(|e| !before.contains(&e.rel_id))
        .map(|e| e.rel_id.clone())
    {
        state.select_row(&created, false, false);
    }
    state.status_summary = (inserted > 0).then(|| format!("Added {inserted} chapter(s)."));
    state.validation_error = (!errors.is_empty()).then(|| errors.join("; "));
    inserted
}

pub(crate) fn apply_picked_master_subdocs(
    view: &mut AppWorkspaceView,
    paths: &[PathBuf],
    _window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let inserted = insert_picked_master_subdocs_batch(
        &mut view.state.session,
        &mut view.dialog_host.master_document,
        paths,
    );
    if inserted > 0 {
        view.invalidate_document_caches();
        view.state.sync_chrome_from_session();
    }
    if view.dialog_host.mounted_dialog != ActiveDialog::MasterDocument {
        view.state.chrome.last_status_banner = view
            .dialog_host
            .master_document
            .validation_error
            .clone()
            .or_else(|| view.dialog_host.master_document.status_summary.clone());
    }
    cx.notify();
}

fn render_master_badge(label: String, locked: bool, cx: &App) -> AnyElement {
    let bg = if locked {
        cx.theme().warning.opacity(0.18)
    } else {
        cx.theme().secondary
    };
    let fg = if locked {
        cx.theme().warning
    } else {
        cx.theme().muted_foreground
    };
    h_flex()
        .flex_row_dir(cx)
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .bg(bg)
        .text_xs()
        .text_color(fg)
        .when(locked, |el| el.child(lucide_15_icon(IconName::Lock).size(px(11.0))))
        .child(label)
        .into_any_element()
}

fn render_master_subdoc_list(
    st: &MasterDocumentDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1()
        .p_2();

    if st.subdocs.is_empty() {
        list = list.child(
            div()
                .px_2()
                .py_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.masterDocument.empty")),
        );
    } else {
        let locked_lbl = cat.translate("dialogs.masterDocument.badgeLocked");
        let ro_lbl = cat.translate("dialogs.masterDocument.badgeReadOnly");
        let mod_lbl = cat.translate("dialogs.masterDocument.badgeModified");
        for (idx, entry) in st.subdocs.iter().enumerate() {
            let selected = st.selected_rel_ids.contains(&entry.rel_id)
                || st.selected_rel_id.as_deref() == Some(entry.rel_id.as_str());
            let meta = st.entry_meta(&entry.rel_id);
            let rid = entry.rel_id.clone();
            let w = weak.clone();
            let label = format!("{}. {} [{}]", idx + 1, entry.target_path, entry.rel_id);
            list = list.child(
                h_flex()
                    .id(("master-subdoc-row", idx))
                    .flex_row_dir(cx)
                    .w_full()
                    .min_h(px(28.0))
                    .items_center()
                    .gap_2()
                    .px_2p5()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .when(selected, |el| {
                        el.bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .on_click(move |ev, _, app| {
                        let (multi, shift) = master_click_modifiers(ev);
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host
                                .master_document
                                .select_row(&rid, multi, shift);
                            cx.notify();
                        });
                    })
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .when(meta.locked, |el| {
                        el.child(render_master_badge(locked_lbl.clone(), true, cx))
                    })
                    .when(meta.os_read_only, |el| {
                        el.child(render_master_badge(ro_lbl.clone(), false, cx))
                    })
                    .when(meta.dirty, |el| {
                        el.child(render_master_badge(mod_lbl.clone(), false, cx))
                    }),
            );
        }
    }
    div()
        .w_full()
        .h(px(176.0))
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(list)
        .into_any_element()
}

fn render_master_action_bar(
    st: &MasterDocumentDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_add = weak.clone();
    let w_create = weak.clone();
    let w_up = weak.clone();
    let w_dn = weak.clone();
    let w_rm = weak.clone();
    let w_un = weak.clone();
    let w_exp = weak.clone();
    let w_lock = weak.clone();
    let w_merge = weak.clone();
    let w_split = weak.clone();
    let w_tpl = weak.clone();

    let has_collapsed_sel = !st.read_only && !st.expanded && st.selected_rel_id.is_some();
    let has_any_sel = !st.read_only && st.selected_rel_id.is_some();
    let selected_locked = st.is_selected_locked();
    let can_expand_toggle = if st.expanded {
        !st.read_only
    } else {
        !st.read_only && !st.subdocs.is_empty()
    };

    v_flex()
        .w_full()
        .gap_1p5()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1p5()
                .child(
                    Button::new("master-add-btn")
                        .outline()
                        .small()
                        .disabled(st.read_only || st.expanded)
                        .icon(lucide_15_icon(IconName::FilePlus))
                        .label(cat.translate("dialogs.masterDocument.addChapter"))
                        .on_click(move |_, window, app| {
                            let _ = w_add.update(app, |view, cx| {
                                view.dialog_host
                                    .master_document
                                    .capture_insert_anchor_from_session(&view.state.session);
                                view.open_native_multi_file_dialog(
                                    FileDialogKind::MasterSubDoc,
                                    window,
                                    cx,
                                );
                            });
                        }),
                )
                .child(
                    Button::new("master-create-sel-btn")
                        .outline()
                        .small()
                        .disabled(!st.can_create_from_selection)
                        .icon(lucide_15_icon(IconName::FilePlus))
                        .label(cat.translate("dialogs.masterDocument.createFromSelection"))
                        .on_click(move |_, window, app| {
                            let _ = w_create.update(app, |view, cx| {
                                let cmd = view
                                    .dialog_host
                                    .master_document
                                    .create_from_selection_command();
                                run_master_dialog_action(view, cmd, None, None, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new("master-up-btn")
                        .outline()
                        .small()
                        .disabled(!st.can_move_up())
                        .icon(lucide_15_icon(IconName::ArrowUp))
                        .label(cat.translate("dialogs.masterDocument.moveUp"))
                        .on_click(move |_, window, app| {
                            let _ = w_up.update(app, |view, cx| {
                                if let Some((cmd, rid)) =
                                    view.dialog_host.master_document.reorder_step_command(-1)
                                {
                                    run_master_dialog_action(
                                        view,
                                        cmd,
                                        Some(&rid),
                                        None,
                                        window,
                                        cx,
                                    );
                                }
                            });
                        }),
                )
                .child(
                    Button::new("master-down-btn")
                        .outline()
                        .small()
                        .disabled(!st.can_move_down())
                        .icon(lucide_15_icon(IconName::ArrowDown))
                        .label(cat.translate("dialogs.masterDocument.moveDown"))
                        .on_click(move |_, window, app| {
                            let _ = w_dn.update(app, |view, cx| {
                                if let Some((cmd, rid)) =
                                    view.dialog_host.master_document.reorder_step_command(1)
                                {
                                    run_master_dialog_action(
                                        view,
                                        cmd,
                                        Some(&rid),
                                        None,
                                        window,
                                        cx,
                                    );
                                }
                            });
                        }),
                )
                .child(
                    Button::new("master-remove-btn")
                        .outline()
                        .small()
                        .disabled(!has_collapsed_sel)
                        .icon(lucide_15_icon(IconName::Trash))
                        .label(cat.translate("dialogs.masterDocument.removeLink"))
                        .on_click(move |_, window, app| {
                            let _ = w_rm.update(app, |view, cx| {
                                if let Some(cmd) =
                                    view.dialog_host.master_document.remove_link_command()
                                {
                                    run_master_dialog_action(view, cmd, None, None, window, cx);
                                }
                            });
                        }),
                )
                .child(
                    Button::new("master-unlink-btn")
                        .outline()
                        .small()
                        .disabled(!has_collapsed_sel || selected_locked)
                        .icon(lucide_15_icon(IconName::Unlink))
                        .label(cat.translate("dialogs.masterDocument.unlinkInline"))
                        .on_click(move |_, window, app| {
                            let _ = w_un.update(app, |view, cx| {
                                if let Some(cmd) =
                                    view.dialog_host.master_document.unlink_inline_command()
                                {
                                    run_master_dialog_action(view, cmd, None, None, window, cx);
                                }
                            });
                        }),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1p5()
                .child(
                    Button::new("master-expand-collapse-btn")
                        .outline()
                        .small()
                        .disabled(!can_expand_toggle)
                        .icon(lucide_15_icon(if st.expanded {
                            IconName::FoldVertical
                        } else {
                            IconName::UnfoldVertical
                        }))
                        .label(cat.translate(if st.expanded {
                            "dialogs.masterDocument.collapseAll"
                        } else {
                            "dialogs.masterDocument.expandAll"
                        }))
                        .on_click(move |_, window, app| {
                            let _ = w_exp.update(app, |view, cx| {
                                let cmd = if view.dialog_host.master_document.expanded {
                                    view.dialog_host.master_document.collapse_all_command()
                                } else {
                                    view.dialog_host.master_document.expand_all_command()
                                };
                                run_master_dialog_action(view, cmd, None, None, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new("master-lock-toggle-btn")
                        .outline()
                        .small()
                        .disabled(!has_any_sel)
                        .icon(lucide_15_icon(if selected_locked {
                            IconName::LockOpen
                        } else {
                            IconName::Lock
                        }))
                        .label(cat.translate(if selected_locked {
                            "dialogs.masterDocument.unlockToggle"
                        } else {
                            "dialogs.masterDocument.lockToggle"
                        }))
                        .on_click(move |_, window, app| {
                            let _ = w_lock.update(app, |view, cx| {
                                let prefer = view
                                    .dialog_host
                                    .master_document
                                    .selected_rel_id
                                    .clone();
                                if let Some(cmd) =
                                    view.dialog_host.master_document.toggle_lock_command()
                                {
                                    run_master_dialog_action(
                                        view,
                                        cmd,
                                        prefer.as_deref(),
                                        None,
                                        window,
                                        cx,
                                    );
                                }
                            });
                        }),
                )
                .child(
                    Button::new("master-merge-btn")
                        .outline()
                        .small()
                        .disabled(!st.can_merge())
                        .icon(lucide_15_icon(IconName::GitMerge))
                        .label(cat.translate("dialogs.masterDocument.mergeSelected"))
                        .on_click(move |_, window, app| {
                            let _ = w_merge.update(app, |view, cx| {
                                if let Some(cmd) =
                                    view.dialog_host.master_document.merge_selected_command()
                                {
                                    run_master_dialog_action(view, cmd, None, None, window, cx);
                                }
                            });
                        }),
                )
                .child(
                    Button::new("master-split-btn")
                        .outline()
                        .small()
                        .disabled(!st.can_split_at_selection)
                        .icon(lucide_15_icon(IconName::SquareSplitVertical))
                        .label(cat.translate("dialogs.masterDocument.splitSelected"))
                        .on_click(move |_, window, app| {
                            let _ = w_split.update(app, |view, cx| {
                                let cmd =
                                    view.dialog_host.master_document.split_selected_command();
                                run_master_dialog_action(view, cmd, None, None, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new("master-apply-template-btn")
                        .outline()
                        .small()
                        .disabled(st.read_only || st.subdocs.is_empty())
                        .icon(lucide_15_icon(IconName::LayoutTemplate))
                        .label(cat.translate("dialogs.masterDocument.applyTemplate"))
                        .on_click(move |_, window, app| {
                            let _ = w_tpl.update(app, |view, cx| {
                                view.dialog_host.pending_return_to_master_dialog = true;
                                view.open_dialog_for_kind(
                                    ActiveDialog::MasterApplyTemplate,
                                    window,
                                    cx,
                                );
                            });
                        }),
                ),
        )
        .into_any_element()
}

pub(super) fn build_master_document_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.master_document;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.extend(info_banner(st.status_summary.as_deref(), cx));
    if st.read_only {
        let note = cat.translate("dialogs.masterDocument.readOnlyNote");
        body.extend(info_banner(Some(note.as_str()), cx));
    } else if !st.has_saved_master_path {
        let hint = cat.translate("dialogs.masterDocument.saveHint");
        body.extend(info_banner(Some(hint.as_str()), cx));
    }

    let count_str = st.subdocs.len().to_string();
    let list_lbl = cat
        .format("dialogs.masterDocument.chapters", &[("count", &count_str)])
        .unwrap_or_else(|_| format!("Linked Subdocuments ({count_str})"));
    let status_pill_lbl = if st.expanded {
        cat.format(
            "dialogs.masterDocument.statusExpanded",
            &[("count", &count_str)],
        )
        .unwrap_or_else(|_| cat.translate("dialogs.masterDocument.statusExpanded"))
    } else {
        cat.translate("dialogs.masterDocument.statusCollapsed")
    };
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(section_heading(list_lbl, cx))
            .child(
                div()
                    .flex_shrink_0()
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(if st.expanded {
                        cx.theme().primary.opacity(0.15)
                    } else {
                        cx.theme().secondary
                    })
                    .text_color(if st.expanded {
                        cx.theme().primary
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(status_pill_lbl),
            )
            .into_any_element(),
    );
    body.push(render_master_subdoc_list(st, &weak, cat, cx));
    body.push(render_master_action_bar(st, &weak, cat, cx));

    let w_brk = weak.clone();
    body.push(super::render_checkbox_line_disabled(
        "master-section-breaks",
        cat.translate("dialogs.masterDocument.insertSectionBreaks"),
        st.insert_section_breaks,
        st.read_only,
        move |checked, _, app| {
            let _ = w_brk.update(app, |view, cx| {
                view.dialog_host.master_document.insert_section_breaks = *checked;
                cx.notify();
            });
        },
    ));

    let w_compile = weak.clone();
    let w_close = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_end()
        .gap_2()
        .w_full()
        .child(
            Button::new("master-compile-btn")
                .primary()
                .disabled(st.read_only || st.subdocs.is_empty())
                .icon(lucide_15_icon(IconName::BookOpenText))
                .label(cat.translate("dialogs.masterDocument.compileBook"))
                .on_click(move |_, window, app| {
                    let _ = w_compile.update(app, |view, cx| {
                        let chapters = view.dialog_host.master_document.subdocs.len();
                        let cmd = view.dialog_host.master_document.compile_book_command();
                        run_master_dialog_action(view, cmd, None, None, window, cx);
                        if view.dialog_host.master_document.validation_error.is_none() {
                            let pages = view
                                .state
                                .session
                                .ensure_print_layout_arc()
                                .map_or(1, |l| l.pages.len());
                            let c = rocx_i18n::catalog(view.state.session.locale());
                            let ch_s = chapters.to_string();
                            let pg_s = pages.to_string();
                            let summary = c
                                .format(
                                    "dialogs.masterDocument.compiledCount",
                                    &[("chapters", &ch_s), ("pages", &pg_s)],
                                )
                                .unwrap_or_else(|_| {
                                    format!("Compiled {ch_s} chapters across {pg_s} pages.")
                                });
                            view.dialog_host.master_document.status_summary = Some(summary);
                            cx.notify();
                        }
                    });
                }),
        )
        .child(
            Button::new("master-close-btn")
                .outline()
                .label(cat.translate("common.close"))
                .on_click(move |_, window, app| {
                    let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
                }),
        )
        .into_any_element();
    (body, footer)
}

pub(super) fn build_paste_special_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.paste_special;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(section_heading(
        cat.translate("pasteSpecial.pasteOptions"),
        cx,
    ));

    let modes = [
        PasteSpecialMode::KeepSource,
        PasteSpecialMode::MergeFormatting,
        PasteSpecialMode::PlainText,
    ];
    let mut list = v_flex().w_full().gap_2();
    for mode in modes {
        let selected = st.mode == mode;
        let w_pick = weak.clone();
        let icon = Icon::default().path(crate::branding::lucide_icon_15px_path(mode.icon_name()));
        let card = div()
            .id(SharedString::from(format!(
                "paste-special-{}",
                mode.wire_str()
            )))
            .w_full()
            .p_2p5()
            .rounded_md()
            .border_1()
            .border_color(if selected {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .bg(if selected {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().background
            })
            .cursor_pointer()
            .on_click(move |_, _, app| {
                let _ = w_pick.update(app, |view, cx| {
                    view.dialog_host.paste_special.mode = mode;
                    view.dialog_host.paste_special.validation_error = None;
                    cx.notify();
                });
            })
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .gap_3()
                    .items_start()
                    .child(icon)
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .line_height(gpui_kit::relative(1.4))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(cat.translate(mode.label_key())),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .line_height(gpui_kit::relative(1.4))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(cat.translate(mode.desc_key())),
                            ),
                    ),
            );
        list = list.child(card);
    }
    body.push(list.into_any_element());

    let w_def = weak.clone();
    body.push(render_checkbox_line(
        "paste-special-use-default",
        cat.translate("pasteSpecial.useAsDefault"),
        st.use_as_default,
        move |checked, _, app| {
            let _ = w_def.update(app, |view, cx| {
                view.dialog_host.paste_special.use_as_default = *checked;
                cx.notify();
            });
        },
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                super::confirm_and_close_dialog(view, ActiveDialog::PasteSpecial, window, cx);
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

// --- XML/Tree Pre-fill Helpers ---

fn tab_align_str(a: TabStopAlignment) -> &'static str {
    match a {
        TabStopAlignment::Left => "left",
        TabStopAlignment::Center => "center",
        TabStopAlignment::Right => "right",
        TabStopAlignment::Decimal => "decimal",
        TabStopAlignment::Bar => "bar",
        TabStopAlignment::Clear => "clear",
        TabStopAlignment::Num => "num",
    }
}

fn tab_leader_str(l: TabStopLeader) -> &'static str {
    match l {
        TabStopLeader::None => "none",
        TabStopLeader::Dot => "dot",
        TabStopLeader::Hyphen => "hyphen",
        TabStopLeader::Underscore => "underscore",
        TabStopLeader::Heavy => "heavy",
        TabStopLeader::MiddleDot => "middleDot",
    }
}

pub(super) fn find_body_sect_pr(doc_root: &OoxmlElement) -> Option<&OoxmlElement> {
    let body = if doc_root.is_wml("body") {
        Some(doc_root)
    } else {
        find_wml_child(doc_root, "body")
    }?;
    find_wml_child(body, "sectPr")
}

pub(super) fn parse_attr_i32(el: &OoxmlElement, attr: &str) -> Option<i32> {
    el.wml_attr(attr).and_then(|s| s.parse::<i32>().ok())
}

fn find_enclosing_table_and_cell(
    root: &OoxmlElement,
    para_id: rocx_contracts::NodeId,
) -> Option<(&OoxmlElement, Option<&OoxmlElement>)> {
    find_enclosing_table_walk(root, para_id, None, None, 0)
}

fn find_enclosing_table_walk<'a>(
    el: &'a OoxmlElement,
    para_id: rocx_contracts::NodeId,
    cur_tbl: Option<&'a OoxmlElement>,
    cur_cell: Option<&'a OoxmlElement>,
    depth: usize,
) -> Option<(&'a OoxmlElement, Option<&'a OoxmlElement>)> {
    if depth > 64 {
        return None;
    }
    if el.id == para_id {
        return cur_tbl.map(|t| (t, cur_cell));
    }
    let next_tbl = if el.kind == NodeKind::Table || el.is_wml("tbl") {
        Some(el)
    } else {
        cur_tbl
    };
    let next_cell = if el.kind == NodeKind::TableCell || el.is_wml("tc") {
        Some(el)
    } else {
        cur_cell
    };
    for child in &el.children {
        if let OoxmlNode::Element(ce) = child
            && let Some(hit) =
                find_enclosing_table_walk(ce, para_id, next_tbl, next_cell, depth + 1)
        {
            return Some(hit);
        }
    }
    None
}

fn read_table_grid_widths(tbl: &OoxmlElement) -> Vec<i32> {
    let Some(grid) = find_wml_child(tbl, "tblGrid") else {
        return Vec::new();
    };
    grid.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("gridCol"))
        .filter_map(|e| parse_attr_i32(e, "w"))
        .collect()
}

fn first_table_row_is_header(tbl: &OoxmlElement) -> bool {
    let Some(first_row) = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableRow || e.is_wml("tr"))
    else {
        return false;
    };
    find_wml_child(first_row, "trPr").is_some_and(|pr| find_wml_child(pr, "tblHeader").is_some())
}

fn build_table_border_edges(
    scope: TableBorderScope,
    style: &str,
    width_eighths: u32,
    color: &str,
) -> Vec<Value> {
    let active: &[&str] = match scope {
        TableBorderScope::All => &["top", "left", "bottom", "right", "insideH", "insideV"],
        TableBorderScope::Outside => &["top", "left", "bottom", "right"],
        TableBorderScope::None | TableBorderScope::Keep => &[],
    };
    let all_edges = ["top", "left", "bottom", "right", "insideH", "insideV"];
    all_edges
        .iter()
        .map(|edge| {
            let val = if active.contains(edge) { style } else { "none" };
            json!({
                "edge": edge,
                "val": val,
                "sizeEighthsPt": width_eighths,
                "spacePt": 0,
                "color": color,
            })
        })
        .collect()
}

fn read_drawing_details(
    drawing: &OoxmlElement,
    part: &OoxmlPart,
    pkg: &OoxmlPackage,
    out: &mut ImageDialogState,
) {
    out.decorative = read_drawing_decorative(drawing);
    let mut stack = vec![drawing];
    let mut anchor_behind_doc = false;
    while let Some(el) = stack.pop() {
        match el.local_name.as_ref() {
            "anchor" => {
                anchor_behind_doc = matches!(
                    el.attr(&XmlNamespace::None, "behindDoc"),
                    Some("1" | "true")
                );
                if out.wrap_mode == "inline" {
                    out.wrap_mode = "square".to_owned();
                }
            }
            "wrapNone" => {
                out.wrap_mode = if anchor_behind_doc {
                    "behindText".to_owned()
                } else {
                    "none".to_owned()
                };
            }
            "wrapSquare" => out.wrap_mode = "square".to_owned(),
            "wrapTight" => out.wrap_mode = "tight".to_owned(),
            "wrapThrough" => out.wrap_mode = "through".to_owned(),
            "wrapTopAndBottom" => out.wrap_mode = "topAndBottom".to_owned(),
            "extent" => read_extent(el, out),
            "docPr" => {
                out.alt_text = el
                    .attr(&XmlNamespace::None, "descr")
                    .unwrap_or("")
                    .to_owned();
                out.title = el
                    .attr(&XmlNamespace::None, "title")
                    .unwrap_or("")
                    .to_owned();
            }
            "hlinkClick" if el.namespace == XmlNamespace::DrawingMl => {
                if let Some(rid) = el.attr(&XmlNamespace::Rels, "id")
                    && let Some(rel) = pkg.relationships().find_by_id(Some(&part.part_id), rid)
                    && rel.rel_type == REL_TYPE_HYPERLINK
                    && resolve_safe_click_link(&rel.raw_target).is_some()
                {
                    out.hyperlink = rel.raw_target.clone();
                }
            }
            "srcRect" => {
                out.crop_left_pct_text = crop_pct_str(el, "l");
                out.crop_top_pct_text = crop_pct_str(el, "t");
                out.crop_right_pct_text = crop_pct_str(el, "r");
                out.crop_bottom_pct_text = crop_pct_str(el, "b");
            }
            "xfrm" => {
                if let Some(rot) = el
                    .attr(&XmlNamespace::None, "rot")
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    out.rotation_deg_text = format_angle_deg(rot / 60_000.0);
                }
                out.flip_h = el.attr(&XmlNamespace::None, "flipH") == Some("1");
                out.flip_v = el.attr(&XmlNamespace::None, "flipV") == Some("1");
            }
            _ => {}
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
}

fn read_extent(el: &OoxmlElement, out: &mut ImageDialogState) {
    let cx_emu = el
        .attr(&XmlNamespace::None, "cx")
        .and_then(|s| s.parse::<f64>().ok());
    let cy_emu = el
        .attr(&XmlNamespace::None, "cy")
        .and_then(|s| s.parse::<f64>().ok());
    if let (Some(cx_v), Some(cy_v)) = (cx_emu, cy_emu)
        && cy_v > 0.0
    {
        let u = out.unit.to_length_unit();
        out.width_pt_text = format_length(cx_v / EMU_PER_PT, u);
        out.height_pt_text = format_length(cy_v / EMU_PER_PT, u);
        out.aspect_ratio = cx_v / cy_v;
    }
}

fn crop_pct_str(el: &OoxmlElement, attr: &str) -> String {
    el.attr(&XmlNamespace::None, attr)
        .and_then(|s| s.parse::<f64>().ok())
        .map_or_else(
            || "0%".to_owned(),
            |v| format_percent((v / 1000.0).clamp(0.0, 99.0)),
        )
}

fn selected_paragraph_snippet(session: &EditorSession) -> String {
    let ordered = session.ordered_selection();
    let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
        return String::new();
    };
    let Some(para) = find_element_in_part(part, ordered.start.paragraph_id) else {
        return String::new();
    };
    let full = rocx_store::project_final_paragraph_text(para);
    if ordered.start.paragraph_id != ordered.end.paragraph_id
        || ordered.start.utf16_offset >= ordered.end.utf16_offset
    {
        return String::new();
    }
    let utf16: Vec<u16> = full.encode_utf16().collect();
    let s = (ordered.start.utf16_offset as usize).min(utf16.len());
    let e = (ordered.end.utf16_offset as usize).min(utf16.len());
    String::from_utf16_lossy(&utf16[s..e])
}

fn collect_document_bookmarks(session: &EditorSession) -> Vec<String> {
    let mut names = BTreeSet::new();
    let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
        return Vec::new();
    };
    let mut stack = vec![&part.root];
    while let Some(el) = stack.pop() {
        if (el.kind == NodeKind::BookmarkStart || el.is_wml("bookmarkStart"))
            && let Some(name) = el.wml_attr("name")
            && !name.starts_with('_')
        {
            names.insert(name.to_owned());
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    names.into_iter().collect()
}

fn non_empty_owned(raw: &str) -> Option<String> {
    if raw.is_empty() {
        None
    } else {
        Some(raw.to_owned())
    }
}

/// Control discriminator choices inside [`ContentControlDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContentControlDialogKind {
    #[default]
    PlainText,
    RichText,
    Checkbox,
    DropDownList,
    ComboBox,
    Date,
    Picture,
}

impl ContentControlDialogKind {
    pub const ALL: [Self; 7] = [
        Self::PlainText,
        Self::RichText,
        Self::Checkbox,
        Self::DropDownList,
        Self::ComboBox,
        Self::Date,
        Self::Picture,
    ];

    #[must_use]
    pub const fn as_wire_str(self) -> &'static str {
        match self {
            Self::PlainText => "plainText",
            Self::RichText => "richText",
            Self::Checkbox => "checkbox",
            Self::DropDownList => "dropDownList",
            Self::ComboBox => "comboBox",
            Self::Date => "date",
            Self::Picture => "picture",
        }
    }

    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::PlainText => "dialogs.contentControl.kindPlainText",
            Self::RichText => "dialogs.contentControl.kindRichText",
            Self::Checkbox => "dialogs.contentControl.kindCheckbox",
            Self::DropDownList => "dialogs.contentControl.kindDropdown",
            Self::ComboBox => "dialogs.contentControl.kindComboBox",
            Self::Date => "dialogs.contentControl.kindDate",
            Self::Picture => "dialogs.contentControl.kindPicture",
        }
    }

    #[must_use]
    pub fn from_store_kind(kind: &ContentControlKind) -> Self {
        match kind {
            ContentControlKind::PlainText => Self::PlainText,
            ContentControlKind::RichText => Self::RichText,
            ContentControlKind::Checkbox { .. } => Self::Checkbox,
            ContentControlKind::Dropdown {
                combo_box: true, ..
            } => Self::ComboBox,
            ContentControlKind::Dropdown {
                combo_box: false, ..
            } => Self::DropDownList,
            ContentControlKind::Date { .. } => Self::Date,
            ContentControlKind::Picture => Self::Picture,
            ContentControlKind::SignatureLine => Self::PlainText,
            ContentControlKind::Group
            | ContentControlKind::Equation
            | ContentControlKind::Citation
            | ContentControlKind::Bibliography
            | ContentControlKind::DocPartObj { .. }
            | ContentControlKind::DocPartList { .. }
            | ContentControlKind::RepeatingSection { .. }
            | ContentControlKind::RepeatingSectionItem => Self::RichText,
        }
    }
}

/// Validation rule builder kind inside [`ContentControlDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContentControlValidationKind {
    #[default]
    None,
    Email,
    Phone,
    ZipCode,
    NumberRange,
    Regex,
}

impl ContentControlValidationKind {
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Email,
        Self::Phone,
        Self::ZipCode,
        Self::NumberRange,
        Self::Regex,
    ];

    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::None => "dialogs.contentControl.ruleNone",
            Self::Email => "dialogs.contentControl.ruleEmail",
            Self::Phone => "dialogs.contentControl.rulePhone",
            Self::ZipCode => "dialogs.contentControl.ruleZipCode",
            Self::NumberRange => "dialogs.contentControl.ruleNumberRange",
            Self::Regex => "dialogs.contentControl.ruleRegex",
        }
    }
}

/// Canonical preset date formats offered inside the Content Control dialog.
pub const CONTENT_CONTROL_DATE_FORMAT_PRESETS: &[&str] = &[
    "YYYY-MM-DD",
    "MM/dd/yyyy",
    "dd/MM/yyyy",
    "MMMM d, yyyy",
    "yyyy/MM/dd",
];

/// Canonical lock policies exposed inside the Content Control dialog.
const CONTENT_CONTROL_LOCKS: [(ContentControlLock, &str, &str); 4] = [
    (
        ContentControlLock::Unlocked,
        "unlocked",
        "dialogs.contentControl.lockUnlocked",
    ),
    (
        ContentControlLock::SdtLocked,
        "sdtLocked",
        "dialogs.contentControl.lockSdtLocked",
    ),
    (
        ContentControlLock::ContentLocked,
        "contentLocked",
        "dialogs.contentControl.lockContentLocked",
    ),
    (
        ContentControlLock::SdtContentLocked,
        "sdtContentLocked",
        "dialogs.contentControl.lockSdtContentLocked",
    ),
];

/// State backing [`crate::state::ActiveDialog::ContentControl`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentControlDialogState {
    pub editing_sdt_id: Option<NodeId>,
    pub kind: ContentControlDialogKind,
    pub alias: String,
    pub tag: String,
    pub placeholder: String,
    pub lock: ContentControlLock,
    pub tab_index_text: String,
    pub checked: bool,
    pub items: Vec<ContentControlListItem>,
    pub selected_item: Option<usize>,
    pub item_display_input: String,
    pub item_value_input: String,
    pub date_format: String,
    pub date_locale: String,
    pub picture_path: String,
    pub picture_alt: String,
    pub initial_picture_alt: String,
    pub required: bool,
    pub validation_kind: ContentControlValidationKind,
    pub val_min_text: String,
    pub val_max_text: String,
    pub val_pattern: String,
    pub val_message: String,
    pub sample_value: String,
    pub validation_error: Option<String>,
}

impl Default for ContentControlDialogState {
    fn default() -> Self {
        Self {
            editing_sdt_id: None,
            kind: ContentControlDialogKind::PlainText,
            alias: String::new(),
            tag: String::new(),
            placeholder: String::new(),
            lock: ContentControlLock::Unlocked,
            tab_index_text: String::new(),
            checked: false,
            items: Vec::new(),
            selected_item: None,
            item_display_input: String::new(),
            item_value_input: String::new(),
            date_format: "YYYY-MM-DD".to_owned(),
            date_locale: "en-US".to_owned(),
            picture_path: String::new(),
            picture_alt: String::new(),
            initial_picture_alt: String::new(),
            required: false,
            validation_kind: ContentControlValidationKind::None,
            val_min_text: String::new(),
            val_max_text: String::new(),
            val_pattern: String::new(),
            val_message: String::new(),
            sample_value: String::new(),
            validation_error: None,
        }
    }
}

impl ContentControlDialogState {
    /// Populates the dialog for editing `edit_sdt_id` or inserting a new control (`None`).
    #[must_use]
    pub fn from_session(session: &EditorSession, edit_sdt_id: Option<NodeId>) -> Self {
        let mut st = Self::default();
        let Some(target_id) = edit_sdt_id else {
            return st;
        };
        let controls = list_document_content_controls(session.package());
        let Some(summary) = controls.into_iter().find(|c| c.sdt_id == target_id) else {
            return st;
        };
        st.editing_sdt_id = Some(target_id);
        st.kind = ContentControlDialogKind::from_store_kind(&summary.kind);
        st.alias = summary.alias.unwrap_or_default();
        st.tag = summary.tag.unwrap_or_default();
        st.placeholder = summary.placeholder.unwrap_or_default();
        st.lock = summary.lock;
        st.tab_index_text = summary
            .tab_index
            .map_or_else(String::new, |v| v.to_string());
        st.required = summary.required;
        st.sample_value = summary.current_value;
        match summary.kind {
            ContentControlKind::Checkbox { checked } => st.checked = checked,
            ContentControlKind::Dropdown { items, .. } => {
                if let Some(first) = items.first() {
                    st.selected_item = Some(0);
                    st.item_display_input = first.display_text.clone();
                    st.item_value_input = first.value.clone();
                }
                st.items = items;
            }
            ContentControlKind::Date { format, locale } => {
                if let Some(fmt) = format {
                    st.date_format = fmt;
                }
                if let Some(loc) = locale {
                    st.date_locale = loc;
                }
            }
            ContentControlKind::Picture => {
                let alt = summary.picture_alt.unwrap_or_default();
                st.picture_alt = alt.clone();
                st.initial_picture_alt = alt;
            }
            _ => {}
        }
        st.populate_validation_rule(summary.validation.as_ref());
        st
    }

    fn populate_validation_rule(&mut self, rule: Option<&FormValidationRule>) {
        match rule {
            None | Some(FormValidationRule::None) => {
                self.validation_kind = ContentControlValidationKind::None;
            }
            Some(FormValidationRule::Email) => {
                self.validation_kind = ContentControlValidationKind::Email;
            }
            Some(FormValidationRule::Phone) => {
                self.validation_kind = ContentControlValidationKind::Phone;
            }
            Some(FormValidationRule::ZipCode) => {
                self.validation_kind = ContentControlValidationKind::ZipCode;
            }
            Some(FormValidationRule::NumberRange { min, max }) => {
                self.validation_kind = ContentControlValidationKind::NumberRange;
                self.val_min_text = min.map_or_else(String::new, format_num_trim);
                self.val_max_text = max.map_or_else(String::new, format_num_trim);
            }
            Some(FormValidationRule::Regex { pattern, message }) => {
                self.validation_kind = ContentControlValidationKind::Regex;
                self.val_pattern = pattern.clone();
                self.val_message = message.clone().unwrap_or_default();
            }
        }
    }

    /// Parses and validates the active [`FormValidationRule`].
    pub fn build_validation_rule(&self) -> Result<FormValidationRule, String> {
        let rule = match self.validation_kind {
            ContentControlValidationKind::None => FormValidationRule::None,
            ContentControlValidationKind::Email => FormValidationRule::Email,
            ContentControlValidationKind::Phone => FormValidationRule::Phone,
            ContentControlValidationKind::ZipCode => FormValidationRule::ZipCode,
            ContentControlValidationKind::NumberRange => {
                let min = parse_opt_finite_f64(&self.val_min_text, "min")?;
                let max = parse_opt_finite_f64(&self.val_max_text, "max")?;
                FormValidationRule::NumberRange { min, max }
            }
            ContentControlValidationKind::Regex => FormValidationRule::Regex {
                pattern: self.val_pattern.clone(),
                message: non_empty_owned(self.val_message.trim()),
            },
        };
        rule.validate().map_err(|e| e.to_string())?;
        Ok(rule)
    }

    /// Evaluates live validation error preview against `sample_value` (or rule configuration errors).
    #[must_use]
    pub fn live_validation_error(&self) -> Option<String> {
        let rule = match self.build_validation_rule() {
            Ok(r) => r,
            Err(err) => return Some(err),
        };
        validate_form_field_value(&rule, self.required, &self.sample_value)
            .err()
            .map(|e| e.to_string())
    }

    /// Adds a new dropdown/combo-box option or updates the selected one when inputs are non-empty.
    pub fn add_or_update_item(&mut self) -> bool {
        let disp = self.item_display_input.trim();
        let val = self.item_value_input.trim();
        if disp.is_empty() && val.is_empty() {
            return false;
        }
        let item = ContentControlListItem {
            display_text: if disp.is_empty() {
                val.to_owned()
            } else {
                disp.to_owned()
            },
            value: if val.is_empty() {
                disp.to_owned()
            } else {
                val.to_owned()
            },
        };
        if let Some(idx) = self.selected_item.filter(|&i| i < self.items.len()) {
            self.items[idx] = item;
        } else {
            self.items.push(item);
            self.selected_item = Some(self.items.len() - 1);
        }
        true
    }

    /// Appends a new item explicitly without overwriting an existing selected item.
    pub fn append_new_item(&mut self) -> bool {
        self.selected_item = None;
        self.add_or_update_item()
    }

    /// Removes the selected list item, clamping `selected_item`.
    pub fn remove_selected_item(&mut self) -> bool {
        let Some(idx) = self.selected_item.filter(|&i| i < self.items.len()) else {
            return false;
        };
        self.items.remove(idx);
        self.selected_item = if self.items.is_empty() {
            None
        } else {
            Some(idx.min(self.items.len() - 1))
        };
        self.sync_item_inputs_from_selection();
        true
    }

    /// Moves the selected list item up (`-1`) or down (`+1`).
    pub fn move_selected_item(&mut self, delta: isize) -> bool {
        let Some(idx) = self.selected_item.filter(|&i| i < self.items.len()) else {
            return false;
        };
        let next = idx as isize + delta;
        if next < 0 || next >= self.items.len() as isize {
            return false;
        }
        let target = next as usize;
        self.items.swap(idx, target);
        self.selected_item = Some(target);
        true
    }

    fn sync_item_inputs_from_selection(&mut self) {
        if let Some(item) = self.selected_item.and_then(|i| self.items.get(i)) {
            self.item_display_input = item.display_text.clone();
            self.item_value_input = item.value.clone();
        } else {
            self.item_display_input.clear();
            self.item_value_input.clear();
        }
    }

    /// Converts current dialog fields into `insert.contentControl` or `form.setProperties` commands.
    pub fn to_commands(&self, _cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let rule = self.build_validation_rule()?;
        let tab_index = parse_opt_tab_index(&self.tab_index_text)?;
        let lock_str = CONTENT_CONTROL_LOCKS
            .iter()
            .find(|(l, _, _)| *l == self.lock)
            .map_or("unlocked", |(_, s, _)| *s);

        let mut map = serde_json::Map::new();
        map.insert(
            "kind".to_owned(),
            Value::String(self.kind.as_wire_str().to_owned()),
        );
        map.insert("lock".to_owned(), Value::String(lock_str.to_owned()));
        map.insert("required".to_owned(), Value::Bool(self.required));
        map.insert("validation".to_owned(), validation_rule_to_json(&rule));

        self.insert_text_and_tab_params(&mut map, tab_index);
        self.insert_kind_specific_params(&mut map);

        let primary_cmd = if let Some(sdt_id) = self.editing_sdt_id {
            map.insert("sdtId".to_owned(), json!(sdt_id.0));
            CommandRequest::new(
                CommandId::new("form.setProperties").map_err(|e| e.to_string())?,
                Value::Object(map),
            )
        } else {
            CommandRequest::new(
                CommandId::new("insert.contentControl").map_err(|e| e.to_string())?,
                Value::Object(map),
            )
        };

        let mut cmds = vec![primary_cmd];
        self.append_picture_commands(&mut cmds)?;
        Ok(cmds)
    }

    fn append_picture_commands(&self, cmds: &mut Vec<CommandRequest>) -> Result<(), String> {
        if self.kind != ContentControlDialogKind::Picture {
            return Ok(());
        }
        if !self.picture_path.trim().is_empty() {
            let mut pic_map = serde_json::Map::new();
            pic_map.insert("kind".to_owned(), Value::String("picture".to_owned()));
            pic_map.insert(
                "path".to_owned(),
                Value::String(self.picture_path.trim().to_owned()),
            );
            if let Some(sdt_id) = self.editing_sdt_id {
                pic_map.insert("sdtId".to_owned(), json!(sdt_id.0));
            }
            if let Some(alt) = non_empty_owned(self.picture_alt.trim()) {
                pic_map.insert("altText".to_owned(), Value::String(alt));
            }
            cmds.push(CommandRequest::new(
                CommandId::new("insert.setContentControlValue").map_err(|e| e.to_string())?,
                Value::Object(pic_map),
            ));
        } else if let Some(sdt_id) = self.editing_sdt_id
            && self.picture_alt.trim() != self.initial_picture_alt.trim()
        {
            let mut pic_map = serde_json::Map::new();
            pic_map.insert("kind".to_owned(), Value::String("picture".to_owned()));
            pic_map.insert("sdtId".to_owned(), json!(sdt_id.0));
            let alt_val =
                non_empty_owned(self.picture_alt.trim()).map_or(Value::Null, Value::String);
            pic_map.insert("altText".to_owned(), alt_val);
            cmds.push(CommandRequest::new(
                CommandId::new("insert.setContentControlValue").map_err(|e| e.to_string())?,
                Value::Object(pic_map),
            ));
        }
        Ok(())
    }

    fn insert_text_and_tab_params(
        &self,
        map: &mut serde_json::Map<String, Value>,
        tab_index: Option<u32>,
    ) {
        let is_edit = self.editing_sdt_id.is_some();
        insert_opt_or_null_str(map, "alias", self.alias.trim(), is_edit);
        insert_opt_or_null_str(map, "tag", self.tag.trim(), is_edit);
        insert_opt_or_null_str(map, "placeholder", self.placeholder.trim(), is_edit);
        match tab_index {
            Some(v) => {
                map.insert("tabIndex".to_owned(), json!(v));
            }
            None if is_edit => {
                map.insert("tabIndex".to_owned(), Value::Null);
            }
            None => {}
        }
    }

    fn insert_kind_specific_params(&self, map: &mut serde_json::Map<String, Value>) {
        match self.kind {
            ContentControlDialogKind::Checkbox => {
                map.insert("checked".to_owned(), Value::Bool(self.checked));
            }
            ContentControlDialogKind::DropDownList | ContentControlDialogKind::ComboBox => {
                map.insert(
                    "comboBox".to_owned(),
                    Value::Bool(self.kind == ContentControlDialogKind::ComboBox),
                );
                let items: Vec<Value> = self
                    .items
                    .iter()
                    .map(|it| {
                        json!({
                            "displayText": it.display_text,
                            "value": it.value,
                        })
                    })
                    .collect();
                map.insert("items".to_owned(), Value::Array(items));
            }
            ContentControlDialogKind::Date => {
                if let Some(fmt) = non_empty_owned(self.date_format.trim()) {
                    map.insert("format".to_owned(), Value::String(fmt));
                }
                if let Some(loc) = non_empty_owned(self.date_locale.trim()) {
                    map.insert("locale".to_owned(), Value::String(loc));
                }
            }
            ContentControlDialogKind::PlainText
            | ContentControlDialogKind::RichText
            | ContentControlDialogKind::Picture => {}
        }
    }
}

fn insert_opt_or_null_str(
    map: &mut serde_json::Map<String, Value>,
    key: &str,
    val: &str,
    null_if_empty: bool,
) {
    if !val.is_empty() {
        map.insert(key.to_owned(), Value::String(val.to_owned()));
    } else if null_if_empty {
        map.insert(key.to_owned(), Value::Null);
    }
}

fn parse_opt_finite_f64(raw: &str, label: &str) -> Result<Option<f64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val = trimmed
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("Invalid {label} number: {trimmed}"))?;
    Ok(Some(val))
}

fn parse_opt_tab_index(raw: &str) -> Result<Option<u32>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val = trimmed
        .parse::<u32>()
        .map_err(|_| format!("Invalid tab index: {trimmed}"))?;
    Ok(Some(val))
}

fn validation_rule_to_json(rule: &FormValidationRule) -> Value {
    match rule {
        FormValidationRule::None => json!("none"),
        FormValidationRule::Email => json!("email"),
        FormValidationRule::Phone => json!("phone"),
        FormValidationRule::ZipCode => json!("zipCode"),
        FormValidationRule::NumberRange { min, max } => {
            json!({ "rule": "numberRange", "min": min, "max": max })
        }
        FormValidationRule::Regex { pattern, message } => {
            json!({ "rule": "regex", "pattern": pattern, "message": message })
        }
    }
}

pub(super) fn build_content_control_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.content_control;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items = Vec::new();

    form_items.push(build_cc_kind_selector(st, weak.clone(), cat, cx));
    build_cc_metadata_fields(st, host, weak.clone(), cat, cx, &mut form_items);
    build_cc_kind_options(st, host, weak.clone(), cat, cx, &mut form_items);
    build_cc_validation_section(st, host, weak.clone(), cat, cx, &mut form_items);
    body.push(scrollable_dialog_body("cc-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.content_control.to_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.content_control.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_cc_kind_selector(
    st: &ContentControlDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options: Vec<(ContentControlDialogKind, String)> = ContentControlDialogKind::ALL
        .iter()
        .map(|&kind| (kind, cat.translate(kind.label_key())))
        .collect();
    let dd = render_dropdown_selector(
        "cc-kind-dd",
        &options,
        st.kind,
        220.0,
        move |kind, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.content_control.kind = kind;
                view.dialog_host.content_control.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.contentControl.kind"), dd, cx)
}

fn build_cc_metadata_fields(
    st: &ContentControlDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.contentControl.alias"),
            input_control(host, "cc.alias", 250.0),
            cx,
        ),
        form_row(
            cat.translate("dialogs.contentControl.tag"),
            input_control(host, "cc.tag", 250.0),
            cx,
        ),
        cx,
    ));
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.contentControl.placeholderText"),
            input_control(host, "cc.placeholder", 250.0),
            cx,
        ),
        form_row(
            cat.translate("dialogs.contentControl.tabIndex"),
            input_control(host, "cc.tab_index", 250.0),
            cx,
        ),
        cx,
    ));
    let lock_opts: Vec<(ContentControlLock, String)> = CONTENT_CONTROL_LOCKS
        .iter()
        .map(|&(lock_val, _, key)| (lock_val, cat.translate(key)))
        .collect();
    let w_lock = weak.clone();
    let lock_radio = render_radio_selector(
        "cc-lock-radio",
        &lock_opts,
        st.lock,
        true,
        move |lock_val, _, app| {
            let _ = w_lock.update(app, |view, cx| {
                view.dialog_host.content_control.lock = lock_val;
                view.dialog_host.content_control.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("dialogs.contentControl.lock"),
        lock_radio,
        cx,
    ));
}

fn build_cc_kind_options(
    st: &ContentControlDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    match st.kind {
        ContentControlDialogKind::Checkbox => {
            let w = weak;
            body.push(render_checkbox_line(
                "cc-checked-initial",
                cat.translate("dialogs.contentControl.checkboxInitial"),
                st.checked,
                move |checked, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.content_control.checked = *checked;
                        cx.notify();
                    });
                },
            ));
        }
        ContentControlDialogKind::DropDownList | ContentControlDialogKind::ComboBox => {
            build_cc_list_editor(st, host, weak, cat, cx, body);
        }
        ContentControlDialogKind::Date => {
            build_cc_date_options(host, weak, cat, cx, body);
        }
        ContentControlDialogKind::Picture => {
            body.push(form_grid_pair(
                form_row(
                    cat.translate("dialogs.contentControl.picturePath"),
                    input_control(host, "cc.picture_path", 250.0),
                    cx,
                ),
                form_row(
                    cat.translate("dialogs.contentControl.pictureAlt"),
                    input_control(host, "cc.picture_alt", 250.0),
                    cx,
                ),
                cx,
            ));
        }
        ContentControlDialogKind::PlainText | ContentControlDialogKind::RichText => {}
    }
}

fn build_cc_list_editor(
    st: &ContentControlDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    body.push(section_heading(
        cat.translate("dialogs.contentControl.listItems"),
        cx,
    ));
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.contentControl.itemDisplay"),
            input_control(host, "cc.item_display", 220.0),
            cx,
        ),
        form_row(
            cat.translate("dialogs.contentControl.itemValue"),
            input_control(host, "cc.item_value", 220.0),
            cx,
        ),
        cx,
    ));
    body.push(build_cc_list_buttons(
        weak.clone(),
        cc_list_update_button_enabled(st),
        cat,
        cx,
    ));

    let mut list_box = v_flex()
        .w_full()
        .gap_1()
        .p_1p5()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .max_h(px(120.0))
        .overflow_y_scrollbar();
    for (idx, item) in st.items.iter().enumerate() {
        let selected = st.selected_item == Some(idx);
        let w = weak.clone();
        let label = format!("{}  ({})", item.display_text, item.value);
        list_box = list_box.child(
            div()
                .id(SharedString::from(format!("cc-item-row-{idx}")))
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .when(selected, |d| d.bg(cx.theme().accent))
                .text_xs()
                .child(label)
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.content_control.selected_item = Some(idx);
                        view.dialog_host
                            .content_control
                            .sync_item_inputs_from_selection();
                        let disp = view.dialog_host.content_control.item_display_input.clone();
                        let val = view.dialog_host.content_control.item_value_input.clone();
                        view.dialog_host
                            .set_input_text("cc.item_display", &disp, window, cx);
                        view.dialog_host
                            .set_input_text("cc.item_value", &val, window, cx);
                        cx.notify();
                    });
                }),
        );
    }
    body.push(
        div()
            .w_full()
            .max_h(px(120.0))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_sm()
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(list_box)
            .into_any_element(),
    );
}

pub(crate) fn cc_list_update_button_enabled(st: &ContentControlDialogState) -> bool {
    st.selected_item.is_some_and(|idx| idx < st.items.len())
}

fn build_cc_list_buttons(
    weak: WeakEntity<AppWorkspaceView>,
    has_selected_item: bool,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_add = weak.clone();
    let w_upd = weak.clone();
    let w_rm = weak.clone();
    let w_up = weak.clone();
    let w_dn = weak;
    h_flex()
        .flex_row_dir(cx)
        .gap_1p5()
        .child(
            Button::new("cc-item-add")
                .outline()
                .xsmall()
                .icon(lucide_15_icon(IconName::Plus))
                .label(cat.translate("dialogs.contentControl.addItem"))
                .on_click(move |_, window, app| {
                    let _ = w_add.update(app, |view, cx| {
                        if view.dialog_host.content_control.append_new_item() {
                            view.dialog_host
                                .set_input_text("cc.item_display", "", window, cx);
                            view.dialog_host
                                .set_input_text("cc.item_value", "", window, cx);
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("cc-item-update")
                .outline()
                .xsmall()
                .disabled(!has_selected_item)
                .label(cat.translate("dialogs.contentControl.updateItem"))
                .on_click(move |_, window, app| {
                    let _ = w_upd.update(app, |view, cx| {
                        if view.dialog_host.content_control.add_or_update_item() {
                            view.dialog_host
                                .content_control
                                .sync_item_inputs_from_selection();
                            let disp = view.dialog_host.content_control.item_display_input.clone();
                            let val = view.dialog_host.content_control.item_value_input.clone();
                            view.dialog_host
                                .set_input_text("cc.item_display", &disp, window, cx);
                            view.dialog_host
                                .set_input_text("cc.item_value", &val, window, cx);
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("cc-item-remove")
                .outline()
                .xsmall()
                .icon(lucide_15_icon(IconName::Trash))
                .label(cat.translate("dialogs.contentControl.removeItem"))
                .on_click(move |_, window, app| {
                    let _ = w_rm.update(app, |view, cx| {
                        view.dialog_host.content_control.remove_selected_item();
                        let disp = view.dialog_host.content_control.item_display_input.clone();
                        let val = view.dialog_host.content_control.item_value_input.clone();
                        view.dialog_host
                            .set_input_text("cc.item_display", &disp, window, cx);
                        view.dialog_host
                            .set_input_text("cc.item_value", &val, window, cx);
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("cc-item-up")
                .outline()
                .xsmall()
                .icon(lucide_15_icon(IconName::ArrowUp))
                .on_click(move |_, _, app| {
                    let _ = w_up.update(app, |view, cx| {
                        view.dialog_host.content_control.move_selected_item(-1);
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("cc-item-down")
                .outline()
                .xsmall()
                .icon(lucide_15_icon(IconName::ArrowDown))
                .on_click(move |_, _, app| {
                    let _ = w_dn.update(app, |view, cx| {
                        view.dialog_host.content_control.move_selected_item(1);
                        cx.notify();
                    });
                }),
        )
        .into_any_element()
}

fn build_cc_date_options(
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.contentControl.dateFormat"),
            input_control(host, "cc.date_format", 250.0),
            cx,
        ),
        form_row(
            cat.translate("dialogs.contentControl.dateLocale"),
            input_control(host, "cc.date_locale", 180.0),
            cx,
        ),
        cx,
    ));
    let current = &host.content_control.date_format;
    let labels: Vec<String> = CONTENT_CONTROL_DATE_FORMAT_PRESETS
        .iter()
        .map(|&preset| preset.to_owned())
        .collect();
    let selected_idx = CONTENT_CONTROL_DATE_FORMAT_PRESETS
        .iter()
        .position(|&preset| preset == current);
    let w_preset = weak.clone();
    let preset_dd = render_dropdown_index_selector(
        "cc-date-fmt-dd",
        &labels,
        selected_idx,
        200.0,
        move |idx, window, app| {
            if let Some(&preset) = CONTENT_CONTROL_DATE_FORMAT_PRESETS.get(idx) {
                let _ = w_preset.update(app, |view, cx| {
                    view.dialog_host.content_control.date_format = preset.to_owned();
                    view.dialog_host
                        .set_input_text("cc.date_format", preset, window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    );
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .child(preset_dd)
            .into_any_element(),
    );
}

fn build_cc_validation_section(
    st: &ContentControlDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    body.push(section_heading(
        cat.translate("dialogs.contentControl.validationRule"),
        cx,
    ));
    let w_req = weak.clone();
    body.push(render_checkbox_line(
        "cc-required",
        cat.translate("dialogs.contentControl.required"),
        st.required,
        move |checked, _, app| {
            let _ = w_req.update(app, |view, cx| {
                view.dialog_host.content_control.required = *checked;
                cx.notify();
            });
        },
    ));
    let rule_opts: Vec<(ContentControlValidationKind, String)> = ContentControlValidationKind::ALL
        .iter()
        .map(|&rule| (rule, cat.translate(rule.label_key())))
        .collect();
    let w_rule = weak.clone();
    let rule_dd = render_dropdown_selector(
        "cc-rule-dd",
        &rule_opts,
        st.validation_kind,
        220.0,
        move |rule, _, app| {
            let _ = w_rule.update(app, |view, cx| {
                view.dialog_host.content_control.validation_kind = rule;
                view.dialog_host.content_control.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("dialogs.contentControl.ruleType"),
        rule_dd,
        cx,
    ));
    match st.validation_kind {
        ContentControlValidationKind::NumberRange => {
            body.push(form_grid_pair(
                form_row(
                    cat.translate("dialogs.contentControl.valMin"),
                    input_control(host, "cc.val_min", 180.0),
                    cx,
                ),
                form_row(
                    cat.translate("dialogs.contentControl.valMax"),
                    input_control(host, "cc.val_max", 180.0),
                    cx,
                ),
                cx,
            ));
        }
        ContentControlValidationKind::Regex => {
            let w_help = weak.clone();
            let help_tip = cat.translate("regexHelp.buttonTooltip");
            let pattern_with_help = h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(input_control(host, "cc.val_pattern", 210.0))
                .child(
                    Button::new("cc-regex-help")
                        .outline()
                        .xsmall()
                        .compact()
                        .icon(lucide_15_icon(IconName::CircleQuestionMark))
                        .tooltip(help_tip.clone())
                        .accessibility_label(help_tip)
                        .on_click(move |_, window, app| {
                            let _ = w_help.update(app, |view, cx| {
                                view.open_regex_help_window(
                                    crate::ui::regex_help::RegexHelpContext::FormValidation,
                                    window,
                                    cx,
                                );
                            });
                        }),
                );
            body.push(form_grid_pair(
                form_row(
                    cat.translate("dialogs.contentControl.rulePattern"),
                    pattern_with_help,
                    cx,
                ),
                form_row(
                    cat.translate("dialogs.contentControl.ruleMessage"),
                    input_control(host, "cc.val_message", 240.0),
                    cx,
                ),
                cx,
            ));
        }
        _ => {}
    }
    body.push(form_row(
        cat.translate("dialogs.contentControl.sampleValue"),
        input_control(host, "cc.sample", 280.0),
        cx,
    ));
    if st.validation_kind != ContentControlValidationKind::None {
        if let Some(err) = st.live_validation_error() {
            body.extend(error_banner(Some(err.as_str()), cx));
        } else {
            body.extend(info_banner(
                Some(&cat.translate("dialogs.contentControl.previewValid")),
                cx,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::{CommandId, NodeId, ResourceLimits};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::OoxmlPackage;
    use serde_json::json;

    use super::{
        BordersShadingDialogState, DropCapDialogState, EquationDialogState, FontDialogState,
        HyperlinkDialogState, ImageDialogState, ImageDimensionUnit, InsertSpecialDialogsState,
        InsertTableDialogState, LineNumbersDialogState, PageBordersDialogState,
        PageSetupDialogState, ParagraphDialogState, SpecialIndentKind, SplitCellDialogState,
        TablePropertiesDialogState, TabsDialogState, WatermarkDialogState,
    };

    #[test]
    fn font_dialog_validates_bounds_and_builds_commands() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);
        let mut st = FontDialogState::from_session(&session);
        st.family = "Cambria".to_owned();
        st.size_pt_text = "14.5".to_owned();
        st.bold = true;
        st.color_hex = "#1a2b3c".to_owned();
        let cmds = st.validate_and_commands(cat).expect("valid font");
        for req in cmds {
            session.execute_command(req).expect("apply font command");
        }

        let mut bad = st.clone();
        bad.size_pt_text = "5000".to_owned();
        assert!(bad.validate_and_commands(cat).is_err());

        let mut clr = st;
        clr.clear_formatting = true;
        let clr_cmds = clr.validate_and_commands(cat).expect("clear");
        assert_eq!(clr_cmds.len(), 1);
        assert_eq!(clr_cmds[0].command.as_str(), "text.clearFormatting");
    }

    #[test]
    fn paragraph_tabs_borders_and_page_setup_round_trip_commands() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);

        let mut para = ParagraphDialogState::from_session(&session);
        para.alignment = "center".to_owned();
        para.special_indent = SpecialIndentKind::Hanging;
        para.special_by_pt_text = "18 pt".to_owned();
        para.contextual_spacing = true;
        para.composer_mode = rocx_contracts::ParagraphComposerMode::MultiLine;
        for req in para.validate_and_commands(cat).expect("para cmds") {
            session.execute_command(req).expect("exec para");
        }
        assert_eq!(
            rocx_store::read_paragraph_composer(session.package()),
            rocx_contracts::ParagraphComposerMode::MultiLine
        );

        let mut tabs = TabsDialogState::from_session(&session);
        tabs.position_pt_text = "72 pt".to_owned();
        tabs.alignment = "right".to_owned();
        tabs.leader = "dot".to_owned();
        tabs.set_or_add_stop(cat).expect("add tab");
        let tab_cmd = tabs.to_command().expect("tab cmd");
        assert_eq!(tab_cmd.command.as_str(), "paragraph.tabs");
        session.execute_command(tab_cmd).expect("exec tabs");
        let reloaded_tabs = TabsDialogState::from_session(&session);
        assert_eq!(reloaded_tabs.stops.len(), 1);
        assert_eq!(reloaded_tabs.stops[0].position_twips, 1440);

        let mut bdr = BordersShadingDialogState::from_session(&session);
        bdr.top = true;
        bdr.bottom = true;
        bdr.shading_fill_hex = "eef2ff".to_owned();
        for req in bdr.validate_and_commands(cat).expect("borders") {
            session.execute_command(req).expect("exec border");
        }

        let mut ps = PageSetupDialogState::from_session(&session);
        ps.select_preset("a4");
        ps.select_orientation("landscape");
        for req in ps.validate_and_commands(cat).expect("page setup") {
            session.execute_command(req).expect("exec page setup");
        }

        let mut bad_ps = ps;
        bad_ps.margin_left_in_text = "NaN".to_owned();
        assert!(bad_ps.validate_and_commands(cat).is_err());
    }

    #[test]
    fn hyperlink_rejects_unsafe_schemes_and_table_image_prefill() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);

        for unsafe_uri in [
            "javascript:alert(1)",
            "data:text/html,<script>",
            "vbscript:msgbox",
            "file:///etc/passwd",
        ] {
            assert!(
                InsertSpecialDialogsState::validate_hyperlink_url(unsafe_uri, cat).is_err(),
                "must reject {unsafe_uri}"
            );
            let bad = HyperlinkDialogState {
                text: "Bad".to_owned(),
                url: unsafe_uri.to_owned(),
                ..HyperlinkDialogState::default()
            };
            assert!(bad.to_command(cat).is_err());
        }

        let anchor_link = HyperlinkDialogState {
            text: "Jump".to_owned(),
            url: "#SectionOne".to_owned(),
            ..HyperlinkDialogState::default()
        };
        assert_eq!(
            anchor_link.to_command(cat).expect("hash anchor").params["anchor"],
            "SectionOne"
        );

        let good_bm = super::BookmarkDialogState {
            name: "SectionOne".to_owned(),
            ..super::BookmarkDialogState::default()
        };
        session
            .execute_command(good_bm.add_command(cat).expect("valid bookmark"))
            .expect("exec bm");
        let bad_bm = super::BookmarkDialogState {
            name: "123Invalid".to_owned(),
            ..super::BookmarkDialogState::default()
        };
        assert!(bad_bm.add_command(cat).is_err());

        let good_link = HyperlinkDialogState {
            text: "Docs".to_owned(),
            url: "https://example.org/spec".to_owned(),
            tooltip: "Open spec".to_owned(),
            ..HyperlinkDialogState::default()
        };
        let link_cmd = good_link.to_command(cat).expect("valid hyperlink");
        session.execute_command(link_cmd).expect("exec link");

        let tbl_ins = InsertTableDialogState {
            rows_text: "2".to_owned(),
            cols_text: "2".to_owned(),
            ..InsertTableDialogState::default()
        };
        session
            .execute_command(tbl_ins.to_command(cat).expect("insert table"))
            .expect("exec insert table");
        let tbl_props = TablePropertiesDialogState::from_session(&session);
        assert!(tbl_props.has_table);
        for req in tbl_props.validate_and_commands(cat).expect("tbl props") {
            session.execute_command(req).expect("exec tbl props");
        }
        let split = SplitCellDialogState::default();
        session
            .execute_command(split.to_command(cat).expect("split"))
            .expect("exec split");

        let eq = EquationDialogState {
            source_text: "a^2 + b^2 = c^2".to_owned(),
            ..EquationDialogState::default()
        };
        session
            .execute_command(eq.to_command(cat).expect("eq"))
            .expect("exec eq");

        let wm = WatermarkDialogState::default();
        session
            .execute_command(wm.to_command(cat).expect("wm"))
            .expect("exec wm");

        let img = ImageDialogState::from_session(&session);
        assert!(img.validate_and_commands(cat).is_ok());

        let mut bad_img = img;
        bad_img.hyperlink = "javascript:void(0)".to_owned();
        assert!(bad_img.validate_and_commands(cat).is_err());
        assert_eq!(json!({}), json!({}));
    }

    #[test]
    fn tabs_clear_inherited_bookmark_delete_and_table_column_widths() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);

        // I1: Snapshot initial tab stops so clearing/removing emits <w:tab w:val="clear"/>.
        let mut add_tabs = TabsDialogState::from_session(&session);
        add_tabs.position_pt_text = "36 pt".to_owned();
        add_tabs.set_or_add_stop(cat).expect("add 36pt");
        add_tabs.position_pt_text = "72 pt".to_owned();
        add_tabs.set_or_add_stop(cat).expect("add 72pt");
        session
            .execute_command(add_tabs.to_command().expect("tab cmd"))
            .expect("exec add tabs");

        let mut edit_tabs = TabsDialogState::from_session(&session);
        assert_eq!(edit_tabs.initial_positions_twips, vec![720, 1440]);
        edit_tabs.selected_index = Some(1);
        edit_tabs.remove_selected();
        let remove_cmd = edit_tabs.to_command().expect("remove cmd");
        assert_eq!(
            remove_cmd.params["inForcePositionsTwips"],
            json!([720, 1440])
        );
        session.execute_command(remove_cmd).expect("exec remove");
        let after_remove = TabsDialogState::from_session(&session);
        assert_eq!(after_remove.stops.len(), 1);
        assert_eq!(after_remove.stops[0].position_twips, 720);

        let mut clear_tabs = after_remove;
        clear_tabs.clear_all();
        session
            .execute_command(clear_tabs.to_command().expect("clear cmd"))
            .expect("exec clear");
        assert!(TabsDialogState::from_session(&session).stops.is_empty());

        // C1: Bookmark delete sends `insert.deleteBookmark` and removes bookmark.
        let mut bm = super::BookmarkDialogState {
            name: "KeepMe".to_owned(),
            ..super::BookmarkDialogState::default()
        };
        session
            .execute_command(bm.add_command(cat).expect("add KeepMe"))
            .expect("exec KeepMe");
        bm.name = "DropMe".to_owned();
        session
            .execute_command(bm.add_command(cat).expect("add DropMe"))
            .expect("exec DropMe");
        let mut bm_loaded = super::BookmarkDialogState::from_session(&session);
        bm_loaded.selected = Some("DropMe".to_owned());
        let del_cmd = bm_loaded.delete_command().expect("delete cmd");
        assert_eq!(del_cmd.command.as_str(), "insert.deleteBookmark");
        session.execute_command(del_cmd).expect("exec delete bm");
        let bm_after = super::BookmarkDialogState::from_session(&session);
        assert_eq!(bm_after.existing, vec!["KeepMe".to_owned()]);
        let empty_bm = super::BookmarkDialogState::default();
        assert!(empty_bm.delete_command().is_none());

        // I5: Table column widths inspected from w:tblGrid and applied via table.columnWidths.
        assert!(!TablePropertiesDialogState::from_session(&session).has_table);
        let ins_tbl = InsertTableDialogState {
            rows_text: "2".to_owned(),
            cols_text: "2".to_owned(),
            ..InsertTableDialogState::default()
        };
        session
            .execute_command(ins_tbl.to_command(cat).expect("ins cmd"))
            .expect("exec insert table");
        let mut tbl = TablePropertiesDialogState::from_session(&session);
        assert!(tbl.has_table);
        assert_eq!(tbl.column_count, 2);
        assert!(!tbl.column_widths_pt_text.is_empty());
        tbl.column_widths_pt_text = "180 pt, 288 pt".to_owned();
        let cmds = tbl.validate_and_commands(cat).expect("valid col widths");
        let cw_cmd = cmds
            .iter()
            .find(|c| c.command.as_str() == "table.columnWidths")
            .expect("table.columnWidths emitted");
        assert_eq!(cw_cmd.params["widthsTwips"], json!([3600, 5760]));
        for cmd in cmds {
            session.execute_command(cmd).expect("apply table props");
        }
        let reloaded_tbl = TablePropertiesDialogState::from_session(&session);
        assert_eq!(reloaded_tbl.column_widths_pt_text, "2.5 in, 4 in");

        let mut bad_tbl = reloaded_tbl;
        bad_tbl.column_widths_pt_text = "180".to_owned();
        assert!(bad_tbl.validate_and_commands(cat).is_err());
    }

    fn assert_image_unit_conversions(img: &mut ImageDialogState, cat: &rocx_i18n::Catalog) {
        img.width_pt_text = "144 pt".to_owned();
        img.height_pt_text = "72 pt".to_owned();
        img.set_unit(ImageDimensionUnit::In);
        assert_eq!(
            (img.width_pt_text.as_str(), img.height_pt_text.as_str()),
            ("2 in", "1 in")
        );
        let cmds = img.validate_and_commands(cat).expect("valid in inches");
        assert_eq!(cmds[0].params["widthEmu"], json!(1_828_800));
        assert_eq!(cmds[0].params["heightEmu"], json!(914_400));
        assert_eq!(
            cmds[4].params["hyperlink"],
            json!("https://example.org/banner")
        );

        img.set_unit(ImageDimensionUnit::Cm);
        assert_eq!(
            (img.width_pt_text.as_str(), img.height_pt_text.as_str()),
            ("5.08 cm", "2.54 cm")
        );

        img.set_unit(ImageDimensionUnit::Mm);
        assert_eq!(
            (img.width_pt_text.as_str(), img.height_pt_text.as_str()),
            ("50.8 mm", "25.4 mm")
        );

        img.set_unit(ImageDimensionUnit::Px);
        assert_eq!(
            (img.width_pt_text.as_str(), img.height_pt_text.as_str()),
            ("192 px", "96 px")
        );
    }

    #[test]
    fn image_dialog_units_aspect_lock_and_hlink_click() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let inserted = session
            .execute_command(CommandRequest::new(
                CommandId::new("image.insert").unwrap(),
                json!({
                    "bytesBase64": png_b64,
                    "contentType": "image/png",
                    "widthEmu": 2_540_000,
                    "heightEmu": 1_270_000
                }),
            ))
            .expect("insert image");
        let did = NodeId(inserted.data["drawingId"].as_u64().expect("drawingId"));
        session
            .execute_command(CommandRequest::new(
                CommandId::new("image.metadata").unwrap(),
                json!({
                    "drawingId": did.0,
                    "altText": "Banner alt",
                    "title": "Banner title",
                    "hyperlink": "https://example.org/banner"
                }),
            ))
            .expect("image meta");

        let mut sel = session.selection().clone();
        sel.set_selected_drawing(Some(did));
        session.set_selection(sel).expect("select drawing");

        let mut img = ImageDialogState::from_session(&session);
        assert_eq!(img.width_pt_text, "2.78 in");
        assert_eq!(img.height_pt_text, "1.39 in");
        assert_eq!(img.hyperlink, "https://example.org/banner");
        assert_eq!(img.alt_text, "Banner alt");
        assert_eq!(img.title, "Banner title");

        img.set_unit(ImageDimensionUnit::Pt);
        assert_eq!(img.width_pt_text, "200.16 pt");
        assert_eq!(img.height_pt_text, "100.08 pt");

        // Lock aspect ratio updates paired dimension dynamically.
        assert_eq!(
            img.on_width_text_changed("100 pt".to_owned()).as_deref(),
            Some("50 pt")
        );
        assert_eq!(img.height_pt_text, "50 pt");
        assert_eq!(
            img.on_height_text_changed("75 pt".to_owned()).as_deref(),
            Some("150 pt")
        );
        assert_eq!(img.width_pt_text, "150 pt");

        img.lock_aspect_ratio = false;
        assert_eq!(img.on_width_text_changed("288 pt".to_owned()), None);
        assert_eq!(img.height_pt_text, "75 pt");

        // Unit conversion converts to/from In, Cm, Mm, and Px accurately and keeps command units in EMU.
        assert_image_unit_conversions(&mut img, cat);

        // Unsafe <a:hlinkClick> target in rels is never surfaced into hyperlink input.
        let bytes = session.package().to_bytes().expect("zip bytes");
        let raw_zip = rocx_store::read_zip_bounded(&bytes, &ResourceLimits::DEFAULT).expect("zip");
        let mut patched = Vec::new();
        for entry in raw_zip.entries {
            if entry.raw_zip_name == "word/_rels/document.xml.rels" {
                let s = String::from_utf8(entry.bytes)
                    .unwrap()
                    .replace("https://example.org/banner", "javascript:alert(1)");
                patched.push((entry.raw_zip_name, s.into_bytes()));
            } else {
                patched.push((entry.raw_zip_name, entry.bytes));
            }
        }
        let borrowed: Vec<(String, &[u8])> = patched
            .iter()
            .map(|(k, v)| (k.clone(), v.as_slice()))
            .collect();
        let bad_bytes = rocx_store::write_zip_deterministic(&borrowed).expect("write zip");
        let (bad_pkg, _) =
            OoxmlPackage::from_bytes(&bad_bytes, &ResourceLimits::DEFAULT).expect("reopen pkg");
        let mut bad_sess =
            EditorSession::from_package(bad_pkg, None, SessionConfig::default()).expect("sess");
        let mut bad_sel = bad_sess.selection().clone();
        bad_sel.set_selected_drawing(Some(did));
        bad_sess.set_selection(bad_sel).expect("select bad");
        let safe_img = ImageDialogState::from_session(&bad_sess);
        assert!(safe_img.hyperlink.is_empty());
    }

    #[test]
    fn image_dialog_decorative_flag_roundtrip() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let inserted = session
            .execute_command(CommandRequest::new(
                CommandId::new("image.insert").unwrap(),
                json!({
                    "bytesBase64": png_b64,
                    "contentType": "image/png",
                    "widthEmu": 1_270_000,
                    "heightEmu": 1_270_000
                }),
            ))
            .expect("insert image");
        let did = NodeId(inserted.data["drawingId"].as_u64().expect("drawingId"));
        let mut sel = session.selection().clone();
        sel.set_selected_drawing(Some(did));
        session.set_selection(sel).expect("select drawing");

        let mut img = ImageDialogState::from_session(&session);
        assert!(!img.decorative);
        img.decorative = true;
        img.alt_text = "Kept when disabled".to_owned();
        let cmds = img.validate_and_commands(cat).expect("valid cmds");
        let meta_cmd = cmds
            .iter()
            .find(|c| c.command.as_str() == "image.altText")
            .expect("image.altText command");
        assert_eq!(meta_cmd.params["decorative"], json!(true));

        for req in cmds {
            session.execute_command(req).expect("apply image cmds");
        }
        let reloaded = ImageDialogState::from_session(&session);
        assert!(reloaded.decorative);
        assert_eq!(reloaded.alt_text, "Kept when disabled");

        let mut cleared = reloaded;
        cleared.decorative = false;
        for req in cleared.validate_and_commands(cat).expect("clear cmds") {
            session.execute_command(req).expect("apply cleared cmds");
        }
        assert!(!ImageDialogState::from_session(&session).decorative);
    }

    #[test]
    fn formatting_dialogs_error_validation_edges() {
        let s = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);

        let mut font = FontDialogState::from_session(&s);
        font.size_pt_text = "9999".to_owned();
        assert!(font.validate_and_commands(cat).is_err());
        font.size_pt_text = "12".to_owned();
        font.color_hex = "ZZZ".to_owned();
        assert!(font.validate_and_commands(cat).is_err());

        let mut para = ParagraphDialogState::from_session(&s);
        para.space_before_pt_text = "-5".to_owned();
        assert!(para.validate_and_commands(cat).is_err());

        let mut tabs = TabsDialogState::from_session(&s);
        tabs.position_pt_text = "72 pt".to_owned();
        tabs.set_or_add_stop(cat).expect("add 72");
        tabs.set_or_add_stop(cat).expect("update 72");
        assert_eq!(tabs.stops.len(), 1);
        tabs.position_pt_text = "abc".to_owned();
        assert!(tabs.set_or_add_stop(cat).is_err());
        tabs.remove_selected();
        assert!(tabs.stops.is_empty());
        tabs.position_pt_text = "36 pt".to_owned();
        tabs.set_or_add_stop(cat).unwrap();
        tabs.clear_all();
        assert!(tabs.stops.is_empty());
        assert_eq!(
            tabs.to_command().unwrap().command.as_str(),
            "paragraph.tabs"
        );

        let mut bdr = BordersShadingDialogState::from_session(&s);
        bdr.color_hex = "BAD".to_owned();
        assert!(bdr.validate_and_commands(cat).is_err());

        let mut pg = PageSetupDialogState::from_session(&s);
        pg.select_preset("a4");
        pg.select_orientation("landscape");
        let cmds = pg.validate_and_commands(cat).expect("a4 landscape");
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].command.as_str(), "section.pageSetupExtended");
        pg.width_in_text = "0.1".to_owned();
        assert!(pg.validate_and_commands(cat).is_err());

        let bad_split = SplitCellDialogState {
            rows_text: "0".to_owned(),
            cols_text: "2".to_owned(),
            validation_error: None,
        };
        assert!(bad_split.to_command(cat).is_err());
    }

    #[test]
    fn image_bookmark_watermark_and_insert_dialog_edges() {
        let mut s = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);

        for unit in [
            ImageDimensionUnit::Mm,
            ImageDimensionUnit::Cm,
            ImageDimensionUnit::Pt,
            ImageDimensionUnit::Px,
            ImageDimensionUnit::In,
        ] {
            let round = unit.convert_from_points(unit.to_points(10.0));
            assert!((round - 10.0).abs() < 0.01);
            assert!(unit.min_value() < unit.max_value());
        }

        let mut empty_bm = super::BookmarkDialogState::default();
        assert!(!empty_bm.can_add());
        assert!(empty_bm.delete_command().is_none());
        empty_bm.name = "   ".to_owned();
        assert!(!empty_bm.can_add());
        let mut named_bm = super::BookmarkDialogState::from_session(&s);
        named_bm.name = "bad name!".to_owned();
        assert!(named_bm.can_add());
        assert!(named_bm.validate_name(cat).is_err());
        named_bm.name = "a".repeat(41);
        assert!(named_bm.validate_name(cat).is_err());
        named_bm.name = "Valid_BM".to_owned();
        assert!(named_bm.can_add());
        assert!(named_bm.delete_command().is_some());

        let bad_eq = EquationDialogState {
            source_text: "   ".to_owned(),
            ..EquationDialogState::default()
        };
        assert!(bad_eq.to_command(cat).is_err());

        let mut wm = WatermarkDialogState {
            kind: "none".to_owned(),
            ..WatermarkDialogState::default()
        };
        assert_eq!(wm.to_command(cat).unwrap().params["spec"], "none");
        wm.kind = "text".to_owned();
        wm.text = "   ".to_owned();
        assert!(wm.to_command(cat).is_err());

        let bad_tbl_ins = InsertTableDialogState {
            rows_text: "0".to_owned(),
            cols_text: "2".to_owned(),
            ..InsertTableDialogState::default()
        };
        assert!(bad_tbl_ins.to_command(cat).is_err());

        assert_eq!(
            InsertSpecialDialogsState::validate_hyperlink_url("   ", cat).unwrap(),
            None
        );
        let empty_link = HyperlinkDialogState::from_session(&s);
        assert!(empty_link.to_command(cat).is_err());
        let _ = &mut s;
    }

    #[test]
    fn metric_defaults_and_prefill_include_unit_names() {
        use crate::measurement::{LengthUnit, MeasurementSystem};

        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

        assert_eq!(FontDialogState::default().size_pt_text, "11 pt");
        assert!(
            FontDialogState::from_session(&session)
                .size_pt_text
                .ends_with(" pt")
        );

        let para =
            ParagraphDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
        assert_eq!(para.indent_unit(), LengthUnit::Cm);
        assert_eq!(
            (
                para.left_indent_pt_text.as_str(),
                para.right_indent_pt_text.as_str(),
                para.special_by_pt_text.as_str(),
            ),
            ("0 cm", "0 cm", "1.27 cm")
        );
        assert_eq!(ParagraphDialogState::default().space_after_pt_text, "8 pt");
        assert_eq!(
            (
                para.space_before_pt_text.as_str(),
                para.space_after_pt_text.as_str(),
            ),
            ("0 pt", "0 pt")
        );

        let tabs = TabsDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
        assert_eq!(tabs.position_pt_text, "1.27 cm");

        let mut pg =
            PageSetupDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
        assert_eq!(
            (
                pg.margin_top_in_text.as_str(),
                pg.margin_bottom_in_text.as_str(),
                pg.margin_left_in_text.as_str(),
                pg.margin_right_in_text.as_str(),
            ),
            ("2.54 cm", "2.54 cm", "2.54 cm", "2.54 cm")
        );
        pg.select_preset("a4");
        assert!(pg.width_in_text.ends_with(" cm"));
        assert!(pg.height_in_text.ends_with(" cm"));

        let tbl = TablePropertiesDialogState::from_session_with_system(
            &session,
            MeasurementSystem::Metric,
        );
        assert_eq!(tbl.table_width_pt_text, "16.51 cm");

        let img = ImageDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
        assert_eq!(img.unit, ImageDimensionUnit::Cm);
        assert_eq!(
            (
                img.width_pt_text.as_str(),
                img.height_pt_text.as_str(),
                img.rotation_deg_text.as_str(),
                img.crop_left_pct_text.as_str(),
            ),
            ("5.08 cm", "5.08 cm", "0°", "0%")
        );
    }

    #[test]
    fn imperial_defaults_and_prefill_include_unit_names() {
        use crate::measurement::{LengthUnit, MeasurementSystem};

        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

        let para =
            ParagraphDialogState::from_session_with_system(&session, MeasurementSystem::Imperial);
        assert_eq!(para.indent_unit(), LengthUnit::In);
        assert_eq!(
            (
                para.left_indent_pt_text.as_str(),
                para.right_indent_pt_text.as_str(),
                para.special_by_pt_text.as_str(),
            ),
            ("0 in", "0 in", "0.5 in")
        );

        let tabs = TabsDialogState::from_session_with_system(&session, MeasurementSystem::Imperial);
        assert_eq!(tabs.position_pt_text, "0.5 in");

        let mut pg =
            PageSetupDialogState::from_session_with_system(&session, MeasurementSystem::Imperial);
        assert_eq!(
            (
                pg.margin_top_in_text.as_str(),
                pg.margin_bottom_in_text.as_str(),
                pg.margin_left_in_text.as_str(),
                pg.margin_right_in_text.as_str(),
            ),
            ("1 in", "1 in", "1 in", "1 in")
        );
        pg.select_preset("a4");
        assert!(pg.width_in_text.ends_with(" in"));
        assert!(pg.height_in_text.ends_with(" in"));

        let tbl = TablePropertiesDialogState::from_session_with_system(
            &session,
            MeasurementSystem::Imperial,
        );
        assert_eq!(tbl.table_width_pt_text, "6.5 in");

        let img = ImageDialogState::from_session_with_system(&session, MeasurementSystem::Imperial);
        assert_eq!(img.unit, ImageDimensionUnit::In);
        assert_eq!(
            (img.width_pt_text.as_str(), img.height_pt_text.as_str()),
            ("2 in", "2 in")
        );
    }

    #[test]
    fn dialogs_evaluate_mixed_unit_calculations_and_reject_invalid_expressions() {
        use crate::measurement::MeasurementSystem;

        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);

        let mut font = FontDialogState::from_session(&session);
        font.size_pt_text = "10 pt + 8 px".to_owned();
        let font_cmds = font.validate_and_commands(cat).expect("font calc ok");
        assert_eq!(font_cmds[1].params["sizePt"], json!(16.0));
        for bad in ["10 pt / 0", "5 furlongs", "2 cm * 3 cm"] {
            font.size_pt_text = bad.to_owned();
            assert!(font.validate_and_commands(cat).is_err(), "{bad} must fail");
        }

        let mut para =
            ParagraphDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
        para.space_before_pt_text = "10 mm - 2 pt".to_owned();
        para.space_after_pt_text = "5 * 2 mm + 1pt".to_owned();
        para.left_indent_pt_text = "1 cm + 5 mm".to_owned();
        para.right_indent_pt_text = "1 in / 2 + 0.5 cm".to_owned();
        para.special_indent = SpecialIndentKind::FirstLine;
        para.special_by_pt_text = "1 cm".to_owned();
        para.line_rule = "exact".to_owned();
        para.line_value_text = "12 pt + 4 px".to_owned();
        let para_cmds = para.validate_and_commands(cat).expect("para calc ok");
        let before_pt = para_cmds[1].params["beforePt"].as_f64().expect("beforePt");
        let after_pt = para_cmds[1].params["afterPt"].as_f64().expect("afterPt");
        assert_eq!(para_cmds[1].params["line"], json!(300.0));
        assert!((before_pt - 26.346_456_69).abs() < 1e-4);
        assert!((after_pt - 29.346_456_69).abs() < 1e-4);
        assert_eq!(para_cmds[2].params["leftTwips"], json!(850));
        assert_eq!(para_cmds[2].params["rightTwips"], json!(1003));
        assert_eq!(para_cmds[2].params["firstLineTwips"], json!(567));

        let mut tabs =
            TabsDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
        tabs.position_pt_text = "5 * 2 mm + 1pt".to_owned();
        tabs.set_or_add_stop(cat).expect("tabs calc ok");
        assert_eq!(tabs.stops[0].position_twips, 587);
        assert!(tabs.position_pt_text.ends_with(" cm"));
        tabs.position_pt_text = "30 in".to_owned();
        assert!(tabs.set_or_add_stop(cat).is_err());

        let mut pg =
            PageSetupDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
        pg.width_in_text = "20 cm + 10 mm".to_owned();
        pg.margin_top_in_text = "1 in / 2 + 0.5 cm".to_owned();
        let pg_cmds = pg.validate_and_commands(cat).expect("page calc ok");
        assert_eq!(pg_cmds.len(), 1);
        assert_eq!(pg_cmds[0].params["pageWidthTwips"], json!(11_906));
        assert_eq!(pg_cmds[0].params["marginTopTwips"], json!(1_003));

        let mut tbl = TablePropertiesDialogState::from_session_with_system(
            &session,
            MeasurementSystem::Metric,
        );
        tbl.column_count = 2;
        tbl.initial_column_widths_twips = vec![1000, 1000];
        tbl.table_width_pt_text = "5 * 2 cm".to_owned();
        tbl.column_widths_pt_text = "1 in + 2,54 cm; 10 mm * 2".to_owned();
        let tbl_cmds = tbl.validate_and_commands(cat).expect("table calc ok");
        assert_eq!(tbl_cmds[0].params["widthTwips"], json!(5_669));
        assert_eq!(tbl_cmds[3].command.as_str(), "table.columnWidths");
        assert_eq!(tbl_cmds[3].params["widthsTwips"], json!([2880, 1134]));

        let mut img =
            ImageDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
        img.drawing_id = Some(1);
        img.width_pt_text = "(1 in + 2.54 cm) / 2".to_owned();
        img.height_pt_text = "16 px * 4".to_owned();
        img.rotation_deg_text = "90° / 2".to_owned();
        img.crop_left_pct_text = "10% + 5%".to_owned();
        let img_cmds = img.validate_and_commands(cat).expect("img calc ok");
        assert_eq!(img_cmds[0].params["widthEmu"], json!(914_400));
        assert_eq!(img_cmds[0].params["heightEmu"], json!(609_600));
        assert_eq!(img_cmds[2].params["rotation60k"], json!(2_700_000));
        assert_eq!(img_cmds[3].params["left"], json!(15_000));
    }

    #[test]
    fn paste_special_dialog_builds_expected_paste_mode_commands() {
        use super::{PasteSpecialDialogState, PasteSpecialMode};
        use crate::chrome_router::dialog_for_slot;
        use crate::state::ActiveDialog;

        assert!(std::mem::size_of::<ActiveDialog>() <= 2);
        assert_ne!(ActiveDialog::PasteSpecial, ActiveDialog::OdtSaveLossPrompt);
        assert_eq!(
            dialog_for_slot("edit.pasteSpecial"),
            Some(ActiveDialog::PasteSpecial)
        );

        let mut dlg = PasteSpecialDialogState::default();
        assert_eq!(dlg.mode, PasteSpecialMode::MergeFormatting);

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        for (mode, expected_wire) in [
            (PasteSpecialMode::KeepSource, "keepSource"),
            (PasteSpecialMode::MergeFormatting, "mergeFormatting"),
            (PasteSpecialMode::PlainText, "plainText"),
        ] {
            dlg.mode = mode;
            let mut cmd = dlg.to_command().expect("valid paste special command");
            assert_eq!(cmd.command.as_str(), "edit.paste");
            assert_eq!(cmd.params["mode"], json!(expected_wire));
            assert!(
                !super::super::dialog_title_for_kind(
                    &ActiveDialog::PasteSpecial,
                    catalog(Locale::En)
                )
                .is_empty()
            );

            // Verify the emitted mode executes cleanly in EditorSession.
            cmd.params["plainText"] = json!("Sample");
            let out = session
                .execute_command(cmd)
                .expect("paste command executes");
            assert!(out.changed);
        }
    }

    #[test]
    fn paste_special_dialog_state_from_saved_preselects_last_or_default_and_use_as_default() {
        use super::{PasteSpecialDialogState, PasteSpecialMode};
        use crate::profile::DefaultPasteMode;

        let fresh = PasteSpecialDialogState::from_saved(
            DefaultPasteMode::KeepSourceFormatting,
            None,
            false,
        );
        assert_eq!(fresh.mode, PasteSpecialMode::KeepSource);
        assert!(!fresh.use_as_default);
        assert_eq!(fresh.validation_error, None);

        let from_def = PasteSpecialDialogState::from_default(DefaultPasteMode::KeepTextOnly);
        assert_eq!(from_def.mode, PasteSpecialMode::PlainText);
        assert!(!from_def.use_as_default);

        let last_only = PasteSpecialDialogState::from_saved(
            DefaultPasteMode::KeepSourceFormatting,
            Some(DefaultPasteMode::KeepTextOnly),
            false,
        );
        assert_eq!(last_only.mode, PasteSpecialMode::PlainText);
        assert!(!last_only.use_as_default);

        let custom_default = PasteSpecialDialogState::from_saved(
            DefaultPasteMode::MergeFormatting,
            Some(DefaultPasteMode::MergeFormatting),
            true,
        );
        assert_eq!(custom_default.mode, PasteSpecialMode::MergeFormatting);
        assert!(custom_default.use_as_default);

        let fallback_with_flag =
            PasteSpecialDialogState::from_saved(DefaultPasteMode::MergeFormatting, None, true);
        assert_eq!(fallback_with_flag.mode, PasteSpecialMode::MergeFormatting);
        assert!(fallback_with_flag.use_as_default);
    }

    #[test]
    fn font_and_paragraph_dialog_states_read_and_emit_extended_properties() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);

        let mut font = FontDialogState::from_session(&session);
        assert!(!font.all_caps);
        assert!(!font.small_caps);
        assert!(!font.double_strike);
        assert_eq!(font.letter_spacing_text, "0 pt");
        assert_eq!(font.position_text, "0 pt");

        // Setting both caps and small_caps keeps them mutually exclusive.
        font.all_caps = true;
        font.small_caps = true;
        font.double_strike = true;
        font.letter_spacing_text = "1.5 pt + 0.5 pt".to_owned();
        font.position_text = "-3 pt".to_owned();
        let font_cmds = font.validate_and_commands(cat).expect("valid font cmds");
        assert_font_cmd(&font_cmds, "text.doubleStrike", "value", json!(true));
        assert_font_cmd(&font_cmds, "text.caps", "value", json!(true));
        assert_font_cmd(&font_cmds, "text.smallCaps", "value", json!(false));
        assert_font_cmd(&font_cmds, "text.letterSpacing", "twips", json!(40));
        assert_font_cmd(&font_cmds, "text.position", "twips", json!(-60));

        for req in font_cmds {
            session.execute_command(req).expect("apply font command");
        }
        let reloaded_font = FontDialogState::from_session(&session);
        assert!(reloaded_font.all_caps);
        assert!(!reloaded_font.small_caps);
        assert!(reloaded_font.double_strike);
        assert_eq!(reloaded_font.letter_spacing_text, "2 pt");
        assert_eq!(reloaded_font.position_text, "-3 pt");

        let mut bad_font = font.clone();
        bad_font.letter_spacing_text = "2000 pt".to_owned();
        assert!(bad_font.validate_and_commands(cat).is_err());
        let mut bad_pos = font;
        bad_pos.position_text = "-2000 pt".to_owned();
        assert!(bad_pos.validate_and_commands(cat).is_err());

        verify_paragraph_pagination_dialog_state(&mut session, cat);
    }

    fn assert_font_cmd(
        cmds: &[rocx_commands::CommandRequest],
        name: &str,
        key: &str,
        expected: serde_json::Value,
    ) {
        assert!(
            cmds.iter()
                .any(|c| c.command.as_str() == name && c.params[key] == expected),
            "missing `{name}` with `{key}={expected}`"
        );
    }

    fn verify_paragraph_pagination_dialog_state(
        session: &mut EditorSession,
        cat: &rocx_i18n::Catalog,
    ) {
        let mut para = ParagraphDialogState::from_session(session);
        assert!(para.widow_control);
        assert!(!para.keep_next);
        assert!(!para.keep_lines);
        assert!(!para.page_break_before);

        para.widow_control = false;
        para.keep_next = true;
        para.keep_lines = true;
        para.page_break_before = true;
        let para_cmds = para.validate_and_commands(cat).expect("valid para cmds");
        assert!(para_cmds.iter().any(|c| {
            c.command.as_str() == "paragraph.pagination"
                && c.params["widowControl"] == json!(false)
                && c.params["keepNext"] == json!(true)
                && c.params["keepLines"] == json!(true)
                && c.params["pageBreakBefore"] == json!(true)
        }));
        for req in para_cmds {
            session.execute_command(req).expect("apply para command");
        }
        let reloaded_para = ParagraphDialogState::from_session(session);
        assert!(!reloaded_para.widow_control);
        assert!(reloaded_para.keep_next);
        assert!(reloaded_para.keep_lines);
        assert!(reloaded_para.page_break_before);
    }

    #[test]
    fn font_dialog_units_blur_and_fourteen_locale_labels_resolve() {
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);
        let mut unit_font = FontDialogState::from_session(&session);
        unit_font.letter_spacing_text = "1 mm".to_owned();
        unit_font.position_text = "0.5 cm".to_owned();
        let unit_cmds = unit_font
            .validate_and_commands(cat)
            .expect("metric unit cmds");
        assert_font_cmd(&unit_cmds, "text.letterSpacing", "twips", json!(57));
        assert_font_cmd(&unit_cmds, "text.position", "twips", json!(283));

        let mut host = super::super::DialogHost::default();
        host.font.letter_spacing_text = "1.5 + 0.5".to_owned();
        host.font.position_text = "-2.5 pt".to_owned();
        assert_eq!(
            super::super::normalize_host_field_on_blur(&mut host, "font.letter_spacing")
                .map(|(v, _)| v),
            Some("2 pt".to_owned())
        );
        assert_eq!(
            super::super::normalize_host_field_on_blur(&mut host, "font.position").map(|(v, _)| v),
            Some("-2.5 pt".to_owned())
        );

        for locale in Locale::ALL {
            let loc_cat = catalog(locale);
            for key in [
                "dialogs.font.allCaps",
                "dialogs.font.smallCaps",
                "dialogs.font.doubleStrike",
                "dialogs.font.letterSpacing",
                "dialogs.font.position",
                "dialogs.paragraph.pagination",
                "dialogs.paragraph.widowControl",
                "dialogs.paragraph.keepNext",
                "dialogs.paragraph.keepLines",
                "dialogs.paragraph.pageBreakBefore",
            ] {
                let translated = loc_cat.translate(key);
                assert!(
                    !translated.is_empty() && !translated.starts_with("??"),
                    "missing translation for `{key}` in {locale:?}"
                );
            }
        }
    }

    fn assert_extended_page_setup_dialog_state(
        session: &mut EditorSession,
        cat: &rocx_i18n::Catalog,
    ) {
        let mut ps = PageSetupDialogState::from_session(session);
        ps.mirror_margins = true;
        ps.gutter_text = "36 pt".to_owned();
        ps.rtl_gutter = true;
        ps.vertical_align = "center".to_owned();
        ps.columns_count_text = "3".to_owned();
        ps.columns_space_text = "18 pt".to_owned();
        ps.columns_separator = true;
        let ps_cmds = ps.validate_and_commands(cat).expect("valid page setup");
        assert_eq!(ps_cmds.len(), 1);
        assert_eq!(ps_cmds[0].command.as_str(), "section.pageSetupExtended");
        assert_eq!(ps_cmds[0].params["mirrorMargins"], json!(true));
        assert_eq!(ps_cmds[0].params["gutterTwips"], json!(720));
        assert_eq!(ps_cmds[0].params["rtlGutter"], json!(true));
        assert_eq!(ps_cmds[0].params["verticalAlign"], json!("center"));
        assert_eq!(ps_cmds[0].params["columns"]["count"], json!(3));
        assert_eq!(ps_cmds[0].params["columns"]["spaceTwips"], json!(360));
        assert_eq!(ps_cmds[0].params["columns"]["separator"], json!(true));
        for req in ps_cmds {
            session.execute_command(req).expect("apply page setup");
        }
        let mut bad_cols = ps.clone();
        bad_cols.columns_count_text = "46".to_owned();
        assert!(bad_cols.validate_and_commands(cat).is_err());
        let mut bad_gutter = ps;
        bad_gutter.gutter_text = "-10 pt".to_owned();
        assert!(bad_gutter.validate_and_commands(cat).is_err());

        let reloaded = PageSetupDialogState::from_session(session);
        assert!(reloaded.mirror_margins);
        assert!(reloaded.rtl_gutter);
        assert_eq!(reloaded.vertical_align, "center");
        assert_eq!(reloaded.columns_count_text, "3");
        assert!(reloaded.columns_separator);
        assert_page_setup_gutter_margin_swaps(session, cat);
    }

    fn apply_page_setup_margins_and_gutter(
        session: &mut EditorSession,
        cat: &rocx_i18n::Catalog,
        gutter: &str,
        left: &str,
        right: &str,
    ) -> PageSetupDialogState {
        let mut ps = PageSetupDialogState::from_session(session);
        ps.gutter_text = gutter.to_owned();
        ps.margin_left_in_text = left.to_owned();
        ps.margin_right_in_text = right.to_owned();
        for req in ps.validate_and_commands(cat).expect("valid page setup") {
            session.execute_command(req).expect("apply page setup");
        }
        PageSetupDialogState::from_session(session)
    }

    fn assert_page_setup_gutter_margin_swaps(
        session: &mut EditorSession,
        cat: &rocx_i18n::Catalog,
    ) {
        let _ = apply_page_setup_margins_and_gutter(session, cat, "360 pt", "1 in", "1 in");

        // Simultaneous gutter decrease (5 in -> 0 in) + margin widen (1 in -> 3.4 in).
        let after_swap =
            apply_page_setup_margins_and_gutter(session, cat, "0 pt", "3.4 in", "3.4 in");
        assert_eq!(after_swap.gutter_text, "0 in");
        assert_eq!(after_swap.margin_left_in_text, "3.4 in");
        assert_eq!(after_swap.margin_right_in_text, "3.4 in");

        // Reverse simultaneous swap: gutter increase (0 in -> 5 in) + margin narrow (3.4 in -> 1 in).
        let after_reverse =
            apply_page_setup_margins_and_gutter(session, cat, "360 pt", "1 in", "1 in");
        assert_eq!(after_reverse.gutter_text, "5 in");
        assert_eq!(after_reverse.margin_left_in_text, "1 in");
        assert_eq!(after_reverse.margin_right_in_text, "1 in");
    }

    fn assert_page_borders_dialog_state(session: &mut EditorSession, cat: &rocx_i18n::Catalog) {
        let mut pb = PageBordersDialogState::from_session(session);
        pb.apply_preset("box");
        pb.border_style = "double".to_owned();
        pb.width_eighths_pt = 12;
        pb.space_pt_text = "24 pt".to_owned();
        pb.color_hex = "#336699".to_owned();
        pb.offset_from = "page".to_owned();
        pb.display = "firstPage".to_owned();
        let pb_cmds = pb.validate_and_commands(cat).expect("valid page borders");
        assert_eq!(pb_cmds.len(), 1);
        assert_eq!(pb_cmds[0].command.as_str(), "section.pageBorders");
        assert_eq!(pb_cmds[0].params["display"], json!("firstPage"));
        for req in pb_cmds {
            session.execute_command(req).expect("apply page borders");
        }
        let reloaded = PageBordersDialogState::from_session(session);
        assert!(reloaded.top && reloaded.bottom && reloaded.left && reloaded.right);
        assert_eq!(reloaded.border_style, "double");
        assert_eq!(reloaded.color_hex, "336699");
        assert_eq!(reloaded.display, "firstPage");

        pb.color_hex = "nothex".to_owned();
        assert!(pb.validate_and_commands(cat).is_err());

        // `w:val="nil"` must load as inactive edge just like `w:val="none"`.
        let doc_xml = format!(
            r#"<w:document xmlns:w="{}"><w:body><w:p><w:r><w:t>X</w:t></w:r></w:p><w:sectPr><w:pgBorders><w:top w:val="nil"/><w:left w:val="none"/><w:bottom w:val="single" w:sz="8" w:space="12" w:color="112233"/></w:pgBorders></w:sectPr></w:body></w:document>"#,
            rocx_store::WML_NS,
        );
        let base_bytes = OoxmlPackage::new_blank().to_bytes().unwrap();
        let raw_zip =
            rocx_store::read_zip_bounded(&base_bytes, &rocx_contracts::ResourceLimits::DEFAULT)
                .unwrap();
        let patched: Vec<(String, Vec<u8>)> = raw_zip
            .entries
            .into_iter()
            .map(|e| {
                if e.raw_zip_name == "word/document.xml" {
                    (e.raw_zip_name, doc_xml.as_bytes().to_vec())
                } else {
                    (e.raw_zip_name, e.bytes)
                }
            })
            .collect();
        let borrowed: Vec<(String, &[u8])> = patched
            .iter()
            .map(|(k, v)| (k.clone(), v.as_slice()))
            .collect();
        let nil_bytes = rocx_store::write_zip_deterministic(&borrowed).unwrap();
        let (nil_pkg, _) =
            OoxmlPackage::from_bytes(&nil_bytes, &rocx_contracts::ResourceLimits::DEFAULT).unwrap();
        let nil_session =
            EditorSession::from_package(nil_pkg, None, SessionConfig::default()).unwrap();
        let nil_loaded = PageBordersDialogState::from_session(&nil_session);
        assert!(!nil_loaded.top, "w:val=\"nil\" must load with top = false");
        assert!(
            !nil_loaded.left,
            "w:val=\"none\" must load with left = false"
        );
        assert!(
            nil_loaded.bottom,
            "w:val=\"single\" must load with bottom = true"
        );
        assert_eq!(nil_loaded.border_style, "single");
    }

    #[test]
    fn page_setup_borders_and_picture_watermark_dialog_states() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);
        assert_eq!(
            crate::chrome_router::dialog_for_slot("design.pageBorders"),
            Some(crate::state::ActiveDialog::PageBorders)
        );
        assert_extended_page_setup_dialog_state(&mut session, cat);
        assert_page_borders_dialog_state(&mut session, cat);

        let wm = WatermarkDialogState {
            kind: "picture".to_owned(),
            picture_path: "/tmp/logo.png".to_owned(),
            picture_scale_pct: "150%".to_owned(),
            picture_washout: false,
            ..WatermarkDialogState::default()
        };
        let wm_cmd = wm.to_command(cat).expect("valid picture watermark cmd");
        assert_eq!(wm_cmd.command.as_str(), "insert.watermark");
        assert_eq!(wm_cmd.params["spec"], json!("picture"));
        assert_eq!(wm_cmd.params["path"], json!("/tmp/logo.png"));
        assert_eq!(wm_cmd.params["washout"], json!(false));
        assert_eq!(wm_cmd.params["scalePct"], json!(150));

        let bad_wm = WatermarkDialogState {
            kind: "picture".to_owned(),
            picture_path: String::new(),
            ..WatermarkDialogState::default()
        };
        assert!(bad_wm.to_command(cat).is_err());
    }

    #[test]
    fn font_advanced_typography_commands_and_dialog_roundtrip() {
        use rocx_contracts::{
            FontVariationCoord, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing,
        };

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Advanced" }),
            ))
            .unwrap();
        let pid = session.store().body().index().paragraphs()[0];
        session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.setSelection").unwrap(),
                json!({ "nodeId": pid.0, "anchorOffset": 0, "focusOffset": 8 }),
            ))
            .unwrap();

        let mut st = FontDialogState::from_session(&session);
        st.active_tab = super::FontDialogTab::AdvancedTypography;
        st.char_scale_pct_text = "135%".to_owned();
        st.kerning_min_pt_text = "14 pt".to_owned();
        st.ligatures = Some(OpenTypeLigatures::All);
        st.num_form = OpenTypeNumForm::OldStyle;
        st.num_spacing = OpenTypeNumSpacing::Tabular;
        st.contextual_alternates = Some(true);
        st.stylistic_sets = (1 << 0) | (1 << 4);
        st.variation_values = vec![FontVariationCoord::new(*b"wght", 700.0).unwrap()];

        let cmds = st.validate_and_commands(cat).expect("valid font commands");
        for req in cmds {
            session.execute_command(req).expect("apply font command");
        }

        let reloaded = FontDialogState::from_session(&session);
        assert_eq!(reloaded.char_scale_pct_text, "135%");
        assert_eq!(reloaded.kerning_min_pt_text, "14 pt");
        assert_eq!(reloaded.ligatures, Some(OpenTypeLigatures::All));
        assert_eq!(reloaded.num_form, OpenTypeNumForm::OldStyle);
        assert_eq!(reloaded.num_spacing, OpenTypeNumSpacing::Tabular);
        assert_eq!(reloaded.contextual_alternates, Some(true));
        assert_eq!(reloaded.stylistic_sets, (1 << 0) | (1 << 4));
        assert_eq!(
            reloaded.variation_values,
            vec![FontVariationCoord::new(*b"wght", 700.0).unwrap()]
        );

        // Verify tri-state contextual_alternates transitions: Some(true) -> Some(false) -> None -> Some(true).
        for state_val in [Some(false), None, Some(true)] {
            let mut st_tri = FontDialogState::from_session(&session);
            st_tri.contextual_alternates = state_val;
            let tri_cmds = st_tri.validate_and_commands(cat).expect("tri-state cmds");
            let ot_cmd = tri_cmds
                .iter()
                .find(|c| c.command.as_str() == "text.openType")
                .expect("text.openType emitted on contextual_alternates transition");
            match state_val {
                Some(val) => assert_eq!(ot_cmd.params["contextualAlternates"], json!(val)),
                None => assert!(ot_cmd.params["contextualAlternates"].is_null()),
            }
            for req in tri_cmds {
                session
                    .execute_command(req)
                    .expect("apply tri-state command");
            }
            assert_eq!(
                FontDialogState::from_session(&session).contextual_alternates,
                state_val
            );
        }

        let mut bad_scale = st.clone();
        bad_scale.char_scale_pct_text = "750%".to_owned();
        assert!(bad_scale.validate_and_commands(cat).is_err());

        let mut bad_kern = st.clone();
        bad_kern.kerning_min_pt_text = "2000 pt".to_owned();
        assert!(bad_kern.validate_and_commands(cat).is_err());

        let mut cap_check = st;
        cap_check.family = "Carlito".to_owned();
        cap_check.refresh_capabilities(&mut session);
        assert!(
            cap_check
                .capabilities
                .as_ref()
                .is_some_and(|c| c.open_type_features.iter().any(|f| &f.tag == b"liga"))
        );

        // Collapsed caret shows pending OpenType & axis overrides live in caret formatting.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.setSelection").unwrap(),
                json!({ "nodeId": pid.0, "anchorOffset": 8, "focusOffset": 8 }),
            ))
            .unwrap();
        let mut collapsed_st = FontDialogState::from_session(&session);
        collapsed_st.ligatures = Some(OpenTypeLigatures::Historical);
        collapsed_st.variation_values = vec![FontVariationCoord::new(*b"wght", 525.0).unwrap()];
        for req in collapsed_st
            .validate_and_commands(cat)
            .expect("collapsed cmds")
        {
            session.execute_command(req).expect("apply collapsed");
        }
        let reloaded_collapsed = FontDialogState::from_session(&session);
        assert_eq!(
            reloaded_collapsed.ligatures,
            Some(OpenTypeLigatures::Historical)
        );
        assert_eq!(
            reloaded_collapsed.variation_values,
            vec![FontVariationCoord::new(*b"wght", 525.0).unwrap()]
        );
    }

    #[test]
    fn collapsed_pending_opentype_preserves_style_inherited_features() {
        use crate::ui::status_bar::resolve_caret_formatting;
        use rocx_commands::SessionConfig;
        use rocx_contracts::{OpenTypeLigatures, OpenTypeNumSpacing, ResourceLimits};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_STYLES, OoxmlPackage, W14_NS, WML_NS,
            WarningCollector, build_ooxml_part, ensure_part, read_xml_bounded, styles_part_id,
        };

        let mut pkg = OoxmlPackage::new_blank();
        let mut w = WarningCollector::new(32);
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}">
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:name w:val="Normal"/>
    <w:rPr><w14:ligatures w14:val="standard"/></w:rPr>
  </w:style>
</w:styles>"#
        );
        let styles_tree =
            read_xml_bounded(styles_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("styles xml");
        let styles_id = styles_part_id(&pkg).expect("styles part id");
        let styles_part = build_ooxml_part(styles_id, CONTENT_TYPE_STYLES, &styles_tree, &mut w)
            .expect("styles part");
        ensure_part(&mut pkg, styles_part).expect("ensure styles part");

        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Sample</w:t></w:r></w:p></w:body></w:document>"#
        );
        let doc_tree =
            read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("doc xml");
        let main_id = pkg.main_part_id().clone();
        let main_part = build_ooxml_part(main_id, CONTENT_TYPE_DOCUMENT_MAIN, &doc_tree, &mut w)
            .expect("main part");
        ensure_part(&mut pkg, main_part).expect("ensure main part");

        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let pid = session.store().body().index().paragraphs()[0];
        session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.setSelection").unwrap(),
                json!({ "nodeId": pid.0, "anchorOffset": 3, "focusOffset": 3 }),
            ))
            .expect("collapsed caret");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.openType").unwrap(),
                json!({ "numSpacing": "tabular" }),
            ))
            .expect("set pending numSpacing");

        let caret_fmt = resolve_caret_formatting(&session);
        let caret_ot = caret_fmt.run_style.opentype();
        assert_eq!(caret_ot.ligatures, Some(OpenTypeLigatures::Standard));
        assert_eq!(caret_ot.num_spacing, OpenTypeNumSpacing::Tabular);

        let dialog_state = FontDialogState::from_session(&session);
        assert_eq!(dialog_state.ligatures, Some(OpenTypeLigatures::Standard));
        assert_eq!(dialog_state.num_spacing, OpenTypeNumSpacing::Tabular);

        // Typing at that collapsed caret commits the pending override while retaining style ligatures.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "X" }),
            ))
            .expect("insert text");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.setSelection").unwrap(),
                json!({ "nodeId": pid.0, "anchorOffset": 4, "focusOffset": 3 }),
            ))
            .expect("select typed run");
        let after_typing = FontDialogState::from_session(&session);
        assert_eq!(after_typing.ligatures, Some(OpenTypeLigatures::Standard));
        assert_eq!(after_typing.num_spacing, OpenTypeNumSpacing::Tabular);
    }

    #[test]
    fn drop_cap_command_and_dialog_validate_and_dispatch() {
        use crate::chrome_router::dialog_for_slot;
        use crate::state::ActiveDialog;
        use crate::ui::slot_widgets::slot_icon;
        use gpui_kit::assets::IconName;
        use rocx_contracts::DropCapMode;

        assert_eq!(
            dialog_for_slot("insert.dropCap"),
            Some(ActiveDialog::DropCap)
        );
        assert_ne!(slot_icon("insert.dropCap"), IconName::SlidersHorizontal);

        let cat = catalog(Locale::En);
        let st = DropCapDialogState {
            mode: DropCapMode::Dropped,
            font_family: "Georgia".to_owned(),
            lines_text: "3".to_owned(),
            char_count_text: "2".to_owned(),
            distance_pt_text: "7.2 pt".to_owned(),
            validation_error: None,
        };
        let cmd = st.to_command(cat).expect("valid DropCap command");
        assert_eq!(cmd.command.as_str(), "paragraph.dropCap");
        assert_eq!(cmd.params["mode"], json!("dropped"));
        assert_eq!(cmd.params["lines"], json!(3));
        assert_eq!(cmd.params["charCount"], json!(2));
        assert_eq!(cmd.params["fontFamily"], json!("Georgia"));
        assert!((cmd.params["distancePt"].as_f64().unwrap() - 7.2).abs() < 1e-6);

        let none_st = DropCapDialogState {
            mode: DropCapMode::None,
            ..DropCapDialogState::default()
        };
        let none_cmd = none_st.to_command(cat).expect("valid None command");
        assert_eq!(none_cmd.params["mode"], json!("none"));

        let bad_lines = DropCapDialogState {
            mode: DropCapMode::Dropped,
            lines_text: "11".to_owned(),
            ..DropCapDialogState::default()
        };
        assert!(bad_lines.to_command(cat).is_err());

        let bad_chars = DropCapDialogState {
            mode: DropCapMode::InMargin,
            char_count_text: "0".to_owned(),
            ..DropCapDialogState::default()
        };
        assert!(bad_chars.to_command(cat).is_err());

        let bad_dist = DropCapDialogState {
            mode: DropCapMode::Dropped,
            distance_pt_text: "100 pt".to_owned(),
            ..DropCapDialogState::default()
        };
        assert!(bad_dist.to_command(cat).is_err());

        // Populate state back from a session whose active paragraph or preceding frame has a drop cap.
        let mut session =
            rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default())
                .expect("blank session");
        session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.insertText").unwrap(),
                serde_json::json!({ "text": "Drop cap body" }),
            ))
            .expect("insert text");
        session
            .execute_command(cmd)
            .expect("apply drop cap via dialog cmd");
        let hydrated = DropCapDialogState::from_session(&session);
        assert_eq!(hydrated.mode, DropCapMode::Dropped);
        assert_eq!(hydrated.lines_text, "3");
        assert_eq!(hydrated.char_count_text, "2");
        assert_eq!(hydrated.font_family, "Georgia");
    }

    #[test]
    fn drop_cap_dialog_hydrates_across_range_and_proof_markers_but_not_across_table() {
        use rocx_contracts::{DropCapMode, ResourceLimits};
        use rocx_layout::CaretPosition;
        use rocx_store::{OoxmlPackage, StoryScope, WML_NS, write_zip_deterministic};

        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p>
      <w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:hSpace="144" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr>
      <w:r><w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia" w:cs="Georgia"/></w:rPr><w:t>L</w:t></w:r>
    </w:p>
    <w:bookmarkStart w:id="0" w:name="_GoBack"/>
    <w:bookmarkEnd w:id="0"/>
    <w:proofErr w:type="spellStart"/>
    <w:commentRangeStart w:id="1"/>
    <w:p><w:r><w:t>orem ipsum</w:t></w:r></w:p>
    <w:commentRangeEnd w:id="1"/>
    <w:proofErr w:type="spellEnd"/>
    <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl>
    <w:p><w:r><w:t>After table</w:t></w:r></w:p>
  </w:body>
</w:document>"#
        );
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let part_id = session.package().main_part_id().clone();
        let paras = session.store().body().index().paragraphs().to_vec();
        let body_para = paras[1];
        let after_tbl_para = paras[3];

        session
            .set_selection(rocx_commands::DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: body_para,
                    utf16_offset: 0,
                },
            ))
            .expect("select body para");
        let hydrated = DropCapDialogState::from_session(&session);
        assert_eq!(hydrated.mode, DropCapMode::Dropped);
        assert_eq!(hydrated.lines_text, "3");
        assert_eq!(hydrated.font_family, "Georgia");

        session
            .set_selection(rocx_commands::DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: after_tbl_para,
                    utf16_offset: 0,
                },
            ))
            .expect("select after table");
        let after_tbl = DropCapDialogState::from_session(&session);
        assert_eq!(after_tbl.mode, DropCapMode::None);
    }

    #[test]
    fn line_numbers_dialog_validates_bounds_and_preview() {
        use crate::chrome_router::dialog_for_slot;
        use crate::state::ActiveDialog;
        use crate::ui::dialogs::steppers_previews::build_line_numbers_preview_spec;
        use crate::ui::slot_widgets::slot_icon;
        use gpui_kit::assets::IconName;
        use rocx_contracts::LineNumberRestart;

        assert_eq!(
            dialog_for_slot("layout.lineNumbers"),
            Some(ActiveDialog::LineNumbers)
        );
        assert_eq!(slot_icon("layout.lineNumbers"), IconName::ListOrdered);

        let cat = catalog(Locale::En);
        let st = LineNumbersDialogState {
            enabled: true,
            restart: LineNumberRestart::NewSection,
            start_at_text: "10".to_owned(),
            count_by_text: "2".to_owned(),
            from_text_pt_text: "24 pt".to_owned(),
            suppress_paragraph: true,
            initial_suppress_paragraph: false,
            validation_error: None,
        };

        let prev = build_line_numbers_preview_spec(&st);
        assert!(prev.enabled);
        assert_eq!(prev.start_at, 10);
        assert_eq!(prev.count_by, 2);
        assert!(prev.suppress_paragraph);
        assert_eq!(prev.lines, vec![None, None, Some(10), None, Some(12)]);

        let unsuppressed_prev = build_line_numbers_preview_spec(&LineNumbersDialogState {
            suppress_paragraph: false,
            ..st.clone()
        });
        assert_eq!(
            unsuppressed_prev.lines,
            vec![Some(10), None, Some(12), None, Some(14)]
        );

        for bad in [
            LineNumbersDialogState {
                start_at_text: "0".to_owned(),
                ..st.clone()
            },
            LineNumbersDialogState {
                start_at_text: "32768".to_owned(),
                ..st.clone()
            },
            LineNumbersDialogState {
                count_by_text: "0".to_owned(),
                ..st.clone()
            },
            LineNumbersDialogState {
                count_by_text: "101".to_owned(),
                ..st.clone()
            },
            LineNumbersDialogState {
                from_text_pt_text: "-1 pt".to_owned(),
                ..st.clone()
            },
            LineNumbersDialogState {
                from_text_pt_text: "721 pt".to_owned(),
                ..st
            },
        ] {
            assert!(
                bad.validate_and_commands(cat).is_err(),
                "expected invalid LineNumbers state to fail: {bad:?}"
            );
        }
    }

    #[test]
    fn line_numbers_dialog_hydrates_and_emits_commands() {
        use rocx_contracts::LineNumberRestart;

        let cat = catalog(Locale::En);
        let st = LineNumbersDialogState {
            enabled: true,
            restart: LineNumberRestart::NewSection,
            start_at_text: "10".to_owned(),
            count_by_text: "2".to_owned(),
            from_text_pt_text: "24 pt".to_owned(),
            suppress_paragraph: true,
            initial_suppress_paragraph: false,
            validation_error: None,
        };
        let cmds = st
            .validate_and_commands(cat)
            .expect("valid LineNumbers commands");
        assert_eq!(cmds.len(), 2);
        assert_eq!(cmds[0].command.as_str(), "layout.lineNumbers");
        assert_eq!(cmds[0].params["mode"], json!("restartSection"));
        assert_eq!(cmds[0].params["start"], json!(10));
        assert_eq!(cmds[0].params["countBy"], json!(2));
        assert_eq!(cmds[0].params["distanceTwips"], json!(480));
        assert_eq!(cmds[1].command.as_str(), "paragraph.suppressLineNumbers");
        assert_eq!(cmds[1].params["suppress"], json!(true));

        let mut session =
            rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default())
                .expect("blank session");
        for cmd in cmds {
            session.execute_command(cmd).expect("execute dialog cmd");
        }
        let mut hydrated = LineNumbersDialogState::from_session(&session);
        assert!(hydrated.enabled);
        assert_eq!(hydrated.restart, LineNumberRestart::NewSection);
        assert_eq!(hydrated.start_at_text, "10");
        assert_eq!(hydrated.count_by_text, "2");
        assert_eq!(hydrated.from_text_pt_text, "24 pt");
        assert!(hydrated.suppress_paragraph);

        hydrated.enabled = false;
        hydrated.suppress_paragraph = false;
        let off_cmds = hydrated
            .validate_and_commands(cat)
            .expect("disable line numbers");
        assert_eq!(off_cmds[0].params["mode"], json!("none"));
        assert_eq!(off_cmds[1].params["suppress"], json!(false));
    }

    #[test]
    fn table_formula_dialog_smart_default_chips_formats_and_live_preview() {
        use super::TableFormulaDialogState;
        use rocx_contracts::CommandId;
        use rocx_layout::CaretPosition;
        use rocx_store::{
            NodeKind, StoryScope, TransactionOptions, TreeDocOp, ops::find_element_in_part,
        };

        let mut session =
            rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default())
                .expect("blank session");
        let tbl_res = session
            .execute_command(rocx_commands::CommandRequest::new(
                CommandId::new("table.insert").unwrap(),
                json!({ "rows": 2, "cols": 2 }),
            ))
            .expect("insert table");
        let cell_ids: Vec<rocx_contracts::NodeId> = tbl_res.data["cellIds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| rocx_contracts::NodeId(v.as_u64().unwrap()))
            .collect();
        let part_id = session.package().main_part_id().clone();
        let find_p = |cid: rocx_contracts::NodeId| {
            find_element_in_part(session.package().main_part(), cid)
                .unwrap()
                .children
                .iter()
                .find_map(|c| {
                    c.as_element()
                        .filter(|e| e.kind == NodeKind::Paragraph)
                        .map(|e| e.id)
                })
                .unwrap()
        };
        let p00 = find_p(cell_ids[0]);
        let p01 = find_p(cell_ids[1]);
        let p10 = find_p(cell_ids[2]);
        let p11 = find_p(cell_ids[3]);

        // Only (0, 0) has numeric text "10", (0, 1) is blank -> (1, 0) gets =SUM(ABOVE), (1, 1) gets =SUM(LEFT).
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: p00,
                        offset: 0,
                        text: "10".to_owned(),
                    },
                    TreeDocOp::InsertText {
                        paragraph_id: p10,
                        offset: 0,
                        text: "20".to_owned(),
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();

        session
            .set_selection(rocx_commands::DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p01,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        let st_top_right = TableFormulaDialogState::from_session(&session);
        assert_eq!(st_top_right.formula_text, "=SUM(LEFT)");
        assert_eq!(st_top_right.preview_result, "10");

        session
            .set_selection(rocx_commands::DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: p11,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        let mut st = TableFormulaDialogState::from_session(&session);
        assert_eq!(st.formula_text, "=SUM(LEFT)");
        assert_eq!(st.preview_result, "20");

        st.number_format = "$#,##0.00".to_owned();
        st.refresh_preview(&session);
        assert_eq!(st.preview_result, "$20.00");

        let next = st.apply_function_chip("AVERAGE", &session);
        assert_eq!(next, "=AVERAGE(LEFT)");
        assert_eq!(st.preview_result, "$20.00");

        let _ = st.apply_function_chip("ROUND", &session);
        assert_eq!(st.formula_text, "=ROUND(SUM(LEFT), 2)");

        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let cmd = st.to_command(cat).expect("valid formula cmd");
        assert_eq!(cmd.command.as_str(), "table.formula");
        session.execute_command(cmd).expect("exec formula");

        // Reopening hydrates existing formula and format, and flags self-reference preview error.
        let mut hydrated = TableFormulaDialogState::from_session(&session);
        assert_eq!(hydrated.formula_text, "=ROUND(SUM(LEFT), 2)");
        assert_eq!(hydrated.number_format, "$#,##0.00");
        hydrated.formula_text = "=B2".to_owned();
        hydrated.refresh_preview(&session);
        assert!(hydrated.preview_is_error);
        assert_eq!(hydrated.preview_result, "!Circular Ref");

        hydrated.formula_text = "=BADFUNC(1)".to_owned();
        assert!(hydrated.to_command(cat).is_err());
    }

    fn verify_locale_table_formula_preset_catalog() {
        use super::{dropdown_presets_with_custom, locale_table_formula_formats};

        let en_us = locale_table_formula_formats("en-US");
        assert_eq!(en_us[0], ("General".to_owned(), "General".to_owned()));
        assert!(en_us.iter().any(|(v, _)| v == "#,##0.00"));
        assert!(en_us.iter().any(|(v, _)| v == "$#,##0.00"));
        assert!(en_us.iter().any(|(v, _)| v == "0%"));

        let en_gb = locale_table_formula_formats("en-GB");
        assert_eq!(en_gb[0].0, "General");
        assert!(en_gb.iter().any(|(v, _)| v == "£#,##0.00"));

        let de = locale_table_formula_formats("de-DE");
        assert_eq!(de[0], ("General".to_owned(), "Standard".to_owned()));
        assert!(de.iter().any(|(v, _)| v == "#.##0,00"));
        assert!(de.iter().any(|(v, _)| v == "#.##0,00 €"));

        let fr = locale_table_formula_formats("fr-FR");
        assert_eq!(fr[0], ("General".to_owned(), "Général".to_owned()));
        assert!(fr.iter().any(|(v, _)| v == "# ##0,00"));
        assert!(fr.iter().any(|(v, _)| v == "# ##0,00 €"));

        for (tag, expected_currency) in [
            ("es-ES", "#.##0,00 €"),
            ("pl-PL", "# ##0,00 zł"),
            ("pt-BR", "R$ #.##0,00"),
            ("ru-RU", "# ##0,00 ₽"),
            ("tr-TR", "₺#.##0,00"),
            ("id-ID", "Rp#.##0,00"),
            ("ja-JP", "¥#,##0"),
            ("ko-KR", "₩#,##0"),
            ("zh-CN", "¥#,##0.00"),
            ("ar-SA", "#,##0.00 ر.س"),
            ("he-IL", "₪#,##0.00"),
            ("hi-IN", "₹#,##0.00"),
        ] {
            let presets = locale_table_formula_formats(tag);
            assert_eq!(presets[0].0, "General", "tag={tag}");
            assert!(
                presets.iter().any(|(v, _)| v == expected_currency),
                "tag={tag} missing `{expected_currency}` in {presets:?}"
            );
            assert!(presets.iter().any(|(v, _)| v == "0%"), "tag={tag}");
        }

        // Unknown language falls back cleanly to English presets.
        assert_eq!(locale_table_formula_formats("xx-ZZ"), en_us);

        // Dropdown preset helper selects exact preset or appends "Custom" when non-preset.
        let (labels_match, idx_match) =
            dropdown_presets_with_custom(&de, &"#.##0,00 €".to_owned(), "Custom");
        assert_eq!(labels_match.len(), de.len());
        assert_eq!(de[idx_match].0, "#.##0,00 €");

        let (labels_custom, idx_custom) =
            dropdown_presets_with_custom(&de, &"0,000".to_owned(), "Custom");
        assert_eq!(labels_custom.len(), de.len() + 1);
        assert_eq!(idx_custom, de.len());
        assert_eq!(labels_custom[idx_custom], "Custom");
    }

    #[test]
    fn locale_table_formula_formats_adapts_to_language_and_allows_custom_format() {
        use super::TableFormulaDialogState;
        use rocx_contracts::CommandId;
        use rocx_layout::CaretPosition;
        use rocx_store::{
            NodeKind, StoryScope, TransactionOptions, TreeDocOp, ops::find_element_in_part,
        };

        verify_locale_table_formula_preset_catalog();

        // Document language overrides session locale and custom editable format round-trips with accurate preview.
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let tbl_res = session
            .execute_command(CommandRequest::new(
                CommandId::new("table.insert").unwrap(),
                json!({ "rows": 1, "cols": 2 }),
            ))
            .expect("insert table");
        let cell_ids: Vec<NodeId> = tbl_res.data["cellIds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| NodeId(v.as_u64().unwrap()))
            .collect();
        let find_p = |cid: NodeId| {
            find_element_in_part(session.package().main_part(), cid)
                .unwrap()
                .children
                .iter()
                .find_map(|c| {
                    c.as_element()
                        .filter(|e| e.kind == NodeKind::Paragraph)
                        .map(|e| e.id)
                })
                .unwrap()
        };
        let p0 = find_p(cell_ids[0]);
        let p1 = find_p(cell_ids[1]);
        let part_id = session.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "1234.5".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        session
            .set_selection(rocx_commands::DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: p1,
                    utf16_offset: 0,
                },
            ))
            .unwrap();

        // Without document proofing_lang on the cell, TableFormula falls back to session locale.
        session.set_locale(Locale::Fr);
        let st_fallback = TableFormulaDialogState::from_session(&session);
        assert_eq!(st_fallback.lang_tag, "fr");

        // When the active cell/document carries an explicit proofing language, it takes precedence.
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p1,
                    offset: 0,
                    text: "0".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("proof.setRunLanguage").unwrap(),
                json!({ "scope": "document", "lang": "de-DE" }),
            ))
            .expect("set doc lang");

        let mut st = TableFormulaDialogState::from_session(&session);
        assert_eq!(st.lang_tag, "de-DE");
        assert_eq!(st.preview_result, "1234.5");

        st.number_format = "#.##0,00 €".to_owned();
        st.refresh_preview(&session);
        assert_eq!(st.preview_result, "1.234,50 €");

        // User-typed custom format (not in German preset list) previews & persists cleanly.
        st.number_format = "0,000".to_owned();
        st.refresh_preview(&session);
        assert_eq!(st.preview_result, "1234,500");

        let cat = catalog(Locale::De);
        let cmd = st.to_command(cat).expect("valid custom cmd");
        session.execute_command(cmd).expect("exec custom formula");

        let reopened = TableFormulaDialogState::from_session(&session);
        assert_eq!(reopened.number_format, "0,000");
        assert_eq!(reopened.preview_result, "1234,500");

        let mut bad_fmt = reopened;
        bad_fmt.number_format = r#"0"00"#.to_owned();
        assert!(bad_fmt.to_command(cat).is_err());
    }

    #[test]
    fn painted_stroke_patterns_and_dialog_preset_helpers_are_distinct() {
        use super::{
            InsertTableBorderPreset, border_style_stroke_pattern, insert_table_border_preset_icon,
            line_stroke_geometry, shape_dash_stroke_pattern, tab_leader_stroke_pattern,
            underline_stroke_pattern,
        };
        use gpui_kit::assets::IconName;
        use rocx_contracts::ShapeStrokeDash;
        use std::collections::BTreeSet;

        // Underline styles: "none" is None (uses Ban icon), the 5 line styles map to 5 distinct patterns.
        assert_eq!(underline_stroke_pattern("none"), None);
        let ul_patterns: Vec<_> = ["single", "double", "thick", "dotted", "dash"]
            .into_iter()
            .map(|s| underline_stroke_pattern(s).expect("line pattern"))
            .collect();
        let ul_set: BTreeSet<_> = ul_patterns.iter().copied().collect();
        assert_eq!(ul_set.len(), 5);

        // Border styles: all 5 map to 5 distinct patterns.
        let bdr_patterns: Vec<_> = ["single", "double", "dashed", "dotted", "thick"]
            .into_iter()
            .map(border_style_stroke_pattern)
            .collect();
        let bdr_set: BTreeSet<_> = bdr_patterns.iter().copied().collect();
        assert_eq!(bdr_set.len(), 5);

        // Tab leaders: "none" is None, dot/hyphen/underscore map to 3 distinct patterns.
        assert_eq!(tab_leader_stroke_pattern("none"), None);
        let ldr_patterns: Vec<_> = ["dot", "hyphen", "underscore"]
            .into_iter()
            .map(|s| tab_leader_stroke_pattern(s).expect("leader pattern"))
            .collect();
        let ldr_set: BTreeSet<_> = ldr_patterns.iter().copied().collect();
        assert_eq!(ldr_set.len(), 3);

        // Shape stroke dashes: all 4 map to 4 distinct patterns.
        let shp_patterns: Vec<_> = [
            ShapeStrokeDash::Solid,
            ShapeStrokeDash::Dash,
            ShapeStrokeDash::Dot,
            ShapeStrokeDash::DashDot,
        ]
        .into_iter()
        .map(shape_dash_stroke_pattern)
        .collect();
        let shp_set: BTreeSet<_> = shp_patterns.iter().copied().collect();
        assert_eq!(shp_set.len(), 4);

        // Every LineStrokePattern variant produces distinct visual geometry.
        let all_patterns = [
            border_style_stroke_pattern("single"),
            border_style_stroke_pattern("double"),
            border_style_stroke_pattern("thick"),
            border_style_stroke_pattern("dashed"),
            border_style_stroke_pattern("dotted"),
            shape_dash_stroke_pattern(ShapeStrokeDash::DashDot),
            tab_leader_stroke_pattern("underscore").unwrap(),
        ];
        let geom_set: BTreeSet<_> = all_patterns
            .into_iter()
            .map(|p| {
                let g = line_stroke_geometry(p);
                format!("{g:?}")
            })
            .collect();
        assert_eq!(geom_set.len(), 7);

        // Insert table border presets map to distinct icons.
        let i_all = insert_table_border_preset_icon(InsertTableBorderPreset::All);
        let i_box = insert_table_border_preset_icon(InsertTableBorderPreset::Box);
        let i_none = insert_table_border_preset_icon(InsertTableBorderPreset::None);
        assert_eq!(i_all, IconName::Grid2x2);
        assert_eq!(i_box, IconName::Square);
        assert_eq!(i_none, IconName::Ban);
        assert_ne!(i_all, i_box);
        assert_ne!(i_box, i_none);
    }

    #[test]
    fn table_sort_and_convert_dialog_states_hydrate_validate_and_emit_commands() {
        use rocx_contracts::{TableSortDirection, TableSortType};
        use rocx_store::{StoryScope, TransactionOptions, TreeDocOp};

        use super::{ConvertSeparatorKind, ConvertTextTableDialogState, TableSortDialogState};

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let part_id = session.package().main_part_id().clone();
        let p0 = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Item\tQty".to_owned(),
                    },
                    TreeDocOp::SplitParagraph {
                        paragraph_id: p0,
                        offset: "Item\tQty".len(),
                        tail_style_id: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let p1 = session.store().body().index().paragraphs()[1];
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p1,
                    offset: 0,
                    text: "Book\t3\tExtra".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        session
            .set_selection(
                rocx_commands::DocumentSelection::new(
                    StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id,
                        paragraph_id: p1,
                        utf16_offset: 12,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let mut ctt = ConvertTextTableDialogState::from_session(&session, false);
        assert_eq!(ctt.separator_kind, ConvertSeparatorKind::Tab);
        assert_eq!(ctt.detected_rows, 2);
        assert_eq!(ctt.detected_cols, 3);
        ctt.separator_kind = ConvertSeparatorKind::Paragraph;
        ctt.sync_auto_columns_and_preview();
        assert_eq!(ctt.detected_rows, 2);
        assert_eq!(ctt.detected_cols, 1);
        ctt.column_count_text = "2".to_owned();
        ctt.recompute_preview();
        assert_eq!(ctt.detected_rows, 1);
        assert_eq!(ctt.detected_cols, 2);

        ctt.separator_kind = ConvertSeparatorKind::Other;
        ctt.custom_char_text = String::new();
        assert!(ctt.to_command(cat).is_err());
        ctt.custom_char_text = ";".to_owned();
        ctt.separator_kind = ConvertSeparatorKind::Tab;
        ctt.sync_auto_columns_and_preview();
        let conv_cmd = ctt.to_command(cat).expect("valid convertTextToTable cmd");
        assert_eq!(conv_cmd.command.as_str(), "table.convertTextToTable");
        session.execute_command(conv_cmd).expect("convert runs");

        let mut sort_st = TableSortDialogState::from_session(&session);
        assert_eq!(sort_st.column_count, 3);
        sort_st.has_header_row = true;
        sort_st.case_sensitive = true;
        assert_eq!(sort_st.column_label(0, cat), "Item");
        sort_st.add_level();
        sort_st.add_level();
        assert_eq!(sort_st.active_levels, 3);
        sort_st.remove_level();
        assert_eq!(sort_st.active_levels, 2);
        sort_st.keys[1].sort_type = TableSortType::Number;
        sort_st.keys[1].direction = TableSortDirection::Descending;
        let sort_cmd = sort_st.to_command(cat).expect("valid table.sort cmd");
        assert_eq!(sort_cmd.command.as_str(), "table.sort");
        session.execute_command(sort_cmd).expect("sort runs");

        let to_text_st = ConvertTextTableDialogState::from_session(&session, true);
        let to_text_cmd = to_text_st
            .to_command(cat)
            .expect("valid convertTableToText cmd");
        assert_eq!(to_text_cmd.command.as_str(), "table.convertTableToText");
        session
            .execute_command(to_text_cmd)
            .expect("convert back runs");
    }

    #[test]
    fn multilevel_list_dialog_state_presets_levels_preview_and_routing() {
        use gpui_kit::assets::IconName;

        use crate::chrome_router::dialog_for_slot;
        use crate::state::ActiveDialog;
        use crate::ui::dialogs::formatting_dialogs::MultilevelListDialogState;
        use crate::ui::dialogs::steppers_previews::build_multilevel_list_preview_spec;
        use crate::ui::slot_widgets::slot_icon;

        assert_eq!(
            dialog_for_slot("paragraph.multilevelList"),
            Some(ActiveDialog::MultilevelList)
        );
        assert_eq!(slot_icon("paragraph.multilevelList"), IconName::ListTree);
        assert_eq!(
            slot_icon("paragraph.chapterNumbering"),
            IconName::BookOpenText
        );
        assert_eq!(
            slot_icon("paragraph.restartNumbering"),
            IconName::ListRestart
        );
        assert_eq!(slot_icon("paragraph.continueNumbering"), IconName::ListEnd);

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let mut st = MultilevelListDialogState::from_session(&session);
        st.apply_preset("headingChapter");
        assert!(!st.apply_to_selection);
        assert_eq!(st.levels[0].linked_style_id.as_deref(), Some("Heading1"));
        assert_eq!(st.levels[1].linked_style_id.as_deref(), Some("Heading2"));

        st.select_level(1);
        assert_eq!(st.active_level, 1);
        assert_eq!(st.lvl_text_input, "%1.%2");
        st.start_at_text = "3".to_owned();
        st.list_style_name = "My Chapter List".to_owned();

        let preview = build_multilevel_list_preview_spec(&st);
        assert_eq!(preview.active_level, 1);
        assert_eq!(preview.rows[0].marker, "1");
        assert_eq!(preview.rows[1].marker, "1.3");

        let cmd = st.to_command(cat).expect("valid multilevel command");
        assert_eq!(cmd.command.as_str(), "list.multilevel");
        assert_eq!(cmd.params["styleId"], "MyChapterList");
        session.execute_command(cmd).expect("executes cleanly");
    }

    #[test]
    fn multilevel_dialog_reopen_anonymous_vs_named_list_style() {
        use crate::ui::dialogs::formatting_dialogs::MultilevelListDialogState;
        use rocx_store::{StyleKind, list_styles};

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);

        // 1. Apply an anonymous preset (decimalOutline with w:name="Decimal Outline" and no styleId).
        session
            .execute_command(CommandRequest::new(
                CommandId::new("list.multilevel").unwrap(),
                json!({ "preset": "decimalOutline", "applyToSelection": true }),
            ))
            .expect("apply anonymous preset");

        // Reopening on that anonymous list must NOT populate list_style_name or synthesize a numbering style.
        let reopened_anon = MultilevelListDialogState::from_session(&session);
        assert!(
            reopened_anon.list_style_name.is_empty(),
            "anonymous preset reopen must leave list_style_name empty, got {:?}",
            reopened_anon.list_style_name
        );
        let reconfirm_cmd = reopened_anon.to_command(cat).expect("reconfirm anon");
        assert!(
            reconfirm_cmd.params.get("styleId").is_none(),
            "reconfirming anonymous list must not emit styleId"
        );
        session
            .execute_command(reconfirm_cmd)
            .expect("reconfirm executes");
        assert!(
            !list_styles(session.package())
                .iter()
                .any(|s| s.kind == StyleKind::Numbering),
            "reconfirming anonymous list must not create any <w:style w:type=\"numbering\">"
        );

        // 2. Apply a named list style and reopen -> must preserve name and styleId.
        let mut named_st = MultilevelListDialogState::from_session(&session);
        named_st.apply_preset("legal");
        named_st.list_style_name = "Corporate Legal".to_owned();
        let named_cmd = named_st.to_command(cat).expect("named cmd");
        assert_eq!(named_cmd.params["styleId"], "CorporateLegal");
        session
            .execute_command(named_cmd)
            .expect("apply named list");

        let reopened_named = MultilevelListDialogState::from_session(&session);
        assert_eq!(reopened_named.list_style_name, "Corporate Legal");
        let reconfirm_named = reopened_named.to_command(cat).expect("reconfirm named");
        assert_eq!(reconfirm_named.params["styleId"], "CorporateLegal");
    }

    #[test]
    fn caption_tof_and_cross_reference_dialog_states_preview_validate_and_route() {
        use gpui_kit::assets::IconName;

        use crate::chrome_router::dialog_for_slot;
        use crate::state::ActiveDialog;
        use crate::ui::dialogs::formatting_dialogs::{
            CaptionDialogState, CaptionLabelKind, CrossReferenceDialogState,
            TableOfFiguresDialogState,
        };
        use crate::ui::keytips::ribbon_slot_keytip;
        use crate::ui::slot_widgets::slot_icon;

        assert_eq!(
            dialog_for_slot("insert.caption"),
            Some(ActiveDialog::Caption)
        );
        assert_eq!(
            dialog_for_slot("insert.tableOfFigures"),
            Some(ActiveDialog::TableOfFigures)
        );
        assert_eq!(
            dialog_for_slot("insert.crossReference"),
            Some(ActiveDialog::CrossReference)
        );
        assert_eq!(slot_icon("insert.caption"), IconName::Tag);
        assert_eq!(
            slot_icon("insert.tableOfFigures"),
            IconName::TableOfContents
        );
        assert_eq!(slot_icon("insert.crossReference"), IconName::Link2);
        assert_eq!(slot_icon("fields.updateAll"), IconName::RotateCw);
        assert_eq!(
            ribbon_slot_keytip("references", "insert.caption"),
            Some("C")
        );
        assert_eq!(
            ribbon_slot_keytip("references", "insert.tableOfFigures"),
            Some("G")
        );
        assert_eq!(
            ribbon_slot_keytip("references", "insert.crossReference"),
            Some("R")
        );
        assert_eq!(
            ribbon_slot_keytip("references", "fields.updateAll"),
            Some("U")
        );

        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let tpl = rocx_store::embedded_default_normal_dotx();
        let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        let mut cap = CaptionDialogState::from_session(&mut session);
        cap.caption_text = "Architecture".to_owned();
        assert_eq!(cap.preview_text(), "Figure 1: Architecture");
        cap.include_chapter_number = true;
        assert_eq!(cap.preview_text(), "Figure 1-1: Architecture");
        cap.label_kind = CaptionLabelKind::Custom;
        cap.custom_label = String::new();
        assert!(cap.to_command(cat).is_err());
        cap.custom_label = "Chart".to_owned();
        let cap_cmd = cap.to_command(cat).expect("valid custom caption");
        session.execute_command(cap_cmd).expect("insert caption");

        let mut tof = TableOfFiguresDialogState::from_session(&mut session);
        assert!(tof.available_labels.contains(&"Chart".to_owned()));
        tof.selected_label = "Chart".to_owned();
        tof.include_label_and_number = false;
        let tof_cmd = tof.to_command().expect("valid tof cmd");
        session.execute_command(tof_cmd).expect("insert tof");

        let mut xref = CrossReferenceDialogState::from_session(&mut session);
        xref.set_target_kind("caption", &mut session);
        assert_eq!(xref.targets.len(), 1);
        assert_eq!(xref.selected_index, Some(0));
        assert!(
            xref.valid_insert_as_options()
                .iter()
                .any(|(id, _)| *id == "labelAndNumber")
        );
        xref.insert_as = "labelAndNumber".to_owned();
        let xref_cmd = xref.to_command(cat).expect("valid xref cmd");
        session.execute_command(xref_cmd).expect("insert xref");
        xref.selected_index = None;
        assert!(xref.to_command(cat).is_err());
    }

    #[test]
    fn mark_index_entry_dialog_prefills_validates_and_builds_commands() {
        use crate::ui::dialogs::formatting_dialogs::{
            IndexEntryOptionMode, MarkIndexEntryDialogState,
        };

        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let tpl = rocx_store::embedded_default_normal_dotx();
        let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Lexical Analysis" }),
            ))
            .unwrap();
        let p0 = session.ordered_selection().start.paragraph_id;
        let part_id = session.package().main_part_id().clone();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.bookmark").unwrap(),
                json!({ "name": "LexRange" }),
            ))
            .unwrap();
        session
            .set_selection(
                rocx_commands::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id,
                        paragraph_id: p0,
                        utf16_offset: 7,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        let mut xe = MarkIndexEntryDialogState::from_session(&session);
        assert_eq!(xe.main_entry, "Lexical");
        assert!(xe.available_bookmarks.contains(&"LexRange".to_owned()));
        xe.bold_page = true;
        xe.italic_page = true;
        let mark_one = xe.to_command(false, cat).expect("valid single XE cmd");
        assert_eq!(mark_one.command.as_str(), "insert.markIndexEntry");
        assert_eq!(mark_one.params["markAll"], false);
        assert_eq!(mark_one.params["bold"], true);
        session.execute_command(mark_one).expect("execute XE");

        xe.option_mode = IndexEntryOptionMode::CrossReference;
        xe.cross_ref_text = "See ".to_owned();
        assert!(xe.to_command(false, cat).is_err());
        xe.cross_ref_text = "See Tokenizer".to_owned();
        let mark_all_cmd = xe.to_command(true, cat).expect("valid Mark All cmd");
        assert_eq!(mark_all_cmd.params["markAll"], true);
        assert_eq!(mark_all_cmd.params["crossRef"], "See Tokenizer");

        xe.option_mode = IndexEntryOptionMode::BookmarkRange;
        xe.selected_bookmark = None;
        assert!(xe.to_command(false, cat).is_err());
        xe.main_entry = String::new();
        assert!(xe.to_command(false, cat).is_err());
    }

    #[test]
    fn mark_toc_entry_dialog_prefills_validates_and_dispatches_with_undo() {
        use rocx_commands::slot_state;
        use rocx_layout::fields::{FieldKind, parse_field_instruction};

        use crate::chrome_router::dialog_for_slot;
        use crate::state::ActiveDialog;
        use crate::ui::dialogs::formatting_dialogs::MarkTocEntryDialogState;
        use crate::ui::object_navigator::scan_body_field_instructions;

        assert_eq!(
            dialog_for_slot("insert.markTcEntry"),
            Some(ActiveDialog::MarkTocEntry)
        );

        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let tpl = rocx_store::embedded_default_normal_dotx();
        let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        assert!(slot_state(&session, "insert.markTcEntry").enabled);

        // Collapsed caret prefills empty entry_text with identifier "C" and level 1.
        let collapsed = MarkTocEntryDialogState::from_session(&session);
        assert_eq!(collapsed.entry_text, "");
        assert_eq!(collapsed.identifier, "C");
        assert_eq!(collapsed.level, 1);
        assert!(collapsed.to_command(cat).is_err());

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Executive Summary" }),
            ))
            .unwrap();
        let p0 = session.ordered_selection().start.paragraph_id;
        let part_id = session.package().main_part_id().clone();
        session
            .set_selection(
                rocx_commands::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id,
                        paragraph_id: p0,
                        utf16_offset: 9,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        let mut tc = MarkTocEntryDialogState::from_session(&session);
        assert_eq!(tc.entry_text, "Executive");
        tc.step_level(false);
        assert_eq!(tc.level, 1);
        tc.set_level(3);
        assert_eq!(tc.level, 3);
        tc.step_level(true);
        assert_eq!(tc.level, 4);
        tc.set_level(99);
        assert_eq!(tc.level, 9);
        tc.set_level(2);

        tc.identifier = "12".to_owned();
        assert!(tc.to_command(cat).is_err());
        tc.identifier = String::new();
        assert!(tc.to_command(cat).is_err());
        tc.identifier = "f".to_owned();

        let cmd = tc.to_command(cat).expect("valid TC command");
        assert_eq!(cmd.command.as_str(), "insert.markTcEntry");
        assert_eq!(cmd.params["text"], "Executive");
        assert_eq!(cmd.params["level"], 2);
        assert_eq!(cmd.params["identifier"], "F");

        session.execute_command(cmd).expect("execute markTcEntry");
        let instrs = scan_body_field_instructions(session.package().main_part());
        assert!(instrs.iter().any(|(_, i)| matches!(
            parse_field_instruction(i),
            FieldKind::Tc { ref text, level: 2, identifier: Some(ref id), .. }
            if text == "Executive" && id == "F"
        )));

        let undo_change = session.undo().unwrap();
        assert!(undo_change.to_revision > undo_change.from_revision);
        let instrs_after_undo = scan_body_field_instructions(session.package().main_part());
        assert!(instrs_after_undo.is_empty());
    }

    #[test]
    fn insert_index_dialog_routes_icons_keytips_previews_and_validates() {
        use gpui_kit::assets::IconName;

        use crate::chrome_router::dialog_for_slot;
        use crate::native_io::{FileDialogKind, file_filters_for_kind};
        use crate::state::ActiveDialog;
        use crate::ui::dialogs::formatting_dialogs::InsertIndexDialogState;
        use crate::ui::keytips::ribbon_slot_keytip;
        use crate::ui::slot_widgets::slot_icon;

        assert_eq!(
            dialog_for_slot("insert.markIndexEntry"),
            Some(ActiveDialog::MarkIndexEntry)
        );
        assert_eq!(
            dialog_for_slot("insert.index"),
            Some(ActiveDialog::InsertIndex)
        );
        assert_eq!(slot_icon("insert.markIndexEntry"), IconName::BookMarked);
        assert_eq!(slot_icon("insert.index"), IconName::ListTree);
        assert_eq!(slot_icon("index.applyConcordance"), IconName::ScanSearch);
        assert_eq!(
            ribbon_slot_keytip("references", "insert.markIndexEntry"),
            Some("M")
        );
        assert_eq!(ribbon_slot_keytip("references", "insert.index"), Some("X"));
        assert_eq!(
            ribbon_slot_keytip("references", "index.applyConcordance"),
            Some("A")
        );
        assert_eq!(
            file_filters_for_kind(FileDialogKind::Concordance)[0].extensions,
            &["txt", "tsv"]
        );

        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let tpl = rocx_store::embedded_default_normal_dotx();
        let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.markIndexEntry").unwrap(),
                json!({ "mainEntry": "Lexical" }),
            ))
            .unwrap();

        let mut idx = InsertIndexDialogState::from_session(&mut session);
        assert_eq!(idx.columns_clamped(), 2);
        assert!(idx.preview_rows.iter().any(|r| r.is_heading));
        idx.heading_letter = false;
        idx.run_in = true;
        idx.columns_text = "3".to_owned();
        idx.recompute_preview();
        assert!(!idx.preview_rows.iter().any(|r| r.is_heading));
        assert!(idx.preview_rows.iter().any(|r| r.text.contains("Lexical")));

        idx.columns_text = "5".to_owned();
        assert!(idx.to_command(cat).is_err());
        idx.columns_text = "0".to_owned();
        assert!(idx.to_command(cat).is_err());
        idx.columns_text = "3".to_owned();
        let idx_cmd = idx.to_command(cat).expect("valid insert.index");
        assert_eq!(idx_cmd.command.as_str(), "insert.index");
        assert_eq!(idx_cmd.params["columns"], 3);
        assert_eq!(idx_cmd.params["runIn"], true);
        assert_eq!(idx_cmd.params["headingLetter"], false);
        session
            .execute_command(idx_cmd)
            .expect("execute insert.index");
    }

    #[test]
    fn bibliography_dialogs_manage_sources_insert_citation_and_style_dropdown_roundtrip() {
        use gpui_kit::assets::IconName;

        use crate::chrome_router::dialog_for_slot;
        use crate::state::ActiveDialog;
        use crate::ui::dialogs::formatting_dialogs::{
            InsertCitationDialogState, ManageSourcesDialogState,
        };
        use crate::ui::keytips::ribbon_slot_keytip;
        use crate::ui::slot_widgets::slot_icon;

        assert_eq!(
            dialog_for_slot("bibliography.manageSources"),
            Some(ActiveDialog::ManageSources)
        );
        assert_eq!(
            dialog_for_slot("bibliography.insertCitation"),
            Some(ActiveDialog::InsertCitation)
        );
        assert_eq!(
            slot_icon("bibliography.insertCitation"),
            IconName::BookOpenText
        );
        assert_eq!(slot_icon("bibliography.manageSources"), IconName::BookOpen);
        assert_eq!(slot_icon("bibliography.style"), IconName::SwatchBook);
        assert_eq!(
            slot_icon("bibliography.insertBibliography"),
            IconName::TextQuote
        );
        assert_eq!(
            ribbon_slot_keytip("references", "bibliography.insertCitation"),
            Some("I")
        );
        assert_eq!(
            ribbon_slot_keytip("references", "bibliography.manageSources"),
            Some("S")
        );
        assert_eq!(
            ribbon_slot_keytip("references", "bibliography.style"),
            Some("Y")
        );
        assert_eq!(
            ribbon_slot_keytip("references", "bibliography.insertBibliography"),
            Some("B")
        );

        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let tpl = rocx_store::embedded_default_normal_dotx();
        let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        let mut mgr = ManageSourcesDialogState::from_session(&session);
        assert!(mgr.upsert_command(cat).is_err(), "empty tag rejected");

        mgr.tag = "Knuth97".to_owned();
        mgr.source_type = rocx_store::BibSourceType::Book;
        mgr.title = "The Art of Computer Programming".to_owned();
        mgr.author_first = "Donald".to_owned();
        mgr.author_last = "Knuth".to_owned();
        mgr.year = "1997".to_owned();
        mgr.publisher = "Addison-Wesley".to_owned();
        mgr.url = "javascript:alert(1)".to_owned();
        assert!(mgr.upsert_command(cat).is_err(), "unsafe URL rejected");
        mgr.url = "https://example.org/taocp".to_owned();

        let (inline_apa, bib_apa) = mgr.live_previews();
        assert_eq!(inline_apa, "(Knuth, 1997)");
        assert!(bib_apa.contains("Knuth"));

        let up_cmd = mgr.upsert_command(cat).expect("valid upsert");
        session.execute_command(up_cmd).expect("upsert source");
        session
            .execute_command(ManageSourcesDialogState::set_style_command(
                rocx_contracts::CitationStyle::Ieee,
            ))
            .expect("set IEEE style");

        let mut cite = InsertCitationDialogState::from_session(&mut session);
        assert_eq!(cite.sources.len(), 1);
        assert_eq!(cite.selected_tag.as_deref(), Some("Knuth97"));
        cite.pages = "42".to_owned();
        assert_eq!(cite.live_preview(), "[1, p. 42]");

        let cite_cmd = cite.to_command(cat).expect("valid insertCitation");
        session
            .execute_command(cite_cmd)
            .expect("exec insertCitation");

        // Deleting from ManageSources removes the source cleanly.
        mgr.refresh_from_session(&session, Some("Knuth97"));
        assert_eq!(mgr.selected_style, rocx_contracts::CitationStyle::Ieee);
        let del_cmd = mgr.delete_selected_command().expect("delete cmd");
        session.execute_command(del_cmd).expect("exec delete");
        mgr.refresh_from_session(&session, None);
        assert!(mgr.sources.is_empty());
    }

    #[test]
    fn manage_sources_preserves_multi_authors_and_insert_preview_skips_unknown_ieee_tags() {
        use crate::ui::dialogs::cmd_req;
        use crate::ui::dialogs::formatting_dialogs::{
            InsertCitationDialogState, ManageSourcesDialogState,
        };

        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let tpl = rocx_store::embedded_default_normal_dotx();
        let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        let multi_src = rocx_store::BibSource {
            tag: "Team24".to_owned(),
            source_type: rocx_store::BibSourceType::JournalArticle,
            title: "Original Title".to_owned(),
            authors: vec![
                rocx_store::BibAuthor {
                    first: "Alice".to_owned(),
                    middle: String::new(),
                    last: "One".to_owned(),
                    corporate: None,
                },
                rocx_store::BibAuthor {
                    first: "Bob".to_owned(),
                    middle: "M.".to_owned(),
                    last: "Two".to_owned(),
                    corporate: None,
                },
                rocx_store::BibAuthor {
                    first: "Carol".to_owned(),
                    middle: String::new(),
                    last: "Three".to_owned(),
                    corporate: None,
                },
            ],
            year: "2024".to_owned(),
            journal_name: "J. Systems".to_owned(),
            ..rocx_store::BibSource::default()
        };
        session
            .execute_command(cmd_req(
                "bibliography.upsertSource",
                json!({
                    "tag": multi_src.tag,
                    "sourceType": multi_src.source_type.as_ooxml_str(),
                    "title": multi_src.title,
                    "authors": [
                        { "first": "Alice", "middle": "", "last": "One" },
                        { "first": "Bob", "middle": "M.", "last": "Two" },
                        { "first": "Carol", "middle": "", "last": "Three" },
                    ],
                    "year": multi_src.year,
                    "journalName": multi_src.journal_name,
                }),
            ))
            .expect("upsert 3-author source");

        let mut mgr = ManageSourcesDialogState::from_session(&session);
        assert_eq!(mgr.selected_tag.as_deref(), Some("Team24"));
        mgr.title = "Edited Title".to_owned();
        mgr.year = "2025".to_owned();
        let save_cmd = mgr.upsert_command(cat).expect("upsert edited source");
        session
            .execute_command(save_cmd)
            .expect("exec edited upsert");

        let bib = rocx_store::read_bibliography_from_package(session.package());
        let saved = bib.sources.get("Team24").expect("Team24 present");
        assert_eq!(saved.title, "Edited Title");
        assert_eq!(saved.year, "2025");
        assert_eq!(
            saved.authors, multi_src.authors,
            "all 3 authors must survive edit in ManageSourcesDialogState"
        );

        // New source form reset must clear any cached trailing authors.
        mgr.clear_form_for_new();
        mgr.tag = "Solo25".to_owned();
        mgr.title = "Solo Paper".to_owned();
        mgr.author_first = "Dan".to_owned();
        mgr.author_last = "Solo".to_owned();
        mgr.year = "2025".to_owned();
        let solo_cmd = mgr.upsert_command(cat).expect("upsert solo");
        session.execute_command(solo_cmd).expect("exec solo");
        let bib2 = rocx_store::read_bibliography_from_package(session.package());
        assert_eq!(bib2.sources["Solo25"].authors.len(), 1);

        // InsertCitationDialogState preview must skip deleted/unknown tags when computing IEEE indices.
        let solo_src = bib2.sources["Solo25"].clone();
        let preview_state = InsertCitationDialogState {
            sources: vec![saved.clone(), solo_src],
            selected_style: rocx_contracts::CitationStyle::Ieee,
            cited_tags: vec!["DeletedTag".to_owned(), "Team24".to_owned()],
            search_query: String::new(),
            selected_tag: Some("Team24".to_owned()),
            pages: String::new(),
            suppress_author: false,
            suppress_year: false,
            suppress_title: false,
            validation_error: None,
        };
        assert_eq!(preview_state.live_preview(), "[1]");
        let mut next_cite = preview_state;
        next_cite.selected_tag = Some("Solo25".to_owned());
        assert_eq!(next_cite.live_preview(), "[2]");
    }

    #[test]
    fn master_document_dialog_state_reorders_unlinks_and_computes_relative_paths() {
        use crate::ui::dialogs::cmd_req;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("rocx_master_dlg_{}_{nanos}", std::process::id()));
        let sub_dir = dir.join("chapters");
        std::fs::create_dir_all(&sub_dir).unwrap();
        let ch1 = sub_dir.join("ch1.docx");
        let ch2 = sub_dir.join("ch2.docx");
        let master = dir.join("book.docx");
        for path in [&ch1, &ch2] {
            let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
            s.execute_command(cmd_req(
                "edit.insertText",
                json!({ "text": "Chapter body" }),
            ))
            .unwrap();
            std::fs::write(path, s.package().to_bytes().unwrap()).unwrap();
        }

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(cmd_req(
                "file.saveAs",
                json!({ "path": master.to_string_lossy() }),
            ))
            .unwrap();
        let rel1 = super::MasterDocumentDialogState::format_picked_chapter_target(&session, &ch1);
        let rel2 = super::MasterDocumentDialogState::format_picked_chapter_target(&session, &ch2);
        assert_eq!(rel1, "chapters/ch1.docx");
        assert_eq!(rel2, "chapters/ch2.docx");

        session
            .execute_command(cmd_req(
                "master.insertSubDocument",
                json!({ "targetPath": rel1 }),
            ))
            .unwrap();
        session
            .execute_command(cmd_req(
                "master.insertSubDocument",
                json!({ "targetPath": rel2 }),
            ))
            .unwrap();

        let mut st = super::MasterDocumentDialogState::from_session(&session);
        assert_eq!(st.subdocs.len(), 2);
        assert!(!st.can_move_up());
        assert!(st.can_move_down());

        let (down_cmd, moved_rid) = st.reorder_step_command(1).expect("move down");
        session.execute_command(down_cmd).unwrap();
        st.refresh_from_session(&session, Some(&moved_rid));
        assert_eq!(st.subdocs[1].target_path, "chapters/ch1.docx");
        assert!(st.can_move_up());

        let rm_cmd = st.remove_link_command().expect("remove link");
        session.execute_command(rm_cmd).unwrap();
        st.refresh_from_session(&session, None);
        assert_eq!(st.subdocs.len(), 1);

        let compile_cmd = st.compile_book_command();
        let out = session.execute_command(compile_cmd).unwrap();
        assert_eq!(out.data["chapterCount"], json!(1));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn master_document_batch_insert_handles_multiple_chapters_partial_errors_and_limit() {
        use crate::ui::dialogs::cmd_req;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("rocx_master_batch_{}_{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ch1 = dir.join("ch1.docx");
        let ch2 = dir.join("ch2.docx");
        let master = dir.join("book.docx");
        for path in [&ch1, &ch2] {
            let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
            std::fs::write(path, s.package().to_bytes().unwrap()).unwrap();
        }
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(cmd_req(
                "file.saveAs",
                json!({ "path": master.to_string_lossy() }),
            ))
            .unwrap();

        let mut st = super::MasterDocumentDialogState::from_session(&session);
        // Batch with 2 valid chapters + 1 invalid extension path (which fails)
        let bad_ext = dir.join("notes.txt");
        let inserted = super::insert_picked_master_subdocs_batch(
            &mut session,
            &mut st,
            &[ch1.clone(), bad_ext, ch2.clone()],
        );
        assert_eq!(inserted, 2);
        assert_eq!(st.subdocs.len(), 2);
        assert!(st.selected_rel_id.is_some());
        assert!(st.status_summary.is_some());
        assert!(st.validation_error.is_some());

        // Empty batch is a safe no-op.
        assert_eq!(
            super::insert_picked_master_subdocs_batch(&mut session, &mut st, &[]),
            0
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn master_document_dialog_supports_parent_relative_uri_cursor_insert_multiselect_lock_and_expand() {
        use rocx_commands::DocumentSelection;
        use rocx_layout::CaretPosition;
        use rocx_store::{StoryScope, list_master_subdocs};

        use crate::ui::dialogs::cmd_req;

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("rocx_master_w3_{}_{nanos}", std::process::id()));
        let vol_dir = dir.join("vol1");
        let shared_dir = dir.join("shared docs");
        std::fs::create_dir_all(&vol_dir).unwrap();
        std::fs::create_dir_all(&shared_dir).unwrap();

        let ch_a = shared_dir.join("Chapter A.docx");
        let ch_b = vol_dir.join("Chapter B.docx");
        let master = vol_dir.join("book.docx");
        for (path, text) in [(&ch_a, "Alpha text"), (&ch_b, "Beta text")] {
            let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
            s.execute_command(cmd_req("edit.insertText", json!({ "text": text })))
                .unwrap();
            std::fs::write(path, s.package().to_bytes().unwrap()).unwrap();
        }

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(cmd_req("edit.insertText", json!({ "text": "Lead" })))
            .unwrap();
        session
            .execute_command(cmd_req("edit.splitParagraph", json!({})))
            .unwrap();
        session
            .execute_command(cmd_req("edit.insertText", json!({ "text": "Tail" })))
            .unwrap();
        session
            .execute_command(cmd_req(
                "file.saveAs",
                json!({ "path": master.to_string_lossy() }),
            ))
            .unwrap();

        // 1. Relative target path computation with `../` + `%20` URI encoding.
        let rel_a = super::MasterDocumentDialogState::format_picked_chapter_target(&session, &ch_a);
        assert_eq!(rel_a, "../shared%20docs/Chapter%20A.docx");
        let rel_b = super::MasterDocumentDialogState::format_picked_chapter_target(&session, &ch_b);
        assert_eq!(rel_b, "Chapter%20B.docx");

        // 2. Capture cursor anchor on first paragraph ("Lead") and batch-insert at cursor.
        let paras = session.store().body().index().paragraphs().to_vec();
        let part_id = session.package().main_part_id().clone();
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: paras[0],
                    utf16_offset: 0,
                },
            ))
            .unwrap();

        let mut st = super::MasterDocumentDialogState::from_session(&session);
        assert_eq!(st.insert_after_block_id, Some(paras[0]));
        let inserted = super::insert_picked_master_subdocs_batch(
            &mut session,
            &mut st,
            &[ch_a.clone(), ch_b.clone()],
        );
        assert_eq!(inserted, 2);
        let listed = list_master_subdocs(session.package());
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].target_path, "../shared%20docs/Chapter%20A.docx");
        assert_eq!(listed[1].target_path, "Chapter%20B.docx");
        // Both subdocuments must appear BEFORE the trailing paragraph ("Tail").
        let body_paras = session.store().body().index().paragraphs().to_vec();
        assert_eq!(body_paras.last().copied(), Some(paras[1]));

        // 3. Multi-select + lock blocks merge until unlocked.
        let rid_a = st.subdocs[0].rel_id.clone();
        let rid_b = st.subdocs[1].rel_id.clone();
        st.select_row(&rid_a, false, false);
        st.select_row(&rid_b, false, true);
        assert_eq!(st.selected_rel_ids.len(), 2);
        assert!(st.can_merge());

        // Lock first subdoc via toggle_lock_command -> can_merge becomes false.
        st.select_row(&rid_a, false, false);
        let lock_cmd = st.toggle_lock_command().expect("lock cmd");
        session.execute_command(lock_cmd).unwrap();
        st.refresh_from_session(&session, Some(&rid_a));
        assert!(st.is_selected_locked());
        st.select_row(&rid_b, true, false);
        assert!(!st.can_merge());

        // 4. Expand All populates expanded metadata (locked + dirty), Collapse All restores collapsed.
        let exp_cmd = st.expand_all_command();
        session.execute_command(exp_cmd).unwrap();
        st.refresh_from_session(&session, None);
        assert!(st.expanded);
        assert_eq!(st.subdocs.len(), 2);
        assert!(st.entry_meta(&rid_a).locked);
        assert!(!st.can_move_up());

        let col_cmd = st.collapse_all_command();
        session.execute_command(col_cmd).unwrap();
        st.refresh_from_session(&session, None);
        assert!(!st.expanded);
        assert_eq!(st.subdocs.len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn convert_text_table_dialog_fallback_projects_start_text_and_breaks_at_subdoc() {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT,
            RELS_NS, StoryScope, WML_NS, write_zip_deterministic,
        };

        use super::{ConvertSeparatorKind, ConvertTextTableDialogState};

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
                <w:body>
                    <w:p><w:r><w:t>Alpha</w:t><w:tab/><w:t>Beta</w:t></w:r></w:p>
                    <w:subDoc r:id="rIdSub1"/>
                    <w:p><w:r><w:t>Gamma</w:t><w:tab/><w:t>Delta</w:t></w:r></w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr><w:tc><w:p><w:r><w:t>CellPara</w:t></w:r></w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:p/>
                </w:body>
            </w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdSub1" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch1.docx" TargetMode="External"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let part_id = session.package().main_part_id().clone();
        let paras = session.store().body().index().paragraphs().to_vec();
        let p_first = paras[0];
        let p_after_subdoc = paras[1];
        let p_in_cell = paras[2];

        // 1. Selection spanning <w:subDoc/> must break at NodeKind::SubDoc and only include p_first.
        session
            .set_selection(
                rocx_commands::DocumentSelection::new(
                    StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p_first,
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p_after_subdoc,
                        utf16_offset: 2,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let subdoc_st = ConvertTextTableDialogState::from_session(&session, false);
        assert_eq!(subdoc_st.paragraph_ids, vec![p_first]);
        assert_eq!(subdoc_st.detected_rows, 1);
        assert_eq!(subdoc_st.detected_cols, 2);

        // 2. Cross-container selection (body -> cell) must project start_id text via fallback.
        session
            .set_selection(
                rocx_commands::DocumentSelection::new(
                    StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p_first,
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id,
                        paragraph_id: p_in_cell,
                        utf16_offset: 1,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let fallback_st = ConvertTextTableDialogState::from_session(&session, false);
        assert_eq!(fallback_st.paragraph_ids, vec![p_first]);
        assert_eq!(fallback_st.paragraph_texts, vec!["Alpha\tBeta".to_owned()]);
        assert_eq!(fallback_st.separator_kind, ConvertSeparatorKind::Tab);
        assert_eq!(fallback_st.detected_cols, 2);
    }

    #[test]
    fn compress_image_dialog_state_validates_previews_and_builds_command() {
        use image::{ImageBuffer, ImageFormat, Rgba};
        use rocx_contracts::{ImageCompressionFormat, ImageCompressionPreset};

        use super::CompressImageDialogState;

        let mut big_img = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(640, 480);
        for (x, y, px) in big_img.enumerate_pixels_mut() {
            let a = ((x.wrapping_mul(31) ^ y.wrapping_mul(73)) & 0xFF) as u8;
            let b = ((x.wrapping_mul(17) + y.wrapping_mul(41)) & 0xFF) as u8;
            *px = Rgba([a, b, a ^ b, 255]);
        }
        let mut png_cur = std::io::Cursor::new(Vec::new());
        big_img
            .write_to(&mut png_cur, ImageFormat::Png)
            .expect("encode png");
        let png_bytes = png_cur.into_inner();

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
        let out = session
            .execute_command(CommandRequest::new(
                CommandId::new("image.insert").expect("id"),
                json!({
                    "bytes": png_bytes,
                    "contentType": "image/png",
                }),
            ))
            .expect("insert image");
        let did = NodeId(out.data["drawingId"].as_u64().expect("drawing id"));
        let mut sel = session.selection().clone();
        sel.set_selected_drawing(Some(did));
        session.set_selection(sel).expect("select drawing");

        let cat = catalog(Locale::En);
        let mut st = CompressImageDialogState::from_session(&session);
        assert!(st.has_selected_drawing);
        assert!(st.apply_only_to_selected);
        let preview = st.preview.expect("live preview computed");
        assert_eq!(preview.target_count, 1);
        assert!(preview.saved_bytes() > 0);
        let banner = st.format_preview_banner(cat);
        assert!(!banner.contains("{after}"));

        st.preset = ImageCompressionPreset::Custom;
        st.custom_ppi_text = "3000".to_owned();
        assert!(st.validate_and_commands(cat).is_err());

        st.custom_ppi_text = "96".to_owned();
        st.jpeg_quality_text = "5".to_owned();
        assert!(st.validate_and_commands(cat).is_err());

        st.jpeg_quality_text = "72".to_owned();
        st.format = ImageCompressionFormat::Jpeg;
        st.delete_cropped_areas = true;
        st.apply_only_to_selected = false;
        let cmds = st
            .validate_and_commands(cat)
            .expect("valid compress command");
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].command.as_str(), "image.compress");
        assert_eq!(cmds[0].params["preset"], "custom");
        assert_eq!(cmds[0].params["targetPpi"], 96);
        assert_eq!(cmds[0].params["jpegQuality"], 72);
        assert_eq!(cmds[0].params["format"], "jpeg");
        assert_eq!(cmds[0].params["deleteCroppedAreas"], true);
        assert_eq!(cmds[0].params["applyToAll"], true);

        // JPEG XL format with selectable compression rate presets & live preview differences.
        st.preset = ImageCompressionPreset::Print220;
        st.format = ImageCompressionFormat::Jxl;
        st.apply_jxl_rate(55);
        st.refresh_preview(&session);
        let jxl_compact_preview = st.preview.expect("jxl compact preview");
        assert_eq!(jxl_compact_preview.target_count, 1);

        st.apply_jxl_rate(90);
        st.refresh_preview(&session);
        let jxl_high_preview = st.preview.expect("jxl high preview");
        assert_eq!(jxl_high_preview.target_count, 1);
        assert!(jxl_compact_preview.compressed_bytes < jxl_high_preview.compressed_bytes);

        let jxl_cmds = st
            .validate_and_commands(cat)
            .expect("valid jxl compress command");
        assert_eq!(jxl_cmds[0].params["format"], "jxl");
        assert_eq!(jxl_cmds[0].params["jxlQuality"], 90);

        st.apply_jxl_rate(100);
        let jxl_lossless_cmds = st
            .validate_and_commands(cat)
            .expect("valid jxl lossless command");
        assert_eq!(jxl_lossless_cmds[0].params["format"], "jxl");
        assert_eq!(jxl_lossless_cmds[0].params["jxlQuality"], 100);
    }

    #[test]
    fn shape_dialogs_and_linked_textbox_canvas_badges_round_trip() {
        use std::sync::Arc;

        use rocx_contracts::{ShapePresetKind, ShapeStrokeDash};
        use rocx_layout::{CropRectFraction, DrawingBox, RgbColor};
        use rocx_store::ShapeVerticalAnchor;

        use crate::ui::canvas_interaction::{
            compute_textbox_badge_geometry, extract_visible_textbox_badges,
        };

        use rocx_contracts::{ShapeTemplateCategory, shape_template_catalog};

        use super::{
            InsertShapeDialogState, SHAPE_PRESET_COLOR_SWATCHES, ShapePropertiesDialogState,
        };

        // 1. All 9 template categories are populated in the JSON+SVG shape template catalog.
        let shape_catalog = shape_template_catalog();
        assert_eq!(ShapeTemplateCategory::ALL.len(), 9);
        for cat_kind in ShapeTemplateCategory::ALL {
            assert!(
                shape_catalog.by_category(cat_kind).next().is_some(),
                "category {cat_kind:?} must contain at least one template"
            );
        }
        assert!(!SHAPE_PRESET_COLOR_SWATCHES.is_empty());

        let cat = catalog(Locale::En);
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");

        // 2. InsertShapeDialogState emits valid `insert.shape` command.
        let insert_st = InsertShapeDialogState {
            preset: ShapePresetKind::Star5,
            fill_hex: Some("ED7D31".to_owned()),
            stroke_hex: Some("AE5A21".to_owned()),
            ..Default::default()
        };
        let insert_cmd = insert_st.to_command(cat).expect("valid insert.shape cmd");
        assert_eq!(insert_cmd.command.as_str(), "insert.shape");
        let shp_res = session.execute_command(insert_cmd).expect("insert shape");
        let shape_id = shp_res.data["drawingId"].as_u64().expect("shape id");

        // Insert two text boxes to test linking via ShapePropertiesDialogState.
        let tb1_res = session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.textBox").expect("id"),
                json!({
                    "widthEmu": 1_828_800,
                    "heightEmu": 457_200,
                    "text": "One two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen"
                }),
            ))
            .expect("insert tb1");
        let tb1_id = NodeId(tb1_res.data["drawingId"].as_u64().expect("tb1 id"));

        let tb2_res = session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.textBox").expect("id"),
                json!({
                    "widthEmu": 1_828_800,
                    "heightEmu": 914_400
                }),
            ))
            .expect("insert tb2");
        let tb2_id = NodeId(tb2_res.data["drawingId"].as_u64().expect("tb2 id"));

        // Select tb1 and load ShapePropertiesDialogState.
        let mut sel = session.selection().clone();
        sel.set_selected_drawing(Some(tb1_id));
        session.set_selection(sel).expect("select tb1");

        let mut props_st = ShapePropertiesDialogState::from_session(&session);
        assert_eq!(props_st.drawing_id, Some(tb1_id.0));
        assert!(props_st.is_textbox);
        assert!(
            props_st
                .available_link_targets
                .iter()
                .any(|(id, _)| *id == tb2_id.0 && *id != shape_id)
                || props_st
                    .available_link_targets
                    .iter()
                    .any(|(id, _)| *id == tb2_id.0)
        );
        props_st.preset = ShapePresetKind::RoundRect;
        props_st.fill_hex_text = "DDEBF7".to_owned();
        props_st.stroke_hex_text = "2F5597".to_owned();
        props_st.stroke_width_pt_text = "2 pt".to_owned();
        props_st.stroke_dash = ShapeStrokeDash::DashDot;
        props_st.vertical_anchor = ShapeVerticalAnchor::Center;
        props_st.margin_left_pt_text = "10 pt".to_owned();
        props_st.selected_link_target_id = Some(tb2_id.0);

        let cmds = props_st
            .validate_and_commands(cat)
            .expect("valid shape properties commands");
        assert!(cmds.iter().any(|c| c.command.as_str() == "shape.style"));
        assert!(
            cmds.iter()
                .any(|c| c.command.as_str() == "shape.linkTextBox")
        );
        for cmd in cmds {
            session
                .execute_command(cmd)
                .expect("execute shape property command");
        }

        // Verify unlink emits `shape.unlinkTextBox`.
        let mut props_linked = ShapePropertiesDialogState::from_session(&session);
        assert!(props_linked.linked_txbx_id.is_some());
        assert_eq!(props_linked.linked_txbx_seq, Some(0));
        props_linked.unlink_requested = true;
        let unlink_cmds = props_linked
            .validate_and_commands(cat)
            .expect("valid unlink commands");
        assert!(
            unlink_cmds
                .iter()
                .any(|c| c.command.as_str() == "shape.unlinkTextBox")
        );

        // 3. Linked-textbox badge geometry computes overflow indicator ONLY when `has_overflow` is true.
        let part_id = session.package().main_part_id().clone();
        let rect = kurbo::Rect::new(72.0, 120.0, 216.0, 156.0);
        let plain_box = DrawingBox {
            node_id: NodeId(shape_id),
            part_id: part_id.clone(),
            embed_rel_id: None,
            rect,
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            crop: CropRectFraction::default(),
            vector_path: None,
            fill_color: Some(RgbColor::new(0x4F, 0x81, 0xBD)),
            stroke_color: None,
            stroke_width_pt: 1.0,
            textbox_blocks: Arc::from([]),
            image_effects: None,
            stroke_dash: ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow: false,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        };
        assert!(compute_textbox_badge_geometry(0, &plain_box, rect, 1.0).is_none());

        let linked_no_overflow = DrawingBox {
            node_id: tb1_id,
            linked_txbx_id: Some(7),
            linked_txbx_seq: Some(0),
            has_overflow: false,
            ..plain_box.clone()
        };
        let badge_ok = compute_textbox_badge_geometry(0, &linked_no_overflow, rect, 1.0)
            .expect("linked badge present");
        assert_eq!(badge_ok.linked_txbx_id, Some(7));
        assert_eq!(badge_ok.linked_txbx_seq, Some(0));
        assert!(badge_ok.chain_badge_rect_pt.is_some());
        assert!(badge_ok.overflow_badge_rect_pt.is_none());

        let linked_with_overflow = DrawingBox {
            has_overflow: true,
            ..linked_no_overflow
        };
        let badge_ov = compute_textbox_badge_geometry(0, &linked_with_overflow, rect, 1.0)
            .expect("overflow badge present");
        assert!(badge_ov.chain_badge_rect_pt.is_some());
        assert!(badge_ov.overflow_badge_rect_pt.is_some());

        let layout = session.ensure_layout().expect("layout").clone();
        let badges = extract_visible_textbox_badges(
            &layout,
            &[0],
            &std::collections::BTreeMap::from([(0usize, (0.0, 792.0))]),
            1.0,
        );
        // After linking above, tb1 had overflowing text; verify layout badge extraction works deterministically.
        assert!(
            badges
                .iter()
                .all(|b| { b.chain_badge_rect_pt.is_some() || b.overflow_badge_rect_pt.is_some() })
        );
    }

    #[test]
    fn shape_gallery_presets_resolve_to_localized_i18n_keys() {
        use rocx_contracts::{ShapeTemplateCategory, shape_template_catalog};

        let cat_en = catalog(Locale::En);
        let cat_de = catalog(Locale::De);
        for cat_kind in ShapeTemplateCategory::ALL {
            let key = cat_kind.label_key();
            let en = cat_en.translate(key);
            let de = cat_de.translate(key);
            assert_ne!(en, key, "missing EN translation for `{key}`");
            assert_ne!(de, key, "missing DE translation for `{key}`");
            assert_ne!(en, de, "DE translation for `{key}` must differ from EN");
        }
        for entry in shape_template_catalog().entries() {
            let label_key = entry.label_key.as_str();
            assert!(
                label_key.starts_with("dialogs.insertShape."),
                "template `{}` must use localized i18n key, found `{label_key}`",
                entry.id
            );
            let en = cat_en.translate(label_key);
            let de = cat_de.translate(label_key);
            assert_ne!(en, label_key, "missing EN translation for `{label_key}`");
            assert_ne!(de, label_key, "missing DE translation for `{label_key}`");
            assert_ne!(
                en, de,
                "DE translation for `{label_key}` must differ from EN"
            );
        }
    }

    #[test]
    fn shape_catalog_and_insert_dialog_template_selection() {
        use rocx_contracts::{ShapePresetKind, shape_template_catalog};

        use super::InsertShapeDialogState;

        let catalog_ref = shape_template_catalog();
        let line_arrow = catalog_ref
            .find_by_id("line_arrow")
            .expect("line_arrow template exists");
        let text_box = catalog_ref
            .find_by_id("text_box")
            .expect("text_box template exists");
        let rect = catalog_ref
            .find_by_id("rect")
            .expect("rect template exists");

        let mut st = InsertShapeDialogState::default();
        st.select_template(line_arrow);
        assert_eq!(st.template_id, "line_arrow");
        assert_eq!(st.preset, ShapePresetKind::Line);
        assert!(st.fill_hex.is_none());
        assert!(st.tail_end.is_some());
        assert!(!st.is_textbox);

        st.select_template(text_box);
        assert!(st.is_textbox);
        let cmd_tb = st.to_command(catalog(Locale::En)).expect("textBox command");
        assert_eq!(cmd_tb.command.as_str(), "insert.shape");
        assert_eq!(cmd_tb.params["isTextbox"], serde_json::json!(true));

        st.select_template(rect);
        assert!(!st.is_textbox);
        assert!(st.fill_hex.is_some());
        let cmd_shp = st.to_command(catalog(Locale::En)).expect("shape command");
        assert_eq!(cmd_shp.command.as_str(), "insert.shape");
        assert_eq!(cmd_shp.params["isTextbox"], serde_json::json!(false));
    }

    #[test]
    fn paragraph_six_tab_dirty_tracking_paddings_and_default_tab_stop_roundtrip() {
        use super::{ParagraphDialogState, ParagraphDialogTab};

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);
        let mut st = ParagraphDialogState::from_session(&session);
        assert_eq!(st.active_tab, ParagraphDialogTab::IndentsAndSpacing);
        assert!(!st.font_dirty);
        assert!(!st.borders_dirty);
        assert!(!st.tabs_dirty);
        assert!(!st.paddings_dirty);
        assert!(!st.default_tab_stop_dirty);

        st.paddings_dirty = true;
        st.pad_top_pt_text = "6 pt".to_owned();
        st.pad_left_pt_text = "8 pt".to_owned();
        st.default_tab_stop_dirty = true;
        st.default_tab_stop_text = "24 pt".to_owned();

        let cmds = st.validate_and_commands(cat).expect("valid commands");
        assert!(
            cmds.iter()
                .any(|c| c.command.as_str() == "paragraph.borders")
        );
        assert!(
            cmds.iter()
                .any(|c| c.command.as_str() == "doc.setDefaultTabStop")
        );
        for cmd in cmds {
            session
                .execute_command(cmd)
                .expect("exec paragraph command");
        }

        let reloaded = ParagraphDialogState::from_session(&session);
        assert_eq!(reloaded.pad_top_pt_text, "6 pt");
        assert_eq!(reloaded.pad_left_pt_text, "8 pt");
        assert!(!reloaded.paddings_dirty);
        assert!(!reloaded.default_tab_stop_dirty);
    }

    #[test]
    fn shape_resize_dialog_uses_shape_title_hides_crop_alt_tabs_and_omits_picture_commands() {
        use crate::state::ActiveDialog;
        use crate::ui::dialogs::dialog_title_for_kind;

        use super::{ImageDialogState, ImageDialogTab, image_dialog_visible_tabs};

        let cat_en = catalog(Locale::En);
        assert_ne!(
            dialog_title_for_kind(&ActiveDialog::ShapeResize, cat_en),
            dialog_title_for_kind(&ActiveDialog::ImageResize, cat_en)
        );
        assert_eq!(
            image_dialog_visible_tabs(true),
            &[ImageDialogTab::SizeAndWrap]
        );
        assert_eq!(
            image_dialog_visible_tabs(false),
            &[
                ImageDialogTab::SizeAndWrap,
                ImageDialogTab::Crop,
                ImageDialogTab::Metadata,
            ]
        );

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let res = session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.shape").expect("id"),
                json!({ "preset": "rect", "widthEmu": 914_400, "heightEmu": 457_200 }),
            ))
            .expect("insert shape");
        let shape_id = NodeId(res.data["drawingId"].as_u64().expect("shape id"));
        let mut sel = session.selection().clone();
        sel.set_selected_drawing(Some(shape_id));
        session.set_selection(sel).expect("select shape");

        let mut st = ImageDialogState::from_session(&session);
        assert!(st.is_shape);
        st.width_pt_text = "144 pt".to_owned();
        st.height_pt_text = "72 pt".to_owned();
        st.rotation_deg_text = "30°".to_owned();
        st.crop_left_pct_text = "bad-crop".to_owned();
        st.hyperlink = "javascript:alert(1)".to_owned();

        let cmds = st
            .validate_and_commands(cat_en)
            .expect("shape resize ignores picture-only crop/alt fields");
        let cmd_names: Vec<&str> = cmds.iter().map(|c| c.command.as_str()).collect();
        assert_eq!(
            cmd_names,
            vec!["image.resize", "image.wrap", "image.transform"]
        );
        for cmd in cmds {
            session.execute_command(cmd).expect("exec shape resize cmd");
        }
    }

    #[test]
    fn linked_follower_shape_properties_displays_chain_head_text_and_preserves_head_on_style_edit()
    {
        use super::ShapePropertiesDialogState;

        let cat = catalog(Locale::En);
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let tb1 = session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.textBox").expect("id"),
                json!({
                    "widthEmu": 1_828_800,
                    "heightEmu": 457_200,
                    "text": "Chain line one\nChain line two"
                }),
            ))
            .expect("insert tb1");
        let tb1_id = NodeId(tb1.data["drawingId"].as_u64().expect("tb1 id"));

        let tb2 = session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.textBox").expect("id"),
                json!({
                    "widthEmu": 1_828_800,
                    "heightEmu": 457_200
                }),
            ))
            .expect("insert tb2");
        let tb2_id = NodeId(tb2.data["drawingId"].as_u64().expect("tb2 id"));

        session
            .execute_command(CommandRequest::new(
                CommandId::new("shape.linkTextBox").expect("id"),
                json!({ "sourceDrawingId": tb1_id.0, "targetDrawingId": tb2_id.0 }),
            ))
            .expect("link tb1 -> tb2");

        let mut sel = session.selection().clone();
        sel.set_selected_drawing(Some(tb2_id));
        session.set_selection(sel).expect("select follower tb2");

        let mut st = ShapePropertiesDialogState::from_session(&session);
        assert_eq!(st.linked_txbx_seq, Some(1));
        assert_eq!(st.body_text, "Chain line one\nChain line two");
        assert_eq!(st.initial_body_text, "Chain line one\nChain line two");

        st.fill_hex_text = "DDEBF7".to_owned();
        let cmds = st.validate_and_commands(cat).expect("style cmds");
        assert!(cmds[0].params.get("bodyText").is_none());
        for cmd in cmds {
            session.execute_command(cmd).expect("exec style edit");
        }
        let head_after_style = session
            .execute_command(CommandRequest::new(
                CommandId::new("shape.inspect").expect("id"),
                json!({ "drawingId": tb1_id.0 }),
            ))
            .expect("inspect tb1");
        assert_eq!(
            head_after_style.data["bodyText"].as_str(),
            Some("Chain line one\nChain line two")
        );

        let mut st2 = ShapePropertiesDialogState::from_session(&session);
        st2.body_text = "Updated chain text".to_owned();
        for cmd in st2.validate_and_commands(cat).expect("text edit cmds") {
            session.execute_command(cmd).expect("exec text edit");
        }
        let head_after_text = session
            .execute_command(CommandRequest::new(
                CommandId::new("shape.inspect").expect("id"),
                json!({ "drawingId": tb1_id.0 }),
            ))
            .expect("inspect tb1 after edit");
        assert_eq!(
            head_after_text.data["bodyText"].as_str(),
            Some("Updated chain text")
        );
    }

    #[test]
    fn smartart_commands_and_dialog_tree_ops_round_trip() {
        use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
        use rocx_contracts::{CommandId, SmartArtColorPalette, SmartArtLayoutKind};
        use rocx_i18n::{Locale, catalog};

        use super::{SmartArtDialogState, smartart_layout_card_descriptors};
        use crate::chrome_router::dialog_for_slot;
        use crate::state::ActiveDialog;

        assert_eq!(
            dialog_for_slot("insert.smartArt"),
            Some(ActiveDialog::SmartArt)
        );
        let cat = catalog(Locale::En);
        let descriptors = smartart_layout_card_descriptors(cat);
        assert_eq!(descriptors.len(), 11);
        assert!(descriptors.iter().all(|d| !d.label.trim().is_empty()));
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

        let mut st = SmartArtDialogState::default();
        assert_eq!(st.nodes.len(), 3);
        let first_id = st.nodes[0].id.clone();
        let second_id = st.nodes[1].id.clone();

        // Demote second node under first node, add child, promote, reorder, and delete.
        st.select_node(&second_id);
        assert!(st.demote());
        assert!(st.add_child());
        let grandchild_id = st.nodes[0].children[0].children[0].id.clone();
        assert!(st.promote());
        assert!(st.move_up());
        assert_eq!(st.nodes[0].children[0].id, grandchild_id);
        assert!(st.move_down());
        assert_eq!(st.nodes[0].children[1].id, grandchild_id);

        st.select_node(&first_id);
        assert!(st.add_sibling());
        assert_eq!(st.nodes.len(), 3);
        assert!(st.delete_selected());
        assert_eq!(st.nodes.len(), 2);

        st.layout = SmartArtLayoutKind::BasicPyramid;
        st.palette = SmartArtColorPalette::Accent3;
        let preview = st
            .render_preview_tile(session.package(), session.fonts(), false, 240, 150)
            .expect("vello_cpu live preview");
        assert_eq!(preview.width_px, 240);
        assert_eq!(preview.height_px, 150);
        let (chunks, _) = preview.pixels.as_chunks::<4>();
        assert!(chunks.iter().any(|&px| px != [255, 255, 255, 255]));

        let cmd = st.to_command(cat).expect("valid smartart command");
        assert_eq!(cmd.command.as_str(), "insert.smartArt");
        let out = session.execute_command(cmd).expect("exec insert.smartArt");
        let did = out.data["drawingId"].as_u64().expect("drawingId");

        // Re-open in edit mode from selected drawing and update via smartArt.update.
        let mut edit_st = SmartArtDialogState::from_session(&session);
        assert_eq!(edit_st.editing_drawing_id, Some(did));
        assert_eq!(edit_st.layout, SmartArtLayoutKind::BasicPyramid);
        edit_st.layout = SmartArtLayoutKind::BasicCycle;
        let update_cmd = edit_st.to_command(cat).expect("valid smartart update cmd");
        assert_eq!(update_cmd.command.as_str(), "smartArt.update");
        session.execute_command(update_cmd).expect("exec update");

        let insp = session
            .execute_command(CommandRequest::new(
                CommandId::new("smartArt.inspect").expect("id"),
                json!({ "drawingId": did }),
            ))
            .expect("inspect");
        assert_eq!(insp.data["layout"].as_str(), Some("basicCycle"));
    }

    #[test]
    fn smartart_dialog_state_bounds_and_edge_cases() {
        use rocx_i18n::{Locale, catalog};
        use rocx_store::{MAX_SMARTART_DEPTH, MAX_SMARTART_LABEL_CHARS, MAX_SMARTART_NODES};

        use super::SmartArtDialogState;

        let cat = catalog(Locale::En);
        let mut st = SmartArtDialogState::default();
        // Root node cannot promote or demote from index 0.
        assert!(!st.promote());
        assert!(!st.demote());
        assert!(!st.move_up());

        // Label editing updates selected node text.
        assert!(st.set_selected_label("Updated Root"));
        assert_eq!(st.nodes[0].label, "Updated Root");
        assert!(!st.set_selected_label("Updated Root"));

        // Hierarchy respects MAX_SMARTART_DEPTH.
        for _ in 1..MAX_SMARTART_DEPTH {
            assert!(st.add_child());
        }
        assert!(!st.add_child());

        // Cannot delete down to 0 root nodes.
        while st.nodes.len() > 1 {
            let last_id = st.nodes.last().expect("root").id.clone();
            st.select_node(&last_id);
            assert!(st.delete_selected());
        }
        let first_id = st.nodes[0].id.clone();
        st.select_node(&first_id);
        assert!(!st.delete_selected());

        // Label length above MAX_SMARTART_LABEL_CHARS fails validation cleanly.
        assert!(st.set_selected_label(&"x".repeat(MAX_SMARTART_LABEL_CHARS + 1)));
        assert!(st.to_command(cat).is_err());

        // Node cap at MAX_SMARTART_NODES.
        let mut capped = SmartArtDialogState::default();
        while capped.add_sibling() {}
        assert_eq!(
            super::smartart_total_nodes(&capped.nodes),
            MAX_SMARTART_NODES
        );
        assert!(!capped.add_child());
    }

    fn assert_all_equation_palette_items_compile_and_localize() {
        use rocx_i18n::{Locale, catalog};

        use super::{EquationStructureCategory, EquationSymbolCategory};

        assert_eq!(EquationStructureCategory::ALL.len(), 9);
        assert_eq!(EquationSymbolCategory::ALL.len(), 5);
        let mut alloc = rocx_store::NodeIdAllocator::new();
        for sc in EquationStructureCategory::ALL {
            assert!(!sc.templates().is_empty());
            for tpl in sc.templates() {
                rocx_store::latex_to_omml(tpl.latex, false, &mut alloc)
                    .unwrap_or_else(|e| panic!("inline template `{}` failed: {e}", tpl.latex));
                rocx_store::latex_to_omml(tpl.latex, true, &mut alloc)
                    .unwrap_or_else(|e| panic!("display template `{}` failed: {e}", tpl.latex));
            }
            for locale in Locale::ALL {
                let lbl = catalog(locale).translate(sc.label_key());
                assert!(!lbl.is_empty() && !lbl.starts_with("??"));
            }
        }
        for sym_cat in EquationSymbolCategory::ALL {
            assert!(!sym_cat.items().is_empty());
            for sym in sym_cat.items() {
                rocx_store::latex_to_omml(sym.latex, false, &mut alloc)
                    .unwrap_or_else(|e| panic!("symbol `{}` failed: {e}", sym.latex));
            }
            for locale in Locale::ALL {
                let lbl = catalog(locale).translate(sym_cat.label_key());
                assert!(!lbl.is_empty() && !lbl.starts_with("??"));
            }
        }
    }

    fn assert_equation_preview_diagnostics(
        st: &mut super::EquationDialogState,
        session: &rocx_commands::EditorSession,
        cat: &rocx_i18n::Catalog,
    ) {
        st.display = true;
        let tile = st
            .render_preview_tile(session.package(), session.fonts(), false, 320, 110)
            .expect("valid LaTeX preview tile");
        assert_eq!(tile.width_px, 320);
        assert_eq!(tile.height_px, 110);
        assert!(st.preview_error.is_none());
        let (chunks, _) = tile.pixels.as_chunks::<4>();
        assert!(chunks.iter().any(|&px| px != [255, 255, 255, 255]));

        let dark_tile = st
            .render_preview_tile(session.package(), session.fonts(), true, 320, 110)
            .expect("valid dark-canvas LaTeX preview tile");
        let (dark_chunks, _) = dark_tile.pixels.as_chunks::<4>();
        assert!(dark_chunks.iter().any(|&px| px != [30, 30, 30, 255]));

        let mut bad = st.clone();
        bad.source_text = r"\frac{a}{".to_owned();
        assert!(
            bad.render_preview_tile(session.package(), session.fonts(), false, 320, 110)
                .is_err()
        );
        let err = bad.preview_error.as_ref().expect("structured LatexError");
        assert!(!err.message.is_empty());
        assert!(bad.to_command(cat).is_err());
    }

    #[test]
    fn equation_editor_dialog_palettes_preview_and_edit_round_trip() {
        use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
        use rocx_contracts::CommandId;
        use rocx_i18n::{Locale, catalog};

        use super::{
            EquationDialogState, EquationInputMode, EquationStructureCategory,
            EquationSymbolCategory,
        };
        use crate::chrome_router::dialog_for_slot;
        use crate::state::ActiveDialog;

        assert_eq!(
            dialog_for_slot("insert.equation"),
            Some(ActiveDialog::Equation)
        );
        assert_eq!(
            dialog_for_slot("equation.edit"),
            Some(ActiveDialog::Equation)
        );
        assert_all_equation_palette_items_compile_and_localize();

        let cat = catalog(Locale::En);
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

        let mut st = EquationDialogState::default();
        assert_eq!(st.mode, EquationInputMode::Latex);
        assert!(!st.display);

        let frac_snip = EquationStructureCategory::Fractions.templates()[0].latex;
        st.insert_structure_template(frac_snip);
        assert!(st.source_text.contains(frac_snip));

        let alpha_sym = &EquationSymbolCategory::Greek.items()[0];
        st.insert_symbol(alpha_sym.latex, alpha_sym.glyph);
        assert!(st.source_text.contains(alpha_sym.latex));

        assert_equation_preview_diagnostics(&mut st, &session, cat);

        let ins_cmd = st.to_command(cat).expect("insert command");
        assert_eq!(ins_cmd.command.as_str(), "insert.equation");
        let ins_out = session
            .execute_command(ins_cmd)
            .expect("exec insert.equation");
        let eq_id = ins_out.data["equationId"].as_u64().expect("equationId");

        let mut edit_st =
            EquationDialogState::from_session(&mut session, Some(eq_id), Some("equation.edit"));
        assert_eq!(edit_st.editing_equation_id, Some(eq_id));
        assert!(edit_st.display);
        assert!(!edit_st.source_text.trim().is_empty());

        let tpl_st =
            EquationDialogState::from_session(&mut session, None, Some("equation.integral"));
        assert_eq!(tpl_st.editing_equation_id, Some(eq_id));
        assert_eq!(
            tpl_st.active_structure_cat,
            EquationStructureCategory::Integrals
        );
        assert!(tpl_st.source_text.contains(r"\int_{a}^{b}"));

        let fresh_st =
            EquationDialogState::from_session(&mut session, None, Some("insert.equation"));
        assert_eq!(fresh_st.editing_equation_id, None);
        assert!(fresh_st.source_text.is_empty());

        edit_st.source_text = r"\int_{0}^{1} x^{2}\,dx".to_owned();
        edit_st.display = false;
        let upd_cmd = edit_st.to_command(cat).expect("update command");
        assert_eq!(upd_cmd.command.as_str(), "equation.update");
        assert_eq!(upd_cmd.params["equationId"].as_u64(), Some(eq_id));
        session
            .execute_command(upd_cmd)
            .expect("exec equation.update");

        let insp = session
            .execute_command(CommandRequest::new(
                CommandId::new("equation.inspect").expect("id"),
                json!({ "equationId": eq_id }),
            ))
            .expect("inspect updated equation");
        assert_eq!(insp.data["display"].as_bool(), Some(false));
        assert!(
            insp.data["latex"]
                .as_str()
                .is_some_and(|l| l.contains("int"))
        );

        edit_st.mode = EquationInputMode::Linear;
        edit_st.source_text = "a+b=c".to_owned();
        let lin_tile = edit_st
            .render_preview_tile(session.package(), session.fonts(), false, 320, 110)
            .expect("linear preview tile");
        assert_eq!(lin_tile.width_px, 320);
        let lin_cmd = edit_st.to_command(cat).expect("linear update command");
        assert_eq!(lin_cmd.command.as_str(), "equation.update");
        assert_eq!(lin_cmd.params["linearText"].as_str(), Some("a+b=c"));
    }

    fn eq_test_exec(
        session: &mut EditorSession,
        cmd_id: &str,
        params: serde_json::Value,
    ) -> serde_json::Value {
        session
            .execute_command(CommandRequest::new(
                CommandId::new(cmd_id).expect("cmd id"),
                params,
            ))
            .expect("command ok")
            .data
    }

    fn collect_eq_test_p_ids(el: &rocx_store::OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
        if el.local_name.as_ref() == "p" {
            out.push(el.id);
        }
        for child in &el.children {
            if let rocx_store::OoxmlNode::Element(sub) = child {
                collect_eq_test_p_ids(sub, out);
            }
        }
    }

    fn assert_second_equation_selected_at_caret(session: &mut EditorSession) {
        let eq1 = eq_test_exec(
            session,
            "insert.equation",
            json!({ "linearText": "a+1", "display": false }),
        );
        let eq1_id = eq1["equationId"].as_u64().expect("eq1 id");
        let _ = eq_test_exec(session, "edit.insertText", json!({ "text": " + " }));
        let eq2 = eq_test_exec(
            session,
            "insert.equation",
            json!({ "linearText": "b+2", "display": false }),
        );
        let eq2_id = eq2["equationId"].as_u64().expect("eq2 id");
        assert_ne!(eq1_id, eq2_id);

        let opened = super::EquationDialogState::from_session(session, None, Some("equation.edit"));
        assert_eq!(opened.editing_equation_id, Some(eq2_id));
    }

    #[test]
    fn linear_mode_preserves_display_placement_in_preview_and_commands() {
        use rocx_i18n::{Locale, catalog};

        use super::{EquationDialogState, EquationInputMode};

        let cat = catalog(Locale::En);
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut alloc = rocx_store::NodeIdAllocator::new();

        let mut st = EquationDialogState {
            mode: EquationInputMode::Linear,
            display: true,
            source_text: "a+b=c".to_owned(),
            ..Default::default()
        };
        let para_omml = st
            .compile_preview_omml(&mut alloc)
            .expect("display linear omml");
        assert_eq!(para_omml.local_name.as_ref(), "oMathPara");
        let tile = st
            .render_preview_tile(session.package(), session.fonts(), false, 320, 110)
            .expect("display linear tile");
        assert_eq!(tile.width_px, 320);
        assert!(tile.pixels.iter().skip(3).step_by(4).any(|&a| a > 0));

        st.display = false;
        let inline_omml = st
            .compile_preview_omml(&mut alloc)
            .expect("inline linear omml");
        assert_eq!(inline_omml.local_name.as_ref(), "oMath");
        st.display = true;

        let ins_cmd = st.to_command(cat).expect("linear insert cmd");
        assert_eq!(ins_cmd.command.as_str(), "insert.equation");
        assert_eq!(ins_cmd.params["linearText"].as_str(), Some("a+b=c"));
        assert_eq!(ins_cmd.params["display"].as_bool(), Some(true));

        let eq_id = session
            .execute_command(ins_cmd)
            .expect("exec linear insert")
            .data["equationId"]
            .as_u64()
            .expect("eq_id");
        let insp = eq_test_exec(
            &mut session,
            "equation.inspect",
            json!({ "equationId": eq_id }),
        );
        assert_eq!(insp["display"].as_bool(), Some(true));
        assert!(
            insp["ommlXml"]
                .as_str()
                .is_some_and(|x| x.contains("oMathPara"))
        );

        let mut edit_st =
            EquationDialogState::from_session(&mut session, Some(eq_id), Some("equation.edit"));
        assert_eq!(edit_st.editing_equation_id, Some(eq_id));
        assert!(edit_st.display);

        edit_st.mode = EquationInputMode::Linear;
        edit_st.source_text = "x^2+y^2=r^2".to_owned();
        let upd_cmd = edit_st.to_command(cat).expect("linear display update cmd");
        assert_eq!(upd_cmd.command.as_str(), "equation.update");
        assert_eq!(upd_cmd.params["display"].as_bool(), Some(true));
        session
            .execute_command(upd_cmd)
            .expect("exec linear display update");

        let insp_after = eq_test_exec(
            &mut session,
            "equation.inspect",
            json!({ "equationId": eq_id }),
        );
        assert_eq!(insp_after["display"].as_bool(), Some(true));
        assert!(
            insp_after["ommlXml"]
                .as_str()
                .is_some_and(|x| x.contains("oMathPara"))
        );

        edit_st.display = false;
        let inline_upd = edit_st.to_command(cat).expect("linear inline update cmd");
        assert_eq!(inline_upd.params["display"].as_bool(), Some(false));
        session
            .execute_command(inline_upd)
            .expect("exec linear inline update");

        let insp_inline = eq_test_exec(
            &mut session,
            "equation.inspect",
            json!({ "equationId": eq_id }),
        );
        assert_eq!(insp_inline["display"].as_bool(), Some(false));
        assert!(
            insp_inline["ommlXml"]
                .as_str()
                .is_some_and(|x| !x.contains("oMathPara"))
        );
    }

    #[test]
    fn equation_id_near_caret_resolves_second_equation_in_nested_blocks() {
        use rocx_commands::DocumentSelection;
        use rocx_contracts::{NodeId, PartId};
        use rocx_layout::CaretPosition;
        use rocx_store::{NoteKind, StoryScope};

        // 1. Table cell in main body
        let mut s_tbl = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let tbl = eq_test_exec(&mut s_tbl, "table.insert", json!({ "rows": 2, "cols": 2 }));
        let tbl_id = NodeId(tbl["tableId"].as_u64().expect("tableId"));
        let tbl_elem = rocx_store::ops::find_element_in_part(s_tbl.package().main_part(), tbl_id)
            .expect("tbl elem");
        let mut cell_ps = Vec::new();
        collect_eq_test_p_ids(tbl_elem, &mut cell_ps);
        s_tbl
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: s_tbl.package().main_part_id().clone(),
                    paragraph_id: cell_ps[0],
                    utf16_offset: 0,
                },
            ))
            .expect("select cell p");
        assert_second_equation_selected_at_caret(&mut s_tbl);

        // 2. Header and footer stories
        for kind in ["header", "footer"] {
            let mut s_hf = EditorSession::new_blank(SessionConfig::default()).expect("blank");
            let _ = eq_test_exec(
                &mut s_hf,
                "insert.headerFooter",
                json!({
                    "action": "enter",
                    "kind": kind,
                    "type": "default",
                    "sectionIndex": 0,
                    "createIfMissing": true
                }),
            );
            assert_second_equation_selected_at_caret(&mut s_hf);
        }

        // 3. Footnote and endnote stories
        for (cmd_id, part_path, note_kind) in [
            ("insert.footnote", "word/footnotes.xml", NoteKind::Footnote),
            ("insert.endnote", "word/endnotes.xml", NoteKind::Endnote),
        ] {
            let mut s_note = EditorSession::new_blank(SessionConfig::default()).expect("blank");
            let _ = eq_test_exec(&mut s_note, cmd_id, json!({ "text": "Note: " }));
            let part_id = PartId::new(part_path).expect("part id");
            let part = s_note.package().part(&part_id).expect("notes part");
            let mut note_ps = Vec::new();
            collect_eq_test_p_ids(&part.root, &mut note_ps);
            let note_p = *note_ps.last().expect("user note paragraph");
            s_note
                .set_selection(DocumentSelection::collapsed(
                    StoryScope::NotesPart { note_kind },
                    CaretPosition {
                        part_id,
                        paragraph_id: note_p,
                        utf16_offset: 0,
                    },
                ))
                .expect("select note p");
            assert_second_equation_selected_at_caret(&mut s_note);
        }
    }

    #[test]
    fn barcode_dialog_state_preview_validation_and_round_trip() {
        use super::BarcodeDialogState;
        use crate::measurement::MeasurementSystem;
        use rocx_contracts::{BarcodeSymbology, QrErrorCorrection};

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let mut st =
            BarcodeDialogState::from_session_with_system(&session, MeasurementSystem::Imperial);
        assert!(st.editing_drawing_id.is_none());
        assert_eq!(st.symbology, BarcodeSymbology::QrCode);

        // Live preview tile rasterizes offline for every symbology without fonts.
        let mut drops = Vec::new();
        for sym in [
            BarcodeSymbology::QrCode,
            BarcodeSymbology::Code128,
            BarcodeSymbology::Ean13,
            BarcodeSymbology::Code39,
        ] {
            let _ = st.select_symbology(sym);
            st.refresh_preview_image(session.fonts(), false, 220, 200, cat, &mut drops);
            assert!(
                st.preview_error.is_none(),
                "preview error for {sym:?}: {:?}",
                st.preview_error
            );
            assert!(st.preview_image.is_some(), "missing preview for {sym:?}");
        }
        assert_eq!(drops.len(), 3);

        // Bad EAN-13 check digit clears preview and rejects command.
        st.payload = "4006381333930".to_owned();
        let _ = st.select_symbology(BarcodeSymbology::Ean13);
        st.refresh_preview_image(session.fonts(), false, 220, 200, cat, &mut drops);
        assert!(st.preview_image.is_none());
        assert!(st.preview_error.is_some());
        assert!(st.to_command(cat).is_err());

        // Fix payload, confirm insert.barcode, and re-open from session in edit mode.
        st.payload = "4006381333931".to_owned();
        st.transparent_bg = true;
        let cmd = st.to_command(cat).expect("insert.barcode cmd");
        assert_eq!(cmd.command.as_str(), "insert.barcode");
        let out = session.execute_command(cmd).expect("exec insert.barcode");
        let did = out.data["drawingId"].as_u64().expect("drawingId");

        let mut edit_st =
            BarcodeDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
        assert_eq!(edit_st.editing_drawing_id, Some(did));
        assert_eq!(edit_st.symbology, BarcodeSymbology::Ean13);
        assert_eq!(edit_st.payload, "4006381333931");
        assert!(edit_st.transparent_bg);

        edit_st.symbology = BarcodeSymbology::QrCode;
        edit_st.ec_level = QrErrorCorrection::H;
        edit_st.payload = "UPDATED".to_owned();
        edit_st.transparent_bg = false;
        edit_st.bg_hex_text = "F8FAFC".to_owned();
        let upd_cmd = edit_st.to_command(cat).expect("barcode.update cmd");
        assert_eq!(upd_cmd.command.as_str(), "barcode.update");
        let upd_out = session
            .execute_command(upd_cmd)
            .expect("exec barcode.update");
        assert_eq!(upd_out.data["symbology"].as_str(), Some("qrCode"));
        assert_eq!(upd_out.data["ecLevel"].as_str(), Some("H"));
        assert_eq!(upd_out.data["bgHex"].as_str(), Some("F8FAFC"));

        edit_st.replace_preview_image(None, &mut drops);
    }

    #[test]
    fn media_ole_dialog_state_roundtrips_tabs_sandbox_urls_and_commands() {
        use rocx_commands::{EditorSession, SessionConfig, selected_drawing_is_media_or_ole};
        use rocx_i18n::{Locale, catalog};
        use rocx_store::EmbeddedObjectKind;

        use super::{MediaOleDialogState, MediaOleTab};

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);
        let st = MediaOleDialogState::from_session(&session, MediaOleTab::Ole);
        assert!(st.editing_node_id.is_none());
        assert_eq!(st.active_tab, MediaOleTab::Ole);
        assert!(st.display_as_icon);
        assert!(st.to_commands(cat).is_err());

        let mut st_content = MediaOleDialogState::from_session(&session, MediaOleTab::Ole);
        st_content.ole_path = "report.pdf".to_owned();
        st_content.display_as_icon = false;
        let ole_insert_cmds = st_content.to_commands(cat).expect("ole insert command");
        assert_eq!(ole_insert_cmds[0].command.as_str(), "insert.oleObject");
        assert_eq!(ole_insert_cmds[0].params["displayAsIcon"], json!(false));

        let mut media_st = MediaOleDialogState::from_session(&session, MediaOleTab::Media);
        assert_eq!(media_st.active_tab, MediaOleTab::Media);
        media_st.media_path = "clip.mp4".to_owned();
        media_st.display_label = "Launch Video".to_owned();
        media_st.poster_path = "poster.png".to_owned();
        let cmds = media_st.to_commands(cat).expect("media commands");
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].command.as_str(), "insert.media");
        assert_eq!(cmds[0].params["posterPath"].as_str(), Some("poster.png"));

        let mut online_st = MediaOleDialogState::from_session(&session, MediaOleTab::Online);
        online_st.online_url = "javascript:alert(1)".to_owned();
        assert!(online_st.to_commands(cat).is_err());
        online_st.online_url = "https://example.com/watch?v=123".to_owned();
        online_st.display_label = "Product Keynote".to_owned();
        let online_cmds = online_st.to_commands(cat).expect("online commands");
        assert_eq!(online_cmds[0].command.as_str(), "insert.media");
        let out = session
            .execute_command(online_cmds.into_iter().next().unwrap())
            .expect("exec online media");
        assert!(selected_drawing_is_media_or_ole(&session));
        let mut edit_online = MediaOleDialogState::from_session(&session, MediaOleTab::Ole);
        assert_eq!(edit_online.active_tab, MediaOleTab::Online);
        assert_eq!(
            edit_online.editing_summary.as_ref().map(|s| s.kind),
            Some(EmbeddedObjectKind::OnlineMedia)
        );
        assert_eq!(out.data["kind"].as_str(), Some("onlineMedia"));
        assert!(edit_online.to_commands(cat).expect("inspect ok").is_empty());

        // Editing online URL/label emits media.update (not a duplicate insert.media).
        edit_online.online_url = "https://media.example.org/watch?v=456".to_owned();
        edit_online.display_label = "Keynote Part 2".to_owned();
        let online_upd_cmds = edit_online.to_commands(cat).expect("online update cmd");
        assert_eq!(online_upd_cmds.len(), 1);
        assert_eq!(online_upd_cmds[0].command.as_str(), "media.update");
        session
            .execute_command(online_upd_cmds.into_iter().next().unwrap())
            .expect("exec online media.update");
        assert_eq!(
            rocx_store::list_embedded_objects(session.package()).len(),
            1
        );
    }

    #[test]
    fn media_ole_dialog_state_edits_existing_local_media_and_ole_in_place() {
        use rocx_commands::{EditorSession, SessionConfig, selected_drawing_is_media_or_ole};
        use rocx_i18n::{Locale, catalog};
        use rocx_store::TreeDocOp;

        use super::{MediaOleDialogState, MediaOleTab};

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);
        let p0 = session.ordered_selection().start.paragraph_id;
        let local_ch = session
            .transact_story(
                rocx_store::StoryScope::Body,
                [TreeDocOp::InsertEmbeddedMedia {
                    paragraph_id: p0,
                    offset: 0,
                    spec: rocx_store::EmbeddedMediaSpec::LocalMedia {
                        filename: "clip.mp4".to_owned(),
                        bytes: b"\x00\x00\x00\x18ftypmp42".to_vec(),
                        label: Some("Original Label".to_owned()),
                        width_emu: None,
                        height_emu: None,
                        poster_image: None,
                        anchor: None,
                    },
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert local clip");
        let local_id = local_ch.created_nodes[0];
        let mut sel_local = session.selection().clone();
        sel_local.set_selected_drawing(Some(local_id));
        session.set_selection(sel_local).expect("select local clip");
        let mut edit_local = MediaOleDialogState::from_session(&session, MediaOleTab::Ole);
        assert_eq!(edit_local.active_tab, MediaOleTab::Media);
        assert!(
            edit_local
                .to_commands(cat)
                .expect("unchanged local")
                .is_empty()
        );
        edit_local.display_label = "Updated Clip Title".to_owned();
        let local_upd_cmds = edit_local.to_commands(cat).expect("local update cmd");
        assert_eq!(local_upd_cmds.len(), 1);
        assert_eq!(local_upd_cmds[0].command.as_str(), "media.update");
        assert_eq!(
            local_upd_cmds[0].params["label"],
            json!("Updated Clip Title")
        );
        session
            .execute_command(local_upd_cmds.into_iter().next().unwrap())
            .expect("exec local media.update");
        assert_eq!(
            rocx_store::list_embedded_objects(session.package()).len(),
            1
        );

        let ole_ch = session
            .transact_story(
                rocx_store::StoryScope::Body,
                [TreeDocOp::InsertOleObject {
                    paragraph_id: p0,
                    offset: 0,
                    filename: "budget.pdf".to_owned(),
                    bytes: b"%PDF-1.7\n".to_vec(),
                    prog_id: None,
                    display_as_icon: true,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert pdf");
        let ole_id = ole_ch.created_nodes[0];
        let mut sel = session.selection().clone();
        sel.set_selected_drawing(Some(ole_id));
        session.set_selection(sel).expect("select ole");
        assert!(selected_drawing_is_media_or_ole(&session));
        let mut edit_ole = MediaOleDialogState::from_session(&session, MediaOleTab::Media);
        assert_eq!(edit_ole.active_tab, MediaOleTab::Ole);
        assert_eq!(edit_ole.editing_node_id, Some(ole_id.0));
        assert!(edit_ole.display_as_icon);
        assert!(edit_ole.to_commands(cat).expect("unchanged ole").is_empty());
        edit_ole.display_as_icon = false;
        let ole_upd_cmds = edit_ole.to_commands(cat).expect("ole update cmd");
        assert_eq!(ole_upd_cmds.len(), 1);
        assert_eq!(ole_upd_cmds[0].command.as_str(), "media.update");
        assert_eq!(ole_upd_cmds[0].params["displayAsIcon"], json!(false));
    }

    #[test]
    fn content_control_dialog_validation_rules_and_list_items_editor() {
        use super::{
            ContentControlDialogKind, ContentControlDialogState, ContentControlValidationKind,
        };

        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let cat = catalog(Locale::En);

        let mut st = ContentControlDialogState::from_session(&session, None);
        st.kind = ContentControlDialogKind::PlainText;
        st.validation_kind = ContentControlValidationKind::NumberRange;
        st.val_min_text = "100".to_owned();
        st.val_max_text = "10".to_owned();
        assert!(st.live_validation_error().is_some());
        assert!(st.to_commands(cat).is_err());

        st.val_min_text = "10".to_owned();
        st.val_max_text = "100".to_owned();
        st.sample_value = "5".to_owned();
        assert!(st.live_validation_error().is_some());
        st.sample_value = "50".to_owned();
        assert!(st.live_validation_error().is_none());

        st.validation_kind = ContentControlValidationKind::Regex;
        st.val_pattern = "".to_owned();
        assert!(st.live_validation_error().is_some());
        st.val_pattern = "^[A-Z]{3}$".to_owned();
        st.sample_value = "ab".to_owned();
        assert!(st.live_validation_error().is_some());
        st.sample_value = "XYZ".to_owned();
        assert!(st.live_validation_error().is_none());

        st.kind = ContentControlDialogKind::ComboBox;
        assert!(!super::cc_list_update_button_enabled(&st));
        st.item_display_input = "Alpha".to_owned();
        st.item_value_input = "a".to_owned();
        assert!(st.append_new_item());
        assert!(super::cc_list_update_button_enabled(&st));
        st.item_display_input = "Beta".to_owned();
        st.item_value_input = "".to_owned();
        assert!(st.append_new_item());
        assert_eq!(st.items.len(), 2);
        assert_eq!(st.items[1].value, "Beta");
        assert!(st.move_selected_item(-1));
        assert_eq!(st.items[0].display_text, "Beta");
        st.item_display_input = "Beta Updated".to_owned();
        assert!(st.add_or_update_item());
        assert_eq!(st.items[0].display_text, "Beta Updated");
        assert!(st.remove_selected_item());
        assert_eq!(st.items.len(), 1);
        assert!(st.remove_selected_item());
        assert!(!super::cc_list_update_button_enabled(&st));
    }

    #[test]
    fn content_control_dialog_inserts_all_seven_kinds_and_clears_optional_fields() {
        use super::{ContentControlDialogKind, ContentControlDialogState};
        use rocx_store::{ContentControlLock, list_document_content_controls};

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let cat = catalog(Locale::En);

        for (idx, kind) in ContentControlDialogKind::ALL.iter().copied().enumerate() {
            let mut ins = ContentControlDialogState::from_session(&session, None);
            ins.kind = kind;
            ins.alias = format!("Field {idx}");
            ins.tag = format!("tag_{idx}");
            ins.placeholder = "Type here".to_owned();
            ins.tab_index_text = (idx + 1).to_string();
            ins.lock = ContentControlLock::Unlocked;
            if matches!(
                kind,
                ContentControlDialogKind::DropDownList | ContentControlDialogKind::ComboBox
            ) {
                ins.item_display_input = "One".to_owned();
                ins.item_value_input = "1".to_owned();
                ins.append_new_item();
            }
            if kind == ContentControlDialogKind::Date {
                ins.date_format = "dd/MM/yyyy".to_owned();
                ins.date_locale = "en-GB".to_owned();
            }
            for cmd in ins.to_commands(cat).expect("valid insert commands") {
                session.execute_command(cmd).expect("exec insert");
            }
        }
        let all = list_document_content_controls(session.package());
        assert_eq!(all.len(), 7);

        let target_id = all[0].sdt_id;
        let mut edit = ContentControlDialogState::from_session(&session, Some(target_id));
        assert_eq!(edit.alias, "Field 0");
        assert_eq!(edit.tab_index_text, "1");
        edit.alias.clear();
        edit.tag.clear();
        edit.tab_index_text.clear();
        edit.lock = ContentControlLock::SdtLocked;
        for cmd in edit.to_commands(cat).expect("edit commands") {
            session.execute_command(cmd).expect("exec edit");
        }
        let reloaded = list_document_content_controls(session.package());
        let updated = reloaded
            .iter()
            .find(|c| c.sdt_id == target_id)
            .expect("updated target control");
        assert_eq!(updated.lock, ContentControlLock::SdtLocked);
        assert!(updated.alias.is_none());
        assert!(updated.tag.is_none());
        assert!(updated.tab_index.is_none());
    }

    #[test]
    fn content_control_dialog_reads_and_updates_picture_alt_without_re_upload() {
        use rocx_store::list_document_content_controls;

        use super::{ContentControlDialogKind, ContentControlDialogState};

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let cat = catalog(Locale::En);
        let ins = session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.contentControl").unwrap(),
                json!({ "kind": "picture", "alias": "Avatar", "inline": false }),
            ))
            .expect("insert picture sdt");
        let sdt_id = rocx_contracts::NodeId(ins.data["sdtId"].as_u64().unwrap());

        let png_bytes: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\nIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82";
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.setContentControlValue").unwrap(),
                json!({
                    "sdtId": sdt_id.0,
                    "kind": "picture",
                    "bytes": png_bytes,
                    "contentType": "image/png",
                    "altText": "Initial Alt"
                }),
            ))
            .expect("populate picture sdt");

        let mut st = ContentControlDialogState::from_session(&session, Some(sdt_id));
        assert_eq!(st.kind, ContentControlDialogKind::Picture);
        assert_eq!(st.picture_alt, "Initial Alt");
        assert!(st.picture_path.is_empty());

        st.picture_alt = "Updated Alt".to_owned();
        let cmds = st.to_commands(cat).expect("picture alt update commands");
        assert!(
            cmds.iter()
                .any(|c| c.command.as_str() == "insert.setContentControlValue"),
            "expected insert.setContentControlValue for standalone picture_alt edit: {cmds:?}"
        );
        for cmd in cmds {
            session.execute_command(cmd).expect("exec alt update");
        }
        let reloaded = ContentControlDialogState::from_session(&session, Some(sdt_id));
        assert_eq!(reloaded.picture_alt, "Updated Alt");
        assert_eq!(
            list_document_content_controls(session.package())
                .iter()
                .find(|c| c.sdt_id == sdt_id)
                .and_then(|c| c.picture_alt.as_deref()),
            Some("Updated Alt")
        );
        assert_eq!(
            session
                .package()
                .raw_parts()
                .keys()
                .filter(|p| p.as_str().starts_with("word/media/"))
                .count(),
            1,
            "standalone picture_alt update must preserve existing media part without re-upload"
        );

        // Clearing picture_alt clears wp:docPr/@descr cleanly without re-picking file.
        let mut cleared = ContentControlDialogState::from_session(&session, Some(sdt_id));
        cleared.picture_alt.clear();
        for cmd in cleared.to_commands(cat).expect("clear picture alt") {
            session.execute_command(cmd).expect("exec clear alt");
        }
        let after_clear = ContentControlDialogState::from_session(&session, Some(sdt_id));
        assert_eq!(after_clear.picture_alt, "");
    }

    #[test]
    fn paragraph_dialog_under_track_changes_skips_unchanged_suppress_auto_hyphens_without_partial_mutations()
     {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Tracked paragraph text" }),
            ))
            .expect("insert text");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.toggleTrackChanges").unwrap(),
                json!({ "enabled": true }),
            ))
            .expect("enable track changes");

        let cat = catalog(Locale::En);
        let mut para = ParagraphDialogState::from_session(&session);
        assert!(
            !para.suppress_auto_hyphens_editable,
            "Don't hyphenate checkbox must be disabled under Track Changes"
        );
        assert!(!para.composer_editable);
        assert_eq!(
            para.initial_suppress_auto_hyphens,
            para.suppress_auto_hyphens
        );
        para.alignment = "center".to_owned();
        para.keep_next = true;
        para.widow_control = false;
        let cmds = para.validate_and_commands(cat).expect("valid para cmds");
        assert!(
            !cmds
                .iter()
                .any(|c| c.command.as_str() == "paragraph.suppressAutoHyphens"),
            "unchanged suppress_auto_hyphens must not emit paragraph.suppressAutoHyphens: {cmds:?}"
        );
        for req in cmds {
            session
                .execute_command(req)
                .expect("paragraph dialog commands must succeed under track changes");
        }
        let reloaded = ParagraphDialogState::from_session(&session);
        assert_eq!(reloaded.alignment, "center");
        assert!(reloaded.keep_next);
        assert!(!reloaded.widow_control);

        // Enforced TrackedChanges documentProtection also disables Don't hyphenate and succeeds.
        let mut prot_session =
            EditorSession::new_blank(SessionConfig::default()).expect("blank prot");
        prot_session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Protected tracked text" }),
            ))
            .expect("insert");
        prot_session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                json!({ "edit": "trackedChanges", "enforced": true }),
            ))
            .expect("protect trackedChanges");
        let mut prot_para = ParagraphDialogState::from_session(&prot_session);
        assert!(!prot_para.suppress_auto_hyphens_editable);
        prot_para.keep_lines = true;
        let prot_cmds = prot_para
            .validate_and_commands(cat)
            .expect("prot para cmds");
        assert!(
            !prot_cmds
                .iter()
                .any(|c| c.command.as_str() == "paragraph.suppressAutoHyphens")
        );
        for req in prot_cmds {
            prot_session
                .execute_command(req)
                .expect("apply under trackedChanges protection");
        }
        assert!(ParagraphDialogState::from_session(&prot_session).keep_lines);

        // When Track Changes is turned off on a clean session, Don't hyphenate is editable and emits only on change.
        let mut clean_session =
            EditorSession::new_blank(SessionConfig::default()).expect("clean blank");
        let mut unlocked = ParagraphDialogState::from_session(&clean_session);
        assert!(unlocked.suppress_auto_hyphens_editable);
        assert!(!unlocked.suppress_auto_hyphens);
        unlocked.suppress_auto_hyphens = true;
        let toggle_cmds = unlocked.validate_and_commands(cat).expect("toggle cmds");
        assert!(
            toggle_cmds
                .iter()
                .any(|c| c.command.as_str() == "paragraph.suppressAutoHyphens")
        );
        for req in toggle_cmds {
            clean_session.execute_command(req).expect("apply toggle");
        }
        assert!(ParagraphDialogState::from_session(&clean_session).suppress_auto_hyphens);
    }

    #[test]
    fn insert_table_options_and_insert_shape_section_roundtrip() {
        let cat = catalog(Locale::En);
        let mut custom_tbl = InsertTableDialogState::from_system(super::MeasurementSystem::Metric);
        custom_tbl.rows_text = "3".to_owned();
        custom_tbl.cols_text = "4".to_owned();
        custom_tbl.size_mode = super::InsertTableSizeMode::FixedWidth;
        custom_tbl.width_pt_text = "400 pt".to_owned();
        custom_tbl.alignment = "center".to_owned();
        custom_tbl.border_preset = super::InsertTableBorderPreset::Box;
        custom_tbl.border_style = "double".to_owned();
        custom_tbl.border_color_hex = "1F4E79".to_owned();
        let custom_cmds = custom_tbl.to_commands(cat).expect("custom table commands");
        assert_eq!(custom_cmds.len(), 2);
        assert_eq!(custom_cmds[0].command.as_str(), "table.insert");
        assert_eq!(
            custom_cmds[0].params["columnWidthsTwips"],
            json!([2000, 2000, 2000, 2000])
        );
        assert_eq!(custom_cmds[1].command.as_str(), "table.advancedProperties");
        assert_eq!(custom_cmds[1].params["alignment"], "center");
        assert_eq!(custom_cmds[1].params["autoFit"], false);
        assert_eq!(custom_cmds[1].params["widthVal"], 8000);
        assert_eq!(custom_cmds[1].params["widthUnit"], "dxa");
        let mut custom_session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        for cmd in custom_cmds {
            custom_session
                .execute_command(cmd)
                .expect("exec custom table cmd");
        }
        let custom_props = TablePropertiesDialogState::from_session(&custom_session);
        assert_eq!(custom_props.table_alignment, "center");
        assert!(!custom_props.auto_fit);

        // Borderless preset emits "none" for all edges.
        custom_tbl.border_preset = super::InsertTableBorderPreset::None;
        let none_cmds = custom_tbl.to_commands(cat).expect("borderless cmds");
        assert_eq!(none_cmds[1].params["borders"][0]["val"], "none");

        // Invalid width rejects cleanly.
        custom_tbl.width_pt_text = "bad".to_owned();
        assert!(custom_tbl.to_commands(cat).is_err());

        // InsertShapeSection defaults based on whether recent shapes exist.
        assert_eq!(
            super::InsertShapeSection::default_for_recent(false),
            super::InsertShapeSection::Category(super::ShapeTemplateCategory::Lines)
        );
        assert_eq!(
            super::InsertShapeSection::default_for_recent(true),
            super::InsertShapeSection::Recent
        );
    }

    #[test]
    fn table_properties_dialog_advanced_tabs_and_alignments_roundtrip() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);
        let ins = InsertTableDialogState {
            rows_text: "2".to_owned(),
            cols_text: "2".to_owned(),
            ..InsertTableDialogState::default()
        };
        session
            .execute_command(ins.to_command(cat).expect("ins cmd"))
            .expect("insert table");

        let mut st = TablePropertiesDialogState::from_session(&session);
        assert!(st.has_table);
        assert_eq!(st.row_ids.len(), 2);
        assert!(!st.wrap_around);
        assert!(st.cell_use_default_margins);
        assert!(st.cell_wrap_text);

        // Mark row, column, cell, and advanced table properties dirty and verify commands execute cleanly.
        st.advanced_table_dirty = true;
        st.auto_fit = false;
        st.wrap_around = true;
        st.alt_title = "Quarterly".to_owned();

        st.row_dirty = true;
        st.row_height_enabled = true;
        st.row_height_text = "24 pt".to_owned();
        st.row_height_rule = "exact".to_owned();
        st.row_allow_break = false;
        st.row_h_align = "right".to_owned();
        st.row_v_align = "center".to_owned();

        st.col_dirty = true;
        st.col_width_text = "144 pt".to_owned();
        st.col_h_align = "center".to_owned();

        st.cell_dirty = true;
        st.cell_use_default_margins = false;
        st.cell_mar_top_text = "4 pt".to_owned();
        st.cell_wrap_text = false;
        st.cell_h_align = "both".to_owned();
        st.cell_valign = "bottom".to_owned();

        let cmds = st.validate_and_commands(cat).expect("advanced table cmds");
        assert!(
            cmds.iter()
                .any(|c| c.command.as_str() == "table.advancedProperties")
        );
        assert!(
            cmds.iter()
                .any(|c| c.command.as_str() == "table.rowProperties")
        );
        assert!(
            cmds.iter()
                .any(|c| c.command.as_str() == "table.columnProperties")
        );
        assert!(
            cmds.iter()
                .any(|c| c.command.as_str() == "table.cellProperties")
        );
        for cmd in cmds {
            session
                .execute_command(cmd)
                .expect("exec advanced table cmd");
        }

        let reloaded = TablePropertiesDialogState::from_session(&session);
        assert!(!reloaded.auto_fit);
        assert!(reloaded.wrap_around);
        assert_eq!(reloaded.alt_title, "Quarterly");
        assert!(!reloaded.cell_use_default_margins);
        assert!(!reloaded.cell_wrap_text);
        assert_eq!(reloaded.cell_h_align, "both");
        assert_eq!(reloaded.cell_valign, "bottom");
    }

    #[test]
    fn smartart_layout_cards_and_toc_level_options_work() {
        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let cards = super::smartart_layout_card_descriptors(cat);
        assert_eq!(cards.len(), 11);
        let mut ids = std::collections::BTreeSet::new();
        for card in &cards {
            assert!(!card.label.is_empty());
            assert!(ids.insert(card.id.as_str()));
        }

        let toc_levels = super::mark_toc_level_options();
        assert_eq!(toc_levels.len(), 9);
        assert_eq!(toc_levels[0], (1, "1".to_owned()));
        assert_eq!(toc_levels[8], (9, "9".to_owned()));
        assert!(super::super::dropdown_scroll_max_height(toc_levels.len()).is_some());
    }

    #[test]
    fn paper_formats_detect_and_default_by_language() {
        use crate::measurement::MeasurementSystem;
        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        assert_eq!(
            super::orientation_icon("portrait"),
            gpui_kit::assets::IconName::RectangleVertical
        );
        assert_eq!(
            super::orientation_icon("landscape"),
            gpui_kit::assets::IconName::RectangleHorizontal
        );

        assert_eq!(
            PageSetupDialogState::default_for_lang("en-US", MeasurementSystem::Imperial).preset,
            "letter"
        );
        assert_eq!(
            PageSetupDialogState::default_for_lang("en", MeasurementSystem::Imperial).preset,
            "letter"
        );
        for lang in [
            "en-GB", "ar", "de-DE", "es-ES", "fr-FR", "he-IL", "hi-IN", "id-ID", "ja-JP", "ko-KR",
            "pl-PL", "pt-BR", "ru-RU", "tr-TR", "zh-CN",
        ] {
            let st = PageSetupDialogState::default_for_lang(lang, MeasurementSystem::Metric);
            assert_eq!(st.preset, "a4", "expected A4 default for {lang}");
        }

        let imperial = PageSetupDialogState::default_for_lang("en-US", MeasurementSystem::Imperial);
        let (ids, labels, selected_idx) = super::paper_format_dropdown_options(&imperial, cat);
        assert_eq!(ids.len(), rocx_store::PAPER_FORMATS.len() + 1);
        assert_eq!(ids[selected_idx], "letter");
        assert!(super::super::dropdown_scroll_max_height(labels.len()).is_some());
        for ((spec, id), label) in rocx_store::PAPER_FORMATS
            .iter()
            .zip(ids.iter())
            .zip(labels.iter())
        {
            assert_eq!(*id, spec.id);
            assert!(!label.starts_with('['));
            assert!(
                label.contains(" × "),
                "missing dimension separator: {label}"
            );
        }

        for locale in rocx_i18n::Locale::ALL {
            let loc_cat = rocx_i18n::catalog(locale);
            let (_, loc_labels, _) = super::paper_format_dropdown_options(&imperial, loc_cat);
            for label in &loc_labels[..rocx_store::PAPER_FORMATS.len()] {
                assert!(
                    label.contains(" × "),
                    "missing dimension separator in {:?}: {label}",
                    locale
                );
                assert_eq!(
                    label.matches('(').count(),
                    1,
                    "expected exactly one '(' in {:?} option label: {label}",
                    locale
                );
                assert!(
                    !label.contains('（'),
                    "unexpected full-width paren in {:?}: {label}",
                    locale
                );
            }
        }

        let mut custom = PageSetupDialogState::default_for_lang("en-GB", MeasurementSystem::Metric);
        custom.select_preset("jisB5");
        assert_eq!(custom.preset, "jisB5");
        let cmds = custom.validate_and_commands(cat).expect("jisB5 command");
        assert_eq!(cmds[0].params["pageWidthTwips"], 10_318);
        assert_eq!(cmds[0].params["pageHeightTwips"], 14_570);

        custom.select_preset("custom");
        let (_, _, custom_idx) = super::paper_format_dropdown_options(&custom, cat);
        assert_eq!(ids[custom_idx], "custom");
    }

    #[test]
    fn insert_shape_preset_swatch_active_and_checkmark_contrast() {
        use gpui_kit::AssetSource as _;
        use gpui_kit::assets::IconName;

        let default_st = super::InsertShapeDialogState::default();
        let active_defaults: Vec<&str> = super::SHAPE_PRESET_COLOR_SWATCHES
            .iter()
            .filter(|sw| super::is_shape_color_preset_active(&default_st, sw))
            .map(|sw| sw.id)
            .collect();
        assert_eq!(active_defaults, vec!["blue"]);

        for swatch in super::SHAPE_PRESET_COLOR_SWATCHES {
            let st = super::InsertShapeDialogState {
                fill_hex: swatch.fill_hex.map(str::to_owned),
                stroke_hex: swatch.stroke_hex.map(str::to_owned),
                ..Default::default()
            };
            let matched: Vec<&str> = super::SHAPE_PRESET_COLOR_SWATCHES
                .iter()
                .filter(|sw| super::is_shape_color_preset_active(&st, sw))
                .map(|sw| sw.id)
                .collect();
            assert_eq!(matched, vec![swatch.id]);
        }

        let no_fill = super::InsertShapeDialogState {
            fill_hex: None,
            ..Default::default()
        };
        assert!(
            super::SHAPE_PRESET_COLOR_SWATCHES
                .iter()
                .all(|sw| !super::is_shape_color_preset_active(&no_fill, sw))
        );

        let no_stroke = super::InsertShapeDialogState {
            stroke_hex: None,
            ..Default::default()
        };
        assert!(
            super::SHAPE_PRESET_COLOR_SWATCHES
                .iter()
                .all(|sw| !super::is_shape_color_preset_active(&no_stroke, sw))
        );

        for swatch in super::SHAPE_PRESET_COLOR_SWATCHES {
            let fill_rgb =
                crate::ui::slot_widgets::parse_rgb_hex_u24(swatch.fill_hex.unwrap_or("FFFFFF"));
            let expected = match swatch.id {
                "yellow" | "lightBlue" | "lightGray" => 0x111827,
                _ => 0xFFFFFF,
            };
            assert_eq!(
                super::swatch_checkmark_rgb(fill_rgb),
                expected,
                "unexpected checkmark contrast for swatch {}",
                swatch.id
            );
        }
        assert_eq!(super::swatch_checkmark_rgb(0x000000), 0xFFFFFF);
        assert_eq!(super::swatch_checkmark_rgb(0xFFFFFF), 0x111827);

        let check_path = crate::branding::lucide_icon_15px_path(IconName::Check);
        let bytes = crate::branding::RocxAssets
            .load(&check_path)
            .expect("load check svg")
            .expect("check svg present");
        let svg = std::str::from_utf8(&bytes).expect("utf8 svg");
        assert!(svg.contains("<svg"));
    }
}
