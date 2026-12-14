//! ISO/IEC 29500-3 Markup Compatibility & Extensibility (MCE) semantic engine.
//!
//! Provides:
//! - [`MceContext`]: centralized registry of namespaces understood by Rocx.
//! - [`MceScope`]: immutable, copy-on-write scope tracking active `xmlns` bindings,
//!   `mc:Ignorable`, and `mc:ProcessContent` rules across an [`OoxmlElement`] walk.
//! - Unified `mc:AlternateContent` (`mc:Choice/@Requires` vs `mc:Fallback`) evaluation.
//! - Logical child expansion unwrapping `mc:ProcessContent` elements (`prefix:*` and
//!   qualified names) and skipping non-understood `mc:Ignorable` elements without mutating
//!   the underlying lossless XML tree.
//! - Bounded `mc:MustUnderstand` enforcement at package load (`OoxmlPackage::from_bytes`).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rocx_contracts::{EngineError, PartId, ResourceLimits};

use crate::errors::StoreError;
use crate::namespaces::{
    A14_NS, A16_NS, ADEC_NS, APP_PROPS_NS, ASVG_NS, BIB_NS, C14_NS, C15_NS, C16R2_NS,
    CHART_DRAWING_NS, CHART_NS, CP_NS, CUSTOM_PROPS_NS, CX_NS, CX1_NS, CX2_NS, CX3_NS, DC_NS,
    DCMITYPE_NS, DCTERMS_NS, DGM_NS, DRAWINGML_NS, DS_NS, DSP_NS, LOCKED_CANVAS_NS, MC_NS,
    OLE_OFFICE_NS, OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, PIC_NS, RELS_NS, ROCX_EXT_NS,
    SHARED_TYPES_NS, VML_NS, VML_WORD_NS, VT_NS, W14_NS, W15_NS, W16_NS, W16CEX_NS, W16CID_NS,
    W16DU_NS, W16SDTDH_NS, W16SE_NS, WML_NS, WNE_NS, WP_NS, WP14_NS, WP15_NS, WPC_NS, WPG_NS,
    WPS_NS, XML_NS, XMLNS_NS, XSI_NS, XmlNamespace, transitional_namespace_uri,
};
use crate::tree::classify::split_mc_name_match_token;
use crate::tree::node::{OoxmlElement, OoxmlNode, OoxmlPart};

/// Default maximum MCE nesting depth for bounded logical iteration.
pub const MAX_MCE_DEPTH: usize = 256;
/// Default maximum MCE node visits during bounded logical expansion.
pub const MAX_MCE_NODES: usize = 200_000;

/// Canonical OOXML and Word/Office extension namespaces understood by Rocx.
pub const STANDARD_UNDERSTOOD_NAMESPACES: &[&str] = &[
    XML_NS,
    XMLNS_NS,
    MC_NS,
    XSI_NS,
    RELS_NS,
    OPC_RELS_NS,
    OPC_CONTENT_TYPES_NS,
    WML_NS,
    OMML_NS,
    DRAWINGML_NS,
    WP_NS,
    PIC_NS,
    DGM_NS,
    DSP_NS,
    CHART_NS,
    CHART_DRAWING_NS,
    LOCKED_CANVAS_NS,
    VML_NS,
    VML_WORD_NS,
    OLE_OFFICE_NS,
    W14_NS,
    W15_NS,
    W16_NS,
    W16SE_NS,
    W16CID_NS,
    W16CEX_NS,
    W16SDTDH_NS,
    W16DU_NS,
    WNE_NS,
    WP14_NS,
    WP15_NS,
    WPS_NS,
    WPG_NS,
    WPC_NS,
    A14_NS,
    A16_NS,
    C14_NS,
    C15_NS,
    C16R2_NS,
    CX_NS,
    CX1_NS,
    CX2_NS,
    CX3_NS,
    ASVG_NS,
    ADEC_NS,
    ROCX_EXT_NS,
    CP_NS,
    DC_NS,
    DCTERMS_NS,
    DCMITYPE_NS,
    APP_PROPS_NS,
    CUSTOM_PROPS_NS,
    VT_NS,
    BIB_NS,
    DS_NS,
    SHARED_TYPES_NS,
];

const WELL_KNOWN_PREFIX_URIS: &[(&str, &str)] = &[
    ("w", WML_NS),
    ("mc", MC_NS),
    ("r", RELS_NS),
    ("a", DRAWINGML_NS),
    ("wp", WP_NS),
    ("wp14", WP14_NS),
    ("wp15", WP15_NS),
    ("pic", PIC_NS),
    ("m", OMML_NS),
    ("v", VML_NS),
    ("w10", VML_WORD_NS),
    ("o", OLE_OFFICE_NS),
    ("wps", WPS_NS),
    ("wpg", WPG_NS),
    ("wpc", WPC_NS),
    ("w14", W14_NS),
    ("w15", W15_NS),
    ("w16", W16_NS),
    ("w16se", W16SE_NS),
    ("w16cid", W16CID_NS),
    ("w16cex", W16CEX_NS),
    ("w16sdtdh", W16SDTDH_NS),
    ("w16du", W16DU_NS),
    ("wne", WNE_NS),
    ("dgm", DGM_NS),
    ("dsp", DSP_NS),
    ("c", CHART_NS),
    ("cdr", CHART_DRAWING_NS),
    ("lc", LOCKED_CANVAS_NS),
    ("cx", CX_NS),
    ("cx1", CX1_NS),
    ("cx2", CX2_NS),
    ("cx3", CX3_NS),
    ("c14", C14_NS),
    ("c15", C15_NS),
    ("c16r2", C16R2_NS),
    ("asvg", ASVG_NS),
    ("adec", ADEC_NS),
    ("a14", A14_NS),
    ("a16", A16_NS),
    ("rocx", ROCX_EXT_NS),
    ("xsi", XSI_NS),
];

