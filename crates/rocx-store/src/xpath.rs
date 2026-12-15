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

/// Normalizes a GUID/UUID string by stripping surrounding `{}` braces and lowercasing ASCII.
#[must_use]
pub fn normalize_store_item_id(raw: &str) -> String {
    let mut s = raw.trim();
    while s.starts_with('{') && s.ends_with('}') && s.len() >= 2 {
        s = &s[1..s.len() - 1];
    }
    s.trim().to_ascii_lowercase()
}

/// Extracts `<w:dataBinding>` attributes from `<w:sdt>`, if present.
#[must_use]
pub fn parse_data_binding(sdt: &OoxmlElement) -> Option<DataBindingSpec> {
    let pr = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlProperties || e.is_wml("sdtPr"))?;
    let db = pr.children.iter().filter_map(OoxmlNode::as_element).find(|e| {
        e.kind == NodeKind::ContentControlDataBinding || e.is_wml("dataBinding")
    })?;
    let xpath = db
        .wml_attr("xpath")
        .or_else(|| db.attr(&XmlNamespace::None, "xpath"))?
        .to_owned();
    let store_item_id = db
        .wml_attr("storeItemID")
        .or_else(|| db.attr(&XmlNamespace::None, "storeItemID"))
        .map(str::to_owned);
    let prefix_mappings = db
        .wml_attr("prefixMappings")
        .or_else(|| db.attr(&XmlNamespace::None, "prefixMappings"))
        .map(str::to_owned);
    Some(DataBindingSpec {
        xpath,
        store_item_id,
        prefix_mappings,
    })
}

/// Parses an OOXML `w:prefixMappings` string (`xmlns:ns='uri' xmlns:ns2="uri2"`) into a prefix map.
pub fn parse_prefix_mappings(raw: &str) -> Result<BTreeMap<String, String>, XPathError> {
    if raw.len() > MAX_XPATH_BYTES {
        return Err(XPathError::BoundsExceeded(format!(
            "prefixMappings exceeds {MAX_XPATH_BYTES} bytes"
        )));
    }
    let mut map = BTreeMap::new();
    let bytes = raw.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= bytes.len() {
            break;
        }
        let eq_rel = raw[idx..].find('=').ok_or_else(|| {
            XPathError::InvalidSyntax("expected '=' in prefixMappings".to_owned())
        })?;
        let lhs = raw[idx..idx + eq_rel].trim();
        let prefix = if lhs == "xmlns" {
            String::new()
        } else if let Some(p) = lhs.strip_prefix("xmlns:") {
            if p.is_empty() {
                return Err(XPathError::InvalidSyntax(
                    "empty prefix in prefixMappings".to_owned(),
                ));
            }
            p.to_owned()
        } else {
            return Err(XPathError::InvalidSyntax(format!(
                "expected xmlns declaration, found `{lhs}`"
            )));
        };
        idx += eq_rel + 1;
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= bytes.len() || !matches!(bytes[idx], b'\'' | b'"') {
            return Err(XPathError::InvalidSyntax(
                "expected quoted URI in prefixMappings".to_owned(),
            ));
        }
        let quote = bytes[idx] as char;
        idx += 1;
        let end_rel = raw[idx..].find(quote).ok_or_else(|| {
            XPathError::InvalidSyntax("unterminated URI quote in prefixMappings".to_owned())
        })?;
        let uri = raw[idx..idx + end_rel].to_owned();
        idx += end_rel + 1;
        map.insert(prefix, uri);
    }
    Ok(map)
}

fn is_qname_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

fn split_qname(raw: &str) -> Result<(Option<String>, String), XPathError> {
    if raw.is_empty() {
        return Err(XPathError::InvalidSyntax("empty node name".to_owned()));
    }
    if let Some((p, l)) = raw.split_once(':') {
        if p.is_empty()
            || l.is_empty()
            || !p.bytes().all(is_qname_char)
            || (l != "*" && !l.bytes().all(is_qname_char))
        {
            return Err(XPathError::InvalidSyntax(format!("invalid QName `{raw}`")));
        }
        Ok((Some(p.to_owned()), l.to_owned()))
    } else if raw == "*" || raw.bytes().all(is_qname_char) {
        Ok((None, raw.to_owned()))
    } else {
        Err(XPathError::InvalidSyntax(format!(
            "invalid name token `{raw}`"
        )))
    }
}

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

