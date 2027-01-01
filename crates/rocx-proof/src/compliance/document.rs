//! Pure-data document-level snapshot DTOs projected into Layer 1 `rocx-proof`
//! for Scope 3 & Scope 4 compliance auditing (layout, typography, structure, cross-references).

use rocx_contracts::{ComplianceAlignment, ComplianceLineSpacing, NodeId};
use serde::{Deserialize, Serialize};

use crate::compliance::schema::{ComplianceStory, PageNumberFormat, PageNumberLocation};
use crate::language::OwnedRunFormat;

/// Projected section page geometry and pagination metadata for `pageSetup` auditing.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionGeometryInput {
    /// Zero-based section index.
    pub section_index: usize,
    /// First body paragraph ID belonging to this section, used to anchor diagnostics.
    pub anchor_paragraph_id: Option<NodeId>,
    /// Paper width in points (`1 in = 72 pt`).
    pub paper_width_pt: f32,
    /// Paper height in points (`1 in = 72 pt`).
    pub paper_height_pt: f32,
    /// Top margin in points.
    pub margin_top_pt: f32,
    /// Bottom margin in points.
    pub margin_bottom_pt: f32,
    /// Left (or inside when mirrored) margin in points.
    pub margin_left_pt: f32,
    /// Right (or outside when mirrored) margin in points.
    pub margin_right_pt: f32,
    /// Whether `w:mirrorMargins` is enabled.
    pub mirror_margins: bool,
    /// Zero-based index of the first rendered page belonging to this section.
    pub first_page_index: usize,
    /// Number of rendered pages belonging to this section.
    pub page_count: usize,
    /// Whether a `PAGE` field is present in this section's headers or footers.
    pub has_page_number_field: bool,
    /// Detected location of the `PAGE` field, when present.
    pub page_number_location: Option<PageNumberLocation>,
    /// Detected horizontal alignment of the `PAGE` field paragraph, when present.
    pub page_number_alignment: Option<ComplianceAlignment>,
    /// Detected page numbering format (`decimal`, `lowerRoman`), when known.
    pub page_number_format: Option<PageNumberFormat>,
    /// Optional explicit starting page number (`w:pgNumType/@w:start`).
    pub page_number_start: Option<u32>,
}

impl Default for SectionGeometryInput {
    fn default() -> Self {
        Self {
            section_index: 0,
            anchor_paragraph_id: None,
            paper_width_pt: 595.28,
            paper_height_pt: 841.89,
            margin_top_pt: 72.0,
            margin_bottom_pt: 72.0,
            margin_left_pt: 72.0,
            margin_right_pt: 72.0,
            mirror_margins: false,
            first_page_index: 0,
            page_count: 1,
            has_page_number_field: false,
            page_number_location: None,
            page_number_alignment: None,
            page_number_format: None,
            page_number_start: None,
        }
    }
}

/// Owned run slice inside a [`ParagraphComplianceInput`].
#[derive(Debug, Clone, PartialEq)]
pub struct ParagraphRunInput {
    /// Run text content.
    pub text: String,
    /// Optional canonical BCP-47 language tag.
    pub lang: Option<String>,
    /// True when OOXML `w:noProof` suppresses proofing for this run.
    pub no_proof: bool,
    /// Optional resolved character formatting snapshot.
    pub format: Option<OwnedRunFormat>,
}

/// Projected paragraph properties, text runs, and layout metrics for Scope 3/4 auditing.
#[derive(Debug, Clone, PartialEq)]
pub struct ParagraphComplianceInput {
    /// Paragraph node identifier.
    pub paragraph_id: NodeId,
    /// Story containing this paragraph.
    pub story: ComplianceStory,
    /// Zero-based section index containing this paragraph.
    pub section_index: usize,
    /// OOXML style ID (e.g. `"Heading1"`, `"Normal"`, `"Quote"`).
    pub style_id: Option<String>,
    /// Localized or aliased style display name, when available.
    pub style_name: Option<String>,
    /// Effective heading outline level (`1..=9`), `None` for body text.
    pub outline_level: Option<u8>,
    /// Effective horizontal paragraph alignment.
    pub alignment: ComplianceAlignment,
    /// Effective left indentation in points.
    pub indent_left_pt: f32,
    /// Effective right indentation in points.
    pub indent_right_pt: f32,
    /// Effective first-line indentation in points (positive = first line indented).
    pub indent_first_line_pt: f32,
    /// Effective hanging indentation in points (positive = subsequent lines indented).
    pub indent_hanging_pt: f32,
    /// Effective line spacing specification.
    pub line_spacing: ComplianceLineSpacing,
    /// Effective space before paragraph in points.
    pub space_before_pt: f32,
    /// Effective space after paragraph in points.
    pub space_after_pt: f32,
    /// Number of rendered visual lines from `DocumentLayout` (`0` if unmeasured).
    pub laid_out_lines: u32,
    /// Zero-based page index where this paragraph starts, if known.
    pub page_index: Option<usize>,
    /// Ordered paragraph text runs with optional resolved character formatting.
    pub runs: Vec<ParagraphRunInput>,
    /// True when this paragraph carries list numbering (`w:numPr`).
    pub has_list_numbering: bool,
    /// True when this paragraph contains an OOXML/Zotero/Mendeley citation field.
    pub has_citation_field: bool,
    /// Citation keys extracted from native OOXML/Zotero citation fields in this paragraph.
    pub citation_tags: Vec<String>,
    /// True when this paragraph contains an equation (`m:oMath` / `m:oMathPara`).
    pub has_equation: bool,
    /// True when this paragraph contains an inline/anchored image or drawing.
    pub has_image: bool,
    /// True when this paragraph resides inside a table cell.
    pub is_in_table: bool,
    /// True when this paragraph resides inside a table header row (`w:tblHeader`).
    pub is_table_header_row: bool,
}

impl ParagraphComplianceInput {
    /// Concatenates run text across this paragraph.
    #[must_use]
    pub fn full_text(&self) -> String {
        let total: usize = self.runs.iter().map(|r| r.text.len()).sum();
        let mut out = String::with_capacity(total);
        for run in &self.runs {
            out.push_str(&run.text);
        }
        out
    }

    /// Returns `true` when the trimmed paragraph text is empty.
    #[must_use]
    pub fn is_blank(&self) -> bool {
        self.runs.iter().all(|r| r.text.trim().is_empty())
    }
}

/// Complete pure-data document projection consumed by `ComplianceRegistry::check_document_compliance`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DocumentComplianceSnapshot {
    /// Section geometry and pagination entries ordered by section index.
    pub sections: Vec<SectionGeometryInput>,
    /// Ordered paragraphs across body, headers, footers, footnotes, and endnotes.
    pub paragraphs: Vec<ParagraphComplianceInput>,
    /// Count of body tables in the document.
    pub table_count: usize,
    /// Optional explicit table counts indexed by paragraph ID (tables anchored immediately before/in range).
    pub table_paragraph_ids: Vec<NodeId>,
    /// Primary document language hint when no runs carry explicit `w:lang`.
    pub document_language: Option<String>,
}

/// Diagnostic summary counts for compliance checks across all 5 domains.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceAuditCounts {
    /// Number of writing findings.
    pub writing: usize,
    /// Number of orthography findings.
    pub orthography: usize,
    /// Number of typography findings.
    pub typography: usize,
    /// Number of layout findings.
    pub layout: usize,
    /// Number of structure findings.
    pub structure: usize,
}
