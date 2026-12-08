use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::namespaces::XmlNamespace;
use crate::oracle::fingerprint::{
    canonical_element_fingerprint_with_children, canonical_node_fingerprint,
};
use crate::package::OoxmlPackage;
use crate::serialize::{default_namespace_bindings, extended_bindings};
use crate::tree::{NodeKind, OoxmlElement, OoxmlNode, OoxmlPart};

const MAX_DIGEST_DEPTH: usize = 256;

/// Semantic summary of one paragraph independent of XML lexical spelling or `NodeId`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParagraphDigest {
    /// Zero-based ordinal within its story.
    pub ordinal: usize,
    /// Structural path from the story root.
    pub path: String,
    /// Uppercase `w14:paraId`, if present.
    pub para_id: Option<String>,
    /// Projected paragraph text (`\t`, breaks, `\u{FFFC}` for drawing).
    pub text: String,
    /// Sorted recursive WML paragraph property tokens.
    pub paragraph_properties: Vec<String>,
    /// Per-run sorted recursive WML run property tokens.
    pub run_properties: Vec<Vec<String>>,
    /// Generic/foreign/bookmark/hyperlink/SDT/drawing structural fingerprints.
    pub generic_structure: Vec<String>,
}

/// Semantic summary of one XML part/story.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryDigest {
    /// Canonical OPC part name.
    pub part_name: String,
    /// Paragraphs inside the story in document order.
    pub paragraphs: Vec<ParagraphDigest>,
    /// Non-paragraph structural element records in document order.
    pub structure: Vec<String>,
}

/// Whole-package semantic digest used as the second D9 losslessness oracle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticDigest {
    /// Digested parts ordered deterministically by `PartId`.
    pub stories: Vec<StoryDigest>,
}

/// Single structural or semantic divergence between two [`SemanticDigest`] snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DigestDifference {
    /// Path locating the divergence.
    pub path: String,
    /// Serialized `before` value.
    pub before: String,
    /// Serialized `after` value.
    pub after: String,
}

fn qualified_name(elem: &OoxmlElement) -> String {
    if elem.namespace == XmlNamespace::Wml {
        elem.local_name.as_ref().to_owned()
    } else {
        format!("{{{}}}{}", elem.namespace.as_str(), elem.local_name)
    }
}

fn is_rsid_attr(ns: &XmlNamespace, local_name: &str) -> bool {
    *ns == XmlNamespace::Wml && local_name.starts_with("rsid")
}

fn attribute_tokens(elem: &OoxmlElement) -> Vec<String> {
    let mut values = Vec::new();
    for attr in &elem.attributes {
        if is_rsid_attr(&attr.namespace, &attr.local_name) {
            continue;
        }
        let token = if attr.namespace == XmlNamespace::None || attr.namespace == XmlNamespace::Wml {
            format!("{}={}", attr.local_name, attr.value)
        } else {
            format!(
                "{{{}}}{}={}",
                attr.namespace.as_str(),
                attr.local_name,
                attr.value
            )
        };
        values.push(token);
    }
    values.sort();
    values
}

fn property_token(elem: &OoxmlElement, depth: usize) -> String {
    let attrs = attribute_tokens(elem);
    let head = if attrs.is_empty() {
        qualified_name(elem)
    } else {
        format!("{}({})", qualified_name(elem), attrs.join(","))
    };
    if depth >= MAX_DIGEST_DEPTH {
        return head;
    }
    let mut nested = Vec::new();
    for child in &elem.children {
        match child {
            OoxmlNode::Text(t) => {
                // Whitespace-only text inside property elements is insignificant XML formatting.
                if !t.value.trim().is_empty() {
                    nested.push(format!("#{}", t.value));
                }
            }
            OoxmlNode::Element(child_elem) => {
                nested.push(property_token(child_elem, depth + 1));
            }
        }
    }
    nested.sort();
    if nested.is_empty() {
        head
    } else {
        format!("{head}[{}]", nested.join(","))
    }
}

