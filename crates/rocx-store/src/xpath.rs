//! Bounded, non-Turing-complete XPath 1.0 subset for `<w:sdtPr><w:dataBinding>`
//! evaluation and two-way `customXml/item*.xml` synchronization.

use std::collections::BTreeMap;
use std::sync::Arc;

use rocx_contracts::PartId;
use thiserror::Error;

use crate::errors::StoreRejection;
use crate::namespaces::{DS_NS, XmlNamespace};
use crate::opc::{REL_TYPE_CUSTOM_XML, REL_TYPE_CUSTOM_XML_PROPS, TargetMode};
use crate::opc_names::part_name_key;
use crate::ops::clone_subtree_fresh_ids;
use crate::package::OoxmlPackage;
use crate::tree::{
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart, OoxmlText,
};
use crate::xml_util::is_valid_xml_text;

/// Maximum XPath expression byte length accepted by [`parse_xpath`].
pub const MAX_XPATH_BYTES: usize = 2_048;
/// Maximum location path steps permitted in a single XPath expression.
pub const MAX_XPATH_STEPS: usize = 128;
/// Maximum XML tree nodes visited during a single XPath evaluation.
pub const MAX_XPATH_VISITED_NODES: usize = 10_000;
/// Maximum predicates permitted on a single location step.
const MAX_PREDICATES_PER_STEP: usize = 16;

/// Errors produced while parsing or evaluating a bounded XPath 1.0 expression.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum XPathError {
    /// Expression exceeded [`MAX_XPATH_BYTES`], [`MAX_XPATH_STEPS`], or predicate cap.
    #[error("XPath expression exceeds bounds: {0}")]
    BoundsExceeded(String),
    /// Evaluation visited more than [`MAX_XPATH_VISITED_NODES`] nodes.
    #[error("XPath evaluation exceeded visit budget of {MAX_XPATH_VISITED_NODES} nodes")]
    VisitLimitExceeded,
    /// Malformed syntax, unsupported axis/function, or unbalanced brackets/quotes.
    #[error("invalid XPath expression: {0}")]
    InvalidSyntax(String),
    /// QName prefix was not declared in `prefixMappings` or part namespace bindings.
    #[error("undeclared XPath namespace prefix `{0}`")]
    UnknownPrefix(String),
    /// Target value is not valid XML 1.0 text.
    #[error("invalid XML value: {0}")]
    InvalidValue(String),
}

impl From<XPathError> for StoreRejection {
    fn from(err: XPathError) -> Self {
        Self::InvalidArgs(err.to_string())
    }
}

/// Parsed `<w:dataBinding>` metadata from `<w:sdtPr>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataBindingSpec {
    /// Bound XPath expression (`w:xpath`).
    pub xpath: String,
    /// Optional GUID targeting `ds:datastoreItem/@ds:itemID` (`w:storeItemID`).
    pub store_item_id: Option<String>,
    /// Optional space-delimited `xmlns:prefix='uri'` declarations (`w:prefixMappings`).
    pub prefix_mappings: Option<String>,
}

/// XPath location step axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XPathAxis {
    /// Direct child element (`/`).
    Child,
    /// Descendant-or-self element (`//`).
    Descendant,
    /// Attribute on the current element (`/@attr` or `@attr`).
    Attribute,
    /// Current context element (`.`).
    SelfNode,
}

/// XPath node test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XPathNodeTest {
    /// Wildcard `*` or `prefix:*`.
    Wildcard {
        /// Optional namespace prefix (`ns:*`).
        prefix: Option<String>,
    },
    /// Qualified or unqualified element/attribute name.
    Name {
        /// Optional namespace prefix.
        prefix: Option<String>,
        /// Local element or attribute name.
        local: String,
    },
}

/// Bounded XPath step predicate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XPathPredicate {
    /// 1-based positional index `[1]`, `[2]`, ...
    Index(usize),
    /// Final item `[last()]`.
    Last,
    /// Attribute string equality `[@attr='val']` or `[@ns:attr="val"]`.
    AttrEquals {
        /// Optional attribute namespace prefix.
        prefix: Option<String>,
        /// Local attribute name.
        local: String,
        /// Expected literal value.
        value: String,
    },
    /// Element text equality `[text()='val']`.
    TextEquals(String),
}

/// Single parsed step inside an [`XPathExpr`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XPathStep {
    /// Axis traversed from the current context node.
    pub axis: XPathAxis,
    /// Element/attribute name or wildcard test.
    pub node_test: XPathNodeTest,
    /// Ordered step predicates.
    pub predicates: Vec<XPathPredicate>,
}

/// Parsed bounded XPath 1.0 location path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XPathExpr {
    /// `true` when the path is rooted (`/...` or `//...`).
    pub absolute: bool,
    /// Sequence of location steps (`1..=MAX_XPATH_STEPS`).
    pub steps: Vec<XPathStep>,
}

mod gather_step_candidates;
use self::gather_step_candidates::element_at_path;
pub use self::gather_step_candidates::{
    clone_xpath_item_in_part, evaluate_xpath_read, evaluate_xpath_targets, evaluate_xpath_write,
    normalize_store_item_id, parse_data_binding, parse_prefix_mappings, parse_xpath,
    remove_xpath_item_in_part, reorder_xpath_items_in_part, resolve_custom_xml_parts,
};

struct XPathScanner<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> XPathScanner<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.src.len() && self.src.as_bytes()[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn starts_with(&self, pat: &str) -> bool {
        self.src[self.pos..].starts_with(pat)
    }

    fn read_quoted(&mut self) -> Result<String, XPathError> {
        let quote = self
            .peek()
            .filter(|&b| matches!(b, b'\'' | b'"'))
            .ok_or_else(|| XPathError::InvalidSyntax("expected string literal".to_owned()))?
            as char;
        self.pos += 1;
        let start = self.pos;
        let rel = self.src[start..].find(quote).ok_or_else(|| {
            XPathError::InvalidSyntax("unterminated string literal in XPath".to_owned())
        })?;
        let val = self.src[start..start + rel].to_owned();
        self.pos = start + rel + 1;
        Ok(val)
    }

    fn read_token_until(&mut self, stop: &[u8]) -> &'a str {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if stop.contains(&b) || b.is_ascii_whitespace() {
                break;
            }
            self.pos += 1;
        }
        &self.src[start..self.pos]
    }
}

#[derive(Clone)]
enum EvalNode {
    DocumentVirtualRoot,
    Element(Vec<usize>),
}

impl EvalNode {
    fn resolve_elem<'a>(&self, root: &'a OoxmlElement) -> Option<&'a OoxmlElement> {
        match self {
            Self::DocumentVirtualRoot => None,
            Self::Element(path) if path.is_empty() => Some(root),
            Self::Element(path) => element_at_path(root, path).map(Arc::as_ref),
        }
    }
}

/// Target location resolved by evaluating an [`XPathExpr`] against an [`OoxmlPart`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XPathTarget {
    /// Element path relative to `part.root` (`[]` = `part.root`).
    Element(Vec<usize>),
    /// Attribute on the element at `element_path`.
    Attribute {
        /// Element path relative to `part.root`.
        element_path: Vec<usize>,
        /// Optional attribute namespace prefix.
        prefix: Option<String>,
        /// Attribute local name.
        local: String,
    },
}

#[cfg(test)]
mod tests;
