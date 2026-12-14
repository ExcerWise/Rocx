#![forbid(unsafe_code)]

//! Bidirectional UTF-16 offset mapping between active `(MarkupViewMode, MarkupFilter)`
//! paragraph projections and canonical Final (`NoMarkup`) store coordinates.

use rocx_contracts::{MarkupFilter, MarkupViewMode, NodeId};
use rocx_store::{
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPart, PartIndex, XmlNamespace,
    ops::find_element_in_part, project_paragraph_for_markup_mode,
};

const MAX_INLINE_DEPTH: usize = 32;
const MAX_BLOCK_DEPTH: usize = 256;

/// Ancestor block revision visibility and `<w:delText>` allowance for a paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BlockDelContext {
    pub(crate) visible: bool,
    pub(crate) allow_del_text: bool,
}

impl Default for BlockDelContext {
    fn default() -> Self {
        Self {
            visible: true,
            allow_del_text: false,
        }
    }
}

fn path_to_node(index: &PartIndex, root_id: NodeId, target: NodeId) -> Option<Vec<usize>> {
    let mut rev_path = Vec::new();
    let mut cur = target;
    let max_steps = MAX_BLOCK_DEPTH + MAX_INLINE_DEPTH + 1;
    while cur != root_id {
        if rev_path.len() >= max_steps {
            return None;
        }
        let loc = index.location(cur)?;
        let parent = loc.parent?;
        rev_path.push(loc.child_index);
        cur = parent;
    }
    rev_path.reverse();
    Some(rev_path)
}

fn is_block_context_boundary(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Paragraph | NodeKind::ParagraphProperties | NodeKind::RunProperties
    )
}

/// Resolves `id` inside `part` in O(depth) using `index`, falling back to full scan if absent.
#[must_use]
pub(crate) fn find_element_with_index<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    id: NodeId,
) -> Option<&'a OoxmlElement> {
    if let Some(path) = path_to_node(index, part.root.id, id) {
        let mut cur = &*part.root;
        let mut valid = true;
        for child_idx in path {
            let Some(next) = cur.children.get(child_idx).and_then(OoxmlNode::as_element) else {
                valid = false;
                break;
            };
            cur = next;
        }
        if valid && cur.id == id {
            return Some(cur);
        }
    }
    find_element_in_part(part, id)
}

/// Resolves `id` using `index` when available, otherwise falls back to `find_element_in_part`.
#[must_use]
pub(crate) fn find_element_opt_index<'a>(
    part: &'a OoxmlPart,
    index: Option<&PartIndex>,
    id: NodeId,
) -> Option<&'a OoxmlElement> {
    match index {
        Some(idx) => find_element_with_index(part, idx, id),
        None => find_element_in_part(part, id),
    }
}

