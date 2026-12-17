//! Hyperlink and bookmark insertion, target update, unwrapping, and deletion operations.

use std::collections::HashSet;
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId, sanitize_hyperlink_url};

use crate::errors::StoreRejection;
use crate::namespaces::XmlNamespace;
use crate::opc::{REL_TYPE_HYPERLINK, TargetMode};
use crate::opc_names::rels_part_for;
use crate::ops::text::{
    elem_utf16_len, is_skipped_inline, is_transparent_inline_wrapper, require_paragraph_editable,
    sdt_content_index, split_paragraph_runs_at, update_field_depth_for_run,
};
use crate::ops::{
    AppliedOpSummary, ImpactClass, TreeDocOp, WmlBuilder, ancestor_sdt_lock,
    commit_part_to_package, find_element_indexed, has_revision_ancestor, is_ppr,
    remove_nodes_by_id, replace_element_in_part, subtree_has_revision_markup,
    validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{add_relationship, remove_relationship};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    PartIndex,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::parse_i32_bytes;

const MAX_INLINE_DEPTH: usize = 32;

pub(crate) struct RelsAttrBuilder {
    prefix: Arc<str>,
    needs_binding: bool,
}

impl RelsAttrBuilder {
    pub(crate) fn for_part(part: &OoxmlPart) -> Self {
        let bindings = part.root.namespace_bindings();
        if bindings
            .iter()
            .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels)
        {
            return Self {
                prefix: Arc::from("r"),
                needs_binding: false,
            };
        }
        if let Some(bound) = bindings
            .iter()
            .find(|b| !b.prefix.is_empty() && b.namespace == XmlNamespace::Rels)
        {
            return Self {
                prefix: Arc::from(bound.prefix.as_str()),
                needs_binding: false,
            };
        }
        Self {
            prefix: Arc::from("r"),
            needs_binding: true,
        }
    }

    pub(crate) fn attr(&self, local_name: &str, value: &str) -> OoxmlAttribute {
        OoxmlAttribute::new(
            XmlNamespace::Rels,
            local_name,
            Some(Arc::clone(&self.prefix)),
            value,
        )
    }

    pub(crate) fn with_rels_binding_if_needed(&self, elem: Arc<OoxmlElement>) -> Arc<OoxmlElement> {
        if !self.needs_binding
            || elem
                .namespace_bindings()
                .iter()
                .any(|b| b.prefix == self.prefix.as_ref() && b.namespace == XmlNamespace::Rels)
        {
            return elem;
        }
        let mut bindings = elem.namespace_bindings().to_vec();
        bindings.push(NamespaceBinding {
            prefix: self.prefix.as_ref().to_owned(),
            namespace: XmlNamespace::Rels,
        });
        let custom_prefix = elem.meta.as_deref().and_then(|m| m.custom_prefix.clone());
        Arc::new(OoxmlElement {
            id: elem.id,
            kind: elem.kind,
            prefix_tag: elem.prefix_tag,
            namespace: elem.namespace.clone(),
            local_name: Arc::clone(&elem.local_name),
            meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
            attributes: elem.attributes.clone(),
            children: elem.children.clone(),
        })
    }
}

mod hyperlink;
pub(crate) use self::hyperlink::{
    allocate_bookmark_id, check_field_balance_for_range, maybe_gc_hyperlink_rel,
    part_references_rel_id,
};
use self::hyperlink::{
    apply_insert_hyperlink, apply_remove_hyperlink, apply_set_hyperlink_target,
    insert_markers_at_offset,
};

mod bookmark;
pub(crate) use self::bookmark::apply_link_op;

type SanitizedLinkTarget = (Option<String>, Option<String>, Option<String>);

struct HyperlinkInsertArgs<'a> {
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    url: Option<&'a str>,
    anchor: Option<&'a str>,
    tooltip: Option<&'a str>,
}

struct BookmarkInsertArgs<'a> {
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    name: &'a str,
}

#[cfg(test)]
mod tests;
