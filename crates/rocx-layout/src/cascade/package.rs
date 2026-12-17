use super::{
    Arc, BTreeMap, BTreeSet, CompatibilityProfile, CompatibilityRule, Digest, KinsokuSettings,
    LegacyTableFilter, MAX_STYLE_CHAIN_DEPTH, MAX_STYLE_DEFINITIONS, MarkupViewMode, OoxmlElement,
    OoxmlPackage, OoxmlProperty, OpenTypeFeatureSettings, ParagraphAccumulator,
    ParagraphCompatFlags, ResolvedParagraphStyle, ResolvedRunStyle, RgbColor, RunAccumulator,
    Sha256, StyleCascade, StyleDefinition, StyleEntry, StyleKind, StyleTableMargins,
    TableCellLayers, TableCellStyleContext, TableRunLayer, TableStyleRegion, ThemeCatalog,
    ToggleRole, active_table_regions, collect_style_xml_extras, effective_p_pr_for_mode,
    effective_r_pr_for_mode, extract_simple_wml_props, find_wml_child, hash_doc_defaults,
    hash_kinsoku_settings, hash_opt_str, hash_style_entry, is_valid_style_id, last_wml_child,
    list_styles, merge_cnf_style_regions, parse_default_tab_stop_pt, parse_doc_defaults,
    parse_kinsoku_settings, parse_theme_east_asia_lang, props_have_positive_sz, settings_part_id,
    should_drop_legacy_default_run_prop, style_id_from_props, styles_part_id,
    update_default_style_id,
};

impl StyleCascade {
    /// Builds a [`StyleCascade`] from `pkg`, `theme`, and `compat`.
    #[must_use]
    pub fn from_package(
        pkg: &OoxmlPackage,
        theme: &ThemeCatalog,
        compat: &CompatibilityProfile,
    ) -> Self {
        let styles_root = styles_part_id(pkg)
            .and_then(|id| pkg.part(&id))
            .map(|p| p.root.as_ref());
        let settings_root = settings_part_id(pkg)
            .and_then(|id| pkg.part(&id))
            .map(|p| p.root.as_ref());

        let doc_defaults = styles_root
            .map(|root| parse_doc_defaults(root, theme))
            .unwrap_or_default();
        let raw_defs = list_styles(pkg);
        let style_extras = styles_root
            .map(|root| collect_style_xml_extras(root, theme))
            .unwrap_or_default();

        let mut styles = BTreeMap::new();
        let mut default_p: Option<String> = None;
        let mut default_c: Option<String> = None;
        let mut default_t: Option<String> = None;

        for def in raw_defs.into_iter().take(MAX_STYLE_DEFINITIONS) {
            if !is_valid_style_id(&def.style_id) {
                continue;
            }
            update_default_style_id(
                def.kind,
                &def.style_id,
                def.is_default,
                &mut default_p,
                &mut default_c,
                &mut default_t,
            );
            let extra = style_extras.get(&def.style_id);
            let tabs = extra.map(|e| e.tabs.clone()).unwrap_or_default();
            let num_id = extra.and_then(|e| e.num_id.clone());
            let ilvl = extra.and_then(|e| e.ilvl);
            let table_margins = extra.map(|e| e.table_margins.clone()).unwrap_or_default();
            let r_pr_opentype =
                extra.map_or_else(OpenTypeFeatureSettings::default, |e| e.r_pr_opentype);
            let r_pr_variations = extra.map(|e| e.r_pr_variations.clone()).unwrap_or_default();
            let r_pr_text_effects = extra.and_then(|e| e.r_pr_text_effects.clone());
            let cond_r_pr_typo = extra.map(|e| e.cond_r_pr_typo.clone()).unwrap_or_default();
            let cond_r_pr_effects = extra
                .map(|e| e.cond_r_pr_effects.clone())
                .unwrap_or_default();
            let style_id_arc: Arc<str> = Arc::from(def.style_id.as_str());
            styles.insert(
                def.style_id.clone(),
                StyleEntry {
                    def,
                    style_id_arc,
                    tabs,
                    num_id,
                    ilvl,
                    table_margins,
                    r_pr_opentype,
                    r_pr_variations,
                    r_pr_text_effects,
                    cond_r_pr_typo,
                    cond_r_pr_effects,
                },
            );
        }

        let default_tab_stop_pt = parse_default_tab_stop_pt(settings_root);
        let kinsoku_settings = parse_kinsoku_settings(settings_root);
        let theme_east_asia_lang = parse_theme_east_asia_lang(settings_root);
        let mut cascade = Self {
            theme: theme.clone(),
            compat: *compat,
            doc_defaults,
            styles,
            default_paragraph_style_id: default_p,
            default_character_style_id: default_c,
            default_table_style_id: default_t,
            default_tab_stop_pt,
            kinsoku_settings,
            theme_east_asia_lang,
            default_ea_font_size_pt: 10.0,
            cache_token: [0u8; 32],
        };
        let default_style_id = cascade.default_paragraph_style_id.clone();
        cascade.default_ea_font_size_pt = f64::from(
            cascade
                .resolve_paragraph(default_style_id.as_deref(), None, None)
                .default_run_style
                .font_size_pt
                .max(1.0),
        );
        cascade.cache_token = cascade.compute_cache_token();
        cascade
    }

