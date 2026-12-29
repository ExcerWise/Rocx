//! Pure row layout, drag-target hit-testing, and move operations for Classic toolbars.

use gpui_kit::{Bounds, Pixels, Point};

/// Default canonical ordering of Classic toolbars (one toolbar per row).
pub const DEFAULT_CLASSIC_TOOLBAR_IDS: &[&str] =
    &["standard", "formatting", "reviewing", "redaction"];

/// Minimum pointer movement in logical pixels before a non-button press becomes a drag.
pub const CLASSIC_TOOLBAR_DRAG_THRESHOLD_PX: f32 = 4.0;

/// Fraction of row height at the top/bottom edges that targets inserting a new row.
const NEW_ROW_EDGE_BAND_FRACTION: f32 = 0.22;

/// Returns the default Classic toolbar row layout (`[["standard"], ["formatting"], ["reviewing"]]`).
#[must_use]
pub fn default_classic_toolbar_rows() -> Vec<Vec<String>> {
    DEFAULT_CLASSIC_TOOLBAR_IDS
        .iter()
        .map(|id| vec![(*id).to_owned()])
        .collect()
}

/// Sanitizes a persisted Classic toolbar row layout:
/// - keeps only known toolbar IDs (`standard`, `formatting`, `reviewing`)
/// - removes duplicates (preserving first occurrence)
/// - drops empty rows
/// - appends any missing known toolbar on its own row at the end
#[must_use]
pub fn sanitize_classic_toolbar_rows(rows: &[Vec<String>]) -> Vec<Vec<String>> {
    let mut seen = Vec::<&'static str>::with_capacity(DEFAULT_CLASSIC_TOOLBAR_IDS.len());
    let mut out = Vec::<Vec<String>>::new();

    for row in rows {
        let mut clean_row = Vec::new();
        for id in row {
            if let Some(&known) = DEFAULT_CLASSIC_TOOLBAR_IDS
                .iter()
                .find(|&&k| k == id.as_str())
                && !seen.contains(&known)
            {
                seen.push(known);
                clean_row.push(known.to_owned());
            }
        }
        if !clean_row.is_empty() {
            out.push(clean_row);
        }
    }

    for &known in DEFAULT_CLASSIC_TOOLBAR_IDS {
        if !seen.contains(&known) {
            out.push(vec![known.to_owned()]);
        }
    }

    out
}

/// Destination computed while dragging a Classic toolbar across dock rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarDropTarget {
    /// Insert into existing `row_idx` at column slot `col_idx` (before adjusting for removal).
    InsertInRow { row_idx: usize, col_idx: usize },
    /// Insert as a brand-new row at index `row_idx` (before adjusting for removal).
    InsertNewRow { row_idx: usize },
}

/// Active pointer-drag state for rearranging Classic toolbars.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassicToolbarDragState {
    pub toolbar_id: &'static str,
    pub start_pos: Point<Pixels>,
    pub current_pos: Point<Pixels>,
    pub active: bool,
    pub target: Option<ToolbarDropTarget>,
}

impl ClassicToolbarDragState {
    /// Creates a pending (inactive) toolbar drag state at the initial left-button press position.
    #[must_use]
    pub fn pending(toolbar_id: &'static str, start_pos: Point<Pixels>) -> Self {
        Self {
            toolbar_id,
            start_pos,
            current_pos: start_pos,
            active: false,
            target: None,
        }
    }

    /// Updates pointer position and activates dragging once movement exceeds the drag threshold.
    pub fn update_pointer(&mut self, pos: Point<Pixels>) -> bool {
        self.current_pos = pos;
        if !self.active {
            let dx = f32::from(pos.x - self.start_pos.x);
            let dy = f32::from(pos.y - self.start_pos.y);
            if dx.hypot(dy) >= CLASSIC_TOOLBAR_DRAG_THRESHOLD_PX {
                self.active = true;
            }
        }
        self.active
    }
}

/// Applies moving `toolbar_id` to `target` in `rows`, returning a sanitized row layout.
#[must_use]
pub fn apply_toolbar_move(
    rows: &[Vec<String>],
    toolbar_id: &str,
    target: ToolbarDropTarget,
) -> Vec<Vec<String>> {
    let mut sanitized = sanitize_classic_toolbar_rows(rows);
    let Some((src_row, src_col)) = sanitized
        .iter()
        .enumerate()
        .find_map(|(r, row)| row.iter().position(|id| id == toolbar_id).map(|c| (r, c)))
    else {
        return sanitized;
    };

    let moving = sanitized[src_row].remove(src_col);
    let src_row_now_empty = sanitized[src_row].is_empty();

    match target {
        ToolbarDropTarget::InsertInRow { row_idx, col_idx } => {
            if row_idx >= sanitized.len() {
                if src_row_now_empty {
                    sanitized.remove(src_row);
                }
                sanitized.push(vec![moving]);
            } else {
                let mut insert_col = col_idx;
                if row_idx == src_row && src_col < insert_col {
                    insert_col = insert_col.saturating_sub(1);
                }
                insert_col = insert_col.min(sanitized[row_idx].len());
                sanitized[row_idx].insert(insert_col, moving);
                if src_row_now_empty && src_row != row_idx {
                    sanitized.remove(src_row);
                }
            }
        }
        ToolbarDropTarget::InsertNewRow { row_idx } => {
            let mut insert_row = row_idx.min(sanitized.len());
            if src_row_now_empty {
                sanitized.remove(src_row);
                if src_row < insert_row {
                    insert_row = insert_row.saturating_sub(1);
                }
            }
            insert_row = insert_row.min(sanitized.len());
            sanitized.insert(insert_row, vec![moving]);
        }
    }

    sanitize_classic_toolbar_rows(&sanitized)
}

