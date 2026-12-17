#![forbid(unsafe_code)]

//! Cross-platform distribution packaging (`cargo xtask dist`).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use rocx_install::templates::{
    render_linux_desktop_entry, render_linux_shared_mime_xml, render_macos_info_plist,
};
use rocx_install::{
    AssociationPreset, AssociationSelection, InstallIdentity, PayloadPackEntry, PlatformKind,
    append_embedded_payload, pack_payload_zip, sha256_hex_of_file,
};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::deb::{DebPackageSpec, TarEntry, TarEntryKind, build_tar_gz, write_deb_package};
use crate::icons::extract_hicolor_png_frames;

/// Options parsed for `cargo xtask dist`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistOptions {
    pub target_os: PlatformKind,
    pub skip_build: bool,
    pub bin_dir: Option<PathBuf>,
    pub out_dir: Option<PathBuf>,
}

/// Usage help text for `cargo xtask dist`.
pub const DIST_HELP: &str = "\
usage: cargo xtask dist [--target-os windows|linux|macos] [--skip-build] [--bin-dir <dir>] [--out-dir <dir>]";

/// Parses `cargo xtask dist` CLI arguments.
pub fn parse_dist_args<'a, I>(args: I) -> Result<DistOptions, String>
where
    I: Iterator<Item = &'a str>,
{
    let mut target_os = PlatformKind::current();
    let mut skip_build = false;
    let mut bin_dir = None;
    let mut out_dir = None;

    let mut iter = args.peekable();
    while let Some(arg) = iter.next() {
        match arg {
            "--help" | "-h" => return Err(DIST_HELP.to_owned()),
            "--skip-build" => skip_build = true,
            "--target-os" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "missing value for `--target-os`".to_owned())?;
                target_os = parse_platform_arg(raw)?;
            }
            "--bin-dir" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "missing value for `--bin-dir`".to_owned())?;
                bin_dir = Some(PathBuf::from(raw));
            }
            "--out-dir" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "missing value for `--out-dir`".to_owned())?;
                out_dir = Some(PathBuf::from(raw));
            }
            other => return Err(format!("unknown `dist` argument `{other}`\n{DIST_HELP}")),
        }
    }

    Ok(DistOptions {
        target_os,
        skip_build,
        bin_dir,
        out_dir,
    })
}

fn parse_platform_arg(raw: &str) -> Result<PlatformKind, String> {
    if raw.eq_ignore_ascii_case("windows") {
        Ok(PlatformKind::Windows)
    } else if raw.eq_ignore_ascii_case("linux") {
        Ok(PlatformKind::Linux)
    } else if raw.eq_ignore_ascii_case("macos") || raw.eq_ignore_ascii_case("darwin") {
        Ok(PlatformKind::Macos)
    } else {
        Err(format!(
            "invalid `--target-os` `{raw}`; expected windows, linux, or macos"
        ))
    }
}

/// Runs release build (unless `--skip-build`) and emits distribution packages + `SHA256SUMS.txt`.
pub fn run_dist(opts: &DistOptions) -> Result<Vec<PathBuf>, String> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .ok_or_else(|| "cannot resolve workspace root".to_owned())?;
    run_dist_in_repo(repo_root, opts)
}

/// Runs distribution packaging rooted at `repo_root`.
pub fn run_dist_in_repo(repo_root: &Path, opts: &DistOptions) -> Result<Vec<PathBuf>, String> {
    if !opts.skip_build {
        run_release_build(repo_root)?;
    }

    let bin_dir = opts
        .bin_dir
        .clone()
        .unwrap_or_else(|| repo_root.join("target").join("release"));
    let out_dir = opts
        .out_dir
        .clone()
        .unwrap_or_else(|| repo_root.join("target").join("dist"));
    fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;

    let identity = InstallIdentity::community(env!("CARGO_PKG_VERSION"));
    let arch = std::env::consts::ARCH;

    let emitted = match opts.target_os {
        PlatformKind::Windows => package_windows(repo_root, &bin_dir, &out_dir, &identity, arch)?,
        PlatformKind::Linux => package_linux(repo_root, &bin_dir, &out_dir, &identity, arch)?,
        PlatformKind::Macos => package_macos(repo_root, &bin_dir, &out_dir, &identity, arch)?,
    };

    write_sha256sums(&out_dir, &emitted)?;
    Ok(emitted)
}

