use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::errors::EngineError;
use crate::ids::{NodeId, PartId};

const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_PRIME: u64 = 0x0100_0000_01b3;

fn fnv1a_update(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(FNV1A_PRIME);
    }
}

fn fnv1a_update_len(hash: &mut u64, len: usize) {
    let encoded = u64::try_from(len).unwrap_or(u64::MAX).to_le_bytes();
    fnv1a_update(hash, &encoded);
}

fn truncate_utf8(value: &str, max_bytes: usize) -> &str {
    if value.len() <= max_bytes {
        return value;
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

fn derive_initials(name: &str) -> String {
    let mut out = String::new();
    for word in name.split_whitespace().take(3) {
        if let Some(first) = word.chars().next() {
            for upper in first.to_uppercase() {
                out.push(upper);
            }
        }
    }
    truncate_utf8(&out, AuthorIdentity::MAX_INITIALS_BYTES).to_owned()
}

fn normalize_initials(name: &str, initials: Option<&str>) -> Result<String, EngineError> {
    if let Some(raw_initials) = initials {
        if raw_initials.chars().any(char::is_control) {
            return Err(EngineError::InvalidIdentifier(
                "author initials cannot contain control characters".to_owned(),
            ));
        }
        let trimmed = raw_initials.trim();
        if !trimmed.is_empty() {
            return Ok(truncate_utf8(trimmed, AuthorIdentity::MAX_INITIALS_BYTES).to_owned());
        }
    }
    Ok(derive_initials(name))
}

fn validate_comment_token(field: &str, value: &str, max_bytes: usize) -> Result<(), EngineError> {
    if value.is_empty() || value.len() > max_bytes {
        return Err(EngineError::InvalidIdentifier(format!(
            "{field} must be 1..={max_bytes} bytes"
        )));
    }
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(EngineError::InvalidIdentifier(format!(
            "{field} cannot contain whitespace or control characters"
        )));
    }
    Ok(())
}

/// Controls how tracked revisions and markup annotations are projected for layout and display.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MarkupViewMode {
    /// Original text plus active insertions/moves and inline deletions with decorations and change bars.
    AllMarkup,
    /// Final accepted text with margin change bars and comment indicators.
    SimpleMarkup,
    /// Final accepted text with no revision decorations or change bars (Phase 1 default).
    #[default]
    NoMarkup,
    /// Pre-revision original text without insertions or markup decorations.
    Original,
}

/// Visibility filter applied over tracked changes, formatting revisions, comments, and reviewers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawMarkupFilter")]
pub struct MarkupFilter {
    /// Whether inline and structural insertions, deletions, and moves are visible.
    pub show_insertions_deletions: bool,
    /// Whether property-change formatting revisions (`*PrChange`) are visible.
    pub show_formatting: bool,
    /// Whether comment anchors, highlights, and balloons are visible.
    pub show_comments: bool,
    /// Sorted set of reviewer names whose revisions and comments are hidden.
    pub hidden_authors: BTreeSet<String>,
}

#[derive(Deserialize)]
struct RawMarkupFilter {
    show_insertions_deletions: bool,
    show_formatting: bool,
    show_comments: bool,
    hidden_authors: BTreeSet<String>,
}

impl TryFrom<RawMarkupFilter> for MarkupFilter {
    type Error = EngineError;

    fn try_from(raw: RawMarkupFilter) -> Result<Self, Self::Error> {
        if raw.hidden_authors.len() > Self::MAX_HIDDEN_AUTHORS {
            return Err(EngineError::ResourceLimitExceeded(format!(
                "hidden_authors exceeds {} entries",
                Self::MAX_HIDDEN_AUTHORS
            )));
        }
        for author in &raw.hidden_authors {
            if author.len() > AuthorIdentity::MAX_NAME_BYTES {
                return Err(EngineError::InvalidIdentifier(format!(
                    "hidden author name exceeds {} bytes",
                    AuthorIdentity::MAX_NAME_BYTES
                )));
            }
            if author.chars().any(char::is_control) {
                return Err(EngineError::InvalidIdentifier(
                    "hidden author name cannot contain control characters".to_owned(),
                ));
            }
        }
        Ok(Self {
            show_insertions_deletions: raw.show_insertions_deletions,
            show_formatting: raw.show_formatting,
            show_comments: raw.show_comments,
            hidden_authors: raw.hidden_authors,
        })
    }
}

impl Default for MarkupFilter {
    fn default() -> Self {
        Self {
            show_insertions_deletions: true,
            show_formatting: true,
            show_comments: true,
            hidden_authors: BTreeSet::new(),
        }
    }
}

impl MarkupFilter {
    /// Maximum number of hidden reviewer entries permitted in a `MarkupFilter`.
    pub const MAX_HIDDEN_AUTHORS: usize = 10_000;

