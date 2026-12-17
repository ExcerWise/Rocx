//! Content control (`w:sdt`) insertion, value update, property mutation, and removal operations.

use std::collections::BTreeMap;
use std::sync::Arc;

use rocx_contracts::{EngineError, FormValidationRule, NodeId, OoxmlSignatureProvider, PartId};
use serde::{Deserialize, Serialize};

use crate::errors::StoreRejection;
use crate::namespaces::{PrefixTag, ROCX_EXT_NS, XmlNamespace};
use crate::opc::{REL_TYPE_IMAGE, TargetMode};
use crate::opc_names::rels_part_for;
use crate::ops::drawing::{
    PicturePartsArgs, allocate_media_part_id, allocate_unique_doc_pr_id, build_doc_pr,
    build_graphic_subtree, collect_drawing_rel_ids, ensure_drawing_ns_bindings,
    gc_removed_drawing_rel, map_store_err, push_unique_part, relative_media_target,
    remove_unprefixed_attr, unprefixed_attr, upsert_unprefixed_attr, validate_image_payload,
    wp_elem,
};
use crate::ops::fields::{allocate_unique_sdt_id, sdt_is_locked};
pub use crate::ops::form_validation::validate_form_field_value;
use crate::ops::form_validation::validate_form_rule_definition;
use crate::ops::links::{RelsAttrBuilder, check_field_balance_for_range};
use crate::ops::table::is_valid_block_container;
use crate::ops::text::{
    InlineInsertOptions, check_block_subtree_removable, elem_utf16_len,
    insert_inline_nodes_at_offset, is_run_like, is_skipped_inline, is_transparent_inline_wrapper,
    require_paragraph_editable, sdt_content_index, split_paragraph_runs_at,
    validate_inline_plain_text,
};
use crate::ops::{
    AppliedOpSummary, ImpactClass, TreeDocOp, WmlBuilder, ancestor_sdt_lock,
    clone_subtree_fresh_ids, collect_subtree_ids, commit_part_to_package,
    ensure_ns_bindings_if_absent, find_element_indexed, find_ppr, find_rpr, has_revision_ancestor,
    is_ppr, replace_element_in_part, sdt_own_lock_state, subtree_has_locked_sdt,
    subtree_has_revision_markup, validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{add_relationship, ensure_part, ensure_raw_part};
use crate::revision_view::project_final_paragraph_text;
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    PartIndex,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::is_valid_xml_text;
use crate::xpath::{
    DataBindingSpec, XPathExpr, XPathTarget, clone_xpath_item_in_part, evaluate_xpath_read,
    evaluate_xpath_targets, evaluate_xpath_write, parse_data_binding, parse_prefix_mappings,
    parse_xpath, remove_xpath_item_in_part, reorder_xpath_items_in_part, resolve_custom_xml_parts,
};

const MAX_INLINE_DEPTH: usize = 32;
const MAX_LIST_ITEMS: usize = 10_000;
const MAX_SDT_WALK_DEPTH: usize = 256;
const DEFAULT_PICTURE_EMU: i64 = 1_828_800;
const MIN_PICTURE_EMU: i64 = 457_200;
const MAX_PICTURE_EMU: i64 = 5_486_400;

const SDT_PR_SEQUENCE: [&str; 11] = [
    "rPr",
    "alias",
    "tag",
    "id",
    "lock",
    "placeholder",
    "temporary",
    "showingPlcHdr",
    "dataBinding",
    "label",
    "tabIndex",
];

/// Lock policy applied on a content control (`<w:lock w:val="..."/>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ContentControlLock {
    /// Content and SDT wrapper can both be edited and deleted (`w:lock` omitted).
    Unlocked,
    /// SDT wrapper cannot be deleted (`w:lock w:val="sdtLocked"`), content remains editable.
    SdtLocked,
    /// Content inside SDT cannot be edited (`w:lock w:val="contentLocked"`), SDT may be deleted.
    ContentLocked,
    /// Neither SDT wrapper deletion nor content editing is permitted (`w:lock w:val="sdtContentLocked"`).
    SdtContentLocked,
}

