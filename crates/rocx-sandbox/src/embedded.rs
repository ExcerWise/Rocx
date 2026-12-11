//! Worker-side sanitization and pre-decoding of embedded images, SVGs, fonts, OLE, and media.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{ImportWarning, ImportWarningKind, PartId};
use rocx_fonts::{DiscoveryMode, FontRegistry, MAX_EMBEDDED_FONT_BYTES, deobfuscate_odttf};
use rocx_layout::{MediaProbeMap, ProbedMediaInfo, probe_raster_dpi, probe_svg_dimensions};
use rocx_paint_ir::{
    DisplayCommand, PredecodedMediaCache, PredecodedMediaEntry, decode_raster_image,
    translate_svg_intrinsic,
};
use rocx_store::{
    EXECUTABLE_BLOCKLIST_EXTENSIONS, MAX_EMBEDDED_OBJECT_BYTES, OoxmlElement, OoxmlNode,
    OoxmlPackage, REL_TYPE_AUDIO, REL_TYPE_IMAGE, REL_TYPE_MEDIA, REL_TYPE_OLE_OBJECT,
    REL_TYPE_PACKAGE, REL_TYPE_VIDEO, TargetMode, XmlNamespace, has_executable_magic_bytes,
    part_name_key, remove_part, validate_media_filename_and_bytes, validate_ole_filename_and_bytes,
};

use crate::protocol::ValidatedEmbeddedFont;

const MAX_PREDECODED_MEDIA_BYTES: usize = 128 * 1024 * 1024;

fn estimate_predecoded_entry_bytes(entry: &PredecodedMediaEntry) -> usize {
    match entry {
        PredecodedMediaEntry::Raster { raster, .. } => raster.rgba8.len(),
        PredecodedMediaEntry::Svg { commands, .. } => commands
            .iter()
            .map(|cmd| match cmd {
                DisplayCommand::DrawImage { image, .. } => image.rgba8.len().saturating_add(128),
                _ => 128,
            })
            .fold(0usize, usize::saturating_add),
    }
}

