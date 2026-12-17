//! Find & Replace and Word Count dialog state models and GPUI builders.

use std::collections::BTreeSet;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    Anchor, AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    PathBuilder, SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity, canvas,
    div, point, px, rgb,
};
use rocx_commands::{
    CommandRequest, EditorSession, FindFormatFilter, FindMatch, FindMatchMode, FindScope,
    ReplaceFormatSpec, WordCountStats,
};
use rocx_contracts::CommandId;
use rocx_i18n::{Catalog, catalog};
use rocx_store::{NodeKind, OoxmlElement, OoxmlNode, StyleKind, list_styles};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::measurement::{LengthUnit, MeasurementSystem, eval_length_pt, format_length};
use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::ribbon::jump_selection_to_find_match;
use crate::ui::slot_widgets::{find_match_mode_icon, lucide_15_icon, text_color_swatches};

use super::color_picker::{ColorPickerTarget, parse_hex_rgb, rgb_to_hex};
use super::steppers_previews::{NumericStepperConfig, StepperValueKind, render_numeric_stepper};
use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, cmd_req, dialog_footer_close_only,
    error_banner, fmt_key, form_grid_pair, form_row, input_control, option_pill_with_icon,
    parse_bounded_length_pt, render_checkbox_line, render_dropdown_selector, section_heading,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatBoolField {
    Bold,
    Italic,
    Underline,
    Strike,
}

impl FormatBoolField {
    const fn id_suffix(self) -> &'static str {
        match self {
            Self::Bold => "b",
            Self::Italic => "i",
            Self::Underline => "u",
            Self::Strike => "s",
        }
    }

    const fn label_key(self) -> &'static str {
        match self {
            Self::Bold => "formattingBar.bold",
            Self::Italic => "formattingBar.italic",
            Self::Underline => "formattingBar.underline",
            Self::Strike => "formattingBar.strikethrough",
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::Bold => IconName::Bold,
            Self::Italic => IconName::Italic,
            Self::Underline => IconName::Underline,
            Self::Strike => IconName::Strikethrough,
        }
    }
}

/// Cycles a tri-state formatting toggle across `Any -> On -> Off (crossed out) -> Any`.
#[must_use]
pub(super) const fn cycle_tristate(current: Option<bool>) -> Option<bool> {
    match current {
        None => Some(true),
        Some(true) => Some(false),
        Some(false) => None,
    }
}

fn tristate_tooltip(field: FormatBoolField, state: Option<bool>, cat: &Catalog) -> String {
    let field_label = cat.translate(field.label_key());
    let state_key = match state {
        None => "findReplace.triAny",
        Some(true) => "findReplace.triOn",
        Some(false) => "findReplace.triOff",
    };
    format!("{field_label}: {}", cat.translate(state_key))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FormatTarget {
    Find,
    Replace,
}

impl FormatTarget {
    const fn is_replace(self) -> bool {
        matches!(self, Self::Replace)
    }

    const fn id_prefix(self) -> &'static str {
        match self {
            Self::Find => "fr-fmt",
            Self::Replace => "fr-repfmt",
        }
    }

    const fn size_input_key(self) -> &'static str {
        match self {
            Self::Find => "find.fmt_size",
            Self::Replace => "find.rep_size",
        }
    }

    const fn color_input_key(self) -> &'static str {
        match self {
            Self::Find => "find.fmt_color",
            Self::Replace => "find.rep_color",
        }
    }

    const fn color_picker_id(self) -> &'static str {
        match self {
            Self::Find => "fr-find-color-dd",
            Self::Replace => "fr-rep-color-dd",
        }
    }

    const fn heading_key(self) -> &'static str {
        match self {
            Self::Find => "findReplace.findFormat",
            Self::Replace => "findReplace.replaceFormat",
        }
    }

    const fn para_style_scroll_id(self) -> &'static str {
        match self {
            Self::Find => "fr-fmt-ps-scroll",
            Self::Replace => "fr-repfmt-ps-scroll",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FindReplaceDialogState {
    pub replace_mode: bool,
    pub find_text: String,
    pub replace_text: String,
    pub match_case: bool,
    pub whole_word: bool,
    pub wrap: bool,
    pub match_mode: FindMatchMode,
    pub scope: FindScope,
    pub comment_author: String,
    pub show_format_options: bool,
    pub find_format: FindFormatFilter,
    pub replace_format: ReplaceFormatSpec,
    pub find_font_family_text: String,
    pub find_font_size_text: String,
    pub find_color_text: String,
    pub replace_font_family_text: String,
    pub replace_font_size_text: String,
    pub replace_color_text: String,
    pub available_para_styles: Vec<(String, String)>,
    pub matches: Vec<FindMatch>,
    pub current_index: Option<usize>,
    pub truncated: bool,
    pub status_message: Option<String>,
    pub error_message: Option<String>,
}

impl Default for FindReplaceDialogState {
    fn default() -> Self {
        Self {
            replace_mode: false,
            find_text: String::new(),
            replace_text: String::new(),
            match_case: false,
            whole_word: false,
            wrap: true,
            match_mode: FindMatchMode::Literal,
            scope: FindScope::ActiveStory,
            comment_author: String::new(),
            show_format_options: false,
            find_format: FindFormatFilter::default(),
            replace_format: ReplaceFormatSpec::default(),
            find_font_family_text: String::new(),
            find_font_size_text: String::new(),
            find_color_text: String::new(),
            replace_font_family_text: String::new(),
            replace_font_size_text: String::new(),
            replace_color_text: String::new(),
            available_para_styles: vec![("Normal".to_owned(), "Normal".to_owned())],
            matches: Vec::new(),
            current_index: None,
            truncated: false,
            status_message: None,
            error_message: None,
        }
    }
}

const fn match_mode_wire(mode: FindMatchMode) -> &'static str {
    match mode {
        FindMatchMode::Literal => "literal",
        FindMatchMode::Regex => "regex",
        FindMatchMode::Wildcard => "wildcard",
    }
}

const fn scope_wire(scope: FindScope) -> &'static str {
    match scope {
        FindScope::ActiveStory => "activeStory",
        FindScope::AllStories => "allStories",
        FindScope::Comments => "comments",
        FindScope::DocumentAndComments => "documentAndComments",
    }
}

fn serialize_non_empty_spec<T: Serialize>(spec: &T) -> Option<Value> {
    let Value::Object(map) = serde_json::to_value(spec).ok()? else {
        return None;
    };
    let filtered: Map<String, Value> = map.into_iter().filter(|(_, val)| !val.is_null()).collect();
    if filtered.is_empty() {
        None
    } else {
        Some(Value::Object(filtered))
    }
}

fn trimmed_non_empty(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn parse_opt_font_size_pt_silent(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    eval_length_pt(trimmed, LengthUnit::Pt)
        .ok()
        .filter(|pt| pt.is_finite() && (1.0..=1638.0).contains(pt))
}

fn parse_opt_color_silent(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("auto") {
        return Some("auto".to_owned());
    }
    super::color_picker::parse_hex_rgb(trimmed)
        .map(|(r, g, b)| super::color_picker::rgb_to_hex(r, g, b))
}

fn parse_opt_font_size_pt(raw: &str, cat: &Catalog) -> Result<Option<f64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    parse_bounded_length_pt(trimmed, LengthUnit::Pt, 1.0, 1638.0, cat).map(Some)
}

fn parse_opt_color(raw: &str, cat: &Catalog) -> Result<Option<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    super::normalize_hex_or_auto(trimmed, true, cat)
}

const REGEX_QUERY_HELPERS: &[&str] = &[r"\d+", r"\w+", "^", "$", "(...)"];
const WILDCARD_QUERY_HELPERS: &[&str] = &["*", "?", "<*>", "[a-z]", "(...)"];

fn syntax_query_helpers(mode: FindMatchMode) -> &'static [&'static str] {
    match mode {
        FindMatchMode::Literal => &[],
        FindMatchMode::Regex => REGEX_QUERY_HELPERS,
        FindMatchMode::Wildcard => WILDCARD_QUERY_HELPERS,
    }
}

fn syntax_replace_helper(mode: FindMatchMode) -> Option<&'static str> {
    match mode {
        FindMatchMode::Literal => None,
        FindMatchMode::Regex => Some("$1"),
        FindMatchMode::Wildcard => Some(r"\1"),
    }
}

