use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use krilla::image::Image as KrillaImage;
use krilla::{Document, SerializeSettings};
use rocx_fonts::{DiscoveryMode, FontRegistry, FontResolveQuery, FontWeight};
use rocx_paint_ir::{
    DisplayCommand, GlyphRunSemantics, PageDisplayList, PagePdfSemantics, PositionedGlyph, Rgba8,
};

use super::{CidEmbedContext, CidRunInput, PdfFontCache, try_draw_glyph_run_cid};
use crate::pdf_export::writer::PdfPageWriter;

#[test]
fn multi_y_slice_validates_all_slices_before_drawing_atomically() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let key = fonts
        .resolve(&FontResolveQuery {
            family: "Carlito",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        })
        .expect("Carlito")
        .key;

    let mut page = PageDisplayList::new(0, 400.0, 400.0).unwrap();
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: key.0,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs: vec![
            PositionedGlyph {
                glyph_id: 36,
                x: 40.0,
                y: 100.0,
            },
            PositionedGlyph {
                glyph_id: 37,
                x: 50.0,
                y: 95.0,
            },
        ],
    });

    let mut sem_bad_second = PagePdfSemantics::default();
    sem_bad_second.run_texts.insert(
        0,
        GlyphRunSemantics {
            command_index: 0,
            text: Arc::from("A"),
            glyph_byte_ranges: vec![0..1, 0..0].into_boxed_slice(),
            paragraph_id: None,
        },
    );

    let render_with_cid = |embed: bool, sem: &PagePdfSemantics| -> Vec<u8> {
        let mut doc = Document::new_with(SerializeSettings {
            compress_content_streams: false,
            enable_tagging: false,
            ..SerializeSettings::default()
        });
        let mut font_cache = PdfFontCache::default();
        let outlined = BTreeSet::new();
        let mut image_cache: BTreeMap<u64, KrillaImage> = BTreeMap::new();
        let settings = krilla::page::PageSettings::from_wh(400.0, 400.0).unwrap();
        let mut pdf_page = doc.start_page_with(settings);
        {
            let mut surface = pdf_page.surface();
            let cid_ctx = CidEmbedContext {
                font_cache: &mut font_cache,
                outlined_fonts: &outlined,
                embed_subset_fonts: embed,
            };
            {
                let mut writer = PdfPageWriter::new(
                    &mut surface,
                    &fonts,
                    &page,
                    (400.0, 400.0),
                    &mut image_cache,
                    Some(cid_ctx),
                    Some(sem),
                );
                writer.replay_page(&page.commands, None).unwrap();
            }
            surface.finish();
        }
        pdf_page.finish();
        doc.finish().unwrap()
    };

    // Direct call must return false when slice 2 fails validation.
    let mut doc = Document::new_with(SerializeSettings {
        enable_tagging: false,
        ..SerializeSettings::default()
    });
    let mut page_handle =
        doc.start_page_with(krilla::page::PageSettings::from_wh(400.0, 400.0).unwrap());
    let mut surface = page_handle.surface();
    let mut cache = PdfFontCache::default();
    let outlined = BTreeSet::new();
    let mut cid_ctx = CidEmbedContext {
        font_cache: &mut cache,
        outlined_fonts: &outlined,
        embed_subset_fonts: true,
    };
    let glyphs = match &page.commands[0] {
        DisplayCommand::DrawGlyphRun { glyphs, .. } => glyphs.as_slice(),
        _ => unreachable!(),
    };
    assert!(!try_draw_glyph_run_cid(
        &mut surface,
        &fonts,
        &mut cid_ctx,
        &CidRunInput {
            font_key: key.0,
            size_pt: 12.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0,
            glyphs,
            semantics: sem_bad_second.run_texts.get(&0),
        },
    ));
    drop(surface);
    page_handle.finish();
    drop(doc);

    // Slice 1 must NOT have been partially emitted as CID text before outline fallback.
    let pdf_rejected = render_with_cid(true, &sem_bad_second);
    let pdf_pure_outline = render_with_cid(false, &sem_bad_second);
    assert_eq!(
        pdf_rejected, pdf_pure_outline,
        "rejected multi-Y CID run must emit identical pure-outline PDF without partial slice 1"
    );

    // When both Y-slices are valid, both emit cleanly as Type0 CID glyphs.
    let mut sem_valid = PagePdfSemantics::default();
    sem_valid.run_texts.insert(
        0,
        GlyphRunSemantics {
            command_index: 0,
            text: Arc::from("AB"),
            glyph_byte_ranges: vec![0..1, 1..2].into_boxed_slice(),
            paragraph_id: None,
        },
    );
    let pdf_valid = render_with_cid(true, &sem_valid);
    let ascii = String::from_utf8_lossy(&pdf_valid);
    assert!(ascii.contains("/Subtype/Type0") || ascii.contains("/Subtype /Type0"));
}

