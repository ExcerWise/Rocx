#![forbid(unsafe_code)]

//! Word-style editable Outline View state, deterministic projection, contextual toolbar, and canvas.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, px, rgb,
};
use rocx_commands::commands::outline::{
    build_style_heading_fallbacks, resolve_paragraph_outline_level,
};
use rocx_commands::session::ExpandedSubdocState;
use rocx_commands::{EditorSession, SlotState, slot_state};
use rocx_contracts::{CommandId, NodeId};
use rocx_i18n::{Catalog, Locale, catalog};
use rocx_layout::{CompatibilityProfile, StyleCascade, ThemeCatalog};
use rocx_store::{
    MasterSubDocEntry, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, StoryScope,
    list_master_subdocs, ops::find_element_in_part, project_final_paragraph_text,
};
use serde_json::json;

use crate::ui::slot_widgets::{
    CustomUiDispatcher, MasterSubDocOpenCallback, SlotDispatcher, lucide_15_icon,
    parse_rgb_hex_u24,
};
use crate::ui::theme::{ChromeUiTokens, DocumentSurfaceTokens};

const FIRST_LINE_MAX_CHARS: usize = 80;
const INDENT_STEP_PX: f32 = 22.0;
const BODY_INDENT_OFFSET_PX: f32 = 198.0;

/// Persistent UI filter & collapse state for Outline View (`DocumentViewMode::Outline`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineViewState {
    /// Headings whose subordinate outline rows are collapsed (`+` twisty).
    pub collapsed_headings: BTreeSet<NodeId>,
    /// Optional maximum heading level (`1..=9`) to display; `None` shows all headings & body text.
    pub show_level: Option<u8>,
    /// When `true`, truncates multi-line or long paragraph previews to their first line without mutating XML.
    pub show_first_line_only: bool,
    /// When `true`, renders heading/body font size, bold, italic, and color styling.
    pub show_text_formatting: bool,
    /// When `true`, renders the Word-style Master Document action strip in the Outline toolbar.
    pub show_master_document_tools: bool,
    /// Relationship IDs (`r:id`) of subdocuments currently selected in Outline View (for Merge / Unlink / Lock).
    pub selected_subdoc_rel_ids: BTreeSet<String>,
    /// Anchor `r:id` from the most recent subdocument click (used for Shift+click range selection).
    pub last_selected_subdoc_rel_id: Option<String>,
}

impl Default for OutlineViewState {
    fn default() -> Self {
        Self {
            collapsed_headings: BTreeSet::new(),
            show_level: None,
            show_first_line_only: false,
            show_text_formatting: true,
            show_master_document_tools: false,
            selected_subdoc_rel_ids: BTreeSet::new(),
            last_selected_subdoc_rel_id: None,
        }
    }
}

impl OutlineViewState {
    /// Toggles collapsed state for `heading_id`.
    pub fn toggle_collapsed(&mut self, heading_id: NodeId) {
        if !self.collapsed_headings.insert(heading_id) {
            self.collapsed_headings.remove(&heading_id);
        }
    }

    /// Expands `heading_id` if collapsed.
    pub fn expand_heading(&mut self, heading_id: NodeId) {
        self.collapsed_headings.remove(&heading_id);
    }

    /// Collapses `heading_id`.
    pub fn collapse_heading(&mut self, heading_id: NodeId) {
        self.collapsed_headings.insert(heading_id);
    }

    /// Sets `show_level` (`Some(1..=9)` or `None` for all levels).
    pub fn set_show_level(&mut self, level: Option<u8>) {
        self.show_level = level.map(|lvl| lvl.clamp(1, 9));
    }

    /// Toggles visibility of the Master Document action strip in the Outline toolbar.
    pub fn toggle_master_document_tools(&mut self) {
        self.show_master_document_tools = !self.show_master_document_tools;
    }

    /// Selects or multi-selects `rel_id` across `ordered_rel_ids` with optional Ctrl/Shift modifiers.
    pub fn select_subdoc(
        &mut self,
        rel_id: &str,
        multi: bool,
        shift: bool,
        ordered_rel_ids: &[String],
    ) {
        if rel_id.is_empty() {
            return;
        }
        if shift
            && let Some(target_idx) = ordered_rel_ids.iter().position(|r| r == rel_id)
        {
            let anchor_idx = self
                .last_selected_subdoc_rel_id
                .as_deref()
                .and_then(|anchor| ordered_rel_ids.iter().position(|r| r == anchor))
                .unwrap_or(target_idx);
            if !multi {
                self.selected_subdoc_rel_ids.clear();
            }
            let (lo, hi) = if anchor_idx <= target_idx {
                (anchor_idx, target_idx)
            } else {
                (target_idx, anchor_idx)
            };
            for rid in &ordered_rel_ids[lo..=hi] {
                self.selected_subdoc_rel_ids.insert(rid.clone());
            }
            if self.last_selected_subdoc_rel_id.is_none() {
                self.last_selected_subdoc_rel_id = Some(rel_id.to_owned());
            }
            return;
        }
        if multi {
            if !self.selected_subdoc_rel_ids.insert(rel_id.to_owned()) {
                self.selected_subdoc_rel_ids.remove(rel_id);
            }
            self.last_selected_subdoc_rel_id = if self.selected_subdoc_rel_ids.contains(rel_id) {
                Some(rel_id.to_owned())
            } else {
                self.selected_subdoc_rel_ids.iter().next().cloned()
            };
            return;
        }
        self.selected_subdoc_rel_ids.clear();
        self.selected_subdoc_rel_ids.insert(rel_id.to_owned());
        self.last_selected_subdoc_rel_id = Some(rel_id.to_owned());
    }

    /// Clears document-specific collapsed `NodeId`s and subdocument selections when switching documents.
    pub fn clear_collapsed(&mut self) {
        self.collapsed_headings.clear();
        self.selected_subdoc_rel_ids.clear();
        self.last_selected_subdoc_rel_id = None;
    }
}

/// One visible projected row in Outline View.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineRow {
    /// Target block or paragraph [`NodeId`] (`<w:p>` or `<w:tbl>`).
    pub node_id: NodeId,
    /// Direct child index inside `<w:body>`.
    pub body_child_index: usize,
    /// `Some(1..=9)` for outline headings, `None` for body text or tables.
    pub level: Option<u8>,
    /// Display text (first-line truncated when `show_first_line_only` is active).
    pub text: String,
    /// Un-truncated projected text of the block.
    pub full_text: String,
    /// Resolved paragraph style ID (`w:pStyle/@w:val`), if any.
    pub style_id: Option<String>,
    /// `true` when subordinate heading/body rows immediately follow this heading.
    pub has_children: bool,
    /// `true` when this heading's `node_id` is in `collapsed_headings`.
    pub is_collapsed: bool,
    /// `true` when `show_first_line_only` truncated `full_text` into `text`.
    pub is_truncated: bool,
    /// `true` when this row represents a `<w:tbl>` block rather than an editable `<w:p>`.
    pub is_table: bool,
    /// Linked external subdocument path when this row is a `<w:subDoc>` chapter card.
    pub subdoc_target: Option<String>,
    /// Linked external subdocument `r:id` when this row is a `<w:subDoc>` chapter card.
    pub subdoc_rel_id: Option<String>,
    /// Resolved bold formatting for `show_text_formatting`.
    pub bold: bool,
    /// Resolved italic formatting for `show_text_formatting`.
    pub italic: bool,
    /// Resolved font size in half-points (`w:sz`), if any.
    pub font_size_half_pt: Option<u32>,
    /// Resolved text hex color (`RRGGBB`), if any.
    pub color_hex: Option<String>,
}

struct RawOutlineEntry {
    node_id: NodeId,
    body_child_index: usize,
    level: Option<u8>,
    full_text: String,
    style_id: Option<String>,
    is_table: bool,
    subdoc_target: Option<String>,
    subdoc_rel_id: Option<String>,
    bold: bool,
    italic: bool,
    font_size_half_pt: Option<u32>,
    color_hex: Option<String>,
}

/// Truncates `full_text` to its first visual line when `first_line_only` is enabled,
/// returning `(display_text, is_truncated)`.
#[must_use]
pub fn first_line_display(full_text: &str, first_line_only: bool) -> (String, bool) {
    if !first_line_only {
        return (full_text.to_owned(), false);
    }
    let line_end = full_text.find(['\n', '\r', '\u{000C}']);
    let head = line_end.map_or(full_text, |idx| &full_text[..idx]);
    let has_later_line = line_end.is_some();

    let mut char_end = head.len();
    let mut over_limit = false;
    for (char_count, (byte_idx, _)) in head.char_indices().enumerate() {
        if char_count == FIRST_LINE_MAX_CHARS {
            char_end = byte_idx;
            over_limit = true;
            break;
        }
    }

    if has_later_line || over_limit {
        let mut truncated = head[..char_end].trim_end().to_owned();
        truncated.push('…');
        (truncated, true)
    } else {
        (full_text.to_owned(), false)
    }
}