fn append_syntax_token(buf: &mut String, token: &str) {
    let normalized = if token == "(...)" { "()" } else { token };
    buf.push_str(normalized);
}

fn same_find_match(a: &FindMatch, b: &FindMatch) -> bool {
    a.part_id == b.part_id
        && a.paragraph_id == b.paragraph_id
        && a.start_utf16 == b.start_utf16
        && a.end_utf16 == b.end_utf16
        && a.comment_id == b.comment_id
}

impl FindReplaceDialogState {
    #[must_use]
    pub fn new(replace_mode: bool) -> Self {
        Self {
            replace_mode,
            ..Self::default()
        }
    }

    pub fn invalidate_matches(&mut self) {
        self.matches.clear();
        self.current_index = None;
        self.truncated = false;
        self.error_message = None;
    }

    pub fn prepare_for_dialog_open(&mut self, replace: bool, session: &EditorSession) {
        self.replace_mode = replace;
        self.invalidate_matches();
        self.status_message = None;
        self.refresh_para_styles(session);
        self.sync_texts_from_formats_if_empty();
    }

    #[must_use]
    pub fn current_match(&self) -> Option<&FindMatch> {
        self.current_index.and_then(|idx| self.matches.get(idx))
    }

    pub fn set_match_mode(&mut self, mode: FindMatchMode) {
        if self.match_mode != mode {
            self.match_mode = mode;
            self.invalidate_matches();
        }
    }

    pub fn set_scope(&mut self, scope: FindScope) {
        if self.scope != scope {
            self.scope = scope;
            self.invalidate_matches();
        }
    }

    pub fn insert_query_token(&mut self, token: &str) {
        append_syntax_token(&mut self.find_text, token);
        self.invalidate_matches();
    }

    pub fn insert_replace_token(&mut self, token: &str) {
        append_syntax_token(&mut self.replace_text, token);
    }

    pub fn set_find_font_family_text(&mut self, text: String) {
        self.find_format.font_family = trimmed_non_empty(&text);
        self.find_font_family_text = text;
        self.invalidate_matches();
    }

    pub fn set_find_font_size_text(&mut self, text: String) {
        self.find_format.font_size_pt = parse_opt_font_size_pt_silent(&text);
        self.find_font_size_text = text;
        self.invalidate_matches();
    }

    pub fn set_find_color_text(&mut self, text: String) {
        self.find_format.color_hex = parse_opt_color_silent(&text);
        self.find_color_text = text;
        self.invalidate_matches();
    }

    pub fn set_replace_font_family_text(&mut self, text: String) {
        self.replace_format.font_family = trimmed_non_empty(&text);
        self.replace_font_family_text = text;
    }

    pub fn set_replace_font_size_text(&mut self, text: String) {
        self.replace_format.font_size_pt = parse_opt_font_size_pt_silent(&text);
        self.replace_font_size_text = text;
    }

    pub fn set_replace_color_text(&mut self, text: String) {
        self.replace_format.color_hex = parse_opt_color_silent(&text);
        self.replace_color_text = text;
    }

    pub fn clear_format_filters(&mut self) {
        self.find_format = FindFormatFilter::default();
        self.replace_format = ReplaceFormatSpec::default();
        self.find_font_family_text.clear();
        self.find_font_size_text.clear();
        self.find_color_text.clear();
        self.replace_font_family_text.clear();
        self.replace_font_size_text.clear();
        self.replace_color_text.clear();
        self.invalidate_matches();
    }

    #[must_use]
    pub fn has_any_format_criteria(&self) -> bool {
        !self.find_format.is_empty()
            || !self.replace_format.is_empty()
            || !self.find_font_family_text.is_empty()
            || !self.find_font_size_text.is_empty()
            || !self.find_color_text.is_empty()
            || !self.replace_font_family_text.is_empty()
            || !self.replace_font_size_text.is_empty()
            || !self.replace_color_text.is_empty()
    }

    #[must_use]
    pub fn get_format_flag(&self, is_replace: bool, field: FormatBoolField) -> Option<bool> {
        if is_replace {
            match field {
                FormatBoolField::Bold => self.replace_format.bold,
                FormatBoolField::Italic => self.replace_format.italic,
                FormatBoolField::Underline => self.replace_format.underline,
                FormatBoolField::Strike => self.replace_format.strike,
            }
        } else {
            match field {
                FormatBoolField::Bold => self.find_format.bold,
                FormatBoolField::Italic => self.find_format.italic,
                FormatBoolField::Underline => self.find_format.underline,
                FormatBoolField::Strike => self.find_format.strike,
            }
        }
    }

    pub fn set_format_flag(&mut self, is_replace: bool, field: FormatBoolField, val: Option<bool>) {
        if is_replace {
            match field {
                FormatBoolField::Bold => self.replace_format.bold = val,
                FormatBoolField::Italic => self.replace_format.italic = val,
                FormatBoolField::Underline => self.replace_format.underline = val,
                FormatBoolField::Strike => self.replace_format.strike = val,
            }
        } else {
            match field {
                FormatBoolField::Bold => self.find_format.bold = val,
                FormatBoolField::Italic => self.find_format.italic = val,
                FormatBoolField::Underline => self.find_format.underline = val,
                FormatBoolField::Strike => self.find_format.strike = val,
            }
            self.invalidate_matches();
        }
    }

    #[must_use]
    pub fn format_para_style(&self, is_replace: bool) -> Option<&str> {
        if is_replace {
            self.replace_format.para_style_id.as_deref()
        } else {
            self.find_format.para_style_id.as_deref().or_else(|| {
                self.find_format
                    .para_style_ids
                    .as_ref()
                    .and_then(|ids| (ids.len() == 1).then(|| ids[0].as_str()))
            })
        }
    }

    #[must_use]
    pub fn is_find_para_style_selected(&self, style_id: &str) -> bool {
        self.find_format.para_style_id.as_deref() == Some(style_id)
            || self
                .find_format
                .para_style_ids
                .as_ref()
                .is_some_and(|ids| ids.iter().any(|id| id == style_id))
    }

    #[must_use]
    pub fn has_find_para_style_filter(&self) -> bool {
        self.find_format.para_style_id.is_some()
            || self
                .find_format
                .para_style_ids
                .as_ref()
                .is_some_and(|ids| !ids.is_empty())
    }

    pub fn clear_find_para_styles(&mut self) {
        self.find_format.para_style_id = None;
        self.find_format.para_style_ids = None;
        self.invalidate_matches();
    }

    pub fn toggle_find_para_style(&mut self, style_id: String) {
        let mut selected: BTreeSet<String> = self
            .find_format
            .para_style_ids
            .take()
            .unwrap_or_default()
            .into_iter()
            .collect();
        if let Some(single) = self.find_format.para_style_id.take() {
            selected.insert(single);
        }
        if !selected.remove(&style_id) {
            selected.insert(style_id);
        }
        self.find_format.para_style_ids = if selected.is_empty() {
            None
        } else {
            Some(selected.into_iter().collect())
        };
        self.invalidate_matches();
    }

    pub fn set_format_para_style(&mut self, is_replace: bool, style_id: Option<String>) {
        if is_replace {
            self.replace_format.para_style_id = style_id;
        } else {
            self.find_format.para_style_id = style_id;
            self.find_format.para_style_ids = None;
            self.invalidate_matches();
        }
    }

