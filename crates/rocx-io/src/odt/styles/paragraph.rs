use super::*;

impl OdtStyleCatalog {
    /// Parses ODF style sections from optional `styles.xml` and required `content.xml` roots.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::LimitExceeded`] when total parsed style definitions exceed [`MAX_ODT_STYLES`].
    pub fn parse(
        styles_root: Option<&RawXmlElement>,
        content_root: &RawXmlElement,
    ) -> Result<Self, IoError> {
        let mut cat = Self {
            is_unified: styles_root.is_none() && content_root.local_name.as_ref() == "document",
            styles_fonts: BTreeMap::new(),
            content_fonts: BTreeMap::new(),
            default_styles: BTreeMap::new(),
            named_styles: BTreeMap::new(),
            styles_auto: BTreeMap::new(),
            content_auto: BTreeMap::new(),
            named_to_ooxml_id: BTreeMap::new(),
            named_list_styles: BTreeMap::new(),
            styles_auto_lists: BTreeMap::new(),
            content_auto_lists: BTreeMap::new(),
            page_layouts: BTreeMap::new(),
            master_pages: BTreeMap::new(),
            first_master_page: None,
            footnote_config: None,
            endnote_config: None,
            outline_levels: BTreeMap::new(),
            line_numbering: None,
            default_text_hyphenation: OdtHyphenationProps::default(),
            warnings: Vec::new(),
        };
        let mut state = StyleParseState {
            count: 0,
            next_abstract_num_id: 3,
        };

        if let Some(sr) = styles_root {
            cat.ingest_styles_xml(sr, &mut state)?;
        }
        cat.ingest_content_xml(content_root, &mut state)?;
        cat.assign_ooxml_style_ids();
        Ok(cat)
    }

    /// Returns bounded repair/loss warnings accumulated while parsing ODT styles.
    #[must_use]
    pub fn warnings(&self) -> &[ImportWarning] {
        &self.warnings
    }

    /// Returns parsed `<text:linenumbering-configuration>`, if enabled and present.
    #[must_use]
    pub fn line_numbering(&self) -> Option<OdtLineNumbering> {
        self.line_numbering
    }

    /// Returns the primary document page background RGB hex (`"RRGGBB"`), if set on any layout.
    #[must_use]
    pub fn page_background_color(&self) -> Option<&str> {
        self.default_master_page()
            .and_then(|mp| self.page_layout(&mp.page_layout_name))
            .and_then(|pl| pl.background_color.as_deref())
            .or_else(|| {
                self.page_layouts
                    .values()
                    .find_map(|pl| pl.background_color.as_deref())
            })
    }

    /// Resolves document-wide [`HyphenationSettings`] from ODF default/Standard/style properties.
    #[must_use]
    pub fn hyphenation_settings(&self) -> HyphenationSettings {
        let mut hyph = self.default_text_hyphenation;
        if let Some(p_def) = self.default_styles.get(&OdtStyleFamily::Paragraph) {
            hyph.merge_from(&hyphenation_from_para(&p_def.para_props));
        }
        if let Some(std_def) = self
            .named_styles
            .get(&(OdtStyleFamily::Paragraph, "Standard".to_owned()))
        {
            let std_h = hyphenation_from_para(&std_def.para_props);
            if hyph.hyphenate.is_none() && std_h.hyphenate.is_some() {
                hyph.hyphenate = std_h.hyphenate;
            }
            if std_h.remain_char_count.is_some() {
                hyph.remain_char_count = std_h.remain_char_count;
            }
            if std_h.push_char_count.is_some() {
                hyph.push_char_count = std_h.push_char_count;
            }
            if std_h.ladder_count.is_some() {
                hyph.ladder_count = std_h.ladder_count;
            }
        }
        self.fill_fallback_hyphenation_limits(&mut hyph);

        let mut hs = HyphenationSettings::default();
        if hyph.hyphenate == Some(true) {
            hs.auto_hyphenation = true;
        }
        if let Some(limit) = hyph.ladder_count {
            hs.consecutive_hyphen_limit = limit.min(HyphenationSettings::MAX_CONSECUTIVE_LIMIT);
        }
        if let Some(rem) = hyph.remain_char_count {
            hs.min_leading_chars = rem.clamp(
                HyphenationSettings::MIN_EDGE_CHARS,
                HyphenationSettings::MAX_EDGE_CHARS,
            );
        }
        if let Some(push) = hyph.push_char_count {
            hs.min_trailing_chars = push.clamp(
                HyphenationSettings::MIN_EDGE_CHARS,
                HyphenationSettings::MAX_EDGE_CHARS,
            );
        }
        let combined = u16::from(hs.min_leading_chars) + u16::from(hs.min_trailing_chars);
        if combined > u16::from(hs.min_word_length) {
            hs.min_word_length =
                combined.min(u16::from(HyphenationSettings::MAX_WORD_LENGTH)) as u8;
        }
        hs
    }