impl ContentControlLock {
    /// Returns the OOXML `w:val` token for this lock policy, or `None` when unlocked.
    #[must_use]
    pub const fn as_wml_str(self) -> Option<&'static str> {
        match self {
            Self::Unlocked => None,
            Self::SdtLocked => Some("sdtLocked"),
            Self::ContentLocked => Some("contentLocked"),
            Self::SdtContentLocked => Some("sdtContentLocked"),
        }
    }
}

/// Option entry inside a dropdown or combo-box content control (`w:listItem`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContentControlListItem {
    /// Human-readable display label (`w:displayText`).
    pub display_text: String,
    /// Underlying selection value (`w:value`).
    pub value: String,
}

/// Structural type of a content control (`w:sdtPr` child discriminator).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContentControlKind {
    /// Plain text control (`<w:text/>`).
    PlainText,
    /// Rich text control (`<w:richText/>`).
    RichText,
    /// Word 2010+ checkbox control (`<w14:checkbox>`).
    Checkbox {
        /// Initial checked state (`<w14:checked w14:val="0"|"1"/>`).
        checked: bool,
    },
    /// Drop-down list (`<w:dropDownList>`) or combo box (`<w:comboBox>`).
    Dropdown {
        /// Available selectable entries.
        items: Vec<ContentControlListItem>,
        /// When `true`, creates a `<w:comboBox>` allowing custom values; otherwise `<w:dropDownList>`.
        combo_box: bool,
    },
    /// Date picker control (`<w:date>`).
    Date {
        /// Optional display format (`<w:dateFormat w:val="..."/>`).
        format: Option<String>,
        /// Optional language ID (`<w:lid w:val="..."/>`).
        locale: Option<String>,
    },
    /// Picture content control (`<w:picture/>`).
    Picture,
    /// Digital signature line content control (`<w:docPartObj><w:docPartGallery w:val="Signature Line"/></w:docPartObj>`).
    SignatureLine,
    /// Group protection container (`<w:group/>`).
    Group,
    /// Equation gallery control (`<w:equation/>`).
    Equation,
    /// Citation gallery control (`<w:citation/>`).
    Citation,
    /// Bibliography gallery control (`<w:bibliography/>`).
    Bibliography,
    /// Building block document part object (`<w:docPartObj>`).
    DocPartObj {
        /// Optional gallery name (`<w:docPartGallery w:val="..."/>`).
        gallery: Option<String>,
        /// Optional category name (`<w:docPartCategory w:val="..."/>`).
        category: Option<String>,
        /// Unique building block flag (`<w:docPartUnique/>`).
        unique: bool,
    },
    /// Building block document part list (`<w:docPartList>`).
    DocPartList {
        /// Optional gallery name (`<w:docPartGallery w:val="..."/>`).
        gallery: Option<String>,
        /// Optional category name (`<w:docPartCategory w:val="..."/>`).
        category: Option<String>,
        /// Unique building block flag (`<w:docPartUnique/>`).
        unique: bool,
    },
    /// Word 2013+ repeating section (`<w15:repeatingSection>`).
    RepeatingSection {
        /// Optional section title (`<w15:sectionTitle w15:val="..."/>`).
        section_title: Option<String>,
        /// Whether inserting/deleting items is permitted (`!<w15:doNotAllowInsertDeleteSection/>`).
        allow_insert_delete: bool,
    },
    /// Word 2013+ repeating section item (`<w15:repeatingSectionItem/>`).
    RepeatingSectionItem,
}

/// Typed value payload accepted by `TreeDocOp::SetContentControlValue`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContentControlValue {
    /// Plain or rich text content.
    Text(String),
    /// Checkbox toggle (`w14:checked` + rendered glyph).
    Checkbox(bool),
    /// Dropdown / combo-box selection matching `value` (or `display_text`).
    ListValue(String),
    /// Date selection with optional `w:fullDate` attribute and displayed text.
    Date {
        /// ISO-8601 full date string stored on `<w:date w:fullDate="..."/>`.
        full_date: Option<String>,
        /// Displayed text placed inside `<w:sdtContent>`.
        display_text: String,
    },
    /// Picture payload embedded inside a `<w:picture/>` SDT.
    Picture {
        /// Raw raster/SVG image bytes stored in `word/media/*`.
        image_bytes: Vec<u8>,
        /// Allowlisted image MIME content type (for example `"image/png"`).
        content_type: String,
        /// Optional alternative description (`wp:docPr/@descr`).
        alt_text: Option<String>,
    },
    /// Standalone alternative-text update for an existing picture inside a `<w:picture/>` SDT.
    PictureAltText(Option<String>),
}

