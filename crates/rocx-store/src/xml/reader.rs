use std::collections::HashSet;
use std::io::{Cursor, ErrorKind, Read};
use std::mem::size_of;
use std::sync::Arc;

use quick_xml::XmlVersion;
use quick_xml::encoding::DecodingReader;
use quick_xml::errors::{Error as QuickXmlError, IllFormedError, SyntaxError};
use quick_xml::escape::EscapeError;
use quick_xml::events::{BytesDecl, BytesRef, BytesStart, Event};
use quick_xml::reader::Reader;
use rocx_contracts::{EngineError, ResourceLimits};
use serde::{Deserialize, Serialize};

use crate::errors::StoreError;
use crate::namespaces::{XML_NS, XMLNS_NS, XmlNamespace, is_strict_namespace_uri};
use crate::xml_util::{is_valid_xml_text, is_xml_ncname};

const MAX_DECL_PREFIX_POS: u64 = 60;

/// Namespace declaration authored on an XML element (`xmlns` or `xmlns:prefix`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamespaceBinding {
    /// Declared prefix (`""` for default namespace `xmlns="..."`).
    pub prefix: String,
    /// Resolved namespace URI (`XmlNamespace::None` for `xmlns=""`).
    pub namespace: XmlNamespace,
}

/// Unescaped, namespace-resolved XML attribute on a [`RawXmlElement`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawXmlAttr {
    /// Resolved namespace URI (`XmlNamespace::None` when unprefixed).
    pub namespace: XmlNamespace,
    /// Local attribute name without prefix.
    pub local_name: Arc<str>,
    /// Authored prefix (`None` when unprefixed).
    pub prefix: Option<Arc<str>>,
    /// Unescaped and XML 1.0 normalized attribute value.
    pub value: Box<str>,
}

/// Namespace-resolved raw XML element at the trust boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawXmlElement {
    /// Resolved element namespace.
    pub namespace: XmlNamespace,
    /// Local element name without prefix.
    pub local_name: Arc<str>,
    /// Authored prefix (`None` when unprefixed).
    pub prefix: Option<Arc<str>>,
    /// Namespace declarations authored on this element.
    pub namespace_bindings: Vec<NamespaceBinding>,
    /// Non-`xmlns` attributes in authored order.
    pub attributes: Vec<RawXmlAttr>,
    /// Ordered child elements and coalesced text nodes.
    pub children: Vec<RawXmlNode>,
}

/// Node in a parsed [`RawXmlElement`] tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawXmlNode {
    /// Child XML element.
    Element(RawXmlElement),
    /// Coalesced XML text / CDATA node.
    Text(Box<str>),
}

struct ParseState<'a> {
    limits: &'a ResourceLimits,
    ns_stack: Vec<Vec<NamespaceBinding>>,
    stack: Vec<RawXmlElement>,
    root: Option<RawXmlElement>,
    pending_text: String,
    saw_decl: bool,
    saw_prolog_markup: bool,
    saw_strict_namespace: bool,
    node_count: usize,
    text_chars: usize,
    estimated_bytes: usize,
}

impl<'a> ParseState<'a> {
    fn new(limits: &'a ResourceLimits) -> Self {
        Self {
            limits,
            ns_stack: Vec::new(),
            stack: Vec::new(),
            root: None,
            pending_text: String::new(),
            saw_decl: false,
            saw_prolog_markup: false,
            saw_strict_namespace: false,
            node_count: 0,
            text_chars: 0,
            estimated_bytes: 0,
        }
    }

