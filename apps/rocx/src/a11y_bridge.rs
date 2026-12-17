#![forbid(unsafe_code)]

//! AccessKit accessibility projection emitting structural document roles
//! (`Heading`, `List`, `ListItem`, `Table`, `Row`, `Cell`, `Paragraph`, `Link`, `Image`, `TextRun`),
//! live-region announcements (`Status`, `Alert`), and `TextSelection` for visible document pages.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::Hash;

use accesskit::{Action, Live, Node, NodeId as AccessKitNodeId, Role, TextPosition, TextSelection};
use gpui_kit::{
    A11ySubtreeBuilder, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Position, Style, Window, point, px, size,
};
use rocx_commands::EditorSession;
use rocx_contracts::{DocumentViewMode, NodeId, PartId};
use rocx_i18n::{Locale, catalog};
use rocx_layout::{
    AnchorPlacement, BlockBox, CaretPosition, DocumentLayout, InlineSpacerKind, PageLayout,
    ParagraphBox, PositionedRun, PositionedRunKind, TableBox,
};
use rocx_recovery::DocumentId;
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    MAX_STYLE_CHAIN_DEPTH, OoxmlElement, OoxmlNode, StyleDefinition, XmlNamespace, list_styles,
    read_drawing_decorative,
};

use crate::chrome_router::HostChromeRouter;
use crate::state::DesktopChromeState;
use crate::ui::canvas::DocumentViewportGeometry;

const MAX_LIVE_QUEUE_LEN: usize = 16;

/// Projected visible paragraph run summary for AccessKit `Role::TextRun`.
#[derive(Debug, Clone, PartialEq)]
pub struct A11yTextRunSummary {
    /// Zero-based page index containing this paragraph fragment.
    pub page_index: usize,
    /// Paragraph canonical `NodeId`.
    pub paragraph_id: NodeId,
    /// Owning OPC part.
    pub part_id: PartId,
    /// Markup-projected UTF-8 paragraph text aligned with the active view mode and filter.
    pub utf8_text: String,
    /// Paragraph UTF-16 code-unit length.
    pub utf16_len: u32,
    /// UTF-8 byte lengths per Unicode scalar character (`sum == utf8_text.len()`).
    pub character_lengths: Vec<u8>,
    /// Screen-space bounding box in logical GPUI pixels, if mapped.
    pub bounds_px: Option<Bounds<Pixels>>,
}

/// Clickable hyperlink child inside an accessible paragraph.
#[derive(Debug, Clone, PartialEq)]
pub struct A11yLinkSummary {
    pub label: String,
    pub url: String,
    pub bounds_px: Option<Bounds<Pixels>>,
}

/// Image child inside an accessible paragraph (decorative images carry `decorative = true` and are omitted).
#[derive(Debug, Clone, PartialEq)]
pub struct A11yImageSummary {
    pub alt_text: String,
    pub decorative: bool,
    pub bounds_px: Option<Bounds<Pixels>>,
}

/// Single list item inside [`A11yBlockNode::List`].
#[derive(Debug, Clone, PartialEq)]
pub struct A11yListItem {
    pub run_index: usize,
    pub bounds_px: Option<Bounds<Pixels>>,
}

/// Single cell inside [`A11yTableRow`].
#[derive(Debug, Clone, PartialEq)]
pub struct A11yTableCell {
    pub row_index: usize,
    pub col_index: usize,
    pub row_span: usize,
    pub col_span: usize,
    pub bounds_px: Option<Bounds<Pixels>>,
    pub blocks: Vec<A11yBlockNode>,
}

/// Single row inside [`A11yBlockNode::Table`].
#[derive(Debug, Clone, PartialEq)]
pub struct A11yTableRow {
    pub row_index: usize,
    pub bounds_px: Option<Bounds<Pixels>>,
    pub cells: Vec<A11yTableCell>,
}

/// Logical document structure node emitted under the canvas AccessKit root.
#[derive(Debug, Clone, PartialEq)]
pub enum A11yBlockNode {
    Heading {
        level: u8,
        run_index: usize,
    },
    List {
        items: Vec<A11yListItem>,
    },
    Table {
        row_count: usize,
        col_count: usize,
        rows: Vec<A11yTableRow>,
    },
    Paragraph {
        run_index: usize,
        links: Vec<A11yLinkSummary>,
        images: Vec<A11yImageSummary>,
    },
}