fn try_insert_predecoded(
    out: &mut SanitizedEmbeddedArtifacts,
    cached_bytes: &mut usize,
    part_id: &PartId,
    entry: PredecodedMediaEntry,
) {
    let entry_bytes = estimate_predecoded_entry_bytes(&entry);
    let next_total = cached_bytes.saturating_add(entry_bytes);
    if next_total <= MAX_PREDECODED_MEDIA_BYTES {
        *cached_bytes = next_total;
        out.predecoded_media.insert(part_id.clone(), entry);
    }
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

/// Validates and pre-decodes all embedded media, SVGs, fonts, and attachments inside the worker.
///
/// Corrupt or unsupported media parts emit non-fatal [`ImportWarning`]s rather than crashing or
/// leaking unverified bytes into the privileged parent process. Executable OLE/media payloads are
/// stripped from the package.
pub fn sanitize_embedded_elements(
    pkg: &mut OoxmlPackage,
    skip_embedded_media: bool,
    warnings: &mut Vec<ImportWarning>,
) -> SanitizedEmbeddedArtifacts {
    let mut out = SanitizedEmbeddedArtifacts::default();
    let font_refs = collect_font_table_refs(pkg);
    let (image_keys, ole_keys, av_keys) = classify_relationship_targets(pkg);

    if skip_embedded_media {
        strip_executable_parts(pkg, &ole_keys, &av_keys, warnings);
        if !pkg.raw_parts().is_empty() || !font_refs.is_empty() {
            warnings.push(ImportWarning {
                kind: ImportWarningKind::UnreadablePart,
                part: None,
                message: "Embedded images, vector graphics, and embedded fonts were skipped in safe recovery mode.".to_owned(),
            });
        }
        return out;
    }

    let mut font_validator = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut cached_media_bytes = 0usize;
    let mut ole_av_entries: Vec<(PartId, Vec<u8>, bool)> = Vec::new();
    for (part_id, bytes) in pkg.raw_parts() {
        let key = part_name_key(part_id.as_str());
        if font_refs.contains_key(&key) || is_font_extension(part_id.as_str()) {
            continue;
        }
        let is_ole = ole_keys.contains(&key) || is_ole_part_path(part_id.as_str());
        let is_av = !is_ole && (av_keys.contains(&key) || is_av_extension(part_id.as_str()));
        if is_ole || is_av {
            ole_av_entries.push((part_id.clone(), bytes.clone(), is_ole));
        }
    }

    for (part_id, bytes, is_ole) in ole_av_entries {
        if is_ole {
            validate_or_strip_ole(pkg, &part_id, &bytes, warnings);
        } else {
            validate_or_strip_av(pkg, &part_id, &bytes, warnings);
        }
    }

    for (part_id, bytes) in pkg.raw_parts() {
        let key = part_name_key(part_id.as_str());
        let ct = pkg
            .content_types()
            .resolve(part_id.as_str())
            .map(str::to_owned);

        if let Some(font_ref) = font_refs.get(&key) {
            sanitize_embedded_font(
                part_id,
                bytes,
                font_ref.family.as_deref(),
                font_ref.font_key.as_deref(),
                &mut font_validator,
                &mut out,
                warnings,
            );
            continue;
        }
        if is_font_extension(part_id.as_str()) {
            sanitize_embedded_font(
                part_id,
                bytes,
                None,
                None,
                &mut font_validator,
                &mut out,
                warnings,
            );
            continue;
        }
        if ole_keys.contains(&key)
            || is_ole_part_path(part_id.as_str())
            || av_keys.contains(&key)
            || is_av_extension(part_id.as_str())
        {
            continue;
        }
        if image_keys.contains(&key) || is_image_part(part_id, ct.as_deref(), bytes) {
            sanitize_image_or_svg(
                part_id,
                ct.as_deref(),
                bytes,
                &mut out,
                &mut cached_media_bytes,
                warnings,
            );
        }
    }

    out
}

fn strip_executable_parts(
    pkg: &mut OoxmlPackage,
    ole_keys: &BTreeSet<String>,
    av_keys: &BTreeSet<String>,
    warnings: &mut Vec<ImportWarning>,
) {
    let raw_snapshot: Vec<(PartId, Vec<u8>)> = pkg
        .raw_parts()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (part_id, bytes) in raw_snapshot {
        let key = part_name_key(part_id.as_str());
        if ole_keys.contains(&key) || is_ole_part_path(part_id.as_str()) {
            validate_or_strip_ole(pkg, &part_id, &bytes, warnings);
        } else if av_keys.contains(&key) || is_av_extension(part_id.as_str()) {
            validate_or_strip_av(pkg, &part_id, &bytes, warnings);
        }
    }
}

fn sanitize_image_or_svg(
    part_id: &PartId,
    content_type: Option<&str>,
    bytes: &[u8],
    out: &mut SanitizedEmbeddedArtifacts,
    cached_media_bytes: &mut usize,
    warnings: &mut Vec<ImportWarning>,
) {
    if is_svg_part(part_id.as_str(), content_type, bytes) {
        let Some(probed) = probe_svg_dimensions(bytes) else {
            warnings.push(ImportWarning {
                kind: ImportWarningKind::UnreadablePart,
                part: Some(part_id.as_str().to_owned()),
                message:
                    "Embedded SVG failed offline validation and was replaced with a placeholder."
                        .to_owned(),
            });
            return;
        };
        match translate_svg_intrinsic(bytes) {
            Ok((width_px, height_px, commands)) => {
                out.preprobed_media.insert(
                    part_id.clone(),
                    ProbedMediaInfo::Svg {
                        width_pt: probed.width_pt,
                        height_pt: probed.height_pt,
                        external_refs_stripped: probed.rejected_external_refs,
                    },
                );
                try_insert_predecoded(
                    out,
                    cached_media_bytes,
                    part_id,
                    PredecodedMediaEntry::Svg {
                        width_px,
                        height_px,
                        commands: Arc::from(commands),
                    },
                );
                if probed.rejected_external_refs > 0 {
                    warnings.push(ImportWarning {
                        kind: ImportWarningKind::Repair,
                        part: Some(part_id.as_str().to_owned()),
                        message: format!(
                            "Blocked {} external URI reference(s) in embedded SVG.",
                            probed.rejected_external_refs
                        ),
                    });
                }
            }
            Err(err) => {
                warnings.push(ImportWarning {
                    kind: ImportWarningKind::UnreadablePart,
                    part: Some(part_id.as_str().to_owned()),
                    message: format!("Embedded SVG could not be translated safely: {err}"),
                });
            }
        }
        return;
    }

    match decode_raster_image(bytes) {
        Ok(raster) => {
            let dpi = Some(probe_raster_dpi(bytes));
            out.preprobed_media.insert(
                part_id.clone(),
                ProbedMediaInfo::Raster {
                    width_px: raster.width_px,
                    height_px: raster.height_px,
                    dpi,
                },
            );
            try_insert_predecoded(
                out,
                cached_media_bytes,
                part_id,
                PredecodedMediaEntry::Raster {
                    raster: Arc::new(raster),
                    dpi,
                },
            );
        }
        Err(err) => {
            warnings.push(ImportWarning {
                kind: ImportWarningKind::UnreadablePart,
                part: Some(part_id.as_str().to_owned()),
                message: format!("Embedded image could not be decoded safely: {err}"),
            });
        }
    }
}

fn sanitize_embedded_font(
    part_id: &PartId,
    bytes: &[u8],
    family: Option<&str>,
    font_key: Option<&str>,
    validator: &mut FontRegistry,
    out: &mut SanitizedEmbeddedArtifacts,
    warnings: &mut Vec<ImportWarning>,
) {
    if bytes.len() > MAX_EMBEDDED_FONT_BYTES {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::UnreadablePart,
            part: Some(part_id.as_str().to_owned()),
            message: format!(
                "Embedded font exceeds {MAX_EMBEDDED_FONT_BYTES} bytes and was ignored."
            ),
        });
        return;
    }

    let restored = if let Some(guid) = font_key {
        match deobfuscate_odttf(guid, bytes) {
            Ok(plain) => plain,
            Err(err) => {
                warnings.push(ImportWarning {
                    kind: ImportWarningKind::UnreadablePart,
                    part: Some(part_id.as_str().to_owned()),
                    message: format!("Embedded ODTTF font failed validation: {err}"),
                });
                return;
            }
        }
    } else if part_id.as_str().to_ascii_lowercase().ends_with(".odttf") {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::UnreadablePart,
            part: Some(part_id.as_str().to_owned()),
            message: "Embedded ODTTF font is missing w:fontKey GUID and was ignored.".to_owned(),
        });
        return;
    } else {
        bytes.to_vec()
    };

    if let Err(err) = validator.register_font_bytes(family, restored.clone(), 0) {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::UnreadablePart,
            part: Some(part_id.as_str().to_owned()),
            message: format!("Embedded font SFNT validation failed: {err}"),
        });
        return;
    }

    out.validated_embedded_fonts.insert(
        part_id.clone(),
        ValidatedEmbeddedFont {
            family_name: family.map(ToOwned::to_owned),
            sfnt_bytes: restored,
        },
    );
}

