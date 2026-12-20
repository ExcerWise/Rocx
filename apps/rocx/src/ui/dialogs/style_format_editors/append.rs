use super::*;

impl StyleFormatDraft {
    /// Initializes deep formatting draft from an existing `StyleDefinition` (for `ModifyStyle`) or blank (for `NewStyle`).
    #[must_use]
    pub fn from_style_def(
        def: Option<&StyleDefinition>,
        session: &EditorSession,
        target_style_id: Option<&str>,
    ) -> Self {
        let meas = MeasurementSystem::from_locale(session.locale());
        let unit = meas.default_length_unit();
        let installed_languages: Vec<String> = session
            .proof()
            .list_dictionary_packs()
            .into_iter()
            .map(|p| p.language)
            .collect();
        let available_defs: Vec<(String, String)> = list_numbering_definitions(session.package())
            .into_iter()
            .map(|d| {
                let label = format!("List #{}", d.num_id);
                (d.num_id, label)
            })
            .collect();
        let all_styles = rocx_store::list_styles(session.package());
        let doc_style_shortcuts: Vec<(String, String, ShortcutKeyChord)> = session
            .style_shortcuts()
            .into_iter()
            .map(|(sid, chord)| {
                let name = all_styles
                    .iter()
                    .find(|s| s.style_id == sid)
                    .map_or_else(|| sid.clone(), |s| s.name.clone());
                (sid, name, chord)
            })
            .collect();
        let own_shortcut = target_style_id.and_then(|sid| {
            doc_style_shortcuts
                .iter()
                .find(|(id, _, _)| id == sid)
                .map(|(_, _, c)| *c)
        });

        let Some(def) = def else {
            return Self {
                tab_pos_text: format_length(36.0, unit),
                measurement_system: meas,
                language: StyleLanguageDraft {
                    installed_languages,
                    ..StyleLanguageDraft::default()
                },
                numbering: StyleNumberingDraft {
                    existing_num_id: available_defs
                        .first()
                        .map(|(id, _)| id.clone())
                        .unwrap_or_default(),
                    available_defs,
                    ..StyleNumberingDraft::default()
                },
                shortcut: StyleShortcutDraft {
                    shortcut: None,
                    pending_chord: None,
                    capturing: false,
                    dirty: false,
                    doc_style_shortcuts,
                },
                ..Self::default()
            };
        };

        let mut language = StyleLanguageDraft {
            installed_languages,
            no_proof: prop_toggle_on(&def.r_pr, "noProof"),
            ..StyleLanguageDraft::default()
        };
        if let Some(l) = find_prop(&def.r_pr, "lang") {
            language.lang = l.attributes.get("val").cloned().unwrap_or_default();
            language.east_asia = l.attributes.get("eastAsia").cloned().unwrap_or_default();
            language.bidi = l.attributes.get("bidi").cloned().unwrap_or_default();
        }

        let mut numbering = StyleNumberingDraft {
            existing_num_id: available_defs
                .first()
                .map(|(id, _)| id.clone())
                .unwrap_or_default(),
            available_defs,
            ..StyleNumberingDraft::default()
        };
        if let Some(np) = &def.p_num_pr {
            numbering.ilvl = np.ilvl.min(8);
            if np.num_id == "0" {
                numbering.mode = StyleNumberingMode::Remove;
            } else {
                numbering.mode = StyleNumberingMode::Existing;
                numbering.existing_num_id = np.num_id.clone();
            }
        }

        let tabs = def
            .p_tabs
            .iter()
            .map(|t| StyleTabStopItem {
                position_twips: t.position_twips,
                alignment: t.alignment,
                leader: t.leader,
            })
            .collect();

        Self {
            base_r_pr: def.r_pr.clone(),
            base_p_pr: def.p_pr.clone(),
            font: StyleFontExtDraft {
                typography: def.typography.clone(),
                ..parse_font_ext_from_r_pr(&def.r_pr)
            },
            para: parse_para_ext_from_p_pr(&def.p_pr),
            tabs,
            tabs_dirty: false,
            tab_pos_text: format_length(36.0, unit),
            tab_alignment: "left".to_owned(),
            tab_leader: "none".to_owned(),
            tab_selected_idx: None,
            measurement_system: meas,
            borders: parse_borders_from_def(def),
            language,
            frame: StyleFrameDraft::from_prop(find_prop(&def.p_pr, "framePr")),
            numbering,
            shortcut: StyleShortcutDraft {
                shortcut: own_shortcut,
                pending_chord: own_shortcut,
                capturing: false,
                dirty: false,
                doc_style_shortcuts,
            },
        }
    }

