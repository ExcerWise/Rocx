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

fn translate_bounds(bounds: &mut Option<Bounds<Pixels>>, dx: Pixels, dy: Pixels) {
    if let Some(b) = bounds {
        b.origin.x += dx;
        b.origin.y += dy;
    }
}

fn translate_block_node(node: &mut A11yBlockNode, dx: Pixels, dy: Pixels) {
    match node {
        A11yBlockNode::Heading { .. } => {}
        A11yBlockNode::List { items } => {
            for item in items {
                translate_bounds(&mut item.bounds_px, dx, dy);
            }
        }
        A11yBlockNode::Table { rows, .. } => {
            for row in rows {
                translate_bounds(&mut row.bounds_px, dx, dy);
                for cell in &mut row.cells {
                    translate_bounds(&mut cell.bounds_px, dx, dy);
                    for child in &mut cell.blocks {
                        translate_block_node(child, dx, dy);
                    }
                }
            }
        }
        A11yBlockNode::Paragraph { links, images, .. } => {
            for link in links {
                translate_bounds(&mut link.bounds_px, dx, dy);
            }
            for image in images {
                translate_bounds(&mut image.bounds_px, dx, dy);
            }
        }
    }
}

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

/// Returns `(feature_label_key, canonical_slot_id)` for a toggleable slot or command ID.
#[must_use]
pub fn toggle_announcement_slot_spec(
    slot_or_command_id: &str,
) -> Option<(&'static str, &'static str)> {
    match slot_or_command_id {
        "text.bold" => Some(("formattingBar.bold", "text.bold")),
        "text.italic" => Some(("formattingBar.italic", "text.italic")),
        "text.underline" => Some(("formattingBar.underline", "text.underline")),
        "text.strike" => Some(("formattingBar.strikethrough", "text.strike")),
        "text.subscript" => Some(("formattingBar.subscript", "text.subscript")),
        "text.superscript" => Some(("formattingBar.superscript", "text.superscript")),
        "paragraph.listBullet" => Some(("lists.bulletList", "paragraph.listBullet")),
        "paragraph.listOrdered" => Some(("lists.numberedList", "paragraph.listOrdered")),
        "view.ruler" => Some(("ruler.horizontal", "view.ruler")),
        "view.paragraphMarks" => Some(("formattingBar.paragraphMarks", "view.paragraphMarks")),
        "view.styleSpotlight" | "view.toggleStyleSpotlight" => {
            Some(("view.styleSpotlight", "view.styleSpotlight"))
        }
        "view.languageTags" | "view.toggleLanguageTags" => {
            Some(("view.languageTags", "view.languageTags"))
        }
        _ => None,
    }
}

/// Returns the `rocx-i18n` feature label key for a toggleable slot/command, if supported.
#[must_use]
pub fn toggle_feature_label_key(slot_or_command_id: &str) -> Option<&'static str> {
    toggle_announcement_slot_spec(slot_or_command_id).map(|(label_key, _)| label_key)
}

/// Resolves live slot state using the canonical `SlotId` and formats a localized toggle announcement.
#[must_use]
pub fn build_toggle_slot_announcement(
    session: &EditorSession,
    chrome: &DesktopChromeState,
    slot_or_command_id: &str,
) -> Option<String> {
    let (feature_key, canonical_slot_id) = toggle_announcement_slot_spec(slot_or_command_id)?;
    let active = HostChromeRouter::slot_state(session, chrome, canonical_slot_id).active;
    Some(format_toggle_announcement(
        session.locale(),
        feature_key,
        active,
    ))
}

/// Formats a localized `"<Feature> on"` / `"<Feature> off"` announcement.
#[must_use]
pub fn format_toggle_announcement(locale: Locale, feature_key: &str, active: bool) -> String {
    let cat = catalog(locale);
    let feature = cat.translate(feature_key);
    let template_key = if active {
        "a11y.liveToggleOn"
    } else {
        "a11y.liveToggleOff"
    };
    cat.format(template_key, &[("feature", &feature)])
        .unwrap_or_else(|_| {
            if active {
                format!("{feature} on")
            } else {
                format!("{feature} off")
            }
        })
}

