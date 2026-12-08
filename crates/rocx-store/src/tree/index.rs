use std::collections::{BTreeMap, HashMap};

use rocx_contracts::NodeId;
use serde::{Deserialize, Serialize};

use crate::namespaces::XmlNamespace;
use crate::tree::node::{NodeKind, OoxmlElement, OoxmlNode, OoxmlPart};

/// Location of a node within its part's tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NodeLocation {
    /// Immediate parent element [`NodeId`], or `None` for the part root.
    pub parent: Option<NodeId>,
    /// Zero-based index inside the parent's `children` slice (`0` for the part root).
    pub child_index: usize,
    /// Enclosing story root (`w:body`, `w:footnote`/`w:endnote`, `w:comment`, `w:txbxContent`, or part root).
    pub story_root: NodeId,
}

/// Derived structural lookup index for one [`OoxmlPart`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartIndex {
    locations: HashMap<NodeId, NodeLocation>,
    paragraphs: Vec<NodeId>,
    paragraph_ordinals: HashMap<NodeId, usize>,
    tables: Vec<NodeId>,
    drawings: Vec<NodeId>,
    content_controls: Vec<NodeId>,
    bookmarks: BTreeMap<String, NodeId>,
}

impl PartIndex {
    /// Derives a [`PartIndex`] from `part` in deterministic DFS pre-order.
    #[must_use]
    pub fn build(part: &OoxmlPart) -> Self {
        let mut index = Self {
            locations: HashMap::new(),
            paragraphs: Vec::new(),
            paragraph_ordinals: HashMap::new(),
            tables: Vec::new(),
            drawings: Vec::new(),
            content_controls: Vec::new(),
            bookmarks: BTreeMap::new(),
        };
        index.visit_element(&part.root, None, 0, part.root.id);
        index
    }

    fn visit_element(
        &mut self,
        elem: &OoxmlElement,
        parent: Option<NodeId>,
        child_index: usize,
        inherited_story_root: NodeId,
    ) {
        let story_root = if is_story_root(elem) {
            elem.id
        } else {
            inherited_story_root
        };
        self.locations.insert(
            elem.id,
            NodeLocation {
                parent,
                child_index,
                story_root,
            },
        );
        match elem.kind {
            NodeKind::Paragraph => {
                let ord = self.paragraphs.len();
                self.paragraphs.push(elem.id);
                self.paragraph_ordinals.insert(elem.id, ord);
            }
            NodeKind::Table => self.tables.push(elem.id),
            NodeKind::Drawing => self.drawings.push(elem.id),
            NodeKind::ContentControl => self.content_controls.push(elem.id),
            NodeKind::BookmarkStart => {
                if let Some(name) = elem
                    .wml_attr("name")
                    .or_else(|| elem.attr(&XmlNamespace::None, "name"))
                {
                    self.bookmarks.entry(name.to_owned()).or_insert(elem.id);
                }
            }
            _ => {}
        }

        for (idx, child) in elem.children.iter().enumerate() {
            match child {
                OoxmlNode::Element(child_elem) => {
                    self.visit_element(child_elem, Some(elem.id), idx, story_root);
                }
                OoxmlNode::Text(text) => {
                    self.locations.insert(
                        text.id,
                        NodeLocation {
                            parent: Some(elem.id),
                            child_index: idx,
                            story_root,
                        },
                    );
                }
            }
        }
    }

    /// Returns the [`NodeLocation`] of `id`, if present.
    #[must_use]
    pub fn location(&self, id: NodeId) -> Option<NodeLocation> {
        self.locations.get(&id).copied()
    }

    /// Returns the immediate parent [`NodeId`] of `id`, if present and non-root.
    #[must_use]
    pub fn parent_of(&self, id: NodeId) -> Option<NodeId> {
        self.locations.get(&id).and_then(|loc| loc.parent)
    }

    /// Returns the enclosing story root [`NodeId`] of `id`, if present.
    #[must_use]
    pub fn story_root_of(&self, id: NodeId) -> Option<NodeId> {
        self.locations.get(&id).map(|loc| loc.story_root)
    }

    /// Returns paragraph [`NodeId`]s in document pre-order.
    #[must_use]
    pub fn paragraphs(&self) -> &[NodeId] {
        &self.paragraphs
    }

    /// Returns the zero-based paragraph ordinal for `id`, if `id` is a typed paragraph.
    #[must_use]
    pub fn paragraph_ordinal(&self, id: NodeId) -> Option<usize> {
        self.paragraph_ordinals.get(&id).copied()
    }

    /// Returns table [`NodeId`]s in document pre-order.
    #[must_use]
    pub fn tables(&self) -> &[NodeId] {
        &self.tables
    }

    /// Returns drawing [`NodeId`]s in document pre-order.
    #[must_use]
    pub fn drawings(&self) -> &[NodeId] {
        &self.drawings
    }

    /// Returns content-control [`NodeId`]s in document pre-order.
    #[must_use]
    pub fn content_controls(&self) -> &[NodeId] {
        &self.content_controls
    }

    /// Resolves a bookmark name (`w:bookmarkStart/@w:name`) to its [`NodeId`].
    #[must_use]
    pub fn bookmark(&self, name: &str) -> Option<NodeId> {
        self.bookmarks.get(name).copied()
    }

    /// Returns all indexed bookmark names mapped to their [`NodeId`].
    #[must_use]
    pub fn bookmarks(&self) -> &BTreeMap<String, NodeId> {
        &self.bookmarks
    }

    /// Returns total indexed node count.
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.locations.len()
    }
}

fn is_story_root(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Body | NodeKind::Note | NodeKind::Comment
    ) || elem.is_wml("txbxContent")
        || elem.is_wml("hdr")
        || elem.is_wml("ftr")
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};

    use super::PartIndex;
    use crate::errors::WarningCollector;
    use crate::namespaces::{PIC_NS, WML_NS, WP_NS};
    use crate::tree::classify::build_ooxml_part;
    use crate::xml::read_xml_bounded;

    #[test]
    fn indexes_paragraphs_tables_drawings_sdts_and_bookmarks_in_preorder() {
        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="{PIC_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
              <w:body>
                <w:bookmarkStart w:id="1" w:name="Intro"/>
                <w:p><w:r><w:t>Hello</w:t></w:r></w:p>
                <w:bookmarkEnd w:id="1"/>
                <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:p><w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><wp:docPr id="1" name="Img"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="a"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:sdtContent></w:sdt>
                <w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
              </w:body>
            </w:document>"#
        );
        let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let mut warnings = WarningCollector::new(100);
        let part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
            &raw,
            &mut warnings,
        )
        .expect("build part");

        let index = PartIndex::build(&part);
        // 3 authored paragraphs + 1 trailing story-end paragraph after trailing table = 4
        assert_eq!(index.paragraphs().len(), 4);
        assert_eq!(index.tables().len(), 1);
        assert_eq!(index.drawings().len(), 1);
        assert_eq!(index.content_controls().len(), 1);
        assert!(index.bookmark("Intro").is_some());
        assert_eq!(index.paragraph_ordinal(index.paragraphs()[2]), Some(2));
        let body = part.root.children[0].as_element().unwrap();
        assert_eq!(index.story_root_of(index.paragraphs()[2]), Some(body.id));
    }
}
