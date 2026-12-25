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
    ReplaceFormatSpec,
};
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

mod execute;

mod replace_dialog;
pub(crate) use self::replace_dialog::sync_find_dialog_hit_in_workspace;
use self::replace_dialog::{
    append_syntax_token, collect_body_para_style_ids, match_mode_wire, parse_opt_color,
    parse_opt_color_silent, parse_opt_font_size_pt, parse_opt_font_size_pt_silent, push_spec_chips,
    same_find_match, scope_wire, serialize_non_empty_spec, trimmed_non_empty, tristate_tooltip,
};
pub(super) use self::replace_dialog::{build_find_replace_dialog, cycle_tristate};

mod build_find_color_picker_ops;
use self::build_find_color_picker_ops::{
    build_find_replace_action_row, build_format_chips_row, build_format_spec_section,
    build_format_toggle_header,
};

mod word_count_dialog;
pub(crate) use self::word_count_dialog::{word_count_method_desc_key, word_count_method_label_key};
pub(super) use self::word_count_dialog::{
    WORD_COUNT_DIALOG_HEIGHT_PX, build_word_count_dialog, word_count_dialog_height_px,
};
#[cfg(test)]
use self::word_count_dialog::{
    WORD_COUNT_DIALOG_WITH_SELECTION_HEIGHT_PX, WORD_COUNT_ROW_GAP_PX, WORD_COUNT_SECTION_GAP_PX,
};
pub use self::word_count_dialog::WordCountDialogState;
#[cfg(test)]
use self::build_find_color_picker_ops::{find_color_matches_swatch, find_color_picker_display};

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

const REGEX_QUERY_HELPERS: &[&str] = &[r"\d+", r"\w+", "^", "$", "(...)"];
const WILDCARD_QUERY_HELPERS: &[&str] = &["*", "?", "<*>", "[a-z]", "(...)"];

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

#[derive(Clone, Copy)]
enum HistoryTarget {
    Find,
    Replace,
    Edition(super::EditionActionSlot, &'static str),
}

struct HistoryInputSpec<'a> {
    input_key: &'static str,
    dropdown_id: &'static str,
    entries: &'a [String],
    current_value: &'a str,
    target: HistoryTarget,
}

pub(super) fn edition_history_input(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    slot: super::EditionActionSlot,
    input_key: &'static str,
    field: &'static str,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let replace = field == "replace_text";
    let settings = &ws.state.settings;
    replace_dialog::build_history_input_row(
        HistoryInputSpec {
            input_key,
            dropdown_id: if replace {
                "ed-replace-history"
            } else {
                "ed-find-history"
            },
            entries: if replace {
                &settings.recent_replace_values
            } else {
                &settings.recent_find_queries
            },
            current_value: ws
                .dialog_host
                .edition_action_state(slot)
                .values
                .get(field)
                .map_or("", String::as_str),
            target: HistoryTarget::Edition(slot, field),
        },
        ws,
        weak,
        cat,
        cx,
    )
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

struct ParaStyleRowSpec {
    id: SharedString,
    label: String,
    selected: bool,
}

const WORD_COUNT_ROW_LINE_HEIGHT: f32 = 1.25;

#[cfg(test)]
mod tests;