/// Computes minimal UTF-16 deletion range and insertion slice to transform `old_text` into `new_text`.
#[must_use]
pub fn compute_utf16_text_diff(old_text: &str, new_text: &str) -> (usize, usize, String) {
    let sanitized_new: String = new_text
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n'))
        .collect();
    let mut prefix_bytes = 0usize;
    let mut prefix_utf16 = 0usize;
    for (oc, nc) in old_text.chars().zip(sanitized_new.chars()) {
        if oc != nc {
            break;
        }
        prefix_bytes += oc.len_utf8();
        prefix_utf16 += oc.len_utf16();
    }

    let old_tail = &old_text[prefix_bytes..];
    let new_tail = &sanitized_new[prefix_bytes..];
    let mut suffix_bytes = 0usize;
    for (oc, nc) in old_tail.chars().rev().zip(new_tail.chars().rev()) {
        if oc != nc {
            break;
        }
        suffix_bytes += oc.len_utf8();
    }

    let old_mid_end = old_text.len().saturating_sub(suffix_bytes);
    let new_mid_end = sanitized_new.len().saturating_sub(suffix_bytes);
    let del_utf16_len = old_text[prefix_bytes..old_mid_end].encode_utf16().count();
    let insert_slice = sanitized_new[prefix_bytes..new_mid_end].to_owned();
    (prefix_utf16, prefix_utf16 + del_utf16_len, insert_slice)
}

fn find_body_element(pkg: &OoxmlPackage) -> Option<&OoxmlElement> {
    pkg.main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
        .map(std::ops::Deref::deref)
}

fn find_direct_ppr(para: &OoxmlElement) -> Option<&OoxmlElement> {
    para.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .map(std::ops::Deref::deref)
}

fn resolve_para_entry(
    para: &OoxmlElement,
    body_child_index: usize,
    cascade: &StyleCascade,
    fallbacks: &BTreeMap<String, u8>,
) -> RawOutlineEntry {
    let ppr = find_direct_ppr(para);
    let p_style_id = ppr.and_then(|pr| {
        pr.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pStyle")))
            .and_then(|e| e.wml_attr("val"))
    });
    let resolved = cascade.resolve_paragraph(p_style_id, ppr, None);
    let level = resolve_paragraph_outline_level(para, cascade, fallbacks);
    let full_text = project_final_paragraph_text(para);
    let font_size_half_pt = (resolved.default_run_style.font_size_pt * 2.0).round() as u32;
    let color_hex = resolved
        .default_run_style
        .color
        .map(|c| format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b));

    RawOutlineEntry {
        node_id: para.id,
        body_child_index,
        level,
        full_text,
        style_id: resolved.style_id.as_deref().map(str::to_owned),
        is_table: false,
        subdoc_target: None,
        subdoc_rel_id: None,
        bold: resolved.default_run_style.is_bold(),
        italic: resolved.default_run_style.is_italic(),
        font_size_half_pt: (font_size_half_pt > 0).then_some(font_size_half_pt),
        color_hex,
    }
}

fn format_outline_table_label(cat: &Catalog, rows: usize, cols: usize) -> String {
    let rows_s = rows.to_string();
    let cols_s = cols.to_string();
    cat.format(
        "outline.tableRow",
        &[("rows", rows_s.as_str()), ("cols", cols_s.as_str())],
    )
    .unwrap_or_else(|_| format!("Table ({rows}×{cols})"))
}

fn summarize_table_entry(
    tbl: &OoxmlElement,
    body_child_index: usize,
    cat: &Catalog,
) -> RawOutlineEntry {
    let rows = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow || e.is_wml("tr"))
        .count();
    let cols = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableRow || e.is_wml("tr"))
        .map_or(0, |tr| {
            tr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.kind == NodeKind::TableCell || e.is_wml("tc"))
                .count()
        });
    RawOutlineEntry {
        node_id: tbl.id,
        body_child_index,
        level: None,
        full_text: format_outline_table_label(cat, rows, cols),
        style_id: None,
        is_table: true,
        subdoc_target: None,
        subdoc_rel_id: None,
        bold: false,
        italic: false,
        font_size_half_pt: None,
        color_hex: None,
    }
}

struct OutlineCollectCtx<'a> {
    cascade: &'a StyleCascade,
    fallbacks: &'a BTreeMap<String, u8>,
    subdocs: &'a BTreeMap<NodeId, MasterSubDocEntry>,
    cat: &'a Catalog,
}

fn summarize_subdoc_entry(
    elem: &OoxmlElement,
    body_child_index: usize,
    subdocs: &BTreeMap<NodeId, MasterSubDocEntry>,
) -> RawOutlineEntry {
    let (target_path, rel_id) = subdocs.get(&elem.id).map_or_else(
        || ("missing subdocument target".to_owned(), String::new()),
        |e| (e.target_path.clone(), e.rel_id.clone()),
    );
    RawOutlineEntry {
        node_id: elem.id,
        body_child_index,
        level: None,
        full_text: target_path.clone(),
        style_id: None,
        is_table: false,
        subdoc_target: Some(target_path),
        subdoc_rel_id: Some(rel_id),
        bold: false,
        italic: false,
        font_size_half_pt: None,
        color_hex: None,
    }
}

fn collect_subdocs_in_elem<'a>(
    elem: &'a OoxmlElement,
    depth: usize,
    out: &mut Vec<&'a OoxmlElement>,
) {
    if depth > 16 {
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            if ce.kind == NodeKind::SubDoc || ce.is_wml("subDoc") {
                out.push(ce);
            } else {
                collect_subdocs_in_elem(ce, depth + 1, out);
            }
        }
    }
}

fn collect_raw_entries_from_elem(
    elem: &OoxmlElement,
    body_child_index: usize,
    ctx: &OutlineCollectCtx<'_>,
    out: &mut Vec<RawOutlineEntry>,
    depth: usize,
) {
    if depth > 16 {
        return;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        let mut embedded_subdocs = Vec::new();
        collect_subdocs_in_elem(elem, 0, &mut embedded_subdocs);
        if embedded_subdocs.is_empty() {
            out.push(resolve_para_entry(
                elem,
                body_child_index,
                ctx.cascade,
                ctx.fallbacks,
            ));
        } else {
            let para_entry = resolve_para_entry(elem, body_child_index, ctx.cascade, ctx.fallbacks);
            if !para_entry.full_text.trim().is_empty() {
                out.push(para_entry);
            }
            for sd in embedded_subdocs {
                out.push(summarize_subdoc_entry(sd, body_child_index, ctx.subdocs));
            }
        }
    } else if elem.kind == NodeKind::Table {
        out.push(summarize_table_entry(elem, body_child_index, ctx.cat));
    } else if elem.kind == NodeKind::SubDoc || elem.is_wml("subDoc") {
        out.push(summarize_subdoc_entry(elem, body_child_index, ctx.subdocs));
    } else if (elem.kind == NodeKind::ContentControl || elem.is_wml("sdt"))
        && let Some(content) = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
    {
        for child in &content.children {
            if let Some(ce) = child.as_element() {
                collect_raw_entries_from_elem(ce, body_child_index, ctx, out, depth + 1);
            }
        }
    }
}

fn collect_raw_outline_entries(pkg: &OoxmlPackage, cat: &Catalog) -> Vec<RawOutlineEntry> {
    let Some(body) = find_body_element(pkg) else {
        return Vec::new();
    };
    let theme = ThemeCatalog::from_package(pkg);
    let compat = CompatibilityProfile::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    let fallbacks = build_style_heading_fallbacks(pkg);
    let subdocs: BTreeMap<NodeId, MasterSubDocEntry> = list_master_subdocs(pkg)
        .into_iter()
        .map(|e| (e.node_id, e))
        .collect();
    let ctx = OutlineCollectCtx {
        cascade: &cascade,
        fallbacks: &fallbacks,
        subdocs: &subdocs,
        cat,
    };

    let mut out = Vec::new();
    for (idx, child) in body.children.iter().enumerate() {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("sectPr") {
            break;
        }
        collect_raw_entries_from_elem(ce, idx, &ctx, &mut out, 0);
    }
    out
}

fn entry_has_subordinate_children(entries: &[RawOutlineEntry], idx: usize) -> bool {
    let Some(level) = entries[idx].level else {
        return false;
    };
    entries
        .get(idx + 1)
        .is_some_and(|next| next.level.is_none_or(|next_lvl| next_lvl > level))
}

