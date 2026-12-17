use rocx_contracts::{DuplexMode, PrintColorMode, PrintCommentsMode};
use rocx_paint_ir::PageDisplayList;

use crate::PrintError;
use crate::imposition::{ImpositionMode, SheetSize};

/// Maximum UTF-8 character count accepted in a custom page range specification.
pub const MAX_SPEC_CHARS: usize = 500;

/// Maximum copy count accepted for a single print job.
pub const MAX_COPIES: u32 = 999;

/// Maximum total expanded pages permitted across a single print plan.
pub const MAX_PRINT_PAGES: usize = 5000;

/// Odd/even page parity filter applied after page range selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PrintParity {
    /// Include all selected pages.
    #[default]
    All,
    /// Keep only 1-based odd pages (`1, 3, 5, ...` -> indices `0, 2, 4, ...`).
    OddOnly,
    /// Keep only 1-based even pages (`2, 4, 6, ...` -> indices `1, 3, 5, ...`).
    EvenOnly,
}

impl PrintParity {
    fn matches_zero_based_index(self, page_index: usize) -> bool {
        match self {
            Self::All => true,
            Self::OddOnly => page_index.is_multiple_of(2),
            Self::EvenOnly => !page_index.is_multiple_of(2),
        }
    }
}

/// Configuration controlling page selection, parity filtering, copies, and collation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintJobConfig {
    /// Optional Word-style 1-based page range string (`"1-3, 5, 8-"`), or `None` for all pages.
    pub range_spec: Option<String>,
    /// Odd/even parity filter applied to selected pages before expanding copies.
    pub parity: PrintParity,
    /// Number of copies to print (`1..=MAX_COPIES`).
    pub copies: u32,
    /// When `true`, prints `[p1, p2, p1, p2]`; when `false`, prints `[p1, p1, p2, p2]`.
    pub collate: bool,
}

impl Default for PrintJobConfig {
    fn default() -> Self {
        Self {
            range_spec: None,
            parity: PrintParity::All,
            copies: 1,
            collate: true,
        }
    }
}

/// Print pipeline configuration pairing [`PrintJobConfig`] with sheet imposition
/// and hardware/color/comment print options.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PrintPipelineConfig {
    /// Page range, odd/even parity, copy count, and collation settings.
    pub job: PrintJobConfig,
    /// Sheet imposition strategy (`Single`, `NUp`, or `Booklet`).
    pub imposition: ImpositionMode,
    /// Optional explicit output sheet size in typographic points.
    pub sheet_size: Option<SheetSize>,
    /// Optional target OS printer queue name (validated before OS spooler dispatch).
    pub printer_name: Option<String>,
    /// Optional target paper tray / input slot identifier (validated before OS spooler dispatch).
    pub tray: Option<String>,
    /// Physical duplex binding mode (`Simplex`, `LongEdge`, `ShortEdge`).
    pub duplex: DuplexMode,
    /// Color transform mode (`Color`, `Grayscale`, `BlackTextOnly`).
    pub color_mode: PrintColorMode,
    /// Comment printing mode (`None`, `InMargins`, `EndOfPage`, `EndOfDocument`).
    pub comments_mode: PrintCommentsMode,
}

/// Parses a Word-style 1-based page range specification (e.g. `"1-3, 5, 8-"`) into
/// 0-based page indices bounded by `total` and [`MAX_PRINT_PAGES`].
pub fn parse_page_range(spec: &str, total: usize) -> Result<Vec<usize>, PrintError> {
    if total == 0 {
        return Err(PrintError::InvalidRange("document has 0 pages".to_owned()));
    }

    if spec.chars().take(MAX_SPEC_CHARS + 1).count() > MAX_SPEC_CHARS {
        return Err(PrintError::InvalidRange(format!(
            "page range exceeds {MAX_SPEC_CHARS} characters"
        )));
    }

    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(PrintError::InvalidRange(
            "page range specification is empty".to_owned(),
        ));
    }

    let mut pages = Vec::new();
    for raw_segment in trimmed.split(',') {
        append_range_segment(raw_segment.trim(), total, &mut pages)?;
    }

    Ok(pages)
}

fn append_range_segment(
    segment: &str,
    total: usize,
    pages: &mut Vec<usize>,
) -> Result<(), PrintError> {
    if segment.is_empty() {
        return Err(PrintError::InvalidRange(
            "empty segment in page range specification".to_owned(),
        ));
    }

    let (start, end) = if let Some((left_raw, right_raw)) = segment.split_once('-') {
        let left = left_raw.trim();
        let right = right_raw.trim();
        if left.is_empty() || right.contains('-') {
            return Err(PrintError::InvalidRange(format!(
                "invalid page range segment `{segment}`"
            )));
        }

        let start = parse_one_based_page(left, total)?;
        let end = if right.is_empty() {
            total
        } else {
            parse_one_based_page(right, total)?
        };
        if start > end {
            return Err(PrintError::InvalidRange(format!(
                "descending page range `{segment}`"
            )));
        }
        (start, end)
    } else {
        let page = parse_one_based_page(segment, total)?;
        (page, page)
    };

    let count = end - start + 1;
    let new_len = pages.len().saturating_add(count);
    if new_len > MAX_PRINT_PAGES {
        return Err(PrintError::TooManyPages(new_len));
    }

    pages.extend((start - 1)..end);
    Ok(())
}