fn run_release_build(repo_root: &Path) -> Result<(), String> {
    let status = Command::new("cargo")
        .current_dir(repo_root)
        .args([
            "build",
            "--release",
            "--locked",
            "-p",
            "rocx",
            "-p",
            "rocx-cli",
            "-p",
            "rocx-sandbox-worker",
            "-p",
            "rocx-installer",
        ])
        .status()
        .map_err(|e| format!("failed to invoke cargo build: {e}"))?;
    if !status.success() {
        return Err(format!("cargo release build failed with {status}"));
    }
    Ok(())
}

struct CoreBinaries {
    rocx: PathBuf,
    cli: PathBuf,
    worker: PathBuf,
    installer: PathBuf,
}

fn resolve_core_binaries(
    bin_dir: &Path,
    identity: &InstallIdentity,
    windows: bool,
) -> Result<CoreBinaries, String> {
    let rocx = bin_dir.join(identity.desktop_exe_name(windows));
    let cli = bin_dir.join(identity.cli_exe_name(windows));
    let worker = bin_dir.join(identity.worker_exe_name(windows));
    let installer = bin_dir.join(identity.installer_exe_name(windows));
    for p in [&rocx, &cli, &worker, &installer] {
        if !p.is_file() {
            return Err(format!("missing built binary `{}`", p.display()));
        }
    }
    Ok(CoreBinaries {
        rocx,
        cli,
        worker,
        installer,
    })
}

fn notice_files(repo_root: &Path) -> Vec<(&'static str, PathBuf)> {
    let proof = repo_root.join("crates/rocx-proof");
    [
        ("LICENSE", repo_root.join("LICENSE")),
        (
            "NOTICE-fonts.md",
            repo_root
                .join("crates")
                .join("rocx-fonts")
                .join("NOTICE.md"),
        ),
        ("NOTICE-proof.md", proof.join("NOTICE.md")),
    ]
    .into_iter()
    .chain(
        [
            "assets/sources.json",
            "licenses/LICENSE-SCOWL.txt",
            "licenses/LICENSE-VERO-MPL-2.0.txt",
            "licenses/LICENSE-WordNet.txt",
            "licenses/LICENSE-th-pt-BR.txt",
        ]
        .into_iter()
        .map(|name| (name, proof.join(name))),
    )
    .filter(|(_, p)| p.is_file())
    .collect()
}

fn package_windows(
    repo_root: &Path,
    bin_dir: &Path,
    out_dir: &Path,
    identity: &InstallIdentity,
    arch: &str,
) -> Result<Vec<PathBuf>, String> {
    let bins = resolve_core_binaries(bin_dir, identity, true)?;
    let notices = notice_files(repo_root);
    let mut entries = vec![
        PayloadPackEntry {
            relative_path: identity.desktop_exe_name(true),
            source_path: bins.rocx.clone(),
            executable: true,
        },
        PayloadPackEntry {
            relative_path: identity.cli_exe_name(true),
            source_path: bins.cli.clone(),
            executable: true,
        },
        PayloadPackEntry {
            relative_path: identity.worker_exe_name(true),
            source_path: bins.worker.clone(),
            executable: true,
        },
    ];
    for (name, path) in &notices {
        entries.push(PayloadPackEntry {
            relative_path: (*name).to_owned(),
            source_path: path.clone(),
            executable: false,
        });
    }

    let payload_zip = out_dir.join(format!("rocx-{}-{arch}-payload.zip", identity.version));
    pack_payload_zip(&entries, &payload_zip).map_err(|e| e.to_string())?;

    let setup_exe = out_dir.join(format!("rocx-{}-{arch}-setup.exe", identity.version));
    append_embedded_payload(&bins.installer, &payload_zip, &setup_exe)
        .map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&payload_zip);

    let mut portable_entries = entries;
    portable_entries.push(PayloadPackEntry {
        relative_path: identity.installer_exe_name(true),
        source_path: bins.installer,
        executable: true,
    });
    let portable_zip = out_dir.join(format!("rocx-{}-{arch}-portable.zip", identity.version));
    pack_payload_zip(&portable_entries, &portable_zip).map_err(|e| e.to_string())?;

    Ok(vec![setup_exe, portable_zip])
}