/// Resolves enclosing block-revision visibility and `<w:delText>` allowance for `paragraph_id`.
#[must_use]
pub(crate) fn block_del_context_in_part(
    part: &OoxmlPart,
    paragraph_id: NodeId,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> BlockDelContext {
    find_block_del_context_in_elem(
        &part.root,
        paragraph_id,
        0,
        BlockDelContext::default(),
        mode,
        filter,
    )
    .unwrap_or_default()
}

/// Resolves enclosing block-revision visibility for `paragraph_id` in O(depth) using `index`.
#[must_use]
pub(crate) fn block_del_context_indexed(
    part: &OoxmlPart,
    index: &PartIndex,
    paragraph_id: NodeId,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> BlockDelContext {
    let Some(path) = path_to_node(index, part.root.id, paragraph_id) else {
        return block_del_context_in_part(part, paragraph_id, mode, filter);
    };
    if path.len() > MAX_BLOCK_DEPTH {
        return BlockDelContext::default();
    }
    let mut cur = &*part.root;
    let mut ctx = BlockDelContext::default();
    for child_idx in path {
        if is_block_context_boundary(cur) {
            return BlockDelContext::default();
        }
        ctx = step_block_del_context(cur, ctx, mode, filter);
        let Some(next) = cur.children.get(child_idx).and_then(OoxmlNode::as_element) else {
            return block_del_context_in_part(part, paragraph_id, mode, filter);
        };
        cur = next;
    }
    if cur.id == paragraph_id {
        ctx
    } else {
        block_del_context_in_part(part, paragraph_id, mode, filter)
    }
}

/// Resolves enclosing block-revision context using `index` when available.
#[must_use]
pub(crate) fn block_del_context_opt_index(
    part: &OoxmlPart,
    index: Option<&PartIndex>,
    paragraph_id: NodeId,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> BlockDelContext {
    match index {
        Some(idx) => block_del_context_indexed(part, idx, paragraph_id, mode, filter),
        None => block_del_context_in_part(part, paragraph_id, mode, filter),
    }
}

fn find_block_del_context_in_elem(
    elem: &OoxmlElement,
    target: NodeId,
    depth: usize,
    cur: BlockDelContext,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> Option<BlockDelContext> {
    if depth > MAX_BLOCK_DEPTH {
        return None;
    }
    if elem.id == target {
        return Some(cur);
    }
    if is_block_context_boundary(elem) {
        return None;
    }
    let next = step_block_del_context(elem, cur, mode, filter);
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) =
                find_block_del_context_in_elem(ce, target, depth + 1, next, mode, filter)
        {
            return Some(found);
        }
    }
    None
}

pub(crate) fn step_block_del_context(
    elem: &OoxmlElement,
    cur: BlockDelContext,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> BlockDelContext {
    if elem_is_ins(elem) || elem_is_move_to(elem) {
        return apply_ins_block_ctx(cur, mode);
    }
    if elem_is_del(elem) || elem_is_move_from(elem) {
        let author = elem.wml_attr("author").unwrap_or("");
        return apply_del_block_ctx(cur, author, mode, filter);
    }
    if elem.kind == NodeKind::TableRow || elem.is_wml("tr") {
        let mut next = cur;
        if let Some(del_marker) = row_trpr_marker(elem, "del") {
            let author = del_marker.wml_attr("author").unwrap_or("");
            next = apply_del_block_ctx(next, author, mode, filter);
        }
        if row_trpr_marker(elem, "ins").is_some() {
            next = apply_ins_block_ctx(next, mode);
        }
        return next;
    }
    cur
}

fn row_trpr_marker<'a>(tr: &'a OoxmlElement, marker_local: &str) -> Option<&'a OoxmlElement> {
    tr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("trPr"))
        .and_then(|tr_pr| {
            tr_pr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml(marker_local))
        })
        .map(std::sync::Arc::as_ref)
}

fn apply_ins_block_ctx(cur: BlockDelContext, mode: MarkupViewMode) -> BlockDelContext {
    match mode {
        MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => BlockDelContext {
            visible: cur.visible,
            allow_del_text: false,
        },
        MarkupViewMode::Original => BlockDelContext {
            visible: false,
            allow_del_text: false,
        },
        MarkupViewMode::AllMarkup => cur,
    }
}

