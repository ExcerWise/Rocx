//! D8-preserving text formatting, paragraph formatting, list, and section property commands.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    DropCapMode, DropCapSpec, EmphasisMark, FontVariationCoord, LineNumberRestart,
    LineNumberingSpec, MAX_VARIATION_AXES, NodeId, OpenTypeFeatureSettings, OpenTypeLigatures,
    OpenTypeNumForm, OpenTypeNumSpacing, ParagraphComposerMode, RubyAlign, RubySpec,
};
use rocx_layout::{
    CaretPosition, ResolvedParagraphStyle, ResolvedRunStyle, StyleCascade, UnderlineStyle,
    VerticalAlign,
};
use rocx_review::TrackedAuthoringEngine;
use rocx_store::{
    ACCEPTED_PARAGRAPH_PROPERTIES, BorderEdgeName, BorderEdgeWrite, DocumentProtectionEdit,
    LifecycleOp, ListKind, MAX_SECTION_COLUMNS, MultilevelListLevelSpec, MultilevelListSpec,
    NodeKind, OoxmlElement, OoxmlNode, OoxmlProperty, PageBordersDisplay, PageBordersOffset,
    PageBordersSpec, PageBordersZOrder, PageOrientation, SectionBreakType, SectionColumnEntry,
    SectionColumnsSpec, SectionPageSetupSpec, SectionVerticalAlign, StoreRejection, StoryScope,
    TabAlignment, TabLeader, TabStopWrite, TransactionOptions, TreeDocOp, XmlNamespace,
    list_numbering_definitions, ops::find_element_in_part, project_final_paragraph_text,
    read_document_protection, read_paragraph_composer, read_rpr_opentype,
    read_section_line_numbering, read_tracking_settings,
};
use serde_json::{Map, Value, json};

use super::editing::extract_d8_from_rpr;
use super::{
    RegisteredCommand, check_selection_editable, collect_story_paragraphs, enabled_state,
    localized_disabled, localized_reason, obj_or_empty, opt_bool, opt_f64, opt_i32, opt_str,
    opt_u32, register_cmd, reject_unknown_keys, req_str, req_usize, story_part, story_part_and_id,
    u32_to_usize,
};
use crate::error::CommandError;
use crate::selection::{DocumentSelection, OrderedSelection};
use crate::session::EditorSession;

const MAX_TWIPS_SIGNED: i32 = 31_680;
const MAX_PAGE_SIZE_TWIPS: i32 = 63_360;

