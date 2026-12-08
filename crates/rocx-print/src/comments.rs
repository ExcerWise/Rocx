use std::cmp::Ordering;
use std::collections::BTreeMap;

use rocx_contracts::PrintCommentsMode;
use rocx_fonts::{
    FontFallbackSpec, FontRegistry, ShapedRun, ShapingOptions, segment_paragraph_runs, shape_run,
};
use rocx_paint_ir::{
    DisplayCommand, PageDisplayList, PositionedGlyph, Rgba8, StrokeDash, kurbo,
    pack_synthesis_flags,
};

use crate::MAX_PRINT_PAGES;
use crate::imposition::MAX_SHEET_DIMENSION_PT;

const MARGIN_STRIP_WIDTH_PT: f64 = 168.0;
const MARGIN_STRIP_PAD_PT: f64 = 8.0;
const SUMMARY_MARGIN_PT: f64 = 54.0;
const CARD_PADDING_PT: f64 = 6.0;
const CARD_GAP_PT: f64 = 8.0;
const HEADER_FONT_SIZE_PT: f32 = 8.5;
const BODY_FONT_SIZE_PT: f32 = 8.0;
const SUMMARY_TITLE_FONT_SIZE_PT: f32 = 13.0;
const HEADER_LINE_HEIGHT_PT: f64 = 11.5;
const BODY_LINE_HEIGHT_PT: f64 = 10.5;
const MAX_COMMENT_TEXT_CHARS: usize = 2000;
const MAX_COMMENT_AUTHOR_CHARS: usize = 128;
const MAX_COMMENT_TIMESTAMP_CHARS: usize = 64;
const MAX_COMMENT_LINES_PER_CARD: usize = 48;
const MAX_COMMENTS_RENDERED: usize = 2000;

const CARD_BG_ACTIVE: Rgba8 = Rgba8::rgb(254, 249, 231);
const CARD_BORDER_ACTIVE: Rgba8 = Rgba8::rgb(202, 138, 4);
const CARD_BG_RESOLVED: Rgba8 = Rgba8::rgb(243, 244, 246);
const CARD_BORDER_RESOLVED: Rgba8 = Rgba8::rgb(148, 163, 184);
const HEADER_COLOR: Rgba8 = Rgba8::rgb(30, 41, 59);
const BODY_COLOR: Rgba8 = Rgba8::rgb(17, 24, 39);
const TITLE_COLOR: Rgba8 = Rgba8::rgb(15, 23, 42);
const DIVIDER_COLOR: Rgba8 = Rgba8::rgb(203, 213, 225);
const LEADER_COLOR: Rgba8 = Rgba8::rgb(180, 130, 30);

/// Single review comment annotation formatted for print rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct PrintableCommentItem {
    /// Display comment number (typically 1-based, formatted as `[#N]`).
    pub index: usize,
    /// Zero-based page index where this comment is anchored.
    pub page_index: usize,
    /// Vertical anchor coordinate in typographic points on `page_index`.
    pub anchor_y_pt: f64,
    /// Reviewer display name.
    pub author: String,
    /// Human-readable timestamp/date string.
    pub timestamp: String,
    /// Comment body text.
    pub text: String,
    /// Whether the comment thread is marked resolved.
    pub resolved: bool,
}

#[derive(Debug, Clone, Copy)]
struct TextRunStyle {
    size_pt: f32,
    bold: bool,
    color: Rgba8,
}

#[derive(Debug, Clone)]
struct CommentCardLayout {
    header_lines: Vec<String>,
    body_lines: Vec<String>,
    height_pt: f64,
    anchor_y_pt: f64,
    resolved: bool,
}

/// Applies `mode` to `pages` using `comments` and `fonts`:
/// - `None`: returns pages unchanged.
/// - `InMargins`: expands right margin strip and renders bordered callout cards + leader lines.
/// - `EndOfPage`: inserts a formatted comment sheet immediately after each commented page.
/// - `EndOfDocument`: appends formatted comment summary page(s) listing `[#N] Author (Date): Text`.
#[must_use]
pub fn apply_print_comments_mode(
    pages: &[PageDisplayList],
    comments: &[PrintableCommentItem],
    mode: PrintCommentsMode,
    fonts: &FontRegistry,
) -> Vec<PageDisplayList> {
    if mode == PrintCommentsMode::None || pages.is_empty() || comments.is_empty() {
        return pages.to_vec();
    }

    match mode {
        PrintCommentsMode::None => pages.to_vec(),
        PrintCommentsMode::InMargins => apply_in_margins(pages, comments, fonts),
        PrintCommentsMode::EndOfPage => apply_end_of_page(pages, comments, fonts),
        PrintCommentsMode::EndOfDocument => apply_end_of_document(pages, comments, fonts),
    }
}

