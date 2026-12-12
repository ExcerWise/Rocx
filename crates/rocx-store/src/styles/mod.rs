//! WordprocessingML style-definition model, inheritance chain, and authoring operations.

pub mod model;
pub mod ops;

pub use model::{
    MAX_STYLE_CHAIN_DEPTH, StyleDefinition, StyleKind, StyleNumPr, TableStyleConditional,
    TableStyleRegion, get_style, list_styles, resolve_style_chain, validate_frame_pr_property,
};
pub use ops::{
    StyleImportReport, StyleOp, StylePatch, TableStylePatch, import_styles_from_template,
};
