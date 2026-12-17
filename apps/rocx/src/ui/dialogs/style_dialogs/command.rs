use super::{
    BTreeMap, Catalog, CommandId, CommandRequest, EditorSession, StyleKind, TableRegionDraft,
    TableStyleDialogState, TableStyleRegion, Value, active_table_style_at_caret, cmd_req,
    extract_band_size_text, json, list_styles, normalize_hex_or_auto, parse_bounded_usize,
    sanitize_table_style_id, table_region_key,
};

impl TableStyleDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession, style_id: Option<&str>) -> Self {
        let styles = list_styles(session.package());
        let mut style_defs = BTreeMap::new();
        let mut ids = Vec::new();
        for def in styles {
            if def.kind == StyleKind::Table {
                ids.push(def.style_id.clone());
                style_defs.insert(def.style_id.clone(), def);
            }
        }
        let caret_tbl_style = active_table_style_at_caret(session);
        let chosen = style_id
            .filter(|id| style_defs.contains_key(*id))
            .map(ToOwned::to_owned)
            .or_else(|| {
                caret_tbl_style
                    .as_deref()
                    .filter(|id| style_defs.contains_key(*id))
                    .map(ToOwned::to_owned)
            })
            .or_else(|| ids.first().cloned())
            .unwrap_or_else(|| "TableGrid".to_owned());
        let can_apply_to_table = CommandId::new("table.properties")
            .ok()
            .is_some_and(|cid| session.can_execute(&cid).enabled);
        let mut st = Self {
            table_style_ids: if ids.is_empty() {
                vec![chosen.clone()]
            } else {
                ids
            },
            style_id: chosen,
            can_apply_to_table,
            style_defs,
            ..Self::default()
        };
        st.load_style_band_sizes();
        st.load_region_fields();
        st
    }

    pub fn select_style(&mut self, style_id: String) {
        self.style_id = style_id;
        self.remove_region = false;
        self.validation_error = None;
        self.staged_regions.clear();
        self.load_style_band_sizes();
        self.load_region_fields();
    }

    pub fn select_region(&mut self, region: Option<TableStyleRegion>) {
        if region != self.region {
            self.snapshot_active_region();
            self.region = region;
            self.validation_error = None;
            self.load_region_fields();
        } else {
            self.validation_error = None;
        }
    }

    pub(super) fn load_style_band_sizes(&mut self) {
        let Some(def) = self.style_defs.get(&self.style_id) else {
            return;
        };
        self.row_band_size_text = extract_band_size_text(&def.tbl_pr, "tblStyleRowBandSize");
        self.col_band_size_text = extract_band_size_text(&def.tbl_pr, "tblStyleColBandSize");
    }

    pub(super) fn snapshot_active_region(&mut self) {
        let key = table_region_key(self.region);
        let current = TableRegionDraft::from_state(self);
        let initial =
            TableRegionDraft::from_style_def(self.style_defs.get(&self.style_id), self.region);
        if current == initial {
            self.staged_regions.remove(&key);
        } else {
            self.staged_regions.insert(key, current);
        }
    }

    pub fn load_region_fields(&mut self) {
        let key = table_region_key(self.region);
        if let Some(staged) = self.staged_regions.get(&key) {
            staged.clone().apply_to_state(self);
            return;
        }
        if !self.style_defs.contains_key(&self.style_id) {
            return;
        }
        TableRegionDraft::from_style_def(self.style_defs.get(&self.style_id), self.region)
            .apply_to_state(self);
    }

    pub(super) fn band_sizes_modified(&self) -> bool {
        self.style_defs.get(&self.style_id).map_or_else(
            || self.row_band_size_text != "1" || self.col_band_size_text != "1",
            |def| {
                self.row_band_size_text
                    != extract_band_size_text(&def.tbl_pr, "tblStyleRowBandSize")
                    || self.col_band_size_text
                        != extract_band_size_text(&def.tbl_pr, "tblStyleColBandSize")
            },
        )
    }

    pub(super) fn effective_region_draft(
        &self,
        region: Option<TableStyleRegion>,
    ) -> TableRegionDraft {
        if region == self.region {
            return TableRegionDraft::from_state(self);
        }
        if let Some(staged) = self.staged_regions.get(&table_region_key(region)) {
            return staged.clone();
        }
        TableRegionDraft::from_style_def(self.style_defs.get(&self.style_id), region)
    }

    pub(super) fn staged_conditional_drafts(&self) -> Vec<(TableStyleRegion, TableRegionDraft)> {
        let mut out: BTreeMap<&'static str, (TableStyleRegion, TableRegionDraft)> = BTreeMap::new();
        for (&key, draft) in &self.staged_regions {
            if let Some(reg) = key.and_then(TableStyleRegion::from_wml_str)
                && !draft.remove_region
            {
                out.insert(reg.as_wml_str(), (reg, draft.clone()));
            }
        }
        if let Some(active_reg) = self.region {
            let active = TableRegionDraft::from_state(self);
            let initial = TableRegionDraft::from_style_def(
                self.style_defs.get(&self.style_id),
                Some(active_reg),
            );
            if active != initial {
                if active.remove_region {
                    out.remove(active_reg.as_wml_str());
                } else {
                    out.insert(active_reg.as_wml_str(), (active_reg, active));
                }
            } else {
                out.remove(active_reg.as_wml_str());
            }
        }
        out.into_values().collect()
    }

    pub(super) fn build_conditional_json(
        region: TableStyleRegion,
        draft: &TableRegionDraft,
        cat: &Catalog,
    ) -> Result<Value, String> {
        let mut entry = serde_json::Map::new();
        entry.insert("region".to_owned(), json!(region.as_wml_str()));
        if let Some(fill) = normalize_hex_or_auto(&draft.cell_fill_hex, true, cat)? {
            entry.insert("cellFillHex".to_owned(), json!(fill));
        }
        if let Some(fill) = normalize_hex_or_auto(&draft.tbl_fill_hex, true, cat)? {
            entry.insert("tblFillHex".to_owned(), json!(fill));
        }
        if let Some(b) = draft.build_borders_json(false, cat)? {
            entry.insert("tcBorders".to_owned(), json!(b));
        }
        let r_pr = draft.build_r_pr_vec(cat)?;
        if !r_pr.is_empty() {
            entry.insert("rPr".to_owned(), json!(r_pr));
        }
        if !draft.cell_vertical_align.is_empty() {
            entry.insert(
                "cellVerticalAlign".to_owned(),
                json!(draft.cell_vertical_align),
            );
        }
        Ok(Value::Object(entry))
    }

    pub(super) fn draft_to_modify_command(
        &self,
        region: Option<TableStyleRegion>,
        draft: &TableRegionDraft,
        cat: &Catalog,
    ) -> Result<CommandRequest, String> {
        let cell_fill = normalize_hex_or_auto(&draft.cell_fill_hex, true, cat)?;
        let tbl_fill = normalize_hex_or_auto(&draft.tbl_fill_hex, true, cat)?;
        let borders = draft.build_borders_json(false, cat)?;
        let r_pr = draft.build_r_pr_vec(cat)?;

        let mut patch = serde_json::Map::new();
        patch.insert("region".to_owned(), json!(region));
        patch.insert("removeRegion".to_owned(), json!(draft.remove_region));
        patch.insert("cellFillHex".to_owned(), json!(cell_fill));
        patch.insert("tblFillHex".to_owned(), json!(tbl_fill));
        if let Some(b) = borders {
            patch.insert("tcBorders".to_owned(), json!(b));
        }
        if !draft.cell_vertical_align.is_empty() {
            patch.insert(
                "cellVerticalAlign".to_owned(),
                json!(draft.cell_vertical_align),
            );
        } else if region.is_some() || self.style_defs.contains_key(&self.style_id) {
            patch.insert("cellVerticalAlign".to_owned(), Value::Null);
        }
        if !r_pr.is_empty() || draft.had_region_r_pr {
            patch.insert("rPr".to_owned(), json!(r_pr));
        }
        if region.is_none() {
            let rb = parse_bounded_usize(&self.row_band_size_text, 1, 8, cat)?;
            let cb = parse_bounded_usize(&self.col_band_size_text, 1, 8, cat)?;
            patch.insert("rowBandSize".to_owned(), json!(rb));
            patch.insert("colBandSize".to_owned(), json!(cb));
        }

        Ok(cmd_req(
            "style.modifyTableStyle",
            json!({
                "styleId": self.style_id,
                "patch": Value::Object(patch),
            }),
        ))
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let active = TableRegionDraft::from_state(self);
        self.draft_to_modify_command(self.region, &active, cat)
    }

    pub fn to_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let mut drafts: BTreeMap<
            Option<&'static str>,
            (Option<TableStyleRegion>, TableRegionDraft),
        > = BTreeMap::new();
        for (&key, draft) in &self.staged_regions {
            let reg = key.and_then(TableStyleRegion::from_wml_str);
            if key.is_none() || reg.is_some() {
                drafts.insert(key, (reg, draft.clone()));
            }
        }
        if self.region.is_some() && self.band_sizes_modified() && !drafts.contains_key(&None) {
            let base_draft =
                TableRegionDraft::from_style_def(self.style_defs.get(&self.style_id), None);
            drafts.insert(None, (None, base_draft));
        }
        let active_key = table_region_key(self.region);
        let active = TableRegionDraft::from_state(self);
        let initial =
            TableRegionDraft::from_style_def(self.style_defs.get(&self.style_id), self.region);
        let active_dirty =
            active != initial || (self.region.is_none() && self.band_sizes_modified());
        if active_dirty {
            drafts.insert(active_key, (self.region, active));
        } else {
            drafts.remove(&active_key);
            if drafts.is_empty() {
                drafts.insert(active_key, (self.region, active));
            }
        }
        let mut cmds = Vec::with_capacity(drafts.len());
        for (_, (region, draft)) in drafts {
            cmds.push(self.draft_to_modify_command(region, &draft, cat)?);
        }
        Ok(cmds)
    }

    pub fn to_create_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let trimmed_name = self.new_style_name.trim();
        let name = if trimmed_name.is_empty() {
            return Err(cat.translate("validation.requiredField"));
        } else {
            trimmed_name.to_owned()
        };
        let new_id = if self.new_style_id.trim().is_empty() {
            sanitize_table_style_id(&name, &self.table_style_ids, "CustomTableStyle")
        } else {
            sanitize_table_style_id(
                self.new_style_id.trim(),
                &self.table_style_ids,
                "CustomTableStyle",
            )
        };
        let rb = parse_bounded_usize(&self.row_band_size_text, 1, 8, cat)?;
        let cb = parse_bounded_usize(&self.col_band_size_text, 1, 8, cat)?;
        let base_draft = self.effective_region_draft(None);
        let cell_fill = normalize_hex_or_auto(&base_draft.cell_fill_hex, true, cat)?;
        let tbl_fill = normalize_hex_or_auto(&base_draft.tbl_fill_hex, true, cat)?;
        let r_pr = base_draft.build_r_pr_vec(cat)?;
        let borders = base_draft.build_borders_json(true, cat)?;
        let staged_conds = self.staged_conditional_drafts();
        let mut cond_vals = Vec::with_capacity(staged_conds.len());
        for (reg, draft) in staged_conds {
            cond_vals.push(Self::build_conditional_json(reg, &draft, cat)?);
        }

        let mut payload = serde_json::Map::new();
        payload.insert("styleId".to_owned(), json!(new_id));
        payload.insert("name".to_owned(), json!(name));
        payload.insert("rowBandSize".to_owned(), json!(rb));
        payload.insert("colBandSize".to_owned(), json!(cb));
        if let Some(fill) = cell_fill {
            payload.insert("cellFillHex".to_owned(), json!(fill));
        }
        if let Some(fill) = tbl_fill {
            payload.insert("tblFillHex".to_owned(), json!(fill));
        }
        if let Some(b) = borders {
            payload.insert("tblBorders".to_owned(), json!(b));
        }
        if !r_pr.is_empty() {
            payload.insert("rPr".to_owned(), json!(r_pr));
        }
        if !base_draft.cell_vertical_align.is_empty() {
            payload.insert(
                "cellVerticalAlign".to_owned(),
                json!(base_draft.cell_vertical_align),
            );
        }
        if !cond_vals.is_empty() {
            payload.insert("conditionals".to_owned(), Value::Array(cond_vals));
        }
        Ok(cmd_req("style.createTableStyle", Value::Object(payload)))
    }

    pub fn to_duplicate_command(&self) -> CommandRequest {
        let source_name = self
            .style_defs
            .get(&self.style_id)
            .map_or(self.style_id.as_str(), |d| d.name.as_str());
        let new_name = if self.new_style_name.trim().is_empty() {
            format!("{source_name} Copy")
        } else {
            self.new_style_name.trim().to_owned()
        };
        let id_seed = if self.new_style_id.trim().is_empty() {
            format!("{}Copy", self.style_id)
        } else {
            self.new_style_id.trim().to_owned()
        };
        let new_id = sanitize_table_style_id(&id_seed, &self.table_style_ids, "TableStyleCopy");
        cmd_req(
            "style.duplicateTableStyle",
            json!({
                "sourceStyleId": self.style_id,
                "newStyleId": new_id,
                "newName": new_name,
            }),
        )
    }

    #[must_use]
    pub fn to_apply_to_table_command(&self) -> CommandRequest {
        cmd_req("table.properties", json!({ "styleId": self.style_id }))
    }
}
