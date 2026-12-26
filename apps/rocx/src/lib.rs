#![forbid(unsafe_code)]

//! Native Layer 7 SDI desktop application library for `Rocx`.

pub mod a11y_bridge;
pub mod branding;
pub mod chrome_router;
pub mod cli;
pub mod control_bridge;
pub mod crash_notice;
pub mod document_library;
pub mod feature_groups;
pub mod ime_bridge;
pub mod keymap_bridge;
pub mod launcher;
pub mod limits;
pub mod measurement;
pub mod native_io;
pub mod pack_download;
pub mod profile;
pub mod recovery_bridge;
pub mod state;
pub mod tile_cache;
pub mod ui;
pub mod updater;
pub mod win_res;
pub mod zotero_bridge;
pub mod zotero_secrets;
