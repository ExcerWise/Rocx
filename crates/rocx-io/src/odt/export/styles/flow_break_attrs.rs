use super::*;

impl OdfParaStyleSpec {
    pub(in super::super) fn from_props(
        props: &[OoxmlProperty],
        p_borders: &[BorderEdgeWrite],
        tabs: &[OdfTabStopOut],
        theme: &ThemeCatalog,
    ) -> Self {
        let mut spec = Self::default();
        for prop in props {
            spec.apply_simple_prop(&prop.local_name, &prop.attributes, theme);
        }
        for b in p_borders {
            let idx = match b.edge {
                BorderEdgeName::Top => 0,
                BorderEdgeName::Left => 1,
                BorderEdgeName::Bottom => 2,
                BorderEdgeName::Right => 3,
                BorderEdgeName::Between | BorderEdgeName::Bar => continue,
            };
            let col = b
                .theme_color
                .as_deref()
                .and_then(|tc| {
                    theme.resolve_color_with_modifiers(
                        tc,
                        b.theme_tint.as_deref(),
                        b.theme_shade.as_deref(),
                    )
                })
                .map(|rgb| rgb.to_hex())
                .or_else(|| b.color.clone());
            spec.borders[idx] = Some(format_odf_border(&b.val, b.size_eighths_pt, col.as_deref()));
            if let Some(sp) = b.space_pt {
                spec.paddings_pt[idx] = Some(sp);
            }
        }
        spec.tab_stops.extend_from_slice(tabs);
        spec
    }

    pub(in super::super) fn merge_from(&mut self, other: &Self) {
        self.align = other.align.or(self.align);
        take_opt_clone(&mut self.line_height_attr, &other.line_height_attr);
        self.space_before_twips = other.space_before_twips.or(self.space_before_twips);
        self.space_after_twips = other.space_after_twips.or(self.space_after_twips);
        self.indent_left_twips = other.indent_left_twips.or(self.indent_left_twips);
        self.indent_right_twips = other.indent_right_twips.or(self.indent_right_twips);
        self.text_indent_twips = other.text_indent_twips.or(self.text_indent_twips);
        for i in 0..4 {
            take_opt_clone(&mut self.borders[i], &other.borders[i]);
            self.paddings_pt[i] = other.paddings_pt[i].or(self.paddings_pt[i]);
        }
        take_opt_clone(&mut self.shading, &other.shading);
        self.keep_next = other.keep_next.or(self.keep_next);
        self.keep_lines = other.keep_lines.or(self.keep_lines);
        self.break_before_page = other.break_before_page.or(self.break_before_page);
        self.break_after_page = other.break_after_page.or(self.break_after_page);
        self.widow_control = other.widow_control.or(self.widow_control);
        self.bidi = other.bidi.or(self.bidi);
        self.page_number = other.page_number.or(self.page_number);
        self.default_tab_stop_twips = other.default_tab_stop_twips.or(self.default_tab_stop_twips);
        if !other.tab_stops.is_empty() {
            self.tab_stops.clone_from(&other.tab_stops);
        }
        self.outline_lvl = other.outline_lvl.or(self.outline_lvl);
        take_opt_clone(&mut self.drop_cap, &other.drop_cap);
        self.suppress_line_numbers = other.suppress_line_numbers.or(self.suppress_line_numbers);
        self.suppress_auto_hyphens = other.suppress_auto_hyphens.or(self.suppress_auto_hyphens);
        self.hyphenation_ladder_count = other
            .hyphenation_ladder_count
            .or(self.hyphenation_ladder_count);
    }

