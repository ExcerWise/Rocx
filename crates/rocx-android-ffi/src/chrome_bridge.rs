//! Android Ribbon / Classic Menus & Toolbars / QAT projections, slot dispatch, localization,
//! 8 side-pane JSON snapshots, and TalkBack virtual accessibility tree projection.

use std::collections::{BTreeMap, BTreeSet};

use rocx_commands::{
    CLASSIC_MENUS, CLASSIC_TOOLBARS, ChromeMode, ClassicMenuItem, CommandRequest, CustomKeymap,
    DEFAULT_QAT_SLOTS, EditorSession, EffectiveShortcutEntry, KeyPlatform, RIBBON_TABS,
    SlotDispatchKind, SlotShape, context_is_active, execute_slot, format_chord,
    list_effective_shortcuts, sanitize_qat_slots, shortcut_action_id, slot_descriptor, slot_state,
};
use rocx_contracts::{CommandId, MarkupViewMode, NodeId, RevisionKind};
use rocx_i18n::{Catalog, Locale, TextDirection, catalog};
use rocx_layout::{
    BlockBox, CropRectFraction, DocumentLayout, InlineSpacerKind, PageLayout, ParagraphBox,
    PositionedRun, PositionedRunKind, TableBox,
};
use rocx_review::{CommentService, RevisionInventory};
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    MAX_STYLE_CHAIN_DEPTH, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, StoryScope,
    StyleDefinition, StyleKind, XmlNamespace, list_styles, read_drawing_decorative,
};
use serde_json::{Value, json};

use crate::error::AndroidFfiError;

const MAX_CLASSIC_SUBMENU_DEPTH: usize = 8;
const MAX_A11Y_WALK_DEPTH: usize = 256;
const ASVG_NS: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";

/// Live toolbar/ribbon/menu control descriptor and evaluated state for Android chrome rendering.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidChromeSlot {
    /// Stable slot identifier (for example `"text.bold"`).
    pub id: String,
    /// Localized accessible label for the control.
    pub label: String,
    /// `true` when the control can currently be invoked.
    pub enabled: bool,
    /// `true` when the control represents an active toggle/choice state.
    pub checked: bool,
    /// Visual widget shape (`"icon"`, `"stepper"`, `"dropdown"`, or `"color_split"`).
    pub shape: String,
    /// Dispatch mechanism (`"command"`, `"value"`, `"save"`, `"load"`, `"export"`, `"dialog"`, `"mode_toggle"`).
    pub dispatch_kind: String,
    /// Optional formatted keyboard shortcut label (for example `"Ctrl+B"`).
    pub shortcut: Option<String>,
}

/// One labeled group inside a Modern Ribbon tab.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidRibbonGroup {
    /// Stable group identifier.
    pub id: String,
    /// Localized group caption.
    pub label: String,
    /// Ordered slots rendered inside this group.
    pub slots: Vec<AndroidChromeSlot>,
}

/// One tab inside the Modern Ribbon projection.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidRibbonTab {
    /// Stable tab identifier.
    pub id: String,
    /// Localized tab header label.
    pub label: String,
    /// `true` when this tab is contextual (Table, Picture, HeaderFooter, Equation, Shape).
    pub contextual: bool,
    /// `true` when this tab should currently be visible for the active selection/story.
    pub visible: bool,
    /// Ordered ribbon groups in this tab.
    pub groups: Vec<AndroidRibbonGroup>,
}

/// One item or separator inside a Classic Word dropdown menu.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidClassicMenuEntry {
    /// `true` when this entry is a visual divider rule (`slot` is `None`).
    pub is_separator: bool,
    /// Projected slot entry when `is_separator` is `false`.
    pub slot: Option<AndroidChromeSlot>,
}

/// One top-level Classic Word menu bar dropdown.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidClassicMenu {
    /// Stable menu identifier.
    pub id: String,
    /// Localized menu label.
    pub label: String,
    /// Ordered dropdown entries and separators.
    pub items: Vec<AndroidClassicMenuEntry>,
}

