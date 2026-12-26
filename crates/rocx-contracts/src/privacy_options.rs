use super::{Deserialize, EngineError, NodeId, PartId, Serialize};

/// Conflict resolution policy applied during 3-way document combine/merge (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum MergeConflictPolicy {
    /// Preserve both conflicting edits as attributed tracked changes (default).
    #[default]
    KeepBothAsTracked = 0,
    /// Resolve conflicts by keeping our revision.
    PreferOurs = 1,
    /// Resolve conflicts by accepting their revision.
    PreferTheirs = 2,
}

impl MergeConflictPolicy {
    /// Returns the canonical camelCase identifier string for this merge conflict policy.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::KeepBothAsTracked => "keepBothAsTracked",
            Self::PreferOurs => "preferOurs",
            Self::PreferTheirs => "preferTheirs",
        }
    }

    /// Parses a merge conflict policy identifier (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "keepbothastracked"
            | "keep_both_as_tracked"
            | "keep-both-as-tracked"
            | "keepboth"
            | "keep_both"
            | "keep-both"
            | "both" => Some(Self::KeepBothAsTracked),
            "preferours" | "prefer_ours" | "prefer-ours" | "ours" => Some(Self::PreferOurs),
            "prefertheirs" | "prefer_theirs" | "prefer-theirs" | "theirs" => {
                Some(Self::PreferTheirs)
            }
            _ => None,
        }
    }
}

/// Visual fill style for redacted regions in rasterized PDF output (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum RedactionStyle {
    /// Solid black redaction bar (default).
    #[default]
    Black = 0,
    /// Solid white redaction bar.
    White = 1,
}

impl RedactionStyle {
    /// Returns the canonical identifier string for this redaction bar style.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::Black => "black",
            Self::White => "white",
        }
    }

    /// Parses a redaction style identifier (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "black" => Some(Self::Black),
            "white" => Some(Self::White),
            _ => None,
        }
    }
}

/// Target region or node marked for permanent rasterized PDF redaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RedactionTarget {
    /// UTF-16 character span inside a paragraph.
    ParagraphRange {
        /// Owning OPC XML part path.
        part_id: PartId,
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Inclusive UTF-16 start offset.
        utf16_start: u32,
        /// Exclusive UTF-16 end offset.
        utf16_end: u32,
    },
    /// Entire block node (paragraph, table, or drawing container).
    BlockNode {
        /// Owning OPC XML part path.
        part_id: PartId,
        /// Target block [`NodeId`].
        node_id: NodeId,
    },
    /// Explicit page rectangle in points on a zero-based rendered page.
    PageRect {
        /// Zero-based page index.
        page_index: usize,
        /// Left coordinate in points.
        x_pt: f64,
        /// Top coordinate in points.
        y_pt: f64,
        /// Rectangle width in points.
        width_pt: f64,
        /// Rectangle height in points.
        height_pt: f64,
    },
}

/// Single redaction mark queued for sanitized flattened PDF export.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RedactionMark {
    /// Unique mark identifier within the session/document.
    pub id: u64,
    /// Target text span, block node, or explicit page rectangle.
    pub target: RedactionTarget,
    /// Bar fill style for this mark.
    pub style: RedactionStyle,
    /// Optional overlay code or reason tag (for UI display only; omitted when flattened).
    pub label: Option<String>,
}

/// Options controlling pixel-flattened redaction PDF export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct RedactionPdfOptions {
    /// Rasterization resolution in DPI (`72..=300`, default `150`).
    pub dpi: u16,
    /// Default bar style when a mark uses default styling.
    pub style: RedactionStyle,
    /// Strip PDF document info, XMP metadata, outlines, annotations, and structure tree (`true` by default).
    pub strip_all_metadata: bool,
}

impl RedactionPdfOptions {
    /// Minimum permitted rasterization DPI (`72`).
    pub const MIN_DPI: u16 = 72;
    /// Maximum permitted rasterization DPI (`300`).
    pub const MAX_DPI: u16 = 300;
    /// Default rasterization DPI (`150`).
    pub const DEFAULT_DPI: u16 = 150;

    /// Validates that `dpi` lies within `72..=300`.
    pub fn validate(&self) -> Result<(), EngineError> {
        if !(Self::MIN_DPI..=Self::MAX_DPI).contains(&self.dpi) {
            return Err(EngineError::InvalidDimension(format!(
                "redaction PDF dpi {} must be in {}..={}",
                self.dpi,
                Self::MIN_DPI,
                Self::MAX_DPI
            )));
        }
        Ok(())
    }
}

impl Default for RedactionPdfOptions {
    fn default() -> Self {
        Self {
            dpi: Self::DEFAULT_DPI,
            style: RedactionStyle::Black,
            strip_all_metadata: true,
        }
    }
}

