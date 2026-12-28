use super::{
    BORDERLESS_ALIGN_TOL_PT, BaselineLine, CancellationToken, ColumnProfile, DocParagraph, DocRun,
    DocTable, DocTableCell, DocTableRow, ImportWarning, ImportWarningKind, IoError, LineChunk,
    MAX_PDF_TABLE_COLS, MAX_PDF_TABLE_GRID, Rgba8, ScannedBand, WhitespaceBandOutcome,
    WhitespaceTableBand, empty_doc_paragraph,
};

pub(super) fn scan_aligned_band_rows<'a>(
    lines: &'a [BaselineLine],
    seed_idx: usize,
    used_lines: &[bool],
    typical_pitch: f64,
    cancel: &CancellationToken,
) -> Result<ScannedBand<'a>, IoError> {
    let seed = &lines[seed_idx];
    let mut cols: Vec<ColumnProfile> = seed.chunks.iter().map(ColumnProfile::from_chunk).collect();
    let mut rows: Vec<(usize, Vec<Option<&LineChunk>>)> = Vec::new();
    let initial_row: Vec<Option<&LineChunk>> = seed.chunks.iter().map(Some).collect();
    rows.push((seed_idx, initial_row));

    let mut total_rows = 1_usize;
    let mut multi_chunk_rows = 1_usize;
    let mut last_line_idx = seed_idx;
    let mut end_idx = seed_idx + 1;
    let first_y0 = seed.y0;
    let mut last_y1 = seed.y1;

    while end_idx < lines.len() {
        if (end_idx - seed_idx).is_multiple_of(64) {
            cancel.check()?;
        }
        if used_lines[end_idx] {
            break;
        }
        let line = &lines[end_idx];
        let prev = &lines[last_line_idx];
        let max_fs = prev
            .dominant_font_size
            .max(line.dominant_font_size)
            .max(8.0);
        let max_gap = (typical_pitch * 2.5).max(max_fs * 3.0);
        let dy = line.baseline_y - prev.baseline_y;
        if dy < -0.5 * max_fs || dy > max_gap || line.chunks.len() > MAX_PDF_TABLE_COLS {
            break;
        }

        let is_multi = line.chunks.len() >= 2;
        if !is_multi {
            let has_following_multi = end_idx + 1 < lines.len()
                && !used_lines[end_idx + 1]
                && lines[end_idx + 1].chunks.len() >= 2
                && (lines[end_idx + 1].baseline_y - line.baseline_y) <= max_gap;
            if !has_following_multi {
                break;
            }
        }

        let Some(assigned) = match_chunks_to_columns(&line.chunks, &cols) else {
            break;
        };

        let store_row = total_rows.saturating_mul(cols.len()) <= MAX_PDF_TABLE_GRID;
        let mut row_cells = if store_row {
            vec![None; cols.len()]
        } else {
            Vec::new()
        };
        for (ch, col_idx) in line.chunks.iter().zip(assigned) {
            cols[col_idx].absorb(ch);
            if store_row {
                row_cells[col_idx] = Some(ch);
            }
        }
        if store_row {
            rows.push((end_idx, row_cells));
        }

        total_rows = total_rows.saturating_add(1);
        if is_multi {
            multi_chunk_rows = multi_chunk_rows.saturating_add(1);
        }
        last_y1 = last_y1.max(line.y1);
        last_line_idx = end_idx;
        end_idx += 1;
    }

    Ok(ScannedBand {
        cols,
        rows,
        total_rows,
        multi_chunk_rows,
        end_idx,
        first_y0,
        last_y1,
    })
}

