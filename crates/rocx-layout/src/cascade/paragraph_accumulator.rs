use super::{
    AUTO_SPACING_PT, Arc, BTreeMap, BorderEdgeName, BorderEdgeWrite, CharUnitIndents, DocDefaults,
    LINE_UNIT_DEFAULT_PT, LineSpacingRule, MAX_BORDER_SPACE_PT, MAX_BORDER_WIDTH_PT,
    MAX_TABS_PER_LINE, OoxmlElement, OoxmlProperty, PARA_FLAG_ADJUST_RIGHT_IND,
    PARA_FLAG_AFTER_AUTOSPACING, PARA_FLAG_AUTO_SPACE_DE, PARA_FLAG_AUTO_SPACE_DN,
    PARA_FLAG_BEFORE_AUTOSPACING, PARA_FLAG_BIDI, PARA_FLAG_CONTEXTUAL_SPACING,
    PARA_FLAG_EXPLICIT_JC, PARA_FLAG_EXPLICIT_TEXT_DIRECTION,
    PARA_FLAG_INDENT_FIRST_LINE_OVERRIDES_NUM, PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM,
    PARA_FLAG_INDENT_RIGHT_OVERRIDES_NUM, PARA_FLAG_KEEP_LINES, PARA_FLAG_KEEP_NEXT,
    PARA_FLAG_KINSOKU, PARA_FLAG_MIRROR_INDENTS, PARA_FLAG_OVERFLOW_PUNCT,
    PARA_FLAG_PAGE_BREAK_BEFORE, PARA_FLAG_REDACTED, PARA_FLAG_SNAP_TO_GRID,
    PARA_FLAG_SUPPRESS_AUTO_HYPHENS, PARA_FLAG_SUPPRESS_LINE_NUMBERS, PARA_FLAG_TOP_LINE_PUNCT,
    PARA_FLAG_WIDOW_CONTROL, PARA_FLAG_WORD_WRAP, PARA_TEXT_DIRECTION_MASK,
    PARA_TEXT_DIRECTION_SHIFT, ParagraphAccumulator, ParagraphAlignment, ParagraphCompatFlags,
    ParagraphStyleExtra, ParagraphTextAlignment, ResolvedBorderEdge, ResolvedParagraphBorders,
    ResolvedParagraphStyle, ResolvedRunStyle, ResolvedTabStop, RgbColor, StyleEntry, TabEdit,
    TabStopAlignment, TableCellLayers, ThemeCatalog, Twips, clamp_pt, clamp_signed_pt,
    find_wml_child, merge_frame_pr_props, on_off_prop, on_off_str, parse_frame_pr_drop_cap,
    parse_i32, parse_nonneg_u32_attr, parse_num_pr_element, parse_p_bdr_element,
    parse_tabs_element, parse_twips_measure, resolve_line_spacing, resolve_shading_full,
    set_flag_u32,
};

impl<'a> ParagraphAccumulator<'a> {
    pub(super) fn new(theme: &'a ThemeCatalog, compat_flags: ParagraphCompatFlags) -> Self {
        Self {
            theme,
            allow_contextual_spacing: compat_flags.allow_contextual_spacing,
            fixed_paragraph_spacing: compat_flags.fixed_paragraph_spacing,
            style: ResolvedParagraphStyle::default(),
            before_lines: None,
            after_lines: None,
            line_twips: None,
            line_rule: None,
            borders: ResolvedParagraphBorders::default(),
            has_any_border: false,
            tabs_by_pos: BTreeMap::new(),
            has_num_pr: false,
            char_indents: CharUnitIndents::default(),
        }
    }

    pub(super) fn apply_doc_defaults(&mut self, defaults: &DocDefaults) {
        self.apply_props(&defaults.p_pr, false);
        self.apply_border_writes(&defaults.p_borders);
        self.apply_tabs(&defaults.tabs);
    }

    pub(super) fn apply_table_layers(&mut self, layers: &TableCellLayers) {
        self.apply_props(&layers.p_pr, false);
        self.apply_border_writes(&layers.p_borders);
    }

    pub(super) fn clear_num_indent_overrides(&mut self) {
        self.style.flags &= !(PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM
            | PARA_FLAG_INDENT_RIGHT_OVERRIDES_NUM
            | PARA_FLAG_INDENT_FIRST_LINE_OVERRIDES_NUM);
    }

