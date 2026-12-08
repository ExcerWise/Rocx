//! Media deduplication and DrawingML (`<w:drawing>`, `mc:AlternateContent`, VML) export.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;

use rocx_contracts::PartId;
use rocx_layout::probe_image_natural_size_pt;
use rocx_store::{OoxmlElement, OoxmlNode, OoxmlPackage, WarningCollector, XmlNamespace};
use sha2::{Digest, Sha256};

use crate::limits::MAX_ODT_IMAGES;
use crate::odt::export::styles::{AutoStyleScope, warn_loss};
use crate::odt::export::xml::{
    ResolvedRel, child_elements, collect_element_text, esc_attr, esc_text, resolve_rel_by_id,
};
use crate::odt::package::OdtWriteEntry;
use crate::odt::units::{
    OoxmlCropRect, emu_to_odf_pt, format_odf_length, ooxml_alpha_mod_to_odf_opacity,
    ooxml_rot_to_odf_draw_transform, src_rect_to_fo_clip,
};
use crate::{CancellationToken, IoError};

const EMU_PER_PT: f64 = 12_700.0;

#[derive(Debug, Clone, Copy)]
struct ImageFormatSpec {
    ext: &'static str,
    mime: &'static str,
}

#[derive(Debug, Clone)]
struct StoredMedia {
    path: String,
    mime: &'static str,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(super) struct RegisteredMedia {
    pub(super) path: String,
    pub(super) natural_pt: Option<(f64, f64)>,
}

/// Deterministic media table mapping content digests to `Pictures/imageNNN.<ext>` paths.
#[derive(Debug, Default)]
pub(super) struct MediaRegistry {
    pub(super) flat_xml: bool,
    by_digest_and_ext: BTreeMap<String, String>,
    entries: Vec<StoredMedia>,
}

impl MediaRegistry {
    /// Registers an embedded media part from `pkg`, returning path and probed natural size.
    pub(super) fn register_part(
        &mut self,
        pkg: &OoxmlPackage,
        part_id: &PartId,
        cancel: &CancellationToken,
        warnings: &mut WarningCollector,
    ) -> Result<Option<RegisteredMedia>, IoError> {
        cancel.check()?;
        let Some(bytes) = pkg.raw_part(part_id) else {
            warn_loss(
                warnings,
                Some(part_id.as_str()),
                format!(
                    "referenced media part `{}` not found in package",
                    part_id.as_str()
                ),
            );
            return Ok(None);
        };
        let Some(spec) = detect_image_format(bytes, part_id.as_str()) else {
            warn_loss(
                warnings,
                Some(part_id.as_str()),
                format!(
                    "unsupported embedded media format in `{}` omitted from ODT",
                    part_id.as_str()
                ),
            );
            return Ok(None);
        };

        let natural_pt = probe_image_natural_size_pt(bytes, Some(spec.mime));
        let digest = sha256_hex(bytes);
        let key = format!("{digest}:{}", spec.ext);
        if let Some(existing_path) = self.by_digest_and_ext.get(&key) {
            return Ok(Some(RegisteredMedia {
                path: existing_path.clone(),
                natural_pt,
            }));
        }

        if self.entries.len() >= MAX_ODT_IMAGES {
            return Err(IoError::LimitExceeded(format!(
                "ODT embedded image count exceeded MAX_ODT_IMAGES ({MAX_ODT_IMAGES})"
            )));
        }
        let seq = self.entries.len() + 1;
        let path = format!("Pictures/image{seq:03}.{}", spec.ext);
        self.by_digest_and_ext.insert(key, path.clone());
        self.entries.push(StoredMedia {
            path: path.clone(),
            mime: spec.mime,
            bytes: bytes.to_vec(),
        });
        Ok(Some(RegisteredMedia { path, natural_pt }))
    }