    /// Rebuilds `<w:rPr>` non-destructively: retains unknown/untouched properties while applying
    /// quick-bar + Font + Language + Character Border/Shading properties.
    pub fn build_r_pr(
        &self,
        input: StyleRunPropInput<'_>,
        cat: &Catalog,
    ) -> Result<Vec<OoxmlProperty>, String> {
        let StyleRunPropInput {
            kind,
            font_family,
            font_size_pt,
            bold,
            italic,
            color_hex,
        } = input;
        const MANAGED_RPR: &[&str] = &[
            "rFonts",
            "sz",
            "szCs",
            "b",
            "bCs",
            "i",
            "iCs",
            "color",
            "u",
            "strike",
            "dstrike",
            "caps",
            "smallCaps",
            "vertAlign",
            "vanish",
            "highlight",
            "spacing",
            "w",
            "position",
            "kern",
            "lang",
            "noProof",
        ];
        let mut props: Vec<OoxmlProperty> = self
            .base_r_pr
            .iter()
            .filter(|p| {
                !MANAGED_RPR.contains(&p.local_name.as_str())
                    && !(kind == StyleKind::Character
                        && matches!(p.local_name.as_str(), "bdr" | "shd"))
            })
            .cloned()
            .collect();

        let fam = font_family.trim();
        if !fam.is_empty() {
            props.push(OoxmlProperty::with_attrs(
                "rFonts",
                [
                    ("ascii", fam),
                    ("hAnsi", fam),
                    ("cs", fam),
                    ("eastAsia", fam),
                ],
            ));
        }
        let size_pt = parse_bounded_length_pt(font_size_pt, LengthUnit::Pt, 1.0, 1638.0, cat)?;
        let hp_str = ((size_pt * 2.0).round() as u32).to_string();
        props.push(OoxmlProperty::val("sz", &hp_str));
        props.push(OoxmlProperty::val("szCs", &hp_str));
        if bold {
            props.push(OoxmlProperty::flag("b"));
        } else if self.base_r_pr.iter().any(|p| p.local_name == "b") {
            props.push(OoxmlProperty::val("b", "0"));
        }
        if italic {
            props.push(OoxmlProperty::flag("i"));
        } else if self.base_r_pr.iter().any(|p| p.local_name == "i") {
            props.push(OoxmlProperty::val("i", "0"));
        }
        if let Some(hex) = normalize_hex_or_auto(color_hex, true, cat)? {
            props.push(OoxmlProperty::val("color", &hex));
        }
        self.append_font_ext_props(&mut props, cat)?;
        self.append_language_props(&mut props);
        if kind == StyleKind::Character {
            self.append_character_border_shading(&mut props, cat)?;
        }
        Ok(props)
    }

    pub(super) fn append_font_ext_props(
        &self,
        props: &mut Vec<OoxmlProperty>,
        cat: &Catalog,
    ) -> Result<(), String> {
        let f = &self.font;
        if f.underline != "none" {
            let ul_col = normalize_hex_or_auto(&f.underline_color, true, cat)?;
            let mut attrs = vec![("val", f.underline.as_str())];
            let col_owned;
            if let Some(c) = ul_col
                && c != "auto"
            {
                col_owned = c;
                attrs.push(("color", col_owned.as_str()));
            }
            props.push(OoxmlProperty::with_attrs("u", attrs));
        }
        if f.strike {
            props.push(OoxmlProperty::flag("strike"));
        }
        if f.double_strike {
            props.push(OoxmlProperty::flag("dstrike"));
        }
        if f.caps {
            props.push(OoxmlProperty::flag("caps"));
        } else if f.small_caps {
            props.push(OoxmlProperty::flag("smallCaps"));
        }
        if f.superscript {
            props.push(OoxmlProperty::val("vertAlign", "superscript"));
        } else if f.subscript {
            props.push(OoxmlProperty::val("vertAlign", "subscript"));
        }
        if f.hidden {
            props.push(OoxmlProperty::flag("vanish"));
        }
        if f.highlight != "none" && !f.highlight.trim().is_empty() {
            props.push(OoxmlProperty::val("highlight", f.highlight.trim()));
        }
        let sp_pt = parse_bounded_length_pt(&f.spacing_pt, LengthUnit::Pt, -1584.0, 1584.0, cat)?;
        let sp_tw = (sp_pt * 20.0).round() as i32;
        if sp_tw != 0 {
            let s = sp_tw.to_string();
            props.push(OoxmlProperty::val("spacing", &s));
        }
        let scale = parse_bounded_usize(&f.scale_pct, 1, 600, cat)?;
        if scale != 100 {
            let s = scale.to_string();
            props.push(OoxmlProperty::val("w", &s));
        }
        let pos_pt = parse_bounded_length_pt(&f.position_pt, LengthUnit::Pt, -1584.0, 1584.0, cat)?;
        let pos_hp = (pos_pt * 2.0).round() as i32;
        if pos_hp != 0 {
            let s = pos_hp.to_string();
            props.push(OoxmlProperty::val("position", &s));
        }
        let kern_pt = parse_bounded_length_pt(&f.kern_pt, LengthUnit::Pt, 0.0, 1638.0, cat)?;
        let kern_hp = (kern_pt * 2.0).round() as i32;
        if kern_hp > 0 {
            let s = kern_hp.to_string();
            props.push(OoxmlProperty::val("kern", &s));
        }
        Ok(())
    }