    pub(super) fn suppress_numbering(&mut self) {
        self.style.num_id = None;
        self.style.ilvl = None;
        self.has_num_pr = false;
        self.style.indent_left_pt = 0.0;
        self.style.indent_first_line_pt = 0.0;
        self.style.indent_hanging_pt = 0.0;
        self.char_indents.left_chars = None;
        self.char_indents.first_line_chars = None;
        self.char_indents.hanging_chars = None;
        self.style.flags &=
            !(PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM | PARA_FLAG_INDENT_FIRST_LINE_OVERRIDES_NUM);
    }

    pub(super) fn apply_style_entry(&mut self, entry: &StyleEntry, filter_legacy_default: bool) {
        if let Some(ref num_id) = entry.num_id {
            if num_id == "0" {
                self.suppress_numbering();
            } else {
                self.style.num_id = Some(Arc::from(num_id.as_str()));
                self.style.ilvl = Some(entry.ilvl.unwrap_or(0));
                self.has_num_pr = true;
                self.clear_num_indent_overrides();
            }
        } else if let Some(ilvl) = entry.ilvl
            && self.has_num_pr
        {
            self.style.ilvl = Some(ilvl);
            self.clear_num_indent_overrides();
        }
        self.apply_props(&entry.def.p_pr, filter_legacy_default);
        self.apply_border_writes(&entry.def.p_borders);
        self.apply_tabs(&entry.tabs);
        if let Some(redact) = entry.def.redact {
            set_flag_u32(&mut self.style.flags, PARA_FLAG_REDACTED, redact);
        }
    }

    pub(super) fn apply_direct_element(
        &mut self,
        direct_p_pr: &OoxmlElement,
        props: &[OoxmlProperty],
    ) {
        if let Some(num_pr) = find_wml_child(direct_p_pr, "numPr") {
            let (num_id, ilvl) = parse_num_pr_element(num_pr);
            if let Some(id) = num_id {
                if id == "0" {
                    self.suppress_numbering();
                } else {
                    self.style.num_id = Some(Arc::from(id.as_str()));
                    self.style.ilvl = Some(ilvl.unwrap_or(0));
                    self.has_num_pr = true;
                    self.clear_num_indent_overrides();
                }
            } else if let Some(level) = ilvl
                && self.has_num_pr
            {
                self.style.ilvl = Some(level);
                self.clear_num_indent_overrides();
            }
        }
        self.apply_props(props, false);
        if let Some(pbdr) = find_wml_child(direct_p_pr, "pBdr") {
            let parsed = parse_p_bdr_element(pbdr);
            self.apply_border_writes(&parsed);
        }
        if let Some(tabs_el) = find_wml_child(direct_p_pr, "tabs") {
            let parsed = parse_tabs_element(tabs_el);
            self.apply_tabs(&parsed);
        }
    }

    pub(super) fn apply_props(&mut self, props: &[OoxmlProperty], filter_legacy_default: bool) {
        for prop in props {
            if filter_legacy_default
                && prop.local_name == "jc"
                && prop.attributes.get("val").map(String::as_str) == Some("left")
            {
                continue;
            }
            self.apply_single_p_prop(prop);
        }
    }

