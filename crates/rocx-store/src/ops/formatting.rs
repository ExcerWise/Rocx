//! Direct run formatting, paragraph formatting, borders, tabs, and numbering operations.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use rocx_contracts::{
    DropCapMode, DropCapSpec, EmphasisMark, FontVariationCoord, MAX_VARIATION_AXES, NodeId,
    OpenTypeFeatureSettings, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing, PartId,
    RubySpec,
};

use crate::errors::StoreRejection;
use crate::namespaces::{PrefixTag, ROCX_EXT_NS, XmlNamespace, property_order_rank};
use crate::opc::{CONTENT_TYPE_NUMBERING, REL_TYPE_NUMBERING, TargetMode};
use crate::ops::section::{remove_wml_attr, upsert_wml_attr};
use crate::ops::text::{
    InlineInsertOptions, check_inline_range_not_locked, contains_section_mark,
    delete_range_from_children, elem_utf16_len, insert_inline_nodes_at_offset, is_run_like,
    is_skipped_inline, is_transparent_inline_wrapper, paragraph_utf16_len,
    require_paragraph_editable, sdt_content_index, split_paragraph_runs_at,
    validate_inline_plain_text,
};
use crate::ops::{
    ACCEPTED_PARAGRAPH_PROPERTIES, ACCEPTED_RUN_PROPERTIES, ADDITIVE_RUN_PROPERTIES,
    AppliedOpSummary, BorderEdgeName, BorderEdgeWrite, ImpactClass, ListKind, MAX_TWIPS_SIGNED,
    OoxmlProperty, TabStopWrite, TreeDocOp, WmlBuilder, ancestor_sdt_lock, clone_subtree_fresh_ids,
    collect_subtree_ids, commit_part_to_package, find_element_indexed, find_ppr, find_rpr,
    has_revision_ancestor, is_ppr, is_rpr, ppr_has_revision_markup, push_unique_part,
    replace_element_in_part, sdt_own_lock_state, subtree_has_locked_sdt,
    subtree_has_revision_markup, validate_ncname, validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{add_relationship, ensure_part};
use crate::revision_view::{paragraph_touches_revision_span, project_final_paragraph_text};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    PartIndex,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::is_valid_xml_text;

const LEVEL_COUNT: u8 = 9;
const BULLET_SPECS: [(&str, &str); 3] = [
    ("\u{F0B7}", "Symbol"),
    ("o", "Courier New"),
    ("\u{F0A7}", "Wingdings"),
];
const ORDERED_FORMATS: [&str; 3] = ["decimal", "lowerLetter", "lowerRoman"];
const LEVEL_INDENT_ATTRS: [&str; 8] = [
    "left",
    "start",
    "leftChars",
    "startChars",
    "firstLine",
    "hanging",
    "firstLineChars",
    "hangingChars",
];

mod w14_typography_elems;
pub(crate) use self::w14_typography_elems::{
    build_prefixed_elem, merged_property_children, resolve_typography_prefixes,
    sort_property_children, validate_properties,
};
use self::w14_typography_elems::{
    build_rocx_font_vars_elem, build_w14_typography_elems, rewrite_run_language, rewrite_run_rpr,
    validate_optional_lang_tag, wrap_run_rpr,
};
pub use self::w14_typography_elems::{read_rpr_opentype, read_rpr_variations};

mod root_typography_namespaces;
pub(crate) use self::root_typography_namespaces::ensure_root_typography_namespaces;
use self::root_typography_namespaces::{
    apply_set_document_language, apply_set_emphasis_mark, apply_set_run_language,
    apply_set_run_properties, apply_set_run_typography, build_ruby_elem,
    filter_rpr_typography_children, validate_ruby_spec,
};

mod ruby;
use self::ruby::{
    apply_clear_paragraph_mark_typography, apply_insert_ruby, apply_remove_ruby,
    apply_set_paragraph_mark_properties, apply_set_paragraph_properties, apply_update_ruby,
    require_paragraph_for_ppr,
};
pub(crate) use self::ruby::{
    apply_suppress_line_numbers_override, update_paragraph_with_ppr_children, validate_tab_stops,
};

mod numbering_definition;
use self::numbering_definition::{
    apply_set_list_level, apply_set_list_numbering, apply_set_paragraph_borders,
    apply_set_paragraph_tab_stops,
};
pub(crate) use self::numbering_definition::{
    border_write_as_input, build_border_elem, build_num_pr, build_paragraph_borders_container,
    build_tabs_container, ensure_comment_list_num_id, validate_border_attrs,
    validate_paragraph_borders,
};

mod formatting_op;
pub(crate) use self::formatting_op::apply_formatting_op;
use self::formatting_op::{
    apply_font_family_to_nodes, build_frame_ppr_from_body, check_drop_cap_para_editable,
    count_graphemes, extract_run_font_family, nth_grapheme_utf16_offset, resolve_drop_cap_pair,
    set_paragraph_frame_pr,
};
pub use self::formatting_op::{is_non_content_block_marker, read_drop_cap_spec};

mod cap;
use self::cap::apply_set_drop_cap;

struct RunLanguageSpec<'a> {
    lang: Option<Option<&'a str>>,
    east_asia: Option<Option<&'a str>>,
    bidi: Option<Option<&'a str>>,
    no_proof: Option<bool>,
}

