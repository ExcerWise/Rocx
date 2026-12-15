#![forbid(unsafe_code)]

//! Layer 3 tracked-changes review engine: revision inventory, atomic grouping,
//! navigation, atomic package-wide accept/reject resolution, tracked authoring,
//! and threaded comments.

pub mod authoring;
pub mod comments;
pub mod compare;
pub mod error;
pub mod inventory;
pub mod limits;
pub mod merge;
pub mod resolve;
pub mod time;

pub use authoring::{TrackedAuthoringConfig, TrackedAuthoringEngine};
pub use comments::{
    CommentAnchorSpec, CommentEntry, CommentService, CommentThread, RichCommentDraft,
};
pub use rocx_store::{
    CommentListKind, CommentListMarker, CommentMention, CommentReaction, CommentRichParagraph,
    CommentRichSpan, CommentRunStyle, CommentTaskState,
};
pub use compare::{CompareOptions, CompareOutcome, CompareStats, compare_packages};
pub use error::ReviewError;
pub use inventory::{ChangeAtom, ChangeGroup, RevisionInventory, RevisionNavigator};
pub use limits::{
    MAX_AUTHOR_NAME_BYTES, MAX_COMMENT_TEXT_BYTES, MAX_COMMENT_THREAD_DEPTH,
    MAX_COMMENTS_PER_DOCUMENT, MAX_COMPARE_BLOCKS, MAX_COMPARE_TOKENS_PER_PARA,
    MAX_DIFF_EDIT_STEPS, MAX_REVIEW_SCAN_NODES, MAX_REVISIONS_PER_DOCUMENT,
};
pub use merge::{MergeOptions, MergeOutcome, MergeStats, merge_packages};
pub use resolve::{
    ResolutionReport, accept_all_filtered, accept_change_group, reject_all_filtered,
    reject_change_group,
};
pub use time::{current_utc_iso8601, format_utc_iso8601};
