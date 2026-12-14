//! OOXML section splitting, page-layout conversion, and master-page header/footer export.

use std::fmt::Write as _;

use rocx_contracts::{LineNumberRestart, LineNumberingSpec, PartId};
use rocx_layout::ThemeCatalog;
use rocx_store::{
    MceScope, OoxmlElement, OoxmlPackage, WarningCollector, XmlNamespace, settings_part_id,
};

use crate::IoError;
use crate::odt::export::story::{StoryCtx, emit_story_block_slice};
use crate::odt::export::styles::{ExportStyleScope, resolve_wml_color_from_elem, warn_loss};
use crate::odt::export::xml::{
    ResolvedRel, child_elements, esc_attr, find_wml_child, parse_wml_i32, parse_wml_u32,
    resolve_rel_by_id, wml_on_off,
};
use crate::odt::units::{format_odf_border, ooxml_num_format_to_odf, twips_to_odf_pt};

#[derive(Debug, Clone, Default)]
pub(super) struct HeaderFooterRefs {
    pub(super) default: Option<PartId>,
    pub(super) first: Option<PartId>,
    pub(super) even: Option<PartId>,
}

#[derive(Debug, Clone)]
pub(super) struct SectionSpecOut {
    pub(super) master_page_name: String,
    pub(super) page_layout_name: String,
    pub(super) width_twips: i32,
    pub(super) height_twips: i32,
    pub(super) landscape: bool,
    pub(super) margin_top: i32,
    pub(super) margin_bottom: i32,
    pub(super) margin_left: i32,
    pub(super) margin_right: i32,
    pub(super) header_dist: i32,
    pub(super) footer_dist: i32,
    pub(super) col_count: u16,
    pub(super) col_space: i32,
    pub(super) col_sep: bool,
    pub(super) bidi: bool,
    pub(super) title_pg: bool,
    pub(super) page_num_fmt: Option<String>,
    pub(super) page_num_start: Option<u32>,
    pub(super) headers: HeaderFooterRefs,
    pub(super) footers: HeaderFooterRefs,
    pub(super) is_continuous: bool,
    pub(super) page_borders: [Option<String>; 4],
    pub(super) page_border_paddings_pt: [Option<u32>; 4],
    pub(super) page_background_odf: Option<String>,
    pub(super) line_numbering: Option<LineNumberingSpec>,
}

impl Default for SectionSpecOut {
    fn default() -> Self {
        Self {
            master_page_name: "Standard".to_owned(),
            page_layout_name: "Mpm1".to_owned(),
            width_twips: 12_240,
            height_twips: 15_840,
            landscape: false,
            margin_top: 1_440,
            margin_bottom: 1_440,
            margin_left: 1_440,
            margin_right: 1_440,
            header_dist: 720,
            footer_dist: 720,
            col_count: 1,
            col_space: 720,
            col_sep: false,
            bidi: false,
            title_pg: false,
            page_num_fmt: None,
            page_num_start: None,
            headers: HeaderFooterRefs::default(),
            footers: HeaderFooterRefs::default(),
            is_continuous: false,
            page_borders: [None, None, None, None],
            page_border_paddings_pt: [None, None, None, None],
            page_background_odf: None,
            line_numbering: None,
        }
    }
}

/// One logical OOXML section and its ordered body element slice.
pub(super) struct BodySection<'a> {
    pub(super) spec: SectionSpecOut,
    pub(super) blocks: Vec<&'a OoxmlElement>,
}

/// Reads `<w:evenAndOddHeaders>` from `word/settings.xml`.
pub(super) fn read_even_and_odd_headers(pkg: &OoxmlPackage) -> bool {
    let Some(settings_id) = settings_part_id(pkg) else {
        return false;
    };
    let Some(part) = pkg.part(&settings_id) else {
        return false;
    };
    find_wml_child(&part.root, "evenAndOddHeaders").is_some_and(wml_on_off)
}

