use super::*;

pub(super) fn measure_vmerge_rowspan(
    following_rows: &[Vec<(Option<HtmlVMerge>, usize)>],
    g_col: usize,
) -> usize {
    following_rows
        .iter()
        .take_while(|row| {
            row.get(g_col)
                .is_some_and(|(nvm, _)| *nvm == Some(HtmlVMerge::Continue))
        })
        .count()
        + 1
}

pub(super) fn compute_html_rowspan_matrix(
    rows: &[(bool, Vec<&OoxmlElement>)],
) -> Vec<Vec<CellExportAction>> {
    let grid: Vec<Vec<(Option<HtmlVMerge>, usize)>> = rows
        .iter()
        .map(|(_, cells)| build_row_grid_slots(cells))
        .collect();

    let mut out = Vec::with_capacity(rows.len());
    for (r_idx, (_, cells)) in rows.iter().enumerate() {
        let mut row_actions = Vec::with_capacity(cells.len());
        let mut g_col = 0usize;
        for _ in cells {
            while g_col < grid[r_idx].len() && grid[r_idx][g_col].1 == 0 {
                g_col += 1;
            }
            let (vm, cs) = grid[r_idx].get(g_col).copied().unwrap_or((None, 1));
            let colspan = cs.max(1);
            let action = match vm {
                Some(HtmlVMerge::Continue) => CellExportAction::SkipContinued,
                Some(HtmlVMerge::Restart) => CellExportAction::Emit {
                    colspan,
                    rowspan: measure_vmerge_rowspan(&grid[r_idx + 1..], g_col),
                },
                None => CellExportAction::Emit {
                    colspan,
                    rowspan: 1,
                },
            };
            row_actions.push(action);
            g_col += colspan;
        }
        out.push(row_actions);
    }
    out
}

pub(super) fn emit_html_tr(
    cells: &[&OoxmlElement],
    actions: &[CellExportAction],
    is_header: bool,
    depth: usize,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    out.push_str("<tr>");
    for (tc, action) in cells.iter().zip(actions.iter()) {
        let CellExportAction::Emit { colspan, rowspan } = *action else {
            continue;
        };
        let tag = if is_header && cell_is_all_bold(tc) {
            "th"
        } else {
            "td"
        };
        let _ = write!(out, "<{tag}");
        if colspan > 1 {
            let _ = write!(out, " colspan=\"{colspan}\"");
        }
        if rowspan > 1 {
            let _ = write!(out, " rowspan=\"{rowspan}\"");
        }
        if let Some(fill) = find_wml_child(tc, "tcPr")
            .and_then(|p| find_wml_child(p, "shd"))
            .and_then(|s| s.wml_attr("fill"))
            .map(str::trim)
            .filter(|f| f.len() == 6 && f.bytes().all(|b| b.is_ascii_hexdigit()))
            && (tag == "td" || !fill.eq_ignore_ascii_case("F2F2F2"))
        {
            let _ = write!(
                out,
                " style=\"background-color:#{}\"",
                fill.to_ascii_uppercase()
            );
        }
        out.push('>');
        let saved_lists = std::mem::take(&mut ctx.list_stack);
        let mut cell_out = String::new();
        emit_html_blocks(&tc.children, depth + 1, ctx, &mut cell_out)?;
        ctx.flush_lists(&mut cell_out);
        ctx.list_stack = saved_lists;
        out.push_str(&cell_out);
        let _ = write!(out, "</{tag}>");
    }
    out.push_str("</tr>\n");
    Ok(())
}

pub(super) fn cell_is_all_bold(tc: &OoxmlElement) -> bool {
    let mut saw_run = false;
    for node in &tc.children {
        let Some(p) = node.as_element() else {
            continue;
        };
        if !p.is_wml("p") {
            continue;
        }
        for child in &p.children {
            let Some(el) = child.as_element() else {
                continue;
            };
            if el.is_wml("r") && find_wml_child(el, "t").is_some() {
                saw_run = true;
                if !run_has_bold_on(el) {
                    return false;
                }
            } else if el.is_wml("hyperlink") {
                for hc in &el.children {
                    if let Some(r) = hc.as_element()
                        && r.is_wml("r")
                        && find_wml_child(r, "t").is_some()
                    {
                        saw_run = true;
                        if !run_has_bold_on(r) {
                            return false;
                        }
                    }
                }
            }
        }
    }
    saw_run
}

