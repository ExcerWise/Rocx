//! Clean-room ECMA-376 OOXML XML builders and deterministic `.dotx` archive assembler.

use std::fmt::Write as _;

use crate::errors::StoreError;
use crate::namespaces::{
    CP_NS, DC_NS, DCMITYPE_NS, DCTERMS_NS, DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
    RELS_NS, WML_NS, XSI_NS,
};
use crate::opc::{
    CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_HEADER, CONTENT_TYPE_NUMBERING,
    CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, CONTENT_TYPE_TEMPLATE_MAIN,
    CONTENT_TYPE_THEME, REL_TYPE_CORE_PROPERTIES, REL_TYPE_FOOTER, REL_TYPE_HEADER,
    REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
    REL_TYPE_THEME, write_zip_deterministic,
};
use crate::xml_util::{escape_xml, escape_xml_attr};

/// DrawingML theme color and font scheme applied to a `.dotx` template.
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub name: &'static str,
    pub dk1: &'static str,
    pub lt1: &'static str,
    pub dk2: &'static str,
    pub lt2: &'static str,
    pub accent1: &'static str,
    pub accent2: &'static str,
    pub accent3: &'static str,
    pub accent4: &'static str,
    pub accent5: &'static str,
    pub accent6: &'static str,
    pub hlink: &'static str,
    pub fol_hlink: &'static str,
    pub major_latin: &'static str,
    pub minor_latin: &'static str,
}

/// Locale-aware script, font fallback, and directional defaults for OOXML generation.
#[derive(Debug, Clone)]
pub struct ScriptFontProfile {
    pub ooxml_lang: String,
    pub is_rtl: bool,
    pub is_east_asia: bool,
    pub is_complex_script: bool,
    pub body_font: &'static str,
    pub heading_font: &'static str,
    pub mono_font: &'static str,
    pub east_asia_body: &'static str,
    pub east_asia_heading: &'static str,
    pub cs_font: &'static str,
}

impl ScriptFontProfile {
    /// Resolves font slots and script flags for `lang_folder`, `ooxml_lang`, and template font pair.
    #[must_use]
    pub fn new(
        lang_folder: &str,
        ooxml_lang: &str,
        heading_font: &'static str,
        body_font: &'static str,
        prefer_serif_cjk: bool,
    ) -> Self {
        let is_rtl = matches!(lang_folder, "ar" | "he");
        let is_east_asia = matches!(lang_folder, "ja" | "ko" | "zh-CN");
        let is_complex_script = is_rtl || lang_folder == "hi";

        let (east_asia_heading, east_asia_body) = match (lang_folder, prefer_serif_cjk) {
            ("ja", true) => ("Yu Mincho", "Yu Mincho"),
            ("ja", false) => ("Yu Gothic", "Yu Gothic"),
            ("ko", true) => ("Batang", "Batang"),
            ("ko", false) => ("Malgun Gothic", "Malgun Gothic"),
            ("zh-CN", true) => ("SimSun", "SimSun"),
            ("zh-CN", false) => ("Microsoft YaHei", "Microsoft YaHei"),
            _ => (heading_font, body_font),
        };

        let cs_font = match lang_folder {
            "ar" => "Segoe UI",
            "he" => "Arial",
            "hi" => "Nirmala UI",
            _ => body_font,
        };

        Self {
            ooxml_lang: ooxml_lang.to_owned(),
            is_rtl,
            is_east_asia,
            is_complex_script,
            body_font,
            heading_font,
            mono_font: "Courier New",
            east_asia_body,
            east_asia_heading,
            cs_font,
        }
    }

