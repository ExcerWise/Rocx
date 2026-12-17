use super::{
    AbstractNumDef, Arc, BTreeMap, BTreeSet, CompatibilityProfile, CompatibilityRule,
    MAX_LIST_VALUE, MAX_NUM_STYLE_LINK_HOPS, MAX_STYLE_ID_LEN, MultiLevelType, NumberFormat,
    NumberingCounterSnapshot, NumberingLevel, NumberingResolver, NumberingSuffix, OoxmlElement,
    OoxmlPackage, PartId, ResolvedListItem, ResolvedPicBullet, ResolvedRunStyle, StyleCascade,
    TargetMode, compute_explicit_numbering_tab_stop, compute_numbering_tab_stop,
    find_numbering_part, format_marker_text, lvl_restart_trigger_ilvl, parse_numbering_root,
};

impl NumberingResolver {
    /// Parses `word/numbering.xml` (resolved via `REL_TYPE_NUMBERING` or fallback path) and
    /// prepares a fresh story counter resolver.
    #[must_use]
    pub fn from_package(
        pkg: &OoxmlPackage,
        compat: &CompatibilityProfile,
        cascade: &StyleCascade,
    ) -> Self {
        let part = find_numbering_part(pkg);
        let root = part.map(|p| p.root.as_ref());
        let mut resolver = Self::from_root(root, compat, cascade);
        if let Some(p) = part {
            let valid_rels: BTreeSet<String> = pkg
                .relationships()
                .for_owner(Some(&p.part_id))
                .iter()
                .filter(|r| r.target_mode == TargetMode::Internal && r.resolved_target.is_some())
                .map(|r| r.id.clone())
                .collect();
            resolver.numbering_part_id = Some(p.part_id.clone());
            resolver.valid_pic_rel_ids = Some(valid_rels);
        }
        resolver
    }

    /// Parses a [`NumberingResolver`] from an optional `w:numbering` root element.
    #[must_use]
    pub fn from_root(
        numbering_root: Option<&OoxmlElement>,
        compat: &CompatibilityProfile,
        cascade: &StyleCascade,
    ) -> Self {
        let parsed = numbering_root.map(parse_numbering_root).unwrap_or_default();
        let mut style_links = BTreeMap::new();
        for (abs_id, def) in &parsed.abstract_nums {
            if let Some(ref sl) = def.style_link {
                style_links
                    .entry(sl.clone())
                    .or_insert_with(|| abs_id.clone());
            }
        }
        Self {
            abstract_nums: parsed.abstract_nums,
            nums: parsed.nums,
            pic_bullets: parsed.pic_bullets,
            style_links,
            numbering_part_id: PartId::new("word/numbering.xml").ok(),
            valid_pic_rel_ids: None,
            compat: *compat,
            cascade: cascade.clone(),
            counters: BTreeMap::new(),
            initialized: BTreeMap::new(),
            restarted_overrides: BTreeSet::new(),
        }
    }

    /// Resets all running list counters back to initial uninitialized state.
    pub fn reset(&mut self) {
        self.counters.clear();
        self.initialized.clear();
        self.restarted_overrides.clear();
    }

    /// Saves a snapshot of current counter state.
    #[must_use]
    pub fn snapshot(&self) -> NumberingCounterSnapshot {
        NumberingCounterSnapshot {
            counters: self.counters.clone(),
            initialized: self.initialized.clone(),
            restarted_overrides: self.restarted_overrides.clone(),
        }
    }

    /// Restores counter state from a previous [`NumberingCounterSnapshot`].
    pub fn restore(&mut self, snapshot: NumberingCounterSnapshot) {
        self.counters = snapshot.counters;
        self.initialized = snapshot.initialized;
        self.restarted_overrides = snapshot.restarted_overrides;
    }

    /// Returns the [`MultiLevelType`] for `num_id`, following `w:numStyleLink`/`w:styleLink`.
    #[must_use]
    pub fn multi_level_type(&self, num_id: &str) -> Option<MultiLevelType> {
        let num = self.nums.get(num_id)?;
        let abs = self.follow_style_links(&num.abstract_num_id)?;
        Some(abs.multi_level_type)
    }

