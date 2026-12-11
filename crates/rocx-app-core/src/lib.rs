#![forbid(unsafe_code)]

//! Shared platform-agnostic application core for `Rocx` desktop and Android tablet apps (`L6`).
//!
//! Provides resource caps, unit-aware measurement parsing, profile directory management,
//! edition extension hooks, UTF-16 IME controller, headless canvas interaction logic,
//! and CPU-side tile/display-list caching without any desktop UI framework dependencies.

pub mod canvas_interaction;
pub mod edition;
pub mod ime;
pub mod limits;
pub mod measurement;
pub mod profile;
pub mod tile_cache;