/// Active selection endpoints resolved into [`A11yDocumentSnapshot::runs`] scalar indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct A11yTextSelectionSummary {
    pub anchor_run_index: usize,
    pub anchor_char_index: usize,
    pub focus_run_index: usize,
    pub focus_char_index: usize,
}

/// Snapshot of visible AccessKit structural nodes, leaf text runs, and parent text selection.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct A11yDocumentSnapshot {
    pub runs: Vec<A11yTextRunSummary>,
    pub blocks: Vec<A11yBlockNode>,
    pub selection: Option<A11yTextSelectionSummary>,
}

mod canvas_a11y_children;
pub use self::canvas_a11y_children::{
    build_a11y_document_snapshot, build_toggle_slot_announcement, emit_canvas_a11y_children,
    emit_canvas_a11y_children_into, format_find_count_announcement, format_toggle_announcement,
    format_view_mode_announcement, toggle_announcement_slot_spec, toggle_feature_label_key,
};
use self::canvas_a11y_children::{
    element_contains_node_id, extract_direct_outline_level, extract_drawing_alt_or_name,
    extract_run_link_text, paragraph_list_group_key, resolve_style_heading_level,
    translate_block_node, translate_bounds, union_bounds_opt,
};

impl A11yDocumentSnapshot {
    /// Shifts all cached screen bounds in place by `(dx, dy)` logical pixels after viewport scroll.
    pub fn translate_by(&mut self, dx: f32, dy: f32) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        let pdx = px(dx);
        let pdy = px(dy);
        for run in &mut self.runs {
            translate_bounds(&mut run.bounds_px, pdx, pdy);
        }
        for block in &mut self.blocks {
            translate_block_node(block, pdx, pdy);
        }
    }
}

/// Trait abstracting [`A11ySubtreeBuilder`] so structural AccessKit emission can be verified directly in tests.
pub trait A11ySubtreeSink {
    fn synthetic_node_id(&self, key: (&'static str, usize)) -> AccessKitNodeId;
    fn push_child(&mut self, id: AccessKitNodeId, node: Node) -> bool;
    fn parent_node(&mut self) -> &mut Node;
}

impl A11ySubtreeSink for A11ySubtreeBuilder<'_> {
    fn synthetic_node_id(&self, key: (&'static str, usize)) -> AccessKitNodeId {
        A11ySubtreeBuilder::synthetic_node_id(self, key)
    }

    fn push_child(&mut self, id: AccessKitNodeId, node: Node) -> bool {
        A11ySubtreeBuilder::push_child(self, id, node)
    }

    fn parent_node(&mut self) -> &mut Node {
        A11ySubtreeBuilder::parent_node(self)
    }
}

#[cfg(test)]
pub(crate) struct MockA11ySubtreeSink {
    pub parent_id: AccessKitNodeId,
    pub parent: Node,
    pub nodes: Vec<(AccessKitNodeId, Node)>,
    seen_ids: BTreeSet<AccessKitNodeId>,
}

#[cfg(test)]
impl MockA11ySubtreeSink {
    pub(crate) fn new(parent_id: AccessKitNodeId, role: Role) -> Self {
        Self {
            parent_id,
            parent: Node::new(role),
            nodes: Vec::new(),
            seen_ids: BTreeSet::new(),
        }
    }
}

#[cfg(test)]
impl A11ySubtreeSink for MockA11ySubtreeSink {
    fn synthetic_node_id(&self, key: (&'static str, usize)) -> AccessKitNodeId {
        use std::hash::Hasher as _;

        let mut hasher = std::hash::DefaultHasher::default();
        self.parent_id.0.hash(&mut hasher);
        key.hash(&mut hasher);
        AccessKitNodeId(hasher.finish())
    }

    fn push_child(&mut self, id: AccessKitNodeId, node: Node) -> bool {
        if !self.seen_ids.insert(id) {
            return false;
        }
        // Mirror GPUI's `A11yNodeBuilder::push_leaf`: appends every pushed node to `parent_node()`.
        self.parent.push_child(id);
        self.nodes.push((id, node));
        true
    }

    fn parent_node(&mut self) -> &mut Node {
        &mut self.parent
    }
}

/// Politeness level for AccessKit live-region announcements.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum A11yLivePriority {
    Polite = 0,
    Assertive = 1,
}

impl A11yLivePriority {
    #[must_use]
    pub const fn to_accesskit_live(self) -> Live {
        match self {
            Self::Polite => Live::Polite,
            Self::Assertive => Live::Assertive,
        }
    }

    #[must_use]
    pub const fn to_accesskit_role(self) -> Role {
        match self {
            Self::Polite => Role::Status,
            Self::Assertive => Role::Alert,
        }
    }
}

/// Single queued live-region announcement with monotonic sequence number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct A11yLiveAnnouncement {
    pub priority: A11yLivePriority,
    pub text: String,
    pub sequence: u64,
}

#[derive(Debug, Clone, Default)]
struct LiveChannel {
    last_text: Option<String>,
    queue: VecDeque<A11yLiveAnnouncement>,
}

/// Deduplicated monotonic sequence queue routing polite status updates and assertive alerts.
#[derive(Debug, Clone, Default)]
pub struct A11yLiveAnnouncer {
    sequence: u64,
    polite: LiveChannel,
    assertive: LiveChannel,
}

impl A11yLiveAnnouncer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    /// Enqueues a non-empty announcement if it differs from the previous consecutive message
    /// on the same `priority` channel, returning the new monotonic sequence ID.
    pub fn announce(&mut self, priority: A11yLivePriority, text: impl AsRef<str>) -> Option<u64> {
        let trimmed = text.as_ref().trim();
        if trimmed.is_empty() {
            return None;
        }
        let prev_matches = match priority {
            A11yLivePriority::Polite => self.polite.last_text.as_deref() == Some(trimmed),
            A11yLivePriority::Assertive => self.assertive.last_text.as_deref() == Some(trimmed),
        };
        if prev_matches {
            return None;
        }
        self.sequence = self.sequence.saturating_add(1);
        let entry = A11yLiveAnnouncement {
            priority,
            text: trimmed.to_owned(),
            sequence: self.sequence,
        };
        let channel = match priority {
            A11yLivePriority::Polite => &mut self.polite,
            A11yLivePriority::Assertive => &mut self.assertive,
        };
        channel.last_text = Some(trimmed.to_owned());
        if channel.queue.len() >= MAX_LIVE_QUEUE_LEN {
            channel.queue.pop_front();
        }
        channel.queue.push_back(entry);
        Some(self.sequence)
    }

