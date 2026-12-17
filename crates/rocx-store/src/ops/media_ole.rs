//! Security-hardened inert OLE attachment (`<w:object>`) and embedded media (`<a:videoFile>`,
//! `<a:audioFile>`, sanitized online media link cards) operations.

use std::collections::BTreeSet;
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId, ResourceLimits, sanitize_hyperlink_url};
use serde::{Deserialize, Serialize};

use crate::errors::StoreRejection;
use crate::namespaces::{OLE_OFFICE_NS, PrefixTag, ROCX_EXT_NS, ROCX_MEDIA_EXT_URI, XmlNamespace};
use crate::opc::{
    REL_TYPE_AUDIO, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_OLE_OBJECT, REL_TYPE_VIDEO,
    TargetMode,
};
use crate::opc_names::rels_part_for;
use crate::ops::drawing::{
    DrawingAnchorSpec, PicturePartsArgs, a_elem, allocate_media_part_id, allocate_unique_doc_pr_id,
    build_anchor_container, build_doc_pr, build_graphic_subtree, collect_drawing_rel_ids,
    ensure_drawing_ns_bindings, gc_removed_drawing_rel, map_store_err, push_unique_part,
    relative_media_target, unprefixed_attr, validate_emu_dimensions, validate_image_payload,
    validate_position_spec, validate_wrap_spec, wp_elem,
};
use crate::ops::lifecycle::part_exists_case_insensitive;
use crate::ops::links::RelsAttrBuilder;
use crate::ops::text::{
    InlineInsertOptions, insert_inline_nodes_at_offset, is_run_like, require_paragraph_editable,
};
use crate::ops::{
    AppliedOpSummary, ImpactClass, WmlBuilder, ancestor_sdt_lock, collect_subtree_ids,
    commit_part_to_package, ensure_ns_bindings_if_absent, find_element_in_part,
    find_element_indexed, has_revision_ancestor, is_rpr, replace_element_in_part,
    subtree_has_revision_markup,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{add_relationship, ensure_raw_part};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    PartIndex,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::{escape_xml, is_valid_xml_text};

/// Hard maximum embedded OLE or local audio/video payload size (`16 MiB`).
pub const MAX_EMBEDDED_OBJECT_BYTES: usize = 16 * 1024 * 1024;

/// OPC content type for embedded OLE binary parts (`word/embeddings/*.bin`).
pub const CONTENT_TYPE_OLE_OBJECT: &str = "application/vnd.openxmlformats-officedocument.oleObject";

/// Default poster width for embedded video cards (`240 pt` in EMUs).
pub const DEFAULT_VIDEO_POSTER_WIDTH_EMU: i64 = 240 * 12_700;
/// Default poster height for embedded video cards (`135 pt` in EMUs).
pub const DEFAULT_VIDEO_POSTER_HEIGHT_EMU: i64 = 135 * 12_700;
/// Default poster width for embedded audio cards (`220 pt` in EMUs).
pub const DEFAULT_AUDIO_POSTER_WIDTH_EMU: i64 = 220 * 12_700;
/// Default poster height for embedded audio cards (`56 pt` in EMUs).
pub const DEFAULT_AUDIO_POSTER_HEIGHT_EMU: i64 = 56 * 12_700;
/// Default card width for online media links (`240 pt` in EMUs).
pub const DEFAULT_ONLINE_MEDIA_WIDTH_EMU: i64 = 240 * 12_700;
/// Default card height for online media links (`110 pt` in EMUs).
pub const DEFAULT_ONLINE_MEDIA_HEIGHT_EMU: i64 = 110 * 12_700;

/// Strict executable / active script extension blocklist (case-insensitive).
pub const EXECUTABLE_BLOCKLIST_EXTENSIONS: &[&str] = &[
    "exe", "dll", "bat", "cmd", "ps1", "vbs", "vbe", "js", "jse", "wsf", "msi", "scr", "com",
    "pif", "hta", "cpl", "jar", "sh",
];

/// Allowlisted inert OLE attachment file extensions (case-insensitive).
pub const INERT_OLE_ALLOWLIST_EXTENSIONS: &[&str] = &[
    "pdf", "xlsx", "pptx", "docx", "csv", "txt", "json", "xml", "zip", "rtf", "odt",
];

/// Allowlisted embedded audio/video media file extensions (case-insensitive).
pub const MEDIA_ALLOWLIST_EXTENSIONS: &[&str] = &["mp4", "webm", "mp3", "wav", "ogg"];

const MAX_FILENAME_BYTES: usize = 255;
const MAX_URL_BYTES: usize = 2048;
const MAX_LABEL_CHARS: usize = 256;
const MAX_PROG_ID_CHARS: usize = 128;

const MACH_O_MAGICS: &[[u8; 4]] = &[
    [0xFE, 0xED, 0xFA, 0xCE],
    [0xCE, 0xFA, 0xED, 0xFE],
    [0xFE, 0xED, 0xFA, 0xCF],
    [0xCF, 0xFA, 0xED, 0xFE],
    [0xCA, 0xFE, 0xBA, 0xBE],
    [0xBE, 0xBA, 0xFE, 0xCA],
    [0xCA, 0xFE, 0xBA, 0xBF],
    [0xBF, 0xBA, 0xFE, 0xCA],
];

/// Kind of embedded OLE attachment or media card stored in the package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EmbeddedObjectKind {
    /// Inert binary OLE attachment (`<w:object>` -> `word/embeddings/oleObjectN.bin`).
    OleObject,
    /// Embedded local audio media (`<w:drawing>` + `<a:audioFile>` -> `word/media/mediaN.*`).
    Audio,
    /// Embedded local video media (`<w:drawing>` + `<a:videoFile>` -> `word/media/mediaN.*`).
    Video,
    /// Sanitized online media link card (`https://`/`http://`, never auto-fetched).
    OnlineMedia,
}

