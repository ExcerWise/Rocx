use std::collections::BTreeMap;
use std::sync::Arc;

use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_paint_ir::{
    DisplayCommand, MAX_IMAGE_DIMENSION_PX, PageDisplayList, PositionedGlyph, RasterImageData,
    Rgba8, kurbo,
};

use super::{PdfPageWriter, panic_message};
use crate::{IoError, export_display_lists_to_pdf};

fn render_with_bundled(pages: &[PageDisplayList]) -> Result<Vec<u8>, IoError> {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    export_display_lists_to_pdf(pages, &fonts)
}

#[test]
fn renders_display_list_to_valid_pdf_bytes() {
    let blank_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    let blank_bytes = render_with_bundled(&[blank_page]).expect("build blank pdf");

    let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(72.0, 72.0, 540.0, 144.0),
        color: Rgba8::rgb(30, 64, 175),
    });
    let bytes = render_with_bundled(&[page.clone()]).expect("build pdf");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
    assert_ne!(bytes, blank_bytes);

    let page2 = PageDisplayList::new(1, 595.3, 841.9).unwrap();
    let multi_bytes = render_with_bundled(&[page, page2]).expect("build multipage pdf");
    assert!(multi_bytes.starts_with(b"%PDF-1."));
    assert!(multi_bytes.windows(5).any(|w| w == b"%%EOF"));
    assert!(multi_bytes.len() > bytes.len());
}

#[test]
fn renders_all_vector_commands_clips_and_squiggles_to_pdf() {
    let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(36.0, 36.0, 576.0, 756.0),
        color: Rgba8::rgba(20, 120, 40, 200),
        width_pt: 2.0,
    });

    let mut path = kurbo::BezPath::new();
    path.move_to((72.0, 200.0));
    path.line_to((200.0, 200.0));
    path.quad_to((240.0, 240.0), (200.0, 280.0));
    path.curve_to((160.0, 300.0), (120.0, 300.0), (72.0, 280.0));
    path.close_path();

    page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        50.0, 150.0, 400.0, 400.0,
    )));
    page.push(DisplayCommand::FillPath {
        path: path.clone(),
        color: Rgba8::rgb(180, 40, 140),
    });
    page.push(DisplayCommand::StrokePath {
        path,
        color: Rgba8::rgb(10, 20, 30),
        width_pt: 1.5,
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: 72.0,
        end_x: 180.0,
        baseline_y: 350.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::rgb(0, 0, 0),
        glyphs: vec![PositionedGlyph {
            glyph_id: 42,
            x: 72.0,
            y: 340.0,
        }],
    });
    page.push(DisplayCommand::PopClip);

    let bytes = render_with_bundled(&[page]).expect("build vector pdf");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
}

#[test]
fn skips_malformed_paths_clips_and_rejects_empty_or_invalid_pages() {
    assert!(matches!(
        render_with_bundled(&[]),
        Err(IoError::PdfExport(_))
    ));

    let mut invalid_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    invalid_page.width_pt = f64::NAN;
    assert!(matches!(
        render_with_bundled(&[invalid_page]),
        Err(IoError::PdfExport(_))
    ));

    let mut huge_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    huge_page.width_pt = f64::MAX;
    assert!(matches!(
        render_with_bundled(&[huge_page]),
        Err(IoError::PdfExport(_))
    ));

    let mut leading_line_to = kurbo::BezPath::new();
    leading_line_to.move_to((0.0, 0.0));
    leading_line_to.line_to((10.0, 10.0));
    leading_line_to.elements_mut()[0] = kurbo::PathEl::LineTo(kurbo::Point::new(5.0, 5.0));

    let mut nan_path = kurbo::BezPath::new();
    nan_path.move_to((0.0, f64::NAN));
    nan_path.line_to((10.0, 10.0));

    let mut page = PageDisplayList::new(0, 200.0, 200.0).unwrap();
    page.push(DisplayCommand::PopClip);
    page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        f64::NAN,
        0.0,
        50.0,
        50.0,
    )));
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(f64::INFINITY, 0.0, 10.0, 10.0),
        color: Rgba8::rgb(0, 0, 0),
    });
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(10.0, 10.0, 50.0, 50.0),
        color: Rgba8::rgb(0, 0, 0),
        width_pt: 0.0,
    });
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(10.0, 10.0, 50.0, 50.0),
        color: Rgba8::rgb(0, 0, 0),
        width_pt: f64::NAN,
    });
    page.push(DisplayCommand::FillPath {
        path: leading_line_to,
        color: Rgba8::rgb(200, 0, 0),
    });
    page.push(DisplayCommand::StrokePath {
        path: nan_path,
        color: Rgba8::rgb(0, 200, 0),
        width_pt: 1.0,
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: -1e20,
        end_x: 1e20,
        baseline_y: 100.0,
        color: Rgba8::rgb(220, 38, 38),
    });

    let bytes = render_with_bundled(&[page]).expect("safely build pdf");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"));

    let mut wide_page = PageDisplayList::new(0, 100_000.0, 200.0).unwrap();
    wide_page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        0.0, 0.0, 100_000.0, 200.0,
    )));
    wide_page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        f64::NAN,
        0.0,
        10.0,
        10.0,
    )));
    wide_page.push(DisplayCommand::PopClip);
    wide_page.push(DisplayCommand::SpellSquiggle {
        start_x: 0.0,
        end_x: 100_000.0,
        baseline_y: 100.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    wide_page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, 1e39, 10.0),
        color: Rgba8::rgb(0, 0, 0),
    });
    wide_page.push(DisplayCommand::PopClip);

    let wide_bytes = render_with_bundled(&[wide_page]).expect("safely build wide pdf");
    assert!(wide_bytes.starts_with(b"%PDF-1."));
    assert!(wide_bytes.windows(5).any(|w| w == b"%%EOF"));
}