fn property_tokens(container: Option<&OoxmlElement>) -> Vec<String> {
    let Some(container) = container else {
        return Vec::new();
    };
    let mut tokens = Vec::new();
    for child in &container.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.namespace != XmlNamespace::Wml {
            continue;
        }
        if matches!(elem.local_name.as_ref(), "rsid" | "rsids") {
            continue;
        }
        tokens.push(property_token(elem, 1));
    }
    tokens.sort();
    tokens
}

fn is_content_control_elem(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::ContentControl || (elem.kind == NodeKind::Generic && elem.is_wml("sdt"))
}

fn is_content_control_content_elem(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::ContentControlContent
        || (elem.kind == NodeKind::Generic && elem.is_wml("sdtContent"))
}

fn hard_break_digest_char(elem: &OoxmlElement) -> char {
    if elem.local_name.as_ref() == "cr" {
        return '\n';
    }
    match elem.wml_attr("type") {
        Some("page") => '\u{000C}',
        _ => '\n',
    }
}

fn text_of_node(node: &OoxmlNode, depth: usize, out: &mut String) {
    if depth > MAX_DIGEST_DEPTH {
        return;
    }
    match node {
        OoxmlNode::Text(t) => out.push_str(&t.value),
        OoxmlNode::Element(elem) => match elem.kind {
            NodeKind::Tab => out.push('\t'),
            NodeKind::HardBreak => out.push(hard_break_digest_char(elem)),
            NodeKind::Drawing => out.push('\u{FFFC}'),
            NodeKind::RunProperties | NodeKind::ParagraphProperties | NodeKind::Generic => {}
            NodeKind::Hyperlink => {
                for child in &elem.children {
                    text_of_node(child, depth + 1, out);
                }
            }
            NodeKind::ContentControl => {
                for child in &elem.children {
                    if let Some(child_elem) = child.as_element()
                        && is_content_control_content_elem(child_elem)
                    {
                        for inner in &child_elem.children {
                            text_of_node(inner, depth + 1, out);
                        }
                        break;
                    }
                }
            }
            _ => {
                for child in &elem.children {
                    text_of_node(child, depth + 1, out);
                }
            }
        },
    }
}

fn link_identity_token(link: &OoxmlElement) -> String {
    let mut attrs: Vec<String> = link
        .attributes
        .iter()
        .map(|a| format!("{}|{}={}", a.namespace.as_str(), a.local_name, a.value))
        .collect();
    attrs.sort();
    format!("{}({})", link.local_name, attrs.join(","))
}

fn blip_relationship_token(picture: &OoxmlElement) -> Option<String> {
    for child in &picture.children {
        let Some(fill) = child.as_element() else {
            continue;
        };
        if fill.kind != NodeKind::PictureBlipFill {
            continue;
        }
        for inner in &fill.children {
            let Some(blip) = inner.as_element() else {
                continue;
            };
            if blip.kind != NodeKind::PictureBlip {
                continue;
            }
            if let Some(embed) = blip.attr(&XmlNamespace::Rels, "embed") {
                return Some(format!("embed={embed}"));
            }
            if let Some(link) = blip.attr(&XmlNamespace::Rels, "link") {
                return Some(format!("link={link}"));
            }
        }
    }
    None
}

fn picture_semantic_child_token(
    node: &OoxmlNode,
    depth: usize,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
) -> String {
    match node {
        OoxmlNode::Text(t) => format!("#{}", t.value),
        OoxmlNode::Element(elem) => {
            if depth >= MAX_DIGEST_DEPTH {
                return qualified_name(elem);
            }
            let bindings = extended_bindings(inherited_bindings, elem.namespace_bindings());
            if elem.kind == NodeKind::Generic {
                return canonical_node_fingerprint(node, bindings.as_ref());
            }
            let attrs = attribute_tokens(elem);
            let head = if attrs.is_empty() {
                qualified_name(elem)
            } else {
                format!("{}({})", qualified_name(elem), attrs.join(","))
            };
            let mut nested: Vec<String> = elem
                .children
                .iter()
                .filter(|c| !c.is_text())
                .map(|c| picture_semantic_child_token(c, depth + 1, bindings.as_ref()))
                .collect();
            nested.sort();
            if nested.is_empty() {
                head
            } else {
                format!("{head}[{}]", nested.join(","))
            }
        }
    }
}

