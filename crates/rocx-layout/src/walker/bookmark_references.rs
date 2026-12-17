use super::{
    BTreeSet, MAX_INLINE_DEPTH, MarkupFilter, MarkupViewMode, MceContext, MceScope, NodeKind,
    OoxmlElement, OoxmlNode, RevisionKind, XmlNamespace, block_revision_kind, find_sdt_content,
    is_skipped_non_revision_inline, is_skipped_non_revision_run_child, rev_author_visible,
};

pub(super) struct ParaBookmarkRefScan<'a> {
    pub(super) mode: MarkupViewMode,
    pub(super) filter: &'a MarkupFilter,
    pub(super) mce: MceContext,
    pub(super) bookmarks: Vec<String>,
    pub(super) ref_targets: BTreeSet<String>,
    pub(super) field_stack: crate::fields::RefFieldInstrStack,
}

impl<'a> ParaBookmarkRefScan<'a> {
    pub(super) fn walk_children(
        &mut self,
        children: &[OoxmlNode],
        depth: usize,
        allow_del: bool,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        let logical = self
            .mce
            .logical_children(children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            if let Some(elem) = item.node.as_element() {
                self.walk_element(elem, depth + 1, allow_del, item.scope);
            }
        }
    }

    pub(super) fn walk_element(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        allow_del: bool,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
            return;
        }
        let child_scope = scope.push_element(elem);
        if let Some(rev_kind) = block_revision_kind(elem) {
            let is_ins_like = matches!(rev_kind, RevisionKind::Insertion | RevisionKind::MoveTo);
            match self.mode {
                MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => {
                    if is_ins_like {
                        self.walk_children(&elem.children, depth, false, child_scope.as_ref());
                    }
                }
                MarkupViewMode::Original => {
                    if !is_ins_like {
                        self.walk_children(&elem.children, depth, true, child_scope.as_ref());
                    }
                }
                MarkupViewMode::AllMarkup => {
                    let visible = self.filter.show_insertions_deletions
                        && rev_author_visible(elem, self.filter);
                    if is_ins_like {
                        self.walk_children(&elem.children, depth, allow_del, child_scope.as_ref());
                    } else if visible {
                        self.walk_children(&elem.children, depth, true, child_scope.as_ref());
                    }
                }
            }
            return;
        }
        if is_skipped_non_revision_inline(elem) {
            return;
        }
        match elem.kind {
            NodeKind::BookmarkStart => self.record_bookmark(elem),
            NodeKind::Hyperlink => {
                self.walk_children(&elem.children, depth, allow_del, child_scope.as_ref());
            }
            NodeKind::ContentControl => {
                if let Some(content) = find_sdt_content(elem) {
                    let c_scope = child_scope.push_element(content);
                    self.walk_children(&content.children, depth, allow_del, c_scope.as_ref());
                }
            }
            NodeKind::FldSimple => {
                if let Some(instr) = elem.wml_attr("instr") {
                    self.field_stack.simple(instr, &mut self.ref_targets);
                }
                self.walk_children(&elem.children, depth, allow_del, child_scope.as_ref());
            }
            NodeKind::Run => self.walk_run(elem, depth, allow_del, child_scope.as_ref()),
            NodeKind::Generic => self.walk_generic(elem, depth, allow_del, child_scope.as_ref()),
            _ => {}
        }
    }

    pub(super) fn walk_generic(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        allow_del: bool,
        scope: &MceScope,
    ) {
        if crate::omml::is_omml_root(elem) || elem.is_wml("drawing") {
            return;
        }
        if elem.is_wml("r") {
            self.walk_run(elem, depth, allow_del, scope);
        } else if elem.is_wml("bookmarkStart") {
            self.record_bookmark(elem);
        } else if elem.is_wml("fldSimple") {
            if let Some(instr) = elem.wml_attr("instr") {
                self.field_stack.simple(instr, &mut self.ref_targets);
            }
            self.walk_children(&elem.children, depth, allow_del, scope);
        } else if elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "smartTag" | "customXml" | "dir" | "bdo"
            )
        {
            self.walk_children(&elem.children, depth, allow_del, scope);
        }
    }

    pub(super) fn record_bookmark(&mut self, elem: &OoxmlElement) {
        if elem.wml_attr("id").is_some()
            && let Some(name) = elem.wml_attr("name")
        {
            self.bookmarks.push(name.to_owned());
        }
    }

    pub(super) fn walk_run(
        &mut self,
        run: &OoxmlElement,
        depth: usize,
        allow_del: bool,
        scope: &MceScope,
    ) {
        let logical = self
            .mce
            .logical_children(&run.children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            let Some(ce) = item.node.as_element() else {
                continue;
            };
            if is_skipped_non_revision_run_child(ce) {
                continue;
            }
            if ce.kind == NodeKind::FldChar
                || (ce.kind == NodeKind::Generic && ce.is_wml("fldChar"))
            {
                match ce.wml_attr("fldCharType") {
                    Some("begin") => self.field_stack.begin(),
                    Some("separate") => self.field_stack.separate(),
                    Some("end") => self.field_stack.end(&mut self.ref_targets),
                    _ => {}
                }
            } else if ce.kind == NodeKind::InstrText
                || (ce.kind == NodeKind::Generic
                    && (ce.is_wml("instrText") || (allow_del && ce.is_wml("delInstrText"))))
            {
                let ce_scope = item.scope.push_element(ce);
                let text_logical = self.mce.logical_children(
                    &ce.children,
                    ce_scope.as_ref(),
                    depth,
                    MAX_INLINE_DEPTH,
                );
                for tn in text_logical.iter(ce_scope.as_ref()) {
                    if let Some(t) = tn.node.as_text() {
                        self.field_stack.push_instr(&t.value);
                    }
                }
            }
        }
    }
}