    pub(super) fn append_language_props(&self, props: &mut Vec<OoxmlProperty>) {
        let mut attrs: Vec<(&str, &str)> = Vec::new();
        if !self.language.lang.trim().is_empty() {
            attrs.push(("val", self.language.lang.trim()));
        }
        if !self.language.east_asia.trim().is_empty() {
            attrs.push(("eastAsia", self.language.east_asia.trim()));
        }
        if !self.language.bidi.trim().is_empty() {
            attrs.push(("bidi", self.language.bidi.trim()));
        }
        if !attrs.is_empty() {
            props.push(OoxmlProperty::with_attrs("lang", attrs));
        }
        if self.language.no_proof {
            props.push(OoxmlProperty::flag("noProof"));
        }
    }

    pub(super) fn append_character_border_shading(
        &self,
        props: &mut Vec<OoxmlProperty>,
        cat: &Catalog,
    ) -> Result<(), String> {
        if let Some(edge) = &self.borders.char_border {
            let sz = edge.size_eighths_pt.to_string();
            let sp = edge.space_pt.to_string();
            props.push(OoxmlProperty::with_attrs(
                "bdr",
                [
                    ("val", edge.val.as_str()),
                    ("sz", sz.as_str()),
                    ("space", sp.as_str()),
                    ("color", edge.color.as_str()),
                ],
            ));
        }
        let shd = normalize_hex_or_auto(&self.borders.shading_fill, true, cat)?
            .unwrap_or_else(|| "clear".to_owned());
        if shd != "clear" && shd != "auto" {
            props.push(OoxmlProperty::with_attrs(
                "shd",
                [("val", "clear"), ("color", "auto"), ("fill", shd.as_str())],
            ));
        }
        Ok(())
    }

