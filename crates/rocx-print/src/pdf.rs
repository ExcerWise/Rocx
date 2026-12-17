use std::collections::BTreeMap;

use rocx_contracts::{PrintColorMode, PrintCommentsMode};
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_io::export_display_lists_to_pdf;
use rocx_paint_ir::PageDisplayList;

use crate::color::apply_print_color_mode;
use crate::comments::{PrintableCommentItem, apply_print_comments_mode};
use crate::imposition::{
    ImpositionMode, compute_imposition_budget, enforce_post_copy_budget,
    impose_display_lists_checked,
};
use crate::range::{PrintParity, build_single_copy_plan};
use crate::{PrintError, PrintPipelineConfig};

/// Renders a non-empty slice of [`PageDisplayList`] records into a vector PDF byte stream
/// using [`DiscoveryMode::BundledOnly`] fonts.
///
/// Rejects empty page slices and pages with non-finite or non-positive dimensions.
/// Safely skips non-finite/non-positive stroke widths and malformed/non-`MoveTo` paths,
/// keeps clip/transform/opacity push/pop depth balanced across every page, and wraps PDF building
/// and serialization in `std::panic::catch_unwind`.
pub fn render_display_lists_to_pdf(pages: &[PageDisplayList]) -> Result<Vec<u8>, PrintError> {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    render_display_lists_to_pdf_with_fonts(pages, &fonts)
}

/// Renders a non-empty slice of [`PageDisplayList`] records into a vector PDF byte stream
/// using glyph outlines from `fonts`.
///
/// Rejects empty page slices and pages with non-finite or non-positive dimensions.
/// Safely skips non-finite/non-positive stroke widths and malformed/non-`MoveTo` paths,
/// keeps clip/transform/opacity push/pop depth balanced across every page, and wraps PDF building
/// and serialization in `std::panic::catch_unwind`.
pub fn render_display_lists_to_pdf_with_fonts(
    pages: &[PageDisplayList],
    fonts: &FontRegistry,
) -> Result<Vec<u8>, PrintError> {
    export_display_lists_to_pdf(pages, fonts).map_err(|err| PrintError::PdfBuild(err.to_string()))
}

/// Applies comment rendering, color mode transformation, page range selection, parity filtering,
/// per-copy imposition, copy collation, and [`crate::MAX_PRINT_PAGES`] enforcement before rendering
/// the imposed sheets into PDF bytes.
pub fn build_print_pdf_with_comments(
    pages: &[PageDisplayList],
    comments: &[PrintableCommentItem],
    fonts: &FontRegistry,
    config: &PrintPipelineConfig,
) -> Result<Vec<u8>, PrintError> {
    let single_copy_plan = build_single_copy_plan(&config.job, pages.len())?;
    let copies = usize::try_from(config.job.copies)
        .map_err(|_| PrintError::TooManyCopies(config.job.copies))?;

    let needs_comments = config.comments_mode != PrintCommentsMode::None && !comments.is_empty();
    let needs_color = config.color_mode != PrintColorMode::Color;

    if !needs_comments && !needs_color {
        return render_pipeline_sheets(pages, &single_copy_plan, copies, fonts, config);
    }

    let _source_check = compute_imposition_budget(
        pages,
        &single_copy_plan,
        ImpositionMode::Single,
        config.sheet_size,
    )?;

    let (selected_pages, mapped_comments) =
        select_pages_and_remap_comments(pages, comments, &single_copy_plan, config);
    let with_comments = if needs_comments && !mapped_comments.is_empty() {
        apply_print_comments_mode(
            &selected_pages,
            &mapped_comments,
            config.comments_mode,
            fonts,
        )
    } else {
        selected_pages
    };
    let prepared = if needs_color {
        apply_print_color_mode(&with_comments, config.color_mode)
    } else {
        with_comments
    };

    let identity_plan: Vec<usize> = (0..prepared.len()).collect();
    render_pipeline_sheets(&prepared, &identity_plan, copies, fonts, config)
}

/// Applies page range selection, parity filtering, per-copy imposition, copy collation, and
/// [`crate::MAX_PRINT_PAGES`] enforcement before rendering the imposed sheets into PDF bytes.
pub fn build_print_pdf(
    pages: &[PageDisplayList],
    fonts: &FontRegistry,
    config: &PrintPipelineConfig,
) -> Result<Vec<u8>, PrintError> {
    build_print_pdf_with_comments(pages, &[], fonts, config)
}

fn render_pipeline_sheets(
    pages: &[PageDisplayList],
    plan: &[usize],
    copies: usize,
    fonts: &FontRegistry,
    config: &PrintPipelineConfig,
) -> Result<Vec<u8>, PrintError> {
    let per_copy_budget =
        compute_imposition_budget(pages, plan, config.imposition, config.sheet_size)?;
    let _total_budget = enforce_post_copy_budget(per_copy_budget, copies)?;

    let per_copy_sheets =
        impose_display_lists_checked(pages, plan, config.imposition, config.sheet_size)?;

    if copies == 1 {
        return render_display_lists_to_pdf_with_fonts(&per_copy_sheets, fonts);
    }

    let final_sheets = expand_imposed_copies(&per_copy_sheets, copies, config.job.collate);
    render_display_lists_to_pdf_with_fonts(&final_sheets, fonts)
}

fn select_pages_and_remap_comments(
    pages: &[PageDisplayList],
    comments: &[PrintableCommentItem],
    plan: &[usize],
    config: &PrintPipelineConfig,
) -> (Vec<PageDisplayList>, Vec<PrintableCommentItem>) {
    let selected_pages: Vec<PageDisplayList> = plan
        .iter()
        .enumerate()
        .map(|(new_idx, &old_idx)| {
            let mut cloned = pages[old_idx].clone();
            cloned.page_index = new_idx;
            cloned
        })
        .collect();

    if config.job.range_spec.is_none() && config.job.parity == PrintParity::All {
        return (selected_pages, comments.to_vec());
    }

    let mut page_map: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (new_idx, &old_idx) in plan.iter().enumerate() {
        page_map.entry(old_idx).or_default().push(new_idx);
    }

    let mut remapped = Vec::new();
    for item in comments {
        if let Some(new_indices) = page_map.get(&item.page_index) {
            for &new_idx in new_indices {
                let mut cloned = item.clone();
                cloned.page_index = new_idx;
                remapped.push(cloned);
            }
        }
    }

    (selected_pages, remapped)
}

fn expand_imposed_copies(
    per_copy_sheets: &[PageDisplayList],
    copies: usize,
    collate: bool,
) -> Vec<PageDisplayList> {
    let mut expanded = Vec::with_capacity(per_copy_sheets.len() * copies);
    if collate {
        for _ in 0..copies {
            for sheet in per_copy_sheets {
                let mut cloned = sheet.clone();
                cloned.page_index = expanded.len();
                expanded.push(cloned);
            }
        }
    } else {
        for sheet in per_copy_sheets {
            for _ in 0..copies {
                let mut cloned = sheet.clone();
                cloned.page_index = expanded.len();
                expanded.push(cloned);
            }
        }
    }
    expanded
}

#[cfg(test)]
mod tests;