fn apply_in_margins(
    pages: &[PageDisplayList],
    comments: &[PrintableCommentItem],
    fonts: &FontRegistry,
) -> Vec<PageDisplayList> {
    let by_page = group_comments_by_page(pages.len(), comments);
    if by_page.is_empty() {
        return pages.to_vec();
    }

    let mut out = Vec::with_capacity(pages.len());
    for (page_idx, page) in pages.iter().enumerate() {
        if out.len() >= MAX_PRINT_PAGES {
            break;
        }
        let strip_w = MARGIN_STRIP_WIDTH_PT.min((MAX_SHEET_DIMENSION_PT - page.width_pt).max(0.0));
        if strip_w < 48.0 || !page.width_pt.is_finite() || !page.height_pt.is_finite() {
            let mut cloned = page.clone();
            cloned.page_index = out.len();
            out.push(cloned);
            continue;
        }

        let new_width = page.width_pt + strip_w;
        let Ok(mut sheet) = PageDisplayList::new(out.len(), new_width, page.height_pt) else {
            let mut cloned = page.clone();
            cloned.page_index = out.len();
            out.push(cloned);
            continue;
        };
        sheet.commands = page.commands.clone();
        emit_margin_strip_chrome(&mut sheet, page.width_pt, strip_w, page.height_pt);

        if let Some(page_comments) = by_page.get(&page_idx) {
            let card_x0 = page.width_pt + MARGIN_STRIP_PAD_PT;
            let card_w = (strip_w - 2.0 * MARGIN_STRIP_PAD_PT).max(32.0);
            let overflow = layout_margin_cards(
                &mut sheet,
                page_comments,
                page.width_pt,
                (card_x0, card_w),
                fonts,
            );
            out.push(sheet);

            if !overflow.is_empty() && out.len() < MAX_PRINT_PAGES {
                let title = format!("Comments — Page {} (Continued)", page_idx + 1);
                append_summary_sheets(
                    &mut out,
                    &title,
                    &overflow,
                    (new_width, page.height_pt),
                    fonts,
                );
            }
        } else {
            out.push(sheet);
        }
    }

    out
}

fn emit_margin_strip_chrome(
    sheet: &mut PageDisplayList,
    orig_width_pt: f64,
    strip_w: f64,
    height_pt: f64,
) {
    sheet.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(orig_width_pt, 0.0, orig_width_pt + strip_w, height_pt),
        color: Rgba8::WHITE,
    });
    let mut divider = kurbo::BezPath::new();
    divider.move_to((orig_width_pt, 0.0));
    divider.line_to((orig_width_pt, height_pt));
    sheet.push(DisplayCommand::StrokePath {
        path: divider,
        color: DIVIDER_COLOR,
        width_pt: 0.5,
    });
}

fn layout_margin_cards<'a>(
    sheet: &mut PageDisplayList,
    page_comments: &[&'a PrintableCommentItem],
    orig_width_pt: f64,
    strip_span: (f64, f64),
    fonts: &FontRegistry,
) -> Vec<&'a PrintableCommentItem> {
    let (card_x0, card_w) = strip_span;
    let inner_w = (card_w - 2.0 * CARD_PADDING_PT).max(24.0);
    let max_bottom = (sheet.height_pt - 16.0).max(24.0);
    let mut cursor_y = 20.0_f64;
    let mut overflow = Vec::new();

    for &item in page_comments {
        let card = build_comment_card(item, inner_w, fonts);
        let desired_top = sanitize_anchor_y(item.anchor_y_pt, sheet.height_pt)
            .clamp(20.0, (max_bottom - card.height_pt).max(20.0));
        let card_top = desired_top.max(cursor_y);

        if card_top + card.height_pt > max_bottom {
            overflow.push(item);
            continue;
        }

        let card_rect = kurbo::Rect::new(
            card_x0,
            card_top,
            card_x0 + card_w,
            card_top + card.height_pt,
        );
        emit_leader_line(sheet, orig_width_pt, card.anchor_y_pt, card_rect);
        draw_comment_card(sheet, card_rect, &card, fonts);
        cursor_y = card_rect.y1 + CARD_GAP_PT;
    }

    overflow
}