#[test]
fn invisible_searchable_cid_emits_extractable_text_for_synthesized_and_variable_runs() {
    use hayro_interpret::hayro_cmap::BfString;
    use hayro_interpret::hayro_syntax::Pdf;
    use hayro_interpret::{
        BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
        InterpreterSettings, SoftMask, interpret_page,
    };
    use rocx_paint_ir::VariableGlyphRun;

    #[derive(Default)]
    struct Collector {
        text: String,
    }
    impl<'a> Device<'a> for Collector {
        fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
        fn push_clip_path(&mut self, _: &ClipPath) {}
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
        fn pop_clip(&mut self) {}
        fn pop_transparency_group(&mut self) {}
        fn draw_path(
            &mut self,
            _: &hayro_interpret::kurbo::BezPath,
            _: DrawProps<'a>,
            _: &DrawMode,
        ) {
        }
        fn draw_glyph_run(
            &mut self,
            glyph_run: &hayro_interpret::font::GlyphRun<'_, 'a>,
            _: DrawProps<'a>,
            draw_mode: &DrawMode,
        ) {
            if matches!(draw_mode, DrawMode::Invisible) {
                return;
            }
            for glyph in glyph_run.glyphs() {
                match glyph.as_unicode() {
                    Some(BfString::Char(ch)) if ch != '\0' => self.text.push(ch),
                    Some(BfString::String(s)) => self.text.push_str(&s),
                    _ => {}
                }
            }
            self.text.push(' ');
        }
    }

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let key = fonts
        .resolve(&FontResolveQuery {
            family: "Carlito",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        })
        .expect("Carlito")
        .key;

    let mut page = PageDisplayList::new(0, 400.0, 400.0).unwrap();
    let make_glyphs = |base: u32, y: f32| {
        vec![
            PositionedGlyph {
                glyph_id: base,
                x: 40.0,
                y,
            },
            PositionedGlyph {
                glyph_id: base + 1,
                x: 50.0,
                y,
            },
        ]
    };
    // Cmd 0: faux bold (0b01)
    page.push(DisplayCommand::DrawGlyphRunStyled {
        font_key: key.0,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        synthesis_flags: 0b01,
        glyphs: make_glyphs(36, 100.0),
    });
    // Cmd 1: faux italic (0b10)
    page.push(DisplayCommand::DrawGlyphRunStyled {
        font_key: key.0,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        synthesis_flags: 0b10,
        glyphs: make_glyphs(38, 120.0),
    });
    // Cmd 2: variable run
    page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
        VariableGlyphRun {
            font_key: key.0,
            size_pt: 12.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0,
            variations: vec![(u32::from_be_bytes(*b"wght"), 600.0)],
            glyphs: make_glyphs(40, 140.0),
        },
    )));

    let mut sem = PagePdfSemantics::default();
    for (idx, word) in [(0usize, "AB"), (1usize, "CD"), (2usize, "EF")] {
        sem.run_texts.insert(
            idx,
            GlyphRunSemantics {
                command_index: idx,
                text: Arc::from(word),
                glyph_byte_ranges: vec![0..1, 1..2].into_boxed_slice(),
                paragraph_id: None,
            },
        );
    }

    let mut doc = Document::new_with(SerializeSettings {
        compress_content_streams: false,
        enable_tagging: false,
        ..SerializeSettings::default()
    });
    let mut cache = PdfFontCache::default();
    let outlined = BTreeSet::new();
    let mut image_cache: BTreeMap<u64, KrillaImage> = BTreeMap::new();
    let mut pdf_page =
        doc.start_page_with(krilla::page::PageSettings::from_wh(400.0, 400.0).unwrap());
    {
        let mut surface = pdf_page.surface();
        let cid_ctx = CidEmbedContext {
            font_cache: &mut cache,
            outlined_fonts: &outlined,
            embed_subset_fonts: true,
        };
        let mut writer = PdfPageWriter::new(
            &mut surface,
            &fonts,
            &page,
            (400.0, 400.0),
            &mut image_cache,
            Some(cid_ctx),
            Some(&sem),
        );
        writer.replay_page(&page.commands, None).unwrap();
        let diags = writer.take_diagnostics();
        let synth_count = diags
            .entries()
            .iter()
            .filter(|e| {
                e.kind == rocx_contracts::FidelityDiagnosticKind::FontOutlineFallbackSynthesized
            })
            .map(|e| e.count)
            .sum::<u32>();
        let var_count = diags
            .entries()
            .iter()
            .filter(|e| {
                e.kind == rocx_contracts::FidelityDiagnosticKind::FontOutlineFallbackVariable
            })
            .map(|e| e.count)
            .sum::<u32>();
        assert_eq!(
            synth_count, 2,
            "expected 2 synthesized-style fallbacks: {diags:?}"
        );
        assert_eq!(
            var_count, 1,
            "expected only 1 variable-font fallback (no double count): {diags:?}"
        );
    }
    pdf_page.finish();
    let pdf_bytes = doc.finish().unwrap();

    let pdf = Pdf::new(Arc::new(pdf_bytes)).unwrap();
    let pg = &pdf.pages()[0];
    let mut ctx = Context::new(
        hayro_interpret::kurbo::Affine::new(pg.initial_transform(true).as_coeffs()),
        hayro_interpret::kurbo::Rect::new(0.0, 0.0, 400.0, 400.0),
        &hayro_interpret::InterpreterCache::new(),
        pdf.xref(),
        InterpreterSettings::default(),
    );
    let mut collector = Collector::default();
    interpret_page(pg, &mut ctx, &mut collector);
    assert!(
        collector.text.contains("AB"),
        "missing faux-bold text: {:?}",
        collector.text
    );
    assert!(
        collector.text.contains("CD"),
        "missing faux-italic text: {:?}",
        collector.text
    );
    assert!(
        collector.text.contains("EF"),
        "missing variable-font text: {:?}",
        collector.text
    );
}
