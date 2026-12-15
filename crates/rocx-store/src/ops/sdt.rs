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
    parse_xpath, remove_xpath_item_in_part, reorder_xpath_items_in_part,
    resolve_custom_xml_parts,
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

fn is_signature_control_kind_str(raw_kind: &str) -> bool {
    let norm = raw_kind.trim().to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "signature"
            | "signatureline"
            | "signature_line"
            | "digitalsignature"
            | "digital_signature"
            | "sig"
    )
}

/// Checks whether Signature Line SDT authoring/modification is authorized by `signature_provider`.
///
/// Fails closed with `"digital signature content controls are not supported"` when
/// `signature_provider` is `None` or returns [`EngineError::DigitalSignatureUnsupported`].
pub fn authorize_signature_sdt_provider(
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<(), StoreRejection> {
    let Some(provider) = signature_provider else {
        return Err(StoreRejection::InvalidOperation(
            "digital signature content controls are not supported".to_owned(),
        ));
    };
    match provider.authorize_signature_line_sdt() {
        Ok(()) => Ok(()),
        Err(EngineError::DigitalSignatureUnsupported) => Err(StoreRejection::InvalidOperation(
            "digital signature content controls are not supported".to_owned(),
        )),
        Err(err) => Err(StoreRejection::InvalidOperation(err.to_string())),
    }
}

/// Authorizes an explicit SDT control kind string against an optional [`OoxmlSignatureProvider`].
///
/// Non-signature kinds always succeed; signature kinds fail closed unless authorized.
pub fn authorize_signature_control_kind(
    raw_kind: &str,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<(), StoreRejection> {
    if is_signature_control_kind_str(raw_kind) {
        return authorize_signature_sdt_provider(signature_provider);
    }
    Ok(())
}

/// Rejects explicit requests to create or treat an SDT as a digital signature field.
pub fn reject_if_signature_control_kind(raw_kind: &str) -> Result<(), StoreRejection> {
    authorize_signature_control_kind(raw_kind, None)
}

fn elem_is_signature_marker(elem: &OoxmlElement) -> bool {
    let local = elem.local_name.as_ref();
    if local.eq_ignore_ascii_case("signatureline")
        || local.eq_ignore_ascii_case("signature")
        || local.eq_ignore_ascii_case("signaturesetup")
    {
        return true;
    }
    if elem.is_wml("docPartObj") {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|g| {
                g.is_wml("docPartGallery")
                    && g.wml_attr("val").is_some_and(|v| {
                        v.eq_ignore_ascii_case("Signature Line")
                            || v.eq_ignore_ascii_case("Signatures")
                    })
            });
    }
    false
}

/// Returns `true` when `sdt` represents a digital signature line or signature SDT.
#[must_use]
pub fn is_signature_sdt(sdt: &OoxmlElement) -> bool {
    fn walk(elem: &OoxmlElement, depth: usize) -> bool {
        if depth > 24 {
            return false;
        }
        if elem_is_signature_marker(elem) {
            return true;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ce| walk(ce, depth + 1))
    }
    if let Some((_, pr)) = find_sdt_pr(sdt)
        && walk(pr, 0)
    {
        return true;
    }
    sdt_content_index(sdt)
        .and_then(|idx| sdt.children[idx].as_element())
        .is_some_and(|c| walk(c, 0))
}

fn w14_elem(
    alloc: &mut NodeIdAllocator,
    kind: NodeKind,
    local_name: &str,
    attributes: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind,
        prefix_tag: PrefixTag::W14,
        namespace: XmlNamespace::W14,
        local_name: Arc::from(local_name),
        meta: None,
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

fn w14_attr(local_name: &str, value: impl Into<Box<str>>) -> OoxmlAttribute {
    OoxmlAttribute::new(XmlNamespace::W14, local_name, Some(Arc::from("w14")), value)
}

fn w15_elem(
    alloc: &mut NodeIdAllocator,
    local_name: &str,
    attributes: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W15,
        namespace: XmlNamespace::W15,
        local_name: Arc::from(local_name),
        meta: None,
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

fn w15_attr(local_name: &str, value: impl Into<Box<str>>) -> OoxmlAttribute {
    OoxmlAttribute::new(XmlNamespace::W15, local_name, Some(Arc::from("w15")), value)
}

fn validate_doc_part_fields(
    gallery: Option<&str>,
    category: Option<&str>,
) -> Result<(), StoreRejection> {
    if let Some(g) = gallery {
        validate_non_empty_xml("docPartGallery", g)?;
        validate_inline_plain_text("docPartGallery", g)?;
    }
    if let Some(c) = category {
        validate_non_empty_xml("docPartCategory", c)?;
        validate_inline_plain_text("docPartCategory", c)?;
    }
    Ok(())
}

fn validate_sdt_kind_inputs(kind: &ContentControlKind) -> Result<(), StoreRejection> {
    match kind {
        ContentControlKind::PlainText
        | ContentControlKind::RichText
        | ContentControlKind::Checkbox { .. }
        | ContentControlKind::Picture
        | ContentControlKind::SignatureLine
        | ContentControlKind::Group
        | ContentControlKind::Equation
        | ContentControlKind::Citation
        | ContentControlKind::Bibliography
        | ContentControlKind::RepeatingSectionItem => Ok(()),
        ContentControlKind::DocPartObj {
            gallery, category, ..
        }
        | ContentControlKind::DocPartList {
            gallery, category, ..
        } => validate_doc_part_fields(gallery.as_deref(), category.as_deref()),
        ContentControlKind::RepeatingSection { section_title, .. } => {
            if let Some(t) = section_title {
                validate_non_empty_xml("repeatingSection title", t)?;
                validate_inline_plain_text("repeatingSection title", t)?;
            }
            Ok(())
        }
        ContentControlKind::Dropdown { items, .. } => {
            if items.len() > MAX_LIST_ITEMS {
                return Err(StoreRejection::InvalidArgs(format!(
                    "dropdown list item count exceeds {MAX_LIST_ITEMS}"
                )));
            }
            for item in items {
                validate_non_empty_xml("list item display_text", &item.display_text)?;
                validate_inline_plain_text("list item display_text", &item.display_text)?;
                validate_inline_plain_text("list item value", &item.value)?;
            }
            Ok(())
        }
        ContentControlKind::Date { format, locale } => {
            if let Some(f) = format {
                validate_non_empty_xml("date format", f)?;
                validate_inline_plain_text("date format", f)?;
            }
            if let Some(l) = locale {
                validate_non_empty_xml("date locale", l)?;
                validate_inline_plain_text("date locale", l)?;
            }
            Ok(())
        }
    }
}

fn build_doc_part_elem(
    local_name: &str,
    gallery: Option<&str>,
    category: Option<&str>,
    unique: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut ch = Vec::new();
    if let Some(g) = gallery {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "docPartGallery",
            vec![builder.attr("val", g)],
            Vec::new(),
        )));
    }
    if let Some(c) = category {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "docPartCategory",
            vec![builder.attr("val", c)],
            Vec::new(),
        )));
    }
    if unique {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "docPartUnique",
            Vec::new(),
            Vec::new(),
        )));
    }
    builder.generic_wml(alloc.alloc(), local_name, Vec::new(), ch)
}

fn build_kind_pr_elem(
    kind: &ContentControlKind,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    match kind {
        ContentControlKind::PlainText => builder.elem(
            alloc.alloc(),
            NodeKind::ContentControlText,
            "text",
            Vec::new(),
            Vec::new(),
        ),
        ContentControlKind::RichText => {
            builder.generic_wml(alloc.alloc(), "richText", Vec::new(), Vec::new())
        }
        ContentControlKind::Checkbox { checked } => {
            let chk = w14_elem(
                alloc,
                NodeKind::ContentControlChecked,
                "checked",
                vec![w14_attr("val", if *checked { "1" } else { "0" })],
                Vec::new(),
            );
            let checked_state = w14_elem(
                alloc,
                NodeKind::ContentControlCheckedState,
                "checkedState",
                vec![w14_attr("val", "2612"), w14_attr("font", "MS Gothic")],
                Vec::new(),
            );
            let unchecked_state = w14_elem(
                alloc,
                NodeKind::ContentControlUncheckedState,
                "uncheckedState",
                vec![w14_attr("val", "2610"), w14_attr("font", "MS Gothic")],
                Vec::new(),
            );
            w14_elem(
                alloc,
                NodeKind::ContentControlCheckbox,
                "checkbox",
                Vec::new(),
                vec![
                    OoxmlNode::Element(chk),
                    OoxmlNode::Element(checked_state),
                    OoxmlNode::Element(unchecked_state),
                ],
            )
        }
        ContentControlKind::Dropdown { items, combo_box } => {
            let list_nodes: Vec<OoxmlNode> = items
                .iter()
                .map(|item| {
                    OoxmlNode::Element(builder.elem(
                        alloc.alloc(),
                        NodeKind::ContentControlListItem,
                        "listItem",
                        vec![
                            builder.attr("displayText", item.display_text.as_str()),
                            builder.attr("value", item.value.as_str()),
                        ],
                        Vec::new(),
                    ))
                })
                .collect();
            let (nk, local) = if *combo_box {
                (NodeKind::ContentControlComboBox, "comboBox")
            } else {
                (NodeKind::ContentControlDropDownList, "dropDownList")
            };
            builder.elem(alloc.alloc(), nk, local, Vec::new(), list_nodes)
        }
        ContentControlKind::Date { format, locale } => {
            let mut ch = Vec::new();
            if let Some(fmt) = format {
                ch.push(OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::ContentControlDateFormat,
                    "dateFormat",
                    vec![builder.attr("val", fmt.as_str())],
                    Vec::new(),
                )));
            }
            if let Some(lid) = locale {
                ch.push(OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::ContentControlLid,
                    "lid",
                    vec![builder.attr("val", lid.as_str())],
                    Vec::new(),
                )));
            }
            builder.elem(
                alloc.alloc(),
                NodeKind::ContentControlDate,
                "date",
                Vec::new(),
                ch,
            )
        }
        ContentControlKind::Picture => builder.elem(
            alloc.alloc(),
            NodeKind::ContentControlPicture,
            "picture",
            Vec::new(),
            Vec::new(),
        ),
        ContentControlKind::SignatureLine => {
            let gallery = builder.generic_wml(
                alloc.alloc(),
                "docPartGallery",
                vec![builder.attr("val", "Signature Line")],
                Vec::new(),
            );
            builder.generic_wml(
                alloc.alloc(),
                "docPartObj",
                Vec::new(),
                vec![OoxmlNode::Element(gallery)],
            )
        }
        ContentControlKind::Group => {
            builder.generic_wml(alloc.alloc(), "group", Vec::new(), Vec::new())
        }
        ContentControlKind::Equation => {
            builder.generic_wml(alloc.alloc(), "equation", Vec::new(), Vec::new())
        }
        ContentControlKind::Citation => {
            builder.generic_wml(alloc.alloc(), "citation", Vec::new(), Vec::new())
        }
        ContentControlKind::Bibliography => {
            builder.generic_wml(alloc.alloc(), "bibliography", Vec::new(), Vec::new())
        }
        ContentControlKind::DocPartObj {
            gallery,
            category,
            unique,
        } => build_doc_part_elem(
            "docPartObj",
            gallery.as_deref(),
            category.as_deref(),
            *unique,
            builder,
            alloc,
        ),
        ContentControlKind::DocPartList {
            gallery,
            category,
            unique,
        } => build_doc_part_elem(
            "docPartList",
            gallery.as_deref(),
            category.as_deref(),
            *unique,
            builder,
            alloc,
        ),
        ContentControlKind::RepeatingSection {
            section_title,
            allow_insert_delete,
        } => {
            let mut ch = Vec::new();
            if let Some(title) = section_title {
                ch.push(OoxmlNode::Element(w15_elem(
                    alloc,
                    "sectionTitle",
                    vec![w15_attr("val", title.as_str())],
                    Vec::new(),
                )));
            }
            if !allow_insert_delete {
                ch.push(OoxmlNode::Element(w15_elem(
                    alloc,
                    "doNotAllowInsertDeleteSection",
                    Vec::new(),
                    Vec::new(),
                )));
            }
            w15_elem(alloc, "repeatingSection", Vec::new(), ch)
        }
        ContentControlKind::RepeatingSectionItem => {
            w15_elem(alloc, "repeatingSectionItem", Vec::new(), Vec::new())
        }
    }
}

fn build_placeholder_elem(
    text: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let doc_part = builder.generic_wml(
        alloc.alloc(),
        "docPart",
        vec![builder.attr("val", text)],
        Vec::new(),
    );
    builder.generic_wml(
        alloc.alloc(),
        "placeholder",
        Vec::new(),
        vec![OoxmlNode::Element(doc_part)],
    )
}

fn build_form_validation_elem(
    required: bool,
    validation: Option<&FormValidationRule>,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let rule = validation.unwrap_or(&FormValidationRule::None);
    if !required && matches!(rule, FormValidationRule::None) {
        return None;
    }
    let mut attrs = Vec::new();
    if required {
        attrs.push(unprefixed_attr("required", "1"));
    }
    match rule {
        FormValidationRule::None => attrs.push(unprefixed_attr("rule", "none")),
        FormValidationRule::Email => attrs.push(unprefixed_attr("rule", "email")),
        FormValidationRule::Phone => attrs.push(unprefixed_attr("rule", "phone")),
        FormValidationRule::ZipCode => attrs.push(unprefixed_attr("rule", "zipCode")),
        FormValidationRule::NumberRange { min, max } => {
            attrs.push(unprefixed_attr("rule", "numberRange"));
            if let Some(lo) = min {
                attrs.push(unprefixed_attr("min", lo.to_string()));
            }
            if let Some(hi) = max {
                attrs.push(unprefixed_attr("max", hi.to_string()));
            }
        }
        FormValidationRule::Regex { pattern, message } => {
            attrs.push(unprefixed_attr("rule", "regex"));
            attrs.push(unprefixed_attr("pattern", pattern.as_str()));
            if let Some(msg) = message {
                attrs.push(unprefixed_attr("message", msg.as_str()));
            }
        }
    }
    Some(Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
        local_name: Arc::from("formValidation"),
        meta: ElementMeta::from_parts(
            Some(Arc::from("rocx")),
            Arc::from([NamespaceBinding {
                prefix: "rocx".to_owned(),
                namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
            }]),
        ),
        attributes: attrs.into_boxed_slice(),
        children: Box::new([]),
    }))
}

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

fn build_sdt_pr(
    part: &OoxmlPart,
    args: &SdtPrBuildArgs<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children = Vec::new();
    if let Some(a) = args.alias {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "alias",
            vec![builder.attr("val", a)],
            Vec::new(),
        )));
    }
    if let Some(t) = args.tag {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tag",
            vec![builder.attr("val", t)],
            Vec::new(),
        )));
    }
    let sdt_num_id = allocate_unique_sdt_id(part);
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "id",
        vec![builder.attr("val", sdt_num_id.to_string())],
        Vec::new(),
    )));
    if let Some(l) = args.lock
        && let Some(val) = l.as_wml_str()
    {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "lock",
            vec![builder.attr("val", val)],
            Vec::new(),
        )));
    }
    if let Some(ph) = args.placeholder {
        children.push(OoxmlNode::Element(build_placeholder_elem(
            ph, builder, alloc,
        )));
    }
    if args.showing_placeholder {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "showingPlcHdr",
            Vec::new(),
            Vec::new(),
        )));
    }
    if let Some(tab) = args.tab_index {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tabIndex",
            vec![builder.attr("val", tab.to_string())],
            Vec::new(),
        )));
    }
    children.push(OoxmlNode::Element(build_kind_pr_elem(
        args.kind, builder, alloc,
    )));
    if let Some(val_elem) = build_form_validation_elem(args.required, args.validation, alloc) {
        children.push(OoxmlNode::Element(val_elem));
    }
    builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlProperties,
        "sdtPr",
        Vec::new(),
        children,
    )
}

fn kind_accepts_initial_placeholder(kind: &ContentControlKind) -> bool {
    match kind {
        ContentControlKind::PlainText
        | ContentControlKind::RichText
        | ContentControlKind::Date { .. }
        | ContentControlKind::Picture
        | ContentControlKind::SignatureLine
        | ContentControlKind::Citation
        | ContentControlKind::Bibliography
        | ContentControlKind::DocPartObj { .. }
        | ContentControlKind::DocPartList { .. } => true,
        ContentControlKind::Dropdown { items, .. } => items.is_empty(),
        ContentControlKind::Checkbox { .. }
        | ContentControlKind::Group
        | ContentControlKind::Equation
        | ContentControlKind::RepeatingSection { .. }
        | ContentControlKind::RepeatingSectionItem => false,
    }
}

fn default_inline_nodes_for_kind(
    kind: &ContentControlKind,
    placeholder: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let text = match kind {
        ContentControlKind::Checkbox { checked } => {
            if *checked {
                "\u{2612}"
            } else {
                "\u{2610}"
            }
        }
        ContentControlKind::Dropdown { items, .. } => items
            .first()
            .map(|i| i.display_text.as_str())
            .or(placeholder)
            .unwrap_or(""),
        _ => placeholder.unwrap_or(""),
    };
    let run_children = if text.is_empty() {
        vec![OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Text,
            "t",
            Vec::new(),
            Vec::new(),
        ))]
    } else {
        vec![OoxmlNode::Element(builder.text_elem(alloc, text))]
    };
    vec![OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        run_children,
    ))]
}

fn subtree_has_hyperlink(elem: &OoxmlElement) -> bool {
    fn walk(elem: &OoxmlElement, depth: usize) -> bool {
        if depth > MAX_INLINE_DEPTH {
            return false;
        }
        if elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink") {
            return true;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ce| walk(ce, depth + 1))
    }
    walk(elem, 0)
}

fn check_nested_sdt_elem(
    ce: &OoxmlElement,
    q_start: usize,
    q_end: usize,
    c_start: usize,
    c_end: usize,
    depth: usize,
) -> Result<(), StoreRejection> {
    if q_start < c_end && q_end > c_start && !(q_start >= c_start && q_end <= c_end) {
        return Err(StoreRejection::InvalidOperation(
            "cannot partially overlap an existing content control".to_owned(),
        ));
    }
    let len = c_end - c_start;
    if len > 0
        && q_start >= c_start
        && q_end <= c_end
        && !(q_start == c_start && q_end == c_end)
        && let Some(idx) = sdt_content_index(ce)
        && let Some(content) = ce.children[idx].as_element()
    {
        let mut inner_cursor = 0usize;
        check_sdt_non_overlapping(
            &content.children,
            q_start - c_start,
            q_end - c_start,
            &mut inner_cursor,
            depth + 1,
        )?;
    }
    Ok(())
}

fn check_transparent_wrapper_elem(
    ce: &OoxmlElement,
    q_start: usize,
    q_end: usize,
    c_start: usize,
    c_end: usize,
    depth: usize,
) -> Result<(), StoreRejection> {
    let partially_crossed = q_start < c_end
        && q_end > c_start
        && !((q_start >= c_start && q_end <= c_end) || (q_start <= c_start && q_end >= c_end));
    if partially_crossed {
        return Err(StoreRejection::InvalidOperation(
            "cannot partially overlap an existing inline wrapper".to_owned(),
        ));
    }
    let len = c_end - c_start;
    if len > 0 && q_start >= c_start && q_end <= c_end && !(q_start == c_start && q_end == c_end) {
        let mut inner_cursor = 0usize;
        check_sdt_non_overlapping(
            &ce.children,
            q_start - c_start,
            q_end - c_start,
            &mut inner_cursor,
            depth + 1,
        )?;
    } else if q_start < c_end && q_end > c_start && subtree_has_hyperlink(ce) {
        return Err(StoreRejection::InvalidOperation(
            "cannot wrap a range inside or crossing a hyperlink in an inline SDT".to_owned(),
        ));
    }
    Ok(())
}

fn check_sdt_non_overlapping(
    children: &[OoxmlNode],
    q_start: usize,
    q_end: usize,
    cursor: &mut usize,
    depth: usize,
) -> Result<(), StoreRejection> {
    if depth > MAX_INLINE_DEPTH {
        return Ok(());
    }
    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_skipped_inline(ce) || is_ppr(ce) {
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = *cursor;
        let c_end = c_start + len;
        if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
            check_nested_sdt_elem(ce, q_start, q_end, c_start, c_end, depth)?;
        } else if is_transparent_inline_wrapper(ce) {
            check_transparent_wrapper_elem(ce, q_start, q_end, c_start, c_end, depth)?;
        } else if (ce.kind == NodeKind::Hyperlink || ce.is_wml("hyperlink"))
            && q_start < c_end
            && q_end > c_start
        {
            return Err(StoreRejection::InvalidOperation(
                "cannot wrap a range inside or crossing a hyperlink in an inline SDT".to_owned(),
            ));
        }
        *cursor = c_end;
    }
    Ok(())
}

struct WrapSdtTarget<'a> {
    q_start: usize,
    q_end: usize,
    sdt_id: NodeId,
    sdt_pr: &'a Arc<OoxmlElement>,
}

