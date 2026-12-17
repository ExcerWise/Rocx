use super::*;

// ============================================================================
// Paragraphs, Headings, Whitespace Collapsing, Inline Formatting & Revisions
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct RunFormat {
    pub(super) r_style_id: Option<String>,
    pub(super) text_props: OdtTextProps,
    pub(super) effective_hp: u32,
}

#[derive(Debug, Clone)]
pub(super) enum HyperlinkEmitTarget {
    External(String),
    Anchor(String),
    Stripped,
}

#[derive(Debug, Clone)]
pub(super) enum ParaItem {
    Text {
        text: String,
        is_explicit_ws: bool,
        fmt: RunFormat,
        rev_ins: Option<ChangedRegion>,
        rev_fmt: Option<ChangedRegion>,
    },
    Tab {
        fmt: RunFormat,
        rev_ins: Option<ChangedRegion>,
    },
    LineBreak {
        fmt: RunFormat,
        rev_ins: Option<ChangedRegion>,
    },
    Hyperlink {
        target: HyperlinkEmitTarget,
        items: Vec<ParaItem>,
    },
    RawInlineXml(String),
}

pub(super) struct ParaCollector {
    pub(super) items: Vec<ParaItem>,
    pub(super) last_raw_was_space: bool,
    pub(super) has_visual_content: bool,
}

impl ParaCollector {
    pub(super) fn new() -> Self {
        Self {
            items: Vec::new(),
            last_raw_was_space: false,
            has_visual_content: false,
        }
    }

    pub(super) fn push_raw_text(
        &mut self,
        raw: &str,
        fmt: &RunFormat,
        rev_ins: Option<&ChangedRegion>,
        rev_fmt: Option<&ChangedRegion>,
    ) {
        let mut collapsed = String::with_capacity(raw.len());
        let mut in_space = self.last_raw_was_space || !self.has_visual_content;
        for ch in raw.chars() {
            if matches!(ch, ' ' | '\t' | '\n' | '\r') {
                if !in_space {
                    collapsed.push(' ');
                    in_space = true;
                }
            } else {
                collapsed.push(ch);
                in_space = false;
                self.has_visual_content = true;
            }
        }
        self.last_raw_was_space = in_space;
        if collapsed.is_empty() {
            return;
        }
        self.items.push(ParaItem::Text {
            text: collapsed,
            is_explicit_ws: false,
            fmt: fmt.clone(),
            rev_ins: rev_ins.cloned(),
            rev_fmt: rev_fmt.cloned(),
        });
    }

    pub(super) fn push_explicit_spaces(
        &mut self,
        count: usize,
        fmt: &RunFormat,
        rev_ins: Option<&ChangedRegion>,
        rev_fmt: Option<&ChangedRegion>,
    ) {
        if count == 0 {
            return;
        }
        self.has_visual_content = true;
        self.last_raw_was_space = false;
        self.items.push(ParaItem::Text {
            text: " ".repeat(count),
            is_explicit_ws: true,
            fmt: fmt.clone(),
            rev_ins: rev_ins.cloned(),
            rev_fmt: rev_fmt.cloned(),
        });
    }

    pub(super) fn push_non_text_visual(&mut self, item: ParaItem) {
        self.has_visual_content = true;
        self.last_raw_was_space = false;
        self.items.push(item);
    }

    pub(super) fn trim_trailing_raw_whitespace(&mut self) {
        trim_items_trailing_raw_whitespace(&mut self.items);
    }
}
