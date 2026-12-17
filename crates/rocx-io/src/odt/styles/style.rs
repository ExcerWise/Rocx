use super::*;

impl OdtStyleCatalog {
    pub(super) fn parse_font_face_decls(
        &mut self,
        container: &RawXmlElement,
        scope: OdtStyleScope,
    ) -> Result<(), IoError> {
        let target = match scope {
            OdtStyleScope::Content => &mut self.content_fonts,
            OdtStyleScope::MasterHeaderFooter => &mut self.styles_fonts,
        };
        for child in element_children(container) {
            if child.namespace.as_str() == ODF_STYLE_NS && child.local_name.as_ref() == "font-face"
            {
                if target.len() >= MAX_ODT_STYLES {
                    return Err(IoError::LimitExceeded(format!(
                        "ODT font-face count exceeds MAX_ODT_STYLES {MAX_ODT_STYLES}"
                    )));
                }
                if let Some(name) = odf_attr(child, ODF_STYLE_NS, "name") {
                    let family = odf_attr(child, ODF_SVG_NS, "font-family")
                        .map(clean_font_family)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| name.to_owned());
                    target.insert(name.to_owned(), family);
                }
            }
        }
        Ok(())
    }

    pub(super) fn parse_office_styles(
        &mut self,
        container: &RawXmlElement,
        state: &mut StyleParseState,
    ) -> Result<(), IoError> {
        for child in element_children(container) {
            let ns = child.namespace.as_str();
            let local = child.local_name.as_ref();
            if ns == ODF_STYLE_NS && local == "default-style" {
                state.bump("style")?;
                let (def, text_hyph) =
                    self.parse_style_elem(child, OdtStyleScope::MasterHeaderFooter, true);
                if let Some(fam) = def.family {
                    if fam == OdtStyleFamily::Text {
                        self.default_text_hyphenation.merge_from(&text_hyph);
                    }
                    self.default_styles.insert(fam, def);
                }
            } else if ns == ODF_STYLE_NS && local == "style" {
                state.bump("style")?;
                let (def, _) =
                    self.parse_style_elem(child, OdtStyleScope::MasterHeaderFooter, true);
                if let Some(fam) = def.family
                    && !def.name.is_empty()
                {
                    self.named_styles.insert((fam, def.name.clone()), def);
                }
            } else if ns == ODF_TEXT_NS && local == "list-style" {
                state.bump("list-style")?;
                if let Some(ls) =
                    self.parse_list_style_elem(child, OdtStyleScope::MasterHeaderFooter, state)
                {
                    self.named_list_styles.insert(ls.name.clone(), ls);
                }
            } else if ns == ODF_TEXT_NS && local == "notes-configuration" {
                self.parse_notes_configuration(child);
            } else if ns == ODF_TEXT_NS && local == "outline-style" {
                self.parse_outline_style(child, OdtStyleScope::MasterHeaderFooter);
            } else if ns == ODF_TEXT_NS && local == "linenumbering-configuration" {
                self.parse_line_numbering_configuration(child);
            }
        }
        Ok(())
    }

    pub(super) fn parse_automatic_styles(
        &mut self,
        container: &RawXmlElement,
        scope: OdtStyleScope,
        state: &mut StyleParseState,
    ) -> Result<(), IoError> {
        for child in element_children(container) {
            let ns = child.namespace.as_str();
            let local = child.local_name.as_ref();
            if ns == ODF_STYLE_NS && local == "style" {
                state.bump("style")?;
                let (def, _) = self.parse_style_elem(child, scope, false);
                if let Some(fam) = def.family
                    && !def.name.is_empty()
                {
                    let map = match scope {
                        OdtStyleScope::Content => &mut self.content_auto,
                        OdtStyleScope::MasterHeaderFooter => &mut self.styles_auto,
                    };
                    map.insert((fam, def.name.clone()), def);
                }
            } else if ns == ODF_TEXT_NS && local == "list-style" {
                state.bump("list-style")?;
                if let Some(ls) = self.parse_list_style_elem(child, scope, state) {
                    let map = match scope {
                        OdtStyleScope::Content => &mut self.content_auto_lists,
                        OdtStyleScope::MasterHeaderFooter => &mut self.styles_auto_lists,
                    };
                    map.insert(ls.name.clone(), ls);
                }
            } else if ns == ODF_STYLE_NS && local == "page-layout" {
                state.bump("page-layout")?;
                let mut warnings = std::mem::take(&mut self.warnings);
                let pl = parse_page_layout(child, &mut warnings);
                self.warnings = warnings;
                if let Some(pl) = pl {
                    self.page_layouts.insert(pl.name.clone(), pl);
                }
            }
        }
        Ok(())
    }

    pub(super) fn parse_master_styles(
        &mut self,
        container: &RawXmlElement,
        state: &mut StyleParseState,
    ) -> Result<(), IoError> {
        for child in element_children(container) {
            if child.namespace.as_str() == ODF_STYLE_NS
                && child.local_name.as_ref() == "master-page"
            {
                state.bump("master-page")?;
                if let Some(mp) = parse_master_page(child) {
                    if self.first_master_page.is_none() {
                        self.first_master_page = Some(mp.name.clone());
                    }
                    self.master_pages.insert(mp.name.clone(), mp);
                }
            }
        }
        Ok(())
    }

    pub(super) fn parse_style_elem(
        &mut self,
        elem: &RawXmlElement,
        scope: OdtStyleScope,
        is_named: bool,
    ) -> (OdtStyleDef, OdtHyphenationProps) {
        let name = odf_attr(elem, ODF_STYLE_NS, "name")
            .unwrap_or("")
            .to_owned();
        let display_name = odf_attr(elem, ODF_STYLE_NS, "display-name").map(str::to_owned);
        let family = odf_attr(elem, ODF_STYLE_NS, "family").and_then(OdtStyleFamily::from_odf);
        let parent_style_name =
            odf_attr(elem, ODF_STYLE_NS, "parent-style-name").map(str::to_owned);
        let next_style_name = odf_attr(elem, ODF_STYLE_NS, "next-style-name").map(str::to_owned);
        let master_page_name = odf_attr(elem, ODF_STYLE_NS, "master-page-name").map(str::to_owned);
        let list_style_name = odf_attr(elem, ODF_STYLE_NS, "list-style-name").map(str::to_owned);
        let default_outline = odf_attr(elem, ODF_STYLE_NS, "default-outline-level")
            .and_then(|v| v.trim().parse::<u8>().ok())
            .filter(|n| (1..=9).contains(n))
            .map(|n| n - 1);

        let mut def = OdtStyleDef {
            name,
            display_name,
            family,
            parent_style_name,
            next_style_name,
            master_page_name,
            list_style_name,
            is_named,
            ..OdtStyleDef::default()
        };
        if let Some(lvl) = default_outline {
            def.para_props.outline_lvl = Some(lvl);
        }
        let mut text_hyph = OdtHyphenationProps::default();
        let mut warnings = std::mem::take(&mut self.warnings);

        for child in element_children(elem) {
            if child.namespace.as_str() != ODF_STYLE_NS {
                continue;
            }
            match child.local_name.as_ref() {
                "text-properties" => {
                    let (tp, hyph) = parse_text_props_with_hyph(
                        child,
                        |fname| self.resolve_font_family(scope, fname),
                        &mut warnings,
                    );
                    def.text_props = tp;
                    text_hyph.merge_from(&hyph);
                }
                "paragraph-properties" => {
                    let mut pp = parse_para_props(child, &mut warnings);
                    if pp.outline_lvl.is_none() {
                        pp.outline_lvl = def.para_props.outline_lvl;
                    }
                    def.para_props = pp;
                }
                "table-properties" => def.table_props = parse_table_props(child),
                "table-column-properties" => def.table_col_props = parse_table_col_props(child),
                "table-row-properties" => def.table_row_props = parse_table_row_props(child),
                "table-cell-properties" => def.table_cell_props = parse_table_cell_props(child),
                "graphic-properties" => {
                    let (gp, gf) = parse_graphic_props(child);
                    def.graphic_props = gp;
                    def.graphic_flags = gf;
                }
                _ => {}
            }
        }
        self.warnings = warnings;
        if def.family == Some(OdtStyleFamily::Paragraph) {
            def.para_props.apply_hyphenation(&text_hyph);
        }
        (def, text_hyph)
    }

    pub(super) fn parse_list_style_elem(
        &self,
        elem: &RawXmlElement,
        scope: OdtStyleScope,
        state: &mut StyleParseState,
    ) -> Option<OdtListStyle> {
        let name = odf_attr(elem, ODF_STYLE_NS, "name")?.trim();
        if name.is_empty() {
            return None;
        }
        let abstract_num_id = state.next_abstract_num_id;
        state.next_abstract_num_id = state.next_abstract_num_id.saturating_add(1);

        let mut levels = BTreeMap::new();
        for child in element_children(elem) {
            if child.namespace.as_str() != ODF_TEXT_NS {
                continue;
            }
            if let Some(lvl) = self.parse_list_level_elem(child, scope) {
                levels.insert(lvl.level, lvl);
            }
        }
        Some(OdtListStyle {
            name: name.to_owned(),
            abstract_num_id,
            levels,
        })
    }

    pub(super) fn parse_list_level_elem(
        &self,
        elem: &RawXmlElement,
        scope: OdtStyleScope,
    ) -> Option<OdtListLevel> {
        let local = elem.local_name.as_ref();
        let is_bullet = local == "list-level-style-bullet" || local == "list-level-style-image";
        let is_number = local == "list-level-style-number" || local == "outline-level-style";
        if !is_bullet && !is_number {
            return None;
        }
        let raw_lvl = odf_attr(elem, ODF_TEXT_NS, "level")
            .and_then(|v| v.trim().parse::<u8>().ok())
            .unwrap_or(1);
        if raw_lvl == 0 || raw_lvl > 9 {
            return None;
        }
        let ilvl = raw_lvl - 1;
        let num_fmt = if is_bullet {
            "bullet"
        } else {
            match odf_attr(elem, ODF_STYLE_NS, "num-format") {
                Some("") => "none",
                Some(raw) => odf_num_format_to_ooxml(raw).unwrap_or("decimal"),
                None => "decimal",
            }
        };
        let prefix = odf_attr(elem, ODF_STYLE_NS, "num-prefix")
            .unwrap_or("")
            .to_owned();
        let suffix = odf_attr(elem, ODF_STYLE_NS, "num-suffix")
            .unwrap_or("")
            .to_owned();
        let start_value = odf_attr(elem, ODF_TEXT_NS, "start-value")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|v| *v >= 1)
            .unwrap_or(1);
        let bullet_char = odf_attr(elem, ODF_TEXT_NS, "bullet-char")
            .filter(|s| !s.is_empty())
            .unwrap_or("\u{2022}")
            .to_owned();
        let display_levels = odf_attr(elem, ODF_TEXT_NS, "display-levels")
            .and_then(|v| v.trim().parse::<u8>().ok())
            .unwrap_or(1)
            .clamp(1, raw_lvl);

        let default_left = (i32::from(ilvl) + 1) * 720;
        let mut indent_left = default_left;
        let mut hanging = 360i32;
        let mut suff = "tab";
        let mut text_props = None;

        for child in element_children(elem) {
            if child.namespace.as_str() != ODF_STYLE_NS {
                continue;
            }
            if child.local_name.as_ref() == "list-level-properties" {
                parse_list_level_props(child, &mut indent_left, &mut hanging, &mut suff);
            } else if child.local_name.as_ref() == "text-properties" {
                let tp = parse_text_props(child, |fname| self.resolve_font_family(scope, fname));
                if !tp.is_empty() {
                    text_props = Some(tp);
                }
            }
        }

        Some(OdtListLevel {
            level: ilvl,
            num_fmt,
            prefix,
            suffix,
            start_value,
            bullet_char,
            display_levels,
            indent_left_twips: indent_left,
            hanging_twips: hanging,
            suff,
            text_props,
        })
    }

    pub(super) fn parse_outline_style(&mut self, elem: &RawXmlElement, scope: OdtStyleScope) {
        for child in element_children(elem) {
            if child.namespace.as_str() == ODF_TEXT_NS
                && let Some(lvl) = self.parse_list_level_elem(child, scope)
            {
                self.outline_levels.insert(lvl.level, lvl);
            }
        }
    }

    pub(super) fn parse_notes_configuration(&mut self, elem: &RawXmlElement) {
        let note_class = odf_attr(elem, ODF_TEXT_NS, "note-class").unwrap_or("footnote");
        let num_fmt = odf_attr(elem, ODF_STYLE_NS, "num-format")
            .filter(|s| !s.trim().is_empty())
            .and_then(odf_num_format_to_ooxml);
        let start_at = odf_attr(elem, ODF_TEXT_NS, "start-value")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .map(|v| v.max(1));
        let position = match (
            note_class,
            odf_attr(elem, ODF_TEXT_NS, "footnotes-position"),
        ) {
            ("footnote", Some("document")) => Some("docEnd"),
            ("footnote", Some("page")) => Some("pageBottom"),
            ("footnote", Some("text")) => Some("beneathText"),
            ("endnote", _) => Some("docEnd"),
            _ => None,
        };
        let restart = match odf_attr(elem, ODF_TEXT_NS, "start-numbering-at") {
            Some("document") => Some("continuous"),
            Some("chapter") => Some("eachSect"),
            Some("page") => Some("eachPage"),
            _ => None,
        };
        let cfg = OdtNoteConfig {
            num_fmt,
            start_at,
            position,
            restart,
        };
        if note_class == "endnote" {
            self.endnote_config = Some(cfg);
        } else {
            self.footnote_config = Some(cfg);
        }
    }

    pub(super) fn parse_line_numbering_configuration(&mut self, elem: &RawXmlElement) {
        let enabled = match odf_attr(elem, ODF_TEXT_NS, "number-lines").map(str::trim) {
            Some("false") => false,
            Some("true") | None => true,
            Some(other) => {
                self.push_warning(
                    Some("styles.xml"),
                    format!("invalid text:number-lines `{other}` on linenumbering-configuration"),
                );
                true
            }
        };

        let count_by = match odf_attr(elem, ODF_TEXT_NS, "increment") {
            Some(raw) => match raw.trim().parse::<i32>() {
                Ok(v)
                    if (i32::from(LineNumberingSpec::MIN_COUNT_BY)
                        ..=i32::from(LineNumberingSpec::MAX_COUNT_BY))
                        .contains(&v) =>
                {
                    v as u16
                }
                Ok(v) => {
                    let clamped = v.clamp(
                        i32::from(LineNumberingSpec::MIN_COUNT_BY),
                        i32::from(LineNumberingSpec::MAX_COUNT_BY),
                    ) as u16;
                    self.push_warning(
                        Some("styles.xml"),
                        format!("clamped out-of-range ODT text:increment `{v}` to `{clamped}`"),
                    );
                    clamped
                }
                Err(_) => {
                    self.push_warning(
                        Some("styles.xml"),
                        format!("ignored non-numeric ODT text:increment `{raw}`"),
                    );
                    LineNumberingSpec::MIN_COUNT_BY
                }
            },
            None => LineNumberingSpec::MIN_COUNT_BY,
        };

        let distance_twips = match odf_attr(elem, ODF_TEXT_NS, "offset") {
            Some(raw) => match parse_odf_length_twips(raw) {
                Some(tw) if (0..=LineNumberingSpec::MAX_DISTANCE_TWIPS).contains(&tw) => Some(tw),
                Some(tw) => {
                    let clamped = tw.clamp(0, LineNumberingSpec::MAX_DISTANCE_TWIPS);
                    self.push_warning(
                        Some("styles.xml"),
                        format!(
                            "clamped out-of-range ODT text:offset `{raw}` to `{clamped}` twips"
                        ),
                    );
                    Some(clamped)
                }
                None => {
                    self.push_warning(
                        Some("styles.xml"),
                        format!("ignored malformed ODT text:offset `{raw}`"),
                    );
                    None
                }
            },
            None => None,
        };

        let restart_on_page = match odf_attr(elem, ODF_TEXT_NS, "restart-on-page").map(str::trim) {
            Some("false") => false,
            Some("true") | None => true,
            Some(other) => {
                self.push_warning(
                    Some("styles.xml"),
                    format!("invalid ODT text:restart-on-page `{other}`; defaulting to true"),
                );
                true
            }
        };

        if enabled {
            self.line_numbering = Some(OdtLineNumbering {
                count_by,
                distance_twips,
                restart_on_page,
            });
        } else {
            self.line_numbering = None;
        }
    }

    pub(super) fn assign_ooxml_style_ids(&mut self) {
        let mut used = BTreeSet::new();
        for reserved in [
            "Normal",
            "DefaultParagraphFont",
            "TableNormal",
            "NoList",
            "Heading1",
            "Heading2",
            "Heading3",
            "Heading4",
            "Heading5",
            "Heading6",
            "Hyperlink",
            "FootnoteReference",
            "EndnoteReference",
        ] {
            used.insert(reserved.to_owned());
        }

        // First pass: map all well-known ODF styles cleanly so custom styles can't collide with them.
        let mut claimed_well_known = BTreeSet::new();
        for (family, name) in self.named_styles.keys() {
            if let Some(canonical) = well_known_ooxml_style_id(*family, name)
                && claimed_well_known.insert(canonical)
            {
                used.insert(canonical.to_owned());
                self.named_to_ooxml_id
                    .insert((*family, name.clone()), canonical.to_owned());
            }
        }
        // Fallback for Word-authored ODTs that define `Normal` (without `Standard`) or `DefaultParagraphFont`.
        if !claimed_well_known.contains("Normal")
            && self
                .named_styles
                .contains_key(&(OdtStyleFamily::Paragraph, "Normal".to_owned()))
        {
            claimed_well_known.insert("Normal");
            self.named_to_ooxml_id.insert(
                (OdtStyleFamily::Paragraph, "Normal".to_owned()),
                "Normal".to_owned(),
            );
        }
        if self
            .named_styles
            .contains_key(&(OdtStyleFamily::Text, "DefaultParagraphFont".to_owned()))
        {
            self.named_to_ooxml_id.insert(
                (OdtStyleFamily::Text, "DefaultParagraphFont".to_owned()),
                "DefaultParagraphFont".to_owned(),
            );
        }

        // Second pass: sanitize remaining named styles with deterministic collision suffixes.
        for (family, name) in self.named_styles.keys() {
            if self
                .named_to_ooxml_id
                .contains_key(&(*family, name.clone()))
            {
                continue;
            }
            let base = sanitize_ooxml_style_id(name);
            let unique = deduplicate_style_id(&base, &mut used);
            self.named_to_ooxml_id
                .insert((*family, name.clone()), unique);
        }
    }

    pub(super) fn collect_emitted_style_ids(&self) -> BTreeMap<(OdtStyleFamily, String), String> {
        let mut out = BTreeMap::new();
        for (k, id) in &self.named_to_ooxml_id {
            if matches!(
                k.0,
                OdtStyleFamily::Paragraph | OdtStyleFamily::Text | OdtStyleFamily::Table
            ) {
                out.insert(k.clone(), id.clone());
            }
        }
        out
    }

    pub(super) fn write_doc_defaults_xml(&self, xml: &mut String) -> Result<(), IoError> {
        let mut def_rpr = self
            .default_styles
            .get(&OdtStyleFamily::Text)
            .map(|d| d.text_props.clone())
            .unwrap_or_default();
        if let Some(p_def) = self.default_styles.get(&OdtStyleFamily::Paragraph) {
            let base = def_rpr.font_size_hp.unwrap_or(DEFAULT_FONT_SIZE_HP);
            def_rpr.merge_from(&p_def.text_props, base);
        }
        if def_rpr.font_family.is_none() {
            def_rpr.font_family = Some("Calibri".to_owned());
        }
        if def_rpr.font_size_hp.is_none() {
            def_rpr.font_size_hp = Some(22);
        }

        let mut def_ppr = self
            .default_styles
            .get(&OdtStyleFamily::Paragraph)
            .map(|d| d.para_props.clone())
            .unwrap_or_default();
        def_ppr.drop_cap = None;
        def_ppr.hyphenate = None;

        xml.push_str("<w:docDefaults><w:rPrDefault>");
        let mut rpr_inner = String::new();
        write_rpr_inner_xml(&mut rpr_inner, &def_rpr, None)?;
        if rpr_inner.is_empty() {
            xml.push_str("<w:rPr/>");
        } else {
            let _ = write!(xml, "<w:rPr>{rpr_inner}</w:rPr>");
        }
        xml.push_str("</w:rPrDefault><w:pPrDefault>");
        let mut ppr_inner = String::new();
        write_ppr_inner_xml(&mut ppr_inner, &def_ppr, None, None)?;
        if ppr_inner.is_empty() {
            xml.push_str("<w:pPr/>");
        } else {
            let _ = write!(xml, "<w:pPr>{ppr_inner}</w:pPr>");
        }
        xml.push_str("</w:pPrDefault></w:docDefaults>");
        Ok(())
    }

    pub(super) fn find_named_by_ooxml_id(
        &self,
        family: OdtStyleFamily,
        target_id: &str,
    ) -> Option<&OdtStyleDef> {
        self.named_to_ooxml_id
            .iter()
            .find(|((fam, _), id)| *fam == family && id.as_str() == target_id)
            .and_then(|(k, _)| self.named_styles.get(k))
    }

    pub(super) fn write_core_builtin_styles(
        &self,
        xml: &mut String,
        emitted_ids: &BTreeMap<(OdtStyleFamily, String), String>,
    ) -> Result<(), IoError> {
        let normal_def = self.find_named_by_ooxml_id(OdtStyleFamily::Paragraph, "Normal");
        self.write_normal_style(xml, normal_def)?;

        xml.push_str(
            r#"<w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style>"#,
        );
        self.write_table_normal_style(xml)?;
        xml.push_str(
            r#"<w:style w:type="numbering" w:default="1" w:styleId="NoList"><w:name w:val="No List"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/></w:style>"#,
        );

        for level in 1..=6u8 {
            let style_id = format!("Heading{level}");
            let odf_def = self.find_named_by_ooxml_id(OdtStyleFamily::Paragraph, &style_id);
            self.write_heading_style(xml, level, &style_id, odf_def, emitted_ids)?;
        }

        // Built-in character styles keep a fixed position whether the ODF document defines them
        // or not, so a re-import of exported ODT (which always defines them) keeps the order.
        for (style_id, fallback) in BUILTIN_CHARACTER_STYLES {
            match self.find_named_by_ooxml_id(OdtStyleFamily::Text, style_id) {
                Some(def) => self.write_odt_style_entry(
                    xml,
                    OdtStyleFamily::Text,
                    style_id,
                    def,
                    emitted_ids,
                    None,
                )?,
                None => xml.push_str(fallback),
            }
        }
        Ok(())
    }

    pub(super) fn write_normal_style(
        &self,
        xml: &mut String,
        odf_def: Option<&OdtStyleDef>,
    ) -> Result<(), IoError> {
        xml.push_str(r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/>"#);
        if let Some(def) = odf_def {
            let mut pp = def.para_props.clone();
            pp.drop_cap = None;
            if pp.hyphenate == Some(true) {
                pp.hyphenate = None;
            }
            let mut ppr = String::new();
            write_ppr_inner_xml(&mut ppr, &pp, None, None)?;
            if !ppr.is_empty() {
                let _ = write!(xml, "<w:pPr>{ppr}</w:pPr>");
            }
            let base_hp = self.default_paragraph_font_size_hp(OdtStyleScope::MasterHeaderFooter);
            let mut tp = def.text_props.clone();
            if let Some(raw) = &tp.font_size_raw {
                tp.font_size_hp = resolve_font_size_hp(raw, base_hp);
            }
            let mut rpr = String::new();
            write_rpr_inner_xml(&mut rpr, &tp, None)?;
            if !rpr.is_empty() {
                let _ = write!(xml, "<w:rPr>{rpr}</w:rPr>");
            }
        }
        xml.push_str("</w:style>");
        Ok(())
    }

    pub(super) fn write_table_normal_style(&self, xml: &mut String) -> Result<(), IoError> {
        xml.push_str(
            r#"<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/>"#,
        );
        if let Some(def) = self.default_styles.get(&OdtStyleFamily::Table) {
            let mut tbl_pr = String::new();
            write_tbl_pr_inner_xml(&mut tbl_pr, &def.table_props)?;
            if !tbl_pr.is_empty() {
                let _ = write!(xml, "<w:tblPr>{tbl_pr}</w:tblPr>");
            }
        }
        xml.push_str("</w:style>");
        Ok(())
    }

    pub(super) fn write_heading_style(
        &self,
        xml: &mut String,
        level: u8,
        style_id: &str,
        odf_def: Option<&OdtStyleDef>,
        emitted_ids: &BTreeMap<(OdtStyleFamily, String), String>,
    ) -> Result<(), IoError> {
        const FALLBACK: [(u32, i32); 6] = [
            (36, 240),
            (28, 200),
            (24, 160),
            (22, 120),
            (20, 100),
            (18, 80),
        ];
        let (def_sz, def_before) = FALLBACK[usize::from(level - 1)];
        let outline_lvl = level - 1;

        if let Some(def) = odf_def {
            return self.write_odt_style_entry(
                xml,
                OdtStyleFamily::Paragraph,
                style_id,
                def,
                emitted_ids,
                Some(outline_lvl),
            );
        }

        let _ = write!(
            xml,
            r#"<w:style w:type="paragraph" w:styleId="{style_id}"><w:name w:val="heading {level}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="{def_before}" w:after="80"/><w:outlineLvl w:val="{outline_lvl}"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val="{def_sz}"/><w:szCs w:val="{def_sz}"/></w:rPr></w:style>"#
        );
        Ok(())
    }

    pub(super) fn write_custom_named_styles(
        &self,
        xml: &mut String,
        emitted_ids: &BTreeMap<(OdtStyleFamily, String), String>,
    ) -> Result<(), IoError> {
        let mut sorted: BTreeMap<&str, (OdtStyleFamily, &OdtStyleDef)> = BTreeMap::new();
        for ((family, name), style_id) in emitted_ids {
            if matches!(
                style_id.as_str(),
                "Normal"
                    | "DefaultParagraphFont"
                    | "TableNormal"
                    | "NoList"
                    | "Heading1"
                    | "Heading2"
                    | "Heading3"
                    | "Heading4"
                    | "Heading5"
                    | "Heading6"
            ) {
                continue;
            }
            if *family == OdtStyleFamily::Text
                && BUILTIN_CHARACTER_STYLES
                    .iter()
                    .any(|(id, _)| *id == style_id.as_str())
            {
                continue;
            }
            if let Some(def) = self.named_styles.get(&(*family, name.clone())) {
                sorted.insert(style_id.as_str(), (*family, def));
            }
        }

        for (style_id, (family, def)) in sorted {
            let forced_outline = heading_level_from_style_id(style_id).map(|l| l - 1);
            self.write_odt_style_entry(xml, family, style_id, def, emitted_ids, forced_outline)?;
        }
        Ok(())
    }

    pub(super) fn write_odt_style_entry(
        &self,
        xml: &mut String,
        family: OdtStyleFamily,
        style_id: &str,
        def: &OdtStyleDef,
        emitted_ids: &BTreeMap<(OdtStyleFamily, String), String>,
        forced_outline: Option<u8>,
    ) -> Result<(), IoError> {
        let wml_type = match family {
            OdtStyleFamily::Paragraph => "paragraph",
            OdtStyleFamily::Text => "character",
            OdtStyleFamily::Table => "table",
            _ => return Ok(()),
        };
        let esc_id = escape_xml_attr(style_id)?;
        let display_raw = def.display_name.as_deref().unwrap_or_else(|| &def.name);
        let display_name = canonical_ooxml_display_name(style_id, display_raw);
        let esc_name = escape_xml_attr(&display_name)?;

        let _ = write!(
            xml,
            r#"<w:style w:type="{wml_type}" w:styleId="{esc_id}"><w:name w:val="{esc_name}"/>"#
        );

        let based_on = def
            .parent_style_name
            .as_deref()
            .and_then(|p| emitted_ids.get(&(family, p.to_owned())))
            .map(String::as_str)
            .filter(|p| *p != style_id && !self.would_cycle(family, style_id, p, emitted_ids))
            .or_else(|| match family {
                OdtStyleFamily::Paragraph if style_id.starts_with("Heading") => Some("Normal"),
                OdtStyleFamily::Text if style_id != "DefaultParagraphFont" => {
                    Some("DefaultParagraphFont")
                }
                _ => None,
            });
        if let Some(parent_id) = based_on {
            let esc_parent = escape_xml_attr(parent_id)?;
            let _ = write!(xml, r#"<w:basedOn w:val="{esc_parent}"/>"#);
        }

        if family == OdtStyleFamily::Paragraph
            && let Some(next_name) = def.next_style_name.as_deref()
            && let Some(next_id) =
                emitted_ids.get(&(OdtStyleFamily::Paragraph, next_name.to_owned()))
        {
            let esc_next = escape_xml_attr(next_id)?;
            let _ = write!(xml, r#"<w:next w:val="{esc_next}"/>"#);
        }

        if style_id.starts_with("Heading")
            || matches!(style_id, "Title" | "Subtitle" | "Quote" | "BodyText")
        {
            xml.push_str("<w:qFormat/>");
        }

        if family == OdtStyleFamily::Paragraph {
            let mut pp = def.para_props.clone();
            pp.drop_cap = None;
            if pp.outline_lvl.is_none() {
                pp.outline_lvl = forced_outline;
            }
            let mut ppr_xml = String::new();
            write_ppr_inner_xml(&mut ppr_xml, &pp, None, None)?;
            if !ppr_xml.is_empty() {
                let _ = write!(xml, "<w:pPr>{ppr_xml}</w:pPr>");
            }
        }

        if matches!(family, OdtStyleFamily::Paragraph | OdtStyleFamily::Text) {
            let resolved_tp = self.resolve_named_style_text_props(family, def);
            let mut rpr_xml = String::new();
            write_rpr_inner_xml(&mut rpr_xml, &resolved_tp, None)?;
            if !rpr_xml.is_empty() {
                let _ = write!(xml, "<w:rPr>{rpr_xml}</w:rPr>");
            }
        }

        if family == OdtStyleFamily::Table {
            let mut tbl_pr = String::new();
            write_tbl_pr_inner_xml(&mut tbl_pr, &def.table_props)?;
            if !tbl_pr.is_empty() {
                let _ = write!(xml, "<w:tblPr>{tbl_pr}</w:tblPr>");
            }
        }

        xml.push_str("</w:style>");
        Ok(())
    }

    pub(super) fn resolve_named_style_text_props(
        &self,
        family: OdtStyleFamily,
        def: &OdtStyleDef,
    ) -> OdtTextProps {
        let mut tp = def.text_props.clone();
        if let Some(raw) = &tp.font_size_raw {
            let base_hp = self.parent_font_size_hp(family, def.parent_style_name.as_deref());
            tp.font_size_hp = resolve_font_size_hp(raw, base_hp);
        }
        if let Some(raw_cs) = &tp.font_size_cs_raw {
            let base_hp = self.parent_font_size_hp(family, def.parent_style_name.as_deref());
            tp.font_size_cs_hp = resolve_font_size_hp(raw_cs, base_hp);
        }
        tp
    }

    pub(super) fn parent_font_size_hp(
        &self,
        family: OdtStyleFamily,
        parent_name: Option<&str>,
    ) -> u32 {
        let base_default = self.default_paragraph_font_size_hp(OdtStyleScope::MasterHeaderFooter);
        let Some(name) = parent_name else {
            return base_default;
        };
        let chain = self.collect_style_chain(OdtStyleScope::MasterHeaderFooter, family, name);
        let mut acc = base_default;
        for node in chain {
            if let Some(raw) = &node.text_props.font_size_raw
                && let Some(hp) = resolve_font_size_hp(raw, acc)
            {
                acc = hp;
            }
        }
        acc
    }

    pub(super) fn would_cycle(
        &self,
        family: OdtStyleFamily,
        child_id: &str,
        parent_id: &str,
        emitted_ids: &BTreeMap<(OdtStyleFamily, String), String>,
    ) -> bool {
        let mut seen = BTreeSet::new();
        seen.insert(child_id.to_owned());
        let mut cur = Some(parent_id.to_owned());
        while let Some(id) = cur {
            if seen.len() >= MAX_STYLE_CHAIN_DEPTH || !seen.insert(id.clone()) {
                return true;
            }
            cur = self
                .find_named_by_ooxml_id(family, &id)
                .and_then(|d| d.parent_style_name.as_deref())
                .and_then(|p| emitted_ids.get(&(family, p.to_owned())))
                .cloned();
        }
        false
    }
}