#[test]
fn skips_f32_overflowing_1e40_coordinates_without_panicking_or_inf() {
    let mut overflow_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    overflow_page.width_pt = 1e40;
    assert!(matches!(
        render_with_bundled(&[overflow_page]),
        Err(IoError::PdfExport(_))
    ));

    let blank_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    let blank_bytes = render_with_bundled(&[blank_page]).expect("blank pdf");

    let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, 1e40, 100.0),
        color: Rgba8::rgb(255, 0, 0),
    });
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(10.0, 10.0, 100.0, 100.0),
        color: Rgba8::rgb(0, 255, 0),
        width_pt: 1e40,
    });

    let mut overflow_path = kurbo::BezPath::new();
    overflow_path.move_to((0.0, 0.0));
    overflow_path.line_to((1e40, 50.0));
    overflow_path.line_to((50.0, -1e40));
    overflow_path.close_path();
    page.push(DisplayCommand::FillPath {
        path: overflow_path.clone(),
        color: Rgba8::rgb(0, 0, 255),
    });
    page.push(DisplayCommand::StrokePath {
        path: overflow_path,
        color: Rgba8::rgb(0, 0, 255),
        width_pt: 2.0,
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: 10.0,
        end_x: 1e40,
        baseline_y: 120.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: -1e40,
        end_x: 200.0,
        baseline_y: 140.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: 10.0,
        end_x: 200.0,
        baseline_y: 1e40,
        color: Rgba8::rgb(220, 38, 38),
    });

    let bytes = render_with_bundled(&[page]).expect("1e40 commands safely skipped");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
    assert_eq!(bytes, blank_bytes);
    assert!(!bytes.windows(3).any(|w| w == b"inf" || w == b"NaN"));
}

#[test]
fn unwinds_active_clips_and_tags_on_panic_before_surface_drop() {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut doc = krilla::Document::new();
        let settings = krilla::page::PageSettings::from_wh(612.0, 792.0).unwrap();
        let mut pdf_page = doc.start_page_with(settings);
        let mut surface = pdf_page.surface();
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let mut image_cache = BTreeMap::new();
        let page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        let mut writer = PdfPageWriter::new(
            &mut surface,
            &fonts,
            &page,
            (612.0, 792.0),
            &mut image_cache,
            None,
            None,
        );
        writer
            .replay_command(&DisplayCommand::PushClip(kurbo::Rect::new(
                10.0, 10.0, 100.0, 100.0,
            )))
            .expect("push outer clip");
        writer
            .replay_command(&DisplayCommand::PushClip(kurbo::Rect::new(
                20.0, 20.0, 80.0, 80.0,
            )))
            .expect("push inner clip");
        assert_eq!(writer.push_stack.len(), 2);
        writer
            .surface
            .start_tagged(krilla::tagging::ContentTag::Other);
        writer.active_surface_tag = true;
        panic!("simulated krilla panic while clips and tags are active");
    }));

    let payload = result.expect_err("catch_unwind must catch simulated panic without aborting");
    assert_eq!(
        panic_message(payload.as_ref()),
        "simulated krilla panic while clips and tags are active"
    );
}

