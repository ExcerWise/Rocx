use super::{
    Arc, CharUnitIndents, LineSpacing, PARA_FLAG_ADJUST_RIGHT_IND, PARA_FLAG_AUTO_SPACE_DE,
    PARA_FLAG_AUTO_SPACE_DN, PARA_FLAG_BIDI, PARA_FLAG_CONTEXTUAL_SPACING, PARA_FLAG_EXPLICIT_JC,
    PARA_FLAG_EXPLICIT_TEXT_DIRECTION, PARA_FLAG_INDENT_FIRST_LINE_OVERRIDES_NUM,
    PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM, PARA_FLAG_INDENT_RIGHT_OVERRIDES_NUM,
    PARA_FLAG_KEEP_LINES, PARA_FLAG_KEEP_NEXT, PARA_FLAG_KINSOKU, PARA_FLAG_MIRROR_INDENTS,
    PARA_FLAG_OVERFLOW_PUNCT, PARA_FLAG_PAGE_BREAK_BEFORE, PARA_FLAG_REDACTED,
    PARA_FLAG_SNAP_TO_GRID, PARA_FLAG_SUPPRESS_AUTO_HYPHENS, PARA_FLAG_SUPPRESS_LINE_NUMBERS,
    PARA_FLAG_TOP_LINE_PUNCT, PARA_FLAG_WIDOW_CONTROL, PARA_FLAG_WORD_WRAP,
    PARA_TEXT_DIRECTION_MASK, PARA_TEXT_DIRECTION_SHIFT, ParagraphAlignment, ParagraphStyleExtra,
    ParagraphTextAlignment, ResolvedFramePr, ResolvedParagraphStyle, ResolvedRunStyle, clamp_pt,
    clamp_signed_pt,
};

impl Default for ResolvedParagraphStyle {
    fn default() -> Self {
        Self {
            style_id: None,
            alignment: ParagraphAlignment::Left,
            text_alignment: ParagraphTextAlignment::Auto,
            outline_level: None,
            indent_left_pt: 0.0,
            indent_right_pt: 0.0,
            indent_hanging_pt: 0.0,
            indent_first_line_pt: 0.0,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            line_spacing: LineSpacing::default(),
            shading_color: None,
            shading_pattern: None,
            flags: PARA_FLAG_WIDOW_CONTROL
                | PARA_FLAG_KINSOKU
                | PARA_FLAG_OVERFLOW_PUNCT
                | PARA_FLAG_WORD_WRAP
                | PARA_FLAG_AUTO_SPACE_DN
                | PARA_FLAG_AUTO_SPACE_DE
                | PARA_FLAG_SNAP_TO_GRID
                | PARA_FLAG_ADJUST_RIGHT_IND,
            borders: None,
            tab_stops: Arc::from([]),
            num_id: None,
            ilvl: None,
            default_run_style: ResolvedRunStyle::default(),
            extra: None,
            drop_cap: None,
        }
    }
}

impl ResolvedParagraphStyle {
    #[must_use]
    pub const fn keep_next(&self) -> bool {
        (self.flags & PARA_FLAG_KEEP_NEXT) != 0
    }

    #[must_use]
    pub const fn keep_lines(&self) -> bool {
        (self.flags & PARA_FLAG_KEEP_LINES) != 0
    }

    #[must_use]
    pub const fn widow_control(&self) -> bool {
        (self.flags & PARA_FLAG_WIDOW_CONTROL) != 0
    }

    #[must_use]
    pub const fn page_break_before(&self) -> bool {
        (self.flags & PARA_FLAG_PAGE_BREAK_BEFORE) != 0
    }

    #[must_use]
    pub const fn contextual_spacing(&self) -> bool {
        (self.flags & PARA_FLAG_CONTEXTUAL_SPACING) != 0
    }

    #[must_use]
    pub const fn bidi(&self) -> bool {
        (self.flags & PARA_FLAG_BIDI) != 0
    }

    #[must_use]
    pub const fn text_direction(&self) -> rocx_fonts::TextDirection {
        rocx_fonts::TextDirection::from_u8(
            ((self.flags & PARA_TEXT_DIRECTION_MASK) >> PARA_TEXT_DIRECTION_SHIFT) as u8,
        )
    }

    #[must_use]
    pub const fn has_explicit_text_direction(&self) -> bool {
        (self.flags & PARA_FLAG_EXPLICIT_TEXT_DIRECTION) != 0
    }

    #[must_use]
    pub const fn kinsoku(&self) -> bool {
        (self.flags & PARA_FLAG_KINSOKU) != 0
    }

    #[must_use]
    pub const fn overflow_punct(&self) -> bool {
        (self.flags & PARA_FLAG_OVERFLOW_PUNCT) != 0
    }

    #[must_use]
    pub const fn word_wrap(&self) -> bool {
        (self.flags & PARA_FLAG_WORD_WRAP) != 0
    }