fn is_hidden_by_show_level(level: Option<u8>, show_level: Option<u8>) -> bool {
    let Some(max_level) = show_level else {
        return false;
    };
    match level {
        Some(lvl) => lvl > max_level,
        None => true,
    }
}

/// Pure deterministic tree projection converting `pkg` + `state` into visible [`OutlineRow`]s.
#[must_use]
pub fn build_outline_rows(pkg: &OoxmlPackage, state: &OutlineViewState) -> Vec<OutlineRow> {
    build_outline_rows_localized(pkg, state, Locale::En)
}

/// Locale-aware tree projection converting `pkg` + `state` + `locale` into visible [`OutlineRow`]s.
#[must_use]
pub fn build_outline_rows_localized(
    pkg: &OoxmlPackage,
    state: &OutlineViewState,
    locale: Locale,
) -> Vec<OutlineRow> {
    let entries = collect_raw_outline_entries(pkg, catalog(locale));
    let mut rows = Vec::with_capacity(entries.len());
    let mut collapsed_until_level: Option<u8> = None;

    for (idx, entry) in entries.iter().enumerate() {
        if let Some(limit_lvl) = collapsed_until_level {
            if let Some(lvl) = entry.level
                && lvl <= limit_lvl
            {
                collapsed_until_level = None;
            } else {
                continue;
            }
        }

        let has_children = entry_has_subordinate_children(&entries, idx);
        let is_collapsed =
            entry.level.is_some() && state.collapsed_headings.contains(&entry.node_id);
        if is_collapsed && let Some(lvl) = entry.level {
            collapsed_until_level = Some(lvl);
        }

        if is_hidden_by_show_level(entry.level, state.show_level) {
            continue;
        }

        let (text, is_truncated) = first_line_display(&entry.full_text, state.show_first_line_only);
        rows.push(OutlineRow {
            node_id: entry.node_id,
            body_child_index: entry.body_child_index,
            level: entry.level,
            text,
            full_text: entry.full_text.clone(),
            style_id: entry.style_id.clone(),
            has_children,
            is_collapsed,
            is_truncated,
            is_table: entry.is_table,
            subdoc_target: entry.subdoc_target.clone(),
            subdoc_rel_id: entry.subdoc_rel_id.clone(),
            bold: entry.bold,
            italic: entry.italic,
            font_size_half_pt: entry.font_size_half_pt,
            color_hex: entry.color_hex.clone(),
        });
    }

    rows
}

fn element_contains_node(root: &OoxmlElement, target: NodeId) -> bool {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if elem.id == target {
            return true;
        }
        for child in &elem.children {
            match child {
                OoxmlNode::Element(ce) => stack.push(ce),
                OoxmlNode::Text(t) if t.id == target => return true,
                OoxmlNode::Text(_) => {}
            }
        }
    }
    false
}

/// Resolves the active [`OutlineRow::node_id`] for `session`'s current selection.
#[must_use]
pub fn resolve_selected_outline_row_id(
    session: &EditorSession,
    rows: &[OutlineRow],
) -> Option<NodeId> {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return rows.first().map(|r| r.node_id);
    }
    let ordered_id = session.ordered_selection().start.paragraph_id;
    if rows.iter().any(|r| r.node_id == ordered_id) {
        return Some(ordered_id);
    }
    let part = session.package().main_part();
    if let Some(table_row) = rows.iter().filter(|r| r.is_table).find(|r| {
        find_element_in_part(part, r.node_id)
            .is_some_and(|tbl| element_contains_node(tbl, ordered_id))
    }) {
        return Some(table_row.node_id);
    }
    if let Some(subdoc_row) = rows.iter().filter(|r| r.subdoc_target.is_some()).find(|r| {
        find_element_in_part(part, ordered_id)
            .is_some_and(|p| element_contains_node(p, r.node_id))
    }) {
        return Some(subdoc_row.node_id);
    }
    rows.first().map(|r| r.node_id)
}

/// Callback toggling a heading's collapse state by `NodeId`.
pub type OutlineNodeDispatcher = Rc<dyn Fn(NodeId, &mut Window, &mut App)>;
/// Callback selecting an outline row (`NodeId`) into `EditorSession`.
pub type OutlineSelectRowDispatcher = Rc<dyn Fn(NodeId, &mut Window, &mut App)>;
/// Callback changing `show_level` (`None` = All, `Some(1..=9)`).
pub type OutlineLevelDispatcher = Rc<dyn Fn(Option<u8>, &mut Window, &mut App)>;
/// Callback selecting a subdocument (`rel_id`, `multi`, `shift`).
pub type OutlineSubdocSelectDispatcher = Rc<dyn Fn(String, bool, bool, &mut Window, &mut App)>;

/// Live slot capabilities and row data driving [`render_outline_workspace`].
pub struct OutlineWorkspaceProps<'a> {
    pub session: &'a EditorSession,
    pub state: &'a OutlineViewState,
    pub rows: &'a [OutlineRow],
    pub selected_node_id: Option<NodeId>,
    pub can_edit_inline: bool,
    pub inline_input: Option<&'a Entity<InputState>>,
    pub tokens: ChromeUiTokens,
    pub on_slot: SlotDispatcher,
    pub on_toggle_collapse: OutlineNodeDispatcher,
    pub on_expand_selected: CustomUiDispatcher,
    pub on_collapse_selected: CustomUiDispatcher,
    pub on_select_row: OutlineSelectRowDispatcher,
    pub on_set_show_level: OutlineLevelDispatcher,
    pub on_toggle_first_line_only: CustomUiDispatcher,
    pub on_toggle_text_formatting: CustomUiDispatcher,
    pub on_close_outline: CustomUiDispatcher,
    pub on_select_subdoc: OutlineSubdocSelectDispatcher,
    pub on_open_subdoc: MasterSubDocOpenCallback,
}

/// Computed Master Document toolbar capabilities for Outline View.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutlineMasterToolbarCaps {
    pub expanded: bool,
    pub can_expand_collapse: bool,
    pub can_create: bool,
    pub create_start_block_id: Option<NodeId>,
    pub can_insert: bool,
    pub insert_after_block_id: Option<NodeId>,
    pub can_unlink: bool,
    pub unlink_rel_id: Option<String>,
    pub can_merge: bool,
    pub merge_rel_ids: Vec<String>,
    pub can_split: bool,
    pub split_node_id: Option<NodeId>,
    pub can_toggle_lock: bool,
    pub active_rel_id: Option<String>,
    pub active_locked: bool,
}

fn direct_body_block_id_for_node(pkg: &OoxmlPackage, target: NodeId) -> Option<NodeId> {
    let body = find_body_element(pkg)?;
    for child in &body.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("sectPr") {
            break;
        }
        if ce.id == target || element_contains_node(ce, target) {
            return Some(ce.id);
        }
    }
    None
}

fn ordered_master_subdocs_meta(session: &EditorSession) -> Vec<(String, bool, bool)> {
    if session.is_master_expanded() {
        session
            .master_expansion_state()
            .entries
            .iter()
            .map(|e| (e.rel_id.clone(), e.locked, e.os_read_only))
            .collect()
    } else {
        list_master_subdocs(session.package())
            .into_iter()
            .map(|e| (e.rel_id.clone(), session.subdoc_lock_state(&e.rel_id), false))
            .collect()
    }
}