fn parse_single_predicate(sc: &mut XPathScanner<'_>) -> Result<XPathPredicate, XPathError> {
    sc.pos += 1; // consume '['
    sc.skip_ws();
    let pred = if sc.starts_with("last()") {
        sc.pos += "last()".len();
        XPathPredicate::Last
    } else if sc.starts_with("text()") {
        sc.pos += "text()".len();
        sc.skip_ws();
        if sc.peek() != Some(b'=') {
            return Err(XPathError::InvalidSyntax(
                "expected '=' after text() in predicate".to_owned(),
            ));
        }
        sc.pos += 1;
        sc.skip_ws();
        let value = sc.read_quoted()?;
        XPathPredicate::TextEquals(value)
    } else if sc.peek() == Some(b'@') {
        sc.pos += 1;
        let qname = sc.read_token_until(b"=]");
        let (prefix, local) = split_qname(qname)?;
        if local == "*" {
            return Err(XPathError::InvalidSyntax(
                "attribute predicate cannot use wildcard".to_owned(),
            ));
        }
        sc.skip_ws();
        if sc.peek() != Some(b'=') {
            return Err(XPathError::InvalidSyntax(
                "expected '=' in attribute predicate".to_owned(),
            ));
        }
        sc.pos += 1;
        sc.skip_ws();
        let value = sc.read_quoted()?;
        XPathPredicate::AttrEquals {
            prefix,
            local,
            value,
        }
    } else {
        let digits = sc.read_token_until(b"]");
        let idx = digits.parse::<usize>().map_err(|_| {
            XPathError::InvalidSyntax(format!("unsupported XPath predicate `[{digits}]`"))
        })?;
        if idx == 0 {
            return Err(XPathError::InvalidSyntax(
                "XPath positional predicate must be >= 1".to_owned(),
            ));
        }
        XPathPredicate::Index(idx)
    };
    sc.skip_ws();
    if sc.peek() != Some(b']') {
        return Err(XPathError::InvalidSyntax(
            "expected ']' closing XPath predicate".to_owned(),
        ));
    }
    sc.pos += 1;
    Ok(pred)
}

fn parse_step(sc: &mut XPathScanner<'_>, axis: XPathAxis) -> Result<XPathStep, XPathError> {
    sc.skip_ws();
    if sc.peek() == Some(b'@') {
        if axis == XPathAxis::Attribute {
            return Err(XPathError::InvalidSyntax("duplicate '@' axis".to_owned()));
        }
        let attr_name = {
            sc.pos += 1;
            sc.read_token_until(b"/[")
        };
        let (prefix, local) = split_qname(attr_name)?;
        if axis == XPathAxis::Descendant {
            return Ok(XPathStep {
                axis: XPathAxis::Descendant,
                node_test: XPathNodeTest::Name { prefix, local },
                predicates: Vec::new(),
            });
        }
        return Ok(XPathStep {
            axis: XPathAxis::Attribute,
            node_test: XPathNodeTest::Name { prefix, local },
            predicates: Vec::new(),
        });
    }

    if sc.starts_with("..") {
        return Err(XPathError::InvalidSyntax(
            "parent axis '..' is not supported in bounded XPath".to_owned(),
        ));
    }
    if sc.peek() == Some(b'.') && !sc.starts_with("..") {
        sc.pos += 1;
        return Ok(XPathStep {
            axis: XPathAxis::SelfNode,
            node_test: XPathNodeTest::Wildcard { prefix: None },
            predicates: Vec::new(),
        });
    }

    let raw_test = sc.read_token_until(b"/[");
    if raw_test.contains('(') || raw_test.contains('|') {
        return Err(XPathError::InvalidSyntax(format!(
            "unsupported XPath token `{raw_test}`"
        )));
    }
    let (prefix, local) = split_qname(raw_test)?;
    let node_test = if local == "*" {
        XPathNodeTest::Wildcard { prefix }
    } else {
        XPathNodeTest::Name { prefix, local }
    };

    let mut predicates = Vec::new();
    while {
        sc.skip_ws();
        sc.peek() == Some(b'[')
    } {
        if predicates.len() >= MAX_PREDICATES_PER_STEP {
            return Err(XPathError::BoundsExceeded(format!(
                "predicate count exceeds {MAX_PREDICATES_PER_STEP}"
            )));
        }
        predicates.push(parse_single_predicate(sc)?);
    }

    Ok(XPathStep {
        axis,
        node_test,
        predicates,
    })
}

/// Parses a bounded XPath 1.0 subset expression (`<= 2048` bytes, `<= 128` steps).
pub fn parse_xpath(expr: &str) -> Result<XPathExpr, XPathError> {
    if expr.len() > MAX_XPATH_BYTES {
        return Err(XPathError::BoundsExceeded(format!(
            "XPath exceeds {MAX_XPATH_BYTES} bytes"
        )));
    }
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err(XPathError::InvalidSyntax(
            "empty XPath expression".to_owned(),
        ));
    }
    let mut sc = XPathScanner::new(trimmed);
    let mut steps = Vec::new();
    let absolute = sc.peek() == Some(b'/');

    let mut first = true;
    while sc.pos < sc.src.len() {
        sc.skip_ws();
        if sc.pos >= sc.src.len() {
            break;
        }
        let axis = if sc.starts_with("//") {
            sc.pos += 2;
            if sc.peek() == Some(b'@') {
                // `//@attr` -> expand to `//*` followed by `@attr`
                let star_step = XPathStep {
                    axis: XPathAxis::Descendant,
                    node_test: XPathNodeTest::Wildcard { prefix: None },
                    predicates: Vec::new(),
                };
                if steps.len() + 2 > MAX_XPATH_STEPS {
                    return Err(XPathError::BoundsExceeded(format!(
                        "XPath steps exceed {MAX_XPATH_STEPS}"
                    )));
                }
                steps.push(star_step);
                let attr_step = parse_step(&mut sc, XPathAxis::Attribute)?;
                steps.push(attr_step);
                first = false;
                continue;
            }
            XPathAxis::Descendant
        } else if sc.peek() == Some(b'/') {
            sc.pos += 1;
            XPathAxis::Child
        } else if first {
            XPathAxis::Child
        } else {
            return Err(XPathError::InvalidSyntax(format!(
                "unexpected trailing XPath tokens at `{}`",
                &sc.src[sc.pos..]
            )));
        };
        first = false;
        if steps.len() >= MAX_XPATH_STEPS {
            return Err(XPathError::BoundsExceeded(format!(
                "XPath steps exceed {MAX_XPATH_STEPS}"
            )));
        }
        let step = parse_step(&mut sc, axis)?;
        if step.axis == XPathAxis::Attribute && sc.pos < sc.src.len() {
            sc.skip_ws();
            if sc.pos < sc.src.len() {
                return Err(XPathError::InvalidSyntax(
                    "attribute step must be the final step in XPath".to_owned(),
                ));
            }
        }
        steps.push(step);
    }

    if steps.is_empty() {
        return Err(XPathError::InvalidSyntax(
            "XPath contains no location steps".to_owned(),
        ));
    }
    Ok(XPathExpr { absolute, steps })
}