fn emit_leader_line(
    sheet: &mut PageDisplayList,
    orig_width_pt: f64,
    anchor_y_pt: f64,
    card_rect: kurbo::Rect,
) {
    let clamped_anchor = sanitize_anchor_y(anchor_y_pt, sheet.height_pt);
    let anchor_x = (orig_width_pt - 24.0).max(8.0);
    let elbow_x = orig_width_pt + 2.0;
    let card_mid_y = (card_rect.y0 + 10.0).min(card_rect.y1);

    let mut leader = kurbo::BezPath::new();
    leader.move_to((anchor_x, clamped_anchor));
    leader.line_to((elbow_x, clamped_anchor));
    leader.line_to((card_rect.x0, card_mid_y));
    sheet.push(DisplayCommand::StrokePathStyled {
        path: leader,
        color: LEADER_COLOR,
        width_pt: 0.75,
        dash: StrokeDash::Dashed,
    });
}

fn apply_end_of_page(
    pages: &[PageDisplayList],
    comments: &[PrintableCommentItem],
    fonts: &FontRegistry,
) -> Vec<PageDisplayList> {
    let by_page = group_comments_by_page(pages.len(), comments);
    if by_page.is_empty() {
        return pages.to_vec();
    }

    let mut out = Vec::with_capacity(pages.len() + by_page.len());
    for (page_idx, page) in pages.iter().enumerate() {
        if out.len() >= MAX_PRINT_PAGES {
            break;
        }
        let mut cloned = page.clone();
        cloned.page_index = out.len();
        out.push(cloned);

        if let Some(page_comments) = by_page.get(&page_idx)
            && out.len() < MAX_PRINT_PAGES
        {
            let dims = valid_sheet_dims(page.width_pt, page.height_pt);
            let title = format!("Comments — Page {}", page_idx + 1);
            append_summary_sheets(&mut out, &title, page_comments, dims, fonts);
        }
    }

    out
}

fn apply_end_of_document(
    pages: &[PageDisplayList],
    comments: &[PrintableCommentItem],
    fonts: &FontRegistry,
) -> Vec<PageDisplayList> {
    let mut out = Vec::with_capacity(pages.len() + 1);
    for page in pages {
        if out.len() >= MAX_PRINT_PAGES {
            break;
        }
        let mut cloned = page.clone();
        cloned.page_index = out.len();
        out.push(cloned);
    }

    let mut sorted: Vec<&PrintableCommentItem> =
        comments.iter().take(MAX_COMMENTS_RENDERED).collect();
    sorted.sort_by(|a, b| compare_comments_doc_order(a, b));

    let dims = pages.last().map_or((612.0, 792.0), |p| {
        valid_sheet_dims(p.width_pt, p.height_pt)
    });
    append_summary_sheets(&mut out, "Comments", &sorted, dims, fonts);
    out
}