    #[must_use]
    pub const fn auto_space_dn(&self) -> bool {
        (self.flags & PARA_FLAG_AUTO_SPACE_DN) != 0
    }

    #[must_use]
    pub const fn auto_space_de(&self) -> bool {
        (self.flags & PARA_FLAG_AUTO_SPACE_DE) != 0
    }

    #[must_use]
    pub const fn mirror_indents(&self) -> bool {
        (self.flags & PARA_FLAG_MIRROR_INDENTS) != 0
    }

    #[must_use]
    pub const fn has_explicit_jc(&self) -> bool {
        (self.flags & PARA_FLAG_EXPLICIT_JC) != 0
    }

    #[must_use]
    pub const fn snap_to_grid(&self) -> bool {
        (self.flags & PARA_FLAG_SNAP_TO_GRID) != 0
    }

    #[must_use]
    pub const fn indent_left_overrides_num(&self) -> bool {
        (self.flags & PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM) != 0
    }

    #[must_use]
    pub const fn indent_right_overrides_num(&self) -> bool {
        (self.flags & PARA_FLAG_INDENT_RIGHT_OVERRIDES_NUM) != 0
    }

    #[must_use]
    pub const fn indent_first_line_overrides_num(&self) -> bool {
        (self.flags & PARA_FLAG_INDENT_FIRST_LINE_OVERRIDES_NUM) != 0
    }

    #[must_use]
    pub const fn suppress_line_numbers(&self) -> bool {
        (self.flags & PARA_FLAG_SUPPRESS_LINE_NUMBERS) != 0
    }

    /// Returns `true` when `<w:suppressAutoHyphens/>` suppresses automatic hyphenation for this paragraph.
    #[must_use]
    pub const fn suppress_auto_hyphens(&self) -> bool {
        (self.flags & PARA_FLAG_SUPPRESS_AUTO_HYPHENS) != 0
    }

    /// Returns `true` when `<w:topLinePunct/>` compresses opening punctuation at line start.
    #[must_use]
    pub const fn top_line_punct(&self) -> bool {
        (self.flags & PARA_FLAG_TOP_LINE_PUNCT) != 0
    }

    /// Returns `true` when `<w:adjustRightInd/>` snaps right indent to the document character grid.
    #[must_use]
    pub const fn adjust_right_ind(&self) -> bool {
        (self.flags & PARA_FLAG_ADJUST_RIGHT_IND) != 0
    }

    /// Returns `true` when this paragraph's style marks it for automatic redaction.
    #[must_use]
    pub const fn redacted(&self) -> bool {
        (self.flags & PARA_FLAG_REDACTED) != 0
    }

    #[must_use]
    pub fn char_indents(&self) -> Option<CharUnitIndents> {
        self.extra.as_deref().and_then(|e| e.char_indents)
    }

    pub fn apply_char_unit_indents(&mut self, char_unit_pt: f64) {
        let Some(ci) = self.char_indents() else {
            return;
        };
        let unit = char_unit_pt.max(1.0);
        if let Some(lc) = ci.left_chars {
            self.indent_left_pt = clamp_signed_pt((f64::from(lc) / 100.0) * unit);
        }
        if let Some(rc) = ci.right_chars {
            self.indent_right_pt = clamp_signed_pt((f64::from(rc) / 100.0) * unit);
        }
        if let Some(hc) = ci.hanging_chars {
            self.indent_hanging_pt = clamp_pt((f64::from(hc) / 100.0) * unit);
        }
        if let Some(fc) = ci.first_line_chars {
            self.indent_first_line_pt = clamp_signed_pt((f64::from(fc) / 100.0) * unit);
        }
    }

    #[must_use]
    pub fn mark_run_style(&self) -> &ResolvedRunStyle {
        self.extra
            .as_deref()
            .and_then(|e| e.mark_run_style.as_ref())
            .unwrap_or(&self.default_run_style)
    }

    #[must_use]
    pub fn has_spec_vanish_mark(&self) -> bool {
        self.mark_run_style().is_spec_vanish()
    }

    #[must_use]
    pub fn frame_pr(&self) -> Option<&ResolvedFramePr> {
        self.extra.as_deref().and_then(|e| e.frame_pr.as_ref())
    }

    pub(super) fn set_frame_pr(&mut self, frame: Option<ResolvedFramePr>) {
        match (&mut self.extra, frame) {
            (Some(arc), f) => {
                let extra = Arc::make_mut(arc);
                extra.frame_pr = f;
                if extra.mark_run_style.is_none()
                    && extra.frame_pr.is_none()
                    && extra.char_indents.is_none()
                {
                    self.extra = None;
                }
            }
            (None, Some(f)) => {
                self.extra = Some(Arc::new(ParagraphStyleExtra {
                    mark_run_style: None,
                    frame_pr: Some(f),
                    char_indents: None,
                }));
            }
            (None, None) => {}
        }
    }
}