/// Formats a localized `"View: <Mode>"` announcement.
#[must_use]
pub fn format_view_mode_announcement(locale: Locale, mode: DocumentViewMode) -> String {
    let cat = catalog(locale);
    let mode_key = match mode {
        DocumentViewMode::PrintLayout => "view.printLayout",
        DocumentViewMode::WebLayout => "view.webLayout",
        DocumentViewMode::Draft => "view.draftView",
        DocumentViewMode::Outline => "view.outlineView",
        DocumentViewMode::ReadMode => "view.readMode",
        DocumentViewMode::PrintPreview => "view.printPreview",
    };
    let mode_label = cat.translate(mode_key);
    cat.format("a11y.liveViewMode", &[("mode", &mode_label)])
        .unwrap_or_else(|_| format!("View: {mode_label}"))
}

/// Formats a localized Find/Replace match count announcement.
#[must_use]
pub fn format_find_count_announcement(locale: Locale, active_index: usize, total: usize) -> String {
    let cat = catalog(locale);
    if total == 0 {
        return cat.translate("navigation.find.noResults");
    }
    let current = active_index.min(total - 1) + 1;
    let cur_s = current.to_string();
    let tot_s = total.to_string();
    cat.format(
        "navigation.find.counter",
        &[("current", &cur_s), ("total", &tot_s)],
    )
    .unwrap_or_else(|_| format!("Result {current} of {total}"))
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

/// Builds visible AccessKit structure, text-run summaries, and scalar selection offsets from `session` + `layout`.
#[must_use]
pub fn build_a11y_document_snapshot(
    session: &EditorSession,
    layout: &DocumentLayout,
    visible_pages: &[usize],
    geometry: Option<&DocumentViewportGeometry>,
    canvas_origin_px: (f64, f64),
) -> A11yDocumentSnapshot {
    let mut collector = SnapshotCollector::new(
        session,
        layout,
        ProjectionViewport {
            geometry,
            origin_px: canvas_origin_px,
        },
    );
    let mut blocks = Vec::new();
    for &page_index in visible_pages {
        let Some(page) = layout.pages.get(page_index) else {
            continue;
        };
        blocks.extend(collector.collect_page(page));
    }

    let sel = session.selection();
    let anchor = resolve_selection_endpoint(&collector.runs, &sel.anchor());
    let focus = resolve_selection_endpoint(&collector.runs, &sel.focus());
    let selection = match (anchor, focus) {
        (
            Some((anchor_run_index, anchor_char_index)),
            Some((focus_run_index, focus_char_index)),
        ) => Some(A11yTextSelectionSummary {
            anchor_run_index,
            anchor_char_index,
            focus_run_index,
            focus_char_index,
        }),
        _ => None,
    };

    A11yDocumentSnapshot {
        runs: collector.runs,
        blocks,
        selection,
    }
}

/// Pushes AccessKit structural + leaf nodes and updates parent `children` and `TextSelection` inside `builder`.
pub fn emit_canvas_a11y_children(
    snapshot: &A11yDocumentSnapshot,
    os_scale: f32,
    builder: &mut A11ySubtreeBuilder,
) {
    emit_canvas_a11y_children_into(snapshot, os_scale, builder);
}

/// Generic emission entry point taking any [`A11ySubtreeSink`].
pub fn emit_canvas_a11y_children_into<S: A11ySubtreeSink>(
    snapshot: &A11yDocumentSnapshot,
    os_scale: f32,
    sink: &mut S,
) {
    let mut emitter = A11yTreeEmitter {
        snapshot,
        scale: f64::from(os_scale.max(0.5)),
        sink,
        next_seq: 0,
        text_run_ids: vec![None; snapshot.runs.len()],
    };

    let top_level_ids = if snapshot.blocks.is_empty() && !snapshot.runs.is_empty() {
        (0..snapshot.runs.len())
            .filter_map(|idx| emitter.emit_text_run(idx))
            .collect()
    } else {
        emitter.emit_block_list(&snapshot.blocks)
    };

    emitter.sink.parent_node().set_children(top_level_ids);

    if let Some(sel) = snapshot.selection
        && let (Some(anchor_id), Some(focus_id)) = (
            emitter
                .text_run_ids
                .get(sel.anchor_run_index)
                .copied()
                .flatten(),
            emitter
                .text_run_ids
                .get(sel.focus_run_index)
                .copied()
                .flatten(),
        )
    {
        emitter
            .sink
            .parent_node()
            .set_text_selection(TextSelection {
                anchor: TextPosition {
                    node: anchor_id,
                    character_index: sel.anchor_char_index,
                },
                focus: TextPosition {
                    node: focus_id,
                    character_index: sel.focus_char_index,
                },
            });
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

fn extract_direct_outline_level(para: &OoxmlElement) -> Option<u8> {
    let p_pr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))?;
    let ol = p_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("outlineLvl"))?;
    let lvl = ol.wml_attr("val")?.trim().parse::<u8>().ok()?;
    (lvl < 9).then_some((lvl + 1).clamp(1, 6))
}