/// Parsed form metadata extracted from `<w:sdtPr>`.
#[derive(Debug, Clone, PartialEq)]
pub struct SdtFormProps {
    /// Lock policy on `<w:lock>`.
    pub lock: ContentControlLock,
    /// Optional placeholder prompt (`<w:placeholder>`).
    pub placeholder: Option<String>,
    /// True when `<w:showingPlcHdr/>` is active.
    pub showing_placeholder: bool,
    /// Optional explicit tab index (`<w:tabIndex w:val="..."/>`).
    pub tab_index: Option<u32>,
    /// True when `required="1"` is set in `<rocx:formValidation>`.
    pub required: bool,
    /// Optional client-side validation rule in `<rocx:formValidation>`.
    pub validation: Option<FormValidationRule>,
}

/// Deterministic summary of a document content control returned by [`list_document_content_controls`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContentControlSummary {
    /// Canonical `<w:sdt>` [`NodeId`].
    pub sdt_id: NodeId,
    /// Owning OPC story part (`word/document.xml`, header, footer, footnote, or endnote).
    pub part_id: PartId,
    /// Resolved control kind across all 7 supported SDT types.
    pub kind: ContentControlKind,
    /// Optional friendly title (`<w:alias w:val="..."/>`).
    pub alias: Option<String>,
    /// Optional programmatic tag (`<w:tag w:val="..."/>`).
    pub tag: Option<String>,
    /// Lock policy (`Unlocked`, `SdtLocked`, `ContentLocked`, `SdtContentLocked`).
    pub lock: ContentControlLock,
    /// Optional placeholder text (`<w:placeholder>`).
    pub placeholder: Option<String>,
    /// True when `<w:showingPlcHdr/>` is currently active.
    pub showing_placeholder: bool,
    /// Optional explicit tab navigation order (`<w:tabIndex w:val="..."/>`).
    pub tab_index: Option<u32>,
    /// True when the field is marked required.
    pub required: bool,
    /// Optional client-side validation rule.
    pub validation: Option<FormValidationRule>,
    /// Current entered plain-text / display value (empty string when showing placeholder).
    pub current_value: String,
    /// Optional ISO-8601 full date for `Date` controls.
    pub full_date: Option<String>,
    /// Optional picture alternative text (`wp:docPr/@descr`) for `Picture` controls.
    pub picture_alt: Option<String>,
    /// Validation error message when the current value fails validation, if any.
    pub validation_error: Option<String>,
    /// True when the control resides inside a `<w:tc>` table cell.
    pub in_table_cell: bool,
    /// Zero-based document traversal ordinal.
    pub document_order: usize,
}

mod kind_pr_elem;
pub use self::kind_pr_elem::{
    authorize_signature_control_kind, authorize_signature_sdt_provider, is_signature_sdt,
    reject_if_signature_control_kind,
};
use self::kind_pr_elem::{
    build_form_validation_elem, build_kind_pr_elem, build_placeholder_elem, build_sdt_pr,
    check_nested_sdt_elem, check_transparent_wrapper_elem, default_inline_nodes_for_kind,
    elem_is_signature_marker, kind_accepts_initial_placeholder, validate_sdt_kind_inputs, w14_attr,
    w14_elem,
};

mod sdt_operations;
use self::sdt_operations::{
    apply_insert_content_control_block, apply_insert_content_control_inline,
    build_updated_sdt_content, check_sdt_non_overlapping, check_signature_sdt_target,
    classify_sdt_type, find_sdt_pr, is_block_level_sdt, validate_insert_sdt_args,
};

mod content_control;
use self::content_control::{
    apply_set_content_control_value, clear_showing_plc_hdr, read_placeholder_text,
    resolve_dropdown_display, set_or_clear_showing_plc_hdr, update_checkbox_pr,
    update_date_pr_full_date,
};