fn wrap_children_with_sdt(
    children: &[OoxmlNode],
    target: &WrapSdtTarget<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    let q_start = target.q_start;
    let q_end = target.q_end;
    let sdt_id = target.sdt_id;
    let sdt_pr = target.sdt_pr;
    if depth > MAX_INLINE_DEPTH {
        return Ok((children.to_vec(), false));
    }
    let mut cursor = 0usize;
    let mut before = Vec::new();
    let mut wrapped = Vec::new();
    let mut after = Vec::new();
    let mut inside = false;

    for child in children {
        let Some(ce) = child.as_element() else {
            if inside {
                wrapped.push(child.clone());
            } else {
                before.push(child.clone());
            }
            continue;
        };
        if is_ppr(ce) {
            before.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = c_start + len;
        if len > 0
            && q_start >= c_start
            && q_end <= c_end
            && (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && !(q_start == c_start && q_end == c_end)
            && let Some(idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[idx].as_element()
        {
            let (nested, did) = wrap_children_with_sdt(
                &content.children,
                &WrapSdtTarget {
                    q_start: q_start - c_start,
                    q_end: q_end - c_start,
                    sdt_id,
                    sdt_pr,
                },
                builder,
                alloc,
                depth + 1,
            )?;
            if did {
                let mut out = before;
                let mut next_sdt = ce.children.to_vec();
                next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
                out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
                let rem = children
                    .iter()
                    .position(|n| n.as_element().is_some_and(|e| e.id == ce.id))
                    .map_or(children.len(), |i| i + 1);
                out.extend(children[rem..].iter().cloned());
                return Ok((out, true));
            }
        } else if len > 0
            && q_start >= c_start
            && q_end <= c_end
            && is_transparent_inline_wrapper(ce)
            && !(q_start == c_start && q_end == c_end)
        {
            let (nested, did) = wrap_children_with_sdt(
                &ce.children,
                &WrapSdtTarget {
                    q_start: q_start - c_start,
                    q_end: q_end - c_start,
                    sdt_id,
                    sdt_pr,
                },
                builder,
                alloc,
                depth + 1,
            )?;
            if did {
                let mut out = before;
                out.push(OoxmlNode::Element(ce.with_children(nested)));
                let rem = children
                    .iter()
                    .position(|n| n.as_element().is_some_and(|e| e.id == ce.id))
                    .map_or(children.len(), |i| i + 1);
                out.extend(children[rem..].iter().cloned());
                return Ok((out, true));
            }
        }

        if len == 0 {
            if inside && c_start < q_end {
                wrapped.push(child.clone());
            } else if c_end <= q_start && !inside {
                before.push(child.clone());
            } else {
                after.push(child.clone());
            }
            continue;
        }
        cursor = c_end;
        if c_end <= q_start {
            before.push(child.clone());
        } else if c_start >= q_end {
            inside = false;
            after.push(child.clone());
        } else {
            inside = true;
            wrapped.push(child.clone());
            if cursor >= q_end {
                inside = false;
            }
        }
    }

    if wrapped.is_empty() {
        return Ok((children.to_vec(), false));
    }

    let sdt_content = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlContent,
        "sdtContent",
        Vec::new(),
        wrapped,
    );
    let sdt = builder.elem(
        sdt_id,
        NodeKind::ContentControl,
        "sdt",
        Vec::new(),
        vec![
            OoxmlNode::Element(Arc::clone(sdt_pr)),
            OoxmlNode::Element(sdt_content),
        ],
    );
    let mut out = before;
    out.push(OoxmlNode::Element(sdt));
    out.extend(after);
    Ok((out, true))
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

fn validate_insert_sdt_args(args: &InsertSdtArgs<'_>) -> Result<(), StoreRejection> {
    if let Some(a) = args.alias {
        validate_non_empty_xml("SDT alias", a)?;
        validate_inline_plain_text("SDT alias", a)?;
    }
    if let Some(t) = args.tag {
        validate_non_empty_xml("SDT tag", t)?;
        validate_inline_plain_text("SDT tag", t)?;
    }
    if let Some(p) = args.placeholder {
        validate_non_empty_xml("SDT placeholder", p)?;
        validate_inline_plain_text("SDT placeholder", p)?;
    }
    if let Some(rule) = args.validation {
        validate_form_rule_definition(rule).map_err(StoreRejection::InvalidArgs)?;
    }
    validate_sdt_kind_inputs(args.kind)
}

fn has_signature_sdt_ancestor(part: &OoxmlPart, index: &PartIndex, mut node_id: NodeId) -> bool {
    for _ in 0..MAX_SDT_WALK_DEPTH {
        let Some(elem) = find_element_indexed(part, index, node_id) else {
            break;
        };
        if elem.kind == NodeKind::ContentControl && is_signature_sdt(elem) {
            return true;
        }
        let Some(parent) = index.parent_of(node_id) else {
            break;
        };
        node_id = parent;
    }
    false
}

fn check_signature_sdt_ancestor(
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<(), StoreRejection> {
    if has_signature_sdt_ancestor(part, index, node_id) {
        authorize_signature_sdt_provider(signature_provider)?;
    }
    Ok(())
}

fn check_signature_sdt_target(
    sdt: &OoxmlElement,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<(), StoreRejection> {
    if is_signature_sdt(sdt) {
        authorize_signature_sdt_provider(signature_provider)?;
    }
    Ok(())
}

fn finalize_sdt_element(
    part: &OoxmlPart,
    sdt: Arc<OoxmlElement>,
    kind: &ContentControlKind,
    has_validation: bool,
) -> Arc<OoxmlElement> {
    let mut bindings: Vec<(&'static str, XmlNamespace)> = Vec::new();
    if matches!(kind, ContentControlKind::Checkbox { .. }) {
        bindings.push(("w14", XmlNamespace::W14));
    }
    if matches!(
        kind,
        ContentControlKind::RepeatingSection { .. } | ContentControlKind::RepeatingSectionItem
    ) {
        bindings.push(("w15", XmlNamespace::W15));
    }
    if has_validation {
        bindings.push(("rocx", XmlNamespace::from_uri(ROCX_EXT_NS)));
    }
    if bindings.is_empty() {
        sdt
    } else {
        ensure_ns_bindings_if_absent(part, sdt, &bindings)
    }
}

fn apply_insert_content_control_inline(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &InsertSdtArgs<'_>,
    start: usize,
    end: usize,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if start > end {
        return Err(StoreRejection::InvalidArgs(
            "InsertContentControl inline range requires start <= end".to_owned(),
        ));
    }
    if matches!(
        args.kind,
        ContentControlKind::RepeatingSection { .. } | ContentControlKind::RepeatingSectionItem
    ) {
        return Err(StoreRejection::InvalidOperation(
            "repeatingSection and repeatingSectionItem require block placement (range = None)"
                .to_owned(),
        ));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    check_signature_sdt_ancestor(&part, index, args.anchor_id, args.signature_provider)?;
    if matches!(args.kind, ContentControlKind::SignatureLine) {
        authorize_signature_sdt_provider(args.signature_provider)?;
    }
    let para = require_paragraph_editable(&part, index, args.anchor_id, start, end, true)?;
    let builder = WmlBuilder::for_part(&part);
    let showing_placeholder =
        start == end && args.placeholder.is_some() && kind_accepts_initial_placeholder(args.kind);
    let has_validation = args.required
        || args
            .validation
            .is_some_and(|r| !matches!(r, FormValidationRule::None));
    let sdt_pr = build_sdt_pr(
        &part,
        &SdtPrBuildArgs {
            alias: args.alias,
            tag: args.tag,
            lock: args.lock,
            kind: args.kind,
            placeholder: args.placeholder,
            showing_placeholder,
            tab_index: args.tab_index,
            required: args.required,
            validation: args.validation,
        },
        &builder,
        alloc,
    );
    let sdt_id = alloc.alloc();

    let updated_para = if start == end {
        let ph_text = showing_placeholder.then_some(args.placeholder).flatten();
        let inline_nodes = default_inline_nodes_for_kind(args.kind, ph_text, &builder, alloc);
        let sdt_content = builder.elem(
            alloc.alloc(),
            NodeKind::ContentControlContent,
            "sdtContent",
            Vec::new(),
            inline_nodes,
        );
        let raw_sdt = builder.elem(
            sdt_id,
            NodeKind::ContentControl,
            "sdt",
            Vec::new(),
            vec![OoxmlNode::Element(sdt_pr), OoxmlNode::Element(sdt_content)],
        );
        let sdt = finalize_sdt_element(&part, raw_sdt, args.kind, has_validation);
        insert_inline_nodes_at_offset(
            para,
            start,
            vec![OoxmlNode::Element(sdt)],
            InlineInsertOptions {
                allow_inside_hyperlink: false,
                allow_inside_sdt: true,
            },
            &builder,
            alloc,
        )?
    } else {
        let mut cursor = 0usize;
        check_sdt_non_overlapping(&para.children, start, end, &mut cursor, 0)?;
        check_field_balance_for_range(&para.children, start, end)?;
        let split_start = split_paragraph_runs_at(para, start, &builder, alloc)?;
        let split_both = split_paragraph_runs_at(&split_start, end, &builder, alloc)?;
        let pr_final = finalize_sdt_element(&part, sdt_pr, args.kind, has_validation);
        let (next_children, did_wrap) = wrap_children_with_sdt(
            &split_both.children,
            &WrapSdtTarget {
                q_start: start,
                q_end: end,
                sdt_id,
                sdt_pr: &pr_final,
            },
            &builder,
            alloc,
            0,
        )?;
        if !did_wrap {
            return Err(StoreRejection::InvalidOperation(
                "could not wrap target range in content control".to_owned(),
            ));
        }
        split_both.with_children(next_children)
    };

    let updated_part = replace_element_in_part(&part, index, args.anchor_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![args.anchor_id],
        created_nodes: vec![sdt_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_insert_content_control_block(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &InsertSdtArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let anchor =
        find_element_indexed(&part, index, args.anchor_id).ok_or(StoreRejection::NodeNotFound)?;
    if !matches!(
        anchor.kind,
        NodeKind::Paragraph | NodeKind::Table | NodeKind::ContentControl
    ) {
        return Err(StoreRejection::InvalidOperation(
            "block InsertContentControl anchor must be a paragraph, table, or content control"
                .to_owned(),
        ));
    }
    check_signature_sdt_ancestor(&part, index, args.anchor_id, args.signature_provider)?;
    if matches!(args.kind, ContentControlKind::SignatureLine) {
        authorize_signature_sdt_provider(args.signature_provider)?;
    }
    if has_revision_ancestor(&part, index, args.anchor_id) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, args.anchor_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }
    let loc = index
        .location(args.anchor_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let parent = find_element_indexed(&part, index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if !is_valid_block_container(&parent) {
        return Err(StoreRejection::InvalidOperation(
            "InsertContentControl block anchor must reside in a valid block container".to_owned(),
        ));
    }

    let builder = WmlBuilder::for_part(&part);
    let showing_placeholder =
        args.placeholder.is_some() && kind_accepts_initial_placeholder(args.kind);
    let has_validation = args.required
        || args
            .validation
            .is_some_and(|r| !matches!(r, FormValidationRule::None));
    let sdt_pr = build_sdt_pr(
        &part,
        &SdtPrBuildArgs {
            alias: args.alias,
            tag: args.tag,
            lock: args.lock,
            kind: args.kind,
            placeholder: args.placeholder,
            showing_placeholder,
            tab_index: args.tab_index,
            required: args.required,
            validation: args.validation,
        },
        &builder,
        alloc,
    );
    let ph_text = showing_placeholder.then_some(args.placeholder).flatten();
    let p_children = default_inline_nodes_for_kind(args.kind, ph_text, &builder, alloc);
    let inner_para = builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        p_children,
    );
    let content_children = if matches!(args.kind, ContentControlKind::RepeatingSection { .. }) {
        let item_pr = build_sdt_pr(
            &part,
            &SdtPrBuildArgs {
                alias: None,
                tag: None,
                lock: None,
                kind: &ContentControlKind::RepeatingSectionItem,
                placeholder: None,
                showing_placeholder: false,
                tab_index: None,
                required: false,
                validation: None,
            },
            &builder,
            alloc,
        );
        let item_content = builder.elem(
            alloc.alloc(),
            NodeKind::ContentControlContent,
            "sdtContent",
            Vec::new(),
            vec![OoxmlNode::Element(inner_para)],
        );
        let item_sdt = builder.elem(
            alloc.alloc(),
            NodeKind::ContentControl,
            "sdt",
            Vec::new(),
            vec![OoxmlNode::Element(item_pr), OoxmlNode::Element(item_content)],
        );
        vec![OoxmlNode::Element(item_sdt)]
    } else {
        vec![OoxmlNode::Element(inner_para)]
    };
    let sdt_content = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlContent,
        "sdtContent",
        Vec::new(),
        content_children,
    );
    let sdt_id = alloc.alloc();
    let raw_sdt = builder.elem(
        sdt_id,
        NodeKind::ContentControl,
        "sdt",
        Vec::new(),
        vec![OoxmlNode::Element(sdt_pr), OoxmlNode::Element(sdt_content)],
    );
    let sdt = finalize_sdt_element(&part, raw_sdt, args.kind, has_validation);

    let insert_idx = if args.insert_after {
        loc.child_index + 1
    } else {
        loc.child_index
    };
    let mut next_children = parent.children.to_vec();
    next_children.insert(insert_idx, OoxmlNode::Element(sdt));
    let updated_part =
        replace_element_in_part(&part, index, parent_id, parent.with_children(next_children))?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: vec![sdt_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn find_sdt_pr(sdt: &OoxmlElement) -> Option<(usize, &Arc<OoxmlElement>)> {
    sdt.children.iter().enumerate().find_map(|(i, c)| {
        c.as_element()
            .filter(|e| e.kind == NodeKind::ContentControlProperties || e.is_wml("sdtPr"))
            .map(|e| (i, e))
    })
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

fn classify_sdt_type(pr: Option<&Arc<OoxmlElement>>) -> SdtTypeTag {
    let Some(pr) = pr else {
        return SdtTypeTag::RichText;
    };
    for child in &pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        match ce.kind {
            NodeKind::ContentControlText => return SdtTypeTag::PlainText,
            NodeKind::ContentControlCheckbox => return SdtTypeTag::Checkbox,
            NodeKind::ContentControlDropDownList => {
                return SdtTypeTag::DropDown { combo_box: false };
            }
            NodeKind::ContentControlComboBox => {
                return SdtTypeTag::DropDown { combo_box: true };
            }
            NodeKind::ContentControlDate => return SdtTypeTag::Date,
            NodeKind::ContentControlPicture => return SdtTypeTag::Picture,
            _ if ce.is_w14("checkbox") => return SdtTypeTag::Checkbox,
            _ if ce.is_wml("dropDownList") => return SdtTypeTag::DropDown { combo_box: false },
            _ if ce.is_wml("comboBox") => return SdtTypeTag::DropDown { combo_box: true },
            _ if ce.is_wml("date") => return SdtTypeTag::Date,
            _ if ce.is_wml("picture") => return SdtTypeTag::Picture,
            _ if ce.is_wml("text") => return SdtTypeTag::PlainText,
            _ if ce.is_wml("richText") => return SdtTypeTag::RichText,
            _ if ce.is_wml("group")
                || ce.is_wml("equation")
                || ce.is_wml("citation")
                || ce.is_wml("bibliography")
                || ce.is_wml("docPartObj")
                || ce.is_wml("docPartList")
                || (ce.namespace == XmlNamespace::W15
                    && matches!(
                        ce.local_name.as_ref(),
                        "repeatingSection" | "repeatingSectionItem"
                    )) =>
            {
                return SdtTypeTag::Gallery;
            }
            _ => {}
        }
    }
    SdtTypeTag::RichText
}

fn first_rpr_in_nodes(nodes: &[OoxmlNode]) -> Option<Arc<OoxmlElement>> {
    for node in nodes {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if is_run_like(ce)
            && let Some((_, rpr)) = find_rpr(ce)
        {
            return Some(Arc::clone(rpr));
        }
        if ce.kind == NodeKind::Paragraph
            && let Some(found) = first_rpr_in_nodes(&ce.children)
        {
            return Some(found);
        }
    }
    None
}

fn make_text_run(
    text: &str,
    rpr: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let mut ch = Vec::with_capacity(2);
    if let Some(p) = rpr {
        ch.push(OoxmlNode::Element(clone_subtree_fresh_ids(p, alloc)));
    }
    if text.is_empty() {
        ch.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Text,
            "t",
            Vec::new(),
            Vec::new(),
        )));
    } else {
        ch.push(OoxmlNode::Element(builder.text_elem(alloc, text)));
    }
    OoxmlNode::Element(builder.elem(alloc.alloc(), NodeKind::Run, "r", Vec::new(), ch))
}

fn is_block_level_sdt(
    part: &OoxmlPart,
    index: &PartIndex,
    sdt: &OoxmlElement,
    content: &OoxmlElement,
) -> bool {
    if content
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| matches!(e.kind, NodeKind::Paragraph | NodeKind::Table))
    {
        return true;
    }
    index
        .parent_of(sdt.id)
        .and_then(|pid| find_element_indexed(part, index, pid))
        .is_some_and(|p| is_valid_block_container(p))
}

struct SdtContentUpdate<'a> {
    sdt: &'a OoxmlElement,
    content: &'a OoxmlElement,
    value_text: &'a str,
    allow_newlines: bool,
}

fn build_updated_sdt_content(
    part: &OoxmlPart,
    index: &PartIndex,
    upd: &SdtContentUpdate<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(Arc<OoxmlElement>, Vec<NodeId>), StoreRejection> {
    let sdt = upd.sdt;
    let content = upd.content;
    let value_text = upd.value_text;
    let allow_newlines = upd.allow_newlines;
    if !is_valid_xml_text(value_text) {
        return Err(StoreRejection::InvalidArgs(
            "SDT text contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    if (!allow_newlines || !is_block_level_sdt(part, index, sdt, content))
        && value_text.contains(['\n', '\r'])
    {
        return Err(StoreRejection::InvalidArgs(
            "inline or plain-text SDT values cannot contain line breaks".to_owned(),
        ));
    }

    let mut deleted = Vec::new();
    for ch in &content.children {
        if let Some(ce) = ch.as_element() {
            collect_subtree_ids(ce, &mut deleted);
        }
    }

    let rpr = first_rpr_in_nodes(&content.children);
    let next_children = if is_block_level_sdt(part, index, sdt, content) {
        let first_p = content
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Paragraph);
        let ppr = first_p.and_then(|p| find_ppr(p).map(|(_, prop)| prop));
        let clean_text = value_text.replace("\r\n", "\n");
        let lines: Vec<&str> = clean_text.split('\n').collect();
        lines
            .into_iter()
            .enumerate()
            .map(|(idx, line)| {
                let mut ch = Vec::with_capacity(2);
                if idx == 0
                    && let Some(prop) = ppr
                {
                    ch.push(OoxmlNode::Element(clone_subtree_fresh_ids(prop, alloc)));
                }
                ch.push(make_text_run(line, rpr.as_ref(), builder, alloc));
                OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::Paragraph,
                    "p",
                    Vec::new(),
                    ch,
                ))
            })
            .collect()
    } else {
        vec![make_text_run(value_text, rpr.as_ref(), builder, alloc)]
    };

    Ok((content.with_children(next_children), deleted))
}

fn checkbox_glyph_for(checkbox_elem: &OoxmlElement, checked: bool) -> String {
    let target_kind = if checked {
        NodeKind::ContentControlCheckedState
    } else {
        NodeKind::ContentControlUncheckedState
    };
    if let Some(hex_val) = checkbox_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == target_kind)
        .and_then(|e| {
            e.attr(&XmlNamespace::W14, "val")
                .or_else(|| e.attr(&XmlNamespace::None, "val"))
        })
        && let Ok(code) = u32::from_str_radix(hex_val.trim(), 16)
        && let Some(ch) = char::from_u32(code)
    {
        return ch.to_string();
    }
    if checked {
        "\u{2612}".to_owned()
    } else {
        "\u{2610}".to_owned()
    }
}

fn update_checkbox_pr(
    pr: &OoxmlElement,
    checked: bool,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, String) {
    let mut glyph = if checked {
        "\u{2612}".to_owned()
    } else {
        "\u{2610}".to_owned()
    };
    let next_children: Vec<OoxmlNode> = pr
        .children
        .iter()
        .map(|node| {
            let Some(ce) = node.as_element() else {
                return node.clone();
            };
            if ce.kind != NodeKind::ContentControlCheckbox {
                return node.clone();
            }
            glyph = checkbox_glyph_for(ce, checked);
            let mut inner: Vec<OoxmlNode> = Vec::with_capacity(ce.children.len() + 1);
            inner.push(OoxmlNode::Element(w14_elem(
                alloc,
                NodeKind::ContentControlChecked,
                "checked",
                vec![w14_attr("val", if checked { "1" } else { "0" })],
                Vec::new(),
            )));
            for c in &ce.children {
                if c.as_element()
                    .is_none_or(|e| e.kind != NodeKind::ContentControlChecked)
                {
                    inner.push(c.clone());
                }
            }
            OoxmlNode::Element(ce.with_children(inner))
        })
        .collect();
    (pr.with_children(next_children), glyph)
}

fn resolve_dropdown_display(
    pr: &OoxmlElement,
    combo_box: bool,
    requested: &str,
) -> Result<String, StoreRejection> {
    validate_inline_plain_text("list value", requested)?;
    let list_elem = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| {
            matches!(
                e.kind,
                NodeKind::ContentControlDropDownList | NodeKind::ContentControlComboBox
            )
        });
    if let Some(list) = list_elem {
        for item in &list.children {
            let Some(ie) = item.as_element() else {
                continue;
            };
            if ie.kind != NodeKind::ContentControlListItem {
                continue;
            }
            let val = ie.wml_attr("value");
            let disp = ie.wml_attr("displayText");
            if val == Some(requested) || disp == Some(requested) {
                return Ok(disp.or(val).unwrap_or(requested).to_owned());
            }
        }
    }
    if combo_box {
        Ok(requested.to_owned())
    } else {
        Err(StoreRejection::InvalidArgs(format!(
            "list value `{requested}` does not match any dropDownList entry"
        )))
    }
}

fn update_date_pr_full_date(
    pr: &OoxmlElement,
    full_date: Option<&str>,
    builder: &WmlBuilder,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if let Some(fd) = full_date {
        validate_non_empty_xml("date full_date", fd)?;
        validate_inline_plain_text("date full_date", fd)?;
    }
    let next_children: Vec<OoxmlNode> = pr
        .children
        .iter()
        .map(|node| {
            let Some(ce) = node.as_element() else {
                return node.clone();
            };
            if ce.kind != NodeKind::ContentControlDate {
                return node.clone();
            }
            let mut attrs: Vec<OoxmlAttribute> = ce
                .attributes
                .iter()
                .filter(|a| {
                    !(a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == "fullDate")
                })
                .cloned()
                .collect();
            if let Some(fd) = full_date {
                attrs.push(builder.attr("fullDate", fd));
            }
            OoxmlNode::Element(builder.with_updated_attrs(ce, attrs, None))
        })
        .collect();
    Ok(pr.with_children(next_children))
}

fn set_or_clear_showing_plc_hdr(
    pr: &OoxmlElement,
    show: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children: Vec<OoxmlNode> = pr
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("showingPlcHdr")))
        .cloned()
        .collect();
    if show {
        insert_sdt_pr_child_in_schema_order(
            &mut children,
            builder.generic_wml(alloc.alloc(), "showingPlcHdr", Vec::new(), Vec::new()),
        );
    }
    pr.with_children(children)
}

fn clear_showing_plc_hdr(pr: &OoxmlElement) -> Arc<OoxmlElement> {
    let kept: Vec<OoxmlNode> = pr
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("showingPlcHdr")))
        .cloned()
        .collect();
    pr.with_children(kept)
}

fn read_placeholder_text(pr: &OoxmlElement) -> Option<String> {
    let ph = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("placeholder"))?;
    ph.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("docPart"))
        .and_then(|d| d.wml_attr("val"))
        .or_else(|| ph.wml_attr("val"))
        .map(str::to_owned)
}

fn probe_raster_px(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() >= 10 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        let w = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
        let h = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() >= 26 && &bytes[0..2] == b"BM" {
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        return probe_jpeg_px(bytes);
    }
    None
}

fn probe_jpeg_px(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut pos = 2usize;
    while pos + 3 < bytes.len() {
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if matches!(marker, 0x00 | 0x01 | 0xD0..=0xD7) {
            continue;
        }
        if pos + 2 > bytes.len() {
            break;
        }
        let seg_len = usize::from(u16::from_be_bytes([bytes[pos], bytes[pos + 1]]));
        if seg_len < 2 || pos + seg_len > bytes.len() {
            break;
        }
        if matches!(marker, 0xC0..=0xC3) && pos + 7 <= bytes.len() {
            let h = u32::from(u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]));
            let w = u32::from(u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]));
            return (w > 0 && h > 0).then_some((w, h));
        }
        pos += seg_len;
    }
    None
}