fn canonical_uri(uri: &str) -> &str {
    transitional_namespace_uri(uri).unwrap_or(uri)
}

fn well_known_prefix_uri(prefix: &str) -> Option<&'static str> {
    WELL_KNOWN_PREFIX_URIS
        .iter()
        .find(|(p, _)| *p == prefix)
        .map(|(_, uri)| *uri)
}

/// Returns `true` when `elem` is `<mc:AlternateContent>`.
#[must_use]
pub fn is_alternate_content(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Mc && elem.local_name.as_ref() == "AlternateContent"
}

/// Registry of XML namespace URIs understood by an MCE processor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MceContext {
    include_standard: bool,
    extra_understood: HashSet<String>,
    excluded: HashSet<String>,
}

impl Default for MceContext {
    fn default() -> Self {
        Self::standard()
    }
}

impl MceContext {
    /// Creates an [`MceContext`] recognizing all standard OOXML and Rocx-understood namespaces.
    #[must_use]
    pub fn standard() -> Self {
        Self {
            include_standard: true,
            extra_understood: HashSet::new(),
            excluded: HashSet::new(),
        }
    }

    /// Creates an [`MceContext`] with no understood namespaces beyond explicitly added entries.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            include_standard: false,
            extra_understood: HashSet::new(),
            excluded: HashSet::new(),
        }
    }

    /// Marks `uri` (normalized from Strict to Transitional when applicable) as understood.
    #[must_use]
    pub fn with_namespace(mut self, uri: impl Into<String>) -> Self {
        let raw = uri.into();
        let canonical = canonical_uri(&raw).to_owned();
        self.excluded.remove(&canonical);
        self.extra_understood.insert(canonical);
        self
    }

    /// Marks all namespace URIs in `uris` as understood.
    #[must_use]
    pub fn with_namespaces<I, S>(mut self, uris: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        for uri in uris {
            self = self.with_namespace(uri);
        }
        self
    }

    /// Excludes `uri` from the understood namespace set.
    #[must_use]
    pub fn without_namespace(mut self, uri: &str) -> Self {
        let canonical = canonical_uri(uri).to_owned();
        self.extra_understood.remove(&canonical);
        self.excluded.insert(canonical);
        self
    }

    /// Returns `true` when `uri` (or its Transitional equivalent) is understood.
    #[must_use]
    pub fn is_understood(&self, uri: &str) -> bool {
        if uri.is_empty() {
            return false;
        }
        let canonical = canonical_uri(uri);
        if self.excluded.contains(canonical) {
            return false;
        }
        (self.include_standard && STANDARD_UNDERSTOOD_NAMESPACES.contains(&canonical))
            || self.extra_understood.contains(canonical)
    }

    /// Returns `true` when `ns` is understood by this context.
    #[must_use]
    pub fn is_understood_ns(&self, ns: &XmlNamespace) -> bool {
        self.is_understood(ns.as_str())
    }

    /// Evaluates `<mc:AlternateContent>` and returns the first understood `<mc:Choice>`
    /// (matching all whitespace-delimited `@Requires` prefixes) or `<mc:Fallback>`.
    #[must_use]
    pub fn select_alternate_content<'a>(
        &self,
        ac: &'a OoxmlElement,
        scope: &MceScope,
    ) -> Option<&'a Arc<OoxmlElement>> {
        if !is_alternate_content(ac) {
            return None;
        }
        let ac_scope = scope.push_element(ac);
        let mut fallback: Option<&'a Arc<OoxmlElement>> = None;

        for child in &ac.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if ce.namespace != XmlNamespace::Mc {
                continue;
            }
            match ce.local_name.as_ref() {
                "Choice" if self.choice_is_understood(ce, ac_scope.as_ref()) => {
                    return Some(ce);
                }
                "Fallback" if fallback.is_none() => {
                    fallback = Some(ce);
                }
                _ => {}
            }
        }
        fallback
    }

    /// Returns a logical view over `nodes`, expanding `<mc:AlternateContent>` and unwrapping
    /// `mc:ProcessContent` ignored elements using default node budget [`MAX_MCE_NODES`].
    #[must_use]
    pub fn logical_children<'a>(
        &self,
        nodes: &'a [OoxmlNode],
        scope: &MceScope,
        depth: usize,
        max_depth: usize,
    ) -> LogicalChildren<'a> {
        self.logical_children_bounded(nodes, scope, depth, max_depth, MAX_MCE_NODES)
    }

    /// Returns a bounded logical view over `nodes` without mutating the underlying tree.
    #[must_use]
    pub fn logical_children_bounded<'a>(
        &self,
        nodes: &'a [OoxmlNode],
        scope: &MceScope,
        depth: usize,
        max_depth: usize,
        max_nodes: usize,
    ) -> LogicalChildren<'a> {
        if depth > max_depth || !self.needs_expansion(nodes, scope) {
            return LogicalChildren::Direct(nodes);
        }
        let mut out = Vec::with_capacity(nodes.len());
        let mut budget = max_nodes;
        self.expand_nodes(nodes, scope, depth, max_depth, &mut budget, &mut out);
        LogicalChildren::Expanded(out)
    }

    /// Expands a slice of element references with MCE branch selection and `ProcessContent`
    /// unwrapping using default node budget [`MAX_MCE_NODES`], pairing each resulting logical
    /// element with its resolved parent [`MceScope`].
    #[must_use]
    pub fn expand_element_slice<'a>(
        &self,
        elems: &[&'a OoxmlElement],
        scope: &MceScope,
        depth: usize,
        max_depth: usize,
    ) -> Vec<(&'a OoxmlElement, MceScope)> {
        self.expand_element_slice_bounded(elems, scope, depth, max_depth, MAX_MCE_NODES)
    }

    /// Bounded variant of [`Self::expand_element_slice`].
    #[must_use]
    pub fn expand_element_slice_bounded<'a>(
        &self,
        elems: &[&'a OoxmlElement],
        scope: &MceScope,
        depth: usize,
        max_depth: usize,
        max_nodes: usize,
    ) -> Vec<(&'a OoxmlElement, MceScope)> {
        let mut out = Vec::with_capacity(elems.len());
        if depth > max_depth {
            return out;
        }
        let mut budget = max_nodes;
        for &elem in elems {
            if budget == 0 {
                break;
            }
            budget -= 1;
            match self.classify_mce_element(elem, scope, depth, max_depth) {
                MceElementAction::Keep => out.push((elem, scope.clone())),
                MceElementAction::Drop => {}
                MceElementAction::Unwrap(children, inner_scope) => {
                    let mut expanded = Vec::new();
                    self.expand_nodes(
                        children,
                        &inner_scope,
                        depth + 1,
                        max_depth,
                        &mut budget,
                        &mut expanded,
                    );
                    for item in expanded {
                        if let Some(child_el) = item.node.as_element() {
                            out.push((child_el.as_ref(), item.scope));
                        }
                    }
                }
            }
        }
        out
    }

    /// Validates `mc:MustUnderstand` on all active elements in `part`.
    pub fn validate_part(
        &self,
        part: &OoxmlPart,
        limits: &ResourceLimits,
    ) -> Result<(), StoreError> {
        self.validate_element(&part.part_id, &part.root, limits)
    }

    /// Validates `mc:MustUnderstand` on active elements starting at `root`.
    pub fn validate_element(
        &self,
        part_id: &PartId,
        root: &OoxmlElement,
        limits: &ResourceLimits,
    ) -> Result<(), StoreError> {
        let base_scope = MceScope::new_rooted();
        let mut stack: Vec<(&OoxmlElement, MceScope, usize)> = vec![(root, base_scope, 0)];
        let mut visited = 0_usize;

        while let Some((elem, parent_scope, depth)) = stack.pop() {
            visited = visited.saturating_add(1);
            if visited > limits.max_xml_nodes {
                return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                    format!(
                        "MCE validation node count {visited} exceeds max_xml_nodes {}",
                        limits.max_xml_nodes
                    ),
                )));
            }
            if depth > limits.max_xml_depth {
                return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                    format!(
                        "MCE validation depth {depth} exceeds max_xml_depth {}",
                        limits.max_xml_depth
                    ),
                )));
            }
            self.visit_validation_frame(part_id, elem, &parent_scope, depth, &mut stack)?;
        }
        Ok(())
    }

    fn visit_validation_frame<'a>(
        &self,
        part_id: &PartId,
        elem: &'a OoxmlElement,
        parent_scope: &MceScope,
        depth: usize,
        stack: &mut Vec<(&'a OoxmlElement, MceScope, usize)>,
    ) -> Result<(), StoreError> {
        let elem_scope = parent_scope.push_element(elem);
        if is_alternate_content(elem) {
            self.check_must_understand_attrs(part_id, elem, elem_scope.as_ref())?;
            if let Some(branch) = self.select_alternate_content(elem, parent_scope) {
                stack.push((branch.as_ref(), elem_scope.into_owned(), depth + 1));
            }
            return Ok(());
        }
        if elem_scope.is_ignored_element(self, elem) {
            if elem_scope.is_process_content(elem) {
                push_child_elements_rev(&elem.children, elem_scope.as_ref(), depth + 1, stack);
            }
            return Ok(());
        }
        self.check_must_understand_attrs(part_id, elem, elem_scope.as_ref())?;
        push_child_elements_rev(&elem.children, elem_scope.as_ref(), depth + 1, stack);
        Ok(())
    }

    fn check_must_understand_attrs(
        &self,
        part_id: &PartId,
        elem: &OoxmlElement,
        scope: &MceScope,
    ) -> Result<(), StoreError> {
        for attr in &elem.attributes {
            if attr.namespace != XmlNamespace::Mc || attr.local_name.as_ref() != "MustUnderstand" {
                continue;
            }
            for prefix in attr.value.split_whitespace() {
                let ns = scope.resolve_prefix(Some(prefix)).ok_or_else(|| {
                    StoreError::Xml(format!(
                        "undeclared or invalid prefix `{prefix}` in MustUnderstand"
                    ))
                })?;
                if !self.is_understood_ns(ns) {
                    return Err(StoreError::UnsupportedMustUnderstandNamespace {
                        part: part_id.clone(),
                        prefix: prefix.to_owned(),
                        namespace: ns.as_str().to_owned(),
                    });
                }
            }
        }
        Ok(())
    }

    fn choice_is_understood(&self, choice: &OoxmlElement, ac_scope: &MceScope) -> bool {
        let choice_scope = ac_scope.push_element(choice);
        let Some(requires) = choice.attr(&XmlNamespace::None, "Requires") else {
            return false;
        };
        let mut has_token = false;
        for prefix in requires.split_whitespace() {
            has_token = true;
            if !self.prefix_is_understood(prefix, choice_scope.as_ref()) {
                return false;
            }
        }
        has_token
    }

    fn prefix_is_understood(&self, prefix: &str, scope: &MceScope) -> bool {
        if let Some(ns) = scope.resolve_prefix(Some(prefix)) {
            return *ns != XmlNamespace::None && self.is_understood_ns(ns);
        }
        if scope.is_rooted() {
            return false;
        }
        well_known_prefix_uri(prefix).is_some_and(|uri| self.is_understood(uri))
    }

    fn needs_expansion(&self, nodes: &[OoxmlNode], scope: &MceScope) -> bool {
        nodes.iter().any(|node| {
            let Some(elem) = node.as_element() else {
                return false;
            };
            is_alternate_content(elem)
                || (!self.is_understood_ns(&elem.namespace)
                    && scope.push_element(elem).is_ignorable_ns(&elem.namespace))
        })
    }

    fn expand_nodes<'a>(
        &self,
        nodes: &'a [OoxmlNode],
        scope: &MceScope,
        depth: usize,
        max_depth: usize,
        budget: &mut usize,
        out: &mut Vec<MceLogicalNode<'a>>,
    ) {
        if depth > max_depth {
            return;
        }
        for node in nodes {
            if *budget == 0 {
                return;
            }
            *budget -= 1;
            self.expand_single_node(node, scope, depth, max_depth, budget, out);
        }
    }

    fn classify_mce_element<'a>(
        &self,
        elem: &'a OoxmlElement,
        scope: &MceScope,
        depth: usize,
        max_depth: usize,
    ) -> MceElementAction<'a> {
        if is_alternate_content(elem) {
            if depth < max_depth
                && let Some(branch) = self.select_alternate_content(elem, scope)
            {
                let ac_scope = scope.push_element(elem);
                let branch_scope = ac_scope.push_element(branch).into_owned();
                return MceElementAction::Unwrap(&branch.children, branch_scope);
            }
            return MceElementAction::Drop;
        }
        if !self.is_understood_ns(&elem.namespace) {
            let elem_scope = scope.push_element(elem);
            if elem_scope.is_ignorable_ns(&elem.namespace) {
                if elem_scope.is_process_content(elem) && depth < max_depth {
                    return MceElementAction::Unwrap(&elem.children, elem_scope.into_owned());
                }
                return MceElementAction::Drop;
            }
        }
        MceElementAction::Keep
    }

    fn expand_single_node<'a>(
        &self,
        node: &'a OoxmlNode,
        scope: &MceScope,
        depth: usize,
        max_depth: usize,
        budget: &mut usize,
        out: &mut Vec<MceLogicalNode<'a>>,
    ) {
        let Some(elem) = node.as_element() else {
            out.push(MceLogicalNode {
                node,
                scope: scope.clone(),
            });
            return;
        };
        match self.classify_mce_element(elem, scope, depth, max_depth) {
            MceElementAction::Keep => out.push(MceLogicalNode {
                node,
                scope: scope.clone(),
            }),
            MceElementAction::Drop => {}
            MceElementAction::Unwrap(children, inner_scope) => {
                self.expand_nodes(children, &inner_scope, depth + 1, max_depth, budget, out);
            }
        }
    }
}