    #[must_use]
    pub fn active_text(&self, priority: A11yLivePriority) -> Option<&str> {
        let channel = match priority {
            A11yLivePriority::Polite => &self.polite,
            A11yLivePriority::Assertive => &self.assertive,
        };
        channel.queue.back().map(|item| item.text.as_str())
    }

    #[must_use]
    pub fn recent_announcements(
        &self,
        priority: A11yLivePriority,
    ) -> &VecDeque<A11yLiveAnnouncement> {
        match priority {
            A11yLivePriority::Polite => &self.polite.queue,
            A11yLivePriority::Assertive => &self.assertive.queue,
        }
    }
}

/// Visually hidden GPUI element projecting a live region (`Role::Status` / `Role::Alert`) into AccessKit.
pub struct A11yLiveRegionElement {
    priority: A11yLivePriority,
    text: String,
}

impl A11yLiveRegionElement {
    #[must_use]
    pub fn new(priority: A11yLivePriority, text: impl Into<String>) -> Self {
        Self {
            priority,
            text: text.into(),
        }
    }
}

impl IntoElement for A11yLiveRegionElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for A11yLiveRegionElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        let name = match self.priority {
            A11yLivePriority::Polite => "rocx-a11y-live-polite",
            A11yLivePriority::Assertive => "rocx-a11y-live-assertive",
        };
        Some(ElementId::Name(name.into()))
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn a11y_role(&self) -> Option<Role> {
        Some(self.priority.to_accesskit_role())
    }

    fn write_a11y_info(&self, node: &mut Node) {
        node.set_live(self.priority.to_accesskit_live());
        node.set_live_atomic();
        if !self.text.is_empty() {
            node.set_label(self.text.clone());
        }
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = Style {
            position: Position::Absolute,
            size: size(px(0.0).into(), px(0.0).into()),
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}

/// Snapshot of workspace state monitored for live-region announcements without redundant spam.
pub struct WorkspaceA11yObservation<'a> {
    pub doc_id: &'a DocumentId,
    pub locale: Locale,
    pub view_mode: DocumentViewMode,
    pub full_screen: bool,
    pub track_revisions: bool,
    pub banners: &'a [(u8, String)],
    pub status_banner: Option<&'a str>,
    pub find_dialog_status: Option<&'a str>,
    pub find_dialog_error: Option<&'a str>,
    pub nav_find: Option<(&'a str, usize, usize)>,
}

/// Tracks previous workspace state across frames so only meaningful changes announce.
#[derive(Debug, Default)]
pub struct WorkspaceA11yAnnouncementTracker {
    doc_id: Option<DocumentId>,
    last_banners: BTreeMap<u8, String>,
    last_status_banner: Option<String>,
    last_view_mode: Option<DocumentViewMode>,
    last_full_screen: Option<bool>,
    last_track_revisions: Option<bool>,
    last_find_dialog_status: Option<String>,
    last_find_dialog_error: Option<String>,
    last_nav_find: Option<(String, usize, usize)>,
}

impl WorkspaceA11yAnnouncementTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sync(&mut self, obs: &WorkspaceA11yObservation<'_>, announcer: &mut A11yLiveAnnouncer) {
        if self.doc_id.as_ref() != Some(obs.doc_id) {
            self.doc_id = Some(obs.doc_id.clone());
            self.last_banners.clear();
            self.last_status_banner = None;
            self.last_view_mode = Some(obs.view_mode);
            self.last_full_screen = Some(obs.full_screen);
            self.last_track_revisions = Some(obs.track_revisions);
            self.last_find_dialog_status = None;
            self.last_find_dialog_error = None;
            self.last_nav_find = None;
        }
        self.sync_banners(obs.banners, announcer);
        self.sync_status_and_errors(obs, announcer);
        self.sync_modes_and_tracking(obs, announcer);
        self.sync_find_counts(obs, announcer);
    }

    fn sync_banners(&mut self, banners: &[(u8, String)], announcer: &mut A11yLiveAnnouncer) {
        let mut current = BTreeMap::new();
        for (kind, msg) in banners {
            current.insert(*kind, msg.clone());
            if self.last_banners.get(kind) != Some(msg) {
                announcer.announce(A11yLivePriority::Assertive, msg);
            }
        }
        self.last_banners = current;
    }

    fn sync_status_and_errors(
        &mut self,
        obs: &WorkspaceA11yObservation<'_>,
        announcer: &mut A11yLiveAnnouncer,
    ) {
        if let Some(msg) = obs.status_banner
            && self.last_status_banner.as_deref() != Some(msg)
        {
            announcer.announce(A11yLivePriority::Assertive, msg);
        }
        self.last_status_banner = obs.status_banner.map(ToOwned::to_owned);

        if let Some(err) = obs.find_dialog_error
            && self.last_find_dialog_error.as_deref() != Some(err)
        {
            announcer.announce(A11yLivePriority::Assertive, err);
        }
        self.last_find_dialog_error = obs.find_dialog_error.map(ToOwned::to_owned);
    }

    fn sync_modes_and_tracking(
        &mut self,
        obs: &WorkspaceA11yObservation<'_>,
        announcer: &mut A11yLiveAnnouncer,
    ) {
        if self
            .last_view_mode
            .is_some_and(|prev| prev != obs.view_mode)
        {
            let msg = format_view_mode_announcement(obs.locale, obs.view_mode);
            announcer.announce(A11yLivePriority::Polite, msg);
        }
        self.last_view_mode = Some(obs.view_mode);

        if self
            .last_full_screen
            .is_some_and(|prev| prev != obs.full_screen)
        {
            let msg = format_toggle_announcement(obs.locale, "view.fullScreen", obs.full_screen);
            announcer.announce(A11yLivePriority::Polite, msg);
        }
        self.last_full_screen = Some(obs.full_screen);

        if self
            .last_track_revisions
            .is_some_and(|prev| prev != obs.track_revisions)
        {
            let msg =
                format_toggle_announcement(obs.locale, "review.trackChanges", obs.track_revisions);
            announcer.announce(A11yLivePriority::Polite, msg);
        }
        self.last_track_revisions = Some(obs.track_revisions);
    }

    fn sync_find_counts(
        &mut self,
        obs: &WorkspaceA11yObservation<'_>,
        announcer: &mut A11yLiveAnnouncer,
    ) {
        if let Some(status) = obs.find_dialog_status
            && self.last_find_dialog_status.as_deref() != Some(status)
        {
            announcer.announce(A11yLivePriority::Polite, status);
        }
        self.last_find_dialog_status = obs.find_dialog_status.map(ToOwned::to_owned);

        if let Some((query, active_idx, total)) = obs.nav_find {
            let key = (query.to_owned(), active_idx, total);
            if self.last_nav_find.as_ref() != Some(&key) {
                let msg = format_find_count_announcement(obs.locale, active_idx, total);
                announcer.announce(A11yLivePriority::Polite, msg);
                self.last_nav_find = Some(key);
            }
        } else {
            self.last_nav_find = None;
        }
    }
}