    pub(super) fn apply_frame_pr_elem(&mut self, frame_pr: &OoxmlElement) {
        let mode = match frame_pr.wml_attr("dropCap") {
            Some("drop") => OdtDropCapMode::Dropped,
            Some("margin") => OdtDropCapMode::InMargin,
            _ => return,
        };
        let lines = parse_wml_i32(frame_pr, "lines")
            .unwrap_or(i32::from(DropCapSpec::DEFAULT_LINES))
            .clamp(
                i32::from(DropCapSpec::MIN_LINES),
                i32::from(DropCapSpec::MAX_LINES),
            ) as u8;
        let distance_twips = parse_wml_i32(frame_pr, "hSpace")
            .or_else(|| parse_wml_i32(frame_pr, "space"))
            .unwrap_or(0)
            .clamp(0, DropCapSpec::MAX_DISTANCE_TWIPS);
        let char_count = parse_wml_i32(frame_pr, "count")
            .unwrap_or(i32::from(DropCapSpec::MIN_CHARS))
            .clamp(
                i32::from(DropCapSpec::MIN_CHARS),
                i32::from(DropCapSpec::MAX_CHARS),
            ) as u8;
        self.drop_cap = Some(OdtDropCap {
            mode,
            lines,
            char_count,
            whole_word: false,
            distance_twips,
            style_name: None,
            font_family: None,
        });
    }

    pub(super) fn apply_simple_prop(
        &mut self,
        local: &str,
        attrs: &BTreeMap<String, String>,
        theme: &ThemeCatalog,
    ) {
        match local {
            "jc" => {
                if let Some(val) = attrs.get("val") {
                    self.align = ooxml_align_to_odf(val);
                }
            }
            "spacing" => self.apply_spacing_attrs(attrs),
            "ind" => self.apply_ind_attrs(attrs),
            "shd" => self.shading = resolve_shading_from_map(attrs, theme),
            "keepNext" => self.keep_next = Some(attr_on_off(attrs)),
            "keepLines" => self.keep_lines = Some(attr_on_off(attrs)),
            "pageBreakBefore" => self.break_before_page = Some(attr_on_off(attrs)),
            "widowControl" => self.widow_control = Some(attr_on_off(attrs)),
            "bidi" => self.bidi = Some(attr_on_off(attrs)),
            "suppressLineNumbers" => self.suppress_line_numbers = Some(attr_on_off(attrs)),
            "suppressAutoHyphens" => self.suppress_auto_hyphens = Some(attr_on_off(attrs)),
            "outlineLvl" => {
                if let Some(lvl) = attrs.get("val").and_then(|v| v.trim().parse::<u8>().ok()) {
                    self.outline_lvl = if lvl <= 8 { Some(lvl) } else { None };
                }
            }
            _ => {}
        }
    }