fn append_summary_sheets(
    out: &mut Vec<PageDisplayList>,
    title: &str,
    items: &[&PrintableCommentItem],
    dims: (f64, f64),
    fonts: &FontRegistry,
) {
    if items.is_empty() || out.len() >= MAX_PRINT_PAGES {
        return;
    }

    let (page_w, page_h) = dims;
    let margin = SUMMARY_MARGIN_PT.min((page_w * 0.12).max(16.0));
    let content_x = margin;
    let content_w = (page_w - 2.0 * margin).max(48.0);
    let inner_w = (content_w - 2.0 * CARD_PADDING_PT).max(24.0);
    let max_bottom = (page_h - margin).max(margin + 40.0);

    let mut current_sheet =
        match start_summary_sheet(out.len(), title, page_w, page_h, margin, fonts) {
            Some((sheet, y)) => (sheet, y),
            None => return,
        };

    for &item in items {
        let card = build_comment_card(item, inner_w, fonts);
        if current_sheet.1 + card.height_pt > max_bottom && current_sheet.1 > margin + 32.0 {
            out.push(current_sheet.0);
            if out.len() >= MAX_PRINT_PAGES {
                return;
            }
            let cont_title = format!("{title} (Continued)");
            current_sheet =
                match start_summary_sheet(out.len(), &cont_title, page_w, page_h, margin, fonts) {
                    Some((sheet, y)) => (sheet, y),
                    None => return,
                };
        }

        let card_rect = kurbo::Rect::new(
            content_x,
            current_sheet.1,
            content_x + content_w,
            current_sheet.1 + card.height_pt,
        );
        draw_comment_card(&mut current_sheet.0, card_rect, &card, fonts);
        current_sheet.1 = card_rect.y1 + CARD_GAP_PT;
    }

    if out.len() < MAX_PRINT_PAGES {
        out.push(current_sheet.0);
    }
}

fn start_summary_sheet(
    page_index: usize,
    title: &str,
    page_w: f64,
    page_h: f64,
    margin: f64,
    fonts: &FontRegistry,
) -> Option<(PageDisplayList, f64)> {
    let mut sheet = PageDisplayList::new(page_index, page_w, page_h).ok()?;
    sheet.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, page_w, page_h),
        color: Rgba8::WHITE,
    });

    let baseline_y = margin + f64::from(SUMMARY_TITLE_FONT_SIZE_PT);
    let title_style = TextRunStyle {
        size_pt: SUMMARY_TITLE_FONT_SIZE_PT,
        bold: true,
        color: TITLE_COLOR,
    };
    emit_text_line(&mut sheet, title, (margin, baseline_y), title_style, fonts);

    let rule_y = baseline_y + 6.0;
    let mut rule = kurbo::BezPath::new();
    rule.move_to((margin, rule_y));
    rule.line_to(((page_w - margin).max(margin + 10.0), rule_y));
    sheet.push(DisplayCommand::StrokePath {
        path: rule,
        color: DIVIDER_COLOR,
        width_pt: 0.75,
    });

    Some((sheet, rule_y + 12.0))
}

fn build_comment_card(
    item: &PrintableCommentItem,
    inner_w: f64,
    fonts: &FontRegistry,
) -> CommentCardLayout {
    let header_text = format_comment_header(item);
    let header_lines = wrap_text_lines(&header_text, inner_w, HEADER_FONT_SIZE_PT, true, fonts);

    let body_text = sanitize_multiline(&item.text, MAX_COMMENT_TEXT_CHARS);
    let body_lines = if body_text.trim().is_empty() {
        Vec::new()
    } else {
        wrap_text_lines(&body_text, inner_w, BODY_FONT_SIZE_PT, false, fonts)
    };

    let header_h = u32_to_f64(header_lines.len().max(1)) * HEADER_LINE_HEIGHT_PT;
    let body_h = u32_to_f64(body_lines.len()) * BODY_LINE_HEIGHT_PT;
    let spacer = if body_lines.is_empty() { 0.0 } else { 2.0 };
    let height_pt = 2.0 * CARD_PADDING_PT + header_h + spacer + body_h;

    CommentCardLayout {
        header_lines,
        body_lines,
        height_pt,
        anchor_y_pt: item.anchor_y_pt,
        resolved: item.resolved,
    }
}

fn draw_comment_card(
    sheet: &mut PageDisplayList,
    rect: kurbo::Rect,
    card: &CommentCardLayout,
    fonts: &FontRegistry,
) {
    let (bg, border) = if card.resolved {
        (CARD_BG_RESOLVED, CARD_BORDER_RESOLVED)
    } else {
        (CARD_BG_ACTIVE, CARD_BORDER_ACTIVE)
    };
    sheet.push(DisplayCommand::FillRect { rect, color: bg });
    sheet.push(DisplayCommand::StrokeRect {
        rect,
        color: border,
        width_pt: 0.75,
    });

    let text_x = rect.x0 + CARD_PADDING_PT;
    let mut baseline_y = rect.y0 + CARD_PADDING_PT + f64::from(HEADER_FONT_SIZE_PT);
    let header_style = TextRunStyle {
        size_pt: HEADER_FONT_SIZE_PT,
        bold: true,
        color: HEADER_COLOR,
    };
    for line in &card.header_lines {
        emit_text_line(sheet, line, (text_x, baseline_y), header_style, fonts);
        baseline_y += HEADER_LINE_HEIGHT_PT;
    }

    if !card.body_lines.is_empty() {
        baseline_y += 2.0;
        let body_style = TextRunStyle {
            size_pt: BODY_FONT_SIZE_PT,
            bold: false,
            color: BODY_COLOR,
        };
        for line in &card.body_lines {
            emit_text_line(sheet, line, (text_x, baseline_y), body_style, fonts);
            baseline_y += BODY_LINE_HEIGHT_PT;
        }
    }
}