/// Category toggles selecting which identifying metadata/history classes to strip from a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacyScrubOptions {
    /// Clear Dublin Core and OPC core properties in `docProps/core.xml`.
    pub strip_core_properties: bool,
    /// Clear `Company`, `Manager`, `TotalTime`, and sanitize `Application` in `docProps/app.xml`.
    pub strip_app_properties: bool,
    /// Remove `docProps/custom.xml`, its relationship, and `[Content_Types].xml` override.
    pub strip_custom_properties: bool,
    /// Remove `word/comments*.xml`, relationships, and inline comment markers across all stories.
    pub strip_comments: bool,
    /// Accept all tracked revisions cleanly and remove `<w:trackRevisions/>`.
    pub accept_and_strip_revisions: bool,
    /// Strip all `w:rsid*` attributes and `<w:rsids>` across every XML part.
    pub strip_rsids: bool,
    /// Remove `word/printerSettings/*`, `<w:printerSettings>`, and `<w:saveThroughXslt>`.
    pub strip_printer_and_author_settings: bool,
    /// Losslessly strip EXIF/XMP/IPTC/tEXt/eXIf/tIME metadata from embedded JPEG/PNG images.
    pub strip_image_metadata: bool,
    /// Preserve accessibility-required Dublin Core properties (`dc:title` and `dc:language`)
    /// when `strip_core_properties` is enabled.
    pub preserve_accessibility_properties: bool,
    /// Preserve `ZOTERO_PREF_*` custom properties when `strip_custom_properties` is enabled.
    pub preserve_zotero_prefs: bool,
}

impl PrivacyScrubOptions {
    /// Returns [`PrivacyScrubOptions`] with every privacy scrub category enabled.
    #[must_use]
    pub const fn all() -> Self {
        Self {
            strip_core_properties: true,
            strip_app_properties: true,
            strip_custom_properties: true,
            strip_comments: true,
            accept_and_strip_revisions: true,
            strip_rsids: true,
            strip_printer_and_author_settings: true,
            strip_image_metadata: true,
            preserve_accessibility_properties: false,
            preserve_zotero_prefs: false,
        }
    }
}

/// Read-only privacy audit summary for an opened OOXML package.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PrivacyAuditReport {
    /// Whether any core metadata property is populated in `docProps/core.xml`.
    pub has_core_metadata: bool,
    /// Core `dc:creator` value, if populated.
    pub author: Option<String>,
    /// Core `cp:lastModifiedBy` value, if populated.
    pub last_saved_by: Option<String>,
    /// Extended `Company` value from `docProps/app.xml`, if populated.
    pub company: Option<String>,
    /// Number of custom document properties in `docProps/custom.xml`.
    pub custom_property_count: usize,
    /// Number of comments found across `word/comments*.xml` or orphan inline markers.
    pub comment_count: usize,
    /// Number of tracked revision elements or active `<w:trackRevisions/>` state.
    pub revision_count: usize,
    /// Number of `w:rsid*` attributes or `<w:rsid*>` elements across all XML parts.
    pub rsid_count: usize,
    /// Whether embedded printer settings or `<w:saveThroughXslt>` exist.
    pub has_printer_settings: bool,
    /// Number of embedded JPEG/PNG images carrying EXIF/IPTC/tEXt/eXIf/tIME metadata.
    pub images_with_metadata: usize,
    /// Number of person identity / presence records in `word/people.xml` or modern comment metadata.
    #[serde(default)]
    pub people_count: usize,
    /// Number of `ZOTERO_PREF_*` custom properties found in `docProps/custom.xml`.
    #[serde(default)]
    pub zotero_pref_count: usize,
}

impl PrivacyAuditReport {
    /// Returns `true` if any privacy-sensitive metadata or revision history was detected.
    #[must_use]
    pub fn has_findings(&self) -> bool {
        self.has_core_metadata
            || self.author.is_some()
            || self.last_saved_by.is_some()
            || self.company.is_some()
            || self.custom_property_count > 0
            || self.comment_count > 0
            || self.revision_count > 0
            || self.rsid_count > 0
            || self.has_printer_settings
            || self.images_with_metadata > 0
            || self.people_count > 0
    }
}

/// Exact item counts removed or resolved by a privacy scrub transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct PrivacyScrubReport {
    /// Number of core property fields cleared in `docProps/core.xml`.
    pub cleared_core_fields: usize,
    /// Number of application property fields cleared/sanitized in `docProps/app.xml`.
    pub cleared_app_fields: usize,
    /// Number of custom properties removed from `docProps/custom.xml`.
    pub removed_custom_properties: usize,
    /// Number of comments removed from `word/comments*.xml` and story markers.
    pub removed_comments: usize,
    /// Number of tracked revisions accepted/resolved and tracking flags cleared.
    pub resolved_revisions: usize,
    /// Number of `w:rsid*` attributes and `<w:rsid*>` elements stripped.
    pub stripped_rsids: usize,
    /// Number of printer settings parts/elements and `<w:saveThroughXslt>` tags removed.
    pub removed_printer_settings: usize,
    /// Number of embedded JPEG/PNG images whose metadata was losslessly stripped.
    pub scrubbed_images: usize,
    /// Number of `word/people.xml` identities and modern comment author/provider fields scrubbed.
    #[serde(default)]
    pub removed_people: usize,
}