    /// Emits owned [`OdtWriteEntry`] items in deterministic order.
    pub(super) fn to_zip_entries(&self) -> Vec<OdtWriteEntry<'_>> {
        self.entries
            .iter()
            .map(|m| OdtWriteEntry {
                path: m.path.as_str(),
                bytes: m.bytes.as_slice(),
                media_type: m.mime,
            })
            .collect()
    }

    pub(super) fn bytes_for_path(&self, path: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|m| m.path == path)
            .map(|m| m.bytes.as_slice())
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn detect_image_format(bytes: &[u8], path: &str) -> Option<ImageFormatSpec> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(ImageFormatSpec {
            ext: "png",
            mime: "image/png",
        });
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImageFormatSpec {
            ext: "jpg",
            mime: "image/jpeg",
        });
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageFormatSpec {
            ext: "gif",
            mime: "image/gif",
        });
    }
    if bytes.starts_with(b"BM") {
        return Some(ImageFormatSpec {
            ext: "bmp",
            mime: "image/bmp",
        });
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormatSpec {
            ext: "webp",
            mime: "image/webp",
        });
    }
    if bytes.starts_with(&[0xFF, 0x0A])
        || bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
    {
        return Some(ImageFormatSpec {
            ext: "jxl",
            mime: "image/jxl",
        });
    }
    detect_svg_or_fallback_ext(bytes, path)
}

fn detect_svg_or_fallback_ext(bytes: &[u8], path: &str) -> Option<ImageFormatSpec> {
    let prefix = std::str::from_utf8(&bytes[..bytes.len().min(512)]).unwrap_or_default();
    let lower_path = path.to_ascii_lowercase();
    if lower_path.ends_with(".svg") || prefix.contains("<svg") {
        return Some(ImageFormatSpec {
            ext: "svg",
            mime: "image/svg+xml",
        });
    }
    if bytes.starts_with(b"II*\0")
        || bytes.starts_with(b"MM\0*")
        || lower_path.ends_with(".tif")
        || lower_path.ends_with(".tiff")
    {
        return Some(ImageFormatSpec {
            ext: "tif",
            mime: "image/tiff",
        });
    }
    None
}

/// Shared mutable state required when exporting inline/anchored media inside a story.
pub(super) struct DrawingEmitCtx<'a> {
    pub(super) pkg: &'a OoxmlPackage,
    pub(super) owner_part: &'a PartId,
    pub(super) auto_scope: &'a mut AutoStyleScope,
    pub(super) media: &'a mut MediaRegistry,
    pub(super) cancel: &'a CancellationToken,
    pub(super) warnings: &'a mut WarningCollector,
}

#[derive(Debug, Default)]
struct PictureMeta {
    name: Option<String>,
    descr: Option<String>,
    title: Option<String>,
    raster_rid: Option<String>,
    raster_link_rid: Option<String>,
    svg_rid: Option<String>,
    crop: Option<OoxmlCropRect>,
    rot_60k: Option<i32>,
    alpha_amt: Option<i32>,
    flipped: bool,
}

#[derive(Debug, Default)]
struct FramePlacement {
    anchor_type: &'static str,
    cx_emu: i64,
    cy_emu: i64,
    x_emu: Option<i64>,
    y_emu: Option<i64>,
    z_index: Option<u32>,
    dist_top_emu: Option<i64>,
    dist_bottom_emu: Option<i64>,
    dist_left_emu: Option<i64>,
    dist_right_emu: Option<i64>,
    horiz_pos: Option<&'static str>,
    horiz_rel: Option<&'static str>,
    vert_pos: Option<&'static str>,
    vert_rel: Option<&'static str>,
    wrap: Option<&'static str>,
    run_through: Option<&'static str>,
    has_wrap_polygon: bool,
}

/// Exports `<w:drawing>`, returning ODF XML fragment (empty if omitted/unsupported).
pub(super) fn export_w_drawing(
    drawing: &OoxmlElement,
    ctx: &mut DrawingEmitCtx<'_>,
) -> Result<String, IoError> {
    ctx.cancel.check()?;
    for child in child_elements(drawing) {
        if child.local_name.as_ref() == "inline" {
            return export_wp_container(child, false, ctx);
        }
        if child.local_name.as_ref() == "anchor" {
            return export_wp_container(child, true, ctx);
        }
    }
    warn_loss(
        ctx.warnings,
        Some(ctx.owner_part.as_str()),
        "unsupported <w:drawing> without wp:inline/wp:anchor omitted from ODT",
    );
    Ok(String::new())
}