fn resolve_prefix_uri<'a>(
    prefix: &str,
    prefixes: &'a BTreeMap<String, String>,
    elem: &'a OoxmlElement,
    root: &'a OoxmlElement,
) -> Result<&'a str, XPathError> {
    if let Some(uri) = prefixes.get(prefix) {
        return Ok(uri.as_str());
    }
    if let Some(b) = elem
        .namespace_bindings()
        .iter()
        .find(|b| b.prefix == prefix)
    {
        return Ok(b.namespace.as_str());
    }
    if let Some(b) = root
        .namespace_bindings()
        .iter()
        .find(|b| b.prefix == prefix)
    {
        return Ok(b.namespace.as_str());
    }
    Err(XPathError::UnknownPrefix(prefix.to_owned()))
}

fn node_test_matches_elem(
    test: &XPathNodeTest,
    elem: &OoxmlElement,
    root: &OoxmlElement,
    prefixes: &BTreeMap<String, String>,
) -> Result<bool, XPathError> {
    match test {
        XPathNodeTest::Wildcard { prefix: None } => Ok(true),
        XPathNodeTest::Wildcard { prefix: Some(p) } => {
            let uri = resolve_prefix_uri(p, prefixes, elem, root)?;
            Ok(elem.namespace.as_str() == uri)
        }
        XPathNodeTest::Name {
            prefix: None,
            local,
        } => Ok(elem.local_name.as_ref() == local.as_str()
            && (elem.namespace == XmlNamespace::None
                || prefixes
                    .get("")
                    .is_some_and(|uri| elem.namespace.as_str() == uri))),
        XPathNodeTest::Name {
            prefix: Some(p),
            local,
        } => {
            let uri = resolve_prefix_uri(p, prefixes, elem, root)?;
            Ok(elem.local_name.as_ref() == local.as_str() && elem.namespace.as_str() == uri)
        }
    }
}

fn collect_element_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    let mut stack = vec![elem];
    while let Some(cur) = stack.pop() {
        for ch in cur.children.iter().rev() {
            match ch {
                OoxmlNode::Text(t) => out.push_str(&t.value),
                OoxmlNode::Element(ce) => stack.push(ce),
            }
        }
    }
    out
}

fn read_elem_attr_by_qname<'a>(
    elem: &'a OoxmlElement,
    root: &'a OoxmlElement,
    prefix: Option<&str>,
    local: &str,
    prefixes: &BTreeMap<String, String>,
) -> Result<Option<&'a str>, XPathError> {
    match prefix {
        None => Ok(elem
            .attributes
            .iter()
            .find(|a| a.namespace == XmlNamespace::None && a.local_name.as_ref() == local)
            .map(|a| a.value.as_ref())),
        Some(p) => {
            let uri = resolve_prefix_uri(p, prefixes, elem, root)?;
            Ok(elem
                .attributes
                .iter()
                .find(|a| a.namespace.as_str() == uri && a.local_name.as_ref() == local)
                .map(|a| a.value.as_ref()))
        }
    }
}

fn element_at_path<'a>(root: &'a OoxmlElement, path: &[usize]) -> Option<&'a Arc<OoxmlElement>> {
    let mut cur_children = &root.children;
    if path.is_empty() {
        return None;
    }
    let mut current: Option<&Arc<OoxmlElement>> = None;
    for &idx in path {
        let next = cur_children.get(idx)?.as_element()?;
        current = Some(next);
        cur_children = &next.children;
    }
    current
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

