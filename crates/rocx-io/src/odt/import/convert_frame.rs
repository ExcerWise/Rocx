use super::*;

// ============================================================================
// Images & Drawings (<draw:frame> -> <wp:inline> / <wp:anchor>)
// ============================================================================

pub(super) fn collect_inline_frame(
    ctx: &mut OdtImportContext<'_>,
    collector: &mut ParaCollector,
    frame: &RawXmlElement,
    story: StoryKind,
) -> Result<(), IoError> {
    if let Some(drawing_xml) = convert_draw_frame(ctx, frame, story)? {
        collector.push_non_text_visual(ParaItem::RawInlineXml(format!("<w:r>{drawing_xml}</w:r>")));
    }
    Ok(())
}

pub(super) fn convert_draw_frame(
    ctx: &mut OdtImportContext<'_>,
    frame: &RawXmlElement,
    story: StoryKind,
) -> Result<Option<String>, IoError> {
    let image_elems: Vec<&RawXmlElement> = element_children(frame)
        .filter(|e| e.namespace.as_str() == ODF_DRAW_NS && e.local_name.as_ref() == "image")
        .collect();

    if image_elems.is_empty() {
        let kind_desc = element_children(frame)
            .find(|e| e.namespace.as_str() == ODF_DRAW_NS)
            .map_or("frame", |e| e.local_name.as_ref());
        ctx.warn(
            ImportWarningKind::Loss,
            None,
            format!("skipped ODT drawing frame containing unsupported <draw:{kind_desc}>"),
        );
        return Ok(None);
    }

    let mut chosen = None;
    for img_el in &image_elems {
        if let Some(imported) = try_load_frame_image(ctx, img_el)? {
            chosen = Some(imported);
            break;
        }
    }
    let Some(media) = chosen else {
        return Ok(None);
    };

    let (cx, cy) = compute_drawing_extent_emu(frame, media.natural_pt);
    let anchor_type = odf_attr(frame, ODF_TEXT_NS, "anchor-type").unwrap_or("paragraph");
    let style_name = odf_attr(frame, ODF_DRAW_NS, "style-name");
    let g_props = ctx.catalog.resolve_graphic(story.style_scope(), style_name);
    let title = extract_frame_meta_text(frame, "title");
    let descr = extract_frame_meta_text(frame, "desc");
    let frame_name = odf_attr(frame, ODF_DRAW_NS, "name").unwrap_or("Image");
    let doc_pr_id = ctx.alloc_drawing_id();
    let rel_id = ctx
        .rels_for(story)
        .alloc_rel(REL_TYPE_IMAGE, media.rel_target, false);

    let orig_pt = (
        if media.natural_pt.0 > 0.0 {
            media.natural_pt.0
        } else {
            (cx as f64) / EMU_PER_PT
        },
        if media.natural_pt.1 > 0.0 {
            media.natural_pt.1
        } else {
            (cy as f64) / EMU_PER_PT
        },
    );
    let pic_spec = DrawingPicSpec {
        pic_id: doc_pr_id,
        name: frame_name,
        rel_id: &rel_id,
        cx,
        cy,
        orig_pt,
    };
    let graphic = build_graphic_xml(frame, &g_props, &pic_spec)?;

    let spec = DrawingSpec {
        id: doc_pr_id,
        name: frame_name,
        title: title.as_deref(),
        descr: descr.as_deref(),
        cx,
        cy,
        graphic: &graphic,
    };
    let mut drawing = String::with_capacity(512);
    drawing.push_str("<w:drawing>");
    if anchor_type == "as-char" {
        build_inline_drawing_xml(&mut drawing, &spec)?;
    } else {
        build_anchor_drawing_xml(&mut drawing, frame, &g_props, anchor_type, &spec)?;
    }
    drawing.push_str("</w:drawing>");
    Ok(Some(drawing))
}

