//! WordprocessingML style-definition model, inheritance chain, and authoring operations.

pub mod model;
pub mod ops;

pub use model::{
    LatentStyleException, LatentStylesSpec, MAX_STYLE_CHAIN_DEPTH, StyleDefinition, StyleKind,
    StyleNumPr, StyleTypography, TableStyleConditional, TableStyleRegion, get_style, list_styles,
    read_latent_styles, resolve_style_chain, validate_frame_pr_property,
};
pub use ops::{
    StyleImportReport, StyleOp, StylePatch, TableStylePatch, import_styles_from_template,
    remove_latent_style_exception, upsert_latent_style_exception, write_latent_styles,
};
