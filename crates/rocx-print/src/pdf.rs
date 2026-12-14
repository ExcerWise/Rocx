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
mod tests {
    use rocx_contracts::{PrintColorMode, PrintCommentsMode};
    use rocx_paint_ir::{DisplayCommand, PageDisplayList, Rgba8, kurbo};

    use crate::{
        PrintError, PrintableCommentItem, build_print_pdf_with_comments,
        render_display_lists_to_pdf,
    };

    #[test]
    fn renders_display_list_to_valid_pdf_bytes_and_rejects_empty() {
        assert!(matches!(
            render_display_lists_to_pdf(&[]),
            Err(PrintError::PdfBuild(_))
        ));

        let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(72.0, 72.0, 540.0, 144.0),
            color: Rgba8::rgb(30, 64, 175),
        });
        let bytes = render_display_lists_to_pdf(&[page]).expect("build pdf");
        assert!(bytes.starts_with(b"%PDF-1."));
        assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
    }

    #[test]
    fn build_print_pdf_handles_collated_and_uncollated_copies_with_imposition() {
        let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
        let p0 = PageDisplayList::new(0, 612.0, 792.0).expect("p0");
        let p1 = PageDisplayList::new(1, 612.0, 792.0).expect("p1");
        let pages = [p0, p1];

        for collate in [true, false] {
            let cfg = crate::PrintPipelineConfig {
                job: crate::PrintJobConfig {
                    range_spec: Some("1-2".to_owned()),
                    parity: crate::PrintParity::All,
                    copies: 2,
                    collate,
                },
                imposition: crate::ImpositionMode::NUp {
                    pages_per_sheet: crate::NUpCount::Two,
                    order: crate::NUpOrder::LeftToRightTopToBottom,
                    draw_borders: false,
                },
                sheet_size: Some(crate::SheetSize::LETTER_LANDSCAPE),
                ..Default::default()
            };
            let pdf_bytes = crate::build_print_pdf(&pages, &fonts, &cfg).expect("print pdf");
            assert!(pdf_bytes.starts_with(b"%PDF-1."));
        }

        let err = PrintError::TooManyCopies(1000);
        assert!(err.to_string().contains("1000"));
    }

    #[test]
    fn build_print_pdf_with_comments_applies_comments_and_color_before_imposition() {
        let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
        let mut p0 = PageDisplayList::new(0, 612.0, 792.0).expect("p0");
        p0.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(0.0, 0.0, 612.0, 792.0),
            color: Rgba8::WHITE,
        });
        let mut p1 = PageDisplayList::new(1, 612.0, 792.0).expect("p1");
        p1.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(50.0, 50.0, 200.0, 120.0),
            color: Rgba8::rgb(200, 40, 20),
        });
        let pages = [p0, p1];
        let comments = vec![
            PrintableCommentItem {
                index: 1,
                page_index: 0,
                anchor_y_pt: 120.0,
                author: "Alice".to_owned(),
                timestamp: "2026-11-27".to_owned(),
                text: "Included comment".to_owned(),
                resolved: false,
            },
            PrintableCommentItem {
                index: 2,
                page_index: 1,
                anchor_y_pt: 200.0,
                author: "Bob".to_owned(),
                timestamp: "2026-11-28".to_owned(),
                text: "Filtered out when printing page 1".to_owned(),
                resolved: false,
            },
        ];

        let cfg = crate::PrintPipelineConfig {
            job: crate::PrintJobConfig {
                range_spec: Some("1".to_owned()),
                parity: crate::PrintParity::All,
                copies: 1,
                collate: true,
            },
            color_mode: PrintColorMode::Grayscale,
            comments_mode: PrintCommentsMode::EndOfDocument,
            ..Default::default()
        };
        let pdf_a = build_print_pdf_with_comments(&pages, &comments, &fonts, &cfg).expect("pdf");
        let pdf_b = build_print_pdf_with_comments(&pages, &comments, &fonts, &cfg).expect("pdf");
        assert_eq!(pdf_a, pdf_b);
        assert!(pdf_a.starts_with(b"%PDF-1."));
    }

    #[test]
    fn print_pdf_pipeline_handles_brush_layers_clip_path_and_stroked_glyphs() {
        use rocx_paint_ir::{
            BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
            LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop, PositionedGlyph,
            StrokeCap, StrokeDash, StrokeJoin, StrokedGlyphRun,
        };

        let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
        let mut page = PageDisplayList::new(0, 300.0, 400.0).expect("page");
        let mut p = kurbo::BezPath::new();
        p.move_to((20.0, 20.0));
        p.line_to((200.0, 20.0));
        p.line_to((200.0, 120.0));
        p.line_to((20.0, 120.0));
        p.close_path();

        page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: p.clone(),
            fill_rule: PaintFillRule::EvenOdd,
        })));
        page.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Overlay,
            opacity: 0.75,
            blur_radius_pt: 2.0,
        });
        page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: p.clone(),
            fill_rule: PaintFillRule::NonZero,
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(20.0, 0.0),
                end: kurbo::Point::new(200.0, 0.0),
                spread: BrushSpread::Pad,
                stops: vec![
                    PaintGradientStop {
                        offset: 0.0,
                        color: Rgba8::rgb(200, 50, 50),
                    },
                    PaintGradientStop {
                        offset: 1.0,
                        color: Rgba8::rgb(50, 50, 200),
                    },
                ],
                transform: kurbo::Affine::IDENTITY,
            },
        })));
        page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path: p,
            style: BrushStrokeStyle {
                brush: PaintBrush::Solid(Rgba8::rgb(10, 10, 10)),
                width_pt: 2.0,
                miter_limit: 4.0,
                cap: StrokeCap::Round,
                join: StrokeJoin::Round,
                dash: StrokeDash::Dashed,
                custom_dash: None,
            },
        })));
        page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
            font_key: 1,
            size_pt: 18.0,
            synthesis_flags: 0,
            variations: Vec::new(),
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 40.0,
                y: 80.0,
            }],
            stroke: BrushStrokeStyle {
                brush: PaintBrush::Solid(Rgba8::BLACK),
                width_pt: 1.0,
                miter_limit: 4.0,
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
                dash: StrokeDash::Solid,
                custom_dash: None,
            },
        })));
        page.push(DisplayCommand::PopLayer);
        page.push(DisplayCommand::PopClip);

        let cfg = crate::PrintPipelineConfig {
            color_mode: PrintColorMode::Grayscale,
            imposition: crate::ImpositionMode::NUp {
                pages_per_sheet: crate::NUpCount::Two,
                order: crate::NUpOrder::LeftToRightTopToBottom,
                draw_borders: true,
            },
            sheet_size: Some(crate::SheetSize::LETTER_LANDSCAPE),
            ..Default::default()
        };
        let bytes = crate::build_print_pdf(&[page], &fonts, &cfg).expect("print pdf");
        assert!(bytes.starts_with(b"%PDF-1."));
    }
}