pub(super) fn run_has_bold_on(run: &OoxmlElement) -> bool {
    let Some(r_pr) = find_wml_child(run, "rPr") else {
        return false;
    };
    let Some(b) = find_wml_child(r_pr, "b") else {
        return false;
    };
    !matches!(b.wml_attr("val"), Some("0" | "false"))
}

// ---------------------------------------------------------------------------
// Shared OOXML Inspection Helpers
// ---------------------------------------------------------------------------

pub(super) fn collect_list_kinds(pkg: &OoxmlPackage) -> BTreeMap<String, bool> {
    let mut map = BTreeMap::new();
    let Some(part) = find_related_part(pkg, REL_TYPE_NUMBERING, "word/numbering.xml") else {
        return map;
    };
    let mut abs_ordered = BTreeMap::new();
    for child in &part.root.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("abstractNum")
            && let Some(abs_id) = el.wml_attr("abstractNumId")
        {
            let ordered = el
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml("lvl"))
                .and_then(|lvl| find_wml_child(lvl, "numFmt"))
                .and_then(|nf| nf.wml_attr("val"))
                .is_none_or(|v| v.trim() != "bullet");
            abs_ordered.insert(abs_id.to_owned(), ordered);
        }
    }
    for child in &part.root.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("num")
            && let Some(num_id) = el.wml_attr("numId")
            && let Some(abs_id) =
                find_wml_child(el, "abstractNumId").and_then(|a| a.wml_attr("val"))
        {
            map.insert(
                num_id.to_owned(),
                abs_ordered.get(abs_id).copied().unwrap_or(true),
            );
        }
    }
    map
}

pub(super) use crate::shared::{
    find_blip_embed_rid, find_extent_elem, find_raw_part_bytes, find_related_part, find_wml_child,
    highlight_name_to_hex, index_footnotes, is_deleted_elem, is_inserted_wrapper,
    normalize_hex_rgb, resolve_color_from_elem, wml_flag_on,
};

pub(super) fn find_drawing_alt(elem: &OoxmlElement) -> Option<String> {
    if let Some(descr) = find_doc_pr_raw_attr(elem, "descr", 0) {
        let trimmed = descr.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_owned());
    }
    find_doc_pr_attr(elem, "name", 0).filter(|n| !n.starts_with("Picture "))
}

pub(super) fn find_doc_pr_raw_attr(
    elem: &OoxmlElement,
    attr: &str,
    depth: usize,
) -> Option<String> {
    find_doc_pr_attr_inner(elem, attr, depth, false)
}

pub(super) fn find_doc_pr_attr(elem: &OoxmlElement, attr: &str, depth: usize) -> Option<String> {
    find_doc_pr_attr_inner(elem, attr, depth, true)
}

fn find_doc_pr_attr_inner(
    elem: &OoxmlElement,
    attr: &str,
    depth: usize,
    non_empty_only: bool,
) -> Option<String> {
    if depth > 8 {
        return None;
    }
    if elem.namespace == XmlNamespace::Wp && elem.local_name.as_ref() == "docPr" {
        let raw = elem.attr(&XmlNamespace::None, attr)?;
        if non_empty_only {
            let trimmed = raw.trim();
            return (!trimmed.is_empty()).then(|| trimmed.to_owned());
        }
        return Some(raw.to_owned());
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_doc_pr_attr_inner(ce, attr, depth + 1, non_empty_only)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn find_drawing_extent_px(drawing: &OoxmlElement, raw_img: &[u8]) -> (u32, u32) {
    if let Some(ext) = find_extent_elem(drawing, 0)
        && let (Some(cx), Some(cy)) = (
            ext.attr(&XmlNamespace::None, "cx")
                .and_then(|s| s.parse::<i64>().ok()),
            ext.attr(&XmlNamespace::None, "cy")
                .and_then(|s| s.parse::<i64>().ok()),
        )
        && cx > 0
        && cy > 0
    {
        return (
            u32::try_from((cx.saturating_add(EMU_PER_PX_96DPI / 2) / EMU_PER_PX_96DPI).max(1))
                .unwrap_or(1),
            u32::try_from((cy.saturating_add(EMU_PER_PX_96DPI / 2) / EMU_PER_PX_96DPI).max(1))
                .unwrap_or(1),
        );
    }
    if let Ok(decoded) = decode_raster_image(raw_img) {
        return (decoded.width_px.max(1), decoded.height_px.max(1));
    }
    let _ = EMU_PER_TWIP;
    (100, 100)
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
        if let Some(lvl) =
            heading_level_from_name(&def.style_id).or_else(|| heading_level_from_name(&def.name))
        {
            return Some(lvl - 1);
        }
    }
    None
}

pub(super) fn heading_level_from_name(name: &str) -> Option<u8> {
    let lower = name.trim().to_ascii_lowercase();
    let suffix = lower.strip_prefix("heading")?.trim();
    suffix.parse::<u8>().ok().filter(|&n| (1..=9).contains(&n))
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
            .min(MAX_WORD_LIST_LEVEL);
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
                .min(MAX_WORD_LIST_LEVEL);
            return Some((num_id.to_owned(), ilvl));
        }
    }
    None
}

