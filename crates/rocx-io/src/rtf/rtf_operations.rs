use super::*;

pub(super) fn build_rtf_from_package(
    pkg: &OoxmlPackage,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    let mut cat = RtfExportCatalog::new(pkg, cancel, warnings);
    let meta = PackageMetadata::from_package(pkg);
    let mut out = String::from("{\\rtf1\\ansi\\ansicpg1252\\deff0\n");

    write_rtf_fonttbl(&cat, &mut out);
    write_rtf_colortbl(&cat, &mut out);
    write_rtf_list_tables(&cat, &mut out);
    write_rtf_info(&meta, &mut out);

    if let Some(body) = find_wml_child(&pkg.main_part().root, "body") {
        if let Some(sect_pr) = find_wml_child(body, "sectPr") {
            write_rtf_page_setup(sect_pr, &mut out);
        }
        emit_rtf_block_children(&body.children, 0, &mut cat, &mut out)?;
    }

    out.push('}');
    Ok(out)
}

pub(super) fn write_rtf_fonttbl(cat: &RtfExportCatalog<'_>, out: &mut String) {
    out.push_str("{\\fonttbl");
    for (idx, name) in cat.fonts.iter().enumerate() {
        let _ = write!(out, "{{\\f{idx}\\fnil ");
        push_rtf_escaped_text(name, out);
        out.push_str(";}");
    }
    out.push_str("}\n");
}

pub(super) fn write_rtf_colortbl(cat: &RtfExportCatalog<'_>, out: &mut String) {
    out.push_str("{\\colortbl ;");
    for hex in &cat.colors {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&hex[0..2], 16),
            u8::from_str_radix(&hex[2..4], 16),
            u8::from_str_radix(&hex[4..6], 16),
        ) {
            let _ = write!(out, "\\red{r}\\green{g}\\blue{b};");
        }
    }
    out.push_str("}\n");
}

pub(super) fn write_rtf_list_tables(cat: &RtfExportCatalog<'_>, out: &mut String) {
    if cat.list_ls_map.is_empty() {
        return;
    }
    out.push_str("{\\*\\listtable\n");
    for (num_id, ls) in &cat.list_ls_map {
        let kind = cat
            .list_kinds
            .get(num_id)
            .copied()
            .unwrap_or(RtfListKind::Ordered);
        let _ = write!(out, "{{\\list\\listtemplateid{ls}\\listhybrid");
        for lvl in 0..9usize {
            let indent = 720 * (lvl + 1);
            match kind {
                RtfListKind::Bullet => {
                    let _ = write!(
                        out,
                        "{{\\listlevel\\levelnfc23\\levelnfcn23\\leveljc0\\levelfollow0{{\\leveltext\\'01\\u8226 ?;}}{{\\levelnumbers;}}\\fi-360\\li{indent}}}"
                    );
                }
                RtfListKind::Ordered => {
                    let nfc = match lvl % 3 {
                        0 => 0,
                        1 => 4,
                        _ => 2,
                    };
                    let _ = write!(
                        out,
                        "{{\\listlevel\\levelnfc{nfc}\\levelnfcn{nfc}\\leveljc0\\levelfollow0{{\\leveltext\\'02\\'{lvl:02x}.;}}{{\\levelnumbers\\'01;}}\\fi-360\\li{indent}}}"
                    );
                }
            }
        }
        let _ = writeln!(out, "\\listid{ls}}}");
    }
    out.push_str("}\n{\\*\\listoverridetable");
    for ls in cat.list_ls_map.values() {
        let _ = write!(
            out,
            "{{\\listoverride\\listid{ls}\\listoverridecount0\\ls{ls}}}"
        );
    }
    out.push_str("}\n");
}

