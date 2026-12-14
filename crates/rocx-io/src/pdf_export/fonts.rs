//! CID-keyed subsetted OpenType embedding adapter and bounded outline fallback for `krilla`.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use krilla::color::rgb;
use krilla::geom::Point as KrillaPoint;
use krilla::num::NormalizedF32;
use krilla::paint::{Fill, FillRule, Stroke as KrillaStroke};
use krilla::surface::Surface;
use krilla::text::{Font as KrillaFont, Glyph as KrillaGlyphTrait, GlyphId};
use rocx_fonts::{FontKey, FontRegistry};
use rocx_paint_ir::{GlyphRunSemantics, PositionedGlyph, Rgba8};

/// Pre-shaped glyph adapter bridging `rocx-paint-ir` positioned glyphs into `krilla::text::Glyph`.
#[derive(Debug, Clone)]
pub(crate) struct PreShapedGlyphAdapter {
    glyph_id: GlyphId,
    text_range: Range<usize>,
    norm_x_advance: f32,
}

impl KrillaGlyphTrait for PreShapedGlyphAdapter {
    fn glyph_id(&self) -> GlyphId {
        self.glyph_id
    }

    fn text_range(&self) -> Range<usize> {
        self.text_range.clone()
    }

    fn x_advance(&self, size: f32) -> f32 {
        self.norm_x_advance * size
    }

    fn x_offset(&self, _size: f32) -> f32 {
        0.0
    }

    fn y_offset(&self, _size: f32) -> f32 {
        0.0
    }

    fn y_advance(&self, _size: f32) -> f32 {
        0.0
    }

    fn location(&self) -> Option<krilla::surface::Location> {
        None
    }
}

/// Lazy OpenType font cache for `krilla`, preserving reverse `Font -> FontKey` mapping via linear scan.
#[derive(Default)]
pub(crate) struct PdfFontCache {
    faces: BTreeMap<FontKey, Option<KrillaFont>>,
    // `krilla::text::Font` implements `Eq + Hash` (not `Ord`); reverse lookup uses equality scan.
    font_to_key: Vec<(KrillaFont, FontKey)>,
}

impl PdfFontCache {
    pub(crate) fn get_or_load(&mut self, fonts: &FontRegistry, key: FontKey) -> Option<KrillaFont> {
        if let Some(cached) = self.faces.get(&key) {
            return cached.clone();
        }
        let loaded = fonts.face_data(key).and_then(|(data, face_index)| {
            let shared = data.into_shared_bytes();
            KrillaFont::new(krilla::Data::from(shared), face_index)
        });
        if let Some(font) = &loaded
            && !self.font_to_key.iter().any(|(_, k)| *k == key)
        {
            self.font_to_key.push((font.clone(), key));
        }
        self.faces.insert(key, loaded.clone());
        loaded
    }

    pub(crate) fn resolve_key_for_krilla_font(&self, target: &KrillaFont) -> Option<FontKey> {
        self.font_to_key
            .iter()
            .find(|(font, _)| font == target)
            .map(|(_, key)| *key)
    }
}

/// Shared CID embedding state across pages of one export attempt.
pub(crate) struct CidEmbedContext<'a> {
    pub(crate) font_cache: &'a mut PdfFontCache,
    pub(crate) outlined_fonts: &'a BTreeSet<FontKey>,
    pub(crate) embed_subset_fonts: bool,
}

/// Input description for one display-list glyph run.
pub(crate) struct CidRunInput<'a> {
    pub(crate) font_key: u64,
    pub(crate) size_pt: f32,
    pub(crate) color: Rgba8,
    pub(crate) synthesis_flags: u8,
    pub(crate) glyphs: &'a [PositionedGlyph],
    pub(crate) semantics: Option<&'a GlyphRunSemantics>,
}

/// Draws a glyph run via CID subsetting when all safety, text, and font preconditions hold.
///
/// Returns `false` if the caller should draw the run via outline fallback (`glyph_outline_styled`).
pub(crate) fn try_draw_glyph_run_cid(
    surface: &mut Surface<'_>,
    fonts: &FontRegistry,
    cid_ctx: &mut CidEmbedContext<'_>,
    run: &CidRunInput<'_>,
) -> bool {
    try_draw_cid_inner(surface, fonts, cid_ctx, run, false)
}

