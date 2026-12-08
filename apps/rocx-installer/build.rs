#![forbid(unsafe_code)]

//! Build script compiling `../rocx/assets/rocx.ico` into Win32 `.res` resource ID `1` on Windows MSVC.

use std::error::Error;
use std::path::PathBuf;

#[path = "../rocx/src/win_res.rs"]
mod win_res;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=../rocx/assets/rocx.ico");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return Ok(());
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?);
    let out_dir = PathBuf::from(std::env::var("OUT_DIR")?);
    let ico_path = manifest_dir
        .join("..")
        .join("rocx")
        .join("assets")
        .join("rocx.ico");
    let res_path = out_dir.join("rocx-installer.res");

    let ico_bytes = std::fs::read(&ico_path)?;
    let res_bytes = win_res::compile_ico_to_res(&ico_bytes)?;
    std::fs::write(&res_path, res_bytes)?;

    println!(
        "cargo:rustc-link-arg-bin=rocx-installer={}",
        res_path.display()
    );
    Ok(())
}