    fn check_peak_memory(&self, extra_bytes: usize) -> Result<(), StoreError> {
        let peak = self.estimated_bytes.saturating_add(extra_bytes);
        if peak > self.limits.max_memory_bytes {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!(
                    "XML working memory {} exceeds max_memory_bytes {}",
                    peak, self.limits.max_memory_bytes
                ),
            )));
        }
        Ok(())
    }

    fn charge_memory(&mut self, bytes: usize) -> Result<(), StoreError> {
        self.estimated_bytes = self.estimated_bytes.saturating_add(bytes);
        self.check_peak_memory(0)
    }

    fn charge_node(&mut self, bytes: usize) -> Result<(), StoreError> {
        self.node_count = self.node_count.saturating_add(1);
        if self.node_count > self.limits.max_xml_nodes {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!(
                    "XML node count {} exceeds max_xml_nodes {}",
                    self.node_count, self.limits.max_xml_nodes
                ),
            )));
        }
        self.charge_memory(bytes)
    }

    fn push_text_chunk(&mut self, text: &str) -> Result<(), StoreError> {
        if !is_valid_xml_text(text) {
            return Err(StoreError::InvalidXmlText(
                "XML text contains characters forbidden in XML 1.0".to_owned(),
            ));
        }
        if self.stack.is_empty() {
            if !text
                .bytes()
                .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            {
                return Err(StoreError::Xml(
                    "non-whitespace character data outside root XML element".to_owned(),
                ));
            }
            if !text.is_empty() {
                self.saw_prolog_markup = true;
            }
            return Ok(());
        }

        let chars = text.chars().count();
        self.text_chars = self.text_chars.saturating_add(chars);
        if self.text_chars > self.limits.max_text_chars {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!(
                    "XML text char count {} exceeds max_text_chars {}",
                    self.text_chars, self.limits.max_text_chars
                ),
            )));
        }
        self.charge_memory(text.len())?;
        self.pending_text.push_str(text);
        Ok(())
    }

    fn push_general_ref(&mut self, r: &BytesRef<'_>) -> Result<(), StoreError> {
        let name: &str = r;
        let ch = match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ if r.is_char_ref() => {
                let resolved = r
                    .resolve_char_ref()
                    .map_err(|e| StoreError::Xml(e.to_string()))?
                    .ok_or(StoreError::EntityForbidden)?;
                let mut utf8 = [0u8; 4];
                let encoded = resolved.encode_utf8(&mut utf8);
                if !is_valid_xml_text(encoded) {
                    return Err(StoreError::InvalidXmlText(format!(
                        "character reference U+{:04X} is forbidden in XML 1.0",
                        resolved as u32
                    )));
                }
                resolved
            }
            _ => return Err(StoreError::EntityForbidden),
        };

        let mut utf8 = [0u8; 4];
        self.push_text_chunk(ch.encode_utf8(&mut utf8))
    }

    fn flush_pending_text(&mut self) -> Result<(), StoreError> {
        if self.pending_text.is_empty() {
            return Ok(());
        }
        let text = std::mem::take(&mut self.pending_text).into_boxed_str();
        self.charge_node(size_of::<RawXmlNode>())?;
        let Some(parent) = self.stack.last_mut() else {
            return Err(StoreError::Xml(
                "character data outside root XML element".to_owned(),
            ));
        };
        parent.children.push(RawXmlNode::Text(text));
        Ok(())
    }

    fn open_element(&mut self, tag: &BytesStart<'_>, is_empty: bool) -> Result<(), StoreError> {
        self.flush_pending_text()?;
        if self.stack.is_empty() && self.root.is_some() {
            return Err(StoreError::Xml(
                "document contains multiple root XML elements".to_owned(),
            ));
        }

        let next_depth = self.stack.len().saturating_add(1);
        if next_depth > self.limits.max_xml_depth {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!(
                    "XML element depth {} exceeds max_xml_depth {}",
                    next_depth, self.limits.max_xml_depth
                ),
            )));
        }
        self.saw_prolog_markup = true;

        let elem = build_raw_element(self, tag)?;

        if is_empty {
            self.ns_stack.pop();
            self.attach_completed(elem)?;
        } else {
            self.stack.push(elem);
        }
        Ok(())
    }

    fn close_element(&mut self) -> Result<(), StoreError> {
        self.flush_pending_text()?;
        self.ns_stack.pop();
        let Some(elem) = self.stack.pop() else {
            return Err(StoreError::Xml("unmatched XML closing tag".to_owned()));
        };
        self.attach_completed(elem)
    }

    fn attach_completed(&mut self, elem: RawXmlElement) -> Result<(), StoreError> {
        if let Some(parent) = self.stack.last_mut() {
            parent.children.push(RawXmlNode::Element(elem));
            return Ok(());
        }
        if self.root.is_some() {
            return Err(StoreError::Xml(
                "document contains multiple root XML elements".to_owned(),
            ));
        }
        self.root = Some(elem);
        Ok(())
    }

    fn handle_decl(
        &mut self,
        decl: &BytesDecl<'_>,
        reader: &mut Reader<DecodingReader<Cursor<&[u8]>>>,
    ) -> Result<(), StoreError> {
        if self.saw_decl || self.saw_prolog_markup || self.root.is_some() || !self.stack.is_empty()
        {
            return Err(StoreError::Xml(
                "misplaced or duplicate XML declaration".to_owned(),
            ));
        }
        self.saw_decl = true;

        let version = decl
            .version()
            .map_err(|e| StoreError::Xml(format!("invalid XML declaration version: {e}")))?;
        if version.as_ref() != "1.0" {
            return Err(StoreError::Xml(format!(
                "unsupported XML version `{version}`"
            )));
        }

        if let Some(enc_res) = decl.encoding() {
            let enc_name = enc_res.map_err(|e| StoreError::Encoding(e.to_string()))?;
            let Some(declared) = decl.encoder() else {
                return Err(StoreError::Encoding(format!(
                    "unsupported XML encoding `{enc_name}`"
                )));
            };
            let current = reader.get_ref().encoding();
            let is_utf16_stream = matches!(current.name(), "UTF-16LE" | "UTF-16BE");
            let declared_is_utf16 = matches!(declared.name(), "UTF-16LE" | "UTF-16BE");

            if is_utf16_stream {
                if enc_name.eq_ignore_ascii_case("utf-16") || declared == current {
                    return Ok(());
                }
                return Err(StoreError::Encoding(format!(
                    "declared XML encoding `{enc_name}` conflicts with UTF-16 byte stream"
                )));
            }
            if declared_is_utf16 {
                return Err(StoreError::Encoding(
                    "declared UTF-16 encoding without UTF-16 byte stream".to_owned(),
                ));
            }
            if declared != current {
                if reader.buffer_position() <= MAX_DECL_PREFIX_POS {
                    reader.get_mut().set_encoding(declared);
                } else {
                    return Err(StoreError::Encoding(
                        "XML declaration exceeds encoding prefix window".to_owned(),
                    ));
                }
            }
        }
        Ok(())
    }
}