/// Computes Master Document toolbar capabilities for Outline View from `session`, `state`, `rows`, and `selected_node_id`.
#[must_use]
pub fn compute_outline_master_toolbar_caps(
    session: &EditorSession,
    state: &OutlineViewState,
    rows: &[OutlineRow],
    selected_node_id: Option<NodeId>,
) -> OutlineMasterToolbarCaps {
    let expanded = session.is_master_expanded();
    let ordered = ordered_master_subdocs_meta(session);
    let selected_row = selected_node_id.and_then(|id| rows.iter().find(|r| r.node_id == id));

    let active_node = selected_node_id.or_else(|| {
        matches!(session.selection().story(), StoryScope::Body)
            .then(|| session.ordered_selection().start.paragraph_id)
    });

    let active_rel_id = if expanded {
        active_node
            .and_then(|nid| session.owning_subdoc_for_node(nid))
            .map(|e| e.rel_id.clone())
            .or_else(|| {
                state
                    .last_selected_subdoc_rel_id
                    .as_deref()
                    .filter(|rid| ordered.iter().any(|(r, _, _)| r == rid))
                    .map(str::to_owned)
            })
            .or_else(|| {
                ordered
                    .iter()
                    .find(|(r, _, _)| state.selected_subdoc_rel_ids.contains(r))
                    .map(|(r, _, _)| r.clone())
            })
    } else {
        selected_row
            .and_then(|r| r.subdoc_rel_id.clone())
            .or_else(|| {
                state
                    .last_selected_subdoc_rel_id
                    .as_deref()
                    .filter(|rid| ordered.iter().any(|(r, _, _)| r == rid))
                    .map(str::to_owned)
            })
            .or_else(|| {
                ordered
                    .iter()
                    .find(|(r, _, _)| state.selected_subdoc_rel_ids.contains(r))
                    .map(|(r, _, _)| r.clone())
            })
    };

    let active_locked = active_rel_id
        .as_deref()
        .is_some_and(|rid| session.subdoc_lock_state(rid));

    let can_expand_collapse = slot_state(session, "master.expandCollapse").enabled;
    let insert_after_block_id =
        active_node.and_then(|nid| direct_body_block_id_for_node(session.package(), nid));
    let can_insert = !expanded && slot_state(session, "master.insertSubDocument").enabled;

    let create_start_block_id = if selected_row.is_some_and(|r| r.subdoc_target.is_some()) {
        None
    } else {
        insert_after_block_id.filter(|&bid| {
            !expanded || session.owning_subdoc_for_node(bid).is_none()
        })
    };
    let can_create =
        create_start_block_id.is_some() && slot_state(session, "master.createSubDocument").enabled;

    let unlink_rel_id = if !expanded && slot_state(session, "master.unlinkSubDocument").enabled {
        active_rel_id
            .as_deref()
            .filter(|rid| !session.subdoc_lock_state(rid))
            .map(str::to_owned)
    } else {
        None
    };
    let can_unlink = unlink_rel_id.is_some();

    let mut selected_indices = Vec::new();
    for (idx, (rid, locked, os_ro)) in ordered.iter().enumerate() {
        if state.selected_subdoc_rel_ids.contains(rid) {
            if *locked || *os_ro {
                selected_indices.clear();
                break;
            }
            selected_indices.push(idx);
        }
    }
    let merge_rel_ids = if selected_indices.len() >= 2
        && selected_indices.windows(2).all(|w| w[0] + 1 == w[1])
        && slot_state(session, "master.mergeSubDocuments").enabled
    {
        selected_indices
            .into_iter()
            .map(|i| ordered[i].0.clone())
            .collect()
    } else {
        Vec::new()
    };
    let can_merge = merge_rel_ids.len() >= 2;

    let split_node_id = if expanded {
        insert_after_block_id.filter(|&bid| {
            session.owning_subdoc_for_node(bid).is_some_and(|entry| {
                !entry.locked
                    && !entry.os_read_only
                    && entry.owned_block_ids.len() >= 2
                    && entry
                        .owned_block_ids
                        .iter()
                        .position(|&id| id == bid)
                        .is_some_and(|pos| pos > 0)
            })
        })
    } else {
        None
    };
    let can_split = split_node_id.is_some()
        && CommandId::new("master.splitSubDocument")
            .is_ok_and(|cid| session.can_execute(&cid).enabled);

    let can_toggle_lock = active_rel_id.is_some()
        && CommandId::new("master.setSubDocumentLock")
            .is_ok_and(|cid| session.can_execute(&cid).enabled);

    OutlineMasterToolbarCaps {
        expanded,
        can_expand_collapse,
        can_create,
        create_start_block_id,
        can_insert,
        insert_after_block_id,
        can_unlink,
        unlink_rel_id,
        can_merge,
        merge_rel_ids,
        can_split,
        split_node_id,
        can_toggle_lock,
        active_rel_id,
        active_locked,
    }
}

fn outline_slot_btn(
    id: &'static str,
    icon: IconName,
    label: String,
    state: &SlotState,
    on_slot: &SlotDispatcher,
) -> AnyElement {
    let tip = if !state.enabled && !state.disabled_reason.is_empty() {
        format!("{label} — {}", state.disabled_reason)
    } else {
        label.clone()
    };
    let dispatch = Rc::clone(on_slot);
    Button::new(SharedString::from(format!("outline-tb-{id}")))
        .icon(lucide_15_icon(icon))
        .label(label)
        .tooltip(tip)
        .disabled(!state.enabled)
        .small()
        .ghost()
        .on_click(move |_, window, cx| {
            dispatch(id, None, window, cx);
        })
        .into_any_element()
}

fn render_show_level_dropdown(
    state: &OutlineViewState,
    cat: &Catalog,
    on_set_show_level: &OutlineLevelDispatcher,
) -> AnyElement {
    let active_label = match state.show_level {
        None => cat.translate("outline.allLevels"),
        Some(lvl) => {
            let s = lvl.to_string();
            cat.format("outline.levelN", &[("level", s.as_str())])
                .unwrap_or_else(|_| format!("Level {lvl}"))
        }
    };
    let show_lbl = cat.translate("outline.showLevel");
    let all_lbl = cat.translate("outline.allLevels");
    let current = state.show_level;
    let dispatch = Rc::clone(on_set_show_level);
    let level_labels: Vec<(u8, String)> = (1u8..=9u8)
        .map(|lvl| {
            let s = lvl.to_string();
            let text = cat
                .format("outline.levelN", &[("level", s.as_str())])
                .unwrap_or_else(|_| format!("Level {lvl}"));
            (lvl, text)
        })
        .collect();

    Button::new("outline-tb-show-level")
        .label(format!("{show_lbl}: {active_label}"))
        .small()
        .outline()
        .dropdown_menu(move |mut menu, _, _| {
            let d_all = Rc::clone(&dispatch);
            menu = menu.item(
                PopupMenuItem::new(all_lbl.clone())
                    .checked(current.is_none())
                    .on_click(move |_, window, cx| d_all(None, window, cx)),
            );
            menu = menu.separator();
            for (lvl, text) in &level_labels {
                let d_lvl = Rc::clone(&dispatch);
                let target = *lvl;
                menu = menu.item(
                    PopupMenuItem::new(text.clone())
                        .checked(current == Some(target))
                        .on_click(move |_, window, cx| d_lvl(Some(target), window, cx)),
                );
            }
            menu
        })
        .into_any_element()
}

fn outline_action_btn(
    id: &'static str,
    icon: IconName,
    label: String,
    enabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    Button::new(SharedString::from(id))
        .icon(lucide_15_icon(icon))
        .label(label)
        .disabled(!enabled)
        .small()
        .ghost()
        .on_click(move |_, window, cx| on_click(window, cx))
        .into_any_element()
}

