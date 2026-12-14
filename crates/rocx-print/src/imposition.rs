use std::collections::BTreeMap;

use rocx_paint_ir::{DisplayCommand, PageDisplayList, Rgba8, StrokeDash, kurbo};

use crate::{MAX_PRINT_PAGES, PrintError};

/// Minimum sheet width or height in typographic points (`1 pt = 1/72 in`).
pub const MIN_SHEET_DIMENSION_PT: f64 = 1.0;

/// Maximum sheet width or height in typographic points (`14_400 pt = 200 in`, ISO 32000-1 limit).
pub const MAX_SHEET_DIMENSION_PT: f64 = 14_400.0;

/// Maximum total source page slots permitted across an imposed print job (including copies).
pub const MAX_IMPOSED_SLOTS: usize = 20_000;

/// Maximum total [`DisplayCommand`] items permitted across all imposed sheets (including copies).
pub const MAX_PRINT_COMMANDS: usize = 1_000_000;

/// Maximum total weighted drawing primitives (commands, glyph positions, path elements)
/// permitted across all imposed sheets (including copies).
pub const MAX_PRINT_PRIMITIVES: usize = 10_000_000;

/// Maximum [`DisplayCommand`] items permitted on any single imposed output sheet.
pub const MAX_SHEET_COMMANDS: usize = 250_000;

/// Maximum weighted drawing primitives permitted on any single imposed output sheet.
pub const MAX_SHEET_PRIMITIVES: usize = 1_000_000;

const DEFAULT_CELL_PADDING_PT: f64 = 6.0;
const CELL_PADDING_RATIO: f64 = 0.04;
const NUP_BORDER_WIDTH_PT: f64 = 0.5;
const NUP_BORDER_COLOR: Rgba8 = Rgba8::rgb(160, 160, 160);
const BOOKLET_FOLD_MARK_WIDTH_PT: f32 = 0.5;
const BOOKLET_FOLD_MARK_COLOR: Rgba8 = Rgba8::rgb(160, 160, 160);
const SHEET_MATCH_EPSILON_PT: f64 = 1e-6;
const MAX_SLOT_STACK_DEPTH: usize = 250;

/// Number of source pages placed onto each physical sheet in N-up imposition.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NUpCount {
    /// Two pages per sheet in a `2 x 1` grid.
    Two = 2,
    /// Four pages per sheet in a `2 x 2` grid.
    Four = 4,
    /// Six pages per sheet in a `3 x 2` grid.
    Six = 6,
    /// Nine pages per sheet in a `3 x 3` grid.
    Nine = 9,
    /// Sixteen pages per sheet in a `4 x 4` grid.
    Sixteen = 16,
}

impl NUpCount {
    /// Returns `(columns, rows)` for this N-up grid layout.
    #[must_use]
    pub const fn grid(self) -> (usize, usize) {
        match self {
            Self::Two => (2, 1),
            Self::Four => (2, 2),
            Self::Six => (3, 2),
            Self::Nine => (3, 3),
            Self::Sixteen => (4, 4),
        }
    }

    /// Returns the slot capacity per imposed sheet (`2`, `4`, `6`, `9`, or `16`).
    #[must_use]
    pub const fn pages_per_sheet(self) -> usize {
        self as usize
    }
}

/// Ordering of source pages across the cells of an N-up sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NUpOrder {
    /// Fill left-to-right along the top row before advancing down.
    #[default]
    LeftToRightTopToBottom,
    /// Fill top-to-bottom down the left column before advancing right.
    TopToBottomLeftToRight,
    /// Fill right-to-left along the top row before advancing down.
    RightToLeftTopToBottom,
}

/// Spine binding edge for saddle-stitch booklet imposition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BookletBinding {
    /// Standard left-edge spine binding (LTR booklets).
    #[default]
    Left,
    /// Mirrored right-edge spine binding (RTL / vertical booklets).
    Right,
}

/// Sheet imposition strategy applied after page range selection and parity filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ImpositionMode {
    /// Emit one source page per output sheet without grid packing.
    #[default]
    Single,
    /// Pack `pages_per_sheet` source pages proportionally onto each sheet.
    NUp {
        /// Grid capacity (`2`, `4`, `6`, `9`, or `16`).
        pages_per_sheet: NUpCount,
        /// Cell filling order on each sheet.
        order: NUpOrder,
        /// Draw a `0.5 pt` hairline border around each populated cell.
        draw_borders: bool,
    },
    /// Pair pages for 2-up saddle-stitch duplex booklet folding.
    Booklet {
        /// Spine binding side (`Left` or `Right`).
        binding: BookletBinding,
        /// Draw a dashed vertical center fold line at the spine.
        draw_fold_marks: bool,
    },
}

/// Target physical sheet dimensions in typographic points (`1/72` inch).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SheetSize {
    /// Sheet width in typographic points.
    pub width_pt: f64,
    /// Sheet height in typographic points.
    pub height_pt: f64,
}

impl SheetSize {
    /// US Letter portrait (`8.5 x 11 in`, `612 x 792 pt`).
    pub const LETTER: Self = Self {
        width_pt: 612.0,
        height_pt: 792.0,
    };

    /// US Letter landscape (`11 x 8.5 in`, `792 x 612 pt`).
    pub const LETTER_LANDSCAPE: Self = Self {
        width_pt: 792.0,
        height_pt: 612.0,
    };

    /// ISO A4 portrait (`210 x 297 mm`, `595.3 x 841.9 pt`).
    pub const A4: Self = Self {
        width_pt: 595.3,
        height_pt: 841.9,
    };