const PASSTHROUGH_OFFICE_OLE_EXTENSIONS: &[&str] = &[
    "bin", "doc", "docm", "dot", "dotx", "dotm", "xls", "xlsb", "xlsm", "xlt", "xltx", "xltm",
    "ppt", "pptm", "pps", "ppsx", "ppsm", "pot", "potx", "potm", "sldx", "sldm", "vsd", "vsdx",
    "msg", "ods", "odp", "emf", "wmf",
];

fn ole_extension_passthrough_reason(leaf: &str, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some("Embedded object payload is empty.".to_owned());
    }
    if bytes.len() > MAX_EMBEDDED_OBJECT_BYTES {
        return Some(format!(
            "Embedded object ({} bytes) exceeds {MAX_EMBEDDED_OBJECT_BYTES} byte limit.",
            bytes.len()
        ));
    }
    if has_executable_magic_bytes(bytes) {
        return Some("Executable binary or script signature detected in embedded object.".to_owned());
    }
    let ext = leaf
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    if EXECUTABLE_BLOCKLIST_EXTENSIONS.contains(&ext.as_str()) {
        return Some(format!(
            "executable or script extension `.{ext}` is blocked by security policy"
        ));
    }
    if PASSTHROUGH_OFFICE_OLE_EXTENSIONS.contains(&ext.as_str()) {
        return None;
    }
    validate_ole_filename_and_bytes(leaf, bytes)
        .err()
        .map(|e| e.to_string())
}