fn render_master_document_outline_strip(
    props: &OutlineWorkspaceProps<'_>,
    caps: &OutlineMasterToolbarCaps,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let master_st = slot_state(props.session, "master.manage");
    let expand_label = cat.translate(if caps.expanded {
        "outline.collapseSubdocuments"
    } else {
        "outline.expandSubdocuments"
    });
    let expand_icon = if caps.expanded {
        IconName::FoldVertical
    } else {
        IconName::UnfoldVertical
    };
    let lock_label = cat.translate(if caps.active_locked {
        "outline.unlockSubdocument"
    } else {
        "outline.lockSubdocument"
    });
    let lock_icon = if caps.active_locked {
        IconName::LockOpen
    } else {
        IconName::Lock
    };

    let d_expand = Rc::clone(&props.on_slot);
    let d_create = Rc::clone(&props.on_slot);
    let d_insert = Rc::clone(&props.on_slot);
    let d_unlink = Rc::clone(&props.on_slot);
    let d_merge = Rc::clone(&props.on_slot);
    let d_split = Rc::clone(&props.on_slot);
    let d_lock = Rc::clone(&props.on_slot);

    let create_payload = caps
        .create_start_block_id
        .map(|id| json!({ "startBlockId": id.0 }));
    let insert_payload = caps
        .insert_after_block_id
        .map(|id| json!({ "insertAfterBlockId": id.0 }));
    let unlink_payload = caps
        .unlink_rel_id
        .as_ref()
        .map(|rid| json!({ "relId": rid }));
    let merge_payload = (!caps.merge_rel_ids.is_empty())
        .then(|| json!({ "relIds": caps.merge_rel_ids }));
    let split_payload = caps
        .split_node_id
        .map(|id| json!({ "splitBeforeNodeId": id.0 }));
    let lock_payload = caps.active_rel_id.as_ref().map(|rid| {
        json!({
            "relId": rid,
            "locked": !caps.active_locked,
        })
    });

    h_flex()
        .id("outline-master-doc-strip")
        .flex_row_dir(cx)
        .w_full()
        .px_3()
        .py_1()
        .gap_1p5()
        .flex_wrap()
        .items_center()
        .bg(props.tokens.pane_bg)
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .px_1p5()
                .child(cat.translate("outline.subdocumentBadge")),
        )
        .child(outline_action_btn(
            "outline-master-expand-collapse",
            expand_icon,
            expand_label,
            caps.can_expand_collapse,
            move |window, cx| d_expand("master.expandCollapse", None, window, cx),
        ))
        .child(outline_action_btn(
            "outline-master-create",
            IconName::FilePlus,
            cat.translate("outline.createSubdocument"),
            caps.can_create,
            move |window, cx| {
                d_create("master.createSubDocument", create_payload.clone(), window, cx);
            },
        ))
        .child(outline_action_btn(
            "outline-master-insert",
            IconName::FolderOpen,
            cat.translate("outline.insertSubdocument"),
            caps.can_insert,
            move |window, cx| {
                d_insert("master.insertSubDocument", insert_payload.clone(), window, cx);
            },
        ))
        .child(outline_action_btn(
            "outline-master-unlink",
            IconName::Unlink,
            cat.translate("outline.unlinkSubdocument"),
            caps.can_unlink,
            move |window, cx| {
                d_unlink("master.unlinkSubDocument", unlink_payload.clone(), window, cx);
            },
        ))
        .child(outline_action_btn(
            "outline-master-merge",
            IconName::GitMerge,
            cat.translate("outline.mergeSubdocuments"),
            caps.can_merge,
            move |window, cx| {
                d_merge("master.mergeSubDocuments", merge_payload.clone(), window, cx);
            },
        ))
        .child(outline_action_btn(
            "outline-master-split",
            IconName::SquareSplitVertical,
            cat.translate("outline.splitSubdocument"),
            caps.can_split,
            move |window, cx| {
                d_split("master.splitSubDocument", split_payload.clone(), window, cx);
            },
        ))
        .child(outline_action_btn(
            "outline-master-lock",
            lock_icon,
            lock_label,
            caps.can_toggle_lock,
            move |window, cx| {
                d_lock("master.toggleLock", lock_payload.clone(), window, cx);
            },
        ))
        .child(outline_slot_btn(
            "master.manage",
            IconName::BookOpenText,
            cat.translate("outline.manageSubdocuments"),
            &master_st,
            &props.on_slot,
        ))
        .into_any_element()
}

fn render_outline_toolbar(
    props: &OutlineWorkspaceProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let promote_st = slot_state(props.session, "outline.promote");
    let demote_st = slot_state(props.session, "outline.demote");
    let demote_body_st = slot_state(props.session, "outline.demoteToBody");
    let move_up_st = slot_state(props.session, "outline.moveUp");
    let move_down_st = slot_state(props.session, "outline.moveDown");

    let selected_row = props
        .selected_node_id
        .and_then(|id| props.rows.iter().find(|r| r.node_id == id));
    let can_expand = selected_row.is_some_and(|r| r.has_children && r.is_collapsed);
    let can_collapse = selected_row.is_some_and(|r| r.has_children && !r.is_collapsed);

    let on_expand = Rc::clone(&props.on_expand_selected);
    let on_collapse = Rc::clone(&props.on_collapse_selected);
    let on_first_line = Rc::clone(&props.on_toggle_first_line_only);
    let on_formatting = Rc::clone(&props.on_toggle_text_formatting);
    let on_close = Rc::clone(&props.on_close_outline);
    let on_show_doc = Rc::clone(&props.on_slot);
    let show_doc_label = cat.translate(if props.state.show_master_document_tools {
        "outline.hideDocument"
    } else {
        "outline.showDocument"
    });

    let main_strip = h_flex()
        .id("outline-contextual-toolbar")
        .flex_row_dir(cx)
        .w_full()
        .px_3()
        .py_1p5()
        .gap_1p5()
        .flex_wrap()
        .items_center()
        .bg(props.tokens.pane_bg)
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().primary)
                .px_1p5()
                .child(cat.translate("outline.toolbarLabel")),
        )
        .child(outline_slot_btn(
            "outline.promote",
            IconName::ArrowLeft,
            cat.translate("outline.promote"),
            &promote_st,
            &props.on_slot,
        ))
        .child(outline_slot_btn(
            "outline.demote",
            IconName::ArrowRight,
            cat.translate("outline.demote"),
            &demote_st,
            &props.on_slot,
        ))
        .child(outline_slot_btn(
            "outline.demoteToBody",
            IconName::ChevronsRight,
            cat.translate("outline.demoteToBody"),
            &demote_body_st,
            &props.on_slot,
        ))
        .child(outline_slot_btn(
            "outline.moveUp",
            IconName::ArrowUp,
            cat.translate("outline.moveUp"),
            &move_up_st,
            &props.on_slot,
        ))
        .child(outline_slot_btn(
            "outline.moveDown",
            IconName::ArrowDown,
            cat.translate("outline.moveDown"),
            &move_down_st,
            &props.on_slot,
        ))
        .child(
            Button::new("outline-tb-expand")
                .icon(lucide_15_icon(IconName::SquarePlus))
                .label(cat.translate("outline.expand"))
                .disabled(!can_expand)
                .small()
                .ghost()
                .on_click(move |_, window, cx| on_expand(window, cx)),
        )
        .child(
            Button::new("outline-tb-collapse")
                .icon(lucide_15_icon(IconName::SquareMinus))
                .label(cat.translate("outline.collapse"))
                .disabled(!can_collapse)
                .small()
                .ghost()
                .on_click(move |_, window, cx| on_collapse(window, cx)),
        )
        .child(render_show_level_dropdown(
            props.state,
            cat,
            &props.on_set_show_level,
        ))
        .child(
            Button::new("outline-tb-formatting")
                .label(cat.translate("outline.showTextFormatting"))
                .selected(props.state.show_text_formatting)
                .small()
                .outline()
                .on_click(move |_, window, cx| on_formatting(window, cx)),
        )
        .child(
            Button::new("outline-tb-first-line")
                .label(cat.translate("outline.firstLineOnly"))
                .selected(props.state.show_first_line_only)
                .small()
                .outline()
                .on_click(move |_, window, cx| on_first_line(window, cx)),
        )
        .child(
            Button::new("outline-tb-show-document")
                .icon(lucide_15_icon(IconName::BookOpenText))
                .label(show_doc_label)
                .selected(props.state.show_master_document_tools)
                .small()
                .outline()
                .on_click(move |_, window, cx| on_show_doc("master.showDocument", None, window, cx)),
        )
        .child(div().flex_1())
        .child(
            Button::new("outline-tb-close")
                .icon(lucide_15_icon(IconName::X))
                .label(cat.translate("outline.close"))
                .small()
                .outline()
                .on_click(move |_, window, cx| on_close(window, cx)),
        );

    if !props.state.show_master_document_tools {
        return main_strip.into_any_element();
    }

    let caps = compute_outline_master_toolbar_caps(
        props.session,
        props.state,
        props.rows,
        props.selected_node_id,
    );
    v_flex()
        .w_full()
        .child(main_strip)
        .child(render_master_document_outline_strip(props, &caps, cat, cx))
        .into_any_element()
}

fn row_indent_px(level: Option<u8>) -> f32 {
    match level {
        Some(lvl) => f32::from(lvl.saturating_sub(1)) * INDENT_STEP_PX,
        None => BODY_INDENT_OFFSET_PX,
    }
}

fn row_font_size_px(row: &OutlineRow, show_formatting: bool) -> f32 {
    if !show_formatting {
        return 13.5;
    }
    if let Some(half_pt) = row.font_size_half_pt {
        return (half_pt as f32 * 0.5).clamp(11.0, 26.0);
    }
    match row.level {
        Some(1) => 19.0,
        Some(2) => 16.0,
        Some(3) => 14.5,
        Some(4..=9) => 13.5,
        _ => 13.0,
    }
}

fn render_outline_twisty(
    row: &OutlineRow,
    cat: &Catalog,
    on_toggle_collapse: &OutlineNodeDispatcher,
    cx: &App,
) -> AnyElement {
    if let Some(_lvl) = row.level {
        let icon = if row.is_collapsed {
            IconName::SquarePlus
        } else {
            IconName::SquareMinus
        };
        let tip = if row.is_collapsed {
            cat.translate("outline.expand")
        } else {
            cat.translate("outline.collapse")
        };
        let node_id = row.node_id;
        let toggle = Rc::clone(on_toggle_collapse);
        Button::new(SharedString::from(format!("outline-twisty-{}", node_id.0)))
            .icon(lucide_15_icon(icon))
            .tooltip(tip)
            .disabled(!row.has_children)
            .xsmall()
            .ghost()
            .on_click(move |_, window, cx| {
                toggle(node_id, window, cx);
            })
            .into_any_element()
    } else {
        div()
            .w(px(22.0))
            .h(px(22.0))
            .flex()
            .items_center()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child(lucide_15_icon(IconName::CircleDot).size(px(12.0)))
            .into_any_element()
    }
}