fn resolve_style_heading_level(
    styles_by_id: &BTreeMap<String, StyleDefinition>,
    style_id: &str,
) -> Option<u8> {
    let mut chain = Vec::new();
    let mut visited = BTreeSet::new();
    let mut current = Some(style_id);
    while let Some(id) = current {
        if chain.len() >= MAX_STYLE_CHAIN_DEPTH || !visited.insert(id) {
            break;
        }
        let def = styles_by_id.get(id).or_else(|| {
            styles_by_id
                .values()
                .find(|candidate| candidate.style_id.eq_ignore_ascii_case(id))
        });
        let Some(def) = def else {
            break;
        };
        chain.push(def);
        current = def.based_on.as_deref();
    }

    for def in &chain {
        if let Some(prop) = def.p_pr.iter().find(|p| p.local_name == "outlineLvl")
            && let Some(val) = prop.attributes.get("val")
            && let Ok(lvl) = val.trim().parse::<u8>()
            && lvl < 9
        {
            return Some((lvl + 1).clamp(1, 6));
        }
    }
    for def in &chain {
        if let Some(lvl) = heading_level_from_style_label(&def.style_id)
            .or_else(|| heading_level_from_style_label(&def.name))
        {
            return Some(lvl);
        }
    }
    heading_level_from_style_label(style_id)
}

fn heading_level_from_style_label(label: &str) -> Option<u8> {
    let norm = label.trim().to_ascii_lowercase();
    let suffix = norm
        .strip_prefix("heading")
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let n = suffix.parse::<u8>().ok()?;
    (1..=6).contains(&n).then_some(n)
}

fn paragraph_list_group_key(para: &ParagraphBox, elem: &OoxmlElement) -> Option<String> {
    if let Some(p_pr) = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        && let Some(num_pr) = p_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numPr"))
        && let Some(num_id) = num_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numId"))
            .and_then(|e| e.wml_attr("val"))
            .map(str::trim)
            .filter(|v| !v.is_empty() && *v != "0")
    {
        return Some(format!("num:{num_id}"));
    }
    let has_marker = para.lines.iter().any(|line| {
        line.runs
            .iter()
            .any(|run| run.kind == PositionedRunKind::ListMarker)
    });
    has_marker.then(|| format!("style:{}", para.style_id.as_deref().unwrap_or("")))
}

fn extract_run_link_text(run: &PositionedRun, utf8_text: &str) -> String {
    let (start_u16, end_u16) = if run.glyphs.is_empty() {
        (
            run.utf16_start,
            run.utf16_start.saturating_add(run.utf16_len),
        )
    } else {
        let mut min_u16 = u32::MAX;
        let mut max_u16 = 0u32;
        for g in run.glyphs.iter() {
            min_u16 = min_u16.min(g.cluster_utf16);
            max_u16 = max_u16.max(g.cluster_utf16.saturating_add(u32::from(g.utf16_len)));
        }
        if min_u16 < max_u16 {
            (min_u16, max_u16)
        } else {
            (
                run.utf16_start,
                run.utf16_start.saturating_add(run.utf16_len),
            )
        }
    };
    slice_utf8_by_utf16_range(utf8_text, start_u16, end_u16).to_owned()
}