pub(super) fn try_load_frame_image(
    ctx: &mut OdtImportContext<'_>,
    img_el: &RawXmlElement,
) -> Result<Option<ImportedMedia>, IoError> {
    if ctx.media.placements >= MAX_ODT_IMAGES {
        return Err(IoError::LimitExceeded(format!(
            "ODT embedded image count exceeds MAX_ODT_IMAGES ({MAX_ODT_IMAGES})"
        )));
    }
    let Some(raw_href) = odf_attr(img_el, ODF_XLINK_NS, "href").filter(|s| !s.trim().is_empty())
    else {
        return try_load_inline_binary_image(ctx, img_el);
    };
    let trimmed = raw_href.trim();
    if is_external_uri(trimmed) {
        ctx.warn(
            ImportWarningKind::Loss,
            None,
            format!("skipped external ODT image URL `{trimmed}` without network fetch"),
        );
        return Ok(None);
    }

    let stripped = trimmed.strip_prefix("./").unwrap_or(trimmed);
    let Ok(norm) = normalize_part_name(stripped) else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            None,
            format!("skipped invalid internal ODT image path `{trimmed}`"),
        );
        return Ok(None);
    };
    let part_key = norm.as_str().to_owned();

    if let Some(cached) = ctx.media.by_odt_path.get(&part_key).cloned() {
        ctx.media.placements += 1;
        return Ok(Some(cached));
    }

    let Some(raw_bytes) = ctx.archive.entries.get(&part_key) else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            Some(&part_key),
            format!("ODT image entry `{part_key}` missing from archive"),
        );
        return Ok(None);
    };

    let manifest_mime = ctx
        .archive
        .manifest_media_types
        .get(&part_key)
        .map(String::as_str);
    let Some((spec, natural_pt)) = validate_image_payload(ctx, &part_key, raw_bytes, manifest_mime)
    else {
        return Ok(None);
    };

    if let Some(existing) = ctx.media.by_payload.get(raw_bytes).cloned() {
        ctx.media.placements += 1;
        ctx.media.by_odt_path.insert(part_key, existing.clone());
        return Ok(Some(existing));
    }

    ctx.media.placements += 1;
    ctx.media.next_media_idx = ctx.media.next_media_idx.saturating_add(1);
    let file_name = format!("img_{}.{}", ctx.media.next_media_idx, spec.ext);
    let full_part = format!("word/media/{file_name}");
    let rel_target = format!("media/{file_name}");

    ctx.media.files.insert(full_part, raw_bytes.clone());
    ctx.media.used_exts.insert((spec.ext, spec.mime));
    let imported = ImportedMedia {
        rel_target,
        natural_pt,
    };
    ctx.media
        .by_payload
        .insert(raw_bytes.clone(), imported.clone());
    ctx.media.by_odt_path.insert(part_key, imported.clone());
    Ok(Some(imported))
}

pub(super) fn try_load_inline_binary_image(
    ctx: &mut OdtImportContext<'_>,
    img_el: &RawXmlElement,
) -> Result<Option<ImportedMedia>, IoError> {
    let Some(bin_el) = element_children(img_el)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "binary-data")
    else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            None,
            "skipped draw:image missing xlink:href",
        );
        return Ok(None);
    };

    let mut b64 = String::new();
    for ch in &bin_el.children {
        if let RawXmlNode::Text(t) = ch {
            for byte_ch in t.chars() {
                if !byte_ch.is_ascii_whitespace() {
                    b64.push(byte_ch);
                }
            }
        }
    }
    let max_b64_bytes = (MAX_IMAGE_BYTES.max(MAX_SVG_BYTES) * 4) / 3 + 16;
    if b64.len() > max_b64_bytes {
        return Err(IoError::LimitExceeded(format!(
            "FODT <office:binary-data> size {} exceeds cap {max_b64_bytes}",
            b64.len()
        )));
    }
    let Ok(raw_bytes) = BASE64_STANDARD.decode(b64.as_bytes()) else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            None,
            "skipped draw:image with invalid base64 <office:binary-data>",
        );
        return Ok(None);
    };
    let Some((spec, natural_pt)) =
        validate_image_payload(ctx, "office:binary-data", &raw_bytes, None)
    else {
        return Ok(None);
    };
    if let Some(existing) = ctx.media.by_payload.get(&raw_bytes).cloned() {
        ctx.media.placements += 1;
        return Ok(Some(existing));
    }

    ctx.media.placements += 1;
    ctx.media.next_media_idx = ctx.media.next_media_idx.saturating_add(1);
    let file_name = format!("img_{}.{}", ctx.media.next_media_idx, spec.ext);
    let full_part = format!("word/media/{file_name}");
    let rel_target = format!("media/{file_name}");
    ctx.media.files.insert(full_part, raw_bytes.clone());
    ctx.media.used_exts.insert((spec.ext, spec.mime));
    let imported = ImportedMedia {
        rel_target,
        natural_pt,
    };
    ctx.media.by_payload.insert(raw_bytes, imported.clone());
    Ok(Some(imported))
}