pub(super) fn write_rtf_info(meta: &PackageMetadata, out: &mut String) {
    let title = meta.title.as_deref().filter(|s| !s.is_empty());
    let author = meta.author.as_deref().filter(|s| !s.is_empty());
    let subject = meta.subject.as_deref().filter(|s| !s.is_empty());
    let keywords = meta.keywords.as_deref().filter(|s| !s.is_empty());
    if title.is_none() && author.is_none() && subject.is_none() && keywords.is_none() {
        return;
    }
    out.push_str("{\\info");
    if let Some(t) = title {
        out.push_str("{\\title ");
        push_rtf_escaped_text(t, out);
        out.push('}');
    }
    if let Some(a) = author {
        out.push_str("{\\author ");
        push_rtf_escaped_text(a, out);
        out.push('}');
    }
    if let Some(s) = subject {
        out.push_str("{\\subject ");
        push_rtf_escaped_text(s, out);
        out.push('}');
    }
    if let Some(k) = keywords {
        out.push_str("{\\keywords ");
        push_rtf_escaped_text(k, out);
        out.push('}');
    }
    out.push_str("}\n");
}

pub(super) fn write_rtf_page_setup(sect_pr: &OoxmlElement, out: &mut String) {
    if let Some(pg_sz) = find_wml_child(sect_pr, "pgSz") {
        if let Some(w) = pg_sz
            .wml_attr("w")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            let _ = write!(out, "\\paperw{w}");
        }
        if let Some(h) = pg_sz
            .wml_attr("h")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            let _ = write!(out, "\\paperh{h}");
        }
    }
    if let Some(pg_mar) = find_wml_child(sect_pr, "pgMar") {
        for (attr, cmd) in [
            ("left", "\\margl"),
            ("right", "\\margr"),
            ("top", "\\margt"),
            ("bottom", "\\margb"),
        ] {
            if let Some(v) = pg_mar
                .wml_attr(attr)
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                let _ = write!(out, "{cmd}{v}");
            }
        }
    }
    out.push('\n');
}

pub(super) fn emit_rtf_block_children(
    children: &[OoxmlNode],
    depth: usize,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    for node in children {
        cat.cancel.check()?;
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_deleted_elem(elem) || elem.is_wml("sectPr") {
            continue;
        }
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            emit_rtf_paragraph(elem, false, cat, out)?;
            out.push_str("\\par\n");
        } else if elem.kind == NodeKind::Table || elem.is_wml("tbl") {
            emit_rtf_table(elem, depth + 1, cat, out)?;
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                emit_rtf_block_children(&content.children, depth + 1, cat, out)?;
            }
        } else if is_inserted_wrapper(elem) {
            emit_rtf_block_children(&elem.children, depth + 1, cat, out)?;
        }
    }
    Ok(())
}

pub(super) fn emit_rtf_paragraph(
    para: &OoxmlElement,
    in_table: bool,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let owner_part = cat.pkg.main_part_id();
    emit_rtf_paragraph_in(para, in_table, owner_part, cat, out)
}

/// Writes one paragraph (`\pard`, its properties and inline content) whose
/// relationships (hyperlinks, images) resolve against `owner_part`.
pub(super) fn emit_rtf_paragraph_in(
    para: &OoxmlElement,
    in_table: bool,
    owner_part: &PartId,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let p_pr = find_wml_child(para, "pPr");
    let style_id = p_pr
        .and_then(|p| find_wml_child(p, "pStyle"))
        .and_then(|s| s.wml_attr("val"))
        .map(str::to_owned)
        .or_else(|| cat.default_para_id.clone());
    let chain = style_id
        .as_deref()
        .map(|id| cat.resolve_style_chain(id))
        .unwrap_or_default();

    let mut base_run = RtfRunProps::default();
    for def in chain.iter().rev() {
        apply_props_to_rtf_run(&def.r_pr, cat, &mut base_run);
    }

    out.push_str("\\pard");
    if in_table {
        out.push_str("\\intbl");
    }
    emit_rtf_para_props(p_pr, &chain, cat, out);

    emit_rtf_inline_children(&para.children, 0, owner_part, &base_run, cat, out)
}

