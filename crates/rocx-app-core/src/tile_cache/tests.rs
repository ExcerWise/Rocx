use std::collections::BTreeSet;
use std::sync::Arc;

use rocx_commands::{CommandRequest, DocumentSelection, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, MarkupFilter, MarkupViewMode, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_layout::CaretPosition;
use rocx_paint_ir::painter::PaintOptions;
use rocx_paint_ir::{Rgba8, VisualAidPaintConfig};
use rocx_render::{RgbaTile, TileRequest};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, OoxmlPackage, StoryScope, WarningCollector, build_ooxml_part,
    ensure_part, read_xml_bounded,
};
use serde_json::json;

use super::{
    PagePaintCache, PaintCacheKey, RgbaTileCache, TileKey, hash_paint_options,
    pack_visual_aids_flags,
};
use crate::limits::TABLET_TILE_CACHE_BYTES;

fn sample_key(col: u16) -> TileKey {
    TileKey {
        page_index: 0,
        content_hash: 42,
        scale_key_milli: 1000,
        col,
        row: 0,
        clip_y_band_px: (0, 0),
    }
}

fn synthetic_tile(byte_len: usize, fill: u8) -> Arc<RgbaTile> {
    Arc::new(RgbaTile {
        width_px: 1,
        height_px: u32::try_from(byte_len / 4).unwrap_or(1),
        pixels: vec![fill; byte_len],
    })
}

#[test]
fn rgba_tile_cache_enforces_lru_eviction_trim_and_clear() {
    let default_cache = RgbaTileCache::new();
    assert_eq!(default_cache.max_bytes(), TABLET_TILE_CACHE_BYTES);
    assert!(default_cache.is_empty());
    assert_eq!(default_cache.len(), 0);
    assert_eq!(default_cache.total_bytes(), 0);

    let mut cache = RgbaTileCache::with_max_bytes(256);
    assert_eq!(cache.max_bytes(), 256);

    let k1 = sample_key(0);
    let k2 = sample_key(1);
    let k3 = sample_key(2);

    cache.insert(k1, synthetic_tile(100, 1));
    cache.insert(k2, synthetic_tile(100, 2));
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.total_bytes(), 200);

    // Touch k1 so k2 becomes least-recently-used.
    assert_eq!(cache.get(&k1).unwrap().pixels[0], 1);

    cache.insert(k3, synthetic_tile(100, 3));
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.total_bytes(), 200);
    assert!(cache.get(&k2).is_none());
    assert!(cache.get(&k1).is_some());
    assert!(cache.get(&k3).is_some());

    // Replacing k1 updates byte accounting cleanly.
    cache.insert(k1, synthetic_tile(120, 9));
    assert_eq!(cache.total_bytes(), 220);
    assert_eq!(cache.get(&k1).unwrap().pixels[0], 9);

    // Oversized tile > max_bytes is ignored without corrupting existing entries.
    cache.insert(sample_key(99), synthetic_tile(512, 7));
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.total_bytes(), 220);

    // Trim down to 120 bytes evicts oldest (k3).
    cache.trim_to_bytes(120);
    assert_eq!(cache.len(), 1);
    assert_eq!(cache.total_bytes(), 120);
    assert!(cache.get(&k3).is_none());
    assert!(cache.get(&k1).is_some());

    cache.clear();
    assert!(cache.is_empty());
    assert_eq!(cache.total_bytes(), 0);
}

#[test]
fn rgba_tile_cache_get_or_render_caches_rasterized_tile() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Android tablet tile test" }),
        ))
        .unwrap();
    let rev = session.snapshot().revision;
    let layout = session.ensure_layout().unwrap().clone();
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut paint_cache = PagePaintCache::default();
    paint_cache
        .ensure_painted(
            rev,
            &layout,
            session.package(),
            &fonts,
            &PaintOptions::default(),
        )
        .unwrap();
    let (page_list, hash) = paint_cache.page(0).unwrap();

    let key = TileKey {
        page_index: 0,
        content_hash: hash,
        scale_key_milli: 1000,
        col: 0,
        row: 0,
        clip_y_band_px: (0, 0),
    };
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 128,
        height_px: 128,
    };
    let mut cache = RgbaTileCache::with_max_bytes(1024 * 1024);
    let first = cache.get_or_render(key, &page_list, &req, &fonts).unwrap();
    assert_eq!(first.pixels.len(), 128 * 128 * 4);
    assert_eq!(cache.len(), 1);
    assert_eq!(cache.total_bytes(), 128 * 128 * 4);

    let second = cache.get_or_render(key, &page_list, &req, &fonts).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
}