enum MceElementAction<'a> {
    Keep,
    Drop,
    Unwrap(&'a [OoxmlNode], MceScope),
}

fn push_child_elements_rev<'a>(
    children: &'a [OoxmlNode],
    scope: &MceScope,
    depth: usize,
    stack: &mut Vec<(&'a OoxmlElement, MceScope, usize)>,
) {
    for child in children.iter().rev() {
        if let Some(elem) = child.as_element() {
            stack.push((elem.as_ref(), scope.clone(), depth));
        }
    }
}

/// Validates `mc:MustUnderstand` on `part` against `ctx`.
pub fn validate_part_mce(
    part: &OoxmlPart,
    ctx: &MceContext,
    limits: &ResourceLimits,
) -> Result<(), StoreError> {
    ctx.validate_part(part, limits)
}

/// Convenience helper delegating to [`MceContext::select_alternate_content`].
#[must_use]
pub fn select_alternate_content_branch<'a>(
    ctx: &MceContext,
    ac: &'a OoxmlElement,
    scope: &MceScope,
) -> Option<&'a Arc<OoxmlElement>> {
    ctx.select_alternate_content(ac, scope)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MceScopeInner {
    is_rooted: bool,
    bindings: HashMap<String, XmlNamespace>,
    ignorable_uris: HashSet<String>,
    process_content: HashSet<(String, Option<String>)>,
}