pub(super) fn validate_image_payload(
    ctx: &mut OdtImportContext<'_>,
    part_key: &str,
    bytes: &[u8],
    manifest_mime: Option<&str>,
) -> Option<(ImageFormatSpec, (f64, f64))> {
    let spec = detect_image_format(bytes, part_key, manifest_mime);
    let Some(spec) = spec else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            Some(part_key),
            format!("unsupported image format at `{part_key}`"),
        );
        return None;
    };

    if spec.is_svg {
        if bytes.len() > MAX_SVG_BYTES {
            ctx.warn(
                ImportWarningKind::Truncated,
                Some(part_key),
                format!("SVG image `{part_key}` exceeds MAX_SVG_BYTES"),
            );
            return None;
        }
        let Ok(svg_root) = read_xml_bounded(bytes, ctx.limits) else {
            ctx.warn(
                ImportWarningKind::UnreadablePart,
                Some(part_key),
                format!("malformed SVG XML in `{part_key}`"),
            );
            return None;
        };
        if svg_root.local_name.as_ref() != "svg" {
            ctx.warn(
                ImportWarningKind::UnreadablePart,
                Some(part_key),
                format!("SVG entry `{part_key}` root is not <svg>"),
            );
            return None;
        }
        let natural =
            probe_image_natural_size_pt(bytes, Some("image/svg+xml")).unwrap_or((144.0, 108.0));
        return Some((spec, natural));
    }

    if bytes.len() > MAX_IMAGE_BYTES {
        ctx.warn(
            ImportWarningKind::Truncated,
            Some(part_key),
            format!("raster image `{part_key}` exceeds MAX_IMAGE_BYTES"),
        );
        return None;
    }
    match decode_raster_image(bytes) {
        Ok(decoded) => {
            let natural =
                probe_image_natural_size_pt(bytes, Some(spec.mime)).unwrap_or_else(|| {
                    (
                        f64::from(decoded.width_px.max(1)) * 0.75,
                        f64::from(decoded.height_px.max(1)) * 0.75,
                    )
                });
            Some((spec, natural))
        }
        Err(err) => {
            ctx.warn(
                ImportWarningKind::UnreadablePart,
                Some(part_key),
                format!("failed to decode raster image `{part_key}`: {err}"),
            );
            None
        }
    }
}

pub(super) fn detect_image_format(
    bytes: &[u8],
    path: &str,
    manifest_mime: Option<&str>,
) -> Option<ImageFormatSpec> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(ImageFormatSpec {
            ext: "png",
            mime: "image/png",
            is_svg: false,
        });
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImageFormatSpec {
            ext: "jpg",
            mime: "image/jpeg",
            is_svg: false,
        });
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageFormatSpec {
            ext: "gif",
            mime: "image/gif",
            is_svg: false,
        });
    }
    if bytes.starts_with(b"BM") {
        return Some(ImageFormatSpec {
            ext: "bmp",
            mime: "image/bmp",
            is_svg: false,
        });
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormatSpec {
            ext: "webp",
            mime: "image/webp",
            is_svg: false,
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
            is_svg: false,
        });
    }
    let looks_svg_mime = manifest_mime.is_some_and(|m| m.eq_ignore_ascii_case("image/svg+xml"));
    let looks_svg_ext = path.to_ascii_lowercase().ends_with(".svg");
    let sniff_prefix = std::str::from_utf8(&bytes[..bytes.len().min(512)]).unwrap_or("");
    if looks_svg_mime || looks_svg_ext || sniff_prefix.contains("<svg") {
        return Some(ImageFormatSpec {
            ext: "svg",
            mime: "image/svg+xml",
            is_svg: true,
        });
    }
    None
}

pub(super) fn is_external_uri(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("http:")
        || lower.starts_with("https:")
        || lower.starts_with("file:")
        || lower.starts_with("ftp:")
        || lower.starts_with("data:")
        || lower.starts_with("mailto:")
        || lower.starts_with("smb:")
        || lower.starts_with("//")
    {
        return true;
    }
    if let Some(colon) = lower.find(':') {
        let scheme = &lower[..colon];
        return !scheme.is_empty()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    }
    false
}

