#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_store::{OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlText, XmlNamespace};

#[test]
#[cfg(target_pointer_width = "64")]
fn compact_tree_type_size_budgets_hold_on_64_bit() {
    assert!(
        size_of::<OoxmlNode>() <= 16,
        "OoxmlNode size {} exceeds 16-byte budget",
        size_of::<OoxmlNode>()
    );
    assert!(
        size_of::<OoxmlText>() <= 24,
        "OoxmlText size {} exceeds 24-byte budget",
        size_of::<OoxmlText>()
    );
    assert!(
        size_of::<OoxmlAttribute>() <= 64,
        "OoxmlAttribute size {} exceeds 64-byte budget",
        size_of::<OoxmlAttribute>()
    );
    assert!(
        size_of::<OoxmlElement>() <= 96,
        "OoxmlElement size {} exceeds 96-byte budget",
        size_of::<OoxmlElement>()
    );
    assert!(
        size_of::<XmlNamespace>() <= 16,
        "XmlNamespace size {} exceeds 16-byte budget",
        size_of::<XmlNamespace>()
    );
}