impl Default for MceScopeInner {
    fn default() -> Self {
        Self::new(false)
    }
}

impl MceScopeInner {
    fn new(is_rooted: bool) -> Self {
        let mut bindings = HashMap::with_capacity(4);
        bindings.insert("xml".to_owned(), XmlNamespace::Xml);
        bindings.insert("xmlns".to_owned(), XmlNamespace::Xmlns);
        Self {
            is_rooted,
            bindings,
            ignorable_uris: HashSet::new(),
            process_content: HashSet::new(),
        }
    }

    fn resolve_prefix(&self, prefix: Option<&str>) -> Option<&XmlNamespace> {
        match prefix {
            None => Some(self.bindings.get("").unwrap_or(&XmlNamespace::None)),
            Some("xmlns") => None,
            Some(p) => self.bindings.get(p),
        }
    }

    fn apply_element(&mut self, elem: &OoxmlElement) {
        for binding in elem.namespace_bindings() {
            self.bindings
                .insert(binding.prefix.clone(), binding.namespace.clone());
        }
        for attr in &elem.attributes {
            if attr.namespace != XmlNamespace::Mc {
                continue;
            }
            match attr.local_name.as_ref() {
                "Ignorable" => self.apply_ignorable(&attr.value),
                "ProcessContent" => self.apply_process_content(&attr.value),
                _ => {}
            }
        }
    }

    fn apply_ignorable(&mut self, raw: &str) {
        for prefix in raw.split_whitespace() {
            if let Some(ns) = self.resolve_prefix(Some(prefix))
                && *ns != XmlNamespace::None
            {
                self.ignorable_uris
                    .insert(canonical_uri(ns.as_str()).to_owned());
            }
        }
    }

    fn apply_process_content(&mut self, raw: &str) {
        for token in raw.split_whitespace() {
            let Ok((prefix, local)) = split_mc_name_match_token(token) else {
                continue;
            };
            let Some(ns) = self.resolve_prefix(prefix) else {
                continue;
            };
            if *ns == XmlNamespace::None {
                continue;
            }
            let uri = canonical_uri(ns.as_str()).to_owned();
            let local_opt = (local != "*").then(|| local.to_owned());
            self.process_content.insert((uri, local_opt));
        }
    }
}

