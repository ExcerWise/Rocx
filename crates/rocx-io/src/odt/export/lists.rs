//! OOXML numbering resolution and ODF `<text:list-style>` / `<text:list>` streaming.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rocx_contracts::PartId;
use rocx_layout::ThemeCatalog;
use rocx_store::{OoxmlElement, OoxmlPackage, REL_TYPE_NUMBERING, WarningCollector};

use crate::IoError;
use crate::odt::export::styles::{AutoStyleScope, ExportStyleScope, OdfTextStyleSpec, warn_loss};
use crate::odt::export::xml::{
    child_elements, esc_attr, find_related_part_id, find_wml_child, parse_wml_i32, parse_wml_u32,
};
use crate::odt::units::{ooxml_align_to_odf, ooxml_num_format_to_odf, twips_to_odf_pt};

/// Maximum OOXML numbering levels (`0..=8` map to ODF `1..=9`).
const MAX_LIST_LEVELS: usize = 9;

#[derive(Debug, Clone)]
pub(super) struct NumberingLevelDef {
    pub(super) ilvl: u8,
    pub(super) start: u32,
    pub(super) num_fmt: String,
    pub(super) lvl_text: Option<String>,
    pub(super) suff: String,
    pub(super) jc: Option<String>,
    pub(super) left_twips: Option<i32>,
    pub(super) hanging_twips: Option<i32>,
    pub(super) first_line_twips: Option<i32>,
    pub(super) r_pr: OdfTextStyleSpec,
}

impl Default for NumberingLevelDef {
    fn default() -> Self {
        Self {
            ilvl: 0,
            start: 1,
            num_fmt: "decimal".to_owned(),
            lvl_text: None,
            suff: "tab".to_owned(),
            jc: None,
            left_twips: None,
            hanging_twips: None,
            first_line_twips: None,
            r_pr: OdfTextStyleSpec::default(),
        }
    }
}

/// Concrete OOXML numbering catalog derived from `word/numbering.xml`.
#[derive(Debug, Default)]
pub(super) struct NumberingCatalog {
    abstract_nums: BTreeMap<String, Vec<NumberingLevelDef>>,
    pub(super) nums: BTreeMap<String, Vec<NumberingLevelDef>>,
    start_overrides: BTreeMap<(String, u8), u32>,
    list_style_names: BTreeMap<String, String>,
    pub(super) used_nums: BTreeSet<String>,
}

impl NumberingCatalog {
    /// Parses `word/numbering.xml` from `pkg`.
    pub(super) fn from_package(pkg: &OoxmlPackage, theme: &ThemeCatalog) -> Self {
        let mut catalog = Self::default();
        let Some(part_id) = find_related_part_id(
            pkg,
            Some(pkg.main_part_id()),
            REL_TYPE_NUMBERING,
            Some("word/numbering.xml"),
        )
        .or_else(|| PartId::new("word/numbering.xml").ok()) else {
            return catalog;
        };
        let Some(part) = pkg.part(&part_id) else {
            return catalog;
        };

        let mut raw_nums: Vec<(String, String, BTreeMap<u8, LvlOverrideDef>)> = Vec::new();
        for child in child_elements(&part.root) {
            if child.is_wml("abstractNum") {
                if let Some(id) = child.wml_attr("abstractNumId") {
                    let levels = parse_abstract_num_levels(child, theme);
                    catalog.abstract_nums.insert(id.to_owned(), levels);
                }
            } else if child.is_wml("num")
                && let Some(num_id) = child.wml_attr("numId")
            {
                let abs_id = find_wml_child(child, "abstractNumId")
                    .and_then(|e| e.wml_attr("val"))
                    .unwrap_or_default()
                    .to_owned();
                let overrides = parse_lvl_overrides(child, theme);
                raw_nums.push((num_id.to_owned(), abs_id, overrides));
            }
        }

        let mut used_names = BTreeSet::new();
        let mut abs_to_odf_name: BTreeMap<String, String> = BTreeMap::new();
        for (num_id, abs_id, overrides) in raw_nums {
            let mut merged = catalog
                .abstract_nums
                .get(&abs_id)
                .cloned()
                .unwrap_or_default();
            let mut full_overrides = BTreeMap::new();
            for (ilvl, ov) in overrides {
                match ov {
                    LvlOverrideDef::StartOnly(start) => {
                        catalog
                            .start_overrides
                            .insert((num_id.clone(), ilvl), start);
                    }
                    LvlOverrideDef::Full(_) => {
                        full_overrides.insert(ilvl, ov);
                    }
                }
            }
            let has_full = !full_overrides.is_empty();
            apply_lvl_overrides(&mut merged, full_overrides);
            let odf_name = if is_default_bullet_levels(&merged) {
                String::new()
            } else if !has_full
                && !abs_id.is_empty()
                && let Some(shared_name) = abs_to_odf_name.get(&abs_id)
            {
                shared_name.clone()
            } else {
                let mut name = format!("L{}", sanitize_num_id(&num_id));
                while !used_names.insert(name.clone()) {
                    name.push('_');
                }
                if !has_full && !abs_id.is_empty() {
                    abs_to_odf_name.insert(abs_id, name.clone());
                }
                name
            };
            catalog.list_style_names.insert(num_id.clone(), odf_name);
            catalog.nums.insert(num_id, merged);
        }
        catalog
    }