/// Exports `<mc:AlternateContent>` (checking `<mc:Choice>` first and falling back to `<mc:Fallback>`).
pub(super) fn export_mc_alternate_content(
    alt_elem: &OoxmlElement,
    ctx: &mut DrawingEmitCtx<'_>,
) -> Result<String, IoError> {
    ctx.cancel.check()?;
    let choice = child_elements(alt_elem).find(|e| e.local_name.as_ref() == "Choice");
    let fallback = child_elements(alt_elem).find(|e| e.local_name.as_ref() == "Fallback");

    if let Some(ch) = choice {
        let mut choice_warnings = WarningCollector::new(64);
        let saved_warnings = std::mem::replace(ctx.warnings, choice_warnings);
        let res = export_alt_branch(ch, ctx)?;
        choice_warnings = std::mem::replace(ctx.warnings, saved_warnings);
        if !res.is_empty() {
            for w in choice_warnings.into_warnings() {
                ctx.warnings.push(w);
            }
            return Ok(res);
        }
    }
    if let Some(fb) = fallback {
        return export_alt_branch(fb, ctx);
    }
    warn_loss(
        ctx.warnings,
        Some(ctx.owner_part.as_str()),
        "mc:AlternateContent contained no exportable drawing content",
    );
    Ok(String::new())
}

fn export_alt_branch(
    branch: &OoxmlElement,
    ctx: &mut DrawingEmitCtx<'_>,
) -> Result<String, IoError> {
    let mut out = String::new();
    for child in child_elements(branch) {
        if child.is_wml("drawing") {
            out.push_str(&export_w_drawing(child, ctx)?);
        } else if child.is_wml("pict") {
            out.push_str(&export_vml_pict(child, ctx)?);
        }
    }
    Ok(out)
}

/// Exports simple VML `<w:pict>` containing `<v:imagedata r:id="..."/>`, warming on vector shapes.
pub(super) fn export_vml_pict(
    pict: &OoxmlElement,
    ctx: &mut DrawingEmitCtx<'_>,
) -> Result<String, IoError> {
    ctx.cancel.check()?;
    if let Some(rid) = find_vml_imagedata_rid(pict)
        && let Some(ResolvedRel::Internal(part_id)) =
            resolve_rel_by_id(ctx.pkg, ctx.owner_part, rid)
        && let Some(reg) = ctx
            .media
            .register_part(ctx.pkg, &part_id, ctx.cancel, ctx.warnings)?
    {
        let (w_pt, h_pt) = reg.natural_pt.unwrap_or((144.0, 108.0));
        let mut out = String::new();
        let gr_style = ctx
            .auto_scope
            .register("graphic", "Gr", None, None, None, String::new())?;
        let esc_style = esc_attr(&gr_style, ctx.warnings)?;
        let esc_href = esc_attr(&reg.path, ctx.warnings)?;
        let w_s = format_odf_length(w_pt, "pt").unwrap_or_else(|| "144pt".to_owned());
        let h_s = format_odf_length(h_pt, "pt").unwrap_or_else(|| "108pt".to_owned());
        let _ = write!(
            out,
            r#"<draw:frame draw:style-name="{esc_style}" text:anchor-type="as-char" svg:width="{w_s}" svg:height="{h_s}"><draw:image xlink:href="{esc_href}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/></draw:frame>"#
        );
        return Ok(out);
    }
    warn_loss(
        ctx.warnings,
        Some(ctx.owner_part.as_str()),
        "VML shape or embedded vector object in <w:pict> omitted from ODT",
    );
    Ok(String::new())
}