/// Active XML namespace + MCE attribute scope (`mc:Ignorable`, `mc:ProcessContent`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MceScope {
    inner: Arc<MceScopeInner>,
}

impl MceScope {
    /// Creates an empty unrooted scope (for mid-tree callers without access to `part.root`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(MceScopeInner::new(false)),
        }
    }

    /// Creates an empty rooted scope starting above a part root element.
    #[must_use]
    pub fn new_rooted() -> Self {
        Self {
            inner: Arc::new(MceScopeInner::new(true)),
        }
    }

    /// Builds a rooted scope initialized from a part's root element (`<w:document>`, `<w:hdr>`, etc.).
    #[must_use]
    pub fn from_root(root: &OoxmlElement) -> Self {
        let mut inner = MceScopeInner::new(true);
        inner.apply_element(root);
        Self {
            inner: Arc::new(inner),
        }
    }

    /// Builds a rooted scope initialized from `part.root`.
    #[must_use]
    pub fn from_part(part: &OoxmlPart) -> Self {
        Self::from_root(&part.root)
    }

    /// Builds a scope seeded from `part.root` and its direct `<w:body>` child (if present),
    /// or [`Self::new`] when `part` is `None`.
    #[must_use]
    pub fn from_part_body(part: Option<&OoxmlPart>) -> Self {
        let Some(p) = part else {
            return Self::new();
        };
        let scope = Self::from_root(&p.root);
        let Some(body) = p
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
        else {
            return scope;
        };
        scope.push_element(body).into_owned()
    }

    /// Builds a scope for walking `container` inside `part`, seeding from `part.root` (and
    /// direct `w:body` when distinct) if `part` is `Some`, or unrooted from `container` if `None`.
    #[must_use]
    pub fn from_part_and_container(part: Option<&OoxmlPart>, container: &OoxmlElement) -> Self {
        let Some(p) = part else {
            return Self::new().push_element(container).into_owned();
        };
        let root_ref = p.root.as_ref();
        if std::ptr::eq(container, root_ref) {
            return Self::from_root(root_ref);
        }
        let body = root_ref
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"));
        let body_scope = Self::from_part_body(part);
        if body.is_some_and(|b| std::ptr::eq(container, b.as_ref())) {
            return body_scope;
        }
        body_scope.push_element(container).into_owned()
    }

    /// Returns `true` when this scope originated from a part root element.
    #[must_use]
    pub fn is_rooted(&self) -> bool {
        self.inner.is_rooted
    }

    /// Resolves `prefix` (`None` = default namespace) to its active [`XmlNamespace`].
    #[must_use]
    pub fn resolve_prefix(&self, prefix: Option<&str>) -> Option<&XmlNamespace> {
        self.inner.resolve_prefix(prefix)
    }

    /// Returns a child scope with `elem`'s namespace declarations and MCE attributes applied.
    ///
    /// Zero-allocation (`Cow::Borrowed`) when `elem` declares neither `xmlns` bindings nor `mc:*`
    /// attributes.
    #[must_use]
    pub fn push_element(&self, elem: &OoxmlElement) -> Cow<'_, Self> {
        let has_mc_attr = elem
            .attributes
            .iter()
            .any(|a| a.namespace == XmlNamespace::Mc);
        if elem.namespace_bindings().is_empty() && !has_mc_attr {
            return Cow::Borrowed(self);
        }
        let mut next = (*self.inner).clone();
        next.apply_element(elem);
        Cow::Owned(Self {
            inner: Arc::new(next),
        })
    }

    /// Returns `true` when `ns` is listed in an active `mc:Ignorable` attribute.
    #[must_use]
    pub fn is_ignorable_ns(&self, ns: &XmlNamespace) -> bool {
        if *ns == XmlNamespace::None {
            return false;
        }
        self.inner
            .ignorable_uris
            .contains(canonical_uri(ns.as_str()))
    }

    /// Returns `true` when `elem` matches an active `mc:ProcessContent` name or `prefix:*` rule.
    #[must_use]
    pub fn is_process_content(&self, elem: &OoxmlElement) -> bool {
        if elem.namespace == XmlNamespace::None || self.inner.process_content.is_empty() {
            return false;
        }
        let uri = canonical_uri(elem.namespace.as_str());
        self.inner
            .process_content
            .iter()
            .any(|(rule_uri, rule_local)| {
                rule_uri == uri
                    && rule_local
                        .as_deref()
                        .is_none_or(|local| local == elem.local_name.as_ref())
            })
    }

    /// Returns `true` when `elem` is in an `mc:Ignorable` namespace not understood by `ctx`.
    #[must_use]
    pub fn is_ignored_element(&self, ctx: &MceContext, elem: &OoxmlElement) -> bool {
        !ctx.is_understood_ns(&elem.namespace) && self.is_ignorable_ns(&elem.namespace)
    }

    /// Returns `true` when `elem` is ignored by `ctx` and matched by `mc:ProcessContent`.
    #[must_use]
    pub fn should_unwrap_element(&self, ctx: &MceContext, elem: &OoxmlElement) -> bool {
        self.is_ignored_element(ctx, elem) && self.is_process_content(elem)
    }
}

/// Owned entry produced when MCE expansion unwraps or selects branches.
#[derive(Debug, Clone)]
pub struct MceLogicalNode<'a> {
    /// Logical child node.
    pub node: &'a OoxmlNode,
    /// Active MCE scope at `node`'s effective parent.
    pub scope: MceScope,
}