    /// Consumes and returns the `<w:startOverride>` for `(num_id, ilvl)`, if any.
    pub(super) fn take_start_override(&mut self, num_id: &str, ilvl: u8) -> Option<u32> {
        self.start_overrides.remove(&(num_id.to_owned(), ilvl))
    }

    /// Returns the ODF `<text:list-style>` name for `num_id`, if valid and non-zero.
    pub(super) fn odf_list_style_name(&self, num_id: &str) -> Option<&str> {
        if num_id == "0" {
            return None;
        }
        self.list_style_names.get(num_id).map(String::as_str)
    }

    /// Marks `num_id` as used so its `<text:list-style>` is emitted into `<office:styles>`.
    pub(super) fn mark_used(&mut self, num_id: &str) {
        if self.list_style_names.contains_key(num_id) {
            self.used_nums.insert(num_id.to_owned());
        }
    }

    /// Writes `<text:list-style>` elements for every concrete numbering definition referenced.
    pub(super) fn write_list_styles_xml(
        &self,
        out: &mut String,
        fonts: &mut BTreeSet<String>,
        styles_auto: &mut AutoStyleScope,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        let mut emitted_styles = BTreeSet::new();
        for num_id in &self.used_nums {
            let Some(style_name) = self.list_style_names.get(num_id) else {
                continue;
            };
            if style_name.is_empty() || !emitted_styles.insert(style_name.as_str()) {
                continue;
            }
            let Some(levels) = self.nums.get(num_id) else {
                continue;
            };
            let esc_name = esc_attr(style_name, warnings)?;
            let _ = write!(out, r#"<text:list-style style:name="{esc_name}">"#);
            for lvl in levels {
                if usize::from(lvl.ilvl) >= MAX_LIST_LEVELS {
                    continue;
                }
                write_list_level_xml(out, lvl, fonts, styles_auto, warnings)?;
            }
            out.push_str("</text:list-style>");
        }
        Ok(())
    }
}

fn is_default_bullet_levels(levels: &[NumberingLevelDef]) -> bool {
    const BULLETS: [&str; 3] = ["\u{2022}", "o", "\u{25AA}"];
    if levels.len() != MAX_LIST_LEVELS {
        return false;
    }
    levels.iter().enumerate().all(|(idx, lvl)| {
        let expected_left = (i32::try_from(idx).unwrap_or(0) + 1) * 720;
        let expected_glyph = BULLETS[idx % BULLETS.len()];
        usize::from(lvl.ilvl) == idx
            && lvl.start == 1
            && lvl.num_fmt == "bullet"
            && lvl.suff == "tab"
            && lvl.jc.as_deref() == Some("left")
            && lvl.lvl_text.as_deref() == Some(expected_glyph)
            && lvl.left_twips == Some(expected_left)
            && lvl.hanging_twips == Some(360)
            && lvl.first_line_twips.is_none()
            && lvl.r_pr.is_empty()
    })
}

enum LvlOverrideDef {
    StartOnly(u32),
    Full(Box<NumberingLevelDef>),
}

fn parse_abstract_num_levels(elem: &OoxmlElement, theme: &ThemeCatalog) -> Vec<NumberingLevelDef> {
    let mut levels = Vec::new();
    for child in child_elements(elem) {
        if child.is_wml("lvl")
            && let Some(lvl) = parse_lvl_elem(child, theme)
        {
            levels.push(lvl);
        }
    }
    levels.sort_by_key(|l| l.ilvl);
    levels
}

fn parse_lvl_overrides(elem: &OoxmlElement, theme: &ThemeCatalog) -> BTreeMap<u8, LvlOverrideDef> {
    let mut overrides = BTreeMap::new();
    for child in child_elements(elem) {
        if !child.is_wml("lvlOverride") {
            continue;
        }
        let Some(ilvl) = parse_wml_u32(child, "ilvl").filter(|&v| v < MAX_LIST_LEVELS as u32)
        else {
            continue;
        };
        let ilvl_u8 = ilvl as u8;
        if let Some(full_lvl) = find_wml_child(child, "lvl").and_then(|e| parse_lvl_elem(e, theme))
        {
            overrides.insert(ilvl_u8, LvlOverrideDef::Full(Box::new(full_lvl)));
        } else if let Some(start) =
            find_wml_child(child, "startOverride").and_then(|e| parse_wml_u32(e, "val"))
        {
            overrides.insert(ilvl_u8, LvlOverrideDef::StartOnly(start));
        }
    }
    overrides
}

fn apply_lvl_overrides(
    levels: &mut Vec<NumberingLevelDef>,
    overrides: BTreeMap<u8, LvlOverrideDef>,
) {
    for (ilvl, ov) in overrides {
        if let Some(existing) = levels.iter_mut().find(|l| l.ilvl == ilvl) {
            match ov {
                LvlOverrideDef::StartOnly(start) => existing.start = start,
                LvlOverrideDef::Full(mut full) => {
                    full.ilvl = ilvl;
                    *existing = *full;
                }
            }
        } else if let LvlOverrideDef::Full(mut full) = ov {
            full.ilvl = ilvl;
            levels.push(*full);
        } else if let LvlOverrideDef::StartOnly(start) = ov {
            levels.push(NumberingLevelDef {
                ilvl,
                start,
                ..NumberingLevelDef::default()
            });
        }
    }
    levels.sort_by_key(|l| l.ilvl);
}

fn parse_lvl_elem(elem: &OoxmlElement, theme: &ThemeCatalog) -> Option<NumberingLevelDef> {
    let ilvl = parse_wml_u32(elem, "ilvl").filter(|&v| v < MAX_LIST_LEVELS as u32)? as u8;
    let mut def = NumberingLevelDef {
        ilvl,
        ..NumberingLevelDef::default()
    };

    if let Some(start) = find_wml_child(elem, "start").and_then(|e| parse_wml_u32(e, "val")) {
        def.start = start;
    }
    if let Some(fmt) = find_wml_child(elem, "numFmt").and_then(|e| e.wml_attr("val")) {
        def.num_fmt = fmt.to_owned();
    }
    if let Some(txt) = find_wml_child(elem, "lvlText").and_then(|e| e.wml_attr("val")) {
        def.lvl_text = Some(txt.to_owned());
    }
    if let Some(suff) = find_wml_child(elem, "suff").and_then(|e| e.wml_attr("val")) {
        def.suff = suff.to_owned();
    }
    if let Some(jc) = find_wml_child(elem, "lvlJc").and_then(|e| e.wml_attr("val")) {
        def.jc = Some(jc.to_owned());
    }
    if let Some(ind) = find_wml_child(elem, "pPr").and_then(|p| find_wml_child(p, "ind")) {
        def.left_twips = parse_wml_i32(ind, "left").or_else(|| parse_wml_i32(ind, "start"));
        def.hanging_twips = parse_wml_i32(ind, "hanging");
        def.first_line_twips = parse_wml_i32(ind, "firstLine");
    }
    if let Some(rpr) = find_wml_child(elem, "rPr") {
        def.r_pr = OdfTextStyleSpec::from_rpr_elem(rpr, theme);
    }
    Some(def)
}

fn write_list_level_xml(
    out: &mut String,
    lvl: &NumberingLevelDef,
    fonts: &mut BTreeSet<String>,
    _styles_auto: &mut AutoStyleScope,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let odf_level = u16::from(lvl.ilvl) + 1;

    if lvl.num_fmt == "bullet" {
        let bullet_char = resolve_bullet_char(lvl);
        let esc_bullet = esc_attr(&bullet_char, warnings)?;
        let _ = write!(
            out,
            r#"<text:list-level-style-bullet text:level="{odf_level}" text:bullet-char="{esc_bullet}">"#
        );
        write_list_level_properties(out, lvl);
        if !lvl.r_pr.is_empty() {
            lvl.r_pr.write_xml(out, fonts, warnings)?;
        }
        out.push_str("</text:list-level-style-bullet>");
        return Ok(());
    }

    let num_fmt_odf = if lvl.num_fmt == "none" {
        ""
    } else {
        ooxml_num_format_to_odf(&lvl.num_fmt).unwrap_or("1")
    };
    let (prefix, suffix, display_levels, lost_sep) =
        parse_lvl_text_affixes(lvl.lvl_text.as_deref(), lvl.ilvl);
    if lost_sep {
        warn_loss(
            warnings,
            Some("word/numbering.xml"),
            format!(
                "custom multi-level list separator in lvlText {:?} normalized to ODF '.'",
                lvl.lvl_text.as_deref().unwrap_or_default()
            ),
        );
    }

    let esc_fmt = esc_attr(num_fmt_odf, warnings)?;
    let _ = write!(
        out,
        r#"<text:list-level-style-number text:level="{odf_level}" style:num-format="{esc_fmt}""#
    );
    if !prefix.is_empty() {
        let esc_pre = esc_attr(&prefix, warnings)?;
        let _ = write!(out, r#" style:num-prefix="{esc_pre}""#);
    }
    if !suffix.is_empty() {
        let esc_suf = esc_attr(&suffix, warnings)?;
        let _ = write!(out, r#" style:num-suffix="{esc_suf}""#);
    }
    if lvl.start != 1 {
        let _ = write!(out, r#" text:start-value="{}""#, lvl.start.max(1));
    }
    if display_levels > 1 {
        let _ = write!(out, r#" text:display-levels="{display_levels}""#);
    }
    out.push('>');
    write_list_level_properties(out, lvl);
    if !lvl.r_pr.is_empty() {
        lvl.r_pr.write_xml(out, fonts, warnings)?;
    }
    out.push_str("</text:list-level-style-number>");
    Ok(())
}

fn resolve_bullet_char(lvl: &NumberingLevelDef) -> String {
    let raw = lvl.lvl_text.as_deref().unwrap_or("\u{2022}");
    let first = raw.chars().next().unwrap_or('\u{2022}');
    if raw.is_empty() {
        "\u{2022}".to_owned()
    } else {
        first.to_string()
    }
}

fn parse_lvl_text_affixes(lvl_text: Option<&str>, ilvl: u8) -> (String, String, u8, bool) {
    let Some(raw) = lvl_text else {
        return (String::new(), ".".to_owned(), 1, false);
    };
    let mut tokens: Vec<(usize, u8)> = Vec::new();
    let bytes = raw.as_bytes();
    let mut idx = 0;
    while idx + 1 < bytes.len() {
        if bytes[idx] == b'%' && bytes[idx + 1].is_ascii_digit() && bytes[idx + 1] != b'0' {
            let level = bytes[idx + 1] - b'0';
            tokens.push((idx, level));
            idx += 2;
        } else {
            idx += 1;
        }
    }
    let Some(&(first_pos, _)) = tokens.first() else {
        return (raw.to_owned(), String::new(), 1, false);
    };
    let Some(&(last_pos, _)) = tokens.last() else {
        return (String::new(), String::new(), 1, false);
    };
    let prefix = raw[..first_pos].to_owned();
    let suffix = raw[last_pos + 2..].to_owned();
    let count = tokens.len().min(usize::from(ilvl) + 1) as u8;
    let mut lost_sep = false;
    for pair in tokens.windows(2) {
        let between = &raw[pair[0].0 + 2..pair[1].0];
        if between != "." {
            lost_sep = true;
        }
    }
    (prefix, suffix, count.max(1), lost_sep)
}

fn write_list_level_properties(out: &mut String, lvl: &NumberingLevelDef) {
    out.push_str(
        r#"<style:list-level-properties text:list-level-position-and-space-mode="label-alignment""#,
    );
    if let Some(jc) = lvl.jc.as_deref()
        && let Some(odf_align) = ooxml_align_to_odf(jc)
    {
        let _ = write!(out, r#" fo:text-align="{odf_align}""#);
    }
    out.push('>');

    let followed_by = match lvl.suff.as_str() {
        "space" => "space",
        "nothing" => "nothing",
        _ => "listtab",
    };
    let _ = write!(
        out,
        r#"<style:list-level-label-alignment text:label-followed-by="{followed_by}""#
    );
    let margin_left = lvl
        .left_twips
        .unwrap_or_else(|| (i32::from(lvl.ilvl) + 1) * 720);
    let indent = match (lvl.hanging_twips, lvl.first_line_twips) {
        (Some(h), _) => -h,
        (None, Some(f)) => f,
        (None, None) => -360,
    };
    let _ = write!(
        out,
        r#" fo:text-indent="{}" fo:margin-left="{}""#,
        twips_to_odf_pt(indent),
        twips_to_odf_pt(margin_left)
    );
    if followed_by == "listtab" {
        let _ = write!(
            out,
            r#" text:list-tab-stop-position="{}""#,
            twips_to_odf_pt(margin_left)
        );
    }
    out.push_str("/></style:list-level-properties>");
}

fn sanitize_num_id(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if clean.is_empty() {
        "0".to_owned()
    } else {
        clean
    }
}

/// Shared list ID allocator across stories (`content.xml` vs `styles.xml`) so `xml:id` values never collide.
#[derive(Debug, Default)]
pub(super) struct ListStreamShared {
    next_id: u32,
    last_list_id_by_num: BTreeMap<(ExportStyleScope, String), String>,
}

/// Stateful per-story list emitter that brackets consecutive list paragraphs in `<text:list>`.
#[derive(Debug)]
pub(super) struct ListStreamEmitter {
    scope: ExportStyleScope,
    active_num_id: Option<String>,
    active_style_name: Option<String>,
    /// Stack of currently open `<text:list>` levels (`true` if opened as `<text:list-header>`, `false` if `<text:list-item>`).
    opened_as_header: Vec<bool>,
}

impl ListStreamEmitter {
    pub(super) fn new(scope: ExportStyleScope) -> Self {
        Self {
            scope,
            active_num_id: None,
            active_style_name: None,
            opened_as_header: Vec::new(),
        }
    }

    /// Transitions list nesting before emitting a paragraph with optional `(num_id, ilvl)`.
    pub(super) fn enter_paragraph(
        &mut self,
        out: &mut String,
        list_ref: Option<(&str, u8, Option<u32>)>,
        shared: &mut ListStreamShared,
        numbering: &mut NumberingCatalog,
        warnings: &mut WarningCollector,
    ) -> Result<bool, IoError> {
        let Some((num_id, ilvl, start_override)) = list_ref else {
            self.close_all(out);
            return Ok(false);
        };
        let Some(list_style_name) = numbering.odf_list_style_name(num_id).map(str::to_owned) else {
            self.close_all(out);
            return Ok(false);
        };
        numbering.mark_used(num_id);

        let target_depth = usize::from(ilvl).min(MAX_LIST_LEVELS - 1) + 1;
        if self.active_num_id.as_deref() != Some(num_id) {
            if !list_style_name.is_empty()
                && self.active_style_name.as_deref() == Some(list_style_name.as_str())
                && start_override.is_some()
                && self.opened_as_header.len() == target_depth
                && let Some(is_header) = self.opened_as_header.last_mut()
            {
                close_list_item_or_header(out, *is_header);
                *is_header = false;
                open_list_item(out, start_override);
                self.active_num_id = Some(num_id.to_owned());
                return Ok(true);
            }
            self.close_all(out);
            let spec = NewListSpec {
                num_id,
                list_style_name: &list_style_name,
                target_depth,
                start_override,
            };
            self.open_new_list(out, &spec, shared, warnings)?;
            return Ok(true);
        }

        let open_depth = self.opened_as_header.len();
        if target_depth > open_depth {
            self.descend_levels(out, target_depth, start_override);
        } else {
            while self.opened_as_header.len() > target_depth {
                self.close_top_level(out);
            }
            if let Some(is_header) = self.opened_as_header.last_mut() {
                close_list_item_or_header(out, *is_header);
                *is_header = false;
                open_list_item(out, start_override);
            }
        }
        Ok(true)
    }

    /// Closes all active `<text:list>` nesting levels at end of list or end of story.
    pub(super) fn close_all(&mut self, out: &mut String) {
        while !self.opened_as_header.is_empty() {
            self.close_top_level(out);
        }
        self.active_num_id = None;
        self.active_style_name = None;
    }

    fn close_top_level(&mut self, out: &mut String) {
        if let Some(is_header) = self.opened_as_header.pop() {
            close_list_item_or_header(out, is_header);
            out.push_str("</text:list>");
        }
    }

    fn open_new_list(
        &mut self,
        out: &mut String,
        spec: &NewListSpec<'_>,
        shared: &mut ListStreamShared,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        shared.next_id = shared.next_id.saturating_add(1);
        let xml_id = format!("list_{}", shared.next_id);
        let esc_id = esc_attr(&xml_id, warnings)?;
        let esc_style = esc_attr(spec.list_style_name, warnings)?;

        let _ = write!(
            out,
            r#"<text:list xml:id="{esc_id}" text:style-name="{esc_style}""#
        );
        let num_key = (self.scope, spec.num_id.to_owned());
        if spec.start_override.is_none()
            && let Some(prev_id) = shared.last_list_id_by_num.get(&num_key)
        {
            let esc_prev = esc_attr(prev_id, warnings)?;
            let _ = write!(out, r#" text:continue-list="{esc_prev}""#);
        }
        out.push('>');

        shared.last_list_id_by_num.insert(num_key, xml_id);
        self.active_num_id = Some(spec.num_id.to_owned());
        self.active_style_name = Some(spec.list_style_name.to_owned());

        if spec.target_depth == 1 {
            self.opened_as_header.push(false);
            open_list_item(out, spec.start_override);
        } else {
            out.push_str("<text:list-header>");
            self.opened_as_header.push(true);
            self.descend_levels(out, spec.target_depth, spec.start_override);
        }
        Ok(())
    }

    fn descend_levels(
        &mut self,
        out: &mut String,
        target_depth: usize,
        start_override: Option<u32>,
    ) {
        while self.opened_as_header.len() + 1 < target_depth {
            out.push_str("<text:list><text:list-header>");
            self.opened_as_header.push(true);
        }
        out.push_str("<text:list>");
        self.opened_as_header.push(false);
        open_list_item(out, start_override);
    }
}

struct NewListSpec<'a> {
    num_id: &'a str,
    list_style_name: &'a str,
    target_depth: usize,
    start_override: Option<u32>,
}

fn close_list_item_or_header(out: &mut String, is_header: bool) {
    if is_header {
        out.push_str("</text:list-header>");
    } else {
        out.push_str("</text:list-item>");
    }
}

fn open_list_item(out: &mut String, start_override: Option<u32>) {
    if let Some(start) = start_override {
        let _ = write!(out, r#"<text:list-item text:start-value="{start}">"#);
    } else {
        out.push_str("<text:list-item>");
    }
}