fn find_existing_drawing_extent_emu(elem: &OoxmlElement, depth: usize) -> Option<(i64, i64)> {
    if depth > 16 {
        return None;
    }
    if elem.kind == NodeKind::DrawingExtent
        && let (Some(cx), Some(cy)) = (
            elem.attr(&XmlNamespace::None, "cx")
                .and_then(|v| v.parse::<i64>().ok()),
            elem.attr(&XmlNamespace::None, "cy")
                .and_then(|v| v.parse::<i64>().ok()),
        )
        && cx > 0
        && cy > 0
    {
        return Some((cx, cy));
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_existing_drawing_extent_emu(ce, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn resolve_picture_sdt_emu(content: &OoxmlElement, image_bytes: &[u8]) -> (i64, i64) {
    if let Some(dims) = find_existing_drawing_extent_emu(content, 0) {
        return dims;
    }
    if let Some((w_px, h_px)) = probe_raster_px(image_bytes) {
        let mut w = i64::from(w_px).saturating_mul(9_525);
        let mut h = i64::from(h_px).saturating_mul(9_525);
        if w > MAX_PICTURE_EMU || h > MAX_PICTURE_EMU {
            let scale = (MAX_PICTURE_EMU as f64) / (w.max(h) as f64);
            w = ((w as f64) * scale).round() as i64;
            h = ((h as f64) * scale).round() as i64;
        }
        return (w.max(MIN_PICTURE_EMU), h.max(MIN_PICTURE_EMU));
    }
    (DEFAULT_PICTURE_EMU, DEFAULT_PICTURE_EMU)
}

struct PictureSdtValueArgs<'a> {
    sdt: Arc<OoxmlElement>,
    content_idx: usize,
    image_bytes: &'a [u8],
    content_type: &'a str,
    alt_text: Option<&'a str>,
}

fn apply_set_picture_sdt_value(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: PictureSdtValueArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let PictureSdtValueArgs {
        sdt,
        content_idx,
        image_bytes,
        content_type,
        alt_text,
    } = args;
    if let Some(alt) = alt_text
        && !is_valid_xml_text(alt)
    {
        return Err(StoreRejection::InvalidArgs(
            "picture alt_text contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    let (canonical_mime, ext) = validate_image_payload(pkg, content_type, image_bytes)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let (width_emu, height_emu) = resolve_picture_sdt_emu(content, image_bytes);

    let mut old_rel_ids = Vec::new();
    collect_drawing_rel_ids(content, &mut old_rel_ids);
    let mut deleted = Vec::new();
    for ch in &content.children {
        if let Some(ce) = ch.as_element() {
            collect_subtree_ids(ce, &mut deleted);
        }
    }

    let media_id = allocate_media_part_id(pkg, ext)?;
    let rel_target = relative_media_target(target_part, &media_id);
    ensure_raw_part(pkg, media_id.clone(), canonical_mime, image_bytes.to_vec())
        .map_err(map_store_err)?;
    let rel_id = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_IMAGE,
        &rel_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let builder = WmlBuilder::for_part(&part);
    let rels_builder = RelsAttrBuilder::for_part(&part);
    let doc_pr_id = allocate_unique_doc_pr_id(&part);
    let extent = wp_elem(
        alloc,
        NodeKind::DrawingExtent,
        "extent",
        vec![
            unprefixed_attr("cx", width_emu.to_string()),
            unprefixed_attr("cy", height_emu.to_string()),
        ],
        Vec::new(),
    );
    let pic_name = format!("Picture{doc_pr_id}");
    let doc_pr = build_doc_pr(doc_pr_id, &pic_name, alt_text, alloc);
    let graphic = build_graphic_subtree(
        &PicturePartsArgs {
            doc_pr_id,
            name: &pic_name,
            alt_text,
            width_emu,
            height_emu,
            rel_id: &rel_id,
            rels_builder: &rels_builder,
        },
        alloc,
    );
    let inline = wp_elem(
        alloc,
        NodeKind::InlineDrawing,
        "inline",
        vec![
            unprefixed_attr("distT", "0"),
            unprefixed_attr("distB", "0"),
            unprefixed_attr("distL", "0"),
            unprefixed_attr("distR", "0"),
        ],
        vec![
            OoxmlNode::Element(extent),
            OoxmlNode::Element(doc_pr),
            OoxmlNode::Element(graphic),
        ],
    );
    let drawing = ensure_drawing_ns_bindings(
        &part,
        builder.elem(
            alloc.alloc(),
            NodeKind::Drawing,
            "drawing",
            Vec::new(),
            vec![OoxmlNode::Element(inline)],
        ),
        &rels_builder,
    );
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(drawing)],
    );
    let next_content_children = if is_block_level_sdt(&part, index, &sdt, content) {
        let ppr = content
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Paragraph)
            .and_then(|p| find_ppr(p).map(|(_, prop)| prop));
        let mut p_ch = Vec::with_capacity(2);
        if let Some(prop) = ppr {
            p_ch.push(OoxmlNode::Element(clone_subtree_fresh_ids(prop, alloc)));
        }
        p_ch.push(OoxmlNode::Element(run));
        vec![OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            p_ch,
        ))]
    } else {
        vec![OoxmlNode::Element(run)]
    };

    let mut next_sdt_children = sdt.children.to_vec();
    if let Some((pr_idx, pr_elem)) = find_sdt_pr(&sdt) {
        next_sdt_children[pr_idx] = OoxmlNode::Element(clear_showing_plc_hdr(pr_elem));
    }
    next_sdt_children[content_idx] =
        OoxmlNode::Element(content.with_children(next_content_children));
    let sdt_id = sdt.id;
    let updated_part =
        replace_element_in_part(&part, index, sdt_id, sdt.with_children(next_sdt_children))?;
    commit_part_to_package(pkg, index, updated_part.clone());

    let mut touched_parts = vec![target_part.clone(), media_id];
    if let Ok(rels_part) = rels_part_for(Some(target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }
    for old_rid in old_rel_ids {
        gc_removed_drawing_rel(
            pkg,
            &updated_part,
            target_part,
            &old_rid,
            &mut touched_parts,
        )?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![sdt_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts,
    })
}

fn update_picture_alt_in_elem(
    elem: &Arc<OoxmlElement>,
    alt_text: Option<&str>,
    found_drawing: &mut bool,
) -> Arc<OoxmlElement> {
    if elem.kind == NodeKind::Drawing {
        *found_drawing = true;
    }
    let is_pr = elem.kind == NodeKind::DrawingDocPr
        || (elem.namespace == XmlNamespace::Pic && elem.local_name.as_ref() == "cNvPr");
    let next_attrs = if is_pr {
        match alt_text.map(str::trim).filter(|s| !s.is_empty()) {
            Some(v) => upsert_unprefixed_attr(&elem.attributes, "descr", v.to_owned()),
            None => remove_unprefixed_attr(&elem.attributes, "descr"),
        }
    } else {
        elem.attributes.to_vec()
    };
    let mut child_changed = false;
    let next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let updated = update_picture_alt_in_elem(ce, alt_text, found_drawing);
                if !Arc::ptr_eq(&updated, ce) {
                    child_changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if is_pr && next_attrs.as_slice() != elem.attributes.as_ref() {
        let with_attrs = elem.with_attributes(next_attrs);
        if child_changed {
            with_attrs.with_children(next_children)
        } else {
            with_attrs
        }
    } else if child_changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

fn apply_set_picture_sdt_alt_text(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    sdt: &Arc<OoxmlElement>,
    content_idx: usize,
    alt_text: Option<&str>,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(alt) = alt_text
        && !is_valid_xml_text(alt)
    {
        return Err(StoreRejection::InvalidArgs(
            "picture alt_text contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let mut found_drawing = false;
    let updated_content = update_picture_alt_in_elem(content, alt_text, &mut found_drawing);
    if !found_drawing {
        return Err(StoreRejection::InvalidOperation(
            "picture content control does not contain a picture".to_owned(),
        ));
    }
    let mut next_sdt_children = sdt.children.to_vec();
    next_sdt_children[content_idx] = OoxmlNode::Element(updated_content);
    let sdt_id = sdt.id;
    let updated_part =
        replace_element_in_part(&part, index, sdt_id, sdt.with_children(next_sdt_children))?;
    commit_part_to_package(pkg, index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![sdt_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_set_content_control_value(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    sdt_id: NodeId,
    value: &ContentControlValue,
    alloc: &mut NodeIdAllocator,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = find_element_indexed(&part, index, sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if sdt.kind != NodeKind::ContentControl {
        return Err(StoreRejection::InvalidOperation(
            "SetContentControlValue target must be a content control".to_owned(),
        ));
    }
    check_signature_sdt_target(&sdt, signature_provider)?;
    if has_revision_ancestor(&part, index, sdt_id) || subtree_has_revision_markup(&sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, sdt_id);
    if anc.content_locked || sdt_own_lock_state(&sdt).content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }
    let own_binding = parse_data_binding(&sdt);
    let resolved_binding = if own_binding.is_some() {
        Some(
            resolve_sdt_binding_target(pkg, &part, index, sdt_id)
                .ok_or(StoreRejection::ContentControlLocked)?,
        )
    } else if anc.data_bound {
        if !ancestor_data_bound_sdt_resolvable(pkg, &part, index, sdt_id) {
            return Err(StoreRejection::ContentControlLocked);
        }
        None
    } else {
        None
    };
    let content_idx = sdt_content_index(&sdt).ok_or_else(|| {
        StoreRejection::InvalidOperation("content control is missing sdtContent".to_owned())
    })?;
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_locked_sdt(content) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let pr_pair = find_sdt_pr(&sdt);
    let sdt_type = classify_sdt_type(pr_pair.map(|(_, e)| e));
    if let ContentControlValue::PictureAltText(alt_text) = value {
        if !matches!(sdt_type, SdtTypeTag::Picture) {
            return Err(StoreRejection::InvalidOperation(
                "ContentControlValue::PictureAltText requires a Picture content control".to_owned(),
            ));
        }
        return apply_set_picture_sdt_alt_text(
            pkg,
            index,
            target_part,
            &sdt,
            content_idx,
            alt_text.as_deref(),
        );
    }
    if let ContentControlValue::Picture {
        image_bytes,
        content_type,
        alt_text,
    } = value
    {
        if !matches!(sdt_type, SdtTypeTag::Picture) {
            return Err(StoreRejection::InvalidOperation(
                "ContentControlValue::Picture requires a Picture content control".to_owned(),
            ));
        }
        return apply_set_picture_sdt_value(
            pkg,
            index,
            target_part,
            PictureSdtValueArgs {
                sdt,
                content_idx,
                image_bytes,
                content_type,
                alt_text: alt_text.as_deref(),
            },
            alloc,
        );
    }

    let builder = WmlBuilder::for_part(&part);
    let mut next_sdt_children = sdt.children.to_vec();
    let mut needs_w14_ns = false;

    let (display_text, allow_newlines, show_ph_after) = match (value, sdt_type) {
        (ContentControlValue::Text(s), SdtTypeTag::PlainText) => {
            let ph = pr_pair.and_then(|(_, pr)| read_placeholder_text(pr));
            if s.is_empty()
                && let Some(ph_text) = ph
            {
                (ph_text, false, true)
            } else {
                (s.clone(), false, false)
            }
        }
        (ContentControlValue::Text(s), SdtTypeTag::RichText) => {
            let ph = pr_pair.and_then(|(_, pr)| read_placeholder_text(pr));
            if s.is_empty()
                && let Some(ph_text) = ph
            {
                (ph_text, true, true)
            } else {
                (s.clone(), true, false)
            }
        }
        (ContentControlValue::Checkbox(checked), SdtTypeTag::Checkbox) => {
            let (pr_idx, pr_elem) = pr_pair.ok_or(StoreRejection::NodeNotFound)?;
            let (updated_pr, glyph) =
                update_checkbox_pr(&clear_showing_plc_hdr(pr_elem), *checked, alloc);
            next_sdt_children[pr_idx] = OoxmlNode::Element(updated_pr);
            needs_w14_ns = true;
            (glyph, false, false)
        }
        (ContentControlValue::ListValue(raw), SdtTypeTag::DropDown { combo_box }) => {
            let (pr_idx, pr_elem) = pr_pair.ok_or(StoreRejection::NodeNotFound)?;
            let disp = resolve_dropdown_display(pr_elem, combo_box, raw)?;
            next_sdt_children[pr_idx] = OoxmlNode::Element(clear_showing_plc_hdr(pr_elem));
            (disp, false, false)
        }
        (
            ContentControlValue::Date {
                full_date,
                display_text,
            },
            SdtTypeTag::Date,
        ) => {
            let (pr_idx, pr_elem) = pr_pair.ok_or(StoreRejection::NodeNotFound)?;
            let updated_pr = update_date_pr_full_date(
                &clear_showing_plc_hdr(pr_elem),
                full_date.as_deref(),
                &builder,
            )?;
            next_sdt_children[pr_idx] = OoxmlNode::Element(updated_pr);
            (display_text.clone(), false, false)
        }
        _ => {
            return Err(StoreRejection::InvalidOperation(
                "ContentControlValue kind does not match content control type".to_owned(),
            ));
        }
    };

    if matches!(value, ContentControlValue::Text(_))
        && let Some((pr_idx, pr_elem)) = pr_pair
    {
        next_sdt_children[pr_idx] = OoxmlNode::Element(set_or_clear_showing_plc_hdr(
            pr_elem,
            show_ph_after,
            &builder,
            alloc,
        ));
    }

    let (updated_content, deleted) = build_updated_sdt_content(
        &part,
        index,
        &SdtContentUpdate {
            sdt: &sdt,
            content,
            value_text: &display_text,
            allow_newlines,
        },
        &builder,
        alloc,
    )?;
    next_sdt_children[content_idx] = OoxmlNode::Element(updated_content);
    let mut updated_sdt = sdt.with_children(next_sdt_children);
    if needs_w14_ns {
        updated_sdt =
            ensure_ns_bindings_if_absent(&part, updated_sdt, &[("w14", XmlNamespace::W14)]);
    }

    let updated_part = replace_element_in_part(&part, index, sdt_id, updated_sdt)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    if let Some(binding) = resolved_binding {
        let xml_val = bound_xml_string_for_value(value, show_ph_after, &display_text, &binding);
        write_back_and_refresh_siblings(
            pkg,
            index,
            target_part,
            sdt_id,
            &binding,
            &xml_val,
            &mut touched_parts,
        )?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![sdt_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts,
    })
}

fn is_rocx_form_validation_elem(elem: &OoxmlElement) -> bool {
    elem.namespace.as_str() == ROCX_EXT_NS && elem.local_name.as_ref() == "formValidation"
}

fn is_sdt_type_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ContentControlText
            | NodeKind::ContentControlCheckbox
            | NodeKind::ContentControlDropDownList
            | NodeKind::ContentControlComboBox
            | NodeKind::ContentControlDate
            | NodeKind::ContentControlPicture
    ) || elem.is_wml("richText")
        || elem.is_wml("text")
        || elem.is_wml("picture")
        || elem.is_wml("date")
        || elem.is_wml("dropDownList")
        || elem.is_wml("comboBox")
        || elem.is_wml("group")
        || elem.is_wml("equation")
        || elem.is_wml("citation")
        || elem.is_wml("bibliography")
        || elem.is_wml("docPartObj")
        || elem.is_wml("docPartList")
        || elem.is_w14("checkbox")
        || (elem.namespace == XmlNamespace::W15
            && matches!(
                elem.local_name.as_ref(),
                "repeatingSection" | "repeatingSectionItem"
            ))
        || elem_is_signature_marker(elem)
}

fn sdt_pr_seq_rank(elem: &OoxmlElement) -> usize {
    if is_rocx_form_validation_elem(elem) {
        return SDT_PR_SEQUENCE.len() + 1;
    }
    if elem.kind == NodeKind::RunProperties || elem.is_wml("rPr") {
        return 0;
    }
    if elem.kind == NodeKind::ContentControlDataBinding || elem.is_wml("dataBinding") {
        return 8;
    }
    if elem.namespace == XmlNamespace::Wml
        && let Some(pos) = SDT_PR_SEQUENCE
            .iter()
            .position(|&name| name == elem.local_name.as_ref())
    {
        return pos;
    }
    SDT_PR_SEQUENCE.len()
}

fn insert_sdt_pr_child_in_schema_order(children: &mut Vec<OoxmlNode>, node: Arc<OoxmlElement>) {
    let rank = sdt_pr_seq_rank(&node);
    let pos = children
        .iter()
        .position(|c| c.as_element().is_none_or(|e| sdt_pr_seq_rank(e) > rank))
        .unwrap_or(children.len());
    children.insert(pos, OoxmlNode::Element(node));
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

fn validate_sdt_props_update_args(args: &SdtPropsUpdateArgs<'_>) -> Result<(), StoreRejection> {
    if let Some(Some(a)) = args.alias {
        validate_non_empty_xml("SDT alias", a)?;
        validate_inline_plain_text("SDT alias", a)?;
    }
    if let Some(Some(t)) = args.tag {
        validate_non_empty_xml("SDT tag", t)?;
        validate_inline_plain_text("SDT tag", t)?;
    }
    if let Some(Some(p)) = args.placeholder {
        validate_non_empty_xml("SDT placeholder", p)?;
        validate_inline_plain_text("SDT placeholder", p)?;
    }
    if let Some(Some(rule)) = args.validation {
        validate_form_rule_definition(rule).map_err(StoreRejection::InvalidArgs)?;
    }
    if let Some(k) = args.kind {
        validate_sdt_kind_inputs(k)?;
    }
    Ok(())
}

fn update_pr_scalar_wml(
    pr_children: &mut Vec<OoxmlNode>,
    local_name: &str,
    val: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    pr_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml(local_name)));
    if let Some(v) = val {
        insert_sdt_pr_child_in_schema_order(
            pr_children,
            builder.generic_wml(
                alloc.alloc(),
                local_name,
                vec![builder.attr("val", v)],
                Vec::new(),
            ),
        );
    }
}

fn apply_placeholder_pr_update(
    pr_children: &mut Vec<OoxmlNode>,
    opt_ph: Option<&str>,
    can_activate_placeholder: bool,
    prev_showing_placeholder: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<String> {
    pr_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("placeholder")));
    match opt_ph {
        Some(ph_val) if !ph_val.is_empty() => {
            insert_sdt_pr_child_in_schema_order(
                pr_children,
                build_placeholder_elem(ph_val, builder, alloc),
            );
            if can_activate_placeholder {
                if !pr_children
                    .iter()
                    .any(|n| n.as_element().is_some_and(|e| e.is_wml("showingPlcHdr")))
                {
                    insert_sdt_pr_child_in_schema_order(
                        pr_children,
                        builder.generic_wml(alloc.alloc(), "showingPlcHdr", Vec::new(), Vec::new()),
                    );
                }
                return Some(ph_val.to_owned());
            }
            pr_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("showingPlcHdr")));
            if prev_showing_placeholder {
                return Some(String::new());
            }
            None
        }
        _ => {
            pr_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("showingPlcHdr")));
            if prev_showing_placeholder {
                Some(String::new())
            } else {
                None
            }
        }
    }
}

fn apply_set_content_control_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &SdtPropsUpdateArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_sdt_props_update_args(args)?;
    let sdt_id = args.sdt_id;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = find_element_indexed(&part, index, sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if sdt.kind != NodeKind::ContentControl {
        return Err(StoreRejection::InvalidOperation(
            "SetContentControlProperties target must be a content control".to_owned(),
        ));
    }
    if matches!(
        args.kind,
        Some(ContentControlKind::SignatureLine)
    ) {
        authorize_signature_sdt_provider(args.signature_provider)?;
    }
    check_signature_sdt_target(&sdt, args.signature_provider)?;
    if has_revision_ancestor(&part, index, sdt_id) || subtree_has_revision_markup(&sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, sdt_id);
    if anc.content_locked || anc.wrapper_locked || anc.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let prev_props = parse_sdt_form_props(&sdt);
    let (current_kind, _) = read_sdt_kind_and_meta(&sdt);
    let effective_kind = args.kind.unwrap_or(&current_kind);
    let current_text_empty = extract_sdt_display_text(&sdt).is_empty();
    let can_activate_placeholder = !matches!(
        effective_kind,
        ContentControlKind::Checkbox { .. } | ContentControlKind::Picture
    ) && (prev_props.showing_placeholder || current_text_empty);
    let builder = WmlBuilder::for_part(&part);
    let mut pr_children: Vec<OoxmlNode> = find_sdt_pr(&sdt)
        .map(|(_, pr)| pr.children.to_vec())
        .unwrap_or_default();

    if let Some(opt_alias) = args.alias {
        update_pr_scalar_wml(
            &mut pr_children,
            "alias",
            opt_alias.as_deref(),
            &builder,
            alloc,
        );
    }
    if let Some(opt_tag) = args.tag {
        update_pr_scalar_wml(&mut pr_children, "tag", opt_tag.as_deref(), &builder, alloc);
    }
    if let Some(next_lock) = args.lock {
        update_pr_scalar_wml(
            &mut pr_children,
            "lock",
            next_lock.as_wml_str(),
            &builder,
            alloc,
        );
    }
    let placeholder_content_override = args.placeholder.and_then(|opt_ph| {
        apply_placeholder_pr_update(
            &mut pr_children,
            opt_ph.as_deref(),
            can_activate_placeholder,
            prev_props.showing_placeholder,
            &builder,
            alloc,
        )
    });
    if let Some(opt_tab) = args.tab_index {
        let tab_str = opt_tab.map(|t| t.to_string());
        update_pr_scalar_wml(
            &mut pr_children,
            "tabIndex",
            tab_str.as_deref(),
            &builder,
            alloc,
        );
    }

    let next_required = args.required.unwrap_or(prev_props.required);
    let next_validation = match args.validation {
        Some(v) => v.clone(),
        None => prev_props.validation.clone(),
    };
    let has_validation = next_required
        || next_validation
            .as_ref()
            .is_some_and(|r| !matches!(r, FormValidationRule::None));
    if args.required.is_some() || args.validation.is_some() {
        pr_children.retain(|n| {
            n.as_element()
                .is_none_or(|e| !is_rocx_form_validation_elem(e))
        });
        if let Some(val_elem) =
            build_form_validation_elem(next_required, next_validation.as_ref(), alloc)
        {
            insert_sdt_pr_child_in_schema_order(&mut pr_children, val_elem);
        }
    }

    let mut needs_w14_ns = false;
    let mut needs_w15_ns = false;
    if let Some(next_kind) = args.kind {
        pr_children.retain(|n| n.as_element().is_none_or(|e| !is_sdt_type_elem(e)));
        insert_sdt_pr_child_in_schema_order(
            &mut pr_children,
            build_kind_pr_elem(next_kind, &builder, alloc),
        );
        if matches!(next_kind, ContentControlKind::Checkbox { .. }) {
            needs_w14_ns = true;
        }
        if matches!(
            next_kind,
            ContentControlKind::RepeatingSection { .. }
                | ContentControlKind::RepeatingSectionItem
        ) {
            needs_w15_ns = true;
        }
    }

    if !pr_children
        .iter()
        .any(|n| n.as_element().is_some_and(|e| e.is_wml("id")))
    {
        let sdt_num_id = allocate_unique_sdt_id(&part);
        insert_sdt_pr_child_in_schema_order(
            &mut pr_children,
            builder.generic_wml(
                alloc.alloc(),
                "id",
                vec![builder.attr("val", sdt_num_id.to_string())],
                Vec::new(),
            ),
        );
    }

    let mut next_sdt = match find_sdt_pr(&sdt) {
        Some((pr_idx, pr_elem)) => {
            let mut ch = sdt.children.to_vec();
            ch[pr_idx] = OoxmlNode::Element(pr_elem.with_children(pr_children));
            sdt.with_children(ch)
        }
        None => {
            let new_pr = builder.elem(
                alloc.alloc(),
                NodeKind::ContentControlProperties,
                "sdtPr",
                Vec::new(),
                pr_children,
            );
            let mut ch = Vec::with_capacity(sdt.children.len() + 1);
            ch.push(OoxmlNode::Element(new_pr));
            ch.extend(sdt.children.iter().cloned());
            sdt.with_children(ch)
        }
    };

    if let Some(replacement_txt) = placeholder_content_override
        && let Some(content_idx) = sdt_content_index(&next_sdt)
        && let Some(content) = next_sdt.children[content_idx].as_element()
    {
        let (updated_content, _) = build_updated_sdt_content(
            &part,
            index,
            &SdtContentUpdate {
                sdt: &next_sdt,
                content,
                value_text: &replacement_txt,
                allow_newlines: false,
            },
            &builder,
            alloc,
        )?;
        let mut ch = next_sdt.children.to_vec();
        ch[content_idx] = OoxmlNode::Element(updated_content);
        next_sdt = next_sdt.with_children(ch);
    }

    let mut extra_ns: Vec<(&'static str, XmlNamespace)> = Vec::new();
    if needs_w14_ns {
        extra_ns.push(("w14", XmlNamespace::W14));
    }
    if needs_w15_ns {
        extra_ns.push(("w15", XmlNamespace::W15));
    }
    if has_validation {
        extra_ns.push(("rocx", XmlNamespace::from_uri(ROCX_EXT_NS)));
    }
    if !extra_ns.is_empty() {
        next_sdt = ensure_ns_bindings_if_absent(&part, next_sdt, &extra_ns);
    }

    let updated_part = replace_element_in_part(&part, index, sdt_id, next_sdt)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![sdt_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_remove_content_control(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    sdt_id: NodeId,
    keep_content: bool,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = find_element_indexed(&part, index, sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if sdt.kind != NodeKind::ContentControl {
        return Err(StoreRejection::InvalidOperation(
            "RemoveContentControl target must be a content control".to_owned(),
        ));
    }
    check_signature_sdt_target(&sdt, signature_provider)?;
    if has_revision_ancestor(&part, index, sdt_id) || subtree_has_revision_markup(&sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, sdt_id);
    if anc.wrapper_locked
        || anc.content_locked
        || anc.data_bound
        || sdt_is_locked(&sdt, true, false)
    {
        return Err(StoreRejection::ContentControlLocked);
    }

    let loc = index.location(sdt_id).ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let parent = find_element_indexed(&part, index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let mut old_rel_ids = Vec::new();
    let mut next_children = parent.children.to_vec();
    let deleted = if keep_content {
        let kept_nodes = sdt_content_index(&sdt)
            .and_then(|i| sdt.children[i].as_element())
            .map_or_else(Vec::new, |c| c.children.to_vec());
        if is_valid_block_container(&parent) && kept_nodes.is_empty() {
            let _ = check_block_subtree_removable(&part, index, &sdt, parent_id, loc.story_root)?;
        }
        next_children.splice(loc.child_index..=loc.child_index, kept_nodes);
        vec![sdt_id]
    } else {
        if let Some(idx) = sdt_content_index(&sdt)
            && let Some(content) = sdt.children[idx].as_element()
            && subtree_has_locked_sdt(content)
        {
            return Err(StoreRejection::ContentControlLocked);
        }
        collect_drawing_rel_ids(&sdt, &mut old_rel_ids);
        let mut doomed = if is_valid_block_container(&parent) {
            check_block_subtree_removable(&part, index, &sdt, parent_id, loc.story_root)?
        } else {
            let mut ids = Vec::new();
            collect_subtree_ids(&sdt, &mut ids);
            ids
        };
        if doomed.is_empty() {
            doomed.push(sdt_id);
        }
        next_children.remove(loc.child_index);
        doomed
    };

    let updated_part =
        replace_element_in_part(&part, index, parent_id, parent.with_children(next_children))?;
    commit_part_to_package(pkg, index, updated_part.clone());

    let mut touched_parts = vec![target_part.clone()];
    for old_rid in old_rel_ids {
        gc_removed_drawing_rel(
            pkg,
            &updated_part,
            target_part,
            &old_rid,
            &mut touched_parts,
        )?;
    }

    let impact = if is_valid_block_container(&parent) {
        ImpactClass::FlowStructural
    } else {
        ImpactClass::ParagraphLocal
    };
    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![parent_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts,
    })
}

/// Parses `<w:lock>`, `<w:placeholder>`, `<w:showingPlcHdr>`, `<w:tabIndex>`, and `<rocx:formValidation>` from `<w:sdt>`.
#[must_use]
pub fn parse_sdt_form_props(sdt: &OoxmlElement) -> SdtFormProps {
    let mut out = SdtFormProps {
        lock: ContentControlLock::Unlocked,
        placeholder: None,
        showing_placeholder: false,
        tab_index: None,
        required: false,
        validation: None,
    };
    let Some((_, pr)) = find_sdt_pr(sdt) else {
        return out;
    };
    out.placeholder = read_placeholder_text(pr);
    for child in &pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("lock")
            && let Some(val) = ce.wml_attr("val")
        {
            out.lock = match val {
                "sdtLocked" => ContentControlLock::SdtLocked,
                "contentLocked" => ContentControlLock::ContentLocked,
                "sdtContentLocked" => ContentControlLock::SdtContentLocked,
                _ => ContentControlLock::Unlocked,
            };
        } else if ce.is_wml("showingPlcHdr")
            && ce
                .wml_attr("val")
                .is_none_or(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        {
            out.showing_placeholder = true;
        } else if ce.is_wml("tabIndex")
            && let Some(val) = ce.wml_attr("val")
            && let Ok(idx) = val.trim().parse::<u32>()
        {
            out.tab_index = Some(idx);
        } else if is_rocx_form_validation_elem(ce) {
            parse_rocx_form_validation_attrs(ce, &mut out);
        }
    }
    out
}

fn parse_rocx_form_validation_attrs(elem: &OoxmlElement, out: &mut SdtFormProps) {
    out.required = elem
        .attr(&XmlNamespace::None, "required")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let rule = match elem.attr(&XmlNamespace::None, "rule") {
        Some("email") => Some(FormValidationRule::Email),
        Some("phone") => Some(FormValidationRule::Phone),
        Some("zipCode") => Some(FormValidationRule::ZipCode),
        Some("numberRange") => {
            let min = elem
                .attr(&XmlNamespace::None, "min")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite());
            let max = elem
                .attr(&XmlNamespace::None, "max")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite());
            Some(FormValidationRule::NumberRange { min, max })
        }
        Some("regex") => {
            elem.attr(&XmlNamespace::None, "pattern")
                .map(|pat| FormValidationRule::Regex {
                    pattern: pat.to_owned(),
                    message: elem.attr(&XmlNamespace::None, "message").map(str::to_owned),
                })
        }
        _ => None,
    };
    if let Some(r) = rule
        && r.validate().is_ok()
    {
        out.validation = Some(r);
    }
}

fn is_non_form_gallery_sdt(sdt: &OoxmlElement) -> bool {
    let Some((_, pr)) = find_sdt_pr(sdt) else {
        return false;
    };
    pr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| {
            if ce.is_wml("equation")
                || ce.is_wml("bibliography")
                || ce.is_wml("citation")
                || ce.is_wml("group")
            {
                return true;
            }
            ce.is_wml("docPartObj")
                && ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|g| {
                        g.is_wml("docPartGallery")
                            && g.wml_attr("val").is_some_and(|v| {
                                matches!(
                                    v,
                                    "Table of Contents"
                                        | "Table of Figures"
                                        | "Index"
                                        | "Bibliography"
                                        | "Cover Pages"
                                        | "Equations"
                                        | "Watermarks"
                                        | "Page Numbers"
                                )
                            })
                    })
        })
}

/// Returns `true` when `<w:sdt>` is a user-fillable form content control rather than a gallery
/// or digital signature control.
#[must_use]
pub fn is_form_eligible_sdt(sdt: &OoxmlElement) -> bool {
    !is_signature_sdt(sdt) && !is_non_form_gallery_sdt(sdt)
}

fn find_picture_alt_in_elem(elem: &OoxmlElement, depth: usize) -> Option<String> {
    if depth > 24 {
        return None;
    }
    if elem.kind == NodeKind::DrawingDocPr
        && let Some(descr) = elem
            .attr(&XmlNamespace::None, "descr")
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(descr.to_owned());
    }
    let mut cnv_fallback = None;
    for ce in elem.children.iter().filter_map(OoxmlNode::as_element) {
        if let Some(found) = find_picture_alt_in_elem(ce, depth + 1) {
            return Some(found);
        }
        if ce.namespace == XmlNamespace::Pic
            && ce.local_name.as_ref() == "cNvPr"
            && let Some(descr) = ce
                .attr(&XmlNamespace::None, "descr")
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            cnv_fallback = Some(descr.to_owned());
        }
    }
    cnv_fallback
}