    /// ISO A4 landscape (`297 x 210 mm`, `841.9 x 595.3 pt`).
    pub const A4_LANDSCAPE: Self = Self {
        width_pt: 841.9,
        height_pt: 595.3,
    };

    /// Constructs a validated [`SheetSize`] bounded to `[MIN_SHEET_DIMENSION_PT, MAX_SHEET_DIMENSION_PT]`.
    pub fn new(width_pt: f64, height_pt: f64) -> Result<Self, PrintError> {
        let size = Self {
            width_pt,
            height_pt,
        };
        size.validate()?;
        Ok(size)
    }

    /// Validates that both dimensions are finite, within `[MIN_SHEET_DIMENSION_PT, MAX_SHEET_DIMENSION_PT]`,
    /// and representable as positive finite `f32` PDF coordinates.
    pub fn validate(self) -> Result<(), PrintError> {
        validate_sheet_axis("width_pt", self.width_pt)?;
        validate_sheet_axis("height_pt", self.height_pt)?;
        Ok(())
    }
}

fn validate_sheet_axis(name: &str, value: f64) -> Result<(), PrintError> {
    if !value.is_finite()
        || !(MIN_SHEET_DIMENSION_PT..=MAX_SHEET_DIMENSION_PT).contains(&value)
        || !(value as f32).is_finite()
        || (value as f32) <= 0.0
    {
        return Err(PrintError::InvalidImposition(format!(
            "sheet {name} ({value}) must be finite and within {MIN_SHEET_DIMENSION_PT}..={MAX_SHEET_DIMENSION_PT} pt"
        )));
    }
    Ok(())
}

fn validate_source_page(page: &PageDisplayList, index: usize) -> Result<(), PrintError> {
    let w_ok = page.width_pt.is_finite()
        && page.width_pt > 0.0
        && (page.width_pt as f32).is_finite()
        && (page.width_pt as f32) > 0.0;
    let h_ok = page.height_pt.is_finite()
        && page.height_pt > 0.0
        && (page.height_pt as f32).is_finite()
        && (page.height_pt as f32) > 0.0;
    if !w_ok || !h_ok {
        return Err(PrintError::InvalidImposition(format!(
            "source page {index} has invalid dimensions ({} x {})",
            page.width_pt, page.height_pt
        )));
    }
    Ok(())
}

/// Pair of 0-based page indices `(left_slot, right_slot)` placed on one side of a booklet sheet.
pub type BookletSheetPair = (Option<usize>, Option<usize>);