    pub(super) fn apply_spacing_attrs(&mut self, attrs: &BTreeMap<String, String>) {
        if let Some(tw) = attrs
            .get("before")
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            self.space_before_twips = Some(tw.max(0));
        } else if attrs
            .get("beforeAutospacing")
            .is_some_and(|v| str_on_off(v))
        {
            self.space_before_twips = Some(280);
        }
        if let Some(tw) = attrs
            .get("after")
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            self.space_after_twips = Some(tw.max(0));
        } else if attrs.get("afterAutospacing").is_some_and(|v| str_on_off(v)) {
            self.space_after_twips = Some(280);
        }
        if let Some(line) = attrs.get("line").and_then(|v| v.trim().parse::<i32>().ok())
            && line > 0
        {
            let rule = attrs.get("lineRule").map(String::as_str).unwrap_or("auto");
            self.line_height_attr = match rule {
                "exact" => Some(("fo:line-height", twips_to_odf_pt(line))),
                "atLeast" => Some(("style:line-height-at-least", twips_to_odf_pt(line))),
                _ => {
                    let pct = f64::from(line) * 100.0 / 240.0;
                    format_odf_length(pct, "%").map(|s| ("fo:line-height", s))
                }
            };
        }
    }

    pub(super) fn apply_ind_attrs(&mut self, attrs: &BTreeMap<String, String>) {
        if let Some(tw) = attrs
            .get("left")
            .or_else(|| attrs.get("start"))
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            self.indent_left_twips = Some(tw);
        }
        if let Some(tw) = attrs
            .get("right")
            .or_else(|| attrs.get("end"))
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            self.indent_right_twips = Some(tw);
        }
        if let Some(hanging) = attrs
            .get("hanging")
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            self.text_indent_twips = Some(-hanging.abs());
        } else if let Some(first) = attrs
            .get("firstLine")
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            self.text_indent_twips = Some(first);
        }
    }

    pub(super) fn apply_pbdr_elem(&mut self, pbdr: &OoxmlElement, theme: &ThemeCatalog) {
        for edge_el in child_elements(pbdr) {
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
            self.borders[idx] = Some(format_odf_border(val, sz, col.as_deref()));
            if let Some(sp) = parse_wml_u32(edge_el, "space") {
                self.paddings_pt[idx] = Some(sp);
            }
        }
    }

    pub(super) fn apply_tabs_elem(&mut self, tabs_el: &OoxmlElement) {
        for tab in child_elements(tabs_el) {
            if !tab.is_wml("tab") {
                continue;
            }
            let Some(pos) = parse_wml_i32(tab, "pos") else {
                continue;
            };
            let Some(raw_val) = tab.wml_attr("val") else {
                continue;
            };
            let align = match raw_val {
                "clear" => continue,
                "center" => "center",
                "right" | "end" => "right",
                "decimal" => "char",
                _ => "left",
            };
            let leader = match tab.wml_attr("leader") {
                Some("dot") => Some("dotted"),
                Some("hyphen") => Some("dash"),
                Some("underscore") => Some("solid"),
                Some("none") => Some("none"),
                _ => None,
            };
            self.tab_stops.push(OdfTabStopOut {
                pos_twips: pos,
                align,
                leader,
            });
        }
    }

    pub(in super::super) fn is_empty(&self) -> bool {
        self.align.is_none()
            && self.line_height_attr.is_none()
            && self.space_before_twips.is_none()
            && self.space_after_twips.is_none()
            && self.indent_left_twips.is_none()
            && self.indent_right_twips.is_none()
            && self.text_indent_twips.is_none()
            && self.borders.iter().all(Option::is_none)
            && self.paddings_pt.iter().all(Option::is_none)
            && self.shading.is_none()
            && self.keep_next.is_none()
            && self.keep_lines.is_none()
            && self.break_before_page.is_none()
            && self.break_after_page.is_none()
            && self.widow_control.is_none()
            && self.bidi.is_none()
            && self.page_number.is_none()
            && self.default_tab_stop_twips.is_none()
            && self.tab_stops.is_empty()
            && self.drop_cap.is_none()
            && self.suppress_line_numbers.is_none()
            && self.suppress_auto_hyphens.is_none()
            && self.hyphenation_ladder_count.is_none()
    }

    pub(in super::super) fn write_xml(
        &self,
        out: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        if self.is_empty() {
            return Ok(());
        }
        let mut attrs = String::new();
        self.write_layout_attrs(&mut attrs);
        self.write_box_attrs(&mut attrs, warnings)?;
        if attrs.is_empty() && self.tab_stops.is_empty() && self.drop_cap.is_none() {
            return Ok(());
        }
        let _ = write!(out, "<style:paragraph-properties{attrs}");
        if self.tab_stops.is_empty() && self.drop_cap.is_none() {
            out.push_str("/>");
        } else {
            out.push('>');
            if let Some(dc) = &self.drop_cap {
                write_odf_drop_cap_xml(out, dc, warnings)?;
            }
            if !self.tab_stops.is_empty() {
                out.push_str("<style:tab-stops>");
                for tab in &self.tab_stops {
                    let pos = twips_to_odf_pt(tab.pos_twips);
                    let _ = write!(
                        out,
                        r#"<style:tab-stop style:position="{pos}" style:type="{}""#,
                        tab.align
                    );
                    if let Some(leader) = tab.leader {
                        let _ = write!(out, r#" style:leader-style="{leader}""#);
                    }
                    out.push_str("/>");
                }
                out.push_str("</style:tab-stops>");
            }
            out.push_str("</style:paragraph-properties>");
        }
        Ok(())
    }

    pub(super) fn write_layout_attrs(&self, attrs: &mut String) {
        if let Some(al) = self.align {
            let _ = write!(attrs, r#" fo:text-align="{al}""#);
            if al == "justify" {
                attrs.push_str(r#" fo:text-align-last="start""#);
            }
        }
        if let Some((attr, val)) = &self.line_height_attr {
            let _ = write!(attrs, r#" {attr}="{val}""#);
        }
        if let Some(b) = self.space_before_twips {
            let _ = write!(attrs, r#" fo:margin-top="{}""#, twips_to_odf_pt(b));
        }
        if let Some(a) = self.space_after_twips {
            let _ = write!(attrs, r#" fo:margin-bottom="{}""#, twips_to_odf_pt(a));
        }
        if let Some(l) = self.indent_left_twips {
            let _ = write!(attrs, r#" fo:margin-left="{}""#, twips_to_odf_pt(l));
        }
        if let Some(r) = self.indent_right_twips {
            let _ = write!(attrs, r#" fo:margin-right="{}""#, twips_to_odf_pt(r));
        }
        if let Some(ti) = self.text_indent_twips {
            let _ = write!(attrs, r#" fo:text-indent="{}""#, twips_to_odf_pt(ti));
        }
        self.write_flow_break_attrs(attrs);
    }

    pub(super) fn write_flow_break_attrs(&self, attrs: &mut String) {
        if let Some(kn) = self.keep_next {
            let _ = write!(
                attrs,
                r#" fo:keep-with-next="{}""#,
                if kn { "always" } else { "auto" }
            );
        }
        if let Some(kl) = self.keep_lines {
            let _ = write!(
                attrs,
                r#" fo:keep-together="{}""#,
                if kl { "always" } else { "auto" }
            );
        }
        if let Some(bb) = self.break_before_page {
            let _ = write!(
                attrs,
                r#" fo:break-before="{}""#,
                if bb { "page" } else { "auto" }
            );
        }
        if let Some(ba) = self.break_after_page {
            let _ = write!(
                attrs,
                r#" fo:break-after="{}""#,
                if ba { "page" } else { "auto" }
            );
        }
        if let Some(wc) = self.widow_control {
            let val = if wc { "2" } else { "0" };
            let _ = write!(attrs, r#" fo:widows="{val}" fo:orphans="{val}""#);
        }
        if let Some(bidi) = self.bidi {
            let _ = write!(
                attrs,
                r#" style:writing-mode="{}""#,
                if bidi { "rl-tb" } else { "lr-tb" }
            );
        }
        if let Some(pn) = self.page_number {
            let _ = write!(attrs, r#" style:page-number="{}""#, pn.max(1));
        }
        if let Some(ts) = self.default_tab_stop_twips {
            let _ = write!(
                attrs,
                r#" style:tab-stop-distance="{}""#,
                twips_to_odf_pt(ts.max(0))
            );
        }
        if let Some(sup) = self.suppress_line_numbers {
            let _ = write!(attrs, r#" text:number-lines="{}""#, !sup);
        }
        if let Some(ladder) = self.hyphenation_ladder_count {
            if ladder == 0 {
                attrs.push_str(r#" fo:hyphenation-ladder-count="no-limit""#);
            } else {
                let _ = write!(attrs, r#" fo:hyphenation-ladder-count="{ladder}""#);
            }
        }
    }

    pub(super) fn write_box_attrs(
        &self,
        attrs: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        const EDGE_NAMES: [&str; 4] = ["top", "left", "bottom", "right"];
        for (idx, edge) in EDGE_NAMES.iter().enumerate() {
            if let Some(bdr) = &self.borders[idx] {
                let esc = esc_attr(bdr, warnings)?;
                let _ = write!(attrs, r#" fo:border-{edge}="{esc}""#);
            }
            if let Some(pad) = self.paddings_pt[idx] {
                let _ = write!(attrs, r#" fo:padding-{edge}="{pad}pt""#);
            }
        }
        if let Some(shd) = &self.shading
            && let Some(odf) = ooxml_color_to_odf(shd)
        {
            let _ = write!(attrs, r#" fo:background-color="{odf}""#);
        }
        Ok(())
    }
}