/// Borrowed view entry yielded when iterating [`LogicalChildren`].
#[derive(Debug, Clone, Copy)]
pub struct MceLogicalItem<'a, 's> {
    /// Logical child node (retains the original slice lifetime `'a`).
    pub node: &'a OoxmlNode,
    /// Active MCE scope at `node`'s effective parent.
    pub scope: &'s MceScope,
}

/// Zero-allocation fast-path / expanded logical children container.
#[derive(Debug, Clone)]
pub enum LogicalChildren<'a> {
    /// No MCE expansion was needed; points directly at the element's slice.
    Direct(&'a [OoxmlNode]),
    /// Expanded logical sequence (selected `AlternateContent` branches and unwrapped `ProcessContent`).
    Expanded(Vec<MceLogicalNode<'a>>),
}

impl<'a> LogicalChildren<'a> {
    /// Returns `true` when there are no logical child nodes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Direct(nodes) => nodes.is_empty(),
            Self::Expanded(nodes) => nodes.is_empty(),
        }
    }

    /// Iterates logical child nodes paired with their parent [`MceScope`].
    #[must_use]
    pub fn iter<'s>(&'s self, base_scope: &'s MceScope) -> LogicalChildrenIter<'a, 's> {
        match self {
            Self::Direct(nodes) => LogicalChildrenIter::Direct {
                iter: nodes.iter(),
                scope: base_scope,
            },
            Self::Expanded(nodes) => LogicalChildrenIter::Expanded { iter: nodes.iter() },
        }
    }
}

/// Iterator over [`LogicalChildren`].
pub enum LogicalChildrenIter<'a, 's> {
    Direct {
        iter: std::slice::Iter<'a, OoxmlNode>,
        scope: &'s MceScope,
    },
    Expanded {
        iter: std::slice::Iter<'s, MceLogicalNode<'a>>,
    },
}

impl<'a, 's> Iterator for LogicalChildrenIter<'a, 's> {
    type Item = MceLogicalItem<'a, 's>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Direct { iter, scope } => iter
                .next()
                .map(|node| MceLogicalItem { node, scope }),
            Self::Expanded { iter } => iter.next().map(|item| MceLogicalItem {
                node: item.node,
                scope: &item.scope,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};

    use super::{MAX_MCE_DEPTH, MceContext, MceScope, is_alternate_content, validate_part_mce};
    use crate::errors::{StoreError, WarningCollector};
    use crate::namespaces::{
        ADEC_NS, ASVG_NS, CHART_NS, CX_NS, DGM_NS, DRAWINGML_NS, MC_NS, OMML_NS, PIC_NS, RELS_NS,
        ROCX_EXT_NS, VML_NS, W14_NS, W15_NS, W16_NS, W16CEX_NS, W16CID_NS, W16DU_NS, W16SDTDH_NS,
        W16SE_NS, WML_NS, WP_NS, WP14_NS, WP15_NS, WPC_NS, WPG_NS, WPS_NS, XML_NS, XSI_NS,
    };
    use crate::package::OoxmlPackage;
    use crate::serialize::serialize_ooxml_part;
    use crate::tree::{OoxmlNode, OoxmlPart, build_ooxml_part};
    use crate::xml::read_xml_bounded;

    const DOC_CT: &str =
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";

    fn build_part(xml: &str) -> OoxmlPart {
        let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("parse xml");
        let mut warnings = WarningCollector::new(64);
        build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            DOC_CT,
            &raw,
            &mut warnings,
        )
        .expect("build part")
    }

    fn collect_text_logical(
        ctx: &MceContext,
        elem: &crate::tree::OoxmlElement,
        scope: &MceScope,
        depth: usize,
        out: &mut String,
    ) {
        if depth > MAX_MCE_DEPTH {
            return;
        }
        let child_scope = scope.push_element(elem);
        let logical = ctx.logical_children(&elem.children, child_scope.as_ref(), depth, 32);
        for item in logical.iter(child_scope.as_ref()) {
            match item.node {
                OoxmlNode::Text(t) if elem.is_wml("t") => out.push_str(&t.value),
                OoxmlNode::Text(_) => {}
                OoxmlNode::Element(ce) => {
                    collect_text_logical(ctx, ce, item.scope, depth + 1, out);
                }
            }
        }
    }

    #[test]
    fn standard_registry_recognizes_word_and_ooxml_namespaces() {
        let ctx = MceContext::standard();
        for uri in [
            XML_NS,
            MC_NS,
            XSI_NS,
            RELS_NS,
            WML_NS,
            OMML_NS,
            DRAWINGML_NS,
            WP_NS,
            WP14_NS,
            WP15_NS,
            WPS_NS,
            WPG_NS,
            WPC_NS,
            PIC_NS,
            VML_NS,
            W14_NS,
            W15_NS,
            W16_NS,
            W16SE_NS,
            W16CID_NS,
            W16CEX_NS,
            W16SDTDH_NS,
            W16DU_NS,
            DGM_NS,
            CHART_NS,
            CX_NS,
            ASVG_NS,
            ADEC_NS,
            ROCX_EXT_NS,
        ] {
            assert!(ctx.is_understood(uri), "expected understood: {uri}");
        }
        // Strict URIs map to Transitional and are also understood.
        assert!(ctx.is_understood("http://purl.oclc.org/ooxml/wordprocessingml/main"));
        assert!(!ctx.is_understood(""));
        assert!(!ctx.is_understood("urn:example:unsupported"));

        let empty = MceContext::empty().with_namespace("urn:custom:ext");
        assert!(!empty.is_understood(WML_NS));
        assert!(empty.is_understood("urn:custom:ext"));

        let without_wps = MceContext::standard().without_namespace(WPS_NS);
        assert!(!without_wps.is_understood(WPS_NS));
        assert!(without_wps.is_understood(WML_NS));
    }