pub(super) fn try_build_whitespace_band(
    lines: &[BaselineLine],
    seed_idx: usize,
    used_lines: &[bool],
    typical_pitch: f64,
    page_dims: (f64, f64),
    cancel: &CancellationToken,
    warnings: &mut Vec<ImportWarning>,
) -> Result<WhitespaceBandOutcome, IoError> {
    let seed = &lines[seed_idx];
    if seed.chunks.len() < 2 || seed.chunks.len() > MAX_PDF_TABLE_COLS {
        return Ok(WhitespaceBandOutcome::NoBand);
    }

    let mut scanned = scan_aligned_band_rows(lines, seed_idx, used_lines, typical_pitch, cancel)?;
    if scanned.multi_chunk_rows < 2 {
        return Ok(WhitespaceBandOutcome::NoBand);
    }

    // Check one immediately preceding line as a potential differently-aligned header row.
    let mut start_idx = seed_idx;
    if seed_idx > 0 && !used_lines[seed_idx - 1] {
        let prev = &lines[seed_idx - 1];
        let max_fs = prev
            .dominant_font_size
            .max(seed.dominant_font_size)
            .max(8.0);
        let max_gap = (typical_pitch * 2.5).max(max_fs * 3.0);
        let dy = seed.baseline_y - prev.baseline_y;
        if dy >= 0.0
            && dy <= max_gap
            && prev.chunks.len() >= 2
            && prev.chunks.len() <= scanned.cols.len()
            && let Some(assigned) = match_header_line_to_columns(&prev.chunks, &scanned.cols)
        {
            let mut header_cells = vec![None; scanned.cols.len()];
            for (ch, col_idx) in prev.chunks.iter().zip(assigned) {
                scanned.cols[col_idx].box_x0 = scanned.cols[col_idx].box_x0.min(ch.x0);
                scanned.cols[col_idx].box_x1 = scanned.cols[col_idx].box_x1.max(ch.x1);
                header_cells[col_idx] = Some(ch);
            }
            scanned.rows.insert(0, (seed_idx - 1, header_cells));
            scanned.total_rows = scanned.total_rows.saturating_add(1);
            scanned.first_y0 = scanned.first_y0.min(prev.y0);
            start_idx = seed_idx - 1;
        }
    }

    // Narrow strips of tiny marginal glyphs around a prose block often come
    // from rotated image credits, not two columns of tabular data.
    if scanned.cols.len() >= 3
        && [0, scanned.cols.len() - 1].into_iter().all(|index| {
            scanned
                .rows
                .iter()
                .filter_map(|(_, cells)| cells.get(index)?.as_ref())
                .all(|chunk| {
                    chunk.x1 - chunk.x0 <= 14.0 && chunk.runs.iter().all(|r| r.font_size_pt < 8.0)
                })
        })
    {
        return Ok(WhitespaceBandOutcome::RejectedSkipTo(scanned.end_idx));
    }
    let band_height = (scanned.last_y1 - scanned.first_y0).max(0.0);
    if is_prose_columns_false_positive(&scanned.cols, scanned.total_rows, band_height, page_dims.1)
    {
        return Ok(WhitespaceBandOutcome::RejectedSkipTo(scanned.end_idx));
    }

    if scanned
        .total_rows
        .checked_mul(scanned.cols.len())
        .is_none_or(|cells| cells > MAX_PDF_TABLE_GRID)
    {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("word/document.xml".to_owned()),
            message: format!(
                "skipped borderless PDF table exceeding MAX_PDF_TABLE_GRID ({MAX_PDF_TABLE_GRID})"
            ),
        });
        return Ok(WhitespaceBandOutcome::RejectedSkipTo(scanned.end_idx));
    }

    let x0 = scanned
        .cols
        .iter()
        .map(|c| c.box_x0)
        .fold(f64::INFINITY, f64::min);
    let x1 = scanned
        .cols
        .iter()
        .map(|c| c.box_x1)
        .fold(f64::NEG_INFINITY, f64::max);
    let col_widths_pt = compute_borderless_col_widths(&scanned.cols, page_dims.0);

    let mut consumed_orig_indices = Vec::new();
    let mut doc_rows = Vec::with_capacity(scanned.rows.len());
    for (_, row_chunks) in scanned.rows {
        let mut cells = Vec::with_capacity(scanned.cols.len());
        for (c_idx, chunk_opt) in row_chunks.into_iter().enumerate() {
            let paragraphs = match chunk_opt {
                Some(ch) => {
                    consumed_orig_indices.extend_from_slice(&ch.orig_indices);
                    vec![chunk_to_cell_paragraph(ch, &scanned.cols[c_idx])]
                }
                None => vec![empty_doc_paragraph()],
            };
            cells.push(DocTableCell {
                col_span: 1,
                v_merge: None,
                paragraphs,
                top_border: None,
                bottom_border: None,
            });
        }
        doc_rows.push(DocTableRow { cells });
    }

    Ok(WhitespaceBandOutcome::Accepted {
        start_idx,
        end_idx: scanned.end_idx,
        band: WhitespaceTableBand {
            x0,
            y0: scanned.first_y0,
            x1,
            y1: scanned.last_y1,
            table: DocTable {
                ruled: false,
                border_color: Rgba8::BLACK,
                indent_left_pt: 0.0,
                col_widths_pt,
                rows: doc_rows,
            },
            consumed_orig_indices,
        },
    })
}

pub(super) fn match_chunks_to_columns(
    chunks: &[LineChunk],
    cols: &[ColumnProfile],
) -> Option<Vec<usize>> {
    let mut assigned = Vec::with_capacity(chunks.len());
    let mut min_col = 0_usize;

    for ch in chunks {
        let mut found = None;
        for (c_idx, col) in cols.iter().enumerate().skip(min_col) {
            if !col.allows_chunk(ch) {
                continue;
            }
            let clear_prev = c_idx == 0 || ch.x0 > cols[c_idx - 1].box_x1 - 2.0;
            let clear_next = c_idx + 1 >= cols.len() || ch.x1 < cols[c_idx + 1].box_x0 + 2.0;
            if clear_prev && clear_next {
                found = Some(c_idx);
                break;
            }
        }
        let col_idx = found?;
        assigned.push(col_idx);
        min_col = col_idx + 1;
    }

    Some(assigned)
}