/// Computes `(left_page, right_page)` 0-based slot pairs for saddle-stitch booklet imposition.
///
/// Pads `page_count` upward to the next multiple of 4 (`None` represents a blank padding half),
/// enforces `padded <= MAX_PRINT_PAGES`, and emits two sheet sides (front then back) per folded
/// physical sheet. [`BookletBinding::Right`] mirrors left/right slot placement on every side.
pub fn booklet_sheet_pairs(
    page_count: usize,
    binding: BookletBinding,
) -> Result<Vec<BookletSheetPair>, PrintError> {
    if page_count == 0 {
        return Ok(Vec::new());
    }

    let padded = page_count
        .checked_next_multiple_of(4)
        .ok_or(PrintError::TooManyPages(usize::MAX))?;
    if padded > MAX_PRINT_PAGES {
        return Err(PrintError::TooManyPages(padded));
    }

    let physical_sheets = padded / 4;
    let mut pairs = Vec::with_capacity(physical_sheets * 2);
    let slot = |idx: usize| (idx < page_count).then_some(idx);

    for sheet in 0..physical_sheets {
        let low = 2 * sheet;
        let high = padded - 1 - 2 * sheet;
        let front = (slot(high), slot(low));
        let back = (slot(low + 1), slot(high - 1));

        match binding {
            BookletBinding::Left => {
                pairs.push(front);
                pairs.push(back);
            }
            BookletBinding::Right => {
                pairs.push((front.1, front.0));
                pairs.push((back.1, back.0));
            }
        }
    }

    Ok(pairs)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ImpositionBudget {
    pub(crate) sheets: usize,
    pub(crate) slots: usize,
    pub(crate) commands: usize,
    pub(crate) primitives: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SourceMetrics {
    raw_commands: usize,
    raw_primitives: usize,
    slot_commands: usize,
    slot_primitives: usize,
}

/// Computes and validates sheet, slot, per-sheet, command, and primitive budgets before any
/// output allocation or command cloning occurs.
pub(crate) fn compute_imposition_budget(
    pages: &[PageDisplayList],
    plan: &[usize],
    mode: ImpositionMode,
    sheet_size: Option<SheetSize>,
) -> Result<ImpositionBudget, PrintError> {
    if pages.is_empty() {
        return Err(PrintError::InvalidRange("document has 0 pages".to_owned()));
    }
    if plan.is_empty() {
        return Err(PrintError::InvalidRange("print plan is empty".to_owned()));
    }
    if let Some(size) = sheet_size {
        size.validate()?;
    }

    let sheets = check_sheet_and_slot_bounds(plan.len(), mode)?;
    let metrics_by_page = collect_unique_page_metrics(pages, plan)?;

    match mode {
        ImpositionMode::Single => compute_single_budget(pages, plan, sheet_size, &metrics_by_page),
        ImpositionMode::NUp {
            pages_per_sheet,
            draw_borders,
            ..
        } => compute_nup_budget(
            plan,
            sheets,
            pages_per_sheet,
            draw_borders,
            &metrics_by_page,
        ),
        ImpositionMode::Booklet {
            binding,
            draw_fold_marks,
        } => compute_booklet_budget(plan, binding, draw_fold_marks, &metrics_by_page),
    }
}

pub(crate) fn enforce_post_copy_budget(
    per_copy: ImpositionBudget,
    copies: usize,
) -> Result<ImpositionBudget, PrintError> {
    let sheets = per_copy
        .sheets
        .checked_mul(copies)
        .ok_or(PrintError::TooManyPages(usize::MAX))?;
    if sheets > MAX_PRINT_PAGES {
        return Err(PrintError::TooManyPages(sheets));
    }

    let slots = per_copy.slots.checked_mul(copies).ok_or_else(|| {
        PrintError::InvalidImposition(format!(
            "imposed slot count overflows maximum ({MAX_IMPOSED_SLOTS})"
        ))
    })?;
    if slots > MAX_IMPOSED_SLOTS {
        return Err(PrintError::InvalidImposition(format!(
            "imposed slot count {slots} exceeds maximum ({MAX_IMPOSED_SLOTS})"
        )));
    }

    let commands = per_copy.commands.checked_mul(copies).ok_or_else(|| {
        PrintError::InvalidImposition(format!(
            "total display command count overflows maximum ({MAX_PRINT_COMMANDS})"
        ))
    })?;
    if commands > MAX_PRINT_COMMANDS {
        return Err(PrintError::InvalidImposition(format!(
            "total display command count {commands} exceeds maximum ({MAX_PRINT_COMMANDS})"
        )));
    }

    let primitives = per_copy.primitives.checked_mul(copies).ok_or_else(|| {
        PrintError::InvalidImposition(format!(
            "total primitive count overflows maximum ({MAX_PRINT_PRIMITIVES})"
        ))
    })?;
    if primitives > MAX_PRINT_PRIMITIVES {
        return Err(PrintError::InvalidImposition(format!(
            "total primitive count {primitives} exceeds maximum ({MAX_PRINT_PRIMITIVES})"
        )));
    }

    Ok(ImpositionBudget {
        sheets,
        slots,
        commands,
        primitives,
    })
}

fn check_sheet_and_slot_bounds(plan_len: usize, mode: ImpositionMode) -> Result<usize, PrintError> {
    let sheets = match mode {
        ImpositionMode::Single => {
            if plan_len > MAX_PRINT_PAGES {
                return Err(PrintError::TooManyPages(plan_len));
            }
            plan_len
        }
        ImpositionMode::NUp {
            pages_per_sheet, ..
        } => {
            let per_sheet = pages_per_sheet.pages_per_sheet();
            let count = plan_len.div_ceil(per_sheet);
            if count > MAX_PRINT_PAGES {
                return Err(PrintError::TooManyPages(count));
            }
            count
        }
        ImpositionMode::Booklet { .. } => {
            let padded = plan_len
                .checked_next_multiple_of(4)
                .ok_or(PrintError::TooManyPages(usize::MAX))?;
            if padded > MAX_PRINT_PAGES {
                return Err(PrintError::TooManyPages(padded));
            }
            padded / 2
        }
    };

    if plan_len > MAX_IMPOSED_SLOTS {
        return Err(PrintError::InvalidImposition(format!(
            "imposed slot count {plan_len} exceeds maximum ({MAX_IMPOSED_SLOTS})"
        )));
    }

    Ok(sheets)
}

fn collect_unique_page_metrics(
    pages: &[PageDisplayList],
    plan: &[usize],
) -> Result<BTreeMap<usize, SourceMetrics>, PrintError> {
    let mut metrics = BTreeMap::new();
    for &idx in plan {
        if metrics.contains_key(&idx) {
            continue;
        }
        let page = pages.get(idx).ok_or_else(|| {
            PrintError::InvalidRange(format!("page index {idx} out of range 0..{}", pages.len()))
        })?;
        validate_source_page(page, idx)?;
        let measured = measure_source_page(page)?;
        metrics.insert(idx, measured);
    }
    Ok(metrics)
}

fn measure_source_page(page: &PageDisplayList) -> Result<SourceMetrics, PrintError> {
    let raw_commands = page.commands.len();
    if raw_commands > MAX_PRINT_COMMANDS {
        return Err(PrintError::InvalidImposition(format!(
            "source page {} raw command count {raw_commands} exceeds maximum ({MAX_PRINT_COMMANDS})",
            page.page_index
        )));
    }

    let mut raw_primitives = 0usize;
    let mut slot_commands = 0usize;
    let mut slot_primitives = 0usize;
    let mut stack = Vec::new();
    for cmd in &page.commands {
        let weight = command_primitive_weight(cmd);
        raw_primitives = raw_primitives.checked_add(weight).ok_or_else(|| {
            PrintError::InvalidImposition("source page primitive count overflow".to_owned())
        })?;
        if step_slot_stack(&mut stack, cmd) {
            slot_commands += 1;
            slot_primitives = slot_primitives.checked_add(weight).ok_or_else(|| {
                PrintError::InvalidImposition("source page primitive count overflow".to_owned())
            })?;
        }
    }

    let closing_pops = stack.len();
    slot_commands = slot_commands.checked_add(closing_pops).ok_or_else(|| {
        PrintError::InvalidImposition("source page command count overflow".to_owned())
    })?;
    slot_primitives = slot_primitives.checked_add(closing_pops).ok_or_else(|| {
        PrintError::InvalidImposition("source page primitive count overflow".to_owned())
    })?;

    if slot_commands > MAX_PRINT_COMMANDS {
        return Err(PrintError::InvalidImposition(format!(
            "source page {} command count {slot_commands} exceeds maximum ({MAX_PRINT_COMMANDS})",
            page.page_index
        )));
    }
    if raw_primitives > MAX_PRINT_PRIMITIVES || slot_primitives > MAX_PRINT_PRIMITIVES {
        return Err(PrintError::InvalidImposition(format!(
            "source page {} primitive count exceeds maximum ({MAX_PRINT_PRIMITIVES})",
            page.page_index
        )));
    }

    Ok(SourceMetrics {
        raw_commands,
        raw_primitives,
        slot_commands,
        slot_primitives,
    })
}

fn command_primitive_weight(cmd: &DisplayCommand) -> usize {
    match cmd {
        DisplayCommand::DrawGlyphRun { glyphs, .. }
        | DisplayCommand::DrawGlyphRunStyled { glyphs, .. } => glyphs.len().max(1),
        DisplayCommand::DrawGlyphRunVariable(run) => run.glyphs.len().max(1),
        DisplayCommand::StrokeGlyphRun(run) => run.glyphs.len().max(1),
        DisplayCommand::FillPath { path, .. }
        | DisplayCommand::StrokePath { path, .. }
        | DisplayCommand::StrokePathStyled { path, .. } => path.elements().len().max(1),
        DisplayCommand::FillPathBrush(fill) => fill.path.elements().len().max(1),
        DisplayCommand::StrokePathBrush(stroke) => stroke.path.elements().len().max(1),
        DisplayCommand::PushClipPath(clip) => clip.path.elements().len().max(1),
        _ => 1,
    }
}

fn step_slot_stack(stack: &mut Vec<SlotStackKind>, cmd: &DisplayCommand) -> bool {
    let kind_opt = match cmd {
        DisplayCommand::PushClip(_) | DisplayCommand::PushClipPath(_) => {
            Some((true, SlotStackKind::Clip))
        }
        DisplayCommand::PushTransform(_) => Some((true, SlotStackKind::Transform)),
        DisplayCommand::PushOpacity(_) => Some((true, SlotStackKind::Opacity)),
        DisplayCommand::PushLayer { .. } => Some((true, SlotStackKind::Layer)),
        DisplayCommand::PopClip => Some((false, SlotStackKind::Clip)),
        DisplayCommand::PopTransform => Some((false, SlotStackKind::Transform)),
        DisplayCommand::PopOpacity => Some((false, SlotStackKind::Opacity)),
        DisplayCommand::PopLayer => Some((false, SlotStackKind::Layer)),
        _ => None,
    };
    match kind_opt {
        Some((true, kind)) => {
            if stack.len() < MAX_SLOT_STACK_DEPTH {
                stack.push(kind);
                true
            } else {
                false
            }
        }
        Some((false, kind)) => {
            if stack.last().copied() == Some(kind) {
                stack.pop();
                true
            } else {
                false
            }
        }
        None => true,
    }
}

fn compute_single_budget(
    pages: &[PageDisplayList],
    plan: &[usize],
    sheet_size: Option<SheetSize>,
    metrics: &BTreeMap<usize, SourceMetrics>,
) -> Result<ImpositionBudget, PrintError> {
    let mut total_cmds = 0usize;
    let mut total_prims = 0usize;
    for &src_idx in plan {
        let src = &pages[src_idx];
        let m = metrics[&src_idx];
        let wrapped = matches!(sheet_size, Some(sz) if !dims_match_sheet(src, sz));
        let (sheet_cmds, sheet_prims) = if wrapped {
            let cmds = m.slot_commands.checked_add(4).ok_or_else(|| {
                PrintError::InvalidImposition("sheet command overflow".to_owned())
            })?;
            let prims = m.slot_primitives.checked_add(4).ok_or_else(|| {
                PrintError::InvalidImposition("sheet primitive overflow".to_owned())
            })?;
            (cmds, prims)
        } else {
            (m.raw_commands, m.raw_primitives)
        };
        check_sheet_limits(sheet_cmds, sheet_prims)?;
        accumulate_total_budget(&mut total_cmds, &mut total_prims, sheet_cmds, sheet_prims)?;
    }

    Ok(ImpositionBudget {
        sheets: plan.len(),
        slots: plan.len(),
        commands: total_cmds,
        primitives: total_prims,
    })
}

fn compute_nup_budget(
    plan: &[usize],
    sheets: usize,
    pages_per_sheet: NUpCount,
    draw_borders: bool,
    metrics: &BTreeMap<usize, SourceMetrics>,
) -> Result<ImpositionBudget, PrintError> {
    let per_sheet = pages_per_sheet.pages_per_sheet();
    let slot_overhead = 4usize + usize::from(draw_borders);
    let mut total_cmds = 0usize;
    let mut total_prims = 0usize;

    for chunk in plan.chunks(per_sheet) {
        let mut sheet_cmds = 0usize;
        let mut sheet_prims = 0usize;
        for &src_idx in chunk {
            let m = metrics[&src_idx];
            sheet_cmds = sheet_cmds
                .checked_add(m.slot_commands)
                .and_then(|v| v.checked_add(slot_overhead))
                .ok_or_else(|| {
                    PrintError::InvalidImposition("sheet command overflow".to_owned())
                })?;
            sheet_prims = sheet_prims
                .checked_add(m.slot_primitives)
                .and_then(|v| v.checked_add(slot_overhead))
                .ok_or_else(|| {
                    PrintError::InvalidImposition("sheet primitive overflow".to_owned())
                })?;
        }
        check_sheet_limits(sheet_cmds, sheet_prims)?;
        accumulate_total_budget(&mut total_cmds, &mut total_prims, sheet_cmds, sheet_prims)?;
    }

    Ok(ImpositionBudget {
        sheets,
        slots: plan.len(),
        commands: total_cmds,
        primitives: total_prims,
    })
}

fn compute_booklet_budget(
    plan: &[usize],
    binding: BookletBinding,
    draw_fold_marks: bool,
    metrics: &BTreeMap<usize, SourceMetrics>,
) -> Result<ImpositionBudget, PrintError> {
    let pairs = booklet_sheet_pairs(plan.len(), binding)?;
    let fold_cmds = usize::from(draw_fold_marks);
    let fold_prims = usize::from(draw_fold_marks) * 2;
    let mut total_cmds = 0usize;
    let mut total_prims = 0usize;

    for &(left_opt, right_opt) in &pairs {
        let mut sheet_cmds = fold_cmds;
        let mut sheet_prims = fold_prims;
        for plan_pos in [left_opt, right_opt].into_iter().flatten() {
            let m = metrics[&plan[plan_pos]];
            sheet_cmds = sheet_cmds
                .checked_add(m.slot_commands)
                .and_then(|v| v.checked_add(4))
                .ok_or_else(|| {
                    PrintError::InvalidImposition("sheet command overflow".to_owned())
                })?;
            sheet_prims = sheet_prims
                .checked_add(m.slot_primitives)
                .and_then(|v| v.checked_add(4))
                .ok_or_else(|| {
                    PrintError::InvalidImposition("sheet primitive overflow".to_owned())
                })?;
        }
        check_sheet_limits(sheet_cmds, sheet_prims)?;
        accumulate_total_budget(&mut total_cmds, &mut total_prims, sheet_cmds, sheet_prims)?;
    }

    Ok(ImpositionBudget {
        sheets: pairs.len(),
        slots: plan.len(),
        commands: total_cmds,
        primitives: total_prims,
    })
}

fn check_sheet_limits(sheet_cmds: usize, sheet_prims: usize) -> Result<(), PrintError> {
    if sheet_cmds > MAX_SHEET_COMMANDS {
        return Err(PrintError::InvalidImposition(format!(
            "imposed sheet command count {sheet_cmds} exceeds maximum ({MAX_SHEET_COMMANDS})"
        )));
    }
    if sheet_prims > MAX_SHEET_PRIMITIVES {
        return Err(PrintError::InvalidImposition(format!(
            "imposed sheet primitive count {sheet_prims} exceeds maximum ({MAX_SHEET_PRIMITIVES})"
        )));
    }
    Ok(())
}

fn accumulate_total_budget(
    total_cmds: &mut usize,
    total_prims: &mut usize,
    sheet_cmds: usize,
    sheet_prims: usize,
) -> Result<(), PrintError> {
    *total_cmds = total_cmds.checked_add(sheet_cmds).ok_or_else(|| {
        PrintError::InvalidImposition(format!(
            "total display command count overflows maximum ({MAX_PRINT_COMMANDS})"
        ))
    })?;
    if *total_cmds > MAX_PRINT_COMMANDS {
        return Err(PrintError::InvalidImposition(format!(
            "total display command count {} exceeds maximum ({MAX_PRINT_COMMANDS})",
            *total_cmds
        )));
    }
    *total_prims = total_prims.checked_add(sheet_prims).ok_or_else(|| {
        PrintError::InvalidImposition(format!(
            "total primitive count overflows maximum ({MAX_PRINT_PRIMITIVES})"
        ))
    })?;
    if *total_prims > MAX_PRINT_PRIMITIVES {
        return Err(PrintError::InvalidImposition(format!(
            "total primitive count {} exceeds maximum ({MAX_PRINT_PRIMITIVES})",
            *total_prims
        )));
    }
    Ok(())
}

fn dims_match_sheet(src: &PageDisplayList, sz: SheetSize) -> bool {
    (src.width_pt - sz.width_pt).abs() <= SHEET_MATCH_EPSILON_PT
        && (src.height_pt - sz.height_pt).abs() <= SHEET_MATCH_EPSILON_PT
}

/// Composes selected source [`PageDisplayList`] entries (`plan`) into imposed output sheets.
pub fn impose_display_lists(
    pages: &[PageDisplayList],
    plan: &[usize],
    mode: ImpositionMode,
    sheet_size: Option<SheetSize>,
) -> Result<Vec<PageDisplayList>, PrintError> {
    let _budget = compute_imposition_budget(pages, plan, mode, sheet_size)?;
    impose_display_lists_checked(pages, plan, mode, sheet_size)
}

pub(crate) fn impose_display_lists_checked(
    pages: &[PageDisplayList],
    plan: &[usize],
    mode: ImpositionMode,
    sheet_size: Option<SheetSize>,
) -> Result<Vec<PageDisplayList>, PrintError> {
    match mode {
        ImpositionMode::Single => impose_single(pages, plan, sheet_size),
        ImpositionMode::NUp {
            pages_per_sheet,
            order,
            draw_borders,
        } => impose_nup(
            pages,
            plan,
            pages_per_sheet,
            order,
            draw_borders,
            sheet_size,
        ),
        ImpositionMode::Booklet {
            binding,
            draw_fold_marks,
        } => impose_booklet(pages, plan, binding, draw_fold_marks, sheet_size),
    }
}

fn impose_single(
    pages: &[PageDisplayList],
    plan: &[usize],
    sheet_size: Option<SheetSize>,
) -> Result<Vec<PageDisplayList>, PrintError> {
    if plan.len() > MAX_PRINT_PAGES {
        return Err(PrintError::TooManyPages(plan.len()));
    }

    let mut out = Vec::with_capacity(plan.len());
    for (sheet_idx, &src_idx) in plan.iter().enumerate() {
        let src = &pages[src_idx];
        match sheet_size {
            None => {
                let mut cloned = src.clone();
                cloned.page_index = sheet_idx;
                out.push(cloned);
            }
            Some(sz) if dims_match_sheet(src, sz) => {
                let mut cloned = src.clone();
                cloned.page_index = sheet_idx;
                out.push(cloned);
            }
            Some(sz) => {
                let mut sheet = new_sheet_display_list(sheet_idx, sz)?;
                sheet.paper_tray_id = src.paper_tray_id;
                let target = kurbo::Rect::new(0.0, 0.0, sz.width_pt, sz.height_pt);
                place_page_in_slot(&mut sheet, src, target)?;
                out.push(sheet);
            }
        }
    }
    Ok(out)
}

fn impose_nup(
    pages: &[PageDisplayList],
    plan: &[usize],
    pages_per_sheet: NUpCount,
    order: NUpOrder,
    draw_borders: bool,
    sheet_size: Option<SheetSize>,
) -> Result<Vec<PageDisplayList>, PrintError> {
    let (cols, rows) = pages_per_sheet.grid();
    let per_sheet = pages_per_sheet.pages_per_sheet();
    let sheet_count = plan.len().div_ceil(per_sheet);
    if sheet_count > MAX_PRINT_PAGES {
        return Err(PrintError::TooManyPages(sheet_count));
    }

    let target_sheet = resolve_nup_sheet_size(&pages[plan[0]], cols, rows, sheet_size)?;
    let slot_w = target_sheet.width_pt / u32_to_f64(cols);
    let slot_h = target_sheet.height_pt / u32_to_f64(rows);
    let pad = (slot_w.min(slot_h) * CELL_PADDING_RATIO).min(DEFAULT_CELL_PADDING_PT);

    let mut out = Vec::with_capacity(sheet_count);
    for (sheet_idx, chunk) in plan.chunks(per_sheet).enumerate() {
        let mut sheet = new_sheet_display_list(sheet_idx, target_sheet)?;
        for (slot_idx, &src_idx) in chunk.iter().enumerate() {
            let (col, row) = slot_grid_coords(order, slot_idx, cols, rows);
            let cell_rect = compute_nup_cell_rect(col, row, cols, rows, target_sheet, pad);
            place_page_in_slot(&mut sheet, &pages[src_idx], cell_rect)?;
            if draw_borders {
                sheet.push(DisplayCommand::StrokeRect {
                    rect: cell_rect,
                    color: NUP_BORDER_COLOR,
                    width_pt: NUP_BORDER_WIDTH_PT,
                });
            }
        }
        out.push(sheet);
    }

    Ok(out)
}

fn impose_booklet(
    pages: &[PageDisplayList],
    plan: &[usize],
    binding: BookletBinding,
    draw_fold_marks: bool,
    sheet_size: Option<SheetSize>,
) -> Result<Vec<PageDisplayList>, PrintError> {
    let pairs = booklet_sheet_pairs(plan.len(), binding)?;
    if pairs.len() > MAX_PRINT_PAGES {
        return Err(PrintError::TooManyPages(pairs.len()));
    }

    let first = &pages[plan[0]];
    let target_sheet = match sheet_size {
        Some(sz) => sz,
        None => SheetSize::new(first.width_pt * 2.0, first.height_pt)?,
    };

    let half_w = target_sheet.width_pt * 0.5;
    let left_rect = kurbo::Rect::new(0.0, 0.0, half_w, target_sheet.height_pt);
    let right_rect = kurbo::Rect::new(half_w, 0.0, target_sheet.width_pt, target_sheet.height_pt);

    let mut out = Vec::with_capacity(pairs.len());
    for (sheet_idx, (left_opt, right_opt)) in pairs.into_iter().enumerate() {
        let mut sheet = new_sheet_display_list(sheet_idx, target_sheet)?;
        if let Some(plan_pos) = left_opt {
            place_page_in_slot(&mut sheet, &pages[plan[plan_pos]], left_rect)?;
        }
        if let Some(plan_pos) = right_opt {
            place_page_in_slot(&mut sheet, &pages[plan[plan_pos]], right_rect)?;
        }
        if draw_fold_marks {
            let mut fold_line = kurbo::BezPath::new();
            fold_line.move_to((half_w, 0.0));
            fold_line.line_to((half_w, target_sheet.height_pt));
            sheet.push(DisplayCommand::StrokePathStyled {
                path: fold_line,
                color: BOOKLET_FOLD_MARK_COLOR,
                width_pt: BOOKLET_FOLD_MARK_WIDTH_PT,
                dash: StrokeDash::Dashed,
            });
        }
        out.push(sheet);
    }

    Ok(out)
}

fn resolve_nup_sheet_size(
    first_page: &PageDisplayList,
    cols: usize,
    rows: usize,
    override_size: Option<SheetSize>,
) -> Result<SheetSize, PrintError> {
    if let Some(sz) = override_size {
        return Ok(sz);
    }
    if cols > rows && first_page.width_pt < first_page.height_pt {
        SheetSize::new(first_page.height_pt, first_page.width_pt)
    } else {
        SheetSize::new(first_page.width_pt, first_page.height_pt)
    }
}

fn slot_grid_coords(order: NUpOrder, slot_idx: usize, cols: usize, rows: usize) -> (usize, usize) {
    match order {
        NUpOrder::LeftToRightTopToBottom => (slot_idx % cols, slot_idx / cols),
        NUpOrder::TopToBottomLeftToRight => (slot_idx / rows, slot_idx % rows),
        NUpOrder::RightToLeftTopToBottom => ((cols - 1) - (slot_idx % cols), slot_idx / cols),
    }
}

fn compute_nup_cell_rect(
    col: usize,
    row: usize,
    cols: usize,
    rows: usize,
    sheet: SheetSize,
    pad: f64,
) -> kurbo::Rect {
    let slot_w = sheet.width_pt / u32_to_f64(cols);
    let slot_h = sheet.height_pt / u32_to_f64(rows);
    let x0 = u32_to_f64(col) * slot_w;
    let y0 = u32_to_f64(row) * slot_h;
    let x1 = if col + 1 == cols {
        sheet.width_pt
    } else {
        u32_to_f64(col + 1) * slot_w
    };
    let y1 = if row + 1 == rows {
        sheet.height_pt
    } else {
        u32_to_f64(row + 1) * slot_h
    };
    kurbo::Rect::new(x0 + pad, y0 + pad, x1 - pad, y1 - pad)
}

fn u32_to_f64(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

fn new_sheet_display_list(
    page_index: usize,
    sheet: SheetSize,
) -> Result<PageDisplayList, PrintError> {
    PageDisplayList::new(page_index, sheet.width_pt, sheet.height_pt)
        .map_err(|err| PrintError::InvalidImposition(err.to_string()))
}

fn place_page_in_slot(
    sheet: &mut PageDisplayList,
    src: &PageDisplayList,
    target_rect: kurbo::Rect,
) -> Result<(), PrintError> {
    let target_w = target_rect.width();
    let target_h = target_rect.height();
    let scale = (target_w / src.width_pt).min(target_h / src.height_pt);
    if !scale.is_finite() || scale <= 0.0 || !(scale as f32).is_finite() || (scale as f32) <= 0.0 {
        return Err(PrintError::InvalidImposition(format!(
            "cannot fit source page ({} x {}) into target slot ({target_w} x {target_h})",
            src.width_pt, src.height_pt
        )));
    }

    let fitted_w = src.width_pt * scale;
    let fitted_h = src.height_pt * scale;
    let offset_x = target_rect.x0 + (target_w - fitted_w) * 0.5;
    let offset_y = target_rect.y0 + (target_h - fitted_h) * 0.5;
    let xform = kurbo::Affine::translate((offset_x, offset_y)) * kurbo::Affine::scale(scale);

    sheet.push(DisplayCommand::PushClip(target_rect));
    sheet.push(DisplayCommand::PushTransform(xform));
    append_balanced_slot_commands(sheet, &src.commands);
    sheet.push(DisplayCommand::PopTransform);
    sheet.push(DisplayCommand::PopClip);
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotStackKind {
    Clip,
    Transform,
    Opacity,
    Layer,
}

fn append_balanced_slot_commands(sheet: &mut PageDisplayList, commands: &[DisplayCommand]) {
    let mut stack = Vec::new();
    for cmd in commands {
        if step_slot_stack(&mut stack, cmd) {
            sheet.push(cmd.clone());
        }
    }

    while let Some(kind) = stack.pop() {
        match kind {
            SlotStackKind::Clip => sheet.push(DisplayCommand::PopClip),
            SlotStackKind::Transform => sheet.push(DisplayCommand::PopTransform),
            SlotStackKind::Opacity => sheet.push(DisplayCommand::PopOpacity),
            SlotStackKind::Layer => sheet.push(DisplayCommand::PopLayer),
        }
    }
}

#[cfg(test)]
mod tests {
    use rocx_paint_ir::{DisplayCommand, PageDisplayList, Rgba8, kurbo};

    use super::{
        BookletBinding, ImpositionMode, NUpCount, NUpOrder, SheetSize, command_primitive_weight,
        compute_imposition_budget, impose_display_lists,
    };

    fn actual_totals(sheets: &[PageDisplayList]) -> (usize, usize) {
        let cmds = sheets.iter().map(|s| s.commands.len()).sum();
        let prims = sheets
            .iter()
            .flat_map(|s| s.commands.iter())
            .map(command_primitive_weight)
            .sum();
        (cmds, prims)
    }

    #[test]
    fn budget_predictions_match_actual_emitted_commands_and_primitives_exactly() {
        let mut unbalanced = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        unbalanced.push(DisplayCommand::PopClip);
        unbalanced.push(DisplayCommand::PushClip(kurbo::Rect::new(
            0.0, 0.0, 100.0, 100.0,
        )));
        unbalanced.push(DisplayCommand::PushTransform(kurbo::Affine::IDENTITY));
        unbalanced.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(10.0, 10.0, 50.0, 50.0),
            color: Rgba8::BLACK,
        });

        let mut clean = PageDisplayList::new(1, 612.0, 792.0).unwrap();
        clean.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(0.0, 0.0, 612.0, 792.0),
            color: Rgba8::WHITE,
        });

        let pages = [unbalanced, clean];
        let plan = [0, 1];
        let modes = [
            (ImpositionMode::Single, None),
            (ImpositionMode::Single, Some(SheetSize::LETTER)),
            (ImpositionMode::Single, Some(SheetSize::A4)),
            (
                ImpositionMode::NUp {
                    pages_per_sheet: NUpCount::Two,
                    order: NUpOrder::LeftToRightTopToBottom,
                    draw_borders: true,
                },
                None,
            ),
            (
                ImpositionMode::Booklet {
                    binding: BookletBinding::Left,
                    draw_fold_marks: true,
                },
                None,
            ),
            (
                ImpositionMode::Booklet {
                    binding: BookletBinding::Right,
                    draw_fold_marks: false,
                },
                None,
            ),
        ];

        for (mode, sheet_size) in modes {
            let budget = compute_imposition_budget(&pages, &plan, mode, sheet_size).unwrap();
            let imposed = impose_display_lists(&pages, &plan, mode, sheet_size).unwrap();
            let (actual_cmds, actual_prims) = actual_totals(&imposed);
            assert_eq!(budget.sheets, imposed.len());
            assert_eq!(budget.commands, actual_cmds, "mode={mode:?}");
            assert_eq!(budget.primitives, actual_prims, "mode={mode:?}");
        }
    }

    #[test]
    fn imposition_covers_all_nup_grids_orders_booklet_padding_and_invalid_inputs() {
        assert!(SheetSize::new(0.0, 792.0).is_err());
        assert!(SheetSize::new(f64::NAN, 792.0).is_err());
        assert!(SheetSize::new(100_000.0, 792.0).is_err());
        assert!(SheetSize::new(500.0, 700.0).is_ok());

        let pages: Vec<PageDisplayList> = (0..5)
            .map(|i| PageDisplayList::new(i, 612.0, 792.0).expect("page"))
            .collect();
        assert!(impose_display_lists(&pages, &[], ImpositionMode::Single, None).is_err());
        assert!(impose_display_lists(&pages, &[9], ImpositionMode::Single, None).is_err());

        for count in [
            NUpCount::Two,
            NUpCount::Four,
            NUpCount::Six,
            NUpCount::Nine,
            NUpCount::Sixteen,
        ] {
            for order in [
                NUpOrder::LeftToRightTopToBottom,
                NUpOrder::TopToBottomLeftToRight,
                NUpOrder::RightToLeftTopToBottom,
            ] {
                let sheets = impose_display_lists(
                    &pages,
                    &[0, 1, 2, 3, 4],
                    ImpositionMode::NUp {
                        pages_per_sheet: count,
                        order,
                        draw_borders: true,
                    },
                    Some(SheetSize::A4_LANDSCAPE),
                )
                .expect("n-up sheets");
                assert!(!sheets.is_empty());
            }
        }

        assert!(
            super::booklet_sheet_pairs(0, BookletBinding::Left)
                .expect("0-page booklet")
                .is_empty()
        );
        let odd_pairs =
            super::booklet_sheet_pairs(3, BookletBinding::Left).expect("3-page booklet");
        assert_eq!(odd_pairs.len(), 2);

        let var_cmd =
            DisplayCommand::DrawGlyphRunVariable(Box::new(rocx_paint_ir::VariableGlyphRun {
                font_key: 1,
                size_pt: 12.0,
                color: Rgba8::BLACK,
                synthesis_flags: 0,
                variations: vec![(u32::from_be_bytes(*b"wght"), 700.0)],
                glyphs: vec![
                    rocx_paint_ir::PositionedGlyph {
                        glyph_id: 1,
                        x: 10.0,
                        y: 20.0,
                    };
                    5
                ],
            }));
        assert_eq!(super::command_primitive_weight(&var_cmd), 5);

        let mut unbalanced = PageDisplayList::new(0, 200.0, 200.0).expect("page");
        let mut p = kurbo::BezPath::new();
        p.move_to((10.0, 10.0));
        p.line_to((80.0, 10.0));
        p.line_to((80.0, 80.0));
        p.close_path();
        unbalanced.push(DisplayCommand::PopLayer); // stray unmatched pop dropped
        unbalanced.push(DisplayCommand::PushClipPath(Box::new(
            rocx_paint_ir::ClipPathCommand {
                path: p.clone(),
                fill_rule: rocx_paint_ir::PaintFillRule::EvenOdd,
            },
        )));
        unbalanced.push(DisplayCommand::PushLayer {
            blend_mode: rocx_paint_ir::LayerBlendMode::Screen,
            opacity: 0.5,
            blur_radius_pt: 2.0,
        });
        unbalanced.push(DisplayCommand::FillPathBrush(Box::new(
            rocx_paint_ir::BrushFillPath {
                path: p,
                fill_rule: rocx_paint_ir::PaintFillRule::NonZero,
                brush: rocx_paint_ir::PaintBrush::Solid(Rgba8::BLACK),
            },
        )));
        // Leave both clip path and layer unpopped -> imposition closes PopLayer + PopClip.
        let imposed = impose_display_lists(
            &[unbalanced],
            &[0],
            ImpositionMode::NUp {
                pages_per_sheet: NUpCount::Two,
                order: NUpOrder::LeftToRightTopToBottom,
                draw_borders: false,
            },
            Some(SheetSize::LETTER_LANDSCAPE),
        )
        .expect("imposed");
        let cmds = &imposed[0].commands;
        let pop_layers = cmds
            .iter()
            .filter(|c| matches!(c, DisplayCommand::PopLayer))
            .count();
        assert_eq!(pop_layers, 1);
    }
}
