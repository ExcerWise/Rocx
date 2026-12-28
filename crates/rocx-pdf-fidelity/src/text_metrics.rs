//! First-import text accuracy, reading-order alignment, and round-trip text survival metrics.

use rocx_fidelity_core::visual::{compute_text_similarity, normalize_text};
use rocx_store::{OoxmlPackage, semantic_digest};
use serde::{Deserialize, Serialize};

const MIN_NONEMPTY_BASELINE_CHARS: usize = 5;
const MAX_LCS_TOKENS: usize = 400;

const fn default_true() -> bool {
    true
}

/// Comparison between text extracted directly from the source PDF and Rocx's first import.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FirstImportTextComparison {
    pub baseline_chars: usize,
    pub imported_chars: usize,
    pub char_ratio: f64,
    pub token_dice: f64,
    pub ordered_match_ratio: f64,
    pub exact_match: bool,
    pub scanned_baseline: bool,
    #[serde(default)]
    pub imported_object_markers: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_diff_excerpt: Option<String>,
}

/// Comparison between Rocx's first import and the reload of Rocx's re-exported PDF.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextRoundtripComparison {
    pub first_import_chars: usize,
    pub reload_chars: usize,
    pub exact_match: bool,
    pub token_dice: f64,
    #[serde(default)]
    pub first_import_object_markers: usize,
    #[serde(default)]
    pub reload_object_markers: usize,
    #[serde(default = "default_true")]
    pub object_markers_match: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_diff_excerpt: Option<String>,
}

/// Counts `U+FFFC` (`\u{FFFC}`) inline object/image placeholders in `package`.
#[must_use]
pub fn package_object_marker_count(package: &OoxmlPackage) -> usize {
    let digest = semantic_digest(package);
    digest
        .stories
        .iter()
        .flat_map(|story| story.paragraphs.iter())
        .flat_map(|paragraph| paragraph.text.chars())
        .filter(|&ch| ch == '\u{FFFC}')
        .count()
}