    pub(super) fn apply_single_p_prop(&mut self, prop: &OoxmlProperty) {
        match prop.local_name.as_str() {
            "framePr" => {
                if let Some(dc) = parse_frame_pr_drop_cap(prop) {
                    self.style.drop_cap = Some(Arc::new(dc));
                    self.style.set_frame_pr(None);
                } else {
                    if prop.attributes.get("dropCap").map(String::as_str) == Some("none") {
                        self.style.drop_cap = None;
                    }
                    let merged = merge_frame_pr_props(self.style.frame_pr(), prop);
                    self.style.set_frame_pr(merged);
                }
            }
            "jc" => {
                if let Some(val) = prop.attributes.get("val")
                    && let Some(align) = ParagraphAlignment::from_wml(val)
                {
                    self.style.alignment = align;
                    self.style.flags |= PARA_FLAG_EXPLICIT_JC;
                }
            }
            "textAlignment" => {
                if let Some(val) = prop.attributes.get("val")
                    && let Some(align) = ParagraphTextAlignment::from_wml(val)
                {
                    self.style.text_alignment = align;
                }
            }
            "textDirection" => {
                if let Some(dir) = prop
                    .attributes
                    .get("val")
                    .and_then(|v| rocx_fonts::TextDirection::parse_wml(v))
                {
                    self.style.flags = (self.style.flags & !PARA_TEXT_DIRECTION_MASK)
                        | ((u32::from(dir as u8)) << PARA_TEXT_DIRECTION_SHIFT)
                        | PARA_FLAG_EXPLICIT_TEXT_DIRECTION;
                }
            }
            "spacing" => self.apply_spacing(prop),
            "ind" => self.apply_ind(prop),
            "outlineLvl" => {
                if let Some(lvl) = parse_nonneg_u32_attr(prop, "val") {
                    self.style.outline_level = if lvl <= 8 { Some(lvl as u8) } else { None };
                }
            }
            "shd" => {
                let (color, pattern) = resolve_shading_full(&prop.attributes, Some(self.theme));
                self.style.shading_color = color;
                self.style.shading_pattern = pattern;
            }
            _ => self.apply_p_flag_prop(prop),
        }
    }

    pub(super) fn apply_p_flag_prop(&mut self, prop: &OoxmlProperty) {
        let bit = match prop.local_name.as_str() {
            "keepNext" => PARA_FLAG_KEEP_NEXT,
            "keepLines" => PARA_FLAG_KEEP_LINES,
            "widowControl" => PARA_FLAG_WIDOW_CONTROL,
            "pageBreakBefore" => PARA_FLAG_PAGE_BREAK_BEFORE,
            "contextualSpacing" => PARA_FLAG_CONTEXTUAL_SPACING,
            "bidi" => PARA_FLAG_BIDI,
            "kinsoku" => PARA_FLAG_KINSOKU,
            "overflowPunct" => PARA_FLAG_OVERFLOW_PUNCT,
            "wordWrap" => PARA_FLAG_WORD_WRAP,
            "autoSpaceDN" => PARA_FLAG_AUTO_SPACE_DN,
            "autoSpaceDE" => PARA_FLAG_AUTO_SPACE_DE,
            "suppressAutoHyphens" => PARA_FLAG_SUPPRESS_AUTO_HYPHENS,
            "mirrorIndents" => PARA_FLAG_MIRROR_INDENTS,
            "snapToGrid" => PARA_FLAG_SNAP_TO_GRID,
            "suppressLineNumbers" => PARA_FLAG_SUPPRESS_LINE_NUMBERS,
            "topLinePunct" => PARA_FLAG_TOP_LINE_PUNCT,
            "adjustRightInd" => PARA_FLAG_ADJUST_RIGHT_IND,
            _ => return,
        };
        set_flag_u32(&mut self.style.flags, bit, on_off_prop(prop));
    }

    pub(super) fn apply_spacing(&mut self, prop: &OoxmlProperty) {
        let attrs = &prop.attributes;
        if let Some(raw) = attrs.get("before")
            && let Some(tw) = parse_twips_measure(raw)
        {
            self.style.space_before_pt = clamp_pt(Twips(tw).to_points().value());
            self.before_lines = None;
        }
        if let Some(raw) = attrs.get("after")
            && let Some(tw) = parse_twips_measure(raw)
        {
            self.style.space_after_pt = clamp_pt(Twips(tw).to_points().value());
            self.after_lines = None;
        }
        if let Some(raw) = attrs.get("beforeLines") {
            self.before_lines = parse_i32(raw);
        }
        if let Some(raw) = attrs.get("afterLines") {
            self.after_lines = parse_i32(raw);
        }
        if let Some(raw) = attrs.get("beforeAutospacing") {
            set_flag_u32(
                &mut self.style.flags,
                PARA_FLAG_BEFORE_AUTOSPACING,
                on_off_str(raw),
            );
        }
        if let Some(raw) = attrs.get("afterAutospacing") {
            set_flag_u32(
                &mut self.style.flags,
                PARA_FLAG_AFTER_AUTOSPACING,
                on_off_str(raw),
            );
        }
        if let Some(raw) = attrs.get("lineRule") {
            match raw.as_str() {
                "auto" => self.line_rule = Some(LineSpacingRule::Auto),
                "exact" => self.line_rule = Some(LineSpacingRule::Exact),
                "atLeast" => self.line_rule = Some(LineSpacingRule::AtLeast),
                _ => {}
            }
        }
        if let Some(raw) = attrs.get("line")
            && let Some(tw) = parse_twips_measure(raw)
        {
            self.line_twips = Some(tw);
        }
    }

