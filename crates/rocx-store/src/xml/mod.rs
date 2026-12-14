//! Bounded XML trust-boundary reader producing namespace-resolved raw XML trees.

pub mod reader;

pub use reader::{
    NamespaceBinding, RawXmlAttr, RawXmlElement, RawXmlNode, read_xml_bounded,
    read_xml_bounded_with_strict_flag,
};