/// One Classic Word compact icon toolbar (`Standard`, `Formatting`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidClassicToolbar {
    /// Stable toolbar identifier.
    pub id: String,
    /// Localized toolbar name.
    pub label: String,
    /// Ordered toolbar slots.
    pub slots: Vec<AndroidChromeSlot>,
}

mod table_settings_pane;
pub(crate) use self::table_settings_pane::{
    accessibility_tree_json, classic_menus_projection, classic_toolbars_projection,
    execute_slot_action, qat_slots_projection, ribbon_projection, set_locale,
    side_pane_snapshot_json, translate_key,
};
use self::table_settings_pane::{find_wml_child, resolve_style_chain};

mod inspect_drawing_el;
use self::inspect_drawing_el::{
    collect_drawing_attrs, collect_grid_widths, extract_drawing_alt, find_enclosing_table_for_para,
    is_list_paragraph, markup_mode_str, rect_json, resolve_col_index, revision_kind_str,
    slice_run_text, style_heading_level,
};

#[derive(Default)]
struct DrawingAttrs {
    width_emu: Option<i64>,
    height_emu: Option<i64>,
    is_anchor: bool,
    behind_doc: bool,
    wrap_style: Option<&'static str>,
    rotation_60k: i32,
    flip_h: bool,
    flip_v: bool,
    opacity_pct: Option<i32>,
    crop: CropRectFraction,
    alt_text: Option<String>,
}

struct A11yJsonCollector<'a> {
    session: &'a EditorSession,
    toc_headings: BTreeMap<NodeId, u8>,
    styles_by_id: BTreeMap<String, StyleDefinition>,
    next_id: u64,
}