struct ProjectionViewport<'a> {
    geometry: Option<&'a DocumentViewportGeometry>,
    origin_px: (f64, f64),
}

struct SnapshotCollector<'a> {
    session: &'a EditorSession,
    viewport: ProjectionViewport<'a>,
    toc_headings: BTreeMap<NodeId, u8>,
    styles_by_id: BTreeMap<String, StyleDefinition>,
    runs: Vec<A11yTextRunSummary>,
}

impl<'a> SnapshotCollector<'a> {
    fn new(
        session: &'a EditorSession,
        layout: &DocumentLayout,
        viewport: ProjectionViewport<'a>,
    ) -> Self {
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
            viewport,
            toc_headings,
            styles_by_id,
            runs: Vec::new(),
        }
    }

    fn map_rect(&self, page_index: usize, rect: kurbo::Rect) -> Option<Bounds<Pixels>> {
        let geom = self.viewport.geometry?;
        let page = geom.page_screen_rect(page_index)?;
        let x0 = self.viewport.origin_px.0 + page.screen_x_px + rect.x0 * geom.zoom;
        let y0 = self.viewport.origin_px.1
            + page.screen_y_px
            + (rect.y0 - page.visible_y_min_pt) * geom.zoom;
        let w = (rect.width() * geom.zoom).max(1.0);
        let h = (rect.height() * geom.zoom).max(1.0);
        Some(Bounds {
            origin: point(px(x0 as f32), px(y0 as f32)),
            size: size(px(w as f32), px(h as f32)),
        })
    }

    fn heading_level(&self, para: &ParagraphBox, elem: &OoxmlElement) -> Option<u8> {
        if let Some(&lvl) = self.toc_headings.get(&para.paragraph_id) {
            return Some(lvl);
        }
        if let Some(lvl) = extract_direct_outline_level(elem) {
            return Some(lvl);
        }
        para.style_id
            .as_deref()
            .and_then(|sid| resolve_style_heading_level(&self.styles_by_id, sid))
    }

    fn collect_page(&mut self, page: &PageLayout) -> Vec<A11yBlockNode> {
        let mut out = Vec::new();
        for hf in page.headers.iter() {
            out.extend(self.collect_blocks(page, &hf.blocks));
        }
        for col in page.columns.iter() {
            out.extend(self.collect_blocks(page, &col.blocks));
        }
        out.extend(self.collect_blocks(page, &page.footnotes));
        out.extend(self.collect_blocks(page, &page.endnotes));
        for hf in page.footers.iter() {
            out.extend(self.collect_blocks(page, &hf.blocks));
        }
        out
    }

    fn collect_blocks(&mut self, page: &PageLayout, blocks: &[BlockBox]) -> Vec<A11yBlockNode> {
        let mut nodes = Vec::new();
        let mut active_list_key: Option<String> = None;
        for block in blocks {
            match block {
                BlockBox::Paragraph(para) => {
                    self.push_paragraph_block(page, para, &mut active_list_key, &mut nodes);
                }
                BlockBox::Table(table) => {
                    active_list_key = None;
                    nodes.push(self.collect_table(page, table));
                }
                BlockBox::SubDocument(_) => {
                    active_list_key = None;
                }
            }
        }
        nodes
    }

    fn push_paragraph_block(
        &mut self,
        page: &PageLayout,
        para: &ParagraphBox,
        active_list_key: &mut Option<String>,
        nodes: &mut Vec<A11yBlockNode>,
    ) {
        let Some(part) = self.session.package().part(&para.part_id) else {
            return;
        };
        let Some(elem) = find_element_in_part(part, para.paragraph_id) else {
            return;
        };
        let utf8_text = self.session.project_paragraph_text(elem);
        let character_lengths: Vec<u8> = utf8_text.chars().map(|ch| ch.len_utf8() as u8).collect();
        let bounds_px = self.map_rect(page.page_index, para.rect);
        let run_index = self.runs.len();
        self.runs.push(A11yTextRunSummary {
            page_index: page.page_index,
            paragraph_id: para.paragraph_id,
            part_id: para.part_id.clone(),
            utf8_text: utf8_text.clone(),
            utf16_len: para.utf16_len,
            character_lengths,
            bounds_px,
        });

        if let Some(level) = self.heading_level(para, elem) {
            *active_list_key = None;
            nodes.push(A11yBlockNode::Heading { level, run_index });
            return;
        }
        if let Some(list_key) = paragraph_list_group_key(para, elem) {
            let item = A11yListItem {
                run_index,
                bounds_px,
            };
            if active_list_key.as_deref() == Some(list_key.as_str())
                && let Some(A11yBlockNode::List { items }) = nodes.last_mut()
            {
                items.push(item);
            } else {
                *active_list_key = Some(list_key);
                nodes.push(A11yBlockNode::List { items: vec![item] });
            }
            return;
        }
        *active_list_key = None;
        let links = self.collect_paragraph_links(page.page_index, para, &utf8_text);
        let images = self.collect_paragraph_images(page, para, elem);
        nodes.push(A11yBlockNode::Paragraph {
            run_index,
            links,
            images,
        });
    }

    fn collect_table(&mut self, page: &PageLayout, table: &TableBox) -> A11yBlockNode {
        let mut rows = Vec::with_capacity(table.rows.len());
        let mut max_cols = 0usize;
        for (row_index, row) in table.rows.iter().enumerate() {
            let mut cells = Vec::with_capacity(row.cells.len());
            for cell in row.cells.iter() {
                let col_span = cell.grid_span.max(1);
                let row_span = cell.row_span.max(1);
                max_cols = max_cols.max(cell.col_index.saturating_add(col_span));
                let blocks = self.collect_blocks(page, &cell.blocks);
                cells.push(A11yTableCell {
                    row_index,
                    col_index: cell.col_index,
                    row_span,
                    col_span,
                    bounds_px: self.map_rect(page.page_index, cell.rect),
                    blocks,
                });
            }
            rows.push(A11yTableRow {
                row_index,
                bounds_px: self.map_rect(page.page_index, row.rect),
                cells,
            });
        }
        A11yBlockNode::Table {
            row_count: rows.len(),
            col_count: max_cols,
            rows,
        }
    }

    fn collect_paragraph_links(
        &self,
        page_index: usize,
        para: &ParagraphBox,
        utf8_text: &str,
    ) -> Vec<A11yLinkSummary> {
        let mut links: Vec<A11yLinkSummary> = Vec::new();
        for line in para.lines.iter() {
            for run in line.runs.iter() {
                if run.kind == PositionedRunKind::Hidden || run.width_pt <= 0.0 {
                    continue;
                }
                let Some(url) = run.hyperlink_target.as_deref().map(String::as_str) else {
                    continue;
                };
                let label = extract_run_link_text(run, utf8_text);
                let run_rect = kurbo::Rect::new(
                    run.x_pt,
                    run.baseline_y_pt - run.ascent_pt,
                    run.x_pt + run.width_pt,
                    run.baseline_y_pt + run.descent_pt,
                );
                let bounds_px = self.map_rect(page_index, run_rect);
                if let Some(prev) = links.last_mut()
                    && prev.url == url
                {
                    prev.label.push_str(&label);
                    prev.bounds_px = union_bounds_opt(prev.bounds_px, bounds_px);
                } else {
                    links.push(A11yLinkSummary {
                        label: if label.is_empty() {
                            url.to_owned()
                        } else {
                            label
                        },
                        url: url.to_owned(),
                        bounds_px,
                    });
                }
            }
        }
        links
    }

    fn collect_paragraph_images(
        &self,
        page: &PageLayout,
        para: &ParagraphBox,
        para_elem: &OoxmlElement,
    ) -> Vec<A11yImageSummary> {
        let Some(part) = self.session.package().part(&para.part_id) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut seen_drawings = BTreeSet::new();

        for line in para.lines.iter() {
            for spacer in line.spacers.iter() {
                if let InlineSpacerKind::InlineDrawing(Some(drawing)) = &spacer.kind {
                    seen_drawings.insert(drawing.node_id);
                    if let Some(img) = self.project_drawing_image(
                        part,
                        drawing.node_id,
                        page.page_index,
                        drawing.rect,
                    ) {
                        out.push(img);
                    }
                }
            }
        }

        for anchor in page.floating_anchors.iter() {
            let Some(img) = self.project_anchor_if_owned(
                part,
                para,
                para_elem,
                page.page_index,
                anchor,
                &seen_drawings,
            ) else {
                continue;
            };
            out.push(img);
        }
        out
    }

    fn project_anchor_if_owned(
        &self,
        part: &rocx_store::OoxmlPart,
        para: &ParagraphBox,
        para_elem: &OoxmlElement,
        page_index: usize,
        anchor: &AnchorPlacement,
        seen_drawings: &BTreeSet<NodeId>,
    ) -> Option<A11yImageSummary> {
        let drawing = anchor.drawing.as_ref()?;
        if drawing.part_id != para.part_id
            || seen_drawings.contains(&drawing.node_id)
            || !element_contains_node_id(para_elem, drawing.node_id)
        {
            return None;
        }
        self.project_drawing_image(part, drawing.node_id, page_index, anchor.rect)
    }

    fn project_drawing_image(
        &self,
        part: &rocx_store::OoxmlPart,
        drawing_id: NodeId,
        page_index: usize,
        rect: kurbo::Rect,
    ) -> Option<A11yImageSummary> {
        let elem = find_element_in_part(part, drawing_id)?;
        if read_drawing_decorative(elem) {
            return None;
        }
        let alt_text = extract_drawing_alt_or_name(elem).unwrap_or_default();
        Some(A11yImageSummary {
            alt_text,
            decorative: false,
            bounds_px: self.map_rect(page_index, rect),
        })
    }
}