fn picture_semantic_tokens(
    picture: &OoxmlElement,
    depth: usize,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
) -> Vec<String> {
    let bindings = extended_bindings(inherited_bindings, picture.namespace_bindings());
    let mut tokens = Vec::new();
    for child in &picture.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.kind == NodeKind::PictureBlipFill {
            let blip = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::PictureBlip);
            let mut effects: Vec<String> = elem
                .children
                .iter()
                .filter(|c| c.kind() != Some(NodeKind::PictureBlip))
                .map(|e| picture_semantic_child_token(e, depth + 1, bindings.as_ref()))
                .collect();
            effects.sort();
            if let Some(blip_elem) = blip {
                let attrs = attribute_tokens(blip_elem);
                let head = if attrs.is_empty() {
                    "pictureBlip".to_owned()
                } else {
                    format!("pictureBlip({})", attrs.join(","))
                };
                if effects.is_empty() {
                    tokens.push(head);
                } else {
                    tokens.push(format!("{head}[{}]", effects.join(",")));
                }
            } else {
                for blip_child in &elem.children {
                    tokens.push(picture_semantic_child_token(
                        blip_child,
                        depth + 1,
                        bindings.as_ref(),
                    ));
                }
            }
            continue;
        }
        tokens.push(picture_semantic_child_token(
            child,
            depth + 1,
            bindings.as_ref(),
        ));
    }
    tokens.sort();
    tokens
}

fn drawing_child_fingerprint(
    node: &OoxmlNode,
    depth: usize,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
) -> String {
    match node {
        OoxmlNode::Text(t) => format!("#{}", t.value),
        OoxmlNode::Element(elem) => {
            if depth >= MAX_DIGEST_DEPTH {
                return qualified_name(elem);
            }
            let bindings = extended_bindings(inherited_bindings, elem.namespace_bindings());
            if elem.kind == NodeKind::DrawingDocPr {
                let attrs = attribute_tokens(elem);
                return if attrs.is_empty() {
                    "docPr".to_owned()
                } else {
                    format!("docPr({})", attrs.join(","))
                };
            }
            if elem.kind == NodeKind::Picture {
                let rel = blip_relationship_token(elem);
                let semantic = picture_semantic_tokens(elem, depth + 1, bindings.as_ref());
                let head = match rel {
                    Some(r) => format!("picture({r})"),
                    None => "picture".to_owned(),
                };
                return if semantic.is_empty() {
                    head
                } else {
                    format!("{head}[{}]", semantic.join(","))
                };
            }
            let attrs = attribute_tokens(elem);
            let head = if attrs.is_empty() {
                qualified_name(elem)
            } else {
                format!("{}({})", qualified_name(elem), attrs.join(","))
            };
            let mut nested = Vec::new();
            for child in &elem.children {
                if child.kind() == Some(NodeKind::Generic) {
                    nested.push(canonical_node_fingerprint(child, bindings.as_ref()));
                } else if !child.is_text() {
                    nested.push(drawing_child_fingerprint(
                        child,
                        depth + 1,
                        bindings.as_ref(),
                    ));
                }
            }
            if nested.is_empty() {
                head
            } else {
                format!("{head}[{}]", nested.join(","))
            }
        }
    }
}