    #[test]
    fn evaluates_multiple_choice_branches_and_nested_alternate_content() {
        let part = build_part(&format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:wps="{WPS_NS}" xmlns:w14="{W14_NS}" xmlns:ext="urn:example:unknown">
              <w:body>
                <w:p>
                  <mc:AlternateContent>
                    <mc:Choice Requires="ext"><w:r><w:t>FirstUnknown</w:t></w:r></mc:Choice>
                    <mc:Choice Requires="wps ext"><w:r><w:t>MixedUnknown</w:t></w:r></mc:Choice>
                    <mc:Choice Requires="wps w14">
                      <mc:AlternateContent>
                        <mc:Choice Requires="ext"><w:r><w:t>InnerUnknown</w:t></w:r></mc:Choice>
                        <mc:Fallback><w:r><w:t>NestedFallbackChosen</w:t></w:r></mc:Fallback>
                      </mc:AlternateContent>
                    </mc:Choice>
                    <mc:Choice Requires="w14"><w:r><w:t>FourthChoiceIgnored</w:t></w:r></mc:Choice>
                    <mc:Fallback><w:r><w:t>OuterFallback</w:t></w:r></mc:Fallback>
                  </mc:AlternateContent>
                </w:p>
              </w:body>
            </w:document>"#
        ));

        let ctx = MceContext::standard();
        let root_scope = MceScope::new_rooted();
        let mut text = String::new();
        collect_text_logical(&ctx, &part.root, &root_scope, 0, &mut text);
        assert_eq!(text, "NestedFallbackChosen");

