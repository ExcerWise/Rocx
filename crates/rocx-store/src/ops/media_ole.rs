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

/// Returns `true` when `bytes` begins with an executable binary or script signature (`MZ`, `ELF`, Mach-O, shebang).
#[must_use]
pub fn has_executable_magic_bytes(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"MZ") || bytes.starts_with(b"\x7FELF") {
        return true;
    }
    if bytes.len() >= 4 && MACH_O_MAGICS.iter().any(|magic| bytes.starts_with(magic)) {
        return true;
    }
    let after_bom = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    after_bom.starts_with(b"#!")
}

fn is_reserved_dos_name(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or("");
    if base.eq_ignore_ascii_case("CON")
        || base.eq_ignore_ascii_case("PRN")
        || base.eq_ignore_ascii_case("AUX")
        || base.eq_ignore_ascii_case("NUL")
    {
        return true;
    }
    let bytes = base.as_bytes();
    bytes.len() == 4
        && matches!(bytes[3], b'1'..=b'9')
        && (base[..3].eq_ignore_ascii_case("COM") || base[..3].eq_ignore_ascii_case("LPT"))
}

/// Validates a leaf filename and extracts its lowercase ASCII extension without leading `.`.
pub fn validate_leaf_filename(raw: &str) -> Result<(String, String), StoreRejection> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_FILENAME_BYTES
        || !is_valid_xml_text(trimmed)
        || trimmed.chars().any(char::is_control)
        || trimmed.contains(['/', '\\', ':', '\0'])
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains("..")
        || trimmed.ends_with('.')
        || raw != trimmed
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "invalid attachment filename `{raw}`"
        )));
    }
    let Some((stem, ext)) = trimmed.rsplit_once('.') else {
        return Err(StoreRejection::InvalidArgs(format!(
            "attachment filename `{trimmed}` must include an allowlisted extension"
        )));
    };
    if stem.is_empty() || ext.is_empty() || !ext.is_ascii() || is_reserved_dos_name(stem) {
        return Err(StoreRejection::InvalidArgs(format!(
            "invalid attachment filename `{trimmed}`"
        )));
    }
    let ext_lower = ext.to_ascii_lowercase();
    if EXECUTABLE_BLOCKLIST_EXTENSIONS.contains(&ext_lower.as_str()) {
        return Err(StoreRejection::InvalidArgs(format!(
            "executable or script extension `.{ext_lower}` is blocked by security policy"
        )));
    }
    Ok((trimmed.to_owned(), ext_lower))
}

fn check_payload_bounds_and_magic(bytes: &[u8]) -> Result<(), StoreRejection> {
    if bytes.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "embedded payload cannot be empty".to_owned(),
        ));
    }
    if bytes.len() > MAX_EMBEDDED_OBJECT_BYTES {
        return Err(StoreRejection::InvalidArgs(format!(
            "embedded payload ({} bytes) exceeds 16 MiB limit ({MAX_EMBEDDED_OBJECT_BYTES} bytes)",
            bytes.len()
        )));
    }
    if has_executable_magic_bytes(bytes) {
        return Err(StoreRejection::InvalidArgs(
            "executable binary or script header detected in embedded payload".to_owned(),
        ));
    }
    Ok(())
}

/// Validates an inert OLE attachment filename and payload bytes against allowlist, blocklist, magic bytes, and 16 MiB cap.
pub fn validate_ole_filename_and_bytes(
    filename: &str,
    bytes: &[u8],
) -> Result<(String, &'static str), StoreRejection> {
    let (clean_name, ext_lower) = validate_leaf_filename(filename)?;
    let Some(&canon_ext) = INERT_OLE_ALLOWLIST_EXTENSIONS
        .iter()
        .find(|&&allowed| allowed == ext_lower)
    else {
        return Err(StoreRejection::InvalidArgs(format!(
            "extension `.{ext_lower}` is not in the inert OLE attachment allowlist"
        )));
    };
    check_payload_bounds_and_magic(bytes)?;
    Ok((clean_name, canon_ext))
}

/// Validates a local audio/video media filename and payload bytes against allowlist, blocklist, magic bytes, and 16 MiB cap.
pub fn validate_media_filename_and_bytes(
    filename: &str,
    bytes: &[u8],
) -> Result<(String, &'static str, &'static str, bool), StoreRejection> {
    let (clean_name, ext_lower) = validate_leaf_filename(filename)?;
    let (canon_ext, mime, is_video) = match ext_lower.as_str() {
        "mp4" => ("mp4", "video/mp4", true),
        "webm" => ("webm", "video/webm", true),
        "mp3" => ("mp3", "audio/mpeg", false),
        "wav" => ("wav", "audio/wav", false),
        "ogg" => ("ogg", "audio/ogg", false),
        _ => {
            return Err(StoreRejection::InvalidArgs(format!(
                "extension `.{ext_lower}` is not in the embedded media allowlist"
            )));
        }
    };
    check_payload_bounds_and_magic(bytes)?;
    Ok((clean_name, canon_ext, mime, is_video))
}

/// Strictly validates an online media URL (`https://` or `http://` only via `sanitize_hyperlink_url`).
pub fn sanitize_online_media_url(raw: &str) -> Result<String, StoreRejection> {
    let Some(clean) = sanitize_hyperlink_url(raw) else {
        return Err(StoreRejection::InvalidArgs(
            "online media URL rejected by security sanitizer".to_owned(),
        ));
    };
    if !(clean.starts_with("https://") || clean.starts_with("http://")) {
        return Err(StoreRejection::InvalidArgs(
            "online media URL must use http:// or https://".to_owned(),
        ));
    }
    if clean.len() > MAX_URL_BYTES || !is_valid_xml_text(&clean) {
        return Err(StoreRejection::InvalidArgs(
            "online media URL exceeds length limit or contains invalid XML characters".to_owned(),
        ));
    }
    Ok(clean)
}

/// Formats a byte count into a compact human-readable label (`"512 B"`, `"12 KB"`, `"1.4 MB"`).
#[must_use]
pub fn format_byte_size_label(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        let kb = (bytes + 512) / 1024;
        format!("{kb} KB")
    } else {
        let tenths = (bytes * 10 + (1024 * 1024 / 2)) / (1024 * 1024);
        format!("{}.{} MB", tenths / 10, tenths % 10)
    }
}

/// Returns the default inert OLE `ProgID` for an allowlisted file extension.
#[must_use]
pub fn default_prog_id_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "pdf" => "AcroExch.Document",
        "xlsx" => "Excel.Sheet.12",
        "pptx" => "PowerPoint.Show.12",
        "docx" => "Word.Document.12",
        "rtf" => "Word.RTF.8",
        "odt" => "opendocument.WriterDocument.1",
        _ => "Package",
    }
}