    /// Returns `true` when `author` is not present in `hidden_authors`.
    #[must_use]
    pub fn is_author_visible(&self, author: &str) -> bool {
        !self.hidden_authors.contains(author)
    }

    /// Computes a deterministic 64-bit FNV-1a fingerprint over visibility flags and hidden authors.
    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        let mut hash = FNV1A_OFFSET_BASIS;
        let flags = [
            u8::from(self.show_insertions_deletions),
            u8::from(self.show_formatting),
            u8::from(self.show_comments),
        ];
        fnv1a_update(&mut hash, &flags);
        fnv1a_update_len(&mut hash, self.hidden_authors.len());
        for author in &self.hidden_authors {
            fnv1a_update_len(&mut hash, author.len());
            fnv1a_update(&mut hash, author.as_bytes());
        }
        hash
    }
}

/// Validated reviewer identity used when authoring tracked changes and comments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawAuthorIdentity")]
pub struct AuthorIdentity {
    /// Trimmed non-empty reviewer display name (`<= 256` UTF-8 bytes).
    pub name: String,
    /// Normalized reviewer initials (`<= 16` UTF-8 bytes).
    pub initials: String,
}

#[derive(Deserialize)]
struct RawAuthorIdentity {
    name: String,
    initials: String,
}

impl TryFrom<RawAuthorIdentity> for AuthorIdentity {
    type Error = EngineError;

    fn try_from(raw: RawAuthorIdentity) -> Result<Self, Self::Error> {
        if raw.name.trim().len() > Self::MAX_NAME_BYTES {
            return Err(EngineError::InvalidIdentifier(format!(
                "author name exceeds {} bytes",
                Self::MAX_NAME_BYTES
            )));
        }
        if raw.initials.len() > Self::MAX_INITIALS_BYTES {
            return Err(EngineError::InvalidIdentifier(format!(
                "author initials exceed {} bytes",
                Self::MAX_INITIALS_BYTES
            )));
        }
        Self::new(raw.name, Some(&raw.initials))
    }
}

impl AuthorIdentity {
    /// Maximum UTF-8 byte length permitted for an author display name.
    pub const MAX_NAME_BYTES: usize = 256;
    /// Maximum UTF-8 byte length permitted for explicit or derived author initials.
    pub const MAX_INITIALS_BYTES: usize = 16;

    /// Validates and constructs an `AuthorIdentity`, trimming outer whitespace and deriving up to
    /// 3 uppercase initials when explicit initials are omitted or blank.
    ///
    /// Rejects empty or whitespace-only names, names exceeding `256` UTF-8 bytes, and control
    /// characters in `name` or `initials` with `EngineError::InvalidIdentifier`.
    pub fn new(name: impl Into<String>, initials: Option<&str>) -> Result<Self, EngineError> {
        let raw_name = name.into();
        if raw_name.chars().any(char::is_control) {
            return Err(EngineError::InvalidIdentifier(
                "author name cannot contain control characters".to_owned(),
            ));
        }
        let trimmed_name = raw_name.trim();
        if trimmed_name.is_empty() {
            return Err(EngineError::InvalidIdentifier(
                "author name cannot be empty".to_owned(),
            ));
        }
        if trimmed_name.len() > Self::MAX_NAME_BYTES {
            return Err(EngineError::InvalidIdentifier(format!(
                "author name exceeds {} bytes",
                Self::MAX_NAME_BYTES
            )));
        }

        let normalized_initials = normalize_initials(trimmed_name, initials)?;
        Ok(Self {
            name: trimmed_name.to_owned(),
            initials: normalized_initials,
        })
    }
}

/// Classification of an OOXML tracked revision element.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RevisionKind {
    /// Inline text or run insertion (`<w:ins>`).
    Insertion,
    /// Inline text or run deletion (`<w:del>`).
    Deletion,
    /// Source span of a tracked move (`<w:moveFrom>`).
    MoveFrom,
    /// Destination span of a tracked move (`<w:moveTo>`).
    MoveTo,
    /// Run, paragraph, table, or section formatting change (`<w:*PrChange>`).
    FormatChange,
    /// Inserted paragraph break (`<w:pPr><w:rPr><w:ins/>`).
    ParagraphMarkInsert,
    /// Deleted paragraph break (`<w:pPr><w:rPr><w:del/>`).
    ParagraphMarkDelete,
    /// Inserted table row (`<w:trPr><w:ins/>`).
    TableRowInsert,
    /// Deleted table row (`<w:trPr><w:del/>`).
    TableRowDelete,
    /// Table cell merge revision (`<w:cellMerge>`).
    TableCellMerge,
    /// Inserted table cell (`<w:tcPr><w:cellIns/>`).
    TableCellInsert,
    /// Deleted table cell (`<w:tcPr><w:cellDel/>`).
    TableCellDelete,
    /// Paragraph numbering revision (`<w:numPr><w:numberingChange/>`).
    NumberingChange,
    /// Custom XML insertion range (`<w:customXmlInsRangeStart>`/`End`).
    CustomXmlInsert,
    /// Custom XML deletion range (`<w:customXmlDelRangeStart>`/`End`).
    CustomXmlDelete,
    /// Custom XML move-from range (`<w:customXmlMoveFromRangeStart>`/`End`).
    CustomXmlMoveFrom,
    /// Custom XML move-to range (`<w:customXmlMoveToRangeStart>`/`End`).
    CustomXmlMoveTo,
}