pub(super) fn emit_rtf_para_props(
    p_pr: Option<&OoxmlElement>,
    chain: &[StyleDefinition],
    cat: &RtfExportCatalog<'_>,
    out: &mut String,
) {
    if let Some(lvl) = resolve_outline_lvl(p_pr, chain) {
        let _ = write!(out, "\\outlinelevel{lvl}");
    }
    let list_marker = resolve_num_pr(p_pr, chain).and_then(|(num_id, ilvl)| {
        let ls = *cat.list_ls_map.get(&num_id)?;
        let kind = cat
            .list_kinds
            .get(&num_id)
            .copied()
            .unwrap_or(RtfListKind::Ordered);
        let marker = match kind {
            RtfListKind::Bullet => "\\u8226?",
            RtfListKind::Ordered => match ilvl % 3 {
                0 => "1.",
                1 => "a.",
                _ => "i.",
            },
        };
        // Indents come from the `\listlevel` definition; direct `w:ind`
        // values are written by `emit_rtf_ppr_direct`.
        let _ = write!(out, "\\ls{ls}\\ilvl{ilvl}");
        Some(marker)
    });

    if let Some(pr) = p_pr {
        emit_rtf_ppr_direct(pr, out);
    }
    out.push(' ');
    if let Some(marker) = list_marker {
        let _ = write!(out, "{{\\listtext\\f0 {marker}\\tab}}");
    }
}

pub(super) fn emit_rtf_ppr_direct(pr: &OoxmlElement, out: &mut String) {
    if let Some(jc) = find_wml_child(pr, "jc").and_then(|e| e.wml_attr("val")) {
        let code = match jc.trim() {
            "center" => "\\qc",
            "right" | "end" => "\\qr",
            "both" => "\\qj",
            _ => "\\ql",
        };
        out.push_str(code);
    }
    if let Some(ind) = find_wml_child(pr, "ind") {
        if let Some(l) = ind
            .wml_attr("left")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            let _ = write!(out, "\\li{l}");
        }
        if let Some(r) = ind
            .wml_attr("right")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            let _ = write!(out, "\\ri{r}");
        }
        if let Some(f) = ind
            .wml_attr("firstLine")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            let _ = write!(out, "\\fi{f}");
        } else if let Some(h) = ind
            .wml_attr("hanging")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            let _ = write!(out, "\\fi-{}", h.unsigned_abs());
        }
    }
    if let Some(sp) = find_wml_child(pr, "spacing") {
        if let Some(b) = sp
            .wml_attr("before")
            .and_then(|s| s.trim().parse::<u32>().ok())
        {
            let _ = write!(out, "\\sb{b}");
        }
        if let Some(a) = sp
            .wml_attr("after")
            .and_then(|s| s.trim().parse::<u32>().ok())
        {
            let _ = write!(out, "\\sa{a}");
        }
    }
    if find_wml_child(pr, "pageBreakBefore").is_some() {
        out.push_str("\\pagebb");
    }
}

pub(super) fn resolve_outline_lvl(
    p_pr: Option<&OoxmlElement>,
    chain: &[StyleDefinition],
) -> Option<u8> {
    if let Some(val) = p_pr
        .and_then(|p| find_wml_child(p, "outlineLvl"))
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.trim().parse::<u8>().ok())
        .filter(|&l| l < 9)
    {
        return Some(val);
    }
    for def in chain {
        if let Some(prop) = def.p_pr.iter().find(|p| p.local_name == "outlineLvl")
            && let Some(val) = prop.attributes.get("val")
            && let Ok(lvl) = val.trim().parse::<u8>()
            && lvl < 9
        {
            return Some(lvl);
        }
    }
    for def in chain {
        if let Some(lvl) = heading_level_from_style_name(&def.style_id)
            .or_else(|| heading_level_from_style_name(&def.name))
        {
            return Some(lvl - 1);
        }
    }
    None
}

