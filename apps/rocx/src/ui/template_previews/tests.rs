use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::RenderImage;
use rocx_commands::PathSandbox;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_store::{OoxmlNode, embedded_default_normal_dotx};

use super::{
    MAX_CACHED_THUMBNAIL_FILES, MAX_TEMPLATE_PREVIEW_BYTES, MAX_TEMPLATE_PREVIEWS,
    TEMPLATE_THUMBNAIL_HEIGHT_PX, TEMPLATE_THUMBNAIL_WIDTH_PX, TemplatePreviewCache,
    TemplatePreviewEntry, TemplatePreviewKey, TemplateThumbnailRgba, probe_template_preview_key,
    read_cached_thumbnail_png, read_template_preview_bytes_sandboxed,
    render_document_first_page_rgba, render_template_first_page_rgba,
    template_thumbnail_into_render_image, write_cached_thumbnail_png,
};

fn make_test_render_image(seed: u8) -> Arc<RenderImage> {
    let pixels = vec![seed; 4 * 4 * 4];
    let buffer = image::RgbaImage::from_raw(4, 4, pixels).expect("valid rgba");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

#[test]
fn template_preview_rasterizes_normal_dotx_and_rejects_corrupt_bytes_safely() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let bytes = embedded_default_normal_dotx()
        .to_bytes()
        .expect("normal dotx bytes");

    let rgba = render_template_first_page_rgba(
        &bytes,
        &fonts,
        TEMPLATE_THUMBNAIL_WIDTH_PX,
        TEMPLATE_THUMBNAIL_HEIGHT_PX,
    )
    .expect("normal dotx rasterizes");

    assert_eq!(rgba.width_px, TEMPLATE_THUMBNAIL_WIDTH_PX);
    assert_eq!(rgba.height_px, TEMPLATE_THUMBNAIL_HEIGHT_PX);
    assert_eq!(
        rgba.pixels.len(),
        (TEMPLATE_THUMBNAIL_WIDTH_PX as usize) * (TEMPLATE_THUMBNAIL_HEIGHT_PX as usize) * 4
    );
    let distinct_pixels: BTreeSet<[u8; 4]> =
        rgba.pixels.as_chunks::<4>().0.iter().copied().collect();
    assert!(
        distinct_pixels.len() > 1,
        "thumbnail should contain non-uniform sheet pixels"
    );
    assert!(template_thumbnail_into_render_image(rgba).is_ok());

    assert!(
        render_template_first_page_rgba(b"", &fonts, 132, 170).is_err(),
        "empty bytes must return Err"
    );
    assert!(
        render_template_first_page_rgba(b"not-a-dotx-zip", &fonts, 132, 170).is_err(),
        "corrupt bytes must return Err"
    );
    let mut ole2_encrypted = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    ole2_encrypted.resize(64, 0);
    assert!(
        render_template_first_page_rgba(&ole2_encrypted, &fonts, 132, 170).is_err(),
        "encrypted OLE2 container must return Err"
    );
    assert!(
        render_template_first_page_rgba(&bytes, &fonts, 0, 170).is_err(),
        "zero width must return Err"
    );

    let mut cache = TemplatePreviewCache::default();
    for i in 0..=MAX_TEMPLATE_PREVIEWS {
        let key = TemplatePreviewKey::new(PathBuf::from(format!("tpl-{i}.dotx")), i as u64, 100);
        cache.insert(
            key,
            TemplatePreviewEntry::Ready(make_test_render_image(i as u8)),
        );
    }
    assert_eq!(cache.len(), MAX_TEMPLATE_PREVIEWS);
    let evicted_key = TemplatePreviewKey::new(PathBuf::from("tpl-0.dotx"), 0, 100);
    assert!(!cache.contains(&evicted_key));
    assert_eq!(cache.take_pending_gpu_drops().len(), 1);

    let touch_key = TemplatePreviewKey::new(PathBuf::from("tpl-1.dotx"), 1, 100);
    assert!(cache.get_and_touch(&touch_key).is_some());
    let extra_key = TemplatePreviewKey::new(PathBuf::from("tpl-extra.dotx"), 99, 100);
    cache.insert(
        extra_key,
        TemplatePreviewEntry::Ready(make_test_render_image(99)),
    );
    assert!(
        cache.contains(&touch_key),
        "touched key must survive LRU eviction"
    );
    let second_evicted = TemplatePreviewKey::new(PathBuf::from("tpl-2.dotx"), 2, 100);
    assert!(!cache.contains(&second_evicted));
    assert_eq!(cache.take_pending_gpu_drops().len(), 1);

    cache.clear();
    assert!(cache.is_empty());
    assert_eq!(cache.take_pending_gpu_drops().len(), MAX_TEMPLATE_PREVIEWS);
}

