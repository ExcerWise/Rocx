use super::{
    BTreeMap, BTreeSet, Deserialize, NodeId, PartId, RevisionChangeId, RevisionKind, Serialize,
    camel_revision_kind,
};

/// Single tracked-revision element atom returned inside [`ChangeGroupInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeAtomInfo {
    /// OOXML `w:id` attribute value for this revision marker.
    pub revision_id: String,
    /// Story OPC part containing this revision element.
    pub part_id: PartId,
    /// Element [`NodeId`] of the revision marker or wrapper.
    pub node_id: NodeId,
    /// Enclosing `<w:p>` [`NodeId`], if this atom resides inside a paragraph.
    pub paragraph_id: Option<NodeId>,
    /// Semantic classification of this revision atom.
    #[serde(with = "camel_revision_kind")]
    pub kind: RevisionKind,
    /// Revision author display name (`w:author`).
    pub author: String,
    /// Optional ISO-8601 UTC timestamp (`w:date`).
    pub date: Option<String>,
    /// Compact plain-text summary of the revised span or property change.
    pub summary_text: String,
    /// `true` when an enclosing or contained content control locks this revision.
    pub locked: bool,
}

/// Atomic group of tracked changes returned inside [`ChangeInventoryResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeGroupInfo {
    /// Deterministic group identifier usable with [`crate::DocxClient::accept_change`] and
    /// [`crate::DocxClient::reject_change`].
    pub group_id: RevisionChangeId,
    /// Primary semantic classification for the change group.
    #[serde(with = "camel_revision_kind")]
    pub kind: RevisionKind,
    /// Primary author display name (`w:author`).
    pub author: String,
    /// Optional ISO-8601 UTC timestamp (`w:date`).
    pub date: Option<String>,
    /// Story OPC part containing the primary atom.
    pub primary_part_id: PartId,
    /// Element [`NodeId`] of the primary atom.
    pub primary_node_id: NodeId,
    /// Enclosing `<w:p>` [`NodeId`] of the first paragraph-scoped atom, if any.
    pub paragraph_id: Option<NodeId>,
    /// Sorted set of OOXML `w:id` strings resolved atomically with this group.
    pub revision_ids: BTreeSet<String>,
    /// Compact summary snippet for the primary atom.
    pub summary_text: String,
    /// `true` if any atom in this group is locked by a content control.
    pub locked: bool,
    /// `true` when at least one atom in this group is visible under the active [`rocx_contracts::MarkupFilter`].
    pub visible: bool,
    /// Deterministic reviewer palette index (`0..8`).
    pub author_color: u8,
    /// Ordered member revision atoms belonging to this group.
    pub atoms: Vec<ChangeAtomInfo>,
}

/// Document-wide tracked-change inventory returned by [`crate::DocxClient::list_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeInventoryResult {
    /// Atomic tracked-change groups in deterministic reading order.
    pub changes: Vec<ChangeGroupInfo>,
    /// Sorted unique reviewer names present across scanned revisions.
    pub reviewers: Vec<String>,
    /// Deterministic `0..8` reviewer palette slot index keyed by author name.
    pub author_colors: BTreeMap<String, u8>,
    /// Currently selected active change group identifier, if any.
    pub active_change_id: Option<RevisionChangeId>,
}

/// Summary counts returned by [`crate::DocxClient::accept_change`] and
/// [`crate::DocxClient::reject_change`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeResolutionResult {
    /// Number of atomic change groups resolved by the operation.
    pub resolved_groups: usize,
    /// Number of visible change groups skipped because content controls locked them.
    pub skipped_locked: usize,
    /// Number of change groups skipped due to the active [`rocx_contracts::MarkupFilter`].
    pub skipped_filtered: usize,
    /// Active change group identifier remaining selected after resolution, if any.
    pub active_change_id: Option<RevisionChangeId>,
}

/// Single comment entry within a [`CommentThreadInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentEntryInfo {
    /// OOXML comment identifier (`w:id`).
    pub id: String,
    /// Optional 8-hex uppercase `w14:paraId` linking replies and resolution state.
    pub para_id: Option<String>,
    /// Comment author display name (`w:author`).
    pub author: String,
    /// Optional author initials (`w:initials`).
    pub initials: Option<String>,
    /// Optional ISO-8601 UTC timestamp (`w:date`).
    pub date: Option<String>,
    /// Plain-text comment body.
    pub text: String,
}

/// Threaded WordprocessingML comment returned by [`crate::DocxClient::list_comments`] and
/// [`crate::DocxClient::create_comment`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentThreadInfo {
    /// Root comment starting this thread.
    pub root: CommentEntryInfo,
    /// Ordered replies belonging to this thread.
    pub replies: Vec<CommentEntryInfo>,
    /// `true` when the thread is marked resolved (`w15:done="1"`).
    pub done: bool,
    /// Story OPC part anchoring this comment range, if present.
    pub anchored_part: Option<PartId>,
    /// Zero-based laid-out page index where the root anchor appears, if laid out.
    pub anchor_page: Option<usize>,
    /// Vertical anchor coordinate in page points, if laid out.
    pub anchor_y_pt: Option<f64>,
    /// Deterministic reviewer palette index (`0..8`) for the root author.
    pub author_color: u8,
}