    /// Rebuilds `<w:pPr>` non-destructively for Paragraph/Table styles.
    pub fn build_p_pr(
        &self,
        alignment: &str,
        space_before_pt: &str,
        space_after_pt: &str,
        cat: &Catalog,
    ) -> Result<Vec<OoxmlProperty>, String> {
        const MANAGED_PPR: &[&str] = &[
            "jc",
            "spacing",
            "ind",
            "outlineLvl",
            "bidi",
            "contextualSpacing",
            "widowControl",
            "keepNext",
            "keepLines",
            "pageBreakBefore",
            "suppressAutoHyphens",
            "suppressLineNumbers",
            "framePr",
            "shd",
        ];
        let mut props: Vec<OoxmlProperty> = self
            .base_p_pr
            .iter()
            .filter(|p| !MANAGED_PPR.contains(&p.local_name.as_str()))
            .cloned()
            .collect();

        props.push(OoxmlProperty::val("jc", alignment));
        self.append_paragraph_spacing_indent(&mut props, space_before_pt, space_after_pt, cat)?;
        let p = &self.para;
        if let Some(lvl) = p.outline_level {
            let val = lvl.saturating_sub(1).min(8).to_string();
            props.push(OoxmlProperty::val("outlineLvl", &val));
        }
        if p.bidi {
            props.push(OoxmlProperty::flag("bidi"));
        }
        if p.contextual_spacing {
            props.push(OoxmlProperty::flag("contextualSpacing"));
        }
        props.push(OoxmlProperty::val(
            "widowControl",
            if p.widow_control { "1" } else { "0" },
        ));
        if p.keep_next {
            props.push(OoxmlProperty::flag("keepNext"));
        }
        if p.keep_lines {
            props.push(OoxmlProperty::flag("keepLines"));
        }
        if p.page_break_before {
            props.push(OoxmlProperty::flag("pageBreakBefore"));
        }
        if p.suppress_auto_hyphens {
            props.push(OoxmlProperty::flag("suppressAutoHyphens"));
        }
        if p.suppress_line_numbers {
            props.push(OoxmlProperty::flag("suppressLineNumbers"));
        }
        if let Some(frame_prop) = self.frame.to_frame_pr_prop(cat)? {
            props.push(frame_prop);
        }
        let shd = normalize_hex_or_auto(&self.borders.shading_fill, true, cat)?
            .unwrap_or_else(|| "clear".to_owned());
        if shd != "clear" && shd != "auto" {
            props.push(OoxmlProperty::with_attrs(
                "shd",
                [("val", "clear"), ("color", "auto"), ("fill", shd.as_str())],
            ));
        }
        Ok(props)
    }

    pub(super) fn append_paragraph_spacing_indent(
        &self,
        props: &mut Vec<OoxmlProperty>,
        space_before_pt: &str,
        space_after_pt: &str,
        cat: &Catalog,
    ) -> Result<(), String> {
        let before = parse_bounded_length_pt(space_before_pt, LengthUnit::Pt, 0.0, 1584.0, cat)?;
        let after = parse_bounded_length_pt(space_after_pt, LengthUnit::Pt, 0.0, 1584.0, cat)?;
        let b_tw = ((before * 20.0).round() as i32).to_string();
        let a_tw = ((after * 20.0).round() as i32).to_string();
        let (line_tw, line_rule) = if self.para.line_rule == "multiple" {
            let mult = self
                .para
                .line_value_text
                .trim()
                .parse::<f64>()
                .unwrap_or(1.15)
                .clamp(0.25, 132.0);
            (((mult * 240.0).round() as i32).to_string(), "auto")
        } else {
            let pt = parse_bounded_length_pt(
                &self.para.line_value_text,
                LengthUnit::Pt,
                1.0,
                1584.0,
                cat,
            )?;
            (
                ((pt * 20.0).round() as i32).to_string(),
                self.para.line_rule.as_str(),
            )
        };
        props.push(OoxmlProperty::with_attrs(
            "spacing",
            [
                ("before", b_tw.as_str()),
                ("after", a_tw.as_str()),
                ("line", line_tw.as_str()),
                ("lineRule", line_rule),
            ],
        ));

        let l_tw = ((parse_bounded_length_pt(
            &self.para.left_indent_pt,
            LengthUnit::Pt,
            -1584.0,
            1584.0,
            cat,
        )? * 20.0)
            .round() as i32)
            .to_string();
        let r_tw = ((parse_bounded_length_pt(
            &self.para.right_indent_pt,
            LengthUnit::Pt,
            -1584.0,
            1584.0,
            cat,
        )? * 20.0)
            .round() as i32)
            .to_string();
        let sp_tw =
            ((parse_bounded_length_pt(&self.para.special_by_pt, LengthUnit::Pt, 0.0, 1584.0, cat)?
                * 20.0)
                .round() as i32)
                .to_string();
        let mut ind_attrs = vec![("left", l_tw.as_str()), ("right", r_tw.as_str())];
        if self.para.special_indent == "firstLine" {
            ind_attrs.push(("firstLine", sp_tw.as_str()));
        } else if self.para.special_indent == "hanging" {
            ind_attrs.push(("hanging", sp_tw.as_str()));
        }
        props.push(OoxmlProperty::with_attrs("ind", ind_attrs));
        Ok(())
    }

