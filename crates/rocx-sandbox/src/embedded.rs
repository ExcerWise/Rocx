//! Worker-side sanitization and pre-decoding of embedded images, SVGs, fonts, OLE, and media.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{ImportWarning, ImportWarningKind, PartId};
use rocx_fonts::{DiscoveryMode, FontRegistry, MAX_EMBEDDED_FONT_BYTES, deobfuscate_odttf};
use rocx_layout::{
    MediaProbeMap, ProbedMediaInfo, probe_raster_dimensions, probe_raster_dpi, probe_svg_dimensions,
};
use rocx_paint_ir::{
    BrushStrokeStyle, DisplayCommand, MAX_BRUSH_STOPS, MAX_CUSTOM_DASH_ELEMENTS,
    MAX_IMAGE_DIMENSION_PX, MAX_LAYER_BLUR_RADIUS_PT, MAX_PAINT_COORD_PT,
    MAX_PAINT_STROKE_WIDTH_PT, MAX_PATTERN_TILE_DIM_PT, MAX_RASTER_PIXELS, PaintBrush,
    PaintGradientStop, PredecodedMediaCache, PredecodedMediaEntry, RasterImageData,
    decode_raster_image_scaled, kurbo, scaled_raster_dimensions, translate_svg_intrinsic,
};
use rocx_store::{
    EXECUTABLE_BLOCKLIST_EXTENSIONS, MAX_EMBEDDED_OBJECT_BYTES, OoxmlElement, OoxmlNode,
    OoxmlPackage, REL_TYPE_AUDIO, REL_TYPE_IMAGE, REL_TYPE_MEDIA, REL_TYPE_OLE_OBJECT,
    REL_TYPE_PACKAGE, REL_TYPE_VIDEO, TargetMode, XmlNamespace, has_executable_magic_bytes,
    part_name_key, remove_part, validate_media_filename_and_bytes, validate_ole_filename_and_bytes,
};

use crate::protocol::ValidatedEmbeddedFont;

const MAX_PREDECODED_MEDIA_BYTES: usize = 384 * 1024 * 1024;
/// Combined ceiling for raw package binary parts + predecoded media so the worker IPC
/// response stays safely beneath `SandboxPolicy::standard().max_ipc_response_bytes` (`512 MiB`)
/// after XML DOM and postcard framing overhead.
const IPC_PREDECODE_HEADROOM_BYTES: usize = 448 * 1024 * 1024;
const MAX_SVG_STATE_DEPTH: usize = 256;
const MAX_SVG_COMMANDS: usize = 100_000;

mod validate;
pub use self::validate::sanitize_embedded_elements;
pub(crate) use self::validate::validate_predecoded_media_cache;
#[cfg(test)]
pub(crate) use self::validate::validate_predecoded_svg_commands;
#[cfg(test)]
use self::validate::{
    RasterScalePlan, compute_raster_display_scale, effective_predecode_budget_bytes,
    estimate_predecoded_entry_bytes, is_image_part, ole_extension_passthrough_reason,
    sanitize_image_or_svg, sanitize_image_or_svg_with_budget, sanitize_image_or_svg_with_plan,
    try_insert_predecoded_with_budget,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SvgStackKind {
    Clip,
    Transform,
    Opacity,
    Layer,
}

/// Sanitized embedded artifacts produced inside the isolated sandbox worker.
#[derive(Debug, Default)]
pub struct SanitizedEmbeddedArtifacts {
    /// Pre-decoded raster images and pre-translated SVG display commands.
    pub predecoded_media: PredecodedMediaCache,
    /// Pre-probed natural dimensions for layout.
    pub preprobed_media: MediaProbeMap,
    /// De-obfuscated and SFNT-validated embedded font faces.
    pub validated_embedded_fonts: BTreeMap<PartId, ValidatedEmbeddedFont>,
}

struct FontPartRef {
    family: Option<String>,
    font_key: Option<String>,
}

const PASSTHROUGH_OFFICE_OLE_EXTENSIONS: &[&str] = &[
    "bin", "doc", "docm", "dot", "dotx", "dotm", "xls", "xlsb", "xlsm", "xlt", "xltx", "xltm",
    "ppt", "pptm", "pps", "ppsx", "ppsm", "pot", "potx", "potm", "sldx", "sldm", "vsd", "vsdx",
    "msg", "ods", "odp", "emf", "wmf",
];

#[cfg(test)]
mod tests;