/// Optional custom poster image payload for [`EmbeddedMediaSpec::LocalMedia`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaPosterImage {
    /// Image MIME type (`image/png`, `image/jpeg`, `image/svg+xml`, etc.).
    pub content_type: String,
    /// Raw encoded image bytes.
    pub bytes: Vec<u8>,
}

/// Specification for [`crate::ops::TreeDocOp::InsertEmbeddedMedia`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EmbeddedMediaSpec {
    /// Local audio or video file payload (`.mp4`, `.webm`, `.mp3`, `.wav`, `.ogg`, `<= 16 MiB`).
    LocalMedia {
        /// Original filename (used for extension allowlist and card label).
        filename: String,
        /// Raw media payload bytes.
        bytes: Vec<u8>,
        /// Optional display label override.
        label: Option<String>,
        /// Optional poster width in EMUs.
        width_emu: Option<i64>,
        /// Optional poster height in EMUs.
        height_emu: Option<i64>,
        /// Optional sanitized poster image (`None` generates a clean vector SVG poster card).
        poster_image: Option<MediaPosterImage>,
        /// Optional floating anchor (`None` creates `<wp:inline>`).
        anchor: Option<DrawingAnchorSpec>,
    },
    /// Sanitized online media reference card (`https://` / `http://` only, never auto-fetched).
    OnlineMedia {
        /// Raw URL validated via `sanitize_hyperlink_url` (`https://` / `http://` only).
        url: String,
        /// Optional display title/label.
        title: Option<String>,
        /// Optional card width in EMUs.
        width_emu: Option<i64>,
        /// Optional card height in EMUs.
        height_emu: Option<i64>,
        /// Optional floating anchor (`None` creates `<wp:inline>`).
        anchor: Option<DrawingAnchorSpec>,
    },
}

/// Specification for [`crate::ops::TreeDocOp::UpdateEmbeddedObject`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EmbeddedObjectUpdateSpec {
    /// Updates an inert `<w:object>` attachment's icon aspect flag (`DrawAspect="Icon"|"Content"`).
    Ole {
        /// `true` shows compact icon/badge aspect; `false` stores `"Content"` aspect.
        display_as_icon: bool,
    },
    /// Updates an embedded audio/video media card's display label and/or poster image.
    Media {
        /// Optional updated display label (`None` leaves existing label intact unless `Some("")` resets to filename).
        label: Option<String>,
        /// Optional replacement poster image payload (`None` preserves existing poster).
        poster_image: Option<MediaPosterImage>,
    },
    /// Updates an online media card's sanitized URL and display title in place.
    OnlineMedia {
        /// Updated `https://` / `http://` URL validated via `sanitize_hyperlink_url`.
        url: String,
        /// Optional updated display title/label.
        title: Option<String>,
    },
}

