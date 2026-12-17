//! ODF style catalog, theme color/font resolution, named style mapping, and property serialization.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rocx_contracts::{DropCapSpec, HyphenationSettings, ImportWarning, ImportWarningKind};
use rocx_layout::{CompatibilityProfile, StyleCascade, ThemeCatalog};
use rocx_store::{
    BorderEdgeName, BorderEdgeWrite, MAX_STYLE_CHAIN_DEPTH, OoxmlElement, OoxmlPackage,
    OoxmlProperty, StyleDefinition, StyleKind, WarningCollector, XmlNamespace, list_styles,
    read_hyphenation_settings, settings_part_id, styles_part_id,
};

use crate::IoError;
use crate::limits::MAX_ODT_STYLES;
use crate::odt::export::xml::{
    child_elements, esc_attr, find_wml_child, parse_wml_i32, parse_wml_u32, sanitize_odf_ncname,
    str_on_off,
};
use crate::odt::package::{
    ODF_DC_NS, ODF_DRAW_NS, ODF_FO_NS, ODF_LOEXT_NS, ODF_META_NS, ODF_NUMBER_NS, ODF_OFFICE_NS,
    ODF_STYLE_NS, ODF_SVG_NS, ODF_TABLE_NS, ODF_TEXT_NS, ODF_XLINK_NS,
};
use crate::odt::styles::{OdtDropCap, OdtDropCapMode};
use crate::odt::units::{
    format_odf_border, format_odf_length, half_points_to_odf_pt, ooxml_align_to_odf,
    ooxml_color_to_odf, ooxml_highlight_to_rgb_hex, ooxml_num_format_to_odf,
    ooxml_underline_to_odf, twips_to_odf_pt,
};

/// ODF style scope isolating `content.xml` automatic styles from `styles.xml` automatic styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ExportStyleScope {
    Content,
    MasterHeaderFooter,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AutoStyleKey {
    family: &'static str,
    parent_style: String,
    master_page: String,
    list_style: String,
    inner_xml: String,
}

#[derive(Debug, Clone)]
struct AutoStyleEntry {
    name: String,
    family: &'static str,
    parent_style: Option<String>,
    master_page: Option<String>,
    list_style: Option<String>,
    inner_xml: String,
}

/// Deterministic automatic-style registry for a single ODF XML scope (`content.xml` or `styles.xml`).
#[derive(Debug, Default)]
pub(super) struct AutoStyleScope {
    dedup: BTreeMap<AutoStyleKey, String>,
    entries: Vec<AutoStyleEntry>,
    counters: BTreeMap<&'static str, u32>,
    pub(super) page_layouts: Vec<(String, String)>,
}

impl AutoStyleScope {
    fn next_name(&mut self, prefix: &'static str) -> String {
        let count = self.counters.entry(prefix).or_insert(0);
        *count = count.saturating_add(1);
        format!("{prefix}{count}")
    }

    pub(super) fn register(
        &mut self,
        family: &'static str,
        prefix: &'static str,
        parent_style: Option<&str>,
        master_page: Option<&str>,
        list_style: Option<&str>,
        inner_xml: String,
    ) -> Result<String, IoError> {
        let key = AutoStyleKey {
            family,
            parent_style: parent_style.unwrap_or_default().to_owned(),
            master_page: master_page.unwrap_or_default().to_owned(),
            list_style: list_style.unwrap_or_default().to_owned(),
            inner_xml: inner_xml.clone(),
        };
        if let Some(existing) = self.dedup.get(&key) {
            return Ok(existing.clone());
        }
        if self.entries.len() >= MAX_ODT_STYLES {
            return Err(IoError::LimitExceeded(format!(
                "ODT automatic styles exceeded MAX_ODT_STYLES ({MAX_ODT_STYLES})"
            )));
        }
        let name = self.next_name(prefix);
        self.dedup.insert(key, name.clone());
        self.entries.push(AutoStyleEntry {
            name: name.clone(),
            family,
            parent_style: parent_style.filter(|s| !s.is_empty()).map(str::to_owned),
            master_page: master_page.filter(|s| !s.is_empty()).map(str::to_owned),
            list_style: list_style.filter(|s| !s.is_empty()).map(str::to_owned),
            inner_xml,
        });
        Ok(name)
    }