pub(super) fn apply_props_to_run_style(
    props: &[OoxmlProperty],
    ctx: &HtmlExportCtx<'_>,
    out: &mut HtmlRunStyle,
) {
    for prop in props {
        let val = prop.attributes.get("val").map(String::as_str);
        match prop.local_name.as_str() {
            "b" => out.bold = wml_flag_on(val),
            "i" => out.italic = wml_flag_on(val),
            "strike" | "dstrike" => out.strike = wml_flag_on(val),
            "u" => {
                out.underline = val.is_some_and(|v| !matches!(v.trim(), "none" | "0" | "false"));
            }
            "sz" => out.font_size_hp = val.and_then(|v| v.trim().parse::<u32>().ok()),
            "rFonts" => {
                if let Some(f) = prop.attributes.get("ascii")
                    && is_monospace_font(f)
                {
                    out.monospace = true;
                }
            }
            "color" => {
                if let Some(v) = val
                    && let Some(hex) = normalize_hex_rgb(v)
                {
                    out.color_hex = Some(hex);
                }
            }
            "vertAlign" => {
                out.vert_align = match val.map(str::trim) {
                    Some("superscript") => Some(HtmlVertAlign::Superscript),
                    Some("subscript") => Some(HtmlVertAlign::Subscript),
                    _ => None,
                };
            }
            _ => {}
        }
    }
    let _ = ctx;
}

pub(super) fn apply_rpr_elem_to_run_style(
    r_pr: &OoxmlElement,
    ctx: &HtmlExportCtx<'_>,
    out: &mut HtmlRunStyle,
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
            "u" => {
                out.underline = val.is_some_and(|v| !matches!(v.trim(), "none" | "0" | "false"));
            }
            "sz" => out.font_size_hp = val.and_then(|v| v.trim().parse::<u32>().ok()),
            "rFonts" => {
                if let Some(f) = ce.wml_attr("ascii").or_else(|| ce.wml_attr("hAnsi"))
                    && is_monospace_font(f)
                {
                    out.monospace = true;
                }
            }
            "color" => {
                if let Some(hex) = resolve_color_from_elem(ce, "val", &ctx.theme) {
                    out.color_hex = Some(hex);
                }
            }
            "shd" => {
                if let Some(hex) = resolve_color_from_elem(ce, "fill", &ctx.theme) {
                    out.bg_hex = Some(hex);
                }
            }
            "highlight" => {
                if let Some(name) = val
                    && let Some(hex) = highlight_name_to_hex(name)
                {
                    out.bg_hex = Some(hex.to_owned());
                }
            }
            "vertAlign" => {
                out.vert_align = match val.map(str::trim) {
                    Some("superscript") => Some(HtmlVertAlign::Superscript),
                    Some("subscript") => Some(HtmlVertAlign::Subscript),
                    _ => None,
                };
            }
            _ => {}
        }
    }
}

pub(super) fn is_monospace_font(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.contains("consolas") || lower.contains("courier") || lower.contains("mono")
}

pub(super) fn extract_plain_para_text(para: &OoxmlElement) -> String {
    let mut out = String::new();
    collect_wml_text(&para.children, 0, &mut out);
    out
}

pub(super) fn collect_wml_text(nodes: &[OoxmlNode], depth: usize, out: &mut String) {
    if depth > 16 {
        return;
    }
    for n in nodes {
        match n {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(ce)
                if !is_deleted_elem(ce) && !ce.is_wml("pPr") && !ce.is_wml("rPr") =>
            {
                collect_wml_text(&ce.children, depth + 1, out);
            }
            _ => {}
        }
    }
}
