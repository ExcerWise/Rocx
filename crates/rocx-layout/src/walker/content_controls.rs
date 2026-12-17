use super::{
    Arc, ContentControlLock, LegacyFormField, LegacyFormKind, MAX_INLINE_DEPTH, MarkupViewMode,
    MceContext, MceScope, NodeKind, OoxmlElement, OoxmlNode, RevisionKind, SdtControlBox, SdtKind,
    SdtMetadata, block_revision_kind, collect_plain_text_shallow, compute_sdt_validation_error,
    is_skipped_non_revision_inline, simple_sdt_control_kind,
};

pub(super) struct SdtTextScan<'a> {
    pub(super) mce: &'a MceContext,
    pub(super) mode: MarkupViewMode,
    pub(super) found_para: bool,
    pub(super) out: String,
}

impl SdtTextScan<'_> {
    pub(super) fn walk_block(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        allow_del_text: bool,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
            return;
        }
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            self.found_para = true;
            let txt = collect_plain_text_shallow(elem, self.mode, allow_del_text, self.mce, scope);
            if !self.out.is_empty() {
                self.out.push('\n');
            }
            self.out.push_str(&txt);
            return;
        }
        let next_del = if let Some(rev_kind) = block_revision_kind(elem) {
            let is_ins_like = matches!(rev_kind, RevisionKind::Insertion | RevisionKind::MoveTo);
            let (walk, del) = match self.mode {
                MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => (is_ins_like, false),
                MarkupViewMode::Original => (!is_ins_like, true),
                MarkupViewMode::AllMarkup => (true, allow_del_text || !is_ins_like),
            };
            if !walk {
                return;
            }
            del
        } else {
            allow_del_text
        };
        let logical = self
            .mce
            .logical_children(&elem.children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            if let Some(ce) = item.node.as_element() {
                let next_scope = item.scope.push_element(ce);
                self.walk_block(ce, depth + 1, next_del, next_scope.as_ref());
            }
        }
    }
}

pub(super) struct PlainTextScan<'a> {
    pub(super) mce: &'a MceContext,
    pub(super) mode: MarkupViewMode,
    pub(super) out: String,
}

impl PlainTextScan<'_> {
    pub(super) fn walk(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        allow_del_text: bool,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
            return;
        }
        if let Some(rev_kind) = block_revision_kind(elem) {
            let is_ins_like = matches!(rev_kind, RevisionKind::Insertion | RevisionKind::MoveTo);
            let (walk, next_del) = match self.mode {
                MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => (is_ins_like, false),
                MarkupViewMode::Original => (!is_ins_like, true),
                MarkupViewMode::AllMarkup => (true, allow_del_text || !is_ins_like),
            };
            if walk {
                self.walk_children(&elem.children, depth + 1, next_del, scope);
            }
            return;
        }
        if is_skipped_non_revision_inline(elem) {
            return;
        }
        if elem.kind == NodeKind::Text
            || elem.is_wml("t")
            || (allow_del_text
                && (elem.kind == NodeKind::DeletedText
                    || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))))
        {
            let logical = self
                .mce
                .logical_children(&elem.children, scope, depth, MAX_INLINE_DEPTH);
            for item in logical.iter(scope) {
                if let Some(t) = item.node.as_text() {
                    self.out.push_str(&t.value);
                }
            }
            return;
        }
        self.walk_children(&elem.children, depth + 1, allow_del_text, scope);
    }

    pub(super) fn walk_children(
        &mut self,
        children: &[OoxmlNode],
        depth: usize,
        allow_del_text: bool,
        scope: &MceScope,
    ) {
        let logical = self
            .mce
            .logical_children(children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            if let Some(ce) = item.node.as_element() {
                let next_scope = item.scope.push_element(ce);
                self.walk(ce, depth, allow_del_text, next_scope.as_ref());
            }
        }
    }
}