fn parse_one_based_page(token: &str, total: usize) -> Result<usize, PrintError> {
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_digit()) {
        return Err(PrintError::InvalidRange(format!(
            "invalid page number `{token}`"
        )));
    }

    let page = token.parse::<usize>().map_err(|_| {
        PrintError::InvalidRange(format!("page number `{token}` exceeds supported bounds"))
    })?;
    if page == 0 || page > total {
        return Err(PrintError::InvalidRange(format!(
            "page number {page} out of range 1..={total}"
        )));
    }

    Ok(page)
}

/// Validates job copy bounds and returns the 0-based page selection for a single copy.
pub(crate) fn build_single_copy_plan(
    cfg: &PrintJobConfig,
    total: usize,
) -> Result<Vec<usize>, PrintError> {
    if cfg.copies == 0 {
        return Err(PrintError::InvalidRange(
            "copies must be at least 1".to_owned(),
        ));
    }
    if cfg.copies > MAX_COPIES {
        return Err(PrintError::TooManyCopies(cfg.copies));
    }
    if total == 0 {
        return Err(PrintError::InvalidRange("document has 0 pages".to_owned()));
    }

    let selected = select_pages(cfg, total)?;
    if selected.is_empty() {
        return Err(PrintError::InvalidRange(
            "no pages remain after parity filtering".to_owned(),
        ));
    }

    Ok(selected)
}

/// Builds a bounded 0-based page execution plan applying range parsing, odd/even
/// parity filtering, copy expansion, and collation.
pub fn build_print_plan(cfg: &PrintJobConfig, total: usize) -> Result<Vec<usize>, PrintError> {
    let selected = build_single_copy_plan(cfg, total)?;

    let copies = usize::try_from(cfg.copies).map_err(|_| PrintError::TooManyCopies(cfg.copies))?;
    let expanded_len = selected
        .len()
        .checked_mul(copies)
        .ok_or(PrintError::TooManyPages(usize::MAX))?;
    if expanded_len > MAX_PRINT_PAGES {
        return Err(PrintError::TooManyPages(expanded_len));
    }

    let mut plan = Vec::with_capacity(expanded_len);
    if cfg.collate {
        for _ in 0..copies {
            plan.extend_from_slice(&selected);
        }
    } else {
        for &page_idx in &selected {
            for _ in 0..copies {
                plan.push(page_idx);
            }
        }
    }

    Ok(plan)
}

/// Resolves per-page paper tray identifiers (`Some(explicit)` from `cfg.tray`, else `page.paper_tray_id`).
#[must_use]
pub fn resolve_page_tray_hints(
    pages: &[PageDisplayList],
    cfg: &PrintPipelineConfig,
) -> Vec<Option<String>> {
    let explicit = cfg
        .tray
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    pages
        .iter()
        .map(|page| {
            explicit
                .clone()
                .or_else(|| page.paper_tray_id.map(|id| id.to_string()))
        })
        .collect()
}

/// Resolves the effective job-level tray identifier when `cfg.tray` is set or pages carry section `paperSrc`.
#[must_use]
pub fn resolve_effective_tray(
    pages: &[PageDisplayList],
    cfg: &PrintPipelineConfig,
) -> Option<String> {
    if let Some(explicit) = cfg
        .tray
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(explicit.to_owned());
    }
    pages
        .iter()
        .find_map(|page| page.paper_tray_id.map(|id| id.to_string()))
}

fn select_pages(cfg: &PrintJobConfig, total: usize) -> Result<Vec<usize>, PrintError> {
    if let Some(spec) = &cfg.range_spec {
        let mut pages = parse_page_range(spec, total)?;
        pages.retain(|&idx| cfg.parity.matches_zero_based_index(idx));
        return Ok(pages);
    }

    let expected_count = match cfg.parity {
        PrintParity::All => total,
        PrintParity::OddOnly => total.div_ceil(2),
        PrintParity::EvenOnly => total / 2,
    };
    if expected_count > MAX_PRINT_PAGES {
        return Err(PrintError::TooManyPages(expected_count));
    }

    let pages = (0..total)
        .filter(|&idx| cfg.parity.matches_zero_based_index(idx))
        .collect();
    Ok(pages)
}

#[cfg(test)]
mod tests;