/// Emits a zero-opacity searchable CID text overlay for outlined glyph runs
/// (faux-bold, faux-italic, or variable-font runs) without altering visible strokes/fills.
pub(crate) fn try_draw_invisible_searchable_cid(
    surface: &mut Surface<'_>,
    fonts: &FontRegistry,
    cid_ctx: &mut CidEmbedContext<'_>,
    run: &CidRunInput<'_>,
) -> bool {
    try_draw_cid_inner(surface, fonts, cid_ctx, run, true)
}

struct PreparedCidSlices<'a> {
    font: KrillaFont,
    text: &'a str,
    slices: Vec<(KrillaPoint, Vec<PreShapedGlyphAdapter>)>,
}

/// Draws a stroked glyph run as CID-embedded PDF glyphs (`1 Tr`) when eligible.
pub(crate) fn try_draw_stroked_glyph_run_cid(
    surface: &mut Surface<'_>,
    fonts: &FontRegistry,
    cid_ctx: &mut CidEmbedContext<'_>,
    run: &CidRunInput<'_>,
    stroke: KrillaStroke,
) -> bool {
    let Some(prepared) = prepare_cid_slices(fonts, cid_ctx, run, false) else {
        return false;
    };
    surface.set_fill(None);
    surface.set_stroke(Some(stroke));
    for (start_pt, adapted) in prepared.slices {
        surface.draw_glyphs(
            start_pt,
            &adapted,
            prepared.font.clone(),
            prepared.text,
            run.size_pt,
            false,
        );
    }
    true
}

fn prepare_cid_slices<'a>(
    fonts: &FontRegistry,
    cid_ctx: &mut CidEmbedContext<'_>,
    run: &'a CidRunInput<'a>,
    searchable_invisible: bool,
) -> Option<PreparedCidSlices<'a>> {
    let sem = eligible_cid_semantics(cid_ctx, run, searchable_invisible)?;
    let key = FontKey(run.font_key);
    let font = cid_ctx.font_cache.get_or_load(fonts, key)?;

    let mut slices = Vec::new();
    let mut slice_start = 0usize;
    while slice_start < run.glyphs.len() {
        let slice_end = next_constant_y_slice_end(run.glyphs, slice_start);
        let sub_glyphs = &run.glyphs[slice_start..slice_end];
        let sub_ranges = &sem.glyph_byte_ranges[slice_start..slice_end];
        if !sub_ranges.iter().any(|r| !r.is_empty()) {
            return None;
        }
        let adapted = build_adapted_slice(sub_glyphs, sub_ranges, run.size_pt)?;
        let start_pt = KrillaPoint::from_xy(sub_glyphs[0].x, sub_glyphs[0].y);
        slices.push((start_pt, adapted));
        slice_start = slice_end;
    }

    Some(PreparedCidSlices {
        font,
        text: sem.text.as_ref(),
        slices,
    })
}

fn try_draw_cid_inner(
    surface: &mut Surface<'_>,
    fonts: &FontRegistry,
    cid_ctx: &mut CidEmbedContext<'_>,
    run: &CidRunInput<'_>,
    searchable_invisible: bool,
) -> bool {
    let Some(prepared) = prepare_cid_slices(fonts, cid_ctx, run, searchable_invisible) else {
        return false;
    };

    let fill_color = if searchable_invisible {
        Rgba8::rgba(0, 0, 0, 0)
    } else {
        run.color
    };
    surface.set_stroke(None);
    surface.set_fill(Some(make_cid_fill(fill_color)));
    for (start_pt, adapted) in prepared.slices {
        surface.draw_glyphs(
            start_pt,
            &adapted,
            prepared.font.clone(),
            prepared.text,
            run.size_pt,
            false,
        );
    }

    true
}