#[derive(Clone, Copy)]
enum RunPropTarget {
    Bold,
    Italic,
    Underline,
    Strike,
    DoubleStrike,
    Caps,
    SmallCaps,
    Subscript,
    Superscript,
}

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "text.bold",
        true,
        false,
        can_text_bold,
        exec_text_bold,
    );
    register_cmd(
        entries,
        "text.italic",
        true,
        false,
        can_text_italic,
        exec_text_italic,
    );
    register_cmd(
        entries,
        "text.underline",
        true,
        false,
        can_text_underline,
        exec_text_underline,
    );
    register_cmd(
        entries,
        "text.strike",
        true,
        false,
        can_text_strike,
        exec_text_strike,
    );
    register_cmd(
        entries,
        "text.doubleStrike",
        true,
        false,
        can_text_double_strike,
        exec_text_double_strike,
    );
    register_cmd(
        entries,
        "text.caps",
        true,
        false,
        can_text_caps,
        exec_text_caps,
    );
    register_cmd(
        entries,
        "text.smallCaps",
        true,
        false,
        can_text_small_caps,
        exec_text_small_caps,
    );
    register_cmd(
        entries,
        "text.letterSpacing",
        true,
        false,
        can_format_text,
        exec_text_letter_spacing,
    );
    register_cmd(
        entries,
        "text.position",
        true,
        false,
        can_format_text,
        exec_text_position,
    );
    register_cmd(
        entries,
        "text.subscript",
        true,
        false,
        can_text_subscript,
        exec_text_subscript,
    );
    register_cmd(
        entries,
        "text.superscript",
        true,
        false,
        can_text_superscript,
        exec_text_superscript,
    );
    register_cmd(
        entries,
        "text.color",
        true,
        false,
        can_format_text,
        exec_text_color,
    );
    register_cmd(
        entries,
        "text.highlight",
        true,
        false,
        can_format_text,
        exec_text_highlight,
    );
    register_cmd(
        entries,
        "text.fontFamily",
        true,
        false,
        can_format_text,
        exec_text_font_family,
    );
    register_cmd(
        entries,
        "text.fontSize",
        true,
        false,
        can_format_text,
        exec_text_font_size,
    );
    register_cmd(
        entries,
        "text.openType",
        true,
        true,
        can_format_text,
        exec_text_open_type,
    );
    register_cmd(
        entries,
        "text.fontVariations",
        true,
        true,
        can_format_text,
        exec_text_font_variations,
    );
    register_cmd(
        entries,
        "text.clearFormatting",
        true,
        true,
        can_format_text,
        exec_text_clear_formatting,
    );
    register_cmd(
        entries,
        "format.emphasisMark",
        true,
        true,
        can_format_text,
        exec_format_emphasis_mark,
    );
    register_cmd(
        entries,
        "format.ruby",
        true,
        true,
        can_format_text,
        exec_format_ruby,
    );

    register_cmd(
        entries,
        "paragraph.align",
        true,
        false,
        can_format_text,
        exec_paragraph_align,
    );
    register_cmd(
        entries,
        "paragraph.lineSpacing",
        true,
        false,
        can_format_text,
        exec_paragraph_line_spacing,
    );
    register_cmd(
        entries,
        "paragraph.indent",
        true,
        false,
        can_format_text,
        exec_paragraph_indent,
    );
    register_cmd(
        entries,
        "paragraph.borders",
        true,
        true,
        can_format_text,
        exec_paragraph_borders,
    );
    register_cmd(
        entries,
        "paragraph.dropCap",
        true,
        true,
        can_format_text,
        exec_paragraph_drop_cap,
    );
    register_cmd(
        entries,
        "paragraph.shading",
        true,
        false,
        can_format_text,
        exec_paragraph_shading,
    );
    register_cmd(
        entries,
        "paragraph.listToggle",
        true,
        true,
        can_list_toggle,
        exec_paragraph_list_toggle,
    );
    register_cmd(
        entries,
        "paragraph.listLevelUp",
        true,
        true,
        can_list_level_up,
        exec_paragraph_list_level_up,
    );
    register_cmd(
        entries,
        "paragraph.listLevelDown",
        true,
        true,
        can_list_level_down,
        exec_paragraph_list_level_down,
    );
    register_cmd(
        entries,
        "list.multilevel",
        true,
        true,
        can_format_text,
        exec_list_multilevel,
    );
    register_cmd(
        entries,
        "list.chapterNumbering",
        true,
        true,
        can_format_text,
        exec_list_chapter_numbering,
    );
    register_cmd(
        entries,
        "list.restartNumbering",
        true,
        true,
        can_restart_numbering,
        exec_list_restart_numbering,
    );
    register_cmd(
        entries,
        "list.continueNumbering",
        true,
        true,
        can_continue_numbering,
        exec_list_continue_numbering,
    );
    register_cmd(
        entries,
        "list.setNumberingValue",
        true,
        true,
        can_restart_numbering,
        exec_list_set_numbering_value,
    );
    register_cmd(
        entries,
        "list.listStyles",
        false,
        false,
        can_list_styles,
        exec_list_list_styles,
    );
    register_cmd(
        entries,
        "paragraph.contextualSpacing",
        true,
        false,
        can_contextual_spacing,
        exec_paragraph_contextual_spacing,
    );
    register_cmd(
        entries,
        "paragraph.pagination",
        true,
        false,
        can_format_text,
        exec_paragraph_pagination,
    );
    register_cmd(
        entries,
        "paragraph.tabs",
        true,
        true,
        can_format_text,
        exec_paragraph_tabs,
    );

    register_cmd(
        entries,
        "section.readPageSetup",
        false,
        false,
        |_| enabled_state(false),
        section::read_page_setup,
    );
    register_cmd(
        entries,
        "section.pageSize",
        true,
        true,
        can_format_text,
        exec_section_page_size,
    );
    register_cmd(
        entries,
        "section.orientation",
        true,
        true,
        can_format_text,
        exec_section_orientation,
    );
    register_cmd(
        entries,
        "section.margins",
        true,
        true,
        can_format_text,
        exec_section_margins,
    );
    register_cmd(
        entries,
        "section.pageBreak",
        true,
        true,
        can_section_break,
        exec_section_page_break,
    );
    register_cmd(
        entries,
        "section.continuousBreak",
        true,
        true,
        can_section_break,
        exec_section_continuous_break,
    );
    register_cmd(
        entries,
        "section.evenPageBreak",
        true,
        true,
        can_section_break,
        exec_section_even_page_break,
    );
    register_cmd(
        entries,
        "section.oddPageBreak",
        true,
        true,
        can_section_break,
        exec_section_odd_page_break,
    );
    register_cmd(
        entries,
        "section.pageSetupExtended",
        true,
        true,
        can_format_text,
        exec_section_page_setup_extended,
    );
    register_cmd(
        entries,
        "section.columns",
        true,
        true,
        can_format_text,
        exec_section_columns,
    );
    register_cmd(
        entries,
        "layout.lineNumbers",
        true,
        true,
        can_line_numbers,
        exec_layout_line_numbers,
    );
    register_cmd(
        entries,
        "paragraph.suppressLineNumbers",
        true,
        false,
        can_suppress_line_numbers,
        exec_paragraph_suppress_line_numbers,
    );
    register_cmd(
        entries,
        "paragraph.suppressAutoHyphens",
        true,
        true,
        can_suppress_auto_hyphens,
        exec_paragraph_suppress_auto_hyphens,
    );
    register_cmd(
        entries,
        "paragraph.format",
        true,
        false,
        can_format_text,
        exec_paragraph_format,
    );
    register_cmd(
        entries,
        "section.pageBorders",
        true,
        true,
        can_format_text,
        exec_section_page_borders,
    );
    register_cmd(
        entries,
        "doc.setParagraphComposer",
        true,
        true,
        can_set_paragraph_composer,
        exec_doc_set_paragraph_composer,
    );
}

