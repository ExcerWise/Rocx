use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MasterSubdocEntryMeta {
    pub locked: bool,
    pub os_read_only: bool,
    pub dirty: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MasterDocumentDialogState {
    pub subdocs: Vec<MasterSubDocEntry>,
    pub row_meta: BTreeMap<String, MasterSubdocEntryMeta>,
    pub expanded: bool,
    pub selected_rel_id: Option<String>,
    pub selected_rel_ids: BTreeSet<String>,
    pub insert_after_block_id: Option<NodeId>,
    pub insert_section_breaks: bool,
    pub has_saved_master_path: bool,
    pub read_only: bool,
    pub can_create_from_selection: bool,
    pub can_split_at_selection: bool,
    pub active_selection_rel_id: Option<String>,
    pub status_summary: Option<String>,
    pub validation_error: Option<String>,
}

impl MasterDocumentDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self {
            insert_section_breaks: true,
            ..Self::default()
        };
        st.capture_insert_anchor_from_session(session);
        st.refresh_from_session(session, None);
        st
    }

    pub fn capture_insert_anchor_from_session(&mut self, session: &EditorSession) {
        self.insert_after_block_id = if matches!(session.selection().story(), StoryScope::Body) {
            let pid = session.ordered_selection().start.paragraph_id;
            find_direct_body_block_for_node(session.package(), pid)
        } else {
            None
        };
    }

    pub fn refresh_from_session(&mut self, session: &EditorSession, prefer_rel_id: Option<&str>) {
        self.expanded = session.is_master_expanded();
        self.has_saved_master_path = session.lifecycle().source_path.is_some();
        self.read_only = is_bib_lifecycle_protected(session.package());
        self.validation_error = None;
        self.row_meta.clear();

        if self.expanded {
            let state = session.master_expansion_state();
            self.subdocs = state
                .entries
                .iter()
                .enumerate()
                .map(|(order, entry)| {
                    self.row_meta.insert(
                        entry.rel_id.clone(),
                        MasterSubdocEntryMeta {
                            locked: entry.locked,
                            os_read_only: entry.os_read_only,
                            dirty: entry.dirty,
                        },
                    );
                    MasterSubDocEntry {
                        rel_id: entry.rel_id.clone(),
                        target_path: entry.target_path.clone(),
                        node_id: entry.owned_block_ids.first().copied().unwrap_or(NodeId(0)),
                        order,
                    }
                })
                .collect();
        } else {
            self.subdocs = list_master_subdocs(session.package());
            let master_source = session.lifecycle().source_path.as_deref();
            for entry in &self.subdocs {
                let locked = session.subdoc_lock_state(&entry.rel_id);
                let os_read_only = crate::native_io::resolve_master_subdoc_target(
                    master_source,
                    &entry.target_path,
                )
                .ok()
                .and_then(|p| std::fs::metadata(&p).ok())
                .is_some_and(|m| m.permissions().readonly());
                self.row_meta.insert(
                    entry.rel_id.clone(),
                    MasterSubdocEntryMeta {
                        locked,
                        os_read_only,
                        dirty: false,
                    },
                );
            }
        }

        self.active_selection_rel_id =
            if self.expanded && matches!(session.selection().story(), StoryScope::Body) {
                let pid = session.ordered_selection().start.paragraph_id;
                session
                    .owning_subdoc_for_node(pid)
                    .map(|e| e.rel_id.clone())
            } else {
                None
            };

        self.can_create_from_selection = !self.read_only
            && matches!(session.selection().story(), StoryScope::Body)
            && rocx_commands::slot_state(session, "master.createSubDocument").enabled
            && self.active_selection_rel_id.is_none();
        self.can_split_at_selection = !self.read_only
            && rocx_commands::slot_state(session, "master.splitSubDocument").enabled;

        let live_rids: BTreeSet<&str> = self.subdocs.iter().map(|e| e.rel_id.as_str()).collect();
        self.selected_rel_ids
            .retain(|rid| live_rids.contains(rid.as_str()));

        self.selected_rel_id = prefer_rel_id
            .and_then(|rid| {
                self.subdocs
                    .iter()
                    .find(|e| e.rel_id == rid)
                    .map(|e| e.rel_id.clone())
            })
            .or_else(|| {
                self.selected_rel_id.as_deref().and_then(|rid| {
                    self.subdocs
                        .iter()
                        .find(|e| e.rel_id == rid)
                        .map(|e| e.rel_id.clone())
                })
            })
            .or_else(|| self.active_selection_rel_id.clone())
            .or_else(|| self.subdocs.first().map(|e| e.rel_id.clone()));

        if self.selected_rel_ids.is_empty()
            && let Some(ref rid) = self.selected_rel_id
        {
            self.selected_rel_ids.insert(rid.clone());
        }
    }

    pub fn select_row(&mut self, rel_id: &str, multi: bool, shift: bool) {
        if !self.subdocs.iter().any(|e| e.rel_id == rel_id) {
            return;
        }
        if shift {
            let target_idx = self.subdocs.iter().position(|e| e.rel_id == rel_id);
            let anchor_idx = self
                .selected_rel_id
                .as_deref()
                .and_then(|rid| self.subdocs.iter().position(|e| e.rel_id == rid))
                .or(target_idx);
            if let (Some(a), Some(b)) = (anchor_idx, target_idx) {
                if !multi {
                    self.selected_rel_ids.clear();
                }
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                for entry in &self.subdocs[lo..=hi] {
                    self.selected_rel_ids.insert(entry.rel_id.clone());
                }
            }
            self.selected_rel_id = Some(rel_id.to_owned());
            return;
        }
        if multi {
            if !self.selected_rel_ids.insert(rel_id.to_owned()) {
                self.selected_rel_ids.remove(rel_id);
            }
            self.selected_rel_id = if self.selected_rel_ids.contains(rel_id) {
                Some(rel_id.to_owned())
            } else {
                self.selected_rel_ids.iter().next().cloned()
            };
            return;
        }
        self.selected_rel_ids.clear();
        self.selected_rel_ids.insert(rel_id.to_owned());
        self.selected_rel_id = Some(rel_id.to_owned());
    }

    #[must_use]
    pub fn entry_meta(&self, rel_id: &str) -> MasterSubdocEntryMeta {
        self.row_meta.get(rel_id).copied().unwrap_or_default()
    }

    #[must_use]
    pub fn is_selected_locked(&self) -> bool {
        self.selected_rel_id
            .as_deref()
            .is_some_and(|rid| self.entry_meta(rid).locked)
    }

    #[must_use]
    pub fn selected_index(&self) -> Option<usize> {
        let rid = self.selected_rel_id.as_deref()?;
        self.subdocs.iter().position(|e| e.rel_id == rid)
    }

    #[must_use]
    pub fn can_move_up(&self) -> bool {
        !self.read_only && !self.expanded && self.selected_index().is_some_and(|i| i > 0)
    }

    #[must_use]
    pub fn can_move_down(&self) -> bool {
        !self.read_only
            && !self.expanded
            && self
                .selected_index()
                .is_some_and(|i| i + 1 < self.subdocs.len())
    }

    #[must_use]
    pub fn selected_merge_rel_ids(&self) -> Option<Vec<String>> {
        if self.read_only {
            return None;
        }
        let mut indices = Vec::new();
        for (idx, entry) in self.subdocs.iter().enumerate() {
            if self.selected_rel_ids.contains(&entry.rel_id) {
                let meta = self.entry_meta(&entry.rel_id);
                if meta.locked || meta.os_read_only {
                    return None;
                }
                indices.push(idx);
            }
        }
        if indices.len() < 2 {
            return None;
        }
        if !indices.windows(2).all(|w| w[0] + 1 == w[1]) {
            return None;
        }
        Some(
            indices
                .into_iter()
                .map(|i| self.subdocs[i].rel_id.clone())
                .collect(),
        )
    }

    #[must_use]
    pub fn can_merge(&self) -> bool {
        self.selected_merge_rel_ids().is_some()
    }

    #[must_use]
    pub fn reorder_step_command(&self, delta: isize) -> Option<(CommandRequest, String)> {
        if self.expanded {
            return None;
        }
        let idx = self.selected_index()?;
        let next_idx = idx.checked_add_signed(delta)?;
        if next_idx >= self.subdocs.len() || idx == next_idx {
            return None;
        }
        let mut rel_ids: Vec<String> = self.subdocs.iter().map(|e| e.rel_id.clone()).collect();
        let moved = rel_ids[idx].clone();
        rel_ids.swap(idx, next_idx);
        Some((
            cmd_req("master.reorderSubDocuments", json!({ "relIds": rel_ids })),
            moved,
        ))
    }

    #[must_use]
    pub fn remove_link_command(&self) -> Option<CommandRequest> {
        if self.expanded {
            return None;
        }
        let rel_id = self.selected_rel_id.as_deref()?;
        Some(cmd_req(
            "master.removeSubDocument",
            json!({ "relId": rel_id }),
        ))
    }

    #[must_use]
    pub fn unlink_inline_command(&self) -> Option<CommandRequest> {
        if self.expanded {
            return None;
        }
        let rel_id = self.selected_rel_id.as_deref()?;
        Some(cmd_req(
            "master.unlinkSubDocument",
            json!({
                "relId": rel_id,
                "insertSectionBreak": self.insert_section_breaks,
            }),
        ))
    }

    #[must_use]
    pub fn expand_all_command(&self) -> CommandRequest {
        cmd_req(
            "master.expandSubDocuments",
            json!({ "insertChapterSectionBreaks": self.insert_section_breaks }),
        )
    }

    #[must_use]
    pub fn collapse_all_command(&self) -> CommandRequest {
        cmd_req(
            "master.collapseSubDocuments",
            json!({ "saveChanges": true }),
        )
    }

    #[must_use]
    pub fn toggle_lock_command(&self) -> Option<CommandRequest> {
        let rel_id = self.selected_rel_id.as_deref()?;
        let locked = self.entry_meta(rel_id).locked;
        Some(cmd_req(
            "master.setSubDocumentLock",
            json!({ "relId": rel_id, "locked": !locked }),
        ))
    }

    #[must_use]
    pub fn create_from_selection_command(&self) -> CommandRequest {
        cmd_req("master.createSubDocument", json!({}))
    }

    #[must_use]
    pub fn merge_selected_command(&self) -> Option<CommandRequest> {
        let rel_ids = self.selected_merge_rel_ids()?;
        Some(cmd_req(
            "master.mergeSubDocuments",
            json!({ "relIds": rel_ids }),
        ))
    }

    #[must_use]
    pub fn split_selected_command(&self) -> CommandRequest {
        cmd_req("master.splitSubDocument", json!({}))
    }

    #[must_use]
    pub fn compile_book_command(&self) -> CommandRequest {
        cmd_req(
            "master.compileBook",
            json!({
                "insertChapterSectionBreaks": self.insert_section_breaks,
            }),
        )
    }

    #[must_use]
    pub fn format_picked_chapter_target(session: &EditorSession, picked: &Path) -> String {
        if let Some(master_path) = session.lifecycle().source_path.as_deref()
            && let Some(master_dir) = master_path.parent().filter(|p| !p.as_os_str().is_empty())
        {
            let norm_dir = canonical_or_normalized(master_dir);
            let norm_picked = canonical_or_normalized(picked);
            if let Some(rel) = compute_relative_subdoc_path(&norm_dir, &norm_picked) {
                return rocx_store::encode_subdoc_target_uri(&rel);
            }
        }
        let abs = strip_win_verbatim_prefix(picked);
        rocx_store::encode_subdoc_target_uri(&abs.to_string_lossy())
    }
}