fn sdt_contains_picture_blip(elem: &OoxmlElement, depth: usize) -> bool {
    if depth > 24 {
        return false;
    }
    if elem.kind == NodeKind::PictureBlip || elem.kind == NodeKind::Drawing {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| sdt_contains_picture_blip(ce, depth + 1))
}

fn parse_doc_part_meta(elem: &OoxmlElement) -> (Option<String>, Option<String>, bool) {
    let mut gallery = None;
    let mut category = None;
    let mut unique = false;
    for ch in elem.children.iter().filter_map(OoxmlNode::as_element) {
        if ch.is_wml("docPartGallery") {
            gallery = ch.wml_attr("val").map(str::to_owned);
        } else if ch.is_wml("docPartCategory") {
            category = ch.wml_attr("val").map(str::to_owned);
        } else if ch.is_wml("docPartUnique") {
            unique = true;
        }
    }
    (gallery, category, unique)
}

fn read_sdt_kind_and_meta(sdt: &OoxmlElement) -> (ContentControlKind, Option<String>) {
    let Some((_, pr)) = find_sdt_pr(sdt) else {
        return (ContentControlKind::RichText, None);
    };
    for ce in pr.children.iter().filter_map(OoxmlNode::as_element) {
        match ce.kind {
            NodeKind::ContentControlText => return (ContentControlKind::PlainText, None),
            NodeKind::ContentControlPicture => return (ContentControlKind::Picture, None),
            NodeKind::ContentControlCheckbox => {
                let checked = ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.kind == NodeKind::ContentControlChecked || e.is_w14("checked"))
                    .and_then(|e| {
                        e.attr(&XmlNamespace::W14, "val")
                            .or_else(|| e.attr(&XmlNamespace::None, "val"))
                    })
                    .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                return (ContentControlKind::Checkbox { checked }, None);
            }
            NodeKind::ContentControlDropDownList | NodeKind::ContentControlComboBox => {
                let combo_box =
                    ce.kind == NodeKind::ContentControlComboBox || ce.is_wml("comboBox");
                let items = ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|i| i.kind == NodeKind::ContentControlListItem || i.is_wml("listItem"))
                    .map(|i| ContentControlListItem {
                        display_text: i.wml_attr("displayText").unwrap_or("").to_owned(),
                        value: i
                            .wml_attr("value")
                            .or_else(|| i.wml_attr("displayText"))
                            .unwrap_or("")
                            .to_owned(),
                    })
                    .collect();
                return (ContentControlKind::Dropdown { items, combo_box }, None);
            }
            NodeKind::ContentControlDate => {
                let full_date = ce
                    .wml_attr("fullDate")
                    .or_else(|| ce.attr(&XmlNamespace::None, "fullDate"))
                    .map(str::to_owned);
                let format = ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| {
                        e.kind == NodeKind::ContentControlDateFormat || e.is_wml("dateFormat")
                    })
                    .and_then(|e| e.wml_attr("val"))
                    .map(str::to_owned);
                let locale = ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.kind == NodeKind::ContentControlLid || e.is_wml("lid"))
                    .and_then(|e| e.wml_attr("val"))
                    .map(str::to_owned);
                return (ContentControlKind::Date { format, locale }, full_date);
            }
            _ if elem_is_signature_marker(ce) => return (ContentControlKind::SignatureLine, None),
            _ if ce.is_wml("richText") => return (ContentControlKind::RichText, None),
            _ if ce.is_wml("text") => return (ContentControlKind::PlainText, None),
            _ if ce.is_wml("picture") => return (ContentControlKind::Picture, None),
            _ if ce.is_wml("group") => return (ContentControlKind::Group, None),
            _ if ce.is_wml("equation") => return (ContentControlKind::Equation, None),
            _ if ce.is_wml("citation") => return (ContentControlKind::Citation, None),
            _ if ce.is_wml("bibliography") => return (ContentControlKind::Bibliography, None),
            _ if ce.is_wml("docPartObj") => {
                let (gallery, category, unique) = parse_doc_part_meta(ce);
                return (
                    ContentControlKind::DocPartObj {
                        gallery,
                        category,
                        unique,
                    },
                    None,
                );
            }
            _ if ce.is_wml("docPartList") => {
                let (gallery, category, unique) = parse_doc_part_meta(ce);
                return (
                    ContentControlKind::DocPartList {
                        gallery,
                        category,
                        unique,
                    },
                    None,
                );
            }
            _ if ce.namespace == XmlNamespace::W15
                && ce.local_name.as_ref() == "repeatingSection" =>
            {
                let section_title = ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| {
                        c.namespace == XmlNamespace::W15 && c.local_name.as_ref() == "sectionTitle"
                    })
                    .and_then(|c| {
                        c.attr(&XmlNamespace::W15, "val")
                            .or_else(|| c.attr(&XmlNamespace::None, "val"))
                    })
                    .map(str::to_owned);
                let allow_insert_delete = !ce.children.iter().filter_map(OoxmlNode::as_element).any(|c| {
                    c.namespace == XmlNamespace::W15
                        && c.local_name.as_ref() == "doNotAllowInsertDeleteSection"
                        && c.attr(&XmlNamespace::W15, "val")
                            .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
                });
                return (
                    ContentControlKind::RepeatingSection {
                        section_title,
                        allow_insert_delete,
                    },
                    None,
                );
            }
            _ if ce.namespace == XmlNamespace::W15
                && ce.local_name.as_ref() == "repeatingSectionItem" =>
            {
                return (ContentControlKind::RepeatingSectionItem, None);
            }
            _ => {}
        }
    }
    (ContentControlKind::RichText, None)
}

fn elem_has_block_children(elem: &OoxmlElement) -> bool {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| {
            matches!(
                c.kind,
                NodeKind::Paragraph | NodeKind::Table | NodeKind::TableRow | NodeKind::TableCell
            ) || (c.kind == NodeKind::ContentControl
                && sdt_content_index(c)
                    .and_then(|i| c.children[i].as_element())
                    .is_some_and(|sc| elem_has_block_children(sc)))
        })
}

fn collect_sdt_content_text(elem: &OoxmlElement, depth: usize, out: &mut String) {
    if depth > 24 {
        return;
    }
    if !elem_has_block_children(elem) {
        let inline_txt = project_final_paragraph_text(elem);
        if !inline_txt.is_empty() {
            out.push_str(&inline_txt);
        }
        return;
    }
    for ch in elem.children.iter().filter_map(OoxmlNode::as_element) {
        match ch.kind {
            NodeKind::Paragraph => {
                let txt = project_final_paragraph_text(ch);
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&txt);
            }
            NodeKind::ContentControl => {
                if let Some(ci) = sdt_content_index(ch)
                    && let Some(sc) = ch.children[ci].as_element()
                {
                    collect_sdt_content_text(sc, depth + 1, out);
                }
            }
            NodeKind::Table | NodeKind::TableRow | NodeKind::TableCell => {
                collect_sdt_content_text(ch, depth + 1, out);
            }
            _ => {}
        }
    }
}

/// Extracts plain display text from either an inline or block `<w:sdt>`.
pub(crate) fn extract_sdt_display_text(sdt: &OoxmlElement) -> String {
    let Some(content_elem) = sdt_content_index(sdt).and_then(|i| sdt.children[i].as_element())
    else {
        return String::new();
    };
    let mut out = String::new();
    collect_sdt_content_text(content_elem, 0, &mut out);
    out
}

fn summarize_sdt_element(
    part_id: &PartId,
    sdt: &OoxmlElement,
    in_table_cell: bool,
    document_order: usize,
) -> ContentControlSummary {
    let props = parse_sdt_form_props(sdt);
    let (kind, full_date) = read_sdt_kind_and_meta(sdt);
    let pr = find_sdt_pr(sdt).map(|(_, p)| p);
    let alias = pr.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("alias"))
            .and_then(|e| e.wml_attr("val"))
            .map(str::to_owned)
    });
    let tag = pr.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("tag"))
            .and_then(|e| e.wml_attr("val"))
            .map(str::to_owned)
    });

    let content_elem = sdt_content_index(sdt).and_then(|i| sdt.children[i].as_element());
    let raw_text = extract_sdt_display_text(sdt);
    let has_picture = content_elem.is_some_and(|c| sdt_contains_picture_blip(c, 0));
    let picture_alt = if matches!(kind, ContentControlKind::Picture) {
        content_elem.and_then(|c| find_picture_alt_in_elem(c, 0))
    } else {
        None
    };
    let current_value = if props.showing_placeholder {
        String::new()
    } else {
        raw_text
    };
    let effective_val: &str = match &kind {
        ContentControlKind::Checkbox { checked } => {
            if *checked {
                "true"
            } else {
                ""
            }
        }
        ContentControlKind::Picture => {
            if has_picture {
                "image"
            } else {
                ""
            }
        }
        _ => current_value.as_str(),
    };
    let validation_error = if props.required || props.validation.is_some() {
        let rule = props
            .validation
            .as_ref()
            .unwrap_or(&FormValidationRule::None);
        validate_form_field_value(rule, props.required, effective_val).err()
    } else {
        None
    };

    ContentControlSummary {
        sdt_id: sdt.id,
        part_id: part_id.clone(),
        kind,
        alias,
        tag,
        lock: props.lock,
        placeholder: props.placeholder,
        showing_placeholder: props.showing_placeholder,
        tab_index: props.tab_index,
        required: props.required,
        validation: props.validation,
        current_value,
        full_date,
        picture_alt,
        validation_error,
        in_table_cell,
        document_order,
    }
}

fn is_story_part_for_forms(part_id: &PartId, main_id: &PartId) -> bool {
    if part_id == main_id {
        return true;
    }
    let s = part_id.as_str();
    let Some(name) = s.strip_prefix("word/") else {
        return false;
    };
    name.ends_with(".xml")
        && (name.starts_with("header")
            || name.starts_with("footer")
            || name == "footnotes.xml"
            || name == "endnotes.xml")
}

fn collect_sdts_in_element(
    part_id: &PartId,
    elem: &OoxmlElement,
    in_table_cell: bool,
    depth: usize,
    out: &mut Vec<ContentControlSummary>,
) {
    if depth > MAX_SDT_WALK_DEPTH {
        return;
    }
    if matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
    ) || elem.is_wml("del")
        || elem.is_wml("moveFrom")
    {
        return;
    }
    let next_tc = in_table_cell || elem.kind == NodeKind::TableCell || elem.is_wml("tc");
    if elem.kind == NodeKind::ContentControl
        && !is_signature_sdt(elem)
        && !is_non_form_gallery_sdt(elem)
    {
        let order = out.len();
        out.push(summarize_sdt_element(part_id, elem, next_tc, order));
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_sdts_in_element(part_id, ce, next_tc, depth + 1, out);
        }
    }
}

/// Lists all content controls across story parts (including controls inside table cells),
/// sorted by explicit `tabIndex` ascending and then document traversal order.
#[must_use]
pub fn list_document_content_controls(pkg: &OoxmlPackage) -> Vec<ContentControlSummary> {
    let mut out = Vec::new();
    let main_id = pkg.main_part_id();
    let main_part = pkg.main_part();
    collect_sdts_in_element(main_id, &main_part.root, false, 0, &mut out);
    for (part_id, part) in pkg.parts() {
        if part_id != main_id && is_story_part_for_forms(part_id, main_id) {
            collect_sdts_in_element(part_id, &part.root, false, 0, &mut out);
        }
    }
    out.sort_by_key(|s| {
        (
            s.tab_index.is_none(),
            s.tab_index.unwrap_or(0),
            s.document_order,
        )
    });
    out
}