    pub(super) fn apply_ind(&mut self, prop: &OoxmlProperty) {
        let attrs = &prop.attributes;
        let has_left_tw = attrs.contains_key("left") || attrs.contains_key("start");
        let left_chars = attrs
            .get("leftChars")
            .or_else(|| attrs.get("startChars"))
            .and_then(|r| parse_i32(r))
            .map(|c| c.clamp(-50_000, 50_000));
        if let Some(raw) = attrs.get("left").or_else(|| attrs.get("start"))
            && let Some(tw) = parse_twips_measure(raw)
        {
            self.style.indent_left_pt = clamp_signed_pt(Twips(tw).to_points().value());
            self.style.flags |= PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM;
            if left_chars.is_none() {
                self.char_indents.left_chars = None;
            }
        }
        if let Some(lc) = left_chars {
            self.char_indents.left_chars = Some(lc);
            self.style.flags |= PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM;
        } else if has_left_tw {
            self.char_indents.left_chars = None;
        }

        let has_right_tw = attrs.contains_key("right") || attrs.contains_key("end");
        let right_chars = attrs
            .get("rightChars")
            .or_else(|| attrs.get("endChars"))
            .and_then(|r| parse_i32(r))
            .map(|c| c.clamp(-50_000, 50_000));
        if let Some(raw) = attrs.get("right").or_else(|| attrs.get("end"))
            && let Some(tw) = parse_twips_measure(raw)
        {
            self.style.indent_right_pt = clamp_signed_pt(Twips(tw).to_points().value());
            self.style.flags |= PARA_FLAG_INDENT_RIGHT_OVERRIDES_NUM;
            if right_chars.is_none() {
                self.char_indents.right_chars = None;
            }
        }
        if let Some(rc) = right_chars {
            self.char_indents.right_chars = Some(rc);
            self.style.flags |= PARA_FLAG_INDENT_RIGHT_OVERRIDES_NUM;
        } else if has_right_tw {
            self.char_indents.right_chars = None;
        }

        if attrs.contains_key("hanging")
            || attrs.contains_key("firstLine")
            || attrs.contains_key("hangingChars")
            || attrs.contains_key("firstLineChars")
        {
            let hanging = attrs
                .get("hanging")
                .and_then(|r| parse_twips_measure(r))
                .map(|tw| clamp_pt(Twips(tw).to_points().value()))
                .unwrap_or(0.0);
            let first_line = attrs
                .get("firstLine")
                .and_then(|r| parse_twips_measure(r))
                .map(|tw| clamp_signed_pt(Twips(tw).to_points().value()))
                .unwrap_or(0.0);
            self.style.indent_hanging_pt = hanging;
            self.style.indent_first_line_pt = first_line;
            self.char_indents.hanging_chars = attrs
                .get("hangingChars")
                .and_then(|r| parse_i32(r))
                .map(|c| c.clamp(0, 50_000));
            self.char_indents.first_line_chars = attrs
                .get("firstLineChars")
                .and_then(|r| parse_i32(r))
                .map(|c| c.clamp(-50_000, 50_000));
            self.style.flags |= PARA_FLAG_INDENT_FIRST_LINE_OVERRIDES_NUM;
        }
    }