impl<'a> A11yJsonCollector<'a> {
    fn new(session: &'a EditorSession, layout: &DocumentLayout) -> Self {
        let mut toc_headings = BTreeMap::new();
        for entry in layout.toc_entries.iter() {
            if entry.tc_identifier.is_none() && (1..=9).contains(&entry.level) {
                toc_headings
                    .entry(entry.target_paragraph_id)
                    .or_insert_with(|| entry.level.clamp(1, 6));
            }
        }
        let styles_by_id = list_styles(session.package())
            .into_iter()
            .map(|def| (def.style_id.clone(), def))
            .collect();
        Self {
            session,
            toc_headings,
            styles_by_id,
            next_id: 1,
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn collect_page(&mut self, page: &PageLayout) -> Vec<Value> {
        let mut out = Vec::new();
        for hf in page.headers.iter() {
            out.extend(self.collect_blocks(&hf.blocks));
        }
        for col in page.columns.iter() {
            out.extend(self.collect_blocks(&col.blocks));
        }
        out.extend(self.collect_blocks(&page.footnotes));
        out.extend(self.collect_blocks(&page.endnotes));
        for hf in page.footers.iter() {
            out.extend(self.collect_blocks(&hf.blocks));
        }
        out
    }

    fn collect_blocks(&mut self, blocks: &[BlockBox]) -> Vec<Value> {
        let mut out = Vec::new();
        for block in blocks {
            match block {
                BlockBox::Paragraph(para) => {
                    if let Some(node) = self.collect_paragraph(para) {
                        out.push(node);
                    }
                }
                BlockBox::Table(table) => out.push(self.collect_table(table)),
                BlockBox::SubDocument(_) => {}
            }
        }
        out
    }

    fn collect_paragraph(&mut self, para: &ParagraphBox) -> Option<Value> {
        let part = self.session.package().part(&para.part_id)?;
        let elem = find_element_in_part(part, para.paragraph_id)?;
        let text = self.session.project_paragraph_text(elem);
        let bounds = rect_json(para.rect);

        if let Some(level) = self.heading_level(para, elem) {
            return Some(json!({
                "id": self.alloc_id(),
                "role": "heading",
                "level": level,
                "paragraphId": para.paragraph_id.0,
                "text": text,
                "boundsPt": bounds,
                "children": [],
            }));
        }

        let mut children = self.collect_links(para, &text);
        children.extend(self.collect_inline_images(part, para));
        let role = if is_list_paragraph(para, elem) {
            "list_item"
        } else {
            "paragraph"
        };
        Some(json!({
            "id": self.alloc_id(),
            "role": role,
            "paragraphId": para.paragraph_id.0,
            "text": text,
            "boundsPt": bounds,
            "children": children,
        }))
    }

    fn collect_table(&mut self, table: &TableBox) -> Value {
        let mut row_nodes = Vec::with_capacity(table.rows.len());
        let mut max_cols = 0usize;
        for (row_idx, row) in table.rows.iter().enumerate() {
            let mut cell_nodes = Vec::with_capacity(row.cells.len());
            for cell in row.cells.iter() {
                let col_span = cell.grid_span.max(1);
                max_cols = max_cols.max(cell.col_index.saturating_add(col_span));
                let children = self.collect_blocks(&cell.blocks);
                cell_nodes.push(json!({
                    "id": self.alloc_id(),
                    "role": "cell",
                    "rowIndex": row_idx,
                    "colIndex": cell.col_index,
                    "rowSpan": cell.row_span.max(1),
                    "colSpan": col_span,
                    "boundsPt": rect_json(cell.rect),
                    "children": children,
                }));
            }
            row_nodes.push(json!({
                "id": self.alloc_id(),
                "role": "row",
                "rowIndex": row_idx,
                "boundsPt": rect_json(row.rect),
                "children": cell_nodes,
            }));
        }
        json!({
            "id": self.alloc_id(),
            "role": "table",
            "rowCount": row_nodes.len(),
            "colCount": max_cols,
            "boundsPt": rect_json(table.rect),
            "children": row_nodes,
        })
    }

    fn collect_links(&mut self, para: &ParagraphBox, utf8_text: &str) -> Vec<Value> {
        let mut out = Vec::new();
        for line in para.lines.iter() {
            for run in line.runs.iter() {
                if run.kind == PositionedRunKind::Hidden || run.width_pt <= 0.0 {
                    continue;
                }
                let Some(url) = run.hyperlink_target.as_deref() else {
                    continue;
                };
                let label = slice_run_text(run, utf8_text);
                let rect = rocx_paint_ir::kurbo::Rect::new(
                    run.x_pt,
                    run.baseline_y_pt - run.ascent_pt,
                    run.x_pt + run.width_pt,
                    run.baseline_y_pt + run.descent_pt,
                );
                out.push(json!({
                    "id": self.alloc_id(),
                    "role": "link",
                    "text": if label.is_empty() { url.to_owned() } else { label },
                    "url": url,
                    "boundsPt": rect_json(rect),
                    "children": [],
                }));
            }
        }
        out
    }

    fn collect_inline_images(
        &mut self,
        part: &rocx_store::OoxmlPart,
        para: &ParagraphBox,
    ) -> Vec<Value> {
        let mut out = Vec::new();
        for line in para.lines.iter() {
            for spacer in line.spacers.iter() {
                if let InlineSpacerKind::InlineDrawing(Some(drawing)) = &spacer.kind
                    && let Some(elem) = find_element_in_part(part, drawing.node_id)
                    && !read_drawing_decorative(elem)
                {
                    let alt = extract_drawing_alt(elem).unwrap_or_default();
                    out.push(json!({
                        "id": self.alloc_id(),
                        "role": "image",
                        "text": alt,
                        "boundsPt": rect_json(drawing.rect),
                        "children": [],
                    }));
                }
            }
        }
        out
    }

    fn heading_level(&self, para: &ParagraphBox, elem: &OoxmlElement) -> Option<u8> {
        if let Some(&lvl) = self.toc_headings.get(&para.paragraph_id) {
            return Some(lvl);
        }
        if let Some(ppr) = find_wml_child(elem, "pPr")
            && let Some(ol) = find_wml_child(ppr, "outlineLvl")
            && let Some(val) = ol.wml_attr("val").and_then(|s| s.trim().parse::<u8>().ok())
            && val < 9
        {
            return Some((val + 1).clamp(1, 6));
        }
        para.style_id
            .as_deref()
            .and_then(|sid| style_heading_level(&self.styles_by_id, sid))
    }
}

#[cfg(test)]
mod tests;