fn find_inline_sdt_in_children(
    children: &[OoxmlNode],
    base_utf16: usize,
    target_utf16: usize,
    depth: usize,
) -> Option<NodeId> {
    if depth > MAX_INLINE_DEPTH {
        return None;
    }
    let mut cursor = base_utf16;
    let mut boundary_match = None;
    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_skipped_inline(ce) || is_ppr(ce) {
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = c_start + len;
        cursor = c_end;
        let is_sdt =
            (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt")) && !is_signature_sdt(ce);
        if is_sdt {
            if let Some(idx) = sdt_content_index(ce)
                && let Some(content) = ce.children[idx].as_element()
                && let Some(inner) =
                    find_inline_sdt_in_children(&content.children, c_start, target_utf16, depth + 1)
            {
                return Some(inner);
            }
            if target_utf16 >= c_start && target_utf16 < c_end {
                return Some(ce.id);
            }
            if target_utf16 == c_end {
                boundary_match = Some(ce.id);
            }
        } else if is_transparent_inline_wrapper(ce)
            && target_utf16 >= c_start
            && target_utf16 <= c_end
            && let Some(found) =
                find_inline_sdt_in_children(&ce.children, c_start, target_utf16, depth + 1)
        {
            return Some(found);
        }
    }
    boundary_match
}

/// Returns the innermost inline `<w:sdt>` `NodeId` inside `paragraph` enclosing `utf16_offset`.
#[must_use]
pub fn inline_sdt_at_utf16(paragraph: &OoxmlElement, utf16_offset: usize) -> Option<NodeId> {
    find_inline_sdt_in_children(&paragraph.children, 0, utf16_offset, 0)
}

fn find_inline_sdt_start_in_children(
    children: &[OoxmlNode],
    base_utf16: usize,
    target_sdt_id: NodeId,
    depth: usize,
) -> Option<usize> {
    if depth > MAX_INLINE_DEPTH {
        return None;
    }
    let mut cursor = base_utf16;
    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_skipped_inline(ce) || is_ppr(ce) {
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        cursor += len;
        if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt")) && ce.id == target_sdt_id {
            return Some(c_start);
        }
        let nested_children = if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
            sdt_content_index(ce)
                .and_then(|idx| ce.children[idx].as_element())
                .map(|c| &c.children[..])
        } else if is_transparent_inline_wrapper(ce) {
            Some(&ce.children[..])
        } else {
            None
        };
        if let Some(sub) = nested_children
            && let Some(found) =
                find_inline_sdt_start_in_children(sub, c_start, target_sdt_id, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

/// Returns the starting UTF-16 offset of inline `sdt_id` inside `paragraph`, if present.
#[must_use]
pub fn inline_sdt_start_utf16(paragraph: &OoxmlElement, sdt_id: NodeId) -> Option<usize> {
    find_inline_sdt_start_in_children(&paragraph.children, 0, sdt_id, 0)
}

/// Applies an SDT [`TreeDocOp`] while authorizing Signature Line SDT access against
/// an optional [`OoxmlSignatureProvider`].
pub fn apply_sdt_op_with_signature_provider(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<(), StoreRejection> {
    apply_sdt_op_inner(pkg, index, target_part, op, alloc, signature_provider).map(|_| ())
}

pub(crate) fn apply_sdt_op_inner(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::InsertContentControl {
            anchor_id,
            range,
            kind,
            alias,
            tag,
            lock,
            insert_after,
            placeholder,
            tab_index,
            required,
            validation,
        } => {
            let args = InsertSdtArgs {
                anchor_id: *anchor_id,
                range: *range,
                kind,
                alias: alias.as_deref(),
                tag: tag.as_deref(),
                lock: *lock,
                insert_after: *insert_after,
                placeholder: placeholder.as_deref(),
                tab_index: *tab_index,
                required: *required,
                validation: validation.as_ref(),
                signature_provider,
            };
            validate_insert_sdt_args(&args)?;
            match args.range {
                Some((start, end)) => apply_insert_content_control_inline(
                    pkg,
                    index,
                    target_part,
                    &args,
                    start,
                    end,
                    alloc,
                ),
                None => apply_insert_content_control_block(pkg, index, target_part, &args, alloc),
            }
        }
        TreeDocOp::SetContentControlValue { sdt_id, value } => apply_set_content_control_value(
            pkg,
            index,
            target_part,
            *sdt_id,
            value,
            alloc,
            signature_provider,
        ),
        TreeDocOp::SetContentControlProperties {
            sdt_id,
            alias,
            tag,
            lock,
            placeholder,
            tab_index,
            required,
            validation,
            kind,
        } => apply_set_content_control_properties(
            pkg,
            index,
            target_part,
            &SdtPropsUpdateArgs {
                sdt_id: *sdt_id,
                alias: alias.as_ref(),
                tag: tag.as_ref(),
                lock: *lock,
                placeholder: placeholder.as_ref(),
                tab_index: tab_index.as_ref(),
                required: *required,
                validation: validation.as_ref(),
                kind: kind.as_ref(),
                signature_provider,
            },
            alloc,
        ),
        TreeDocOp::RemoveContentControl {
            sdt_id,
            keep_content,
        } => apply_remove_content_control(
            pkg,
            index,
            target_part,
            *sdt_id,
            *keep_content,
            signature_provider,
        ),
        TreeDocOp::InsertRepeatingSectionItem {
            repeating_section_id,
            index: insert_index,
        } => apply_insert_repeating_section_item(
            pkg,
            index,
            target_part,
            *repeating_section_id,
            *insert_index,
            alloc,
        ),
        TreeDocOp::DuplicateRepeatingSectionItem {
            item_sdt_id,
            insert_after,
        } => apply_duplicate_repeating_section_item(
            pkg,
            index,
            target_part,
            *item_sdt_id,
            *insert_after,
            alloc,
        ),
        TreeDocOp::RemoveRepeatingSectionItem { item_sdt_id } => {
            apply_remove_repeating_section_item(pkg, index, target_part, *item_sdt_id)
        }
        TreeDocOp::ReorderRepeatingSectionItem {
            item_sdt_id,
            target_index,
        } => apply_reorder_repeating_section_item(
            pkg,
            index,
            target_part,
            *item_sdt_id,
            *target_index,
        ),
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-SDT op in apply_sdt_op".to_owned(),
        )),
    }
}

#[derive(Clone)]
struct ResolvedDataBinding {
    custom_xml_part_id: PartId,
    target: XPathTarget,
    expr: XPathExpr,
    prefixes: BTreeMap<String, String>,
    context_path: Option<Vec<usize>>,
}

pub(crate) fn sdt_has_w15_kind(sdt: &OoxmlElement, local: &str) -> bool {
    find_sdt_pr(sdt).is_some_and(|(_, pr)| {
        pr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.namespace == XmlNamespace::W15 && c.local_name.as_ref() == local)
    })
}

fn repeating_item_ordinal_in_section(section_sdt: &OoxmlElement, item_id: NodeId) -> Option<usize> {
    let content_idx = sdt_content_index(section_sdt)?;
    let content = section_sdt.children[content_idx].as_element()?;
    let mut ordinal = 0usize;
    for ch in &content.children {
        let Some(ce) = ch.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::ContentControl && sdt_has_w15_kind(ce, "repeatingSectionItem") {
            if ce.id == item_id {
                return Some(ordinal);
            }
            ordinal += 1;
        }
    }
    None
}

fn enclosing_repeating_context(
    pkg: &OoxmlPackage,
    part: &OoxmlPart,
    index: &PartIndex,
    sdt_id: NodeId,
) -> Option<(PartId, Vec<usize>)> {
    let mut cur = index.parent_of(sdt_id);
    let mut item_id: Option<NodeId> = None;
    for _ in 0..MAX_SDT_WALK_DEPTH {
        let pid = cur?;
        let elem = find_element_indexed(part, index, pid)?;
        if elem.kind == NodeKind::ContentControl {
            if item_id.is_none() && sdt_has_w15_kind(elem, "repeatingSectionItem") {
                item_id = Some(elem.id);
            } else if let Some(iid) = item_id
                && sdt_has_w15_kind(elem, "repeatingSection")
                && let Some(ord) = repeating_item_ordinal_in_section(elem, iid)
                && let Some(db) = parse_data_binding(elem)
                && let Some((cx_id, targets, _, _)) = resolve_binding_spec(pkg, &db, None)
                && let Some(XPathTarget::Element(path)) = targets.into_iter().nth(ord)
            {
                return Some((cx_id, path));
            }
        }
        cur = index.parent_of(pid);
    }
    None
}

type ResolvedBindingTargets = (PartId, Vec<XPathTarget>, XPathExpr, BTreeMap<String, String>);

fn resolve_binding_spec(
    pkg: &OoxmlPackage,
    db: &DataBindingSpec,
    context: Option<&(PartId, Vec<usize>)>,
) -> Option<ResolvedBindingTargets> {
    let expr = parse_xpath(&db.xpath).ok()?;
    let prefixes = match db.prefix_mappings.as_deref() {
        Some(raw) => parse_prefix_mappings(raw).ok()?,
        None => BTreeMap::new(),
    };
    let candidates = if let Some((ctx_part, _)) = context.filter(|_| !expr.absolute) {
        vec![ctx_part.clone()]
    } else {
        resolve_custom_xml_parts(pkg, db.store_item_id.as_deref())
    };
    let ctx_path = context
        .filter(|_| !expr.absolute)
        .map(|(_, p)| p.as_slice());
    for part_id in candidates {
        let Some(cx_part) = pkg.part(&part_id) else {
            continue;
        };
        if let Ok(targets) = evaluate_xpath_targets(cx_part, &expr, &prefixes, ctx_path)
            && !targets.is_empty()
        {
            return Some((part_id, targets, expr, prefixes));
        }
    }
    None
}

fn resolve_sdt_binding_target(
    pkg: &OoxmlPackage,
    part: &OoxmlPart,
    index: &PartIndex,
    sdt_id: NodeId,
) -> Option<ResolvedDataBinding> {
    let sdt = find_element_indexed(part, index, sdt_id)?;
    let db = parse_data_binding(sdt)?;
    let rep_ctx = enclosing_repeating_context(pkg, part, index, sdt_id);
    let (cx_id, targets, expr, prefixes) = resolve_binding_spec(pkg, &db, rep_ctx.as_ref())?;
    let target = targets.into_iter().next()?;
    let context_path = rep_ctx.filter(|_| !expr.absolute).map(|(_, p)| p);
    Some(ResolvedDataBinding {
        custom_xml_part_id: cx_id,
        target,
        expr,
        prefixes,
        context_path,
    })
}

/// Returns `true` when `sdt_id` in `part` has a `<w:dataBinding>` that resolves in `pkg`.
pub(crate) fn sdt_binding_is_resolvable(
    pkg: &OoxmlPackage,
    part: &OoxmlPart,
    index: &PartIndex,
    sdt_id: NodeId,
) -> bool {
    resolve_sdt_binding_target(pkg, part, index, sdt_id).is_some()
}

/// Returns `true` when any enclosing non-repeating `dataBinding` SDT around `node_id` resolves in `pkg`.
pub(crate) fn ancestor_data_bound_sdt_resolvable(
    pkg: &OoxmlPackage,
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
) -> bool {
    let mut cur = index.parent_of(node_id);
    for _ in 0..MAX_SDT_WALK_DEPTH {
        let Some(pid) = cur else {
            break;
        };
        if let Some(elem) = find_element_indexed(part, index, pid)
            && elem.kind == NodeKind::ContentControl
            && !sdt_has_w15_kind(elem, "repeatingSection")
            && parse_data_binding(elem).is_some()
        {
            return resolve_sdt_binding_target(pkg, part, index, pid).is_some();
        }
        cur = index.parent_of(pid);
    }
    false
}

fn bound_xml_string_for_value(
    value: &ContentControlValue,
    show_ph_after: bool,
    display_text: &str,
    binding: &ResolvedDataBinding,
) -> String {
    match value {
        ContentControlValue::Checkbox(checked) => {
            let prefer_numeric = matches!(&binding.target, XPathTarget::Element(_));
            let _ = prefer_numeric;
            if *checked {
                "true".to_owned()
            } else {
                "false".to_owned()
            }
        }
        ContentControlValue::Date {
            full_date,
            display_text: dt,
        } => full_date.clone().unwrap_or_else(|| dt.clone()),
        ContentControlValue::ListValue(raw) => raw.clone(),
        ContentControlValue::Text(raw) => {
            if show_ph_after {
                String::new()
            } else {
                raw.clone()
            }
        }
        _ => display_text.to_owned(),
    }
}

fn apply_xml_value_to_sdt_element(
    part: &OoxmlPart,
    index: &PartIndex,
    sdt: &Arc<OoxmlElement>,
    xml_val: &str,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<Arc<OoxmlElement>>, StoreRejection> {
    let Some(content_idx) = sdt_content_index(sdt) else {
        return Ok(None);
    };
    let Some(content) = sdt.children[content_idx].as_element() else {
        return Ok(None);
    };
    let builder = WmlBuilder::for_part(part);
    let pr_pair = find_sdt_pr(sdt);
    let sdt_type = classify_sdt_type(pr_pair.map(|(_, e)| e));
    let mut next_children = sdt.children.to_vec();
    let (display_text, allow_newlines, show_ph) = match sdt_type {
        SdtTypeTag::Checkbox => {
            let checked = matches!(xml_val.trim().to_ascii_lowercase().as_str(), "1" | "true");
            if let Some((pr_idx, pr_elem)) = pr_pair {
                let (updated_pr, glyph) =
                    update_checkbox_pr(&clear_showing_plc_hdr(pr_elem), checked, alloc);
                next_children[pr_idx] = OoxmlNode::Element(updated_pr);
                (glyph, false, false)
            } else {
                return Ok(None);
            }
        }
        SdtTypeTag::DropDown { combo_box } => {
            if let Some((pr_idx, pr_elem)) = pr_pair {
                let disp = resolve_dropdown_display(pr_elem, combo_box, xml_val)
                    .unwrap_or_else(|_| xml_val.to_owned());
                next_children[pr_idx] = OoxmlNode::Element(clear_showing_plc_hdr(pr_elem));
                (disp, false, false)
            } else {
                return Ok(None);
            }
        }
        SdtTypeTag::Date => {
            if let Some((pr_idx, pr_elem)) = pr_pair {
                let fd = (!xml_val.trim().is_empty()).then_some(xml_val);
                let updated_pr =
                    update_date_pr_full_date(&clear_showing_plc_hdr(pr_elem), fd, &builder)?;
                next_children[pr_idx] = OoxmlNode::Element(updated_pr);
            }
            (xml_val.to_owned(), false, false)
        }
        SdtTypeTag::RichText => {
            let ph = pr_pair.and_then(|(_, pr)| read_placeholder_text(pr));
            if xml_val.is_empty()
                && let Some(ph_text) = ph
            {
                (ph_text, true, true)
            } else {
                (xml_val.to_owned(), true, false)
            }
        }
        SdtTypeTag::PlainText => {
            let ph = pr_pair.and_then(|(_, pr)| read_placeholder_text(pr));
            if xml_val.is_empty()
                && let Some(ph_text) = ph
            {
                (ph_text, false, true)
            } else {
                (xml_val.to_owned(), false, false)
            }
        }
        SdtTypeTag::Picture | SdtTypeTag::Gallery => return Ok(None),
    };

    if matches!(sdt_type, SdtTypeTag::PlainText | SdtTypeTag::RichText)
        && let Some((pr_idx, pr_elem)) = pr_pair
    {
        next_children[pr_idx] = OoxmlNode::Element(set_or_clear_showing_plc_hdr(
            pr_elem,
            show_ph,
            &builder,
            alloc,
        ));
    }

    let sanitized_disp = if !allow_newlines && display_text.contains(['\n', '\r']) {
        display_text.replace(['\r', '\n'], " ")
    } else {
        display_text
    };
    let (updated_content, _) = build_updated_sdt_content(
        part,
        index,
        &SdtContentUpdate {
            sdt,
            content,
            value_text: &sanitized_disp,
            allow_newlines,
        },
        &builder,
        alloc,
    )?;
    next_children[content_idx] = OoxmlNode::Element(updated_content);
    Ok(Some(sdt.with_children(next_children)))
}

fn collect_bound_sdt_ids(elem: &OoxmlElement, depth: usize, out: &mut Vec<NodeId>) {
    if depth > MAX_SDT_WALK_DEPTH {
        return;
    }
    if elem.kind == NodeKind::ContentControl
        && !sdt_has_w15_kind(elem, "repeatingSection")
        && parse_data_binding(elem).is_some()
    {
        out.push(elem.id);
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_bound_sdt_ids(ce, depth + 1, out);
        }
    }
}

fn write_back_and_refresh_siblings(
    pkg: &mut OoxmlPackage,
    primary_index: &mut PartIndex,
    primary_part_id: &PartId,
    origin_sdt_id: NodeId,
    binding: &ResolvedDataBinding,
    xml_val: &str,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let cx_part = pkg
        .part(&binding.custom_xml_part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let updated_cx = evaluate_xpath_write(
        &cx_part,
        &binding.expr,
        &binding.prefixes,
        xml_val,
        binding.context_path.as_deref(),
    )
    .map_err(StoreRejection::from)?
    .ok_or(StoreRejection::ContentControlLocked)?;
    ensure_part(pkg, updated_cx).map_err(map_store_err)?;
    push_unique_part(touched_parts, binding.custom_xml_part_id.clone());

    let main_id = pkg.main_part_id().clone();
    let story_ids: Vec<PartId> = pkg
        .parts()
        .keys()
        .filter(|pid| is_story_part_for_forms(pid, &main_id))
        .cloned()
        .collect();
    for story_id in story_ids {
        let Some(mut cur_part) = pkg.part(&story_id).cloned() else {
            continue;
        };
        let mut cur_index = PartIndex::build(&cur_part);
        let mut bound_ids = Vec::new();
        collect_bound_sdt_ids(&cur_part.root, 0, &mut bound_ids);
        let mut alloc = NodeIdAllocator::from_part(&cur_part);
        let mut modified = false;
        for sid in bound_ids {
            if story_id == *primary_part_id && sid == origin_sdt_id {
                continue;
            }
            let Some(other_bind) = resolve_sdt_binding_target(pkg, &cur_part, &cur_index, sid)
            else {
                continue;
            };
            if other_bind.custom_xml_part_id != binding.custom_xml_part_id
                || other_bind.target != binding.target
            {
                continue;
            }
            let Some(sdt_elem) = find_element_indexed(&cur_part, &cur_index, sid).cloned() else {
                continue;
            };
            if sdt_own_lock_state(&sdt_elem).content_locked {
                continue;
            }
            if let Some(next_sdt) =
                apply_xml_value_to_sdt_element(&cur_part, &cur_index, &sdt_elem, xml_val, &mut alloc)?
            {
                cur_part = replace_element_in_part(&cur_part, &cur_index, sid, next_sdt)?;
                cur_index = PartIndex::build(&cur_part);
                modified = true;
            }
        }
        if modified {
            ensure_part(pkg, cur_part.clone()).map_err(map_store_err)?;
            push_unique_part(touched_parts, story_id.clone());
            if story_id == *primary_part_id {
                *primary_index = cur_index;
            }
        }
    }
    Ok(())
}

/// Synchronizes `customXml/item*.xml` and sibling SDTs after direct paragraph text mutations inside a data-bound SDT.
pub(crate) fn sync_bound_sdts_for_paragraph(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    part_id: &PartId,
    paragraph_id: NodeId,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let part = pkg
        .part(part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut sdt_ids = Vec::new();
    let mut cur = index.parent_of(paragraph_id);
    for _ in 0..MAX_SDT_WALK_DEPTH {
        let Some(pid) = cur else {
            break;
        };
        if let Some(el) = find_element_indexed(&part, index, pid)
            && el.kind == NodeKind::ContentControl
            && !sdt_has_w15_kind(el, "repeatingSection")
            && parse_data_binding(el).is_some()
        {
            sdt_ids.push(pid);
            break;
        }
        cur = index.parent_of(pid);
    }
    if let Some(para) = find_element_indexed(&part, index, paragraph_id) {
        collect_bound_sdt_ids(para, 0, &mut sdt_ids);
    }
    for sdt_id in sdt_ids {
        let Some(cur_part) = pkg.part(part_id).cloned() else {
            continue;
        };
        let Some(binding) = resolve_sdt_binding_target(pkg, &cur_part, index, sdt_id) else {
            continue;
        };
        let Some(sdt_elem) = find_element_indexed(&cur_part, index, sdt_id) else {
            continue;
        };
        let props = parse_sdt_form_props(sdt_elem);
        let text_val = if props.showing_placeholder {
            String::new()
        } else {
            extract_sdt_display_text(sdt_elem)
        };
        write_back_and_refresh_siblings(
            pkg,
            index,
            part_id,
            sdt_id,
            &binding,
            &text_val,
            touched_parts,
        )?;
    }
    Ok(())
}

/// Pushes current XML node values from `customXml/item*.xml` into all matching data-bound `<w:sdt>` controls.
pub fn sync_sdts_from_custom_xml(pkg: &mut OoxmlPackage) -> Result<Vec<PartId>, StoreRejection> {
    let mut touched = Vec::new();
    let main_id = pkg.main_part_id().clone();
    let story_ids: Vec<PartId> = pkg
        .parts()
        .keys()
        .filter(|pid| is_story_part_for_forms(pid, &main_id))
        .cloned()
        .collect();
    for story_id in story_ids {
        let Some(mut cur_part) = pkg.part(&story_id).cloned() else {
            continue;
        };
        let mut cur_index = PartIndex::build(&cur_part);
        let mut bound_ids = Vec::new();
        collect_bound_sdt_ids(&cur_part.root, 0, &mut bound_ids);
        let mut alloc = NodeIdAllocator::from_part(&cur_part);
        let mut modified = false;
        for sid in bound_ids {
            let Some(binding) = resolve_sdt_binding_target(pkg, &cur_part, &cur_index, sid) else {
                continue;
            };
            let Some(cx_part) = pkg.part(&binding.custom_xml_part_id) else {
                continue;
            };
            let Ok(Some(xml_val)) = evaluate_xpath_read(
                cx_part,
                &binding.expr,
                &binding.prefixes,
                binding.context_path.as_deref(),
            ) else {
                continue;
            };
            let Some(sdt_elem) = find_element_indexed(&cur_part, &cur_index, sid).cloned() else {
                continue;
            };
            if sdt_own_lock_state(&sdt_elem).content_locked {
                continue;
            }
            if let Some(next_sdt) = apply_xml_value_to_sdt_element(
                &cur_part,
                &cur_index,
                &sdt_elem,
                &xml_val,
                &mut alloc,
            )? {
                cur_part = replace_element_in_part(&cur_part, &cur_index, sid, next_sdt)?;
                cur_index = PartIndex::build(&cur_part);
                modified = true;
            }
        }
        if modified {
            ensure_part(pkg, cur_part).map_err(map_store_err)?;
            push_unique_part(&mut touched, story_id);
        }
    }
    Ok(touched)
}

/// Updates a `customXml/item*.xml` node via bounded XPath and pushes the new value to all bound SDTs.
pub fn update_custom_xml_node_and_sync(
    pkg: &mut OoxmlPackage,
    store_item_id: Option<&str>,
    xpath: &str,
    prefix_mappings: Option<&str>,
    new_value: &str,
) -> Result<Vec<PartId>, StoreRejection> {
    let expr = parse_xpath(xpath).map_err(StoreRejection::from)?;
    let prefixes = match prefix_mappings {
        Some(raw) => parse_prefix_mappings(raw).map_err(StoreRejection::from)?,
        None => BTreeMap::new(),
    };
    let candidates = resolve_custom_xml_parts(pkg, store_item_id);
    let mut touched = Vec::new();
    for part_id in candidates {
        let Some(cx_part) = pkg.part(&part_id).cloned() else {
            continue;
        };
        if let Some(updated_cx) = evaluate_xpath_write(&cx_part, &expr, &prefixes, new_value, None)
            .map_err(StoreRejection::from)?
        {
            ensure_part(pkg, updated_cx).map_err(map_store_err)?;
            push_unique_part(&mut touched, part_id);
            break;
        }
    }
    if touched.is_empty() {
        return Err(StoreRejection::NodeNotFound);
    }
    for story_part in sync_sdts_from_custom_xml(pkg)? {
        push_unique_part(&mut touched, story_part);
    }
    Ok(touched)
}

fn find_repeating_section_items(content: &OoxmlElement) -> Vec<(usize, NodeId)> {
    content
        .children
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            c.as_element()
                .filter(|e| {
                    e.kind == NodeKind::ContentControl
                        && sdt_has_w15_kind(e, "repeatingSectionItem")
                })
                .map(|e| (i, e.id))
        })
        .collect()
}