fn drawing_structure_token(drawing: &OoxmlElement) -> String {
    let base = default_namespace_bindings();
    let drawing_bindings = extended_bindings(&base, drawing.namespace_bindings());
    let anchor = drawing
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| matches!(c.kind, NodeKind::InlineDrawing | NodeKind::AnchoredDrawing));
    let Some(anchor) = anchor else {
        return format!("drawing({})", attribute_tokens(drawing).join(","));
    };
    let anchor_bindings = extended_bindings(drawing_bindings.as_ref(), anchor.namespace_bindings());
    let anchor_attrs = attribute_tokens(anchor);
    let kind_label = if anchor.kind == NodeKind::InlineDrawing {
        "inlineDrawing"
    } else {
        "anchoredDrawing"
    };
    let anchor_head = if anchor_attrs.is_empty() {
        kind_label.to_owned()
    } else {
        format!("{kind_label}({})", anchor_attrs.join(","))
    };
    let mut payload = Vec::new();
    for child in &anchor.children {
        if child.kind() == Some(NodeKind::Generic) {
            payload.push(canonical_node_fingerprint(child, anchor_bindings.as_ref()));
        } else if !child.is_text() {
            payload.push(drawing_child_fingerprint(
                child,
                1,
                anchor_bindings.as_ref(),
            ));
        }
    }
    if payload.is_empty() {
        format!("drawing[{anchor_head}]")
    } else {
        format!("drawing[{anchor_head};{}]", payload.join(";"))
    }
}

fn collect_generic_structure(
    node: &OoxmlNode,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
    out: &mut Vec<String>,
) {
    let Some(elem) = node.as_element() else {
        return;
    };
    if matches!(
        elem.kind,
        NodeKind::RunProperties | NodeKind::ParagraphProperties
    ) {
        let child_bindings = extended_bindings(inherited_bindings, elem.namespace_bindings());
        let mut foreign = Vec::new();
        for child in &elem.children {
            if let Some(child_elem) = child.as_element()
                && child_elem.namespace != XmlNamespace::Wml
            {
                foreign.push(canonical_node_fingerprint(child, child_bindings.as_ref()));
            }
        }
        foreign.sort();
        out.extend(foreign);
        return;
    }
    if elem.kind == NodeKind::Generic
        || is_content_control_elem(elem)
        || matches!(elem.kind, NodeKind::BookmarkStart | NodeKind::BookmarkEnd)
    {
        out.push(canonical_node_fingerprint(node, inherited_bindings));
        return;
    }
    if elem.kind == NodeKind::Drawing {
        out.push(drawing_structure_token(elem));
        return;
    }
    if elem.kind.is_drawing_kind() {
        return;
    }
    let child_bindings = extended_bindings(inherited_bindings, elem.namespace_bindings());
    for child in &elem.children {
        collect_generic_structure(child, child_bindings.as_ref(), out);
    }
}

struct ParagraphDigestAcc {
    text: String,
    run_properties: Vec<Vec<String>>,
    generic_structure: Vec<String>,
}