#[test]
fn rejects_synthetic_draw_image_exceeding_limits_and_bounds_cache() {
    let rect = kurbo::Rect::new(72.0, 72.0, 144.0, 144.0);

    let mut over_pixels = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    over_pixels.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 2001,
            width_px: 4097,
            height_px: 4096,
            rgba8: Arc::from([255_u8; 4]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        render_with_bundled(&[over_pixels]),
        Err(IoError::PdfExport(_))
    ));

    let mut over_dim = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    over_dim.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 2002,
            width_px: MAX_IMAGE_DIMENSION_PX + 1,
            height_px: 1,
            rgba8: Arc::from([255_u8; 4]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        render_with_bundled(&[over_dim]),
        Err(IoError::PdfExport(_))
    ));

    let mut zero_dim = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    zero_dim.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 2003,
            width_px: 0,
            height_px: 4,
            rgba8: Arc::from([]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        render_with_bundled(&[zero_dim]),
        Err(IoError::PdfExport(_))
    ));

    let mut bad_len = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    bad_len.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 2004,
            width_px: 2,
            height_px: 2,
            rgba8: Arc::from([255_u8; 4]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        render_with_bundled(&[bad_len]),
        Err(IoError::PdfExport(_))
    ));

    let mut many_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    for idx in 1_u64..=600 {
        many_page.push(DisplayCommand::DrawImage {
            rect,
            image: Arc::new(RasterImageData {
                id: idx,
                width_px: 1,
                height_px: 1,
                rgba8: Arc::from([10, 20, 30, 255]),
            }),
            opacity: 1.0,
        });
    }
    let pdf_bytes = render_with_bundled(&[many_page])
        .expect("many distinct images render cleanly under cache cap");
    assert!(pdf_bytes.starts_with(b"%PDF-1."));
    assert!(pdf_bytes.windows(5).any(|w| w == b"%%EOF"));
}