fn eligible_cid_semantics<'a>(
    cid_ctx: &CidEmbedContext<'_>,
    run: &'a CidRunInput<'_>,
    allow_synthesized: bool,
) -> Option<&'a GlyphRunSemantics> {
    if !cid_ctx.embed_subset_fonts
        || (!allow_synthesized && run.synthesis_flags != 0)
        || cid_ctx.outlined_fonts.contains(&FontKey(run.font_key))
        || !run.size_pt.is_finite()
        || run.size_pt <= 0.0
        || run.color.a == 0
        || run.glyphs.is_empty()
    {
        return None;
    }
    if !run
        .glyphs
        .iter()
        .all(|g| g.x.is_finite() && g.y.is_finite())
    {
        return None;
    }
    let sem = run.semantics?;
    if !has_valid_utf8_ranges(sem, run.glyphs.len()) {
        return None;
    }
    Some(sem)
}

pub(crate) fn has_valid_utf8_ranges(sem: &GlyphRunSemantics, glyph_len: usize) -> bool {
    if sem.text.is_empty() || sem.glyph_byte_ranges.len() != glyph_len {
        return false;
    }
    let len = sem.text.len();
    let mut has_non_empty = false;
    for r in sem.glyph_byte_ranges.iter() {
        if r.start > r.end
            || r.end > len
            || !sem.text.is_char_boundary(r.start)
            || !sem.text.is_char_boundary(r.end)
        {
            return false;
        }
        if !r.is_empty() {
            has_non_empty = true;
        }
    }
    has_non_empty
}

fn next_constant_y_slice_end(glyphs: &[PositionedGlyph], start: usize) -> usize {
    let base_y = glyphs[start].y;
    let mut end = start + 1;
    while end < glyphs.len() && (glyphs[end].y - base_y).abs() <= 1e-4 {
        end += 1;
    }
    end
}

fn build_adapted_slice(
    glyphs: &[PositionedGlyph],
    ranges: &[Range<usize>],
    size_pt: f32,
) -> Option<Vec<PreShapedGlyphAdapter>> {
    let mut out = Vec::with_capacity(glyphs.len());
    for i in 0..glyphs.len() {
        let dx_pt = if i + 1 < glyphs.len() {
            glyphs[i + 1].x - glyphs[i].x
        } else {
            0.0
        };
        let norm_x_advance = dx_pt / size_pt;
        if !norm_x_advance.is_finite() {
            return None;
        }
        out.push(PreShapedGlyphAdapter {
            glyph_id: GlyphId::new(glyphs[i].glyph_id),
            text_range: ranges[i].clone(),
            norm_x_advance,
        });
    }
    Some(out)
}

fn make_cid_fill(color: Rgba8) -> Fill {
    Fill {
        paint: rgb::Color::new(color.r, color.g, color.b).into(),
        opacity: NormalizedF32::new(f32::from(color.a) / 255.0).unwrap_or(NormalizedF32::ONE),
        rule: FillRule::NonZero,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    use krilla::image::Image as KrillaImage;
    use krilla::{Document, SerializeSettings};
    use rocx_fonts::{DiscoveryMode, FontRegistry, FontResolveQuery, FontWeight};
    use rocx_paint_ir::{
        DisplayCommand, GlyphRunSemantics, PageDisplayList, PagePdfSemantics, PositionedGlyph,
        Rgba8,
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
            fn push_transparency_group(
                &mut self,
                _: f32,
                _: Option<SoftMask<'a>>,
                _: BlendMode,
            ) {
            }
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
                PositionedGlyph { glyph_id: base, x: 40.0, y },
                PositionedGlyph { glyph_id: base + 1, x: 50.0, y },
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
        let mut pdf_page = doc.start_page_with(krilla::page::PageSettings::from_wh(400.0, 400.0).unwrap());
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
        assert!(collector.text.contains("AB"), "missing faux-bold text: {:?}", collector.text);
        assert!(collector.text.contains("CD"), "missing faux-italic text: {:?}", collector.text);
        assert!(collector.text.contains("EF"), "missing variable-font text: {:?}", collector.text);
    }
}