#[test]
fn template_preview_sandbox_rejects_outside_root_and_oversized_bytes() {
    let base = std::env::temp_dir().join(format!("rocx-tpl-preview-test-{}", std::process::id()));
    let allowed_dir = base.join("allowed");
    let outside_dir = base.join("outside");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&allowed_dir).expect("allowed dir");
    std::fs::create_dir_all(&outside_dir).expect("outside dir");

    let bytes = embedded_default_normal_dotx()
        .to_bytes()
        .expect("normal dotx bytes");
    let allowed_file = allowed_dir.join("Allowed.dotx");
    let outside_file = outside_dir.join("Outside.dotx");
    std::fs::write(&allowed_file, &bytes).expect("write allowed");
    std::fs::write(&outside_file, &bytes).expect("write outside");

    let sandbox = PathSandbox::confined(vec![allowed_dir.clone()], vec![]);
    assert!(probe_template_preview_key(&outside_file, &sandbox).is_err());
    assert!(read_template_preview_bytes_sandboxed(&outside_file, &sandbox).is_err());
    let probed = probe_template_preview_key(&allowed_file, &sandbox).expect("probe allowed");
    let (key, read_bytes) =
        read_template_preview_bytes_sandboxed(&allowed_file, &sandbox).expect("allowed read");
    assert_eq!(probed, key);
    assert_eq!(read_bytes, bytes);
    assert_eq!(key.byte_len, bytes.len() as u64);

    // Multi-page document template renders 1st page cleanly.
    let mut multi_pkg = embedded_default_normal_dotx();
    let mut session = rocx_commands::EditorSession::from_package(
        multi_pkg,
        None,
        rocx_commands::SessionConfig::default(),
    )
    .expect("session");
    for _ in 0..70 {
        let _ = session.execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertParagraph").expect("cmd"),
            serde_json::json!({}),
        ));
        let _ = session.execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").expect("cmd"),
            serde_json::json!({ "text": "Template line preview" }),
        ));
    }
    multi_pkg = session.package().clone();
    assert!(
        multi_pkg
            .main_part()
            .root
            .children
            .iter()
            .any(|n| matches!(n, OoxmlNode::Element(_)))
    );
    let multi_bytes = multi_pkg.to_bytes().expect("multi bytes");
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let multi_rgba =
        render_template_first_page_rgba(&multi_bytes, &fonts, 132, 170).expect("multi page");
    assert_eq!(multi_rgba.width_px, 132);
    assert_eq!(multi_rgba.height_px, 170);

    let oversized = vec![b'x'; MAX_TEMPLATE_PREVIEW_BYTES + 1];
    assert!(render_template_first_page_rgba(&oversized, &fonts, 132, 170).is_err());

    // Directory, missing file, UNC path, and sparse >32 MiB file must all fail safely.
    assert!(probe_template_preview_key(&allowed_dir, &sandbox).is_err());
    assert!(
        read_template_preview_bytes_sandboxed(&allowed_dir.join("missing.dotx"), &sandbox).is_err()
    );
    let unc_path = PathBuf::from(r"\\evil-server\share\tpl.dotx");
    assert!(
        read_template_preview_bytes_sandboxed(&unc_path, &PathSandbox::unrestricted()).is_err()
    );
    let huge_file = allowed_dir.join("Huge.dotx");
    {
        let f = std::fs::File::create(&huge_file).expect("create huge");
        f.set_len((MAX_TEMPLATE_PREVIEW_BYTES as u64) + 1)
            .expect("set_len sparse");
    }
    assert!(probe_template_preview_key(&huge_file, &sandbox).is_err());
    assert!(read_template_preview_bytes_sandboxed(&huge_file, &sandbox).is_err());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn template_preview_cache_handles_zero_capacity_overwrites_failed_entries_and_landscape() {
    let mut zero_cache = TemplatePreviewCache::with_capacity(0);
    let k0 = TemplatePreviewKey::new(PathBuf::from("zero.dotx"), 1, 10);
    zero_cache.insert(
        k0.clone(),
        TemplatePreviewEntry::Ready(make_test_render_image(7)),
    );
    assert!(zero_cache.is_empty());
    assert_eq!(zero_cache.take_pending_gpu_drops().len(), 1);

    let mut cache = TemplatePreviewCache::default();
    let k_fail = TemplatePreviewKey::new(PathBuf::from("broken.dotx"), 1, 20);
    assert!(cache.mark_in_flight(k_fail.clone()));
    assert!(cache.is_in_flight(&k_fail));
    cache.clear_in_flight(&k_fail);
    assert!(!cache.is_in_flight(&k_fail));
    cache.insert(k_fail.clone(), TemplatePreviewEntry::Failed);
    assert!(matches!(
        cache.peek(&k_fail),
        Some(TemplatePreviewEntry::Failed)
    ));
    cache.insert(
        k_fail.clone(),
        TemplatePreviewEntry::Ready(make_test_render_image(1)),
    );
    assert!(cache.take_pending_gpu_drops().is_empty());
    cache.insert(
        k_fail.clone(),
        TemplatePreviewEntry::Ready(make_test_render_image(2)),
    );
    assert_eq!(cache.take_pending_gpu_drops().len(), 1);

    // Landscape page exercises mat background + aspect framing.
    let mut pkg = embedded_default_normal_dotx();
    let mut session = rocx_commands::EditorSession::from_package(
        pkg,
        None,
        rocx_commands::SessionConfig::default(),
    )
    .expect("session");
    rocx_commands::execute_slot(
        &mut session,
        "layout.orientation",
        Some(serde_json::json!("landscape")),
    )
    .expect("landscape");
    pkg = session.package().clone();
    let bytes = pkg.to_bytes().expect("landscape bytes");
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let rgba = render_template_first_page_rgba(&bytes, &fonts, 132, 170).expect("landscape rgba");
    assert_eq!(rgba.width_px, 132);
    assert_eq!(rgba.height_px, 170);
    let distinct: BTreeSet<[u8; 4]> = rgba.pixels.as_chunks::<4>().0.iter().copied().collect();
    assert!(
        distinct.len() >= 3,
        "landscape thumbnail must have paper, mat, and border"
    );
}