fn slice_utf8_by_utf16_range(text: &str, start_u16: u32, end_u16: u32) -> &str {
    if start_u16 >= end_u16 || text.is_empty() {
        return "";
    }
    let s_target = start_u16 as usize;
    let e_target = end_u16 as usize;
    let mut u16_acc = 0usize;
    let mut start_b = None;
    let mut end_b = text.len();
    for (byte_idx, ch) in text.char_indices() {
        if start_b.is_none() && u16_acc >= s_target {
            start_b = Some(byte_idx);
        }
        if u16_acc >= e_target {
            end_b = byte_idx;
            break;
        }
        u16_acc += ch.len_utf16();
    }
    let Some(s) = start_b else {
        return "";
    };
    if s >= end_b { "" } else { &text[s..end_b] }
}

fn extract_drawing_alt_or_name(root: &OoxmlElement) -> Option<String> {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 4_096 {
            return None;
        }
        if matches!(el.local_name.as_ref(), "docPr" | "cNvPr") {
            for attr_name in ["descr", "title", "name"] {
                if let Some(val) = el
                    .attr(&XmlNamespace::None, attr_name)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(val.to_owned());
                }
            }
        }
        for child in el.children.iter().rev() {
            if let Some(child_el) = child.as_element() {
                stack.push(child_el.as_ref());
            }
        }
    }
    None
}

fn element_contains_node_id(root: &OoxmlElement, target: NodeId) -> bool {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 4_096 {
            return false;
        }
        if el.id == target {
            return true;
        }
        for child in el.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce.as_ref());
            }
        }
    }
    false
}

fn union_bounds_opt(
    a: Option<Bounds<Pixels>>,
    b: Option<Bounds<Pixels>>,
) -> Option<Bounds<Pixels>> {
    match (a, b) {
        (Some(ba), Some(bb)) => {
            let x0 = f32::from(ba.origin.x).min(f32::from(bb.origin.x));
            let y0 = f32::from(ba.origin.y).min(f32::from(bb.origin.y));
            let x1 =
                f32::from(ba.origin.x + ba.size.width).max(f32::from(bb.origin.x + bb.size.width));
            let y1 = f32::from(ba.origin.y + ba.size.height)
                .max(f32::from(bb.origin.y + bb.size.height));
            Some(Bounds {
                origin: point(px(x0), px(y0)),
                size: size(px((x1 - x0).max(1.0)), px((y1 - y0).max(1.0))),
            })
        }
        (Some(ba), None) => Some(ba),
        (None, Some(bb)) => Some(bb),
        (None, None) => None,
    }
}

fn resolve_selection_endpoint(
    runs: &[A11yTextRunSummary],
    pos: &CaretPosition,
) -> Option<(usize, usize)> {
    for (idx, run) in runs.iter().enumerate() {
        if run.part_id == pos.part_id && run.paragraph_id == pos.paragraph_id {
            let char_idx = utf16_offset_to_char_index(&run.utf8_text, pos.utf16_offset);
            return Some((idx, char_idx));
        }
    }
    None
}

fn utf16_offset_to_char_index(text: &str, utf16_offset: u32) -> usize {
    let target = utf16_offset as usize;
    let mut u16_acc = 0usize;
    let mut char_idx = 0usize;
    for ch in text.chars() {
        if u16_acc >= target {
            return char_idx;
        }
        let next = u16_acc + ch.len_utf16();
        if target < next {
            return char_idx;
        }
        u16_acc = next;
        char_idx += 1;
    }
    char_idx
}

#[cfg(test)]
mod tests;
