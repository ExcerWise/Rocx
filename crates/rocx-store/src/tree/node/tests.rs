use std::collections::HashSet;
use std::mem::size_of;
use std::sync::Arc;

use super::{NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlText};
use crate::namespaces::{PrefixTag, XmlNamespace};

#[test]
#[cfg(target_pointer_width = "64")]
fn enforces_compact_node_type_sizes_on_64_bit() {
    assert!(
        size_of::<OoxmlNode>() <= 16,
        "OoxmlNode size {} > 16",
        size_of::<OoxmlNode>()
    );
    assert!(
        size_of::<OoxmlText>() <= 24,
        "OoxmlText size {} > 24",
        size_of::<OoxmlText>()
    );
    assert!(
        size_of::<OoxmlAttribute>() <= 64,
        "OoxmlAttribute size {} > 64",
        size_of::<OoxmlAttribute>()
    );
    assert!(
        size_of::<OoxmlElement>() <= 96,
        "OoxmlElement size {} > 96",
        size_of::<OoxmlElement>()
    );
}

#[test]
fn enumerates_all_96_typed_kinds_and_allocator_starts_at_one() {
    let unique: HashSet<NodeKind> = NodeKind::ALL_TYPED.iter().copied().collect();
    assert_eq!(unique.len(), 100);
    assert!(!unique.contains(&NodeKind::Generic));

    let mut alloc = NodeIdAllocator::new();
    assert_eq!(alloc.alloc().0, 1);
    assert_eq!(alloc.next_id().0, 2);

    let attr = OoxmlAttribute::wml("val", "single");
    assert_eq!(attr.namespace, XmlNamespace::Wml);
    assert_eq!(attr.prefix.as_deref(), Some("w"));
    let elem = OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Paragraph,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("p"),
        meta: None,
        attributes: Box::new([attr]),
        children: Box::new([]),
    };
    assert_eq!(elem.wml_attr("val"), Some("single"));
    assert!(OoxmlElement::is_preserved_child(NodeKind::BookmarkStart));
}