fn split_qname(qname: &str) -> Result<(Option<&str>, &str), StoreError> {
    if let Some((prefix, local)) = qname.split_once(':') {
        if local.contains(':') || !is_xml_ncname(prefix) || !is_xml_ncname(local) {
            return Err(StoreError::Xml(format!("invalid XML QName `{qname}`")));
        }
        return Ok((Some(prefix), local));
    }
    if !is_xml_ncname(qname) {
        return Err(StoreError::Xml(format!("invalid XML name `{qname}`")));
    }
    Ok((None, qname))
}

fn resolve_prefix(
    ns_stack: &[Vec<NamespaceBinding>],
    prefix: Option<&str>,
) -> Result<XmlNamespace, StoreError> {
    match prefix {
        None => {
            for scope in ns_stack.iter().rev() {
                if let Some(binding) = scope.iter().find(|b| b.prefix.is_empty()) {
                    return Ok(binding.namespace.clone());
                }
            }
            Ok(XmlNamespace::None)
        }
        Some("xml") => Ok(XmlNamespace::Xml),
        Some("xmlns") => Err(StoreError::Xml(
            "`xmlns` prefix cannot be used on elements or attributes".to_owned(),
        )),
        Some(p) => {
            for scope in ns_stack.iter().rev() {
                if let Some(binding) = scope.iter().find(|b| b.prefix == p) {
                    return Ok(binding.namespace.clone());
                }
            }
            Err(StoreError::Xml(format!(
                "undeclared XML namespace prefix `{p}`"
            )))
        }
    }
}

fn validate_xmlns_binding(prefix: Option<&str>, uri: &str) -> Result<XmlNamespace, StoreError> {
    let Some(prefix) = prefix else {
        if uri == XML_NS || uri == XMLNS_NS {
            return Err(StoreError::Xml(
                "cannot bind default namespace to reserved XML/XMLNS URI".to_owned(),
            ));
        }
        return Ok(XmlNamespace::from_uri(uri));
    };
    if prefix.is_empty() || !is_xml_ncname(prefix) || prefix == "xmlns" {
        return Err(StoreError::Xml(format!(
            "invalid namespace declaration prefix `{prefix}`"
        )));
    }
    if uri.is_empty() {
        return Err(StoreError::Xml(format!(
            "prefixed namespace `xmlns:{prefix}` cannot bind to empty URI in XML 1.0"
        )));
    }
    if prefix == "xml" && uri != XML_NS {
        return Err(StoreError::Xml(
            "`xml` prefix can only bind to standard XML namespace".to_owned(),
        ));
    }
    if prefix != "xml" && (uri == XML_NS || uri == XMLNS_NS) {
        return Err(StoreError::Xml(format!(
            "prefix `{prefix}` cannot bind to reserved XML/XMLNS namespace"
        )));
    }
    Ok(XmlNamespace::from_uri(uri))
}