pub(super) fn compute_drawing_extent_emu(
    frame: &RawXmlElement,
    natural_pt: (f64, f64),
) -> (i64, i64) {
    let w_attr = odf_attr(frame, ODF_SVG_NS, "width").and_then(parse_odf_length_emu);
    let h_attr = odf_attr(frame, ODF_SVG_NS, "height").and_then(parse_odf_length_emu);

    let nat_w = ((natural_pt.0 * EMU_PER_PT).round() as i64).clamp(12_700, 100_000_000);
    let nat_h = ((natural_pt.1 * EMU_PER_PT).round() as i64).clamp(12_700, 100_000_000);

    let (w, h) = match (w_attr.filter(|&v| v > 0), h_attr.filter(|&v| v > 0)) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => {
            let scaled_h = (w as f64 * (nat_h as f64 / nat_w.max(1) as f64)).round() as i64;
            (w, scaled_h.max(12_700))
        }
        (None, Some(h)) => {
            let scaled_w = (h as f64 * (nat_w as f64 / nat_h.max(1) as f64)).round() as i64;
            (scaled_w.max(12_700), h)
        }
        (None, None) => (
            nat_w.max(DEFAULT_IMAGE_W_EMU.min(nat_w)),
            nat_h.max(DEFAULT_IMAGE_H_EMU.min(nat_h)),
        ),
    };
    (w.clamp(1, 100_000_000), h.clamp(1, 100_000_000))
}