    /// Resolves `(abstractNumId, NumberingLevel)` for `(num_id, ilvl)`, following
    /// `w:numStyleLink`/`w:styleLink` delegation, `w:multiLevelType="singleLevel"` fallback,
    /// and `w:lvlOverride` replacements.
    #[must_use]
    pub fn resolve_level(&self, num_id: &str, ilvl: u8) -> Option<(&str, &NumberingLevel)> {
        self.resolve_level_effective(num_id, ilvl)
            .map(|(abs_id, lvl, _, _)| (abs_id, lvl))
    }

    pub(super) fn resolve_level_effective(
        &self,
        num_id: &str,
        ilvl: u8,
    ) -> Option<(&str, &NumberingLevel, MultiLevelType, u8)> {
        if ilvl > 8 || num_id.is_empty() || num_id == "0" || num_id.len() > MAX_STYLE_ID_LEN {
            return None;
        }
        let num = self.nums.get(num_id)?;
        let abstract_def = self.follow_style_links(&num.abstract_num_id)?;
        if let Some(ov) = num.overrides.get(&ilvl)
            && let Some(ref replaced) = ov.level
        {
            return Some((
                &abstract_def.abstract_num_id,
                replaced,
                abstract_def.multi_level_type,
                ilvl,
            ));
        }
        if let Some(level) = abstract_def.levels.get(&ilvl) {
            return Some((
                &abstract_def.abstract_num_id,
                level,
                abstract_def.multi_level_type,
                ilvl,
            ));
        }
        if abstract_def.multi_level_type == MultiLevelType::SingleLevel && ilvl > 0 {
            if let Some(ov0) = num.overrides.get(&0)
                && let Some(ref replaced0) = ov0.level
            {
                return Some((
                    &abstract_def.abstract_num_id,
                    replaced0,
                    MultiLevelType::SingleLevel,
                    0,
                ));
            }
            if let Some(level0) = abstract_def.levels.get(&0) {
                return Some((
                    &abstract_def.abstract_num_id,
                    level0,
                    MultiLevelType::SingleLevel,
                    0,
                ));
            }
        }
        None
    }

    /// Advances counters for `(num_id, ilvl)` using document defaults as marker base style.
    pub fn advance(&mut self, num_id: &str, ilvl: u8) -> Option<ResolvedListItem> {
        let base_run = self.cascade.doc_defaults_run_style();
        self.advance_with_inherited(num_id, ilvl, &base_run)
    }