fn check_raw_memory_budget(pkg: &OoxmlPackage, add_bytes: usize) -> Result<(), StoreRejection> {
    let current_raw: usize = pkg.raw_parts().values().map(Vec::len).sum();
    if current_raw.saturating_add(add_bytes) > ResourceLimits::DEFAULT.max_memory_bytes {
        return Err(StoreRejection::InvalidArgs(
            "adding embedded payload exceeds max_memory_bytes limit".to_owned(),
        ));
    }
    Ok(())
}

fn validate_optional_label(label: Option<&str>) -> Result<Option<String>, StoreRejection> {
    let Some(raw) = label else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > MAX_LABEL_CHARS || !is_valid_xml_text(trimmed) {
        return Err(StoreRejection::InvalidArgs(
            "media label must be <= 256 valid XML 1.0 characters".to_owned(),
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

fn validate_prog_id(raw: Option<&str>, ext: &str) -> Result<String, StoreRejection> {
    let Some(val) = raw else {
        return Ok(default_prog_id_for_ext(ext).to_owned());
    };
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Ok(default_prog_id_for_ext(ext).to_owned());
    }
    if trimmed.chars().count() > MAX_PROG_ID_CHARS
        || trimmed.chars().any(char::is_control)
        || !is_valid_xml_text(trimmed)
    {
        return Err(StoreRejection::InvalidArgs(
            "OLE ProgID must be <= 128 valid XML 1.0 characters".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

fn allocate_numbered_part_id(
    pkg: &OoxmlPackage,
    prefix: &str,
    ext: &str,
) -> Result<PartId, StoreRejection> {
    for idx in 1u32..100_000 {
        let candidate = format!("{prefix}{idx}.{ext}");
        if !part_exists_case_insensitive(pkg, &candidate) {
            return PartId::new(candidate)
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    Err(StoreRejection::InvalidOperation(format!(
        "exhausted OPC part identifiers under `{prefix}`"
    )))
}

fn url_host_label(url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if host.is_empty() {
        "online".to_owned()
    } else {
        host.to_owned()
    }
}

fn poster_backdrop_svg(kind: EmbeddedObjectKind, w_pt: i64, h_pt: i64) -> Vec<u8> {
    let fill = match kind {
        EmbeddedObjectKind::Video => "#0F172A",
        EmbeddedObjectKind::Audio => "#1E293B",
        EmbeddedObjectKind::OnlineMedia => "#172554",
        EmbeddedObjectKind::OleObject => "#334155",
    };
    let accent = match kind {
        EmbeddedObjectKind::Video => "#2563EB",
        EmbeddedObjectKind::Audio => "#0D9488",
        EmbeddedObjectKind::OnlineMedia => "#4F46E5",
        EmbeddedObjectKind::OleObject => "#475569",
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w_pt} {h_pt}" width="{w_pt}" height="{h_pt}"><rect width="{w_pt}" height="{h_pt}" rx="8" fill="{fill}"/><rect x="1" y="1" width="{}" height="{}" rx="7" fill="none" stroke="{accent}" stroke-width="1.5" stroke-opacity="0.65"/></svg>"#,
        (w_pt - 2).max(1),
        (h_pt - 2).max(1),
    )
    .into_bytes()
}

fn rocx_ext_elem(
    alloc: &mut NodeIdAllocator,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(
            Some(Arc::from("rocx")),
            Arc::from([NamespaceBinding {
                prefix: "rocx".to_owned(),
                namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
            }]),
        ),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

fn ole_office_elem(
    alloc: &mut NodeIdAllocator,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(OLE_OFFICE_NS),
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(
            Some(Arc::from("o")),
            Arc::from([NamespaceBinding {
                prefix: "o".to_owned(),
                namespace: XmlNamespace::from_uri(OLE_OFFICE_NS),
            }]),
        ),
        attributes: attrs.into_boxed_slice(),
        children: Box::new([]),
    })
}

pub(crate) struct OleInsertArgs<'a> {
    pub paragraph_id: NodeId,
    pub offset: usize,
    pub filename: &'a str,
    pub bytes: &'a [u8],
    pub prog_id: Option<&'a str>,
    pub display_as_icon: bool,
}

pub(crate) fn apply_insert_ole_object(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: OleInsertArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let OleInsertArgs {
        paragraph_id,
        offset,
        filename,
        bytes,
        prog_id,
        display_as_icon,
    } = args;
    let (clean_name, ext) = validate_ole_filename_and_bytes(filename, bytes)?;
    check_raw_memory_budget(pkg, bytes.len())?;
    let resolved_prog_id = validate_prog_id(prog_id, ext)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para =
        require_paragraph_editable(&part, index, paragraph_id, offset, offset, true)?.clone();

    let emb_id = allocate_numbered_part_id(pkg, "word/embeddings/oleObject", "bin")?;
    let rel_target = relative_media_target(target_part, &emb_id);
    ensure_raw_part(pkg, emb_id.clone(), CONTENT_TYPE_OLE_OBJECT, bytes.to_vec())
        .map_err(map_store_err)?;
    let rel_id = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_OLE_OBJECT,
        &rel_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let builder = WmlBuilder::for_part(&part);
    let rels_builder = RelsAttrBuilder::for_part(&part);
    let doc_pr_id = allocate_unique_doc_pr_id(&part);
    let badge = ext.to_ascii_uppercase();
    let draw_aspect = if display_as_icon { "Icon" } else { "Content" };
    let icon_flag = if display_as_icon { "1" } else { "0" };

    let ole_elem = ole_office_elem(
        alloc,
        "OLEObject",
        vec![
            unprefixed_attr("Type", "Embed"),
            unprefixed_attr("ProgID", resolved_prog_id),
            unprefixed_attr("DrawAspect", draw_aspect),
            unprefixed_attr("ObjectID", format!("_{doc_pr_id}")),
            rels_builder.attr("id", &rel_id),
        ],
    );
    let meta_elem = rocx_ext_elem(
        alloc,
        "attachment",
        vec![
            unprefixed_attr("filename", clean_name.as_str()),
            unprefixed_attr("kindBadge", badge.as_str()),
            unprefixed_attr("sizeBytes", bytes.len().to_string()),
            unprefixed_attr("displayAsIcon", icon_flag),
        ],
        Vec::new(),
    );

    let obj_id = alloc.alloc();
    let raw_obj = builder.elem(
        obj_id,
        NodeKind::EmbeddedObject,
        "object",
        vec![
            builder.attr("dxaOrig", "3600"),
            builder.attr("dyaOrig", "960"),
        ],
        vec![OoxmlNode::Element(ole_elem), OoxmlNode::Element(meta_elem)],
    );
    let with_ns = ensure_ns_bindings_if_absent(
        &part,
        raw_obj,
        &[
            ("o", XmlNamespace::from_uri(OLE_OFFICE_NS)),
            ("rocx", XmlNamespace::from_uri(ROCX_EXT_NS)),
        ],
    );
    let obj_elem = rels_builder.with_rels_binding_if_needed(with_ns);
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(obj_elem)],
    );

    let updated_para = insert_inline_nodes_at_offset(
        &para,
        offset,
        vec![OoxmlNode::Element(run)],
        InlineInsertOptions {
            allow_inside_hyperlink: true,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone(), emb_id];
    if let Ok(rels_part) = rels_part_for(Some(target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }
    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![obj_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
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

fn attach_media_ext_to_blip(
    elem: &Arc<OoxmlElement>,
    meta: &MediaExtMeta<'_>,
    rels_builder: &RelsAttrBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if elem.kind == NodeKind::PictureBlip {
        let mut ext_children = Vec::new();
        if let Some(m_rid) = meta.media_rel_id {
            let tag = match meta.kind {
                EmbeddedObjectKind::Audio => "audioFile",
                _ => "videoFile",
            };
            ext_children.push(OoxmlNode::Element(a_elem(
                alloc,
                NodeKind::Generic,
                tag,
                vec![rels_builder.attr("link", m_rid)],
                Vec::new(),
            )));
        }
        let kind_str = match meta.kind {
            EmbeddedObjectKind::Audio => "audio",
            EmbeddedObjectKind::Video => "video",
            EmbeddedObjectKind::OnlineMedia => "online",
            EmbeddedObjectKind::OleObject => "ole",
        };
        let mut rocx_attrs = vec![
            unprefixed_attr("kind", kind_str),
            unprefixed_attr("kindBadge", meta.kind_badge),
            unprefixed_attr("label", meta.label),
            unprefixed_attr("sizeBytes", meta.size_bytes.to_string()),
        ];
        if let Some(fname) = meta.filename {
            rocx_attrs.push(unprefixed_attr("filename", fname));
        }
        if let Some(url) = meta.online_url {
            rocx_attrs.push(unprefixed_attr("url", url));
        }
        ext_children.push(OoxmlNode::Element(rocx_ext_elem(
            alloc,
            "media",
            rocx_attrs,
            Vec::new(),
        )));

        let ext_node = OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "ext",
            vec![unprefixed_attr("uri", ROCX_MEDIA_EXT_URI)],
            ext_children,
        ));
        let mut children = elem.children.to_vec();
        children.push(OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "extLst",
            Vec::new(),
            vec![ext_node],
        )));
        return elem.with_children(children);
    }

    let mut changed = false;
    let next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let updated = attach_media_ext_to_blip(ce, meta, rels_builder, alloc);
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

fn attach_hlink_click_to_doc_pr(
    doc_pr: Arc<OoxmlElement>,
    link_rid: &str,
    rels_builder: &RelsAttrBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let hlink = a_elem(
        alloc,
        NodeKind::Generic,
        "hlinkClick",
        vec![rels_builder.attr("id", link_rid)],
        Vec::new(),
    );
    let mut children = doc_pr.children.to_vec();
    children.push(OoxmlNode::Element(hlink));
    doc_pr.with_children(children)
}

fn build_media_drawing_node(
    part: &OoxmlPart,
    poster_rid: &str,
    link_rid: Option<&str>,
    meta: &MediaExtMeta<'_>,
    dims: (i64, i64),
    anchor: Option<&DrawingAnchorSpec>,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Arc<OoxmlElement>) {
    let (width_emu, height_emu) = dims;
    let builder = WmlBuilder::for_part(part);
    let rels_builder = RelsAttrBuilder::for_part(part);
    let doc_pr_id = allocate_unique_doc_pr_id(part);
    let extent = wp_elem(
        alloc,
        NodeKind::DrawingExtent,
        "extent",
        vec![
            unprefixed_attr("cx", width_emu.to_string()),
            unprefixed_attr("cy", height_emu.to_string()),
        ],
        Vec::new(),
    );
    let mut doc_pr = build_doc_pr(doc_pr_id, meta.label, Some(meta.label), alloc);
    if let Some(lrid) = link_rid {
        doc_pr = attach_hlink_click_to_doc_pr(doc_pr, lrid, &rels_builder, alloc);
    }
    let graphic = build_graphic_subtree(
        &PicturePartsArgs {
            doc_pr_id,
            name: meta.label,
            alt_text: Some(meta.label),
            width_emu,
            height_emu,
            rel_id: poster_rid,
            rels_builder: &rels_builder,
        },
        alloc,
    );
    let graphic_with_media = attach_media_ext_to_blip(&graphic, meta, &rels_builder, alloc);

    let container = match anchor {
        Some(spec) => {
            build_anchor_container(spec, extent, None, doc_pr, None, graphic_with_media, alloc)
        }
        None => wp_elem(
            alloc,
            NodeKind::InlineDrawing,
            "inline",
            vec![
                unprefixed_attr("distT", "0"),
                unprefixed_attr("distB", "0"),
                unprefixed_attr("distL", "0"),
                unprefixed_attr("distR", "0"),
            ],
            vec![
                OoxmlNode::Element(extent),
                OoxmlNode::Element(doc_pr),
                OoxmlNode::Element(graphic_with_media),
            ],
        ),
    };
    let drawing_id = alloc.alloc();
    let with_dml = ensure_drawing_ns_bindings(
        part,
        builder.elem(
            drawing_id,
            NodeKind::Drawing,
            "drawing",
            Vec::new(),
            vec![OoxmlNode::Element(container)],
        ),
        &rels_builder,
    );
    let drawing = ensure_ns_bindings_if_absent(
        part,
        with_dml,
        &[("rocx", XmlNamespace::from_uri(ROCX_EXT_NS))],
    );
    (drawing_id, drawing)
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

fn prepare_local_media_parts(
    pkg: &mut OoxmlPackage,
    target_part: &PartId,
    spec: &EmbeddedMediaSpec,
) -> Result<PreparedMediaPayload, StoreRejection> {
    let EmbeddedMediaSpec::LocalMedia {
        filename,
        bytes,
        label,
        width_emu,
        height_emu,
        poster_image,
        anchor,
    } = spec
    else {
        return Err(StoreRejection::InvalidOperation(
            "expected LocalMedia spec".to_owned(),
        ));
    };

    let (clean_name, ext, mime, is_video) = validate_media_filename_and_bytes(filename, bytes)?;
    check_raw_memory_budget(pkg, bytes.len())?;
    let clean_label =
        validate_optional_label(label.as_deref())?.unwrap_or_else(|| clean_name.clone());

    let (def_w, def_h) = if is_video {
        (
            DEFAULT_VIDEO_POSTER_WIDTH_EMU,
            DEFAULT_VIDEO_POSTER_HEIGHT_EMU,
        )
    } else {
        (
            DEFAULT_AUDIO_POSTER_WIDTH_EMU,
            DEFAULT_AUDIO_POSTER_HEIGHT_EMU,
        )
    };
    let w_emu = width_emu.unwrap_or(def_w);
    let h_emu = height_emu.unwrap_or(def_h);
    validate_emu_dimensions(w_emu, h_emu)?;

    let kind = if is_video {
        EmbeddedObjectKind::Video
    } else {
        EmbeddedObjectKind::Audio
    };

    let (poster_mime, poster_ext, poster_bytes) = match poster_image {
        Some(poster) => {
            let (pmime, pext) = validate_image_payload(pkg, &poster.content_type, &poster.bytes)?;
            (pmime, pext, poster.bytes.clone())
        }
        None => {
            let w_pt = (w_emu / 12_700).max(60);
            let h_pt = (h_emu / 12_700).max(36);
            (
                "image/svg+xml",
                "svg",
                poster_backdrop_svg(kind, w_pt, h_pt),
            )
        }
    };

    let media_id = allocate_numbered_part_id(pkg, "word/media/media", ext)?;
    let media_target = relative_media_target(target_part, &media_id);
    ensure_raw_part(pkg, media_id.clone(), mime, bytes.clone()).map_err(map_store_err)?;
    let media_rel_type = if is_video {
        REL_TYPE_VIDEO
    } else {
        REL_TYPE_AUDIO
    };
    let media_rid = add_relationship(
        pkg,
        Some(target_part),
        media_rel_type,
        &media_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let poster_id = allocate_media_part_id(pkg, poster_ext)?;
    let poster_target = relative_media_target(target_part, &poster_id);
    ensure_raw_part(pkg, poster_id.clone(), poster_mime, poster_bytes).map_err(map_store_err)?;
    let poster_rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_IMAGE,
        &poster_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    Ok(PreparedMediaPayload {
        kind,
        width_emu: w_emu,
        height_emu: h_emu,
        label: clean_label,
        kind_badge: ext.to_ascii_uppercase(),
        filename: Some(clean_name),
        size_bytes: bytes.len(),
        media_part: Some(media_id),
        media_rid: Some(media_rid),
        poster_part: poster_id,
        poster_rid,
        link_rid: None,
        online_url: None,
        anchor: anchor.clone(),
    })
}

fn prepare_online_media_parts(
    pkg: &mut OoxmlPackage,
    target_part: &PartId,
    spec: &EmbeddedMediaSpec,
) -> Result<PreparedMediaPayload, StoreRejection> {
    let EmbeddedMediaSpec::OnlineMedia {
        url,
        title,
        width_emu,
        height_emu,
        anchor,
    } = spec
    else {
        return Err(StoreRejection::InvalidOperation(
            "expected OnlineMedia spec".to_owned(),
        ));
    };

    let clean_url = sanitize_online_media_url(url)?;
    let clean_title =
        validate_optional_label(title.as_deref())?.unwrap_or_else(|| url_host_label(&clean_url));
    let w_emu = width_emu.unwrap_or(DEFAULT_ONLINE_MEDIA_WIDTH_EMU);
    let h_emu = height_emu.unwrap_or(DEFAULT_ONLINE_MEDIA_HEIGHT_EMU);
    validate_emu_dimensions(w_emu, h_emu)?;

    let w_pt = (w_emu / 12_700).max(80);
    let h_pt = (h_emu / 12_700).max(44);
    let poster_bytes = poster_backdrop_svg(EmbeddedObjectKind::OnlineMedia, w_pt, h_pt);

    let poster_id = allocate_media_part_id(pkg, "svg")?;
    let poster_target = relative_media_target(target_part, &poster_id);
    ensure_raw_part(pkg, poster_id.clone(), "image/svg+xml", poster_bytes)
        .map_err(map_store_err)?;
    let poster_rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_IMAGE,
        &poster_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;
    let link_rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_HYPERLINK,
        &clean_url,
        TargetMode::External,
    )
    .map_err(map_store_err)?;

    Ok(PreparedMediaPayload {
        kind: EmbeddedObjectKind::OnlineMedia,
        width_emu: w_emu,
        height_emu: h_emu,
        label: clean_title,
        kind_badge: "WEB".to_owned(),
        filename: None,
        size_bytes: 0,
        media_part: None,
        media_rid: None,
        poster_part: poster_id,
        poster_rid,
        link_rid: Some(link_rid),
        online_url: Some(clean_url),
        anchor: anchor.clone(),
    })
}

pub(crate) fn apply_insert_embedded_media(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    spec: &EmbeddedMediaSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let anchor_opt = match spec {
        EmbeddedMediaSpec::LocalMedia { anchor, .. }
        | EmbeddedMediaSpec::OnlineMedia { anchor, .. } => anchor.as_ref(),
    };
    if let Some(anc) = anchor_opt {
        validate_position_spec(anc.position)?;
        validate_wrap_spec(&anc.wrap, false)?;
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para =
        require_paragraph_editable(&part, index, paragraph_id, offset, offset, true)?.clone();

    let prepared = match spec {
        EmbeddedMediaSpec::LocalMedia { .. } => prepare_local_media_parts(pkg, target_part, spec)?,
        EmbeddedMediaSpec::OnlineMedia { .. } => {
            prepare_online_media_parts(pkg, target_part, spec)?
        }
    };

    let meta = MediaExtMeta {
        kind: prepared.kind,
        filename: prepared.filename.as_deref(),
        kind_badge: &prepared.kind_badge,
        size_bytes: prepared.size_bytes,
        label: &prepared.label,
        media_rel_id: prepared.media_rid.as_deref(),
        online_url: prepared.online_url.as_deref(),
    };
    let (drawing_id, drawing) = build_media_drawing_node(
        &part,
        &prepared.poster_rid,
        prepared.link_rid.as_deref(),
        &meta,
        (prepared.width_emu, prepared.height_emu),
        prepared.anchor.as_ref(),
        alloc,
    );

    let builder = WmlBuilder::for_part(&part);
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(drawing)],
    );
    let updated_para = insert_inline_nodes_at_offset(
        &para,
        offset,
        vec![OoxmlNode::Element(run)],
        InlineInsertOptions {
            allow_inside_hyperlink: true,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone(), prepared.poster_part];
    if let Some(mp) = prepared.media_part {
        push_unique_part(&mut touched_parts, mp);
    }
    if let Ok(rels_part) = rels_part_for(Some(target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![drawing_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(crate) fn apply_delete_embedded_object(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    node_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let elem = find_element_indexed(&part, index, node_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let is_supported = elem.kind == NodeKind::EmbeddedObject
        || (elem.kind == NodeKind::Drawing && drawing_has_media_marker(&elem));
    if !is_supported {
        return Err(StoreRejection::InvalidOperation(
            "target node must be an embedded <w:object> or media <w:drawing>".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, node_id) || subtree_has_revision_markup(&elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, node_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let mut rids = Vec::new();
    collect_drawing_rel_ids(&elem, &mut rids);

    let loc = index
        .location(node_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let run_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let run = find_element_indexed(&part, index, run_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let mut next_run_children = run.children.to_vec();
    next_run_children.remove(loc.child_index);

    let run_now_empty = is_run_like(&run)
        && !next_run_children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| !is_rpr(e));

    let mut deleted = Vec::new();
    let (updated_part, dirty_node) = if run_now_empty
        && let Some(run_loc) = index.location(run_id)
        && let Some(parent_id) = run_loc.parent
    {
        collect_subtree_ids(&run, &mut deleted);
        let parent = find_element_indexed(&part, index, parent_id)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let mut p_ch = parent.children.to_vec();
        p_ch.remove(run_loc.child_index);
        (
            replace_element_in_part(&part, index, parent_id, parent.with_children(p_ch))?,
            parent_id,
        )
    } else {
        collect_subtree_ids(&elem, &mut deleted);
        (
            replace_element_in_part(&part, index, run_id, run.with_children(next_run_children))?,
            run_id,
        )
    };

    let mut touched_parts = vec![target_part.clone()];
    for rid in &rids {
        gc_removed_drawing_rel(pkg, &updated_part, target_part, rid, &mut touched_parts)?;
    }

    commit_part_to_package(pkg, index, updated_part);
    let impact = if touched_parts.len() > 1 {
        ImpactClass::Global
    } else {
        ImpactClass::TextLocal
    };
    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![dirty_node],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts,
    })
}

fn upsert_attr(attrs: &[OoxmlAttribute], replacement: OoxmlAttribute) -> Vec<OoxmlAttribute> {
    let mut out = Vec::with_capacity(attrs.len() + 1);
    let mut replaced = false;
    for attr in attrs {
        if attr.namespace == replacement.namespace && attr.local_name == replacement.local_name {
            if !replaced {
                out.push(replacement.clone());
                replaced = true;
            }
        } else {
            out.push(attr.clone());
        }
    }
    if !replaced {
        out.push(replacement);
    }
    out
}

fn rewrite_descendants(
    elem: &Arc<OoxmlElement>,
    transform: &mut dyn FnMut(&Arc<OoxmlElement>) -> Option<Arc<OoxmlElement>>,
) -> Arc<OoxmlElement> {
    let mut next_children = Vec::with_capacity(elem.children.len());
    let mut any_changed = false;
    for ch in &elem.children {
        if let OoxmlNode::Element(ce) = ch {
            let rewritten = rewrite_descendants(ce, transform);
            if !Arc::ptr_eq(&rewritten, ce) {
                any_changed = true;
            }
            next_children.push(OoxmlNode::Element(rewritten));
        } else {
            next_children.push(ch.clone());
        }
    }
    let cur = if any_changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    };
    transform(&cur).unwrap_or(cur)
}

struct UpdateTarget<'a> {
    target_part: &'a PartId,
    part: &'a OoxmlPart,
    elem: &'a Arc<OoxmlElement>,
}

fn apply_update_ole_object(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target: &UpdateTarget<'_>,
    display_as_icon: bool,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let draw_aspect = if display_as_icon { "Icon" } else { "Content" };
    let icon_flag = if display_as_icon { "1" } else { "0" };
    let has_rocx_att = find_descendant(target.elem, &|e| {
        e.local_name.as_ref() == "attachment" && e.namespace.as_str() == ROCX_EXT_NS
    })
    .is_some();

    let mut updated_elem = rewrite_descendants(target.elem, &mut |el| {
        if el.namespace.as_str() == OLE_OFFICE_NS && el.local_name.as_ref() == "OLEObject" {
            let attrs = upsert_attr(&el.attributes, unprefixed_attr("DrawAspect", draw_aspect));
            return Some(el.with_attributes(attrs));
        }
        if el.namespace.as_str() == ROCX_EXT_NS && el.local_name.as_ref() == "attachment" {
            let attrs = upsert_attr(&el.attributes, unprefixed_attr("displayAsIcon", icon_flag));
            return Some(el.with_attributes(attrs));
        }
        None
    });

    if !has_rocx_att {
        let mut children = updated_elem.children.to_vec();
        children.push(OoxmlNode::Element(rocx_ext_elem(
            alloc,
            "attachment",
            vec![unprefixed_attr("displayAsIcon", icon_flag)],
            Vec::new(),
        )));
        updated_elem = ensure_ns_bindings_if_absent(
            target.part,
            updated_elem.with_children(children),
            &[("rocx", XmlNamespace::from_uri(ROCX_EXT_NS))],
        );
    }

    let node_id = target.elem.id;
    let updated_part = replace_element_in_part(target.part, index, node_id, updated_elem)?;
    commit_part_to_package(pkg, index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![node_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target.target_part.clone()],
    })
}

fn apply_update_local_media_card(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target: &UpdateTarget<'_>,
    summary: &EmbeddedObjectSummary,
    label: Option<&str>,
    poster_image: Option<&MediaPosterImage>,
) -> Result<AppliedOpSummary, StoreRejection> {
    let clean_label = validate_optional_label(label)?;
    let eff_label = clean_label
        .or_else(|| summary.filename.clone())
        .unwrap_or_else(|| summary.label.clone());

    let mut touched_parts = vec![target.target_part.clone()];
    let mut new_poster_rid: Option<String> = None;
    let mut old_poster_rid: Option<String> = None;

    if let Some(poster) = poster_image {
        check_raw_memory_budget(pkg, poster.bytes.len())?;
        let (pmime, pext) = validate_image_payload(pkg, &poster.content_type, &poster.bytes)?;
        let poster_id = allocate_media_part_id(pkg, pext)?;
        let poster_target = relative_media_target(target.target_part, &poster_id);
        ensure_raw_part(pkg, poster_id.clone(), pmime, poster.bytes.clone())
            .map_err(map_store_err)?;
        let pr = add_relationship(
            pkg,
            Some(target.target_part),
            REL_TYPE_IMAGE,
            &poster_target,
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        new_poster_rid = Some(pr);
        old_poster_rid = find_descendant(target.elem, &|e| e.kind == NodeKind::PictureBlip)
            .and_then(|b| b.attr(&XmlNamespace::Rels, "embed"))
            .map(str::to_owned);
        push_unique_part(&mut touched_parts, poster_id);
        if let Ok(rels_part) = rels_part_for(Some(target.target_part)) {
            push_unique_part(&mut touched_parts, rels_part);
        }
    }

    let rels_builder = RelsAttrBuilder::for_part(target.part);
    let updated_elem = rewrite_descendants(target.elem, &mut |el| {
        if el.kind == NodeKind::DrawingDocPr {
            let attrs = upsert_attr(&el.attributes, unprefixed_attr("name", eff_label.as_str()));
            let attrs = upsert_attr(&attrs, unprefixed_attr("descr", eff_label.as_str()));
            return Some(el.with_attributes(attrs));
        }
        if el.namespace.as_str() == ROCX_EXT_NS && el.local_name.as_ref() == "media" {
            let attrs = upsert_attr(&el.attributes, unprefixed_attr("label", eff_label.as_str()));
            return Some(el.with_attributes(attrs));
        }
        if el.kind == NodeKind::PictureBlip
            && let Some(ref prid) = new_poster_rid
        {
            let attrs = upsert_attr(&el.attributes, rels_builder.attr("embed", prid));
            return Some(el.with_attributes(attrs));
        }
        None
    });

    let node_id = target.elem.id;
    let updated_part = replace_element_in_part(target.part, index, node_id, updated_elem)?;
    if let Some(old_rid) = old_poster_rid
        && Some(old_rid.as_str()) != new_poster_rid.as_deref()
    {
        gc_removed_drawing_rel(
            pkg,
            &updated_part,
            target.target_part,
            &old_rid,
            &mut touched_parts,
        )?;
    }
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![node_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn apply_update_online_media_card(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target: &UpdateTarget<'_>,
    url: &str,
    title: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let clean_url = sanitize_online_media_url(url)?;
    let clean_title = validate_optional_label(title)?;
    let eff_label = clean_title.unwrap_or_else(|| url_host_label(&clean_url));

    let rels_builder = RelsAttrBuilder::for_part(target.part);
    let new_link_rid = add_relationship(
        pkg,
        Some(target.target_part),
        REL_TYPE_HYPERLINK,
        &clean_url,
        TargetMode::External,
    )
    .map_err(map_store_err)?;
    let old_link_rid = find_descendant(target.elem, &|e| {
        e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "hlinkClick"
    })
    .and_then(|h| h.attr(&XmlNamespace::Rels, "id"))
    .map(str::to_owned);

    let has_hlink = old_link_rid.is_some();
    let updated_elem = rewrite_descendants(target.elem, &mut |el| {
        if el.kind == NodeKind::DrawingDocPr {
            let attrs = upsert_attr(&el.attributes, unprefixed_attr("name", eff_label.as_str()));
            let attrs = upsert_attr(&attrs, unprefixed_attr("descr", eff_label.as_str()));
            let with_attrs = el.with_attributes(attrs);
            if has_hlink {
                return Some(with_attrs);
            }
            return Some(attach_hlink_click_to_doc_pr(
                with_attrs,
                &new_link_rid,
                &rels_builder,
                alloc,
            ));
        }
        if el.namespace == XmlNamespace::DrawingMl && el.local_name.as_ref() == "hlinkClick" {
            let attrs = upsert_attr(&el.attributes, rels_builder.attr("id", &new_link_rid));
            return Some(el.with_attributes(attrs));
        }
        if el.namespace.as_str() == ROCX_EXT_NS && el.local_name.as_ref() == "media" {
            let attrs = upsert_attr(&el.attributes, unprefixed_attr("url", clean_url.as_str()));
            let attrs = upsert_attr(&attrs, unprefixed_attr("label", eff_label.as_str()));
            return Some(el.with_attributes(attrs));
        }
        None
    });

    let node_id = target.elem.id;
    let updated_part = replace_element_in_part(target.part, index, node_id, updated_elem)?;
    let mut touched_parts = vec![target.target_part.clone()];
    if let Ok(rels_part) = rels_part_for(Some(target.target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }
    if let Some(old_rid) = old_link_rid
        && old_rid != new_link_rid
    {
        let mut remaining_rids = Vec::new();
        collect_drawing_rel_ids(&updated_part.root, &mut remaining_rids);
        if !remaining_rids.iter().any(|r| r == &old_rid) {
            let _ =
                crate::package_edit::remove_relationship(pkg, Some(target.target_part), &old_rid)
                    .map_err(map_store_err)?;
        }
    }
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![node_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(crate) fn apply_update_embedded_object(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    node_id: NodeId,
    spec: &EmbeddedObjectUpdateSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let elem = find_element_indexed(&part, index, node_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    if has_revision_ancestor(&part, index, node_id) || subtree_has_revision_markup(&elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, node_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }
    let summary = read_embedded_object_summary(pkg, target_part, &elem, None).ok_or_else(|| {
        StoreRejection::InvalidOperation(
            "target node must be an embedded <w:object> or media <w:drawing>".to_owned(),
        )
    })?;
    let target = UpdateTarget {
        target_part,
        part: &part,
        elem: &elem,
    };

    match spec {
        EmbeddedObjectUpdateSpec::Ole { display_as_icon } => {
            if summary.kind != EmbeddedObjectKind::OleObject {
                return Err(StoreRejection::InvalidOperation(
                    "displayAsIcon update requires an embedded <w:object>".to_owned(),
                ));
            }
            apply_update_ole_object(pkg, index, &target, *display_as_icon, alloc)
        }
        EmbeddedObjectUpdateSpec::Media {
            label,
            poster_image,
        } => {
            if !matches!(
                summary.kind,
                EmbeddedObjectKind::Audio | EmbeddedObjectKind::Video
            ) {
                return Err(StoreRejection::InvalidOperation(
                    "media update requires an embedded audio or video card".to_owned(),
                ));
            }
            apply_update_local_media_card(
                pkg,
                index,
                &target,
                &summary,
                label.as_deref(),
                poster_image.as_ref(),
            )
        }
        EmbeddedObjectUpdateSpec::OnlineMedia { url, title } => {
            if summary.kind != EmbeddedObjectKind::OnlineMedia {
                return Err(StoreRejection::InvalidOperation(
                    "online media update requires an OnlineMedia card".to_owned(),
                ));
            }
            apply_update_online_media_card(pkg, index, &target, url, title.as_deref(), alloc)
        }
    }
}

fn find_descendant<'a>(
    root: &'a OoxmlElement,
    pred: &impl Fn(&OoxmlElement) -> bool,
) -> Option<&'a OoxmlElement> {
    let mut stack = vec![root];
    while let Some(el) = stack.pop() {
        if pred(el) {
            return Some(el);
        }
        for c in el.children.iter().rev() {
            if let Some(ce) = c.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

fn drawing_has_media_marker(drawing: &OoxmlElement) -> bool {
    find_descendant(drawing, &|el| {
        (el.namespace == XmlNamespace::DrawingMl
            && matches!(el.local_name.as_ref(), "videoFile" | "audioFile"))
            || (el.namespace.as_str() == ROCX_EXT_NS && el.local_name.as_ref() == "media")
    })
    .is_some()
}

fn ext_from_name(name: &str) -> Option<String> {
    let leaf = name.rsplit('/').next().unwrap_or(name);
    let (_, ext) = leaf.rsplit_once('.')?;
    (!ext.is_empty()).then(|| ext.to_ascii_lowercase())
}

fn read_ole_summary(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    paragraph_id: Option<NodeId>,
) -> Option<EmbeddedObjectSummary> {
    let ole_obj = find_descendant(elem, &|e| {
        e.local_name.as_ref() == "OLEObject" && e.namespace.as_str() == OLE_OFFICE_NS
    });
    let rocx_att = find_descendant(elem, &|e| {
        e.local_name.as_ref() == "attachment" && e.namespace.as_str() == ROCX_EXT_NS
    });
    if ole_obj.is_none() && rocx_att.is_none() {
        return None;
    }

    let rel_id = ole_obj.and_then(|o| o.attr(&XmlNamespace::Rels, "id"));
    let target_part = rel_id.and_then(|rid| {
        pkg.relationships()
            .find_by_id(Some(part_id), rid)
            .filter(|r| r.target_mode == TargetMode::Internal)
            .and_then(|r| r.resolved_target.clone())
    });

    let prog_id = ole_obj
        .and_then(|o| o.attr(&XmlNamespace::None, "ProgID"))
        .map(str::to_owned);
    let display_as_icon = ole_obj
        .and_then(|o| o.attr(&XmlNamespace::None, "DrawAspect"))
        .is_some_and(|v| v.eq_ignore_ascii_case("Icon"))
        || rocx_att
            .and_then(|a| a.attr(&XmlNamespace::None, "displayAsIcon"))
            .is_some_and(|v| v == "1");

    let filename = rocx_att
        .and_then(|a| a.attr(&XmlNamespace::None, "filename"))
        .map(str::to_owned)
        .or_else(|| {
            target_part
                .as_ref()
                .and_then(|p| p.as_str().rsplit('/').next().map(str::to_owned))
        });

    let size_bytes = target_part
        .as_ref()
        .and_then(|p| pkg.raw_part(p))
        .map(<[u8]>::len)
        .or_else(|| {
            rocx_att
                .and_then(|a| a.attr(&XmlNamespace::None, "sizeBytes"))
                .and_then(|s| s.parse::<usize>().ok())
        })
        .unwrap_or(0);

    let kind_badge = rocx_att
        .and_then(|a| a.attr(&XmlNamespace::None, "kindBadge"))
        .map(str::to_owned)
        .or_else(|| {
            filename
                .as_deref()
                .and_then(ext_from_name)
                .map(|e| e.to_ascii_uppercase())
        })
        .unwrap_or_else(|| "OLE".to_owned());

    let label = filename
        .clone()
        .or_else(|| prog_id.clone())
        .unwrap_or_else(|| "Embedded Object".to_owned());

    Some(EmbeddedObjectSummary {
        node_id: elem.id,
        part_id: part_id.clone(),
        paragraph_id,
        kind: EmbeddedObjectKind::OleObject,
        label,
        filename,
        kind_badge,
        size_label: format_byte_size_label(size_bytes),
        size_bytes,
        prog_id,
        online_url: None,
        target_part,
        display_as_icon,
    })
}

fn read_media_drawing_summary(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    paragraph_id: Option<NodeId>,
) -> Option<EmbeddedObjectSummary> {
    let rocx_media = find_descendant(elem, &|e| {
        e.local_name.as_ref() == "media" && e.namespace.as_str() == ROCX_EXT_NS
    });
    let video_el = find_descendant(elem, &|e| {
        e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "videoFile"
    });
    let audio_el = find_descendant(elem, &|e| {
        e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "audioFile"
    });

    if rocx_media.is_none() && video_el.is_none() && audio_el.is_none() {
        return None;
    }

    let kind = match rocx_media.and_then(|m| m.attr(&XmlNamespace::None, "kind")) {
        Some("audio") => EmbeddedObjectKind::Audio,
        Some("video") => EmbeddedObjectKind::Video,
        Some("online") => EmbeddedObjectKind::OnlineMedia,
        _ if audio_el.is_some() => EmbeddedObjectKind::Audio,
        _ => EmbeddedObjectKind::Video,
    };

    let media_rid = video_el
        .or(audio_el)
        .and_then(|el| el.attr(&XmlNamespace::Rels, "link"));
    let media_rel = media_rid.and_then(|rid| pkg.relationships().find_by_id(Some(part_id), rid));
    let target_part = media_rel
        .filter(|r| r.target_mode == TargetMode::Internal)
        .and_then(|r| r.resolved_target.clone());

    let online_url = rocx_media
        .and_then(|m| m.attr(&XmlNamespace::None, "url"))
        .and_then(|u| sanitize_online_media_url(u).ok())
        .or_else(|| {
            media_rel
                .filter(|r| r.target_mode == TargetMode::External)
                .and_then(|r| sanitize_online_media_url(&r.raw_target).ok())
        });

    let filename = rocx_media
        .and_then(|m| m.attr(&XmlNamespace::None, "filename"))
        .map(str::to_owned)
        .or_else(|| {
            target_part
                .as_ref()
                .and_then(|p| p.as_str().rsplit('/').next().map(str::to_owned))
        });

    let size_bytes = target_part
        .as_ref()
        .and_then(|p| pkg.raw_part(p))
        .map(<[u8]>::len)
        .or_else(|| {
            rocx_media
                .and_then(|m| m.attr(&XmlNamespace::None, "sizeBytes"))
                .and_then(|s| s.parse::<usize>().ok())
        })
        .unwrap_or(0);

    let doc_pr_name = find_descendant(elem, &|e| e.kind == NodeKind::DrawingDocPr)
        .and_then(|dp| dp.attr(&XmlNamespace::None, "name"))
        .map(str::to_owned);

    let label = rocx_media
        .and_then(|m| m.attr(&XmlNamespace::None, "label"))
        .map(str::to_owned)
        .or_else(|| filename.clone())
        .or(doc_pr_name)
        .or_else(|| online_url.as_deref().map(url_host_label))
        .unwrap_or_else(|| "Embedded Media".to_owned());

    let kind_badge = rocx_media
        .and_then(|m| m.attr(&XmlNamespace::None, "kindBadge"))
        .map(str::to_owned)
        .or_else(|| {
            filename
                .as_deref()
                .and_then(ext_from_name)
                .map(|e| e.to_ascii_uppercase())
        })
        .unwrap_or_else(|| match kind {
            EmbeddedObjectKind::Audio => "AUDIO".to_owned(),
            EmbeddedObjectKind::Video => "VIDEO".to_owned(),
            EmbeddedObjectKind::OnlineMedia => "WEB".to_owned(),
            EmbeddedObjectKind::OleObject => "OLE".to_owned(),
        });

    let size_label = if kind == EmbeddedObjectKind::OnlineMedia {
        online_url
            .as_deref()
            .map_or_else(|| "Online".to_owned(), url_host_label)
    } else {
        format_byte_size_label(size_bytes)
    };

    Some(EmbeddedObjectSummary {
        node_id: elem.id,
        part_id: part_id.clone(),
        paragraph_id,
        kind,
        label,
        filename,
        kind_badge,
        size_label,
        size_bytes,
        prog_id: None,
        online_url,
        target_part,
        display_as_icon: false,
    })
}

/// Reads an [`EmbeddedObjectSummary`] for `elem` (`<w:object>` or media `<w:drawing>`), if applicable.
#[must_use]
pub fn read_embedded_object_summary(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    paragraph_id: Option<NodeId>,
) -> Option<EmbeddedObjectSummary> {
    match elem.kind {
        NodeKind::EmbeddedObject => read_ole_summary(pkg, part_id, elem, paragraph_id),
        NodeKind::Drawing => read_media_drawing_summary(pkg, part_id, elem, paragraph_id),
        _ => None,
    }
}

fn collect_summaries_in_elem(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    cur_para_id: Option<NodeId>,
    out: &mut Vec<EmbeddedObjectSummary>,
    visited: &mut BTreeSet<NodeId>,
) {
    let next_para = if elem.kind == NodeKind::Paragraph {
        Some(elem.id)
    } else {
        cur_para_id
    };
    if matches!(elem.kind, NodeKind::EmbeddedObject | NodeKind::Drawing)
        && visited.insert(elem.id)
        && let Some(summary) = read_embedded_object_summary(pkg, part_id, elem, next_para)
    {
        out.push(summary);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_summaries_in_elem(pkg, part_id, ce, next_para, out, visited);
        }
    }
}

/// Lists all embedded OLE attachments and media/online-media cards across `pkg` in deterministic order.
#[must_use]
pub fn list_embedded_objects(pkg: &OoxmlPackage) -> Vec<EmbeddedObjectSummary> {
    let mut out = Vec::new();
    for (part_id, part) in pkg.parts() {
        if part_id.as_str().ends_with(".rels") {
            continue;
        }
        let mut visited = BTreeSet::new();
        collect_summaries_in_elem(pkg, part_id, &part.root, None, &mut out, &mut visited);
    }
    out
}

/// Extracts raw bytes and sanitized filename for `node_id` inside `part_id` from `pkg`.
pub fn extract_embedded_object_bytes_in_part(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    node_id: NodeId,
) -> Result<(String, Vec<u8>), StoreRejection> {
    let part = pkg.part(part_id).ok_or(StoreRejection::NodeNotFound)?;
    let elem = find_element_in_part(part, node_id).ok_or(StoreRejection::NodeNotFound)?;
    let summary = read_embedded_object_summary(pkg, part_id, elem, None).ok_or_else(|| {
        StoreRejection::InvalidOperation(
            "target node is not an embedded OLE object or media card".to_owned(),
        )
    })?;
    if summary.kind == EmbeddedObjectKind::OnlineMedia {
        return Err(StoreRejection::InvalidOperation(
            "online media link cards have no embedded binary payload to extract".to_owned(),
        ));
    }
    let target = summary.target_part.ok_or_else(|| {
        StoreRejection::InvalidOperation(
            "embedded object has no internal OPC payload part".to_owned(),
        )
    })?;
    let bytes = pkg
        .raw_part(&target)
        .ok_or(StoreRejection::NodeNotFound)?
        .to_vec();
    check_payload_bounds_and_magic(&bytes)?;
    let out_name = summary
        .filename
        .unwrap_or_else(|| format!("extracted_{}", node_id.0));
    Ok((out_name, bytes))
}

/// Extracts raw bytes and sanitized filename for `node_id` across `pkg` (checking main part first).
pub fn extract_embedded_object_bytes(
    pkg: &OoxmlPackage,
    node_id: NodeId,
) -> Result<(String, Vec<u8>), StoreRejection> {
    let main_id = pkg.main_part_id();
    if let Some(part) = pkg.part(main_id)
        && find_element_in_part(part, node_id).is_some()
    {
        return extract_embedded_object_bytes_in_part(pkg, main_id, node_id);
    }
    for (part_id, part) in pkg.parts() {
        if part_id == main_id || part_id.as_str().ends_with(".rels") {
            continue;
        }
        if find_element_in_part(part, node_id).is_some() {
            return extract_embedded_object_bytes_in_part(pkg, part_id, node_id);
        }
    }
    Err(StoreRejection::NodeNotFound)
}

/// Helper used by SVG poster generation or UI previews; escapes label safely.
#[must_use]
pub fn safe_svg_label(label: &str) -> String {
    escape_xml(label).map_or_else(|_| String::new(), std::borrow::Cow::into_owned)
}