fn render_outline_row_content(
    row: &OutlineRow,
    is_selected: bool,
    font_px: f32,
    props: &OutlineWorkspaceProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let show_fmt = props.state.show_text_formatting;
    let is_bold = show_fmt && (row.bold || row.level.is_some());
    let is_italic = show_fmt && row.italic;

    if row.subdoc_target.is_none()
        && is_selected
        && !row.is_table
        && props.can_edit_inline
        && let Some(input) = props.inline_input
    {
        return Input::new(input)
            .cleanable(false)
            .appearance(false)
            .w_full()
            .text_size(px(font_px))
            .into_any_element();
    }

    if let Some(target_path) = row.subdoc_target.as_deref() {
        return render_subdocument_outline_card(
            row.node_id,
            target_path,
            row.subdoc_rel_id.as_deref().unwrap_or(""),
            props,
            cat,
            cx,
        );
    }

    let is_empty = row.text.trim().is_empty();
    let display_text = if is_empty {
        cat.translate("outline.emptyParagraph")
    } else {
        row.text.clone()
    };
    let mut text_div = div()
        .flex_1()
        .min_w_0()
        .text_size(px(font_px))
        .when(is_empty, |el| el.text_color(cx.theme().muted_foreground))
        .when(!is_empty && show_fmt, |el| {
            if let Some(ref hex) = row.color_hex {
                el.text_color(rgb(parse_rgb_hex_u24(hex)))
            } else {
                el
            }
        })
        .when(is_bold, |el| el.font_weight(FontWeight::SEMIBOLD))
        .when(is_italic, |el| el.italic());
    if props.state.show_first_line_only {
        text_div = text_div.truncate();
    }
    text_div.child(display_text).into_any_element()
}

fn outline_click_modifiers(ev: &ClickEvent) -> (bool, bool) {
    match ev {
        ClickEvent::Mouse(m) => (
            m.down.modifiers.control
                || m.down.modifiers.platform
                || m.up.modifiers.control
                || m.up.modifiers.platform,
            m.down.modifiers.shift || m.up.modifiers.shift,
        ),
        _ => (false, false),
    }
}

fn subdoc_display_filename(target_path: &str) -> &str {
    Path::new(target_path)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(target_path)
}

fn render_subdocument_outline_card(
    node_id: NodeId,
    target_path: &str,
    rel_id: &str,
    props: &OutlineWorkspaceProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let dispatch_expand = Rc::clone(&props.on_slot);
    let dispatch_manage = Rc::clone(&props.on_slot);
    let on_open = Rc::clone(&props.on_open_subdoc);
    let on_select_subdoc = Rc::clone(&props.on_select_subdoc);
    let on_select_row = Rc::clone(&props.on_select_row);

    let badge = cat.translate("outline.subdocumentBadge");
    let expand_lbl = cat.translate("outline.expand");
    let open_lbl = cat.translate("common.open");
    let manage_lbl = cat.translate("outline.manageSubdocuments");
    let locked_lbl = cat.translate("dialogs.masterDocument.badgeLocked");

    let is_locked = !rel_id.is_empty() && props.session.subdoc_lock_state(rel_id);
    let is_subdoc_selected = !rel_id.is_empty() && props.state.selected_subdoc_rel_ids.contains(rel_id);
    let can_expand = slot_state(props.session, "master.expandCollapse").enabled;
    let detail = if rel_id.is_empty() {
        target_path.to_owned()
    } else {
        format!("{target_path} [{rel_id}]")
    };
    let rel_owned = rel_id.to_owned();
    let target_owned = target_path.to_owned();

    h_flex()
        .id(SharedString::from(format!("outline-subdoc-card-{}", node_id.0)))
        .flex_row_dir(cx)
        .flex_1()
        .min_w_0()
        .min_h(px(30.0))
        .items_center()
        .gap_2()
        .px_2p5()
        .py_1()
        .rounded_sm()
        .border_1()
        .border_color(if is_subdoc_selected {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .bg(if is_subdoc_selected {
            cx.theme().primary.opacity(0.08)
        } else {
            cx.theme().muted
        })
        .on_click(move |ev, window, cx| {
            let (multi, shift) = outline_click_modifiers(ev);
            if !rel_owned.is_empty() {
                on_select_subdoc(rel_owned.clone(), multi, shift, window, cx);
            }
            on_select_row(node_id, window, cx);
        })
        .child(lucide_15_icon(IconName::FileText))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().primary)
                .child(badge),
        )
        .when(is_locked, |el| {
            el.child(
                h_flex()
                    .flex_row_dir(cx)
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(cx.theme().warning.opacity(0.18))
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(lucide_15_icon(IconName::Lock).size(px(11.0)))
                    .child(locked_lbl.clone()),
            )
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .child(detail),
        )
        .child(
            Button::new(SharedString::from(format!(
                "outline-subdoc-expand-{}",
                node_id.0
            )))
            .label(expand_lbl)
            .disabled(!can_expand)
            .xsmall()
            .outline()
            .on_click(move |_, window, cx| {
                dispatch_expand("master.expandCollapse", None, window, cx);
            }),
        )
        .child(
            Button::new(SharedString::from(format!(
                "outline-subdoc-open-{}",
                node_id.0
            )))
            .icon(lucide_15_icon(IconName::FolderOpen))
            .label(open_lbl)
            .xsmall()
            .outline()
            .on_click(move |_, window, cx| {
                on_open(target_owned.clone(), window, cx);
            }),
        )
        .child(
            Button::new(SharedString::from(format!(
                "outline-subdoc-manage-{}",
                node_id.0
            )))
            .label(manage_lbl)
            .xsmall()
            .outline()
            .on_click(move |_, window, cx| {
                dispatch_manage("master.manage", None, window, cx);
            }),
        )
        .into_any_element()
}

fn render_expanded_subdoc_header(
    entry: &ExpandedSubdocState,
    idx: usize,
    props: &OutlineWorkspaceProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_selected = props.state.selected_subdoc_rel_ids.contains(&entry.rel_id);
    let filename = subdoc_display_filename(&entry.target_path).to_owned();
    let locked_lbl = cat.translate("dialogs.masterDocument.badgeLocked");
    let ro_lbl = cat.translate("dialogs.masterDocument.badgeReadOnly");
    let mod_lbl = cat.translate("dialogs.masterDocument.badgeModified");
    let open_lbl = cat.translate("common.open");
    let on_select = Rc::clone(&props.on_select_subdoc);
    let on_open = Rc::clone(&props.on_open_subdoc);
    let rel_owned = entry.rel_id.clone();
    let target_owned = entry.target_path.clone();

    h_flex()
        .id(("outline-expanded-subdoc-hdr", idx))
        .flex_row_dir(cx)
        .w_full()
        .min_h(px(26.0))
        .items_center()
        .gap_2()
        .px_2p5()
        .py_1()
        .mt_1()
        .rounded_t_sm()
        .border_t_1()
        .border_l_2()
        .border_color(if entry.locked {
            cx.theme().warning
        } else if is_selected {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .bg(if is_selected {
            cx.theme().primary.opacity(0.12)
        } else {
            cx.theme().muted.opacity(0.65)
        })
        .cursor_pointer()
        .on_click(move |ev, window, cx| {
            let (multi, shift) = outline_click_modifiers(ev);
            on_select(rel_owned.clone(), multi, shift, window, cx);
        })
        .child(lucide_15_icon(IconName::FileText).size(px(13.0)))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(filename),
        )
        .when(entry.dirty, |el| {
            el.child(
                div()
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded_full()
                    .bg(cx.theme().primary),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().primary)
                    .child(mod_lbl),
            )
        })
        .when(entry.locked, |el| {
            el.child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(cx.theme().warning.opacity(0.18))
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(lucide_15_icon(IconName::Lock).size(px(11.0)))
                    .child(locked_lbl),
            )
        })
        .when(entry.os_read_only, |el| {
            el.child(
                div()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(cx.theme().secondary)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(ro_lbl),
            )
        })
        .child(div().flex_1())
        .child(
            Button::new(("outline-expanded-subdoc-open", idx))
                .icon(lucide_15_icon(IconName::FolderOpen))
                .label(open_lbl)
                .xsmall()
                .ghost()
                .on_click(move |_, window, cx| {
                    on_open(target_owned.clone(), window, cx);
                }),
        )
        .into_any_element()
}