pub(super) fn resolve_num_pr(
    p_pr: Option<&OoxmlElement>,
    chain: &[StyleDefinition],
) -> Option<(String, u8)> {
    if let Some(np) = p_pr.and_then(|p| find_wml_child(p, "numPr")) {
        let num_id = find_wml_child(np, "numId")
            .and_then(|e| e.wml_attr("val"))
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "0")?;
        let ilvl = find_wml_child(np, "ilvl")
            .and_then(|e| e.wml_attr("val"))
            .and_then(|v| v.trim().parse::<u8>().ok())
            .unwrap_or(0)
            .min(MAX_RTF_LIST_LEVEL);
        return Some((num_id.to_owned(), ilvl));
    }
    for def in chain {
        if let Some(prop) = def.p_pr.iter().find(|p| p.local_name == "numId")
            && let Some(num_id) = prop.attributes.get("val").map(String::as_str)
            && !num_id.is_empty()
            && num_id != "0"
        {
            let ilvl = def
                .p_pr
                .iter()
                .find(|p| p.local_name == "ilvl")
                .and_then(|p| p.attributes.get("val"))
                .and_then(|v| v.trim().parse::<u8>().ok())
                .unwrap_or(0)
                .min(MAX_RTF_LIST_LEVEL);
            return Some((num_id.to_owned(), ilvl));
        }
    }
    None
}

pub(super) fn emit_rtf_inline_children(
    children: &[OoxmlNode],
    depth: usize,
    owner_part: &PartId,
    base_run: &RtfRunProps,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    for node in children {
        cat.cancel.check()?;
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_deleted_elem(elem) || elem.is_wml("pPr") {
            continue;
        }
        if elem.kind == NodeKind::Run || elem.is_wml("r") {
            emit_rtf_run(elem, owner_part, base_run, cat, out)?;
        } else if elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink") {
            emit_rtf_hyperlink(elem, depth + 1, owner_part, base_run, cat, out)?;
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                emit_rtf_inline_children(
                    &content.children,
                    depth + 1,
                    owner_part,
                    base_run,
                    cat,
                    out,
                )?;
            }
        } else if is_inserted_wrapper(elem) || elem.is_wml("fldSimple") {
            emit_rtf_inline_children(&elem.children, depth + 1, owner_part, base_run, cat, out)?;
        }
    }
    Ok(())
}

pub(super) fn emit_rtf_hyperlink(
    link: &OoxmlElement,
    depth: usize,
    owner_part: &PartId,
    base_run: &RtfRunProps,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let url = link
        .attr(&XmlNamespace::Rels, "id")
        .and_then(|rid| {
            cat.pkg
                .relationships()
                .for_owner(Some(owner_part))
                .iter()
                .find(|r| r.id == rid && r.rel_type == REL_TYPE_HYPERLINK)
        })
        .and_then(|r| sanitize_hyperlink_url(&r.raw_target));

    if let Some(safe_url) = url {
        out.push_str("{\\field{\\*\\fldinst{HYPERLINK \"");
        push_rtf_escaped_text(&safe_url, out);
        out.push_str("\"}}{\\fldrslt{");
        emit_rtf_inline_children(&link.children, depth, owner_part, base_run, cat, out)?;
        out.push_str("}}}");
    } else {
        emit_rtf_inline_children(&link.children, depth, owner_part, base_run, cat, out)?;
    }
    Ok(())
}