fn apply_del_block_ctx(
    cur: BlockDelContext,
    author: &str,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> BlockDelContext {
    match mode {
        MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => BlockDelContext {
            visible: false,
            allow_del_text: false,
        },
        MarkupViewMode::Original => BlockDelContext {
            visible: cur.visible,
            allow_del_text: true,
        },
        MarkupViewMode::AllMarkup => {
            let vis =
                cur.visible && filter.show_insertions_deletions && filter.is_author_visible(author);
            BlockDelContext {
                visible: vis,
                allow_del_text: vis,
            }
        }
    }
}

/// Projects `paragraph` plain text in `part` aligned 1:1 with `rocx-layout` block revision rules.
#[must_use]
pub(crate) fn project_paragraph_text_in_part(
    part: &OoxmlPart,
    paragraph: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> String {
    let ctx = block_del_context_in_part(part, paragraph.id, mode, filter);
    project_paragraph_text_in_context(paragraph, mode, filter, ctx)
}

/// Projects `paragraph` plain text in O(depth) using `index`.
#[must_use]
pub(crate) fn project_paragraph_text_indexed(
    part: &OoxmlPart,
    index: &PartIndex,
    paragraph: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> String {
    let ctx = block_del_context_indexed(part, index, paragraph.id, mode, filter);
    project_paragraph_text_in_context(paragraph, mode, filter, ctx)
}

/// Projects `paragraph` plain text using `index` when available.
#[must_use]
pub(crate) fn project_paragraph_text_opt_index(
    part: &OoxmlPart,
    index: Option<&PartIndex>,
    paragraph: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> String {
    let ctx = block_del_context_opt_index(part, index, paragraph.id, mode, filter);
    project_paragraph_text_in_context(paragraph, mode, filter, ctx)
}

/// Projects `paragraph` plain text under explicit `block_ctx` (`visible` & `allow_del_text`).
#[must_use]
pub(crate) fn project_paragraph_text_in_context(
    paragraph: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    block_ctx: BlockDelContext,
) -> String {
    if !block_ctx.visible {
        return String::new();
    }
    if !block_ctx.allow_del_text {
        return project_paragraph_for_markup_mode(paragraph, mode, filter).text;
    }
    let mut out = String::new();
    let mut builder = MapBuilder {
        mode,
        filter,
        segments: Vec::new(),
        collect_segments: false,
        proj_cursor: 0,
        final_cursor: 0,
        out_text: Some(&mut out),
    };
    for child in &paragraph.children {
        if let Some(elem) = child.as_element() {
            builder.walk_elem(elem, 0, false, true, true);
        }
    }
    out
}

/// Returns `true` when `mode` projects Final (`NoMarkup`) UTF-16 offsets 1:1 for visible blocks.
#[must_use]
pub(crate) const fn is_identity_projection_mode(mode: MarkupViewMode) -> bool {
    matches!(
        mode,
        MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup
    )
}

/// Computes Final (`NoMarkup`) UTF-16 code-unit length for `paragraph` with zero heap allocations.
#[must_use]
pub(crate) fn paragraph_final_utf16_len(paragraph: &OoxmlElement) -> usize {
    let filter = MarkupFilter::default();
    let mut builder = MapBuilder {
        mode: MarkupViewMode::NoMarkup,
        filter: &filter,
        segments: Vec::new(),
        collect_segments: false,
        proj_cursor: 0,
        final_cursor: 0,
        out_text: None,
    };
    for child in &paragraph.children {
        if let Some(elem) = child.as_element() {
            builder.walk_elem(elem, 0, true, true, false);
        }
    }
    builder.final_cursor
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OffsetSeg {
    proj_start: usize,
    proj_end: usize,
    final_start: usize,
    final_end: usize,
}

impl OffsetSeg {
    const fn proj_len(self) -> usize {
        self.proj_end - self.proj_start
    }

    const fn final_len(self) -> usize {
        self.final_end - self.final_start
    }
}

/// Piece-wise linear UTF-16 correspondence between projected display text and Final text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParagraphOffsetMap {
    segments: Vec<OffsetSeg>,
    total_proj: usize,
    total_final: usize,
}

impl ParagraphOffsetMap {
    /// Builds an offset map aligned 1:1 with `project_paragraph_for_markup_mode` and `elem_utf16_len`.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn build(
        paragraph: &OoxmlElement,
        mode: MarkupViewMode,
        filter: &MarkupFilter,
    ) -> Self {
        Self::build_with_del_context(paragraph, mode, filter, BlockDelContext::default())
    }

    /// Builds an offset map honoring any enclosing `<w:del>` / `<w:moveFrom>` block in `part`.
    #[must_use]
    pub(crate) fn build_in_part(
        part: &OoxmlPart,
        paragraph: &OoxmlElement,
        mode: MarkupViewMode,
        filter: &MarkupFilter,
    ) -> Self {
        let ctx = block_del_context_in_part(part, paragraph.id, mode, filter);
        Self::build_with_del_context(paragraph, mode, filter, ctx)
    }

    /// Builds an offset map in O(depth) using `index`.
    #[must_use]
    pub(crate) fn build_indexed(
        part: &OoxmlPart,
        index: &PartIndex,
        paragraph: &OoxmlElement,
        mode: MarkupViewMode,
        filter: &MarkupFilter,
    ) -> Self {
        let ctx = block_del_context_indexed(part, index, paragraph.id, mode, filter);
        Self::build_with_del_context(paragraph, mode, filter, ctx)
    }

    /// Builds an offset map using `index` when available.
    #[must_use]
    pub(crate) fn build_opt_indexed(
        part: &OoxmlPart,
        index: Option<&PartIndex>,
        paragraph: &OoxmlElement,
        mode: MarkupViewMode,
        filter: &MarkupFilter,
    ) -> Self {
        let ctx = block_del_context_opt_index(part, index, paragraph.id, mode, filter);
        Self::build_with_del_context(paragraph, mode, filter, ctx)
    }

    /// Builds an offset map using explicit `block_ctx` (`visible` and `allow_del_text`).
    #[must_use]
    pub(crate) fn build_with_del_context(
        paragraph: &OoxmlElement,
        mode: MarkupViewMode,
        filter: &MarkupFilter,
        block_ctx: BlockDelContext,
    ) -> Self {
        if !block_ctx.visible {
            return Self {
                segments: Vec::new(),
                total_proj: 0,
                total_final: 0,
            };
        }
        let mut builder = MapBuilder {
            mode,
            filter,
            segments: Vec::new(),
            collect_segments: true,
            proj_cursor: 0,
            final_cursor: 0,
            out_text: None,
        };
        let in_final = !block_ctx.allow_del_text;
        for child in &paragraph.children {
            if let Some(elem) = child.as_element() {
                builder.walk_elem(elem, 0, in_final, true, block_ctx.allow_del_text);
            }
        }
        Self {
            segments: builder.segments,
            total_proj: builder.proj_cursor,
            total_final: builder.final_cursor,
        }
    }

    /// Returns total UTF-16 code-unit length in the active markup projection.
    #[must_use]
    pub(crate) const fn total_proj(&self) -> usize {
        self.total_proj
    }

    /// Returns total UTF-16 code-unit length in the canonical Final (`NoMarkup`) view.
    #[must_use]
    pub(crate) const fn total_final(&self) -> usize {
        self.total_final
    }

    /// Maps a projected caret position to its Final UTF-16 insertion offset.
    #[must_use]
    pub(crate) fn proj_to_final_insert(&self, proj_off: usize) -> usize {
        let p = proj_off.min(self.total_proj);
        for seg in &self.segments {
            if p <= seg.proj_start {
                return seg.final_start;
            }
            if p <= seg.proj_end {
                return if seg.final_len() == 0 {
                    seg.final_start
                } else {
                    seg.final_start + (p - seg.proj_start)
                };
            }
        }
        self.total_final
    }

    /// Maps a projected caret position to the Final UTF-16 position immediately after
    /// the preceding live character(s) (used for backward delete / backspace).
    #[must_use]
    pub(crate) fn proj_to_final_before(&self, proj_off: usize) -> usize {
        self.proj_to_final_insert(proj_off)
    }

    /// Maps a projected caret position to the Final UTF-16 position immediately before
    /// the next live character(s) (used for forward delete).
    #[must_use]
    pub(crate) fn proj_to_final_after(&self, proj_off: usize) -> usize {
        let p = proj_off.min(self.total_proj);
        for seg in &self.segments {
            if seg.final_len() == 0 || seg.proj_len() == 0 {
                continue;
            }
            if p <= seg.proj_start {
                return seg.final_start;
            }
            if p < seg.proj_end {
                return seg.final_start + (p - seg.proj_start);
            }
        }
        self.total_final
    }

    /// Maps a projected half-open span `[proj_start, proj_end)` onto contiguous Final ranges.
    ///
    /// Empty or deletion-only spans return an empty `Vec` so live text is never altered.
    #[must_use]
    pub(crate) fn proj_to_final_ranges(
        &self,
        proj_start: usize,
        proj_end: usize,
    ) -> Vec<(usize, usize)> {
        let s = proj_start.min(self.total_proj);
        let e = proj_end.min(self.total_proj);
        if s >= e {
            return Vec::new();
        }
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for seg in &self.segments {
            if seg.final_len() == 0 || seg.proj_len() == 0 {
                continue;
            }
            let ov_s = seg.proj_start.max(s);
            let ov_e = seg.proj_end.min(e);
            if ov_s >= ov_e {
                continue;
            }
            let fs = seg.final_start + (ov_s - seg.proj_start);
            let fe = seg.final_start + (ov_e - seg.proj_start);
            if let Some(last) = ranges.last_mut()
                && last.1 == fs
            {
                last.1 = fe;
            } else {
                ranges.push((fs, fe));
            }
        }
        ranges
    }

    /// Maps contiguous Final half-open spans into projected `(mode, filter)` UTF-16 spans.
    ///
    /// Returns an empty `Vec` when none of the Final characters are visible in the target view.
    #[must_use]
    pub(crate) fn final_to_proj_ranges(
        &self,
        final_ranges: &[(usize, usize)],
    ) -> Vec<(usize, usize)> {
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for &(fs, fe) in final_ranges {
            let s = fs.min(self.total_final);
            let e = fe.min(self.total_final);
            if s >= e {
                continue;
            }
            for seg in &self.segments {
                if seg.final_len() == 0 || seg.proj_len() == 0 {
                    continue;
                }
                let ov_s = seg.final_start.max(s);
                let ov_e = seg.final_end.min(e);
                if ov_s >= ov_e {
                    continue;
                }
                let ps = seg.proj_start + (ov_s - seg.final_start);
                let pe = seg.proj_start + (ov_e - seg.final_start);
                if let Some(last) = ranges.last_mut()
                    && last.1 == ps
                {
                    last.1 = pe;
                } else {
                    ranges.push((ps, pe));
                }
            }
        }
        ranges
    }

    /// Maps a Final UTF-16 offset back into active `(mode, filter)` projected UTF-16 coordinates.
    #[must_use]
    pub(crate) fn final_to_proj(&self, final_off: usize) -> usize {
        let f = final_off.min(self.total_final);
        for seg in &self.segments {
            if f <= seg.final_start {
                return seg.proj_start;
            }
            if f <= seg.final_end {
                return if seg.proj_len() == 0 {
                    seg.proj_start
                } else {
                    seg.proj_start + (f - seg.final_start)
                };
            }
        }
        self.total_proj
    }
}

struct MapBuilder<'a> {
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    segments: Vec<OffsetSeg>,
    collect_segments: bool,
    proj_cursor: usize,
    final_cursor: usize,
    out_text: Option<&'a mut String>,
}

impl<'a> MapBuilder<'a> {
    fn emit_leaf_text(&mut self, elem: &OoxmlElement, in_final: bool, in_proj: bool) {
        let mut units = 0usize;
        for child in &elem.children {
            if let Some(t) = child.as_text() {
                if in_proj && let Some(out) = self.out_text.as_deref_mut() {
                    out.push_str(&t.value);
                }
                units += t.value.encode_utf16().count();
            }
        }
        self.push_leaf(units, in_final, in_proj);
    }

    fn emit_leaf_char(&mut self, ch: char, in_final: bool, in_proj: bool) {
        if in_proj && let Some(out) = self.out_text.as_deref_mut() {
            out.push(ch);
        }
        self.push_leaf(ch.len_utf16(), in_final, in_proj);
    }
    fn push_leaf(&mut self, units: usize, in_final: bool, in_proj: bool) {
        if units == 0 || (!in_final && !in_proj) {
            return;
        }
        let proj_len = if in_proj { units } else { 0 };
        let final_len = if in_final { units } else { 0 };
        let proj_start = self.proj_cursor;
        let final_start = self.final_cursor;
        self.proj_cursor += proj_len;
        self.final_cursor += final_len;
        if !self.collect_segments {
            return;
        }
        if let Some(prev) = self.segments.last_mut()
            && ((prev.proj_len() == prev.final_len() && proj_len == final_len)
                || (prev.final_len() == 0 && final_len == 0)
                || (prev.proj_len() == 0 && proj_len == 0))
        {
            prev.proj_end = self.proj_cursor;
            prev.final_end = self.final_cursor;
            return;
        }
        self.segments.push(OffsetSeg {
            proj_start,
            proj_end: self.proj_cursor,
            final_start,
            final_end: self.final_cursor,
        });
    }

    fn walk_children(
        &mut self,
        children: &[OoxmlNode],
        depth: usize,
        in_final: bool,
        in_proj: bool,
        allow_del_proj: bool,
    ) {
        for child in children {
            if let Some(elem) = child.as_element() {
                self.walk_elem(elem, depth + 1, in_final, in_proj, allow_del_proj);
            }
        }
    }

    fn walk_revision(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        in_final: bool,
        in_proj: bool,
        allow_del_proj: bool,
    ) {
        let is_ins_like = elem_is_ins(elem) || elem_is_move_to(elem);
        let author = elem.wml_attr("author").unwrap_or("");
        let next_final = in_final && is_ins_like;
        let (next_proj, next_allow_del) = match self.mode {
            MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => {
                (in_proj && is_ins_like, false)
            }
            MarkupViewMode::Original => (in_proj && !is_ins_like, !is_ins_like),
            MarkupViewMode::AllMarkup => {
                if is_ins_like {
                    (in_proj, allow_del_proj)
                } else {
                    let visible = self.filter.show_insertions_deletions
                        && self.filter.is_author_visible(author);
                    (in_proj && visible, true)
                }
            }
        };
        if next_final || next_proj {
            self.walk_children(&elem.children, depth, next_final, next_proj, next_allow_del);
        }
    }

    fn walk_elem(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        in_final: bool,
        in_proj: bool,
        allow_del_proj: bool,
    ) {
        if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
            return;
        }
        if elem_is_ins(elem)
            || elem_is_move_to(elem)
            || elem_is_del(elem)
            || elem_is_move_from(elem)
        {
            self.walk_revision(elem, depth, in_final, in_proj, allow_del_proj);
            return;
        }
        if should_suppress_elem(elem) {
            return;
        }
        if elem.kind == NodeKind::DeletedText
            || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))
        {
            if allow_del_proj {
                self.emit_leaf_text(elem, false, in_proj);
            }
            return;
        }
        if elem.kind == NodeKind::Text || (elem.kind == NodeKind::Generic && elem.is_wml("t")) {
            self.emit_leaf_text(elem, in_final, in_proj);
            return;
        }
        if let Some(ch) = leaf_char_atom(elem) {
            self.emit_leaf_char(ch, in_final, in_proj);
            return;
        }
        if elem.kind == NodeKind::ContentControl {
            if let Some(content) =
                elem.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| {
                        c.kind == NodeKind::ContentControlContent
                            || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
                    })
            {
                self.walk_children(&content.children, depth, in_final, in_proj, allow_del_proj);
            }
            return;
        }
        if is_container_elem(elem) {
            self.walk_children(&elem.children, depth, in_final, in_proj, allow_del_proj);
        }
    }
}