type CollectedTagAttrs = (Vec<NamespaceBinding>, Vec<(String, Box<str>)>);

fn collect_tag_attributes(
    state: &mut ParseState<'_>,
    tag: &BytesStart<'_>,
) -> Result<CollectedTagAttrs, StoreError> {
    let mut bindings = Vec::new();
    let mut raw_attrs: Vec<(String, Box<str>)> = Vec::new();
    let mut scratch_bytes = 0usize;

    for attr_res in tag.attributes() {
        let attr =
            attr_res.map_err(|e| StoreError::Xml(format!("malformed XML attribute: {e}")))?;
        let key = attr.key.as_ref();
        if attr.value.contains('<') {
            return Err(StoreError::Xml(format!(
                "unescaped `<` inside attribute `{key}`"
            )));
        }
        let val = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|e| match e {
                QuickXmlError::Escape(EscapeError::UnrecognizedEntity(_, _)) => {
                    StoreError::EntityForbidden
                }
                other => StoreError::Xml(other.to_string()),
            })?;
        if !is_valid_xml_text(&val) {
            return Err(StoreError::InvalidXmlText(format!(
                "attribute `{key}` contains invalid XML 1.0 character"
            )));
        }

        if key == "xmlns" {
            let ns = validate_xmlns_binding(None, &val)?;
            if is_strict_namespace_uri(&val) {
                state.saw_strict_namespace = true;
            }
            state.charge_memory(size_of::<NamespaceBinding>())?;
            bindings.push(NamespaceBinding {
                prefix: String::new(),
                namespace: ns,
            });
        } else if let Some(ns_prefix) = key.strip_prefix("xmlns:") {
            if ns_prefix.is_empty() {
                return Err(StoreError::Xml(
                    "empty prefix in `xmlns:` namespace declaration".to_owned(),
                ));
            }
            let ns = validate_xmlns_binding(Some(ns_prefix), &val)?;
            if is_strict_namespace_uri(&val) {
                state.saw_strict_namespace = true;
            }
            state.charge_memory(size_of::<NamespaceBinding>().saturating_add(ns_prefix.len()))?;
            bindings.push(NamespaceBinding {
                prefix: ns_prefix.to_owned(),
                namespace: ns,
            });
        } else {
            let perm_cost = size_of::<RawXmlAttr>()
                .saturating_add(key.len())
                .saturating_add(val.len());
            let scratch_cost = size_of::<(String, Box<str>)>()
                .saturating_add(size_of::<(XmlNamespace, String)>())
                .saturating_add(key.len())
                .saturating_add(val.len());
            state.charge_memory(perm_cost)?;
            scratch_bytes = scratch_bytes.saturating_add(scratch_cost);
            state.check_peak_memory(scratch_bytes)?;
            raw_attrs.push((key.to_owned(), val.into_owned().into_boxed_str()));
        }
    }

    Ok((bindings, raw_attrs))
}

fn resolve_tag_attributes(
    ns_stack: &[Vec<NamespaceBinding>],
    raw_attrs: Vec<(String, Box<str>)>,
) -> Result<Vec<RawXmlAttr>, StoreError> {
    let mut seen_expanded: HashSet<(XmlNamespace, String)> =
        HashSet::with_capacity(raw_attrs.len());
    let mut attributes = Vec::with_capacity(raw_attrs.len());

    for (key, value) in raw_attrs {
        let (attr_prefix, attr_local) = split_qname(&key)?;
        let attr_ns = match attr_prefix {
            None => XmlNamespace::None,
            Some(p) => resolve_prefix(ns_stack, Some(p))?,
        };
        if !seen_expanded.insert((attr_ns.clone(), attr_local.to_owned())) {
            return Err(StoreError::Xml(format!(
                "duplicate expanded XML attribute `{}` in namespace `{}`",
                attr_local,
                attr_ns.as_str()
            )));
        }
        attributes.push(RawXmlAttr {
            namespace: attr_ns,
            local_name: Arc::from(attr_local),
            prefix: attr_prefix.map(Arc::from),
            value,
        });
    }

    Ok(attributes)
}

