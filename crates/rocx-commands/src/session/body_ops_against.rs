use super::{
    Arc, BTreeMap, CommandError, CommandRequest, DEFAULT_HISTORY_LIMIT, EditorSession,
    HistoryGroup, LifecycleOp, MasterExpansionState, ModelChange, NodeKind, OoxmlNode,
    OoxmlPackage, Path, SessionConfig, StoreRejection, StoryScope, StyleOp, TransactionOptions,
    TreeDocOp, capture_body_top_blocks, collect_tree_op_target_ids,
    reconcile_master_expansion_after_body_edit, story_part,
};

impl EditorSession {
    pub(crate) fn consume_applied_marks(&mut self, ids: &std::collections::BTreeSet<u64>) {
        if let Some(entry) = self.master_expansion_undo.back_mut() {
            self.redaction_marks.retain(|mark| {
                if ids.contains(&mark.id) {
                    entry.applied_marks.push(mark.clone());
                    false
                } else {
                    true
                }
            });
        }
    }

    pub(super) fn record_master_history_step(
        &mut self,
        before: MasterExpansionState,
        story: Option<&StoryScope>,
        records_history: bool,
        history_group: Option<HistoryGroup>,
        changed: bool,
        package_wide: bool,
    ) {
        if !changed || !records_history {
            self.last_master_history_group = None;
            return;
        }
        let coalesced = !package_wide
            && matches!(
                (&self.last_master_history_group, story, history_group),
                (Some((prev_s, prev_g)), Some(cur_s), Some(cur_g))
                    if prev_s == cur_s && *prev_g == cur_g
            );
        self.master_expansion_redo.clear();
        if !coalesced {
            if self.master_expansion_undo.len() >= DEFAULT_HISTORY_LIMIT {
                self.master_expansion_undo.pop_front();
            }
            self.master_expansion_undo
                .push_back(super::SessionHistoryEntry {
                    master: before,
                    applied_marks: Vec::new(),
                    marks_before: None,
                    marks_after: None,
                });
        }
        if !package_wide && let (Some(s), Some(g)) = (story, history_group) {
            self.last_master_history_group = Some((s.clone(), g));
        } else {
            self.last_master_history_group = None;
        }
    }