    /// Inserts `pBorders`, `pTabs`, `pNumPr`/`numberingPreset`, and `shortcut` into a command payload.
    pub fn insert_command_fields(
        &self,
        kind: StyleKind,
        obj: &mut Map<String, Value>,
        is_create: bool,
    ) -> Result<(), String> {
        if self.font.typography_dirty || (is_create && self.font.typography != Default::default()) {
            obj.insert("typography".into(), json!(self.font.typography));
        }
        if kind != StyleKind::Character
            && (self.borders.dirty
                || (is_create && self.borders.preset_kind(kind) != StyleBorderPreset::None))
        {
            let writes = self.borders.to_p_border_writes()?;
            let arr: Vec<Value> = writes
                .iter()
                .map(|w| {
                    json!({
                        "edge": w.edge.as_wml_local(),
                        "val": w.val,
                        "sizeEighthsPt": w.size_eighths_pt,
                        "spacePt": w.space_pt,
                        "color": w.color,
                    })
                })
                .collect();
            obj.insert("pBorders".to_owned(), Value::Array(arr));
        }

        if kind != StyleKind::Character && (self.tabs_dirty || (is_create && !self.tabs.is_empty()))
        {
            let tabs_json: Vec<Value> = self
                .tabs
                .iter()
                .map(|t| {
                    json!({
                        "positionTwips": t.position_twips,
                        "alignment": t.alignment.as_wml_str(),
                        "leader": t.leader.as_wml_str(),
                    })
                })
                .collect();
            obj.insert("pTabs".to_owned(), Value::Array(tabs_json));
        }

        if kind != StyleKind::Character && self.numbering.dirty {
            match self.numbering.mode {
                StyleNumberingMode::Inherit => {
                    obj.insert("pNumPr".to_owned(), Value::Null);
                }
                StyleNumberingMode::Remove => {
                    obj.insert("pNumPr".to_owned(), json!({ "numId": "0", "ilvl": 0 }));
                }
                StyleNumberingMode::Existing => {
                    if self.numbering.existing_num_id.is_empty() {
                        return Err("select a numbering list or choose Preset".to_owned());
                    }
                    obj.insert(
                        "pNumPr".to_owned(),
                        json!({
                            "numId": self.numbering.existing_num_id,
                            "ilvl": self.numbering.ilvl,
                        }),
                    );
                }
                StyleNumberingMode::Preset => {
                    obj.insert(
                        "numberingPreset".to_owned(),
                        json!({
                            "preset": self.numbering.preset_id,
                            "ilvl": self.numbering.ilvl,
                        }),
                    );
                }
            }
        }

        if self.shortcut.dirty {
            match self.shortcut.shortcut {
                Some(chord) => {
                    obj.insert("shortcut".to_owned(), json!(chord));
                }
                None => {
                    obj.insert("shortcut".to_owned(), Value::Null);
                }
            }
        }
        Ok(())
    }

    /// Generates a concise Word-style formatting description string for the preview summary.
    #[must_use]
    pub fn human_summary(
        &self,
        kind: StyleKind,
        font_family: &str,
        font_size_pt: &str,
        bold: bool,
        italic: bool,
    ) -> String {
        let mut parts = vec![format!(
            "{} {}",
            if font_family.trim().is_empty() {
                "Default"
            } else {
                font_family.trim()
            },
            font_size_pt.trim()
        )];
        if bold {
            parts.push("Bold".to_owned());
        }
        if italic {
            parts.push("Italic".to_owned());
        }
        if self.font.underline != "none" {
            parts.push(format!("Underline ({})", self.font.underline));
        }
        if self.font.hidden {
            parts.push("Hidden".to_owned());
        }
        if !self.language.lang.trim().is_empty() {
            parts.push(self.language.lang.trim().to_owned());
        }
        if kind != StyleKind::Character {
            if self.borders.preset_kind(kind) != StyleBorderPreset::None {
                parts.push("Borders".to_owned());
            }
            if !self.tabs.is_empty() {
                parts.push(format!("{} tab(s)", self.tabs.len()));
            }
            if self.frame.enabled {
                parts.push("Frame".to_owned());
            }
            match self.numbering.mode {
                StyleNumberingMode::Existing | StyleNumberingMode::Preset => {
                    parts.push(format!("List lvl {}", self.numbering.ilvl + 1));
                }
                StyleNumberingMode::Remove => parts.push("No numbering".to_owned()),
                StyleNumberingMode::Inherit => {}
            }
        }
        if let Some(chord) = self.shortcut.shortcut {
            parts.push(format!(
                "Key: {}",
                format_chord(current_key_platform(), chord)
            ));
        }
        parts.join(" · ")
    }
}