    pub(super) fn fill_fallback_hyphenation_limits(&self, hyph: &mut OdtHyphenationProps) {
        let styles_iter = self
            .named_styles
            .values()
            .chain(self.styles_auto.values())
            .chain(self.content_auto.values());
        for def in styles_iter {
            if hyph.remain_char_count.is_none() {
                hyph.remain_char_count = def.para_props.hyphenation_remain_char_count;
            }
            if hyph.push_char_count.is_none() {
                hyph.push_char_count = def.para_props.hyphenation_push_char_count;
            }
            if hyph.ladder_count.is_none() {
                hyph.ladder_count = def.para_props.hyphenation_ladder_count;
            }
        }
    }

    pub(super) fn push_warning(&mut self, part: Option<&str>, message: impl Into<String>) {
        push_style_warning(&mut self.warnings, part, message);
    }

    /// Returns the resolved font family name for `font_name`, falling back to `font_name` itself.
    #[must_use]
    pub fn resolve_font_family(&self, scope: OdtStyleScope, font_name: &str) -> String {
        let primary = match scope {
            OdtStyleScope::Content => &self.content_fonts,
            OdtStyleScope::MasterHeaderFooter => &self.styles_fonts,
        };
        primary
            .get(font_name)
            .or_else(|| self.styles_fonts.get(font_name))
            .or_else(|| self.content_fonts.get(font_name))
            .cloned()
            .unwrap_or_else(|| clean_font_family(font_name))
    }

    /// Returns parsed `<text:notes-configuration>` for footnotes, if present.
    #[must_use]
    pub fn footnote_config(&self) -> Option<&OdtNoteConfig> {
        self.footnote_config.as_ref()
    }

    /// Returns parsed `<text:notes-configuration>` for endnotes, if present.
    #[must_use]
    pub fn endnote_config(&self) -> Option<&OdtNoteConfig> {
        self.endnote_config.as_ref()
    }

    /// Looks up a master page by ODF `style:name`.
    #[must_use]
    pub fn master_page(&self, name: &str) -> Option<&OdtMasterPage> {
        self.master_pages.get(name)
    }

    /// Returns all parsed `<style:master-page>` definitions keyed by `style:name`.
    #[must_use]
    pub fn master_pages(&self) -> &BTreeMap<String, OdtMasterPage> {
        &self.master_pages
    }

    /// Returns `<style:paragraph-properties style:tab-stop-distance="..."/>` from default paragraph
    /// style, if set.
    #[must_use]
    pub fn default_tab_stop_twips(&self) -> Option<i32> {
        self.default_styles
            .get(&OdtStyleFamily::Paragraph)
            .and_then(|d| d.para_props.default_tab_stop_twips)
    }

    /// Returns the default document master page (`"Standard"` if defined, else first authored).
    #[must_use]
    pub fn default_master_page(&self) -> Option<&OdtMasterPage> {
        self.master_pages
            .get("Standard")
            .or_else(|| {
                self.first_master_page
                    .as_deref()
                    .and_then(|n| self.master_pages.get(n))
            })
            .or_else(|| self.master_pages.values().next())
    }

    /// Looks up a page layout by ODF `style:name`.
    #[must_use]
    pub fn page_layout(&self, name: &str) -> Option<&OdtPageLayout> {
        self.page_layouts.get(name)
    }

    /// Looks up a list style in `scope` (checking scope-local automatic list styles then named ones).
    #[must_use]
    pub fn resolve_list_style(&self, scope: OdtStyleScope, name: &str) -> Option<&OdtListStyle> {
        let auto_map = match scope {
            OdtStyleScope::Content => &self.content_auto_lists,
            OdtStyleScope::MasterHeaderFooter => {
                if self.is_unified && self.styles_auto_lists.is_empty() {
                    &self.content_auto_lists
                } else {
                    &self.styles_auto_lists
                }
            }
        };
        auto_map
            .get(name)
            .or_else(|| self.named_list_styles.get(name))
    }