fn render_expanded_subdoc_footer(
    entry: &ExpandedSubdocState,
    cx: &App,
) -> AnyElement {
    let filename = subdoc_display_filename(&entry.target_path).to_owned();
    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_h(px(18.0))
        .items_center()
        .gap_2()
        .px_2p5()
        .py_0p5()
        .mb_1()
        .border_b_1()
        .border_l_2()
        .border_color(if entry.locked {
            cx.theme().warning.opacity(0.6)
        } else {
            cx.theme().border
        })
        .child(div().flex_1().h(px(1.0)).bg(cx.theme().border))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(filename),
        )
        .into_any_element()
}

fn render_outline_row(
    row: &OutlineRow,
    owning_subdoc: Option<&ExpandedSubdocState>,
    props: &OutlineWorkspaceProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_selected = props.selected_node_id == Some(row.node_id);
    let indent = row_indent_px(row.level);
    let font_px = row_font_size_px(row, props.state.show_text_formatting);
    let level_badge = match row.level {
        Some(lvl) => format!("H{lvl}"),
        None if row.is_table => "TBL".to_owned(),
        None if row.subdoc_target.is_some() => "DOC".to_owned(),
        None => "•".to_owned(),
    };
    let on_select = Rc::clone(&props.on_select_row);
    let node_id = row.node_id;
    let content_elem = render_outline_row_content(row, is_selected, font_px, props, cat, cx);

    let mut row_el = h_flex()
        .id(ElementId::Name(SharedString::from(format!(
            "outline-row-{}",
            row.node_id.0
        ))))
        .flex_row_dir(cx)
        .w_full()
        .min_h(px(26.0))
        .items_center()
        .gap_2()
        .py_1()
        .pr_3()
        .pl(px(12.0 + indent))
        .rounded_sm()
        .border_1()
        .border_color(if is_selected {
            cx.theme().ring
        } else {
            gpui_kit::transparent_black()
        })
        .bg(if is_selected {
            cx.theme().list_active
        } else if owning_subdoc.is_some() {
            cx.theme().muted.opacity(0.25)
        } else {
            gpui_kit::transparent_black()
        });

    if let Some(sub) = owning_subdoc {
        row_el = row_el
            .border_l_2()
            .border_color(if sub.locked {
                cx.theme().warning.opacity(0.75)
            } else {
                cx.theme().primary.opacity(0.45)
            });
    }

    row_el
        .hover(|s| {
            if is_selected {
                s
            } else {
                s.bg(cx.theme().list_hover)
            }
        })
        .on_click(move |_, window, cx| {
            on_select(node_id, window, cx);
        })
        .child(render_outline_twisty(
            row,
            cat,
            &props.on_toggle_collapse,
            cx,
        ))
        .child(
            div()
                .w(px(28.0))
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(level_badge),
        )
        .child(content_elem)
        .into_any_element()
}

