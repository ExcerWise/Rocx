use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSetupDialogState {
    pub preset: String,
    pub orientation: String,
    pub width_in_text: String,
    pub height_in_text: String,
    pub margin_top_in_text: String,
    pub margin_bottom_in_text: String,
    pub margin_left_in_text: String,
    pub margin_right_in_text: String,
    pub mirror_margins: bool,
    pub gutter_text: String,
    pub rtl_gutter: bool,
    pub vertical_align: String,
    pub columns_count_text: String,
    pub columns_space_text: String,
    pub columns_separator: bool,
    pub measurement_system: MeasurementSystem,
    pub validation_error: Option<String>,
}

impl Default for PageSetupDialogState {
    fn default() -> Self {
        Self {
            preset: "letter".to_owned(),
            orientation: "portrait".to_owned(),
            width_in_text: "21.59 cm".to_owned(),
            height_in_text: "27.94 cm".to_owned(),
            margin_top_in_text: "2.54 cm".to_owned(),
            margin_bottom_in_text: "2.54 cm".to_owned(),
            margin_left_in_text: "2.54 cm".to_owned(),
            margin_right_in_text: "2.54 cm".to_owned(),
            mirror_margins: false,
            gutter_text: "0.00 cm".to_owned(),
            rtl_gutter: false,
            vertical_align: "top".to_owned(),
            columns_count_text: "1".to_owned(),
            columns_space_text: "1.27 cm".to_owned(),
            columns_separator: false,
            measurement_system: MeasurementSystem::Metric,
            validation_error: None,
        }
    }
}

impl PageSetupDialogState {
    /// Returns the default page size/margin unit (`cm` for Metric, `in` for Imperial).
    #[must_use]
    pub const fn unit(&self) -> LengthUnit {
        self.measurement_system.default_length_unit()
    }