    pub(super) fn write_automatic_styles_xml(
        &self,
        out: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        out.push_str("<office:automatic-styles>");
        for (pl_name, pl_xml) in &self.page_layouts {
            let esc_pl = esc_attr(pl_name, warnings)?;
            let _ = write!(
                out,
                r#"<style:page-layout style:name="{esc_pl}">{pl_xml}</style:page-layout>"#
            );
        }
        for entry in &self.entries {
            let esc_name = esc_attr(&entry.name, warnings)?;
            let _ = write!(
                out,
                r#"<style:style style:name="{esc_name}" style:family="{}""#,
                entry.family
            );
            if let Some(parent) = &entry.parent_style {
                let esc_p = esc_attr(parent, warnings)?;
                let _ = write!(out, r#" style:parent-style-name="{esc_p}""#);
            }
            if let Some(mp) = &entry.master_page {
                let esc_mp = esc_attr(mp, warnings)?;
                let _ = write!(out, r#" style:master-page-name="{esc_mp}""#);
            }
            if let Some(ls) = &entry.list_style {
                let esc_ls = esc_attr(ls, warnings)?;
                let _ = write!(out, r#" style:list-style-name="{esc_ls}""#);
            }
            if entry.inner_xml.is_empty() {
                out.push_str("/>");
            } else {
                let _ = write!(out, ">{}</style:style>", entry.inner_xml);
            }
        }
        out.push_str("</office:automatic-styles>");
        Ok(())
    }
}

/// Extracted ODF `<style:text-properties>` attributes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct OdfTextStyleSpec {
    pub(super) font_latin: Option<String>,
    pub(super) font_ea: Option<String>,
    pub(super) font_cs: Option<String>,
    pub(super) font_size_hp: Option<u32>,
    pub(super) font_size_cs_hp: Option<u32>,
    pub(super) bold: Option<bool>,
    pub(super) bold_cs: Option<bool>,
    pub(super) italic: Option<bool>,
    pub(super) italic_cs: Option<bool>,
    pub(super) underline_val: Option<String>,
    pub(super) underline_color: Option<String>,
    pub(super) strike: Option<bool>,
    pub(super) dstrike: Option<bool>,
    pub(super) vert_align: Option<String>,
    pub(super) color: Option<String>,
    pub(super) highlight: Option<String>,
    pub(super) shading: Option<String>,
    pub(super) all_caps: Option<bool>,
    pub(super) small_caps: Option<bool>,
    pub(super) letter_spacing_twips: Option<i32>,
    pub(super) lang_latin: Option<String>,
    pub(super) lang_ea: Option<String>,
    pub(super) lang_cs: Option<String>,
    pub(super) vanish: Option<bool>,
    pub(super) border: Option<String>,
    pub(super) hyphenate: Option<bool>,
    pub(super) hyphenation_remain_chars: Option<u8>,
    pub(super) hyphenation_push_chars: Option<u8>,
}

mod strike_pos_attrs;

mod flow_break_attrs;

mod styles_xml_extras;
use self::styles_xml_extras::{
    attr_on_off, build_style_maps, heading_level_1based, parse_settings_extras,
    parse_styles_xml_extras, take_opt_clone, write_bcp47_odf, write_named_char_style,
    write_named_para_style, write_odf_drop_cap_xml,
};
pub(super) use self::styles_xml_extras::{
    odf_common_xmlns_attrs, resolve_font_slot, resolve_shading_from_map,
    resolve_wml_color_attr_key, resolve_wml_color_from_elem, resolve_wml_color_from_map, warn_loss,
    wml_attr_map,
};

/// Extracted ODF `<style:paragraph-properties>` attributes.
#[derive(Debug, Clone, Default)]
pub(super) struct OdfParaStyleSpec {
    pub(super) align: Option<&'static str>,
    pub(super) line_height_attr: Option<(&'static str, String)>,
    pub(super) space_before_twips: Option<i32>,
    pub(super) space_after_twips: Option<i32>,
    pub(super) indent_left_twips: Option<i32>,
    pub(super) indent_right_twips: Option<i32>,
    pub(super) text_indent_twips: Option<i32>,
    pub(super) borders: [Option<String>; 4],
    pub(super) paddings_pt: [Option<u32>; 4],
    pub(super) shading: Option<String>,
    pub(super) keep_next: Option<bool>,
    pub(super) keep_lines: Option<bool>,
    pub(super) break_before_page: Option<bool>,
    pub(super) break_after_page: Option<bool>,
    pub(super) widow_control: Option<bool>,
    pub(super) bidi: Option<bool>,
    pub(super) page_number: Option<u32>,
    pub(super) default_tab_stop_twips: Option<i32>,
    pub(super) tab_stops: Vec<OdfTabStopOut>,
    pub(super) num_id: Option<String>,
    pub(super) ilvl: Option<u8>,
    pub(super) outline_lvl: Option<u8>,
    pub(super) drop_cap: Option<OdtDropCap>,
    pub(super) suppress_line_numbers: Option<bool>,
    pub(super) suppress_auto_hyphens: Option<bool>,
    pub(super) hyphenation_ladder_count: Option<u16>,
}

#[derive(Debug, Clone)]
pub(super) struct OdfTabStopOut {
    pub(super) pos_twips: i32,
    pub(super) align: &'static str,
    pub(super) leader: Option<&'static str>,
}

impl OdfParaStyleSpec {
    pub(super) fn from_ppr_elem(
        ppr: &OoxmlElement,
        theme: &ThemeCatalog,
        include_num_pr: bool,
    ) -> Self {
        let mut spec = Self::default();
        for child in child_elements(ppr) {
            if child.namespace != XmlNamespace::Wml {
                continue;
            }
            match child.local_name.as_ref() {
                "pBdr" => spec.apply_pbdr_elem(child, theme),
                "tabs" => spec.apply_tabs_elem(child),
                "framePr" => spec.apply_frame_pr_elem(child),
                "numPr" if include_num_pr => {
                    if let Some(nid) =
                        find_wml_child(child, "numId").and_then(|e| e.wml_attr("val"))
                    {
                        spec.num_id = Some(nid.to_owned());
                    }
                    if let Some(lvl) = find_wml_child(child, "ilvl")
                        .and_then(|e| parse_wml_u32(e, "val"))
                        .filter(|&v| v <= 8)
                    {
                        spec.ilvl = Some(lvl as u8);
                    }
                }
                local => {
                    let attrs = wml_attr_map(child);
                    spec.apply_simple_prop(local, &attrs, theme);
                }
            }
        }
        spec
    }
}

/// Resolved style catalog and ODF style emitter state.
pub(super) struct ExportStyleCatalog {
    pub(super) flat_xml: bool,
    pub(super) theme: ThemeCatalog,
    pub(super) style_defs: Vec<StyleDefinition>,
    pub(super) default_tab_stop_twips: Option<i32>,
    pub(super) hyphenation: HyphenationSettings,
    pub(super) para_name_map: BTreeMap<String, String>,
    pub(super) char_name_map: BTreeMap<String, String>,
    pub(super) table_styles: BTreeMap<String, StyleDefinition>,
    pub(super) default_table_style_id: Option<String>,
    pub(super) content_fonts: BTreeSet<String>,
    pub(super) styles_fonts: BTreeSet<String>,
    pub(super) content_auto: AutoStyleScope,
    pub(super) styles_auto: AutoStyleScope,
    pub(super) need_hyperlink_style: bool,
    pub(super) need_footnote_ref_style: bool,
    pub(super) need_endnote_ref_style: bool,
    doc_defaults_para: OdfParaStyleSpec,
    doc_defaults_text: OdfTextStyleSpec,
    style_num_links: BTreeMap<String, (String, Option<u8>)>,
    style_tabs: BTreeMap<String, Vec<OdfTabStopOut>>,
    footnote_pr_xml: Option<String>,
    endnote_pr_xml: Option<String>,
    line_numbering_xml: Option<String>,
}

impl ExportStyleCatalog {
    pub(super) fn from_package(pkg: &OoxmlPackage) -> Self {
        let theme = ThemeCatalog::from_package(pkg);
        let compat = CompatibilityProfile::from_package(pkg);
        let cascade = StyleCascade::from_package(pkg, &theme, &compat);
        let style_defs = list_styles(pkg);

        let extras = parse_styles_xml_extras(pkg, &theme, &cascade);
        let (default_tab_stop_twips, footnote_pr_xml, endnote_pr_xml) = parse_settings_extras(pkg);
        let hyphenation = read_hyphenation_settings(pkg);

        let maps = build_style_maps(&style_defs);

        Self {
            flat_xml: false,
            theme,
            style_defs,
            default_tab_stop_twips,
            hyphenation,
            para_name_map: maps.para_map,
            char_name_map: maps.char_map,
            table_styles: maps.table_styles,
            default_table_style_id: maps.default_table_style_id,
            content_fonts: BTreeSet::new(),
            styles_fonts: BTreeSet::new(),
            content_auto: AutoStyleScope::default(),
            styles_auto: AutoStyleScope::default(),
            need_hyperlink_style: false,
            need_footnote_ref_style: false,
            need_endnote_ref_style: false,
            doc_defaults_para: extras.doc_defaults_para,
            doc_defaults_text: extras.doc_defaults_text,
            style_num_links: extras.style_num_links,
            style_tabs: extras.style_tabs,
            footnote_pr_xml,
            endnote_pr_xml,
            line_numbering_xml: None,
        }
    }

    pub(super) fn set_line_numbering_xml(&mut self, xml: Option<String>) {
        self.line_numbering_xml = xml;
    }

    pub(super) fn auto_scope_mut(
        &mut self,
        scope: ExportStyleScope,
    ) -> (&mut AutoStyleScope, &mut BTreeSet<String>) {
        if self.flat_xml {
            return (&mut self.content_auto, &mut self.content_fonts);
        }
        match scope {
            ExportStyleScope::Content => (&mut self.content_auto, &mut self.content_fonts),
            ExportStyleScope::MasterHeaderFooter => (&mut self.styles_auto, &mut self.styles_fonts),
        }
    }

    pub(super) fn odf_para_style_name(&self, ooxml_id: &str) -> &str {
        self.para_name_map
            .get(ooxml_id)
            .map_or("Standard", String::as_str)
    }

    pub(super) fn odf_char_style_name(&self, ooxml_id: &str) -> Option<&str> {
        self.char_name_map
            .get(ooxml_id)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

    pub(super) fn style_num_link(&self, style_id: &str) -> Option<(&str, u8)> {
        let mut cur = Some(style_id);
        let mut seen = BTreeSet::new();
        while let Some(id) = cur {
            if seen.len() >= MAX_STYLE_CHAIN_DEPTH || !seen.insert(id) {
                break;
            }
            if let Some((num_id, ilvl)) = self.style_num_links.get(id) {
                return Some((num_id.as_str(), ilvl.unwrap_or(0)));
            }
            cur = self
                .style_defs
                .iter()
                .find(|d| d.style_id == id)
                .and_then(|d| d.based_on.as_deref());
        }
        None
    }

    pub(super) fn style_outline_level(&self, style_id: &str) -> Option<u8> {
        let mut cur = Some(style_id);
        let mut seen = BTreeSet::new();
        while let Some(id) = cur {
            if seen.len() >= MAX_STYLE_CHAIN_DEPTH || !seen.insert(id) {
                break;
            }
            let Some(def) = self
                .style_defs
                .iter()
                .find(|d| d.kind == StyleKind::Paragraph && d.style_id == id)
            else {
                break;
            };
            if let Some(raw_lvl) = def
                .p_pr
                .iter()
                .find(|p| p.local_name == "outlineLvl")
                .and_then(|p| p.attributes.get("val"))
                .and_then(|v| v.trim().parse::<u8>().ok())
            {
                return (raw_lvl <= 8).then(|| raw_lvl.saturating_add(1));
            }
            cur = def.based_on.as_deref();
        }
        heading_level_1based(style_id)
    }

    pub(super) fn write_font_face_decls_xml(
        fonts: &BTreeSet<String>,
        out: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        out.push_str("<office:font-face-decls>");
        for font in fonts {
            let esc_name = esc_attr(font, warnings)?;
            let fam_val = if font.contains(char::is_whitespace) {
                format!("'{font}'")
            } else {
                font.clone()
            };
            let esc_fam = esc_attr(&fam_val, warnings)?;
            let _ = write!(
                out,
                r#"<style:font-face style:name="{esc_name}" svg:font-family="{esc_fam}"/>"#
            );
        }
        out.push_str("</office:font-face-decls>");
        Ok(())
    }

    pub(super) fn write_office_styles_xml(
        &mut self,
        out: &mut String,
        list_styles_xml: &str,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        out.push_str("<office:styles>");
        self.write_default_styles_xml(out, warnings)?;

        let mut emitted_para_names = BTreeSet::new();
        let mut emitted_char_names = BTreeSet::new();

        for def in &self.style_defs {
            match def.kind {
                StyleKind::Paragraph => {
                    let Some(odf_name) = self.para_name_map.get(&def.style_id).cloned() else {
                        continue;
                    };
                    if !emitted_para_names.insert(odf_name.clone()) {
                        continue;
                    }
                    let tabs = self
                        .style_tabs
                        .get(&def.style_id)
                        .map_or(&[][..], Vec::as_slice);
                    let mut ctx = NamedStyleCtx {
                        name_map: &self.para_name_map,
                        theme: &self.theme,
                        fonts: &mut self.styles_fonts,
                        warnings,
                    };
                    write_named_para_style(out, def, &odf_name, tabs, &mut ctx)?;
                }
                StyleKind::Character => {
                    let Some(odf_name) = self.char_name_map.get(&def.style_id).cloned() else {
                        continue;
                    };
                    if odf_name.is_empty() || !emitted_char_names.insert(odf_name.clone()) {
                        continue;
                    }
                    let mut ctx = NamedStyleCtx {
                        name_map: &self.char_name_map,
                        theme: &self.theme,
                        fonts: &mut self.styles_fonts,
                        warnings,
                    };
                    write_named_char_style(out, def, &odf_name, &mut ctx)?;
                }
                StyleKind::Table | StyleKind::Numbering => {}
            }
        }

        if !emitted_para_names.contains("Standard") {
            out.push_str(
                r#"<style:style style:name="Standard" style:display-name="Normal" style:family="paragraph"/>"#,
            );
        }
        if self.need_hyperlink_style && !emitted_char_names.contains("Internet_20_link") {
            out.push_str(
                r##"<style:style style:name="Internet_20_link" style:display-name="Internet link" style:family="text"><style:text-properties fo:color="#0563c1" style:text-underline-style="solid" style:text-underline-type="single"/></style:style>"##,
            );
        }
        if self.need_footnote_ref_style && !emitted_char_names.contains("Footnote_20_Symbol") {
            out.push_str(
                r#"<style:style style:name="Footnote_20_Symbol" style:display-name="Footnote Symbol" style:family="text"><style:text-properties style:text-position="super 58%"/></style:style>"#,
            );
        }
        if self.need_endnote_ref_style && !emitted_char_names.contains("Endnote_20_Symbol") {
            out.push_str(
                r#"<style:style style:name="Endnote_20_Symbol" style:display-name="Endnote Symbol" style:family="text"><style:text-properties style:text-position="super 58%"/></style:style>"#,
            );
        }

        out.push_str(list_styles_xml);
        if let Some(fn_cfg) = &self.footnote_pr_xml {
            out.push_str(fn_cfg);
        }
        if let Some(en_cfg) = &self.endnote_pr_xml {
            out.push_str(en_cfg);
        }
        if let Some(ln_cfg) = &self.line_numbering_xml {
            out.push_str(ln_cfg);
        }
        out.push_str("</office:styles>");
        Ok(())
    }

    fn write_default_styles_xml(
        &mut self,
        out: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        let mut p_spec = self.doc_defaults_para.clone();
        if let Some(ts) = self.default_tab_stop_twips {
            p_spec.default_tab_stop_twips = Some(ts);
        }
        let hs = self.hyphenation;
        let has_custom_hyph = hs.auto_hyphenation
            || hs.consecutive_hyphen_limit > 0
            || hs.min_leading_chars != HyphenationSettings::DEFAULT_EDGE_CHARS
            || hs.min_trailing_chars != HyphenationSettings::DEFAULT_EDGE_CHARS;
        if hs.consecutive_hyphen_limit > 0 {
            p_spec.hyphenation_ladder_count = Some(hs.consecutive_hyphen_limit);
        } else if hs.auto_hyphenation {
            p_spec.hyphenation_ladder_count = Some(0);
        }

        let mut p_xml = String::new();
        p_spec.write_xml(&mut p_xml, warnings)?;

        let mut para_t_spec = self.doc_defaults_text.clone();
        if has_custom_hyph {
            if hs.auto_hyphenation {
                para_t_spec.hyphenate = Some(true);
            }
            if hs.auto_hyphenation
                || hs.min_leading_chars != HyphenationSettings::DEFAULT_EDGE_CHARS
            {
                para_t_spec.hyphenation_remain_chars = Some(hs.min_leading_chars);
            }
            if hs.auto_hyphenation
                || hs.min_trailing_chars != HyphenationSettings::DEFAULT_EDGE_CHARS
            {
                para_t_spec.hyphenation_push_chars = Some(hs.min_trailing_chars);
            }
        }
        let mut para_t_xml = String::new();
        para_t_spec.write_xml(&mut para_t_xml, &mut self.styles_fonts, warnings)?;

        let mut t_xml = String::new();
        self.doc_defaults_text
            .write_xml(&mut t_xml, &mut self.styles_fonts, warnings)?;

        let _ = write!(
            out,
            r#"<style:default-style style:family="paragraph">{p_xml}{para_t_xml}</style:default-style>"#
        );
        if !t_xml.is_empty() {
            let _ = write!(
                out,
                r#"<style:default-style style:family="text">{t_xml}</style:default-style>"#
            );
        }
        if let Some(def_tbl_id) = &self.default_table_style_id
            && let Some(def_tbl) = self.table_styles.get(def_tbl_id)
        {
            let mut tbl_attrs = String::new();
            for prop in &def_tbl.tbl_pr {
                match prop.local_name.as_str() {
                    "jc" => {
                        if let Some(val) = prop.attributes.get("val").map(String::as_str) {
                            let odf_align = match val {
                                "center" => Some("center"),
                                "right" | "end" => Some("right"),
                                "left" | "start" => Some("left"),
                                _ => None,
                            };
                            if let Some(a) = odf_align {
                                let _ = write!(tbl_attrs, r#" table:align="{a}""#);
                            }
                        }
                    }
                    "tblInd" => {
                        if prop.attributes.get("type").map_or("dxa", String::as_str) == "dxa"
                            && let Some(w) = prop
                                .attributes
                                .get("w")
                                .and_then(|s| s.trim().parse::<i32>().ok())
                        {
                            let _ =
                                write!(tbl_attrs, r#" fo:margin-left="{}""#, twips_to_odf_pt(w));
                        }
                    }
                    _ => {}
                }
            }
            if !tbl_attrs.is_empty() {
                let _ = write!(
                    out,
                    r#"<style:default-style style:family="table"><style:table-properties{tbl_attrs}/></style:default-style>"#
                );
            }
        }
        out.push_str(r#"<style:default-style style:family="graphic"/>"#);
        Ok(())
    }
}

struct NamedStyleCtx<'a> {
    name_map: &'a BTreeMap<String, String>,
    theme: &'a ThemeCatalog,
    fonts: &'a mut BTreeSet<String>,
    warnings: &'a mut WarningCollector,
}

struct StyleNameMaps {
    para_map: BTreeMap<String, String>,
    char_map: BTreeMap<String, String>,
    table_styles: BTreeMap<String, StyleDefinition>,
    default_table_style_id: Option<String>,
}

struct StylesXmlExtras {
    doc_defaults_para: OdfParaStyleSpec,
    doc_defaults_text: OdfTextStyleSpec,
    style_num_links: BTreeMap<String, (String, Option<u8>)>,
    style_tabs: BTreeMap<String, Vec<OdfTabStopOut>>,
}