fn build_raw_element(
    state: &mut ParseState<'_>,
    tag: &BytesStart<'_>,
) -> Result<RawXmlElement, StoreError> {
    let elem_name = tag.name();
    let raw_name = elem_name.as_ref();
    let (elem_prefix, elem_local) = split_qname(raw_name)?;
    let base_cost = size_of::<RawXmlElement>()
        .saturating_add(elem_local.len())
        .saturating_add(elem_prefix.map_or(0, str::len));
    state.charge_node(base_cost)?;

    let (bindings, raw_attrs) = collect_tag_attributes(state, tag)?;
    state.ns_stack.push(bindings.clone());

    let elem_ns = match resolve_prefix(&state.ns_stack, elem_prefix) {
        Ok(ns) => ns,
        Err(err) => {
            state.ns_stack.pop();
            return Err(err);
        }
    };

    let attributes = match resolve_tag_attributes(&state.ns_stack, raw_attrs) {
        Ok(attrs) => attrs,
        Err(err) => {
            state.ns_stack.pop();
            return Err(err);
        }
    };

    Ok(RawXmlElement {
        namespace: elem_ns,
        local_name: Arc::from(elem_local),
        prefix: elem_prefix.map(Arc::from),
        namespace_bindings: bindings,
        attributes,
        children: Vec::new(),
    })
}

