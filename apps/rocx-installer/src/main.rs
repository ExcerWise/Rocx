#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Dual-mode (GUI wizard + headless CLI) cross-platform installer for `Rocx`.

fn main() {
    rocx_installer::run_installer_main(rocx_install::InstallIdentity::community(env!(
        "CARGO_PKG_VERSION"
    )));
}