fn repeating_section_allows_insert_delete(section_sdt: &OoxmlElement) -> bool {
    let Some((_, pr)) = find_sdt_pr(section_sdt) else {
        return true;
    };
    for ce in pr.children.iter().filter_map(OoxmlNode::as_element) {
        if ce.namespace == XmlNamespace::W15 && ce.local_name.as_ref() == "repeatingSection" {
            let blocked = ce.children.iter().filter_map(OoxmlNode::as_element).any(|c| {
                c.namespace == XmlNamespace::W15
                    && c.local_name.as_ref() == "doNotAllowInsertDeleteSection"
                    && c.attr(&XmlNamespace::W15, "val")
                        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
            });
            return !blocked;
        }
    }
    true
}

fn resolve_repeating_xml_items(
    pkg: &OoxmlPackage,
    section_sdt: &OoxmlElement,
) -> Option<(PartId, Vec<Vec<usize>>)> {
    let db = parse_data_binding(section_sdt)?;
    let (cx_id, targets, _, _) = resolve_binding_spec(pkg, &db, None)?;
    let paths: Vec<Vec<usize>> = targets
        .into_iter()
        .filter_map(|t| match t {
            XPathTarget::Element(p) => Some(p),
            XPathTarget::Attribute { .. } => None,
        })
        .collect();
    (!paths.is_empty()).then_some((cx_id, paths))
}

fn build_empty_repeating_item_sdt(
    part: &OoxmlPart,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let pr = build_sdt_pr(
        part,
        &SdtPrBuildArgs {
            alias: None,
            tag: None,
            lock: None,
            kind: &ContentControlKind::RepeatingSectionItem,
            placeholder: None,
            showing_placeholder: false,
            tab_index: None,
            required: false,
            validation: None,
        },
        builder,
        alloc,
    );
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Text,
            "t",
            Vec::new(),
            Vec::new(),
        ))],
    );
    let para = builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(run)],
    );
    let content = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlContent,
        "sdtContent",
        Vec::new(),
        vec![OoxmlNode::Element(para)],
    );
    builder.elem(
        alloc.alloc(),
        NodeKind::ContentControl,
        "sdt",
        Vec::new(),
        vec![OoxmlNode::Element(pr), OoxmlNode::Element(content)],
    )
}

