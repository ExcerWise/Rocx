use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rocx_contracts::{ImportWarning, ImportWarningKind, NodeId, PartId};

use crate::errors::WarningCollector;
use crate::namespaces::{
    CT_PPR_SEQUENCE, CT_RPR_SEQUENCE, CT_TBLPR_SEQUENCE, PrefixTag, XmlNamespace,
    property_order_rank,
};
use crate::tree::classify::{attributes_fit_kind, generic_subtree, is_wml_named, valid_known_kind};
use crate::tree::node::{
    ElementMeta, NodeKind, OoxmlAttribute, OoxmlAttributeKind, OoxmlElement, OoxmlNode, OoxmlText,
};
use crate::xml::NamespaceBinding;

/// Maximum repeated property containers merged into one.
pub const MAX_MERGED_PROPERTIES: usize = 32;
/// Maximum nested paragraph/run flattening depth.
pub const MAX_FLATTEN_DEPTH: usize = 8;

const MAX_NESTED_RUNS: usize = 8;
const MAX_RUN_PROPERTIES: usize = 32;
const MAX_COPIED_NODES: usize = 2048;
const MAX_WRAPPER_DEPTH: usize = 32;

const INLINE_WRAPPERS: &[&str] = &[
    "hyperlink",
    "ins",
    "del",
    "moveFrom",
    "moveTo",
    "fldSimple",
    "smartTag",
    "customXml",
    "dir",
    "bdo",
];

const RUN_CONTENT: &[&str] = &[
    "t",
    "delText",
    "tab",
    "instrText",
    "delInstrText",
    "fldChar",
];

const EMPTY_MARKERS: &[&str] = &[
    "lastRenderedPageBreak",
    "proofErr",
    "permStart",
    "permEnd",
    "customXmlInsRangeStart",
    "customXmlInsRangeEnd",
    "customXmlDelRangeStart",
    "customXmlDelRangeEnd",
    "customXmlMoveFromRangeStart",
    "customXmlMoveFromRangeEnd",
    "customXmlMoveToRangeStart",
    "customXmlMoveToRangeEnd",
];

const REVISION_MARKS: &[&str] = &[
    "ins",
    "del",
    "cellIns",
    "cellDel",
    "cellMerge",
    "trPrChange",
    "tcPrChange",
    "tblPrExChange",
];

const STORY_NAMES: &[&str] = &["body", "txbxContent"];

const RANGE_ENDS: &[&str] = &[
    "bookmarkEnd",
    "commentRangeEnd",
    "permEnd",
    "moveFromRangeEnd",
    "moveToRangeEnd",
    "customXmlInsRangeEnd",
    "customXmlDelRangeEnd",
    "customXmlMoveFromRangeEnd",
    "customXmlMoveToRangeEnd",
];

mod repaired;
pub(crate) use self::repaired::{
    displayed_text, own_xml_space, serialized_property_order, stays_generic_under,
};
use self::repaired::{
    is_empty_marker, is_repairable_run, make_wml_container, merged_property_list,
    push_repair_warning, repaired_property_children, repaired_run, split_text_element,
};

mod paragraph_children;
pub(crate) use self::paragraph_children::repaired_children;

#[derive(Clone)]
struct RunPart {
    properties: Option<Vec<OoxmlNode>>,
    source: Option<Arc<OoxmlElement>>,
    content: Vec<OoxmlNode>,
    insertion: Option<Arc<OoxmlElement>>,
}

struct RunScanState {
    parts: Vec<RunPart>,
    properties: Option<Vec<OoxmlNode>>,
    source: Option<Arc<OoxmlElement>>,
    content: Vec<OoxmlNode>,
    trailing: bool,
    root_preserve: bool,
}

impl RunScanState {
    fn close(&mut self, insertion: Option<Arc<OoxmlElement>>, inserted: Option<Vec<OoxmlNode>>) {
        if !self.content.is_empty() {
            self.parts.push(RunPart {
                properties: self.properties.clone(),
                source: self.source.clone(),
                content: std::mem::take(&mut self.content),
                insertion: None,
            });
        }
        if let (Some(ins), Some(ins_content)) = (insertion, inserted) {
            self.parts.push(RunPart {
                properties: self.properties.clone(),
                source: self.source.clone(),
                content: ins_content,
                insertion: Some(ins),
            });
        }
    }

    fn read_nodes(&mut self, nodes: &[OoxmlNode], depth: usize) -> bool {
        let mut property_count = 0usize;
        for child in nodes {
            if !self.process_child(child, depth, &mut property_count) {
                return false;
            }
        }
        true
    }

    fn process_child(
        &mut self,
        child: &OoxmlNode,
        depth: usize,
        property_count: &mut usize,
    ) -> bool {
        let Some(elem) = child.as_element() else {
            self.content.push(child.clone());
            if !is_empty_marker(child) {
                self.trailing = false;
            }
            return true;
        };

        if depth < MAX_NESTED_RUNS && is_wml_named(child, "r") {
            let outer_props = self.properties.clone();
            let outer_source = self.source.clone();
            if !self.read_nodes(&elem.children, depth + 1) {
                return false;
            }
            self.close(None, None);
            self.properties = outer_props;
            self.source = outer_source;
            self.trailing = false;
            return true;
        }

        if elem.kind == NodeKind::RunProperties {
            *property_count += 1;
            if *property_count > MAX_RUN_PROPERTIES {
                return false;
            }
            self.close(None, None);
            self.source = if self.properties.is_none() {
                Some(Arc::clone(elem))
            } else {
                None
            };
            let base = self.properties.as_deref().unwrap_or(&[]);
            self.properties = Some(merged_property_list(
                base,
                &elem.children,
                CT_RPR_SEQUENCE,
                None,
            ));
            self.trailing = true;
            return true;
        }
        if elem.is_wml("rPr") {
            return false;
        }

        if elem.kind == NodeKind::Generic && (elem.is_wml("t") || elem.is_wml("delText")) {
            let Some(pieces) = split_text_element(elem, self.root_preserve) else {
                return false;
            };
            self.content.extend(pieces);
            self.trailing = false;
            return true;
        }

        if elem.kind == NodeKind::Generic
            && elem.is_wml("ins")
            && attributes_fit_kind(NodeKind::RevisionInsert, &elem.attributes)
            && elem
                .children
                .iter()
                .all(|grand| grand.kind() != Some(NodeKind::Run))
        {
            self.close(Some(Arc::clone(elem)), Some(elem.children.to_vec()));
            self.trailing = false;
            return true;
        }

        self.content.push(child.clone());
        if !is_empty_marker(child) {
            self.trailing = false;
        }
        true
    }
}

#[cfg(test)]
mod tests;