/// Splits `<w:body>` into OOXML sections with inherited header/footer slots resolved.
pub(super) fn split_body_sections<'a>(
    pkg: &OoxmlPackage,
    doc_part: &PartId,
    body_elem: &'a OoxmlElement,
    theme: &ThemeCatalog,
    page_background_odf: Option<&str>,
    warnings: &mut WarningCollector,
) -> Vec<BodySection<'a>> {
    let mut raw_sections: Vec<(Option<&'a OoxmlElement>, Vec<&'a OoxmlElement>)> = Vec::new();
    let mut cur_blocks: Vec<&'a OoxmlElement> = Vec::new();
    let mut final_sect_pr: Option<&'a OoxmlElement> = None;

    for child in child_elements(body_elem) {
        if child.is_wml("sectPr") {
            final_sect_pr = Some(child);
            continue;
        }
        let para_sect_pr = if child.is_wml("p") {
            find_wml_child(child, "pPr").and_then(|p| find_wml_child(p, "sectPr"))
        } else {
            None
        };
        if let Some(sp) = para_sect_pr {
            if !is_bare_sect_break_para(child) || cur_blocks.is_empty() {
                cur_blocks.push(child);
            }
            raw_sections.push((Some(sp), std::mem::take(&mut cur_blocks)));
        } else {
            cur_blocks.push(child);
        }
    }

    if !cur_blocks.is_empty() || raw_sections.is_empty() {
        raw_sections.push((final_sect_pr, cur_blocks));
    }

    let mut out = Vec::with_capacity(raw_sections.len());
    let mut prev_hdrs = HeaderFooterRefs::default();
    let mut prev_ftrs = HeaderFooterRefs::default();

    for (idx, (sect_pr, blocks)) in raw_sections.into_iter().enumerate() {
        let mut spec = SectionSpecOut {
            master_page_name: if idx == 0 {
                "Standard".to_owned()
            } else {
                format!("MP{}", idx + 1)
            },
            page_layout_name: format!("Mpm{}", idx + 1),
            page_background_odf: page_background_odf.map(str::to_owned),
            ..SectionSpecOut::default()
        };
        if let Some(sp) = sect_pr {
            if find_wml_child(sp, "sectPrChange").is_some() {
                warn_loss(
                    warnings,
                    Some(doc_part.as_str()),
                    "section property tracked change history omitted in ODT export",
                );
            }
            parse_sect_pr(sp, pkg, doc_part, theme, &mut spec, &prev_hdrs, &prev_ftrs);
        } else {
            spec.headers = prev_hdrs.clone();
            spec.footers = prev_ftrs.clone();
        }
        prev_hdrs = spec.headers.clone();
        prev_ftrs = spec.footers.clone();

        if idx > 0 && spec.is_continuous {
            warn_loss(
                warnings,
                Some(doc_part.as_str()),
                "continuous section break converted to ODF master page break in ODT export",
            );
        }
        out.push(BodySection { spec, blocks });
    }
    out
}

fn is_bare_sect_break_para(p: &OoxmlElement) -> bool {
    for child in child_elements(p) {
        if !child.is_wml("pPr") {
            return false;
        }
        for p_child in child_elements(child) {
            if !matches!(p_child.local_name.as_ref(), "sectPr" | "rPr" | "pPrChange") {
                return false;
            }
        }
    }
    true
}