fn build_var_sfnt_for_pdf_test() -> Vec<u8> {
    let p16 = |b: &mut Vec<u8>, v: i16| b.extend_from_slice(&v.to_be_bytes());
    let u16b = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_be_bytes());
    let u32b = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_be_bytes());

    let mut head = Vec::new();
    u32b(&mut head, 0x0001_0000);
    u32b(&mut head, 0x0001_0000);
    u32b(&mut head, 0);
    u32b(&mut head, 0x5F0F_3CF5);
    u16b(&mut head, 0x000B);
    u16b(&mut head, 1000);
    head.resize(44, 0);
    p16(&mut head, 700);
    p16(&mut head, 700);
    head.resize(54, 0);

    let mut hhea = Vec::new();
    u32b(&mut hhea, 0x0001_0000);
    p16(&mut hhea, 800);
    p16(&mut hhea, -200);
    hhea.resize(34, 0);
    u16b(&mut hhea, 2);

    let mut hmtx = Vec::new();
    u16b(&mut hmtx, 500);
    p16(&mut hmtx, 0);
    u16b(&mut hmtx, 600);
    p16(&mut hmtx, 100);

    let mut maxp = Vec::new();
    u32b(&mut maxp, 0x0001_0000);
    u16b(&mut maxp, 2);
    u16b(&mut maxp, 4);
    u16b(&mut maxp, 1);
    maxp.resize(32, 0);

    let mut fvar = Vec::new();
    u32b(&mut fvar, 0x0001_0000);
    u16b(&mut fvar, 16);
    u16b(&mut fvar, 2);
    u16b(&mut fvar, 1);
    u16b(&mut fvar, 20);
    u16b(&mut fvar, 0);
    u16b(&mut fvar, 4);
    fvar.extend_from_slice(b"wght");
    u32b(&mut fvar, 100 << 16);
    u32b(&mut fvar, 400 << 16);
    u32b(&mut fvar, 900 << 16);
    u16b(&mut fvar, 0);
    u16b(&mut fvar, 256);

    let mut glyf = Vec::new();
    p16(&mut glyf, 1);
    p16(&mut glyf, 100);
    p16(&mut glyf, 0);
    p16(&mut glyf, 500);
    p16(&mut glyf, 700);
    u16b(&mut glyf, 3);
    u16b(&mut glyf, 0);
    glyf.extend_from_slice(&[0x01; 4]);
    for dx in [100i16, 0, 400, 0] {
        p16(&mut glyf, dx);
    }
    for dy in [0i16, 700, 0, -700] {
        p16(&mut glyf, dy);
    }

    let mut loca = Vec::new();
    u16b(&mut loca, 0);
    u16b(&mut loca, 0);
    u16b(&mut loca, (glyf.len() / 2) as u16);

    let mut ser = vec![0x00, 0x47];
    for dx in [0i16, 0, 200, 200, 0, 200, 0, 0] {
        p16(&mut ser, dx);
    }
    ser.push(0x87);
    let mut g1 = Vec::new();
    u16b(&mut g1, 1);
    u16b(&mut g1, 10);
    u16b(&mut g1, ser.len() as u16);
    u16b(&mut g1, 0xA000);
    u16b(&mut g1, 0x4000);
    g1.extend_from_slice(&ser);
    if g1.len() % 2 != 0 {
        g1.push(0);
    }
    let mut gvar = Vec::new();
    u32b(&mut gvar, 0x0001_0000);
    u16b(&mut gvar, 1);
    u16b(&mut gvar, 0);
    u32b(&mut gvar, 0);
    u16b(&mut gvar, 2);
    u16b(&mut gvar, 0);
    u32b(&mut gvar, 26);
    u16b(&mut gvar, 0);
    u16b(&mut gvar, 0);
    u16b(&mut gvar, (g1.len() / 2) as u16);
    gvar.extend_from_slice(&g1);

    let mut cmap = Vec::new();
    u16b(&mut cmap, 0);
    u16b(&mut cmap, 1);
    u16b(&mut cmap, 3);
    u16b(&mut cmap, 1);
    u32b(&mut cmap, 12);
    u16b(&mut cmap, 4);
    u16b(&mut cmap, 32);
    u16b(&mut cmap, 0);
    u16b(&mut cmap, 4);
    u16b(&mut cmap, 4);
    u16b(&mut cmap, 1);
    u16b(&mut cmap, 0);
    u16b(&mut cmap, 0x41);
    u16b(&mut cmap, 0xFFFF);
    u16b(&mut cmap, 0);
    u16b(&mut cmap, 0x41);
    u16b(&mut cmap, 0xFFFF);
    p16(&mut cmap, -64);
    u16b(&mut cmap, 1);
    u32b(&mut cmap, 0);

    let mut name = Vec::new();
    let fam: Vec<u16> = "VarPdfTest".encode_utf16().collect();
    u16b(&mut name, 0);
    u16b(&mut name, 1);
    u16b(&mut name, 18);
    u16b(&mut name, 3);
    u16b(&mut name, 1);
    u16b(&mut name, 0x0409);
    u16b(&mut name, 1);
    u16b(&mut name, (fam.len() * 2) as u16);
    u16b(&mut name, 0);
    for u in fam {
        u16b(&mut name, u);
    }

    let mut os2 = Vec::new();
    u16b(&mut os2, 4);
    os2.resize(96, 0);
    let mut post = Vec::new();
    u32b(&mut post, 0x0003_0000);
    post.resize(32, 0);

    let tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"OS/2", os2),
        (b"cmap", cmap),
        (b"fvar", fvar),
        (b"glyf", glyf),
        (b"gvar", gvar),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", name),
        (b"post", post),
    ];
    let mut out = Vec::new();
    u32b(&mut out, 0x0001_0000);
    u16b(&mut out, tables.len() as u16);
    u16b(&mut out, 128);
    u16b(&mut out, 3);
    u16b(&mut out, 64);
    let mut off = 12 + tables.len() * 16;
    let mut payload = Vec::new();
    for (tag, mut data) in tables {
        let len = data.len() as u32;
        while data.len() % 4 != 0 {
            data.push(0);
        }
        out.extend_from_slice(tag);
        u32b(&mut out, 0);
        u32b(&mut out, off as u32);
        u32b(&mut out, len);
        off += data.len();
        payload.extend_from_slice(&data);
    }
    out.extend_from_slice(&payload);
    out
}