    /// Deterministic 256-bit digest covering styles, theme, and compatibility rules.
    #[must_use]
    pub const fn cache_token(&self) -> [u8; 32] {
        self.cache_token
    }

    /// Default tab interval in points (`w:defaultTabStop`, default 36.0 pt).
    #[must_use]
    pub const fn default_tab_stop_pt(&self) -> f64 {
        self.default_tab_stop_pt
    }

    /// Custom kinsoku line-breaking overrides from `word/settings.xml`.
    #[must_use]
    pub const fn kinsoku_settings(&self) -> &KinsokuSettings {
        &self.kinsoku_settings
    }

    /// Document default East Asian language tag from `w:themeFontLang/@w:eastAsia`.
    #[must_use]
    pub fn default_east_asia_lang(&self) -> Option<&str> {
        self.theme_east_asia_lang.as_deref()
    }

    /// Default East Asian font size (in points) from the default paragraph style / `docDefaults`.
    #[must_use]
    pub const fn default_ea_font_size_pt(&self) -> f64 {
        self.default_ea_font_size_pt
    }

    pub(crate) const fn theme(&self) -> &ThemeCatalog {
        &self.theme
    }

    pub(crate) fn table_style_chain_entries(
        &self,
        style_id: Option<&str>,
    ) -> Vec<(&StyleDefinition, &StyleTableMargins)> {
        self.table_style_chain(style_id)
            .into_iter()
            .map(|e| (&e.def, &e.table_margins))
            .collect()
    }

    /// Resolves the `w:numId` associated with `style_id` via its `basedOn` chain.
    #[must_use]
    pub fn style_num_id(&self, style_id: &str) -> Option<&str> {
        let mut current = Some(style_id);
        let mut visited = BTreeSet::new();
        while let Some(id) = current {
            if visited.len() >= MAX_STYLE_CHAIN_DEPTH || !visited.insert(id) {
                break;
            }
            let entry = self.styles.get(id)?;
            if let Some(num_id) = entry.num_id.as_deref() {
                return Some(num_id);
            }
            current = entry.def.based_on.as_deref();
        }
        None
    }

    /// Returns the direct `basedOn` parent style ID for `style_id`, if present.
    #[must_use]
    pub fn style_based_on(&self, style_id: &str) -> Option<&str> {
        self.styles
            .get(style_id)
            .and_then(|e| e.def.based_on.as_deref())
    }

    /// Resolves a paragraph's cascaded properties and inherited content/mark run styles.
    #[must_use]
    pub fn resolve_paragraph(
        &self,
        p_style_id: Option<&str>,
        direct_p_pr: Option<&OoxmlElement>,
        table_ctx: Option<&TableCellStyleContext<'_>>,
    ) -> ResolvedParagraphStyle {
        self.resolve_paragraph_for_markup_mode(
            p_style_id,
            direct_p_pr,
            table_ctx,
            MarkupViewMode::NoMarkup,
        )
    }