    pub(super) fn apply_border_writes(&mut self, writes: &[BorderEdgeWrite]) {
        for w in writes {
            let resolved = if matches!(w.val.as_str(), "nil" | "none") {
                w.space_pt.filter(|&s| s > 0).map(|s| ResolvedBorderEdge {
                    val: Arc::from("none"),
                    color: None,
                    width_pt: 0.0,
                    space_pt: f64::from(s).clamp(0.0, MAX_BORDER_SPACE_PT),
                    shadow: false,
                })
            } else {
                let color = w
                    .theme_color
                    .as_deref()
                    .and_then(|tc| {
                        self.theme.resolve_color_with_modifiers(
                            tc,
                            w.theme_tint.as_deref(),
                            w.theme_shade.as_deref(),
                        )
                    })
                    .or_else(|| w.color.as_deref().and_then(RgbColor::from_hex));
                Some(ResolvedBorderEdge {
                    val: Arc::from(w.val.as_str()),
                    color,
                    width_pt: w.size_eighths_pt.map_or(0.5, |e| {
                        (f64::from(e) / 8.0).clamp(0.5, MAX_BORDER_WIDTH_PT)
                    }),
                    space_pt: w
                        .space_pt
                        .map_or(0.0, |s| f64::from(s).clamp(0.0, MAX_BORDER_SPACE_PT)),
                    shadow: w.shadow.unwrap_or(false),
                })
            };
            self.has_any_border = true;
            match w.edge {
                BorderEdgeName::Top => self.borders.top = resolved,
                BorderEdgeName::Left => self.borders.left = resolved,
                BorderEdgeName::Bottom => self.borders.bottom = resolved,
                BorderEdgeName::Right => self.borders.right = resolved,
                BorderEdgeName::Between => self.borders.between = resolved,
                BorderEdgeName::Bar => self.borders.bar = resolved,
            }
        }
    }

    pub(super) fn apply_tabs(&mut self, tabs: &[TabEdit]) {
        for tab in tabs {
            if tab.alignment == TabStopAlignment::Clear {
                self.tabs_by_pos.remove(&tab.position_twips);
            } else if self.tabs_by_pos.len() < MAX_TABS_PER_LINE
                || self.tabs_by_pos.contains_key(&tab.position_twips)
            {
                self.tabs_by_pos.insert(
                    tab.position_twips,
                    ResolvedTabStop {
                        position_pt: Twips(tab.position_twips).to_points().value(),
                        alignment: tab.alignment,
                        leader: tab.leader,
                    },
                );
            }
        }
    }

    pub(super) fn finish(
        mut self,
        style_id: Option<Arc<str>>,
        default_run_style: ResolvedRunStyle,
        mark_run_style: Option<Arc<ResolvedRunStyle>>,
    ) -> ResolvedParagraphStyle {
        if let Some(lines) = self.before_lines {
            self.style.space_before_pt = clamp_pt(f64::from(lines) * LINE_UNIT_DEFAULT_PT / 100.0);
        }
        if let Some(lines) = self.after_lines {
            self.style.space_after_pt = clamp_pt(f64::from(lines) * LINE_UNIT_DEFAULT_PT / 100.0);
        }
        if !self.fixed_paragraph_spacing {
            if (self.style.flags & PARA_FLAG_BEFORE_AUTOSPACING) != 0 {
                self.style.space_before_pt = AUTO_SPACING_PT;
            }
            if (self.style.flags & PARA_FLAG_AFTER_AUTOSPACING) != 0 {
                self.style.space_after_pt = AUTO_SPACING_PT;
            }
        }
        self.style.line_spacing = resolve_line_spacing(self.line_twips, self.line_rule);
        if !self.allow_contextual_spacing {
            self.style.flags &= !PARA_FLAG_CONTEXTUAL_SPACING;
        }
        self.style.style_id = style_id;
        self.style.default_run_style = default_run_style;
        if let Some(mrs) = mark_run_style {
            let extra = Arc::make_mut(
                self.style
                    .extra
                    .get_or_insert_with(|| Arc::new(ParagraphStyleExtra::default())),
            );
            extra.mark_run_style = Some((*mrs).clone());
        }
        if !self.char_indents.is_empty() {
            let extra = Arc::make_mut(
                self.style
                    .extra
                    .get_or_insert_with(|| Arc::new(ParagraphStyleExtra::default())),
            );
            extra.char_indents = Some(self.char_indents);
            let fallback_unit = f64::from(self.style.default_run_style.font_size_pt.max(1.0));
            self.style.apply_char_unit_indents(fallback_unit);
        }
        if self.has_any_border {
            self.style.borders = Some(Arc::new(self.borders));
        }
        if !self.tabs_by_pos.is_empty() {
            let stops: Vec<ResolvedTabStop> = self.tabs_by_pos.into_values().collect();
            self.style.tab_stops = Arc::from(stops);
        }
        self.style
    }
}