fn visit_paragraph_child(
    node: &OoxmlNode,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
    depth: usize,
    acc: &mut ParagraphDigestAcc,
) {
    if depth > MAX_DIGEST_DEPTH {
        return;
    }
    let Some(elem) = node.as_element() else {
        return;
    };
    if elem.kind == NodeKind::Run {
        let run_bindings = extended_bindings(inherited_bindings, elem.namespace_bindings());
        let r_pr = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::RunProperties)
            .map(std::sync::Arc::as_ref);
        acc.run_properties.push(property_tokens(r_pr));
        text_of_node(node, 0, &mut acc.text);
        for grand in &elem.children {
            collect_generic_structure(grand, run_bindings.as_ref(), &mut acc.generic_structure);
        }
        return;
    }
    if elem.kind == NodeKind::Hyperlink {
        acc.generic_structure.push(link_identity_token(elem));
        let link_bindings = extended_bindings(inherited_bindings, elem.namespace_bindings());
        for inner in &elem.children {
            visit_paragraph_child(inner, link_bindings.as_ref(), depth + 1, acc);
        }
        return;
    }
    if elem.kind.is_content_revision_kind() || elem.kind == NodeKind::FldSimple {
        acc.generic_structure.push(link_identity_token(elem));
        let wrapper_bindings = extended_bindings(inherited_bindings, elem.namespace_bindings());
        for inner in &elem.children {
            visit_paragraph_child(inner, wrapper_bindings.as_ref(), depth + 1, acc);
        }
        return;
    }
    if elem.kind == NodeKind::ContentControl {
        let shell_children: Vec<OoxmlNode> = elem
            .children
            .iter()
            .filter(|c| c.kind() != Some(NodeKind::ContentControlContent))
            .cloned()
            .collect();
        acc.generic_structure
            .push(canonical_element_fingerprint_with_children(
                elem,
                shell_children,
                inherited_bindings,
            ));
        let ctrl_bindings = extended_bindings(inherited_bindings, elem.namespace_bindings());
        for inner in &elem.children {
            if let Some(content_elem) = inner.as_element()
                && content_elem.kind == NodeKind::ContentControlContent
            {
                let content_bindings =
                    extended_bindings(ctrl_bindings.as_ref(), content_elem.namespace_bindings());
                for held in &content_elem.children {
                    visit_paragraph_child(held, content_bindings.as_ref(), depth + 1, acc);
                }
            }
        }
        return;
    }
    collect_generic_structure(node, inherited_bindings, &mut acc.generic_structure);
}

fn digest_paragraph(para: &OoxmlElement, ordinal: usize, path: String) -> ParagraphDigest {
    let p_pr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties)
        .map(std::sync::Arc::as_ref);

    let base = default_namespace_bindings();
    let para_bindings = extended_bindings(&base, para.namespace_bindings());
    let mut acc = ParagraphDigestAcc {
        text: String::new(),
        run_properties: Vec::new(),
        generic_structure: Vec::new(),
    };
    for child in &para.children {
        visit_paragraph_child(child, para_bindings.as_ref(), 0, &mut acc);
    }
    let para_id = para
        .attr(&XmlNamespace::W14, "paraId")
        .map(str::to_ascii_uppercase);

    ParagraphDigest {
        ordinal,
        path,
        para_id,
        text: acc.text,
        paragraph_properties: property_tokens(p_pr),
        run_properties: acc.run_properties,
        generic_structure: acc.generic_structure,
    }
}

fn story_root_of(root: &OoxmlElement) -> &OoxmlElement {
    if root.is_wml("hdr") || root.is_wml("ftr") || root.kind == NodeKind::Body {
        return root;
    }
    for child in &root.children {
        if let Some(elem) = child.as_element()
            && (elem.kind == NodeKind::Body || elem.is_wml("hdr") || elem.is_wml("ftr"))
        {
            return elem;
        }
    }
    root
}

fn collect_blocks<'a>(
    container: &'a OoxmlElement,
    path: &str,
    paragraphs: &mut Vec<(&'a OoxmlElement, String)>,
    structure: &mut Vec<String>,
    depth: usize,
) {
    if depth > MAX_DIGEST_DEPTH {
        return;
    }
    let mut index = 0usize;
    for child in &container.children {
        match child {
            OoxmlNode::Text(t) => {
                if !t.value.trim().is_empty() {
                    structure.push(format!("{path}/#text {}", t.value));
                }
            }
            OoxmlNode::Element(elem) => {
                let child_path = if path.is_empty() {
                    index.to_string()
                } else {
                    format!("{path}/{index}")
                };
                index += 1;
                if elem.kind == NodeKind::Paragraph {
                    paragraphs.push((elem.as_ref(), child_path.clone()));
                    structure.push(format!("{child_path} p"));
                    continue;
                }
                let attrs = attribute_tokens(elem);
                if attrs.is_empty() {
                    structure.push(format!("{child_path} {}", qualified_name(elem)));
                } else {
                    structure.push(format!(
                        "{child_path} {}({})",
                        qualified_name(elem),
                        attrs.join(",")
                    ));
                }
                collect_blocks(elem, &child_path, paragraphs, structure, depth + 1);
            }
        }
    }
}