fn validate_or_strip_ole(
    pkg: &mut OoxmlPackage,
    part_id: &PartId,
    bytes: &[u8],
    warnings: &mut Vec<ImportWarning>,
) {
    let leaf = part_id
        .as_str()
        .rsplit_once('/')
        .map_or(part_id.as_str(), |(_, f)| f);
    let invalid_reason = ole_extension_passthrough_reason(leaf, bytes);

    if let Some(reason) = invalid_reason {
        let _ = remove_part(pkg, part_id);
        warnings.push(ImportWarning {
            kind: ImportWarningKind::UnreadablePart,
            part: Some(part_id.as_str().to_owned()),
            message: format!("Stripped unsafe embedded object `{leaf}`: {reason}"),
        });
    }
}

fn validate_or_strip_av(
    pkg: &mut OoxmlPackage,
    part_id: &PartId,
    bytes: &[u8],
    warnings: &mut Vec<ImportWarning>,
) {
    let leaf = part_id
        .as_str()
        .rsplit_once('/')
        .map_or(part_id.as_str(), |(_, f)| f);
    if let Err(err) = validate_media_filename_and_bytes(leaf, bytes) {
        let _ = remove_part(pkg, part_id);
        warnings.push(ImportWarning {
            kind: ImportWarningKind::UnreadablePart,
            part: Some(part_id.as_str().to_owned()),
            message: format!("Stripped unsafe embedded audio/video `{leaf}`: {err}"),
        });
    }
}

fn classify_relationship_targets(
    pkg: &OoxmlPackage,
) -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) {
    let mut images = BTreeSet::new();
    let mut ole = BTreeSet::new();
    let mut av = BTreeSet::new();
    for rel in pkg.relationships().all() {
        if rel.target_mode != TargetMode::Internal {
            continue;
        }
        let Some(target) = &rel.resolved_target else {
            continue;
        };
        let key = part_name_key(target.as_str());
        if rel.rel_type == REL_TYPE_IMAGE {
            images.insert(key);
        } else if rel.rel_type == REL_TYPE_OLE_OBJECT || rel.rel_type == REL_TYPE_PACKAGE {
            ole.insert(key);
        } else if rel.rel_type == REL_TYPE_AUDIO
            || rel.rel_type == REL_TYPE_VIDEO
            || rel.rel_type == REL_TYPE_MEDIA
        {
            av.insert(key);
        }
    }
    (images, ole, av)
}