    pub(super) fn check_body_ops_against_master_expansion(
        &self,
        ops: &[TreeDocOp],
    ) -> Result<(), CommandError> {
        if !self.master_expansion.expanded {
            return Ok(());
        }
        if self.selection_touches_locked_subdoc() {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }
        let mut deleted_by_owner: BTreeMap<usize, usize> = BTreeMap::new();
        for op in ops {
            if let TreeDocOp::JoinParagraphs {
                first_id,
                second_id,
            }
            | TreeDocOp::JoinParagraphsTracked {
                first_paragraph_id: first_id,
                second_paragraph_id: second_id,
                ..
            } = op
            {
                let o1 = self.owning_subdoc_index_for_node(*first_id);
                let o2 = self.owning_subdoc_index_for_node(*second_id);
                if o1.is_some_and(|i| self.master_expansion.entries[i].locked)
                    || o2.is_some_and(|i| self.master_expansion.entries[i].locked)
                {
                    return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                }
                if o1 != o2
                    || self.is_subdoc_boundary_break_node(*first_id)
                    || self.is_subdoc_boundary_break_node(*second_id)
                {
                    return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                        "cannot join paragraphs across a subdocument boundary".to_owned(),
                    )));
                }
            }
            if let TreeDocOp::ConvertTextToTable { paragraph_ids, .. } = op {
                let mut first_owner: Option<Option<usize>> = None;
                for &pid in paragraph_ids {
                    let owner = self.owning_subdoc_index_for_node(pid);
                    if owner.is_some_and(|i| self.master_expansion.entries[i].locked) {
                        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                    }
                    if self.is_subdoc_boundary_break_node(pid) {
                        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                            "cannot convert subdocument boundary break to table".to_owned(),
                        )));
                    }
                    if let Some(prev) = first_owner {
                        if prev != owner {
                            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                                "cannot convert paragraphs across a subdocument boundary"
                                    .to_owned(),
                            )));
                        }
                    } else {
                        first_owner = Some(owner);
                    }
                }
            }
            if let TreeDocOp::MoveBodyBlockRange {
                start_index,
                end_index,
                target_index,
            } = op
                && let Some(body) = self
                    .store
                    .package()
                    .main_part()
                    .root
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
            {
                let mut move_owner: Option<Option<usize>> = None;
                let end = (*end_index).min(body.children.len());
                let start = (*start_index).min(end);
                for child in &body.children[start..end] {
                    if let Some(ce) = child.as_element() {
                        let owner = self.owning_subdoc_index_for_node(ce.id);
                        if owner.is_some_and(|i| self.master_expansion.entries[i].locked) {
                            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                        }
                        if self.is_subdoc_boundary_break_node(ce.id) {
                            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                                "cannot move subdocument boundary breaks".to_owned(),
                            )));
                        }
                        if let Some(prev) = move_owner {
                            if prev != owner {
                                return Err(CommandError::Rejected(
                                    StoreRejection::InvalidOperation(
                                        "cannot move blocks across a subdocument boundary"
                                            .to_owned(),
                                    ),
                                ));
                            }
                        } else {
                            move_owner = Some(owner);
                        }
                    }
                }
                let tgt = (*target_index).min(body.children.len());
                let tgt_left = tgt
                    .checked_sub(1)
                    .and_then(|i| body.children.get(i))
                    .and_then(OoxmlNode::as_element)
                    .map(|e| self.owning_subdoc_index_for_node(e.id));
                let tgt_right = body
                    .children
                    .get(tgt)
                    .and_then(OoxmlNode::as_element)
                    .map(|e| self.owning_subdoc_index_for_node(e.id));
                if let Some(mo) = move_owner {
                    let allowed = match mo {
                        Some(sub_idx) => {
                            tgt_left == Some(Some(sub_idx)) || tgt_right == Some(Some(sub_idx))
                        }
                        None => tgt_left.flatten().is_none() || tgt_right.flatten().is_none(),
                    };
                    if !allowed {
                        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                            "cannot move blocks into a different subdocument".to_owned(),
                        )));
                    }
                }
            }
            if matches!(op, TreeDocOp::ReplaceStoryBlocks { .. }) {
                if self.master_expansion.entries.iter().any(|e| e.locked) {
                    return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                }
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "cannot replace entire body while subdocuments are expanded".to_owned(),
                )));
            }
            if let TreeDocOp::DeleteBlock { block_id } = op {
                if self.is_subdoc_boundary_break_node(*block_id) {
                    return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                        "cannot delete subdocument boundary break".to_owned(),
                    )));
                }
                if let Some(idx) = self.owning_subdoc_index_for_node(*block_id) {
                    if self.master_expansion.entries[idx].locked {
                        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                    }
                    if self.master_expansion.entries[idx]
                        .owned_block_ids
                        .contains(block_id)
                    {
                        *deleted_by_owner.entry(idx).or_insert(0) += 1;
                    }
                }
            }

            let mut target_ids = Vec::new();
            collect_tree_op_target_ids(op, &mut target_ids);
            for tid in target_ids {
                if let Some(idx) = self.owning_subdoc_index_for_node(tid)
                    && self.master_expansion.entries[idx].locked
                {
                    return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                }
                if self.is_subdoc_boundary_break_node(tid) {
                    return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                        "cannot modify subdocument boundary break".to_owned(),
                    )));
                }
            }
        }
        for (idx, del_count) in deleted_by_owner {
            if del_count >= self.master_expansion.entries[idx].owned_block_ids.len() {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "cannot delete all blocks of an expanded subdocument".to_owned(),
                )));
            }
        }
        Ok(())
    }

    pub(super) fn resolve_ops_hint_owner(&self, ops: &[TreeDocOp]) -> Option<usize> {
        for op in ops {
            let mut ids = Vec::new();
            collect_tree_op_target_ids(op, &mut ids);
            for id in ids {
                if let Some(idx) = self.owning_subdoc_index_for_node(id) {
                    return Some(idx);
                }
            }
        }
        self.resolve_selection_hint_owner()
    }

    pub(super) fn resolve_selection_hint_owner(&self) -> Option<usize> {
        if !self.master_expansion.expanded || !matches!(self.selection.story(), StoryScope::Body) {
            return None;
        }
        self.owning_subdoc_index_for_node(self.ordered_selection().start.paragraph_id)
    }

    /// Executes `ops` atomically against `scope`, tracking layout changes, dirty state, and recovery.
    pub fn transact_story<I: AsRef<[TreeDocOp]>>(
        &mut self,
        scope: StoryScope,
        ops: I,
        opts: TransactionOptions,
    ) -> Result<ModelChange, CommandError> {
        let ops_slice = ops.as_ref();
        if matches!(scope, StoryScope::Body) {
            self.check_body_ops_against_master_expansion(ops_slice)?;
        }
        let before_master = self.master_expansion.clone();
        let before_body_blocks = (self.master_expansion.expanded
            && matches!(scope, StoryScope::Body))
        .then(|| capture_body_top_blocks(self.store.package()));
        let hint_owner = before_body_blocks
            .as_ref()
            .and_then(|_| self.resolve_ops_hint_owner(ops_slice));
        let story_part_id_before = (self.master_expansion.expanded
            || opts.records_history
            || !self.redaction_marks.is_empty())
        .then(|| story_part(self.store.package(), &scope).map(|p| p.part_id.clone()))
        .flatten();
        let mut pre_join_first_lens: BTreeMap<rocx_contracts::NodeId, u32> = BTreeMap::new();
        if !self.redaction_marks.is_empty()
            && let Some(part) = story_part(self.store.package(), &scope)
        {
            for op in ops_slice {
                if let TreeDocOp::JoinParagraphs { first_id, .. } = op
                    && let Some(first_para) = rocx_store::ops::find_element_in_part(part, *first_id)
                {
                    let len = u32::try_from(
                        self.project_paragraph_text(first_para)
                            .encode_utf16()
                            .count(),
                    )
                    .unwrap_or(0);
                    pre_join_first_lens.insert(*first_id, len);
                }
            }
        }
        let records_history = opts.records_history;
        let history_group = opts.history_group;
        let force_package_wide = ops_slice.iter().any(|op| {
            matches!(
                op,
                TreeDocOp::CreateComment { .. }
                    | TreeDocOp::ReplyToComment { .. }
                    | TreeDocOp::EditCommentText { .. }
                    | TreeDocOp::SetCommentDone { .. }
                    | TreeDocOp::DeleteCommentThread { .. }
                    | TreeDocOp::CreateRichComment { .. }
                    | TreeDocOp::ReplyToRichComment { .. }
                    | TreeDocOp::EditRichComment { .. }
                    | TreeDocOp::SetCommentTask { .. }
                    | TreeDocOp::AddCommentReaction { .. }
                    | TreeDocOp::RemoveCommentReaction { .. }
                    | TreeDocOp::SetTrackRevisions { .. }
                    | TreeDocOp::AcceptRevisionIds { .. }
                    | TreeDocOp::RejectRevisionIds { .. }
            )
        });

        self.sync_store_signature_provider();
        let res = self.store.transact_story(scope.clone(), ops_slice, opts);
        let mutated_story = res
            .as_ref()
            .ok()
            .filter(|c| c.from_revision != c.to_revision || !c.touched_parts.is_empty())
            .map(|_| &scope);
        self.sync_ime_after_store_mutation(mutated_story);
        let change = res?;
        let changed =
            change.from_revision != change.to_revision || !change.touched_parts.is_empty();
        let marks_before =
            (changed && !self.redaction_marks.is_empty()).then(|| self.redaction_marks.clone());
        if changed && let Some(ref pid) = story_part_id_before {
            self.adjust_redaction_marks_after_ops(pid, ops_slice, &change, &pre_join_first_lens);
        }
        let marks_after = marks_before.as_ref().and_then(|before| {
            (before != &self.redaction_marks).then(|| self.redaction_marks.clone())
        });
        if changed && let Some(ref before_blocks) = before_body_blocks {
            let _ = reconcile_master_expansion_after_body_edit(
                &mut self.master_expansion,
                before_blocks,
                self.store.package(),
                hint_owner,
                false,
            );
        }
        let touched_non_story = story_part_id_before
            .as_ref()
            .is_some_and(|pid| change.touched_parts.iter().any(|p| p != pid));
        self.record_master_history_step(
            before_master,
            Some(&scope),
            records_history,
            history_group,
            changed,
            force_package_wide || touched_non_story,
        );
        if let (Some(before), Some(after)) = (marks_before, marks_after)
            && let Some(entry) = self.master_expansion_undo.back_mut()
        {
            if entry.marks_before.is_none() {
                entry.marks_before = Some(before);
            }
            entry.marks_after = Some(after);
        }
        self.record_committed_change(&change);
        Ok(change)
    }

    fn adjust_redaction_marks_after_ops(
        &mut self,
        part_id: &rocx_contracts::PartId,
        ops: &[TreeDocOp],
        change: &rocx_store::ModelChange,
        pre_join_first_lens: &BTreeMap<rocx_contracts::NodeId, u32>,
    ) {
        use rocx_contracts::RedactionTarget;

        let mut next_marks = Vec::with_capacity(self.redaction_marks.len());
        'mark_loop: for mut mark in self.redaction_marks.drain(..) {
            for op in ops {
                match (&mut mark.target, op) {
                    (
                        RedactionTarget::ParagraphRange {
                            part_id: m_part,
                            paragraph_id: m_pid,
                            utf16_start,
                            utf16_end,
                        },
                        TreeDocOp::InsertText {
                            paragraph_id,
                            offset,
                            text,
                        },
                    ) if m_part == part_id && m_pid == paragraph_id => {
                        let off = u32::try_from(*offset).unwrap_or(u32::MAX);
                        let delta = u32::try_from(text.encode_utf16().count()).unwrap_or(0);
                        if off <= *utf16_start {
                            *utf16_start = utf16_start.saturating_add(delta);
                            *utf16_end = utf16_end.saturating_add(delta);
                        } else if off < *utf16_end {
                            *utf16_end = utf16_end.saturating_add(delta);
                        }
                    }
                    (
                        RedactionTarget::ParagraphRange {
                            part_id: m_part,
                            paragraph_id: m_pid,
                            utf16_start,
                            utf16_end,
                        },
                        TreeDocOp::DeleteText {
                            paragraph_id,
                            start,
                            end,
                        },
                    ) if m_part == part_id && m_pid == paragraph_id => {
                        let ds = u32::try_from(*start).unwrap_or(u32::MAX);
                        let de = u32::try_from(*end).unwrap_or(u32::MAX);
                        if de <= ds {
                            continue;
                        }
                        let del_len = de.saturating_sub(ds);
                        if de <= *utf16_start {
                            *utf16_start = utf16_start.saturating_sub(del_len);
                            *utf16_end = utf16_end.saturating_sub(del_len);
                        } else if ds >= *utf16_end {
                            // Unchanged.
                        } else {
                            let new_s = (*utf16_start).min(ds);
                            let overlap =
                                (*utf16_end).min(de).saturating_sub((*utf16_start).max(ds));
                            let new_len = utf16_end
                                .saturating_sub(*utf16_start)
                                .saturating_sub(overlap);
                            if new_len == 0 {
                                continue 'mark_loop;
                            }
                            *utf16_start = new_s;
                            *utf16_end = new_s.saturating_add(new_len);
                        }
                    }
                    (
                        RedactionTarget::ParagraphRange {
                            part_id: m_part,
                            paragraph_id: m_pid,
                            utf16_start,
                            utf16_end,
                        },
                        TreeDocOp::SplitParagraph {
                            paragraph_id,
                            offset,
                            ..
                        },
                    ) if m_part == part_id && m_pid == paragraph_id => {
                        let split_at = u32::try_from(*offset).unwrap_or(u32::MAX);
                        if *utf16_start >= split_at {
                            let new_para = self.store.package().part(part_id).and_then(|part| {
                                change.created_nodes.iter().copied().find(|&id| {
                                    rocx_store::ops::find_element_in_part(part, id)
                                        .is_some_and(|e| e.kind == NodeKind::Paragraph)
                                })
                            });
                            if let Some(new_pid) = new_para {
                                *m_pid = new_pid;
                                *utf16_start = utf16_start.saturating_sub(split_at);
                                *utf16_end = utf16_end.saturating_sub(split_at);
                            } else {
                                continue 'mark_loop;
                            }
                        } else if *utf16_end > split_at {
                            *utf16_end = split_at;
                        }
                    }
                    (
                        RedactionTarget::ParagraphRange {
                            part_id: m_part,
                            paragraph_id: m_pid,
                            utf16_start,
                            utf16_end,
                        },
                        TreeDocOp::JoinParagraphs {
                            first_id,
                            second_id,
                        },
                    ) if m_part == part_id && m_pid == second_id => {
                        if let Some(&shift) = pre_join_first_lens.get(first_id) {
                            *m_pid = *first_id;
                            *utf16_start = utf16_start.saturating_add(shift);
                            *utf16_end = utf16_end.saturating_add(shift);
                        }
                    }
                    (
                        RedactionTarget::ParagraphRange {
                            part_id: m_part,
                            paragraph_id: m_pid,
                            ..
                        },
                        TreeDocOp::DeleteBlock { block_id },
                    ) if m_part == part_id && m_pid == block_id => {
                        continue 'mark_loop;
                    }
                    (
                        RedactionTarget::BlockNode {
                            part_id: m_part,
                            node_id,
                        },
                        TreeDocOp::DeleteBlock { block_id },
                    ) if m_part == part_id && node_id == block_id => {
                        continue 'mark_loop;
                    }
                    (
                        RedactionTarget::BlockNode {
                            part_id: m_part,
                            node_id,
                        },
                        TreeDocOp::DeleteDrawing { drawing_id },
                    ) if m_part == part_id && node_id == drawing_id => {
                        continue 'mark_loop;
                    }
                    (
                        RedactionTarget::BlockNode {
                            part_id: m_part,
                            node_id,
                        },
                        TreeDocOp::DeleteEmbeddedObject { node_id: del_id },
                    ) if m_part == part_id && node_id == del_id => {
                        continue 'mark_loop;
                    }
                    _ => {}
                }
            }
            next_marks.push(mark);
        }
        self.redaction_marks = next_marks;
    }

    /// Applies one [`StyleOp`] atomically against `word/styles.xml`.
    pub fn apply_style_op(
        &mut self,
        op: StyleOp,
        opts: TransactionOptions,
    ) -> Result<ModelChange, CommandError> {
        let before_master = self.master_expansion.clone();
        let records_history = opts.records_history;
        let history_group = opts.history_group;
        let res = self.store.apply_style_op_with_options(op, opts);
        self.sync_ime_after_store_mutation(None);
        let change = res?;
        let changed =
            change.from_revision != change.to_revision || !change.touched_parts.is_empty();
        self.record_master_history_step(
            before_master,
            None,
            records_history,
            history_group,
            changed,
            true,
        );
        self.record_committed_change(&change);
        Ok(change)
    }

    /// Applies one package-wide [`LifecycleOp`] atomically.
    pub fn apply_lifecycle_op(
        &mut self,
        op: &LifecycleOp,
        opts: TransactionOptions,
    ) -> Result<ModelChange, CommandError> {
        if self.master_expansion.expanded {
            if self.selection_touches_locked_subdoc()
                && matches!(
                    op,
                    LifecycleOp::InsertNote { .. }
                        | LifecycleOp::DefineMultilevelList { .. }
                        | LifecycleOp::SetListNumberingValue { .. }
                )
            {
                return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
            }
            match op {
                LifecycleOp::InsertNote { paragraph_id, .. }
                | LifecycleOp::SetListNumberingValue { paragraph_id, .. } => {
                    if let Some(idx) = self.owning_subdoc_index_for_node(*paragraph_id)
                        && self.master_expansion.entries[idx].locked
                    {
                        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                    }
                    if self.is_subdoc_boundary_break_node(*paragraph_id) {
                        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                            "cannot target subdocument boundary break".to_owned(),
                        )));
                    }
                }
                LifecycleOp::DefineMultilevelList {
                    apply_to_paragraphs,
                    ..
                } => {
                    for &pid in apply_to_paragraphs {
                        if let Some(idx) = self.owning_subdoc_index_for_node(pid)
                            && self.master_expansion.entries[idx].locked
                        {
                            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
                        }
                        if self.is_subdoc_boundary_break_node(pid) {
                            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                                "cannot target subdocument boundary break".to_owned(),
                            )));
                        }
                    }
                }
                LifecycleOp::InsertSubDocument { .. }
                | LifecycleOp::RemoveSubDocument { .. }
                | LifecycleOp::ReorderSubDocuments { .. }
                | LifecycleOp::ReplaceSubDocumentWithBlocks { .. } => {
                    return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                        "cannot modify subdocument links while subdocuments are expanded"
                            .to_owned(),
                    )));
                }
                _ => {}
            }
        }
        let before_master = self.master_expansion.clone();
        let before_body_blocks = self
            .master_expansion
            .expanded
            .then(|| capture_body_top_blocks(self.store.package()));
        let records_history = opts.records_history;
        let history_group = opts.history_group;
        let res = self.store.apply_lifecycle_op(op, opts);
        self.sync_ime_after_store_mutation(None);
        let change = res?;
        let changed =
            change.from_revision != change.to_revision || !change.touched_parts.is_empty();
        if changed && let Some(ref before_blocks) = before_body_blocks {
            let _ = reconcile_master_expansion_after_body_edit(
                &mut self.master_expansion,
                before_blocks,
                self.store.package(),
                None,
                false,
            );
        }
        self.record_master_history_step(
            before_master,
            None,
            records_history,
            history_group,
            changed,
            true,
        );
        self.record_committed_change(&change);
        Ok(change)
    }

    /// Atomically replaces the package tree within the undo/redo transaction log.
    pub(crate) fn replace_package_in_tx(
        &mut self,
        next_pkg: OoxmlPackage,
        opts: TransactionOptions,
    ) -> Result<ModelChange, CommandError> {
        let next_master = self.master_expansion.clone();
        self.replace_package_with_master_state(next_pkg, next_master, opts)
    }

    /// Executes a multi-op closure with non-undoable intermediate mutations and commits the
    /// resulting package atomically as a single interactive undo/redo step (rolling back on error).
    pub(crate) fn commit_multi_step_tx<F, R>(&mut self, op: F) -> Result<R, CommandError>
    where
        F: FnOnce(&mut Self) -> Result<R, CommandError>,
    {
        let backup = self.capture_mutation_backup();
        match op(self) {
            Ok(val) => {
                let final_pkg = self.package().clone();
                let next_master = self.master_expansion.clone();
                self.restore_mutation_backup(backup);
                self.replace_package_with_master_state(
                    final_pkg,
                    next_master,
                    TransactionOptions::interactive(),
                )?;
                Ok(val)
            }
            Err(err) => {
                self.restore_mutation_backup(backup);
                Err(err)
            }
        }
    }

    /// Atomically replaces the package tree and synchronizes [`MasterExpansionState`] in undo/redo history.
    pub(crate) fn replace_package_with_master_state(
        &mut self,
        next_pkg: OoxmlPackage,
        next_master: MasterExpansionState,
        opts: TransactionOptions,
    ) -> Result<ModelChange, CommandError> {
        let before_master = self.master_expansion.clone();
        let records_history = opts.records_history;
        let history_group = opts.history_group;
        let res = self.store.replace_package(next_pkg, opts);
        self.sync_ime_after_store_mutation(None);
        let change = res?;
        let changed =
            change.from_revision != change.to_revision || !change.touched_parts.is_empty();
        if changed {
            self.master_expansion = next_master;
        }
        self.record_master_history_step(
            before_master,
            None,
            records_history,
            history_group,
            changed,
            true,
        );
        self.record_committed_change(&change);
        self.apply_change_selection(&change);
        Ok(change)
    }

    /// Atomically imports styles/`w:docDefaults`, updates section `w:pgSz`, and optionally attaches `template_path`.
    pub fn apply_template_styles_and_page_setup(
        &mut self,
        template: &OoxmlPackage,
        template_path: Option<&Path>,
        attach_rel: bool,
    ) -> Result<rocx_store::StyleImportReport, CommandError> {
        let mut next_pkg = self.package().clone();
        let report = rocx_store::apply_template_styles_and_page_setup(
            &mut next_pkg,
            template,
            template_path,
            attach_rel,
        )
        .map_err(|e| CommandError::Io(rocx_io::IoError::Store(e)))?;
        self.replace_package_in_tx(next_pkg, TransactionOptions::interactive())?;
        Ok(report)
    }

    /// Atomically applies template styles/defaults, page setup, `<w:attachedTemplate>`, and a
    /// `proof.setRunLanguage` command as one undoable transaction (rolling back cleanly on error).
    pub fn apply_template_switch_and_language(
        &mut self,
        template: &OoxmlPackage,
        template_path: Option<&Path>,
        attach_rel: bool,
        lang_cmd: CommandRequest,
    ) -> Result<rocx_store::StyleImportReport, CommandError> {
        if lang_cmd.command.as_str() != "proof.setRunLanguage" {
            return Err(CommandError::BadRequest(format!(
                "expected `proof.setRunLanguage`, got `{}`",
                lang_cmd.command
            )));
        }
        self.run_protected_op("apply_template_switch_and_language", |s| {
            let backup = s.capture_mutation_backup();
            let report =
                s.apply_template_styles_and_page_setup(template, template_path, attach_rel)?;
            s.execute_command(lang_cmd)?;
            let final_pkg = s.package().clone();
            s.restore_mutation_backup(backup);
            s.replace_package_in_tx(final_pkg, TransactionOptions::interactive())?;
            Ok(report)
        })
    }

    /// Share document services with an independent, non-recovering session.
    /// The caller must also apply the active session policy before processing.
    pub fn isolated_document_config(&self) -> SessionConfig {
        SessionConfig {
            sandbox: self.sandbox().clone(),
            sandbox_loader: Some(self.sandbox_loader().clone()),
            security_providers: Some(self.security_providers().clone()),
            allow_autorecover: false,
            ..self.clone_ephemeral_config()
        }
    }

    pub(crate) fn clone_ephemeral_config(&self) -> SessionConfig {
        SessionConfig {
            font_registry: Some(Arc::clone(&self.fonts)),
            format_registry: Some(Arc::clone(&self.format_registry)),
            locale: self.locale,
            word_count_method: self.word_count_method,
            reference_datetime: self.reference_datetime,
            resource_limits: self.resource_limits,
            sandbox: crate::sandbox::PathSandbox::unrestricted(),
            ..SessionConfig::default()
        }
    }

    /// Undoes the most recent history entry across the package.
    pub fn undo(&mut self) -> Option<ModelChange> {
        let res = self.store.undo();
        self.sync_ime_after_store_mutation(None);
        let change = res?;
        self.last_master_history_group = None;
        if let Some(prev_master) = self.master_expansion_undo.pop_back() {
            let mut entry = prev_master;
            std::mem::swap(&mut self.master_expansion, &mut entry.master);
            if let Some(before) = entry.marks_before.clone() {
                self.redaction_marks = before;
            } else if !entry.applied_marks.is_empty() {
                self.redaction_marks
                    .extend(entry.applied_marks.iter().cloned());
                self.redaction_marks.sort_by_key(|m| m.id);
            }
            self.master_expansion_redo.push_back(entry);
        }
        let _ = self.ime.take_entry();
        self.clear_pending_run_formatting();
        self.sync_missing_sandbox_media();
        self.record_committed_change(&change);
        self.apply_change_selection(&change);
        self.clear_stale_review_ids();
        Some(change)
    }

    /// Redoes the most recently undone history entry across the package.
    pub fn redo(&mut self) -> Option<ModelChange> {
        let res = self.store.redo();
        self.sync_ime_after_store_mutation(None);
        let change = res?;
        self.last_master_history_group = None;
        if let Some(next_master) = self.master_expansion_redo.pop_back() {
            let mut cur = next_master;
            std::mem::swap(&mut self.master_expansion, &mut cur.master);
            if let Some(after) = cur.marks_after.clone() {
                self.redaction_marks = after;
            } else if !cur.applied_marks.is_empty() {
                let ids: std::collections::BTreeSet<_> =
                    cur.applied_marks.iter().map(|m| m.id).collect();
                let active: std::collections::BTreeSet<_> =
                    self.redaction_marks.iter().map(|m| m.id).collect();
                cur.applied_marks.retain(|m| active.contains(&m.id));
                self.redaction_marks.retain(|m| !ids.contains(&m.id));
                self.suspended_redaction_marks
                    .retain(|m| !ids.contains(&m.mark.id));
            }
            if self.master_expansion_undo.len() >= DEFAULT_HISTORY_LIMIT {
                self.master_expansion_undo.pop_front();
            }
            self.master_expansion_undo.push_back(cur);
        }
        let _ = self.ime.take_entry();
        self.clear_pending_run_formatting();
        self.sync_missing_sandbox_media();
        self.record_committed_change(&change);
        self.apply_change_selection(&change);
        self.clear_stale_review_ids();
        Some(change)
    }
}