fn parse_sect_pr(
    sp: &OoxmlElement,
    pkg: &OoxmlPackage,
    doc_part: &PartId,
    theme: &ThemeCatalog,
    spec: &mut SectionSpecOut,
    prev_hdrs: &HeaderFooterRefs,
    prev_ftrs: &HeaderFooterRefs,
) {
    if let Some(ty) = find_wml_child(sp, "type").and_then(|e| e.wml_attr("val")) {
        spec.is_continuous = ty == "continuous";
    }
    if let Some(pg_sz) = find_wml_child(sp, "pgSz") {
        if let Some(w) = parse_wml_i32(pg_sz, "w").filter(|&v| v > 0) {
            spec.width_twips = w;
        }
        if let Some(h) = parse_wml_i32(pg_sz, "h").filter(|&v| v > 0) {
            spec.height_twips = h;
        }
        spec.landscape =
            pg_sz.wml_attr("orient") == Some("landscape") || spec.width_twips > spec.height_twips;
    }
    if let Some(pg_mar) = find_wml_child(sp, "pgMar") {
        spec.margin_top = parse_wml_i32(pg_mar, "top").unwrap_or(spec.margin_top);
        spec.margin_bottom = parse_wml_i32(pg_mar, "bottom").unwrap_or(spec.margin_bottom);
        spec.margin_left = parse_wml_i32(pg_mar, "left").unwrap_or(spec.margin_left);
        spec.margin_right = parse_wml_i32(pg_mar, "right").unwrap_or(spec.margin_right);
        spec.header_dist = parse_wml_i32(pg_mar, "header").unwrap_or(spec.header_dist);
        spec.footer_dist = parse_wml_i32(pg_mar, "footer").unwrap_or(spec.footer_dist);
    }
    if let Some(pg_bdr) = find_wml_child(sp, "pgBorders") {
        parse_pg_borders_elem(pg_bdr, theme, spec);
    }
    if let Some(ln) = find_wml_child(sp, "lnNumType") {
        spec.line_numbering = Some(parse_ln_num_type_elem(ln));
    }
    if let Some(cols) = find_wml_child(sp, "cols") {
        spec.col_count = parse_wml_u32(cols, "num").unwrap_or(1).clamp(1, 32) as u16;
        spec.col_space = parse_wml_i32(cols, "space").unwrap_or(720).max(0);
        spec.col_sep = cols
            .wml_attr("sep")
            .is_some_and(crate::odt::export::xml::str_on_off);
    }
    spec.bidi = find_wml_child(sp, "bidi").is_some_and(wml_on_off);
    spec.title_pg = find_wml_child(sp, "titlePg").is_some_and(wml_on_off);

    if let Some(pnum) = find_wml_child(sp, "pgNumType") {
        spec.page_num_fmt = pnum.wml_attr("fmt").map(str::to_owned);
        spec.page_num_start = parse_wml_u32(pnum, "start");
    }

    spec.headers = resolve_hf_refs(sp, "headerReference", pkg, doc_part, prev_hdrs);
    spec.footers = resolve_hf_refs(sp, "footerReference", pkg, doc_part, prev_ftrs);
}

fn parse_pg_borders_elem(pg_bdr: &OoxmlElement, theme: &ThemeCatalog, spec: &mut SectionSpecOut) {
    for edge_el in child_elements(pg_bdr) {
        if edge_el.namespace != XmlNamespace::Wml {
            continue;
        }
        let idx = match edge_el.local_name.as_ref() {
            "top" => 0,
            "left" | "start" => 1,
            "bottom" => 2,
            "right" | "end" => 3,
            _ => continue,
        };
        let Some(val) = edge_el.wml_attr("val") else {
            continue;
        };
        let sz = parse_wml_u32(edge_el, "sz");
        let col = resolve_wml_color_from_elem(edge_el, "color", theme);
        spec.page_borders[idx] = Some(format_odf_border(val, sz, col.as_deref()));
        if let Some(sp) = parse_wml_u32(edge_el, "space") {
            spec.page_border_paddings_pt[idx] = Some(sp.min(31));
        }
    }
}

fn parse_ln_num_type_elem(ln: &OoxmlElement) -> LineNumberingSpec {
    let count_by = parse_wml_i32(ln, "countBy").map_or(LineNumberingSpec::MIN_COUNT_BY, |v| {
        v.clamp(
            i32::from(LineNumberingSpec::MIN_COUNT_BY),
            i32::from(LineNumberingSpec::MAX_COUNT_BY),
        ) as u16
    });
    let start = parse_wml_i32(ln, "start").map_or(LineNumberingSpec::MIN_START, |v| {
        v.clamp(
            LineNumberingSpec::MIN_START as i32,
            LineNumberingSpec::MAX_START as i32,
        ) as u32
    });
    let distance_twips =
        parse_wml_i32(ln, "distance").map(|v| v.clamp(0, LineNumberingSpec::MAX_DISTANCE_TWIPS));
    let restart = ln
        .wml_attr("restart")
        .and_then(LineNumberRestart::from_wml_str)
        .unwrap_or_default();
    LineNumberingSpec {
        count_by,
        start,
        distance_twips,
        restart,
    }
}