#[test]
fn variable_glyph_run_exports_to_pdf_deterministically() {
    use rocx_fonts::DiscoveryMode;
    use rocx_paint_ir::VariableGlyphRun;

    use super::validate_page_complexity;
    use crate::limits::MAX_PDF_GLYPHS_PER_PAGE;
    use crate::pdf_export::export_display_lists_to_pdf;

    let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let key = fonts
        .register_font_bytes(None, build_var_sfnt_for_pdf_test(), 0)
        .expect("register var font");
    let wght = u32::from_be_bytes(*b"wght");

    let make_page = |weight_val: f32, glyph_count: usize| {
        let mut page = PageDisplayList::new(0, 300.0, 300.0).expect("page");
        page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
            VariableGlyphRun {
                font_key: key.0,
                size_pt: 24.0,
                color: Rgba8::BLACK,
                synthesis_flags: 0,
                variations: vec![(wght, weight_val)],
                glyphs: vec![
                    PositionedGlyph {
                        glyph_id: 1,
                        x: 36.0,
                        y: 120.0,
                    };
                    glyph_count
                ],
            },
        )));
        page
    };

    let over_cap = make_page(400.0, MAX_PDF_GLYPHS_PER_PAGE + 1);
    assert!(matches!(
        validate_page_complexity(&over_cap),
        Err(IoError::LimitExceeded(_))
    ));

    let p400 = make_page(400.0, 1);
    let p700 = make_page(700.0, 1);
    validate_page_complexity(&p400).expect("within complexity cap");

    let pdf_400_a =
        export_display_lists_to_pdf(std::slice::from_ref(&p400), &fonts).expect("pdf 400 a");
    let pdf_400_b = export_display_lists_to_pdf(&[p400], &fonts).expect("pdf 400 b");
    let pdf_700 = export_display_lists_to_pdf(&[p700], &fonts).expect("pdf 700");

    assert!(pdf_400_a.starts_with(b"%PDF-1."));
    assert_eq!(pdf_400_a, pdf_400_b);
    assert_ne!(pdf_400_a, pdf_700);

    let mut edge_page = PageDisplayList::new(0, 300.0, 300.0).expect("page");
    edge_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
        VariableGlyphRun {
            font_key: key.0,
            size_pt: 24.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0b11,
            variations: vec![(wght, 700.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 36.0,
                y: 120.0,
            }],
        },
    )));
    edge_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
        VariableGlyphRun {
            font_key: key.0,
            size_pt: 0.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0,
            variations: vec![(wght, 700.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 36.0,
                y: 120.0,
            }],
        },
    )));
    edge_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
        VariableGlyphRun {
            font_key: key.0,
            size_pt: 24.0,
            color: Rgba8::TRANSPARENT,
            synthesis_flags: 0,
            variations: vec![(wght, 700.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 36.0,
                y: 120.0,
            }],
        },
    )));
    let pdf_edge = export_display_lists_to_pdf(&[edge_page], &fonts).expect("edge pdf");
    assert!(pdf_edge.starts_with(b"%PDF-1."));
    assert_ne!(pdf_edge, pdf_700);
}

#[test]
fn emits_clip_path_brush_layers_and_stroked_glyphs_into_pdf() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
        LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop, StrokeCap, StrokeDash,
        StrokeJoin, StrokedGlyphRun,
    };

    let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let key = fonts
        .register_font_bytes(None, build_var_sfnt_for_pdf_test(), 0)
        .expect("register var font");
    let mut page = PageDisplayList::new(0, 400.0, 400.0).expect("page");

    let mut clip_path = kurbo::BezPath::new();
    clip_path.move_to((20.0, 20.0));
    clip_path.line_to((300.0, 20.0));
    clip_path.line_to((300.0, 300.0));
    clip_path.line_to((20.0, 300.0));
    clip_path.close_path();

    page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
        path: clip_path.clone(),
        fill_rule: PaintFillRule::EvenOdd,
    })));
    page.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Multiply,
        opacity: 0.75,
        blur_radius_pt: 4.0,
    });
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: clip_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::LinearGradient {
            start: kurbo::Point::new(20.0, 20.0),
            end: kurbo::Point::new(300.0, 20.0),
            spread: BrushSpread::Repeat,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(220, 38, 38),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(37, 99, 235),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: clip_path.clone(),
        fill_rule: PaintFillRule::EvenOdd,
        brush: PaintBrush::RadialGradient {
            center0: kurbo::Point::new(100.0, 100.0),
            radius0: 5.0,
            center1: kurbo::Point::new(100.0, 100.0),
            radius1: 80.0,
            spread: BrushSpread::Reflect,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgba(255, 255, 0, 200),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(0, 128, 0),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    let tile_img = Arc::new(RasterImageData {
        id: 77,
        width_px: 2,
        height_px: 2,
        rgba8: Arc::from(vec![
            255, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 255,
        ]),
    });
    page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: clip_path,
        style: BrushStrokeStyle {
            brush: PaintBrush::Pattern {
                image: tile_img,
                tile_width_pt: 8.0,
                tile_height_pt: 8.0,
                opacity: 0.5,
                transform: kurbo::Affine::IDENTITY,
            },
            width_pt: 3.0,
            miter_limit: 4.0,
            cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            dash: StrokeDash::Solid,
            custom_dash: Some((vec![4.0, 2.0], 1.0)),
        },
    })));
    page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: key.0,
        size_pt: 24.0,
        synthesis_flags: 0,
        variations: Vec::new(),
        glyphs: vec![PositionedGlyph {
            glyph_id: 1,
            x: 40.0,
            y: 80.0,
        }],
        stroke: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::rgb(10, 20, 30)),
            width_pt: 1.5,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Solid,
            custom_dash: None,
        },
    })));
    page.push(DisplayCommand::PopLayer);
    page.push(DisplayCommand::PopClip);

    let bytes = export_display_lists_to_pdf(&[page], &fonts).expect("export complex pdf");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
    assert!(bytes.windows(8).any(|w| w == b"/Shading"));
    assert!(bytes.windows(8).any(|w| w == b"/Pattern"));
}