pub(super) fn emit_rtf_run(
    run: &OoxmlElement,
    owner_part: &PartId,
    base_run: &RtfRunProps,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let mut props = base_run.clone();
    if let Some(r_pr) = find_wml_child(run, "rPr") {
        if let Some(rs) = find_wml_child(r_pr, "rStyle").and_then(|e| e.wml_attr("val")) {
            let chain = cat.resolve_style_chain(rs);
            for def in chain.iter().rev() {
                apply_props_to_rtf_run(&def.r_pr, cat, &mut props);
            }
        }
        apply_rpr_elem_to_rtf_run(r_pr, cat, &mut props);
    }

    out.push('{');
    write_rtf_run_flags(&props, out);

    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("rPr") || is_deleted_elem(ce) {
            continue;
        }
        if ce.is_wml("t") {
            for txt_node in &ce.children {
                if let Some(t) = txt_node.as_text() {
                    push_rtf_escaped_text(&t.value, out);
                }
            }
        } else if ce.is_wml("tab") {
            out.push_str("\\tab ");
        } else if ce.is_wml("br") || ce.is_wml("cr") {
            if ce.wml_attr("type") == Some("page") {
                out.push_str("\\page ");
            } else {
                out.push_str("\\line ");
            }
        } else if ce.is_wml("noBreakHyphen") {
            out.push_str("\\_");
        } else if ce.is_wml("softHyphen") {
            out.push_str("\\-");
        } else if ce.is_wml("footnoteReference")
            && let Some(id) = ce.wml_attr("id")
        {
            emit_rtf_footnote_ref(id, cat, out)?;
        } else if ce.is_wml("drawing") {
            emit_rtf_drawing_pict(ce, owner_part, cat, out);
        }
    }
    out.push('}');
    Ok(())
}

pub(super) fn write_rtf_run_flags(props: &RtfRunProps, out: &mut String) {
    let mut has_flag = false;
    if let Some(f) = props.font_idx {
        let _ = write!(out, "\\f{f}");
        has_flag = true;
    }
    if let Some(fs) = props.fs_half_pt {
        let _ = write!(out, "\\fs{fs}");
        has_flag = true;
    }
    if props.bold {
        out.push_str("\\b");
        has_flag = true;
    }
    if props.italic {
        out.push_str("\\i");
        has_flag = true;
    }
    if props.underline {
        out.push_str("\\ul");
        has_flag = true;
    }
    if props.strike {
        out.push_str("\\strike");
        has_flag = true;
    }
    if let Some(va) = props.vert_align {
        out.push_str(match va {
            RtfVertAlign::Superscript => "\\super",
            RtfVertAlign::Subscript => "\\sub",
        });
        has_flag = true;
    }
    if let Some(cf) = props.cf_idx {
        let _ = write!(out, "\\cf{cf}");
        has_flag = true;
    }
    if let Some(hl) = props.highlight_idx {
        let _ = write!(out, "\\highlight{hl}");
        has_flag = true;
    }
    if has_flag {
        out.push(' ');
    }
}

pub(super) fn emit_rtf_footnote_ref(
    id: &str,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let Some(&fn_elem) = cat.footnotes.get(id) else {
        return Ok(());
    };
    let owner_part = cat
        .footnotes_part_id
        .unwrap_or_else(|| cat.pkg.main_part_id());
    // `\plain` stops the reference run's formatting from leaking into the note;
    // each note paragraph then writes its own `\pard` properties and runs.
    out.push_str("{\\super\\chftn}{\\footnote\\pard\\plain{\\super\\chftn}");
    let paras: Vec<&OoxmlElement> = fn_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(std::sync::Arc::as_ref)
        .filter(|e| e.is_wml("p"))
        .collect();
    for (idx, p) in paras.iter().enumerate() {
        if idx > 0 {
            out.push_str("\\par ");
        }
        emit_rtf_paragraph_in(p, false, owner_part, cat, out)?;
    }
    out.push('}');
    Ok(())
}

pub(super) fn emit_rtf_drawing_pict(
    drawing: &OoxmlElement,
    owner_part: &PartId,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) {
    let Some(rid) = find_blip_embed_rid(drawing, 0) else {
        return;
    };
    let Some(rel) = cat
        .pkg
        .relationships()
        .for_owner(Some(owner_part))
        .iter()
        .find(|r| {
            r.id == rid && r.rel_type == REL_TYPE_IMAGE && r.target_mode == TargetMode::Internal
        })
    else {
        return;
    };
    let target = rel
        .resolved_target
        .clone()
        .or_else(|| resolve_internal_target(Some(owner_part), &rel.raw_target).ok());
    let Some(part_id) = target else {
        return;
    };
    let Some(raw) = find_raw_part_bytes(cat.pkg, &part_id) else {
        return;
    };
    let blip_cmd = if raw.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        "\\pngblip"
    } else if raw.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "\\jpegblip"
    } else {
        push_rtf_warning(
            cat.warnings,
            ImportWarningKind::Loss,
            Some(part_id.as_str()),
            "omitted non-PNG/JPEG image during RTF export",
        );
        return;
    };

    let (cx_twips, cy_twips) = find_drawing_extent_twips(drawing, raw);
    let _ = writeln!(
        out,
        "{{\\pict{blip_cmd}\\picwgoal{cx_twips}\\pichgoal{cy_twips}"
    );
    for (idx, b) in raw.iter().enumerate() {
        if idx > 0 && idx % 32 == 0 {
            out.push('\n');
        }
        let _ = write!(out, "{b:02x}");
    }
    out.push('}');
}