#[test]
fn paint_cache_repaints_when_markup_filter_or_active_comment_changes_at_same_revision() {
    let blank = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut pkg = blank.package().clone();
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">Base </w:t></w:r>
                  <w:ins w:id="1" w:author="Alice" w:date="2026-11-22T00:00:00Z"><w:r><w:t>Added</w:t></w:r></w:ins>
                  <w:del w:id="2" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:delText>Removed</w:delText></w:r></w:del>
                </w:p>
              </w:body>
            </w:document>"#;
    let mut warnings = WarningCollector::new(16);
    let raw_doc = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::default()).unwrap();
    let part = build_ooxml_part(
        pkg.main_part_id().clone(),
        CONTENT_TYPE_DOCUMENT_MAIN,
        &raw_doc,
        &mut warnings,
    )
    .unwrap();
    ensure_part(&mut pkg, part).unwrap();
    let bytes = pkg.to_bytes().unwrap();
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

    let mut session =
        EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 4,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("comment.create").unwrap(),
            json!({ "text": "Comment note" }),
        ))
        .unwrap();
    let cid = session
        .active_comment_id()
        .expect("created comment id")
        .to_owned();
    session.set_active_comment_id(None);
    session.set_markup_mode(MarkupViewMode::AllMarkup);

    let rev = session.snapshot().revision;
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut paint_cache = PagePaintCache::default();

    let layout_all = session.ensure_layout().unwrap().clone();
    let opts_base = PaintOptions {
        include_proofing_squiggles: false,
        include_selection_highlights: Vec::new(),
        paper_color: Rgba8::WHITE,
        markup_mode: session.markup_mode(),
        show_comment_highlights: session.markup_filter().show_comments,
        active_comment_id: None,
        show_formatting_marks: false,
        dark_canvas: false,
        visual_aids: VisualAidPaintConfig::default(),
        ..PaintOptions::default()
    };
    paint_cache
        .ensure_painted(rev, &layout_all, session.package(), &fonts, &opts_base)
        .unwrap();
    let hashes_base = paint_cache.page_hashes().to_vec();

    let opts_active_comment = PaintOptions {
        active_comment_id: Some(cid),
        ..opts_base.clone()
    };
    paint_cache
        .ensure_painted(
            rev,
            &layout_all,
            session.package(),
            &fonts,
            &opts_active_comment,
        )
        .unwrap();
    let hashes_active_comment = paint_cache.page_hashes().to_vec();
    assert_ne!(
        hashes_active_comment, hashes_base,
        "active_comment_id highlight must trigger repaint at identical revision"
    );

    let mut hidden = BTreeSet::new();
    hidden.insert("Alice".to_owned());
    session.set_markup_filter(MarkupFilter {
        show_insertions_deletions: true,
        show_formatting: true,
        show_comments: true,
        hidden_authors: hidden,
    });
    assert_eq!(session.snapshot().revision, rev);
    let layout_filtered = session.ensure_layout().unwrap().clone();
    paint_cache
        .ensure_painted(
            rev,
            &layout_filtered,
            session.package(),
            &fonts,
            &opts_active_comment,
        )
        .unwrap();
    let hashes_filtered = paint_cache.page_hashes().to_vec();
    assert_ne!(
        hashes_filtered, hashes_active_comment,
        "MarkupFilter reviewer change must trigger repaint at identical revision"
    );

    session.set_markup_mode(MarkupViewMode::NoMarkup);
    assert_eq!(session.snapshot().revision, rev);
    let layout_no_markup = session.ensure_layout().unwrap().clone();
    let opts_no_markup = PaintOptions {
        markup_mode: session.markup_mode(),
        show_comment_highlights: session.markup_filter().show_comments,
        active_comment_id: None,
        ..opts_base
    };
    paint_cache
        .ensure_painted(
            rev,
            &layout_no_markup,
            session.package(),
            &fonts,
            &opts_no_markup,
        )
        .unwrap();
    let hashes_no_markup = paint_cache.page_hashes().to_vec();
    assert_ne!(
        hashes_no_markup, hashes_filtered,
        "MarkupViewMode change must trigger repaint at identical revision"
    );
}

