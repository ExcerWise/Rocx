use super::{
    Arc, BreakKind, ComplexFieldState, ExportSession, ImportWarning, ImportWarningKind, InlineAtom,
    InlineCollector, MAX_INLINE_DEPTH, MceContext, MceScope, NodeKind, OoxmlElement, OoxmlNode,
    PartId, RunFlags, TargetMode, XmlNamespace, attach_hyperlink_to_atom,
    collect_plain_text_from_atoms, decode_symbol_char, find_sdt_content, find_wml_child,
    is_omml_elem, is_skipped_in_final, is_skipped_revision_or_marker, parse_dynamic_page_field,
    parse_first_field_arg, sanitize_anchor_fragment, sanitize_hyperlink_url,
    strip_ascii_prefix_ignore_case,
};

impl<'r, 'e> InlineCollector<'r, 'e> {
    pub(super) fn from_session(
        session: &'r mut ExportSession<'_>,
        part_id: &'r PartId,
        base_run: RunFlags,
        inside_note: bool,
    ) -> Self {
        let root_scope = MceScope::from_part_body(session.pkg.part(part_id));
        Self::from_session_in_scope(session, part_id, root_scope, base_run, inside_note)
    }

    pub(super) fn from_session_in_scope(
        session: &'r mut ExportSession<'_>,
        part_id: &'r PartId,
        root_scope: MceScope,
        base_run: RunFlags,
        inside_note: bool,
    ) -> Self {
        Self {
            pkg: session.pkg,
            styles: session.styles,
            warnings: &mut session.warnings,
            suppress_warnings: session.suppress_warnings,
            part_id,
            mce: MceContext::standard(),
            root_scope,
            base_run,
            inside_note,
            utf16_cursor: 0,
            atoms: Vec::new(),
            complex_field_stack: Vec::new(),
            strip_leading_note_space: false,
        }
    }