fn gather_step_candidates(
    ctx: &EvalNode,
    step: &XPathStep,
    root: &OoxmlElement,
    prefixes: &BTreeMap<String, String>,
    visited: &mut usize,
) -> Result<Vec<EvalNode>, XPathError> {
    let mut out = Vec::new();
    match step.axis {
        XPathAxis::SelfNode => {
            *visited += 1;
            if *visited > MAX_XPATH_VISITED_NODES {
                return Err(XPathError::VisitLimitExceeded);
            }
            if matches!(ctx, EvalNode::Element(_)) {
                out.push(ctx.clone());
            }
        }
        XPathAxis::Child => match ctx {
            EvalNode::DocumentVirtualRoot => {
                *visited += 1;
                if *visited > MAX_XPATH_VISITED_NODES {
                    return Err(XPathError::VisitLimitExceeded);
                }
                if node_test_matches_elem(&step.node_test, root, root, prefixes)? {
                    out.push(EvalNode::Element(Vec::new()));
                }
            }
            EvalNode::Element(base_path) => {
                let Some(parent) = ctx.resolve_elem(root) else {
                    return Ok(out);
                };
                for (i, ch) in parent.children.iter().enumerate() {
                    let Some(ce) = ch.as_element() else {
                        continue;
                    };
                    *visited += 1;
                    if *visited > MAX_XPATH_VISITED_NODES {
                        return Err(XPathError::VisitLimitExceeded);
                    }
                    if node_test_matches_elem(&step.node_test, ce, root, prefixes)? {
                        let mut p = base_path.clone();
                        p.push(i);
                        out.push(EvalNode::Element(p));
                    }
                }
            }
        },
        XPathAxis::Descendant => {
            let mut stack: Vec<(Vec<usize>, &OoxmlElement)> = Vec::new();
            match ctx {
                EvalNode::DocumentVirtualRoot => {
                    stack.push((Vec::new(), root));
                }
                EvalNode::Element(base_path) => {
                    if let Some(el) = ctx.resolve_elem(root) {
                        stack.push((base_path.clone(), el));
                    }
                }
            }
            while let Some((path, elem)) = stack.pop() {
                *visited += 1;
                if *visited > MAX_XPATH_VISITED_NODES {
                    return Err(XPathError::VisitLimitExceeded);
                }
                if node_test_matches_elem(&step.node_test, elem, root, prefixes)? {
                    out.push(EvalNode::Element(path.clone()));
                }
                for (i, ch) in elem.children.iter().enumerate().rev() {
                    if let Some(ce) = ch.as_element() {
                        let mut cp = path.clone();
                        cp.push(i);
                        stack.push((cp, ce));
                    }
                }
            }
        }
        XPathAxis::Attribute => {}
    }
    Ok(out)
}