/// Read-only inspection summary for an embedded OLE object or media/online-media card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddedObjectSummary {
    /// Target `<w:object>` or `<w:drawing>` [`NodeId`].
    pub node_id: NodeId,
    /// Owning OPC story [`PartId`] (`word/document.xml`, header, footer, etc.).
    pub part_id: PartId,
    /// Owning paragraph [`NodeId`], if known.
    pub paragraph_id: Option<NodeId>,
    /// Classification (`OleObject`, `Audio`, `Video`, `OnlineMedia`).
    pub kind: EmbeddedObjectKind,
    /// Display filename or media title.
    pub label: String,
    /// Original sanitized filename (if file-backed).
    pub filename: Option<String>,
    /// Short uppercase kind badge (`"PDF"`, `"XLSX"`, `"MP4"`, `"MP3"`, `"WEB"`, `"OLE"`).
    pub kind_badge: String,
    /// Human-readable size or host subtitle (`"12 KB"`, `"1.4 MB"`, `"example.com"`).
    pub size_label: String,
    /// Embedded payload size in bytes (`0` for `OnlineMedia`).
    pub size_bytes: usize,
    /// OLE `ProgID` when `kind == OleObject`.
    pub prog_id: Option<String>,
    /// Sanitized `https://` / `http://` URL when `kind == OnlineMedia`.
    pub online_url: Option<String>,
    /// Internal OPC target part path (for example `word/embeddings/oleObject1.bin`), if file-backed.
    pub target_part: Option<PartId>,
    /// Whether `DrawAspect="Icon"` is set on `<o:OLEObject>`.
    pub display_as_icon: bool,
}

mod ole_object;
pub(crate) use self::ole_object::apply_insert_ole_object;
use self::ole_object::{
    allocate_numbered_part_id, attach_hlink_click_to_doc_pr, attach_media_ext_to_blip,
    check_payload_bounds_and_magic, check_raw_memory_budget, poster_backdrop_svg, rocx_ext_elem,
    url_host_label, validate_optional_label,
};
pub use self::ole_object::{
    default_prog_id_for_ext, format_byte_size_label, has_executable_magic_bytes,
    sanitize_online_media_url, validate_leaf_filename, validate_media_filename_and_bytes,
    validate_ole_filename_and_bytes,
};

mod media;
pub(crate) use self::media::{apply_delete_embedded_object, apply_insert_embedded_media};
use self::media::{
    apply_update_local_media_card, apply_update_ole_object, apply_update_online_media_card,
};

mod media_drawing_summary;
pub(crate) use self::media_drawing_summary::apply_update_embedded_object;
use self::media_drawing_summary::{drawing_has_media_marker, find_descendant};
pub use self::media_drawing_summary::{
    extract_embedded_object_bytes, extract_embedded_object_bytes_in_part, list_embedded_objects,
    read_embedded_object_summary, safe_svg_label,
};

pub(crate) struct OleInsertArgs<'a> {
    pub paragraph_id: NodeId,
    pub offset: usize,
    pub filename: &'a str,
    pub bytes: &'a [u8],
    pub prog_id: Option<&'a str>,
    pub display_as_icon: bool,
}

struct MediaExtMeta<'a> {
    kind: EmbeddedObjectKind,
    filename: Option<&'a str>,
    kind_badge: &'a str,
    size_bytes: usize,
    label: &'a str,
    media_rel_id: Option<&'a str>,
    online_url: Option<&'a str>,
}

struct PreparedMediaPayload {
    kind: EmbeddedObjectKind,
    width_emu: i64,
    height_emu: i64,
    label: String,
    kind_badge: String,
    filename: Option<String>,
    size_bytes: usize,
    media_part: Option<PartId>,
    media_rid: Option<String>,
    poster_part: PartId,
    poster_rid: String,
    link_rid: Option<String>,
    online_url: Option<String>,
    anchor: Option<DrawingAnchorSpec>,
}

struct UpdateTarget<'a> {
    target_part: &'a PartId,
    part: &'a OoxmlPart,
    elem: &'a Arc<OoxmlElement>,
}