/// Computes the deterministic [`StoryDigest`] for a single [`OoxmlPart`].
#[must_use]
pub fn digest_part(part: &OoxmlPart) -> StoryDigest {
    let root = story_root_of(&part.root);
    let mut found = Vec::new();
    let mut structure = Vec::new();
    collect_blocks(root, "", &mut found, &mut structure, 0);
    let paragraphs = found
        .into_iter()
        .enumerate()
        .map(|(ordinal, (para, path))| digest_paragraph(para, ordinal, path))
        .collect();
    StoryDigest {
        part_name: part.part_id.as_str().to_owned(),
        paragraphs,
        structure,
    }
}

/// Computes the deterministic [`SemanticDigest`] across every modeled XML part in `pkg`.
#[must_use]
pub fn semantic_digest(pkg: &OoxmlPackage) -> SemanticDigest {
    let stories = pkg.parts().values().map(digest_part).collect();
    SemanticDigest { stories }
}

fn push_diff<T: Serialize>(out: &mut Vec<DigestDifference>, path: String, a: &T, b: &T) {
    out.push(DigestDifference {
        path,
        before: serde_json::to_string(a).unwrap_or_else(|_| "null".to_owned()),
        after: serde_json::to_string(b).unwrap_or_else(|_| "null".to_owned()),
    });
}

fn diff_paragraph(
    part_name: &str,
    idx: usize,
    pa: &ParagraphDigest,
    pb: &ParagraphDigest,
    out: &mut Vec<DigestDifference>,
) {
    if pa.text != pb.text {
        push_diff(
            out,
            format!("{part_name}.p[{idx}].text"),
            &pa.text,
            &pb.text,
        );
    }
    if pa.path != pb.path {
        push_diff(
            out,
            format!("{part_name}.p[{idx}].path"),
            &pa.path,
            &pb.path,
        );
    }
    if pa.para_id != pb.para_id {
        push_diff(
            out,
            format!("{part_name}.p[{idx}].paraId"),
            &pa.para_id,
            &pb.para_id,
        );
    }
    if pa.paragraph_properties != pb.paragraph_properties {
        push_diff(
            out,
            format!("{part_name}.p[{idx}].paragraphProperties"),
            &pa.paragraph_properties,
            &pb.paragraph_properties,
        );
    }
    if pa.run_properties != pb.run_properties {
        push_diff(
            out,
            format!("{part_name}.p[{idx}].runProperties"),
            &pa.run_properties,
            &pb.run_properties,
        );
    }
    if pa.generic_structure != pb.generic_structure {
        push_diff(
            out,
            format!("{part_name}.p[{idx}].genericStructure"),
            &pa.generic_structure,
            &pb.generic_structure,
        );
    }
}

fn diff_story(a: &StoryDigest, b: &StoryDigest, out: &mut Vec<DigestDifference>) {
    let part = &a.part_name;
    if a.part_name != b.part_name {
        push_diff(out, format!("{part}.partName"), &a.part_name, &b.part_name);
    }
    if a.paragraphs.len() != b.paragraphs.len() {
        push_diff(
            out,
            format!("{part}.paragraphs.length"),
            &a.paragraphs.len(),
            &b.paragraphs.len(),
        );
    }
    for (idx, (pa, pb)) in a.paragraphs.iter().zip(b.paragraphs.iter()).enumerate() {
        diff_paragraph(part, idx, pa, pb, out);
    }
    if a.structure.len() != b.structure.len() {
        push_diff(
            out,
            format!("{part}.structure.length"),
            &a.structure.len(),
            &b.structure.len(),
        );
    }
    for (idx, (sa, sb)) in a.structure.iter().zip(b.structure.iter()).enumerate() {
        if sa != sb {
            push_diff(out, format!("{part}.structure[{idx}]"), sa, sb);
        }
    }
}