mod content_control_properties;
use self::content_control_properties::{
    apply_remove_content_control, apply_set_content_control_properties, find_picture_alt_in_elem,
    insert_sdt_pr_child_in_schema_order, is_non_form_gallery_sdt, read_sdt_kind_and_meta,
    sdt_contains_picture_blip,
};
pub use self::content_control_properties::{is_form_eligible_sdt, parse_sdt_form_props};

mod sdt_op;
pub(crate) use self::sdt_op::{
    ancestor_data_bound_sdt_resolvable, apply_sdt_op_inner, extract_sdt_display_text,
    sdt_binding_is_resolvable, sdt_has_w15_kind,
};
pub use self::sdt_op::{
    apply_sdt_op_with_signature_provider, inline_sdt_at_utf16, inline_sdt_start_utf16,
    list_document_content_controls,
};
use self::sdt_op::{
    apply_xml_value_to_sdt_element, bound_xml_string_for_value, collect_bound_sdt_ids,
    is_story_part_for_forms, resolve_binding_spec, resolve_sdt_binding_target,
};

mod repeating;
pub(crate) use self::repeating::sync_bound_sdts_for_paragraph;
use self::repeating::{
    apply_duplicate_repeating_section_item, apply_insert_repeating_section_item,
    apply_remove_repeating_section_item, apply_reorder_repeating_section_item,
    write_back_and_refresh_siblings,
};
pub use self::repeating::{sync_sdts_from_custom_xml, update_custom_xml_node_and_sync};

struct SdtPrBuildArgs<'a> {
    alias: Option<&'a str>,
    tag: Option<&'a str>,
    lock: Option<ContentControlLock>,
    kind: &'a ContentControlKind,
    placeholder: Option<&'a str>,
    showing_placeholder: bool,
    tab_index: Option<u32>,
    required: bool,
    validation: Option<&'a FormValidationRule>,
}

struct WrapSdtTarget<'a> {
    q_start: usize,
    q_end: usize,
    sdt_id: NodeId,
    sdt_pr: &'a Arc<OoxmlElement>,
}

struct InsertSdtArgs<'a> {
    anchor_id: NodeId,
    range: Option<(usize, usize)>,
    kind: &'a ContentControlKind,
    alias: Option<&'a str>,
    tag: Option<&'a str>,
    lock: Option<ContentControlLock>,
    insert_after: bool,
    placeholder: Option<&'a str>,
    tab_index: Option<u32>,
    required: bool,
    validation: Option<&'a FormValidationRule>,
    signature_provider: Option<&'a dyn OoxmlSignatureProvider>,
}

#[derive(Clone, Copy)]
enum SdtTypeTag {
    PlainText,
    RichText,
    Checkbox,
    DropDown { combo_box: bool },
    Date,
    Picture,
    Gallery,
}

struct SdtContentUpdate<'a> {
    sdt: &'a OoxmlElement,
    content: &'a OoxmlElement,
    value_text: &'a str,
    allow_newlines: bool,
}

struct PictureSdtValueArgs<'a> {
    sdt: Arc<OoxmlElement>,
    content_idx: usize,
    image_bytes: &'a [u8],
    content_type: &'a str,
    alt_text: Option<&'a str>,
}

struct SdtPropsUpdateArgs<'a> {
    sdt_id: NodeId,
    alias: Option<&'a Option<String>>,
    tag: Option<&'a Option<String>>,
    lock: Option<ContentControlLock>,
    placeholder: Option<&'a Option<String>>,
    tab_index: Option<&'a Option<u32>>,
    required: Option<bool>,
    validation: Option<&'a Option<FormValidationRule>>,
    kind: Option<&'a ContentControlKind>,
    signature_provider: Option<&'a dyn OoxmlSignatureProvider>,
}

#[derive(Clone)]
struct ResolvedDataBinding {
    custom_xml_part_id: PartId,
    target: XPathTarget,
    expr: XPathExpr,
    prefixes: BTreeMap<String, String>,
    context_path: Option<Vec<usize>>,
}

type ResolvedBindingTargets = (
    PartId,
    Vec<XPathTarget>,
    XPathExpr,
    BTreeMap<String, String>,
);

#[cfg(test)]
mod tests;