pub(super) fn match_header_line_to_columns(
    chunks: &[LineChunk],
    cols: &[ColumnProfile],
) -> Option<Vec<usize>> {
    let mut assigned = Vec::with_capacity(chunks.len());
    let mut min_col = 0_usize;

    for ch in chunks {
        let mut found = None;
        let ch_cx = 0.5 * (ch.x0 + ch.x1);
        for (c_idx, col) in cols.iter().enumerate().skip(min_col) {
            let left_bound = if c_idx == 0 {
                col.box_x0 - 24.0
            } else {
                0.5 * (cols[c_idx - 1].box_x1 + col.box_x0)
            };
            let right_bound = if c_idx + 1 >= cols.len() {
                col.box_x1 + 24.0
            } else {
                0.5 * (col.box_x1 + cols[c_idx + 1].box_x0)
            };
            let in_slot = ch_cx >= left_bound && ch_cx <= right_bound;
            let clear_prev = c_idx == 0 || ch.x0 > cols[c_idx - 1].box_x1 - 2.0;
            let clear_next = c_idx + 1 >= cols.len() || ch.x1 < cols[c_idx + 1].box_x0 + 2.0;
            if in_slot && clear_prev && clear_next {
                found = Some(c_idx);
                break;
            }
        }
        let col_idx = found?;
        assigned.push(col_idx);
        min_col = col_idx + 1;
    }

    Some(assigned)
}

pub(super) fn is_prose_columns_false_positive(
    cols: &[ColumnProfile],
    row_count: usize,
    band_height: f64,
    page_height_pt: f64,
) -> bool {
    if cols.len() < 2 {
        return true;
    }
    let total_words: usize = cols.iter().map(|c| c.total_words).sum();
    let total_chunks: usize = cols.iter().map(|c| c.chunk_count).sum();
    let avg_words = if total_chunks == 0 {
        0.0
    } else {
        total_words as f64 / total_chunks as f64
    };

    if cols.len() == 2 {
        let col1 = &cols[1];
        let right_aligned_numeric = col1.x1_spread() <= BORDERLESS_ALIGN_TOL_PT
            && col1.x0_spread() > BORDERLESS_ALIGN_TOL_PT;
        let center_aligned_varying = col1.cx_spread() <= BORDERLESS_ALIGN_TOL_PT
            && col1.x0_spread() > BORDERLESS_ALIGN_TOL_PT
            && col1.x1_spread() > BORDERLESS_ALIGN_TOL_PT;
        let compact_height = band_height < page_height_pt * 0.45;
        return !(compact_height
            && avg_words <= 5.0
            && (right_aligned_numeric || center_aligned_varying));
    }

    let tall_band = band_height >= page_height_pt * 0.70 && row_count >= 12;
    let all_left_aligned = cols
        .iter()
        .all(|c| c.x0_spread() <= BORDERLESS_ALIGN_TOL_PT);
    tall_band && all_left_aligned && avg_words >= 6.0
}

pub(super) fn compute_borderless_col_widths(
    cols: &[ColumnProfile],
    page_width_pt: f64,
) -> Vec<f64> {
    let mut bounds = Vec::with_capacity(cols.len() + 1);
    let left_pad = 5.4;
    let first_edge = (cols[0].box_x0 - left_pad).max(0.0);
    bounds.push(first_edge);

    for pair in cols.windows(2) {
        let mid = 0.5 * (pair[0].box_x1 + pair[1].box_x0);
        bounds.push(mid);
    }

    let last_edge =
        (cols[cols.len() - 1].box_x1 + left_pad).min(page_width_pt.max(first_edge + 24.0));
    bounds.push(last_edge);

    bounds.windows(2).map(|w| (w[1] - w[0]).max(12.0)).collect()
}

pub(super) fn chunk_to_cell_paragraph(ch: &LineChunk, col: &ColumnProfile) -> DocParagraph {
    let align = if col.cx_spread() <= BORDERLESS_ALIGN_TOL_PT
        && col.x0_spread() > BORDERLESS_ALIGN_TOL_PT
        && col.x1_spread() > BORDERLESS_ALIGN_TOL_PT
    {
        Some("center")
    } else if col.x1_spread() <= BORDERLESS_ALIGN_TOL_PT
        && col.x0_spread() > BORDERLESS_ALIGN_TOL_PT
    {
        Some("right")
    } else {
        None
    };

    let runs: Vec<DocRun> = ch.runs.clone();
    DocParagraph {
        heading_level: None,
        is_ocr_layer: !runs.is_empty() && runs.iter().all(|r| r.hidden),
        runs,
        align,
        indent_left_pt: 0.0,
        indent_hanging_pt: 0.0,
        indent_first_line_pt: 0.0,
        line_spacing_pt: None,
        space_before_pt: 0.0,
        space_after_pt: 0.0,
        top_border: None,
        bottom_border: None,
    }
}