/// Computes the live [`ToolbarDropTarget`] from recorded row bounds and toolbar item bounds.
///
/// - `row_bounds`: `(row_idx, bounds)` for each rendered dock row (sorted top-to-bottom).
/// - `toolbar_bounds`: `(row_idx, col_idx, toolbar_id, bounds)` for each visible toolbar container.
#[must_use]
pub fn compute_toolbar_drop_target(
    row_bounds: &[(usize, Bounds<Pixels>)],
    toolbar_bounds: &[(usize, usize, String, Bounds<Pixels>)],
    cursor: Point<Pixels>,
    dragged_id: &str,
) -> Option<ToolbarDropTarget> {
    if row_bounds.is_empty() {
        return None;
    }

    let cy = f32::from(cursor.y);
    let cx = f32::from(cursor.x);

    let first = row_bounds.first()?;
    if cy < f32::from(first.1.origin.y) {
        return Some(ToolbarDropTarget::InsertNewRow { row_idx: first.0 });
    }
    let last = row_bounds.last()?;
    if cy > f32::from(last.1.origin.y + last.1.size.height) {
        return Some(ToolbarDropTarget::InsertNewRow {
            row_idx: last.0 + 1,
        });
    }

    for &(row_idx, r_bounds) in row_bounds {
        let top = f32::from(r_bounds.origin.y);
        let height = f32::from(r_bounds.size.height).max(1.0);
        let bottom = top + height;
        if cy < top || cy > bottom {
            continue;
        }

        let rel_y = (cy - top) / height;
        let row_toolbars: Vec<&(usize, usize, String, Bounds<Pixels>)> = toolbar_bounds
            .iter()
            .filter(|(r, _, _, _)| *r == row_idx)
            .collect();
        let solo_dragged_row = row_toolbars.len() == 1 && row_toolbars[0].2 == dragged_id;

        if rel_y < NEW_ROW_EDGE_BAND_FRACTION {
            return Some(ToolbarDropTarget::InsertNewRow { row_idx });
        }
        if rel_y > 1.0 - NEW_ROW_EDGE_BAND_FRACTION {
            return Some(ToolbarDropTarget::InsertNewRow {
                row_idx: row_idx + 1,
            });
        }
        if solo_dragged_row {
            return Some(ToolbarDropTarget::InsertInRow {
                row_idx,
                col_idx: 0,
            });
        }

        let mut col_idx = 0usize;
        for entry in &row_toolbars {
            let mid_x = f32::from(entry.3.origin.x) + f32::from(entry.3.size.width) * 0.5;
            if cx >= mid_x {
                col_idx = entry.1 + 1;
            }
        }
        return Some(ToolbarDropTarget::InsertInRow { row_idx, col_idx });
    }

    // Cursor fell in a gap between rows: find nearest row boundary.
    for pair in row_bounds.windows(2) {
        let prev_bottom = f32::from(pair[0].1.origin.y + pair[0].1.size.height);
        let next_top = f32::from(pair[1].1.origin.y);
        if cy >= prev_bottom && cy <= next_top {
            return Some(ToolbarDropTarget::InsertNewRow { row_idx: pair[1].0 });
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px, size};

    fn make_bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn rows(spec: &[&[&str]]) -> Vec<Vec<String>> {
        spec.iter()
            .map(|r| r.iter().map(|s| (*s).to_owned()).collect())
            .collect()
    }

    #[test]
    fn sanitize_deduplicates_drops_unknowns_and_appends_missing() {
        let raw = rows(&[&["formatting", "unknown", "formatting"], &[], &["standard"]]);
        assert_eq!(
            sanitize_classic_toolbar_rows(&raw),
            rows(&[
                &["formatting"],
                &["standard"],
                &["reviewing"],
                &["redaction"]
            ])
        );
    }

    #[test]
    fn apply_move_reorders_rows_and_combines_onto_same_row() {
        let start = default_classic_toolbar_rows();

        // Move reviewing above standard as new row.
        let moved_top = apply_toolbar_move(
            &start,
            "reviewing",
            ToolbarDropTarget::InsertNewRow { row_idx: 0 },
        );
        assert_eq!(
            moved_top,
            rows(&[
                &["reviewing"],
                &["standard"],
                &["formatting"],
                &["redaction"]
            ])
        );

        // Combine formatting next to standard on row 0.
        let merged_two = apply_toolbar_move(
            &start,
            "formatting",
            ToolbarDropTarget::InsertInRow {
                row_idx: 0,
                col_idx: 1,
            },
        );
        assert_eq!(
            merged_two,
            rows(&[&["standard", "formatting"], &["reviewing"], &["redaction"]])
        );

        // Combine three onto row 0.
        let merged_three = apply_toolbar_move(
            &merged_two,
            "reviewing",
            ToolbarDropTarget::InsertInRow {
                row_idx: 0,
                col_idx: 2,
            },
        );
        assert_eq!(
            merged_three,
            rows(&[&["standard", "formatting", "reviewing"], &["redaction"]])
        );

        // Reorder within same row: move standard to end.
        let reordered = apply_toolbar_move(
            &merged_three,
            "standard",
            ToolbarDropTarget::InsertInRow {
                row_idx: 0,
                col_idx: 3,
            },
        );
        assert_eq!(
            reordered,
            rows(&[&["formatting", "reviewing", "standard"], &["redaction"]])
        );

        // Split formatting back to a new row below.
        let split_below = apply_toolbar_move(
            &reordered,
            "formatting",
            ToolbarDropTarget::InsertNewRow { row_idx: 1 },
        );
        assert_eq!(
            split_below,
            rows(&[&["reviewing", "standard"], &["formatting"], &["redaction"]])
        );
    }

    #[test]
    fn apply_move_handles_noop_and_unknown_toolbar_safely() {
        let start = default_classic_toolbar_rows();
        assert_eq!(
            apply_toolbar_move(
                &start,
                "standard",
                ToolbarDropTarget::InsertInRow {
                    row_idx: 0,
                    col_idx: 0
                }
            ),
            start
        );
        assert_eq!(
            apply_toolbar_move(
                &start,
                "missing",
                ToolbarDropTarget::InsertNewRow { row_idx: 0 }
            ),
            start
        );
    }

    #[test]
    fn compute_drop_target_covers_above_below_edges_and_midpoints() {
        let row_bounds = vec![
            (0, make_bounds(0.0, 100.0, 800.0, 40.0)),
            (1, make_bounds(0.0, 140.0, 800.0, 40.0)),
        ];
        let tb_bounds = vec![
            (
                0,
                0,
                "standard".to_owned(),
                make_bounds(0.0, 100.0, 300.0, 40.0),
            ),
            (
                0,
                1,
                "reviewing".to_owned(),
                make_bounds(300.0, 100.0, 200.0, 40.0),
            ),
            (
                1,
                0,
                "formatting".to_owned(),
                make_bounds(0.0, 140.0, 500.0, 40.0),
            ),
        ];

        assert_eq!(
            compute_toolbar_drop_target(
                &row_bounds,
                &tb_bounds,
                point(px(100.0), px(80.0)),
                "formatting"
            ),
            Some(ToolbarDropTarget::InsertNewRow { row_idx: 0 })
        );
        assert_eq!(
            compute_toolbar_drop_target(
                &row_bounds,
                &tb_bounds,
                point(px(100.0), px(200.0)),
                "standard"
            ),
            Some(ToolbarDropTarget::InsertNewRow { row_idx: 2 })
        );
        // Top edge band of row 0 -> new row 0
        assert_eq!(
            compute_toolbar_drop_target(
                &row_bounds,
                &tb_bounds,
                point(px(100.0), px(104.0)),
                "formatting"
            ),
            Some(ToolbarDropTarget::InsertNewRow { row_idx: 0 })
        );
        // Middle of row 0 before midpoint of standard -> col 0
        assert_eq!(
            compute_toolbar_drop_target(
                &row_bounds,
                &tb_bounds,
                point(px(50.0), px(120.0)),
                "formatting"
            ),
            Some(ToolbarDropTarget::InsertInRow {
                row_idx: 0,
                col_idx: 0
            })
        );
        // Middle of row 0 between standard (mid 150) and reviewing (mid 400) -> col 1
        assert_eq!(
            compute_toolbar_drop_target(
                &row_bounds,
                &tb_bounds,
                point(px(250.0), px(120.0)),
                "formatting"
            ),
            Some(ToolbarDropTarget::InsertInRow {
                row_idx: 0,
                col_idx: 1
            })
        );
        // Middle of row 0 past reviewing midpoint -> col 2
        assert_eq!(
            compute_toolbar_drop_target(
                &row_bounds,
                &tb_bounds,
                point(px(600.0), px(120.0)),
                "formatting"
            ),
            Some(ToolbarDropTarget::InsertInRow {
                row_idx: 0,
                col_idx: 2
            })
        );
        // Empty bounds -> None
        assert_eq!(
            compute_toolbar_drop_target(&[], &[], point(px(10.0), px(10.0)), "standard"),
            None
        );
    }

    #[test]
    fn drag_state_respects_threshold() {
        let mut drag = ClassicToolbarDragState::pending("standard", point(px(10.0), px(10.0)));
        assert!(!drag.active);
        assert!(!drag.update_pointer(point(px(12.0), px(12.0))));
        assert!(drag.update_pointer(point(px(15.0), px(10.0))));
        assert!(drag.active);
    }
}