fn format_comment_header(item: &PrintableCommentItem) -> String {
    let raw_author = sanitize_inline(&item.author, MAX_COMMENT_AUTHOR_CHARS);
    let author = if raw_author.is_empty() {
        "Reviewer"
    } else {
        raw_author.as_str()
    };
    let ts = sanitize_inline(&item.timestamp, MAX_COMMENT_TIMESTAMP_CHARS);
    let resolved_tag = if item.resolved { " [Resolved]" } else { "" };

    if ts.is_empty() {
        format!("[#{}] {author}{resolved_tag}:", item.index)
    } else {
        format!("[#{}] {author} ({ts}){resolved_tag}:", item.index)
    }
}

fn group_comments_by_page(
    page_count: usize,
    comments: &[PrintableCommentItem],
) -> BTreeMap<usize, Vec<&PrintableCommentItem>> {
    let mut grouped: BTreeMap<usize, Vec<&PrintableCommentItem>> = BTreeMap::new();
    for item in comments.iter().take(MAX_COMMENTS_RENDERED) {
        if item.page_index < page_count {
            grouped.entry(item.page_index).or_default().push(item);
        }
    }
    for list in grouped.values_mut() {
        list.sort_by(|a, b| compare_comments_page_order(a, b));
    }
    grouped
}

fn compare_comments_page_order(a: &PrintableCommentItem, b: &PrintableCommentItem) -> Ordering {
    sanitize_sort_key(a.anchor_y_pt)
        .total_cmp(&sanitize_sort_key(b.anchor_y_pt))
        .then_with(|| a.index.cmp(&b.index))
}

fn compare_comments_doc_order(a: &PrintableCommentItem, b: &PrintableCommentItem) -> Ordering {
    a.page_index
        .cmp(&b.page_index)
        .then_with(|| compare_comments_page_order(a, b))
}

fn sanitize_sort_key(y: f64) -> f64 {
    if y.is_finite() { y } else { 0.0 }
}

fn sanitize_anchor_y(y: f64, page_height_pt: f64) -> f64 {
    let clamped_h = page_height_pt.max(24.0);
    if y.is_finite() {
        y.clamp(12.0, clamped_h - 12.0)
    } else {
        24.0
    }
}

fn valid_sheet_dims(width_pt: f64, height_pt: f64) -> (f64, f64) {
    let w_ok = width_pt.is_finite() && (72.0..=MAX_SHEET_DIMENSION_PT).contains(&width_pt);
    let h_ok = height_pt.is_finite() && (72.0..=MAX_SHEET_DIMENSION_PT).contains(&height_pt);
    if w_ok && h_ok {
        (width_pt, height_pt)
    } else {
        (612.0, 792.0)
    }
}