#[test]
fn recent_thumbnail_disk_cache_invalidates_on_mtime_or_len_change() {
    let base = std::env::temp_dir().join(format!(
        "rocx-recent-thumb-cache-inv-{}",
        std::process::id()
    ));
    let cache_dir = base.join("cache").join("thumbnails");
    let _ = std::fs::remove_dir_all(&base);

    let pixel_count =
        (TEMPLATE_THUMBNAIL_WIDTH_PX as usize) * (TEMPLATE_THUMBNAIL_HEIGHT_PX as usize);
    let mut pixels = Vec::with_capacity(pixel_count * 4);
    for i in 0..pixel_count {
        pixels.extend_from_slice(&[(i % 251) as u8, 90, 210, 255]);
    }
    let thumb = TemplateThumbnailRgba {
        width_px: TEMPLATE_THUMBNAIL_WIDTH_PX,
        height_px: TEMPLATE_THUMBNAIL_HEIGHT_PX,
        pixels,
    };

    let doc_path = base.join("QuarterlyReport.docx");
    let key_v1 = TemplatePreviewKey::new(doc_path.clone(), 1_700_000_100, 4096);
    write_cached_thumbnail_png(&cache_dir, &key_v1, &thumb).expect("write cached png");

    let hit = read_cached_thumbnail_png(&cache_dir, &key_v1).expect("cache hit");
    assert_eq!(hit, thumb);

    let key_mtime_changed = TemplatePreviewKey::new(doc_path.clone(), 1_700_000_101, 4096);
    assert!(
        read_cached_thumbnail_png(&cache_dir, &key_mtime_changed).is_none(),
        "mtime change must invalidate cached thumbnail"
    );

    let key_len_changed = TemplatePreviewKey::new(doc_path.clone(), 1_700_000_100, 4097);
    assert!(
        read_cached_thumbnail_png(&cache_dir, &key_len_changed).is_none(),
        "byte length change must invalidate cached thumbnail"
    );

    // Bounded eviction keeps at most MAX_CACHED_THUMBNAIL_FILES PNGs on disk.
    for i in 0..=(MAX_CACHED_THUMBNAIL_FILES + 4) {
        let k =
            TemplatePreviewKey::new(base.join(format!("doc-{i}.docx")), 1_700_000_200, i as u64);
        write_cached_thumbnail_png(&cache_dir, &k, &thumb).expect("write eviction entry");
    }
    let png_count = std::fs::read_dir(&cache_dir)
        .expect("read cache dir")
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("png"))
        .count();
    assert!(
        png_count <= MAX_CACHED_THUMBNAIL_FILES,
        "cache count {png_count} exceeded {MAX_CACHED_THUMBNAIL_FILES}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn cached_thumbnail_png_roundtrip_preserves_bgra_pixels() {
    let base = std::env::temp_dir().join(format!("rocx-recent-thumb-bgra-{}", std::process::id()));
    let cache_dir = base.join("thumbnails");
    let _ = std::fs::remove_dir_all(&base);

    let pixel_count =
        (TEMPLATE_THUMBNAIL_WIDTH_PX as usize) * (TEMPLATE_THUMBNAIL_HEIGHT_PX as usize);
    let mut pixels = Vec::with_capacity(pixel_count * 4);
    let mut expected_bgra = Vec::with_capacity(pixel_count * 4);
    for i in 0..pixel_count {
        let r = 0xD4_u8.wrapping_sub((i % 37) as u8);
        let g = 0x52_u8;
        let b = 0x1B_u8.wrapping_add((i % 29) as u8);
        let a = if i % 5 == 0 { 0x80 } else { 0xFF };
        pixels.extend_from_slice(&[r, g, b, a]);
        expected_bgra.extend_from_slice(&[b, g, r, a]);
    }
    let thumb = TemplateThumbnailRgba {
        width_px: TEMPLATE_THUMBNAIL_WIDTH_PX,
        height_px: TEMPLATE_THUMBNAIL_HEIGHT_PX,
        pixels,
    };

    let key = TemplatePreviewKey::new(base.join("ColorCheck.docx"), 1_700_000_500, 2048);
    write_cached_thumbnail_png(&cache_dir, &key, &thumb).expect("write png");
    let decoded = read_cached_thumbnail_png(&cache_dir, &key).expect("read png");
    assert_eq!(
        decoded, thumb,
        "RGBA round-trip must preserve exact channels"
    );

    let render_img = template_thumbnail_into_render_image(decoded).expect("into render image");
    let bgra_bytes = render_img.as_bytes(0).expect("render image frame 0 bytes");
    assert_eq!(
        bgra_bytes,
        expected_bgra.as_slice(),
        "GPUI RenderImage bytes must preserve BGRA order without R/B swap"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn render_document_first_page_rgba_handles_docx_markdown_and_corrupt_bytes() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);

    let mut pkg = embedded_default_normal_dotx();
    let mut session = rocx_commands::EditorSession::from_package(
        pkg,
        None,
        rocx_commands::SessionConfig::default(),
    )
    .expect("session");
    let _ = session.execute_command(rocx_commands::CommandRequest::new(
        rocx_contracts::CommandId::new("edit.insertText").expect("cmd"),
        serde_json::json!({ "text": "Recent DOCX first page" }),
    ));
    pkg = session.package().clone();
    let docx_bytes = pkg.to_bytes().expect("docx bytes");
    let docx_thumb = render_document_first_page_rgba(
        std::path::Path::new("RecentDoc.docx"),
        &docx_bytes,
        &fonts,
        TEMPLATE_THUMBNAIL_WIDTH_PX,
        TEMPLATE_THUMBNAIL_HEIGHT_PX,
    )
    .expect("docx renders");
    assert_eq!(docx_thumb.width_px, TEMPLATE_THUMBNAIL_WIDTH_PX);
    assert_eq!(docx_thumb.height_px, TEMPLATE_THUMBNAIL_HEIGHT_PX);

    let md_bytes = b"# Quarterly Summary\n\nFirst page body text.\n";
    let md_thumb = render_document_first_page_rgba(
        std::path::Path::new("Notes.md"),
        md_bytes,
        &fonts,
        TEMPLATE_THUMBNAIL_WIDTH_PX,
        TEMPLATE_THUMBNAIL_HEIGHT_PX,
    )
    .expect("markdown renders");
    assert_eq!(md_thumb.width_px, TEMPLATE_THUMBNAIL_WIDTH_PX);
    assert_eq!(md_thumb.height_px, TEMPLATE_THUMBNAIL_HEIGHT_PX);
    let distinct_md: BTreeSet<[u8; 4]> =
        md_thumb.pixels.as_chunks::<4>().0.iter().copied().collect();
    assert!(
        distinct_md.len() > 1,
        "markdown preview must not be blank uniform"
    );

    assert!(
        render_document_first_page_rgba(
            std::path::Path::new("Corrupt.docx"),
            b"not-a-valid-zip",
            &fonts,
            TEMPLATE_THUMBNAIL_WIDTH_PX,
            TEMPLATE_THUMBNAIL_HEIGHT_PX,
        )
        .is_err(),
        "corrupt docx must return Err"
    );
    assert!(
        render_document_first_page_rgba(
            std::path::Path::new("Empty.md"),
            b"",
            &fonts,
            TEMPLATE_THUMBNAIL_WIDTH_PX,
            TEMPLATE_THUMBNAIL_HEIGHT_PX,
        )
        .is_err(),
        "empty document must return Err"
    );
    assert!(
        render_document_first_page_rgba(
            std::path::Path::new("Unknown.bin"),
            b"\x00\x01\x02\x03\xff\xfe",
            &fonts,
            TEMPLATE_THUMBNAIL_WIDTH_PX,
            TEMPLATE_THUMBNAIL_HEIGHT_PX,
        )
        .is_err(),
        "unsupported binary must return Err"
    );
}