mod collapsed_caret_base;
use self::collapsed_caret_base::{
    apply_scale_kern_props, can_contextual_spacing, can_continue_numbering, can_format_text,
    can_line_numbers, can_list_level_down, can_list_level_up, can_list_styles, can_list_toggle,
    can_restart_numbering, can_section_break, can_set_paragraph_composer,
    can_suppress_auto_hyphens, can_suppress_line_numbers, can_text_bold, can_text_caps,
    can_text_double_strike, can_text_italic, can_text_small_caps, can_text_strike,
    can_text_subscript, can_text_superscript, can_text_underline, collapsed_caret_base_opentype,
    exec_doc_set_paragraph_composer, exec_text_bold, exec_text_caps, exec_text_double_strike,
    exec_text_italic, exec_text_letter_spacing, exec_text_position, exec_text_small_caps,
    exec_text_strike, exec_text_underline, parse_open_type_patch,
};

mod format_ruby;
use self::format_ruby::{
    exec_format_emphasis_mark, exec_format_ruby, exec_paragraph_align, exec_paragraph_borders,
    exec_paragraph_indent, exec_paragraph_line_spacing, exec_text_clear_formatting,
    exec_text_color, exec_text_font_family, exec_text_font_size, exec_text_font_variations,
    exec_text_highlight, exec_text_open_type, exec_text_subscript, exec_text_superscript,
    parse_wml_alignment,
};