    /// Advances counters for `(num_id, ilvl)` and resolves the marker run style on top of
    /// `inherited_mark`.
    pub fn advance_with_inherited(
        &mut self,
        num_id: &str,
        ilvl: u8,
        inherited_mark: &ResolvedRunStyle,
    ) -> Option<ResolvedListItem> {
        let (abstract_id, level, multi_level_type, eff_ilvl) = {
            let (abs_id, lvl, mlt, eff) = self.resolve_level_effective(num_id, ilvl)?;
            (abs_id.to_owned(), lvl.clone(), mlt, eff)
        };

        let starts = self.effective_starts_for_num(num_id);
        let formats = self.effective_formats_for_num(num_id);
        let custom_formats = self.effective_custom_formats_for_num(num_id);
        let has_start_override = self
            .nums
            .get(num_id)
            .and_then(|n| n.overrides.get(&eff_ilvl))
            .is_some_and(|ov| ov.start_override.is_some());

        self.ensure_counter_slots(&abstract_id);

        if has_start_override
            && self
                .restarted_overrides
                .insert((num_id.to_owned(), eff_ilvl))
            && let Some(init) = self.initialized.get_mut(&abstract_id)
        {
            init[usize::from(eff_ilvl)] = false;
        }

        self.restart_deeper_levels(&abstract_id, num_id, eff_ilvl);
        self.count_skipped_parents(&abstract_id, eff_ilvl, &starts);

        let idx = usize::from(eff_ilvl);
        let counters_vec = self.counters.get_mut(&abstract_id)?;
        let init_vec = self.initialized.get_mut(&abstract_id)?;
        if !init_vec[idx] {
            counters_vec[idx] = starts[idx];
            init_vec[idx] = true;
        } else {
            counters_vec[idx] = counters_vec[idx].saturating_add(1).min(MAX_LIST_VALUE);
        }

        let counters_snapshot = *counters_vec;
        let init_snapshot = *init_vec;
        let mut expand_counters = counters_snapshot;
        for (i, is_init) in init_snapshot.iter().enumerate() {
            if !*is_init {
                expand_counters[i] = starts[i];
            }
        }

        let marker_run_style =
            self.cascade
                .resolve_run_with_props(inherited_mark, None, &level.r_pr);
        let pic_bullet = self.resolve_pic_bullet(&level);
        let marker_text = if pic_bullet.is_some() || level.vanish {
            String::new()
        } else {
            format_marker_text(
                &level,
                &expand_counters,
                &formats,
                &custom_formats,
                &marker_run_style,
            )
        };
        let uses_indent_tab_stop = level.suff == NumberingSuffix::Tab
            && !self
                .compat
                .applies(CompatibilityRule::IgnoreIndentAsNumberingTabStop);
        let explicit_numbering_tab_stop_pt = compute_explicit_numbering_tab_stop(&level);
        let numbering_tab_stop_pt = compute_numbering_tab_stop(&level, uses_indent_tab_stop);

        Some(ResolvedListItem {
            num_id: num_id.to_owned(),
            abstract_num_id: abstract_id,
            ilvl: eff_ilvl,
            num_fmt: level.num_fmt,
            multi_level_type,
            marker_text,
            ordinal: (level.num_fmt != NumberFormat::Bullet
                && level.num_fmt != NumberFormat::None
                && pic_bullet.is_none())
            .then_some(counters_snapshot[idx]),
            pic_bullet,
            marker_align: level.lvl_jc,
            suffix: level.suff,
            indent: level.indent,
            uses_indent_tab_stop,
            numbering_tab_stop_pt,
            explicit_numbering_tab_stop_pt,
            marker_run_style,
            counters: counters_snapshot,
            p_style: level.p_style,
        })
    }

    pub(super) fn resolve_pic_bullet(&self, level: &NumberingLevel) -> Option<ResolvedPicBullet> {
        let pb_id = level.pic_bullet_id.as_deref()?;
        let def = self.pic_bullets.get(pb_id)?;
        let part_id = self.numbering_part_id.as_ref()?.clone();
        if let Some(ref valid_rels) = self.valid_pic_rel_ids
            && !valid_rels.contains(&def.rel_id)
        {
            return None;
        }
        Some(ResolvedPicBullet {
            numbering_part_id: part_id,
            rel_id: Arc::from(def.rel_id.as_str()),
            width_pt: def.width_pt,
            height_pt: def.height_pt,
        })
    }