/// Renders the contextual Outline toolbar and scrollable editable outline canvas.
#[must_use]
pub fn render_outline_workspace(props: &OutlineWorkspaceProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.session.locale());
    let toolbar = render_outline_toolbar(props, cat, cx);

    let surface_tokens =
        DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), props.session.dark_canvas());
    let mut list = v_flex()
        .id("outline-rows-list")
        .w_full()
        .max_w(px(980.0))
        .mx_auto()
        .my_4()
        .p_5()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(cx.theme().background);

    let expanded = props.session.is_master_expanded();
    let row_owners: Vec<Option<&ExpandedSubdocState>> = props
        .rows
        .iter()
        .map(|row| {
            if expanded {
                props.session.owning_subdoc_for_node(row.node_id)
            } else {
                None
            }
        })
        .collect();

    for (idx, row) in props.rows.iter().enumerate() {
        let cur_owner = row_owners[idx];
        let prev_rel = idx
            .checked_sub(1)
            .and_then(|pi| row_owners[pi].map(|e| e.rel_id.as_str()));
        let next_rel = row_owners
            .get(idx + 1)
            .and_then(|o| o.map(|e| e.rel_id.as_str()));

        if let Some(entry) = cur_owner
            && prev_rel != Some(entry.rel_id.as_str())
        {
            list = list.child(render_expanded_subdoc_header(entry, idx, props, cat, cx));
        }

        list = list.child(render_outline_row(row, cur_owner, props, cat, cx));

        if let Some(entry) = cur_owner
            && next_rel != Some(entry.rel_id.as_str())
        {
            list = list.child(render_expanded_subdoc_footer(entry, cx));
        }
    }

    v_flex()
        .id("outline-workspace")
        .flex_1()
        .w_full()
        .h_full()
        .min_h_0()
        .bg(surface_tokens.workspace_bg)
        .child(toolbar)
        .child(
            div()
                .id("outline-scroll-container")
                .flex_1()
                .w_full()
                .min_h_0()
                .px_4()
                .overflow_y_scrollbar()
                .child(list),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use super::{
        OutlineViewState, build_outline_rows, compute_utf16_text_diff, first_line_display,
    };

    fn make_pkg(body_xml: &str) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:color w:val="2F5496"/><w:sz w:val="32"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open")
            .0
    }

    #[test]
    fn outline_helpers_handle_first_line_diff_nested_collapse_and_tables() {
        let (t1, trunc1) = first_line_display("Short", true);
        assert_eq!(t1, "Short");
        assert!(!trunc1);

        let long_line = "a".repeat(100);
        let (t2, trunc2) = first_line_display(&long_line, true);
        assert!(trunc2);
        assert!(t2.ends_with('…'));
        assert!(t2.chars().count() <= 81);

        let (start, end, ins) = compute_utf16_text_diff("Hello world", "Hello Rocx world");
        assert_eq!((start, end, ins), (6, 6, "Rocx ".to_owned()));

        let pkg = make_pkg(
            r#"
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>H1</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
            <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>H2</w:t></w:r></w:p>
            "#,
        );
        let mut state = OutlineViewState::default();
        let rows = build_outline_rows(&pkg, &state);
        assert_eq!(rows.len(), 3);
        assert!(rows[1].is_table);
        assert!(rows[0].bold);
        assert_eq!(rows[0].color_hex.as_deref(), Some("2F5496"));
        assert!(!rows[2].has_children);

        state.toggle_collapsed(rows[0].node_id);
        let collapsed = build_outline_rows(&pkg, &state);
        assert_eq!(collapsed.len(), 1);
        assert!(collapsed[0].is_collapsed);
        state.set_show_level(Some(12));
        assert_eq!(state.show_level, Some(9));
        state.expand_heading(rows[0].node_id);
        assert!(state.collapsed_headings.is_empty());

        // Emoji / surrogate pair UTF-16 diff & multi-byte truncation.
        let (d_start, d_end, d_ins) = compute_utf16_text_diff("Hi 🎉!", "Hi 🚀!");
        assert_eq!((d_start, d_end, d_ins), (3, 5, "🚀".to_owned()));
        let utf8_long = "é".repeat(90);
        let (trunc_utf8, did_trunc) = first_line_display(&utf8_long, true);
        assert!(did_trunc);
        assert!(trunc_utf8.ends_with('…'));

        // SDT-wrapped heading and nested collapse behavior.
        let sdt_pkg = make_pkg(
            r#"
            <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>SDT H1</w:t></w:r></w:p>
            </w:sdtContent></w:sdt>
            <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Nested H2</w:t></w:r></w:p>
            <w:p><w:r><w:t>Nested Body</w:t></w:r></w:p>
            "#,
        );
        let mut sdt_state = OutlineViewState::default();
        let sdt_rows = build_outline_rows(&sdt_pkg, &sdt_state);
        assert_eq!(sdt_rows.len(), 3);
        sdt_state.collapse_heading(sdt_rows[1].node_id);
        sdt_state.collapse_heading(sdt_rows[0].node_id);
        assert_eq!(build_outline_rows(&sdt_pkg, &sdt_state).len(), 1);
        sdt_state.expand_heading(sdt_rows[0].node_id);
        // Expanding H1 reveals H2 while keeping Nested Body collapsed under H2.
        let after_expand = build_outline_rows(&sdt_pkg, &sdt_state);
        assert_eq!(after_expand.len(), 2);
        assert_eq!(after_expand[1].text, "Nested H2");
        assert!(after_expand[1].is_collapsed);
        sdt_state.clear_collapsed();
        assert!(sdt_state.collapsed_headings.is_empty());
    }

    #[test]
    fn outline_table_row_label_is_localized_and_selection_maps_enclosing_table() {
        use rocx_commands::{DocumentSelection, EditorSession, SessionConfig};
        use rocx_i18n::{Locale, catalog};
        use rocx_layout::CaretPosition;
        use rocx_store::{NodeKind, OoxmlNode, StoryScope};

        let pkg = make_pkg(
            r#"
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Intro</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
            "#,
        );
        let state = OutlineViewState::default();

        for &locale in &Locale::ALL {
            let rows = super::build_outline_rows_localized(&pkg, &state, locale);
            let expected = catalog(locale)
                .format("outline.tableRow", &[("rows", "2"), ("cols", "2")])
                .expect("tableRow format");
            assert_eq!(rows[1].text, expected, "locale {locale:?}");
            assert_eq!(rows[1].full_text, expected, "locale {locale:?}");
        }

        let rows = build_outline_rows(&pkg, &state);
        let tbl_id = rows[1].node_id;
        let body = pkg.main_part().root.children[0].as_element().expect("body");
        let tbl = body.children[1].as_element().expect("tbl");
        let first_cell_para_id = tbl
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::TableRow)
            .and_then(|tr| tr.children.iter().filter_map(OoxmlNode::as_element).next())
            .and_then(|tc| {
                tc.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|p| p.kind == NodeKind::Paragraph)
            })
            .expect("cell para")
            .id;

        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let part_id = session.package().main_part_id().clone();
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: first_cell_para_id,
                    utf16_offset: 0,
                },
            ))
            .expect("select cell para");

        assert_eq!(
            super::resolve_selected_outline_row_id(&session, &rows),
            Some(tbl_id)
        );

        // When the table is hidden under a collapsed parent heading, projection falls back cleanly.
        let mut collapsed_state = OutlineViewState::default();
        collapsed_state.collapse_heading(rows[0].node_id);
        let collapsed_rows = build_outline_rows(session.package(), &collapsed_state);
        assert_eq!(collapsed_rows.len(), 1);
        assert_eq!(
            super::resolve_selected_outline_row_id(&session, &collapsed_rows),
            Some(rows[0].node_id)
        );
    }

    #[test]
    fn outline_view_projects_subdocument_cards_without_fs_io_and_localizes_across_14_locales() {
        use rocx_commands::{EditorSession, SessionConfig};
        use rocx_i18n::{Locale, catalog};
        use rocx_store::{LifecycleOp, TransactionOptions};

        let pkg = make_pkg(
            r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Master Intro</w:t></w:r></w:p>"#,
        );
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        session
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "nonexistent/folder/ch1.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert subdoc without filesystem access");

        let state = OutlineViewState::default();
        let rows = build_outline_rows(session.package(), &state);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[1].subdoc_target.as_deref(),
            Some("nonexistent/folder/ch1.docx")
        );
        assert!(!rows[1].is_table);
        assert!(rows[1].subdoc_rel_id.is_some());

        for &locale in &Locale::ALL {
            let cat = catalog(locale);
            assert!(
                !cat.translate("outline.manageSubdocuments")
                    .trim()
                    .is_empty()
            );
            assert!(!cat.translate("outline.subdocumentBadge").trim().is_empty());
        }
    }

    #[test]
    fn outline_view_collects_wrapped_mixed_and_bare_subdocs_and_computes_master_toolbar_caps() {
        use rocx_commands::{CommandRequest, DocumentSelection, EditorSession, SessionConfig};
        use rocx_contracts::CommandId;
        use rocx_layout::CaretPosition;
        use rocx_store::{REL_TYPE_SUBDOCUMENT, RELS_NS, StoryScope};
        use serde_json::json;

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId10" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch1.docx" TargetMode="External"/>
                <Relationship Id="rId11" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch2.docx" TargetMode="External"/>
                <Relationship Id="rId12" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch3.docx" TargetMode="External"/>
            </Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Master Intro</w:t></w:r></w:p>
                <w:p><w:subDoc r:id="rId10"/></w:p>
                <w:p><w:r><w:t>Mixed Label</w:t></w:r><w:subDoc r:id="rId11"/></w:p>
                <w:subDoc r:id="rId12"/>
                <w:sectPr/>
            </w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;

        let mut state = OutlineViewState::default();
        let rows = build_outline_rows(&pkg, &state);
        // Intro, wrapped ch1 (no empty para row), Mixed Label para + ch2 card, bare ch3 card = 5 rows.
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].text, "Master Intro");
        assert_eq!(rows[1].subdoc_target.as_deref(), Some("ch1.docx"));
        assert_eq!(rows[2].text, "Mixed Label");
        assert_eq!(rows[3].subdoc_target.as_deref(), Some("ch2.docx"));
        assert_eq!(rows[4].subdoc_target.as_deref(), Some("ch3.docx"));

        // Multi-select with Ctrl and Shift.
        let ordered = vec!["rId10".to_owned(), "rId11".to_owned(), "rId12".to_owned()];
        state.toggle_master_document_tools();
        assert!(state.show_master_document_tools);
        state.select_subdoc("rId10", false, false, &ordered);
        state.select_subdoc("rId11", false, true, &ordered);
        assert_eq!(state.selected_subdoc_rel_ids.len(), 2);

        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let caps = super::compute_outline_master_toolbar_caps(
            &session,
            &state,
            &rows,
            Some(rows[0].node_id),
        );
        assert!(!caps.expanded);
        assert!(caps.can_expand_collapse);
        assert!(caps.can_create);
        assert_eq!(caps.create_start_block_id, Some(rows[0].node_id));
        assert!(caps.can_insert);
        assert_eq!(caps.insert_after_block_id, Some(rows[0].node_id));
        assert!(caps.can_merge);
        assert_eq!(caps.merge_rel_ids, vec!["rId10", "rId11"]);
        assert!(!caps.can_split);
        assert!(caps.can_toggle_lock);

        // Selecting non-adjacent subdocs (rId10 + rId12) disables Merge.
        state.select_subdoc("rId10", false, false, &ordered);
        state.select_subdoc("rId12", true, false, &ordered);
        let caps_non_adj = super::compute_outline_master_toolbar_caps(
            &session,
            &state,
            &rows,
            Some(rows[0].node_id),
        );
        assert!(!caps_non_adj.can_merge);

        // Locking rId10 disables Unlink and Merge.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("master.setSubDocumentLock").unwrap(),
                json!({ "relId": "rId10", "locked": true }),
            ))
            .unwrap();
        state.select_subdoc("rId10", false, false, &ordered);
        state.select_subdoc("rId11", false, true, &ordered);
        let caps_locked = super::compute_outline_master_toolbar_caps(
            &session,
            &state,
            &rows,
            Some(rows[1].node_id),
        );
        assert!(caps_locked.active_locked);
        assert!(!caps_locked.can_unlink);
        assert!(!caps_locked.can_merge);

        // Enclosing <w:p> caret maps back to wrapped subdoc card in resolve_selected_outline_row_id.
        let body_paras = session.store().body().index().paragraphs().to_vec();
        let part_id = session.package().main_part_id().clone();
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: body_paras[1],
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        assert_eq!(
            super::resolve_selected_outline_row_id(&session, &rows),
            Some(rows[1].node_id)
        );
    }

    #[test]
    fn outline_view_master_split_capability_checks_interior_unlocked_subdoc_blocks() {
        use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
        use rocx_contracts::CommandId;
        use serde_json::json;

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("rocx_outline_split_{}_{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ch1 = dir.join("ch1.docx");
        let master = dir.join("book.docx");

        let mut ch_s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        ch_s.execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Part 1" }),
        ))
        .unwrap();
        ch_s.execute_command(CommandRequest::new(
            CommandId::new("edit.splitParagraph").unwrap(),
            json!({}),
        ))
        .unwrap();
        ch_s.execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Part 2" }),
        ))
        .unwrap();
        std::fs::write(&ch1, ch_s.package().to_bytes().unwrap()).unwrap();

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("file.saveAs").unwrap(),
                json!({ "path": master.to_string_lossy() }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("master.insertSubDocument").unwrap(),
                json!({ "targetPath": "ch1.docx" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("master.expandSubDocuments").unwrap(),
                json!({}),
            ))
            .unwrap();

        let state = OutlineViewState::default();
        let rows = build_outline_rows(session.package(), &state);
        let entry = &session.master_expansion_state().entries[0];
        let first_block = entry.owned_block_ids[0];
        let second_block = entry.owned_block_ids[1];

        let caps_first =
            super::compute_outline_master_toolbar_caps(&session, &state, &rows, Some(first_block));
        assert!(caps_first.expanded);
        assert!(!caps_first.can_split);
        assert!(!caps_first.can_create);

        let caps_second = super::compute_outline_master_toolbar_caps(
            &session,
            &state,
            &rows,
            Some(second_block),
        );
        assert!(caps_second.can_split);
        assert_eq!(caps_second.split_node_id, Some(second_block));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