fn export_wp_container(
    wp: &OoxmlElement,
    is_anchor: bool,
    ctx: &mut DrawingEmitCtx<'_>,
) -> Result<String, IoError> {
    let mut placement = parse_frame_placement(wp, is_anchor);
    let mut meta = parse_doc_pr_meta(wp);

    let Some(pic) = find_graphic_pic(wp) else {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "non-picture DrawingML graphic (shape/chart/diagram) omitted from ODT",
        );
        return Ok(String::new());
    };
    extract_pic_properties(pic, &mut meta);
    if meta.flipped {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "DrawingML flipH/flipV transform is not directly representable in ODT export",
        );
    }
    if placement.has_wrap_polygon {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "DrawingML wp:wrapPolygon contour wrap approximated by frame bounding-box wrap",
        );
    }

    let resolved = resolve_pic_media(&meta, ctx)?;
    if resolved.svg_path.is_none() && resolved.raster_path.is_none() {
        return Ok(String::new());
    }

    let natural = resolved.svg_nat.or(resolved.raster_nat);
    if placement.cx_emu <= 0 || placement.cy_emu <= 0 {
        if let Some((nw, nh)) = natural {
            placement.cx_emu = (nw * EMU_PER_PT).round() as i64;
            placement.cy_emu = (nh * EMU_PER_PT).round() as i64;
        } else {
            placement.cx_emu = 1_828_800;
            placement.cy_emu = 1_371_600;
        }
    }

    let fo_clip = meta
        .crop
        .and_then(|crop| compute_fo_clip(crop, natural, placement.cx_emu, placement.cy_emu));
    let opacity = meta.alpha_amt.and_then(ooxml_alpha_mod_to_odf_opacity);
    let graphic_props = build_graphic_props_xml(&placement, fo_clip.as_deref(), opacity.as_deref());
    let gr_style = ctx
        .auto_scope
        .register("graphic", "Gr", None, None, None, graphic_props)?;

    write_draw_frame_xml(
        &gr_style,
        &placement,
        &meta,
        &resolved,
        ctx.media,
        ctx.warnings,
    )
}

struct ResolvedPicMedia {
    svg_path: Option<String>,
    svg_nat: Option<(f64, f64)>,
    raster_path: Option<String>,
    raster_nat: Option<(f64, f64)>,
}

fn resolve_pic_media(
    meta: &PictureMeta,
    ctx: &mut DrawingEmitCtx<'_>,
) -> Result<ResolvedPicMedia, IoError> {
    let mut out = ResolvedPicMedia {
        svg_path: None,
        svg_nat: None,
        raster_path: None,
        raster_nat: None,
    };
    if let Some(svg_rid) = meta.svg_rid.as_deref()
        && let Some(ResolvedRel::Internal(part_id)) =
            resolve_rel_by_id(ctx.pkg, ctx.owner_part, svg_rid)
        && let Some(reg) = ctx
            .media
            .register_part(ctx.pkg, &part_id, ctx.cancel, ctx.warnings)?
    {
        out.svg_path = Some(reg.path);
        out.svg_nat = reg.natural_pt;
    }
    if let Some(rast_rid) = meta.raster_rid.as_deref()
        && let Some(ResolvedRel::Internal(part_id)) =
            resolve_rel_by_id(ctx.pkg, ctx.owner_part, rast_rid)
        && let Some(reg) = ctx
            .media
            .register_part(ctx.pkg, &part_id, ctx.cancel, ctx.warnings)?
    {
        out.raster_path = Some(reg.path);
        out.raster_nat = reg.natural_pt;
    }
    if out.svg_path.is_none()
        && out.raster_path.is_none()
        && let Some(link_rid) = meta.raster_link_rid.as_deref()
    {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            format!("external linked image ({link_rid}) omitted from ODT export"),
        );
    }
    Ok(out)
}