fn collect_font_table_refs(pkg: &OoxmlPackage) -> BTreeMap<String, FontPartRef> {
    let mut refs = BTreeMap::new();
    let Ok(font_table_id) = PartId::new("word/fontTable.xml") else {
        return refs;
    };
    let Some(part) = pkg.part(&font_table_id) else {
        return refs;
    };
    for node in &part.root.children {
        let OoxmlNode::Element(font_el) = node else {
            continue;
        };
        if !font_el.is_wml("font") {
            continue;
        }
        let family = font_el.wml_attr("name").map(ToOwned::to_owned);
        collect_font_embeds_for_entry(pkg, &font_table_id, font_el, family.as_deref(), &mut refs);
    }
    refs
}

fn collect_font_embeds_for_entry(
    pkg: &OoxmlPackage,
    font_table_id: &PartId,
    font_el: &OoxmlElement,
    family: Option<&str>,
    out: &mut BTreeMap<String, FontPartRef>,
) {
    const EMBED_TAGS: &[&str] = &[
        "embedRegular",
        "embedBold",
        "embedItalic",
        "embedBoldItalic",
    ];
    for child in &font_el.children {
        let OoxmlNode::Element(embed_el) = child else {
            continue;
        };
        if embed_el.namespace != XmlNamespace::Wml
            || !EMBED_TAGS.contains(&embed_el.local_name.as_ref())
        {
            continue;
        }
        let Some(rid) = embed_el.attr(&XmlNamespace::Rels, "id") else {
            continue;
        };
        let Some(rel) = pkg.relationships().find_by_id(Some(font_table_id), rid) else {
            continue;
        };
        if rel.target_mode != TargetMode::Internal {
            continue;
        }
        let Some(target) = &rel.resolved_target else {
            continue;
        };
        out.insert(
            part_name_key(target.as_str()),
            FontPartRef {
                family: family.map(ToOwned::to_owned),
                font_key: embed_el.wml_attr("fontKey").map(ToOwned::to_owned),
            },
        );
    }
}

fn is_font_extension(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".odttf")
        || lower.ends_with(".ttf")
        || lower.ends_with(".otf")
        || lower.ends_with(".ttc")
}

fn is_ole_part_path(path: &str) -> bool {
    part_name_key(path).starts_with("word/embeddings/")
}

fn is_av_extension(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".mp4")
        || lower.ends_with(".webm")
        || lower.ends_with(".mp3")
        || lower.ends_with(".wav")
        || lower.ends_with(".ogg")
}

fn is_image_part(part_id: &PartId, content_type: Option<&str>, bytes: &[u8]) -> bool {
    if let Some(ct) = content_type
        && ct.to_ascii_lowercase().starts_with("image/")
    {
        return true;
    }
    let lower = part_id.as_str().to_ascii_lowercase();
    if lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".gif")
        || lower.ends_with(".bmp")
        || lower.ends_with(".webp")
        || lower.ends_with(".jxl")
        || lower.ends_with(".svg")
        || lower.ends_with(".wmf")
        || lower.ends_with(".emf")
    {
        return true;
    }
    let is_wmf = bytes.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A])
        || (bytes.len() >= 18
            && (bytes[0..2] == [1, 0] || bytes[0..2] == [2, 0])
            && bytes[2..4] == [9, 0]
            && (bytes[4..6] == [0x00, 0x01] || bytes[4..6] == [0x00, 0x03]));
    let is_emf = bytes.len() >= 44
        && bytes[0..4] == [1, 0, 0, 0]
        && bytes[40..44] == *b" EMF";
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xFF\xD8\xFF")
        || bytes.starts_with(&[0xFF, 0x0A])
        || bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
        || is_wmf
        || is_emf
}

fn is_svg_part(path: &str, content_type: Option<&str>, bytes: &[u8]) -> bool {
    if content_type.is_some_and(|ct| ct.eq_ignore_ascii_case("image/svg+xml")) {
        return true;
    }
    if path.to_ascii_lowercase().ends_with(".svg") {
        return true;
    }
    let prefix = std::str::from_utf8(&bytes[..bytes.len().min(512)]).unwrap_or("");
    prefix.contains("<svg")
}

#[cfg(test)]
mod tests {
    use rocx_contracts::PartId;