    pub(super) fn push_loss(&mut self, msg: &str) {
        if self.suppress_warnings {
            return;
        }
        self.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some(self.part_id.as_str().to_owned()),
            message: msg.to_owned(),
        });
    }

    pub(super) fn push_atom(&mut self, atom: InlineAtom<'e>) {
        if let Some(field) = self.complex_field_stack.last_mut() {
            if field.in_result {
                field.result_atoms.push(atom);
            }
        } else {
            self.atoms.push(atom);
        }
    }

    pub(super) fn walk_children(
        &mut self,
        children: &'e [OoxmlNode],
        depth: usize,
        hyperlink: Option<&str>,
    ) {
        let scope = self.root_scope.clone();
        self.walk_children_in_scope(children, depth, hyperlink, &scope);
    }

    pub(super) fn walk_children_in_scope(
        &mut self,
        children: &'e [OoxmlNode],
        depth: usize,
        hyperlink: Option<&str>,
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
            self.walk_element(elem.as_ref(), depth + 1, hyperlink, item.scope);
        }
    }

    pub(super) fn walk_element(
        &mut self,
        elem: &'e OoxmlElement,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH || is_skipped_in_final(elem) {
            return;
        }
        let child_scope = scope.push_element(elem);
        match elem.kind {
            NodeKind::Run => self.walk_run(elem, depth, hyperlink, child_scope.as_ref()),
            NodeKind::Hyperlink => {
                let resolved = self.resolve_hyperlink_elem(elem);
                let next_link = resolved.as_deref().or(hyperlink);
                self.walk_children_in_scope(&elem.children, depth, next_link, child_scope.as_ref());
            }
            NodeKind::FldSimple => {
                self.walk_fld_simple(elem, depth, hyperlink, child_scope.as_ref());
            }
            NodeKind::ContentControl => {
                if let Some(content) = find_sdt_content(elem) {
                    let c_scope = child_scope.push_element(content);
                    self.walk_children_in_scope(
                        &content.children,
                        depth,
                        hyperlink,
                        c_scope.as_ref(),
                    );
                }
            }
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo => {
                self.walk_children_in_scope(&elem.children, depth, hyperlink, child_scope.as_ref());
            }
            NodeKind::Generic => {
                self.walk_generic(elem, depth, hyperlink, child_scope.as_ref());
            }
            _ => {}
        }
    }

    pub(super) fn walk_generic(
        &mut self,
        elem: &'e OoxmlElement,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if is_omml_elem(elem) {
            self.push_atom(InlineAtom::Math {
                elem,
                utf16_start: self.utf16_cursor,
                hyperlink: hyperlink.map(str::to_owned),
            });
            return;
        }
        if elem.is_wml("drawing") {
            let start = self.utf16_cursor;
            self.utf16_cursor = self.utf16_cursor.saturating_add(1);
            self.push_atom(InlineAtom::Drawing {
                elem,
                utf16_start: start,
                hyperlink: hyperlink.map(str::to_owned),
            });
            return;
        }
        if elem.is_wml("r") {
            self.walk_run(elem, depth, hyperlink, scope);
            return;
        }
        if elem.is_wml("fldSimple") {
            self.walk_fld_simple(elem, depth, hyperlink, scope);
            return;
        }
        if elem.is_wml("ins")
            || elem.is_wml("moveTo")
            || (elem.namespace == XmlNamespace::Wml
                && matches!(
                    elem.local_name.as_ref(),
                    "smartTag" | "customXml" | "dir" | "bdo"
                ))
        {
            self.walk_children_in_scope(&elem.children, depth, hyperlink, scope);
        }
    }

    pub(super) fn walk_fld_simple(
        &mut self,
        elem: &'e OoxmlElement,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        let instr = elem.wml_attr("instr").unwrap_or("");
        if let Some(field_kind) = parse_dynamic_page_field(instr) {
            let start = self.utf16_cursor;
            let mut sub = InlineCollector {
                pkg: self.pkg,
                styles: self.styles,
                warnings: self.warnings,
                suppress_warnings: self.suppress_warnings,
                part_id: self.part_id,
                mce: self.mce.clone(),
                root_scope: scope.clone(),
                base_run: self.base_run,
                inside_note: self.inside_note,
                utf16_cursor: start,
                atoms: Vec::new(),
                complex_field_stack: Vec::new(),
                strip_leading_note_space: false,
            };
            sub.walk_children_in_scope(&elem.children, depth, hyperlink, scope);
            let end = sub.utf16_cursor;
            let fallback_text = collect_plain_text_from_atoms(&sub.atoms);
            self.utf16_cursor = end;
            self.push_atom(InlineAtom::PageField {
                kind: field_kind,
                fallback_text,
                utf16_start: start,
                utf16_len: end.saturating_sub(start),
                flags: self.base_run,
                hyperlink: hyperlink.map(str::to_owned),
            });
            return;
        }
        let field_link = self.extract_field_hyperlink(instr);
        let next_link = field_link.as_deref().or(hyperlink);
        self.walk_children_in_scope(&elem.children, depth, next_link, scope);
    }

    pub(super) fn walk_run(
        &mut self,
        run: &'e OoxmlElement,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        let r_pr = find_wml_child(run, "rPr").map(Arc::as_ref);
        let flags = self.styles.resolve_run_flags(&self.base_run, r_pr);
        self.walk_run_children(&run.children, flags, depth, hyperlink, scope);
    }

    pub(super) fn walk_run_children(
        &mut self,
        children: &'e [OoxmlNode],
        flags: RunFlags,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        let logical = self
            .mce
            .logical_children(children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            if let Some(ce) = item.node.as_element() {
                self.walk_run_child(ce.as_ref(), flags, depth + 1, hyperlink, item.scope);
            }
        }
    }

    pub(super) fn walk_run_child(
        &mut self,
        ce: &'e OoxmlElement,
        flags: RunFlags,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH || is_skipped_revision_or_marker(ce) {
            return;
        }
        let child_scope = scope.push_element(ce);
        match ce.kind {
            NodeKind::RunProperties
            | NodeKind::DeletedText
            | NodeKind::CommentReference
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom => {}
            NodeKind::FldChar => self.handle_fld_char(ce),
            NodeKind::InstrText => self.handle_instr_text(ce),
            NodeKind::Text => self.handle_text_elem(ce, flags, hyperlink),
            NodeKind::Tab => self.push_tab_atom(flags, hyperlink),
            NodeKind::HardBreak => self.push_break_atom(ce, flags, hyperlink),
            NodeKind::Drawing => self.push_drawing_atom(ce, flags, hyperlink),
            NodeKind::NoteReference => self.push_note_reference_atom(ce, flags, hyperlink),
            NodeKind::NoteRef => self.mark_note_ref_if_needed(),
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo => {
                self.walk_run_children(&ce.children, flags, depth, hyperlink, child_scope.as_ref());
            }
            NodeKind::Generic => {
                self.walk_generic_run_child(ce, flags, depth, hyperlink, child_scope.as_ref());
            }
            _ => {}
        }
    }

    pub(super) fn walk_generic_run_child(
        &mut self,
        ce: &'e OoxmlElement,
        flags: RunFlags,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if is_omml_elem(ce) {
            if !flags.vanish {
                self.push_atom(InlineAtom::Math {
                    elem: ce,
                    utf16_start: self.utf16_cursor,
                    hyperlink: hyperlink.map(str::to_owned),
                });
            }
            return;
        }
        if ce.namespace != XmlNamespace::Wml {
            return;
        }
        match ce.local_name.as_ref() {
            "t" => self.handle_text_elem(ce, flags, hyperlink),
            "tab" => self.push_tab_atom(flags, hyperlink),
            "br" | "cr" => self.push_break_atom(ce, flags, hyperlink),
            "noBreakHyphen" => self.push_literal_text("\u{2011}", flags, hyperlink),
            "softHyphen" => self.utf16_cursor = self.utf16_cursor.saturating_add(1),
            "sym" => self.push_symbol_atom(ce, flags, hyperlink),
            "fldChar" => self.handle_fld_char(ce),
            "instrText" => self.handle_instr_text(ce),
            "drawing" => self.push_drawing_atom(ce, flags, hyperlink),
            "pict" if !flags.vanish => self.push_atom(InlineAtom::Drawing {
                elem: ce,
                utf16_start: self.utf16_cursor,
                hyperlink: hyperlink.map(str::to_owned),
            }),
            "footnoteReference" | "endnoteReference" => {
                self.push_note_reference_atom(ce, flags, hyperlink);
            }
            "footnoteRef" | "endnoteRef" => self.mark_note_ref_if_needed(),
            "ins" | "moveTo" => {
                self.walk_run_children(&ce.children, flags, depth, hyperlink, scope)
            }
            _ => {}
        }
    }

    pub(super) fn push_tab_atom(&mut self, flags: RunFlags, hyperlink: Option<&str>) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        if !flags.vanish {
            self.push_atom(InlineAtom::Tab {
                utf16_start: start,
                flags,
                hyperlink: hyperlink.map(str::to_owned),
            });
        }
    }

    pub(super) fn push_break_atom(
        &mut self,
        ce: &OoxmlElement,
        flags: RunFlags,
        hyperlink: Option<&str>,
    ) {
        let kind = if ce.local_name.as_ref() != "cr" {
            match ce.wml_attr("type") {
                Some("page") => BreakKind::Page,
                Some("column") => BreakKind::Column,
                _ => BreakKind::Line,
            }
        } else {
            BreakKind::Line
        };
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        if !flags.vanish {
            self.push_atom(InlineAtom::Break {
                kind,
                utf16_start: start,
                hyperlink: hyperlink.map(str::to_owned),
            });
        }
    }

    pub(super) fn push_drawing_atom(
        &mut self,
        ce: &'e OoxmlElement,
        flags: RunFlags,
        hyperlink: Option<&str>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        if !flags.vanish {
            self.push_atom(InlineAtom::Drawing {
                elem: ce,
                utf16_start: start,
                hyperlink: hyperlink.map(str::to_owned),
            });
        }
    }

    pub(super) fn push_symbol_atom(
        &mut self,
        ce: &OoxmlElement,
        flags: RunFlags,
        hyperlink: Option<&str>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        if !flags.vanish {
            let ch = decode_symbol_char(ce);
            self.push_atom(InlineAtom::Text {
                text: ch.to_string(),
                utf16_start: start,
                utf16_len: 1,
                flags,
                hyperlink: hyperlink.map(str::to_owned),
            });
        }
    }

    pub(super) fn push_note_reference_atom(
        &mut self,
        ce: &OoxmlElement,
        flags: RunFlags,
        hyperlink: Option<&str>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        if !flags.vanish && !self.inside_note {
            let is_footnote = ce.local_name.as_ref() == "footnoteReference";
            if let Some(note_id) = ce.wml_attr("id").and_then(|v| v.trim().parse::<i32>().ok()) {
                self.push_atom(InlineAtom::NoteRef {
                    is_footnote,
                    note_id,
                    utf16_start: start,
                    hyperlink: hyperlink.map(str::to_owned),
                });
            }
        }
    }

    pub(super) fn mark_note_ref_if_needed(&mut self) {
        if self.inside_note && self.atoms.is_empty() {
            self.strip_leading_note_space = true;
        }
    }

    pub(super) fn handle_text_elem(
        &mut self,
        elem: &OoxmlElement,
        flags: RunFlags,
        hyperlink: Option<&str>,
    ) {
        let mut raw = String::new();
        for child in &elem.children {
            if let Some(t) = child.as_text() {
                raw.push_str(&t.value);
            }
        }
        if raw.is_empty() {
            return;
        }
        let u16_len = raw.encode_utf16().count() as u32;
        let start = self.utf16_cursor;
        self.utf16_cursor = start.saturating_add(u16_len);
        if flags.vanish {
            return;
        }
        let text = if self.strip_leading_note_space {
            self.strip_leading_note_space = false;
            raw.strip_prefix(' ').unwrap_or(&raw).to_owned()
        } else {
            raw
        };
        if text.is_empty() {
            return;
        }
        self.push_atom(InlineAtom::Text {
            text,
            utf16_start: start,
            utf16_len: u16_len,
            flags,
            hyperlink: hyperlink.map(str::to_owned),
        });
    }

    pub(super) fn push_literal_text(
        &mut self,
        text: &str,
        flags: RunFlags,
        hyperlink: Option<&str>,
    ) {
        let u16_len = text.encode_utf16().count() as u32;
        let start = self.utf16_cursor;
        self.utf16_cursor = start.saturating_add(u16_len);
        if !flags.vanish {
            self.push_atom(InlineAtom::Text {
                text: text.to_owned(),
                utf16_start: start,
                utf16_len: u16_len,
                flags,
                hyperlink: hyperlink.map(str::to_owned),
            });
        }
    }

    pub(super) fn handle_fld_char(&mut self, ce: &OoxmlElement) {
        match ce.wml_attr("fldCharType") {
            Some("begin") => {
                self.complex_field_stack.push(ComplexFieldState {
                    in_result: false,
                    instr: String::new(),
                    result_atoms: Vec::new(),
                });
            }
            Some("separate") => {
                if let Some(top) = self.complex_field_stack.last_mut() {
                    top.in_result = true;
                }
            }
            Some("end") => {
                let Some(done) = self.complex_field_stack.pop() else {
                    return;
                };
                if let Some(kind) = parse_dynamic_page_field(&done.instr) {
                    let start = done
                        .result_atoms
                        .first()
                        .map_or(self.utf16_cursor, |a| a.utf16_range().0);
                    let end = done
                        .result_atoms
                        .last()
                        .map_or(start, |a| a.utf16_range().1);
                    let fallback_text = collect_plain_text_from_atoms(&done.result_atoms);
                    self.push_atom(InlineAtom::PageField {
                        kind,
                        fallback_text,
                        utf16_start: start,
                        utf16_len: end.saturating_sub(start),
                        flags: self.base_run,
                        hyperlink: None,
                    });
                    return;
                }
                let link_override = self.extract_field_hyperlink(&done.instr);
                for mut atom in done.result_atoms {
                    if let Some(ref url) = link_override {
                        attach_hyperlink_to_atom(&mut atom, url);
                    }
                    self.push_atom(atom);
                }
            }
            _ => {}
        }
    }

    pub(super) fn handle_instr_text(&mut self, ce: &OoxmlElement) {
        let Some(top) = self.complex_field_stack.last_mut() else {
            return;
        };
        if top.in_result {
            return;
        }
        for child in &ce.children {
            if let Some(t) = child.as_text() {
                top.instr.push_str(&t.value);
            }
        }
    }

    pub(super) fn resolve_hyperlink_elem(&mut self, elem: &OoxmlElement) -> Option<String> {
        if let Some(rel_id) = elem.attr(&XmlNamespace::Rels, "id") {
            let rel = self
                .pkg
                .relationships()
                .find_by_id(Some(self.part_id), rel_id);
            if let Some(rel) = rel {
                if rel.target_mode == TargetMode::External {
                    if let Some(url) = sanitize_hyperlink_url(&rel.raw_target) {
                        return Some(url);
                    }
                    self.push_loss("dropped unsafe or unsupported hyperlink URL");
                    return None;
                }
                if let Some(anchor) = elem.wml_attr("anchor").filter(|a| !a.trim().is_empty()) {
                    return sanitize_anchor_fragment(anchor);
                }
                self.push_loss("internal non-anchor hyperlink target omitted in Markdown");
                return None;
            }
        }
        if let Some(anchor) = elem.wml_attr("anchor").filter(|a| !a.trim().is_empty()) {
            return sanitize_anchor_fragment(anchor);
        }
        None
    }

    pub(super) fn extract_field_hyperlink(&mut self, instr: &str) -> Option<String> {
        let trimmed = instr.trim();
        let rest = strip_ascii_prefix_ignore_case(trimmed, "HYPERLINK")?;
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let arg = parse_first_field_arg(rest)?;
        if let Some(url) = sanitize_hyperlink_url(&arg) {
            Some(url)
        } else {
            self.push_loss("dropped unsafe or unsupported HYPERLINK field URL");
            None
        }
    }
}