struct A11yTreeEmitter<'a, S: A11ySubtreeSink> {
    snapshot: &'a A11yDocumentSnapshot,
    scale: f64,
    sink: &'a mut S,
    next_seq: usize,
    text_run_ids: Vec<Option<AccessKitNodeId>>,
}

impl<S: A11ySubtreeSink> A11yTreeEmitter<'_, S> {
    fn alloc_id(&mut self, tag: &'static str) -> AccessKitNodeId {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.sink.synthetic_node_id((tag, seq))
    }

    fn set_node_bounds(&self, node: &mut Node, bounds: Option<Bounds<Pixels>>) {
        let Some(b) = bounds else {
            return;
        };
        node.set_bounds(accesskit::Rect {
            x0: f64::from(f32::from(b.origin.x)) * self.scale,
            y0: f64::from(f32::from(b.origin.y)) * self.scale,
            x1: f64::from(f32::from(b.origin.x + b.size.width)) * self.scale,
            y1: f64::from(f32::from(b.origin.y + b.size.height)) * self.scale,
        });
    }

    fn emit_block_list(&mut self, blocks: &[A11yBlockNode]) -> Vec<AccessKitNodeId> {
        let mut ids = Vec::with_capacity(blocks.len());
        for block in blocks {
            let id = match block {
                A11yBlockNode::Heading { level, run_index } => {
                    self.emit_heading(*level, *run_index)
                }
                A11yBlockNode::List { items } => self.emit_list(items),
                A11yBlockNode::Table {
                    row_count,
                    col_count,
                    rows,
                } => self.emit_table(*row_count, *col_count, rows),
                A11yBlockNode::Paragraph {
                    run_index,
                    links,
                    images,
                } => self.emit_paragraph(*run_index, links, images),
            };
            ids.push(id);
        }
        ids
    }

    fn emit_text_run(&mut self, run_index: usize) -> Option<AccessKitNodeId> {
        if let Some(existing) = self.text_run_ids.get(run_index).copied().flatten() {
            return Some(existing);
        }
        let run = self.snapshot.runs.get(run_index)?;
        let id = self.sink.synthetic_node_id(("text_run", run_index));
        let mut node = Node::new(Role::TextRun);
        node.set_value(run.utf8_text.clone());
        node.set_character_lengths(run.character_lengths.clone());
        self.set_node_bounds(&mut node, run.bounds_px);
        if self.sink.push_child(id, node) {
            if let Some(slot) = self.text_run_ids.get_mut(run_index) {
                *slot = Some(id);
            }
            Some(id)
        } else {
            None
        }
    }

    fn emit_heading(&mut self, level: u8, run_index: usize) -> AccessKitNodeId {
        let mut children = Vec::new();
        if let Some(run_id) = self.emit_text_run(run_index) {
            children.push(run_id);
        }
        let id = self.alloc_id("heading");
        let mut node = Node::new(Role::Heading);
        node.set_level(usize::from(level.clamp(1, 6)));
        let bounds = self.snapshot.runs.get(run_index).and_then(|r| r.bounds_px);
        self.set_node_bounds(&mut node, bounds);
        node.set_children(children);
        self.sink.push_child(id, node);
        id
    }

    fn emit_list(&mut self, items: &[A11yListItem]) -> AccessKitNodeId {
        let mut item_ids = Vec::with_capacity(items.len());
        let mut list_bounds: Option<Bounds<Pixels>> = None;
        for item in items {
            let mut children = Vec::new();
            if let Some(run_id) = self.emit_text_run(item.run_index) {
                children.push(run_id);
            }
            let item_id = self.alloc_id("list_item");
            let mut item_node = Node::new(Role::ListItem);
            self.set_node_bounds(&mut item_node, item.bounds_px);
            list_bounds = union_bounds_opt(list_bounds, item.bounds_px);
            item_node.set_children(children);
            self.sink.push_child(item_id, item_node);
            item_ids.push(item_id);
        }
        let list_id = self.alloc_id("list");
        let mut list_node = Node::new(Role::List);
        self.set_node_bounds(&mut list_node, list_bounds);
        list_node.set_children(item_ids);
        self.sink.push_child(list_id, list_node);
        list_id
    }

    fn emit_table(
        &mut self,
        row_count: usize,
        col_count: usize,
        rows: &[A11yTableRow],
    ) -> AccessKitNodeId {
        let mut row_ids = Vec::with_capacity(rows.len());
        let mut table_bounds: Option<Bounds<Pixels>> = None;
        for row in rows {
            let mut cell_ids = Vec::with_capacity(row.cells.len());
            for cell in &row.cells {
                let cell_children = self.emit_block_list(&cell.blocks);
                let cell_id = self.alloc_id("table_cell");
                let mut cell_node = Node::new(Role::Cell);
                cell_node.set_row_index(cell.row_index);
                cell_node.set_column_index(cell.col_index);
                if cell.row_span > 1 {
                    cell_node.set_row_span(cell.row_span);
                }
                if cell.col_span > 1 {
                    cell_node.set_column_span(cell.col_span);
                }
                self.set_node_bounds(&mut cell_node, cell.bounds_px);
                cell_node.set_children(cell_children);
                self.sink.push_child(cell_id, cell_node);
                cell_ids.push(cell_id);
            }
            let row_id = self.alloc_id("table_row");
            let mut row_node = Node::new(Role::Row);
            row_node.set_row_index(row.row_index);
            self.set_node_bounds(&mut row_node, row.bounds_px);
            table_bounds = union_bounds_opt(table_bounds, row.bounds_px);
            row_node.set_children(cell_ids);
            self.sink.push_child(row_id, row_node);
            row_ids.push(row_id);
        }
        let table_id = self.alloc_id("table");
        let mut table_node = Node::new(Role::Table);
        table_node.set_row_count(row_count);
        table_node.set_column_count(col_count);
        self.set_node_bounds(&mut table_node, table_bounds);
        table_node.set_children(row_ids);
        self.sink.push_child(table_id, table_node);
        table_id
    }

    fn emit_paragraph(
        &mut self,
        run_index: usize,
        links: &[A11yLinkSummary],
        images: &[A11yImageSummary],
    ) -> AccessKitNodeId {
        let mut children = Vec::new();
        if let Some(run_id) = self.emit_text_run(run_index) {
            children.push(run_id);
        }
        for link in links {
            let link_id = self.alloc_id("link");
            let mut link_node = Node::new(Role::Link);
            link_node.set_label(link.label.clone());
            link_node.set_url(link.url.clone());
            link_node.add_action(Action::Click);
            self.set_node_bounds(&mut link_node, link.bounds_px);
            self.sink.push_child(link_id, link_node);
            children.push(link_id);
        }
        for img in images {
            if img.decorative {
                continue;
            }
            let img_id = self.alloc_id("image");
            let mut img_node = Node::new(Role::Image);
            img_node.set_label(img.alt_text.clone());
            self.set_node_bounds(&mut img_node, img.bounds_px);
            self.sink.push_child(img_id, img_node);
            children.push(img_id);
        }
        let para_id = self.alloc_id("paragraph");
        let mut para_node = Node::new(Role::Paragraph);
        let bounds = self.snapshot.runs.get(run_index).and_then(|r| r.bounds_px);
        self.set_node_bounds(&mut para_node, bounds);
        para_node.set_children(children);
        self.sink.push_child(para_id, para_node);
        para_id
    }
}

#[cfg(test)]
mod tests;