#[test]
fn page_paint_cache_invalidates_on_visual_aid_toggles_and_spacing_changes() {
    let base = PaintOptions::default();
    let base_hash = hash_paint_options(&base);

    let with_grid = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_gridlines: true,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(hash_paint_options(&with_grid), base_hash);

    let with_spacing = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_gridlines: true,
            grid_spacing_pt: 24.0,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(
        hash_paint_options(&with_spacing),
        hash_paint_options(&with_grid)
    );

    let with_baseline = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_baseline_grid: true,
            baseline_step_pt: 16.0,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(hash_paint_options(&with_baseline), base_hash);

    let with_boundaries = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_text_boundaries: true,
            show_table_boundaries: true,
            show_break_labels: true,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(hash_paint_options(&with_boundaries), base_hash);

    let with_spotlight = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_style_spotlight: true,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(hash_paint_options(&with_spotlight), base_hash);
    assert_ne!(
        pack_visual_aids_flags(&with_spotlight.visual_aids),
        pack_visual_aids_flags(&VisualAidPaintConfig::default())
    );

    let with_lang_tags = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_language_tags: true,
            ..VisualAidPaintConfig::default()
        },
        ..base
    };
    assert_ne!(hash_paint_options(&with_lang_tags), base_hash);
    assert_ne!(
        pack_visual_aids_flags(&with_lang_tags.visual_aids),
        pack_visual_aids_flags(&with_spotlight.visual_aids)
    );
}

#[test]
fn hash_paint_options_differentiates_redaction_preview_and_marks() {
    let base = PaintOptions::default();
    let base_hash = hash_paint_options(&base);

    let with_preview = PaintOptions {
        redaction_preview_mode: true,
        ..base.clone()
    };
    assert_ne!(hash_paint_options(&with_preview), base_hash);

    let with_rect = PaintOptions {
        redaction_preview_mode: true,
        redaction_rects: vec![(
            0,
            kurbo::Rect::new(10.0, 10.0, 80.0, 24.0),
            rocx_contracts::RedactionStyle::Black,
        )],
        ..base
    };
    assert_ne!(hash_paint_options(&with_rect), base_hash);
    assert_ne!(
        hash_paint_options(&with_rect),
        hash_paint_options(&with_preview)
    );
}

#[test]
fn paint_cache_invalidates_for_strict_mode_and_media_replacement() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let revision = session.store().revision();
    let layout = session.ensure_layout().unwrap().clone();
    let mut options = PaintOptions::default();
    let mut cache = PagePaintCache::default();
    for strict in [false, true, false] {
        options.strict_predecoded_media = strict;
        assert!(cache.sync_revision(revision, &layout, &options));
        assert!(cache.page(0).is_none());
        cache
            .ensure_pages_painted(&[0], &layout, session.package(), session.fonts(), &options)
            .unwrap();
        assert!(!cache.sync_revision(revision, &layout, &options));
    }
    for media in [Some(Arc::default()), Some(Arc::default()), None] {
        options.predecoded_media = media;
        assert!(cache.sync_revision(revision, &layout, &options));
        assert!(cache.page(0).is_none());
        cache
            .ensure_painted(
                revision,
                &layout,
                session.package(),
                session.fonts(),
                &options,
            )
            .unwrap();
        assert!(!cache.sync_revision(revision, &layout, &options));
    }
    options.predecoded_media = Some(Arc::default());
    assert!(cache.sync_revision(revision, &layout, &options));
    let media = options.predecoded_media.as_mut().unwrap();
    assert_eq!(Arc::strong_count(media), 1);
    Arc::make_mut(media).clear();
    assert!(cache.sync_revision(revision, &layout, &options));
    cache.clear();
    assert_eq!(
        Arc::weak_count(options.predecoded_media.as_ref().unwrap()),
        0
    );
}

#[test]
fn lazy_page_paint_cache_paints_only_requested_pages() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Page 1" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Page 2" }),
        ))
        .unwrap();
    let rev = session.store().revision();
    let layout = session.ensure_layout().expect("layout").clone();
    assert!(layout.pages.len() >= 2, "expected multi-page document");

    let mut cache = PagePaintCache::default();
    let opts = PaintOptions::default();
    assert!(cache.sync_revision(rev, &layout, &opts));
    assert!(!cache.sync_revision(rev, &layout, &opts));
    assert_eq!(cache.page_count(), layout.pages.len());
    assert!(cache.page(0).is_none());
    assert!(cache.page(1).is_none());

    cache
        .ensure_pages_painted(&[0], &layout, session.package(), session.fonts(), &opts)
        .expect("paint page 0");
    assert!(cache.page(0).is_some());
    assert!(cache.page(1).is_none());
    assert_ne!(cache.page_hashes()[0], 0);
    assert_eq!(cache.page_hashes()[1], 0);

    let k1 = PaintCacheKey::from_inputs(rev, &layout, &opts);
    let k2 = PaintCacheKey::from_inputs(
        rev,
        &layout,
        &PaintOptions {
            dark_canvas: true,
            ..opts
        },
    );
    assert_ne!(k1, k2);
}
