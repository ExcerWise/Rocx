//! `Arc`-shared canonical OOXML tree, 96-kind classifier, structural repair, validation, and `PartIndex`.

pub mod classify;
pub mod index;
pub mod node;
pub mod repair;
pub mod validate;

pub use classify::build_ooxml_part;
pub use index::{NodeLocation, PartIndex};
pub use node::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlAttributeKind, OoxmlElement,
    OoxmlNode, OoxmlPart, OoxmlText,
};
pub use validate::{validate_part, validate_part_delta};
