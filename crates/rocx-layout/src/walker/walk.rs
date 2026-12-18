use super::{
    Arc, AuthorColorIndex, BidiOverrideDir, InlineInheritedState, InlineToken, InlineWalkContext,
    MAX_INLINE_DEPTH, MAX_OPEN_COMMENTS, MarkupViewMode, MceScope, NodeId, NodeKind, OoxmlElement,
    OoxmlNode, ParaChangeMarker, ParaCommentSpan, PositionalTabSpec, ResolvedRunStyle,
    RevisionDecoration, RevisionKind, XmlNamespace, block_revision_kind,
    collect_plain_text_shallow, decode_symbol_elem, elem_author_opt, elem_wml_id_opt,
    find_sdt_content, find_wml_child, first_token_style, is_skipped_non_revision_inline,
    is_skipped_non_revision_run_child, last_wml_child, parse_sdt_metadata,
    resolve_hyperlink_target, rev_author_visible, sdt_content_has_drawing,
};

impl<'a> InlineWalkContext<'a> {
    pub(super) fn elem_author_color(&self, elem: &OoxmlElement) -> AuthorColorIndex {
        self.catalog.map_or(AuthorColorIndex(0), |c| {
            c.color_for_author(elem_author_opt(elem).unwrap_or(""))
        })
    }

    pub(super) fn comment_color(&self, comment_id: &str) -> AuthorColorIndex {
        self.catalog
            .map_or(AuthorColorIndex(0), |c| c.color_for_comment(comment_id))
    }

    pub(super) fn comment_visible(&self, comment_id: &str) -> bool {
        self.catalog
            .is_none_or(|c| c.is_comment_visible(comment_id, self.filter))
    }

    pub(super) fn handle_comment_marker(&mut self, elem: &OoxmlElement) {
        if !self.collect_comments {
            return;
        }
        let Some(cid) = elem_wml_id_opt(elem) else {
            return;
        };
        if elem.kind == NodeKind::CommentRangeStart || elem.is_wml("commentRangeStart") {
            if !self.comment_visible(cid) {
                return;
            }
            if self.open_comments.len() < MAX_OPEN_COMMENTS
                && !self.open_comments.iter().any(|existing| existing == cid)
            {
                self.open_comments.push(cid.to_owned());
            }
            self.para_comment_starts
                .insert(cid.to_owned(), (self.utf16_cursor, true));
        } else if elem.kind == NodeKind::CommentRangeEnd || elem.is_wml("commentRangeEnd") {
            self.open_comments.retain(|existing| existing != cid);
            if let Some((start_u16, is_start_paragraph)) = self.para_comment_starts.remove(cid) {
                self.comment_spans.push(ParaCommentSpan {
                    comment_id: cid.to_owned(),
                    utf16_start: start_u16,
                    utf16_end: self.utf16_cursor.max(start_u16),
                    author_color: self.comment_color(cid),
                    is_start_paragraph,
                });
            }
        } else if (elem.kind == NodeKind::CommentReference || elem.is_wml("commentReference"))
            && self.comment_visible(cid)
        {
            self.point_comment_refs
                .push((cid.to_owned(), self.utf16_cursor));
        }
    }