const MAX_KERNING_HALF_PT: u32 = 3276;
const W14_TYPO_LOCALS: [&str; 5] = [
    "ligatures",
    "numForm",
    "numSpacing",
    "stylisticSets",
    "cntxtAlts",
];

pub(crate) struct TypographyPrefixes {
    w14: String,
    pub(crate) rocx: String,
    pub(crate) mc: String,
}

struct RunTypographySpec<'a> {
    opentype: Option<OpenTypeFeatureSettings>,
    variations: Option<&'a [FontVariationCoord]>,
    char_scale_pct: Option<Option<u16>>,
    kerning_min_half_pt: Option<Option<u32>>,
    prefixes: &'a TypographyPrefixes,
}

struct SetRunLanguageInput<'a> {
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    lang: Option<&'a Option<String>>,
    east_asia: Option<&'a Option<String>>,
    bidi: Option<&'a Option<String>>,
    no_proof: Option<bool>,
}

struct DocLanguageRewriteCtx<'a> {
    spec: RunLanguageSpec<'a>,
    builder: &'a WmlBuilder,
    alloc: &'a mut NodeIdAllocator,
    dirty_nodes: Vec<NodeId>,
}

struct SetRunTypographyInput<'a> {
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    opentype: Option<OpenTypeFeatureSettings>,
    variations: Option<&'a [FontVariationCoord]>,
    char_scale_pct: Option<Option<u16>>,
    kerning_min_half_pt: Option<Option<u32>>,
}

struct SetParagraphPropsInput<'a> {
    paragraph_id: NodeId,
    properties: &'a [OoxmlProperty],
    suppress_line_numbers: Option<bool>,
    suppress_auto_hyphens: Option<bool>,
}

pub(crate) struct BorderAttrsInput<'a> {
    pub local_name: &'a str,
    pub val: &'a str,
    pub size_eighths_pt: Option<u32>,
    pub space_pt: Option<u32>,
    pub color: Option<&'a str>,
    pub theme_color: Option<&'a str>,
    pub theme_tint: Option<&'a str>,
    pub theme_shade: Option<&'a str>,
    pub shadow: Option<bool>,
    pub frame: Option<bool>,
}

type SiblingPara<'a> = (usize, &'a Arc<OoxmlElement>);

struct DropCapTxCtx<'a> {
    pkg: &'a mut OoxmlPackage,
    index: &'a mut PartIndex,
    target_part: &'a PartId,
    part: &'a OoxmlPart,
    parent: &'a Arc<OoxmlElement>,
    alloc: &'a mut NodeIdAllocator,
}

#[cfg(test)]
mod tests;

pub(crate) use root_typography_namespaces::apply_style_typography;