pub(crate) fn elem_is_ins(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RevisionInsert || (elem.kind == NodeKind::Generic && elem.is_wml("ins"))
}

pub(crate) fn elem_is_move_to(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RevisionMoveTo
        || (elem.kind == NodeKind::Generic && elem.is_wml("moveTo"))
}

pub(crate) fn elem_is_del(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RevisionDelete || (elem.kind == NodeKind::Generic && elem.is_wml("del"))
}

pub(crate) fn elem_is_move_from(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RevisionMoveFrom
        || (elem.kind == NodeKind::Generic && elem.is_wml("moveFrom"))
}

pub(crate) fn should_suppress_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::InstrText
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
            | NodeKind::MoveFromRangeStart
            | NodeKind::MoveFromRangeEnd
            | NodeKind::MoveToRangeStart
            | NodeKind::MoveToRangeEnd
            | NodeKind::CommentRangeStart
            | NodeKind::CommentRangeEnd
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "delInstrText" | "instrText" | "fldChar"
        ))
}

pub(crate) fn leaf_char_atom(elem: &OoxmlElement) -> Option<char> {
    if elem.kind == NodeKind::Generic {
        if elem.namespace == XmlNamespace::Wml {
            return match elem.local_name.as_ref() {
                "noBreakHyphen" => Some('\u{2011}'),
                "softHyphen" => Some('\u{00AD}'),
                "sym" => Some('('),
                "object" | "ruby" => Some('\u{FFFC}'),
                _ => None,
            };
        }
        return None;
    }
    match elem.kind {
        NodeKind::Tab => Some('\t'),
        NodeKind::HardBreak => {
            if elem.local_name.as_ref() != "cr" && elem.wml_attr("type") == Some("page") {
                Some('\u{000C}')
            } else {
                Some('\n')
            }
        }
        NodeKind::Drawing | NodeKind::EmbeddedObject | NodeKind::NoteReference | NodeKind::Ruby => {
            Some('\u{FFFC}')
        }
        _ => None,
    }
}

