#![forbid(unsafe_code)]

//! Hard resource and memory caps enforced by `Rocx` applications.

/// Maximum GPU tile cache footprint in bytes (`128 MiB`).
pub const MAX_TILE_CACHE_BYTES: usize = 128 * 1024 * 1024;
/// Maximum CPU/tablet RGBA tile cache footprint in bytes (`64 MiB`).
pub const TABLET_TILE_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum rasterized edge dimension of a single page tile in physical pixels.
pub const MAX_TILE_EDGE_PX: u32 = 4096;
/// Logical tile edge size in physical pixels (`512x512`).
pub const TILE_PX: u32 = 512;
/// Number of overscan tile rings scheduled beyond the visible viewport.
pub const OVERSCAN_TILES: u16 = 1;
/// Maximum byte length allowed when loading `settings.json` (`256 KiB`).
pub const MAX_SETTINGS_JSON_BYTES: usize = 256 * 1024;
/// Alias matching plan terminology for `settings.json` cap.
pub const MAX_PERSISTED_SETTINGS_BYTES: usize = MAX_SETTINGS_JSON_BYTES;
/// Maximum number of recent files retained in `settings.json`.
pub const MAX_RECENT_FILES: usize = 16;
/// Maximum number of recently inserted symbols retained in `settings.json`.
pub const MAX_RECENT_SYMBOLS: usize = 16;
/// Maximum number of recently inserted shapes retained in `settings.json`.
pub const MAX_RECENT_SHAPES: usize = 12;
/// Maximum number of recent find queries or replacement values retained in `settings.json`.
pub const MAX_FIND_REPLACE_HISTORY: usize = 10;
/// Maximum UTF-8 byte length allowed for a single find/replace history entry.
pub const MAX_FIND_REPLACE_HISTORY_ENTRY_BYTES: usize = 512;
/// Maximum number of folders retained in the Document Library settings.
pub const MAX_DOCUMENT_LIBRARY_FOLDERS: usize = 64;
/// Maximum number of hidden document paths retained in Document Library settings.
pub const MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS: usize = 512;
/// Maximum number of folder/subfolder paths with "Show Hidden" toggled on.
pub const MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS: usize = 512;
/// Maximum subdirectory traversal depth when scanning Document Library folders.
pub const MAX_DOCUMENT_LIBRARY_SCAN_DEPTH: usize = 16;
/// Maximum supported documents collected under a single Document Library root folder.
pub const MAX_DOCUMENT_LIBRARY_DOCS_PER_FOLDER: usize = 512;
/// Maximum total supported documents collected across the entire Document Library.
pub const MAX_DOCUMENT_LIBRARY_TOTAL_DOCS: usize = 2048;
/// Maximum byte size of a single document read during Document Library content search (`16 MiB`).
pub const MAX_LIBRARY_CONTENT_SCAN_BYTES: usize = 16 * 1024 * 1024;
/// Maximum resident Document Library first-page thumbnails retained in memory.
pub const MAX_LIBRARY_PREVIEWS: usize = 128;
/// Maximum cached extracted-text entries retained in memory for Document Library content search.
pub const MAX_LIBRARY_TEXT_CACHE_ENTRIES: usize = 256;
/// Maximum total extracted-text UTF-8 bytes retained in the Document Library text cache (`32 MiB`).
pub const MAX_LIBRARY_TEXT_CACHE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum byte length allowed when loading or writing `custom-dictionary.txt` (`4 MiB`).
pub const MAX_CUSTOM_DICT_BYTES: usize = 4 * 1024 * 1024;
/// Maximum entries retained in the personal custom dictionary.
pub const MAX_CUSTOM_DICT_WORDS: usize = 100_000;
/// Maximum queued control-port commands drained per UI tick.
pub const MAX_HOST_DRAIN_PER_TICK: usize = 32;
/// Maximum spelling suggestions displayed in menus or dialogs.
pub const MAX_DIALOG_SUGGESTIONS: usize = 16;
/// Maximum missing font families surfaced in the missing-fonts info banner.
pub const MAX_FONT_WARNING_FAMILIES: usize = 32;
/// Maximum number of command-line arguments accepted on startup.
pub const MAX_CLI_ARGS: usize = 64;
/// Maximum UTF-8 byte length for a `--control-instance` identifier.
pub const MAX_CONTROL_INSTANCE_LEN: usize = 64;
/// Default desktop SDI window width in logical pixels.
pub const DEFAULT_WINDOW_WIDTH_PX: f32 = 1280.0;
/// Default desktop SDI window height in logical pixels.
pub const DEFAULT_WINDOW_HEIGHT_PX: f32 = 840.0;

#[cfg(test)]
mod tests {
    use super::{
        MAX_PERSISTED_SETTINGS_BYTES, MAX_SETTINGS_JSON_BYTES, MAX_TILE_CACHE_BYTES,
        TABLET_TILE_CACHE_BYTES, TILE_PX,
    };

    #[test]
    fn limits_invariants_hold() {
        assert_eq!(TABLET_TILE_CACHE_BYTES, 64 * 1024 * 1024);
        const { assert!(TABLET_TILE_CACHE_BYTES <= MAX_TILE_CACHE_BYTES) };
        assert_eq!(MAX_PERSISTED_SETTINGS_BYTES, MAX_SETTINGS_JSON_BYTES);
        const { assert!(TILE_PX > 0) };
    }
}