fn compute_fo_clip(
    crop: OoxmlCropRect,
    natural_pt: Option<(f64, f64)>,
    cx_emu: i64,
    cy_emu: i64,
) -> Option<String> {
    let (orig_w, orig_h) = if let Some((nw, nh)) = natural_pt {
        (nw, nh)
    } else {
        let disp_w = (cx_emu as f64) / EMU_PER_PT;
        let disp_h = (cy_emu as f64) / EMU_PER_PT;
        let frac_w = 1.0 - f64::from(crop.left + crop.right) / 100_000.0;
        let frac_h = 1.0 - f64::from(crop.top + crop.bottom) / 100_000.0;
        let ow = if frac_w > 0.01 {
            disp_w / frac_w
        } else {
            disp_w
        };
        let oh = if frac_h > 0.01 {
            disp_h / frac_h
        } else {
            disp_h
        };
        (ow, oh)
    };
    src_rect_to_fo_clip(crop, orig_w, orig_h)
}

fn build_graphic_props_xml(
    pl: &FramePlacement,
    fo_clip: Option<&str>,
    opacity: Option<&str>,
) -> String {
    let mut attrs = String::new();
    if let Some(clip) = fo_clip {
        let _ = write!(attrs, r#" fo:clip="{clip}""#);
    }
    if let Some(op) = opacity {
        let _ = write!(attrs, r#" draw:image-opacity="{op}""#);
    }
    if let Some(w) = pl.wrap {
        let _ = write!(attrs, r#" style:wrap="{w}""#);
    }
    if let Some(rt) = pl.run_through {
        let _ = write!(attrs, r#" style:run-through="{rt}""#);
    }
    if let Some(hp) = pl.horiz_pos {
        let _ = write!(attrs, r#" style:horizontal-pos="{hp}""#);
    }
    if let Some(hr) = pl.horiz_rel {
        let _ = write!(attrs, r#" style:horizontal-rel="{hr}""#);
    }
    if let Some(vp) = pl.vert_pos {
        let _ = write!(attrs, r#" style:vertical-pos="{vp}""#);
    }
    if let Some(vr) = pl.vert_rel {
        let _ = write!(attrs, r#" style:vertical-rel="{vr}""#);
    }
    if let Some(d) = pl.dist_top_emu {
        let _ = write!(attrs, r#" fo:margin-top="{}""#, emu_to_odf_pt(d));
    }
    if let Some(d) = pl.dist_bottom_emu {
        let _ = write!(attrs, r#" fo:margin-bottom="{}""#, emu_to_odf_pt(d));
    }
    if let Some(d) = pl.dist_left_emu {
        let _ = write!(attrs, r#" fo:margin-left="{}""#, emu_to_odf_pt(d));
    }
    if let Some(d) = pl.dist_right_emu {
        let _ = write!(attrs, r#" fo:margin-right="{}""#, emu_to_odf_pt(d));
    }
    if attrs.is_empty() {
        String::new()
    } else {
        format!(r#"<style:graphic-properties{attrs}/>"#)
    }
}

fn write_draw_frame_xml(
    gr_style: &str,
    pl: &FramePlacement,
    meta: &PictureMeta,
    media_paths: &ResolvedPicMedia,
    media_reg: &MediaRegistry,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    let mut out = String::new();
    let esc_style = esc_attr(gr_style, warnings)?;
    let _ = write!(
        out,
        r#"<draw:frame draw:style-name="{esc_style}" text:anchor-type="{}""#,
        pl.anchor_type
    );
    if let Some(name) = meta.name.as_deref().filter(|s| !s.is_empty()) {
        let esc_name = esc_attr(name, warnings)?;
        let _ = write!(out, r#" draw:name="{esc_name}""#);
    }
    let _ = write!(
        out,
        r#" svg:width="{}" svg:height="{}""#,
        emu_to_odf_pt(pl.cx_emu),
        emu_to_odf_pt(pl.cy_emu)
    );
    if pl.anchor_type != "as-char" {
        if let Some(x) = pl.x_emu {
            let _ = write!(out, r#" svg:x="{}""#, emu_to_odf_pt(x));
        }
        if let Some(y) = pl.y_emu {
            let _ = write!(out, r#" svg:y="{}""#, emu_to_odf_pt(y));
        }
        if let Some(z) = pl.z_index {
            let _ = write!(out, r#" draw:z-index="{z}""#);
        }
    }
    if let Some(rot) = meta.rot_60k
        && let Some(tf) = ooxml_rot_to_odf_draw_transform(rot)
    {
        let _ = write!(out, r#" draw:transform="{tf}""#);
    }
    out.push('>');

    // Emit SVG <draw:image> first when present, with raster fallback second (ODF §10.4).
    if let Some(svg) = &media_paths.svg_path {
        write_draw_image_elem(&mut out, svg, media_reg, warnings)?;
    }
    if let Some(raster) = &media_paths.raster_path
        && media_paths.svg_path.as_deref() != Some(raster.as_str())
    {
        write_draw_image_elem(&mut out, raster, media_reg, warnings)?;
    }

    if let Some(title) = meta.title.as_deref().filter(|s| !s.is_empty()) {
        let esc_t = esc_text(title, warnings)?;
        let _ = write!(out, "<svg:title>{esc_t}</svg:title>");
    }
    if let Some(descr) = meta.descr.as_deref().filter(|s| !s.is_empty()) {
        let esc_d = esc_text(descr, warnings)?;
        let _ = write!(out, "<svg:desc>{esc_d}</svg:desc>");
    }
    out.push_str("</draw:frame>");
    Ok(out)
}

fn write_draw_image_elem(
    out: &mut String,
    href: &str,
    media_reg: &MediaRegistry,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    if media_reg.flat_xml
        && let Some(bytes) = media_reg.bytes_for_path(href)
    {
        let encoded = BASE64_STANDARD.encode(bytes);
        let _ = write!(
            out,
            "<draw:image><office:binary-data>{encoded}</office:binary-data></draw:image>"
        );
        return Ok(());
    }
    let esc_href = esc_attr(href, warnings)?;
    let _ = write!(
        out,
        r#"<draw:image xlink:href="{esc_href}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/>"#
    );
    Ok(())
}

fn parse_frame_placement(wp: &OoxmlElement, is_anchor: bool) -> FramePlacement {
    let mut pl = FramePlacement {
        anchor_type: if is_anchor { "paragraph" } else { "as-char" },
        ..FramePlacement::default()
    };
    if let Some(ext) = child_elements(wp).find(|e| e.local_name.as_ref() == "extent") {
        pl.cx_emu = ext
            .attr(&XmlNamespace::None, "cx")
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        pl.cy_emu = ext
            .attr(&XmlNamespace::None, "cy")
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
    }
    if !is_anchor {
        return pl;
    }

    if wp.attr(&XmlNamespace::None, "behindDoc") == Some("1") {
        pl.run_through = Some("background");
    }
    if let Some(rh) = wp
        .attr(&XmlNamespace::None, "relativeHeight")
        .and_then(|v| v.trim().parse::<u32>().ok())
        && rh >= 251_658_240
    {
        pl.z_index = Some(rh - 251_658_240);
    }
    pl.dist_top_emu = wp
        .attr(&XmlNamespace::None, "distT")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&v| v > 0);
    pl.dist_bottom_emu = wp
        .attr(&XmlNamespace::None, "distB")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&v| v > 0);
    pl.dist_left_emu = wp
        .attr(&XmlNamespace::None, "distL")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&v| v > 0);
    pl.dist_right_emu = wp
        .attr(&XmlNamespace::None, "distR")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&v| v > 0);
    parse_anchor_position(wp, &mut pl);
    let (wrap, has_wrap_polygon) = parse_anchor_wrap(wp);
    pl.wrap = wrap;
    pl.has_wrap_polygon = has_wrap_polygon;
    pl
}

fn parse_anchor_position(wp: &OoxmlElement, pl: &mut FramePlacement) {
    let mut h_is_page = false;
    let mut v_is_page = false;
    if let Some(pos_h) = child_elements(wp).find(|e| e.local_name.as_ref() == "positionH") {
        let rel_from = pos_h
            .attr(&XmlNamespace::None, "relativeFrom")
            .unwrap_or_default();
        match rel_from {
            "page" => {
                h_is_page = true;
                pl.horiz_rel = Some("page");
            }
            "margin" => pl.horiz_rel = Some("page-content"),
            "leftMargin" => pl.horiz_rel = Some("page-start-margin"),
            "rightMargin" => pl.horiz_rel = Some("page-end-margin"),
            "character" => pl.horiz_rel = Some("char"),
            _ => pl.horiz_rel = Some("paragraph"),
        }
        pl.x_emu = child_elements(pos_h)
            .find(|e| e.local_name.as_ref() == "posOffset")
            .and_then(|e| collect_element_text(e).trim().parse::<i64>().ok());
        pl.horiz_pos = child_elements(pos_h)
            .find(|e| e.local_name.as_ref() == "align")
            .map(|e| match collect_element_text(e).trim() {
                "center" => "center",
                "right" => "right",
                "inside" => "inside",
                "outside" => "outside",
                _ => "left",
            })
            .or(Some("from-left"));
    }

    if let Some(pos_v) = child_elements(wp).find(|e| e.local_name.as_ref() == "positionV") {
        let rel_from = pos_v
            .attr(&XmlNamespace::None, "relativeFrom")
            .unwrap_or_default();
        if rel_from == "page" {
            v_is_page = true;
            pl.vert_rel = Some("page");
        } else if matches!(rel_from, "margin" | "topMargin" | "bottomMargin") {
            pl.vert_rel = Some("page-content");
        } else if rel_from == "line" {
            pl.vert_rel = Some("line");
        } else {
            pl.vert_rel = Some("paragraph");
        }
        pl.y_emu = child_elements(pos_v)
            .find(|e| e.local_name.as_ref() == "posOffset")
            .and_then(|e| collect_element_text(e).trim().parse::<i64>().ok());
        pl.vert_pos = child_elements(pos_v)
            .find(|e| e.local_name.as_ref() == "align")
            .map(|e| match collect_element_text(e).trim() {
                "center" => "middle",
                "bottom" => "bottom",
                _ => "top",
            })
            .or(Some("from-top"));
    }
    if h_is_page && v_is_page {
        pl.anchor_type = "page";
    }
}

fn parse_anchor_wrap(wp: &OoxmlElement) -> (Option<&'static str>, bool) {
    let mut wrap = None;
    let mut has_polygon = false;
    for child in child_elements(wp) {
        match child.local_name.as_ref() {
            "wrapNone" if wrap.is_none() => wrap = Some("run-through"),
            "wrapTopAndBottom" if wrap.is_none() => wrap = Some("none"),
            "wrapSquare" | "wrapTight" | "wrapThrough" => {
                if child_elements(child).any(|c| c.local_name.as_ref() == "wrapPolygon") {
                    has_polygon = true;
                }
                if wrap.is_none() {
                    wrap = Some(match child.attr(&XmlNamespace::None, "wrapText") {
                        Some("left") => "left",
                        Some("right") => "right",
                        Some("largest") => "biggest",
                        _ => "parallel",
                    });
                }
            }
            "wrapPolygon" => has_polygon = true,
            _ => {}
        }
    }
    (wrap, has_polygon)
}

fn parse_doc_pr_meta(wp: &OoxmlElement) -> PictureMeta {
    let mut meta = PictureMeta::default();
    if let Some(doc_pr) = child_elements(wp).find(|e| e.local_name.as_ref() == "docPr") {
        meta.name = doc_pr.attr(&XmlNamespace::None, "name").map(str::to_owned);
        meta.descr = doc_pr.attr(&XmlNamespace::None, "descr").map(str::to_owned);
        meta.title = doc_pr.attr(&XmlNamespace::None, "title").map(str::to_owned);
    }
    meta
}

fn find_graphic_pic(wp: &OoxmlElement) -> Option<&OoxmlElement> {
    let graphic = child_elements(wp).find(|e| e.local_name.as_ref() == "graphic")?;
    let data = child_elements(graphic).find(|e| e.local_name.as_ref() == "graphicData")?;
    child_elements(data).find(|e| e.local_name.as_ref() == "pic")
}

fn extract_pic_properties(pic: &OoxmlElement, meta: &mut PictureMeta) {
    if let Some(nv) = child_elements(pic).find(|e| e.local_name.as_ref() == "nvPicPr")
        && let Some(c_nv) = child_elements(nv).find(|e| e.local_name.as_ref() == "cNvPr")
    {
        if meta.name.is_none() {
            meta.name = c_nv.attr(&XmlNamespace::None, "name").map(str::to_owned);
        }
        if meta.descr.is_none() {
            meta.descr = c_nv.attr(&XmlNamespace::None, "descr").map(str::to_owned);
        }
        if meta.title.is_none() {
            meta.title = c_nv.attr(&XmlNamespace::None, "title").map(str::to_owned);
        }
    }
    if let Some(blip_fill) = child_elements(pic).find(|e| e.local_name.as_ref() == "blipFill") {
        extract_blip_fill(blip_fill, meta);
    }
    if let Some(sp_pr) = child_elements(pic).find(|e| e.local_name.as_ref() == "spPr")
        && let Some(xfrm) = child_elements(sp_pr).find(|e| e.local_name.as_ref() == "xfrm")
    {
        meta.rot_60k = xfrm
            .attr(&XmlNamespace::None, "rot")
            .and_then(|v| v.parse::<i32>().ok());
        meta.flipped = xfrm
            .attr(&XmlNamespace::None, "flipH")
            .is_some_and(|v| matches!(v.trim(), "1" | "true"))
            || xfrm
                .attr(&XmlNamespace::None, "flipV")
                .is_some_and(|v| matches!(v.trim(), "1" | "true"));
    }
}

fn extract_blip_fill(blip_fill: &OoxmlElement, meta: &mut PictureMeta) {
    if let Some(blip) = child_elements(blip_fill).find(|e| e.local_name.as_ref() == "blip") {
        meta.raster_rid = blip.attr(&XmlNamespace::Rels, "embed").map(str::to_owned);
        meta.raster_link_rid = blip.attr(&XmlNamespace::Rels, "link").map(str::to_owned);
        for child in child_elements(blip) {
            if child.local_name.as_ref() == "alphaModFix" {
                meta.alpha_amt = child
                    .attr(&XmlNamespace::None, "amt")
                    .and_then(|v| v.parse::<i32>().ok());
            } else if child.local_name.as_ref() == "extLst" {
                find_svg_blip_rid(child, meta);
            }
        }
    }
    if let Some(src_rect) = child_elements(blip_fill).find(|e| e.local_name.as_ref() == "srcRect") {
        let crop = OoxmlCropRect {
            top: parse_none_i32(src_rect, "t"),
            right: parse_none_i32(src_rect, "r"),
            bottom: parse_none_i32(src_rect, "b"),
            left: parse_none_i32(src_rect, "l"),
        };
        if crop.top != 0 || crop.right != 0 || crop.bottom != 0 || crop.left != 0 {
            meta.crop = Some(crop);
        }
    }
}

fn find_svg_blip_rid(ext_lst: &OoxmlElement, meta: &mut PictureMeta) {
    for ext in child_elements(ext_lst) {
        if ext.local_name.as_ref() != "ext" {
            continue;
        }
        for inner in child_elements(ext) {
            if inner.local_name.as_ref() == "svgBlip" {
                meta.svg_rid = inner.attr(&XmlNamespace::Rels, "embed").map(str::to_owned);
                return;
            }
        }
    }
}

fn parse_none_i32(elem: &OoxmlElement, attr: &str) -> i32 {
    elem.attr(&XmlNamespace::None, attr)
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0)
}

fn find_vml_imagedata_rid(root: &OoxmlElement) -> Option<&str> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![root];
    while let Some(el) = stack.pop() {
        let ptr = el as *const OoxmlElement as usize;
        if !seen.insert(ptr) {
            continue;
        }
        if el.local_name.as_ref() == "imagedata" {
            return el
                .attr(&XmlNamespace::Rels, "id")
                .or_else(|| el.attr(&XmlNamespace::Rels, "href"));
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce.as_ref());
            }
        }
    }
    None
}
