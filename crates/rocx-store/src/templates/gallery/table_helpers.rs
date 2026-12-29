//! Shared OOXML page geometry, section, callout, and table builders for starter templates.

use std::fmt::Write as _;

use crate::namespaces::{RELS_NS, WML_NS};
use crate::templates::default_normal::paper_format_by_id;

use super::ooxml_builder::{
    ParaOptions, RunStyle, ScriptFontProfile, build_multiline_run, build_para, build_run,
};

/// Resolved page dimensions and margins in twips for a template.
#[derive(Debug, Clone, Copy)]
pub struct PageGeom {
    pub paper_format_id: &'static str,
    pub width_twips: u32,
    pub height_twips: u32,
    pub landscape: bool,
    pub margin_top: u32,
    pub margin_right: u32,
    pub margin_bottom: u32,
    pub margin_left: u32,
}

impl PageGeom {
    /// Constructs a portrait or landscape page geometry from a canonical `PAPER_FORMATS` ID.
    #[must_use]
    pub fn from_format(
        paper_format_id: &'static str,
        landscape: bool,
        margin_v: u32,
        margin_h: u32,
    ) -> Self {
        let spec = paper_format_by_id(paper_format_id).expect("known paper format id");
        let (width_twips, height_twips) = if landscape {
            (spec.height_twips, spec.width_twips)
        } else {
            (spec.width_twips, spec.height_twips)
        };
        Self {
            paper_format_id,
            width_twips,
            height_twips,
            landscape,
            margin_top: margin_v,
            margin_right: margin_h,
            margin_bottom: margin_v,
            margin_left: margin_h,
        }
    }

    /// Printable body width in twips (`width - left - right`).
    #[must_use]
    pub const fn content_width(&self) -> u32 {
        self.width_twips
            .saturating_sub(self.margin_left)
            .saturating_sub(self.margin_right)
    }
}

/// Resolves standard portrait (`letter` for `en`, `a4` otherwise), compact (`statement`/`a5`),
/// handbook (`executive`/`b5`), or landscape (`letter`/`a4` landscape) geometry.
#[must_use]
pub fn geom_for_kind(lang_folder: &str, kind: GeomKind) -> PageGeom {
    let is_us = lang_folder == "en";
    match kind {
        GeomKind::Standard => {
            PageGeom::from_format(if is_us { "letter" } else { "a4" }, false, 1080, 1080)
        }
        GeomKind::NarrowBusiness => {
            PageGeom::from_format(if is_us { "letter" } else { "a4" }, false, 936, 936)
        }
        GeomKind::Academic => {
            PageGeom::from_format(if is_us { "letter" } else { "a4" }, false, 1440, 1440)
        }
        GeomKind::Compact => {
            PageGeom::from_format(if is_us { "statement" } else { "a5" }, false, 720, 720)
        }
        GeomKind::Handbook => {
            PageGeom::from_format(if is_us { "executive" } else { "b5" }, false, 960, 960)
        }
        GeomKind::Landscape => {
            PageGeom::from_format(if is_us { "letter" } else { "a4" }, true, 1080, 1080)
        }
    }
}

/// Page geometry presets used across the 10 template archetypes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeomKind {
    Standard,
    NarrowBusiness,
    Academic,
    Compact,
    Handbook,
    Landscape,
}

/// Section properties options for `<w:sectPr>`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SectOptions<'a> {
    pub has_header: bool,
    pub has_footer: bool,
    pub continuous: bool,
    pub title_pg: bool,
    pub cols_two_sep: bool,
    pub v_align_center: bool,
    pub page_border_color: Option<&'a str>,
    pub bidi: bool,
}