    /// Resolves a paragraph's cascaded properties for the requested [`MarkupViewMode`].
    #[must_use]
    pub fn resolve_paragraph_for_markup_mode(
        &self,
        p_style_id: Option<&str>,
        direct_p_pr: Option<&OoxmlElement>,
        table_ctx: Option<&TableCellStyleContext<'_>>,
        mode: MarkupViewMode,
    ) -> ResolvedParagraphStyle {
        let regions = table_ctx.map(active_table_regions);
        self.resolve_paragraph_with_regions_for_mode(
            p_style_id,
            direct_p_pr,
            table_ctx.and_then(|c| c.table_style_id),
            regions.as_deref(),
            mode,
        )
    }

    pub(crate) fn resolve_paragraph_with_regions_for_mode(
        &self,
        p_style_id: Option<&str>,
        direct_p_pr: Option<&OoxmlElement>,
        table_style_id: Option<&str>,
        regions: Option<&[TableStyleRegion]>,
        mode: MarkupViewMode,
    ) -> ResolvedParagraphStyle {
        let has_ppr_change = mode == MarkupViewMode::Original
            && direct_p_pr.is_some_and(|el| last_wml_child(el, "pPrChange").is_some());
        let effective_p_pr = effective_p_pr_for_mode(direct_p_pr, mode);
        let style_hint = if has_ppr_change { None } else { p_style_id };
        let direct_p_props = effective_p_pr
            .map(|el| extract_simple_wml_props(el, &["pBdr", "tabs", "pPrChange", "cnfStyle"]))
            .unwrap_or_default();
        let explicit_style_id = style_hint
            .filter(|id| is_valid_style_id(id))
            .or_else(|| style_id_from_props(&direct_p_props, "pStyle"));
        let p_chain = self.paragraph_chain(explicit_style_id);

        let merged_regions = regions.map(|regs| {
            effective_p_pr
                .and_then(|p| find_wml_child(p, "cnfStyle"))
                .map_or_else(|| regs.to_vec(), |cnf| merge_cnf_style_regions(regs, cnf))
        });
        let table_layers = merged_regions
            .as_deref()
            .map(|regs| self.collect_table_cell_layers_for_regions(table_style_id, regs));
        let strict_table = self
            .compat
            .applies(CompatibilityRule::StrictTableStyleHierarchy);
        let table_has_sz = table_layers
            .as_ref()
            .is_some_and(|layers| props_have_positive_sz(&layers.r_pr, "sz"));
        let table_has_sz_cs = table_layers
            .as_ref()
            .is_some_and(|layers| props_have_positive_sz(&layers.r_pr, "szCs"));

        let mut p_acc = ParagraphAccumulator::new(
            &self.theme,
            ParagraphCompatFlags {
                allow_contextual_spacing: self
                    .compat
                    .applies(CompatibilityRule::ContextualSpacingCollapse),
                fixed_paragraph_spacing: self
                    .compat
                    .applies(CompatibilityRule::FixedParagraphSpacing),
            },
        );
        p_acc.apply_doc_defaults(&self.doc_defaults);
        if let Some(ref tbl) = table_layers {
            p_acc.apply_table_layers(tbl);
        }
        for entry in &p_chain {
            let is_default_para = self.default_paragraph_style_id.as_deref()
                == Some(entry.def.style_id.as_str())
                && table_layers.is_some()
                && !strict_table;
            p_acc.apply_style_entry(entry, is_default_para);
        }
        if let Some(direct) = effective_p_pr {
            p_acc.apply_direct_element(direct, &direct_p_props);
        }

        let resolved_style_id = p_chain
            .last()
            .map(|e| Arc::clone(&e.style_id_arc))
            .or_else(|| explicit_style_id.map(Arc::from));

        let default_run_style = self.resolve_paragraph_content_run(
            table_layers.as_ref(),
            &p_chain,
            LegacyTableFilter {
                enabled: table_layers.is_some() && !strict_table,
                drop_sz: table_has_sz,
                drop_sz_cs: table_has_sz_cs,
            },
        );

        let mark_run_style = effective_p_pr
            .and_then(|ppr| find_wml_child(ppr, "rPr"))
            .filter(|rpr| !rpr.children.is_empty())
            .map(|mark_rpr| {
                Arc::new(self.resolve_run_for_markup_mode(
                    &default_run_style,
                    None,
                    Some(mark_rpr),
                    mode,
                ))
            });

        p_acc.finish(resolved_style_id, default_run_style, mark_run_style)
    }