#[test]
fn hostile_pdf_brush_and_nesting_inputs_stay_bounded_and_unbalanced_pops_clean_up() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
        LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop, StrokeCap, StrokeDash,
        StrokeJoin,
    };

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut page = PageDisplayList::new(0, 200.0, 200.0).expect("page");
    let mut rect_path = kurbo::BezPath::new();
    rect_path.move_to((10.0, 10.0));
    rect_path.line_to((80.0, 10.0));
    rect_path.line_to((80.0, 80.0));
    rect_path.line_to((10.0, 80.0));
    rect_path.close_path();

    // Deeply nested clips + layers + hostile singular gradient + extreme coords
    for _ in 0..35 {
        page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: rect_path.clone(),
            fill_rule: PaintFillRule::NonZero,
        })));
        page.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Overlay,
            opacity: f32::NAN,
            blur_radius_pt: 1e8,
        });
    }
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: rect_path.clone(),
        fill_rule: PaintFillRule::EvenOdd,
        brush: PaintBrush::LinearGradient {
            start: kurbo::Point::new(0.0, 0.0),
            end: kurbo::Point::new(100.0, 0.0),
            spread: BrushSpread::Repeat,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::BLACK,
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::WHITE,
                },
            ],
            transform: kurbo::Affine::scale_non_uniform(0.0, 1.0),
        },
    })));
    let tiny_img = Arc::new(RasterImageData {
        id: 91,
        width_px: 1,
        height_px: 1,
        rgba8: Arc::from(vec![0, 0, 0, 255]),
    });
    page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: rect_path,
        style: BrushStrokeStyle {
            brush: PaintBrush::Pattern {
                image: tiny_img,
                tile_width_pt: 1e9,
                tile_height_pt: 1e9,
                opacity: 1.0,
                transform: kurbo::Affine::IDENTITY,
            },
            width_pt: 2.0,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Solid,
            custom_dash: Some((vec![0.0; 128], f32::NAN)),
        },
    })));
    // Leave clips/layers unpopped to verify Drop/pop_all_state prevents krilla finish panics.
    let bytes = export_display_lists_to_pdf(&[page], &fonts).expect("bounded pdf export");
    assert!(bytes.starts_with(b"%PDF-1."));
}