fn filter_candidates_by_predicates(
    mut candidates: Vec<EvalNode>,
    predicates: &[XPathPredicate],
    root: &OoxmlElement,
    prefixes: &BTreeMap<String, String>,
) -> Result<Vec<EvalNode>, XPathError> {
    for pred in predicates {
        match pred {
            XPathPredicate::Index(one_based) => {
                candidates = candidates
                    .into_iter()
                    .nth(*one_based - 1)
                    .into_iter()
                    .collect();
            }
            XPathPredicate::Last => {
                candidates = candidates.into_iter().last().into_iter().collect();
            }
            XPathPredicate::AttrEquals {
                prefix,
                local,
                value,
            } => {
                let mut filtered = Vec::new();
                for cand in candidates {
                    if let Some(el) = cand.resolve_elem(root)
                        && read_elem_attr_by_qname(el, root, prefix.as_deref(), local, prefixes)?
                            == Some(value.as_str())
                    {
                        filtered.push(cand);
                    }
                }
                candidates = filtered;
            }
            XPathPredicate::TextEquals(expected) => {
                candidates.retain(|cand| {
                    cand.resolve_elem(root)
                        .is_some_and(|el| collect_element_text(el) == *expected)
                });
            }
        }
    }
    Ok(candidates)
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

/// Evaluates `expr` against `part` and returns all matched element/attribute targets in document order.
pub fn evaluate_xpath_targets(
    part: &OoxmlPart,
    expr: &XPathExpr,
    prefixes: &BTreeMap<String, String>,
    context_path: Option<&[usize]>,
) -> Result<Vec<XPathTarget>, XPathError> {
    let start = if expr.absolute {
        EvalNode::DocumentVirtualRoot
    } else {
        EvalNode::Element(context_path.unwrap_or(&[]).to_vec())
    };
    let mut current = vec![start];
    let mut visited = 0usize;

    for (idx, step) in expr.steps.iter().enumerate() {
        let is_last = idx + 1 == expr.steps.len();
        if step.axis == XPathAxis::Attribute {
            if !is_last {
                return Err(XPathError::InvalidSyntax(
                    "attribute axis must be final step".to_owned(),
                ));
            }
            let XPathNodeTest::Name { prefix, local } = &step.node_test else {
                return Err(XPathError::InvalidSyntax(
                    "attribute wildcard is not supported".to_owned(),
                ));
            };
            let mut out = Vec::new();
            for node in current {
                if let EvalNode::Element(path) = node {
                    if let Some(p) = prefix.as_deref()
                        && let Some(el) = EvalNode::Element(path.clone()).resolve_elem(&part.root)
                    {
                        let _ = resolve_prefix_uri(p, prefixes, el, &part.root)?;
                    }
                    out.push(XPathTarget::Attribute {
                        element_path: path,
                        prefix: prefix.clone(),
                        local: local.clone(),
                    });
                }
            }
            return Ok(out);
        }

        let mut next_all = Vec::new();
        for ctx in &current {
            let cands = gather_step_candidates(ctx, step, &part.root, prefixes, &mut visited)?;
            let filtered =
                filter_candidates_by_predicates(cands, &step.predicates, &part.root, prefixes)?;
            next_all.extend(filtered);
        }
        current = next_all;
        if current.is_empty() {
            return Ok(Vec::new());
        }
    }

    Ok(current
        .into_iter()
        .filter_map(|n| match n {
            EvalNode::Element(path) => Some(XPathTarget::Element(path)),
            EvalNode::DocumentVirtualRoot => None,
        })
        .collect())
}

/// Evaluates `expr` and reads the text/attribute value of the first matched target.
pub fn evaluate_xpath_read(
    part: &OoxmlPart,
    expr: &XPathExpr,
    prefixes: &BTreeMap<String, String>,
    context_path: Option<&[usize]>,
) -> Result<Option<String>, XPathError> {
    let targets = evaluate_xpath_targets(part, expr, prefixes, context_path)?;
    let Some(first) = targets.into_iter().next() else {
        return Ok(None);
    };
    match first {
        XPathTarget::Element(path) => {
            let el = EvalNode::Element(path).resolve_elem(&part.root);
            Ok(el.map(collect_element_text))
        }
        XPathTarget::Attribute {
            element_path,
            prefix,
            local,
        } => {
            let Some(el) = EvalNode::Element(element_path).resolve_elem(&part.root) else {
                return Ok(None);
            };
            read_elem_attr_by_qname(el, &part.root, prefix.as_deref(), &local, prefixes)
                .map(|opt| opt.map(str::to_owned))
        }
    }
}

fn replace_elem_at_path(
    node: &Arc<OoxmlElement>,
    path: &[usize],
    replacement: Arc<OoxmlElement>,
) -> Option<Arc<OoxmlElement>> {
    let Some((&first, rest)) = path.split_first() else {
        return Some(replacement);
    };
    let child = node.children.get(first)?.as_element()?;
    let updated_child = replace_elem_at_path(child, rest, replacement)?;
    let mut next_children = node.children.to_vec();
    next_children[first] = OoxmlNode::Element(updated_child);
    Some(node.with_children(next_children))
}

/// Evaluates `expr` against `part` and updates the first matched element's text or attribute to `new_value`.
///
/// Returns `Ok(Some(updated_part))` if a target existed, or `Ok(None)` when no node matched `expr`.
pub fn evaluate_xpath_write(
    part: &OoxmlPart,
    expr: &XPathExpr,
    prefixes: &BTreeMap<String, String>,
    new_value: &str,
    context_path: Option<&[usize]>,
) -> Result<Option<OoxmlPart>, XPathError> {
    if !is_valid_xml_text(new_value) {
        return Err(XPathError::InvalidValue(
            "value contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    let targets = evaluate_xpath_targets(part, expr, prefixes, context_path)?;
    let Some(first) = targets.into_iter().next() else {
        return Ok(None);
    };
    let mut alloc = NodeIdAllocator::from_part(part);
    let updated_root = match first {
        XPathTarget::Element(path) => {
            let Some(el) = EvalNode::Element(path.clone()).resolve_elem(&part.root) else {
                return Ok(None);
            };
            let next_children = if new_value.is_empty() {
                Vec::new()
            } else {
                vec![OoxmlNode::Text(Arc::new(OoxmlText {
                    id: alloc.alloc(),
                    value: Box::from(new_value),
                }))]
            };
            let replacement = el.with_children(next_children);
            replace_elem_at_path(&part.root, &path, replacement)
        }
        XPathTarget::Attribute {
            element_path,
            prefix,
            local,
        } => {
            let Some(el) = EvalNode::Element(element_path.clone()).resolve_elem(&part.root) else {
                return Ok(None);
            };
            let ns = match prefix.as_deref() {
                None => XmlNamespace::None,
                Some(p) => XmlNamespace::from_uri(resolve_prefix_uri(p, prefixes, el, &part.root)?),
            };
            let mut attrs: Vec<OoxmlAttribute> = el
                .attributes
                .iter()
                .filter(|a| !(a.namespace == ns && a.local_name.as_ref() == local.as_str()))
                .cloned()
                .collect();
            attrs.push(OoxmlAttribute::new(
                ns,
                local,
                prefix.as_deref().map(Arc::from),
                new_value.to_owned(),
            ));
            let replacement = el.with_attributes(attrs);
            replace_elem_at_path(&part.root, &element_path, replacement)
        }
    };
    Ok(updated_root.map(|root| OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root,
    }))
}

fn item_props_datastore_id(part: &OoxmlPart) -> Option<String> {
    let root = &part.root;
    if root.local_name.as_ref() != "datastoreItem" {
        return None;
    }
    if root.namespace != XmlNamespace::None && root.namespace.as_str() != DS_NS {
        return None;
    }
    root.attributes
        .iter()
        .find(|a| {
            a.local_name.as_ref() == "itemID"
                && (a.namespace.as_str() == DS_NS || a.namespace == XmlNamespace::None)
        })
        .map(|a| normalize_store_item_id(&a.value))
}

fn is_custom_xml_data_part_key(key: &str) -> bool {
    key.starts_with("customxml/")
        && key.ends_with(".xml")
        && !key.contains("/_rels/")
        && !key.starts_with("customxml/itemprops")
}

/// Resolves candidate `customXml/item*.xml` part IDs matching `store_item_id` (case/brace-normalized).
///
/// When `store_item_id` is `None`, returns all non-`itemProps` `customXml/*.xml` parts in deterministic order.
#[must_use]
pub fn resolve_custom_xml_parts(pkg: &OoxmlPackage, store_item_id: Option<&str>) -> Vec<PartId> {
    let target_norm = store_item_id.map(normalize_store_item_id);
    let mut candidates: Vec<PartId> = Vec::new();
    let main_id = pkg.main_part_id();

    for rel in pkg
        .relationships()
        .for_owner(Some(main_id))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_CUSTOM_XML && r.target_mode == TargetMode::Internal)
    {
        if let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
            && !candidates.contains(target)
        {
            candidates.push(target.clone());
        }
    }
    for part_id in pkg.parts().keys() {
        let key = part_name_key(part_id.as_str());
        if is_custom_xml_data_part_key(&key) && !candidates.contains(part_id) {
            candidates.push(part_id.clone());
        }
    }

    let Some(wanted) = target_norm else {
        return candidates;
    };

    let mut matched = Vec::new();
    for item_id in candidates {
        let mut props_match = false;
        for rel in pkg.relationships().for_owner(Some(&item_id)) {
            if rel.rel_type == REL_TYPE_CUSTOM_XML_PROPS
                && rel.target_mode == TargetMode::Internal
                && let Some(props_target) = &rel.resolved_target
                && let Some(props_part) = pkg.part(props_target)
                && item_props_datastore_id(props_part).as_deref() == Some(wanted.as_str())
            {
                props_match = true;
                break;
            }
        }
        if !props_match
            && let Some(suffix) = item_id
                .as_str()
                .rsplit('/')
                .next()
                .and_then(|f| f.strip_prefix("item"))
            && let Ok(fallback_props) = PartId::new(format!("customXml/itemProps{suffix}"))
            && let Some(props_part) = pkg.part(&fallback_props)
            && item_props_datastore_id(props_part).as_deref() == Some(wanted.as_str())
        {
            props_match = true;
        }
        if props_match {
            matched.push(item_id);
        }
    }
    matched
}

/// Clones the XML item at `item_path` and inserts it into its parent at `insert_index` with fresh `NodeId`s.
pub fn clone_xpath_item_in_part(
    part: &OoxmlPart,
    item_path: &[usize],
    insert_index: usize,
) -> Result<OoxmlPart, StoreRejection> {
    let Some((&item_idx, parent_path)) = item_path.split_last() else {
        return Err(StoreRejection::InvalidOperation(
            "cannot clone root element of customXml part".to_owned(),
        ));
    };
    let parent = if parent_path.is_empty() {
        &part.root
    } else {
        element_at_path(&part.root, parent_path).ok_or(StoreRejection::NodeNotFound)?
    };
    let item_elem = parent
        .children
        .get(item_idx)
        .and_then(OoxmlNode::as_element)
        .ok_or(StoreRejection::NodeNotFound)?;
    let mut alloc = NodeIdAllocator::from_part(part);
    let cloned = clone_subtree_fresh_ids(item_elem, &mut alloc);
    let mut next_children = parent.children.to_vec();
    let clamped = insert_index.min(next_children.len());
    next_children.insert(clamped, OoxmlNode::Element(cloned));
    let updated_root = replace_elem_at_path(&part.root, parent_path, parent.with_children(next_children))
        .ok_or(StoreRejection::NodeNotFound)?;
    Ok(OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: updated_root,
    })
}

/// Removes the XML item at `item_path` from its parent in `part`.
pub fn remove_xpath_item_in_part(
    part: &OoxmlPart,
    item_path: &[usize],
) -> Result<OoxmlPart, StoreRejection> {
    let Some((&item_idx, parent_path)) = item_path.split_last() else {
        return Err(StoreRejection::InvalidOperation(
            "cannot remove root element of customXml part".to_owned(),
        ));
    };
    let parent = if parent_path.is_empty() {
        &part.root
    } else {
        element_at_path(&part.root, parent_path).ok_or(StoreRejection::NodeNotFound)?
    };
    if item_idx >= parent.children.len() {
        return Err(StoreRejection::NodeNotFound);
    }
    let mut next_children = parent.children.to_vec();
    next_children.remove(item_idx);
    let updated_root = replace_elem_at_path(&part.root, parent_path, parent.with_children(next_children))
        .ok_or(StoreRejection::NodeNotFound)?;
    Ok(OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: updated_root,
    })
}