    /// Resolves a run's formatting over `inherited_run`, applying an optional character style
    /// (`r_style_id` or `w:rPr/w:rStyle`) and direct `w:rPr` properties.
    #[must_use]
    pub fn resolve_run(
        &self,
        inherited_run: &ResolvedRunStyle,
        r_style_id: Option<&str>,
        direct_r_pr: Option<&OoxmlElement>,
    ) -> ResolvedRunStyle {
        self.resolve_run_for_markup_mode(
            inherited_run,
            r_style_id,
            direct_r_pr,
            MarkupViewMode::NoMarkup,
        )
    }

    /// Resolves a run's formatting for the requested [`MarkupViewMode`].
    #[must_use]
    pub fn resolve_run_for_markup_mode(
        &self,
        inherited_run: &ResolvedRunStyle,
        r_style_id: Option<&str>,
        direct_r_pr: Option<&OoxmlElement>,
        mode: MarkupViewMode,
    ) -> ResolvedRunStyle {
        let has_rpr_change = mode == MarkupViewMode::Original
            && direct_r_pr.is_some_and(|el| last_wml_child(el, "rPrChange").is_some());
        let effective_r_pr = effective_r_pr_for_mode(direct_r_pr, mode);
        let style_hint = if has_rpr_change { None } else { r_style_id };
        let direct_props = effective_r_pr
            .map(|el| extract_simple_wml_props(el, &["rPrChange"]))
            .unwrap_or_default();
        self.resolve_run_with_props_and_element(
            inherited_run,
            style_hint,
            &direct_props,
            effective_r_pr,
        )
    }

    /// Resolves a run's formatting over `inherited_run` using pre-extracted direct [`OoxmlProperty`] values.
    #[must_use]
    pub fn resolve_run_with_props(
        &self,
        inherited_run: &ResolvedRunStyle,
        r_style_id: Option<&str>,
        direct_props: &[OoxmlProperty],
    ) -> ResolvedRunStyle {
        self.resolve_run_with_props_and_element(inherited_run, r_style_id, direct_props, None)
    }

    pub(super) fn resolve_run_with_props_and_element(
        &self,
        inherited_run: &ResolvedRunStyle,
        r_style_id: Option<&str>,
        direct_props: &[OoxmlProperty],
        effective_r_pr: Option<&OoxmlElement>,
    ) -> ResolvedRunStyle {
        let explicit_r_style = r_style_id
            .filter(|id| is_valid_style_id(id))
            .or_else(|| style_id_from_props(direct_props, "rStyle"));
        let char_chain = explicit_r_style
            .map(|id| self.style_chain(id, StyleKind::Character))
            .unwrap_or_default();

        let mut acc = RunAccumulator::from_inherited(inherited_run);
        for entry in char_chain {
            if self.default_character_style_id.as_deref() == Some(entry.def.style_id.as_str()) {
                continue;
            }
            if !entry.def.r_pr.is_empty() {
                acc.apply_level(&entry.def.r_pr, ToggleRole::Xor, &self.theme);
            }
            acc.apply_typography(entry.r_pr_opentype, &entry.r_pr_variations);
            if let Some(fx) = &entry.r_pr_text_effects {
                acc.apply_text_effects(fx);
            }
        }
        if !direct_props.is_empty() {
            acc.apply_level(direct_props, ToggleRole::Direct, &self.theme);
        }
        if let Some(rpr) = effective_r_pr {
            acc.apply_r_pr_element(rpr, &self.theme);
        }
        acc.finish(&self.theme)
    }

    /// Returns an application-default run style (before `docDefaults`) or `docDefaults` run style.
    #[must_use]
    pub fn doc_defaults_run_style(&self) -> ResolvedRunStyle {
        let mut acc =
            RunAccumulator::new(self.compat.applies(CompatibilityRule::OptionalLigatures));
        acc.apply_level(&self.doc_defaults.r_pr, ToggleRole::Defaults, &self.theme);
        acc.apply_typography(self.doc_defaults.opentype, &self.doc_defaults.variations);
        if let Some(fx) = &self.doc_defaults.text_effects {
            acc.apply_text_effects(fx);
        }
        acc.finish(&self.theme)
    }