mod list;
pub(super) use self::list::parse_tab_stops_array;
use self::list::{
    exec_list_chapter_numbering, exec_list_continue_numbering, exec_list_list_styles,
    exec_list_multilevel, exec_list_restart_numbering, exec_list_set_numbering_value,
    exec_paragraph_contextual_spacing, exec_paragraph_drop_cap, exec_paragraph_list_level_down,
    exec_paragraph_list_level_up, exec_paragraph_list_toggle, exec_paragraph_pagination,
    exec_paragraph_shading, exec_paragraph_tabs,
};

mod section;
use self::section::{
    exec_layout_line_numbers, exec_paragraph_format, exec_paragraph_suppress_auto_hyphens,
    exec_paragraph_suppress_line_numbers, exec_section_columns, exec_section_continuous_break,
    exec_section_even_page_break, exec_section_margins, exec_section_odd_page_break,
    exec_section_orientation, exec_section_page_borders, exec_section_page_break,
    exec_section_page_setup_extended, exec_section_page_size,
};

mod transform;
#[cfg(test)]
use self::transform::prop_bool_active;
pub(crate) use self::transform::{
    apply_paragraph_transform, build_cascade, extract_paragraph_d8, extract_paragraph_num_pr,
    extract_run_d8_props_at_offset, extract_run_elem_d8_props, overlapping_run_elements,
    remove_props, resolve_para_with_cascade, run_elem_at_offset, run_slices_in_range,
    selected_paragraphs, selected_run_ranges,
};
use self::transform::{
    apply_paragraph_transform_with_line_numbers, apply_paragraph_transform_with_overrides,
    apply_run_transform, is_run_target_active, is_unit_atom_elem,
};

mod num_id_list;
pub(super) use self::num_id_list::{
    body_anchor_paragraph, find_new_tail_paragraph_in_part, paragraph_has_sect_pr,
    parse_border_edges_array,
};
use self::num_id_list::{
    choose_num_id_for_kind, current_body_page_dims, find_new_tail_paragraph, parse_border_edges,
    parse_opt_page_twips, parse_opt_signed_twips, parse_opt_twips, parse_paragraph_border_edges,
    validate_highlight_name, validate_underline_val,
};
pub(crate) use self::num_id_list::{
    is_xml_safe, num_id_list_kind, validate_hex_or_auto, validate_hex_rgb,
};

struct OpenTypeCommandPatch {
    ligatures: Option<Option<OpenTypeLigatures>>,
    num_form: Option<OpenTypeNumForm>,
    num_spacing: Option<OpenTypeNumSpacing>,
    contextual_alternates: Option<Option<bool>>,
    stylistic_sets: Option<u32>,
    char_scale_pct: Option<Option<u16>>,
    kerning_min_half_pt: Option<Option<u32>>,
}

impl OpenTypeCommandPatch {
    fn apply_to(&self, base: &OpenTypeFeatureSettings) -> OpenTypeFeatureSettings {
        let mut out = *base;
        if let Some(lig) = self.ligatures {
            out.ligatures = lig;
        }
        if let Some(nf) = self.num_form {
            out.num_form = nf;
        }
        if let Some(ns) = self.num_spacing {
            out.num_spacing = ns;
        }
        if let Some(ca) = self.contextual_alternates {
            out.contextual_alternates = ca;
        }
        if let Some(ss) = self.stylistic_sets {
            out.stylistic_sets = ss;
        }
        out.sanitized()
    }
}

const MAX_TAB_STOPS_PER_PARAGRAPH: usize = 128;

struct PageSetupExtendedArgs {
    setup: SectionPageSetupSpec,
    mirror_margins: Option<bool>,
    has_sect_prop: bool,
}

struct RunFormatWrite {
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    properties: Vec<OoxmlProperty>,
}

#[cfg(test)]
mod tests;