/// Computes structural differences between two [`SemanticDigest`] values.
#[must_use]
pub fn diff_semantic_digests(
    before: &SemanticDigest,
    after: &SemanticDigest,
) -> Vec<DigestDifference> {
    let mut out = Vec::new();
    if before.stories.len() != after.stories.len() {
        push_diff(
            &mut out,
            "stories.length".to_owned(),
            &before.stories.len(),
            &after.stories.len(),
        );
    }
    for (a, b) in before.stories.iter().zip(after.stories.iter()) {
        diff_story(a, b, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};

    use super::{diff_semantic_digests, semantic_digest};
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, REL_TYPE_OFFICE_DOCUMENT,
        write_zip_deterministic,
    };
    use crate::package::OoxmlPackage;

    fn zip_with_body_and_png(body_xml: &str, rsid: &str, png_bytes: &[u8]) -> Vec<u8> {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="png" ContentType="image/png"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body w:rsidR="{rsid}">{body_xml}</w:body></w:document>"#
        );
        write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/media/pic.png".to_owned(), png_bytes),
        ])
        .unwrap()
    }

    #[test]
    fn semantic_digest_ignores_whitespace_formatting_inside_properties() {
        let png = b"\x89PNG\r\n\x1a\n";
        let pretty = "<w:p><w:pPr>\n\t<w:numPr>\n\t\t<w:ilvl w:val=\"0\"/>\n\t\t<w:numId w:val=\"1\"/>\n\t</w:numPr>\n</w:pPr><w:r><w:t>Item</w:t></w:r></w:p>";
        let compact = r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item</w:t></w:r></w:p>"#;
        let other_level = r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item</w:t></w:r></w:p>"#;
        let digest_of = |body: &str| {
            let zip = zip_with_body_and_png(body, "00112233", png);
            semantic_digest(
                &OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
                    .unwrap()
                    .0,
            )
        };

        assert!(diff_semantic_digests(&digest_of(pretty), &digest_of(compact)).is_empty());
        assert!(!diff_semantic_digests(&digest_of(compact), &digest_of(other_level)).is_empty());
    }

    #[test]
    fn semantic_digest_detects_table_flattening_and_ignores_rsid_noise() {
        let png = b"\x89PNG\r\n\x1a\nRAW_BINARY_PAYLOAD";
        let tbl_body = r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p w:rsidR="00112233"><w:r w:rsidR="00112233"><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>"#;
        let flat_body = r#"<w:p w:rsidR="00112233"><w:r><w:t>Cell</w:t></w:r></w:p><w:p/>"#;

        let (pkg_tbl, _) = OoxmlPackage::from_bytes(
            &zip_with_body_and_png(tbl_body, "00112233", png),
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
        let (pkg_rsid, _) = OoxmlPackage::from_bytes(
            &zip_with_body_and_png(tbl_body, "00998877", png),
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
        let (pkg_flat, _) = OoxmlPackage::from_bytes(
            &zip_with_body_and_png(flat_body, "00112233", png),
            &ResourceLimits::DEFAULT,
        )
        .unwrap();

        let digest_tbl = semantic_digest(&pkg_tbl);
        assert!(diff_semantic_digests(&digest_tbl, &semantic_digest(&pkg_rsid)).is_empty());
        assert!(!diff_semantic_digests(&digest_tbl, &semantic_digest(&pkg_flat)).is_empty());

        let saved = pkg_tbl.to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(
            reopened
                .raw_parts()
                .get(&PartId::new("word/media/pic.png").unwrap())
                .map(Vec::as_slice),
            Some(png.as_slice())
        );
    }
}