/// Reorders matched sibling XML item elements under `parent_path` from `from_item_idx` to `to_item_idx`.
pub fn reorder_xpath_items_in_part(
    part: &OoxmlPart,
    item_paths: &[Vec<usize>],
    from_item_idx: usize,
    to_item_idx: usize,
) -> Result<Option<OoxmlPart>, StoreRejection> {
    if from_item_idx >= item_paths.len() || to_item_idx >= item_paths.len() {
        return Ok(None);
    }
    if from_item_idx == to_item_idx {
        return Ok(Some(part.clone()));
    }
    let Some((_, first_parent)) = item_paths[0].split_last() else {
        return Ok(None);
    };
    let mut child_indices = Vec::with_capacity(item_paths.len());
    for p in item_paths {
        let Some((&cidx, parent_p)) = p.split_last() else {
            return Ok(None);
        };
        if parent_p != first_parent {
            return Ok(None);
        }
        child_indices.push(cidx);
    }
    let parent = if first_parent.is_empty() {
        &part.root
    } else {
        element_at_path(&part.root, first_parent).ok_or(StoreRejection::NodeNotFound)?
    };
    let mut reordered_items: Vec<OoxmlNode> = child_indices
        .iter()
        .filter_map(|&ci| parent.children.get(ci).cloned())
        .collect();
    if reordered_items.len() != child_indices.len() {
        return Ok(None);
    }
    let moved = reordered_items.remove(from_item_idx);
    reordered_items.insert(to_item_idx, moved);

    let mut next_children = parent.children.to_vec();
    for (&slot_idx, node) in child_indices.iter().zip(reordered_items) {
        next_children[slot_idx] = node;
    }
    let updated_root =
        replace_elem_at_path(&part.root, first_parent, parent.with_children(next_children))
            .ok_or(StoreRejection::NodeNotFound)?;
    Ok(Some(OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: updated_root,
    }))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rocx_contracts::{PartId, ResourceLimits};

    use super::{
        MAX_XPATH_BYTES, MAX_XPATH_STEPS, MAX_XPATH_VISITED_NODES, XPathError, XPathTarget,
        clone_xpath_item_in_part, evaluate_xpath_read, evaluate_xpath_targets,
        evaluate_xpath_write, normalize_store_item_id, parse_prefix_mappings, parse_xpath,
        remove_xpath_item_in_part, reorder_xpath_items_in_part, resolve_custom_xml_parts,
    };
    use crate::errors::WarningCollector;
    use crate::opc::{CONTENT_TYPE_XML, REL_TYPE_CUSTOM_XML, REL_TYPE_CUSTOM_XML_PROPS, TargetMode};
    use crate::package::OoxmlPackage;
    use crate::package_edit::{add_relationship, ensure_part};
    use crate::tree::build_ooxml_part;
    use crate::xml::read_xml_bounded;

    fn make_xml_part(name: &str, xml: &str) -> crate::tree::OoxmlPart {
        let part_id = PartId::new(name).expect("part id");
        let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("parse xml");
        let mut wc = WarningCollector::new(ResourceLimits::DEFAULT.max_warnings);
        build_ooxml_part(part_id, CONTENT_TYPE_XML.to_owned(), &raw, &mut wc)
            .expect("build xml part")
    }

    #[test]
    fn xpath_parser_enforces_bounds_and_rejects_injection_constructs() {
        assert!(matches!(
            parse_xpath(""),
            Err(XPathError::InvalidSyntax(_))
        ));
        assert!(matches!(
            parse_xpath(&format!("/{}", "a/".repeat(MAX_XPATH_BYTES))),
            Err(XPathError::BoundsExceeded(_))
        ));
        let too_many_steps = format!("/{}", vec!["a"; MAX_XPATH_STEPS + 1].join("/"));
        assert!(matches!(
            parse_xpath(&too_many_steps),
            Err(XPathError::BoundsExceeded(_))
        ));
        for bad in [
            "/root/../secret",
            "/root[0]",
            "/root[contains(., 'x')]",
            "/root|//other",
            "/root[@id='unclosed]",
        ] {
            assert!(parse_xpath(bad).is_err(), "expected error for `{bad}`");
        }
    }

    #[test]
    fn xpath_eval_supports_prefixes_axes_predicates_and_writeback() {
        let xml = r#"<ns:root xmlns:ns="urn:example:data" xmlns:a="urn:example:attr">
            <ns:items>
                <ns:item a:code="A1"><ns:title>First</ns:title></ns:item>
                <ns:item a:code="B2"><ns:title>Second</ns:title></ns:item>
                <ns:item a:code="C3"><ns:title>Third</ns:title></ns:item>
            </ns:items>
        </ns:root>"#;
        let part = make_xml_part("customXml/item1.xml", xml);
        let prefixes =
            parse_prefix_mappings("xmlns:d='urn:example:data' xmlns:k=\"urn:example:attr\"")
                .expect("prefixes");

        let e1 = parse_xpath("/d:root/d:items/d:item[2]/d:title").expect("e1");
        assert_eq!(
            evaluate_xpath_read(&part, &e1, &prefixes, None).unwrap().as_deref(),
            Some("Second")
        );

        let e_last = parse_xpath("//d:item[last()]/d:title").expect("last");
        assert_eq!(
            evaluate_xpath_read(&part, &e_last, &prefixes, None)
                .unwrap()
                .as_deref(),
            Some("Third")
        );

        let e_attr_pred = parse_xpath("/d:root/d:items/d:item[@k:code='B2']/d:title").expect("attr pred");
        assert_eq!(
            evaluate_xpath_read(&part, &e_attr_pred, &prefixes, None)
                .unwrap()
                .as_deref(),
            Some("Second")
        );

        let e_attr = parse_xpath("/d:root/d:items/d:item[1]/@k:code").expect("attr");
        assert_eq!(
            evaluate_xpath_read(&part, &e_attr, &prefixes, None)
                .unwrap()
                .as_deref(),
            Some("A1")
        );

        let updated = evaluate_xpath_write(&part, &e1, &prefixes, "Updated Second", None)
            .unwrap()
            .expect("matched");
        assert_eq!(
            evaluate_xpath_read(&updated, &e1, &prefixes, None)
                .unwrap()
                .as_deref(),
            Some("Updated Second")
        );

        let updated_attr = evaluate_xpath_write(&updated, &e_attr, &prefixes, "Z9", None)
            .unwrap()
            .expect("matched attr");
        assert_eq!(
            evaluate_xpath_read(&updated_attr, &e_attr, &prefixes, None)
                .unwrap()
                .as_deref(),
            Some("Z9")
        );
    }

    #[test]
    fn xpath_visit_cap_protects_against_dos() {
        let mut items = String::new();
        for i in 0..(MAX_XPATH_VISITED_NODES + 50) {
            items.push_str(&format!("<item>{i}</item>"));
        }
        let xml = format!("<root>{items}</root>");
        let part = make_xml_part("customXml/item1.xml", &xml);
        let expr = parse_xpath("//item").expect("parse");
        let err = evaluate_xpath_targets(&part, &expr, &BTreeMap::new(), None).unwrap_err();
        assert_eq!(err, XPathError::VisitLimitExceeded);
    }

    #[test]
    fn custom_xml_store_item_id_resolution_and_item_ops() {
        let mut pkg = OoxmlPackage::new_blank();
        let item_xml = r#"<order><line><name>Widget</name></line><line><name>Gadget</name></line></order>"#;
        let props_xml = r#"<ds:datastoreItem ds:itemID="{11111111-2222-3333-4444-555555555555}" xmlns:ds="http://schemas.openxmlformats.org/officeDocument/2006/customXml"/>"#;
        let item_part = make_xml_part("customXml/item1.xml", item_xml);
        let props_part = make_xml_part("customXml/itemProps1.xml", props_xml);
        let main_id = pkg.main_part_id().clone();
        ensure_part(&mut pkg, item_part.clone()).unwrap();
        ensure_part(&mut pkg, props_part).unwrap();
        add_relationship(
            &mut pkg,
            Some(&main_id),
            REL_TYPE_CUSTOM_XML,
            "../customXml/item1.xml",
            TargetMode::Internal,
        )
        .unwrap();
        add_relationship(
            &mut pkg,
            Some(&PartId::new("customXml/item1.xml").unwrap()),
            REL_TYPE_CUSTOM_XML_PROPS,
            "itemProps1.xml",
            TargetMode::Internal,
        )
        .unwrap();

        assert_eq!(
            normalize_store_item_id("{{ABCDEF01-2345-6789-ABCD-EF0123456789}}"),
            "abcdef01-2345-6789-abcd-ef0123456789"
        );
        let resolved = resolve_custom_xml_parts(&pkg, Some("11111111-2222-3333-4444-555555555555"));
        assert_eq!(resolved, vec![PartId::new("customXml/item1.xml").unwrap()]);

        let expr = parse_xpath("/order/line").unwrap();
        let targets = evaluate_xpath_targets(&item_part, &expr, &BTreeMap::new(), None).unwrap();
        let paths: Vec<Vec<usize>> = targets
            .into_iter()
            .filter_map(|t| match t {
                XPathTarget::Element(p) => Some(p),
                XPathTarget::Attribute { .. } => None,
            })
            .collect();
        assert_eq!(paths.len(), 2);

        let cloned = clone_xpath_item_in_part(&item_part, &paths[0], 2).unwrap();
        let after_clone = evaluate_xpath_targets(&cloned, &expr, &BTreeMap::new(), None).unwrap();
        assert_eq!(after_clone.len(), 3);

        let reordered =
            reorder_xpath_items_in_part(&item_part, &paths, 0, 1).unwrap().unwrap();
        let name1 = parse_xpath("/order/line[1]/name").unwrap();
        assert_eq!(
            evaluate_xpath_read(&reordered, &name1, &BTreeMap::new(), None)
                .unwrap()
                .as_deref(),
            Some("Gadget")
        );

        let removed = remove_xpath_item_in_part(&reordered, &paths[0]).unwrap();
        assert_eq!(
            evaluate_xpath_targets(&removed, &expr, &BTreeMap::new(), None)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn xpath_descendant_axis_preserves_preorder_document_order() {
        let part = make_xml_part(
            "customXml/item1.xml",
            r#"<root><a><item>1</item></a><item>2</item></root>"#,
        );
        let first_expr = parse_xpath("//item[1]").unwrap();
        let last_expr = parse_xpath("//item[last()]").unwrap();
        let all_expr = parse_xpath("//item").unwrap();
        let prefixes = BTreeMap::new();

        assert_eq!(
            evaluate_xpath_read(&part, &first_expr, &prefixes, None).unwrap(),
            Some("1".to_owned())
        );
        assert_eq!(
            evaluate_xpath_read(&part, &last_expr, &prefixes, None).unwrap(),
            Some("2".to_owned())
        );
        assert_eq!(
            evaluate_xpath_targets(&part, &all_expr, &prefixes, None)
                .unwrap()
                .len(),
            2
        );
    }
}