impl SdtMetadata {
    /// Converts this SDT metadata into a [`SdtControlBox`] summarizing display text, check state,
    /// form options, and live validation errors.
    #[must_use]
    pub fn to_control_box(&self, fallback_text: &str, has_picture: bool) -> SdtControlBox {
        let eff_text = if self.showing_placeholder {
            ""
        } else {
            fallback_text
        };
        let (control_kind, display_value, checked, items, date_format, eff_val) = match &self.kind {
            SdtKind::PlainText
            | SdtKind::RichText
            | SdtKind::Group
            | SdtKind::Equation
            | SdtKind::Citation
            | SdtKind::Bibliography
            | SdtKind::DocPartObj
            | SdtKind::DocPartList
            | SdtKind::RepeatingSection
            | SdtKind::RepeatingSectionItem => (
                simple_sdt_control_kind(&self.kind),
                fallback_text.to_owned(),
                None,
                Arc::from([]),
                None,
                eff_text,
            ),
            SdtKind::Checkbox { checked, glyph } => (
                "checkbox",
                glyph.to_string(),
                Some(*checked),
                Arc::from([]),
                None,
                if *checked { "true" } else { "" },
            ),
            SdtKind::Date { full_date, format } => {
                let txt = if fallback_text.is_empty() {
                    full_date.clone().unwrap_or_default()
                } else {
                    fallback_text.to_owned()
                };
                let eff = if self.showing_placeholder {
                    ""
                } else if !fallback_text.is_empty() {
                    fallback_text
                } else {
                    full_date.as_deref().unwrap_or("")
                };
                ("date", txt, None, Arc::from([]), format.clone(), eff)
            }
            SdtKind::Dropdown {
                combo_box,
                display_text,
                items,
            } => {
                let name = if *combo_box {
                    "comboBox"
                } else {
                    "dropDownList"
                };
                let txt = display_text
                    .clone()
                    .unwrap_or_else(|| fallback_text.to_owned());
                let eff = if self.showing_placeholder {
                    ""
                } else if !fallback_text.is_empty() {
                    fallback_text
                } else {
                    display_text.as_deref().unwrap_or("")
                };
                (name, txt, None, Arc::from(items.as_slice()), None, eff)
            }
            SdtKind::Picture => (
                "picture",
                fallback_text.to_owned(),
                None,
                Arc::from([]),
                None,
                if has_picture { "image" } else { "" },
            ),
        };
        let validation_error = compute_sdt_validation_error(self, eff_val);
        SdtControlBox {
            node_id: self.node_id,
            control_kind: Arc::from(control_kind),
            alias: self.alias.clone(),
            tag: self.tag.clone(),
            display_value: Arc::from(display_value),
            checked,
            utf16_range: None,
            rect: kurbo::Rect::ZERO,
            lock: self.form_props.lock,
            is_placeholder: self.showing_placeholder,
            items,
            date_format,
            tab_index: self.form_props.tab_index,
            validation_error,
        }
    }
}

impl LegacyFormField {
    /// Converts legacy `<w:ffData>` metadata into an [`SdtControlBox`].
    #[must_use]
    pub fn to_control_box(&self) -> SdtControlBox {
        let (kind_str, display_value, checked) = match &self.kind {
            LegacyFormKind::CheckBox { checked } => (
                "legacyCheckBox",
                if *checked { "\u{2611}" } else { "\u{2610}" }.to_owned(),
                Some(*checked),
            ),
            LegacyFormKind::DropDown { selected } => {
                ("legacyDropDown", selected.clone().unwrap_or_default(), None)
            }
            LegacyFormKind::TextInput { default_text } => {
                ("legacyTextInput", default_text.clone(), None)
            }
        };
        SdtControlBox {
            node_id: self.fld_char_id,
            control_kind: Arc::from(kind_str),
            alias: self.name.clone(),
            tag: None,
            display_value: Arc::from(display_value),
            checked,
            utf16_range: None,
            rect: kurbo::Rect::ZERO,
            lock: ContentControlLock::Unlocked,
            is_placeholder: false,
            items: Arc::from([]),
            date_format: None,
            tab_index: None,
            validation_error: None,
        }
    }
}
