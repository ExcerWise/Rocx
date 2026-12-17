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

mod snapshot_collection;
use self::snapshot_collection::SnapshotCollector;

mod tree_emission;
use self::tree_emission::A11yTreeEmitter;

#[cfg(test)]
mod tests;