    pub(super) fn follow_style_links<'a>(
        &'a self,
        abstract_num_id: &str,
    ) -> Option<&'a AbstractNumDef> {
        let mut current = self.abstract_nums.get(abstract_num_id)?;
        let mut visited = BTreeSet::new();
        for _ in 0..MAX_NUM_STYLE_LINK_HOPS {
            if !visited.insert(current.abstract_num_id.clone()) {
                return None;
            }
            if let Some(ref style_id) = current.num_style_link {
                current = self.resolve_abstract_by_style_id(style_id)?;
                continue;
            }
            if current.levels.is_empty()
                && let Some(ref style_id) = current.style_link
                && let Some(next) = self.resolve_abstract_by_style_id(style_id)
                && next.abstract_num_id != current.abstract_num_id
            {
                current = next;
                continue;
            }
            return Some(current);
        }
        None
    }

    pub(super) fn resolve_abstract_by_style_id(&self, style_id: &str) -> Option<&AbstractNumDef> {
        if let Some(linked_num_id) = self.cascade.style_num_id(style_id)
            && let Some(linked_num) = self.nums.get(linked_num_id)
            && let Some(abs) = self.abstract_nums.get(&linked_num.abstract_num_id)
        {
            return Some(abs);
        }
        let mut cur = Some(style_id);
        let mut seen = BTreeSet::new();
        for _ in 0..MAX_NUM_STYLE_LINK_HOPS {
            let sid = cur?;
            if !seen.insert(sid) {
                break;
            }
            if let Some(abs_id) = self.style_links.get(sid)
                && let Some(abs) = self.abstract_nums.get(abs_id)
            {
                return Some(abs);
            }
            cur = self.cascade.style_based_on(sid);
        }
        None
    }

    pub(super) fn ensure_counter_slots(&mut self, abstract_id: &str) {
        if !self.counters.contains_key(abstract_id) {
            self.counters.insert(abstract_id.to_owned(), [0; 9]);
        }
        if !self.initialized.contains_key(abstract_id) {
            self.initialized.insert(abstract_id.to_owned(), [false; 9]);
        }
    }

    pub(super) fn effective_starts_for_num(&self, num_id: &str) -> [u32; 9] {
        let mut starts = [1u32; 9];
        let num = self.nums.get(num_id);
        for (i, slot) in starts.iter_mut().enumerate() {
            let ilvl = i as u8;
            if let Some((_, lvl)) = self.resolve_level(num_id, ilvl) {
                let ov = num.and_then(|n| n.overrides.get(&ilvl));
                *slot = match ov {
                    Some(o) if o.level_has_explicit_start => {
                        o.level.as_ref().map_or(lvl.start, |l| l.start)
                    }
                    Some(o) => o.start_override.unwrap_or(lvl.start),
                    None => lvl.start,
                };
            }
        }
        starts
    }

    pub(super) fn effective_formats_for_num(&self, num_id: &str) -> [NumberFormat; 9] {
        let mut formats = [NumberFormat::Decimal; 9];
        for (i, slot) in formats.iter_mut().enumerate() {
            if let Some((_, lvl)) = self.resolve_level(num_id, i as u8) {
                *slot = lvl.num_fmt;
            }
        }
        formats
    }

    pub(super) fn effective_custom_formats_for_num(&self, num_id: &str) -> [Option<String>; 9] {
        let mut out: [Option<String>; 9] = Default::default();
        for (i, slot) in out.iter_mut().enumerate() {
            if let Some((_, lvl)) = self.resolve_level(num_id, i as u8) {
                *slot = lvl.num_fmt_custom.clone();
            }
        }
        out
    }

    pub(super) fn restart_deeper_levels(&mut self, abstract_id: &str, num_id: &str, ilvl: u8) {
        let mut triggers = [false; 9];
        for deeper in (ilvl + 1)..=8 {
            if let Some((_, deeper_lvl)) = self.resolve_level(num_id, deeper)
                && let Some(trigger_ilvl) = lvl_restart_trigger_ilvl(deeper, deeper_lvl.lvl_restart)
                && ilvl <= trigger_ilvl
            {
                triggers[usize::from(deeper)] = true;
            }
        }
        if let Some(init_vec) = self.initialized.get_mut(abstract_id) {
            for (i, should_reset) in triggers.iter().enumerate() {
                if *should_reset {
                    init_vec[i] = false;
                }
            }
        }
    }

    pub(super) fn count_skipped_parents(&mut self, abstract_id: &str, ilvl: u8, starts: &[u32; 9]) {
        let Some(counters_vec) = self.counters.get_mut(abstract_id) else {
            return;
        };
        let Some(init_vec) = self.initialized.get_mut(abstract_id) else {
            return;
        };
        for parent in 0..usize::from(ilvl) {
            if !init_vec[parent] {
                counters_vec[parent] = starts[parent];
                init_vec[parent] = true;
            }
        }
    }
}