pub(super) fn extract_frame_meta_text(frame: &RawXmlElement, local: &str) -> Option<String> {
    element_children(frame)
        .find(|e| e.namespace.as_str() == ODF_SVG_NS && e.local_name.as_ref() == local)
        .map(collect_plain_text)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub(super) fn build_inline_drawing_xml(
    out: &mut String,
    spec: &DrawingSpec<'_>,
) -> Result<(), IoError> {
    out.push_str(r#"<wp:inline distT="0" distB="0" distL="0" distR="0">"#);
    let _ = write!(out, r#"<wp:extent cx="{}" cy="{}"/>"#, spec.cx, spec.cy);
    out.push_str(r#"<wp:effectExtent l="0" t="0" r="0" b="0"/>"#);
    write_doc_pr(out, spec.id, spec.name, spec.title, spec.descr)?;
    let _ = write!(
        out,
        r#"<wp:cNvGraphicFramePr><a:graphicFrameLocks xmlns:a="{DRAWINGML_NS}" noChangeAspect="1"/></wp:cNvGraphicFramePr>"#
    );
    out.push_str(spec.graphic);
    out.push_str("</wp:inline>");
    Ok(())
}

pub(super) fn build_anchor_drawing_xml(
    out: &mut String,
    frame: &RawXmlElement,
    g_props: &OdtGraphicProps,
    anchor_type: &str,
    spec: &DrawingSpec<'_>,
) -> Result<(), IoError> {
    let x_emu = odf_attr(frame, ODF_SVG_NS, "x")
        .and_then(parse_odf_length_emu)
        .unwrap_or(0)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    let y_emu = odf_attr(frame, ODF_SVG_NS, "y")
        .and_then(parse_odf_length_emu)
        .unwrap_or(0)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    let behind = if g_props.behind_doc { "1" } else { "0" };
    let rel_h = odf_attr(frame, ODF_DRAW_NS, "z-index")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .map_or(251_658_240, |z| 251_658_240u32.saturating_add(z));

    let h_rel = if anchor_type == "page" && g_props.horiz_rel == "column" {
        "page"
    } else {
        g_props.horiz_rel
    };
    let v_rel = if anchor_type == "page" && g_props.vert_rel == "paragraph" {
        "page"
    } else {
        g_props.vert_rel
    };

    let _ = write!(
        out,
        r#"<wp:anchor distT="{}" distB="{}" distL="{}" distR="{}" simplePos="0" relativeHeight="{rel_h}" behindDoc="{behind}" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>"#,
        g_props.dist_top_emu,
        g_props.dist_bottom_emu,
        g_props.dist_left_emu,
        g_props.dist_right_emu
    );
    let _ = write!(out, r#"<wp:positionH relativeFrom="{h_rel}">"#);
    if let Some(h_align) = g_props.horiz_pos {
        let _ = write!(out, "<wp:align>{h_align}</wp:align>");
    } else {
        let _ = write!(out, "<wp:posOffset>{x_emu}</wp:posOffset>");
    }
    out.push_str("</wp:positionH>");

    let _ = write!(out, r#"<wp:positionV relativeFrom="{v_rel}">"#);
    if let Some(v_align) = g_props.vert_pos {
        let _ = write!(out, "<wp:align>{v_align}</wp:align>");
    } else {
        let _ = write!(out, "<wp:posOffset>{y_emu}</wp:posOffset>");
    }
    out.push_str("</wp:positionV>");
    let _ = write!(out, r#"<wp:extent cx="{}" cy="{}"/>"#, spec.cx, spec.cy);
    match g_props.wrap {
        OdtGraphicWrap::None => out.push_str("<wp:wrapNone/>"),
        OdtGraphicWrap::TopAndBottom => out.push_str("<wp:wrapTopAndBottom/>"),
        OdtGraphicWrap::SquareBothSides => out.push_str(r#"<wp:wrapSquare wrapText="bothSides"/>"#),
        OdtGraphicWrap::SquareLeft => out.push_str(r#"<wp:wrapSquare wrapText="left"/>"#),
        OdtGraphicWrap::SquareRight => out.push_str(r#"<wp:wrapSquare wrapText="right"/>"#),
        OdtGraphicWrap::SquareLargest => out.push_str(r#"<wp:wrapSquare wrapText="largest"/>"#),
    }
    write_doc_pr(out, spec.id, spec.name, spec.title, spec.descr)?;
    out.push_str(spec.graphic);
    out.push_str("</wp:anchor>");
    Ok(())
}

pub(super) fn write_doc_pr(
    out: &mut String,
    id: u32,
    name: &str,
    title: Option<&str>,
    descr: Option<&str>,
) -> Result<(), IoError> {
    let esc_name = escape_xml_attr(name).map_err(map_store_error)?;
    let _ = write!(out, r#"<wp:docPr id="{id}" name="{esc_name}""#);
    if let Some(t) = title {
        let esc_t = escape_xml_attr(t).map_err(map_store_error)?;
        let _ = write!(out, r#" title="{esc_t}""#);
    }
    if let Some(d) = descr {
        let esc_d = escape_xml_attr(d).map_err(map_store_error)?;
        let _ = write!(out, r#" descr="{esc_d}""#);
    }
    out.push_str("/>");
    Ok(())
}

pub(super) fn build_graphic_xml(
    frame: &RawXmlElement,
    g_props: &OdtGraphicProps,
    spec: &DrawingPicSpec<'_>,
) -> Result<String, IoError> {
    let esc_name = escape_xml_attr(spec.name).map_err(map_store_error)?;
    let esc_rel = escape_xml_attr(spec.rel_id).map_err(map_store_error)?;
    let rot_attr = odf_attr(frame, ODF_DRAW_NS, "transform")
        .and_then(parse_odf_draw_transform_rot)
        .filter(|&r| r != 0)
        .map(|r| format!(r#" rot="{r}""#))
        .unwrap_or_default();

    let alpha_xml = g_props
        .opacity_amt
        .filter(|&amt| (0..=100_000).contains(&amt))
        .map(|amt| format!(r#"<a:alphaModFix amt="{amt}"/>"#))
        .unwrap_or_default();

    let src_rect_xml = g_props
        .clip
        .as_deref()
        .and_then(|clip| fo_clip_to_src_rect(clip, spec.orig_pt.0, spec.orig_pt.1))
        .filter(|r| r.left != 0 || r.top != 0 || r.right != 0 || r.bottom != 0)
        .map(|r| {
            format!(
                r#"<a:srcRect l="{}" t="{}" r="{}" b="{}"/>"#,
                r.left, r.top, r.right, r.bottom
            )
        })
        .unwrap_or_default();

    let mut out = String::with_capacity(384);
    let _ = write!(
        out,
        r#"<a:graphic xmlns:a="{DRAWINGML_NS}"><a:graphicData uri="{PIC_NS}"><pic:pic xmlns:pic="{PIC_NS}"><pic:nvPicPr><pic:cNvPr id="{}" name="{esc_name}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{esc_rel}">{alpha_xml}</a:blip>{src_rect_xml}<a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm{rot_attr}><a:off x="0" y="0"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>"#,
        spec.pic_id, spec.cx, spec.cy
    );
    Ok(out)
}

// ============================================================================
// Footnotes & Endnotes
// ============================================================================

pub(super) fn collect_inline_note(
    ctx: &mut OdtImportContext<'_>,
    collector: &mut ParaCollector,
    note_el: &RawXmlElement,
    fmt: &RunFormat,
    story: StoryKind,
) -> Result<(), IoError> {
    if story != StoryKind::MainBody {
        ctx.warn(
            ImportWarningKind::Loss,
            None,
            "flattened nested footnote/endnote outside main body",
        );
        return Ok(());
    }

    let is_endnote = odf_attr(note_el, ODF_TEXT_NS, "note-class")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("endnote"));
    let (note_id, note_story, ref_style, ref_tag, marker_tag) = if is_endnote {
        let id = ctx.next_endnote_id;
        ctx.next_endnote_id = ctx.next_endnote_id.saturating_add(1);
        (
            id,
            StoryKind::Endnote,
            "EndnoteReference",
            "w:endnoteReference",
            "w:endnoteRef",
        )
    } else {
        let id = ctx.next_footnote_id;
        ctx.next_footnote_id = ctx.next_footnote_id.saturating_add(1);
        (
            id,
            StoryKind::Footnote,
            "FootnoteReference",
            "w:footnoteReference",
            "w:footnoteRef",
        )
    };

    let body_el = element_children(note_el)
        .find(|e| e.namespace.as_str() == ODF_TEXT_NS && e.local_name.as_ref() == "note-body");
    let note_body_xml = emit_note_body_xml(ctx, body_el, note_story, ref_style, marker_tag)?;

    if is_endnote {
        ctx.endnotes.push(NoteEntry {
            id: note_id,
            body_xml: note_body_xml,
        });
    } else {
        ctx.footnotes.push(NoteEntry {
            id: note_id,
            body_xml: note_body_xml,
        });
    }

    let mut run = String::new();
    let mut ref_fmt = fmt.clone();
    ref_fmt.r_style_id = Some(ref_style.to_owned());
    write_run_xml(ctx, &mut run, &ref_fmt, None, |buf| {
        let _ = write!(buf, r#"<{ref_tag} w:id="{note_id}"/>"#);
        Ok(())
    })?;
    collector.push_non_text_visual(ParaItem::RawInlineXml(run));
    Ok(())
}

pub(super) fn emit_note_body_xml(
    ctx: &mut OdtImportContext<'_>,
    body_opt: Option<&RawXmlElement>,
    story: StoryKind,
    ref_style: &str,
    marker_tag: &str,
) -> Result<String, IoError> {
    let mut raw_blocks = String::new();
    let mut state = StoryStreamState::default();
    if let Some(body) = body_opt {
        emit_block_children(ctx, &mut raw_blocks, &mut state, body, story, 0)?;
    }
    flush_unclosed_story_markers(ctx, &mut raw_blocks, &mut state);

    let ref_run = format!(
        r#"<w:r><w:rPr><w:rStyle w:val="{ref_style}"/></w:rPr><{marker_tag}/></w:r><w:r><w:t xml:space="preserve"> </w:t></w:r>"#
    );
    Ok(inject_note_marker_into_first_para(&raw_blocks, &ref_run))
}

pub(super) fn inject_note_marker_into_first_para(blocks: &str, ref_run: &str) -> String {
    if let Some(p_start) = blocks.find("<w:p>") {
        let after_p = &blocks[p_start + 5..];
        if after_p.starts_with("<w:pPr>")
            && let Some(ppr_end) = after_p.find("</w:pPr>")
        {
            let insert_at = p_start + 5 + ppr_end + 8;
            return format!("{}{ref_run}{}", &blocks[..insert_at], &blocks[insert_at..]);
        }
        let insert_at = p_start + 5;
        return format!("{}{ref_run}{}", &blocks[..insert_at], &blocks[insert_at..]);
    }
    format!("<w:p>{ref_run}</w:p>{blocks}")
}

pub(super) fn build_notes_part_xml(entries: &[NoteEntry], is_endnotes: bool) -> String {
    let (root_tag, item_tag) = if is_endnotes {
        ("w:endnotes", "w:endnote")
    } else {
        ("w:footnotes", "w:footnote")
    };
    let mut xml = String::with_capacity(1024);
    let _ = write!(
        xml,
        r#"{XML_HEADER}<{root_tag} xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">"#
    );
    let _ = write!(
        xml,
        r#"<{item_tag} w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></{item_tag}><{item_tag} w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></{item_tag}>"#
    );
    for entry in entries {
        let _ = write!(
            xml,
            r#"<{item_tag} w:id="{}">{}</{item_tag}>"#,
            entry.id, entry.body_xml
        );
    }
    let _ = write!(xml, "</{root_tag}>");
    xml
}

pub(super) fn hf_rels_path_for(part_path: &str) -> String {
    let fname = part_path.strip_prefix("word/").unwrap_or(part_path);
    format!("word/_rels/{fname}.rels")
}