    /// Maps an ODF named style `(family, name)` to its sanitized OOXML `w:styleId`.
    #[must_use]
    pub fn ooxml_style_id(&self, family: OdtStyleFamily, name: &str) -> Option<&str> {
        self.named_to_ooxml_id
            .get(&(family, name.to_owned()))
            .map(String::as_str)
    }

    /// Resolves paragraph style `style_name` in `scope`, separating nearest named OOXML `pStyle`
    /// from flattened automatic properties.
    #[must_use]
    pub fn resolve_paragraph(
        &self,
        scope: OdtStyleScope,
        style_name: Option<&str>,
    ) -> ResolvedOdtParaStyle {
        let base_hp = self.default_paragraph_font_size_hp(scope);
        let Some(name) = style_name.filter(|s| !s.is_empty()) else {
            return ResolvedOdtParaStyle {
                effective_font_size_hp: base_hp,
                ..ResolvedOdtParaStyle::default()
            };
        };

        let chain = self.collect_style_chain(scope, OdtStyleFamily::Paragraph, name);
        if chain.is_empty() {
            return ResolvedOdtParaStyle {
                effective_font_size_hp: base_hp,
                ..ResolvedOdtParaStyle::default()
            };
        }

        let named_idx = chain.iter().rposition(|def| def.is_named);
        let p_style_id = named_idx.and_then(|idx| {
            self.ooxml_style_id(OdtStyleFamily::Paragraph, &chain[idx].name)
                .map(str::to_owned)
        });

        let mut full_text = self.default_paragraph_text_props(scope);
        let mut named_outline_lvl = None;
        for def in chain.iter().take(named_idx.map_or(0, |i| i + 1)) {
            full_text.merge_from(&def.text_props, base_hp);
            if def.para_props.outline_lvl.is_some() {
                named_outline_lvl = def.para_props.outline_lvl;
            }
        }
        if named_outline_lvl.is_none()
            && let Some(id) = p_style_id.as_deref()
        {
            named_outline_lvl = heading_level_from_style_id(id).map(|l| l - 1);
        }

        let auto_start = named_idx.map_or(0, |i| i + 1);
        let mut direct_para = OdtParaProps::default();
        let mut direct_text = OdtTextProps::default();
        let mut master_page_name = None;
        let mut list_style_name = None;
        let mut effective_drop_cap = None;

        for def in &chain {
            if let Some(mp) = &def.master_page_name {
                master_page_name = if mp.is_empty() {
                    None
                } else {
                    Some(mp.clone())
                };
            }
            if let Some(ls) = &def.list_style_name {
                list_style_name = if ls.is_empty() {
                    None
                } else {
                    Some(ls.clone())
                };
            }
            if let Some(dc) = &def.para_props.drop_cap {
                effective_drop_cap = Some(dc.clone());
            }
        }

        for def in &chain[auto_start..] {
            direct_para.merge_from(&def.para_props);
            let parent_hp = full_text.font_size_hp.unwrap_or(base_hp);
            full_text.merge_from(&def.text_props, base_hp);
            merge_auto_text_delta(&mut direct_text, &def.text_props, parent_hp);
        }

        let effective_hp = full_text.font_size_hp.unwrap_or(base_hp);
        if let Some(dc) = &mut effective_drop_cap
            && dc.font_family.is_none()
            && let Some(sname) = dc.style_name.as_deref()
        {
            let resolved_dc = self.resolve_text(scope, Some(sname), effective_hp);
            dc.font_family = resolved_dc.direct_text_props.font_family.or_else(|| {
                resolved_dc.r_style_id.as_deref().and_then(|id| {
                    self.resolve_named_text_props(scope, id, effective_hp)
                        .font_family
                })
            });
        }

        ResolvedOdtParaStyle {
            p_style_id,
            direct_para_props: direct_para,
            direct_text_props: direct_text,
            effective_font_size_hp: effective_hp,
            master_page_name,
            list_style_name,
            named_outline_lvl,
            effective_drop_cap,
        }
    }