fn sanitize_inline(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    for ch in raw.chars().take(max_chars) {
        let mapped = if ch.is_control() || ch == '\u{00A0}' {
            ' '
        } else {
            ch
        };
        if mapped == ' ' {
            if !out.is_empty() && !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(mapped);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn sanitize_multiline(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_cr = false;
    for ch in raw.chars().take(max_chars) {
        if ch == '\r' {
            out.push('\n');
            prev_cr = true;
            continue;
        }
        if ch == '\n' {
            if !prev_cr {
                out.push('\n');
            }
            prev_cr = false;
            continue;
        }
        prev_cr = false;
        out.push(if ch.is_control() { ' ' } else { ch });
    }
    out
}

fn comment_fallback_spec() -> FontFallbackSpec<'static> {
    FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        east_asia: None,
        cs: None,
        hint: None,
    }
}

fn measure_text_width(text: &str, size_pt: f32, bold: bool, fonts: &FontRegistry) -> f64 {
    if text.is_empty() {
        return 0.0;
    }
    let fallback = comment_fallback_spec();
    let opts = ShapingOptions {
        font_size_pt: f64::from(size_pt),
        bold,
        ..ShapingOptions::default()
    };
    let mut width = 0.0_f64;
    for sr in segment_paragraph_runs(text, false, &fallback) {
        let slice = &text[sr.byte_range];
        if let Ok(shaped) = shape_run(fonts, slice, &fallback, false, sr.script, &opts) {
            width += shaped.width_pt;
        }
    }
    width
}

fn wrap_text_lines(
    text: &str,
    max_width_pt: f64,
    size_pt: f32,
    bold: bool,
    fonts: &FontRegistry,
) -> Vec<String> {
    let max_w = max_width_pt.max(24.0);
    let space_w = measure_text_width(" ", size_pt, bold, fonts).max(2.0);
    let mut lines = Vec::new();

    for paragraph in text.split('\n') {
        if lines.len() >= MAX_COMMENT_LINES_PER_CARD {
            break;
        }
        wrap_paragraph_into_lines(paragraph, max_w, space_w, size_pt, bold, fonts, &mut lines);
    }

    lines
}

fn wrap_paragraph_into_lines(
    paragraph: &str,
    max_w: f64,
    space_w: f64,
    size_pt: f32,
    bold: bool,
    fonts: &FontRegistry,
    lines: &mut Vec<String>,
) {
    let words: Vec<&str> = paragraph.split_whitespace().collect();
    if words.is_empty() {
        lines.push(String::new());
        return;
    }

    let mut current = String::new();
    let mut current_w = 0.0_f64;

    for word in words {
        if lines.len() >= MAX_COMMENT_LINES_PER_CARD {
            break;
        }
        let word_w = measure_text_width(word, size_pt, bold, fonts);
        if current.is_empty() {
            if word_w <= max_w {
                current.push_str(word);
                current_w = word_w;
            } else {
                push_split_long_word(word, max_w, size_pt, bold, fonts, lines, &mut current);
                current_w = measure_text_width(&current, size_pt, bold, fonts);
            }
            continue;
        }

        if current_w + space_w + word_w <= max_w {
            current.push(' ');
            current.push_str(word);
            current_w += space_w + word_w;
        } else {
            lines.push(std::mem::take(&mut current));
            if lines.len() >= MAX_COMMENT_LINES_PER_CARD {
                break;
            }
            if word_w <= max_w {
                current.push_str(word);
                current_w = word_w;
            } else {
                push_split_long_word(word, max_w, size_pt, bold, fonts, lines, &mut current);
                current_w = measure_text_width(&current, size_pt, bold, fonts);
            }
        }
    }

    if !current.is_empty() && lines.len() < MAX_COMMENT_LINES_PER_CARD {
        lines.push(current);
    }
}

fn push_split_long_word(
    word: &str,
    max_w: f64,
    size_pt: f32,
    bold: bool,
    fonts: &FontRegistry,
    lines: &mut Vec<String>,
    tail: &mut String,
) {
    let mut chunk = String::new();
    for ch in word.chars() {
        if lines.len() >= MAX_COMMENT_LINES_PER_CARD {
            break;
        }
        let mut candidate = chunk.clone();
        candidate.push(ch);
        if !chunk.is_empty() && measure_text_width(&candidate, size_pt, bold, fonts) > max_w {
            lines.push(std::mem::take(&mut chunk));
        }
        chunk.push(ch);
    }
    *tail = chunk;
}

fn emit_text_line(
    sheet: &mut PageDisplayList,
    text: &str,
    origin: (f64, f64),
    style: TextRunStyle,
    fonts: &FontRegistry,
) {
    let (start_x, baseline_y) = origin;
    if text.is_empty() || !start_x.is_finite() || !baseline_y.is_finite() {
        return;
    }

    let fallback = comment_fallback_spec();
    let opts = ShapingOptions {
        font_size_pt: f64::from(style.size_pt),
        bold: style.bold,
        ..ShapingOptions::default()
    };

    let mut pen_x = start_x;
    for sr in segment_paragraph_runs(text, false, &fallback) {
        let slice = &text[sr.byte_range];
        if let Ok(shaped) = shape_run(fonts, slice, &fallback, false, sr.script, &opts) {
            emit_shaped_run(
                &shaped,
                pen_x,
                baseline_y,
                style.size_pt,
                style.color,
                sheet,
            );
            pen_x += shaped.width_pt;
        }
    }
}

fn emit_shaped_run(
    shaped: &ShapedRun,
    start_x: f64,
    baseline_y: f64,
    size_pt: f32,
    color: Rgba8,
    sheet: &mut PageDisplayList,
) {
    if shaped.font_spans.is_empty() {
        let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
        let mut cursor = start_x;
        for g in &shaped.glyphs {
            glyphs.push(PositionedGlyph {
                glyph_id: g.glyph_id,
                x: (cursor + g.x_offset_pt) as f32,
                y: (baseline_y - g.y_offset_pt) as f32,
            });
            cursor += g.x_advance_pt;
        }
        push_shaped_glyph_run(
            shaped.font_key.0,
            size_pt,
            color,
            pack_synthesis_flags(shaped.synthesis),
            glyphs,
            sheet,
        );
        return;
    }

    let mut span_cursor = start_x;
    for span in &shaped.font_spans {
        let Some(slice) = shaped.glyphs.get(span.glyph_start..span.glyph_end) else {
            continue;
        };
        let mut glyphs = Vec::with_capacity(slice.len());
        for g in slice {
            glyphs.push(PositionedGlyph {
                glyph_id: g.glyph_id,
                x: (span_cursor + g.x_offset_pt) as f32,
                y: (baseline_y - g.y_offset_pt) as f32,
            });
            span_cursor += g.x_advance_pt;
        }
        push_shaped_glyph_run(
            span.font_key.0,
            size_pt,
            color,
            pack_synthesis_flags(span.synthesis),
            glyphs,
            sheet,
        );
    }
}

fn push_shaped_glyph_run(
    font_key: u64,
    size_pt: f32,
    color: Rgba8,
    synthesis_flags: u8,
    glyphs: Vec<PositionedGlyph>,
    sheet: &mut PageDisplayList,
) {
    if glyphs.is_empty() {
        return;
    }
    if synthesis_flags == 0 {
        sheet.push(DisplayCommand::DrawGlyphRun {
            font_key,
            size_pt,
            color,
            glyphs,
        });
    } else {
        sheet.push(DisplayCommand::DrawGlyphRunStyled {
            font_key,
            size_pt,
            color,
            synthesis_flags,
            glyphs,
        });
    }
}

fn u32_to_f64(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::PrintCommentsMode;
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_paint_ir::{DisplayCommand, PageDisplayList, Rgba8, kurbo};

    use super::{PrintableCommentItem, apply_print_comments_mode};

    fn sample_pages() -> Vec<PageDisplayList> {
        (0..2)
            .map(|idx| {
                let mut page = PageDisplayList::new(idx, 612.0, 792.0).unwrap();
                page.push(DisplayCommand::FillRect {
                    rect: kurbo::Rect::new(0.0, 0.0, 612.0, 792.0),
                    color: Rgba8::WHITE,
                });
                page
            })
            .collect()
    }

    fn sample_comments() -> Vec<PrintableCommentItem> {
        vec![
            PrintableCommentItem {
                index: 1,
                page_index: 0,
                anchor_y_pt: 140.0,
                author: "Alice".to_owned(),
                timestamp: "2026-11-27".to_owned(),
                text: "Verify revenue figure against Q4 audit ledger.".to_owned(),
                resolved: false,
            },
            PrintableCommentItem {
                index: 2,
                page_index: 1,
                anchor_y_pt: 260.0,
                author: "Bob".to_owned(),
                timestamp: "2026-11-28".to_owned(),
                text: "Updated appendix reference per legal review.".to_owned(),
                resolved: true,
            },
        ]
    }

    #[test]
    fn print_comments_mode_emits_in_margins_end_of_page_and_end_of_document() {
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let pages = sample_pages();
        let comments = sample_comments();

        // None: exact page count and commands preserved.
        let none_out =
            apply_print_comments_mode(&pages, &comments, PrintCommentsMode::None, &fonts);
        assert_eq!(none_out.len(), pages.len());
        assert_eq!(none_out[0].content_hash(), pages[0].content_hash());
        assert_eq!(none_out[1].content_hash(), pages[1].content_hash());

        // EndOfDocument: appends summary page with bordered cards & shaped glyphs.
        let eod_a =
            apply_print_comments_mode(&pages, &comments, PrintCommentsMode::EndOfDocument, &fonts);
        let eod_b =
            apply_print_comments_mode(&pages, &comments, PrintCommentsMode::EndOfDocument, &fonts);
        assert_eq!(eod_a, eod_b);
        assert_eq!(eod_a.len(), 3);
        let summary_page = &eod_a[2];
        assert!(
            summary_page
                .commands
                .iter()
                .any(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
        );
        assert!(summary_page.commands.iter().any(|c| matches!(
            c,
            DisplayCommand::DrawGlyphRun { glyphs, .. }
                | DisplayCommand::DrawGlyphRunStyled { glyphs, .. }
            if !glyphs.is_empty()
        )));

        // EndOfPage: inserts a dedicated comment sheet immediately after each commented page.
        let eop_out =
            apply_print_comments_mode(&pages, &comments, PrintCommentsMode::EndOfPage, &fonts);
        assert_eq!(eop_out.len(), 4);
        assert_eq!(eop_out[0].commands.len(), 1);
        assert!(
            eop_out[1]
                .commands
                .iter()
                .any(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
        );
        assert!(eop_out[3].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::DrawGlyphRun { glyphs, .. }
                | DisplayCommand::DrawGlyphRunStyled { glyphs, .. }
            if !glyphs.is_empty()
        )));

        // InMargins: expands margin strip & emits bordered callout cards + leader lines + glyphs.
        let margins_a =
            apply_print_comments_mode(&pages, &comments, PrintCommentsMode::InMargins, &fonts);
        let margins_b =
            apply_print_comments_mode(&pages, &comments, PrintCommentsMode::InMargins, &fonts);
        assert_eq!(margins_a, margins_b);
        assert_eq!(margins_a.len(), 2);
        assert!(margins_a[0].width_pt > 612.0);
        assert!(
            margins_a[0]
                .commands
                .iter()
                .any(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
        );
        assert!(margins_a[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePath { .. } | DisplayCommand::StrokePathStyled { .. }
        )));
        assert!(margins_a[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::DrawGlyphRun { glyphs, .. }
                | DisplayCommand::DrawGlyphRunStyled { glyphs, .. }
            if !glyphs.is_empty()
        )));
    }

    #[test]
    fn comments_mode_handles_empty_comments_wrapping_and_pagination() {
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let pages = sample_pages();

        assert_eq!(
            apply_print_comments_mode(&pages, &[], PrintCommentsMode::EndOfDocument, &fonts),
            pages
        );
        assert!(
            apply_print_comments_mode(
                &[],
                &sample_comments(),
                PrintCommentsMode::InMargins,
                &fonts
            )
            .is_empty()
        );

        // Many comments with long tokens trigger deterministic wrapping & multi-page pagination.
        let many: Vec<PrintableCommentItem> = (1..=30)
            .map(|idx| PrintableCommentItem {
                index: idx,
                page_index: 0,
                anchor_y_pt: 50.0,
                author: String::new(),
                timestamp: String::new(),
                text: format!(
                    "Comment #{idx} https://example.com/{} needs careful verification across paragraphs.\nSecond line.",
                    "x".repeat(40)
                ),
                resolved: idx % 2 == 0,
            })
            .collect();

        let eod_many =
            apply_print_comments_mode(&pages, &many, PrintCommentsMode::EndOfDocument, &fonts);
        assert!(eod_many.len() > 3, "30 comments must paginate cleanly");
        for (i, p) in eod_many.iter().enumerate() {
            assert_eq!(p.page_index, i);
        }

        let margin_overflow =
            apply_print_comments_mode(&pages, &many, PrintCommentsMode::InMargins, &fonts);
        assert!(
            margin_overflow.len() > 2,
            "margin overflow must spill cleanly"
        );
    }
}