pub(crate) fn is_container_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Run | NodeKind::Hyperlink | NodeKind::FldSimple
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "r" | "smartTag" | "dir" | "bdo" | "customXml"
        ))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, WML_NS, project_final_paragraph_text,
        project_paragraph_for_markup_mode, write_zip_deterministic,
    };

    use super::ParagraphOffsetMap;

    #[test]
    fn offset_map_matches_store_projection_and_maps_ranges_cleanly() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">A🦀 </w:t></w:r><w:del w:id="1" w:author="Bob"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:ins w:id="2" w:author="Alice"><w:r><w:t xml:space="preserve">new</w:t></w:r></w:ins><w:r><w:t xml:space="preserve"> Z</w:t></w:r></w:p></w:body></w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let body = pkg.main_part().root.children[0].as_element().unwrap();
        let para = body.children[0].as_element().unwrap();
        let final_len = project_final_paragraph_text(para).encode_utf16().count();

        let mut hidden_bob = MarkupFilter::default();
        hidden_bob.hidden_authors.insert("Bob".to_owned());

        for mode in [
            MarkupViewMode::NoMarkup,
            MarkupViewMode::SimpleMarkup,
            MarkupViewMode::AllMarkup,
            MarkupViewMode::Original,
        ] {
            for filter in [&MarkupFilter::default(), &hidden_bob] {
                let expected = project_paragraph_for_markup_mode(para, mode, filter);
                let map = ParagraphOffsetMap::build(para, mode, filter);
                assert_eq!(map.total_proj(), expected.text.encode_utf16().count());
                assert_eq!(map.total_final(), final_len);
            }
        }

        // AllMarkup: "A🦀 "(4) + "old "(4, del) + "new"(3, ins) + " Z"(2)
        let all_map =
            ParagraphOffsetMap::build(para, MarkupViewMode::AllMarkup, &MarkupFilter::default());
        // Selection strictly inside <w:del> produces empty Final range.
        assert!(all_map.proj_to_final_ranges(4, 8).is_empty());
        // Selection across <w:del> maps to contiguous Final span across live text.
        assert_eq!(all_map.proj_to_final_ranges(3, 10), vec![(3, 6)]);

        // Original: "A🦀 "(4) + "old "(4, del) + <ins hidden> + " Z"(2 -> Final [7..9])
        let orig_map =
            ParagraphOffsetMap::build(para, MarkupViewMode::Original, &MarkupFilter::default());
        assert_eq!(orig_map.proj_to_final_ranges(8, 10), vec![(7, 9)]);
        assert_eq!(orig_map.proj_to_final_ranges(3, 10), vec![(3, 4), (7, 9)]);
        assert_eq!(orig_map.proj_to_final_after(8), 7);
    }

    #[test]
    fn indexed_block_context_and_identity_length_match_full_scan_across_block_wrappers() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Live</w:t></w:r><w:ins w:id="1" w:author="Alice"><w:r><w:t>+</w:t></w:r></w:ins></w:p>
                <w:del w:id="2" w:author="Bob"><w:p><w:r><w:delText>Gone</w:delText></w:r></w:p></w:del>
                <w:ins w:id="3" w:author="Alice"><w:p><w:r><w:t>Added</w:t></w:r></w:p></w:ins>
                <w:tbl><w:tr><w:trPr><w:del w:id="4" w:author="Bob"/></w:trPr><w:tc><w:p><w:r><w:delText>Row</w:delText></w:r></w:p></w:tc></w:tr><w:tr><w:trPr><w:ins w:id="5" w:author="Alice"/></w:trPr><w:tc><w:p><w:r><w:t>InsRow</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
              </w:body>
            </w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let part = pkg.main_part();
        let index = rocx_store::PartIndex::build(part);

        let mut hidden_bob = MarkupFilter::default();
        hidden_bob.hidden_authors.insert("Bob".to_owned());

        for &pid in index.paragraphs() {
            let elem = super::find_element_with_index(part, &index, pid).expect("indexed para");
            assert_eq!(elem.id, pid);
            assert_eq!(
                super::paragraph_final_utf16_len(elem),
                project_final_paragraph_text(elem).encode_utf16().count()
            );
            for mode in [
                MarkupViewMode::NoMarkup,
                MarkupViewMode::SimpleMarkup,
                MarkupViewMode::AllMarkup,
                MarkupViewMode::Original,
            ] {
                for filter in [&MarkupFilter::default(), &hidden_bob] {
                    assert_eq!(
                        super::block_del_context_indexed(part, &index, pid, mode, filter),
                        super::block_del_context_in_part(part, pid, mode, filter)
                    );
                    assert_eq!(
                        super::project_paragraph_text_indexed(part, &index, elem, mode, filter),
                        super::project_paragraph_text_in_part(part, elem, mode, filter)
                    );
                    assert_eq!(
                        ParagraphOffsetMap::build_indexed(part, &index, elem, mode, filter),
                        ParagraphOffsetMap::build_in_part(part, elem, mode, filter)
                    );
                }
            }
        }
    }

    fn collect_laid_out_blocks_para_ids(
        blocks: &[rocx_layout::BlockBox],
        out: &mut Vec<rocx_contracts::NodeId>,
    ) {
        for blk in blocks {
            match blk {
                rocx_layout::BlockBox::Paragraph(pb) => out.push(pb.paragraph_id),
                rocx_layout::BlockBox::Table(tbl) => {
                    for row in tbl.rows.iter() {
                        for cell in row.cells.iter() {
                            collect_laid_out_blocks_para_ids(&cell.blocks, out);
                        }
                    }
                }
                rocx_layout::BlockBox::SubDocument(_) => {}
            }
        }
    }

    fn collect_laid_out_para_ids(
        layout: &rocx_layout::DocumentLayout,
    ) -> Vec<rocx_contracts::NodeId> {
        let mut out = Vec::new();
        for pg in layout.pages.iter() {
            for col in pg.columns.iter() {
                collect_laid_out_blocks_para_ids(&col.blocks, &mut out);
            }
        }
        out
    }

    #[test]
    fn table_row_ins_and_del_visibility_matches_layout_and_search_across_markup_modes() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:tbl>
                  <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                  <w:tr><w:tc><w:p><w:r><w:t>KeepRow</w:t></w:r></w:p></w:tc></w:tr>
                  <w:tr><w:trPr><w:ins w:id="10" w:author="Alice"/></w:trPr><w:tc><w:p><w:r><w:t>InsRow</w:t></w:r></w:p></w:tc></w:tr>
                  <w:tr><w:trPr><w:del w:id="11" w:author="Bob"/></w:trPr><w:tc><w:p><w:r><w:delText>DelRow</w:delText></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut session = crate::session::EditorSession::from_package(
            pkg,
            None,
            crate::session::SessionConfig::default(),
        )
        .expect("session");

        let mut hide_alice = MarkupFilter::default();
        hide_alice.hidden_authors.insert("Alice".to_owned());
        let mut hide_bob = MarkupFilter::default();
        hide_bob.hidden_authors.insert("Bob".to_owned());
        let hide_ins_del = MarkupFilter {
            show_insertions_deletions: false,
            ..MarkupFilter::default()
        };

        for mode in [
            MarkupViewMode::NoMarkup,
            MarkupViewMode::SimpleMarkup,
            MarkupViewMode::AllMarkup,
            MarkupViewMode::Original,
        ] {
            for filter in [
                &MarkupFilter::default(),
                &hide_alice,
                &hide_bob,
                &hide_ins_del,
            ] {
                session.set_markup_mode(mode);
                session.set_markup_filter(filter.clone());
                let layout = session.ensure_layout().expect("layout");
                let laid_out_pids = collect_laid_out_para_ids(layout);

                let part = session.package().main_part();
                let index = session.store().body().index();
                let mapped_visible_pids: Vec<_> = index
                    .paragraphs()
                    .iter()
                    .copied()
                    .filter(|&pid| {
                        super::block_del_context_indexed(part, index, pid, mode, filter).visible
                    })
                    .collect();
                assert_eq!(
                    mapped_visible_pids, laid_out_pids,
                    "visibility mismatch in {mode:?} / {filter:?}"
                );

                let ins_hits = crate::search::find_all(
                    &session,
                    "InsRow",
                    &crate::search::FindOptions::default(),
                )
                .expect("find InsRow");
                let del_hits = crate::search::find_all(
                    &session,
                    "DelRow",
                    &crate::search::FindOptions::default(),
                )
                .expect("find DelRow");

                assert_eq!(
                    !ins_hits.is_empty(),
                    mode != MarkupViewMode::Original,
                    "InsRow search visibility mismatch in {mode:?} / {filter:?}"
                );
                let expect_del_visible = match mode {
                    MarkupViewMode::Original => true,
                    MarkupViewMode::AllMarkup => {
                        filter.show_insertions_deletions && filter.is_author_visible("Bob")
                    }
                    MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => false,
                };
                assert_eq!(
                    !del_hits.is_empty(),
                    expect_del_visible,
                    "DelRow search visibility mismatch in {mode:?} / {filter:?}"
                );
            }
        }
    }

    #[test]
    fn offset_map_accounts_for_ruby_unit_atom_in_all_markup_and_original() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:r><w:t>A</w:t></w:r>
                <w:del w:id="1" w:author="Bob"><w:r><w:delText>old</w:delText></w:r></w:del>
                <w:r><w:ruby>
                    <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                    <w:rt><w:r><w:t>かん</w:t></w:r></w:rt>
                    <w:rubyBase><w:r><w:t>漢</w:t></w:r></w:rubyBase>
                </w:ruby></w:r>
                <w:r><w:t>Tail</w:t></w:r>
            </w:p></w:body></w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let body = pkg.main_part().root.children[0].as_element().unwrap();
        let para = body.children[0].as_element().unwrap();
        let final_text = project_final_paragraph_text(para);
        assert_eq!(final_text, "A\u{FFFC}Tail");
        let final_len = final_text.encode_utf16().count();

        for mode in [
            MarkupViewMode::NoMarkup,
            MarkupViewMode::AllMarkup,
            MarkupViewMode::Original,
        ] {
            let store_proj =
                project_paragraph_for_markup_mode(para, mode, &MarkupFilter::default());
            let map = ParagraphOffsetMap::build(para, mode, &MarkupFilter::default());
            assert_eq!(map.total_proj(), store_proj.text.encode_utf16().count());
            assert_eq!(map.total_final(), final_len);
            let tail_proj_start = store_proj.text.find("Tail").expect("Tail in projected");
            let tail_proj_utf16 = store_proj.text[..tail_proj_start].encode_utf16().count();
            assert_eq!(
                map.proj_to_final_after(tail_proj_utf16),
                2,
                "Tail start must map to final offset 2 after A + ruby in {mode:?}"
            );
            assert_eq!(
                map.final_to_proj(2),
                tail_proj_utf16,
                "final offset 2 must map back to Tail start in {mode:?}"
            );
            assert_eq!(
                map.proj_to_final_ranges(tail_proj_utf16, tail_proj_utf16 + 4),
                vec![(2, 6)],
                "Tail range must map to (2, 6) in {mode:?}"
            );
        }
    }
}