    /// Resolves character style `style_name` in `scope`, scaling `%` font sizes against parent or
    /// `enclosing_hp`.
    #[must_use]
    pub fn resolve_text(
        &self,
        scope: OdtStyleScope,
        style_name: Option<&str>,
        enclosing_hp: u32,
    ) -> ResolvedOdtTextStyle {
        let Some(name) = style_name.filter(|s| !s.is_empty()) else {
            return ResolvedOdtTextStyle {
                effective_font_size_hp: enclosing_hp,
                ..ResolvedOdtTextStyle::default()
            };
        };

        let chain = self.collect_style_chain(scope, OdtStyleFamily::Text, name);
        if chain.is_empty() {
            return ResolvedOdtTextStyle {
                effective_font_size_hp: enclosing_hp,
                ..ResolvedOdtTextStyle::default()
            };
        }

        let named_idx = chain.iter().rposition(|def| def.is_named);
        let r_style_id = named_idx.and_then(|idx| {
            self.ooxml_style_id(OdtStyleFamily::Text, &chain[idx].name)
                .map(str::to_owned)
        });

        let mut full_hp = enclosing_hp;
        for def in chain.iter().take(named_idx.map_or(0, |i| i + 1)) {
            if let Some(raw) = &def.text_props.font_size_raw
                && let Some(hp) = resolve_font_size_hp(raw, full_hp)
            {
                full_hp = hp;
            }
        }

        let auto_start = named_idx.map_or(0, |i| i + 1);
        let mut direct_text = OdtTextProps::default();
        for def in &chain[auto_start..] {
            let prev_hp = full_hp;
            if let Some(raw) = &def.text_props.font_size_raw
                && let Some(hp) = resolve_font_size_hp(raw, prev_hp)
            {
                full_hp = hp;
            }
            merge_auto_text_delta(&mut direct_text, &def.text_props, prev_hp);
        }

        ResolvedOdtTextStyle {
            r_style_id,
            direct_text_props: direct_text,
            effective_font_size_hp: full_hp,
        }
    }

    /// Resolves flattened table properties for `style_name` in `scope`.
    #[must_use]
    pub fn resolve_table(&self, scope: OdtStyleScope, style_name: Option<&str>) -> OdtTableProps {
        let mut out = self
            .default_styles
            .get(&OdtStyleFamily::Table)
            .map(|d| d.table_props.clone())
            .unwrap_or_default();
        if let Some(name) = style_name.filter(|s| !s.is_empty()) {
            for def in self.collect_style_chain(scope, OdtStyleFamily::Table, name) {
                out.merge_from(&def.table_props);
            }
        }
        out
    }

    /// Resolves flattened table-column properties for `style_name` in `scope`.
    #[must_use]
    pub fn resolve_table_col(
        &self,
        scope: OdtStyleScope,
        style_name: Option<&str>,
    ) -> OdtTableColProps {
        let mut out = OdtTableColProps::default();
        if let Some(name) = style_name.filter(|s| !s.is_empty()) {
            for def in self.collect_style_chain(scope, OdtStyleFamily::TableColumn, name) {
                out.merge_from(&def.table_col_props);
            }
        }
        out
    }

    /// Resolves flattened table-row properties for `style_name` in `scope`.
    #[must_use]
    pub fn resolve_table_row(
        &self,
        scope: OdtStyleScope,
        style_name: Option<&str>,
    ) -> OdtTableRowProps {
        let mut out = OdtTableRowProps::default();
        if let Some(name) = style_name.filter(|s| !s.is_empty()) {
            for def in self.collect_style_chain(scope, OdtStyleFamily::TableRow, name) {
                out.merge_from(&def.table_row_props);
            }
        }
        out
    }

    /// Resolves flattened table-cell properties for `style_name` in `scope`.
    #[must_use]
    pub fn resolve_table_cell(
        &self,
        scope: OdtStyleScope,
        style_name: Option<&str>,
    ) -> OdtTableCellProps {
        let mut out = self
            .default_styles
            .get(&OdtStyleFamily::TableCell)
            .map(|d| d.table_cell_props.clone())
            .unwrap_or_default();
        if let Some(name) = style_name.filter(|s| !s.is_empty()) {
            for def in self.collect_style_chain(scope, OdtStyleFamily::TableCell, name) {
                out.merge_from(&def.table_cell_props);
            }
        }
        out
    }

    /// Resolves flattened graphic properties for `style_name` in `scope`.
    #[must_use]
    pub fn resolve_graphic(
        &self,
        scope: OdtStyleScope,
        style_name: Option<&str>,
    ) -> OdtGraphicProps {
        let mut out = self
            .default_styles
            .get(&OdtStyleFamily::Graphic)
            .map(|d| d.graphic_props.clone())
            .unwrap_or_default();
        if let Some(name) = style_name.filter(|s| !s.is_empty()) {
            for def in self.collect_style_chain(scope, OdtStyleFamily::Graphic, name) {
                out.merge_from(&def.graphic_props, &def.graphic_flags);
            }
        }
        out
    }