    pub(super) fn collect_comment_markers_only(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        scope: &MceScope,
    ) {
        if !self.collect_comments || depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
            return;
        }
        let child_scope = scope.push_element(elem);
        let logical = self.mce.logical_children(
            &elem.children,
            child_scope.as_ref(),
            depth,
            MAX_INLINE_DEPTH,
        );
        for item in logical.iter(child_scope.as_ref()) {
            if let Some(ce) = item.node.as_element() {
                self.handle_comment_marker(ce);
                self.collect_comment_markers_only(ce, depth + 1, item.scope);
            }
        }
    }

    pub(super) fn finalize_paragraph_comments(&mut self) {
        let end_u16 = self.utf16_cursor;
        let open = std::mem::take(&mut self.para_comment_starts);
        for (cid, (start_u16, is_start_paragraph)) in open {
            let color = self.comment_color(&cid);
            self.comment_spans.push(ParaCommentSpan {
                comment_id: cid,
                utf16_start: start_u16,
                utf16_end: end_u16.max(start_u16),
                author_color: color,
                is_start_paragraph,
            });
        }
        let point_refs = std::mem::take(&mut self.point_comment_refs);
        for (cid, pos) in point_refs {
            if !self.comment_spans.iter().any(|s| s.comment_id == cid) {
                let color = self.comment_color(&cid);
                self.comment_spans.push(ParaCommentSpan {
                    comment_id: cid,
                    utf16_start: pos,
                    utf16_end: pos,
                    author_color: color,
                    is_start_paragraph: true,
                });
            }
        }
    }

    pub(super) fn walk_children(
        &mut self,
        children: &[OoxmlNode],
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        let logical = self
            .mce
            .logical_children(children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            let Some(elem) = item.node.as_element() else {
                continue;
            };
            self.walk_element(elem, depth + 1, state, item.scope);
        }
    }

    pub(super) fn walk_element(
        &mut self,
        elem: &Arc<OoxmlElement>,
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
            return;
        }
        self.handle_comment_marker(elem);

        if let Some(rev_kind) = block_revision_kind(elem) {
            self.walk_revision_wrapper(elem, rev_kind, depth, state, scope);
            return;
        }
        if is_skipped_non_revision_inline(elem) {
            self.collect_comment_markers_only(elem, depth, scope);
            return;
        }
        let child_scope = scope.push_element(elem);
        if elem.kind == NodeKind::DeletedText
            || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))
        {
            if state.allow_del_text {
                self.push_text_elem(
                    elem,
                    self.default_run_style,
                    false,
                    state,
                    child_scope.as_ref(),
                );
            }
            return;
        }

        match elem.kind {
            NodeKind::BookmarkStart => self.record_bookmark_start(elem),
            NodeKind::BookmarkEnd => self.record_bookmark_end(elem),
            NodeKind::Hyperlink => {
                let resolved = resolve_hyperlink_target(self.pkg, self.part_id, elem);
                let next_link = resolved.as_ref().or(state.hyperlink);
                self.walk_children(
                    &elem.children,
                    depth,
                    InlineInheritedState {
                        hyperlink: next_link,
                        ..state
                    },
                    child_scope.as_ref(),
                );
            }
            NodeKind::ContentControl => {
                self.walk_inline_sdt(elem, depth, state, child_scope.as_ref())
            }
            NodeKind::FldSimple => self.walk_fld_simple(elem, depth, state, child_scope.as_ref()),
            NodeKind::Run => self.walk_run(elem, depth, state, child_scope.as_ref()),
            NodeKind::Generic => self.walk_generic_inline(elem, depth, state, child_scope.as_ref()),
            _ => {}
        }
    }

    pub(super) fn walk_revision_wrapper(
        &mut self,
        elem: &OoxmlElement,
        rev_kind: RevisionKind,
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        let child_scope = scope.push_element(elem);
        let is_ins_like = matches!(rev_kind, RevisionKind::Insertion | RevisionKind::MoveTo);
        match self.mode {
            MarkupViewMode::NoMarkup => {
                if is_ins_like {
                    self.walk_children(
                        &elem.children,
                        depth,
                        InlineInheritedState {
                            active_rev: None,
                            allow_del_text: false,
                            ..state
                        },
                        child_scope.as_ref(),
                    );
                }
            }
            MarkupViewMode::SimpleMarkup => {
                let visible =
                    self.filter.show_insertions_deletions && rev_author_visible(elem, self.filter);
                if is_ins_like {
                    let start = self.utf16_cursor;
                    self.walk_children(
                        &elem.children,
                        depth,
                        InlineInheritedState {
                            active_rev: None,
                            allow_del_text: false,
                            ..state
                        },
                        child_scope.as_ref(),
                    );
                    if visible {
                        self.change_markers.push(ParaChangeMarker {
                            utf16_start: start,
                            utf16_end: self.utf16_cursor,
                            author_color: self.elem_author_color(elem),
                        });
                    }
                } else {
                    if visible {
                        self.change_markers.push(ParaChangeMarker {
                            utf16_start: self.utf16_cursor,
                            utf16_end: self.utf16_cursor,
                            author_color: self.elem_author_color(elem),
                        });
                    }
                    self.collect_comment_markers_only(elem, depth, scope);
                }
            }
            MarkupViewMode::Original => {
                if !is_ins_like {
                    self.walk_children(
                        &elem.children,
                        depth,
                        InlineInheritedState {
                            active_rev: None,
                            allow_del_text: true,
                            ..state
                        },
                        child_scope.as_ref(),
                    );
                }
            }
            MarkupViewMode::AllMarkup => {
                let visible =
                    self.filter.show_insertions_deletions && rev_author_visible(elem, self.filter);
                let author_color = self.elem_author_color(elem);
                if is_ins_like {
                    let effective = if visible {
                        Some(RevisionDecoration {
                            kind: rev_kind,
                            author_color,
                        })
                    } else {
                        state.active_rev
                    };
                    let start = self.utf16_cursor;
                    self.walk_children(
                        &elem.children,
                        depth,
                        InlineInheritedState {
                            active_rev: effective,
                            ..state
                        },
                        child_scope.as_ref(),
                    );
                    if visible {
                        self.change_markers.push(ParaChangeMarker {
                            utf16_start: start,
                            utf16_end: self.utf16_cursor,
                            author_color,
                        });
                    }
                } else if visible {
                    let dec = Some(RevisionDecoration {
                        kind: rev_kind,
                        author_color,
                    });
                    let start = self.utf16_cursor;
                    self.walk_children(
                        &elem.children,
                        depth,
                        InlineInheritedState {
                            active_rev: dec,
                            allow_del_text: true,
                            ..state
                        },
                        child_scope.as_ref(),
                    );
                    self.change_markers.push(ParaChangeMarker {
                        utf16_start: start,
                        utf16_end: self.utf16_cursor,
                        author_color,
                    });
                } else {
                    self.collect_comment_markers_only(elem, depth, scope);
                }
            }
        }
    }

    pub(super) fn walk_generic_inline(
        &mut self,
        elem: &Arc<OoxmlElement>,
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        if crate::omml::is_omml_root(elem) {
            self.push_math_token(elem, self.default_run_style, false, state.active_rev);
            return;
        }
        if elem.is_wml("drawing") {
            self.push_drawing_token(elem, self.default_run_style, false, state.active_rev);
            return;
        }
        if elem.is_wml("r") {
            self.walk_run(elem, depth, state, scope);
            return;
        }
        if elem.namespace == XmlNamespace::Wml
            && matches!(elem.local_name.as_ref(), "smartTag" | "customXml")
        {
            self.walk_children(&elem.children, depth, state, scope);
            return;
        }
        if elem.is_wml("dir") || elem.is_wml("bdo") {
            let next_dir = match elem.wml_attr("val") {
                Some("rtl") => Some(BidiOverrideDir::Rtl),
                Some("ltr") => Some(BidiOverrideDir::Ltr),
                _ => state.bidi_dir,
            };
            self.tokens.push(InlineToken::BidiControl {
                node_id: elem.id,
                utf16_offset: self.utf16_cursor,
                dir: next_dir.unwrap_or(BidiOverrideDir::Ltr),
                style: self.default_run_style.clone(),
            });
            self.walk_children(
                &elem.children,
                depth,
                InlineInheritedState {
                    bidi_dir: next_dir,
                    ..state
                },
                scope,
            );
        }
    }

    pub(super) fn walk_inline_sdt(
        &mut self,
        sdt: &OoxmlElement,
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        let meta = parse_sdt_metadata(sdt);
        let content = find_sdt_content(sdt);
        let fallback_text = content
            .map(|c| {
                let c_scope = scope.push_element(c);
                collect_plain_text_shallow(
                    c,
                    self.mode,
                    state.allow_del_text,
                    &self.mce,
                    c_scope.as_ref(),
                )
            })
            .unwrap_or_default();
        let has_picture = content.is_some_and(|c| {
            let c_scope = scope.push_element(c);
            sdt_content_has_drawing(c, &self.mce, c_scope.as_ref(), 0)
        });
        let ctrl_idx = if let Some(m) = meta
            && m.is_form_eligible
        {
            self.sdt_controls
                .push(m.to_control_box(&fallback_text, has_picture));
            Some(self.sdt_controls.len() - 1)
        } else {
            None
        };
        let start_u16 = self.utf16_cursor;
        if let Some(content) = content {
            let c_scope = scope.push_element(content);
            self.walk_children(&content.children, depth, state, c_scope.as_ref());
        }
        let end_u16 = self.utf16_cursor;
        if let Some(idx) = ctrl_idx {
            self.sdt_controls[idx].utf16_range = Some((start_u16, end_u16));
        }
    }

    pub(super) fn walk_fld_simple(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        let instr = elem.wml_attr("instr").unwrap_or("").to_owned();
        let start_utf16 = self.utf16_cursor;
        let saved_tokens = std::mem::take(&mut self.tokens);
        self.walk_children(&elem.children, depth, state, scope);
        let cached_tokens = std::mem::replace(&mut self.tokens, saved_tokens);
        let cached_utf16_len = self.utf16_cursor.saturating_sub(start_utf16);
        let style =
            first_token_style(&cached_tokens).unwrap_or_else(|| self.default_run_style.clone());
        self.tokens.push(InlineToken::FldSimple {
            node_id: elem.id,
            instr,
            cached_tokens,
            utf16_start: start_utf16,
            cached_utf16_len,
            style,
            hyperlink: state.hyperlink.cloned(),
            revision_decoration: state.active_rev,
        });
    }

    pub(super) fn walk_run(
        &mut self,
        run: &OoxmlElement,
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        let r_pr = find_wml_child(run, "rPr");
        let run_style =
            self.cascade
                .resolve_run_for_markup_mode(self.default_run_style, None, r_pr, self.mode);
        let vanish = run_style.is_vanish();

        let fmt_author = if self.collect_changes && self.filter.show_formatting {
            r_pr.and_then(|r| last_wml_child(r, "rPrChange"))
                .filter(|chg| rev_author_visible(chg, self.filter))
                .map(|chg| self.elem_author_color(chg))
        } else {
            None
        };
        let run_rev = if self.mode == MarkupViewMode::AllMarkup {
            state.active_rev.or_else(|| {
                fmt_author.map(|author_color| RevisionDecoration {
                    kind: RevisionKind::FormatChange,
                    author_color,
                })
            })
        } else {
            state.active_rev
        };
        let child_state = InlineInheritedState {
            active_rev: run_rev,
            ..state
        };

        let start_u16 = self.utf16_cursor;
        let logical = self
            .mce
            .logical_children(&run.children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            if let OoxmlNode::Element(ce) = item.node {
                self.walk_run_child(ce, depth, &run_style, vanish, child_state, item.scope);
            }
        }
        if let Some(author_color) = fmt_author {
            self.change_markers.push(ParaChangeMarker {
                utf16_start: start_u16,
                utf16_end: self.utf16_cursor,
                author_color,
            });
        }
    }

    pub(super) fn walk_run_child(
        &mut self,
        ce: &Arc<OoxmlElement>,
        depth: usize,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        self.handle_comment_marker(ce);
        if is_skipped_non_revision_run_child(ce) {
            return;
        }
        if let Some(rev_kind) = block_revision_kind(ce) {
            if depth < MAX_INLINE_DEPTH {
                self.walk_revision_wrapper(ce, rev_kind, depth + 1, state, scope);
            }
            return;
        }
        let child_scope = scope.push_element(ce);
        match ce.kind {
            NodeKind::Text => {
                self.push_text_elem(ce, run_style, vanish, state, child_scope.as_ref());
            }
            NodeKind::DeletedText => {
                if state.allow_del_text {
                    self.push_text_elem(ce, run_style, vanish, state, child_scope.as_ref());
                }
            }
            NodeKind::Tab => self.push_tab_token(ce.id, run_style, vanish, state),
            NodeKind::HardBreak => self.push_break_token(ce, run_style, vanish, state.active_rev),
            NodeKind::Drawing => self.push_drawing_token(ce, run_style, vanish, state.active_rev),
            NodeKind::EmbeddedObject => {
                self.push_embedded_object_token(ce, run_style, vanish, state.active_rev);
            }
            NodeKind::Ruby => {
                self.push_ruby_token(ce, run_style, vanish, state, child_scope.as_ref());
            }
            NodeKind::NoteReference => self.push_note_ref_token(ce, run_style, vanish, state),
            NodeKind::NoteRef => self.push_note_ref_marker_token(ce, run_style, vanish, state),
            NodeKind::Separator => {
                self.push_note_separator_token(ce.id, false, run_style, vanish, state.active_rev);
            }
            NodeKind::ContinuationSeparator => {
                self.push_note_separator_token(ce.id, true, run_style, vanish, state.active_rev);
            }
            NodeKind::FldChar => self.push_fld_char_token(ce, run_style),
            NodeKind::InstrText => self.push_instr_text_token(ce, run_style),
            NodeKind::Generic => {
                self.walk_generic_run_child(ce, run_style, vanish, state, child_scope.as_ref());
            }
            _ => {}
        }
    }

    pub(super) fn walk_generic_run_child(
        &mut self,
        ce: &Arc<OoxmlElement>,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        if ce.is_wml("t") {
            self.push_text_elem(ce, run_style, vanish, state, scope);
        } else if ce.is_wml("tab") {
            self.push_tab_token(ce.id, run_style, vanish, state);
        } else if ce.is_wml("br") || ce.is_wml("cr") {
            self.push_break_token(ce, run_style, vanish, state.active_rev);
        } else if ce.is_wml("delText") {
            if state.allow_del_text {
                self.push_text_elem(ce, run_style, vanish, state, scope);
            }
        } else if ce.is_wml("delInstrText") {
            if state.allow_del_text {
                self.push_instr_text_token(ce, run_style);
            }
        } else if ce.is_wml("noBreakHyphen") {
            self.push_no_break_hyphen_token(ce.id, run_style, vanish, state);
        } else if ce.is_wml("softHyphen") {
            self.push_soft_hyphen_token(ce.id, run_style, vanish, state);
        } else if ce.is_wml("sym") {
            self.push_sym_token(ce, run_style, vanish, state);
        } else if ce.is_wml("ptab") {
            self.push_ptab_token(ce, run_style, vanish, state);
        } else if ce.is_wml("fldChar") {
            self.push_fld_char_token(ce, run_style);
        } else if ce.is_wml("instrText") {
            self.push_instr_text_token(ce, run_style);
        } else if ce.is_wml("drawing")
            || (ce.namespace == XmlNamespace::W14 && ce.local_name.as_ref() == "contentPart")
        {
            self.push_drawing_token(ce, run_style, vanish, state.active_rev);
        } else if ce.is_wml("pict") {
            self.push_pict_token(ce, run_style, vanish, state.active_rev);
        } else if ce.is_wml("object") {
            self.push_embedded_object_token(ce, run_style, vanish, state.active_rev);
        } else if ce.is_wml("ruby") {
            self.push_ruby_token(ce, run_style, vanish, state, scope);
        } else if ce.is_wml("footnoteReference") || ce.is_wml("endnoteReference") {
            self.push_note_ref_token(ce, run_style, vanish, state);
        } else if ce.is_wml("footnoteRef") || ce.is_wml("endnoteRef") {
            self.push_note_ref_marker_token(ce, run_style, vanish, state);
        } else if ce.is_wml("separator") {
            self.push_note_separator_token(ce.id, false, run_style, vanish, state.active_rev);
        } else if ce.is_wml("continuationSeparator") {
            self.push_note_separator_token(ce.id, true, run_style, vanish, state.active_rev);
        } else if crate::omml::is_omml_root(ce) {
            self.push_math_token(ce, run_style, vanish, state.active_rev);
        }
    }

    pub(super) fn push_no_break_hyphen_token(
        &mut self,
        node_id: NodeId,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::Text {
            node_id,
            text: "\u{2011}".to_owned(),
            utf16_start: start,
            utf16_len: 1,
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            bidi_dir: state.bidi_dir,
            revision_decoration: state.active_rev,
        });
    }

    pub(super) fn push_soft_hyphen_token(
        &mut self,
        node_id: NodeId,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::SoftHyphen {
            node_id,
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    pub(super) fn push_sym_token(
        &mut self,
        ce: &OoxmlElement,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        let font_family = ce.wml_attr("font").map(Arc::from);
        let glyph_char = decode_symbol_elem(ce, font_family.as_deref());
        self.tokens.push(InlineToken::Symbol {
            node_id: ce.id,
            glyph_char,
            font_family,
            utf16_start: start,
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    pub(super) fn push_ptab_token(
        &mut self,
        ce: &OoxmlElement,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::PositionalTab {
            node_id: ce.id,
            utf16_start: start,
            spec: PositionalTabSpec::from_wml_elem(ce),
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    pub(super) fn push_text_elem(
        &mut self,
        elem: &OoxmlElement,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        let mut text = String::new();
        let logical = self
            .mce
            .logical_children(&elem.children, scope, 0, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            if let Some(t) = item.node.as_text() {
                text.push_str(&t.value);
            }
        }
        if self.multiline_text && text.contains(['\u{2028}', '\t']) {
            for part in text.split_inclusive(['\u{2028}', '\t']) {
                let content = part.trim_end_matches(['\u{2028}', '\t']);
                if !content.is_empty() {
                    self.push_literal_text(elem, content.to_owned(), run_style, vanish, state);
                }
                if part.ends_with('\t') {
                    self.push_tab_token(elem.id, run_style, vanish, state);
                } else if part.ends_with('\u{2028}') {
                    self.push_break_token(elem, run_style, vanish, state.active_rev);
                }
            }
        } else {
            self.push_literal_text(elem, text, run_style, vanish, state);
        }
    }

    fn push_literal_text(
        &mut self,
        elem: &OoxmlElement,
        text: String,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let utf16_len = text.encode_utf16().count() as u32;
        if utf16_len == 0 {
            return;
        }
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(utf16_len);
        self.tokens.push(InlineToken::Text {
            node_id: elem.id,
            text,
            utf16_start: start,
            utf16_len,
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            bidi_dir: state.bidi_dir,
            revision_decoration: state.active_rev,
        });
    }
}
