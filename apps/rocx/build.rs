#![forbid(unsafe_code)]

//! Build script compiling `assets/rocx.ico` into Win32 `.res` resource ID `1` on Windows MSVC.

use std::error::Error;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "src/win_res.rs"]
mod win_res;

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

fn resolve_build_date_utc() -> String {
    let unix_secs = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX))
                .unwrap_or(0)
        });
    let days = unix_secs.div_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=assets/rocx.ico");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    println!(
        "cargo:rustc-env=ROCX_BUILD_DATE={}",
        resolve_build_date_utc()
    );

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return Ok(());
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?);
    let out_dir = PathBuf::from(std::env::var("OUT_DIR")?);
    let ico_path = manifest_dir.join("assets").join("rocx.ico");
    let res_path = out_dir.join("rocx.res");

    let ico_bytes = std::fs::read(&ico_path)?;
    let res_bytes = win_res::compile_ico_to_res(&ico_bytes)?;
    std::fs::write(&res_path, res_bytes)?;

    println!("cargo:rustc-link-arg-bin=rocx={}", res_path.display());
    Ok(())
}