#[test]
fn recent_thumbnail_load_writes_disk_cache_under_fresh_key_when_bg_key_is_stale() {
    let base = std::env::temp_dir().join(format!(
        "rocx-recent-thumb-fresh-key-{}",
        std::process::id()
    ));
    let docs_dir = base.join("docs");
    let cache_dir = base.join("cache").join("thumbnails");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&docs_dir).expect("docs dir");

    let doc_path = docs_dir.join("ChangedDuringLoad.md");
    std::fs::write(
        &doc_path,
        "# Heading\n\nUpdated body before background read.\n",
    )
    .expect("write doc");

    let sandbox = PathSandbox::confined(vec![docs_dir], Vec::new());
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let expected_fresh_key =
        probe_template_preview_key(&doc_path, &sandbox).expect("probe fresh key");
    let stale_bg_key = TemplatePreviewKey::new(
        doc_path.clone(),
        expected_fresh_key.mtime_secs.saturating_sub(60),
        expected_fresh_key.byte_len.saturating_add(17),
    );
    assert_ne!(stale_bg_key, expected_fresh_key);

    let (returned_key, rendered) = super::load_or_render_recent_thumbnail(
        &doc_path,
        &stale_bg_key,
        &cache_dir,
        &sandbox,
        &fonts,
    )
    .expect("render and cache recent thumbnail");

    assert_eq!(returned_key, expected_fresh_key);
    assert_eq!(rendered.width_px, TEMPLATE_THUMBNAIL_WIDTH_PX);
    assert_eq!(rendered.height_px, TEMPLATE_THUMBNAIL_HEIGHT_PX);
    assert!(
        read_cached_thumbnail_png(&cache_dir, &stale_bg_key).is_none(),
        "stale bg_key must not receive the newly rendered thumbnail on disk"
    );
    let cached_under_fresh = read_cached_thumbnail_png(&cache_dir, &expected_fresh_key)
        .expect("thumbnail must be cached on disk under fresh_key");
    assert_eq!(cached_under_fresh, rendered);

    // Subsequent stale-key load still finds fresh_key's disk cache after reading metadata.
    let (reused_key, reused_thumb) = super::load_or_render_recent_thumbnail(
        &doc_path,
        &stale_bg_key,
        &cache_dir,
        &sandbox,
        &fonts,
    )
    .expect("reuse fresh_key disk cache");
    assert_eq!(reused_key, expected_fresh_key);
    assert_eq!(reused_thumb, rendered);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn template_preview_rasterizes_all_10_gallery_archetypes_across_scripts() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    for lang in ["en", "de", "ar", "ja", "hi", "ko"] {
        for id in rocx_store::GalleryTemplateId::ALL {
            let bytes = rocx_store::build_gallery_template_dotx_bytes(id, lang)
                .expect("gallery template bytes");
            let rgba = render_template_first_page_rgba(
                &bytes,
                &fonts,
                TEMPLATE_THUMBNAIL_WIDTH_PX,
                TEMPLATE_THUMBNAIL_HEIGHT_PX,
            )
            .unwrap_or_else(|err| panic!("failed to rasterize `{lang}/{}`: {err}", id.slug()));
            assert_eq!(rgba.width_px, TEMPLATE_THUMBNAIL_WIDTH_PX);
            assert_eq!(rgba.height_px, TEMPLATE_THUMBNAIL_HEIGHT_PX);
            let distinct_pixels: BTreeSet<[u8; 4]> =
                rgba.pixels.as_chunks::<4>().0.iter().copied().collect();
            assert!(
                distinct_pixels.len() > 2,
                "expected non-trivial rendered pixels for `{lang}/{}`",
                id.slug()
            );
        }
    }
}