pub(super) fn emit_rtf_table(
    tbl: &OoxmlElement,
    depth: usize,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    let grid_widths: Vec<i32> = find_wml_child(tbl, "tblGrid")
        .map(|grid| {
            grid.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|c| c.is_wml("gridCol"))
                .filter_map(|c| c.wml_attr("w").and_then(|s| s.trim().parse::<i32>().ok()))
                .collect()
        })
        .unwrap_or_default();

    for node in &tbl.children {
        cat.cancel.check()?;
        let Some(tr) = node.as_element() else {
            continue;
        };
        if !tr.is_wml("tr") || is_deleted_elem(tr) {
            continue;
        }
        let cells: Vec<&OoxmlElement> = tr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(std::sync::Arc::as_ref)
            .filter(|c| c.is_wml("tc"))
            .collect();
        if cells.is_empty() {
            continue;
        }
        out.push_str("\\trowd\\trgaph108");
        if find_wml_child(tr, "trPr")
            .and_then(|p| find_wml_child(p, "tblHeader"))
            .is_some()
        {
            out.push_str("\\trhdr");
        }
        let mut cum_x = 0i32;
        for (idx, tc) in cells.iter().enumerate() {
            let tc_pr = find_wml_child(tc, "tcPr");
            if let Some(vm) = tc_pr.and_then(|p| find_wml_child(p, "vMerge")) {
                if vm.wml_attr("val") == Some("restart") {
                    out.push_str("\\clvmgf");
                } else {
                    out.push_str("\\clvmrg");
                }
            }
            let w = tc_pr
                .and_then(|p| find_wml_child(p, "tcW"))
                .and_then(|cw| cw.wml_attr("w"))
                .and_then(|s| s.trim().parse::<i32>().ok())
                .filter(|&v| v > 0)
                .or_else(|| grid_widths.get(idx).copied())
                .unwrap_or(2_400);
            cum_x = cum_x.saturating_add(w);
            let _ = write!(out, "\\cellx{cum_x}");
        }
        out.push('\n');

        for tc in cells {
            let paras: Vec<&OoxmlElement> = tc
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .map(std::sync::Arc::as_ref)
                .filter(|c| c.is_wml("p"))
                .collect();
            if paras.is_empty() {
                out.push_str("\\pard\\intbl\\cell\n");
            } else {
                for (pidx, p) in paras.iter().enumerate() {
                    emit_rtf_paragraph(p, true, cat, out)?;
                    let trailing_empty = pidx + 1 == paras.len()
                        && paras.len() > 1
                        && !para_has_rtf_inline_content(p, 0);
                    if pidx + 1 < paras.len() || trailing_empty {
                        out.push_str("\\par ");
                    }
                }
                out.push_str("\\cell\n");
            }
        }
        out.push_str("\\row\n");
    }
    Ok(())
}

