#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx::{
    chrome_router::ChromeActivationResult,
    cli::CliArgs,
    state::ActivePanel,
    tile_cache::{ThumbnailKey, TileKey},
    ui::{
        canvas::ViewportLayoutConfig, live_preview::LivePreviewState,
        outline_view::OutlineViewState,
    },
};

#[test]
#[cfg(target_pointer_width = "64")]
fn desktop_types_fit_compact_budgets() {
    assert!(size_of::<ActivePanel>() <= 4);
    assert!(
        size_of::<CliArgs>() <= 256,
        "CliArgs uses {} bytes",
        size_of::<CliArgs>()
    );
    assert!(size_of::<ChromeActivationResult>() <= 128);
    assert!(size_of::<TileKey>() <= 48);
    assert!(size_of::<ThumbnailKey>() <= 48);
    assert!(size_of::<ViewportLayoutConfig>() <= 64);
    assert!(size_of::<LivePreviewState>() <= 256);
    assert!(size_of::<OutlineViewState>() <= 128);
}