fn map_quick_xml_error(
    err: QuickXmlError,
    reader: &mut Reader<DecodingReader<Cursor<&[u8]>>>,
) -> StoreError {
    match err {
        QuickXmlError::Syntax(SyntaxError::InvalidBangMarkup) => {
            let mut probe = [0u8; 16];
            let mut filled = 0usize;
            let dec = reader.get_mut();
            while filled < probe.len() {
                match dec.read(&mut probe[filled..]) {
                    Ok(0) => break,
                    Ok(n) => filled += n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let head = &probe[..filled];
            if head.len() >= 6 && head[..6].eq_ignore_ascii_case(b"ENTITY") {
                StoreError::EntityForbidden
            } else if (head.len() >= 7 && head[..7].eq_ignore_ascii_case(b"ELEMENT"))
                || (head.len() >= 7 && head[..7].eq_ignore_ascii_case(b"ATTLIST"))
                || (head.len() >= 8 && head[..8].eq_ignore_ascii_case(b"NOTATION"))
            {
                StoreError::DtdForbidden
            } else {
                StoreError::Xml("invalid XML `<!` declaration".to_owned())
            }
        }
        QuickXmlError::Syntax(SyntaxError::UnclosedDoctype)
        | QuickXmlError::IllFormed(IllFormedError::MissingDoctypeName) => StoreError::DtdForbidden,
        QuickXmlError::Io(io_err) if io_err.kind() == ErrorKind::InvalidData => {
            StoreError::Encoding(io_err.to_string())
        }
        QuickXmlError::Encoding(enc_err) => StoreError::Encoding(enc_err.to_string()),
        other => StoreError::Xml(other.to_string()),
    }
}

/// Parses raw XML bytes into a [`RawXmlElement`] root while enforcing `limits` and blocking DTD/entities.
pub fn read_xml_bounded(
    bytes: &[u8],
    limits: &ResourceLimits,
) -> Result<RawXmlElement, StoreError> {
    read_xml_bounded_with_strict_flag(bytes, limits).map(|(root, _)| root)
}

/// Parses raw XML bytes into a [`RawXmlElement`] root and reports whether any Strict OOXML
/// (`http://purl.oclc.org/ooxml/...`) namespace declaration was observed before normalization.
pub fn read_xml_bounded_with_strict_flag(
    bytes: &[u8],
    limits: &ResourceLimits,
) -> Result<(RawXmlElement, bool), StoreError> {
    if bytes.len() > limits.max_part_bytes {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!(
                "XML input size {} exceeds max_part_bytes {}",
                bytes.len(),
                limits.max_part_bytes
            ),
        )));
    }

    let decoder = DecodingReader::new(Cursor::new(bytes));
    let mut reader = Reader::from_reader(decoder);
    reader.config_mut().check_comments = true;

    let mut state = ParseState::new(limits);
    let mut buf = Vec::new();

    loop {
        buf.clear();
        let event = match reader.read_event_into(&mut buf) {
            Ok(ev) => ev,
            Err(err) => return Err(map_quick_xml_error(err, &mut reader)),
        };

        match event {
            Event::Decl(decl) => state.handle_decl(&decl, &mut reader)?,
            Event::DocType(_) => return Err(StoreError::DtdForbidden),
            Event::Start(e) => state.open_element(&e, false)?,
            Event::Empty(e) => state.open_element(&e, true)?,
            Event::End(_) => state.close_element()?,
            Event::Text(t) => {
                let text = t.xml10_content();
                state.push_text_chunk(&text)?;
            }
            Event::CData(c) => {
                let text = c.xml10_content();
                state.push_text_chunk(&text)?;
            }
            Event::GeneralRef(r) => state.push_general_ref(&r)?,
            Event::Comment(c) => {
                if !is_valid_xml_text(&c) {
                    return Err(StoreError::InvalidXmlText(
                        "XML comment contains invalid XML 1.0 character".to_owned(),
                    ));
                }
                state.saw_prolog_markup = true;
            }
            Event::PI(pi) => {
                if !is_valid_xml_text(&pi) {
                    return Err(StoreError::InvalidXmlText(
                        "XML processing instruction contains invalid XML 1.0 character".to_owned(),
                    ));
                }
                state.saw_prolog_markup = true;
            }
            Event::Eof => break,
        }
    }

    if !state.stack.is_empty() {
        return Err(StoreError::Xml(
            "unclosed XML element before EOF".to_owned(),
        ));
    }

    let saw_strict = state.saw_strict_namespace;
    let root = state
        .root
        .ok_or_else(|| StoreError::Xml("missing root XML element".to_owned()))?;
    Ok((root, saw_strict))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{EngineError, ResourceLimits};

    use super::{RawXmlNode, read_xml_bounded};
    use crate::errors::StoreError;
    use crate::namespaces::{WML_NS, XmlNamespace};

    fn encode_utf16le_with_bom(s: &str) -> Vec<u8> {
        let mut out = vec![0xFF, 0xFE];
        for unit in s.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }

    fn encode_utf16be_with_bom(s: &str) -> Vec<u8> {
        let mut out = vec![0xFE, 0xFF];
        for unit in s.encode_utf16() {
            out.extend_from_slice(&unit.to_be_bytes());
        }
        out
    }

    #[test]
    fn xml_reader_rejects_dtd_entities_depth_node_budget_and_supports_utf16() {
        let limits = ResourceLimits::DEFAULT;

        assert!(matches!(
            read_xml_bounded(b"<!DOCTYPE x [<!ELEMENT x ANY>]><x/>", &limits),
            Err(StoreError::DtdForbidden)
        ));
        assert!(matches!(
            read_xml_bounded(b"<!ENTITY a \"x\"><x/>", &limits),
            Err(StoreError::EntityForbidden)
        ));
        assert!(matches!(
            read_xml_bounded(b"<x>&lol;</x>", &limits),
            Err(StoreError::EntityForbidden)
        ));
        assert!(matches!(
            read_xml_bounded(b"<x a=\"&lol;\"/>", &limits),
            Err(StoreError::EntityForbidden)
        ));
        assert!(matches!(
            read_xml_bounded(&encode_utf16le_with_bom("<!ENTITY a \"x\"><x/>"), &limits),
            Err(StoreError::EntityForbidden)
        ));

        let mut deep = String::new();
        for _ in 0..260 {
            deep.push_str("<a>");
        }
        for _ in 0..260 {
            deep.push_str("</a>");
        }
        assert!(matches!(
            read_xml_bounded(deep.as_bytes(), &limits),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));

        let utf16_le = encode_utf16le_with_bom(&format!(
            "<?xml version=\"1.0\" encoding=\"utf-16\" standalone=\"yes\"?><w:document xmlns:w=\"{WML_NS}\"/>"
        ));
        let root_le = read_xml_bounded(&utf16_le, &limits).expect("UTF-16LE XML parses cleanly");
        assert_eq!(root_le.local_name.as_ref(), "document");
        assert_eq!(root_le.namespace, XmlNamespace::Wml);

        let utf16_be = encode_utf16be_with_bom(&format!(
            "<?xml version=\"1.0\" encoding=\"utf-16\" standalone=\"yes\"?><w:document xmlns:w=\"{WML_NS}\"/>"
        ));
        let root_be = read_xml_bounded(&utf16_be, &limits).expect("UTF-16BE XML parses cleanly");
        assert_eq!(root_be.local_name.as_ref(), "document");
        assert_eq!(root_be.namespace, XmlNamespace::Wml);

        let dup_expanded = b"<root xmlns:a=\"urn:same\" xmlns:b=\"urn:same\" a:x=\"1\" b:x=\"2\"/>";
        assert!(matches!(
            read_xml_bounded(dup_expanded, &limits),
            Err(StoreError::Xml(_))
        ));
        let dup_xmlns = b"<root xmlns:a=\"urn:1\" xmlns:a=\"urn:2\"/>";
        assert!(matches!(
            read_xml_bounded(dup_xmlns, &limits),
            Err(StoreError::Xml(_))
        ));
    }

    #[test]
    fn xml_reader_rejects_empty_xmlns_prefix_and_single_tag_attribute_memory_blowup() {
        let limits = ResourceLimits::DEFAULT;
        assert!(matches!(
            read_xml_bounded(b"<root xmlns:=\"urn:evil\"/>", &limits),
            Err(StoreError::Xml(_))
        ));
        assert!(matches!(
            read_xml_bounded(b"<root xmlns=\"urn:1\" xmlns:=\"urn:2\"/>", &limits),
            Err(StoreError::Xml(_))
        ));
        assert!(matches!(
            read_xml_bounded(b"<root xmlns:a=\"\"/>", &limits),
            Err(StoreError::Xml(_))
        ));

        let mut many_attrs = String::from("<root");
        for i in 0..40 {
            many_attrs.push_str(&format!(" a{i}=\"1\""));
        }
        many_attrs.push_str("/>");
        let tiny_mem = ResourceLimits {
            max_memory_bytes: 2048,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            read_xml_bounded(many_attrs.as_bytes(), &tiny_mem),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));
    }

    #[test]
    fn xml_reader_coalesces_text_validates_chars_and_enforces_node_and_char_budgets() {
        let xml = b"<p a=\"1 &amp; &#x41;\">hi &lt;world&gt;<![CDATA[ !]]>&#65;</p>";
        let root = read_xml_bounded(xml, &ResourceLimits::DEFAULT).expect("valid xml");
        assert_eq!(root.attributes[0].value.as_ref(), "1 & A");
        assert_eq!(root.children.len(), 1);
        assert_eq!(
            root.children[0],
            RawXmlNode::Text("hi <world> !A".to_owned().into_boxed_str())
        );

        assert!(matches!(
            read_xml_bounded(b"<p>&#x1;</p>", &ResourceLimits::DEFAULT),
            Err(StoreError::InvalidXmlText(_))
        ));
        assert!(matches!(
            read_xml_bounded(b"<p a=\"&#xFFFE;\"/>", &ResourceLimits::DEFAULT),
            Err(StoreError::InvalidXmlText(_))
        ));
        assert!(matches!(
            read_xml_bounded(b"<u:p/>", &ResourceLimits::DEFAULT),
            Err(StoreError::Xml(_))
        ));
        assert!(matches!(
            read_xml_bounded(b"<a/><b/>", &ResourceLimits::DEFAULT),
            Err(StoreError::Xml(_))
        ));
        assert!(matches!(
            read_xml_bounded(b"   ", &ResourceLimits::DEFAULT),
            Err(StoreError::Xml(_))
        ));
        assert!(matches!(
            read_xml_bounded(b"<a>", &ResourceLimits::DEFAULT),
            Err(StoreError::Xml(_))
        ));

        let node_cap = ResourceLimits {
            max_xml_nodes: 2,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            read_xml_bounded(b"<a><b/><c/></a>", &node_cap),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));

        let char_cap = ResourceLimits {
            max_text_chars: 3,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            read_xml_bounded(b"<a>abcd</a>", &char_cap),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));
    }
}