/// Returns `true` if `elem` contains any non-deleted inline content that RTF
/// export emits as inline AST nodes (so an empty trailing cell paragraph is
/// distinguished from a `\par` immediately before `\cell`).
pub(super) fn para_has_rtf_inline_content(elem: &OoxmlElement, depth: usize) -> bool {
    if depth > MAX_WALK_DEPTH {
        return false;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_deleted_elem(ce) || ce.is_wml("pPr") || ce.is_wml("rPr") {
            continue;
        }
        if ce.is_wml("t") {
            if ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_text)
                .any(|t| !t.value.is_empty())
            {
                return true;
            }
        } else if ce.is_wml("tab")
            || ce.is_wml("br")
            || ce.is_wml("cr")
            || ce.is_wml("noBreakHyphen")
            || ce.is_wml("softHyphen")
            || ce.is_wml("footnoteReference")
            || ce.is_wml("drawing")
            || para_has_rtf_inline_content(ce, depth + 1)
        {
            return true;
        }
    }
    false
}

pub(super) fn push_rtf_escaped_text(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\t' => out.push_str("\\tab "),
            '\n' => out.push_str("\\line "),
            '\r' => {}
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for &mut unit in c.encode_utf16(&mut buf) {
                    let signed = unit as i16;
                    let _ = write!(out, "\\u{signed}?");
                }
            }
        }
    }
}

pub(super) fn apply_props_to_rtf_run(
    props: &[OoxmlProperty],
    cat: &mut RtfExportCatalog<'_>,
    out: &mut RtfRunProps,
) {
    for prop in props {
        let val = prop.attributes.get("val").map(String::as_str);
        match prop.local_name.as_str() {
            "b" => out.bold = wml_flag_on(val),
            "i" => out.italic = wml_flag_on(val),
            "strike" | "dstrike" => out.strike = wml_flag_on(val),
            "u" => out.underline = val.is_some_and(|v| !matches!(v.trim(), "none" | "0" | "false")),
            "sz" => {
                out.fs_half_pt = val.and_then(|v| v.trim().parse::<u32>().ok());
            }
            "rFonts" => {
                if let Some(f) = prop.attributes.get("ascii") {
                    out.font_idx = Some(cat.register_font(f) as i32);
                }
            }
            "color" => {
                if let Some(v) = val {
                    out.cf_idx = cat.register_color(v);
                }
            }
            "vertAlign" => {
                out.vert_align = match val.map(str::trim) {
                    Some("superscript") => Some(RtfVertAlign::Superscript),
                    Some("subscript") => Some(RtfVertAlign::Subscript),
                    _ => None,
                };
            }
            _ => {}
        }
    }
}

pub(super) fn apply_rpr_elem_to_rtf_run(
    r_pr: &OoxmlElement,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut RtfRunProps,
) {
    for child in &r_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        let val = ce.wml_attr("val");
        match ce.local_name.as_ref() {
            "b" => out.bold = wml_flag_on(val),
            "i" => out.italic = wml_flag_on(val),
            "strike" | "dstrike" => out.strike = wml_flag_on(val),
            "u" => out.underline = val.is_some_and(|v| !matches!(v.trim(), "none" | "0" | "false")),
            "sz" => out.fs_half_pt = val.and_then(|v| v.trim().parse::<u32>().ok()),
            "rFonts" => {
                if let Some(f) = ce.wml_attr("ascii").or_else(|| ce.wml_attr("hAnsi")) {
                    out.font_idx = Some(cat.register_font(f) as i32);
                }
            }
            "color" => {
                if let Some(hex) = resolve_color_from_elem(ce, "val", &cat.theme) {
                    out.cf_idx = cat.register_color(&hex);
                }
            }
            "shd" => {
                if let Some(hex) = resolve_color_from_elem(ce, "fill", &cat.theme) {
                    out.highlight_idx = cat.register_color(&hex);
                }
            }
            "highlight" => {
                if let Some(name) = val
                    && let Some(hex) = highlight_name_to_hex(name)
                {
                    out.highlight_idx = cat.register_color(hex);
                }
            }
            "vertAlign" => {
                out.vert_align = match val.map(str::trim) {
                    Some("superscript") => Some(RtfVertAlign::Superscript),
                    Some("subscript") => Some(RtfVertAlign::Subscript),
                    _ => None,
                };
            }
            _ => {}
        }
    }
}