fn package_linux(
    repo_root: &Path,
    bin_dir: &Path,
    out_dir: &Path,
    identity: &InstallIdentity,
    arch: &str,
) -> Result<Vec<PathBuf>, String> {
    let bins = resolve_core_binaries(bin_dir, identity, false)?;
    let notices = notice_files(repo_root);
    let ico = repo_root
        .join("apps")
        .join("rocx")
        .join("assets")
        .join("rocx.ico");
    let icns = repo_root
        .join("apps")
        .join("rocx")
        .join("assets")
        .join("macos")
        .join("Rocx.icns");
    let png_frames = extract_hicolor_png_frames(&ico, &icns)?;
    let icon_svg = fs::read(repo_root.join("docs").join("assets").join("icon.svg"))
        .map_err(|e| format!("failed to read icon.svg: {e}"))?;

    // Stage extracted PNG/SVG icons in a temp dir for inclusion in the installer payload.
    let icons_stage = out_dir.join(".icons-stage");
    fs::create_dir_all(&icons_stage).map_err(|e| e.to_string())?;
    let mut payload_entries = vec![
        PayloadPackEntry {
            relative_path: identity.desktop_exe_name(false),
            source_path: bins.rocx.clone(),
            executable: true,
        },
        PayloadPackEntry {
            relative_path: identity.cli_exe_name(false),
            source_path: bins.cli.clone(),
            executable: true,
        },
        PayloadPackEntry {
            relative_path: identity.worker_exe_name(false),
            source_path: bins.worker.clone(),
            executable: true,
        },
    ];
    for (sz, bytes) in &png_frames {
        let p = icons_stage.join(format!("rocx-{sz}.png"));
        fs::write(&p, bytes).map_err(|e| e.to_string())?;
        payload_entries.push(PayloadPackEntry {
            relative_path: format!("icons/rocx-{sz}.png"),
            source_path: p,
            executable: false,
        });
    }
    let svg_stage = icons_stage.join("rocx.svg");
    fs::write(&svg_stage, &icon_svg).map_err(|e| e.to_string())?;
    payload_entries.push(PayloadPackEntry {
        relative_path: "icons/rocx.svg".to_owned(),
        source_path: svg_stage,
        executable: false,
    });
    for (name, path) in &notices {
        payload_entries.push(PayloadPackEntry {
            relative_path: (*name).to_owned(),
            source_path: path.clone(),
            executable: false,
        });
    }

    let payload_zip = out_dir.join(".linux-payload.zip");
    pack_payload_zip(&payload_entries, &payload_zip).map_err(|e| e.to_string())?;
    let payload_zip_bytes = fs::read(&payload_zip).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&payload_zip);
    let _ = fs::remove_dir_all(&icons_stage);

    let installer_bytes = fs::read(&bins.installer).map_err(|e| e.to_string())?;
    let install_sh = b"#!/bin/sh\nset -e\nDIR=\"$(CDPATH= cd -- \"$(dirname -- \"$0\")\" && pwd)\"\nexec \"$DIR/rocx-installer\" install --payload \"$DIR/payload.zip\" \"$@\"\n";

    let tarball_path = out_dir.join(format!("rocx-{}-{arch}.tar.gz", identity.version));
    let tar_bytes = build_tar_gz(&[
        TarEntry {
            path: "./rocx-installer".to_owned(),
            kind: TarEntryKind::Regular {
                mode: 0o755,
                data: installer_bytes.clone(),
            },
        },
        TarEntry {
            path: "./payload.zip".to_owned(),
            kind: TarEntryKind::Regular {
                mode: 0o644,
                data: payload_zip_bytes,
            },
        },
        TarEntry {
            path: "./install.sh".to_owned(),
            kind: TarEntryKind::Regular {
                mode: 0o755,
                data: install_sh.to_vec(),
            },
        },
    ])?;
    fs::write(&tarball_path, tar_bytes).map_err(|e| e.to_string())?;

    let deb_arch = match arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    let deb_path = out_dir.join(format!("rocx_{}_{deb_arch}.deb", identity.version));
    let mut deb_entries = vec![
        TarEntry {
            path: format!(
                "./usr/lib/{}/{}",
                identity.edition.binary_name,
                identity.desktop_exe_name(false)
            ),
            kind: TarEntryKind::Regular {
                mode: 0o755,
                data: fs::read(&bins.rocx).map_err(|e| e.to_string())?,
            },
        },
        TarEntry {
            path: format!(
                "./usr/lib/{}/{}",
                identity.edition.binary_name,
                identity.cli_exe_name(false)
            ),
            kind: TarEntryKind::Regular {
                mode: 0o755,
                data: fs::read(&bins.cli).map_err(|e| e.to_string())?,
            },
        },
        TarEntry {
            path: format!(
                "./usr/lib/{}/{}",
                identity.edition.binary_name,
                identity.worker_exe_name(false)
            ),
            kind: TarEntryKind::Regular {
                mode: 0o755,
                data: fs::read(&bins.worker).map_err(|e| e.to_string())?,
            },
        },
        TarEntry {
            path: format!(
                "./usr/lib/{}/{}",
                identity.edition.binary_name,
                identity.installer_exe_name(false)
            ),
            kind: TarEntryKind::Regular {
                mode: 0o755,
                data: installer_bytes,
            },
        },
        TarEntry {
            path: format!("./usr/bin/{}", identity.edition.binary_name),
            kind: TarEntryKind::Symlink {
                target: format!(
                    "../lib/{}/{}",
                    identity.edition.binary_name,
                    identity.desktop_exe_name(false)
                ),
            },
        },
        TarEntry {
            path: format!("./usr/bin/{}", identity.edition.cli_name),
            kind: TarEntryKind::Symlink {
                target: format!(
                    "../lib/{}/{}",
                    identity.edition.binary_name,
                    identity.cli_exe_name(false)
                ),
            },
        },
        TarEntry {
            path: format!(
                "./usr/share/applications/{}",
                identity.linux_desktop_filename()
            ),
            kind: TarEntryKind::Regular {
                mode: 0o644,
                data: render_linux_desktop_entry(
                    identity,
                    Path::new(&format!("/usr/bin/{}", identity.edition.binary_name)),
                    &identity.bundle_id,
                    &AssociationSelection::from_preset(AssociationPreset::All),
                )
                .into_bytes(),
            },
        },
        TarEntry {
            path: format!(
                "./usr/share/mime/packages/{}",
                identity.linux_mime_xml_filename()
            ),
            kind: TarEntryKind::Regular {
                mode: 0o644,
                data: render_linux_shared_mime_xml(identity).into_bytes(),
            },
        },
        TarEntry {
            path: format!(
                "./usr/share/icons/hicolor/scalable/apps/{}.svg",
                identity.bundle_id
            ),
            kind: TarEntryKind::Regular {
                mode: 0o644,
                data: icon_svg,
            },
        },
    ];
    for (sz, bytes) in png_frames {
        deb_entries.push(TarEntry {
            path: format!(
                "./usr/share/icons/hicolor/{sz}x{sz}/apps/{}.png",
                identity.bundle_id
            ),
            kind: TarEntryKind::Regular {
                mode: 0o644,
                data: bytes,
            },
        });
    }
    for (name, path) in &notices {
        deb_entries.push(TarEntry {
            path: format!("./usr/share/doc/{}/{name}", identity.edition.binary_name),
            kind: TarEntryKind::Regular {
                mode: 0o644,
                data: fs::read(path).map_err(|e| e.to_string())?,
            },
        });
    }

    write_deb_package(
        &DebPackageSpec {
            package_name: identity.edition.binary_name.to_owned(),
            version: identity.version.clone(),
            deb_arch: deb_arch.to_owned(),
            maintainer: format!("{} <dev@hefaistos68.dev>", identity.publisher),
            homepage: identity.homepage.clone(),
            description: identity.description.clone(),
            data_entries: deb_entries,
        },
        &deb_path,
    )?;

    Ok(vec![tarball_path, deb_path])
}