/// Builds `<text:linenumbering-configuration .../>` for `styles.xml` from section specs.
pub(super) fn build_line_numbering_cfg_xml(sections: &[BodySection<'_>]) -> Option<String> {
    let ln = sections.iter().find_map(|s| s.spec.line_numbering)?;
    let offset_attr = ln
        .distance_twips
        .map(|d| format!(r#" text:offset="{}""#, twips_to_odf_pt(d)))
        .unwrap_or_default();
    let restart_on_page = matches!(ln.restart, LineNumberRestart::NewPage);
    Some(format!(
        r#"<text:linenumbering-configuration text:number-lines="true" style:num-format="1" text:increment="{}"{offset_attr} text:count-empty-lines="false" text:restart-on-page="{restart_on_page}"/>"#,
        ln.count_by
    ))
}

fn resolve_hf_refs(
    sp: &OoxmlElement,
    tag_local: &str,
    pkg: &OoxmlPackage,
    doc_part: &PartId,
    prev: &HeaderFooterRefs,
) -> HeaderFooterRefs {
    let mut refs = prev.clone();
    for child in child_elements(sp).filter(|e| e.is_wml(tag_local)) {
        let slot = child.wml_attr("type").unwrap_or("default");
        let Some(rid) = child.attr(&XmlNamespace::Rels, "id") else {
            continue;
        };
        let Some(ResolvedRel::Internal(part_id)) = resolve_rel_by_id(pkg, doc_part, rid) else {
            continue;
        };
        match slot {
            "first" => refs.first = Some(part_id),
            "even" => refs.even = Some(part_id),
            _ => refs.default = Some(part_id),
        }
    }
    refs
}

/// Registers page layouts in `styles_auto` and returns `<office:master-styles>` XML.
pub(super) fn export_master_styles_xml(
    sections: &[BodySection<'_>],
    even_and_odd_headers: bool,
    ctx: &mut StoryCtx<'_>,
) -> Result<String, IoError> {
    let mut master_styles_xml = String::from("<office:master-styles>");

    for sec in sections {
        let s = &sec.spec;
        let has_any_hdr = s.headers.default.is_some()
            || (s.title_pg && s.headers.first.is_some())
            || (even_and_odd_headers && s.headers.even.is_some());
        let has_any_ftr = s.footers.default.is_some()
            || (s.title_pg && s.footers.first.is_some())
            || (even_and_odd_headers && s.footers.even.is_some());

        let pl_inner = build_page_layout_inner(s, has_any_hdr, has_any_ftr, ctx.warnings)?;
        ctx.styles
            .styles_auto
            .page_layouts
            .push((s.page_layout_name.clone(), pl_inner));

        let esc_mp = esc_attr(&s.master_page_name, ctx.warnings)?;
        let esc_pl = esc_attr(&s.page_layout_name, ctx.warnings)?;
        let _ = write!(
            master_styles_xml,
            r#"<style:master-page style:name="{esc_mp}" style:page-layout-name="{esc_pl}">"#
        );

        emit_hf_slot(
            "style:header",
            s.headers.default.as_ref(),
            &mut master_styles_xml,
            ctx,
        )?;
        if even_and_odd_headers {
            emit_hf_slot(
                "style:header-left",
                s.headers.even.as_ref(),
                &mut master_styles_xml,
                ctx,
            )?;
        }
        if s.title_pg {
            emit_hf_slot(
                "style:header-first",
                s.headers.first.as_ref(),
                &mut master_styles_xml,
                ctx,
            )?;
        }

        emit_hf_slot(
            "style:footer",
            s.footers.default.as_ref(),
            &mut master_styles_xml,
            ctx,
        )?;
        if even_and_odd_headers {
            emit_hf_slot(
                "style:footer-left",
                s.footers.even.as_ref(),
                &mut master_styles_xml,
                ctx,
            )?;
        }
        if s.title_pg {
            emit_hf_slot(
                "style:footer-first",
                s.footers.first.as_ref(),
                &mut master_styles_xml,
                ctx,
            )?;
        }

        master_styles_xml.push_str("</style:master-page>");
    }

    master_styles_xml.push_str("</office:master-styles>");
    Ok(master_styles_xml)
}

fn emit_hf_slot(
    tag_name: &str,
    part_opt: Option<&PartId>,
    out: &mut String,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let Some(part_id) = part_opt else {
        return Ok(());
    };
    let Some(part) = ctx.pkg.part(part_id) else {
        return Ok(());
    };
    let blocks: Vec<&OoxmlElement> = child_elements(&part.root).collect();
    let prev_owner = std::mem::replace(&mut ctx.owner_part, part_id.clone());
    let prev_mce = std::mem::replace(&mut ctx.mce_scope, MceScope::from_part(part));
    let mut inner = String::new();
    let res = if blocks.is_empty() {
        inner.push_str("<text:p/>");
        Ok(())
    } else {
        emit_story_block_slice(
            &blocks,
            &mut inner,
            ExportStyleScope::MasterHeaderFooter,
            ctx,
        )
    };
    ctx.mce_scope = prev_mce;
    ctx.owner_part = prev_owner;
    res?;

    let _ = write!(out, "<{tag_name}>{inner}</{tag_name}>");
    Ok(())
}

fn build_page_layout_inner(
    s: &SectionSpecOut,
    has_hdr: bool,
    has_ftr: bool,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    let mut out = String::from("<style:page-layout-properties");
    let orient = if s.landscape { "landscape" } else { "portrait" };
    let _ = write!(
        out,
        r#" fo:page-width="{}" fo:page-height="{}" style:print-orientation="{orient}" fo:margin-top="{}" fo:margin-bottom="{}" fo:margin-left="{}" fo:margin-right="{}""#,
        twips_to_odf_pt(s.width_twips),
        twips_to_odf_pt(s.height_twips),
        twips_to_odf_pt(s.margin_top),
        twips_to_odf_pt(s.margin_bottom),
        twips_to_odf_pt(s.margin_left),
        twips_to_odf_pt(s.margin_right),
    );
    if let Some(fmt) = s
        .page_num_fmt
        .as_deref()
        .and_then(ooxml_num_format_to_odf)
        .filter(|v| !v.is_empty())
    {
        let esc_fmt = esc_attr(fmt, warnings)?;
        let _ = write!(out, r#" style:num-format="{esc_fmt}""#);
    }
    if s.bidi {
        out.push_str(r#" style:writing-mode="rl-tb""#);
    }
    if let Some(bg) = s.page_background_odf.as_deref() {
        let esc_bg = esc_attr(bg, warnings)?;
        let _ = write!(out, r#" fo:background-color="{esc_bg}""#);
    }
    const EDGE_NAMES: [&str; 4] = ["top", "left", "bottom", "right"];
    for (idx, edge) in EDGE_NAMES.iter().enumerate() {
        if let Some(bdr) = &s.page_borders[idx] {
            let esc = esc_attr(bdr, warnings)?;
            let _ = write!(out, r#" fo:border-{edge}="{esc}""#);
        }
        if let Some(pad) = s.page_border_paddings_pt[idx] {
            let _ = write!(out, r#" fo:padding-{edge}="{pad}pt""#);
        }
    }
    if s.col_count > 1 {
        let _ = write!(
            out,
            r#"><style:columns fo:column-count="{}" fo:column-gap="{}""#,
            s.col_count,
            twips_to_odf_pt(s.col_space)
        );
        if s.col_sep {
            out.push_str(
                r##"><style:column-sep style:width="0.75pt" style:color="#000000"/></style:columns>"##,
            );
        } else {
            out.push_str("/>");
        }
        out.push_str("</style:page-layout-properties>");
    } else {
        out.push_str("/>");
    }

    if has_hdr || s.header_dist != 720 {
        let hdr_h = (s.margin_top - s.header_dist).max(0);
        if hdr_h == 0 && !has_hdr {
            out.push_str("<style:header-style/>");
        } else {
            let _ = write!(
                out,
                r#"<style:header-style><style:header-footer-properties fo:min-height="{}" style:dynamic-spacing="true"/></style:header-style>"#,
                twips_to_odf_pt(hdr_h)
            );
        }
    }
    if has_ftr || s.footer_dist != 720 {
        let ftr_h = (s.margin_bottom - s.footer_dist).max(0);
        if ftr_h == 0 && !has_ftr {
            out.push_str("<style:footer-style/>");
        } else {
            let _ = write!(
                out,
                r#"<style:footer-style><style:header-footer-properties fo:min-height="{}" style:dynamic-spacing="true"/></style:footer-style>"#,
                twips_to_odf_pt(ftr_h)
            );
        }
    }
    Ok(out)
}
