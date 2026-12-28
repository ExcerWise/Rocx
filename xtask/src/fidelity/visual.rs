pub use rocx_fidelity_core::visual::{
    RenderedBaseline, VisualCompareOptions, VisualComparison, compare_pdf_against_baseline,
    prepare_baseline_pdf,
};

#[cfg(test)]
pub use rocx_fidelity_core::visual::{
    LineXShiftSample, PositionedLine, TILE_SIZE_PX, compare_pdfs, compare_rendered_pages,
    compare_rendered_pages_with_budget, compute_line_x_shifts, compute_pixel_diff_pct,
    compute_ssim, compute_text_similarity, compute_worst_tile_ssim,
    extract_pdf_page_texts_and_lines, is_blank_page, is_page_size_mismatch, normalize_text,
    pad_to_union, premul_to_straight_rgba, rasterize_pdf,
};