        // Lossless tree keeps all Choice branches and Fallback intact.
        let serialized = String::from_utf8(serialize_ooxml_part(&part).expect("serialize")).unwrap();
        assert!(serialized.contains("FirstUnknown"));
        assert!(serialized.contains("MixedUnknown"));
        assert!(serialized.contains("NestedFallbackChosen"));
        assert!(serialized.contains("OuterFallback"));
    }

    #[test]
    fn process_content_unwraps_wildcard_and_qualified_names_losslessly() {
        let part = build_part(&format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:ext="urn:example:ext1" xmlns:other="urn:example:ext2"
              mc:Ignorable="ext other"
              mc:ProcessContent="ext:* other:keep">
              <w:body>
                <w:p>
                  <ext:outer><ext:inner><w:r><w:t>Wildcard</w:t></w:r></ext:inner></ext:outer>
                  <other:keep><w:r><w:t>Qualified</w:t></w:r><other:drop><w:r><w:t>Hidden</w:t></w:r></other:drop></other:keep>
                  <other:skip><w:r><w:t>Skipped</w:t></w:r></other:skip>
                </w:p>
              </w:body>
            </w:document>"#
        ));

        let ctx = MceContext::standard();
        let root_scope = MceScope::new_rooted();
        let mut text = String::new();
        collect_text_logical(&ctx, &part.root, &root_scope, 0, &mut text);
        assert_eq!(text, "WildcardQualified");

        // Round-trip through serialize -> parse preserves mc:ProcessContent wildcard and tree.
        let xml_bytes = serialize_ooxml_part(&part).expect("serialize");
        let xml_str = String::from_utf8(xml_bytes.clone()).unwrap();
        assert!(xml_str.contains("ext:*") || xml_str.contains(":*"));
        assert!(xml_str.contains("Skipped"));

        let raw = read_xml_bounded(&xml_bytes, &ResourceLimits::DEFAULT).expect("reparse");
        let mut warnings = WarningCollector::new(64);
        let reparsed = build_ooxml_part(part.part_id.clone(), DOC_CT, &raw, &mut warnings)
            .expect("rebuild");
        let mut text_after = String::new();
        collect_text_logical(&ctx, &reparsed.root, &root_scope, 0, &mut text_after);
        assert_eq!(text_after, "WildcardQualified");
    }

    #[test]
    fn must_understand_rejects_unknown_and_allows_known_or_unselected() {
        let ctx = MceContext::standard();

        let known_part = build_part(&format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" mc:MustUnderstand="w14"><w:body><w:p/></w:body></w:document>"#
        ));
        validate_part_mce(&known_part, &ctx, &ResourceLimits::DEFAULT)
            .expect("understood MustUnderstand passes");

        let unknown_part = build_part(&format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:ext="urn:example:unknown" mc:MustUnderstand="ext"><w:body><w:p/></w:body></w:document>"#
        ));
        let err = validate_part_mce(&unknown_part, &ctx, &ResourceLimits::DEFAULT)
            .expect_err("unknown MustUnderstand must fail");
        assert!(matches!(
            err,
            StoreError::UnsupportedMustUnderstandNamespace {
                ref prefix,
                ref namespace,
                ..
            } if prefix == "ext" && namespace == "urn:example:unknown"
        ));

        // Unselected Choice containing MustUnderstand for an unknown namespace does not fail.
        let unselected_part = build_part(&format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:ext="urn:example:unknown">
              <w:body><w:p>
                <mc:AlternateContent>
                  <mc:Choice Requires="ext"><w:r mc:MustUnderstand="ext"><w:t>Skip</w:t></w:r></mc:Choice>
                  <mc:Fallback><w:r><w:t>Use</w:t></w:r></mc:Fallback>
                </mc:AlternateContent>
              </w:p></w:body>
            </w:document>"#
        ));
        validate_part_mce(&unselected_part, &ctx, &ResourceLimits::DEFAULT)
            .expect("unselected Choice MustUnderstand must not reject");

        // Undeclared prefix in MustUnderstand fails at parse/classify time.
        let raw_undeclared = read_xml_bounded(
            format!(
                r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" mc:MustUnderstand="missing"><w:body/></w:document>"#
            )
            .as_bytes(),
            &ResourceLimits::DEFAULT,
        )
        .expect("raw xml");
        let mut warnings = WarningCollector::new(16);
        let undeclared_err = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            DOC_CT,
            &raw_undeclared,
            &mut warnings,
        )
        .expect_err("undeclared MustUnderstand fails");
        assert!(matches!(undeclared_err, StoreError::Xml(_)));
    }

    #[test]
    fn is_alternate_content_and_from_part_and_container_helpers_work() {
        let part = build_part(&format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:wps="{WPS_NS}">
              <w:body>
                <w:p>
                  <mc:AlternateContent>
                    <mc:Choice Requires="wps"><w:r><w:t>Ok</w:t></w:r></mc:Choice>
                  </mc:AlternateContent>
                </w:p>
              </w:body>
            </w:document>"#
        ));
        let body = part.root.children[0].as_element().unwrap();
        let para = body.children[0].as_element().unwrap();
        let ac = para.children[0].as_element().unwrap();
        assert!(is_alternate_content(ac));
        assert!(!is_alternate_content(para));

        let ctx = MceContext::standard();
        let scope = MceScope::from_part_and_container(Some(&part), para);
        assert!(scope.is_rooted());
        let branch = ctx.select_alternate_content(ac, &scope).expect("choice");
        assert_eq!(branch.local_name.as_ref(), "Choice");

        // Unrooted scope falls back to well-known prefixes.
        let unrooted = MceScope::from_part_and_container(None, para);
        assert!(!unrooted.is_rooted());
        let branch2 = ctx.select_alternate_content(ac, &unrooted).expect("choice");
        assert_eq!(branch2.local_name.as_ref(), "Choice");

        // Blank package round-trip smoke check.
        let blank = OoxmlPackage::new_blank();
        let bytes = blank.to_bytes().expect("to_bytes");
        let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("from_bytes");
        assert_eq!(reloaded.main_part_id(), blank.main_part_id());
    }

    #[test]
    fn logical_children_respects_depth_and_node_budgets_and_missing_requires() {
        let part = build_part(&format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:ext="urn:example:ext"
              mc:Ignorable="ext" mc:ProcessContent="ext:*">
              <w:body>
                <w:p>
                  <mc:AlternateContent>
                    <mc:Choice><w:r><w:t>MissingRequires</w:t></w:r></mc:Choice>
                    <mc:Choice Requires=""><w:r><w:t>EmptyRequires</w:t></w:r></mc:Choice>
                    <mc:Fallback><w:r><w:t>UsedFallback</w:t></w:r></mc:Fallback>
                  </mc:AlternateContent>
                  <ext:wrap><w:r><w:t>Unwrapped</w:t></w:r></ext:wrap>
                </w:p>
              </w:body>
            </w:document>"#
        ));
        let ctx = MceContext::standard();
        let body = part.root.children[0].as_element().unwrap();
        let para = body.children[0].as_element().unwrap();
        let scope = MceScope::from_part_and_container(Some(&part), para);

        let ac = para.children[0].as_element().unwrap();
        let chosen = ctx.select_alternate_content(ac, &scope).expect("fallback");
        assert_eq!(chosen.local_name.as_ref(), "Fallback");
        assert!(ctx.select_alternate_content(para, &scope).is_none());

        let wrap = para.children[1].as_element().unwrap();
        assert!(scope.is_ignored_element(&ctx, wrap));
        assert!(scope.should_unwrap_element(&ctx, wrap));

        // Tight depth budget drops expansion cleanly.
        let capped_depth = ctx.logical_children(&para.children, &scope, 33, 32);
        assert_eq!(capped_depth.iter(&scope).count(), para.children.len());

        // Tight node budget stops expansion cleanly without panic.
        let capped_nodes = ctx.logical_children_bounded(&para.children, &scope, 0, 32, 1);
        assert!(capped_nodes.iter(&scope).count() <= 1);

        // Tight ResourceLimits on validate_part_mce triggers ResourceLimitExceeded.
        let tiny_limits = ResourceLimits {
            max_xml_nodes: 2,
            ..ResourceLimits::DEFAULT
        };
        let limit_err = validate_part_mce(&part, &ctx, &tiny_limits).expect_err("node limit");
        assert!(matches!(limit_err, StoreError::Contract(_)));
    }

    #[test]
    fn expand_element_slice_and_from_part_body_preserve_branch_and_wrapper_scopes() {
        let part = build_part(&format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}">
              <w:body xmlns:ext="urn:example:body-ext" mc:Ignorable="ext" mc:ProcessContent="ext:*">
                <ext:wrap xmlns:inner="urn:example:inner" mc:Ignorable="inner" mc:ProcessContent="inner:*">
                  <mc:AlternateContent xmlns:ac="urn:example:ac" mc:Ignorable="ac">
                    <mc:Choice Requires="w">
                      <inner:box><w:p><w:r><w:t>Inside</w:t></w:r></w:p></inner:box>
                    </mc:Choice>
                  </mc:AlternateContent>
                </ext:wrap>
              </w:body>
            </w:document>"#
        ));
        let body = part.root.children[0].as_element().unwrap();
        let body_scope = MceScope::from_part_body(Some(&part));
        assert!(body_scope.is_rooted());
        assert!(body_scope.resolve_prefix(Some("ext")).is_some());

        let elems: Vec<&crate::OoxmlElement> = body
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(std::convert::AsRef::as_ref)
            .collect();
        let ctx = MceContext::standard();
        let expanded = ctx.expand_element_slice(&elems, &body_scope, 0, MAX_MCE_DEPTH);
        assert_eq!(expanded.len(), 1);
        let (para, para_scope) = &expanded[0];
        assert_eq!(para.local_name.as_ref(), "p");
        assert!(para_scope.resolve_prefix(Some("ext")).is_some());
        assert!(para_scope.resolve_prefix(Some("inner")).is_some());
        assert!(para_scope.is_ignorable_ns(&crate::XmlNamespace::from_uri("urn:example:ac")));
    }
}