/// Builds a schema-ordered `<w:sectPr>` element.
#[must_use]
pub fn build_sect_pr(geom: PageGeom, opts: SectOptions<'_>) -> String {
    let mut s = String::from("<w:sectPr>");
    if opts.has_header {
        s.push_str(r#"<w:headerReference w:type="default" r:id="rId5"/>"#);
    }
    if opts.has_footer {
        s.push_str(r#"<w:footerReference w:type="default" r:id="rId6"/>"#);
    }
    if opts.continuous {
        s.push_str(r#"<w:type w:val="continuous"/>"#);
    }
    let orient = if geom.landscape {
        r#" w:orient="landscape""#
    } else {
        ""
    };
    let _ = write!(
        s,
        r#"<w:pgSz w:w="{}" w:h="{}"{orient}/><w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="540" w:footer="540" w:gutter="0"/>"#,
        geom.width_twips,
        geom.height_twips,
        geom.margin_top,
        geom.margin_right,
        geom.margin_bottom,
        geom.margin_left
    );
    if let Some(bc) = opts.page_border_color {
        let _ = write!(
            s,
            r#"<w:pgBorders w:offsetFrom="page"><w:top w:val="double" w:sz="18" w:space="24" w:color="{bc}"/><w:left w:val="double" w:sz="18" w:space="24" w:color="{bc}"/><w:bottom w:val="double" w:sz="18" w:space="24" w:color="{bc}"/><w:right w:val="double" w:sz="18" w:space="24" w:color="{bc}"/></w:pgBorders>"#
        );
    }
    if opts.cols_two_sep {
        s.push_str(r#"<w:cols w:num="2" w:space="420" w:sep="1"/>"#);
    }
    if opts.v_align_center {
        s.push_str(r#"<w:vAlign w:val="center"/>"#);
    }
    if opts.title_pg {
        s.push_str("<w:titlePg/>");
    }
    if opts.bidi {
        s.push_str("<w:bidi/>");
    }
    s.push_str("</w:sectPr>");
    s
}

/// Wraps body XML + final `<w:sectPr>` into `<w:document>`.
#[must_use]
pub fn wrap_document_xml(body_xml: &str, final_sect_pr: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
  <w:body>
    {body_xml}
    {final_sect_pr}
  </w:body>
</w:document>"#
    )
}

/// Table border mode.
#[derive(Debug, Clone, Copy)]
pub enum TableBordersKind<'a> {
    None,
    AllGrid(&'a str),
    HorizontalOnly(&'a str),
    ThreeLineAcademic(&'a str),
}

/// Cell padding in twips.
#[derive(Debug, Clone, Copy)]
pub struct CellMargins {
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
    pub left: u32,
}

impl Default for CellMargins {
    fn default() -> Self {
        Self {
            top: 90,
            right: 130,
            bottom: 90,
            left: 130,
        }
    }
}

/// Builds `<w:tblPr>` + `<w:tblGrid>` opening wrapper and returns the complete `<w:tbl>`.
#[must_use]
pub fn build_table(
    col_widths: &[u32],
    borders: TableBordersKind<'_>,
    margins: CellMargins,
    rows_xml: &str,
    script: &ScriptFontProfile,
) -> String {
    let total_w: u32 = col_widths.iter().sum();
    let mut tbl_pr = String::from("<w:tblPr>");
    if script.is_rtl {
        tbl_pr.push_str("<w:bidiVisual/>");
    }
    let _ = write!(tbl_pr, r#"<w:tblW w:w="{total_w}" w:type="dxa"/>"#);
    match borders {
        TableBordersKind::None => {
            tbl_pr.push_str(
                r#"<w:tblBorders><w:top w:val="none" w:sz="0" w:space="0" w:color="auto"/><w:left w:val="none" w:sz="0" w:space="0" w:color="auto"/><w:bottom w:val="none" w:sz="0" w:space="0" w:color="auto"/><w:right w:val="none" w:sz="0" w:space="0" w:color="auto"/><w:insideH w:val="none" w:sz="0" w:space="0" w:color="auto"/><w:insideV w:val="none" w:sz="0" w:space="0" w:color="auto"/></w:tblBorders>"#,
            );
        }
        TableBordersKind::AllGrid(c) => {
            let _ = write!(
                tbl_pr,
                r#"<w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="{c}"/><w:left w:val="single" w:sz="4" w:space="0" w:color="{c}"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="{c}"/><w:right w:val="single" w:sz="4" w:space="0" w:color="{c}"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="{c}"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="{c}"/></w:tblBorders>"#
            );
        }
        TableBordersKind::HorizontalOnly(c) => {
            let _ = write!(
                tbl_pr,
                r#"<w:tblBorders><w:top w:val="none" w:sz="0" w:space="0" w:color="auto"/><w:left w:val="none" w:sz="0" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="6" w:space="0" w:color="{c}"/><w:right w:val="none" w:sz="0" w:space="0" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="{c}"/><w:insideV w:val="none" w:sz="0" w:space="0" w:color="auto"/></w:tblBorders>"#
            );
        }
        TableBordersKind::ThreeLineAcademic(c) => {
            let _ = write!(
                tbl_pr,
                r#"<w:tblBorders><w:top w:val="single" w:sz="12" w:space="0" w:color="{c}"/><w:left w:val="none" w:sz="0" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="12" w:space="0" w:color="{c}"/><w:right w:val="none" w:sz="0" w:space="0" w:color="auto"/><w:insideH w:val="none" w:sz="0" w:space="0" w:color="auto"/><w:insideV w:val="none" w:sz="0" w:space="0" w:color="auto"/></w:tblBorders>"#
            );
        }
    }
    let _ = write!(
        tbl_pr,
        r#"<w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="{}" w:type="dxa"/><w:left w:w="{}" w:type="dxa"/><w:bottom w:w="{}" w:type="dxa"/><w:right w:w="{}" w:type="dxa"/></w:tblCellMar>"#,
        margins.top, margins.left, margins.bottom, margins.right
    );
    tbl_pr.push_str("</w:tblPr>");

    let mut grid = String::from("<w:tblGrid>");
    for w in col_widths {
        let _ = write!(grid, r#"<w:gridCol w:w="{w}"/>"#);
    }
    grid.push_str("</w:tblGrid>");

    format!("<w:tbl>{tbl_pr}{grid}{rows_xml}</w:tbl>")
}

/// Cell formatting options.
#[derive(Debug, Clone, Default)]
pub struct CellOptions<'a> {
    pub width: u32,
    pub fill: Option<&'a str>,
    pub border_top: Option<(&'a str, u32)>,
    pub border_bottom: Option<(&'a str, u32)>,
    pub border_left: Option<(&'a str, u32)>,
    pub border_right: Option<(&'a str, u32)>,
    pub v_align: Option<&'a str>,
    pub margins: Option<CellMargins>,
}

/// Builds a `<w:tc>` cell with schema-ordered `<w:tcPr>`.
#[must_use]
pub fn build_cell(opts: &CellOptions<'_>, content_xml: &str) -> String {
    let mut tc_pr = format!(r#"<w:tcW w:w="{}" w:type="dxa"/>"#, opts.width);
    if opts.border_top.is_some()
        || opts.border_left.is_some()
        || opts.border_bottom.is_some()
        || opts.border_right.is_some()
    {
        tc_pr.push_str("<w:tcBorders>");
        if let Some((c, sz)) = opts.border_top {
            let _ = write!(
                tc_pr,
                r#"<w:top w:val="single" w:sz="{sz}" w:space="0" w:color="{c}"/>"#
            );
        }
        if let Some((c, sz)) = opts.border_left {
            let _ = write!(
                tc_pr,
                r#"<w:left w:val="single" w:sz="{sz}" w:space="0" w:color="{c}"/>"#
            );
        }
        if let Some((c, sz)) = opts.border_bottom {
            let _ = write!(
                tc_pr,
                r#"<w:bottom w:val="single" w:sz="{sz}" w:space="0" w:color="{c}"/>"#
            );
        }
        if let Some((c, sz)) = opts.border_right {
            let _ = write!(
                tc_pr,
                r#"<w:right w:val="single" w:sz="{sz}" w:space="0" w:color="{c}"/>"#
            );
        }
        tc_pr.push_str("</w:tcBorders>");
    }
    if let Some(fill) = opts.fill {
        let _ = write!(
            tc_pr,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{fill}"/>"#
        );
    }
    if let Some(m) = opts.margins {
        let _ = write!(
            tc_pr,
            r#"<w:tcMar><w:top w:w="{}" w:type="dxa"/><w:left w:w="{}" w:type="dxa"/><w:bottom w:w="{}" w:type="dxa"/><w:right w:w="{}" w:type="dxa"/></w:tcMar>"#,
            m.top, m.left, m.bottom, m.right
        );
    }
    if let Some(va) = opts.v_align {
        let _ = write!(tc_pr, r#"<w:vAlign w:val="{va}"/>"#);
    }
    format!("<w:tc><w:tcPr>{tc_pr}</w:tcPr>{content_xml}</w:tc>")
}

/// Wraps cell XML in `<w:tr>` with optional `<w:tblHeader/>` and `<w:cantSplit/>`.
#[must_use]
pub fn build_row(cells_xml: &str, is_header: bool) -> String {
    if is_header {
        format!("<w:tr><w:trPr><w:cantSplit/><w:tblHeader/></w:trPr>{cells_xml}</w:tr>")
    } else {
        format!("<w:tr><w:trPr><w:cantSplit/></w:trPr>{cells_xml}</w:tr>")
    }
}

/// Builds a simple single-paragraph cell.
#[must_use]
pub fn text_cell(
    width: u32,
    text: &str,
    run_style: RunStyle<'_>,
    jc: &str,
    fill: Option<&str>,
    border_bottom: Option<(&str, u32)>,
    script: &ScriptFontProfile,
) -> String {
    let run = build_multiline_run(text, run_style, script);
    let para = build_para(
        &ParaOptions {
            space_before: Some(0),
            space_after: Some(0),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &run,
        script,
    );
    build_cell(
        &CellOptions {
            width,
            fill,
            border_bottom,
            v_align: Some("center"),
            ..CellOptions::default()
        },
        &para,
    )
}

/// Builds a full-width colored banner table with a title and subtitle.
#[must_use]
pub fn build_banner_block(
    width: u32,
    (bg_hex, accent_bar_hex): (&str, Option<&str>),
    kicker: Option<&str>,
    title: &str,
    subtitle: &str,
    title_sz_hp: u32,
    script: &ScriptFontProfile,
) -> String {
    let mut paras = String::new();
    let jc = script.start_jc();
    if let Some(k) = kicker {
        let k_run = build_run(
            k,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 17,
                color: accent_bar_hex.unwrap_or("E2E8F0"),
                bold: true,
                italic: false,
                caps: true,
            },
            script,
        );
        paras.push_str(&build_para(
            &ParaOptions {
                space_after: Some(60),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &k_run,
            script,
        ));
    }
    let t_run = build_run(
        title,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: title_sz_hp,
            color: "FFFFFF",
            bold: true,
            italic: false,
            caps: false,
        },
        script,
    );
    paras.push_str(&build_para(
        &ParaOptions {
            space_after: Some(80),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &t_run,
        script,
    ));
    let s_run = build_run(
        subtitle,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 21,
            color: "E2E8F0",
            bold: false,
            italic: false,
            caps: false,
        },
        script,
    );
    paras.push_str(&build_para(
        &ParaOptions {
            space_after: Some(0),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &s_run,
        script,
    ));

    let border_bottom = accent_bar_hex.map(|c| (c, 24));
    let cell = build_cell(
        &CellOptions {
            width,
            fill: Some(bg_hex),
            border_bottom,
            margins: Some(CellMargins {
                top: 220,
                right: 240,
                bottom: 220,
                left: 240,
            }),
            ..CellOptions::default()
        },
        &paras,
    );
    build_table(
        &[width],
        TableBordersKind::None,
        CellMargins {
            top: 0,
            right: 0,
            bottom: 0,
            left: 0,
        },
        &build_row(&cell, false),
        script,
    )
}

/// Builds a shaded callout card with a start-side accent border (mirrored for RTL).
#[must_use]
pub fn build_callout_box(
    width: u32,
    title: &str,
    body: &str,
    accent_hex: &str,
    fill_hex: &str,
    script: &ScriptFontProfile,
) -> String {
    let jc = script.start_jc();
    let t_run = build_run(
        title,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: 21,
            color: accent_hex,
            bold: true,
            italic: false,
            caps: false,
        },
        script,
    );
    let b_run = build_run(
        body,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 20,
            color: "1E293B",
            bold: false,
            italic: false,
            caps: false,
        },
        script,
    );
    let p1 = build_para(
        &ParaOptions {
            space_after: Some(40),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &t_run,
        script,
    );
    let p2 = build_para(
        &ParaOptions {
            space_after: Some(0),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &b_run,
        script,
    );
    let (border_left, border_right) = if script.is_rtl {
        (None, Some((accent_hex, 24)))
    } else {
        (Some((accent_hex, 24)), None)
    };
    let cell = build_cell(
        &CellOptions {
            width,
            fill: Some(fill_hex),
            border_left,
            border_right,
            margins: Some(CellMargins {
                top: 120,
                right: 160,
                bottom: 120,
                left: 160,
            }),
            ..CellOptions::default()
        },
        &format!("{p1}{p2}"),
    );
    build_table(
        &[width],
        TableBordersKind::None,
        CellMargins::default(),
        &build_row(&cell, false),
        script,
    )
}

/// Helper for an empty spacer paragraph.
#[must_use]
pub fn spacer_para(space_after: u32, script: &ScriptFontProfile) -> String {
    build_para(
        &ParaOptions {
            space_before: Some(0),
            space_after: Some(space_after),
            ..ParaOptions::default()
        },
        "",
        script,
    )
}

/// Helper for a section heading paragraph (`Heading1` or `Heading2` style).
#[must_use]
pub fn heading_para(
    text: &str,
    style_id: &str,
    start_border_hex: Option<&str>,
    bottom_border_hex: Option<&str>,
    script: &ScriptFontProfile,
    color_hex: &str,
    size_hp: u32,
) -> String {
    let run = build_run(
        text,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp,
            color: color_hex,
            bold: true,
            italic: false,
            caps: false,
        },
        script,
    );
    let (border_left, border_right) = match (start_border_hex, script.is_rtl) {
        (Some(c), true) => (None, Some((c, 24))),
        (Some(c), false) => (Some((c, 24)), None),
        (None, _) => (None, None),
    };
    build_para(
        &ParaOptions {
            style_id: Some(style_id),
            keep_next: true,
            border_left,
            border_right,
            border_bottom: bottom_border_hex.map(|c| (c, 6)),
            space_before: Some(160),
            space_after: Some(60),
            jc: Some(script.start_jc()),
            ..ParaOptions::default()
        },
        &run,
        script,
    )
}

/// Helper for a body paragraph.
#[must_use]
pub fn body_para(text: &str, color: &str, size_hp: u32, script: &ScriptFontProfile) -> String {
    let run = build_multiline_run(
        text,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp,
            color,
            bold: false,
            italic: false,
            caps: false,
        },
        script,
    );
    build_para(
        &ParaOptions {
            space_after: Some(100),
            jc: Some(script.start_jc()),
            ..ParaOptions::default()
        },
        &run,
        script,
    )
}

/// Helper for a list paragraph (`numId=1` bullet or `numId=2` decimal).
#[must_use]
pub fn list_para(text: &str, num_id: u32, size_hp: u32, script: &ScriptFontProfile) -> String {
    let run = build_run(
        text,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp,
            color: "1E293B",
            bold: false,
            italic: false,
            caps: false,
        },
        script,
    );
    build_para(
        &ParaOptions {
            style_id: Some("ListParagraph"),
            num_id: Some(num_id),
            space_after: Some(60),
            jc: Some(script.start_jc()),
            ..ParaOptions::default()
        },
        &run,
        script,
    )
}