fn apply_insert_repeating_section_item(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    repeating_section_id: NodeId,
    insert_at: Option<usize>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let section_sdt = find_element_indexed(&part, index, repeating_section_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if section_sdt.kind != NodeKind::ContentControl
        || !sdt_has_w15_kind(&section_sdt, "repeatingSection")
    {
        return Err(StoreRejection::InvalidOperation(
            "target must be a w15:repeatingSection content control".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, repeating_section_id)
        || subtree_has_revision_markup(&section_sdt)
    {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, repeating_section_id);
    if anc.content_locked || sdt_own_lock_state(&section_sdt).content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }
    if !repeating_section_allows_insert_delete(&section_sdt) {
        return Err(StoreRejection::ContentControlLocked);
    }
    let content_idx = sdt_content_index(&section_sdt).ok_or_else(|| {
        StoreRejection::InvalidOperation("repeatingSection missing sdtContent".to_owned())
    })?;
    let content = section_sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let items = find_repeating_section_items(content);
    let item_ordinal = insert_at.unwrap_or(items.len()).min(items.len());
    let template_elem = items
        .get(item_ordinal.saturating_sub(1))
        .or_else(|| items.first())
        .and_then(|&(ci, _)| content.children.get(ci).and_then(OoxmlNode::as_element));

    let builder = WmlBuilder::for_part(&part);
    let new_item = match template_elem {
        Some(tmpl) => clone_subtree_fresh_ids(tmpl, alloc),
        None => build_empty_repeating_item_sdt(&part, &builder, alloc),
    };
    let created_id = new_item.id;
    let raw_insert_idx = if items.is_empty() {
        content.children.len()
    } else if item_ordinal >= items.len() {
        items[items.len() - 1].0 + 1
    } else {
        items[item_ordinal].0
    };

    let mut next_content_ch = content.children.to_vec();
    next_content_ch.insert(raw_insert_idx, OoxmlNode::Element(new_item));
    let mut next_sdt_ch = section_sdt.children.to_vec();
    next_sdt_ch[content_idx] = OoxmlNode::Element(content.with_children(next_content_ch));
    let updated_section = ensure_ns_bindings_if_absent(
        &part,
        section_sdt.with_children(next_sdt_ch),
        &[("w15", XmlNamespace::W15)],
    );
    let updated_part =
        replace_element_in_part(&part, index, repeating_section_id, updated_section)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    if let Some((cx_id, xml_paths)) = resolve_repeating_xml_items(pkg, &section_sdt)
        && let Some(cx_part) = pkg.part(&cx_id).cloned()
    {
        let src_ord = item_ordinal.saturating_sub(1).min(xml_paths.len() - 1);
        let insert_child_idx = if item_ordinal >= xml_paths.len() {
            xml_paths[xml_paths.len() - 1]
                .last()
                .copied()
                .unwrap_or(0)
                + 1
        } else {
            xml_paths[item_ordinal].last().copied().unwrap_or(0)
        };
        let updated_cx =
            clone_xpath_item_in_part(&cx_part, &xml_paths[src_ord], insert_child_idx)?;
        ensure_part(pkg, updated_cx).map_err(map_store_err)?;
        push_unique_part(&mut touched_parts, cx_id);
        sync_and_rebuild_part_index(pkg, index, target_part, &mut touched_parts)?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![repeating_section_id],
        created_nodes: vec![created_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn sync_and_rebuild_part_index(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let mut rebuilt = false;
    for extra in sync_sdts_from_custom_xml(pkg)? {
        if &extra == target_part
            && !rebuilt
            && let Some(p) = pkg.part(target_part)
        {
            *index = PartIndex::build(p);
            rebuilt = true;
        }
        push_unique_part(touched_parts, extra);
    }
    Ok(())
}

fn apply_duplicate_repeating_section_item(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    item_sdt_id: NodeId,
    insert_after: bool,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let item_sdt = find_element_indexed(&part, index, item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if item_sdt.kind != NodeKind::ContentControl
        || !sdt_has_w15_kind(&item_sdt, "repeatingSectionItem")
    {
        return Err(StoreRejection::InvalidOperation(
            "DuplicateRepeatingSectionItem target must be a w15:repeatingSectionItem".to_owned(),
        ));
    }
    let content_id = index.parent_of(item_sdt_id).ok_or(StoreRejection::NodeNotFound)?;
    let section_id = index.parent_of(content_id).ok_or(StoreRejection::NodeNotFound)?;
    let section_sdt = find_element_indexed(&part, index, section_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if !sdt_has_w15_kind(&section_sdt, "repeatingSection") {
        return Err(StoreRejection::InvalidOperation(
            "repeatingSectionItem must reside inside a w15:repeatingSection".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, section_id) || subtree_has_revision_markup(&section_sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, section_id);
    if anc.content_locked || sdt_own_lock_state(&section_sdt).content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }
    if !repeating_section_allows_insert_delete(&section_sdt) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let content_idx = sdt_content_index(&section_sdt).ok_or(StoreRejection::NodeNotFound)?;
    let content = section_sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let items = find_repeating_section_items(content);
    let pos_in_items = items
        .iter()
        .position(|&(_, id)| id == item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let raw_idx = items[pos_in_items].0 + usize::from(insert_after);
    let cloned = clone_subtree_fresh_ids(&item_sdt, alloc);
    let created_id = cloned.id;

    let mut next_content_ch = content.children.to_vec();
    next_content_ch.insert(raw_idx, OoxmlNode::Element(cloned));
    let mut next_sdt_ch = section_sdt.children.to_vec();
    next_sdt_ch[content_idx] = OoxmlNode::Element(content.with_children(next_content_ch));
    let updated_part =
        replace_element_in_part(&part, index, section_id, section_sdt.with_children(next_sdt_ch))?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    if let Some((cx_id, xml_paths)) = resolve_repeating_xml_items(pkg, &section_sdt)
        && pos_in_items < xml_paths.len()
        && let Some(cx_part) = pkg.part(&cx_id).cloned()
    {
        let child_idx = xml_paths[pos_in_items].last().copied().unwrap_or(0)
            + usize::from(insert_after);
        let updated_cx = clone_xpath_item_in_part(&cx_part, &xml_paths[pos_in_items], child_idx)?;
        ensure_part(pkg, updated_cx).map_err(map_store_err)?;
        push_unique_part(&mut touched_parts, cx_id);
        sync_and_rebuild_part_index(pkg, index, target_part, &mut touched_parts)?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![section_id],
        created_nodes: vec![created_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn subtree_has_explicit_locked_sdt(elem: &OoxmlElement, depth: usize) -> bool {
    if depth > MAX_SDT_WALK_DEPTH {
        return false;
    }
    if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
        let lock = sdt_own_lock_state(elem);
        if lock.wrapper_locked || lock.content_locked {
            return true;
        }
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| subtree_has_explicit_locked_sdt(ce, depth + 1))
}

fn apply_remove_repeating_section_item(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    item_sdt_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let item_sdt = find_element_indexed(&part, index, item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if item_sdt.kind != NodeKind::ContentControl
        || !sdt_has_w15_kind(&item_sdt, "repeatingSectionItem")
    {
        return Err(StoreRejection::InvalidOperation(
            "RemoveRepeatingSectionItem target must be a w15:repeatingSectionItem".to_owned(),
        ));
    }
    let content_id = index.parent_of(item_sdt_id).ok_or(StoreRejection::NodeNotFound)?;
    let section_id = index.parent_of(content_id).ok_or(StoreRejection::NodeNotFound)?;
    let section_sdt = find_element_indexed(&part, index, section_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if !sdt_has_w15_kind(&section_sdt, "repeatingSection") {
        return Err(StoreRejection::InvalidOperation(
            "repeatingSectionItem must reside inside a w15:repeatingSection".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, section_id) || subtree_has_revision_markup(&item_sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, section_id);
    if anc.content_locked
        || sdt_own_lock_state(&section_sdt).content_locked
        || sdt_own_lock_state(&item_sdt).wrapper_locked
        || subtree_has_explicit_locked_sdt(&item_sdt, 0)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    if !repeating_section_allows_insert_delete(&section_sdt) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let content_idx = sdt_content_index(&section_sdt).ok_or(StoreRejection::NodeNotFound)?;
    let content = section_sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let items = find_repeating_section_items(content);
    if items.len() <= 1 {
        return Err(StoreRejection::BlockRequired);
    }
    let pos_in_items = items
        .iter()
        .position(|&(_, id)| id == item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let mut deleted = Vec::new();
    collect_subtree_ids(&item_sdt, &mut deleted);

    let mut next_content_ch = content.children.to_vec();
    next_content_ch.remove(items[pos_in_items].0);
    let mut next_sdt_ch = section_sdt.children.to_vec();
    next_sdt_ch[content_idx] = OoxmlNode::Element(content.with_children(next_content_ch));
    let updated_part =
        replace_element_in_part(&part, index, section_id, section_sdt.with_children(next_sdt_ch))?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    if let Some((cx_id, xml_paths)) = resolve_repeating_xml_items(pkg, &section_sdt)
        && pos_in_items < xml_paths.len()
        && let Some(cx_part) = pkg.part(&cx_id).cloned()
    {
        let updated_cx = remove_xpath_item_in_part(&cx_part, &xml_paths[pos_in_items])?;
        ensure_part(pkg, updated_cx).map_err(map_store_err)?;
        push_unique_part(&mut touched_parts, cx_id);
        sync_and_rebuild_part_index(pkg, index, target_part, &mut touched_parts)?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![section_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts,
    })
}

fn apply_reorder_repeating_section_item(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    item_sdt_id: NodeId,
    target_index: usize,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let item_sdt = find_element_indexed(&part, index, item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if item_sdt.kind != NodeKind::ContentControl
        || !sdt_has_w15_kind(&item_sdt, "repeatingSectionItem")
    {
        return Err(StoreRejection::InvalidOperation(
            "ReorderRepeatingSectionItem target must be a w15:repeatingSectionItem".to_owned(),
        ));
    }
    let content_id = index.parent_of(item_sdt_id).ok_or(StoreRejection::NodeNotFound)?;
    let section_id = index.parent_of(content_id).ok_or(StoreRejection::NodeNotFound)?;
    let section_sdt = find_element_indexed(&part, index, section_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if !sdt_has_w15_kind(&section_sdt, "repeatingSection") {
        return Err(StoreRejection::InvalidOperation(
            "repeatingSectionItem must reside inside a w15:repeatingSection".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, section_id) || subtree_has_revision_markup(&section_sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, section_id);
    if anc.content_locked || sdt_own_lock_state(&section_sdt).content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }

    let content_idx = sdt_content_index(&section_sdt).ok_or(StoreRejection::NodeNotFound)?;
    let content = section_sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let items = find_repeating_section_items(content);
    let from_idx = items
        .iter()
        .position(|&(_, id)| id == item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if target_index >= items.len() {
        return Err(StoreRejection::OutOfBounds);
    }
    if from_idx == target_index {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: vec![section_id],
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let mut reordered_nodes: Vec<OoxmlNode> = items
        .iter()
        .filter_map(|&(ci, _)| content.children.get(ci).cloned())
        .collect();
    let moved = reordered_nodes.remove(from_idx);
    reordered_nodes.insert(target_index, moved);
    let mut next_content_ch = content.children.to_vec();
    for (&(slot_idx, _), node) in items.iter().zip(reordered_nodes) {
        next_content_ch[slot_idx] = node;
    }

    let mut next_sdt_ch = section_sdt.children.to_vec();
    next_sdt_ch[content_idx] = OoxmlNode::Element(content.with_children(next_content_ch));
    let updated_part =
        replace_element_in_part(&part, index, section_id, section_sdt.with_children(next_sdt_ch))?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    if let Some((cx_id, xml_paths)) = resolve_repeating_xml_items(pkg, &section_sdt)
        && from_idx < xml_paths.len()
        && target_index < xml_paths.len()
        && let Some(cx_part) = pkg.part(&cx_id).cloned()
        && let Some(updated_cx) =
            reorder_xpath_items_in_part(&cx_part, &xml_paths, from_idx, target_index)?
    {
        ensure_part(pkg, updated_cx).map_err(map_store_err)?;
        push_unique_part(&mut touched_parts, cx_id);
        sync_and_rebuild_part_index(pkg, index, target_part, &mut touched_parts)?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![section_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

#[cfg(test)]
mod tests {
    use rocx_contracts::ResourceLimits;

    use crate::errors::StoreRejection;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, W14_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::ops::sdt::{
        ContentControlKind, ContentControlListItem, ContentControlLock, ContentControlValue,
        list_document_content_controls,
    };
    use crate::ops::{TreeDocOp, find_element_in_part};
    use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
    use crate::package::OoxmlPackage;
    use crate::revision_view::project_final_paragraph_text;
    use crate::store::TreeDocumentStore;
    use crate::tree::{NodeKind, OoxmlElement};

    fn pkg_with_settings(doc_xml: &str, settings_xml: &str) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .expect("zip fixture");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open fixture")
            .0
    }

    fn assert_d9_parity(pkg: &OoxmlPackage) {
        let saved = pkg.to_bytes().expect("serialize");
        let (reopened, _) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
        for (part_id, part) in pkg.parts() {
            let reopened_part = reopened.part(part_id).expect("part survives reopen");
            assert_eq!(
                canonical_ooxml_fingerprint(part),
                canonical_ooxml_fingerprint(reopened_part)
            );
        }
        let d1 = semantic_digest(pkg);
        let d2 = semantic_digest(&reopened);
        assert!(diff_semantic_digests(&d1, &d2).is_empty());
    }

    fn collect_fld_begins(elem: &OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
        if elem.kind == NodeKind::FldChar && elem.wml_attr("fldCharType") == Some("begin") {
            out.push(elem.id);
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                collect_fld_begins(ce, out);
            }
        }
    }

    #[test]
    fn sdt_and_legacy_form_ops_enforce_locks_and_forms_protection() {
        let unlocked_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Hello Plain</w:t></w:r></w:p>
                <w:p><w:r><w:t>Rich Control</w:t></w:r></w:p>
                <w:p><w:r><w:t>Controls</w:t></w:r></w:p>
                <w:p><w:r><w:t>Date</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &unlocked_settings));
        let p0 = store.index().paragraphs()[0];
        let p1 = store.index().paragraphs()[1];
        let p2 = store.index().paragraphs()[2];
        let p3 = store.index().paragraphs()[3];

        // 1) Insert all 5 kinds of ContentControls.
        let plain_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p0,
                range: Some((0, 11)),
                kind: ContentControlKind::PlainText,
                alias: Some("Greeting".to_owned()),
                tag: Some("greet".to_owned()),
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect("insert plain SDT")
            .created_nodes[0];

        let rich_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p1,
                range: Some((0, 12)),
                kind: ContentControlKind::RichText,
                alias: Some("Rich".to_owned()),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect("insert rich SDT")
            .created_nodes[0];

        let chk_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p2,
                range: Some((0, 0)),
                kind: ContentControlKind::Checkbox { checked: false },
                alias: Some("Agree".to_owned()),
                tag: Some("chk".to_owned()),
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect("insert checkbox SDT")
            .created_nodes[0];

        let dd_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p2,
                range: Some((1, 1)),
                kind: ContentControlKind::Dropdown {
                    items: vec![
                        ContentControlListItem {
                            display_text: "One".to_owned(),
                            value: "1".to_owned(),
                        },
                        ContentControlListItem {
                            display_text: "Two".to_owned(),
                            value: "2".to_owned(),
                        },
                    ],
                    combo_box: false,
                },
                alias: Some("Choice".to_owned()),
                tag: Some("dd".to_owned()),
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect("insert dropdown SDT")
            .created_nodes[0];

        let date_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p3,
                range: Some((0, 4)),
                kind: ContentControlKind::Date {
                    format: Some("yyyy-MM-dd".to_owned()),
                    locale: Some("en-US".to_owned()),
                },
                alias: Some("Due".to_owned()),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect("insert date SDT")
            .created_nodes[0];

        // 2) Update values on each kind.
        store
            .transact([
                TreeDocOp::SetContentControlValue {
                    sdt_id: plain_id,
                    value: ContentControlValue::Text("Updated Plain".to_owned()),
                },
                TreeDocOp::SetContentControlValue {
                    sdt_id: rich_id,
                    value: ContentControlValue::Text("Updated Rich".to_owned()),
                },
                TreeDocOp::SetContentControlValue {
                    sdt_id: chk_id,
                    value: ContentControlValue::Checkbox(true),
                },
                TreeDocOp::SetContentControlValue {
                    sdt_id: dd_id,
                    value: ContentControlValue::ListValue("2".to_owned()),
                },
                TreeDocOp::SetContentControlValue {
                    sdt_id: date_id,
                    value: ContentControlValue::Date {
                        full_date: Some("2026-11-20T00:00:00Z".to_owned()),
                        display_text: "2026-11-20".to_owned(),
                    },
                },
            ])
            .expect("set content control values");

        // Invalid dropdown item rejected.
        assert!(matches!(
            store.transact([TreeDocOp::SetContentControlValue {
                sdt_id: dd_id,
                value: ContentControlValue::ListValue("99".to_owned()),
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // 3) Verify lock rules: ContentLocked vs SdtLocked vs SdtContentLocked.
        store
            .transact([TreeDocOp::SetContentControlProperties {
                sdt_id: plain_id,
                alias: Some(Some("LockedContent".to_owned())),
                tag: Some(None),
                lock: Some(ContentControlLock::ContentLocked),
                placeholder: None,
                tab_index: None,
                required: None,
                validation: None,
                kind: None,
            }])
            .expect("lock ContentLocked");
        assert_eq!(
            store.transact([TreeDocOp::SetContentControlValue {
                sdt_id: plain_id,
                value: ContentControlValue::Text("Nope".to_owned()),
            }]),
            Err(StoreRejection::ContentControlLocked)
        );

        // SdtLocked blocks RemoveContentControl, allows SetContentControlValue.
        store
            .transact([TreeDocOp::SetContentControlProperties {
                sdt_id: plain_id,
                alias: None,
                tag: None,
                lock: Some(ContentControlLock::SdtLocked),
                placeholder: None,
                tab_index: None,
                required: None,
                validation: None,
                kind: None,
            }])
            .expect("switch to SdtLocked");
        store
            .transact([TreeDocOp::SetContentControlValue {
                sdt_id: plain_id,
                value: ContentControlValue::Text("EditableUnderSdtLock".to_owned()),
            }])
            .expect("SetContentControlValue works under SdtLocked");
        assert_eq!(
            store.transact([TreeDocOp::RemoveContentControl {
                sdt_id: plain_id,
                keep_content: false,
            }]),
            Err(StoreRejection::ContentControlLocked)
        );

        // SdtContentLocked blocks BOTH.
        store
            .transact([TreeDocOp::SetContentControlProperties {
                sdt_id: plain_id,
                alias: None,
                tag: None,
                lock: Some(ContentControlLock::SdtContentLocked),
                placeholder: None,
                tab_index: None,
                required: None,
                validation: None,
                kind: None,
            }])
            .expect("switch to SdtContentLocked");
        assert_eq!(
            store.transact([TreeDocOp::SetContentControlValue {
                sdt_id: plain_id,
                value: ContentControlValue::Text("Blocked".to_owned()),
            }]),
            Err(StoreRejection::ContentControlLocked)
        );
        assert_eq!(
            store.transact([TreeDocOp::RemoveContentControl {
                sdt_id: plain_id,
                keep_content: true,
            }]),
            Err(StoreRejection::ContentControlLocked)
        );

        // ContentLocked allows RemoveContentControl; Unlock works too.
        store
            .transact([TreeDocOp::SetContentControlProperties {
                sdt_id: rich_id,
                alias: None,
                tag: None,
                lock: Some(ContentControlLock::ContentLocked),
                placeholder: None,
                tab_index: None,
                required: None,
                validation: None,
                kind: None,
            }])
            .expect("set rich ContentLocked");
        store
            .transact([TreeDocOp::RemoveContentControl {
                sdt_id: rich_id,
                keep_content: true,
            }])
            .expect("RemoveContentControl permitted when only ContentLocked");
        assert!(find_element_in_part(store.package().main_part(), rich_id).is_none());
        assert_d9_parity(store.package());

        // 4) Document protection w:edit="forms" w:enforcement="1":
        let forms_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
        );
        let forms_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}">
                <w:body>
                    <w:p><w:r><w:t>BodyText </w:t></w:r>
                        <w:sdt><w:sdtPr><w:id w:val="101"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>FillMe</w:t></w:r></w:sdtContent></w:sdt>
                        <w:sdt><w:sdtPr><w:id w:val="102"/><w:lock w:val="contentLocked"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>Locked</w:t></w:r></w:sdtContent></w:sdt>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="c"/><w:enabled/><w:checkBox><w:default w:val="0"/><w:checked w:val="0"/></w:checkBox></w:ffData></w:fldChar></w:r><w:r><w:instrText> FORMCHECKBOX </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="d"/><w:enabled/><w:ddList><w:result w:val="0"/><w:listEntry w:val="A"/><w:listEntry w:val="B"/></w:ddList></w:ffData></w:fldChar></w:r><w:r><w:instrText> FORMDROPDOWN </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>A</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="t"/><w:enabled/><w:textInput><w:default w:val="Init"/></w:textInput></w:ffData></w:fldChar></w:r><w:r><w:instrText> FORMTEXT </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Init</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>EndProtected</w:t></w:r></w:p>
                    <w:p><w:r><w:t>OpenSection</w:t></w:r></w:p>
                    <w:sectPr><w:formProt w:val="0"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let mut protected_store =
            TreeDocumentStore::new(pkg_with_settings(&forms_doc, &forms_settings));
        let p_sec1 = protected_store.index().paragraphs()[0];
        let p_sec2 = protected_store.index().paragraphs()[2];
        let unlocked_sdt = protected_store.index().content_controls()[0];
        let locked_sdt = protected_store.index().content_controls()[1];
        let mut fld_begins = Vec::new();
        collect_fld_begins(&protected_store.package().main_part().root, &mut fld_begins);
        assert_eq!(fld_begins.len(), 3);

        // Ordinary edit rejected in protected section.
        assert_eq!(
            protected_store.transact([TreeDocOp::InsertText {
                paragraph_id: p_sec1,
                offset: 0,
                text: "Denied".to_owned(),
            }]),
            Err(StoreRejection::DocumentProtected)
        );
        // Structural SDT change also rejected in protected section.
        assert_eq!(
            protected_store.transact([TreeDocOp::RemoveContentControl {
                sdt_id: unlocked_sdt,
                keep_content: false,
            }]),
            Err(StoreRejection::DocumentProtected)
        );
        // Locked SDT value update returns ContentControlLocked even in forms mode.
        assert_eq!(
            protected_store.transact([TreeDocOp::SetContentControlValue {
                sdt_id: locked_sdt,
                value: ContentControlValue::Text("Nope".to_owned()),
            }]),
            Err(StoreRejection::ContentControlLocked)
        );
        // Legacy forms + unlocked SetContentControlValue succeed!
        protected_store
            .transact([
                TreeDocOp::SetLegacyCheckbox {
                    fld_char_id: fld_begins[0],
                    checked: true,
                },
                TreeDocOp::SetLegacyDropdown {
                    fld_char_id: fld_begins[1],
                    selected_index: 1,
                },
                TreeDocOp::SetTextFormFieldDefault {
                    fld_char_id: fld_begins[2],
                    default_text: "Filled".to_owned(),
                },
                TreeDocOp::SetContentControlValue {
                    sdt_id: unlocked_sdt,
                    value: ContentControlValue::Text("Done".to_owned()),
                },
            ])
            .expect("forms-mode allowed edits succeed");

        // Unprotected section with <w:formProt w:val="0"/> permits normal edits too.
        protected_store
            .transact([TreeDocOp::InsertText {
                paragraph_id: p_sec2,
                offset: 0,
                text: "Allowed ".to_owned(),
            }])
            .expect("section with formProt=0 allows edits");
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(protected_store.package().main_part(), p_sec2).unwrap()
            ),
            "Allowed OpenSection"
        );
        assert_d9_parity(protected_store.package());
    }

    #[test]
    fn sdt_block_mode_unwrapping_block_required_and_schema_ordering() {
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>First</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
        let p0 = store.index().paragraphs()[0];

        // Block SDT insertion (range = None).
        let blk_sdt = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p0,
                range: None,
                kind: ContentControlKind::PlainText,
                alias: Some("BlockAlias".to_owned()),
                tag: Some("BlockTag".to_owned()),
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect("insert block SDT")
            .created_nodes[0];

        store
            .transact([TreeDocOp::SetContentControlValue {
                sdt_id: blk_sdt,
                value: ContentControlValue::Text("BlockContent".to_owned()),
            }])
            .expect("update block SDT");
        assert_d9_parity(store.package());

        // Deleting a block SDT when it holds the only remaining paragraph is rejected with BlockRequired.
        let single_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt><w:sdtPr><w:id w:val="1"/><w:text/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Only</w:t></w:r></w:p></w:sdtContent></w:sdt>
            </w:body></w:document>"#
        );
        let mut single_store = TreeDocumentStore::new(pkg_with_settings(&single_doc, &settings));
        let sole_sdt = single_store.index().content_controls()[0];
        assert_eq!(
            single_store.transact([TreeDocOp::RemoveContentControl {
                sdt_id: sole_sdt,
                keep_content: false,
            }]),
            Err(StoreRejection::BlockRequired)
        );
        // Unwrapping keeps the inner paragraph cleanly.
        single_store
            .transact([TreeDocOp::RemoveContentControl {
                sdt_id: sole_sdt,
                keep_content: true,
            }])
            .expect("unwrap block SDT");
        assert_eq!(single_store.index().paragraphs().len(), 1);
        assert_d9_parity(single_store.package());
    }

    #[test]
    fn inline_sdt_rejects_nested_partial_overlap_and_hyperlinks_while_preserving_clean_nesting() {
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:sdt>
                            <w:sdtPr><w:id w:val="10"/><w:text/></w:sdtPr>
                            <w:sdtContent>
                                <w:r><w:t xml:space="preserve">Hello </w:t></w:r>
                                <w:sdt>
                                    <w:sdtPr><w:id w:val="11"/><w:text/></w:sdtPr>
                                    <w:sdtContent><w:r><w:t>World</w:t></w:r></w:sdtContent>
                                </w:sdt>
                                <w:r><w:t xml:space="preserve"> </w:t></w:r>
                                <w:hyperlink w:anchor="bm"><w:r><w:t>Link</w:t></w:r></w:hyperlink>
                            </w:sdtContent>
                        </w:sdt>
                    </w:p>
                    <w:p>
                        <w:dir w:val="ltr">
                            <w:r><w:t xml:space="preserve">Hello </w:t></w:r>
                            <w:sdt>
                                <w:sdtPr><w:id w:val="12"/><w:text/></w:sdtPr>
                                <w:sdtContent><w:r><w:t>World</w:t></w:r></w:sdtContent>
                            </w:sdt>
                            <w:r><w:t xml:space="preserve"> </w:t></w:r>
                            <w:hyperlink w:anchor="bm"><w:r><w:t>Link</w:t></w:r></w:hyperlink>
                        </w:dir>
                    </w:p>
                    <w:p>
                        <w:r><w:t xml:space="preserve">Pre </w:t></w:r>
                        <w:dir w:val="ltr"><w:r><w:t>Inside</w:t></w:r></w:dir>
                    </w:p>
                </w:body>
            </w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
        let p_outer_sdt = store.index().paragraphs()[0];
        let p_dir = store.index().paragraphs()[1];
        let p_straddle = store.index().paragraphs()[2];
        let before_pkg = store.package().clone();
        let before_rev = store.revision();

        for (anchor_id, range) in [
            (p_outer_sdt, (2, 9)),
            (p_outer_sdt, (8, 12)),
            (p_outer_sdt, (10, 14)),
            (p_outer_sdt, (13, 15)),
            (p_dir, (2, 9)),
            (p_dir, (8, 12)),
            (p_dir, (10, 14)),
            (p_dir, (13, 15)),
            (p_straddle, (0, 7)),
        ] {
            let err = store
                .transact([TreeDocOp::InsertContentControl {
                    anchor_id,
                    range: Some(range),
                    kind: ContentControlKind::PlainText,
                    alias: Some("Bad".to_owned()),
                    tag: None,
                    lock: None,
                    placeholder: None,
                    tab_index: None,
                    required: false,
                    validation: None,
                    insert_after: true,
                }])
                .expect_err("invalid nested/straddling inline SDT range must fail");
            assert!(
                matches!(err, StoreRejection::InvalidOperation(_)),
                "unexpected error for {range:?}: {err:?}"
            );
            assert_eq!(store.package(), &before_pkg);
            assert_eq!(store.revision(), before_rev);
        }

        // Clean disjoint sibling wraps, exact-match inner wraps, and nested wraps inside both
        // outer inline <w:sdt> and <w:dir> must succeed and round-trip cleanly.
        for (anchor_id, range, alias) in [
            (p_outer_sdt, (0, 5), "SdtSibling"),
            (p_outer_sdt, (6, 11), "SdtExactInner"),
            (p_outer_sdt, (7, 10), "SdtDeepInner"),
            (p_dir, (0, 5), "DirSibling"),
            (p_dir, (6, 11), "DirExactInner"),
            (p_dir, (7, 10), "DirDeepInner"),
        ] {
            store
                .transact([TreeDocOp::InsertContentControl {
                    anchor_id,
                    range: Some(range),
                    kind: ContentControlKind::PlainText,
                    alias: Some(alias.to_owned()),
                    tag: None,
                    lock: None,
                    placeholder: None,
                    tab_index: None,
                    required: false,
                    validation: None,
                    insert_after: true,
                }])
                .expect("clean nested/disjoint inline SDT wrap must succeed");
        }

        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), p_outer_sdt).unwrap()
            ),
            "Hello World Link"
        );
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), p_dir).unwrap()
            ),
            "Hello World Link"
        );
        assert_d9_parity(store.package());
    }

    #[test]
    fn content_control_all_seven_kinds_validation_and_table_order_round_trip() {
        use std::time::Instant;

        use rocx_contracts::FormValidationRule;

        use crate::ops::sdt::{list_document_content_controls, validate_form_field_value};
        use crate::package_edit::validate_package_invariants;

        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Body controls</w:t></w:r></w:p>
                <w:tbl>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>CellA</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>CellB</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Media slot</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
        let paras = store.index().paragraphs().to_vec();
        let p_body = paras[0];
        let p_cell_a = paras[1];
        let p_cell_b = paras[2];
        let p_media = paras[3];

        // 1) PlainText (tabIndex 30) in body
        let plain_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p_body,
                range: Some((0, 0)),
                kind: ContentControlKind::PlainText,
                alias: Some("Email".to_owned()),
                tag: Some("email".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: Some("name@example.com".to_owned()),
                tab_index: Some(30),
                required: true,
                validation: Some(FormValidationRule::Email),
            }])
            .expect("insert plain SDT")
            .created_nodes[0];

        // 2) RichText (no tabIndex) in body
        let rich_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p_body,
                range: None,
                kind: ContentControlKind::RichText,
                alias: Some("Notes".to_owned()),
                tag: None,
                lock: None,
                insert_after: true,
                placeholder: Some("Enter notes".to_owned()),
                tab_index: None,
                required: false,
                validation: None,
            }])
            .expect("insert block rich SDT")
            .created_nodes[0];

        // 3) Checkbox (tabIndex 10) inside table cell A
        let chk_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p_cell_a,
                range: Some((0, 0)),
                kind: ContentControlKind::Checkbox { checked: false },
                alias: Some("Agree".to_owned()),
                tag: Some("agree".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: None,
                tab_index: Some(10),
                required: true,
                validation: None,
            }])
            .expect("insert table checkbox")
            .created_nodes[0];

        // 4) Dropdown + 5) ComboBox (tabIndex 5, 20) inside table cell B
        let dd_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p_cell_b,
                range: Some((0, 0)),
                kind: ContentControlKind::Dropdown {
                    items: vec![ContentControlListItem {
                        display_text: "Gold".to_owned(),
                        value: "gold".to_owned(),
                    }],
                    combo_box: false,
                },
                alias: Some("Tier".to_owned()),
                tag: Some("tier".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: None,
                tab_index: Some(5),
                required: false,
                validation: None,
            }])
            .expect("insert table dropdown")
            .created_nodes[0];

        let combo_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p_cell_b,
                range: None,
                kind: ContentControlKind::Dropdown {
                    items: vec![ContentControlListItem {
                        display_text: "US".to_owned(),
                        value: "US".to_owned(),
                    }],
                    combo_box: true,
                },
                alias: Some("Region".to_owned()),
                tag: Some("region".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: Some("Pick or type".to_owned()),
                tab_index: Some(20),
                required: false,
                validation: None,
            }])
            .expect("insert table comboBox")
            .created_nodes[0];

        // 6) Date (tabIndex 15) + 7) Picture (tabIndex 25)
        let date_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p_media,
                range: Some((0, 0)),
                kind: ContentControlKind::Date {
                    format: Some("yyyy-MM-dd".to_owned()),
                    locale: Some("en-US".to_owned()),
                },
                alias: Some("StartDate".to_owned()),
                tag: Some("startDate".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: Some("yyyy-MM-dd".to_owned()),
                tab_index: Some(15),
                required: false,
                validation: None,
            }])
            .expect("insert date SDT")
            .created_nodes[0];

        let pic_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p_media,
                range: None,
                kind: ContentControlKind::Picture,
                alias: Some("Photo".to_owned()),
                tag: Some("photo".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: Some("Insert image".to_owned()),
                tab_index: Some(25),
                required: false,
                validation: None,
            }])
            .expect("insert picture SDT")
            .created_nodes[0];

        // Update Picture SDT with valid 1x1 PNG.
        let png: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        store
            .transact([TreeDocOp::SetContentControlValue {
                sdt_id: pic_id,
                value: ContentControlValue::Picture {
                    image_bytes: png,
                    content_type: "image/png".to_owned(),
                    alt_text: Some("Avatar".to_owned()),
                },
            }])
            .expect("set picture SDT value");

        // Verify ordering by explicit tabIndex (5, 10, 15, 20, 25, 30), then None (rich_id).
        let controls = list_document_content_controls(store.package());
        let ordered_ids: Vec<_> = controls.iter().map(|c| c.sdt_id).collect();
        assert_eq!(
            ordered_ids,
            vec![dd_id, chk_id, date_id, combo_id, pic_id, plain_id, rich_id]
        );
        assert!(
            controls
                .iter()
                .find(|c| c.sdt_id == chk_id)
                .unwrap()
                .in_table_cell
        );
        assert!(
            controls
                .iter()
                .find(|c| c.sdt_id == dd_id)
                .unwrap()
                .in_table_cell
        );
        assert!(
            controls
                .iter()
                .find(|c| c.sdt_id == combo_id)
                .unwrap()
                .in_table_cell
        );

        // Linear-time validator checks & ReDoS guard.
        assert!(validate_form_field_value(&FormValidationRule::Email, true, "a@b.com").is_ok());
        assert!(validate_form_field_value(&FormValidationRule::Email, true, "bad").is_err());
        assert!(
            validate_form_field_value(&FormValidationRule::Phone, true, "+1 (555) 123-4567")
                .is_ok()
        );
        assert!(validate_form_field_value(&FormValidationRule::Phone, true, "abc").is_err());
        assert!(
            validate_form_field_value(&FormValidationRule::ZipCode, true, "12345-6789").is_ok()
        );
        assert!(validate_form_field_value(&FormValidationRule::ZipCode, true, "xx").is_err());
        assert!(
            validate_form_field_value(
                &FormValidationRule::NumberRange {
                    min: Some(1.0),
                    max: Some(10.0)
                },
                true,
                "5.5"
            )
            .is_ok()
        );
        assert!(
            validate_form_field_value(
                &FormValidationRule::NumberRange {
                    min: Some(1.0),
                    max: Some(10.0)
                },
                true,
                "12"
            )
            .is_err()
        );

        let redos_rule = FormValidationRule::Regex {
            pattern: "^(a+)+$".to_owned(),
            message: Some("Bad format".to_owned()),
        };
        let evil = format!("{}!", "a".repeat(2040));
        let start = Instant::now();
        assert!(validate_form_field_value(&redos_rule, true, &evil).is_err());
        assert!(start.elapsed().as_millis() < 200);

        // Locked SDTs reject edits; signature SDTs rejected.
        store
            .transact([TreeDocOp::SetContentControlProperties {
                sdt_id: plain_id,
                alias: None,
                tag: None,
                lock: Some(ContentControlLock::ContentLocked),
                placeholder: None,
                tab_index: None,
                required: None,
                validation: None,
                kind: None,
            }])
            .expect("lock plain SDT");
        assert_eq!(
            store.transact([TreeDocOp::SetContentControlValue {
                sdt_id: plain_id,
                value: ContentControlValue::Text("x@y.com".to_owned()),
            }]),
            Err(StoreRejection::ContentControlLocked)
        );

        let sig_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:docPartObj><w:docPartGallery w:val="Signature Line"/></w:docPartObj></w:sdtPr>
                    <w:sdtContent><w:p><w:r><w:t>Sign</w:t></w:r></w:p></w:sdtContent>
                </w:sdt>
            </w:body></w:document>"#
        );
        let mut sig_store = TreeDocumentStore::new(pkg_with_settings(&sig_doc, &settings));
        let sig_sdt = sig_store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;
        assert!(matches!(
            sig_store.transact([TreeDocOp::SetContentControlValue {
                sdt_id: sig_sdt,
                value: ContentControlValue::Text("Forged".to_owned()),
            }]),
            Err(StoreRejection::InvalidOperation(_))
        ));

        validate_package_invariants(store.package()).expect("invariants pass");
        assert_d9_parity(store.package());
    }

    #[test]
    fn content_control_edge_cases_placeholder_picture_gc_validation_and_signatures() {
        use rocx_contracts::FormValidationRule;

        use crate::ops::sdt::{
            extract_sdt_display_text, list_document_content_controls, parse_sdt_form_props,
        };
        use crate::package_edit::validate_package_invariants;

        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t></w:t></w:r></w:p>
                <w:p><w:r><w:t>Filled</w:t></w:r></w:p>
                <w:p><w:r><w:t></w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
        let p_empty = store.index().paragraphs()[0];
        let p_filled = store.index().paragraphs()[1];
        let p_pic = store.index().paragraphs()[2];

        let empty_sdt = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p_empty,
                range: Some((0, 0)),
                kind: ContentControlKind::PlainText,
                alias: Some("EmptyField".to_owned()),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect("insert empty sdt")
            .created_nodes[0];

        // Setting placeholder on empty control activates showingPlcHdr & populates display.
        store
            .transact([TreeDocOp::SetContentControlProperties {
                sdt_id: empty_sdt,
                alias: None,
                tag: None,
                lock: None,
                placeholder: Some(Some("Type here".to_owned())),
                tab_index: Some(Some(5)),
                required: Some(true),
                validation: Some(Some(FormValidationRule::Email)),
                kind: None,
            }])
            .expect("set placeholder on empty sdt");
        let list = list_document_content_controls(store.package());
        assert_eq!(list.len(), 1);
        assert!(list[0].showing_placeholder);
        assert_eq!(list[0].placeholder.as_deref(), Some("Type here"));
        assert_eq!(list[0].current_value, "");
        assert!(list[0].validation_error.is_some());

        // Clearing placeholder clears showingPlcHdr and stale placeholder text.
        store
            .transact([TreeDocOp::SetContentControlProperties {
                sdt_id: empty_sdt,
                alias: None,
                tag: None,
                lock: None,
                placeholder: Some(None),
                tab_index: None,
                required: None,
                validation: None,
                kind: None,
            }])
            .expect("clear placeholder");
        let cleared_el = find_element_in_part(store.package().main_part(), empty_sdt).unwrap();
        assert!(!parse_sdt_form_props(cleared_el).showing_placeholder);
        assert!(extract_sdt_display_text(cleared_el).is_empty());

        // Setting placeholder on already-populated control keeps user content untouched.
        let filled_sdt = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p_filled,
                range: Some((0, 6)),
                kind: ContentControlKind::PlainText,
                alias: Some("Filled".to_owned()),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect("insert filled sdt")
            .created_nodes[0];
        store
            .transact([TreeDocOp::SetContentControlProperties {
                sdt_id: filled_sdt,
                alias: None,
                tag: None,
                lock: None,
                placeholder: Some(Some("Unused hint".to_owned())),
                tab_index: None,
                required: None,
                validation: None,
                kind: None,
            }])
            .expect("set placeholder on filled");
        let filled_el = find_element_in_part(store.package().main_part(), filled_sdt).unwrap();
        assert!(!parse_sdt_form_props(filled_el).showing_placeholder);
        assert_eq!(extract_sdt_display_text(filled_el), "Filled");

        // Picture SDT: set valid 1x1 PNG then remove control -> orphaned media GC'd.
        let pic_sdt = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: p_pic,
                range: Some((0, 0)),
                kind: ContentControlKind::Picture,
                alias: Some("Avatar".to_owned()),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect("insert pic sdt")
            .created_nodes[0];
        let png: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        store
            .transact([TreeDocOp::SetContentControlValue {
                sdt_id: pic_sdt,
                value: ContentControlValue::Picture {
                    image_bytes: png,
                    content_type: "image/png".to_owned(),
                    alt_text: Some("Avatar".to_owned()),
                },
            }])
            .expect("set pic");
        assert!(
            store
                .package()
                .raw_parts()
                .keys()
                .any(|id| id.as_str().starts_with("word/media/"))
        );
        store
            .transact([TreeDocOp::RemoveContentControl {
                sdt_id: pic_sdt,
                keep_content: false,
            }])
            .expect("remove pic sdt");
        assert!(
            !store
                .package()
                .raw_parts()
                .keys()
                .any(|id| id.as_str().starts_with("word/media/"))
        );
        validate_package_invariants(store.package()).expect("final invariants pass");
    }

    #[test]
    fn content_control_validation_rules_and_signature_rejection() {
        use rocx_contracts::FormValidationRule;

        use crate::ops::sdt::{
            list_document_content_controls, reject_if_signature_control_kind,
            validate_form_field_value,
        };

        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t></w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
        let p_empty = store.index().paragraphs()[0];

        // FormValidationRule edge cases & ReDoS/bounds enforcement.
        assert!(
            validate_form_field_value(&FormValidationRule::Phone, true, "+1 (555) 123-4567")
                .is_ok()
        );
        assert!(validate_form_field_value(&FormValidationRule::Phone, true, "abc").is_err());
        assert!(
            validate_form_field_value(&FormValidationRule::ZipCode, true, "10001-1234").is_ok()
        );
        assert!(validate_form_field_value(&FormValidationRule::ZipCode, true, "BAD").is_err());
        assert!(
            validate_form_field_value(
                &FormValidationRule::NumberRange {
                    min: Some(-5.5),
                    max: Some(10.0)
                },
                true,
                "-5.5"
            )
            .is_ok()
        );
        assert!(
            validate_form_field_value(
                &FormValidationRule::NumberRange {
                    min: Some(0.0),
                    max: Some(10.0)
                },
                true,
                "NaN"
            )
            .is_err()
        );
        assert!(
            validate_form_field_value(&FormValidationRule::Email, true, &"a".repeat(2049)).is_err()
        );
        let bad_pat_rule = FormValidationRule::Regex {
            pattern: "a".repeat(257),
            message: None,
        };
        assert!(matches!(
            store.transact([TreeDocOp::InsertContentControl {
                anchor_id: p_empty,
                range: None,
                kind: ContentControlKind::PlainText,
                alias: None,
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: Some(bad_pat_rule),
                insert_after: true,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // Signature control rejection across ops & listing.
        assert!(matches!(
            reject_if_signature_control_kind("signatureLine"),
            Err(StoreRejection::InvalidOperation(_))
        ));
        let sig_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:docPartObj><w:docPartGallery w:val="Signature Line"/></w:docPartObj></w:sdtPr>
                    <w:sdtContent><w:p><w:r><w:t>Sign</w:t></w:r></w:p></w:sdtContent>
                </w:sdt>
            </w:body></w:document>"#
        );
        let mut sig_store = TreeDocumentStore::new(pkg_with_settings(&sig_doc, &settings));
        assert!(list_document_content_controls(sig_store.package()).is_empty());
        let sig_sdt = sig_store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;
        assert!(matches!(
            sig_store.transact([TreeDocOp::SetContentControlProperties {
                sdt_id: sig_sdt,
                alias: Some(Some("X".to_owned())),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: None,
                validation: None,
                kind: None,
            }]),
            Err(StoreRejection::InvalidOperation(_))
        ));
        assert!(matches!(
            sig_store.transact([TreeDocOp::RemoveContentControl {
                sdt_id: sig_sdt,
                keep_content: false,
            }]),
            Err(StoreRejection::InvalidOperation(_))
        ));
    }

    #[test]
    fn picture_sdt_alt_text_updates_under_forms_protection_and_rejects_empty_placeholder() {
        use crate::ops::sdt::list_document_content_controls;
        use crate::package_edit::validate_package_invariants;

        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:picture/></w:sdtPr>
                    <w:sdtContent><w:p><w:r><w:t>Pick image</w:t></w:r></w:p></w:sdtContent>
                </w:sdt>
                <w:sectPr/>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
        let sdt_id = store.index().content_controls()[0];

        // Empty Picture SDT without a drawing rejects PictureAltText cleanly.
        assert!(matches!(
            store.transact([TreeDocOp::SetContentControlValue {
                sdt_id,
                value: ContentControlValue::PictureAltText(Some("NoImage".to_owned())),
            }]),
            Err(StoreRejection::InvalidOperation(_))
        ));

        let png: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        store
            .transact([TreeDocOp::SetContentControlValue {
                sdt_id,
                value: ContentControlValue::Picture {
                    image_bytes: png,
                    content_type: "image/png".to_owned(),
                    alt_text: Some("Original".to_owned()),
                },
            }])
            .expect("populate picture under forms protection");
        assert_eq!(
            list_document_content_controls(store.package())[0]
                .picture_alt
                .as_deref(),
            Some("Original")
        );

        store
            .transact([TreeDocOp::SetContentControlValue {
                sdt_id,
                value: ContentControlValue::PictureAltText(Some("Updated".to_owned())),
            }])
            .expect("update picture alt text under forms protection");
        assert_eq!(
            list_document_content_controls(store.package())[0]
                .picture_alt
                .as_deref(),
            Some("Updated")
        );

        store
            .transact([TreeDocOp::SetContentControlValue {
                sdt_id,
                value: ContentControlValue::PictureAltText(None),
            }])
            .expect("clear picture alt text");
        assert_eq!(
            list_document_content_controls(store.package())[0].picture_alt,
            None
        );
        validate_package_invariants(store.package()).expect("valid invariants");
    }

    #[test]
    fn signature_line_sdt_authorization_fails_closed_in_community_and_delegates_to_provider() {
        use rocx_contracts::{
            CommunitySignatureProvider, EngineError, OoxmlSignatureProvider, OoxmlSignatureSummary,
            OoxmlSigningRequest, SecretCredential,
        };

        use super::{
            apply_sdt_op_with_signature_provider, authorize_signature_control_kind,
            authorize_signature_sdt_provider,
        };
        use crate::tree::{NodeIdAllocator, PartIndex};

        struct MockSignatureProvider {
            allow_sdt: bool,
        }
        impl OoxmlSignatureProvider for MockSignatureProvider {
            fn inspect_signatures(
                &self,
                _package_bytes: &[u8],
                _limits: &ResourceLimits,
            ) -> Result<OoxmlSignatureSummary, EngineError> {
                Ok(OoxmlSignatureSummary::default())
            }

            fn verify_signatures(
                &self,
                _package_bytes: &[u8],
                _limits: &ResourceLimits,
            ) -> Result<OoxmlSignatureSummary, EngineError> {
                Ok(OoxmlSignatureSummary::default())
            }

            fn sign_package(
                &self,
                package_bytes: &[u8],
                _request: &OoxmlSigningRequest,
                _credential: Option<&SecretCredential>,
                _limits: &ResourceLimits,
            ) -> Result<Vec<u8>, EngineError> {
                Ok(package_bytes.to_vec())
            }

            fn authorize_signature_line_sdt(&self) -> Result<(), EngineError> {
                if self.allow_sdt {
                    Ok(())
                } else {
                    Err(EngineError::DigitalSignatureUnsupported)
                }
            }
        }

        // Fail closed when None or CommunitySignatureProvider.
        for provider in [
            None,
            Some(&CommunitySignatureProvider as &dyn OoxmlSignatureProvider),
        ] {
            let err = authorize_signature_control_kind("signatureLine", provider)
                .expect_err("community must reject signatureLine");
            assert_eq!(
                err,
                StoreRejection::InvalidOperation(
                    "digital signature content controls are not supported".to_owned()
                )
            );
            assert!(authorize_signature_control_kind("plainText", provider).is_ok());
            assert!(authorize_signature_sdt_provider(provider).is_err());
        }

        let mock_allow = MockSignatureProvider { allow_sdt: true };
        assert!(authorize_signature_control_kind("signatureLine", Some(&mock_allow)).is_ok());

        let sig_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Signature Line"/></w:docPartObj></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Sign here</w:t></w:r></w:p></w:sdtContent></w:sdt></w:body></w:document>"#
        );
        let mut pkg = pkg_with_settings(&sig_doc, &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#));
        let main_id = pkg.main_part_id().clone();
        let sdt_id = list_document_content_controls(&pkg)
            .into_iter()
            .next()
            .map(|c| c.sdt_id);
        assert!(sdt_id.is_none());

        let raw_sdt_id = pkg
            .main_part()
            .root
            .children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        let mut index = PartIndex::build(pkg.main_part());
        let mut alloc = NodeIdAllocator::from_part(pkg.main_part());
        let remove_op = TreeDocOp::RemoveContentControl {
            sdt_id: raw_sdt_id,
            keep_content: true,
        };

        let comm_err = apply_sdt_op_with_signature_provider(
            &mut pkg,
            &mut index,
            &main_id,
            &remove_op,
            &mut alloc,
            Some(&CommunitySignatureProvider),
        )
        .expect_err("community must reject signature SDT removal");
        assert_eq!(
            comm_err,
            StoreRejection::InvalidOperation(
                "digital signature content controls are not supported".to_owned()
            )
        );

        apply_sdt_op_with_signature_provider(
            &mut pkg,
            &mut index,
            &main_id,
            &remove_op,
            &mut alloc,
            Some(&mock_allow),
        )
        .expect("mock pro signature provider authorizes signature SDT removal");
    }

    fn pkg_with_custom_xml(doc_xml: &str, custom_xml: &str, store_item_id: &str) -> OoxmlPackage {
        use crate::namespaces::{DS_NS, W15_NS};
        use crate::opc::{
            CONTENT_TYPE_CUSTOM_XML_PROPS, CONTENT_TYPE_XML, REL_TYPE_CUSTOM_XML,
            REL_TYPE_CUSTOM_XML_PROPS,
        };
        let _ = W15_NS;
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/customXml/item1.xml" ContentType="{CONTENT_TYPE_XML}"/><Override PartName="/customXml/itemProps1.xml" ContentType="{CONTENT_TYPE_CUSTOM_XML_PROPS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_CUSTOM_XML}" Target="../customXml/item1.xml"/></Relationships>"#
        );
        let item_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_CUSTOM_XML_PROPS}" Target="itemProps1.xml"/></Relationships>"#
        );
        let props_xml = format!(
            r#"<ds:datastoreItem xmlns:ds="{DS_NS}" ds:itemID="{store_item_id}"><ds:schemaRefs/></ds:datastoreItem>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let entries: Vec<(String, &[u8])> = vec![
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("customXml/item1.xml".to_owned(), custom_xml.as_bytes()),
            ("customXml/_rels/item1.xml.rels".to_owned(), item_rels.as_bytes()),
            ("customXml/itemProps1.xml".to_owned(), props_xml.as_bytes()),
        ];
        let zip = write_zip_deterministic(&entries).expect("build customXml zip");
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("parse customXml package")
            .0
    }

    #[test]
    fn data_bound_sdt_two_way_sync_updates_custom_xml_siblings_and_undo_redo() {
        use rocx_contracts::PartId;

        use crate::ops::sdt::{sync_sdts_from_custom_xml, update_custom_xml_node_and_sync};
        use crate::tree::OoxmlNode;

        let store_id = "{11111111-2222-3333-4444-555555555555}";
        let prefix = r#"xmlns:ns='urn:test'"#;
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="Customer A"/>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/ns:order/ns:customer" w:prefixMappings="{prefix}"/>
                            <w:text/>
                        </w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Stale</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="Customer B"/>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/ns:order/ns:customer" w:prefixMappings="{prefix}"/>
                            <w:text/>
                        </w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Old</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="Locked Customer"/>
                            <w:lock w:val="contentLocked"/>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/ns:order/ns:customer" w:prefixMappings="{prefix}"/>
                            <w:text/>
                        </w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
        );
        let custom = r#"<ns:order xmlns:ns="urn:test"><ns:customer>Alice</ns:customer></ns:order>"#;
        let mut pkg = pkg_with_custom_xml(&doc, custom, store_id);

        // Initial CustomXML -> SDT pull sync refreshes both unlocked and locked display values.
        sync_sdts_from_custom_xml(&mut pkg).expect("initial sync");
        let controls = list_document_content_controls(&pkg);
        assert_eq!(controls.len(), 3);
        assert_eq!(controls[0].current_value, "Alice");
        assert_eq!(controls[1].current_value, "Alice");
        let sdt1 = controls[0].sdt_id;
        let sdt3_locked = controls[2].sdt_id;

        let mut store = TreeDocumentStore::new(pkg);

        // Editing content-locked bound SDT must still be rejected.
        let locked_err = store
            .transact([TreeDocOp::SetContentControlValue {
                sdt_id: sdt3_locked,
                value: ContentControlValue::Text("Forbidden".to_owned()),
            }])
            .expect_err("contentLocked bound SDT must remain locked");
        assert!(matches!(locked_err, StoreRejection::ContentControlLocked));

        // Setting SDT 1 writes back to CustomXML and refreshes sibling SDT 2.
        store
            .transact([TreeDocOp::SetContentControlValue {
                sdt_id: sdt1,
                value: ContentControlValue::Text("Bob".to_owned()),
            }])
            .expect("set bound sdt1");
        let controls = list_document_content_controls(store.package());
        assert_eq!(controls[0].current_value, "Bob");
        assert_eq!(controls[1].current_value, "Bob");
        let custom_part_id = PartId::new("customXml/item1.xml").unwrap();
        let custom_part = store
            .package()
            .part(&custom_part_id)
            .expect("customXml part");
        let custom_xml_str = String::from_utf8(crate::serialize_ooxml_part(custom_part).unwrap()).unwrap();
        assert!(custom_xml_str.contains(">Bob<"));

        // Undo reverts both SDTs and CustomXML to Alice; redo restores Bob.
        store.undo().expect("undo bound edit");
        let controls = list_document_content_controls(store.package());
        assert_eq!(controls[0].current_value, "Alice");
        assert_eq!(controls[1].current_value, "Alice");
        let custom_part = store
            .package()
            .part(&custom_part_id)
            .unwrap();
        assert!(
            String::from_utf8(crate::serialize_ooxml_part(custom_part).unwrap())
                .unwrap()
                .contains(">Alice<")
        );
        store.redo().expect("redo bound edit");
        assert_eq!(list_document_content_controls(store.package())[1].current_value, "Bob");

        // Direct text insertion inside SDT 1 paragraph triggers two-way sync too.
        let sdt1_elem = find_element_in_part(store.package().main_part(), sdt1).unwrap();
        let sdt1_para = sdt1_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::ContentControlContent)
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Paragraph)
            .unwrap()
            .id;
        store
            .transact([TreeDocOp::InsertText {
                paragraph_id: sdt1_para,
                offset: 3,
                text: "!".to_owned(),
            }])
            .expect("insert text inside bound sdt");
        let controls = list_document_content_controls(store.package());
        assert_eq!(controls[0].current_value, "Bob!");
        assert_eq!(controls[1].current_value, "Bob!");

        // Programmatic CustomXML mutation syncs back to all bound SDTs.
        let mut raw_pkg = store.snapshot();
        update_custom_xml_node_and_sync(
            &mut raw_pkg,
            Some(store_id),
            "/ns:order/ns:customer",
            Some(prefix),
            "Carol",
        )
        .expect("update custom xml node and sync");
        let controls = list_document_content_controls(&raw_pkg);
        assert_eq!(controls[0].current_value, "Carol");
        assert_eq!(controls[1].current_value, "Carol");
    }

    #[test]
    fn repeating_section_insert_duplicate_remove_reorder_and_gallery_sdts_round_trip() {
        use crate::namespaces::W15_NS;

        let store_id = "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}";
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w15="{W15_NS}">
                <w:body>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="Line Items"/>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/invoice/items/item"/>
                            <w15:repeatingSection>
                                <w15:sectionTitle w15:val="Item"/>
                            </w15:repeatingSection>
                        </w:sdtPr>
                        <w:sdtContent>
                            <w:sdt>
                                <w:sdtPr><w15:repeatingSectionItem/></w:sdtPr>
                                <w:sdtContent>
                                    <w:p><w:r><w:t>Item 1</w:t></w:r></w:p>
                                </w:sdtContent>
                            </w:sdt>
                        </w:sdtContent>
                    </w:sdt>
                    <w:p><w:r><w:t>Tail</w:t></w:r></w:p>
                </w:body>
            </w:document>"#
        );
        let custom = r#"<invoice><items><item>First</item></items></invoice>"#;
        let pkg = pkg_with_custom_xml(&doc, custom, store_id);
        let mut store = TreeDocumentStore::new(pkg);

        let controls = list_document_content_controls(store.package());
        let section_id = controls
            .iter()
            .find(|c| matches!(c.kind, ContentControlKind::RepeatingSection { .. }))
            .expect("repeatingSection")
            .sdt_id;
        let first_item_id = controls
            .iter()
            .find(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
            .expect("repeatingSectionItem")
            .sdt_id;

        // Insert a second repeating section item (clones template + customXml item).
        store
            .transact([TreeDocOp::InsertRepeatingSectionItem {
                repeating_section_id: section_id,
                index: None,
            }])
            .expect("insert repeating section item");
        let items_after_insert: Vec<_> = list_document_content_controls(store.package())
            .into_iter()
            .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
            .collect();
        assert_eq!(items_after_insert.len(), 2);

        // Duplicate item 0 before itself -> 3 items total.
        store
            .transact([TreeDocOp::DuplicateRepeatingSectionItem {
                item_sdt_id: first_item_id,
                insert_after: false,
            }])
            .expect("duplicate repeating section item");
        let items_after_dup: Vec<_> = list_document_content_controls(store.package())
            .into_iter()
            .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
            .collect();
        assert_eq!(items_after_dup.len(), 3);

        // Reorder item 0 to index 2.
        store
            .transact([TreeDocOp::ReorderRepeatingSectionItem {
                item_sdt_id: items_after_dup[0].sdt_id,
                target_index: 2,
            }])
            .expect("reorder item");
        let items_after_reorder: Vec<_> = list_document_content_controls(store.package())
            .into_iter()
            .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
            .collect();
        assert_eq!(items_after_reorder.len(), 3);

        // Remove middle item -> 2 items remain.
        store
            .transact([TreeDocOp::RemoveRepeatingSectionItem {
                item_sdt_id: items_after_reorder[1].sdt_id,
            }])
            .expect("remove item");
        let items_after_remove: Vec<_> = list_document_content_controls(store.package())
            .into_iter()
            .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
            .collect();
        assert_eq!(items_after_remove.len(), 2);

        // Undo remove -> 3 items restored cleanly.
        store.undo().expect("undo remove");
        let items_after_undo: Vec<_> = list_document_content_controls(store.package())
            .into_iter()
            .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
            .collect();
        assert_eq!(items_after_undo.len(), 3);

        // Insert all gallery / structure SDT kinds on the tail paragraph and verify classification.
        let tail_para = crate::ops::section::find_body(store.package().main_part())
            .unwrap()
            .children
            .iter()
            .filter_map(crate::tree::OoxmlNode::as_element)
            .rfind(|e| e.kind == NodeKind::Paragraph)
            .unwrap()
            .id;
        for kind in [
            ContentControlKind::Group,
            ContentControlKind::Equation,
            ContentControlKind::Citation,
            ContentControlKind::Bibliography,
            ContentControlKind::DocPartObj {
                gallery: Some("Headers".to_owned()),
                category: Some("Built-In".to_owned()),
                unique: true,
            },
            ContentControlKind::DocPartList {
                gallery: Some("Cover Pages".to_owned()),
                category: None,
                unique: false,
            },
        ] {
            store
                .transact([TreeDocOp::InsertContentControl {
                    anchor_id: tail_para,
                    range: None,
                    kind,
                    alias: None,
                    tag: None,
                    lock: None,
                    placeholder: None,
                    tab_index: None,
                    required: false,
                    validation: None,
                    insert_after: true,
                }])
                .expect("insert gallery SDT");
        }
        let all_kinds: Vec<_> = list_document_content_controls(store.package())
            .into_iter()
            .map(|c| c.kind)
            .collect();
        // Form-eligible gallery SDTs appear in list_document_content_controls;
        // non-form gallery SDTs (Group, Equation, Citation, Bibliography) are filtered out of form enumeration
        // while still preserved cleanly in canonical XML + layout.
        assert!(all_kinds.iter().any(|k| matches!(k, ContentControlKind::DocPartObj { .. })));
        assert!(all_kinds.iter().any(|k| matches!(k, ContentControlKind::DocPartList { .. })));
        let doc_xml =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(doc_xml.contains("<w:group/>") || doc_xml.contains("<w:group "));
        assert!(doc_xml.contains("<w:equation/>") || doc_xml.contains("<w:equation "));
        assert!(doc_xml.contains("<w:citation/>") || doc_xml.contains("<w:citation "));
        assert!(doc_xml.contains("<w:bibliography/>") || doc_xml.contains("<w:bibliography "));
        assert!(doc_xml.contains("<w:docPartObj>"));
        assert!(doc_xml.contains("<w:docPartList>"));

        // Re-serialize and validate D9 parity.
        let zip = store
            .package()
            .to_bytes()
            .expect("serialize repeating + gallery package");
        let (reopened, _) =
            OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("reopen");
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(reopened.main_part())
        );
    }

    #[test]
    fn unbound_child_sdt_and_paragraph_inside_bound_repeating_section_stay_editable() {
        use rocx_contracts::PartId;

        use crate::namespaces::W15_NS;
        use crate::tree::OoxmlNode;

        let store_id = "{99999999-1111-2222-3333-444444444444}";
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w15="{W15_NS}">
                <w:body>
                    <w:sdt>
                        <w:sdtPr>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/invoice/items/item"/>
                            <w15:repeatingSection><w15:sectionTitle w15:val="Row"/></w15:repeatingSection>
                        </w:sdtPr>
                        <w:sdtContent>
                            <w:sdt>
                                <w:sdtPr><w15:repeatingSectionItem/></w:sdtPr>
                                <w:sdtContent>
                                    <w:p>
                                        <w:r><w:t>Prefix </w:t></w:r>
                                        <w:sdt>
                                            <w:sdtPr><w:alias w:val="ChildLabel"/><w:text/></w:sdtPr>
                                            <w:sdtContent><w:r><w:t>Unbound</w:t></w:r></w:sdtContent>
                                        </w:sdt>
                                    </w:p>
                                </w:sdtContent>
                            </w:sdt>
                        </w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
        );
        let custom = r#"<invoice><items><item><name>KeepMe</name></item></items></invoice>"#;
        let pkg = pkg_with_custom_xml(&doc, custom, store_id);
        let mut store = TreeDocumentStore::new(pkg);

        let controls = list_document_content_controls(store.package());
        let section_id = controls
            .iter()
            .find(|c| matches!(c.kind, ContentControlKind::RepeatingSection { .. }))
            .unwrap()
            .sdt_id;
        let child_sdt_id = controls
            .iter()
            .find(|c| c.alias.as_deref() == Some("ChildLabel"))
            .unwrap()
            .sdt_id;

        // Unbound child SDT inside data-bound repeatingSection stays editable and leaves parent XML intact.
        store
            .transact([TreeDocOp::SetContentControlValue {
                sdt_id: child_sdt_id,
                value: ContentControlValue::Text("EditedChild".to_owned()),
            }])
            .expect("edit unbound child SDT inside data-bound repeatingSection");

        // Paragraph text insert inside data-bound repeatingSectionItem must not overwrite <item>.
        let child_para = find_element_in_part(store.package().main_part(), controls[1].sdt_id)
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::ContentControlContent)
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Paragraph)
            .unwrap()
            .id;
        store
            .transact([TreeDocOp::InsertText {
                paragraph_id: child_para,
                offset: 0,
                text: "Lead: ".to_owned(),
            }])
            .expect("insert text inside repeatingSectionItem paragraph");

        let custom_part = store
            .package()
            .part(&PartId::new("customXml/item1.xml").unwrap())
            .unwrap();
        let custom_xml = String::from_utf8(crate::serialize_ooxml_part(custom_part).unwrap()).unwrap();
        assert!(custom_xml.contains("<name>KeepMe</name>"));

        // Two consecutive repeatingSection mutations keep PartIndex valid for subsequent edits.
        store
            .transact([
                TreeDocOp::InsertRepeatingSectionItem {
                    repeating_section_id: section_id,
                    index: None,
                },
                TreeDocOp::InsertRepeatingSectionItem {
                    repeating_section_id: section_id,
                    index: None,
                },
            ])
            .expect("consecutive repeating section inserts in one batch rebuild PartIndex");
        let after_items: Vec<_> = list_document_content_controls(store.package())
            .into_iter()
            .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
            .collect();
        assert_eq!(after_items.len(), 3);
        store
            .transact([TreeDocOp::DuplicateRepeatingSectionItem {
                item_sdt_id: after_items[1].sdt_id,
                insert_after: true,
            }])
            .expect("duplicate newly indexed repeating item");

        // Inline insertion of RepeatingSection / RepeatingSectionItem must be rejected.
        for bad_kind in [
            ContentControlKind::RepeatingSection {
                section_title: None,
                allow_insert_delete: true,
            },
            ContentControlKind::RepeatingSectionItem,
        ] {
            let err = store
                .transact([TreeDocOp::InsertContentControl {
                    anchor_id: child_para,
                    range: Some((0, 0)),
                    kind: bad_kind,
                    alias: None,
                    tag: None,
                    lock: None,
                    placeholder: None,
                    tab_index: None,
                    required: false,
                    validation: None,
                    insert_after: true,
                }])
                .expect_err("inline repeatingSection must reject");
            assert!(matches!(err, StoreRejection::InvalidOperation(_)));
        }
    }
}