/// Deterministic index into the 8-color accessible reviewer markup palette.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct AuthorColorIndex(pub u8);

impl AuthorColorIndex {
    /// Number of distinct reviewer colors in the accessible markup palette.
    pub const PALETTE_LEN: u8 = 8;

    /// Returns the wrapped palette slot index in `0..Self::PALETTE_LEN`.
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0 % Self::PALETTE_LEN
    }

    /// Maps an arbitrary reviewer ordinal deterministically into `0..Self::PALETTE_LEN`.
    #[must_use]
    pub const fn from_ordinal(idx: usize) -> Self {
        let wrapped = idx % (Self::PALETTE_LEN as usize);
        Self(wrapped as u8)
    }
}

/// Compact visual decoration attached to a laid-out run during markup rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RevisionDecoration {
    /// Kind of revision represented by this decoration.
    pub kind: RevisionKind,
    /// Deterministic reviewer palette slot for underline, strikethrough, or highlight styling.
    pub author_color: AuthorColorIndex,
}

/// Deterministic identifier assigned to a grouped tracked change within a `RevisionInventory`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct RevisionChangeId(pub u64);

impl fmt::Display for RevisionChangeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Identifier for a root comment or comment thread (e.g. Word `w:id` or `w14:paraId`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct CommentThreadId(pub String);

impl CommentThreadId {
    /// Maximum UTF-8 byte length permitted for a validated `CommentThreadId`.
    pub const MAX_BYTES: usize = 128;

    /// Validates and constructs a `CommentThreadId`, rejecting empty, whitespace,
    /// control-character, or oversized inputs.
    pub fn new(raw: impl Into<String>) -> Result<Self, EngineError> {
        let value = raw.into();
        validate_comment_token("CommentThreadId", &value, Self::MAX_BYTES)?;
        Ok(Self(value))
    }

    /// Returns the underlying comment thread identifier string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CommentThreadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for CommentThreadId {
    type Error = EngineError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// UTF-16 anchor span linking a comment identifier to a story part and paragraph node.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawCommentAnchorSpan")]
pub struct CommentAnchorSpan {
    /// Comment identifier (`w:id` attribute value).
    pub comment_id: String,
    /// Story part containing the anchored paragraph (e.g. `word/document.xml`).
    pub part_id: PartId,
    /// Paragraph `NodeId` anchoring the comment range.
    pub paragraph_id: NodeId,
    /// Inclusive UTF-16 code-unit start offset within the paragraph projection.
    pub utf16_start: usize,
    /// Exclusive UTF-16 code-unit end offset within the paragraph projection.
    pub utf16_end: usize,
}

#[derive(Deserialize)]
struct RawCommentAnchorSpan {
    comment_id: String,
    part_id: PartId,
    paragraph_id: NodeId,
    utf16_start: usize,
    utf16_end: usize,
}

impl CommentAnchorSpan {
    /// Validates and constructs a `CommentAnchorSpan`, ensuring `comment_id` is a valid
    /// non-empty token (`<= 128` bytes, no whitespace/control chars) and `utf16_start <= utf16_end`.
    pub fn new(
        comment_id: impl Into<String>,
        part_id: PartId,
        paragraph_id: NodeId,
        utf16_start: usize,
        utf16_end: usize,
    ) -> Result<Self, EngineError> {
        let comment_id = comment_id.into();
        validate_comment_token(
            "CommentAnchorSpan::comment_id",
            &comment_id,
            CommentThreadId::MAX_BYTES,
        )?;
        if utf16_start > utf16_end {
            return Err(EngineError::InvalidIdentifier(format!(
                "CommentAnchorSpan utf16_start ({utf16_start}) exceeds utf16_end ({utf16_end})"
            )));
        }
        Ok(Self {
            comment_id,
            part_id,
            paragraph_id,
            utf16_start,
            utf16_end,
        })
    }
}

impl TryFrom<RawCommentAnchorSpan> for CommentAnchorSpan {
    type Error = EngineError;

    fn try_from(raw: RawCommentAnchorSpan) -> Result<Self, Self::Error> {
        Self::new(
            raw.comment_id,
            raw.part_id,
            raw.paragraph_id,
            raw.utf16_start,
            raw.utf16_end,
        )
    }
}

#[cfg(test)]
mod tests;