    /// Returns physical start-alignment (`"right"` for RTL, `"left"` for LTR).
    #[must_use]
    pub const fn start_jc(&self) -> &'static str {
        if self.is_rtl { "right" } else { "left" }
    }

    /// Returns physical end-alignment (`"left"` for RTL, `"right"` for LTR).
    #[must_use]
    pub const fn end_jc(&self) -> &'static str {
        if self.is_rtl { "left" } else { "right" }
    }

    /// Formats `w:lang` attributes including `eastAsia` and `bidi` when needed.
    #[must_use]
    pub fn w_lang_attrs(&self) -> String {
        let esc = escape_xml_attr(&self.ooxml_lang).unwrap_or(std::borrow::Cow::Borrowed("en-US"));
        let mut out = format!(r#"w:val="{esc}""#);
        if self.is_east_asia {
            let _ = write!(out, r#" w:eastAsia="{esc}""#);
        }
        if self.is_complex_script {
            let _ = write!(out, r#" w:bidi="{esc}""#);
        }
        out
    }

    /// Formats `w:rFonts` using `latin` for ASCII/hAnsi and locale-appropriate `eastAsia`/`cs`.
    #[must_use]
    pub fn r_fonts_xml(&self, latin: &str, is_heading: bool) -> String {
        let ea = if self.is_east_asia {
            if is_heading {
                self.east_asia_heading
            } else {
                self.east_asia_body
            }
        } else {
            latin
        };
        let cs = if self.is_complex_script {
            self.cs_font
        } else {
            latin
        };
        format!(r#"<w:rFonts w:ascii="{latin}" w:eastAsia="{ea}" w:hAnsi="{latin}" w:cs="{cs}"/>"#)
    }
}

/// Optional extra OOXML parts included in a `.dotx` archive.
#[derive(Debug, Clone, Default)]
pub struct DotxPackageParts<'a> {
    pub title: &'a str,
    pub category: &'a str,
    pub description: &'a str,
    pub ooxml_lang: &'a str,
    pub document_xml: String,
    pub styles_xml: String,
    pub settings_xml: String,
    pub theme_xml: String,
    pub numbering_xml: Option<String>,
    pub header_xml: Option<String>,
    pub footer_xml: Option<String>,
}

/// Escapes XML text content safely.
#[must_use]
pub fn xml_text(raw: &str) -> String {
    escape_xml(raw)
        .map(std::borrow::Cow::into_owned)
        .unwrap_or_default()
}

/// Escapes XML attribute values safely.
#[must_use]
pub fn xml_attr(raw: &str) -> String {
    escape_xml_attr(raw)
        .map(std::borrow::Cow::into_owned)
        .unwrap_or_default()
}

/// Emits `<w:t>` with `xml:space="preserve"` when leading or trailing whitespace is present.
#[must_use]
pub fn w_text(raw: &str) -> String {
    let escaped = xml_text(raw);
    if raw.starts_with(char::is_whitespace) || raw.ends_with(char::is_whitespace) {
        format!(r#"<w:t xml:space="preserve">{escaped}</w:t>"#)
    } else {
        format!(r#"<w:t>{escaped}</w:t>"#)
    }
}

/// Specification for a single text run inside a paragraph.
#[derive(Debug, Clone, Copy)]
pub struct RunStyle<'a> {
    pub font: &'a str,
    pub is_heading: bool,
    pub size_hp: u32,
    pub color: &'a str,
    pub bold: bool,
    pub italic: bool,
    pub caps: bool,
}

/// Builds a `<w:r>` element with schema-ordered `<w:rPr>` (`rFonts`, `b`, `bCs`, `i`, `iCs`, `caps`, `color`, `sz`, `szCs`, `rtl`).
#[must_use]
pub fn build_run(text: &str, style: RunStyle<'_>, script: &ScriptFontProfile) -> String {
    let mut rpr = String::from("<w:rPr>");
    rpr.push_str(&script.r_fonts_xml(style.font, style.is_heading));
    if style.bold {
        rpr.push_str("<w:b/><w:bCs/>");
    }
    if style.italic {
        rpr.push_str("<w:i/><w:iCs/>");
    }
    if style.caps {
        rpr.push_str("<w:caps/>");
    }
    let _ = write!(
        rpr,
        r#"<w:color w:val="{}"/><w:sz w:val="{}"/><w:szCs w:val="{}"/>"#,
        style.color, style.size_hp, style.size_hp
    );
    if script.is_rtl {
        rpr.push_str("<w:rtl/>");
    }
    rpr.push_str("</w:rPr>");
    format!("<w:r>{rpr}{}</w:r>", w_text(text))
}

/// Builds a `<w:r>` supporting newline breaks (`\n` -> `<w:br/>`) inside a single paragraph.
#[must_use]
pub fn build_multiline_run(text: &str, style: RunStyle<'_>, script: &ScriptFontProfile) -> String {
    let mut lines = text.split('\n');
    let Some(first) = lines.next() else {
        return String::new();
    };
    let mut out = build_run(first, style, script);
    for line in lines {
        out.push_str("<w:r><w:br/></w:r>");
        out.push_str(&build_run(line, style, script));
    }
    out
}

/// Paragraph spacing, border, shading, and alignment options.
#[derive(Debug, Clone, Default)]
pub struct ParaOptions<'a> {
    pub style_id: Option<&'a str>,
    pub keep_next: bool,
    pub num_id: Option<u32>,
    pub border_left: Option<(&'a str, u32)>,
    pub border_right: Option<(&'a str, u32)>,
    pub border_bottom: Option<(&'a str, u32)>,
    pub shading_fill: Option<&'a str>,
    pub space_before: Option<u32>,
    pub space_after: Option<u32>,
    pub line: Option<u32>,
    pub indent_left: Option<u32>,
    pub indent_right: Option<u32>,
    pub hanging: Option<u32>,
    pub jc: Option<&'a str>,
}

/// Builds a `<w:p>` element with schema-ordered `<w:pPr>` (`CT_PPr`).
#[must_use]
pub fn build_para(opts: &ParaOptions<'_>, runs_xml: &str, script: &ScriptFontProfile) -> String {
    let mut ppr = String::new();
    if let Some(st) = opts.style_id {
        let _ = write!(ppr, r#"<w:pStyle w:val="{st}"/>"#);
    }
    if opts.keep_next {
        ppr.push_str("<w:keepNext/>");
    }
    if let Some(num_id) = opts.num_id {
        let _ = write!(
            ppr,
            r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="{num_id}"/></w:numPr>"#
        );
    }
    if opts.border_left.is_some() || opts.border_bottom.is_some() || opts.border_right.is_some() {
        ppr.push_str("<w:pBdr>");
        if let Some((color, sz)) = opts.border_left {
            let _ = write!(
                ppr,
                r#"<w:left w:val="single" w:sz="{sz}" w:space="8" w:color="{color}"/>"#
            );
        }
        if let Some((color, sz)) = opts.border_bottom {
            let _ = write!(
                ppr,
                r#"<w:bottom w:val="single" w:sz="{sz}" w:space="4" w:color="{color}"/>"#
            );
        }
        if let Some((color, sz)) = opts.border_right {
            let _ = write!(
                ppr,
                r#"<w:right w:val="single" w:sz="{sz}" w:space="8" w:color="{color}"/>"#
            );
        }
        ppr.push_str("</w:pBdr>");
    }
    if let Some(fill) = opts.shading_fill {
        let _ = write!(
            ppr,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{fill}"/>"#
        );
    }
    if script.is_rtl {
        ppr.push_str("<w:bidi/>");
    }
    if opts.space_before.is_some() || opts.space_after.is_some() || opts.line.is_some() {
        ppr.push_str("<w:spacing");
        if let Some(b) = opts.space_before {
            let _ = write!(ppr, r#" w:before="{b}""#);
        }
        if let Some(a) = opts.space_after {
            let _ = write!(ppr, r#" w:after="{a}""#);
        }
        if let Some(l) = opts.line {
            let _ = write!(ppr, r#" w:line="{l}" w:lineRule="auto""#);
        }
        ppr.push_str("/>");
    }
    if opts.indent_left.is_some() || opts.indent_right.is_some() || opts.hanging.is_some() {
        ppr.push_str("<w:ind");
        if let Some(l) = opts.indent_left {
            let _ = write!(ppr, r#" w:left="{l}""#);
        }
        if let Some(r) = opts.indent_right {
            let _ = write!(ppr, r#" w:right="{r}""#);
        }
        if let Some(h) = opts.hanging {
            let _ = write!(ppr, r#" w:hanging="{h}""#);
        }
        ppr.push_str("/>");
    }
    if let Some(jc) = opts.jc {
        let _ = write!(ppr, r#"<w:jc w:val="{jc}"/>"#);
    }

    if ppr.is_empty() {
        format!("<w:p>{runs_xml}</w:p>")
    } else {
        format!("<w:p><w:pPr>{ppr}</w:pPr>{runs_xml}</w:p>")
    }
}

/// Builds a `<w:theme>` XML part for `word/theme/theme1.xml`.
#[must_use]
pub fn build_theme_xml(palette: &ThemePalette, script: &ScriptFontProfile) -> String {
    let ea_major = if script.is_east_asia {
        script.east_asia_heading
    } else {
        ""
    };
    let ea_minor = if script.is_east_asia {
        script.east_asia_body
    } else {
        ""
    };
    let cs_font = if script.is_complex_script {
        script.cs_font
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:theme xmlns:a="{DRAWINGML_NS}" name="{theme_name}">
  <a:themeElements>
    <a:clrScheme name="{theme_name}">
      <a:dk1><a:srgbClr val="{dk1}"/></a:dk1>
      <a:lt1><a:srgbClr val="{lt1}"/></a:lt1>
      <a:dk2><a:srgbClr val="{dk2}"/></a:dk2>
      <a:lt2><a:srgbClr val="{lt2}"/></a:lt2>
      <a:accent1><a:srgbClr val="{a1}"/></a:accent1>
      <a:accent2><a:srgbClr val="{a2}"/></a:accent2>
      <a:accent3><a:srgbClr val="{a3}"/></a:accent3>
      <a:accent4><a:srgbClr val="{a4}"/></a:accent4>
      <a:accent5><a:srgbClr val="{a5}"/></a:accent5>
      <a:accent6><a:srgbClr val="{a6}"/></a:accent6>
      <a:hlink><a:srgbClr val="{hl}"/></a:hlink>
      <a:folHlink><a:srgbClr val="{fhl}"/></a:folHlink>
    </a:clrScheme>
    <a:fontScheme name="{theme_name}">
      <a:majorFont>
        <a:latin typeface="{mj_lat}"/>
        <a:ea typeface="{ea_major}"/>
        <a:cs typeface="{cs_font}"/>
      </a:majorFont>
      <a:minorFont>
        <a:latin typeface="{mn_lat}"/>
        <a:ea typeface="{ea_minor}"/>
        <a:cs typeface="{cs_font}"/>
      </a:minorFont>
    </a:fontScheme>
    <a:fmtScheme name="Rocx">
      <a:fillStyleLst>
        <a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
        <a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
        <a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
      </a:fillStyleLst>
      <a:lnStyleLst>
        <a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>
        <a:ln w="19050"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>
        <a:ln w="25400"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>
      </a:lnStyleLst>
      <a:effectStyleLst>
        <a:effectStyle><a:effectLst/></a:effectStyle>
        <a:effectStyle><a:effectLst/></a:effectStyle>
        <a:effectStyle><a:effectLst/></a:effectStyle>
      </a:effectStyleLst>
      <a:bgFillStyleLst>
        <a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
        <a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
        <a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
      </a:bgFillStyleLst>
    </a:fmtScheme>
  </a:themeElements>
  <a:objectDefaults/>
  <a:extraClrSchemeLst/>
</a:theme>"#,
        theme_name = xml_attr(palette.name),
        dk1 = palette.dk1,
        lt1 = palette.lt1,
        dk2 = palette.dk2,
        lt2 = palette.lt2,
        a1 = palette.accent1,
        a2 = palette.accent2,
        a3 = palette.accent3,
        a4 = palette.accent4,
        a5 = palette.accent5,
        a6 = palette.accent6,
        hl = palette.hlink,
        fhl = palette.fol_hlink,
        mj_lat = xml_attr(palette.major_latin),
        mn_lat = xml_attr(palette.minor_latin),
    )
}

/// Builds `word/styles.xml` tailored to `palette`, `script`, and `body_size_hp` (half-points).
#[must_use]
pub fn build_styles_xml(
    palette: &ThemePalette,
    script: &ScriptFontProfile,
    body_size_hp: u32,
    body_line_spacing: u32,
) -> String {
    let default_rfonts = script.r_fonts_xml(script.body_font, false);
    let heading_rfonts = script.r_fonts_xml(script.heading_font, true);
    let lang_attrs = script.w_lang_attrs();
    let bidi_ppr = if script.is_rtl { "<w:bidi/>" } else { "" };
    let start_jc = script.start_jc();
    let h1_sz = body_size_hp.saturating_add(10);
    let h2_sz = body_size_hp.saturating_add(4);
    let h3_sz = body_size_hp.saturating_add(2);
    let title_sz = body_size_hp.saturating_add(24);
    let sub_sz = body_size_hp.saturating_add(4);

    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{WML_NS}">
  <w:docDefaults>
    <w:rPrDefault>
      <w:rPr>
        {default_rfonts}
        <w:color w:val="{dk1}"/>
        <w:sz w:val="{body_size_hp}"/>
        <w:szCs w:val="{body_size_hp}"/>
        <w:lang {lang_attrs}/>
      </w:rPr>
    </w:rPrDefault>
    <w:pPrDefault>
      <w:pPr>
        {bidi_ppr}<w:spacing w:after="120" w:line="{body_line_spacing}" w:lineRule="auto"/>
      </w:pPr>
    </w:pPrDefault>
  </w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:name w:val="Normal"/>
    <w:qFormat/>
    <w:pPr>{bidi_ppr}<w:jc w:val="{start_jc}"/></w:pPr>
  </w:style>
  <w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont">
    <w:name w:val="Default Paragraph Font"/>
    <w:uiPriority w:val="1"/>
    <w:semiHidden/>
    <w:unhideWhenUsed/>
  </w:style>
  <w:style w:type="table" w:default="1" w:styleId="TableNormal">
    <w:name w:val="Normal Table"/>
    <w:uiPriority w:val="99"/>
    <w:semiHidden/>
    <w:unhideWhenUsed/>
    <w:tblPr>
      <w:tblCellMar>
        <w:top w:w="60" w:type="dxa"/>
        <w:left w:w="108" w:type="dxa"/>
        <w:bottom w:w="60" w:type="dxa"/>
        <w:right w:w="108" w:type="dxa"/>
      </w:tblCellMar>
    </w:tblPr>
  </w:style>
  <w:style w:type="numbering" w:default="1" w:styleId="NoList">
    <w:name w:val="No List"/>
    <w:uiPriority w:val="99"/>
    <w:semiHidden/>
    <w:unhideWhenUsed/>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Title">
    <w:name w:val="Title"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:uiPriority w:val="10"/>
    <w:qFormat/>
    <w:pPr>
      {bidi_ppr}<w:spacing w:before="0" w:after="80" w:line="240" w:lineRule="auto"/>
    </w:pPr>
    <w:rPr>
      {heading_rfonts}<w:b/><w:bCs/><w:color w:val="{accent1}"/><w:sz w:val="{title_sz}"/><w:szCs w:val="{title_sz}"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Subtitle">
    <w:name w:val="Subtitle"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:uiPriority w:val="11"/>
    <w:qFormat/>
    <w:pPr>{bidi_ppr}<w:spacing w:after="160"/></w:pPr>
    <w:rPr>
      {default_rfonts}<w:color w:val="{dk2}"/><w:sz w:val="{sub_sz}"/><w:szCs w:val="{sub_sz}"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading1">
    <w:name w:val="heading 1"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:uiPriority w:val="9"/>
    <w:qFormat/>
    <w:pPr>
      <w:keepNext/><w:keepLines/>{bidi_ppr}<w:spacing w:before="220" w:after="60"/><w:outlineLvl w:val="0"/>
    </w:pPr>
    <w:rPr>
      {heading_rfonts}<w:b/><w:bCs/><w:color w:val="{accent1}"/><w:sz w:val="{h1_sz}"/><w:szCs w:val="{h1_sz}"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading2">
    <w:name w:val="heading 2"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:uiPriority w:val="9"/>
    <w:unhideWhenUsed/>
    <w:qFormat/>
    <w:pPr>
      <w:keepNext/><w:keepLines/>{bidi_ppr}<w:spacing w:before="160" w:after="40"/><w:outlineLvl w:val="1"/>
    </w:pPr>
    <w:rPr>
      {heading_rfonts}<w:b/><w:bCs/><w:color w:val="{accent2}"/><w:sz w:val="{h2_sz}"/><w:szCs w:val="{h2_sz}"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading3">
    <w:name w:val="heading 3"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:uiPriority w:val="9"/>
    <w:unhideWhenUsed/>
    <w:qFormat/>
    <w:pPr>
      <w:keepNext/><w:keepLines/>{bidi_ppr}<w:spacing w:before="100" w:after="40"/><w:outlineLvl w:val="2"/>
    </w:pPr>
    <w:rPr>
      {heading_rfonts}<w:b/><w:bCs/><w:color w:val="{dk2}"/><w:sz w:val="{h3_sz}"/><w:szCs w:val="{h3_sz}"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="ListParagraph">
    <w:name w:val="List Paragraph"/>
    <w:basedOn w:val="Normal"/>
    <w:uiPriority w:val="34"/>
    <w:qFormat/>
    <w:pPr>{bidi_ppr}<w:spacing w:after="60"/><w:ind w:left="540"/><w:contextualSpacing/></w:pPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Header">
    <w:name w:val="header"/>
    <w:basedOn w:val="Normal"/>
    <w:uiPriority w:val="99"/>
    <w:unhideWhenUsed/>
    <w:pPr>{bidi_ppr}<w:spacing w:after="0"/></w:pPr>
    <w:rPr>{default_rfonts}<w:color w:val="64748B"/><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Footer">
    <w:name w:val="footer"/>
    <w:basedOn w:val="Normal"/>
    <w:uiPriority w:val="99"/>
    <w:unhideWhenUsed/>
    <w:pPr>{bidi_ppr}<w:spacing w:after="0"/></w:pPr>
    <w:rPr>{default_rfonts}<w:color w:val="64748B"/><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr>
  </w:style>
  <w:style w:type="character" w:styleId="Hyperlink">
    <w:name w:val="Hyperlink"/>
    <w:basedOn w:val="DefaultParagraphFont"/>
    <w:uiPriority w:val="99"/>
    <w:unhideWhenUsed/>
    <w:rPr><w:color w:val="{hlink}"/><w:u w:val="single"/></w:rPr>
  </w:style>
  <w:style w:type="table" w:styleId="TableGrid">
    <w:name w:val="Table Grid"/>
    <w:basedOn w:val="TableNormal"/>
    <w:uiPriority w:val="39"/>
    <w:tblPr>
      <w:tblBorders>
        <w:top w:val="single" w:sz="4" w:space="0" w:color="CBD5E1"/>
        <w:left w:val="single" w:sz="4" w:space="0" w:color="CBD5E1"/>
        <w:bottom w:val="single" w:sz="4" w:space="0" w:color="CBD5E1"/>
        <w:right w:val="single" w:sz="4" w:space="0" w:color="CBD5E1"/>
        <w:insideH w:val="single" w:sz="4" w:space="0" w:color="CBD5E1"/>
        <w:insideV w:val="single" w:sz="4" w:space="0" w:color="CBD5E1"/>
      </w:tblBorders>
    </w:tblPr>
  </w:style>
</w:styles>"#,
        dk1 = palette.dk1,
        dk2 = palette.dk2,
        accent1 = palette.accent1,
        accent2 = palette.accent2,
        hlink = palette.hlink,
    )
}

/// Builds `word/settings.xml`.
#[must_use]
pub fn build_settings_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:settings xmlns:w="{WML_NS}">
  <w:defaultTabStop w:val="720"/>
  <w:characterSpacingControl w:val="doNotCompress"/>
</w:settings>"#
    )
}

/// Builds `docProps/core.xml`.
#[must_use]
pub fn build_core_props_xml(title: &str, category: &str, description: &str, lang: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}" xmlns:dcmitype="{DCMITYPE_NS}" xmlns:xsi="{XSI_NS}">
  <dc:title>{}</dc:title>
  <dc:subject>{}</dc:subject>
  <dc:creator>Rocx</dc:creator>
  <dc:description>{}</dc:description>
  <dc:language>{}</dc:language>
</cp:coreProperties>"#,
        xml_text(title),
        xml_text(category),
        xml_text(description),
        xml_text(lang),
    )
}

/// Builds `word/numbering.xml` with `numId=1` (bullet) and `numId=2` (decimal).
#[must_use]
pub fn build_numbering_xml(accent_hex: &str, script: &ScriptFontProfile) -> String {
    let bullet_rfonts = script.r_fonts_xml(script.body_font, false);
    let num_rfonts = script.r_fonts_xml(script.heading_font, true);
    let lvl_jc = script.start_jc();
    let bidi_ppr = if script.is_rtl { "<w:bidi/>" } else { "" };
    let rtl_rpr = if script.is_rtl { "<w:rtl/>" } else { "" };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:numbering xmlns:w="{WML_NS}">
  <w:abstractNum w:abstractNumId="0">
    <w:multiLevelType w:val="singleLevel"/>
    <w:lvl w:ilvl="0">
      <w:start w:val="1"/>
      <w:numFmt w:val="bullet"/>
      <w:lvlText w:val="•"/>
      <w:lvlJc w:val="{lvl_jc}"/>
      <w:pPr>{bidi_ppr}<w:ind w:left="480" w:hanging="240"/></w:pPr>
      <w:rPr>{bullet_rfonts}<w:color w:val="{accent_hex}"/>{rtl_rpr}</w:rPr>
    </w:lvl>
  </w:abstractNum>
  <w:abstractNum w:abstractNumId="1">
    <w:multiLevelType w:val="singleLevel"/>
    <w:lvl w:ilvl="0">
      <w:start w:val="1"/>
      <w:numFmt w:val="decimal"/>
      <w:lvlText w:val="%1."/>
      <w:lvlJc w:val="{lvl_jc}"/>
      <w:pPr>{bidi_ppr}<w:ind w:left="480" w:hanging="280"/></w:pPr>
      <w:rPr>{num_rfonts}<w:b/><w:bCs/><w:color w:val="{accent_hex}"/>{rtl_rpr}</w:rPr>
    </w:lvl>
  </w:abstractNum>
  <w:num w:numId="1">
    <w:abstractNumId w:val="0"/>
  </w:num>
  <w:num w:numId="2">
    <w:abstractNumId w:val="1"/>
  </w:num>
</w:numbering>"#
    )
}

/// Builds a `<w:hdr>` part for `word/header1.xml`.
#[must_use]
pub fn build_header_xml(text: &str, border_color: &str, script: &ScriptFontProfile) -> String {
    let run = build_run(
        text,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 17,
            color: "64748B",
            bold: false,
            italic: false,
            caps: false,
        },
        script,
    );
    let para = build_para(
        &ParaOptions {
            style_id: Some("Header"),
            border_bottom: Some((border_color, 4)),
            space_after: Some(60),
            jc: Some(script.end_jc()),
            ..ParaOptions::default()
        },
        &run,
        script,
    );
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">{para}</w:hdr>"#
    )
}

/// Builds a `<w:ftr>` part for `word/footer1.xml`, optionally including `PAGE`/`NUMPAGES` fields.
#[must_use]
pub fn build_footer_xml(
    left_label: &str,
    page_prefix: Option<(&str, &str)>,
    border_color: Option<&str>,
    centered: bool,
    script: &ScriptFontProfile,
) -> String {
    let run_style = RunStyle {
        font: script.body_font,
        is_heading: false,
        size_hp: 17,
        color: "64748B",
        bold: false,
        italic: false,
        caps: false,
    };
    let mut runs = String::new();
    if !left_label.is_empty() {
        runs.push_str(&build_run(left_label, run_style, script));
    }
    if let Some((page_word, of_word)) = page_prefix {
        if !left_label.is_empty() {
            runs.push_str(&build_run("   •   ", run_style, script));
        }
        let prefix = format!("{page_word} ");
        runs.push_str(&build_run(&prefix, run_style, script));
        runs.push_str(&build_field_runs(" PAGE ", "2", run_style, script));
        let mid = format!(" {of_word} ");
        runs.push_str(&build_run(&mid, run_style, script));
        runs.push_str(&build_field_runs(" NUMPAGES ", "2", run_style, script));
    }
    let jc = if centered {
        "center"
    } else {
        script.start_jc()
    };
    let mut ppr = String::from(r#"<w:pStyle w:val="Footer"/>"#);
    if let Some(bc) = border_color {
        let _ = write!(
            ppr,
            r#"<w:pBdr><w:top w:val="single" w:sz="4" w:space="4" w:color="{bc}"/></w:pBdr>"#
        );
    }
    if script.is_rtl {
        ppr.push_str("<w:bidi/>");
    }
    let _ = write!(
        ppr,
        r#"<w:spacing w:before="60" w:after="0"/><w:jc w:val="{jc}"/>"#
    );
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:ftr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:p><w:pPr>{ppr}</w:pPr>{runs}</w:p></w:ftr>"#
    )
}

fn build_field_runs(
    instr: &str,
    cached: &str,
    style: RunStyle<'_>,
    script: &ScriptFontProfile,
) -> String {
    let val_run = build_run(cached, style, script);
    format!(
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve">{instr}</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>{val_run}<w:r><w:fldChar w:fldCharType="end"/></w:r>"#
    )
}

/// Assembles all generated XML parts into a deterministic `.dotx` ZIP package.
pub fn assemble_dotx_zip(parts: &DotxPackageParts<'_>) -> Result<Vec<u8>, StoreError> {
    let mut ct_overrides = String::new();
    let _ = write!(
        ct_overrides,
        r#"<Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>"#
    );
    let _ = write!(
        ct_overrides,
        r#"<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_TEMPLATE_MAIN}"/>"#
    );
    let _ = write!(
        ct_overrides,
        r#"<Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>"#
    );
    let _ = write!(
        ct_overrides,
        r#"<Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    let _ = write!(
        ct_overrides,
        r#"<Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/>"#
    );

    let mut doc_rels = String::new();
    let _ = write!(
        doc_rels,
        r#"<Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>"#
    );
    let _ = write!(
        doc_rels,
        r#"<Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    let _ = write!(
        doc_rels,
        r#"<Relationship Id="rId3" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/>"#
    );

    if parts.numbering_xml.is_some() {
        let _ = write!(
            ct_overrides,
            r#"<Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
        );
        let _ = write!(
            doc_rels,
            r#"<Relationship Id="rId4" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#
        );
    }
    if parts.header_xml.is_some() {
        let _ = write!(
            ct_overrides,
            r#"<Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>"#
        );
        let _ = write!(
            doc_rels,
            r#"<Relationship Id="rId5" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>"#
        );
    }
    if parts.footer_xml.is_some() {
        let _ = write!(
            ct_overrides,
            r#"<Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/>"#
        );
        let _ = write!(
            doc_rels,
            r#"<Relationship Id="rId6" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>"#
        );
    }

    let ct_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/>{ct_overrides}</Types>"#
    );
    let root_rels_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/><Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/></Relationships>"#
    );
    let doc_rels_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}">{doc_rels}</Relationships>"#
    );
    let core_xml = build_core_props_xml(
        parts.title,
        parts.category,
        parts.description,
        parts.ooxml_lang,
    );

    let mut entries: Vec<(String, &[u8])> = vec![
        ("[Content_Types].xml".to_owned(), ct_xml.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels_xml.as_bytes()),
        ("docProps/core.xml".to_owned(), core_xml.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels_xml.as_bytes(),
        ),
        (
            "word/document.xml".to_owned(),
            parts.document_xml.as_bytes(),
        ),
        ("word/styles.xml".to_owned(), parts.styles_xml.as_bytes()),
        (
            "word/settings.xml".to_owned(),
            parts.settings_xml.as_bytes(),
        ),
        (
            "word/theme/theme1.xml".to_owned(),
            parts.theme_xml.as_bytes(),
        ),
    ];
    if let Some(ref num_xml) = parts.numbering_xml {
        entries.push(("word/numbering.xml".to_owned(), num_xml.as_bytes()));
    }
    if let Some(ref hdr_xml) = parts.header_xml {
        entries.push(("word/header1.xml".to_owned(), hdr_xml.as_bytes()));
    }
    if let Some(ref ftr_xml) = parts.footer_xml {
        entries.push(("word/footer1.xml".to_owned(), ftr_xml.as_bytes()));
    }

    write_zip_deterministic(&entries)
}
