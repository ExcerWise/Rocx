//! Hard resource caps enforced across `rocx-review` scanning, authoring, and comment operations.

/// Maximum number of tracked revision elements permitted per document.
pub const MAX_REVISIONS_PER_DOCUMENT: usize = 50_000;

/// Maximum number of comments permitted per document.
pub const MAX_COMMENTS_PER_DOCUMENT: usize = 10_000;

/// Maximum parent-child reply nesting depth resolved per comment thread.
pub const MAX_COMMENT_THREAD_DEPTH: usize = 32;

/// Maximum UTF-8 byte length permitted for a single comment's plain-text body.
pub const MAX_COMMENT_TEXT_BYTES: usize = 65_536;

/// Maximum UTF-8 byte length permitted for a reviewer display name.
pub const MAX_AUTHOR_NAME_BYTES: usize = 256;

/// Maximum XML element nodes visited during a document review inventory scan.
pub const MAX_REVIEW_SCAN_NODES: usize = 200_000;

/// Maximum body/story blocks aligned during a single package comparison diff.
pub const MAX_COMPARE_BLOCKS: usize = 20_000;

/// Maximum inline tokens compared per paragraph before falling back to whole-block diff.
pub const MAX_COMPARE_TOKENS_PER_PARA: usize = 8_192;

/// Maximum Myers edit-graph exploration steps before falling back to whole-block diff.
pub const MAX_DIFF_EDIT_STEPS: usize = 200_000;