fn package_macos(
    repo_root: &Path,
    bin_dir: &Path,
    out_dir: &Path,
    identity: &InstallIdentity,
    arch: &str,
) -> Result<Vec<PathBuf>, String> {
    let bins = resolve_core_binaries(bin_dir, identity, false)?;
    let icns = repo_root
        .join("apps")
        .join("rocx")
        .join("assets")
        .join("macos")
        .join("Rocx.icns");

    let app_dir = out_dir.join(identity.macos_bundle_dir_name());
    if app_dir.exists() {
        fs::remove_dir_all(&app_dir).map_err(|e| e.to_string())?;
    }
    let contents = app_dir.join("Contents");
    let macos_dir = contents.join("MacOS");
    let res_dir = contents.join("Resources");
    fs::create_dir_all(&macos_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&res_dir).map_err(|e| e.to_string())?;

    fs::write(
        contents.join("Info.plist"),
        render_macos_info_plist(identity),
    )
    .map_err(|e| e.to_string())?;
    fs::copy(&icns, res_dir.join(identity.macos_icns_filename())).map_err(|e| e.to_string())?;
    fs::copy(&bins.rocx, macos_dir.join(identity.desktop_exe_name(false)))
        .map_err(|e| e.to_string())?;
    fs::copy(&bins.cli, macos_dir.join(identity.cli_exe_name(false))).map_err(|e| e.to_string())?;
    fs::copy(
        &bins.worker,
        macos_dir.join(identity.worker_exe_name(false)),
    )
    .map_err(|e| e.to_string())?;
    fs::copy(
        &bins.installer,
        macos_dir.join(identity.installer_exe_name(false)),
    )
    .map_err(|e| e.to_string())?;

    let mut artifacts = Vec::new();
    if cfg!(target_os = "macos") {
        let sign_id = std::env::var("ROCX_CODESIGN_IDENTITY").unwrap_or_else(|_| "-".to_owned());
        let _ = Command::new("codesign")
            .args(["--force", "--deep", "-s", &sign_id])
            .arg(&app_dir)
            .status();

        let dmg_path = out_dir.join(format!("Rocx-{}-{arch}.dmg", identity.version));
        create_macos_dmg(&app_dir, &dmg_path)?;
        artifacts.push(dmg_path);
    } else {
        let bundle_zip = out_dir.join(format!("Rocx-{}-{arch}-macos-app.zip", identity.version));
        zip_directory(&app_dir, &bundle_zip)?;
        artifacts.push(bundle_zip);
    }
    Ok(artifacts)
}

