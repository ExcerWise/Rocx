use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::{AssetSource as _, DevicePixels, Size, SvgRenderer, SvgSize};

use super::{
    BASIC_LOGO_ASSET_PATH, DARKMODE_BASIC_LOGO_ASSET_PATH, ICON_ASSET_PATH, ICON_SVG, RocxAssets,
    bgra_to_straight_rgba, build_rocx_icns_bytes, build_rocx_ico_bytes, fit_aspect_size,
};

fn asset_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn be_u32(bytes: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

fn le_u16(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([bytes[off], bytes[off + 1]])
}

fn le_u32(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

fn assert_warm_orange_dominance(rgba: &[u8], label: &str) {
    let mut warm_orange_pixels = 0usize;
    let mut inverted_blue_pixels = 0usize;
    let (chunks, _) = rgba.as_chunks::<4>();
    for px in chunks {
        if px[3] >= 200 {
            if px[0] > px[2].saturating_add(40) {
                warm_orange_pixels += 1;
            } else if px[2] > px[0].saturating_add(40) {
                inverted_blue_pixels += 1;
            }
        }
    }
    assert!(
        warm_orange_pixels > 0,
        "{label}: expected opaque warm-orange pixels (R > B)"
    );
    assert!(
        warm_orange_pixels > inverted_blue_pixels * 4,
        "{label}: unexpected blue dominance (orange={warm_orange_pixels}, blue={inverted_blue_pixels})"
    );
}

fn verify_rocx_assets_and_svg_renderer() {
    let assets = RocxAssets;
    let light = assets
        .load(BASIC_LOGO_ASSET_PATH)
        .expect("load light logo")
        .expect("light logo present");
    let dark = assets
        .load(DARKMODE_BASIC_LOGO_ASSET_PATH)
        .expect("load dark logo")
        .expect("dark logo present");
    let icon = assets
        .load(ICON_ASSET_PATH)
        .expect("load icon")
        .expect("icon present");
    let light_str = std::str::from_utf8(&light).expect("utf8");
    assert!(light_str.contains(">R</tspan>") && light_str.contains(">ocx</tspan>"));
    assert!(light_str.contains("DOCUMENT EDITOR"));
    let dark_str = std::str::from_utf8(&dark).expect("utf8");
    assert!(
        dark_str.contains(">R</tspan>")
            && dark_str.contains(">ocx</tspan>")
            && dark_str.contains("#eeeeee")
            && dark_str.contains("DOCUMENT EDITOR")
    );
    assert!(std::str::from_utf8(&icon).expect("utf8").contains("<svg"));
    assert_eq!(fit_aspect_size(800, 320, 560, 224), Some((560, 224)));
    assert_eq!(fit_aspect_size(800, 320, 500, 250), Some((500, 200)));
    assert_eq!(fit_aspect_size(800, 320, 0, 224), None);

    let listed = assets.list("rocx/").expect("list rocx/");
    assert!(listed.iter().any(|p| p.as_ref() == BASIC_LOGO_ASSET_PATH));
    assert!(
        listed
            .iter()
            .any(|p| p.as_ref() == DARKMODE_BASIC_LOGO_ASSET_PATH)
    );
    assert!(listed.iter().any(|p| p.as_ref() == ICON_ASSET_PATH));

    for lucide_icon in [IconName::Search, IconName::Save] {
        let lucide_svg = assets
            .load(lucide_icon.path().as_ref())
            .expect("load lucide icon")
            .expect("lucide icon present");
        assert!(
            std::str::from_utf8(&lucide_svg)
                .expect("utf8")
                .contains("<svg")
        );
    }
    assert!(!assets.list("icons/").expect("list icons/").is_empty());

    let renderer = SvgRenderer::new(Arc::new(RocxAssets));
    let parsed_light = renderer.parse_svg(&light).expect("parse basic-logo.svg");
    let parsed_dark = renderer
        .parse_svg(&dark)
        .expect("parse darkmode-basic-logo.svg");
    let _ = renderer
        .render_parsed(
            &parsed_light,
            SvgSize::ExactSize(Size::new(DevicePixels(320), DevicePixels(128))),
        )
        .expect("render light logo");
    let _ = renderer
        .render_parsed(
            &parsed_dark,
            SvgSize::ExactSize(Size::new(DevicePixels(320), DevicePixels(128))),
        )
        .expect("render dark logo");

    let parsed_icon = renderer.parse_svg(&icon).expect("parse icon.svg");
    let rendered = renderer
        .render_parsed(
            &parsed_icon,
            SvgSize::ExactSize(Size::new(DevicePixels(64), DevicePixels(64))),
        )
        .expect("render 64x64 icon");
    assert_eq!(
        rendered.size(0),
        Size::new(DevicePixels(64), DevicePixels(64))
    );
    let rendered_rgba = bgra_to_straight_rgba(rendered.as_bytes(0).expect("rendered bytes"))
        .expect("convert BGRA to RGBA");
    assert_warm_orange_dominance(&rendered_rgba, "SvgRenderer 64px");
}

fn verify_ico_asset() {
    let ico_bytes = std::fs::read(asset_path("assets/rocx.ico")).expect("read rocx.ico");
    assert_eq!(
        ico_bytes,
        build_rocx_ico_bytes().expect("deterministic rocx.ico generation")
    );
    assert!(ico_bytes.len() >= 6);
    assert_eq!(le_u16(&ico_bytes, 0), 0);
    assert_eq!(le_u16(&ico_bytes, 2), 1);
    assert_eq!(le_u16(&ico_bytes, 4), 6);

    let expected_ico_sizes = [16u32, 32, 48, 64, 128, 256];
    for (idx, expected_size) in expected_ico_sizes.iter().enumerate() {
        let entry_off = 6 + idx * 16;
        let raw_w = ico_bytes[entry_off];
        let raw_h = ico_bytes[entry_off + 1];
        let w = if raw_w == 0 { 256 } else { u32::from(raw_w) };
        let h = if raw_h == 0 { 256 } else { u32::from(raw_h) };
        assert_eq!((w, h), (*expected_size, *expected_size));
        let len = usize::try_from(le_u32(&ico_bytes, entry_off + 8)).expect("len");
        let off = usize::try_from(le_u32(&ico_bytes, entry_off + 12)).expect("off");
        let payload = &ico_bytes[off..off + len];
        assert!(payload.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
        let decoded = image::load_from_memory_with_format(payload, image::ImageFormat::Png)
            .expect("decode ico png");
        assert_eq!(
            (decoded.width(), decoded.height()),
            (*expected_size, *expected_size)
        );
        assert_warm_orange_dominance(
            decoded.to_rgba8().as_raw(),
            &format!("ico {expected_size}px"),
        );
    }
}

fn verify_icns_asset() {
    let icns_bytes = std::fs::read(asset_path("assets/macos/Rocx.icns")).expect("read Rocx.icns");
    assert_eq!(
        icns_bytes,
        build_rocx_icns_bytes().expect("deterministic Rocx.icns generation")
    );
    assert!(icns_bytes.len() >= 8);
    assert_eq!(&icns_bytes[0..4], b"icns");
    assert_eq!(
        usize::try_from(be_u32(&icns_bytes, 4)).expect("u32"),
        icns_bytes.len()
    );
    let mut chunks: BTreeMap<[u8; 4], Vec<u8>> = BTreeMap::new();
    let mut cursor = 8usize;
    while cursor < icns_bytes.len() {
        let tag = [
            icns_bytes[cursor],
            icns_bytes[cursor + 1],
            icns_bytes[cursor + 2],
            icns_bytes[cursor + 3],
        ];
        let chunk_len = usize::try_from(be_u32(&icns_bytes, cursor + 4)).expect("chunk len");
        assert!(chunk_len >= 8 && cursor + chunk_len <= icns_bytes.len());
        chunks.insert(tag, icns_bytes[cursor + 8..cursor + chunk_len].to_vec());
        cursor += chunk_len;
    }
    for (tag, expected_px) in [
        (*b"ic07", 128u32),
        (*b"ic08", 256),
        (*b"ic09", 512),
        (*b"ic11", 64),
        (*b"ic12", 128),
        (*b"ic13", 256),
    ] {
        let payload = chunks.get(&tag).expect("expected icns chunk present");
        assert!(payload.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
        let decoded = image::load_from_memory_with_format(payload, image::ImageFormat::Png)
            .expect("decode icns png");
        assert_eq!(
            (decoded.width(), decoded.height()),
            (expected_px, expected_px)
        );
        assert_warm_orange_dominance(
            decoded.to_rgba8().as_raw(),
            &format!("icns {}", std::str::from_utf8(&tag).unwrap_or("?")),
        );
    }
}

fn verify_info_plist() {
    let plist = std::fs::read_to_string(asset_path("assets/macos/Info.plist"))
        .expect("read Info.plist")
        .replace("\r\n", "\n");
    let expected = rocx_install::templates::render_macos_info_plist(
        &rocx_install::InstallIdentity::community(env!("CARGO_PKG_VERSION")),
    );
    assert_eq!(
        plist, expected,
        "Info.plist must match rocx_install catalog"
    );
}

#[test]
fn embedded_assets_parse_ico_and_icns_bytes_match_docs_icon_svg() {
    verify_rocx_assets_and_svg_renderer();
    verify_ico_asset();
    verify_icns_asset();
    verify_info_plist();
}

#[test]
fn lucide_15px_icons_rewrite_stroke_width_and_parse_cleanly() {
    let assets = RocxAssets;
    let renderer = SvgRenderer::new(Arc::new(RocxAssets));
    for icon in [
        IconName::MoveHorizontal,
        IconName::Maximize2,
        IconName::ScanSearch,
        IconName::ChevronDown,
        IconName::ZoomIn,
        IconName::ZoomOut,
        IconName::SwatchBook,
        IconName::Palette,
        IconName::Type,
        IconName::ClipboardList,
        IconName::ClipboardType,
        IconName::ClipboardPaste,
        IconName::ALargeSmall,
        IconName::SquarePilcrow,
        IconName::ListIndentIncrease,
        IconName::Droplet,
        IconName::Lock,
        IconName::LockOpen,
        IconName::FileText,
        IconName::Globe,
        IconName::ScrollText,
        IconName::ListTree,
        IconName::BookOpen,
        IconName::Maximize,
        IconName::ScanEye,
        IconName::File,
        IconName::Columns2,
        IconName::BookOpenText,
        IconName::FoldVertical,
        IconName::SquareSplitVertical,
        IconName::SquareSplitHorizontal,
        IconName::RotateCcw,
        IconName::PanelLeft,
        IconName::PanelRight,
        IconName::PictureInPicture2,
        IconName::Dock,
        IconName::X,
        IconName::Table,
        IconName::Image,
        IconName::Bookmark,
        IconName::Link,
        IconName::List,
        IconName::ListOrdered,
        IconName::MessagesSquare,
        IconName::SlidersHorizontal,
        IconName::ChevronRight,
        IconName::Minus,
        IconName::Plus,
        IconName::Settings,
        IconName::TextWrap,
        IconName::Superscript,
        IconName::Subscript,
        IconName::EllipsisVertical,
        IconName::Pencil,
        IconName::FilePenLine,
        IconName::Eye,
    ] {
        let path = super::lucide_icon_15px_path(icon);
        assert!(path.as_ref().starts_with(super::LUCIDE_15PX_PREFIX));
        let bytes = assets
            .load(path.as_ref())
            .expect("load 1.5px lucide svg")
            .expect("1.5px lucide svg exists");
        let svg = std::str::from_utf8(&bytes).expect("utf8 svg");
        assert!(
            svg.contains("stroke-width=\"1.5\""),
            "missing 1.5px stroke in {path}"
        );
        assert!(
            !svg.contains("stroke-width=\"2\""),
            "leftover 2px stroke in {path}"
        );
        let parsed = renderer.parse_svg(&bytes).expect("parse 1.5px svg");
        let _ = renderer
            .render_parsed(
                &parsed,
                SvgSize::ExactSize(Size::new(DevicePixels(16), DevicePixels(16))),
            )
            .expect("render 1.5px svg");
    }
    assert_eq!(assets.load("rocx/lucide-1.5/../secret.svg").unwrap(), None);
    assert_eq!(assets.load("rocx/lucide-1.5/").unwrap(), None);
    assert_eq!(
        assets.load("rocx/lucide-1.5/nonexistent.txt").unwrap(),
        None
    );
}

#[test]
fn sanitize_brand_svg_strips_unresolved_filters_and_preserves_defined_filters() {
    let cleaned_icon = super::sanitize_brand_svg(ICON_SVG);
    assert!(matches!(cleaned_icon, std::borrow::Cow::Owned(_)));
    let cleaned_str = std::str::from_utf8(&cleaned_icon).expect("utf8");
    assert!(!cleaned_str.contains("filter=\"url(#icon-shadow)\""));
    assert!(cleaned_str.contains("<svg"));

    let defined = br#"<svg xmlns="http://www.w3.org/2000/svg"><defs><filter id="ok"/></defs><g filter="url(#ok)"/></svg>"#;
    assert!(matches!(
        super::sanitize_brand_svg(defined),
        std::borrow::Cow::Borrowed(_)
    ));

    let plain = br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>"#;
    assert!(matches!(
        super::sanitize_brand_svg(plain),
        std::borrow::Cow::Borrowed(_)
    ));
}

#[test]
fn bounded_brand_cache_evicts_at_cap_and_preserves_existing_hits() {
    let mut map = BTreeMap::new();
    assert_eq!(
        super::insert_bounded_cache_entry(&mut map, 1u32, 10u32, 0),
        10
    );
    assert!(map.is_empty());

    assert_eq!(
        super::insert_bounded_cache_entry(&mut map, 1u32, 10u32, 2),
        10
    );
    assert_eq!(
        super::insert_bounded_cache_entry(&mut map, 1u32, 99u32, 2),
        10
    );
    assert_eq!(
        super::insert_bounded_cache_entry(&mut map, 2u32, 20u32, 2),
        20
    );
    assert_eq!(map.len(), 2);

    // Inserting a 3rd distinct key clears the full cache and stores only the new entry.
    assert_eq!(
        super::insert_bounded_cache_entry(&mut map, 3u32, 30u32, 2),
        30
    );
    assert_eq!(map.len(), 1);
    assert_eq!(map.get(&3), Some(&30));
}