    use super::is_image_part;

    #[test]
    fn is_image_part_recognizes_jxl_extensions_mime_and_magic() {
        let jxl_part = PartId::new("word/media/pic1.jxl").expect("part id");
        let bin_part = PartId::new("word/media/pic1.bin").expect("part id");

        assert!(is_image_part(&jxl_part, None, &[]));
        assert!(is_image_part(&bin_part, Some("image/jxl"), &[]));
        assert!(is_image_part(&bin_part, None, &[0xFF, 0x0A, 0x01]));
        assert!(is_image_part(
            &bin_part,
            None,
            &[
                0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
            ]
        ));
        assert!(!is_image_part(&bin_part, None, b"NOTJXL"));
    }

    #[test]
    fn preserves_inert_office_ole_extensions_and_blocks_executables() {
        for ext in [
            "xls", "xlsb", "xlsm", "doc", "docm", "ppt", "pptm", "sldx", "sldm", "bin",
        ] {
            let name = format!("Microsoft_Office_1.{ext}");
            assert!(
                super::ole_extension_passthrough_reason(&name, b"PK\x03\x04inert").is_none(),
                "expected .{ext} to pass through"
            );
        }

        assert!(super::ole_extension_passthrough_reason("payload.exe", b"inert").is_some());
        assert!(super::ole_extension_passthrough_reason("script.ps1", b"inert").is_some());
        assert!(super::ole_extension_passthrough_reason("chart.xlsm", b"MZ\x90\x00").is_some());
        assert!(super::ole_extension_passthrough_reason("ole.bin", b"\x7fELF").is_some());
        assert!(super::ole_extension_passthrough_reason("shebang.xls", b"#!/bin/sh").is_some());
        assert!(super::ole_extension_passthrough_reason("empty.xls", b"").is_some());
    }

    #[test]
    fn predecoded_media_cache_tracks_raster_and_svg_bytes_and_enforces_cap() {
        use std::sync::Arc;
        use rocx_paint_ir::{DisplayCommand, PredecodedMediaEntry, RasterImageData, kurbo};

        let small_raster = Arc::new(RasterImageData {
            id: 1,
            width_px: 4,
            height_px: 4,
            rgba8: Arc::from(vec![0u8; 64]),
        });
        let svg_entry = PredecodedMediaEntry::Svg {
            width_px: 100.0,
            height_px: 100.0,
            commands: Arc::from(vec![
                DisplayCommand::PopOpacity,
                DisplayCommand::DrawImage {
                    rect: kurbo::Rect::new(0.0, 0.0, 4.0, 4.0),
                    image: Arc::clone(&small_raster),
                    opacity: 1.0,
                },
            ]),
        };
        assert_eq!(super::estimate_predecoded_entry_bytes(&svg_entry), 128 + 128 + 64);

        let large_chunk = Arc::new(RasterImageData {
            id: 2,
            width_px: 1,
            height_px: 1,
            rgba8: Arc::from(vec![0u8; super::MAX_PREDECODED_MEDIA_BYTES - 32]),
        });
        let mut artifacts = super::SanitizedEmbeddedArtifacts::default();
        let mut used = 0usize;
        let p1 = PartId::new("word/media/image1.png").expect("p1");
        let p2 = PartId::new("word/media/image2.svg").expect("p2");

        super::try_insert_predecoded(
            &mut artifacts,
            &mut used,
            &p1,
            PredecodedMediaEntry::Raster {
                raster: large_chunk,
                dpi: None,
            },
        );
        assert!(artifacts.predecoded_media.contains_key(&p1));

        // Adding the SVG (64 + 256 = 320 bytes) would exceed MAX_PREDECODED_MEDIA_BYTES.
        super::try_insert_predecoded(&mut artifacts, &mut used, &p2, svg_entry);
        assert!(!artifacts.predecoded_media.contains_key(&p2));
    }
}