    /// Returns flattened named text properties for an OOXML character `w:styleId` (used when
    /// nested character styles shadow an outer `w:rStyle`), including the built-in `"Hyperlink"`,
    /// `"FootnoteReference"`, and `"EndnoteReference"` fallbacks when ODF styles did not define
    /// them.
    #[must_use]
    pub fn resolve_named_text_props(
        &self,
        scope: OdtStyleScope,
        ooxml_style_id: &str,
        enclosing_hp: u32,
    ) -> OdtTextProps {
        if let Some(def) = self.find_named_by_ooxml_id(OdtStyleFamily::Text, ooxml_style_id) {
            let mut acc = OdtTextProps::default();
            for link_def in self.collect_style_chain(scope, OdtStyleFamily::Text, &def.name) {
                acc.merge_from(&link_def.text_props, enclosing_hp);
            }
            return acc;
        }
        match ooxml_style_id {
            "Hyperlink" => OdtTextProps {
                color: Some("0563C1".to_owned()),
                underline: Some(OdtUnderline {
                    spec: ooxml_underline_to_odf("single"),
                    color_hex: None,
                }),
                ..OdtTextProps::default()
            },
            "FootnoteReference" | "EndnoteReference" => OdtTextProps {
                vert_align: Some(OdtVertAlign::Superscript),
                ..OdtTextProps::default()
            },
            _ => OdtTextProps::default(),
        }
    }

    /// Generates `word/styles.xml` deterministically in `BTreeMap` order.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Store`] if any attribute contains forbidden XML 1.0 characters.
    pub fn build_styles_xml(&self) -> Result<String, IoError> {
        let mut xml = String::with_capacity(4096);
        let _ = write!(
            xml,
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}">"#
        );