    /// Resolves the `LineNumber` character style when defined, starting from 9pt `#666666` fallback.
    #[must_use]
    pub fn resolve_line_number_character_style(&self) -> Option<ResolvedRunStyle> {
        let chain = self.style_chain("LineNumber", StyleKind::Character);
        if chain.is_empty() {
            return None;
        }
        let mut base = self.doc_defaults_run_style();
        base.font_size_pt = 9.0;
        base.color = Some(RgbColor::new(0x66, 0x66, 0x66));
        Some(self.resolve_run(&base, Some("LineNumber"), None))
    }

    pub(super) fn resolve_paragraph_content_run(
        &self,
        table_layers: Option<&TableCellLayers>,
        p_chain: &[&StyleEntry],
        legacy_filter: LegacyTableFilter,
    ) -> ResolvedRunStyle {
        let mut acc =
            RunAccumulator::new(self.compat.applies(CompatibilityRule::OptionalLigatures));
        acc.apply_level(&self.doc_defaults.r_pr, ToggleRole::Defaults, &self.theme);
        acc.apply_typography(self.doc_defaults.opentype, &self.doc_defaults.variations);
        if let Some(fx) = &self.doc_defaults.text_effects {
            acc.apply_text_effects(fx);
        }
        if let Some(tbl) = table_layers {
            for layer in &tbl.run_layers {
                if !layer.r_pr.is_empty() {
                    acc.apply_level(&layer.r_pr, ToggleRole::Xor, &self.theme);
                }
                acc.apply_typography(layer.opentype, &layer.variations);
                if let Some(fx) = &layer.text_effects {
                    acc.apply_text_effects(fx);
                }
            }
        }
        for entry in p_chain {
            let is_default_para =
                self.default_paragraph_style_id.as_deref() == Some(entry.def.style_id.as_str());
            if legacy_filter.enabled && is_default_para {
                let filtered: Vec<OoxmlProperty> = entry
                    .def
                    .r_pr
                    .iter()
                    .filter(|prop| !should_drop_legacy_default_run_prop(prop, legacy_filter))
                    .cloned()
                    .collect();
                if !filtered.is_empty() {
                    acc.apply_level(&filtered, ToggleRole::Xor, &self.theme);
                }
            } else if !entry.def.r_pr.is_empty() {
                acc.apply_level(&entry.def.r_pr, ToggleRole::Xor, &self.theme);
            }
            acc.apply_typography(entry.r_pr_opentype, &entry.r_pr_variations);
            if let Some(fx) = &entry.r_pr_text_effects {
                acc.apply_text_effects(fx);
            }
        }
        acc.finish(&self.theme)
    }

    pub(super) fn paragraph_chain(&self, style_id: Option<&str>) -> Vec<&StyleEntry> {
        if let Some(id) = style_id {
            let chain = self.style_chain(id, StyleKind::Paragraph);
            if !chain.is_empty() {
                return chain;
            }
        }
        if let Some(default_id) = self.default_paragraph_style_id.as_deref() {
            return self.style_chain(default_id, StyleKind::Paragraph);
        }
        Vec::new()
    }

    pub(super) fn style_chain(&self, style_id: &str, expected_kind: StyleKind) -> Vec<&StyleEntry> {
        let Some(tip) = self.styles.get(style_id) else {
            return Vec::new();
        };
        if tip.def.kind != expected_kind {
            return Vec::new();
        }
        let mut tip_first = Vec::new();
        let mut visited = BTreeSet::new();
        let mut current = Some(style_id);
        while let Some(id) = current {
            if tip_first.len() >= MAX_STYLE_CHAIN_DEPTH || !visited.insert(id) {
                break;
            }
            let Some(entry) = self.styles.get(id) else {
                break;
            };
            if entry.def.kind != expected_kind {
                break;
            }
            tip_first.push(entry);
            current = entry.def.based_on.as_deref();
        }
        tip_first.reverse();
        tip_first
    }

