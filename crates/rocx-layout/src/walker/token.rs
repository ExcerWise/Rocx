use super::{
    Arc, FldCharKind, InlineBreakKind, InlineInheritedState, InlineToken, InlineWalkContext,
    MAX_INLINE_DEPTH, MarkupViewMode, MceScope, NodeId, NodeKind, OoxmlElement, OoxmlNode,
    ResolvedRunStyle, RevisionDecoration, RevisionKind, RubyAlign, RubyRunPart, RubyWalkData,
    block_revision_kind, collect_plain_text_shallow, find_wml_child, on_off_is_true,
    parse_legacy_ff_data, parse_ruby_pr_elem, pict_has_absolute_shape, rev_author_visible,
};

impl<'a> InlineWalkContext<'a> {
    pub(super) fn push_tab_token(
        &mut self,
        node_id: NodeId,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::Tab {
            node_id,
            utf16_start: start,
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    pub(super) fn push_break_token(
        &mut self,
        ce: &OoxmlElement,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    ) {
        let kind = if ce.local_name.as_ref() != "cr" {
            match ce.wml_attr("type") {
                Some("page") => InlineBreakKind::Page,
                Some("column") => InlineBreakKind::Column,
                _ => InlineBreakKind::Line,
            }
        } else {
            InlineBreakKind::Line
        };
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::Break {
            node_id: ce.id,
            kind,
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration,
        });
    }

    pub(super) fn push_drawing_token(
        &mut self,
        ce: &Arc<OoxmlElement>,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    ) {
        let is_anchored = ce
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.kind == NodeKind::AnchoredDrawing || c.local_name.as_ref() == "anchor");
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::Drawing {
            node_id: ce.id,
            element: Arc::clone(ce),
            is_anchored,
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration,
        });
    }

    pub(super) fn push_pict_token(
        &mut self,
        ce: &Arc<OoxmlElement>,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    ) {
        let is_anchored = pict_has_absolute_shape(ce);
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::Drawing {
            node_id: ce.id,
            element: Arc::clone(ce),
            is_anchored,
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration,
        });
    }

    pub(super) fn push_embedded_object_token(
        &mut self,
        ce: &Arc<OoxmlElement>,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::EmbeddedObject {
            node_id: ce.id,
            element: Arc::clone(ce),
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration,
        });
    }

    pub(super) fn push_math_token(
        &mut self,
        ce: &Arc<OoxmlElement>,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    ) {
        let is_display = ce.local_name.as_ref() == "oMathPara";
        self.tokens.push(InlineToken::Math {
            node_id: ce.id,
            element: Arc::clone(ce),
            is_display,
            utf16_start: self.utf16_cursor,
            style: run_style.clone(),
            vanish,
            revision_decoration,
        });
    }

    pub(super) fn push_ruby_token(
        &mut self,
        ce: &Arc<OoxmlElement>,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        let data = self.extract_ruby_walk_data(ce, run_style, state, scope);
        self.tokens.push(InlineToken::Ruby {
            node_id: ce.id,
            data: Arc::new(data),
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    pub(super) fn extract_ruby_walk_data(
        &self,
        ruby: &OoxmlElement,
        base_style: &ResolvedRunStyle,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) -> RubyWalkData {
        let mut align = RubyAlign::Center;
        let mut hps_pt = None;
        let mut hps_raise_pt = None;
        let mut hps_base_pt = None;
        let mut lid = None;
        let mut rt_elem = None;
        let mut base_elem = None;

        let logical = self
            .mce
            .logical_children(&ruby.children, scope, 0, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            let Some(child) = item.node.as_element() else {
                continue;
            };
            if child.kind == NodeKind::RubyProperties || child.is_wml("rubyPr") {
                parse_ruby_pr_elem(
                    child,
                    &mut align,
                    &mut hps_pt,
                    &mut hps_raise_pt,
                    &mut hps_base_pt,
                    &mut lid,
                );
            } else if child.kind == NodeKind::RubyText || child.is_wml("rt") {
                rt_elem = Some((child, item.scope));
            } else if child.kind == NodeKind::RubyBase || child.is_wml("rubyBase") {
                base_elem = Some((child, item.scope));
            }
        }

        let rt_runs = rt_elem
            .map(|(el, sc)| self.collect_ruby_content_runs(el, base_style, hps_pt, state, sc, 0))
            .unwrap_or_default();
        let base_runs = base_elem
            .map(|(el, sc)| {
                self.collect_ruby_content_runs(el, base_style, hps_base_pt, state, sc, 0)
            })
            .unwrap_or_default();

        RubyWalkData {
            align,
            hps_pt,
            hps_raise_pt,
            hps_base_pt,
            lid,
            rt_runs,
            base_runs,
        }
    }

    pub(super) fn collect_ruby_content_runs(
        &self,
        container: &OoxmlElement,
        parent_style: &ResolvedRunStyle,
        fallback_size_pt: Option<f32>,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
        depth: usize,
    ) -> Vec<RubyRunPart> {
        let mut out = Vec::new();
        if depth > MAX_INLINE_DEPTH {
            return out;
        }
        let logical =
            self.mce
                .logical_children(&container.children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            let Some(ce) = item.node.as_element() else {
                continue;
            };
            if let Some(rev_kind) = block_revision_kind(ce) {
                let is_ins_like =
                    matches!(rev_kind, RevisionKind::Insertion | RevisionKind::MoveTo);
                let (allow, next_rev, allow_del) = match self.mode {
                    MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => {
                        (is_ins_like, None, false)
                    }
                    MarkupViewMode::Original => (!is_ins_like, None, true),
                    MarkupViewMode::AllMarkup => {
                        let visible = self.filter.show_insertions_deletions
                            && rev_author_visible(ce, self.filter);
                        let dec = visible.then(|| RevisionDecoration {
                            kind: rev_kind,
                            author_color: self.elem_author_color(ce),
                        });
                        (true, dec, !is_ins_like)
                    }
                };
                if allow {
                    let rev_state = InlineInheritedState {
                        active_rev: next_rev.or(state.active_rev),
                        allow_del_text: state.allow_del_text || allow_del,
                        ..state
                    };
                    let child_scope = item.scope.push_element(ce);
                    out.extend(self.collect_ruby_content_runs(
                        ce,
                        parent_style,
                        fallback_size_pt,
                        rev_state,
                        child_scope.as_ref(),
                        depth + 1,
                    ));
                }
                continue;
            }
            if ce.kind == NodeKind::Run || ce.is_wml("r") {
                let r_pr = find_wml_child(ce, "rPr");
                let mut resolved =
                    self.cascade
                        .resolve_run_for_markup_mode(parent_style, None, r_pr, self.mode);
                let has_explicit_sz = r_pr.is_some_and(|r| find_wml_child(r, "sz").is_some());
                if !has_explicit_sz && let Some(sz) = fallback_size_pt {
                    resolved.font_size_pt = sz;
                }
                let text = collect_plain_text_shallow(
                    ce,
                    self.mode,
                    state.allow_del_text,
                    &self.mce,
                    item.scope,
                );
                if !text.is_empty() && !resolved.is_vanish() {
                    out.push(RubyRunPart {
                        text,
                        style: resolved,
                        revision_decoration: state.active_rev,
                    });
                }
            }
        }
        out
    }

    pub(super) fn push_note_ref_token(
        &mut self,
        ce: &OoxmlElement,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let is_footnote = ce.local_name.as_ref() == "footnoteReference";
        let custom_mark_follows = ce.wml_attr("customMarkFollows").is_some_and(on_off_is_true);
        let note_id = ce
            .wml_attr("id")
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::NoteReference {
            node_id: ce.id,
            note_id,
            is_footnote,
            custom_mark_follows,
            is_note_ref_marker: false,
            utf16_start: start,
            utf16_len: 1,
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    pub(super) fn push_note_ref_marker_token(
        &mut self,
        ce: &OoxmlElement,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let is_footnote = ce.local_name.as_ref() == "footnoteRef";
        self.tokens.push(InlineToken::NoteReference {
            node_id: ce.id,
            note_id: 0,
            is_footnote,
            custom_mark_follows: false,
            is_note_ref_marker: true,
            utf16_start: self.utf16_cursor,
            utf16_len: 0,
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    pub(super) fn push_note_separator_token(
        &mut self,
        node_id: NodeId,
        is_continuation: bool,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::NoteSeparator {
            node_id,
            is_continuation,
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration,
        });
    }

    pub(super) fn push_fld_char_token(&mut self, ce: &OoxmlElement, run_style: &ResolvedRunStyle) {
        let Some(kind) = ce.wml_attr("fldCharType").and_then(|t| match t {
            "begin" => Some(FldCharKind::Begin),
            "separate" => Some(FldCharKind::Separate),
            "end" => Some(FldCharKind::End),
            _ => None,
        }) else {
            return;
        };
        let legacy_form = if kind == FldCharKind::Begin {
            parse_legacy_ff_data(ce)
        } else {
            None
        };
        if let Some(ref lf) = legacy_form {
            self.sdt_controls.push(lf.to_control_box());
        }
        self.tokens.push(InlineToken::FldChar {
            node_id: ce.id,
            kind,
            utf16_offset: self.utf16_cursor,
            legacy_form,
            style: run_style.clone(),
        });
    }

    pub(super) fn push_instr_text_token(
        &mut self,
        ce: &OoxmlElement,
        run_style: &ResolvedRunStyle,
    ) {
        let mut text = String::new();
        for child in &ce.children {
            if let Some(t) = child.as_text() {
                text.push_str(&t.value);
            }
        }
        self.tokens.push(InlineToken::InstrText {
            text,
            style: run_style.clone(),
        });
    }

    pub(super) fn record_bookmark_start(&mut self, elem: &OoxmlElement) {
        if let (Some(id), Some(name)) = (elem.wml_attr("id"), elem.wml_attr("name")) {
            self.id_to_bookmark_name
                .insert(id.to_owned(), name.to_owned());
            self.open_bookmarks.insert(id.to_owned(), self.utf16_cursor);
            self.bookmark_start_ids
                .push((id.to_owned(), name.to_owned()));
            self.tokens.push(InlineToken::BookmarkStart {
                id: id.to_owned(),
                name: name.to_owned(),
                utf16_offset: self.utf16_cursor,
            });
        }
    }

    pub(super) fn record_bookmark_end(&mut self, elem: &OoxmlElement) {
        if let Some(id) = elem.wml_attr("id") {
            if let Some(start) = self.open_bookmarks.remove(id)
                && let Some(name) = self.id_to_bookmark_name.get(id)
            {
                self.bookmark_spans
                    .push((name.clone(), start, self.utf16_cursor));
            }
            self.bookmark_end_ids.push(id.to_owned());
            self.tokens.push(InlineToken::BookmarkEnd {
                id: id.to_owned(),
                utf16_offset: self.utf16_cursor,
            });
        }
    }
}