        self.write_doc_defaults_xml(&mut xml)?;
        let emitted_ids = self.collect_emitted_style_ids();
        self.write_core_builtin_styles(&mut xml, &emitted_ids)?;
        self.write_custom_named_styles(&mut xml, &emitted_ids)?;
        xml.push_str("</w:styles>");
        Ok(xml)
    }

    /// Generates `word/numbering.xml` from parsed `<text:list-style>` definitions and concrete
    /// `num_instances`.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Store`] if bullet/prefix/suffix strings contain invalid XML 1.0 characters.
    pub fn build_numbering_xml(
        &self,
        num_instances: &[OoxmlNumInstance],
    ) -> Result<String, IoError> {
        let mut xml = String::with_capacity(2048);
        let _ = write!(
            xml,
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="{WML_NS}">"#
        );

        let uses_default_bullet = num_instances.iter().any(|i| i.abstract_num_id == 1);
        let uses_default_decimal = num_instances.iter().any(|i| i.abstract_num_id == 2);
        if uses_default_bullet {
            write_default_bullet_abstract_num(&mut xml);
        }
        if uses_default_decimal {
            write_default_decimal_abstract_num(&mut xml);
        }

        let mut by_abs_id: BTreeMap<u32, &OdtListStyle> = BTreeMap::new();
        for list_style in self
            .named_list_styles
            .values()
            .chain(self.styles_auto_lists.values())
            .chain(self.content_auto_lists.values())
        {
            by_abs_id
                .entry(list_style.abstract_num_id)
                .or_insert(list_style);
        }

        let mut abs_remap: BTreeMap<u32, u32> = BTreeMap::new();
        let mut next_dense_abs: u32 = 3;
        for inst in num_instances {
            let orig = inst.abstract_num_id;
            if orig >= 3 && by_abs_id.contains_key(&orig) && !abs_remap.contains_key(&orig) {
                abs_remap.insert(orig, next_dense_abs);
                if let Some(list_style) = by_abs_id.get(&orig) {
                    write_odt_abstract_num(&mut xml, list_style, next_dense_abs)?;
                }
                next_dense_abs = next_dense_abs.saturating_add(1);
            }
        }

        let mut seen_nums = BTreeSet::new();
        for inst in num_instances {
            if !seen_nums.insert(inst.num_id) {
                continue;
            }
            let mapped_abs = abs_remap
                .get(&inst.abstract_num_id)
                .copied()
                .unwrap_or(inst.abstract_num_id);
            let _ = write!(
                xml,
                r#"<w:num w:numId="{}"><w:abstractNumId w:val="{mapped_abs}"/>"#,
                inst.num_id
            );
            for (ilvl, start_val) in &inst.start_overrides {
                let _ = write!(
                    xml,
                    r#"<w:lvlOverride w:ilvl="{ilvl}"><w:startOverride w:val="{start_val}"/></w:lvlOverride>"#
                );
            }
            xml.push_str("</w:num>");
        }

        xml.push_str("</w:numbering>");
        Ok(xml)
    }

    pub(super) fn default_paragraph_text_props(&self, scope: OdtStyleScope) -> OdtTextProps {
        let _ = scope;
        self.default_styles
            .get(&OdtStyleFamily::Paragraph)
            .map(|d| d.text_props.clone())
            .unwrap_or_default()
    }

    pub(super) fn default_paragraph_font_size_hp(&self, scope: OdtStyleScope) -> u32 {
        let _ = scope;
        self.default_styles
            .get(&OdtStyleFamily::Paragraph)
            .and_then(|d| d.text_props.font_size_hp)
            .or_else(|| {
                self.default_styles
                    .get(&OdtStyleFamily::Text)
                    .and_then(|d| d.text_props.font_size_hp)
            })
            .unwrap_or(DEFAULT_FONT_SIZE_HP)
    }

    pub(super) fn lookup_style(
        &self,
        scope: OdtStyleScope,
        family: OdtStyleFamily,
        name: &str,
    ) -> Option<&OdtStyleDef> {
        let auto_map = match scope {
            OdtStyleScope::Content => &self.content_auto,
            OdtStyleScope::MasterHeaderFooter => {
                if self.is_unified {
                    &self.content_auto
                } else {
                    &self.styles_auto
                }
            }
        };
        let key = (family, name.to_owned());
        auto_map.get(&key).or_else(|| self.named_styles.get(&key))
    }

    /// Collects the inheritance chain root-first, cycle-guarded and capped at `MAX_STYLE_CHAIN_DEPTH`.
    pub(super) fn collect_style_chain<'a>(
        &'a self,
        scope: OdtStyleScope,
        family: OdtStyleFamily,
        start_name: &str,
    ) -> Vec<&'a OdtStyleDef> {
        let mut tip_first = Vec::new();
        let mut visited = BTreeSet::new();
        let mut cur = Some(start_name.to_owned());

        while let Some(name) = cur {
            if tip_first.len() >= MAX_STYLE_CHAIN_DEPTH || !visited.insert(name.clone()) {
                break;
            }
            let Some(def) = self.lookup_style(scope, family, &name) else {
                break;
            };
            cur = def.parent_style_name.clone();
            tip_first.push(def);
        }
        tip_first.reverse();
        tip_first
    }

    pub(super) fn ingest_styles_xml(
        &mut self,
        root: &RawXmlElement,
        state: &mut StyleParseState,
    ) -> Result<(), IoError> {
        for child in element_children(root) {
            match child.local_name.as_ref() {
                "font-face-decls" if child.namespace.as_str() == ODF_OFFICE_NS => {
                    self.parse_font_face_decls(child, OdtStyleScope::MasterHeaderFooter)?;
                }
                "styles" if child.namespace.as_str() == ODF_OFFICE_NS => {
                    self.parse_office_styles(child, state)?;
                }
                "automatic-styles" if child.namespace.as_str() == ODF_OFFICE_NS => {
                    self.parse_automatic_styles(child, OdtStyleScope::MasterHeaderFooter, state)?;
                }
                "master-styles" if child.namespace.as_str() == ODF_OFFICE_NS => {
                    self.parse_master_styles(child, state)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn ingest_content_xml(
        &mut self,
        root: &RawXmlElement,
        state: &mut StyleParseState,
    ) -> Result<(), IoError> {
        let is_unified = root.local_name.as_ref() == "document";
        for child in element_children(root) {
            if child.namespace.as_str() != ODF_OFFICE_NS {
                continue;
            }
            match child.local_name.as_ref() {
                "font-face-decls" => {
                    self.parse_font_face_decls(child, OdtStyleScope::Content)?;
                }
                "styles" if is_unified => {
                    self.parse_office_styles(child, state)?;
                }
                "automatic-styles" => {
                    self.parse_automatic_styles(child, OdtStyleScope::Content, state)?;
                }
                "master-styles" if is_unified => {
                    self.parse_master_styles(child, state)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}