#[test]
fn template_thumbnail_load_writes_and_reuses_disk_cache() {
    let base =
        std::env::temp_dir().join(format!("rocx-tpl-thumb-disk-cache-{}", std::process::id()));
    let tpl_dir = base.join("templates");
    let cache_dir = base.join("cache").join("thumbnails");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&tpl_dir).expect("tpl dir");

    let tpl_path = tpl_dir.join("Executive-Report.dotx");
    let bytes = rocx_store::build_gallery_template_dotx_bytes(
        rocx_store::GalleryTemplateId::ExecutiveReport,
        "en",
    )
    .expect("report bytes");
    std::fs::write(&tpl_path, &bytes).expect("write dotx");

    let sandbox = PathSandbox::confined(vec![tpl_dir], Vec::new());
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let key = probe_template_preview_key(&tpl_path, &sandbox).expect("probe key");

    let (k1, first) =
        super::load_or_render_template_thumbnail(&tpl_path, &key, &cache_dir, &sandbox, &fonts)
            .expect("render and cache template thumb");
    assert_eq!(k1, key);
    assert!(read_cached_thumbnail_png(&cache_dir, &key).is_some());

    let (k2, second) =
        super::load_or_render_template_thumbnail(&tpl_path, &key, &cache_dir, &sandbox, &fonts)
            .expect("load cached template thumb");
    assert_eq!(k2, key);
    assert_eq!(first, second);

    let _ = std::fs::remove_dir_all(&base);
}
