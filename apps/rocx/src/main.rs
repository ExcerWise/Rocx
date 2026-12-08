#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Native Windows, Linux, and macOS SDI desktop entrypoint for `Rocx`.

fn main() {
    rocx::launcher::run_desktop_app(rocx::launcher::DesktopAppConfig::community(env!(
        "CARGO_PKG_VERSION"
    )));
}