    pub(super) fn collect_table_cell_layers_for_regions(
        &self,
        table_style_id: Option<&str>,
        regions: &[TableStyleRegion],
    ) -> TableCellLayers {
        let chain = self.table_style_chain(table_style_id);
        let mut layers = TableCellLayers::default();
        if chain.is_empty() {
            return layers;
        }
        for entry in &chain {
            layers.p_pr.extend(entry.def.p_pr.iter().cloned());
            layers.p_borders.extend(entry.def.p_borders.iter().cloned());
            layers.r_pr.extend(entry.def.r_pr.iter().cloned());
            layers.run_layers.push(TableRunLayer {
                r_pr: entry.def.r_pr.clone(),
                opentype: entry.r_pr_opentype,
                variations: entry.r_pr_variations.clone(),
                text_effects: entry.r_pr_text_effects.clone(),
            });
        }
        for &region in regions {
            for entry in &chain {
                for cond in &entry.def.tbl_style_pr {
                    if cond.region == region {
                        layers.p_pr.extend(cond.p_pr.iter().cloned());
                        layers.r_pr.extend(cond.r_pr.iter().cloned());
                        let (ot, vars) = entry
                            .cond_r_pr_typo
                            .iter()
                            .find(|(r, _, _)| *r == region)
                            .map_or_else(
                                || (OpenTypeFeatureSettings::default(), Vec::new()),
                                |(_, o, v)| (*o, v.clone()),
                            );
                        let fx = entry
                            .cond_r_pr_effects
                            .iter()
                            .find(|(r, _)| *r == region)
                            .map(|(_, f)| Arc::clone(f));
                        layers.run_layers.push(TableRunLayer {
                            r_pr: cond.r_pr.clone(),
                            opentype: ot,
                            variations: vars,
                            text_effects: fx,
                        });
                    }
                }
            }
        }
        layers
    }

    pub(super) fn table_style_chain(&self, style_id: Option<&str>) -> Vec<&StyleEntry> {
        if let Some(id) = style_id
            && is_valid_style_id(id)
        {
            let chain = self.style_chain(id, StyleKind::Table);
            if !chain.is_empty() {
                return chain;
            }
        }
        if let Some(default_id) = self.default_table_style_id.as_deref() {
            return self.style_chain(default_id, StyleKind::Table);
        }
        Vec::new()
    }

    pub(super) fn compute_cache_token(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        self.theme.update_hash(&mut hasher);
        hasher.update([
            u8::from(self.compat.applies(CompatibilityRule::OptionalLigatures)),
            u8::from(
                self.compat
                    .applies(CompatibilityRule::StrictTableStyleHierarchy),
            ),
            u8::from(
                self.compat
                    .applies(CompatibilityRule::FixedParagraphSpacing),
            ),
            u8::from(
                self.compat
                    .applies(CompatibilityRule::IgnoreIndentAsNumberingTabStop),
            ),
            u8::from(
                self.compat
                    .applies(CompatibilityRule::AdjustLineHeightInTable),
            ),
            u8::from(
                self.compat
                    .applies(CompatibilityRule::PreserveExactLineBaseline),
            ),
            u8::from(
                self.compat
                    .applies(CompatibilityRule::ContextualSpacingCollapse),
            ),
        ]);
        hasher.update(self.default_tab_stop_pt.to_bits().to_le_bytes());
        hash_opt_str(&mut hasher, self.default_paragraph_style_id.as_deref());
        hash_opt_str(&mut hasher, self.default_character_style_id.as_deref());
        hash_opt_str(&mut hasher, self.default_table_style_id.as_deref());
        hash_doc_defaults(&mut hasher, &self.doc_defaults);
        hasher.update((self.styles.len() as u64).to_le_bytes());
        for (id, entry) in &self.styles {
            hash_style_entry(&mut hasher, id, entry);
        }
        if !self.kinsoku_settings.is_empty() {
            hash_kinsoku_settings(&mut hasher, &self.kinsoku_settings);
        }
        if let Some(ref ea_lang) = self.theme_east_asia_lang {
            hasher.update([1]);
            hash_opt_str(&mut hasher, Some(ea_lang.as_str()));
        }
        hasher.finalize().into()
    }
}