    #[must_use]
    pub fn default_for_lang(lang_tag: &str, measurement_system: MeasurementSystem) -> Self {
        let unit = measurement_system.default_length_unit();
        let (w_tw, h_tw) = default_page_size_twips_for_lang(lang_tag);
        let preset = default_paper_format_id_for_lang(lang_tag).to_owned();
        Self {
            preset,
            orientation: "portrait".to_owned(),
            width_in_text: format_length(f64::from(w_tw) / TWIPS_PER_PT, unit),
            height_in_text: format_length(f64::from(h_tw) / TWIPS_PER_PT, unit),
            margin_top_in_text: format_length(72.0, unit),
            margin_bottom_in_text: format_length(72.0, unit),
            margin_left_in_text: format_length(72.0, unit),
            margin_right_in_text: format_length(72.0, unit),
            mirror_margins: false,
            gutter_text: format_length(0.0, unit),
            rtl_gutter: false,
            vertical_align: "top".to_owned(),
            columns_count_text: "1".to_owned(),
            columns_space_text: format_length(36.0, unit),
            columns_separator: false,
            measurement_system,
            validation_error: None,
        }
    }

    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self::from_session_with_system(session, MeasurementSystem::from_locale(session.locale()))
    }

    #[must_use]
    pub fn from_session_with_system(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Self {
        let unit = measurement_system.default_length_unit();
        let pkg = session.package();
        let mirror_margins = settings_part_id(pkg)
            .and_then(|sid| pkg.part(&sid))
            .and_then(|part| find_wml_child(&part.root, "mirrorMargins"))
            .is_some_and(|el| !matches!(el.wml_attr("val"), Some("0" | "false" | "off")));
        let proofing_lang = resolve_caret_formatting(session).proofing_lang;
        let lang_tag = proofing_lang
            .as_deref()
            .unwrap_or_else(|| session.locale().bcp47_tag());
        let mut out = Self::default_for_lang(lang_tag, measurement_system);
        out.mirror_margins = mirror_margins;
        let sect = find_body_sect_pr(&pkg.main_part().root);
        let Some(sect_el) = sect else {
            return out;
        };
        if let Some(pg_sz) = find_wml_child(sect_el, "pgSz") {
            let (def_w_tw, def_h_tw) = default_page_size_twips_for_lang(lang_tag);
            let w_tw = parse_attr_i32(pg_sz, "w").unwrap_or(def_w_tw as i32);
            let h_tw = parse_attr_i32(pg_sz, "h").unwrap_or(def_h_tw as i32);
            let orient = pg_sz.wml_attr("orient").unwrap_or("portrait");
            out.orientation = if orient == "landscape" || w_tw > h_tw {
                "landscape".to_owned()
            } else {
                "portrait".to_owned()
            };
            out.width_in_text = format_length(f64::from(w_tw) / TWIPS_PER_PT, unit);
            out.height_in_text = format_length(f64::from(h_tw) / TWIPS_PER_PT, unit);
            out.preset = detect_paper_format_id(w_tw, h_tw).to_owned();
        }
        if let Some(pg_mar) = find_wml_child(sect_el, "pgMar") {
            let top = parse_attr_i32(pg_mar, "top").unwrap_or(1_440);
            let bottom = parse_attr_i32(pg_mar, "bottom").unwrap_or(1_440);
            let left = parse_attr_i32(pg_mar, "left").unwrap_or(1_440);
            let right = parse_attr_i32(pg_mar, "right").unwrap_or(1_440);
            let gutter = parse_attr_i32(pg_mar, "gutter").unwrap_or(0).max(0);
            out.margin_top_in_text = format_length(f64::from(top) / TWIPS_PER_PT, unit);
            out.margin_bottom_in_text = format_length(f64::from(bottom) / TWIPS_PER_PT, unit);
            out.margin_left_in_text = format_length(f64::from(left) / TWIPS_PER_PT, unit);
            out.margin_right_in_text = format_length(f64::from(right) / TWIPS_PER_PT, unit);
            out.gutter_text = format_length(f64::from(gutter) / TWIPS_PER_PT, unit);
        }
        out.rtl_gutter = find_wml_child(sect_el, "rtlGutter")
            .is_some_and(|el| !matches!(el.wml_attr("val"), Some("0" | "false" | "off")));
        if let Some(valign) = find_wml_child(sect_el, "vAlign").and_then(|e| e.wml_attr("val")) {
            out.vertical_align = match valign {
                "center" | "both" | "bottom" => valign.to_owned(),
                _ => "top".to_owned(),
            };
        }
        if let Some(cols) = find_wml_child(sect_el, "cols") {
            let count = parse_attr_i32(cols, "num").unwrap_or(1).clamp(1, 45);
            let space_tw = parse_attr_i32(cols, "space").unwrap_or(720).max(0);
            out.columns_count_text = count.to_string();
            out.columns_space_text = format_length(f64::from(space_tw) / TWIPS_PER_PT, unit);
            out.columns_separator = cols
                .wml_attr("sep")
                .is_some_and(|v| !matches!(v, "0" | "false" | "off"));
        }
        out
    }

    pub fn select_preset(&mut self, preset: &str) {
        self.preset = preset.to_owned();
        let Some(spec) = paper_format_by_id(preset) else {
            return;
        };
        let (pw_tw, ph_tw) = if self.orientation == "landscape" {
            (spec.height_twips, spec.width_twips)
        } else {
            (spec.width_twips, spec.height_twips)
        };
        let unit = self.unit();
        self.width_in_text = format_length(f64::from(pw_tw) / TWIPS_PER_PT, unit);
        self.height_in_text = format_length(f64::from(ph_tw) / TWIPS_PER_PT, unit);
    }

    pub fn select_orientation(&mut self, orientation: &str) {
        if self.orientation == orientation {
            return;
        }
        self.orientation = orientation.to_owned();
        std::mem::swap(&mut self.width_in_text, &mut self.height_in_text);
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let unit = self.unit();
        let w_pt = parse_bounded_length_pt(&self.width_in_text, unit, 72.0, 1584.0, cat)?;
        let h_pt = parse_bounded_length_pt(&self.height_in_text, unit, 72.0, 1584.0, cat)?;
        let m_top_pt = parse_bounded_length_pt(&self.margin_top_in_text, unit, 0.0, 720.0, cat)?;
        let m_bot_pt = parse_bounded_length_pt(&self.margin_bottom_in_text, unit, 0.0, 720.0, cat)?;
        let m_left_pt = parse_bounded_length_pt(&self.margin_left_in_text, unit, 0.0, 720.0, cat)?;
        let m_right_pt =
            parse_bounded_length_pt(&self.margin_right_in_text, unit, 0.0, 720.0, cat)?;
        let gutter_pt = parse_bounded_length_pt(&self.gutter_text, unit, 0.0, 720.0, cat)?;
        let col_count = parse_bounded_usize(&self.columns_count_text, 1, 45, cat)?;
        let col_space_pt =
            parse_bounded_length_pt(&self.columns_space_text, unit, 0.0, 720.0, cat)?;
        let (mut w_tw, mut h_tw) = (
            (w_pt * TWIPS_PER_PT).round() as i32,
            (h_pt * TWIPS_PER_PT).round() as i32,
        );
        if (self.orientation == "landscape" && w_tw < h_tw)
            || (self.orientation == "portrait" && w_tw > h_tw)
        {
            std::mem::swap(&mut w_tw, &mut h_tw);
        }
        Ok(vec![cmd_req(
            "section.pageSetupExtended",
            json!({
                "pageWidthTwips": w_tw,
                "pageHeightTwips": h_tw,
                "orientation": self.orientation,
                "marginTopTwips": (m_top_pt * TWIPS_PER_PT).round() as i32,
                "marginBottomTwips": (m_bot_pt * TWIPS_PER_PT).round() as i32,
                "marginLeftTwips": (m_left_pt * TWIPS_PER_PT).round() as i32,
                "marginRightTwips": (m_right_pt * TWIPS_PER_PT).round() as i32,
                "gutterTwips": (gutter_pt * TWIPS_PER_PT).round() as i32,
                "rtlGutter": self.rtl_gutter,
                "mirrorMargins": self.mirror_margins,
                "verticalAlign": self.vertical_align,
                "columns": {
                    "count": col_count,
                    "spaceTwips": (col_space_pt * TWIPS_PER_PT).round() as i32,
                    "equalWidth": true,
                    "separator": self.columns_separator,
                },
            }),
        )])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageBordersDialogState {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
    pub border_style: String,
    pub width_eighths_pt: u32,
    pub space_pt_text: String,
    pub color_hex: String,
    pub offset_from: String,
    pub display: String,
    pub z_order: String,
    pub validation_error: Option<String>,
}

impl Default for PageBordersDialogState {
    fn default() -> Self {
        Self {
            top: false,
            bottom: false,
            left: false,
            right: false,
            border_style: "single".to_owned(),
            width_eighths_pt: 6,
            space_pt_text: "24 pt".to_owned(),
            color_hex: "000000".to_owned(),
            offset_from: "page".to_owned(),
            display: "allPages".to_owned(),
            z_order: "front".to_owned(),
            validation_error: None,
        }
    }
}

impl PageBordersDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut out = Self::default();
        let Some(sect_el) = find_body_sect_pr(&session.package().main_part().root) else {
            return out;
        };
        let Some(pg_bdr) = find_wml_child(sect_el, "pgBorders") else {
            return out;
        };
        if let Some(off) = pg_bdr.wml_attr("offsetFrom")
            && (off == "page" || off == "text")
        {
            out.offset_from = off.to_owned();
        }
        if let Some(disp) = pg_bdr.wml_attr("display")
            && matches!(disp, "allPages" | "firstPage" | "notFirstPage")
        {
            out.display = disp.to_owned();
        }
        if let Some(zo) = pg_bdr.wml_attr("zOrder")
            && (zo == "front" || zo == "back")
        {
            out.z_order = zo.to_owned();
        }
        let mut sample: Option<&OoxmlElement> = None;
        for (edge_name, slot) in [
            ("top", &mut out.top),
            ("bottom", &mut out.bottom),
            ("left", &mut out.left),
            ("right", &mut out.right),
        ] {
            if let Some(edge) = find_wml_child(pg_bdr, edge_name)
                && !matches!(edge.wml_attr("val"), Some("none" | "nil"))
            {
                *slot = true;
                if sample.is_none() {
                    sample = Some(edge);
                }
            }
        }
        if let Some(edge) = sample {
            if let Some(val) = edge.wml_attr("val")
                && !matches!(val, "none" | "nil")
            {
                out.border_style = val.to_owned();
            }
            if let Some(sz) = parse_attr_i32(edge, "sz") {
                out.width_eighths_pt = sz.clamp(1, 255) as u32;
            }
            if let Some(sp) = parse_attr_i32(edge, "space") {
                out.space_pt_text = format!("{} pt", sp.clamp(0, 31));
            }
            if let Some(color) = edge.wml_attr("color") {
                let cleaned = color.trim().strip_prefix('#').unwrap_or(color.trim());
                if !cleaned.is_empty() {
                    out.color_hex = if cleaned.eq_ignore_ascii_case("auto") {
                        "auto".to_owned()
                    } else {
                        cleaned.to_ascii_uppercase()
                    };
                }
            }
        }
        out
    }

    pub fn apply_preset(&mut self, preset: &str) {
        match preset {
            "none" => {
                self.top = false;
                self.bottom = false;
                self.left = false;
                self.right = false;
            }
            "box" => {
                self.top = true;
                self.bottom = true;
                self.left = true;
                self.right = true;
                self.z_order = "front".to_owned();
            }
            "shadow" => {
                self.top = true;
                self.bottom = true;
                self.left = true;
                self.right = true;
                self.width_eighths_pt = self.width_eighths_pt.max(12);
                self.z_order = "back".to_owned();
            }
            _ => {}
        }
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let color =
            normalize_hex_or_auto(&self.color_hex, true, cat)?.unwrap_or_else(|| "auto".to_owned());
        let space_pt = parse_bounded_length_pt(&self.space_pt_text, LengthUnit::Pt, 0.0, 31.0, cat)?
            .round() as u32;
        let mut edges = Vec::new();
        for (name, enabled) in [
            ("top", self.top),
            ("left", self.left),
            ("bottom", self.bottom),
            ("right", self.right),
        ] {
            if enabled {
                edges.push(json!({
                    "edge": name,
                    "val": self.border_style,
                    "sizeEighthsPt": self.width_eighths_pt,
                    "spacePt": space_pt,
                    "color": color,
                }));
            }
        }
        Ok(vec![cmd_req(
            "section.pageBorders",
            json!({
                "offsetFrom": self.offset_from,
                "display": self.display,
                "zOrder": self.z_order,
                "edges": edges,
            }),
        )])
    }
}