#[test]
fn pdfa2b_clamps_repeat_spread_bounds_q_nesting_and_cleans_up_tags_on_error() {
    use std::collections::BTreeSet;

    use krilla::Document;
    use krilla::SerializeSettings;
    use krilla::configure::{Archival, ConfigurationBuilder};
    use krilla::tagging::TagTree;
    use rocx_contracts::FidelityDiagnosticKind;
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokeStyle, ClipPathCommand, GlyphRunSemantics,
        LayerBlendMode, PagePdfSemantics, PaintBrush, PaintFillRule, PaintGradientStop,
        PdfBlockRole, PdfSemanticNode, StrokeCap, StrokeDash, StrokeJoin, StrokedGlyphRun,
    };

    use crate::pdf_export::PdfComplianceProfile;
    use crate::pdf_export::fonts::{CidEmbedContext, PdfFontCache};
    use crate::pdf_export::semantic::PageTagSession;

    let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let key = fonts
        .register_font_bytes(None, build_var_sfnt_for_pdf_test(), 0)
        .expect("register test font");

    let config = ConfigurationBuilder::new()
        .with_archival_validator(Archival::A2_B)
        .finish()
        .expect("pdfa2b config");
    let settings = SerializeSettings {
        compress_content_streams: false,
        no_device_cs: true,
        xmp_metadata: true,
        enable_tagging: true,
        configuration: config,
        ..SerializeSettings::default()
    };

    let mut page = PageDisplayList::new(0, 400.0, 400.0).expect("page");
    let mut rect_path = kurbo::BezPath::new();
    rect_path.move_to((10.0, 10.0));
    rect_path.line_to((200.0, 10.0));
    rect_path.line_to((200.0, 200.0));
    rect_path.line_to((10.0, 200.0));
    rect_path.close_path();

    // Push 30 nested clips (> 28 PDF/A-2b q/Q limit) to verify MAX_PDFA2B_STATE_DEPTH clamping.
    for _ in 0..30 {
        page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: rect_path.clone(),
            fill_rule: PaintFillRule::EvenOdd,
        })));
    }
    // Repeat spread gradient must clamp to Pad so PDF/A-2b rejects zero PostScript code.
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: rect_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::LinearGradient {
            start: kurbo::Point::new(10.0, 10.0),
            end: kurbo::Point::new(200.0, 10.0),
            spread: BrushSpread::Repeat,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(200, 0, 0),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(0, 0, 200),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    let tile_img = Arc::new(RasterImageData {
        id: 77,
        width_px: 2,
        height_px: 2,
        rgba8: Arc::from(vec![
            255, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 255,
        ]),
    });
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: rect_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::RadialGradient {
            center0: kurbo::Point::new(100.0, 100.0),
            radius0: 5.0,
            center1: kurbo::Point::new(100.0, 100.0),
            radius1: 75.0,
            spread: BrushSpread::Reflect,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(255, 200, 0),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(0, 128, 64),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: rect_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::Pattern {
            image: tile_img,
            tile_width_pt: 8.0,
            tile_height_pt: 8.0,
            opacity: 0.5,
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    // Closed triangle double border must preserve triangular geometry.
    let mut tri = kurbo::BezPath::new();
    tri.move_to((20.0, 180.0));
    tri.line_to((80.0, 120.0));
    tri.line_to((140.0, 180.0));
    tri.close_path();
    page.push(DisplayCommand::StrokePathBrush(Box::new(
        rocx_paint_ir::BrushStrokePath {
            path: tri,
            style: BrushStrokeStyle {
                brush: PaintBrush::Solid(Rgba8::rgb(40, 40, 40)),
                width_pt: 3.0,
                miter_limit: 4.0,
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
                dash: StrokeDash::Double,
                custom_dash: None,
            },
        },
    )));
    page.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Multiply,
        opacity: 0.8,
        blur_radius_pt: 2.0,
    });
    let stroke_cmd_idx = page.commands.len();
    page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: key.0,
        size_pt: 20.0,
        synthesis_flags: 0,
        variations: Vec::new(),
        glyphs: vec![PositionedGlyph {
            glyph_id: 1,
            x: 40.0,
            y: 80.0,
        }],
        stroke: BrushStrokeStyle {
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(40.0, 80.0),
                end: kurbo::Point::new(80.0, 80.0),
                spread: BrushSpread::Repeat,
                stops: vec![
                    PaintGradientStop {
                        offset: 0.0,
                        color: Rgba8::BLACK,
                    },
                    PaintGradientStop {
                        offset: 1.0,
                        color: Rgba8::rgb(20, 40, 180),
                    },
                ],
                transform: kurbo::Affine::IDENTITY,
            },
            width_pt: 1.2,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Solid,
            custom_dash: None,
        },
    })));
    let double_glyph_idx = page.commands.len();
    page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: key.0,
        size_pt: 20.0,
        synthesis_flags: 0,
        variations: Vec::new(),
        glyphs: vec![PositionedGlyph {
            glyph_id: 1,
            x: 120.0,
            y: 80.0,
        }],
        stroke: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::BLACK),
            width_pt: 3.0,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Double,
            custom_dash: None,
        },
    })));
    page.push(DisplayCommand::PopLayer);
    for _ in 0..30 {
        page.push(DisplayCommand::PopClip);
    }

    let mut run_texts = BTreeMap::new();
    run_texts.insert(
        stroke_cmd_idx,
        GlyphRunSemantics {
            command_index: stroke_cmd_idx,
            text: Arc::from("A"),
            glyph_byte_ranges: std::iter::once(0..1).collect(),
            paragraph_id: None,
        },
    );
    run_texts.insert(
        double_glyph_idx,
        GlyphRunSemantics {
            command_index: double_glyph_idx,
            text: Arc::from("B"),
            glyph_byte_ranges: std::iter::once(0..1).collect(),
            paragraph_id: None,
        },
    );
    let page_sem = PagePdfSemantics {
        blocks: vec![PdfSemanticNode {
            role: PdfBlockRole::Paragraph,
            start_cmd: stroke_cmd_idx,
            end_cmd: double_glyph_idx + 1,
            alt_text: None,
            children: Vec::new(),
        }],
        run_texts,
        ..PagePdfSemantics::default()
    };

    let mut doc = Document::new_with(settings);
    let mut pdf_page = doc.start_page_with(super::validate_page_settings(&page).expect("dims").2);
    let mut image_cache = BTreeMap::new();
    let mut font_cache = PdfFontCache::default();
    let outlined = BTreeSet::new();
    let mut tag_session = PageTagSession::new_with_outlined_fonts(&page_sem, Vec::new(), &outlined);
    let diagnostics = {
        let mut surface = pdf_page.surface();
        let mut writer = PdfPageWriter::new(
            &mut surface,
            &fonts,
            &page,
            (400.0, 400.0),
            &mut image_cache,
            Some(CidEmbedContext {
                font_cache: &mut font_cache,
                outlined_fonts: &outlined,
                embed_subset_fonts: true,
            }),
            Some(&page_sem),
        )
        .with_compliance_profile(PdfComplianceProfile::PdfA2b);
        writer
            .replay_page(&page.commands, Some(&mut tag_session))
            .expect("replay pdfa2b");
        let diags = writer.take_diagnostics();
        drop(writer);
        surface.finish();
        diags
    };
    pdf_page.finish();
    let mut tag_tree = TagTree::new();
    tag_session.finish_into(&mut tag_tree);
    doc.set_tag_tree(tag_tree);
    let bytes = doc
        .finish()
        .expect("krilla PDF/A-2b validation must succeed");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(diagnostics.entries().iter().any(|entry| entry.kind
        == FidelityDiagnosticKind::UnsupportedFillPattern
        && entry.code == "layer_blur_fallback"));
    assert!(diagnostics.entries().iter().any(|entry| {
        entry.kind == FidelityDiagnosticKind::FontOutlineFallbackUnsubsettable
            && entry.code == "double_stroke_outline"
    }));

    // Verify unwind / early Err cleanup with active open tag + clip state does not panic.
    let mut err_page = PageDisplayList::new(0, 200.0, 200.0).expect("page");
    err_page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        0.0, 0.0, 50.0, 50.0,
    )));
    err_page.push(DisplayCommand::DrawImage {
        rect: kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        image: Arc::new(RasterImageData {
            id: 505,
            width_px: 2,
            height_px: 2,
            rgba8: Arc::from(vec![0; 4]), // malformed length triggers Err
        }),
        opacity: 1.0,
    });
    let mut doc_err = Document::new();
    let mut page_err =
        doc_err.start_page_with(super::validate_page_settings(&err_page).expect("dims").2);
    let err_sem = PagePdfSemantics {
        blocks: vec![PdfSemanticNode {
            role: PdfBlockRole::Figure,
            start_cmd: 1,
            end_cmd: 2,
            alt_text: Some(Arc::from("bad")),
            children: Vec::new(),
        }],
        ..PagePdfSemantics::default()
    };
    let mut tag_err = PageTagSession::new(&err_sem, Vec::new());
    {
        let mut surface = page_err.surface();
        let mut writer = PdfPageWriter::new(
            &mut surface,
            &fonts,
            &err_page,
            (200.0, 200.0),
            &mut image_cache,
            None,
            Some(&err_sem),
        );
        let res = writer.replay_page(&err_page.commands, Some(&mut tag_err));
        assert!(res.is_err());
        drop(writer);
        // Surface drops without finish panic because PdfPageWriter::drop balanced push/tag state.
    }
    drop(tag_err);
    drop(page_err);
}