    pub fn refresh_para_styles(&mut self, session: &EditorSession) {
        let mut defs = list_styles(session.package());
        defs.sort_by(|a, b| {
            a.ui_priority
                .unwrap_or(999)
                .cmp(&b.ui_priority.unwrap_or(999))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.style_id.cmp(&b.style_id))
        });
        let mut seen = BTreeSet::new();
        let mut styles: Vec<(String, String)> = defs
            .into_iter()
            .filter(|def| def.kind == StyleKind::Paragraph)
            .filter_map(|def| {
                if !seen.insert(def.style_id.clone()) {
                    return None;
                }
                let display = if def.name.trim().is_empty() {
                    def.style_id.clone()
                } else {
                    def.name
                };
                Some((def.style_id, display))
            })
            .collect();
        collect_body_para_style_ids(&session.package().main_part().root, &mut seen, &mut styles);
        self.available_para_styles = if styles.is_empty() {
            vec![("Normal".to_owned(), "Normal".to_owned())]
        } else {
            styles
        };
    }

    pub fn sync_texts_from_formats_if_empty(&mut self) {
        if self.find_font_family_text.trim().is_empty()
            && let Some(ref fam) = self.find_format.font_family
        {
            self.find_font_family_text = fam.clone();
        }
        if self.find_font_size_text.trim().is_empty()
            && let Some(sz) = self.find_format.font_size_pt
        {
            self.find_font_size_text = format_length(sz, LengthUnit::Pt);
        }
        if self.find_color_text.trim().is_empty()
            && let Some(ref color) = self.find_format.color_hex
        {
            self.find_color_text = color.clone();
        }
        if self.replace_font_family_text.trim().is_empty()
            && let Some(ref fam) = self.replace_format.font_family
        {
            self.replace_font_family_text = fam.clone();
        }
        if self.replace_font_size_text.trim().is_empty()
            && let Some(sz) = self.replace_format.font_size_pt
        {
            self.replace_font_size_text = format_length(sz, LengthUnit::Pt);
        }
        if self.replace_color_text.trim().is_empty()
            && let Some(ref color) = self.replace_format.color_hex
        {
            self.replace_color_text = color.clone();
        }
    }

    pub fn validate_format_inputs(&mut self, cat: &Catalog) -> Result<(), String> {
        if !self.find_font_family_text.trim().is_empty() {
            self.find_format.font_family = trimmed_non_empty(&self.find_font_family_text);
        }
        if !self.find_font_size_text.trim().is_empty() {
            match parse_opt_font_size_pt(&self.find_font_size_text, cat) {
                Ok(sz) => self.find_format.font_size_pt = sz,
                Err(err) => {
                    self.error_message = Some(err.clone());
                    return Err(err);
                }
            }
        }
        if !self.find_color_text.trim().is_empty() {
            match parse_opt_color(&self.find_color_text, cat) {
                Ok(col) => self.find_format.color_hex = col,
                Err(err) => {
                    self.error_message = Some(err.clone());
                    return Err(err);
                }
            }
        }
        if self.replace_mode {
            self.validate_replace_format_inputs(cat)?;
        }
        Ok(())
    }

    fn validate_replace_format_inputs(&mut self, cat: &Catalog) -> Result<(), String> {
        if !self.replace_font_family_text.trim().is_empty() {
            self.replace_format.font_family = trimmed_non_empty(&self.replace_font_family_text);
        }
        if !self.replace_font_size_text.trim().is_empty() {
            match parse_opt_font_size_pt(&self.replace_font_size_text, cat) {
                Ok(sz) => self.replace_format.font_size_pt = sz,
                Err(err) => {
                    self.error_message = Some(err.clone());
                    return Err(err);
                }
            }
        }
        if !self.replace_color_text.trim().is_empty() {
            match parse_opt_color(&self.replace_color_text, cat) {
                Ok(col) => self.replace_format.color_hex = col,
                Err(err) => {
                    self.error_message = Some(err.clone());
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn format_summary_chips(&self, cat: &Catalog) -> Vec<String> {
        let mut chips = Vec::new();
        let find_prefix = cat.translate("findReplace.findTab");
        push_spec_chips(
            &find_prefix,
            &SpecChipSource {
                bold: self.find_format.bold,
                italic: self.find_format.italic,
                underline: self.find_format.underline,
                strike: self.find_format.strike,
                font_family: self.find_format.font_family.as_deref(),
                font_size_pt: self.find_format.font_size_pt,
                color_hex: self.find_format.color_hex.as_deref(),
                para_style_id: self.find_format.para_style_id.as_deref(),
                para_style_ids: self.find_format.para_style_ids.as_deref(),
            },
            &self.available_para_styles,
            cat,
            &mut chips,
        );
        if self.replace_mode {
            let rep_prefix = cat.translate("findReplace.replaceTab");
            push_spec_chips(
                &rep_prefix,
                &SpecChipSource {
                    bold: self.replace_format.bold,
                    italic: self.replace_format.italic,
                    underline: self.replace_format.underline,
                    strike: self.replace_format.strike,
                    font_family: self.replace_format.font_family.as_deref(),
                    font_size_pt: self.replace_format.font_size_pt,
                    color_hex: self.replace_format.color_hex.as_deref(),
                    para_style_id: self.replace_format.para_style_id.as_deref(),
                    para_style_ids: None,
                },
                &self.available_para_styles,
                cat,
                &mut chips,
            );
        }
        chips
    }

    fn insert_common_options(&self, map: &mut Map<String, Value>) {
        map.insert("query".to_owned(), json!(self.find_text));
        map.insert("matchCase".to_owned(), json!(self.match_case));
        map.insert("wholeWord".to_owned(), json!(self.whole_word));
        map.insert("wrap".to_owned(), json!(self.wrap));
        map.insert(
            "matchMode".to_owned(),
            json!(match_mode_wire(self.match_mode)),
        );
        map.insert("scope".to_owned(), json!(scope_wire(self.scope)));
        if let Some(fmt_val) = serialize_non_empty_spec(&self.find_format) {
            map.insert("findFormat".to_owned(), fmt_val);
        }
        if matches!(
            self.scope,
            FindScope::Comments | FindScope::DocumentAndComments
        ) && let Some(author) = trimmed_non_empty(&self.comment_author)
        {
            map.insert("commentAuthor".to_owned(), json!(author));
        }
    }

    #[must_use]
    pub fn build_find_command(&self) -> CommandRequest {
        let mut map = Map::new();
        self.insert_common_options(&mut map);
        map.insert("selectMatch".to_owned(), json!(true));
        cmd_req("doc.find", Value::Object(map))
    }

    #[must_use]
    pub fn build_replace_command(&self) -> CommandRequest {
        let mut map = Map::new();
        self.insert_common_options(&mut map);
        map.insert("replacement".to_owned(), json!(self.replace_text));
        map.insert("selectNext".to_owned(), json!(true));
        if let Some(rep_val) = serialize_non_empty_spec(&self.replace_format) {
            map.insert("replaceFormat".to_owned(), rep_val);
        }
        cmd_req("doc.replace", Value::Object(map))
    }

    #[must_use]
    pub fn build_replace_all_command(&self) -> CommandRequest {
        let mut map = Map::new();
        self.insert_common_options(&mut map);
        map.insert("replacement".to_owned(), json!(self.replace_text));
        if let Some(rep_val) = serialize_non_empty_spec(&self.replace_format) {
            map.insert("replaceFormat".to_owned(), rep_val);
        }
        cmd_req("doc.replaceAll", Value::Object(map))
    }

    pub fn execute_find(
        &mut self,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<usize, String> {
        self.error_message = None;
        self.validate_format_inputs(cat)?;
        let out = match session.execute_command(self.build_find_command()) {
            Ok(out) => out,
            Err(err) => {
                let msg = err.to_string();
                self.matches.clear();
                self.current_index = None;
                self.truncated = false;
                self.error_message = Some(msg.clone());
                return Err(msg);
            }
        };
        self.matches = out
            .data
            .get("matches")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        self.truncated = out
            .data
            .get("truncated")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let cur_match: Option<FindMatch> = out
            .data
            .get("currentMatch")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok());
        self.current_index = cur_match
            .as_ref()
            .and_then(|cm| self.matches.iter().position(|m| same_find_match(m, cm)));
        if let Some(ref cm) = cur_match
            && cm.comment_id.is_some()
        {
            jump_selection_to_find_match(session, cm).map_err(|e| e.to_string())?;
        }
        if self.current_index.is_none() && !self.matches.is_empty() {
            self.current_index = Some(0);
        }
        self.update_match_status(cat);
        Ok(self.matches.len())
    }

    pub fn step_match(
        &mut self,
        session: &mut EditorSession,
        forward: bool,
        cat: &Catalog,
    ) -> Result<(), String> {
        if self.matches.is_empty() {
            let _ = self.execute_find(session, cat)?;
            return Ok(());
        }
        let len = self.matches.len();
        let next_idx = match (self.current_index, forward) {
            (None, true) => 0,
            (None, false) => len - 1,
            (Some(cur), true) => {
                if cur + 1 < len {
                    cur + 1
                } else if self.wrap {
                    0
                } else {
                    cur
                }
            }
            (Some(cur), false) => {
                if cur > 0 {
                    cur - 1
                } else if self.wrap {
                    len - 1
                } else {
                    0
                }
            }
        };
        if let Some(target) = self.matches.get(next_idx) {
            jump_selection_to_find_match(session, target).map_err(|e| e.to_string())?;
        }
        self.current_index = Some(next_idx);
        self.update_match_status(cat);
        Ok(())
    }

    pub fn execute_replace(
        &mut self,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<bool, String> {
        self.error_message = None;
        self.validate_format_inputs(cat)?;
        let out = match session.execute_command(self.build_replace_command()) {
            Ok(out) => out,
            Err(err) => {
                let msg = err.to_string();
                self.error_message = Some(msg.clone());
                return Err(msg);
            }
        };
        let replaced = out
            .data
            .get("replaced")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let _ = self.execute_find(session, cat);
        if replaced && self.matches.is_empty() {
            self.status_message = Some(cat.translate("findReplace.replacedOne"));
        }
        Ok(replaced)
    }

    pub fn execute_replace_all(
        &mut self,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<usize, String> {
        self.error_message = None;
        self.validate_format_inputs(cat)?;
        let out = match session.execute_command(self.build_replace_all_command()) {
            Ok(out) => out,
            Err(err) => {
                let msg = err.to_string();
                self.error_message = Some(msg.clone());
                return Err(msg);
            }
        };
        let count = out
            .data
            .get("replacedCount")
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        self.matches.clear();
        self.current_index = None;
        self.truncated = false;
        self.status_message = Some(fmt_key(
            cat,
            "findReplace.replacedAll",
            &[("count", &count.to_string())],
        ));
        Ok(count)
    }

    fn update_match_status(&mut self, cat: &Catalog) {
        if self.matches.is_empty() {
            self.status_message = Some(cat.translate("navigation.find.noResults"));
            return;
        }
        let cur = self.current_index.unwrap_or(0) + 1;
        let key = if self.truncated {
            "navigation.find.counterTruncated"
        } else {
            "navigation.find.counter"
        };
        let cur_s = cur.to_string();
        let tot_s = self.matches.len().to_string();
        self.status_message = Some(fmt_key(cat, key, &[("current", &cur_s), ("total", &tot_s)]));
    }
}

struct SpecChipSource<'a> {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    font_family: Option<&'a str>,
    font_size_pt: Option<f64>,
    color_hex: Option<&'a str>,
    para_style_id: Option<&'a str>,
    para_style_ids: Option<&'a [String]>,
}

fn collect_body_para_style_ids(
    elem: &OoxmlElement,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<(String, String)>,
) {
    if elem.kind == NodeKind::Paragraph
        && let Some(p_pr) = elem
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        && let Some(p_style) = p_pr
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pStyle")))
        && let Some(val) = p_style.wml_attr("val")
        && !val.is_empty()
        && seen.insert(val.to_owned())
    {
        out.push((val.to_owned(), val.to_owned()));
    }
    for child in &elem.children {
        if let OoxmlNode::Element(el) = child {
            collect_body_para_style_ids(el, seen, out);
        }
    }
}

fn push_spec_chips(
    prefix: &str,
    src: &SpecChipSource<'_>,
    styles: &[(String, String)],
    cat: &Catalog,
    out: &mut Vec<String>,
) {
    push_bool_chip(
        prefix,
        src.bold,
        "formattingBar.bold",
        "revisions.formattingDetails.notBold",
        cat,
        out,
    );
    push_bool_chip(
        prefix,
        src.italic,
        "formattingBar.italic",
        "revisions.formattingDetails.notItalic",
        cat,
        out,
    );
    push_bool_chip(
        prefix,
        src.underline,
        "formattingBar.underline",
        "findReplace.notUnderlined",
        cat,
        out,
    );
    push_bool_chip(
        prefix,
        src.strike,
        "formattingBar.strikethrough",
        "revisions.formattingDetails.notStrike",
        cat,
        out,
    );
    if let Some(fam) = src.font_family {
        out.push(format!("{prefix}: {fam}"));
    }
    if let Some(sz) = src.font_size_pt {
        out.push(format!("{prefix}: {}", format_length(sz, LengthUnit::Pt)));
    }
    if let Some(col) = src.color_hex {
        let label = if col.eq_ignore_ascii_case("auto") {
            cat.translate("revisions.formattingDetails.auto")
        } else {
            format!("#{col}")
        };
        out.push(format!("{prefix}: {label}"));
    }
    if let Some(pid) = src.para_style_id {
        let display = styles
            .iter()
            .find(|(id, _)| id == pid)
            .map_or(pid, |(_, name)| name.as_str());
        out.push(format!("{prefix}: {display}"));
    }
    if let Some(pids) = src.para_style_ids {
        for pid in pids {
            if src.para_style_id == Some(pid.as_str()) {
                continue;
            }
            let display = styles
                .iter()
                .find(|(id, _)| id == pid)
                .map_or(pid.as_str(), |(_, name)| name.as_str());
            out.push(format!("{prefix}: {display}"));
        }
    }
}

fn push_bool_chip(
    prefix: &str,
    val: Option<bool>,
    on_key: &str,
    off_key: &str,
    cat: &Catalog,
    out: &mut Vec<String>,
) {
    match val {
        Some(true) => out.push(format!("{prefix}: {}", cat.translate(on_key))),
        Some(false) => out.push(format!("{prefix}: {}", cat.translate(off_key))),
        None => {}
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WordCountDialogState {
    pub stats: WordCountStats,
    pub include_footnotes_endnotes: bool,
}

impl Default for WordCountDialogState {
    fn default() -> Self {
        Self {
            stats: WordCountStats::default(),
            include_footnotes_endnotes: true,
        }
    }
}

impl WordCountDialogState {
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> WordCountStats {
        Self::from_session_with_options(session, true)
    }

    #[must_use]
    pub fn from_session_with_options(
        session: &mut EditorSession,
        include_footnotes_endnotes: bool,
    ) -> WordCountStats {
        let Ok(cmd_id) = CommandId::new("doc.wordCount") else {
            return WordCountStats::default();
        };
        session
            .execute_command(CommandRequest::new(
                cmd_id,
                json!({ "includeNotes": include_footnotes_endnotes }),
            ))
            .ok()
            .and_then(|out| serde_json::from_value(out.data).ok())
            .unwrap_or_default()
    }

    pub fn refresh(&mut self, session: &mut EditorSession) {
        self.stats = Self::from_session_with_options(session, self.include_footnotes_endnotes);
    }

    pub fn set_include_footnotes_endnotes(&mut self, session: &mut EditorSession, include: bool) {
        self.include_footnotes_endnotes = include;
        self.refresh(session);
    }
}

pub(crate) fn sync_find_dialog_hit_in_workspace(
    view: &mut AppWorkspaceView,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    if let Some(hit) = view.dialog_host.find_replace.current_match().cloned() {
        if let Some(cid) = hit.comment_id.as_deref() {
            view.select_comment_and_open_pane(cid, cx);
            return;
        }
        if let Some(layout) = view.state.session.cached_layout().cloned()
            && let Ok(rects) = view.state.session.selection_rects()
            && let Some(first) = rects.first()
        {
            view.scroll_to_page_index(&layout, first.page_index);
        }
    }
}

pub(super) fn record_find_replace_history(ws: &mut AppWorkspaceView, include_replace: bool) {
    let query = ws.dialog_host.find_replace.find_text.clone();
    let mut changed = ws.state.settings.record_recent_find_query(&query);
    if include_replace {
        let replacement = ws.dialog_host.find_replace.replace_text.clone();
        changed |= ws.state.settings.record_recent_replace_value(&replacement);
    }
    if changed {
        let _ = ws.state.sync_and_persist_settings();
    }
}

struct HistoryInputSpec<'a> {
    input_key: &'static str,
    dropdown_id: &'static str,
    entries: &'a [String],
    current_value: &'a str,
    is_replace: bool,
}

fn build_history_input_row(
    spec: HistoryInputSpec<'_>,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let input = div()
        .flex_1()
        .min_w_0()
        .child(super::input_control_full_width(
            &ws.dialog_host,
            spec.input_key,
        ));
    let recent_tip = cat.translate("dialogs.insertSymbol.recentHeading");
    let trigger = Button::new(spec.dropdown_id)
        .outline()
        .h(gpui_kit::rems(2.45))
        .px_2()
        .flex_shrink_0()
        .icon(lucide_15_icon(IconName::ChevronDown))
        .tooltip(recent_tip);

    let dropdown = if spec.entries.is_empty() {
        trigger.disabled(true).into_any_element()
    } else {
        let items = spec.entries.to_vec();
        let current = spec.current_value.to_owned();
        let input_key = spec.input_key;
        let is_replace = spec.is_replace;
        trigger
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu: PopupMenu, _, _| {
                menu = menu.scrollable(true).max_h(px(260.0));
                for entry in items.iter().cloned() {
                    let w = weak.clone();
                    let checked = current == entry;
                    let next_val = entry.clone();
                    menu = menu.item(PopupMenuItem::new(entry).checked(checked).on_click(
                        move |_, window, app| {
                            let _ = w.update(app, |view, cx| {
                                if is_replace {
                                    view.dialog_host.find_replace.replace_text = next_val.clone();
                                } else {
                                    view.dialog_host.find_replace.find_text = next_val.clone();
                                    view.dialog_host.find_replace.invalidate_matches();
                                }
                                view.dialog_host
                                    .set_input_text(input_key, &next_val, window, cx);
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            })
            .into_any_element()
    };

    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_1()
        .child(input)
        .child(dropdown)
        .into_any_element()
}

pub(super) fn build_find_replace_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.find_replace;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.push(build_mode_tabs(
        st.replace_mode,
        st.status_message.as_deref(),
        weak.clone(),
        cat,
        cx,
    ));
    let mut tab_body = Vec::new();
    tab_body.extend(error_banner(st.error_message.as_deref(), cx));
    tab_body.push(form_row(
        cat.translate("findReplace.findWhat"),
        build_history_input_row(
            HistoryInputSpec {
                input_key: "find.query",
                dropdown_id: "fr-find-history-dd",
                entries: &ws.state.settings.recent_find_queries,
                current_value: &st.find_text,
                is_replace: false,
            },
            ws,
            weak.clone(),
            cat,
            cx,
        ),
        cx,
    ));
    if let Some(strip) = build_query_syntax_strip(st.match_mode, weak.clone(), cat, cx) {
        tab_body.push(strip);
    }
    if st.replace_mode {
        tab_body.push(form_row(
            cat.translate("findReplace.replaceWith"),
            build_history_input_row(
                HistoryInputSpec {
                    input_key: "find.replace",
                    dropdown_id: "fr-rep-history-dd",
                    entries: &ws.state.settings.recent_replace_values,
                    current_value: &st.replace_text,
                    is_replace: true,
                },
                ws,
                weak.clone(),
                cat,
                cx,
            ),
            cx,
        ));
        if let Some(strip) = build_replace_syntax_strip(st.match_mode, weak.clone(), cat, cx) {
            tab_body.push(strip);
        }
    }

    let show_comments_scope = ws
        .state
        .chrome
        .feature_visibility
        .is_enabled(crate::feature_groups::FeatureGroup::Reviewing);
    let (effective_scope, visible_scopes) =
        effective_find_scope_and_options(st.scope, show_comments_scope);
    tab_body.push(build_match_mode_row(st.match_mode, weak.clone(), cat, cx));
    tab_body.push(build_option_checkboxes(st, weak.clone(), cat, cx));
    tab_body.push(build_scope_row(
        effective_scope,
        &visible_scopes,
        weak.clone(),
        cat,
        cx,
    ));
    if show_comments_scope
        && matches!(
            effective_scope,
            FindScope::Comments | FindScope::DocumentAndComments
        )
    {
        tab_body.push(form_row(
            cat.translate("findReplace.commentAuthor"),
            input_control(host, "find.comment_author", 260.0),
            cx,
        ));
    }

    tab_body.push(build_format_toggle_header(st, weak.clone(), cat, cx));
    let chips = st.format_summary_chips(cat);
    if !chips.is_empty() {
        tab_body.push(build_format_chips_row(&chips, cx));
    }
    if st.show_format_options {
        let find_section = build_format_spec_section(FormatTarget::Find, ws, weak.clone(), cat, cx);
        if st.replace_mode {
            let replace_section =
                build_format_spec_section(FormatTarget::Replace, ws, weak.clone(), cat, cx);
            tab_body.push(form_grid_pair(find_section, replace_section, cx));
        } else {
            tab_body.push(find_section);
        }
    }
    let scroll_panel = div()
        .id("fr-tab-scroll-panel")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .overflow_y_scrollbar()
        .pl(px(3.0))
        .pt(px(2.0))
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .child(v_flex().w_full().min_w_0().gap_1p5().children(tab_body))
        .into_any_element();
    body.push(scroll_panel);
    body.push(build_find_replace_action_row(
        st.replace_mode,
        weak.clone(),
        cat,
        cx,
    ));

    let footer = super::dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

fn build_mode_tabs(
    replace_mode: bool,
    status_message: Option<&str>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_find = weak.clone();
    let w_rep = weak;
    let tabs = h_flex()
        .flex_row_dir(cx)
        .gap_2p5()
        .child(
            option_pill_with_icon(
                "fr-tab-find",
                IconName::Search,
                cat.translate("findReplace.findTab"),
                !replace_mode,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_find.update(app, |view, cx| {
                    view.dialog_host.find_replace.replace_mode = false;
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                "fr-tab-rep",
                IconName::Replace,
                cat.translate("findReplace.replaceTab"),
                replace_mode,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_rep.update(app, |view, cx| {
                    view.dialog_host.find_replace.replace_mode = true;
                    cx.notify();
                });
            }),
        );
    let mut row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .items_center()
        .justify_between()
        .gap_3()
        .child(tabs);
    if let Some(msg) = status_message {
        row = row.child(
            div()
                .px_2p5()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(msg.to_owned()),
        );
    }
    row.into_any_element()
}

fn build_query_syntax_strip(
    mode: FindMatchMode,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Option<AnyElement> {
    let tokens = syntax_query_helpers(mode);
    if tokens.is_empty() {
        return None;
    }
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (idx, &tok) in tokens.iter().enumerate() {
        let w = weak.clone();
        row = row.child(
            Button::new(SharedString::from(format!("fr-syn-q-{idx}")))
                .xsmall()
                .outline()
                .label(tok)
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.find_replace.insert_query_token(tok);
                        let next = view.dialog_host.find_replace.find_text.clone();
                        view.dialog_host
                            .set_input_text("find.query", &next, window, cx);
                        cx.notify();
                    });
                }),
        );
    }
    Some(form_row(
        cat.translate("findReplace.syntaxHelpers"),
        row,
        cx,
    ))
}

fn build_replace_syntax_strip(
    mode: FindMatchMode,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Option<AnyElement> {
    let tok = syntax_replace_helper(mode)?;
    let row = h_flex().flex_row_dir(cx).gap_1p5().child(
        Button::new("fr-syn-rep-0")
            .xsmall()
            .outline()
            .label(tok)
            .on_click(move |_, window, app| {
                let _ = weak.update(app, |view, cx| {
                    view.dialog_host.find_replace.insert_replace_token(tok);
                    let next = view.dialog_host.find_replace.replace_text.clone();
                    view.dialog_host
                        .set_input_text("find.replace", &next, window, cx);
                    cx.notify();
                });
            }),
    );
    Some(form_row(
        cat.translate("findReplace.syntaxHelpers"),
        row,
        cx,
    ))
}

fn build_match_mode_row(
    active: FindMatchMode,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let items = [
        (
            "fr-mode-lit",
            FindMatchMode::Literal,
            "findReplace.matchModeLiteral",
        ),
        (
            "fr-mode-re",
            FindMatchMode::Regex,
            "findReplace.matchModeRegex",
        ),
        (
            "fr-mode-wc",
            FindMatchMode::Wildcard,
            "findReplace.matchModeWildcard",
        ),
    ];
    let mut row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_1p5();
    for (id, mode, key) in items {
        let w = weak.clone();
        row = row.child(
            option_pill_with_icon(
                id,
                find_match_mode_icon(mode),
                cat.translate(key),
                active == mode,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.find_replace.set_match_mode(mode);
                    cx.notify();
                });
            }),
        );
    }
    let w_help = weak;
    let help_tip = cat.translate("regexHelp.buttonTooltip");
    row = row.child(
        Button::new("fr-regex-help")
            .outline()
            .xsmall()
            .compact()
            .icon(lucide_15_icon(IconName::CircleQuestionMark))
            .tooltip(help_tip.clone())
            .accessibility_label(help_tip)
            .on_click(move |_, window, app| {
                let _ = w_help.update(app, |view, cx| {
                    view.open_regex_help_window(
                        crate::ui::regex_help::RegexHelpContext::FindReplace,
                        window,
                        cx,
                    );
                });
            }),
    );
    form_row(cat.translate("findReplace.matchMode"), row, cx)
}

fn build_option_checkboxes(
    st: &FindReplaceDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_mc = weak.clone();
    let w_ww = weak.clone();
    let w_wrap = weak;
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_3()
        .child(render_checkbox_line(
            "fr-mc",
            cat.translate("navigation.find.matchCase"),
            st.match_case,
            move |v, _, app| {
                let _ = w_mc.update(app, |view, cx| {
                    view.dialog_host.find_replace.match_case = *v;
                    view.dialog_host.find_replace.invalidate_matches();
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "fr-ww",
            cat.translate("navigation.find.wholeWord"),
            st.whole_word,
            move |v, _, app| {
                let _ = w_ww.update(app, |view, cx| {
                    view.dialog_host.find_replace.whole_word = *v;
                    view.dialog_host.find_replace.invalidate_matches();
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "fr-wrap",
            cat.translate("findReplace.wrapAround"),
            st.wrap,
            move |v, _, app| {
                let _ = w_wrap.update(app, |view, cx| {
                    view.dialog_host.find_replace.wrap = *v;
                    cx.notify();
                });
            },
        ))
        .into_any_element()
}

fn effective_find_scope_and_options(
    scope: FindScope,
    include_comments: bool,
) -> (FindScope, Vec<FindScope>) {
    let mut visible = vec![FindScope::ActiveStory, FindScope::AllStories];
    if include_comments {
        visible.push(FindScope::Comments);
        visible.push(FindScope::DocumentAndComments);
    }
    let effective = if !include_comments
        && matches!(scope, FindScope::Comments | FindScope::DocumentAndComments)
    {
        FindScope::ActiveStory
    } else {
        scope
    };
    (effective, visible)
}

fn build_scope_row(
    active: FindScope,
    visible_scopes: &[FindScope],
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let scopes: Vec<(FindScope, String)> = visible_scopes
        .iter()
        .copied()
        .map(|s| {
            let key = match s {
                FindScope::ActiveStory => "findReplace.scopeActiveStory",
                FindScope::AllStories => "findReplace.scopeAllStories",
                FindScope::Comments => "findReplace.scopeComments",
                FindScope::DocumentAndComments => "findReplace.scopeDocumentAndComments",
            };
            (s, cat.translate(key))
        })
        .collect();
    let scope_dd = render_dropdown_selector(
        "fr-scope-dd",
        &scopes,
        active,
        220.0,
        move |scope, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.find_replace.set_scope(scope);
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("findReplace.scope"), scope_dd, cx)
}

fn build_format_toggle_header(
    st: &FindReplaceDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_toggle = weak.clone();
    let w_clear = weak;
    let chevron = if st.show_format_options {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let mut row = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .w_full()
        .gap_2()
        .child(
            Button::new("fr-fmt-toggle")
                .small()
                .outline()
                .icon(lucide_15_icon(chevron))
                .label(cat.translate("findReplace.formatOptions"))
                .on_click(move |_, _, app| {
                    let _ = w_toggle.update(app, |view, cx| {
                        view.dialog_host.find_replace.show_format_options =
                            !view.dialog_host.find_replace.show_format_options;
                        cx.notify();
                    });
                }),
        );
    if st.has_any_format_criteria() {
        row = row.child(
            Button::new("fr-fmt-clear")
                .small()
                .outline()
                .icon(lucide_15_icon(IconName::Eraser))
                .label(cat.translate("findReplace.clearFormat"))
                .on_click(move |_, window, app| {
                    let _ = w_clear.update(app, |view, cx| {
                        view.dialog_host.find_replace.clear_format_filters();
                        for key in [
                            "find.fmt_font",
                            "find.fmt_size",
                            "find.rep_font",
                            "find.rep_size",
                        ] {
                            view.dialog_host.set_input_text(key, "", window, cx);
                        }
                        cx.notify();
                    });
                }),
        );
    }
    row.into_any_element()
}

fn build_format_chips_row(chips: &[String], cx: &App) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for chip in chips {
        row = row.child(
            div()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(chip.clone()),
        );
    }
    row.into_any_element()
}

fn compact_format_row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(
            div()
                .w(px(96.0))
                .flex_shrink_0()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(label.into()),
        )
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

fn build_format_spec_section(
    target: FormatTarget,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let host = &ws.dialog_host;
    let st = &host.find_replace;
    let is_replace = target.is_replace();

    v_flex()
        .w_full()
        .min_w_0()
        .p_2p5()
        .gap_2()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .child(section_heading(cat.translate(target.heading_key()), cx))
        .child(build_tristate_icon_row(st, target, weak.clone(), cat, cx))
        .child(compact_format_row(
            cat.translate("revisions.formattingDetails.fontFamily"),
            build_find_font_dropdown(
                st,
                is_replace,
                ws.font_catalog.clone(),
                weak.clone(),
                cat,
                cx,
            ),
            cx,
        ))
        .child(compact_format_row(
            cat.translate("revisions.formattingDetails.fontSize"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: target.size_input_key(),
                    kind: StepperValueKind::FontSizePt,
                    system: MeasurementSystem::Metric,
                    width_px: 160.0,
                    cat,
                },
                cx,
            ),
            cx,
        ))
        .child(compact_format_row(
            cat.translate("revisions.formattingDetails.color"),
            build_find_color_picker(st, target, weak.clone(), cat, cx),
            cx,
        ))
        .child(build_para_style_selector(st, target, weak, cat, cx))
        .into_any_element()
}

fn build_tristate_icon_row(
    st: &FindReplaceDialogState,
    target: FormatTarget,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_replace = target.is_replace();
    let mut strip = h_flex().flex_row_dir(cx).items_center().gap_1p5();
    for field in [
        FormatBoolField::Bold,
        FormatBoolField::Italic,
        FormatBoolField::Underline,
        FormatBoolField::Strike,
    ] {
        let current = st.get_format_flag(is_replace, field);
        strip = strip.child(render_tristate_icon_button(
            target,
            field,
            current,
            weak.clone(),
            cat,
            cx,
        ));
    }
    compact_format_row(cat.translate("proofing.categoryStyle"), strip, cx)
}

fn render_tristate_icon_button(
    target: FormatTarget,
    field: FormatBoolField,
    current: Option<bool>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_replace = target.is_replace();
    let next_val = cycle_tristate(current);
    let btn_id = SharedString::from(format!("{}-{}", target.id_prefix(), field.id_suffix()));
    let tip = tristate_tooltip(field, current, cat);
    let base = Button::new(btn_id)
        .small()
        .w(px(32.0))
        .h(px(32.0))
        .tooltip(tip)
        .on_click(move |_, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host
                    .find_replace
                    .set_format_flag(is_replace, field, next_val);
                cx.notify();
            });
        });

    match current {
        None => base
            .outline()
            .icon(lucide_15_icon(field.icon()))
            .into_any_element(),
        Some(true) => base
            .primary()
            .icon(lucide_15_icon(field.icon()))
            .into_any_element(),
        Some(false) => {
            let slash_color = cx.theme().danger;
            let icon_el = div()
                .size(px(16.0))
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .child(lucide_15_icon(field.icon()).text_color(cx.theme().muted_foreground))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let p0 = point(
                                bounds.origin.x + px(1.0),
                                bounds.origin.y + bounds.size.height - px(1.0),
                            );
                            let p1 = point(
                                bounds.origin.x + bounds.size.width - px(1.0),
                                bounds.origin.y + px(1.0),
                            );
                            let mut stroke = PathBuilder::stroke(px(1.75));
                            stroke.move_to(p0);
                            stroke.line_to(p1);
                            if let Ok(path) = stroke.build() {
                                window.paint_path(path, slash_color);
                            }
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                );
            base.outline()
                .border_color(slash_color)
                .bg(slash_color.opacity(0.08))
                .child(icon_el)
                .into_any_element()
        }
    }
}

fn build_find_font_dropdown(
    st: &FindReplaceDialogState,
    is_replace: bool,
    font_catalog: Arc<[String]>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let families: Arc<[String]> = if font_catalog.is_empty() {
        Arc::from(cx.text_system().all_font_names())
    } else {
        font_catalog
    };
    let active_family = if is_replace {
        st.replace_format
            .font_family
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    } else {
        st.find_format
            .font_family
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    };
    let any_label = cat.translate("findReplace.triAny");
    let button_label = active_family.clone().unwrap_or_else(|| any_label.clone());
    let btn_id = if is_replace {
        "fr-rep-font-dd"
    } else {
        "fr-find-font-dd"
    };
    Button::new(btn_id)
        .small()
        .outline()
        .w_full()
        .min_w(px(160.0))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .child(button_label),
                )
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            menu = menu.scrollable(true).max_h(px(300.0));
            let w_clear = weak.clone();
            menu = menu.item(
                PopupMenuItem::new(any_label.clone())
                    .checked(active_family.is_none())
                    .on_click(move |_, _, app| {
                        let _ = w_clear.update(app, |view, cx| {
                            if is_replace {
                                view.dialog_host
                                    .find_replace
                                    .set_replace_font_family_text(String::new());
                            } else {
                                view.dialog_host
                                    .find_replace
                                    .set_find_font_family_text(String::new());
                            }
                            cx.notify();
                        });
                    }),
            );
            for family in families.iter() {
                let w = weak.clone();
                let fam = family.clone();
                let checked = active_family
                    .as_deref()
                    .is_some_and(|cur| cur.eq_ignore_ascii_case(family));
                menu = menu.item(
                    PopupMenuItem::new(family.clone())
                        .checked(checked)
                        .on_click(move |_, _, app| {
                            let _ = w.update(app, |view, cx| {
                                if is_replace {
                                    view.dialog_host
                                        .find_replace
                                        .set_replace_font_family_text(fam.clone());
                                } else {
                                    view.dialog_host
                                        .find_replace
                                        .set_find_font_family_text(fam.clone());
                                }
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

fn find_color_picker_display(color: Option<&str>, cat: &Catalog) -> (Option<u32>, String) {
    let Some(raw) = color.map(str::trim).filter(|s| !s.is_empty()) else {
        return (None, cat.translate("findReplace.triAny"));
    };
    if raw.eq_ignore_ascii_case("auto") {
        return (Some(0x111827), cat.translate("colorPicker.automatic"));
    }
    if let Some((r, g, b)) = parse_hex_rgb(raw) {
        let u24 = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
        return (Some(u24), format!("#{}", rgb_to_hex(r, g, b)));
    }
    (None, cat.translate("findReplace.triAny"))
}

fn find_color_matches_swatch(active: Option<&str>, payload: &str) -> bool {
    active.is_some_and(|cur| cur.eq_ignore_ascii_case(payload))
}

fn apply_find_replace_color(view: &mut AppWorkspaceView, is_replace: bool, value: String) {
    if is_replace {
        view.dialog_host.find_replace.set_replace_color_text(value);
    } else {
        view.dialog_host.find_replace.set_find_color_text(value);
    }
}

fn build_find_color_picker(
    st: &FindReplaceDialogState,
    target: FormatTarget,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_replace = target.is_replace();
    let btn_id = target.color_picker_id();
    let color_key = target.color_input_key();
    let active_color = if is_replace {
        st.replace_format.color_hex.as_deref()
    } else {
        st.find_format.color_hex.as_deref()
    }
    .filter(|s| !s.is_empty())
    .map(ToOwned::to_owned);

    let (swatch_rgb, display_label) = find_color_picker_display(active_color.as_deref(), cat);
    let indicator = match swatch_rgb {
        Some(hex_u24) => div()
            .w(px(14.0))
            .h(px(14.0))
            .flex_shrink_0()
            .rounded_xs()
            .border_1()
            .border_color(cx.theme().border)
            .bg(rgb(hex_u24))
            .into_any_element(),
        None => lucide_15_icon(IconName::Palette)
            .text_color(cx.theme().muted_foreground)
            .into_any_element(),
    };

    let any_label = cat.translate("findReplace.triAny");
    let more_label = cat.translate("colorPicker.moreColors");
    let swatch_items: Vec<(String, &'static str, u32)> = text_color_swatches()
        .iter()
        .map(|s| (cat.translate(s.label_key), s.payload, s.rgb_hex))
        .collect();

    Button::new(btn_id)
        .small()
        .outline()
        .w_full()
        .min_w(px(160.0))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_1p5()
                        .child(indicator)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .child(display_label),
                        ),
                )
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            menu = menu.scrollable(true).max_h(px(300.0));
            let w_clear = weak.clone();
            menu = menu
                .item(
                    PopupMenuItem::new(any_label.clone())
                        .checked(active_color.is_none())
                        .on_click(move |_, _, app| {
                            let _ = w_clear.update(app, |view, cx| {
                                apply_find_replace_color(view, is_replace, String::new());
                                cx.notify();
                            });
                        }),
                )
                .separator();

            for (idx, (label, payload, rgb_hex)) in swatch_items.iter().enumerate() {
                let w_sw = weak.clone();
                let val = (*payload).to_owned();
                let hex = *rgb_hex;
                let text = label.clone();
                let checked = find_color_matches_swatch(active_color.as_deref(), payload);
                let item = PopupMenuItem::element(move |_, cx| {
                    h_flex()
                        .id(SharedString::from(format!("{btn_id}-sw-{idx}")))
                        .flex_row_dir(cx)
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .w(px(14.0))
                                .h(px(14.0))
                                .rounded_xs()
                                .border_1()
                                .border_color(cx.theme().border)
                                .bg(rgb(hex)),
                        )
                        .child(div().text_xs().child(text.clone()))
                })
                .checked(checked)
                .on_click(move |_, _, app| {
                    let _ = w_sw.update(app, |view, cx| {
                        apply_find_replace_color(view, is_replace, val.clone());
                        cx.notify();
                    });
                });
                menu = menu.item(item);
            }

            let w_more = weak.clone();
            let initial = active_color.clone();
            menu.separator().item(
                PopupMenuItem::new(more_label.clone())
                    .icon(lucide_15_icon(IconName::Palette))
                    .on_click(move |_, window, app| {
                        let initial_color = initial.clone();
                        let _ = w_more.update(app, |view, cx| {
                            let ret = ActiveDialog::FindReplace {
                                replace: view.dialog_host.find_replace.replace_mode,
                            };
                            view.dialog_host.pending_preserve_dialog = Some(ret);
                            view.open_color_picker_dialog(
                                ColorPickerTarget::DialogField {
                                    return_dialog: ret,
                                    field_key: color_key,
                                },
                                initial_color,
                                window,
                                cx,
                            );
                        });
                    }),
            )
        })
        .into_any_element()
}

struct ParaStyleRowSpec {
    id: SharedString,
    label: String,
    selected: bool,
}

fn para_style_list_row(
    spec: ParaStyleRowSpec,
    on_click: impl Fn(&mut gpui_kit::Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex()
        .id(spec.id)
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_sm()
        .cursor_pointer();
    row = if spec.selected {
        row.bg(cx.theme().primary)
            .text_color(cx.theme().primary_foreground)
    } else {
        row.text_color(cx.theme().foreground)
            .hover(|s| s.bg(cx.theme().accent))
    };

    let mut check_slot = div()
        .w(px(14.0))
        .h(px(14.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center();
    if spec.selected {
        check_slot = check_slot.child(lucide_15_icon(IconName::Check));
    }

    row.child(check_slot)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .child(spec.label),
        )
        .on_click(move |_, window, app| on_click(window, app))
        .into_any_element()
}

fn build_para_style_selector(
    st: &FindReplaceDialogState,
    target: FormatTarget,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_replace = target.is_replace();
    let prefix = target.id_prefix();
    let any_selected = if is_replace {
        st.format_para_style(true).is_none()
    } else {
        !st.has_find_para_style_filter()
    };
    let w_any = weak.clone();
    let mut list = v_flex()
        .w_full()
        .min_w_0()
        .gap_0p5()
        .child(para_style_list_row(
            ParaStyleRowSpec {
                id: SharedString::from(format!("{prefix}-ps-any")),
                label: cat.translate("findReplace.triAny"),
                selected: any_selected,
            },
            move |_, app| {
                let _ = w_any.update(app, |view, cx| {
                    if is_replace {
                        view.dialog_host
                            .find_replace
                            .set_format_para_style(true, None);
                    } else {
                        view.dialog_host.find_replace.clear_find_para_styles();
                    }
                    cx.notify();
                });
            },
            cx,
        ));

    let replace_selected = is_replace.then(|| st.format_para_style(true)).flatten();
    for (idx, (style_id, display)) in st.available_para_styles.iter().enumerate() {
        let w = weak.clone();
        let sid = style_id.clone();
        let selected = if is_replace {
            replace_selected == Some(style_id.as_str())
        } else {
            st.is_find_para_style_selected(style_id)
        };
        list = list.child(para_style_list_row(
            ParaStyleRowSpec {
                id: SharedString::from(format!("{prefix}-ps-{idx}")),
                label: display.clone(),
                selected,
            },
            move |_, app| {
                let _ = w.update(app, |view, cx| {
                    if is_replace {
                        view.dialog_host
                            .find_replace
                            .set_format_para_style(true, Some(sid.clone()));
                    } else {
                        view.dialog_host
                            .find_replace
                            .toggle_find_para_style(sid.clone());
                    }
                    cx.notify();
                });
            },
            cx,
        ));
    }

    let listbox = div()
        .w_full()
        .min_w_0()
        .h(px(82.0))
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .overflow_hidden()
        .child(
            v_flex()
                .size_full()
                .p_1()
                .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                .child(list)
                .overflow_y_scrollbar()
                .id(target.para_style_scroll_id()),
        );
    compact_format_row(cat.translate("findReplace.paragraphStyle"), listbox, cx)
}

fn build_find_replace_action_row(
    replace_mode: bool,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_prev = weak.clone();
    let w_next = weak.clone();
    let w_rep = weak.clone();
    let w_all = weak;
    let mut row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .justify_flex_end()
        .w_full()
        .gap_2p5()
        .child(
            option_pill_with_icon(
                "fr-prev",
                IconName::ChevronUp,
                cat.translate("findReplace.findPrevious"),
                false,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_prev.update(app, |view, cx| {
                    record_find_replace_history(view, false);
                    let c = catalog(view.state.session.locale());
                    match view.dialog_host.find_replace.step_match(
                        &mut view.state.session,
                        false,
                        c,
                    ) {
                        Ok(()) => sync_find_dialog_hit_in_workspace(view, cx),
                        Err(err) => view.dialog_host.find_replace.error_message = Some(err),
                    }
                    cx.notify();
                });
            }),
        )
        .child(
            super::option_pill_with_icon_and_mnemonic(
                "fr-next",
                IconName::ChevronDown,
                Some('N'),
                &cat.translate("findReplace.findNext"),
                true,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_next.update(app, |view, cx| {
                    record_find_replace_history(view, false);
                    let c = catalog(view.state.session.locale());
                    match view
                        .dialog_host
                        .find_replace
                        .step_match(&mut view.state.session, true, c)
                    {
                        Ok(()) => sync_find_dialog_hit_in_workspace(view, cx),
                        Err(err) => view.dialog_host.find_replace.error_message = Some(err),
                    }
                    cx.notify();
                });
            }),
        );
    if replace_mode {
        row = row
            .child(
                super::option_pill_with_icon_and_mnemonic(
                    "fr-rep",
                    IconName::Replace,
                    Some('R'),
                    &cat.translate("findReplace.replace"),
                    false,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_rep.update(app, |view, cx| {
                        record_find_replace_history(view, true);
                        let c = catalog(view.state.session.locale());
                        match view
                            .dialog_host
                            .find_replace
                            .execute_replace(&mut view.state.session, c)
                        {
                            Ok(true) => {
                                view.invalidate_document_caches();
                                sync_find_dialog_hit_in_workspace(view, cx);
                            }
                            Ok(false) => {}
                            Err(err) => view.dialog_host.find_replace.error_message = Some(err),
                        }
                        cx.notify();
                    });
                }),
            )
            .child(
                super::option_pill_with_icon_and_mnemonic(
                    "fr-all",
                    IconName::CheckCheck,
                    Some('L'),
                    &cat.translate("findReplace.replaceAll"),
                    false,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_all.update(app, |view, cx| {
                        record_find_replace_history(view, true);
                        let c = catalog(view.state.session.locale());
                        match view
                            .dialog_host
                            .find_replace
                            .execute_replace_all(&mut view.state.session, c)
                        {
                            Ok(n) if n > 0 => view.invalidate_document_caches(),
                            Ok(_) => {}
                            Err(err) => view.dialog_host.find_replace.error_message = Some(err),
                        }
                        cx.notify();
                    });
                }),
            );
    }
    row.into_any_element()
}

pub(super) const WORD_COUNT_DIALOG_HEIGHT_PX: f32 = 380.0;
pub(super) const WORD_COUNT_DIALOG_WITH_SELECTION_HEIGHT_PX: f32 = 470.0;
const WORD_COUNT_ROW_GAP_PX: f32 = 2.0;
const WORD_COUNT_SECTION_GAP_PX: f32 = 6.0;
const WORD_COUNT_ROW_LINE_HEIGHT: f32 = 1.25;

pub(super) const fn word_count_dialog_height_px(has_selection: bool) -> f32 {
    if has_selection {
        WORD_COUNT_DIALOG_WITH_SELECTION_HEIGHT_PX
    } else {
        WORD_COUNT_DIALOG_HEIGHT_PX
    }
}

pub(super) fn build_word_count_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let dlg = &ws.dialog_host.word_count;
    let stats = &dlg.stats;
    let w_toggle = weak.clone();
    let doc_stats_group = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(WORD_COUNT_ROW_GAP_PX))
        .child(word_count_section_heading(
            cat.translate("wordCount.documentStats"),
            cx,
        ))
        .child(stat_row(cat.translate("wordCount.pages"), stats.pages, cx))
        .child(stat_row(cat.translate("wordCount.words"), stats.words, cx))
        .child(stat_row(
            cat.translate("wordCount.charsNoSpaces"),
            stats.chars_no_spaces,
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.charsWithSpaces"),
            stats.chars_with_spaces,
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.paragraphs"),
            stats.paragraphs,
            cx,
        ))
        .child(stat_row(cat.translate("wordCount.lines"), stats.lines, cx));

    let cursor_stats_group = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(WORD_COUNT_ROW_GAP_PX))
        .child(word_count_section_heading(
            cat.translate("wordCount.cursorStats"),
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.wordsBeforeCursor"),
            stats.words_before_cursor,
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.wordsAfterCursor"),
            stats.words_after_cursor,
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.charsBeforeCursor"),
            stats.chars_before_cursor,
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.charsAfterCursor"),
            stats.chars_after_cursor,
            cx,
        ));

    let mut content = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(WORD_COUNT_SECTION_GAP_PX))
        .child(doc_stats_group)
        .child(render_checkbox_line(
            "wc-include-notes",
            cat.translate("wordCount.includeFootnotesEndnotes"),
            dlg.include_footnotes_endnotes,
            move |v, _, app| {
                let _ = w_toggle.update(app, |view, cx| {
                    view.dialog_host
                        .word_count
                        .set_include_footnotes_endnotes(&mut view.state.session, *v);
                    cx.notify();
                });
            },
        ))
        .child(div().h(px(1.0)).bg(cx.theme().border))
        .child(cursor_stats_group);

    if stats.has_selection {
        let selection_stats_group = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(WORD_COUNT_ROW_GAP_PX))
            .child(word_count_section_heading(
                cat.translate("wordCount.selectionStats"),
                cx,
            ))
            .child(stat_row(
                cat.translate("wordCount.words"),
                stats.selection_words,
                cx,
            ))
            .child(stat_row(
                cat.translate("wordCount.charsWithSpaces"),
                stats.selection_chars_with_spaces,
                cx,
            ))
            .child(stat_row(
                cat.translate("wordCount.paragraphs"),
                stats.selection_paragraphs,
                cx,
            ));
        content = content
            .child(div().h(px(1.0)).bg(cx.theme().border))
            .child(selection_stats_group);
    }

    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (vec![content.into_any_element()], footer)
}

fn word_count_section_heading(title: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .text_xs()
        .line_height(gpui_kit::relative(WORD_COUNT_ROW_LINE_HEIGHT))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(title.into())
        .into_any_element()
}

fn stat_row(label: impl Into<SharedString>, value: usize, cx: &App) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .w_full()
        .child(
            div()
                .text_sm()
                .line_height(gpui_kit::relative(WORD_COUNT_ROW_LINE_HEIGHT))
                .text_color(cx.theme().muted_foreground)
                .child(label.into()),
        )
        .child(
            div()
                .text_sm()
                .line_height(gpui_kit::relative(WORD_COUNT_ROW_LINE_HEIGHT))
                .child(value.to_string()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests;