const HDIUTIL_MAX_ATTEMPTS: usize = 5;
const HDIUTIL_BASE_RETRY_DELAY: Duration = Duration::from_secs(5);

enum RetryOutcome {
    Ok,
    Transient(String),
    Fatal(String),
}

fn is_transient_hdiutil_error(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    lower.contains("resource busy") || lower.contains("temporarily unavailable")
}

fn run_with_retry<F, S>(
    max_attempts: usize,
    base_delay: Duration,
    mut op: F,
    mut sleep_fn: S,
) -> Result<(), String>
where
    F: FnMut() -> RetryOutcome,
    S: FnMut(Duration),
{
    let attempts = max_attempts.max(1);
    for attempt in 1..=attempts {
        match op() {
            RetryOutcome::Ok => return Ok(()),
            RetryOutcome::Fatal(err) => return Err(err),
            RetryOutcome::Transient(err) if attempt < attempts => {
                let delay = base_delay.saturating_mul(u32::try_from(attempt).unwrap_or(u32::MAX));
                eprintln!(
                    "hdiutil transient failure (attempt {attempt}/{attempts}), retrying in {}s: {err}",
                    delay.as_secs()
                );
                sleep_fn(delay);
            }
            RetryOutcome::Transient(err) => return Err(err),
        }
    }
    unreachable!("loop always returns on final attempt")
}

fn create_macos_dmg(app_dir: &Path, dmg_path: &Path) -> Result<(), String> {
    run_with_retry(
        HDIUTIL_MAX_ATTEMPTS,
        HDIUTIL_BASE_RETRY_DELAY,
        || {
            let _ = fs::remove_file(dmg_path);
            let output = match Command::new("hdiutil")
                .args(["create", "-volname", "Rocx", "-srcfolder"])
                .arg(app_dir)
                .args(["-ov", "-format", "UDZO"])
                .arg(dmg_path)
                .output()
            {
                Ok(output) => output,
                Err(e) => return RetryOutcome::Fatal(format!("failed to run hdiutil: {e}")),
            };
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let trimmed = stdout.trim();
                if !trimmed.is_empty() {
                    println!("{trimmed}");
                }
                return RetryOutcome::Ok;
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let detail = if stderr.trim().is_empty() {
                stdout.trim()
            } else {
                stderr.trim()
            };
            let msg = if detail.is_empty() {
                format!("hdiutil failed with {}", output.status)
            } else {
                format!("hdiutil failed with {}: {detail}", output.status)
            };
            if is_transient_hdiutil_error(detail) {
                RetryOutcome::Transient(msg)
            } else {
                RetryOutcome::Fatal(msg)
            }
        },
        std::thread::sleep,
    )
}