/// Extracts whitespace-collapsed story text matching `corpus_roundtrip.rs`, excluding `U+FFFC`
/// object/image placeholders (tracked separately via [`package_object_marker_count`]).
#[must_use]
pub fn normalized_package_text(package: &OoxmlPackage) -> String {
    let digest = semantic_digest(package);
    let joined = digest
        .stories
        .iter()
        .flat_map(|story| story.paragraphs.iter())
        .map(|paragraph| paragraph.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .replace('\u{FFFC}', " ");
    normalize_text(&joined)
}

/// Compares original PDF text (`baseline_raw`) against Rocx's first-import `package`.
#[must_use]
pub fn compare_first_import_text(
    baseline_raw: &str,
    package: &OoxmlPackage,
) -> FirstImportTextComparison {
    let before = normalize_text(baseline_raw);
    let after = normalized_package_text(package);
    let mut cmp = compare_first_import_normalized(&before, &after);
    cmp.imported_object_markers = package_object_marker_count(package);
    cmp
}

/// Compares normalized source PDF text against normalized first-import text.
#[must_use]
pub fn compare_first_import_normalized(before: &str, after: &str) -> FirstImportTextComparison {
    let baseline_chars = before.chars().filter(|c| !c.is_whitespace()).count();
    let imported_chars = after.chars().filter(|c| !c.is_whitespace()).count();
    let scanned_baseline = baseline_chars < MIN_NONEMPTY_BASELINE_CHARS;

    if scanned_baseline {
        let exact_match = before == after;
        let token_dice = if imported_chars == 0 {
            1.0
        } else {
            compute_text_similarity(before, after)
        };
        return FirstImportTextComparison {
            baseline_chars,
            imported_chars,
            char_ratio: if baseline_chars == 0 && imported_chars == 0 {
                1.0
            } else {
                0.0
            },
            token_dice,
            ordered_match_ratio: token_dice,
            exact_match,
            scanned_baseline: true,
            imported_object_markers: 0,
            first_diff_excerpt: None,
        };
    }

    let char_ratio = (imported_chars as f64) / (baseline_chars as f64);
    let token_dice = compute_text_similarity(before, after);
    let ordered_match_ratio = compute_ordered_token_ratio(before, after);
    let first_diff_excerpt = first_text_diff(before, after);
    let exact_match = first_diff_excerpt.is_none();

    FirstImportTextComparison {
        baseline_chars,
        imported_chars,
        char_ratio,
        token_dice,
        ordered_match_ratio,
        exact_match,
        scanned_baseline: false,
        imported_object_markers: 0,
        first_diff_excerpt,
    }
}

/// Compares Rocx's first import package text against the reloaded PDF package text.
#[must_use]
pub fn compare_roundtrip_text(
    first_import: &OoxmlPackage,
    reloaded: &OoxmlPackage,
) -> TextRoundtripComparison {
    let before = normalized_package_text(first_import);
    let after = normalized_package_text(reloaded);
    let first_import_object_markers = package_object_marker_count(first_import);
    let reload_object_markers = package_object_marker_count(reloaded);
    let mut cmp = compare_roundtrip_normalized(&before, &after);
    cmp.first_import_object_markers = first_import_object_markers;
    cmp.reload_object_markers = reload_object_markers;
    cmp.object_markers_match = first_import_object_markers == reload_object_markers;
    cmp
}

/// Compares normalized first-import text against normalized reloaded text.
#[must_use]
pub fn compare_roundtrip_normalized(before: &str, after: &str) -> TextRoundtripComparison {
    let first_import_chars = before.chars().filter(|c| !c.is_whitespace()).count();
    let reload_chars = after.chars().filter(|c| !c.is_whitespace()).count();
    let first_diff_excerpt = first_text_diff(before, after);
    let exact_match = first_diff_excerpt.is_none();
    let token_dice = compute_text_similarity(before, after);
    TextRoundtripComparison {
        first_import_chars,
        reload_chars,
        exact_match,
        token_dice,
        first_import_object_markers: 0,
        reload_object_markers: 0,
        object_markers_match: true,
        first_diff_excerpt,
    }
}

/// Computes a bounded longest-common-subsequence token ratio (`0.0..=1.0`) to detect
/// reordered columns or table cells even when bag-of-words Dice similarity is high.
#[must_use]
pub fn compute_ordered_token_ratio(before: &str, after: &str) -> f64 {
    if before == after {
        return 1.0;
    }
    let a: Vec<&str> = before.split_whitespace().take(MAX_LCS_TOKENS).collect();
    let b: Vec<&str> = after.split_whitespace().take(MAX_LCS_TOKENS).collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }

    let mut prev = vec![0usize; b.len() + 1];
    let mut curr = vec![0usize; b.len() + 1];
    for tok_a in &a {
        for (j, tok_b) in b.iter().enumerate() {
            curr[j + 1] = if tok_a == tok_b {
                prev[j] + 1
            } else {
                prev[j + 1].max(curr[j])
            };
        }
        std::mem::swap(&mut prev, &mut curr);
        curr.fill(0);
    }
    let lcs = prev[b.len()];
    (2.0 * (lcs as f64)) / ((a.len() + b.len()) as f64)
}

/// Formats the first character-level difference between two normalized strings.
#[must_use]
pub fn first_text_diff(before: &str, after: &str) -> Option<String> {
    let offset = before
        .chars()
        .zip(after.chars())
        .position(|(a, b)| a != b)
        .or_else(|| {
            let len_a = before.chars().count();
            let len_b = after.chars().count();
            (len_a != len_b).then(|| len_a.min(len_b))
        })?;
    let excerpt = |text: &str| -> String {
        text.chars()
            .skip(offset.saturating_sub(20))
            .take(60)
            .collect()
    };
    Some(format!(
        "char {offset}: {:?} -> {:?}",
        excerpt(before),
        excerpt(after)
    ))
}

#[cfg(test)]
mod tests;