fn zip_directory(src_dir: &Path, out_zip: &Path) -> Result<(), String> {
    let file = fs::File::create(out_zip).map_err(|e| e.to_string())?;
    let mut writer = ZipWriter::new(file);
    let prefix = src_dir.parent().unwrap_or(src_dir);
    write_zip_dir_rec(prefix, src_dir, &mut writer)?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(())
}

fn write_zip_dir_rec(
    prefix: &Path,
    dir: &Path,
    writer: &mut ZipWriter<fs::File>,
) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let p = entry.path();
        if p.is_dir() {
            write_zip_dir_rec(prefix, &p, writer)?;
            continue;
        }
        let rel = p
            .strip_prefix(prefix)
            .map_err(|e| e.to_string())?
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        writer.start_file(rel, opts).map_err(|e| e.to_string())?;
        let data = fs::read(&p).map_err(|e| e.to_string())?;
        writer.write_all(&data).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write_sha256sums(out_dir: &Path, artifacts: &[PathBuf]) -> Result<(), String> {
    let mut lines = Vec::with_capacity(artifacts.len());
    for artifact in artifacts {
        let digest = sha256_hex_of_file(artifact).map_err(|e| e.to_string())?;
        let name = artifact
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("artifact");
        lines.push(format!("{digest}  {name}"));
    }
    let mut body = lines.join("\n");
    if !body.is_empty() {
        body.push('\n');
    }
    let sum_path = out_dir.join("SHA256SUMS.txt");
    fs::write(&sum_path, body).map_err(|e| e.to_string())?;
    let _ = Sha256::new();
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_install::{PlatformKind, read_embedded_payload_zip};

    use super::{DistOptions, parse_dist_args, run_dist_in_repo};

    #[test]
    fn packaged_proof_notice_includes_its_local_references() {
        let files = super::notice_files(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap());
        let notice = include_str!("../../crates/rocx-proof/NOTICE.md");
        for link in notice.split("](").skip(1) {
            let target = link.split_once(')').unwrap().0;
            if !target.starts_with("https://") {
                assert!(files.iter().any(|(name, _)| *name == target), "{target}");
            }
        }
    }

    #[test]
    fn parses_dist_flags_and_packages_all_three_platforms_with_synthetic_bins() {
        let parsed = parse_dist_args(
            [
                "--target-os",
                "linux",
                "--skip-build",
                "--out-dir",
                "/tmp/d",
            ]
            .into_iter(),
        )
        .unwrap();
        assert_eq!(parsed.target_os, PlatformKind::Linux);
        assert!(parsed.skip_build);

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp = std::env::temp_dir().join(format!("rocx-xtask-dist-{nanos}"));
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();

        // Windows artifacts
        let win_bins = temp.join("win-bins");
        let win_out = temp.join("win-out");
        std::fs::create_dir_all(&win_bins).unwrap();
        for name in [
            "rocx.exe",
            "rocx-cli.exe",
            "rocx-sandbox-worker.exe",
            "rocx-installer.exe",
        ] {
            std::fs::write(win_bins.join(name), format!("MZ-{name}")).unwrap();
        }
        let win_artifacts = run_dist_in_repo(
            repo_root,
            &DistOptions {
                target_os: PlatformKind::Windows,
                skip_build: true,
                bin_dir: Some(win_bins),
                out_dir: Some(win_out.clone()),
            },
        )
        .expect("windows dist");
        assert_eq!(win_artifacts.len(), 2);
        assert!(
            read_embedded_payload_zip(&win_artifacts[0])
                .unwrap()
                .is_some()
        );
        assert!(win_out.join("SHA256SUMS.txt").is_file());

        // Linux artifacts
        let lin_bins = temp.join("lin-bins");
        let lin_out = temp.join("lin-out");
        std::fs::create_dir_all(&lin_bins).unwrap();
        for name in ["rocx", "rocx-cli", "rocx-sandbox-worker", "rocx-installer"] {
            std::fs::write(lin_bins.join(name), format!("ELF-{name}")).unwrap();
        }
        let lin_artifacts = run_dist_in_repo(
            repo_root,
            &DistOptions {
                target_os: PlatformKind::Linux,
                skip_build: true,
                bin_dir: Some(lin_bins.clone()),
                out_dir: Some(lin_out.clone()),
            },
        )
        .expect("linux dist");
        assert_eq!(lin_artifacts.len(), 2);
        assert!(lin_artifacts[1].extension().is_some_and(|e| e == "deb"));
        assert!(lin_out.join("SHA256SUMS.txt").is_file());

        // macOS bundle artifact
        let mac_out = temp.join("mac-out");
        let mac_artifacts = run_dist_in_repo(
            repo_root,
            &DistOptions {
                target_os: PlatformKind::Macos,
                skip_build: true,
                bin_dir: Some(lin_bins),
                out_dir: Some(mac_out.clone()),
            },
        )
        .expect("macos dist");
        assert_eq!(mac_artifacts.len(), 1);
        assert!(
            mac_out
                .join("Rocx.app")
                .join("Contents")
                .join("Info.plist")
                .is_file()
        );

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn classifies_transient_hdiutil_errors() {
        assert!(super::is_transient_hdiutil_error(
            "hdiutil: create failed - Resource busy"
        ));
        assert!(super::is_transient_hdiutil_error("RESOURCE BUSY"));
        assert!(super::is_transient_hdiutil_error(
            "disk image temporarily unavailable"
        ));
        assert!(!super::is_transient_hdiutil_error(
            "hdiutil: create failed - No such file or directory"
        ));
        assert!(!super::is_transient_hdiutil_error(""));
    }

    #[test]
    fn retries_transient_failures_with_linear_backoff_until_success() {
        use std::time::Duration;

        let mut attempts = 0usize;
        let mut sleeps = Vec::new();
        let res = super::run_with_retry(
            5,
            Duration::from_secs(5),
            || {
                attempts += 1;
                if attempts < 3 {
                    super::RetryOutcome::Transient(format!("busy #{attempts}"))
                } else {
                    super::RetryOutcome::Ok
                }
            },
            |d| sleeps.push(d),
        );

        assert_eq!(res, Ok(()));
        assert_eq!(attempts, 3);
        assert_eq!(sleeps, vec![Duration::from_secs(5), Duration::from_secs(10)]);
    }

    #[test]
    fn stops_immediately_on_fatal_error_and_exhausts_transient_retries() {
        use std::time::Duration;

        let mut fatal_attempts = 0usize;
        let mut fatal_sleeps = Vec::new();
        let fatal_res = super::run_with_retry(
            5,
            Duration::from_secs(5),
            || {
                fatal_attempts += 1;
                super::RetryOutcome::Fatal("bad arguments".to_owned())
            },
            |d| fatal_sleeps.push(d),
        );
        assert_eq!(fatal_res, Err("bad arguments".to_owned()));
        assert_eq!(fatal_attempts, 1);
        assert!(fatal_sleeps.is_empty());

        let mut exhausted_attempts = 0usize;
        let mut exhausted_sleeps = Vec::new();
        let exhausted_res = super::run_with_retry(
            3,
            Duration::from_secs(2),
            || {
                exhausted_attempts += 1;
                super::RetryOutcome::Transient(format!("busy #{exhausted_attempts}"))
            },
            |d| exhausted_sleeps.push(d),
        );
        assert_eq!(exhausted_res, Err("busy #3".to_owned()));
        assert_eq!(exhausted_attempts, 3);
        assert_eq!(
            exhausted_sleeps,
            vec![Duration::from_secs(2), Duration::from_secs(4)]
        );

        let mut zero_max_attempts = 0usize;
        let zero_res = super::run_with_retry(
            0,
            Duration::from_secs(1),
            || {
                zero_max_attempts += 1;
                super::RetryOutcome::Transient("still busy".to_owned())
            },
            |_| panic!("must not sleep when max_attempts clamps to 1"),
        );
        assert_eq!(zero_res, Err("still busy".to_owned()));
        assert_eq!(zero_max_attempts, 1);
    }
}
